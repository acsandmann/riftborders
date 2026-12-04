use objc2_core_foundation::CGRect;

use super::displays::{MarkerShape, display_for, overview_display};
use super::windows::{query_ids, visit_windows, window_bounds, window_level, window_ordered};
use super::{CREATED, Changes, DESTROYED, REMOVED, connection_pid, owner_of};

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
            .filter(|event| event.flags & CREATED != 0)
            .map(|event| event.id);
        let mut ids = snapshot.unwrap_or_default().iter().copied().chain(additions).peekable();
        let mut next = self.markers.clone();
        if let Some(snapshot) = snapshot {
            next.retain(|id| snapshot.contains(id) || created(*id));
        }
        let discovered = ids.peek().is_none()
            || query_ids(ids).is_some_and(|iter| {
                visit_windows(&iter, |window| {
                    let id = window.id;
                    let known = self.markers.contains(&id);
                    if !next.contains(&id)
                        && (known
                            || (created(id) || matches!(window.level(), 14 | 19))
                                && window_manager(id)?)
                    {
                        next.push(id);
                    }
                    Some(())
                })
                .is_some()
            });
        if discovered {
            self.markers = next;
        }
        let mut pending = !discovered;
        let mut covered = Vec::new();
        for &id in &self.markers {
            match marker_display(id) {
                Ok(Some(display)) if !covered.contains(&display) => covered.push(display),
                Ok(None) => pending |= created(id),
                Err(()) => pending = true,
                _ => {}
            }
        }
        // Preserve existing coverage through incomplete marker handoffs.
        if pending {
            for &display in &self.covered {
                if !covered.contains(&display) {
                    covered.push(display);
                }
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

fn marker_display(id: u32) -> Result<Option<CGRect>, ()> {
    let shape = match (window_level(id)?, window_ordered(id)?) {
        (14, true) => MarkerShape::SpacesBar,
        (19, true) => MarkerShape::Backdrop,
        _ => return Ok(None),
    };
    Ok(overview_display(window_bounds(id).ok_or(())?, shape))
}

fn window_manager(id: u32) -> Option<bool> {
    let pid = connection_pid(owner_of(id)?)?;
    Some(super::process_name(pid, &mut [0; 64])? == b"WindowManager")
}
