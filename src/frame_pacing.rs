//! Frame pacing on Windows without a vsync swap.
//!
//! NVIDIA's default OpenGL present method (a DXGI swapchain composed by DWM)
//! sometimes puts a vsync-swapped frame on screen before anything is drawn on
//! it, so the window flashes its clear colour for one frame. Swapping without
//! vsync and waiting for the compositor before each frame keeps the same
//! pacing without the flashes.

/// Turns the vsync swap off on Windows; [`wait_for_compositor`] paces the
/// frames there instead.
pub fn native_options(mut options: eframe::NativeOptions) -> eframe::NativeOptions {
    if cfg!(windows) {
        options.glow_options.vsync = false;
    }
    options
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
}
