// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![cfg(all(target_arch = "arm", target_os = "none"))]

pub mod ffi {
    pub use bitbox_board_stm32u5a9j_dk_sys::*;
    #[allow(unused_imports)]
    pub use bitbox_platform_stm32u5_sys::*;
}

use bitbox_platform_stm32u5::{
    display::{Display, Error as DisplayError},
    i2c::{Bus, Device, SharedBus},
    touch::{self, Error as TouchError, InterruptHandler, Touch},
};
use embassy_stm32::{
    dma,
    gpio::{Level, Output, Speed},
    i2c,
    mode::Blocking,
    peripherals::{GPDMA1_CH0, GPDMA1_CH1, I2C2},
};

embassy_stm32::bind_interrupts!(struct I2cInterrupts {
    I2C2_EV => i2c::EventInterruptHandler<I2C2>;
    I2C2_ER => i2c::ErrorInterruptHandler<I2C2>;
    GPDMA1_CHANNEL0 => dma::InterruptHandler<GPDMA1_CH0>;
    GPDMA1_CHANNEL1 => dma::InterruptHandler<GPDMA1_CH1>;
});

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

pub struct I2cBuses {
    i2c2: SharedBus,
    i2c5: SharedBus<Blocking>,
}

impl I2cBuses {
    pub fn charger(&self) -> &SharedBus {
        &self.i2c2
    }

    pub fn optiga(&self) -> Device<'_> {
        bitbox_platform_stm32u5::i2c::optiga(&self.i2c2)
    }

    pub fn touch(&self) -> &SharedBus<Blocking> {
        &self.i2c5
    }
}

pub struct Hardware {
    pub i2c: I2cBuses,
    pub display: Result<Display, DisplayError>,
    pub touch: Option<Result<Touch, TouchError>>,
}

pub fn init_hardware(
    mut p: embassy_stm32::Peripherals,
    init_charger: impl FnOnce(&mut Bus),
) -> Hardware {
    let mut config = bitbox_platform_stm32u5::i2c::config();
    // Keep the CN9 lines idle high when no charger board is attached.
    config.scl_pullup = true;
    config.sda_pullup = true;
    let mut i2c2 = Bus::new(
        p.I2C2,
        p.PF1,
        p.PF0,
        p.GPDMA1_CH0,
        p.GPDMA1_CH1,
        I2cInterrupts,
        config,
    );
    let mut i2c5 = Bus::new_blocking(p.I2C5, p.PH5, p.PH4, touch::i2c_config());
    init_charger(&mut i2c2);

    let mut reset = Output::new(p.PD5, Level::Low, Speed::Low);
    // DSI_V3 shares reset between display and touch; select the touch address first.
    Touch::reset(&mut reset, p.PE8.reborrow());
    let display = Display::new(reset, p.LTDC, p.DSIHOST);
    let touch = display
        .as_ref()
        .ok()
        .map(|_| Touch::new(p.PE8, p.EXTI8, &mut i2c5, TouchInterrupts));
    Hardware {
        i2c: I2cBuses {
            i2c2: SharedBus::new(i2c2),
            i2c5: SharedBus::new(i2c5),
        },
        display,
        touch,
    }
}
