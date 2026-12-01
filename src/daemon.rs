use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use objc2_core_foundation::*;

use crate::commands::{Commands, source as watch};
use crate::config::Style;
use crate::skylight::*;
use crate::{Config, Result, border};

const DEFERRED: u32 = 1 << 13;
const RETRY: u32 = 1 << 14;

pub(super) struct State {
    config: Config,
    path: PathBuf,
    explicit: bool,
    legacy: bool,
    options: Vec<String>,
    notifications: Notifications,
    commands: Rc<Commands>,
    spaces: Spaces,
    overview: MissionControl,
    focused: u32,
    owner: i32,
    siblings: Vec<u32>,
    targets: HashMap<u32, Target>,
    overrides: HashMap<u32, (i32, Style)>,
    borders: HashMap<u32, border::Border>,
    timer: Option<CFRetained<CFRunLoopTimer>>,
    deferred: u32,
    events: Vec<(u32, u32)>,
}

impl State {
    pub fn command(&mut self, message: &str) -> Result<String> {
        match message {
            "status" | "doctor" => {
                return Ok(format!(
                    "running (pid {}, focused WID {}, notifications {:#x})",
                    std::process::id(),
                    self.focused,
                    self.notifications.capabilities()
                ));
            }
            "config" => return Ok(format!("{:#?}", self.config)),
            "stop" => {
                CFRunLoop::current().ok_or("no run loop")?.stop();
                return Ok(String::new());
            }
            "reload" => {
                self.config = Config::read(&self.path, self.explicit, &self.options, self.legacy)?
            }
            reset if reset.starts_with("reset=") => {
                self.overrides.remove(&reset[6..].parse::<u32>()?);
            }
            _ => {
                let message = match message {
                    "enable" => "enabled=on",
                    "disable" => "enabled=off",
                    other => other,
                };
                let update = self.config.apply(message.split_terminator('\0'))?;
                if let Some(id) = update.window {
                    if update.style == Style::default() {
                        return Err("apply-to requires a style option".into());
                    }
                    let owner = owner_of(id).ok_or("window no longer exists")?;
                    if !visible_windows(&self.config, &self.spaces, &[id])
                        .is_some_and(|v| v.into_iter().any(|target| target.id == id))
                    {
                        return Err("window is unavailable or ineligible".into());
                    }
                    let entry = self.overrides.entry(id).or_insert((owner, Style::default()));
                    if entry.0 != owner {
                        *entry = (owner, Style::default());
                    }
                    entry.1.merge(update.style);
                }
            }
        }
        // Runtime global settings intentionally last until reload; window overrides last until destruction.
        request(RESCAN | FOCUS | ORDER);
        Ok(String::new())
    }

    fn observe(&mut self, ids: &[u32], full: bool) -> bool {
        let Some(targets) = visible_windows(&self.config, &self.spaces, ids) else {
            return false;
        };
        if full {
            self.targets.clear();
        } else {
            for id in ids {
                self.targets.remove(id);
            }
        }
        self.targets.extend(targets.into_iter().map(|target| (target.id, target)));
        true
    }

    fn update(&mut self, mut dirty: u32, events: &mut Vec<(u32, u32)>) {
        if dirty & watch::COMMAND != 0 {
            self.commands.clone().serve(self);
        }
        dirty &= !watch::COMMAND;
        if dirty == 0 && events.is_empty() {
            return;
        }
        let trailing = dirty & DEFERRED != 0;
        if trailing {
            self.timer = None;
            dirty |= std::mem::take(&mut self.deferred);
        }
        if dirty & RETRY != 0 {
            dirty |= RESCAN | FOCUS | ORDER;
        }
        if dirty & system::APPEARANCE != 0 {
            system::invalidate_appearance();
            dirty |= RESCAN;
        }
        if dirty & DISPLAYS_CHANGED != 0 {
            invalidate_displays();
        }
        events.retain(|&(id, flags)| !overlay_event(id, flags));
        let mut failed = false;
        let rescan = dirty & RESCAN != 0;
        let mut scope_ok = true;
        if rescan {
            if let Some(spaces) = visible_spaces() {
                self.spaces = spaces;
            } else {
                scope_ok = false;
                failed = true;
            }
            self.overrides.retain(|&id, (owner, _)| {
                owner_of(id)
                    .map_or_else(|| window_exists(id) != Some(false), |actual| actual == *owner)
            });
        }
        let inactive = self.config.style.draws(false);
        let multi = inactive || !self.overrides.is_empty();
        MULTI.store(self.config.enabled && multi, Ordering::Release);
        let old = self.focused;
        let drawable = self.config.enabled
            && !SLEEPING.load(Ordering::Acquire)
            && !system::LOCKED.load(Ordering::Acquire);
        let mut inspect = Vec::new();
        for &(id, flags) in events.iter() {
            if flags & DESTROYED != 0 {
                self.targets.remove(&id);
                self.overrides.remove(&id);
                if id == old {
                    self.focused = 0;
                    dirty |= FOCUS;
                }
                if flags & CREATED == 0 {
                    continue;
                }
            }
            if flags & MEMBERSHIP != 0 {
                if id == old
                    || self.siblings.contains(&id)
                    || flags & CREATED != 0 && owner_of(id) == Some(self.owner)
                {
                    dirty |= FOCUS;
                }
                if inactive || id == old || self.overrides.contains_key(&id) {
                    inspect.push(id);
                }
            } else {
                if flags & ORDER != 0 && id != old && self.siblings.contains(&id) {
                    dirty |= FOCUS;
                }
                let Some(target) = self.targets.get_mut(&id) else {
                    continue;
                };
                if flags & ORDER != 0 {
                    failed |= !refresh_stacking(target);
                }
            }
        }
        let scan = rescan || trailing && dirty & OVERVIEW != 0;
        let snapshot = scan.then(onscreen_windows).flatten();
        failed |= scan && snapshot.is_none();
        if dirty & (OVERVIEW | RESCAN) != 0
            || events.iter().any(|&(_, flags)| flags & MEMBERSHIP != 0)
        {
            let (changed, pending) = self.overview.update(snapshot.as_deref(), events);
            if changed {
                dirty |= FOCUS | ORDER;
            }
            if pending && !trailing {
                self.schedule(OVERVIEW);
            }
        }
        if drawable && scope_ok && !self.spaces.visible.is_empty() {
            if inactive && rescan {
                failed |= !snapshot.as_deref().is_some_and(|ids| self.observe(ids, true));
            } else {
                if rescan {
                    inspect.extend(self.overrides.keys().copied());
                }
                inspect.sort_unstable();
                inspect.dedup();
                if !inspect.is_empty() {
                    failed |= !self.observe(&inspect, false);
                }
            }
            if dirty & (FOCUS | RESCAN | ORDER) != 0 {
                if let Some(focus) =
                    focused(&self.config, &self.spaces, self.targets.get(&old).copied())
                {
                    self.focused = focus.id;
                    self.owner = focus.owner;
                    self.siblings = focus.windows;
                    if let Some(target) = focus.target {
                        self.targets.insert(target.id, target);
                    } else {
                        self.targets.remove(&focus.id);
                    }
                } else {
                    failed = true;
                }
                if !trailing {
                    self.schedule(FOCUS);
                }
            }
        }
        if !inactive {
            self.targets
                .retain(|id, _| *id == self.focused || self.overrides.contains_key(id));
        }
        if dirty & ORDER != 0 && drawable {
            for target in self.targets.values_mut() {
                failed |= !refresh_stacking(target);
            }
        }
        if dirty & INVALIDATE != 0 || !self.config.enabled {
            self.borders.clear();
        }
        if rescan
            || old != self.focused
            || dirty & FOCUS != 0
            || !inspect.is_empty()
            || events
                .iter()
                .any(|&(id, flags)| flags & MEMBERSHIP != 0 && self.notifications.tracks(id))
        {
            let mut ids = vec![self.focused];
            ids.extend(self.targets.keys().copied());
            ids.extend(self.siblings.iter().copied());
            ids.extend(self.overrides.keys().copied());
            ids.retain(|&id| id != 0);
            if !self.config.enabled {
                ids.clear();
            }
            let mut seen = std::collections::HashSet::new();
            ids.retain(|id| seen.insert(*id));
            failed |= self
                .notifications
                .track(if self.config.enabled { self.focused } else { 0 }, ids)
                .is_err();
        }
        failed |= !self.render(drawable, dirty, old, events);
        if failed && dirty & RETRY == 0 {
            self.schedule(RETRY);
        }
    }

    fn render(&mut self, drawable: bool, dirty: u32, old: u32, events: &[(u32, u32)]) -> bool {
        if !self.config.enabled {
            return true;
        }
        let focused = self.focused;
        let style = |id, owner| {
            self.overrides
                .get(&id)
                .filter(|(expected, _)| owner == *expected)
                .map_or(self.config.style, |(_, p)| p.resolve(self.config.style))
        };
        let required =
            |id| self.targets.get(&id).is_some_and(|t| style(id, t.owner).draws(id == focused));
        let structural = old != focused
            || dirty & (RESCAN | FOCUS) != 0
            || events.iter().any(|&(_, flags)| flags & MEMBERSHIP != 0);
        // Reuse an obsolete overlay before allocating a new one, regardless of mode.
        if structural && required(focused) && !self.borders.contains_key(&focused) {
            if let Some(key) = self.borders.keys().copied().find(|&id| !required(id)) {
                let border = self.borders.remove(&key).unwrap();
                self.borders.insert(focused, border);
            }
        }
        if structural {
            self.borders.retain(|&id, _| required(id));
        }
        let areas = self.config.suppress_maximized.then(work_areas).unwrap_or_default();
        let mut ids: Vec<_> = if !drawable || dirty & (ORDER | RESCAN | OVERVIEW) != 0 {
            self.targets.keys().copied().collect()
        } else {
            events.iter().map(|&(id, _)| id).chain([old, focused]).collect()
        };
        ids.sort_unstable();
        ids.dedup();
        let mut update = border::Update::default();
        let mut ok = true;
        for id in ids {
            let Some(target) = self.targets.get_mut(&id) else {
                continue;
            };
            let style = style(id, target.owner);
            if !style.draws(id == focused) {
                continue;
            }
            let flags = events.iter().find(|&&(wid, _)| wid == id).map_or(0, |&(_, flags)| flags);
            // Focus can arrive before the outgoing window's move notification.
            if drawable
                && (flags & (GEOMETRY | MEMBERSHIP) == GEOMETRY || id == old && old != focused)
            {
                ok &= refresh_geometry(target, &self.spaces);
            }
            let target = *target;
            let desired = (drawable
                && self.notifications.tracks(id)
                && target.scale > 0.
                && !self.overview.covers(target.frame)
                && !maximized(target.frame, &areas))
            .then_some((target, style, id == focused));
            if desired.is_none() && !self.borders.contains_key(&id) {
                continue;
            }
            let reorder = dirty & ORDER != 0
                || old != focused && (id == old || id == focused)
                || flags & (ORDER | MEMBERSHIP) != 0;
            if let Err(error) =
                self.borders.entry(id).or_default().reconcile(desired, reorder, &mut update)
            {
                eprintln!("riftborders: {error}");
                ok = false;
            }
        }
        update.commit();
        ok
    }

    fn schedule(&mut self, flag: u32) {
        self.deferred |= flag;
        if self.timer.is_some() {
            return;
        }
        unsafe extern "C-unwind" fn fire(_: *mut CFRunLoopTimer, _: *mut std::ffi::c_void) {
            request(DEFERRED);
        }
        let mut context = CFRunLoopTimerContext {
            version: 0,
            info: std::ptr::null_mut(),
            retain: None,
            release: None,
            copyDescription: None,
        };
        unsafe {
            if let Some(timer) = CFRunLoopTimer::new(
                None,
                CFAbsoluteTimeGetCurrent() + 0.04,
                0.,
                0,
                0,
                Some(fire),
                &mut context,
            ) {
                if let Some(runloop) = CFRunLoop::current() {
                    runloop.add_timer(Some(&timer), kCFRunLoopCommonModes);
                    self.timer = Some(timer);
                }
            }
        }
    }
}

unsafe extern "C-unwind" fn perform(info: *mut std::ffi::c_void) {
    let state = unsafe { &mut *info.cast::<State>() };
    objc2::rc::autoreleasepool(|_| {
        let mut events = std::mem::take(&mut state.events);
        let dirty = take_pending(&mut events);
        state.update(dirty, &mut events);
        events.clear();
        state.events = events;
    });
}

pub(super) fn run(
    home: &Path,
    path: Option<&Path>,
    options: &[String],
    socket: PathBuf,
    legacy: bool,
) -> Result<()> {
    let runloop = CFRunLoop::current().ok_or("no run loop")?;
    // AppKit uses the same Mach port. Install our SkyLight event callback first.
    let _events = EventPort::new(&runloop)?;
    // Install AppKit's WMBridge delegate before creating any SkyLight windows.
    if !objc2_app_kit::NSApplication::load() {
        return Err("AppKit initialization failed".into());
    }
    TRACE.store(
        std::env::var_os("RIFTBORDERS_TRACE").is_some(),
        Ordering::Relaxed,
    );
    let commands = Rc::new(Commands::new(socket)?);
    let _watch = watch::Watch::new(&runloop, commands.fd())?;
    let config_path = Config::path(home, path)?;
    let mut state = Box::new(State {
        config: Config::read(&config_path, path.is_some(), options, legacy)?,
        path: config_path,
        explicit: path.is_some(),
        options: options.to_vec(),
        legacy,
        commands,
        notifications: Notifications::new()?,
        spaces: Spaces::default(),
        overview: MissionControl::default(),
        focused: 0,
        owner: 0,
        siblings: Vec::new(),
        targets: HashMap::new(),
        overrides: HashMap::new(),
        borders: HashMap::new(),
        timer: None,
        deferred: 0,
        events: Vec::new(),
    });
    let mut context = CFRunLoopSourceContext {
        version: 0,
        info: (&mut *state as *mut State).cast(),
        retain: None,
        release: None,
        copyDescription: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: Some(perform),
    };
    let source =
        unsafe { CFRunLoopSource::new(None, 0, &mut context) }.ok_or("no run loop source")?;
    let _system = system::SystemNotifications::new();
    unsafe {
        runloop.add_source(Some(&source), kCFRunLoopCommonModes);
    }
    install_wake(&source, &runloop);
    unsafe {
        perform(context.info);
    }
    CFRunLoop::run();
    clear_wake();
    source.invalidate();
    Ok(())
}
