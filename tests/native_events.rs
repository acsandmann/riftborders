// These tests change desktop state. Run serially on an unlocked, idle desktop.
mod support;

use std::process::Command;
use std::time::Duration;

use objc2_core_foundation::*;
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowNumber, kCGWindowOwnerPID,
};
use support::{Daemon, command, wait_for};

#[test]
#[ignore = "requires an unlocked macOS desktop"]
fn daemon_rejects_a_second_instance() {
    let mut daemon = Daemon::start(&["ax_focus=off"]);
    let duplicate = command(&daemon.home).output().unwrap();
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("already running"));
    assert!(daemon.stop().unwrap().success());
}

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
            if dict.get(kCGWindowOwnerPID)?.downcast::<CFNumber>().ok()?.as_i64()? != pid as i64 {
                return None;
            }
            Some(dict.get(kCGWindowNumber)?.downcast::<CFNumber>().ok()?.as_i64()? as u32)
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

fn toggle_overview() -> std::io::Result<bool> {
    Ok(Command::new("open").args(["-a", "Mission Control"]).status()?.success())
}

struct Overview(bool);

impl Drop for Overview {
    fn drop(&mut self) {
        if self.0 {
            let _ = toggle_overview();
        }
    }
}

#[test]
#[ignore = "opens Mission Control; requires an unlocked, idle macOS 27 desktop and a focused document window"]
fn mission_control_hides_and_restores_persistent_overlay() {
    let daemon = Daemon::start(&["style=square", "ax_focus=off", "order=above"]);
    let mut ids = Vec::new();
    assert!(
        wait_for(Duration::from_secs(3), || {
            ids = overlays(daemon.child.id());
            ids.len() == 1 && ordered(ids[0])
        }),
        "expected one visible overlay for a focused document window"
    );
    let id = ids[0];
    for _ in 0..3 {
        assert!(toggle_overview().unwrap());
        let mut overview = Overview(true);
        assert!(
            wait_for(Duration::from_secs(3), || !ordered(id)),
            "overlay did not hide"
        );
        assert!(
            !wait_for(Duration::from_millis(700), || ordered(id)),
            "overlay reappeared while Mission Control was open"
        );
        assert!(toggle_overview().unwrap());
        overview.0 = false;
        assert!(
            wait_for(Duration::from_secs(3), || ordered(id)),
            "overlay did not restore"
        );
        assert_eq!(overlays(daemon.child.id()), ids, "overlay was recreated");
    }
}
