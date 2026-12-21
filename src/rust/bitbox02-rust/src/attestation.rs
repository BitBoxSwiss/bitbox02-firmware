// SPDX-License-Identifier: Apache-2.0

use crate::hal::{Memory, SecureChip};
use digest::Digest;
use util::sha256::Sha256;

pub struct Data {
    pub bootloader_hash: [u8; 32],
    pub device_pubkey: [u8; 64],
    pub certificate: [u8; 64],
    pub root_pubkey_identifier: [u8; 32],
    pub challenge_signature: [u8; 64],
}

pub async fn perform(hal: &mut impl crate::hal::Hal, host_challenge: [u8; 32]) -> Result<Data, ()> {
    let mut result = Data {
        bootloader_hash: [0; 32],
        device_pubkey: [0; 64],
        certificate: [0; 64],
        root_pubkey_identifier: [0; 32],
        challenge_signature: [0; 64],
    };
    hal.memory().get_attestation_pubkey_and_certificate(
        &mut result.device_pubkey,
        &mut result.certificate,
        &mut result.root_pubkey_identifier,
    )?;
    result.bootloader_hash = hal.memory().get_attestation_bootloader_hash();
    let hash: [u8; 32] = Sha256::digest(host_challenge).into();
    hal.securechip()
        .attestation_sign(&hash, &mut result.challenge_signature)
        .await?;
    util::p256::verify_prehash(&result.device_pubkey, &hash, &result.challenge_signature)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::testing::TestingHal;
    use alloc::boxed::Box;
    use hex_lit::hex;
    use sha2::{Digest, Sha256};

    const HOST_CHALLENGE: [u8; 32] = [0x42; 32];
    const DEVICE_PUBKEY: [u8; 64] = hex!(
        "84c23f7b11a2948784e39d85d29c92eaef97925bfbf6a5f5aec0e10601103469\
         5e1e439a99c70e6a6913206deac5894031ba0c4fcbb7ba3456f52958f30e27c3"
    );
    // Secure chips can produce high-S signatures.
    const CHALLENGE_SIGNATURE: [u8; 64] = hex!(
        "d397ff6ab9b47c517760eeec8c8f4b88629512531b8c27203d693db3adf5377c\
         fba01a690e4fc3feee425cf4cdead11dbe86704031cb194d641ec6b69c6043d0"
    );

    #[async_test::test]
    async fn test_perform_success() {
        let mut hal = TestingHal::new();

        let expected_certificate = [0x66u8; 64];
        let expected_root_id = [0x77u8; 32];
        let expected_bootloader_hash = [0x88u8; 32];

        hal.memory.set_attestation_certificate(
            &DEVICE_PUBKEY,
            &expected_certificate,
            &expected_root_id,
        );
        hal.memory
            .set_attestation_bootloader_hash(&expected_bootloader_hash);
        hal.securechip
            .set_mock_attestation_signature(&CHALLENGE_SIGNATURE);

        let data = perform(&mut hal, HOST_CHALLENGE).await.unwrap();

        assert_eq!(data.device_pubkey, DEVICE_PUBKEY);
        assert_eq!(data.certificate, expected_certificate);
        assert_eq!(data.root_pubkey_identifier, expected_root_id);
        assert_eq!(data.bootloader_hash, expected_bootloader_hash);
        assert_eq!(data.challenge_signature, CHALLENGE_SIGNATURE);

        let expected_hash: [u8; 32] = Sha256::digest(HOST_CHALLENGE).into();
        assert_eq!(
            hal.securechip.last_attestation_challenge().unwrap(),
            expected_hash
        );
    }

    #[async_test::test]
    async fn test_perform_invalid_signature() {
        let mut hal = TestingHal::new();
        hal.memory
            .set_attestation_certificate(&DEVICE_PUBKEY, &[0; 64], &[0; 32]);
        hal.securechip
            .set_mock_attestation_signature(&CHALLENGE_SIGNATURE);
        assert!(perform(&mut hal, [0; 32]).await.is_err());

        let mut signature = CHALLENGE_SIGNATURE;
        signature[0] ^= 1;
        hal.securechip.set_mock_attestation_signature(&signature);
        let mut request = vec![b'a'];
        request.extend_from_slice(&HOST_CHALLENGE);
        assert_eq!(
            Box::pin(crate::hww::process_packet(&mut hal, request)).await,
            [1]
        );
    }

    #[async_test::test]
    async fn test_perform_attestation_not_set() {
        let mut hal = TestingHal::new();
        let host_challenge = [0u8; 32];

        // No attestation data configured on hal.memory(),
        // so get_attestation_pubkey_and_certificate should fail
        // and perform() should propagate Err(()).
        assert!(perform(&mut hal, host_challenge).await.is_err());
    }
}
