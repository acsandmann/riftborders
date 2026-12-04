use super::ffi::*;
use super::windows::{Geometry, Spaces, Window, owner_of, query_ids, visit_windows};
use super::{Target, connection_pid};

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
    let matches = |list: &[String]| {
        [name.as_ref(), bundle.as_ref()]
            .into_iter()
            .flatten()
            .any(|name| list.contains(name))
    };
    if matches(&config.blacklist) {
        return false;
    }
    let named = config.whitelist.is_empty() || matches(&config.whitelist);
    if named && config.blacklist.is_empty() {
        return true;
    }
    let mut bytes = [0; 256];
    let process = super::process_name(pid, &mut bytes).map(String::from_utf8_lossy);
    let matches_process = |list: &[String]| {
        process.as_deref().is_some_and(|name| list.iter().any(|item| item == name))
    };
    !matches_process(&config.blacklist) && (named || matches_process(&config.whitelist))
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
        if psn == [0, 0] || visible_spaces.ids().next().is_none() {
            return Some(FocusObservation::default());
        }
        let owner =
            read(|owner| SLSGetConnectionIDForPSN(cid, &psn, owner)).filter(|owner| *owner != 0)?;
        if super::is_daemon_connection(owner) {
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
        let mut focus = Focus {
            owner: Some(owner),
            ..Focus::default()
        };
        let mut selection = None;
        let allowed = app_allowed(config, owner);
        let observe = |window: &Window, geometry: Result<Option<Geometry>, ()>| match geometry {
            Ok(Some(geometry)) if allowed => window.target(visible_spaces, owner, geometry),
            Err(error) if allowed => Err(error),
            _ => Ok(None),
        };
        let geometry = |window: &Window, candidate| {
            if candidate {
                window.visible_geometry()
            } else {
                Ok(None)
            }
        };
        visit_windows(&iter, |window| {
            let candidate = window.is_candidate();
            if candidate {
                focus.siblings.push(window.id);
            }
            let is_ax = ax == Some(window.id);
            if is_ax || candidate && selection.is_none() {
                let bounds = geometry(&window, candidate);
                // Failed observations retain the previous focus. AX can also select ineligible windows.
                if is_ax || !matches!(bounds, Ok(None)) {
                    selection = Some((window.id, observe(&window, bounds)));
                }
            }
            Some(())
        })?;
        if let Some(id) = ax.filter(|id| selection.as_ref().is_none_or(|(wid, _)| wid != id))
            && owner_of(id)? == owner
        {
            visit_windows(&*query_ids([id])?, |window| {
                if window.id == id {
                    let target =
                        observe(&window, geometry(&window, allowed && window.is_candidate()));
                    selection = Some((id, target));
                }
                Some(())
            })?;
        }
        let mut target = None;
        if let Some((id, result)) = selection {
            target = result.ok()?;
            focus.id = Some(id);
            focus.siblings.push(id);
        }
        focus.siblings.sort_unstable();
        focus.siblings.dedup();
        Some(FocusObservation { focus, target })
    }
}
