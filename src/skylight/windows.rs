use objc2_core_graphics::*;

use super::displays::{Display, display_for, with_displays};
use super::ffi::*;
use super::focus::app_allowed;
use super::{Target, is_own};

fn window_array(id: u32) -> CFRetained<WindowIds> {
    CFArray::from_retained_objects(&[CFNumber::new_i32(id as i32)])
}

fn window_spaces(windows: &WindowIds) -> Option<CFRetained<WindowIds>> {
    unsafe { SLSCopySpacesForWindows(*G_CONNECTION, 7, windows) }
}

pub fn move_to_space(id: u32, space: u64) -> crate::Result<()> {
    let windows = window_array(id);
    unsafe { SLSMoveWindowsToManagedSpace(*G_CONNECTION, &*windows, space) };
    if window_spaces(&windows)
        .is_some_and(|spaces| spaces.iter().any(|n| n.as_i64() == Some(space as i64)))
    {
        Ok(())
    } else {
        Err("overlay did not reach target Space".into())
    }
}

#[derive(Default)]
pub struct Spaces {
    active: Vec<(u64, bool)>,
    displays: Vec<(CGRect, u64)>,
}

impl Spaces {
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ { self.active.iter().map(|&(id, _)| id) }

    fn desktop(&self, id: u64) -> bool { self.active.contains(&(id, true)) }

    fn for_display(&self, bounds: CGRect) -> Option<u64> {
        self.displays.iter().find(|(frame, _)| *frame == bounds).map(|(_, id)| *id)
    }
}

pub fn visible_spaces() -> Option<Spaces> {
    let cid = *G_CONNECTION;
    let desktop = |id| unsafe { SLSSpaceGetType(cid, id) } == 0;
    let mut spaces = Spaces::default();
    let Some(displays) = (unsafe { SLSCopyManagedDisplaySpaces(cid) }) else {
        let id = unsafe { CGSGetActiveSpace(cid) };
        if id == 0 || with_displays(|displays| displays.len()) != 1 {
            return None;
        }
        spaces.active.push((id, desktop(id)));
        return Some(spaces);
    };
    let current = CFString::from_static_str("Current Space");
    let key = CFString::from_static_str("ManagedSpaceID");
    let identifier = CFString::from_static_str("Display Identifier");
    let mut names = Vec::new();
    for display in displays.iter() {
        let id = (|| {
            let space = display.get(&current)?.downcast::<CFDictionary>().ok()?;
            let space = unsafe { CFRetained::cast_unchecked::<Dictionary>(space) };
            u64::try_from(space.get(&key)?.downcast::<CFNumber>().ok()?.as_i64()?).ok()
        })();
        let Some(id) = id.filter(|&id| id != 0) else { continue };
        let desktop = match spaces.active.iter().find(|(active, _)| *active == id) {
            Some(&(_, desktop)) => desktop,
            None => {
                let desktop = desktop(id);
                spaces.active.push((id, desktop));
                desktop
            }
        };
        if desktop
            && let Some(name) =
                display.get(&identifier).and_then(|value| value.downcast::<CFString>().ok())
        {
            names.push((name, id));
        }
    }
    with_displays(|displays| {
        spaces.displays.extend(displays.iter().filter_map(|display| {
            let name = unsafe { CGSCopyBestManagedDisplayForRect(cid, display.bounds) }?;
            let (_, id) = names.iter().find(|(key, _)| *key == name)?;
            Some((display.bounds, *id))
        }));
    });
    (!spaces.active.is_empty()).then_some(spaces)
}

pub(super) fn query_ids(ids: impl IntoIterator<Item = u32>) -> Option<CFRetained<CFType>> {
    let ids: Vec<_> = ids.into_iter().map(|id| CFNumber::new_i32(id as i32)).collect();
    query_windows(&CFArray::from_retained_objects(&ids))
}

fn query_windows(ids: &WindowIds) -> Option<CFRetained<CFType>> {
    let query = unsafe { SLSWindowQueryWindows(*G_CONNECTION, ids, 2) }?;
    unsafe { SLSWindowQueryResultCopyWindows(&*query) }
}

pub fn owner_of(id: u32) -> Option<i32> {
    read(|owner| unsafe { SLSGetWindowOwner(*G_CONNECTION, id, owner) }).filter(|owner| *owner != 0)
}

pub fn window_exists(id: u32) -> Option<bool> {
    let count = unsafe { SLSWindowIteratorGetCount(&*query_windows(&window_array(id))?) };
    (count >= 0).then_some(count > 0)
}

pub const DOCUMENT: u64 = 1;
pub const IGNORE_CYCLE: u64 = 1 << 18;
pub const STICKY: u64 = 1 << 11;
const FLOATING_MODAL: u64 = (1 << 1) | (1 << 31);
const EXCLUDED_TAGS: u64 = (1 << 7) | IGNORE_CYCLE | (1 << 39) | (1 << 60); // Attached, hidden, or miniaturized.
const IGNORE_SCREEN_SHARING: u64 = 1 << 58;
const VISIBLE_ATTRIBUTE: u64 = 2;
fn eligible(tags: u64, attributes: u64) -> bool {
    tags & EXCLUDED_TAGS == 0
        && (tags & DOCUMENT != 0 || tags & FLOATING_MODAL == FLOATING_MODAL)
        && (attributes & VISIBLE_ATTRIBUTE != 0 || tags & IGNORE_SCREEN_SHARING != 0)
}

fn valid_frame(frame: CGRect) -> bool {
    let (origin, size) = (frame.origin, frame.size);
    size.width > 1.
        && size.height > 1.
        && [origin.x, origin.y, size.width, size.height].into_iter().all(f64::is_finite)
}

pub(super) struct Geometry {
    frame: CGRect,
    display: Display,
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
    pub fn level(&self) -> i32 { unsafe { SLSWindowIteratorGetLevel(self.iter) } }

    pub fn is_candidate(&self) -> bool {
        let iter = self.iter;
        self.id != 0
            && !is_own(self.id)
            && unsafe {
                SLSWindowIteratorGetParentID(iter) == 0
                    && eligible(
                        SLSWindowIteratorGetTags(iter),
                        SLSWindowIteratorGetAttributes(iter),
                    )
            }
    }

    pub fn visible_geometry(&self) -> Result<Option<Geometry>, ()> {
        let frame = unsafe { SLSWindowIteratorGetBounds(self.iter) };
        let Some(display) = valid_frame(frame).then(|| display_for(frame)).flatten() else {
            return Ok(None);
        };
        if !window_ordered(self.id)? {
            return Ok(None);
        }
        let mut alpha = 1.;
        let status = unsafe { SLSGetWindowAlpha(*G_CONNECTION, self.id, &mut alpha) };
        let transparent = status == 0 && alpha <= 0.;
        Ok((!transparent).then_some(Geometry { frame, display }))
    }

    pub fn target(
        &self,
        spaces: &Spaces,
        owner: i32,
        geometry: Geometry,
    ) -> Result<Option<Target>, ()> {
        let Self { iter, index, id } = *self;
        let Geometry { frame, display } = geometry;
        let sticky = unsafe { SLSWindowIteratorGetTags(iter) } & STICKY != 0;
        let memberships = window_spaces(&window_array(id)).ok_or(())?;
        let mut active = memberships
            .iter()
            .filter_map(|number| number.as_i64())
            .map(|id| id as u64)
            .filter(|id| spaces.desktop(*id));
        let first = active.next();
        let preferred = sticky.then(|| spaces.for_display(display.bounds)).flatten();
        let selected =
            preferred.filter(|id| first == Some(*id) || active.any(|other| other == *id));
        Ok(selected.or(first).map(|space| Target {
            id,
            owner,
            frame,
            sticky,
            space,
            scale: display.scale,
            radius: corner_radius(iter, index),
            level: self.level(),
            sublevel: unsafe { SLSGetWindowSubLevel(*G_CONNECTION, id) },
        }))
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

fn visit_targets(iter: &CFType, spaces: &Spaces, mut visit: impl FnMut(Target)) -> Option<()> {
    visit_windows(iter, |window| {
        if window.is_candidate()
            && let Some(geometry) = window.visible_geometry().ok()?
        {
            let owner = owner_of(window.id)?;
            if !super::is_daemon_connection(owner)
                && let Some(target) = window.target(spaces, owner, geometry).ok()?
            {
                visit(target);
            }
        }
        Some(())
    })
}

pub fn visible_windows(
    config: &crate::Config,
    spaces: &Spaces,
    ids: &[u32],
) -> Option<Vec<Target>> {
    let mut targets = Vec::new();
    if !ids.is_empty() && spaces.active.iter().any(|&(_, desktop)| desktop) {
        let mut apps = std::collections::HashMap::new();
        let filters = config.filters_apps();
        visit_targets(&*query_ids(ids.iter().copied())?, spaces, |target| {
            if !filters
                || *apps.entry(target.owner).or_insert_with(|| app_allowed(config, target.owner))
            {
                targets.push(target);
            }
        })?;
    }
    Some(targets)
}

pub fn visible_window(
    config: &crate::Config,
    spaces: &Spaces,
    id: u32,
) -> Result<Option<Target>, ()> {
    let iter = query_windows(&window_array(id)).ok_or(())?;
    let mut target = None;
    visit_targets(&iter, spaces, |window| {
        if window.id == id && app_allowed(config, window.owner) {
            target = Some(window);
        }
    })
    .ok_or(())?;
    Ok(target)
}

pub(super) fn window_ordered(id: u32) -> Result<bool, ()> {
    read(|ordered| unsafe { SLSWindowIsOrderedIn(*G_CONNECTION, id, ordered) })
        .map(|ordered| ordered != 0)
        .ok_or(())
}

pub(super) fn window_level(id: u32) -> Result<i32, ()> {
    read(|level| unsafe { SLSGetWindowLevel(*G_CONNECTION, id, level) }).ok_or(())
}

pub fn refresh_target(
    target: &mut Target,
    spaces: &Spaces,
    flags: u32,
    refresh_radius: bool,
) -> bool {
    let mut ok = true;
    if flags & super::GEOMETRY != 0 {
        if let Some(frame) = window_bounds(target.id).filter(|&frame| valid_frame(frame)) {
            target.frame = frame;
            let display = display_for(frame);
            target.scale = display.map_or(0., |display| display.scale);
            if target.sticky
                && let Some(space) = display.and_then(|display| spaces.for_display(display.bounds))
            {
                target.space = space;
            }
        } else {
            ok = false;
        }
    }
    if refresh_radius {
        ok &= refresh_corner_radius(target);
    }
    if flags & super::ORDER != 0 {
        if let Ok(level) = window_level(target.id) {
            target.level = level;
            target.sublevel = unsafe { SLSGetWindowSubLevel(*G_CONNECTION, target.id) };
        } else {
            ok = false;
        }
    }
    ok
}

pub(super) fn window_bounds(id: u32) -> Option<CGRect> {
    read(|frame| unsafe { SLSGetWindowBounds(*G_CONNECTION, id, frame) })
}

fn refresh_corner_radius(target: &mut Target) -> bool {
    if corner_radius_api().is_none() {
        return true;
    }
    let Some(iter) = query_ids([target.id]) else {
        return false;
    };
    let mut radius = None;
    let complete = visit_windows(&iter, |window| {
        if window.id == target.id {
            radius = Some(corner_radius(window.iter, window.index));
        }
        Some(())
    })
    .is_some();
    if complete && let Some(radius) = radius {
        target.radius = radius;
        return true;
    }
    false
}

// macOS 27 private API: (iterator, index) -> retained array of radii.
type GetCornerRadii =
    unsafe extern "C" fn(*const CFType, isize) -> NullableRetained<CFArray<CFType>>;

fn corner_radius_api() -> Option<GetCornerRadii> {
    static GET: std::sync::OnceLock<Option<GetCornerRadii>> = std::sync::OnceLock::new();
    *GET.get_or_init(|| unsafe {
        let symbol = optional_symbol(c"SLSWindowIteratorGetResolvedCornerRadii")?;
        Some(std::mem::transmute::<*mut c_void, GetCornerRadii>(symbol))
    })
}

fn corner_radius(iter: &CFType, index: isize) -> Option<f64> {
    let get = corner_radius_api()?;
    let values = unsafe { get(iter, index)? };
    if !matches!(values.len(), 1 | 4) {
        return None;
    }
    let mut radii = values.iter().map(|value| value.downcast::<CFNumber>().ok()?.as_f64());
    let radius = radii.next()??;
    ((0. ..=500.).contains(&radius)
        && radii.all(|value| {
            value.is_some_and(|n| (0. ..=500.).contains(&n) && (radius - n).abs() <= 0.01)
        }))
    .then_some(radius)
}

#[cfg(test)]
#[test]
fn document_and_modal_tags() {
    assert!(eligible(1, 2));
    assert!(eligible(FLOATING_MODAL, 2));
    for tags in [0, 1 << 1, 1 | (1 << 18), 1 | (1 << 39), 1 | (1 << 60)] {
        assert!(!eligible(tags, 2));
    }
    assert!(!eligible(1, 0));
}
