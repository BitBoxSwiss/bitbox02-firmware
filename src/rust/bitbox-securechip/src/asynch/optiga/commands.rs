// SPDX-License-Identifier: Apache-2.0

use crate::asynch::{Error, Model, PasswordStretchAlgo, SecureChipError};
use alloc::boxed::Box;
use bitbox_hal::{Memory, Random};
use util::sha2::{hmac_sha256, hmac_sha256_overwrite, sha256};
use zeroize::Zeroizing;

mod ffi {
    pub use bitbox_securechip_sys::*;
    pub use bitbox_securechip_sys::{
        bb_async_optiga_busy as optiga_ops_set_status_busy,
        bb_async_optiga_status as optiga_ops_get_status,
    };
    pub unsafe fn optiga_util_instance() -> *mut optiga_util_t {
        unsafe { bb_async_optiga_util().cast() }
    }
    pub unsafe fn optiga_crypt_instance() -> *mut optiga_crypt_t {
        unsafe { bb_async_optiga_crypt().cast() }
    }
}
pub(super) mod ops {
    include!("ops.rs");
}
mod der {
    include!("der.rs");
}
include!("operations.rs");
