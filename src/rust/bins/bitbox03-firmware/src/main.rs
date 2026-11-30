// SPDX-License-Identifier: Apache-2.0

#![no_std]
#![no_main]

#[cfg(feature = "board-stm32u5a9j-dk")]
use bitbox_board_stm32u5a9j_dk as board;
#[cfg(feature = "board-stm32u5g9j-tb")]
use bitbox_board_testboard as board;
use bitbox_platform_stm32u5 as _;
use core::panic::PanicInfo;
use cortex_m_rt::entry;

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

#[entry]
fn main() -> ! {
    #[cfg(feature = "board-stm32u5a9j-dk")]
    board::init();
    #[cfg(feature = "board-stm32u5g9j-tb")]
    let mut peripherals = board::init();
    bitbox_debug::rtt_logger_init!();
    #[cfg(feature = "board-stm32u5g9j-tb")]
    if let Err(err) = board::init_charger(&mut peripherals) {
        log::error!("Battery charger initialization failed: {err}");
    }
    log::info!("BitBox03 firmware stub");
    halt()
}
