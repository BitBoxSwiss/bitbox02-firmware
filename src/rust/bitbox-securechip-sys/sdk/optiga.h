// SPDX-License-Identifier: Apache-2.0

#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint8_t kind;
    uint8_t address;
    uint16_t length;
    uint16_t bitrate;
    uint64_t deadline_us;
} bb_async_optiga_request_t;

void bb_async_optiga_time(uint64_t now_us);
bb_async_optiga_request_t bb_async_optiga_request(uint8_t* data, size_t capacity);
void bb_async_optiga_complete(const uint8_t* data, size_t length, bool success);
void bb_async_optiga_timer(void);
uint16_t bb_async_optiga_create(const uint8_t* secret);
void* bb_async_optiga_util(void);
void* bb_async_optiga_crypt(void);
uint16_t bb_async_optiga_status(void);
void bb_async_optiga_busy(void);
uint16_t bb_async_optiga_open(bool protected);
uint16_t bb_async_optiga_close(void);
uint16_t bb_async_optiga_read_metadata(uint16_t oid, bool protected, uint8_t* data, uint16_t* len);
uint16_t bb_async_optiga_write_metadata(
    uint16_t oid,
    bool protected,
    const uint8_t* data,
    uint8_t len);
uint16_t bb_async_optiga_write_binding(const uint8_t* secret);
uint16_t bb_async_optiga_genkey(uint8_t* public_key, uint16_t* len);
size_t bb_async_optiga_metadata(uint16_t oid, uint8_t* data, size_t capacity);
