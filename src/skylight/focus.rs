use std::sync::atomic::Ordering;

use super::ffi::*;
use super::windows::{Spaces, candidate, classify, owner_of, plausible, query_ids};
use super::{TRACE, Target, connection_pid, owned};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> *mut CFType;
    fn AXUIElementCopyAttributeValue(app: &CFType, attr: &CFString, value: *mut *mut CFType)
    -> i32;
    fn AXUIElementSetMessagingTimeout(app: &CFType, seconds: f32) -> i32;
    fn _AXUIElementGetWindow(window: &CFType, id: *mut u32) -> i32;
}

pub fn ax_trusted() -> bool { unsafe { AXIsProcessTrusted() } }

fn ax_window(owner: i32) -> Option<u32> {
    unsafe {
        let app = owned(AXUIElementCreateApplication(connection_pid(owner)?))?;
        if AXUIElementSetMessagingTimeout(&app, 0.025) != 0 {
            return None;
        }
        let mut value = std::ptr::null_mut();
        if AXUIElementCopyAttributeValue(
            &app,
            &CFString::from_static_str("AXFocusedWindow"),
            &mut value,
        ) != 0
        {
            return None;
        }
        let value = owned(value)?;
        let mut id = 0;
        (_AXUIElementGetWindow(&value, &mut id) == 0).then_some(id)
    }
}

pub(super) fn app_allowed(config: &crate::Config, owner: i32) -> bool {
    if !config.filters_apps() {
        return true;
    }
    let Some(pid) = connection_pid(owner) else {
        return config.whitelist.is_empty();
    };
    let running = objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
    let bundle = running.as_ref().and_then(|app| app.bundleIdentifier()).map(|s| s.to_string());
    if bundle.as_ref().is_some_and(|id| config.exclude_apps.contains(id)) {
        return false;
    }
    if config.blacklist.is_empty() && config.whitelist.is_empty() {
        return true;
    }
    let name = running.as_ref().and_then(|app| app.localizedName()).map(|s| s.to_string());
    let mut bytes = [0u8; 256];
    let process = super::process_name(pid, &mut bytes).map(String::from_utf8_lossy);
    let matches = |list: &[String]| {
        [name.as_deref(), process.as_deref(), bundle.as_deref()]
            .into_iter()
            .flatten()
            .any(|name| list.iter().any(|item| item == name))
    };
    !matches(&config.blacklist) && (config.whitelist.is_empty() || matches(&config.whitelist))
}

// Keep the focused app subscribed, so an untracked sibling can become key.
#[derive(Default)]
pub struct Focus {
    pub id: u32,
    pub owner: i32,
    pub windows: Vec<u32>,
}
pub fn focused(
    config: &crate::Config,
    visible_spaces: &Spaces,
    previous: Option<Target>,
) -> Option<(Focus, Option<Target>)> {
    unsafe {
        let cid = *G_CONNECTION;
        let mut psn = [0; 2];
        let mut fallback = 0;
        let mut owner = 0;
        if SLPSGetKeyFocusProcess(&mut psn, &mut fallback) != 0 {
            return None;
        }
        if psn == [0, 0] || visible_spaces.visible.is_empty() {
            return Some((Focus::default(), None));
        }
        if SLSGetConnectionIDForPSN(cid, &psn, &mut owner) != 0 || owner == 0 {
            return None;
        }
        if super::own_connection(owner) {
            return Some((Focus::default(), None));
        }
        let ax = config.ax_focus.then(|| ax_window(owner)).flatten().filter(|&id| id != 0);
        let spaces: Vec<_> =
            visible_spaces.visible.iter().map(|&id| CFNumber::new_i64(id as i64)).collect();
        let spaces = CFArray::from_retained_objects(&spaces);
        let owner_value = CFNumber::new_i32(owner);
        let options = CFNumber::new_i32(2);
        let values: [&CFType; 3] = [
            (*owner_value).as_ref(),
            (*spaces).as_ref(),
            (*options).as_ref(),
        ];
        let dictionary = CFDictionary::from_slices(
            &[
                SLSWindowQueryKeyOwner,
                SLSWindowQueryKeySpaces,
                SLSWindowQueryKeyWorkspaceWindowListOptions,
            ],
            &values,
        );
        let query = owned(SLSWindowQueryCreate(
            (&*dictionary as *const CFDictionary<CFString, CFType>).cast(),
        ))?;
        let result = owned(SLSWindowQueryRun(cid, &*query, 2))?;
        let iter = owned(SLSWindowQueryResultCopyWindows(&*result))?;
        let count = SLSWindowIteratorGetCount(&*iter);
        if TRACE.load(Ordering::Relaxed) {
            eprintln!("focus owner={owner} count={count}");
        }
        if count < 0 {
            return None;
        }
        let mut windows = Vec::new();
        let mut selected = None;
        let allowed = app_allowed(config, owner);
        for index in 0..count {
            if !SLSWindowIteratorAdvance(&*iter) {
                return None;
            }
            let id = SLSWindowIteratorGetWindowID(&*iter);
            if id == 0 {
                continue;
            }
            let plausible = plausible(&iter, id);
            if plausible {
                windows.push(id);
            }
            let is_ax = ax == Some(id);
            if !is_ax && selected.is_some() {
                continue;
            }
            let real = candidate(&iter, id, plausible);
            if TRACE.load(Ordering::Relaxed) {
                eprintln!(
                    "focus wid={id} tags={:#x} attrs={:#x} level={} candidate={:?}",
                    SLSWindowIteratorGetTags(&*iter),
                    SLSWindowIteratorGetAttributes(&*iter),
                    SLSWindowIteratorGetLevel(&*iter),
                    real.map(|geometry| geometry.is_some())
                );
            }
            // A valid AX identity is authoritative even if it is ineligible.
            if !is_ax && matches!(real, Some(None)) {
                continue;
            }
            let target = if allowed {
                classify(
                    &iter,
                    index as isize,
                    visible_spaces,
                    Some(owner),
                    previous,
                    real,
                )
            } else {
                Some(None)
            };
            selected = Some((id, target));
        }
        if let Some(id) = ax.filter(|id| selected.is_none_or(|(wid, _)| wid != *id))
            && owner_of(id) == Some(owner)
            && let Some(iter) = query_ids([id])
            && SLSWindowIteratorAdvance(&*iter)
            && SLSWindowIteratorGetWindowID(&*iter) == id
        {
            let target = if allowed {
                let geometry = candidate(&iter, id, plausible(&iter, id));
                classify(&iter, 0, visible_spaces, Some(owner), previous, geometry)
            } else {
                Some(None)
            };
            selected = Some((id, target));
        }
        let (id, target) = selected.unwrap_or((0, Some(None)));
        if id != 0 {
            windows.push(id);
        }
        windows.sort_unstable();
        windows.dedup();
        Some((Focus { id, owner, windows }, target?))
    }
}
