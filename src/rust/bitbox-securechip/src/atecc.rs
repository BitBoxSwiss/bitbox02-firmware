// SPDX-License-Identifier: Apache-2.0

use crate::{Error, Model, PasswordStretchAlgo, SecureChipError};
use alloc::boxed::Box;
use bitbox_hal::{Memory, Timer};
use bitbox_securechip_sys as ffi;
use core::{marker::PhantomData, time::Duration};
use embassy_futures::select::{Either, select};
use embedded_hal_async::i2c::{Error as _, ErrorKind, I2c, Operation};
use zeroize::{Zeroize, Zeroizing};

pub async fn attestation_sign(challenge: &[u8; 32], signature: &mut [u8; 64]) -> Result<(), ()> {
    match unsafe {
        bitbox_securechip_sys::atecc_attestation_sign(challenge.as_ptr(), signature.as_mut_ptr())
    } {
        true => Ok(()),
        false => Err(()),
    }
}

pub fn random() -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    let mut result = Box::new(Zeroizing::new([0u8; 32]));
    let status = unsafe { bitbox_securechip_sys::atecc_random(result.as_mut_ptr()) };
    if status == 0 {
        Ok(result)
    } else {
        Err(Error::from_status(status))
    }
}
pub fn monotonic_increments_remaining() -> Result<u32, ()> {
    let mut result = 0u32;
    match unsafe { bitbox_securechip_sys::atecc_monotonic_increments_remaining(&mut result) } {
        true => Ok(result),
        false => Err(()),
    }
}

pub fn reset_keys() -> Result<(), ()> {
    match unsafe { bitbox_securechip_sys::atecc_reset_keys() } {
        true => Ok(()),
        false => Err(()),
    }
}

pub fn init_new_password(
    _memory: &mut impl Memory,
    password: &str,
    password_stretch_algo: PasswordStretchAlgo,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    let password = util::strings::str_to_cstr_vec_zeroizing(password)
        .map_err(|_| Error::SecureChip(SecureChipError::SC_ERR_INVALID_ARGS))?;
    let mut stretched = Box::new(Zeroizing::new([0u8; 32]));
    let status = unsafe {
        bitbox_securechip_sys::atecc_init_new_password(
            password.as_ptr().cast(),
            password_stretch_algo,
            stretched.as_mut_ptr(),
        )
    };
    if status == 0 {
        Ok(stretched)
    } else {
        Err(Error::from_status(status))
    }
}

pub fn stretch_password(
    _memory: &mut impl Memory,
    password: &str,
    password_stretch_algo: PasswordStretchAlgo,
) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    let password = util::strings::str_to_cstr_vec_zeroizing(password)
        .map_err(|_| Error::SecureChip(SecureChipError::SC_ERR_INVALID_ARGS))?;
    let mut stretched = Box::new(Zeroizing::new([0u8; 32]));
    let status = unsafe {
        bitbox_securechip_sys::atecc_stretch_password(
            password.as_ptr().cast(),
            password_stretch_algo,
            stretched.as_mut_ptr(),
        )
    };
    if status == 0 {
        Ok(stretched)
    } else {
        Err(Error::from_status(status))
    }
}

pub fn kdf(msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
    let mut result = Box::new(Zeroizing::new([0u8; 32]));
    let status =
        unsafe { bitbox_securechip_sys::atecc_kdf(msg.as_ptr(), msg.len(), result.as_mut_ptr()) };
    if status == 0 {
        Ok(result)
    } else {
        Err(Error::from_status(status))
    }
}

#[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
pub fn u2f_counter_set(counter: u32) -> Result<(), ()> {
    match unsafe { bitbox_securechip_sys::atecc_u2f_counter_set(counter) } {
        true => Ok(()),
        false => Err(()),
    }
}

#[cfg(feature = "app-u2f")]
pub fn u2f_counter_inc() -> Result<u32, ()> {
    let mut counter = 0;
    match unsafe { bitbox_securechip_sys::atecc_u2f_counter_inc(&mut counter) } {
        true => Ok(counter),
        false => Err(()),
    }
}

pub fn model() -> Result<Model, ()> {
    let mut model = core::mem::MaybeUninit::uninit();
    match unsafe { bitbox_securechip_sys::atecc_model(model.as_mut_ptr()) } {
        true => Ok(unsafe { model.assume_init() }),
        false => Err(()),
    }
}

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
            BusError::Nack | BusError::Bus => Self::Status(ffi::ATCA_STATUS_ATCA_COMM_FAIL as i32),
        }
    }
}

const ADDRESS: u8 = 0x60;
const TIMEOUT: Error = Error::Status(ffi::ATCA_STATUS_ATCA_RX_TIMEOUT as i32);
const INVALID_RESPONSE: Error = Error::Status(ffi::ATCA_STATUS_ATCA_RX_FAIL as i32);
const NOT_INITIALIZED: Error = Error::Status(ffi::ATCA_STATUS_ATCA_NOT_INITIALIZED as i32);
const COUNTER_MAX: u32 = 2_097_151;
#[cfg(feature = "factory-setup")]
const COUNTER_USES: u32 = 730_500;

const SLOT_IO_PROTECTION: u16 = 0;
const SLOT_AUTH: u16 = 1;
const SLOT_ENCRYPTION: u16 = 2;
const SLOT_ROLLKEY: u16 = 3;
const SLOT_KDF: u16 = 4;
const SLOT_ATTESTATION: u16 = 5;
const SLOT_U2F: u16 = 9;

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

struct TempKey(Box<ffi::atca_temp_key>);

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

// ATCA_STATUS is an 8-bit enum on ARM and a 32-bit enum on the host.
#[allow(clippy::unnecessary_cast)]
fn sdk(status: ffi::ATCA_STATUS) -> Result<(), Error> {
    if status == ffi::ATCA_STATUS_ATCA_SUCCESS {
        Ok(())
    } else {
        Err(Error::Status(status as i32))
    }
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

    async fn execute(&mut self, packet: &mut Packet, response_len: usize) -> Result<(), Error> {
        assert!(response_len <= packet.0.data.len() - 3);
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
        // CryptoAuthLib reserves the byte before the packet count for the I2C word address.
        packet.0._reserved = 3;
        let len = usize::from(packet.0.txsize) + 1;
        assert!((8..=core::mem::size_of::<ffi::ATCAPacket>()).contains(&len));
        let request = unsafe {
            core::slice::from_raw_parts((&*packet.0 as *const ffi::ATCAPacket).cast(), len)
        };
        // A failed write is ambiguous: retrying could repeat a counter-consuming operation.
        self.transfer(Operation::Write(request)).await?;
        let len = (response_len + 3).max(4);
        Self::delay_ms(ffi::ATCA_POLLING_INIT_TIME_MSEC).await;
        let mut retries = ffi::ATCA_POLLING_MAX_TIME_MSEC / ffi::ATCA_POLLING_FREQUENCY_TIME_MSEC;
        loop {
            packet.0.data.zeroize();
            match self
                .transfer(Operation::Read(&mut packet.0.data[..len]))
                .await
            {
                Ok(()) => break,
                Err(BusError::Nack) if retries > 0 => {
                    retries -= 1;
                    Self::delay_ms(ffi::ATCA_POLLING_FREQUENCY_TIME_MSEC).await;
                }
                Err(BusError::Nack) => return Err(TIMEOUT),
                Err(err) => return Err(err.into()),
            }
        }
        let count = usize::from(packet.0.data[0]);
        let result = if count < 4 || count > len {
            Err(INVALID_RESPONSE)
        } else {
            sdk(unsafe { ffi::atCheckCrc(packet.0.data.as_ptr()) })
                .and_then(|()| sdk(unsafe { ffi::isATCAError(packet.0.data.as_mut_ptr()) }))
                .and(if count == len {
                    Ok(())
                } else {
                    Err(INVALID_RESPONSE)
                })
        };
        self.transfer(Operation::Write(&[2])).await?;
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
    ) -> Result<Packet, Error> {
        let mut packet = Packet::new(mode, param, data);
        let mut command = ffi::atca_command {
            dt: ffi::ATCADeviceType_ATECC608,
            ..Default::default()
        };
        sdk(unsafe { builder(&mut command, &mut *packet.0) })?;
        self.execute(&mut packet, len).await?;
        Ok(packet)
    }

    async fn read_config(&mut self) -> Result<[u8; 128], Error> {
        let mut config = [0; 128];
        for block in 0..4 {
            let packet = self
                .command(ffi::atRead, 0x80, (block * 8) as u16, &[], 32)
                .await?;
            config[block * 32..(block + 1) * 32].copy_from_slice(&packet.0.data[1..33]);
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
        let info = self.command(ffi::atInfo, 0, 0, &[], 4).await?;
        self.model = Some(if info.0.data[4] >= 3 {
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
        let packet = self.command(ffi::atRandom, 0, 0, &[], 32).await?;
        let mut result = Box::new(Zeroizing::new([0; 32]));
        result.copy_from_slice(&packet.0.data[1..33]);
        Ok(result)
    }

    async fn nonce(&mut self, input: &[u8; 20]) -> Result<TempKey, Error> {
        let packet = self.command(ffi::atNonce, 0, 0, input, 32).await?;
        let mut temp = TempKey::new();
        sdk(unsafe {
            ffi::atcah_nonce(&mut ffi::atca_nonce_in_out {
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
    async fn authorize(&mut self) -> Result<(), Error> {
        let serial = self.serial.ok_or(NOT_INITIALIZED)?;
        let mut temp = self.nonce(&[0; 20]).await?;
        let other = [0; 13];
        let mut input = Box::new(Zeroizing::new([0; 77]));
        sdk(unsafe {
            let key = load_key(self.keys.authentication);
            ffi::atcah_check_mac(&mut ffi::atca_check_mac_in_out {
                mode: 1,
                key_id: SLOT_AUTH,
                sn: serial.as_ptr(),
                client_resp: input[32..64].as_mut_ptr(),
                other_data: other.as_ptr(),
                slot_key: key.as_ptr(),
                temp_key: &mut *temp.0,
                ..Default::default()
            })
        })?;
        self.command(ffi::atCheckMAC, 1, SLOT_AUTH, input.as_slice(), 1)
            .await?;
        Ok(())
    }

    async fn kdf_slot(
        &mut self,
        slot: u16,
        msg: &[u8; 32],
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        self.authorize().await?;
        let mut input = Box::new(Zeroizing::new([0; 36]));
        // HKDF extract is HMAC with the slot key as salt and msg as input key material.
        // The input length is shifted by 24, not 25 as described in the data sheet.
        #[allow(
            clippy::unnecessary_cast,
            reason = "The C enum is u8 on ARM and u32 on the host"
        )]
        const DETAILS: [u8; 4] =
            ((ffi::BB_KDF_DETAILS_HKDF_MSG_LOC_INPUT as u32) | (32 << 24)).to_le_bytes();
        input[..4].copy_from_slice(&DETAILS);
        input[4..].copy_from_slice(msg);
        let mode = (ffi::BB_KDF_MODE_SOURCE_SLOT
            | ffi::BB_KDF_MODE_TARGET_OUTPUT_ENC
            | ffi::BB_KDF_MODE_ALG_HKDF) as u8;
        let mut packet = self
            .command(ffi::atKDF, mode, slot, input.as_slice(), 64)
            .await?;
        let (encrypted, nonce) = packet.0.data[1..65].split_at_mut(32);
        sdk(unsafe {
            let key = load_key(self.keys.io_protection);
            ffi::atcah_io_decrypt(&mut ffi::atca_io_decrypt_in_out {
                io_key: key.as_ptr(),
                out_nonce: nonce.as_ptr(),
                data: encrypted.as_mut_ptr(),
                data_size: 32,
            })
        })?;
        let mut result = Box::new(Zeroizing::new([0; 32]));
        result.copy_from_slice(&packet.0.data[1..33]);
        Ok(result)
    }

    pub async fn kdf(&mut self, msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        self.kdf_slot(SLOT_KDF, msg).await
    }

    pub async fn stretch_password(
        &mut self,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        validate_password(password, algo)?;
        let input = bitbox_core_utils::salt::hash_data(
            memory,
            password.as_bytes(),
            "keystore_seed_access_in",
        )
        .map_err(|_| Error::SecureChip(SecureChipError::SC_ERR_SALT))?;
        // Only the first KDF call may use RollKey because it increments the monotonic counter.
        let mut stretched = self.kdf_slot(SLOT_ROLLKEY, &input).await?;
        // The next two calls use the KDF slot, which does not increment the counter.
        for _ in 0..2 {
            stretched = self.kdf(&stretched).await?;
        }
        let salted = bitbox_core_utils::salt::hash_data(
            memory,
            password.as_bytes(),
            "keystore_seed_access_out",
        )
        .map_err(|_| Error::SecureChip(SecureChipError::SC_ERR_SALT))?;
        util::sha2::hmac_sha256_overwrite(salted.as_slice(), &mut stretched);
        Ok(stretched)
    }

    pub async fn attestation_sign(&mut self, challenge: &[u8; 32]) -> Result<[u8; 64], Error> {
        self.authorize().await?;
        self.random_once().await?;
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
                SLOT_ATTESTATION,
                &[],
                64,
            )
            .await?;
        Ok(packet.0.data[1..65].try_into().unwrap())
    }

    pub async fn gen_attestation_key(&mut self) -> Result<[u8; 64], Error> {
        self.authorize().await?;
        let packet = self
            .command(
                ffi::atGenKey,
                ffi::BB_GENKEY_MODE_PRIVATE as u8,
                SLOT_ATTESTATION,
                &[],
                64,
            )
            .await?;
        Ok(packet.0.data[1..65].try_into().unwrap())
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
    ) -> Result<TempKey, Error> {
        let contribution = self.mixed_random(random).await?;
        self.authorize().await?;
        let mut temp = self.nonce(contribution[..20].try_into().unwrap()).await?;
        let other = [0x15, 2, SLOT_ENCRYPTION as u8, 0];
        self.command(ffi::atecc_gendig, 2, SLOT_ENCRYPTION, &other, 1)
            .await?;
        let serial = self.serial.ok_or(NOT_INITIALIZED)?;
        sdk(unsafe {
            let key = load_key(self.keys.encryption);
            ffi::atcah_gen_dig(&mut ffi::atca_gen_dig_in_out {
                zone: 2,
                key_id: SLOT_ENCRYPTION,
                sn: serial.as_ptr(),
                stored_value: key.as_ptr(),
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
    ) -> Result<(), Error> {
        let mut temp = self.encryption_tempkey(random).await?;
        let serial = self.serial.ok_or(NOT_INITIALIZED)?;
        let mut input = Box::new(Zeroizing::new([0; 64]));
        let (encrypted, mac) = input.split_at_mut(32);
        sdk(unsafe {
            ffi::atcah_write_auth_mac(&mut ffi::atca_write_mac_in_out {
                zone: 0xc2,
                key_id: slot << 3,
                sn: serial.as_ptr(),
                input_data: data.as_ptr(),
                encrypted_data: encrypted.as_mut_ptr(),
                auth_mac: mac.as_mut_ptr(),
                temp_key: &mut *temp.0,
            })
        })?;
        self.command(ffi::atecc_write_enc, 0xc2, slot << 3, input.as_slice(), 1)
            .await?;
        Ok(())
    }

    async fn read_encrypted(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        slot: u16,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        let temp = self.encryption_tempkey(random).await?;
        let packet = self.command(ffi::atRead, 0x82, slot << 3, &[], 32).await?;
        let mut result = Box::new(Zeroizing::new([0; 32]));
        for (i, byte) in result.iter_mut().enumerate() {
            *byte = packet.0.data[i + 1] ^ temp.0.value[i];
        }
        Ok(result)
    }

    pub async fn reset_keys(&mut self, random: &mut impl bitbox_hal::Random) -> Result<(), Error> {
        self.authorize().await?;
        self.nonce(&[0; 20]).await?;
        self.command(ffi::atecc_derivekey, 0, SLOT_ROLLKEY, &[], 1)
            .await?;
        let key = self.mixed_random(random).await?;
        self.write_encrypted(random, SLOT_KDF, &key).await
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
        let expected = unsafe { &ffi::atecc_configuration };
        if config[87] == 0x55 {
            for offset in (16..128).step_by(4).filter(|offset| *offset != 84) {
                self.command(
                    ffi::atecc_write,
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
                        ffi::atecc_write,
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
                return Err(Error::SecureChip(SecureChipError::SC_ERR_CONFIG_MISMATCH));
            }
            self.command(ffi::atLock, 0x80, 0, &[], 1).await?;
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
                self.command(ffi::atecc_write, 0x82, slot << 3, key.as_slice(), 1)
                    .await?;
            }
            self.command(ffi::atLock, 0x81, 0, &[], 1).await?;
        }
        config = self.read_config().await?;
        for slot in [SLOT_IO_PROTECTION, SLOT_AUTH, SLOT_ENCRYPTION] {
            if config[88] & (1 << slot) != 0 {
                self.command(ffi::atLock, ((slot as u8) << 2) | 2, 0, &[], 1)
                    .await?;
            }
        }
        self.setup().await
    }

    pub async fn monotonic_increments_remaining(&mut self) -> Result<u32, Error> {
        let packet = self.command(ffi::atCounter, 0, 0, &[], 4).await?;
        let counter = u32::from_le_bytes(packet.0.data[1..5].try_into().unwrap());
        COUNTER_MAX.checked_sub(counter).ok_or(INVALID_RESPONSE)
    }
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
    let expected = unsafe { &ffi::atecc_configuration };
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
        let mut crc = [0; 2];
        unsafe {
            ffi::atCRC(bytes.len(), bytes.as_ptr(), crc.as_mut_ptr());
        }
        bytes.extend(crc);
        bytes
    }
    fn command(steps: &mut VecDeque<Step>) {
        steps.push_back(Step::Write(hex!("03071b00000024cd").to_vec(), Ok(())));
    }
    fn idle(steps: &mut VecDeque<Step>) {
        steps.push_back(Step::Write(alloc::vec![2], Ok(())));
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
        for _ in 0..=ffi::ATCA_POLLING_MAX_TIME_MSEC / ffi::ATCA_POLLING_FREQUENCY_TIME_MSEC {
            steps.push_back(Step::Read(alloc::vec![0; 35], Err(NACK)));
        }
        let mut driver = driver(steps);
        assert_eq!(driver.random_once().await, Err(TIMEOUT));
        assert!(driver.i2c.0.is_empty());
        assert!(driver.interrupted);
    }

    #[test]
    fn test_config_matches() {
        let config = unsafe { ffi::atecc_configuration };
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
