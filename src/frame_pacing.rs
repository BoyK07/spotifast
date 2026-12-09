//! Frame pacing on Windows without a vsync swap.
//!
//! NVIDIA's default OpenGL present method (a DXGI swapchain composed by DWM)
//! sometimes puts a vsync-swapped frame on screen before anything is drawn on
//! it, so the window flashes its clear colour for one frame. Swapping without
//! vsync and waiting for the compositor before each frame keeps the same
//! pacing without the flashes.
//!
//! The wait happens before egui reads the frame's input, so the frame's clock
//! is the moment the compositor started its frame, and egui is told how long
//! the compositor's frames are. egui starts a frame that long before the time
//! a repaint was asked for; without the real length it assumes 1/60 s, which
//! on a faster display turns every request for the next 1/60 s into an
//! immediate repaint.

use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    /// Whether the last [`begin_pass`] knew the compositor's pace.
    static ALIGNED: Cell<bool> = const { Cell::new(false) };
    /// When the frame being built started: the end of its wait.
    static PASS_START: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Turns the vsync swap off on Windows; [`begin_pass`] paces the frames
/// there instead.
pub fn native_options(mut options: eframe::NativeOptions) -> eframe::NativeOptions {
    if cfg!(windows) {
        options.glow_options.vsync = false;
    }
    options
}

/// Waits for the compositor's next frame and fits `input` to it: its clock
/// moves to the end of the wait and its predicted frame length becomes the
/// compositor's, when that is known.
pub fn begin_pass(input: &mut egui::RawInput) {
    let start = Instant::now();
    let span = crate::profile::span("pace.dwm_wait");
    wait_for_compositor();
    drop(span);
    let started = Instant::now();
    let waited = started.duration_since(start);
    crate::profile::peak("pace.dwm_wait", waited);
    if waited > Duration::from_millis(25) {
        crate::profile::count("pace.dwm_wait>25ms");
    }
    PASS_START.with(|cell| cell.set(Some(started)));
    if let Some(time) = input.time.as_mut() {
        *time += started.duration_since(start).as_secs_f64();
    }
    match refresh_period() {
        Some(period) => {
            input.predicted_dt = period as f32;
            ALIGNED.with(|aligned| aligned.set(true));
        }
        None => ALIGNED.with(|aligned| aligned.set(false)),
    }
}

/// Whether frames start when the compositor starts one ([`begin_pass`] knew
/// the compositor's pace), rather than whenever a repaint was due.
pub fn aligned() -> bool {
    ALIGNED.with(Cell::get)
}

/// Makes this thread's frames count as aligned, for tests that play the
/// compositor themselves.
#[cfg(test)]
pub fn align_for_test(on: bool) {
    ALIGNED.with(|aligned| aligned.set(on));
}

/// How long ago the frame being built started; zero when unknown.
pub fn since_pass_start() -> Duration {
    PASS_START.with(|cell| cell.get().map_or(Duration::ZERO, |start| start.elapsed()))
}

/// Blocks until the desktop compositor has composed its next frame. Does
/// nothing outside Windows.
pub fn wait_for_compositor() {
    #[cfg(windows)]
    // SAFETY: DwmFlush takes no arguments and returns at once with an error
    // when composition is off.
    unsafe {
        DwmFlush();
    }
}

/// Seconds between the compositor's frames; `None` outside Windows or when
/// the compositor does not say.
pub fn refresh_period() -> Option<f64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
        let mut info = DWM_TIMING_INFO {
            cbSize: size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a writable DWM_TIMING_INFO with its size set; a
        // null window asks for the whole desktop's timing.
        let status = unsafe { DwmGetCompositionTimingInfo(std::ptr::null_mut(), &mut info) };
        if status != 0 {
            return None;
        }
        let rate = info.rateCompose;
        let rate = if rate.uiNumerator == 0 {
            info.rateRefresh
        } else {
            rate
        };
        let (numerator, denominator) = (rate.uiNumerator, rate.uiDenominator);
        if numerator == 0 || denominator == 0 {
            return None;
        }
        let period = f64::from(denominator) / f64::from(numerator);
        (0.001..=0.1).contains(&period).then_some(period)
    }
    #[cfg(not(windows))]
    None
}

#[cfg(windows)]
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmFlush() -> i32;
}

#[cfg(test)]
mod tests {
    #[test]
    fn vsync_swap_is_kept_outside_windows() {
        let options = super::native_options(eframe::NativeOptions::default());
        assert_eq!(options.glow_options.vsync, !cfg!(windows));
    }

    #[test]
    fn waiting_for_the_compositor_returns() {
        super::wait_for_compositor();
    }

    #[test]
    fn a_pass_keeps_its_clock_moving_forward_and_its_frame_length_plausible() {
        let mut input = egui::RawInput {
            time: Some(2.0),
            ..Default::default()
        };
        super::begin_pass(&mut input);
        assert!(input.time.is_some_and(|time| time >= 2.0));
        assert!(input.predicted_dt > 0.0 && input.predicted_dt <= 0.1);
        assert_eq!(super::aligned(), super::refresh_period().is_some());
    }
}
