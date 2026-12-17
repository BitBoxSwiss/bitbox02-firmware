// SPDX-License-Identifier: Apache-2.0

#include "oled_commands.h"

#define SSD1312_CMD_SET_LOW_COL(column) (0x00 | ((column) & 0x0F))
#define SSD1312_CMD_SET_HIGH_COL(column) (0x10 | (((column) >> 4) & 0x07))

// Double byte command
#define SSD1312_CMD_SET_MEMORY_ADDRESSING_MODE(value) 0x20, (value)
#define SSD1312_CMD_SET_COM_PAGE_H_MODE 0x01
#define SSD1312_CMD_SET_PAGE_ADDRESSING_MODE 0x02
#define SSD1312_CMD_SET_SEG_PAGE_H_MODE 0x09

// Triple byte command (second byte start address, third byte end address)
#define SSD1312_CMD_SET_LINE_ADDRESS 0x21

// Triple byte command (second byte start address, third byte end address)
#define SSD1312_CMD_SET_PAGE_ADDRESS 0x22

// Specify column address to determine the initial line (0-63)
#define SSD1312_CMD_SET_DISPLAY_START_LINE(reg) (0x40 | ((reg) & 0x3f))

// Double byte command (0x01-0xff)
#define SSD1312_CMD_SET_CONTRAST_CONTROL(value) 0x81, (value)

#define SSD1312_CMD_SET_SEGMENT_RE_MAP_SEG0_0 0xA0
#define SSD1312_CMD_SET_SEGMENT_RE_MAP_SEG0_128 0xA1

#define SSD1312_CMD_ENTIRE_DISPLAY_AND_GDDRAM_ON 0xA4
#define SSD1312_CMD_ENTIRE_DISPLAY_ON 0xA5

#define SSD1312_CMD_SET_NORMAL_DISPLAY 0xA6
#define SSD1312_CMD_SET_INVERSE_DISPLAY 0xA7

// Double byte command (16 (0x0f) to 64 (0x3f))
#define SSD1312_CMD_SET_MULTIPLEX_RATIO(value) 0xA8, (value)

// Double byte command (0x40 external, 0x50 internal)
#define SSD1312_CMD_SET_IREF(value) 0xAD, (value)

#define SSD1312_CMD_SET_COM_OUTPUT_SCAN_UP 0xC0
#define SSD1312_CMD_SET_COM_OUTPUT_SCAN_DOWN 0xC8

// Double byte command (0x00 to 0x3f)
#define SSD1312_CMD_SET_DISPLAY_OFFSET 0xD3

// Double byte command
#define SSD1312_CMD_SET_DISPLAY_CLOCK_DIVIDE_RATIO(value) 0xD5, (value)

// Double byte command
#define SSD1312_CMD_SET_PRE_CHARGE_PERIOD(value) 0xD9, (value)

// Double byte command
#define SSD1312_CMD_SET_SEG_PINS 0xDA

// Double byte command
#define SSD1312_CMD_SET_VCOMH_SELECT_LEVEL(value) 0xDB, (value)

// Double byte command
#define SSD1312_CMD_SET_CHARGE_PUMP_SETTING 0x8D

static const uint8_t _init_commands[] = {
    SSD1312_CMD_SET_LOW_COL(0),
    SSD1312_CMD_SET_HIGH_COL(0),
    OLED_CMD_SET_DISPLAY_OFF,
    SSD1312_CMD_SET_CONTRAST_CONTROL(0xff),
    SSD1312_CMD_SET_MEMORY_ADDRESSING_MODE(SSD1312_CMD_SET_PAGE_ADDRESSING_MODE),
    SSD1312_CMD_SET_SEGMENT_RE_MAP_SEG0_0,
    SSD1312_CMD_SET_COM_OUTPUT_SCAN_DOWN,
    SSD1312_CMD_SET_NORMAL_DISPLAY,
    SSD1312_CMD_SET_MULTIPLEX_RATIO(0x3f),
    SSD1312_CMD_SET_DISPLAY_CLOCK_DIVIDE_RATIO(0xf0),
    SSD1312_CMD_SET_PRE_CHARGE_PERIOD(0x22),
    SSD1312_CMD_SET_VCOMH_SELECT_LEVEL(0x35),
    SSD1312_CMD_SET_IREF(0x40),
    SSD1312_CMD_ENTIRE_DISPLAY_AND_GDDRAM_ON,
};

static const uint8_t _normal[] = {
    SSD1312_CMD_SET_SEGMENT_RE_MAP_SEG0_0,
    SSD1312_CMD_SET_COM_OUTPUT_SCAN_DOWN,
};

static const uint8_t _mirrored[] = {
    SSD1312_CMD_SET_SEGMENT_RE_MAP_SEG0_128,
    SSD1312_CMD_SET_COM_OUTPUT_SCAN_UP,
};

const oled_command_set_t ssd1312_commands = {
    .init = {_init_commands, sizeof(_init_commands)},
    .normal = {_normal, sizeof(_normal)},
    .mirrored = {_mirrored, sizeof(_mirrored)},
};
