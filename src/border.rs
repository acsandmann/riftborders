mod layers;
mod native;
mod slices;

use crate::Result;
use crate::config::{Paint, Placement, Style};
use crate::skylight::{self, Target};
use cgs::compositor::{CgsWindow, LayerTransaction, WindowTransaction};
use layers::Layers;
pub use native::supported;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

fn exterior(r: CGRect, width: f64, scale: f64) -> CGRect {
    let x = ((r.origin.x - width) * scale).floor() / scale;
    let y = ((r.origin.y - width) * scale).floor() / scale;
    let right = ((r.origin.x + r.size.width + width) * scale).ceil() / scale;
    let bottom = ((r.origin.y + r.size.height + width) * scale).ceil() / scale;
    rect(x, y, right - x, bottom - y)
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

#[derive(Clone, Copy)]
struct Applied {
    target: Target,
    look: Look,
    frame: CGRect,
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
        let result = if let Some((target, style, focused)) = desired {
            self.show(target, style, focused, reorder, update)
        } else {
            self.hide(update)
        };
        if result.is_err() {
            *self = Self::default();
        }
        result
    }

    fn hide(&mut self, update: &mut Update) -> Result<()> {
        if self.applied.take().is_some()
            && let Some(layers) = &self.layers
        {
            update.layers();
            layers.hide()?;
        }
        Ok(())
    }

    fn show(
        &mut self,
        mut target: Target,
        style: Style,
        focused: bool,
        reorder: bool,
        update: &mut Update,
    ) -> Result<()> {
        let target_radius = style.corner_radius.fixed().or(target.radius).unwrap_or(10.);
        if !style.hidpi {
            target.scale = 1.;
        }
        let paint = style.paint(focused);
        let width = (style.width * target.scale).round().max(1.) / target.scale;
        let expansion = match style.placement {
            Placement::Outside => width,
            Placement::Center => width / 2.,
            Placement::Inside => 0.,
        };
        let outline = exterior(target.frame, expansion, target.scale);
        let radius = if target_radius == 0. {
            0.
        } else {
            (target_radius + expansion).min(outline.size.width.min(outline.size.height) / 2.)
        };
        let look = Look {
            paint,
            background: if style.below { style.background } else { 0 },
            below: style.below,
            width,
            radius,
            target_radius,
        };
        let old = self.applied;
        if old.is_some_and(|p| p.target == target && p.look == look) && !reorder {
            return Ok(());
        }

        let glow = if matches!(paint, Paint::Glow(_)) {
            24.
        } else {
            0.
        };
        let frame = exterior(outline, glow, target.scale);
        let size_changed = old.is_none_or(|p| p.frame.size != frame.size);
        let scale_changed = old.is_none_or(|p| p.target.scale != target.scale);
        let space_changed =
            old.is_none_or(|p| p.target.space != target.space || p.target.sticky != target.sticky);
        let appearance =
            old.is_none_or(|p| p.look.paint != paint || p.look.background != look.background);
        let layer_changes = size_changed
            || scale_changed
            || space_changed
            || old.is_none_or(|p| {
                p.look != look
                    || p.target.frame.size != target.frame.size
                    || (look.background >> 24 != 0
                        && (p.target.frame.origin.x - p.frame.origin.x
                            != target.frame.origin.x - frame.origin.x
                            || p.target.frame.origin.y - p.frame.origin.y
                                != target.frame.origin.y - frame.origin.y))
            });
        if layer_changes {
            update.layers();
        }

        self.applied = None;
        if self.layers.is_none() {
            self.layers = Some(Layers::new()?);
        }
        let layers = self.layers.as_mut().unwrap();
        if space_changed && old.is_some() {
            layers.hide()?;
        }
        let window = &layers.native.window;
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
        let stack_changed = old.is_none_or(|p| {
            p.target.id != target.id
                || p.target.level != target.level
                || p.target.sublevel != target.sublevel
                || p.look.below != look.below
        });
        if stack_changed {
            window.set_level(target.level)?;
            let sublevel = if look.below {
                target.sublevel
            } else {
                target.sublevel.saturating_add(1)
            };
            window.set_sublevel(sublevel)?;
        }
        if scale_changed {
            layers.set_scale(target.scale)?;
        }
        if appearance {
            layers.paint(paint, look.background);
        }
        if layer_changes {
            layers.root.setFrame(CGRect::new(CGPoint::ZERO, frame.size));
            let ring = rect(glow, glow, outline.size.width, outline.size.height);
            layers.layout(ring, frame, target, look);
            layers.root.setHidden(false);
        }

        let window = &layers.native.window;
        let moved = old.is_none_or(|p| p.frame.origin != frame.origin);
        let order = stack_changed || reorder || space_changed;
        if order && look.below {
            window.order_below(Some(target.id))?;
        }
        if size_changed || moved || (order && !look.below) {
            let tx = update.windows()?;
            if size_changed {
                tx.set_rounded_frame(window, frame, 0.)?;
            } else if moved {
                tx.move_window(window, frame.origin);
            }
            if order && !look.below {
                tx.order_above(window, &CgsWindow::from_existing(target.id));
            }
        }
        self.applied = Some(Applied {
            target,
            look,
            frame,
        });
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
