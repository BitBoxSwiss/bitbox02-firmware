// SPDX-License-Identifier: Apache-2.0

use crate::asynch::{Bus, Clock, Error, Model, PasswordStretchAlgo, atecc::Atecc, optiga::Optiga};
use alloc::boxed::Box;
use zeroize::Zeroizing;

pub enum Driver<I, D, R> {
    Atecc { chip: Atecc<I, D>, random: R },
    Optiga(Optiga<I, D>),
}

impl<I: Bus, D: Clock, R: bitbox_hal::Random> Driver<I, D, R> {
    pub async fn setup(&mut self, memory: &mut impl bitbox_hal::Memory) -> Result<(), Error> {
        match self {
            Self::Atecc { chip, .. } => chip.setup().await.map_err(Into::into),
            Self::Optiga(chip) => chip.setup(memory).await,
        }
    }

    #[cfg(feature = "factory-setup")]
    pub async fn provision(&mut self, memory: &mut impl bitbox_hal::Memory) -> Result<(), Error> {
        match self {
            Self::Atecc { chip, .. } => chip.provision().await.map_err(Into::into),
            Self::Optiga(chip) => chip.provision(memory).await,
        }
    }

    pub async fn gen_attestation_key(&mut self) -> Result<[u8; 64], Error> {
        match self {
            Self::Atecc { chip, .. } => chip.gen_attestation_key().await.map_err(Into::into),
            Self::Optiga(chip) => chip.gen_attestation_key().await,
        }
    }

    #[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
    pub async fn u2f_counter_set(&mut self, counter: u32) -> Result<(), ()> {
        match self {
            Self::Atecc { chip, random } => {
                chip.u2f_counter_set(random, counter).await.map_err(|_| ())
            }
            Self::Optiga(chip) => chip.u2f_counter_set(counter).await,
        }
    }
}

impl<I: Bus, D: Clock, R: bitbox_hal::Random> bitbox_hal::SecureChip for Driver<I, D, R> {
    async fn random(&mut self) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        match self {
            Self::Atecc { chip, .. } => chip.random().await.map_err(Into::into),
            Self::Optiga(chip) => chip.random().await,
        }
    }
    async fn kdf(&mut self, msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        match self {
            Self::Atecc { chip, .. } => chip.kdf(msg).await.map_err(Into::into),
            Self::Optiga(chip) => chip.kdf(msg).await,
        }
    }
    async fn stretch_password(
        &mut self,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        match self {
            Self::Atecc { chip, .. } => chip
                .stretch_password(memory, password, algo)
                .await
                .map_err(Into::into),
            Self::Optiga(chip) => chip.stretch_password(memory, password, algo).await,
        }
    }
    async fn init_new_password(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        match self {
            Self::Atecc { chip, .. } => chip
                .init_new_password(random, memory, password, algo)
                .await
                .map_err(Into::into),
            Self::Optiga(chip) => chip.init_new_password(random, memory, password, algo).await,
        }
    }
    async fn attestation_sign(
        &mut self,
        challenge: &[u8; 32],
        signature: &mut [u8; 64],
    ) -> Result<(), ()> {
        *signature = match self {
            Self::Atecc { chip, .. } => chip.attestation_sign(challenge).await.map_err(|_| ())?,
            Self::Optiga(chip) => chip.attestation_sign(challenge).await?,
        };
        Ok(())
    }
    async fn monotonic_increments_remaining(&mut self) -> Result<u32, ()> {
        match self {
            Self::Atecc { chip, .. } => chip.monotonic_increments_remaining().await.map_err(|_| ()),
            Self::Optiga(chip) => chip.monotonic_increments_remaining().await,
        }
    }
    fn model(&mut self) -> Result<Model, ()> {
        match self {
            Self::Atecc { chip, .. } => chip.model().map_err(|_| ()),
            Self::Optiga(chip) => chip.model().map_err(|_| ()),
        }
    }
    async fn reset_keys(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
    ) -> Result<(), ()> {
        match self {
            Self::Atecc { chip, .. } => chip.reset_keys(random).await.map_err(|_| ()),
            Self::Optiga(chip) => chip.reset_keys(random, memory).await,
        }
    }
    #[cfg(feature = "app-u2f")]
    async fn u2f_counter_set(&mut self, counter: u32) -> Result<(), ()> {
        Driver::u2f_counter_set(self, counter).await
    }
    #[cfg(feature = "app-u2f")]
    async fn u2f_counter_inc(&mut self) -> Result<u32, ()> {
        match self {
            Self::Atecc { chip, random } => chip.u2f_counter_inc(random).await.map_err(|_| ()),
            Self::Optiga(chip) => chip.u2f_counter_inc().await,
        }
    }
}
