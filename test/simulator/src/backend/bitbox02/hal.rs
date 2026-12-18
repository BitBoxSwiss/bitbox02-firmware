// SPDX-License-Identifier: Apache-2.0

use bitbox_hal::Timer;
use bitbox_platform_host::timer::HostTimer;

pub type SimulatorHal = bitbox02::hal::BitBox02Hal<SimulatorTimer>;

pub struct SimulatorTimer;

impl Timer for SimulatorTimer {
    async fn delay_for(duration: std::time::Duration) {
        if !bitbox02::ui::is_tickless() {
            HostTimer::delay_for(duration).await;
        }
    }
}
