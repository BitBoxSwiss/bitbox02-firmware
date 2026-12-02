// SPDX-License-Identifier: Apache-2.0

use bitbox_mcu_stm32u5::pac::{
    self, DSIHOST, RCC, interrupt,
    ltdc::vals::{Crrif, Vbr},
    rcc::vals::Dsisel,
};
use bitbox_platform_stm32u5_sys as ffi;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, Ordering};
use cortex_m::peripheral::NVIC;
use embassy_stm32::{Peri, gpio::Output, peripherals};
use embassy_time::Instant;

use crate::display_stats::FrameStats;

pub const WIDTH: usize = 480;
pub const HEIGHT: usize = 800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Failed(&'static str),
    Busy(&'static str),
    Timeout(&'static str),
    UnknownPanel([u8; 5]),
}

#[derive(Clone, Copy)]
pub enum Buffer {
    First,
    Second,
}

fn delay(ms: u32) {
    unsafe { ffi::HAL_Delay(ms) };
}

fn check(status: ffi::HAL_StatusTypeDef, operation: &'static str) -> Result<(), Error> {
    match status {
        ffi::HAL_StatusTypeDef::HAL_OK => Ok(()),
        ffi::HAL_StatusTypeDef::HAL_ERROR => Err(Error::Failed(operation)),
        ffi::HAL_StatusTypeDef::HAL_BUSY => Err(Error::Busy(operation)),
        ffi::HAL_StatusTypeDef::HAL_TIMEOUT => Err(Error::Timeout(operation)),
    }
}

fn init_clocks() -> Result<(), Error> {
    let clocks = ffi::RCC_PeriphCLKInitTypeDef {
        PeriphClockSelection: ffi::BITBOX_RCC_PERIPHCLK_DISPLAY,
        DsiClockSelection: ffi::BITBOX_RCC_DSICLKSOURCE_PLL3,
        LtdcClockSelection: ffi::BITBOX_RCC_LTDCCLKSOURCE_PLL3,
        PLL3: ffi::RCC_PLL3InitTypeDef {
            PLL3Source: ffi::RCC_PLLSOURCE_HSE,
            PLL3M: 1,
            PLL3N: 9,
            PLL3P: 3,
            PLL3Q: 2,
            PLL3R: 10,
            PLL3RGE: ffi::RCC_PLLVCIRANGE_1,
            PLL3FRACN: 3072,
            PLL3ClockOut: ffi::RCC_PLL3_DIVP | ffi::RCC_PLL3_DIVR,
        },
        ..Default::default()
    };
    check(
        unsafe { ffi::HAL_RCCEx_PeriphCLKConfig(&clocks) },
        "display clocks",
    )
}

fn reset_controllers() {
    NVIC::mask(pac::Interrupt::LTDC);
    // Resetting the DSI host removes its PHY clock.
    RCC.ccipr2().modify(|w| w.set_dsisel(Dsisel::PLL3_P));
    cortex_m::asm::dsb();
    embassy_stm32::rcc::enable_and_reset::<peripherals::LTDC>();
    embassy_stm32::rcc::enable_and_reset::<peripherals::DSIHOST>();
    NVIC::unpend(pac::Interrupt::LTDC);
}

#[repr(C, align(64))]
struct Framebuffer([u16; WIDTH * HEIGHT]);

fn framebuffers() -> (&'static mut Framebuffer, &'static mut Framebuffer) {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    #[unsafe(link_section = ".framebuffer.sram3")]
    static mut BUFFER_SRAM3: MaybeUninit<Framebuffer> = MaybeUninit::uninit();
    #[unsafe(link_section = ".framebuffer.sram5")]
    static mut BUFFER_SRAM5: MaybeUninit<Framebuffer> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Ordering::Relaxed));
    RCC.ahb2enr1().modify(|w| w.set_sram3en(true));
    RCC.ahb2enr2().modify(|w| w.set_sram5en(true));
    cortex_m::asm::dsb();
    let back = (&raw mut BUFFER_SRAM3).cast::<Framebuffer>();
    let front = (&raw mut BUFFER_SRAM5).cast::<Framebuffer>();
    // NOLOAD buffers need word writes to initialize SRAM3 safely when ECC is enabled.
    for buffer in [back, front] {
        for word in 0..core::mem::size_of::<Framebuffer>() / core::mem::size_of::<u32>() {
            unsafe { buffer.cast::<u32>().add(word).write_volatile(0) };
        }
    }
    cortex_m::asm::dsb();
    // The guard gives the renderer exclusive ownership; LTDC only reads the front buffer.
    unsafe { (&mut *back, &mut *front) }
}

const PANEL_INIT: &[(u8, &[u8], u32)] = &[
    (0xff, &[0x77, 0x01, 0x00, 0x00, 0x00], 0), // Regular command function
    (0x13, &[], 0),                             // Turn on normal display mode
    (0xef, &[0x08], 0),
    (0xff, &[0x77, 0x01, 0x00, 0x00, 0x10], 0), // Command 2 BK0 function
    (0xc0, &[0x63, 0x00], 0), // LNESET (Display Line Setting): (0x63+1)*8 = 800 lines
    (0xc1, &[0x10, 0x4c], 0), // PORCTRL (Porch Control): VBP = 16, VFP = 76
    (0xc2, &[0x37, 0x04], 0), // INVSET (Inversion sel. & frame rate control): PCLK=512+(4*16) = 576
    (0xcc, &[0x38], 0),
    (
        0xb0,
        &[
            0x40, 0xc9, 0x90, 0x0d, 0x0f, 0x04, 0x00, 0x07, 0x07, 0x1c, 0x04, 0x52, 0x0f, 0xdf,
            0x26, 0xcf,
        ],
        0,
    ), // PVGAMCTRL
    (
        0xb1,
        &[
            0x40, 0xc9, 0xcf, 0x0c, 0x90, 0x04, 0x00, 0x07, 0x08, 0x1b, 0x06, 0x55, 0x13, 0x62,
            0xe7, 0xcf,
        ],
        0,
    ), // NVGAMCTRL
    (0xff, &[0x77, 0x01, 0x00, 0x00, 0x11], 0), // Command 2 BK1 function
    (0xb0, &[0x5d], 0),                         // VRHS
    (0xb1, &[0x2d], 0),                         // VCOMS
    (0xb2, &[0x07], 0),                         // VGH
    (0xb3, &[0x80], 0),                         // TESTCMD
    (0xb5, &[0x08], 0),                         // VGLS
    (0xb7, &[0x85], 0),                         // PWCTRL1
    (0xb8, &[0x20], 0),                         // PWCTRL2
    (0xb9, &[0x10], 0),                         // DGMLUTR
    (0xc1, &[0x78], 0),                         // SPD1
    (0xc2, &[0x78], 0),                         // SPD2
    (0xd0, &[0x88], 100),                       // MIPISET1
    (0xe0, &[0x00, 0x19, 0x02], 0),
    (
        0xe1,
        &[
            0x05, 0xa0, 0x07, 0xa0, 0x04, 0xa0, 0x06, 0xa0, 0x00, 0x44, 0x44,
        ],
        0,
    ),
    (
        0xe2,
        &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ],
        0,
    ),
    (0xe3, &[0x00, 0x00, 0x33, 0x33], 0),
    (0xe4, &[0x44, 0x44], 0),
    (
        0xe5,
        &[
            0x0d, 0x31, 0xc8, 0xaf, 0x0f, 0x33, 0xc8, 0xaf, 0x09, 0x2d, 0xc8, 0xaf, 0x0b, 0x2f,
            0xc8, 0xaf,
        ],
        0,
    ),
    (0xe6, &[0x00, 0x00, 0x33, 0x33], 0),
    (0xe7, &[0x44, 0x44], 0),
    (
        0xe8,
        &[
            0x0c, 0x30, 0xc8, 0xaf, 0x0e, 0x32, 0xc8, 0xaf, 0x08, 0x2c, 0xc8, 0xaf, 0x0a, 0x2e,
            0xc8, 0xaf,
        ],
        0,
    ),
    (0xeb, &[0x02, 0x00, 0xe4, 0xe4, 0x44, 0x00, 0x40], 0),
    (0xec, &[0x3c, 0x00], 0),
    (
        0xed,
        &[
            0xab, 0x89, 0x76, 0x54, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x10, 0x45, 0x67,
            0x98, 0xba,
        ],
        0,
    ),
    (0xff, &[0x77, 0x01, 0x00, 0x00, 0x00], 0), // Regular command function
    (0x11, &[], 120),                           // Exit sleep mode
    (0x3a, &[0x66], 0),                         // RGB666
    (0x51, &[0xff], 0),                         // Brightness
    (0x29, &[], 0),                             // Display on (enable frame buffer output)
];

pub struct Display {
    buffers: Option<[&'static mut [u16]; 2]>,
    addresses: [u32; 2],
    dsi: Dsi,
    ltdc: Ltdc,
    frame_stats: FrameStats,
    frame_period_us: u64,
    fps_started: u32,
    active: bool,
    _panel_reset: Output<'static>,
}

impl Display {
    /// The panel must be reset and released before initialization.
    pub fn new(
        mut panel_reset: Output<'static>,
        _ltdc: Peri<'static, peripherals::LTDC>,
        _dsi: Peri<'static, peripherals::DSIHOST>,
    ) -> Result<Self, Error> {
        log::info!("Starting display clocks");
        if let Err(error) = init_clocks() {
            panel_reset.set_low();
            return Err(error);
        }
        log::info!("Initializing DSI");
        reset_controllers();
        log::info!(
            "Display clocks: RCC_CR={:#x}, CCIPR2={:#x}, APB2ENR={:#x}",
            RCC.cr().read().0,
            RCC.ccipr2().read().0,
            RCC.apb2enr().read().0,
        );
        let initialized = (|| {
            let mut dsi = Dsi::new()?;
            let (back, front) = framebuffers();
            let ltdc = Ltdc::new(front.0.as_ptr() as u32)?;
            let frame_period_us = ltdc.frame_period_us()?;
            log::info!("DSI PHY initialized; waiting 150 ms after panel reset");
            delay(150);
            log::info!("Panel reset delay complete; initializing panel");
            dsi.init_panel()?;
            Ok((dsi, ltdc, back, front, frame_period_us))
        })();
        let (dsi, ltdc, back, front, frame_period_us) = match initialized {
            Ok(initialized) => initialized,
            Err(error) => {
                reset_controllers();
                panel_reset.set_low();
                return Err(error);
            }
        };
        log::info!("Display ready");

        Ok(Self {
            addresses: [back.0.as_ptr() as u32, front.0.as_ptr() as u32],
            buffers: Some([&mut back.0, &mut front.0]),
            dsi,
            ltdc,
            frame_stats: FrameStats::default(),
            frame_period_us,
            fps_started: crate::tick_ms(),
            active: true,
            _panel_reset: panel_reset,
        })
    }

    /// The second buffer is the initial scanout buffer.
    pub fn take_framebuffers(&mut self) -> Option<[&'static mut [u16]; 2]> {
        self.buffers.take()
    }

    /// Call before preparing a frame; attempts without a swap are not counted.
    pub fn begin_frame(&mut self) {
        self.frame_stats.begin_frame(Instant::now().as_micros());
    }

    pub fn poll_vsync(&mut self) -> Result<bool, Error> {
        if !self.active {
            return Ok(false);
        }
        match self.ltdc.poll_vsync() {
            Ok(ready) => Ok(ready),
            Err(error) => {
                reset_controllers();
                self.active = false;
                Err(error)
            }
        }
    }

    pub fn present(&mut self, buffer: Buffer) -> Result<(), Error> {
        if !self.active {
            return Ok(());
        }
        let address = self.addresses[match buffer {
            Buffer::First => 0,
            Buffer::Second => 1,
        }];
        let ready_us = Instant::now().as_micros();
        if let Err(error) = self.ltdc.present(address) {
            reset_controllers();
            self.active = false;
            return Err(error);
        }
        self.frame_stats
            .presented(ready_us, Instant::now().as_micros(), self.frame_period_us);
        Ok(())
    }

    pub fn log_status(&mut self) {
        let now = crate::tick_ms();
        let elapsed = now.wrapping_sub(self.fps_started);
        if elapsed != 0 {
            let stats = self.frame_stats.take_report();
            let fps_tenths = u64::from(stats.frames) * 10_000 / u64::from(elapsed);
            log::trace!(
                "Display: {}.{} FPS ({} frames / {} ms)",
                fps_tenths / 10,
                fps_tenths % 10,
                stats.frames,
                elapsed,
            );
            log::trace!(
                "Render deadlines missed: {} ({} / {} timed frames late; budget {} us)",
                stats.missed_deadlines,
                stats.late_frames,
                stats.timed_frames,
                self.frame_period_us,
            );
            log::trace!(
                "Frame timing: render avg/max {}/{} us; swap wait avg/max {}/{} us",
                stats
                    .render_us
                    .checked_div(u64::from(stats.timed_frames))
                    .unwrap_or(0),
                stats.max_render_us,
                stats
                    .wait_us
                    .checked_div(u64::from(stats.frames))
                    .unwrap_or(0),
                stats.max_wait_us,
            );
            self.fps_started = now;
        }
        self.dsi.log_status(log::Level::Trace);
    }
}

struct Ltdc {
    handle: ffi::LTDC_HandleTypeDef,
    reload_started: Option<u32>,
}

static RELOAD_COMPLETE: AtomicBool = AtomicBool::new(false);

#[interrupt]
fn LTDC() {
    if pac::LTDC.ier().read().rrie() && pac::LTDC.isr().read().rrif() {
        pac::LTDC.ier().modify(|w| w.set_rrie(false));
        pac::LTDC.icr().write(|w| w.set_crrif(Crrif::CLEAR));
        RELOAD_COMPLETE.store(true, Ordering::Release);
        cortex_m::asm::sev();
    }
}

impl Ltdc {
    fn frame_period_us(&self) -> Result<u64, Error> {
        let pixel_clock =
            unsafe { ffi::HAL_RCCEx_GetPeriphCLKFreq(ffi::BITBOX_RCC_PERIPHCLK_LTDC) };
        if pixel_clock == 0 {
            return Err(Error::Failed("LTDC pixel clock"));
        }
        let pixels =
            u64::from(self.handle.Init.TotalWidth + 1) * u64::from(self.handle.Init.TotalHeigh + 1);
        Ok((pixels * 1_000_000).div_ceil(u64::from(pixel_clock)))
    }

    fn new(framebuffer: u32) -> Result<Self, Error> {
        let mut handle = ffi::LTDC_HandleTypeDef {
            Instance: pac::LTDC.as_ptr().cast(),
            Init: ffi::LTDC_InitTypeDef {
                HSPolarity: ffi::LTDC_HSPOLARITY_AL,
                VSPolarity: ffi::LTDC_VSPOLARITY_AL,
                DEPolarity: ffi::LTDC_DEPOLARITY_AL,
                PCPolarity: ffi::LTDC_PCPOLARITY_IPC,
                HorizontalSync: 7,
                VerticalSync: 3,
                AccumulatedHBP: 47,
                AccumulatedVBP: 19,
                AccumulatedActiveW: 47 + WIDTH as u32,
                AccumulatedActiveH: 19 + HEIGHT as u32,
                TotalWidth: 47 + WIDTH as u32 + 30,
                TotalHeigh: 19 + HEIGHT as u32 + 76,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut layer = ffi::LTDC_LayerCfgTypeDef {
            WindowX1: WIDTH as u32,
            WindowY1: HEIGHT as u32,
            PixelFormat: ffi::LTDC_PIXEL_FORMAT_RGB565,
            Alpha: 255,
            BlendingFactor1: ffi::LTDC_BLENDING_FACTOR1_CA,
            BlendingFactor2: ffi::LTDC_BLENDING_FACTOR2_CA,
            FBStartAdress: framebuffer,
            ImageWidth: WIDTH as u32,
            ImageHeight: HEIGHT as u32,
            ..Default::default()
        };
        unsafe {
            check(ffi::HAL_LTDC_Init(&mut handle), "LTDC initialization")?;
            check(
                ffi::HAL_LTDC_ConfigLayer(&mut handle, &mut layer, 0),
                "LTDC layer configuration",
            )?;
        }
        // HAL enables error interrupts; this handler only services reload completion.
        pac::LTDC.ier().write(|w| w.0 = 0);
        pac::LTDC.icr().write(|w| w.set_crrif(Crrif::CLEAR));
        RELOAD_COMPLETE.store(false, Ordering::Relaxed);
        NVIC::unpend(pac::Interrupt::LTDC);
        unsafe { NVIC::unmask(pac::Interrupt::LTDC) };
        Ok(Self {
            handle,
            reload_started: None,
        })
    }

    fn request_reload(&mut self) {
        self.reload_started = Some(unsafe { ffi::HAL_GetTick() });
        critical_section::with(|_| {
            pac::LTDC.icr().write(|w| w.set_crrif(Crrif::CLEAR));
            RELOAD_COMPLETE.store(false, Ordering::Relaxed);
            pac::LTDC.ier().modify(|w| w.set_rrie(true));
            pac::LTDC.srcr().write(|w| w.set_vbr(Vbr::RELOAD));
        });
    }

    fn poll_vsync(&mut self) -> Result<bool, Error> {
        if RELOAD_COMPLETE.swap(false, Ordering::AcqRel) {
            self.reload_started = None;
            return Ok(true);
        }
        if let Some(start) = self.reload_started {
            if unsafe { ffi::HAL_GetTick() }.wrapping_sub(start) >= 100 {
                return Err(Error::Timeout("LTDC vertical blanking"));
            }
        } else {
            // RRIF only fires for requested reloads, including frames with no drawing.
            self.request_reload();
        }
        Ok(false)
    }

    fn wait_for_reload(&mut self) -> Result<(), Error> {
        let start = self.reload_started.unwrap();
        // The renderer must not reuse the old front buffer until the address has latched.
        while !RELOAD_COMPLETE.load(Ordering::Acquire) {
            if unsafe { ffi::HAL_GetTick() }.wrapping_sub(start) >= 100 {
                return Err(Error::Timeout("LTDC vertical blanking"));
            }
            // The ISR's SEV also covers completion between the check and WFE.
            // SysTick wakes us to enforce the timeout if the display stops.
            cortex_m::asm::wfe();
        }
        self.reload_started = None;
        Ok(())
    }

    fn present(&mut self, framebuffer: u32) -> Result<(), Error> {
        if self.reload_started.is_some() {
            self.wait_for_reload()?;
        }
        cortex_m::asm::dsb();
        unsafe {
            check(
                ffi::HAL_LTDC_SetAddress_NoReload(&mut self.handle, framebuffer, 0),
                "LTDC framebuffer address",
            )
        }?;
        self.request_reload();
        self.wait_for_reload()?;
        Ok(())
    }
}

impl Drop for Ltdc {
    fn drop(&mut self) {
        NVIC::mask(pac::Interrupt::LTDC);
        pac::LTDC.ier().write(|w| w.0 = 0);
        NVIC::unpend(pac::Interrupt::LTDC);
    }
}

struct Dsi(ffi::DSI_HandleTypeDef);

impl Dsi {
    fn new() -> Result<Self, Error> {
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

    fn start(&mut self, command_mode: bool) -> Result<(), Error> {
        log::info!("DSI start: command_mode={command_mode}, selecting PLL3");
        // DSI register access needs PLL3 while the host is stopped.
        RCC.ccipr2().modify(|w| w.set_dsisel(Dsisel::PLL3_P));
        cortex_m::asm::dsb();
        log::info!("DSI stopping host");
        check(unsafe { ffi::HAL_DSI_Stop(&mut self.0) }, "DSI stop")?;
        log::info!("DSI configuring mode");
        DSIHOST.mcr().modify(|w| w.set_cmdm(command_mode));
        DSIHOST.wcfgr().modify(|w| w.set_dsim(command_mode));
        DSIHOST.wcr().modify(|w| w.set_ltdcen(!command_mode));
        log::info!("DSI starting host");
        check(unsafe { ffi::HAL_DSI_Start(&mut self.0) }, "DSI start")?;
        log::info!("DSI host started; selecting PHY clock");
        RCC.ccipr2().modify(|w| w.set_dsisel(Dsisel::DSI_PHY));
        cortex_m::asm::dsb();
        log::info!("DSI PHY clock selected");
        Ok(())
    }

    fn wait_idle(&self) -> Result<(), Error> {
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

    fn log_status(&self, level: log::Level) {
        log::log!(
            level,
            "DSI status: WISR={:#x}, GPSR={:#x}, PSR={:#x}, ISR0={:#x}, ISR1={:#x}",
            DSIHOST.wisr().read().0,
            DSIHOST.gpsr().read().0,
            DSIHOST.psr().read().0,
            DSIHOST.isr0().read().0,
            DSIHOST.isr1().read().0,
        );
        log::log!(
            level,
            "LTDC status: ISR={:#x}, CPSR={:#x}, framebuffer={:#x}",
            pac::LTDC.isr().read().0,
            pac::LTDC.cpsr().read().0,
            pac::LTDC.layer(0).cfbar().read().0,
        );
    }

    fn init_panel(&mut self) -> Result<(), Error> {
        log::info!("Preparing display ID probe");
        DSIHOST.cmcr().modify(|w| {
            w.set_dsr0tx(true);
            w.set_mrdps(true);
        });
        self.start(true)?;
        log::info!("Reading display ID (0xa1)");
        let mut id = [0; 5];
        let status = unsafe {
            ffi::HAL_DSI_Read(
                &mut self.0,
                0,
                id.as_mut_ptr(),
                id.len() as u32,
                ffi::DSI_DCS_SHORT_PKT_READ,
                0xa1,
                core::ptr::null_mut(),
            )
        };
        if status != ffi::HAL_StatusTypeDef::HAL_OK {
            self.log_status(log::Level::Info);
        }
        check(status, "DSI panel ID")?;
        log::info!("Display ID received; waiting for bus turnaround");
        self.wait_idle()?;
        log::info!("Display ID: {id:02x?}");
        let is_sn = match id {
            [0x88, 0x02, ..] => false,
            [0x99, 0x03, ..] => true,
            _ => return Err(Error::UnknownPanel(id)),
        };
        log::info!(
            "Initializing {}",
            if is_sn { "ST7701SN" } else { "ST7701S" }
        );
        DSIHOST.cmcr().modify(|w| {
            w.set_dsr0tx(false);
            w.set_mrdps(false);
        });
        if is_sn {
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
        }
        // Command mode avoids fitting the initialization packets into video blanking intervals.
        // ST7701S needs LTDC video timing while it receives its commands.
        self.start(is_sn)?;
        log::info!("Sending panel initialization commands");
        for &(command, data, delay_ms) in PANEL_INIT {
            let data = if is_sn && command == 0xb5 {
                &[0x48]
            } else {
                data
            };
            self.write(command, data)?;
            if is_sn {
                self.wait_idle()?;
            }
            if delay_ms != 0 {
                delay(delay_ms);
            }
        }
        if is_sn {
            self.start(false)?;
        }
        log::info!(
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
        log::info!(
            "DSI link: WRPCR={:#x}, CLTCR={:#x}, DLTCR={:#x}, VMCR={:#x}",
            DSIHOST.wrpcr().read().0,
            DSIHOST.cltcr().read().0,
            DSIHOST.dltcr().read().0,
            DSIHOST.vmcr().read().0,
        );
        self.log_status(log::Level::Info);
        Ok(())
    }

    fn write(&mut self, command: u8, data: &[u8]) -> Result<(), Error> {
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
