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

const PIP_PLUGIN: &str = r##"
    spotifast.pip.set({ width = 400, height = 200 }, function(ui, painter, info)
      ui:label("pip-label")
      spotifast.toast(info.hovered and "pip-hover" or "pip-drawn")
    end)
"##;

fn pip_owner(app: &App) -> Option<String> {
    app.plugins.pip_open().map(|(plugin, _)| plugin)
}

/// One pass of the window logic that only syncs the window kind; returns
/// the viewport commands it sent.
fn sync_commands(app: &mut App, ctx: &egui::Context) -> Vec<egui::ViewportCommand> {
    sync_with(app, ctx, egui::ViewportInfo::default())
}

fn sync_with(
    app: &mut App,
    ctx: &egui::Context,
    info: egui::ViewportInfo,
) -> Vec<egui::ViewportCommand> {
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(egui::ViewportId::ROOT, info);
    let mut output = ctx.run_ui(
        egui::RawInput {
            viewports,
            ..Default::default()
        },
        |ui| crate::plugins::pip_sync(app, ui.ctx()),
    );
    output.textures_delta.clear();
    output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|viewport| viewport.commands.clone())
        .unwrap_or_default()
}

fn root_viewport() -> egui::ViewportIdMap<egui::ViewportInfo> {
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo::default());
    viewports
}

/// A frame of the picture-in-picture window with `events` as input; returns
/// the viewport commands it sent.
fn pip_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<egui::ViewportCommand> {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            events,
            viewports: root_viewport(),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    tick(app);
    // Spaced past the tick pacing so every frame reaches the plugins.
    std::thread::sleep(std::time::Duration::from_millis(120));
    output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|viewport| viewport.commands.clone())
        .unwrap_or_default()
}

fn pip_window_open(app: &mut App, ctx: &egui::Context) {
    assert!(
        sync_commands(app, ctx).contains(&egui::ViewportCommand::Close),
        "opening replaces the window"
    );
    assert!(app.switch_intent);
    // The shell opens the new window, which then starts a fresh frame.
    app.switch_intent = false;
    crate::plugins::pip_attached(app, true);
}

#[test]
fn pip_open_before_set_is_an_error_like_the_mini_window() {
    let root = root_with(&[("early", "spotifast.pip.open()")]);
    let (app, _ctx) = start(&root, Settings::default());
    let error = super::failure(&app, "early").expect("open before set fails");
    assert!(error.contains("pip:"), "{error}");
    assert_eq!(pip_owner(&app), None);
}

#[test]
fn pip_set_open_close_toggle_and_is_open_follow_the_plugin() {
    let lua = format!(
        "{PIP_PLUGIN}
spotifast.toast('closed:' .. tostring(spotifast.pip.is_open()))
spotifast.pip.open()
spotifast.toast('open:' .. tostring(spotifast.pip.is_open()))
spotifast.pip.toggle()
spotifast.toast('toggled:' .. tostring(spotifast.pip.is_open()))
spotifast.pip.toggle()
spotifast.pip.close()
spotifast.pip.close()
spotifast.toast('end:' .. tostring(spotifast.pip.is_open()))
spotifast.pip.open()"
    );
    let root = root_with(&[("pip", &lua)]);
    let (mut app, ctx) = start(&root, Settings::default());
    frames(&mut app, &ctx, 2);
    for text in ["closed:false", "open:true", "toggled:false", "end:false"] {
        assert!(toasted(&app, text), "{text}");
    }
    assert_eq!(pip_owner(&app), Some("pip".into()));
    app.plugins.close_pip();
    assert_eq!(pip_owner(&app), None);
}

#[test]
fn pip_options_are_clamped_and_optional() {
    let big = "spotifast.pip.set({ width = 5000, height = 5, min_width = 9999, min_height = 0 }, function() end)";
    let root = root_with(&[
        ("big", big),
        ("plain", "spotifast.pip.set(nil, function() end)"),
        (
            "small",
            "spotifast.pip.set({ width = 170, min_width = 130 }, function() end)",
        ),
        ("nan", "spotifast.pip.set({ width = 0/0 }, function() end)"),
    ]);
    let (app, _ctx) = start(&root, Settings::default());
    let options = |id: &str| app.plugins.pip_options_of(id).expect("registered");
    let big = options("big");
    assert_eq!((big.width, big.height), (1600.0, 80.0));
    assert_eq!((big.min_width, big.min_height), (1600.0, 60.0));
    let plain = options("plain");
    assert_eq!(
        (plain.width, plain.height, plain.min_width, plain.min_height),
        (380.0, 150.0, 200.0, 90.0)
    );
    let small = options("small");
    assert_eq!((small.width, small.min_width), (170.0, 130.0));
    assert!(super::failure(&app, "nan").is_some());
}

#[test]
fn only_one_pip_is_open_and_the_last_to_open_wins() {
    let lua = format!(
        "{PIP_PLUGIN}\nspotifast.toast('mine:' .. tostring(spotifast.pip.is_open()))\nspotifast.pip.open()"
    );
    let root = root_with(&[("a", &lua), ("b", &lua)]);
    let (app, _ctx) = start(&root, Settings::default());
    assert_eq!(pip_owner(&app), Some("b".into()));
}

#[test]
fn a_pip_whose_draw_fails_closes_and_the_window_comes_back() {
    let lua = r##"
        spotifast.pip.set({}, function() error("boom") end)
        spotifast.pip.open()
    "##;
    let root = root_with(&[("bad", lua)]);
    let (mut app, ctx) = start(&root, Settings::default());
    pip_window_open(&mut app, &ctx);
    let _ = pip_frame(&mut app, &ctx, Vec::new());
    assert!(super::failure(&app, "bad").is_some_and(|error| error.contains("boom")));
    assert_eq!(pip_owner(&app), None);
    assert!(sync_commands(&mut app, &ctx).contains(&egui::ViewportCommand::Close));
    assert!(app.switch_intent, "the previous window is next");
}

#[test]
fn a_reloaded_plugin_that_no_longer_registers_a_pip_closes_it() {
    let root = root_with(&[("pip", &format!("{PIP_PLUGIN}\nspotifast.pip.open()"))]);
    let (mut app, ctx) = start(&root, Settings::default());
    assert_eq!(pip_owner(&app), Some("pip".into()));
    write_plugin(&root.join("config").join("plugins"), "pip", "-- nothing");
    app.plugins.reload("pip");
    frames(&mut app, &ctx, 1);
    assert_eq!(pip_owner(&app), None);
}

#[test]
fn opening_and_closing_the_pip_swaps_the_window_without_touching_the_settings() {
    let root = root_with(&[("pip", &format!("{PIP_PLUGIN}\nspotifast.pip.open()"))]);
    let (mut app, ctx) = start(&root, mini_settings());
    assert!(sync_commands(&mut app, &ctx).contains(&egui::ViewportCommand::Close));
    app.switch_intent = false;
    assert!(
        !crate::plugins::pip_window(&app),
        "still the mini player until the new window exists"
    );
    crate::plugins::pip_attached(&mut app, true);
    assert!(crate::plugins::pip_window(&app));
    assert!(sync_commands(&mut app, &ctx).is_empty(), "nothing to swap");

    let _ = pip_frame(&mut app, &ctx, Vec::new());
    assert!(toasted(&app, "pip-drawn"));

    app.plugins.close_pip();
    assert!(sync_commands(&mut app, &ctx).contains(&egui::ViewportCommand::Close));
    assert!(app.switch_intent);
    crate::plugins::pip_attached(&mut app, false);
    assert!(!crate::plugins::pip_window(&app));
    assert!(
        app.settings.winamp_window,
        "the mini player returns, as it was"
    );
}

#[test]
fn escape_in_the_pip_window_closes_it() {
    let root = root_with(&[("pip", &format!("{PIP_PLUGIN}\nspotifast.pip.open()"))]);
    let (mut app, ctx) = start(&root, Settings::default());
    pip_window_open(&mut app, &ctx);
    let escape = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = pip_frame(&mut app, &ctx, vec![escape]);
    assert_eq!(pip_owner(&app), None);
}

#[test]
fn closing_the_pip_os_window_returns_to_the_previous_window_instead_of_quitting() {
    let root = root_with(&[("pip", &format!("{PIP_PLUGIN}\nspotifast.pip.open()"))]);
    let (mut app, ctx) = start(&root, Settings::default());
    pip_window_open(&mut app, &ctx);
    let closing = egui::ViewportInfo {
        events: vec![egui::ViewportEvent::Close],
        ..Default::default()
    };
    sync_with(&mut app, &ctx, closing);
    assert_eq!(pip_owner(&app), None);
    assert!(app.switch_intent, "reopens the previous window");
    assert!(!app.quit_requested);
}

#[test]
fn the_pip_callback_sees_whether_the_pointer_is_over_the_window() {
    let root = root_with(&[("pip", &format!("{PIP_PLUGIN}\nspotifast.pip.open()"))]);
    let (mut app, ctx) = start(&root, Settings::default());
    pip_window_open(&mut app, &ctx);
    let _ = pip_frame(&mut app, &ctx, Vec::new());
    assert!(toasted(&app, "pip-drawn") && !toasted(&app, "pip-hover"));
    let _ = pip_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(egui::pos2(50.0, 50.0))],
    );
    assert!(toasted(&app, "pip-hover"));
}

#[test]
fn a_hidden_window_does_not_keep_a_pip_waiting() {
    let root = root_with(&[("pip", &format!("{PIP_PLUGIN}\nspotifast.pip.open()"))]);
    let (mut app, ctx) = start(&root, Settings::default());
    app.window_hidden = true;
    assert!(!sync_commands(&mut app, &ctx).contains(&egui::ViewportCommand::Close));
    assert_eq!(pip_owner(&app), None);
}

#[test]
fn hiding_to_the_tray_from_the_pip_is_not_taken_for_closing_the_pip_window() {
    let root = root_with(&[("pip", &format!("{PIP_PLUGIN}\nspotifast.pip.open()"))]);
    let (mut app, ctx) = start(&root, Settings::default());
    pip_window_open(&mut app, &ctx);
    app.hide_intent = true;
    let closing = egui::ViewportInfo {
        events: vec![egui::ViewportEvent::Close],
        ..Default::default()
    };
    sync_with(&mut app, &ctx, closing);
    assert!(!app.switch_intent, "the window hides instead of reopening");
}

/// The left half claims clicks only, the right half clicks and drags. It asks
/// for a frame now and then, so pointer moves replay its drawing.
const PIP_HITS: &str = r##"
    spotifast.pip.set({ width = 400, height = 200 }, function(ui, painter, info)
      local _, clicked = ui:hit(0, 0, 200, 200, { drag = false })
      if clicked then spotifast.toast("left-click") end
      local _, _, down = ui:hit(200, 0, 200, 200)
      if down then spotifast.toast("right-down") end
      spotifast.request_repaint(0.5)
    end)
    spotifast.pip.open()
"##;

fn press(at: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn drag_from(app: &mut App, ctx: &egui::Context, from: egui::Pos2) -> bool {
    let mut commands = pip_frame(app, ctx, vec![egui::Event::PointerMoved(from)]);
    commands.extend(pip_frame(app, ctx, vec![press(from, true)]));
    for step in 1..=3 {
        let to = from + egui::vec2(15.0, 10.0) * step as f32;
        commands.extend(pip_frame(app, ctx, vec![egui::Event::PointerMoved(to)]));
    }
    let end = from + egui::vec2(45.0, 30.0);
    commands.extend(pip_frame(app, ctx, vec![press(end, false)]));
    commands.contains(&egui::ViewportCommand::StartDrag)
}

#[test]
fn a_hit_area_without_drag_takes_clicks_and_leaves_dragging_to_the_window() {
    let root = root_with(&[("pip", PIP_HITS)]);
    let (mut app, ctx) = start(&root, Settings::default());
    pip_window_open(&mut app, &ctx);
    let _ = pip_frame(&mut app, &ctx, Vec::new());
    let at = egui::pos2(50.0, 50.0);
    let _ = pip_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(at), press(at, true)],
    );
    let _ = pip_frame(&mut app, &ctx, vec![press(at, false)]);
    assert!(toasted(&app, "left-click"));
    assert!(
        drag_from(&mut app, &ctx, egui::pos2(60.0, 60.0)),
        "dragging the click-only area moves the window"
    );
    assert!(
        !drag_from(&mut app, &ctx, egui::pos2(260.0, 60.0)),
        "a hit area that takes drags keeps the window still"
    );
    assert!(toasted(&app, "right-down"));
}

const FRAMED_PLUGIN: &str = r##"
    spotifast.mini.set(60, function(ui, painter, info)
      local skin = info.skin
      painter:text(4, 4, "framed", { font = skin.font, color = skin.current, weight = "bold" })
      local width = painter:text_size("framed", 12, true, skin.font)
      spotifast.toast(string.format("skin %s %s %s %s %d %d %s", skin.text, skin.current, skin.background,
        skin.selected, math.floor(info.width + 0.5), math.floor(info.height + 0.5), tostring(width > 0)))
      spotifast.toast("font " .. skin.font)
      ui:button("framed-label")
    end, { frame = true, title = "Lyrics" })
"##;

#[test]
fn mini_window_in_the_skin_frame_gets_the_inside_and_the_skins_playlist_colours() {
    let root = root_with(&[("framed", FRAMED_PLUGIN)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 4);
    assert_eq!(app.plugins.mini_frame("framed").as_deref(), Some("Lyrics"));
    assert_eq!(
        mini_height(&app),
        60,
        "the frame is part of the window's height"
    );

    let style = app.winamp.skin.playlist.clone();
    let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    let unit = crate::winamp::WinampState::scale(&app.settings, 1.0, &app.winamp.skin) as f32;
    let expected = format!(
        "skin {} {} {} {} {} {} true",
        hex(style.normal),
        hex(style.current),
        hex(style.normal_background),
        hex(style.selected_background),
        (256.0 * unit).round(),
        ((60 - 34) as f32 * unit).round(),
    );
    assert!(
        toasted(&app, &expected),
        "{:?}",
        app.toasts.iter().map(|t| &t.message).collect::<Vec<_>>()
    );
    assert!(toasted(&app, "font app") || toasted(&app, "font skin"));

    let plain = label_top(&ctx, &mut app, "framed-label").expect("framed window label");
    assert!(
        plain >= f64::from((116.0 + 20.0) * unit),
        "the inside starts under the main window and the frame's title bar: {plain}"
    );
}

#[test]
fn framed_mini_window_keeps_room_for_its_frame_and_closes_from_the_host() {
    let lua = r##"spotifast.mini.set(10, function() spotifast.toast("small-drawn") end, { frame = true })"##;
    let root = root_with(&[("small", lua)]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 3);
    assert!(toasted(&app, "small-drawn"));
    assert_eq!(mini_height(&app), crate::skin::generic::STRIP_MIN_HEIGHT);
    assert_eq!(app.plugins.mini_frame("small").as_deref(), Some(""));

    app.plugins.close_mini("small");
    frames(&mut app, &ctx, 2);
    assert_eq!(mini_height(&app), 0, "the close button closes the window");
    settle(&mut app);
    let restarted = PluginHost::load(&dirs_for(&root));
    assert!(
        restarted.mini_windows().is_empty(),
        "and that is remembered"
    );
}

#[test]
fn mini_window_frame_and_font_options_are_checked() {
    let root = root_with(&[
        (
            "word",
            r#"spotifast.mini.set(60, function() end, { frame = "yes" })"#,
        ),
        (
            "bare",
            r#"spotifast.mini.set(60, function() end, { title = "Lyrics" })"#,
        ),
        (
            "font",
            r#"spotifast.mini.set(60, function(ui, painter) painter:text(0, 0, "x", { font = "comic" }) end)"#,
        ),
        (
            "plain",
            r#"spotifast.mini.set(60, function(ui, painter, info)
                 painter:text(0, 0, "x", { font = "skin" })
                 spotifast.toast("plain skin " .. tostring(info.skin))
               end)"#,
        ),
    ]);
    let (mut app, ctx) = start(&root, mini_settings());
    frames(&mut app, &ctx, 3);
    assert!(
        super::failure(&app, "word")
            .is_some_and(|error| error.contains("frame must be true or false"))
    );
    assert_eq!(
        app.plugins.mini_frame("bare"),
        None,
        "a title alone draws no frame"
    );
    assert!(super::failure(&app, "font").is_some_and(|error| error.contains("font must be")));
    assert_eq!(
        super::failure(&app, "plain"),
        None,
        "\"skin\" without a frame draws in the app's face"
    );
    assert!(toasted(&app, "plain skin nil"));
}
