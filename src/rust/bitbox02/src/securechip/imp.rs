// SPDX-License-Identifier: Apache-2.0

mod atecc;

use self::atecc::ATECC;
#[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
use crate::hal::random::BitBox02Random;
use alloc::boxed::Box;
use bitbox_hal::{Memory, Random};
use bitbox_securechip::{Error, Model, PasswordStretchAlgo, optiga};
use util::bb02_async::block_on;
use util::cell::SyncCell;
use zeroize::Zeroizing;

#[derive(Copy, Clone)]
enum Backend {
    Atecc,
    Optiga,
}

static BACKEND: SyncCell<Option<Backend>> = SyncCell::new(None);

fn backend() -> Backend {
    BACKEND.read().unwrap()
}

pub async fn attestation_sign(challenge: &[u8; 32], signature: &mut [u8; 64]) -> Result<(), ()> {
    match backend() {
        Backend::Atecc => {
            *signature = ATECC
                .lock()
                .await
                .attestation_sign(challenge)
                .await
                .map_err(|_| ())?;
            Ok(())
        }
        Backend::Optiga => optiga::attestation_sign(challenge, signature).await,
    }
}

pub async fn random() -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    match backend() {
        Backend::Atecc => ATECC.lock().await.random().await,
        Backend::Optiga => optiga::random().await,
    }
}

pub async fn monotonic_increments_remaining() -> Result<u32, ()> {
    match backend() {
        Backend::Atecc => ATECC
            .lock()
            .await
            .monotonic_increments_remaining()
            .await
            .map_err(|_| ()),
        Backend::Optiga => optiga::monotonic_increments_remaining().await,
    }
}

pub async fn reset_keys(random: &mut impl Random, memory: &mut impl Memory) -> Result<(), ()> {
    match backend() {
        Backend::Atecc => ATECC.lock().await.reset_keys(random).await.map_err(|_| ()),
        Backend::Optiga => optiga::reset_keys(random, memory).await,
    }
}

pub async fn init_new_password(
    random: &mut impl Random,
    memory: &mut impl Memory,
    password: &str,
    password_stretch_algo: PasswordStretchAlgo,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    match backend() {
        Backend::Atecc => {
            ATECC
                .lock()
                .await
                .init_new_password(random, memory, password, password_stretch_algo)
                .await
        }
        Backend::Optiga => {
            optiga::init_new_password(random, memory, password, password_stretch_algo).await
        }
    }
}

pub async fn stretch_password(
    memory: &mut impl Memory,
    password: &str,
    password_stretch_algo: PasswordStretchAlgo,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    match backend() {
        Backend::Atecc => {
            ATECC
                .lock()
                .await
                .stretch_password(memory, password, password_stretch_algo)
                .await
        }
        Backend::Optiga => optiga::stretch_password(memory, password, password_stretch_algo).await,
    }
}

/// Perform the secure chip KDF with the message in `msg` and return the zeroizing 32-byte
/// result.
pub async fn kdf(msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    match backend() {
        Backend::Atecc => ATECC.lock().await.kdf(msg).await,
        Backend::Optiga => optiga::kdf(msg).await,
    }
}

#[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
pub async fn u2f_counter_set(counter: u32) -> Result<(), ()> {
    match backend() {
        Backend::Atecc => ATECC
            .lock()
            .await
            .u2f_counter_set(&mut BitBox02Random, counter)
            .await
            .map_err(|_| ()),
        Backend::Optiga => optiga::u2f_counter_set(counter).await,
    }
}

#[cfg(feature = "app-u2f")]
pub async fn u2f_counter_inc() -> Result<u32, ()> {
    match backend() {
        Backend::Atecc => ATECC
            .lock()
            .await
            .u2f_counter_inc(&mut BitBox02Random)
            .await
            .map_err(|_| ()),
        Backend::Optiga => optiga::u2f_counter_inc().await,
    }
}

pub fn model() -> Result<Model, ()> {
    match backend() {
        Backend::Atecc => ATECC.try_lock().map_err(|_| ())?.model().map_err(|_| ()),
        Backend::Optiga => optiga::model(),
    }
}

/// Discovers which secure chip is present and selects the matching backend for subsequent
/// `rust_securechip_*` calls.
///
/// Returns `true` on success.
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_init() -> bool {
    BACKEND.write(Some(match crate::memory::get_securechip_type() {
        Ok(crate::memory::SecurechipType::Optiga) => Backend::Optiga,
        Ok(crate::memory::SecurechipType::Atecc) | Err(()) => Backend::Atecc,
    }));
    true
}

pub async fn setup() -> i32 {
    match backend() {
        Backend::Atecc => {
            let Ok(mut chip) = ATECC.try_lock() else {
                return -1;
            };
            #[cfg(feature = "factory-setup")]
            let result = chip.provision().await;
            #[cfg(not(feature = "factory-setup"))]
            let result = chip.setup().await;
            match result {
                Ok(()) => 0,
                Err(Error::SecureChip(error)) => error as i32,
                Err(Error::Status(status)) => status,
            }
        }
        Backend::Optiga => unsafe { bitbox_securechip_sys::optiga_setup() },
    }
}

// A synchronous caller cannot wait for an async task on the same executor to release the chip.
pub fn run_sync<T, E>(future: impl core::future::Future<Output = Result<T, E>>) -> Result<T, ()> {
    if matches!(backend(), Backend::Atecc) && ATECC.try_lock().is_err() {
        return Err(());
    }
    block_on(future).map_err(|_| ())
}

#[cfg(feature = "factory-setup")]
pub async fn gen_attestation_key() -> Result<[u8; 64], ()> {
    match backend() {
        Backend::Atecc => ATECC
            .lock()
            .await
            .gen_attestation_key()
            .await
            .map_err(|_| ()),
        Backend::Optiga => {
            let mut pubkey = [0; 64];
            unsafe { bitbox_securechip_sys::optiga_gen_attestation_key(pubkey.as_mut_ptr()) }
                .then_some(pubkey)
                .ok_or(())
        }
    }
}
