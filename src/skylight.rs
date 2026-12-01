mod displays;
mod events;
mod ffi;
mod focus;
mod mission_control;
pub mod system;
mod windows;

pub use displays::{invalidate_displays, maximized, work_areas};
pub use events::{
    CREATED, DESTROYED, DISPLAYS_CHANGED, EventPort, FOCUS, GEOMETRY, INVALIDATE, MEMBERSHIP,
    MULTI, Notifications, ORDER, OVERFLOW, OVERVIEW, REMOVED, RESCAN, SLEEPING, TRACE, TRACE_EVENT,
    clear_wake, install_wake, request, take_pending, trace_pending,
};
pub use focus::{ax_trusted, focused};
pub use mission_control::MissionControl;
pub use windows::{
    Spaces, move_to_space, onscreen_windows, owner_of, refresh, refresh_stacking, visible_spaces,
    visible_windows,
};

use objc2_core_foundation::{CFRetained, CFType, CGRect};
use std::ptr::NonNull;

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
unsafe fn owned(p: *mut CFType) -> Option<CFRetained<CFType>> {
    NonNull::new(p).map(|p| unsafe { CFRetained::from_raw(p) })
}
static OWN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
static RETIRED: std::sync::Mutex<std::collections::VecDeque<(u32, std::time::Instant)>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

pub fn retired_overlay(id: u32, flags: u32) -> bool {
    if flags & MEMBERSHIP == 0 {
        return false;
    }
    let found = {
        let mut retired = RETIRED.lock().unwrap();
        retired.retain(|(_, time)| time.elapsed().as_secs() == 0);
        retired.iter().any(|&(wid, _)| id == wid)
    };
    found && owner_of(id).is_none_or(|owner| owner == *ffi::G_CONNECTION)
}

fn is_own(id: u32) -> bool {
    OWN.lock().unwrap().binary_search(&id).is_ok()
}
pub struct OwnWindow(u32);
impl OwnWindow {
    pub fn new(id: u32) -> Self {
        let mut own = OWN.lock().unwrap();
        if let Err(index) = own.binary_search(&id) {
            own.insert(index, id);
        }
        Self(id)
    }
}
impl Drop for OwnWindow {
    fn drop(&mut self) {
        let mut own = OWN.lock().unwrap();
        if let Ok(index) = own.binary_search(&self.0) {
            own.remove(index);
            drop(own);
            let mut retired = RETIRED.lock().unwrap();
            if retired.len() == 32 {
                retired.pop_front();
            }
            retired.push_back((self.0, std::time::Instant::now()));
        }
    }
}
