use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_void};
use std::sync::{LazyLock, Mutex, OnceLock};

use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
};

mod compositor;
mod displays;
mod events;
mod sublevel;
mod windows;

pub use compositor::{CgsWindow, G_CONNECTION, LayerTransaction, SuspendedUpdates, WindowSurface};
pub use displays::{
    MissionControl, invalidate_displays, invalidate_work_areas, maximized, work_areas,
};
pub use events::{
    ACTIVATED, APPEARANCE, CHECK_SIBLINGS, COMMAND, CREATED, Changes, DEFERRED, DESTROYED,
    DISPLAYS_CHANGED, EventPort, FOCUS, GEOMETRY, INVALIDATE, LOST_LIFECYCLE, MEMBERSHIP,
    Notifications, ORDER, OVERVIEW, REMOVED, REPLACED, RESCAN, RESIZED, STOP, SUBSCRIPTIONS, TRACE,
    WindowChange, appearance, desktop_awake, invalidate_appearance, request,
};
pub use windows::{
    DOCUMENT, Focus, IGNORE_CYCLE, STICKY, Spaces, ax_trusted, corner_radius_available, focused,
    move_to_space, owner_of, refresh_target, refresh_targets_batch, scan_onscreen, visible_spaces,
    visible_windows, window_exists,
};

pub fn move_overlay_on_display_seed(id: u32, origin: CGPoint) -> bool {
    // This SkyLight entry point sends integer point coordinates to WindowServer
    // directly and avoids an AppKit WMBridge transaction for each position change.
    if (origin.x as i32) as f64 != origin.x || (origin.y as i32) as f64 != origin.y {
        return false;
    }
    type Seed = unsafe extern "C" fn() -> u32;
    type Move = unsafe extern "C" fn(i32, u32, *const CGPoint, u32) -> i32;
    static API: OnceLock<Option<(Seed, Move)>> = OnceLock::new();
    let Some((seed, move_window)) = API.get_or_init(|| unsafe {
        Some((
            symbol::<Seed>(c"SLSDisplayChangedSeed")?,
            symbol::<Move>(c"SLSMoveWindowOnMatchingDisplayChangedSeed")?,
        ))
    }) else {
        return false;
    };
    unsafe {
        let display_seed = seed();
        display_seed != 0
            && move_window(*G_CONNECTION, id, &origin, display_seed) == 0
            && seed() == display_seed
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub id: u32,
    pub owner: i32,
    pub sticky: bool,
    pub space: u64,
    pub frame: CGRect,
    pub scale: f64,
    pub radius: Option<f64>,
    pub level: i32,
    pub sublevel: i32,
}
static OVERLAYS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static SELF_PID: LazyLock<i32> = LazyLock::new(|| unsafe { libc::getpid() });

thread_local! {
    static LOCAL_OVERLAYS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static PROCESS_CACHE: RefCell<HashMap<(i32, i32), ProcessCacheEntry>> =
        RefCell::new(HashMap::new());
    static PSN_PID_CACHE: RefCell<HashMap<(i32, [u32; 2]), i32>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Copy, Default)]
struct ProcessCacheEntry {
    is_wm: Option<bool>,
    allowed: Option<bool>,
}

pub fn invalidate_app_cache() {
    PROCESS_CACHE.with_borrow_mut(|cache| {
        for entry in cache.values_mut() {
            entry.allowed = None;
        }
    });
}

pub fn invalidate_process_cache() {
    PROCESS_CACHE.with_borrow_mut(HashMap::clear);
    PSN_PID_CACHE.with_borrow_mut(HashMap::clear);
    windows::invalidate_query_cache();
}

pub(super) fn cached_is_wm(owner: i32, pid: i32) -> Option<bool> {
    if let Some(cached) =
        PROCESS_CACHE.with_borrow(|cache| cache.get(&(owner, pid)).and_then(|e| e.is_wm))
    {
        return Some(cached);
    }
    let is_wm = process_name(pid, &mut [0; 64])? == b"WindowManager";
    PROCESS_CACHE.with_borrow_mut(|cache| {
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.entry((owner, pid)).or_default().is_wm = Some(is_wm);
    });
    Some(is_wm)
}

pub(super) fn cached_app_allowed(
    owner: i32,
    pid: i32,
    compute: impl FnOnce(i32) -> (bool, bool),
) -> bool {
    if let Some(cached) =
        PROCESS_CACHE.with_borrow(|cache| cache.get(&(owner, pid)).and_then(|e| e.allowed))
    {
        return cached;
    }
    let (allowed, cacheable) = compute(pid);
    if cacheable {
        PROCESS_CACHE.with_borrow_mut(|cache| {
            if cache.len() >= 256 {
                cache.clear();
            }
            cache.entry((owner, pid)).or_default().allowed = Some(allowed);
        });
    }
    allowed
}

// Late destroy notifications are harmless: only real tracked targets can be retired.
// Creation notifications can precede our local registration, so check ownership too.
pub fn overlay_created(id: u32) -> bool {
    is_own_main(id) || owner_of(id).is_some_and(is_daemon_connection)
}

pub(super) fn is_daemon_connection(owner: i32) -> bool {
    owner == *G_CONNECTION || connection_pid(owner) == Some(*SELF_PID)
}

pub(super) fn is_daemon_owner_pid(owner: i32, pid: Option<i32>) -> bool {
    owner == *G_CONNECTION || pid.or_else(|| connection_pid(owner)) == Some(*SELF_PID)
}

pub(super) fn connection_pid(owner: i32) -> Option<i32> {
    read(|pid| unsafe { SLSConnectionGetPID(owner, pid) })
}

pub(super) fn cached_connection_pid(owner: i32, psn: [u32; 2]) -> Option<i32> {
    if let Some(pid) = PSN_PID_CACHE.with_borrow(|cache| cache.get(&(owner, psn)).copied()) {
        return Some(pid);
    }
    let pid = connection_pid(owner).filter(|&pid| pid > 0)?;
    PSN_PID_CACHE.with_borrow_mut(|cache| {
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert((owner, psn), pid);
    });
    Some(pid)
}

fn process_name(pid: i32, bytes: &mut [u8]) -> Option<&[u8]> {
    let len = unsafe { libc::proc_name(pid, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    (len > 0).then(|| &bytes[..len as usize])
}

fn is_own(id: u32) -> bool { OVERLAYS.lock().unwrap().binary_search(&id).is_ok() }

pub(super) fn is_own_main(id: u32) -> bool {
    LOCAL_OVERLAYS.with_borrow(|ids| ids.binary_search(&id).is_ok())
}

pub struct OverlayRegistration(u32);
impl OverlayRegistration {
    pub fn new(id: u32) -> Self {
        LOCAL_OVERLAYS.with_borrow_mut(|ids| {
            if let Err(pos) = ids.binary_search(&id) {
                ids.insert(pos, id);
            }
        });
        let mut shared = OVERLAYS.lock().unwrap();
        if let Err(pos) = shared.binary_search(&id) {
            shared.insert(pos, id);
        }
        Self(id)
    }
}
impl Drop for OverlayRegistration {
    fn drop(&mut self) {
        LOCAL_OVERLAYS.with_borrow_mut(|ids| {
            if let Ok(pos) = ids.binary_search(&self.0) {
                ids.remove(pos);
            }
        });
        let mut shared = OVERLAYS.lock().unwrap();
        if let Ok(pos) = shared.binary_search(&self.0) {
            shared.remove(pos);
        }
    }
}

pub struct Transaction(CFRetained<CFType>);

impl Transaction {
    pub fn new() -> Option<Self> { unsafe { SLSTransactionCreate(*G_CONNECTION) }.map(Self) }

    pub fn set_level(&self, wid: u32, level: i32) {
        unsafe { SLSTransactionSetWindowLevel(&*self.0, wid, level) };
    }

    pub fn set_sublevel(&self, wid: u32, sublevel: i32) {
        unsafe { SLSTransactionSetWindowSubLevel(&*self.0, wid, sublevel) };
    }

    pub fn set_frame(&self, wid: u32, frame: CGRect) -> crate::Result<()> {
        let region = compositor::CFRegion::from_rect(&CGRect::new(CGPoint::ZERO, frame.size))?;
        unsafe {
            SLSTransactionSetWindowShape(
                &*self.0,
                wid,
                frame.origin.x as f32,
                frame.origin.y as f32,
                region.as_ptr(),
            );
            SLSTransactionMoveWindowWithGroup(&*self.0, wid, frame.origin);
        }
        Ok(())
    }

    pub fn set_surface_bounds(&self, wid: u32, sid: u32, bounds: CGRect) {
        unsafe { SLSTransactionSetSurfaceBounds(&*self.0, wid, sid, bounds) };
    }

    pub fn move_window(&self, wid: u32, origin: CGPoint) {
        unsafe { SLSTransactionMoveWindowWithGroup(&*self.0, wid, origin) };
    }

    pub fn order_relative(&self, wid: u32, relative: u32, below: bool) {
        unsafe { SLSTransactionOrderWindow(&*self.0, wid, if below { -1 } else { 1 }, relative) };
    }

    pub fn order_out(&self, wid: u32) { unsafe { SLSTransactionOrderWindow(&*self.0, wid, 0, 0) }; }

    pub fn commit(self) { unsafe { SLSTransactionCommit(&*self.0, 0) }; }
}

// Private ABI declarations verified against Rift and the SkyLight exports.
// Query objects are Core Foundation objects and are released on every path.
pub type NullableRetained<T = CFType> = Option<CFRetained<T>>;
pub type WindowIds = CFArray<CFNumber>;
pub type Dictionary = CFDictionary<CFString, CFType>;
type Callback = extern "C" fn(u32, *mut c_void, usize, *mut c_void, i32);
type GlobalCallback = extern "C" fn(u32, *mut c_void, usize, *mut c_void);
#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    pub fn SLSGetEventPort(cid: i32, port: *mut u32) -> i32;
    pub fn SLEventCreateNextEvent(cid: i32) -> NullableRetained;
    pub fn SLPSGetKeyFocusProcess(psn: *mut [u32; 2], fallback: *mut u8) -> i32;
    pub fn SLSGetConnectionIDForPSN(cid: i32, psn: *const [u32; 2], owner: *mut i32) -> i32;
    pub fn CGSCopyBestManagedDisplayForRect(cid: i32, rect: CGRect) -> NullableRetained<CFString>;
    pub fn CGSGetActiveSpace(cid: i32) -> u64;
    pub fn SLSCopyManagedDisplaySpaces(cid: i32) -> NullableRetained<CFArray<Dictionary>>;
    pub fn SLSSpaceGetType(cid: i32, space: u64) -> i32;
    pub static SLSWindowQueryKeyOwner: &'static CFString;
    pub static SLSWindowQueryKeySpaces: &'static CFString;
    pub static SLSWindowQueryKeyWorkspaceWindowListOptions: &'static CFString;
    pub fn SLSWindowQueryCreate(values: &Dictionary) -> NullableRetained;
    pub fn SLSWindowQueryRun(cid: i32, query: &CFType, flags: i32) -> NullableRetained;
    pub fn SLSWindowQueryWindows(cid: i32, windows: &WindowIds, flags: i32) -> NullableRetained;
    pub fn SLSWindowQueryResultCopyWindows(query: *const CFType) -> NullableRetained;
    pub fn SLSWindowIteratorGetCount(iter: *const CFType) -> i32;
    pub fn SLSWindowIteratorAdvance(iter: *const CFType) -> bool;
    pub fn SLSWindowIteratorGetWindowID(iter: *const CFType) -> u32;
    pub fn SLSWindowIteratorGetParentID(iter: *const CFType) -> u32;
    pub fn SLSWindowIteratorGetTags(iter: *const CFType) -> u64;
    pub fn SLSWindowIteratorGetAttributes(iter: *const CFType) -> u64;
    pub fn SLSWindowIteratorGetLevel(iter: *const CFType) -> i32;
    pub fn SLSWindowIteratorGetBounds(iter: *const CFType) -> CGRect;
    pub fn SLSWindowIteratorGetAlpha(iter: *const CFType) -> f32;
    pub fn SLSWindowIsOrderedIn(cid: i32, wid: u32, ordered: *mut u8) -> i32;
    pub fn SLSCopySpacesForWindows(
        cid: i32,
        mask: i32,
        windows: *const WindowIds,
    ) -> NullableRetained<WindowIds>;
    pub fn SLSMoveWindowsToManagedSpace(cid: i32, windows: *const WindowIds, space: u64);
    pub fn SLSGetWindowSubLevel(cid: i32, wid: u32) -> i32;
    pub fn SLSGetWindowLevel(cid: i32, wid: u32, level: *mut i32) -> i32;
    pub fn SLSGetWindowOwner(cid: i32, wid: u32, owner: *mut i32) -> i32;
    pub fn SLSConnectionGetPID(cid: i32, pid: *mut i32) -> i32;
    pub fn SLSGetWindowBounds(cid: i32, wid: u32, bounds: *mut CGRect) -> i32;
    pub fn SLSRegisterNotifyProc(callback: GlobalCallback, event: u32, data: *mut c_void) -> i32;
    pub fn SLSRemoveNotifyProc(callback: GlobalCallback, event: u32, data: *mut c_void) -> i32;
    pub fn SLSRegisterConnectionNotifyProc(
        cid: i32,
        callback: Callback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    pub fn SLSRemoveConnectionNotifyProc(
        cid: i32,
        callback: Callback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    pub fn SLSRequestNotificationsForWindows(cid: i32, windows: *const u32, count: i32) -> i32;
    pub fn SLSTransactionCreate(cid: i32) -> NullableRetained;
    pub fn SLSTransactionSetWindowLevel(tx: *const CFType, wid: u32, level: i32);
    pub fn SLSTransactionSetWindowSubLevel(tx: *const CFType, wid: u32, sublevel: i32);
    pub fn SLSTransactionSetWindowShape(
        tx: *const CFType,
        wid: u32,
        x_offset: f32,
        y_offset: f32,
        shape: *mut CFType,
    );
    pub fn SLSTransactionSetSurfaceBounds(tx: *const CFType, wid: u32, sid: u32, bounds: CGRect);
    pub fn SLSTransactionMoveWindowWithGroup(tx: *const CFType, wid: u32, point: CGPoint);
    pub fn SLSTransactionOrderWindow(tx: *const CFType, wid: u32, order: i32, relative: u32);
    pub fn SLSTransactionCommit(tx: *const CFType, options: u32);
}

// The caller must supply the resolved symbol's exact pointer type and ABI.
pub(super) unsafe fn symbol<F: Copy>(name: &CStr) -> Option<F> {
    const { assert!(std::mem::size_of::<F>() == std::mem::size_of::<*mut c_void>()) };
    let address = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    (!address.is_null()).then(|| unsafe { std::mem::transmute_copy(&address) })
}

// SkyLight writes scalar outputs only on success.
pub(super) fn read<T: Default>(get: impl FnOnce(&mut T) -> i32) -> Option<T> {
    let mut value = T::default();
    (get(&mut value) == 0).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_registration_stays_synced_and_sorted() {
        let a = OverlayRegistration::new(30);
        let b = OverlayRegistration::new(10);
        let c = OverlayRegistration::new(20);
        for id in [10, 20, 30] {
            assert!(is_own(id));
            assert!(is_own_main(id));
        }
        assert!(!is_own(15));
        assert!(!is_own_main(15));
        drop(b);
        assert!(!is_own(10));
        assert!(!is_own_main(10));
        assert!(is_own(20) && is_own_main(20));
        drop((a, c));
        assert!(!is_own(20) && !is_own(30));
        assert!(!is_own_main(20) && !is_own_main(30));
    }

    #[test]
    fn process_cache_respects_cacheable_and_invalidation() {
        invalidate_process_cache();
        let mut calls = 0;
        let v = cached_app_allowed(100, 200, |_| {
            calls += 1;
            (true, false)
        });
        assert!(v);
        assert_eq!(calls, 1);
        // Uncacheable result is recomputed on next lookup.
        let v = cached_app_allowed(100, 200, |_| {
            calls += 1;
            (false, true)
        });
        assert!(!v);
        assert_eq!(calls, 2);
        // Cacheable result is served from cache.
        let v = cached_app_allowed(100, 200, |_| {
            calls += 1;
            (true, true)
        });
        assert!(!v);
        assert_eq!(calls, 2);
        // App cache invalidation forces recompute.
        invalidate_app_cache();
        let v = cached_app_allowed(100, 200, |_| {
            calls += 1;
            (true, true)
        });
        assert!(v);
        assert_eq!(calls, 3);
        invalidate_process_cache();
    }
}
