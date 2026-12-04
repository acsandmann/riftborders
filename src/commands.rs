pub mod source;

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::Result;

pub const COMMAND: u32 = 1 << 18;
pub const STOP: u32 = 1 << 19;

pub enum Request {
    Stop,
    Reload,
    Status,
    Enable(bool),
    Config,
}

impl Request {
    pub fn named(text: &str) -> Option<Self> {
        Some(match text {
            "stop" => Self::Stop,
            "reload" => Self::Reload,
            "status" | "doctor" => Self::Status,
            "enable" => Self::Enable(true),
            "disable" => Self::Enable(false),
            "config" => Self::Config,
            _ => return None,
        })
    }
}

const LIMIT: usize = 16 * 1024;
pub fn directory(home: &Path) -> Result<PathBuf> {
    let path = home.join("Library/Caches/git.acsandmann.riftborders");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&path)?;
    let meta = path.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        return Err("unsafe cache directory".into());
    }
    if meta.mode() & 0o777 != 0o700 {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(path)
}

pub fn instance_lock(directory: &Path) -> Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(directory.join("instance.lock"))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    match io::Error::last_os_error() {
        error if error.kind() == ErrorKind::WouldBlock => Ok(None),
        error => Err(error.into()),
    }
}

pub fn send(path: &Path, message: &str, startup_wait: Duration) -> Result<Option<String>> {
    if message.len() > LIMIT {
        return Err("command too large".into());
    }
    let client = CommandSocket::bind(path.with_file_name(format!("c.{}", std::process::id())))?;
    let socket = &client.socket;
    let deadline = Instant::now() + startup_wait;
    while let Err(error) = socket.connect(path) {
        if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) {
            return Err(error.into());
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    socket.send(message.as_bytes())?;
    let mut bytes = [0; LIMIT + 1];
    let count = socket.recv(&mut bytes)?;
    if count > LIMIT {
        return Err("daemon response too large".into());
    }
    let reply = std::str::from_utf8(&bytes[..count])?;
    match reply.as_bytes().first() {
        Some(b'+') => Ok(Some(reply[1..].to_owned())),
        Some(b'-') => Err(reply[1..].into()),
        _ => Err("invalid daemon response".into()),
    }
}

pub struct CommandSocket {
    pub(crate) socket: UnixDatagram,
    path: PathBuf,
}

impl Drop for CommandSocket {
    fn drop(&mut self) { let _ = fs::remove_file(&self.path); }
}

impl CommandSocket {
    pub fn bind(path: PathBuf) -> Result<Self> {
        match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&path)?,
            Ok(_) => return Err("socket path is occupied".into()),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let bound = Self {
            socket: UnixDatagram::bind(&path)?,
            path,
        };
        fs::set_permissions(&bound.path, fs::Permissions::from_mode(0o600))?;
        for option in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
            let size = (LIMIT * 4) as libc::c_int;
            let fd = bound.socket.as_raw_fd();
            let value = std::ptr::from_ref(&size).cast();
            let len = std::mem::size_of_val(&size) as _;
            if unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, option, value, len) } != 0 {
                return Err(io::Error::last_os_error().into());
            }
        }
        Ok(bound)
    }

    pub fn serve(&self, command: impl FnOnce(&str) -> Result<String>) {
        let mut bytes = [0; LIMIT + 1];
        let Ok((count, from)) = self.socket.recv_from(&mut bytes) else {
            return;
        };
        let Some(from) = from.as_pathname().filter(|p| p.parent() == self.path.parent()) else {
            return;
        };
        let result = (|| {
            if !(1..=LIMIT).contains(&count) {
                return Err("invalid command length".into());
            }
            command(std::str::from_utf8(&bytes[..count])?)
        })();
        let (prefix, mut message) = match result {
            Ok(message) => ('+', message),
            Err(error) => ('-', error.to_string()),
        };
        let reply = if message.len() < LIMIT {
            message.insert(0, prefix);
            message.as_str()
        } else {
            "-daemon response too large"
        };
        if let Err(error) = self.socket.send_to(reply.as_bytes(), from)
            && !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused)
        {
            eprintln!("riftborders: sending command reply: {error}");
        }
    }
}
