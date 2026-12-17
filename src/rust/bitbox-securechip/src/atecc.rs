// SPDX-License-Identifier: Apache-2.0

use crate::{Error, Model, PasswordStretchAlgo, SecureChipError};
use alloc::boxed::Box;
use bitbox_hal::Timer;
use core::{marker::PhantomData, time::Duration};
use embassy_futures::select::{Either, select};
use embedded_hal_async::i2c::{Error as _, ErrorKind, I2c, Operation};
use packet::{Opcode, Packet};
use zeroize::{Zeroize, Zeroizing};

mod host;
mod packet;

#[derive(Debug, PartialEq, Eq)]
enum BusError {
    Nack,
    Bus,
    Timeout,
}

impl From<BusError> for Error {
    fn from(error: BusError) -> Self {
        match error {
            BusError::Timeout => TIMEOUT,
            BusError::Nack | BusError::Bus => COMMUNICATION_ERROR,
        }
    }
}

const ADDRESS: u8 = 0x60;
const POLL_DELAY_MS: u32 = 2;
const POLL_RETRIES: u32 = 2500 / POLL_DELAY_MS;
const IDLE_RETRIES: u32 = 25;
const COMMUNICATION_ERROR: Error = Error::Status(0xf0);
const TIMEOUT: Error = Error::Status(0xeb);
const INVALID_RESPONSE: Error = Error::Status(0xe6);
const NOT_INITIALIZED: Error = Error::Status(0xfd);
const COUNTER_MAX: u32 = 2_097_151;
#[cfg(feature = "factory-setup")]
const COUNTER_USES: u32 = 730_500;

const SLOT_IO_PROTECTION: u16 = 0;
const SLOT_AUTH: u16 = 1;
const SLOT_ENCRYPTION: u16 = 2;
const SLOT_ATTESTATION: u16 = 5;
const SLOT_U2F: u16 = 9;
const WRITE_ENCRYPTED: u8 = 0xc2;

pub enum KdfSlot {
    RollKey = 3,
    Kdf = 4,
}

// Chip configuration, generated with "make generate-atecc608-config".
// The first 16 bytes, as well as LockValue/LockConfig, are ignored when writing
// the configuration. Locking is performed via the Lock command during setup.
// UserExtra and UserExtraAdd are set via UpdateExtra based on this configuration.
// The Counter0/Counter1 values are overwritten at setup.
// Individual slot locking is performed at setup.
#[rustfmt::skip]
const CONFIGURATION: [u8; 128] = [
    0x01, 0x23, 0x68, 0xee, 0x00, 0x00, 0x60, 0x02,
    0x8a, 0x1d, 0xde, 0x66, 0xee, 0x01, 0x01, 0x00,
    0xc0, 0x00, 0x00, 0x00, 0x80, 0x80, 0x80, 0x80,
    0x80, 0x80, 0xa0, 0x20, 0x80, 0x42, 0x83, 0x20,
    0x83, 0x62, 0x83, 0x20, 0xc2, 0x42, 0xc2, 0x42,
    0xc2, 0x42, 0xc2, 0x42, 0xc2, 0x42, 0xc2, 0x42,
    0xc2, 0x42, 0xc2, 0x42, 0x01, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xff, 0xff, 0x02, 0x04, 0x00, 0x00, 0x00, 0x00,
    0x7c, 0x00, 0x7c, 0x00, 0xfc, 0x01, 0xdc, 0x01,
    0xdc, 0x01, 0xf3, 0x01, 0xd3, 0x01, 0xd3, 0x01,
    0xdc, 0x01, 0xdc, 0x01, 0xdc, 0x01, 0xdc, 0x01,
    0xdc, 0x01, 0xdc, 0x01, 0xdc, 0x01, 0xdc, 0x01,
];

fn load_key(get: fn(&mut [u8; 32])) -> Box<Zeroizing<[u8; 32]>> {
    let mut key = Box::new(Zeroizing::new([0; 32]));
    get(&mut key);
    key
}

pub struct Keys {
    pub authentication: fn(&mut [u8; 32]),
    pub io_protection: fn(&mut [u8; 32]),
    pub encryption: fn(&mut [u8; 32]),
}

pub struct Atecc<I, T> {
    i2c: I,
    wake_pulse: fn(&mut I),
    timer: PhantomData<T>,
    keys: Keys,
    serial: Option<[u8; 9]>,
    model: Option<Model>,
    interrupted: bool,
}

impl<I: I2c, T: Timer> Atecc<I, T> {
    pub const fn new(i2c: I, wake_pulse: fn(&mut I), keys: Keys) -> Self {
        Self {
            i2c,
            wake_pulse,
            timer: PhantomData,
            keys,
            serial: None,
            model: None,
            interrupted: false,
        }
    }

    async fn transfer(&mut self, operation: Operation<'_>) -> Result<(), BusError> {
        let mut operations = [operation];
        let transfer = self.i2c.transaction(ADDRESS, &mut operations);
        let timeout = T::delay_for(Duration::from_millis(100));
        match select(transfer, timeout).await {
            Either::First(Ok(())) => Ok(()),
            Either::First(Err(err)) => match err.kind() {
                ErrorKind::NoAcknowledge(_) => Err(BusError::Nack),
                _ => Err(BusError::Bus),
            },
            Either::Second(()) => Err(BusError::Timeout),
        }
    }

    async fn delay_ms(ms: u32) {
        T::delay_for(Duration::from_millis(ms.into())).await;
    }

    async fn wake_and_read(&mut self, response: &mut [u8]) -> Result<(), Error> {
        (self.wake_pulse)(&mut self.i2c);
        // tWHI is at least 1500 us. Allow for a partial first millisecond tick.
        Self::delay_ms(3).await;
        match self.transfer(Operation::Read(response)).await {
            Ok(()) => (),
            Err(BusError::Nack) => {
                Self::delay_ms(25).await;
                self.transfer(Operation::Read(response)).await?;
            }
            Err(err) => return Err(err.into()),
        }
        Ok(())
    }

    async fn execute(&mut self, packet: &mut Packet, response_len: usize) -> Result<usize, Error> {
        assert!(response_len <= packet.len() - 3);
        if self.interrupted {
            // A cancelled command may have consumed a counter. Never replay it; discard TempKey.
            match self.transfer(Operation::Write(&[1])).await {
                Ok(()) => (),
                Err(BusError::Nack) => {
                    // Sleep can NACK while busy or asleep. Allow the longest 608-M0
                    // execution time (250 ms) plus margin, then wake either way.
                    Self::delay_ms(260).await;
                    // Probe only the count byte: it may belong to the interrupted command.
                    self.wake_and_read(&mut [0]).await?;
                    self.transfer(Operation::Write(&[1])).await?;
                }
                Err(err) => return Err(err.into()),
            }
            Self::delay_ms(3).await;
        }
        self.interrupted = true;
        let mut response = [0; 4];
        self.wake_and_read(&mut response).await?;
        if response != [4, 0x11, 0x33, 0x43] {
            return Err(INVALID_RESPONSE);
        }
        let request = &packet[..usize::from(packet[1]) + 1];
        // A failed write is ambiguous: retrying could repeat a counter-consuming operation.
        self.transfer(Operation::Write(request)).await?;
        let len = (response_len + 3).max(4);
        Self::delay_ms(1).await;
        let mut retries = POLL_RETRIES;
        loop {
            packet.zeroize();
            match self.transfer(Operation::Read(&mut packet[..len])).await {
                Ok(()) => return Ok(len),
                Err(BusError::Nack) if retries > 0 => {
                    retries -= 1;
                    Self::delay_ms(POLL_DELAY_MS).await;
                }
                Err(BusError::Nack) => return Err(TIMEOUT),
                Err(err) => return Err(err.into()),
            }
        }
    }

    async fn idle(&mut self) -> Result<(), BusError> {
        let mut retries = IDLE_RETRIES;
        loop {
            match self.transfer(Operation::Write(&[2])).await {
                Err(BusError::Nack) if retries > 0 => {
                    retries -= 1;
                    Self::delay_ms(POLL_DELAY_MS).await;
                }
                result => return result,
            }
        }
    }

    async fn command(
        &mut self,
        opcode: Opcode,
        mode: u8,
        param: u16,
        data: &[u8],
        len: usize,
    ) -> Result<Packet, Error> {
        let mut packet = packet::encode(opcode, mode, param, data);
        let len = self.execute(&mut packet, len).await?;
        let result = packet::validate(&packet[..len]);
        let idle = self.idle().await;
        self.interrupted = idle.is_err();
        result?;
        // Idle cannot undo a committed write. Only fail a successful command if the next
        // step relies on volatile state that recovery would discard.
        if matches!(
            opcode,
            Opcode::Nonce | Opcode::CheckMac | Opcode::GenDig | Opcode::Random
        ) {
            idle?;
        }
        Ok(packet)
    }

    async fn read_config(&mut self) -> Result<[u8; 128], Error> {
        let mut config = [0; 128];
        for block in 0..4 {
            let packet = self
                .command(Opcode::Read, 0x80, (block * 8) as u16, &[], 32)
                .await?;
            config[block * 32..(block + 1) * 32].copy_from_slice(&packet[1..33]);
        }
        Ok(config)
    }

    pub async fn setup(&mut self) -> Result<(), Error> {
        self.serial = None;
        self.model = None;
        let config = self.read_config().await?;
        for (unlocked, error) in [
            (
                config[87] != 0,
                SecureChipError::SC_ATECC_ERR_ZONE_UNLOCKED_CONFIG,
            ),
            (
                config[86] != 0,
                SecureChipError::SC_ATECC_ERR_ZONE_UNLOCKED_DATA,
            ),
            (
                config[88] & (1 << SLOT_IO_PROTECTION) != 0,
                SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_IO,
            ),
            (
                config[88] & (1 << SLOT_AUTH) != 0,
                SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_AUTH,
            ),
            (
                config[88] & (1 << SLOT_ENCRYPTION) != 0,
                SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_ENC,
            ),
        ] {
            if unlocked {
                return Err(Error::SecureChip(error));
            }
        }
        if !config_matches(&config) {
            return Err(Error::SecureChip(SecureChipError::SC_ERR_CONFIG_MISMATCH));
        }
        let mut serial = [0; 9];
        serial[..4].copy_from_slice(&config[..4]);
        serial[4..].copy_from_slice(&config[8..13]);
        let info = self.command(Opcode::Info, 0, 0, &[], 4).await?;
        self.model = Some(if info[4] >= 3 {
            Model::ATECC_ATECC608B
        } else {
            Model::ATECC_ATECC608A
        });
        self.serial = Some(serial);
        Ok(())
    }

    pub fn model(&self) -> Result<Model, Error> {
        self.model.ok_or(NOT_INITIALIZED)
    }

    pub async fn random(&mut self) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        // Only a standalone Random is safe to retry after losing the chip's volatile state.
        for _ in 0..4 {
            if let Ok(bytes) = self.random_once().await {
                return Ok(bytes);
            }
        }
        self.random_once().await
    }

    async fn random_once(&mut self) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        let packet = self.command(Opcode::Random, 0, 0, &[], 32).await?;
        let mut result = Box::new(Zeroizing::new([0; 32]));
        result.copy_from_slice(&packet[1..33]);
        Ok(result)
    }

    async fn nonce(&mut self, input: &[u8; 20]) -> Result<host::Secret, Error> {
        let packet = self.command(Opcode::Nonce, 0, 0, input, 32).await?;
        Ok(host::nonce(packet[1..33].try_into().unwrap(), input))
    }

    // CheckMac authorizes slots whose KeyConfig.AuthKey is the authentication slot.
    async fn authorize(&mut self) -> Result<(), Error> {
        let serial = self.serial.ok_or(NOT_INITIALIZED)?;
        let temp = self.nonce(&[0; 20]).await?;
        let input = host::check_mac(&load_key(self.keys.authentication), &temp, &serial);
        self.command(Opcode::CheckMac, 1, SLOT_AUTH, input.as_slice(), 1)
            .await?;
        Ok(())
    }

    // Recovery sleeps the chip, so rebuild authorization and TempKey together.
    // Keep writes and counter-consuming commands outside the retry.
    async fn retry_volatile<R>(
        &mut self,
        mut prepare: impl AsyncFnMut(&mut Self) -> Result<R, Error>,
    ) -> Result<R, Error> {
        match prepare(self).await {
            Err(COMMUNICATION_ERROR | TIMEOUT) => prepare(self).await,
            result => result,
        }
    }

    async fn kdf_slot(
        &mut self,
        slot: KdfSlot,
        msg: &[u8; 32],
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        self.retry_volatile(Self::authorize).await?;
        let mut input = Box::new(Zeroizing::new([0; 36]));
        // HKDF extract is HMAC with the slot key as salt and msg as input key material.
        // The input length is shifted by 24, not 25 as described in the data sheet.
        input[..4].copy_from_slice(&[2, 0, 0, 32]);
        input[4..].copy_from_slice(msg);
        const HKDF_SLOT_TO_ENCRYPTED_OUTPUT: u8 = 0x56;
        let packet = self
            .command(
                Opcode::Kdf,
                HKDF_SLOT_TO_ENCRYPTED_OUTPUT,
                slot as u16,
                input.as_slice(),
                64,
            )
            .await?;
        Ok(host::decrypt(
            &load_key(self.keys.io_protection),
            packet[1..65].try_into().unwrap(),
        ))
    }

    pub async fn kdf(&mut self, msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        self.kdf_slot(KdfSlot::Kdf, msg).await
    }

    pub async fn stretch_password(
        &mut self,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        validate_password(password, algo)?;
        stretch_password(memory, password, async |slot, msg| {
            self.kdf_slot(slot, msg).await
        })
        .await
    }

    pub async fn attestation_sign(&mut self, challenge: &[u8; 32]) -> Result<[u8; 64], Error> {
        self.authorize().await?;
        // Keep the device RNG seeded before loading the external digest.
        self.random_once().await?;
        const PASSTHROUGH_TO_DIGEST_BUFFER: u8 = 0x43;
        const SIGN_EXTERNAL_DIGEST_BUFFER: u8 = 0xa0;
        self.command(Opcode::Nonce, PASSTHROUGH_TO_DIGEST_BUFFER, 0, challenge, 1)
            .await?;
        let packet = self
            .command(
                Opcode::Sign,
                SIGN_EXTERNAL_DIGEST_BUFFER,
                SLOT_ATTESTATION,
                &[],
                64,
            )
            .await?;
        Ok(packet[1..65].try_into().unwrap())
    }

    pub async fn gen_attestation_key(&mut self) -> Result<[u8; 64], Error> {
        self.authorize().await?;
        let packet = self
            .command(Opcode::GenKey, 0x04, SLOT_ATTESTATION, &[], 64)
            .await?;
        Ok(packet[1..65].try_into().unwrap())
    }

    async fn mixed_random(
        &mut self,
        random: &mut impl bitbox_hal::Random,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        let mixin = self.random().await?;
        Ok(bitbox_core_utils::random::random_32_bytes_with_mixin(
            random, &mixin,
        ))
    }

    async fn encryption_tempkey(
        &mut self,
        random: &mut impl bitbox_hal::Random,
    ) -> Result<host::Secret, Error> {
        let contribution = self.mixed_random(random).await?;
        let other = [Opcode::GenDig as u8, 2, SLOT_ENCRYPTION as u8, 0];
        let temp = self
            .retry_volatile(async |chip| {
                chip.authorize().await?;
                let temp = chip.nonce(contribution[..20].try_into().unwrap()).await?;
                chip.command(Opcode::GenDig, 2, SLOT_ENCRYPTION, &other, 1)
                    .await?;
                Ok(temp)
            })
            .await?;
        let serial = self.serial.ok_or(NOT_INITIALIZED)?;
        Ok(host::slot_digest(
            &load_key(self.keys.encryption),
            &other,
            &serial,
            &temp,
        ))
    }

    async fn write_encrypted(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        slot: u16,
        data: &[u8; 32],
    ) -> Result<(), Error> {
        let temp = self.encryption_tempkey(random).await?;
        let serial = self.serial.ok_or(NOT_INITIALIZED)?;
        let input = host::encrypted_write(&temp, slot << 3, &serial, data);
        self.command(
            Opcode::Write,
            WRITE_ENCRYPTED,
            slot << 3,
            input.as_slice(),
            1,
        )
        .await?;
        Ok(())
    }

    async fn read_encrypted(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        slot: u16,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        let temp = self.encryption_tempkey(random).await?;
        let packet = self.command(Opcode::Read, 0x82, slot << 3, &[], 32).await?;
        let mut result = Box::new(Zeroizing::new([0; 32]));
        for (i, byte) in result.iter_mut().enumerate() {
            *byte = packet[i + 1] ^ temp[i];
        }
        Ok(result)
    }

    pub async fn reset_keys(&mut self, random: &mut impl bitbox_hal::Random) -> Result<(), Error> {
        self.retry_volatile(async |chip| {
            chip.authorize().await?;
            chip.nonce(&[0; 20]).await
        })
        .await?;
        self.command(Opcode::DeriveKey, 0, KdfSlot::RollKey as u16, &[], 1)
            .await?;
        let key = self.mixed_random(random).await?;
        self.write_encrypted(random, KdfSlot::Kdf as u16, &key)
            .await
    }

    pub async fn init_new_password(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        validate_password(password, algo)?;
        self.reset_keys(random)
            .await
            .map_err(|_| Error::SecureChip(SecureChipError::SC_ATECC_ERR_RESET_KEYS))?;
        self.stretch_password(memory, password, algo).await
    }

    pub async fn u2f_counter_set(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        counter: u32,
    ) -> Result<(), Error> {
        self.update_u2f_counter(random, Some(counter))
            .await
            .map(|_| ())
    }

    pub async fn u2f_counter_inc(
        &mut self,
        random: &mut impl bitbox_hal::Random,
    ) -> Result<u32, Error> {
        self.update_u2f_counter(random, None).await
    }

    async fn update_u2f_counter(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        value: Option<u32>,
    ) -> Result<u32, Error> {
        let mut block = self.read_encrypted(random, SLOT_U2F).await?;
        let counter = value
            .unwrap_or_else(|| u32::from_le_bytes(block[..4].try_into().unwrap()).wrapping_add(1));
        block[..4].copy_from_slice(&counter.to_le_bytes());
        self.write_encrypted(random, SLOT_U2F, &block).await?;
        if self.read_encrypted(random, SLOT_U2F).await? != block {
            return Err(INVALID_RESPONSE);
        }
        Ok(counter)
    }

    /// Configures and irreversibly locks an unprovisioned chip using the supplied persistent keys.
    #[cfg(feature = "factory-setup")]
    pub async fn provision(&mut self) -> Result<(), Error> {
        self.serial = None;
        self.model = None;
        let mut config = self.read_config().await?;
        let expected = &CONFIGURATION;
        if config[87] == 0x55 {
            for offset in (16..128).step_by(4).filter(|offset| *offset != 84) {
                self.command(
                    Opcode::Write,
                    0,
                    (offset / 4) as u16,
                    &expected[offset..offset + 4],
                    1,
                )
                .await?;
            }
            for (counter, value) in [COUNTER_MAX - COUNTER_USES, 0].into_iter().enumerate() {
                let encoded = encode_counter(value);
                for word in 0..2 {
                    self.command(
                        Opcode::Write,
                        0,
                        (13 + counter * 2 + word) as u16,
                        &encoded[word * 4..word * 4 + 4],
                        1,
                    )
                    .await?;
                }
            }
            for field in 0..2 {
                self.command(
                    Opcode::UpdateExtra,
                    field,
                    u16::from(expected[84 + field as usize]),
                    &[],
                    1,
                )
                .await?;
            }
            // Verify before the irreversible lock; counters and lock bytes are excluded.
            config = self.read_config().await?;
            if !config_matches(&config) {
                return Err(Error::SecureChip(SecureChipError::SC_ERR_CONFIG_MISMATCH));
            }
            self.command(Opcode::Lock, 0x80, 0, &[], 1).await?;
        }
        if !config_matches(&config) {
            return Err(Error::SecureChip(SecureChipError::SC_ERR_CONFIG_MISMATCH));
        }
        if config[86] == 0x55 {
            for (slot, get_key) in [
                (SLOT_IO_PROTECTION, self.keys.io_protection),
                (SLOT_AUTH, self.keys.authentication),
                (SLOT_ENCRYPTION, self.keys.encryption),
            ] {
                let key = load_key(get_key);
                self.command(Opcode::Write, 0x82, slot << 3, key.as_slice(), 1)
                    .await?;
            }
            self.command(Opcode::Lock, 0x81, 0, &[], 1).await?;
        }
        config = self.read_config().await?;
        for slot in [SLOT_IO_PROTECTION, SLOT_AUTH, SLOT_ENCRYPTION] {
            if config[88] & (1 << slot) != 0 {
                self.command(Opcode::Lock, ((slot as u8) << 2) | 2, 0, &[], 1)
                    .await?;
            }
        }
        self.setup().await
    }

    pub async fn monotonic_increments_remaining(&mut self) -> Result<u32, Error> {
        let packet = self.command(Opcode::Counter, 0, 0, &[], 4).await?;
        let counter = u32::from_le_bytes(packet[1..5].try_into().unwrap());
        COUNTER_MAX.checked_sub(counter).ok_or(INVALID_RESPONSE)
    }
}

pub async fn stretch_password(
    memory: &mut impl bitbox_hal::Memory,
    password: &str,
    mut kdf: impl AsyncFnMut(KdfSlot, &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error>,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    let input =
        bitbox_core_utils::salt::hash_data(memory, password.as_bytes(), "keystore_seed_access_in")
            .map_err(|_| Error::SecureChip(SecureChipError::SC_ERR_SALT))?;
    // Only the first KDF call may use RollKey because it increments the monotonic counter.
    let mut stretched = kdf(KdfSlot::RollKey, &input).await?;
    // The next two calls use the KDF slot, which does not increment the counter.
    for _ in 0..2 {
        stretched = kdf(KdfSlot::Kdf, &stretched).await?;
    }
    let salted =
        bitbox_core_utils::salt::hash_data(memory, password.as_bytes(), "keystore_seed_access_out")
            .map_err(|_| Error::SecureChip(SecureChipError::SC_ERR_SALT))?;
    util::sha2::hmac_sha256_overwrite(salted.as_slice(), &mut stretched);
    Ok(stretched)
}

fn validate_password(password: &str, algo: PasswordStretchAlgo) -> Result<(), Error> {
    if password.as_bytes().contains(&0) {
        return Err(Error::SecureChip(SecureChipError::SC_ERR_INVALID_ARGS));
    }
    if algo != PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V0 {
        return Err(Error::SecureChip(
            SecureChipError::SC_ERR_INVALID_PASSWORD_STRETCH_ALGO,
        ));
    }
    Ok(())
}

fn config_matches(config: &[u8; 128]) -> bool {
    let expected = &CONFIGURATION;
    config[16..52] == expected[16..52]
        && config[68..84] == expected[68..84]
        && config[90..] == expected[90..]
}

#[cfg(feature = "factory-setup")]
fn encode_counter(value: u32) -> [u8; 8] {
    let previous = value.saturating_sub(16);
    let fields = [
        (0xffffu32 >> (value % 32)) as u16,
        (0xffffu32 >> (previous % 32)) as u16,
        (value / 32) as u16,
        (previous / 32) as u16,
    ];
    let mut result = [0; 8];
    for (out, field) in result.chunks_exact_mut(2).zip(fields) {
        out.copy_from_slice(&field.to_be_bytes());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::VecDeque;
    use core::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use embedded_hal_async::i2c::{ErrorType, NoAcknowledgeSource};
    use hex_lit::hex;

    const NACK: ErrorKind = ErrorKind::NoAcknowledge(NoAcknowledgeSource::Unknown);

    pub(super) struct TestTimer;
    impl Timer for TestTimer {
        async fn delay_for(duration: Duration) {
            for _ in 0..duration.as_millis() {
                embassy_futures::yield_now().await;
            }
        }
    }

    enum Step {
        Wake,
        Stalled,
        Write(alloc::vec::Vec<u8>, Result<(), ErrorKind>),
        Read(alloc::vec::Vec<u8>, Result<(), ErrorKind>),
    }
    struct MockBus(VecDeque<Step>);
    impl ErrorType for MockBus {
        type Error = ErrorKind;
    }

    impl I2c for MockBus {
        async fn transaction(
            &mut self,
            address: u8,
            operations: &mut [Operation<'_>],
        ) -> Result<(), ErrorKind> {
            assert_eq!(address, 0x60);
            match (operations, self.0.pop_front()) {
                ([Operation::Write(data)], Some(Step::Write(expected, result))) => {
                    assert_eq!(*data, expected);
                    result
                }
                ([Operation::Read(data)], Some(Step::Read(expected, result))) => {
                    data.copy_from_slice(&expected);
                    result
                }
                (_, Some(Step::Stalled)) => core::future::pending().await,
                _ => panic!("unexpected transaction"),
            }
        }
    }

    fn driver(steps: VecDeque<Step>) -> Atecc<MockBus, TestTimer> {
        Atecc::new(
            MockBus(steps),
            |bus| assert!(matches!(bus.0.pop_front(), Some(Step::Wake))),
            Keys {
                authentication: |_| unreachable!(),
                io_protection: |_| unreachable!(),
                encryption: |_| unreachable!(),
            },
        )
    }
    fn wake(steps: &mut VecDeque<Step>) {
        steps.push_back(Step::Wake);
        steps.push_back(Step::Read(hex!("04113343").to_vec(), Ok(())));
    }
    fn response() -> alloc::vec::Vec<u8> {
        let mut bytes = alloc::vec![35];
        bytes.extend(0..32);
        bytes.extend(packet::crc(&bytes));
        bytes
    }
    fn command(steps: &mut VecDeque<Step>) {
        steps.push_back(Step::Write(hex!("03071b00000024cd").to_vec(), Ok(())));
    }
    fn idle(steps: &mut VecDeque<Step>) {
        steps.push_back(Step::Write(alloc::vec![2], Ok(())));
    }

    #[async_test::test]
    async fn test_setup_propagates_bus_error() {
        let mut driver = driver(VecDeque::from([
            Step::Wake,
            Step::Read(alloc::vec![0; 4], Err(ErrorKind::Bus)),
        ]));
        assert_eq!(driver.setup().await, Err(COMMUNICATION_ERROR));
        assert_eq!(driver.model(), Err(NOT_INITIALIZED));
    }

    #[async_test::test]
    async fn test_init_new_password_rejects_nul_before_reset() {
        let mut driver = driver(VecDeque::new());
        let mut memory = bitbox_platform_host::memory::FakeMemory::new();
        let mut random = bitbox_platform_host::random::TestingRandom::new();
        let algo = PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V0;
        let error = Error::SecureChip(SecureChipError::SC_ERR_INVALID_ARGS);
        assert_eq!(
            driver
                .init_new_password(&mut random, &mut memory, "a\0b", algo)
                .await
                .unwrap_err(),
            error
        );
        assert_eq!(
            driver
                .stretch_password(&mut memory, "a\0b", algo)
                .await
                .unwrap_err(),
            error
        );
    }

    #[async_test::test]
    async fn test_random_retries_after_bus_error() {
        let mut steps = VecDeque::new();
        for _ in 0..4 {
            steps.push_back(Step::Wake);
            steps.push_back(Step::Read(alloc::vec![0; 4], Err(ErrorKind::Bus)));
            steps.push_back(Step::Write(alloc::vec![1], Ok(())));
        }
        wake(&mut steps);
        command(&mut steps);
        steps.push_back(Step::Read(response(), Ok(())));
        idle(&mut steps);
        let mut driver = driver(steps);
        driver.random().await.unwrap();
        assert!(driver.i2c.0.is_empty());
    }

    #[async_test::test]
    async fn test_random_busy() {
        let mut steps = VecDeque::new();
        wake(&mut steps);
        command(&mut steps);
        steps.push_back(Step::Read(alloc::vec![0; 35], Err(NACK)));
        steps.push_back(Step::Read(response(), Ok(())));
        idle(&mut steps);
        let mut driver = driver(steps);
        assert_eq!(
            driver.random().await.unwrap().as_slice(),
            &(0..32).collect::<alloc::vec::Vec<u8>>()
        );
        assert!(driver.i2c.0.is_empty());
    }

    #[async_test::test]
    async fn test_random_once_rejects_bad_response() {
        for count in 0..=255 {
            let mut steps = VecDeque::new();
            wake(&mut steps);
            command(&mut steps);
            let mut bytes = response();
            bytes[0] = count;
            bytes[34] ^= 1;
            steps.push_back(Step::Read(bytes, Ok(())));
            idle(&mut steps);
            let mut driver = driver(steps);
            assert!(driver.random_once().await.is_err());
            assert!(driver.i2c.0.is_empty());
        }
    }

    #[async_test::test]
    async fn test_random_once_device_error_idles_and_releases_chip() {
        let mut steps = VecDeque::new();
        wake(&mut steps);
        command(&mut steps);
        let mut error = alloc::vec![0; 35];
        error[..4].copy_from_slice(&hex!("040f2342"));
        steps.push_back(Step::Read(error, Ok(())));
        idle(&mut steps);
        wake(&mut steps);
        command(&mut steps);
        steps.push_back(Step::Read(response(), Ok(())));
        idle(&mut steps);

        let mut driver = driver(steps);
        assert_eq!(driver.random_once().await, Err(Error::Status(0xf4)));
        driver.random_once().await.unwrap();
        assert!(driver.i2c.0.is_empty());
    }

    #[async_test::test]
    async fn test_random_once_write_failure() {
        let mut steps = VecDeque::new();
        wake(&mut steps);
        steps.push_back(Step::Write(
            hex!("03071b00000024cd").to_vec(),
            Err(ErrorKind::Bus),
        ));
        let mut driver = driver(steps);
        assert_eq!(driver.random_once().await, Err(Error::from(BusError::Bus)));
        assert!(driver.interrupted);
        assert!(driver.i2c.0.is_empty());
    }

    #[async_test::test]
    async fn test_random_cancel_recovers_with_sleep() {
        for count in [None, Some(4), Some(67)] {
            let mut steps = VecDeque::new();
            wake(&mut steps);
            command(&mut steps);
            if let Some(count) = count {
                steps.push_back(Step::Write(alloc::vec![1], Err(NACK)));
                steps.push_back(Step::Wake);
                steps.push_back(Step::Read(alloc::vec![count], Ok(())));
            }
            steps.push_back(Step::Write(alloc::vec![1], Ok(())));
            wake(&mut steps);
            command(&mut steps);
            steps.push_back(Step::Read(response(), Ok(())));
            idle(&mut steps);
            let mut driver = driver(steps);
            {
                let mut pending = pin!(driver.random());
                let mut cx = Context::from_waker(Waker::noop());
                // Finish the 3 ms wake delay and submit the command.
                for _ in 0..4 {
                    assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
                }
            }
            driver.random_once().await.unwrap();
            assert!(!driver.interrupted);
            assert!(driver.i2c.0.is_empty());
        }
    }

    #[async_test::test]
    async fn test_random_once_cancel_during_recovery() {
        let mut driver = driver(VecDeque::from([Step::Write(alloc::vec![1], Err(NACK))]));
        driver.interrupted = true;
        {
            let mut pending = pin!(driver.random_once());
            let mut cx = Context::from_waker(Waker::noop());
            // No wake pulse while the previous command may still be executing.
            for _ in 0..250 {
                assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
            }
        }
        assert!(driver.interrupted);
        assert!(driver.i2c.0.is_empty());
    }

    #[async_test::test]
    async fn test_random_once_recovery_requires_sleep_and_fresh_wake() {
        for sleep in [Err(NACK), Ok(())] {
            let mut steps = VecDeque::from([
                Step::Write(alloc::vec![1], Err(NACK)),
                Step::Wake,
                Step::Read(alloc::vec![67], Ok(())),
                Step::Write(alloc::vec![1], sleep),
            ]);
            if sleep.is_ok() {
                steps.push_back(Step::Wake);
                steps.push_back(Step::Read(hex!("43010203").to_vec(), Ok(())));
            }
            let mut driver = driver(steps);
            driver.interrupted = true;
            assert!(driver.random_once().await.is_err());
            assert!(driver.interrupted);
            assert!(driver.i2c.0.is_empty());
        }
    }

    #[async_test::test]
    async fn test_random_once_transfer_timeout() {
        let mut driver = driver(VecDeque::from([Step::Wake, Step::Stalled]));
        assert_eq!(driver.random_once().await, Err(TIMEOUT));
        assert!(driver.interrupted);
        assert!(driver.i2c.0.is_empty());
    }

    #[async_test::test]
    async fn test_random_once_timeout() {
        let mut steps = VecDeque::new();
        wake(&mut steps);
        command(&mut steps);
        for _ in 0..=POLL_RETRIES {
            steps.push_back(Step::Read(alloc::vec![0; 35], Err(NACK)));
        }
        let mut driver = driver(steps);
        assert_eq!(driver.random_once().await, Err(TIMEOUT));
        assert!(driver.i2c.0.is_empty());
        assert!(driver.interrupted);
    }

    #[test]
    fn test_config_matches() {
        let config = CONFIGURATION;
        assert!(config_matches(&config));
        for i in 0..128 {
            let mut changed = config;
            changed[i] ^= 1;
            assert_eq!(
                config_matches(&changed),
                !(16..52).contains(&i) && !(68..84).contains(&i) && i < 90
            );
        }
    }
}

#[cfg(test)]
mod regression;
