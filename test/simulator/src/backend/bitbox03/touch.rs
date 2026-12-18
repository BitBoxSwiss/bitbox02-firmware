// SPDX-License-Identifier: Apache-2.0

use super::{SCREEN_HEIGHT, SCREEN_WIDTH, TouchScreenEvent};
use crate::actions::{Action, InputEvent, Prompt};
use crate::input_socket::InputSocket;
use bitbox_lvgl::LvDisplay;
use serde::Deserialize;
use std::io;

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Gesture {
    Tap {
        x: i32,
        y: i32,
    },
    Touch {
        x: i32,
        y: i32,
        pressed: bool,
    },
    #[serde(skip)]
    SlideToConfirm,
}

impl Gesture {
    fn resolve(action: Action, prompt: Prompt) -> Self {
        // LVGL computes the slider knob's hit area when drawing. An action can
        // arrive before the first refresh of a newly loaded screen.
        LvDisplay::get_default().unwrap().refresh_now().unwrap();
        match action {
            Action::Accept {} if prompt.longtouch && !prompt.keyboard => Self::SlideToConfirm,
            Action::Accept {} => Self::Tap { x: 370, y: 725 },
            Action::Reject {} if prompt.longtouch || prompt.keyboard => Self::Tap { x: 450, y: 30 },
            Action::Reject {} => Self::Tap { x: 90, y: 725 },
        }
    }
}

pub struct TouchInput {
    socket: InputSocket,
    active: Option<(i32, i32)>,
}

impl TouchInput {
    pub fn bind(port: u16) -> io::Result<Self> {
        Ok(Self {
            socket: InputSocket::bind(port)?,
            active: None,
        })
    }

    pub fn idle_fd(&self) -> Option<std::os::fd::RawFd> {
        self.socket.idle_fd()
    }

    pub fn poll(&mut self, mut push: impl FnMut(TouchScreenEvent)) -> io::Result<()> {
        let Some(event) = self.socket.poll::<InputEvent<Gesture>>()? else {
            if !self.socket.connected()
                && let Some((x, y)) = self.active.take()
            {
                push(TouchScreenEvent {
                    x,
                    y,
                    pressed: false,
                });
            }
            return Ok(());
        };
        if self.active.is_some() && !matches!(event, InputEvent::Gesture(Gesture::Touch { .. })) {
            tracing::warn!("Cannot tap or slide during an active touch");
            return Ok(());
        }
        let Some(gesture) = event.gesture(Gesture::resolve) else {
            return Ok(());
        };
        let (x, y) = match gesture {
            Gesture::SlideToConfirm => {
                for x in (60..=420).step_by(60) {
                    push(TouchScreenEvent {
                        x,
                        y: 725,
                        pressed: true,
                    });
                }
                push(TouchScreenEvent {
                    x: 420,
                    y: 725,
                    pressed: false,
                });
                return Ok(());
            }
            Gesture::Tap { x, y } | Gesture::Touch { x, y, .. } => (x, y),
        };
        if !(0..SCREEN_WIDTH as i32).contains(&x) || !(0..SCREEN_HEIGHT as i32).contains(&y) {
            tracing::warn!("Touch outside screen: ({x}, {y})");
            return Ok(());
        }
        if let Gesture::Touch { pressed, .. } = gesture {
            self.active = pressed.then_some((x, y));
            push(TouchScreenEvent { x, y, pressed });
        } else {
            push(TouchScreenEvent {
                x,
                y,
                pressed: true,
            });
            push(TouchScreenEvent {
                x,
                y,
                pressed: false,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpStream;

    fn poll(input: &mut TouchInput) -> Vec<(i32, i32, bool)> {
        let mut events = Vec::new();
        input.poll(|e| events.push((e.x, e.y, e.pressed))).unwrap();
        events
    }

    #[test]
    fn test_poll_tap() {
        let mut input = TouchInput::bind(0).unwrap();
        let mut client = TcpStream::connect(input.socket.addr()).unwrap();
        client
            .write_all(
                br#"{"event":"tap","slider":"top","position":10}
{"event":"tap","x":-1,"y":0}
{"event":"tap","x":480,"y":0}
{"event":"touch","x":0,"y":800,"pressed":true}
{"event":"tap","x":479,"y":799}
"#,
            )
            .unwrap();
        for _ in 0..4 {
            assert!(poll(&mut input).is_empty());
        }
        assert_eq!(poll(&mut input), [(479, 799, true), (479, 799, false)]);
    }

    #[test]
    fn test_poll_drag_and_disconnect() {
        let mut input = TouchInput::bind(0).unwrap();
        let addr = input.socket.addr();
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(
                br#"{"event":"touch","x":0,"y":0,"pressed":true}
{"event":"touch","x":200,"y":50,"pressed":true}
{"event":"touch","x":200,"y":50,"pressed":false}
{"event":"touch","x":100,"y":30,"pressed":true}
"#,
            )
            .unwrap();
        assert_eq!(poll(&mut input), [(0, 0, true)]);
        assert_eq!(poll(&mut input), [(200, 50, true)]);
        assert_eq!(poll(&mut input), [(200, 50, false)]);
        assert_eq!(poll(&mut input), [(100, 30, true)]);
        assert!(poll(&mut input).is_empty());
        drop(client);
        assert_eq!(poll(&mut input), [(100, 30, false)]);
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(b"{\"event\":\"tap\",\"x\":10,\"y\":20}\n")
            .unwrap();
        assert_eq!(poll(&mut input), [(10, 20, true), (10, 20, false)]);
    }
}
