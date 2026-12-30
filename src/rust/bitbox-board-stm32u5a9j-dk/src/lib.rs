// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![cfg(all(target_arch = "arm", target_os = "none"))]

pub mod ffi {
    pub use bitbox_board_stm32u5a9j_dk_sys::*;
    #[allow(unused_imports)]
    pub use bitbox_platform_stm32u5_sys::*;
}

use bitbox_platform_stm32u5::{
    I2cBus,
    display::{Display, Error as DisplayError},
    touch::{self, Error as TouchError, InterruptHandler, Touch},
};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_stm32::{
    exti::{ExtiInput, TriggerEdge},
    gpio::{Level, Output, Pull, Speed},
    i2c, interrupt,
    mode::Blocking,
    pac,
};

static POWER_EVENT_PENDING: AtomicBool = AtomicBool::new(false);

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
    i2c2: I2cBus,
    i2c5: I2cBus,
}

impl I2cBuses {
    pub fn charger(&mut self) -> &mut I2cBus {
        &mut self.i2c2
    }

    pub fn touch(&mut self) -> &mut I2cBus {
        &mut self.i2c5
    }
}

pub struct Hardware {
    pub i2c: I2cBuses,
    pub pmic_interrupt: ExtiInput<'static, Blocking>,
    pub display: Result<Display, DisplayError>,
    pub touch: Option<Result<Touch, TouchError>>,
}

pub fn init_hardware(
    mut p: embassy_stm32::Peripherals,
    init_charger: impl FnOnce(&mut I2cBus),
) -> Hardware {
    let mut config = i2c::Config::default();
    config.timeout = embassy_time::Duration::from_millis(50);
    // Keep the CN9 lines idle high when no charger board is attached.
    config.scl_pullup = true;
    config.sda_pullup = true;
    let mut i2c = I2cBuses {
        i2c2: I2cBus::new_blocking(p.I2C2, p.PF1, p.PF0, config),
        i2c5: I2cBus::new_blocking(p.I2C5, p.PH5, p.PH4, touch::i2c_config()),
    };
    // Keep CN10 pin 34 low when no charger board is attached.
    let pmic_interrupt = ExtiInput::new_blocking(p.PF5, p.EXTI5, Pull::Down, TriggerEdge::Rising);
    init_charger(i2c.charger());

    let mut reset = Output::new(p.PD5, Level::Low, Speed::Low);
    // DSI_V3 shares reset between display and touch; select the touch address first.
    Touch::reset(&mut reset, p.PE8.reborrow());
    let display = Display::new(reset, p.LTDC, p.DSIHOST);
    let touch = display
        .as_ref()
        .ok()
        .map(|_| Touch::new(p.PE8, p.EXTI8, i2c.touch(), TouchInterrupts));
    Hardware {
        i2c,
        pmic_interrupt,
        display,
        touch,
    }
}

#[interrupt]
fn EXTI5() {
    // Rising-edge pending bits are cleared by writing a one.
    pac::EXTI.rpr(0).write(|w| w.set_line(5, true));
    POWER_EVENT_PENDING.store(true, Ordering::Relaxed);
    cortex_m::asm::sev();
}

pub fn take_power_event() -> bool {
    POWER_EVENT_PENDING.swap(false, Ordering::Relaxed)
}
