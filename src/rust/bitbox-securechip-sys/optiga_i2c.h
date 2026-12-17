// SPDX-License-Identifier: Apache-2.0

#pragma once

#include <stdbool.h>
#include <stdint.h>

typedef struct {
    uint8_t* data;
    uint16_t length;
    uint8_t address;
    bool read;
    uint32_t delay_us;
    uint16_t status;
} bb_optiga_i2c_request_t;

bb_optiga_i2c_request_t bb_optiga_i2c_init(void);
bb_optiga_i2c_request_t bb_optiga_i2c_advance(bool success, uint32_t now_ms);
