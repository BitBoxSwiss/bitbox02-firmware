// SPDX-License-Identifier: Apache-2.0

#![no_std]

#[cfg(all(target_arch = "arm", target_os = "none"))]
use embassy_stm32::{i2c, mode::Blocking};

#[path = "../../bitbox-platform-stm32u5/src/bitbox03_memory.rs"]
pub mod memory;

#[cfg(all(target_arch = "arm", target_os = "none"))]
#[unsafe(no_mangle)]
extern "C" fn assert_failed(_file: *mut u8, line: u32) -> ! {
    panic!("ST HAL assertion failed at line {line}");
}

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub fn init() -> bitbox_platform_stm32u5::Peripherals {
    bitbox_platform_stm32u5::init(Default::default())
}

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub fn charger_i2c(
    p: &mut bitbox_platform_stm32u5::Peripherals,
) -> i2c::I2c<'_, Blocking, i2c::Master> {
    i2c::I2c::new_blocking(
        p.I2C1.reborrow(),
        p.PG14.reborrow(),
        p.PG13.reborrow(),
        Default::default(),
    )
}
