// SPDX-License-Identifier: Apache-2.0

use crate::Error;
use bitbox_securechip_sys as ffi;
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_time::{Instant, Timer};
use embedded_hal_async::i2c::I2c;

static IN_USE: AtomicBool = AtomicBool::new(false);

struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        IN_USE.store(false, Ordering::Release);
    }
}

pub async fn init(mut i2c: impl I2c) -> Result<(), Error> {
    if IN_USE.swap(true, Ordering::Acquire) {
        return Err(Error::Status(ffi::IFX_I2C_STACK_BUSY as i32));
    }
    let _guard = Guard;

    // The SDK has one context. Only this future drives callbacks, so cancellation leaves
    // no pending callback outside the context reset by the next init.
    let mut request = unsafe { ffi::bb_optiga_i2c_init() };
    #[cfg(feature = "optiga-rtt")]
    let (mut register, mut last) = (0, None);
    #[cfg(feature = "optiga-rtt")]
    let (mut transfers, mut failures, mut first_error) = (0u32, 0u32, None);
    while u32::from(request.status) == ffi::IFX_I2C_STACK_BUSY {
        let success = if !request.data.is_null() {
            // The PAL checks the range against the static SDK frame. The SDK cannot
            // access it again until the transfer has finished and we call advance.
            let data = unsafe {
                core::slice::from_raw_parts_mut(request.data, usize::from(request.length))
            };
            let result = if request.read {
                i2c.read(request.address, data).await
            } else {
                i2c.write(request.address, data).await
            };
            let success = result.is_ok();
            #[cfg(feature = "optiga-rtt")]
            {
                transfers += 1;
                failures += u32::from(!success);
                let direction = if request.read { "read" } else { "write" };
                if !request.read {
                    register = data[0];
                }
                if let Err(error) = result
                    && first_error.is_none()
                {
                    first_error = Some((transfers, direction, register, error));
                }
                last = Some((request.address, direction, request.length, success));
            }
            success
        } else {
            assert_ne!(request.delay_us, 0);
            Timer::after_micros(u64::from(request.delay_us) + 1).await;
            true
        };
        request = unsafe { ffi::bb_optiga_i2c_advance(success, Instant::now().as_millis() as u32) };
    }
    if u32::from(request.status) != ffi::IFX_I2C_STACK_SUCCESS {
        #[cfg(feature = "optiga-rtt")]
        if let Some((address, direction, length, success)) = last {
            log::error!(
                "OPTIGA init: {failures}/{transfers} I2C transfers failed, \
                 last {direction} addr={address:#04x} reg={register:#04x} len={length} \
                 success={success}",
            );
            if let Some((transfer, direction, register, error)) = first_error {
                log::debug!(
                    "OPTIGA init: first I2C error on transfer {transfer}, \
                     {direction} reg={register:#04x} {error:?}",
                );
            }
        }
        return Err(Error::from_status(i32::from(request.status)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;
    use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
    use embassy_sync::{blocking_mutex::raw::NoopRawMutex, mutex::Mutex};
    use embassy_time::{Duration, MockDriver};
    use embedded_hal_async::i2c::{ErrorKind, ErrorType, NoAcknowledgeSource, Operation};
    use hex_lit::hex;
    use util::bb02_async::{Task, spin};

    #[derive(Default)]
    struct Bus {
        nacks: usize,
        step: usize,
    }

    impl ErrorType for Bus {
        type Error = ErrorKind;
    }

    impl I2c for Bus {
        async fn transaction(
            &mut self,
            address: u8,
            operations: &mut [Operation<'_>],
        ) -> Result<(), Self::Error> {
            assert_eq!(address, 0x30);
            match (self.step, operations) {
                (0, [Operation::Write(data)]) => {
                    assert_eq!(*data, hex!("84"));
                    if self.nacks > 0 {
                        self.nacks -= 1;
                        return Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address));
                    }
                }
                (1, [Operation::Read(data)]) => data.copy_from_slice(&hex!("00000190")),
                (2, [Operation::Write(data)]) => assert_eq!(*data, hex!("810115")),
                (3, [Operation::Write(data)]) => assert_eq!(*data, hex!("81")),
                (4, [Operation::Read(data)]) => data.copy_from_slice(&hex!("0115")),
                _ => panic!("unexpected transfer at step {}", self.step),
            }
            self.step += 1;
            Ok(())
        }
    }

    #[async_test::test]
    async fn test_init_shared_bus() {
        let clock = MockDriver::get();
        let bus = Mutex::<NoopRawMutex, _>::new(Bus::default());
        let mut device = I2cDevice::new(&bus);
        let mut task: Task<_> = Box::pin(init(&mut device));
        let touch = bus.try_lock().unwrap();
        assert!(spin(&mut task).is_pending());
        assert_eq!(touch.step, 0);
        drop(touch);
        assert!(spin(&mut task).is_pending());
        assert_eq!(bus.try_lock().unwrap().step, 1);
        assert_eq!(init(&mut I2cDevice::new(&bus)).await, Err(Error::Status(1)));
        drop(task);

        *bus.try_lock().unwrap() = Bus { nacks: 1, step: 0 };
        let mut task: Task<_> = Box::pin(init(&mut device));
        assert!(spin(&mut task).is_pending());
        clock.advance(Duration::from_micros(999));
        assert!(spin(&mut task).is_pending());
        assert_eq!(bus.try_lock().unwrap().step, 0);
        clock.advance(Duration::from_micros(2));
        for step in 1..=5 {
            assert!(spin(&mut task).is_pending());
            clock.advance(Duration::from_micros(49));
            assert!(spin(&mut task).is_pending());
            assert_eq!(bus.try_lock().unwrap().step, step);
            clock.advance(Duration::from_micros(2));
        }
        assert_eq!(spin(&mut task), core::task::Poll::Ready(Ok(())));
        drop(task);

        *bus.try_lock().unwrap() = Bus {
            nacks: 201,
            step: 0,
        };
        let mut task: Task<_> = Box::pin(init(&mut device));
        for _ in 0..200 {
            assert!(spin(&mut task).is_pending());
            clock.advance(Duration::from_millis(2));
        }
        assert!(matches!(spin(&mut task), core::task::Poll::Ready(Err(_))));
        assert_eq!(bus.try_lock().unwrap().nacks, 0);
    }
}
