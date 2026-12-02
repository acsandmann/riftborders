use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{FOCUS, ORDER, OVERVIEW, RESCAN, request};

pub const APPEARANCE: u32 = 1 << 11;
pub static LOCKED: AtomicBool = AtomicBool::new(false);

thread_local! { static COLORS: Cell<Option<(u32, bool)>> = const { Cell::new(None) }; }

pub fn invalidate_appearance() { COLORS.set(None); }
pub fn colors() -> (u32, bool) {
    if let Some(colors) = COLORS.get() {
        return colors;
    }
    let mut dark = false;
    let accent = unsafe { super::ffi::rb_system_colors(&mut dark) };
    COLORS.set(Some((accent, dark)));
    (accent, dark)
}

#[unsafe(no_mangle)]
extern "C" fn rb_screen_locked(locked: bool) {
    LOCKED.store(locked, Ordering::Release);
    request(if locked {
        FOCUS
    } else {
        FOCUS | ORDER | RESCAN | OVERVIEW
    });
}

#[unsafe(no_mangle)]
extern "C" fn rb_appearance_changed() { request(APPEARANCE); }

pub fn event_sources(
    fd: i32,
    capabilities: &mut u32,
) -> crate::Result<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    use std::ffi::{CStr, c_char};

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    unsafe extern "C" {
        fn rb_open_sources(
            connection: i32,
            fd: i32,
            command: extern "C" fn(),
            stop: extern "C" fn(),
            capabilities: &mut u32,
            error: &mut *const c_char,
        ) -> Option<Retained<AnyObject>>;
    }
    extern "C" fn command() { request(crate::commands::COMMAND); }
    extern "C" fn stop() { request(crate::commands::STOP); }
    let mut error = c"cannot install event sources".as_ptr();
    unsafe {
        rb_open_sources(
            *super::ffi::G_CONNECTION,
            fd,
            command,
            stop,
            capabilities,
            &mut error,
        )
        .ok_or_else(|| CStr::from_ptr(error).to_string_lossy().into_owned().into())
    }
}
