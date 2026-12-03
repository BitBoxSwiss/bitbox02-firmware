// SPDX-License-Identifier: Apache-2.0

use alloc::format;
use alloc::rc::Rc;
use core::cell::Cell;

use bitbox_lvgl::{
    self as lvgl, ArcExt, BitboxLabel, BitboxLabelLongMode, LabelExt, LvAlign, LvArc, LvArcMode,
    LvEventCode, LvObj, LvObjFlag, LvOpacityLevel, LvPart, ObjExt,
};

/// Outer diameter of the progress ring, in pixels (mockup).
const RING_SIZE: i32 = 215;
/// Stroke width of the progress ring (mockup).
const RING_WIDTH: i32 = 10;
/// The ring fills counter-clockwise from 12 o'clock. LVGL angles start at 3 o'clock and grow
/// clockwise.
const RING_START_ANGLE: i32 = 270;
/// Finer than whole percents so that the ring advances smoothly.
const RING_RANGE: u32 = 1000;
/// Distance from the top of the screen to the title (mockup).
const TITLE_TOP: i32 = 520;

pub struct Progress {
    ring: LvArc,
    percent_label: BitboxLabel,
    percent: u32,
    /// Cleared when LVGL deletes the screen. The widget handles dangle from then on.
    alive: Rc<Cell<bool>>,
}

impl Progress {
    /// `denominator` must be non-zero and `numerator <= denominator`.
    pub fn set_fraction(&mut self, numerator: u32, denominator: u32) {
        if !self.alive.get() {
            return;
        }
        let scale =
            |range: u32| (u64::from(numerator) * u64::from(range) / u64::from(denominator)) as u32;
        self.ring.set_value(scale(RING_RANGE) as i32);
        let percent = scale(100);
        if percent != self.percent {
            self.percent = percent;
            self.percent_label.set_text(&format!("{percent}%")).unwrap();
        }
    }

    /// The progress screen, unless LVGL has already deleted it.
    pub fn screen(&self) -> Option<LvObj> {
        self.alive.get().then(|| self.ring.screen())
    }
}

pub fn build_progress_screen(title: &str) -> (LvObj, Progress) {
    let screen = LvObj::new().unwrap();
    screen.set_style_bg_color(lvgl::color::black(), 0);
    screen.set_style_text_color(lvgl::color::white(), 0);
    screen.set_style_text_font(lvgl::fonts::INTER_REGULAR_32, 0);

    let alive = Rc::new(Cell::new(true));
    screen
        .add_event_cb(LvEventCode::LV_EVENT_DELETE, {
            let alive = Rc::clone(&alive);
            move || alive.set(false)
        })
        .unwrap();

    let ring = LvArc::new(&screen).unwrap();
    ring.set_size(RING_SIZE, RING_SIZE);
    ring.align(LvAlign::LV_ALIGN_CENTER, 0, 0);
    // The arc widget is a touch-adjustable input by default.
    ring.remove_flag(LvObjFlag::LV_OBJ_FLAG_CLICKABLE);
    ring.set_rotation(RING_START_ANGLE);
    ring.set_bg_angles(0, 360);
    ring.set_mode(LvArcMode::LV_ARC_MODE_REVERSE);
    ring.set_range(0, RING_RANGE as i32);
    ring.set_value(0);
    // Only the filled part is visible: no track and no knob.
    ring.set_style_arc_opa(
        LvOpacityLevel::LV_OPA_TRANSP as u8,
        LvPart::LV_PART_MAIN as u32,
    );
    ring.set_style_bg_opa(
        LvOpacityLevel::LV_OPA_TRANSP as u8,
        LvPart::LV_PART_KNOB as u32,
    );
    let indicator = LvPart::LV_PART_INDICATOR as u32;
    ring.set_style_arc_width(RING_WIDTH, indicator);
    ring.set_style_arc_color(lvgl::color::white(), indicator);
    ring.set_style_arc_rounded(false, indicator);

    let percent_label = BitboxLabel::new(&screen).unwrap();
    percent_label.set_text("0%").unwrap();
    percent_label.align(LvAlign::LV_ALIGN_CENTER, 0, 0);

    let title_label = BitboxLabel::new(&screen).unwrap();
    title_label.set_width(380);
    title_label.set_long_mode(BitboxLabelLongMode::Wrap);
    title_label.set_text(title).unwrap();
    title_label.set_style_text_align(lvgl::LvTextAlign::LV_TEXT_ALIGN_CENTER, 0);
    title_label.align(LvAlign::LV_ALIGN_TOP_MID, 0, TITLE_TOP);

    (
        screen,
        Progress {
            ring,
            percent_label,
            percent: 0,
            alive,
        },
    )
}

#[cfg(test)]
mod tests {
    extern crate std;

    use alloc::string::String;
    use bitbox_lvgl::{class, ffi};

    use super::super::test_util::{coords, lock_and_init, pump_for};
    use super::*;

    struct Harness {
        screen: LvObj,
        progress: Progress,
    }

    impl Harness {
        fn new(title: &str) -> Self {
            let (screen, progress) = build_progress_screen(title);
            unsafe { ffi::lv_screen_load(screen.as_ptr()) };
            pump_for(60); // layout + first render
            Self { screen, progress }
        }

        fn percent_text(&self) -> String {
            String::from(
                self.progress
                    .percent_label
                    .get_text()
                    .unwrap()
                    .to_str()
                    .unwrap(),
            )
        }

        fn title_label(&self) -> BitboxLabel {
            self.screen
                .child(2)
                .unwrap()
                .try_downcast::<class::LabelTag>()
                .unwrap()
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            // Swap in a fresh empty screen so the tested screen can be deleted.
            let blank = LvObj::new().unwrap();
            unsafe {
                ffi::lv_screen_load(blank.as_ptr());
            }
            pump_for(40);
            unsafe { core::ptr::read(&self.screen).delete() };
        }
    }

    #[test]
    fn test_build_progress_screen() {
        let _lock = lock_and_init();
        let harness = Harness::new("Loading transaction...");

        assert_eq!(harness.percent_text(), "0%");
        assert_eq!(harness.progress.ring.get_value(), 0);
        let title = harness.title_label();
        assert_eq!(
            title.get_text().unwrap().to_str().unwrap(),
            "Loading transaction..."
        );

        // Inclusive bounds put the center of an even-sized object half a pixel off.
        let center = |area: &lvgl::LvArea| ((area.x1 + area.x2) / 2, (area.y1 + area.y2) / 2);
        let ring = coords(&harness.progress.ring);
        let (ring_x, ring_y) = center(&ring);
        assert_eq!((ring_x, ring_y), (240, 400));
        let (percent_x, percent_y) = center(&coords(&harness.progress.percent_label));
        assert!((percent_x - ring_x).abs() <= 1);
        assert!((percent_y - ring_y).abs() <= 1);
        let title = coords(&title);
        assert!((center(&title).0 - ring_x).abs() <= 1);
        assert!(title.y1 > ring.y2);
    }

    #[test]
    fn test_set_fraction() {
        let _lock = lock_and_init();
        let mut harness = Harness::new("Loading transaction...");

        for (numerator, denominator, percent, ring_value) in [
            (1, 4, "25%", 250),
            (1, 3, "33%", 333),
            (2, 3, "66%", 666),
            (0, 7, "0%", 0),
            (7, 7, "100%", 1000),
            (u32::MAX, u32::MAX, "100%", 1000),
        ] {
            harness.progress.set_fraction(numerator, denominator);
            assert_eq!(harness.percent_text(), percent);
            assert_eq!(harness.progress.ring.get_value(), ring_value);
        }

        // A quarter covers 9 to 12 o'clock: angles are relative to `RING_START_ANGLE`.
        harness.progress.set_fraction(1, 4);
        assert_eq!(harness.progress.ring.get_rotation(), 270);
        assert_eq!(harness.progress.ring.get_angle_start(), 270);
        assert_eq!(harness.progress.ring.get_angle_end(), 360);
    }

    #[test]
    fn test_screen() {
        let _lock = lock_and_init();
        let (screen, mut progress) = build_progress_screen("Loading transaction...");
        assert_eq!(progress.screen(), Some(screen));

        unsafe { progress.screen().unwrap().delete() };
        assert_eq!(progress.screen(), None);
        // Must not touch the deleted widgets.
        progress.set_fraction(1, 2);
    }
}
