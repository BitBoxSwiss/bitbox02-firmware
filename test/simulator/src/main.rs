// SPDX-License-Identifier: Apache-2.0

mod backend;
mod core;
mod graphical;
mod headless;
mod input_socket;
mod signals;
mod tcp;
#[cfg(test)]
mod tests;

use bitbox_hal::ui::log::TARGET as SCREEN_TARGET;
use clap::Parser;
use std::error::Error;
use tracing_subscriber::{
    EnvFilter,
    filter::{LevelFilter, filter_fn},
    fmt,
    prelude::*,
};

const EDITION: &str = if cfg!(feature = "edition-btc-only") {
    "btc-only"
} else {
    "multi"
};
const PROFILE: &str = if cfg!(debug_assertions) {
    "debug"
} else {
    "release"
};

#[derive(Parser)]
#[command(about = "BitBox simulator", disable_version_flag = true)]
pub struct Args {
    /// Run without a window. Requires a separate input connection.
    #[arg(long, requires = "input_port")]
    nogui: bool,

    /// Run headless without the 60 Hz frame limit or UI delays.
    #[arg(long, requires = "nogui")]
    tickless: bool,

    /// Listen for JSON Lines input (slider or touchscreen) on this localhost TCP port.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    input_port: Option<u16>,

    /// Pre seed the simulated bitbox with empty password and the following bip39 seed phrase "boring mistake dish oyster truth pigeon viable emerge sort crash wire portion cannon couple enact box walk height pull today solid off enable tide"
    #[arg(long)]
    preseed: bool,

    /// Enable the BIP39 mnemonic passphrase setting, so the unlock/setup/restore workflows prompt
    /// for an optional passphrase.
    #[arg(long)]
    passphrase: bool,

    /// Start with the keystore unlocked (requires --preseed). By default the simulator starts
    /// locked and the first client connection triggers the on-device unlock workflow.
    #[arg(long, requires = "preseed")]
    unlock: bool,

    /// TCP port to listen on for the host connection.
    #[arg(long, default_value_t = 15423)]
    port: u16,

    /// Only log warnings and errors.
    #[arg(long)]
    quiet: bool,

    /// Print the integration-test simulator version.
    #[arg(long)]
    version: bool,
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    if args.version {
        println!(
            "{}-{EDITION}-{}-simulator{}-linux-amd64",
            backend::PRODUCT,
            bitbox02_rust::version::FIRMWARE_VERSION_SHORT,
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    let filter = if args.quiet {
        EnvFilter::new("warn")
    } else {
        EnvFilter::builder()
            .with_default_directive(LevelFilter::INFO.into())
            .from_env_lossy()
    };
    let screens = fmt::layer()
        .json()
        .flatten_event(true)
        .without_time()
        .with_target(false)
        .with_current_span(false)
        .with_span_list(false)
        .with_filter(filter_fn(move |meta| {
            !args.quiet && meta.target() == SCREEN_TARGET
        }));
    let diagnostics = fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(filter_fn(|meta| meta.target() != SCREEN_TARGET))
        .with_filter(filter);
    tracing_subscriber::registry()
        .with(screens)
        .with(diagnostics)
        .init();
    signals::install()?;
    tracing::info!("{} {EDITION} simulator ({PROFILE})", backend::NAME);
    if args.nogui {
        return headless::run(&args);
    }
    graphical::run(&args)?;
    Ok(())
}
