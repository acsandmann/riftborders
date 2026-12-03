use objc2_core_graphics::*;

use super::displays::{display_for, with_displays};
use super::ffi::*;
use super::focus::app_allowed;
use super::{Target, is_own};

fn window_array(id: u32) -> CFRetained<CFArray<CFNumber>> {
    CFArray::from_retained_objects(&[CFNumber::new_i32(id as i32)])
}

fn memberships(windows: &CFArray<CFNumber>) -> Option<CFRetained<CFArray<CFNumber>>> {
    unsafe { SLSCopySpacesForWindows(*G_CONNECTION, 7, windows) }
}

pub fn move_to_space(id: u32, space: u64) -> crate::Result<()> {
    let windows = window_array(id);
    unsafe { SLSMoveWindowsToManagedSpace(*G_CONNECTION, &*windows, space) };
    if memberships(&windows)
        .is_some_and(|spaces| spaces.iter().any(|n| n.as_i64() == Some(space as i64)))
    {
        Ok(())
    } else {
        Err("overlay did not reach target Space".into())
    }
}

#[derive(Debug, Default)]
pub struct Spaces {
    pub ids: Vec<u64>,
    pub visible: Vec<u64>,
    displays: Vec<(CGRect, u64)>,
}
impl Spaces {
    fn record(&mut self, id: u64) -> bool {
        if !self.visible.contains(&id) {
            self.visible.push(id);
        }
        let desktop = unsafe { SLSSpaceGetType(*G_CONNECTION, id) } == 0;
        if desktop && !self.ids.contains(&id) {
            self.ids.push(id);
        }
        desktop
    }

    fn for_display(&self, display: CGRect) -> Option<u64> {
        self.displays.iter().find(|(bounds, _)| *bounds == display).map(|(_, id)| *id)
    }
}

pub fn visible_spaces() -> Option<Spaces> {
    let cid = *G_CONNECTION;
    let mut result = Spaces::default();
    let Some(displays) = (unsafe { SLSCopyManagedDisplaySpaces(cid) }) else {
        if with_displays(|displays| displays.len()) != 1 {
            return None;
        }
        let id = unsafe { CGSGetActiveSpace(cid) };
        if id == 0 {
            return None;
        }
        result.record(id);
        return Some(result);
    };
    let current = CFString::from_static_str("Current Space");
    let id_key = CFString::from_static_str("ManagedSpaceID");
    let name_key = CFString::from_static_str("Display Identifier");
    let mut named = Vec::new();
    for display in displays.iter() {
        let Some(space) = display.get(&current).and_then(|v| v.downcast::<CFDictionary>().ok())
        else {
            continue;
        };
        let space = unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(space) };
        let Some(id) = space
            .get(&id_key)
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|v| v.as_i64())
            .filter(|&id| id > 0)
        else {
            continue;
        };
        let id = id as u64;
        if !result.record(id) {
            continue;
        }
        if let Some(name) = display.get(&name_key).and_then(|v| v.downcast::<CFString>().ok()) {
            named.push((name, id));
        }
    }
    with_displays(|displays| {
        for &(bounds, _) in displays {
            let name = unsafe { CGSCopyBestManagedDisplayForRect(cid, bounds) };
            if let Some((_, id)) = named.iter().find(|(n, _)| name.as_ref() == Some(n)) {
                result.displays.push((bounds, *id));
            }
        }
    });
    (!result.visible.is_empty()).then_some(result)
}

pub(super) fn query_ids(ids: impl IntoIterator<Item = u32>) -> Option<CFRetained<CFType>> {
    let ids: Vec<_> = ids.into_iter().map(|id| CFNumber::new_i32(id as i32)).collect();
    let array = CFArray::from_retained_objects(&ids);
    unsafe {
        let query = SLSWindowQueryWindows(*G_CONNECTION, &array, 2)?;
        let iter = SLSWindowQueryResultCopyWindows(&*query)?;
        (SLSWindowIteratorGetCount(&*iter) >= 0).then_some(iter)
    }
}

pub fn owner_of(id: u32) -> Option<i32> {
    let mut owner = 0;
    (unsafe { SLSGetWindowOwner(*G_CONNECTION, id, &mut owner) } == 0 && owner != 0)
        .then_some(owner)
}

pub fn window_exists(id: u32) -> Option<bool> {
    Some(unsafe { SLSWindowIteratorGetCount(&*query_ids([id])?) > 0 })
}

const MODAL: u64 = (1 << 1) | (1 << 31);
fn eligible(tags: u64, attributes: u64) -> bool {
    tags & ((1 << 7) | (1 << 18) | (1 << 39) | (1 << 60)) == 0
        && (tags & 1 != 0 || tags & MODAL == MODAL)
        && (attributes & 2 != 0 || tags & (1 << 58) != 0)
}

fn valid_frame(frame: CGRect) -> bool {
    [
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
    ]
    .iter()
    .all(|v| v.is_finite())
        && frame.size.width > 1.
        && frame.size.height > 1.
}

pub(super) struct Geometry {
    frame: CGRect,
    display: CGRect,
    scale: f64,
}

// SkyLight reuses the iterator storage on each advance. A Window is only valid
// for the duration of the visit.
pub(super) struct Window<'a> {
    iter: &'a CFType,
    index: isize,
    pub id: u32,
}

pub(super) fn visit_windows(
    iter: &CFType,
    mut visit: impl FnMut(Window) -> Option<()>,
) -> Option<()> {
    let count = unsafe { SLSWindowIteratorGetCount(iter) };
    if count < 0 {
        return None;
    }
    for index in 0..count {
        if !unsafe { SLSWindowIteratorAdvance(iter) } {
            return None;
        }
        let id = unsafe { SLSWindowIteratorGetWindowID(iter) };
        visit(Window {
            iter,
            index: index as isize,
            id,
        })?;
    }
    Some(())
}

impl Window<'_> {
    pub fn plausible(&self) -> bool {
        let Self { iter, id, .. } = *self;
        unsafe {
            id != 0
                && !is_own(id)
                && SLSWindowIteratorGetParentID(iter) == 0
                && eligible(
                    SLSWindowIteratorGetTags(iter),
                    SLSWindowIteratorGetAttributes(iter),
                )
        }
    }

    pub fn trace_candidate(&self, visible: Option<bool>) {
        unsafe {
            eprintln!(
                "focus wid={} tags={:#x} attrs={:#x} level={} candidate={visible:?}",
                self.id,
                SLSWindowIteratorGetTags(self.iter),
                SLSWindowIteratorGetAttributes(self.iter),
                SLSWindowIteratorGetLevel(self.iter)
            );
        }
    }

    // None means a failed observation; Some(None) means definitively ineligible.
    pub fn geometry(&self, plausible: bool) -> Option<Option<Geometry>> {
        if !plausible {
            return Some(None);
        }
        unsafe {
            let id = self.id;
            let frame = SLSWindowIteratorGetBounds(self.iter);
            if !valid_frame(frame) {
                return Some(None);
            }
            let Some((display, scale)) = display_for(frame) else {
                return Some(None);
            };
            let mut ordered = 0;
            if SLSWindowIsOrderedIn(*G_CONNECTION, id, &mut ordered) != 0 {
                return None;
            }
            if ordered == 0 {
                return Some(None);
            }
            let mut alpha = 1.;
            let transparent = SLSGetWindowAlpha(*G_CONNECTION, id, &mut alpha) == 0 && alpha <= 0.;
            Some((!transparent).then_some(Geometry { frame, display, scale }))
        }
    }

    pub fn target(
        &self,
        spaces: &Spaces,
        owner: Option<i32>,
        known: Option<Target>,
        geometry: Option<Option<Geometry>>,
    ) -> Option<Option<Target>> {
        let Self { iter, index, id } = *self;
        let Some(Geometry { frame, display, scale }) = geometry? else {
            return Some(None);
        };
        unsafe {
            let owner = owner.or_else(|| owner_of(id))?;
            if super::own_connection(owner) {
                return Some(None);
            }
            let sticky = SLSWindowIteratorGetTags(iter) & (1 << 11) != 0;
            let memberships = memberships(&window_array(id))?;
            let candidates = || {
                memberships
                    .iter()
                    .filter_map(|n| n.as_i64())
                    .map(|n| n as u64)
                    .filter(|s| spaces.ids.contains(s))
            };
            let preferred = sticky.then(|| spaces.for_display(display)).flatten();
            let Some(space) = preferred
                .filter(|p| candidates().any(|s| s == *p))
                .or_else(|| candidates().next())
            else {
                return Some(None);
            };
            let radius = known
                .filter(|t| t.id == id && t.owner == owner && t.space == space)
                .and_then(|t| t.radius)
                .or_else(|| corner_radius(iter, index));
            Some(Some(Target {
                id,
                owner,
                frame,
                sticky,
                space,
                scale,
                radius,
                level: SLSWindowIteratorGetLevel(iter),
                sublevel: SLSGetWindowSubLevel(*G_CONNECTION, id),
            }))
        }
    }
}

pub fn onscreen_windows() -> Option<Vec<u32>> {
    let windows = CGWindowListCreate(CGWindowListOption::OptionOnScreenOnly, 0)?;
    Some(
        (0..windows.count())
            .map(|i| unsafe { windows.value_at_index(i) } as usize as u32)
            .filter(|&id| id != 0 && !is_own(id))
            .collect(),
    )
}

// A failed batch never replaces the last successful inventory.
pub fn visible_windows(
    config: &crate::Config,
    spaces: &Spaces,
    ids: &[u32],
) -> Option<Vec<Target>> {
    if ids.is_empty() || spaces.ids.is_empty() {
        return Some(Vec::new());
    }
    let iter = query_ids(ids.iter().copied())?;
    let filters = config.filters_apps();
    let mut apps = std::collections::HashMap::new();
    let mut targets = Vec::new();
    visit_windows(&iter, |window| {
        let geometry = window.geometry(window.plausible());
        match window.target(spaces, None, None, geometry) {
            Some(Some(target))
                if !filters
                    || *apps
                        .entry(target.owner)
                        .or_insert_with(|| app_allowed(config, target.owner)) =>
            {
                targets.push(target)
            }
            None if window_exists(window.id) != Some(false) => return None,
            _ => {}
        }
        Some(())
    })?;
    Some(targets)
}

pub fn refresh_stacking(target: &mut Target) -> bool {
    let cid = *G_CONNECTION;
    if unsafe { SLSGetWindowLevel(cid, target.id, &mut target.level) } != 0 {
        return false;
    }
    target.sublevel = unsafe { SLSGetWindowSubLevel(cid, target.id) };
    true
}

pub fn refresh_geometry(target: &mut Target, spaces: &Spaces) -> bool {
    let Some(frame) = window_bounds(target.id).filter(|&frame| valid_frame(frame)) else {
        return false;
    };
    target.frame = frame;
    let display = display_for(frame);
    target.scale = display.map_or(0., |(_, scale)| scale);
    if target.sticky
        && let Some(space) = display.and_then(|(bounds, _)| spaces.for_display(bounds))
    {
        target.space = space;
    }
    true
}

pub(super) fn window_bounds(id: u32) -> Option<CGRect> {
    let mut frame = CGRect::ZERO;
    (unsafe { SLSGetWindowBounds(*G_CONNECTION, id, &mut frame) } == 0).then_some(frame)
}

// macOS 27 private API: (iterator, index) -> retained array of radii.
fn corner_radius(iter: &CFType, index: isize) -> Option<f64> {
    type Get = unsafe extern "C" fn(*const CFType, isize) -> Owned<CFArray<CFType>>;
    static GET: std::sync::OnceLock<Option<Get>> = std::sync::OnceLock::new();
    let get = GET
        .get_or_init(|| unsafe {
            let symbol = optional_symbol(c"SLSWindowIteratorGetResolvedCornerRadii")?;
            Some(std::mem::transmute::<*mut c_void, Get>(symbol))
        })
        .as_ref()?;
    let values = unsafe { get(iter, index)? };
    if !matches!(values.len(), 1 | 4) {
        return None;
    }
    let mut radius: Option<f64> = None;
    for value in values.iter() {
        let n = value.downcast::<CFNumber>().ok()?.as_f64()?;
        if !(0. ..=500.).contains(&n) || radius.is_some_and(|r| (r - n).abs() > 0.01) {
            return None;
        }
        radius = Some(n);
    }
    radius
}

#[cfg(test)]
#[test]
fn document_and_modal_tags() {
    assert!(eligible(1, 2));
    assert!(eligible(MODAL, 2));
    for tags in [0, 1 << 1, 1 | (1 << 18), 1 | (1 << 39), 1 | (1 << 60)] {
        assert!(!eligible(tags, 2));
    }
    assert!(!eligible(1, 0));
}
