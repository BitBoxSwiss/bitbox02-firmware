// SPDX-License-Identifier: Apache-2.0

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

const uint8_t* bb_async_atecc_configuration(void);
ATCA_STATUS bb_async_at_write(ATCACommand command, ATCAPacket* packet);
ATCA_STATUS bb_async_at_write_enc(ATCACommand command, ATCAPacket* packet);
ATCA_STATUS bb_async_at_gendig(ATCACommand command, ATCAPacket* packet);
ATCA_STATUS bb_async_at_derivekey(ATCACommand command, ATCAPacket* packet);
#include "optiga.h"
#include <pal_i2c.h>
