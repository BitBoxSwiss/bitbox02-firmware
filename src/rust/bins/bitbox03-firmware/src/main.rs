// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![no_main]

extern crate alloc;

#[cfg(feature = "board-stm32u5a9j-dk")]
use bitbox_board_stm32u5a9j_dk as board;
#[cfg(feature = "board-testboard")]
use bitbox_board_testboard as board;

mod runtime;
mod ui;

#[cortex_m_rt::entry]
fn main() -> ! {
    runtime::init();
    let mut peripherals = board::init();
    if let Err(err) = bitbox03::power::init_charger(&mut board::charger_i2c(&mut peripherals)) {
        log::error!("Battery charger initialization failed: {err}");
    }
    log::info!("Board initialized");

    ui::init();
    // Keep the board-owned backlight and reset outputs alive for the firmware lifetime.
    let hardware = board::init_display_and_touch(peripherals);
    let mut ui = ui::Ui::new(hardware.display, hardware.touch);

    log::info!("BitBox03 firmware ready");
    loop {
        if let Some(ui) = &mut ui {
            ui.poll();
        } else {
            bitbox_lvgl::timer::handler();
        }
        // Consume notifications latched while processing work before sleeping.
        cortex_m::asm::wfe();
    }
}
