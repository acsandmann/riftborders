use crate::{
    Config, Result, border,
    commands::{self, Commands, Reply},
    config::{
        StylePatch,
        watch::{self, Watch},
    },
    signals::Signals,
    skylight::*,
};
use objc2_core_foundation::*;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    sync::mpsc::{self, Receiver},
};

type ReloadResult = Receiver<std::result::Result<Config, String>>;
type Reload = (ReloadResult, Option<Reply>);

const RELOADED: u32 = 1 << 13;
const REDRAW: u32 = 1 << 14;
const RETRY: u32 = 1 << 15;
const OVERVIEW_TRAILING: u32 = 1 << 16;

#[derive(Default)]
struct Window {
    owner: i32,
    target: Option<Target>,
    style: StylePatch,
    border: border::Border,
}

struct ConfigSource {
    home: PathBuf,
    path: Option<PathBuf>,
    options: Vec<String>,
    legacy: bool,
}

pub(super) struct State {
    notifications: Notifications,
    windows: HashMap<u32, Window>,
    active: border::Border,
    focused: u32,
    focused_owner: i32,
    siblings: Vec<u32>,
    multi: bool,
    spaces: Spaces,
    overview: MissionControl,
    config: Config,
    source: std::sync::Arc<ConfigSource>,
    runtime: Vec<String>,
    watch: Option<Watch>,
    reload: Option<Reload>,
    queued_reload: Option<Option<Reply>>,
    retry_bits: u32,
    retry: Option<CFRetained<CFRunLoopTimer>>,
    overview_check: Option<CFRetained<CFRunLoopTimer>>,
}

impl State {
    pub(super) fn command(&mut self, message: &str) -> Result<String> {
        match message {
            "status" => {
                return Ok(format!(
                    "running (pid {}, focused WID {})",
                    std::process::id(),
                    self.focused
                ));
            }
            "config" => return Ok(format!("{:#?}", self.config)),
            "doctor" => {
                return Ok(format!(
                    "running (pid {}, focused WID {}), desktop Spaces {:?}, Accessibility trusted {}, layer renderer {}, native notifications {:#x}",
                    std::process::id(),
                    self.focused,
                    self.spaces.ids,
                    ax_trusted(),
                    border::supported(),
                    self.notifications.capabilities(),
                ));
            }
            "stop" => {
                CFRunLoop::current().ok_or("no run loop")?.stop();
                return Ok(String::new());
            }
            reset if reset.starts_with("reset=") && !reset.contains('\0') => {
                let id = reset[6..].parse::<u32>()?;
                let window = self
                    .windows
                    .get_mut(&id)
                    .ok_or("no override for that window")?;
                if std::mem::take(&mut window.style) == StylePatch::default() {
                    return Err("no override for that window".into());
                }
                request(REDRAW);
            }
            _ => {
                let message = match message {
                    "enable" => "enabled=on",
                    "disable" => "enabled=off",
                    other => other,
                };
                let args = || message.split_terminator('\0');
                let mut config = self.config.clone();
                let update = config.apply(args())?;
                if let Some(id) = update.window {
                    if update.style == StylePatch::default() {
                        return Err("apply-to requires a style option".into());
                    }
                    let target = visible_windows(&self.config, &self.spaces, &[id])
                        .and_then(|mut windows| windows.pop())
                        .and_then(|(_, target)| target.flatten())
                        .ok_or("window is unavailable or ineligible")?;
                    self.admit(target).style.merge(update.style);
                    request(REDRAW);
                } else {
                    self.apply_config(config);
                    for arg in args() {
                        let key = arg.split_once('=').unwrap().0;
                        self.runtime
                            .retain(|old| old.split_once('=').unwrap().0 != key);
                        self.runtime.push(arg.to_owned());
                    }
                }
            }
        }
        Ok(String::new())
    }

    fn apply_config(&mut self, config: Config) {
        let membership = config.blacklist != self.config.blacklist
            || config.whitelist != self.config.whitelist
            || config.exclude_apps != self.config.exclude_apps
            || config.enabled != self.config.enabled
            || config.style.draws(false) != self.config.style.draws(false);
        let focus = membership || config.ax_focus != self.config.ax_focus;
        self.config = config;
        request(REDRAW | if focus { FOCUS } else { 0 } | if membership { MEMBERSHIP } else { 0 });
    }

    pub(super) fn reload(&mut self, reply: Option<Reply>) -> Result<()> {
        if self.reload.is_some() {
            if reply.is_some() && matches!(self.queued_reload, Some(Some(_))) {
                return Err("configuration reload is already queued".into());
            }
            if reply.is_some() || self.queued_reload.is_none() {
                self.queued_reload = Some(reply);
            }
        } else {
            self.reload = Some((self.start_reload()?, reply));
        }
        Ok(())
    }

    fn start_reload(&self) -> Result<ReloadResult> {
        let source = self.source.clone();
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new().spawn(move || {
            let result = Config::load(
                &source.home,
                source.path.as_deref(),
                &source.options,
                source.legacy,
            )
            .map_err(|error| error.to_string());
            let _ = send.send(result);
            request(RELOADED);
        })?;
        Ok(receive)
    }

    fn finish_reload(&mut self) {
        let Some((worker, reply)) = self.reload.take() else {
            return;
        };
        let result = (|| {
            let mut config = worker
                .try_recv()
                .map_err(|_| "configuration worker failed")??;
            config.apply(self.runtime.iter().map(String::as_str))?;
            self.apply_config(config);
            Ok(String::new())
        })();
        reply_reload(reply, result);
        if let Some(reply) = self.queued_reload.take() {
            match self.start_reload() {
                Ok(worker) => self.reload = Some((worker, reply)),
                Err(error) => reply_reload(reply, Err(error)),
            }
        }
    }

    fn admit(&mut self, target: Target) -> &mut Window {
        let window = self.windows.entry(target.id).or_default();
        if window.owner != target.owner {
            *window = Window {
                owner: target.owner,
                ..Window::default()
            };
        }
        window.target = Some(target);
        window
    }

    fn read_windows(&mut self, ids: &[u32], snapshot: bool) -> bool {
        let Some(mut results) = visible_windows(&self.config, &self.spaces, ids) else {
            return false;
        };
        results.sort_unstable_by_key(|&(id, _)| id);
        let missing = |id| results.binary_search_by_key(&id, |&(id, _)| id).is_err();
        if snapshot {
            for (&id, window) in &mut self.windows {
                if missing(id) {
                    window.target = None;
                }
            }
        } else {
            for id in ids {
                if missing(*id)
                    && let Some(window) = self.windows.get_mut(id)
                {
                    window.target = None;
                }
            }
        }
        let mut complete = true;
        for (id, target) in results {
            match target {
                Some(Some(target)) => {
                    self.admit(target);
                }
                Some(None) => {
                    if let Some(window) = self.windows.get_mut(&id) {
                        window.target = None;
                    }
                }
                None => complete = false,
            }
        }
        complete
    }

    fn update(&mut self, mut dirty: u32, mut events: [(u32, u32); 32]) {
        if dirty & RELOADED != 0 {
            self.finish_reload();
        }
        if dirty & watch::CHANGED != 0
            && self.watch.as_mut().is_some_and(Watch::file_changed)
            && let Err(error) = self.reload(None)
        {
            eprintln!("riftborders: reload: {error}");
        }
        if dirty & !(RELOADED | watch::CHANGED | TRACE_EVENT) == 0
            && events.iter().all(|&(id, _)| id == 0)
        {
            return;
        }
        if dirty & system::APPEARANCE != 0 {
            system::invalidate_appearance();
            dirty |= REDRAW | MEMBERSHIP;
        }
        if dirty & RETRY != 0 {
            self.retry = None;
            dirty |= std::mem::take(&mut self.retry_bits);
        }
        let mut recovery = 0;
        let old = self.focused;
        let mut membership_changed = false;
        for (id, flags) in &mut events {
            if *id == 0 {
                continue;
            }
            if retired_overlay(*id, *flags) {
                *id = 0;
                continue;
            }
            if *flags & DESTROYED != 0 {
                membership_changed |= self.windows.remove(id).is_some();
                if old == *id {
                    self.focused = 0;
                    dirty |= FOCUS;
                }
            }
        }
        if dirty & DISPLAYS_CHANGED != 0 {
            invalidate_displays();
        }
        let scope = dirty & RESCAN != 0;
        let spaces_valid = !scope
            || visible_spaces().is_some_and(|spaces| {
                self.spaces = spaces;
                true
            });
        if !spaces_valid {
            recovery |= FOCUS | RESCAN;
        }
        if dirty & OVERVIEW_TRAILING != 0 {
            self.overview_check = None;
        }
        let global_inactive = self.config.enabled && self.config.style.draws(false);
        let snapshot = global_inactive && dirty & (RESCAN | MEMBERSHIP) != 0;
        let rescan_overview = scope || dirty & OVERVIEW_TRAILING != 0;
        let onscreen = (rescan_overview || snapshot)
            .then(onscreen_windows)
            .flatten();
        if dirty & (OVERVIEW | RESCAN | OVERVIEW_TRAILING) != 0 {
            let (changed, pending) = self
                .overview
                .update(onscreen.as_deref().filter(|_| rescan_overview), &events);
            if changed {
                if TRACE.load(Ordering::Relaxed) {
                    eprintln!("mission_control={}", self.overview.active());
                }
                dirty |= REDRAW | FOCUS;
            }
            if pending && dirty & OVERVIEW_TRAILING == 0 && self.overview_check.is_none() {
                self.overview_check = timer(OVERVIEW_TRAILING, 0.05);
            }
        }
        if dirty & OVERFLOW != 0 {
            dirty |= INVALIDATE | ORDER;
            // Lost destruction notifications make old overrides unsafe to reuse.
            for window in self.windows.values_mut() {
                window.style = StylePatch::default();
            }
        }
        if dirty & INVALIDATE != 0 {
            self.active = border::Border::default();
            for window in self.windows.values_mut() {
                window.border = border::Border::default();
            }
        }
        let enabled = self.config.enabled;
        let suspended = SLEEPING.load(Ordering::Acquire) || system::LOCKED.load(Ordering::Acquire);
        if enabled && !suspended {
            if snapshot {
                if spaces_valid
                    && onscreen
                        .as_ref()
                        .is_some_and(|ids| self.read_windows(ids, true))
                {
                    membership_changed = true;
                } else {
                    recovery |= MEMBERSHIP | RESCAN;
                }
            }
            if scope && !snapshot && spaces_valid {
                let overrides = self
                    .windows
                    .iter()
                    .filter_map(|(&id, window)| {
                        (window.style != StylePatch::default()).then_some(id)
                    })
                    .collect::<Vec<_>>();
                if !overrides.is_empty() && !self.read_windows(&overrides, false) {
                    recovery |= RESCAN;
                }
            }
            let mut refresh_ids = [0; 32];
            let mut count = 0;
            for &(id, flags) in &events {
                if id == 0 || (flags & (DESTROYED | CREATED) == DESTROYED) {
                    continue;
                }
                let window = self.windows.get_mut(&id);
                if flags & MEMBERSHIP != 0 {
                    if !snapshot && (window.is_some() || global_inactive) {
                        refresh_ids[count] = id;
                        count += 1;
                    }
                    if id == old
                        || (flags & CREATED != 0
                            && (self.focused_owner == 0
                                || owner_of(id) == Some(self.focused_owner)))
                    {
                        dirty |= FOCUS;
                    }
                } else if !snapshot && let Some(target) = window.and_then(|w| w.target.as_mut()) {
                    if flags & GEOMETRY != 0 {
                        if let Some(frame) = refresh(*target, &self.spaces) {
                            *target = frame;
                        } else {
                            recovery |= if id == old { FOCUS } else { RESCAN };
                        }
                    }
                    if flags & ORDER != 0 && !refresh_stacking(target) {
                        recovery |= if id == old { FOCUS } else { RESCAN };
                    }
                }
            }
            if count != 0 {
                membership_changed = true;
                if !self.read_windows(&refresh_ids[..count], false) {
                    recovery |= FOCUS | RESCAN;
                }
            }
            if dirty & FOCUS != 0 && spaces_valid {
                let previous = self.windows.get(&old).and_then(|w| w.target);
                let known = previous.filter(|_| {
                    !scope
                        && !events
                            .iter()
                            .any(|&(id, flags)| id == old && flags & MEMBERSHIP != 0)
                });
                match focused(&self.config, &self.spaces, known) {
                    Some(focus) => {
                        membership_changed |= self.siblings != focus.windows;
                        self.focused = focus.id;
                        self.focused_owner = focus.owner;
                        self.siblings = focus.windows;
                        if let Some(target) = focus.target {
                            self.admit(target);
                        } else if let Some(window) = self.windows.get_mut(&focus.id) {
                            window.target = None;
                        }
                    }
                    None => recovery |= FOCUS,
                }
            }
        }
        if TRACE.load(Ordering::Relaxed) {
            let target = self.windows.get(&self.focused).and_then(|w| w.target);
            eprintln!("reconcile dirty={dirty} target={target:?}");
        }

        let style = self.config.style;
        let multi = if membership_changed
            || old != self.focused
            || dirty & (REDRAW | RESCAN | MEMBERSHIP) != 0
        {
            enabled
                && (global_inactive
                    || self.windows.values().any(|w| {
                        w.target.is_some()
                            && w.style != StylePatch::default()
                            && w.style.resolve(style).draws(false)
                    }))
        } else {
            self.multi
        };
        let id = self.focused;
        if multi != self.multi {
            if multi
                && old == id
                && let Some(window) = self.windows.get_mut(&id)
            {
                window.border = std::mem::take(&mut self.active);
            } else if !multi && let Some(window) = self.windows.get_mut(&id) {
                self.active = std::mem::take(&mut window.border);
            }
            self.multi = multi;
            MULTI.store(multi, Ordering::Release);
            dirty |= REDRAW;
            membership_changed = true;
        }
        let all = snapshot || dirty & REDRAW != 0;
        let prune = all || membership_changed || old != id || dirty & MEMBERSHIP != 0;
        if prune {
            self.windows.retain(|&wid, window| {
                if !global_inactive && wid != id && window.style == StylePatch::default() {
                    window.target = None;
                }
                if scope
                    && window.style != StylePatch::default()
                    && owner_of(wid).is_some_and(|owner| owner != window.owner)
                {
                    return false;
                }
                window.target.is_some() || window.style != StylePatch::default()
            });
        }

        let mut batch = border::Update::default();
        let areas = self
            .config
            .suppress_maximized
            .then(work_areas)
            .unwrap_or_default();
        let desired = |window: &Window, focused| {
            let target = window.target?;
            let style = window.style.resolve(style);
            (enabled
                && !suspended
                && target.scale > 0.
                && style.draws(focused)
                && !self.overview.covers(target.frame)
                && !maximized(target.frame, &areas))
            .then_some((target, style, focused))
        };
        let reorder = |wid| {
            wid == id && dirty & ORDER != 0
                || events
                    .iter()
                    .any(|&(id, flags)| id == wid && flags & ORDER != 0)
        };
        let mut error = None;
        let mut render = |wid, window: &mut Window| {
            let desired = desired(window, wid == id);
            if desired.is_none() {
                window.border = border::Border::default();
            } else if let Err(cause) = window.border.reconcile(desired, reorder(wid), &mut batch) {
                error.get_or_insert(cause);
            }
        };
        if !multi {
            if let Err(cause) = self.active.reconcile(
                self.windows
                    .get(&id)
                    .and_then(|window| desired(window, true)),
                reorder(id),
                &mut batch,
            ) {
                error = Some(cause);
            }
            if all {
                for window in self.windows.values_mut() {
                    window.border = border::Border::default();
                }
            }
            if !enabled {
                self.active = border::Border::default();
            }
        } else if all || suspended || !enabled {
            for (&wid, window) in &mut self.windows {
                render(wid, window);
            }
        } else {
            let focus = std::iter::once(id)
                .chain((old != id).then_some(old))
                .filter(|wid| !events.iter().any(|&(id, _)| id == *wid));
            for wid in events.iter().map(|&(wid, _)| wid).chain(focus) {
                if let Some(window) = self.windows.get_mut(&wid) {
                    render(wid, window);
                }
            }
        }
        batch.commit();
        if let Some(error) = error {
            eprintln!("riftborders: {error}");
            recovery |= REDRAW | ORDER;
        }
        let subscription =
            (membership_changed || old != id || dirty & (REDRAW | MEMBERSHIP | RETRY) != 0).then(
                || {
                    let mut ids = Vec::new();
                    if enabled {
                        if id != 0 {
                            ids.push(id);
                        }
                        ids.extend(self.siblings.iter().copied().filter(|&wid| wid != id));
                        ids.extend(
                            self.windows.keys().copied().filter(|wid| {
                                *wid != id && self.siblings.binary_search(wid).is_err()
                            }),
                        );
                    }
                    ids
                },
            );
        if let Err(error) = self
            .notifications
            .track(if enabled { id } else { 0 }, subscription)
        {
            eprintln!("riftborders: {error}");
            recovery |= FOCUS;
        }
        if recovery != 0 && dirty & RETRY == 0 {
            self.retry_bits |= recovery;
            if self.retry.is_none() {
                self.retry = timer(RETRY, 0.03);
            }
        }
    }
}

fn reply_reload(reply: Option<Reply>, result: Result<String>) {
    if let Some((socket, path)) = reply {
        commands::respond(&socket, &path, result);
    } else if let Err(error) = result {
        eprintln!("riftborders: reload: {error}");
    }
}

fn timer(bits: u32, delay: f64) -> Option<CFRetained<CFRunLoopTimer>> {
    unsafe extern "C-unwind" fn fire(_: *mut CFRunLoopTimer, info: *mut std::ffi::c_void) {
        request(info as usize as u32);
    }
    let mut context = CFRunLoopTimerContext {
        version: 0,
        info: bits as usize as *mut _,
        retain: None,
        release: None,
        copyDescription: None,
    };
    unsafe {
        let timer = CFRunLoopTimer::new(
            None,
            CFAbsoluteTimeGetCurrent() + delay,
            0.,
            0,
            0,
            Some(fire),
            &mut context,
        )?;
        CFRunLoop::current()?.add_timer(Some(&timer), kCFRunLoopCommonModes);
        Some(timer)
    }
}

fn reconcile(state: &mut State) {
    trace_pending();
    let (dirty, events) = take_pending();
    state.update(dirty, events);
}
unsafe extern "C-unwind" fn perform(info: *mut std::ffi::c_void) {
    let state = unsafe { &mut *info.cast::<State>() };
    objc2::rc::autoreleasepool(|_| reconcile(state));
}
pub(super) fn run(
    home: &Path,
    path: Option<&Path>,
    options: &[String],
    socket: PathBuf,
    legacy: bool,
) -> Result<()> {
    if !border::supported() {
        return Err("SkyLight direct layer windows are unavailable on this system".into());
    }
    TRACE.store(
        std::env::var_os("RIFTBORDERS_TRACE").is_some(),
        Ordering::Relaxed,
    );
    let runloop = CFRunLoop::current().ok_or("no run loop")?;
    let watch = match Watch::new(Config::candidates(home, path, legacy)?, &runloop) {
        Ok(watch) => Some(watch),
        Err(error) => {
            eprintln!("riftborders: config watch unavailable: {error}");
            None
        }
    };
    let mut state = Box::new(State {
        config: Config::load(home, path, options, legacy)?,
        source: std::sync::Arc::new(ConfigSource {
            home: home.to_owned(),
            path: path.map(std::path::absolute).transpose()?,
            options: options.to_vec(),
            legacy,
        }),
        runtime: Vec::new(),
        watch,
        notifications: Notifications::new()?,
        active: border::Border::default(),
        windows: HashMap::new(),
        focused: 0,
        focused_owner: 0,
        multi: false,
        spaces: Spaces::default(),
        siblings: Vec::new(),
        overview: MissionControl::default(),
        reload: None,
        queued_reload: None,
        retry_bits: 0,
        retry: None,
        overview_check: None,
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
    unsafe {
        runloop.add_source(Some(&source), kCFRunLoopCommonModes);
    }
    let _commands = Commands::new(socket, &runloop, &mut state)?;
    let _signals = Signals::new(&runloop)?;
    let _events = EventPort::new(&runloop)?;
    let _system = system::SystemNotifications::new();
    install_wake(&source, &runloop);
    reconcile(&mut state);
    CFRunLoop::run();
    clear_wake();
    source.invalidate();
    drop(_commands);
    drop(state);
    Ok(())
}
