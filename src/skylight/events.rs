use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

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
}
static PENDING: std::sync::Mutex<Pending> = std::sync::Mutex::new(Pending {
    dirty: FOCUS | OVERVIEW | RESCAN,
    windows: Vec::new(),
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
    // A native callback can run inside a Mach-port drain. Post a main-queue
    // source so the outer event pump always returns to process this batch.
    if wake {
        dispatch2::DispatchQueue::main().exec_async(|| {});
    }
}

pub fn request(bits: u32) { enqueue(bits, None); }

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
#[unsafe(no_mangle)]
extern "C" fn rb_sky_event(event: u32, data: *mut c_void, len: usize) {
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

#[unsafe(no_mangle)]
extern "C" fn rb_display_changed() {
    // A position-only move queued with the previous display seed may be discarded.
    request(FOCUS | DISPLAYS_CHANGED | INVALIDATE | OVERVIEW | RESCAN);
}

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

#[derive(Default)]
pub struct Notifications {
    pub capabilities: u32,
    tracked: Vec<u32>,
}
impl Notifications {
    pub fn tracks(&self, id: u32) -> bool { self.tracked.binary_search(&id).is_ok() }

    pub fn track(
        &mut self,
        focus: Option<u32>,
        ids: impl Iterator<Item = u32>,
        windows: &mut Vec<u32>,
    ) -> bool {
        TRACKED.store(focus.unwrap_or(0), Ordering::Release);
        windows.clear();
        if focus.is_some() {
            let mut seen = std::collections::HashSet::new();
            windows.extend(ids.filter(|&id| id != 0 && seen.insert(id)).take(1024));
        }
        windows.sort_unstable();
        if self.tracked == *windows {
            return true;
        }
        let status = unsafe {
            SLSRequestNotificationsForWindows(*G_CONNECTION, windows.as_ptr(), windows.len() as i32)
        };
        if status != 0 {
            return false;
        }
        std::mem::swap(&mut self.tracked, windows);
        true
    }
}
