//! A plugin's drawing is reused between the frames it asked for while only
//! the pointer moves, and drawn anew for anything else.

use egui::epaint::Shape;
use egui::{Event, Pos2, RawInput, Rect, pos2, vec2};

use super::app_with;
use crate::app::App;
use crate::plugins::tick;

/// Draws a bar as wide as the number of times its draw function ran, and
/// asks for its next frame in half a second.
const COUNTING: &str = r##"
    local runs = 0
    spotifast.overlay(function(ui, painter)
      runs = runs + 1
      painter:rect(0, 0, runs, 7, "#ff00ff")
      spotifast.request_repaint(0.5)
    end)
"##;

/// Runs one frame at `time` with `events` and answers how many times the
/// plugin has drawn, read off its bar.
fn runs_after(app: &mut App, ctx: &egui::Context, time: f64, events: Vec<Event>) -> u32 {
    bar_after(app, ctx, time, events).expect("the plugin's bar is drawn in every frame")
}

/// An app running `lua`, past the frames in which its plugins start.
fn started(lua: &str) -> (App, egui::Context) {
    let (mut app, ctx) = app_with(&[("plugin", lua)]);
    for frame in 0..20 {
        if bar_after(&mut app, &ctx, f64::from(frame) * 0.02, vec![]).is_some() {
            return (app, ctx);
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    panic!("the plugin never drew");
}

fn bar_after(app: &mut App, ctx: &egui::Context, time: f64, events: Vec<Event>) -> Option<u32> {
    let mut output = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    tick(app);
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            Shape::Rect(rect)
                if rect.fill == egui::Color32::from_rgb(255, 0, 255)
                    && rect.rect.height() == 7.0 =>
            {
                Some(rect.rect.width().round() as u32)
            }
            _ => None,
        })
}

fn moved(x: f32) -> Vec<Event> {
    vec![Event::PointerMoved(pos2(x, 300.0))]
}

#[test]
fn pointer_moves_reuse_the_drawing_until_the_plugin_is_due() {
    let (mut app, ctx) = started(COUNTING);
    let first = runs_after(&mut app, &ctx, 1.0, vec![]);
    assert_eq!(
        runs_after(&mut app, &ctx, 1.2, vec![]),
        first,
        "nothing moved"
    );
    assert_eq!(
        runs_after(&mut app, &ctx, 1.21, moved(100.0)),
        first + 1,
        "the pointer moved over it after a while"
    );
    assert_eq!(
        runs_after(&mut app, &ctx, 1.22, moved(110.0)),
        first + 1,
        "the pointer moved again at once"
    );
    assert_eq!(
        runs_after(&mut app, &ctx, 1.8, vec![]),
        first + 2,
        "the frame it asked for came"
    );
}

#[test]
fn a_new_window_draws_anew_instead_of_reusing_the_drawing_of_the_old_one() {
    let (mut app, ctx) = started(COUNTING);
    let first = runs_after(&mut app, &ctx, 5.0, vec![]);
    let again = runs_after(&mut app, &ctx, 5.01, moved(100.0));
    assert_eq!(first, again, "the drawing is held in the same window");
    // A new window has a context of its own and a clock that starts over.
    let fresh = egui::Context::default();
    app.attach(&fresh);
    // A context's first frames may draw nothing yet while fonts are made.
    let after = (0..10)
        .find_map(|frame| {
            bar_after(
                &mut app,
                &fresh,
                0.5 + f64::from(frame) * 0.02,
                moved(100.0),
            )
        })
        .expect("the plugin draws in the new window");
    assert!(after > again, "the new window draws: {again} then {after}");
}

#[test]
fn a_button_or_wheel_draws_anew_at_once() {
    let (mut app, ctx) = started(COUNTING);
    let first = runs_after(&mut app, &ctx, 1.0, moved(100.0));
    let press = Event::PointerButton {
        pos: pos2(100.0, 300.0),
        button: egui::PointerButton::Middle,
        pressed: true,
        modifiers: Default::default(),
    };
    assert_eq!(runs_after(&mut app, &ctx, 1.01, vec![press]), first + 1);
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -1.0),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    assert!(runs_after(&mut app, &ctx, 1.02, vec![wheel]) > first + 1);
}

#[test]
fn a_drawing_with_a_widget_is_never_reused() {
    let lua = r##"
        local runs = 0
        spotifast.overlay(function(ui, painter)
          runs = runs + 1
          painter:rect(0, 0, runs, 7, "#ff00ff")
          ui:label("live")
          spotifast.request_repaint(0.5)
        end)
    "##;
    let (mut app, ctx) = started(lua);
    let first = runs_after(&mut app, &ctx, 1.0, vec![]);
    assert_eq!(runs_after(&mut app, &ctx, 1.1, vec![]), first + 1);
}

#[test]
fn a_plugin_that_asked_for_no_frame_draws_in_every_frame() {
    let lua = r##"
        local runs = 0
        spotifast.overlay(function(ui, painter)
          runs = runs + 1
          painter:rect(0, 0, runs, 7, "#ff00ff")
        end)
    "##;
    let (mut app, ctx) = started(lua);
    let first = runs_after(&mut app, &ctx, 1.0, vec![]);
    assert_eq!(runs_after(&mut app, &ctx, 1.01, vec![]), first + 1);
}

#[test]
fn a_draw_that_asked_for_no_frame_is_not_held_by_another_s_request() {
    let lua = r##"
        local runs = 0
        spotifast.overlay(function(ui, painter)
          runs = runs + 1
          painter:rect(0, 0, runs, 7, "#ff00ff")
        end)
        spotifast.slot.wrap("playbar", function() spotifast.request_repaint(0.5) end)
    "##;
    let (mut app, ctx) = started(lua);
    let first = runs_after(&mut app, &ctx, 1.0, vec![]);
    assert_eq!(runs_after(&mut app, &ctx, 1.01, vec![]), first + 1);
}
