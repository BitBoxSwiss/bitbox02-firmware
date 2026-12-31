// SPDX-License-Identifier: Apache-2.0

#ifndef _I2C_ECC_H_
#define _I2C_ECC_H_

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// i2c_ecc_poll returns these values to Rust.
typedef enum {
    I2C_ECC_ERROR = -2,
    I2C_ECC_NACK = -1,
    I2C_ECC_OK = 0,
    I2C_ECC_BUSY = 1,
} i2c_ecc_result_t;

bool i2c_ecc_init(void);
void i2c_ecc_deinit(void);
bool i2c_ecc_start(uint8_t address, const uint8_t* tx, size_t len);
int32_t i2c_ecc_poll(uint8_t* rx, size_t len);
void i2c_ecc_cancel(void);

#endif
