// SPDX-License-Identifier: Apache-2.0

#![no_std]

use core::time::Duration;

pub trait Clock: embedded_hal_async::delay::DelayNs {
    fn now_us(&self) -> u64;
}

pub struct Timer;

impl bitbox_hal::timer::Timer for Timer {
    async fn delay_for(duration: Duration) {
        let micros = u64::try_from(duration.as_nanos().div_ceil(1000)).unwrap();
        embassy_time::Timer::after_micros(micros).await;
    }
}

impl embedded_hal_async::delay::DelayNs for Timer {
    async fn delay_ns(&mut self, ns: u32) {
        embassy_time::Timer::after_micros(u64::from(ns).div_ceil(1000)).await;
    }
}

impl Clock for Timer {
    fn now_us(&self) -> u64 {
        embassy_time::Instant::now().as_micros()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use bitbox_hal::timer::Timer as _;
    use core::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use std::{
        boxed::Box,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::Wake,
    };

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[async_test::test]
    async fn test_delay_for_executor_wakeup_and_cancellation() {
        let executor = Box::leak(Box::new(bitbox_executor::Executor::new()));
        let completed = Arc::new(AtomicUsize::new(0));
        let observed = completed.clone();
        executor
            .spawn(async move {
                Timer::delay_for(Duration::from_millis(5)).await;
                observed.fetch_add(1, Ordering::SeqCst);
            })
            .detach();
        assert!(executor.try_tick());
        let cancelled = executor.spawn(async {
            Timer::delay_for(Duration::from_millis(10)).await;
            panic!("cancelled task resumed");
        });
        assert!(executor.try_tick());
        drop(cancelled);
        let limit = std::time::Instant::now() + Duration::from_secs(2);
        while completed.load(Ordering::SeqCst) == 0 {
            executor.try_tick();
            assert!(std::time::Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(15));
        while executor.try_tick() {}
        assert_eq!(completed.load(Ordering::SeqCst), 1);
    }

    #[async_test::test]
    async fn test_expired_deadline() {
        let mut timer = pin!(embassy_time::Timer::at(embassy_time::Instant::from_ticks(
            0
        )));
        let mut cx = Context::from_waker(Waker::noop());
        // Embassy yields once even for an expired deadline.
        assert_eq!(timer.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(timer.as_mut().poll(&mut cx), Poll::Ready(()));
    }

    #[test]
    fn test_queue_rollover() {
        let mut queue = embassy_time_queue_utils::Queue::new();
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(count.clone());
        let deadline = u64::from(u32::MAX) + 10;
        queue.schedule_wake(deadline, &waker);
        assert_eq!(queue.next_expiration(u64::from(u32::MAX)), deadline);
        assert_eq!(count.0.load(Ordering::SeqCst), 0);
        assert_eq!(queue.next_expiration(deadline), u64::MAX);
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        queue.next_expiration(deadline + 1);
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
    }
}
