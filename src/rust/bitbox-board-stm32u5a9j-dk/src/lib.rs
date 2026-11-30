// SPDX-License-Identifier: Apache-2.0

#![no_std]

#[cfg(all(target_arch = "arm", target_os = "none"))]
use embassy_stm32::{i2c, mode::Blocking};

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub mod ffi {
    pub use bitbox_board_stm32u5a9j_dk_sys::*;
    #[allow(unused_imports)]
    pub use bitbox_platform_stm32u5_sys::*;
}

#[path = "../../bitbox-platform-stm32u5/src/bitbox03_memory.rs"]
pub mod memory;

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub fn init() -> bitbox_platform_stm32u5::Peripherals {
    let mut config = bitbox_platform_stm32u5::Config::default();
    config.enable_independent_io_supply = false;
    config.enable_independent_analog_supply = false;
    let peripherals = bitbox_platform_stm32u5::init(config);
    unsafe {
        ffi::MX_FLASH_Init();
    }
    peripherals
}

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub fn charger_i2c(
    p: &mut bitbox_platform_stm32u5::Peripherals,
) -> i2c::I2c<'_, Blocking, i2c::Master> {
    let mut config = i2c::Config::default();
    // Keep the CN9 lines idle high when no charger board is attached.
    config.scl_pullup = true;
    config.sda_pullup = true;
    i2c::I2c::new_blocking(
        p.I2C2.reborrow(),
        p.PF1.reborrow(),
        p.PF0.reborrow(),
        config,
    )
}

#[cfg(not(all(target_arch = "arm", target_os = "none")))]
pub fn init() {}
