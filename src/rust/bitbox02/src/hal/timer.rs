// SPDX-License-Identifier: Apache-2.0

#[cfg(not(feature = "c-unit-testing"))]
pub use bitbox_time::Timer as BitBox02Timer;

#[cfg(feature = "c-unit-testing")]
pub struct BitBox02Timer;

#[cfg(feature = "c-unit-testing")]
impl bitbox_hal::timer::Timer for BitBox02Timer {
    // Do not delay in (non-graphical) simulator and Rust unit tests.
    async fn delay_for(_duration: core::time::Duration) {}
}
