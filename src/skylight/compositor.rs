use std::ffi::{c_int, c_void};
use std::ptr::{self, NonNull};
use std::sync::LazyLock;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, extern_class, extern_methods};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{CGColorSpace, CGContext, CGError};
use objc2_quartz_core::{CALayer, CATransaction};

use crate::Result;

const TAG_BITSET_LEN: c_int = 64;

pub static G_CONNECTION: LazyLock<i32> = LazyLock::new(|| unsafe { SLSMainConnectionID() });

fn cg_ok(error: CGError, action: &'static str) -> Result<()> {
    if error == CGError::Success {
        Ok(())
    } else {
        Err(format!("{action} failed ({error:?})").into())
    }
}

pub(super) struct CFRegion(CFRetained<CFType>);

impl CFRegion {
    pub(super) fn from_rect(rect: &CGRect) -> Result<Self> {
        let mut region = ptr::null_mut();
        cg_ok(
            unsafe { CGSNewRegionWithRect(rect, &mut region) },
            "CGSNewRegionWithRect",
        )?;
        let region = NonNull::new(region).ok_or("CGSNewRegionWithRect returned null")?;
        Ok(Self(unsafe { CFRetained::from_raw(region) }))
    }

    fn empty() -> Result<Self> {
        let region = NonNull::new(unsafe { CGRegionCreateEmptyRegion() })
            .ok_or("CGRegionCreateEmptyRegion returned null")?;
        Ok(Self(unsafe { CFRetained::from_raw(region) }))
    }

    pub(super) fn as_ptr(&self) -> *mut CFType { CFRetained::as_ptr(&self.0).as_ptr() }
}

// Always balance the connection-wide pause, including on a failed resize.
pub struct SuspendedUpdates(());

impl SuspendedUpdates {
    pub fn begin() -> Result<Self> {
        cg_ok(unsafe { SLSDisableUpdate(*G_CONNECTION) }, "SLSDisableUpdate")?;
        Ok(Self(()))
    }
}

impl Drop for SuspendedUpdates {
    fn drop(&mut self) { unsafe { SLSReenableUpdate(*G_CONNECTION) }; }
}

pub struct CgsWindow {
    id: u32,
    connection: i32,
}

impl CgsWindow {
    pub fn new(frame: CGRect) -> Result<Self> {
        let connection = *G_CONNECTION;
        let frame_region = CFRegion::from_rect(&frame)?;
        let empty_region = CFRegion::empty()?;
        let mut tags: u64 = (1 << 1) | (1 << 9);
        let mut wid = 0;
        cg_ok(
            unsafe {
                SLSNewWindowWithOpaqueShapeAndContext(
                    connection,
                    2,
                    frame_region.as_ptr(),
                    empty_region.as_ptr(),
                    13,
                    &mut tags,
                    0.0,
                    0.0,
                    TAG_BITSET_LEN,
                    &mut wid,
                    ptr::null_mut(),
                )
            },
            "SLSNewWindowWithOpaqueShapeAndContext",
        )?;
        let window = Self { id: wid, connection };
        window.set_resolution(1.0)?;
        window.exclude_from_screenshot_selection();
        Ok(window)
    }

    // Mouse and focus tags don't prevent the screenshot picker from selecting
    // an above-window border. Keep rendering if this private property is unavailable.
    fn exclude_from_screenshot_selection(&self) {
        let key = CFString::from_static_str("IgnoreForScreencaptureWindowSelection");
        let _ =
            unsafe { SLSSetWindowProperty(self.connection, self.id, &key, CFBoolean::new(true)) };
    }

    pub fn id(&self) -> u32 { self.id }

    pub fn disable_shadow(&self) {
        let key = CFString::from_static_str("com.apple.WindowShadowDensity");
        let density = CFNumber::new_i32(0);
        let properties = CFDictionary::from_slices(&[&*key], &[&*density]);
        unsafe {
            SLSWindowSetShadowProperties(
                self.id,
                (&*properties as *const CFDictionary<CFString, CFNumber>).cast(),
            );
        }
    }

    pub fn set_opacity(&self, opaque: bool) -> Result<()> {
        cg_ok(
            unsafe { SLSSetWindowOpacity(self.connection, self.id, opaque) },
            "SLSSetWindowOpacity",
        )
    }

    pub fn set_resolution(&self, scale: f64) -> Result<()> {
        cg_ok(
            unsafe { SLSSetWindowResolution(self.connection, self.id, scale) },
            "SLSSetWindowResolution",
        )
    }

    pub fn set_level(&self, level: i32) -> Result<()> {
        cg_ok(
            unsafe { SLSSetWindowLevel(self.connection, self.id, level) },
            "SLSSetWindowLevel",
        )
    }

    pub fn set_sublevel(&self, sublevel: i32) -> Result<()> {
        cg_ok(
            unsafe { SLSSetWindowSubLevel(self.connection, self.id, sublevel) },
            "SLSSetWindowSubLevel",
        )
    }

    pub fn set_tags(&self, mut tags: u64) -> Result<()> {
        cg_ok(
            unsafe { SLSSetWindowTags(self.connection, self.id, &mut tags, TAG_BITSET_LEN) },
            "SLSSetWindowTags",
        )
    }

    pub fn clear_tags(&self, mut tags: u64) -> Result<()> {
        cg_ok(
            unsafe { SLSClearWindowTags(self.connection, self.id, &mut tags, TAG_BITSET_LEN) },
            "SLSClearWindowTags",
        )
    }

    pub fn order_out(&self) -> Result<()> {
        cg_ok(
            unsafe { SLSOrderWindow(self.connection, self.id, 0, 0) },
            "SLSOrderWindow",
        )
    }

    pub fn reshape_offscreen(&self, bounds: CGRect) -> Result<()> {
        let region = CFRegion::from_rect(&bounds)?;
        cg_ok(
            unsafe { SLSSetWindowShape(self.connection, self.id, -9999., -9999., region.as_ptr()) },
            "SLSSetWindowShape",
        )?;
        // A reshape can replace the buffered window underneath the transparent CA surface.
        self.clear_backing(bounds.size)
    }

    pub fn clear_backing(&self, size: CGSize) -> Result<()> {
        let context = unsafe { SLWindowContextCreate(self.connection, self.id, ptr::null_mut()) };
        let context = NonNull::new(context).ok_or("SLWindowContextCreate returned null")?;
        let context = unsafe { CFRetained::from_raw(context) };
        CGContext::clear_rect(Some(&context), CGRect::new(CGPoint::ZERO, size));
        CGContext::flush(Some(&context));
        drop(context);
        let _ = unsafe { SLSFlushWindowContentRegion(self.connection, self.id, ptr::null_mut()) };
        Ok(())
    }
}

impl Drop for CgsWindow {
    fn drop(&mut self) { let _ = unsafe { SLSReleaseWindow(self.connection, self.id) }; }
}

extern_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = AnyThread]
    struct CAContext;
);

impl CAContext {
    extern_methods!(
        #[unsafe(method(contextWithCGSConnection:options:))]
        #[unsafe(method_family = none)]
        fn with_connection(connection: u32, options: Option<&AnyObject>) -> Option<Retained<Self>>;

        #[unsafe(method(setLayer:))]
        fn set_layer(&self, layer: Option<&CALayer>);

        #[unsafe(method(contextId))]
        #[unsafe(method_family = none)]
        fn context_id(&self) -> u32;

        #[unsafe(method(invalidate))]
        fn invalidate(&self);
    );
}

pub struct WindowSurface {
    connection: i32,
    window_id: u32,
    surface_id: u32,
    context: Retained<CAContext>,
}

impl WindowSurface {
    pub fn new_scaled(window_id: u32, bounds: CGRect, root: &CALayer, scale: f64) -> Result<Self> {
        let connection = *G_CONNECTION;
        let context = CAContext::with_connection(connection as u32, None)
            .ok_or("CAContext creation failed")?;
        context.set_layer(Some(root));

        let mut surface_id = 0;
        let added = unsafe { SLSAddSurface(connection, window_id, &mut surface_id) };
        if added != CGError::Success || surface_id == 0 {
            context.set_layer(None);
            context.invalidate();
            return Err(format!("SLSAddSurface failed ({added:?})").into());
        }

        let surface = Self {
            connection,
            window_id,
            surface_id,
            context,
        };
        cg_ok(
            unsafe {
                SLSBindSurface(
                    connection,
                    window_id,
                    surface_id,
                    0x4,
                    0,
                    surface.context.context_id(),
                )
            },
            "SLSBindSurface",
        )?;
        cg_ok(
            unsafe { SLSSetSurfaceBounds(connection, window_id, surface_id, bounds) },
            "SLSSetSurfaceBounds",
        )?;
        cg_ok(
            unsafe { SLSSetSurfaceResolution(connection, window_id, surface_id, scale) },
            "SLSSetSurfaceResolution",
        )?;
        cg_ok(
            unsafe { SLSSetSurfaceOpacity(connection, window_id, surface_id, false) },
            "SLSSetSurfaceOpacity",
        )?;
        if let Some(color_space) = CGColorSpace::new_device_rgb() {
            let _ = unsafe {
                SLSSetSurfaceColorSpace(
                    connection,
                    window_id,
                    surface_id,
                    CFRetained::as_ptr(&color_space).as_ptr(),
                )
            };
        }
        cg_ok(
            unsafe { SLSOrderSurface(connection, window_id, surface_id, 1, 0) },
            "SLSOrderSurface",
        )?;
        Ok(surface)
    }

    pub fn resize_direct(&self, bounds: CGRect) -> Result<()> {
        cg_ok(
            unsafe {
                SLSSetSurfaceBounds(self.connection, self.window_id, self.surface_id, bounds)
            },
            "SLSSetSurfaceBounds",
        )?;
        unsafe { SLSFlushSurface(self.connection, self.window_id, self.surface_id, 0) };
        Ok(())
    }

    pub fn set_bounds_in(&self, transaction: &super::Transaction, bounds: CGRect) {
        transaction.set_surface_bounds(self.window_id, self.surface_id, bounds);
    }

    pub fn set_scale(&self, scale: f64) -> Result<()> {
        cg_ok(
            unsafe {
                SLSSetSurfaceResolution(self.connection, self.window_id, self.surface_id, scale)
            },
            "SLSSetSurfaceResolution",
        )
    }
}

impl Drop for WindowSurface {
    fn drop(&mut self) {
        let _ = unsafe { SLSRemoveSurface(self.connection, self.window_id, self.surface_id) };
        self.context.set_layer(None);
        self.context.invalidate();
    }
}

pub struct LayerTransaction {
    flush: bool,
}

impl LayerTransaction {
    pub fn disabled() -> Self {
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        Self { flush: false }
    }

    pub fn flush_on_commit(mut self) -> Self {
        self.flush = true;
        self
    }
}

impl Drop for LayerTransaction {
    fn drop(&mut self) {
        CATransaction::commit();
        if self.flush {
            CATransaction::flush();
        }
    }
}

#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    fn SLSDisableUpdate(cid: i32) -> CGError;
    fn SLSReenableUpdate(cid: i32) -> CGError;
    fn SLSSetWindowShape(cid: i32, wid: u32, x: f32, y: f32, shape: *mut CFType) -> CGError;
    fn SLSFlushSurface(cid: i32, wid: u32, sid: u32, options: c_int) -> CGError;
    fn SLSMainConnectionID() -> i32;
    fn SLSNewWindowWithOpaqueShapeAndContext(
        cid: i32,
        r#type: c_int,
        region: *mut CFType,
        opaque_region: *mut CFType,
        options: c_int,
        tags: *mut u64,
        x: f32,
        y: f32,
        tag_count: c_int,
        out_wid: *mut u32,
        context: *mut c_void,
    ) -> CGError;
    fn SLSReleaseWindow(cid: i32, wid: u32) -> CGError;
    fn SLSWindowSetShadowProperties(wid: u32, properties: *const CFDictionary) -> CGError;
    fn SLSSetWindowResolution(cid: i32, wid: u32, resolution: f64) -> CGError;
    fn SLSSetWindowLevel(cid: i32, wid: u32, level: c_int) -> CGError;
    fn SLSSetWindowSubLevel(cid: i32, wid: u32, sub_level: c_int) -> CGError;
    fn SLSSetWindowOpacity(cid: i32, wid: u32, opaque: bool) -> CGError;
    fn SLSOrderWindow(cid: i32, wid: u32, order: c_int, relative_to: u32) -> CGError;
    fn SLSSetWindowProperty(cid: i32, wid: u32, key: &CFString, value: &CFType) -> CGError;
    fn SLSSetWindowTags(cid: i32, wid: u32, tags: *mut u64, tag_count: c_int) -> CGError;
    fn SLSClearWindowTags(cid: i32, wid: u32, tags: *mut u64, tag_count: c_int) -> CGError;
    fn CGSNewRegionWithRect(rect: *const CGRect, region: *mut *mut CFType) -> CGError;
    fn CGRegionCreateEmptyRegion() -> *mut CFType;
    fn SLWindowContextCreate(cid: i32, wid: u32, options: *mut CFType) -> *mut CGContext;
    fn SLSFlushWindowContentRegion(cid: i32, wid: u32, dirty: *mut c_void) -> CGError;
    fn SLSAddSurface(cid: i32, wid: u32, out_sid: *mut u32) -> CGError;
    fn SLSRemoveSurface(cid: i32, wid: u32, sid: u32) -> CGError;
    fn SLSBindSurface(
        cid: i32,
        wid: u32,
        sid: u32,
        options: c_int,
        unknown: c_int,
        context_id: u32,
    ) -> CGError;
    fn SLSSetSurfaceBounds(cid: i32, wid: u32, sid: u32, bounds: CGRect) -> CGError;
    fn SLSSetSurfaceResolution(cid: i32, wid: u32, sid: u32, resolution: f64) -> CGError;
    fn SLSSetSurfaceOpacity(cid: i32, wid: u32, sid: u32, opaque: bool) -> CGError;
    fn SLSSetSurfaceColorSpace(
        cid: i32,
        wid: u32,
        sid: u32,
        color_space: *mut CGColorSpace,
    ) -> CGError;
    fn SLSOrderSurface(cid: i32, wid: u32, sid: u32, order: c_int, relative_to: u32) -> CGError;
}
