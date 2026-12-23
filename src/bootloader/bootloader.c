// SPDX-License-Identifier: Apache-2.0

#include "bootloader.h"
#include "bootdata.h"
#include "bootloader_format.h"
#include "bootloader_version.h"
#include "mpu_regions.h"
#include "pac_ext.h"
#include "stage0/stage0_descriptor.h"

#include <bootloader/boot_args.h>
#include <bootloader/bootloader_product.h>
#include <driver_init.h>
#include <flags.h>
#include <hardfault.h>
#include <memory/memory.h>
#include <memory/memory_shared.h>
#include <memory/nvmctrl.h>
#include <pukcc/curve_p256.h>
#include <rust/rust.h>
#include <screen.h>
#include <stdint.h>
#include <string.h>
#include <ui/components/ui_images.h>
#include <ui/fonts/regular_fonts.h>
#include <ui/graphics/graphics.h>
#include <ui/oled/oled_spi.h>
#include <ui/ugui/ugui.h>
#include <usb/usb.h>
#include <usb/usb_packet.h>
#include <usb/usb_processing.h>
#include <util.h>

#if defined(BOOTLOADER_DEVELOPMENT) || PLATFORM_BITBOX02PLUS == 1
    #include <memory/memory_spi.h>
    #include <qtouch/qtouch.h>
#endif

#if PLATFORM_BITBOX02PLUS == 1
    #include <da14531/da14531.h>
    #include <da14531/da14531_protocol.h>
    #include <uart.h>
#endif

#include <assert.h>

#define BOOT_OP_LEN 2u // 1 byte op code and 1 byte parameter
#define BOOTLOADER_CMD (HID_VENDOR_FIRST + 0x03) // Hardware wallet command

// Bootloader API command op codes
//
// OP_ERASE - Erases unused firmware flash starting at an erase-block boundary.
// Receives the total number of firmware chunks to write. If non-zero, starts
// a new firmware loading session.
#define OP_ERASE ((uint8_t)'e') /* 0x65 */
// OP_REBOOT - Reboot the MCU and clear the auto_enter flag.
#define OP_REBOOT ((uint8_t)'r') /* 0x72 */
// OP_WRITE - Write a firmware chunk; the binary must be streamed in chunks.
// The command must include the chunk number in order to be written to the
// correct FLASH location. New chunks must arrive in ascending order.
#define OP_WRITE_FIRMWARE_CHUNK ((uint8_t)'w') /* 0x77 */
// OP_WRITE_SIG_DATA - Write the firmware's signature data, which is used
// for firmware verification.
#define OP_WRITE_SIG_DATA ((uint8_t)'s') /* 0x73 */
// OP_VERSIONS - Return firmware and signature data version numbers to the
// computer. Note: The bootloader version is specified in the USB descriptor.
#define OP_VERSIONS ((uint8_t)'v') /* 0x76 */
// OP_HASHES - Display firmware and signature data hashes on the screen
// and return the values to the computer.
#define OP_HASHES ((uint8_t)'h') /* 0x68 */
// OP_SCREEN_ROTATE flips the screen orientation.
#define OP_SCREEN_ROTATE ((uint8_t)'f') /* 0x66 */
// OP_SET_SHOW_FIRMWARE_HASH - Enable or disable the flag to automatically show the firmware hash.
#define OP_SET_SHOW_FIRMWARE_HASH ((uint8_t)'H') /* 0x4A */
// OP_HARDWARE - Return the secure chip variant.
#define OP_HARDWARE ((uint8_t)'W') /* 0x57 */

// API return codes
#define OP_STATUS_OK ((uint8_t)0)
#define OP_STATUS_ERR ((uint8_t)'Z')
#define OP_STATUS_ERR_VERSION ((uint8_t)'V')
#define OP_STATUS_ERR_LEN ((uint8_t)'N')
#define OP_STATUS_ERR_MACRO ((uint8_t)'M')
#define OP_STATUS_ERR_WRITE ((uint8_t)'W')
#define OP_STATUS_ERR_CHECK ((uint8_t)'C')
#define OP_STATUS_ERR_ABORT ((uint8_t)'A')
#define OP_STATUS_ERR_ERASE ((uint8_t)'E')
#define OP_STATUS_ERR_LOAD_FLAG ((uint8_t)'L')
#define OP_STATUS_ERR_INVALID_CMD ((uint8_t)'I')
#define OP_STATUS_ERR_UNLOCK ((uint8_t)'U')
#define OP_STATUS_ERR_LOCK ((uint8_t)'K')

extern volatile bool measurement_done_touch;

COMPILER_ALIGNED(128)
static struct sha_context _pukcc_sha256_context;
COMPILER_PACK_RESET()

#define FIRMWARE_CHUNK_LEN (8U * FLASH_PAGE_SIZE) // 4kB
#define FIRMWARE_BLOCK_LEN FLASH_ERASE_MIN_LEN // 8kB
#define FIRMWARE_MAX_NUM_CHUNKS \
    (FLASH_APP_LEN / FIRMWARE_CHUNK_LEN) // app len must be a multiple of chunk len
#if (FIRMWARE_MAX_NUM_CHUNKS > UINT8_MAX)
    #error "incompatible variable type"
#endif
#if (FLASH_APP_LEN % FIRMWARE_BLOCK_LEN)
    #error "app flash len must be a multiple of the firmware block len"
#endif

// Be sure to not overflow boot data area
static_assert(sizeof(((boot_data_t*)0)->fields) <= FLASH_BOOTDATA_LEN, "boot_data_t too large");
// Be sure signing pubkey data fits within a single chunk
#if (                                                                               \
    1 + 4 + /* op code + signing_pubkeys_version */                                 \
        BOOT_PUBKEY_LEN * BOOT_NUM_FIRMWARE_SIGNING_KEYS +                          \
        BOOT_SIG_LEN * BOOT_NUM_ROOT_SIGNING_KEYS + 4 /* firmware data version */ + \
        BOOT_SIG_LEN * BOOT_NUM_FIRMWARE_SIGNING_KEYS >                             \
    FIRMWARE_CHUNK_LEN)
    #error "incompatible bootloader data macro"
#endif

static bool _loading_ready = false;
static uint8_t _firmware_num_chunks = 0;
static uint8_t _firmware_next_chunk = 0;
// Indicates whether the whole app flash contains only 0xFF.
// This controls bootloader text messages on the screen.
// The value is computed at bootloader enter.
static bool _is_app_flash_empty = false;

#ifdef BOOTLOADER_DEVELOPMENT
static bool _bootdata_warning_pending = false;
#endif

#if PLATFORM_BITBOX02PLUS == 1
extern struct RustByteQueue* uart_write_queue;
#endif

// clang-format off
static const uint8_t _root_pubkeys[BOOT_NUM_ROOT_SIGNING_KEYS][BOOT_PUBKEY_LEN] = { // order is important
    {
        0x08, 0x16, 0xb6, 0x5a, 0xde, 0x0b, 0x75, 0x0f, 0xe2, 0xa5, 0xdf, 0x76, 0xb8, 0x89, 0x54, 0xdb,
        0x13, 0x62, 0xc4, 0x5f, 0xbf, 0x4d, 0xe2, 0xb8, 0x37, 0x60, 0x08, 0xff, 0x08, 0xbe, 0xad, 0xeb,
        0xf3, 0x3e, 0xda, 0xa8, 0xbd, 0x44, 0x4b, 0xcd, 0x7a, 0xc4, 0xbf, 0x61, 0x8c, 0x54, 0xfe, 0x54,
        0xcd, 0x3b, 0x3f, 0x82, 0x81, 0x70, 0xb0, 0xb4, 0x54, 0x61, 0xb7, 0xfa, 0x54, 0x5f, 0x0b, 0xb3,
    },
    {
        0xf5, 0x9d, 0x95, 0x5d, 0x26, 0x12, 0x30, 0x9f, 0xe4, 0x66, 0x11, 0x1d, 0x91, 0x8f, 0x03, 0x26,
        0xd8, 0x4f, 0xf2, 0xc1, 0x52, 0x2b, 0xce, 0x59, 0x3f, 0x6c, 0x41, 0xf8, 0xbb, 0xcc, 0x30, 0xcb,
        0x5d, 0xae, 0x60, 0x13, 0x73, 0xf7, 0x79, 0xc3, 0x05, 0x2a, 0xbc, 0x2c, 0x82, 0xf9, 0xfe, 0x67,
        0x3a, 0xb8, 0xbc, 0x6d, 0xf0, 0x1b, 0xcd, 0xeb, 0xa2, 0x69, 0xdd, 0x56, 0xaf, 0x60, 0xa1, 0xa6,
    },
    {
        0x5b, 0xa3, 0xa4, 0x2e, 0x8d, 0xd0, 0x59, 0xe0, 0x62, 0x08, 0xfb, 0x46, 0xfe, 0x8b, 0xd5, 0x2e,
        0x5e, 0xbd, 0xd5, 0x72, 0xf4, 0x4c, 0xb0, 0x43, 0xd9, 0x19, 0xbd, 0xf4, 0x7b, 0xf0, 0x51, 0x9a,
        0xff, 0xfd, 0xd9, 0x6b, 0x98, 0x4d, 0x61, 0x9f, 0xb4, 0x68, 0x4a, 0x95, 0x95, 0xab, 0x60, 0xe8,
        0xf9, 0x1f, 0xbf, 0x9c, 0x79, 0x9e, 0xef, 0x45, 0xbb, 0xac, 0x96, 0xa7, 0xe0, 0x84, 0xca, 0x1d,
    },
};
// clang-format on

const uint8_t _empty_sig[BOOT_SIG_LEN] = {0};

static void _render_bootloader_finished_marker(void)
{
    // We render the same as the firmware renders as a splash screen so it is not visually
    // distracting.
    screen_splash();
    // There will be a visible delay anyway before the firmware gets a chance to clear this, but
    // add a small delay anyway just in case.
    delay_ms(30);
}

void _binExec(void* l_code_addr) __attribute__((noreturn));
void _binExec(void* l_code_addr)
{
    __asm__(
        "mov   r1, r0        \n"
        "ldr   r0, [r1, #4]  \n"
        "ldr   sp, [r1]      \n"
        "blx   r0");
    (void)l_code_addr;
    __builtin_unreachable();
}

static void _binary_exec(void)
{
    util_log("Jumping to firmware");
    util_log_flush();
    _render_bootloader_finished_marker();
    oled_spi_disable();
    // Firmware startup reuses the RAM holding the bootloader's DMA descriptors.
    hri_dmac_clear_CTRL_DMAENABLE_bit(DMAC);
    while (hri_dmac_get_CTRL_DMAENABLE_bit(DMAC)) {
    }

    int i;

#if (FLASH_APP_START & 0x007F)
    #error "app start address not aligned"
#else
    void* app_start_addr = (void*)FLASH_APP_START;
#endif

    rand_sync_disable(&RAND_0);

    // Update MPU settings for firmware mode
    mpu_regions_firmware_init();

    __disable_irq();
    for (i = 0; i < 8; i++) {
        NVIC->ICER[i] = 0xFFFFFFFF;
    }
    for (i = 0; i < 8; i++) {
        NVIC->ICPR[i] = 0xFFFFFFFF;
    }
    __DSB();
    __ISB();
    SCB->VTOR = ((uint32_t)app_start_addr & SCB_VTOR_TBLOFF_Msk);
    __DSB();
    __ISB();
    __enable_irq();
    _binExec(app_start_addr);
}

static void _load_logo(void)
{
    image_logo_data_t logo = image_logo_data();
    const position_t pos = {
        .left = 0,
        .top = 0,
    };
    graphics_draw_image(&pos, &logo.dimensions, &logo.buffer);
}

static void _load_arrow(int x, int y, int height)
{
    int width = height * 2 - 1;
    for (int h = 0; h < height; h++) {
        for (int w = (width + 1) / 2 - h; w < (width + 1) / 2 + h + 1; w++) {
            UG_DrawPixel(x + w, y + h, C_WHITE);
        }
    }
}

static void _load_progress_bar(float progress)
{
    const uint16_t bar_height = 5;
    UG_FillFrame(0, SCREEN_HEIGHT - bar_height, SCREEN_WIDTH * progress, SCREEN_HEIGHT, C_WHITE);
}

static void _render_message(const char* message, int duration)
{
    screen_clear();
    UG_PutString(0, 0, message);
    screen_present_blocking();
    delay_ms(duration);
}

#ifdef BOOTLOADER_DEVELOPMENT
/** USB handlers pass zero to avoid blocking their response. */
static void _show_bootdata_warning(int duration)
{
    if (_bootdata_warning_pending) {
        _render_message("Bootdata invalid\nDEV DEVICE", duration);
        _bootdata_warning_pending = false;
    }
}
#endif

void bootloader_render_default_screen(void)
{
    screen_clear();
    _load_logo();
#if PLATFORM_BITBOX02PLUS == 1
    UG_PutString(0, SCREEN_HEIGHT - 9 * 2 - 5, "See the BitBoxApp");
    if (rust_communication_mode_ble_enabled() &&
        da14531_connected_state < DA14531_CONNECTED_CONNECTED_SECURED) {
        char buf[MEMORY_DEVICE_MAX_LEN_WITH_NULL] = {0};
        memory_random_name(buf);
        UG_PutString(0, SCREEN_HEIGHT - 9, buf);
    } else if (_is_app_flash_empty) {
        UG_PutString(0, SCREEN_HEIGHT - 9, "Let's get started!");
    }
#else
    if (_is_app_flash_empty) {
        UG_PutString(0, SCREEN_HEIGHT - 9 * 2, "Let's get started!");
    }
    UG_PutString(0, SCREEN_HEIGHT - 9, "See the BitBoxApp");
#endif
    screen_present_blocking();
}

#if PLATFORM_BITBOX02PLUS
void bootloader_render_ble_confirm_screen(bool confirmed)
{
    qtouch_force_calibrate();
    bootloader_pairing_request = true;
    uint32_t pairing_code_int;
    memcpy(&pairing_code_int, &bootloader_pairing_code_bytes[0], sizeof(pairing_code_int));
    pairing_code_int %= 1000000;
    char code_str[10] = {0};
    bootloader_format_pairing_code(code_str, sizeof(code_str), pairing_code_int);
    screen_clear();
    uint16_t check_width = IMAGE_DEFAULT_CHECKMARK_HEIGHT + IMAGE_DEFAULT_CHECKMARK_HEIGHT / 2 - 1;
    if (confirmed) {
        UG_PutString(15, 0, "Confirm on app");
    } else {
        UG_PutString(30, 0, "Pairing code");
        image_cross(SCREEN_WIDTH / 16, 0, IMAGE_DEFAULT_CROSS_HEIGHT);
        image_checkmark(SCREEN_WIDTH * 15 / 16 - check_width, 0, IMAGE_DEFAULT_CHECKMARK_HEIGHT);
    }
    UG_FontSelect(&font_monogram_16);
    UG_PutString(45, SCREEN_HEIGHT / 2 - 9, code_str);
    UG_FontSelect(&font_regular_9);
    screen_present_blocking();
}
#endif

static void _render_progress(float progress)
{
    screen_clear();
    _load_logo();
    if (progress > 0) {
        char label[5] = {0};
        bootloader_format_progress(label, sizeof(label), progress);
        UG_PutString(0, SCREEN_HEIGHT - 9 * 2, label);
        _load_progress_bar(progress);
    } else {
        _load_arrow(0, SCREEN_HEIGHT - 16, 10);
    }
    const char* msg = "UPGRADING";
    if (_is_app_flash_empty) {
        msg = "INSTALLING";
    }
    UG_PutString(SCREEN_WIDTH / 2 - 3, SCREEN_HEIGHT - 9 * 2, msg);
    screen_present_blocking();
}

static void _render_hash(const char* title, const uint8_t* hash)
{
    // If you change this, check the timer_buf size below.
    const uint8_t seconds = 10; // how many seconds to show screen
    const UG_S16 title_margin = 7; // Margin between title and hash
    const UG_FONT* f_mono = &font_monogram_16; // monospaced font
    const UG_FONT* f_regular = &font_regular_9; // regular font

    // Convert hash to ascii hex
    char hash_hex[2 * SHA256_DIGEST_LENGTH + 1];
    util_uint8_to_hex(hash, SHA256_DIGEST_LENGTH, hash_hex);

    // Buffer for timer. 3 bytes would be enough to hold the string up to "9s", but we do a bit more
    // just in case the number of seconds changes.
    char timer_buf[4];
    // Store the width of the timer string in pixels.
    UG_S16 timer_str_width = 0;
    // 4 lines à 16 chars, 3 newline chars, one null terminator.
    char hash_multiline[4 * 16 + 3 + 1] = {0};
    bootloader_format_hash_multiline(hash_multiline, sizeof(hash_multiline), hash_hex);

    for (uint8_t i = 1; i <= seconds; i++) {
        screen_clear();
        UG_PutString(0, 0, title);

        bootloader_format_timer(timer_buf, sizeof(timer_buf), seconds - i);
        UG_MeasureString(&timer_str_width, NULL, timer_buf);
        UG_PutString(
            SCREEN_WIDTH - timer_str_width, SCREEN_HEIGHT - f_regular->line_height, timer_buf);

        UG_FontSelect(f_mono);
        UG_PutString(0, title_margin + f_regular->line_height, hash_multiline);

        UG_FontSelect(f_regular);

        screen_present_blocking();
        delay_ms(1000);
    }
    bootloader_render_default_screen();
}

static size_t _report_status(uint8_t status, uint8_t* output)
{
    output[1] = status;
    return BOOT_OP_LEN;
}

static bool _is_erased(const void* addr, size_t len)
{
    const uint8_t* bytes = (const uint8_t*)addr;
    for (size_t i = 0; i < len; i++) {
        if (bytes[i] != 0xff) {
            return false;
        }
    }
    return true;
}

static uint8_t _firmware_erase_block(uint32_t addr)
{
    if (addr < FLASH_APP_START || addr + FIRMWARE_BLOCK_LEN > FLASH_APP_START + FLASH_APP_LEN ||
        addr % FIRMWARE_BLOCK_LEN != 0) {
        return OP_STATUS_ERR_ERASE;
    }
    if (_is_erased((const void*)addr, FIRMWARE_BLOCK_LEN)) {
        return OP_STATUS_OK;
    }
    if (flash_erase(&FLASH_0, addr, FLASH_ERASE_PAGE_NUM) != ERR_NONE) {
        return OP_STATUS_ERR_ERASE;
    }
    if (!_is_erased((const void*)addr, FIRMWARE_BLOCK_LEN)) {
        return OP_STATUS_ERR_CHECK;
    }
    return OP_STATUS_OK;
}

static size_t _api_write_chunk(const uint8_t* buf, uint8_t chunknum, uint8_t* output)
{
    if (!_loading_ready) {
        return _report_status(OP_STATUS_ERR_LOAD_FLAG, output);
    }
    _loading_ready = false;

    if (BOOT_OP_LEN + FIRMWARE_CHUNK_LEN > USB_DATA_MAX_LEN) {
        return _report_status(OP_STATUS_ERR_MACRO, output);
    }

    // The second is redundant, as _firmware_num_chunks <=
    // FIRMWARE_MAX_NUM_CHUNKS.
    if (chunknum > _firmware_num_chunks - 1 || chunknum > FIRMWARE_MAX_NUM_CHUNKS - 1) {
        return _report_status(OP_STATUS_ERR_LEN, output);
    }

    const uint32_t addr = FLASH_APP_START + chunknum * FIRMWARE_CHUNK_LEN;
    if (chunknum < _firmware_next_chunk) {
        if (!MEMEQ((const void*)addr, buf, FIRMWARE_CHUNK_LEN)) {
            return _report_status(OP_STATUS_ERR_CHECK, output);
        }
        _loading_ready = true;
        return _report_status(OP_STATUS_OK, output);
    }
    if (chunknum != _firmware_next_chunk) {
        return _report_status(OP_STATUS_ERR_LEN, output);
    }

    if (addr % FIRMWARE_BLOCK_LEN == 0) {
        uint8_t status = _firmware_erase_block(addr);
        if (status != OP_STATUS_OK) {
            return _report_status(status, output);
        }
    }
    if (!_is_erased((const void*)addr, FIRMWARE_CHUNK_LEN)) {
        return _report_status(OP_STATUS_ERR_CHECK, output);
    }

    // flash_append reads its source as uint32_t words.
    uint32_t aligned_buf[FIRMWARE_CHUNK_LEN / sizeof(uint32_t)];
    memcpy(aligned_buf, buf, sizeof(aligned_buf));
    if (flash_append(&FLASH_0, addr, (uint8_t*)aligned_buf, sizeof(aligned_buf)) != ERR_NONE) {
        return _report_status(OP_STATUS_ERR_WRITE, output);
    }

    if (!MEMEQ((const void*)addr, buf, FIRMWARE_CHUNK_LEN)) {
        return _report_status(OP_STATUS_ERR_CHECK, output);
    }

    size_t len = _report_status(OP_STATUS_OK, output);
    _firmware_next_chunk++;
    _loading_ready = true;
    return len;
}

/**
 * This function erases the padding bytes, if not already erased. Erasing starts
 * at an erase-block boundary, so if the firmware ends halfway through a block,
 * the last firmware chunk is erased here and written again later.
 *
 * The number of chunks is put into RAM in order to show the correct
 * progress in the next step flashing the firmware.
 */
static size_t _api_firmware_erase(uint8_t firmware_num_chunks, uint8_t* output)
{
    if (firmware_num_chunks > FIRMWARE_MAX_NUM_CHUNKS) {
        return _report_status(OP_STATUS_ERR_LEN, output);
    }
    if (firmware_num_chunks > 0) {
        _render_progress(0);
    }
    _loading_ready = false;
    for (uint32_t i = 0; i < (uint32_t)FLASH_APP_PAGE_NUM; i += FLASH_REGION_PAGE_NUM) {
        if (flash_unlock(&FLASH_0, FLASH_APP_START + i * FLASH_PAGE_SIZE, FLASH_REGION_PAGE_NUM) !=
            FLASH_REGION_PAGE_NUM) {
            return _report_status(OP_STATUS_ERR_UNLOCK, output);
        }
    }
    const uint32_t firmware_len = firmware_num_chunks * FIRMWARE_CHUNK_LEN;
    const uint32_t erase_start = FLASH_APP_START + firmware_len - firmware_len % FIRMWARE_BLOCK_LEN;
    for (uint32_t addr = erase_start; addr < FLASH_APP_START + FLASH_APP_LEN;
         addr += FIRMWARE_BLOCK_LEN) {
        uint8_t status = _firmware_erase_block(addr);
        if (status != OP_STATUS_OK) {
            return _report_status(status, output);
        }
    }

    if (firmware_num_chunks > 0) {
        _firmware_num_chunks = firmware_num_chunks;
        _firmware_next_chunk = 0;
        _loading_ready = true;
    }
    return _report_status(OP_STATUS_OK, output);
}

static inline version_t _parse_version(const uint8_t* start)
{
    // 4 byte little endian
    version_t version;
    memcpy(&version, start, sizeof(version));
    return version;
}

static void _hash_product_id(void)
{
    const uint16_t product_id = BB02_STAGE1_PRODUCT_ID;
    sha_sync_sha256_update(&HASH_ALGORITHM_0, (const uint8_t*)&product_id, sizeof(product_id));
}

// Computes sha256(product_id_le16 | signing_pubkeys_version | signing_pubkeys).
// pukcc_ecdsa_verify() hashes this prehash once more, so signatures cover:
// sha256(sha256(product_id_le16 | signing_pubkeys_version | signing_pubkeys)).
static void _hash_signing_keys(const boot_data_t* data, uint8_t* hash_out)
{
    sha_sync_sha256_start(&HASH_ALGORITHM_0, &_pukcc_sha256_context, false);
    _hash_product_id();
    sha_sync_sha256_update(
        &HASH_ALGORITHM_0,
        (const uint8_t*)(&data->fields.signing_pubkeys_version),
        sizeof(data->fields.signing_pubkeys_version) + sizeof(data->fields.signing_pubkeys));
    sha_sync_sha256_finish(&HASH_ALGORITHM_0, hash_out);
}

static secbool_u32 _pubkeys_verified(const boot_data_t* data)
{
    // Verify the signing keys' version and pubkeys, signed by the root keys
    volatile uint8_t valid = 0;

    uint8_t hash[SHA256_DIGEST_LENGTH];
    _hash_signing_keys(data, hash);
    for (uint8_t i = 0; i < BOOT_NUM_ROOT_SIGNING_KEYS; i++) {
        const uint8_t* sig =
            (const uint8_t*)&data->fields.root_signatures_of_signing_pubkeys + i * BOOT_SIG_LEN;
        uint8_t random[SHA256_DIGEST_LENGTH];
        if (MEMEQ(sig, _empty_sig, sizeof(_empty_sig))) {
            continue;
        }
        rand_sync_read_buf8(&RAND_0, random, sizeof(random));
        // First is sanity check
        if (pukcc_ecdsa_verify(_root_pubkeys[i], sig, random, sizeof(random), curve_p256) != 0) {
            if (pukcc_ecdsa_verify(_root_pubkeys[i], sig, hash, sizeof(hash), curve_p256) == 0) {
                valid++;
                continue;
            }
        }
        return secfalse_u32;
    }
    if (valid >= BOOT_ROOT_SIG_M) {
        return sectrue_u32;
    }
    return secfalse_u32;
}

// Computes sha256(0x01 | product_id_le16 | firmware_version | firmware).
// pukcc_ecdsa_verify() hashes this prehash once more, so signatures cover:
// sha256(sha256(0x01 | product_id_le16 | firmware_version | firmware)).
static void _firmware_hash(const boot_data_t* data, uint8_t* hash_out)
{
    const uint8_t sighash_version = 0x01;
    sha_sync_sha256_start(&HASH_ALGORITHM_0, &_pukcc_sha256_context, false);
    sha_sync_sha256_update(&HASH_ALGORITHM_0, &sighash_version, sizeof(sighash_version));
    _hash_product_id();
    sha_sync_sha256_update(
        &HASH_ALGORITHM_0,
        (const uint8_t*)&data->fields.firmware_version,
        sizeof(data->fields.firmware_version));
    sha_sync_sha256_update(&HASH_ALGORITHM_0, (const uint8_t*)FLASH_APP_START, FLASH_APP_LEN);
    sha_sync_sha256_finish(&HASH_ALGORITHM_0, hash_out);
}

static void _maybe_show_hash(const boot_data_t* data)
{
    if (!data->fields.show_firmware_hash) {
        return;
    }
    uint8_t hash[SHA256_DIGEST_LENGTH];
    _firmware_hash(data, hash);
    _render_hash("Firmware hash", hash);
}

/*
 * Check the if the signatures of the firmware hash are valid.
 * If jump = true and M signatures are valid, jump to the firmware app.
 */
static secbool_u32 _firmware_verified_jump(const boot_data_t* data, secbool_u32 jump)
{
    if (jump) {
        _maybe_show_hash(data);
    }

    for (uint32_t i = 0; i < (uint32_t)FLASH_APP_PAGE_NUM; i += FLASH_REGION_PAGE_NUM) {
        flash_lock(&FLASH_0, FLASH_APP_START + i * FLASH_PAGE_SIZE, FLASH_REGION_PAGE_NUM);
    }

    // Verify the firmware, signed by the signing keys
    if (_pubkeys_verified(data) != sectrue_u32) {
        return secfalse_u32;
    }

    volatile uint8_t valid = 0;

    uint8_t hash[SHA256_DIGEST_LENGTH];
    _firmware_hash(data, hash);
    for (uint8_t i = 0; i < BOOT_NUM_FIRMWARE_SIGNING_KEYS; i++) {
        const uint8_t* pubkey = (const uint8_t*)&data->fields.signing_pubkeys + i * BOOT_PUBKEY_LEN;
        const uint8_t* sig = (const uint8_t*)&data->fields.firmware_signatures + i * BOOT_SIG_LEN;
        uint8_t random[SHA256_DIGEST_LENGTH];
        if (MEMEQ(sig, _empty_sig, sizeof(_empty_sig))) {
            continue;
        }
        rand_sync_read_buf8(&RAND_0, random, sizeof(random));
        // First is sanity check
        if (pukcc_ecdsa_verify(pubkey, sig, random, sizeof(random), curve_p256) != 0) {
            if (pukcc_ecdsa_verify(pubkey, sig, hash, sizeof(hash), curve_p256) == 0) {
                valid++;
                continue;
            }
        }
        return secfalse_u32;
    }

    if (valid >= BOOT_FIRMWARE_SIG_M) {
        if (jump == sectrue_u32) {
            _binary_exec(); /* no return */
        }
        return sectrue_u32;
    }
    return secfalse_u32;
}

static uint8_t _write_chunk(uint32_t address, const uint8_t* data)
{
    const uint32_t lock_size = FLASH_ERASE_PAGE_NUM * FLASH_PAGE_SIZE;
    if (flash_unlock(&FLASH_0, address & ~(lock_size - 1), FLASH_REGION_PAGE_NUM) !=
        FLASH_REGION_PAGE_NUM) {
        return OP_STATUS_ERR_UNLOCK;
    }
    // Erase is handled inside of flash_write
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wdiscarded-qualifiers"
    if (flash_write(&FLASH_0, address, data, FLASH_BOOTDATA_LEN) != ERR_NONE) {
        return OP_STATUS_ERR_WRITE;
    }
#pragma GCC diagnostic pop
    if (flash_lock(&FLASH_0, address & ~(lock_size - 1), FLASH_REGION_PAGE_NUM) !=
        FLASH_REGION_PAGE_NUM) {
        return OP_STATUS_ERR_LOCK;
    }
    return OP_STATUS_OK;
}

USE_RESULT static bool _handle_invalid_bootdata(boot_data_t* bootdata_out)
{
#ifdef BOOTLOADER_DEVELOPMENT
    _bootdata_warning_pending = true;
    return bootdata_dev_recover(bootdata_out);
#else
    (void)bootdata_out;
    Abort("Invalid bootloader data");
#endif
}

USE_RESULT static bool _read_valid_bootdata(boot_data_t* bootdata_out)
{
    return bootdata_read(bootdata_out) || _handle_invalid_bootdata(bootdata_out);
}

USE_RESULT static uint8_t _write_bootdata(boot_data_t* bootdata)
{
    if (!bootdata_write(bootdata)) {
#ifdef BOOTLOADER_DEVELOPMENT
        // A failed request stays failed; the next read/boot may explicitly recover its damage.
        _bootdata_warning_pending = true;
        return OP_STATUS_ERR_WRITE;
#else
        Abort("Failed to write bootloader data");
#endif
    }
    return OP_STATUS_OK;
}

/*
 * input: firmware version | i signatures of the double hash of
 * [0x01 | product id | version | firmware app]
 */
static uint8_t _set_firmware_data(boot_data_t* data, const uint8_t* input)
{
    version_t version_new = _parse_version(input);
    // Downgrade prevention
    if (version_new < data->fields.firmware_version) {
        return OP_STATUS_ERR_VERSION;
    }

    data->fields.firmware_version = version_new;

    memcpy(
        &data->fields.firmware_signatures,
        input + sizeof(version_t),
        BOOT_SIG_LEN * BOOT_NUM_FIRMWARE_SIGNING_KEYS);

    if (_firmware_verified_jump(data, secfalse_u32) != sectrue_u32) {
        return OP_STATUS_ERR;
    }
    return OP_STATUS_OK;
}

/*
 * input:  signing pubkeys version | i signing pubkeys | j signatures of the double hash of
 * [product id | version | signing pubkeys]
 */
static uint8_t _set_signing_pubkey_data(boot_data_t* data, const uint8_t* input)
{
    version_t version_new = _parse_version(input);
    // Downgrade prevention
    if (version_new < data->fields.signing_pubkeys_version) {
        return OP_STATUS_ERR_VERSION;
    }

    data->fields.signing_pubkeys_version = version_new;

    const uint8_t* signing_pubkeys_addr = input + sizeof(version_t);
    memcpy(
        (uint8_t*)&data->fields.signing_pubkeys,
        signing_pubkeys_addr,
        sizeof(data->fields.signing_pubkeys));

    memcpy(
        &data->fields.root_signatures_of_signing_pubkeys,
        signing_pubkeys_addr + BOOT_NUM_FIRMWARE_SIGNING_KEYS * BOOT_PUBKEY_LEN,
        sizeof(data->fields.root_signatures_of_signing_pubkeys));

    if (_pubkeys_verified(data) != sectrue_u32) {
        return OP_STATUS_ERR;
    }
    return OP_STATUS_OK;
}

static size_t _api_write_sig_data(const uint8_t* input, uint8_t* output)
{
    boot_data_t data;
    if (!_read_valid_bootdata(&data)) {
        return _report_status(OP_STATUS_ERR_CHECK, output);
    }
    uint8_t status = _set_signing_pubkey_data(&data, input);
    if (status != OP_STATUS_OK) {
        return _report_status(status, output);
    }
    status = _set_firmware_data(
        &data,
        input + sizeof(version_t) + BOOT_PUBKEY_LEN * BOOT_NUM_FIRMWARE_SIGNING_KEYS +
            BOOT_SIG_LEN * BOOT_NUM_ROOT_SIGNING_KEYS);
    if (status != OP_STATUS_OK) {
        return _report_status(status, output);
    }
    return _report_status(_write_bootdata(&data), output);
}

/*
 * output filled with the firmware and signing-key prehashes passed to PUKCC verification.
 */
static size_t _api_get_hashes(const uint8_t* input, uint8_t* output)
{
    boot_data_t data;
    if (!_read_valid_bootdata(&data)) {
        return _report_status(OP_STATUS_ERR_CHECK, output);
    }
    uint8_t hash[SHA256_DIGEST_LENGTH];
    _firmware_hash(&data, hash);
    memcpy(output + BOOT_OP_LEN, hash, SHA256_DIGEST_LENGTH);

    if (input[0]) {
        _render_hash("Firmware hash", hash);
    }

    _hash_signing_keys(&data, hash);
    memcpy(output + BOOT_OP_LEN + SHA256_DIGEST_LENGTH, hash, SHA256_DIGEST_LENGTH);

    if (input[1]) {
        _render_hash("Sigkeys hash", hash);
    }

    size_t len = _report_status(OP_STATUS_OK, output);
    return len + SHA256_DIGEST_LENGTH * 2;
}

/*
 * input: one byte: 0 - disable, 1 - enable, >1: no effect.
 * output: one byte: 0 - disabled, 1: enabled.
 */
static size_t _api_set_show_firmware_hash(const uint8_t* input, uint8_t* output)
{
    boot_data_t data;
    if (!_read_valid_bootdata(&data)) {
        return _report_status(OP_STATUS_ERR_CHECK, output);
    }
    uint8_t result = OP_STATUS_OK;
    uint8_t value = input[0];
    if (value == 0 || value == 1) {
        if (data.fields.show_firmware_hash != value) {
            data.fields.show_firmware_hash = value;
            result = _write_bootdata(&data);
        }
    }
    output[BOOT_OP_LEN] = data.fields.show_firmware_hash;
    return _report_status(result, output) + 1;
}

/*
 * output filled with firmware version | signing pubkeys version | stage0 version
 */
static size_t _api_versions(uint8_t* output)
{
    boot_data_t data;
    if (!_read_valid_bootdata(&data)) {
        return _report_status(OP_STATUS_ERR_CHECK, output);
    }
    memcpy(output + BOOT_OP_LEN, (const uint8_t*)&data.fields.firmware_version, sizeof(version_t));
    memcpy(
        output + BOOT_OP_LEN + sizeof(version_t),
        (const uint8_t*)&data.fields.signing_pubkeys_version,
        sizeof(version_t));
    const bb02_stage0_descriptor_t* stage0 =
        (const bb02_stage0_descriptor_t*)BB02_STAGE0_DESCRIPTOR_ADDR;
    const uint16_t stage0_version =
        stage0->magic == BB02_STAGE0_DESCRIPTOR_MAGIC ? stage0->stage0_version : 0;
    memcpy(output + BOOT_OP_LEN + sizeof(version_t) * 2, &stage0_version, sizeof(stage0_version));
    _report_status(OP_STATUS_OK, output);
    return BOOT_OP_LEN + sizeof(version_t) * 2 + sizeof(stage0_version);
}

static void _api_reboot(void)
{
    chunk_shared_t shared_data;
    memory_read_shared_bootdata(&shared_data);
    if (shared_data.fields.auto_enter == sectrue_u8) {
        shared_data.fields.auto_enter = secfalse_u8;
        _write_chunk(FLASH_SHARED_DATA_START, shared_data.bytes);
    }
    _reset_mcu();
}

static size_t _api_screen_rotate(uint8_t* output)
{
    if (_loading_ready) {
        return _report_status(OP_STATUS_ERR_LOAD_FLAG, output);
    }
    screen_rotate();
    bootloader_render_default_screen();
    return _report_status(OP_STATUS_OK, output);
}

static size_t _api_hardware(uint8_t* output)
{
    uint8_t type = 0;
    if (memory_get_securechip_type() == MEMORY_SECURECHIP_TYPE_OPTIGA) {
        type = 1;
    }
    output[BOOT_OP_LEN] = type;
    return _report_status(OP_STATUS_OK, output) + 1;
}

static size_t _api_command(const uint8_t* input, uint8_t* output, const size_t max_out_len)
{
    memset(output, 0, max_out_len);
    output[0] = input[0]; // OP_CODE
    size_t len = 1;

    switch (output[0]) {
    case OP_VERSIONS:
        len = _api_versions(output);
        break;

    case OP_HASHES:
        len = _api_get_hashes(input + 1, output);
        break;

    case OP_SET_SHOW_FIRMWARE_HASH:
        len = _api_set_show_firmware_hash(input + 1, output);
        break;

    case OP_ERASE:
        len = _api_firmware_erase(input[1], output);
        break;

    case OP_REBOOT: {
#if PLATFORM_BITBOX02PLUS == 1
        rust_da14531_set_product(rust_util_bytes(NULL, 0), uart_write_queue);
        //  Send it now, because we are about to reset ourselves
        while (rust_bytequeue_num(uart_write_queue)) {
            uart_poll(NULL, 0, NULL, uart_write_queue);
        }
#endif
        _api_reboot();
    } break;

    case OP_WRITE_FIRMWARE_CHUNK: {
        uint8_t chunk_num = input[1];
        len = _api_write_chunk(input + 2, chunk_num, output);
        if (output[1] != OP_STATUS_OK) {
            bootloader_render_default_screen();
        } else {
            float progress = 1;
            if (_firmware_num_chunks > 1) {
                progress = (float)chunk_num / (float)(_firmware_num_chunks - 1);
            }
            _render_progress(progress);
        }
        break;
    }
    case OP_WRITE_SIG_DATA:
        len = _api_write_sig_data(input + 1, output);
        break;
    case OP_SCREEN_ROTATE:
        len = _api_screen_rotate(output);
        break;
    case OP_HARDWARE:
        len = _api_hardware(output);
        break;
    default:
        len = _report_status(OP_STATUS_ERR_INVALID_CMD, output);
        _loading_ready = false;
        char msg[100];
        bootloader_format_unknown_command(msg, sizeof(msg), input[0]);
        _render_message(msg, 1000);
        break;
    }

#ifdef BOOTLOADER_DEVELOPMENT
    _show_bootdata_warning(0);
#endif
    return len;
}

static void _api_msg(const Packet* in_packet, Packet* out_packet, const size_t max_out_len)
{
    size_t len = _api_command(in_packet->data_addr, out_packet->data_addr, max_out_len);
    out_packet->len = len;
}

static void _api_setup(void)
{
    const CMD_Callback cmd_callbacks[] = {{BOOTLOADER_CMD, _api_msg}};

    usb_processing_register_cmds(usb_processing_hww(), cmd_callbacks, 1);
}

static void _configure_security(void)
{
#ifdef BOOTLOADER_LOCKED
    // Enable boot protection if not already enabled. The
    // BOOTPROT fuse is persistent and not erased on chip erase.
    while (NVMCTRL->STATUS.bit.READY == 0) {
    }
    if (NVMCTRL->STATUS.bit.BOOTPROT != FLASH_BOOTPROTECTION) {
        // Update BOOTPROT fuse
        uint32_t fuses[2];
        fuses[0] = *((uint32_t*)NVMCTRL_FUSES_BOOTPROT_ADDR);
        fuses[1] = *(((uint32_t*)NVMCTRL_FUSES_BOOTPROT_ADDR) + 1);
        fuses[0] = (fuses[0] & ~NVMCTRL_FUSES_BOOTPROT_Msk) |
                   (FLASH_BOOTPROTECTION << NVMCTRL_FUSES_BOOTPROT_Pos);
        // Write fuses
        NVMCTRL->CTRLA.bit.WMODE = NVMCTRL_CTRLA_WMODE_MAN; // Manual write
        // SAM D5x/E5x errata 2.14.1: disable both caches while loading the page buffer.
        NVMCTRL->CTRLA.reg |= NVMCTRL_CTRLA_CACHEDIS0 | NVMCTRL_CTRLA_CACHEDIS1;
        nvmctrl_exec_cmd(NVMCTRL_CTRLB_CMD_EP); // Erase page
        nvmctrl_exec_cmd(NVMCTRL_CTRLB_CMD_PBC); // Clear page buffer
        *((uint32_t*)NVMCTRL_FUSES_BOOTPROT_ADDR) = fuses[0];
        *(((uint32_t*)NVMCTRL_FUSES_BOOTPROT_ADDR) + 1) = fuses[1];
        nvmctrl_exec_cmd(NVMCTRL_CTRLB_CMD_WQW); // Write a 128-bit word
        // Reboot for changes to take effect
        _reset_mcu();
    }

    // Hard lock the Device Service Unit, i.e., set the PAC write-protection bit,
    // which can only be cleared by a hardware reset. Because the DSU is soft
    // locked by default on reset, an unlock is required before a hard lock.
    periph_unlock(DSU);
    periph_lock_hard(DSU);

    // Set the security bit to disable hardware debug access if not already set.
    // The security bit is persistent and erased on chip erase. A chip erase is
    // disabled by hard locking the DSU.
    if (!DSU->STATUSB.bit.PROT) {
        while (NVMCTRL->STATUS.bit.READY == 0) {
        }
        do {
            NVMCTRL->CTRLB.reg = NVMCTRL_CTRLB_CMD_SSB | NVMCTRL_CTRLB_CMDEX_KEY;
            while (NVMCTRL->INTFLAG.bit.DONE == 0 || NVMCTRL->STATUS.bit.READY == 0) {
            }
        } while (NVMCTRL->INTFLAG.bit.PROGE); // Program Error flag
        // Software reset the NVMCTRL peripheral to have correct NVM state output
        NVMCTRL->CTRLB.reg = NVMCTRL_CTRLB_CMD_SWRST | NVMCTRL_CTRLB_CMDEX_KEY;
        while (NVMCTRL->STATUS.bit.READY == 0) {
        }
    }
#endif
}

#ifdef BOOTLOADER_DEVELOPMENT
static bool _development_enter(secbool_u32 firmware_verified)
{
    screen_clear();
    UG_PutString(0, 0, "    <Enter bootloader>");
    UG_PutString(0, SCREEN_HEIGHT / 2 - 11, "DEV DEVICE");
    UG_PutString(0, SCREEN_HEIGHT / 2 + 2, "NOT FOR VALUE");
    // Check that the firmware's reset handler isn't invalid.
    if (((uint32_t*)FLASH_APP_START)[1] != 0xffffffff) {
        UG_PutString(0, SCREEN_HEIGHT - 9, "        <Continue>");
    } else {
        UG_PutString(0, SCREEN_HEIGHT - 9, "    No firmware found");
    }
    #if PLATFORM_BITBOX02PLUS == 1
    struct da14531_firmware_version version;
    bool res = memory_spi_get_active_ble_firmware_version(&version);
    if (res) {
        char buf[sizeof("ble: 65535 (00112233)")];
        bootloader_format_ble_firmware_version(buf, sizeof(buf), version.version, version.hash);
        UG_PutString(0, SCREEN_HEIGHT - 18, buf);
    }
    #endif
    uint16_t ypos = SCREEN_HEIGHT / 2 - 4;
    uint16_t xpos = SCREEN_WIDTH - 10;
    if (firmware_verified != sectrue_u32) {
        // Draw cross
        UG_DrawLine(xpos, ypos, xpos + 5, ypos + 5, C_WHITE);
        UG_DrawLine(xpos + 5, ypos, xpos, ypos + 5, C_WHITE);
    } else {
        // Draw checkmark
        UG_DrawLine(xpos + 5, ypos, xpos, ypos + 5, C_WHITE);
        UG_DrawLine(xpos - 2, ypos + 3, xpos, ypos + 5, C_WHITE);
    }
    screen_present_blocking();
    while (true) {
        do {
            qtouch_process();
        } while (!measurement_done_touch);

        if (qtouch_is_scroller_active(top_slider)) {
            return true;
        }
        if (qtouch_is_scroller_active(bottom_slider) &&
            ((uint32_t*)FLASH_APP_START)[1] != 0xffffffff) {
            return false;
        }
    }
}
#endif

void bootloader_jump(void)
{
    boot_data_t bootdata;
    chunk_shared_t shared_data;

    _configure_security();
    bool bootdata_valid = bootdata_init(&bootdata);
    if (!bootdata_valid) {
        bootdata_valid = _handle_invalid_bootdata(&bootdata);
    }
    memory_read_shared_bootdata(&shared_data);

    const bool boot_args_valid = boot_args_is_valid();
    bool upside_down = shared_data.fields.upside_down != 0;
    if (boot_args_valid) {
        upside_down = boot_args_is_upside_down();
    }
    if (upside_down) {
        screen_rotate();
    }

    const bool bootloader_wait = boot_args_is_bootloader_wait();
    if (bootloader_wait) {
        boot_args_clear_command();
    }

    UG_FontSelect(&font_regular_9);

#ifdef BOOTLOADER_DEVELOPMENT
    _show_bootdata_warning(2000);
#endif

    // Failed development recovery leaves the update interface available, without using bad data.
    if (bootdata_valid && !bootloader_wait && shared_data.fields.auto_enter != sectrue_u8) {
#ifdef BOOTLOADER_DEVELOPMENT
        if (!_development_enter(_firmware_verified_jump(&bootdata, secfalse_u32))) {
            _binary_exec();
            /* no return */
        }
#else
        _firmware_verified_jump(&bootdata, sectrue_u32); // no return if firmware is valid
#endif
    }

    // App not entered. Start USB API to receive boot commands
    util_log("Not jumping to firmware");
    _is_app_flash_empty = _is_erased((const void*)FLASH_APP_START, FLASH_APP_LEN);
    bootloader_render_default_screen();
    _api_setup();
    if (usb_start() != ERR_NONE) {
        _render_message("Failed to initialize USB", 0);
    }
}
