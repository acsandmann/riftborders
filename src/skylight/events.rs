mod subscriptions;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use objc2_core_foundation::{CFRunLoop, CFRunLoopSource};
use objc2_core_graphics::CGDisplayChangeSummaryFlags;
pub use subscriptions::{EventPort, Notifications};

use super::ffi::G_CONNECTION;
use super::is_own;

pub const GEOMETRY: u32 = 1;
pub const FOCUS: u32 = 2;
pub const ORDER: u32 = 4;
pub const DISPLAYS_CHANGED: u32 = 8;
pub const INVALIDATE: u32 = 16;
pub const OVERVIEW: u32 = 32;
pub const RESCAN: u32 = 64;
pub const MEMBERSHIP: u32 = 128;
pub static TRACKED: AtomicU32 = AtomicU32::new(0);
pub static SLEEPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static MULTI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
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
const EVENTS: &[u32] = &[
    102, 103, 723, 804, 806, 807, 808, 811, 815, 816, 1322, 1325, 1326, 1329, 1334, 1335, 1401,
    1508,
];
fn event_window(event: u32, bytes: &[u8]) -> Option<u32> {
    let offset = match event {
        723 | 804..=816 | 1322 => 0,
        1325 | 1326 => 8,
        _ => return None,
    };
    Some(u32::from_ne_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
// These are process-wide notifications, with a four-argument callback ABI.
extern "C" fn global_callback(event: u32, data: *mut c_void, len: usize, context: *mut c_void) {
    callback(event, data, len, context, *G_CONNECTION);
}
extern "C" fn callback(event: u32, data: *mut c_void, len: usize, _ctx: *mut c_void, _cid: i32) {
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
        723 | 1322 | 1334 | 1335 | 1508 => (FOCUS, 0),
        _ => return,
    };
    if TRACE.load(Ordering::Relaxed) {
        eprintln!("event={event} wid={wid:?}");
    }
    if flags != 0 && wid.is_none() {
        request(bits | RESCAN | FOCUS | OVERVIEW);
    } else if bits != 0 || flags != 0 {
        enqueue(bits, wid.map(|id| (id, flags)));
    }
}

unsafe extern "C-unwind" fn display_changed(
    _: u32,
    _: CGDisplayChangeSummaryFlags,
    _: *mut c_void,
) {
    request(FOCUS | DISPLAYS_CHANGED | OVERVIEW | RESCAN);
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
