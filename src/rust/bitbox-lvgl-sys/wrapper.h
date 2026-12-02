// SPDX-License-Identifier: Apache-2.0

#include <lvgl.h>
#include <src/misc/lv_text_private.h>

void bitbox_lvgl_refresh(lv_display_t* display);
bool bitbox_lvgl_flush_allowed(void);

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
