use super::ffi::*;
use super::{
    Target,
    displays::{display_for, display_scale, with_displays},
    focus::app_allowed,
    is_own, owned,
};
use objc2_core_graphics::*;
use std::ptr::NonNull;

pub fn move_to_space(id: u32, space: u64) -> crate::Result<()> {
    let ids = [CFNumber::new_i32(id as i32)];
    let windows = CFArray::from_retained_objects(&ids);
    unsafe {
        SLSMoveWindowsToManagedSpace(*G_CONNECTION, &*windows, space);
    }
    let spaces = NonNull::new(unsafe { SLSCopySpacesForWindows(*G_CONNECTION, 7, &*windows) })
        .ok_or("cannot query overlay Space membership")?;
    let spaces = unsafe { CFRetained::from_raw(spaces) };
    if !spaces.iter().any(|n| n.as_i64() == Some(space as i64)) {
        return Err("overlay did not reach the target Space".into());
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct Spaces {
    pub ids: Vec<u64>,
    pub visible: Vec<u64>,
    displays: Vec<(CGRect, u64)>,
}

impl Spaces {
    fn for_display(&self, frame: CGRect) -> Option<u64> {
        let (display, _) = display_for(frame)?;
        self.displays
            .iter()
            .find(|(bounds, _)| *bounds == display)
            .map(|(_, id)| *id)
    }
}

pub fn visible_spaces() -> Option<Spaces> {
    let cid = *G_CONNECTION;
    let mut spaces = Spaces::default();
    let Some(displays) = NonNull::new(unsafe { SLSCopyManagedDisplaySpaces(cid) }) else {
        if with_displays(|displays| displays.len()) != 1 {
            return None;
        }
        let active = unsafe { CGSGetActiveSpace(cid) };
        if active == 0 {
            return None;
        }
        spaces.visible.push(active);
        if unsafe { SLSSpaceGetType(cid, active) } == 0 {
            spaces.ids.push(active);
        }
        return Some(spaces);
    };
    let displays = unsafe { CFRetained::from_raw(displays) };
    let current = CFString::from_static_str("Current Space");
    let id_key = CFString::from_static_str("ManagedSpaceID");
    let name_key = CFString::from_static_str("Display Identifier");
    let mut named = Vec::new();
    for display in displays.iter() {
        let Some(space) = display
            .get(&current)
            .and_then(|value| value.downcast::<CFDictionary>().ok())
        else {
            continue;
        };
        let space = unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(space) };
        if let Some(id) = space
            .get(&id_key)
            .and_then(|value| value.downcast::<CFNumber>().ok())
            .and_then(|number| number.as_i64())
            .map(|id| id as u64)
            && id != 0
        {
            if !spaces.visible.contains(&id) {
                spaces.visible.push(id);
            }
            if unsafe { SLSSpaceGetType(cid, id) } != 0 {
                continue;
            }
            if !spaces.ids.contains(&id) {
                spaces.ids.push(id);
            }
            if let Some(name) = display
                .get(&name_key)
                .and_then(|value| value.downcast::<CFString>().ok())
            {
                named.push((name, id));
            }
        }
    }
    with_displays(|displays| {
        for &(bounds, _) in displays {
            let display = NonNull::new(unsafe { CGSCopyBestManagedDisplayForRect(cid, bounds) })
                .map(|name| unsafe { CFRetained::from_raw(name) });
            if let Some((_, id)) = named
                .iter()
                .find(|(name, _)| display.as_ref() == Some(name))
            {
                spaces.displays.push((bounds, *id));
            }
        }
    });
    (!spaces.visible.is_empty()).then_some(spaces)
}

pub(super) fn query_ids(ids: impl IntoIterator<Item = u32>) -> Option<CFRetained<CFType>> {
    let ids: Vec<_> = ids
        .into_iter()
        .map(|id| CFNumber::new_i32(id as i32))
        .collect();
    let ids = CFArray::from_retained_objects(&ids);
    unsafe {
        let query = owned(SLSWindowQueryWindows(
            *G_CONNECTION,
            (&*ids as *const CFArray<CFNumber>).cast(),
            2,
        ))?;
        let iter = owned(SLSWindowQueryResultCopyWindows(&*query))?;
        (SLSWindowIteratorGetCount(&*iter) >= 0).then_some(iter)
    }
}

pub fn owner_of(id: u32) -> Option<i32> {
    let mut owner = 0;
    (unsafe { SLSGetWindowOwner(*G_CONNECTION, id, &mut owner) } == 0 && owner != 0)
        .then_some(owner)
}

pub(super) fn classify(
    iter: &CFType,
    index: isize,
    spaces: &Spaces,
    owner: Option<i32>,
    known: Option<Target>,
) -> Option<Option<Target>> {
    let cid = *G_CONNECTION;
    unsafe {
        let id = SLSWindowIteratorGetWindowID(iter);
        let tags = SLSWindowIteratorGetTags(iter);
        if is_own(id)
            || (SLSWindowIteratorGetParentID(iter) != 0 && tags & MODAL != MODAL)
            || !eligible(tags, SLSWindowIteratorGetAttributes(iter))
        {
            return Some(None);
        }
        let frame = SLSWindowIteratorGetBounds(iter);
        if !valid_frame(frame) {
            return Some(None);
        }
        let mut ordered = 0;
        if SLSWindowIsOrderedIn(cid, id, &mut ordered) != 0 {
            return None;
        }
        if ordered == 0 {
            return Some(None);
        }
        let owner = owner.or_else(|| owner_of(id))?;
        let sticky = tags & (1 << 11) != 0;
        let preferred = sticky.then(|| spaces.for_display(frame)).flatten();
        let space = if let Some(space) = known
            .map(|t| t.space)
            .filter(|s| spaces.ids.contains(s) && preferred.is_none_or(|id| *s == id))
        {
            Some(space)
        } else {
            let ids = CFArray::from_retained_objects(&[CFNumber::new_i32(id as i32)]);
            let memberships = owned(SLSCopySpacesForWindows(cid, 7, &*ids).cast())?;
            let memberships = CFRetained::cast_unchecked::<CFArray<CFNumber>>(memberships);
            let candidates = || {
                memberships
                    .iter()
                    .filter_map(|n| n.as_i64())
                    .map(|s| s as u64)
            };
            preferred
                .filter(|p| candidates().any(|s| s == *p))
                .or_else(|| candidates().find(|s| spaces.ids.contains(s)))
        };
        let Some(space) = space else {
            return Some(None);
        };
        let scale = display_scale(frame).unwrap_or(0.);
        let radius = known
            .filter(|t| t.space == space && t.scale == scale)
            .and_then(|t| t.radius)
            .or_else(|| corner_radius(iter, index));
        Some(Some(Target {
            id,
            radius,
            owner,
            sticky,
            frame,
            space,
            scale,
            level: SLSWindowIteratorGetLevel(iter),
            sublevel: SLSGetWindowSubLevel(cid, id),
        }))
    }
}

const MODAL: u64 = (1 << 1) | (1 << 31);

fn eligible(tags: u64, attributes: u64) -> bool {
    tags & ((1 << 7) | (1 << 18) | (1 << 39) | (1 << 60)) == 0
        && (tags & 1 != 0 || tags & MODAL == MODAL)
        && (attributes & 2 != 0 || tags & (1 << 58) != 0)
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

type Observations = Vec<(u32, Option<Option<Target>>)>;

pub fn visible_windows(
    config: &crate::Config,
    spaces: &Spaces,
    ids: &[u32],
) -> Option<Observations> {
    if ids.is_empty() || spaces.ids.is_empty() {
        return Some(Vec::new());
    }
    let iter = query_ids(ids.iter().copied())?;
    let filters = !config.exclude_apps.is_empty()
        || !config.blacklist.is_empty()
        || !config.whitelist.is_empty();
    let mut apps = std::collections::HashMap::<i32, bool>::new();
    let mut targets = Vec::new();
    unsafe {
        for index in 0..SLSWindowIteratorGetCount(&*iter) {
            if !SLSWindowIteratorAdvance(&*iter) {
                return None;
            }
            let id = SLSWindowIteratorGetWindowID(&*iter);
            let target = classify(&iter, index as isize, spaces, None, None).map(|target| {
                target.filter(|t| {
                    !filters
                        || *apps
                            .entry(t.owner)
                            .or_insert_with(|| app_allowed(config, t.owner))
                })
            });
            targets.push((id, target));
        }
    }
    Some(targets)
}

#[cfg(test)]
#[test]
fn classifies_document_and_modal_windows_without_admitting_utility_panels() {
    assert!(eligible(1, 2));
    assert!(eligible((1 << 1) | (1 << 31), 2));
    for tags in [0, 1 << 1, 1 | (1 << 18), 1 | (1 << 39), 1 | (1 << 60)] {
        assert!(!eligible(tags, 2));
    }
    assert!(!eligible(1, 0));
}

pub(super) fn valid_frame(frame: CGRect) -> bool {
    [
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
    ]
    .iter()
    .all(|v| v.is_finite())
        && frame.size.width > 0.
        && frame.size.height > 0.
}
pub fn refresh_stacking(target: &mut Target) -> bool {
    let cid = *G_CONNECTION;
    let mut level = 0;
    if unsafe { SLSGetWindowLevel(cid, target.id, &mut level) } != 0 {
        return false;
    }
    target.level = level;
    target.sublevel = unsafe { SLSGetWindowSubLevel(cid, target.id) };
    true
}

pub fn refresh(mut t: Target, spaces: &Spaces) -> Option<Target> {
    if unsafe { SLSGetWindowBounds(*G_CONNECTION, t.id, &mut t.frame) } != 0 {
        return None;
    }
    if !valid_frame(t.frame) {
        return None;
    }
    let scale = display_scale(t.frame).unwrap_or(0.);
    if scale != t.scale {
        t.scale = scale;
        t.radius = query_ids([t.id]).and_then(|iter| corner_radius(&iter, 0));
    }
    if t.sticky
        && let Some(space) = spaces.for_display(t.frame)
    {
        t.space = space;
    }
    Some(t)
}
// macOS 27 disassembly: (iterator, CFIndex) -> newly created CFArray.
fn corner_radius(iter: &CFType, index: isize) -> Option<f64> {
    type Get = unsafe extern "C" fn(*const CFType, isize) -> *mut CFArray<CFType>;
    static GET: std::sync::OnceLock<Option<Get>> = std::sync::OnceLock::new();
    let get = GET
        .get_or_init(|| unsafe {
            let p = libc::dlsym(
                libc::RTLD_DEFAULT,
                c"SLSWindowIteratorGetResolvedCornerRadii".as_ptr(),
            );
            if p.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut c_void, Get>(p))
            }
        })
        .as_ref()?;
    unsafe {
        let values = CFRetained::from_raw(NonNull::new(get(iter, index))?);
        if !matches!(values.len(), 1 | 4) {
            return None;
        }
        let mut radius: Option<f64> = None;
        for value in values.iter() {
            let n = value.downcast::<CFNumber>().ok()?.as_f64()?;
            if !n.is_finite() || !(0.0..=500.).contains(&n) {
                return None;
            }
            // Standard CALayer supports only a uniform radius.
            if radius.is_some_and(|r| (r - n).abs() > 0.01) {
                return None;
            }
            radius = Some(n);
        }
        radius
    }
}
