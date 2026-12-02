// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![cfg(all(target_arch = "arm", target_os = "none"))]

use embassy_stm32::{i2c, mode::Blocking};

pub mod ffi {
    pub use bitbox_board_stm32u5a9j_dk_sys::*;
    #[allow(unused_imports)]
    pub use bitbox_platform_stm32u5_sys::*;
}

use bitbox_platform_stm32u5::{
    display::{Display, Error as DisplayError},
    touch::{InterruptHandler, Touch},
};
use embassy_stm32::gpio::{Level, Output, Speed};

embassy_stm32::bind_interrupts!(struct TouchInterrupts {
    EXTI8 => InterruptHandler;
});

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

pub struct DisplayAndTouch {
    pub display: Result<Display, DisplayError>,
    pub touch: Option<Touch>,
}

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
