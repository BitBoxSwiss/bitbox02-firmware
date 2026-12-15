#[cfg(feature = "board-stm32u5a9j-dk")]
use bitbox_board_stm32u5a9j_dk_build::build_hal_overrides_object;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run_command(command: &mut Command, description: &str) {
    let status = command.status().unwrap_or_else(|err| {
        panic!("failed to execute {description}: {err}");
    });
    assert!(
        status.success(),
        "{description} failed with status {status}"
    );
}

fn generate_header_object(manifest_dir: &Path, out_dir: &Path, repo_root: &Path) {
    let script = repo_root.join("scripts/image_header.py");
    let header_manifest = manifest_dir.join("image_header.json");
    let header_bin = out_dir.join("bitbox03-firmware-header.bin");
    let header_object = out_dir.join("bitbox03-firmware-header.o");

    println!("cargo::rerun-if-changed={}", script.display());
    println!("cargo::rerun-if-changed={}", header_manifest.display());

    run_command(
        Command::new("python3")
            .arg(&script)
            .arg("render-header")
            .arg("--manifest")
            .arg(&header_manifest)
            .arg("--output")
            .arg(&header_bin),
        "render firmware image header",
    );

    run_command(
        Command::new("arm-none-eabi-objcopy")
            .arg("-I")
            .arg("binary")
            .arg("-O")
            .arg("elf32-littlearm")
            .arg("-B")
            .arg("arm")
            .arg("--rename-section")
            .arg(".data=.image_header,alloc,load,readonly,data,contents")
            .arg(&header_bin)
            .arg(&header_object),
        "convert firmware image header to object",
    );

    println!("cargo::rustc-link-arg={}", header_object.display());
}

fn main() {
    let target = std::env::var("TARGET").expect("TARGET not set");
    if target.starts_with("thumb") {
        if cfg!(feature = "board-stm32u5a9j-dk") == cfg!(feature = "board-testboard") {
            panic!("select exactly one BitBox03 board feature")
        }

        let manifest_dir =
            PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR not set"));
        let repo_root = manifest_dir.join("../../../..");

        let lds_from = manifest_dir.join("bitbox03-firmware.ld");
        let lds_to = out_dir.join("bitbox03-firmware.ld");
        println!("cargo::rerun-if-changed={}", lds_from.display());
        std::fs::copy(lds_from, &lds_to).expect("copy linker script");
        bitbox03_build::generate_memory_x(&out_dir);
        generate_header_object(&manifest_dir, &out_dir, &repo_root);

        // Search paths to linker scripts
        println!("cargo::rustc-link-search={}", out_dir.display());

        println!(
            "cargo::rustc-link-arg=-Map={}",
            out_dir.join("bitbox03-firmware.map").display()
        );
        println!("cargo::rustc-link-arg=-Tbitbox03-firmware.ld");
        if cfg!(feature = "board-testboard") {
            let gpu_linker = manifest_dir.join("bitbox03-gpu.ld");
            println!("cargo::rerun-if-changed={}", gpu_linker.display());
            println!("cargo::rustc-link-arg=-T{}", gpu_linker.display());
        }
        if std::env::var("PROFILE").expect("PROFILE not set") == "release" {
            println!("cargo::rustc-link-arg=--defsym=__bitbox03_production=1");
        }

        #[cfg(feature = "board-stm32u5a9j-dk")]
        build_hal_overrides_object(&repo_root, &out_dir);
    }
}
