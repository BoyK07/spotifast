use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use egui::accesskit::{Action as Click, ActionRequest, TreeId, TreeUpdate};
use egui::{Event, Key, Modifiers};

use super::*;
use crate::app::{App, AppOptions};
use crate::model::{Action, Page};
use crate::paths::AppDirs;
use crate::plugins::{Notice, PluginHost, Status, tick};
use crate::settings::Settings;

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "spotifast-extend-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn write_plugin(plugins: &Path, id: &str, name: &str, lua: &str) {
    let dir = plugins.join(id);
    std::fs::create_dir_all(&dir).expect("create plugin dir");
    let manifest = format!(
        "id = \"{id}\"\nname = \"{name}\"\nversion = \"1.0.0\"\napi_version = 1\nentry = \"main.lua\"\n"
    );
    std::fs::write(dir.join("plugin.toml"), manifest).expect("write manifest");
    std::fs::write(dir.join("main.lua"), lua).expect("write entry");
}

fn host_with(plugins: &[(&str, &str)]) -> PluginHost {
    let root = temp_root();
    for (id, lua) in plugins {
        write_plugin(&root, id, id, lua);
    }
    let mut host = PluginHost::default();
    host.load_dir(&root);
    host
}

fn toasts(host: &mut PluginHost) -> Vec<String> {
    host.take_notices()
        .into_iter()
        .filter_map(|notice| match notice {
            Notice::Toast { message, .. } => Some(message),
            Notice::Disabled { .. } => None,
        })
        .collect()
}

fn status(host: &PluginHost, id: &str) -> Status {
    host.plugins()
        .find(|info| info.id == id)
        .map(|info| info.status.clone())
        .expect("plugin is listed")
}

#[test]
fn shortcut_combos_accept_multi_word_key_names_and_lowercase_aliases() {
    for name in ["PageUp", "PageDown", "ctrl+PageUp", "up", "esc", "f5", "a"] {
        assert!(Combo::parse(name).is_ok(), "{name}");
    }
    assert!(Combo::parse("nonsense").is_err());
}

#[test]
fn shortcut_combos_parse_modifiers_and_key_names() {
    let combo = Combo::parse("ctrl+shift+J").expect("parses");
    assert!(combo.matches(Key::J, true, false, true));
    assert!(!combo.matches(Key::J, true, false, false));
    assert!(Combo::parse("alt+left").is_ok());
    assert!(Combo::parse("F5").is_ok());
    assert!(Combo::parse("cmd+,").is_ok());
    assert!(Combo::parse("ctrl+").is_err());
    assert!(Combo::parse("ctrl+shift").is_err());
    assert!(Combo::parse("a+b").is_err());
    assert!(Combo::parse("nonsense").is_err());
    assert!(Combo::parse("ctrl+alt+j").is_err(), "AltGr types text");
}

#[test]
fn built_in_shortcuts_are_never_available_to_plugins() {
    for taken in [
        "ctrl+shift+k",
        "ctrl+m",
        "ctrl+f",
        "s",
        "shift+s",
        "space",
        "ctrl+a",
        "ctrl+minus",
        "ctrl+plus",
        "alt+m",
        "alt+delete",
        "ctrl+left",
        "esc",
        "delete",
    ] {
        let combo = Combo::parse(taken).expect("parses");
        assert!(combo.builtin_conflict().is_some(), "{taken}");
    }
    for free in ["ctrl+shift+j", "alt+j", "j", "f5", "ctrl+j", "alt+shift+j"] {
        let combo = Combo::parse(free).expect("parses");
        assert!(combo.builtin_conflict().is_none(), "{free}");
    }
}

#[test]
fn registering_a_built_in_or_repeated_shortcut_returns_false_and_keeps_the_first() {
    let lua = r#"
        assert(spotifast.shortcut("ctrl+m", function() end) == false)
        assert(spotifast.shortcut("space", function() end) == false)
        assert(spotifast.shortcut("alt+j", function() spotifast.toast("first") end) == true)
        assert(spotifast.shortcut("alt+j", function() spotifast.toast("second") end) == false)
    "#;
    let mut host = host_with(&[("keys", lua)]);
    assert_eq!(status(&host, "keys"), Status::Running);
    let (plugin, index) = host
        .find_shortcut(Key::J, false, true, false)
        .expect("registered");
    host.press_shortcut(&plugin, index);
    assert_eq!(toasts(&mut host), ["first"]);
    assert!(host.find_shortcut(Key::M, true, false, false).is_none());
}

#[test]
fn buttons_register_per_place_with_clean_labels_and_a_cap() {
    let lua = r#"
        spotifast.button.playbar("  P\nB  ", "tip", function() end)
        spotifast.button.topbar("T1", nil, function() end)
        spotifast.button.topbar("T2", nil, function() end)
        spotifast.button.topbar("T3", nil, function() end)
    "#;
    let host = host_with(&[("bar", lua)]);
    assert_eq!(status(&host, "bar"), Status::Running);
    let playbar = host.buttons(Place::Playbar);
    assert_eq!(playbar.len(), 1);
    assert_eq!(playbar[0].label, "P B");
    assert_eq!(playbar[0].tooltip, "tip");
    assert_eq!(playbar[0].plugin_name, "bar (bar)");
    assert_eq!(host.buttons(Place::Topbar).len(), 3);

    let overflow = format!("{lua}\nspotifast.button.topbar('T4', nil, function() end)");
    let host = host_with(&[("bar", &overflow)]);
    let Status::Failed(error) = status(&host, "bar") else {
        panic!("a fourth top-bar button is refused");
    };
    assert!(error.contains("too many buttons"), "{error}");
}

#[test]
fn button_menu_and_shortcut_callbacks_run_and_get_their_arguments() {
    let lua = r#"
        spotifast.button.playbar("B", "tip", function() spotifast.toast("button") end)
        spotifast.menu.track("Track item", function(uri) spotifast.toast("track " .. uri) end)
        spotifast.menu.context("Context item", function(uri) spotifast.toast("context " .. uri) end)
    "#;
    let mut host = host_with(&[("act", lua)]);
    let button = host.buttons(Place::Playbar).remove(0);
    host.press_button(&button.plugin, button.index);
    let track = host.menu_items(MenuTarget::Track).remove(0);
    host.pick_menu_item(&track.plugin, track.index, "spotify:track:1");
    let context = host.menu_items(MenuTarget::Context).remove(0);
    host.pick_menu_item(&context.plugin, context.index, "spotify:album:2");
    assert_eq!(
        toasts(&mut host),
        ["button", "track spotify:track:1", "context spotify:album:2"]
    );
    assert_eq!(host.menu_items(MenuTarget::Track).len(), 1);
}

#[test]
fn a_callback_that_fails_disables_only_its_plugin() {
    let broken = r#"spotifast.button.playbar("X", nil, function() error("boom") end)"#;
    let fine = r#"spotifast.button.playbar("Y", nil, function() spotifast.toast("fine") end)"#;
    let mut host = host_with(&[("broken", broken), ("fine", fine)]);
    for button in host.buttons(Place::Playbar) {
        host.press_button(&button.plugin, button.index);
    }
    assert!(matches!(status(&host, "broken"), Status::Failed(e) if e.contains("boom")));
    assert_eq!(status(&host, "fine"), Status::Running);
    assert_eq!(host.buttons(Place::Playbar).len(), 1, "its button is gone");
    let notices = host.take_notices();
    assert!(
        notices
            .iter()
            .any(|n| matches!(n, Notice::Disabled { plugin, .. } if plugin == "broken"))
    );
}

#[test]
fn a_disabled_plugin_loses_its_extension_points() {
    let lua = r#"
        spotifast.button.topbar("T", nil, function() end)
        spotifast.menu.track("M", function() end)
        spotifast.shortcut("alt+j", function() end)
        spotifast.dialog.message("hi")
    "#;
    let mut host = host_with(&[("gone", lua)]);
    assert!(host.has_shortcuts() && host.dialog_open());
    host.set_enabled("gone", false);
    assert!(host.buttons(Place::Topbar).is_empty());
    assert!(host.menu_items(MenuTarget::Track).is_empty());
    assert!(!host.has_shortcuts() && !host.dialog_open());
}

#[test]
fn dialogs_queue_one_at_a_time_and_pass_the_answer_to_their_callback() {
    let lua = r#"
        spotifast.dialog.message("one", function() spotifast.toast("message closed") end)
        spotifast.dialog.confirm("two", function(yes) spotifast.toast("confirm " .. tostring(yes)) end)
        spotifast.dialog.input("three", function(text) spotifast.toast("input " .. tostring(text)) end, "dflt")
        spotifast.dialog.input("four", function(text) spotifast.toast("input " .. tostring(text)) end)
    "#;
    let mut host = host_with(&[("ask", lua)]);
    let first = host.dialog().expect("a dialog is waiting");
    assert_eq!(
        (first.kind, first.text.as_str()),
        (DialogKind::Message, "one")
    );
    host.answer_dialog("ask", Answer::Ok);
    assert_eq!(host.dialog().expect("next").text, "two");
    host.answer_dialog("ask", Answer::Yes);
    let input = host.dialog().expect("next");
    assert_eq!(
        (input.kind, input.default.as_str()),
        (DialogKind::Input, "dflt")
    );
    host.answer_dialog("ask", Answer::Text("typed".into()));
    host.answer_dialog("ask", Answer::Cancel);
    assert!(host.dialog().is_none());
    assert_eq!(
        toasts(&mut host),
        ["message closed", "confirm true", "input typed", "input nil"]
    );
}

#[test]
fn dialogs_say_which_plugin_they_come_from_and_clip_what_they_show() {
    let long = "x".repeat(2000);
    let lua = format!(
        "spotifast.dialog.message(\"line1\\nline2\\0\\u{{7}}\" .. string.rep('y', 600))\nspotifast.dialog.message('{long}')"
    );
    let root = temp_root();
    write_plugin(
        &root,
        "faker",
        &format!("Spotifast {}", "N".repeat(100)),
        &lua,
    );
    let mut host = PluginHost::default();
    host.load_dir(&root);
    let view = host.dialog().expect("dialog");
    assert_eq!(view.plugin, "faker");
    assert!(
        view.plugin_name.ends_with("(faker)"),
        "{}",
        view.plugin_name
    );
    assert!(view.plugin_name.chars().count() <= 60);
    assert!(view.text.starts_with("line1\nline2"));
    assert!(!view.text.chars().any(|c| c.is_control() && c != '\n'));
    assert_eq!(view.text.chars().count(), 400);
}

#[test]
fn too_many_open_dialogs_are_refused() {
    let lua = "for i = 1, 5 do spotifast.dialog.message('m' .. i) end";
    let host = host_with(&[("flood", lua)]);
    let Status::Failed(error) = status(&host, "flood") else {
        panic!("flooding dialogs fails the plugin");
    };
    assert!(error.contains("too many open dialogs"), "{error}");
}

#[test]
fn topbar_buttons_only_take_room_beyond_the_narrowest_bar() {
    let (app, _) = app_with(&[(
        "bar",
        r#"
        spotifast.button.topbar("A", nil, function() end)
        spotifast.button.topbar("B", nil, function() end)
        spotifast.button.topbar("C", nil, function() end)
    "#,
    )]);
    assert!(topbar_buttons(&app, -5.0).is_empty());
    assert!(topbar_buttons(&app, BUTTON_EDGE).is_empty());
    assert_eq!(topbar_buttons(&app, 2.0 * (BUTTON_EDGE + 8.0)).len(), 2);
    assert_eq!(topbar_buttons(&app, 1000.0).len(), 3);
    assert_eq!(buttons_width(0), 0.0);
    assert!(buttons_width(3) > buttons_width(2));
}

fn app_with(plugins: &[(&str, &str)]) -> (App, egui::Context) {
    let root = temp_root();
    let config = root.join("config");
    for (id, lua) in plugins {
        write_plugin(&config.join("plugins"), id, id, lua);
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
    ctx.enable_accesskit();
    app.attach(&ctx);
    crate::demo::populate(&mut app);
    (app, ctx)
}

fn frame_sized(
    app: &mut App,
    ctx: &egui::Context,
    width: f32,
    events: Vec<Event>,
) -> Option<TreeUpdate> {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 700.0),
            )),
            events,
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    output.textures_delta.clear();
    tick(app);
    output.platform_output.accesskit_update
}

fn frame(app: &mut App, ctx: &egui::Context, events: Vec<Event>) -> Option<TreeUpdate> {
    frame_sized(app, ctx, 1200.0, events)
}

fn find(tree: &TreeUpdate, label: &str) -> Option<egui::accesskit::NodeId> {
    tree.nodes
        .iter()
        .find(|(_, node)| {
            node.label().is_some_and(|text| text.contains(label))
                || node.value().is_some_and(|text| text.contains(label))
        })
        .map(|(id, _)| *id)
}

fn click(node: egui::accesskit::NodeId) -> Event {
    Event::AccessKitActionRequest(ActionRequest {
        target_tree: TreeId::ROOT,
        target_node: node,
        action: Click::Click,
        data: None,
    })
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn toasted(app: &App, text: &str) -> bool {
    app.toasts.iter().any(|toast| toast.message == text)
}

#[test]
fn a_plugin_button_in_the_top_bar_is_drawn_attributed_and_clickable() {
    let lua = r#"spotifast.button.topbar("TB", "Top tip", function() spotifast.toast("top clicked") end)"#;
    let (mut app, ctx) = app_with(&[("tb", lua)]);
    frame(&mut app, &ctx, vec![]);
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    let node = find(&tree, "TB (tb (tb))").expect("the button is in the top bar");
    frame(&mut app, &ctx, vec![click(node)]);
    assert!(toasted(&app, "top clicked"));
}

#[test]
fn the_top_bar_keeps_its_least_width_and_drops_buttons_in_a_narrow_window() {
    let lua = r#"
        spotifast.button.topbar("A", nil, function() end)
        spotifast.button.topbar("B", nil, function() end)
        spotifast.button.topbar("C", nil, function() end)
    "#;
    let (mut plain, plain_ctx) = app_with(&[]);
    frame(&mut plain, &plain_ctx, vec![]);
    let (mut app, ctx) = app_with(&[("tb", lua)]);
    let drawn = |tree: &TreeUpdate| {
        ["A (tb (tb))", "B (tb (tb))", "C (tb (tb))"]
            .iter()
            .filter(|label| find(tree, label).is_some())
            .count()
    };
    frame(&mut app, &ctx, vec![]);
    let wide = frame(&mut app, &ctx, vec![]).expect("tree");
    assert_eq!(drawn(&wide), 3);
    assert_eq!(
        crate::ui::topbar::least_width(&ctx),
        crate::ui::topbar::least_width(&plain_ctx),
        "plugin buttons never change the width the panels keep for the bar"
    );

    let (mut narrow_app, narrow_ctx) = app_with(&[("tb", lua)]);
    frame_sized(&mut narrow_app, &narrow_ctx, 600.0, vec![]);
    let narrow = frame_sized(&mut narrow_app, &narrow_ctx, 600.0, vec![]).expect("tree");
    assert_eq!(drawn(&narrow), 0, "no room beyond the narrowest bar");
}

#[test]
fn a_plugin_button_in_the_playbar_is_drawn_and_clickable() {
    let lua = r#"spotifast.button.playbar("PB", "Bar tip", function() spotifast.toast("bar clicked") end)"#;
    let (mut app, ctx) = app_with(&[("pb", lua)]);
    frame(&mut app, &ctx, vec![]);
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    let node = find(&tree, "PB (pb (pb))").expect("the button is in the playbar");
    frame(&mut app, &ctx, vec![click(node)]);
    assert!(toasted(&app, "bar clicked"));
}

fn menu_frame(app: &mut App, ctx: &egui::Context, track: bool, events: Vec<Event>) -> TreeUpdate {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 900.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            crate::ui::widgets::open_menu(ui, |ui| {
                if track {
                    let item = crate::api::models::PlayableItem::Track(crate::api::models::Track {
                        uri: "spotify:track:menu".into(),
                        name: "Song".into(),
                        ..Default::default()
                    });
                    crate::ui::widgets::item_menu(ui, app, &item, None, None);
                } else {
                    crate::ui::widgets::context_menu_items(
                        ui,
                        app,
                        "spotify:album:menu",
                        "Album",
                        None,
                    );
                }
            });
        },
    );
    output.textures_delta.clear();
    tick(app);
    output.platform_output.accesskit_update.expect("tree")
}

#[test]
fn plugin_items_appear_in_both_shared_context_menu_bodies_and_get_the_uri() {
    let lua = r#"
        spotifast.menu.track("Track thing", function(uri) spotifast.toast("t " .. uri) end)
        spotifast.menu.context("Context thing", function(uri) spotifast.toast("c " .. uri) end)
    "#;
    for (track, label, toast) in [
        (true, "Track thing", "t spotify:track:menu"),
        (false, "Context thing", "c spotify:album:menu"),
    ] {
        let (mut app, ctx) = app_with(&[("menus", lua)]);
        let tree = menu_frame(&mut app, &ctx, track, vec![]);
        let node = find(&tree, label).unwrap_or_else(|| panic!("{label} is in the menu"));
        let other = if track {
            "Context thing"
        } else {
            "Track thing"
        };
        assert!(
            find(&tree, other).is_none(),
            "{other} is for the other menu"
        );
        assert!(find(&tree, "menus").is_some(), "the item names its plugin");
        menu_frame(&mut app, &ctx, track, vec![click(node)]);
        assert!(toasted(&app, toast), "{toast}");
    }
}

#[test]
fn a_plugin_shortcut_runs_on_its_key_and_the_apps_own_keys_stay_the_apps() {
    let lua = r#"
        spotifast.shortcut("alt+j", function() spotifast.toast("alt+j") end)
        spotifast.shortcut("ctrl+m", function() spotifast.toast("stolen") end)
        spotifast.shortcut("s", function() spotifast.toast("stolen") end)
    "#;
    let (mut app, ctx) = app_with(&[("keys", lua)]);
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![key(Key::J, Modifiers::ALT)]);
    assert!(toasted(&app, "alt+j"));
    app.toasts.clear();
    frame(&mut app, &ctx, vec![key(Key::M, Modifiers::COMMAND)]);
    frame(&mut app, &ctx, vec![key(Key::S, Modifiers::NONE)]);
    assert!(!toasted(&app, "stolen"));
}

#[test]
fn plugin_shortcuts_are_ignored_while_a_text_field_has_focus() {
    let lua = r#"spotifast.shortcut("alt+j", function() spotifast.toast("alt+j") end)"#;
    let (mut app, ctx) = app_with(&[("keys", lua)]);
    app.actions.push(crate::model::Action::FocusSearch);
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    assert!(ctx.text_edit_focused(), "the search field has focus");
    frame(&mut app, &ctx, vec![key(Key::J, Modifiers::ALT)]);
    assert!(!toasted(&app, "alt+j"));
}

#[test]
fn a_plugin_dialog_names_its_plugin_and_answers_its_callback() {
    let lua = r#"
        spotifast.dialog.confirm("Delete everything?", function(yes)
          spotifast.toast("answer " .. tostring(yes))
        end)
    "#;
    let (mut app, ctx) = app_with(&[("asker", lua)]);
    frame(&mut app, &ctx, vec![]);
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    assert!(find(&tree, "PLUGIN").is_some());
    assert!(find(&tree, "asker (asker)").is_some(), "plugin name and id");
    assert!(find(&tree, "not from Spotifast").is_some());
    assert!(find(&tree, "Delete everything?").is_some());
    let ok = find(&tree, "OK").expect("OK button");
    frame(&mut app, &ctx, vec![click(ok)]);
    assert!(toasted(&app, "answer true"));
    assert!(!app.plugins.dialog_open());
}

#[test]
fn a_plugin_dialog_waits_while_an_app_dialog_is_open_and_blocks_plugin_shortcuts() {
    let lua = r#"
        spotifast.shortcut("alt+j", function() spotifast.toast("alt+j") end)
        spotifast.dialog.message("Later")
    "#;
    let (mut app, ctx) = app_with(&[("late", lua)]);
    app.dialog = Some(crate::model::Dialog::Shortcuts);
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    assert!(
        find(&tree, "Later").is_none(),
        "the app's dialog goes first"
    );
    app.dialog = None;
    frame(&mut app, &ctx, vec![]);
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    assert!(find(&tree, "Later").is_some());
    frame(&mut app, &ctx, vec![key(Key::J, Modifiers::ALT)]);
    assert!(!toasted(&app, "alt+j"), "shortcuts rest behind a dialog");
}

#[test]
fn turning_a_plugin_off_from_its_dialog_stops_the_dialogs_for_good() {
    let lua = r#"
        spotifast.dialog.message("one", function() spotifast.dialog.message("again") end)
    "#;
    let (mut app, ctx) = app_with(&[("pest", lua)]);
    frame(&mut app, &ctx, vec![]);
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    let off = find(&tree, "Turn off this plugin").expect("always offered");
    frame(&mut app, &ctx, vec![click(off)]);
    assert!(!app.plugins.dialog_open());
    assert!(!app.plugins.is_enabled("pest"));
    assert_eq!(
        app.plugins
            .plugins()
            .find(|info| info.id == "pest")
            .map(|info| info.status.clone()),
        Some(Status::Disabled)
    );
}

#[test]
fn a_plugin_name_with_control_characters_is_cleaned_for_the_person() {
    let root = temp_root();
    write_plugin(
        &root,
        "odd",
        "Nice\\nName\\u0007",
        "spotifast.dialog.message('x')",
    );
    let mut host = PluginHost::default();
    host.load_dir(&root);
    assert_eq!(host.dialog().expect("dialog").plugin_name, "NiceName (odd)");
}

#[test]
fn a_plugin_hides_a_built_in_button_only_while_it_runs() {
    let mut host = host_with(&[("hider", r#"spotifast.hide("milkdrop")"#)]);
    assert_eq!(status(&host, "hider"), Status::Running);
    assert!(host.hides(Builtin::Milkdrop));
    host.set_enabled("hider", false);
    assert!(!host.hides(Builtin::Milkdrop));
    host.set_enabled("hider", true);
    assert!(host.hides(Builtin::Milkdrop));
}

#[test]
fn hiding_an_unknown_part_of_the_app_names_the_ones_that_exist() {
    let lua = r#"
        local ok, err = pcall(spotifast.hide, "settings")
        assert(not ok)
        assert(tostring(err):find("milkdrop", 1, true))
        spotifast.toast("refused")
    "#;
    let mut host = host_with(&[("greedy", lua)]);
    assert_eq!(status(&host, "greedy"), Status::Running);
    assert_eq!(toasts(&mut host), ["refused"]);
    assert!(!host.hides(Builtin::Milkdrop));
}

#[test]
fn the_milkdrop_button_leaves_the_top_bar_while_a_plugin_hides_it() {
    let label = "MilkDrop visualiser";
    let (mut app, ctx) = app_with(&[]);
    frame(&mut app, &ctx, vec![]);
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    assert!(find(&tree, label).is_some(), "shown without the plugin");

    let (mut app, ctx) = app_with(&[("hide-milkdrop", r#"spotifast.hide("milkdrop")"#)]);
    frame(&mut app, &ctx, vec![]);
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    assert!(find(&tree, label).is_none(), "hidden while the plugin runs");
}

#[test]
fn a_feature_is_off_until_a_running_plugin_enables_it() {
    let mut host = host_with(&[
        ("quiet", "spotifast.log.info('nothing')"),
        (
            "prof",
            "spotifast.enable('profiles') spotifast.enable('profiles')",
        ),
    ]);
    assert!(host.enabled(Feature::Profiles));
    host.set_enabled("prof", false);
    assert!(
        !host.enabled(Feature::Profiles),
        "off again with the plugin"
    );
    host.set_enabled("prof", true);
    assert!(host.enabled(Feature::Profiles));
    assert!(!host_with(&[("quiet", "local x = 1")]).enabled(Feature::Profiles));
}

#[test]
fn enabling_an_unknown_feature_fails_the_plugin_and_names_the_valid_ones() {
    let mut host = host_with(&[("bad", "spotifast.enable('nonsense')")]);
    assert!(matches!(status(&host, "bad"), Status::Failed(_)));
    let _ = toasts(&mut host);
    let Status::Failed(message) = status(&host, "bad") else {
        panic!("failed");
    };
    assert!(message.contains("profiles"), "{message}");
    assert!(!host.enabled(Feature::Profiles));
}

fn friend(name: &str) -> crate::session_reads::FriendActivity {
    crate::session_reads::FriendActivity {
        user_uri: format!("spotify:user:{}", name.to_lowercase()),
        user_name: name.into(),
        image_url: None,
        timestamp_ms: 0,
        playing: false,
        track_uri: "spotify:track:4uLU6hMCjMI75M1A2tKUQC".into(),
        track_name: "Song".into(),
        artist_uri: None,
        artist_name: "Artist".into(),
        album_uri: None,
        cover_url: None,
        context_uri: None,
        context_name: None,
    }
}

fn with_friend(plugins: &[(&str, &str)]) -> (App, egui::Context) {
    let (mut app, ctx) = app_with(plugins);
    app.show_friends_panel = true;
    app.friends = crate::model::Loadable::Loaded(vec![friend("Alice")]);
    frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

#[test]
fn without_the_plugin_there_are_no_ways_into_a_profile() {
    let (mut app, ctx) = with_friend(&[]);
    assert!(!app.profiles_enabled());
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    let name = find(&tree, "Alice").expect("the friend is listed");
    frame(&mut app, &ctx, vec![click(name)]);
    assert!(
        !matches!(app.page(), Page::User(_)),
        "the name is plain text"
    );
    assert_eq!(app.parse_link("spotify:user:alice"), None);
    assert_eq!(app.parse_link("https://open.spotify.com/user/alice"), None);
    assert!(
        app.parse_link("spotify:album:4uLU6hMCjMI75M1A2tKUQC")
            .is_some()
    );
    app.open_link("spotify:user:alice".into());
    frame(&mut app, &ctx, vec![]);
    assert!(!matches!(app.page(), Page::User(_)), "the link is dropped");
    app.actions
        .push(Action::OpenUri("spotify:user:alice".into()));
    frame(&mut app, &ctx, vec![]);
    assert!(!matches!(app.page(), Page::User(_)));
    assert!(!crate::plugins::page_exists(
        &app.plugins,
        &Page::User("alice".into())
    ));
}

#[test]
fn with_the_plugin_friend_names_and_user_links_open_profiles() {
    let (mut app, ctx) = with_friend(&[("prof", "spotifast.enable('profiles')")]);
    assert!(app.profiles_enabled());
    assert_eq!(
        app.parse_link("spotify:user:alice").as_deref(),
        Some("spotify:user:alice")
    );
    assert!(crate::plugins::page_exists(
        &app.plugins,
        &Page::User("alice".into())
    ));
    let tree = frame(&mut app, &ctx, vec![]).expect("tree");
    let name = find(&tree, "Alice").expect("the friend is listed");
    frame(&mut app, &ctx, vec![click(name)]);
    assert_eq!(app.page(), &Page::User("alice".into()));

    app.open(Page::Home);
    app.open_link("spotify:user:bob".into());
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.page(), &Page::User("bob".into()));
}

#[test]
fn turning_the_plugin_off_takes_the_profile_entries_away_again() {
    let (mut app, ctx) = with_friend(&[("prof", "spotifast.enable('profiles')")]);
    app.open(Page::User("alice".into()));
    app.plugins.set_enabled("prof", false);
    assert!(!app.profiles_enabled());
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.page(), &Page::Home, "an open profile page closes");
    assert_eq!(app.parse_link("spotify:user:alice"), None);
}

#[test]
fn playbar_button_options_pick_an_icon_and_a_priority() {
    let lua = r#"
        spotifast.button.playbar("A", nil, function() end)
        spotifast.button.playbar("B", nil, function() end, { icon = "picture-in-picture", priority = 70 })
        spotifast.button.playbar("C", nil, function() end, { priority = 250.4 })
    "#;
    let host = host_with(&[("opt", lua)]);
    assert_eq!(status(&host, "opt"), Status::Running);
    let buttons = host.buttons(Place::Playbar);
    assert_eq!(
        buttons
            .iter()
            .map(|b| (b.icon, b.priority))
            .collect::<Vec<_>>(),
        [
            (None, DEFAULT_PRIORITY),
            (Some(Icon::PictureInPicture), 70),
            (None, 100)
        ]
    );
}

#[test]
fn a_button_icon_outside_the_hosts_list_fails_the_plugin() {
    let lua = r#"spotifast.button.playbar("A", nil, function() end, { icon = "skull" })"#;
    let host = host_with(&[("bad", lua)]);
    let Status::Failed(error) = status(&host, "bad") else {
        panic!("an unknown icon is refused");
    };
    assert!(error.contains("unknown button icon"), "{error}");
    let lua = r#"spotifast.button.playbar("A", nil, function() end, { priority = "high" })"#;
    let host = host_with(&[("bad", lua)]);
    assert!(matches!(status(&host, "bad"), Status::Failed(_)));
}

/// A node of the player bar: what is in the bottom 88 points of a window
/// 700 high, by its accessible name.
fn bar_nodes(tree: &TreeUpdate) -> Vec<(String, egui::accesskit::Rect)> {
    tree.nodes
        .iter()
        .filter_map(|(_, node)| {
            let bounds = node.bounds()?;
            let label = node.label()?.to_owned();
            (bounds.y0 >= 612.0 && bounds.y1 <= 700.0).then_some((label, bounds))
        })
        .collect()
}

fn bar_node(tree: &TreeUpdate, label: &str) -> Option<egui::accesskit::Rect> {
    bar_nodes(tree)
        .into_iter()
        .find(|(name, _)| name == label)
        .map(|(_, bounds)| bounds)
}

/// The mini player's button, by its accessible name on this platform.
const MINI_PLAYER: &str = if cfg!(target_os = "macos") {
    "Mini player (Cmd+Shift+M)"
} else {
    "Mini player (Ctrl+M)"
};

/// The bar's right-hand controls, by accessible name.
const EXTRAS: [&str; 6] = [
    "Volume (%)",
    "Connect to a device",
    "Queue",
    "Lyrics",
    MINI_PLAYER,
    "Full screen lyrics",
];

fn settled(app: &mut App, ctx: &egui::Context, width: f32) -> TreeUpdate {
    frame_sized(app, ctx, width, vec![]);
    frame_sized(app, ctx, width, vec![]);
    frame_sized(app, ctx, width, vec![]).expect("tree")
}

fn volume_icon(tree: &TreeUpdate) -> Option<egui::accesskit::Rect> {
    bar_node(tree, "Mute").or_else(|| bar_node(tree, "Unmute"))
}

#[test]
fn the_extras_never_touch_the_transport_or_each_other() {
    let lua = r#"
        spotifast.button.playbar("AAA", nil, function() end, { priority = 30 })
        spotifast.button.playbar("BBB", nil, function() end)
        spotifast.button.playbar("CCC", nil, function() end, { icon = "picture-in-picture", priority = 70 })
    "#;
    let (mut app, ctx) = app_with(&[("pa", lua)]);
    for width in [
        320.0, 360.0, 390.0, 480.0, 600.0, 690.0, 760.0, 1000.0, 1920.0,
    ] {
        let tree = settled(&mut app, &ctx, width);
        let repeat = bar_nodes(&tree)
            .into_iter()
            .find(|(name, _)| name.starts_with("Repeat"))
            .map(|(_, bounds)| bounds)
            .expect("the transport is drawn");
        let mut drawn: Vec<(String, egui::accesskit::Rect)> = bar_nodes(&tree)
            .into_iter()
            .filter(|(name, _)| {
                EXTRAS.contains(&name.as_str())
                    || name == "Mute"
                    || name == "Unmute"
                    || name == "More"
                    || name.contains("(pa (pa))")
            })
            .collect();
        // The volume icon leaves for the More menu last, when nothing else fits.
        assert!(
            drawn
                .iter()
                .any(|(name, _)| name == "Mute" || name == "Unmute" || name == "More"),
            "the bar has the volume icon or the More button at {width}"
        );
        drawn.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
        for (name, bounds) in &drawn {
            assert!(
                bounds.x0 >= repeat.x1,
                "{name} reaches into the transport at {width}: {bounds:?} vs {repeat:?}"
            );
        }
        for pair in drawn.windows(2) {
            assert!(
                pair[0].1.x1 <= pair[1].1.x0 + 0.5,
                "{} and {} overlap at {width}",
                pair[0].0,
                pair[1].0
            );
        }
    }
}

#[test]
fn what_leaves_the_bar_is_in_the_more_menu() {
    let lua = r#"
        spotifast.button.playbar("AAA", nil, function() spotifast.toast("aaa") end, { priority = 30 })
        spotifast.button.playbar("BBB", nil, function() end)
        spotifast.button.playbar("CCC", nil, function() end, { icon = "picture-in-picture", priority = 70 })
    "#;
    let (mut app, ctx) = app_with(&[("pa", lua)]);
    let in_bar = |tree: &TreeUpdate, name: &str| {
        bar_node(tree, name).is_some() || bar_node(tree, &format!("{name} (pa (pa))")).is_some()
    };
    let everything = [
        "Connect to a device",
        "Queue",
        "Lyrics",
        MINI_PLAYER,
        "Full screen lyrics",
        "AAA",
        "BBB",
        "CCC",
    ];
    let mut previous: Option<Vec<&str>> = None;
    for width in [1920.0, 1000.0, 760.0, 690.0, 600.0, 480.0] {
        let tree = settled(&mut app, &ctx, width);
        let kept: Vec<&str> = everything
            .iter()
            .copied()
            .filter(|name| in_bar(&tree, name))
            .collect();
        if let Some(previous) = &previous {
            assert!(
                kept.iter().all(|name| previous.contains(name)),
                "narrower brings nothing back at {width}"
            );
        }
        // Whatever stays implies that everything ranked above it stays too.
        let by_rank = [
            MINI_PLAYER,
            "Full screen lyrics",
            "AAA",
            "BBB",
            "Queue",
            "CCC",
            "Lyrics",
            "Connect to a device",
        ];
        for (index, name) in by_rank.iter().enumerate() {
            if kept.contains(name) {
                assert!(
                    by_rank[index..].iter().all(|later| kept.contains(later)),
                    "{kept:?} at {width}"
                );
            }
        }
        let left_out = everything.len() - kept.len();
        if left_out == 0 {
            assert!(bar_node(&tree, "More").is_none(), "{width}");
        } else {
            let more = find(&tree, "More").expect("a More button holds the rest");
            frame_sized(&mut app, &ctx, width, vec![click(more)]);
            let open = frame_sized(&mut app, &ctx, width, vec![]).expect("tree");
            for name in everything.iter().filter(|name| !kept.contains(name)) {
                assert!(
                    find_prefix(&open, name).is_some(),
                    "{name} is in the menu at {width}"
                );
            }
            if !kept.contains(&"AAA") {
                let item = find_prefix(&open, "AAA").expect("menu item");
                frame_sized(&mut app, &ctx, width, vec![click(item)]);
                tick(&mut app);
                assert!(toasted(&app, "aaa"), "the menu item runs the button");
                app.toasts.clear();
            }
            frame_sized(
                &mut app,
                &ctx,
                width,
                vec![key(Key::Escape, Modifiers::NONE)],
            );
        }
        previous = Some(kept);
    }
    assert!(previous.is_some_and(|kept| kept.len() < everything.len()));
}

#[test]
fn the_volume_icon_waits_in_the_more_menu_when_the_bar_is_too_narrow() {
    let (mut app, ctx) = app_with(&[]);
    let tree = settled(&mut app, &ctx, 320.0);
    assert!(volume_icon(&tree).is_none(), "no room for the icon at 320");
    let more = find(&tree, "More").expect("a More button holds the volume");
    frame_sized(&mut app, &ctx, 320.0, vec![click(more)]);
    let open = frame_sized(&mut app, &ctx, 320.0, vec![]).expect("tree");
    assert!(
        find_prefix(&open, "Mute")
            .or_else(|| find_prefix(&open, "Unmute"))
            .is_some(),
        "the menu mutes"
    );
    let wide = settled(&mut app, &ctx, 1920.0);
    assert!(volume_icon(&wide).is_some());
}

fn find_prefix(tree: &TreeUpdate, label: &str) -> Option<egui::accesskit::NodeId> {
    tree.nodes
        .iter()
        .find(|(_, node)| {
            node.label()
                .is_some_and(|text| text == label || text.starts_with(&format!("{label}  ·  ")))
        })
        .map(|(id, _)| *id)
}

#[test]
fn a_bar_with_room_has_no_more_button_and_the_slider_folds_below_it() {
    let (mut app, ctx) = app_with(&[]);
    let wide = settled(&mut app, &ctx, 1920.0);
    assert!(bar_node(&wide, "More").is_none());
    assert!(bar_node(&wide, "Volume (%)").is_some());
    let narrow = settled(&mut app, &ctx, 480.0);
    assert!(bar_node(&narrow, "More").is_some());
    assert!(
        bar_node(&narrow, "Volume (%)").is_none(),
        "the slider has folded into the volume icon"
    );
    assert!(volume_icon(&narrow).is_some());
}
