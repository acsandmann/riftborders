use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use objc2_core_foundation::{CFRunLoop, CFRunLoopSource};
use objc2_core_graphics::{
    CGDisplayChangeSummaryFlags, CGDisplayRegisterReconfigurationCallback,
    CGDisplayRemoveReconfigurationCallback, CGError,
};

use super::ffi::*;
use super::{is_own, owned};

pub const GEOMETRY: u32 = 1;
pub const FOCUS: u32 = 2;
pub const ORDER: u32 = 4;
pub const DISPLAYS_CHANGED: u32 = 8;
pub const INVALIDATE: u32 = 16;
pub const OVERVIEW: u32 = 32;
pub const RESCAN: u32 = 64;
pub const MEMBERSHIP: u32 = 128;
pub static TRACKED: AtomicU32 = AtomicU32::new(0);
pub static SLEEPING: AtomicBool = AtomicBool::new(false);
pub static TRACE: AtomicBool = AtomicBool::new(false);
pub static MULTI: AtomicBool = AtomicBool::new(false);
pub const DESTROYED: u32 = 1 << 8;
pub const CREATED: u32 = 1 << 9;
pub const REMOVED: u32 = 1 << 17;

struct Pending {
    dirty: u32,
    windows: Vec<(u32, u32)>,
    wake: Option<(usize, usize)>,
}
static PENDING: std::sync::Mutex<Pending> = std::sync::Mutex::new(Pending {
    dirty: FOCUS | OVERVIEW | RESCAN,
    windows: Vec::new(),
    wake: None,
});

pub fn take_pending(windows: &mut Vec<(u32, u32)>) -> u32 {
    let mut pending = PENDING.lock().unwrap();
    std::mem::swap(windows, &mut pending.windows);
    std::mem::take(&mut pending.dirty)
}

fn enqueue(bits: u32, window: Option<(u32, u32)>) {
    let mut pending = PENDING.lock().unwrap();
    let wake = pending.dirty == 0 && pending.windows.is_empty();
    pending.dirty |= bits;
    if let Some((id, flags)) = window.filter(|&(id, flags)| id != 0 && flags != 0) {
        if let Some(slot) = pending.windows.iter_mut().find(|slot| slot.0 == id) {
            // Preserve the final lifecycle event instead of losing its order in a bitwise OR.
            if flags & (DESTROYED | REMOVED) != 0 {
                slot.1 &= !CREATED;
            }
            slot.1 |= flags;
        } else if pending.windows.len() < 1024 {
            pending.windows.push((id, flags));
        } else {
            pending.dirty |= FOCUS | OVERVIEW | RESCAN | ORDER;
        }
    }
    if wake && let Some((source, runloop)) = pending.wake {
        unsafe {
            (*(source as *const CFRunLoopSource)).signal();
            (*(runloop as *const CFRunLoop)).wake_up();
        }
    }
}

pub fn request(bits: u32) { enqueue(bits, None); }

// Global 1325/1326 observe WindowManager backdrops; connection-local
// subscriptions miss them. 1508/1401 report application focus and active Space.
// Local WM events 1334/1335 alone miss ordinary application focus changes.
// Generic window updates (723) also fire during movement. Focus is tracked
// through front-application, ordering, and window lifecycle notifications.
const EVENTS: &[u32] = &[
    102, 103, 804, 806, 807, 808, 811, 815, 816, 1322, 1325, 1326, 1329, 1334, 1335, 1401, 1508,
];
fn event_window(event: u32, bytes: &[u8]) -> Option<u32> {
    let offset = match event {
        804..=816 | 1322 => 0,
        1325 | 1326 => 8,
        _ => return None,
    };
    Some(u32::from_ne_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
// Keep both callback ABIs; the actual event handler does not depend on the connection.
extern "C" fn callback(event: u32, data: *mut c_void, len: usize, ctx: *mut c_void, _cid: i32) {
    global_callback(event, data, len, ctx);
}
extern "C" fn global_callback(event: u32, data: *mut c_void, len: usize, _ctx: *mut c_void) {
    let bytes = if data.is_null() {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len.min(12)) }
    };
    let wid = event_window(event, bytes);
    if wid.is_some_and(is_own) {
        return;
    }
    let multi = MULTI.load(Ordering::Relaxed);
    let tracked = wid == Some(TRACKED.load(Ordering::Relaxed));
    let (bits, flags) = match event {
        102 | 103 => {
            SLEEPING.store(event == 102, Ordering::Release);
            (
                if event == 102 {
                    FOCUS
                } else {
                    FOCUS | ORDER | DISPLAYS_CHANGED | INVALIDATE | OVERVIEW | RESCAN
                },
                0,
            )
        }
        804 | 1326 => (
            if tracked { FOCUS } else { 0 },
            MEMBERSHIP | if event == 804 { DESTROYED } else { REMOVED },
        ),
        806 | 807 if multi || tracked => (0, GEOMETRY),
        // Raising the focused window only invalidates its overlay's order.
        808 => (if tracked { 0 } else { FOCUS }, ORDER),
        811 => (0, ORDER),
        815 | 816 => (if tracked { FOCUS } else { 0 }, MEMBERSHIP),
        1325 => (0, CREATED | MEMBERSHIP),
        1329 | 1401 => (FOCUS | ORDER | OVERVIEW | RESCAN, 0),
        1322 | 1334 | 1335 | 1508 => (FOCUS, 0),
        _ => return,
    };
    if TRACE.load(Ordering::Relaxed) {
        eprintln!("event={event} wid={wid:?}");
    }
    match wid {
        None if flags != 0 => request(bits | RESCAN | FOCUS | OVERVIEW),
        _ if bits != 0 || flags != 0 => enqueue(bits, wid.map(|id| (id, flags))),
        _ => {}
    }
}

unsafe extern "C-unwind" fn display_changed(
    _: u32,
    _: CGDisplayChangeSummaryFlags,
    _: *mut c_void,
) {
    // A position-only move queued with the previous display seed may be discarded.
    request(FOCUS | DISPLAYS_CHANGED | INVALIDATE | OVERVIEW | RESCAN);
}

pub fn install_wake(source: &CFRunLoopSource, runloop: &CFRunLoop) {
    PENDING.lock().unwrap().wake = Some((
        source as *const CFRunLoopSource as usize,
        runloop as *const CFRunLoop as usize,
    ));
}

pub fn clear_wake() { PENDING.lock().unwrap().wake = None; }

#[cfg(test)]
mod tests {
    #[test]
    fn notification_payload_boundaries() {
        assert_eq!(super::event_window(806, &[42, 0, 0, 0]), Some(42));
        assert_eq!(
            super::event_window(1326, &[0, 0, 0, 0, 0, 0, 0, 0, 42, 0, 0, 0]),
            Some(42)
        );
        for len in 0..12 {
            assert_eq!(super::event_window(1325, &[0; 12][..len]), None);
        }
        assert_eq!(super::event_window(807, &[0; 3]), None);
        assert_eq!(super::event_window(1204, &[0; 12]), None);
    }
}

unsafe extern "C-unwind" fn drain_events(
    _: *mut objc2_core_foundation::CFMachPort,
    _: *mut c_void,
    _: isize,
    _: *mut c_void,
) {
    // Dequeuing native events also delivers connection notification callbacks.
    while unsafe { owned(SLEventCreateNextEvent(*G_CONNECTION)) }.is_some() {}
}
pub struct EventPort(objc2_core_foundation::CFRetained<objc2_core_foundation::CFMachPort>);
impl EventPort {
    pub fn new(runloop: &CFRunLoop) -> crate::Result<Self> {
        use objc2_core_foundation::*;
        let mut port = 0;
        if unsafe { SLSGetEventPort(*G_CONNECTION, &mut port) } != 0 {
            return Err("SkyLight event port unavailable".into());
        }
        let mut context = CFMachPortContext {
            version: 0,
            info: std::ptr::null_mut(),
            retain: None,
            release: None,
            copyDescription: None,
        };
        let mut free = 0;
        let port = unsafe {
            CFMachPort::with_port(None, port, Some(drain_events), &mut context, &mut free)
        }
        .ok_or("cannot wrap SkyLight event port")?;
        let source =
            CFMachPort::new_run_loop_source(None, Some(&port), 0).ok_or("SkyLight event source")?;
        unsafe {
            runloop.add_source(Some(&source), kCFRunLoopCommonModes);
        }
        Ok(Self(port))
    }
}
impl Drop for EventPort {
    fn drop(&mut self) { self.0.invalidate(); }
}

fn subscription(event: u32, register: bool) -> i32 {
    unsafe {
        if matches!(event, 1322 | 1325 | 1326 | 1401 | 1508) {
            let call = if register {
                SLSRegisterNotifyProc
            } else {
                SLSRemoveNotifyProc
            };
            call(global_callback, event, std::ptr::null_mut())
        } else {
            let call = if register {
                SLSRegisterConnectionNotifyProc
            } else {
                SLSRemoveConnectionNotifyProc
            };
            call(*G_CONNECTION, callback, event, std::ptr::null_mut())
        }
    }
}

#[derive(Default)]
pub struct Notifications {
    registered: u32,
    display: bool,
    tracked: Vec<u32>,
}
impl Notifications {
    pub fn new() -> crate::Result<Self> {
        let mut guard = Self::default();
        for (index, &event) in EVENTS.iter().enumerate() {
            let status = subscription(event, true);
            if status == 0 {
                guard.registered |= 1 << index;
            } else if matches!(
                event,
                804 | 806 | 807 | 808 | 815 | 816 | 1325 | 1326 | 1401 | 1508
            ) {
                return Err(format!("required notification {event} unavailable ({status})").into());
            }
        }
        // Never suppress sleep without the matching wake notification.
        if guard.registered & 3 != 3 {
            for (i, &event) in EVENTS[..2].iter().enumerate() {
                if guard.registered & (1 << i) != 0 {
                    subscription(event, false);
                }
            }
            guard.registered &= !3;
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

    pub fn track(&mut self, id: u32, windows: &mut Vec<u32>) -> crate::Result<()> {
        TRACKED.store(id, Ordering::Release);
        windows.sort_unstable();
        if self.tracked == *windows {
            return Ok(());
        }
        let status = unsafe {
            SLSRequestNotificationsForWindows(*G_CONNECTION, windows.as_ptr(), windows.len() as i32)
        };
        if status != 0 {
            return Err(format!("window subscription: {status}").into());
        }
        std::mem::swap(&mut self.tracked, windows);
        Ok(())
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
        for (i, &event) in EVENTS.iter().enumerate() {
            if self.registered & (1 << i) != 0 {
                subscription(event, false);
            }
        }
    }
}
