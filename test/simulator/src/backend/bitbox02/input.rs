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
    Tap { slider: Slider, position: u8 },
    Slide { slider: Slider, from: u8, to: u8 },
    Pinch { duration_ms: u16 },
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
            Action::Accept {} if prompt.longtouch => return Self::Pinch { duration_ms: 1500 },
            Action::Accept {} => 240,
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
            Self::Pinch { duration_ms } => {
                emit_pinch(EVENT_CONTINUOUS_TAP);
                if !bitbox02::ui::is_tickless() {
                    return Some(now + Duration::from_millis(duration_ms.into()));
                }
                emit_pinch(EVENT_LONG_TAP);
                emit_pinch(EVENT_SLIDE_RELEASED);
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
