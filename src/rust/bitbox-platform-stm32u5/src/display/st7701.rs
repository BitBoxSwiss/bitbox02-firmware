// SPDX-License-Identifier: Apache-2.0

use super::{Error, delay, dsi::Dsi};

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

pub(super) fn init(dsi: &mut Dsi) -> Result<(), Error> {
    log::trace!("Preparing display ID probe");
    dsi.set_low_power_reads(true);
    dsi.start(true)?;
    log::trace!("Reading display ID (0xa1)");
    let id = dsi.read_panel_id(0xa1)?;
    log::trace!("Display ID: {id:02x?}");
    let is_sn = match id {
        [0x88, 0x02, ..] => false,
        [0x99, 0x03, ..] => true,
        _ => return Err(Error::UnknownPanel(id)),
    };
    log::trace!(
        "Initializing {}",
        if is_sn { "ST7701SN" } else { "ST7701S" }
    );
    dsi.set_low_power_reads(false);
    if is_sn {
        dsi.enable_low_power_writes()?;
    }
    // Command mode avoids fitting the initialization packets into video blanking intervals.
    // ST7701S needs LTDC video timing while it receives its commands.
    dsi.start(is_sn)?;
    log::trace!("Sending panel initialization commands");
    for &(command, data, delay_ms) in PANEL_INIT {
        let data = if is_sn && command == 0xb5 {
            &[0x48]
        } else {
            data
        };
        dsi.write(command, data)?;
        if is_sn {
            dsi.wait_idle()?;
        }
        if delay_ms != 0 {
            delay(delay_ms);
        }
    }
    if is_sn {
        dsi.start(false)?;
    }
    Ok(())
}
