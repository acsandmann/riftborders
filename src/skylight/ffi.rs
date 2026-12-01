// Private ABI declarations verified against Rift and the SkyLight exports.
// Query objects are Core Foundation objects and are released on every path.
pub(super) use std::ffi::c_void;

pub(super) use cgs::compositor::G_CONNECTION;
pub(super) use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};

type Callback = extern "C" fn(u32, *mut c_void, usize, *mut c_void, i32);
type GlobalCallback = extern "C" fn(u32, *mut c_void, usize, *mut c_void);
#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    pub(in crate::skylight) fn SLSGetEventPort(cid: i32, port: *mut u32) -> i32;
    pub(in crate::skylight) fn SLEventCreateNextEvent(cid: i32) -> *mut CFType;
    pub(in crate::skylight) fn SLPSGetKeyFocusProcess(psn: *mut [u32; 2], fallback: *mut u8)
    -> i32;
    pub(in crate::skylight) fn SLSGetConnectionIDForPSN(
        cid: i32,
        psn: *const [u32; 2],
        owner: *mut i32,
    ) -> i32;
    pub(in crate::skylight) fn CGSCopyBestManagedDisplayForRect(
        cid: i32,
        rect: CGRect,
    ) -> *mut CFString;
    pub(in crate::skylight) fn CGSGetActiveSpace(cid: i32) -> u64;
    pub(in crate::skylight) fn SLSCopyManagedDisplaySpaces(
        cid: i32,
    ) -> *mut CFArray<CFDictionary<CFString, CFType>>;
    pub(in crate::skylight) fn SLSSpaceGetType(cid: i32, space: u64) -> i32;
    pub(in crate::skylight) static SLSWindowQueryKeyOwner: &'static CFString;
    pub(in crate::skylight) static SLSWindowQueryKeySpaces: &'static CFString;
    pub(in crate::skylight) static SLSWindowQueryKeyWorkspaceWindowListOptions: &'static CFString;
    pub(in crate::skylight) fn SLSWindowQueryCreate(values: *const CFDictionary) -> *mut CFType;
    pub(in crate::skylight) fn SLSWindowQueryRun(
        cid: i32,
        query: *const CFType,
        flags: i32,
    ) -> *mut CFType;
    pub(in crate::skylight) fn SLSWindowQueryWindows(
        cid: i32,
        windows: *const CFType,
        flags: i32,
    ) -> *mut CFType;
    pub(in crate::skylight) fn SLSWindowQueryResultCopyWindows(query: *const CFType)
    -> *mut CFType;
    pub(in crate::skylight) fn SLSWindowIteratorGetCount(iter: *const CFType) -> i32;
    pub(in crate::skylight) fn SLSWindowIteratorAdvance(iter: *const CFType) -> bool;
    pub(in crate::skylight) fn SLSWindowIteratorGetWindowID(iter: *const CFType) -> u32;
    pub(in crate::skylight) fn SLSWindowIteratorGetParentID(iter: *const CFType) -> u32;
    pub(in crate::skylight) fn SLSWindowIteratorGetTags(iter: *const CFType) -> u64;
    pub(in crate::skylight) fn SLSWindowIteratorGetAttributes(iter: *const CFType) -> u64;
    pub(in crate::skylight) fn SLSWindowIteratorGetLevel(iter: *const CFType) -> i32;
    pub(in crate::skylight) fn SLSWindowIteratorGetBounds(iter: *const CFType) -> CGRect;
    pub(in crate::skylight) fn SLSGetWindowAlpha(cid: i32, wid: u32, alpha: *mut f32) -> i32;
    pub(in crate::skylight) fn SLSWindowIsOrderedIn(cid: i32, wid: u32, ordered: *mut u8) -> i32;
    pub(in crate::skylight) fn SLSCopySpacesForWindows(
        cid: i32,
        mask: i32,
        windows: *const CFArray<CFNumber>,
    ) -> *mut CFArray<CFNumber>;
    pub(in crate::skylight) fn SLSMoveWindowsToManagedSpace(
        cid: i32,
        windows: *const CFArray<CFNumber>,
        space: u64,
    );
    pub(in crate::skylight) fn SLSGetWindowSubLevel(cid: i32, wid: u32) -> i32;
    pub(in crate::skylight) fn SLSGetWindowLevel(cid: i32, wid: u32, level: *mut i32) -> i32;
    pub(in crate::skylight) fn SLSGetWindowOwner(cid: i32, wid: u32, owner: *mut i32) -> i32;
    pub(in crate::skylight) fn SLSConnectionGetPID(cid: i32, pid: *mut i32) -> i32;
    pub(in crate::skylight) fn SLSGetWindowBounds(cid: i32, wid: u32, bounds: *mut CGRect) -> i32;
    pub(in crate::skylight) fn SLSRegisterNotifyProc(
        callback: GlobalCallback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    pub(in crate::skylight) fn SLSRemoveNotifyProc(
        callback: GlobalCallback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    pub(in crate::skylight) fn SLSRegisterConnectionNotifyProc(
        cid: i32,
        callback: Callback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    pub(in crate::skylight) fn SLSRemoveConnectionNotifyProc(
        cid: i32,
        callback: Callback,
        event: u32,
        data: *mut c_void,
    ) -> i32;
    pub(in crate::skylight) fn SLSRequestNotificationsForWindows(
        cid: i32,
        windows: *const u32,
        count: i32,
    ) -> i32;
}
