// SPDX-License-Identifier: Apache-2.0

use crate::asynch::Bus;
use crate::asynch::{Error, SecureChipError};
use alloc::{boxed::Box, rc::Rc};
use bitbox_securechip_sys as sdk;
use bitbox_time::Clock;
use core::{
    marker::PhantomData,
    sync::atomic::{AtomicBool, Ordering},
};
use embassy_futures::select::{Either, select};
#[cfg(test)]
use embedded_hal_async::i2c::I2c;
use zeroize::{Zeroize, Zeroizing};

mod commands;
#[cfg(test)]
#[allow(dead_code)]
mod regression;

#[unsafe(no_mangle)]
extern "C" fn rust_async_optiga_wake() {
    commands::ops::callback_wake();
}

/// The SDK is a singleton. Keep this driver on one task.
pub struct Optiga<I, D> {
    i2c: I,
    clock: D,
    #[cfg(feature = "factory-setup")]
    binding_secret: &'static Zeroizing<[u8; 32]>,
    initialized: bool,
    in_flight: bool,
    _local: PhantomData<Rc<()>>,
}

impl<I: Bus, D: Clock> Optiga<I, D> {
    pub fn new(i2c: I, clock: D, binding_secret: Box<Zeroizing<[u8; 32]>>) -> Result<Self, Error> {
        static TAKEN: AtomicBool = AtomicBool::new(false);
        if TAKEN.swap(true, Ordering::AcqRel) {
            return Err(Error::SecureChip(SecureChipError::OptigaCreate));
        }
        // SDK callbacks can outlive a cancelled future or a dropped driver.
        let binding_secret = Box::leak(binding_secret);
        let status = unsafe { sdk::bb_async_optiga_create(binding_secret.as_ptr()) };
        if status != 0 {
            return Err(crate::asynch::error_from_status(status as i32));
        }
        Ok(Self {
            i2c,
            clock,
            #[cfg(feature = "factory-setup")]
            binding_secret,
            initialized: false,
            in_flight: false,
            _local: PhantomData,
        })
    }

    async fn run<T>(&mut self, future: impl core::future::Future<Output = T>) -> T {
        unsafe {
            sdk::bb_async_optiga_time(self.clock.now_us());
        }
        if self.in_flight {
            unsafe {
                sdk::bb_async_optiga_complete(core::ptr::null(), 0, false);
            }
            self.in_flight = false;
        }
        let transport = async {
            let mut buffer = Box::new(Zeroizing::new([0; 1557]));
            loop {
                unsafe {
                    sdk::bb_async_optiga_time(self.clock.now_us());
                }
                let request =
                    unsafe { sdk::bb_async_optiga_request(buffer.as_mut_ptr(), buffer.len()) };
                let length = usize::from(request.length);
                assert!(length <= buffer.len());
                match request.kind {
                    1 | 2 => {
                        self.in_flight = true;
                        self.i2c.set_bitrate(request.bitrate);
                        let result = if request.kind == 1 {
                            self.i2c.write(request.address, &buffer[..length]).await
                        } else {
                            self.i2c.read(request.address, &mut buffer[..length]).await
                        };
                        unsafe {
                            sdk::bb_async_optiga_time(self.clock.now_us());
                            sdk::bb_async_optiga_complete(buffer.as_ptr(), length, result.is_ok());
                        }
                        self.in_flight = false;
                        buffer.zeroize();
                    }
                    0 if request.deadline_us != u64::MAX => {
                        let delay = request.deadline_us.saturating_sub(self.clock.now_us());
                        self.clock
                            .delay_us(delay.min(u64::from(u32::MAX)) as u32)
                            .await;
                        unsafe {
                            sdk::bb_async_optiga_time(self.clock.now_us());
                            sdk::bb_async_optiga_timer();
                        }
                    }
                    0 => core::future::pending::<()>().await,
                    _ => panic!("invalid Optiga transport request"),
                }
                embassy_futures::yield_now().await;
            }
        };
        match select(future, transport).await {
            Either::First(result) => result,
            Either::Second(()) => unreachable!(),
        }
    }

    fn ready(&self) -> Result<(), Error> {
        if self.initialized {
            Ok(())
        } else {
            Err(Error::SecureChip(SecureChipError::Ifs))
        }
    }

    pub async fn setup(&mut self, memory: &mut impl bitbox_hal::Memory) -> Result<(), Error> {
        self.initialized = false;
        self.run(commands::ops::application(true, true)).await?;
        self.configure_v1(memory).await?;
        self.verify_config().await?;
        self.initialized = true;
        Ok(())
    }

    async fn configure_object(&mut self, oid: u16, protected: bool) -> Result<bool, Error> {
        let actual = self
            .run(commands::ops::read_metadata(oid, protected))
            .await?;
        let lcso = tag(&actual, 0xc0)?;
        if lcso.len() != 1 {
            return Err(metadata_error());
        }
        if lcso[0] >= 7 {
            return Ok(false);
        }
        let expected = metadata(oid);
        self.run(commands::ops::write_metadata(oid, protected, &expected))
            .await?;
        Ok(true)
    }

    async fn verify_object(&mut self, oid: u16) -> Result<(), Error> {
        let expected = metadata(oid);
        let actual = self.run(commands::ops::read_metadata(oid, true)).await?;
        let mut offset = 2;
        while offset < expected.len() {
            let key = expected[offset];
            if tag(&expected, key)? != tag(&actual, key)? {
                return Err(Error::SecureChip(SecureChipError::ConfigMismatch));
            }
            offset += 2 + usize::from(expected[offset + 1]);
        }
        Ok(())
    }

    async fn configure_v1(&mut self, memory: &mut impl bitbox_hal::Memory) -> Result<(), Error> {
        use bitbox_hal::memory::OptigaConfigVersion;
        let version = memory
            .get_optiga_config_version()
            .map_err(|_| Error::SecureChip(SecureChipError::Memory))?;
        if version != OptigaConfigVersion::V1 {
            self.configure_object(0xf1d4, true).await?;
            self.configure_object(0xe122, true).await?;
            self.verify_object(0xf1d4).await?;
            self.verify_object(0xe122).await?;
            memory
                .set_optiga_config_version(OptigaConfigVersion::V1)
                .map_err(|_| Error::SecureChip(SecureChipError::Memory))?;
        }
        Ok(())
    }

    async fn verify_config(&mut self) -> Result<(), Error> {
        for oid in OBJECTS {
            self.verify_object(oid).await?;
        }
        Ok(())
    }

    /// Provisions and irreversibly locks chip objects using the persistent binding secret.
    #[cfg(feature = "factory-setup")]
    pub async fn provision(&mut self, memory: &mut impl bitbox_hal::Memory) -> Result<(), Error> {
        self.initialized = false;
        self.run(commands::ops::application(true, false)).await?;
        let current = self
            .run(commands::ops::read_metadata(0xe140, false))
            .await?;
        let lcso = tag(&current, 0xc0)?;
        if lcso.len() != 1 {
            return Err(metadata_error());
        }
        if lcso[0] < 7 {
            let secret = self.binding_secret;
            self.run(commands::ops::write_binding(secret)).await?;
            self.configure_object(0xe140, false).await?;
        }
        for oid in [
            0xe200, 0xf1d0, 0xf1d1, 0xe120, 0xe0f1, 0xf1d2, 0xf1d3, 0xe121,
        ] {
            if oid == 0xe120 {
                let actual = self.run(commands::ops::read_metadata(oid, true)).await?;
                let lcso = tag(&actual, 0xc0)?;
                if lcso.len() != 1 {
                    return Err(metadata_error());
                }
                if lcso[0] < 7 {
                    let mut counter = [0; 8];
                    counter[4..].copy_from_slice(&590_000u32.to_be_bytes());
                    self.run(commands::ops::util_write_data(oid, 0x40, 0, &counter))
                        .await?;
                }
            }
            if self.configure_object(oid, true).await? && oid == 0xf1d1 {
                self.run(commands::ops::util_write_data(oid, 0x40, 0, &[0; 140]))
                    .await?;
            }
        }
        self.run(commands::ops::application(false, true)).await?;
        self.setup(memory).await
    }

    pub async fn random(&mut self) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        self.ready()?;
        self.run(commands::random()).await
    }
    pub async fn kdf(&mut self, msg: &[u8; 32]) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        self.ready()?;
        self.run(commands::kdf(msg)).await
    }
    pub async fn stretch_password(
        &mut self,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: bitbox_hal::memory::PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        self.ready()?;
        self.run(commands::stretch_password(memory, password, algo))
            .await
    }
    pub async fn init_new_password(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
        password: &str,
        algo: bitbox_hal::memory::PasswordStretchAlgo,
    ) -> Result<Box<Zeroizing<[u8; 32]>>, Error> {
        self.ready()?;
        self.run(commands::init_new_password(random, memory, password, algo))
            .await
    }
    pub async fn reset_keys(
        &mut self,
        random: &mut impl bitbox_hal::Random,
        memory: &mut impl bitbox_hal::Memory,
    ) -> Result<(), ()> {
        self.ready().map_err(|_| ())?;
        self.run(commands::reset_keys(random, memory)).await
    }
    pub async fn attestation_sign(&mut self, challenge: &[u8; 32]) -> Result<[u8; 64], ()> {
        self.ready().map_err(|_| ())?;
        let mut signature = [0; 64];
        self.run(commands::attestation_sign(challenge, &mut signature))
            .await?;
        Ok(signature)
    }
    pub async fn gen_attestation_key(&mut self) -> Result<[u8; 64], Error> {
        self.ready()?;
        self.run(commands::ops::genkey()).await
    }
    pub async fn monotonic_increments_remaining(&mut self) -> Result<u32, ()> {
        self.ready().map_err(|_| ())?;
        self.run(commands::monotonic_increments_remaining()).await
    }
    pub fn model(&self) -> Result<bitbox_hal::securechip::Model, Error> {
        self.ready()?;
        assert_eq!(
            commands::model().unwrap(),
            crate::asynch::Model::OptigaTrustM3
        );
        Ok(bitbox_hal::securechip::Model::OptigaTrustM3)
    }
    #[cfg(any(feature = "app-u2f", feature = "factory-setup"))]
    pub async fn u2f_counter_set(&mut self, counter: u32) -> Result<(), ()> {
        self.ready().map_err(|_| ())?;
        self.run(commands::u2f_counter_set(counter)).await
    }
    #[cfg(feature = "app-u2f")]
    pub async fn u2f_counter_inc(&mut self) -> Result<u32, ()> {
        self.ready().map_err(|_| ())?;
        self.run(commands::u2f_counter_inc()).await
    }
}

const OBJECTS: [u16; 11] = [
    0xe140, 0xe200, 0xf1d0, 0xf1d1, 0xe0f1, 0xe120, 0xf1d2, 0xf1d3, 0xe121, 0xf1d4, 0xe122,
];

fn metadata_error() -> Error {
    Error::SecureChip(SecureChipError::OptigaUnexpectedMetadata)
}

fn metadata(oid: u16) -> alloc::vec::Vec<u8> {
    let mut bytes = alloc::vec![0; 46];
    let len = unsafe { sdk::bb_async_optiga_metadata(oid, bytes.as_mut_ptr(), bytes.len()) };
    assert!(len >= 2 && len <= bytes.len());
    bytes.truncate(len);
    bytes
}

fn tag(metadata: &[u8], key: u8) -> Result<&[u8], Error> {
    if metadata.len() < 2 || metadata[0] != 0x20 || usize::from(metadata[1]) != metadata.len() - 2 {
        return Err(metadata_error());
    }
    let mut remaining = &metadata[2..];
    let mut result = None;
    while !remaining.is_empty() {
        if remaining.len() < 2 {
            return Err(metadata_error());
        }
        let len = usize::from(remaining[1]);
        if remaining.len() < 2 + len {
            return Err(metadata_error());
        }
        if remaining[0] == key {
            if result.is_some() {
                return Err(metadata_error());
            }
            result = Some(&remaining[2..2 + len]);
        }
        remaining = &remaining[2 + len..];
    }
    result.ok_or_else(metadata_error)
}

#[unsafe(no_mangle)]
extern "C" fn rust_async_optiga_alloc(size: usize) -> *mut core::ffi::c_void {
    use alloc::alloc::{Layout, alloc_zeroed};
    const ALIGN: usize = 16;
    let Some(total) = size.checked_add(ALIGN) else {
        return core::ptr::null_mut();
    };
    let Ok(layout) = Layout::from_size_align(total, ALIGN) else {
        return core::ptr::null_mut();
    };
    let ptr = unsafe { alloc_zeroed(layout) };
    if ptr.is_null() {
        return ptr.cast();
    }
    unsafe {
        ptr.cast::<usize>().write(total);
        ptr.add(ALIGN).cast()
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rust_async_optiga_free(ptr: *mut core::ffi::c_void) {
    use alloc::alloc::{Layout, dealloc};
    if ptr.is_null() {
        return;
    }
    unsafe {
        let base = ptr.cast::<u8>().sub(16);
        let total = base.cast::<usize>().read();
        let layout = Layout::from_size_align(total, 16).unwrap();
        core::slice::from_raw_parts_mut(base, total).zeroize();
        dealloc(base, layout);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hex_lit::hex;

    #[async_test::test]
    async fn test_setup_nack_and_cancellation() {
        use core::cell::Cell;
        use core::{
            future::Future,
            pin::pin,
            task::{Context, Poll, Waker},
        };
        use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
        use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
        use embedded_hal::i2c::{ErrorKind, NoAcknowledgeSource, Operation};
        struct Bus(Rc<Cell<u32>>);
        impl embedded_hal::i2c::ErrorType for Bus {
            type Error = ErrorKind;
        }
        impl I2c for Bus {
            async fn transaction(
                &mut self,
                address: u8,
                _: &mut [Operation<'_>],
            ) -> Result<(), ErrorKind> {
                assert_eq!(address, 0x30);
                self.0.set(self.0.get() + 1);
                assert!(self.0.get() < 1000);
                embassy_futures::yield_now().await;
                Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address))
            }
        }
        struct Time(u64);
        impl embedded_hal_async::delay::DelayNs for Time {
            async fn delay_ns(&mut self, ns: u32) {
                self.0 += u64::from(ns).div_ceil(1000).max(1);
                assert!(self.0 < 60_000_000);
                embassy_futures::yield_now().await;
            }
        }
        impl Clock for Time {
            fn now_us(&self) -> u64 {
                self.0
            }
        }
        let transfers = Rc::new(Cell::new(0));
        let bus = Mutex::<CriticalSectionRawMutex, _>::new(Bus(transfers.clone()));
        let mut driver = Optiga::new(
            I2cDevice::new(&bus),
            Time(0),
            Box::new(Zeroizing::new([1; 32])),
        )
        .unwrap();
        let mut memory = bitbox_platform_host::memory::FakeMemory::new();
        {
            let mut future = pin!(driver.setup(&mut memory));
            let mut context = Context::from_waker(Waker::noop());
            for _ in 0..10000 {
                assert_eq!(future.as_mut().poll(&mut context), Poll::Pending);
                if transfers.get() > 0 {
                    break;
                }
            }
        }
        assert!(driver.in_flight);
        assert!(bus.try_lock().is_ok());
        assert!(driver.setup(&mut memory).await.is_err());
        assert!(!driver.initialized);
        assert!(transfers.get() > 1);
        assert!(driver.random().await.is_err());
    }
    #[test]
    fn test_bitrate_is_carried_by_queued_transfer() {
        let context = sdk::pal_i2c_t {
            slave_address: 0x30,
            ..Default::default()
        };
        let mut bytes = [1, 2];
        let mut staged = [0; 2];
        unsafe {
            assert_eq!(sdk::pal_i2c_set_bitrate(&context, 100), 0);
            assert_eq!(sdk::pal_i2c_write(&context, bytes.as_mut_ptr(), 2), 0);
            assert_eq!(sdk::pal_i2c_set_bitrate(&context, 400), 0);
            let request = sdk::bb_async_optiga_request(staged.as_mut_ptr(), staged.len());
            assert_eq!(request.bitrate, 100);
            assert_eq!(staged, bytes);
            sdk::bb_async_optiga_complete(staged.as_ptr(), staged.len(), true);
            assert_eq!(sdk::pal_i2c_read(&context, bytes.as_mut_ptr(), 2), 0);
            let request = sdk::bb_async_optiga_request(staged.as_mut_ptr(), staged.len());
            assert_eq!(request.bitrate, 400);
            sdk::bb_async_optiga_complete(staged.as_ptr(), staged.len(), true);
            assert_eq!(sdk::pal_i2c_set_bitrate(&context, 0), 1);
        }
    }

    #[test]
    fn test_tag() {
        let bytes = hex!("2009c00107d00100d101ff");
        assert_eq!(tag(&bytes, 0xc0).unwrap(), [7]);
        assert_eq!(tag(&bytes, 0xd1).unwrap(), [255]);
        for end in 0..bytes.len() {
            assert!(tag(&bytes[..end], 0xc0).is_err());
        }
        assert!(tag(&hex!("2006c00107c00107"), 0xc0).is_err());
        assert!(tag(&hex!("2004c00107d0"), 0xc0).is_err());
        assert!(tag(&hex!("2005c00107d001"), 0xc0).is_err());
        assert!(tag(&bytes, 0xe8).is_err());
    }

    #[test]
    fn test_metadata() {
        for oid in OBJECTS {
            let bytes = metadata(oid);
            assert_eq!(tag(&bytes, 0xc0).unwrap(), [7]);
            for key in [0xd0, 0xd1, 0xd3] {
                assert!(tag(&bytes, key).is_ok());
            }
        }
    }

    #[test]
    fn test_alloc() {
        for size in [0, 1, 15, 16, 1557] {
            let ptr = rust_async_optiga_alloc(size);
            assert!(!ptr.is_null());
            assert_eq!(ptr as usize % 16, 0);
            unsafe {
                let bytes = core::slice::from_raw_parts_mut(ptr.cast::<u8>(), size);
                assert!(bytes.iter().all(|byte| *byte == 0));
                bytes.fill(0x55);
                rust_async_optiga_free(ptr);
            }
        }
        assert!(rust_async_optiga_alloc(usize::MAX).is_null());
        unsafe {
            rust_async_optiga_free(core::ptr::null_mut());
        }
    }
}
