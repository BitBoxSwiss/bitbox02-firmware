// SPDX-License-Identifier: Apache-2.0

#include <fake_uart.h>
#include <uart.h>

#include <stddef.h>

static const uint8_t* _tx_buf;

bool uart_0_write(const uint8_t* buf, uint16_t buf_len)
{
    if (_tx_buf != NULL || buf_len == 0) {
        return false;
    }
    _tx_buf = buf;
    return true;
}

bool uart_0_is_writing(const uint8_t* buf)
{
    return _tx_buf != NULL && _tx_buf == buf;
}

void fake_uart_complete_write(void)
{
    _tx_buf = NULL;
}
