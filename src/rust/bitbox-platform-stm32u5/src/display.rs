// SPDX-License-Identifier: Apache-2.0

mod dsi;
mod ltdc;
mod st7701;

use bitbox_mcu_stm32u5::pac::{self, RCC, rcc::vals::Dsisel};
use bitbox_platform_stm32u5_sys as ffi;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, Ordering};
use cortex_m::peripheral::NVIC;
use embassy_stm32::{Peri, gpio::Output, peripherals};
use embassy_time::Instant;

use crate::display_stats::FrameStats;
use dsi::Dsi;
use ltdc::Ltdc;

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
        log::trace!("Starting display clocks");
        if let Err(error) = init_clocks() {
            panel_reset.set_low();
            return Err(error);
        }
        log::trace!("Initializing DSI");
        reset_controllers();
        log::trace!(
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
            log::trace!("DSI PHY initialized; waiting 150 ms after panel reset");
            delay(150);
            log::trace!("Panel reset delay complete; initializing panel");
            st7701::init(&mut dsi)?;
            dsi.log_config();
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

    pub fn is_active(&self) -> bool {
        self.active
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
