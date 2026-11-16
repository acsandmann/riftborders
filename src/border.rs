use crate::skylight::Target;
use crate::{Config, Result};
use cgs::compositor::{CgsWindow, LayerTransaction, WindowSurface, WindowTransaction};
use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_quartz_core::{CALayer, kCACornerCurveContinuous};

pub fn exterior(r: CGRect, width: f64, scale: f64) -> CGRect {
    let x = ((r.origin.x - width) * scale).floor() / scale;
    let y = ((r.origin.y - width) * scale).floor() / scale;
    let right = ((r.origin.x + r.size.width + width) * scale).ceil() / scale;
    let bottom = ((r.origin.y + r.size.height + width) * scale).ceil() / scale;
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
    radius: f64,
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
        layer.setHidden(true);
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
            radius: 10.,
        })
    }
    pub fn id(&self) -> u32 {
        self.window.id()
    }
    pub fn invalidate(&mut self) {
        self.applied = None;
    }
    pub fn update(&mut self, target: Option<Target>, reorder: bool) -> Result<()> {
        let Some(t) = target.filter(|_| self.config.enabled) else {
            if self.visible {
                // Overview compositing can retain the bound CA tree even after
                // the SkyLight window is ordered out. Hide both representations.
                let layers = LayerTransaction::disabled();
                self.layer.setHidden(true);
                drop(layers);
                self.surface.flush();
                self.window.order_out()?;
                self.visible = false;
            }
            return Ok(());
        };
        let width = (self.config.width * t.scale).round().max(1.) / t.scale;
        let expansion = match self.config.placement {
            crate::Placement::Outside => width,
            crate::Placement::Center => width / 2.,
            crate::Placement::Inside => 0.,
        };
        let frame = exterior(t.frame, expansion, t.scale);
        if self.visible && self.applied == Some((t, frame)) && !reorder {
            return Ok(());
        }
        let old = self.applied;
        let radius_changed = old.is_none_or(|(p, _)| p.id != t.id);
        if radius_changed {
            self.radius = self
                .config
                .corner_radius
                .fixed()
                .unwrap_or_else(|| crate::skylight::corner_radius(t.id).unwrap_or(10.));
        }
        let (resize, order) = changes(old, t, frame, reorder || !self.visible);
        if old.is_none_or(|(p, _)| p.space != t.space) {
            self.window.order_out()?;
            crate::skylight::move_to_space(self.window.id(), t.space)?;
        }
        let tx = WindowTransaction::new()?;
        let layer_change =
            (resize || radius_changed || !self.visible).then(LayerTransaction::disabled);
        if !self.visible {
            self.layer.setHidden(false);
        }
        if resize {
            let bounds = CGRect::new(CGPoint::ZERO, frame.size);
            self.layer.setFrame(bounds);
            self.layer.setContentsScale(t.scale);
            self.layer.setBorderWidth(width);
            if old.is_none_or(|(p, _)| p.scale != t.scale) {
                self.surface.set_scale(t.scale)?;
                self.window.set_resolution(t.scale)?;
            }
            tx.set_rounded_frame(&self.window, frame, 0.)?;
            self.surface.set_bounds_in(&tx, bounds);
        } else if old.is_none_or(|(_, r)| r.origin != frame.origin) {
            tx.move_window(&self.window, frame.origin);
        }
        if resize || radius_changed {
            self.layer.setCornerRadius(if self.radius == 0. {
                0.
            } else {
                self.radius + expansion
            });
        }
        drop(layer_change);
        if resize || radius_changed || !self.visible {
            self.surface.flush();
        }
        if old.is_none_or(|(p, _)| p.id != t.id || p.sublevel != t.sublevel) {
            self.window.set_sublevel(t.sublevel.saturating_add(1))?;
        }
        if order {
            if old.is_none_or(|(p, _)| p.level != t.level) {
                self.window.set_level(t.level)?;
            }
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
            sublevel: 0,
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
        let Some(mut target) = crate::skylight::focused(border.id()).and_then(|f| f.target) else {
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
                assert!(
                    border.layer.isHidden(),
                    "ordering out must also hide the CA tree"
                );
                border.update(Some(target), false).unwrap();
                assert!(!border.layer.isHidden(), "showing must restore the CA tree");
            }
        }
        eprintln!(
            "300 resize/move submissions and 30 hide/show cycles: {:?}",
            start.elapsed()
        );
        border.update(None, false).unwrap();
    }
    #[test]
    #[ignore = "requires an unlocked desktop; prints WindowServer backing metadata"]
    fn native_backing_allocation() {
        use objc2_core_foundation::{CFDictionary, CFNumber, CFType};
        use objc2_core_graphics::{
            CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowMemoryUsage,
        };
        fn bytes(id: u32) -> i64 {
            let info =
                CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id).unwrap();
            let typed = unsafe { info.cast_unchecked::<CFType>() };
            let entry = typed.iter().next().unwrap();
            let dictionary = entry.downcast_ref::<CFDictionary>().unwrap();
            unsafe {
                let value = dictionary
                    .value((kCGWindowMemoryUsage as *const objc2_core_foundation::CFString).cast());
                assert!(!value.is_null(), "window memory metadata missing");
                (&*value.cast::<CFType>())
                    .downcast_ref::<CFNumber>()
                    .unwrap()
                    .as_i64()
                    .unwrap()
            }
        }
        let mut border = Border::new(Config::parse("").unwrap()).unwrap();
        border.window.order_above(None).unwrap();
        let tiny = bytes(border.id());
        border.window.order_out().unwrap();
        let target = crate::skylight::focused(border.id())
            .and_then(|f| f.target)
            .expect("focused document required");
        border.update(Some(target), false).unwrap();
        let resized = bytes(border.id());
        let ordered =
            CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0).unwrap();
        let ids: Vec<_> = unsafe { ordered.cast_unchecked::<CFType>() }
            .iter()
            .filter_map(|entry| {
                let dict = entry.downcast_ref::<CFDictionary>()?;
                let value = unsafe {
                    dict.value(
                        (objc2_core_graphics::kCGWindowNumber
                            as *const objc2_core_foundation::CFString)
                            .cast(),
                    )
                };
                unsafe { value.cast::<CFType>().as_ref() }?
                    .downcast_ref::<CFNumber>()?
                    .as_i64()
            })
            .collect();
        let overlay = ids
            .iter()
            .position(|&id| id == border.id() as i64)
            .expect("overlay ordered in");
        let document = ids
            .iter()
            .position(|&id| id == target.id as i64)
            .expect("document ordered in");
        assert_eq!(
            overlay + 1,
            document,
            "overlay must be immediately above its cross-connection target"
        );

        let full = CgsWindow::new_compositor(target.frame, 0.).unwrap();
        full.order_above(None).unwrap();
        let cleared = bytes(full.id());
        full.order_out().unwrap();
        eprintln!(
            "frame={:?}, scale={}, server window-memory metadata: tiny={} resized={} full-clear={} bytes",
            target.frame.size, target.scale, tiny, resized, cleared
        );
        border.update(None, false).unwrap();
    }
}
