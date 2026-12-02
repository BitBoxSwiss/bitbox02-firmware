// SPDX-License-Identifier: Apache-2.0

#include <stm32u5xx_hal.h>

// Bindgen does not emit these cast-based HAL macros directly.
static const uint64_t BITBOX_RCC_PERIPHCLK_DISPLAY = RCC_PERIPHCLK_LTDC | RCC_PERIPHCLK_DSI;
static const uint64_t BITBOX_RCC_PERIPHCLK_LTDC = RCC_PERIPHCLK_LTDC;
static const uint32_t BITBOX_RCC_DSICLKSOURCE_PLL3 = RCC_DSICLKSOURCE_PLL3;
static const uint32_t BITBOX_RCC_LTDCCLKSOURCE_PLL3 = RCC_LTDCCLKSOURCE_PLL3;
