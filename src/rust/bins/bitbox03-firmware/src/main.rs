// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![no_main]

extern crate alloc;

#[cfg(feature = "board-stm32u5a9j-dk")]
use bitbox_board_stm32u5a9j_dk as board;
#[cfg(feature = "board-testboard")]
use bitbox_board_testboard as board;
use bitbox_platform_stm32u5::tick_ms;
use bitbox03::power;

mod runtime;
mod ui;

#[cortex_m_rt::entry]
fn main() -> ! {
    runtime::init();
    let peripherals = board::init();
    log::info!("Board initialized");

    ui::init();
    // Keep the board-owned backlight and reset outputs alive for the firmware lifetime.
    let mut hardware = board::init_hardware(peripherals, |i2c| {
        // Retry a transient startup failure once. The dev kit may have no charger.
        if let Err(err) = power::init_charger(i2c).or_else(|_| power::init_charger(i2c)) {
            log::error!("Battery charger initialization failed: {err}");
        }
    });
    let mut ui = ui::Ui::new(hardware.display, hardware.touch);

    let mut power_pending = false;
    let mut power_retry: Option<(u32, u32)> = None;
    log::info!("BitBox03 firmware ready");
    loop {
        if let Some(ui) = &mut ui {
            if let Err(error) = ui.poll(hardware.i2c.touch()) {
                log::error!("DMA2D disabled: {error:?}");
            }
        } else {
            bitbox_lvgl::timer::handler();
        }

        power_pending |= board::take_power_event();
        let retry_due = power_retry.is_some_and(|(failed_at_ms, delay_ms)| {
            tick_ms().wrapping_sub(failed_at_ms) >= delay_ms
        });
        if power_pending || retry_due {
            match power::handle_power_event(hardware.i2c.charger()) {
                Ok(()) => {
                    power_retry = None;
                    power_pending = hardware.pmic_interrupt.is_high();
                }
                Err(err) => {
                    let delay_ms = match power_retry {
                        None => {
                            log::error!("Failed to handle power event: {err}");
                            10
                        }
                        Some((_, delay_ms)) => (delay_ms * 10).min(1_000),
                    };
                    // Retry even if the PMIC flags were already cleared.
                    power_pending = false;
                    power_retry = Some((tick_ms(), delay_ms));
                }
            }
        }

        // Consume notifications latched while processing work before sleeping.
        if !power_pending {
            cortex_m::asm::wfe();
        }
    }
}
