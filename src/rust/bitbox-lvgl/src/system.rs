// SPDX-License-Identifier: Apache-2.0

use crate::ffi;

pub fn init() {
    unsafe { ffi::bitbox_lvgl_init() }
}
