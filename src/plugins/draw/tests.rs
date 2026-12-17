use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::Images;
use super::value::{color, image_allowed};

use crate::app::{App, AppOptions};
use crate::model::Action;
use crate::paths::AppDirs;
use crate::plugins::{Status, tick};
use crate::settings::Settings;

mod backdrop;
mod controls;
mod held;
mod pacing;
mod panel_cost;
mod shaped;
mod shipped;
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
    app_from(|folder| {
        for (id, lua) in plugins {
            write_plugin(folder, id, lua);
        }
    })
}

/// An app whose plugins folder `fill` filled before it started.
fn app_from(fill: impl FnOnce(&Path)) -> (App, egui::Context) {
    crate::plugins::runtime::lift_draw_deadline_for_tests();
    let root = temp_root();
    let config = root.join("config");
    fill(&config.join("plugins"));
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
    ctx.enable_accesskit();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    (app, ctx)
}

struct Shown {
    tree: Option<egui::accesskit::TreeUpdate>,
    shapes: Vec<egui::epaint::ClippedShape>,
    /// How soon egui wants the next frame.
    repaint: std::time::Duration,
}

fn run_frame(app: &mut App, ctx: &egui::Context, time: Option<f64>, minimized: bool) -> Shown {
    run_frame_sized(app, ctx, time, minimized, 1000.0)
}

fn run_frame_sized(
    app: &mut App,
    ctx: &egui::Context,
    time: Option<f64>,
    minimized: bool,
    width: f32,
) -> Shown {
    run_frame_rect(
        app,
        ctx,
        time,
        minimized,
        egui::vec2(width, 700.0),
        Vec::new(),
    )
}

fn run_frame_rect(
    app: &mut App,
    ctx: &egui::Context,
    time: Option<f64>,
    minimized: bool,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> Shown {
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            minimized: minimized.then_some(true),
            ..Default::default()
        },
    );
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time,
            viewports,
            events,
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    tick(app);
    // Spaced past the tick pacing so every frame reaches the plugins.
    std::thread::sleep(std::time::Duration::from_millis(120));
    Shown {
        tree: output.platform_output.accesskit_update,
        shapes: output.shapes,
        repaint: output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(std::time::Duration::MAX, |viewport| viewport.repaint_delay),
    }
}

fn frame(app: &mut App, ctx: &egui::Context) -> Shown {
    run_frame(app, ctx, None, false)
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
    assert!(
        failure(&app, "flood")
            .is_some_and(|error| { error.contains("too many") || error.contains("budget") })
    );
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
        .position(|layer| layer.id == egui::Id::unique(("plugin-overlay", "layer")));
    let toasts = order
        .iter()
        .position(|layer| layer.id == egui::Id::unique("toasts"));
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
        layer.is_none_or(|layer| layer.id != egui::Id::unique(("plugin-overlay", "cover"))),
        "the overlay must not capture pointer input: {layer:?}"
    );
}

const ALL_SLOTS: [&str; 4] = ["cover", "now_playing", "lyrics", "playbar"];

fn every_slot(mode: &str, slots: &[&str], wanted: &[&str], done: &str) -> String {
    let slots: Vec<String> = slots.iter().map(|name| format!("\"{name}\"")).collect();
    let wanted: Vec<String> = wanted.iter().map(|name| format!("\"{name}\"")).collect();
    let (args, body) = if mode == "wrap" {
        (
            "info",
            r##"return { x = 1, y = 2, scale = 0.98, opacity = 0.9 }"##,
        )
    } else {
        (
            "ui, painter, info",
            r##"painter:rect(0, 0, 4, 4, "#ffffff"); ui:label("plugin slot")"##,
        )
    };
    format!(
        r#"
        local wanted, seen, left = {{ {wanted} }}, {{}}, 0
        for _ in ipairs(wanted) do left = left + 1 end
        local function note(name)
          local known = false
          for _, want in ipairs(wanted) do if want == name then known = true end end
          if known and not seen[name] then
            seen[name] = true
            left = left - 1
            if left == 0 then spotifast.toast("{done}") end
          end
        end
        for _, slot in ipairs({{ {slots} }}) do
          spotifast.slot.{mode}(slot, function({args})
            assert(info.width and info.height and info.time)
            if info.part ~= "" then note(slot .. ":" .. info.part) else note(slot) end
            {body}
          end)
        end
        "#,
        wanted = wanted.join(", "),
        slots = slots.join(", ")
    )
}

fn track_title(app: &App) -> String {
    app.now_playing().expect("demo playback").title
}

#[test]
fn fixture_plugin_wraps_every_slot_while_the_built_in_drawing_stays() {
    let lua = every_slot(
        "wrap",
        &ALL_SLOTS,
        &["cover:player_bar", "now_playing", "lyrics:panel", "playbar"],
        "all wrapped",
    );
    let (mut app, ctx) = app_with(&[("wrapper", &lua)]);
    app.show_lyrics_panel = true;
    frames(&mut app, &ctx, 4);
    assert_eq!(failure(&app, "wrapper"), None);
    assert!(toasted(&app, "all wrapped"), "every slot's wrapper ran");
    let title = track_title(&app);
    let tree = frame(&mut app, &ctx).tree.expect("accessibility tree");
    assert!(shows(&tree, &title), "the player bar still draws {title}");
}

#[test]
fn fixture_plugin_replaces_every_slot_and_the_built_in_drawing_is_skipped() {
    // A replaced slot skips the slots drawn inside it, so each level is
    // replaced in its own app.
    let cases = [
        (
            every_slot(
                "replace",
                &ALL_SLOTS,
                &["lyrics:panel", "playbar"],
                "playbar",
            ),
            "playbar",
        ),
        (
            every_slot(
                "replace",
                &["cover", "lyrics"],
                &["cover:player_bar", "lyrics:panel"],
                "cover",
            ),
            "cover",
        ),
        (
            every_slot("replace", &["now_playing"], &["now_playing"], "now_playing"),
            "now_playing",
        ),
    ];
    for (lua, done) in &cases {
        let (mut app, ctx) = app_with(&[("replacer", lua)]);
        app.show_lyrics_panel = true;
        frames(&mut app, &ctx, 4);
        assert_eq!(failure(&app, "replacer"), None);
        assert!(toasted(&app, done), "{done}");
        let tree = frame(&mut app, &ctx).tree.expect("accessibility tree");
        assert!(
            shows(&tree, "plugin slot"),
            "the plugin's own drawing shows"
        );
    }
}

#[test]
fn fullscreen_lyrics_backdrop_contents_and_covers_can_be_wrapped_and_replaced() {
    let layouts = [
        (1000.0, ["lyrics:backdrop", "cover:fullscreen"]),
        (800.0, ["lyrics:fullscreen", "cover:heading"]),
    ];
    for mode in ["wrap", "replace"] {
        for (width, wanted) in layouts {
            let lua = every_slot(mode, &ALL_SLOTS, &wanted, "fullscreen done");
            let (mut app, ctx) = app_with(&[("fullscreen", &lua)]);
            app.lyrics_fullscreen = Some(false);
            for _ in 0..4 {
                run_frame_sized(&mut app, &ctx, None, false, width);
            }
            assert_eq!(failure(&app, "fullscreen"), None, "{mode} {width}");
            assert!(
                toasted(&app, "fullscreen done"),
                "{mode} {width}: {wanted:?}"
            );
        }
    }
}

#[test]
fn replacement_that_fails_falls_back_to_the_built_in_slot_and_leaves_nothing_behind() {
    let lua = r##"spotifast.slot.replace("playbar", function(ui, painter)
        painter:rect(0, 0, 300, 20, "#12ab34")
        error("boom")
    end)"##;
    let (mut app, ctx) = app_with(&[("flaky", lua)]);
    let title = track_title(&app);
    let first = frame(&mut app, &ctx);
    assert!(failure(&app, "flaky").is_some_and(|error| error.contains("boom")));
    let tree = first.tree.expect("accessibility tree");
    assert!(shows(&tree, &title), "the same frame falls back to the bar");
    let leftover = egui::Color32::from_rgb(0x12, 0xab, 0x34);
    assert!(
        !first.shapes.iter().any(|clipped| matches!(
            &clipped.shape,
            egui::Shape::Rect(rect) if rect.fill == leftover
        )),
        "half a replacement must not stay beneath the built-in drawing"
    );
}

#[test]
fn wrapper_returning_a_bad_number_fails_only_that_plugin_and_unknown_slots_are_refused() {
    let bad = r##"spotifast.slot.wrap("cover", function() return { scale = 1 / 0 } end)"##;
    let unknown = r##"spotifast.slot.wrap("sidebar", function() end)"##;
    let good = r##"spotifast.slot.wrap("cover", function() spotifast.toast("good wrapped") end)"##;
    let (mut app, ctx) = app_with(&[("bad", bad), ("unknown", unknown), ("good", good)]);
    frames(&mut app, &ctx, 3);
    assert!(failure(&app, "bad").is_some_and(|error| error.contains("finite")));
    assert!(failure(&app, "unknown").is_some_and(|error| error.contains("unknown slot")));
    assert_eq!(failure(&app, "good"), None);
    assert!(toasted(&app, "good wrapped"));
}

fn placed(region: egui::Rect, placement: super::Placement) -> egui::epaint::RectShape {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let open = super::hook::wrapped_for_test(ui, region, placement);
        ui.painter().rect_filled(
            egui::Rect::from_min_max(egui::pos2(40.0, 40.0), egui::pos2(60.0, 60.0)),
            0.0,
            egui::Color32::WHITE,
        );
        super::slot_end(ui, open);
    });
    output.textures_delta.clear();
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) if rect.fill.a() > 0 => Some(rect.clone()),
            _ => None,
        })
        .expect("the rect")
}

#[test]
fn wrapping_moves_scales_about_the_centre_and_fades_what_the_slot_drew() {
    let region = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
    let moved = placed(
        region,
        super::Placement {
            offset: egui::vec2(5.0, 20.0),
            scale: 1.0,
            opacity: 1.0,
        },
    );
    assert_eq!(moved.rect.min, egui::pos2(45.0, 60.0));
    let scaled = placed(
        region,
        super::Placement {
            offset: egui::Vec2::ZERO,
            scale: 2.0,
            opacity: 1.0,
        },
    );
    assert_eq!(scaled.rect.min, egui::pos2(30.0, 30.0));
    assert_eq!(scaled.rect.max, egui::pos2(70.0, 70.0));
    let faded = placed(
        region,
        super::Placement {
            offset: egui::Vec2::ZERO,
            scale: 1.0,
            opacity: 0.5,
        },
    );
    assert!(
        faded.fill.a() < 200,
        "faded to about half: {:?}",
        faded.fill
    );
}

#[test]
fn wrappers_stack_offsets_add_and_scales_and_opacities_multiply() {
    let one = super::Placement {
        offset: egui::vec2(1.0, 2.0),
        scale: 0.5,
        opacity: 0.5,
    };
    let two = super::Placement {
        offset: egui::vec2(3.0, 4.0),
        scale: 0.5,
        opacity: 0.5,
    };
    let both = one.then(two);
    assert_eq!(both.offset, egui::vec2(4.0, 6.0));
    assert_eq!((both.scale, both.opacity), (0.25, 0.25));
    assert!(super::Placement::IDENTITY.is_identity());
}

/// The longest wait that still counts as animating: one frame at 30 frames
/// a second, which egui 0.37 and later wait out in full rather than one
/// predicted frame less.
fn quiet() -> std::time::Duration {
    std::time::Duration::from_millis(34)
}

/// Frames at fixed times to follow `repaint` while it is still asking for
/// one: work finishing in the background (artwork, fonts) wakes egui at
/// moments that depend on how busy the machine is, and a plugin that stays
/// quiet must be judged once that has passed. A plugin that keeps repainting
/// never gets quiet in these frames.
fn until_quiet(
    app: &mut App,
    ctx: &egui::Context,
    mut repaint: std::time::Duration,
    minimized: bool,
) -> std::time::Duration {
    for step in 0..12 {
        if repaint > quiet() {
            break;
        }
        repaint = run_frame(app, ctx, Some(100.0 + f64::from(step)), minimized).repaint;
    }
    repaint
}

/// How long egui waits for the next frame after a few frames at fixed times.
fn settled_repaint(app: &mut App, ctx: &egui::Context, minimized: bool) -> std::time::Duration {
    let mut shown = run_frame(app, ctx, Some(1.0), minimized);
    for step in 2..9 {
        shown = run_frame(app, ctx, Some(f64::from(step)), minimized);
    }
    shown.repaint
}

/// [`settled_repaint`] for a plugin that must cost no repaints.
fn quiet_repaint(app: &mut App, ctx: &egui::Context, minimized: bool) -> std::time::Duration {
    let repaint = settled_repaint(app, ctx, minimized);
    until_quiet(app, ctx, repaint, minimized)
}

#[test]
fn static_overlay_and_panel_cost_no_repaints_but_an_animating_plugin_stays_within_30_fps() {
    let statics = r##"
        spotifast.overlay(function(ui, painter) painter:rect(0, 0, 9, 9, "#ffffff") end)
        spotifast.panel.set("Static", function(ui) ui:label("still") end)
        spotifast.panel.open()
    "##;
    let animating = r##"
        spotifast.overlay(function(ui, painter)
          painter:rect(0, 0, 9, 9, "#ffffff")
          spotifast.request_repaint()
        end)
    "##;
    let (mut baseline, ctx) = app_with(&[]);
    let idle = settled_repaint(&mut baseline, &ctx, false);
    assert!(idle > quiet(), "the bare app is idle: {idle:?}");
    let (mut still, ctx) = app_with(&[("still", statics)]);
    let still = quiet_repaint(&mut still, &ctx, false);
    assert!(
        still > quiet(),
        "static plugins cost no repaints: {still:?}"
    );
    let (mut moving, ctx) = app_with(&[("moving", animating)]);
    let moving = settled_repaint(&mut moving, &ctx, false);
    assert!(
        moving < idle && moving > std::time::Duration::ZERO,
        "{moving:?}"
    );
    assert!(moving <= quiet(), "no faster than ~30 fps: {moving:?}");
}

#[test]
fn no_repaint_loop_while_the_window_is_minimized() {
    let animating = r##"
        spotifast.overlay(function(ui, painter) spotifast.request_repaint() end)
        spotifast.slot.wrap("playbar", function() spotifast.request_repaint() end)
    "##;
    let (mut moving, ctx) = app_with(&[("moving", animating)]);
    let moving = quiet_repaint(&mut moving, &ctx, true);
    assert!(moving > quiet(), "{moving:?}");
}

/// Frames at fixed times; the first few ask for repaints whatever plugins
/// do, so the last one is what shows a plugin's effect.
fn run_frames_at(app: &mut App, ctx: &egui::Context, times: &[f64]) -> std::time::Duration {
    let mut repaint = std::time::Duration::MAX;
    for time in times {
        repaint = run_frame(app, ctx, Some(*time), false).repaint;
    }
    repaint
}

const WARM_UP: [f64; 4] = [0.5, 0.6, 0.7, 0.8];

#[test]
fn animation_repaints_only_while_it_moves_and_jumps_with_reduced_motion() {
    let lua = r##"
        local started = false
        spotifast.overlay(function(ui, painter)
          if not started then started = true; spotifast.anim.set("x", 0) end
          local x = spotifast.anim.to("x", 100, { duration = 0.5, ease = "linear" })
          assert(x >= 0)
        end)
    "##;

    let (mut app, ctx) = app_with(&[("tween", lua)]);
    let moving = run_frames_at(&mut app, &ctx, &WARM_UP);
    assert!(moving <= quiet(), "moving: {moving:?}");
    let end = run_frames_at(&mut app, &ctx, &[5.0, 6.0, 7.0, 8.0]);
    let end = until_quiet(&mut app, &ctx, end, false);
    assert!(
        end > quiet(),
        "a finished tween asks for nothing more: {end:?}"
    );

    let (mut reduced, ctx) = app_with(&[("tween", lua)]);
    run_frame(&mut reduced, &ctx, Some(0.5), false);
    crate::motion::apply(&ctx, true);
    let jump = run_frames_at(&mut reduced, &ctx, &WARM_UP);
    let jump = until_quiet(&mut reduced, &ctx, jump, false);
    assert!(
        jump > quiet(),
        "reduced motion shows the end at once: {jump:?}"
    );
}

#[test]
fn example_plugin_slides_the_cover_in_on_a_track_change_then_goes_quiet() {
    let lua = include_str!("../fixtures/slide-cover/main.lua");
    let (mut app, ctx) = app_with(&[("slide-cover", lua)]);
    let sliding = run_frames_at(&mut app, &ctx, &[1.0, 1.05, 1.1, 1.15, 1.2]);
    assert_eq!(failure(&app, "slide-cover"), None);
    assert!(sliding <= quiet(), "sliding in: {sliding:?}");
    let done = run_frames_at(&mut app, &ctx, &[3.0, 4.0, 5.0, 6.0, 7.0]);
    let done = until_quiet(&mut app, &ctx, done, false);
    assert!(done > quiet(), "done sliding: {done:?}");
}

#[test]
fn draw_callbacks_get_a_smaller_budget_than_event_handlers() {
    let spin = "for _ = 1, 300000 do end";
    let drawing = format!("spotifast.overlay(function() {spin} end)");
    let handling = format!(
        r##"spotifast.on("track_changed", function() {spin}; spotifast.toast("handled") end)"##
    );
    let (mut app, ctx) = app_with(&[("drawing", &drawing), ("handling", &handling)]);
    frames(&mut app, &ctx, 3);
    assert!(failure(&app, "drawing").is_some_and(|error| error.contains("budget")));
    assert_eq!(failure(&app, "handling"), None);
    assert!(
        toasted(&app, "handled"),
        "the same loop fits an event handler"
    );
}

#[test]
fn a_plugin_starts_only_a_few_new_images_per_frame_and_the_rest_wait_for_later_frames() {
    let mut images = Images::default();
    let admitted = |images: &mut Images, frame: u64| -> Vec<usize> {
        (0..40)
            .filter(|index| images.admit(frame, &format!("https://i.scdn.co/{index}")))
            .collect()
    };
    assert_eq!(admitted(&mut images, 1), vec![0, 1, 2, 3]);
    assert_eq!(admitted(&mut images, 2), vec![0, 1, 2, 3, 4, 5, 6, 7]);
    for frame in 3..12 {
        admitted(&mut images, frame);
    }
    let all = admitted(&mut images, 12);
    assert_eq!(
        all.len(),
        32,
        "never more than 32 different images per frame"
    );
}

#[test]
fn images_a_plugin_draws_over_time_are_remembered_in_a_rolling_window_never_refused() {
    let mut images = Images::default();
    for track in 0..1000_u64 {
        let url = format!("https://i.scdn.co/track-{track}");
        assert!(
            images.admit(track + 1, &url),
            "a new cover per frame is fine"
        );
    }
    let (old, recent) = ("https://i.scdn.co/track-0", "https://i.scdn.co/track-999");
    assert!(images.admit(2000, old), "an old image is just new again");
    assert!(images.admit(2001, recent));
}

#[test]
fn drawing_more_than_32_different_images_in_a_frame_skips_the_rest_without_failing_the_plugin() {
    let lua = r##"spotifast.overlay(function(ui, painter)
        for i = 1, 40 do painter:image("https://i.scdn.co/image/" .. i, 0, 0, 4, 4) end
        spotifast.toast("drew")
    end)"##;
    let (mut app, ctx) = app_with(&[("gallery", lua)]);
    frames(&mut app, &ctx, 3);
    assert_eq!(failure(&app, "gallery"), None);
    assert!(toasted(&app, "drew"));
}

fn shows(tree: &egui::accesskit::TreeUpdate, text: &str) -> bool {
    tree.nodes.iter().any(|(_, node)| {
        node.label().is_some_and(|label| label.contains(text))
            || node.value().is_some_and(|value| value.contains(text))
    })
}

#[test]
fn replacement_returning_false_leaves_that_part_to_the_app() {
    let lua = r##"spotifast.slot.replace("playbar", function(ui, painter)
        painter:rect(0, 0, 300, 20, "#12ab34")
        return false
    end)"##;
    let (mut app, ctx) = app_with(&[("declines", lua)]);
    let title = track_title(&app);
    let first = frame(&mut app, &ctx);
    assert_eq!(failure(&app, "declines"), None);
    let tree = first.tree.expect("accessibility tree");
    assert!(shows(&tree, &title), "the app drew the bar");
    let leftover = egui::Color32::from_rgb(0x12, 0xab, 0x34);
    assert!(!first.shapes.iter().any(|clipped| matches!(
        &clipped.shape,
        egui::Shape::Rect(rect) if rect.fill == leftover
    )));
}
