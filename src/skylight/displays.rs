use std::cell::RefCell;

use objc2_core_foundation::CGRect;
use objc2_core_graphics::*;

thread_local! {
    static DISPLAYS: RefCell<Vec<(CGRect, f64)>> = const { RefCell::new(Vec::new()) };
}
pub fn invalidate_displays() { DISPLAYS.with_borrow_mut(Vec::clear); }
pub(super) fn with_displays<T>(read: impl FnOnce(&[(CGRect, f64)]) -> T) -> T {
    DISPLAYS.with_borrow_mut(|displays| {
        if displays.is_empty() {
            let (mut ids, mut count) = ([0; 32], 0);
            if unsafe { CGGetActiveDisplayList(32, ids.as_mut_ptr(), &mut count) }
                == CGError::Success
            {
                for &id in &ids[..count as usize] {
                    let Some(mode) = (unsafe { CGDisplayCopyDisplayMode(id) }) else {
                        continue;
                    };
                    let width = CGDisplayMode::width(Some(&mode));
                    if width != 0 {
                        displays.push((
                            CGDisplayBounds(id),
                            CGDisplayMode::pixel_width(Some(&mode)) as f64 / width as f64,
                        ));
                    }
                }
            }
        }
        read(displays)
    })
}

pub(super) fn display_scale(frame: CGRect) -> Option<f64> {
    display_for(frame).map(|(_, scale)| scale)
}
pub(super) fn display_for(frame: CGRect) -> Option<(CGRect, f64)> {
    fn overlap(a: f64, aw: f64, b: f64, bw: f64) -> f64 {
        ((a + aw).min(b + bw) - a.max(b)).max(0.)
    }
    with_displays(|displays| {
        displays
            .iter()
            .copied()
            .filter_map(|(r, scale)| {
                let area = overlap(r.origin.x, r.size.width, frame.origin.x, frame.size.width)
                    * overlap(r.origin.y, r.size.height, frame.origin.y, frame.size.height);
                (area > 0.).then_some((area, (r, scale)))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, display)| display)
    })
}

pub(super) fn overview_display(bounds: CGRect, spaces_bar: bool) -> Option<CGRect> {
    with_displays(|displays| {
        displays.iter().map(|&(r, _)| r).find(|r| {
            if !spaces_bar {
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
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return Vec::new();
    };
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
