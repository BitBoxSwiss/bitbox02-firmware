// SPDX-License-Identifier: Apache-2.0

#![no_std]

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub mod ffi {
    pub use bitbox_board_stm32u5a9j_dk_sys::*;
    #[allow(unused_imports)]
    pub use bitbox_platform_stm32u5_sys::*;
}

#[path = "../../bitbox-platform-stm32u5/src/bitbox03_memory.rs"]
pub mod memory;

#[cfg(all(target_arch = "arm", target_os = "none"))]
use bitbox_platform_stm32u5::{
    display::{Display, Error as DisplayError},
    touch::{InterruptHandler, Touch},
};
#[cfg(all(target_arch = "arm", target_os = "none"))]
use embassy_stm32::gpio::{Level, Output, Speed};

#[cfg(all(target_arch = "arm", target_os = "none"))]
embassy_stm32::bind_interrupts!(struct TouchInterrupts {
    EXTI8 => InterruptHandler;
});

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub fn init() -> bitbox_platform_stm32u5::Peripherals {
    let mut config = bitbox_platform_stm32u5::Config::default();
    config.enable_independent_io_supply = false;
    config.enable_independent_analog_supply = false;
    config.rcc.hse = Some(embassy_stm32::rcc::Hse {
        freq: embassy_stm32::time::Hertz(ffi::HSE_VALUE),
        mode: embassy_stm32::rcc::HseMode::Oscillator,
    });
    let peripherals = bitbox_platform_stm32u5::init(config);
    unsafe {
        ffi::MX_FLASH_Init();
    }
    peripherals
}

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub struct DisplayAndTouch {
    pub display: Result<Display, DisplayError>,
    pub touch: Option<Touch>,
}

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub fn init_display_and_touch(mut p: embassy_stm32::Peripherals) -> DisplayAndTouch {
    let mut reset = Output::new(p.PD5, Level::Low, Speed::Low);
    // DSI_V3 shares reset between display and touch; select the touch address first.
    Touch::reset(&mut reset, p.PE8.reborrow());
    let display = Display::new(reset, p.LTDC, p.DSIHOST);
    let touch = display
        .as_ref()
        .ok()
        .map(|_| Touch::new(p.PE8, p.EXTI8, p.PH5, p.PH4, p.I2C5, TouchInterrupts));
    DisplayAndTouch { display, touch }
}

#[cfg(not(all(target_arch = "arm", target_os = "none")))]
pub fn init() {}
