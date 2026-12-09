//! Fits the pause a plugin asks for between its frames to the display.
//!
//! A pause becomes a whole number of the display's frames, rounded up so the
//! frame rate a plugin asks for is the most it gets: 60 frames a second on a
//! 165 Hz display is every third frame, evenly, rather than an uneven mix of
//! every second and every third. egui starts a repaint one predicted frame
//! before the delay it was given, so the delay asked for makes up for that,
//! and a frame a little early still counts as due.

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pacing {
    /// Seconds per display frame (egui's predicted frame length).
    period: f64,
    /// Whether frames start when the display's frames do, as
    /// [`crate::frame_pacing::begin_pass`] makes them on Windows.
    aligned: bool,
}

impl Pacing {
    pub fn new(period: f64, aligned: bool) -> Self {
        let period = if period.is_finite() && period > 0.0 {
            period
        } else {
            1.0 / 60.0
        };
        Self { period, aligned }
    }

    pub fn of(ctx: &egui::Context) -> Self {
        let period = ctx.input(|input| f64::from(input.predicted_dt));
        Self::new(period, crate::frame_pacing::aligned())
    }

    /// `seconds` as a whole number of display frames, at least one, rounded
    /// up (a pause within a twentieth of a frame of a whole number is that).
    pub fn round(self, seconds: f64) -> f64 {
        (seconds / self.period - 0.05).ceil().max(1.0) * self.period
    }

    /// How much sooner than asked a frame still counts as the one asked for.
    /// Aligned frames land on display frames, so half of one absorbs the
    /// jitter; others start up to a frame before the display shows them.
    fn slack(self) -> f64 {
        if self.aligned {
            self.period / 2.0
        } else {
            self.period
        }
    }

    /// Whether the frame wanted `wanted` seconds after one drawn at
    /// `drawn_at` is due at `now`.
    pub fn due(self, drawn_at: f64, wanted: f64, now: f64) -> bool {
        // A microsecond covers rounding in the sums of seconds.
        now + 1e-6 >= drawn_at + self.round(wanted) - self.slack()
    }

    /// The delay to ask egui for, so that the frame for `until` seconds after
    /// this one started (already rounded) starts on time.
    pub fn delay(self, until: f64) -> Duration {
        self.delay_after(until, crate::frame_pacing::since_pass_start().as_secs_f64())
    }

    /// [`Pacing::delay`] when `elapsed` seconds of this frame have gone by.
    /// egui wakes one predicted frame early, counting from when the repaint
    /// is asked for. Aligned frames then wait for the display's next frame,
    /// so waking halfway through the display frame before the target lands
    /// on it, with room for timer and compositor jitter either way.
    fn delay_after(self, until: f64, elapsed: f64) -> Duration {
        let ask = if self.aligned {
            until + self.period * WAKE_AFTER - elapsed
        } else {
            until
        };
        // Exactly zero would make egui run two passes.
        Duration::from_secs_f64(ask.max(MIN_DELAY))
    }
}

/// How far into the display frame before the target an aligned frame wakes,
/// in display frames.
const WAKE_AFTER: f64 = 0.5;
/// The shortest delay asked for, in seconds.
const MIN_DELAY: f64 = 1e-6;

#[cfg(test)]
mod tests {
    use super::*;

    const HZ_165: f64 = 1.0 / 165.0;

    #[test]
    fn a_pause_becomes_whole_display_frames() {
        let pacing = Pacing::new(HZ_165, true);
        assert!((pacing.round(1.0 / 60.0) - 3.0 * HZ_165).abs() < 1e-12);
        assert!((pacing.round(1.0 / 30.0) - 6.0 * HZ_165).abs() < 1e-12);
        assert!((pacing.round(0.0) - HZ_165).abs() < 1e-12, "at least one");
        let sixty = Pacing::new(1.0 / 60.0, false);
        assert!((sixty.round(1.0 / 60.0) - 1.0 / 60.0).abs() < 1e-12);
        let fast = Pacing::new(1.0 / 144.0, true);
        assert!(
            (fast.round(1.0 / 60.0) - 3.0 / 144.0).abs() < 1e-12,
            "60 a second on 144 Hz is 48, not 72"
        );
    }

    #[test]
    fn an_aligned_frame_is_due_on_its_display_frame_and_not_one_before() {
        let pacing = Pacing::new(HZ_165, true);
        let drawn = 10.0;
        assert!(!pacing.due(drawn, 1.0 / 60.0, drawn + 2.0 * HZ_165));
        assert!(pacing.due(drawn, 1.0 / 60.0, drawn + 3.0 * HZ_165 - 0.0003));
        assert!(pacing.due(drawn, 1.0 / 60.0, drawn + 3.0 * HZ_165));
    }

    /// egui subtracts one predicted frame from the delay; the pass it wakes
    /// for then waits for the display's next frame when aligned.
    #[test]
    fn the_asked_delay_wakes_egui_inside_the_frame_before_the_target() {
        let pacing = Pacing::new(HZ_165, true);
        let target = pacing.round(1.0 / 60.0);
        for elapsed in [0.0, 0.002, 0.005] {
            let asked = pacing.delay_after(target, elapsed).as_secs_f64();
            let wake = elapsed + asked - HZ_165;
            assert!(
                (wake - (target - HZ_165 / 2.0)).abs() < 1e-9,
                "{wake} {target}"
            );
        }

        let unaligned = Pacing::new(1.0 / 60.0, false);
        let wake = unaligned.delay(1.0 / 30.0).as_secs_f64() - 1.0 / 60.0;
        assert!(
            unaligned.due(0.0, 1.0 / 30.0, wake),
            "a pass woken early still draws"
        );
    }

    #[test]
    fn a_nonsense_frame_length_falls_back_to_sixty_hertz() {
        assert_eq!(Pacing::new(0.0, true).period, 1.0 / 60.0);
        assert_eq!(Pacing::new(f64::NAN, false).period, 1.0 / 60.0);
        assert_eq!(
            Pacing::new(1.0, false).delay_after(-1.0, 0.0),
            Duration::from_secs_f64(MIN_DELAY)
        );
    }
}
