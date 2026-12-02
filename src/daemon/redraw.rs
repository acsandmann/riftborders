use super::*;

fn window_style(global: Style, overrides: &HashMap<u32, (i32, Style)>, target: &Target) -> Style {
    overrides
        .get(&target.id)
        .filter(|(owner, _)| *owner == target.owner)
        .map_or(global, |(_, style)| style.resolve(global))
}

impl State {
    fn retire_borders(&mut self) {
        let focus = self.focus.id;
        let needed = |id| {
            self.targets.get(&id).is_some_and(|target| {
                window_style(self.config.style, &self.overrides, target).draws(id == focus)
            })
        };
        // Hand an obsolete overlay to the incoming window before dropping the rest.
        if !self.borders.contains_key(&focus)
            && needed(focus)
            && let Some(id) = self.borders.keys().copied().find(|&id| !needed(id))
        {
            let spare = self.borders.remove(&id).unwrap();
            self.borders.insert(focus, spare);
        }
        self.borders.retain(|&id, _| needed(id));
    }

    pub(super) fn plan_redraw(&mut self, batch: &mut Batch, old_focus: u32, drawable: bool) {
        if batch.has(INVALIDATE) || !self.config.enabled {
            self.borders.clear();
        }
        if !self.config.enabled {
            return;
        }
        if batch.has(RESCAN | FOCUS | MEMBERSHIP) || old_focus != self.focus.id {
            self.retire_borders();
        }

        // A membership observation already read the frame and stacking level.
        for (_, flags) in &mut batch.events {
            if *flags & MEMBERSHIP != 0 {
                *flags = ORDER;
            }
        }
        if old_focus != self.focus.id {
            // The focus event can beat the outgoing window's move event.
            batch.events.extend([(old_focus, GEOMETRY | ORDER), (self.focus.id, ORDER)]);
        } else {
            batch.events.push((self.focus.id, 0));
        }
        if !drawable || batch.has(ORDER | RESCAN | OVERVIEW) {
            let order = batch.dirty & ORDER;
            batch.events.extend(self.targets.keys().map(|&id| (id, order)));
        }
        batch.events.sort_unstable_by_key(|event| event.0);
        batch.events.dedup_by(|next, current| {
            if next.0 != current.0 {
                return false;
            }
            current.1 |= next.1;
            true
        });
    }

    pub(super) fn draw_borders(&mut self, batch: &mut Batch, drawable: bool) {
        if !self.config.enabled {
            return;
        }
        let areas = (drawable && self.config.suppress_maximized)
            .then(work_areas)
            .unwrap_or_default();
        let mut update = border::Update::default();
        for &(id, flags) in &batch.events {
            let Some(target) = self.targets.get_mut(&id) else {
                continue;
            };
            let focused = id == self.focus.id;
            let style = window_style(self.config.style, &self.overrides, target);
            if !style.draws(focused) {
                continue;
            }

            if drawable && flags & GEOMETRY != 0 {
                batch.failed |= !refresh_geometry(target, &self.spaces);
            }
            let visible = drawable
                && self.notifications.tracks(id)
                && target.scale > 0.
                && !self.overview.covers(target.frame)
                && !maximized(target.frame, &areas);
            if !visible && !self.borders.contains_key(&id) {
                continue;
            }

            let desired = visible.then_some((*target, style, focused));
            let reorder = flags & ORDER != 0;
            if let Err(error) =
                self.borders.entry(id).or_default().reconcile(desired, reorder, &mut update)
            {
                eprintln!("riftborders: {error}");
                batch.failed = true;
            }
        }
        update.commit();
    }
}
