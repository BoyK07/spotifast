use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::runtime::Runtime;
use super::*;

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "spotifast-plugins-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn manifest(id: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nauthor = \"t\"\n\
         description = \"d\"\napi_version = 1\nentry = \"main.lua\"\n"
    )
}

fn write(root: &Path, id: &str, file: &str, text: &str) {
    let path = root.join(id).join(file);
    std::fs::create_dir_all(path.parent().expect("file has a parent")).expect("create dir");
    std::fs::write(path, text).expect("write file");
}

fn plugin(root: &Path, id: &str, lua: &str) {
    write(root, id, "plugin.toml", &manifest(id));
    write(root, id, "main.lua", lua);
}

fn host_for(root: &Path) -> PluginHost {
    let mut host = PluginHost::default();
    host.load_dir(root);
    host
}

fn track(uri: &str, title: &str, playing: bool) -> Snapshot {
    Snapshot {
        uri: uri.into(),
        title: title.into(),
        artists: vec!["Artist".into()],
        album: "Album".into(),
        art_url: None,
        duration_ms: 1000,
        position_ms: 0,
        playing,
        is_episode: false,
    }
}

fn status(host: &PluginHost, id: &str) -> Status {
    host.plugins()
        .find(|info| info.id == id)
        .map(|info| info.status.clone())
        .expect("plugin is listed")
}

fn failure(host: &PluginHost, id: &str) -> String {
    match status(host, id) {
        Status::Failed(error) => error,
        Status::Running => panic!("{id} should have failed"),
    }
}

fn toasts(notices: &[Notice]) -> Vec<&str> {
    notices
        .iter()
        .filter_map(|notice| match notice {
            Notice::Toast { message, .. } => Some(message.as_str()),
            Notice::Disabled { .. } => None,
        })
        .collect()
}

fn runtime(lua: &str) -> Runtime {
    let root = temp_root();
    plugin(&root, "probe", lua);
    Runtime::start("probe", &root.join("probe"), "main.lua").expect("probe starts")
}

#[test]
fn plugins_dir_is_the_config_folder_plugins() {
    let dirs = crate::paths::AppDirs {
        config: PathBuf::from("cfg"),
        state: PathBuf::from("state"),
        cache: PathBuf::from("cache"),
    };
    assert_eq!(plugins_dir(&dirs), Path::new("cfg").join("plugins"));
}

#[test]
fn plugin_host_loads_every_plugin_found_with_its_manifest() {
    let root = temp_root();
    plugin(&root, "alpha", "");
    plugin(&root, "beta", "");
    let host = host_for(&root);
    let ids: Vec<_> = host.plugins().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, ["alpha", "beta"]);
    let alpha = host.plugins().next().expect("alpha");
    assert_eq!(alpha.status, Status::Running);
    assert_eq!(
        alpha.manifest.as_ref().map(|m| m.version.as_str()),
        Some("1.0.0")
    );
}

#[test]
fn plugin_host_with_no_plugins_folder_loads_nothing() {
    let mut host = PluginHost::default();
    host.load_dir(&temp_root().join("missing"));
    assert_eq!(host.plugins().count(), 0);
}

#[test]
fn manifest_with_incompatible_api_version_is_refused_with_a_clear_error() {
    let root = temp_root();
    write(
        &root,
        "future",
        "plugin.toml",
        &manifest("future").replace("api_version = 1", "api_version = 99"),
    );
    write(&root, "future", "main.lua", "");
    let host = host_for(&root);
    let error = failure(&host, "future");
    assert!(error.contains("API version 99"), "{error}");
}

#[test]
fn manifest_missing_a_field_is_refused() {
    let root = temp_root();
    write(
        &root,
        "broken",
        "plugin.toml",
        "id = \"broken\"\nname = \"x\"\n",
    );
    write(&root, "broken", "main.lua", "");
    let host = host_for(&root);
    assert!(failure(&host, "broken").contains("plugin.toml"));
}

#[test]
fn manifest_with_a_bad_id_or_a_mismatching_folder_is_refused() {
    let root = temp_root();
    write(&root, "Bad Id", "plugin.toml", &manifest("Bad Id"));
    write(&root, "folder", "plugin.toml", &manifest("other"));
    write(&root, "folder", "main.lua", "");
    let host = host_for(&root);
    assert!(failure(&host, "Bad Id").contains("invalid id"));
    assert!(failure(&host, "folder").contains("must match"));
}

#[test]
fn manifest_entry_outside_the_plugin_folder_is_refused() {
    let root = temp_root();
    write(
        &root,
        "escape",
        "plugin.toml",
        &manifest("escape").replace("main.lua", "../other/main.lua"),
    );
    write(&root, "other", "main.lua", "");
    let host = host_for(&root);
    assert!(failure(&host, "escape").contains("inside the plugin folder"));
}

#[test]
fn track_changed_reaches_the_plugin_and_its_toast_comes_back() {
    let root = temp_root();
    plugin(
        &root,
        "toaster",
        r#"spotifast.on("track_changed", function(t) spotifast.toast(t.title .. " by " .. t.artists[1]) end)"#,
    );
    let mut host = host_for(&root);
    let notices = host.tick(Some(&track("spotify:track:1", "Song", true)));
    assert_eq!(toasts(&notices), ["Song by Artist"]);
    let again = host.tick(Some(&track("spotify:track:1", "Song", true)));
    assert!(toasts(&again).is_empty(), "same track must not fire again");
    let next = host.tick(Some(&track("spotify:track:2", "Next", true)));
    assert_eq!(toasts(&next), ["Next by Artist"]);
}

#[test]
fn playback_changed_fires_on_pause_and_when_playback_stops() {
    let root = temp_root();
    plugin(
        &root,
        "watcher",
        r#"spotifast.on("playback_changed", function(e) spotifast.toast(tostring(e.playing)) end)"#,
    );
    let mut host = host_for(&root);
    assert_eq!(toasts(&host.tick(Some(&track("u", "T", true)))), ["true"]);
    assert_eq!(toasts(&host.tick(Some(&track("u", "T", false)))), ["false"]);
    assert_eq!(toasts(&host.tick(Some(&track("u", "T", true)))), ["true"]);
    assert_eq!(toasts(&host.tick(None)), ["false"]);
    assert!(toasts(&host.tick(None)).is_empty());
}

#[test]
fn toast_called_while_loading_is_delivered_on_the_first_tick() {
    let root = temp_root();
    plugin(&root, "loud", r#"spotifast.toast("loaded")"#);
    let mut host = host_for(&root);
    assert_eq!(toasts(&host.tick(None)), ["loaded"]);
}

#[test]
fn sandbox_exposes_only_the_safe_libraries() {
    let probe = runtime("");
    let hidden: bool = probe
        .eval(
            "return io == nil and os == nil and package == nil and debug == nil \
             and dofile == nil and loadfile == nil",
        )
        .expect("eval");
    assert!(hidden);
    let present: bool = probe
        .eval(
            "return string ~= nil and table ~= nil and math ~= nil and utf8 ~= nil \
             and coroutine ~= nil",
        )
        .expect("eval");
    assert!(present);
}

#[test]
fn sandbox_refuses_to_load_binary_chunks() {
    let probe = runtime("");
    let refused: bool = probe
        .eval(
            r#"local binary = string.dump(function() return 1 end)
               local chunk = load(binary, "x", "b")
               return chunk == nil"#,
        )
        .expect("eval");
    assert!(refused);
    let text: i64 = probe.eval(r#"return load("return 7")()"#).expect("eval");
    assert_eq!(text, 7);
}

#[test]
fn require_loads_modules_inside_the_plugin_folder_only() {
    let root = temp_root();
    plugin(
        &root,
        "modular",
        r#"local util = require("lib.util")
           spotifast.on("track_changed", function() spotifast.toast(util.greet()) end)"#,
    );
    write(
        &root,
        "modular",
        "lib/util.lua",
        "return { greet = function() return 'hi' end }",
    );
    let mut host = host_for(&root);
    assert_eq!(status(&host, "modular"), Status::Running);
    assert_eq!(toasts(&host.tick(Some(&track("u", "T", true)))), ["hi"]);

    for escape in ["../probe", "..", "a/../../b", "/etc/passwd", "C:\\x"] {
        let root = temp_root();
        plugin(&root, "probe", &format!("require({escape:?})"));
        let host = host_for(&root);
        assert!(
            matches!(status(&host, "probe"), Status::Failed(_)),
            "{escape} must not load"
        );
    }
}

#[test]
fn instruction_budget_stops_an_endless_loop_and_only_that_plugin() {
    let root = temp_root();
    plugin(
        &root,
        "spinner",
        r#"spotifast.on("track_changed", function() while true do end end)"#,
    );
    plugin(
        &root,
        "steady",
        r#"spotifast.on("track_changed", function() spotifast.toast("ok") end)"#,
    );
    let mut host = host_for(&root);
    let notices = host.tick(Some(&track("u", "T", true)));
    assert!(failure(&host, "spinner").contains("instruction budget"));
    assert_eq!(status(&host, "steady"), Status::Running);
    assert_eq!(toasts(&notices), ["ok"]);
    assert!(notices.iter().any(|notice| matches!(
        notice,
        Notice::Disabled { plugin, .. } if plugin == "spinner"
    )));
    let later = host.tick(Some(&track("v", "T2", true)));
    assert!(later.iter().all(|notice| matches!(
        notice,
        Notice::Toast { plugin, .. } if plugin == "steady"
    )));
}

#[test]
fn endless_loop_while_loading_fails_the_plugin_instead_of_hanging() {
    let root = temp_root();
    plugin(&root, "stuck", "while true do end");
    let host = host_for(&root);
    assert!(failure(&host, "stuck").contains("instruction budget"));
}

#[test]
fn memory_limit_stops_a_plugin_that_allocates_too_much() {
    let root = temp_root();
    plugin(
        &root,
        "hungry",
        r#"spotifast.on("track_changed", function() local s = "x" for _ = 1, 30 do s = s .. s end end)"#,
    );
    let mut host = host_for(&root);
    assert_eq!(status(&host, "hungry"), Status::Running);
    host.tick(Some(&track("u", "T", true)));
    let error = failure(&host, "hungry");
    assert!(error.contains("memory"), "{error}");
}

#[test]
fn pcall_cannot_swallow_an_exhausted_budget() {
    let root = temp_root();
    plugin(
        &root,
        "defiant",
        r#"spotifast.on("track_changed", function()
             while true do pcall(function() while true do end end) end
           end)"#,
    );
    plugin(
        &root,
        "xpcaller",
        r#"spotifast.on("track_changed", function()
             while true do xpcall(function() while true do end end, function() end) end
           end)"#,
    );
    plugin(
        &root,
        "coroutiner",
        r#"spotifast.on("track_changed", function()
             while true do
               local co = coroutine.create(function() while true do end end)
               coroutine.resume(co)
             end
           end)"#,
    );
    plugin(
        &root,
        "wrapper",
        r#"spotifast.on("track_changed", function()
             while true do
               local spin = coroutine.wrap(function() while true do end end)
               pcall(spin)
             end
           end)"#,
    );
    let mut host = host_for(&root);
    let started = std::time::Instant::now();
    host.tick(Some(&track("u", "T", true)));
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert!(failure(&host, "defiant").contains("instruction budget"));
    assert!(failure(&host, "xpcaller").contains("instruction budget"));
    assert!(failure(&host, "coroutiner").contains("instruction budget"));
    assert!(failure(&host, "wrapper").contains("instruction budget"));
}

#[test]
fn pattern_and_rep_calls_that_could_stall_the_ui_are_refused() {
    let probe = runtime("");
    for call in [
        r#"return ("a"):rep(100 * 1024 * 1024)"#,
        r#"return ("ab"):rep(3 * 1024 * 1024, "-")"#,
        r#"return string.find(string.rep("a", 40000), "a")"#,
        r#"return string.match("a", string.rep("a", 300))"#,
        r#"return string.gsub("a", ("a?"):rep(20), "")"#,
        r#"return string.gmatch(string.rep("a", 40000), "a")"#,
    ] {
        let result: Result<mlua::Value, String> = probe.eval(call);
        assert!(result.is_err(), "{call} must be refused");
    }
    for call in [
        r#"return string.find(string.rep("a", 5000), ".-x")"#,
        r#"return string.match("x", "%bxy")"#,
        r#"return string.find("x", "%f[%a]")"#,
        r#"return string.gsub("x", "a*b*c*d*", "")"#,
        r#"return string.find(string.rep("a", 1000), "a-b-")"#,
        r#"return string.find(string.rep("a", 1000), "a-b-", 1, false)"#,
        r#"return string.match("aa", "(a)%1")"#,
        r#"return string.find(string.rep("a", 300), string.rep("b", 300), 1, true)"#,
        r#"return string.find(12345, string.rep("1", 300))"#,
        r#"return string.gmatch(string.rep("a", 5000), "a")"#,
        r#"return string.gsub("abc", "b", string.rep("r", 300))"#,
    ] {
        let error = probe.eval::<mlua::Value>(call).expect_err(call);
        assert!(error.contains("plugin sandbox"), "{call}: {error}");
    }
    let tiers: bool = probe
        .eval(
            r#"local small = string.rep("a", 256)
               local medium = string.rep("a", 4096)
               return string.find(small, ".-.-.-x") == nil
                 and string.find(medium, ".-x") == nil
                 and string.find(12345, "3") == 3"#,
        )
        .expect("allowed tiers run");
    assert!(tiers);
    let fine: String = probe
        .eval(r#"return ("ab"):rep(3, "-") .. ("x-y"):match("(%a)-") .. ("a.b"):gsub("%.", "!")"#)
        .expect("ordinary calls still work");
    assert_eq!(fine, "ab-ab-abxa!b");
}

#[test]
fn worst_case_pattern_on_a_small_subject_is_fast_and_plain_find_stays_allowed() {
    let probe = runtime("");
    let started = std::time::Instant::now();
    let none: bool = probe
        .eval(r#"return string.find(string.rep("a", 256), ".-.-.-x") == nil"#)
        .expect("small subject with two quantifiers runs");
    assert!(none);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    let at: i64 = probe
        .eval(r#"return string.find(string.rep("a", 100000) .. "b.c", "b.c", 1, true)"#)
        .expect("plain find on a long subject");
    assert_eq!(at, 100001);
}

#[test]
fn json_and_text_helpers_replace_heavy_patterns() {
    let probe = runtime("");
    let title: String = probe
        .eval(r#"return spotifast.json.decode('{"a":{"b":["x","y"]}}').a.b[2]"#)
        .expect("decode");
    assert_eq!(title, "y");
    let encoded: String = probe
        .eval(r#"return spotifast.json.encode({ n = 1 })"#)
        .expect("encode");
    assert_eq!(encoded, r#"{"n":1}"#);
    let parts: String = probe
        .eval(r#"return table.concat(spotifast.text.split("a,b,,c", ","), "|")"#)
        .expect("split");
    assert_eq!(parts, "a|b||c");
    assert!(
        probe
            .eval::<mlua::Value>(r#"return spotifast.json.decode("{")"#)
            .is_err()
    );
    assert!(
        probe
            .eval::<mlua::Value>(r#"return spotifast.json.decode(string.rep(" ", 300000))"#)
            .is_err()
    );
    assert!(
        probe
            .eval::<mlua::Value>(r#"return spotifast.text.split("a", "")"#)
            .is_err()
    );
}

#[test]
fn finalizers_and_huge_table_moves_are_refused() {
    let probe = runtime("");
    for call in [
        r#"return setmetatable({}, { __gc = function() while true do end end })"#,
        r#"return table.move({}, 1, 1 << 40, 1, {})"#,
    ] {
        let error = probe.eval::<mlua::Value>(call).expect_err(call);
        assert!(error.contains("plugin sandbox"), "{call}: {error}");
    }
    let ok: bool = probe
        .eval(r#"local t = table.move({ 1, 2, 3 }, 1, 3, 1, {}); return #t == 3 and getmetatable(setmetatable({}, {})) ~= nil"#)
        .expect("ordinary use works");
    assert!(ok);
}

#[test]
fn lua_error_disables_only_the_failing_plugin_and_reports_it() {
    let root = temp_root();
    plugin(
        &root,
        "faulty",
        r#"spotifast.on("track_changed", function() error("boom") end)"#,
    );
    plugin(
        &root,
        "fine",
        r#"spotifast.on("track_changed", function(t) spotifast.toast(t.title) end)"#,
    );
    let mut host = host_for(&root);
    let notices = host.tick(Some(&track("u", "T", true)));
    assert!(failure(&host, "faulty").contains("boom"));
    assert_eq!(toasts(&notices), ["T"]);
    assert!(notices.iter().any(|notice| matches!(
        notice,
        Notice::Disabled { plugin, error } if plugin == "faulty" && error.contains("boom")
    )));
}

#[test]
fn syntax_error_and_unknown_event_fail_the_plugin_at_load() {
    let root = temp_root();
    plugin(&root, "syntax", "this is not lua");
    plugin(&root, "unknown", r#"spotifast.on("nope", function() end)"#);
    let mut host = host_for(&root);
    assert!(matches!(status(&host, "syntax"), Status::Failed(_)));
    assert!(failure(&host, "unknown").contains("unknown event"));
    let notices = host.tick(None);
    assert_eq!(notices.len(), 2, "load failures are reported once");
    assert!(host.tick(None).is_empty());
}

#[test]
fn example_hello_plugin_toasts_the_new_track_title() {
    let mut host = PluginHost::default();
    host.load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins"));
    assert_eq!(status(&host, "hello"), Status::Running);
    let notices = host.tick(Some(&track("spotify:track:1", "Blue Monday", true)));
    assert_eq!(toasts(&notices), ["Now playing: Blue Monday"]);
}

#[test]
fn app_with_a_plugin_loaded_draws_a_frame_and_shows_its_toast() {
    use crate::app::{App, AppOptions};
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    let root = temp_root();
    let config = root.join("config");
    plugin(
        &config.join("plugins"),
        "tick",
        r#"spotifast.on("track_changed", function(t) spotifast.toast("saw " .. t.title) end)"#,
    );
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
    for _ in 0..2 {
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
        tick(&mut app);
    }
    assert!(
        app.plugins
            .plugins()
            .all(|info| info.status == Status::Running)
    );
    assert!(
        app.toasts
            .iter()
            .any(|toast| toast.message.starts_with("saw ")),
        "demo playback should reach the plugin"
    );
}
