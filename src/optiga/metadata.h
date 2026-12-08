// SPDX-License-Identifier: Apache-2.0

#pragma once

#if FACTORYSETUP == 1 || FACTORY_DURING_PROD == 1 || VERIFY_METADATA == 1
static const uint8_t _platform_binding_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    17,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Change/Write access. This allows updating the binding secret when LcsO < op.
    0xD0,
    0x03,
    0xE1,
    0xFC,
    LCSO_STATE_OPERATIONAL,
    // Disallow reads
    0xD1,
    0x01,
    0xFF,
    // Allow execute
    0xD3,
    0x01,
    0x00,
    // Data object type set to PTFBIND (Platform binding secret)
    0xE8,
    0x01,
    0x22,
};

static const uint8_t _aes_symkey_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    21,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Set key usage to "Enc".
    // See Table "Metadata associated with data and key objects" -> 0xE1
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#link8051b344_ff66_4d6b_bcfd_d21bb87d05d4
    0xE1,
    0x01,
    0x02,
    // Allow writes - GenSymkey requires this to be able to write.
    // However, writes from the host are forbidden.
    // Table "Common key objects with TAG’s and AC‘s" - 0xE200:
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkf056a0f7_a31f_41c3_b1d9_f270a4fe0378
    // "The GetDataObject, and SetDataObject commands are not allowed for the data part of the key
    // object even if the metadata state the access rights differently"
    0xD0,
    0x01,
    0x00,
    // Disallow reads
    0xD1,
    0x01,
    0xFF,
    // Attach execution to counter at 0xE120 and enforce shielded connection.
    // See Table 'Access Condition Identifier and Operators" -> "Conf":
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkc15dfea4_2cc2_46ae_a53b_1e6ea9487f34
    0xD3,
    0x07,
    0x40,
    0xE1,
    0x20,
    // &&
    0xFD,
    // Enforce shielded connection. According to 4.4.1.7 "EncryptSym" shielded protection is
    // enforced anyway, but better to be explicit.
    0x20,
    0xE1,
    0x40,
};

static const uint8_t _hmac_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    19,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Data object type: PRESSEC
    // See table "Data Object Types":
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkaf9aa284_1397_4161_8761_8c44fbbfa69d
    0xE8,
    0x01,
    0x21,
    // Allow writes, enforce shielded connection.
    0xD0,
    0x03,
    0x20,
    0xE1,
    0x40,
    // Disallow reads
    0xD1,
    0x01,
    0xFF,
    // Execute: enforce shielded connection.
    // See Table 'Access Condition Identifier and Operators" -> "Conf":
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkc15dfea4_2cc2_46ae_a53b_1e6ea9487f34
    0xD3,
    0x03,
    0x20,
    0xE1,
    0x40,
};

static const uint8_t _arbitrary_data_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    19,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Data object type: BSTR.
    // See table "Data Object Types":
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkaf9aa284_1397_4161_8761_8c44fbbfa69d
    0xE8,
    0x01,
    0x00,
    // Allow writes, enforce shielded connection.
    0xD0,
    0x03,
    0x20,
    0xE1,
    0x40,
    // Allow reads, enforce shielded connection.
    0xD1,
    0x03,
    0x20,
    0xE1,
    0x40,
    // Disallow exe
    0xD3,
    0x01,
    0xFF,
};

static const uint8_t _attestation_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    17,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Key usage associated with key container: Sign
    // See table "Metadata associated with data and key objects":
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#link8051b344_ff66_4d6b_bcfd_d21bb87d05d4
    0xE1,
    0x01,
    0x10,
    // Allow writes - GenKeyPair requires this to be able to write.
    // However, writes from the host are forbidden.
    // Table "Common key objects with TAG’s and AC‘s" - 0xE0F1:
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkf056a0f7_a31f_41c3_b1d9_f270a4fe0378
    // "The GetDataObject, and SetDataObject commands are not allowed for the data part of the key
    // object even if the metadata state the access rights differently"
    0xD0,
    0x01,
    0x00,
    // Disallow reads
    0xD1,
    0x01,
    0xFF,
    // Execute: enforce shielded connection.
    // See Table 'Access Condition Identifier and Operators" -> "Conf":
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkc15dfea4_2cc2_46ae_a53b_1e6ea9487f34
    0xD3,
    0x03,
    0x20,
    0xE1,
    0x40,
};

static const uint8_t _counter_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    16,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Change/Write access. This allows updating the counter when LcsO < op.
    0xD0,
    0x03,
    0xE1,
    0xFC,
    LCSO_STATE_OPERATIONAL,
    // Allow reads, enforce shielded connection.
    0xD1,
    0x03,
    0x20,
    0xE1,
    0x40,
    // Allow exe
    0xD3,
    0x01,
    0x00,
};

static const uint8_t _password_secret_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    25,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Allow writes, enforce shielded connection.
    0xD0,
    0x03,
    0x20,
    0xE1,
    0x40,
    // Allow reads, auth referencing 0xF1D3 (`OID_PASSWORD`), enforce shielded connection
    0xD1,
    0x07,
    0x23,
    0xF1,
    0xD3,
    // &&
    0xFD,
    0x20,
    0xE1,
    0x40,
    // Execute: enforce shielded connection
    0xD3,
    0x03,
    0x20,
    0xE1,
    0x40,
    // Data object type set to AUTOREF
    0xE8,
    0x01,
    0x31,
};

static const uint8_t _password_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    27,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Allow writes, auth referencing 0xF1D2 (`OID_PASSWORD_SECRET`), enforce shielded connection.
    0xD0,
    0x07,
    0x23,
    0xF1,
    0xD2,
    // &&
    0xFD,
    0x20,
    0xE1,
    0x40,
    // Disallow reads
    0xD1,
    0x01,
    0xFF,
    // Attach execution to counter at 0xE121 (`OID_COUNTER_PASSWORD`) and enforce shielded
    // connection.
    0xD3,
    0x07,
    0x40,
    0xE1,
    0x21,
    // &&
    0xFD,
    // Enforce shielded connection. According to 4.4.1.7 "EncryptSym" shielded protection is
    // enforced anyway, but better to be explicit.
    0x20,
    0xE1,
    0x40,
    // Data object type set to AUTOREF
    0xE8,
    0x01,
    0x31,
};

static const uint8_t _counter_password_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    20,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V0,
    // Allow writes, auth referencing 0xF1D2 (`OID_PASSWORD_SECRET`), enforce shielded connection.
    0xD0,
    0x07,
    0x23,
    0xF1,
    0xD2,
    // &&
    0xFD,
    0x20,
    0xE1,
    0x40,
    // Allow reads, enforce shielded connection
    0xD1,
    0x03,
    0x20,
    0xE1,
    0x40,
    // Allow exe
    0xD3,
    0x01,
    0x00,
};

#endif

static const uint8_t _hmac_writeprotected_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    27,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V1,
    // Data object type: PRESSEC
    // See table "Data Object Types":
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkaf9aa284_1397_4161_8761_8c44fbbfa69d
    0xE8,
    0x01,
    0x21,
    // Allow writes, auth referencing 0xF1D3 (`OID_PASSWORD`), enforce shielded connection.
    0xD0,
    0x07,
    0x23,
    0xF1,
    0xD3,
    // &&
    0xFD,
    0x20,
    0xE1,
    0x40,
    // Disallow reads
    0xD1,
    0x01,
    0xFF,
    // Attach execution to counter at 0xE122 (`OID_COUNTER_HMAC_WRITEPROTECTED`) and enforce
    // shielded connection.
    0xD3,
    0x07,
    0x40,
    0xE1,
    0x22,
    // &&
    0xFD,
    // Execute: enforce shielded connection.
    // See Table 'Access Condition Identifier and Operators" -> "Conf":
    // https://github.com/Infineon/optiga-trust-m-overview/blob/98b2b9c178f0391b1ab26b52082899704dab688a/docs/OPTIGA%E2%84%A2%20Trust%20M%20Solution%20Reference%20Manual.md#linkc15dfea4_2cc2_46ae_a53b_1e6ea9487f34
    0x20,
    0xE1,
    0x40,
};

static const uint8_t _counter_hmac_writeprotected_metadata[] = {
    // Metadata tag in the data object
    0x20,
    // Number of bytes that follow
    20,
    // Set LcsO. Refer to macro to see the value or some more notes.
    0xC0,
    0x01,
    FINAL_LCSO_STATE_V1,
    // Allow writes, auth referencing 0xF1D3 (`OID_PASSWORD`), enforce shielded connection.
    0xD0,
    0x07,
    0x23,
    0xF1,
    0xD3,
    // &&
    0xFD,
    0x20,
    0xE1,
    0x40,
    // Allow reads, enforce shielded connection
    0xD1,
    0x03,
    0x20,
    0xE1,
    0x40,
    // Allow exe
    0xD3,
    0x01,
    0x00,
};
