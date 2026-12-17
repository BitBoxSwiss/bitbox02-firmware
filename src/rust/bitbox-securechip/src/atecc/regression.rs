// SPDX-License-Identifier: Apache-2.0

use super::*;
use alloc::vec::Vec;
use embedded_hal_async::i2c::{ErrorType, NoAcknowledgeSource};
use hex_lit::hex;

struct Emulator {
    config: [u8; 128],
    response: Vec<u8>,
    commands: Vec<(u8, u8, u16)>,
    keys: [[u8; 32]; 3],
    temp: [u8; 32],
    authorized: bool,
    counter: u32,
    fail_kdf: bool,
    roll_key: [u8; 32],
    kdf_key: [u8; 32],
    fail_idle: Option<(u8, BusError, u32)>,
    sleeps: u32,
    u2f_block: [u8; 32],
    ignore_u2f_write: bool,
}
impl Emulator {
    fn new() -> Self {
        let mut config = CONFIGURATION;
        config[88] &= !7;
        Self {
            config,
            response: Vec::new(),
            commands: Vec::new(),
            keys: [[0xa0; 32], [0xa1; 32], [0xa2; 32]],
            temp: [0; 32],
            authorized: false,
            counter: 1_366_651,
            fail_kdf: false,
            roll_key: [0x33; 32],
            kdf_key: [0x44; 32],
            fail_idle: None,
            sleeps: 0,
            u2f_block: [0xab; 32],
            ignore_u2f_write: false,
        }
    }
    fn reply(&mut self, data: &[u8]) {
        self.response = alloc::vec![u8::try_from(data.len() + 3).unwrap()];
        self.response.extend_from_slice(data);
        self.response.extend(packet::crc(&self.response));
    }
    fn slot_digest(&self, key: &[u8; 32], params: &[u8], data: &[u8; 32]) -> [u8; 32] {
        let mut input = [0; 96];
        input[..32].copy_from_slice(key);
        input[32..36].copy_from_slice(params);
        input[36] = self.config[12];
        input[37..39].copy_from_slice(&self.config[..2]);
        input[64..].copy_from_slice(data);
        let mut digest = [0; 32];
        util::sha2::sha256(&input, &mut digest);
        digest
    }

    fn command(&mut self, bytes: &[u8]) {
        assert_eq!(bytes[0], 3);
        assert_eq!(usize::from(bytes[1]), bytes.len() - 1);
        let end = bytes.len() - 2;
        assert_eq!(packet::crc(&bytes[1..end]), bytes[end..]);
        let (opcode, mode) = (bytes[2], bytes[3]);
        let param = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
        let data = &bytes[6..end];
        self.commands.push((opcode, mode, param));
        match opcode {
            0x1b => {
                assert_eq!(bytes, hex!("03071b00000024cd"));
                self.reply(&[0x55; 32]);
            }
            0x1c => {
                assert!(self.authorized);
                assert_eq!(bytes, hex!("03071c000300054d"));
                self.roll_key = [0x77; 32];
                self.reply(&[0]);
            }
            0x15 => {
                assert!(self.authorized);
                assert_eq!(bytes, hex!("030b1502020015020200b12c"));
                self.temp = self.slot_digest(&self.keys[2], data, &self.temp);
                self.reply(&[0]);
            }
            0x02 if mode == 0x82 => {
                assert_eq!(bytes, hex!("0307028248000a44"));
                let encrypted: [u8; 32] =
                    core::array::from_fn(|i| self.u2f_block[i] ^ self.temp[i]);
                self.reply(&encrypted);
            }
            0x12 if mode == 0xc2 => {
                assert_eq!(data.len(), 64);
                let block = core::array::from_fn(|i| data[i] ^ self.temp[i]);
                assert_eq!(
                    data[32..],
                    self.slot_digest(&self.temp, &bytes[2..6], &block)
                );
                if param == 4 << 3 {
                    self.kdf_key = block;
                } else {
                    assert_eq!(param, 9 << 3);
                    if !self.ignore_u2f_write {
                        self.u2f_block = block;
                    }
                }
                self.reply(&[0]);
            }
            0x02 => {
                assert_eq!((mode, data.len()), (0x80, 0));
                assert!(matches!(param, 0 | 8 | 16 | 24));
                let offset = usize::from(param) * 4;
                let block: [u8; 32] = self.config[offset..offset + 32].try_into().unwrap();
                self.reply(&block);
            }
            0x30 => {
                assert_eq!(bytes, hex!("030730000000035d"));
                self.reply(&hex!("00006003"));
            }
            0x16 if mode == 0x43 => {
                assert!(self.authorized);
                assert_eq!(
                    bytes,
                    hex!(
                        "0327164300000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20fb78"
                    )
                );
                self.reply(&[0]);
            }
            0x40 => {
                assert!(self.authorized);
                assert_eq!(bytes, hex!("0307400405008947"));
                self.reply(&[0x44; 64]);
            }
            0x41 => {
                assert!(self.authorized);
                assert_eq!(bytes, hex!("030741a005007145"));
                self.reply(&[0x55; 64]);
            }
            0x16 => {
                assert_eq!((mode, param, data.len()), (0, 0, 20));
                let random: Vec<u8> = (0..32).collect();
                let mut input = random.clone();
                input.extend_from_slice(data);
                input.extend(hex!("160000"));
                util::sha2::sha256(&input, &mut self.temp);
                self.reply(&random);
            }
            0x28 => {
                assert_eq!((mode, param, data.len()), (1, 1, 77));
                assert_eq!(data[..32], [0; 32]);
                assert_eq!(data[64..], [0; 13]);
                let mut input = [0; 88];
                input[..32].copy_from_slice(&self.keys[1]);
                input[32..64].copy_from_slice(&self.temp);
                input[79] = self.config[12];
                input[84..86].copy_from_slice(&self.config[..2]);
                let mut mac = [0; 32];
                util::sha2::sha256(&input, &mut mac);
                self.authorized = data[32..64] == mac;
                self.reply(&[if self.authorized { 0 } else { 1 }]);
            }
            0x56 => {
                assert!(self.authorized);
                assert_eq!((mode, data.len()), (0x56, 36));
                assert_eq!(&data[..4], &hex!("02000020"));
                let mut result = [0; 64];
                let key = match param {
                    3 => {
                        self.counter += 1;
                        self.roll_key
                    }
                    4 => self.kdf_key,
                    _ => panic!("unexpected key slot"),
                };
                util::sha2::hmac_sha256(&key, &data[4..], (&mut result[..32]).try_into().unwrap());
                result[32..].fill(0x55);
                let mut key = Vec::from(self.keys[0]);
                key.extend_from_slice(&result[32..48]);
                let mut mask = [0; 32];
                util::sha2::sha256(&key, &mut mask);
                for (value, mask) in result[..32].iter_mut().zip(mask) {
                    *value ^= mask;
                }
                self.reply(&result);
            }
            0x24 => {
                assert_eq!(bytes, hex!("0307240000000cfd"));
                self.reply(&self.counter.to_le_bytes());
            }
            0x12 => {
                if mode == 0 {
                    assert_eq!(self.config[87], 0x55);
                    let offset = usize::from(param) * 4;
                    self.config[offset..offset + data.len()].copy_from_slice(data);
                } else {
                    assert_eq!(mode, 0x82);
                    assert_eq!(self.config[87], 0);
                    assert_eq!(self.config[86], 0x55);
                    self.keys[usize::from(param >> 3)].copy_from_slice(data);
                }
                self.reply(&[0]);
            }
            0x20 => {
                self.config[84 + usize::from(mode)] = param as u8;
                self.reply(&[0]);
            }
            0x17 => {
                match mode {
                    0x80 => self.config[87] = 0,
                    0x81 => self.config[86] = 0,
                    mode if mode & 3 == 2 => self.config[88] &= !(1 << (mode >> 2)),
                    _ => panic!("unexpected lock"),
                }
                self.reply(&[0]);
            }
            _ => panic!("unexpected opcode {opcode:x}"),
        }
    }
}
impl ErrorType for Emulator {
    type Error = ErrorKind;
}

impl I2c for Emulator {
    async fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), ErrorKind> {
        assert_eq!(address, 0x60);
        match operations {
            [Operation::Read(data)] => data.copy_from_slice(&self.response),
            [Operation::Write(data)] => match *data {
                [1] => {
                    self.sleeps += 1;
                    self.authorized = false;
                    self.temp.fill(0);
                }
                [2] => {
                    if let Some((opcode, error, remaining)) = &mut self.fail_idle
                        && self.commands.last().unwrap().0 == *opcode
                        && *remaining > 0
                    {
                        *remaining -= 1;
                        return match error {
                            BusError::Nack => {
                                Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address))
                            }
                            BusError::Bus => Err(ErrorKind::Bus),
                            BusError::Timeout => core::future::pending().await,
                        };
                    }
                }
                _ => {
                    self.command(data);
                    if data[2] == 0x56 && self.fail_kdf {
                        self.fail_kdf = false;
                        return Err(ErrorKind::Bus);
                    }
                }
            },
            _ => panic!("unexpected transaction"),
        }
        Ok(())
    }
}

fn driver() -> Atecc<Emulator, tests::TestTimer> {
    Atecc::new(
        Emulator::new(),
        |bus| bus.response = hex!("04113343").to_vec(),
        Keys {
            io_protection: |out| out.fill(0xa0),
            authentication: |out| out.fill(0xa1),
            encryption: |out| out.fill(0xa2),
        },
    )
}

#[async_test::test]
async fn test_attestation_sign() {
    let mut driver = driver();
    driver.setup().await.unwrap();
    assert_eq!(driver.gen_attestation_key().await.unwrap(), [0x44; 64]);
    let challenge = hex!("0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20");
    assert_eq!(
        driver.attestation_sign(&challenge).await.unwrap(),
        [0x55; 64]
    );
    assert!(
        driver
            .i2c
            .commands
            .ends_with(&[(0x1b, 0, 0), (0x16, 0x43, 0), (0x41, 0xa0, 5)])
    );
}

#[async_test::test]
async fn test_update_u2f_counter() {
    let mut driver = driver();
    let mut random = bitbox_platform_host::random::TestingRandom::new();
    driver.setup().await.unwrap();
    driver
        .u2f_counter_set(&mut random, 0x12345678)
        .await
        .unwrap();
    assert_eq!(&driver.i2c.u2f_block[..4], &hex!("78563412"));
    assert_eq!(
        driver.u2f_counter_inc(&mut random).await.unwrap(),
        0x12345679
    );
    assert_eq!(&driver.i2c.u2f_block[..4], &hex!("79563412"));
    driver.u2f_counter_set(&mut random, u32::MAX).await.unwrap();
    assert_eq!(driver.u2f_counter_inc(&mut random).await.unwrap(), 0);
    assert_eq!(&driver.i2c.u2f_block[4..], &[0xab; 28]);
}

#[async_test::test]
async fn test_update_u2f_counter_checks_readback() {
    let mut driver = driver();
    let mut random = bitbox_platform_host::random::TestingRandom::new();
    driver.setup().await.unwrap();
    driver.i2c.ignore_u2f_write = true;
    assert_eq!(
        driver.u2f_counter_set(&mut random, 42).await,
        Err(INVALID_RESPONSE)
    );
    assert_eq!(
        driver.u2f_counter_inc(&mut random).await,
        Err(INVALID_RESPONSE)
    );
}

#[async_test::test]
async fn test_init_new_password_idle_failure() {
    for opcode in [0x1c, 0x12, 0x56, 0x15, 0x16, 0x28] {
        for (error, failures, sleeps) in [
            (BusError::Nack, 1, 0),
            (BusError::Nack, IDLE_RETRIES + 1, 1),
            (BusError::Bus, 1, 1),
            (BusError::Timeout, 1, 1),
        ] {
            let mut driver = driver();
            let mut memory = bitbox_platform_host::memory::FakeMemory::new();
            memory.set_salt_root(&[0x42; 32]);
            let mut random = bitbox_platform_host::random::TestingRandom::new();
            let algo = PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V0;
            driver.setup().await.unwrap();
            driver.i2c.fail_idle = Some((opcode, error, failures));
            let before = driver.i2c.counter;
            let secret = driver
                .init_new_password(&mut random, &mut memory, "pw", algo)
                .await
                .unwrap();
            assert!(matches!(driver.i2c.fail_idle, Some((_, _, 0))));
            assert_eq!(driver.i2c.sleeps, sleeps);
            assert_eq!(driver.i2c.counter, before + 1);
            assert_ne!(driver.i2c.kdf_key, [0x44; 32]);
            for command in [(0x1c, 0, 3), (0x12, 0xc2, 4 << 3)] {
                assert_eq!(
                    driver
                        .i2c
                        .commands
                        .iter()
                        .filter(|cmd| **cmd == command)
                        .count(),
                    1
                );
            }
            assert_eq!(
                driver
                    .stretch_password(&mut memory, "pw", algo)
                    .await
                    .unwrap(),
                secret
            );
        }
    }
}

#[async_test::test]
async fn test_kdf_slot_retries_authorization_once() {
    let mut driver = driver();
    driver.setup().await.unwrap();
    let before = driver.i2c.counter;
    driver.i2c.fail_idle = Some((0x28, BusError::Bus, 2));
    assert_eq!(
        driver.kdf_slot(KdfSlot::RollKey, &[0; 32]).await,
        Err(COMMUNICATION_ERROR)
    );
    assert_eq!(driver.i2c.sleeps, 1);
    assert_eq!(driver.i2c.counter, before);

    driver.i2c.fail_idle = Some((0x28, BusError::Bus, 1));
    driver.kdf_slot(KdfSlot::RollKey, &[0; 32]).await.unwrap();
    assert_eq!(driver.i2c.counter, before + 1);
}

#[async_test::test]
async fn test_authorize_idle_failure_discards_tempkey() {
    let mut driver = driver();
    driver.setup().await.unwrap();
    driver.i2c.fail_idle = Some((0x16, BusError::Nack, IDLE_RETRIES + 1));
    assert_eq!(driver.authorize().await, Err(Error::from(BusError::Nack)));
    assert_eq!(driver.i2c.commands.last(), Some(&(0x16, 0, 0)));
    driver.authorize().await.unwrap();
    assert_eq!(driver.i2c.sleeps, 1);
}

#[async_test::test]
async fn test_stretch_password() {
    let mut driver = driver();
    let mut memory = bitbox_platform_host::memory::FakeMemory::new();
    memory.set_salt_root(&[0x42; 32]);
    driver.setup().await.unwrap();
    assert_eq!(driver.model().unwrap(), Model::ATECC_ATECC608B);
    let remaining = driver.monotonic_increments_remaining().await.unwrap();
    let result = driver
        .stretch_password(
            &mut memory,
            "pw",
            PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V0,
        )
        .await
        .unwrap();
    assert_eq!(
        result.as_slice(),
        hex!("4b5978d0e30debbf56c5fecda8e6c3374333bc4efc4e84b1a7a2651dc1c407f1")
    );
    assert_eq!(
        driver.monotonic_increments_remaining().await.unwrap(),
        remaining - 1
    );
    driver.kdf(&[0; 32]).await.unwrap();
    assert_eq!(
        driver.monotonic_increments_remaining().await.unwrap(),
        remaining - 1
    );
}

#[async_test::test]
async fn test_authorize_wrong_key() {
    let mut driver = driver();
    driver.setup().await.unwrap();
    driver.keys.authentication = |out| out.fill(0);
    assert!(driver.kdf(&[0; 32]).await.is_err());
    assert!(
        !driver
            .i2c
            .commands
            .iter()
            .any(|(opcode, _, _)| *opcode == 0x56)
    );
}

#[async_test::test]
async fn test_setup_lock_checks() {
    for (offset, mask, error) in [
        (87, 0x55, SecureChipError::SC_ATECC_ERR_ZONE_UNLOCKED_CONFIG),
        (86, 0x55, SecureChipError::SC_ATECC_ERR_ZONE_UNLOCKED_DATA),
        (88, 1, SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_IO),
        (88, 2, SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_AUTH),
        (88, 4, SecureChipError::SC_ATECC_ERR_SLOT_UNLOCKED_ENC),
    ] {
        let mut driver = driver();
        driver.i2c.config[offset] |= mask;
        assert_eq!(driver.setup().await, Err(Error::SecureChip(error)));
        assert!(driver.model().is_err());
    }
}

#[cfg(feature = "factory-setup")]
#[async_test::test]
async fn test_provision() {
    let mut driver = driver();
    driver.i2c.keys = [[0; 32]; 3];
    driver.i2c.config[16..].fill(0);
    driver.i2c.config[86..88].fill(0x55);
    driver.i2c.config[88..90].fill(0xff);
    driver.provision().await.unwrap();
    assert_eq!(driver.i2c.keys, [[0xa0; 32], [0xa1; 32], [0xa2; 32]]);
    assert_eq!(&driver.i2c.config[52..60], &hex!("0000001fa6d3a6d3"));
    let locks: Vec<_> = driver
        .i2c
        .commands
        .iter()
        .filter(|(opcode, _, _)| *opcode == 0x17)
        .map(|(_, mode, _)| *mode)
        .collect();
    assert_eq!(locks, [0x80, 0x81, 2, 6, 10]);
    driver.i2c.commands.clear();
    driver.provision().await.unwrap();
    assert!(
        !driver
            .i2c
            .commands
            .iter()
            .any(|(opcode, _, _)| [0x12, 0x17, 0x20].contains(opcode))
    );
}

#[async_test::test]
async fn test_stretch_password_ambiguous_write_not_replayed() {
    let mut driver = driver();
    let mut memory = bitbox_platform_host::memory::FakeMemory::new();
    memory.set_salt_root(&[0x42; 32]);
    driver.setup().await.unwrap();
    let before = driver.i2c.counter;
    driver.i2c.fail_kdf = true;
    assert!(
        driver
            .stretch_password(
                &mut memory,
                "pw",
                PasswordStretchAlgo::SECURECHIP_PASSWORD_STRETCH_ALGO_V0
            )
            .await
            .is_err()
    );
    assert_eq!(driver.i2c.counter, before + 1);
    driver.kdf(&[0; 32]).await.unwrap();
    assert_eq!(driver.i2c.counter, before + 1);
    assert_eq!(
        driver
            .i2c
            .commands
            .iter()
            .filter(|(opcode, _, slot)| *opcode == 0x56 && *slot == 3)
            .count(),
        1
    );
}
