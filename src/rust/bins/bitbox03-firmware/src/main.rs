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

#[entry]
fn main() -> ! {
    unsafe {
        embedded_alloc::init!(HEAP, 256 * 1024);
    }
    let mut peripherals = board::init();
    bitbox_debug::rtt_logger_init!();
    if let Err(err) = bitbox03::power::init_charger(&mut board::charger_i2c(&mut peripherals)) {
        log::error!("Battery charger initialization failed: {err}");
    }
    log::info!("BitBox03 firmware stub");
    halt()
}
