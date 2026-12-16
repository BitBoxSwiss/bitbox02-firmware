// SPDX-License-Identifier: Apache-2.0

#![no_std]

extern crate alloc;

pub use bitcoin::secp256k1::constants::PUBLIC_KEY_SIZE;
use bitcoin::secp256k1::ecdsa::{RecoverableSignature, RecoveryId};
use bitcoin::secp256k1::ffi::{self as secp_ffi, CPtr};
use bitcoin::secp256k1::{All, Message, PublicKey, Secp256k1};

use alloc::vec::Vec;
use core::cell::OnceCell;
use core::ffi::c_int;
use core::mem::MaybeUninit;
use core::ops::Deref;

mod ffi {
    use bitcoin::secp256k1::ffi::{Context, PublicKey, Signature};
    use core::ffi::{c_int, c_uchar};

    #[allow(non_camel_case_types)]
    #[repr(C)]
    pub struct secp256k1_ecdsa_s2c_opening {
        pub data: [c_uchar; 64],
    }

    unsafe extern "C" {
        pub fn secp256k1_anti_exfil_sign(
            ctx: *const Context,
            sig: *mut Signature,
            msg32: *const c_uchar,
            seckey: *const c_uchar,
            host_data32: *const c_uchar,
            recid: *mut c_int,
        ) -> c_int;

        #[cfg(feature = "testing")]
        pub fn secp256k1_anti_exfil_host_verify(
            ctx: *const Context,
            sig: *const Signature,
            msg32: *const c_uchar,
            pubkey: *const PublicKey,
            host_data32: *const c_uchar,
            opening: *const secp256k1_ecdsa_s2c_opening,
        ) -> c_int;

        #[cfg(feature = "testing")]
        pub fn secp256k1_ecdsa_anti_exfil_host_commit(
            ctx: *const Context,
            rand_commitment32: *mut c_uchar,
            rand32: *const c_uchar,
        ) -> c_int;

        pub fn secp256k1_ecdsa_anti_exfil_signer_commit(
            ctx: *const Context,
            s2c_opening: *mut secp256k1_ecdsa_s2c_opening,
            msg32: *const c_uchar,
            seckey32: *const c_uchar,
            rand_commitment32: *const c_uchar,
        ) -> c_int;

        #[cfg(feature = "testing")]
        pub fn secp256k1_ecdsa_s2c_opening_parse(
            ctx: *const Context,
            opening: *mut secp256k1_ecdsa_s2c_opening,
            input33: *const c_uchar,
        ) -> c_int;

        pub fn secp256k1_ecdsa_s2c_opening_serialize(
            ctx: *const Context,
            output33: *mut c_uchar,
            opening: *const secp256k1_ecdsa_s2c_opening,
        ) -> c_int;

        pub fn bitbox_secp256k1_dleq_prove(
            ctx: *const Context,
            s: *mut c_uchar,
            e: *mut c_uchar,
            sk: *const c_uchar,
            gen2: *const PublicKey,
            p1: *const PublicKey,
            p2: *const PublicKey,
        ) -> c_int;

        pub fn bitbox_secp256k1_dleq_verify(
            ctx: *const Context,
            s: *const c_uchar,
            e: *const c_uchar,
            p1: *const PublicKey,
            gen2: *const PublicKey,
            p2: *const PublicKey,
        ) -> c_int;
    }
}

pub struct SignResult {
    pub signature: [u8; 64],
    pub recid: u8,
}

impl SignResult {
    fn verify(&self, message: &Message, public_key: &PublicKey) -> Result<(), ()> {
        let recid = RecoveryId::from_i32(self.recid.into()).map_err(|_| ())?;
        let sig = RecoverableSignature::from_compact(&self.signature, recid).map_err(|_| ())?;
        // Recovering the expected key checks the recovery ID. Recovery also accepts high S.
        let mut normalized = sig.to_standard();
        normalized.normalize_s();
        if normalized.serialize_compact() != self.signature
            || SECP256K1.recover_ecdsa(message, &sig).map_err(|_| ())? != *public_key
        {
            return Err(());
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct GlobalContext {
    context: OnceCell<Secp256k1<All>>,
}

/// Global context, initialized once.
///
/// Port of https://docs.rs/secp256k1/latest/secp256k1/global/struct.GlobalContext.html to no_std.
pub static SECP256K1: &GlobalContext = {
    static INSTANCE: GlobalContext = GlobalContext {
        context: OnceCell::new(),
    };
    &INSTANCE
};

// SAFETY: Embedded single-threaded use only, can't use from an interrupt context.
unsafe impl Sync for GlobalContext {}

impl GlobalContext {
    pub fn init(&self, seed: &[u8; 32]) {
        self.context.get_or_init(|| {
            let mut context = Secp256k1::new();
            context.seeded_randomize(seed);
            context
        });
    }
}

impl Deref for GlobalContext {
    type Target = Secp256k1<All>;

    fn deref(&self) -> &Self::Target {
        // Allow tests to use the context without explicit initialization.
        #[cfg(any(test, feature = "testing", feature = "c-unit-testing"))]
        self.context.get_or_init(|| {
            // Initialized on first access
            Secp256k1::new()
        });

        self.context
            .get()
            .expect("secp256k1 context not initialized")
    }
}

/// Sign message with private key using the given private key.
///
/// If `host_nonce` is `Some`, the host nonce contribution is mixed into the nonce derivation.
/// Instead of using plain rfc6979 to generate the nonce in this signature, the following formula
/// is used:
///
///     r = rfc6979(..., additional_data=Hash_d(host_nonce))
///     R = r * G (pubkey to secret r)
///     nonce = r + Hash_p(R, host_nonce)
/// `Hash_d(msg)` and `Hash_p(msg)` are tagged hashes: `sha256(sha256(tag)||sha256(tag)||msg)`.
/// Tag for `Hash_d`: "s2c/ecdsa/data".
/// Tag for `Hash_p`: "s2c/ecdsa/point".
/// This is part of the ECDSA Anti-Klepto protocol, preventing this function to leak any secrets via
/// the signatures (see the ecdsa-s2c module in secp256k1-zpk for more details).
///
/// # Arguments
/// * `private_key` - 32 byte private key
/// * `msg` - 32 byte message to sign
/// * `host_nonce` - optional 32 byte nonce contribution.
///   If `Some`, anti-exfil signing is used.
///   If `None`, regular deterministic ECDSA signing (without host nonce contribution) is used.
///
/// # Returns
/// * `Ok(SignResult)` containing signature in compact format and recoverable id on success
/// * `Err(())` on error.
pub fn secp256k1_sign(
    private_key: &[u8; 32],
    msg: &[u8; 32],
    host_nonce: Option<&[u8; 32]>,
) -> Result<SignResult, ()> {
    let message = Message::from_digest(*msg);
    let ctx = SECP256K1.ctx().as_ptr();
    // Borrow the keystore buffer directly to avoid unwiped Rust private-key copies.
    let mut public_key = MaybeUninit::uninit();
    if unsafe {
        secp_ffi::secp256k1_ec_pubkey_create(ctx, public_key.as_mut_ptr(), private_key.as_ptr())
    } != 1
    {
        return Err(());
    }
    let public_key = PublicKey::from(unsafe { public_key.assume_init() });
    let (recid, signature) = if let Some(host_nonce) = host_nonce {
        anti_exfil_sign(private_key, msg, host_nonce)?
    } else {
        let mut sig = secp_ffi::recovery::RecoverableSignature::new();
        if unsafe {
            secp_ffi::recovery::secp256k1_ecdsa_sign_recoverable(
                ctx,
                &mut sig,
                msg.as_ptr(),
                private_key.as_ptr(),
                secp_ffi::secp256k1_nonce_function_rfc6979,
                core::ptr::null(),
            )
        } != 1
        {
            return Err(());
        }
        let (recid, signature) = RecoverableSignature::from(sig).serialize_compact();
        (recid.to_i32(), signature)
    };
    let result = SignResult {
        signature,
        recid: recid.try_into().map_err(|_| ())?,
    };
    result.verify(&message, &public_key)?;
    Ok(result)
}

fn anti_exfil_sign(
    private_key: &[u8; 32],
    msg: &[u8; 32],
    host_nonce: &[u8; 32],
) -> Result<(c_int, [u8; 64]), ()> {
    let mut sig = MaybeUninit::<bitcoin::secp256k1::ffi::Signature>::uninit();
    let mut recid: c_int = 0;
    if unsafe {
        ffi::secp256k1_anti_exfil_sign(
            SECP256K1.ctx().as_ptr(),
            sig.as_mut_ptr(),
            msg.as_ptr(),
            private_key.as_ptr(),
            host_nonce.as_ptr(),
            &mut recid,
        )
    } != 1
    {
        return Err(());
    }

    let sig = bitcoin::secp256k1::ecdsa::Signature::from(unsafe { sig.assume_init() });
    Ok((recid, sig.serialize_compact()))
}

/// Get a commitment to the original nonce before tweaking it with the host nonce. This is part of
/// the ECDSA Anti-Klepto Protocol. For more details, check the docs of
/// `secp256k1_ecdsa_anti_exfil_signer_commit`.
///
/// # Arguments
/// * `private_key` - 32 byte private key
/// * `msg` - 32 byte message which will be signed by `secp256k1_sign`
/// * `host_commitment` - must be `sha256(sha256(tag)||sha256(tag)||host_nonce)` where
///   host_nonce is passed to `secp256k1_sign()`. See `secp256k1_ecdsa_anti_exfil_host_commit()`.
///
/// # Returns
/// * `Ok([u8; PUBLIC_KEY_SIZE])` - PUBLIC_KEY_SIZE bytes compressed signer nonce pubkey on success
/// * `Err(())` on failure
pub fn secp256k1_nonce_commit(
    private_key: &[u8; 32],
    msg: &[u8; 32],
    host_commitment: &[u8; 32],
) -> Result<[u8; PUBLIC_KEY_SIZE], ()> {
    let mut signer_commitment = MaybeUninit::<ffi::secp256k1_ecdsa_s2c_opening>::uninit();
    if unsafe {
        ffi::secp256k1_ecdsa_anti_exfil_signer_commit(
            SECP256K1.ctx().as_ptr(),
            signer_commitment.as_mut_ptr(),
            msg.as_ptr(),
            private_key.as_ptr(),
            host_commitment.as_ptr(),
        )
    } != 1
    {
        return Err(());
    }

    let mut out = [0u8; PUBLIC_KEY_SIZE];
    if unsafe {
        ffi::secp256k1_ecdsa_s2c_opening_serialize(
            SECP256K1.ctx().as_ptr(),
            out.as_mut_ptr(),
            signer_commitment.as_ptr(),
        )
    } != 1
    {
        return Err(());
    }
    Ok(out)
}

#[cfg(feature = "testing")]
pub fn ecdsa_anti_exfil_host_commit(secp: &Secp256k1<All>, rand32: &[u8]) -> Result<Vec<u8>, ()> {
    let mut out = [0u8; 32];
    match unsafe {
        ffi::secp256k1_ecdsa_anti_exfil_host_commit(
            secp.ctx().as_ptr(),
            out.as_mut_ptr(),
            rand32.as_ptr(),
        )
    } {
        1 => Ok(out.to_vec()),
        _ => Err(()),
    }
}

#[cfg(feature = "testing")]
pub fn anti_exfil_host_verify(
    secp: &Secp256k1<All>,
    signature: &bitcoin::secp256k1::ecdsa::Signature,
    msg: &[u8; 32],
    pubkey: &bitcoin::secp256k1::PublicKey,
    host_nonce: &[u8; 32],
    signer_commitment: &[u8; 33],
) -> Result<(), ()> {
    let mut opening = MaybeUninit::<ffi::secp256k1_ecdsa_s2c_opening>::uninit();
    if unsafe {
        ffi::secp256k1_ecdsa_s2c_opening_parse(
            secp.ctx().as_ptr(),
            opening.as_mut_ptr(),
            signer_commitment.as_ptr(),
        )
    } != 1
    {
        return Err(());
    }
    let opening = unsafe { opening.assume_init() };
    if unsafe {
        ffi::secp256k1_anti_exfil_host_verify(
            secp.ctx().as_ptr(),
            signature.as_c_ptr(),
            msg.as_ptr(),
            pubkey.as_c_ptr(),
            host_nonce.as_ptr(),
            &opening,
        )
    } == 1
    {
        Ok(())
    } else {
        Err(())
    }
}

pub fn dleq_prove(
    secp: &Secp256k1<All>,
    sk: &[u8; 32],
    gen2: &bitcoin::secp256k1::PublicKey,
    p1: &bitcoin::secp256k1::PublicKey,
    p2: &bitcoin::secp256k1::PublicKey,
) -> Result<Vec<u8>, ()> {
    let mut s = [0u8; 32];
    let mut e = [0u8; 32];
    if unsafe {
        ffi::bitbox_secp256k1_dleq_prove(
            secp.ctx().as_ptr(),
            s.as_mut_ptr(),
            e.as_mut_ptr(),
            sk.as_ptr(),
            gen2.as_c_ptr(),
            p1.as_c_ptr(),
            p2.as_c_ptr(),
        )
    } == 1
    {
        let mut result = s.to_vec();
        result.extend(&e);
        Ok(result)
    } else {
        Err(())
    }
}

pub fn dleq_verify(
    secp: &Secp256k1<All>,
    proof: [u8; 64],
    gen2: &bitcoin::secp256k1::PublicKey,
    p1: &bitcoin::secp256k1::PublicKey,
    p2: &bitcoin::secp256k1::PublicKey,
) -> Result<(), ()> {
    if unsafe {
        ffi::bitbox_secp256k1_dleq_verify(
            secp.ctx().as_ptr(),
            proof[..32].as_ptr(),
            proof[32..].as_ptr(),
            p1.as_c_ptr(),
            gen2.as_c_ptr(),
            p2.as_c_ptr(),
        )
    } == 1
    {
        Ok(())
    } else {
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use hex_lit::hex;

    use bitcoin::secp256k1;
    use bitcoin::secp256k1::{PublicKey, Secp256k1, SecretKey};

    #[test]
    fn test_dleq() {
        let secp = Secp256k1::new();
        let seckey_bytes = hex!("077eb75a52eca24cdedf058c92f1ca8b9d4841771fd6baa3d27885fb5b49fba2");
        let seckey = SecretKey::from_slice(&seckey_bytes).unwrap();

        let pubkey = seckey.public_key(&secp);

        let other_base_bytes =
            hex!("0389140f7bb852f020f154e55908fe3699dc9f65153e681527f0d55aabed937f4b");
        let other_base = PublicKey::from_slice(&other_base_bytes).unwrap();

        let other_pubkey = other_base;
        let other_pubkey = other_pubkey.mul_tweak(&secp, &seckey.into()).unwrap();
        let proof = dleq_prove(&secp, &seckey_bytes, &other_base, &pubkey, &other_pubkey).unwrap();
        // Check against fixture so potential upstream changes in the DLEQ implementation get
        // caught.  Incompatible changes can break BitBox client libraries that rely on this
        // specific DLEQ implementation.
        assert_eq!(
            proof,
            hex!("6c885f825f6ce7565bc6d0bfda90506b11e2682dfe943f5a85badf1c8a96edc5f5e03f5ee2c58bf979646fbada920f9f1c5bd92805fb5b01534b42d26a550f79")
                .to_vec(),
        );
        dleq_verify(
            &secp,
            proof.try_into().unwrap(),
            &other_base,
            &pubkey,
            &other_pubkey,
        )
        .unwrap();
    }

    #[test]
    fn test_secp256k1_sign() {
        let private_key = hex!("a2d8cf543c60d65162b5a06f0cef9760c883f8aa09f31236859faa85d0b74c7c");
        let msg = [0x88u8; 32];
        let host_nonce = [0x56u8; 32];

        let sign_result = secp256k1_sign(&private_key, &msg, Some(&host_nonce)).unwrap();

        // Verify signature against expected pubkey.

        let expected_pubkey = {
            let pubkey = hex!("023ffb4a4e41444d40e4e1e4c6cc329bcba2be50d0ef380aea19d490c373be58fb");
            secp256k1::PublicKey::from_slice(&pubkey).unwrap()
        };
        let msg = secp256k1::Message::from_digest_slice(&msg).unwrap();
        // Test recid by recovering the public key from the signature and checking against the
        // expected public key.
        let recoverable_sig = secp256k1::ecdsa::RecoverableSignature::from_compact(
            &sign_result.signature,
            secp256k1::ecdsa::RecoveryId::from_i32(sign_result.recid as i32).unwrap(),
        )
        .unwrap();

        let recovered_pubkey = SECP256K1.recover_ecdsa(&msg, &recoverable_sig).unwrap();
        assert_eq!(recovered_pubkey, expected_pubkey);

        // Verify signature.
        assert!(
            SECP256K1
                .verify_ecdsa(&msg, &recoverable_sig.to_standard(), &expected_pubkey)
                .is_ok()
        );
    }

    #[test]
    fn test_secp256k1_sign_invalid_private_key() {
        for private_key in [[0; 32], secp256k1::constants::CURVE_ORDER] {
            for host_nonce in [None, Some(&[0x56; 32])] {
                assert!(secp256k1_sign(&private_key, &[0x88; 32], host_nonce).is_err());
            }
        }
    }

    #[test]
    fn test_verify_rejects_invalid_signatures() {
        let private_key = [0x23; 32];
        let digest = [0x88; 32];
        let message = Message::from_digest(digest);
        let public_key = SecretKey::from_slice(&private_key)
            .unwrap()
            .public_key(SECP256K1);
        let mut result = secp256k1_sign(&private_key, &digest, None).unwrap();
        result.verify(&message, &public_key).unwrap();
        assert!(
            result
                .verify(&Message::from_digest([0; 32]), &public_key)
                .is_err()
        );
        let other_key = SecretKey::from_slice(&[0x24; 32])
            .unwrap()
            .public_key(SECP256K1);
        assert!(result.verify(&message, &other_key).is_err());

        result.signature[0] ^= 1;
        assert!(result.verify(&message, &public_key).is_err());
        result.signature[0] ^= 1;
        result.recid ^= 1;
        assert!(result.verify(&message, &public_key).is_err());

        // The flipped recovery ID and high S still recover the original key.
        let high_s = SecretKey::from_slice(&result.signature[32..])
            .unwrap()
            .negate();
        result.signature[32..].copy_from_slice(high_s.as_ref());
        assert!(result.verify(&message, &public_key).is_err());
    }

    #[test]
    fn test_secp256k1_sign_fixtures() {
        let private_key = [0x4d; 32];
        let msg = [0; 32];
        let mut other_msg = msg;
        // Flipping this bit changes the recovery ID in all three modes.
        other_msg[31] ^= 0x80;

        // Generated with python-ecdsa using the S2C derivation documented on secp256k1_sign.
        let mut r_values = alloc::collections::BTreeSet::new();
        for (host_nonce, expected, expected_other) in [
            (
                None,
                hex!(
                    "67acb8514105ffec76847eaa1c4e223fc80463d46926806cd8287fb27255c1be7349df6858f0da98922d3561f36280f57e9b3ac89b8a01473d5398835a0133ea"
                ),
                hex!(
                    "f6dd1ec5fe1dcd3dd54fc72658a124f381d65d1a515b28a41e3bdab4142040331ce2850c0429f12fba2e6ed141ef94bf27e77d58735cddc16f99b6ca291ec5c1"
                ),
            ),
            (
                Some(&[0; 32]),
                hex!(
                    "394decc821187b64175d8a6839b259ad93e805b2e74b89e4c20928c407f20bfa3d1b568b81aedabcde506844f6e80d9a2ce61985d6d16e384a17d04b6d7213e6"
                ),
                hex!(
                    "7f07c7a40a1f73b4c7fd7994b3454996b458d2b951cc04a6461f5330beb62bc2644d118e6f640c26f09391082d7096abab80b79ecc4ce6ed36bfbf597fc63a36"
                ),
            ),
            (
                Some(&[0x56; 32]),
                hex!(
                    "ef33bb61df931970a2c6f2d1d4721cc3d2c95c2606d3693412d8ef8b55edfd5569ae123b5a96af47aa23f639a0dce6aedec946a98702187f43b30068521a3339"
                ),
                hex!(
                    "9ca6765b3fe26727bfd73d617fa2a85a1842eae275fd35c16a516907db700d254c2f31a4358d1cda132db9b3e36fb41c17cadb89b6c78bbe3cf1b1071304464a"
                ),
            ),
        ] {
            for (digest, signature, recid) in [(msg, expected, 1), (other_msg, expected_other, 0)] {
                let result = secp256k1_sign(&private_key, &digest, host_nonce).unwrap();
                assert_eq!(result.signature, signature);
                assert_eq!(result.recid, recid);
                let r = result.signature.first_chunk::<32>().unwrap();
                assert!(r_values.insert(*r), "repeated ECDSA r");
            }
        }
    }

    #[test]
    fn test_secp256k1_sign_zero_host_nonce_differs_from_no_host_nonce_sign() {
        let private_key = hex!("a2d8cf543c60d65162b5a06f0cef9760c883f8aa09f31236859faa85d0b74c7c");
        let msg = [0x88u8; 32];
        let host_nonce = [0u8; 32];

        let anti_exfil_signature = secp256k1_sign(&private_key, &msg, Some(&host_nonce))
            .unwrap()
            .signature;

        let no_host_nonce_signature = secp256k1_sign(&private_key, &msg, None).unwrap().signature;

        assert_ne!(anti_exfil_signature, no_host_nonce_signature);
    }

    #[test]
    fn test_secp256k1_sign_no_host_nonce_deterministic() {
        let private_key = hex!("a2d8cf543c60d65162b5a06f0cef9760c883f8aa09f31236859faa85d0b74c7c");
        let msg = [0x88u8; 32];

        let sign_result_1 = secp256k1_sign(&private_key, &msg, None).unwrap();
        let sign_result_2 = secp256k1_sign(&private_key, &msg, None).unwrap();
        let message = secp256k1::Message::from_digest_slice(&msg).unwrap();
        let secret_key = SecretKey::from_slice(&private_key).unwrap();
        let expected_pubkey = secret_key.public_key(SECP256K1);
        let recoverable_sig = secp256k1::ecdsa::RecoverableSignature::from_compact(
            &sign_result_1.signature,
            secp256k1::ecdsa::RecoveryId::from_i32(sign_result_1.recid as i32).unwrap(),
        )
        .unwrap();

        assert_eq!(sign_result_1.signature, sign_result_2.signature);
        assert_eq!(
            sign_result_1.signature,
            hex!(
                "a58eaaad54d6af33e3844b1c59b70aa9a0ad5bb9e072e5d006a4cd3b27694fc12d38d8488c07586207bf0ade93af18fc7d28e0242df938ff1f495d489111192a"
            ),
        );
        assert_eq!(
            sign_result_1.signature,
            SECP256K1
                .sign_ecdsa(&message, &secret_key)
                .serialize_compact(),
        );
        assert_eq!(
            SECP256K1.recover_ecdsa(&message, &recoverable_sig).unwrap(),
            expected_pubkey,
        );
    }

    #[test]
    fn test_secp256k1_nonce_commit() {
        let private_key = hex!("a2d8cf543c60d65162b5a06f0cef9760c883f8aa09f31236859faa85d0b74c7c");
        let msg = [0x88u8; 32];
        let host_commitment = [0xabu8; 32];

        let client_commitment =
            secp256k1_nonce_commit(&private_key, &msg, &host_commitment).unwrap();
        assert_eq!(
            client_commitment,
            hex!("0381e4136251c87f2947b735159c6dd644a7b58d35b437e20c878e5129f1320e5e"),
        );
    }
}
