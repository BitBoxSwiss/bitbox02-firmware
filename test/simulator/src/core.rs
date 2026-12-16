// SPDX-License-Identifier: Apache-2.0

use crate::backend::Backend;
use crate::tcp::{Connection, Server};
use bitbox_hal::{Eeprom, Hal, Memory, System};
use bitbox02_rust::hww::transport::{HwwTransport, hww_transport};
use std::cell::Cell;
use std::io;
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::{Duration, Instant};
use util::bb02_async::{Task, block_on};

const TICK_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);
pub const MNEMONIC: &str = "boring mistake dish oyster truth pigeon viable emerge sort crash wire portion cannon couple enact box walk height pull today solid off enable tide";

thread_local! {
    static RESET_REQUESTED: Cell<bool> = const { Cell::new(false) };
}

pub fn request_reset() {
    // The core must cancel the task and reset its UI only after this poll returns.
    RESET_REQUESTED.set(true);
}

pub fn reset_requested() -> bool {
    RESET_REQUESTED.get()
}

fn take_reset_request() -> bool {
    RESET_REQUESTED.replace(false)
}

fn next_tick(deadline: Instant, now: Instant) -> Instant {
    // Keep the 60 Hz cadence after late wakeups without replaying missed frames.
    let late = (now - deadline).as_nanos() % TICK_INTERVAL.as_nanos();
    now + TICK_INTERVAL - Duration::from_nanos(late as u64)
}

pub fn init_hww<H: Hal + Default + 'static>(bitbox: &mut H, args: &crate::Args) -> HwwTransport<H> {
    block_on(bitbox02_rust::secp256k1::init(bitbox)).unwrap();

    if args.preseed {
        let seed = bitbox02_rust::bip39::mnemonic_to_seed(MNEMONIC).unwrap();
        block_on(bitbox02_rust::keystore::encrypt_and_store_seed(
            bitbox, &seed, "",
        ))
        .unwrap();
        bitbox.memory().set_initialized().unwrap();

        if args.unlock {
            // Storing the seed retains it but does not unlock BIP39; the keystore counts as
            // locked (and the first client connection prompts for the password) until the BIP39
            // seed is retained too.
            block_on(bitbox02_rust::keystore::unlock_bip39(
                &mut bitbox02_rust::keystore::KeystoreHalImpl::from_hal(bitbox),
                &seed,
                "",
                async || {},
            ))
            .unwrap();
        }
    }

    if args.passphrase {
        bitbox
            .memory()
            .set_mnemonic_passphrase_enabled(true)
            .unwrap();
    }

    if !args.unlock {
        bitbox02_rust::keystore::lock();
    }

    hww_transport::<H>()
}

pub struct SimulatorLoop<H: Hal + Default + 'static> {
    server: Server,
    connection: Option<Connection>,
    transport: HwwTransport<H>,
    startup_task: Option<Task<'static, ()>>,
    started_at: Instant,
    next_tick: Instant,
    // Firmware globals must only be accessed from the owning event-loop thread.
    _single_thread: PhantomData<Rc<()>>,
}

impl<H: Hal + Default + 'static> SimulatorLoop<H> {
    pub fn new(args: &crate::Args, hal: &mut H) -> io::Result<Self> {
        let transport = init_hww(hal, args);
        let server = Server::bind(args.port)?;
        let started_at = Instant::now();
        Ok(Self {
            server,
            connection: None,
            transport,
            startup_task: Some(Box::pin(H::System::startup())),
            started_at,
            next_tick: started_at,
            _single_thread: PhantomData,
        })
    }

    fn disconnect(&mut self) {
        if self.connection.take().is_some() {
            // Until startup completes, the screen stack belongs to the startup task.
            if self.startup_task.is_none() {
                bitbox02_rust::hww::reset_session(&mut H::default());
                self.transport = hww_transport::<H>();
            }
            tracing::info!("Socket connection closed");
            tracing::info!("Waiting for new clients, CTRL+C to shut down the simulator");
        }
    }

    pub fn poll(
        &mut self,
        process_screen: impl FnOnce(Instant) -> io::Result<()>,
    ) -> io::Result<Option<Instant>> {
        if crate::signals::quitting() {
            if let Some(connection) = self.connection.as_ref() {
                tracing::info!("Got term/int signal, exiting");
                connection.abortive_close()?;
            } else {
                tracing::info!("Got signal, exiting");
            }
            return Ok(None);
        }
        let now = Instant::now();
        if now < self.next_tick {
            return Ok(Some(self.next_tick));
        }
        self.next_tick = next_tick(self.next_tick, now);
        let now_ms = now.duration_since(self.started_at).as_millis() as u64;
        // Leave additional clients queued until the current connection closes.
        if self.connection.is_none() {
            self.connection = self.server.try_accept()?;
        }
        if crate::signals::take_hangup() && self.connection.is_some() {
            tracing::info!("Got hangup signal, disconnecting");
            self.disconnect();
        }
        if let Some(task) = self.startup_task.as_mut()
            && util::bb02_async::spin(task).is_ready()
        {
            self.startup_task = None;
        }
        self.transport.tick(now_ms);
        if self.startup_task.is_none()
            && let Some(connection) = self.connection.as_mut()
            && connection.read(&mut self.transport, now_ms).is_err()
        {
            self.disconnect();
        }

        // A new report may have already polled the USB task once. Render before resuming it.
        process_screen(now)?;
        bitbox02_rust::async_usb::spin();
        if take_reset_request() {
            self.disconnect();
            let mut hal = H::default();
            hal.eeprom().setup();
            hal.eeprom().init();
            Backend::show_startup_screen();
            return Ok(Some(self.next_tick));
        }
        if let Some(connection) = self.connection.as_mut()
            && connection.write(&mut self.transport).is_err()
        {
            self.disconnect();
        }
        Ok(Some(self.next_tick))
    }
}

impl<H: Hal + Default + 'static> Drop for SimulatorLoop<H> {
    fn drop(&mut self) {
        self.startup_task.take();
        bitbox02_rust::hww::reset_session(&mut H::default());
    }
}
