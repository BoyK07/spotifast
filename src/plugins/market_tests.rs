//! The Plugins page: listing, icons, layout choice, detail view, uninstall.

use std::io::Cursor;
use std::path::Path;
use std::time::{Duration, Instant};

use egui::accesskit::{Action, ActionRequest, Role, TreeId, TreeUpdate};
use serde_json::json;

use super::catalog::parse_index;
use super::icons::Shown;
use super::market::{self, Tab};
use super::net_tests::{Fixture, ok, reply, temp_root};
use super::*;
use crate::settings::ProxyConfig;

fn png() -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(32, 32, image::Rgba([10, 200, 120, 255]))
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encodes");
    bytes
}

fn manifest(id: &str, extra: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"Plugin {id}\"\nversion = \"1.0.0\"\nauthor = \"Ann\"\n\
         description = \"does {id} things\"\napi_version = 1\nentry = \"main.lua\"\n{extra}"
    )
}

fn install(plugins: &Path, id: &str, extra: &str) {
    let dir = plugins.join(id);
    std::fs::create_dir_all(&dir).expect("plugin folder");
    std::fs::write(dir.join("plugin.toml"), manifest(id, extra)).expect("manifest");
    std::fs::write(dir.join("main.lua"), "-- ok").expect("entry");
}

fn entry(id: &str, extra: serde_json::Value) -> serde_json::Value {
    let mut entry = json!({
        "id": id, "name": id, "version": "1.0.0",
        "url": "https://example.com/p.zip", "sha256": "a".repeat(64),
    });
    if let (Some(base), Some(more)) = (entry.as_object_mut(), extra.as_object()) {
        base.extend(more.clone());
    }
    entry
}

#[test]
fn catalog_icon_must_be_an_https_url_and_a_bad_one_never_drops_the_entry() {
    let index = json!({"format": 1, "plugins": [
        entry("good", json!({"icon": "https://example.com/good.png"})),
        entry("plain-http", json!({"icon": "http://example.com/a.png"})),
        entry("number", json!({"icon": 5})),
        entry("userinfo", json!({"icon": "https://user@example.com/a.png"})),
        entry("none", json!({})),
    ]});
    let entries = parse_index(index.to_string().as_bytes()).expect("parses");
    assert_eq!(entries.len(), 5);
    let icon = |id: &str| {
        entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.icon.clone())
    };
    assert_eq!(
        icon("good").as_deref(),
        Some("https://example.com/good.png")
    );
    for id in ["plain-http", "number", "userinfo", "none"] {
        assert_eq!(icon(id), None, "{id}");
    }
}

#[test]
fn manifest_icon_is_optional() {
    let with = Manifest::parse(&manifest("p", "icon = \"icon.png\"\n")).expect("parses");
    assert_eq!(with.icon.as_deref(), Some("icon.png"));
    assert_eq!(
        Manifest::parse(&manifest("p", "")).expect("parses").icon,
        None
    );
}

#[test]
fn a_wrong_typed_manifest_icon_does_not_fail_the_manifest() {
    let parsed = Manifest::parse(&manifest(
        "p",
        "icon = 5
",
    ))
    .expect("still parses");
    assert_eq!(parsed.icon, None);
}

#[test]
fn the_plugins_page_is_a_page_that_survives_the_session_codec() {
    assert_eq!(crate::model::Page::Plugins.encode(), "plugins");
    assert_eq!(
        crate::model::Page::decode("plugins"),
        Some(crate::model::Page::Plugins)
    );
}

#[test]
fn tiles_use_initials_and_a_colour_that_depends_only_on_the_id() {
    assert_eq!(market::initials("Slide Cover"), "SC");
    assert_eq!(market::initials("hello"), "H");
    assert_eq!(market::initials("a b c"), "AB");
    assert_eq!(market::initials("  "), "?");
    assert_eq!(market::tile_color("hello"), market::tile_color("hello"));
    assert_ne!(
        market::tile_color("hello"),
        market::tile_color("slide-cover")
    );
}

fn listed(name: &str, installed: bool, in_catalog: bool, update: bool) -> Listed {
    Listed {
        id: name.to_lowercase(),
        name: name.to_owned(),
        author: "Ann".to_owned(),
        version: "1.0.0".to_owned(),
        description: "plays nicely".to_owned(),
        installed,
        in_catalog,
        enabled: installed,
        error: None,
        update: update.then(|| CatalogEntry {
            id: name.to_lowercase(),
            name: name.to_owned(),
            version: "2.0.0".to_owned(),
            author: String::new(),
            description: String::new(),
            icon: None,
            url: String::new(),
            sha256: String::new(),
        }),
        installing: false,
        origin: None,
        icon_file: None,
        icon_url: None,
    }
}

#[test]
fn tabs_and_search_pick_plugins_by_name_author_and_description() {
    let local = listed("Local", true, false, false);
    let both = listed("Both", true, true, true);
    let remote = listed("Remote", false, true, false);
    let shown = |tab, needle: &str| {
        [&local, &both, &remote]
            .into_iter()
            .filter(|item| market::visible(item, tab, needle))
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(Tab::All, ""), ["Local", "Both", "Remote"]);
    assert_eq!(shown(Tab::Installed, ""), ["Local", "Both"]);
    assert_eq!(shown(Tab::Catalog, ""), ["Both", "Remote"]);
    assert_eq!(shown(Tab::Updates, ""), ["Both"]);
    assert_eq!(shown(Tab::All, "REMO"), ["Remote"]);
    assert_eq!(shown(Tab::All, "ann"), ["Local", "Both", "Remote"]);
    assert_eq!(shown(Tab::All, "nicely"), ["Local", "Both", "Remote"]);
    assert_eq!(shown(Tab::Installed, "remote"), Vec::<&str>::new());
}

#[test]
fn chips_follow_the_state_of_the_plugin() {
    let mut item = listed("A", true, false, false);
    assert_eq!(item.chip(), Chip::On);
    item.enabled = false;
    assert_eq!(item.chip(), Chip::Off);
    item.update = listed("A", true, true, true).update;
    assert_eq!(item.chip(), Chip::Update);
    item.error = Some("boom".to_owned());
    assert_eq!(item.chip(), Chip::Error);
    assert_eq!(listed("B", false, true, false).chip(), Chip::NotInstalled);
}

fn host_in(root: &Path) -> PluginHost {
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.load_dir(&root.join("plugins"));
    host
}

#[test]
fn uninstall_deletes_only_that_plugins_folder() {
    let root = temp_root();
    let plugins = root.join("plugins");
    install(&plugins, "keep", "");
    install(&plugins, "drop", "");
    std::fs::write(plugins.join("notes.txt"), "mine").expect("stray file");
    let mut host = host_in(&root);
    host.set_enabled("drop", false);
    host.uninstall("drop");
    assert!(!plugins.join("drop").exists());
    assert!(plugins.join("keep").join("plugin.toml").is_file());
    assert!(plugins.join("notes.txt").is_file());
    assert!(host.plugins().all(|info| info.id != "drop"));
    assert!(host.listing().iter().all(|item| item.id != "drop"));
    let saved = host.take_unsaved_state().unwrap_or_default();
    assert!(!saved.contains("drop"), "{saved}");

    host.uninstall("never-installed");
    host.uninstall("../keep");
    host.uninstall("..");
    assert!(plugins.join("keep").is_dir());
    assert!(root.join("plugins").is_dir());
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn uninstall_leaves_a_linked_folder_and_its_target_alone() {
    let root = temp_root();
    let plugins = root.join("plugins");
    let target = root.join("elsewhere");
    install(&target, "linked", "");
    std::fs::create_dir_all(&plugins).expect("plugins folder");
    std::os::unix::fs::symlink(target.join("linked"), plugins.join("linked")).expect("link");
    let mut host = host_in(&root);
    host.uninstall("linked");
    assert!(target.join("linked").join("plugin.toml").is_file());
    assert!(
        std::fs::symlink_metadata(plugins.join("linked")).is_ok(),
        "the link stays"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn layout_choice_is_kept_in_plugins_json_and_defaults_to_the_grid() {
    let mut host = PluginHost::default();
    assert!(host.grid_view());
    host.set_grid_view(false);
    let text = host.take_unsaved_state().expect("a change is written");
    assert!(text.contains("\"view\": \"list\""), "{text}");
    let mut again = PluginHost::default();
    again.set_state(state::State::parse(&text));
    assert!(!again.grid_view());
    again.set_grid_view(true);
    assert!(again.grid_view());
    assert!(PluginHost::default().take_unsaved_state().is_none());
}

#[test]
fn listing_puts_installed_plugins_first_and_marks_where_they_came_from() {
    let root = temp_root();
    install(&root.join("plugins"), "zeta", "");
    install(&root.join("plugins"), "alpha", "");
    let host = host_in(&root);
    let items = host.listing();
    assert_eq!(
        items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "zeta"]
    );
    assert_eq!(items[0].origin, Some(Origin::Local));
    assert_eq!(items[0].name, "Plugin alpha");
    let _ = std::fs::remove_dir_all(&root);
}

fn wait_for_icon(host: &mut PluginHost, id: &str) -> Shown {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let item = host
            .listing()
            .into_iter()
            .find(|item| item.id == id)
            .expect("listed");
        let shown = host.icon(&item);
        if !matches!(shown, Shown::Pending) || Instant::now() > deadline {
            return shown;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn manifest_icon_loads_and_a_bad_one_leaves_the_plugin_running() {
    let root = temp_root();
    let plugins = root.join("plugins");
    install(&plugins, "pretty", "icon = \"icon.png\"\n");
    std::fs::write(plugins.join("pretty").join("icon.png"), png()).expect("icon");
    install(&plugins, "broken", "icon = \"../pretty/icon.png\"\n");
    install(&plugins, "garbage", "icon = \"icon.png\"\n");
    std::fs::write(plugins.join("garbage").join("icon.png"), b"nope").expect("junk");
    let mut host = host_in(&root);
    assert!(matches!(
        wait_for_icon(&mut host, "pretty"),
        Shown::Ready(..)
    ));
    assert!(matches!(wait_for_icon(&mut host, "broken"), Shown::Missing));
    assert!(matches!(
        wait_for_icon(&mut host, "garbage"),
        Shown::Missing
    ));
    for id in ["pretty", "broken", "garbage"] {
        assert_eq!(
            host.plugins()
                .find(|info| info.id == id)
                .map(|info| info.status.clone()),
            Some(Status::Running),
            "{id}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn catalog_icons_come_from_the_catalogs_own_host_only() {
    let picture = png();
    let served = picture.clone();
    let base = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let known = std::sync::Arc::clone(&base);
    let server = Fixture::start(move |request| {
        let path = request.split_whitespace().nth(1).unwrap_or("");
        let base = known.lock().expect("base").clone();
        match path {
            "/index.json" => {
                let other = base.replace("127.0.0.1", "localhost");
                ok(&json!({"format": 1, "plugins": [
                    entry("ours", json!({"icon": format!("{base}/icon.png")})),
                    entry("theirs", json!({"icon": format!("{other}/icon.png")})),
                ]})
                .to_string())
            }
            "/icon.png" => reply("200 OK", &[], &served),
            _ => reply("404 Not Found", &[], b""),
        }
    });
    *base.lock().expect("base") = server.url("");
    let root = temp_root();
    let mut host = host_in(&root);
    host.market.set_index_url(&server.url("/index.json"));
    host.want_catalog();
    host.fetch_wanted_catalog();
    let deadline = Instant::now() + Duration::from_secs(15);
    while host.installable().is_empty() && Instant::now() < deadline {
        host.tick(Observation::default());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(wait_for_icon(&mut host, "ours"), Shown::Ready(..)));
    assert!(matches!(wait_for_icon(&mut host, "theirs"), Shown::Missing));
    let _ = std::fs::remove_dir_all(&root);
}

struct Page {
    app: crate::app::App,
    ctx: egui::Context,
    root: std::path::PathBuf,
    /// The width of the panel the page is drawn in.
    width: f32,
    /// What the frames' clock says.
    time: f64,
}

impl Page {
    fn new(ids: &[&str]) -> Self {
        let root = temp_root();
        let config = root.join("config");
        for id in ids {
            install(&config.join("plugins"), id, "");
        }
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
            width: 900.0,
            time: 0.0,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> TreeUpdate {
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(self.width, 900.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| plugins_page(&mut self.app, ui),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("tree")
    }

    /// Clicks the node `find` picks and ticks the plugins.
    fn click(&mut self, find: impl Fn(&egui::accesskit::Node) -> bool) -> TreeUpdate {
        let tree = self.frame(vec![]);
        let target = tree
            .nodes
            .iter()
            .find(|(_, node)| find(node))
            .map(|(id, _)| *id)
            .expect("the control is on screen");
        self.frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: target,
            action: Action::Click,
            data: None,
        })]);
        tick(&mut self.app);
        self.frame(vec![])
    }

    fn button(&mut self, label: &str) -> TreeUpdate {
        self.click(|node| node.role() == Role::Button && node.label() == Some(label))
    }

    fn card(&mut self, name: &str) -> TreeUpdate {
        let prefix = format!("{name}, ");
        self.click(|node| {
            node.role() == Role::Button && node.label().is_some_and(|l| l.starts_with(&prefix))
        })
    }
}

fn says(node: &egui::accesskit::Node, text: &str) -> bool {
    node.label().is_some_and(|label| label.contains(text))
        || node.value().is_some_and(|value| value.contains(text))
}

fn has_button(tree: &TreeUpdate, label: &str) -> bool {
    tree.nodes
        .iter()
        .any(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
}

fn has_card(tree: &TreeUpdate, name: &str) -> bool {
    let prefix = format!("{name}, ");
    tree.nodes.iter().any(|(_, node)| {
        node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with(&prefix))
    })
}

#[test]
fn page_draws_grid_and_list_and_the_choice_is_remembered() {
    let mut page = Page::new(&["alpha", "beta"]);
    let tree = page.frame(vec![]);
    assert!(has_card(&tree, "Plugin alpha") && has_card(&tree, "Plugin beta"));
    assert!(has_button(&tree, "List view") && has_button(&tree, "Grid view"));

    let tree = page.button("List view");
    assert!(!page.app.plugins.grid_view());
    assert!(has_card(&tree, "Plugin alpha"), "rows are widgets too");
    let saved = page.app.plugins.take_unsaved_state().unwrap_or_default();
    assert!(saved.contains("\"list\""), "{saved}");

    page.button("Grid view");
    assert!(page.app.plugins.grid_view());
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn page_tabs_filter_and_each_empty_tab_says_why() {
    let mut page = Page::new(&["alpha"]);
    market::set_tab(&page.ctx, Tab::Updates);
    let tree = page.frame(vec![]);
    assert!(!has_card(&tree, "Plugin alpha"));
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| says(node, "Everything is up to date"))
    );
    market::set_tab(&page.ctx, Tab::Catalog);
    let tree = page.frame(vec![]);
    assert!(
        !has_card(&tree, "Plugin alpha"),
        "a plugin that is not in the catalog is not listed under it"
    );
    market::set_tab(&page.ctx, Tab::Installed);
    assert!(has_card(&page.frame(vec![]), "Plugin alpha"));
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn page_without_plugins_or_catalog_shows_a_calm_empty_state() {
    let mut page = Page::new(&[]);
    let tree = page.frame(vec![]);
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| says(node, "No plugins yet"))
    );
    assert!(tree.nodes.iter().any(|(_, node)| says(node, "catalog")));
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn page_detail_shows_the_plugin_and_back_returns_to_the_grid() {
    let mut page = Page::new(&["alpha", "beta"]);
    let tree = page.card("Plugin alpha");
    assert!(has_button(&tree, "Back"));
    assert!(has_button(&tree, "Reload") && has_button(&tree, "Uninstall"));
    assert!(!has_card(&tree, "Plugin beta"));
    let seen = |text: &str| tree.nodes.iter().any(|(_, node)| says(node, text));
    assert!(seen("does alpha things") && seen("Your plugins folder"));

    let tree = page.button("Back");
    assert!(has_card(&tree, "Plugin alpha") && has_card(&tree, "Plugin beta"));
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn page_uninstall_asks_first_and_then_deletes_only_that_folder() {
    let mut page = Page::new(&["alpha", "beta"]);
    let plugins = plugins_dir(&page.app.dirs);
    page.card("Plugin alpha");
    let tree = page.button("Uninstall");
    assert!(has_button(&tree, "Yes, uninstall") && has_button(&tree, "Cancel"));
    assert!(plugins.join("alpha").is_dir(), "nothing is deleted yet");

    let tree = page.button("Cancel");
    assert!(has_button(&tree, "Uninstall"));
    assert!(plugins.join("alpha").is_dir());

    page.button("Uninstall");
    let tree = page.button("Yes, uninstall");
    assert!(!plugins.join("alpha").exists());
    assert!(plugins.join("beta").is_dir());
    assert!(has_card(&tree, "Plugin beta") && !has_card(&tree, "Plugin alpha"));
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn page_shows_a_plugin_icon_from_its_folder_without_blocking_the_frame() {
    let mut page = Page::new(&[]);
    let plugins = plugins_dir(&page.app.dirs);
    install(&plugins, "pretty", "icon = \"icon.png\"\n");
    std::fs::write(plugins.join("pretty").join("icon.png"), png()).expect("icon");
    page.app.plugins.reload_all();
    let started = Instant::now();
    page.frame(vec![]);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the first frame draws the fallback tile"
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        page.frame(vec![]);
        let item = page.app.plugins.listing().remove(0);
        if matches!(page.app.plugins.icon(&item), Shown::Ready(..)) {
            break;
        }
        assert!(Instant::now() < deadline, "the icon never loaded");
        std::thread::sleep(Duration::from_millis(10));
    }
    page.frame(vec![]);
    page.button("List view");
    let _ = std::fs::remove_dir_all(&page.root);
}

fn right_edges(tree: &TreeUpdate) -> Vec<(String, f64)> {
    tree.nodes
        .iter()
        .filter_map(|(_, node)| {
            let bounds = node.bounds()?;
            Some((node.label().unwrap_or("?").to_owned(), bounds.x1))
        })
        .collect()
}

#[test]
fn page_never_draws_wider_than_its_panel_in_either_view_or_the_detail() {
    for width in [300.0, 420.0, 560.0, 700.0] {
        let mut page = Page::new(&["alpha", "beta"]);
        page.width = width;
        for list in [false, true] {
            let tree = if list {
                page.button("List view")
            } else {
                page.frame(vec![])
            };
            for (label, edge) in right_edges(&tree) {
                assert!(
                    edge <= f64::from(width) + 1.0,
                    "{label} ends at {edge} in a {width} wide panel (list: {list})"
                );
            }
        }
        let tree = page.card("Plugin alpha");
        for (label, edge) in right_edges(&tree) {
            assert!(
                edge <= f64::from(width) + 1.0,
                "{label} ends at {edge} in the {width} wide detail"
            );
        }
        let _ = std::fs::remove_dir_all(&page.root);
    }
}

#[test]
fn cards_take_as_many_columns_as_fit_and_never_fewer_than_one() {
    assert_eq!(market::fit(100.0).0, 1);
    assert_eq!(market::fit(100.0).1, 100.0);
    let (columns, card) = market::fit(900.0);
    assert!(columns >= 2);
    assert!(card >= 270.0 - 0.01);
    assert!(market::fit(1100.0).0 >= market::fit(600.0).0);
}

fn toast_texts(page: &Page) -> Vec<String> {
    page.app
        .toasts
        .iter()
        .map(|toast| toast.message.clone())
        .collect()
}

#[test]
fn reload_all_runs_visibly_and_then_says_how_many_plugins_it_reloaded() {
    let mut page = Page::new(&["alpha", "beta"]);
    page.button("Reload all");
    assert!(
        toast_texts(&page)
            .iter()
            .all(|text| !text.starts_with("Reloaded")),
        "nothing is announced while it runs"
    );
    page.time = 0.3;
    page.frame(vec![]);
    assert!(
        toast_texts(&page)
            .iter()
            .all(|text| !text.starts_with("Reloaded"))
    );
    page.time = 1.0;
    page.frame(vec![]);
    assert!(
        toast_texts(&page).contains(&"Reloaded 2 plugins".to_owned()),
        "{:?}",
        toast_texts(&page)
    );
    page.time = 2.0;
    page.frame(vec![]);
    let reloaded = toast_texts(&page)
        .iter()
        .filter(|text| text.starts_with("Reloaded"))
        .count();
    assert_eq!(reloaded, 1, "it is announced once");
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn a_plugin_reload_in_the_detail_view_reports_the_plugin_by_name() {
    let mut page = Page::new(&["alpha"]);
    page.card("Plugin alpha");
    page.button("Reload");
    page.time = 1.0;
    page.frame(vec![]);
    assert!(
        toast_texts(&page).contains(&"Reloaded Plugin alpha".to_owned()),
        "{:?}",
        toast_texts(&page)
    );
    let _ = std::fs::remove_dir_all(&page.root);
}

#[test]
fn detail_of_a_plugin_with_a_mini_window_offers_to_open_the_mini_player() {
    let mut page = Page::new(&["plain"]);
    let plugins = plugins_dir(&page.app.dirs);
    install(&plugins, "strip", "");
    std::fs::write(
        plugins.join("strip").join("main.lua"),
        "spotifast.mini.set(30, function(ui, painter, info) end)",
    )
    .expect("entry");
    page.app.plugins.reload_all();

    let tree = page.card("Plugin plain");
    assert!(!has_button(&tree, "Open mini player"));
    page.button("Back");
    let tree = page.card("Plugin strip");
    assert!(has_button(&tree, "Open mini player"));
    page.button("Open mini player");
    assert!(
        page.app
            .actions
            .iter()
            .any(|action| matches!(action, crate::model::Action::ToggleWinampWindow)),
        "{:?}",
        page.app.actions
    );
    let _ = std::fs::remove_dir_all(&page.root);
}
