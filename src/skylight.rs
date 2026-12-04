mod displays;
mod events;
mod ffi;
mod focus;
mod mission_control;
pub mod system;
mod windows;

pub use displays::{invalidate_displays, maximized, work_areas};
use events::SLEEPING;
pub use events::{
    CREATED, Changes, DESTROYED, DISPLAYS_CHANGED, EventPort, FOCUS, GEOMETRY, INVALIDATE,
    LOST_LIFECYCLE, MEMBERSHIP, Notifications, ORDER, OVERVIEW, REMOVED, REPLACED, RESCAN, RESIZED,
    TRACE, WindowChange, request,
};
pub use focus::{Focus, ax_trusted, focused};
pub use mission_control::MissionControl;
use objc2_core_foundation::{CGPoint, CGRect};
pub use windows::{
    DOCUMENT, IGNORE_CYCLE, STICKY, Spaces, move_to_space, onscreen_windows, owner_of,
    refresh_target, visible_spaces, visible_window, visible_windows, window_exists,
};

pub fn move_overlay_on_display_seed(id: u32, origin: CGPoint) -> bool {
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
        let seed = ffi::optional_symbol(c"SLSDisplayChangedSeed")?;
        let move_window = ffi::optional_symbol(c"SLSMoveWindowOnMatchingDisplayChangedSeed")?;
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
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
static OVERLAYS: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(Mutex::default);

// Late destroy notifications are harmless: only real tracked targets can be retired.
// Creation notifications can precede our local registration, so check ownership too.
pub fn overlay_created(id: u32) -> bool {
    is_own(id) || owner_of(id).is_some_and(is_daemon_connection)
}

pub(super) fn is_daemon_connection(owner: i32) -> bool {
    owner == *ffi::G_CONNECTION || connection_pid(owner) == Some(unsafe { libc::getpid() })
}
pub(super) fn connection_pid(owner: i32) -> Option<i32> {
    ffi::read(|pid| unsafe { ffi::SLSConnectionGetPID(owner, pid) })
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
