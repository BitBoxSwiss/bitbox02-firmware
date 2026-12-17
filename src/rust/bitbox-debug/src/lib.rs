// SPDX-License-Identifier: Apache-2.0

#![no_std]

#[doc(hidden)]
#[cfg(all(feature = "rtt", target_os = "none"))]
pub use log;
#[doc(hidden)]
#[cfg(all(feature = "rtt", target_os = "none"))]
pub use rtt_target;

#[cfg(any(test, all(feature = "rtt", target_os = "none")))]
fn short_target(target: &str) -> impl core::fmt::Display {
    use core::fmt::Write;

    core::fmt::from_fn(move |f| {
        let mut path = target;
        while let Some((parent, rest)) = path.split_once("::") {
            if let Some(initial) = parent.chars().next() {
                f.write_char(initial)?;
            }
            f.write_str("::")?;
            path = rest;
        }
        f.write_str(path)
    })
}

#[cfg(all(feature = "rtt", target_os = "none"))]
struct RttLogger;

#[cfg(all(feature = "rtt", target_os = "none"))]
impl log::Log for RttLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            rtt_target::rprintln!(
                "{:<5} [{}] {}",
                record.level(),
                short_target(record.target()),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

#[doc(hidden)]
#[cfg(all(feature = "rtt", target_os = "none"))]
pub fn rtt_logger_init() {
    let channels = rtt_target::rtt_init! {
        up: {
            0: {
                size: 4096,
                mode: rtt_target::ChannelMode::NoBlockSkip,
                name: "Terminal",
                section: ".segger_rtt_buf",
            }
        }
        section_cb: ".segger_rtt"
        reuse_if_initialized: true
    };
    rtt_target::set_print_channel(channels.up.0);
    log::set_logger(&RttLogger).unwrap();
    log::set_max_level(log::LevelFilter::Debug);
}

#[macro_export]
macro_rules! rtt_logger_init {
    () => {{
        #[cfg(all(feature = "rtt", target_os = "none"))]
        {
            $crate::rtt_logger_init();
        }
    }};
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::short_target;
    use std::string::ToString;

    #[test]
    fn test_short_target() {
        assert_eq!(
            short_target("bitbox03_firmware").to_string(),
            "bitbox03_firmware"
        );
        assert_eq!(
            short_target("bitbox_platform_stm32u5::touch").to_string(),
            "b::touch"
        );
        assert_eq!(
            short_target("bitbox_securechip::optiga::i2c").to_string(),
            "b::o::i2c"
        );
        assert_eq!(short_target("écran::d::panel").to_string(), "é::d::panel");
    }
}
