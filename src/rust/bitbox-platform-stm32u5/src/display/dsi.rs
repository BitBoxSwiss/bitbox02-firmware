// SPDX-License-Identifier: Apache-2.0

use bitbox_mcu_stm32u5::pac::{DSIHOST, RCC, rcc::vals::Dsisel};
use bitbox_platform_stm32u5_sys as ffi;

use super::{Error, HEIGHT, WIDTH, check, ltdc};

pub(super) struct Dsi(ffi::DSI_HandleTypeDef);

impl Dsi {
    pub(super) fn new() -> Result<Self, Error> {
        let mut handle = ffi::DSI_HandleTypeDef {
            Instance: DSIHOST.as_ptr().cast(),
            Init: ffi::DSI_InitTypeDef {
                AutomaticClockLaneControl: ffi::DSI_AUTO_CLK_LANE_CTRL_DISABLE,
                TXEscapeCkdiv: 4,
                NumberOfLanes: ffi::DSI_TWO_DATA_LANES,
                PHYFrequencyRange: ffi::DSI_DPHY_FRANGE_390MHZ_450MHZ,
                PHYLowPowerOffset: ffi::PHY_LP_OFFSSET_0_CLKP,
            },
            ..Default::default()
        };
        let mut pll = ffi::DSI_PLLInitTypeDef {
            PLLNDIV: 25,
            PLLIDF: ffi::DSI_PLL_IN_DIV1,
            PLLODF: ffi::DSI_PLL_OUT_DIV2,
            PLLVCORange: ffi::DSI_DPHY_VCO_FRANGE_800MHZ_1GHZ,
            PLLChargePump: ffi::DSI_PLL_CHARGE_PUMP_2000HZ_4400HZ,
            PLLTuning: ffi::DSI_PLL_LOOP_FILTER_2000HZ_4400HZ,
        };
        let mut timeouts = ffi::DSI_HOST_TimeoutTypeDef {
            TimeoutCkdiv: 1,
            ..Default::default()
        };
        let mut phy = ffi::DSI_PHY_TimerTypeDef {
            ClockLaneHS2LPTime: 8,
            ..Default::default()
        };
        let mut video = ffi::DSI_VidCfgTypeDef {
            ColorCoding: ffi::DSI_RGB666,
            Mode: ffi::DSI_VID_MODE_BURST,
            PacketSize: WIDTH as u32,
            HSPolarity: ffi::DSI_HSYNC_ACTIVE_LOW,
            VSPolarity: ffi::DSI_VSYNC_ACTIVE_LOW,
            DEPolarity: ffi::DSI_DATA_ENABLE_ACTIVE_HIGH,
            HorizontalSyncActive: 27,
            HorizontalBackPorch: 133,
            HorizontalLine: 1860,
            VerticalSyncActive: 4,
            VerticalBackPorch: 16,
            VerticalFrontPorch: 76,
            VerticalActive: HEIGHT as u32,
            ..Default::default()
        };
        unsafe {
            check(
                ffi::HAL_DSI_Init(&mut handle, &mut pll),
                "DSI initialization",
            )?;
            check(
                ffi::HAL_DSI_ConfigHostTimeouts(&mut handle, &mut timeouts),
                "DSI host timeouts",
            )?;
            check(
                ffi::HAL_DSI_ConfigPhyTimer(&mut handle, &mut phy),
                "DSI PHY timers",
            )?;
            check(
                ffi::HAL_DSI_ConfigFlowControl(&mut handle, ffi::DSI_FLOW_CONTROL_BTA),
                "DSI flow control",
            )?;
            check(
                ffi::HAL_DSI_ConfigErrorMonitor(&mut handle, ffi::HAL_DSI_ERROR_NONE),
                "DSI error monitor",
            )?;
            check(
                ffi::HAL_DSI_ConfigVideoMode(&mut handle, &mut video),
                "DSI video mode",
            )?;
            check(
                ffi::HAL_DSI_SetGenericVCID(&mut handle, 0),
                "DSI virtual channel",
            )?;
        }
        Ok(Self(handle))
    }

    pub(super) fn start(&mut self, command_mode: bool) -> Result<(), Error> {
        log::trace!("DSI start: command_mode={command_mode}, selecting PLL3");
        // DSI register access needs PLL3 while the host is stopped.
        RCC.ccipr2().modify(|w| w.set_dsisel(Dsisel::PLL3_P));
        cortex_m::asm::dsb();
        log::trace!("DSI stopping host");
        check(unsafe { ffi::HAL_DSI_Stop(&mut self.0) }, "DSI stop")?;
        log::trace!("DSI configuring mode");
        DSIHOST.mcr().modify(|w| w.set_cmdm(command_mode));
        DSIHOST.wcfgr().modify(|w| w.set_dsim(command_mode));
        DSIHOST.wcr().modify(|w| w.set_ltdcen(!command_mode));
        log::trace!("DSI starting host");
        check(unsafe { ffi::HAL_DSI_Start(&mut self.0) }, "DSI start")?;
        log::trace!("DSI host started; selecting PHY clock");
        RCC.ccipr2().modify(|w| w.set_dsisel(Dsisel::DSI_PHY));
        cortex_m::asm::dsb();
        log::trace!("DSI PHY clock selected");
        Ok(())
    }

    pub(super) fn wait_idle(&self) -> Result<(), Error> {
        let start = unsafe { ffi::HAL_GetTick() };
        // HAL writes enqueue packets; delays and mode changes must wait for transmission.
        while !DSIHOST.gpsr().read().cmdfe()
            || !DSIHOST.gpsr().read().pwrfe()
            || DSIHOST.gpsr().read().rcb()
            || !DSIHOST.psr().read().pss0()
        {
            if unsafe { ffi::HAL_GetTick() }.wrapping_sub(start) >= 1000 {
                self.log_status(log::Level::Info);
                return Err(Error::Timeout("DSI idle"));
            }
        }
        Ok(())
    }

    pub(super) fn log_status(&self, level: log::Level) {
        log::log!(
            level,
            "DSI status: WISR={:#x}, GPSR={:#x}, PSR={:#x}, ISR0={:#x}, ISR1={:#x}",
            DSIHOST.wisr().read().0,
            DSIHOST.gpsr().read().0,
            DSIHOST.psr().read().0,
            DSIHOST.isr0().read().0,
            DSIHOST.isr1().read().0,
        );
        ltdc::log_status(level);
    }

    pub(super) fn log_config(&self) {
        log::trace!(
            "DSI video: HSA={}, HBP={}, HLINE={}, VSA={}, VBP={}, VFP={}, VACT={}, packet={}, chunks={}",
            DSIHOST.vhsacr().read().0,
            DSIHOST.vhbpcr().read().0,
            DSIHOST.vlcr().read().0,
            DSIHOST.vvsacr().read().0,
            DSIHOST.vvbpcr().read().0,
            DSIHOST.vvfpcr().read().0,
            DSIHOST.vvacr().read().0,
            DSIHOST.vpcr().read().0,
            DSIHOST.vccr().read().0,
        );
        log::trace!(
            "DSI link: WRPCR={:#x}, CLTCR={:#x}, DLTCR={:#x}, VMCR={:#x}",
            DSIHOST.wrpcr().read().0,
            DSIHOST.cltcr().read().0,
            DSIHOST.dltcr().read().0,
            DSIHOST.vmcr().read().0,
        );
        self.log_status(log::Level::Trace);
    }

    pub(super) fn set_low_power_reads(&mut self, enable: bool) {
        DSIHOST.cmcr().modify(|w| {
            w.set_dsr0tx(enable);
            w.set_mrdps(enable);
        });
    }

    pub(super) fn read_panel_id(&mut self, command: u8) -> Result<[u8; 5], Error> {
        let mut id = [0; 5];
        let status = unsafe {
            ffi::HAL_DSI_Read(
                &mut self.0,
                0,
                id.as_mut_ptr(),
                id.len() as u32,
                ffi::DSI_DCS_SHORT_PKT_READ,
                command.into(),
                core::ptr::null_mut(),
            )
        };
        if status != ffi::HAL_StatusTypeDef::HAL_OK {
            self.log_status(log::Level::Info);
        }
        check(status, "DSI panel ID")?;
        log::trace!("Display ID received; waiting for bus turnaround");
        self.wait_idle()?;
        Ok(id)
    }

    pub(super) fn enable_low_power_writes(&mut self) -> Result<(), Error> {
        let mut commands = ffi::DSI_LPCmdTypeDef {
            LPDcsShortWriteNoP: ffi::DSI_LP_DSW0P_ENABLE,
            LPDcsShortWriteOneP: ffi::DSI_LP_DSW1P_ENABLE,
            LPDcsLongWrite: ffi::DSI_LP_DLW_ENABLE,
            ..Default::default()
        };
        unsafe {
            check(
                ffi::HAL_DSI_ConfigCommand(&mut self.0, &mut commands),
                "DSI panel commands",
            )?;
            check(
                ffi::HAL_DSI_ConfigFlowControl(
                    &mut self.0,
                    ffi::DSI_FLOW_CONTROL_BTA | ffi::DSI_FLOW_CONTROL_EOTP_TX,
                ),
                "DSI panel flow control",
            )?;
        }
        Ok(())
    }

    pub(super) fn write(&mut self, command: u8, data: &[u8]) -> Result<(), Error> {
        assert!(data.len() <= 16);
        let status = unsafe {
            match data {
                [] => ffi::HAL_DSI_ShortWrite(
                    &mut self.0,
                    0,
                    ffi::DSI_DCS_SHORT_PKT_WRITE_P0,
                    command.into(),
                    0,
                ),
                &[value] => ffi::HAL_DSI_ShortWrite(
                    &mut self.0,
                    0,
                    ffi::DSI_DCS_SHORT_PKT_WRITE_P1,
                    command.into(),
                    value.into(),
                ),
                _ => ffi::HAL_DSI_LongWrite(
                    &mut self.0,
                    0,
                    ffi::DSI_DCS_LONG_PKT_WRITE,
                    data.len() as u32,
                    command.into(),
                    data.as_ptr(),
                ),
            }
        };
        if status != ffi::HAL_StatusTypeDef::HAL_OK {
            self.log_status(log::Level::Info);
            log::error!("DSI command {command:#x}: {status:?}");
        }
        check(status, "DSI command")
    }
}
