// SPDX-License-Identifier: Apache-2.0

use super::*;
use alloc::vec::Vec;
use embedded_hal_async::i2c::ErrorType;
use hex_lit::hex;

struct Emulator {
    config: [u8; 128],
    response: Vec<u8>,
    commands: Vec<(u8, u8, u16)>,
    counter: u32,
}
impl Emulator {
    fn new() -> Self {
        let mut config = unsafe { ffi::atecc_configuration };
        config[88] &= !7;
        Self {
            config,
            response: Vec::new(),
            commands: Vec::new(),
            counter: 1_366_651,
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
                [1] | [2] => (),
                _ => {
                    self.command(data);
                }
            },
            _ => panic!("unexpected transaction"),
        }
        Ok(())
    }
}

fn driver() -> Atecc<Emulator, tests::TestTimer> {
    Atecc::new(Emulator::new(), |bus| {
        bus.response = hex!("04113343").to_vec()
    })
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
