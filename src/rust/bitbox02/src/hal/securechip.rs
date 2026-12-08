// SPDX-License-Identifier: Apache-2.0

use alloc::boxed::Box;

use bitbox_hal::SecureChip;
use bitbox_hal::memory::PasswordStretchAlgo;
#[cfg(test)]
use bitbox_hal::securechip::SecureChipError;
use bitbox_hal::securechip::{Error, Model};

pub struct BitBox02SecureChip;

impl SecureChip for BitBox02SecureChip {
    async fn random(&mut self) -> Result<Box<zeroize::Zeroizing<[u8; 32]>>, Error> {
        crate::securechip::random().await
    }

    async fn init_new_password(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        password_stretch_algo: PasswordStretchAlgo,
    ) -> Result<Box<zeroize::Zeroizing<[u8; 32]>>, Error> {
        crate::securechip::init_new_password(random, memory, password, password_stretch_algo).await
    }

    async fn stretch_password(
        &mut self,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        password_stretch_algo: PasswordStretchAlgo,
    ) -> Result<Box<zeroize::Zeroizing<[u8; 32]>>, Error> {
        crate::securechip::stretch_password(memory, password, password_stretch_algo).await
    }

    async fn kdf(&mut self, msg: &[u8; 32]) -> Result<Box<zeroize::Zeroizing<[u8; 32]>>, Error> {
        crate::securechip::kdf(msg).await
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
        crate::securechip::model()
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

    #[async_test::test]
    async fn test_kdf() {
        let mut securechip = BitBox02SecureChip;
        let msg = [0u8; 32];
        let result = securechip.kdf(&msg).await.unwrap();
        let expected = hex!("1c723ccd9597e76deb55f9fd6808014007bcb3d67fc060f1149aefb9be88f423");
        assert_eq!(result.as_slice(), expected.as_slice());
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
