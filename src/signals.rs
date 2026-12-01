use crate::Result;
use objc2_core_foundation::*;
use std::{
    os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
    sync::atomic::Ordering,
};

// A self-pipe keeps all CF calls out of the POSIX signal handler.
static SIGNAL_FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
extern "C" fn terminate(_: i32) {
    let fd = SIGNAL_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        unsafe {
            libc::write(fd, b"x".as_ptr().cast(), 1);
        }
    }
}
unsafe extern "C-unwind" fn signal_ready(
    _: *mut CFFileDescriptor,
    _: usize,
    _: *mut std::ffi::c_void,
) {
    if let Some(rl) = CFRunLoop::current() {
        rl.stop();
    }
}
pub(super) struct Signals {
    descriptor: CFRetained<CFFileDescriptor>,
    write: OwnedFd,
    old_int: libc::sighandler_t,
    old_term: libc::sighandler_t,
}
impl Signals {
    pub(super) fn new(rl: &CFRunLoop) -> Result<Self> {
        let mut fds = [0; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        unsafe {
            libc::fcntl(write.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK);
            libc::fcntl(write.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(read.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        }
        let descriptor = unsafe {
            CFFileDescriptor::new(
                None,
                read.as_raw_fd(),
                true,
                Some(signal_ready),
                std::ptr::null(),
            )
        }
        .ok_or("signal descriptor")?;
        let _ = read.into_raw_fd();
        let source = CFFileDescriptor::new_run_loop_source(None, Some(&descriptor), 0)
            .ok_or("signal source")?;
        unsafe {
            rl.add_source(Some(&source), kCFRunLoopCommonModes);
        }
        descriptor.enable_call_backs(kCFFileDescriptorReadCallBack);
        SIGNAL_FD.store(write.as_raw_fd(), Ordering::Relaxed);
        let old_int = unsafe { libc::signal(libc::SIGINT, terminate as *const () as usize) };
        let old_term = unsafe { libc::signal(libc::SIGTERM, terminate as *const () as usize) };
        Ok(Self {
            descriptor,
            write,
            old_int,
            old_term,
        })
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        debug_assert!(self.write.as_raw_fd() >= 0);
        SIGNAL_FD.store(-1, Ordering::Relaxed);
        self.descriptor.invalidate();
        unsafe {
            libc::signal(libc::SIGINT, self.old_int);
            libc::signal(libc::SIGTERM, self.old_term);
        }
    }
}
