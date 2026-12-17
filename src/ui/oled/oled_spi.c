// SPDX-License-Identifier: Apache-2.0

#include "oled_spi.h"
#include "driver_init.h"

static void _finish_write(void)
{
    // DMA completion only means the last byte reached the SERCOM data register.
    while (!(hri_sercomspi_read_INTFLAG_reg(SERCOM3) & SERCOM_SPI_INTFLAG_TXC)) {
    }
    gpio_set_pin_level(PIN_OLED_CS, 1);
}

static void _begin_write(bool data)
{
    gpio_set_pin_level(PIN_OLED_CMD, data);
    gpio_set_pin_level(PIN_OLED_CS, 0);
}

static void _write(bool data, const uint8_t* buf, uint16_t len)
{
    _begin_write(data);
    for (size_t i = 0; i < len; i++) {
        while (!(hri_sercomspi_read_INTFLAG_reg(SERCOM3) & SERCOM_SPI_INTFLAG_DRE)) {
        }
        hri_sercomspi_write_DATA_reg(SERCOM3, buf[i]);
    }
    _finish_write();
}

void oled_spi_write_commands(const uint8_t* buf, uint16_t len)
{
    _write(false, buf, len);
}

void oled_spi_write_data(const uint8_t* buf, uint16_t len)
{
    _write(true, buf, len);
}

void oled_spi_write_cmd(uint8_t command)
{
    _write(false, &command, 1);
}

void oled_spi_write_cmd_with_param(uint8_t command, uint8_t value)
{
    const uint8_t buf[] = {command, value};
    _write(false, buf, sizeof(buf));
}
