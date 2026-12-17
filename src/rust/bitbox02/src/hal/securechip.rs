// SPDX-License-Identifier: Apache-2.0

use alloc::boxed::Box;

use bitbox_hal::SecureChip;
use bitbox_hal::memory::PasswordStretchAlgo;
use bitbox_hal::securechip::{Error, Model, SecureChipError};

pub struct BitBox02SecureChip;

fn to_hal_model(model: bitbox_securechip::Model) -> Model {
    match model {
        bitbox_securechip::Model::ATECC_ATECC608A => Model::Atecc608A,
        bitbox_securechip::Model::ATECC_ATECC608B => Model::Atecc608B,
        bitbox_securechip::Model::OPTIGA_TRUST_M_V3 => Model::OptigaTrustM3,
    }
}

fn to_hal_error(error: bitbox_securechip::Error) -> Error {
    match error {
        bitbox_securechip::Error::SecureChip(sc_err) => Error::SecureChip(match sc_err {
            bitbox_securechip::SecureChipError::SC_ERR_IFS => SecureChipError::Ifs,
            bitbox_securechip::SecureChipError::SC_ERR_INVALID_ARGS => SecureChipError::InvalidArgs,
            bitbox_securechip::SecureChipError::SC_ERR_CONFIG_MISMATCH => {
                SecureChipError::ConfigMismatch
            }
            bitbox_securechip::SecureChipError::SC_ERR_SALT => SecureChipError::Salt,
            bitbox_securechip::SecureChipError::SC_ERR_INCORRECT_PASSWORD => {
                SecureChipError::IncorrectPassword
            }
            bitbox_securechip::SecureChipError::SC_ERR_INVALID_PASSWORD_STRETCH_ALGO => {
                SecureChipError::InvalidPasswordStretchAlgo
            }
            bitbox_securechip::SecureChipError::SC_ERR_MEMORY => SecureChipError::Memory,
            bitbox_securechip::SecureChipError::SC_ATECC_ERR_ZONE_UNLOCKED_CONFIG => {
                SecureChipError::AteccZoneUnlockedConfig
            }
            bitbox_securechip::SecureChipError::SC_ATECC_ERR_ZONE_UNLOCKED_DATA => {
                SecureChipError::AteccZoneUnlockedData
            }
            bitbox_securechip::SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_IO => {
                SecureChipError::AteccSlotUnlockedIo
            }
            bitbox_securechip::SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_AUTH => {
                SecureChipError::AteccSlotUnlockedAuth
            }
            bitbox_securechip::SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_ENC => {
                SecureChipError::AteccSlotUnlockedEnc
            }
            bitbox_securechip::SecureChipError::SC_ATECC_ERR_RESET_KEYS => {
                SecureChipError::AteccResetKeys
            }
            bitbox_securechip::SecureChipError::SC_OPTIGA_ERR_CREATE => {
                SecureChipError::OptigaCreate
            }
            bitbox_securechip::SecureChipError::SC_OPTIGA_ERR_UNEXPECTED_METADATA => {
                SecureChipError::OptigaUnexpectedMetadata
            }
            bitbox_securechip::SecureChipError::SC_OPTIGA_ERR_PAL => SecureChipError::OptigaPal,
            bitbox_securechip::SecureChipError::SC_OPTIGA_ERR_UNEXPECTED_LEN => {
                SecureChipError::OptigaUnexpectedLen
            }
        }),
        bitbox_securechip::Error::Status(status) => Error::Status(status),
    }
}

fn to_c_password_stretch_algo(algo: PasswordStretchAlgo) -> bitbox_securechip::PasswordStretchAlgo {
    match algo {
        PasswordStretchAlgo::V0 => {
            bitbox_securechip::PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V0
        }
        PasswordStretchAlgo::V1 => {
            bitbox_securechip::PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V1
        }
    }
}

impl SecureChip for BitBox02SecureChip {
    async fn random(&mut self) -> Result<Box<zeroize::Zeroizing<[u8; 32]>>, Error> {
        crate::securechip::random().await.map_err(to_hal_error)
    }

    async fn init_new_password(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        password_stretch_algo: PasswordStretchAlgo,
    ) -> Result<Box<zeroize::Zeroizing<[u8; 32]>>, Error> {
        crate::securechip::init_new_password(
            random,
            memory,
            password,
            to_c_password_stretch_algo(password_stretch_algo),
        )
        .await
        .map_err(to_hal_error)
    }

    async fn stretch_password(
        &mut self,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        password_stretch_algo: PasswordStretchAlgo,
    ) -> Result<Box<zeroize::Zeroizing<[u8; 32]>>, Error> {
        crate::securechip::stretch_password(
            memory,
            password,
            to_c_password_stretch_algo(password_stretch_algo),
        )
        .await
        .map_err(to_hal_error)
    }

    async fn kdf(&mut self, msg: &[u8; 32]) -> Result<Box<zeroize::Zeroizing<[u8; 32]>>, Error> {
        crate::securechip::kdf(msg).await.map_err(to_hal_error)
    }

    async fn attestation_sign(
        &mut self,
        challenge: &[u8; 32],
        signature: &mut [u8; 64],
    ) -> Result<(), ()> {
        crate::securechip::attestation_sign(challenge, signature).await
    }

    async fn monotonic_increments_remaining(&mut self) -> Result<u32, ()> {
        crate::securechip::monotonic_increments_remaining().await
    }

    fn model(&mut self) -> Result<Model, ()> {
        crate::securechip::model().map(to_hal_model)
    }

    async fn reset_keys(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
    ) -> Result<(), ()> {
        crate::securechip::reset_keys(random, memory).await
    }

    #[cfg(feature = "app-u2f")]
    async fn u2f_counter_set(&mut self, counter: u32) -> Result<(), ()> {
        crate::securechip::u2f_counter_set(counter).await
    }

    #[cfg(feature = "app-u2f")]
    async fn u2f_counter_inc(&mut self) -> Result<u32, ()> {
        crate::securechip::u2f_counter_inc().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitbox_hal::Random;
    #[cfg(feature = "testing")]
    use hex_lit::hex;

    struct TestRandom;

    impl Random for TestRandom {
        fn factory_randomness(&mut self) -> &'static [u8; 32] {
            &[0; 32]
        }

        fn mcu_32_bytes(&mut self, out: &mut [u8; 32]) {
            *out = [0; 32];
        }
    }

    #[test]
    fn test_to_hal_model() {
        assert_eq!(
            to_hal_model(bitbox_securechip::Model::ATECC_ATECC608A),
            Model::Atecc608A,
        );
        assert_eq!(
            to_hal_model(bitbox_securechip::Model::ATECC_ATECC608B),
            Model::Atecc608B,
        );
        assert_eq!(
            to_hal_model(bitbox_securechip::Model::OPTIGA_TRUST_M_V3),
            Model::OptigaTrustM3,
        );
    }

    #[test]
    fn test_to_hal_error_securechip() {
        let cases = [
            (
                bitbox_securechip::SecureChipError::SC_ERR_IFS,
                SecureChipError::Ifs,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ERR_INVALID_ARGS,
                SecureChipError::InvalidArgs,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ERR_CONFIG_MISMATCH,
                SecureChipError::ConfigMismatch,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ERR_SALT,
                SecureChipError::Salt,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ERR_INCORRECT_PASSWORD,
                SecureChipError::IncorrectPassword,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ERR_INVALID_PASSWORD_STRETCH_ALGO,
                SecureChipError::InvalidPasswordStretchAlgo,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ERR_MEMORY,
                SecureChipError::Memory,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ATECC_ERR_ZONE_UNLOCKED_CONFIG,
                SecureChipError::AteccZoneUnlockedConfig,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ATECC_ERR_ZONE_UNLOCKED_DATA,
                SecureChipError::AteccZoneUnlockedData,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_IO,
                SecureChipError::AteccSlotUnlockedIo,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_AUTH,
                SecureChipError::AteccSlotUnlockedAuth,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_ENC,
                SecureChipError::AteccSlotUnlockedEnc,
            ),
            (
                bitbox_securechip::SecureChipError::SC_ATECC_ERR_RESET_KEYS,
                SecureChipError::AteccResetKeys,
            ),
            (
                bitbox_securechip::SecureChipError::SC_OPTIGA_ERR_CREATE,
                SecureChipError::OptigaCreate,
            ),
            (
                bitbox_securechip::SecureChipError::SC_OPTIGA_ERR_UNEXPECTED_METADATA,
                SecureChipError::OptigaUnexpectedMetadata,
            ),
            (
                bitbox_securechip::SecureChipError::SC_OPTIGA_ERR_PAL,
                SecureChipError::OptigaPal,
            ),
            (
                bitbox_securechip::SecureChipError::SC_OPTIGA_ERR_UNEXPECTED_LEN,
                SecureChipError::OptigaUnexpectedLen,
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                to_hal_error(bitbox_securechip::Error::SecureChip(input)),
                Error::SecureChip(expected),
            );
        }
    }

    #[test]
    fn test_to_hal_error_status() {
        assert_eq!(
            to_hal_error(bitbox_securechip::Error::Status(7)),
            Error::Status(7)
        );
    }

    #[test]
    fn test_to_c_password_stretch_algo() {
        assert_eq!(
            to_c_password_stretch_algo(PasswordStretchAlgo::V0),
            bitbox_securechip::PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V0,
        );
        assert_eq!(
            to_c_password_stretch_algo(PasswordStretchAlgo::V1),
            bitbox_securechip::PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V1,
        );
    }

    #[cfg(feature = "testing")]
    #[async_test::test]
    async fn test_kdf() {
        crate::testing::mock_memory();
        let mut securechip = BitBox02SecureChip;
        let msg = [0u8; 32];
        let result = securechip.kdf(&msg).await.unwrap();
        let expected = hex!("566b6a7b3e7f8350e8ffee37974438c125b714299f8bcc467cea842e0bac48ad");
        assert_eq!(result.as_slice(), expected.as_slice());
    }

    #[cfg(feature = "testing")]
    #[async_test::test]
    async fn test_stretch_password_uses_memory_keys_and_salt() {
        let mut securechip = BitBox02SecureChip;
        let mut random = TestRandom;
        let mut memory = crate::hal::memory::BitBox02Memory;
        let algo = PasswordStretchAlgo::V1;
        let expected = hex!("d4d200f8250363ea9385e07b2316e28537e9afb2399878479d9fd4a2d90d783d");

        crate::testing::mock_memory();
        let initial = securechip
            .init_new_password(&mut random, &mut memory, "password", algo)
            .await
            .unwrap();
        assert_eq!(initial.as_slice(), expected);
        assert_eq!(
            securechip
                .stretch_password(&mut memory, "password", algo)
                .await
                .unwrap(),
            initial
        );

        let salt_root = crate::memory::get_salt_root().unwrap();
        crate::memory::set_salt_root(&[0x42; 32]).unwrap();
        assert_ne!(
            securechip
                .stretch_password(&mut memory, "password", algo)
                .await
                .unwrap(),
            initial
        );
        crate::memory::set_salt_root(&[0xff; 32]).unwrap();
        assert_eq!(
            securechip
                .stretch_password(&mut memory, "password", algo)
                .await,
            Err(Error::SecureChip(SecureChipError::Salt)),
        );

        unsafe { bitbox02_sys::fake_memory_factoryreset() };
        assert!(crate::memory::memory_setup(
            bitbox02_sys::random_32_bytes_mcu
        ));
        crate::memory::set_salt_root(salt_root.as_slice().try_into().unwrap()).unwrap();
        assert_ne!(
            securechip
                .stretch_password(&mut memory, "password", algo)
                .await
                .unwrap(),
            initial
        );
    }

    #[async_test::test]
    async fn test_init_new_password_invalid_password_stretch_algo() {
        let mut securechip = BitBox02SecureChip;
        let mut random = TestRandom;
        let mut memory = crate::hal::memory::BitBox02Memory;
        assert_eq!(
            securechip
                .init_new_password(
                    &mut random,
                    &mut memory,
                    "password",
                    PasswordStretchAlgo::V0
                )
                .await,
            Err(Error::SecureChip(
                SecureChipError::InvalidPasswordStretchAlgo,
            )),
        );
    }
}
