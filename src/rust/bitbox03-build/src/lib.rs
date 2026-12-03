// SPDX-License-Identifier: Apache-2.0

use bitbox03_memory as memory;
use std::path::Path;

fn hex_addr(addr: usize) -> String {
    format!("0x{addr:08X}")
}

fn len_expr(len: usize) -> String {
    if len.is_multiple_of(1024) {
        format!("{}K", len / 1024)
    } else {
        len.to_string()
    }
}

fn region(name: &str, attrs: &str, origin: usize, len: usize) -> String {
    format!(
        "  {name:<22} ({attrs}) : ORIGIN = {}, LENGTH = {}\n",
        hex_addr(origin),
        len_expr(len)
    )
}

fn memory_x() -> String {
    let mut out = String::from("MEMORY\n{\n");
    out.push_str(&region(
        "BOOT_ARGS",
        "xrw",
        memory::BOOT_ARGS_ADDR,
        memory::BOOT_ARGS_LEN,
    ));
    // Boot stages use the contiguous SRAM1/2/3/5 range.
    out.push_str(&region("SRAM", "xrw", memory::RAM_ADDR, memory::RAM_LEN));
    out.push_str(&region(
        "SRAM12",
        "xrw",
        memory::RAM_ADDR,
        memory::SRAM3_ADDR - memory::RAM_ADDR,
    ));
    // SRAM3's final 64 KiB holds ECC when enabled (RM0456, SRAM3 ECC management).
    out.push_str(&region(
        "SRAM3",
        "rw",
        memory::SRAM3_ADDR,
        memory::SRAM3_LEN - 64 * 1024,
    ));
    out.push_str(&region(
        "SRAM5",
        "rw",
        memory::SRAM5_ADDR,
        memory::SRAM5_LEN,
    ));
    out.push_str(&region(
        "SRAM4",
        "xrw",
        memory::SRAM4_ADDR,
        memory::SRAM4_LEN,
    ));
    out.push_str(&region(
        "BOOT0_FLASH",
        "rx",
        memory::BOOT0_ADDR,
        memory::BOOT0_MAX_LEN,
    ));
    out.push_str(&region(
        "BOOT1_FLASH",
        "rx",
        memory::BOOT1_ADDR,
        memory::BOOT1_MAX_LEN,
    ));
    out.push_str(&region(
        "FW_FLASH",
        "rx",
        memory::FIRMWARE_ADDR,
        memory::FIRMWARE_MAX_LEN,
    ));
    out.push_str(&region(
        "VENDOR_DATA",
        "rx",
        memory::VENDOR_DATA_ADDR,
        memory::VENDOR_DATA_LEN,
    ));
    out.push_str(&region(
        "USER_DATA",
        "rx",
        memory::USER_DATA_ADDR,
        memory::USER_DATA_LEN,
    ));
    out.push_str(&region(
        "DFU_BOOT1",
        "rx",
        memory::DFU_BOOT1_ADDR,
        memory::DFU_BOOT1_MAX_LEN,
    ));
    out.push_str(&region("GRAM", "xrw", memory::GRAM_ADDR, memory::GRAM_LEN));
    out.push_str("}\n");
    out
}

pub fn generate_memory_x(out_dir: &Path) {
    std::fs::write(out_dir.join("memory.x"), memory_x()).expect("write memory layout script");
}

pub fn generate_factorysetup_memory_x(out_dir: &Path) {
    let contents = format!(
        concat!(
            "MEMORY\n",
            "{{\n",
            "  BOOT_ARGS (xrw) : ORIGIN = 0x{:08X}, LENGTH = {}\n",
            "  RAM (xrw)       : ORIGIN = 0x{:08X}, LENGTH = {}\n",
            "  RAM_CODE (xrw)  : ORIGIN = 0x{:08X}, LENGTH = {}\n",
            "}}\n",
        ),
        memory::BOOT_ARGS_ADDR,
        memory::BOOT_ARGS_LEN,
        memory::FACTORYSETUP_RAM_ADDR,
        memory::FACTORYSETUP_RAM_LEN,
        memory::FACTORYSETUP_RAM_CODE_ADDR,
        memory::FACTORYSETUP_RAM_CODE_LEN,
    );
    std::fs::write(out_dir.join("memory.x"), contents).expect("write memory layout script");
}
