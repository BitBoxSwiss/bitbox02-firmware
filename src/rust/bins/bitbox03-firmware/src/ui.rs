// SPDX-License-Identifier: Apache-2.0

use crate::board::I2cBuses;
use alloc::rc::Rc;
use bitbox_hal::{Hal, Ui as _};
use bitbox_lvgl::{
    LvDisplay, LvDisplayRefreshError, LvDisplayRenderMode,
    indev::touchscreen::{TouchScreen, TouchScreenEvent},
};
use bitbox_platform_stm32u5::{
    display::{Buffer, Display, Error, HEIGHT, WIDTH},
    touch::{Error as TouchError, Touch},
};
use core::cell::RefCell;

extern "C" fn lvgl_tick() -> u32 {
    bitbox_platform_stm32u5::tick_ms()
}

#[cfg(feature = "rtt")]
fn log_lvgl(level: bitbox_lvgl::LvLogLevel, message: &core::ffi::CStr) {
    use bitbox_lvgl::log as lvgl;

    let (level, prefix) = match level as u32 {
        lvgl::LV_LOG_LEVEL_INFO => (log::Level::Info, "[Info]"),
        lvgl::LV_LOG_LEVEL_WARN => (log::Level::Warn, "[Warn]"),
        lvgl::LV_LOG_LEVEL_ERROR => (log::Level::Error, "[Error]"),
        lvgl::LV_LOG_LEVEL_USER => (log::Level::Info, "[User]"),
        _ => return,
    };
    let message = message
        .to_str()
        .unwrap_or("invalid UTF-8")
        .trim_end_matches(['\r', '\n']);
    let message = message.strip_prefix(prefix).unwrap_or(message).trim_start();
    log::log!(target: "lvgl", level, "{message}");
}

pub(super) fn init() {
    bitbox_lvgl::system::init();
    bitbox_lvgl::tick::set_cb(Some(lvgl_tick));
    #[cfg(feature = "rtt")]
    bitbox_lvgl::log::register_print_cb(log_lvgl);
}

pub(super) struct Ui {
    driver: Rc<RefCell<Display>>,
    lvgl: LvDisplay,
    touch: Option<Touch>,
    touchscreen: TouchScreen,
    last_display_status: u32,
}

impl Ui {
    pub(super) fn new(
        display: Result<Display, Error>,
        touch: Option<Result<Touch, TouchError>>,
    ) -> Option<Self> {
        let mut driver = match display {
            Ok(driver) => driver,
            Err(error) => {
                log::error!("Display initialization failed: {error:?}; continuing without display");
                return None;
            }
        };
        let touch = touch.transpose().unwrap_or_else(|error| {
            log::error!("Touch initialization failed: {error:?}");
            None
        });
        let [back, front] = driver.take_framebuffers().unwrap();
        let addresses = [back.as_ptr() as usize, front.as_ptr() as usize];
        let lvgl = LvDisplay::new(WIDTH as i32, HEIGHT as i32).unwrap();
        lvgl.delete_refresh_timer();
        lvgl.set_buffers(
            back,
            Some(front),
            LvDisplayRenderMode::LV_DISPLAY_RENDER_MODE_DIRECT,
        )
        .unwrap();
        let driver = Rc::new(RefCell::new(driver));
        let flush_driver = Rc::clone(&driver);
        lvgl.set_flush_cb(move |display, _area, pixels| {
            if display.flush_is_last() {
                let buffer = if pixels as usize == addresses[0] {
                    Buffer::First
                } else {
                    assert_eq!(pixels as usize, addresses[1]);
                    Buffer::Second
                };
                if let Err(error) = flush_driver.borrow_mut().present(buffer) {
                    log::error!("Display stopped: {error:?}");
                }
            }
        });
        let mut hal = bitbox03::BitBox03::new();
        hal.init(lvgl);
        hal.ui().switch_to_logo();
        Some(Self {
            driver,
            lvgl: LvDisplay::get_default().unwrap(),
            touch,
            touchscreen: TouchScreen::new(),
            last_display_status: bitbox_platform_stm32u5::tick_ms(),
        })
    }

    fn poll_touch(&mut self, i2c: &I2cBuses) {
        if let Some(touch) = &mut self.touch {
            let Ok(mut bus) = i2c.touch().try_lock() else {
                return;
            };
            match touch.poll(&mut *bus) {
                Ok(Some(event)) => self.touchscreen.push(TouchScreenEvent {
                    x: i32::from(event.x),
                    y: i32::from(event.y),
                    pressed: event.pressed,
                }),
                Ok(None) => (),
                Err(error) => log::error!("Touch polling failed: {error:?}"),
            }
        }
    }

    pub(super) fn poll(&mut self, i2c: &I2cBuses) -> Result<(), LvDisplayRefreshError> {
        let refresh = match self.driver.borrow_mut().poll_vsync() {
            Ok(ready) => ready,
            Err(error) => {
                log::error!("Display stopped: {error:?}");
                false
            }
        };
        if self.driver.borrow().is_active() {
            self.poll_touch(i2c);
            // LVGL keeps reading the last touch state even without new events.
            bitbox_lvgl::timer::handler();
        }
        if refresh {
            self.driver.borrow_mut().begin_frame();
            self.lvgl.refresh_now()?;
        }
        let now = bitbox_platform_stm32u5::tick_ms();
        if now.wrapping_sub(self.last_display_status) >= 5000 {
            self.driver.borrow_mut().log_status();
            self.last_display_status = now;
        }
        Ok(())
    }
}
