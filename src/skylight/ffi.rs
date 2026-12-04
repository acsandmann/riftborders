// Private ABI declarations verified against Rift and the SkyLight exports.
// Query objects are Core Foundation objects and are released on every path.
pub(super) use cgs::compositor::G_CONNECTION;
pub(super) use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};

pub type NullableRetained<T = CFType> = Option<CFRetained<T>>;

pub(super) use std::ffi::c_void;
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
    pub fn SLSGetWindowAlpha(cid: i32, wid: u32, alpha: *mut f32) -> i32;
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

pub fn optional_symbol(name: &std::ffi::CStr) -> Option<*mut c_void> {
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    (!symbol.is_null()).then_some(symbol)
}

// SkyLight writes scalar outputs only on success.
pub(super) fn read<T: Default>(get: impl FnOnce(&mut T) -> i32) -> Option<T> {
    let mut value = T::default();
    (get(&mut value) == 0).then_some(value)
}
