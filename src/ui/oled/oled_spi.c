// SPDX-License-Identifier: Apache-2.0

#include "oled_spi.h"
#include "driver_init.h"
#include <hpl_dmac_config.h>

#if CONF_DMAC_ENABLE
    #include <hal_spi_m_dma.h>
    #include <hardfault.h>
    #include <hpl_sercom_config.h>
#endif

static void _finish_write(void)
{
    // DMA completion only means the last byte reached the SERCOM data register.
    while (!(hri_sercomspi_read_INTFLAG_reg(SERCOM3) & SERCOM_SPI_INTFLAG_TXC)) {
    }
    gpio_set_pin_level(PIN_OLED_CS, 1);
}

static void _begin_write(bool data)
{
    gpio_set_pin_level(PIN_OLED_CMD, data);
    gpio_set_pin_level(PIN_OLED_CS, 0);
}

#if CONF_DMAC_ENABLE
_Static_assert(CONF_SERCOM_3_SPI_M_DMA_TX_CHANNEL == 0, "OLED uses DMAC_0_IRQn");

static struct {
    struct spi_m_dma_descriptor descriptor;
    volatile bool busy;
    void (*volatile on_done)(void);
} _state;

static void _error(struct _dma_resource* resource)
{
    (void)resource;
    gpio_set_pin_level(PIN_OLED_CS, 1);
    _state.busy = false;
}

static void _tx_done(struct _dma_resource* resource)
{
    (void)resource;
    if (!_state.busy) {
        return;
    }
    _finish_write();
    void (*done)(void) = _state.on_done;
    _state.busy = false;
    if (done != NULL) {
        done();
    }
}

bool oled_spi_busy(void)
{
    return _state.busy;
}

void oled_spi_write_data_async(const uint8_t* buf, uint16_t len, void (*done)(void))
{
    _state.on_done = done;
    _state.busy = true;
    _begin_write(true);
    __DMB();
    if (spi_m_dma_transfer(&_state.descriptor, buf, NULL, len) != 0) {
        _error(NULL);
    }
}

static bool _can_wait_for_irq(void)
{
    return __get_IPSR() == 0 && __get_PRIMASK() == 0;
}

static void _wait(void)
{
    // Fault handlers must be able to print even when the DMA interrupt cannot run.
    if (oled_spi_busy() && !_can_wait_for_irq()) {
        NVIC_DisableIRQ(DMAC_0_IRQn);
        while (hri_dmac_get_CHCTRLA_ENABLE_bit(DMAC, 0)) {
        }
        if (!hri_dmac_get_CHINTFLAG_TERR_bit(DMAC, 0)) {
            _finish_write();
        } else {
            gpio_set_pin_level(PIN_OLED_CS, 1);
        }
        hri_dmac_clear_CHINTFLAG_reg(DMAC, 0, DMAC_CHINTFLAG_TCMPL | DMAC_CHINTFLAG_TERR);
        _state.busy = false;
        NVIC_ClearPendingIRQ(DMAC_0_IRQn);
        NVIC_EnableIRQ(DMAC_0_IRQn);
    }
    while (oled_spi_busy()) {
    }
}
#endif

/**
 * Set pins for SPI peripheral
 */
static void _set_pins(void)
{
    // CLK
    gpio_set_pin_direction(PIN_SPI_CLK, GPIO_DIRECTION_OUT);
    gpio_set_pin_level(PIN_SPI_CLK, false);
    gpio_set_pin_function(PIN_SPI_CLK, PINMUX_PA16D_SERCOM3_PAD1);
    // MOSI
    gpio_set_pin_direction(PIN_SPI_MOSI, GPIO_DIRECTION_OUT);
    gpio_set_pin_level(PIN_SPI_MOSI, false);
    gpio_set_pin_function(PIN_SPI_MOSI, PINMUX_PA17D_SERCOM3_PAD0);
    // MISO
    gpio_set_pin_direction(PIN_SPI_MISO, GPIO_DIRECTION_IN);
    gpio_set_pin_pull_mode(PIN_SPI_MISO, GPIO_PULL_OFF);
    gpio_set_pin_function(PIN_SPI_MISO, PINMUX_PA18D_SERCOM3_PAD2);
}

/**
 * Initialize SPI peripheral
 */
void oled_spi_init(void)
{
    hri_gclk_write_PCHCTRL_reg(
        GCLK, SERCOM3_GCLK_ID_CORE, CONF_GCLK_SERCOM3_CORE_SRC | (1U << GCLK_PCHCTRL_CHEN_Pos));
    hri_gclk_write_PCHCTRL_reg(
        GCLK, SERCOM3_GCLK_ID_SLOW, CONF_GCLK_SERCOM3_SLOW_SRC | (1U << GCLK_PCHCTRL_CHEN_Pos));
    hri_mclk_set_APBBMASK_SERCOM3_bit(MCLK);
#if CONF_DMAC_ENABLE
    if (spi_m_dma_init(&_state.descriptor, SERCOM3) != 0) {
        Abort("OLED DMA init");
    }
    _set_pins();
    spi_m_dma_enable(&_state.descriptor);
    hri_sercomspi_wait_for_sync(SERCOM3, SERCOM_SPI_SYNCBUSY_ENABLE);
    // ASF4 enables RX during initialization, but the display is write-only.
    hri_sercomspi_clear_CTRLB_RXEN_bit(SERCOM3);
    hri_sercomspi_wait_for_sync(SERCOM3, SERCOM_SPI_SYNCBUSY_CTRLB);
    spi_m_dma_register_callback(&_state.descriptor, SPI_M_DMA_CB_TX_DONE, _tx_done);
    spi_m_dma_register_callback(&_state.descriptor, SPI_M_DMA_CB_ERROR, _error);
#else
    SPI_OLED_init();
    _set_pins();
    SPI_OLED_enable();
#endif
}

void oled_spi_disable(void)
{
#if CONF_DMAC_ENABLE
    spi_m_dma_disable(&_state.descriptor);
    hri_sercomspi_wait_for_sync(SERCOM3, SERCOM_SPI_SYNCBUSY_ENABLE);
#else
    SPI_OLED_disable();
#endif
}

static void _write(bool data, const uint8_t* buf, uint16_t len)
{
#if CONF_DMAC_ENABLE
    _wait();
    if (data && _can_wait_for_irq()) {
        oled_spi_write_data_async(buf, len, NULL);
        _wait();
        return;
    }
#endif
    _begin_write(data);
    for (size_t i = 0; i < len; i++) {
        while (!(hri_sercomspi_read_INTFLAG_reg(SERCOM3) & SERCOM_SPI_INTFLAG_DRE)) {
        }
        hri_sercomspi_write_DATA_reg(SERCOM3, buf[i]);
    }
    _finish_write();
}

void oled_spi_write_commands(const uint8_t* buf, uint16_t len)
{
    _write(false, buf, len);
}

void oled_spi_write_data(const uint8_t* buf, uint16_t len)
{
    _write(true, buf, len);
}

void oled_spi_write_cmd(uint8_t command)
{
    _write(false, &command, 1);
}

void oled_spi_write_cmd_with_param(uint8_t command, uint8_t value)
{
    const uint8_t buf[] = {command, value};
    _write(false, buf, sizeof(buf));
}
