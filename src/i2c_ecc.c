// SPDX-License-Identifier: Apache-2.0

#ifndef TESTING

    #include "i2c_ecc.h"
    #include "atecc/wake.h"
    #include "driver_init.h"
    #include "util.h"
    #include <string.h>

uint8_t i2c_ecc_read(uint8_t* rxdata, uint32_t rxlen)
{
    struct _i2c_m_msg packet;
    uint8_t retries = I2C_ECC_RETRIES;
    int32_t r;

    packet.addr = I2C_ECC_ADDR >> 1;
    packet.len = (int32_t)rxlen;
    packet.buffer = rxdata;
    packet.flags = I2C_M_SEVEN | I2C_M_RD | I2C_M_STOP;

    do {
        r = i2c_m_sync_transfer(&I2C_0, &packet);
        delay_ms(I2C_ECC_RETRY_DELAY);
    } while (retries-- && r != I2C_OK);

    return (r == I2C_OK ? 0 : 1);
}

uint8_t i2c_ecc_write(uint8_t* txdata, uint32_t txlen)
{
    struct _i2c_m_msg packet;
    uint8_t retries = I2C_ECC_RETRIES;
    int32_t r;

    packet.addr = I2C_ECC_ADDR >> 1;
    packet.len = (int32_t)txlen;
    packet.buffer = txdata;
    packet.flags = I2C_M_SEVEN | I2C_M_STOP;

    do {
        r = i2c_m_sync_transfer(&I2C_0, &packet);
        delay_ms(I2C_ECC_RETRY_DELAY);
    } while (retries-- && r != I2C_OK);

    return (r == I2C_OK ? 0 : 1);
}

uint8_t i2c_ecc_idle(void)
{
    uint8_t cmd = I2C_ECC_CHIP_IDLE;
    return i2c_ecc_write(&cmd, 1);
}

uint8_t i2c_ecc_sleep(void)
{
    uint8_t cmd = I2C_ECC_CHIP_SLEEP;
    return i2c_ecc_write(&cmd, 1);
}

uint8_t i2c_ecc_wake(void)
{
    uint8_t buf[] = {0x00, 0x00, 0x00, 0x00};
    uint8_t expected[] = {0x04, I2C_ECC_WAKE, 0x33, 0x43};

    atecc_wake_pulse();
    delay_us(I2C_ECC_TWHI);

    // Read wake up reply
    i2c_ecc_read(buf, sizeof(buf));

    if (!MEMEQ(buf, expected, 4)) {
        return I2C_ECC_ERR_I2C;
    }

    return I2C_ECC_WAKE;
}
#else
typedef int make_iso_compilers_happy;
#endif
