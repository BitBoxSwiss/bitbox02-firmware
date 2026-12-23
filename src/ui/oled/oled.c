/**
 * \file
 *
 * \brief SSD1306 OLED display controller driver.
 *
 * Copyright (c) 2013-2015 Atmel Corporation. All rights reserved.
 *
 * \asf_license_start
 *
 * \page License
 *
 * Redistribution and use in source and binary forms, with or without
 * modification, are permitted provided that the following conditions are met:
 *
 * 1. Redistributions of source code must retain the above copyright notice,
 *    this list of conditions and the following disclaimer.
 *
 * 2. Redistributions in binary form must reproduce the above copyright notice,
 *    this list of conditions and the following disclaimer in the documentation
 *    and/or other materials provided with the distribution.
 *
 * 3. The name of Atmel may not be used to endorse or promote products derived
 *    from this software without specific prior written permission.
 *
 * 4. This software may only be redistributed and used in connection with an
 *    Atmel microcontroller product.
 *
 * THIS SOFTWARE IS PROVIDED BY ATMEL "AS IS" AND ANY EXPRESS OR IMPLIED
 * WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF
 * MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NON-INFRINGEMENT ARE
 * EXPRESSLY AND SPECIFICALLY DISCLAIMED. IN NO EVENT SHALL ATMEL BE LIABLE FOR
 * ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
 * DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS
 * OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
 * HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT,
 * STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN
 * ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
 * POSSIBILITY OF SUCH DAMAGE.
 *
 * \asf_license_stop
 *
 */
/*
 * Support and FAQ: visit <a href="http://www.atmel.com/design-support/">Atmel Support</a>
 */
// SPDX-License-Identifier: Apache-2.0

// We use two screens:
// 1. BitBox02 controller SH1107:
//    The actual size of the GDDR is something like 128x128. But our display only uses the middle 64
//    columns. The start column is 32 and end column is 95.
// 2. BitBox02 (second screen) controller SSD1312

#include "oled.h"

#include "oled_commands.h"
#include "oled_spi.h"
#include <driver_init.h>
#include <hpl_dmac_config.h>
#include <memory/memory_shared.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#define OLED_CMD_SET_DISPLAY_ON 0xAF

static void _sh1107_set_pixel(int16_t x, int16_t y, uint8_t c);
static void _ssd1312_set_pixel(int16_t x, int16_t y, uint8_t c);

typedef struct {
    uint8_t page_size;
    oled_pixel_fn_t set_pixel;
    const oled_command_set_t* commands;
} oled_config_t;

static const oled_config_t _sh1107 = {
    .page_size = 64,
    .set_pixel = _sh1107_set_pixel,
    .commands = &sh1107_commands,
};

static const oled_config_t _ssd1312 = {
    .page_size = 128,
    .set_pixel = _ssd1312_set_pixel,
    .commands = &ssd1312_commands,
};

static uint8_t _buffer[OLED_FRAME_SIZE];
static struct {
    const oled_config_t* display;
    uint8_t* draw_buffer;
    volatile bool enabled;
#if CONF_DMAC_ENABLE
    uint8_t next_page;
    const uint8_t* send_buffer;
    volatile uint32_t completed_frames;
#endif
} _state = {
    .display = &_sh1107,
    .draw_buffer = _buffer,
};

static void _write_commands(const oled_commands_t* commands)
{
    oled_spi_write_commands(commands->data, commands->len);
}

void oled_init(void)
{
    if (_state.enabled) {
        return;
    }
    _state.display = memory_get_screen_type() == MEMORY_SCREEN_TYPE_SSD1312 ? &_ssd1312 : &_sh1107;
    // DC-DC OFF
    gpio_set_pin_level(PIN_OLED_ON, 0);
    delay_us(5);

    // Hard reset OLED display controller
    gpio_set_pin_level(PIN_OLED_RES, 0);
    delay_us(5);
    gpio_set_pin_level(PIN_OLED_RES, 1);
    delay_us(5);

    _write_commands(&_state.display->commands->init);
    oled_clear_buffer();
    oled_send_buffer();
    oled_spi_write_cmd(OLED_CMD_SET_DISPLAY_ON);

    delay_ms(100);

    // DC-DC ON
    gpio_set_pin_level(PIN_OLED_ON, 1);
    _state.enabled = true;
}

static void _select_page(uint8_t page)
{
    // Explicitly set column address to 0 during initialization and screen updates to resolve
    // intermittent ~20px horizontal offset and wrapping, which was experienced on one Nova
    // device so far. This fixes the symptom, not the underlying issue, as we expect the column
    // address to be correct if all bytes arrive at the screen.
    const uint8_t commands[] = {0xb0 | page, 0x00, 0x10};
    oled_spi_write_commands(commands, sizeof(commands));
}

void oled_send_buffer(void)
{
    const uint8_t size = _state.display->page_size;
    for (size_t offset = 0; offset < OLED_FRAME_SIZE; offset += size) {
        _select_page(offset / size);
        oled_spi_write_data(_state.draw_buffer + offset, size);
    }
}

#if CONF_DMAC_ENABLE
uint32_t oled_completed_frames(void)
{
    return _state.completed_frames;
}

static void _send_next_page(void)
{
    const uint8_t size = _state.display->page_size;
    const size_t offset = _state.next_page * size;
    if (offset == OLED_FRAME_SIZE) {
        _state.completed_frames++;
        return;
    }
    _select_page(_state.next_page++);
    oled_spi_write_data_async(_state.send_buffer + offset, size, _send_next_page);
}

bool oled_present(void)
{
    // Keep the second buffer out of blocking-only builds.
    static uint8_t second_buffer[OLED_FRAME_SIZE];
    if (oled_spi_busy()) {
        return false;
    }
    _state.send_buffer = _state.draw_buffer;
    _state.draw_buffer = _state.send_buffer == _buffer ? second_buffer : _buffer;
    _state.next_page = 0;
    _send_next_page();
    return true;
}
#endif

void oled_clear_buffer(void)
{
    memset(_state.draw_buffer, 0, OLED_FRAME_SIZE);
}

void oled_mirror(bool mirror)
{
    const oled_command_set_t* commands = _state.display->commands;
    _write_commands(mirror ? &commands->mirrored : &commands->normal);
}

static inline bool _in_bounds(int16_t x, int16_t y)
{
    return x >= 0 && x < 128 && y >= 0 && y < 64;
}

static inline void _set_pixel(size_t index, uint8_t mask, uint8_t c)
{
    if (c) {
        _state.draw_buffer[index] |= mask;
    } else {
        _state.draw_buffer[index] &= ~mask;
    }
}

// A byte covers eight horizontal pixels on the SH1107 and eight vertical pixels on the SSD1312.
static void _sh1107_set_pixel(int16_t x, int16_t y, uint8_t c)
{
    if (_in_bounds(x, y)) {
        _set_pixel((x / 8) * _sh1107.page_size + y, 1U << (x % 8), c);
    }
}

static void _ssd1312_set_pixel(int16_t x, int16_t y, uint8_t c)
{
    if (_in_bounds(x, y)) {
        _set_pixel((y / 8) * _ssd1312.page_size + x, 1U << (y % 8), c);
    }
}

oled_pixel_fn_t oled_get_pixel_fn(void)
{
    return _state.display->set_pixel;
}

void oled_set_pixel(int16_t x, int16_t y, uint8_t c)
{
    _state.display->set_pixel(x, y, c);
}

void oled_off(void)
{
    if (!_state.enabled) {
        return;
    }
    oled_spi_write_cmd(OLED_CMD_SET_DISPLAY_OFF);
    // OFF VCC
    gpio_set_pin_level(PIN_OLED_ON, 0);
    _state.enabled = false;
}

void oled_set_brightness(uint8_t value)
{
    // brightness uses the same command on all displays 0x81.
    oled_spi_write_cmd_with_param(0x81, value);
}
