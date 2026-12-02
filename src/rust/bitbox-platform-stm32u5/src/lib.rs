// SPDX-License-Identifier: Apache-2.0

#![no_std]

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub mod display;

#[cfg(any(test, all(target_arch = "arm", target_os = "none")))]
mod display_stats;

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub mod flash;

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub mod touch;

#[cfg(all(target_arch = "arm", target_os = "none"))]
mod inner;

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub use embassy_stm32::{Config, Peripherals};
#[cfg(all(target_arch = "arm", target_os = "none"))]
pub type I2cBus =
    embassy_stm32::i2c::I2c<'static, embassy_stm32::mode::Blocking, embassy_stm32::i2c::Master>;
#[cfg(all(target_arch = "arm", target_os = "none"))]
pub use inner::{init, tick_ms};
