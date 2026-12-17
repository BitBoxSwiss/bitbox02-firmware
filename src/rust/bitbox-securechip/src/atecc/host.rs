// SPDX-License-Identifier: Apache-2.0

use super::{Opcode, WRITE_ENCRYPTED};
use alloc::boxed::Box;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(super) type Secret = Box<Zeroizing<[u8; 32]>>;

fn sha256(input: &[u8], out: &mut [u8; 32]) {
    sha256_inner(input, out);
    // The compact ARM backend also spills input words to the stack. The hash and
    // compression frames fit in 512 bytes with the firmware toolchain.
    zeroize::zeroize_stack::<512>();
}

#[inline(never)]
fn sha256_inner(input: &[u8], out: &mut [u8; 32]) {
    // Finalize in place so the buffered key stays in the allocation wiped by SHA-2 on drop.
    let mut hasher = Box::new(Sha256::new());
    hasher.update(input);
    hasher.finalize_into_reset(out.into());
}

fn digest(input: &[u8]) -> Secret {
    let mut result = Box::new(Zeroizing::new([0; 32]));
    sha256(input, &mut result);
    result
}

pub(super) fn nonce(random: &[u8; 32], input: &[u8; 20]) -> Secret {
    let mut message = Box::new(Zeroizing::new([0; 55]));
    message[..32].copy_from_slice(random);
    message[32..52].copy_from_slice(input);
    message[52] = Opcode::Nonce as u8;
    digest(message.as_slice())
}

pub(super) fn check_mac(
    key: &[u8; 32],
    temp: &[u8; 32],
    serial: &[u8; 9],
) -> Box<Zeroizing<[u8; 77]>> {
    let mut message = Box::new(Zeroizing::new([0; 88]));
    message[..32].copy_from_slice(key);
    message[32..64].copy_from_slice(temp);
    message[79] = serial[8];
    message[84..86].copy_from_slice(&serial[..2]);
    // Mode 1 uses TempKey in place of the client challenge. OtherData is zero.
    let mut input = Box::new(Zeroizing::new([0; 77]));
    sha256(message.as_slice(), (&mut input[32..64]).try_into().unwrap());
    input
}

pub(super) fn decrypt(key: &[u8; 32], response: &[u8; 64]) -> Secret {
    let mut message = Box::new(Zeroizing::new([0; 48]));
    message[..32].copy_from_slice(key);
    // Each 32-byte block uses 16 bytes of the output nonce.
    message[32..].copy_from_slice(&response[32..48]);
    let mut result = digest(message.as_slice());
    for (byte, encrypted) in result.iter_mut().zip(response) {
        *byte ^= encrypted;
    }
    result
}

pub(super) fn slot_digest(
    key: &[u8; 32],
    params: &[u8; 4],
    serial: &[u8; 9],
    data: &[u8; 32],
) -> Secret {
    let mut message = Box::new(Zeroizing::new([0; 96]));
    message[..32].copy_from_slice(key);
    message[32..36].copy_from_slice(params);
    message[36] = serial[8];
    message[37..39].copy_from_slice(&serial[..2]);
    message[64..].copy_from_slice(data);
    digest(message.as_slice())
}

pub(super) fn encrypted_write(
    temp: &[u8; 32],
    address: u16,
    serial: &[u8; 9],
    data: &[u8; 32],
) -> Box<Zeroizing<[u8; 64]>> {
    let [lo, hi] = address.to_le_bytes();
    let mac = slot_digest(
        temp,
        &[Opcode::Write as u8, WRITE_ENCRYPTED, lo, hi],
        serial,
        data,
    );
    let mut input = Box::new(Zeroizing::new([0; 64]));
    for i in 0..32 {
        input[i] = data[i] ^ temp[i];
    }
    input[32..].copy_from_slice(mac.as_slice());
    input
}

#[cfg(test)]
mod tests {
    use super::*;
    use hex_lit::hex;

    // Reference outputs from CryptoAuthLib 3.2.5.
    #[test]
    fn test_nonce_and_slot_operations() {
        let serial = hex!("010203040506070809");
        let random = hex!("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
        let key = hex!("202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f");
        let data = hex!("404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f");
        let input = hex!("606162636465666768696a6b6c6d6e6f70717273");
        let temp = nonce(&random, &input);
        assert_eq!(
            temp.as_slice(),
            hex!("51bf77fde5a28a7517210de1a0a5dea92c3b18c9964d6fb3f0280614049d880a")
        );
        let check = check_mac(&key, &temp, &serial);
        assert_eq!(
            check[32..64],
            hex!("dd9fbfe2d4b62915e1035b66cc0fa349557417083044075b6eea1a9327f5dc17")
        );
        let temp = slot_digest(&key, &hex!("15020200"), &serial, &temp);
        assert_eq!(
            temp.as_slice(),
            hex!("ece76a0231cc3dbbb3616bcc1e79b42224cdffd233455d3b08db9a67e4701e5e")
        );
        let write = encrypted_write(&temp, 72, &serial, &data);
        assert_eq!(
            write[..32],
            hex!("aca6284175897bfcfb2821875234fa6d749cad8167100b6c5082c03cb82d4001")
        );
        assert_eq!(
            write[32..],
            hex!("816a1441ed2b8775fb41559d92f7a55cf5d4307548ff2bcbcf934b99193ac4dc")
        );
        let mut response = [0; 64];
        response[..32].copy_from_slice(&data);
        response[32..].copy_from_slice(&random);
        assert_eq!(
            decrypt(&key, &response).as_slice(),
            hex!("335cdf2bd76d1b68bcc316828a9cd2c42ac0b57b6d7e5a9726ff76ff077ecc46")
        );
    }
}
