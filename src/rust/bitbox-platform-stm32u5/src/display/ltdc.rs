// SPDX-License-Identifier: Apache-2.0

use bitbox_mcu_stm32u5::pac::{
    self, interrupt,
    ltdc::vals::{Crrif, Vbr},
};
use bitbox_platform_stm32u5_sys as ffi;
use core::sync::atomic::{AtomicBool, Ordering};
use cortex_m::peripheral::NVIC;

use super::{Error, HEIGHT, WIDTH, check};

pub(super) struct Ltdc {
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
    pub(super) fn frame_period_us(&self) -> Result<u64, Error> {
        let pixel_clock =
            unsafe { ffi::HAL_RCCEx_GetPeriphCLKFreq(ffi::BITBOX_RCC_PERIPHCLK_LTDC) };
        if pixel_clock == 0 {
            return Err(Error::Failed("LTDC pixel clock"));
        }
        let pixels =
            u64::from(self.handle.Init.TotalWidth + 1) * u64::from(self.handle.Init.TotalHeigh + 1);
        Ok((pixels * 1_000_000).div_ceil(u64::from(pixel_clock)))
    }

    pub(super) fn new(framebuffer: u32) -> Result<Self, Error> {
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

    pub(super) fn poll_vsync(&mut self) -> Result<bool, Error> {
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

    pub(super) fn present(&mut self, framebuffer: u32) -> Result<(), Error> {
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

pub(super) fn log_status(level: log::Level) {
    log::log!(
        level,
        "LTDC status: ISR={:#x}, CPSR={:#x}, framebuffer={:#x}",
        pac::LTDC.isr().read().0,
        pac::LTDC.cpsr().read().0,
        pac::LTDC.layer(0).cfbar().read().0,
    );
}
