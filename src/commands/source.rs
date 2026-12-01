use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use objc2_core_foundation::*;

use crate::Result;
use crate::skylight::request;

pub const COMMAND: u32 = 1 << 18;
pub struct Watch {
    descriptor: CFRetained<CFFileDescriptor>,
    _queue: OwnedFd,
}
impl Watch {
    pub fn new(runloop: &CFRunLoop, socket: i32) -> Result<Self> {
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let queue = unsafe { OwnedFd::from_raw_fd(fd) };
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        let registration = |ident: i32, filter| libc::kevent {
            ident: ident as usize,
            filter,
            flags: libc::EV_ADD,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let events = [
            registration(socket, libc::EVFILT_READ),
            registration(libc::SIGINT, libc::EVFILT_SIGNAL),
            registration(libc::SIGTERM, libc::EVFILT_SIGNAL),
        ];
        if unsafe {
            libc::kevent(
                fd,
                events.as_ptr(),
                events.len() as i32,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        } < 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        let descriptor = unsafe {
            CFFileDescriptor::new(None, queue.as_raw_fd(), false, Some(ready), std::ptr::null())
        }
        .ok_or("command descriptor")?;
        let source = CFFileDescriptor::new_run_loop_source(None, Some(&descriptor), 0)
            .ok_or("command source")?;
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
            runloop.add_source(Some(&source), kCFRunLoopCommonModes);
        }
        descriptor.enable_call_backs(kCFFileDescriptorReadCallBack);
        Ok(Self { descriptor, _queue: queue })
    }
}
impl Drop for Watch {
    fn drop(&mut self) { self.descriptor.invalidate(); }
}
unsafe extern "C-unwind" fn ready(
    descriptor: *mut CFFileDescriptor,
    _: usize,
    _: *mut std::ffi::c_void,
) {
    let descriptor = unsafe { &*descriptor };
    let mut events = [unsafe { std::mem::zeroed::<libc::kevent>() }; 3];
    let now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let count = unsafe {
        libc::kevent(
            descriptor.native_descriptor(),
            std::ptr::null(),
            0,
            events.as_mut_ptr(),
            3,
            &now,
        )
    };
    for event in &events[..count.max(0) as usize] {
        if event.filter == libc::EVFILT_SIGNAL {
            if let Some(runloop) = CFRunLoop::current() {
                runloop.stop();
            }
        } else if event.filter == libc::EVFILT_READ {
            request(COMMAND);
        }
    }
    descriptor.enable_call_backs(kCFFileDescriptorReadCallBack);
}
