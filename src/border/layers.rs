use super::{Look, Target, native::LayerWindow, rect, slices::Key};
use crate::{Result, config::Paint};
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGMutablePath};
use objc2_foundation::NSArray;
use objc2_quartz_core::{
    CAGradientLayer, CALayer, CAShapeLayer, kCACornerCurveContinuous, kCAFillRuleEvenOdd,
};

pub(super) fn cg_color(argb: u32) -> CFRetained<CGColor> {
    let channel = |shift: u32| ((argb >> shift) & 255) as f64 / 255.;
    CGColor::new_generic_rgb(channel(16), channel(8), channel(0), channel(24))
}

pub(super) struct Layers {
    pub(super) native: LayerWindow,
    pub(super) root: Retained<CALayer>,
    ring: Retained<CALayer>,
    gradient: Option<Retained<CAGradientLayer>>,
    fill: Option<Retained<CALayer>>,
    texture: Option<Key>,
    halo_mask: Option<Retained<CAShapeLayer>>,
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
        unsafe { ring.setCornerCurve(kCACornerCurveContinuous) };
        root.addSublayer(&ring);
        let native = LayerWindow::new(frame, &root)?;
        Ok(Self {
            native,
            root,
            ring,
            gradient: None,
            fill: None,
            halo_mask: None,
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
        self.ring.setShadowOpacity(0.);
        if let Paint::Gradient {
            left,
            right,
            descending,
        } = paint
        {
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
            self.ring.setBorderColor(Some(&cg_color(0xffffffff)));
        } else {
            if let Some(gradient) = self.gradient.take() {
                unsafe { gradient.setMask(None) };
                gradient.removeFromSuperlayer();
                self.root.addSublayer(&self.ring);
            }
            let color = match paint {
                Paint::Solid(color) | Paint::Glow(color) => color,
                _ => unreachable!("paint must be resolved before reaching the layers"),
            };
            let color = cg_color(color);
            self.ring.setBorderColor(Some(&color));
            if matches!(paint, Paint::Glow(_)) {
                self.ring.setShadowColor(Some(&color));
                self.ring.setShadowRadius(10.);
                self.ring.setShadowOffset(CGSize::ZERO);
                self.ring.setShadowOpacity(1.);
            }
        }
    }

    pub(super) fn set_scale(&self, scale: f64) -> Result<()> {
        self.native.window.set_resolution(scale)?;
        self.root.setContentsScale(scale);
        self.ring.setContentsScale(scale);
        Ok(())
    }

    pub(super) fn layout(&mut self, ring: CGRect, frame: CGRect, target: Target, look: Look) {
        let bounds = CGRect::new(CGPoint::ZERO, frame.size);
        let width = look.width;
        self.ring.setFrame(ring);
        let key = match look.paint {
            Paint::Solid(color) => Key::new(ring.size, width, look.radius, target.scale, color),
            Paint::Gradient { .. } => {
                Key::new(ring.size, width, look.radius, target.scale, 0xffffffff)
            }
            _ => None,
        };
        if self.texture != key {
            self.texture = key.filter(|key| key.install(&self.ring));
            if self.texture.is_none() {
                unsafe { self.ring.setContents(None) };
            }
        }
        if self.texture.is_none() {
            self.ring.setBorderWidth(width);
            self.ring.setCornerRadius(look.radius);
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
        let inner = (matches!(look.paint, Paint::Glow(_))
            && look.background >> 24 == 0
            && ring.size.width > 2. * width
            && ring.size.height > 2. * width)
            .then(|| {
                rect(
                    ring.origin.x + width,
                    ring.origin.y + width,
                    ring.size.width - 2. * width,
                    ring.size.height - 2. * width,
                )
            });
        self.clip_halo(
            bounds,
            inner,
            ((look.radius - width) * 1.6).max(0.),
            target.scale,
        );
    }

    fn clip_halo(&mut self, bounds: CGRect, inner: Option<CGRect>, radius: f64, scale: f64) {
        if let Some(inner) = inner {
            let mask = self.halo_mask.get_or_insert_with(|| {
                let mask = CAShapeLayer::new();
                unsafe {
                    mask.setFillRule(kCAFillRuleEvenOdd);
                    self.root.setMask(Some(&mask));
                }
                mask
            });
            let path = CGMutablePath::new();
            unsafe {
                CGMutablePath::add_rect(Some(&path), std::ptr::null(), bounds);
                CGMutablePath::add_rounded_rect(
                    Some(&path),
                    std::ptr::null(),
                    inner,
                    radius,
                    radius,
                );
            }
            mask.setFrame(bounds);
            mask.setContentsScale(scale);
            mask.setPath(Some(&path));
        } else if self.halo_mask.take().is_some() {
            unsafe { self.root.setMask(None) };
        }
    }

    pub(super) fn hide(&self) -> Result<()> {
        self.root.setHidden(true);
        self.native.window.order_out()?;
        Ok(())
    }
}
