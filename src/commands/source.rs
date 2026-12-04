use std::ffi::c_void;
use std::os::fd::{AsRawFd, OwnedFd};
use std::ptr;

use dispatch2::{
    _dispatch_source_type_read, _dispatch_source_type_signal, DispatchObject, DispatchQueue,
    DispatchRetained, DispatchSource, dispatch_source_type_s,
};

use super::{COMMAND, STOP};
use crate::skylight::request;

pub struct CommandSources([DispatchRetained<DispatchSource>; 3]);

impl CommandSources {
    pub fn new(socket: OwnedFd) -> Self {
        let source = |kind: &dispatch_source_type_s, handle, callback| {
            let source = unsafe {
                DispatchSource::new(
                    ptr::from_ref(kind).cast_mut(),
                    handle,
                    0,
                    Some(DispatchQueue::main()),
                )
            };
            source.set_event_handler_f(callback);
            source
        };
        extern "C" fn command(_: *mut c_void) { request(COMMAND); }
        extern "C" fn stop(_: *mut c_void) { request(STOP); }

        let read = source(
            unsafe { &_dispatch_source_type_read },
            socket.as_raw_fd() as usize,
            command,
        );
        // Keep the descriptor alive until Dispatch is done watching it.
        read.set_finalizer(move || drop(socket));
        read.activate();
        let signal = |number| unsafe {
            libc::signal(number, libc::SIG_IGN);
            let source = source(&_dispatch_source_type_signal, number as usize, stop);
            source.activate();
            source
        };
        Self([read, signal(libc::SIGINT), signal(libc::SIGTERM)])
    }
}

impl Drop for CommandSources {
    fn drop(&mut self) {
        for source in &self.0 {
            source.cancel();
        }
    }
}
