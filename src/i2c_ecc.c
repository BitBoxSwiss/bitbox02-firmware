// SPDX-License-Identifier: Apache-2.0

#ifndef TESTING

    #include "i2c_ecc.h"
    #include "driver_init.h"
    #include "hardfault.h"
    #include "util.h"
    #include <hal_i2c_m_async.h>
    #include <rust/rust.h>
    #include <string.h>

static struct i2c_m_async_desc _device;
// Interrupts must never retain a pointer into a cancellable Rust future.
static uint8_t _buffer[256];
static volatile i2c_ecc_result_t _status;

static void _disable_interrupts(void)
{
    // An error and a data interrupt can both be pending for the same transfer.
    SERCOM5->I2CM.INTENCLR.reg = SERCOM_I2CM_INTENCLR_MASK;
    for (IRQn_Type irq = SERCOM5_0_IRQn; irq <= SERCOM5_3_IRQn; irq++) {
        NVIC_ClearPendingIRQ(irq);
    }
}

static void _finish(struct i2c_m_async_desc* desc, i2c_ecc_result_t status)
{
    _disable_interrupts();
    desc->device.service.msg.buffer = NULL;
    _status = status;
    rust_i2c_ecc_wake();
}

static void _done(struct i2c_m_async_desc* desc)
{
    _finish(desc, I2C_ECC_OK);
}

static void _error(struct i2c_m_async_desc* desc, int32_t status)
{
    _finish(desc, status == I2C_NACK ? I2C_ECC_NACK : I2C_ECC_ERROR);
}

bool i2c_ecc_init(void)
{
    if (i2c_m_async_init(&_device, SERCOM5) != 0) {
        i2c_ecc_deinit();
        return false;
    }
    i2c_m_async_register_callback(&_device, I2C_M_ASYNC_TX_COMPLETE, (FUNC_PTR)_done);
    i2c_m_async_register_callback(&_device, I2C_M_ASYNC_RX_COMPLETE, (FUNC_PTR)_done);
    i2c_m_async_register_callback(&_device, I2C_M_ASYNC_ERROR, (FUNC_PTR)_error);
    if (i2c_m_async_enable(&_device) != 0) {
        i2c_ecc_deinit();
        return false;
    }
    _disable_interrupts();
    return true;
}

void i2c_ecc_deinit(void)
{
    if (_device.device.hw == NULL) {
        return;
    }
    CRITICAL_SECTION_ENTER();
    _disable_interrupts();
    for (IRQn_Type irq = SERCOM5_0_IRQn; irq <= SERCOM5_3_IRQn; irq++) {
        NVIC_DisableIRQ(irq);
    }
    i2c_m_async_deinit(&_device);
    memset(&_device, 0, sizeof(_device));
    util_zero(_buffer, sizeof(_buffer));
    _status = I2C_ECC_OK;
    CRITICAL_SECTION_LEAVE();
}

static void _stop_cancelled_write(void)
{
    // Resetting during an ACK can leave SDA held low. At 1 MHz allow one byte plus STOP.
    bool stop_sent = false;
    for (unsigned i = 0; i < 25; i++) {
        uint8_t flags = SERCOM5->I2CM.INTFLAG.reg;
        uint16_t state = SERCOM5->I2CM.STATUS.reg & SERCOM_I2CM_STATUS_BUSSTATE_Msk;
        if (flags & SERCOM_I2CM_INTFLAG_ERROR) {
            break;
        }
        if (!stop_sent && (flags & SERCOM_I2CM_INTFLAG_MB) &&
            state == SERCOM_I2CM_STATUS_BUSSTATE(2)) {
            // The HAL STOP helper waits indefinitely for synchronization.
            SERCOM5->I2CM.CTRLB.reg |= SERCOM_I2CM_CTRLB_CMD(3);
            stop_sent = true;
        } else if (
            stop_sent && state == SERCOM_I2CM_STATUS_BUSSTATE(1) &&
            !(SERCOM5->I2CM.SYNCBUSY.reg & SERCOM_I2CM_SYNCBUSY_SYSOP)) {
            return;
        }
        delay_us(1);
    }
}

void i2c_ecc_cancel(void)
{
    _disable_interrupts();
    if (_status == I2C_ECC_BUSY && !(_device.device.service.msg.flags & I2C_M_RD)) {
        _stop_cancelled_write();
    }
    i2c_ecc_deinit();
}

bool i2c_ecc_start(uint8_t address, const uint8_t* tx, size_t len)
{
    if (len == 0 || len > sizeof(_buffer) || _status == I2C_ECC_BUSY) {
        return false;
    }
    if (_device.device.hw == NULL && !i2c_ecc_init()) {
        return false;
    }
    if (tx != NULL) {
        memcpy(_buffer, tx, len);
    }
    // The GPIO wake pulse can leave ERROR pending. Writing ADDR clears BUSERR but not ERROR.
    hri_sercomi2cm_clear_interrupt_ERROR_bit(SERCOM5);
    struct _i2c_m_msg msg = {
        .addr = address,
        .len = (int32_t)len,
        .buffer = _buffer,
        .flags = I2C_M_SEVEN | I2C_M_STOP | (tx == NULL ? I2C_M_RD : 0),
    };
    bool started;
    CRITICAL_SECTION_ENTER();
    started = i2c_m_async_transfer(&_device, &msg) == 0;
    if (started) {
        _status = I2C_ECC_BUSY;
        SERCOM5->I2CM.INTENSET.reg = SERCOM_I2CM_INTENSET_MASK;
    }
    CRITICAL_SECTION_LEAVE();
    if (!started) {
        util_zero(_buffer, sizeof(_buffer));
    }
    return started;
}

int32_t i2c_ecc_poll(uint8_t* rx, size_t len)
{
    i2c_ecc_result_t status = _status;
    if (status == I2C_ECC_BUSY) {
        return status;
    }
    if (status == I2C_ECC_OK && rx != NULL) {
        if (len > sizeof(_buffer)) {
            Abort("Invalid I2C result");
        }
        memcpy(rx, _buffer, len);
    }
    util_zero(_buffer, sizeof(_buffer));
    return status;
}

#else
typedef int make_iso_compilers_happy;
#endif
