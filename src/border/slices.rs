use super::{layers::cg_color, rect};
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFRetained, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
};
use objc2_quartz_core::{CALayer, kCACornerCurveContinuous};
use std::{cell::RefCell, collections::VecDeque};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Key {
    width: f64,
    radius: f64,
    scale: f64,
    color: u32,
    pixels: [usize; 2],
    edge: usize,
}

thread_local! {
    static CACHE: RefCell<VecDeque<(Key, CFRetained<CGImage>)>> = const { RefCell::new(VecDeque::new()) };
}

impl Key {
    pub(super) fn new(
        size: CGSize,
        width: f64,
        radius: f64,
        scale: f64,
        color: u32,
    ) -> Option<Self> {
        // Keep the complete continuous corner and stroke in the fixed slices.
        let edge = ((radius * 1.6).max(width) * scale).ceil() as usize + 2;
        let template = 2 * edge + 2;
        let exact = size.width * scale < template as f64 || size.height * scale < template as f64;
        let pixels = if exact {
            [
                (size.width * scale).round() as usize,
                (size.height * scale).round() as usize,
            ]
        } else {
            [template; 2]
        };
        pixels
            .iter()
            .all(|&n| (1..=512).contains(&n))
            .then_some(Self {
                width,
                radius,
                scale,
                color,
                pixels,
                edge: if exact { 0 } else { edge },
            })
    }

    pub(super) fn install(self, layer: &CALayer) -> bool {
        let image = CACHE.with_borrow_mut(|cache| {
            if let Some(index) = cache.iter().position(|(key, _)| *key == self) {
                let entry = cache.remove(index).unwrap();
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
        let center = if self.edge == 0 {
            rect(0., 0., 1., 1.)
        } else {
            let size = self.pixels[0] as f64;
            let inset = self.edge as f64 / size;
            rect(inset, inset, 2. / size, 2. / size)
        };
        layer.setContentsCenter(center);
        // CGImage is toll-free bridged to an Objective-C object for CALayer.contents.
        unsafe {
            layer.setContents(Some(
                &*CFRetained::as_ptr(&image).as_ptr().cast::<AnyObject>(),
            ))
        };
        layer.setBorderWidth(0.);
        true
    }

    fn render(self) -> Option<CFRetained<CGImage>> {
        let [w, h] = self.pixels;
        let space = CGColorSpace::new_device_rgb()?;
        let context = unsafe {
            CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, Some(&space), 1)
        }?;
        CGContext::scale_ctm(Some(&context), self.scale, self.scale);
        let art = CALayer::new();
        art.setBounds(CGRect::new(
            Default::default(),
            CGSize::new(w as f64 / self.scale, h as f64 / self.scale),
        ));
        art.setContentsScale(self.scale);
        art.setBorderWidth(self.width);
        art.setBorderColor(Some(&cg_color(self.color)));
        art.setCornerRadius(self.radius);
        unsafe { art.setCornerCurve(kCACornerCurveContinuous) };
        art.renderInContext(&context);
        CGBitmapContextCreateImage(Some(&context))
    }
}
