use std::cell::RefCell;

use objc2_core_foundation::CGRect;
use objc2_core_graphics::*;

#[derive(Clone, Copy)]
pub(super) struct Display {
    pub bounds: CGRect,
    pub scale: f64,
}

thread_local! { static DISPLAYS: RefCell<Vec<Display>> = const { RefCell::new(Vec::new()) }; }
pub fn invalidate_displays() { DISPLAYS.with_borrow_mut(Vec::clear); }
pub(super) fn with_displays<T>(read: impl FnOnce(&[Display]) -> T) -> T {
    DISPLAYS.with_borrow_mut(|displays| {
        if displays.is_empty() {
            let (mut ids, mut count) = ([0; 32], 0);
            if unsafe { CGGetActiveDisplayList(32, ids.as_mut_ptr(), &mut count) }
                == CGError::Success
            {
                for &id in &ids[..count as usize] {
                    let Some(mode) = CGDisplayCopyDisplayMode(id) else {
                        continue;
                    };
                    let width = CGDisplayMode::width(Some(&mode));
                    if width != 0 {
                        displays.push(Display {
                            bounds: CGDisplayBounds(id),
                            scale: CGDisplayMode::pixel_width(Some(&mode)) as f64 / width as f64,
                        });
                    }
                }
            }
        }
        read(displays)
    })
}

pub(super) fn display_for(frame: CGRect) -> Option<Display> {
    let end = frame.max();
    with_displays(|displays| {
        displays
            .iter()
            .filter_map(|display| {
                let bounds = display.bounds;
                let far = bounds.max();
                let width = end.x.min(far.x) - frame.origin.x.max(bounds.origin.x);
                let height = end.y.min(far.y) - frame.origin.y.max(bounds.origin.y);
                (width > 0. && height > 0.).then_some((width * height, display))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, display)| *display)
    })
}

pub(super) enum MarkerShape {
    SpacesBar,
    Backdrop,
}

pub(super) fn overview_display(bounds: CGRect, shape: MarkerShape) -> Option<CGRect> {
    with_displays(|displays| {
        displays.iter().map(|display| display.bounds).find(|r| {
            if matches!(shape, MarkerShape::Backdrop) {
                return *r == bounds;
            }
            bounds.origin == r.origin
                && bounds.size.width == r.size.width
                && bounds.size.height > 0.
                && bounds.size.height < r.size.height / 2.
        })
    })
}

pub fn work_areas() -> Vec<CGRect> {
    let mtm = objc2::MainThreadMarker::new().expect("work-area queries run on the main thread");
    let height = CGDisplayBounds(CGMainDisplayID()).size.height;
    objc2_app_kit::NSScreen::screens(mtm)
        .iter()
        .map(|screen| {
            let mut area = screen.visibleFrame();
            area.origin.y = height - area.origin.y - area.size.height;
            area
        })
        .collect()
}
pub fn maximized(frame: CGRect, areas: &[CGRect]) -> bool {
    areas.iter().any(|area| {
        (area.origin.x - frame.origin.x).abs() <= 1.
            && (area.origin.y - frame.origin.y).abs() <= 1.
            && (area.size.width - frame.size.width).abs() <= 1.
            && (area.size.height - frame.size.height).abs() <= 1.
    })
}
