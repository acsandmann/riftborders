use objc2_core_graphics::*;

use super::displays::{
    DisplayMetrics, MarkerCandidate, MissionControl, display_for, with_displays,
};
use super::sublevel::window_sublevel;
use super::*;

const QUERY_BASIC: i32 = 2;
const QUERY_WITH_SPACES: i32 = 6; // Include window space memberships inline.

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
    cf_ids: Option<CFRetained<WindowIds>>,
}

impl Spaces {
    fn desktop(&self, id: u64) -> bool { self.active.contains(&(id, true)) }

    fn for_display(&self, bounds: CGRect) -> Option<u64> {
        self.displays.iter().find(|(frame, _)| *frame == bounds).map(|(_, id)| *id)
    }

    fn finish(mut self) -> Option<Self> {
        if self.active.is_empty() {
            return None;
        }
        let ids: Vec<_> = self.active.iter().map(|&(id, _)| CFNumber::new_i64(id as i64)).collect();
        self.cf_ids = Some(CFArray::from_retained_objects(&ids));
        Some(self)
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
        return spaces.finish();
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
            let name = display.managed_id.as_ref()?;
            let (_, id) = names.iter().find(|(key, _)| key == name)?;
            Some((display.bounds, *id))
        }));
    });
    spaces.finish()
}

fn query_ids(ids: impl IntoIterator<Item = u32>, flags: i32) -> Option<CFRetained<CFType>> {
    let query = unsafe { SLSWindowQueryWindows(*G_CONNECTION, &cf_ids(ids), flags) }?;
    unsafe { SLSWindowQueryResultCopyWindows(&*query) }
}

type FocusQueryCache = (i32, Vec<(u64, bool)>, CFRetained<CFType>);

thread_local! {
    static ONSCREEN_QUERY: RefCell<Option<CFRetained<CFType>>> = const { RefCell::new(None) };
    static FOCUS_QUERY: RefCell<Option<FocusQueryCache>> = const { RefCell::new(None) };
}

pub(super) fn invalidate_query_cache() { FOCUS_QUERY.with_borrow_mut(|cached| *cached = None); }

type IterSpaceApi = (
    unsafe extern "C" fn(*const CFType) -> i32,
    unsafe extern "C" fn(*const CFType, u64) -> bool,
);

fn iterator_space_api() -> Option<IterSpaceApi> {
    static API: OnceLock<Option<IterSpaceApi>> = OnceLock::new();
    *API.get_or_init(|| unsafe {
        Some((
            super::symbol(c"SLSWindowIteratorGetSpaceCount")?,
            super::symbol(c"SLSWindowIteratorIsInSpace")?,
        ))
    })
}

pub fn owner_of(id: u32) -> Option<i32> {
    read(|owner| unsafe { SLSGetWindowOwner(*G_CONNECTION, id, owner) }).filter(|owner| *owner != 0)
}

pub fn window_exists(id: u32) -> Option<bool> {
    let count = unsafe { SLSWindowIteratorGetCount(&*query_ids([id], QUERY_BASIC)?) };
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
    display: DisplayMetrics,
}

type GetIterI32 = unsafe extern "C" fn(*const CFType) -> i32;

fn iterator_owner(iter: &CFType, id: u32) -> Option<i32> {
    static GET: OnceLock<Option<GetIterI32>> = OnceLock::new();
    if let Some(get) = *GET.get_or_init(|| unsafe { super::symbol(c"SLSWindowIteratorGetOwner") }) {
        let owner = unsafe { get(iter) };
        if owner != 0 {
            return Some(owner);
        }
    }
    owner_of(id)
}

fn iterator_pid(iter: &CFType, owner: i32) -> Option<i32> {
    static GET: OnceLock<Option<GetIterI32>> = OnceLock::new();
    if let Some(get) = *GET.get_or_init(|| unsafe { super::symbol(c"SLSWindowIteratorGetPID") }) {
        let pid = unsafe { get(iter) };
        if pid > 0 {
            return Some(pid);
        }
    }
    connection_pid(owner)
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

    fn candidate_visible(&self) -> Option<bool> {
        let iter = self.iter;
        if self.id == 0 || is_own_main(self.id) {
            return None;
        }
        unsafe {
            if SLSWindowIteratorGetParentID(iter) != 0 {
                return None;
            }
            let tags = SLSWindowIteratorGetTags(iter);
            let attrs = SLSWindowIteratorGetAttributes(iter);
            eligible(tags, attrs).then_some(attrs & VISIBLE_ATTRIBUTE != 0)
        }
    }

    fn ordered_geometry(&self, visible_attr: bool) -> Result<Option<Geometry>, ()> {
        let frame = unsafe { SLSWindowIteratorGetBounds(self.iter) };
        let Some(display) = valid_frame(frame).then(|| display_for(frame)).flatten() else {
            return Ok(None);
        };
        if !visible_attr && !window_ordered(self.id)? {
            return Ok(None);
        }
        Ok(Some(Geometry { frame, display }))
    }

    fn target(
        &self,
        spaces: &Spaces,
        owner: i32,
        geometry: Geometry,
        known_space: Option<u64>,
    ) -> Result<Option<Target>, ()> {
        let Self { iter, index, id } = *self;
        let Geometry { frame, display } = geometry;
        let sticky = unsafe { SLSWindowIteratorGetTags(iter) } & STICKY != 0;
        let space = if let Some(space) = known_space {
            Some(space)
        } else if !spaces.active.iter().any(|&(_, desktop)| desktop) {
            None
        } else if let Some((get_count, is_in_space)) = iterator_space_api()
            && unsafe { get_count(iter) } > 0
        {
            let preferred = sticky.then(|| spaces.for_display(display.bounds)).flatten();
            preferred.filter(|&space| unsafe { is_in_space(iter, space) }).or_else(|| {
                spaces.active.iter().find_map(|&(space, desktop)| {
                    (desktop && unsafe { is_in_space(iter, space) }).then_some(space)
                })
            })
        } else {
            let memberships = window_spaces(&cf_ids([id])).ok_or(())?;
            let mut active = memberships.iter().filter_map(|number| {
                let id = number.as_i64()? as u64;
                spaces.desktop(id).then_some(id)
            });
            let first = active.next();
            let preferred = sticky.then(|| spaces.for_display(display.bounds)).flatten();
            let selected =
                preferred.filter(|id| first == Some(*id) || active.any(|other| other == *id));
            selected.or(first)
        };
        Ok(space.map(|space| Target {
            id,
            owner,
            frame,
            sticky,
            space,
            scale: display.scale,
            radius: corner_radius(iter, index),
            level: self.level(),
            sublevel: window_sublevel(id),
        }))
    }
}

fn onscreen_windows() -> Option<Vec<u32>> {
    let windows = CGWindowListCreate(CGWindowListOption::OptionOnScreenOnly, 0)?;
    Some(
        (0..windows.count())
            .map(|i| unsafe { windows.value_at_index(i) } as usize as u32)
            .filter(|&id| id != 0 && !is_own_main(id))
            .collect(),
    )
}

fn query_onscreen() -> Option<CFRetained<CFType>> {
    let result = ONSCREEN_QUERY.with_borrow_mut(|cached| {
        let query = match cached {
            Some(query) => query,
            slot => {
                let keys = unsafe { [SLSWindowQueryKeyWorkspaceWindowListOptions] };
                let opt = CFNumber::new_i32(2);
                let values: [&CFType; 1] = [&*opt];
                let query =
                    unsafe { SLSWindowQueryCreate(&CFDictionary::from_slices(&keys, &values)) }?;
                slot.insert(query)
            }
        };
        unsafe { SLSWindowQueryRun(*G_CONNECTION, query, QUERY_WITH_SPACES) }
    });
    if let Some(result) = result
        && let Some(iter) = unsafe { SLSWindowQueryResultCopyWindows(&*result) }
    {
        return Some(iter);
    }
    let ids = onscreen_windows()?;
    query_ids(ids, QUERY_WITH_SPACES)
}

pub struct OnscreenScan {
    pub markers: Vec<MarkerCandidate>,
    pub targets: Option<Vec<Target>>,
}

pub fn scan_onscreen(
    config: &crate::Config,
    spaces: &Spaces,
    overview: &MissionControl,
    changes: &Changes,
    collect_targets: bool,
) -> Option<OnscreenScan> {
    let iter = query_onscreen()?;
    let created = |id| changes.window_flags(id) & CREATED != 0;
    let has_desktop = collect_targets && spaces.active.iter().any(|&(_, desktop)| desktop);
    let filters = config.filters_apps();
    let mut markers = Vec::new();
    let mut targets = Vec::new();
    let mut targets_ok = collect_targets;

    visit_windows(&iter, |window| {
        let id = window.id;
        if id == 0 || is_own_main(id) {
            return Some(());
        }
        let level = window.level();
        let tracked_marker = overview.tracks(id);
        let check_wm = tracked_marker || created(id) || matches!(level, 14 | 19);
        let mut cached_owner = None;
        let mut cached_pid = None;
        if check_wm {
            let is_marker = if tracked_marker {
                true
            } else if let Some(owner) = iterator_owner(window.iter, id) {
                cached_owner = Some(owner);
                if let Some(pid) = iterator_pid(window.iter, owner) {
                    cached_pid = Some(pid);
                    cached_is_wm(owner, pid) == Some(true)
                } else {
                    false
                }
            } else {
                false
            };
            if is_marker {
                let attrs = unsafe { SLSWindowIteratorGetAttributes(window.iter) };
                let ordered = attrs & VISIBLE_ATTRIBUTE != 0
                    || (matches!(level, 14 | 19) && window_ordered(id).unwrap_or(false));
                markers.push(MarkerCandidate {
                    id,
                    level,
                    ordered,
                    bounds: unsafe { SLSWindowIteratorGetBounds(window.iter) },
                });
            }
        }
        if has_desktop
            && targets_ok
            && let Some(visible_attr) = window.candidate_visible()
            && unsafe { SLSWindowIteratorGetAlpha(window.iter) } > 0.
        {
            match window.ordered_geometry(visible_attr) {
                Ok(Some(geometry)) => {
                    let Some(owner) = cached_owner.or_else(|| iterator_owner(window.iter, id))
                    else {
                        targets_ok = false;
                        return Some(());
                    };
                    let pid = cached_pid.or_else(|| iterator_pid(window.iter, owner));
                    if !is_daemon_owner_pid(owner, pid)
                        && (!filters || app_allowed_for(config, owner, pid))
                    {
                        match window.target(spaces, owner, geometry, None) {
                            Ok(Some(target)) => targets.push(target),
                            Ok(None) => {}
                            Err(()) => targets_ok = false,
                        }
                    }
                }
                Ok(None) => {}
                Err(()) => targets_ok = false,
            }
        }
        Some(())
    })?;

    Some(OnscreenScan {
        markers,
        targets: targets_ok.then_some(targets),
    })
}

pub fn visible_windows(
    config: &crate::Config,
    spaces: &Spaces,
    ids: impl Iterator<Item = u32>,
) -> Option<Vec<Target>> {
    let mut targets = Vec::new();
    let mut ids = ids.peekable();
    if ids.peek().is_some() && spaces.active.iter().any(|&(_, desktop)| desktop) {
        let filters = config.filters_apps();
        visit_windows(&*query_ids(ids, QUERY_WITH_SPACES)?, |window| {
            if let Some(visible_attr) = window.candidate_visible()
                && unsafe { SLSWindowIteratorGetAlpha(window.iter) } > 0.
                && let Some(geometry) = window.ordered_geometry(visible_attr).ok()?
            {
                let owner = iterator_owner(window.iter, window.id)?;
                let pid = iterator_pid(window.iter, owner);
                if !is_daemon_owner_pid(owner, pid)
                    && (!filters || app_allowed_for(config, owner, pid))
                    && let Some(target) = window.target(spaces, owner, geometry, None).ok()?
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

fn apply_frame(target: &mut Target, spaces: &Spaces, frame: CGRect) -> bool {
    if !valid_frame(frame) {
        return false;
    }
    target.frame = frame;
    let display = display_for(frame);
    target.scale = display.map_or(0., |display| display.scale);
    if target.sticky
        && let Some(space) = display.and_then(|display| spaces.for_display(display.bounds))
    {
        target.space = space;
    }
    true
}

pub fn corner_radius_available() -> bool { corner_radius_api().is_some() }

pub fn refresh_targets_batch(
    spaces: &Spaces,
    requests: &[(u32, u32)],
    mut with_target: impl FnMut(u32, &mut dyn FnMut(&mut Target)),
) -> bool {
    if requests.is_empty() {
        return true;
    }
    let Some(iter) = query_ids(requests.iter().map(|&(id, _)| id), QUERY_BASIC) else {
        return false;
    };
    let mut seen = 0usize;
    let mut ok = true;
    let visited = visit_windows(&iter, |window| {
        if let Some(&(_, flags)) = requests.iter().find(|&&(id, _)| id == window.id) {
            let frame = (flags & super::GEOMETRY != 0)
                .then(|| unsafe { SLSWindowIteratorGetBounds(window.iter) });
            let radius = corner_radius(window.iter, window.index);
            let order =
                (flags & super::ORDER != 0).then(|| (window.level(), window_sublevel(window.id)));
            with_target(window.id, &mut |target| {
                seen += 1;
                if let Some(frame) = frame {
                    ok &= apply_frame(target, spaces, frame);
                }
                target.radius = radius;
                if let Some((level, sublevel)) = order {
                    target.level = level;
                    target.sublevel = sublevel;
                }
            });
        }
        Some(())
    });
    visited.is_some() && ok && seen == requests.len()
}

pub fn refresh_target(
    target: &mut Target,
    spaces: &Spaces,
    flags: u32,
    refresh_radius: bool,
) -> bool {
    if refresh_radius && corner_radius_api().is_some() {
        let id = target.id;
        return refresh_targets_batch(spaces, &[(id, flags)], |wid, apply| {
            if wid == id {
                apply(target);
            }
        });
    }
    let mut ok = true;
    if flags & super::GEOMETRY != 0 {
        if let Some(frame) = window_bounds(target.id) {
            ok &= apply_frame(target, spaces, frame);
        } else {
            ok = false;
        }
    }
    if flags & super::ORDER != 0 {
        let Ok(level) = window_level(target.id) else {
            return false;
        };
        target.level = level;
        target.sublevel = window_sublevel(target.id);
    }
    ok
}

pub(super) fn window_bounds(id: u32) -> Option<CGRect> {
    read(|frame| unsafe { SLSGetWindowBounds(*G_CONNECTION, id, frame) })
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

fn ax_window(pid: i32) -> Option<u32> {
    unsafe {
        let app = AXUIElementCreateApplication(pid)?;
        if AXUIElementSetMessagingTimeout(&app, 0.025) != 0 {
            return None;
        }
        let attribute = CFString::from_static_str("AXFocusedWindow");
        let window = read(|value| AXUIElementCopyAttributeValue(&app, &attribute, value))??;
        read(|id| _AXUIElementGetWindow(&window, id)).filter(|id| *id != 0)
    }
}

fn app_allowed_uncached(config: &crate::Config, pid: i32) -> (bool, bool) {
    let app = objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
    let cacheable = app.is_some();
    let bundle = app.as_ref().and_then(|a| a.bundleIdentifier()).map(|s| s.to_string());
    if bundle.as_ref().is_some_and(|id| config.exclude_apps.contains(id)) {
        return (false, cacheable);
    }
    if config.blacklist.is_empty() && config.whitelist.is_empty() {
        return (true, cacheable);
    }
    let local = app.as_ref().and_then(|a| a.localizedName()).map(|s| s.to_string());
    let has = |list: &[String], names: &[Option<&str>]| {
        names.iter().flatten().any(|n| list.iter().any(|x| x == n))
    };
    let known = [bundle.as_deref(), local.as_deref()];
    if has(&config.blacklist, &known) {
        return (false, cacheable);
    }
    let allowed = config.whitelist.is_empty() || has(&config.whitelist, &known);
    if allowed && config.blacklist.is_empty() {
        return (true, cacheable);
    }
    let mut buf = [0; 256];
    let proc_name = super::process_name(pid, &mut buf).map(String::from_utf8_lossy);
    let proc = [proc_name.as_deref()];
    (
        !has(&config.blacklist, &proc) && (allowed || has(&config.whitelist, &proc)),
        cacheable,
    )
}

fn app_allowed_for(config: &crate::Config, owner: i32, pid: Option<i32>) -> bool {
    if !config.filters_apps() {
        return true;
    }
    let Some(pid) = pid.or_else(|| connection_pid(owner)) else {
        return config.whitelist.is_empty();
    };
    cached_app_allowed(owner, pid, |pid| app_allowed_uncached(config, pid))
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
    pub previous: Option<Option<Target>>,
}

fn run_focus_query(cid: i32, owner: i32, visible_spaces: &Spaces) -> Option<CFRetained<CFType>> {
    let spaces = visible_spaces.cf_ids.as_deref()?;
    let result = FOCUS_QUERY.with_borrow_mut(|cached| {
        let query = match cached {
            Some((id, active, query)) if *id == owner && *active == visible_spaces.active => query,
            slot => {
                let keys = unsafe {
                    [
                        SLSWindowQueryKeyOwner,
                        SLSWindowQueryKeySpaces,
                        SLSWindowQueryKeyWorkspaceWindowListOptions,
                    ]
                };
                let (owner_num, opt_num) = (CFNumber::new_i32(owner), CFNumber::new_i32(2));
                let values: [&CFType; 3] = [&*owner_num, spaces, &*opt_num];
                let query =
                    unsafe { SLSWindowQueryCreate(&CFDictionary::from_slices(&keys, &values)) }?;
                &slot.insert((owner, visible_spaces.active.clone(), query)).2
            }
        };
        unsafe { SLSWindowQueryRun(cid, query, QUERY_WITH_SPACES) }
    })?;
    unsafe { SLSWindowQueryResultCopyWindows(&*result) }
}

pub fn focused(
    config: &crate::Config,
    visible_spaces: &Spaces,
    previous: Option<u32>,
) -> Option<FocusObservation> {
    unsafe {
        let cid = *G_CONNECTION;
        let mut psn = [0; 2];
        let mut fallback = 0;
        if SLPSGetKeyFocusProcess(&mut psn, &mut fallback) != 0 {
            return None;
        }
        if visible_spaces.cf_ids.is_none() || psn == [0, 0] {
            return Some(FocusObservation::default());
        }
        let owner =
            read(|owner| SLSGetConnectionIDForPSN(cid, &psn, owner)).filter(|owner| *owner != 0)?;
        let pid = cached_connection_pid(owner, psn);
        if is_daemon_owner_pid(owner, pid) {
            return Some(FocusObservation::default());
        }
        let ax = config.ax_focus.then(|| pid.and_then(ax_window)).flatten();
        let iter = run_focus_query(cid, owner, visible_spaces)?;
        let mut siblings = Vec::new();
        let mut selection = None;
        let mut previous_obs = None;
        let allowed = app_allowed_for(config, owner, pid);
        let single_desktop = match visible_spaces.active.as_slice() {
            [(space, true)] => Some(*space),
            _ => None,
        };
        let select = |window: &Window, candidate: Option<bool>, force: bool, known: Option<u64>| {
            let bounds = candidate.and_then(|visible| window.ordered_geometry(visible).transpose());
            (force || bounds.is_some()).then(|| {
                let target = bounds.filter(|_| allowed).map_or(Ok(None), |bounds| {
                    bounds.and_then(|bounds| window.target(visible_spaces, owner, bounds, known))
                });
                (window.id, target)
            })
        };
        visit_windows(&iter, |window| {
            let candidate = window.candidate_visible();
            if candidate.is_some() {
                siblings.push(window.id);
            }
            // AX can override the frontmost candidate, even with an ineligible window.
            let is_ax = ax == Some(window.id);
            if (is_ax || (candidate.is_some() && selection.is_none()))
                && let Some(next) = select(&window, candidate, is_ax, single_desktop)
            {
                selection = Some(next);
            } else if previous == Some(window.id) {
                let target = if allowed
                    && let Some(visible_attr) = candidate
                    && SLSWindowIteratorGetAlpha(window.iter) > 0.
                    && let Some(geometry) = window.ordered_geometry(visible_attr).ok()?
                {
                    window.target(visible_spaces, owner, geometry, single_desktop).ok()?
                } else {
                    None
                };
                previous_obs = Some(target);
            }
            Some(())
        })?;
        if let Some(id) = ax.filter(|id| selection.as_ref().is_none_or(|(wid, _)| wid != id))
            && owner_of(id)? == owner
        {
            visit_windows(&*query_ids([id], QUERY_WITH_SPACES)?, |window| {
                if window.id == id {
                    let candidate = allowed.then(|| window.candidate_visible()).flatten();
                    selection = select(&window, candidate, true, None);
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
        Some(FocusObservation {
            focus: Focus {
                id,
                owner: Some(owner),
                siblings,
            },
            target,
            previous: previous_obs,
        })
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
