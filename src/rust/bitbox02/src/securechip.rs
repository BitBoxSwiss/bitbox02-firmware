// SPDX-License-Identifier: Apache-2.0

#[cfg_attr(
    any(
        test,
        feature = "testing",
        feature = "c-unit-testing",
        feature = "simulator-graphical"
    ),
    path = "securechip/imp_fake.rs"
)]
mod imp;

pub(crate) use imp::*;

#[cfg(not(any(
    test,
    feature = "testing",
    feature = "c-unit-testing",
    feature = "simulator-graphical"
)))]
pub mod c_api {
    #[cfg(feature = "app-u2f")]
    pub use super::imp::u2f_counter_inc;
    #[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
    pub use super::imp::u2f_counter_set;
    #[cfg(feature = "factory-setup")]
    pub use super::imp::{gen_attestation_key, reset_keys};
    pub use super::imp::{random, run_sync, setup};
}
