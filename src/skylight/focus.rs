use std::sync::atomic::Ordering;

use super::ffi::*;
use super::windows::{Spaces, Window, owner_of, query_ids, visit_windows};
use super::{TRACE, Target, connection_pid};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> Owned;
    fn AXUIElementCopyAttributeValue(app: &CFType, attr: &CFString, value: &mut Owned) -> i32;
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
        let mut value = None;
        if AXUIElementCopyAttributeValue(
            &app,
            &CFString::from_static_str("AXFocusedWindow"),
            &mut value,
        ) != 0
        {
            return None;
        }
        let value = value?;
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
        let keys = [
            SLSWindowQueryKeyOwner,
            SLSWindowQueryKeySpaces,
            SLSWindowQueryKeyWorkspaceWindowListOptions,
        ];
        let values: [&CFType; 3] = [&*CFNumber::new_i32(owner), &*spaces, &*CFNumber::new_i32(2)];
        let query = SLSWindowQueryCreate(&CFDictionary::from_slices(&keys, &values))?;
        let result = SLSWindowQueryRun(cid, &query, 2)?;
        let iter = SLSWindowQueryResultCopyWindows(&*result)?;
        let trace = TRACE.load(Ordering::Relaxed);
        if trace {
            let count = SLSWindowIteratorGetCount(&*iter);
            eprintln!("focus owner={owner} count={count}");
        }
        let mut windows = Vec::new();
        let mut selected = None;
        let allowed = app_allowed(config, owner);
        let select = |window: &Window, geometry| {
            let target = if allowed {
                window.target(visible_spaces, Some(owner), previous, geometry)
            } else {
                Some(None)
            };
            (window.id, target)
        };
        visit_windows(&iter, |window| {
            if window.id == 0 {
                return Some(());
            }
            let plausible = window.plausible();
            if plausible {
                windows.push(window.id);
            }

            // AX wins even if its window is ineligible. Otherwise use the
            // first visible candidate in WindowServer stacking order.
            let is_ax = ax == Some(window.id);
            if is_ax || selected.is_none() {
                let geometry = window.geometry(plausible);
                if trace {
                    window.trace_candidate(geometry.as_ref().map(Option::is_some));
                }
                if is_ax || !matches!(geometry, Some(None)) {
                    selected = Some(select(&window, geometry));
                }
            }
            Some(())
        })?;
        if let Some(id) = ax.filter(|id| selected.is_none_or(|(wid, _)| wid != *id))
            && owner_of(id) == Some(owner)
            && let Some(iter) = query_ids([id])
        {
            visit_windows(&iter, |window| {
                if window.id == id {
                    selected = Some(select(&window, window.geometry(window.plausible())));
                }
                Some(())
            });
        }
        let (id, target) = selected.unwrap_or((0, Some(None)));
        if id != 0 {
            windows.push(id);
        }
        windows.sort_unstable();
        windows.dedup();
        let target = target?;
        if trace {
            eprintln!("focus id={id} target={target:?}");
        }
        Some((Focus { id, owner, windows }, target))
    }
}
