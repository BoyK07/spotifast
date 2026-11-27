//! No stray top line in fullscreen for the frameless main window on Windows.
//!
//! winit gives an undecorated window its drop shadow by shifting the client
//! area down one pixel in `WM_NCCALCSIZE`, which leaves a one-pixel strip the
//! window never paints. egui drops that shadow when decorations change in
//! fullscreen but not when only the fullscreen state changes, so the strip
//! stayed on screen above fullscreen lyrics. Re-sending the unchanged
//! decorations makes egui-winit redo the shadow decision for the new state.

use egui::{Context, Id, ViewportCommand};

/// Whether the window has to redo its shadow decision: the frameless main
/// window, once its fullscreen state differs from what was last handled
/// (a window starts out windowed).
fn needs_shadow_refresh(
    fullscreen: bool,
    handled: Option<bool>,
    custom_titlebar: bool,
    mini_player: bool,
) -> bool {
    custom_titlebar && !mini_player && handled.unwrap_or(false) != fullscreen
}

/// Call once per frame. Does nothing outside Windows.
pub fn sync(ctx: &Context, custom_titlebar: bool, mini_player: bool) {
    if !cfg!(windows) {
        return;
    }
    let fullscreen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
    let id = Id::new("spotifast_fullscreen_frame");
    let handled = ctx.data(|data| data.get_temp::<bool>(id));
    if needs_shadow_refresh(fullscreen, handled, custom_titlebar, mini_player) {
        ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
    }
    if handled != Some(fullscreen) {
        ctx.data_mut(|data| data.insert_temp(id, fullscreen));
    }
}

#[cfg(test)]
mod tests {
    use super::needs_shadow_refresh;

    #[test]
    fn entering_fullscreen_with_the_custom_title_bar_refreshes_the_shadow() {
        assert!(needs_shadow_refresh(true, Some(false), true, false));
        assert!(needs_shadow_refresh(true, None, true, false));
    }

    #[test]
    fn leaving_fullscreen_refreshes_it_back() {
        assert!(needs_shadow_refresh(false, Some(true), true, false));
    }

    #[test]
    fn unchanged_state_and_the_windowed_start_do_nothing() {
        assert!(!needs_shadow_refresh(true, Some(true), true, false));
        assert!(!needs_shadow_refresh(false, Some(false), true, false));
        assert!(!needs_shadow_refresh(false, None, true, false));
    }

    #[test]
    fn system_frame_and_mini_player_are_left_alone() {
        assert!(!needs_shadow_refresh(true, Some(false), false, false));
        assert!(!needs_shadow_refresh(true, Some(false), true, true));
    }
}
