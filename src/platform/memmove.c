// SPDX-License-Identifier: Apache-2.0

#include <stdint.h>
#include <string.h>

// Cortex-M4 supports unaligned word loads and stores in normal memory.
typedef uint32_t unaligned_word_t __attribute__((aligned(1), may_alias));

void* memmove(void* dst, const void* src, size_t len)
{
    uint8_t* d = dst;
    const uint8_t* s = src;
    const size_t word_bytes = len - len % sizeof(uint32_t);

    if ((uintptr_t)d - (uintptr_t)s < len) {
        while (len > word_bytes) {
            len--;
            d[len] = s[len];
        }
        while (len != 0) {
            len -= sizeof(uint32_t);
            uint32_t word = *(const unaligned_word_t*)(s + len);
            *(unaligned_word_t*)(d + len) = word;
        }
    } else {
        size_t i = 0;
        for (; i < word_bytes; i += sizeof(uint32_t)) {
            uint32_t word = *(const unaligned_word_t*)(s + i);
            *(unaligned_word_t*)(d + i) = word;
        }
        for (; i < len; i++) {
            d[i] = s[i];
        }
    }
    return dst;
}
