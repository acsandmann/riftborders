use super::*;

impl State {
    pub(super) fn refresh_desktop(&mut self, changes: &mut Changes, drawable: bool) -> u32 {
        let mut retry = 0;
        if changes.any(system::APPEARANCE) {
            system::invalidate_appearance();
            changes.desktop |= RESCAN;
        }
        if changes.any(DISPLAYS_CHANGED) {
            invalidate_displays();
        }
        if changes.any(LOST_LIFECYCLE) {
            // A WID and owner cannot prove identity after a missed close.
            self.overrides.clear();
            self.windows.clear();
            self.focus = Focus::default();
        }
        let rescan = changes.any(RESCAN);
        if rescan {
            if let Some(spaces) = visible_spaces() {
                self.spaces = spaces;
            } else {
                retry |= RESCAN;
            }
            self.overrides.retain(|&id, entry| match owner_of(id) {
                Some(owner) => owner == entry.owner,
                None => window_exists(id) != Some(false),
            });
        }
        let style = self.config.style;
        let inactive = style.draws(style.paint(false));
        let full = rescan && inactive;
        let previous = self.focus.id;
        self.inspect_ids.clear();
        for &WindowChange { id, flags } in &changes.windows {
            let membership = flags & MEMBERSHIP != 0;
            let focused = previous == Some(id);
            if membership {
                changes.desktop |= MEMBERSHIP;
            }
            if flags & DESTROYED != 0 {
                self.windows.remove(&id);
                self.overrides.remove(&id);
                if focused {
                    self.focus.id = None;
                    changes.desktop |= FOCUS;
                }
                if flags & REPLACED == 0 {
                    continue;
                }
            }
            let sibling = || self.focus.siblings.binary_search(&id).is_ok();
            if membership
                && (focused
                    || sibling()
                    || (flags & CREATED != 0
                        && self.focus.owner.is_some()
                        && owner_of(id) == self.focus.owner))
                || flags & ORDER != 0 && !focused && sibling()
            {
                changes.desktop |= FOCUS;
            }
            if !rescan && membership && (inactive || focused || self.overrides.contains_key(&id)) {
                self.inspect_ids.push(id);
            }
        }

        let spaces_ready = retry & RESCAN == 0;
        let overview_scan = rescan || changes.any(DEFERRED) && changes.any(OVERVIEW);
        let snapshot = overview_scan.then(onscreen_windows).flatten();
        if overview_scan && snapshot.is_none() {
            retry |= if rescan { RESCAN } else { OVERVIEW };
        }
        if changes.any(OVERVIEW | RESCAN | MEMBERSHIP) {
            let (changed, pending) = self.overview.update(snapshot.as_deref(), changes);
            if changed {
                changes.desktop |= ORDER | FOCUS;
            }
            if pending {
                retry |= OVERVIEW;
            }
        }

        if drawable && spaces_ready {
            let selection = if changes.any(FOCUS | RESCAN | ORDER) {
                let selection = focused(&self.config, &self.spaces);
                if selection.is_none() {
                    retry |= FOCUS;
                }
                selection
            } else {
                None
            };
            if rescan && !full {
                self.inspect_ids.extend(self.overrides.keys().copied());
                self.inspect_ids.sort_unstable();
            }
            let inventory = snapshot.as_deref().filter(|_| full);
            if inventory.is_none()
                && let Some(id) = self.focus.id
                && selection.as_ref().is_some_and(|selected| selected.focus.id != Some(id))
                && (inactive || self.overrides.contains_key(&id))
                && self.windows.contains_key(&id)
                && !self.inspect_ids.contains(&id)
            {
                // A former focus target needs to pass the inactive visibility check.
                self.inspect_ids.push(id);
            }
            let ids = inventory
                .or_else(|| (!self.inspect_ids.is_empty()).then_some(self.inspect_ids.as_slice()));
            if let Some(ids) = ids {
                let focused_id = selection.as_ref().and_then(|selected| selected.focus.id);
                let ids = ids.iter().copied().filter(|&id| Some(id) != focused_id);
                if let Some(targets) = visible_windows(&self.config, &self.spaces, ids) {
                    self.windows.extend(targets.into_iter().map(|target| {
                        (target.id, Window {
                            target,
                            observed: self.revision,
                        })
                    }));
                    let fresh = |window: &Window| window.observed == self.revision;
                    if inventory.is_some() {
                        self.windows.retain(|_, window| fresh(window));
                    } else {
                        for id in &self.inspect_ids {
                            if self.windows.get(id).is_some_and(|window| !fresh(window)) {
                                self.windows.remove(id);
                            }
                        }
                    }
                } else {
                    retry |= RESCAN;
                }
            }
            if let Some(selection) = selection {
                self.focus = selection.focus;
                if let Some(target) = selection.target {
                    self.observe(target);
                } else if let Some(id) = self.focus.id {
                    self.windows.remove(&id);
                }
            }
        }
        if !inactive {
            self.windows
                .retain(|id, _| Some(*id) == self.focus.id || self.overrides.contains_key(id));
        }

        let enabled = self.config.enabled;
        let inactive = enabled && (inactive || !self.overrides.is_empty());
        if changes.any(RESCAN | FOCUS | MEMBERSHIP | SUBSCRIPTIONS) || previous != self.focus.id {
            let ids = self
                .focus
                .id
                .into_iter()
                .chain(self.windows.keys().copied())
                .chain(self.focus.siblings.iter().copied())
                .chain(self.overrides.keys().copied());
            if !self.notifications.track(
                self.focus.id.filter(|_| enabled),
                inactive,
                ids.filter(|_| enabled),
            ) {
                retry |= SUBSCRIPTIONS;
            }
        }
        retry
    }
}
