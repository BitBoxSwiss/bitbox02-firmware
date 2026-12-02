// SPDX-License-Identifier: Apache-2.0

use bitbox_mcu_stm32u5::pac::EXTI;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use embassy_stm32::{
    Peri,
    exti::{Channel, ExtiInput, TriggerEdge},
    gpio::{ExtiPin, Flex, Level, Output, Pin, Pull, Speed},
    i2c::{Config, I2c, Instance, Master, SclPin, SdaPin},
    interrupt::typelevel::{Binding, Handler, Interrupt},
    mode::Blocking,
    time::Hertz,
};
use embassy_time::{Duration, Instant, block_for};

static TOUCH_INTERRUPT_PENDING: AtomicBool = AtomicBool::new(false);
static TOUCH_INTERRUPT_MASK: AtomicU32 = AtomicU32::new(0);

fn delay(ms: u32) {
    block_for(Duration::from_millis(u64::from(ms)));
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TouchEvent {
    pub x: u16,
    pub y: u16,
    pub pressed: bool,
}

pub struct InterruptHandler;

impl<I: Interrupt> Handler<I> for InterruptHandler {
    unsafe fn on_interrupt() {
        let mask = TOUCH_INTERRUPT_MASK.load(Ordering::Relaxed);
        EXTI.rpr(0).write(|w| w.0 = mask);
        EXTI.fpr(0).write(|w| w.0 = mask);
        TOUCH_INTERRUPT_PENDING.store(true, Ordering::Relaxed);
        cortex_m::asm::sev();
    }
}

pub struct Touch {
    controller: Gt911,
    interrupt: ExtiInput<'static, Blocking>,
    active_level: Option<Level>,
}

impl Touch {
    pub fn reset(reset: &mut Output<'_>, interrupt_pin: Peri<'_, impl Pin>) {
        log::info!("Resetting touch controller");
        reset.set_low();
        delay(20);
        // INT low when reset is released selects the 7-bit address 0x5D.
        let mut touch_int = Flex::new(interrupt_pin);
        touch_int.set_low();
        touch_int.set_as_output(Speed::Low);
        delay(1);
        reset.set_high();
        delay(60);
        touch_int.set_as_input(Pull::None);
        delay(50);
    }

    /// Call `reset` before initialization and keep the reset output alive.
    pub fn new<T: Pin + ExtiPin, I: Instance>(
        interrupt_pin: Peri<'static, T>,
        exti: Peri<'static, T::ExtiChannel>,
        scl_pin: Peri<'static, impl SclPin<I>>,
        sda_pin: Peri<'static, impl SdaPin<I>>,
        i2c: Peri<'static, I>,
        _irq: impl Binding<<T::ExtiChannel as Channel>::IRQ, InterruptHandler>,
    ) -> Self {
        static TAKEN: AtomicBool = AtomicBool::new(false);
        assert!(!TAKEN.swap(true, Ordering::Relaxed));

        log::info!("Initializing touch I2C");
        let mut config = Config::default();
        config.frequency = Hertz::khz(100);
        config.gpio_speed = Speed::Low;
        config.timeout = Duration::from_millis(50);
        let mut touch = Gt911::new(I2c::new_blocking(i2c, scl_pin, sda_pin, config));
        let interrupt_mode = touch.read::<1>(0x804d)[0] & 0x03;
        let (edge, active_level) = match interrupt_mode {
            0 => (TriggerEdge::Rising, None),
            1 => (TriggerEdge::Falling, None),
            2 => (TriggerEdge::Falling, Some(Level::Low)),
            3 => (TriggerEdge::Rising, Some(Level::High)),
            _ => unreachable!(),
        };
        TOUCH_INTERRUPT_MASK.store(1 << interrupt_pin.pin(), Ordering::Relaxed);
        let touch_interrupt = ExtiInput::new_blocking(interrupt_pin, exti, Pull::None, edge);
        // Drain a report that may have arrived before EXTI was enabled.
        TOUCH_INTERRUPT_PENDING.store(true, Ordering::Relaxed);
        log::info!("GT911 interrupts enabled, mode={interrupt_mode}");
        Self {
            controller: touch,
            interrupt: touch_interrupt,
            active_level,
        }
    }

    pub fn poll(&mut self) -> Option<TouchEvent> {
        if TOUCH_INTERRUPT_PENDING.swap(false, Ordering::Relaxed)
            || self
                .active_level
                .is_some_and(|level| self.interrupt.get_level() == level)
        {
            self.controller.read_touch()
        } else {
            None
        }
    }
}

struct Gt911 {
    i2c: I2c<'static, Blocking, Master>,
    contact_id: Option<u8>,
    last_event: TouchEvent,
}

impl Gt911 {
    fn new(i2c: I2c<'static, Blocking, Master>) -> Self {
        let mut touch = Self {
            i2c,
            contact_id: None,
            last_event: TouchEvent::default(),
        };
        let id = touch.read::<10>(0x8140);
        assert_eq!(&id[..4], b"911\0", "Unexpected touch controller");
        log::info!(
            "GT911 ready: {}x{}",
            u16::from_le_bytes([id[6], id[7]]),
            u16::from_le_bytes([id[8], id[9]])
        );
        touch.write(0x8040, 0);
        touch
    }

    fn read<const N: usize>(&mut self, reg: u16) -> [u8; N] {
        let mut data = [0; N];
        self.i2c
            .blocking_write_read(0x5d, &reg.to_be_bytes(), &mut data)
            .expect("GT911 register read");
        data
    }

    fn write(&mut self, reg: u16, value: u8) {
        let [high, low] = reg.to_be_bytes();
        self.i2c
            .blocking_write(0x5d, &[high, low, value])
            .expect("GT911 register write");
    }

    fn read_touch(&mut self) -> Option<TouchEvent> {
        let start = Instant::now();
        // INT can precede the report's ready flag; retry only after a notification.
        let status = loop {
            let status = self.read::<1>(0x814e)[0];
            if status & 0x80 != 0 {
                break status;
            }
            if start.elapsed() >= Duration::from_millis(20) {
                return None;
            }
            delay(1);
        };
        let count = usize::from(status & 0x0f);
        let points = if (1..=5).contains(&count) {
            self.read::<40>(0x814f)
        } else {
            [0; 40]
        };
        // Acknowledge even zero-contact and malformed reports so reporting can continue.
        self.write(0x814e, 0);
        if count > 5 {
            log::warn!("Invalid touch count: {count}");
            return None;
        }
        // Keep the first contact until all fingers lift, avoiding jumps between fingers.
        if count == 0 {
            self.contact_id = None;
        } else if self.contact_id.is_none() {
            self.contact_id = Some(points[0]);
        }
        let event = points
            .chunks_exact(8)
            .take(count)
            .find(|point| Some(point[0]) == self.contact_id)
            .map(|point| TouchEvent {
                x: u16::from_le_bytes([point[1], point[2]]),
                y: u16::from_le_bytes([point[3], point[4]]),
                pressed: true,
            })
            .unwrap_or(TouchEvent {
                pressed: false,
                ..self.last_event
            });
        if event == self.last_event {
            return None;
        }
        self.last_event = event;
        log::debug!("Touch: {event:?}");
        Some(event)
    }
}
