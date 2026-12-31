// SPDX-License-Identifier: Apache-2.0

#ifndef _OLED_COMMANDS_H_
#define _OLED_COMMANDS_H_

#include <stdint.h>

#define OLED_CMD_SET_DISPLAY_OFF 0xAE

typedef struct {
    const uint8_t* data;
    uint16_t len;
} oled_commands_t;

typedef struct {
    oled_commands_t init;
    oled_commands_t normal;
    oled_commands_t mirrored;
} oled_command_set_t;

extern const oled_command_set_t sh1107_commands;
extern const oled_command_set_t ssd1312_commands;

#endif
