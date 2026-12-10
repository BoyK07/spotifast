//! Network permission and request tests. The fixture is a tiny HTTP server on
//! the loopback interface; nothing leaves the machine.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::net::{check_url, normalize_host};
use super::*;
use crate::settings::ProxyConfig;

static NEXT: AtomicUsize = AtomicUsize::new(0);

pub(super) fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "spotifast-plugins-net-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

pub(super) fn reply(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

pub(super) fn ok(body: &str) -> Vec<u8> {
    reply("200 OK", &[], body.as_bytes())
}

pub(super) struct Fixture {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
}

impl Fixture {
    /// Serves each connection with `respond(request text)`.
    pub(super) fn start(respond: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().expect("addr").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let respond = Arc::new(respond);
        let (log, halt) = (Arc::clone(&seen), Arc::clone(&stop));
        std::thread::spawn(move || {
            while !halt.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (log, respond) = (Arc::clone(&log), Arc::clone(&respond));
                        std::thread::spawn(move || serve(stream, &log, &*respond));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Self { port, seen, stop }
    }

    pub(super) fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub(super) fn requests(&self) -> Vec<String> {
        self.seen.lock().expect("log").clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn serve(mut stream: TcpStream, log: &Mutex<Vec<String>>, respond: &dyn Fn(&str) -> Vec<u8>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
        }
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).to_string();
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while data.len() < head_end + length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
        }
    }
    let request = String::from_utf8_lossy(&data).to_string();
    log.lock().expect("log").push(request.clone());
    let _ = stream.write_all(&respond(&request));
}

pub(super) fn write_plugin(root: &Path, id: &str, network: &[&str], lua: &str) {
    let hosts = network
        .iter()
        .map(|host| format!("\"{host}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let permissions = if network.is_empty() {
        String::new()
    } else {
        format!("[permissions]\nnetwork = [{hosts}]\n")
    };
    let manifest = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi_version = 1\n\
         entry = \"main.lua\"\n{permissions}"
    );
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).expect("create dir");
    std::fs::write(dir.join("plugin.toml"), manifest).expect("manifest");
    std::fs::write(dir.join("main.lua"), lua).expect("entry");
}

fn host_with(root: &Path, id: &str, network: &[&str], lua: &str) -> PluginHost {
    write_plugin(root, id, network, lua);
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.load_dir(root);
    host
}

/// A host that already holds the owner's approval of `network` for `id`.
fn host_granted(root: &Path, id: &str, network: &[&str], lua: &str) -> PluginHost {
    write_plugin(root, id, network, lua);
    let hosts = network
        .iter()
        .map(|host| format!("\"{host}\""))
        .collect::<Vec<_>>()
        .join(",");
    let mut host = PluginHost::default();
    host.set_proxy(&ProxyConfig::Off);
    host.set_state(state::State::parse(&format!(
        "{{\"plugins\":{{\"{id}\":{{\"permissions\":{{\"network\":[{hosts}]}}}}}}}}"
    )));
    host.load_dir(root);
    host
}

fn get_and_toast(url: &str) -> String {
    format!(
        r#"spotifast.http.get([==[{url}]==], function(r)
             spotifast.toast(tostring(r.ok) .. "|" .. tostring(r.status) .. "|" .. tostring(r.error) .. "|" .. tostring(r.body))
           end)"#
    )
}

/// Ticks until `count` plugin toasts arrived and returns their texts.
fn toasts_until(host: &mut PluginHost, count: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut messages = Vec::new();
    while messages.len() < count {
        for notice in host.tick(Observation::default()) {
            match notice {
                Notice::Toast { message, .. } => messages.push(message),
                Notice::Disabled { error, .. } => panic!("plugin failed: {error}"),
            }
        }
        assert!(Instant::now() < deadline, "no result arrived: {messages:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    messages
}

fn next_toast(host: &mut PluginHost) -> String {
    toasts_until(host, 1).remove(0)
}

fn allowed(hosts: &[&str]) -> Vec<String> {
    hosts.iter().map(|host| (*host).to_owned()).collect()
}

#[test]
fn plugin_without_a_network_permission_gets_an_error_result_and_no_request_is_sent() {
    let server = Fixture::start(|_| ok("secret"));
    let root = temp_root();
    let mut host = host_with(&root, "quiet", &[], &get_and_toast(&server.url("/")));
    let result = next_toast(&mut host);
    assert!(
        result.starts_with("false|nil|network access to 127.0.0.1 is not permitted"),
        "{result}"
    );
    assert!(server.requests().is_empty());
}

#[test]
fn network_permission_not_yet_approved_blocks_requests_until_the_owner_allows_it() {
    let server = Fixture::start(|_| ok("hello"));
    let root = temp_root();
    let mut host = host_with(
        &root,
        "ask",
        &["127.0.0.1"],
        &get_and_toast(&server.url("/")),
    );
    assert_eq!(host.network_approval("ask"), Approval::Pending);
    let result = next_toast(&mut host);
    assert!(result.starts_with("false|nil|network access"), "{result}");
    assert!(server.requests().is_empty());

    host.set_network_approval("ask", true);
    assert_eq!(host.network_approval("ask"), Approval::Granted);
    host.reload("ask");
    assert_eq!(next_toast(&mut host), "true|200|nil|hello");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn network_permission_denied_or_revoked_blocks_requests_and_drops_pending_results() {
    let server = Fixture::start(|_| {
        std::thread::sleep(Duration::from_millis(300));
        ok("late")
    });
    let root = temp_root();
    let mut host = host_granted(
        &root,
        "revoke",
        &["127.0.0.1"],
        &get_and_toast(&server.url("/")),
    );
    host.tick(Observation::default());
    assert!(host.net_busy(), "the request runs");
    host.set_network_approval("revoke", false);
    assert_eq!(host.network_approval("revoke"), Approval::Denied);
    std::thread::sleep(Duration::from_millis(600));
    let notices = host.tick(Observation::default());
    assert!(
        notices.iter().all(
            |notice| !matches!(notice, Notice::Toast { message, .. } if message.contains("late"))
        ),
        "a result for a revoked plugin never reaches the plugin"
    );
    assert!(!host.net_busy());
}

#[test]
fn network_approval_is_stored_in_plugins_json_and_changed_hosts_ask_again() {
    let root = temp_root();
    write_plugin(&root, "keep", &["a.example.com"], "-- ok");
    let mut host = PluginHost::default();
    host.load_dir(&root);
    host.set_network_approval("keep", true);
    let text = host.take_unsaved_state().expect("a decision is saved");
    assert!(text.contains("a.example.com"), "{text}");

    let mut again = PluginHost::default();
    again.set_state(state::State::parse(&text));
    again.load_dir(&root);
    assert_eq!(again.network_approval("keep"), Approval::Granted);

    write_plugin(&root, "keep", &["a.example.com", "b.example.com"], "-- ok");
    again.reload("keep");
    assert_eq!(again.network_approval("keep"), Approval::Pending);
    write_plugin(&root, "keep", &["a.example.com"], "-- ok");
    again.reload("keep");
    assert_eq!(again.network_approval("keep"), Approval::Granted);
    again.set_network_approval("keep", false);
    let text = again.take_unsaved_state().expect("revocation is saved");
    let mut third = PluginHost::default();
    third.set_state(state::State::parse(&text));
    third.load_dir(&root);
    assert_eq!(third.network_approval("keep"), Approval::Denied);
}

#[test]
fn manifest_network_hosts_must_be_plain_host_names() {
    for bad in [
        "https://example.com",
        "example.com/path",
        "example.com:8080",
        "user@example.com",
        "*.example.com",
        "exa mple.com",
        "example.com\\evil",
        "",
        "intranet",
        "0x7f.1",
        "bücher.example",
    ] {
        assert!(normalize_host(bad).is_err(), "{bad:?} should be refused");
    }
    assert_eq!(
        normalize_host(" API.Example.com ").as_deref(),
        Ok("api.example.com")
    );
    let manifest = |hosts: &str| {
        Manifest::parse(&format!(
            "id = \"p\"\nname = \"p\"\nversion = \"1\"\napi_version = 1\nentry = \"m.lua\"\n\
             [permissions]\nnetwork = {hosts}\n"
        ))
    };
    assert!(manifest("[\"https://x.com\"]").is_err());
    let parsed = manifest("[\"Lyrics.Example.com\", \"lyrics.example.com\"]").expect("parses");
    assert_eq!(parsed.permissions.network, ["lyrics.example.com"]);
}

#[test]
fn plugin_urls_are_parsed_and_unsafe_ones_refused() {
    let hosts = allowed(&["example.com", "127.0.0.1"]);
    assert!(check_url("https://example.com/a?b=c#frag", &hosts).is_ok());
    assert!(check_url("http://127.0.0.1:8080/x", &hosts).is_ok());
    for (url, why) in [
        ("https://user:pw@example.com/", "credentials"),
        ("https://user@example.com/", "credentials"),
        ("https://example.com@evil.com/", "credentials"),
        ("https://evil.com\\@example.com/", "forbidden"),
        ("https://example.com\\evil.com/", "forbidden"),
        ("https://example.com/\n", "forbidden"),
        ("https://example.com/a b", "forbidden"),
        ("https://exam\u{0}ple.com/", "forbidden"),
        ("https://example.com/\u{e9}", "forbidden"),
        ("http://example.com/", "use https"),
        ("ftp://example.com/", "use https"),
        ("file:///etc/passwd", "host name"),
        ("https://example.com:8443/", "ports"),
        ("https://sub.example.com/", "not permitted"),
        ("https://example.com.evil.com/", "not permitted"),
        ("https://example.com./", "not permitted"),
        ("https://[::1]/", "host name"),
        ("//example.com/", "invalid"),
        ("example.com", "invalid"),
        ("", "invalid"),
    ] {
        let error = check_url(url, &hosts).expect_err(url);
        assert!(error.contains(why), "{url:?}: {error}");
    }
    let long = format!("https://example.com/{}", "a".repeat(3000));
    assert!(check_url(&long, &hosts).is_err());
    assert_eq!(
        check_url("https://EXAMPLE.com/x#y", &hosts).map(|url| url.to_string()),
        Ok("https://example.com/x".to_owned())
    );
}

#[test]
fn request_to_a_url_outside_the_approved_hosts_fails_without_contacting_anyone() {
    let server = Fixture::start(|_| ok("nope"));
    let root = temp_root();
    let url = format!("http://localhost:{}/", server.port);
    let mut host = host_granted(&root, "narrow", &["127.0.0.1"], &get_and_toast(&url));
    let result = next_toast(&mut host);
    assert!(
        result.contains("network access to localhost is not permitted"),
        "{result}"
    );
    assert!(server.requests().is_empty());
}

#[test]
fn redirect_to_a_host_outside_the_approved_hosts_is_refused_but_an_approved_one_is_followed() {
    let other = Fixture::start(|_| ok("outside"));
    let outside = format!("http://localhost:{}/loot", other.port);
    let server = Fixture::start(move |request| {
        if request.starts_with("GET /away") {
            reply("302 Found", &[("Location", &outside)], b"")
        } else if request.starts_with("GET /near") {
            reply("302 Found", &[("Location", "/final")], b"")
        } else {
            ok("final")
        }
    });
    let root = temp_root();
    let lua = format!(
        "{}\n{}",
        get_and_toast(&server.url("/away")),
        get_and_toast(&server.url("/near"))
    );
    let mut host = host_granted(&root, "hops", &["127.0.0.1"], &lua);
    let mut results = toasts_until(&mut host, 2);
    results.sort();
    assert_eq!(
        results[0],
        "false|nil|redirect refused: network access to localhost is not permitted for this plugin|nil"
    );
    assert_eq!(results[1], "true|200|nil|final");
    assert!(
        other.requests().is_empty(),
        "the outside host was never contacted"
    );
}

#[test]
fn redirects_stop_after_a_few_hops_and_are_not_followed_for_post() {
    let server = Fixture::start(|_| reply("302 Found", &[("Location", "/again")], b""));
    let root = temp_root();
    let lua = format!(
        "{}\nspotifast.http.post([==[{}]==], \"x\", function(r) spotifast.toast(\"post:\" .. tostring(r.error)) end)",
        get_and_toast(&server.url("/")),
        server.url("/")
    );
    let mut host = host_granted(&root, "loop", &["127.0.0.1"], &lua);
    let mut results = toasts_until(&mut host, 2);
    results.sort();
    assert!(results[0].contains("too many redirects"), "{results:?}");
    assert_eq!(results[1], "post:redirects are not followed for POST");
}

#[test]
fn response_larger_than_the_limit_is_an_error_whether_or_not_the_size_is_announced() {
    let server = Fixture::start(|request| {
        if request.starts_with("GET /announced") {
            reply("200 OK", &[], &vec![b'x'; 5000])
        } else {
            let mut bytes = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
            bytes.extend(vec![b'y'; 5000]);
            bytes
        }
    });
    let root = temp_root();
    let lua = format!(
        "{}\n{}",
        get_and_toast(&server.url("/announced")),
        get_and_toast(&server.url("/silent"))
    );
    let mut host = host_granted(&root, "big", &["127.0.0.1"], &lua);
    host.net.limits.max_response = 1000;
    for result in toasts_until(&mut host, 2) {
        assert!(
            result.contains("response is larger than 1000 bytes"),
            "{result}"
        );
    }
}

#[test]
fn request_that_takes_too_long_times_out_with_an_error_result() {
    let server = Fixture::start(|_| {
        std::thread::sleep(Duration::from_millis(1500));
        ok("slow")
    });
    let root = temp_root();
    let mut host = host_granted(
        &root,
        "slow",
        &["127.0.0.1"],
        &get_and_toast(&server.url("/")),
    );
    host.net.limits.timeout = Duration::from_millis(200);
    let started = Instant::now();
    let result = next_toast(&mut host);
    assert!(result.starts_with("false|nil|"), "{result}");
    assert!(started.elapsed() < Duration::from_millis(1400));
}

#[test]
fn request_runs_off_the_ui_thread_and_the_result_arrives_on_a_later_tick() {
    let server = Fixture::start(|_| {
        std::thread::sleep(Duration::from_millis(400));
        ok("later")
    });
    let root = temp_root();
    let mut host = host_granted(
        &root,
        "async",
        &["127.0.0.1"],
        &get_and_toast(&server.url("/")),
    );
    let started = Instant::now();
    let first = host.tick(Observation::default());
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "the tick must not wait"
    );
    assert!(first.is_empty());
    assert!(host.net_busy());
    assert_eq!(next_toast(&mut host), "true|200|nil|later");
    assert!(!host.net_busy());
}

#[test]
fn requests_carry_no_cookies_credentials_or_plugin_chosen_headers() {
    let server =
        Fixture::start(|_| reply("200 OK", &[("Set-Cookie", "session=abc; Path=/")], b"hi"));
    let root = temp_root();
    let lua = format!(
        r#"{first}
           local second_sent = false
           spotifast.on("playback_changed", function()
             if second_sent then return end
             second_sent = true
             local ok = pcall(spotifast.http.get, "{url}", function() end, {{ headers = {{ Authorization = "Bearer x" }} }})
             spotifast.toast("headers option accepted: " .. tostring(ok))
             {second}
           end)"#,
        first = get_and_toast(&server.url("/one")),
        url = server.url("/x"),
        second = get_and_toast(&server.url("/two")),
    );
    let mut host = host_granted(&root, "clean", &["127.0.0.1"], &lua);
    assert_eq!(next_toast(&mut host), "true|200|nil|hi");
    let playing = Observation {
        now: Some(Snapshot {
            uri: "spotify:track:1".into(),
            title: "t".into(),
            artists: vec![],
            album: String::new(),
            art_url: None,
            duration_ms: 1,
            position_ms: 0,
            lyrics_shift_ms: 0,
            playing: true,
            is_episode: false,
            shuffle: false,
            repeat: Repeat::Off,
            volume_percent: 1,
            device: None,
        }),
        ..Observation::default()
    };
    let mut toasts = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while toasts.len() < 2 && Instant::now() < deadline {
        for notice in host.tick(playing.clone()) {
            if let Notice::Toast { message, .. } = notice {
                toasts.push(message);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        toasts.contains(&"headers option accepted: false".to_owned()),
        "{toasts:?}"
    );
    assert!(toasts.contains(&"true|200|nil|hi".to_owned()), "{toasts:?}");
    for request in server.requests() {
        let lower = request.to_ascii_lowercase();
        for forbidden in ["cookie:", "authorization:", "bearer", "token", "referer:"] {
            assert!(!lower.contains(forbidden), "{forbidden} leaked: {request}");
        }
    }
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn post_sends_the_body_with_an_allowed_content_type_only() {
    let server = Fixture::start(|_| ok("done"));
    let root = temp_root();
    let url = server.url("/submit");
    let lua = format!(
        r#"spotifast.http.post([==[{url}]==], '{{"a":1}}', function(r) spotifast.toast("json:" .. tostring(r.ok)) end,
             {{ content_type = "application/json" }})
           local ok, err = pcall(spotifast.http.post, [==[{url}]==], "x", function() end, {{ content_type = "text/html" }})
           spotifast.toast("html:" .. tostring(ok))"#
    );
    let mut host = host_granted(&root, "poster", &["127.0.0.1"], &lua);
    let mut results = toasts_until(&mut host, 2);
    results.sort();
    assert_eq!(results, ["html:false", "json:true"]);
    let request = &server.requests()[0];
    assert!(request.starts_with("POST /submit"), "{request}");
    assert!(
        request
            .to_ascii_lowercase()
            .contains("content-type: application/json")
    );
    assert!(request.ends_with("{\"a\":1}"), "{request}");
}

#[test]
fn oversized_post_bodies_and_floods_of_requests_get_error_results() {
    let server = Fixture::start(|_| {
        std::thread::sleep(Duration::from_millis(200));
        ok("ok")
    });
    let root = temp_root();
    let url = server.url("/");
    let lua = format!(
        r#"spotifast.http.post([==[{url}]==], string.rep("a", 5000), function(r) spotifast.toast("body:" .. tostring(r.error)) end)
           for i = 1, 6 do
             spotifast.http.get([==[{url}]==], function(r) spotifast.toast("n" .. i .. ":" .. tostring(r.ok) .. ":" .. tostring(r.error)) end)
           end"#
    );
    let mut host = host_granted(&root, "flood", &["127.0.0.1"], &lua);
    host.net.limits.max_body = 1000;
    let results = toasts_until(&mut host, 7);
    assert!(
        results
            .iter()
            .any(|r| r == "body:request body is larger than 1000 bytes"),
        "{results:?}"
    );
    let refused = results
        .iter()
        .filter(|r| r.contains("too many pending requests"))
        .count();
    assert_eq!(refused, 3, "{results:?}");
}

#[test]
fn an_invalid_proxy_setting_blocks_plugin_requests_instead_of_bypassing_it() {
    let server = Fixture::start(|_| ok("direct"));
    let root = temp_root();
    let mut host = host_granted(
        &root,
        "proxy",
        &["127.0.0.1"],
        &get_and_toast(&server.url("/")),
    );
    host.set_proxy(&ProxyConfig::Invalid("bad proxy".to_owned()));
    let result = next_toast(&mut host);
    assert!(result.starts_with("false|nil|bad proxy"), "{result}");
    assert!(server.requests().is_empty());
}

#[test]
fn plugins_have_no_way_to_read_credentials_or_raw_sockets() {
    let root = temp_root();
    let mut host = host_with(
        &root,
        "snoop",
        &[],
        r#"local names = {}
           for k in pairs(spotifast) do names[#names + 1] = k end
           for k in pairs(spotifast.http) do names[#names + 1] = "http." .. k end
           table.sort(names)
           local found = {}
           for _, name in ipairs(names) do
             local lower = name:lower()
             if lower:find("token", 1, true) or lower:find("cookie", 1, true)
               or lower:find("credential", 1, true) or lower:find("auth", 1, true)
               or lower:find("socket", 1, true) then
               found[#found + 1] = name
             end
           end
           spotifast.toast("found:" .. table.concat(found, ","))
           spotifast.toast("env:" .. tostring(os) .. tostring(io) .. tostring(package) .. tostring(debug))"#,
    );
    let notices = host.tick(Observation::default());
    let messages: Vec<_> = notices
        .iter()
        .filter_map(|notice| match notice {
            Notice::Toast { message, .. } => Some(message.as_str()),
            Notice::Disabled { .. } => None,
        })
        .collect();
    assert_eq!(messages, ["found:", "env:nilnilnilnil"]);
}

#[test]
fn network_prompt_in_the_plugins_section_allows_and_revokes_access() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};

    let server = Fixture::start(|_| ok("served"));
    let root = temp_root();
    let config = root.join("config");
    write_plugin(
        &config.join("plugins"),
        "wants-net",
        &["127.0.0.1"],
        &get_and_toast(&server.url("/")),
    );
    let mut app = crate::app::App::new(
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
    app.plugins.set_proxy(&ProxyConfig::Off);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::theme::install(&ctx);

    let frame = |app: &mut crate::app::App, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                plugins_page(app, ui);
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("tree")
    };
    let click = |app: &mut crate::app::App, label: &str| {
        let tree = frame(app, vec![]);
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
        frame(app, vec![request]);
        tick(app);
        frame(app, vec![])
    };
    let has_button = |tree: &egui::accesskit::TreeUpdate, label: &str| {
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
    };

    let cards = frame(&mut app, vec![]);
    let card = cards
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == Role::Button
                && node
                    .label()
                    .is_some_and(|label| label.starts_with("wants-net, "))
        })
        .map(|(id, _)| *id)
        .expect("the plugin's card");
    frame(
        &mut app,
        vec![egui::Event::AccessKitActionRequest(ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: card,
            action: Action::Click,
            data: None,
        })],
    );
    let tree = frame(&mut app, vec![]);
    assert!(has_button(&tree, "Allow") && has_button(&tree, "Deny"));
    assert!(!has_button(&tree, "Revoke"));
    let tree = click(&mut app, "Allow");
    assert!(has_button(&tree, "Revoke") && !has_button(&tree, "Allow"));
    assert_eq!(app.plugins.network_approval("wants-net"), Approval::Granted);
    save_storage(&mut app);
    app.files.flush(fastframe_file::FLUSH_TIMEOUT);
    let saved = std::fs::read_to_string(state_file(&app.dirs)).unwrap_or_default();
    assert!(saved.contains("127.0.0.1"), "{saved}");

    let tree = click(&mut app, "Revoke");
    assert!(has_button(&tree, "Allow") && !has_button(&tree, "Deny"));
    assert_eq!(app.plugins.network_approval("wants-net"), Approval::Denied);
    let tree = click(&mut app, "Allow");
    assert!(has_button(&tree, "Revoke"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn disabling_the_last_plugin_mid_request_still_drains_the_request() {
    let server = Fixture::start(|_| {
        std::thread::sleep(Duration::from_millis(200));
        ok("late")
    });
    let root = temp_root();
    let mut host = host_granted(
        &root,
        "gone",
        &["127.0.0.1"],
        &get_and_toast(&server.url("/")),
    );
    host.tick(Observation::default());
    assert!(host.net_busy());
    host.set_enabled("gone", false);
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        host.due(Instant::now()),
        "the finished request needs a tick"
    );
    host.tick(Observation::default());
    assert!(!host.net_busy());
}

/// A runtime owned by another thread, as the backend's is; the calling
/// thread has no tokio context.
fn backend_like_runtime() -> (tokio::runtime::Handle, std::sync::mpsc::Sender<()>) {
    let (handle_tx, handle_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        handle_tx.send(runtime.handle().clone()).expect("handle");
        let _ = stop_rx.recv();
    });
    (handle_rx.recv().expect("handle"), stop_tx)
}

#[test]
fn requests_work_from_a_thread_without_a_tokio_context_on_a_backend_owned_runtime() {
    assert!(tokio::runtime::Handle::try_current().is_err());
    let (handle, _stop) = backend_like_runtime();
    let server = Fixture::start(|_| ok("hello"));
    let root = temp_root();
    let mut host = host_granted(
        &root,
        "plain-thread",
        &["127.0.0.1"],
        &get_and_toast(&server.url("/")),
    );
    host.set_runtime(&handle);
    assert_eq!(next_toast(&mut host), "true|200|nil|hello");
}

#[test]
fn unapproved_request_on_a_backend_owned_runtime_gets_an_error_result_not_a_panic() {
    let (handle, _stop) = backend_like_runtime();
    let root = temp_root();
    let mut host = host_with(
        &root,
        "unapproved",
        &["127.0.0.1"],
        &get_and_toast("https://127.0.0.1/"),
    );
    host.set_runtime(&handle);
    let result = next_toast(&mut host);
    assert!(result.starts_with("false|nil|"), "{result}");
}
