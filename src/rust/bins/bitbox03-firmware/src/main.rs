// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![no_main]

extern crate alloc;

use alloc::rc::Rc;
#[cfg(feature = "board-stm32u5a9j-dk")]
use bitbox_board_stm32u5a9j_dk as board;
#[cfg(feature = "board-testboard")]
use bitbox_board_testboard as board;
use bitbox_hal::{Hal, Ui};
use bitbox_platform_stm32u5 as _;
use core::cell::RefCell;
use core::panic::PanicInfo;
use cortex_m_rt::entry;

#[global_allocator]
static HEAP: embedded_alloc::LlffHeap = embedded_alloc::LlffHeap::empty();

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    log::error!("{info}");
    halt()
}

fn halt() -> ! {
    cortex_m::asm::bkpt();
    loop {
        cortex_m::asm::wfe();
    }
}

extern "C" fn lvgl_tick() -> u32 {
    bitbox_platform_stm32u5::tick_ms()
}

#[entry]
fn main() -> ! {
    unsafe {
        // General-purpose RAM is limited to SRAM12: 831.5 KiB for heap, stack and statics
        // (832 KiB minus 512 bytes reserved for boot arguments).
        embedded_alloc::init!(HEAP, 256 * 1024);
    }
    bitbox_debug::rtt_logger_init!();
    let peripherals = board::init();
    log::info!("Board initialized");

    bitbox_lvgl::system::init();
    bitbox_lvgl::tick::set_cb(Some(lvgl_tick));
    bitbox_lvgl::log::register_print_cb(|level, message| {
        log::info!(
            "LVGL {level:?}: {}",
            message
                .to_str()
                .unwrap_or("invalid UTF-8")
                .trim_end_matches(['\r', '\n'])
        );
    });

    // Keep the board-owned backlight and reset outputs alive for the firmware lifetime.
    let hardware = board::init_display_and_touch(peripherals);
    let mut touch = hardware.touch;
    let mut hal = bitbox03::BitBox03::new();
    let display = match hardware.display {
        Ok(mut driver) => {
            use bitbox_lvgl::{LvDisplay, LvDisplayRenderMode};
            use bitbox_platform_stm32u5::display::{Buffer, HEIGHT, WIDTH};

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
            hal.init(lvgl);
            hal.ui().switch_to_logo();
            Some((driver, LvDisplay::get_default().unwrap()))
        }
        Err(error) => {
            log::error!("Display initialization failed: {error:?}; continuing without display");
            None
        }
    };
    let mut touchscreen = display
        .is_some()
        .then(bitbox_lvgl::indev::touchscreen::TouchScreen::new);
    let mut last_display_status = bitbox_platform_stm32u5::tick_ms();

    log::info!("BitBox03 firmware ready");
    loop {
        if let (Some(touch), Some(touchscreen)) = (&mut touch, &mut touchscreen)
            && let Some(event) = touch.poll()
        {
            touchscreen.push(bitbox_lvgl::indev::touchscreen::TouchScreenEvent {
                x: i32::from(event.x),
                y: i32::from(event.y),
                pressed: event.pressed,
            });
        }
        bitbox_lvgl::timer::handler();
        if let Some((driver, lvgl)) = &display {
            let refresh = match driver.borrow_mut().poll_vsync() {
                Ok(ready) => ready,
                Err(error) => {
                    log::error!("Display stopped: {error:?}");
                    false
                }
            };
            if refresh {
                driver.borrow_mut().begin_frame();
                lvgl.refresh_now();
            }
        }
        let now = bitbox_platform_stm32u5::tick_ms();
        if now.wrapping_sub(last_display_status) >= 5000 {
            if let Some((driver, _)) = &display {
                driver.borrow_mut().log_status();
            }
            last_display_status = now;
        }
        // Consume notifications latched while processing work before sleeping.
        cortex_m::asm::wfe();
    }
}
