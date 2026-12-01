use crate::{Result, skylight::request};
use objc2_core_foundation::*;
use std::{
    collections::HashMap,
    fs::{File, Metadata, OpenOptions},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::PathBuf,
};

pub const CHANGED: u32 = 1 << 10;

type Stamp = (u64, u64, i64, i64, u64);
fn stamp(meta: Metadata) -> Stamp {
    (
        meta.dev(),
        meta.ino(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.len(),
    )
}

pub struct Watch {
    descriptor: CFRetained<CFFileDescriptor>,
    queue: OwnedFd,
    files: HashMap<PathBuf, (File, u64, u64)>,
    paths: Vec<PathBuf>,
    stamps: Vec<Option<Stamp>>,
}

impl Watch {
    pub fn new(paths: Vec<PathBuf>, runloop: &CFRunLoop) -> Result<Self> {
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let queue = unsafe { OwnedFd::from_raw_fd(queue) };
        unsafe { libc::fcntl(queue.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        let descriptor = unsafe {
            CFFileDescriptor::new(
                None,
                queue.as_raw_fd(),
                false,
                Some(ready),
                std::ptr::null(),
            )
        }
        .ok_or("config watch descriptor")?;
        let source = CFFileDescriptor::new_run_loop_source(None, Some(&descriptor), 0)
            .ok_or("config watch source")?;
        let mut result = Self {
            descriptor,
            queue,
            files: HashMap::new(),
            paths,
            stamps: Vec::new(),
        };
        result.file_changed();
        unsafe { runloop.add_source(Some(&source), kCFRunLoopCommonModes) };
        result
            .descriptor
            .enable_call_backs(kCFFileDescriptorReadCallBack);
        Ok(result)
    }

    pub fn file_changed(&mut self) -> bool {
        let mut next = Vec::with_capacity(self.paths.len());
        for path in &self.paths {
            // Arm parents before checking descendants so creation during a refresh is observed.
            let ancestors: Vec<_> = path.ancestors().collect();
            for candidate in ancestors.into_iter().rev() {
                let Ok(meta) = candidate.metadata() else {
                    self.files.remove(candidate);
                    continue;
                };
                if !meta.is_dir() && !meta.is_file() {
                    continue;
                }
                let identity = (meta.dev(), meta.ino());
                if self
                    .files
                    .get(candidate)
                    .is_some_and(|(_, dev, ino)| (*dev, *ino) == identity)
                {
                    continue;
                }
                if let Ok(file) = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(candidate)
                    && watch(&self.queue, &file).is_ok()
                {
                    self.files
                        .insert(candidate.to_owned(), (file, identity.0, identity.1));
                }
            }
            next.push(path.metadata().ok().map(stamp));
        }
        let changed = next != self.stamps;
        self.stamps = next;
        changed
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.descriptor.invalidate();
    }
}

fn watch(queue: &OwnedFd, file: &File) -> Result<()> {
    let event = libc::kevent {
        ident: file.as_raw_fd() as usize,
        filter: libc::EVFILT_VNODE,
        flags: libc::EV_ADD | libc::EV_CLEAR,
        fflags: libc::NOTE_WRITE
            | libc::NOTE_EXTEND
            | libc::NOTE_RENAME
            | libc::NOTE_DELETE
            | libc::NOTE_REVOKE,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    if unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            &event,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

unsafe extern "C-unwind" fn ready(
    descriptor: *mut CFFileDescriptor,
    _: usize,
    _: *mut std::ffi::c_void,
) {
    let descriptor = unsafe { &*descriptor };
    let mut events = [unsafe { std::mem::zeroed::<libc::kevent>() }; 4];
    let now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::kevent(
            descriptor.native_descriptor(),
            std::ptr::null(),
            0,
            events.as_mut_ptr(),
            4,
            &now,
        )
    };
    request(CHANGED);
    descriptor.enable_call_backs(kCFFileDescriptorReadCallBack);
}
