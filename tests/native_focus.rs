// AppKit runs on the main thread while a worker observes the daemon's status.
mod support;

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_core_foundation::*;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use support::{Daemon, command, wait_for};

struct Fixture {
    app: Retained<NSApplication>,
    windows: [Retained<NSWindow>; 2],
    requests: Sender<isize>,
    results: Receiver<Option<String>>,
    switches: usize,
    failure: Option<String>,
}

impl Fixture {
    fn stop(&self) {
        self.app.stop(None);
        // Wake NSApplication's event wait so stop() can finish.
        if let Some(event) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined, NSPoint::ZERO, NSEventModifierFlags::empty(), 0., 0, None, 0, 0, 0
        ) {
            self.app.postEvent_atStart(&event, true);
        }
    }

    fn tick(&mut self) {
        if self.switches == 0 {
            #[allow(deprecated)]
            self.app.activateIgnoringOtherApps(true);
        } else {
            match self.results.try_recv() {
                Ok(None) if self.switches == 4 => return self.stop(),
                Ok(None) => {}
                Ok(Some(error)) => {
                    self.failure = Some(error);
                    return self.stop();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.failure = Some("daemon status worker stopped".into());
                    return self.stop();
                }
            }
        }

        let window = &self.windows[self.switches % 2];
        window.makeKeyAndOrderFront(None);
        self.switches += 1;
        if self.requests.send(window.windowNumber()).is_err() {
            self.failure = Some("daemon status worker stopped".into());
            self.stop();
        }
    }
}

unsafe extern "C-unwind" fn tick(_: *mut CFRunLoopTimer, info: *mut std::ffi::c_void) {
    unsafe { &mut *info.cast::<Fixture>() }.tick();
}

fn main() {
    if !std::env::args().any(|arg| arg == "--run") {
        println!(
            "Skipped; use cargo test --test native_focus -- --run on an unlocked, idle desktop."
        );
        return;
    }
    objc2::rc::autoreleasepool(|_| {
        let daemon = Daemon::start(&["ax_focus=off", "inactive_color=0x00000000"]);
        let (requests, expected) = channel();
        let (observed, results) = channel();
        let home = daemon.home.clone();
        let worker = std::thread::spawn(move || {
            for id in expected {
                let mut status = String::new();
                let matches = wait_for(Duration::from_secs(3), || {
                    let output = command(&home).arg("status").output().unwrap();
                    status = String::from_utf8_lossy(&output.stdout).into_owned();
                    output.status.success() && status.contains(&format!("focused WID {id},"))
                });
                if observed
                    .send((!matches).then(|| format!("expected focused WID {id}, got {status:?}")))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let windows = std::array::from_fn(|index| {
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(mtm),
                    NSRect::new(
                        NSPoint::new(150. + index as f64 * 80., 150.),
                        NSSize::new(360., 240.),
                    ),
                    NSWindowStyleMask::Titled,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            window.orderFront(None);
            window
        });
        let mut fixture = Fixture {
            app: app.clone(),
            windows,
            requests,
            results,
            switches: 0,
            failure: None,
        };
        let mut context = CFRunLoopTimerContext {
            version: 0,
            info: std::ptr::from_mut(&mut fixture).cast(),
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
        unsafe {
            CFRunLoop::current().unwrap().add_timer(Some(&timer), kCFRunLoopCommonModes);
        }
        app.run();
        timer.invalidate();
        let failure = fixture.failure.take();
        drop(fixture);
        worker.join().unwrap();
        assert!(failure.is_none(), "{}", failure.unwrap_or_default());
    });
}
