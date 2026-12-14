// SPDX-License-Identifier: Apache-2.0

#pragma once

#include <cryptoauthlib.h>
#include <host/atca_host.h>

enum {
    BB_KDF_DETAILS_HKDF_MSG_LOC_INPUT = KDF_DETAILS_HKDF_MSG_LOC_INPUT,
    BB_KDF_MODE_SOURCE_SLOT = KDF_MODE_SOURCE_SLOT,
    BB_KDF_MODE_TARGET_OUTPUT_ENC = KDF_MODE_TARGET_OUTPUT_ENC,
    BB_KDF_MODE_ALG_HKDF = KDF_MODE_ALG_HKDF,
    BB_NONCE_MODE_PASSTHROUGH = NONCE_MODE_PASSTHROUGH,
    BB_SIGN_MODE_EXTERNAL = SIGN_MODE_EXTERNAL,
    BB_GENKEY_MODE_PRIVATE = GENKEY_MODE_PRIVATE,
    BB_NONCE_MODE_TARGET_MSGDIGBUF = NONCE_MODE_TARGET_MSGDIGBUF,
    BB_SIGN_MODE_SOURCE_MSGDIGBUF = SIGN_MODE_SOURCE_MSGDIGBUF,
};

extern const uint8_t atecc_configuration[ATCA_ECC_CONFIG_SIZE];
ATCA_STATUS atecc_write(ATCACommand command, ATCAPacket* packet);
ATCA_STATUS atecc_write_enc(ATCACommand command, ATCAPacket* packet);
ATCA_STATUS atecc_gendig(ATCACommand command, ATCAPacket* packet);
ATCA_STATUS atecc_derivekey(ATCACommand command, ATCAPacket* packet);
