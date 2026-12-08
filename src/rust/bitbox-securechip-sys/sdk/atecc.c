// SPDX-License-Identifier: Apache-2.0

#include "atecc/config.h"
#include "wrapper.h"

const uint8_t* bb_async_atecc_configuration(void)
{
    return _configuration;
}

ATCA_STATUS bb_async_at_write(ATCACommand command, ATCAPacket* packet)
{
    return atWrite(command, packet, false);
}

ATCA_STATUS bb_async_at_write_enc(ATCACommand command, ATCAPacket* packet)
{
    return atWrite(command, packet, true);
}

ATCA_STATUS bb_async_at_gendig(ATCACommand command, ATCAPacket* packet)
{
    return atGenDig(command, packet, true);
}

ATCA_STATUS bb_async_at_derivekey(ATCACommand command, ATCAPacket* packet)
{
    return atDeriveKey(command, packet, false);
}
