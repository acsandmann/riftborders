use std::cell::RefCell;
use std::collections::VecDeque;

use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGAffineTransformMake, CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace,
    CGContext, CGImage, CGMutablePath,
};
use objc2_quartz_core::CALayer;

use super::{argb_color, cf_as_object, inset, rect};

// SwiftUI's continuous rounded rectangle starts turning this far from the
// corner for a unit radius. The cubics below use that distance as their unit.
pub(super) const CORNER_EXTENT_PER_RADIUS: f64 = 1.528665;

// Share the continuous corner profile between cached textures and shape layers.
fn contour(path: &CGMutablePath, r: CGRect, extent: f64) {
    let (x, y, w, h) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    let corner = extent.min(w.min(h) / 2.).max(0.);
    unsafe {
        let path = Some(path);
        let identity = std::ptr::null();
        if corner == 0. {
            CGMutablePath::add_rect(path, identity, r);
            return;
        }
        // Rotate the same top-right corner into each quadrant.
        CGMutablePath::move_to_point(path, identity, x + corner, y);
        for transform in [
            CGAffineTransformMake(-corner, 0., 0., corner, x + w, y),
            CGAffineTransformMake(0., -corner, -corner, 0., x + w, y + h),
            CGAffineTransformMake(corner, 0., 0., -corner, x, y + h),
            CGAffineTransformMake(0., corner, corner, 0., x, y),
        ] {
            CGMutablePath::add_line_to_point(path, &transform, 1., 0.);
            CGMutablePath::add_curve_to_point(
                path, &transform, 0.712053, 0., 0.568082, 0., 0.413102, 0.049004,
            );
            CGMutablePath::add_curve_to_point(
                path, &transform, 0.243889, 0.110593, 0.110593, 0.243889, 0.049004, 0.413102,
            );
            CGMutablePath::add_curve_to_point(path, &transform, 0., 0.568082, 0., 0.712053, 0., 1.);
        }
        CGMutablePath::close_subpath(path);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Stroke {
    pub width: f64,
    pub extent: f64,
    pub scale: f64,
    pub color: u32,
    pub pad: f64,
}

impl Stroke {
    pub fn path(self, size: CGSize) -> CFRetained<CGMutablePath> {
        let path = CGMutablePath::new();
        let outer = inset(CGRect::new(CGPoint::ZERO, size), self.pad);
        contour(&path, outer, self.extent);
        let inner = inset(outer, self.width);
        if !inner.is_empty() {
            contour(&path, inner, self.extent - self.width);
        }
        path
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct TextureKey {
    stroke: Stroke,
    pixels: [usize; 2],
    edges: [usize; 2],
}
thread_local! {
    static CACHE: RefCell<VecDeque<(TextureKey, CFRetained<CGImage>)>> =
        const { RefCell::new(VecDeque::new()) };
    static RGB_SPACE: RefCell<Option<CFRetained<CGColorSpace>>> = const { RefCell::new(None) };
}
impl TextureKey {
    pub(super) fn new(size: CGSize, stroke: Stroke) -> Option<Self> {
        let Stroke { extent, width, pad, scale, .. } = stroke;
        // Fixed slices contain the actual defined corner, stroke, and glow.
        let edge = ((extent.max(width) + pad) * scale).ceil() as usize + 2;
        let template = 2 * edge + 2;
        let full = [size.width, size.height].map(|points| (points * scale).round() as usize);
        let pixels = full.map(|n| n.min(template));
        let edges = full.map(|n| if n < template { 0 } else { edge });
        pixels
            .into_iter()
            .all(|n| (1..=512).contains(&n))
            .then_some(Self { stroke, pixels, edges })
    }

    pub(super) fn install(self, layer: &CALayer) -> bool {
        CACHE.with_borrow_mut(|cache| {
            if let Some(index) = cache.iter().position(|(key, _)| *key == self) {
                let entry = cache.remove(index).unwrap();
                cache.push_back(entry);
            } else {
                let Some(image) = self.render() else { return false };
                let mut bytes =
                    self.bytes() + cache.iter().map(|(key, _)| key.bytes()).sum::<usize>();
                while cache.len() == 32 || bytes > 4 * 1024 * 1024 {
                    bytes -= cache.pop_front().expect("one texture fits the cache").0.bytes();
                }
                cache.push_back((self, image));
            }
            let (_, image) = cache.back().unwrap();
            let [width, height] = self.pixels;
            let [horizontal, vertical] = self.edges;
            let x = horizontal as f64 / width as f64;
            let y = vertical as f64 / height as f64;
            layer.setContentsCenter(rect(x, y, 1. - 2. * x, 1. - 2. * y));
            // CGImage is an Objective-C CF object accepted by CALayer.
            unsafe { layer.setContents(Some(cf_as_object(image))) };
            true
        })
    }

    fn bytes(self) -> usize { self.pixels[0] * self.pixels[1] * 4 }

    fn render(self) -> Option<CFRetained<CGImage>> {
        let [w, h] = self.pixels;
        let space = RGB_SPACE.with_borrow_mut(|cached| {
            if cached.is_none() {
                *cached = CGColorSpace::new_device_rgb();
            }
            cached.clone()
        })?;
        let context = unsafe {
            CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, Some(&space), 1)
        }?;
        let Stroke {
            width,
            extent,
            scale,
            color,
            pad,
        } = self.stroke;
        CGContext::scale_ctm(Some(&context), scale, scale);
        let size = CGSize::new(w as f64 / scale, h as f64 / scale);
        let color = argb_color(color);
        if pad > 0. {
            // Bake a static halo into the template, clipped out of the content.
            let bounds = CGRect::new(CGPoint::ZERO, size);
            let inner = inset(bounds, pad + width);
            if !inner.is_empty() {
                let clip = CGMutablePath::new();
                unsafe {
                    CGMutablePath::add_rect(Some(&clip), std::ptr::null(), bounds);
                }
                contour(&clip, inner, extent - width);
                CGContext::add_path(Some(&context), Some(&clip));
                CGContext::eo_clip(Some(&context));
            }
            CGContext::set_shadow_with_color(Some(&context), CGSize::ZERO, 10., Some(&color));
        }
        let path = self.stroke.path(size);
        CGContext::add_path(Some(&context), Some(&path));
        CGContext::set_fill_color_with_color(Some(&context), Some(&color));
        CGContext::eo_fill_path(Some(&context));
        CGBitmapContextCreateImage(Some(&context))
    }
}
