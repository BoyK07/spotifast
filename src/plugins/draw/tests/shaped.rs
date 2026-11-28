//! Shaped text, the cover wash and the lyrics page slot, drawn in headless
//! frames.

use super::{app_from, every_slot, failure, frames, run_frame_sized, toasted, write_plugin};

const SHAPED_TEXT: &str = r##"
local drawn = false
spotifast.panel.set("Shaped", function(ui, painter, info)
  painter:shadow(10, 10, 80, 80, { radius = 6, blur = 20, y = 9, color = "#00000045" })
  painter:wash(0, 0, info.width, info.height, { time = info.time, brightness = 0.6 })
  painter:fade(8, 28, info.height - 28, info.height - 8, function()
    painter:text(12, 40, "Sweeping", {
      size = 30, weight = "bold", color = "#ffffff80",
      sweep = { from = 20, to = 46, color = "#ffffffd9" },
      glow = { radius = 6, color = "#ffffff59" },
      scale = 1.05,
    })
    painter:text(12, 80, "Top down", {
      size = 30, weight = "semibold", color = "#ffffff59", origin_x = 0, origin_y = 0.5,
      sweep = { from = 10, to = 16, color = "#ffffffd9", vertical = true },
    })
    painter:text(12, 120, "Far away", { size = 30, weight = "medium", color = "#ffffff42", blur = 5 })
    painter:text(12, 160, "Plain", { size = 30, weight = "regular" })
  end)
  local bold = painter:text_size("Width", 30, "bold")
  local regular = painter:text_size("Width", 30, "regular")
  assert(bold > regular, "a heavier weight is wider")
  assert(painter:text_size("Width", 30, true) == bold, "true still means bold")
  assert(type(info.wheel) == "number", "the wheel is reported")
  if not drawn then
    drawn = true
    spotifast.toast("shaped")
  end
end)
spotifast.panel.open()
"##;

#[test]
fn text_can_be_swept_blurred_glowing_scaled_and_faded_and_the_cover_washed() {
    let (mut app, ctx) = app_from(|plugins| write_plugin(plugins, "shaped", SHAPED_TEXT));
    let mut meshes = 0;
    for _ in 0..4 {
        let shown = run_frame_sized(&mut app, &ctx, None, false, 1000.0);
        meshes = meshes.max(
            shown
                .shapes
                .iter()
                .filter(|clipped| matches!(clipped.shape, egui::Shape::Mesh(_)))
                .count(),
        );
    }
    assert_eq!(failure(&app, "shaped"), None);
    assert!(toasted(&app, "shaped"));
    assert!(meshes >= 5, "shaped text is drawn as meshes: {meshes}");
}

#[test]
fn a_text_weight_that_does_not_exist_fails_the_plugin() {
    let lua = r##"spotifast.panel.set("Bad", function(ui, painter)
        painter:text(0, 0, "x", { weight = "black" })
    end)
    spotifast.panel.open()"##;
    let (mut app, ctx) = app_from(|plugins| write_plugin(plugins, "bad", lua));
    frames(&mut app, &ctx, 3);
    assert!(failure(&app, "bad").is_some_and(|error| error.contains("weight")));
}

#[test]
fn replacing_the_lyrics_page_takes_over_wide_full_screen_lyrics_only() {
    for (width, taken) in [(1000.0, true), (800.0, false)] {
        let lua = every_slot(
            "replace",
            &["lyrics_page"],
            &["lyrics_page:fullscreen"],
            "page done",
        );
        let (mut app, ctx) = app_from(|plugins| write_plugin(plugins, "page", &lua));
        app.lyrics_fullscreen = Some(false);
        for _ in 0..4 {
            run_frame_sized(&mut app, &ctx, None, false, width);
        }
        assert_eq!(failure(&app, "page"), None, "{width}");
        assert_eq!(toasted(&app, "page done"), taken, "{width}");
    }
}
