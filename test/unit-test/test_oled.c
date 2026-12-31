// SPDX-License-Identifier: Apache-2.0

#include <driver_init.h>
#include <hal_spi_m_dma.h>
#include <memory/memory_shared.h>
#include <setjmp.h>
#include <stdarg.h>
#include <stddef.h>
#include <string.h>
#include <ui/oled/oled.h>
#include <ui/oled/oled_spi.h>
#include <cmocka.h>

static struct spi_m_dma_descriptor* _spi;
static bool _enabled;
bool interrupts_masked;
static uint8_t _screen_type;
static spi_m_dma_cb_t _callbacks[2];
static bool _cs_high = true;
static bool _data;
static bool _shifting;
static uint8_t _commands[21];
static size_t _num_commands;
static bool _expect_config;
static const uint8_t* _pending;
static uint16_t _length;
static uint8_t _sync_frame[OLED_FRAME_SIZE];
static size_t _sync_length;
static bool _complete_immediately;
static size_t _dma_pages;

uint8_t __wrap_memory_get_screen_type(void)
{
    return _screen_type;
}

void gpio_set_pin_level(int pin, bool level)
{
    if (pin == PIN_OLED_CS) {
        assert_false(_shifting);
        if (level && _expect_config) {
            const uint8_t sh1107[] = {
                0xae, 0x81, 0xff, 0x20, 0xa1, 0xc0, 0xa6, 0xa8, 0x3f, 0xd3,
                0x60, 0xd5, 0xf0, 0xd9, 0x22, 0xdb, 0x35, 0xad, 0x8a, 0xa4,
            };
            const uint8_t ssd1312[] = {
                0x00, 0x10, 0xae, 0x81, 0xff, 0x20, 0x02, 0xa0, 0xc8, 0xa6, 0xa8,
                0x3f, 0xd5, 0xf0, 0xd9, 0x22, 0xdb, 0x35, 0xad, 0x40, 0xa4,
            };
            const bool is_sh1107 = _screen_type == MEMORY_SCREEN_TYPE_SH1107;
            assert_false(_data);
            assert_int_equal(_num_commands, is_sh1107 ? sizeof(sh1107) : sizeof(ssd1312));
            assert_memory_equal(_commands, is_sh1107 ? sh1107 : ssd1312, _num_commands);
            _expect_config = false;
        }
        _cs_high = level;
    } else if (pin == PIN_OLED_CMD) {
        assert_true(_cs_high);
        _data = level;
        if (!level) {
            _num_commands = 0;
        }
    }
}

uint8_t fake_spi_flags(void)
{
    if (_shifting) {
        _shifting = false;
        return SERCOM_SPI_INTFLAG_DRE;
    }
    return SERCOM_SPI_INTFLAG_DRE | SERCOM_SPI_INTFLAG_TXC;
}

void fake_spi_write(uint8_t value)
{
    _shifting = true;
    assert_false(_cs_high);
    if (_data) {
        assert_true(_sync_length < OLED_FRAME_SIZE);
        _sync_frame[_sync_length++] = value;
    } else {
        assert_true(_num_commands < sizeof(_commands));
        _commands[_num_commands++] = value;
    }
}

int32_t spi_m_dma_init(struct spi_m_dma_descriptor* spi, void* hw)
{
    assert_false(_enabled);
    assert_non_null(spi);
    _spi = spi;
    _callbacks[SPI_M_DMA_CB_TX_DONE] = NULL;
    _callbacks[SPI_M_DMA_CB_ERROR] = NULL;
    return 0;
}

void spi_m_dma_enable(struct spi_m_dma_descriptor* spi)
{
    assert_ptr_equal(spi, _spi);
    _enabled = true;
}

void spi_m_dma_disable(struct spi_m_dma_descriptor* spi)
{
    assert_ptr_equal(spi, _spi);
    assert_true(_enabled);
    assert_null(_pending);
    _enabled = false;
}

void spi_m_dma_register_callback(
    struct spi_m_dma_descriptor* spi,
    enum spi_m_dma_cb_type type,
    spi_m_dma_cb_t cb)
{
    assert_ptr_equal(spi, _spi);
    _callbacks[type] = cb;
}

int32_t spi_m_dma_transfer(
    struct spi_m_dma_descriptor* spi,
    const uint8_t* tx,
    uint8_t* rx,
    uint16_t length)
{
    assert_ptr_equal(spi, _spi);
    assert_true(_enabled);
    assert_true(_data);
    assert_false(_cs_high);
    assert_null(rx);
    assert_null(_pending);
    assert_false(interrupts_masked);
    assert_true(oled_spi_busy());
    if (_complete_immediately) {
        const uint8_t commands[] = {0xb0 | _dma_pages, 0x00, 0x10};
        assert_int_equal(_num_commands, sizeof(commands));
        assert_memory_equal(_commands, commands, sizeof(commands));
        assert_int_equal(length, _screen_type == MEMORY_SCREEN_TYPE_SH1107 ? 64 : 128);
        assert_true(_sync_length + length <= OLED_FRAME_SIZE);
        memcpy(_sync_frame + _sync_length, tx, length);
        _sync_length += length;
        _dma_pages++;
        _shifting = true;
        _callbacks[SPI_M_DMA_CB_TX_DONE](NULL);
        return 0;
    }
    _pending = tx;
    _length = length;
    return 0;
}

static void _finish_frame(uint8_t page_size, const uint8_t* expected)
{
    const uint32_t before = oled_completed_frames();
    const uint8_t* start = _pending;
    for (size_t offset = 0; offset < OLED_FRAME_SIZE; offset += page_size) {
        const uint8_t commands[] = {0xb0 | (offset / page_size), 0x00, 0x10};
        assert_int_equal(_num_commands, sizeof(commands));
        assert_memory_equal(_commands, commands, sizeof(commands));
        assert_non_null(_pending);
        assert_ptr_equal(_pending, start + offset);
        assert_int_equal(_length, page_size);
        assert_memory_equal(_pending, expected + offset, page_size);
        _pending = NULL;
        _shifting = true;
        assert_int_equal(oled_completed_frames(), before);
        _callbacks[SPI_M_DMA_CB_TX_DONE](NULL);
    }
    assert_int_equal(oled_completed_frames(), before + 1);
    assert_null(_pending);
    assert_true(_cs_high);
}

static void test_oled_present(void** state)
{
    const uint8_t types[] = {MEMORY_SCREEN_TYPE_SH1107, MEMORY_SCREEN_TYPE_SSD1312};
    for (size_t i = 0; i < sizeof(types); i++) {
        _screen_type = types[i];
        const bool sh1107 = _screen_type == MEMORY_SCREEN_TYPE_SH1107;
        const uint8_t page_size = sh1107 ? 64 : 128;
        _complete_immediately = true;
        _dma_pages = 0;
        _sync_length = 0;
        oled_spi_init();
        assert_true(_enabled);
        assert_non_null(_callbacks[SPI_M_DMA_CB_TX_DONE]);
        assert_non_null(_callbacks[SPI_M_DMA_CB_ERROR]);
        _expect_config = true;
        oled_init();
        assert_false(_expect_config);
        const oled_pixel_fn_t set_pixel = oled_get_pixel_fn();
        const uint8_t blank[OLED_FRAME_SIZE] = {0};
        assert_int_equal(_dma_pages, OLED_FRAME_SIZE / page_size);
        assert_int_equal(_sync_length, OLED_FRAME_SIZE);
        assert_memory_equal(_sync_frame, blank, OLED_FRAME_SIZE);
        assert_int_equal(_commands[0], 0xaf);
        oled_mirror(true);
        const uint8_t mirrored[] = {sh1107 ? 0xa0 : 0xa1, sh1107 ? 0xc8 : 0xc0, 0xd3, 0x20};
        assert_int_equal(_num_commands, sh1107 ? 4 : 2);
        assert_memory_equal(_commands, mirrored, _num_commands);
        oled_mirror(false);
        const uint8_t normal[] = {sh1107 ? 0xa1 : 0xa0, sh1107 ? 0xc0 : 0xc8, 0xd3, 0x60};
        assert_int_equal(_num_commands, sh1107 ? 4 : 2);
        assert_memory_equal(_commands, normal, _num_commands);
        uint8_t first[OLED_FRAME_SIZE] = {0};
        first[sh1107 ? 64 + 18 : 256 + 9] = sh1107 ? 0x02 : 0x04;
        first[OLED_FRAME_SIZE - 1] = 0x80;
        set_pixel(9, 18, 1);
        set_pixel(127, 63, 1);
        set_pixel(128, 0, 1);
        set_pixel(-1, 0, 1);
        set_pixel(0, 64, 1);
        set_pixel(0, -1, 1);
        _dma_pages = 0;
        _sync_length = 0;
        oled_send_buffer();
        assert_false(oled_spi_busy());
        assert_true(_cs_high);
        assert_int_equal(_dma_pages, OLED_FRAME_SIZE / page_size);
        assert_int_equal(_sync_length, OLED_FRAME_SIZE);
        assert_memory_equal(_sync_frame, first, OLED_FRAME_SIZE);

        _complete_immediately = false;
        interrupts_masked = true;
        _sync_length = 0;
        oled_send_buffer();
        interrupts_masked = false;
        assert_true(_cs_high);
        assert_int_equal(_sync_length, OLED_FRAME_SIZE);
        assert_memory_equal(_sync_frame, first, OLED_FRAME_SIZE);
        assert_true(oled_present());
        const uint8_t* front = _pending;
        oled_clear_buffer();
        oled_set_pixel(0, 0, 1);
        oled_set_pixel(7, 7, 1);
        oled_set_pixel(7, 7, 0);
        assert_false(oled_present());
        _finish_frame(page_size, first);

        const uint8_t second[OLED_FRAME_SIZE] = {1};
        assert_true(oled_present());
        assert_ptr_not_equal(_pending, front);
        _finish_frame(page_size, second);

        oled_clear_buffer();
        const uint32_t before_error = oled_completed_frames();
        assert_true(oled_present());
        assert_ptr_equal(_pending, front);
        _pending = NULL;
        _callbacks[SPI_M_DMA_CB_ERROR](NULL);
        _callbacks[SPI_M_DMA_CB_TX_DONE](NULL);
        assert_int_equal(oled_completed_frames(), before_error);
        assert_null(_pending);
        assert_true(_cs_high);
        oled_clear_buffer();
        oled_set_pixel(0, 0, 1);
        assert_true(oled_present());
        _finish_frame(page_size, second);

        oled_clear_buffer();
        oled_set_pixel(0, 0, 1);
        assert_true(oled_present());
        _finish_frame(page_size, second);

        uint8_t moved[OLED_FRAME_SIZE] = {1};
        moved[sh1107 ? 4 * 64 + 16 : 2 * 128 + 32] = 1;
        moved[sh1107 ? 11 * 64 + 47 : 5 * 128 + 95] = 0x80;
        oled_set_pixel(32, 16, 1);
        oled_set_pixel(95, 47, 1);
        assert_true(oled_present());
        _finish_frame(page_size, moved);

        oled_clear_buffer();
        _complete_immediately = true;
        _dma_pages = 0;
        _sync_length = 0;
        oled_send_buffer();
        _complete_immediately = false;
        assert_true(oled_present());
        _finish_frame(page_size, blank);
        oled_off();
        assert_int_equal(_commands[0], 0xae);
        oled_spi_disable();
        assert_false(_enabled);
    }
}

int main(void)
{
    const struct CMUnitTest tests[] = {cmocka_unit_test(test_oled_present)};
    return cmocka_run_group_tests(tests, NULL, NULL);
}
