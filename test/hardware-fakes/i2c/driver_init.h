// SPDX-License-Identifier: Apache-2.0

#pragma once

#include <delay.h>
#include <hal_i2c_m_async.h>

typedef int IRQn_Type;
#define SERCOM5_0_IRQn 0
#define SERCOM5_3_IRQn 3
#define SERCOM_I2CM_INTENCLR_MASK 0x83
#define SERCOM_I2CM_INTENSET_MASK 0x83
#define SERCOM_I2CM_INTFLAG_MB 0x01
#define SERCOM_I2CM_INTFLAG_ERROR 0x80
#define SERCOM_I2CM_STATUS_BUSSTATE_Msk 0x30
#define SERCOM_I2CM_STATUS_BUSSTATE(value) ((value) << 4)
#define SERCOM_I2CM_CTRLB_CMD(value) ((value) << 16)
#define SERCOM_I2CM_SYNCBUSY_SYSOP 0x04
#define SERCOM5 (&fake_sercom)
#define NVIC_DisableIRQ(irq) ((void)(irq))
#define NVIC_ClearPendingIRQ(irq) ((void)(irq))
#define CRITICAL_SECTION_ENTER()
#define CRITICAL_SECTION_LEAVE()

enum {
    PIN_I2C_SDA = 23,
    GPIO_DIRECTION_OUT,
    GPIO_DIRECTION_OFF,
    GPIO_PIN_FUNCTION_OFF,
    GPIO_PULL_OFF,
    PINMUX_PA23D_SERCOM5_PAD0,
};

void fake_gpio_set(int pin, const char* attribute, int value);
#define gpio_set_pin_level(pin, level) fake_gpio_set(pin, "level", level)
#define gpio_set_pin_direction(pin, direction) fake_gpio_set(pin, "direction", direction)
#define gpio_set_pin_function(pin, function) fake_gpio_set(pin, "function", function)
#define gpio_set_pin_pull_mode(pin, mode) fake_gpio_set(pin, "pull", mode)
void delay_us(uint16_t us);

typedef struct {
    struct {
        struct {
            uint8_t reg;
        } INTENSET, INTENCLR, INTFLAG;
        struct {
            uint16_t reg;
        } STATUS;
        struct {
            uint32_t reg;
        } CTRLB, SYNCBUSY;
    } I2CM;
} fake_sercom_t;

extern fake_sercom_t fake_sercom;
extern uint8_t fake_intflag_at_start;

static inline void hri_sercomi2cm_clear_interrupt_ERROR_bit(fake_sercom_t* hw)
{
    hw->I2CM.INTFLAG.reg &= ~SERCOM_I2CM_INTFLAG_ERROR;
}

extern struct i2c_m_async_desc* fake_i2c;
extern uint32_t fake_bitrate;
extern delay_callback_t fake_timeout;
extern bool fake_start_error;
