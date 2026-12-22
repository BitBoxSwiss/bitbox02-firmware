// SPDX-License-Identifier: Apache-2.0

use super::KEYS;
use alloc::boxed::Box;
use bitbox_securechip::atecc::{self, KdfSlot};
use bitbox_securechip::{Error, Model, PasswordStretchAlgo, SecureChipError};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Sha256, digest::FixedOutput};
use zeroize::Zeroizing;

#[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
static U2F_COUNTER: util::cell::SyncCell<u32> = util::cell::SyncCell::new(0);

pub async fn attestation_sign(_challenge: &[u8; 32], _signature: &mut [u8; 64]) -> Result<(), ()> {
    Err(())
}

pub async fn random() -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    Ok(Box::new(Zeroizing::new([0u8; 32])))
}

pub async fn monotonic_increments_remaining() -> Result<u32, ()> {
    Ok(1)
}

pub async fn reset_keys(
    _random: &mut impl bitbox_hal::Random,
    _memory: &mut impl bitbox_hal::Memory,
) -> Result<(), ()> {
    Ok(())
}

pub async fn init_new_password(
    _random: &mut impl bitbox_hal::Random,
    memory: &mut impl bitbox_hal::Memory,
    password: &str,
    password_stretch_algo: PasswordStretchAlgo,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    if password_stretch_algo != PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V1 {
        return Err(Error::SecureChip(
            SecureChipError::SC_ERR_INVALID_PASSWORD_STRETCH_ALGO,
        ));
    }
    stretch_password(memory, password, password_stretch_algo).await
}

pub async fn stretch_password(
    memory: &mut impl bitbox_hal::Memory,
    password: &str,
    _password_stretch_algo: PasswordStretchAlgo,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    atecc::stretch_password(memory, password, kdf_slot).await
}

async fn kdf_slot(slot: KdfSlot, msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    let mut key = Box::new(Zeroizing::new([0; 32]));
    (KEYS.authentication)(&mut key);
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_slice()).unwrap();
    mac.update(&[slot as u8]);
    for read_key in [KEYS.io_protection, KEYS.encryption] {
        read_key(&mut key);
        mac.update(key.as_slice());
    }
    mac.update(msg);
    FixedOutput::finalize_into(mac, (&mut **key).into());
    Ok(key)
}

/// Perform the secure chip KDF with the message in `msg` and return the zeroizing 32-byte
/// result.
pub async fn kdf(msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    kdf_slot(KdfSlot::Kdf, msg).await
}

#[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
pub async fn u2f_counter_set(counter: u32) -> Result<(), ()> {
    U2F_COUNTER.write(counter);
    Ok(())
}

#[cfg(feature = "app-u2f")]
pub async fn u2f_counter_inc() -> Result<u32, ()> {
    let current = U2F_COUNTER.read().wrapping_add(1);
    U2F_COUNTER.write(current);
    Ok(current)
}

pub fn model() -> Result<Model, ()> {
    Ok(Model::ATECC_ATECC608B)
}

#[cfg(feature = "app-u2f")]
/// Increments the fake host-side U2F counter and writes the new value to `counter`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rust_securechip_u2f_counter_inc(counter: *mut u32) -> bool {
    assert!(!counter.is_null());
    match util::bb02_async::block_on(u2f_counter_inc()) {
        Ok(current) => {
            unsafe {
                *counter = current;
            }
            true
        }
        Err(()) => false,
    }
}
