// SPDX-License-Identifier: Apache-2.0

#ifndef TESTING
    #include "async_i2c.h"
    #include "driver_init.h"
    #include <hal_atomic.h>
    #include <hardfault.h>
    #include <hpl_i2c_m_async.h>
    #include <string.h>
    #include <util.h>

static struct _i2c_m_async_device _device;
static uint8_t _buffer[1557];
static volatile int32_t _status;
static uint16_t _bitrate = 1000;
static size_t _length;

extern void rust_async_i2c_wake(void);

static void _done(struct _i2c_m_async_device* device)
{
    device->service.msg.buffer = NULL;
    _status = 0;
    rust_async_i2c_wake();
}

static void _error(struct _i2c_m_async_device* device, int32_t status)
{
    device->service.msg.buffer = NULL;
    _status = status == I2C_NACK ? -1 : -2;
    rust_async_i2c_wake();
}

void async_i2c_init(void)
{
    if (_i2c_m_async_init(&_device, SERCOM5) != 0) {
        Abort("I2C init failed");
    }
    _device.cb.tx_complete = _done;
    _device.cb.rx_complete = _done;
    _device.cb.error = _error;
    // Keep ATECC's generated 1 MHz baud configuration; restore negotiated OPTIGA rates after reset.
    if (_bitrate != 1000 && _i2c_m_async_set_baudrate(&_device, 0, _bitrate) != 0) {
        Abort("I2C baudrate failed");
    }
    if (_i2c_m_async_enable(&_device) != 0) {
        Abort("I2C enable failed");
    }
}

int32_t async_i2c_set_bitrate(uint16_t khz)
{
    if (khz < 100 || khz > 1000) {
        return -1;
    }
    if (_bitrate == khz) {
        return 0;
    }
    _bitrate = khz;
    _i2c_m_async_disable(&_device);
    int32_t result = _i2c_m_async_set_baudrate(&_device, 0, khz);
    _i2c_m_async_enable(&_device);
    NVIC_EnableIRQ(SERCOM5_0_IRQn);
    return result;
}

int32_t async_i2c_start(uint8_t address, const uint8_t* data, size_t len, bool read, bool stop)
{
    if (address >= 128 || len == 0 || len > sizeof(_buffer)) {
        return -1;
    }
    int32_t result;
    CRITICAL_SECTION_ENTER();
    _length = len;
    if (!read) {
        memcpy(_buffer, data, len);
    }
    struct _i2c_m_msg msg = {
        .addr = address,
        .len = (int32_t)len,
        .buffer = _buffer,
        .flags = I2C_M_SEVEN | (read ? I2C_M_RD : 0) | (stop ? I2C_M_STOP : 0),
    };
    _status = 1;
    result = _i2c_m_async_transfer(&_device, &msg);
    if (result == 0) {
        _i2c_m_async_set_irq_state(&_device, I2C_M_ASYNC_DEVICE_TX_COMPLETE, true);
        _i2c_m_async_set_irq_state(&_device, I2C_M_ASYNC_DEVICE_ERROR, true);
    }
    CRITICAL_SECTION_LEAVE();
    return result;
}

int32_t async_i2c_status(void)
{
    return _status;
}

void async_i2c_result(uint8_t* data, size_t len)
{
    if (_status != 0 || len > _length) {
        Abort("Invalid I2C result");
    }
    if (len != 0) {
        memcpy(data, _buffer, len);
    }
    util_zero(_buffer, sizeof(_buffer));
    _length = 0;
}

void async_i2c_cancel(void)
{
    CRITICAL_SECTION_ENTER();
    SERCOM5->I2CM.INTENCLR.reg = SERCOM_I2CM_INTENCLR_MASK;
    for (IRQn_Type irq = SERCOM5_0_IRQn; irq <= SERCOM5_3_IRQn; irq++) {
        NVIC_DisableIRQ(irq);
        NVIC_ClearPendingIRQ(irq);
    }
    _i2c_m_async_deinit(&_device);
    memset(&_device, 0, sizeof(_device));
    util_zero(_buffer, sizeof(_buffer));
    _length = 0;
    _status = 0;
    async_i2c_init();
    CRITICAL_SECTION_LEAVE();
}

void async_i2c_wake(bool low)
{
    if (low) {
        gpio_set_pin_level(PIN_I2C_SDA, 0);
        gpio_set_pin_direction(PIN_I2C_SDA, GPIO_DIRECTION_OUT);
        gpio_set_pin_function(PIN_I2C_SDA, GPIO_PIN_FUNCTION_OFF);
    } else {
        gpio_set_pin_level(PIN_I2C_SDA, 1);
        gpio_set_pin_direction(PIN_I2C_SDA, GPIO_DIRECTION_OFF);
        gpio_set_pin_pull_mode(PIN_I2C_SDA, GPIO_PULL_OFF);
        gpio_set_pin_function(PIN_I2C_SDA, PINMUX_PA23D_SERCOM5_PAD0);
    }
}

void SERCOM5_0_Handler(void)
{
    _i2c_m_async_irq_handler(&_device);
}
void SERCOM5_1_Handler(void)
{
    _i2c_m_async_irq_handler(&_device);
}
void SERCOM5_2_Handler(void)
{
    _i2c_m_async_irq_handler(&_device);
}
void SERCOM5_3_Handler(void)
{
    _i2c_m_async_irq_handler(&_device);
}
#else
typedef int make_iso_compilers_happy;
#endif
