// SPDX-License-Identifier: Apache-2.0

use alloc::{boxed::Box, rc::Rc};
use bitbox_hal::{Memory, Random, SecureChip};
use bitbox_securechip::{Driver, Error, Model, PasswordStretchAlgo, atecc, optiga};
use core::{
    cell::UnsafeCell,
    marker::PhantomData,
    ops::{Deref, DerefMut},
};
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex,
    mutex::{Mutex, MutexGuard},
};
use zeroize::Zeroizing;

type Chip = Driver<crate::i2c::I2c, bitbox_time::Timer, crate::hal::random::BitBox02Random>;

struct Backend(UnsafeCell<Option<Chip>>);
// Only the serialized, non-Send guard accesses the driver on the single-core firmware.
unsafe impl Sync for Backend {}
static BACKEND: Backend = Backend(UnsafeCell::new(None));
static LOCK: Mutex<CriticalSectionRawMutex, ()> = Mutex::new(());

struct Guard {
    _lock: MutexGuard<'static, CriticalSectionRawMutex, ()>,
    _local: PhantomData<Rc<()>>,
}
impl Deref for Guard {
    type Target = Chip;
    fn deref(&self) -> &Chip {
        unsafe { &*BACKEND.0.get() }.as_ref().unwrap()
    }
}
impl DerefMut for Guard {
    fn deref_mut(&mut self) -> &mut Chip {
        unsafe { &mut *BACKEND.0.get() }.as_mut().unwrap()
    }
}
async fn backend() -> Guard {
    Guard {
        _lock: LOCK.lock().await,
        _local: PhantomData,
    }
}
fn try_backend() -> Option<Guard> {
    let lock = LOCK.try_lock().ok()?;
    if unsafe { &*BACKEND.0.get() }.is_none() {
        return None;
    }
    Some(Guard {
        _lock: lock,
        _local: PhantomData,
    })
}

pub async fn attestation_sign(challenge: &[u8; 32], signature: &mut [u8; 64]) -> Result<(), ()> {
    backend().await.attestation_sign(challenge, signature).await
}

pub async fn random() -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    backend().await.random().await
}

pub async fn monotonic_increments_remaining() -> Result<u32, ()> {
    backend().await.monotonic_increments_remaining().await
}

pub async fn reset_keys(random: &mut impl Random, memory: &mut impl Memory) -> Result<(), ()> {
    backend().await.reset_keys(random, memory).await
}

pub async fn init_new_password(
    random: &mut impl Random,
    memory: &mut impl Memory,
    password: &str,
    password_stretch_algo: PasswordStretchAlgo,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    backend()
        .await
        .init_new_password(random, memory, password, password_stretch_algo)
        .await
}

pub async fn stretch_password(
    memory: &mut impl Memory,
    password: &str,
    password_stretch_algo: PasswordStretchAlgo,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    backend()
        .await
        .stretch_password(memory, password, password_stretch_algo)
        .await
}

/// Perform the secure chip KDF with the message in `msg` and return the zeroizing 32-byte
/// result.
pub async fn kdf(msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    backend().await.kdf(msg).await
}

#[cfg(feature = "app-u2f")]
pub async fn u2f_counter_set(counter: u32) -> Result<(), ()> {
    backend().await.u2f_counter_set(counter).await
}

#[cfg(feature = "app-u2f")]
pub async fn u2f_counter_inc() -> Result<u32, ()> {
    backend().await.u2f_counter_inc().await
}

pub fn model() -> Result<Model, ()> {
    try_backend().ok_or(())?.model()
}

/// Discovers which secure chip is present and selects the matching backend for subsequent
/// `rust_securechip_*` calls.
///
/// Returns `true` on success.
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_init() -> bool {
    let Ok(_lock) = LOCK.try_lock() else {
        return false;
    };
    let backend = unsafe { &mut *BACKEND.0.get() };
    if backend.is_some() {
        return true;
    }
    let i2c = crate::i2c::I2c::new();
    let mut io_protection = Box::new(Zeroizing::new([0; 32]));
    crate::memory::get_io_protection_key(&mut io_protection);
    *backend = Some(match crate::memory::get_securechip_type() {
        Ok(crate::memory::SecurechipType::Optiga) => {
            match optiga::Optiga::new(i2c, bitbox_time::Timer, io_protection) {
                Ok(chip) => Driver::Optiga(chip),
                Err(_) => return false,
            }
        }
        Ok(crate::memory::SecurechipType::Atecc) | Err(()) => {
            let mut keys = atecc::Keys {
                authentication: Box::new(Zeroizing::new([0; 32])),
                encryption: Box::new(Zeroizing::new([0; 32])),
                io_protection,
            };
            crate::memory::get_authorization_key(&mut keys.authentication);
            crate::memory::get_encryption_key(&mut keys.encryption);
            Driver::Atecc {
                chip: atecc::Atecc::new(i2c, bitbox_time::Timer, keys),
                random: crate::hal::random::BitBox02Random,
            }
        }
    });
    true
}

/// Initializes the backend-specific secure chip communication.
///
/// Factory setup also configures and locks the secure chip as needed.
///
/// Returns `0` on success. Negative values are securechip error codes. Positive values are
/// backend-specific status codes from CryptoAuthLib or the Optiga library.
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_setup() -> i32 {
    let Some(mut chip) = try_backend() else {
        return -1;
    };
    let mut memory = crate::hal::memory::BitBox02Memory;
    #[cfg(feature = "factory-setup")]
    let result = util::bb02_async::block_on(chip.provision(&mut memory));
    #[cfg(not(feature = "factory-setup"))]
    let result = util::bb02_async::block_on(chip.setup(&mut memory));
    match result {
        Ok(()) => 0,
        Err(Error::SecureChip(error)) => error as i32,
        Err(Error::Status(status)) => status,
    }
}

/// Resets the secure-chip objects involved in password stretching.
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_reset_keys() -> bool {
    let Some(mut chip) = try_backend() else {
        return false;
    };
    let mut random = crate::hal::random::BitBox02Random;
    let mut memory = crate::hal::memory::BitBox02Memory;
    util::bb02_async::block_on(chip.reset_keys(&mut random, &mut memory)).is_ok()
}

/// Generates a new device attestation key and writes the public key to `pubkey_out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rust_securechip_gen_attestation_key(
    mut pubkey_out: util::bytes::BytesMut,
) -> bool {
    let pubkey_out = pubkey_out.as_mut();
    assert_eq!(pubkey_out.len(), 64);
    let Some(mut chip) = try_backend() else {
        return false;
    };
    match util::bb02_async::block_on(chip.gen_attestation_key()) {
        Ok(key) => {
            pubkey_out.copy_from_slice(&key);
            true
        }
        Err(_) => false,
    }
}

/// Fills `rand_out` with 32 bytes of randomness from the secure chip.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rust_securechip_random(mut rand_out: util::bytes::BytesMut) -> bool {
    let rand_out = rand_out.as_mut();
    assert_eq!(rand_out.len(), 32);
    let Some(mut chip) = try_backend() else {
        return false;
    };
    match util::bb02_async::block_on(chip.random()) {
        Ok(random) => {
            rand_out.copy_from_slice(random.as_slice());
            true
        }
        Err(_) => false,
    }
}

/// Sets the U2F counter to `counter`.
///
/// This is intended for initialization only.
#[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_u2f_counter_set(counter: u32) -> bool {
    let Some(mut chip) = try_backend() else {
        return false;
    };
    util::bb02_async::block_on(chip.u2f_counter_set(counter)).is_ok()
}

#[cfg(feature = "app-u2f")]
/// Increments the U2F counter and writes the new value to `counter`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rust_securechip_u2f_counter_inc(counter: *mut u32) -> bool {
    assert!(!counter.is_null());
    let Some(mut chip) = try_backend() else {
        return false;
    };
    match util::bb02_async::block_on(chip.u2f_counter_inc()) {
        Ok(current) => {
            unsafe {
                *counter = current;
            }
            true
        }
        Err(()) => false,
    }
}
