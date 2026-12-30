// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![cfg(all(target_arch = "arm", target_os = "none"))]

mod backlight;

use bitbox_platform_stm32u5::{
    I2cBus,
    display::{Display, Error as DisplayError},
    touch::{self, Error as TouchError, InterruptHandler, Touch},
};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_stm32::{
    exti::{ExtiInput, TriggerEdge},
    gpio::{Level, Output, Pull, Speed},
    interrupt,
    mode::Blocking,
    pac,
};

static POWER_EVENT_PENDING: AtomicBool = AtomicBool::new(false);

embassy_stm32::bind_interrupts!(struct TouchInterrupts {
    EXTI1 => InterruptHandler;
});

#[unsafe(no_mangle)]
extern "C" fn assert_failed(_file: *mut u8, line: u32) -> ! {
    panic!("ST HAL assertion failed at line {line}");
}

pub fn init() -> bitbox_platform_stm32u5::Peripherals {
    // Reading through this HAL API also clears the sticky flags for the next failure.
    let reset = unsafe { bitbox_platform_stm32u5_sys::HAL_RCC_GetResetSource() };
    log::debug!("Reset flags: {reset:#010x}");
    let mut config = bitbox_platform_stm32u5::Config::default();
    config.rcc.hse = Some(embassy_stm32::rcc::Hse {
        freq: embassy_stm32::time::Hertz(bitbox_platform_stm32u5_sys::HSE_VALUE),
        mode: embassy_stm32::rcc::HseMode::Oscillator,
    });
    let peripherals = bitbox_platform_stm32u5::init(config);
    assert_eq!(
        unsafe { bitbox_platform_stm32u5_sys::HAL_ICACHE_Enable() },
        bitbox_platform_stm32u5_sys::HAL_StatusTypeDef::HAL_OK,
    );
    peripherals
}

pub struct I2cBuses {
    i2c1: I2cBus,
}

impl I2cBuses {
    pub fn charger(&mut self) -> &mut I2cBus {
        &mut self.i2c1
    }

    pub fn touch(&mut self) -> &mut I2cBus {
        &mut self.i2c1
    }
}

pub struct Hardware {
    pub i2c: I2cBuses,
    pub pmic_interrupt: ExtiInput<'static, Blocking>,
    pub display: Result<Display, DisplayError>,
    pub touch: Option<Result<Touch, TouchError>>,
    _backlight: backlight::Backlight,
    _touch_reset: Output<'static>,
}

pub fn init_hardware(
    mut p: embassy_stm32::Peripherals,
    init_charger: impl FnOnce(&mut I2cBus),
) -> Hardware {
    let mut i2c = I2cBuses {
        i2c1: I2cBus::new_blocking(p.I2C1, p.PG14, p.PG13, touch::i2c_config()),
    };
    let pmic_interrupt = ExtiInput::new_blocking(p.PD10, p.EXTI10, Pull::None, TriggerEdge::Rising);
    init_charger(i2c.charger());

    let mut backlight = backlight::Backlight::new(p.PB9, p.TIM2, p.PB10);
    let mut panel_reset = Output::new(p.PC3, Level::Low, Speed::Low);
    let mut touch_reset = Output::new(p.PB2, Level::Low, Speed::Low);
    // The touch reset sequence holds the panel in reset for more than 20 ms.
    Touch::reset(&mut touch_reset, p.PB1.reborrow());
    panel_reset.set_high();
    let display = Display::new(panel_reset, p.LTDC, p.DSIHOST);
    let touch = display.as_ref().ok().map(|_| {
        backlight.enable();
        Touch::new(p.PB1, p.EXTI1, i2c.touch(), TouchInterrupts)
    });
    Hardware {
        i2c,
        pmic_interrupt,
        display,
        touch,
        _backlight: backlight,
        _touch_reset: touch_reset,
    }
}

#[interrupt]
fn EXTI10() {
    // Rising-edge pending bits are cleared by writing a one.
    pac::EXTI.rpr(0).write(|w| w.set_line(10, true));
    POWER_EVENT_PENDING.store(true, Ordering::Relaxed);
    cortex_m::asm::sev();
}

pub fn take_power_event() -> bool {
    POWER_EVENT_PENDING.swap(false, Ordering::Relaxed)
}
