// SPDX-License-Identifier: Apache-2.0

#include "optiga.h"
#include <mbedtls/platform.h>
#include <optiga/optiga.h>
#include <optiga_crypt.h>
#include <optiga_util.h>
#include <pal_gpio.h>
#include <pal_i2c.h>
#include <pal_os_datastore.h>
#include <pal_os_event.h>
#include <pal_os_lock.h>
#include <pal_os_memory.h>
#include <pal_os_timer.h>
#include <string.h>

#define VERIFY_METADATA 1
#include <optiga/metadata.h>

extern void rust_async_optiga_wake(void);
extern void* rust_async_optiga_alloc(size_t size);
extern void rust_async_optiga_free(void* ptr);

static optiga_util_t* util;
static optiga_crypt_t* crypt;
static optiga_lib_status_t status;
static const uint8_t* binding_secret;
static uint64_t now_us;
static pal_os_event_t event;
static bool timer_pending;
static uint64_t deadline_us;
static bb_async_optiga_request_t request;
static uint16_t requested_bitrate = 100;
static const pal_i2c_t* request_context;
static uint8_t* request_data;

pal_i2c_t optiga_pal_i2c_context_0 = {.slave_address = 0x30};
pal_gpio_t optiga_vdd_0 = {0};
pal_gpio_t optiga_reset_0 = {0};

static void complete(const pal_i2c_t* ctx, uint16_t result)
{
    if (ctx->upper_layer_event_handler != NULL) {
        ((upper_layer_callback_t)ctx->upper_layer_event_handler)(ctx->p_upper_layer_ctx, result);
    }
}

static pal_status_t enqueue(const pal_i2c_t* ctx, uint8_t* data, uint16_t length, uint8_t kind)
{
    if (request.kind != 0) {
        complete(ctx, PAL_I2C_EVENT_BUSY);
        return PAL_STATUS_I2C_BUSY;
    }
    if (ctx->slave_address > 0x7f || length == 0 || length > OPTIGA_MAX_COMMS_BUFFER_SIZE) {
        complete(ctx, PAL_I2C_EVENT_ERROR);
        return PAL_STATUS_FAILURE;
    }
    request = (bb_async_optiga_request_t){
        .kind = kind,
        .address = ctx->slave_address,
        .length = length,
        .bitrate = requested_bitrate};
    request_context = ctx;
    request_data = data;
    return PAL_STATUS_SUCCESS;
}

pal_status_t pal_i2c_init(const pal_i2c_t* ctx)
{
    (void)ctx;
    return PAL_STATUS_SUCCESS;
}
pal_status_t pal_i2c_deinit(const pal_i2c_t* ctx)
{
    (void)ctx;
    return request.kind ? PAL_STATUS_I2C_BUSY : PAL_STATUS_SUCCESS;
}
pal_status_t pal_i2c_write(const pal_i2c_t* ctx, uint8_t* data, uint16_t length)
{
    return enqueue(ctx, data, length, 1);
}
pal_status_t pal_i2c_read(const pal_i2c_t* ctx, uint8_t* data, uint16_t length)
{
    return enqueue(ctx, data, length, 2);
}
pal_status_t pal_i2c_set_bitrate(const pal_i2c_t* ctx, uint16_t bitrate)
{
    bool ok = bitrate >= 100;
    if (ok) {
        requested_bitrate = bitrate;
    }
    complete(ctx, ok ? PAL_I2C_EVENT_SUCCESS : PAL_I2C_EVENT_ERROR);
    return ok ? PAL_STATUS_SUCCESS : PAL_STATUS_FAILURE;
}

void bb_async_optiga_time(uint64_t time)
{
    now_us = time;
}
bb_async_optiga_request_t bb_async_optiga_request(uint8_t* data, size_t capacity)
{
    if (request.kind == 1 && capacity >= request.length) {
        memcpy(data, request_data, request.length);
    }
    bb_async_optiga_request_t result = request;
    result.deadline_us = timer_pending ? deadline_us : UINT64_MAX;
    return result;
}

void bb_async_optiga_complete(const uint8_t* data, size_t length, bool success)
{
    const pal_i2c_t* ctx = request_context;
    if (request.kind == 0 || ctx == NULL) {
        return;
    }
    if (request.kind == 2 && success) {
        if (length != request.length) {
            success = false;
        } else {
            memcpy(request_data, data, length);
        }
    }
    request.kind = 0;
    request_context = NULL;
    request_data = NULL;
    complete(ctx, success ? PAL_I2C_EVENT_SUCCESS : PAL_I2C_EVENT_ERROR);
}

void pal_os_event_register_callback_oneshot(
    pal_os_event_t* e,
    register_callback cb,
    void* ctx,
    uint32_t us)
{
    e->callback_registered = cb;
    e->callback_ctx = ctx;
    deadline_us = now_us + us;
    timer_pending = true;
}
void pal_os_event_start(pal_os_event_t* e, register_callback cb, void* ctx)
{
    if (!e->is_event_triggered) {
        e->is_event_triggered = true;
        pal_os_event_register_callback_oneshot(e, cb, ctx, 1000);
    }
}
void pal_os_event_stop(pal_os_event_t* e)
{
    e->is_event_triggered = false;
    timer_pending = false;
}
pal_os_event_t* pal_os_event_create(register_callback cb, void* ctx)
{
    if (cb != NULL && ctx != NULL) {
        pal_os_event_start(&event, cb, ctx);
    }
    return &event;
}
void pal_os_event_destroy(pal_os_event_t* e)
{
    if (e != NULL) {
        pal_os_event_stop(e);
    }
}
void pal_os_event_trigger_registered_callback(void)
{
    if (timer_pending && event.callback_registered != NULL) {
        timer_pending = false;
        event.callback_registered(event.callback_ctx);
    }
}
void bb_async_optiga_timer(void)
{
    if (now_us >= deadline_us) {
        pal_os_event_trigger_registered_callback();
    }
}
uint32_t pal_os_timer_get_time_in_microseconds(void)
{
    return (uint32_t)now_us;
}
uint32_t pal_os_timer_get_time_in_milliseconds(void)
{
    return (uint32_t)(now_us / 1000);
}
pal_status_t pal_timer_init(void)
{
    return PAL_STATUS_SUCCESS;
}
pal_status_t pal_timer_deinit(void)
{
    return PAL_STATUS_SUCCESS;
}

pal_status_t pal_gpio_init(const pal_gpio_t* ctx)
{
    (void)ctx;
    return PAL_STATUS_SUCCESS;
}
pal_status_t pal_gpio_deinit(const pal_gpio_t* ctx)
{
    (void)ctx;
    return PAL_STATUS_SUCCESS;
}
void pal_gpio_set_high(const pal_gpio_t* ctx)
{
    (void)ctx;
}
void pal_gpio_set_low(const pal_gpio_t* ctx)
{
    (void)ctx;
}
pal_status_t pal_init(void)
{
    return PAL_STATUS_SUCCESS;
}
pal_status_t pal_deinit(void)
{
    return PAL_STATUS_SUCCESS;
}

// All SDK calls and callbacks run on one Rust task, never in interrupt context.
void pal_os_lock_create(pal_os_lock_t* lock, uint8_t type)
{
    lock->lock = 0;
    lock->type = type;
}
void pal_os_lock_destroy(pal_os_lock_t* lock)
{
    lock->lock = 0;
}
pal_status_t pal_os_lock_acquire(pal_os_lock_t* lock)
{
    if (lock->lock) {
        return PAL_STATUS_FAILURE;
    }
    lock->lock = 1;
    return PAL_STATUS_SUCCESS;
}
void pal_os_lock_release(pal_os_lock_t* lock)
{
    lock->lock = 0;
}
void pal_os_lock_enter_critical_section(void) {}
void pal_os_lock_exit_critical_section(void) {}

void* pal_os_malloc(uint32_t size)
{
    return rust_async_optiga_alloc(size);
}
void* pal_os_calloc(uint32_t count, uint32_t size)
{
    if (count != 0 && size > UINT32_MAX / count) {
        return NULL;
    }
    return rust_async_optiga_alloc((size_t)count * size);
}
void pal_os_free(void* ptr)
{
    rust_async_optiga_free(ptr);
}
void pal_os_memcpy(void* dst, const void* src, uint32_t size)
{
    memcpy(dst, src, size);
}
void pal_os_memset(void* dst, uint32_t value, uint32_t size)
{
    memset(dst, value, size);
}
static void* calloc_for_mbedtls(size_t count, size_t size)
{
    if (count != 0 && size > SIZE_MAX / count) {
        return NULL;
    }
    return rust_async_optiga_alloc(count * size);
}

pal_status_t pal_os_datastore_write(uint16_t id, const uint8_t* data, uint16_t len)
{
    (void)id;
    (void)data;
    (void)len;
    return PAL_STATUS_FAILURE;
}
pal_status_t pal_os_datastore_read(uint16_t id, uint8_t* data, uint16_t* len)
{
    if (id != OPTIGA_PLATFORM_BINDING_SHARED_SECRET_ID || binding_secret == NULL || *len < 32) {
        *len = 0;
        return PAL_STATUS_FAILURE;
    }
    memcpy(data, binding_secret, 32);
    *len = 32;
    return PAL_STATUS_SUCCESS;
}

static void callback(void* ctx, optiga_lib_status_t result)
{
    (void)ctx;
    status = result;
    rust_async_optiga_wake();
}
uint16_t bb_async_optiga_status(void)
{
    return status;
}
void bb_async_optiga_busy(void)
{
    status = OPTIGA_LIB_BUSY;
}
void* bb_async_optiga_util(void)
{
    return util;
}
void* bb_async_optiga_crypt(void)
{
    return crypt;
}
uint16_t bb_async_optiga_create(const uint8_t* secret)
{
    if (util != NULL || crypt != NULL) {
        return OPTIGA_UTIL_ERROR;
    }
    mbedtls_platform_set_calloc_free(calloc_for_mbedtls, rust_async_optiga_free);
    binding_secret = secret;
    util = optiga_util_create(0, callback, NULL);
    crypt = optiga_crypt_create(0, callback, NULL);
    if (util == NULL || crypt == NULL) {
        return OPTIGA_UTIL_ERROR_MEMORY_INSUFFICIENT;
    }
    OPTIGA_UTIL_SET_COMMS_PROTOCOL_VERSION(util, OPTIGA_COMMS_PROTOCOL_VERSION_PRE_SHARED_SECRET);
    OPTIGA_CRYPT_SET_COMMS_PROTOCOL_VERSION(crypt, OPTIGA_COMMS_PROTOCOL_VERSION_PRE_SHARED_SECRET);
    return OPTIGA_LIB_SUCCESS;
}
uint16_t bb_async_optiga_open(bool protected)
{
    OPTIGA_UTIL_SET_COMMS_PROTECTION_LEVEL(
        util, protected ? OPTIGA_COMMS_FULL_PROTECTION : OPTIGA_COMMS_NO_PROTECTION);
    return optiga_util_open_application(util, 0);
}
uint16_t bb_async_optiga_close(void)
{
    return optiga_util_close_application(util, 0);
}
uint16_t bb_async_optiga_read_metadata(uint16_t oid, bool protected, uint8_t* data, uint16_t* len)
{
    OPTIGA_UTIL_SET_COMMS_PROTECTION_LEVEL(
        util, protected ? OPTIGA_COMMS_FULL_PROTECTION : OPTIGA_COMMS_NO_PROTECTION);
    return optiga_util_read_metadata(util, oid, data, len);
}
uint16_t bb_async_optiga_write_metadata(
    uint16_t oid,
    bool protected,
    const uint8_t* data,
    uint8_t len)
{
    OPTIGA_UTIL_SET_COMMS_PROTECTION_LEVEL(
        util, protected ? OPTIGA_COMMS_FULL_PROTECTION : OPTIGA_COMMS_NO_PROTECTION);
    return optiga_util_write_metadata(util, oid, data, len);
}
uint16_t bb_async_optiga_write_binding(const uint8_t* secret)
{
    OPTIGA_UTIL_SET_COMMS_PROTECTION_LEVEL(util, OPTIGA_COMMS_NO_PROTECTION);
    return optiga_util_write_data(
        util, OID_PLATFORM_BINDING, OPTIGA_UTIL_ERASE_AND_WRITE, 0, secret, 32);
}
uint16_t bb_async_optiga_genkey(uint8_t* public_key, uint16_t* len)
{
    static optiga_key_id_t key = OPTIGA_KEY_ID_E0F1;
    return optiga_crypt_ecc_generate_keypair(
        crypt, OPTIGA_ECC_CURVE_NIST_P_256, OPTIGA_KEY_USAGE_SIGN, 0, &key, public_key, len);
}
size_t bb_async_optiga_metadata(uint16_t oid, uint8_t* data, size_t capacity)
{
    const uint8_t* metadata;
    size_t len;
#define OBJECT(id, name)    \
    case id:                \
        metadata = name;    \
        len = sizeof(name); \
        break
    switch (oid) {
        OBJECT(OID_PLATFORM_BINDING, _platform_binding_metadata);
        OBJECT(OID_AES_SYMKEY, _aes_symkey_metadata);
        OBJECT(OID_HMAC, _hmac_metadata);
        OBJECT(OID_ARBITRARY_DATA, _arbitrary_data_metadata);
        OBJECT(OID_ATTESTATION, _attestation_metadata);
        OBJECT(OID_COUNTER, _counter_metadata);
        OBJECT(OID_PASSWORD_SECRET, _password_secret_metadata);
        OBJECT(OID_PASSWORD, _password_metadata);
        OBJECT(OID_COUNTER_PASSWORD, _counter_password_metadata);
        OBJECT(OID_HMAC_WRITEPROTECTED, _hmac_writeprotected_metadata);
        OBJECT(OID_COUNTER_HMAC_WRITEPROTECTED, _counter_hmac_writeprotected_metadata);
    default:
        return 0;
    }
#undef OBJECT
    if (len > capacity) {
        return 0;
    }
    memcpy(data, metadata, len);
    return len;
}
