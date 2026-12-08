// SPDX-License-Identifier: Apache-2.0

#ifndef ASYNC_TIMER_H
#define ASYNC_TIMER_H

#include <stdbool.h>
#include <stdint.h>

uint64_t async_timer_now(void);
bool async_timer_alarm(uint64_t deadline);

#endif
