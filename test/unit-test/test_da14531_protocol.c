// SPDX-License-Identifier: Apache-2.0

#include <setjmp.h>
#include <stdarg.h>
#include <stddef.h>
#include <cmocka.h>

#include <da14531/da14531_protocol.h>
#include <rust/rust.h>
#include <stdlib.h>

enum { SOH = 0x01, STX = 0x02, ACK = 0x06, NAK = 0x15, CHECKSUM = 0x42 };

bool __wrap_memory_spi_get_active_ble_firmware(uint8_t** firmware, size_t* size, uint8_t* checksum)
{
    *size = 8;
    *firmware = calloc(1, *size);
    assert_non_null(*firmware);
    *checksum = CHECKSUM;
    return true;
}

static void _poll(struct RustByteQueue* queue, uint8_t* bytes, uint16_t len)
{
    assert_null(da14531_protocol_poll(bytes, &len, NULL, queue));
    assert_int_equal(len, 0);
}

static void _expect_byte(struct RustByteQueue* queue, uint8_t expected)
{
    uint8_t byte;
    assert_true(rust_bytequeue_get(queue, &byte));
    assert_int_equal(byte, expected);
}

static void _request_firmware(struct RustByteQueue* queue)
{
    uint8_t request = STX;
    _poll(queue, &request, 1);
    _poll(queue, &request, 0);
    _expect_byte(queue, SOH);
    _expect_byte(queue, 8);
    _expect_byte(queue, 0);
    assert_int_equal(rust_bytequeue_num(queue), 0);
}

static void test_firmware_loader_batched_replies(void** state)
{
    (void)state;
    struct RustByteQueue* queue = rust_bytequeue_init(32);
    assert_non_null(queue);
    da14531_protocol_init();
    uint8_t request = STX;
    _poll(queue, &request, 1);
    _poll(queue, &request, 0);

    _request_firmware(queue);
    uint8_t rejected[] = {NAK, ACK};
    _poll(queue, rejected, sizeof(rejected));
    _request_firmware(queue);
    uint8_t ack = ACK;
    _poll(queue, &ack, 1);
    uint8_t invalid_checksum[] = {CHECKSUM, CHECKSUM};
    _poll(queue, invalid_checksum, sizeof(invalid_checksum));
    _request_firmware(queue);
    uint8_t accepted[] = {STX, STX, ACK};
    _poll(queue, accepted, sizeof(accepted));
    uint8_t checksum = CHECKSUM;
    _poll(queue, &checksum, 1);
    _expect_byte(queue, ACK);
    assert_int_equal(rust_bytequeue_num(queue), 0);
    assert_true(rust_bytequeue_free(queue));
}

int main(void)
{
    const struct CMUnitTest tests[] = {
        cmocka_unit_test(test_firmware_loader_batched_replies),
    };
    return cmocka_run_group_tests(tests, NULL, NULL);
}
