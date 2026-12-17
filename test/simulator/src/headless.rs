// SPDX-License-Identifier: Apache-2.0

use crate::backend::Backend;
use crate::core::SimulatorLoop;
use std::time::Instant;

pub fn run(args: &crate::Args) -> Result<(), Box<dyn std::error::Error>> {
    let mut hal = Backend::init_hal()?;
    let mut simulator = SimulatorLoop::new(args, &mut hal)?;
    let mut backend = Backend::default();
    backend.listen_for_input(args.input_port.unwrap())?;
    backend.init_headless(&mut hal, args.tickless);
    if !args.tickless {
        while let Some(deadline) = simulator.poll(|now| backend.process_screen(now))? {
            std::thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
        }
        return Ok(());
    }

    let mut active = true;
    while simulator.poll_once(Instant::now(), |now| backend.process_screen(now))? {
        // Startup and input callbacks can require another poll to update the screen.
        if active {
            active = false;
        } else {
            active = simulator.wait_for_activity(backend.input_fd())?;
        }
    }
    Ok(())
}
