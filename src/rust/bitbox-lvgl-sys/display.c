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

static lv_result_t _open_image(lv_image_decoder_t* decoder, lv_image_decoder_dsc_t* dsc)
{
    // NemaGFX can use the QR canvas directly. Enabling LV_BIN_DECODER_RAM_LOAD would
    // also expand it to a full ARGB image in the software fallback, exceeding the LVGL heap.
    if (dsc->args.use_indexed && !dsc->args.premultiply && !dsc->args.stride_align &&
        dsc->src_type == LV_IMAGE_SRC_VARIABLE && dsc->header.cf == LV_COLOR_FORMAT_I1 &&
        (dsc->header.flags & LV_IMAGE_FLAGS_ALLOCATED) &&
        !(dsc->header.flags & LV_IMAGE_FLAGS_COMPRESSED)) {
        dsc->decoded = dsc->src;
        return LV_RESULT_OK;
    }
    return lv_bin_decoder_open(decoder, dsc);
}

void bitbox_lvgl_init(void)
{
#if LV_USE_DRAW_DMA2D
    bitbox_dma2d_configure();
#endif
#if LV_USE_NEMA_GFX
    bitbox_nema_configure();
#endif
    lv_init();
    for (lv_image_decoder_t* decoder = lv_image_decoder_get_next(NULL); decoder != NULL;
         decoder = lv_image_decoder_get_next(decoder)) {
        if (decoder->open_cb == lv_bin_decoder_open) {
            lv_image_decoder_set_open_cb(decoder, _open_image);
            break;
        }
    }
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
