use super::{Config, Result};
use std::{
    fs,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn load(path: &Path, text: &str) -> Result<Config> {
    // The config is a shell program. Capture its borders invocation without
    // starting another daemon or requiring the JankyBorders binary.
    let dir = TempDir::new()?;
    let shim = dir.0.join("borders");
    let capture = dir.0.join("args");
    fs::write(
        &shim,
        "#!/bin/sh\nprintf '%s\\0' \"$@\" >> \"$RIFTBORDERS_CONFIG_ARGS\"\n",
    )?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700))?;
    let mut paths = vec![dir.0.clone()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = path.canonicalize()?;
    let interpreter = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("#!"))
        .unwrap_or("/bin/bash");
    let mut words = interpreter.split_whitespace();
    let mut child = Command::new(words.next().ok_or("empty bordersrc interpreter")?)
        .args(words)
        .arg(&path)
        .env("PATH", std::env::join_paths(paths)?)
        .env("RIFTBORDERS_CONFIG_ARGS", &capture)
        .process_group(0)
        .spawn()?;
    let status = wait_for_script(&mut child)?;
    if !status.success() {
        return Err(format!("{} exited with {status}", path.display()).into());
    }
    let args = fs::read_to_string(capture)
        .map_err(|e| format!("{} did not invoke borders: {e}", path.display()))?;
    let mut config = Config::janky();
    if config
        .apply(args.split_terminator('\0').filter(|s| !s.is_empty()))?
        .window
        .is_some()
    {
        return Err("apply-to requires a running Rift Borders instance".into());
    }
    Ok(config)
}

fn wait_for_script(child: &mut std::process::Child) -> Result<std::process::ExitStatus> {
    let result = (|| {
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let change = libc::kevent {
            ident: child.id() as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let mut event = change;
        let timeout = libc::timespec {
            tv_sec: 1,
            tv_nsec: 0,
        };
        let count = unsafe { libc::kevent(fd.as_raw_fd(), &change, 1, &mut event, 1, &timeout) };
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if count == 1 && event.flags & libc::EV_ERROR == 0 {
            return Ok(child.wait()?);
        }
        Err("bordersrc did not finish within one second".into())
    })();
    if result.is_err() {
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
        let _ = child.wait();
    }
    result
}

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Result<Self> {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let mut path = std::env::temp_dir()
            .join("riftborders.XXXXXX")
            .into_os_string()
            .into_vec();
        path.push(0);
        let dir = unsafe { libc::mkdtemp(path.as_mut_ptr().cast()) };
        if dir.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Self(
            Path::new(std::ffi::OsStr::from_bytes(&path[..path.len() - 1])).to_path_buf(),
        ))
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Paint;

    #[test]
    fn reads_bash_array_and_preserves_quoted_arguments() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.join("bordersrc");
        fs::write(
            &path,
            r#"#!/bin/bash
name="iPhone Mirroring"
options=(width=2.5 "blacklist=$name,Terminal" 'active_color=gradient(top_left=0xff000000,bottom_right=0xffffffff)')
borders "${options[@]}"
"#,
        )
        .unwrap();
        let config = load(&path, &fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(config.style.width, 2.5);
        assert_eq!(config.blacklist, ["iPhone Mirroring", "Terminal"]);
        assert_eq!(
            config.style.active,
            Paint::Gradient {
                left: 0xff000000,
                right: 0xffffffff,
                descending: true
            }
        );
    }
}
