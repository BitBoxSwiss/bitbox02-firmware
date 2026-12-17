// SPDX-License-Identifier: Apache-2.0

#[cfg(not(test))]
use crate::{hal::timer::BitBox02Timer, i2c::SamdI2c};
use bitbox_securechip::atecc::Atecc;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};

#[cfg(not(test))]
type Driver = Atecc<SamdI2c, BitBox02Timer>;
#[cfg(test)]
type Driver = Atecc<super::tests::TestBus, super::tests::TestTimer>;

// Keep multi-command sequences (including authorization and TempKey) exclusive.
pub(super) static ATECC: Mutex<CriticalSectionRawMutex, Driver> = Mutex::new(
    #[cfg(not(test))]
    Atecc::new(
        SamdI2c,
        |_| unsafe { bitbox_securechip_sys::atecc_wake_pulse() },
        crate::securechip::KEYS,
    ),
    #[cfg(test)]
    Atecc::new(super::tests::TestBus(0), |_| {}, crate::securechip::KEYS),
);
