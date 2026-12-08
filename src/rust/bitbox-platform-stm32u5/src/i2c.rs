// SPDX-License-Identifier: Apache-2.0

use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDeviceWithConfig;
use embassy_stm32::{
    Peri,
    gpio::Speed,
    i2c::{self, Config, I2c, Instance, Master, RxDma, SclPin, SdaPin, TxDma},
    interrupt::typelevel::Binding,
    mode::Async,
    time::Hertz,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::Duration;

type Driver = I2c<'static, Async, Master>;
type ConfiguredDevice<'a> = I2cDeviceWithConfig<'a, CriticalSectionRawMutex, Driver>;

pub struct Device<'a> {
    normal: ConfiguredDevice<'a>,
    wake: ConfiguredDevice<'a>,
}

fn configuration(khz: u16) -> Config {
    let mut config = Config::default();
    config.frequency = Hertz::khz(u32::from(khz));
    config.gpio_speed = Speed::Low;
    config.timeout = Duration::from_millis(100);
    config
}

impl embedded_hal_async::i2c::ErrorType for Device<'_> {
    type Error = <ConfiguredDevice<'static> as embedded_hal_async::i2c::ErrorType>::Error;
}

impl embedded_hal_async::i2c::I2c for Device<'_> {
    async fn transaction(
        &mut self,
        address: u8,
        operations: &mut [embedded_hal_async::i2c::Operation<'_>],
    ) -> Result<(), Self::Error> {
        self.normal.transaction(address, operations).await
    }
}

impl bitbox_securechip::Bus for Device<'_> {
    async fn wake(&mut self) -> Result<(), Self::Error> {
        use embedded_hal_async::i2c::I2c;
        // ATECC's general-call wake token requires at least 60 us with SDA low.
        self.wake.write(0, &[0]).await
    }
    fn set_bitrate(&mut self, khz: u16) {
        self.normal
            .set_config(Hertz::khz(u32::from(khz.clamp(100, 400))));
    }
}

pub struct Bus(Mutex<CriticalSectionRawMutex, Driver>);

impl Bus {
    pub fn new<T: Instance, TX: TxDma<T>, RX: RxDma<T>>(
        peripheral: Peri<'static, T>,
        scl: Peri<'static, impl SclPin<T>>,
        sda: Peri<'static, impl SdaPin<T>>,
        tx_dma: Peri<'static, TX>,
        rx_dma: Peri<'static, RX>,
        interrupts: impl Binding<T::EventInterrupt, i2c::EventInterruptHandler<T>>
        + Binding<T::ErrorInterrupt, i2c::ErrorInterruptHandler<T>>
        + Binding<TX::Interrupt, embassy_stm32::dma::InterruptHandler<TX>>
        + Binding<RX::Interrupt, embassy_stm32::dma::InterruptHandler<RX>>
        + 'static,
    ) -> Self {
        let config = configuration(400);
        Self(Mutex::new(I2c::new(
            peripheral, scl, sda, tx_dma, rx_dma, interrupts, config,
        )))
    }

    pub fn device(&self) -> Device<'_> {
        Device {
            normal: ConfiguredDevice::new(&self.0, Hertz::khz(400)),
            wake: ConfiguredDevice::new(&self.0, Hertz::khz(100)),
        }
    }
}
