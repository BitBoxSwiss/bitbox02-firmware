// SPDX-License-Identifier: Apache-2.0

use embassy_stm32::{
    i2c::{Config, I2c, Master},
    mode::Async,
    time::Hertz,
};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, mutex::Mutex};

pub type Bus<M = Async> = I2c<'static, M, Master>;
pub type SharedBus<M = Async> = Mutex<NoopRawMutex, Bus<M>>;

pub fn config() -> Config {
    let mut config = Config::default();
    config.frequency = Hertz::khz(100);
    config.timeout = embassy_time::Duration::from_millis(50);
    config
}
