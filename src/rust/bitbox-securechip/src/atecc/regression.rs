// SPDX-License-Identifier: Apache-2.0

use super::*;
use alloc::vec::Vec;
use embedded_hal_async::i2c::ErrorType;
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
}
impl Emulator {
    fn new() -> Self {
        let mut config = unsafe { ffi::atecc_configuration };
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
        }
    }
    fn reply(&mut self, data: &[u8]) {
        self.response = alloc::vec![u8::try_from(data.len() + 3).unwrap()];
        self.response.extend_from_slice(data);
        let mut crc = [0; 2];
        unsafe {
            ffi::atCRC(
                self.response.len(),
                self.response.as_ptr(),
                crc.as_mut_ptr(),
            )
        };
        self.response.extend(crc);
    }
    fn command(&mut self, bytes: &[u8]) {
        assert_eq!(bytes[0], 3);
        assert_eq!(usize::from(bytes[1]), bytes.len() - 1);
        assert_eq!(
            unsafe { ffi::atCheckCrc(bytes[1..].as_ptr()) },
            ffi::ATCA_STATUS_ATCA_SUCCESS
        );
        let (opcode, mode) = (bytes[2], bytes[3]);
        let param = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
        let data = &bytes[6..bytes.len() - 2];
        self.commands.push((opcode, mode, param));
        match opcode {
            0x1b => self.reply(&[0x55; 32]),
            0x02 => {
                assert_eq!(mode, 0x80);
                let offset = usize::from(param) * 4;
                let block: [u8; 32] = self.config[offset..offset + 32].try_into().unwrap();
                self.reply(&block);
            }
            0x30 => self.reply(&hex!("00006003")),
            0x16 => {
                assert_eq!((mode, param), (0, 0));
                let random: Vec<u8> = (0..32).collect();
                let mut input = random.clone();
                input.extend_from_slice(data);
                input.extend(hex!("160000"));
                util::sha2::sha256(&input, &mut self.temp);
                self.reply(&random);
            }
            0x28 => {
                assert_eq!((mode, param, data.len()), (1, 1, 77));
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
                assert_eq!(mode, 0x56);
                assert_eq!(&data[..4], &hex!("02000020"));
                let mut result = [0; 64];
                let key = match param {
                    3 => {
                        self.counter += 1;
                        [0x33; 32]
                    }
                    4 => [0x44; 32],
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
                assert_eq!((mode, param), (0, 0));
                self.reply(&self.counter.to_le_bytes());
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
                [1] => self.authorized = false,
                [2] => (),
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
