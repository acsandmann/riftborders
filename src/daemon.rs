use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2_core_foundation::CFRunLoop;

use crate::commands::{CommandSocket, Request};
use crate::config::{Style, StylePatch, Update};
use crate::skylight::*;
use crate::{Config, Result, border};

#[derive(Default)]
pub(super) struct ConfigSource {
    pub path: PathBuf,
    pub explicit: bool,
    pub legacy: bool,
    pub options: Vec<String>,
}

impl ConfigSource {
    fn read(&self) -> Result<Config> {
        Config::read(&self.path, self.explicit, &self.options, self.legacy)
    }
}

struct Override {
    owner: i32,
    patch: StylePatch,
    style: Style,
}

struct Window {
    target: Target,
    observed: u64,
}

#[derive(Default)]
struct State {
    config: Config,
    source: ConfigSource,
    notifications: Notifications,
    spaces: Spaces,
    overview: MissionControl,
    focus: Focus,
    windows: HashMap<u32, Window>,
    revision: u64,
    borders: HashMap<u32, border::Border>,
    overrides: HashMap<u32, Override>,
    inspect_ids: Vec<u32>,
    deferred: u32,
}

impl State {
    fn update(&mut self, changes: &mut Changes) {
        let deferred = changes.any(DEFERRED);
        if deferred {
            changes.desktop |= std::mem::take(&mut self.deferred);
        }
        changes.windows.retain_mut(|event| {
            if event.flags & CREATED == 0 || !overlay_created(event.id) {
                return true;
            }
            // A newly registered overlay may have inherited a retired target's WID.
            event.flags &= MEMBERSHIP | DESTROYED;
            event.flags & DESTROYED != 0
        });
        if changes.desktop == 0 && changes.windows.is_empty() {
            return;
        }

        let drawable = self.config.enabled && desktop_awake();
        let previous = self.focus.id;
        self.revision += 1;
        let mut retry = 0;
        if changes.desktop != 0
            || changes.windows.iter().any(|event| event.flags & !(GEOMETRY | RESIZED) != 0)
        {
            retry = self.refresh_desktop(changes, drawable);
            if changes.any(INVALIDATE) || !self.config.enabled {
                self.borders.clear();
            }
        }
        if self.config.enabled {
            retry |= self.draw_borders(changes, previous, drawable);
        }
        if !deferred && drawable && changes.any(FOCUS | RESCAN | ORDER) {
            retry |= FOCUS;
        }
        if !deferred && retry != 0 {
            self.schedule(retry);
        }
    }

    fn observe(&mut self, target: Target) {
        self.windows.insert(target.id, Window {
            target,
            observed: self.revision,
        });
    }

    fn schedule(&mut self, flags: u32) {
        if self.deferred == 0 {
            let when = Duration::from_millis(40).try_into().unwrap();
            DispatchQueue::main().after(when, || request(DEFERRED)).unwrap();
        }
        self.deferred |= flags;
    }

    fn command(&mut self, message: &str) -> Result<String> {
        match Request::named(message) {
            Some(Request::Status) => {
                return Ok(format!(
                    "running (pid {}, focused WID {}, notifications {:#x})",
                    std::process::id(),
                    self.focus.id.unwrap_or(0),
                    self.notifications.capabilities()
                ));
            }
            Some(Request::Config) => return Ok(format!("{:#?}", self.config)),
            Some(Request::Stop) => {
                request(STOP);
                return Ok(String::new());
            }
            Some(Request::Reload) => {
                self.config = self.source.read()?;
                self.resolve_overrides()?;
            }
            Some(Request::Enable(enabled)) => self.config.enabled = enabled,
            None if let Some(id) = message.strip_prefix("reset=") => {
                self.overrides.remove(&id.parse()?);
            }
            None => match Update::parse(message.split_terminator('\0'))? {
                Update::Global(settings) => {
                    self.config.apply(settings)?;
                    self.resolve_overrides()?;
                }
                Update::Window(id, patch) => {
                    let style = self.config.style.patched(&patch)?;
                    let target = visible_windows(&self.config, &self.spaces, [id].into_iter())
                        .ok_or("window observation failed")?
                        .into_iter()
                        .rfind(|target| target.id == id)
                        .ok_or("window is unavailable or ineligible")?;
                    if let Some(entry) = self.overrides.get_mut(&id)
                        && entry.owner == target.owner
                    {
                        entry.style = entry.style.patched(&patch)?;
                        entry.patch.extend(patch);
                    } else {
                        self.overrides.insert(id, Override {
                            owner: target.owner,
                            patch,
                            style,
                        });
                    }
                }
            },
        }
        request(RESCAN | FOCUS | ORDER);
        Ok(String::new())
    }

    fn resolve_overrides(&mut self) -> Result<()> {
        for entry in self.overrides.values_mut() {
            entry.style = self.config.style.patched(&entry.patch)?;
        }
        Ok(())
    }

    fn refresh_desktop(&mut self, changes: &mut Changes, drawable: bool) -> u32 {
        let mut retry = 0;
        if changes.any(APPEARANCE) {
            invalidate_appearance();
            changes.desktop |= RESCAN;
        }
        if changes.any(DISPLAYS_CHANGED) {
            invalidate_displays();
        }
        if changes.any(LOST_LIFECYCLE) {
            // A WID and owner cannot prove identity after a missed close.
            self.overrides.clear();
            self.windows.clear();
            self.focus = Focus::default();
        }
        let rescan = changes.any(RESCAN);
        if rescan {
            if let Some(spaces) = visible_spaces() {
                self.spaces = spaces;
            } else {
                retry |= RESCAN;
            }
            self.overrides.retain(|&id, entry| match owner_of(id) {
                Some(owner) => owner == entry.owner,
                None => window_exists(id) != Some(false),
            });
        }
        let style = self.config.style;
        let inactive = style.draws(style.paint(false));
        let full = rescan && inactive;
        let previous = self.focus.id;
        self.inspect_ids.clear();
        for &WindowChange { id, flags } in &changes.windows {
            let membership = flags & MEMBERSHIP != 0;
            let focused = previous == Some(id);
            changes.desktop |= flags & MEMBERSHIP;
            if flags & DESTROYED != 0 {
                self.windows.remove(&id);
                self.overrides.remove(&id);
                if focused {
                    self.focus.id = None;
                    changes.desktop |= FOCUS;
                }
                if flags & REPLACED == 0 {
                    continue;
                }
            }
            let sibling = || self.focus.siblings.binary_search(&id).is_ok();
            if membership
                && (focused
                    || sibling()
                    || (flags & CREATED != 0
                        && self.focus.owner.is_some()
                        && owner_of(id) == self.focus.owner))
                || flags & ORDER != 0 && !focused && sibling()
            {
                changes.desktop |= FOCUS;
            }
            if !rescan && membership && (inactive || focused || self.overrides.contains_key(&id)) {
                self.inspect_ids.push(id);
            }
        }

        let spaces_ready = retry & RESCAN == 0;
        let overview_scan = rescan || changes.any(DEFERRED) && changes.any(OVERVIEW);
        let snapshot = overview_scan.then(onscreen_windows).flatten();
        if overview_scan && snapshot.is_none() {
            retry |= if rescan { RESCAN } else { OVERVIEW };
        }
        if changes.any(OVERVIEW | RESCAN | MEMBERSHIP) {
            let (changed, pending) = self.overview.update(snapshot.as_deref(), changes);
            if changed {
                changes.desktop |= ORDER | FOCUS;
            }
            if pending {
                retry |= OVERVIEW;
            }
        }

        if drawable && spaces_ready {
            let select_focus = changes.any(FOCUS | RESCAN | ORDER);
            let selection = select_focus.then(|| focused(&self.config, &self.spaces)).flatten();
            if select_focus && selection.is_none() {
                retry |= FOCUS;
            }
            if rescan && !full {
                self.inspect_ids.extend(self.overrides.keys().copied());
            }
            let inventory = snapshot.as_deref().filter(|_| full);
            if inventory.is_none()
                && let Some(id) = self.focus.id
                && selection.as_ref().is_some_and(|selected| selected.focus.id != Some(id))
                && (inactive || self.overrides.contains_key(&id))
                && self.windows.contains_key(&id)
                && !self.inspect_ids.contains(&id)
            {
                // A former focus target needs to pass the inactive visibility check.
                self.inspect_ids.push(id);
            }
            let ids = inventory
                .or_else(|| (!self.inspect_ids.is_empty()).then_some(self.inspect_ids.as_slice()));
            if let Some(ids) = ids {
                let focused_id = selection.as_ref().and_then(|selected| selected.focus.id);
                let ids = ids.iter().copied().filter(|&id| Some(id) != focused_id);
                if let Some(targets) = visible_windows(&self.config, &self.spaces, ids) {
                    for target in targets {
                        self.observe(target);
                    }
                    self.windows.retain(|id, w| {
                        w.observed == self.revision
                            || (inventory.is_none() && !self.inspect_ids.contains(id))
                    });
                } else {
                    retry |= RESCAN;
                }
            }
            if let Some(selection) = selection {
                self.focus = selection.focus;
                if let Some(target) = selection.target {
                    self.observe(target);
                } else if let Some(id) = self.focus.id {
                    self.windows.remove(&id);
                }
            }
        }
        if !inactive {
            self.windows
                .retain(|id, _| Some(*id) == self.focus.id || self.overrides.contains_key(id));
        }

        let enabled = self.config.enabled;
        let inactive = enabled && (inactive || !self.overrides.is_empty());
        if changes.any(RESCAN | FOCUS | MEMBERSHIP | SUBSCRIPTIONS) || previous != self.focus.id {
            let ids = self
                .focus
                .id
                .into_iter()
                .chain(self.windows.keys().copied())
                .chain(self.focus.siblings.iter().copied())
                .chain(self.overrides.keys().copied());
            if !self.notifications.track(
                self.focus.id.filter(|_| enabled),
                inactive,
                ids.filter(|_| enabled),
            ) {
                retry |= SUBSCRIPTIONS;
            }
        }
        retry
    }

    fn draw_borders(&mut self, changes: &Changes, previous: Option<u32>, drawable: bool) -> u32 {
        let focus = self.focus.id;
        if changes.any(RESCAN | FOCUS | MEMBERSHIP) || previous != focus {
            let needed = |id| {
                self.windows.get(&id).is_some_and(|window| {
                    let style = style_for(self.config.style, &self.overrides, &window.target);
                    style.draws(style.paint(Some(id) == focus))
                })
            };
            if let Some(id) = focus.filter(|id| needed(*id) && !self.borders.contains_key(id))
                && let Some((_, spare)) = self.borders.extract_if(|&id, _| !needed(id)).next()
            {
                self.borders.insert(id, spare);
            }
            self.borders.retain(|&id, _| needed(id));
        }
        let areas = (drawable && self.config.suppress_maximized)
            .then(work_areas)
            .unwrap_or_default();
        let mut update = border::Update::default();
        let mut retry = 0;
        let focus_changed = previous != focus;
        let broad = !drawable || changes.any(ORDER | RESCAN | OVERVIEW | SUBSCRIPTIONS);
        let mut draw = |window: &mut Window, flags: u32, desktop_order: u32| {
            let target = &mut window.target;
            let id = target.id;
            let focused = Some(id) == focus;
            let style = style_for(self.config.style, &self.overrides, target);
            let paint = style.paint(focused);
            if !style.draws(paint) {
                return;
            }

            if drawable
                && window.observed != self.revision
                && !refresh_target(
                    target,
                    &self.spaces,
                    flags | desktop_order,
                    style.radius.is_none() && flags & (RESIZED | ORDER) != 0,
                )
            {
                retry |= RESCAN;
            }
            let visible = drawable
                && self.notifications.tracks(id)
                && target.scale > 0.
                && !self.overview.covers(target.frame)
                && !maximized(target.frame, &areas);
            let reorder = (flags | desktop_order) & (ORDER | MEMBERSHIP) != 0;
            let result = if visible {
                match self.borders.entry(id) {
                    Entry::Occupied(e) => Ok(e.into_mut()),
                    Entry::Vacant(e) => border::Border::new(&mut update).map(|b| e.insert(b)),
                }
                .and_then(|b| b.show(*target, style, paint, reorder, &mut update))
            } else {
                self.borders.get_mut(&id).map_or(Ok(()), |native| native.hide(&mut update))
            };
            if let Err(error) = result {
                eprintln!("riftborders: {error}");
                self.borders.remove(&id);
                retry |= RESCAN;
            }
        };
        let focus_flags = |id| match Some(id) {
            _ if !focus_changed => 0,
            id if previous == id => GEOMETRY | ORDER,
            id if focus == id => ORDER,
            _ => 0,
        };
        if broad {
            let order = changes.desktop & ORDER;
            for (&id, target) in &mut self.windows {
                draw(target, changes.window_flags(id) | focus_flags(id), order);
            }
        } else {
            let extra = focus
                .into_iter()
                .chain(previous.filter(|_| focus_changed))
                .filter(|id| changes.desktop != 0 && changes.window_flags(*id) == 0);
            let pending = changes.windows.iter().map(|event| (event.id, event.flags));
            for (id, flags) in pending.chain(extra.map(|id| (id, 0))) {
                if let Some(target) = self.windows.get_mut(&id) {
                    draw(target, flags | focus_flags(id), 0);
                }
            }
        }
        update.commit();
        retry
    }
}

fn style_for(global: Style, overrides: &HashMap<u32, Override>, target: &Target) -> Style {
    overrides
        .get(&target.id)
        .filter(|entry| entry.owner == target.owner)
        .map_or(global, |entry| entry.style)
}

pub(super) fn run(source: ConfigSource, socket: PathBuf) -> Result<()> {
    let config = source.read()?;
    TRACE.store(
        std::env::var_os("RIFTBORDERS_TRACE").is_some(),
        Ordering::Relaxed,
    );
    let runloop = CFRunLoop::current().ok_or("no run loop")?;
    let _event_port = EventPort::new(&runloop)?;
    if !objc2_app_kit::NSApplication::load() {
        return Err("AppKit initialization failed".into());
    }
    let commands = CommandSocket::listen(socket)?;
    let mut state = State {
        config,
        source,
        notifications: Notifications::new()?,
        ..Default::default()
    };
    let mut changes = Changes::default();
    loop {
        changes.receive();
        if changes.any(STOP) {
            return Ok(());
        }
        objc2::rc::autoreleasepool(|_| {
            if changes.any(COMMAND) {
                commands.serve(|message| state.command(message));
                changes.desktop &= !COMMAND;
            }
            state.update(&mut changes);
        });
    }
}
