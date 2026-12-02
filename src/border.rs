mod layers;
mod slices;

use cgs::compositor::{LayerTransaction, WindowTransaction};
use layers::Layers;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use crate::Result;
use crate::config::{Paint, Placement, Style};
use crate::skylight::{self, Target};

fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

fn inset(r: CGRect, distance: f64) -> CGRect {
    rect(
        r.origin.x + distance,
        r.origin.y + distance,
        r.size.width - 2. * distance,
        r.size.height - 2. * distance,
    )
}

fn exterior(r: CGRect, width: f64, scale: f64) -> CGRect {
    let x = ((r.origin.x - width) * scale).floor() / scale;
    let y = ((r.origin.y - width) * scale).floor() / scale;
    let right = ((r.origin.x + r.size.width + width) * scale).ceil() / scale;
    let bottom = ((r.origin.y + r.size.height + width) * scale).ceil() / scale;
    rect(x, y, right - x, bottom - y)
}

fn local(frame: CGRect, target: CGRect) -> CGRect {
    rect(
        target.origin.x - frame.origin.x,
        frame.origin.y + frame.size.height - target.origin.y - target.size.height,
        target.size.width,
        target.size.height,
    )
}

#[derive(Clone, Copy, PartialEq)]
struct Look {
    paint: Paint,
    background: u32,
    below: bool,
    width: f64,
    radius: f64,
    target_radius: f64,
}

impl Look {
    fn for_window(target: Target, style: Style, focused: bool) -> (Self, CGRect) {
        let paint = style.paint(focused);
        let width = (style.width() * target.scale).round().max(1.) / target.scale;
        let expansion = match (style.below(), style.placement()) {
            (true, _) | (_, Placement::Outside) => width,
            (_, Placement::Center) => width / 2.,
            (_, Placement::Inside) => 0.,
        };
        let t = target.frame;
        let outline = inset(t, -expansion);
        let half = t.size.width.min(t.size.height) / 2.;
        let target_radius = style.radius().or(target.radius).unwrap_or(10.).min(half);
        // Continuous-corner approximation shared by cached and vector paths.
        let extent = (target_radius * 1.5).min(half);
        let radius = if extent == 0. { 0. } else { extent + expansion };
        let look = Look {
            paint,
            background: if style.below() { style.background() } else { 0 },
            below: style.below(),
            width,
            radius,
            target_radius,
        };
        (look, outline)
    }
}

#[derive(Clone, Copy)]
struct Applied {
    target: Target,
    look: Look,
    frame: CGRect,
    ring: CGRect,
}

#[derive(Default)]
pub struct Border {
    layers: Option<Layers>,
    applied: Option<Applied>,
}

#[derive(Default)]
pub struct Update {
    windows: Option<WindowTransaction>,
    layers: Option<LayerTransaction>,
}

impl Update {
    fn layers(&mut self) {
        self.layers
            .get_or_insert_with(|| LayerTransaction::disabled().flush_on_commit());
    }

    fn windows(&mut self) -> Result<&WindowTransaction> {
        if self.windows.is_none() {
            self.windows = Some(WindowTransaction::new()?);
        }
        Ok(self.windows.as_ref().unwrap())
    }

    pub fn commit(self) {
        drop(self.layers);
        if let Some(windows) = self.windows {
            windows.commit();
        }
    }
}

impl Border {
    pub fn reconcile(
        &mut self,
        desired: Option<(Target, Style, bool)>,
        reorder: bool,
        update: &mut Update,
    ) -> Result<()> {
        let result = match desired {
            Some((target, style, focused)) => self.show(target, style, focused, reorder, update),
            None if self.applied.take().is_some() => {
                self.layers.as_ref().map_or(Ok(()), |layers| {
                    update.layers();
                    layers.hide()
                })
            }
            None => Ok(()),
        };
        if result.is_err() {
            *self = Self::default();
        }
        result
    }

    fn show(
        &mut self,
        mut target: Target,
        style: Style,
        focused: bool,
        reorder: bool,
        update: &mut Update,
    ) -> Result<()> {
        if !style.hidpi() {
            target.scale = 1.;
        }
        let (look, outline) = Look::for_window(target, style, focused);
        let old = self.applied;
        if old.is_some_and(|p| p.target == target && p.look == look) {
            if reorder {
                // Restore stacking without opening a geometry transaction.
                let window = &self.layers.as_ref().unwrap().window;
                if look.below {
                    window.order_below(Some(target.id))?;
                } else {
                    window.order_above(Some(target.id))?;
                }
            }
            return Ok(());
        }

        let frame = exterior(outline, look.paint.padding(), target.scale);
        let size_changed = old.is_none_or(|p| p.frame.size != frame.size);
        let scale_changed = old.is_none_or(|p| p.target.scale != target.scale);
        let space_changed =
            old.is_none_or(|p| (p.target.space, p.target.sticky) != (target.space, target.sticky));
        let appearance =
            old.is_none_or(|p| (p.look.paint, p.look.background) != (look.paint, look.background));
        let ring = local(frame, outline);
        let layer_changes = size_changed
            || scale_changed
            || space_changed
            || old.is_none_or(|p| p.look != look || p.ring != ring);
        if layer_changes {
            update.layers();
        }

        self.applied = None;
        let layers = match &mut self.layers {
            Some(layers) => layers,
            slot => slot.insert(Layers::new()?),
        };
        if space_changed && old.is_some() {
            layers.hide()?;
        }
        let window = &layers.window;
        if space_changed {
            const STICKY: u64 = 1 << 11;
            if !target.sticky && old.is_none_or(|p| p.target.sticky) {
                window.clear_tags(STICKY)?;
            }
            skylight::move_to_space(window.id(), target.space)?;
            if target.sticky {
                window.set_tags(STICKY)?;
            }
        }
        let stack_key = |t: Target, below| (t.id, t.owner, t.level, t.sublevel, below);
        let stack_changed =
            old.is_none_or(|p| stack_key(p.target, p.look.below) != stack_key(target, look.below));
        if stack_changed {
            window.set_level(target.level)?;
            window.set_sublevel(target.sublevel)?;
        }
        if scale_changed {
            layers.set_scale(target.scale)?;
        }
        if appearance {
            layers.paint(look.paint, look.background);
        }
        if layer_changes {
            layers.root.setFrame(CGRect::new(CGPoint::ZERO, frame.size));
            layers.layout(ring, frame, target, look);
            layers.root.setHidden(false);
        }

        let window = &layers.window;
        let moved = old.is_none_or(|p| p.frame.origin != frame.origin);
        let order = stack_changed || reorder || space_changed;
        let fast_moved =
            moved && !layer_changes && !order && skylight::move_overlay(window.id(), frame.origin);
        if !fast_moved && (size_changed || moved || order) {
            let tx = update.windows()?;
            if size_changed {
                tx.set_rounded_frame(window, frame, 0.)?;
                layers.surface.set_bounds_in(tx, CGRect::new(CGPoint::ZERO, frame.size));
            } else if moved {
                tx.move_window(window, frame.origin);
            }
            if order {
                tx.order_relative(window, target.id, look.below);
            }
        }
        self.applied = Some(Applied { target, look, frame, ring });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exterior_never_encroaches_on_content() {
        for scale in [1., 2.] {
            let r = CGRect::new(CGPoint::new(-10.25, 5.25), CGSize::new(100.5, 200.5));
            let o = exterior(r, 3., scale);
            assert!(o.origin.x + 3. <= r.origin.x);
            assert!(o.origin.y + 3. <= r.origin.y);
            assert!(o.origin.x + o.size.width - 3. >= r.origin.x + r.size.width);
            assert_eq!(o.size.width * scale, (o.size.width * scale).round());
        }
    }
}
