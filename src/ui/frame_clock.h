// SPDX-License-Identifier: Apache-2.0

#ifndef _UI_FRAME_CLOCK_H_
#define _UI_FRAME_CLOCK_H_

#include "screen_process.h"
#include <hpl_rtc_config.h>
#include <peripheral_clk_config.h>

static inline bool screen_frame_due(uint32_t* last_frame, uint32_t ticks)
{
    // MATCHCLR counts from zero through COMP0. Use absolute time to skip missed frames
    // without accumulating rounding error.
    const uint64_t cycles = (uint64_t)ticks * (CONF_RTC_COMP_VAL + 1);
    const uint32_t frame = cycles * SCREEN_FRAME_RATE / CONF_GCLK_RTC_FREQUENCY;
    if (*last_frame == frame) {
        return false;
    }
    *last_frame = frame;
    return true;
}

#endif
