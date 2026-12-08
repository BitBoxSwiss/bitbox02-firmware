// SPDX-License-Identifier: Apache-2.0

use core::{cell::RefCell, task::Waker};
use critical_section::Mutex;
use embassy_time_driver::Driver;
use embassy_time_queue_utils::Queue;

struct TimeDriver(Mutex<RefCell<Queue>>);

embassy_time_driver::time_driver_impl!(static DRIVER: TimeDriver =
    TimeDriver(Mutex::new(RefCell::new(Queue::new()))));

impl TimeDriver {
    fn update(&self, queue: &mut Queue) {
        loop {
            let deadline = queue.next_expiration(self.now());
            if unsafe { bitbox02_sys::async_timer_alarm(deadline) } {
                break;
            }
        }
    }
}

impl Driver for TimeDriver {
    fn now(&self) -> u64 {
        unsafe { bitbox02_sys::async_timer_now() }
    }

    fn schedule_wake(&self, at: u64, waker: &Waker) {
        critical_section::with(|cs| {
            let mut queue = self.0.borrow(cs).borrow_mut();
            queue.schedule_wake(at, waker);
            self.update(&mut queue);
        });
    }
}

#[unsafe(no_mangle)]
extern "C" fn rust_async_timer_wake() {
    critical_section::with(|cs| DRIVER.update(&mut DRIVER.0.borrow(cs).borrow_mut()));
}
