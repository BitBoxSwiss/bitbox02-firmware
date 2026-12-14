// SPDX-License-Identifier: Apache-2.0

#include "driver_init.h"

fake_sercom_t fake_sercom;
uint8_t fake_intflag_at_start;
struct i2c_m_async_desc* fake_i2c;
uint32_t fake_bitrate;
delay_callback_t fake_timeout;
bool fake_start_error;

void delay_init_ms(delay_t* self, uint32_t ms, delay_callback_t cb, void* user_data)
{
    fake_timeout = cb;
}

void delay_cancel(const delay_t* self)
{
    fake_timeout = NULL;
}

int32_t i2c_m_async_init(struct i2c_m_async_desc* device, void* hw)
{
    fake_i2c = device;
    device->device.hw = hw;
    fake_bitrate = 0;
    return 0;
}

int32_t i2c_m_async_deinit(struct i2c_m_async_desc* device)
{
    fake_i2c = NULL;
    return 0;
}

int32_t i2c_m_async_enable(struct i2c_m_async_desc* device)
{
    return 0;
}

int32_t i2c_m_async_disable(struct i2c_m_async_desc* device)
{
    return 0;
}

int32_t i2c_m_async_set_baudrate(struct i2c_m_async_desc* device, uint32_t clock, uint32_t bitrate)
{
    fake_bitrate = bitrate;
    return 0;
}

int32_t i2c_m_async_register_callback(
    struct i2c_m_async_desc* device,
    enum i2c_m_async_callback_type type,
    FUNC_PTR callback)
{
    switch (type) {
    case I2C_M_ASYNC_ERROR:
        device->i2c_cb.error = (i2c_error_cb_t)callback;
        break;
    case I2C_M_ASYNC_TX_COMPLETE:
        device->i2c_cb.tx_complete = (i2c_complete_cb_t)callback;
        break;
    case I2C_M_ASYNC_RX_COMPLETE:
        device->i2c_cb.rx_complete = (i2c_complete_cb_t)callback;
        break;
    default:
        return ERR_INVALID_ARG;
    }
    return 0;
}

int32_t i2c_m_async_transfer(struct i2c_m_async_desc* device, struct _i2c_m_msg* msg)
{
    fake_intflag_at_start = fake_sercom.I2CM.INTFLAG.reg;
    if (fake_start_error) {
        return ERR_IO;
    }
    device->device.service.msg = *msg;
    return 0;
}
