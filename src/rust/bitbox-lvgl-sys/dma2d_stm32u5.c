// SPDX-License-Identifier: Apache-2.0

#include <src/draw/dma2d/lv_draw_dma2d.h>
#include <stm32u5xx_hal.h>

#define TRANSFER_FLAGS (DMA2D_ISR_TCIF | DMA2D_ISR_TEIF | DMA2D_ISR_CEIF)
#define TRANSFER_INTERRUPTS (DMA2D_CR_TCIE | DMA2D_CR_TEIE | DMA2D_CR_CEIE)

static volatile uint32_t transfer_status;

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
    DMA2D->AMTCR = 0;
    NVIC_EnableIRQ(DMA2D_IRQn);
}

static void deinit(void)
{
    NVIC_DisableIRQ(DMA2D_IRQn);
    __HAL_RCC_DMA2D_CLK_DISABLE();
}

static _Noreturn void transfer_failed(void)
{
    NVIC_DisableIRQ(DMA2D_IRQn);
    __HAL_RCC_DMA2D_FORCE_RESET();
    __HAL_RCC_DMA2D_RELEASE_RESET();
    __DSB();
    LV_LOG_ERROR("DMA2D transfer failed or timed out: 0x%lx", (unsigned long)transfer_status);
    while (1) {
        __WFE();
    }
}

static void prepare(void)
{
    transfer_status = 0;
    DMA2D->IFCR = TRANSFER_FLAGS;
    NVIC_ClearPendingIRQ(DMA2D_IRQn);
}

static void wait(void)
{
    __DSB();

    uint32_t start = HAL_GetTick();
    while (transfer_status == 0) {
        uint32_t error = DMA2D->ISR & (DMA2D_ISR_TEIF | DMA2D_ISR_CEIF);
        if (error != 0) {
            transfer_status = error;
            transfer_failed();
        }
        if ((uint32_t)(HAL_GetTick() - start) >= 100) {
            transfer_failed();
        }
        __WFE();
    }
    __DSB();
    if (transfer_status != DMA2D_ISR_TCIF || (DMA2D->CR & DMA2D_CR_START) != 0) {
        transfer_failed();
    }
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
