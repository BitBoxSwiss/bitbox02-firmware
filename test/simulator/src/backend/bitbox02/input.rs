// SPDX-License-Identifier: Apache-2.0

use bitbox02::event::{emit_event, event_slider_data_t, event_t, event_types};
use serde::Deserialize;
use std::io;
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

use crate::actions::{Action, InputEvent, Prompt};
use crate::input_socket::InputSocket;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Slider {
    Bottom = 0,
    Top = 1,
}

impl Slider {
    fn emit(self, id: event_types, position: u8, diff: i16) {
        emit_event(&event_t {
            id: id as u8,
            data: event_slider_data_t {
                source: self as u8,
                position: position.into(),
                diff,
                velocity: diff.into(),
            },
        });
    }
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Gesture {
    Tap {
        slider: Slider,
        position: u8,
    },
    Slide {
        slider: Slider,
        from: u8,
        to: u8,
    },
    Pinch {
        duration_ms: u16,
    },
    // The component owns the pinch until it closes. A timed release can interrupt
    // the frame-based animation after a scheduling pause.
    #[serde(skip)]
    PinchToConfirm,
    #[serde(skip)]
    CancelInput,
}

fn emit_pinch(id: event_types) {
    for slider in [Slider::Top, Slider::Bottom] {
        slider.emit(id, 255, 0);
    }
}

impl Gesture {
    fn resolve(action: Action, prompt: Prompt) -> Self {
        if prompt.orientation {
            return Self::Tap {
                slider: Slider::Bottom,
                position: 128,
            };
        }
        let position = match action {
            Action::Accept {} if prompt.longtouch => return Self::PinchToConfirm,
            Action::Accept {} => 240,
            // The cancel button becomes backspace as soon as typing starts.
            Action::Reject {} if prompt.enter_string => return Self::CancelInput,
            Action::Reject {} => 10,
        };
        let slider = if super::MIRROR.load(std::sync::atomic::Ordering::Relaxed) {
            Slider::Bottom
        } else {
            Slider::Top
        };
        Self::Tap { slider, position }
    }

    fn apply(self, now: Instant) -> Option<Instant> {
        use event_types::*;
        match self {
            Self::CancelInput => bitbox02::ui::trinary_input_string_cancel(),
            Self::Tap { slider, position } => {
                slider.emit(EVENT_CONTINUOUS_TAP, position, 0);
                slider.emit(EVENT_SHORT_TAP, position, 0);
                slider.emit(EVENT_SLIDE_RELEASED, position, 0);
            }
            Self::Slide { slider, from, to } => {
                slider.emit(EVENT_CONTINUOUS_TAP, from, 0);
                slider.emit(EVENT_SLIDE, to, i16::from(to) - i16::from(from));
                slider.emit(EVENT_SLIDE_RELEASED, to, 0);
            }
            Self::Pinch { .. } | Self::PinchToConfirm => {
                emit_pinch(EVENT_CONTINUOUS_TAP);
                if bitbox02::ui::is_tickless() {
                    emit_pinch(EVENT_LONG_TAP);
                    emit_pinch(EVENT_SLIDE_RELEASED);
                } else if let Self::Pinch { duration_ms } = self {
                    return Some(now + Duration::from_millis(duration_ms.into()));
                }
            }
        }
        None
    }
}

pub struct Input {
    socket: InputSocket,
    release_at: Option<Instant>,
}

impl Input {
    pub fn bind(port: u16) -> io::Result<Self> {
        Ok(Self {
            socket: InputSocket::bind(port)?,
            release_at: None,
        })
    }

    pub fn idle_fd(&self) -> Option<RawFd> {
        self.socket.idle_fd()
    }

    pub fn poll(&mut self, now: Instant) -> io::Result<()> {
        if let Some(deadline) = self.release_at {
            if now < deadline {
                return Ok(());
            }
            emit_pinch(event_types::EVENT_SLIDE_RELEASED);
            self.release_at = None;
        }
        if let Some(event) = self.socket.poll::<InputEvent<Gesture>>()?
            && let Some(gesture) = event.gesture(Gesture::resolve)
        {
            self.release_at = gesture.apply(now);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;
    use crate::core::MNEMONIC;
    use crate::input_socket::MAX_LINE_BYTES;
    use bitbox_hal::{Hal, Ui, memory::Language, ui::ConfirmParams};
    use bitbox02_rust::workflow::mnemonic;
    use std::io::Write;
    use std::net::TcpStream;
    use util::bb02_async::{Task, spin};

    #[test]
    fn test_input_poll_reconnect() {
        let _hal = Backend::init_hal().unwrap();
        let mut input = Input::bind(0).unwrap();
        let addr = input.socket.addr();
        let now = Instant::now();
        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(&[b'x'; MAX_LINE_BYTES]).unwrap();
        input.poll(now).unwrap();
        assert!(!input.socket.connected());
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(
                br#"{"event":"slide","slider":"bottom","from":240,"to":10}
{"event":"pinch","duration_ms":100}
"#,
            )
            .unwrap();
        input.poll(now).unwrap();
        assert!(input.release_at.is_none());
        assert!(input.idle_fd().is_none());
        input.poll(now).unwrap();
        let deadline = now + Duration::from_millis(100);
        assert_eq!(input.release_at, Some(deadline));
        input.poll(now).unwrap();
        assert_eq!(input.release_at, Some(deadline));
        input.poll(deadline).unwrap();
        assert!(input.release_at.is_none());
    }

    #[async_test::test]
    async fn test_input_poll_timed_pinch() {
        let mut hal = Backend::init_hal().unwrap();
        let mut input = Input::bind(0).unwrap();
        let mut client = TcpStream::connect(input.socket.addr()).unwrap();
        let params = ConfirmParams {
            longtouch: true,
            ..Default::default()
        };
        let mut confirm: Task<'_, _> = Box::pin(hal.ui().confirm(&params));
        assert!(spin(&mut confirm).is_pending());
        let now = Instant::now();
        client
            .write_all(b"{\"event\":\"pinch\",\"duration_ms\":100}\n")
            .unwrap();
        input.poll(now).unwrap();
        bitbox02::screen::process(true);
        let released = now + Duration::from_millis(100);
        input.poll(released).unwrap();
        bitbox02::screen::process(true);
        assert!(input.release_at.is_none());
        assert!(spin(&mut confirm).is_pending());

        client
            .write_all(b"{\"event\":\"pinch\",\"duration_ms\":1500}\n")
            .unwrap();
        for frame in 0..=3 * crate::core::TICKS_PER_SECOND / 2 {
            let elapsed = Duration::from_secs(frame.into()) / crate::core::TICKS_PER_SECOND;
            input.poll(released + elapsed).unwrap();
            bitbox02::screen::process(true);
            if elapsed < Duration::from_millis(1400) {
                assert!(spin(&mut confirm).is_pending());
            }
        }
        assert!(input.release_at.is_none());
        assert!(matches!(spin(&mut confirm), std::task::Poll::Ready(Ok(()))));
        drop(confirm);
        bitbox02::screen::process(true);
    }

    #[async_test::test]
    async fn test_input_poll_accept_after_pause() {
        use tracing_subscriber::prelude::*;

        let mut hal = Backend::init_hal().unwrap();
        let mut input = Input::bind(0).unwrap();
        let mut client = TcpStream::connect(input.socket.addr()).unwrap();
        let params = ConfirmParams {
            longtouch: true,
            ..Default::default()
        };
        let mut confirm: Task<'_, _> = Box::pin(hal.ui().confirm(&params));
        let subscriber =
            tracing_subscriber::registry().with(crate::actions::ScreenLayer { quiet: true });
        tracing::subscriber::with_default(subscriber, || {
            assert!(spin(&mut confirm).is_pending());
        });
        client.write_all(b"{\"event\":\"accept\"}\n").unwrap();
        let start = Instant::now();
        // Skip six frames (100 ms) during the pinch.
        for frame in (0..30).chain(36..=96) {
            let elapsed = Duration::from_secs(frame) / crate::core::TICKS_PER_SECOND;
            input.poll(start + elapsed).unwrap();
            bitbox02::screen::process(true);
            if elapsed <= Duration::from_millis(1500) {
                assert!(spin(&mut confirm).is_pending());
            }
        }
        assert!(matches!(spin(&mut confirm), std::task::Poll::Ready(Ok(()))));
        drop(confirm);
        bitbox02::screen::process(true);
    }

    #[async_test::test]
    async fn test_input_poll_reject_after_typing() {
        use bitbox_hal::ui::{CanCancel, EnterStringParams, UserAbort};
        use tracing_subscriber::prelude::*;

        let mut hal = Backend::init_hal().unwrap();
        let mut input = Input::bind(0).unwrap();
        let mut client = TcpStream::connect(input.socket.addr()).unwrap();
        let subscriber =
            tracing_subscriber::registry().with(crate::actions::ScreenLayer { quiet: true });
        let _guard = tracing::subscriber::set_default(subscriber);
        let params = EnterStringParams {
            longtouch: true,
            pin: true,
            hide: true,
            ..Default::default()
        };
        for tickless in [true, false] {
            bitbox02::ui::set_tickless(tickless);
            for taps in [1, 3, 7] {
                let mut entry: Task<'_, _> =
                    Box::pin(hal.ui().enter_string(&params, CanCancel::Yes, ""));
                assert!(spin(&mut entry).is_pending());
                bitbox02::screen::process(true);
                for _ in 0..taps {
                    client
                        .write_all(b"{\"event\":\"tap\",\"slider\":\"bottom\",\"position\":10}\n")
                        .unwrap();
                    input.poll(Instant::now()).unwrap();
                    bitbox02::screen::process(true);
                    assert!(spin(&mut entry).is_pending());
                }
                client.write_all(b"{\"event\":\"reject\"}\n").unwrap();
                input.poll(Instant::now()).unwrap();
                assert!(matches!(
                    spin(&mut entry),
                    std::task::Poll::Ready(Err(UserAbort))
                ));
                drop(entry);
                bitbox02::screen::process(true);
            }
        }
    }

    #[async_test::test]
    async fn test_input_poll_tickless_pinch() {
        let mut hal = Backend::init_hal().unwrap();
        bitbox02::ui::set_tickless(true);
        let mut input = Input::bind(0).unwrap();
        let mut client = TcpStream::connect(input.socket.addr()).unwrap();
        let params = ConfirmParams {
            longtouch: true,
            ..Default::default()
        };
        let mut confirm: Task<'_, _> = Box::pin(hal.ui().confirm(&params));
        assert!(spin(&mut confirm).is_pending());
        client
            .write_all(b"{\"event\":\"pinch\",\"duration_ms\":6000}\n")
            .unwrap();
        input.poll(Instant::now()).unwrap();
        assert!(matches!(spin(&mut confirm), std::task::Poll::Ready(Ok(()))));
        drop(confirm);
        assert!(input.release_at.is_none());
        assert!(input.idle_fd().is_some());
        bitbox02::screen::process(true);
        bitbox02::ui::set_tickless(false);
    }

    #[async_test::test]
    async fn test_input_poll() {
        let mut hal = Backend::init_hal().unwrap();
        let ui = hal.ui();
        let mut waiting: Task<'_, ()> = Box::pin(ui.waiting("Please wait"));
        assert!(spin(&mut waiting).is_pending());
        drop(waiting);
        let mut input = Input::bind(0).unwrap();
        let addr = input.socket.addr();
        let now = Instant::now();
        let params = ConfirmParams::default();
        let mut confirm: Task<'_, _> = Box::pin(ui.confirm(&params));
        assert!(spin(&mut confirm).is_pending());
        for _ in 0..10 {
            input.poll(now).unwrap();
            bitbox02::screen::process(true);
            assert!(spin(&mut confirm).is_pending());
        }
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(b"invalid\n{\"event\":\"tap\",\"slider\":\"top\",")
            .unwrap();
        input.poll(now).unwrap();
        input.poll(now).unwrap();
        assert!(spin(&mut confirm).is_pending());
        client
            .write_all(
                b"\"position\":240}\n{\"event\":\"tap\",\"slider\":\"top\",\"position\":0}\n",
            )
            .unwrap();
        input.poll(now).unwrap();
        assert!(matches!(spin(&mut confirm), std::task::Poll::Ready(Ok(()))));
        drop(confirm);
        let mut confirm: Task<'_, _> = Box::pin(ui.confirm(&params));
        assert!(spin(&mut confirm).is_pending());
        input.poll(now).unwrap();
        assert!(matches!(spin(&mut confirm), std::task::Poll::Ready(Err(_))));
        drop(confirm);
        bitbox02::screen::process(true);
    }

    struct TestTimer;

    impl bitbox_hal::Timer for TestTimer {
        async fn delay_for(_: Duration) {}
    }

    fn drive<T>(future: impl Future<Output = T>, taps: &str) -> T {
        let mut task: Task<'_, T> = Box::pin(future);
        for key in taps.chars() {
            assert!(spin(&mut task).is_pending());
            bitbox02::screen::process(true);
            let (slider, position) = match key {
                'L' => (Slider::Bottom, 10),
                'M' => (Slider::Bottom, 128),
                'R' => (Slider::Bottom, 240),
                'A' => (Slider::Top, 240),
                'C' => (Slider::Top, 210),
                _ => panic!("unknown tap"),
            };
            Gesture::Tap { slider, position }.apply(Instant::now());
        }
        let std::task::Poll::Ready(result) = spin(&mut task) else {
            panic!("missing tap");
        };
        bitbox02::screen::process(true);
        result
    }

    #[async_test::test]
    async fn test_get_with_language() {
        let _hal = Backend::init_hal().unwrap();
        let mut ui = bitbox02::hal::ui::BitBox02Ui::<TestTimer>::new();
        let mut taps = String::from("R");
        for line in include_str!("../../../word-taps.txt").lines() {
            taps.push_str(line.split_once(' ').unwrap().1);
            taps.push('A');
        }
        taps.push_str("RRRRRRRMA");
        for language in [Language::English, Language::German, Language::English] {
            let mnemonic = drive(mnemonic::get_with_language(&mut ui, language), &taps)
                .map_err(|_| ())
                .unwrap();
            assert_eq!(mnemonic.as_str(), MNEMONIC);
        }
    }

    struct Random(u8);

    impl bitbox_hal::Random for Random {
        fn factory_randomness(&mut self) -> &'static [u8; 32] {
            &[0; 32]
        }

        fn mcu_32_bytes(&mut self, out: &mut [u8; 32]) {
            // Keep the correct word first and give each distractor a distinct index.
            out[1] = self.0;
            self.0 = (self.0 + 1) % 5;
        }
    }

    #[async_test::test]
    async fn test_show_and_confirm_mnemonic() {
        let mut hal = Backend::init_hal().unwrap();
        let words: Vec<_> = MNEMONIC.split(' ').collect();
        for count in [12, 18, 24, 12] {
            let taps = format!("A{}CA{}", "R".repeat(count - 1), "M".repeat(count));
            drive(
                mnemonic::show_and_confirm_mnemonic(
                    hal.ui(),
                    &mut Random(0),
                    &words[..count],
                    Language::English,
                ),
                &taps,
            )
            .map_err(|_| ())
            .unwrap();
        }
    }
}
