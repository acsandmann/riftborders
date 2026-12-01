use super::ffi::*;
use super::{
    TRACE, Target, owned,
    windows::{Spaces, classify, owner_of, query_ids},
};
use std::sync::atomic::Ordering;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> *mut CFType;
    fn AXUIElementCopyAttributeValue(app: &CFType, attr: &CFString, value: *mut *mut CFType)
    -> i32;
    fn AXUIElementSetMessagingTimeout(app: &CFType, seconds: f32) -> i32;
    fn _AXUIElementGetWindow(window: &CFType, id: *mut u32) -> i32;
}

pub fn ax_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

fn ax_window(owner: i32) -> Option<u32> {
    unsafe {
        let mut pid = 0;
        if SLSConnectionGetPID(owner, &mut pid) != 0 {
            return None;
        }
        let app = owned(AXUIElementCreateApplication(pid))?;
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
    if config.exclude_apps.is_empty() && config.blacklist.is_empty() && config.whitelist.is_empty()
    {
        return true;
    }
    let mut pid = 0;
    if unsafe { SLSConnectionGetPID(owner, &mut pid) } != 0 {
        return config.whitelist.is_empty();
    }
    let running = objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
    let bundle = running
        .as_ref()
        .and_then(|app| app.bundleIdentifier())
        .map(|s| s.to_string());
    let name = running
        .as_ref()
        .and_then(|app| app.localizedName())
        .map(|s| s.to_string());
    let mut bytes = [0u8; 256];
    let length = unsafe { libc::proc_name(pid, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    let process =
        (length > 0).then(|| String::from_utf8_lossy(&bytes[..length as usize]).into_owned());
    let matches = |list: &[String]| {
        [&name, &process, &bundle]
            .into_iter()
            .flatten()
            .any(|name| list.contains(name))
    };
    !bundle
        .as_ref()
        .is_some_and(|id| config.exclude_apps.contains(id))
        && !matches(&config.blacklist)
        && (config.whitelist.is_empty() || matches(&config.whitelist))
}

// Keep the focused app subscribed, so an untracked sibling can become key.
pub struct Focus {
    pub id: u32,
    pub owner: i32,
    pub target: Option<Target>,
    pub windows: Vec<u32>,
}
pub fn focused(
    config: &crate::Config,
    visible_spaces: &Spaces,
    previous: Option<Target>,
) -> Option<Focus> {
    unsafe {
        let cid = *G_CONNECTION;
        let mut psn = [0; 2];
        let mut fallback = 0;
        let mut owner = 0;
        if SLPSGetKeyFocusProcess(&mut psn, &mut fallback) != 0 {
            return None;
        }
        if psn == [0, 0] || visible_spaces.visible.is_empty() {
            return Some(Focus {
                id: 0,
                owner: 0,
                target: None,
                windows: Vec::new(),
            });
        }
        if SLSGetConnectionIDForPSN(cid, &psn, &mut owner) != 0 || owner == 0 {
            return None;
        }
        let ax = config.ax_focus.then(|| ax_window(owner)).flatten();
        let spaces: Vec<_> = visible_spaces
            .visible
            .iter()
            .map(|&id| CFNumber::new_i64(id as i64))
            .collect();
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
        let mut windows = Vec::with_capacity(count as usize);
        let mut native = None;
        let mut accessible = None;
        let allowed = owner != cid && app_allowed(config, owner);
        // Select a single candidate before consulting border eligibility.
        for index in 0..count {
            if !SLSWindowIteratorAdvance(&*iter) {
                return None;
            }
            let id = SLSWindowIteratorGetWindowID(&*iter);
            if id == 0 {
                continue;
            }
            windows.push(id);
            if native.is_some() && ax != Some(id) {
                continue;
            }
            let known = previous.filter(|t| t.id == id && t.owner == owner);
            let target = if allowed {
                classify(&iter, index as isize, visible_spaces, Some(owner), known)
            } else {
                Some(None)
            };
            let selected = (id, target);
            native.get_or_insert(selected);
            if ax == Some(id) {
                accessible = Some(selected);
            }
        }
        if let Some(id) = ax.filter(|_| accessible.is_none())
            && owner_of(id) == Some(owner)
        {
            let iter = query_ids([id])?;
            if SLSWindowIteratorAdvance(&*iter) {
                let target = if allowed {
                    classify(
                        &iter,
                        0,
                        visible_spaces,
                        Some(owner),
                        previous.filter(|t| t.id == id && t.owner == owner),
                    )
                } else {
                    Some(None)
                };
                accessible = Some((id, target));
                windows.push(id);
            }
        }
        let (id, target) = accessible.or(native).unwrap_or((0, Some(None)));
        windows.sort_unstable();
        windows.dedup();
        Some(Focus {
            id,
            owner,
            target: target?,
            windows,
        })
    }
}
