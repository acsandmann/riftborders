use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2_app_kit::{NSColor, NSColorSpace};
use objc2_core_foundation::*;

use super::{FOCUS, ORDER, OVERVIEW, RESCAN, request};

const LOCK: &str = "com.apple.screenIsLocked";
const UNLOCK: &str = "com.apple.screenIsUnlocked";
pub const APPEARANCE: u32 = 1 << 11;
pub static LOCKED: AtomicBool = AtomicBool::new(false);
static OBSERVER: u8 = 0;

thread_local! {
    static COLORS: Cell<Option<(u32, bool)>> = const { Cell::new(None) };
}

pub fn invalidate_appearance() { COLORS.set(None); }
pub fn colors() -> (u32, bool) {
    if let Some(colors) = COLORS.get() {
        return colors;
    }
    let key = CFString::from_static_str("AppleInterfaceStyle");
    let dark = unsafe {
        CFPreferencesSynchronize(
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost,
        );
        CFPreferencesCopyValue(
            &key,
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost,
        )
    }
    .and_then(|value| value.downcast::<CFString>().ok())
    .is_some_and(|value| *value == *CFString::from_static_str("Dark"));
    let accent = NSColor::controlAccentColor()
        .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
        .map_or(0xff007aff, |c| {
            let byte = |x: f64| (x.clamp(0., 1.) * 255.).round() as u8;
            u32::from_be_bytes([
                255,
                byte(c.redComponent()),
                byte(c.greenComponent()),
                byte(c.blueComponent()),
            ])
        });
    COLORS.set(Some((accent, dark)));
    (accent, dark)
}

pub struct SystemNotifications(CFRetained<CFNotificationCenter>);
impl SystemNotifications {
    pub fn new() -> Option<Self> {
        let center = CFNotificationCenter::distributed_center()?;
        for name in [
            LOCK,
            UNLOCK,
            "AppleInterfaceThemeChangedNotification",
            "AppleColorPreferencesChangedNotification",
        ] {
            unsafe {
                center.add_observer(
                    (&OBSERVER as *const u8).cast(),
                    Some(changed),
                    Some(&CFString::from_static_str(name)),
                    std::ptr::null(),
                    CFNotificationSuspensionBehavior::DeliverImmediately,
                );
            }
        }
        Some(Self(center))
    }
}
impl Drop for SystemNotifications {
    fn drop(&mut self) { unsafe { self.0.remove_every_observer((&OBSERVER as *const u8).cast()) }; }
}

unsafe extern "C-unwind" fn changed(
    _: *mut CFNotificationCenter,
    _: *mut c_void,
    name: *const CFString,
    _: *const c_void,
    _: *const CFDictionary,
) {
    let Some(name) = (unsafe { name.as_ref() }) else {
        return;
    };
    if *name == *CFString::from_static_str(LOCK) {
        LOCKED.store(true, Ordering::Release);
        request(FOCUS);
    } else if *name == *CFString::from_static_str(UNLOCK) {
        LOCKED.store(false, Ordering::Release);
        request(FOCUS | ORDER | RESCAN | OVERVIEW);
    } else {
        request(APPEARANCE);
    }
}
