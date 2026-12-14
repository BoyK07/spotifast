use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::local::Local;
use super::player::Link;
use super::runtime::Runtime;
use super::storage::WRITE_DELAY;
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
        lyrics_shift_ms: 0,
        playing,
        is_episode: false,
        shuffle: false,
        repeat: Repeat::Off,
        volume_percent: 50,
        device: Some("Desk".into()),
    }
}

fn seen(now: Option<Snapshot>) -> Observation {
    Observation {
        now,
        ..Observation::default()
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
        Status::Running | Status::Disabled => panic!("{id} should have failed"),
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
    Runtime::start(
        "probe",
        &root.join("probe"),
        "main.lua",
        &Link::default(),
        &Local::default(),
    )
    .expect("probe starts")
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
fn plugin_host_skips_folders_with_neither_manifest_nor_lua_but_reports_a_lua_folder() {
    let root = temp_root();
    write(&root, "docs", "guide.md", "text");
    write(&root, "lonely", "main.lua", "");
    plugin(&root, "fine", "");
    let host = host_for(&root);
    let ids: Vec<_> = host.plugins().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, ["fine", "lonely"]);
    assert!(failure(&host, "lonely").contains("plugin.toml"));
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
fn reload_of_a_plugin_is_not_blocked_by_a_mismatching_folder_claiming_its_id() {
    let root = temp_root();
    plugin(&root, "lyrics", "-- ok");
    write(&root, "lyrics-backup", "plugin.toml", &manifest("lyrics"));
    write(&root, "lyrics-backup", "main.lua", "");
    let mut host = host_for(&root);
    host.reload("lyrics");
    assert_eq!(status(&host, "lyrics"), Status::Running);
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
    let notices = host.tick(seen(Some(track("spotify:track:1", "Song", true))));
    assert_eq!(toasts(&notices), ["Song by Artist"]);
    let again = host.tick(seen(Some(track("spotify:track:1", "Song", true))));
    assert!(toasts(&again).is_empty(), "same track must not fire again");
    let next = host.tick(seen(Some(track("spotify:track:2", "Next", true))));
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
    assert_eq!(
        toasts(&host.tick(seen(Some(track("u", "T", true))))),
        ["true"]
    );
    assert_eq!(
        toasts(&host.tick(seen(Some(track("u", "T", false))))),
        ["false"]
    );
    assert_eq!(
        toasts(&host.tick(seen(Some(track("u", "T", true))))),
        ["true"]
    );
    assert_eq!(toasts(&host.tick(seen(None))), ["false"]);
    assert!(toasts(&host.tick(seen(None))).is_empty());
}

#[test]
fn toast_called_while_loading_is_delivered_on_the_first_tick() {
    let root = temp_root();
    plugin(&root, "loud", r#"spotifast.toast("loaded")"#);
    let mut host = host_for(&root);
    assert_eq!(toasts(&host.tick(seen(None))), ["loaded"]);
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
    assert_eq!(
        toasts(&host.tick(seen(Some(track("u", "T", true))))),
        ["hi"]
    );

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
    let notices = host.tick(seen(Some(track("u", "T", true))));
    assert!(failure(&host, "spinner").contains("instruction budget"));
    assert_eq!(status(&host, "steady"), Status::Running);
    assert_eq!(toasts(&notices), ["ok"]);
    assert!(notices.iter().any(|notice| matches!(
        notice,
        Notice::Disabled { plugin, .. } if plugin == "spinner"
    )));
    let later = host.tick(seen(Some(track("v", "T2", true))));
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
    host.tick(seen(Some(track("u", "T", true))));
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
    host.tick(seen(Some(track("u", "T", true))));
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
    let notices = host.tick(seen(Some(track("u", "T", true))));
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
    let notices = host.tick(seen(None));
    assert_eq!(notices.len(), 2, "load failures are reported once");
    assert!(host.tick(seen(None)).is_empty());
}

#[test]
fn example_hello_plugin_toasts_the_new_track_title() {
    let mut host = PluginHost::default();
    host.load_dir(&fixtures_dir());
    assert_eq!(status(&host, "hello"), Status::Running);
    let notices = host.tick(seen(Some(track("spotify:track:1", "Blue Monday", true))));
    assert_eq!(toasts(&notices), ["Now playing: Blue Monday"]);
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugins/fixtures")
}

#[test]
fn shipped_plugins_folder_loads_the_starter_set_and_nothing_else() {
    let mut host = PluginHost::default();
    host.load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins"));
    let mut ids: Vec<String> = host.plugins().map(|info| info.id.clone()).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            "cover-backdrop",
            "hide-milkdrop",
            "keep-playing",
            "lumen-lyrics",
            "mini-lyrics",
            "nvidia-resize-fix",
            "pip-lyrics",
            "profiles",
            "spotify-dj"
        ]
    );
    for id in &ids {
        assert_eq!(status(&host, id), Status::Running, "{id}");
    }
}

fn copy_example(name: &str, to: &Path) {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("create dir");
        for entry in std::fs::read_dir(from).expect("read dir") {
            let entry = entry.expect("entry");
            let target = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).expect("copy file");
            }
        }
    }
    copy(&fixtures_dir().join(name), &to.join(name));
}

/// Every ```lua block of the plugin author docs, with the file it is in.
fn author_doc_examples() -> Vec<(PathBuf, String)> {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins");
    let mut files = vec![docs.join("README.md")];
    for entry in std::fs::read_dir(docs.join("docs")).expect("docs folder") {
        files.push(entry.expect("entry").path());
    }
    let mut examples = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("read doc");
        let mut block: Option<String> = None;
        for line in text.lines() {
            match (&mut block, line.trim_end()) {
                (None, "```lua") => block = Some(String::new()),
                (Some(_), "```") => examples.extend(block.take().map(|b| (file.clone(), b))),
                (Some(source), code) => {
                    source.push_str(code);
                    source.push('\n');
                }
                (None, _) => {}
            }
        }
    }
    examples
}

#[test]
fn author_docs_lua_examples_are_valid_lua() {
    let checker = runtime("");
    let examples = author_doc_examples();
    let broken: Vec<String> = examples
        .iter()
        .filter_map(|(file, source)| {
            let probe = format!(
                "local chunk, err = load([==[{source}]==]) if chunk then return '' end return err"
            );
            let verdict: String = checker.eval(&probe).expect("probe runs");
            (!verdict.is_empty()).then(|| format!("{}: {verdict}", file.display()))
        })
        .collect();
    assert!(broken.is_empty(), "{}", broken.join("\n"));
    assert!(
        examples.len() > 40,
        "found only {} examples",
        examples.len()
    );
}

#[test]
fn author_docs_show_every_public_function_in_an_example() {
    let examples: String = author_doc_examples()
        .into_iter()
        .map(|(_, source)| source)
        .collect();
    let api = [
        "spotifast.on(",
        "spotifast.toast(",
        "spotifast.hide(",
        "spotifast.log(",
        "spotifast.json.decode(",
        "spotifast.json.encode(",
        "spotifast.text.split(",
        "spotifast.now_playing(",
        "spotifast.queue(",
        "spotifast.lyrics(",
        "spotifast.cover_palette(",
        "spotifast.backdrop(",
        "spotifast.theme(",
        "spotifast.window(",
        "spotifast.play(",
        "spotifast.pause(",
        "spotifast.toggle_play(",
        "spotifast.next(",
        "spotifast.previous(",
        "spotifast.seek(",
        "spotifast.set_volume(",
        "spotifast.set_shuffle(",
        "spotifast.set_repeat(",
        "spotifast.add_to_queue(",
        "spotifast.play_uri(",
        "spotifast.theme.set(",
        "spotifast.theme.reset(",
        "spotifast.theme.get(",
        "spotifast.storage.get(",
        "spotifast.storage.set(",
        "spotifast.storage.delete(",
        "spotifast.storage.keys(",
        "spotifast.storage.limit_bytes",
        "spotifast.settings.get(",
        "spotifast.settings.all(",
        "spotifast.http.get(",
        "spotifast.http.post(",
        "spotifast.gpu.native_present(",
        "spotifast.enable(",
        "spotifast.dj.play(",
        "spotifast.dj.next_set(",
        "spotifast.dj.state(",
        "spotifast.overlay(",
        "spotifast.panel.set(",
        "spotifast.panel.open(",
        "spotifast.panel.close(",
        "spotifast.panel.toggle(",
        "spotifast.panel.is_open(",
        "spotifast.page.set(",
        "spotifast.page.open(",
        "spotifast.mini.set(",
        "spotifast.mini.open(",
        "spotifast.mini.close(",
        "spotifast.mini.toggle(",
        "spotifast.mini.is_open(",
        "spotifast.pip.set(",
        "spotifast.pip.open(",
        "spotifast.pip.close(",
        "spotifast.pip.toggle(",
        "spotifast.pip.is_open(",
        "spotifast.button.playbar(",
        "spotifast.button.topbar(",
        "spotifast.menu.track(",
        "spotifast.menu.context(",
        "spotifast.shortcut(",
        "spotifast.dialog.message(",
        "spotifast.dialog.confirm(",
        "spotifast.dialog.input(",
        "spotifast.slot.wrap(",
        "spotifast.slot.replace(",
        "spotifast.anim.to(",
        "spotifast.anim.set(",
        "spotifast.request_repaint(",
        "spotifast.api_version",
        "require(",
        ":label(",
        ":button(",
        ":toggle(",
        ":slider(",
        ":text_input(",
        ":space(",
        ":separator(",
        ":size(",
        ":pointer(",
        ":allocate(",
        ":hit(",
        ":horizontal(",
        ":vertical(",
        ":scroll(",
        ":rect(",
        ":rect_stroke(",
        ":circle(",
        ":circle_stroke(",
        ":line(",
        ":gradient(",
        ":text(",
        ":text_size(",
        ":fade(",
        ":shadow(",
        ":wash(",
        ":image(",
        ":clip(",
        ":opacity(",
    ];
    let missing: Vec<_> = api
        .iter()
        .filter(|name| !examples.contains(**name))
        .collect();
    assert!(missing.is_empty(), "no example uses {missing:?}");
}

#[test]
fn example_listening_log_plugin_counts_tracks_follows_its_settings_and_registers_a_panel() {
    let root = temp_root();
    copy_example("listening-log", &root);
    let mut host = host_for(&root);
    host.set_storage_dir(root.join("storage"));
    assert_eq!(status(&host, "listening-log"), Status::Running);
    host.set_setting("listening-log", "goal", &serde_json::json!(2));

    let first = host.tick(seen(Some(track("spotify:track:1", "One", true))));
    assert!(toasts(&first).is_empty());
    let second = host.tick(seen(Some(track("spotify:track:2", "Two", true))));
    assert_eq!(toasts(&second), ["Goal reached: 2 tracks this session"]);

    let saved = host.take_unsaved_storage(true);
    assert_eq!(saved.len(), 1);
    let stored: serde_json::Value = serde_json::from_str(&saved[0].1).expect("storage is JSON");
    assert_eq!(stored["total"], 2);
    assert_eq!(stored["recent"][0]["title"], "Two");
    assert_eq!(stored["recent"][1]["artist"], "Artist");

    assert!(
        host.find_shortcut(egui::Key::J, true, false, true)
            .is_some(),
        "the shortcut is registered"
    );
    assert!(host.panel_title().is_none());
    host.press_button("listening-log", 0);
    assert_eq!(host.panel_title().as_deref(), Some("Listening log"));
}

#[test]
fn example_listening_log_panel_draws_in_a_frame_without_failing() {
    use crate::app::{App, AppOptions};
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    let root = temp_root();
    let config = root.join("config");
    copy_example("listening-log", &config.join("plugins"));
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
    for frame in 0..4 {
        if frame == 1 {
            app.plugins.press_button("listening-log", 0);
        }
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
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    assert!(app.plugins.panel_open());
    assert!(
        app.plugins
            .plugins()
            .all(|info| info.status == Status::Running),
        "the panel callback ran without an error"
    );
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

fn full_observation() -> Observation {
    Observation {
        now: Some(track("spotify:track:1", "Song", true)),
        queue: vec![
            QueueItem {
                uri: "spotify:track:2".into(),
                title: "Next".into(),
                subtitle: "Artist".into(),
                duration_ms: 2000,
                is_episode: false,
            },
            QueueItem {
                uri: "spotify:episode:3".into(),
                title: "Talk".into(),
                subtitle: "Show".into(),
                duration_ms: 3000,
                is_episode: true,
            },
        ],
        lyrics: Some(LyricsView {
            uri: "spotify:track:1".into(),
            synced: true,
            instrumental: false,
            lines: vec![
                LyricLine {
                    at_ms: Some(500),
                    text: "first".into(),
                },
                LyricLine {
                    at_ms: None,
                    text: "second".into(),
                },
            ],
        }),
        cover_palette: Some(vec![[255, 0, 16], [0, 0, 0]]),
        theme: Theme {
            dark: true,
            colors: vec![("accent", [0x1d, 0xb9, 0x54, 0xff])],
        },
        window: Window::Mini,
        dj: DjView::default(),
        provenance: Provenance::default(),
    }
}

fn linked(observation: Observation) -> (Runtime, Link) {
    let root = temp_root();
    plugin(&root, "probe", "");
    let link = Link::default();
    link.observe(observation);
    let runtime = Runtime::start(
        "probe",
        &root.join("probe"),
        "main.lua",
        &link,
        &Local::default(),
    )
    .expect("probe starts");
    (runtime, link)
}

fn eval_string(runtime: &Runtime, source: &str) -> String {
    runtime.eval(source).expect(source)
}

#[test]
fn now_playing_getter_gives_a_plain_table_with_only_playback_fields() {
    let mut observation = full_observation();
    if let Some(now) = observation.now.as_mut() {
        now.art_url = Some("https://i.scdn.co/image/x".into());
    }
    let (runtime, _) = linked(observation);
    let keys = eval_string(
        &runtime,
        r#"local keys = {}
           for key in pairs(spotifast.now_playing()) do keys[#keys + 1] = key end
           table.sort(keys)
           return table.concat(keys, ",")"#,
    );
    assert_eq!(
        keys,
        "album,art_url,artists,device,duration_ms,is_episode,lyrics_position_ms,playing,\
         position_ms,repeat_mode,shuffle,title,uri,volume"
    );
    let line = eval_string(
        &runtime,
        r#"local t = spotifast.now_playing()
           return table.concat({ t.title, t.artists[1], t.album, t.device, t.repeat_mode,
             tostring(t.shuffle), tostring(t.playing), t.volume, t.duration_ms }, "|")"#,
    );
    assert_eq!(line, "Song|Artist|Album|Desk|off|false|true|50|1000");
}

#[test]
fn lyrics_position_trails_the_position_by_the_shift_and_never_goes_below_zero() {
    for (shift, position, expected) in [
        (0, 5000, 5000),
        // Output delay plus a positive offset: the lyrics come later.
        (250, 5000, 4750),
        // A negative offset beyond the delay: the lyrics come earlier.
        (-300, 5000, 5300),
        (900, 400, 0),
    ] {
        let mut observation = full_observation();
        if let Some(now) = observation.now.as_mut() {
            now.playing = false;
            now.duration_ms = 600_000;
            now.position_ms = position;
            now.lyrics_shift_ms = shift;
        }
        let (runtime, _) = linked(observation);
        let read = eval_string(
            &runtime,
            "local t = spotifast.now_playing() return t.position_ms .. '|' .. t.lyrics_position_ms",
        );
        assert_eq!(read, format!("{position}|{expected}"), "shift {shift}");
    }
}

#[test]
fn now_playing_position_keeps_counting_while_the_track_plays() {
    let mut observation = full_observation();
    if let Some(now) = observation.now.as_mut() {
        now.duration_ms = 600_000;
        now.position_ms = 1000;
    }
    let (runtime, link) = linked(observation.clone());
    let read = |runtime: &Runtime| -> u32 {
        runtime
            .eval("return spotifast.now_playing().position_ms")
            .expect("position")
    };
    let first = read(&runtime);
    std::thread::sleep(std::time::Duration::from_millis(150));
    let later = read(&runtime);
    assert!(
        later >= first + 140 && later < first + 1000,
        "{first} -> {later}"
    );

    if let Some(now) = observation.now.as_mut() {
        now.playing = false;
    }
    link.observe(observation);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(read(&runtime), 1000, "a paused track stays where it is");
}

#[test]
fn now_playing_getter_is_nil_while_nothing_plays() {
    let (runtime, _) = linked(Observation::default());
    let nothing: bool = runtime
        .eval(
            "return spotifast.now_playing() == nil and spotifast.lyrics() == nil \
             and spotifast.cover_palette() == nil",
        )
        .expect("getters run");
    assert!(nothing);
}

#[test]
fn queue_getter_lists_the_upcoming_items() {
    let (runtime, _) = linked(full_observation());
    let line = eval_string(
        &runtime,
        r#"local q = spotifast.queue()
           return #q .. "|" .. q[1].title .. "|" .. q[2].uri .. "|" .. tostring(q[2].is_episode)
             .. "|" .. q[1].subtitle .. "|" .. q[1].duration_ms"#,
    );
    assert_eq!(line, "2|Next|spotify:episode:3|true|Artist|2000");
    let (empty, _) = linked(Observation::default());
    let count: i64 = empty.eval("return #spotifast.queue()").expect("runs");
    assert_eq!(count, 0);
}

#[test]
fn lyrics_getter_gives_lines_with_timestamps() {
    let (runtime, _) = linked(full_observation());
    let line = eval_string(
        &runtime,
        r#"local l = spotifast.lyrics()
           return l.uri .. "|" .. tostring(l.synced) .. "|" .. #l.lines .. "|"
             .. l.lines[1].at_ms .. "|" .. l.lines[1].text .. "|" .. tostring(l.lines[2].at_ms)"#,
    );
    assert_eq!(line, "spotify:track:1|true|2|500|first|nil");
}

#[test]
fn cover_palette_getter_gives_hex_colours_dominant_first() {
    let (runtime, _) = linked(full_observation());
    let line = eval_string(
        &runtime,
        r##"local p = spotifast.cover_palette()
            return #p .. p[1] .. p[2]"##,
    );
    assert_eq!(line, "2#ff0010#000000");
}

#[test]
fn theme_and_window_getters_report_the_app_look() {
    let (runtime, _) = linked(full_observation());
    let line = eval_string(
        &runtime,
        r#"local t = spotifast.theme()
           return tostring(t.dark) .. t.accent .. spotifast.window()"#,
    );
    assert_eq!(line, "true#1db954ffmini");
}

#[test]
fn control_functions_queue_requests_without_new_actions() {
    let (runtime, link) = linked(full_observation());
    runtime
        .eval::<()>(
            r#"spotifast.toggle_play()
               spotifast.next()
               spotifast.previous()
               spotifast.seek(1234)
               spotifast.set_volume(150)
               spotifast.set_shuffle(true)
               spotifast.set_repeat("track")
               spotifast.add_to_queue("spotify:track:9", "Nine")
               spotifast.add_to_queue("spotify:track:8")
               spotifast.play_uri("spotify:album:7")"#,
        )
        .expect("controls run");
    assert_eq!(
        link.take_controls(),
        vec![
            Control::TogglePlay,
            Control::Next,
            Control::Previous,
            Control::Seek(1234),
            Control::SetVolume(100),
            Control::SetShuffle(true),
            Control::SetRepeat(Repeat::Track),
            Control::AddToQueue {
                uri: "spotify:track:9".into(),
                label: "Nine".into()
            },
            Control::AddToQueue {
                uri: "spotify:track:8".into(),
                label: "spotify:track:8".into()
            },
            Control::PlayUri("spotify:album:7".into()),
        ]
    );
    assert!(link.take_controls().is_empty());
}

#[test]
fn play_and_pause_only_toggle_when_the_state_differs() {
    let (runtime, link) = linked(full_observation());
    runtime.eval::<()>("spotifast.play()").expect("play");
    assert!(link.take_controls().is_empty(), "already playing");
    runtime
        .eval::<()>("spotifast.pause() spotifast.pause()")
        .expect("pause");
    assert_eq!(link.take_controls(), [Control::TogglePlay]);
    let paused: bool = runtime
        .eval("return spotifast.now_playing().playing == false")
        .expect("getter reflects the pause");
    assert!(paused);
    runtime.eval::<()>("spotifast.play()").expect("play");
    assert_eq!(link.take_controls(), [Control::TogglePlay]);
}

#[test]
fn control_functions_reject_bad_arguments() {
    let (runtime, link) = linked(full_observation());
    for call in [
        r#"spotifast.set_repeat("sometimes")"#,
        r#"spotifast.add_to_queue("https://example.com/x")"#,
        r#"spotifast.play_uri("file:///etc/passwd")"#,
        r#"spotifast.seek("soon")"#,
    ] {
        assert!(runtime.eval::<()>(call).is_err(), "{call}");
    }
    assert!(link.take_controls().is_empty());
}

#[test]
fn a_plugin_cannot_flood_the_control_queue() {
    let (runtime, link) = linked(full_observation());
    runtime
        .eval::<()>("for _ = 1, 500 do spotifast.next() end")
        .expect("loop runs");
    assert_eq!(link.take_controls().len(), 32);
}

#[test]
fn every_control_maps_to_an_existing_app_action() {
    use crate::model::Action;
    assert!(matches!(
        control_action(Control::TogglePlay),
        Action::TogglePlay
    ));
    assert!(matches!(control_action(Control::Next), Action::Next));
    assert!(matches!(
        control_action(Control::Previous),
        Action::Previous
    ));
    assert!(matches!(control_action(Control::Seek(5)), Action::Seek(5)));
    assert!(matches!(
        control_action(Control::SetVolume(7)),
        Action::SetVolume(7)
    ));
    assert!(matches!(
        control_action(Control::SetShuffle(true)),
        Action::SetShuffle(true)
    ));
    assert!(matches!(
        control_action(Control::SetRepeat(Repeat::Context)),
        Action::SetRepeat(crate::player::RepeatMode::Context)
    ));
    assert!(matches!(
        control_action(Control::AddToQueue {
            uri: "u".into(),
            label: "l".into()
        }),
        Action::AddToQueue { .. }
    ));
    assert!(matches!(
        control_action(Control::PlayUri("spotify:track:1".into())),
        Action::PlayUris { index: 0, .. }
    ));
    assert!(matches!(
        control_action(Control::PlayUri("spotify:playlist:1".into())),
        Action::PlayContext { .. }
    ));
}

#[test]
fn plugin_host_hands_controls_asked_during_a_tick_to_the_app() {
    let root = temp_root();
    plugin(
        &root,
        "skipper",
        r#"spotifast.on("track_changed", function() spotifast.next() end)"#,
    );
    let mut host = host_for(&root);
    host.tick(seen(Some(track("u", "T", true))));
    assert_eq!(host.take_controls(), [Control::Next]);
    assert!(host.take_controls().is_empty());
}

/// A host with one plugin that toasts `event:key=value,...` (sorted keys)
/// for every listed event.
fn probing_host(root: &Path, events: &[&str]) -> PluginHost {
    let handlers: String = events
        .iter()
        .map(|event| {
            format!(
                "spotifast.on(\"{event}\", function(e) \
                 local keys = {{}} \
                 for k, v in pairs(e) do keys[#keys + 1] = k .. \"=\" .. tostring(v) end \
                 table.sort(keys) \
                 spotifast.toast(\"{event}:\" .. table.concat(keys, \",\")) end)\n"
            )
        })
        .collect();
    plugin(root, "probe", &handlers);
    host_for(root)
}

fn messages(notices: Vec<Notice>) -> Vec<String> {
    toasts(&notices).into_iter().map(str::to_owned).collect()
}

fn ms(millis: u64) -> std::time::Duration {
    std::time::Duration::from_millis(millis)
}

#[test]
fn position_event_is_throttled_and_silent_while_paused() {
    let root = temp_root();
    let mut host = probing_host(&root, &["position"]);
    let start = std::time::Instant::now();
    let mut moving = track("u", "T", true);
    moving.position_ms = 100;
    let first = host.tick_at(seen(Some(moving.clone())), start);
    assert_eq!(
        messages(first),
        ["position:duration_ms=1000,position_ms=100"]
    );
    assert!(
        host.tick_at(seen(Some(moving.clone())), start + ms(100))
            .is_empty()
    );
    assert_eq!(
        host.tick_at(seen(Some(moving.clone())), start + ms(260))
            .len(),
        1
    );
    let paused = track("u", "T", false);
    assert!(
        host.tick_at(seen(Some(paused.clone())), start + ms(600))
            .is_empty()
    );
    assert!(host.tick_at(seen(Some(paused)), start + ms(900)).is_empty());
    assert_eq!(host.tick_at(seen(Some(moving)), start + ms(901)).len(), 1);
}

#[test]
fn position_interval_is_configurable_with_a_floor() {
    let root = temp_root();
    let mut host = probing_host(&root, &["position"]);
    host.set_position_interval(ms(1000));
    let start = std::time::Instant::now();
    let now = track("u", "T", true);
    assert_eq!(host.tick_at(seen(Some(now.clone())), start).len(), 1);
    assert!(
        host.tick_at(seen(Some(now.clone())), start + ms(900))
            .is_empty()
    );
    assert_eq!(
        host.tick_at(seen(Some(now.clone())), start + ms(1000))
            .len(),
        1
    );
    host.set_position_interval(std::time::Duration::ZERO);
    let later = start + ms(5000);
    assert_eq!(host.tick_at(seen(Some(now.clone())), later).len(), 1);
    assert!(
        host.tick_at(seen(Some(now)), later + ms(10)).is_empty(),
        "a zero interval is raised to the floor"
    );
}

#[test]
fn track_changed_payload_is_the_full_playback_snapshot() {
    let root = temp_root();
    let mut host = probing_host(&root, &["track_changed"]);
    let notices = host.tick(seen(Some(track("spotify:track:1", "Song", true))));
    let message = messages(notices).remove(0);
    assert!(message.contains("lyrics_position_ms=0"), "{message}");
    assert!(message.contains("title=Song"), "{message}");
}

#[test]
fn queue_changed_fires_when_the_upcoming_songs_change() {
    let root = temp_root();
    let mut host = probing_host(&root, &["queue_changed"]);
    let mut observation = full_observation();
    assert_eq!(
        messages(host.tick(observation.clone())),
        ["queue_changed:count=2"]
    );
    assert!(host.tick(observation.clone()).is_empty());
    observation.queue.pop();
    assert_eq!(
        messages(host.tick(observation.clone())),
        ["queue_changed:count=1"]
    );
    observation.queue[0].uri = "spotify:track:5".into();
    assert_eq!(messages(host.tick(observation)).len(), 1);
}

#[test]
fn lyrics_loaded_fires_once_per_track_when_lyrics_arrive() {
    let root = temp_root();
    let mut host = probing_host(&root, &["lyrics_loaded"]);
    let mut observation = Observation::default();
    assert!(host.tick(observation.clone()).is_empty());
    observation.lyrics = full_observation().lyrics;
    assert_eq!(
        messages(host.tick(observation.clone())),
        ["lyrics_loaded:instrumental=false,lines=2,synced=true,uri=spotify:track:1"]
    );
    assert!(host.tick(observation.clone()).is_empty());
    observation.lyrics = None;
    host.tick(observation.clone());
    observation.lyrics = full_observation().lyrics;
    assert_eq!(host.tick(observation).len(), 1);
}

#[test]
fn theme_changed_fires_on_a_change_but_not_for_the_first_look() {
    let root = temp_root();
    let mut host = probing_host(&root, &["theme_changed"]);
    let mut observation = full_observation();
    assert!(host.tick(observation.clone()).is_empty());
    observation.theme.dark = false;
    assert_eq!(
        messages(host.tick(observation.clone())),
        ["theme_changed:dark=false"]
    );
    observation.theme.colors = vec![("accent", [1, 2, 3, 255])];
    assert_eq!(host.tick(observation.clone()).len(), 1);
    assert!(host.tick(observation).is_empty());
}

#[test]
fn window_changed_fires_when_the_player_switches_between_main_and_mini() {
    let root = temp_root();
    let mut host = probing_host(&root, &["window_changed"]);
    let mut observation = Observation::default();
    assert!(host.tick(observation.clone()).is_empty());
    observation.window = Window::Mini;
    assert_eq!(
        messages(host.tick(observation.clone())),
        ["window_changed:window=mini"]
    );
    observation.window = Window::Main;
    assert_eq!(
        messages(host.tick(observation)),
        ["window_changed:window=main"]
    );
}

#[test]
fn playback_changed_payload_keeps_its_shape() {
    let root = temp_root();
    let mut host = probing_host(&root, &["playback_changed"]);
    let notices = host.tick(seen(Some(track("u", "T", true))));
    assert_eq!(
        messages(notices),
        ["playback_changed:playing=true,position_ms=0,source=remote,this_device=false"]
    );
}

fn observed_with(now: Snapshot, last_local_control: Option<std::time::Instant>) -> Observation {
    Observation {
        now: Some(now),
        provenance: Provenance {
            last_local_control,
            on_this_device: true,
            engine: "librespot",
        },
        ..Observation::default()
    }
}

fn song(playing: bool, position_ms: u32) -> Snapshot {
    Snapshot {
        position_ms,
        duration_ms: 300_000,
        ..track("spotify:track:1", "T", playing)
    }
}

#[test]
fn playback_change_names_its_source_by_when_the_app_last_sent_a_command() {
    let root = temp_root();
    let mut host = probing_host(&root, &["playback_changed"]);
    let start = std::time::Instant::now();
    host.tick_at(observed_with(song(true, 0), None), start);
    let own = host.tick_at(
        observed_with(song(false, 500), Some(start)),
        start + ms(900),
    );
    assert_eq!(
        messages(own),
        ["playback_changed:playing=false,position_ms=500,source=local,this_device=true"]
    );
    host.tick_at(
        observed_with(song(true, 500), Some(start)),
        start + ms(1000),
    );
    let late = host.tick_at(
        observed_with(song(false, 900), Some(start)),
        start + ms(60_000),
    );
    assert_eq!(
        messages(late),
        ["playback_changed:playing=false,position_ms=900,source=remote,this_device=true"]
    );
}

#[test]
fn a_stop_with_no_song_reports_its_source_too() {
    let root = temp_root();
    let mut host = probing_host(&root, &["playback_changed"]);
    let start = std::time::Instant::now();
    host.tick_at(observed_with(song(true, 0), None), start);
    let stopped = host.tick_at(Observation::default(), start + ms(100));
    assert_eq!(
        messages(stopped),
        ["playback_changed:playing=false,position_ms=0,source=remote,this_device=false"]
    );
}

fn keep_playing_host(root: &Path) -> PluginHost {
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/keep-playing");
    for file in ["plugin.toml", "main.lua"] {
        write(
            root,
            "keep-playing",
            file,
            &std::fs::read_to_string(shipped.join(file)).expect("shipped file"),
        );
    }
    host_for(root)
}

#[test]
fn keep_playing_resumes_after_a_remote_pause_only() {
    let root = temp_root();
    let mut host = keep_playing_host(&root);
    let start = std::time::Instant::now();
    host.tick_at(observed_with(song(true, 1000), None), start);
    assert!(host.take_controls().is_empty());

    host.tick_at(
        observed_with(song(false, 31_000), Some(start)),
        start + ms(60_000),
    );
    assert_eq!(host.take_controls(), [Control::TogglePlay], "remote pause");

    host.tick_at(observed_with(song(true, 31_000), None), start + ms(61_000));
    let own = start + ms(120_000);
    host.tick_at(observed_with(song(false, 91_000), Some(own)), own + ms(100));
    assert!(host.take_controls().is_empty(), "own pause stays paused");
}

#[test]
fn keep_playing_respects_a_second_remote_pause_within_ten_seconds() {
    let root = temp_root();
    let mut host = keep_playing_host(&root);
    let start = std::time::Instant::now();
    host.tick_at(observed_with(song(true, 1000), None), start);
    host.tick_at(observed_with(song(false, 31_000), None), start + ms(60_000));
    assert_eq!(host.take_controls(), [Control::TogglePlay]);
    host.tick_at(observed_with(song(true, 31_000), None), start + ms(61_000));
    host.tick_at(observed_with(song(false, 36_000), None), start + ms(66_000));
    assert!(host.take_controls().is_empty(), "second pause is respected");

    // Played on afterwards, a later outside pause is answered again.
    host.tick_at(observed_with(song(true, 36_000), None), start + ms(70_000));
    host.tick_at(
        observed_with(song(false, 96_000), None),
        start + ms(130_000),
    );
    assert_eq!(host.take_controls(), [Control::TogglePlay]);
}

#[test]
fn keep_playing_leaves_other_devices_and_finished_songs_alone() {
    let root = temp_root();
    let mut host = keep_playing_host(&root);
    let start = std::time::Instant::now();
    let elsewhere = |now: Snapshot| Observation {
        provenance: Provenance {
            on_this_device: false,
            engine: "device",
            ..Provenance::default()
        },
        ..seen(Some(now))
    };
    host.tick_at(elsewhere(song(true, 1000)), start);
    host.tick_at(elsewhere(song(false, 5000)), start + ms(5000));
    assert!(host.take_controls().is_empty(), "phone pause is not ours");

    host.tick_at(observed_with(song(true, 290_000), None), start + ms(6000));
    host.tick_at(
        observed_with(song(false, 299_000), None),
        start + ms(15_000),
    );
    assert!(host.take_controls().is_empty(), "the song ended");

    host.tick_at(observed_with(song(true, 1000), None), start + ms(16_000));
    host.tick_at(Observation::default(), start + ms(17_000));
    assert!(host.take_controls().is_empty(), "nothing is loaded");

    host.tick_at(observed_with(song(true, 1000), None), start + ms(18_000));
    host.tick_at(observed_with(song(false, 0), None), start + ms(19_000));
    assert!(host.take_controls().is_empty(), "a reload is not a pause");
}

#[test]
fn plugin_host_with_only_failed_plugins_still_reports_their_load_errors() {
    let root = temp_root();
    plugin(&root, "bad", "this is not lua");
    let host = host_for(&root);
    assert!(
        host.needs_tick(),
        "the load failure still waits for delivery"
    );
    let empty = host_for(&temp_root().join("none"));
    assert!(!empty.needs_tick());
}

#[test]
fn demo_app_observation_carries_playback_theme_and_window() {
    use crate::app::AppOptions;
    use crate::settings::Settings;

    let root = temp_root();
    let mut app = App::new(
        &crate::backend::Waker::default(),
        AppDirs {
            config: root.join("config"),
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
    let observation = observe(&mut app);
    let now = observation.now.expect("the demo plays a song");
    assert!(!now.title.is_empty());
    assert_eq!(observation.window, Window::Main);
    assert!(
        observation
            .theme
            .colors
            .iter()
            .any(|(name, _)| *name == "accent")
    );
}

#[test]
fn plugin_host_asks_for_observations_at_a_bounded_pace() {
    let root = temp_root();
    let mut host = probing_host(&root, &["position"]);
    let start = std::time::Instant::now();
    assert!(host.due(start));
    host.tick_at(Observation::default(), start);
    assert!(!host.due(start + ms(50)));
    assert!(host.due(start + ms(100)));
    let empty = host_for(&temp_root().join("none"));
    assert!(!empty.due(start));
}

fn accent_of(host: &PluginHost, base: crate::theme::Palette) -> [u8; 4] {
    host.map_palette(base).accent.to_array()
}

#[test]
fn theme_set_takes_hex_and_rgb_colours_and_ignores_alpha() {
    let runtime = runtime(
        r##"spotifast.theme.set{ accent = "#10ff80cc", window = {r = 1, g = 2.4, b = 999}, text = "#fff" }"##,
    );
    let got: String = runtime
        .eval(
            r#"local t = spotifast.theme.get()
               return t.accent .. " " .. t.window .. " " .. t.text"#,
        )
        .expect("get works");
    assert_eq!(got, "#10ff80 #0102ff #ffffff");
    assert_eq!(
        runtime.theme_overrides().len(),
        3,
        "overrides are visible to the host"
    );
}

#[test]
fn theme_set_rejects_unknown_slots_and_bad_colours_without_changing_anything() {
    let runtime = runtime("");
    for bad in [
        r##"{ background = "#000000" }"##,
        r##"{ overlay = "#000000" }"##,
        r##"{ accent = "red" }"##,
        r##"{ accent = "#12345" }"##,
        r##"{ accent = "#ééé" }"##,
        r##"{ accent = 5 }"##,
        r##"{ accent = {r = 1, g = 2} }"##,
        r##"{ window = "#000000", accent = "nope" }"##,
    ] {
        let result: Result<(), String> = runtime.eval(&format!("spotifast.theme.set({bad})"));
        assert!(result.is_err(), "{bad} should be refused");
    }
    assert!(runtime.theme_overrides().is_empty());
}

#[test]
fn theme_reset_clears_the_override_and_the_getter_stays_callable() {
    let runtime = runtime(r##"spotifast.theme.set{ accent = "#112233" }"##);
    assert_eq!(runtime.theme_overrides().len(), 1);
    let dark: bool = runtime
        .eval("return spotifast.theme().dark ~= nil")
        .expect("spotifast.theme() still reads the app theme");
    assert!(dark);
    runtime
        .eval::<()>("spotifast.theme.reset()")
        .expect("reset works");
    assert!(runtime.theme_overrides().is_empty());
}

#[test]
fn theme_set_merges_with_the_earlier_override() {
    let runtime = runtime(
        r##"spotifast.theme.set{ accent = "#112233" }
            spotifast.theme.set{ window = "#445566" }"##,
    );
    assert_eq!(runtime.theme_overrides().len(), 2);
}

#[test]
fn map_palette_overrides_listed_colours_and_keeps_light_or_dark() {
    let root = temp_root();
    plugin(
        &root,
        "paint",
        r##"spotifast.theme.set{ accent = "#112233" }"##,
    );
    let host = host_for(&root);
    for base in [
        crate::theme::Palette::dark(),
        crate::theme::Palette::light(),
    ] {
        let mapped = host.map_palette(base);
        assert_eq!(mapped.accent.to_array(), [0x11, 0x22, 0x33, 255]);
        assert_eq!(mapped.dark, base.dark);
        assert_eq!(mapped.window, base.window);
        assert_eq!(mapped.shadow, base.shadow);
        assert_eq!(mapped.tint, base.tint);
    }
}

#[test]
fn plugin_theme_last_loaded_wins_and_a_failed_plugin_drops_its_override() {
    let root = temp_root();
    plugin(
        &root,
        "aaa",
        r##"spotifast.theme.set{ accent = "#111111" }"##,
    );
    plugin(
        &root,
        "bbb",
        r##"spotifast.theme.set{ accent = "#222222" }
            spotifast.on("track_changed", function() error("boom") end)"##,
    );
    let mut host = host_for(&root);
    let base = crate::theme::Palette::dark();
    assert_eq!(accent_of(&host, base), [0x22, 0x22, 0x22, 255]);
    host.tick(seen(Some(track("spotify:track:a", "A", true))));
    assert!(matches!(status(&host, "bbb"), Status::Failed(_)));
    assert_eq!(accent_of(&host, base), [0x11, 0x11, 0x11, 255]);
}

#[test]
fn plugin_theme_last_started_wins_and_disabling_restores_the_user_palette() {
    let root = temp_root();
    plugin(
        &root,
        "aaa",
        r##"spotifast.theme.set{ accent = "#111111" }"##,
    );
    plugin(
        &root,
        "bbb",
        r##"spotifast.theme.set{ accent = "#222222" }"##,
    );
    let mut host = host_for(&root);
    let base = crate::theme::Palette::dark();
    assert_eq!(accent_of(&host, base), [0x22, 0x22, 0x22, 255]);
    host.set_enabled("aaa", false);
    host.set_enabled("aaa", true);
    assert_eq!(accent_of(&host, base), [0x11, 0x11, 0x11, 255]);
    host.set_enabled("aaa", false);
    assert_eq!(accent_of(&host, base), [0x22, 0x22, 0x22, 255]);
    host.set_enabled("bbb", false);
    assert_eq!(host.map_palette(base), base);
}

#[test]
fn app_applies_the_plugin_palette_on_track_change_and_restores_it_when_the_plugin_fails() {
    use crate::app::{App, AppOptions};
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    let root = temp_root();
    let config = root.join("config");
    plugin(
        &config.join("plugins"),
        "paint",
        r##"spotifast.on("track_changed", function(t)
              if t.title == "Boom" then error("boom") end
              spotifast.theme.set{ accent = "#112233", panel = "#0a0b0c" }
            end)"##,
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
    app.reveal_theme_changes = false;
    let frame = |app: &mut App| {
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
    };
    crate::demo::populate(&mut app);
    for _ in 0..2 {
        frame(&mut app);
        tick(&mut app);
    }
    frame(&mut app);
    assert_eq!(app.palette.accent.to_array(), [0x11, 0x22, 0x33, 255]);
    assert_eq!(app.palette.panel.to_array(), [0x0a, 0x0b, 0x0c, 255]);
    assert_eq!(
        ctx.global_style().visuals.panel_fill.to_array(),
        [0x0a, 0x0b, 0x0c, 255],
        "egui visuals follow the override"
    );

    app.plugins
        .tick(seen(Some(track("spotify:track:boom", "Boom", true))));
    assert!(matches!(status(&app.plugins, "paint"), Status::Failed(_)));
    frame(&mut app);
    assert_ne!(app.palette.accent.to_array(), [0x11, 0x22, 0x33, 255]);
    assert_ne!(app.palette.panel.to_array(), [0x0a, 0x0b, 0x0c, 255]);
}

struct SectionFrame {
    app: crate::app::App,
    ctx: egui::Context,
    root: PathBuf,
    /// The frames' clock: a second passes with every frame.
    time: f64,
}

impl SectionFrame {
    fn new() -> Self {
        let root = temp_root();
        let config = root.join("config");
        plugin(&config.join("plugins"), "alpha", "-- ok");
        plugin(&config.join("plugins"), "beta", "-- ok");
        let app = crate::app::App::new(
            &crate::backend::Waker::default(),
            crate::paths::AppDirs {
                config,
                state: root.join("state"),
                cache: root.join("cache"),
            },
            crate::settings::Settings::default(),
            crate::app::AppOptions {
                media_controls: false,
                restore_sign_in: false,
                tray: false,
                autostart: false,
            },
        );
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        Self {
            app,
            ctx,
            root,
            time: 0.0,
        }
    }

    fn frame(&mut self, needle: &str, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
        market::set_query(&self.ctx, needle);
        self.time += 1.0;
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 900.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| {
                plugins_page(&mut self.app, ui);
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility tree")
    }

    /// Clicks the control with `label` (and `role` when given) and draws the
    /// frame in which the click lands. The plugins have not ticked yet.
    fn press(&mut self, needle: &str, role: Option<egui::accesskit::Role>, label: &str) {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        let tree = self.frame(needle, vec![]);
        let target = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                role.is_none_or(|role| node.role() == role) && node.label() == Some(label)
            })
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("missing {label}"));
        let request = egui::Event::AccessKitActionRequest(ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: target,
            action: Action::Click,
            data: None,
        });
        self.frame(needle, vec![request]);
    }

    /// Opens the detail view of the plugin named `name` from its card.
    fn open(&mut self, needle: &str, name: &str) {
        use egui::accesskit::{Action, ActionRequest, Role, TreeId};
        let tree = self.frame(needle, vec![]);
        let prefix = format!("{name}, ");
        let target = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == Role::Button && node.label().is_some_and(|l| l.starts_with(&prefix))
            })
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("missing card {name}"));
        let request = egui::Event::AccessKitActionRequest(ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: target,
            action: Action::Click,
            data: None,
        });
        self.frame(needle, vec![request]);
        self.frame(needle, vec![]);
    }

    /// Clicks the control with `label` and `role`, lets the plugins tick,
    /// then draws the result.
    fn click(
        &mut self,
        needle: &str,
        role: egui::accesskit::Role,
        label: &str,
    ) -> egui::accesskit::TreeUpdate {
        self.press(needle, Some(role), label);
        tick(&mut self.app);
        self.frame(needle, vec![])
    }

    fn click_label(&mut self, needle: &str, label: &str) {
        self.press(needle, None, label);
        tick(&mut self.app);
        self.frame(needle, vec![]);
    }

    /// Adds a plugin with every kind of setting and reloads the list.
    fn add_configurable(&mut self) {
        plugin_with(
            &plugins_dir(&self.app.dirs),
            "gamma",
            SCHEMA,
            CONFIGURABLE_LUA,
        );
        self.app.plugins.reload_all();
    }

    fn setting(&self, key: &str) -> serde_json::Value {
        self.app
            .plugins
            .setting_values("gamma")
            .into_iter()
            .find(|(setting, _)| setting.key == key)
            .map(|(_, value)| value)
            .expect("setting exists")
    }

    fn state_text(&mut self) -> String {
        save_storage(&mut self.app);
        self.app.files.flush(fastframe_file::FLUSH_TIMEOUT);
        std::fs::read_to_string(state_file(&self.app.dirs)).unwrap_or_default()
    }
}

fn has_chip(tree: &egui::accesskit::TreeUpdate, label: &str) -> bool {
    tree.nodes
        .iter()
        .any(|(_, node)| node.label() == Some(label) || node.value() == Some(label))
}

fn has_card(tree: &egui::accesskit::TreeUpdate, name: &str) -> bool {
    let prefix = format!("{name}, ");
    tree.nodes.iter().any(|(_, node)| {
        node.role() == egui::accesskit::Role::Button
            && node.label().is_some_and(|label| label.starts_with(&prefix))
    })
}

fn shows(tree: &egui::accesskit::TreeUpdate, text: &str) -> bool {
    tree.nodes.iter().any(|(_, node)| {
        node.label().is_some_and(|l| l.contains(text))
            || node.value().is_some_and(|v| v.contains(text))
    })
}

#[test]
fn plugins_page_toggle_unloads_and_loads_a_plugin_and_remembers_it() {
    use egui::accesskit::Role;
    let mut page = SectionFrame::new();
    let tree = page.frame("", vec![]);
    assert!(has_chip(&tree, "On"));
    page.click("", Role::Switch, "beta");
    assert_eq!(status(&page.app.plugins, "beta"), Status::Disabled);
    assert_eq!(status(&page.app.plugins, "alpha"), Status::Running);
    let saved = page.state_text();
    assert!(saved.contains("beta") && saved.contains("false"), "{saved}");

    let mut restarted = PluginHost::load(&page.app.dirs);
    assert_eq!(status(&restarted, "beta"), Status::Disabled);
    restarted.reload_all();
    assert_eq!(status(&restarted, "beta"), Status::Disabled);

    let tree = page.click("", Role::Switch, "beta");
    assert_eq!(status(&page.app.plugins, "beta"), Status::Running);
    assert!(has_chip(&tree, "On"));
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn plugins_page_reload_rereads_files_and_shows_a_failure_that_can_be_retried() {
    use egui::accesskit::Role;
    let mut page = SectionFrame::new();
    let dir = plugins_dir(&page.app.dirs);
    write(&dir, "alpha", "main.lua", "error('boom')");
    assert_eq!(status(&page.app.plugins, "alpha"), Status::Running);
    page.open("alpha", "alpha");
    let tree = page.click("alpha", Role::Button, "Reload");
    assert!(failure(&page.app.plugins, "alpha").contains("boom"));
    assert!(shows(&tree, "Failed"), "the error is listed");
    assert!(shows(&tree, "boom"));

    write(&dir, "alpha", "main.lua", "-- ok");
    page.click("alpha", Role::Button, "Reload");
    assert_eq!(status(&page.app.plugins, "alpha"), Status::Running);

    write(&dir, "alpha", "main.lua", "error('again')");
    page.click("", Role::Button, "Back");
    page.click("", Role::Button, "Reload all");
    assert!(failure(&page.app.plugins, "alpha").contains("again"));
    page.click("", Role::Switch, "alpha");
    assert!(failure(&page.app.plugins, "alpha").contains("again"));
    write(&dir, "alpha", "main.lua", "-- ok");
    page.click("", Role::Switch, "alpha");
    assert_eq!(status(&page.app.plugins, "alpha"), Status::Running);
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn plugins_page_search_shows_matching_plugins_or_an_empty_state() {
    let mut page = SectionFrame::new();
    let tree = page.frame("beta", vec![]);
    assert!(has_card(&tree, "beta") && !has_card(&tree, "alpha"));
    let tree = page.frame("zzzz-no-such", vec![]);
    assert!(!has_card(&tree, "beta") && !has_card(&tree, "alpha"));
    assert!(shows(&tree, "No plugins match"));
    let tree = page.frame("", vec![]);
    assert!(has_card(&tree, "beta") && has_card(&tree, "alpha"));
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn state_file_tolerates_missing_and_unknown_keys_and_keeps_them() {
    let mut state = state::State::parse("{\"future\": 3, \"plugins\": {\"x\": {\"note\": 1}}}");
    assert!(state.enabled("x") && state.enabled("never-seen"));
    assert!(state.set_enabled("x", false));
    let text = state.encode().expect("encodes");
    assert!(text.contains("future") && text.contains("note"), "{text}");
    assert!(state::State::parse("[1,2").enabled("x"));
    assert!(!state::State::parse(&text).enabled("x"));
}

const SCHEMA: &str = r##"
[[settings]]
key = "glow"
type = "bool"
label = "Glow"
default = true

[[settings]]
key = "speed"
type = "number"
label = "Speed"
min = 0
max = 10
default = 2

[[settings]]
key = "name"
type = "string"
label = "Nickname"
default = "neko"

[[settings]]
key = "quality"
type = "choice"
label = "Quality"
choices = ["low", "high"]
default = "low"

[[settings]]
key = "tint"
type = "color"
label = "Tint"
default = "#FF8800"
"##;

const CONFIGURABLE_LUA: &str = r#"
spotifast.toast("load:" .. tostring(spotifast.settings.get("speed")) .. ":" .. spotifast.settings.get("quality"))
spotifast.on("settings_changed", function(e)
  spotifast.storage.set("last", e.key .. "=" .. tostring(e.value))
  spotifast.toast("changed:" .. e.key .. "=" .. tostring(e.value))
end)
"#;

fn plugin_with(root: &Path, id: &str, settings: &str, lua: &str) {
    write(
        root,
        id,
        "plugin.toml",
        &format!("{}{settings}", manifest(id)),
    );
    write(root, id, "main.lua", lua);
}

fn dirs_in(root: &Path) -> crate::paths::AppDirs {
    crate::paths::AppDirs {
        config: root.join("config"),
        state: root.join("state"),
        cache: root.join("cache"),
    }
}

#[test]
fn manifest_settings_schema_is_validated_and_defaults_are_applied() {
    use serde_json::json;
    let parsed = Manifest::parse(&format!("{}{SCHEMA}", manifest("p"))).expect("schema parses");
    let defaults: Vec<_> = parsed
        .settings
        .iter()
        .map(|setting| (setting.key.as_str(), setting.default.clone()))
        .collect();
    assert_eq!(
        defaults,
        [
            ("glow", json!(true)),
            ("speed", json!(2.0)),
            ("name", json!("neko")),
            ("quality", json!("low")),
            ("tint", json!("#ff8800")),
        ]
    );
    let bare = "[[settings]]\nkey = \"x\"\ntype = ";
    let bare_defaults: Vec<_> = [
        ("\"bool\"", json!(false)),
        ("\"string\"", json!("")),
        ("\"color\"", json!("#ffffff")),
    ]
    .into_iter()
    .map(|(kind, expected)| {
        let text = format!("{}{bare}{kind}\n", manifest("p"));
        let setting = Manifest::parse(&text).expect("parses").settings.remove(0);
        (setting.default, expected)
    })
    .collect();
    for (default, expected) in bare_defaults {
        assert_eq!(default, expected);
    }

    let refused = [
        ("key = \"a\"\ntype = \"slider\"", "unknown type"),
        (
            "key = \"a\"\ntype = \"number\"\nmin = 0",
            "needs min and max",
        ),
        (
            "key = \"a\"\ntype = \"number\"\nmin = 0\nmax = 5\ndefault = 9",
            "outside min..max",
        ),
        (
            "key = \"a\"\ntype = \"number\"\nmin = 5\nmax = 1",
            "min <= max",
        ),
        (
            "key = \"a\"\ntype = \"choice\"\nchoices = [\"x\"]\ndefault = \"y\"",
            "does not fit",
        ),
        (
            "key = \"a\"\ntype = \"choice\"\nchoices = []",
            "non-empty choices",
        ),
        (
            "key = \"a\"\ntype = \"color\"\ndefault = \"red\"",
            "does not fit",
        ),
        (
            "key = \"a\"\ntype = \"bool\"\ndefault = \"yes\"",
            "does not fit",
        ),
        ("key = \"Bad Key\"\ntype = \"bool\"", "invalid setting key"),
    ];
    for (entry, expected) in refused {
        let error =
            Manifest::parse(&format!("{}[[settings]]\n{entry}\n", manifest("p"))).expect_err(entry);
        assert!(error.contains(expected), "{entry}: {error}");
    }
    let twice = "[[settings]]\nkey = \"a\"\ntype = \"bool\"\n";
    let error =
        Manifest::parse(&format!("{}{twice}{twice}", manifest("p"))).expect_err("duplicate key");
    assert!(error.contains("duplicate setting key"), "{error}");
}

#[test]
fn setting_changes_reach_the_plugin_are_validated_and_persist() {
    use serde_json::json;
    let root = temp_root();
    plugin_with(&root, "cfg", SCHEMA, CONFIGURABLE_LUA);
    let mut host = host_for(&root);
    assert_eq!(
        messages(host.tick(Observation::default())),
        ["load:2.0:low"]
    );

    host.set_setting("cfg", "speed", &json!(5.5));
    assert_eq!(
        messages(host.tick(Observation::default())),
        ["changed:speed=5.5"]
    );
    host.set_setting("cfg", "speed", &json!(99));
    assert_eq!(
        messages(host.tick(Observation::default())),
        ["changed:speed=10.0"],
        "numbers are clamped to their range"
    );
    host.set_setting("cfg", "tint", &json!("#00FF7F"));
    assert_eq!(
        messages(host.tick(Observation::default())),
        ["changed:tint=#00ff7f"]
    );

    host.set_setting("cfg", "speed", &json!(10));
    host.set_setting("cfg", "quality", &json!("ultra"));
    host.set_setting("cfg", "glow", &json!("yes"));
    host.set_setting("cfg", "tint", &json!("red"));
    host.set_setting("cfg", "nothing", &json!(1));
    host.set_setting("missing", "speed", &json!(1));
    assert!(
        messages(host.tick(Observation::default())).is_empty(),
        "unchanged and invalid values are ignored"
    );

    let values: Vec<_> = host
        .setting_values("cfg")
        .into_iter()
        .map(|(setting, value)| (setting.key, value))
        .collect();
    assert_eq!(
        values,
        [
            ("glow".to_owned(), json!(true)),
            ("speed".to_owned(), json!(10.0)),
            ("name".to_owned(), json!("neko")),
            ("quality".to_owned(), json!("low")),
            ("tint".to_owned(), json!("#00ff7f")),
        ]
    );

    let saved = host.take_unsaved_state().expect("a choice changed");
    let mut restarted = PluginHost::default();
    restarted.set_state(state::State::parse(&saved));
    restarted.load_dir(&root);
    assert_eq!(
        messages(restarted.tick(Observation::default())),
        ["load:10.0:low"]
    );
}

#[test]
fn setting_changed_while_a_plugin_is_off_applies_when_it_starts() {
    use serde_json::json;
    let root = temp_root();
    plugin_with(&root, "cfg", SCHEMA, CONFIGURABLE_LUA);
    let mut host = host_for(&root);
    host.set_enabled("cfg", false);
    host.tick(Observation::default());
    host.set_setting("cfg", "speed", &json!(7));
    assert!(messages(host.tick(Observation::default())).is_empty());
    host.set_enabled("cfg", true);
    assert_eq!(
        messages(host.tick(Observation::default())),
        ["load:7.0:low"]
    );
}

#[test]
fn storage_functions_keep_json_values_per_plugin() {
    let probe = runtime("-- ok");
    let answer: String = probe
        .eval(
            r#"
            local s = spotifast.storage
            s.set("a", 1)
            s.set("b", { x = { 1, 2 }, y = "z" })
            s.set("c", "text")
            s.delete("c")
            s.set("gone", 5)
            s.set("gone", nil)
            local b = s.get("b")
            local bad_key = pcall(s.set, "", 1)
            local bad_value = pcall(s.set, "k", function() end)
            return table.concat(s.keys(), ",") .. "|" .. b.x[2] .. b.y .. "|"
              .. tostring(s.get("missing")) .. "|" .. tostring(s.get("a")) .. "|"
              .. tostring(bad_key) .. tostring(bad_value)
            "#,
        )
        .expect("runs");
    assert_eq!(answer, "a,b|2z|nil|1|falsefalse");
}

#[test]
fn storage_refuses_a_write_that_would_pass_the_size_limit() {
    let root = temp_root();
    plugin(&root, "big", "-- ok");
    let probe = Runtime::start(
        "big",
        &root.join("big"),
        "main.lua",
        &Link::default(),
        &Local::default(),
    )
    .expect("starts");
    let answers: String = probe
        .eval(
            r#"
            local chunk = string.rep("x", 300000)
            local out = {}
            for i = 1, 4 do out[#out + 1] = tostring(spotifast.storage.set("k" .. i, chunk)) end
            out[#out + 1] = tostring(spotifast.storage.set("k1", "small"))
            out[#out + 1] = tostring(spotifast.storage.set("k4", chunk))
            return table.concat(out, ",")
            "#,
        )
        .expect("runs");
    assert_eq!(answers, "true,true,true,false,true,true");
}

#[test]
fn stored_values_survive_a_restart_and_are_written_after_a_short_delay() {
    let root = temp_root();
    let dirs = dirs_in(&root);
    plugin(
        &plugins_dir(&dirs),
        "keeper",
        "spotifast.storage.set('n', (spotifast.storage.get('n') or 0) + 1)",
    );
    let mut host = PluginHost::load(&dirs);
    assert!(
        host.take_unsaved_storage_at(std::time::Instant::now(), WRITE_DELAY)
            .is_empty(),
        "a fresh change waits for more"
    );
    let later = std::time::Instant::now() + ms(2000);
    let writes = host.take_unsaved_storage_at(later, WRITE_DELAY);
    assert_eq!(
        writes,
        [(
            storage_dir(&dirs).join("keeper.json"),
            "{\"n\":1}".to_owned()
        )]
    );
    assert!(host.take_unsaved_storage_at(later, WRITE_DELAY).is_empty());

    for (path, text) in writes {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    }
    let mut restarted = PluginHost::load(&dirs);
    let writes = restarted.take_unsaved_storage(true);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].1, "{\"n\":2}");
}

#[test]
fn app_writes_plugin_storage_through_the_background_writer() {
    let mut page = SectionFrame::new();
    plugin(
        &plugins_dir(&page.app.dirs),
        "gamma",
        "spotifast.storage.set('k', 'v')",
    );
    page.app.plugins.reload_all();
    save_storage(&mut page.app);
    page.app.files.flush(fastframe_file::FLUSH_TIMEOUT);
    let text = std::fs::read_to_string(storage_dir(&page.app.dirs).join("gamma.json"))
        .expect("storage file written");
    assert_eq!(text, "{\"k\":\"v\"}");
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn disabled_plugin_with_a_broken_manifest_stays_quietly_disabled_until_enabled() {
    let root = temp_root();
    plugin(&root, "quiet", "-- ok");
    write(&root, "quiet", "plugin.toml", "id = ");
    let mut host = PluginHost::default();
    host.set_state(state::State::parse(
        "{\"plugins\": {\"quiet\": {\"enabled\": false}}}",
    ));
    host.load_dir(&root);
    assert_eq!(status(&host, "quiet"), Status::Disabled);
    assert!(host.tick(Observation::default()).is_empty());
    host.reload("quiet");
    host.reload_all();
    assert_eq!(status(&host, "quiet"), Status::Disabled);
    assert!(host.tick(Observation::default()).is_empty(), "no toast");

    host.set_enabled("quiet", true);
    assert!(failure(&host, "quiet").contains("plugin.toml"));
    let notices = host.tick(Observation::default());
    assert!(
        matches!(notices.as_slice(), [Notice::Disabled { plugin, .. }] if plugin == "quiet"),
        "{notices:?}"
    );
}

fn playing_with_lyrics() -> Observation {
    Observation {
        now: Some(track("spotify:track:1", "One", true)),
        lyrics: Some(LyricsView {
            uri: "spotify:track:1".into(),
            synced: true,
            instrumental: false,
            lines: Vec::new(),
        }),
        ..Observation::default()
    }
}

fn count(messages: &[String], prefix: &str) -> usize {
    messages
        .iter()
        .filter(|message| message.starts_with(prefix))
        .count()
}

#[test]
fn plugin_enabled_or_reloaded_live_gets_the_current_track_and_lyrics_once() {
    let root = temp_root();
    let mut host = probing_host(&root, &["track_changed", "lyrics_loaded"]);
    host.set_enabled("probe", false);
    assert!(messages(host.tick(playing_with_lyrics())).is_empty());

    host.set_enabled("probe", true);
    let started = messages(host.tick(playing_with_lyrics()));
    assert_eq!(count(&started, "track_changed:"), 1, "{started:?}");
    assert_eq!(count(&started, "lyrics_loaded:"), 1, "{started:?}");
    assert!(messages(host.tick(playing_with_lyrics())).is_empty());

    host.reload("probe");
    let reloaded = messages(host.tick(playing_with_lyrics()));
    assert_eq!(count(&reloaded, "track_changed:"), 1, "{reloaded:?}");
    assert_eq!(count(&reloaded, "lyrics_loaded:"), 1, "{reloaded:?}");

    host.reload_all();
    let all = messages(host.tick(playing_with_lyrics()));
    assert_eq!(count(&all, "track_changed:"), 1, "{all:?}");

    let mut idle = probing_host(&temp_root(), &["track_changed", "lyrics_loaded"]);
    idle.tick(Observation::default());
    idle.reload("probe");
    assert!(messages(idle.tick(Observation::default())).is_empty());
}

#[test]
fn plugins_page_queues_requests_and_the_tick_applies_them() {
    use egui::accesskit::Role;
    let mut page = SectionFrame::new();
    page.press("", Some(Role::Switch), "beta");
    assert_eq!(
        status(&page.app.plugins, "beta"),
        Status::Running,
        "drawing the view changes nothing"
    );
    assert_eq!(
        page.app.plugins.take_requests(),
        [Request::Enable("beta".to_owned(), false)]
    );
    page.press("", Some(Role::Switch), "beta");
    tick(&mut page.app);
    assert_eq!(status(&page.app.plugins, "beta"), Status::Disabled);
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn plugins_page_edits_a_plugin_setting_through_its_controls() {
    use egui::accesskit::Role;
    use serde_json::json;
    let mut page = SectionFrame::new();
    page.add_configurable();
    page.open("gamma", "gamma");
    let tree = page.frame("gamma", vec![]);
    for label in [
        "Glow", "Speed", "Nickname", "Quality", "Tint", "low", "high",
    ] {
        assert!(shows(&tree, label), "{label} is listed");
    }
    assert_eq!(page.setting("glow"), json!(true));

    page.click("gamma", Role::Switch, "Glow");
    assert_eq!(page.setting("glow"), json!(false));
    page.click_label("gamma", "high");
    assert_eq!(page.setting("quality"), json!("high"));

    let saved = page.state_text();
    assert!(
        saved.contains("\"glow\": false") && saved.contains("\"quality\": \"high\""),
        "{saved}"
    );
    save_storage(&mut page.app);
    page.app.files.flush(fastframe_file::FLUSH_TIMEOUT);
    let stored = std::fs::read_to_string(storage_dir(&page.app.dirs).join("gamma.json"))
        .expect("storage file written");
    assert_eq!(
        stored, "{\"last\":\"quality=high\"}",
        "the plugin heard the change"
    );

    let mut restarted = PluginHost::load(&page.app.dirs);
    restarted.tick(Observation::default());
    let values: Vec<_> = restarted
        .setting_values("gamma")
        .into_iter()
        .map(|(setting, value)| (setting.key, value))
        .collect();
    assert!(values.contains(&("glow".to_owned(), json!(false))));
    assert!(values.contains(&("quality".to_owned(), json!("high"))));
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn error_raised_by_a_host_function_is_caught_by_pcall_and_does_not_end_the_plugin() {
    let probe = runtime("");
    let caught: bool = probe
        .eval(
            "local ok, err = pcall(spotifast.json.decode, 'not json') \
             local ok2 = pcall(spotifast.text.split, 'a', '') \
             return not ok and not ok2",
        )
        .expect("eval");
    assert!(caught);
    let again: i64 = probe.eval("return 1 + 1").expect("still running");
    assert_eq!(again, 2);
}

#[test]
fn oversized_json_is_an_error_value_not_a_crash() {
    let probe = runtime("");
    let rejected: bool = probe
        .eval(&format!(
            "local ok = pcall(spotifast.json.decode, '[' .. string.rep('1,', {}) .. '1]') return not ok",
            600 * 1024
        ))
        .expect("eval");
    assert!(rejected);
}

#[test]
fn panic_inside_a_plugin_call_becomes_an_error_for_that_plugin() {
    let result: Result<(), String> = super::runtime::contain_panics(|| panic!("host bug"));
    assert_eq!(
        result,
        Err("internal error while running the plugin".to_owned())
    );
}

#[test]
fn panic_inside_a_plugin_call_is_contained_and_leaves_the_abort_rule_in_force() {
    use super::runtime::{aborts_on_panic, contain_panics, contained_depth};
    assert_eq!(contained_depth(), 0);
    let inside = contain_panics(|| {
        assert!(!aborts_on_panic(contained_depth()));
        panic!("host bug");
        #[allow(unreachable_code)]
        Ok(())
    });
    assert!(inside.is_err());
    assert_eq!(
        contained_depth(),
        0,
        "the depth is restored after unwinding"
    );
    assert!(aborts_on_panic(contained_depth()));
}

#[test]
fn abort_decision_is_to_abort_unless_inside_a_plugin_call() {
    assert!(super::runtime::aborts_on_panic(0));
    assert!(!super::runtime::aborts_on_panic(1));
    assert!(!super::runtime::aborts_on_panic(2));
}

#[test]
fn pausing_keeps_the_position_reached_and_playing_counts_on_from_there() {
    let mut observation = full_observation();
    if let Some(now) = observation.now.as_mut() {
        now.duration_ms = 600_000;
        now.position_ms = 1000;
    }
    let (runtime, _link) = linked(observation);
    std::thread::sleep(std::time::Duration::from_millis(150));
    let paused: u32 = runtime
        .eval("spotifast.pause() return spotifast.now_playing().position_ms")
        .expect("pause");
    assert!(paused >= 1140, "the pause keeps the time played: {paused}");
    std::thread::sleep(std::time::Duration::from_millis(150));
    let resumed: u32 = runtime
        .eval("spotifast.play() return spotifast.now_playing().position_ms")
        .expect("play");
    assert!(
        resumed < paused + 50,
        "a paused track did not move on: {paused} -> {resumed}"
    );
}

#[test]
fn the_dj_is_off_until_a_plugin_switches_it_on_and_off_again() {
    let (runtime, link) = linked(Observation::default());
    assert!(!runtime.dj_enabled());
    let error = runtime
        .eval::<()>("spotifast.dj.play()")
        .expect_err("play needs enable first");
    assert!(error.contains("enable"), "{error}");
    assert!(link.take_controls().is_empty());

    runtime
        .eval::<()>(r#"spotifast.enable("dj")"#)
        .expect("enable");
    assert!(runtime.dj_enabled());
    runtime
        .eval::<()>("spotifast.dj.play() spotifast.dj.next_set()")
        .expect("controls");
    assert_eq!(
        link.take_controls(),
        vec![Control::DjPlay, Control::DjNextSet]
    );

    runtime
        .eval::<()>(r#"spotifast.enable("unknown")"#)
        .expect_err("only known features");
}

#[test]
fn a_plugin_reads_the_dj_flags_and_nothing_else() {
    let (runtime, _link) = linked(Observation {
        dj: DjView {
            active: true,
            narrating: true,
            can_next_set: false,
        },
        ..Observation::default()
    });
    let line: String = runtime
        .eval(
            r#"local s = spotifast.dj.state()
               local keys = 0
               for _ in pairs(s) do keys = keys + 1 end
               return tostring(s.active) .. tostring(s.narrating) .. tostring(s.can_next_set) .. keys"#,
        )
        .expect("state");
    assert_eq!(line, "truetruefalse3");
}

#[test]
fn the_host_knows_the_dj_is_on_only_while_its_plugin_runs() {
    let root = temp_root();
    plugin(&root, "djswitch", r#"spotifast.enable("dj")"#);
    plugin(&root, "other", "");
    let mut host = host_for(&root);
    assert!(host.dj_enabled());
    host.set_enabled("djswitch", false);
    assert!(!host.dj_enabled());
}
