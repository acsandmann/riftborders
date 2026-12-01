use crate::{Result, skylight::OwnWindow};
use cgs::compositor::{CgsWindow, G_CONNECTION};
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_core_foundation::{CFRetained, CFType, CGRect};
use objc2_quartz_core::CALayer;
use std::{ffi::c_void, ptr::NonNull};

#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    fn CGSNewRegionWithRect(rect: &CGRect, region: *mut *mut CFType) -> i32;
    fn CGRegionCreateEmptyRegion() -> *mut CFType;
    fn SLSNewWindowWithOpaqueShapeAndContext(
        cid: i32,
        kind: i32,
        shape: &CFType,
        opaque: &CFType,
        options: i32,
        tags: &u64,
        x: f32,
        y: f32,
        tag_bits: i32,
        id: &mut u32,
        context: *mut c_void,
    ) -> i32;
    fn SLSReleaseWindow(cid: i32, id: u32) -> i32;
}

type Attach = unsafe extern "C" fn(i32, u32, &AnyObject) -> i32;

fn layer_attachment() -> Option<Attach> {
    static ATTACH: std::sync::OnceLock<Option<Attach>> = std::sync::OnceLock::new();
    *ATTACH.get_or_init(|| unsafe {
        let function = libc::dlsym(libc::RTLD_DEFAULT, c"SLSSetWindowLayerContext".as_ptr());
        (!function.is_null()).then(|| std::mem::transmute::<*mut c_void, Attach>(function))
    })
}

pub fn supported() -> bool {
    layer_attachment().is_some() && AnyClass::get(c"CAContext").is_some()
}

pub(super) struct LayerWindow {
    pub(super) window: CgsWindow,
    context: Retained<AnyObject>,
    _own: OwnWindow,
}

impl LayerWindow {
    pub(super) fn new(frame: CGRect, layer: &CALayer) -> Result<Self> {
        let attach = layer_attachment().ok_or("SkyLight direct layer contexts are unavailable")?;
        unsafe {
            let mut raw = std::ptr::null_mut();
            if CGSNewRegionWithRect(&frame, &mut raw) != 0 {
                return Err("cannot create border region".into());
            }
            let shape = CFRetained::from_raw(NonNull::new(raw).ok_or("missing border region")?);
            let opaque = CFRetained::from_raw(
                NonNull::new(CGRegionCreateEmptyRegion()).ok_or("missing empty region")?,
            );
            let class = AnyClass::get(c"CAContext")
                .ok_or("Core Animation layer contexts are unavailable")?;
            let context: Option<Retained<AnyObject>> = msg_send![
                class, contextWithCGSConnection: *G_CONNECTION as u32,
                options: Option::<&AnyObject>::None
            ];
            let context = context.ok_or("cannot create a border layer context")?;
            let mut id = 0;
            let status = SLSNewWindowWithOpaqueShapeAndContext(
                *G_CONNECTION,
                5,
                &shape,
                &opaque,
                13 | (1 << 18),
                &((1 << 1) | (1 << 9) | (1 << 16) | (1 << 18)),
                -9999.,
                -9999.,
                64,
                &mut id,
                std::ptr::null_mut(),
            );
            if status != 0 || id == 0 {
                return Err(format!("cannot create layer window ({status})").into());
            }
            let native = Self {
                window: CgsWindow::from_existing(id),
                context,
                _own: OwnWindow::new(id),
            };
            let _: () = msg_send![&native.context, setLayer: layer];
            let status = attach(*G_CONNECTION, id, &native.context);
            if status != 0 {
                return Err(format!("cannot attach border layer ({status})").into());
            }
            native.window.set_opacity(false)?;
            native.window.disable_shadow();
            Ok(native)
        }
    }
}
impl Drop for LayerWindow {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&self.context, setLayer: Option::<&CALayer>::None];
            let _: () = msg_send![&self.context, invalidate];
            SLSReleaseWindow(*G_CONNECTION, self.window.id());
        }
    }
}
