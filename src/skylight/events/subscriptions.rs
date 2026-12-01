use std::sync::atomic::Ordering;

use objc2_core_foundation::CFRunLoop;
use objc2_core_graphics::{
    CGDisplayRegisterReconfigurationCallback, CGDisplayRemoveReconfigurationCallback, CGError,
};

use super::super::ffi::*;
use super::super::owned;
use super::{EVENTS, TRACKED, callback, display_changed, global_callback};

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
    fn drop(&mut self) { self.0.invalidate(); }
}

fn global(event: u32) -> bool { matches!(event, 723 | 1322 | 1325 | 1326 | 1401 | 1508) }
fn remove(event: u32) {
    unsafe {
        if global(event) {
            SLSRemoveNotifyProc(global_callback, event, std::ptr::null_mut());
        } else {
            SLSRemoveConnectionNotifyProc(*G_CONNECTION, callback, event, std::ptr::null_mut());
        }
    }
}

#[derive(Default)]
pub struct Notifications {
    registered: u32,
    display: bool,
    tracked: Vec<u32>,
}
impl Notifications {
    pub fn new() -> crate::Result<Self> {
        let mut guard = Self::default();
        for (index, &event) in EVENTS.iter().enumerate() {
            let status = unsafe {
                if global(event) {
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
            } else if matches!(
                event,
                804 | 806 | 807 | 808 | 815 | 816 | 1325 | 1326 | 1401 | 1508
            ) {
                return Err(format!("required notification {event} unavailable ({status})").into());
            }
        }
        // Never suppress sleep without the matching wake notification.
        if guard.registered & 3 != 3 {
            for (i, &event) in EVENTS[..2].iter().enumerate() {
                if guard.registered & (1 << i) != 0 {
                    remove(event);
                }
            }
            guard.registered &= !3;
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

    pub fn capabilities(&self) -> u32 { self.registered }

    pub fn tracks(&self, id: u32) -> bool { self.tracked.binary_search(&id).is_ok() }

    pub fn track(&mut self, id: u32, mut windows: Vec<u32>) -> crate::Result<()> {
        TRACKED.store(id, Ordering::Release);
        windows.truncate(1024);
        windows.sort_unstable();
        if self.tracked == windows {
            return Ok(());
        }
        let status = unsafe {
            SLSRequestNotificationsForWindows(*G_CONNECTION, windows.as_ptr(), windows.len() as i32)
        };
        if status != 0 {
            return Err(format!("window subscription: {status}").into());
        }
        self.tracked = windows;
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
        }
        for (i, &event) in EVENTS.iter().enumerate() {
            if self.registered & (1 << i) != 0 {
                remove(event);
            }
        }
    }
}
