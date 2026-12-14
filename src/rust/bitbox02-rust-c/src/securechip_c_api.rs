// SPDX-License-Identifier: Apache-2.0

// Poll the same futures in this crate as the async firmware callers so the
// linker only needs one copy of the ATECC driver.
use bitbox02::securechip::c_api::{self as securechip, run_sync};
use util::bytes::BytesMut;

/// Initializes the backend-specific secure chip communication.
///
/// On the first successful call, the selected backend may also configure and lock the secure
/// chip as needed.
///
/// Returns `0` on success. Negative values are secure chip error codes. Positive values
/// are backend-specific status codes from CryptoAuthLib or the Optiga library.
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_setup() -> core::ffi::c_int {
    util::bb02_async::block_on(securechip::setup())
}

/// Fills `rand_out` with 32 bytes of randomness from the secure chip.
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_random(mut rand_out: BytesMut) -> bool {
    let Ok(random) = run_sync(securechip::random()) else {
        return false;
    };
    rand_out.as_mut().copy_from_slice(random.as_slice());
    true
}

/// Increments the U2F counter and writes the new value to `counter`.
///
/// # Safety
///
/// `counter` must point to a writable `u32`.
#[cfg(feature = "app-u2f")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rust_securechip_u2f_counter_inc(counter: *mut u32) -> bool {
    assert!(!counter.is_null());
    match run_sync(securechip::u2f_counter_inc()) {
        Ok(current) => {
            unsafe {
                *counter = current;
            }
            true
        }
        Err(()) => false,
    }
}

/// Resets the secure-chip objects involved in password stretching.
#[cfg(feature = "factory-setup")]
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_reset_keys() -> bool {
    let mut random = bitbox02::hal::random::BitBox02Random;
    let mut memory = bitbox02::hal::memory::BitBox02Memory;
    run_sync(securechip::reset_keys(&mut random, &mut memory)).is_ok()
}

/// Generates a new device attestation key and writes the public key to `pubkey_out`.
#[cfg(feature = "factory-setup")]
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_gen_attestation_key(mut pubkey_out: BytesMut) -> bool {
    let Ok(pubkey) = run_sync(securechip::gen_attestation_key()) else {
        return false;
    };
    pubkey_out.as_mut().copy_from_slice(&pubkey);
    true
}

/// Sets the U2F counter to `counter`.
///
/// This is intended for initialization only.
#[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
#[unsafe(no_mangle)]
pub extern "C" fn rust_securechip_u2f_counter_set(counter: u32) -> bool {
    run_sync(securechip::u2f_counter_set(counter)).is_ok()
}
