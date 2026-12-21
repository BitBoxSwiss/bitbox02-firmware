// SPDX-License-Identifier: Apache-2.0

#include <setjmp.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include <cmocka.h>

static void test_memmove(void** state)
{
    (void)state;
    uint8_t input[32];
    for (size_t i = 0; i < sizeof(input); i++) {
        input[i] = (uint8_t)i;
    }

    for (size_t len = 0; len <= sizeof(input); len++) {
        for (size_t src = 0; src + len <= sizeof(input); src++) {
            for (size_t dst = 0; dst + len <= sizeof(input); dst++) {
                uint8_t actual[sizeof(input)];
                uint8_t expected[sizeof(input)];
                memcpy(actual, input, sizeof(input));
                memcpy(expected, input, sizeof(input));
                memcpy(expected + dst, input + src, len);

                assert_ptr_equal(memmove(actual + dst, actual + src, len), actual + dst);
                assert_memory_equal(actual, expected, sizeof(actual));
            }
        }
    }
}

int main(void)
{
    const struct CMUnitTest tests[] = {
        cmocka_unit_test(test_memmove),
    };
    return cmocka_run_group_tests(tests, NULL, NULL);
}
