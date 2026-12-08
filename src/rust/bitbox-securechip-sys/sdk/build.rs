// SPDX-License-Identifier: Apache-2.0

use std::path::Path;
use std::process::Command;

pub fn build(manifest: &Path, root: &Path) -> Result<(), String> {
    let external = root.join("external");
    let includes = [
        manifest.join("sdk"),
        external.clone(),
        root.join("src"),
        external.join("cryptoauthlib/lib"),
    ];
    println!("cargo::rerun-if-changed=sdk");
    for path in ["cryptoauthlib/lib", "atca_config.h"] {
        println!("cargo::rerun-if-changed={}", external.join(path).display());
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let mut bindgen = Command::new("bindgen");
    bindgen.args(["--use-core", "--with-derive-default", "--no-layout-tests"])
        .args(["--allowlist-function", "at.*|isATCAError|bb_async_.*"])
        .args(["--allowlist-type", "ATCA.*|atca_.*|bb_async_.*"])
        .args(["--allowlist-var", "BB_.*|ATCA_.*|NONCE_.*|CHECKMAC_.*|KDF_.*|GENDIG_.*|LOCK_.*|COUNTER_.*|SIGN_.*|GENKEY_.*"])
        .arg("--output").arg(out.join("sdk_bindings.rs"))
        .arg(manifest.join("sdk/wrapper.h"))
        .arg("--");
    for path in &includes {
        bindgen.arg(format!("-I{}", path.display()));
    }
    super::run_command(&mut bindgen, "generate async SDK bindings")?;

    let mut build = cc::Build::new();
    build
        .includes(&includes)
        .warnings(false)
        .flag_if_supported("-fno-strict-aliasing");
    for file in [
        "atca_command.c",
        "atca_debug.c",
        "calib/calib_command.c",
        "host/atca_host.c",
        "crypto/hashes/sha2_routines.c",
        "crypto/atca_crypto_sw_sha2.c",
    ] {
        let source = external.join("cryptoauthlib/lib").join(file);
        println!("cargo::rerun-if-changed={}", source.display());
        build.file(source);
    }
    build.file(manifest.join("sdk/atecc.c"));
    build.compile("bitbox_cryptoauthlib");
    Ok(())
}
