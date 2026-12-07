mod slices;

use cgs::compositor::{CgsWindow, LayerTransaction, WindowSurface, WindowTransaction};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_foundation::NSArray;
use objc2_quartz_core::{
    CAGradientLayer, CALayer, CAShapeLayer, kCACornerCurveContinuous, kCAFillRuleEvenOdd,
};
use slices::{CORNER_EXTENT_PER_RADIUS, Stroke, TextureKey};

use crate::Result;
use crate::config::{Placement, RenderPaint, Style};
use crate::skylight::{self, OverlayRegistration, STICKY, Target};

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

fn exterior(r: CGRect, width: f64) -> CGRect {
    let x = (r.origin.x - width).floor();
    let y = (r.origin.y - width).floor();
    let right = (r.origin.x + r.size.width + width).ceil();
    let bottom = (r.origin.y + r.size.height + width).ceil();
    rect(x, y, right - x, bottom - y)
}

fn layer_coordinates(frame: CGRect, target: CGRect) -> CGRect {
    let x = target.origin.x - frame.origin.x;
    let y = frame.origin.y + frame.size.height - target.origin.y - target.size.height;
    CGRect::new(CGPoint::new(x, y), target.size)
}

#[derive(Clone, Copy, PartialEq)]
struct BorderAppearance {
    paint: RenderPaint,
    background: u32,
    below: bool,
    width: f64,
    corner_extent: f64,
    fill_radius: f64,
}

impl BorderAppearance {
    fn layout(target: Target, style: Style, paint: RenderPaint) -> (Self, CGRect) {
        let width = (style.width * target.scale).round().max(1.) / target.scale;
        let expansion = match (style.below, style.placement) {
            (true, _) | (_, Placement::Outside) => width,
            (_, Placement::Center) => width / 2.,
            (_, Placement::Inside) => 0.,
        };
        let half = target.frame.size.width.min(target.frame.size.height) / 2.;
        let fill_radius = style.radius.or(target.radius).unwrap_or(10.).min(half);
        let extent = (fill_radius * CORNER_EXTENT_PER_RADIUS).min(half);
        let appearance = Self {
            paint,
            background: if style.below { style.background } else { 0 },
            below: style.below,
            width,
            corner_extent: if extent == 0. { 0. } else { extent + expansion },
            fill_radius,
        };
        (appearance, inset(target.frame, -expansion))
    }
}

#[derive(Clone, Copy)]
struct Presentation {
    target: Target,
    appearance: BorderAppearance,
    sublevel: i32,
    frame: CGRect,
    ring: CGRect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reorder {
    None,
    Order,
    Force,
}

fn overlay_sublevel(target_sublevel: i32, below: bool, focused: bool) -> i32 {
    if focused && !below {
        target_sublevel.saturating_add(1)
    } else {
        target_sublevel
    }
}

fn needs_reorder(was_visible: bool, reorder: Reorder, pinned: bool) -> bool {
    !was_visible
        || match reorder {
            Reorder::None => false,
            Reorder::Order => !pinned,
            Reorder::Force => true,
        }
}

fn argb_color(argb: u32) -> CFRetained<CGColor> {
    let channel = |shift: u32| ((argb >> shift) & 255) as f64 / 255.;
    CGColor::new_generic_rgb(channel(16), channel(8), channel(0), channel(24))
}

// The caller must ensure the CF object can be used as an Objective-C object.
unsafe fn cf_as_object<T: objc2_core_foundation::Type>(value: &CFRetained<T>) -> &AnyObject {
    unsafe { &*CFRetained::as_ptr(value).as_ptr().cast() }
}

pub struct Border {
    // Drop the CA surface while its owning window is still alive.
    surface: WindowSurface,
    window: CgsWindow,
    _registration: OverlayRegistration,
    root: Retained<CALayer>,
    ring: Retained<CALayer>,
    gradient: Option<Retained<CAGradientLayer>>,
    fill: Option<Retained<CALayer>>,
    ring_contents: RingContents,
    presentation: Option<Presentation>,
    visible: bool,
}

enum RingContents {
    Empty,
    Raster(TextureKey),
    Vector(Retained<CAShapeLayer>),
}

#[derive(Default)]
pub struct Update {
    windows: Option<WindowTransaction>,
    stack: Option<skylight::Transaction>,
    layers: Option<LayerTransaction>,
}

impl Update {
    fn layers(&mut self) {
        self.layers
            .get_or_insert_with(|| LayerTransaction::disabled().flush_on_commit());
    }

    fn windows(&mut self) -> Result<&WindowTransaction> {
        Ok(match &mut self.windows {
            Some(windows) => windows,
            slot => slot.insert(WindowTransaction::new()?),
        })
    }

    fn stack(&mut self) -> Option<&skylight::Transaction> {
        if self.stack.is_none() {
            self.stack = skylight::Transaction::new();
        }
        self.stack.as_ref()
    }

    fn set_layer(
        &mut self,
        window: &CgsWindow,
        level: Option<i32>,
        sublevel: Option<i32>,
        desired_sublevel: i32,
    ) -> Result<()> {
        if let Some(tx) = self.stack() {
            if let Some(level) = level {
                tx.set_level(window.id(), level);
            }
            if let Some(sublevel) = sublevel {
                tx.set_sublevel(window.id(), sublevel);
            }
            return Ok(());
        }
        if let Some(level) = level {
            window.set_level(level)?;
            if desired_sublevel != 0 {
                window.set_sublevel(desired_sublevel)?;
            }
        } else if let Some(sublevel) = sublevel {
            window.set_sublevel(sublevel)?;
        }
        Ok(())
    }

    fn move_window(&mut self, window: &CgsWindow, origin: CGPoint) -> Result<()> {
        if let Some(tx) = self.stack() {
            tx.move_window(window.id(), origin);
        } else {
            self.windows()?.move_window(window, origin);
        }
        Ok(())
    }

    fn order_relative(&mut self, window: &CgsWindow, relative: u32, below: bool) -> Result<()> {
        if let Some(tx) = self.stack() {
            tx.order_relative(window.id(), relative, below);
        } else {
            self.windows()?.order_relative(window, relative, below);
        }
        Ok(())
    }

    fn order_out(&mut self, wid: u32) -> bool {
        let Some(tx) = self.stack() else {
            return false;
        };
        tx.order_out(wid);
        true
    }

    pub fn commit(self) {
        drop(self.layers);
        if let Some(stack) = self.stack {
            stack.commit();
        }
        if let Some(windows) = self.windows {
            windows.commit();
        }
    }
}

impl Border {
    pub fn new(update: &mut Update) -> Result<Self> {
        update.layers();
        let frame = rect(0., 0., 1., 1.);
        let root = CALayer::new();
        let ring = CALayer::new();
        root.setAnchorPoint(CGPoint::ZERO);
        root.setFrame(frame);
        root.setMasksToBounds(true);
        root.setHidden(true);
        root.addSublayer(&ring);
        // SkyLight bridges buffered windows for cross-process ordering.
        let window = CgsWindow::new(frame)?;
        let registration = OverlayRegistration::new(window.id());
        // Never let our synthetic window participate in ordinary focus cycling.
        window.set_tags(crate::skylight::IGNORE_CYCLE)?;
        window.clear_tags(crate::skylight::DOCUMENT)?;
        window.set_opacity(false)?;
        window.disable_shadow();
        // Clear the initial backing pixel so it cannot show through the surface.
        window.clear_backing(frame.size)?;
        let surface = WindowSurface::new_scaled(window.id(), frame, &root, 1.)?;
        Ok(Self {
            _registration: registration,
            surface,
            window,
            root,
            ring,
            gradient: None,
            fill: None,
            ring_contents: RingContents::Empty,
            presentation: None,
            visible: false,
        })
    }

    pub fn hide(&mut self, update: &mut Update) -> Result<()> {
        if self.visible {
            self.visible = false;
            if !update.order_out(self.window.id()) {
                self.window.order_out()?;
            }
        }
        Ok(())
    }

    pub fn show(
        &mut self,
        mut target: Target,
        style: Style,
        paint: RenderPaint,
        focused: bool,
        reorder: Reorder,
        update: &mut Update,
    ) -> Result<()> {
        if !style.hidpi {
            target.scale = 1.;
        }
        let (appearance, outline) = BorderAppearance::layout(target, style, paint);
        let sublevel = overlay_sublevel(target.sublevel, appearance.below, focused);
        let pinned = sublevel > target.sublevel;
        let was_visible = self.visible;
        let old = self.presentation;
        if old.is_some_and(|p| {
            p.target == target && p.appearance == appearance && p.sublevel == sublevel
        }) {
            if needs_reorder(was_visible, reorder, pinned) {
                update.order_relative(&self.window, target.id, appearance.below)?;
                self.visible = true;
            }
            return Ok(());
        }

        let frame = exterior(outline, appearance.paint.padding());
        let size_changed = old.is_none_or(|p| p.frame.size != frame.size);
        let scale_changed = old.is_none_or(|p| p.target.scale != target.scale);
        let space_changed =
            old.is_none_or(|p| (p.target.space, p.target.sticky) != (target.space, target.sticky));
        let paint_changed = old.is_none_or(|p| {
            p.appearance.paint != appearance.paint
                || p.appearance.background != appearance.background
        });
        let ring = layer_coordinates(frame, outline);
        let layer_changes = old.is_none()
            || scale_changed
            || size_changed
            || old.is_some_and(|p| p.appearance != appearance || p.ring != ring);
        if layer_changes {
            update.layers();
        }

        if space_changed {
            if was_visible {
                self.visible = false;
                self.window.order_out()?;
            }
            if !target.sticky && old.is_some_and(|p| p.target.sticky) {
                self.window.clear_tags(STICKY)?;
            }
            skylight::move_to_space(self.window.id(), target.space)?;
            if target.sticky {
                self.window.set_tags(STICKY)?;
            }
        }
        let level_changed = old.is_none_or(|p| p.target.level != target.level);
        let sublevel_changed = old.is_none_or(|p| p.sublevel != sublevel);
        if level_changed || sublevel_changed {
            update.set_layer(
                &self.window,
                level_changed.then_some(target.level),
                sublevel_changed.then_some(sublevel),
                sublevel,
            )?;
        }
        if scale_changed {
            self.surface.set_scale(target.scale)?;
            self.root.setContentsScale(target.scale);
            self.ring.setContentsScale(target.scale);
        }
        if paint_changed {
            self.paint(appearance.paint, appearance.background);
        }
        let bounds = CGRect::new(CGPoint::ZERO, frame.size);
        if layer_changes {
            self.root.setFrame(bounds);
            self.layout(ring, frame, target, appearance);
            if old.is_none() {
                self.root.setHidden(false);
            }
        }

        let window = &self.window;
        let stack_changed = !was_visible
            || old.is_none_or(|p| {
                p.target.id != target.id
                    || p.target.owner != target.owner
                    || p.target.level != target.level
                    || p.target.sublevel != target.sublevel
                    || p.sublevel != sublevel
                    || p.appearance.below != appearance.below
            });
        let moved = old.is_none_or(|p| p.frame.origin != frame.origin);
        let order = stack_changed || space_changed || needs_reorder(was_visible, reorder, pinned);
        let fast_moved = moved
            && !layer_changes
            && !order
            && skylight::move_overlay_on_display_seed(window.id(), frame.origin);
        if !fast_moved && (size_changed || moved || order) {
            if size_changed {
                let tx = update.windows()?;
                tx.set_rounded_frame(window, frame, 0.)?;
                self.surface.set_bounds_in(tx, bounds);
                if order {
                    tx.order_relative(window, target.id, appearance.below);
                }
            } else {
                if moved {
                    update.move_window(window, frame.origin)?;
                }
                if order {
                    update.order_relative(window, target.id, appearance.below)?;
                }
            }
        }
        self.visible = true;
        self.presentation = Some(Presentation {
            target,
            appearance,
            sublevel,
            frame,
            ring,
        });
        Ok(())
    }

    fn paint(&mut self, paint: RenderPaint, background: u32) {
        if background >> 24 != 0 {
            let fill = self.fill.get_or_insert_with(|| {
                let layer = CALayer::new();
                unsafe { layer.setCornerCurve(kCACornerCurveContinuous) };
                self.root.insertSublayer_atIndex(&layer, 0);
                layer
            });
            fill.setBackgroundColor(Some(&argb_color(background)));
        } else if let Some(fill) = self.fill.take() {
            fill.removeFromSuperlayer();
        }
        if let RenderPaint::Gradient { left, right, descending } = paint {
            let gradient = self.gradient.get_or_insert_with(|| {
                let gradient = CAGradientLayer::new();
                self.ring.removeFromSuperlayer();
                unsafe { gradient.setMask(Some(&self.ring)) };
                self.root.addSublayer(&gradient);
                gradient
            });
            let start = if descending { 1. } else { 0. };
            gradient.setStartPoint(CGPoint::new(0., start));
            gradient.setEndPoint(CGPoint::new(1., 1. - start));
            let (left, right) = (argb_color(left), argb_color(right));
            // CGColor is an Objective-C CF object accepted by CAGradientLayer.
            let objects = [&left, &right].map(|color| unsafe { cf_as_object(color) });
            let colors = NSArray::from_slice(&objects);
            unsafe { gradient.setColors(Some(&colors)) };
        } else if let Some(gradient) = self.gradient.take() {
            unsafe { gradient.setMask(None) };
            gradient.removeFromSuperlayer();
            self.root.addSublayer(&self.ring);
        }
    }

    fn layout(
        &mut self,
        ring: CGRect,
        frame: CGRect,
        target: Target,
        appearance: BorderAppearance,
    ) {
        let stroke = Stroke {
            width: appearance.width,
            extent: appearance.corner_extent,
            scale: target.scale,
            color: appearance.paint.mask_color(),
            pad: appearance.paint.padding(),
        };
        let ring = inset(ring, -stroke.pad);
        self.ring.setFrame(ring);
        match TextureKey::new(ring.size, stroke) {
            Some(key) if matches!(self.ring_contents, RingContents::Raster(old) if old == key) => {}
            Some(key) if key.install(&self.ring) => {
                if let RingContents::Vector(layer) = &self.ring_contents {
                    layer.removeFromSuperlayer();
                }
                self.ring_contents = RingContents::Raster(key);
            }
            _ => {
                // Use the same contour directly when a texture is unavailable.
                if !matches!(self.ring_contents, RingContents::Vector(_)) {
                    unsafe { self.ring.setContents(None) };
                    let vector = CAShapeLayer::new();
                    unsafe { vector.setFillRule(kCAFillRuleEvenOdd) };
                    self.ring.addSublayer(&vector);
                    self.ring_contents = RingContents::Vector(vector);
                }
                let RingContents::Vector(vector) = &self.ring_contents else {
                    unreachable!()
                };
                let color = argb_color(stroke.color);
                vector.setFrame(CGRect::new(CGPoint::ZERO, ring.size));
                vector.setContentsScale(target.scale);
                vector.setFillColor(Some(&color));
                vector.setPath(Some(&stroke.path(ring.size)));
                vector.setShadowColor(Some(&color));
                vector.setShadowOpacity(if stroke.pad > 0. { 1. } else { 0. });
                vector.setShadowRadius(10.);
                vector.setShadowOffset(CGSize::ZERO);
            }
        }
        if let Some(gradient) = &self.gradient {
            gradient.setFrame(CGRect::new(CGPoint::ZERO, frame.size));
            gradient.setContentsScale(target.scale);
        }
        if let Some(fill) = &self.fill {
            fill.setFrame(layer_coordinates(frame, target.frame));
            fill.setCornerRadius(appearance.fill_radius);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_border_follows_native_continuous_corner() {
        let mut style = crate::Config::default().style;
        style.placement = Placement::Inside;
        style.width = 2.;
        let target = Target {
            id: 1,
            owner: 1,
            sticky: false,
            space: 1,
            frame: rect(0., 0., 240., 232.),
            scale: 2.,
            radius: Some(45.),
            level: 0,
            sublevel: 0,
        };
        let paint = style.paint(true);
        let (appearance, outline) = BorderAppearance::layout(target, style, paint);
        let stroke = Stroke {
            width: appearance.width,
            extent: appearance.corner_extent,
            scale: target.scale,
            color: paint.mask_color(),
            pad: 0.,
        };
        let path = stroke.path(outline.size);
        // A native 45 pt window crosses the corner diagonal at about 13 pt.
        let painted = |coordinate| unsafe {
            objc2_core_graphics::CGPath::contains_point(
                Some(&path),
                std::ptr::null(),
                CGPoint::new(coordinate, coordinate),
                true,
            )
        };
        assert!(!painted(12.));
        assert!(painted(14.));
    }

    #[test]
    fn exterior_never_encroaches_on_content() {
        for scale in [1., 2.] {
            let r = CGRect::new(CGPoint::new(-10.25, 5.25), CGSize::new(100.5, 200.5));
            let o = exterior(r, 3.);
            assert!(o.origin.x + 3. <= r.origin.x);
            assert!(o.origin.y + 3. <= r.origin.y);
            assert!(o.origin.x + o.size.width - 3. >= r.origin.x + r.size.width);
            assert_eq!(o.origin.x, o.origin.x.trunc());
            assert_eq!(o.origin.y, o.origin.y.trunc());
            assert_eq!(o.size.width * scale, (o.size.width * scale).round());
        }
    }

    #[test]
    fn integer_moves_preserve_ring_offset_and_integer_origin() {
        for placement in [Placement::Inside, Placement::Center, Placement::Outside] {
            for width in [1., 2., 3., 4.] {
                let mut style = crate::Config::default().style;
                style.placement = placement;
                style.width = width;
                let paint = style.paint(true);
                let base = Target {
                    id: 1,
                    owner: 1,
                    sticky: false,
                    space: 1,
                    frame: rect(100., 200., 400., 300.),
                    scale: 2.,
                    radius: Some(12.),
                    level: 0,
                    sublevel: 0,
                };
                let (app1, out1) = BorderAppearance::layout(base, style, paint);
                let frame1 = exterior(out1, app1.paint.padding());
                let ring1 = layer_coordinates(frame1, out1);
                assert_eq!(frame1.origin.x, frame1.origin.x.trunc());
                assert_eq!(frame1.origin.y, frame1.origin.y.trunc());

                let mut moved = base;
                moved.frame.origin.x += 17.;
                moved.frame.origin.y -= 23.;
                let (app2, out2) = BorderAppearance::layout(moved, style, paint);
                let frame2 = exterior(out2, app2.paint.padding());
                let ring2 = layer_coordinates(frame2, out2);
                assert_eq!(frame1.size, frame2.size);
                assert_eq!(ring1, ring2);
                assert_eq!(frame2.origin.x, frame1.origin.x + 17.);
                assert_eq!(frame2.origin.y, frame1.origin.y - 23.);
            }
        }
    }

    #[test]
    fn focused_above_border_pins_one_sublevel_above_target() {
        assert_eq!(overlay_sublevel(0, false, true), 1);
        assert_eq!(overlay_sublevel(-20, false, true), -19);
        assert_eq!(overlay_sublevel(i32::MAX, false, true), i32::MAX);
        // Unfocused and below-ordered borders remain at the target's sublevel.
        assert_eq!(overlay_sublevel(0, false, false), 0);
        assert_eq!(overlay_sublevel(-20, false, false), -20);
        assert_eq!(overlay_sublevel(0, true, true), 0);
        assert_eq!(overlay_sublevel(0, true, false), 0);
    }

    #[test]
    fn pinned_above_border_skips_redundant_window_reorders() {
        assert!(!needs_reorder(true, Reorder::Order, true));
        assert!(needs_reorder(true, Reorder::Force, true));
        assert!(needs_reorder(false, Reorder::None, true));
        assert!(needs_reorder(true, Reorder::Order, false));
        assert!(!needs_reorder(true, Reorder::None, false));
    }
}
