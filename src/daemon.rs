mod control;
mod desktop;
mod redraw;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2_core_foundation::CFRunLoop;

use crate::commands::{self, CommandSocket};
use crate::config::{Style, StylePatch};
use crate::skylight::*;
use crate::{Config, Result, border};

const DEFERRED: u32 = 1 << 13;
const SUBSCRIPTIONS: u32 = 1 << 14;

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

        let drawable = self.config.enabled && system::desktop_awake();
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
        if !deferred {
            if drawable && changes.any(FOCUS | RESCAN | ORDER) {
                retry |= FOCUS;
            }
            if retry != 0 {
                self.schedule(retry);
            }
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
    let commands = CommandSocket::bind(socket)?;
    commands.socket.set_nonblocking(true)?;
    let _watch = commands::source::CommandSources::new(commands.socket.try_clone()?.into());
    let _system =
        system::SystemNotifications::new().ok_or("system notification center unavailable")?;
    let mut state = State {
        config,
        source,
        notifications: Notifications::new()?,
        ..Default::default()
    };
    let mut changes = Changes::default();
    loop {
        changes.receive();
        if changes.any(commands::STOP) {
            return Ok(());
        }
        objc2::rc::autoreleasepool(|_| {
            if changes.any(commands::COMMAND) {
                commands.serve(|message| state.command(message));
                changes.desktop &= !commands::COMMAND;
            }
            state.update(&mut changes);
        });
    }
}
