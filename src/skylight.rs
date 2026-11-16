// Private ABI declarations verified against Rift and the SkyLight exports.
// Query objects are Core Foundation objects and are released on every path.
use cgs::compositor::G_CONNECTION;
use objc2_core_foundation::{CFArray, CFNumber, CFRetained, CFType, CGRect};
use objc2_core_graphics::*;
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
};

type Callback = extern "C" fn(u32, *mut c_void, usize, *mut c_void, i32);
#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    fn SLSGetEventPort(cid: i32, port: *mut u32) -> i32;
    fn SLEventCreateNextEvent(cid: i32) -> *mut CFType;
    fn SLPSGetKeyFocusProcess(psn: *mut [u32; 2], fallback: *mut u8) -> i32;
    fn SLSGetConnectionIDForPSN(cid: i32, psn: *const [u32; 2], owner: *mut i32) -> i32;
    fn CGSGetActiveSpace(cid: i32) -> u64;
    fn SLSSpaceGetType(cid: i32, space: u64) -> i32;
    fn SLSCopyWindowsWithOptionsAndTags(
        cid: i32,
        owner: u32,
        spaces: *const CFArray<CFNumber>,
        options: u32,
        set: *mut u64,
        clear: *mut u64,
    ) -> *mut CFType;
    fn SLSWindowQueryWindows(cid: i32, windows: *const CFType, flags: i32) -> *mut CFType;
    fn SLSWindowQueryResultCopyWindows(query: *const CFType) -> *mut CFType;
    fn SLSWindowIteratorAdvance(iter: *const CFType) -> bool;
    fn SLSWindowIteratorGetWindowID(iter: *const CFType) -> u32;
    fn SLSWindowIteratorGetParentID(iter: *const CFType) -> u32;
    fn SLSWindowIteratorGetTags(iter: *const CFType) -> u64;
    fn SLSWindowIteratorGetLevel(iter: *const CFType) -> i32;
    fn SLSWindowIteratorGetBounds(iter: *const CFType) -> CGRect;
    fn SLSWindowIsOrderedIn(cid: i32, wid: u32, ordered: *mut u8) -> i32;
    fn SLSCopySpacesForWindows(
        cid: i32,
        mask: i32,
        windows: *const CFArray<CFNumber>,
    ) -> *mut CFArray<CFNumber>;
    fn SLSMoveWindowsToManagedSpace(cid: i32, windows: *const CFArray<CFNumber>, space: u64)
    -> i32;
    fn SLSGetWindowBounds(cid: i32, wid: u32, bounds: *mut CGRect) -> i32;
    fn SLSRegisterConnectionNotifyProc(
        cid: i32,
        callback: Callback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    fn SLSRemoveConnectionNotifyProc(cid: i32, callback: Callback, event: u32) -> i32;
    fn SLSRequestNotificationsForWindows(cid: i32, windows: *const u32, count: i32) -> i32;
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub id: u32,
    pub space: u64,
    pub frame: CGRect,
    pub scale: f64,
    pub level: i32,
}
unsafe fn owned(p: *mut CFType) -> Option<CFRetained<CFType>> {
    NonNull::new(p).map(|p| unsafe { CFRetained::from_raw(p) })
}
thread_local! {
    static DISPLAYS:std::cell::RefCell<Vec<(CGRect,f64)>>=const {std::cell::RefCell::new(Vec::new())};
}
pub fn invalidate_displays() {
    DISPLAYS.with(|d| d.borrow_mut().clear());
}
fn scale(frame: CGRect) -> f64 {
    DISPLAYS.with(|cache| {
        let mut displays = cache.borrow_mut();
        if displays.is_empty() {
            unsafe {
                let mut ids = [0; 32];
                let mut count = 0;
                if CGGetActiveDisplayList(32, ids.as_mut_ptr(), &mut count) == CGError::Success {
                    for &id in &ids[..count as usize] {
                        if let Some(mode) = CGDisplayCopyDisplayMode(id) {
                            let width = CGDisplayMode::width(Some(&mode));
                            if width != 0 {
                                displays.push((
                                    CGDisplayBounds(id),
                                    CGDisplayMode::pixel_width(Some(&mode)) as f64 / width as f64,
                                ));
                            }
                        }
                    }
                }
            }
        }
        displays
            .iter()
            .map(|&(r, scale)| {
                let area = ((r.origin.x + r.size.width).min(frame.origin.x + frame.size.width)
                    - r.origin.x.max(frame.origin.x))
                .max(0.)
                    * ((r.origin.y + r.size.height).min(frame.origin.y + frame.size.height)
                        - r.origin.y.max(frame.origin.y))
                    .max(0.);
                (area, scale)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(1., |(_, s)| s)
    })
}
pub fn focused(own: u32) -> Option<Target> {
    unsafe {
        let cid = *G_CONNECTION;
        let mut psn = [0; 2];
        let mut fallback = 0;
        let mut owner = 0;
        if SLPSGetKeyFocusProcess(&mut psn, &mut fallback) != 0
            || SLSGetConnectionIDForPSN(cid, &psn, &mut owner) != 0
        {
            return None;
        }
        let active = CGSGetActiveSpace(cid);
        if SLSSpaceGetType(cid, active) != 0 {
            return None;
        }
        let space = CFNumber::new_i64(active as i64);
        let spaces = CFArray::from_retained_objects(&[space]);
        let mut include = 0;
        let mut exclude = (1 << 39) | (1u64 << 60);
        let windows = owned(SLSCopyWindowsWithOptionsAndTags(
            cid,
            owner as u32,
            &*spaces,
            2,
            &mut include,
            &mut exclude,
        ))?;
        let query = owned(SLSWindowQueryWindows(cid, &*windows, 2))?;
        let iter = owned(SLSWindowQueryResultCopyWindows(&*query))?;
        while SLSWindowIteratorAdvance(&*iter) {
            let id = SLSWindowIteratorGetWindowID(&*iter);
            if id == own {
                continue;
            }
            let tags = SLSWindowIteratorGetTags(&*iter);
            let level = SLSWindowIteratorGetLevel(&*iter);
            let parent = SLSWindowIteratorGetParentID(&*iter);
            if parent != 0 || level == 0 || tags & 1 != 0 {
                // Child windows must not cause a sibling document to be selected.
                if parent != 0 {
                    let ids = CFArray::from_retained_objects(&[CFNumber::new_i32(parent as i32)]);
                    let q = owned(SLSWindowQueryWindows(
                        cid,
                        (&*ids as *const CFArray<CFNumber>).cast(),
                        2,
                    ))?;
                    let it = owned(SLSWindowQueryResultCopyWindows(&*q))?;
                    if SLSWindowIteratorAdvance(&*it)
                        && eligible(
                            SLSWindowIteratorGetTags(&*it),
                            SLSWindowIteratorGetLevel(&*it),
                        )
                    {
                        let frame = SLSWindowIteratorGetBounds(&*it);
                        if !valid_frame(frame) {
                            return None;
                        }
                        return Some(Target {
                            id: parent,
                            space: active,
                            frame,
                            scale: scale(frame),
                            level: SLSWindowIteratorGetLevel(&*it),
                        });
                    }
                    return None;
                }
                if !eligible(tags, level) {
                    return None;
                }
                let mut frame = SLSWindowIteratorGetBounds(&*iter);
                if SLSGetWindowBounds(cid, id, &mut frame) != 0 {
                    return None;
                }
                if !valid_frame(frame) {
                    return None;
                }
                return Some(Target {
                    id,
                    space: active,
                    frame,
                    scale: scale(frame),
                    level,
                });
            }
        }
        None
    }
}
fn eligible(tags: u64, level: i32) -> bool {
    tags & 1 != 0 && tags & ((1 << 39) | (1u64 << 60)) == 0 && level == 0
}
pub fn move_to_space(id: u32, space: u64) -> crate::Result<()> {
    let ids = CFArray::from_retained_objects(&[CFNumber::new_i32(id as i32)]);
    let status = unsafe { SLSMoveWindowsToManagedSpace(*G_CONNECTION, &*ids, space) };
    if status != 0 {
        // Some releases report an error for an already-correct membership.
        let spaces = NonNull::new(unsafe { SLSCopySpacesForWindows(*G_CONNECTION, 7, &*ids) })
            .ok_or("cannot query overlay Space membership")?;
        let spaces = unsafe { CFRetained::from_raw(spaces) };
        if !spaces.iter().any(|n| n.as_i64() == Some(space as i64)) {
            return Err(format!("overlay Space placement failed: {status}").into());
        }
    }
    Ok(())
}
fn valid_frame(frame: CGRect) -> bool {
    [
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
    ]
    .iter()
    .all(|v| v.is_finite())
        && frame.size.width > 0.
        && frame.size.height > 0.
}
pub fn refresh(mut t: Target) -> Option<Target> {
    if unsafe { SLSGetWindowBounds(*G_CONNECTION, t.id, &mut t.frame) } != 0 {
        return None;
    }
    let mut ordered = 0;
    if !valid_frame(t.frame)
        || unsafe { SLSWindowIsOrderedIn(*G_CONNECTION, t.id, &mut ordered) } != 0
        || ordered == 0
    {
        return None;
    }
    t.scale = scale(t.frame);
    Some(t)
}
pub static DIRTY: AtomicU32 = AtomicU32::new(2);
pub static TRACKED: AtomicU32 = AtomicU32::new(0);

pub static SLEEPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static OWN: AtomicU32 = AtomicU32::new(0);
const EVENTS: &[u32] = &[
    102, 103, 804, 805, 806, 807, 808, 811, 815, 816, 1204, 1308, 1325, 1326, 1327, 1328, 1329,
    1334, 1335, 1336, 1338, 1339, 1341,
];
extern "C" fn callback(event: u32, data: *mut c_void, len: usize, _ctx: *mut c_void, _cid: i32) {
    let wid = if !data.is_null() && len >= 4 && (804..=816).contains(&event) {
        Some(unsafe { std::ptr::read_unaligned(data.cast::<u32>()) })
    } else {
        None
    };
    if wid == Some(OWN.load(Ordering::Relaxed)) {
        return;
    }
    if TRACE.load(Ordering::Relaxed) {
        eprintln!("event={event} length={len} wid={wid:?}");
    }
    if event == 102 {
        SLEEPING.store(true, Ordering::Release);
    }
    if event == 103 {
        SLEEPING.store(false, Ordering::Release);
    }
    let bits = if event == 103 || event == 804 && wid == Some(TRACKED.load(Ordering::Relaxed)) {
        22
    } else if event == 806 || event == 807 {
        if wid != Some(TRACKED.load(Ordering::Relaxed)) {
            return;
        }
        1
    } else if matches!(
        event,
        804 | 808 | 811 | 815 | 816 | 1325 | 1326 | 1329 | 1336 | 1338 | 1339
    ) {
        6
    } else {
        2
    };
    DIRTY.fetch_or(bits, Ordering::Release);
    wake();
}
unsafe extern "C-unwind" fn display_changed(
    _: u32,
    _: CGDisplayChangeSummaryFlags,
    _: *mut c_void,
) {
    DIRTY.fetch_or(10, Ordering::Release);
    wake();
}
unsafe extern "C-unwind" fn drain_events(
    _: *mut objc2_core_foundation::CFMachPort,
    _: *mut c_void,
    _: isize,
    _: *mut c_void,
) {
    // Dequeuing native events also delivers connection notification callbacks.
    while let Some(event) = unsafe { owned(SLEventCreateNextEvent(*G_CONNECTION)) } {
        drop(event);
    }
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
    fn drop(&mut self) {
        self.0.invalidate();
    }
}

pub struct Notifications;
impl Notifications {
    pub fn new() -> crate::Result<Self> {
        let guard = Self;
        for &event in EVENTS {
            let status = unsafe {
                SLSRegisterConnectionNotifyProc(
                    *G_CONNECTION,
                    callback,
                    event,
                    std::ptr::null_mut(),
                )
            };
            if status != 0 {
                return Err(format!("notification {event}: {status}").into());
            }
        }
        if unsafe {
            CGDisplayRegisterReconfigurationCallback(Some(display_changed), std::ptr::null_mut())
        } != CGError::Success
        {
            return Err("display callback registration failed".into());
        }
        Ok(guard)
    }
    pub fn track(&self, id: u32) -> crate::Result<()> {
        TRACKED.store(id, Ordering::Relaxed);
        let status =
            unsafe { SLSRequestNotificationsForWindows(*G_CONNECTION, &id, i32::from(id != 0)) };
        if status != 0 {
            return Err(format!("window subscription: {status}").into());
        }
        Ok(())
    }
}
impl Drop for Notifications {
    fn drop(&mut self) {
        unsafe {
            CGDisplayRemoveReconfigurationCallback(Some(display_changed), std::ptr::null_mut());
            SLSRequestNotificationsForWindows(*G_CONNECTION, std::ptr::null(), 0);
            for &e in EVENTS {
                SLSRemoveConnectionNotifyProc(*G_CONNECTION, callback, e);
            }
        }
    }
}

use objc2_core_foundation::{CFRunLoop, CFRunLoopSource};
static WAKE: std::sync::Mutex<Option<(usize, usize)>> = std::sync::Mutex::new(None);
pub fn install_wake(source: &CFRunLoopSource, runloop: &CFRunLoop) {
    *WAKE.lock().expect("wake lock") = Some((
        source as *const CFRunLoopSource as usize,
        runloop as *const CFRunLoop as usize,
    ));
}
pub fn clear_wake() {
    *WAKE.lock().expect("wake lock") = None;
}
fn wake() {
    if let Ok(guard) = WAKE.lock()
        && let Some((source, runloop)) = *guard
    {
        unsafe {
            (*(source as *const CFRunLoopSource)).signal();
            (*(runloop as *const CFRunLoop)).wake_up();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_hidden_minimized_and_panels() {
        assert!(super::eligible(1, 0));
        for (tags, level) in [(0, 0), (1, 3), (1 | (1 << 39), 0), (1 | (1 << 60), 0)] {
            assert!(!super::eligible(tags, level));
        }
    }
}
