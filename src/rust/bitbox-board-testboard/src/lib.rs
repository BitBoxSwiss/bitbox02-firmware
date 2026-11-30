// SPDX-License-Identifier: Apache-2.0

#![no_std]

#[path = "../../bitbox-platform-stm32u5/src/bitbox03_memory.rs"]
pub mod memory;

#[cfg(all(target_arch = "arm", target_os = "none"))]
#[path = "../../bitbox03/src/power.rs"]
pub mod power;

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
pub fn init_charger(
    p: &mut bitbox_platform_stm32u5::Peripherals,
) -> Result<(), embassy_stm32::i2c::Error> {
    let mut bus = embassy_stm32::i2c::I2c::new_blocking(
        p.I2C1.reborrow(),
        p.PG14.reborrow(),
        p.PG13.reborrow(),
        Default::default(),
    );
    power::configure_battery_charging(&mut bus)?;
    // R5 fixes the NTC reading. Bench use assumes the pack stays at room temperature
    // (15–25 °C) throughout charging; the CS-NK5CHL permits charging at 0–45 °C.
    bitbox_npm1300::enable_charging(&mut bus)
}
