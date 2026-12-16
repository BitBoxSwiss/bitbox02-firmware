// SPDX-License-Identifier: Apache-2.0

use super::{SCREEN_HEIGHT, SCREEN_WIDTH, TouchScreenEvent};
use crate::input_socket::InputSocket;
use serde::Deserialize;
use std::io;

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Gesture {
    Tap { x: i32, y: i32 },
    Touch { x: i32, y: i32, pressed: bool },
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
        let Some(gesture) = self.socket.poll::<Gesture>()? else {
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
        let (x, y) = match gesture {
            Gesture::Tap { x, y } | Gesture::Touch { x, y, .. } => (x, y),
        };
        if !(0..SCREEN_WIDTH as i32).contains(&x) || !(0..SCREEN_HEIGHT as i32).contains(&y) {
            tracing::warn!("Touch outside screen: ({x}, {y})");
            return Ok(());
        }
        match gesture {
            Gesture::Tap { .. } if self.active.is_some() => {
                tracing::warn!("Cannot tap during an active touch");
            }
            Gesture::Tap { .. } => {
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
            Gesture::Touch { pressed, .. } => {
                self.active = pressed.then_some((x, y));
                push(TouchScreenEvent { x, y, pressed });
            }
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
