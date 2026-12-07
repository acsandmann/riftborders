use std::cell::RefCell;

use objc2_core_foundation::{CFRetained, CFString, CGRect};
use objc2_core_graphics::*;

use super::events::{CREATED, Changes, DESTROYED, REMOVED};
use super::windows::{window_bounds, window_level, window_ordered};
use super::{
    CGSCopyBestManagedDisplayForRect, G_CONNECTION, cached_is_wm, connection_pid, owner_of,
};

#[derive(Clone, Copy)]
pub(super) struct DisplayMetrics {
    pub bounds: CGRect,
    pub scale: f64,
}

pub(super) struct Display {
    pub bounds: CGRect,
    pub scale: f64,
    pub managed_id: Option<CFRetained<CFString>>,
}

thread_local! {
    static DISPLAYS: RefCell<Vec<Display>> = const { RefCell::new(Vec::new()) };
    static WORK_AREAS: RefCell<Option<Vec<CGRect>>> = const { RefCell::new(None) };
}

pub fn invalidate_displays() {
    DISPLAYS.with_borrow_mut(Vec::clear);
    WORK_AREAS.with_borrow_mut(|areas| *areas = None);
}

pub fn invalidate_work_areas() { WORK_AREAS.with_borrow_mut(|areas| *areas = None); }

pub(super) fn with_displays<T>(read: impl FnOnce(&[Display]) -> T) -> T {
    DISPLAYS.with_borrow_mut(|displays| {
        if displays.is_empty() {
            let cid = *G_CONNECTION;
            let (mut ids, mut count) = ([0; 32], 0);
            if unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) }
                == CGError::Success
            {
                displays.extend(ids[..count as usize].iter().filter_map(|&id| {
                    let mode = CGDisplayCopyDisplayMode(id)?;
                    let width = CGDisplayMode::width(Some(&mode));
                    (width != 0).then(|| {
                        let bounds = CGDisplayBounds(id);
                        Display {
                            bounds,
                            scale: CGDisplayMode::pixel_width(Some(&mode)) as f64 / width as f64,
                            managed_id: unsafe { CGSCopyBestManagedDisplayForRect(cid, bounds) },
                        }
                    })
                }));
            }
        }
        read(displays)
    })
}

pub(super) fn display_for(frame: CGRect) -> Option<DisplayMetrics> {
    let end = frame.max();
    with_displays(|displays| {
        displays
            .iter()
            .filter_map(|display| {
                let bounds = display.bounds;
                let far = bounds.max();
                let width = end.x.min(far.x) - frame.origin.x.max(bounds.origin.x);
                let height = end.y.min(far.y) - frame.origin.y.max(bounds.origin.y);
                (width > 0. && height > 0.)
                    .then_some((width * height, DisplayMetrics { bounds, scale: display.scale }))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, display)| display)
    })
}

pub fn work_areas() -> Vec<CGRect> {
    WORK_AREAS.with_borrow_mut(|cached| {
        if let Some(areas) = cached {
            return areas.clone();
        }
        let mtm = objc2::MainThreadMarker::new().expect("work-area queries run on the main thread");
        let height = CGDisplayBounds(CGMainDisplayID()).size.height;
        let areas: Vec<CGRect> = objc2_app_kit::NSScreen::screens(mtm)
            .iter()
            .map(|screen| {
                let mut area = screen.visibleFrame();
                area.origin.y = height - area.origin.y - area.size.height;
                area
            })
            .collect();
        *cached = Some(areas.clone());
        areas
    })
}

pub fn maximized(frame: CGRect, areas: &[CGRect]) -> bool {
    areas.iter().any(|area| {
        (area.origin.x - frame.origin.x).abs() <= 1.
            && (area.origin.y - frame.origin.y).abs() <= 1.
            && (area.size.width - frame.size.width).abs() <= 1.
            && (area.size.height - frame.size.height).abs() <= 1.
    })
}

#[derive(Clone, Copy)]
pub struct MarkerCandidate {
    pub id: u32,
    pub level: i32,
    pub ordered: bool,
    pub bounds: CGRect,
}

#[derive(Default)]
pub struct MissionControl {
    markers: Vec<u32>,
    covered: Vec<CGRect>,
}

impl MissionControl {
    pub fn tracks(&self, id: u32) -> bool { self.markers.contains(&id) }

    pub fn update(
        &mut self,
        snapshot: Option<&[MarkerCandidate]>,
        changes: &Changes,
    ) -> (bool, bool) {
        let created = |id| changes.window_flags(id) & CREATED != 0;
        self.markers.retain(|&id| changes.window_flags(id) & (DESTROYED | REMOVED) == 0);
        let mut pending = false;

        if let Some(candidates) = snapshot {
            let mut next = Vec::with_capacity(candidates.len());
            for candidate in candidates {
                if !next.contains(&candidate.id) {
                    next.push(candidate.id);
                }
            }
            for &id in &self.markers {
                if created(id) && !next.contains(&id) {
                    next.push(id);
                }
            }
            for event in &changes.windows {
                if event.flags & CREATED != 0
                    && !next.contains(&event.id)
                    && is_window_manager_id(event.id)
                {
                    next.push(event.id);
                }
            }
            self.markers = next;
        } else {
            for event in &changes.windows {
                if event.flags & CREATED != 0
                    && !self.markers.contains(&event.id)
                    && is_window_manager_id(event.id)
                {
                    self.markers.push(event.id);
                }
            }
        }

        let mut covered = Vec::new();
        for &id in &self.markers {
            let result = if let Some(cand) = snapshot.and_then(|s| s.iter().find(|c| c.id == id)) {
                Ok(marker_display_from(cand.level, cand.ordered, cand.bounds))
            } else {
                marker_display(id)
            };
            match result {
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

fn marker_display_from(level: i32, ordered: bool, bounds: CGRect) -> Option<CGRect> {
    if !ordered || !matches!(level, 14 | 19) {
        return None;
    }
    with_displays(|displays| {
        displays.iter().map(|display| display.bounds).find(|r| match level {
            19 => *r == bounds,
            _ => {
                bounds.origin == r.origin
                    && bounds.size.width == r.size.width
                    && bounds.size.height > 0.
                    && bounds.size.height < r.size.height / 2.
            }
        })
    })
}

fn marker_display(id: u32) -> Result<Option<CGRect>, ()> {
    let level = window_level(id)?;
    if !window_ordered(id)? || !matches!(level, 14 | 19) {
        return Ok(None);
    }
    let bounds = window_bounds(id).ok_or(())?;
    Ok(marker_display_from(level, true, bounds))
}

fn is_window_manager_id(id: u32) -> bool {
    let Some(owner) = owner_of(id) else {
        return false;
    };
    let Some(pid) = connection_pid(owner) else {
        return false;
    };
    cached_is_wm(owner, pid) == Some(true)
}
