use std::cell::RefCell;

use objc2_core_foundation::CGRect;
use objc2_core_graphics::*;

use super::events::{CREATED, Changes, DESTROYED, REMOVED};
use super::windows::{query_ids, visit_windows, window_bounds, window_level, window_ordered};
use super::{connection_pid, owner_of};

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
            if unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) }
                == CGError::Success
            {
                displays.extend(ids[..count as usize].iter().filter_map(|&id| {
                    let mode = CGDisplayCopyDisplayMode(id)?;
                    let width = CGDisplayMode::width(Some(&mode));
                    (width != 0).then(|| Display {
                        bounds: CGDisplayBounds(id),
                        scale: CGDisplayMode::pixel_width(Some(&mode)) as f64 / width as f64,
                    })
                }));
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

#[derive(Default)]
pub struct MissionControl {
    markers: Vec<u32>,
    covered: Vec<CGRect>,
}

impl MissionControl {
    pub fn update(&mut self, snapshot: Option<&[u32]>, changes: &Changes) -> (bool, bool) {
        let created = |id| changes.window_flags(id) & CREATED != 0;
        self.markers.retain(|&id| changes.window_flags(id) & (DESTROYED | REMOVED) == 0);
        let additions = changes
            .windows
            .iter()
            .filter_map(|event| (event.flags & CREATED != 0).then_some(event.id));
        let mut ids = snapshot.unwrap_or_default().iter().copied().chain(additions).peekable();
        let has_ids = ids.peek().is_some();
        let mut pending = false;
        if snapshot.is_some() || has_ids {
            let mut next = self.markers.clone();
            next.retain(|id| snapshot.is_none_or(|ids| ids.contains(id) || created(*id)));
            pending = has_ids
                && query_ids(ids)
                    .and_then(|iter| {
                        visit_windows(&iter, |window| {
                            let id = window.id;
                            if !next.contains(&id)
                                && (self.markers.contains(&id)
                                    || (created(id) || matches!(window.level(), 14 | 19))
                                        && window_manager(id)?)
                            {
                                next.push(id);
                            }
                            Some(())
                        })
                    })
                    .is_none();
            if !pending {
                self.markers = next;
            }
        }
        let mut covered = Vec::new();
        for &id in &self.markers {
            match marker_display(id) {
                Ok(Some(display)) => push_display(&mut covered, display),
                Ok(None) => pending |= created(id),
                Err(()) => pending = true,
            }
        }
        // Preserve existing coverage through incomplete marker handoffs.
        if pending {
            for &display in &self.covered {
                push_display(&mut covered, display);
            }
        }
        let changed = covered.len() != self.covered.len()
            || covered.iter().any(|display| !self.covered.contains(display));
        if changed {
            self.covered = covered;
        }
        (changed, pending)
    }

    pub fn covers(&self, frame: CGRect) -> bool {
        !self.covered.is_empty()
            && display_for(frame).is_some_and(|display| self.covered.contains(&display.bounds))
    }
}

fn push_display(covered: &mut Vec<CGRect>, display: CGRect) {
    if !covered.contains(&display) {
        covered.push(display);
    }
}

fn marker_display(id: u32) -> Result<Option<CGRect>, ()> {
    let level = window_level(id)?;
    if !window_ordered(id)? || !matches!(level, 14 | 19) {
        return Ok(None);
    }
    let bounds = window_bounds(id).ok_or(())?;
    Ok(with_displays(|displays| {
        displays.iter().map(|display| display.bounds).find(|r| match level {
            19 => *r == bounds,
            _ => {
                bounds.origin == r.origin
                    && bounds.size.width == r.size.width
                    && bounds.size.height > 0.
                    && bounds.size.height < r.size.height / 2.
            }
        })
    }))
}

fn window_manager(id: u32) -> Option<bool> {
    let pid = connection_pid(owner_of(id)?)?;
    Some(super::process_name(pid, &mut [0; 64])? == b"WindowManager")
}
