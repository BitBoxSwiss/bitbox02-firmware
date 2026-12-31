// SPDX-License-Identifier: Apache-2.0

//! LVGL animations for moving and fading widgets.
//!
//! The animation holds a raw pointer to the widget, but LVGL deletes an object's running
//! animations when the object is deleted, so the pointer cannot dangle.

use alloc::boxed::Box;
use core::ffi::c_void;
use core::num::NonZeroU16;

use crate::{LvOpa, LvPart, ObjExt, ffi};

unsafe extern "C" fn set_translate_x(var: *mut c_void, value: i32) {
    unsafe { ffi::lv_obj_set_style_translate_x(var.cast(), value, 0) };
}

unsafe extern "C" fn set_translate_y(var: *mut c_void, value: i32) {
    unsafe { ffi::lv_obj_set_style_translate_y(var.cast(), value, 0) };
}

fn animation(
    obj: &(impl ObjExt + ?Sized),
    exec_cb: unsafe extern "C" fn(*mut c_void, i32),
    from: i32,
    to: i32,
    duration_ms: u32,
) -> ffi::lv_anim_t {
    let mut anim = ffi::lv_anim_t::default();
    unsafe {
        ffi::lv_anim_init(&mut anim);
        ffi::lv_anim_set_var(&mut anim, obj.as_ptr().cast());
        ffi::lv_anim_set_exec_cb(&mut anim, Some(exec_cb));
        ffi::lv_anim_set_values(&mut anim, from, to);
        ffi::lv_anim_set_duration(&mut anim, duration_ms);
    }
    anim
}

/// Animates `obj`'s translate style from `from` to `to` (x, y pairs) over `duration_ms`, easing
/// out. The translate is set to `from` immediately, so the first rendered frame is already at
/// the start position. Starting a new translate animation on the same object replaces a running
/// one.
pub fn animate_translate(obj: &impl ObjExt, from: (i32, i32), to: (i32, i32), duration_ms: u32) {
    let start = |exec_cb, from, to| {
        let mut anim = animation(obj, exec_cb, from, to, duration_ms);
        unsafe {
            ffi::lv_anim_set_path_cb(&mut anim, Some(ffi::lv_anim_path_ease_out));
            // `lv_anim_start` copies the descriptor; it also deletes a running animation of the
            // same object and callback, so restarting a move mid-flight is safe.
            ffi::lv_anim_start(&anim);
        }
    };
    obj.set_style_translate_x(from.0, 0);
    obj.set_style_translate_y(from.1, 0);
    start(set_translate_x, from.0, to.0);
    start(set_translate_y, from.1, to.1);
}

unsafe extern "C" fn fade_exec_cb(obj: *mut c_void, opa: i32) {
    unsafe { ffi::lv_obj_set_style_opa(obj.cast(), opa as LvOpa, 0) }
}

unsafe extern "C" fn fade_completed_cb<F: FnOnce()>(anim: *mut ffi::lv_anim_t) {
    let completed = unsafe { &mut *ffi::lv_anim_get_user_data(anim).cast::<Option<F>>() };
    if let Some(completed) = completed.take() {
        completed();
    }
}

unsafe extern "C" fn fade_deleted_cb<F>(anim: *mut ffi::lv_anim_t) {
    drop(unsafe { Box::from_raw(ffi::lv_anim_get_user_data(anim).cast::<Option<F>>()) });
}

pub(crate) fn fade_to<F>(
    obj: &(impl ObjExt + ?Sized),
    opa: LvOpa,
    duration_ms: NonZeroU16,
    completed: F,
) where
    F: FnOnce() + 'static,
{
    let from = unsafe { ffi::lv_obj_get_style_opa(obj.as_ptr(), LvPart::LV_PART_MAIN) };
    let mut anim = animation(
        obj,
        fade_exec_cb,
        from.into(),
        opa.into(),
        duration_ms.get().into(),
    );
    unsafe {
        ffi::lv_anim_set_user_data(&mut anim, Box::into_raw(Box::new(Some(completed))).cast());
        ffi::lv_anim_set_completed_cb(&mut anim, Some(fade_completed_cb::<F>));
        // Also called after completion, and instead of it if the animation is replaced or the
        // object is deleted.
        ffi::lv_anim_set_deleted_cb(&mut anim, Some(fade_deleted_cb::<F>));
        if ffi::lv_anim_start(&anim).is_null() {
            // LV_ASSERT_MALLOC halts in our build. Skip the fade if LVGL returns null.
            obj.set_style_opa(opa, 0);
            fade_completed_cb::<F>(&mut anim);
            fade_deleted_cb::<F>(&mut anim);
        }
    }
}
