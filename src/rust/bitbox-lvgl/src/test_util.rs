// SPDX-License-Identifier: Apache-2.0

extern crate std;

use crate::{CanvasExt, LvColor32, LvColorFormat, ffi};
use std::sync::{Mutex, MutexGuard, Once};

static LVGL_TEST_LOCK: Mutex<()> = Mutex::new(());
static INIT: Once = Once::new();

pub(crate) fn lock_and_init() -> MutexGuard<'static, ()> {
    let lock = LVGL_TEST_LOCK.lock().unwrap();
    INIT.call_once(crate::system::init);
    lock
}

pub(crate) fn get_i1_px(canvas: &impl CanvasExt, x: i32, y: i32) -> LvColor32 {
    let buf = unsafe { canvas.get_draw_buf().unwrap().as_ref() };
    assert_eq!(buf.header.cf(), LvColorFormat::LV_COLOR_FORMAT_I1 as u32);
    let (x, y) = (x as u32, y as u32);
    if x >= buf.header.w() || y >= buf.header.h() {
        return LvColor32::default();
    }
    let byte = unsafe { *ffi::lv_draw_buf_goto_xy(buf, x, y).cast::<u8>() };
    let index = (byte >> (7 - x % 8)) & 1;
    unsafe { *buf.data.cast::<LvColor32>().add(usize::from(index)) }
}
