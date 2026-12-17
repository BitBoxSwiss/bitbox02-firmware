// SPDX-License-Identifier: Apache-2.0

#ifndef _OLED_SPI_H_
#define _OLED_SPI_H_

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void oled_spi_write_commands(const uint8_t* buf, uint16_t len);
void oled_spi_write_data(const uint8_t* buf, uint16_t len);

/*
 * Write single byte command
 */
void oled_spi_write_cmd(uint8_t command);

/*
 * Write double byte command
 */
void oled_spi_write_cmd_with_param(uint8_t command, uint8_t value);

#endif
