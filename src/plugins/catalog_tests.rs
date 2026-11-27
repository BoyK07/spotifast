//! Plugin catalog, install and starter-set tests. The catalog is a tiny HTTP
//! server on the loopback interface; nothing leaves the machine.

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use super::catalog::{Status as CatalogStatus, is_newer, parse_index};
use super::install::{self, Expected, MAX_ZIP_BYTES, sha256_hex};
use super::net_tests::{Fixture, ok, reply, temp_root};
use super::*;
use crate::settings::ProxyConfig;

fn toml_for(id: &str, version: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"{version}\"\nauthor = \"t\"\n\
         description = \"d\"\napi_version = 1\nentry = \"main.lua\"\n"
    )
}

fn lua_for(version: &str) -> String {
    format!("spotifast.toast(\"loaded:{version}\")")
}

/// An installed plugin on disk.
fn installed(plugins: &Path, id: &str, version: &str, extra: &[(&str, &str)]) {
    let dir = plugins.join(id);
    std::fs::create_dir_all(&dir).expect("create dir");
    std::fs::write(dir.join("plugin.toml"), toml_for(id, version)).expect("manifest");
    std::fs::write(dir.join("main.lua"), lua_for(version)).expect("entry");
    for (name, text) in extra {
        std::fs::write(dir.join(name), text).expect("extra");
    }
}

fn zip_with(entries: &[(&str, &[u8])], method: zip::CompressionMethod) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(method);
    for (name, data) in entries {
        writer.start_file(*name, options).expect("start file");
        writer.write_all(data).expect("write entry");
    }
    writer.finish().expect("finish").into_inner()
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    zip_with(entries, zip::CompressionMethod::Stored)
}

fn plugin_zip(id: &str, version: &str, extra: &[(&str, &str)]) -> Vec<u8> {
    let (toml, lua) = (toml_for(id, version), lua_for(version));
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("plugin.toml", toml.as_bytes()),
        ("main.lua", lua.as_bytes()),
    ];
    entries.extend(extra.iter().map(|(name, text)| (*name, text.as_bytes())));
    zip_of(&entries)
}

struct Offer {
    id: String,
    version: String,
    /// `None` answers the download with 404.
    zip: Option<Vec<u8>>,
    /// What the index says the download hashes to, when it should be wrong.
    sha: Option<String>,
}

impl Offer {
    fn new(id: &str, version: &str, zip: Vec<u8>) -> Self {
        Self {
            id: id.to_owned(),
            version: version.to_owned(),
            zip: Some(zip),
            sha: None,
        }
    }

    fn plugin(id: &str, version: &str) -> Self {
        Self::new(id, version, plugin_zip(id, version, &[]))
    }
}

/// Serves `/index.json` listing `offers` and `/<id>.zip` for each.
fn serve(offers: Vec<Offer>) -> Fixture {
    let base = Arc::new(Mutex::new(String::new()));
    let offers = Arc::new(offers);
    let (known_base, known) = (Arc::clone(&base), Arc::clone(&offers));
    let server = Fixture::start(move |request| {
        let base = known_base.lock().expect("base").clone();
        let path = request.split_whitespace().nth(1).unwrap_or("");
        if path == "/index.json" {
            let plugins: Vec<_> = known
                .iter()
                .map(|offer| {
                    let sha = offer
                        .sha
                        .clone()
                        .unwrap_or_else(|| sha256_hex(offer.zip.as_deref().unwrap_or(&[])));
                    json!({
                        "id": offer.id, "name": offer.id, "version": offer.version,
                        "author": "t", "description": "d",
                        "url": format!("{base}/{}.zip", offer.id), "sha256": sha,
                    })
                })
                .collect();
            return ok(&json!({"format": 1, "plugins": plugins}).to_string());
        }
        for offer in known.iter() {
            if path == format!("/{}.zip", offer.id) {
                return match &offer.zip {
                    Some(zip) => reply("200 OK", &[], zip),
                    None => reply("404 Not Found", &[], b""),
                };
            }
        }
        reply("404 Not Found", &[], b"")
    });
    *base.lock().expect("base") = server.url("");
    server
}

fn host_for(root: &Path, server: &Fixture) -> PluginHost {
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.market.set_index_url(&server.url("/index.json"));
    host.load_dir(&root.join("plugins"));
    host
}

/// Ticks until `done` holds and returns the toasts seen meanwhile.
fn pump(host: &mut PluginHost, done: impl Fn(&PluginHost) -> bool) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut toasts = Vec::new();
    loop {
        for notice in host.tick(Observation::default()) {
            if let Notice::Toast { message, .. } = notice {
                toasts.push(message);
            }
        }
        if done(host) {
            return toasts;
        }
        assert!(Instant::now() < deadline, "timed out; toasts: {toasts:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn settled(host: &PluginHost) -> bool {
    matches!(
        host.catalog().status(),
        CatalogStatus::Ready | CatalogStatus::Failed(_)
    )
}

fn refresh(host: &mut PluginHost) -> Vec<String> {
    host.apply(Request::RefreshCatalog);
    pump(host, settled)
}

fn install_and_wait(host: &mut PluginHost, id: &str) -> Vec<String> {
    host.apply(Request::Install(id.to_owned()));
    pump(host, |host| !host.catalog().is_installing(id))
}

fn leftovers(plugins: &Path) -> Vec<String> {
    std::fs::read_dir(plugins)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| name.starts_with('.'))
                .collect()
        })
        .unwrap_or_default()
}

fn version_of(host: &PluginHost, id: &str) -> Option<String> {
    host.plugins()
        .find(|info| info.id == id)
        .and_then(|info| info.manifest.as_ref())
        .map(|manifest| manifest.version.clone())
}

#[test]
fn catalog_index_keeps_valid_entries_and_skips_the_rest() {
    let sha = "a".repeat(64);
    let entry = |id: &str, url: &str, sha: &str| json!({"id": id, "name": "N", "version": "1.0.0", "url": url, "sha256": sha});
    let index = json!({"format": 1, "plugins": [
        entry("good", "https://example.com/good.zip", &sha),
        entry("Bad Id", "https://example.com/x.zip", &sha),
        entry("insecure", "http://example.com/x.zip", &sha),
        entry("creds", "https://user:pw@example.com/x.zip", &sha),
        entry("ported", "https://example.com:8443/x.zip", &sha),
        entry("slashes", "https://example.com\\evil.com/x.zip", &sha),
        entry("short-sha", "https://example.com/x.zip", "abcd"),
        entry("good", "https://example.com/dup.zip", &sha),
        {"id": "no-url", "name": "N", "version": "1", "sha256": sha},
        entry("upper", "https://example.com/u.zip", &sha.to_ascii_uppercase()),
    ]});
    let entries = parse_index(index.to_string().as_bytes()).expect("parses");
    let ids: Vec<_> = entries.iter().map(|entry| entry.id.as_str()).collect();
    assert_eq!(ids, ["good", "upper"]);
    assert_eq!(entries[0].url, "https://example.com/good.zip");
    assert_eq!(entries[1].sha256, sha, "hashes are stored in lowercase");

    for (bytes, why) in [
        (b"not json".as_slice(), "not JSON"),
        (br#"{"format":2,"plugins":[]}"#, "format"),
        (br#"{"plugins":[]}"#, "format"),
        (br#"{"format":1}"#, "plugins"),
    ] {
        let error = parse_index(bytes).expect_err(why);
        assert!(error.contains(why), "{error}");
    }
    assert!(parse_index(&vec![b' '; 600 * 1024]).is_err());
}

#[test]
fn catalog_versions_compare_numerically() {
    for (offered, installed, newer) in [
        ("1.0.1", "1.0.0", true),
        ("1.10.0", "1.9.0", true),
        ("2.0", "1.9.9", true),
        ("1.0.0", "1.0.0", false),
        ("1.0", "1.0.0", false),
        ("1.0.0", "1.0.1", false),
        ("v1.1.0", "1.0.0", true),
        ("1.0.0", "1.0.0-beta", true),
        ("1.0.0-beta", "1.0.0", false),
        ("1.0.0+build5", "1.0.0", false),
        ("nightly", "1.0.0", false),
        ("1.0.0", "dev", true),
    ] {
        assert_eq!(
            is_newer(offered, installed),
            newer,
            "{offered} vs {installed}"
        );
    }
}

#[test]
fn catalog_lists_what_is_not_installed_and_offers_newer_versions() {
    let root = temp_root();
    installed(&root.join("plugins"), "hello", "1.0.0", &[]);
    installed(&root.join("plugins"), "same", "1.0.0", &[]);
    let server = serve(vec![
        Offer::plugin("hello", "2.0.0"),
        Offer::plugin("same", "1.0.0"),
        Offer::plugin("extra", "0.3.0"),
    ]);
    let mut host = host_for(&root, &server);
    host.trust_catalog_origin("hello");
    host.trust_catalog_origin("same");
    assert!(host.catalog_stale(), "never fetched");
    refresh(&mut host);

    assert_eq!(host.catalog().status(), &CatalogStatus::Ready);
    let ids: Vec<_> = host
        .installable()
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(ids, ["extra"]);
    assert_eq!(
        host.update_for("hello").map(|entry| entry.version),
        Some("2.0.0".to_owned())
    );
    assert!(host.update_for("same").is_none());
    assert!(host.update_for("extra").is_none(), "not installed");
    assert!(!host.catalog_stale(), "fetched a moment ago");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn installing_from_the_catalog_downloads_verifies_and_starts_the_plugin() {
    let root = temp_root();
    let server = serve(vec![Offer::new(
        "extra",
        "1.0.0",
        plugin_zip("extra", "1.0.0", &[("data/notes.txt", "hi")]),
    )]);
    let mut host = host_for(&root, &server);
    refresh(&mut host);
    let toasts = install_and_wait(&mut host, "extra");

    assert!(
        toasts.contains(&"Installed extra 1.0.0".to_owned()),
        "{toasts:?}"
    );
    assert!(
        toasts.contains(&"loaded:1.0.0".to_owned()),
        "it started: {toasts:?}"
    );
    let folder = root.join("plugins/extra");
    assert!(folder.join("plugin.toml").is_file());
    assert_eq!(
        std::fs::read_to_string(folder.join("data/notes.txt")).expect("asset"),
        "hi"
    );
    assert!(leftovers(&root.join("plugins")).is_empty());
    assert!(host.installable().is_empty());
    assert!(
        host.plugins()
            .any(|info| info.id == "extra" && info.status == Status::Running)
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_failed_download_or_verification_leaves_the_installed_version_intact() {
    let evil = zip_of(&[
        ("plugin.toml", toml_for("hello", "2.0.0").as_bytes()),
        ("../evil.lua", b"x"),
    ]);
    let cases: Vec<(&str, Offer)> = vec![
        (
            "wrong checksum",
            Offer {
                sha: Some("0".repeat(64)),
                ..Offer::new(
                    "hello",
                    "2.0.0",
                    plugin_zip("hello", "2.0.0", &[("new.txt", "n")]),
                )
            },
        ),
        (
            "missing download",
            Offer {
                zip: None,
                ..Offer::plugin("hello", "2.0.0")
            },
        ),
        (
            "other version inside",
            Offer::new(
                "hello",
                "2.0.0",
                plugin_zip("hello", "1.5.0", &[("new.txt", "n")]),
            ),
        ),
        (
            "other plugin inside",
            Offer::new(
                "hello",
                "2.0.0",
                plugin_zip("other", "2.0.0", &[("new.txt", "n")]),
            ),
        ),
        (
            "not a zip",
            Offer::new("hello", "2.0.0", b"just some text".to_vec()),
        ),
        ("unsafe path", Offer::new("hello", "2.0.0", evil)),
    ];
    for (name, offer) in cases {
        let root = temp_root();
        let plugins = root.join("plugins");
        installed(&plugins, "hello", "1.0.0", &[("old.txt", "o")]);
        let server = serve(vec![offer]);
        let mut host = host_for(&root, &server);
        host.trust_catalog_origin("hello");
        refresh(&mut host);
        assert!(
            host.update_for("hello").is_some(),
            "{name}: an update is offered"
        );
        let toasts = install_and_wait(&mut host, "hello");

        assert!(
            toasts
                .iter()
                .any(|toast| toast.starts_with("Couldn't install hello")),
            "{name}: {toasts:?}"
        );
        assert_eq!(
            version_of(&host, "hello").as_deref(),
            Some("1.0.0"),
            "{name}"
        );
        assert!(
            host.plugins()
                .any(|info| info.id == "hello" && info.status == Status::Running),
            "{name}"
        );
        let folder = plugins.join("hello");
        assert_eq!(
            std::fs::read_to_string(folder.join("main.lua")).expect("entry"),
            lua_for("1.0.0"),
            "{name}"
        );
        assert!(folder.join("old.txt").is_file(), "{name}");
        assert!(!folder.join("new.txt").exists(), "{name}");
        assert!(
            leftovers(&plugins).is_empty(),
            "{name}: {:?}",
            leftovers(&plugins)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn an_update_replaces_the_whole_plugin_folder_and_restarts_it() {
    let root = temp_root();
    let plugins = root.join("plugins");
    installed(&plugins, "hello", "1.0.0", &[("old.txt", "o")]);
    let server = serve(vec![Offer::new(
        "hello",
        "2.0.0",
        plugin_zip("hello", "2.0.0", &[("new.txt", "n")]),
    )]);
    let mut host = host_for(&root, &server);
    host.trust_catalog_origin("hello");
    refresh(&mut host);
    let toasts = install_and_wait(&mut host, "hello");

    assert!(
        toasts.contains(&"Installed hello 2.0.0".to_owned()),
        "{toasts:?}"
    );
    assert!(
        toasts.contains(&"loaded:2.0.0".to_owned()),
        "restarted: {toasts:?}"
    );
    assert_eq!(version_of(&host, "hello").as_deref(), Some("2.0.0"));
    assert!(plugins.join("hello/new.txt").is_file());
    assert!(
        !plugins.join("hello/old.txt").exists(),
        "the old folder is gone, not merged"
    );
    assert!(leftovers(&plugins).is_empty());
    assert!(host.update_for("hello").is_none());
    assert_eq!(host.plugins().filter(|info| info.id == "hello").count(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_unreachable_catalog_leaves_the_installed_plugins_working() {
    let root = temp_root();
    installed(&root.join("plugins"), "hello", "1.0.0", &[]);
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.local_addr().expect("addr").port()
    };
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.market
        .set_index_url(&format!("http://127.0.0.1:{port}/index.json"));
    host.load_dir(&root.join("plugins"));
    let toasts = refresh(&mut host);

    assert!(matches!(host.catalog().status(), CatalogStatus::Failed(_)));
    assert!(host.installable().is_empty());
    assert!(!host.catalog_stale(), "no retry on the very next frame");
    assert!(
        host.plugins()
            .any(|info| info.id == "hello" && info.status == Status::Running)
    );
    assert!(
        toasts.contains(&"loaded:1.0.0".to_owned()),
        "plugins keep running: {toasts:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_failed_fetch_keeps_the_last_catalog_and_a_later_one_replaces_it() {
    let root = temp_root();
    let server = serve(vec![Offer::plugin("extra", "1.0.0")]);
    let mut host = host_for(&root, &server);
    refresh(&mut host);
    assert_eq!(host.installable().len(), 1);
    host.market.set_index_url(&server.url("/missing.json"));
    refresh(&mut host);
    assert!(matches!(host.catalog().status(), CatalogStatus::Failed(_)));
    assert_eq!(host.installable().len(), 1, "the earlier list stays");
    host.market.set_index_url(&server.url("/index.json"));
    refresh(&mut host);
    assert_eq!(host.catalog().status(), &CatalogStatus::Ready);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn catalog_downloads_obey_size_limits() {
    let root = temp_root();
    let server = serve(vec![Offer::new(
        "big",
        "1.0.0",
        plugin_zip("big", "1.0.0", &[("pad.txt", &"x".repeat(2000))]),
    )]);
    let mut host = host_for(&root, &server);
    host.market.index_limits.max_response = 100;
    refresh(&mut host);
    let CatalogStatus::Failed(error) = host.catalog().status().clone() else {
        panic!("the index is larger than its limit");
    };
    assert!(error.contains("larger than 100 bytes"), "{error}");

    host.market.index_limits.max_response = 64 * 1024;
    refresh(&mut host);
    host.market.download_limits.max_response = 500;
    let toasts = install_and_wait(&mut host, "big");
    assert!(
        toasts
            .iter()
            .any(|toast| toast.contains("larger than 500 bytes")),
        "{toasts:?}"
    );
    assert!(!root.join("plugins/big").exists());
    assert!(leftovers(&root.join("plugins")).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn catalog_downloads_never_follow_a_redirect_to_plain_http() {
    let server = Fixture::start(|request| {
        if request.starts_with("GET /index.json") {
            return reply("404 Not Found", &[], b"");
        }
        reply(
            "302 Found",
            &[("Location", "http://example.com/x.zip")],
            b"",
        )
    });
    let root = temp_root();
    let offer = Offer::plugin("redirected", "1.0.0");
    let index = json!({"format": 1, "plugins": [{
        "id": "redirected", "name": "R", "version": "1.0.0",
        "url": server.url("/redirected.zip"),
        "sha256": sha256_hex(offer.zip.as_deref().unwrap_or(&[])),
    }]});
    let index_server = Fixture::start(move |_| ok(&index.to_string()));
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.market.set_index_url(&index_server.url("/index.json"));
    host.load_dir(&root.join("plugins"));
    refresh(&mut host);
    let toasts = install_and_wait(&mut host, "redirected");
    assert!(
        toasts
            .iter()
            .any(|toast| toast.contains("redirect refused") && toast.contains("use https")),
        "{toasts:?}"
    );
    assert!(!root.join("plugins/redirected").exists());
    let _ = std::fs::remove_dir_all(&root);
}

fn expected<'a>(id: &'a str, version: &'a str, sha: &'a str) -> Expected<'a> {
    Expected {
        id,
        version,
        sha256: sha,
    }
}

/// Installs `bytes` as plugin `hello` 2.0.0 into a folder that already holds
/// `hello` 1.0.0 and returns the error, checking nothing changed.
fn refused(bytes: &[u8]) -> String {
    let root = temp_root();
    installed(&root, "hello", "1.0.0", &[]);
    let sha = sha256_hex(bytes);
    let error = install::install_zip(&root, &expected("hello", "2.0.0", &sha), bytes, true)
        .expect_err("the archive is refused");
    assert_eq!(
        std::fs::read_to_string(root.join("hello/plugin.toml")).expect("manifest"),
        toml_for("hello", "1.0.0")
    );
    assert!(leftovers(&root).is_empty(), "{:?}", leftovers(&root));
    let _ = std::fs::remove_dir_all(&root);
    error
}

#[test]
fn plugin_archives_with_unsafe_paths_are_refused() {
    let toml = toml_for("hello", "2.0.0");
    for name in [
        "../evil.lua",
        "a/../../evil.lua",
        "/abs.lua",
        "C:/evil.lua",
        "C:evil.lua",
        "sub\\file.lua",
        "nul",
        "aux.txt",
        "trailing.",
        "a/./b.lua",
        "ctrl\u{1}.lua",
        "stream.lua:hidden",
        "a//b.lua",
    ] {
        let archive = zip_of(&[
            ("plugin.toml", toml.as_bytes()),
            ("main.lua", b"x"),
            (name, b"x"),
        ]);
        let error = refused(&archive);
        assert!(error.contains("unsafe path"), "{name:?}: {error}");
    }
}

#[test]
fn plugin_archives_with_links_duplicates_or_too_much_are_refused() {
    let toml = toml_for("hello", "2.0.0");

    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("plugin.toml", options).expect("start");
    writer.write_all(toml.as_bytes()).expect("write");
    writer
        .add_symlink("main.lua", "/etc/passwd", options)
        .expect("link");
    let linked = writer.finish().expect("finish").into_inner();
    assert!(refused(&linked).contains("link"));

    let duplicate = zip_of(&[
        ("plugin.toml", toml.as_bytes()),
        ("main.lua", b"x"),
        ("Main.lua", b"y"),
    ]);
    assert!(refused(&duplicate).contains("duplicate"));

    let names: Vec<String> = (0..300).map(|n| format!("f{n}.txt")).collect();
    let mut many: Vec<(&str, &[u8])> = vec![("plugin.toml", toml.as_bytes()), ("main.lua", b"x")];
    many.extend(names.iter().map(|name| (name.as_str(), b"x".as_slice())));
    assert!(refused(&zip_of(&many)).contains("more than"));

    let zeros = vec![0u8; 5 * 1024 * 1024];
    let big_file = zip_with(
        &[
            ("plugin.toml", toml.as_bytes()),
            ("main.lua", b"x"),
            ("big.bin", &zeros),
        ],
        zip::CompressionMethod::Deflated,
    );
    assert!(big_file.len() < MAX_ZIP_BYTES);
    assert!(refused(&big_file).contains("too large"));

    let chunk = vec![0u8; 3 * 1024 * 1024];
    let parts: Vec<String> = (0..6).map(|n| format!("part{n}.bin")).collect();
    let mut bomb: Vec<(&str, &[u8])> = vec![("plugin.toml", toml.as_bytes()), ("main.lua", b"x")];
    bomb.extend(parts.iter().map(|name| (name.as_str(), chunk.as_slice())));
    let bomb = zip_with(&bomb, zip::CompressionMethod::Deflated);
    assert!(bomb.len() < MAX_ZIP_BYTES);
    assert!(refused(&bomb).contains("too large"));

    let oversized = vec![0u8; MAX_ZIP_BYTES + 1];
    assert!(refused(&oversized).contains("too large"));
}

#[test]
fn plugin_archives_must_hold_the_plugin_the_catalog_named() {
    let no_manifest = zip_of(&[("main.lua", b"x")]);
    assert!(refused(&no_manifest).contains("plugin.toml"));
    let toml = toml_for("hello", "2.0.0");
    let no_entry = zip_of(&[("plugin.toml", toml.as_bytes())]);
    assert!(refused(&no_entry).contains("entry file"));
    let nested = zip_of(&[
        ("hello/plugin.toml", toml.as_bytes()),
        ("hello/main.lua", b"x"),
    ]);
    assert!(refused(&nested).contains("top level"));
    let escaping_entry = toml.replace("main.lua", "../main.lua");
    let escaping = zip_of(&[("plugin.toml", escaping_entry.as_bytes())]);
    assert!(refused(&escaping).contains("entry file"));
    let broken_manifest = zip_of(&[("plugin.toml", b"id = "), ("main.lua", b"x")]);
    assert!(refused(&broken_manifest).contains("plugin.toml"));

    let good = plugin_zip("hello", "2.0.0", &[]);
    let root = temp_root();
    let wrong_hash = "1".repeat(64);
    let error = install::install_zip(
        &root,
        &expected("hello", "2.0.0", &wrong_hash),
        &good,
        false,
    )
    .expect_err("hash mismatch");
    assert!(error.contains("checksum"), "{error}");
    assert!(!root.join("hello").exists());
    let error = install::install_zip(
        &root,
        &expected("../hello", "2.0.0", &sha256_hex(&good)),
        &good,
        false,
    )
    .expect_err("bad id");
    assert!(error.contains("invalid plugin id"), "{error}");
    install::install_zip(
        &root,
        &expected("hello", "2.0.0", &sha256_hex(&good).to_ascii_uppercase()),
        &good,
        false,
    )
    .expect("an upper-case hash is the same hash");
    let _ = std::fs::remove_dir_all(&root);
}

fn app_dirs(root: &Path) -> crate::paths::AppDirs {
    crate::paths::AppDirs {
        config: root.join("config"),
        state: root.join("state"),
        cache: root.join("cache"),
    }
}

#[test]
fn starter_set_is_copied_once_and_never_over_what_exists() {
    let root = temp_root();
    let starter = root.join("exe/plugins");
    installed(&starter, "alpha", "1.0.0", &[]);
    std::fs::create_dir_all(starter.join("alpha/assets")).expect("dir");
    std::fs::write(starter.join("alpha/assets/a.txt"), "a").expect("asset");
    installed(&starter, "beta", "1.0.0", &[]);
    installed(&starter, "Bad Name", "1.0.0", &[]);
    installed(&starter, ".hidden", "1.0.0", &[]);
    std::fs::create_dir_all(starter.join("gamma")).expect("dir");
    std::fs::write(starter.join("index.json"), "{}").expect("loose file");
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/passwd", starter.join("alpha/link.txt")).expect("link");

    let dirs = app_dirs(&root);
    installed(&dirs.config.join("plugins"), "beta", "9.0.0", &[]);
    let mut host = PluginHost::load_with_starter(&dirs, Some(&starter));

    let plugins = dirs.config.join("plugins");
    assert!(plugins.join("alpha/plugin.toml").is_file());
    assert_eq!(
        std::fs::read_to_string(plugins.join("alpha/assets/a.txt")).expect("asset"),
        "a"
    );
    assert!(
        !plugins.join("alpha/link.txt").exists(),
        "links are not copied"
    );
    assert_eq!(
        version_of(&host, "beta").as_deref(),
        Some("9.0.0"),
        "an existing plugin stays"
    );
    for skipped in ["Bad Name", ".hidden", "gamma", "index.json"] {
        assert!(!plugins.join(skipped).exists(), "{skipped}");
    }
    assert!(leftovers(&plugins).is_empty());
    assert!(
        host.plugins()
            .any(|info| info.id == "alpha" && info.status == Status::Disabled),
        "a starter plugin waits for the owner to switch it on"
    );
    assert!(
        host.plugins()
            .any(|info| info.id == "beta" && info.status == Status::Running),
        "a plugin the owner put there keeps running"
    );
    host.set_enabled("alpha", true);
    assert!(
        host.plugins()
            .any(|info| info.id == "alpha" && info.status == Status::Running)
    );

    let saved = host
        .take_unsaved_state()
        .expect("the first run is remembered");
    std::fs::remove_dir_all(plugins.join("alpha")).expect("the owner removes it");
    std::fs::write(dirs.config.join("plugins.json"), saved).expect("state file");
    let again = PluginHost::load_with_starter(&dirs, Some(&starter));
    assert!(
        !plugins.join("alpha").exists(),
        "a removed starter plugin stays removed"
    );
    assert!(again.plugins().all(|info| info.id != "alpha"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn starter_set_waits_for_a_release_that_has_one() {
    let root = temp_root();
    let dirs = app_dirs(&root);
    let mut host = PluginHost::load_with_starter(&dirs, Some(&root.join("no-such-folder")));
    assert!(
        host.take_unsaved_state().is_none(),
        "nothing was seeded, so nothing is remembered"
    );
    let mut host = PluginHost::load_with_starter(&dirs, None);
    assert!(host.take_unsaved_state().is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_install_cut_short_is_tidied_up_on_the_next_start() {
    let root = temp_root();
    let plugins = root.join("config/plugins");
    std::fs::create_dir_all(plugins.join(".install-x-1-1")).expect("staging");
    installed(&plugins, "kept", "1.0.0", &[]);
    std::fs::rename(plugins.join("kept"), plugins.join(".old-kept-1-2")).expect("moved aside");
    installed(&plugins, "there", "2.0.0", &[]);
    installed(&plugins, ".old-there-1-3", "1.0.0", &[]);
    let _ = PluginHost::load_with_starter(&app_dirs(&root), None);

    assert!(leftovers(&plugins).is_empty(), "{:?}", leftovers(&plugins));
    assert_eq!(
        std::fs::read_to_string(plugins.join("kept/plugin.toml")).expect("restored"),
        toml_for("kept", "1.0.0")
    );
    assert_eq!(
        std::fs::read_to_string(plugins.join("there/plugin.toml")).expect("current"),
        toml_for("there", "2.0.0")
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn plugins_json_is_written_once_changes_stop_not_on_every_change() {
    let root = temp_root();
    installed(&root.join("plugins"), "hello", "1.0.0", &[]);
    let mut host = PluginHost::default();
    host.load_dir(&root.join("plugins"));
    let delay = Duration::from_millis(300);
    assert!(
        host.take_unsaved_state_at(Instant::now(), delay).is_none(),
        "nothing changed"
    );

    host.set_enabled("hello", false);
    assert!(host.state_pending());
    assert!(
        host.take_unsaved_state_at(Instant::now(), delay).is_none(),
        "too soon"
    );
    // A drag keeps changing the value: each change restarts the wait.
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(200));
        host.set_enabled("hello", true);
        host.set_enabled("hello", false);
        assert!(
            host.take_unsaved_state_at(Instant::now(), delay).is_none(),
            "still changing"
        );
    }
    std::thread::sleep(Duration::from_millis(350));
    let text = host
        .take_unsaved_state_at(Instant::now(), delay)
        .expect("settled");
    assert!(text.contains("\"enabled\": false"), "{text}");
    assert!(!host.state_pending());
    assert!(
        host.take_unsaved_state_at(Instant::now(), delay).is_none(),
        "written once"
    );

    host.set_enabled("hello", true);
    assert!(host.take_unsaved_state().is_some(), "exit writes at once");
    let _ = std::fs::remove_dir_all(&root);
}

fn app_for(root: &Path) -> crate::app::App {
    crate::app::App::new(
        &crate::backend::Waker::default(),
        app_dirs(root),
        crate::settings::Settings::default(),
        crate::app::AppOptions {
            media_controls: false,
            restore_sign_in: false,
            tray: false,
            autostart: false,
        },
    )
}

#[test]
fn plugin_state_is_written_after_a_pause_and_at_exit() {
    let root = temp_root();
    installed(&root.join("config/plugins"), "hello", "1.0.0", &[]);
    let mut app = app_for(&root);
    let state = state_file(&app.dirs);

    app.plugins
        .request(Request::Enable("hello".to_owned(), false));
    tick(&mut app);
    app.files.flush(fastframe_file::FLUSH_TIMEOUT);
    assert!(!state.exists(), "a change is not written at once");

    save_storage(&mut app);
    app.files.flush(fastframe_file::FLUSH_TIMEOUT);
    let saved = std::fs::read_to_string(&state).expect("written at exit");
    assert!(saved.contains("\"enabled\": false"), "{saved}");

    app.plugins
        .request(Request::Enable("hello".to_owned(), true));
    tick(&mut app);
    std::thread::sleep(Duration::from_millis(1100));
    tick(&mut app);
    app.files.flush(fastframe_file::FLUSH_TIMEOUT);
    let saved = std::fs::read_to_string(&state).expect("written after the pause");
    assert!(saved.contains("\"enabled\": true"), "{saved}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn plugin_requests_run_on_the_runtime_they_are_given() {
    let server = Fixture::start(|_| ok("hi"));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("runtime");
    let root = temp_root();
    super::net_tests::write_plugin(
        &root,
        "fetcher",
        &["127.0.0.1"],
        &format!(
            "spotifast.http.get([==[{}]==], function(r) spotifast.toast(r.body) end)",
            server.url("/")
        ),
    );
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.set_runtime(runtime.handle());
    host.set_state(state::State::parse(
        r#"{"plugins":{"fetcher":{"permissions":{"network":["127.0.0.1"]}}}}"#,
    ));
    host.load_dir(&root);
    let toasts = pump(&mut host, |host| !host.net_busy());
    assert_eq!(toasts, ["hi"]);
    assert!(!host.net.transport().uses_private_runtime());
    let _ = std::fs::remove_dir_all(&root);
}

fn has_text(tree: &egui::accesskit::TreeUpdate, text: &str) -> bool {
    tree.nodes.iter().any(|(_, node)| {
        node.label().is_some_and(|label| label.contains(text))
            || node.value().is_some_and(|value| value.contains(text))
    })
}

fn has_button(tree: &egui::accesskit::TreeUpdate, label: &str) -> bool {
    use egui::accesskit::Role;
    tree.nodes
        .iter()
        .any(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
}

struct Screen {
    ctx: egui::Context,
}

impl Screen {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install(&ctx);
        Self { ctx }
    }

    fn frame(
        &self,
        app: &mut crate::app::App,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 1400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                settings_section(app, ui, "");
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("tree")
    }

    fn click(&self, app: &mut crate::app::App, label: &str) {
        use egui::accesskit::{Action, ActionRequest, Role, TreeId};
        let tree = self.frame(app, vec![]);
        let target = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("missing {label}"));
        let request = egui::Event::AccessKitActionRequest(ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: target,
            action: Action::Click,
            data: None,
        });
        self.frame(app, vec![request]);
        tick(app);
    }

    /// Draws and ticks until `done` holds for what is on screen.
    fn until(
        &self,
        app: &mut crate::app::App,
        done: impl Fn(&egui::accesskit::TreeUpdate) -> bool,
    ) -> egui::accesskit::TreeUpdate {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let tree = self.frame(app, vec![]);
            tick(app);
            if done(&tree) {
                return tree;
            }
            assert!(Instant::now() < deadline, "the section never showed it");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn plugins_section_shows_the_catalog_and_installs_and_updates_from_it() {
    let root = temp_root();
    installed(&root.join("config/plugins"), "hello", "1.0.0", &[]);
    let server = serve(vec![
        Offer::plugin("hello", "2.0.0"),
        Offer::plugin("extra", "0.3.0"),
    ]);
    let mut app = app_for(&root);
    app.plugins.market.set_index_url(&server.url("/index.json"));
    app.plugins.trust_catalog_origin("hello");
    let screen = Screen::new();

    let tree = screen.frame(&mut app, vec![]);
    assert!(
        has_text(&tree, "Loading the catalog"),
        "the section asks for the catalog by itself"
    );
    let tree = screen.until(&mut app, |tree| has_button(tree, "Install"));
    assert!(has_button(&tree, "Update to 2.0.0"));
    assert!(
        has_button(&tree, "Reload"),
        "installed plugins keep their controls"
    );

    screen.click(&mut app, "Install");
    let tree = screen.until(&mut app, |tree| {
        !has_button(tree, "Install") && !has_button(tree, "Installing...")
    });
    assert!(root.join("config/plugins/extra/plugin.toml").is_file());
    assert!(has_button(&tree, "Update to 2.0.0"));

    screen.click(&mut app, "Update to 2.0.0");
    screen.until(&mut app, |tree| !has_button(tree, "Update to 2.0.0"));
    assert_eq!(version_of(&app.plugins, "hello").as_deref(), Some("2.0.0"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn plugins_section_still_works_when_the_catalog_cannot_be_reached() {
    let root = temp_root();
    installed(&root.join("config/plugins"), "hello", "1.0.0", &[]);
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.local_addr().expect("addr").port()
    };
    let mut app = app_for(&root);
    app.plugins
        .market
        .set_index_url(&format!("http://127.0.0.1:{port}/index.json"));
    let screen = Screen::new();
    let tree = screen.until(&mut app, |tree| {
        has_text(tree, "The catalog is not available")
    });

    assert!(has_text(&tree, "hello"));
    assert!(has_button(&tree, "Reload"));
    assert!(has_button(&tree, "Refresh"));
    assert!(!has_button(&tree, "Install"));
    screen.click(&mut app, "Reload");
    let tree = screen.frame(&mut app, vec![]);
    assert!(has_text(&tree, "Running"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn plugin_urls_and_catalog_urls_share_one_rule_set() {
    for url in [
        "https://user@example.com/x",
        "https://example.com:444/x",
        "http://example.com/x",
        "https://example.com/a b",
        "https://example.com\\x",
        "https://[::1]/x",
        "ftp://example.com/x",
    ] {
        assert!(crate::http::sane_url(url).is_err(), "{url}");
        assert!(
            super::net::check_url(url, &["example.com".to_owned()]).is_err(),
            "{url}"
        );
    }
    let url = crate::http::sane_url("https://Example.com/x?y=1#frag").expect("fine");
    assert_eq!(url.as_str(), "https://example.com/x?y=1");
}

#[test]
fn a_plugin_with_the_same_id_but_another_origin_is_never_replaced_by_the_catalog() {
    let root = temp_root();
    let plugins = root.join("plugins");
    installed(&plugins, "hello", "1.0.0", &[("mine.txt", "mine")]);
    let server = serve(vec![Offer::plugin("hello", "2.0.0")]);
    let mut host = host_for(&root, &server);
    refresh(&mut host);
    assert!(
        host.update_for("hello").is_none(),
        "no update for a local plugin"
    );
    assert!(host.installable().is_empty());
    let toasts = install_and_wait(&mut host, "hello");
    assert!(
        toasts
            .iter()
            .any(|toast| toast.contains("not installed from the catalog")),
        "{toasts:?}"
    );
    assert_eq!(version_of(&host, "hello").as_deref(), Some("1.0.0"));
    assert!(plugins.join("hello/mine.txt").is_file());

    host.market
        .set_index_url("https://example.com/other/index.json");
    host.trust_catalog_origin("hello");
    host.market.set_index_url(&server.url("/index.json"));
    assert!(
        host.update_for("hello").is_none(),
        "another catalog's plugin is not ours"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_catalog_install_remembers_its_origin_so_later_updates_are_offered() {
    let root = temp_root();
    let server = serve(vec![Offer::plugin("extra", "1.0.0")]);
    let mut host = host_for(&root, &server);
    refresh(&mut host);
    install_and_wait(&mut host, "extra");
    let saved = host.take_unsaved_state().expect("origin is stored");
    assert!(saved.contains(&server.url("/index.json")), "{saved}");

    let newer = serve(vec![Offer::plugin("extra", "1.1.0")]);
    let moved = saved.replace(&server.url("/index.json"), &newer.url("/index.json"));
    let mut restarted = PluginHost::default();
    restarted.set_proxy(&ProxyConfig::Off);
    restarted.set_state(state::State::parse(&moved));
    restarted.market.set_index_url(&newer.url("/index.json"));
    restarted.load_dir(&root.join("plugins"));
    refresh(&mut restarted);
    assert_eq!(
        restarted.update_for("extra").map(|e| e.version),
        Some("1.1.0".to_owned())
    );

    restarted.market.set_index_url(&server.url("/index.json"));
    assert!(
        restarted.update_for("extra").is_none(),
        "another catalog address"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_update_makes_the_plugin_ask_for_its_network_access_again() {
    let root = temp_root();
    let plugins = root.join("plugins");
    installed(&plugins, "hello", "1.0.0", &[]);
    let network = "[permissions]\nnetwork = [\"127.0.0.1\"]\n";
    std::fs::write(
        plugins.join("hello/plugin.toml"),
        format!("{}{network}", toml_for("hello", "1.0.0")),
    )
    .expect("manifest");
    let toml = format!("{}{network}", toml_for("hello", "2.0.0"));
    let zip = zip_of(&[("plugin.toml", toml.as_bytes()), ("main.lua", b"x")]);
    let server = serve(vec![Offer::new("hello", "2.0.0", zip)]);
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.set_state(state::State::parse(
        r#"{"plugins":{"hello":{"permissions":{"network":["127.0.0.1"]}}}}"#,
    ));
    host.market.set_index_url(&server.url("/index.json"));
    host.load_dir(&plugins);
    host.trust_catalog_origin("hello");
    assert_eq!(host.network_approval("hello"), Approval::Granted);
    refresh(&mut host);
    install_and_wait(&mut host, "hello");
    assert_eq!(version_of(&host, "hello").as_deref(), Some("2.0.0"));
    assert_eq!(
        host.network_approval("hello"),
        Approval::Pending,
        "the new code is not trusted yet"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn starter_plugins_follow_the_catalog_only_when_they_match_its_entry() {
    let root = temp_root();
    let starter = root.join("exe/plugins");
    installed(&starter, "alpha", "1.0.0", &[]);
    installed(&starter, "beta", "1.0.0", &[]);
    let dirs = app_dirs(&root);
    let mut host = PluginHost::load_with_starter(&dirs, Some(&starter));
    let server = serve(vec![
        Offer::plugin("alpha", "1.0.0"),
        Offer::plugin("beta", "2.0.0"),
    ]);
    host.set_proxy(&ProxyConfig::Off);
    host.market.set_index_url(&server.url("/index.json"));
    refresh(&mut host);
    assert!(
        host.update_for("beta").is_none(),
        "differs from the entry: local"
    );
    let saved = host.take_unsaved_state().expect("state");
    assert!(
        saved.contains(&server.url("/index.json")),
        "alpha adopted: {saved}"
    );

    let newer = serve(vec![
        Offer::plugin("alpha", "1.1.0"),
        Offer::plugin("beta", "2.0.0"),
    ]);
    let moved = saved.replace(&server.url("/index.json"), &newer.url("/index.json"));
    let mut again = PluginHost::default();
    again.set_proxy(&ProxyConfig::Off);
    again.set_state(state::State::parse(&moved));
    again.market.set_index_url(&newer.url("/index.json"));
    again.load_dir(&dirs.config.join("plugins"));
    refresh(&mut again);
    assert_eq!(
        again.update_for("alpha").map(|e| e.version),
        Some("1.1.0".to_owned())
    );
    assert!(again.update_for("beta").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_removed_catalog_plugin_forgets_its_origin_and_a_broken_one_can_be_repaired() {
    let root = temp_root();
    let plugins = root.join("plugins");
    installed(&plugins, "hello", "1.0.0", &[]);
    installed(&plugins, "broken", "1.0.0", &[]);
    std::fs::write(plugins.join("broken/plugin.toml"), "id = ").expect("break it");
    let server = serve(vec![
        Offer::plugin("hello", "2.0.0"),
        Offer::plugin("broken", "2.0.0"),
    ]);
    let mut host = host_for(&root, &server);
    host.trust_catalog_origin("hello");
    host.trust_catalog_origin("broken");
    refresh(&mut host);
    assert!(
        host.update_for("broken").is_some(),
        "an unreadable plugin can be repaired"
    );

    std::fs::remove_dir_all(plugins.join("hello")).expect("the owner deletes it");
    host.reload("hello");
    installed(&plugins, "hello", "1.0.0", &[("mine.txt", "mine")]);
    host.reload("hello");
    assert!(
        host.update_for("hello").is_none(),
        "a new plugin with that id is local"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_install_never_replaces_a_folder_that_is_not_the_catalogs_to_replace() {
    let good = plugin_zip("foo", "1.0.0", &[]);
    let sha = sha256_hex(&good);
    let root = temp_root();
    installed(&root, "foo", "0.0.1", &[("mine.txt", "mine")]);
    let error = install::install_zip(&root, &expected("foo", "1.0.0", &sha), &good, false)
        .expect_err("not an update");
    assert!(error.contains("already exists"), "{error}");
    assert!(root.join("foo/mine.txt").is_file());
    assert!(leftovers(&root).is_empty());

    // A folder that differs only in letter case is the same folder on Windows.
    let other = temp_root();
    installed(&other, "Foo", "0.0.1", &[("mine.txt", "mine")]);
    for replace in [false, true] {
        let error = install::install_zip(&other, &expected("foo", "1.0.0", &sha), &good, replace)
            .expect_err("a case variant is not ours");
        assert!(error.contains("already exists"), "{error}");
    }
    assert!(other.join("Foo/mine.txt").is_file());

    install::install_zip(&root, &expected("foo", "1.0.0", &sha), &good, true).expect("an update");
    assert!(!root.join("foo/mine.txt").exists());
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn a_folder_dropped_in_while_the_app_runs_is_not_overwritten_by_an_install() {
    let root = temp_root();
    let server = serve(vec![Offer::plugin("extra", "1.0.0")]);
    let mut host = host_for(&root, &server);
    refresh(&mut host);
    installed(
        &root.join("plugins"),
        "extra",
        "0.0.1",
        &[("mine.txt", "mine")],
    );
    let toasts = install_and_wait(&mut host, "extra");
    assert!(
        toasts
            .iter()
            .any(|toast| toast.starts_with("Couldn't install extra")),
        "{toasts:?}"
    );
    assert!(root.join("plugins/extra/mine.txt").is_file());
    assert!(leftovers(&root.join("plugins")).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn origins_of_folders_that_vanished_are_forgotten_on_load_and_reload_all() {
    let root = temp_root();
    let plugins = root.join("plugins");
    installed(&plugins, "kept", "1.0.0", &[]);
    let state = r#"{"plugins":{"gone":{"origin":"X"},"kept":{"origin":"X"}}}"#;
    let mut host = PluginHost::default();
    host.set_state(state::State::parse(state));
    host.load_dir(&plugins);
    let saved = host
        .take_unsaved_state()
        .expect("the stale origin is dropped");
    assert_eq!(
        saved.matches("origin").count(),
        1,
        "only kept's origin stays: {saved}"
    );

    let state = r#"{"plugins":{"kept":{"origin":"X"}}}"#;
    let mut host = PluginHost::default();
    host.set_state(state::State::parse(state));
    host.load_dir(&plugins);
    std::fs::remove_dir_all(plugins.join("kept")).expect("removed while the app is closed");
    host.reload_all();
    installed(&plugins, "kept", "1.0.0", &[("mine.txt", "mine")]);
    host.reload_all();
    let saved = host.take_unsaved_state().expect("the origin was dropped");
    assert!(
        !saved.contains("origin"),
        "the owner's own plugin is local: {saved}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn catalog_entries_need_a_plain_version_and_show_no_hidden_characters() {
    let sha = "a".repeat(64);
    let entry = |id: &str, name: &str, version: &str| {
        json!({"id": id, "name": name, "version": version, "author": "A\u{202e}B\u{200b}",
               "description": "x\u{2066}y\u{7}z", "url": "https://example.com/x.zip", "sha256": sha})
    };
    let index = json!({"format": 1, "plugins": [
        entry("a", "Nice\u{202e}Name\u{200d}", "1.0.0"),
        entry("b", "B", "../../escaped"),
        entry("c", "C", "1.0/0"),
        entry("d", "D", ""),
        entry("e", "\u{200b}\u{202e}", "1.0.0"),
    ]});
    let entries = parse_index(index.to_string().as_bytes()).expect("parses");
    let ids: Vec<_> = entries.iter().map(|entry| entry.id.as_str()).collect();
    assert_eq!(ids, ["a"]);
    assert_eq!(entries[0].name, "NiceName");
    assert_eq!(entries[0].author, "AB");
    assert_eq!(entries[0].description, "xyz");
}

#[test]
fn a_fresh_install_starts_without_the_storage_and_settings_of_an_earlier_plugin() {
    let root = temp_root();
    let server = serve(vec![Offer::plugin("extra", "1.0.0")]);
    let state_dir = root.join("state");
    std::fs::create_dir_all(&state_dir).expect("state dir");
    std::fs::write(state_dir.join("extra.json"), r#"{"old":1}"#).expect("old storage");
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.set_storage_dir(state_dir.clone());
    host.set_state(state::State::parse(
        r#"{"plugins":{"extra":{"enabled":false,"settings":{"k":"old"},"permissions":{"network":["a.example.com"]}}}}"#,
    ));
    host.market.set_index_url(&server.url("/index.json"));
    host.load_dir(&root.join("plugins"));
    refresh(&mut host);
    install_and_wait(&mut host, "extra");
    assert!(!state_dir.join("extra.json").exists());
    let saved = host.take_unsaved_state().expect("state");
    assert!(
        !saved.contains("old") && !saved.contains("a.example.com"),
        "{saved}"
    );
    assert!(
        host.plugins()
            .any(|info| info.id == "extra" && info.status == Status::Running)
    );
    let _ = std::fs::remove_dir_all(&root);
}
