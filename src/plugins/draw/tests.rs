use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::value::{color, image_allowed};

use crate::app::{App, AppOptions};
use crate::model::Action;
use crate::paths::AppDirs;
use crate::plugins::{Status, tick};
use crate::settings::Settings;

mod windows;

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "spotifast-draw-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn write_plugin(plugins: &Path, id: &str, lua: &str) {
    let dir = plugins.join(id);
    std::fs::create_dir_all(&dir).expect("create plugin dir");
    let manifest = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi_version = 1\nentry = \"main.lua\"\n"
    );
    std::fs::write(dir.join("plugin.toml"), manifest).expect("write manifest");
    std::fs::write(dir.join("main.lua"), lua).expect("write entry");
}

fn app_with(plugins: &[(&str, &str)]) -> (App, egui::Context) {
    let root = temp_root();
    let config = root.join("config");
    for (id, lua) in plugins {
        write_plugin(&config.join("plugins"), id, lua);
    }
    let mut app = App::new(
        &crate::backend::Waker::default(),
        AppDirs {
            config,
            state: root.join("state"),
            cache: root.join("cache"),
        },
        Settings::default(),
        AppOptions {
            media_controls: false,
            restore_sign_in: false,
            tray: false,
            autostart: false,
        },
    );
    let ctx = egui::Context::default();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    (app, ctx)
}

fn frame(app: &mut App, ctx: &egui::Context) {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    tick(app);
    // Spaced past the tick pacing so every frame reaches the plugins.
    std::thread::sleep(std::time::Duration::from_millis(120));
}

fn frames(app: &mut App, ctx: &egui::Context, count: usize) {
    for _ in 0..count {
        frame(app, ctx);
    }
}

fn toasted(app: &App, text: &str) -> bool {
    app.toasts.iter().any(|toast| toast.message == text)
}

fn failure(app: &App, id: &str) -> Option<String> {
    app.plugins.plugins().find_map(|info| match &info.status {
        Status::Failed(error) if info.id == id => Some(error.clone()),
        _ => None,
    })
}

const EVERYTHING: &str = r##"
local state = { on = false, volume = 30, text = "" }
local seen = {}
local function once(name)
  if not seen[name] then seen[name] = true; spotifast.toast(name) end
end

spotifast.overlay(function(ui, painter, info)
  if info.pointer then once("overlay-pointer") end
  painter:rect(10, 10, 80, 40, "#ff000080", 6)
  painter:rect_stroke(10, 10, 80, 40, {255, 255, 255}, 2, 6)
  painter:circle(120, 30, 12, "#00ff00")
  painter:circle_stroke(120, 30, 14, "#ffffff", 1)
  painter:line(0, 0, 200, 80, "#0000ff", 2)
  painter:gradient(0, 90, 100, 30, "#000000", "#ffffff")
  local w, h = painter:text(10, 130, "Overlay", { size = 18, align = "left", bold = true })
  assert(w > 0 and h > 0)
  assert(painter:text_size("abc", 12) > 0)
  painter:clip(0, 0, 50, 50, function() painter:rect(0, 0, 500, 500, "#ffffff40") end)
  painter:opacity(0.5, function() painter:circle(300, 300, 20, "#ffffff") end)
  local art = spotifast.now_playing()
  if art and art.art_url then painter:image(art.art_url, 200, 100, 64, 64, { radius = 8 }) end
  once("overlay")
end)

spotifast.panel.set("Fixture", function(ui, painter, info)
  assert(info.width > 0)
  ui:label("Hello", { size = 15, color = "#ffcc00" })
  if ui:button("Press") then once("pressed") end
  state.on = ui:toggle("Toggle", state.on)
  state.volume = ui:slider(state.volume, 0, 100, { label = "Volume" })
  state.text = ui:text_input(state.text, { hint = "type", id = "t" })
  ui:space(4)
  ui:separator()
  ui:horizontal(function(row, p)
    row:label("a")
    row:button("b")
    p:rect(0, 0, 4, 4, "#ffffff")
  end)
  ui:scroll(function(list)
    for i = 1, 20 do list:label("row " .. i) end
  end)
  local x, y, w, h = ui:allocate(100, 20)
  painter:rect(x, y, w, h, "#333333")
  local hovered, clicked, down = ui:hit(x, y, w, h)
  assert(hovered ~= nil and clicked ~= nil and down ~= nil)
  local width, height = ui:size()
  assert(width > 0 and height ~= nil)
  ui:pointer()
  once("panel")
end)
spotifast.panel.open()
"##;

#[test]
fn fixture_plugin_draws_overlay_and_panel_in_a_headless_frame_without_panic() {
    let (mut app, ctx) = app_with(&[("everything", EVERYTHING)]);
    frames(&mut app, &ctx, 4);
    assert_eq!(failure(&app, "everything"), None);
    assert!(app.plugins.panel_open());
    assert_eq!(app.plugins.panel_title().as_deref(), Some("Fixture"));
    assert!(toasted(&app, "overlay"), "overlay callback ran");
    assert!(toasted(&app, "panel"), "panel callback ran");
}

#[test]
fn ui_and_painter_are_only_valid_while_the_draw_callback_runs() {
    let lua = r##"
        local kept
        spotifast.overlay(function(ui, painter)
          if kept then
            local ok_ui = pcall(function() kept.ui:label("late") end)
            local ok_painter = pcall(function() kept.painter:rect(0, 0, 1, 1, "#ffffff") end)
            spotifast.toast("late ui " .. tostring(ok_ui) .. " painter " .. tostring(ok_painter))
          else
            kept = { ui = ui, painter = painter }
          end
        end)
    "##;
    let (mut app, ctx) = app_with(&[("keeper", lua)]);
    frames(&mut app, &ctx, 4);
    assert_eq!(failure(&app, "keeper"), None);
    assert!(
        toasted(&app, "late ui false painter false"),
        "kept handles must not reach egui after the call"
    );
}

#[test]
fn plugin_failing_while_drawing_is_disabled_and_the_others_keep_drawing() {
    let broken = r##"spotifast.overlay(function(ui, painter) error("boom") end)"##;
    let bad_colour =
        r##"spotifast.overlay(function(ui, painter) painter:rect(0, 0, 1, 1, "red") end)"##;
    let bad_number =
        r##"spotifast.overlay(function(ui, painter) painter:rect(0, 0, 1 / 0, 1, "#ffffff") end)"##;
    let good = r##"spotifast.overlay(function(ui, painter) painter:rect(0, 0, 4, 4, "#ffffff"); spotifast.toast("good drew") end)"##;
    let (mut app, ctx) = app_with(&[
        ("broken", broken),
        ("colour", bad_colour),
        ("number", bad_number),
        ("good", good),
    ]);
    frames(&mut app, &ctx, 3);
    assert!(failure(&app, "broken").is_some_and(|error| error.contains("boom")));
    assert!(failure(&app, "colour").is_some_and(|error| error.contains("colour")));
    assert!(failure(&app, "number").is_some());
    assert_eq!(failure(&app, "good"), None);
    assert!(toasted(&app, "good drew"));
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.contains("broken disabled")),
        "the person is told which plugin stopped"
    );
}

#[test]
fn drawing_endlessly_is_stopped_by_the_budget_not_the_app() {
    let lua = r##"spotifast.overlay(function(ui, painter) while true do end end)"##;
    let (mut app, ctx) = app_with(&[("spin", lua)]);
    frames(&mut app, &ctx, 2);
    assert!(failure(&app, "spin").is_some_and(|error| error.contains("budget")));
}

#[test]
fn drawing_more_than_the_call_allowance_is_refused() {
    let lua = r##"spotifast.overlay(function(ui, painter)
        for i = 1, 20000 do painter:rect(0, 0, 1, 1, "#ffffff") end
    end)"##;
    let (mut app, ctx) = app_with(&[("flood", lua)]);
    frames(&mut app, &ctx, 2);
    assert!(failure(&app, "flood").is_some_and(|error| error.contains("too many")));
}

#[test]
fn panel_open_takes_the_slot_of_queue_lyrics_and_activity() {
    let lua = r##"
        spotifast.panel.set("P", function(ui) ui:label("x") end)
        spotifast.on("track_changed", function() spotifast.panel.open() end)
    "##;
    let (mut app, ctx) = app_with(&[("slot", lua)]);
    app.show_queue_panel = true;
    frames(&mut app, &ctx, 4);
    assert!(app.plugins.panel_open(), "the plugin opened its panel");
    assert!(
        !app.show_queue_panel && !app.show_lyrics_panel && !app.show_friends_panel,
        "the others yield to the plugin panel"
    );
}

#[test]
fn opening_queue_lyrics_or_activity_closes_the_plugin_panel() {
    let lua = r##"
        spotifast.panel.set("P", function(ui) ui:label("x") end)
        spotifast.panel.open()
    "##;
    for action in [
        Action::ToggleQueuePanel,
        Action::ToggleLyricsPanel,
        Action::ToggleFriendsPanel,
    ] {
        let (mut app, ctx) = app_with(&[("slot", lua)]);
        frames(&mut app, &ctx, 2);
        assert!(app.plugins.panel_open());
        app.actions.push(action);
        frames(&mut app, &ctx, 2);
        assert!(!app.plugins.panel_open(), "the other panel took the slot");
    }
}

#[test]
fn panel_without_a_registered_draw_function_cannot_be_opened() {
    let (mut app, ctx) = app_with(&[("empty", "spotifast.panel.open()")]);
    frames(&mut app, &ctx, 1);
    assert!(failure(&app, "empty").is_some_and(|error| error.contains("register one first")));
}

#[test]
fn panel_toggle_and_close_follow_the_plugin_s_own_state() {
    let lua = r##"
        spotifast.panel.set("P", function(ui) ui:label("x") end)
        assert(not spotifast.panel.is_open())
        spotifast.panel.toggle()
        assert(spotifast.panel.is_open())
        spotifast.panel.toggle()
        assert(not spotifast.panel.is_open())
        spotifast.panel.open()
        spotifast.panel.close()
        assert(not spotifast.panel.is_open())
        spotifast.panel.toggle()
    "##;
    let (mut app, ctx) = app_with(&[("flip", lua)]);
    frames(&mut app, &ctx, 2);
    assert_eq!(failure(&app, "flip"), None);
    assert!(app.plugins.panel_open());
}

#[test]
fn overlay_layer_sits_above_the_content_and_below_toasts() {
    let lua =
        r##"spotifast.overlay(function(ui, painter) painter:rect(0, 0, 9, 9, "#ffffff") end)"##;
    let (mut app, ctx) = app_with(&[("layer", lua)]);
    app.toast("on top");
    frames(&mut app, &ctx, 3);
    let order: Vec<egui::LayerId> = ctx.memory(|memory| memory.layer_ids().collect());
    let overlay = order
        .iter()
        .position(|layer| layer.id == egui::Id::new(("plugin-overlay", "layer")));
    let toasts = order
        .iter()
        .position(|layer| layer.id == egui::Id::new("toasts"));
    let content = order
        .iter()
        .rposition(|layer| layer.order == egui::Order::Background);
    let (overlay, toasts) = (
        overlay.expect("overlay layer"),
        toasts.expect("toast layer"),
    );
    assert!(overlay < toasts, "toasts are drawn over the overlay");
    assert!(
        content.is_none_or(|content| content < overlay),
        "the overlay is drawn over the app's own content"
    );
}

fn allowed(url: &str) -> bool {
    image_allowed(url, None).is_some()
}

#[test]
fn only_spotify_artwork_and_the_current_cover_can_be_drawn() {
    assert!(allowed("https://i.scdn.co/image/abc"));
    assert!(allowed("https://image-cdn-ak.spotifycdn.com/image/abc"));
    assert!(allowed("https://mosaic.scdn.co/640/abc"));
    assert!(!allowed("https://evil.example/scdn.co"));
    assert!(!allowed("https://scdn.co.evil.example/a"));
    assert!(!allowed("https://notscdn.co/a"));
    assert!(!allowed("file:///c:/secret.png"));
    assert!(!allowed("local-art://c:/x.mp3"));
    assert_eq!(
        image_allowed("local-art://c:/x.mp3", Some("local-art://c:/x.mp3")).as_deref(),
        Some("local-art://c:/x.mp3")
    );
}

#[test]
fn image_urls_are_parsed_not_pattern_matched() {
    assert!(!allowed("http://i.scdn.co/a"));
    assert!(!allowed("https://user@i.scdn.co/a"));
    assert!(!allowed("https://user:pw@i.scdn.co/a"));
    assert!(!allowed("https://evil.example\\@i.scdn.co/a"));
    assert!(!allowed("https://evil.example\\.scdn.co/a"));
    assert!(!allowed("https://i.scdn.co\\@evil.example/a"));
    assert!(!allowed("https://evil.example#@i.scdn.co/a"));
    assert!(!allowed("https://evil.example?@i.scdn.co/a"));
    assert!(!allowed("https://i.scdn.co:8443/a"));
    assert!(!allowed("https://i.scdn.co\n.evil.example/a"));
    assert!(!allowed("https://i.scdn.co/a\u{7}"));
    assert!(!allowed("https://127.0.0.1/a"));
    assert!(!allowed("https://[::1]/a"));
    assert!(!allowed(""));
}

#[test]
fn image_hosts_compare_case_insensitively_and_without_a_trailing_dot() {
    assert_eq!(
        image_allowed("HTTPS://I.SCDN.CO./image/abc", None).as_deref(),
        Some("https://i.scdn.co./image/abc")
    );
    assert!(allowed("https://i.scdn.co:443/a"));
    assert!(!allowed("https://scdn.co.evil.example./a"));
}

#[test]
fn a_redirect_from_spotify_artwork_to_another_host_is_not_followed() {
    use crate::http::leaves_spotify_cdn;
    let url = |text: &str| reqwest::Url::parse(text).expect("url");
    let start = [url("https://i.scdn.co/a")];
    assert!(leaves_spotify_cdn(&start, &url("https://evil.example/a")));
    assert!(leaves_spotify_cdn(&start, &url("http://i.scdn.co/a")));
    assert!(leaves_spotify_cdn(&start, &url("https://u@i.scdn.co/a")));
    assert!(!leaves_spotify_cdn(
        &start,
        &url("https://mosaic.scdn.co/a")
    ));
    let elsewhere = [url("https://example.com/a")];
    assert!(!leaves_spotify_cdn(
        &elsewhere,
        &url("https://evil.example/a")
    ));
}

#[test]
fn drawing_an_image_from_another_host_fails_the_plugin() {
    let lua = r##"spotifast.overlay(function(ui, painter)
        painter:image("https://example.com/a.png", 0, 0, 10, 10)
    end)"##;
    let (mut app, ctx) = app_with(&[("fetch", lua)]);
    frames(&mut app, &ctx, 2);
    assert!(failure(&app, "fetch").is_some_and(|error| error.contains("Spotify artwork")));
}

#[test]
fn colours_accept_hex_and_component_tables_only() {
    let lua = mlua::Lua::new();
    let value = |source: &str| -> mlua::Result<egui::Color32> {
        let value: mlua::Value = lua.load(source).eval()?;
        color(&value)
    };
    assert_eq!(
        value("'#ff8000'").ok(),
        Some(egui::Color32::from_rgb(255, 128, 0))
    );
    assert_eq!(
        value("'#ff800000'").ok(),
        Some(egui::Color32::from_rgba_unmultiplied(255, 128, 0, 0))
    );
    assert_eq!(
        value("{10, 20, 30}").ok(),
        Some(egui::Color32::from_rgb(10, 20, 30))
    );
    assert!(value("'red'").is_err());
    assert!(value("'#12345'").is_err());
    assert!(value("'#éééé'").is_err());
    assert!(value("{1, 2}").is_err());
    assert!(value("5").is_err());
}

#[test]
fn deeply_nested_layouts_fail_the_plugin_and_the_host_survives() {
    let deep = r##"
        local function dive(ui)
          ui:horizontal(function(inner) dive(inner) end)
        end
        spotifast.panel.set("Deep", function(ui) dive(ui) end)
        spotifast.panel.open()
    "##;
    let fine = r##"spotifast.overlay(function() spotifast.toast("fine drew") end)"##;
    let (mut app, ctx) = app_with(&[("deep", deep), ("fine", fine)]);
    frames(&mut app, &ctx, 3);
    assert!(failure(&app, "deep").is_some_and(|error| error.contains("nested too deeply")));
    assert_eq!(failure(&app, "fine"), None);
    assert!(toasted(&app, "fine drew"));
}

#[test]
fn a_flood_of_nested_layouts_fails_the_plugin() {
    let wide = r##"
        spotifast.panel.set("Wide", function(ui)
          for _ = 1, 10001 do ui:horizontal(function() end) end
        end)
        spotifast.panel.open()
    "##;
    let (mut app, ctx) = app_with(&[("wide", wide)]);
    frames(&mut app, &ctx, 3);
    let error = failure(&app, "wide");
    assert!(
        error
            .as_deref()
            .is_some_and(|error| error.contains("too many draw calls") || error.contains("budget")),
        "{error:?}"
    );
}

#[test]
fn overlay_is_skipped_while_a_dialog_is_open_and_never_takes_input() {
    let lua = r##"spotifast.overlay(function(ui, painter)
        painter:rect(0, 0, 2000, 2000, "#ff000040")
        spotifast.toast("overlay drew")
    end)"##;
    let (mut app, ctx) = app_with(&[("cover", lua)]);
    app.dialog = Some(crate::model::Dialog::Shortcuts);
    frames(&mut app, &ctx, 3);
    assert!(!toasted(&app, "overlay drew"), "no overlay over a dialog");

    app.dialog = None;
    frames(&mut app, &ctx, 3);
    assert!(toasted(&app, "overlay drew"));
    let layer = ctx.layer_id_at(egui::pos2(500.0, 300.0));
    assert!(
        layer.is_none_or(|layer| layer.id != egui::Id::new(("plugin-overlay", "cover"))),
        "the overlay must not capture pointer input: {layer:?}"
    );
}
