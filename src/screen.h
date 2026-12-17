// SPDX-License-Identifier: Apache-2.0

#ifndef _SCREEN_H_
#define _SCREEN_H_

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include <platform_config.h>
#include <ui/ugui/ugui.h>

// TODO: allow updating
extern UG_COLOR screen_front_color;
extern UG_COLOR screen_back_color;

typedef uint8_t slider_location_t;

extern slider_location_t top_slider;
extern slider_location_t bottom_slider;

#define SCREEN_WIDTH 128
#define SCREEN_HEIGHT 64

// 0x00 turns the SSD1312 black.
#define SCREEN_BRIGHTNESS_MIN 0x01
#define SCREEN_BRIGHTNESS_MAX 0xFF

void screen_init(
    void (*pixel_fn)(UG_S16, UG_S16, UG_COLOR),
    void (*mirror_fn)(bool),
    void (*clear_fn)(void));
void screen_print_debug(const char* message, int duration);
void screen_sprintf_debug(int duration, const char* fmt, ...) __attribute__((format(printf, 2, 0)));
void screen_print_debug_hex(const uint8_t* bytes, size_t len, int duration);

void screen_splash(void);

void screen_rotate(void);

bool screen_is_upside_down(void);

void screen_clear(void);

// Returns false if the previous frame is still in flight. Success transfers
// ownership of the draw buffer and does not guarantee completion.
bool screen_present(void);

// Wait for the transfer to finish and keep the current draw buffer.
void screen_present_blocking(void);

// Counts completed nonblocking presentations only.
uint32_t screen_completed_frames(void);

void screen_set_brightness(uint8_t value);

#endif
