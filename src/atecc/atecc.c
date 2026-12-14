// SPDX-License-Identifier: Apache-2.0

#include "atecc.h"
#include <crypto/atca_crypto_sw_sha2.h>
#include <string.h>

extern void rust_sha256(const void*, uintptr_t, uint8_t*);
extern void* rust_sha256_new(void);
extern void rust_sha256_update(void*, const void*, uintptr_t);
extern void rust_sha256_finish(void**, uint8_t*);

// The SDK reserves opaque storage that may be less aligned than a host pointer.
_Static_assert(sizeof(atcac_sha2_256_ctx) >= sizeof(void*), "SHA context too small");

// Chip Configuration, generated with "make generate-atecc608-config"
// The first 16 bytes, as well as the LockValue/LockConfig can't be changed and are ignored when
// writing the configuration to the device. Locking is performed via the Lock command during setup,
// after writing the configuration.
// UserExtra and UserExtraAdd are setup automatically via the UpdateExtra command based on this
// configuration.
// The Counter0/Counter1 values are overwritten at setup.
// Individual slot locking is performed at setup.
#if (ATCA_ECC_CONFIG_SIZE != 128)
    #error "Unexpected configuration size"
#endif
// clang-format off
const uint8_t atecc_configuration[ATCA_ECC_CONFIG_SIZE] = {
    0x01, 0x23, 0x68, 0xee, 0x00, 0x00, 0x60, 0x02,
    0x8a, 0x1d, 0xde, 0x66, 0xee, 0x01, 0x01, 0x00,
    0xc0, 0x00, 0x00, 0x00, 0x80, 0x80, 0x80, 0x80,
    0x80, 0x80, 0xa0, 0x20, 0x80, 0x42, 0x83, 0x20,
    0x83, 0x62, 0x83, 0x20, 0xc2, 0x42, 0xc2, 0x42,
    0xc2, 0x42, 0xc2, 0x42, 0xc2, 0x42, 0xc2, 0x42,
    0xc2, 0x42, 0xc2, 0x42, 0x01, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xff, 0xff, 0x02, 0x04, 0x00, 0x00, 0x00, 0x00,
    0x7c, 0x00, 0x7c, 0x00, 0xfc, 0x01, 0xdc, 0x01,
    0xdc, 0x01, 0xf3, 0x01, 0xd3, 0x01, 0xd3, 0x01,
    0xdc, 0x01, 0xdc, 0x01, 0xdc, 0x01, 0xdc, 0x01,
    0xdc, 0x01, 0xdc, 0x01, 0xdc, 0x01, 0xdc, 0x01,
};
// clang-format on

ATCA_STATUS atecc_write(ATCACommand command, ATCAPacket* packet)
{
    return atWrite(command, packet, false);
}

ATCA_STATUS atecc_write_enc(ATCACommand command, ATCAPacket* packet)
{
    return atWrite(command, packet, true);
}

ATCA_STATUS atecc_gendig(ATCACommand command, ATCAPacket* packet)
{
    return atGenDig(command, packet, true);
}

ATCA_STATUS atecc_derivekey(ATCACommand command, ATCAPacket* packet)
{
    return atDeriveKey(command, packet, false);
}

int atcac_sw_sha2_256(const uint8_t* data, size_t size, uint8_t digest[32])
{
    rust_sha256(data, size, digest);
    return ATCA_SUCCESS;
}

int atcac_sw_sha2_256_init(atcac_sha2_256_ctx* ctx)
{
    void* state = rust_sha256_new();
    memcpy(ctx, &state, sizeof(state));
    return ATCA_SUCCESS;
}

int atcac_sw_sha2_256_update(atcac_sha2_256_ctx* ctx, const uint8_t* data, size_t size)
{
    void* state;
    memcpy(&state, ctx, sizeof(state));
    rust_sha256_update(state, data, size);
    return ATCA_SUCCESS;
}

int atcac_sw_sha2_256_finish(atcac_sha2_256_ctx* ctx, uint8_t digest[32])
{
    void* state;
    memcpy(&state, ctx, sizeof(state));
    rust_sha256_finish(&state, digest);
    memcpy(ctx, &state, sizeof(state));
    return ATCA_SUCCESS;
}
