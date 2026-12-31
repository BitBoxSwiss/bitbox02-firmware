// SPDX-License-Identifier: Apache-2.0

use super::*;
use alloc::{sync::Arc, task::Wake};
use core::{
    cell::RefCell,
    future::Future,
    pin::pin,
    task::{Context, Waker},
};
use hex_lit::hex;

#[derive(Default)]
struct State {
    status: i32,
    address: Option<u8>,
    reject_start: bool,
    cancelled: bool,
    woken: bool,
    tx: std::vec::Vec<u8>,
}
std::thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

pub(super) mod ffi {
    use super::*;
    pub unsafe fn i2c_ecc_start(address: u8, tx: *const u8, len: usize) -> bool {
        if STATE.with_borrow(|s| s.reject_start) {
            return false;
        }
        STATE.with_borrow_mut(|s| s.address = Some(address));
        if !tx.is_null() {
            STATE.with_borrow_mut(|s| {
                s.tx = unsafe { core::slice::from_raw_parts(tx, len) }.to_vec()
            });
        }
        true
    }
    pub unsafe fn i2c_ecc_poll(rx: *mut u8, len: usize) -> i32 {
        STATE.with_borrow(|s| {
            if s.status == 0 && !rx.is_null() {
                unsafe { core::slice::from_raw_parts_mut(rx, len) }.fill(0x55);
            }
            s.status
        })
    }
    pub unsafe fn i2c_ecc_cancel() {
        STATE.with_borrow_mut(|s| {
            s.cancelled = true;
            s.tx.fill(0);
        });
    }
}

#[async_test::test]
async fn test_transaction_rejected_start_preserves_owner() {
    struct OwnerWake;
    impl Wake for OwnerWake {
        fn wake(self: Arc<Self>) {
            STATE.with_borrow_mut(|s| s.woken = true);
        }
    }

    STATE.set(State {
        status: 1,
        ..Default::default()
    });
    let mut bus = SamdI2c;
    let data = hex!("1234");
    let mut write = pin!(bus.write(0x60, &data));
    let waker = Waker::from(Arc::new(OwnerWake));
    let mut cx = Context::from_waker(&waker);
    assert_eq!(write.as_mut().poll(&mut cx), Poll::Pending);

    STATE.with_borrow_mut(|s| s.reject_start = true);
    assert_eq!(SamdI2c.write(0x42, &hex!("ab")).await, Err(ErrorKind::Bus));
    STATE.with_borrow_mut(|s| {
        assert!(!s.cancelled);
        assert_eq!(s.address, Some(0x60));
        assert_eq!(s.tx, data);
        assert!(!s.woken);
        s.status = 0;
    });
    rust_i2c_ecc_wake();
    STATE.with_borrow(|s| assert!(s.woken));
    write.await.unwrap();
}

#[async_test::test]
async fn test_transfer_waits_for_completion() {
    STATE.set(State {
        status: 1,
        ..Default::default()
    });
    let mut bus = SamdI2c;
    let mut data = [0; 4];
    {
        let mut read = pin!(bus.read(0x42, &mut data));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(read.as_mut().poll(&mut cx), Poll::Pending);
        STATE.with_borrow_mut(|s| s.status = 0);
        rust_i2c_ecc_wake();
        read.await.unwrap();
    }
    assert_eq!(data, hex!("55555555"));
    STATE.with_borrow(|s| {
        assert_eq!(s.address, Some(0x42));
        assert!(!s.cancelled);
    });
}

#[async_test::test]
async fn test_transfer_cancel_and_late_irq() {
    STATE.set(State {
        status: 1,
        ..Default::default()
    });
    let mut bus = SamdI2c;
    let data = hex!("1234");
    {
        let mut write = pin!(bus.write(0x60, &data));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(write.as_mut().poll(&mut cx), Poll::Pending);
        STATE.with_borrow(|s| assert_eq!(s.tx, data));
    }
    STATE.with_borrow_mut(|s| {
        assert!(s.cancelled);
        assert_eq!(s.tx, hex!("0000"));
        s.status = 0;
    });
    rust_i2c_ecc_wake();
    bus.write(0x60, &data).await.unwrap();
}

#[async_test::test]
async fn test_transfer_errors() {
    for (status, error) in [
        (-1, ErrorKind::NoAcknowledge(NoAcknowledgeSource::Unknown)),
        (-2, ErrorKind::Bus),
    ] {
        STATE.set(State {
            status,
            ..Default::default()
        });
        let mut data = hex!("aabb");
        assert_eq!(SamdI2c.read(0x60, &mut data).await, Err(error));
        assert_eq!(data, hex!("aabb"));
        STATE.with_borrow(|s| assert_eq!(s.cancelled, status != -1));
    }
}

#[async_test::test]
async fn test_transaction_rejects_unsupported_requests_before_start() {
    STATE.set(State::default());
    let mut bus = SamdI2c;
    let mut data = hex!("aabb");
    assert_eq!(
        bus.write_read(0x60, &hex!("01"), &mut data).await,
        Err(ErrorKind::Bus)
    );
    assert_eq!(bus.read(0x80, &mut data).await, Err(ErrorKind::Bus));
    STATE.with_borrow(|s| {
        assert_eq!(s.address, None);
        assert!(!s.cancelled);
    });
}
