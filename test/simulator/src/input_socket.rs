// SPDX-License-Identifier: Apache-2.0

use serde::de::DeserializeOwned;
use std::io::{self, BufRead, BufReader, Read};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, RawFd};

pub const MAX_LINE_BYTES: usize = 1024;

pub struct InputSocket {
    listener: TcpListener,
    client: Option<BufReader<TcpStream>>,
    line: Vec<u8>,
}

impl InputSocket {
    pub fn bind(port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        tracing::info!("Listening for input on {}", listener.local_addr()?);
        Ok(Self {
            listener,
            client: None,
            line: Vec::new(),
        })
    }

    pub fn idle_fd(&self) -> Option<RawFd> {
        match &self.client {
            None => Some(self.listener.as_raw_fd()),
            Some(client) if client.buffer().is_empty() => Some(client.get_ref().as_raw_fd()),
            Some(_) => None,
        }
    }

    #[cfg(test)]
    pub fn addr(&self) -> std::net::SocketAddr {
        self.listener.local_addr().unwrap()
    }

    pub fn connected(&self) -> bool {
        self.client.is_some()
    }

    pub fn poll<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        if !self.connected() {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(true)?;
                    self.client = Some(BufReader::new(stream));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        // Keep partial lines between ticks and bound the work of a single input client.
        let client = self.client.as_mut().unwrap();
        let mut reader = client.take((MAX_LINE_BYTES - self.line.len()) as u64);
        let mut event = None;
        match reader.read_until(b'\n', &mut self.line) {
            Ok(0) => self.client = None,
            Ok(_) if self.line.ends_with(b"\n") => match serde_json::from_slice::<T>(&self.line) {
                Ok(value) => event = Some(value),
                Err(e) => tracing::warn!("Invalid input: {e}"),
            },
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Ok(_) | Err(_) => {
                tracing::warn!("Dropping incomplete or oversized input");
                self.client = None;
            }
        }
        self.line.clear();
        Ok(event)
    }
}
