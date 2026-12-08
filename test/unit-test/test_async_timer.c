// SPDX-License-Identifier: Apache-2.0

#include <setjmp.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <cmocka.h>

#define ASYNC_TIMER_TEST
#define CRITICAL_SECTION_ENTER()
#define CRITICAL_SECTION_LEAVE()

static uint32_t _ticks;
static bool _overflow;
static bool _overflow_during_read;
static uint32_t _advance_during_alarm;
static bool _alarm_enabled;
static uint32_t _compare;
static unsigned _wakes;

static void _init(void) {}
static uint32_t _count(void)
{
    uint32_t result = _ticks;
    if (_overflow_during_read) {
        _ticks = 3;
        _overflow = true;
        _overflow_during_read = false;
    }
    return result;
}
static bool _overflowed(void)
{
    bool result = _overflow;
    _overflow = false;
    return result;
}
static void _alarm_disable(void)
{
    _alarm_enabled = false;
}
static void _alarm_set(uint32_t count)
{
    _compare = count;
    _alarm_enabled = true;
    _ticks += _advance_during_alarm;
}
#include "../../src/platform/async_timer.c"

void rust_async_timer_wake(void)
{
    _wakes++;
}

static void test_rollover(void** state)
{
    (void)state;
    _epoch = 0;
    _ticks = UINT32_MAX - 1;
    assert_int_equal(async_timer_now(), UINT32_MAX - 1);
    _overflow_during_read = true;
    assert_true(async_timer_now() == (UINT64_C(1) << 32) + 3);
    assert_true(async_timer_now() == (UINT64_C(1) << 32) + 3);
    TC0_Handler();
    assert_true(async_timer_now() == (UINT64_C(1) << 32) + 3);
    assert_int_equal(_wakes, 1);
}

static void test_alarm(void** state)
{
    (void)state;
    _epoch = 0;
    _ticks = 100;
    _advance_during_alarm = 0;
    assert_false(async_timer_alarm(99));
    assert_false(async_timer_alarm(100));
    assert_true(async_timer_alarm(110));
    assert_true(_alarm_enabled);
    assert_int_equal(_compare, 110);
    _advance_during_alarm = 20;
    assert_false(async_timer_alarm(110));
    assert_true(async_timer_alarm(UINT64_MAX));
    assert_false(_alarm_enabled);
    _advance_during_alarm = 0;
    uint64_t deadline = (UINT64_C(1) << 32) + 10;
    assert_true(async_timer_alarm(deadline));
    assert_false(_alarm_enabled);
    _ticks = 1;
    _overflow = true;
    TC0_Handler();
    assert_true(async_timer_alarm(deadline));
    assert_true(_alarm_enabled);
    assert_int_equal(_compare, 10);
}

int main(void)
{
    const struct CMUnitTest tests[] = {
        cmocka_unit_test(test_rollover),
        cmocka_unit_test(test_alarm),
    };
    return cmocka_run_group_tests(tests, NULL, NULL);
}
