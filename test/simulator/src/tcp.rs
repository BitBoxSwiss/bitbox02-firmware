// SPDX-License-Identifier: Apache-2.0

use bitbox_hal::Hal;
use bitbox02_rust::hww::transport::HwwTransport;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::fd::AsRawFd;

const REPORTS_PER_TICK: usize = 64;

pub struct Server(TcpListener);

impl Server {
    pub fn bind(port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        listener.set_nonblocking(true)?;
        tracing::info!("Listening on port {}", listener.local_addr()?.port());
        Ok(Self(listener))
    }

    pub fn poll_fd(&self, connection: Option<&Connection>, started: bool) -> libc::pollfd {
        let (fd, events) = match connection {
            None => (self.0.as_raw_fd(), libc::POLLIN),
            // Host reports remain unread until the user chooses the orientation.
            Some(_) if !started => (-1, 0),
            Some(client) => {
                let mut events = libc::POLLIN;
                if client.output.is_some() {
                    events |= libc::POLLOUT;
                }
                (client.stream.as_raw_fd(), events)
            }
        };
        libc::pollfd {
            fd,
            events,
            revents: 0,
        }
    }

    pub fn try_accept(&self) -> io::Result<Option<Connection>> {
        match self.0.accept() {
            Ok((stream, _)) => {
                let connection = Connection::new(stream)?;
                tracing::info!("Socket connection setup success");
                Ok(Some(connection))
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::ConnectionAborted
                ) =>
            {
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }
}

pub struct Connection {
    stream: TcpStream,
    input: [u8; 64],
    received: usize,
    output: Option<[u8; 64]>,
    sent: usize,
}

impl Connection {
    fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            input: [0; 64],
            received: 0,
            output: None,
            sent: 0,
        })
    }

    pub fn read<H: Hal + Default + 'static>(
        &mut self,
        transport: &mut HwwTransport<H>,
        now_ms: u64,
    ) -> io::Result<()> {
        for _ in 0..REPORTS_PER_TICK {
            match self.stream.read(&mut self.input[self.received..]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(len) => {
                    self.received += len;
                    if self.received == self.input.len() {
                        transport.handle_report(&self.input, now_ms);
                        self.received = 0;
                        if crate::core::reset_requested() {
                            break;
                        }
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    pub fn write<H: Hal + Default + 'static>(
        &mut self,
        transport: &mut HwwTransport<H>,
    ) -> io::Result<()> {
        for _ in 0..REPORTS_PER_TICK {
            if self.output.is_none() {
                self.output = transport.pull_report();
                self.sent = 0;
            }
            let Some(report) = self.output.as_ref() else {
                break;
            };
            match self.stream.write(&report[self.sent..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(len) => {
                    self.sent += len;
                    if self.sent == report.len() {
                        self.output = None;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    pub fn abortive_close(&self) -> io::Result<()> {
        // Avoid leaving the listening port unavailable after termination with an active client.
        let linger = libc::linger {
            l_onoff: 1,
            l_linger: 0,
        };
        let result = unsafe {
            libc::setsockopt(
                self.stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_LINGER,
                (&linger as *const libc::linger).cast(),
                std::mem::size_of_val(&linger) as libc::socklen_t,
            )
        };
        if result == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}
