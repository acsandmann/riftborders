use std::cell::RefCell;

use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CGRect};
use objc2_core_graphics::*;

use super::events::{CREATED, Changes, DESTROYED, REMOVED};
use super::{
    CGSCopyBestManagedDisplayForRect, Dictionary, G_CONNECTION, OVERVIEW, RESCAN, cached_is_wm,
    connection_pid, owner_of, process_name,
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

#[derive(Default)]
pub struct MissionControl {
    markers: Vec<u32>,
    covered: Vec<CGRect>,
}

impl MissionControl {
    pub fn tracks(&self, id: u32) -> bool { self.markers.contains(&id) }

    pub fn update(&mut self, changes: &Changes) -> (bool, bool) {
        let opening = changes.windows.iter().any(|event| {
            event.flags & CREATED != 0 && is_window_manager_id(event.id) != Some(false)
        });
        let removed = changes
            .windows
            .iter()
            .any(|event| event.flags & (DESTROYED | REMOVED) != 0 && self.tracks(event.id));
        if !opening && !removed && !changes.any(OVERVIEW | RESCAN) {
            return (false, false);
        }

        // A space notification can precede ordering, and other displays' markers
        // may already be on screen without a corresponding creation event.
        let Some(info) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0)
        else {
            return (false, true);
        };
        // CGWindowListCopyWindowInfo returns an array of window dictionaries.
        let info = unsafe { CFRetained::cast_unchecked::<CFArray<Dictionary>>(info) };
        let markers = info.iter().filter_map(|window| marker(&window));
        let retry_open = opening || (changes.any(OVERVIEW) && !changes.any(RESCAN) && !removed);
        self.apply(markers, changes, retry_open)
    }

    fn apply(
        &mut self,
        markers: impl Iterator<Item = (u32, i32, CGRect)>,
        changes: &Changes,
        retry_open: bool,
    ) -> (bool, bool) {
        self.markers.clear();
        let mut covered = Vec::new();
        for (id, level, bounds) in markers {
            // A removal may arrive before the on-screen list catches up.
            let flags = changes.window_flags(id);
            if flags & (REMOVED | DESTROYED) != 0 && flags & CREATED == 0 {
                continue;
            }
            if let Some(display) = marker_display_from(level, bounds) {
                self.markers.push(id);
                if !covered.contains(&display) {
                    covered.push(display);
                }
            }
        }
        // Use the daemon's bounded retries while the displays settle independently.
        let pending = (retry_open || (changes.any(RESCAN) && !covered.is_empty()))
            && with_displays(|displays| covered.len() < displays.len());
        let changed = covered.len() != self.covered.len()
            || covered.iter().any(|display| !self.covered.contains(display));
        self.covered = covered;
        (changed, pending)
    }

    pub fn covers(&self, frame: CGRect) -> bool {
        !self.covered.is_empty()
            && display_for(frame).is_some_and(|display| self.covered.contains(&display.bounds))
    }
}

fn marker(window: &Dictionary) -> Option<(u32, i32, CGRect)> {
    let number = |key| window.get(key)?.downcast::<CFNumber>().ok()?.as_i64();
    let level = i32::try_from(number(unsafe { kCGWindowLayer })?).ok()?;
    if !matches!(level, 14 | 19) {
        return None;
    }
    let pid = i32::try_from(number(unsafe { kCGWindowOwnerPID })?).ok()?;
    if process_name(pid, &mut [0; 64])? != b"WindowManager" {
        return None;
    }
    let id = u32::try_from(number(unsafe { kCGWindowNumber })?).ok()?;
    let dict = window.get(unsafe { kCGWindowBounds })?.downcast::<CFDictionary>().ok()?;
    let mut bounds = CGRect::ZERO;
    unsafe { CGRectMakeWithDictionaryRepresentation(Some(&dict), &mut bounds) }
        .then_some((id, level, bounds))
}

fn marker_display_from(level: i32, bounds: CGRect) -> Option<CGRect> {
    with_displays(|displays| {
        displays.iter().map(|display| display.bounds).find(|r| match level {
            19 => *r == bounds,
            14 => {
                bounds.origin == r.origin
                    && bounds.size.width == r.size.width
                    && bounds.size.height > 0.
                    && bounds.size.height < r.size.height / 2.
            }
            _ => false,
        })
    })
}

fn is_window_manager_id(id: u32) -> Option<bool> {
    let owner = owner_of(id)?;
    cached_is_wm(owner, connection_pid(owner)?)
}
