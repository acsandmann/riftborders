use super::displays::{display_for, overview_display};
use super::ffi::*;
use super::windows::window_bounds;
use super::{connection_pid, owner_of};

// Track only WindowManager's Spaces bar/backdrop; keep their last good state
// until a successful observation or removal notification supersedes it.
#[derive(Default)]
pub struct MissionControl(Vec<(u32, Option<CGRect>)>);
impl MissionControl {
    pub fn update(&mut self, snapshot: Option<&[u32]>, events: &[(u32, u32)]) -> (bool, bool) {
        use super::windows::query_ids;
        use super::{CREATED, DESTROYED, REMOVED};
        let before: Vec<_> = self.0.iter().filter_map(|(_, rect)| *rect).collect();
        self.0.retain(|(id, _)| {
            !events.iter().any(|&(wid, flags)| {
                wid == *id && flags & (DESTROYED | REMOVED) != 0 && flags & CREATED == 0
            })
        });
        let created = |id| events.iter().any(|&(wid, flags)| wid == id && flags & CREATED != 0);
        let ids =
            snapshot.unwrap_or_default().iter().copied().chain(
                events.iter().filter_map(|&(id, flags)| (flags & CREATED != 0).then_some(id)),
            );
        if ids.clone().next().is_some() {
            if let Some(iter) = query_ids(ids) {
                if let Some(snapshot) = snapshot {
                    self.0.retain(|(id, _)| snapshot.contains(id) || created(*id));
                }
                unsafe {
                    while SLSWindowIteratorAdvance(&*iter) {
                        let id = SLSWindowIteratorGetWindowID(&*iter);
                        if !self.0.iter().any(|(wid, _)| *wid == id)
                            && (created(id) || matches!(SLSWindowIteratorGetLevel(&*iter), 14 | 19))
                            && window_manager(id)
                        {
                            self.0.push((id, None));
                        }
                    }
                }
            }
        } else if snapshot.is_some() {
            self.0.clear();
        }
        let mut pending = false;
        for (id, previous) in &mut self.0 {
            match marker(*id) {
                Some(rect) => {
                    *previous = rect;
                    pending |= rect.is_none() && created(*id);
                }
                None => pending = true,
            }
        }
        (self.0.iter().filter_map(|(_, rect)| *rect).ne(before), pending)
    }

    pub fn covers(&self, frame: CGRect) -> bool {
        !self.0.is_empty()
            && display_for(frame)
                .is_some_and(|(display, _)| self.0.iter().any(|(_, rect)| *rect == Some(display)))
    }
}
fn marker(id: u32) -> Option<Option<CGRect>> {
    unsafe {
        let cid = *G_CONNECTION;
        let (mut level, mut ordered) = (0, 0);
        if SLSGetWindowLevel(cid, id, &mut level) != 0
            || SLSWindowIsOrderedIn(cid, id, &mut ordered) != 0
        {
            return None;
        }
        if !matches!(level, 14 | 19) || ordered == 0 {
            return Some(None);
        }
        Some(overview_display(window_bounds(id)?, level == 14))
    }
}
fn window_manager(id: u32) -> bool {
    let Some(pid) = owner_of(id).and_then(connection_pid) else {
        return false;
    };
    let mut name = [0u8; 64];
    super::process_name(pid, &mut name) == Some(b"WindowManager".as_slice())
}
