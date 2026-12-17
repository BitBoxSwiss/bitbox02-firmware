// SPDX-License-Identifier: Apache-2.0

use bitbox_hal::{Hal, System, Timer};
use bitbox_platform_host::timer::HostTimer;

type DeviceHal = bitbox02::hal::BitBox02Hal<SimulatorTimer>;
type DeviceSystem = bitbox02::hal::system::BitBox02System<SimulatorTimer>;

pub struct SimulatorTimer;

impl Timer for SimulatorTimer {
    async fn delay_for(duration: std::time::Duration) {
        if !bitbox02::ui::is_tickless() {
            HostTimer::delay_for(duration).await;
        }
    }
}

#[derive(Default)]
pub struct SimulatorSystem {
    inner: DeviceSystem,
}

impl System for SimulatorSystem {
    async fn startup() {
        DeviceSystem::startup().await;
    }

    fn communication_timeout_reset(&mut self, value: i16) {
        self.inner.communication_timeout_reset(value);
    }

    fn is_btconly(&mut self) -> bool {
        self.inner.is_btconly()
    }

    fn reboot(&mut self) -> ! {
        self.inner.reboot()
    }

    fn reboot_to_bootloader(&mut self) -> ! {
        self.inner.reboot_to_bootloader()
    }

    fn reboot_after_reset(&mut self) {
        crate::core::request_reset();
    }

    fn reset_ble(&mut self) {
        self.inner.reset_ble();
    }
}

#[derive(Default)]
pub struct SimulatorHal {
    inner: DeviceHal,
    system: SimulatorSystem,
}

impl Hal for SimulatorHal {
    type Ui = <DeviceHal as Hal>::Ui;
    type Random = <DeviceHal as Hal>::Random;
    type Sd = <DeviceHal as Hal>::Sd;
    type SecureChip = <DeviceHal as Hal>::SecureChip;
    type Memory = <DeviceHal as Hal>::Memory;
    type Eeprom = <DeviceHal as Hal>::Eeprom;
    type System = SimulatorSystem;

    fn as_mut(
        &mut self,
    ) -> bitbox_hal::HalSubsystems<
        '_,
        Self::Ui,
        Self::Random,
        Self::Sd,
        Self::SecureChip,
        Self::Memory,
        Self::Eeprom,
        Self::System,
    > {
        let inner = self.inner.as_mut();
        bitbox_hal::HalSubsystems {
            ui: inner.ui,
            random: inner.random,
            sd: inner.sd,
            securechip: inner.securechip,
            memory: inner.memory,
            eeprom: inner.eeprom,
            system: &mut self.system,
        }
    }
}
