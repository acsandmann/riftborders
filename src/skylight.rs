use std::collections::HashSet;
use std::ffi::{CStr, c_void};
use std::sync::{LazyLock, Mutex, OnceLock};

use cgs::compositor::G_CONNECTION;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
};

mod displays;
mod events;
mod windows;

pub use displays::{MissionControl, invalidate_displays, maximized, work_areas};
pub use events::{
    APPEARANCE, COMMAND, CREATED, Changes, DEFERRED, DESTROYED, DISPLAYS_CHANGED, EventPort, FOCUS,
    GEOMETRY, INVALIDATE, LOST_LIFECYCLE, MEMBERSHIP, Notifications, ORDER, OVERVIEW, REPLACED,
    RESCAN, RESIZED, STOP, SUBSCRIPTIONS, TRACE, WindowChange, appearance, desktop_awake,
    invalidate_appearance, request,
};
pub use windows::{
    DOCUMENT, Focus, IGNORE_CYCLE, STICKY, Spaces, ax_trusted, focused, move_to_space,
    onscreen_windows, owner_of, refresh_target, visible_spaces, visible_windows, window_exists,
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
static OVERLAYS: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(Mutex::default);

// Late destroy notifications are harmless: only real tracked targets can be retired.
// Creation notifications can precede our local registration, so check ownership too.
pub fn overlay_created(id: u32) -> bool {
    is_own(id) || owner_of(id).is_some_and(is_daemon_connection)
}

pub(super) fn is_daemon_connection(owner: i32) -> bool {
    owner == *G_CONNECTION || connection_pid(owner) == Some(unsafe { libc::getpid() })
}
pub(super) fn connection_pid(owner: i32) -> Option<i32> {
    read(|pid| unsafe { SLSConnectionGetPID(owner, pid) })
}
fn process_name(pid: i32, bytes: &mut [u8]) -> Option<&[u8]> {
    let len = unsafe { libc::proc_name(pid, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    (len > 0).then(|| &bytes[..len as usize])
}
fn is_own(id: u32) -> bool { OVERLAYS.lock().unwrap().contains(&id) }

pub struct OverlayRegistration(u32);
impl OverlayRegistration {
    pub fn new(id: u32) -> Self {
        OVERLAYS.lock().unwrap().insert(id);
        Self(id)
    }
}
impl Drop for OverlayRegistration {
    fn drop(&mut self) { OVERLAYS.lock().unwrap().remove(&self.0); }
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
