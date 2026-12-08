// SPDX-License-Identifier: Apache-2.0

#if !defined(TESTING) || defined(ASYNC_TIMER_TEST)
    #include "async_timer.h"
    #ifndef ASYNC_TIMER_TEST
        #include <hal_atomic.h>
        #include <hri_gclk_d51.h>
        #include <hri_mclk_d51.h>

static bool _initialized;

static void _init(void)
{
    if (_initialized) {
        return;
    }
    hri_mclk_set_APBAMASK_TC0_bit(MCLK);
    hri_mclk_set_APBAMASK_TC1_bit(MCLK);
    // GCLK1 is 2 MHz; TC0/TC1 form a 32-bit counter at 1 MHz.
    hri_gclk_write_PCHCTRL_reg(GCLK, TC0_GCLK_ID, GCLK_PCHCTRL_GEN_GCLK1 | GCLK_PCHCTRL_CHEN);
    TC0->COUNT32.CTRLA.reg = TC_CTRLA_SWRST;
    while (TC0->COUNT32.SYNCBUSY.reg) {
    }
    TC0->COUNT32.CTRLA.reg = TC_CTRLA_MODE_COUNT32 | TC_CTRLA_PRESCALER_DIV2;
    TC0->COUNT32.INTFLAG.reg = TC_INTFLAG_MASK;
    TC0->COUNT32.INTENSET.reg = TC_INTENSET_OVF;
    TC0->COUNT32.CTRLA.reg |= TC_CTRLA_ENABLE;
    while (TC0->COUNT32.SYNCBUSY.reg) {
    }
    _initialized = true;
    NVIC_ClearPendingIRQ(TC0_IRQn);
    NVIC_EnableIRQ(TC0_IRQn);
}

static uint32_t _count(void)
{
    TC0->COUNT32.CTRLBSET.reg = TC_CTRLBSET_CMD_READSYNC;
    while (TC0->COUNT32.SYNCBUSY.reg) {
    }
    return TC0->COUNT32.COUNT.reg;
}

static bool _overflowed(void)
{
    if (!(TC0->COUNT32.INTFLAG.reg & TC_INTFLAG_OVF)) {
        return false;
    }
    TC0->COUNT32.INTFLAG.reg = TC_INTFLAG_OVF;
    return true;
}

static void _alarm_disable(void)
{
    TC0->COUNT32.INTENCLR.reg = TC_INTENCLR_MC0;
    TC0->COUNT32.INTFLAG.reg = TC_INTFLAG_MC0;
}

static void _alarm_set(uint32_t count)
{
    TC0->COUNT32.CC[0].reg = count;
    while (TC0->COUNT32.SYNCBUSY.reg) {
    }
    TC0->COUNT32.INTENSET.reg = TC_INTENSET_MC0;
}
    #endif

static uint64_t _epoch;
extern void rust_async_timer_wake(void);

static uint64_t _now(void)
{
    uint32_t count = _count();
    if (_overflowed()) {
        _epoch += UINT64_C(1) << 32;
        count = _count();
    }
    return _epoch | count;
}

uint64_t async_timer_now(void)
{
    uint64_t now;
    CRITICAL_SECTION_ENTER();
    _init();
    now = _now();
    CRITICAL_SECTION_LEAVE();
    return now;
}

bool async_timer_alarm(uint64_t deadline)
{
    bool armed = true;
    CRITICAL_SECTION_ENTER();
    _init();
    _alarm_disable();
    uint64_t now = _now();
    if (deadline <= now) {
        armed = false;
    } else if (deadline != UINT64_MAX && (deadline >> 32) == (now >> 32)) {
        _alarm_set((uint32_t)deadline);
        armed = _now() < deadline;
    }
    CRITICAL_SECTION_LEAVE();
    return armed;
}

void TC0_Handler(void)
{
    CRITICAL_SECTION_ENTER();
    _now();
    _alarm_disable();
    rust_async_timer_wake();
    CRITICAL_SECTION_LEAVE();
}

#else
typedef int make_iso_compilers_happy;
#endif
