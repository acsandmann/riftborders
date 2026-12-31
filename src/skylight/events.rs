use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use objc2_app_kit::{NSColor, NSColorSpace};
use objc2_core_foundation::*;
use objc2_core_graphics::{
    CGDisplayChangeSummaryFlags, CGDisplayRegisterReconfigurationCallback,
    CGDisplayRemoveReconfigurationCallback, CGError, CGSessionCopyCurrentDictionary,
};

use super::{
    G_CONNECTION, SLEventCreateNextEvent, SLSGetEventPort, SLSRegisterConnectionNotifyProc,
    SLSRegisterNotifyProc, SLSRemoveConnectionNotifyProc, SLSRemoveNotifyProc,
    SLSRequestNotificationsForWindows, is_own, is_own_main,
};

pub const GEOMETRY: u32 = 1 << 0;
pub const FOCUS: u32 = 1 << 1;
pub const ORDER: u32 = 1 << 2;
pub const DISPLAYS_CHANGED: u32 = 1 << 3;
pub const INVALIDATE: u32 = 1 << 4;
pub const OVERVIEW: u32 = 1 << 5;
pub const RESCAN: u32 = 1 << 6;
pub const MEMBERSHIP: u32 = 1 << 7;
pub const DESTROYED: u32 = 1 << 8;
pub const CREATED: u32 = 1 << 9;
pub const LOST_LIFECYCLE: u32 = 1 << 10;
pub const APPEARANCE: u32 = 1 << 11;
pub const RESIZED: u32 = 1 << 12;
pub const DEFERRED: u32 = 1 << 13;
pub const SUBSCRIPTIONS: u32 = 1 << 14;
pub const REPLACED: u32 = 1 << 15;
pub const REMOVED: u32 = 1 << 16;
pub const COMMAND: u32 = 1 << 17;
pub const STOP: u32 = 1 << 18;
pub const ACTIVATED: u32 = 1 << 19;
pub const CHECK_SIBLINGS: u32 = 1 << 20;

static MOTION: AtomicU64 = AtomicU64::new(0);
const TRACK_INACTIVE: u64 = 1 << 32;
pub static TRACE: AtomicBool = AtomicBool::new(false);
const MAX_PENDING_WINDOWS: usize = 1024;

#[derive(Default)]
pub struct Changes {
    pub desktop: u32,
    pub windows: Vec<WindowChange>,
}

#[derive(Clone, Copy)]
pub struct WindowChange {
    pub id: u32,
    pub flags: u32,
}

impl Changes {
    pub fn receive(&mut self) {
        self.windows.clear();
        loop {
            let mut pending = PENDING.lock().unwrap();
            if pending.desktop != 0 || !pending.windows.is_empty() {
                std::mem::swap(self, &mut pending);
                pending.desktop = 0;
                return;
            }
            drop(pending);
            objc2::rc::autoreleasepool(|_| {
                CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, f64::MAX, true)
            });
        }
    }

    pub(crate) fn push(&mut self, change: WindowChange) {
        let WindowChange { id, flags } = change;
        let index = match self.index(id) {
            Ok(index) => {
                let old = &mut self.windows[index].flags;
                if flags & DESTROYED != 0 {
                    *old = 0;
                } else if flags & REMOVED != 0 {
                    *old &= !CREATED;
                } else if flags & CREATED != 0 && *old & DESTROYED != 0 {
                    *old |= REPLACED;
                }
                *old |= flags;
                return;
            }
            Err(index) => index,
        };
        if self.windows.len() < MAX_PENDING_WINDOWS {
            self.windows.insert(index, change);
            return;
        }
        self.desktop |= DESKTOP_CHANGED;
        if flags & DESTROYED == 0 {
            return;
        }
        // Preserve close evidence before reconstructible window updates.
        if let Some(replace) = self.windows.iter().rposition(|event| event.flags & DESTROYED == 0) {
            self.windows.remove(replace);
            self.windows.insert(self.index(id).unwrap_err(), change);
        } else {
            self.desktop |= LOST_LIFECYCLE;
        }
    }

    fn index(&self, id: u32) -> Result<usize, usize> {
        self.windows.binary_search_by_key(&id, |event| event.id)
    }

    pub fn window_flags(&self, id: u32) -> u32 {
        self.index(id).map_or(0, |index| self.windows[index].flags)
    }

    pub fn any(&self, flags: u32) -> bool { self.desktop & flags != 0 }
}

static PENDING: std::sync::Mutex<Changes> = std::sync::Mutex::new(Changes {
    desktop: FOCUS | OVERVIEW | RESCAN,
    windows: Vec::new(),
});

thread_local! {
    static DRAINING: Cell<bool> = const { Cell::new(false) };
    static DRAIN_WOKE: Cell<bool> = const { Cell::new(false) };
}

fn enqueue(bits: u32, window: Option<WindowChange>) {
    let mut pending = PENDING.lock().unwrap();
    let wake = pending.desktop == 0 && pending.windows.is_empty();
    pending.desktop |= bits;
    if let Some(window) = window {
        pending.push(window);
    }
    if wake {
        if DRAINING.get() {
            DRAIN_WOKE.set(true);
        } else {
            // Post a main-queue source so the outer event pump wakes for cross-thread callbacks.
            dispatch2::DispatchQueue::main().exec_async(|| {});
        }
    }
}

pub fn request(bits: u32) { enqueue(bits, None); }

const DESKTOP_CHANGED: u32 = FOCUS | ORDER | OVERVIEW | RESCAN;
const WOKE: u32 = DESKTOP_CHANGED | DISPLAYS_CHANGED | INVALIDATE;
const REORDER: u32 = 808;

const GLOBAL: u8 = 1;
const REQUIRED: u8 = 2;

// Table order determines the status capability mask. Payload offsets are in bytes.
struct Notice(u32, u8, Option<usize>, u32);
static NOTICES: &[Notice] = &[
    Notice(102, 0, None, FOCUS | DISPLAYS_CHANGED), // sleep
    Notice(103, 0, None, WOKE),
    Notice(804, REQUIRED, Some(0), MEMBERSHIP | DESTROYED),
    Notice(806, REQUIRED, Some(0), GEOMETRY),
    Notice(807, REQUIRED, Some(0), GEOMETRY | RESIZED),
    Notice(REORDER, REQUIRED, Some(0), ORDER),
    Notice(811, 0, Some(0), ORDER),
    Notice(815, REQUIRED, Some(0), MEMBERSHIP),
    Notice(816, REQUIRED, Some(0), MEMBERSHIP),
    Notice(1322, GLOBAL, Some(0), FOCUS),
    Notice(1325, REQUIRED | GLOBAL, Some(8), CREATED | MEMBERSHIP),
    Notice(1326, REQUIRED | GLOBAL, Some(8), REMOVED | MEMBERSHIP),
    Notice(1329, 0, None, DESKTOP_CHANGED),
    Notice(1334, 0, None, FOCUS),
    Notice(1335, 0, None, FOCUS),
    Notice(1401, REQUIRED | GLOBAL, None, DESKTOP_CHANGED),
    Notice(1508, REQUIRED | GLOBAL, None, FOCUS),
];

fn window_id(offset: usize, bytes: &[u8]) -> Option<u32> {
    let id = u32::from_ne_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?);
    (id != 0).then_some(id)
}

// Connection-local and global registration use different callback ABIs.
extern "C" fn callback(event: u32, data: *mut c_void, len: usize, context: *mut c_void, _: i32) {
    global_callback(event, data, len, context);
}

extern "C" fn global_callback(event: u32, data: *mut c_void, len: usize, context: *mut c_void) {
    let &Notice(_, _, offset, flags) = unsafe { &*context.cast::<Notice>() };
    let Some(offset) = offset else {
        return request(flags);
    };
    let id = (!data.is_null() && len >= offset + 4)
        .then(|| unsafe { std::slice::from_raw_parts(data.cast::<u8>(), offset + 4) })
        .and_then(|bytes| window_id(offset, bytes));
    let Some(id) = id else {
        return match flags {
            FOCUS => request(FOCUS),
            _ if flags & GEOMETRY != 0 => (),
            _ if flags & DESTROYED != 0 => request(DESKTOP_CHANGED | LOST_LIFECYCLE),
            _ => request(DESKTOP_CHANGED),
        };
    };
    let motion = MOTION.load(Ordering::Relaxed);
    let focused = id == motion as u32;
    let own = if DRAINING.get() {
        is_own_main(id)
    } else {
        is_own(id)
    };
    if flags & GEOMETRY != 0 && !focused && motion & TRACK_INACTIVE == 0 || own {
        return;
    }
    if TRACE.load(Ordering::Relaxed) {
        eprintln!("event={event} wid={id}");
    }
    if flags == FOCUS {
        return request(FOCUS);
    }
    // Raising the focused window only invalidates its overlay's order.
    let refocus =
        event == REORDER && !focused || focused && flags & MEMBERSHIP != 0 && flags & CREATED == 0;
    enqueue(if refocus { FOCUS } else { 0 }, Some(WindowChange { id, flags }));
}

unsafe extern "C-unwind" fn display_changed(
    _: u32,
    flags: CGDisplayChangeSummaryFlags,
    _: *mut c_void,
) {
    // A position-only move queued with the previous display seed may be discarded.
    if !flags.contains(CGDisplayChangeSummaryFlags::BeginConfigurationFlag) {
        request(WOKE);
    }
}

unsafe extern "C-unwind" fn drain_events(
    _: *mut CFMachPort,
    _: *mut c_void,
    _: isize,
    _: *mut c_void,
) {
    // Dequeuing native events also delivers connection notification callbacks.
    DRAINING.set(true);
    DRAIN_WOKE.set(false);
    while unsafe { SLEventCreateNextEvent(*G_CONNECTION) }.is_some() {}
    DRAINING.set(false);
    if DRAIN_WOKE.replace(false)
        && let Some(runloop) = CFRunLoop::current()
    {
        runloop.stop();
    }
}

pub struct EventPort(CFRetained<CFMachPort>);

impl EventPort {
    pub fn new(runloop: &CFRunLoop) -> crate::Result<Self> {
        let mut port = 0;
        if unsafe { SLSGetEventPort(*G_CONNECTION, &mut port) } != 0 {
            return Err("SkyLight event port unavailable".into());
        }
        let raw = unsafe {
            CFMachPort::with_port(None, port, Some(drain_events), std::ptr::null_mut(), &mut 0)
        };
        let port = Self(raw.ok_or("cannot wrap SkyLight event port")?);
        let source = CFMachPort::new_run_loop_source(None, Some(&port.0), 0)
            .ok_or("SkyLight event source unavailable")?;
        unsafe { runloop.add_source(Some(&source), kCFRunLoopCommonModes) };
        Ok(port)
    }
}

impl Drop for EventPort {
    fn drop(&mut self) { self.0.invalidate(); }
}

fn subscription(notice: &'static Notice, register: bool) -> i32 {
    let &Notice(id, scope, ..) = notice;
    let context = std::ptr::from_ref(notice).cast_mut().cast();
    unsafe {
        match (scope & GLOBAL != 0, register) {
            (true, true) => SLSRegisterNotifyProc(global_callback, id, context),
            (true, false) => SLSRemoveNotifyProc(global_callback, id, context),
            (false, true) => SLSRegisterConnectionNotifyProc(*G_CONNECTION, callback, id, context),
            (false, false) => SLSRemoveConnectionNotifyProc(*G_CONNECTION, callback, id, context),
        }
    }
}

// SkyLight can delay its focus notification until the pointer leaves the Dock.
// Carbon delivers front-app switches through our existing main run loop.
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
        count: u32,
        types: *const [u32; 2],
        data: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn RemoveEventHandler(handler: *mut c_void) -> i32;
}

extern "C" fn front_switched(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> i32 {
    request(FOCUS | ACTIVATED);
    -9874 // eventNotHandledErr: let other handlers observe the switch.
}

#[derive(Default)]
pub struct Notifications {
    activation: *mut c_void,
    registered: u32,
    display: bool,
    system: Option<CFRetained<CFNotificationCenter>>,
    tracked: Vec<u32>,
    next: Vec<u32>,
}
impl Notifications {
    pub fn new() -> crate::Result<Self> {
        let mut guard = Self::default();
        // EventTypeSpec { kEventClassApplication, kEventAppFrontSwitched }
        let switched = [u32::from_be_bytes(*b"appl"), 7];
        let status = unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                front_switched,
                1,
                &switched,
                std::ptr::null_mut(),
                &mut guard.activation,
            )
        };
        if status != 0 {
            guard.activation = std::ptr::null_mut();
            eprintln!("riftborders: front-app observer unavailable ({status})");
        }
        for (index, event) in NOTICES.iter().enumerate() {
            let bit = 1 << index;
            match subscription(event, true) {
                0 => guard.registered |= bit,
                status if event.1 & REQUIRED != 0 => {
                    return Err(format!(
                        "required notification {} unavailable ({status})",
                        event.0
                    )
                    .into());
                }
                _ => {}
            }
        }
        let display = unsafe {
            CGDisplayRegisterReconfigurationCallback(Some(display_changed), std::ptr::null_mut())
        };
        if display != CGError::Success {
            return Err("display callback registration failed".into());
        }
        guard.display = true;
        let center = CFNotificationCenter::distributed_center()
            .ok_or("system notification center unavailable")?;
        unsafe {
            for name in [
                LOCK,
                UNLOCK,
                "AppleInterfaceThemeChangedNotification",
                "AppleColorPreferencesChangedNotification",
            ] {
                center.add_observer(
                    std::ptr::from_ref(&LOCKED).cast(),
                    Some(changed),
                    Some(&CFString::from_static_str(name)),
                    std::ptr::null(),
                    CFNotificationSuspensionBehavior::DeliverImmediately,
                );
            }
        }
        guard.system = Some(center);
        Ok(guard)
    }

    pub fn capabilities(&self) -> u32 { self.registered }

    pub fn tracks(&self, id: u32) -> bool { self.tracked.binary_search(&id).is_ok() }

    pub fn track(
        &mut self,
        focus: Option<u32>,
        inactive: bool,
        ids: impl Iterator<Item = u32>,
    ) -> bool {
        let scope = if inactive { TRACK_INACTIVE } else { 0 };
        MOTION.store(scope | u64::from(focus.unwrap_or(0)), Ordering::Release);
        self.next.clear();
        self.next.extend(ids);
        self.next.sort_unstable();
        self.next.dedup();
        const MAX_TRACKED: usize = 1024;
        if self.next.len() > MAX_TRACKED {
            self.next.truncate(MAX_TRACKED);
            if let Some(id) = focus
                && self.next.binary_search(&id).is_err()
            {
                self.next[MAX_TRACKED - 1] = id;
                self.next.sort_unstable();
            }
        }
        if self.tracked == self.next {
            return true;
        }
        let status = unsafe {
            SLSRequestNotificationsForWindows(
                *G_CONNECTION,
                self.next.as_ptr(),
                self.next.len() as i32,
            )
        };
        if status != 0 {
            return false;
        }
        std::mem::swap(&mut self.tracked, &mut self.next);
        true
    }
}
impl Drop for Notifications {
    fn drop(&mut self) {
        unsafe {
            if !self.activation.is_null() {
                RemoveEventHandler(self.activation);
            }
            if let Some(center) = &self.system {
                center.remove_every_observer(std::ptr::from_ref(&LOCKED).cast());
            }
            if self.display {
                CGDisplayRemoveReconfigurationCallback(Some(display_changed), std::ptr::null_mut());
            }
            SLSRequestNotificationsForWindows(*G_CONNECTION, std::ptr::null(), 0);
        }
        for (i, event) in NOTICES.iter().enumerate() {
            if self.registered & (1 << i) != 0 {
                subscription(event, false);
            }
        }
    }
}

pub fn desktop_awake(reconfigured: bool) -> bool {
    // A display can wake without a matching unlock notification.
    if reconfigured
        && LOCKED.load(Ordering::Acquire)
        && let Some(session) = CGSessionCopyCurrentDictionary()
    {
        let session = unsafe { CFRetained::cast_unchecked::<super::Dictionary>(session) };
        let locked = session
            .get(&CFString::from_static_str("CGSSessionScreenIsLocked"))
            .and_then(|value| value.downcast::<CFBoolean>().ok())
            .is_some_and(|value| value.as_bool());
        LOCKED.store(locked, Ordering::Release);
    }
    !LOCKED.load(Ordering::Acquire)
        && super::displays::with_displays(|displays| !displays.is_empty())
}

static LOCKED: AtomicBool = AtomicBool::new(false);
const LOCK: &str = "com.apple.screenIsLocked";
const UNLOCK: &str = "com.apple.screenIsUnlocked";

#[derive(Clone, Copy)]
pub struct Appearance {
    pub accent: u32,
    pub dark: bool,
}

thread_local! { static APPEARANCE_CACHE: Cell<Option<Appearance>> = const { Cell::new(None) }; }

pub fn invalidate_appearance() { APPEARANCE_CACHE.set(None); }

pub fn appearance() -> Appearance {
    if let Some(appearance) = APPEARANCE_CACHE.get() {
        return appearance;
    }
    let style = CFString::from_static_str("AppleInterfaceStyle");
    let dark = unsafe {
        let (app, user, host) = (
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost,
        );
        CFPreferencesSynchronize(app, user, host);
        CFPreferencesCopyValue(&style, app, user, host)
    }
    .and_then(|value| value.downcast::<CFString>().ok())
    .is_some_and(|value| *value == *CFString::from_static_str("Dark"));
    let accent = NSColor::controlAccentColor()
        .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
        .map_or(0xff007aff, |c| {
            u32::from_be_bytes(
                [1., c.redComponent(), c.greenComponent(), c.blueComponent()]
                    .map(|x| (x.clamp(0., 1.) * 255.).round() as u8),
            )
        });
    let appearance = Appearance { accent, dark };
    APPEARANCE_CACHE.set(Some(appearance));
    appearance
}

unsafe extern "C-unwind" fn changed(
    _: *mut CFNotificationCenter,
    _: *mut c_void,
    name: *const CFString,
    _: *const c_void,
    _: *const CFDictionary,
) {
    let Some(name) = (unsafe { name.as_ref() }) else { return };
    let locked = *name == *CFString::from_static_str(LOCK);
    let flags = if locked || *name == *CFString::from_static_str(UNLOCK) {
        LOCKED.store(locked, Ordering::Release);
        if locked { FOCUS } else { DESKTOP_CHANGED }
    } else {
        APPEARANCE
    };
    request(flags);
}

#[cfg(test)]
#[test]
fn notification_payload_boundaries() {
    let decode = |id, bytes: &[u8]| {
        let offset = NOTICES.iter().find(|event| event.0 == id)?.2?;
        window_id(offset, bytes)
    };
    let mut payload = [0; 12];
    payload[8..].copy_from_slice(&42u32.to_ne_bytes());
    assert_eq!(decode(806, &42u32.to_ne_bytes()), Some(42));
    assert_eq!(decode(1326, &payload), Some(42));
    for len in 0..12 {
        assert_eq!(decode(1325, &payload[..len]), None);
    }
    assert_eq!(decode(807, &[0; 3]), None);
    assert_eq!(decode(1204, &payload), None);
}

#[cfg(test)]
#[test]
fn reused_id_survives_a_space_removal_after_creation() {
    let mut changes = Changes::default();
    for flags in [DESTROYED, CREATED, REMOVED] {
        changes.push(WindowChange {
            id: 42,
            flags: flags | MEMBERSHIP,
        });
    }
    let [change] = changes.windows.as_slice() else {
        panic!("expected a single reconciliation")
    };
    assert_eq!(
        change.flags & (DESTROYED | CREATED | REMOVED | REPLACED),
        DESTROYED | REMOVED | REPLACED
    );
}
