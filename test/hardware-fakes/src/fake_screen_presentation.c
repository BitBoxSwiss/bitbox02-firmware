// SPDX-License-Identifier: Apache-2.0

#include <screen.h>

// The simulator draws directly into its framebuffer.
static uint32_t _completed_frames;

bool screen_present(void)
{
    _completed_frames++;
    return true;
}

void screen_present_blocking(void) {}

uint32_t screen_completed_frames(void)
{
    return _completed_frames;
}

void screen_set_brightness(uint8_t value)
{
    (void)value;
}
