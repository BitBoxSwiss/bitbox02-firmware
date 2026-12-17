// SPDX-License-Identifier: Apache-2.0

//! Driver for the Nordic nPM1300 power-management IC.

#![no_std]

use embedded_hal::i2c::I2c;

const I2C_ADDRESS: u8 = 0x6b;

// MAIN bank address (first byte of the register address).
const MAIN: u8 = 0x00;

// Register offsets within the MAIN bank (second byte).
const EVENTSVBUSIN0CLR: u8 = 0x17;
const INTENEVENTSVBUSIN0SET: u8 = 0x18;
const EVENTSVBUSIN1CLR: u8 = 0x1b;
const INTENEVENTSVBUSIN1SET: u8 = 0x1c;

// Bitmasks for enabling interrupts and clearing events in VBUSIN groups 0 and 1.
const EVENTVBUSDETECTED: u8 = 1 << 0;
const EVENTCC1STATECHANGE: u8 = 1 << 4;
const EVENTCC2STATECHANGE: u8 = 1 << 5;
const CC_STATE_CHANGES: u8 = EVENTCC1STATECHANGE | EVENTCC2STATECHANGE;

// VBUSIN bank address (first byte of the register address).
const VBUSIN: u8 = 0x02;

// Register offsets within the VBUSIN bank (second byte).
const TASKUPDATEILIMSW: u8 = 0x00;
const VBUSINILIM0: u8 = 0x01;
const USBCDETECTSTATUS: u8 = 0x05;
const VBUSINSTATUS: u8 = 0x07;

// Bit 0 mask for the value read from VBUSINSTATUS.
const VBUSINPRESENT: u8 = 1;

// BCHARGER bank address (first byte of the register address).
const BCHARGER: u8 = 0x03;

// Register offsets within the BCHARGER bank (second byte).
const BCHGENABLESET: u8 = 0x04;
const BCHGENABLECLR: u8 = 0x05;
const BCHGISETMSB: u8 = 0x08;
const BCHGISETLSB: u8 = 0x09;
const BCHGVTERM: u8 = 0x0c;

// GPIOS bank address (first byte of the register address).
const GPIOS: u8 = 0x06;

// Register offsets for GPIO0. Add the pin number for GPIO1 through GPIO4.
const GPIOMODE: u8 = 0x00;
const GPIOPUEN: u8 = 0x0a;
const GPIOPDEN: u8 = 0x0f;

// GPIOMODE value for the shared interrupt output.
const GPOIRQ: u8 = 5;

#[repr(u8)]
pub enum GpioPin {
    Gpio0 = 0,
    Gpio1 = 1,
    Gpio2 = 2,
    Gpio3 = 3,
    Gpio4 = 4,
}

#[derive(Debug, PartialEq, Eq)]
pub enum UsbCurrentAdvertisement {
    Disconnected,
    Unknown,
    DefaultUsb,
    Ma1500,
    Ma3000,
}

#[repr(u8)]
pub enum UsbInputLimit {
    Ma100 = 1,
    Ma1500 = 15,
}

#[repr(u16)]
pub enum ChargeCurrent {
    Ma240 = 240,
}

#[repr(u8)]
pub enum TerminationVoltage {
    Mv4200 = 8,
}

// Send the VBUSIN bank and offset, then read one byte.
fn read_vbus_register<I: I2c>(i2c: &mut I, offset: u8) -> Result<u8, I::Error> {
    let mut value = [0];
    i2c.write_read(I2C_ADDRESS, &[VBUSIN, offset], &mut value)?;
    Ok(value[0])
}

/// Check for VBUS before decoding the offer from the CC pins.
pub fn usb_current_advertisement<I: I2c>(i2c: &mut I) -> Result<UsbCurrentAdvertisement, I::Error> {
    if read_vbus_register(i2c, VBUSINSTATUS)? & VBUSINPRESENT == 0 {
        return Ok(UsbCurrentAdvertisement::Disconnected);
    }
    let status = read_vbus_register(i2c, USBCDETECTSTATUS)?;
    let cc1 = status & 0b11;
    let cc2 = (status >> 2) & 0b11;
    // Plug orientation determines which single CC pin carries the advertisement.
    Ok(match (cc1, cc2) {
        (1, 0) | (0, 1) => UsbCurrentAdvertisement::DefaultUsb,
        (2, 0) | (0, 2) => UsbCurrentAdvertisement::Ma1500,
        (3, 0) | (0, 3) => UsbCurrentAdvertisement::Ma3000,
        _ => UsbCurrentAdvertisement::Unknown,
    })
}

/// Write the limit code, then trigger the task that applies it.
pub fn set_usb_input_limit<I: I2c>(i2c: &mut I, limit: UsbInputLimit) -> Result<(), I::Error> {
    i2c.write(I2C_ADDRESS, &[VBUSIN, VBUSINILIM0, limit as u8])?;
    i2c.write(I2C_ADDRESS, &[VBUSIN, TASKUPDATEILIMSW, 1])
}

pub fn configure_interrupt_output<I: I2c>(i2c: &mut I, pin: GpioPin) -> Result<(), I::Error> {
    let pin = pin as u8;
    i2c.write(I2C_ADDRESS, &[GPIOS, GPIOPUEN + pin, 0])?;
    i2c.write(I2C_ADDRESS, &[GPIOS, GPIOPDEN + pin, 0])?;
    i2c.write(I2C_ADDRESS, &[GPIOS, GPIOMODE + pin, GPOIRQ])
}

pub fn enable_usb_interrupts<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    i2c.write(
        I2C_ADDRESS,
        &[MAIN, INTENEVENTSVBUSIN0SET, EVENTVBUSDETECTED],
    )?;
    i2c.write(
        I2C_ADDRESS,
        &[MAIN, INTENEVENTSVBUSIN1SET, CC_STATE_CHANGES],
    )
}

pub fn clear_usb_events<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    i2c.write(I2C_ADDRESS, &[MAIN, EVENTSVBUSIN0CLR, EVENTVBUSDETECTED])?;
    i2c.write(I2C_ADDRESS, &[MAIN, EVENTSVBUSIN1CLR, CC_STATE_CHANGES])
}

pub fn enable_charging<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    i2c.write(I2C_ADDRESS, &[BCHARGER, BCHGENABLESET, 1])
}

pub fn disable_charging<I: I2c>(i2c: &mut I) -> Result<(), I::Error> {
    i2c.write(I2C_ADDRESS, &[BCHARGER, BCHGENABLECLR, 1])
}

/// Disable charging before changing the limits. Charging stays disabled.
pub fn configure_charger<I: I2c>(
    i2c: &mut I,
    current: ChargeCurrent,
    voltage: TerminationVoltage,
) -> Result<(), I::Error> {
    disable_charging(i2c)?;
    // The 9-bit current code uses 2 mA steps; bit 0 has its own register.
    let code = current as u16 / 2;
    i2c.write(I2C_ADDRESS, &[BCHARGER, BCHGISETMSB, (code >> 1) as u8])?;
    i2c.write(I2C_ADDRESS, &[BCHARGER, BCHGISETLSB, (code & 1) as u8])?;
    i2c.write(I2C_ADDRESS, &[BCHARGER, BCHGVTERM, voltage as u8])
}
