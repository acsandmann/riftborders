use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use objc2_core_foundation::{CFMachPort, CFRunLoop, kCFRunLoopCommonModes, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGDisplayChangeSummaryFlags, CGDisplayRegisterReconfigurationCallback,
    CGDisplayRemoveReconfigurationCallback, CGError,
};

use super::ffi::*;
use super::is_own;

pub const GEOMETRY: u32 = 1;
pub const FOCUS: u32 = 2;
pub const ORDER: u32 = 4;
pub const DISPLAYS_CHANGED: u32 = 8;
pub const INVALIDATE: u32 = 16;
pub const OVERVIEW: u32 = 32;
pub const RESCAN: u32 = 64;
pub const MEMBERSHIP: u32 = 128;
static MOTION: AtomicU64 = AtomicU64::new(0);
const TRACK_INACTIVE: u64 = 1 << 32;
pub static SLEEPING: AtomicBool = AtomicBool::new(false);
pub static TRACE: AtomicBool = AtomicBool::new(false);
pub const DESTROYED: u32 = 1 << 8;
pub const CREATED: u32 = 1 << 9;
pub const REPLACED: u32 = 1 << 15;
pub const REMOVED: u32 = 1 << 17;
const MAX_PENDING_WINDOWS: usize = 1024;

pub const LOST_LIFECYCLE: u32 = 1 << 10;
pub const RESIZED: u32 = 1 << 12;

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

    fn push(&mut self, change: WindowChange) {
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
        } else {
            self.desktop |= DESKTOP_CHANGED;
            if flags & DESTROYED != 0 {
                // Preserve close evidence before reconstructible window updates.
                if let Some(replace) =
                    self.windows.iter().rposition(|event| event.flags & DESTROYED == 0)
                {
                    self.windows.remove(replace);
                    self.push(change);
                } else {
                    self.desktop |= LOST_LIFECYCLE;
                }
            }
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

fn enqueue(bits: u32, window: Option<WindowChange>) {
    let mut pending = PENDING.lock().unwrap();
    let wake = pending.desktop == 0 && pending.windows.is_empty();
    pending.desktop |= bits;
    if let Some(window) = window {
        pending.push(window);
    }
    // A native callback can run inside a Mach-port drain. Post a main-queue
    // source so the outer event pump always returns to process this batch.
    if wake {
        dispatch2::DispatchQueue::main().exec_async(|| {});
    }
}

pub fn request(bits: u32) { enqueue(bits, None); }

const DESKTOP_CHANGED: u32 = FOCUS | ORDER | OVERVIEW | RESCAN;
const WOKE: u32 = DESKTOP_CHANGED | DISPLAYS_CHANGED | INVALIDATE;
const SLEEP: u32 = 102;
const WAKE: u32 = 103;
const REORDER: u32 = 808;

#[derive(Clone, Copy)]
enum Scope {
    Local,
    Global,
    RequiredLocal,
    RequiredGlobal,
}

// Table order determines the status capability mask. Payload offsets are in bytes.
struct Notice(u32, Scope, Option<usize>, u32);
static NOTICES: &[Notice] = &{
    use Scope::*;
    [
        Notice(SLEEP, Local, None, FOCUS),
        Notice(WAKE, Local, None, WOKE),
        Notice(804, RequiredLocal, Some(0), MEMBERSHIP | DESTROYED),
        Notice(806, RequiredLocal, Some(0), GEOMETRY),
        Notice(807, RequiredLocal, Some(0), GEOMETRY | RESIZED),
        Notice(REORDER, RequiredLocal, Some(0), ORDER),
        Notice(811, Local, Some(0), ORDER),
        Notice(815, RequiredLocal, Some(0), MEMBERSHIP),
        Notice(816, RequiredLocal, Some(0), MEMBERSHIP),
        Notice(1322, Global, Some(0), FOCUS),
        Notice(1325, RequiredGlobal, Some(8), CREATED | MEMBERSHIP),
        Notice(1326, RequiredGlobal, Some(8), REMOVED | MEMBERSHIP),
        Notice(1329, Local, None, DESKTOP_CHANGED),
        Notice(1334, Local, None, FOCUS),
        Notice(1335, Local, None, FOCUS),
        Notice(1401, RequiredGlobal, None, DESKTOP_CHANGED),
        Notice(1508, RequiredGlobal, None, FOCUS),
    ]
};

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
        if matches!(event, SLEEP | WAKE) {
            SLEEPING.store(event == SLEEP, Ordering::Release);
        }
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
    if flags & GEOMETRY != 0 && !focused && motion & TRACK_INACTIVE == 0 || is_own(id) {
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
    _: CGDisplayChangeSummaryFlags,
    _: *mut c_void,
) {
    // A position-only move queued with the previous display seed may be discarded.
    request(WOKE);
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

unsafe extern "C-unwind" fn drain_events(
    _: *mut CFMachPort,
    _: *mut c_void,
    _: isize,
    _: *mut c_void,
) {
    // Dequeuing native events also delivers connection notification callbacks.
    while unsafe { SLEventCreateNextEvent(*G_CONNECTION) }.is_some() {}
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
        if matches!(scope, Scope::Global | Scope::RequiredGlobal) {
            let call = if register {
                SLSRegisterNotifyProc
            } else {
                SLSRemoveNotifyProc
            };
            call(global_callback, id, context)
        } else {
            let call = if register {
                SLSRegisterConnectionNotifyProc
            } else {
                SLSRemoveConnectionNotifyProc
            };
            call(*G_CONNECTION, callback, id, context)
        }
    }
}

#[derive(Default)]
pub struct Notifications {
    registered: u32,
    display: bool,
    tracked: Vec<u32>,
    next: Vec<u32>,
    seen: std::collections::HashSet<u32>,
}
impl Notifications {
    pub fn new() -> crate::Result<Self> {
        let mut guard = Self::default();
        let mut sleep = 0;
        for (index, event) in NOTICES.iter().enumerate() {
            let bit = 1 << index;
            if matches!(event.0, SLEEP | WAKE) {
                sleep |= bit;
            }
            let status = subscription(event, true);
            if status == 0 {
                guard.registered |= bit;
            } else if matches!(event.1, Scope::RequiredLocal | Scope::RequiredGlobal) {
                return Err(
                    format!("required notification {} unavailable ({status})", event.0).into(),
                );
            }
        }
        // Never suppress sleep without the matching wake notification.
        if guard.registered & sleep != sleep {
            guard.unregister(sleep);
        }
        if unsafe {
            CGDisplayRegisterReconfigurationCallback(Some(display_changed), std::ptr::null_mut())
        } != CGError::Success
        {
            return Err("display callback registration failed".into());
        }
        guard.display = true;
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
        self.seen.clear();
        self.next.extend(ids.filter(|&id| self.seen.insert(id)).take(1024));
        self.next.sort_unstable();
        if self.tracked != self.next {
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
        }
        true
    }

    fn unregister(&mut self, mask: u32) {
        for (i, event) in NOTICES.iter().enumerate() {
            if self.registered & mask & (1 << i) != 0 {
                subscription(event, false);
            }
        }
        self.registered &= !mask;
    }
}
impl Drop for Notifications {
    fn drop(&mut self) {
        unsafe {
            if self.display {
                CGDisplayRemoveReconfigurationCallback(Some(display_changed), std::ptr::null_mut());
            }
            SLSRequestNotificationsForWindows(*G_CONNECTION, std::ptr::null(), 0);
        }
        self.unregister(u32::MAX);
    }
}
