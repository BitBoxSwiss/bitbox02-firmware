// SPDX-License-Identifier: Apache-2.0

use core::ptr::NonNull;

use super::canvas::LvCanvas;
use crate::{ImageExt, LvHandle, LvObj, ObjExt, class, ffi};

pub type LvQrcode = LvHandle<class::QrcodeTag>;

impl LvHandle<class::QrcodeTag> {
    /// Encodes `data` in byte mode with at least medium error correction. The modules are
    /// centered and scaled by the largest whole factor that fits the square bitmap.
    pub fn new(parent: &LvHandle<impl class::LvClass>, size: i32, data: &[u8]) -> Option<Self> {
        // LVGL allocates using unsigned dimensions and stores them in 16-bit fields.
        if !(1..=i32::from(u16::MAX)).contains(&size) {
            return None;
        }
        let len = u32::try_from(data.len()).ok()?;
        let qr = Self::from_ptr(NonNull::new(unsafe {
            ffi::lv_qrcode_create(parent.as_ptr())
        })?);
        unsafe { ffi::lv_qrcode_set_size(qr.as_ptr(), size) };
        // A failed allocation leaves the default bitmap in place.
        if qr.get_src_width() != size
            || qr.get_src_height() != size
            || unsafe { ffi::lv_qrcode_update(qr.as_ptr(), data.as_ptr().cast(), len) }
                != ffi::lv_result_t::LV_RESULT_OK
        {
            unsafe { qr.delete() };
            return None;
        }
        Some(qr)
    }

    pub fn to_canvas(self) -> LvCanvas {
        self.cast()
    }

    pub fn to_obj(self) -> LvObj {
        self.cast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CanvasExt, LvColor32};

    #[test]
    fn test_new_invalid_size_or_data() {
        let _lock = crate::test_util::lock_and_init();
        let display = crate::LvDisplay::new(16, 16).unwrap();
        let parent = LvObj::with_parent(&display.screen_active().unwrap()).unwrap();
        // An 800px I1 bitmap alone exceeds the 64 KiB LVGL heap.
        for size in [-1, 0, 800, i32::from(u16::MAX) + 1, i32::MAX] {
            assert!(LvQrcode::new(&parent, size, b"abc").is_none());
        }
        // 300 bytes need more than 50 modules per side.
        assert!(LvQrcode::new(&parent, 50, &[0; 300]).is_none());
        assert!(parent.child(0).is_none());
        unsafe {
            parent.delete();
            ffi::lv_display_delete(display.as_ptr());
        }
    }

    #[test]
    fn test_new_image_decoders() {
        let _lock = crate::test_util::lock_and_init();
        let display = crate::LvDisplay::new(480, 800).unwrap();
        let screen = display.screen_active().unwrap();
        let qrcode =
            LvQrcode::new(&screen, 180, b"bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4").unwrap();
        assert_eq!(
            (qrcode.get_src_width(), qrcode.get_src_height()),
            (180, 180)
        );

        let src = unsafe { ffi::lv_image_get_src(qrcode.as_ptr()) };
        let args = ffi::lv_image_decoder_args_t {
            use_indexed: true,
            ..Default::default()
        };
        let mut dsc = ffi::lv_image_decoder_dsc_t::default();
        unsafe {
            assert_eq!(
                ffi::lv_image_decoder_open(&mut dsc, src, &args),
                ffi::lv_result_t::LV_RESULT_OK
            );
            assert_eq!(
                dsc.decoded,
                qrcode.get_draw_buf().unwrap().as_ptr().cast_const()
            );
            ffi::lv_image_decoder_close(&mut dsc);

            assert_eq!(
                ffi::lv_image_decoder_open(&mut dsc, src, core::ptr::null()),
                ffi::lv_result_t::LV_RESULT_OK
            );
            assert!(dsc.decoded.is_null());
            let area = ffi::lv_area_t {
                x1: 0,
                y1: 0,
                x2: 179,
                y2: 179,
            };
            let mut row = ffi::lv_area_t {
                y1: ffi::LV_COORD_MIN,
                ..Default::default()
            };
            assert_eq!(
                ffi::lv_image_decoder_get_area(&mut dsc, &area, &mut row),
                ffi::lv_result_t::LV_RESULT_OK
            );
            assert_eq!((row.y1, row.y2), (0, 0));
            ffi::lv_image_decoder_close(&mut dsc);
            qrcode.delete();
            ffi::lv_display_delete(display.as_ptr());
        }
    }

    #[test]
    fn test_new() {
        let _lock = crate::test_util::lock_and_init();
        let display = crate::LvDisplay::new(16, 16).unwrap();
        let screen = display.screen_active().unwrap();
        // "abc" needs the smallest code, 21 modules: 2px per module with a 4px margin.
        let qrcode = LvQrcode::new(&screen, 50, b"abc").unwrap();
        let rgba = |c: LvColor32| (c.red, c.green, c.blue, c.alpha);
        let light = (255, 255, 255, 255);
        let dark = (0, 0, 0, 255);
        assert_eq!(rgba(qrcode.get_px(3, 3)), light);
        let module = |column, row| rgba(qrcode.get_px(4 + 2 * column, 4 + 2 * row));
        // The finder pattern in the top left corner: a dark ring around a dark center.
        assert_eq!(module(0, 0), dark);
        assert_eq!(module(6, 6), dark);
        assert_eq!(module(1, 1), light);
        assert_eq!(module(3, 3), dark);
        assert_eq!(module(7, 7), light);

        let canvas = qrcode.to_canvas();
        assert_eq!(rgba(canvas.get_px(4, 4)), dark);
        assert_eq!(rgba(canvas.get_px(-1, 0)), (0, 0, 0, 0));
        assert_eq!(rgba(canvas.get_px(0, 50)), (0, 0, 0, 0));
        unsafe {
            canvas.delete();
            ffi::lv_display_delete(display.as_ptr());
        }
    }
}
