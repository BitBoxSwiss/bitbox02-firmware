// SPDX-License-Identifier: Apache-2.0

use embassy_stm32::{
    i2c::{Config, I2c, Master},
    mode::Async,
    time::Hertz,
};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, mutex::Mutex};

pub type Bus<M = Async> = I2c<'static, M, Master>;
pub type SharedBus<M = Async> = Mutex<NoopRawMutex, Bus<M>>;
pub type Device<'a> =
    embassy_embedded_hal::shared_bus::asynch::i2c::I2cDeviceWithConfig<'a, NoopRawMutex, Bus>;

const FREQUENCY: Hertz = Hertz::khz(100);

pub fn optiga(bus: &SharedBus) -> Device<'_> {
    // Reapplying the timing toggles PE under the bus lock, clearing stale
    // peripheral state before enabling DMA after a NACK or a blocking transfer.
    Device::new(bus, FREQUENCY)
}

pub fn config() -> Config {
    let mut config = Config::default();
    config.frequency = FREQUENCY;
    config.timeout = embassy_time::Duration::from_millis(50);
    config
}
