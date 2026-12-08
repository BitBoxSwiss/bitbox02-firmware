// SPDX-License-Identifier: Apache-2.0

#ifndef ASYNC_I2C_H
#define ASYNC_I2C_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void async_i2c_init(void);
int32_t async_i2c_set_bitrate(uint16_t khz);
int32_t async_i2c_start(uint8_t address, const uint8_t* data, size_t len, bool read, bool stop);
int32_t async_i2c_status(void);
void async_i2c_result(uint8_t* data, size_t len);
void async_i2c_cancel(void);
void async_i2c_wake(bool low);
#endif
