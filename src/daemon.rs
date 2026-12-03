mod control;
mod desktop;
mod redraw;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2_core_foundation::*;

use crate::commands::{self, Commands};
use crate::config::Style;
use crate::skylight::*;
use crate::{Config, Result, border};

const DEFERRED: u32 = 1 << 13;
const RETRY: u32 = 1 << 14;

#[derive(Default)]
struct State {
    config: Config,
    path: PathBuf,
    explicit: bool,
    legacy: bool,
    options: Vec<String>,
    notifications: Notifications,
    spaces: Spaces,
    overview: MissionControl,
    focus: Focus,
    targets: HashMap<u32, Target>,
    overrides: HashMap<u32, (i32, Style)>,
    borders: HashMap<u32, border::Border>,
    deferred: u32,
}

impl State {
    fn update(&mut self, batch: &mut Batch) {
        batch.prepare(&mut self.deferred);
        if batch.events.is_empty() && batch.dirty == 0 {
            return;
        }

        let drawable = self.config.enabled && system::desktop_awake();
        let old_focus = self.focus.id;
        if !batch.geometry_only() {
            self.refresh_desktop(batch, old_focus, drawable);
            if batch.has(INVALIDATE) || !self.config.enabled {
                self.borders.clear();
            }
            if self.config.enabled {
                self.plan_redraw(batch, old_focus, drawable);
            }
        }
        if self.config.enabled {
            self.draw_borders(batch, drawable);
        }
        if batch.failed && !batch.has(RETRY) {
            self.schedule(RETRY);
        }
    }

    fn schedule(&mut self, flag: u32) {
        if self.deferred == 0 {
            let when = Duration::from_millis(40).try_into().unwrap();
            DispatchQueue::main().after(when, || request(DEFERRED)).unwrap();
        }
        self.deferred |= flag;
    }
}

// Reuse both buffers between run-loop turns. Native callbacks enqueue into a
// separate buffer so a new event cannot change the batch being processed.
#[derive(Default)]
struct Batch {
    dirty: u32,
    events: Vec<(u32, u32)>,
    inspect: Vec<u32>,
    failed: bool,
}
impl Batch {
    fn receive(&mut self) {
        self.events.clear();
        loop {
            self.dirty = take_pending(&mut self.events);
            if self.dirty != 0 || !self.events.is_empty() {
                return;
            }
            // Sleep until macOS delivers a socket, timer, or WindowServer event.
            objc2::rc::autoreleasepool(|_| {
                CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, f64::MAX, true)
            });
        }
    }

    fn prepare(&mut self, deferred: &mut u32) {
        self.events.retain(|&(id, flags)| !overlay_event(id, flags));
        self.inspect.clear();
        self.failed = false;
        if self.has(DEFERRED) {
            self.dirty |= std::mem::take(deferred);
        }
        if self.has(RETRY) {
            self.dirty |= RESCAN | FOCUS | ORDER;
        }
        if self.has(system::APPEARANCE) {
            system::invalidate_appearance();
            self.dirty |= RESCAN;
        }
        if self.has(DISPLAYS_CHANGED) {
            invalidate_displays();
        }
    }

    fn geometry_only(&self) -> bool {
        self.dirty == 0 && self.events.iter().all(|&(_, flags)| flags == GEOMETRY)
    }

    fn has(&self, flags: u32) -> bool { self.dirty & flags != 0 }
}

pub(super) fn run(
    home: &Path,
    path: Option<&Path>,
    options: &[String],
    socket: PathBuf,
    legacy: bool,
) -> Result<()> {
    TRACE.store(
        std::env::var_os("RIFTBORDERS_TRACE").is_some(),
        Ordering::Relaxed,
    );
    let runloop = CFRunLoop::current().ok_or("no run loop")?;
    let _events = EventPort::new(&runloop)?;
    if !objc2_app_kit::NSApplication::load() {
        return Err("AppKit initialization failed".into());
    }
    let commands = Commands::new(socket)?;
    let _watch = commands::source::Watch::new(commands.socket.try_clone()?.into());
    let _system = system::SystemNotifications::new();
    let config_path = Config::path(home, path)?;
    let mut state = State {
        config: Config::read(&config_path, path.is_some(), options, legacy)?,
        path: config_path,
        explicit: path.is_some(),
        options: options.to_vec(),
        legacy,
        notifications: Notifications::new()?,
        ..State::default()
    };
    let mut batch = Batch::default();
    loop {
        batch.receive();
        if batch.has(commands::STOP) {
            return Ok(());
        }
        objc2::rc::autoreleasepool(|_| {
            if batch.has(commands::COMMAND) {
                commands.serve(|message| state.command(message));
                batch.dirty &= !commands::COMMAND;
            }
            state.update(&mut batch);
        });
    }
}
