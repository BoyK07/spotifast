use std::path::PathBuf;

use super::{frame, frames, temp_root, toasted, write_plugin};
use crate::app::{App, AppOptions};
use crate::model::{Action, Page};
use crate::paths::AppDirs;
use crate::plugins::{PluginHost, mini_height, page_exists, save_storage, tick};
use crate::settings::{SessionState, Settings};

fn dirs_for(root: &std::path::Path) -> AppDirs {
    AppDirs {
        config: root.join("config"),
        state: root.join("state"),
        cache: root.join("cache"),
    }
}

fn start(root: &std::path::Path, settings: Settings) -> (App, egui::Context) {
    let mut app = App::new(
        &crate::backend::Waker::default(),
        dirs_for(root),
        settings,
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

fn root_with(plugins: &[(&str, &str)]) -> PathBuf {
    let root = temp_root();
    for (id, lua) in plugins {
        write_plugin(&root.join("config").join("plugins"), id, lua);
    }
    root
}

fn mini_settings() -> Settings {
    Settings {
        winamp_window: true,
        ..Settings::default()
    }
}

/// What happens at exit.
fn persist(app: &mut App) {
    app.offline = false;
    save_storage(app);
    app.files.flush(fastframe_file::FLUSH_TIMEOUT);
}

/// What the running app does by itself: the tick writes the state once it
/// stopped changing.
fn settle(app: &mut App) {
    app.offline = false;
    std::thread::sleep(std::time::Duration::from_millis(1100));
    tick(app);
    app.files.flush(fastframe_file::FLUSH_TIMEOUT);
}

const PAGE_PLUGIN: &str = r##"
    spotifast.page.set("Lyrics page", function(ui)
      ui:label("page body")
      spotifast.toast("page-drawn")
    end)
"##;

#[test]
fn plugin_page_opens_from_the_plugin_and_renders_in_the_central_panel() {
    let lua = format!(
        "{PAGE_PLUGIN}\nspotifast.on(\"track_changed\", function() spotifast.page.open() end)"
    );
    let root = root_with(&[("pg", &lua)]);
    let (mut app, ctx) = start(&root, Settings::default());
    frames(&mut app, &ctx, 4);
    assert_eq!(app.page(), &Page::Plugin("pg".into()));
    assert!(toasted(&app, "page-drawn"));
    assert_eq!(
        app.plugins.page_entries(),
        vec![("pg".to_owned(), "Lyrics page".to_owned())]
    );
}

#[test]
fn plugin_page_takes_part_in_back_and_forward() {
    let root = root_with(&[("pg", PAGE_PLUGIN)]);
    let (mut app, ctx) = start(&root, Settings::default());
    app.apply(Action::Open(Page::Plugin("pg".into())), &ctx);
    app.apply(Action::Open(Page::LikedSongs), &ctx);
    app.apply(Action::Back, &ctx);
    assert_eq!(app.page(), &Page::Plugin("pg".into()));
    app.apply(Action::Forward, &ctx);
    assert_eq!(app.page(), &Page::LikedSongs);
}

#[test]
fn plugin_page_survives_the_page_codec_and_is_not_confused_with_others() {
    assert_eq!(Page::Plugin("lyrics".into()).encode(), "plugin:lyrics");
    assert_eq!(
        Page::decode("plugin:lyrics"),
        Some(Page::Plugin("lyrics".into()))
    );
    assert_eq!(Page::decode("plugin:"), None);
}

#[test]
fn saved_plugin_page_is_restored_when_the_plugin_still_has_it() {
    let root = root_with(&[("pg", PAGE_PLUGIN)]);
    SessionState {
        last_page: Some("plugin:pg".into()),
        ..SessionState::default()
    }
    .save(&dirs_for(&root).session_file());
    let (app, _ctx) = start(&root, Settings::default());
    assert_eq!(app.page(), &Page::Plugin("pg".into()));
}

#[test]
fn saved_plugin_page_of_a_removed_or_disabled_plugin_falls_back_to_home() {
    let root = root_with(&[("noop", "-- no page")]);
    for saved in ["plugin:ghost", "plugin:noop"] {
        SessionState {
            last_page: Some(saved.into()),
            ..SessionState::default()
        }
        .save(&dirs_for(&root).session_file());
        let (app, _ctx) = start(&root, Settings::default());
        assert_eq!(app.page(), &Page::Home, "{saved}");
        assert!(!page_exists(&app.plugins, &Page::Plugin(saved.into())));
    }
}

#[test]
fn plugin_page_that_disappears_while_in_history_sends_the_person_home() {
    let root = root_with(&[("pg", PAGE_PLUGIN)]);
    let (mut app, ctx) = start(&root, Settings::default());
    app.apply(Action::Open(Page::Plugin("pg".into())), &ctx);
    frames(&mut app, &ctx, 2);
    assert_eq!(app.page(), &Page::Plugin("pg".into()));
    std::fs::remove_dir_all(root.join("config").join("plugins").join("pg")).expect("remove");
    app.plugins.reload("pg");
    frames(&mut app, &ctx, 3);
    assert_eq!(app.page(), &Page::Home);
}

#[test]
fn page_without_a_registered_draw_function_cannot_be_opened() {
    let root = root_with(&[("empty", "spotifast.page.open()")]);
    let (app, _ctx) = start(&root, Settings::default());
    assert!(super::failure(&app, "empty").is_some());
}

const MINI_PLUGIN: &str = r##"
    spotifast.mini.set(60, function(ui, painter, info)
      ui:button("mini-label")
      spotifast.toast("mini-drawn")
    end)
"##;

fn label_top(ctx: &egui::Context, app: &mut App, label: &str) -> Option<f64> {
    ctx.enable_accesskit();
    // The tree is sent in full once and as changes afterwards.
    let mut top = None;
    for _ in 0..2 {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 1200.0),
                )),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        let found = output.platform_output.accesskit_update.and_then(|tree| {
            tree.nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .and_then(|(_, node)| node.bounds().map(|bounds| bounds.y0))
        });
        top = top.or(found);
    }
    top
}

#[test]
fn mini_window_renders_in_the_mini_player_and_stacks_below_the_skin_windows() {
    let lua = format!("{MINI_PLUGIN}\nspotifast.mini.open()");
    let root = root_with(&[("mini", &lua)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 3);
    assert!(toasted(&app, "mini-drawn"));
    assert_eq!(mini_height(&app), 60);
    let plain = label_top(&ctx, &mut app, "mini-label").expect("mini window label");
    // The main player is 116 skin pixels tall; the window starts under it.
    assert!(plain >= 116.0, "mini window at {plain}");

    app.settings.eq_open = true;
    let with_equalizer = label_top(&ctx, &mut app, "mini-label").expect("mini window label");
    assert!(
        with_equalizer >= plain + 116.0,
        "the equalizer sits above the plugin window: {plain} -> {with_equalizer}"
    );
}

#[test]
fn mini_window_height_is_part_of_the_mini_players_first_window_size() {
    let root = root_with(&[("mini", MINI_PLUGIN)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 3);
    let unit = crate::winamp::WinampState::scale(&app.settings, 1.0, &app.winamp.skin);
    assert_eq!(crate::plugins::mini_first_height(&app), (60 * unit) as f32);
}

#[test]
fn mini_window_a_plugin_registers_is_open_in_the_mini_player_without_an_open_call() {
    let root = root_with(&[("mini", MINI_PLUGIN)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 3);
    assert!(toasted(&app, "mini-drawn"));
    assert_eq!(mini_height(&app), 60);
    assert!(label_top(&ctx, &mut app, "mini-label").is_some());
}

#[test]
fn mini_window_is_not_drawn_in_the_big_window_or_while_closed() {
    let lua = format!("{MINI_PLUGIN}\nspotifast.mini.open()");
    let root = root_with(&[("mini", &lua)]);
    let (mut app, ctx) = start(&root, Settings::default());
    frames(&mut app, &ctx, 3);
    assert!(!toasted(&app, "mini-drawn"), "big window has no mini stack");

    let lua = format!("{MINI_PLUGIN}\nspotifast.mini.close()");
    let root = root_with(&[("closed", &lua)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 3);
    assert!(!toasted(&app, "mini-drawn"));
    assert_eq!(mini_height(&app), 0);
}

#[test]
fn mini_window_toggle_is_kept_in_plugins_json_across_restarts() {
    let lua = format!(
        "{MINI_PLUGIN}\nspotifast.on(\"track_changed\", function() spotifast.mini.toggle() end)"
    );
    let root = root_with(&[("mini", &lua)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 4);
    assert_eq!(mini_height(&app), 0, "the plugin toggled its window closed");
    settle(&mut app);
    let text = std::fs::read_to_string(dirs_for(&root).config.join("plugins.json"))
        .expect("plugins.json written");
    assert!(text.contains("mini_open"), "{text}");

    let restarted = PluginHost::load(&dirs_for(&root));
    assert!(restarted.mini_windows().is_empty());
}

#[test]
fn mini_window_closed_by_the_plugin_stays_closed_after_a_restart() {
    let lua = format!("{MINI_PLUGIN}\nspotifast.mini.open()\nspotifast.mini.close()");
    let root = root_with(&[("mini", &lua)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 2);
    persist(&mut app);
    let restarted = PluginHost::load(&dirs_for(&root));
    assert!(restarted.mini_windows().is_empty());
}

#[test]
fn mini_window_failing_while_drawing_disables_that_plugin_only() {
    let lua = r##"
        spotifast.mini.set(40, function() error("boom") end)
        spotifast.mini.open()
    "##;
    let root = root_with(&[("bad", lua), ("good", PAGE_PLUGIN)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 3);
    assert!(super::failure(&app, "bad").is_some_and(|error| error.contains("boom")));
    assert_eq!(super::failure(&app, "good"), None);
    assert_eq!(mini_height(&app), 0);
}

#[test]
fn mini_window_height_is_clamped_and_must_be_a_number() {
    let lua = r##"
        spotifast.mini.set(100000, function() end)
        spotifast.mini.open()
    "##;
    let root = root_with(&[
        ("tall", lua),
        ("nan", "spotifast.mini.set(0/0, function() end)"),
    ]);
    let (app, _ctx) = start(&root, mini_settings());
    assert_eq!(mini_height(&app), super::super::windows::MINI_MAX_HEIGHT);
    assert!(super::failure(&app, "nan").is_some());
}

#[test]
fn opening_the_plugin_panel_leaves_queue_state_alone_until_the_tick_applies_it() {
    let lua = r##"
        spotifast.panel.set("P", function(ui)
          ui:label("x")
          spotifast.toast("panel-drawn")
        end)
        spotifast.panel.open()
    "##;
    let root = root_with(&[("slot", lua)]);
    let (mut app, ctx) = start(&root, Settings::default());
    app.show_queue_panel = true;
    app.show_lyrics_panel = false;

    // One frame without the tick: drawing must not change the app's panels.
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
    assert!(app.show_queue_panel, "the draw pass left the queue open");
    assert!(
        !toasted(&app, "panel-drawn"),
        "the panel waits for the tick"
    );

    tick(&mut app);
    assert!(!app.show_queue_panel, "the tick closed it");
    frame(&mut app, &ctx);
    frame(&mut app, &ctx);
    assert!(toasted(&app, "panel-drawn"));
    assert!(app.plugins.panel_open());
}

#[test]
fn plugin_panel_width_survives_a_restart_in_plugins_json() {
    let lua = r##"spotifast.panel.set("P", function(ui) ui:label("x") end)"##;
    let root = root_with(&[("slot", lua)]);
    let (mut app, _ctx) = start(&root, Settings::default());
    assert_eq!(app.plugins.panel_width(), 0.0);
    app.plugins.set_panel_width(432.0);
    settle(&mut app);
    let text = std::fs::read_to_string(dirs_for(&root).config.join("plugins.json"))
        .expect("plugins.json written");
    assert!(text.contains("panel_width"), "{text}");

    let (restarted, _ctx) = start(&root, Settings::default());
    assert_eq!(restarted.plugins.panel_width(), 432.0);
}

#[test]
fn plugin_panel_width_is_not_rewritten_when_it_did_not_change() {
    let mut host = PluginHost::default();
    host.set_panel_width(400.0);
    assert!(host.take_unsaved_state().is_some());
    host.set_panel_width(400.2);
    assert!(host.take_unsaved_state().is_none());
}

#[test]
fn plugin_panel_width_reaches_plugins_json_at_exit_without_waiting() {
    let lua = r##"spotifast.panel.set("P", function(ui) ui:label("x") end)"##;
    let root = root_with(&[("slot", lua)]);
    let (mut app, _ctx) = start(&root, Settings::default());
    app.plugins.set_panel_width(401.0);
    persist(&mut app);
    assert_eq!(PluginHost::load(&dirs_for(&root)).panel_width(), 401.0);
}

#[test]
fn dragging_the_panel_edge_writes_plugins_json_once_the_drag_settles() {
    let mut host = PluginHost::default();
    let start = std::time::Instant::now();
    for step in 0..20 {
        host.set_panel_width(300.0 + step as f32 * 5.0);
        assert!(host.take_settled_state(start).is_none(), "step {step}");
    }
    assert!(
        host.take_settled_state(start + std::time::Duration::from_secs(2))
            .is_some()
    );
}

#[test]
fn closing_a_plugin_window_does_not_forget_a_disabled_plugin_s_open_window() {
    let lua = format!(
        "{MINI_PLUGIN}
spotifast.mini.open()"
    );
    let root = root_with(&[("a", &lua), ("b", &lua)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 2);
    app.plugins.set_enabled("b", false);
    settle(&mut app);
    // Only "a" changes its window now; "b" stays disabled with its choice.
    app.plugins.set_enabled("a", false);
    app.plugins.set_enabled("a", true);
    frames(&mut app, &ctx, 2);
    settle(&mut app);
    let restarted = PluginHost::load(&dirs_for(&root));
    assert_eq!(restarted.mini_windows(), vec![("a".to_owned(), 60)]);
    let mut reenabled = restarted;
    reenabled.set_enabled("b", true);
    assert_eq!(reenabled.mini_windows().len(), 2);
}

#[test]
fn history_skips_plugin_pages_that_are_gone() {
    let root = root_with(&[("pg", PAGE_PLUGIN)]);
    let (mut app, ctx) = start(&root, Settings::default());
    app.apply(Action::Open(Page::Plugin("pg".into())), &ctx);
    app.apply(Action::Open(Page::LikedSongs), &ctx);
    app.apply(Action::Back, &ctx);
    assert_eq!(app.page(), &Page::Plugin("pg".into()));
    std::fs::remove_dir_all(root.join("config").join("plugins").join("pg")).expect("remove");
    app.plugins.reload("pg");
    frames(&mut app, &ctx, 3);
    assert_eq!(app.page(), &Page::Home);
    app.apply(Action::Forward, &ctx);
    assert_eq!(app.page(), &Page::LikedSongs);
    app.apply(Action::Back, &ctx);
    assert_eq!(app.page(), &Page::Home);
    app.apply(Action::Back, &ctx);
    assert_eq!(app.page(), &Page::Home, "no dead entry left to land on");
}
