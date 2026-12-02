mod displays;
mod events;
mod ffi;
mod focus;
mod mission_control;
pub mod system;
mod windows;

use std::ptr::NonNull;

pub use displays::{invalidate_displays, maximized, work_areas};
pub use events::*;
pub use focus::{Focus, ax_trusted, focused};
pub use mission_control::MissionControl;
use objc2_core_foundation::{CFRetained, CFType, CGPoint, CGRect};
pub use windows::*;

pub fn move_overlay(id: u32, origin: CGPoint) -> bool {
    use std::sync::OnceLock;

    // This SkyLight entry point sends integer point coordinates to WindowServer
    // directly and avoids an AppKit WMBridge transaction for each position change.
    if (origin.x as i32) as f64 != origin.x || (origin.y as i32) as f64 != origin.y {
        return false;
    }
    type Seed = unsafe extern "C" fn() -> u32;
    type Move = unsafe extern "C" fn(i32, u32, *const CGPoint, u32) -> i32;
    static API: OnceLock<Option<(Seed, Move)>> = OnceLock::new();
    let Some((seed, move_window)) = API.get_or_init(|| unsafe {
        let seed = libc::dlsym(libc::RTLD_DEFAULT, c"SLSDisplayChangedSeed".as_ptr());
        let move_window = libc::dlsym(
            libc::RTLD_DEFAULT,
            c"SLSMoveWindowOnMatchingDisplayChangedSeed".as_ptr(),
        );
        if seed.is_null() || move_window.is_null() {
            return None;
        }
        Some((
            std::mem::transmute::<*mut std::ffi::c_void, Seed>(seed),
            std::mem::transmute::<*mut std::ffi::c_void, Move>(move_window),
        ))
    }) else {
        return false;
    };
    unsafe {
        let display_seed = seed();
        display_seed != 0
            && move_window(*ffi::G_CONNECTION, id, &origin, display_seed) == 0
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
unsafe fn owned(p: *mut CFType) -> Option<CFRetained<CFType>> {
    NonNull::new(p).map(|p| unsafe { CFRetained::from_raw(p) })
}
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
static OVERLAYS: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(Mutex::default);

// Late destroy notifications are harmless: only real tracked targets can be retired.
// Creation notifications can precede our local registration, so check ownership too.
pub fn overlay_event(id: u32, flags: u32) -> bool {
    is_own(id) || flags & CREATED != 0 && owner_of(id).is_some_and(own_connection)
}

pub(super) fn own_connection(owner: i32) -> bool {
    owner == *ffi::G_CONNECTION || connection_pid(owner) == Some(unsafe { libc::getpid() })
}
pub(super) fn connection_pid(owner: i32) -> Option<i32> {
    let mut pid = 0;
    (unsafe { ffi::SLSConnectionGetPID(owner, &mut pid) } == 0).then_some(pid)
}
fn process_name(pid: i32, bytes: &mut [u8]) -> Option<&[u8]> {
    let len = unsafe { libc::proc_name(pid, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    (len > 0).then(|| &bytes[..len as usize])
}
fn is_own(id: u32) -> bool { OVERLAYS.lock().unwrap().contains(&id) }

pub struct OwnWindow(u32);
impl OwnWindow {
    pub fn new(id: u32) -> Self {
        OVERLAYS.lock().unwrap().insert(id);
        Self(id)
    }
}
impl Drop for OwnWindow {
    fn drop(&mut self) { OVERLAYS.lock().unwrap().remove(&self.0); }
}
