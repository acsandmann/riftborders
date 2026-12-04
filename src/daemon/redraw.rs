use super::*;

fn style_for(global: Style, overrides: &HashMap<u32, Override>, target: &Target) -> Style {
    overrides
        .get(&target.id)
        .filter(|entry| entry.owner == target.owner)
        .map_or(global, |entry| entry.style)
}

impl State {
    pub(super) fn draw_borders(
        &mut self,
        changes: &Changes,
        previous: Option<u32>,
        drawable: bool,
    ) -> u32 {
        let focus = self.focus.id;
        if changes.any(RESCAN | FOCUS | MEMBERSHIP) || previous != focus {
            let needed = |id| {
                self.windows.get(&id).is_some_and(|window| {
                    let style = style_for(self.config.style, &self.overrides, &window.target);
                    style.draws(style.paint(Some(id) == focus))
                })
            };
            if let Some(id) = focus.filter(|id| needed(*id) && !self.borders.contains_key(id))
                && let Some((_, spare)) = self.borders.extract_if(|&id, _| !needed(id)).next()
            {
                self.borders.insert(id, spare);
            }
            self.borders.retain(|&id, _| needed(id));
        }
        let areas = (drawable && self.config.suppress_maximized)
            .then(work_areas)
            .unwrap_or_default();
        let mut update = border::Update::default();
        let mut retry = 0;
        let focus_changed = previous != self.focus.id;
        let broad = !drawable || changes.any(ORDER | RESCAN | OVERVIEW | SUBSCRIPTIONS);
        let mut draw = |window: &mut Window, flags: u32, desktop_order: u32| {
            let target = &mut window.target;
            let id = target.id;
            let focused = Some(id) == self.focus.id;
            let style = style_for(self.config.style, &self.overrides, target);
            let paint = style.paint(focused);
            if !style.draws(paint) {
                return;
            }

            if drawable
                && window.observed != self.revision
                && !refresh_target(
                    target,
                    &self.spaces,
                    flags | desktop_order,
                    style.radius.is_none() && flags & (RESIZED | ORDER) != 0,
                )
            {
                retry |= RESCAN;
            }
            let visible = drawable
                && self.notifications.tracks(id)
                && target.scale > 0.
                && !self.overview.covers(target.frame)
                && !maximized(target.frame, &areas);
            let reorder = (flags | desktop_order) & (ORDER | MEMBERSHIP) != 0;
            let result = if visible {
                match self.borders.entry(id) {
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        entry.get_mut().show(*target, style, paint, reorder, &mut update)
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        border::Border::new(&mut update).and_then(|native| {
                            entry.insert(native).show(*target, style, paint, reorder, &mut update)
                        })
                    }
                }
            } else {
                self.borders.get_mut(&id).map_or(Ok(()), |native| native.hide(&mut update))
            };
            if let Err(error) = result {
                eprintln!("riftborders: {error}");
                self.borders.remove(&id);
                retry |= RESCAN;
            }
        };
        let focus_flags = |id| {
            if focus_changed && previous == Some(id) {
                GEOMETRY | ORDER
            } else if focus_changed && self.focus.id == Some(id) {
                ORDER
            } else {
                0
            }
        };
        if broad {
            let order = changes.desktop & ORDER;
            for (&id, target) in &mut self.windows {
                draw(target, changes.window_flags(id) | focus_flags(id), order);
            }
        } else {
            let extra = self
                .focus
                .id
                .into_iter()
                .chain(previous.filter(|_| focus_changed))
                .filter(|id| changes.desktop != 0 && changes.window_flags(*id) == 0);
            let pending = changes.windows.iter().map(|event| (event.id, event.flags));
            for (id, flags) in pending.chain(extra.map(|id| (id, 0))) {
                if let Some(target) = self.windows.get_mut(&id) {
                    draw(target, flags | focus_flags(id), 0);
                }
            }
        }
        update.commit();
        retry
    }
}
