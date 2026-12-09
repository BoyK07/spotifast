//! A control a plugin asks for while drawing shows in its next frames at once
//! and does not flip back while the app carries it out.

use super::app_with;
use crate::app::App;

/// Records `P` (playing) or `-` (paused) for every frame it draws, asks to
/// play or pause in its fourth frame, and toasts what it saw in its twelfth.
const RECORDING: &str = r##"
    local frames, seen = 0, ""
    spotifast.overlay(function(ui, painter)
      frames = frames + 1
      local now = spotifast.now_playing()
      seen = seen .. (now and (now.playing and "P" or "-") or "?")
      if frames == 4 then spotifast.toggle_play() end
      if frames == 12 then spotifast.toast(seen) end
      spotifast.request_repaint(0.05)
    end)
"##;

#[test]
fn play_or_pause_asked_for_while_drawing_flips_the_state_once() {
    let (mut app, ctx) = app_with(&[("plugin", RECORDING)]);
    for step in 0..13 {
        app_frame(&mut app, &ctx, f64::from(step) * 0.1);
    }
    let seen = app
        .toasts
        .iter()
        .rev()
        .find(|toast| toast.message.len() == 12)
        .map(|toast| toast.message.clone())
        .unwrap_or_else(|| {
            let all: Vec<_> = app.toasts.iter().map(|t| t.message.clone()).collect();
            panic!("no record among {all:?}")
        });
    // Nothing is observed before the first tick.
    let seen = seen.trim_start_matches('?');
    let first = seen.chars().next().unwrap();
    let flips = seen
        .chars()
        .zip(seen.chars().skip(1))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(flips, 1, "the state flipped more than once: {seen}");
    let flipped_at = seen.chars().position(|c| c != first).unwrap();
    // The asking frame drew what it read before asking.
    let asked_at = 3 - (12 - seen.len());
    assert_eq!(flipped_at, asked_at + 1, "the next frame shows it: {seen}");
}

/// One frame in the order the app runs it: the background work (which ticks
/// the plugins) first, then the window.
fn app_frame(app: &mut App, ctx: &egui::Context, time: f64) {
    app.background_frame(ctx);
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            time: Some(time),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    std::thread::sleep(std::time::Duration::from_millis(120));
}
