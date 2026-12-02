// SPDX-License-Identifier: Apache-2.0

use core::panic::PanicInfo;

#[global_allocator]
static HEAP: embedded_alloc::LlffHeap = embedded_alloc::LlffHeap::empty();

pub(super) fn init() {
    unsafe {
        // General-purpose RAM is limited to SRAM12: 831.5 KiB for heap, stack and statics
        // (832 KiB minus 512 bytes reserved for boot arguments).
        embedded_alloc::init!(HEAP, 256 * 1024);
    }
    bitbox_debug::rtt_logger_init!();
}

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
