use crate::skylight::Target;
use crate::{Config, Result};
use cgs::compositor::{CgsWindow, LayerTransaction, WindowSurface, WindowTransaction};
use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_quartz_core::{CALayer, kCACornerCurveContinuous};

pub fn exterior(r: CGRect, width: f64, scale: f64) -> CGRect {
    let x = (r.origin.x * scale).floor() / scale - width;
    let y = (r.origin.y * scale).floor() / scale - width;
    let right = ((r.origin.x + r.size.width) * scale).ceil() / scale + width;
    let bottom = ((r.origin.y + r.size.height) * scale).ceil() / scale + width;
    CGRect::new(CGPoint::new(x, y), CGSize::new(right - x, bottom - y))
}

fn changes(
    old: Option<(Target, CGRect)>,
    target: Target,
    frame: CGRect,
    reorder: bool,
) -> (bool, bool) {
    (
        old.is_none_or(|(p, r)| r.size != frame.size || p.scale != target.scale),
        reorder
            || old.is_none_or(|(p, _)| {
                p.id != target.id || p.level != target.level || p.space != target.space
            }),
    )
}

pub struct Border {
    // Surface must detach before the window is released.
    surface: WindowSurface,
    layer: Retained<CALayer>,
    window: CgsWindow,
    applied: Option<(Target, CGRect)>,
    config: Config,
    visible: bool,
}
impl Border {
    pub fn new(config: Config) -> Result<Self> {
        let rect = CGRect::new(CGPoint::ZERO, CGSize::new(1., 1.));
        let window = CgsWindow::new_compositor(rect, 0.)?;
        window.disable_shadow();
        let layer = CALayer::new();
        let tx = LayerTransaction::disabled();
        layer.setFrame(rect);
        layer.setOpaque(false);
        layer.setBackgroundColor(None);
        layer.setBorderColor(Some(&CGColor::new_generic_rgb(
            config.rgba[0],
            config.rgba[1],
            config.rgba[2],
            config.rgba[3],
        )));
        unsafe {
            layer.setCornerCurve(kCACornerCurveContinuous);
        }
        drop(tx);
        let surface = WindowSurface::new_scaled(window.id(), rect, &layer, 1.)?;
        Ok(Self {
            surface,
            layer,
            window,
            applied: None,
            config,
            visible: false,
        })
    }
    pub fn id(&self) -> u32 {
        self.window.id()
    }
    pub fn invalidate(&mut self) {
        self.applied = None;
    }
    pub fn update(&mut self, target: Option<Target>, reorder: bool) -> Result<()> {
        let Some(t) = target else {
            if self.visible {
                self.window.order_out()?;
                self.visible = false;
            }
            return Ok(());
        };
        let width = (self.config.width * t.scale).round().max(1.) / t.scale;
        let frame = exterior(t.frame, width, t.scale);
        if self.visible && self.applied == Some((t, frame)) && !reorder {
            return Ok(());
        }
        let old = self.applied;
        let (resize, order) = changes(old, t, frame, reorder || !self.visible);
        if old.is_none_or(|(p, _)| p.space != t.space) {
            self.window.order_out()?;
            crate::skylight::move_to_space(self.window.id(), t.space)?;
        }
        let tx = WindowTransaction::new()?;
        if resize {
            let bounds = CGRect::new(CGPoint::ZERO, frame.size);
            let layers = LayerTransaction::disabled();
            self.layer.setFrame(bounds);
            self.layer.setContentsScale(t.scale);
            self.layer.setBorderWidth(width);
            self.layer
                .setCornerRadius(self.config.corner_radius + width);
            self.surface.set_scale(t.scale)?;
            self.window.set_resolution(t.scale)?;
            tx.set_rounded_frame(&self.window, frame, 0.)?;
            self.surface.set_bounds_in(&tx, bounds);
            drop(layers);
            self.surface.flush();
        } else if old.is_none_or(|(_, r)| r.origin != frame.origin) {
            tx.move_window(&self.window, frame.origin);
        }
        if order {
            self.window.set_level(t.level)?;
            tx.order_above(&self.window, &CgsWindow::from_existing(t.id));
        }
        tx.commit();
        self.applied = Some((t, frame));
        self.visible = true;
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

    #[test]
    fn movement_preserves_size_and_order_but_focus_and_scale_do_not() {
        let frame = CGRect::new(CGPoint::ZERO, CGSize::new(400., 300.));
        let t = Target {
            id: 42,
            space: 1,
            frame,
            scale: 2.,
            level: 0,
        };
        let old = Some((t, frame));
        let moved = CGRect::new(CGPoint::new(10., 20.), frame.size);
        assert_eq!(changes(old, t, moved, false), (false, false));
        assert_eq!(
            changes(old, Target { id: 43, ..t }, frame, false),
            (false, true)
        );
        assert_eq!(
            changes(old, Target { scale: 1., ..t }, frame, false),
            (true, false)
        );
        assert_eq!(changes(old, t, frame, true), (false, true));
        assert_eq!(changes(None, t, frame, false), (true, true));
    }
    // Explicitly opt in: this briefly displays and moves a border on the desktop.
    #[test]
    #[ignore = "requires an unlocked macOS desktop"]
    fn native_resize_and_visibility_churn() {
        let config = Config::parse("").unwrap();
        let mut border = Border::new(config).unwrap();
        let Some(mut target) = crate::skylight::focused(border.id()) else {
            panic!("requires a focused normal document window")
        };
        let start = std::time::Instant::now();
        let original = target.frame;
        for i in 0..300 {
            target.frame.origin.x = original.origin.x + (i % 20) as f64;
            target.frame.size.width = original.size.width - (i % 50) as f64;
            border.update(Some(target), false).unwrap();
            if i % 10 == 0 {
                border.update(None, false).unwrap();
                border.update(Some(target), false).unwrap();
            }
        }
        eprintln!(
            "300 resize/move submissions and 30 hide/show cycles: {:?}",
            start.elapsed()
        );
        border.update(None, false).unwrap();
    }
}
