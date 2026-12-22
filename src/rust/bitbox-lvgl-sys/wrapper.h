// SPDX-License-Identifier: Apache-2.0

#include <lvgl.h>
#include <src/image/lv_image_decoder_private.h>
#include <src/misc/lv_text_private.h>

typedef enum {
    BITBOX_LVGL_REFRESH_OK,
    BITBOX_LVGL_DMA2D_TIMEOUT,
    BITBOX_LVGL_DMA2D_TRANSFER_ERROR,
    BITBOX_LVGL_DMA2D_CONFIG_ERROR,
    BITBOX_LVGL_DMA2D_STILL_BUSY,
} bitbox_lvgl_refresh_result_t;

void bitbox_lvgl_init(void);
bitbox_lvgl_refresh_result_t bitbox_lvgl_refresh(lv_display_t* display);

extern const lv_obj_class_t bitbox_lv_label_class;
extern const lv_obj_class_t bitbox_lv_textarea_class;
extern const lv_obj_class_t bitbox_lv_keyboard_class;

extern const lv_font_t inter_regular_24;
extern const lv_font_t inter_regular_32;
extern const lv_font_t inter_regular_48;
extern const lv_font_t inter_medium_20;
extern const lv_font_t inter_medium_32;
extern const lv_font_t inter_bold_32;
extern const lv_font_t inter_bold_48;
extern const lv_font_t jetbrains_mono_regular_32;
extern const lv_font_t jetbrains_mono_bold_48;
