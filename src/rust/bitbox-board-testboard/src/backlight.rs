// SPDX-License-Identifier: Apache-2.0

use embassy_stm32::{
    Peri,
    gpio::{Level, Output, OutputType, Speed},
    peripherals,
    time::Hertz,
    timer::{
        Channel,
        low_level::CountingMode,
        simple_pwm::{PwmPin, SimplePwm},
    },
};

pub(crate) struct Backlight {
    enable: Output<'static>,
    pwm: SimplePwm<'static, peripherals::TIM2>,
}

impl Backlight {
    pub(crate) fn new(
        enable_pin: Peri<'static, peripherals::PB9>,
        timer: Peri<'static, peripherals::TIM2>,
        pwm_pin: Peri<'static, peripherals::PB10>,
    ) -> Self {
        Self {
            enable: Output::new(enable_pin, Level::Low, Speed::Low),
            pwm: SimplePwm::new(
                timer,
                None,
                None,
                Some(PwmPin::new(pwm_pin, OutputType::PushPull)),
                None,
                Hertz(20_000),
                CountingMode::EdgeAlignedUp,
            ),
        }
    }

    pub(crate) fn enable(&mut self) {
        // Higher backlight duty caused faults during testboard bring-up.
        self.pwm.channel(Channel::Ch3).set_duty_cycle_percent(10);
        self.pwm.channel(Channel::Ch3).enable();
        self.enable.set_high();
        log::trace!("Backlight enabled; duty 10%");
    }
}
