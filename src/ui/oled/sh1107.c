// SPDX-License-Identifier: Apache-2.0

#include "oled_commands.h"

// In page addressing mode the column advances automatically after each byte.
#define SH1107_CMD_SET_PAGE_ADDRESSING_MODE 0x20

// Double byte command steps from 0 to 255.
#define SH1107_CMD_SET_CONTRAST_CONTROL(value) 0x81, (value)

#define SH1107_CMD_SET_SEGMENT_RE_MAP_NORMAL 0xA0
#define SH1107_CMD_SET_SEGMENT_RE_MAP_REVERSE 0xA1

// Double byte command steps 1 (0x00) to 128 (0x7F)
#define SH1107_CMD_SET_MULTIPLEX_RATIO(value) 0xA8, (value)

#define SH1107_CMD_ENTIRE_DISPLAY_AND_GDDRAM_ON 0xA4
#define SH1107_CMD_ENTIRE_DISPLAY_ON 0xA5

#define SH1107_CMD_SET_NORMAL_DISPLAY 0xA6
#define SH1107_CMD_SET_INVERSE_DISPLAY 0xA7

// Double byte command steps 0x00 to 0x7F
#define SH1107_CMD_SET_DISPLAY_OFFSET(value) 0xD3, (value)

// Double byte command (0x80 to 0x8F)
// Bit 0: 0 disable, 1 enable
// Bit 1-3: 0-7 switch frequency
#define SH1107_CMD_SET_DC_DC_MODE(value) 0xAD, (value)

#define SH1107_CMD_SET_COM_OUTPUT_SCAN_UP 0xC0
#define SH1107_CMD_SET_COM_OUTPUT_SCAN_DOWN 0xC8

// Double byte command
#define SH1107_CMD_SET_DISPLAY_CLOCK_DIVIDE_RATIO(value) 0xD5, (value)

// Double byte command
#define SH1107_CMD_SET_PRE_CHARGE_PERIOD(value) 0xD9, (value)

// Double byte command
#define SH1107_CMD_SET_VCOMH_DESELECT_LEVEL(value) 0xDB, (value)

// Specify column address to determine the initial display line or COM0
// Double byte command (0x00 to 0x7F)
#define SH1107_CMD_SET_DISPLAY_START_LINE 0xDC

static const uint8_t _init_commands[] = {
    OLED_CMD_SET_DISPLAY_OFF,
    SH1107_CMD_SET_CONTRAST_CONTROL(0xff),
    SH1107_CMD_SET_PAGE_ADDRESSING_MODE,
    SH1107_CMD_SET_SEGMENT_RE_MAP_REVERSE,
    SH1107_CMD_SET_COM_OUTPUT_SCAN_UP,
    SH1107_CMD_SET_NORMAL_DISPLAY,
    SH1107_CMD_SET_MULTIPLEX_RATIO(0x3f),
    // Shift the columns by 96 when display is in non-mirrored orientation
    SH1107_CMD_SET_DISPLAY_OFFSET(0x60),
    SH1107_CMD_SET_DISPLAY_CLOCK_DIVIDE_RATIO(0xf0),
    SH1107_CMD_SET_PRE_CHARGE_PERIOD(0x22),
    SH1107_CMD_SET_VCOMH_DESELECT_LEVEL(0x35),
    SH1107_CMD_SET_DC_DC_MODE(0x8a),
    SH1107_CMD_ENTIRE_DISPLAY_AND_GDDRAM_ON,
};

static const uint8_t _normal[] = {
    SH1107_CMD_SET_SEGMENT_RE_MAP_REVERSE,
    SH1107_CMD_SET_COM_OUTPUT_SCAN_UP,
    SH1107_CMD_SET_DISPLAY_OFFSET(0x60),
};

static const uint8_t _mirrored[] = {
    SH1107_CMD_SET_SEGMENT_RE_MAP_NORMAL,
    SH1107_CMD_SET_COM_OUTPUT_SCAN_DOWN,
    // Shift the columns by 32 when display is in mirrored orientation
    SH1107_CMD_SET_DISPLAY_OFFSET(0x20),
};

const oled_command_set_t sh1107_commands = {
    .init = {_init_commands, sizeof(_init_commands)},
    .normal = {_normal, sizeof(_normal)},
    .mirrored = {_mirrored, sizeof(_mirrored)},
};
