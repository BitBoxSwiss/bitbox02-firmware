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
        external.join("optiga-trust-m/config"),
        external.join("optiga-trust-m/include"),
        external.join("optiga-trust-m/include/cmd"),
        external.join("optiga-trust-m/include/common"),
        external.join("optiga-trust-m/include/ifx_i2c"),
        external.join("optiga-trust-m/include/pal"),
        external.join("optiga-trust-m/include/comms"),
        external.join("optiga-trust-m/external/mbedtls/include"),
    ];
    println!("cargo::rerun-if-changed=sdk");
    for path in [
        "cryptoauthlib/lib",
        "atca_config.h",
        "mbedtls_config.h",
        "mbedtls_default_config.h",
    ] {
        println!("cargo::rerun-if-changed={}", external.join(path).display());
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let mut bindgen = Command::new("bindgen");
    bindgen.args(["--use-core", "--with-derive-default", "--no-layout-tests"])
        .args(["--allowlist-function", "at.*|isATCAError|bb_async_.*|pal_i2c_.*"])
        .args(["--allowlist-type", "ATCA.*|atca_.*|bb_async_.*|pal_i2c_t"])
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
    let mut optiga = cc::Build::new();
    optiga
        .includes(&includes)
        .warnings(false)
        .define("OPTIGA_LIB_EXTERNAL", "\"optiga_config.h\"")
        .define("MBEDTLS_USER_CONFIG_FILE", "\"mbedtls_config.h\"");
    for directory in [
        "src/cmd",
        "src/common",
        "src/comms/ifx_i2c",
        "src/crypt",
        "src/util",
        "external/mbedtls/library",
    ] {
        let path = external.join("optiga-trust-m").join(directory);
        println!("cargo::rerun-if-changed={}", path.display());
        let mut files: Vec<_> = std::fs::read_dir(path)
            .map_err(|err| err.to_string())?
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "c"))
            .collect();
        files.sort();
        optiga.files(files);
    }
    optiga
        .file(external.join("optiga-trust-m/src/comms/optiga_comms_ifx_i2c.c"))
        .file(external.join("optiga-trust-m/extras/pal/pal_crypt_mbedtls.c"))
        .file(manifest.join("sdk/optiga.c"));
    optiga.compile("bitbox_optiga");
    Ok(())
}
