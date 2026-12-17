// SPDX-License-Identifier: Apache-2.0

#ifndef TEST_OLED_HAL_SPI_M_DMA_H
#define TEST_OLED_HAL_SPI_M_DMA_H

#include <stdint.h>

struct _dma_resource;
struct spi_m_dma_descriptor {
    uint8_t unused;
};
enum spi_m_dma_cb_type { SPI_M_DMA_CB_TX_DONE, SPI_M_DMA_CB_ERROR };
typedef void (*spi_m_dma_cb_t)(struct _dma_resource*);

int32_t spi_m_dma_init(struct spi_m_dma_descriptor* spi, void* hw);
void spi_m_dma_enable(struct spi_m_dma_descriptor* spi);
void spi_m_dma_disable(struct spi_m_dma_descriptor* spi);
void spi_m_dma_register_callback(
    struct spi_m_dma_descriptor* spi,
    enum spi_m_dma_cb_type type,
    spi_m_dma_cb_t cb);
int32_t spi_m_dma_transfer(
    struct spi_m_dma_descriptor* spi,
    const uint8_t* tx,
    uint8_t* rx,
    uint16_t length);

#endif
