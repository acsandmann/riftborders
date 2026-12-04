use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

pub fn command(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_riftborders"));
    command.env("HOME", home).env_remove("XDG_CONFIG_HOME");
    command
}

pub struct Daemon {
    pub home: PathBuf,
    pub child: Child,
}

impl Daemon {
    pub fn start(options: &[&str]) -> Self {
        let home = PathBuf::from(format!("/tmp/rift-test-{}", std::process::id()));
        std::fs::create_dir(&home).unwrap();
        let child = command(&home).args(options).stdout(Stdio::null()).spawn().unwrap();
        let mut daemon = Self { home, child };
        assert!(
            wait_for(Duration::from_secs(3), || {
                assert!(
                    daemon.child.try_wait().unwrap().is_none(),
                    "daemon exited at startup"
                );
                let status = command(&daemon.home).arg("status").output().unwrap();
                status.status.success() && status.stdout.starts_with(b"running ")
            }),
            "daemon command socket did not become ready"
        );
        daemon
    }

    pub fn stop(&mut self) -> std::io::Result<ExitStatus> {
        if let Some(status) = self.child.try_wait()? {
            return Ok(status);
        }
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        self.child.wait()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.stop();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

pub fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
