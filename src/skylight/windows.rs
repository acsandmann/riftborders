use objc2_core_graphics::*;

use super::displays::{Display, display_for, with_displays};
use super::*;

fn cf_ids(ids: impl IntoIterator<Item = u32>) -> CFRetained<WindowIds> {
    let mut iter = ids.into_iter().map(|id| CFNumber::new_i32(id as i32));
    match (iter.next(), iter.next()) {
        (None, _) => CFArray::from_retained_objects(&[]),
        (Some(a), None) => CFArray::from_retained_objects(&[a]),
        (Some(a), Some(b)) => {
            CFArray::from_retained_objects(&[a, b].into_iter().chain(iter).collect::<Vec<_>>())
        }
    }
}

fn window_spaces(windows: &WindowIds) -> Option<CFRetained<WindowIds>> {
    unsafe { SLSCopySpacesForWindows(*G_CONNECTION, 7, windows) }
}

pub fn move_to_space(id: u32, space: u64) -> crate::Result<()> {
    let windows = cf_ids([id]);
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
        let Some(id) = (|| {
            let space = display.get(&current)?.downcast::<CFDictionary>().ok()?;
            let space = unsafe { CFRetained::cast_unchecked::<Dictionary>(space) };
            let id = space.get(&key)?.downcast::<CFNumber>().ok()?.as_i64()?;
            (id > 0).then_some(id as u64)
        })() else {
            continue;
        };
        let is_desktop = match spaces.active.iter().find(|&&(active, _)| active == id) {
            Some(&(_, desktop)) => desktop,
            None => {
                let is_desktop = desktop(id);
                spaces.active.push((id, is_desktop));
                is_desktop
            }
        };
        if is_desktop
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
    query_windows(&cf_ids(ids))
}

fn query_windows(ids: &WindowIds) -> Option<CFRetained<CFType>> {
    let query = unsafe { SLSWindowQueryWindows(*G_CONNECTION, ids, 2) }?;
    unsafe { SLSWindowQueryResultCopyWindows(&*query) }
}

pub fn owner_of(id: u32) -> Option<i32> {
    read(|owner| unsafe { SLSGetWindowOwner(*G_CONNECTION, id, owner) }).filter(|owner| *owner != 0)
}

pub fn window_exists(id: u32) -> Option<bool> {
    let count = unsafe { SLSWindowIteratorGetCount(&*query_ids([id])?) };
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

struct Geometry {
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

    fn is_candidate(&self) -> bool {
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

    fn ordered_geometry(&self) -> Result<Option<Geometry>, ()> {
        let frame = unsafe { SLSWindowIteratorGetBounds(self.iter) };
        let Some(display) = valid_frame(frame).then(|| display_for(frame)).flatten() else {
            return Ok(None);
        };
        if !window_ordered(self.id)? {
            return Ok(None);
        }
        Ok(Some(Geometry { frame, display }))
    }

    fn target(
        &self,
        spaces: &Spaces,
        owner: i32,
        geometry: Geometry,
    ) -> Result<Option<Target>, ()> {
        let Self { iter, index, id } = *self;
        let Geometry { frame, display } = geometry;
        let sticky = unsafe { SLSWindowIteratorGetTags(iter) } & STICKY != 0;
        let memberships = window_spaces(&cf_ids([id])).ok_or(())?;
        let mut active = memberships.iter().filter_map(|number| {
            let id = number.as_i64()? as u64;
            spaces.desktop(id).then_some(id)
        });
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

pub fn visible_windows(
    config: &crate::Config,
    spaces: &Spaces,
    ids: impl Iterator<Item = u32>,
) -> Option<Vec<Target>> {
    let mut targets = Vec::new();
    let mut ids = ids.peekable();
    if ids.peek().is_some() && spaces.active.iter().any(|&(_, desktop)| desktop) {
        let mut apps = std::collections::HashMap::new();
        let filters = config.filters_apps();
        visit_windows(&*query_ids(ids)?, |window| {
            if window.is_candidate()
                && unsafe { SLSWindowIteratorGetAlpha(window.iter) } > 0.
                && let Some(geometry) = window.ordered_geometry().ok()?
            {
                let owner = owner_of(window.id)?;
                if !is_daemon_connection(owner)
                    && let Some(target) = window.target(spaces, owner, geometry).ok()?
                    && (!filters
                        || *apps.entry(owner).or_insert_with(|| app_allowed(config, owner)))
                {
                    targets.push(target);
                }
            }
            Some(())
        })?;
    }
    Some(targets)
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
    ok &= !refresh_radius || refresh_corner_radius(target);
    if flags & super::ORDER != 0 {
        let Ok(level) = window_level(target.id) else {
            return false;
        };
        target.level = level;
        target.sublevel = unsafe { SLSGetWindowSubLevel(*G_CONNECTION, target.id) };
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
    let visited = visit_windows(&iter, |window| {
        if window.id == target.id {
            radius = Some(corner_radius(window.iter, window.index));
        }
        Some(())
    });
    let (Some(()), Some(radius)) = (visited, radius) else {
        return false;
    };
    target.radius = radius;
    true
}

// macOS 27 private API: (iterator, index) -> retained array of radii.
type GetCornerRadii =
    unsafe extern "C" fn(*const CFType, isize) -> NullableRetained<CFArray<CFType>>;

fn corner_radius_api() -> Option<GetCornerRadii> {
    static GET: std::sync::OnceLock<Option<GetCornerRadii>> = std::sync::OnceLock::new();
    *GET.get_or_init(|| unsafe { super::symbol(c"SLSWindowIteratorGetResolvedCornerRadii") })
}

fn corner_radius(iter: &CFType, index: isize) -> Option<f64> {
    let values = unsafe { corner_radius_api()?(iter, index)? };
    if !matches!(values.len(), 1 | 4) {
        return None;
    }
    let mut radii = values.iter().map(|value| {
        let radius = value.downcast::<CFNumber>().ok()?.as_f64()?;
        (0. ..=500.).contains(&radius).then_some(radius)
    });
    let radius = radii.next()??;
    radii
        .all(|value| value.is_some_and(|n| (radius - n).abs() <= 0.01))
        .then_some(radius)
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> NullableRetained;
    fn AXUIElementCopyAttributeValue(
        app: &CFType,
        attr: &CFString,
        value: &mut NullableRetained,
    ) -> i32;
    fn AXUIElementSetMessagingTimeout(app: &CFType, seconds: f32) -> i32;
    fn _AXUIElementGetWindow(window: &CFType, id: *mut u32) -> i32;
}

pub fn ax_trusted() -> bool { unsafe { AXIsProcessTrusted() } }

fn ax_window(owner: i32) -> Option<u32> {
    unsafe {
        let app = AXUIElementCreateApplication(connection_pid(owner)?)?;
        if AXUIElementSetMessagingTimeout(&app, 0.025) != 0 {
            return None;
        }
        let attribute = CFString::from_static_str("AXFocusedWindow");
        let window = read(|value| AXUIElementCopyAttributeValue(&app, &attribute, value))??;
        read(|id| _AXUIElementGetWindow(&window, id)).filter(|id| *id != 0)
    }
}

fn app_allowed(config: &crate::Config, owner: i32) -> bool {
    if !config.filters_apps() {
        return true;
    }
    let Some(pid) = connection_pid(owner) else {
        return config.whitelist.is_empty();
    };
    let app = objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
    let bundle = app.as_ref().and_then(|a| a.bundleIdentifier()).map(|s| s.to_string());
    if bundle.as_ref().is_some_and(|id| config.exclude_apps.contains(id)) {
        return false;
    }
    if config.blacklist.is_empty() && config.whitelist.is_empty() {
        return true;
    }
    let local = app.as_ref().and_then(|a| a.localizedName()).map(|s| s.to_string());
    let has = |list: &[String], names: &[Option<&str>]| {
        names.iter().flatten().any(|n| list.iter().any(|x| x == n))
    };
    let known = [bundle.as_deref(), local.as_deref()];
    if has(&config.blacklist, &known) {
        return false;
    }
    let allowed = config.whitelist.is_empty() || has(&config.whitelist, &known);
    if allowed && config.blacklist.is_empty() {
        return true;
    }
    let mut buf = [0; 256];
    let proc_name = super::process_name(pid, &mut buf).map(String::from_utf8_lossy);
    let proc = [proc_name.as_deref()];
    !has(&config.blacklist, &proc) && (allowed || has(&config.whitelist, &proc))
}

// Keep the focused app subscribed, so an untracked sibling can become key.
#[derive(Default)]
pub struct Focus {
    pub id: Option<u32>,
    pub owner: Option<i32>,
    pub siblings: Vec<u32>,
}
#[derive(Default)]
pub struct FocusObservation {
    pub focus: Focus,
    pub target: Option<Target>,
}

pub fn focused(config: &crate::Config, visible_spaces: &Spaces) -> Option<FocusObservation> {
    unsafe {
        let cid = *G_CONNECTION;
        let mut psn = [0; 2];
        let mut fallback = 0;
        if SLPSGetKeyFocusProcess(&mut psn, &mut fallback) != 0 {
            return None;
        }
        if psn == [0, 0] || visible_spaces.active.is_empty() {
            return Some(FocusObservation::default());
        }
        let owner =
            read(|owner| SLSGetConnectionIDForPSN(cid, &psn, owner)).filter(|owner| *owner != 0)?;
        if is_daemon_connection(owner) {
            return Some(FocusObservation::default());
        }
        let ax = config.ax_focus.then(|| ax_window(owner)).flatten();
        let spaces: Vec<_> = visible_spaces.ids().map(|id| CFNumber::new_i64(id as i64)).collect();
        let spaces = CFArray::from_retained_objects(&spaces);
        let keys = [
            SLSWindowQueryKeyOwner,
            SLSWindowQueryKeySpaces,
            SLSWindowQueryKeyWorkspaceWindowListOptions,
        ];
        let values: [&CFType; 3] = [&*CFNumber::new_i32(owner), &*spaces, &*CFNumber::new_i32(2)];
        let query = SLSWindowQueryCreate(&CFDictionary::from_slices(&keys, &values))?;
        let result = SLSWindowQueryRun(cid, &query, 2)?;
        let iter = SLSWindowQueryResultCopyWindows(&*result)?;
        let mut siblings = Vec::new();
        let mut selection = None;
        let allowed = app_allowed(config, owner);
        let select = |window: &Window, candidate: bool, force: bool| {
            let bounds = candidate.then(|| window.ordered_geometry().transpose()).flatten();
            (force || bounds.is_some()).then(|| {
                let target = bounds.filter(|_| allowed).map_or(Ok(None), |bounds| {
                    bounds.and_then(|bounds| window.target(visible_spaces, owner, bounds))
                });
                (window.id, target)
            })
        };
        visit_windows(&iter, |window| {
            let candidate = window.is_candidate();
            if candidate {
                siblings.push(window.id);
            }
            // AX can override the frontmost candidate, even with an ineligible window.
            let is_ax = ax == Some(window.id);
            if (is_ax || (candidate && selection.is_none()))
                && let Some(next) = select(&window, candidate, is_ax)
            {
                selection = Some(next);
            }
            Some(())
        })?;
        if let Some(id) = ax.filter(|id| selection.as_ref().is_none_or(|(wid, _)| wid != id))
            && owner_of(id)? == owner
        {
            visit_windows(&*query_ids([id])?, |window| {
                if window.id == id {
                    selection = select(&window, allowed && window.is_candidate(), true);
                }
                Some(())
            })?;
        }
        let (id, target) = match selection {
            Some((id, result)) => {
                siblings.push(id);
                (Some(id), result.ok()?)
            }
            None => (None, None),
        };
        siblings.sort_unstable();
        siblings.dedup();
        let focus = Focus {
            id,
            owner: Some(owner),
            siblings,
        };
        Some(FocusObservation { focus, target })
    }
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
