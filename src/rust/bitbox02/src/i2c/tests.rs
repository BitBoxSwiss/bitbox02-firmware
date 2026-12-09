// SPDX-License-Identifier: Apache-2.0

use super::*;
use bitbox_securechip::Bus as _;
use core::{
    future::Future,
    pin::pin,
    task::{Context, Waker},
};
use embedded_hal_async::i2c::I2c as _;
use std::{cell::RefCell, vec::Vec};

#[derive(Default)]
struct State {
    status: i32,
    buffer: Vec<u8>,
    transfers: Vec<(bool, bool, Vec<u8>)>,
    cancelled: bool,
    wake_levels: Vec<bool>,
    pending: bool,
    source: usize,
}
std::thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

pub(super) mod ffi {
    use super::*;
    pub unsafe fn async_i2c_set_bitrate(khz: u16) -> i32 {
        assert!([100, 400, 1000].contains(&khz));
        0
    }
    pub unsafe fn async_i2c_start(
        address: u8,
        data: *const u8,
        len: usize,
        read: bool,
        stop: bool,
    ) -> i32 {
        assert_eq!(address, 0x60);
        STATE.with_borrow_mut(|state| {
            state.buffer = if read {
                vec![0x42; len]
            } else {
                unsafe { core::slice::from_raw_parts(data, len) }.to_vec()
            };
            state.source = data as usize;
            state.transfers.push((read, stop, state.buffer.clone()));
            state.status = i32::from(state.pending);
        });
        0
    }
    pub unsafe fn async_i2c_status() -> i32 {
        STATE.with_borrow(|state| state.status)
    }
    pub unsafe fn async_i2c_result(data: *mut u8, len: usize) {
        STATE.with_borrow_mut(|state| {
            assert_eq!(state.status, 0);
            unsafe { core::ptr::copy_nonoverlapping(state.buffer.as_ptr(), data, len) };
            state.buffer.fill(0);
        });
    }
    pub unsafe fn async_i2c_cancel() {
        STATE.with_borrow_mut(|state| {
            state.cancelled = true;
            state.buffer.fill(0);
        });
    }
    pub unsafe fn async_i2c_wake(low: bool) {
        STATE.with_borrow_mut(|state| state.wake_levels.push(low));
    }
}

#[async_test::test]
async fn test_transaction_repeated_start() {
    STATE.set(State::default());
    let mut driver = I2c::new();
    let mut output = [0; 3];
    let mut output2 = [0; 2];
    driver
        .transaction(
            0x60,
            &mut [
                Operation::Write(&[1, 2]),
                Operation::Write(&[3]),
                Operation::Read(&mut output),
                Operation::Read(&mut output2),
            ],
        )
        .await
        .unwrap();
    assert_eq!(output, [0x42; 3]);
    assert_eq!(output2, [0x42; 2]);
    STATE.with_borrow(|state| {
        assert_eq!(
            state.transfers,
            [(false, false, vec![1, 2, 3]), (true, true, vec![0x42; 5])]
        );
        assert!(!state.cancelled);
        assert!(state.buffer.iter().all(|byte| *byte == 0));
    });
}

#[async_test::test]
async fn test_transaction_cancel_and_late_irq() {
    STATE.set(State {
        pending: true,
        ..Default::default()
    });
    let mut driver = I2c::new();
    let caller = [0xa5; 32];
    {
        let mut future = pin!(driver.write(0x60, &caller));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(future.as_mut().poll(&mut cx), Poll::Pending);
        STATE.with_borrow(|state| {
            assert_eq!(state.buffer, caller);
            assert_ne!(state.source, caller.as_ptr() as usize);
        });
    }
    STATE.with_borrow_mut(|state| {
        assert!(state.cancelled);
        assert!(state.buffer.iter().all(|byte| *byte == 0));
        state.pending = false;
    });
    rust_async_i2c_wake();
    driver.write(0x60, &[7]).await.unwrap();
    assert_eq!(caller, [0xa5; 32]);
}

#[async_test::test]
async fn test_transaction_nack() {
    STATE.set(State {
        pending: true,
        ..Default::default()
    });
    let mut driver = I2c::new();
    let mut output = [0xaa; 4];
    {
        let mut future = pin!(driver.read(0x60, &mut output));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(future.as_mut().poll(&mut cx), Poll::Pending);
        STATE.with_borrow_mut(|state| state.status = -1);
        assert_eq!(
            future.as_mut().poll(&mut cx),
            Poll::Ready(Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Unknown)))
        );
    }
    assert_eq!(output, [0xaa; 4]);
    STATE.with_borrow(|state| assert!(state.cancelled));
}

#[async_test::test]
async fn test_wake_completes_without_yielding() {
    STATE.set(State::default());
    let mut driver = I2c::new();
    {
        let mut future = pin!(driver.wake());
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
        STATE.with_borrow(|state| assert_eq!(state.wake_levels, [true, false]));
    }
    STATE.with_borrow(|state| assert_eq!(state.wake_levels, [true, false]));
}

#[async_test::test]
async fn test_transaction_timeout() {
    STATE.set(State {
        pending: true,
        ..Default::default()
    });
    let mut driver = I2c::new();
    assert_eq!(driver.write(0x60, &[1, 2, 3]).await, Err(ErrorKind::Bus));
    STATE.with_borrow(|state| {
        assert_eq!(state.transfers.len(), 1);
        assert!(state.cancelled);
        assert!(state.buffer.iter().all(|byte| *byte == 0));
    });
}
