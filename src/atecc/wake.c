// SPDX-License-Identifier: Apache-2.0

#include "wake.h"
#include <driver_init.h>

void atecc_wake_pulse(void)
{
    // Hold SDA low for tWLO (minimum 60 us).
    gpio_set_pin_level(PIN_I2C_SDA, 0);
    gpio_set_pin_direction(PIN_I2C_SDA, GPIO_DIRECTION_OUT);
    gpio_set_pin_function(PIN_I2C_SDA, GPIO_PIN_FUNCTION_OFF);
    delay_us(70);

    // Return SDA to I2C control before yielding for tWHI.
    gpio_set_pin_level(PIN_I2C_SDA, 1);
    gpio_set_pin_direction(PIN_I2C_SDA, GPIO_DIRECTION_OFF);
    gpio_set_pin_pull_mode(PIN_I2C_SDA, GPIO_PULL_OFF);
    gpio_set_pin_function(PIN_I2C_SDA, PINMUX_PA23D_SERCOM5_PAD0);
}
