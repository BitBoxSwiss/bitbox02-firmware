// SPDX-License-Identifier: Apache-2.0

#[derive(Default)]
pub(crate) struct FrameStats {
    pub frames: u32,
    pub timed_frames: u32,
    pub late_frames: u32,
    pub missed_deadlines: u64,
    pub render_us: u64,
    pub max_render_us: u64,
    pub wait_us: u64,
    pub max_wait_us: u64,
    started_us: Option<u64>,
}

impl FrameStats {
    pub fn begin_frame(&mut self, now_us: u64) {
        // A refresh attempt without a swap is idle time, not an unfinished frame.
        self.started_us = Some(now_us);
    }

    pub fn presented(&mut self, ready_us: u64, presented_us: u64, budget_us: u64) {
        assert!(budget_us != 0);
        self.frames += 1;
        let wait_us = presented_us.wrapping_sub(ready_us);
        self.wait_us += wait_us;
        self.max_wait_us = self.max_wait_us.max(wait_us);
        if let Some(started_us) = self.started_us.take() {
            let render_us = ready_us.wrapping_sub(started_us);
            self.timed_frames += 1;
            self.render_us += render_us;
            self.max_render_us = self.max_render_us.max(render_us);
            let missed = render_us.saturating_sub(1) / budget_us;
            self.late_frames += u32::from(missed != 0);
            self.missed_deadlines += missed;
        }
    }

    pub fn take_report(&mut self) -> Self {
        let started_us = self.started_us;
        let report = core::mem::take(self);
        self.started_us = started_us;
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_presented_ignores_idle_refresh_attempts() {
        let mut stats = FrameStats::default();
        for now in (0..=160_000).step_by(1000) {
            stats.begin_frame(now);
        }
        assert_eq!(stats.frames, 0);
        assert_eq!(stats.missed_deadlines, 0);
        stats.presented(160_500, 170_000, 16_000);
        assert_eq!(stats.frames, 1);
        assert_eq!(stats.render_us, 500);
        assert_eq!(stats.wait_us, 9500);
        assert_eq!(stats.missed_deadlines, 0);
    }

    #[test]
    fn test_presented_counts_deadlines_and_late_frames() {
        let mut stats = FrameStats::default();
        for render_us in [16_000, 16_001, 80_001] {
            stats.begin_frame(0);
            stats.presented(render_us, render_us, 16_000);
        }
        assert_eq!(stats.frames, 3);
        assert_eq!(stats.timed_frames, 3);
        assert_eq!(stats.late_frames, 2);
        assert_eq!(stats.missed_deadlines, 6);
        assert_eq!(stats.render_us, 112_002);
        assert_eq!(stats.max_render_us, 80_001);
    }

    #[test]
    fn test_presented_excludes_swap_wait() {
        let mut stats = FrameStats::default();
        stats.begin_frame(0);
        stats.presented(200, 100_200, 16_000);
        assert_eq!(stats.missed_deadlines, 0);
        assert_eq!(stats.render_us, 200);
        assert_eq!(stats.wait_us, 100_000);
        assert_eq!(stats.max_wait_us, 100_000);
    }

    #[test]
    fn test_presented_without_start() {
        let mut stats = FrameStats::default();
        stats.presented(200, 1000, 16_000);
        assert_eq!(stats.frames, 1);
        assert_eq!(stats.timed_frames, 0);
        assert_eq!(stats.missed_deadlines, 0);
    }

    #[test]
    fn test_presented_clock_wrap() {
        let mut stats = FrameStats::default();
        stats.begin_frame(u64::MAX - 30);
        stats.presented(20, 30, 50);
        assert_eq!(stats.render_us, 51);
        assert_eq!(stats.wait_us, 10);
        assert_eq!(stats.missed_deadlines, 1);
    }

    #[test]
    fn test_take_report() {
        let mut stats = FrameStats::default();
        stats.begin_frame(0);
        stats.presented(20_000, 25_000, 16_000);
        stats.begin_frame(30_000);
        let report = stats.take_report();
        assert_eq!(report.frames, 1);
        assert_eq!(report.missed_deadlines, 1);
        assert_eq!(stats.frames, 0);
        assert_eq!(stats.missed_deadlines, 0);
        stats.presented(30_200, 32_000, 16_000);
        assert_eq!(stats.render_us, 200);
    }
}
