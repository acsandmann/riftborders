mod border;
mod skylight;
use objc2_core_foundation::*;
use serde::Deserialize;
use std::{
    os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
    path::PathBuf,
    sync::atomic::Ordering,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    width: f64,
    corner_radius: f64,
    color: String,
    #[serde(skip)]
    rgba: [f64; 4],
}
impl Default for Config {
    fn default() -> Self {
        Self {
            width: 3.,
            corner_radius: 10.,
            color: "#39a7ffff".into(),
            rgba: [0.; 4],
        }
    }
}
impl Config {
    fn parse(text: &str) -> Result<Self> {
        let mut c: Self = toml::from_str(text)?;
        if !c.width.is_finite()
            || !(0.1..=100.).contains(&c.width)
            || !c.corner_radius.is_finite()
            || !(0.0..=500.).contains(&c.corner_radius)
        {
            return Err("width must be 0.1–100 and corner_radius 0–500".into());
        }
        let hex = c
            .color
            .strip_prefix('#')
            .ok_or("color requires #RRGGBB or #RRGGBBAA")?;
        if !matches!(hex.len(), 6 | 8) || !hex.is_ascii() {
            return Err("invalid color".into());
        }
        let value = u32::from_str_radix(hex, 16)?;
        let value = if hex.len() == 6 {
            (value << 8) | 255
        } else {
            value
        };
        c.rgba = std::array::from_fn(|i| ((value >> ((3 - i) * 8)) & 255) as f64 / 255.);
        Ok(c)
    }
}
struct State {
    notifications: skylight::Notifications,
    border: border::Border,
    target: Option<skylight::Target>,
}
impl State {
    fn update(&mut self) -> Result<()> {
        let dirty = skylight::DIRTY.swap(0, Ordering::Acquire);
        if dirty == 0 {
            return Ok(());
        }
        if dirty & 8 != 0 {
            skylight::invalidate_displays();
        }
        if dirty & 16 != 0 {
            self.border.update(None, false)?;
            self.border.invalidate();
            self.notifications.track(0)?;
            self.target = None;
        }
        let target = if skylight::SLEEPING.load(Ordering::Acquire) {
            None
        } else if dirty & 2 != 0 {
            skylight::focused(self.border.id())
        } else {
            self.target.and_then(skylight::refresh)
        };
        if target.map(|t| t.id) != self.target.map(|t| t.id) {
            self.notifications.track(target.map_or(0, |t| t.id))?;
        }
        if skylight::TRACE.load(Ordering::Relaxed) {
            eprintln!("reconcile dirty={dirty} target={target:?}");
        }
        self.border.update(target, dirty & 4 != 0)?;
        self.target = target;
        Ok(())
    }
}
unsafe extern "C-unwind" fn perform(
    _: *mut CFRunLoopObserver,
    _: CFRunLoopActivity,
    info: *mut std::ffi::c_void,
) {
    let state = unsafe { &mut *info.cast::<State>() };
    objc2::rc::autoreleasepool(|_| {
        if let Err(e) = state.update() {
            eprintln!("riftborders: {e}");
            let _ = state.border.update(None, false);
        }
    });
}
unsafe extern "C-unwind" fn source_ready(_: *mut std::ffi::c_void) {}
fn run() -> Result<()> {
    let mut path = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|p| p.join(".config/riftborders/config.toml"));
    let mut explicit = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "riftborders [--config PATH]\nFocused window borders; no Accessibility permission required.\nConfig: ~/.config/riftborders/config.toml"
                );
                return Ok(());
            }
            "--version" | "-V" => {
                println!("riftborders {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--config" => {
                path = Some(args.next().ok_or("--config needs a path")?.into());
                explicit = true;
            }
            _ => return Err(format!("unknown argument: {arg}").into()),
        }
    }
    let text = match path {
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => t,
            Err(e) if !explicit && e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        },
        None => String::new(),
    };
    skylight::TRACE.store(
        std::env::var_os("RIFTBORDERS_TRACE").is_some(),
        Ordering::Relaxed,
    );
    let config = Config::parse(&text)?;
    let border = border::Border::new(config)?;
    skylight::OWN.store(border.id(), Ordering::Relaxed);
    let mut state = Box::new(State {
        border,
        notifications: skylight::Notifications::new()?,
        target: None,
    });
    let runloop = CFRunLoop::current().ok_or("no run loop")?;
    let mut context = CFRunLoopSourceContext {
        version: 0,
        info: std::ptr::null_mut(),
        retain: None,
        release: None,
        copyDescription: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: Some(source_ready),
    };
    let source =
        unsafe { CFRunLoopSource::new(None, 0, &mut context) }.ok_or("no run loop source")?;
    unsafe {
        runloop.add_source(Some(&source), kCFRunLoopCommonModes);
    }
    let _signals = Signals::new(&runloop)?;
    let _events = skylight::EventPort::new(&runloop)?;
    let mut observer_context = CFRunLoopObserverContext {
        version: 0,
        info: (&mut *state as *mut State).cast(),
        retain: None,
        release: None,
        copyDescription: None,
    };
    let observer = unsafe {
        CFRunLoopObserver::new(
            None,
            CFRunLoopActivity::BeforeWaiting.0,
            true,
            0,
            Some(perform),
            &mut observer_context,
        )
    }
    .ok_or("run loop observer")?;
    unsafe {
        runloop.add_observer(Some(&observer), kCFRunLoopCommonModes);
    }
    skylight::install_wake(&source, &runloop);
    let result = state.update();
    if result.is_ok() {
        CFRunLoop::run();
    }
    skylight::clear_wake();
    observer.invalidate();
    source.invalidate();
    drop(state);
    result
}
fn main() {
    if let Err(e) = objc2::rc::autoreleasepool(|_| run()) {
        eprintln!("riftborders: {e}");
        std::process::exit(1);
    }
}

// A self-pipe keeps all CF calls out of the POSIX signal handler.
static SIGNAL_FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
extern "C" fn terminate(_: i32) {
    let fd = SIGNAL_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        unsafe {
            libc::write(fd, b"x".as_ptr().cast(), 1);
        }
    }
}
unsafe extern "C-unwind" fn signal_ready(
    _: *mut CFFileDescriptor,
    _: usize,
    _: *mut std::ffi::c_void,
) {
    if let Some(rl) = CFRunLoop::current() {
        rl.stop();
    }
}
struct Signals {
    descriptor: CFRetained<CFFileDescriptor>,
    write: OwnedFd,
    old_int: libc::sighandler_t,
    old_term: libc::sighandler_t,
}
impl Signals {
    fn new(rl: &CFRunLoop) -> Result<Self> {
        let mut fds = [0; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        unsafe {
            libc::fcntl(write.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK);
            libc::fcntl(write.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(read.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        }
        let descriptor = unsafe {
            CFFileDescriptor::new(
                None,
                read.as_raw_fd(),
                true,
                Some(signal_ready),
                std::ptr::null(),
            )
        }
        .ok_or("signal descriptor")?;
        let _ = read.into_raw_fd();
        let source = CFFileDescriptor::new_run_loop_source(None, Some(&descriptor), 0)
            .ok_or("signal source")?;
        unsafe {
            rl.add_source(Some(&source), kCFRunLoopCommonModes);
        }
        descriptor.enable_call_backs(kCFFileDescriptorReadCallBack);
        SIGNAL_FD.store(write.as_raw_fd(), Ordering::Relaxed);
        let old_int = unsafe { libc::signal(libc::SIGINT, terminate as *const () as usize) };
        let old_term = unsafe { libc::signal(libc::SIGTERM, terminate as *const () as usize) };
        Ok(Self {
            descriptor,
            write,
            old_int,
            old_term,
        })
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        debug_assert!(self.write.as_raw_fd() >= 0);
        SIGNAL_FD.store(-1, Ordering::Relaxed);
        self.descriptor.invalidate();
        unsafe {
            libc::signal(libc::SIGINT, self.old_int);
            libc::signal(libc::SIGTERM, self.old_term);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn config_contract() {
        let c = super::Config::parse("color = '#ff000080'\nwidth = 4").unwrap();
        assert_eq!(c.rgba, [1., 0., 0., 128. / 255.]);
        for text in [
            "width = -1",
            "width = nan",
            "color = '#oops'",
            "unknown = 1",
        ] {
            assert!(super::Config::parse(text).is_err());
        }
    }
}
