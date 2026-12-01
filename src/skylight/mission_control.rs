use super::{
    displays::{display_for, overview_display},
    ffi::*,
};

// WindowManager marks the affected display with a Spaces bar or backdrop.
// See the native observations in JankyBorders PR #210.
#[derive(Default)]
pub struct MissionControl {
    markers: Vec<u32>,
    displays: Vec<CGRect>,
}
impl MissionControl {
    pub fn update(&mut self, snapshot: Option<&[u32]>, events: &[(u32, u32)]) -> (bool, bool) {
        use super::{CREATED, DESTROYED, MEMBERSHIP, ORDER, REMOVED, windows::query_ids};
        self.markers.retain(|id| {
            !events.iter().any(|&(wid, flags)| {
                wid == *id && flags & (DESTROYED | REMOVED) != 0 && flags & CREATED == 0
            })
        });
        let ids = snapshot.unwrap_or(&[]);
        let candidates = ids
            .iter()
            .copied()
            .chain(events.iter().filter_map(|&(id, flags)| {
                (id != 0
                    && (flags & CREATED != 0
                        || flags & (MEMBERSHIP | ORDER) != 0 && self.markers.contains(&id)))
                .then_some(id)
            }));
        let mut fresh = Vec::new();
        let mut candidates = candidates.peekable();
        if candidates.peek().is_some()
            && let Some(iter) = query_ids(candidates)
        {
            unsafe {
                while SLSWindowIteratorAdvance(&*iter) {
                    let id = SLSWindowIteratorGetWindowID(&*iter);
                    let level = SLSWindowIteratorGetLevel(&*iter);
                    let new = events
                        .iter()
                        .any(|&(wid, flags)| wid == id && flags & CREATED != 0);
                    if (matches!(level, 14 | 19) || new)
                        && window_manager(id)
                        && !fresh.contains(&id)
                    {
                        fresh.push(id);
                    }
                }
            }
            if snapshot.is_some() {
                self.markers = fresh;
            } else {
                for id in fresh {
                    if !self.markers.contains(&id) {
                        self.markers.push(id);
                    }
                }
            }
        }
        let mut displays = Vec::new();
        let mut pending = false;
        for &id in &self.markers {
            if let Some(display) = marker_display(id) {
                if !displays.contains(&display) {
                    displays.push(display);
                }
            } else if events
                .iter()
                .any(|&(wid, flags)| wid == id && flags & CREATED != 0)
            {
                pending = true;
            }
        }
        let changed = displays.len() != self.displays.len()
            || displays
                .iter()
                .any(|display| !self.displays.contains(display));
        self.displays = displays;
        (changed, pending)
    }

    pub fn active(&self) -> bool {
        !self.displays.is_empty()
    }

    pub fn covers(&self, target: CGRect) -> bool {
        self.active()
            && display_for(target).is_some_and(|(display, _)| self.displays.contains(&display))
    }
}
fn marker_display(id: u32) -> Option<CGRect> {
    unsafe {
        let cid = *G_CONNECTION;
        let mut level = 0;
        if SLSGetWindowLevel(cid, id, &mut level) != 0 || !matches!(level, 14 | 19) {
            return None;
        }
        let mut ordered = 0;
        let mut bounds = CGRect::ZERO;
        if SLSWindowIsOrderedIn(cid, id, &mut ordered) != 0
            || ordered == 0
            || SLSGetWindowBounds(cid, id, &mut bounds) != 0
        {
            return None;
        }
        overview_display(bounds, level == 14)
    }
}
fn window_manager(id: u32) -> bool {
    unsafe {
        let cid = *G_CONNECTION;
        let mut owner = 0;
        let mut pid = 0;
        let mut name = [0u8; 64];
        SLSGetWindowOwner(cid, id, &mut owner) == 0
            && SLSConnectionGetPID(owner, &mut pid) == 0
            && libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) == 13
            && &name[..13] == b"WindowManager"
    }
}
