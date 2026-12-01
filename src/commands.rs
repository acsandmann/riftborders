pub mod source;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::Result;
use crate::daemon::State;

const LIMIT: usize = 16 * 1024;
struct SocketPath(PathBuf);
impl Drop for SocketPath {
    fn drop(&mut self) { let _ = fs::remove_file(&self.0); }
}

fn bind(path: &Path) -> Result<(UnixDatagram, SocketPath)> {
    match path.symlink_metadata() {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(path)?,
        Ok(_) => return Err("socket path is occupied".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let socket = UnixDatagram::bind(path)?;
    let guard = SocketPath(path.to_owned());
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    for option in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
        let size = (LIMIT * 4) as libc::c_int;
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
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok((socket, guard))
}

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
    let error = io::Error::last_os_error();
    if error.kind() == ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(error.into())
    }
}

pub fn send(path: &Path, message: &str, wait: bool) -> Result<Option<String>> {
    if message.len() > LIMIT {
        return Err("command too large".into());
    }
    if !wait && !path.try_exists()? {
        return Ok(None);
    }
    let (socket, _client) = bind(&path.with_file_name(format!("c.{}", std::process::id())))?;
    let deadline = Instant::now() + Duration::from_millis(300);
    loop {
        match socket.connect(path) {
            Ok(()) => break,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
                if !wait || Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e.into()),
        }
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

pub struct Commands {
    socket: UnixDatagram,
    path: SocketPath,
}
impl Commands {
    pub fn new(path: PathBuf) -> Result<Self> {
        let (socket, path) = bind(&path)?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket, path })
    }

    pub fn fd(&self) -> i32 { self.socket.as_raw_fd() }

    pub fn serve(&self, state: &mut State) {
        let mut bytes = [0; LIMIT + 1];
        let Ok((count, from)) = self.socket.recv_from(&mut bytes) else {
            return;
        };
        let Some(from) = from.as_pathname().filter(|p| p.parent() == self.path.0.parent()) else {
            return;
        };
        let result = if count > LIMIT || count == 0 {
            Err("invalid command length".into())
        } else {
            std::str::from_utf8(&bytes[..count])
                .map_err(Into::into)
                .and_then(|message| state.command(message))
        };
        let reply = match result {
            Ok(message) if message.len() < LIMIT => format!("+{message}"),
            Ok(_) => "-daemon response too large".into(),
            Err(error) => format!("-{error}"),
        };
        let _ = self.socket.send_to(reply.as_bytes(), from);
    }
}
