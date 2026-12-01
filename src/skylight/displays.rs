use objc2_core_foundation::CGRect;
use objc2_core_graphics::*;

thread_local! {
    static DISPLAYS:std::cell::RefCell<Vec<(CGRect,f64)>>=const {std::cell::RefCell::new(Vec::new())};
}
pub fn invalidate_displays() {
    DISPLAYS.with(|d| d.borrow_mut().clear());
}
pub(super) fn with_displays<T>(read: impl FnOnce(&[(CGRect, f64)]) -> T) -> T {
    DISPLAYS.with(|cache| {
        let mut displays = cache.borrow_mut();
        if displays.is_empty() {
            unsafe {
                let mut ids = [0; 32];
                let mut count = 0;
                if CGGetActiveDisplayList(32, ids.as_mut_ptr(), &mut count) == CGError::Success {
                    for &id in &ids[..count as usize] {
                        if let Some(mode) = CGDisplayCopyDisplayMode(id) {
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
            }
        }
        read(&displays)
    })
}

pub(super) fn display_scale(frame: CGRect) -> Option<f64> {
    display_for(frame).map(|(_, scale)| scale)
}

pub(super) fn display_for(frame: CGRect) -> Option<(CGRect, f64)> {
    with_displays(|displays| {
        displays
            .iter()
            .copied()
            .map(|(bounds, scale)| {
                let width = (bounds.origin.x + bounds.size.width)
                    .min(frame.origin.x + frame.size.width)
                    - bounds.origin.x.max(frame.origin.x);
                let height = (bounds.origin.y + bounds.size.height)
                    .min(frame.origin.y + frame.size.height)
                    - bounds.origin.y.max(frame.origin.y);
                let area = width.max(0.) * height.max(0.);
                (area, (bounds, scale))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .and_then(|(area, display)| (area > 0.).then_some(display))
    })
}

pub(super) fn overview_display(bounds: CGRect, spaces_bar: bool) -> Option<CGRect> {
    with_displays(|displays| {
        displays
            .iter()
            .map(|&(display, _)| display)
            .find(|display| {
                if spaces_bar {
                    bounds.origin == display.origin
                        && bounds.size.width == display.size.width
                        && (0. ..display.size.height / 2.).contains(&bounds.size.height)
                        && bounds.size.height > 0.
                } else {
                    bounds == *display
                }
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
