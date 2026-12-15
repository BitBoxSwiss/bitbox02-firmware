// SPDX-License-Identifier: Apache-2.0

#ifndef _MEMORY_H_
#define _MEMORY_H_

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "compiler_util.h"
#include "util.h"

#define NOISE_PUBKEY_SIZE 32

// How many multisig configurations (accounts) can be registered.
#define MEMORY_MULTISIG_NUM_ENTRIES 25

// Maximum length of the stage1 bootloader marketing version, excluding a null terminator.
#define MEMORY_BOOTLOADER_VERSION_MAX_LEN 37

// Fixed layout for stage1's consumed migration marker; preserve the chunk across writes and resets.
// Only the exact magic prevents migration. If the chunk is erased, keep bootdata valid and
// untouched until stage1 restores and verifies the marker.
#define MEMORY_BOOTDATA_MIGRATION_CONSUMED_CHUNK 7U
#define MEMORY_BOOTDATA_MIGRATION_CONSUMED_OFFSET 36U
#define MEMORY_BOOTDATA_MIGRATION_CONSUMED_LEN 4U
#define MEMORY_BOOTDATA_MIGRATION_CONSUMED_MAGIC {0x2F, 0x19, 0x4F, 0x78}

typedef enum {
    // Legacy/initial value, corresponds to the original Optiga factorysetup config.
    MEMORY_OPTIGA_CONFIG_V0,
    // Updated config V1, which configures the `OID_HMAC_WRITEPROTECTED` and
    // `OID_COUNTER_HMAC_WRITEPROTECTED` slots.
    MEMORY_OPTIGA_CONFIG_V1,
} memory_optiga_config_version_t;

typedef enum {
    // Legacy/initial value for BitBox02 and BitBox02 Nova using the initial stretch algo in
    // ATECC/Optiga.
    MEMORY_PASSWORD_STRETCH_ALGO_V0,
    // Currently used only by Optiga.
    MEMORY_PASSWORD_STRETCH_ALGO_V1,
} memory_password_stretch_algo_t;

typedef struct {
    void (*const random_32_bytes)(uint8_t* buf_out);
} memory_interface_functions_t;

typedef enum {
    // success
    MEMORY_OK,
    // invalid function parameters.
    MEMORY_ERR_INVALID_INPUT,
    // there was no more free slot available.
    MEMORY_ERR_FULL,
    // a different entry with the same name already exists.
    MEMORY_ERR_DUPLICATE_NAME,
    // memory write error or other unknown error.
    MEMORY_ERR_UNKNOWN,
} memory_result_t;

/**
 * Initializes the flash memory (including factory install when running the
 * first time).
 * @param[in] ifs Interface functions.
 * @return true on success, false on failure.
 */
USE_RESULT bool memory_setup(const memory_interface_functions_t* ifs);
USE_RESULT bool memory_reset_hww(void);

/**
 * Erases the memory area reserved to SmartEEPROM.
 */
USE_RESULT bool memory_cleanup_smarteeprom(void);

// Default device name if no name was set by the user.
extern const char* MEMORY_DEFAULT_DEVICE_NAME;

// Set device name. `name` is null terminated and `name_len` is its length excluding the null
// terminator. The name must be larger than 0 in size, consist only of safe display characters, not
// start or end with whitespace, and contain no whitespace other than space. Names longer than
// MEMORY_DEVICE_MAX_LEN_WITH_NULL - 1 bytes are truncated without splitting a UTF-8 code point.
USE_RESULT bool memory_set_device_name(const char* name, size_t name_len);

// name_out must have MEMORY_DEVICE_MAX_LEN_WITH_NULL bytes in size. If no device name is set, or if
// it is invalid, we return:
// - `MEMORY_DEFAULT_DEVICE_NAME` for non-bluetooth enabled BitBoxes
// - "BitBox ABCD" for Bluetooth-enabled BitBoxes, where ABCD are four random uppercase letters.
//    The name is cached in RAM, so the same random name is returned until reboot.
void memory_get_device_name(char* name_out);

// Migration source only. name_out must hold MEMORY_DEVICE_MAX_LEN_WITH_NULL bytes.
void memory_get_legacy_device_name(uint8_t* name_out);
bool memory_is_legacy_mnemonic_passphrase_enabled(void);

/**
 * Sets the seed's birthdate to a unix timestamp.
 * @param[in] timestamp The seed birthdate.
 */
USE_RESULT bool memory_set_seed_birthdate(uint32_t timestamp);

/**
 * Retrieves the stored seed birthdate from memory.
 * @param[out] timestamp_out Will contain the seed's birthdate or 0 if it hasn't been set.
 */
void memory_get_seed_birthdate(uint32_t* timestamp_out);

// returns true if a seed has been stored (see memory_set_encrypted_seed_and_hmac)
USE_RESULT bool memory_is_seeded(void);

/**
 * Returns true if wallet setup or recovery has completed.
 * This does not imply that a microSD backup exists.
 */
USE_RESULT bool memory_is_initialized(void);

/**
 * Sets the initialized flag to true.
 * @return true on success, false on failure.
 */
USE_RESULT bool memory_set_initialized(void);

/**
 * Returns true if the bip39 passphrase feature is enabled.
 */
USE_RESULT bool memory_is_mnemonic_passphrase_enabled(void);

/**
 * Activates or deactives the bip39 passphrase feature.
 * @return true on success, false on failure.
 */
USE_RESULT bool memory_set_mnemonic_passphrase_enabled(bool enabled);

/**
 * @return The number of failed unlock attempts.
 */
USE_RESULT uint8_t memory_get_failed_unlock_attempts(void);

/**
 * Increment failed unlock attempts counter. Default value is zero.
 * @return false if there was a write error or there would be a uint8_t overflow.
 */
USE_RESULT bool memory_increment_failed_unlock_attempts(void);

/**
 * Resets the failed unlock counter to 0.
 * @return false if there was a write error
 */
USE_RESULT bool memory_reset_failed_unlock_attempts(void);

USE_RESULT bool memory_set_encrypted_seed_and_hmac(
    const uint8_t* encrypted_seed_and_hmac,
    uint8_t len,
    memory_password_stretch_algo_t password_stretch_algo);

/**
 * Retrieves the encrypted seed and hmac.
 " param[out] encrypted_seed_and_hmac_out must have size 96.
 " param[out] len_out will contain the length of the encrypted seed.
 " param[out] password_stretch_algo_out will contain the identifier of the password stretching
 * algorithm that was used in the encryption.
 * memory_is_seeded() must return true prior to calling this
 * function, otherwise the result is undefined.
 */
USE_RESULT bool memory_get_encrypted_seed_and_hmac(
    uint8_t* encrypted_seed_and_hmac_out,
    uint8_t* len_out,
    memory_password_stretch_algo_t* password_stretch_algo_out);

void memory_get_io_protection_key(uint8_t* key_out);
void memory_get_authorization_key(uint8_t* key_out);
void memory_get_encryption_key(uint8_t* key_out);

/**
 * Persists the current attestation salt, which is part of the attestation sighash.
 */
USE_RESULT bool memory_set_attestation_bootloader_hash(const uint8_t* salt);

/**
 * Retreives the bootloader hash that is part of the attestation sighash.
 * @param[out] hash_out must be 32 bytes and will contain the result.
 */
void memory_get_attestation_bootloader_hash(uint8_t* hash_out);

/**
 * Persists the given attestation device pubkey.
 * @param[in] attestation_device_pubkey P256 NIST ECC pubkey (X and Y coordinates).
 * @return false if there was a write error or if the attestation setup was
 * already complete.
 */
USE_RESULT bool memory_set_attestation_device_pubkey(const uint8_t* attestation_device_pubkey);

/**
 * Persists the certificate generated by the host.
 * @param[in] attestation_device_pubkey (64 bytes) is provided as a sanity check, and
 * must match the already persisted pubkey (see
 * memory_set_attestation_device_pubkey()).
 * @param[in] certificate 64 bytes certificate to persist.
 * @param[in] root_pubkey_identifier 32 bytes identifier of the root pubkey
 * whose privkey generated the certificate
 * @return false if there was a write error, the pubkey does not match, or the
 * attestation setup was already complete.
 */
USE_RESULT bool memory_set_attestation_certificate(
    const uint8_t* attestation_device_pubkey,
    const uint8_t* certificate,
    const uint8_t* root_pubkey_identifier);

USE_RESULT bool memory_get_attestation_pubkey_and_certificate(
    uint8_t* pubkey_out,
    uint8_t* certificate_out,
    uint8_t* root_pubkey_identifier_out);

/**
 * Computes sha256(bootloader area).
 * @param[out] hash_out must be 32 bytes and will contain the result.
 */
void memory_bootloader_hash(uint8_t* hash_out);

/**
 * Retrieves the installed stage1 bootloader marketing version.
 *
 * @param[out] version_out Buffer that receives the version without a null terminator. Must fit
 * MEMORY_BOOTLOADER_VERSION_MAX_LEN bytes.
 * @param[out] version_len_out Number of bytes written to version_out.
 * @return false if the arguments are invalid or the stage1 header is invalid (including for legacy
 * bootloaders).
 */
USE_RESULT bool memory_get_bootloader_version(uint8_t* version_out, size_t* version_len_out);

/**
 * @param[out] version_out Receives the image version, or zero on failure if non-NULL.
 * @return false if version_out is NULL or the descriptor magic is invalid (including when no stage0
 * is installed). A valid descriptor with version zero returns true.
 */
USE_RESULT bool memory_get_stage0_version(uint16_t* version_out);

typedef struct {
    secbool_u8 value;
} auto_enter_t;

typedef struct {
    bool value;
} upside_down_t;

/**
 * Sets the auto_enter and upside_down flags read by the bootloader.
 */
USE_RESULT bool memory_bootloader_set_flags(auto_enter_t auto_enter, upside_down_t upside_down);

/**
 * @param[out] salt_root_out must be 32 bytes.
 * @return false if the key has not been initialized (memory_setup() has not
 * been called before).
 */
USE_RESULT bool memory_get_salt_root(uint8_t* salt_root_out);

#ifdef TESTING
USE_RESULT bool memory_set_salt_root(const uint8_t* salt_root);
#endif

/**
 * @param[out] private_key_out must be 32 bytes.
 * @return false if the key has not been initialized (memory_setup() has not
 * been called before).
 */
USE_RESULT bool memory_get_noise_static_private_key(uint8_t* private_key_out);

/*
 * Checks if the pubkey is stored in one of 5 slots.
 * @param[in] pubkey 32 byte noise static pubkey to store.
 * @return true if the pubkey is already stored, false if it is not stored.
 */
USE_RESULT bool memory_check_noise_remote_static_pubkey(const uint8_t* pubkey);

/*
 * Stores a noise remote static pubkey, if it is not already stored. There are 5 slots. If they are
 * all occupied, the oldest (first seen) is evicted.
 * @param[in] pubkey 32 byte noise static pubkey to store.
 * @return false on memory write error.
 */
USE_RESULT bool memory_add_noise_remote_static_pubkey(const uint8_t* pubkey);

/**
 * Store a multisig name under the multisig configuration ID (the hash of the config). At most
 * MEMORY_MULTISIG_NUM_ENTRIES different configs can be stored.
 * If a name is already stored with this hash, the old name will be overwritten.
 * It's the callers responsibility to validate the name (beyond that it must be non-empty).
 * @param[in] hash hash identifying the multisig config. Can't be 0xfffff....
 * @param[in] human readable name. Must be at most MEMORY_MULTISIG_NAME_MAX_LEN_WITH_NULL bytes,
 * including the null terminator (otherwise the name will be truncated), and non-empty.
 * @return see memory_result_t, can return MEMORY_OK, MEMORY_ERR_INVALID_INPUT, MEMORY_ERR_FULL,
 * MEMORY_ERR_DUPLICATE_NAME, MEMORY_ERR_UNKNOWN.
 */
USE_RESULT memory_result_t memory_multisig_set_by_hash(const uint8_t* hash, const char* name);

/**
 * Retrieves the name of a previously stored multisig config identified by `hash`.
 * @param[in] hash hash identifying the multisig config.
 * @param[out] name_out will contain the name. Must have at least
 * `MEMORY_MULTISIG_NAME_MAX_LEN_WITH_NULL`
 * bytes. Can be NULL.
 * @return true if the multisig config was found, false otherwise.
 */
USE_RESULT bool memory_multisig_get_by_hash(const uint8_t* hash, char* name_out);

/**
 * Enable or disable BLE during boot
 */
USE_RESULT bool memory_ble_enable(bool enable);

USE_RESULT bool memory_get_optiga_config_version(memory_optiga_config_version_t* version_out);
USE_RESULT bool memory_set_optiga_config_version(memory_optiga_config_version_t version);

#endif // _MEMORY_H_
