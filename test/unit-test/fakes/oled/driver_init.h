// SPDX-License-Identifier: Apache-2.0

#ifndef TEST_OLED_DRIVER_INIT_H
#define TEST_OLED_DRIVER_INIT_H

#include <stdbool.h>
#include <stdint.h>

extern bool interrupts_masked;

enum { PIN_OLED_CS, PIN_OLED_CMD, PIN_OLED_ON, PIN_OLED_RES, PIN_SPI_CLK, PIN_SPI_MOSI };
void gpio_set_pin_level(int pin, bool level);
void fake_spi_write(uint8_t value);
uint8_t fake_spi_flags(void);

#define delay_us(us) ((void)0)
#define delay_ms(ms) ((void)0)
#define SERCOM3 NULL
#define gpio_set_pin_direction(pin, direction) ((void)0)
#define gpio_set_pin_function(pin, function) ((void)0)
#define gpio_set_pin_pull_mode(pin, mode) ((void)0)
#define hri_gclk_write_PCHCTRL_reg(hw, channel, value) ((void)0)
#define hri_mclk_set_APBBMASK_SERCOM3_bit(hw) ((void)0)
#define hri_sercomspi_wait_for_sync(hw, mask) ((void)0)
#define hri_sercomspi_clear_CTRLB_RXEN_bit(hw) ((void)0)
#define SERCOM_SPI_INTFLAG_TXC 1
#define SERCOM_SPI_INTFLAG_DRE 2
#define hri_sercomspi_read_INTFLAG_reg(hw) fake_spi_flags()
#define hri_sercomspi_write_DATA_reg(hw, value) fake_spi_write(value)
#define hri_dmac_get_CHCTRLA_ENABLE_bit(hw, channel) false
#define hri_dmac_get_CHINTFLAG_TERR_bit(hw, channel) false
#define hri_dmac_clear_CHINTFLAG_reg(hw, channel, flags) ((void)0)
#define __DMB() ((void)0)
#define __get_IPSR() 0
#define __get_PRIMASK() interrupts_masked
#define NVIC_DisableIRQ(irq) ((void)0)
#define NVIC_ClearPendingIRQ(irq) ((void)0)
#define NVIC_EnableIRQ(irq) ((void)0)

#endif
