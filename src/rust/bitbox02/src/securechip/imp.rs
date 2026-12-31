// SPDX-License-Identifier: Apache-2.0

#[cfg_attr(test, path = "imp/atecc.rs")]
mod atecc;

use self::atecc::ATECC;
#[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
use crate::hal::random::BitBox02Random;
#[cfg(test)]
use crate::securechip as optiga;
use alloc::boxed::Box;
use bitbox_hal::{Memory, Random};
#[cfg(not(test))]
use bitbox_securechip::optiga;
use bitbox_securechip::{Error, Model, PasswordStretchAlgo};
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

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_hal_async::i2c::{ErrorType, I2c, Operation};
    use hex_lit::hex;
    use util::bb02_async::{Task, spin};

    pub(super) struct TestTimer;

    impl bitbox_hal::Timer for TestTimer {
        async fn delay_for(_: core::time::Duration) {
            futures_lite::future::yield_now().await;
        }
    }

    pub(super) struct TestBus(pub(super) usize);

    impl ErrorType for TestBus {
        type Error = core::convert::Infallible;
    }

    impl I2c for TestBus {
        async fn transaction(
            &mut self,
            address: u8,
            operations: &mut [Operation<'_>],
        ) -> Result<(), Self::Error> {
            assert_eq!(address, 0x60);
            self.0 += 1;
            match (self.0, operations) {
                (1 | 4, [Operation::Read(data)]) => {
                    data.copy_from_slice(&hex!("04113343"));
                }
                (2 | 5, [Operation::Write(data)]) => assert_eq!(*data, hex!("03071b00000024cd")),
                (3, [Operation::Write([1])]) => (),
                (6, [Operation::Read(data)]) => {
                    data.copy_from_slice(&hex!(
                        "2355555555555555555555555555555555555555555555555555555555555555557553"
                    ));
                }
                (7, [Operation::Write([2])]) => (),
                (step, _) => panic!("unexpected transaction at step {step}"),
            }
            Ok(())
        }
    }

    #[async_test::test]
    async fn test_random_contention_and_cancel() {
        BACKEND.write(Some(Backend::Atecc));
        let mut first: Task<_> = Box::pin(random());
        // Cancel after the command has been sent, before its response is read.
        assert!(spin(&mut first).is_pending());
        assert!(spin(&mut first).is_pending());
        assert!(ATECC.try_lock().is_err());
        assert_eq!(model(), Err(()));
        assert_eq!(run_sync(async { Ok::<_, ()>(()) }), Err(()));

        let mut second: Task<_> = Box::pin(random());
        assert!(spin(&mut second).is_pending());
        drop(first);
        assert!(ATECC.try_lock().is_ok());
        assert!(spin(&mut second).is_pending());
        assert!(ATECC.try_lock().is_err());
        assert_eq!(second.await.unwrap().as_slice(), [0x55; 32]);
        assert!(ATECC.try_lock().is_ok());
        assert_eq!(run_sync(async { Ok::<_, ()>(()) }), Ok(()));
    }
}
