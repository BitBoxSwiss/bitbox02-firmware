// SPDX-License-Identifier: Apache-2.0

use crate::asynch::{Bus, TransportError as Error};
use alloc::boxed::Box;
use bitbox_securechip_sys as ffi;
use embedded_hal::i2c::{Error as _, ErrorKind, NoAcknowledgeSource};
use embedded_hal_async::delay::DelayNs;
#[cfg(test)]
use embedded_hal_async::i2c::I2c;
use zeroize::{Zeroize, Zeroizing};

const ADDRESS: u8 = 0x60;
const COUNTER_MAX: u32 = 2_097_151;
#[cfg(feature = "factory-setup")]
const COUNTER_USES: u32 = 730_500;

type Builder = unsafe extern "C" fn(ffi::ATCACommand, *mut ffi::ATCAPacket) -> ffi::ATCA_STATUS;

struct Packet(Box<ffi::ATCAPacket>);

impl Packet {
    fn new(mode: u8, param: u16, data: &[u8]) -> Self {
        let mut packet = Box::<ffi::ATCAPacket>::default();
        assert!(data.len() <= packet.data.len() - 2);
        packet.param1 = mode;
        packet.param2 = param;
        packet.data[..data.len()].copy_from_slice(data);
        Self(packet)
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        self.0.data.zeroize();
    }
}

struct TempKey(Box<ffi::atca_temp_key_t>);

impl TempKey {
    fn new() -> Self {
        Self(Box::default())
    }
}

impl Drop for TempKey {
    fn drop(&mut self) {
        self.0.value.zeroize();
    }
}

pub struct Keys {
    pub authentication: Box<Zeroizing<[u8; 32]>>,
    pub io_protection: Box<Zeroizing<[u8; 32]>>,
    pub encryption: Box<Zeroizing<[u8; 32]>>,
}

pub struct Atecc<I, D> {
    i2c: I,
    delay: D,
    keys: Keys,
    serial: Option<[u8; 9]>,
    model: Option<bitbox_hal::securechip::Model>,
    interrupted: bool,
}

// ATCA_STATUS is an 8-bit enum on ARM and a 32-bit enum on the host.
#[allow(clippy::unnecessary_cast)]
fn sdk<E>(status: ffi::ATCA_STATUS) -> Result<(), Error<E>> {
    if status == ffi::ATCA_STATUS_ATCA_SUCCESS {
        Ok(())
    } else {
        Err(Error::Sdk(status as u32))
    }
}

impl<I: Bus, D: DelayNs> Atecc<I, D> {
    pub fn new(i2c: I, delay: D, keys: Keys) -> Self {
        Self {
            i2c,
            delay,
            keys,
            serial: None,
            model: None,
            interrupted: false,
        }
    }

    async fn wake(&mut self) -> Result<(), Error<I::Error>> {
        match self.i2c.wake().await {
            Ok(()) => (),
            Err(err) if matches!(err.kind(), ErrorKind::NoAcknowledge(_)) => (),
            Err(err) => return Err(Error::I2c(err)),
        }
        self.delay.delay_us(1550).await;
        let mut response = [0; 4];
        match self.i2c.read(ADDRESS, &mut response).await {
            Ok(()) => (),
            Err(err) if matches!(err.kind(), ErrorKind::NoAcknowledge(_)) => {
                self.delay.delay_ms(25).await;
                self.i2c
                    .read(ADDRESS, &mut response)
                    .await
                    .map_err(Error::I2c)?;
            }
            Err(err) => return Err(Error::I2c(err)),
        }
        if response != [4, 0x11, 0x33, 0x43] {
            return Err(Error::InvalidResponse);
        }
        Ok(())
    }

    async fn execute(
        &mut self,
        packet: &mut Packet,
        response_len: usize,
    ) -> Result<(), Error<I::Error>> {
        assert!(response_len <= packet.0.data.len() - 3);
        if self.interrupted {
            // A cancelled command may have consumed a counter. Never replay it; discard TempKey.
            match self.i2c.write(ADDRESS, &[1]).await {
                Ok(()) => (),
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::NoAcknowledge(
                            NoAcknowledgeSource::Address | NoAcknowledgeSource::Unknown
                        )
                    ) => {}
                Err(err) => return Err(Error::I2c(err)),
            }
            self.delay.delay_us(1500).await;
        }
        self.interrupted = true;
        self.wake().await?;
        packet.0._reserved = 3;
        let len = usize::from(packet.0.txsize) + 1;
        assert!((8..=core::mem::size_of::<ffi::ATCAPacket>()).contains(&len));
        let request = unsafe {
            core::slice::from_raw_parts((&*packet.0 as *const ffi::ATCAPacket).cast(), len)
        };
        // A failed write is ambiguous: retrying could repeat a counter-consuming operation.
        self.i2c.write(ADDRESS, request).await.map_err(Error::I2c)?;
        let len = (response_len + 3).max(4);
        self.delay.delay_ms(ffi::ATCA_POLLING_INIT_TIME_MSEC).await;
        let mut ready = false;
        for _ in 0..=ffi::ATCA_POLLING_MAX_TIME_MSEC / ffi::ATCA_POLLING_FREQUENCY_TIME_MSEC {
            packet.0.data.zeroize();
            match self.i2c.read(ADDRESS, &mut packet.0.data[..len]).await {
                Ok(()) => {
                    ready = true;
                    break;
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::NoAcknowledge(
                            NoAcknowledgeSource::Address | NoAcknowledgeSource::Unknown
                        )
                    ) =>
                {
                    self.delay
                        .delay_ms(ffi::ATCA_POLLING_FREQUENCY_TIME_MSEC)
                        .await
                }
                Err(err) => return Err(Error::I2c(err)),
            }
        }
        if !ready {
            return Err(Error::Timeout);
        }
        let count = usize::from(packet.0.data[0]);
        let result = if count < 4 || count > len {
            Err(Error::InvalidResponse)
        } else {
            sdk(unsafe { ffi::atCheckCrc(packet.0.data.as_ptr()) })
                .and_then(|()| sdk(unsafe { ffi::isATCAError(packet.0.data.as_mut_ptr()) }))
                .and_then(|()| {
                    if count == len {
                        Ok(())
                    } else {
                        Err(Error::InvalidResponse)
                    }
                })
        };
        self.i2c.write(ADDRESS, &[2]).await.map_err(Error::I2c)?;
        self.interrupted = false;
        result
    }

    async fn command(
        &mut self,
        builder: Builder,
        mode: u8,
        param: u16,
        data: &[u8],
        len: usize,
    ) -> Result<Packet, Error<I::Error>> {
        let mut packet = Packet::new(mode, param, data);
        let mut command = ffi::atca_command {
            dt: ffi::ATCADeviceType_ATECC608,
            ..Default::default()
        };
        sdk(unsafe { builder(&mut command, &mut *packet.0) })?;
        self.execute(&mut packet, len).await?;
        Ok(packet)
    }

    async fn read_config(&mut self) -> Result<[u8; 128], Error<I::Error>> {
        let mut config = [0; 128];
        for block in 0..4 {
            let packet = self
                .command(ffi::atRead, 0x80, (block * 8) as u16, &[], 32)
                .await?;
            config[block * 32..(block + 1) * 32].copy_from_slice(&packet.0.data[1..33]);
        }
        Ok(config)
    }

    pub async fn setup(&mut self) -> Result<(), Error<I::Error>> {
        self.serial = None;
        self.model = None;
        let config = self.read_config().await?;
        use crate::asynch::SecureChipError;
        for (unlocked, error) in [
            (config[87] != 0, SecureChipError::AteccZoneUnlockedConfig),
            (config[86] != 0, SecureChipError::AteccZoneUnlockedData),
            (config[88] & 1 != 0, SecureChipError::AteccSlotUnlockedIo),
            (config[88] & 2 != 0, SecureChipError::AteccSlotUnlockedAuth),
            (config[88] & 4 != 0, SecureChipError::AteccSlotUnlockedEnc),
        ] {
            if unlocked {
                return Err(Error::SecureChip(error));
            }
        }
        if !config_matches(&config) {
            return Err(Error::ConfigMismatch);
        }
        let mut serial = [0; 9];
        serial[..4].copy_from_slice(&config[..4]);
        serial[4..].copy_from_slice(&config[8..13]);
        let info = self.command(ffi::atInfo, 0, 0, &[], 4).await?;
        self.model = Some(if info.0.data[4] >= 3 {
            bitbox_hal::securechip::Model::Atecc608B
        } else {
            bitbox_hal::securechip::Model::Atecc608A
        });
        self.serial = Some(serial);
        Ok(())
    }

    pub fn model(&self) -> Result<bitbox_hal::securechip::Model, Error<I::Error>> {
        self.model.ok_or(Error::NotInitialized)
    }

    pub async fn random(&mut self) -> Result<Box<Zeroizing<[u8; 32]>>, Error<I::Error>> {
        let packet = self.command(ffi::atRandom, 0, 0, &[], 32).await?;
        let mut result = Box::new(Zeroizing::new([0; 32]));
        result.copy_from_slice(&packet.0.data[1..33]);
        Ok(result)
    }

    async fn nonce(&mut self, input: &[u8; 20]) -> Result<TempKey, Error<I::Error>> {
        let packet = self.command(ffi::atNonce, 0, 0, input, 32).await?;
        let mut temp = TempKey::new();
        sdk(unsafe {
            ffi::atcah_nonce(&mut ffi::atca_nonce_in_out_t {
                mode: 0,
                zero: 0,
                num_in: input.as_ptr(),
                rand_out: packet.0.data[1..].as_ptr(),
                temp_key: &mut *temp.0,
            })
        })?;
        Ok(temp)
    }

    // CheckMac authorizes slots whose KeyConfig.AuthKey is the authentication slot.
    async fn authorize(&mut self) -> Result<(), Error<I::Error>> {
        let serial = self.serial.ok_or(Error::NotInitialized)?;
        let mut temp = self.nonce(&[0; 20]).await?;
        let other = [0; 13];
        let mut input = Box::new(Zeroizing::new([0; 77]));
        sdk(unsafe {
            ffi::atcah_check_mac(&mut ffi::atca_check_mac_in_out_t {
                mode: 1,
                key_id: 1,
                sn: serial.as_ptr(),
                client_resp: input[32..64].as_mut_ptr(),
                other_data: other.as_ptr(),
                slot_key: self.keys.authentication.as_ptr(),
                temp_key: &mut *temp.0,
                ..Default::default()
            })
        })?;
        self.command(ffi::atCheckMAC, 1, 1, input.as_slice(), 1)
            .await?;
        Ok(())
    }

    async fn kdf_slot(
        &mut self,
        slot: u16,
        msg: &[u8; 32],
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error<I::Error>> {
        self.authorize().await?;
        let mut input = Box::new(Zeroizing::new([0; 36]));
        // HKDF extract is HMAC with the slot key as salt and msg as input key material.
        // The input length is shifted by 24, not 25 as described in the data sheet.
        input[..4]
            .copy_from_slice(&(ffi::BB_KDF_DETAILS_HKDF_MSG_LOC_INPUT | (32 << 24)).to_le_bytes());
        input[4..].copy_from_slice(msg);
        let mode = (ffi::BB_KDF_MODE_SOURCE_SLOT
            | ffi::BB_KDF_MODE_TARGET_OUTPUT_ENC
            | ffi::BB_KDF_MODE_ALG_HKDF) as u8;
        let mut packet = self
            .command(ffi::atKDF, mode, slot, input.as_slice(), 64)
            .await?;
        let nonce: [u8; 32] = packet.0.data[33..65].try_into().unwrap();
        sdk(unsafe {
            ffi::atcah_io_decrypt(&mut ffi::atca_io_decrypt_in_out_t {
                io_key: self.keys.io_protection.as_ptr(),
                out_nonce: nonce.as_ptr(),
                data: packet.0.data[1..33].as_mut_ptr(),
                data_size: 32,
            })
        })?;
        let mut result = Box::new(Zeroizing::new([0; 32]));
        result.copy_from_slice(&packet.0.data[1..33]);
        Ok(result)
    }

    pub async fn kdf(
        &mut self,
        msg: &[u8; 32],
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error<I::Error>> {
        self.kdf_slot(4, msg).await
    }

    pub async fn stretch_password(
        &mut self,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: bitbox_hal::memory::PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error<I::Error>> {
        if algo != bitbox_hal::memory::PasswordStretchAlgo::V0 {
            return Err(Error::InvalidPasswordStretchAlgo);
        }
        let input = bitbox_core_utils::salt::hash_data(
            memory,
            password.as_bytes(),
            "keystore_seed_access_in",
        )
        .map_err(|_| Error::SecureChip(crate::asynch::SecureChipError::Salt))?;
        // First KDF on rollkey increments the monotonic counter. Call only once!
        let mut stretched = self.kdf_slot(3, &input).await?;
        for _ in 0..2 {
            stretched = self.kdf(&stretched).await?;
        }
        let salted = bitbox_core_utils::salt::hash_data(
            memory,
            password.as_bytes(),
            "keystore_seed_access_out",
        )
        .map_err(|_| Error::SecureChip(crate::asynch::SecureChipError::Salt))?;
        util::sha2::hmac_sha256_overwrite(salted.as_slice(), &mut stretched);
        Ok(stretched)
    }

    pub async fn attestation_sign(
        &mut self,
        challenge: &[u8; 32],
    ) -> Result<[u8; 64], Error<I::Error>> {
        self.authorize().await?;
        self.random().await?;
        self.command(
            ffi::atNonce,
            (ffi::BB_NONCE_MODE_PASSTHROUGH | ffi::BB_NONCE_MODE_TARGET_MSGDIGBUF) as u8,
            0,
            challenge,
            1,
        )
        .await?;
        let packet = self
            .command(
                ffi::atSign,
                (ffi::BB_SIGN_MODE_EXTERNAL | ffi::BB_SIGN_MODE_SOURCE_MSGDIGBUF) as u8,
                5,
                &[],
                64,
            )
            .await?;
        Ok(packet.0.data[1..65].try_into().unwrap())
    }

    pub async fn gen_attestation_key(&mut self) -> Result<[u8; 64], Error<I::Error>> {
        self.authorize().await?;
        let packet = self
            .command(ffi::atGenKey, ffi::BB_GENKEY_MODE_PRIVATE as u8, 5, &[], 64)
            .await?;
        Ok(packet.0.data[1..65].try_into().unwrap())
    }

    async fn mixed_random(
        &mut self,
        random: &mut impl bitbox_hal::Random,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error<I::Error>> {
        let mixin = self.random().await?;
        Ok(bitbox_core_utils::random::random_32_bytes_with_mixin(
            random, &mixin,
        ))
    }

    async fn encryption_tempkey(
        &mut self,
        random: &mut impl bitbox_hal::Random,
    ) -> Result<TempKey, Error<I::Error>> {
        let contribution = self.mixed_random(random).await?;
        self.authorize().await?;
        let mut temp = self.nonce(contribution[..20].try_into().unwrap()).await?;
        let other = [0x15, 2, 2, 0];
        self.command(ffi::bb_async_at_gendig, 2, 2, &other, 1)
            .await?;
        let serial = self.serial.ok_or(Error::NotInitialized)?;
        sdk(unsafe {
            ffi::atcah_gen_dig(&mut ffi::atca_gen_dig_in_out_t {
                zone: 2,
                key_id: 2,
                sn: serial.as_ptr(),
                stored_value: self.keys.encryption.as_ptr(),
                other_data: other.as_ptr(),
                temp_key: &mut *temp.0,
                ..Default::default()
            })
        })?;
        Ok(temp)
    }

    async fn write_encrypted(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        slot: u16,
        data: &[u8; 32],
    ) -> Result<(), Error<I::Error>> {
        let mut temp = self.encryption_tempkey(random).await?;
        let serial = self.serial.ok_or(Error::NotInitialized)?;
        let mut input = Box::new(Zeroizing::new([0; 64]));
        sdk(unsafe {
            ffi::atcah_write_auth_mac(&mut ffi::atca_write_mac_in_out_t {
                zone: 0xc2,
                key_id: slot << 3,
                sn: serial.as_ptr(),
                input_data: data.as_ptr(),
                encrypted_data: input.as_mut_ptr(),
                auth_mac: input[32..].as_mut_ptr(),
                temp_key: &mut *temp.0,
            })
        })?;
        self.command(
            ffi::bb_async_at_write_enc,
            0xc2,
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
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error<I::Error>> {
        let temp = self.encryption_tempkey(random).await?;
        let packet = self.command(ffi::atRead, 0x82, slot << 3, &[], 32).await?;
        let mut result = Box::new(Zeroizing::new([0; 32]));
        for (i, byte) in result.iter_mut().enumerate() {
            *byte = packet.0.data[i + 1] ^ temp.0.value[i];
        }
        Ok(result)
    }

    pub async fn reset_keys(
        &mut self,
        random: &mut impl bitbox_hal::Random,
    ) -> Result<(), Error<I::Error>> {
        self.authorize().await?;
        self.nonce(&[0; 20]).await?;
        self.command(ffi::bb_async_at_derivekey, 0, 3, &[], 1)
            .await?;
        let key = self.mixed_random(random).await?;
        self.write_encrypted(random, 4, &key).await
    }

    pub async fn init_new_password(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: bitbox_hal::memory::PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error<I::Error>> {
        if algo != bitbox_hal::memory::PasswordStretchAlgo::V0 {
            return Err(Error::InvalidPasswordStretchAlgo);
        }
        self.reset_keys(random)
            .await
            .map_err(|_| Error::SecureChip(crate::asynch::SecureChipError::AteccResetKeys))?;
        self.stretch_password(memory, password, algo).await
    }

    pub async fn u2f_counter_set(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        counter: u32,
    ) -> Result<(), Error<I::Error>> {
        let mut block = self.read_encrypted(random, 9).await?;
        block[..4].copy_from_slice(&counter.to_le_bytes());
        self.write_encrypted(random, 9, &block).await?;
        let check = self.read_encrypted(random, 9).await?;
        if check != block {
            return Err(Error::InvalidResponse);
        }
        Ok(())
    }

    pub async fn u2f_counter_inc(
        &mut self,
        random: &mut impl bitbox_hal::Random,
    ) -> Result<u32, Error<I::Error>> {
        let mut block = self.read_encrypted(random, 9).await?;
        let counter = u32::from_le_bytes(block[..4].try_into().unwrap()).wrapping_add(1);
        block[..4].copy_from_slice(&counter.to_le_bytes());
        self.write_encrypted(random, 9, &block).await?;
        if self.read_encrypted(random, 9).await? != block {
            return Err(Error::InvalidResponse);
        }
        Ok(counter)
    }

    /// Configures and irreversibly locks an unprovisioned chip using the supplied persistent keys.
    #[cfg(feature = "factory-setup")]
    pub async fn provision(&mut self) -> Result<(), Error<I::Error>> {
        self.serial = None;
        self.model = None;
        let mut config = self.read_config().await?;
        let expected = unsafe { &*ffi::bb_async_atecc_configuration().cast::<[u8; 128]>() };
        if config[87] == 0x55 {
            for offset in (16..128).step_by(4).filter(|offset| *offset != 84) {
                self.command(
                    ffi::bb_async_at_write,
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
                        ffi::bb_async_at_write,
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
                    ffi::atUpdateExtra,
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
                return Err(Error::ConfigMismatch);
            }
            self.command(ffi::atLock, 0x80, 0, &[], 1).await?;
        }
        if !config_matches(&config) {
            return Err(Error::ConfigMismatch);
        }
        if config[86] == 0x55 {
            for slot in 0..3 {
                let mut key = Box::new(Zeroizing::new([0; 32]));
                key.copy_from_slice(match slot {
                    0 => self.keys.io_protection.as_slice(),
                    1 => self.keys.authentication.as_slice(),
                    _ => self.keys.encryption.as_slice(),
                });
                self.command(ffi::bb_async_at_write, 0x82, slot << 3, key.as_slice(), 1)
                    .await?;
            }
            self.command(ffi::atLock, 0x81, 0, &[], 1).await?;
        }
        config = self.read_config().await?;
        for slot in 0..3 {
            if config[88] & (1 << slot) != 0 {
                self.command(ffi::atLock, (slot << 2) | 2, 0, &[], 1)
                    .await?;
            }
        }
        self.setup().await
    }

    pub async fn monotonic_increments_remaining(&mut self) -> Result<u32, Error<I::Error>> {
        let packet = self.command(ffi::atCounter, 0, 0, &[], 4).await?;
        let counter = u32::from_le_bytes(packet.0.data[1..5].try_into().unwrap());
        COUNTER_MAX
            .checked_sub(counter)
            .ok_or(Error::InvalidResponse)
    }
}

fn config_matches(config: &[u8; 128]) -> bool {
    let expected = unsafe { &*ffi::bb_async_atecc_configuration().cast::<[u8; 128]>() };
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
    use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
    use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
    use embedded_hal::i2c::Operation;
    use hex_lit::hex;

    enum Step {
        Write(u8, alloc::vec::Vec<u8>, Result<(), ErrorKind>),
        Read(alloc::vec::Vec<u8>, Result<(), ErrorKind>),
    }
    struct Bus(VecDeque<Step>);
    impl crate::asynch::Bus for Bus {
        async fn wake(&mut self) -> Result<(), Self::Error> {
            self.write(0, &[0]).await
        }
        fn set_bitrate(&mut self, _: u16) {}
    }

    impl embedded_hal::i2c::ErrorType for Bus {
        type Error = ErrorKind;
    }
    impl I2c for Bus {
        async fn transaction(
            &mut self,
            address: u8,
            operations: &mut [Operation<'_>],
        ) -> Result<(), ErrorKind> {
            assert_eq!(operations.len(), 1);
            match (self.0.pop_front().unwrap(), &mut operations[0]) {
                (Step::Write(expected_address, expected, result), Operation::Write(data)) => {
                    assert_eq!(address, expected_address);
                    assert_eq!(*data, expected);
                    result
                }
                (Step::Read(expected, result), Operation::Read(data)) => {
                    assert_eq!(address, ADDRESS);
                    assert_eq!(data.len(), expected.len());
                    data.copy_from_slice(&expected);
                    result
                }
                _ => panic!("unexpected I2C operation"),
            }
        }
    }
    struct Delay;
    impl DelayNs for Delay {
        async fn delay_ns(&mut self, _: u32) {
            embassy_futures::yield_now().await;
        }
    }
    fn keys() -> Keys {
        Keys {
            authentication: Box::new(Zeroizing::new([0; 32])),
            io_protection: Box::new(Zeroizing::new([0; 32])),
            encryption: Box::new(Zeroizing::new([0; 32])),
        }
    }
    fn driver(steps: VecDeque<Step>) -> Atecc<Bus, Delay> {
        Atecc::new(Bus(steps), Delay, keys())
    }
    fn wake(steps: &mut VecDeque<Step>) {
        steps.push_back(Step::Write(
            0,
            alloc::vec![0],
            Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address)),
        ));
        steps.push_back(Step::Read(hex!("04113343").to_vec(), Ok(())));
    }
    fn response() -> alloc::vec::Vec<u8> {
        let mut bytes = alloc::vec![35];
        bytes.extend(0..32);
        let mut crc = [0; 2];
        unsafe {
            ffi::atCRC(bytes.len(), bytes.as_ptr(), crc.as_mut_ptr());
        }
        bytes.extend(crc);
        bytes
    }
    fn command(steps: &mut VecDeque<Step>) {
        steps.push_back(Step::Write(
            ADDRESS,
            hex!("03071b00000024cd").to_vec(),
            Ok(()),
        ));
    }
    fn idle(steps: &mut VecDeque<Step>) {
        steps.push_back(Step::Write(ADDRESS, alloc::vec![2], Ok(())));
    }

    #[async_test::test]
    async fn test_random_busy() {
        let mut steps = VecDeque::new();
        wake(&mut steps);
        command(&mut steps);
        steps.push_back(Step::Read(
            alloc::vec![0; 35],
            Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address)),
        ));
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
    async fn test_random_releases_shared_bus_while_busy() {
        let mut steps = VecDeque::new();
        wake(&mut steps);
        command(&mut steps);
        steps.push_back(Step::Read(
            alloc::vec![0; 35],
            Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address)),
        ));
        steps.push_back(Step::Write(0x5d, hex!("814e00").to_vec(), Ok(())));
        steps.push_back(Step::Read(response(), Ok(())));
        idle(&mut steps);
        let bus = Mutex::<CriticalSectionRawMutex, _>::new(Bus(steps));
        let mut driver = Atecc::new(I2cDevice::new(&bus), Delay, keys());
        let mut touch = I2cDevice::new(&bus);
        let mut pending = pin!(driver.random());
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..3 {
            assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
        }
        {
            let mut touch_request = pin!(touch.write(0x5d, &hex!("814e00")));
            assert!(matches!(
                touch_request.as_mut().poll(&mut cx),
                Poll::Ready(Ok(()))
            ));
        }
        assert_eq!(
            pending.await.unwrap().as_slice(),
            (0..32).collect::<alloc::vec::Vec<u8>>().as_slice(),
        );
        assert!(bus.try_lock().unwrap().0.is_empty());
    }

    #[async_test::test]
    async fn test_random_rejects_bad_response() {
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
            assert!(driver.random().await.is_err());
            assert!(driver.i2c.0.is_empty());
        }
    }

    #[async_test::test]
    async fn test_random_write_failure_is_not_replayed() {
        let mut steps = VecDeque::new();
        wake(&mut steps);
        steps.push_back(Step::Write(
            ADDRESS,
            hex!("03071b00000024cd").to_vec(),
            Err(ErrorKind::Bus),
        ));
        let mut driver = driver(steps);
        assert_eq!(driver.random().await, Err(Error::I2c(ErrorKind::Bus)));
        assert!(driver.interrupted);
        assert!(driver.i2c.0.is_empty());
    }

    #[async_test::test]
    async fn test_random_cancel_recovers_with_sleep() {
        for sleep in [
            Ok(()),
            Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address)),
        ] {
            let mut steps = VecDeque::new();
            wake(&mut steps);
            command(&mut steps);
            steps.push_back(Step::Write(ADDRESS, alloc::vec![1], sleep));
            wake(&mut steps);
            command(&mut steps);
            steps.push_back(Step::Read(response(), Ok(())));
            idle(&mut steps);
            let mut driver = driver(steps);
            {
                let mut pending = pin!(driver.random());
                let mut cx = Context::from_waker(Waker::noop());
                assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
                assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
            }
            driver.random().await.unwrap();
            assert!(driver.i2c.0.is_empty());
        }
    }

    #[async_test::test]
    async fn test_random_timeout() {
        let mut steps = VecDeque::new();
        wake(&mut steps);
        command(&mut steps);
        for _ in 0..=ffi::ATCA_POLLING_MAX_TIME_MSEC / ffi::ATCA_POLLING_FREQUENCY_TIME_MSEC {
            steps.push_back(Step::Read(
                alloc::vec![0; 35],
                Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address)),
            ));
        }
        let mut driver = driver(steps);
        assert_eq!(driver.random().await, Err(Error::Timeout));
        assert!(driver.i2c.0.is_empty());
        assert!(driver.interrupted);
    }

    #[test]
    fn test_config_matches() {
        let config = unsafe { *ffi::bb_async_atecc_configuration().cast::<[u8; 128]>() };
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
