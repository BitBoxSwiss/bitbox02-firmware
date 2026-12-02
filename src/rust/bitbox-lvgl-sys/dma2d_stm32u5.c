// SPDX-License-Identifier: Apache-2.0

#include "wrapper.h"
#include <src/draw/dma2d/lv_draw_dma2d.h>
#include <stm32u5xx_hal.h>

#define TRANSFER_FLAGS (DMA2D_ISR_TCIF | DMA2D_ISR_TEIF | DMA2D_ISR_CEIF)
#define TRANSFER_INTERRUPTS (DMA2D_CR_TCIE | DMA2D_CR_TEIE | DMA2D_CR_CEIE)

static volatile uint32_t transfer_status;
static bitbox_lvgl_refresh_result_t refresh_result;

// cortex-m-rt uses the PAC interrupt name for its vector table.
void bitbox_dma2d_irq(void) __asm__("DMA2D");

void bitbox_dma2d_irq(void)
{
    uint32_t status = DMA2D->ISR & TRANSFER_FLAGS;
    if (status != 0) {
        DMA2D->CR &= ~TRANSFER_INTERRUPTS;
        DMA2D->IFCR = status;
        transfer_status = status;
        __SEV();
    }
    __DSB();
}

static void init(void)
{
    NVIC_DisableIRQ(DMA2D_IRQn);
    __HAL_RCC_DMA2D_CLK_ENABLE();
    __HAL_RCC_DMA2D_FORCE_RESET();
    __HAL_RCC_DMA2D_RELEASE_RESET();
    __DSB();
    NVIC_ClearPendingIRQ(DMA2D_IRQn);
    transfer_status = 0;
    refresh_result = BITBOX_LVGL_REFRESH_OK;
    DMA2D->AMTCR = 0;
    NVIC_EnableIRQ(DMA2D_IRQn);
}

static void deinit(void)
{
    NVIC_DisableIRQ(DMA2D_IRQn);
    __HAL_RCC_DMA2D_CLK_DISABLE();
}

static lv_result_t transfer_failed(bitbox_lvgl_refresh_result_t error)
{
    // The decoder can release its source buffer as soon as wait returns.
    NVIC_DisableIRQ(DMA2D_IRQn);
    __HAL_RCC_DMA2D_FORCE_RESET();
    __DSB();
    NVIC_ClearPendingIRQ(DMA2D_IRQn);
    refresh_result = error;
    return LV_RESULT_INVALID;
}

bitbox_lvgl_refresh_result_t bitbox_dma2d_take_result(void)
{
    bitbox_lvgl_refresh_result_t result = refresh_result;
    refresh_result = BITBOX_LVGL_REFRESH_OK;
    return result;
}

static void prepare(void)
{
    transfer_status = 0;
    DMA2D->IFCR = TRANSFER_FLAGS;
    NVIC_ClearPendingIRQ(DMA2D_IRQn);
}

static lv_result_t wait(void)
{
    __DSB();

    uint32_t start = HAL_GetTick();
    while (transfer_status == 0) {
        uint32_t error = DMA2D->ISR & (DMA2D_ISR_TEIF | DMA2D_ISR_CEIF);
        if (error != 0) {
            transfer_status = error;
            break;
        }
        if ((uint32_t)(HAL_GetTick() - start) >= 100) {
            break;
        }
        __WFE();
    }
    __DSB();
    uint32_t status = transfer_status;
    if (status == 0) {
        return transfer_failed(BITBOX_LVGL_DMA2D_TIMEOUT);
    }
    if ((status & DMA2D_ISR_CEIF) != 0) {
        return transfer_failed(BITBOX_LVGL_DMA2D_CONFIG_ERROR);
    }
    if (status != DMA2D_ISR_TCIF) {
        return transfer_failed(BITBOX_LVGL_DMA2D_TRANSFER_ERROR);
    }
    if ((DMA2D->CR & DMA2D_CR_START) != 0) {
        return transfer_failed(BITBOX_LVGL_DMA2D_STILL_BUSY);
    }
    return LV_RESULT_OK;
}

void bitbox_dma2d_configure(void)
{
    const lv_draw_dma2d_platform_t platform = {
        .init_cb = init,
        .deinit_cb = deinit,
        .prepare_cb = prepare,
        .wait_cb = wait,
    };
    lv_draw_dma2d_set_platform(&platform);
}
