// SPDX-License-Identifier: Apache-2.0

#include "optiga_i2c.h"
#include <ifx_i2c_physical_layer.h>
#include <pal_ifx_i2c_config.h>
#include <pal_os_event.h>

// Both boards share the 100 kHz charger bus with OPTIGA.
#define BUS_KHZ 100U

pal_i2c_t optiga_pal_i2c_context_0 = {.slave_address = IFX_I2C_BASE_ADDR};
pal_gpio_t optiga_vdd_0 = {0};
pal_gpio_t optiga_reset_0 = {0};

static bb_optiga_i2c_request_t _request;
static pal_os_event_t _event;
static uint32_t _now_ms;

static void _notify(const pal_i2c_t* ctx, optiga_lib_status_t event)
{
    if (ctx->upper_layer_event_handler != NULL) {
        ((upper_layer_callback_t)ctx->upper_layer_event_handler)(ctx->p_upper_layer_ctx, event);
    }
}

pal_status_t pal_i2c_init(const pal_i2c_t* ctx)
{
    return ctx == &optiga_pal_i2c_context_0 ? PAL_STATUS_SUCCESS : PAL_STATUS_FAILURE;
}

pal_status_t pal_i2c_deinit(const pal_i2c_t* ctx)
{
    (void)ctx;
    return _request.data == NULL ? PAL_STATUS_SUCCESS : PAL_STATUS_I2C_BUSY;
}

pal_status_t pal_i2c_set_bitrate(const pal_i2c_t* ctx, uint16_t bitrate)
{
    if (_request.data != NULL) {
        _notify(ctx, PAL_I2C_EVENT_BUSY);
        return PAL_STATUS_I2C_BUSY;
    }
    if (bitrate < BUS_KHZ) {
        _notify(ctx, PAL_I2C_EVENT_ERROR);
        return PAL_STATUS_FAILURE;
    }
    _notify(ctx, PAL_I2C_EVENT_SUCCESS);
    return PAL_STATUS_SUCCESS;
}

static pal_status_t _queue(const pal_i2c_t* ctx, uint8_t* data, uint16_t length, bool read)
{
    if (_request.data != NULL) {
        _notify(ctx, PAL_I2C_EVENT_BUSY);
        return PAL_STATUS_I2C_BUSY;
    }
    // Only the SDK's static frame buffer can remain borrowed across an async transfer.
    if (ctx != &optiga_pal_i2c_context_0 || ctx->slave_address > 0x7f ||
        data != ifx_i2c_context_0.pl.buffer || length == 0 ||
        length > sizeof(ifx_i2c_context_0.pl.buffer)) {
        _notify(ctx, PAL_I2C_EVENT_ERROR);
        return PAL_STATUS_FAILURE;
    }
    _request.data = data;
    _request.length = length;
    _request.address = ctx->slave_address;
    _request.read = read;
    return PAL_STATUS_SUCCESS;
}

pal_status_t pal_i2c_write(const pal_i2c_t* ctx, uint8_t* data, uint16_t length)
{
    return _queue(ctx, data, length, false);
}

pal_status_t pal_i2c_read(const pal_i2c_t* ctx, uint8_t* data, uint16_t length)
{
    return _queue(ctx, data, length, true);
}

uint32_t pal_os_timer_get_time_in_milliseconds(void)
{
    return _now_ms;
}

void pal_os_event_register_callback_oneshot(
    pal_os_event_t* event,
    register_callback callback,
    void* args,
    uint32_t time_us)
{
    event->callback_registered = callback;
    event->callback_ctx = args;
    _request.delay_us = time_us;
}

static void _done(
    ifx_i2c_context_t* ctx,
    optiga_lib_status_t status,
    const uint8_t* data,
    uint16_t length)
{
    (void)data;
    (void)length;
    _request.status = ctx->frame_size >= 16 ? status : IFX_I2C_STACK_ERROR;
}

bb_optiga_i2c_request_t bb_optiga_i2c_init(void)
{
    _request = (bb_optiga_i2c_request_t){.status = IFX_I2C_STACK_BUSY};
    _event = (pal_os_event_t){0};
    ifx_i2c_context_0.frequency = BUS_KHZ;
    ifx_i2c_context_0.frame_size = IFX_I2C_FRAME_SIZE;
    ifx_i2c_context_0.do_pal_init = true;
    ifx_i2c_context_0.pal_os_event_ctx = &_event;
    optiga_pal_i2c_context_0.p_upper_layer_ctx = &ifx_i2c_context_0;
    optiga_lib_status_t status = ifx_i2c_pl_init(&ifx_i2c_context_0, _done);
    if (status != IFX_I2C_STACK_SUCCESS) {
        _request.status = status;
    }
    return _request;
}

bb_optiga_i2c_request_t bb_optiga_i2c_advance(bool success, uint32_t now_ms)
{
    _now_ms = now_ms;
    if (_request.data != NULL) {
        _request.data = NULL;
        _notify(&optiga_pal_i2c_context_0, success ? PAL_I2C_EVENT_SUCCESS : PAL_I2C_EVENT_ERROR);
    } else if (_event.callback_registered != NULL) {
        register_callback callback = _event.callback_registered;
        _event.callback_registered = NULL;
        _request.delay_us = 0;
        callback(_event.callback_ctx);
    }
    return _request;
}
