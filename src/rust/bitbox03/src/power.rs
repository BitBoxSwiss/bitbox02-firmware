// SPDX-License-Identifier: Apache-2.0

//! BitBox03 charging and USB input-current policy.

use bitbox_npm1300::{
    ChargeCurrent, GpioPin, TerminationVoltage, UsbCurrentAdvertisement, UsbInputLimit,
};
use embedded_hal::i2c::I2c;

/// Standard charge settings for the 1200 mAh CS-NK5CHL pack.
pub fn configure_battery_charging<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    bitbox_npm1300::configure_charger(i2c, ChargeCurrent::Ma240, TerminationVoltage::Mv4200)
}

pub fn init_charger<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    configure_battery_charging(i2c)?;
    bitbox_npm1300::configure_interrupt_output(i2c, GpioPin::Gpio1)?;
    bitbox_npm1300::clear_usb_events(i2c)?;
    bitbox_npm1300::enable_usb_interrupts(i2c)?;
    update_usb_input_limit(i2c)?;
    // Test-board R5 fixes the NTC reading. Bench use assumes the pack stays at room
    // temperature (15–25 °C) throughout charging; the CS-NK5CHL permits charging at 0–45 °C.
    bitbox_npm1300::enable_charging(i2c)
}

pub fn handle_power_event<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    // Clear first so a change during the status read can raise another interrupt.
    bitbox_npm1300::clear_usb_events(i2c)?;
    update_usb_input_limit(i2c)
}

pub fn update_usb_input_limit<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    let limit = match bitbox_npm1300::usb_current_advertisement(i2c)? {
        UsbCurrentAdvertisement::Disconnected => return Ok(()),
        UsbCurrentAdvertisement::Unknown | UsbCurrentAdvertisement::DefaultUsb => {
            UsbInputLimit::Ma100
        }
        UsbCurrentAdvertisement::Ma1500 | UsbCurrentAdvertisement::Ma3000 => UsbInputLimit::Ma1500,
    };
    let limit_ma = match limit {
        UsbInputLimit::Ma100 => 100,
        UsbInputLimit::Ma1500 => 1500,
    };
    bitbox_npm1300::set_usb_input_limit(i2c, limit)?;
    log::info!("USB input current limit set to {limit_ma} mA");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        configure_battery_charging, handle_power_event, init_charger, update_usb_input_limit,
    };
    use alloc::vec::Vec;
    use bitbox_npm1300::{GpioPin, configure_interrupt_output};
    use embedded_hal::i2c::{ErrorKind, ErrorType, I2c, Operation};

    #[derive(Default)]
    struct FakeBus {
        vbus_status: u8,
        cc_status: u8,
        writes: Vec<[u8; 3]>,
        fail_write: Option<[u8; 2]>,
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
                    if self.fail_write.is_some_and(|reg| bytes.starts_with(&reg)) {
                        return Err(ErrorKind::Bus);
                    }
                }
                _ => panic!("unexpected nPM1300 transaction"),
            }
            Ok(())
        }
    }

    #[test]
    fn test_configure_interrupt_output() {
        use GpioPin::*;

        for (pin, pull_up, pull_down, mode) in [
            (Gpio0, 0x0a, 0x0f, 0x00),
            (Gpio1, 0x0b, 0x10, 0x01),
            (Gpio2, 0x0c, 0x11, 0x02),
            (Gpio3, 0x0d, 0x12, 0x03),
            (Gpio4, 0x0e, 0x13, 0x04),
        ] {
            let mut bus = FakeBus::default();
            configure_interrupt_output(&mut bus, pin).unwrap();
            assert_eq!(
                bus.writes,
                [[6, pull_up, 0], [6, pull_down, 0], [6, mode, 5]]
            );
        }
    }

    #[test]
    fn test_enable_usb_interrupts() {
        let mut bus = FakeBus::default();
        bitbox_npm1300::enable_usb_interrupts(&mut bus).unwrap();
        assert_eq!(bus.writes, [[0, 0x18, 0x01], [0, 0x1c, 0x30]]);
    }

    #[test]
    fn test_clear_usb_events() {
        let mut bus = FakeBus::default();
        bitbox_npm1300::clear_usb_events(&mut bus).unwrap();
        assert_eq!(bus.writes, [[0, 0x17, 0x01], [0, 0x1b, 0x30]]);
    }

    #[test]
    fn test_handle_power_event() {
        let mut bus = FakeBus {
            vbus_status: 1,
            ..Default::default()
        };
        // VBUS can arrive before the CC advertisement is available.
        handle_power_event(&mut bus).unwrap();
        assert_eq!(
            bus.writes,
            [[0, 0x17, 1], [0, 0x1b, 0x30], [2, 1, 1], [2, 0, 1]]
        );

        bus.writes.clear();
        bus.cc_status = 0x0c; // 3 A on CC2.
        handle_power_event(&mut bus).unwrap();
        assert_eq!(
            bus.writes,
            [[0, 0x17, 1], [0, 0x1b, 0x30], [2, 1, 15], [2, 0, 1]]
        );
    }

    #[test]
    fn test_handle_power_event_clear_error() {
        let mut bus = FakeBus {
            vbus_status: 1,
            fail_write: Some([0, 0x1b]),
            ..Default::default()
        };
        assert_eq!(handle_power_event(&mut bus), Err(ErrorKind::Bus));
        assert_eq!(bus.writes, [[0, 0x17, 1], [0, 0x1b, 0x30]]);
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
            fail_write: Some([0x02, 0x01]),
            ..Default::default()
        };
        assert_eq!(update_usb_input_limit(&mut bus), Err(ErrorKind::Bus));
        assert_eq!(bus.writes, [[0x02, 0x01, 1]]);
    }

    #[test]
    fn test_configure_battery_charging() {
        let mut bus = FakeBus::default();
        configure_battery_charging(&mut bus).unwrap();
        assert_eq!(bus.writes, [[3, 5, 1], [3, 8, 60], [3, 9, 0], [3, 12, 8]]);
    }

    #[test]
    fn test_init_charger_disable_error() {
        let mut bus = FakeBus {
            fail_write: Some([3, 5]),
            ..Default::default()
        };
        assert_eq!(init_charger(&mut bus), Err(ErrorKind::Bus));
        assert_eq!(bus.writes, [[3, 5, 1]]);
    }

    #[test]
    fn test_init_charger() {
        let mut bus = FakeBus {
            vbus_status: 1,
            cc_status: 2, // CC1 advertises 1.5 A.
            ..Default::default()
        };
        init_charger(&mut bus).unwrap();
        assert_eq!(
            bus.writes,
            [
                [3, 5, 1],
                [3, 8, 60],
                [3, 9, 0],
                [3, 12, 8],
                [6, 0x0b, 0],
                [6, 0x10, 0],
                [6, 0x01, 5],
                [0, 0x17, 1],
                [0, 0x1b, 0x30],
                [0, 0x18, 1],
                [0, 0x1c, 0x30],
                [2, 1, 15],
                [2, 0, 1],
                [3, 4, 1]
            ]
        );
    }
}
