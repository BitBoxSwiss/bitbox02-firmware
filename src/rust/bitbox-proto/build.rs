// SPDX-License-Identifier: Apache-2.0

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../..");

    for path in ["messages", "tools/prost-build-proto/src/main.rs"] {
        println!("cargo:rerun-if-changed={}", root.join(path).display());
    }
    println!("cargo:rerun-if-env-changed=PROTOC");

    let mut generator = Command::new("prost-build-proto");
    let protoc = root.join(".venv/bin/protoc");
    if Command::new("test")
        .arg("-x")
        .arg(&protoc)
        .status()
        .expect("failed to run test -x")
        .success()
    {
        generator.env("PROTOC", protoc);
    }

    // Cargo reuses OUT_DIR, so a renamed package could leave stale bindings behind.
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("protobuf");
    if out_dir.exists() {
        fs::remove_dir_all(&out_dir).unwrap();
    }
    fs::create_dir(&out_dir).unwrap();

    let status = generator
        .arg(root.join("messages"))
        .arg(out_dir)
        .status()
        .expect("failed to invoke prost-build-proto");
    assert!(status.success(), "protobuf generation failed");
}
