// SPDX-License-Identifier: Apache-2.0

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod driver;
pub use driver::Driver;
pub mod atecc;
pub mod optiga;

pub use bitbox_hal::memory::PasswordStretchAlgo;
pub use bitbox_hal::securechip::{Error, Model, SecureChipError};
pub use bitbox_time::Clock;

#[allow(async_fn_in_trait)]
pub trait Bus: embedded_hal_async::i2c::I2c {
    async fn wake(&mut self) -> Result<(), Self::Error>;
    fn set_bitrate(&mut self, khz: u16);
}

#[derive(Debug, PartialEq, Eq)]
pub enum TransportError<E> {
    SecureChip(SecureChipError),
    I2c(E),
    Sdk(u32),
    InvalidResponse,
    Timeout,
    NotInitialized,
    ConfigMismatch,
    Memory,
    InvalidPasswordStretchAlgo,
}

impl<E> From<TransportError<E>> for Error {
    fn from(error: TransportError<E>) -> Self {
        match error {
            TransportError::SecureChip(error) => Self::SecureChip(error),
            TransportError::Sdk(status) => error_from_status(status as i32),
            TransportError::ConfigMismatch => Self::SecureChip(SecureChipError::ConfigMismatch),
            TransportError::Memory => Self::SecureChip(SecureChipError::Memory),
            TransportError::InvalidPasswordStretchAlgo => {
                Self::SecureChip(SecureChipError::InvalidPasswordStretchAlgo)
            }
            TransportError::NotInitialized => Self::SecureChip(SecureChipError::Ifs),
            TransportError::I2c(_) | TransportError::InvalidResponse | TransportError::Timeout => {
                Self::Status(0xf0)
            }
        }
    }
}

// Keep in sync with securechip.h's securechip_error_t.
const SECURECHIP_ERRORS: [SecureChipError; 17] = [
    // Errors common to any securechip implementation
    SecureChipError::Ifs,
    SecureChipError::InvalidArgs,
    SecureChipError::ConfigMismatch,
    SecureChipError::Salt,
    SecureChipError::IncorrectPassword,
    SecureChipError::InvalidPasswordStretchAlgo,
    SecureChipError::Memory,
    // Errors specific to the ATECC
    SecureChipError::AteccZoneUnlockedConfig,
    SecureChipError::AteccZoneUnlockedData,
    SecureChipError::AteccSlotUnlockedIo,
    SecureChipError::AteccSlotUnlockedAuth,
    SecureChipError::AteccSlotUnlockedEnc,
    SecureChipError::AteccResetKeys,
    // Errors specific to the Optiga
    SecureChipError::OptigaCreate,
    SecureChipError::OptigaUnexpectedMetadata,
    SecureChipError::OptigaPal,
    SecureChipError::OptigaUnexpectedLen,
];

fn securechip_error_from_status(status: i32) -> Option<SecureChipError> {
    SECURECHIP_ERRORS
        .iter()
        .copied()
        .find(|err| *err as i32 == status)
}

pub(crate) fn error_from_status(status: i32) -> Error {
    securechip_error_from_status(status)
        .map(Error::SecureChip)
        .unwrap_or(Error::Status(status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_from_status() {
        let cases = [
            SecureChipError::Ifs,
            SecureChipError::InvalidArgs,
            SecureChipError::ConfigMismatch,
            SecureChipError::Salt,
            SecureChipError::IncorrectPassword,
            SecureChipError::InvalidPasswordStretchAlgo,
            SecureChipError::Memory,
            SecureChipError::AteccZoneUnlockedConfig,
            SecureChipError::AteccZoneUnlockedData,
            SecureChipError::AteccSlotUnlockedIo,
            SecureChipError::AteccSlotUnlockedAuth,
            SecureChipError::AteccSlotUnlockedEnc,
            SecureChipError::AteccResetKeys,
            SecureChipError::OptigaCreate,
            SecureChipError::OptigaUnexpectedMetadata,
            SecureChipError::OptigaPal,
            SecureChipError::OptigaUnexpectedLen,
        ];

        for error in cases {
            assert_eq!(
                crate::error_from_status(error as i32),
                Error::SecureChip(error),
            );
        }

        assert_eq!(crate::error_from_status(7), Error::Status(7));
        assert_eq!(crate::error_from_status(-9999), Error::Status(-9999));
    }
}

#[cfg(test)]
impl<I: embedded_hal_async::i2c::I2c> Bus
    for embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice<
        '_,
        embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
        I,
    >
{
    async fn wake(&mut self) -> Result<(), Self::Error> {
        embedded_hal_async::i2c::I2c::write(self, 0, &[0]).await
    }
    fn set_bitrate(&mut self, _: u16) {}
}
