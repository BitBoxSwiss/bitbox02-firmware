// SPDX-License-Identifier: Apache-2.0

use core::{future::poll_fn, task::Poll};
use embedded_hal_async::i2c::{ErrorKind, ErrorType, I2c, NoAcknowledgeSource, Operation};
use futures_core::task::__internal::AtomicWaker;

#[cfg(not(test))]
use bitbox02_sys as ffi;
#[cfg(test)]
use tests::ffi;

static WAKER: AtomicWaker = AtomicWaker::new();

pub(crate) struct SamdI2c;

struct TransferGuard(bool);

impl Drop for TransferGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { ffi::i2c_ecc_cancel() };
        }
        WAKER.take();
    }
}

impl ErrorType for SamdI2c {
    type Error = ErrorKind;
}

impl I2c for SamdI2c {
    async fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), ErrorKind> {
        if address > 0x7f {
            return Err(ErrorKind::Bus);
        }
        // The driver sends STOP after every transfer, so it cannot split a transaction.
        let (tx, len, rx): (_, _, &mut [u8]) = match operations {
            [] => return Ok(()),
            [Operation::Read(data)] => (core::ptr::null(), data.len(), data),
            [Operation::Write(data)] => (data.as_ptr(), data.len(), &mut []),
            _ => return Err(ErrorKind::Bus),
        };
        if !unsafe { ffi::i2c_ecc_start(address, tx, len) } {
            return Err(ErrorKind::Bus);
        }
        let mut guard = TransferGuard(true);
        let result = poll_fn(|cx| {
            WAKER.register(cx.waker());
            let data = if rx.is_empty() {
                core::ptr::null_mut()
            } else {
                rx.as_mut_ptr()
            };
            match unsafe { ffi::i2c_ecc_poll(data, rx.len()) } {
                1 => Poll::Pending,
                0 => Poll::Ready(Ok(())),
                -1 => Poll::Ready(Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Unknown))),
                _ => Poll::Ready(Err(ErrorKind::Bus)),
            }
        })
        .await;
        guard.0 = matches!(result, Err(ErrorKind::Bus));
        result
    }
}

#[unsafe(no_mangle)]
extern "C" fn rust_i2c_ecc_wake() {
    WAKER.wake();
}

#[cfg(test)]
mod tests;
