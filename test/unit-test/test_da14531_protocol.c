// SPDX-License-Identifier: Apache-2.0

#include <setjmp.h>
#include <stdarg.h>
#include <stddef.h>
#include <cmocka.h>

#include <da14531/da14531_protocol.h>
#include <fake_uart.h>
#include <memory/memory_spi.h>
#include <rust/rust.h>
#include <uart.h>

#include <stdlib.h>

#define STX 0x02
#define ACK 0x06
#define CHECKSUM 0x42

static uint8_t* _firmware;

bool __wrap_memory_spi_get_active_ble_firmware(
    uint8_t** firmware_out,
    size_t* size_out,
    uint8_t* checksum_out)
{
    assert_null(_firmware);
    _firmware = malloc(1);
    assert_non_null(_firmware);
    _firmware[0] = CHECKSUM;
    *firmware_out = _firmware;
    *size_out = 1;
    *checksum_out = CHECKSUM;
    return true;
}

void __real_free(void* ptr);
void __wrap_free(void* ptr)
{
    if (ptr == _firmware) {
        _firmware = NULL;
    }
    __real_free(ptr);
}

static void _poll(struct RustByteQueue* queue, uint8_t byte, uint16_t len)
{
    assert_null(da14531_protocol_poll(&byte, &len, NULL, queue));
    assert_int_equal(len, 0);
}

static struct RustByteQueue* _start_upload(void)
{
    struct RustByteQueue* queue = rust_bytequeue_init(16);
    fake_uart_complete_write();
    da14531_protocol_init();
    _poll(queue, STX, 1); // Switch from framed serial to the firmware loader.
    _poll(queue, 0, 0); // Load firmware from flash.
    _poll(queue, STX, 1);
    _poll(queue, 0, 0); // Send header.
    assert_int_equal(rust_bytequeue_num(queue), 3);
    rust_bytequeue_flush(queue);
    _poll(queue, ACK, 1);
    assert_true(uart_0_is_writing(_firmware));
    return queue;
}

static void _assert_ack(struct RustByteQueue* queue)
{
    uint8_t byte;
    assert_int_equal(rust_bytequeue_num(queue), 1);
    assert_true(rust_bytequeue_get(queue, &byte));
    assert_int_equal(byte, ACK);
}

static void test_upload_ignores_early_checksum(void** state)
{
    (void)state;
    struct RustByteQueue* queue = _start_upload();
    _poll(queue, CHECKSUM, 1);
    assert_non_null(_firmware);
    assert_int_equal(rust_bytequeue_num(queue), 0);
    _poll(queue, CHECKSUM ^ 1, 1);
    assert_non_null(_firmware);

    fake_uart_complete_write();
    _poll(queue, 0, 0);
    assert_null(_firmware);
    _poll(queue, CHECKSUM, 1);
    _assert_ack(queue);
    assert_true(rust_bytequeue_free(queue));
}

static void test_upload_checksum_during_next_write(void** state)
{
    (void)state;
    struct RustByteQueue* queue = _start_upload();
    fake_uart_complete_write();
    const uint8_t other = 0x01;
    assert_true(uart_0_write(&other, 1));
    _poll(queue, CHECKSUM, 1);
    assert_null(_firmware);
    _assert_ack(queue);
    fake_uart_complete_write();
    assert_true(rust_bytequeue_free(queue));
}

int main(void)
{
    const struct CMUnitTest tests[] = {
        cmocka_unit_test(test_upload_ignores_early_checksum),
        cmocka_unit_test(test_upload_checksum_during_next_write),
    };
    return cmocka_run_group_tests(tests, NULL, NULL);
}
