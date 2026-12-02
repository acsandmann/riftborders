use std::cell::RefCell;
use std::collections::VecDeque;

use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFRetained, CGRect, CGSize};
use objc2_core_graphics::{
    CGAffineTransformMake, CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace,
    CGContext, CGImage, CGMutablePath,
};
use objc2_quartz_core::CALayer;

use super::layers::cg_color;
use super::{inset, rect};

// One contour definition for both raster and vector rendering. Two cubics per
// corner give a smooth, zero-curvature transition into the straight edges.
// This approximates continuous macOS corners; the OS does not expose their path.
fn contour(path: &CGMutablePath, r: CGRect, extent: f64) {
    let (x, y, w, h) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    let d = extent.min(w.min(h) / 2.).max(0.);
    unsafe {
        let p = Some(path);
        let m = std::ptr::null();
        if d == 0. {
            CGMutablePath::add_rect(p, m, r);
            return;
        }
        // Rotate the same top-right corner into each quadrant.
        CGMutablePath::move_to_point(p, m, x + d, y);
        for transform in [
            CGAffineTransformMake(-d, 0., 0., d, x + w, y),
            CGAffineTransformMake(0., -d, -d, 0., x + w, y + h),
            CGAffineTransformMake(d, 0., 0., -d, x, y + h),
            CGAffineTransformMake(0., d, d, 0., x, y),
        ] {
            CGMutablePath::add_line_to_point(p, &transform, 1., 0.);
            CGMutablePath::add_curve_to_point(p, &transform, 0.65, 0., 0.32, 0., 0.16, 0.16);
            CGMutablePath::add_curve_to_point(p, &transform, 0., 0.32, 0., 0.65, 0., 1.);
        }
        CGMutablePath::close_subpath(p);
    }
}

pub(super) fn ring_path(
    size: CGSize,
    width: f64,
    extent: f64,
    pad: f64,
) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    let outer = inset(rect(0., 0., size.width, size.height), pad);
    contour(&path, outer, extent);
    if outer.size.width > 2. * width && outer.size.height > 2. * width {
        contour(&path, inset(outer, width), extent - width);
    }
    path
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Key {
    width: f64,
    extent: f64,
    scale: f64,
    color: u32,
    pad: f64,
    pixels: [usize; 2],
    edges: [usize; 2],
}
thread_local! { static CACHE: RefCell<VecDeque<(Key, CFRetained<CGImage>)>> = const { RefCell::new(VecDeque::new()) }; }
impl Key {
    pub(super) fn new(
        size: CGSize,
        width: f64,
        extent: f64,
        scale: f64,
        color: u32,
        pad: f64,
    ) -> Option<Self> {
        // Fixed slices contain the actual defined corner, stroke, and glow.
        let edge = ((extent.max(width) + pad) * scale).ceil() as usize + 2;
        let template = 2 * edge + 2;
        let full = [
            (size.width * scale).round() as usize,
            (size.height * scale).round() as usize,
        ];
        let pixels = full.map(|n| n.min(template));
        let edges = full.map(|n| if n < template { 0 } else { edge });
        pixels.iter().all(|&n| (1..=512).contains(&n)).then_some(Self {
            width,
            extent,
            scale,
            color,
            pad,
            pixels,
            edges,
        })
    }

    pub(super) fn install(self, layer: &CALayer) -> bool {
        let image = CACHE.with_borrow_mut(|cache| {
            if let Some(i) = cache.iter().position(|(key, _)| *key == self) {
                let entry = cache.remove(i).unwrap();
                let image = entry.1.clone();
                cache.push_back(entry);
                return Some(image);
            }
            let image = self.render()?;
            let bytes = |key: Key| key.pixels[0] * key.pixels[1] * 4;
            let mut total = bytes(self) + cache.iter().map(|(key, _)| bytes(*key)).sum::<usize>();
            while cache.len() == 8 || total > 1024 * 1024 {
                total -= bytes(cache.pop_front()?.0);
            }
            cache.push_back((self, image.clone()));
            Some(image)
        });
        let Some(image) = image else {
            return false;
        };
        let [x, y] =
            std::array::from_fn::<_, 2, _>(|i| self.edges[i] as f64 / self.pixels[i] as f64);
        layer.setContentsCenter(rect(x, y, 1. - 2. * x, 1. - 2. * y));
        unsafe {
            layer.setContents(Some(&*CFRetained::as_ptr(&image).as_ptr().cast::<AnyObject>()))
        };
        true
    }

    fn render(self) -> Option<CFRetained<CGImage>> {
        let [w, h] = self.pixels;
        let space = CGColorSpace::new_device_rgb()?;
        let context = unsafe {
            CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, Some(&space), 1)
        }?;
        CGContext::scale_ctm(Some(&context), self.scale, self.scale);
        let size = CGSize::new(w as f64 / self.scale, h as f64 / self.scale);
        let color = cg_color(self.color);
        if self.pad > 0. {
            // Bake a static halo into the template, clipped out of the content.
            let bounds = rect(0., 0., size.width, size.height);
            let inner = inset(bounds, self.pad + self.width);
            if !inner.is_empty() {
                let clip = CGMutablePath::new();
                unsafe {
                    CGMutablePath::add_rect(Some(&clip), std::ptr::null(), bounds);
                }
                contour(&clip, inner, self.extent - self.width);
                CGContext::add_path(Some(&context), Some(&clip));
                CGContext::eo_clip(Some(&context));
            }
            CGContext::set_shadow_with_color(Some(&context), CGSize::ZERO, 10., Some(&color));
        }
        let path = ring_path(size, self.width, self.extent, self.pad);
        CGContext::add_path(Some(&context), Some(&path));
        CGContext::set_fill_color_with_color(Some(&context), Some(&color));
        CGContext::eo_fill_path(Some(&context));
        CGBitmapContextCreateImage(Some(&context))
    }
}
