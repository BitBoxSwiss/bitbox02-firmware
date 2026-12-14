// SPDX-License-Identifier: Apache-2.0

use crate::hal::timer::BitBox02Timer;
use crate::i2c::SamdI2c;
use bitbox_securechip::atecc::{Atecc, Keys};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};

// Keep multi-command sequences (including authorization and TempKey) exclusive.
pub(super) static ATECC: Mutex<CriticalSectionRawMutex, Atecc<SamdI2c, BitBox02Timer>> =
    Mutex::new(Atecc::new(
        SamdI2c,
        |_| unsafe { bitbox_securechip_sys::atecc_wake_pulse() },
        Keys {
            authentication: crate::memory::get_authorization_key,
            io_protection: crate::memory::get_io_protection_key,
            encryption: crate::memory::get_encryption_key,
        },
    ));
