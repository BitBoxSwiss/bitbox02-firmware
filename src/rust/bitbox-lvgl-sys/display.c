// SPDX-License-Identifier: Apache-2.0

#include <lvgl.h>
#include <src/core/lv_refr_private.h>
#include <src/display/lv_display_private.h>

#if LV_USE_NEMA_GFX
bool bitbox_nema_frame_failed(void);
void bitbox_nema_frame_recovered(void);
void bitbox_nema_log_failure(void);
#endif

bool bitbox_lvgl_flush_allowed(void)
{
#if LV_USE_NEMA_GFX
    return !bitbox_nema_frame_failed();
#else
    return true;
#endif
}

void bitbox_lvgl_refresh(lv_display_t* display)
{
    lv_anim_refr_now();
    lv_display_t* previous = lv_display_get_default();
    lv_display_set_default(display);
#if LV_USE_NEMA_GFX
    lv_draw_buf_t* back = display->buf_act;
#endif
    // lv_refr_now skips displays whose refresh timer was deleted.
    lv_display_refr_timer(lv_display_get_refr_timer(display));
#if LV_USE_NEMA_GFX
    if (bitbox_nema_frame_failed()) {
        // LVGL swapped buffers even though the failed frame wasn't presented.
        display->buf_act = back;
        lv_ll_clear(&display->sync_areas);
        const lv_area_t full = {
            .x1 = 0,
            .y1 = 0,
            .x2 = lv_display_get_horizontal_resolution(display) - 1,
            .y2 = lv_display_get_vertical_resolution(display) - 1,
        };
        lv_inv_area(display, &full);
        bitbox_nema_frame_recovered();
        lv_display_refr_timer(lv_display_get_refr_timer(display));
    }
    bitbox_nema_log_failure();
#endif
    if (previous != display) {
        lv_display_set_default(previous);
    }
}
