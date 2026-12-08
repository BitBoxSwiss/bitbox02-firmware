// SPDX-License-Identifier: Apache-2.0

use crate::asynch::{Error, Model, PasswordStretchAlgo, SecureChipError};
use alloc::boxed::Box;
use bitbox_hal::{Memory, Random};
use util::sha2::{hmac_sha256, hmac_sha256_overwrite, sha256};
use zeroize::Zeroizing;

#[path = "der.rs"]
mod der;

#[path = "ops_fake.rs"]
mod ops;
use bitbox_securechip_sys as ffi;
include!("operations.rs");

#[cfg(test)]
mod tests {
    use super::*;
    use bitbox_platform_host::memory::FakeMemory;
    use hex_lit::hex;

    //------------------------------------------------------------------------------
    // Fixed test vectors / keys (deterministic fakes).

    const SALT_ROOT_FIXED: [u8; 32] = [0x42; 32];

    struct TestRandom;

    // Unused in these unit tests. The fake `ops::random_32_bytes()` implementation ignores the
    // HAL RNG and returns fixed test vectors instead.
    impl bitbox_hal::Random for TestRandom {
        fn factory_randomness(&mut self) -> &'static [u8; 32] {
            unreachable!("unused in optiga unit tests")
        }

        fn mcu_32_bytes(&mut self, _out: &mut [u8; 32]) {
            unreachable!("unused in optiga unit tests")
        }
    }

    fn setup_test() -> (std::sync::MutexGuard<'static, ()>, FakeMemory) {
        let guard = ops::test_lock();
        ops::test_reset();
        let mut memory = FakeMemory::new();
        // Provides a fixed salt root for deterministic hash_data() results.
        memory.set_salt_root(&SALT_ROOT_FIXED);
        (guard, memory)
    }

    #[async_test::test]
    #[allow(clippy::await_holding_lock)]
    async fn test_attestation_sign() {
        let (_guard, _memory) = setup_test();
        let mut signature = [0u8; 64];
        attestation_sign(&[0x42; 32], &mut signature).await.unwrap();
        assert_eq!(
            signature,
            hex!(
                "0000000000000000000000000000000000000000000000000000000000001234\
                 000000000000000000000000000000000000000000000000000000000000abcd"
            ),
        );
    }

    #[cfg(feature = "app-u2f")]
    #[async_test::test]
    #[allow(clippy::await_holding_lock)]
    async fn test_u2f_counter_set() {
        let (_guard, _memory) = setup_test();
        u2f_counter_set(42).await.unwrap();
        assert_eq!(read_arbitrary_data().await.unwrap().u2f_counter(), 42);
    }

    #[cfg(feature = "app-u2f")]
    #[async_test::test]
    #[allow(clippy::await_holding_lock)]
    async fn test_u2f_counter_inc() {
        let (_guard, _memory) = setup_test();
        u2f_counter_set(42).await.unwrap();
        assert_eq!(u2f_counter_inc().await.unwrap(), 43);
        assert_eq!(read_arbitrary_data().await.unwrap().u2f_counter(), 43);
    }

    // Expected stretched_out for password "pw" for the V0 algorithm given the deterministic fake
    // constants in ops_fake.rs.
    //
    // Repro script (mirrors stretch_password() with the unit test fakes):
    // ```python
    // import hashlib, hmac
    //
    // def sha256(b: bytes) -> bytes:
    //     return hashlib.sha256(b).digest()
    //
    // def hmac_sha256(key: bytes, msg: bytes) -> bytes:
    //     return hmac.new(key, msg, hashlib.sha256).digest()
    //
    // def salt_hash_data(data: bytes, purpose: bytes, salt_root: bytes) -> bytes:
    //     return sha256(salt_root + purpose + data)
    //
    // def kdf_internal(msg: bytes, cmac_key: bytes) -> bytes:
    //     # crypt_symmetric_encrypt_sync fake: HMAC-SHA256(cmac_key, msg)[:16]
    //     return sha256(hmac_sha256(cmac_key, msg)[:16])
    //
    // def kdf_hmac(msg: bytes, hmac_key: bytes) -> bytes:
    //     # crypt_hmac_sync fake: HMAC-SHA256(hmac_key, msg)
    //     return hmac_sha256(hmac_key, msg)
    //
    // salt_root = bytes([0x42]) * 32
    // cmac_key = bytes([0xA0]) * 32
    // hmac_key = bytes([0xB0]) * 32
    // password_secret = bytes([0x99]) * 32
    // password = b"pw"
    //
    // kdf_in = salt_hash_data(password, b"optiga_password_stretch_in", salt_root)
    // stretched = kdf_internal(kdf_in, cmac_key)
    // for _ in range(2):
    //     stretched = kdf_hmac(stretched, hmac_key)
    // stretched = hmac_sha256(password_secret, stretched)
    // out_salt = salt_hash_data(password, b"optiga_password_stretch_out", salt_root)
    // stretched = hmac_sha256(out_salt, stretched)
    // print(stretched.hex())
    // ```
    const EXPECTED_STRETCHED_OUT_V0: [u8; 32] =
        hex!("c41f87b7c9f3169c14f3f26287093c311819067776f6163b8a0fdf3dfb8b8ebb");

    // Expected stretched_out for password "pw" for the V1 algorithm given the deterministic fake
    // constants in ops_fake.rs.
    //
    // Repro script (mirrors stretch_password() with the unit test fakes):
    // ```python
    // import hashlib, hmac
    //
    // def sha256(b: bytes) -> bytes:
    //     return hashlib.sha256(b).digest()
    //
    // def hmac_sha256(key: bytes, msg: bytes) -> bytes:
    //     return hmac.new(key, msg, hashlib.sha256).digest()
    //
    // def salt_hash_data(data: bytes, purpose: bytes, salt_root: bytes) -> bytes:
    //     return sha256(salt_root + purpose + data)
    //
    // def kdf_internal(msg: bytes, cmac_key: bytes) -> bytes:
    //     # crypt_symmetric_encrypt_sync fake: HMAC-SHA256(cmac_key, msg)[:16]
    //     return sha256(hmac_sha256(cmac_key, msg)[:16])
    //
    // def kdf_hmac(msg: bytes, hmac_key: bytes) -> bytes:
    //     # crypt_hmac_sync fake: HMAC-SHA256(hmac_key, msg)
    //     return hmac_sha256(hmac_key, msg)
    //
    // salt_root = bytes([0x42]) * 32
    // cmac_key = bytes([0xA0]) * 32
    // hmac_writeprotected_key = bytes([0xC0]) * 32
    // password_secret = bytes([0x99]) * 32
    // password = b"pw"
    //
    // kdf_in = salt_hash_data(password, b"optiga_password_stretch_in", salt_root)
    // stretched = kdf_internal(kdf_in, cmac_key)
    // stretched = kdf_hmac(stretched, hmac_writeprotected_key)
    // stretched = hmac_sha256(password_secret, stretched)
    // out_salt = salt_hash_data(password, b"optiga_password_stretch_out", salt_root)
    // stretched = hmac_sha256(out_salt, stretched)
    // print(stretched.hex())
    // ```
    const EXPECTED_STRETCHED_OUT_V1: [u8; 32] =
        hex!("c59ec3c3b1c45f7e7639a629f5b34d1e4dc508f3b5b9577dd9dd57eecf496751");

    fn seed_v0_password(memory: &mut FakeMemory, password: &str) {
        // Seed the OID_PASSWORD and OID_PASSWORD_COUNTER objects as if they were
        // provisioned earlier.
        let oid_password =
            bitbox_core_utils::salt::hash_data(memory, password.as_bytes(), "optiga_password")
                .unwrap();
        ops::test_seed_oid_password(&oid_password);
        ops::test_set_counter(OID_COUNTER_PASSWORD, 0, SMALL_MONOTONIC_COUNTER_MAX_USE);
    }

    #[async_test::test]
    #[allow(clippy::await_holding_lock)]
    async fn test_optiga_stretch_password_v0_success() {
        let (_guard, mut memory) = setup_test();
        seed_v0_password(&mut memory, "pw");

        let stretched_out = stretch_password(&mut memory, "pw", PasswordStretchAlgo::V0)
            .await
            .unwrap();

        assert_eq!(
            stretched_out.as_slice(),
            EXPECTED_STRETCHED_OUT_V0.as_slice()
        );
        // Successful password verification resets the small monotonic counter/threshold.
        assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 0);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );
    }

    #[async_test::test]
    #[allow(clippy::await_holding_lock)]
    async fn test_optiga_stretch_password_v0_attempt_counter() {
        let (_guard, mut memory) = setup_test();
        seed_v0_password(&mut memory, "pw");

        assert_eq!(
            stretch_password(&mut memory, "wrong", PasswordStretchAlgo::V0,).await,
            Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
        );
        assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 1);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );

        assert_eq!(
            stretch_password(&mut memory, "wrong", PasswordStretchAlgo::V0,).await,
            Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
        );
        assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 2);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );

        stretch_password(&mut memory, "pw", PasswordStretchAlgo::V0)
            .await
            .unwrap();
        assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 0);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );

        for _ in 0..SMALL_MONOTONIC_COUNTER_MAX_USE {
            assert_eq!(
                stretch_password(&mut memory, "wrong", PasswordStretchAlgo::V0,).await,
                Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
            );
        }
        assert_eq!(
            ops::test_get_counter(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );

        // After exhausting all allowed attempts, a correct password fails as well.
        assert_eq!(
            stretch_password(&mut memory, "pw", PasswordStretchAlgo::V0,).await,
            Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
        );
        assert_eq!(
            ops::test_get_counter(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );
    }

    #[async_test::test]
    #[allow(clippy::await_holding_lock)]
    // Test that after initializing a new password, exhausting all allowed attempts locks means a
    // correct password fails as well.
    // Attempts after init are special because the PASSWORD_COUNTER init/threshold are offset by 1.
    async fn test_optiga_password_v1_stretch_exhaust_fails_after_init() {
        let (_guard, mut memory) = setup_test();
        let mut random = TestRandom;

        let stretched = init_new_password(&mut random, &mut memory, "pw", PasswordStretchAlgo::V1)
            .await
            .unwrap();
        assert_eq!(stretched.as_slice(), EXPECTED_STRETCHED_OUT_V1.as_slice());

        // Counter & threshold of password counter. After init, it is at 1, but the threshold is
        // increased by 1, so the number of attempts is still 10.
        assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 1);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE + 1,
        );
        // Counter & threshold of hmac_writeprotected counter.
        assert_eq!(ops::test_get_counter(OID_COUNTER_HMAC_WRITEPROTECTED), 0);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_HMAC_WRITEPROTECTED),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );

        // Exhaust all attempts.
        for i in 1..=SMALL_MONOTONIC_COUNTER_MAX_USE {
            assert_eq!(
                stretch_password(&mut memory, "wrong", PasswordStretchAlgo::V1,).await,
                Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
            );

            // Counter & threshold of password counter.
            assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 1 + i);
            assert_eq!(
                ops::test_get_threshold(OID_COUNTER_PASSWORD),
                SMALL_MONOTONIC_COUNTER_MAX_USE + 1,
            );
            // Counter & threshold of hmac_writeprotected counter.
            assert_eq!(ops::test_get_counter(OID_COUNTER_HMAC_WRITEPROTECTED), i);
            assert_eq!(
                ops::test_get_threshold(OID_COUNTER_HMAC_WRITEPROTECTED),
                SMALL_MONOTONIC_COUNTER_MAX_USE,
            );
        }

        // Even a correct password doesn't work.
        assert_eq!(
            stretch_password(&mut memory, "pw", PasswordStretchAlgo::V1,).await,
            Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
        );
        let stretched = [0u8; KDF_LEN];
        assert_eq!(stretched.as_slice(), [0u8; KDF_LEN].as_slice());
    }

    #[async_test::test]
    #[allow(clippy::await_holding_lock)]
    // Test that after initializing a new password, one can make a few failed stretch attempts, and
    // that doing a correct attempt resets the counters.
    async fn test_optiga_password_v1() {
        let (_guard, mut memory) = setup_test();
        let mut random = TestRandom;

        let stretched = init_new_password(&mut random, &mut memory, "pw", PasswordStretchAlgo::V1)
            .await
            .unwrap();
        assert_eq!(stretched.as_slice(), EXPECTED_STRETCHED_OUT_V1.as_slice());

        // Counter & threshold of password counter. After init, it is at 1, but the threshold is
        // increased by 1, so the number of attempts is still 10.
        assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 1);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE + 1,
        );
        // Counter & threshold of hmac_writeprotected counter.
        assert_eq!(ops::test_get_counter(OID_COUNTER_HMAC_WRITEPROTECTED), 0);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_HMAC_WRITEPROTECTED),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );

        // A few failed attempts:
        for i in 1..=2 {
            assert_eq!(
                stretch_password(&mut memory, "wrong", PasswordStretchAlgo::V1,).await,
                Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
            );

            // Counter & threshold of password counter.
            assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 1 + i);
            assert_eq!(
                ops::test_get_threshold(OID_COUNTER_PASSWORD),
                SMALL_MONOTONIC_COUNTER_MAX_USE + 1,
            );
            // Counter & threshold of hmac_writeprotected counter.
            assert_eq!(ops::test_get_counter(OID_COUNTER_HMAC_WRITEPROTECTED), i);
            assert_eq!(
                ops::test_get_threshold(OID_COUNTER_HMAC_WRITEPROTECTED),
                SMALL_MONOTONIC_COUNTER_MAX_USE,
            );
        }

        // Correct attempt gets the right stretched value and resets counters.
        let stretched = stretch_password(&mut memory, "pw", PasswordStretchAlgo::V1)
            .await
            .unwrap();
        assert_eq!(stretched.as_slice(), EXPECTED_STRETCHED_OUT_V1.as_slice());
        // Counter & threshold of password counter.
        assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), 0);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_PASSWORD),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );
        // Counter & threshold of hmac_writeprotected counter.
        assert_eq!(ops::test_get_counter(OID_COUNTER_HMAC_WRITEPROTECTED), 0);
        assert_eq!(
            ops::test_get_threshold(OID_COUNTER_HMAC_WRITEPROTECTED),
            SMALL_MONOTONIC_COUNTER_MAX_USE,
        );

        // Exhaust all attempts. The PASSWORD_COUNTER during this is different to above as the
        // counter/threshold was reset to 0/MAX after the correct stretch attempt.
        for i in 1..=SMALL_MONOTONIC_COUNTER_MAX_USE {
            assert_eq!(
                stretch_password(&mut memory, "wrong", PasswordStretchAlgo::V1,).await,
                Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
            );

            // Counter & threshold of password counter.
            assert_eq!(ops::test_get_counter(OID_COUNTER_PASSWORD), i);
            assert_eq!(
                ops::test_get_threshold(OID_COUNTER_PASSWORD),
                SMALL_MONOTONIC_COUNTER_MAX_USE,
            );
            // Counter & threshold of hmac_writeprotected counter.
            assert_eq!(ops::test_get_counter(OID_COUNTER_HMAC_WRITEPROTECTED), i);
            assert_eq!(
                ops::test_get_threshold(OID_COUNTER_HMAC_WRITEPROTECTED),
                SMALL_MONOTONIC_COUNTER_MAX_USE,
            );
        }

        // Even a correct password doesn't work anymore.
        assert_eq!(
            stretch_password(&mut memory, "pw", PasswordStretchAlgo::V1,).await,
            Err(Error::SecureChip(SecureChipError::IncorrectPassword,)),
        );
        let stretched = [0u8; KDF_LEN];
        assert_eq!(stretched.as_slice(), [0u8; KDF_LEN].as_slice());
    }
}
