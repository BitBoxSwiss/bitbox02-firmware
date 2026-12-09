// SPDX-License-Identifier: Apache-2.0

use alloc::boxed::Box;
use core::{future::poll_fn, task::Poll};
use embassy_futures::select::{Either, select};
use embassy_sync::waitqueue::AtomicWaker;
use embedded_hal::i2c::{ErrorKind, ErrorType, NoAcknowledgeSource, Operation};
use embedded_hal_async::delay::DelayNs;
use zeroize::Zeroizing;

#[cfg(not(test))]
use bitbox02_sys as ffi;
#[cfg(test)]
use tests::ffi;

static WAKER: AtomicWaker = AtomicWaker::new();

pub(crate) struct I2c {
    bitrate: u16,
}

impl I2c {
    pub(crate) fn new() -> Self {
        Self { bitrate: 1000 }
    }
}

struct TransferGuard(bool);

impl Drop for TransferGuard {
    fn drop(&mut self) {
        if self.0 {
            // Disable all IRQ access before releasing the driver or any caller buffers.
            unsafe { ffi::async_i2c_cancel() };
        }
    }
}

impl ErrorType for I2c {
    type Error = ErrorKind;
}

impl embedded_hal_async::i2c::I2c for I2c {
    async fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), ErrorKind> {
        if address >= 128 {
            return Err(ErrorKind::Other);
        }
        let mut staging = Box::new(Zeroizing::new([0; 1557]));
        let mut guard = TransferGuard(true);
        if unsafe { ffi::async_i2c_set_bitrate(self.bitrate) } != 0 {
            return Err(ErrorKind::Other);
        }
        let mut start = 0;
        while start < operations.len() {
            let read = matches!(operations[start], Operation::Read(_));
            let mut end = start;
            let mut length = 0usize;
            while end < operations.len() && matches!(operations[end], Operation::Read(_)) == read {
                let len = match &operations[end] {
                    Operation::Read(data) => data.len(),
                    Operation::Write(data) => data.len(),
                };
                if len == 0 || len > staging.len() - length {
                    return Err(ErrorKind::Other);
                }
                if let Operation::Write(data) = &operations[end] {
                    staging[length..length + len].copy_from_slice(data);
                }
                length += len;
                end += 1;
            }
            let status = unsafe {
                ffi::async_i2c_start(
                    address,
                    staging.as_ptr(),
                    length,
                    read,
                    end == operations.len(),
                )
            };
            if status != 0 {
                return Err(ErrorKind::Bus);
            }
            let completion = poll_fn(|cx| {
                WAKER.register(cx.waker());
                match unsafe { ffi::async_i2c_status() } {
                    1 => Poll::Pending,
                    0 => Poll::Ready(Ok(())),
                    -1 => Poll::Ready(Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Unknown))),
                    _ => Poll::Ready(Err(ErrorKind::Bus)),
                }
            });
            match select(completion, bitbox_time::Timer.delay_ms(100)).await {
                Either::First(result) => result?,
                Either::Second(()) => return Err(ErrorKind::Bus),
            }
            unsafe { ffi::async_i2c_result(staging.as_mut_ptr(), if read { length } else { 0 }) };
            if read {
                let mut offset = 0;
                for operation in &mut operations[start..end] {
                    if let Operation::Read(data) = operation {
                        data.copy_from_slice(&staging[offset..offset + data.len()]);
                        offset += data.len();
                    }
                }
            }
            zeroize::Zeroize::zeroize(&mut *staging);
            start = end;
        }
        guard.0 = false;
        Ok(())
    }
}

impl bitbox_securechip::Bus for I2c {
    async fn wake(&mut self) -> Result<(), ErrorKind> {
        struct WakeGuard;
        impl Drop for WakeGuard {
            fn drop(&mut self) {
                unsafe { ffi::async_i2c_wake(false) };
            }
        }
        let _guard = WakeGuard;
        unsafe { ffi::async_i2c_wake(true) };
        crate::delay(core::time::Duration::from_micros(70));
        Ok(())
    }

    fn set_bitrate(&mut self, khz: u16) {
        self.bitrate = khz.clamp(100, 400);
    }
}

#[unsafe(no_mangle)]
extern "C" fn rust_async_i2c_wake() {
    WAKER.wake();
}

#[cfg(test)]
mod tests;
