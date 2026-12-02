// Private ABI declarations verified against Rift and the SkyLight exports.
// Query objects are Core Foundation objects and are released on every path.
pub(super) use cgs::compositor::G_CONNECTION;
pub(super) use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};

pub(super) type Owned<T = CFType> = Option<CFRetained<T>>;

#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    pub(super) fn SLPSGetKeyFocusProcess(psn: *mut [u32; 2], fallback: *mut u8) -> i32;
    pub(super) fn SLSGetConnectionIDForPSN(cid: i32, psn: *const [u32; 2], owner: *mut i32) -> i32;
    pub(super) fn CGSCopyBestManagedDisplayForRect(cid: i32, rect: CGRect) -> Owned<CFString>;
    pub(super) fn CGSGetActiveSpace(cid: i32) -> u64;
    pub(super) fn SLSCopyManagedDisplaySpaces(
        cid: i32,
    ) -> Owned<CFArray<CFDictionary<CFString, CFType>>>;
    pub(super) fn SLSSpaceGetType(cid: i32, space: u64) -> i32;
    pub(super) fn SLSWindowQueryWindows(cid: i32, windows: &CFArray<CFNumber>, flags: i32)
    -> Owned;
    pub(super) fn SLSWindowQueryResultCopyWindows(query: *const CFType) -> Owned;
    pub(super) fn SLSWindowIteratorGetCount(iter: *const CFType) -> i32;
    pub(super) fn SLSWindowIteratorAdvance(iter: *const CFType) -> bool;
    pub(super) fn SLSWindowIteratorGetWindowID(iter: *const CFType) -> u32;
    pub(super) fn SLSWindowIteratorGetParentID(iter: *const CFType) -> u32;
    pub(super) fn SLSWindowIteratorGetTags(iter: *const CFType) -> u64;
    pub(super) fn SLSWindowIteratorGetAttributes(iter: *const CFType) -> u64;
    pub(super) fn SLSWindowIteratorGetLevel(iter: *const CFType) -> i32;
    pub(super) fn SLSWindowIteratorGetBounds(iter: *const CFType) -> CGRect;
    pub(super) fn SLSGetWindowAlpha(cid: i32, wid: u32, alpha: *mut f32) -> i32;
    pub(super) fn SLSWindowIsOrderedIn(cid: i32, wid: u32, ordered: *mut u8) -> i32;
    pub(super) fn SLSCopySpacesForWindows(
        cid: i32,
        mask: i32,
        windows: *const CFArray<CFNumber>,
    ) -> Owned<CFArray<CFNumber>>;
    pub(super) fn SLSMoveWindowsToManagedSpace(
        cid: i32,
        windows: *const CFArray<CFNumber>,
        space: u64,
    );
    pub(super) fn SLSGetWindowSubLevel(cid: i32, wid: u32) -> i32;
    pub(super) fn SLSGetWindowLevel(cid: i32, wid: u32, level: *mut i32) -> i32;
    pub(super) fn SLSGetWindowOwner(cid: i32, wid: u32, owner: *mut i32) -> i32;
    pub(super) fn SLSConnectionGetPID(cid: i32, pid: *mut i32) -> i32;
    pub(super) fn SLSGetWindowBounds(cid: i32, wid: u32, bounds: *mut CGRect) -> i32;
    pub(super) fn SLSRequestNotificationsForWindows(
        cid: i32,
        windows: *const u32,
        count: i32,
    ) -> i32;
}

unsafe extern "C" {
    pub(super) fn rb_move_overlay(
        connection: i32,
        id: u32,
        point: objc2_core_foundation::CGPoint,
    ) -> bool;
    pub(super) fn rb_corner_radius(iter: &CFType, index: isize) -> f64;
    pub(super) fn rb_ax_focused_window(pid: i32) -> u32;
    pub(super) fn rb_copy_app_windows(
        connection: i32,
        owner: i32,
        spaces: *const u64,
        count: usize,
    ) -> Owned;
    pub(super) fn rb_system_colors(dark: &mut bool) -> u32;
}
