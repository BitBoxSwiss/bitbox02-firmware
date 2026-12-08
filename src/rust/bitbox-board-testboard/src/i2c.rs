// SPDX-License-Identifier: Apache-2.0

pub use bitbox_platform_stm32u5::i2c::{Bus, Device};
use embassy_stm32::{
    Peri,
    peripherals::{GPDMA1_CH0, GPDMA1_CH1, I2C1, PG13, PG14},
};

embassy_stm32::bind_interrupts!(struct Interrupts {
    I2C1_EV => embassy_stm32::i2c::EventInterruptHandler<I2C1>;
    I2C1_ER => embassy_stm32::i2c::ErrorInterruptHandler<I2C1>;
    GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<GPDMA1_CH0>;
    GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<GPDMA1_CH1>;
});

pub fn init(
    peripheral: Peri<'static, I2C1>,
    scl: Peri<'static, PG14>,
    sda: Peri<'static, PG13>,
    tx_dma: Peri<'static, GPDMA1_CH0>,
    rx_dma: Peri<'static, GPDMA1_CH1>,
) -> Bus {
    Bus::new(peripheral, scl, sda, tx_dma, rx_dma, Interrupts)
}
