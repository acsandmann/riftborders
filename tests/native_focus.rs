// A real AppKit main loop is required here; the daemon remains AppKit-free.
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::*;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.0.id() as i32, libc::SIGTERM);
        }
        let _ = self.0.wait();
    }
}
struct Fixture {
    app: Retained<NSApplication>,
    windows: Vec<Retained<NSWindow>>,
    path: PathBuf,
    phase: usize,
    prepared: bool,
    offset: usize,
    deadline: Instant,
    waiting: bool,
    error: Option<String>,
}
impl Fixture {
    fn stop(&self) {
        self.app.stop(None);
        // Wake NSApplication's event wait so stop() can finish.
        if let Some(event)=NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,NSPoint::ZERO,NSEventModifierFlags::empty(),0.,0,None,0,0,0) {
            self.app.postEvent_atStart(&event,true);
        }
    }

    fn tick(&mut self) {
        if Instant::now() < self.deadline && !self.waiting {
            return;
        }
        if !self.prepared {
            #[allow(deprecated)]
            self.app.activateIgnoringOtherApps(true);
            self.prepared = true;
            self.deadline = Instant::now() + Duration::from_millis(100);
            return;
        }
        if self.phase == 4 {
            self.stop();
            return;
        }
        if !self.waiting {
            self.offset = std::fs::metadata(&self.path).map_or(0, |m| m.len() as usize);
            self.windows[self.phase % 2].makeKeyAndOrderFront(None);
            self.waiting = true;
            self.deadline = Instant::now() + Duration::from_millis(700);
            return;
        }
        let id = self.windows[self.phase % 2].windowNumber();
        let log = std::fs::read_to_string(&self.path).unwrap_or_default();
        if log
            .get(self.offset..)
            .unwrap_or_default()
            .contains(&format!("target=Some(Target {{ id: {id},"))
        {
            self.phase += 1;
            self.waiting = false;
            self.deadline = Instant::now();
        } else if Instant::now() > self.deadline {
            self.error = Some(format!(
                "switch {} to {id} missing; AppKit key={:?}; log:\n{log}",
                self.phase,
                self.app.keyWindow().map(|w| w.windowNumber())
            ));
            self.stop();
        }
    }
}
unsafe extern "C-unwind" fn tick(_: *mut CFRunLoopTimer, info: *mut std::ffi::c_void) {
    unsafe { &mut *info.cast::<Fixture>() }.tick();
}
fn main() {
    if !std::env::args().any(|a| a == "--run") {
        println!(
            "Skipped; use cargo test --test native_focus -- --run on an unlocked, idle desktop."
        );
        return;
    }
    objc2::rc::autoreleasepool(|_| {
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let path =
            std::env::temp_dir().join(format!("riftborders-focus-test-{}.log", std::process::id()));
        let daemon = Daemon(
            Command::new(env!("CARGO_BIN_EXE_riftborders"))
                .env("RIFTBORDERS_TRACE", "1")
                .stderr(std::fs::File::create(&path).unwrap())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let windows = (0..2)
            .map(|i| {
                let w = unsafe {
                    NSWindow::initWithContentRect_styleMask_backing_defer(
                        NSWindow::alloc(mtm),
                        NSRect::new(
                            NSPoint::new(150. + i as f64 * 80., 150.),
                            NSSize::new(360., 240.),
                        ),
                        NSWindowStyleMask::Titled,
                        NSBackingStoreType::Buffered,
                        false,
                    )
                };
                w.setTitle(&NSString::from_str(&format!("RiftBorders focus test {i}")));
                w.orderFront(None);
                w
            })
            .collect();
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        let mut fixture = Box::new(Fixture {
            app: app.clone(),
            windows,
            path: path.clone(),
            phase: 0,
            prepared: false,
            offset: 0,
            deadline: Instant::now() + Duration::from_secs(1),
            waiting: false,
            error: None,
        });
        let mut context = CFRunLoopTimerContext {
            version: 0,
            info: (&mut *fixture as *mut Fixture).cast(),
            retain: None,
            release: None,
            copyDescription: None,
        };
        let timer = unsafe {
            CFRunLoopTimer::new(
                None,
                CFAbsoluteTimeGetCurrent() + 0.05,
                0.02,
                0,
                0,
                Some(tick),
                &mut context,
            )
        }
        .unwrap();
        let rl = CFRunLoop::current().unwrap();
        unsafe {
            rl.add_timer(Some(&timer), kCFRunLoopCommonModes);
        }
        app.run();
        timer.invalidate();
        for w in &fixture.windows {
            w.orderOut(None);
        }
        drop(daemon);
        assert!(
            fixture.error.is_none(),
            "{}",
            fixture.error.as_deref().unwrap_or("")
        );
        std::fs::remove_file(path).unwrap();
        println!("PASS: two complete A/B key-window focus cycles in one application");
    });
}
