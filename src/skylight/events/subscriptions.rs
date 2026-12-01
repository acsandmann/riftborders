use super::super::{ffi::*, owned};
use super::{EVENTS, TRACKED, callback, display_changed, global_callback};
use objc2_core_foundation::CFRunLoop;
use objc2_core_graphics::{
    CGDisplayRegisterReconfigurationCallback, CGDisplayRemoveReconfigurationCallback, CGError,
};
use std::sync::atomic::Ordering;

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
    over_limit: bool,
}
impl Notifications {
    pub fn new() -> crate::Result<Self> {
        let mut guard = Self {
            registered: 0,
            display: false,
            tracked: Vec::new(),
            over_limit: false,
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
                    804 | 806 | 807 | 808 | 815 | 816 | 1325 | 1326 | 1401 | 1508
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
    pub fn capabilities(&self) -> u32 {
        self.registered
    }

    pub fn track(&mut self, id: u32, windows: Option<Vec<u32>>) -> crate::Result<()> {
        TRACKED.store(id, Ordering::Release);
        let Some(mut windows) = windows else {
            return Ok(());
        };
        let over_limit = windows.len() > 1024;
        if over_limit && !self.over_limit {
            eprintln!("riftborders: native notifications cover at most 1024 windows");
        }
        self.over_limit = over_limit;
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
