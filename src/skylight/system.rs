use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2_app_kit::{NSColor, NSColorSpace};
use objc2_core_foundation::*;

use super::{FOCUS, ORDER, OVERVIEW, RESCAN, request};

pub const APPEARANCE: u32 = 1 << 11;
pub fn desktop_awake() -> bool {
    !super::SLEEPING.load(Ordering::Acquire) && !LOCKED.load(Ordering::Acquire)
}

static LOCKED: AtomicBool = AtomicBool::new(false);
// Core Foundation passes each registration's observer pointer back unchanged.
static OBSERVERS: [(&str, Option<bool>, u32); 4] = [
    ("com.apple.screenIsLocked", Some(true), FOCUS),
    (
        "com.apple.screenIsUnlocked",
        Some(false),
        FOCUS | ORDER | RESCAN | OVERVIEW,
    ),
    ("AppleInterfaceThemeChangedNotification", None, APPEARANCE),
    ("AppleColorPreferencesChangedNotification", None, APPEARANCE),
];

thread_local! { static COLORS: Cell<Option<(u32, bool)>> = const { Cell::new(None) }; }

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
        for observer in &OBSERVERS {
            unsafe {
                center.add_observer(
                    std::ptr::from_ref(observer).cast(),
                    Some(changed),
                    Some(&CFString::from_static_str(observer.0)),
                    std::ptr::null(),
                    CFNotificationSuspensionBehavior::DeliverImmediately,
                );
            }
        }
        Some(Self(center))
    }
}
impl Drop for SystemNotifications {
    fn drop(&mut self) {
        for observer in &OBSERVERS {
            unsafe { self.0.remove_every_observer(std::ptr::from_ref(observer).cast()) };
        }
    }
}

unsafe extern "C-unwind" fn changed(
    _: *mut CFNotificationCenter,
    observer: *mut c_void,
    _: *const CFString,
    _: *const c_void,
    _: *const CFDictionary,
) {
    let (_, locked, flags) = unsafe { *observer.cast::<(&str, Option<bool>, u32)>() };
    if let Some(locked) = locked {
        LOCKED.store(locked, Ordering::Release);
    }
    request(flags);
}
