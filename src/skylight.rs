// Private ABI declarations verified against Rift and the SkyLight exports.
// Query objects are Core Foundation objects and are released on every path.
use cgs::compositor::G_CONNECTION;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};
use objc2_core_graphics::*;
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
};

type Callback = extern "C" fn(u32, *mut c_void, usize, *mut c_void, i32);
type GlobalCallback = extern "C" fn(u32, *mut c_void, usize, *mut c_void);
#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    fn SLSGetEventPort(cid: i32, port: *mut u32) -> i32;
    fn SLEventCreateNextEvent(cid: i32) -> *mut CFType;
    fn SLPSGetKeyFocusProcess(psn: *mut [u32; 2], fallback: *mut u8) -> i32;
    fn SLSGetConnectionIDForPSN(cid: i32, psn: *const [u32; 2], owner: *mut i32) -> i32;
    fn CGSGetActiveSpace(cid: i32) -> u64;
    fn SLSSpaceGetType(cid: i32, space: u64) -> i32;
    static SLSWindowQueryKeyOwner: &'static CFString;
    static SLSWindowQueryKeySpaces: &'static CFString;
    static SLSWindowQueryKeyWorkspaceWindowListOptions: &'static CFString;
    static SLSWindowQueryKeyIncludeTags: &'static CFString;
    static SLSWindowQueryKeyExcludeTags: &'static CFString;
    fn SLSWindowQueryCreate(values: *const CFDictionary) -> *mut CFType;
    fn SLSWindowQueryRun(cid: i32, query: *const CFType, flags: i32) -> *mut CFType;
    fn SLSWindowQueryWindows(cid: i32, windows: *const CFType, flags: i32) -> *mut CFType;
    fn SLSWindowQueryResultCopyWindows(query: *const CFType) -> *mut CFType;
    fn SLSWindowIteratorGetCount(iter: *const CFType) -> i32;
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
    fn SLSMoveWindowsToManagedSpace(cid: i32, windows: *const CFArray<CFNumber>, space: u64);
    fn SLSGetWindowSubLevel(cid: i32, wid: u32) -> i32;
    fn SLSGetWindowLevel(cid: i32, wid: u32, level: *mut i32) -> i32;
    fn SLSGetWindowOwner(cid: i32, wid: u32, owner: *mut i32) -> i32;
    fn SLSConnectionGetPID(cid: i32, pid: *mut i32) -> i32;
    fn SLSGetWindowBounds(cid: i32, wid: u32, bounds: *mut CGRect) -> i32;
    fn SLSRegisterNotifyProc(callback: GlobalCallback, event: u32, data: *mut c_void) -> i32;
    fn SLSRemoveNotifyProc(callback: GlobalCallback, event: u32, data: *mut c_void) -> i32;
    fn SLSRegisterConnectionNotifyProc(
        cid: i32,
        callback: Callback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    fn SLSRemoveConnectionNotifyProc(
        cid: i32,
        callback: Callback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    fn SLSRequestNotificationsForWindows(cid: i32, windows: *const u32, count: i32) -> i32;
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub id: u32,
    pub space: u64,
    pub frame: CGRect,
    pub scale: f64,
    pub level: i32,
    pub sublevel: i32,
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
thread_local! {
    static EXCLUSIONS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static APP: std::cell::RefCell<(i32, Option<String>)> = const { std::cell::RefCell::new((0, None)) };
}
pub fn set_exclusions(ids: Vec<String>) {
    EXCLUSIONS.with(|v| *v.borrow_mut() = ids);
}
fn excluded(owner: i32) -> bool {
    EXCLUSIONS.with(|ids| {
        let ids = ids.borrow();
        if ids.is_empty() {
            return false;
        }
        APP.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.0 != owner {
                let mut pid = 0;
                let bundle = if unsafe { SLSConnectionGetPID(owner, &mut pid) } == 0 {
                    objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(
                        pid,
                    )
                    .and_then(|app| app.bundleIdentifier())
                    .map(|id| id.to_string())
                } else {
                    None
                };
                *cache = (owner, bundle);
            }
            cache.1.as_ref().is_some_and(|id| ids.contains(id))
        })
    })
}
// Keep the focused app subscribed, so an untracked sibling can become key.
pub struct Focus {
    pub target: Option<Target>,
    pub windows: Vec<u32>,
}
pub fn focused(own: u32) -> Option<Focus> {
    unsafe {
        let cid = *G_CONNECTION;
        let mut psn = [0; 2];
        let mut fallback = 0;
        let mut owner = 0;
        if SLPSGetKeyFocusProcess(&mut psn, &mut fallback) != 0
            || SLSGetConnectionIDForPSN(cid, &psn, &mut owner) != 0
            || owner == 0
        {
            return None;
        }
        if excluded(owner) {
            return None;
        }
        let active = CGSGetActiveSpace(cid);
        if SLSSpaceGetType(cid, active) != 0 {
            return None;
        }
        let space = CFNumber::new_i64(active as i64);
        let spaces = CFArray::from_retained_objects(&[space]);
        let owner_value = CFNumber::new_i32(owner);
        let options = CFNumber::new_i32(2);
        let include = CFNumber::new_i64(0);
        let exclude = CFNumber::new_i64((1 << 39) | (1i64 << 60));
        let values: [&CFType; 5] = [
            (*owner_value).as_ref(),
            (*spaces).as_ref(),
            (*options).as_ref(),
            (*include).as_ref(),
            (*exclude).as_ref(),
        ];
        let dictionary = CFDictionary::from_slices(
            &[
                SLSWindowQueryKeyOwner,
                SLSWindowQueryKeySpaces,
                SLSWindowQueryKeyWorkspaceWindowListOptions,
                SLSWindowQueryKeyIncludeTags,
                SLSWindowQueryKeyExcludeTags,
            ],
            &values,
        );
        let query = owned(SLSWindowQueryCreate(
            (&*dictionary as *const CFDictionary<CFString, CFType>).cast(),
        ))?;
        let result = owned(SLSWindowQueryRun(cid, &*query, 2))?;
        let iter = owned(SLSWindowQueryResultCopyWindows(&*result))?;
        let count = SLSWindowIteratorGetCount(&*iter);
        if TRACE.load(Ordering::Relaxed) {
            eprintln!("focus owner={owner} space={active} count={count}");
        }
        if count <= 0 {
            return None;
        }
        let mut windows = Vec::with_capacity(count as usize);
        let mut target = None;
        let mut decided = false;
        while SLSWindowIteratorAdvance(&*iter) {
            let id = SLSWindowIteratorGetWindowID(&*iter);
            if id == own {
                continue;
            }
            windows.push(id);
            if decided {
                continue;
            }
            let tags = SLSWindowIteratorGetTags(&*iter);
            let level = SLSWindowIteratorGetLevel(&*iter);
            let parent = SLSWindowIteratorGetParentID(&*iter);
            if parent != 0 || level == 0 || tags & 1 != 0 {
                decided = true; // Never substitute a sibling behind an ineligible key window.
                let selected = (|| {
                    let (id, frame, level) = if parent != 0 {
                        let ids =
                            CFArray::from_retained_objects(&[CFNumber::new_i32(parent as i32)]);
                        let query = owned(SLSWindowQueryWindows(
                            cid,
                            (&*ids as *const CFArray<CFNumber>).cast(),
                            2,
                        ))?;
                        let it = owned(SLSWindowQueryResultCopyWindows(&*query))?;
                        if SLSWindowIteratorGetCount(&*it) == 0
                            || !SLSWindowIteratorAdvance(&*it)
                            || !eligible(
                                SLSWindowIteratorGetTags(&*it),
                                SLSWindowIteratorGetLevel(&*it),
                            )
                        {
                            return None;
                        }
                        (
                            parent,
                            SLSWindowIteratorGetBounds(&*it),
                            SLSWindowIteratorGetLevel(&*it),
                        )
                    } else {
                        if !eligible(tags, level) {
                            return None;
                        }
                        (id, SLSWindowIteratorGetBounds(&*iter), level)
                    };
                    if !valid_frame(frame) {
                        return None;
                    }
                    Some(Target {
                        id,
                        space: active,
                        frame,
                        scale: scale(frame),
                        level,
                        sublevel: SLSGetWindowSubLevel(cid, id),
                    })
                })();
                target = selected;
            }
        }
        // Z-order changes must not churn the native subscription.
        windows.sort_unstable();
        Some(Focus { target, windows })
    }
}
fn eligible(tags: u64, level: i32) -> bool {
    tags & 1 != 0 && tags & ((1 << 39) | (1u64 << 60)) == 0 && level == 0
}
// Independently implemented from the WindowManager-backdrop lifetime signal
// documented by andrewcincotta/JankyBorders' macOS 27 fix. No timer or AX.
static CREATED: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];
#[derive(Default)]
pub struct MissionControl {
    backdrops: Vec<u32>,
}
impl MissionControl {
    pub fn update(&mut self, rescan: bool) -> bool {
        if rescan {
            // Startup, display/Space/wake changes, or a callback-buffer overflow.
            // This API
            // returns integer IDs stored as pointers, not retained CFNumbers.
            if let Some(windows) = CGWindowListCreate(CGWindowListOption::OptionOnScreenOnly, 0) {
                for i in 0..windows.count() {
                    let id = unsafe { windows.value_at_index(i) } as usize as u32;
                    self.consider(id);
                }
            }
        }
        for slot in &CREATED {
            let id = slot.swap(0, Ordering::AcqRel);
            if id != 0 {
                self.consider(id);
            }
        }
        // Space-removal notifications need not mean the window was destroyed.
        // Revalidate ownership too, so recycled WIDs cannot prolong suppression.
        self.backdrops.retain(|&id| is_backdrop(id));
        !self.backdrops.is_empty()
    }
    fn consider(&mut self, id: u32) {
        if !self.backdrops.contains(&id) && is_backdrop(id) {
            self.backdrops.push(id);
        }
    }
}
fn is_backdrop(id: u32) -> bool {
    unsafe {
        let cid = *G_CONNECTION;
        let mut level = 0;
        if SLSGetWindowLevel(cid, id, &mut level) != 0 || level != 19 {
            return false;
        }
        let mut owner = 0;
        let mut pid = 0;
        let mut name = [0u8; 64];
        if SLSGetWindowOwner(cid, id, &mut owner) != 0
            || SLSConnectionGetPID(owner, &mut pid) != 0
            || libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) != 13
            || &name[..13] != b"WindowManager"
        {
            return false;
        }
        let mut ordered = 0;
        let mut bounds = CGRect::ZERO;
        if SLSWindowIsOrderedIn(cid, id, &mut ordered) != 0
            || ordered == 0
            || SLSGetWindowBounds(cid, id, &mut bounds) != 0
        {
            return false;
        }
        let mut displays = [0; 32];
        let mut count = 0;
        CGGetActiveDisplayList(32, displays.as_mut_ptr(), &mut count) == CGError::Success
            && displays[..count as usize]
                .iter()
                .any(|&id| CGDisplayBounds(id) == bounds)
    }
}
pub fn move_to_space(id: u32, space: u64) -> crate::Result<()> {
    let ids = CFArray::from_retained_objects(&[CFNumber::new_i32(id as i32)]);
    unsafe {
        SLSMoveWindowsToManagedSpace(*G_CONNECTION, &*ids, space);
    }
    let spaces = NonNull::new(unsafe { SLSCopySpacesForWindows(*G_CONNECTION, 7, &*ids) })
        .ok_or("cannot query overlay Space membership")?;
    let spaces = unsafe { CFRetained::from_raw(spaces) };
    if !spaces.iter().any(|n| n.as_i64() == Some(space as i64)) {
        return Err("overlay did not reach the target Space".into());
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
pub const GEOMETRY: u32 = 1;
pub const FOCUS: u32 = 2;
pub const ORDER: u32 = 4;
pub const DISPLAYS_CHANGED: u32 = 8;
pub const INVALIDATE: u32 = 16;
pub const OVERVIEW: u32 = 32;
pub const RESCAN: u32 = 64;
pub static DIRTY: AtomicU32 = AtomicU32::new(FOCUS | OVERVIEW | RESCAN);
pub static TRACKED: AtomicU32 = AtomicU32::new(0);

pub static SLEEPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static OWN: AtomicU32 = AtomicU32::new(0);
// Global 1325/1326 observe WindowManager backdrops; connection-local
// subscriptions miss them. 1508/1401 report application focus and active Space.
// Local WM events 1334/1335 alone miss ordinary application focus changes.
const EVENTS: &[u32] = &[
    102, 103, 804, 806, 807, 808, 811, 815, 816, 1325, 1326, 1329, 1334, 1335, 1401, 1508,
];
fn event_window(event: u32, bytes: &[u8]) -> Option<u32> {
    let offset = match event {
        804..=816 => 0,
        1325 | 1326 => 8,
        _ => return None,
    };
    Some(u32::from_ne_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
static TRACE_COUNTS: [AtomicU32; EVENTS.len()] = [const { AtomicU32::new(0) }; EVENTS.len()];
pub fn trace_pending() {
    if TRACE.load(Ordering::Relaxed) {
        for (i, &event) in EVENTS.iter().enumerate() {
            let count = TRACE_COUNTS[i].swap(0, Ordering::Relaxed);
            if count != 0 {
                eprintln!("event={event} count={count}");
            }
        }
    }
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
    if wid == Some(OWN.load(Ordering::Relaxed)) {
        return;
    }
    if event == 1325
        && let Some(id) = wid
    {
        // Native callbacks may arrive off-thread. No allocation or native query.
        if !CREATED.iter().any(|slot| {
            slot.compare_exchange(0, id, Ordering::Release, Ordering::Relaxed)
                .is_ok()
        }) && DIRTY.fetch_or(RESCAN, Ordering::Release) == 0
        {
            wake();
        }
    }
    if TRACE.load(Ordering::Relaxed)
        && let Some(i) = EVENTS.iter().position(|&e| e == event)
    {
        TRACE_COUNTS[i].fetch_add(1, Ordering::Relaxed);
    }
    if event == 102 {
        SLEEPING.store(true, Ordering::Release);
    }
    if event == 103 {
        SLEEPING.store(false, Ordering::Release);
    }
    if event == 811 && wid != Some(TRACKED.load(Ordering::Relaxed)) {
        return;
    }
    let bits = if event == 103 {
        FOCUS | ORDER | DISPLAYS_CHANGED | INVALIDATE
    } else if event == 804 && wid == Some(TRACKED.load(Ordering::Relaxed)) {
        FOCUS | ORDER | INVALIDATE
    } else if event == 806 || event == 807 {
        if wid != Some(TRACKED.load(Ordering::Relaxed)) {
            return;
        }
        GEOMETRY
    } else if matches!(
        event,
        804 | 808 | 811 | 815 | 816 | 1325 | 1326 | 1329 | 1401
    ) {
        FOCUS | ORDER
    } else {
        FOCUS
    };
    let bits = if matches!(event, 103 | 1401) {
        bits | OVERVIEW | RESCAN // Rediscover existing backdrops after wake/Space changes.
    } else if matches!(event, 804 | 1325 | 1326) {
        bits | OVERVIEW
    } else {
        bits
    };
    if DIRTY.fetch_or(bits, Ordering::Release) == 0 {
        wake();
    }
}
unsafe extern "C-unwind" fn display_changed(
    _: u32,
    _: CGDisplayChangeSummaryFlags,
    _: *mut c_void,
) {
    if DIRTY.fetch_or(
        FOCUS | DISPLAYS_CHANGED | OVERVIEW | RESCAN,
        Ordering::Release,
    ) == 0
    {
        wake();
    }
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

pub struct Notifications {
    registered: u32,
    display: bool,
    tracked: Vec<u32>,
}
impl Notifications {
    pub fn new() -> crate::Result<Self> {
        let mut guard = Self {
            registered: 0,
            display: false,
            tracked: Vec::new(),
        };
        for (index, &event) in EVENTS.iter().enumerate() {
            let status = unsafe {
                if matches!(event, 1325 | 1326 | 1401 | 1508) {
                    SLSRegisterNotifyProc(global_callback, event, std::ptr::null_mut())
                } else {
                    SLSRegisterConnectionNotifyProc(
                        *G_CONNECTION,
                        callback,
                        event,
                        std::ptr::null_mut(),
                    )
                }
            };
            if status == 0 {
                guard.registered |= 1 << index;
            } else {
                eprintln!("riftborders: notification {event} unavailable ({status})");
                // These are required to avoid silently stale borders.
                if matches!(
                    event,
                    804 | 806 | 807 | 808 | 815 | 816 | 1325 | 1326 | 1329 | 1401 | 1508
                ) {
                    return Err(format!("required notification {event} unsupported").into());
                }
            }
        }
        // Never accept sleep suppression without its matching wake event.
        if guard.registered & 3 != 3 {
            for (i, &event) in EVENTS.iter().enumerate().take(2) {
                if guard.registered & (1 << i) != 0 {
                    unsafe {
                        SLSRemoveConnectionNotifyProc(
                            *G_CONNECTION,
                            callback,
                            event,
                            std::ptr::null_mut(),
                        );
                    }
                    guard.registered &= !(1 << i);
                }
            }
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
    pub fn track(&mut self, id: u32, windows: Option<&[u32]>) -> crate::Result<()> {
        if let Some(windows) = windows
            && self.tracked != windows
        {
            let count = i32::try_from(windows.len()).map_err(|_| "too many application windows")?;
            if count > 1024 {
                return Err("too many application windows for native notifications".into());
            }
            let status = unsafe {
                SLSRequestNotificationsForWindows(*G_CONNECTION, windows.as_ptr(), count)
            };
            if status != 0 {
                return Err(format!("window subscription: {status}").into());
            }
            self.tracked.clear();
            self.tracked.extend_from_slice(windows);
        }
        TRACKED.store(id, Ordering::Release);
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
            for (i, &e) in EVENTS.iter().enumerate() {
                if self.registered & (1 << i) != 0 {
                    if matches!(e, 1325 | 1326 | 1401 | 1508) {
                        SLSRemoveNotifyProc(global_callback, e, std::ptr::null_mut());
                    } else {
                        SLSRemoveConnectionNotifyProc(
                            *G_CONNECTION,
                            callback,
                            e,
                            std::ptr::null_mut(),
                        );
                    }
                }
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

// macOS 27 disassembly: (iterator, CFIndex) -> newly created CFArray.
pub fn corner_radius(id: u32) -> Option<f64> {
    type Get = unsafe extern "C" fn(*const CFType, isize) -> *mut CFArray<CFType>;
    static GET: std::sync::OnceLock<Option<Get>> = std::sync::OnceLock::new();
    let get = GET
        .get_or_init(|| unsafe {
            let p = libc::dlsym(
                libc::RTLD_DEFAULT,
                c"SLSWindowIteratorGetResolvedCornerRadii".as_ptr(),
            );
            if p.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut c_void, Get>(p))
            }
        })
        .as_ref()?;
    unsafe {
        let ids = CFArray::from_retained_objects(&[CFNumber::new_i32(id as i32)]);
        let query = owned(SLSWindowQueryWindows(
            *G_CONNECTION,
            (&*ids as *const CFArray<CFNumber>).cast(),
            2,
        ))?;
        let iter = owned(SLSWindowQueryResultCopyWindows(&*query))?;
        if SLSWindowIteratorGetCount(&*iter) <= 0 {
            return None;
        }
        let values = CFRetained::from_raw(NonNull::new(get(&*iter, 0))?);
        if !matches!(values.len(), 1 | 4) {
            return None;
        }
        let mut radius: Option<f64> = None;
        for value in values.iter() {
            let n = value.downcast::<CFNumber>().ok()?.as_f64()?;
            if !n.is_finite() || !(0.0..=500.).contains(&n) {
                return None;
            }
            // Standard CALayer supports only a uniform radius.
            if radius.is_some_and(|r| (r - n).abs() > 0.01) {
                return None;
            }
            radius = Some(n);
        }
        radius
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
