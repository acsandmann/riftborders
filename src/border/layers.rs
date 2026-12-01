use cgs::compositor::LayerWindow;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_foundation::NSArray;
use objc2_quartz_core::{
    CAGradientLayer, CALayer, CAShapeLayer, kCACornerCurveContinuous, kCAFillRuleEvenOdd,
};

use super::slices::{Key, ring_path};
use super::{Look, Target, rect};
use crate::Result;
use crate::config::Paint;
use crate::skylight::OwnWindow;

pub(super) fn cg_color(argb: u32) -> CFRetained<CGColor> {
    let channel = |shift: u32| ((argb >> shift) & 255) as f64 / 255.;
    CGColor::new_generic_rgb(channel(16), channel(8), channel(0), channel(24))
}

pub(super) struct Layers {
    pub(super) native: LayerWindow,
    _owned: OwnWindow,
    pub(super) root: Retained<CALayer>,
    ring: Retained<CALayer>,
    gradient: Option<Retained<CAGradientLayer>>,
    fill: Option<Retained<CALayer>>,
    texture: Option<Key>,
    vector: Option<Retained<CAShapeLayer>>,
}

impl Layers {
    pub(super) fn new() -> Result<Self> {
        let frame = rect(0., 0., 1., 1.);
        let root = CALayer::new();
        let ring = CALayer::new();
        root.setAnchorPoint(CGPoint::ZERO);
        root.setFrame(frame);
        root.setMasksToBounds(true);
        root.setHidden(true);
        root.addSublayer(&ring);
        let native = LayerWindow::new(frame, &root)?;
        let owned = OwnWindow::new(native.window().id());
        // Never let our synthetic window participate in ordinary focus cycling.
        native.window().set_tags(1 << 18)?;
        native.window().clear_tags(1)?;
        Ok(Self {
            _owned: owned,
            native,
            root,
            ring,
            gradient: None,
            fill: None,
            vector: None,
            texture: None,
        })
    }

    pub(super) fn paint(&mut self, paint: Paint, background: u32) {
        if background >> 24 != 0 {
            let fill = self.fill.get_or_insert_with(|| {
                let layer = CALayer::new();
                unsafe { layer.setCornerCurve(kCACornerCurveContinuous) };
                self.root.insertSublayer_atIndex(&layer, 0);
                layer
            });
            fill.setBackgroundColor(Some(&cg_color(background)));
        } else if let Some(fill) = self.fill.take() {
            fill.removeFromSuperlayer();
        }
        if let Paint::Gradient { left, right, descending } = paint {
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
            let (left, right) = (cg_color(left), cg_color(right));
            // CGColor is an Objective-C CF object accepted by CAGradientLayer.
            let colors = NSArray::from_slice(&[
                unsafe { &*CFRetained::as_ptr(&left).as_ptr().cast::<AnyObject>() },
                unsafe { &*CFRetained::as_ptr(&right).as_ptr().cast::<AnyObject>() },
            ]);
            unsafe { gradient.setColors(Some(&colors)) };
        } else {
            if let Some(gradient) = self.gradient.take() {
                unsafe { gradient.setMask(None) };
                gradient.removeFromSuperlayer();
                self.root.addSublayer(&self.ring);
            }
        }
    }

    pub(super) fn set_scale(&self, scale: f64) -> Result<()> {
        self.native.window().set_resolution(scale)?;
        self.root.setContentsScale(scale);
        self.ring.setContentsScale(scale);
        Ok(())
    }

    pub(super) fn layout(&mut self, ring: CGRect, frame: CGRect, target: Target, look: Look) {
        let bounds = CGRect::new(CGPoint::ZERO, frame.size);
        let (color, pad) = match look.paint {
            Paint::Solid(color) => (color, 0.),
            Paint::Gradient { .. } => (0xffffffff, 0.),
            Paint::Glow(color) => (color, 24.),
            _ => unreachable!("paint must be resolved"),
        };
        let ring = rect(
            ring.origin.x - pad,
            ring.origin.y - pad,
            ring.size.width + 2. * pad,
            ring.size.height + 2. * pad,
        );
        self.ring.setFrame(ring);
        let key = Key::new(ring.size, look.width, look.radius, target.scale, color, pad);
        if self.texture != key {
            self.texture = key.filter(|key| key.install(&self.ring));
            if self.texture.is_none() {
                unsafe { self.ring.setContents(None) };
            }
        }
        if self.texture.is_some() {
            if let Some(layer) = self.vector.take() {
                layer.removeFromSuperlayer();
            }
        } else {
            // Rare oversized corner/texture: same contour, directly in a shape layer.
            let vector = self.vector.get_or_insert_with(|| {
                let layer = CAShapeLayer::new();
                unsafe { layer.setFillRule(kCAFillRuleEvenOdd) };
                self.ring.addSublayer(&layer);
                layer
            });
            vector.setFrame(CGRect::new(CGPoint::ZERO, ring.size));
            vector.setContentsScale(target.scale);
            vector.setFillColor(Some(&cg_color(color)));
            vector.setPath(Some(&ring_path(ring.size, look.width, look.radius, pad)));
            vector.setShadowColor(Some(&cg_color(color)));
            vector.setShadowOpacity(if pad > 0. { 1. } else { 0. });
            vector.setShadowRadius(10.);
            vector.setShadowOffset(CGSize::ZERO);
        }
        if let Some(gradient) = &self.gradient {
            gradient.setFrame(bounds);
            gradient.setContentsScale(target.scale);
        }
        if let Some(fill) = &self.fill {
            fill.setFrame(rect(
                target.frame.origin.x - frame.origin.x,
                frame.origin.y + frame.size.height
                    - target.frame.origin.y
                    - target.frame.size.height,
                target.frame.size.width,
                target.frame.size.height,
            ));
            fill.setCornerRadius(look.target_radius);
        }
    }

    pub(super) fn hide(&self) -> Result<()> {
        self.root.setHidden(true);
        self.native.window().order_out()?;
        Ok(())
    }
}
