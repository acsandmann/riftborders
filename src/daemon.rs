use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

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
    refresh_batch: Vec<(u32, u32)>,
    deferred: u32,
    deferred_deadline: Option<Instant>,
    retry_attempt: u8,
}

impl State {
    fn update(&mut self, changes: &mut Changes) {
        let deferred = changes.any(DEFERRED);
        changes.desktop &= !DEFERRED;
        let has_live = changes.desktop != 0 || !changes.windows.is_empty();
        if deferred
            && self
                .deferred_deadline
                .is_some_and(|deadline| Instant::now() + Duration::from_millis(2) >= deadline)
        {
            self.deferred_deadline = None;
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

        if has_live {
            self.retry_attempt = 0;
        }
        if changes.any(DISPLAYS_CHANGED) {
            invalidate_displays();
        }
        let drawable = self.config.enabled && desktop_awake(changes.any(INVALIDATE));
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
        let mut next_flags = 0;
        let mut delay = None;
        if retry != 0 && self.retry_attempt < 4 {
            const BACKOFF_MS: [u64; 4] = [16, 32, 64, 120];
            let ms = BACKOFF_MS[self.retry_attempt as usize];
            self.retry_attempt += 1;
            next_flags |= retry;
            delay = Some(Duration::from_millis(ms));
        }
        if has_live && drawable && changes.any(FOCUS | RESCAN | ORDER) {
            next_flags |= FOCUS;
            if changes.any(ACTIVATED)
                && (self.config.style.draws(self.config.style.paint(false))
                    || !self.overrides.is_empty())
            {
                next_flags |= CHECK_SIBLINGS;
            }
            let settle = if self.focus.id == previous && changes.any(FOCUS) {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(40)
            };
            delay = Some(delay.map_or(settle, |d| d.min(settle)));
        }
        if let Some(delay) = delay {
            self.schedule(next_flags, delay);
        }
    }

    fn observe(&mut self, target: Target) {
        self.windows.insert(target.id, Window {
            target,
            observed: self.revision,
        });
    }

    fn schedule(&mut self, flags: u32, delay: Duration) {
        let deadline = Instant::now() + delay;
        let need_timer = self.deferred_deadline.is_none_or(|existing| deadline < existing);
        self.deferred |= flags;
        if need_timer {
            self.deferred_deadline = Some(deadline);
            let when = delay.try_into().unwrap();
            DispatchQueue::main().after(when, || request(DEFERRED)).unwrap();
        }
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
                invalidate_app_cache();
                self.resolve_overrides()?;
            }
            Some(Request::Enable(enabled)) => self.config.enabled = enabled,
            None if let Some(id) = message.strip_prefix("reset=") => {
                self.overrides.remove(&id.parse()?);
            }
            None => match Update::parse(message.split_terminator('\0'))? {
                Update::Global(settings) => {
                    self.config.apply(settings)?;
                    invalidate_app_cache();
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
        if changes.any(LOST_LIFECYCLE | INVALIDATE) {
            invalidate_process_cache();
        }
        if changes.any(LOST_LIFECYCLE) {
            // A WID and owner cannot prove identity after a missed close.
            self.overrides.clear();
            self.windows.clear();
            self.focus = Focus::default();
        }
        let rescan = changes.any(RESCAN);
        if rescan {
            invalidate_work_areas();
            if let Some(mut spaces) = visible_spaces() {
                spaces.remember_desktops(&self.spaces);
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
            let sibling = || self.focus.siblings.binary_search(&id).is_ok();
            if flags == (REMOVED | MEMBERSHIP)
                && !focused
                && !self.windows.contains_key(&id)
                && !self.overrides.contains_key(&id)
                && !self.overview.tracks(id)
                && !sibling()
            {
                continue;
            }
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
        if changes.any(OVERVIEW | RESCAN | MEMBERSHIP) {
            let (changed, pending) = self.overview.update(changes);
            if changed {
                changes.desktop |= ORDER | FOCUS;
            }
            if pending {
                retry |= OVERVIEW;
            }
        }

        if drawable && spaces_ready {
            let select_focus = changes.any(FOCUS | RESCAN | ORDER);
            let check_previous = (!full).then_some(self.focus.id).flatten().filter(|id| {
                (inactive || self.overrides.contains_key(id)) && self.windows.contains_key(id)
            });
            let selection = select_focus
                .then(|| focused(&self.config, &self.spaces, check_previous))
                .flatten();
            if select_focus && selection.is_none() {
                retry |= FOCUS;
            }
            if full {
                if let Some(targets) = scan_onscreen(&self.config, &self.spaces) {
                    for target in targets {
                        self.observe(target);
                    }
                    self.windows.retain(|_, w| w.observed == self.revision);
                } else {
                    retry |= RESCAN;
                }
            } else {
                if rescan {
                    self.inspect_ids.extend(self.overrides.keys().copied());
                }
                if let Some(id) = check_previous
                    && let Some(selected) = selection.as_ref()
                    && selected.focus.id != Some(id)
                {
                    // A former focus target needs to pass the inactive visibility check.
                    if let Some(observed) = selected.previous {
                        match observed {
                            Some(target) => self.observe(target),
                            None => {
                                self.windows.remove(&id);
                            }
                        }
                        self.inspect_ids.retain(|&wid| wid != id);
                    } else if !self.inspect_ids.contains(&id) {
                        self.inspect_ids.push(id);
                    }
                }
                // On Dock restore, hidden siblings may have lost their subscriptions.
                // Use the settled focus query to recover just those window IDs.
                if changes.any(CHECK_SIBLINGS)
                    && !rescan
                    && let Some(selected) = &selection
                {
                    for &id in &selected.focus.siblings {
                        if Some(id) != selected.focus.id
                            && !self.windows.contains_key(&id)
                            && (inactive || self.overrides.contains_key(&id))
                            && !self.inspect_ids.contains(&id)
                            && changes.window_flags(id) & DESTROYED == 0
                        {
                            self.inspect_ids.push(id);
                            changes.push(WindowChange { id, flags: MEMBERSHIP });
                        }
                    }
                }
                if !self.inspect_ids.is_empty() {
                    let focused_id = selection.as_ref().and_then(|selected| selected.focus.id);
                    let ids = self.inspect_ids.iter().copied().filter(|&id| Some(id) != focused_id);
                    if let Some(targets) = visible_windows(&self.config, &self.spaces, ids) {
                        for target in targets {
                            self.observe(target);
                        }
                        self.windows.retain(|id, w| {
                            w.observed == self.revision || !self.inspect_ids.contains(id)
                        });
                    } else {
                        retry |= RESCAN;
                    }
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
            // Keep close notifications for offscreen targets without scanning
            // borders on ordinary desktop focus changes.
            let covered = self.spaces.has_covered_desktop().then(|| {
                self.borders.iter().filter_map(|(&id, border)| {
                    (border.covered_by_fullscreen(&self.spaces)
                        && changes.window_flags(id) & DESTROYED == 0)
                        .then_some(id)
                })
            });
            let ids = self
                .focus
                .id
                .into_iter()
                .chain(self.windows.keys().copied())
                .chain(self.focus.siblings.iter().copied())
                .chain(self.overrides.keys().copied())
                .chain(covered.into_iter().flatten());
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
            let mut spares: Vec<_> = self
                .borders
                // WindowServer brings ordered, non-sticky overlays back with their
                // desktop before the Space change notification reaches us.
                .extract_if(|&id, border| {
                    !needed(id)
                        && (changes.any(LOST_LIFECYCLE)
                            || changes.window_flags(id) & DESTROYED != 0
                            || !border.covered_by_fullscreen(&self.spaces))
                })
                .map(|(_, border)| border)
                .collect();
            if !spares.is_empty() {
                if let Some(id) = focus.filter(|&id| needed(id) && !self.borders.contains_key(&id))
                    && let Some(spare) = spares.pop()
                {
                    self.borders.insert(id, spare);
                }
                if !spares.is_empty() {
                    for &id in self.windows.keys() {
                        if needed(id) && !self.borders.contains_key(&id) {
                            let Some(spare) = spares.pop() else { break };
                            self.borders.insert(id, spare);
                        }
                    }
                }
            }
        }
        let areas = (drawable && self.config.suppress_maximized)
            .then(work_areas)
            .unwrap_or_default();
        let mut retry = 0;
        let focus_changed = previous != focus;
        let broad = !drawable || changes.any(ORDER | RESCAN | OVERVIEW | SUBSCRIPTIONS);
        let single_target = !broad && !focus_changed && changes.windows.len() <= 1;
        let mut update = border::Update::new(single_target);
        let focus_flags = |id| match Some(id) {
            _ if !focus_changed => 0,
            id if previous == id => GEOMETRY | ORDER,
            id if focus == id => ORDER,
            _ => 0,
        };

        self.refresh_batch.clear();
        if drawable && corner_radius_available() {
            let mut enqueue_refresh = |id: u32, window: &Window, flags: u32, desktop_order: u32| {
                if window.observed == self.revision {
                    return;
                }
                let style = style_for(self.config.style, &self.overrides, &window.target);
                if !style.draws(style.paint(Some(id) == focus)) {
                    return;
                }
                if style.radius.is_none() && flags & (RESIZED | ORDER) != 0 {
                    self.refresh_batch.push((id, flags | desktop_order));
                }
            };
            if broad {
                let order = changes.desktop & ORDER;
                for (&id, window) in &self.windows {
                    enqueue_refresh(id, window, changes.window_flags(id) | focus_flags(id), order);
                }
            } else {
                let extra = focus
                    .into_iter()
                    .chain(previous.filter(|_| focus_changed))
                    .filter(|id| changes.desktop != 0 && changes.window_flags(*id) == 0);
                let pending = changes.windows.iter().map(|event| (event.id, event.flags));
                for (id, flags) in pending.chain(extra.map(|id| (id, 0))) {
                    if let Some(window) = self.windows.get(&id) {
                        enqueue_refresh(id, window, flags | focus_flags(id), 0);
                    }
                }
            }
            if !self.refresh_batch.is_empty() {
                if !refresh_targets_batch(&self.spaces, &self.refresh_batch, |id, apply| {
                    if let Some(window) = self.windows.get_mut(&id) {
                        apply(&mut window.target);
                    }
                }) {
                    retry |= RESCAN;
                }
                for &(id, _) in &self.refresh_batch {
                    if let Some(window) = self.windows.get_mut(&id) {
                        window.observed = self.revision;
                    }
                }
            }
        }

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
            let reorder = if flags & MEMBERSHIP != 0 || desktop_order & ORDER != 0 {
                border::Reorder::Force
            } else if flags & ORDER != 0 {
                border::Reorder::Order
            } else {
                border::Reorder::None
            };
            let result = if visible {
                match self.borders.entry(id) {
                    Entry::Occupied(e) => Ok(e.into_mut()),
                    Entry::Vacant(e) => border::Border::new(&mut update).map(|b| e.insert(b)),
                }
                .and_then(|b| b.show(*target, style, paint, focused, reorder, &mut update))
            } else {
                self.borders.get_mut(&id).map_or(Ok(()), |native| native.hide(&mut update))
            };
            if let Err(error) = result {
                eprintln!("riftborders: {error}");
                self.borders.remove(&id);
                retry |= RESCAN;
            }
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
    // Linking AppKit transitively loads WindowManagement for cross-process z-ordering;
    // do not call NSApplication::load(), which initializes AppKit/WMBridge (~35 MiB RSS).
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
