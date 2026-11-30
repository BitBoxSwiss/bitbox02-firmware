// SPDX-License-Identifier: Apache-2.0

//! BitBox03 charging and USB input-current policy.

use bitbox_npm1300::{UsbCurrentAdvertisement, UsbInputLimit};
use embedded_hal::i2c::I2c;

pub fn update_usb_input_limit<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    let limit = match bitbox_npm1300::usb_current_advertisement(i2c)? {
        UsbCurrentAdvertisement::Disconnected => return Ok(()),
        UsbCurrentAdvertisement::Unknown | UsbCurrentAdvertisement::DefaultUsb => {
            UsbInputLimit::Ma100
        }
        UsbCurrentAdvertisement::Ma1500 | UsbCurrentAdvertisement::Ma3000 => UsbInputLimit::Ma1500,
    };
    bitbox_npm1300::set_usb_input_limit(i2c, limit)
}

#[cfg(test)]
mod tests {
    use super::update_usb_input_limit;
    use alloc::vec::Vec;
    use embedded_hal::i2c::{ErrorKind, ErrorType, I2c, Operation};

    #[derive(Default)]
    struct FakeBus {
        vbus_status: u8,
        cc_status: u8,
        writes: Vec<[u8; 3]>,
        fail_limit_write: bool,
    }

    impl ErrorType for FakeBus {
        type Error = ErrorKind;
    }

    impl I2c for FakeBus {
        fn transaction(&mut self, address: u8, ops: &mut [Operation<'_>]) -> Result<(), ErrorKind> {
            assert_eq!(address, 0x6b);
            match ops {
                [Operation::Write([0x02, 0x07]), Operation::Read([byte])] => {
                    *byte = self.vbus_status
                }
                [Operation::Write([0x02, 0x05]), Operation::Read([byte])] => *byte = self.cc_status,
                [Operation::Write(bytes)] => {
                    self.writes.push((*bytes).try_into().unwrap());
                    if self.fail_limit_write && bytes.starts_with(&[0x02, 0x01]) {
                        return Err(ErrorKind::Bus);
                    }
                }
                _ => panic!("unexpected nPM1300 transaction"),
            }
            Ok(())
        }
    }

    #[test]
    fn test_update_usb_input_limit() {
        use bitbox_npm1300::UsbCurrentAdvertisement::*;

        for (vbus_status, cc_status, advertisement, limit) in [
            (0x20, 0x03, Disconnected, None), // VBUS absent despite a 3 A CC reading.
            (0x21, 0x01, DefaultUsb, Some(1)), // Default USB on CC1.
            (0x21, 0x04, DefaultUsb, Some(1)), // Default USB on CC2.
            (0x21, 0x00, Unknown, Some(1)),   // Neither pin advertises.
            (0x21, 0x0a, Unknown, Some(1)),   // Both pins active.
            (0x21, 0x02, Ma1500, Some(15)),   // 1.5 A on CC1.
            (0x21, 0x08, Ma1500, Some(15)),   // 1.5 A on CC2.
            (0x21, 0x03, Ma3000, Some(15)),   // 3 A on CC1.
            (0x21, 0x0c, Ma3000, Some(15)),   // 3 A on CC2.
        ] {
            let mut bus = FakeBus {
                vbus_status,
                cc_status,
                ..Default::default()
            };
            assert_eq!(
                bitbox_npm1300::usb_current_advertisement(&mut bus).unwrap(),
                advertisement
            );
            update_usb_input_limit(&mut bus).unwrap();
            match limit {
                Some(code) => assert_eq!(bus.writes, [[0x02, 0x01, code], [0x02, 0x00, 1]]),
                None => assert!(bus.writes.is_empty()),
            }
        }
    }

    #[test]
    fn test_update_usb_input_limit_write_error() {
        let mut bus = FakeBus {
            vbus_status: 1,
            fail_limit_write: true,
            ..Default::default()
        };
        assert_eq!(update_usb_input_limit(&mut bus), Err(ErrorKind::Bus));
        assert_eq!(bus.writes, [[0x02, 0x01, 1]]);
    }
}
