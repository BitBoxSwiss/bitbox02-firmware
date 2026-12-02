// SPDX-License-Identifier: Apache-2.0

#include "wrapper.h"

#if LV_USE_DRAW_DMA2D
void bitbox_dma2d_configure(void);
bitbox_lvgl_refresh_result_t bitbox_dma2d_take_result(void);
#endif

#if LV_USE_NEMA_GFX
void bitbox_nema_configure(void);
void bitbox_nema_log_failure(void);
#endif

void bitbox_lvgl_init(void)
{
#if LV_USE_DRAW_DMA2D
    bitbox_dma2d_configure();
#endif
#if LV_USE_NEMA_GFX
    bitbox_nema_configure();
#endif
    lv_init();
}

bitbox_lvgl_refresh_result_t bitbox_lvgl_refresh(lv_display_t* display)
{
    lv_refr_now(display);
#if LV_USE_NEMA_GFX
    bitbox_nema_log_failure();
#endif
#if LV_USE_DRAW_DMA2D
    return bitbox_dma2d_take_result();
#else
    return BITBOX_LVGL_REFRESH_OK;
#endif
}
