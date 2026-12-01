use crate::{Result, daemon::State};
use objc2_core_foundation::*;
use std::{
    os::{
        fd::AsRawFd,
        unix::{
            fs::{OpenOptionsExt, PermissionsExt},
            net::UnixDatagram,
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const LIMIT: usize = 16 * 1024;

struct SocketPath(PathBuf);
impl Drop for SocketPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn configure_buffers(socket: &UnixDatagram) -> Result<()> {
    // Darwin's default datagram buffers are smaller than our protocol limit.
    for option in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
        let size: libc::c_int = (LIMIT * 4) as _;
        if unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&size as *const libc::c_int).cast(),
                std::mem::size_of_val(&size) as _,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

pub(super) fn send(socket: &Path, message: &str, wait: bool) -> Result<Option<String>> {
    if message.len() > LIMIT {
        return Err("command is too large".into());
    }
    if !wait && !socket.try_exists()? {
        return Ok(None);
    }
    let path = socket.with_file_name(format!("c.{}", std::process::id()));
    remove_socket(&path)?;
    let client = UnixDatagram::bind(&path)?;
    let _path = SocketPath(path);
    configure_buffers(&client)?;
    let deadline = Instant::now() + Duration::from_millis(300);
    loop {
        match client.connect(socket) {
            Ok(()) => break,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                if !wait || Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(format!("cannot connect to Rift Borders: {error}").into()),
        }
    }
    client.set_read_timeout(Some(Duration::from_secs(3)))?;
    client.set_write_timeout(Some(Duration::from_secs(1)))?;
    client.send(message.as_bytes())?;
    let mut bytes = [0; LIMIT + 1];
    let count = client.recv(&mut bytes)?;
    if count > LIMIT {
        return Err("daemon response is too large".into());
    }
    let reply = std::str::from_utf8(&bytes[..count])?;
    match reply.as_bytes().first() {
        Some(b'+') => Ok(Some(reply[1..].to_owned())),
        Some(b'-') => Err(reply[1..].into()),
        _ => Err("no valid reply from Rift Borders".into()),
    }
}

pub(super) fn directory(home: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let path = home.join("Library/Caches/git.acsandmann.riftborders");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&path)?;
    let metadata = path.symlink_metadata()?;
    if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err("Rift Borders cache directory must be owned by the current user".into());
    }
    if metadata.mode() & 0o777 != 0o700 {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(path)
}
pub(super) fn instance_lock(directory: &Path) -> Result<Option<std::fs::File>> {
    let path = directory.join("instance.lock");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::WouldBlock {
            return Ok(None);
        }
        return Err(error.into());
    }
    Ok(Some(file))
}

fn remove_socket(path: &Path) -> Result<()> {
    use std::os::unix::fs::FileTypeExt;
    match path.symlink_metadata() {
        Ok(meta) if meta.file_type().is_socket() => std::fs::remove_file(path)?,
        Ok(_) => return Err("command socket path is occupied".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub(super) struct Commands {
    descriptor: CFRetained<CFFileDescriptor>,
    _socket: Box<(UnixDatagram, *mut State)>,
    _path: SocketPath,
}

impl Commands {
    pub(super) fn new(path: PathBuf, runloop: &CFRunLoop, state: &mut State) -> Result<Self> {
        remove_socket(&path)?;
        let socket = UnixDatagram::bind(&path)?;
        let path = SocketPath(path);
        std::fs::set_permissions(&path.0, std::fs::Permissions::from_mode(0o600))?;
        socket.set_nonblocking(true)?;
        configure_buffers(&socket)?;
        let mut socket = Box::new((socket, state as *mut State));
        let context = CFFileDescriptorContext {
            version: 0,
            info: (&mut *socket as *mut (UnixDatagram, *mut State)).cast(),
            retain: None,
            release: None,
            copyDescription: None,
        };
        let descriptor = unsafe {
            CFFileDescriptor::new(
                None,
                socket.0.as_raw_fd(),
                false,
                Some(commands_ready),
                &context,
            )
        }
        .ok_or("command descriptor")?;
        let source = CFFileDescriptor::new_run_loop_source(None, Some(&descriptor), 0)
            .ok_or("command source")?;
        unsafe { runloop.add_source(Some(&source), kCFRunLoopCommonModes) };
        descriptor.enable_call_backs(kCFFileDescriptorReadCallBack);
        Ok(Self {
            descriptor,
            _socket: socket,
            _path: path,
        })
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        self.descriptor.invalidate();
    }
}

pub(super) type Reply = (UnixDatagram, PathBuf);

pub(super) fn respond(socket: &UnixDatagram, to: &Path, result: Result<String>) {
    let reply = match result {
        Ok(message) if message.len() < LIMIT => format!("+{message}"),
        Ok(_) => "-daemon response is too large".into(),
        Err(error) => format!("-{error}"),
    };
    let _ = socket.send_to(reply.as_bytes(), to);
}

unsafe extern "C-unwind" fn commands_ready(
    descriptor: *mut CFFileDescriptor,
    _: usize,
    info: *mut std::ffi::c_void,
) {
    let (socket, state) = unsafe { &*info.cast::<(UnixDatagram, *mut State)>() };
    let mut bytes = [0; LIMIT + 1];
    if let Ok((count, from)) = socket.recv_from(&mut bytes)
        && let Some(from) = from.as_pathname()
        && socket
            .local_addr()
            .ok()
            .and_then(|address| Some(address.as_pathname()?.parent()? == from.parent()?))
            == Some(true)
    {
        objc2::rc::autoreleasepool(|_| {
            let state = unsafe { &mut **state };
            let result = match std::str::from_utf8(&bytes[..count]) {
                _ if count > LIMIT => Err("command is too large".into()),
                Ok("reload") => match socket.try_clone() {
                    Ok(socket) => match state.reload(Some((socket, from.to_owned()))) {
                        Ok(()) => return,
                        Err(error) => Err(error),
                    },
                    Err(error) => Err(error.into()),
                },
                Ok(message) if !message.is_empty() => state.command(message),
                _ => Err("expected a UTF-8 command".into()),
            };
            respond(socket, from, result);
        });
    }
    unsafe { &*descriptor }.enable_call_backs(kCFFileDescriptorReadCallBack);
}
