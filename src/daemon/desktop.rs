use super::*;

impl State {
    pub(super) fn refresh_desktop(&mut self, batch: &mut Batch, old: u32, drawable: bool) {
        let scope_ok = !batch.has(RESCAN) || self.refresh_spaces();
        batch.failed |= !scope_ok;
        let inactive = self.config.style.draws(false);
        MULTI.store(
            self.config.enabled && (inactive || !self.overrides.is_empty()),
            Ordering::Release,
        );
        self.apply_window_events(batch, inactive, drawable);
        let snapshot = self.update_overview(batch);
        if drawable && scope_ok && !self.spaces.visible.is_empty() {
            self.refresh_inventory(batch, inactive, snapshot.as_deref());
            if batch.has(FOCUS | RESCAN | ORDER) {
                batch.failed |= !self.refresh_focus(old);
                if !batch.has(DEFERRED) {
                    self.schedule(FOCUS);
                }
            }
        }
        if !inactive {
            self.targets
                .retain(|id, _| *id == self.focus.id || self.overrides.contains_key(id));
        }
        if drawable && batch.has(ORDER) {
            for target in self.targets.values_mut() {
                batch.failed |= !refresh_stacking(target);
            }
        }
        if batch.has(RESCAN | FOCUS | MEMBERSHIP) || old != self.focus.id {
            self.subscribe(batch);
        }
    }

    fn refresh_spaces(&mut self) -> bool {
        self.overrides.retain(|&id, (owner, _)| {
            owner_of(id).map_or_else(|| window_exists(id) != Some(false), |actual| actual == *owner)
        });
        let Some(spaces) = visible_spaces() else { return false };
        self.spaces = spaces;
        true
    }

    fn update_overview(&mut self, batch: &mut Batch) -> Option<Vec<u32>> {
        let scan = batch.has(RESCAN) || batch.has(DEFERRED) && batch.has(OVERVIEW);
        let snapshot = scan.then(onscreen_windows).flatten();
        batch.failed |= scan && snapshot.is_none();
        if batch.has(OVERVIEW | RESCAN | MEMBERSHIP) {
            let (changed, pending) = self.overview.update(snapshot.as_deref(), &batch.events);
            if changed {
                batch.dirty |= FOCUS | ORDER;
            }
            if pending && !batch.has(DEFERRED) {
                self.schedule(OVERVIEW);
            }
        }
        snapshot
    }

    fn refresh_inventory(&mut self, batch: &mut Batch, inactive: bool, snapshot: Option<&[u32]>) {
        let full = batch.has(RESCAN) && inactive;
        if batch.has(RESCAN) && !full {
            batch.inspect.extend(self.overrides.keys().copied());
            batch.inspect.sort_unstable();
            batch.inspect.dedup();
        }
        // Full scans replace the inventory. Incremental scans replace only
        // the queried windows. Keep the previous inventory if the query fails.
        let ids = if full {
            let Some(snapshot) = snapshot else { return };
            snapshot
        } else {
            if batch.inspect.is_empty() {
                return;
            }
            &batch.inspect
        };
        let Some(targets) = visible_windows(&self.config, &self.spaces, ids) else {
            batch.failed = true;
            return;
        };
        if full {
            self.targets.clear();
        } else {
            for id in ids {
                self.targets.remove(id);
            }
        }
        self.targets.extend(targets.into_iter().map(|target| (target.id, target)));
    }

    // Destroy/recreate pairs and Mission Control markers consume arrival order.
    fn apply_window_events(&mut self, batch: &mut Batch, inactive: bool, drawable: bool) {
        let old = self.focus.id;
        let full = batch.has(RESCAN) && inactive;
        let global_order = batch.has(ORDER) && drawable;
        for &(id, flags) in &batch.events {
            batch.dirty |= flags & MEMBERSHIP;
            if flags & DESTROYED != 0 {
                self.targets.remove(&id);
                self.overrides.remove(&id);
                if id == old {
                    self.focus.id = 0;
                    batch.dirty |= FOCUS;
                }
                if flags & CREATED == 0 {
                    continue;
                }
            }
            if flags & MEMBERSHIP != 0 {
                if id == old
                    || self.focus.windows.binary_search(&id).is_ok()
                    || flags & CREATED != 0 && owner_of(id) == Some(self.focus.owner)
                {
                    batch.dirty |= FOCUS;
                }
                if !full && (inactive || id == old || self.overrides.contains_key(&id)) {
                    batch.inspect.push(id);
                }
            } else if flags & ORDER != 0 {
                if id != old && self.focus.windows.binary_search(&id).is_ok() {
                    batch.dirty |= FOCUS;
                }
                if !global_order && let Some(target) = self.targets.get_mut(&id) {
                    batch.failed |= !refresh_stacking(target);
                }
            }
        }
    }

    fn refresh_focus(&mut self, previous: u32) -> bool {
        let Some((focus, target)) =
            focused(&self.config, &self.spaces, self.targets.get(&previous).copied())
        else {
            return false;
        };
        if let Some(target) = target {
            self.targets.insert(target.id, target);
        } else {
            self.targets.remove(&focus.id);
        }
        self.focus = focus;
        true
    }

    fn subscribe(&mut self, batch: &mut Batch) {
        let ids = std::iter::once(&self.focus.id)
            .chain(self.targets.keys())
            .chain(&self.focus.windows)
            .chain(self.overrides.keys());
        let focus = self.config.enabled.then_some(self.focus.id);
        batch.failed |= !self.notifications.track(focus, ids.copied(), &mut batch.inspect);
    }
}
