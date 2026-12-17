// SPDX-License-Identifier: Apache-2.0

use super::{Error, INVALID_RESPONSE};
use alloc::boxed::Box;
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Opcode {
    Read = 0x02,
    Write = 0x12,
    GenDig = 0x15,
    Nonce = 0x16,
    #[cfg(feature = "factory-setup")]
    Lock = 0x17,
    Random = 0x1b,
    DeriveKey = 0x1c,
    #[cfg(feature = "factory-setup")]
    UpdateExtra = 0x20,
    Counter = 0x24,
    CheckMac = 0x28,
    Info = 0x30,
    GenKey = 0x40,
    Sign = 0x41,
    Kdf = 0x56,
}

// CheckMac has the largest payload. Reuse the allocation for the response.
const MAX_PACKET_LEN: usize = 8 + 77;
pub(super) type Packet = Box<Zeroizing<[u8; MAX_PACKET_LEN]>>;

pub(super) fn crc(data: &[u8]) -> [u8; 2] {
    let mut crc = 0u16;
    for byte in data {
        crc ^= u16::from(byte.reverse_bits()) << 8;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x8000 != 0 { 0x8005 } else { 0 };
        }
    }
    crc.to_le_bytes()
}

pub(super) fn encode(opcode: Opcode, mode: u8, param: u16, data: &[u8]) -> Packet {
    assert!(data.len() <= MAX_PACKET_LEN - 8);
    let mut packet = Box::new(Zeroizing::new([0; MAX_PACKET_LEN]));
    let [lo, hi] = param.to_le_bytes();
    // The I2C word address is excluded from both the count and the CRC.
    packet[..6].copy_from_slice(&[3, (data.len() + 7) as u8, opcode as u8, mode, lo, hi]);
    let end = 6 + data.len();
    packet[6..end].copy_from_slice(data);
    let checksum = crc(&packet[1..end]);
    packet[end..end + 2].copy_from_slice(&checksum);
    packet
}

pub(super) fn validate(response: &[u8]) -> Result<(), Error> {
    let count = usize::from(*response.first().ok_or(INVALID_RESPONSE)?);
    if count < 4 || count > response.len() {
        return Err(INVALID_RESPONSE);
    }
    if crc(&response[..count - 2]) != response[count - 2..count] {
        return Err(Error::Status(0xe5));
    }
    // Preserve the CryptoAuthLib status codes reported to the host, including
    // short error replies to commands that normally return data.
    if count == 4 && response[1] != 0 {
        return Err(Error::Status(match response[1] {
            0x01 => 0xd1,
            0x03 => 0xd2,
            0x05 => 0xd6,
            0x07 => 0xd7,
            0x08 => 0xfa,
            0x0f => 0xf4,
            0x11 => 0xf3,
            0xff => 0xd4,
            _ => 0xe1,
        }));
    }
    if count != response.len() {
        return Err(INVALID_RESPONSE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hex_lit::hex;

    #[test]
    fn test_encode() {
        let data = hex!("0200002005060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f2021222324");
        let packet = encode(Opcode::Kdf, 0x56, 3, &data);
        assert_eq!(
            &packet[..44],
            &hex!(
                "032b565603000200002005060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f2021222324c5a1"
            )
        );
    }

    #[test]
    fn test_validate() {
        assert_eq!(validate(&[]), Err(INVALID_RESPONSE));
        assert_eq!(validate(&hex!("04000340")), Ok(()));
        assert_eq!(validate(&hex!("0400034000")), Err(INVALID_RESPONSE));
        assert_eq!(validate(&hex!("0411334300")), Err(Error::Status(0xf3)));
        assert_eq!(validate(&hex!("0411334200")), Err(Error::Status(0xe5)));
    }
}
