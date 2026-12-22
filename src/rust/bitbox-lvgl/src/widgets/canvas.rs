// SPDX-License-Identifier: Apache-2.0

use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::NonNull;

use super::image::ImageExt;
use super::util;
use crate::class::LvClass;
use crate::{LvColor, LvColor32, LvColorFormat, LvHandle, LvImageDsc, LvObj, LvOpa, class, ffi};

pub type LvCanvas = LvHandle<class::CanvasTag>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LvCanvasCreateError {
    InvalidDimensions,
    CreateFailed,
    EventRegistrationFailed,
}

fn assert_buffer_replaceable(canvas: &(impl CanvasExt + ?Sized)) {
    // A QR widget owns its square I1 buffer, even when accessed through an LvCanvas.
    assert!(!unsafe { ffi::lv_obj_has_class(canvas.as_ptr(), class::QrcodeTag::class_ptr()) });
}

fn indexed_bpp(format: u32) -> Option<u32> {
    match format {
        cf if cf == LvColorFormat::LV_COLOR_FORMAT_I1 as u32 => Some(1),
        cf if cf == LvColorFormat::LV_COLOR_FORMAT_I2 as u32 => Some(2),
        cf if cf == LvColorFormat::LV_COLOR_FORMAT_I4 as u32 => Some(4),
        cf if cf == LvColorFormat::LV_COLOR_FORMAT_I8 as u32 => Some(8),
        _ => None,
    }
}

pub trait CanvasExt: ImageExt {
    /// # Safety
    /// `buf` must point to writable storage large enough for the declared canvas dimensions and
    /// color format, and that storage must remain valid for as long as LVGL can render from the
    /// canvas. While registered, the backing memory must not be freed or repurposed.
    unsafe fn set_buffer_raw<T: ?Sized>(
        &self,
        buf: &'static mut T,
        width: i32,
        height: i32,
        color_format: LvColorFormat,
    ) {
        assert_buffer_replaceable(self);
        unsafe {
            ffi::lv_canvas_set_buffer(
                self.as_ptr(),
                buf as *mut T as *mut c_void,
                width,
                height,
                color_format,
            )
        }
    }

    /// # Safety
    /// `draw_buf` must be a fully initialized LVGL draw buffer whose handlers and backing storage
    /// remain valid for as long as the canvas uses it. Neither the draw buffer nor the underlying
    /// pixel storage may be freed or repurposed while registered on the canvas.
    unsafe fn set_draw_buf_raw(&self, draw_buf: &'static mut ffi::lv_draw_buf_t) {
        assert_buffer_replaceable(self);
        unsafe { ffi::lv_canvas_set_draw_buf(self.as_ptr(), draw_buf) }
    }

    fn set_px(&self, x: i32, y: i32, color: LvColor, opa: LvOpa) {
        unsafe { ffi::lv_canvas_set_px(self.as_ptr(), x, y, color, opa) }
    }

    fn set_palette(&self, index: u8, color: LvColor32) {
        // LVGL writes the palette entry without checking its index.
        let draw_buf = self.get_draw_buf().expect("canvas has no draw buffer");
        let bpp =
            indexed_bpp(unsafe { draw_buf.as_ref() }.header.cf()).expect("canvas has no palette");
        assert!(u16::from(index) < 1 << bpp, "invalid palette index");
        unsafe { ffi::lv_canvas_set_palette(self.as_ptr(), index, color) }
    }

    fn get_draw_buf(&self) -> Option<NonNull<ffi::lv_draw_buf_t>> {
        NonNull::new(unsafe { ffi::lv_canvas_get_draw_buf(self.as_ptr()) })
    }

    fn get_px(&self, x: i32, y: i32) -> LvColor32 {
        let Some(buf) = self.get_draw_buf() else {
            return LvColor32::default();
        };
        let buf = unsafe { buf.as_ref() };
        // LVGL's canvas getter only handles non-indexed formats.
        let Some(bpp) = indexed_bpp(buf.header.cf()) else {
            return unsafe { ffi::lv_canvas_get_px(self.as_ptr(), x, y) };
        };
        let (x, y) = (x as u32, y as u32);
        if x >= buf.header.w() || y >= buf.header.h() {
            return LvColor32::default();
        }
        let byte = unsafe { *ffi::lv_draw_buf_goto_xy(buf, x, y).cast::<u8>() };
        let shift = 8 - bpp - (x * bpp % 8);
        let index = (byte >> shift) & (u8::MAX >> (8 - bpp));
        unsafe { *buf.data.cast::<LvColor32>().add(usize::from(index)) }
    }

    fn get_image(&self) -> Option<NonNull<LvImageDsc>> {
        NonNull::new(unsafe { ffi::lv_canvas_get_image(self.as_ptr()) })
    }

    fn get_buf(&self) -> *const c_void {
        unsafe { ffi::lv_canvas_get_buf(self.as_ptr()) }
    }
}

impl LvHandle<class::CanvasTag> {
    pub fn new(
        parent: &LvHandle<impl class::LvClass>,
        data: Vec<[u8; 4]>,
        width: u32,
        height: u32,
    ) -> Result<Self, LvCanvasCreateError> {
        let Ok(width_i32) = i32::try_from(width) else {
            return Err(LvCanvasCreateError::InvalidDimensions);
        };
        let Ok(height_i32) = i32::try_from(height) else {
            return Err(LvCanvasCreateError::InvalidDimensions);
        };
        let Some(pixel_count) = width.checked_mul(height) else {
            return Err(LvCanvasCreateError::InvalidDimensions);
        };
        let Ok(pixel_count) = usize::try_from(pixel_count) else {
            return Err(LvCanvasCreateError::InvalidDimensions);
        };
        if data.len() != pixel_count {
            return Err(LvCanvasCreateError::InvalidDimensions);
        }
        let Some(canvas) = NonNull::new(unsafe { ffi::lv_canvas_create(parent.as_ptr()) }) else {
            return Err(LvCanvasCreateError::CreateFailed);
        };
        let canvas = LvHandle::from_ptr(canvas);

        let attachment = util::attach_to_object(&canvas, data)
            .map_err(|_| LvCanvasCreateError::EventRegistrationFailed)?;

        unsafe {
            ffi::lv_canvas_set_buffer(
                canvas.as_ptr(),
                (*attachment.as_ptr()).as_ptr() as *mut c_void,
                width_i32,
                height_i32,
                ffi::lv_color_format_t::LV_COLOR_FORMAT_ARGB8888,
            )
        };

        Ok(canvas)
    }

    pub fn to_obj(self) -> LvObj {
        self.cast()
    }
}

impl CanvasExt for LvHandle<class::CanvasTag> {}
impl CanvasExt for LvHandle<class::QrcodeTag> {}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::{LvDisplay, LvQrcode, ObjExt};
    use alloc::boxed::Box;
    use std::panic::catch_unwind;

    #[test]
    fn test_set_buffer_raw_rejects_qrcode() {
        let _lock = crate::test_util::lock_and_init();
        let display = LvDisplay::new(16, 16).unwrap();
        let screen = display.screen_active().unwrap();
        let qr = LvQrcode::new(&screen, 50, b"abc").unwrap();
        let original = qr.get_draw_buf();
        let format = LvColorFormat::LV_COLOR_FORMAT_ARGB8888;
        let pixels = Box::into_raw(Box::new([0u32; 2]));
        assert!(catch_unwind(|| unsafe { qr.set_buffer_raw(&mut *pixels, 2, 1, format) }).is_err());

        let canvas = qr.try_downcast::<class::CanvasTag>().unwrap();
        let replacement = unsafe { ffi::lv_draw_buf_create(2, 1, format, 0) };
        assert!(!replacement.is_null());
        assert!(catch_unwind(|| unsafe { canvas.set_draw_buf_raw(&mut *replacement) }).is_err());
        assert_eq!(canvas.get_draw_buf(), original);
        unsafe {
            canvas.delete();
            ffi::lv_draw_buf_destroy(replacement);
            drop(Box::from_raw(pixels));
            ffi::lv_display_delete(display.as_ptr());
        }
    }

    #[test]
    fn test_set_palette() {
        let _lock = crate::test_util::lock_and_init();
        let display = LvDisplay::new(16, 16).unwrap();
        let screen = display.screen_active().unwrap();
        let qr = LvQrcode::new(&screen, 50, b"abc").unwrap();
        let color = LvColor32 {
            red: 123,
            ..Default::default()
        };
        qr.set_palette(0, color);
        assert_eq!(qr.get_px(3, 3).red, 123);
        assert!(catch_unwind(|| qr.set_palette(2, color)).is_err());

        let canvas = qr.try_downcast::<class::CanvasTag>().unwrap();
        canvas.set_palette(1, color);
        assert_eq!(canvas.get_px(4, 4).red, 123);
        assert!(catch_unwind(|| canvas.set_palette(u8::MAX, color)).is_err());
        let rgb = LvCanvas::new(&screen, alloc::vec![[0; 4]], 1, 1).unwrap();
        assert!(catch_unwind(|| rgb.set_palette(0, color)).is_err());
        unsafe {
            canvas.delete();
            rgb.delete();
            ffi::lv_display_delete(display.as_ptr());
        }
    }
}
