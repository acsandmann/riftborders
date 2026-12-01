// Full-process regression: the daemon must drain SkyLight's event port.
// Run only on an unlocked desktop; briefly orders a small transparent window.
use std::{
    fs::File,
    process::{Child, Command, Stdio},
    time::Duration,
};
struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.0.id() as i32, libc::SIGTERM);
        }
        let _ = self.0.wait();
    }
}
#[test]
#[ignore = "requires an unlocked macOS desktop"]
fn daemon_receives_native_window_notifications() {
    use cgs::compositor::CgsWindow;
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    let path = std::env::temp_dir().join(format!("riftborders-events-{}.log", std::process::id()));
    let log = File::create(&path).unwrap();
    let mut daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_riftborders"))
            .env("RIFTBORDERS_TRACE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        daemon.0.try_wait().unwrap().is_none(),
        "daemon exited at startup"
    );
    let duplicate = Command::new(env!("CARGO_BIN_EXE_riftborders"))
        .output()
        .unwrap();
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("another RiftBorders instance"));
    {
        let window = CgsWindow::new_compositor(
            CGRect::new(CGPoint::new(100., 100.), CGSize::new(1., 1.)),
            0.,
        )
        .unwrap();
        window.set_level(1).unwrap();
        window.order_above(None).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        window.order_out().unwrap();
    }
    std::thread::sleep(Duration::from_millis(500));
    unsafe {
        libc::kill(daemon.0.id() as i32, libc::SIGTERM);
    }
    assert!(daemon.0.wait().unwrap().success());
    let log = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(
        log.contains("event=1325 ") || log.contains("event=811 "),
        "no native lifecycle notification delivered: {log}"
    );
}

// Real Mission Control, real daemon, independently observed host-window state.
// Requires another application's ordinary document window focused at startup.
#[test]
#[ignore = "opens Mission Control; requires an unlocked, idle macOS 27 desktop"]
fn mission_control_hides_and_restores_persistent_overlay() {
    use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
    use objc2_core_graphics::{
        CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowNumber, kCGWindowOwnerPID,
    };
    use std::time::Instant;
    #[link(name = "SkyLight", kind = "framework")]
    unsafe extern "C" {
        fn SLSWindowIsOrderedIn(cid: i32, wid: u32, ordered: *mut u8) -> i32;
    }
    fn overlays(pid: u32) -> Vec<u32> {
        let list: CFRetained<CFArray<CFDictionary<CFString, CFType>>> = unsafe {
            CFRetained::cast_unchecked(
                CGWindowListCopyWindowInfo(CGWindowListOption::OptionAll, 0).unwrap(),
            )
        };
        let mut ids: Vec<_> = list
            .iter()
            .filter_map(|dict| unsafe {
                if dict
                    .get(kCGWindowOwnerPID)?
                    .downcast::<CFNumber>()
                    .ok()?
                    .as_i64()?
                    != pid as i64
                {
                    return None;
                }
                Some(
                    dict.get(kCGWindowNumber)?
                        .downcast::<CFNumber>()
                        .ok()?
                        .as_i64()? as u32,
                )
            })
            .collect();
        ids.sort_unstable();
        ids
    }
    fn ordered(id: u32) -> bool {
        let mut value = 0;
        assert_eq!(
            unsafe { SLSWindowIsOrderedIn(*cgs::compositor::G_CONNECTION, id, &mut value) },
            0
        );
        value != 0
    }
    fn wait_for(mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !check() {
            assert!(
                Instant::now() < deadline,
                "native visibility transition timed out"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn toggle() {
        assert!(
            Command::new("open")
                .args(["-a", "Mission Control"])
                .status()
                .unwrap()
                .success()
        );
    }
    struct Overview(bool);
    impl Drop for Overview {
        fn drop(&mut self) {
            if self.0 {
                toggle();
            }
        }
    }
    let path = std::env::temp_dir().join(format!(
        "riftborders-mission-test-{}.log",
        std::process::id()
    ));
    let daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_riftborders"))
            .args(["style=square", "ax_focus=off", "order=above"])
            .env("RIFTBORDERS_TRACE", "1")
            .stderr(File::create(&path).unwrap())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut ids = Vec::new();
    wait_for(|| {
        ids = overlays(daemon.0.id());
        ids.len() == 1 && ids.iter().copied().all(ordered)
    });
    for _ in 0..3 {
        toggle();
        let mut overview = Overview(true);
        wait_for(|| ids.iter().copied().all(|id| !ordered(id)));
        // Remain open long enough to catch an accidental focus-event re-show.
        std::thread::sleep(Duration::from_millis(700));
        assert!(
            ids.iter().copied().all(|id| !ordered(id)),
            "overlay reappeared during Mission Control"
        );
        toggle();
        overview.0 = false;
        wait_for(|| ids.iter().copied().all(ordered));
        assert_eq!(overlays(daemon.0.id()), ids, "overlay was recreated");
        std::thread::sleep(Duration::from_millis(300));
    }
    drop(daemon);
    let log = std::fs::read_to_string(&path).unwrap();
    assert_eq!(log.matches("mission_control=true").count(), 3, "{log}");
    assert_eq!(log.matches("mission_control=false").count(), 3, "{log}");
    std::fs::remove_file(path).unwrap();
}
