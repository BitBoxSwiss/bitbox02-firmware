// SPDX-License-Identifier: Apache-2.0

use super::*;
use alloc::vec::Vec;
use embedded_hal::i2c::{ErrorType, Operation};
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
        let mut config = unsafe { *ffi::bb_async_atecc_configuration().cast::<[u8; 128]>() };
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
            0x02 => {
                assert_eq!(mode, 0x80);
                let offset = usize::from(param) * 4;
                self.reply(&self.config[offset..offset + 32].to_vec());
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
        assert_eq!(address, ADDRESS);
        assert_eq!(operations.len(), 1);
        match &mut operations[0] {
            Operation::Write(data) if *data == [1] => {
                self.authorized = false;
            }
            Operation::Write(data) if *data == [2] => (),
            Operation::Write(data) => {
                self.command(data);
                if data[2] == 0x56 && self.fail_kdf {
                    self.fail_kdf = false;
                    return Err(ErrorKind::Bus);
                }
            }
            Operation::Read(data) => {
                assert_eq!(data.len(), self.response.len());
                data.copy_from_slice(&self.response);
            }
        }
        Ok(())
    }
}
impl crate::asynch::Bus for Emulator {
    async fn wake(&mut self) -> Result<(), ErrorKind> {
        self.response = hex!("04113343").to_vec();
        Ok(())
    }
    fn set_bitrate(&mut self, _: u16) {
        unreachable!()
    }
}
struct Delay;
impl DelayNs for Delay {
    async fn delay_ns(&mut self, _: u32) {
        embassy_futures::yield_now().await;
    }
}
fn driver() -> Atecc<Emulator, Delay> {
    Atecc::new(
        Emulator::new(),
        Delay,
        Keys {
            io_protection: Box::new(Zeroizing::new([0xa0; 32])),
            authentication: Box::new(Zeroizing::new([0xa1; 32])),
            encryption: Box::new(Zeroizing::new([0xa2; 32])),
        },
    )
}

#[async_test::test]
async fn test_stretch_password() {
    let mut driver = driver();
    let mut memory = bitbox_platform_host::memory::FakeMemory::new();
    memory.set_salt_root(&[0x42; 32]);
    driver.setup().await.unwrap();
    assert_eq!(driver.model().unwrap(), crate::asynch::Model::Atecc608B);
    let remaining = driver.monotonic_increments_remaining().await.unwrap();
    let result = driver
        .stretch_password(&mut memory, "pw", crate::asynch::PasswordStretchAlgo::V0)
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
    driver.keys.authentication.fill(0);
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
        (
            87,
            0x55,
            crate::asynch::SecureChipError::AteccZoneUnlockedConfig,
        ),
        (
            86,
            0x55,
            crate::asynch::SecureChipError::AteccZoneUnlockedData,
        ),
        (88, 1, crate::asynch::SecureChipError::AteccSlotUnlockedIo),
        (88, 2, crate::asynch::SecureChipError::AteccSlotUnlockedAuth),
        (88, 4, crate::asynch::SecureChipError::AteccSlotUnlockedEnc),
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
            .stretch_password(&mut memory, "pw", crate::asynch::PasswordStretchAlgo::V0)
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
