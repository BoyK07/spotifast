//! Network access for plugins: URL validation, the Lua `spotifast.http`
//! functions, and the blocking fetch that runs on a worker thread.
//!
//! A plugin never touches a socket. It queues a [`Request`]; the host checks
//! the URL against the hosts the owner approved, fetches it off the UI thread
//! with the app's proxy settings, and hands the result to the callback on a
//! later tick. Requests carry no cookies, no credentials and no
//! plugin-chosen headers.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use mlua::{Function, Lua, Table, Value};
use reqwest::Url;
use reqwest::header::{CONTENT_TYPE, LOCATION};

use crate::settings::ProxyConfig;

const MAX_URL_BYTES: usize = 2048;
const MAX_HOSTS: usize = 16;
const MAX_HOST_BYTES: usize = 253;
/// Callbacks a plugin may have waiting at once.
const MAX_OUTSTANDING: usize = 4;
const DEFAULT_CONTENT_TYPE: &str = "text/plain; charset=utf-8";
const CONTENT_TYPES: [(&str, &str); 3] = [
    ("text/plain", DEFAULT_CONTENT_TYPE),
    ("application/json", "application/json"),
    (
        "application/x-www-form-urlencoded",
        "application/x-www-form-urlencoded",
    ),
];

/// Request ids are unique across plugins and reloads, so a result that
/// arrives after its plugin was reloaded finds no callback.
static NEXT_ID: AtomicI64 = AtomicI64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub id: i64,
    pub method: Method,
    pub url: String,
    pub body: Vec<u8>,
    pub content_type: &'static str,
    /// Set when the request must not start; the callback gets this error.
    pub rejected: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

pub type Outcome = Result<Reply, String>;

#[derive(Clone, Debug)]
pub struct Limits {
    pub timeout: Duration,
    pub max_response: usize,
    pub max_redirects: usize,
    pub max_body: usize,
    pub max_in_flight: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            max_response: 1024 * 1024,
            max_redirects: 3,
            max_body: 256 * 1024,
            max_in_flight: 8,
        }
    }
}

/// Loopback hosts (plain http, any port) exist for the tests' local server;
/// in a real build a plugin can only reach public https hosts.
fn is_loopback(host: &str) -> bool {
    cfg!(test)
        && (host == "localhost"
            || host
                .parse::<Ipv4Addr>()
                .is_ok_and(|address| address.is_loopback()))
}

/// Text that is about to be parsed as (part of) a URL must be plain ASCII
/// without whitespace, control characters or backslashes, which URL parsers
/// treat as slashes.
fn clean(raw: &str) -> Result<(), String> {
    if raw.len() > MAX_URL_BYTES {
        return Err("URL is too long".to_owned());
    }
    let forbidden = raw
        .chars()
        .any(|c| !c.is_ascii() || c.is_control() || c.is_whitespace() || c == '\\');
    if forbidden {
        return Err("URL contains forbidden characters".to_owned());
    }
    Ok(())
}

/// Checks one manifest host: a plain lowercase DNS name or IPv4 address, no
/// scheme, port, path, userinfo or wildcard.
pub fn normalize_host(raw: &str) -> Result<String, String> {
    let host = raw.trim().to_ascii_lowercase();
    let plain = !host.is_empty()
        && host.len() <= MAX_HOST_BYTES
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    let parsed = Url::parse(&format!("https://{host}/")).ok();
    let canonical = parsed.as_ref().and_then(Url::host_str) == Some(host.as_str());
    if !plain || !canonical || !(host.contains('.') || host == "localhost") {
        return Err(format!(
            "invalid network host {raw:?}: use a plain host name such as api.example.com"
        ));
    }
    Ok(host)
}

/// Normalises a manifest's host list, dropping duplicates.
pub fn normalize_hosts(raw: &[String]) -> Result<Vec<String>, String> {
    if raw.len() > MAX_HOSTS {
        return Err(format!(
            "permissions.network lists more than {MAX_HOSTS} hosts"
        ));
    }
    let mut hosts: Vec<String> = Vec::new();
    for entry in raw {
        let host = normalize_host(entry)?;
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    Ok(hosts)
}

/// Parses `raw` and accepts it only for an exact host in `allowed`: https
/// (plain http only for loopback), no userinfo, no custom port (loopback
/// excepted).
pub fn check_url(raw: &str, allowed: &[String]) -> Result<Url, String> {
    clean(raw)?;
    let mut url = Url::parse(raw).map_err(|error| format!("invalid URL: {error}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URL must not contain credentials".to_owned());
    }
    let host = match url.host_str() {
        Some(host) if !host.starts_with('[') && !host.is_empty() => host.to_owned(),
        _ => return Err("URL needs a host name".to_owned()),
    };
    let loopback = is_loopback(&host);
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        scheme => return Err(format!("{scheme} URLs are not allowed, use https")),
    }
    if !loopback && url.port().is_some() {
        return Err("custom ports are not allowed".to_owned());
    }
    if !allowed.contains(&host) {
        return Err(format!(
            "network access to {host} is not permitted for this plugin"
        ));
    }
    url.set_fragment(None);
    Ok(url)
}

/// Follows redirects by hand so that every hop is checked like the first
/// request. Runs on a worker thread.
pub fn fetch(
    proxy: &ProxyConfig,
    limits: &Limits,
    request: &Request,
    allowed: &[String],
) -> Outcome {
    let started = Instant::now();
    let mut url = check_url(&request.url, allowed)?;
    for hop in 0..=limits.max_redirects {
        let remaining = limits
            .timeout
            .checked_sub(started.elapsed())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| "request timed out".to_owned())?;
        let client = crate::http::blocking_builder(proxy)?
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .timeout(remaining)
            .build()
            .map_err(|error| error.without_url().to_string())?;
        let call = match request.method {
            Method::Get => client.get(url.clone()),
            Method::Post => client
                .post(url.clone())
                .header(CONTENT_TYPE, request.content_type)
                .body(request.body.clone()),
        };
        let response = call
            .send()
            .map_err(|error| error.without_url().to_string())?;
        if response.status().is_redirection() {
            if request.method == Method::Post {
                return Err("redirects are not followed for POST".to_owned());
            }
            if hop == limits.max_redirects {
                return Err("too many redirects".to_owned());
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| "redirect without a location".to_owned())?;
            url = clean(location)
                .and_then(|()| {
                    url.join(location)
                        .map_err(|error| format!("invalid URL: {error}"))
                })
                .and_then(|next| check_url(next.as_str(), allowed))
                .map_err(|error| format!("redirect refused: {error}"))?;
            continue;
        }
        return read_reply(response, limits.max_response);
    }
    Err("too many redirects".to_owned())
}

fn read_reply(response: reqwest::blocking::Response, max: usize) -> Outcome {
    let too_large = || format!("response is larger than {max} bytes");
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(too_large());
    }
    let status = response.status().as_u16();
    let mut body = Vec::new();
    response
        .take(max as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|error| error.to_string())?;
    if body.len() > max {
        return Err(too_large());
    }
    Ok(Reply { status, body })
}

/// A finished request, on its way back to the plugin that made it.
pub struct Done {
    pub plugin: String,
    pub id: i64,
    pub outcome: Outcome,
}

/// Starts requests on worker threads and collects what they bring back.
pub struct Dispatcher {
    pub limits: Limits,
    proxy: ProxyConfig,
    sender: Sender<Done>,
    receiver: Receiver<Done>,
    in_flight: usize,
}

impl Default for Dispatcher {
    fn default() -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        Self {
            limits: Limits::default(),
            proxy: ProxyConfig::default(),
            sender,
            receiver,
            in_flight: 0,
        }
    }
}

impl Dispatcher {
    /// Requests follow the app's proxy settings.
    pub fn set_proxy(&mut self, proxy: &ProxyConfig) {
        if self.proxy != *proxy {
            proxy.clone_into(&mut self.proxy);
        }
    }

    pub fn busy(&self) -> bool {
        self.in_flight > 0
    }

    /// Validates `request` against `allowed` and starts it. An `Err` is the
    /// result to hand the plugin at once.
    pub fn start(
        &mut self,
        plugin: &str,
        request: Request,
        allowed: &[String],
    ) -> Result<(), String> {
        if let Some(reason) = request.rejected {
            return Err(reason);
        }
        if request.body.len() > self.limits.max_body {
            return Err(format!(
                "request body is larger than {} bytes",
                self.limits.max_body
            ));
        }
        check_url(&request.url, allowed)?;
        if self.in_flight >= self.limits.max_in_flight {
            return Err("too many requests in flight".to_owned());
        }
        let (proxy, limits, allowed) = (self.proxy.clone(), self.limits.clone(), allowed.to_vec());
        let (sender, plugin) = (self.sender.clone(), plugin.to_owned());
        std::thread::Builder::new()
            .name("plugin-http".to_owned())
            .spawn(move || {
                let outcome = fetch(&proxy, &limits, &request, &allowed);
                let _ = sender.send(Done {
                    plugin,
                    id: request.id,
                    outcome,
                });
            })
            .map_err(|error| format!("could not start the request: {error}"))?;
        self.in_flight += 1;
        Ok(())
    }

    /// Everything that finished since the last call.
    pub fn finished(&mut self) -> Vec<Done> {
        let done: Vec<Done> = self.receiver.try_iter().collect();
        self.in_flight = self.in_flight.saturating_sub(done.len());
        done
    }
}

/// The Lua side's view of the network: queued requests and their callbacks.
pub struct Calls {
    callbacks: Table,
    queue: Rc<RefCell<Vec<Request>>>,
    outstanding: Rc<Cell<usize>>,
}

impl Calls {
    pub fn take(&self) -> Vec<Request> {
        std::mem::take(&mut self.queue.borrow_mut())
    }

    /// Calls the callback waiting for `id`. A result nobody waits for (the
    /// plugin was reloaded) is dropped.
    pub fn deliver(&self, lua: &Lua, id: i64, outcome: &Outcome) -> mlua::Result<()> {
        let Some(callback) = self.callbacks.get::<Option<Function>>(id)? else {
            return Ok(());
        };
        self.callbacks.set(id, Value::Nil)?;
        self.outstanding
            .set(self.outstanding.get().saturating_sub(1));
        callback.call::<()>(reply_table(lua, outcome)?)
    }
}

fn reply_table(lua: &Lua, outcome: &Outcome) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    match outcome {
        Ok(reply) => {
            table.set("ok", (200..300).contains(&reply.status))?;
            table.set("status", reply.status)?;
            table.set("body", lua.create_string(&reply.body)?)?;
        }
        Err(error) => {
            table.set("ok", false)?;
            table.set("error", error.as_str())?;
        }
    }
    Ok(table)
}

fn content_type(options: Option<Table>) -> mlua::Result<&'static str> {
    let Some(options) = options else {
        return Ok(DEFAULT_CONTENT_TYPE);
    };
    let mut chosen = DEFAULT_CONTENT_TYPE;
    for pair in options.pairs::<String, Value>() {
        let (key, value) = pair?;
        if key != "content_type" {
            return Err(mlua::Error::runtime(format!(
                "unknown http option {key:?}; only content_type is supported"
            )));
        }
        let Value::String(text) = value else {
            return Err(mlua::Error::runtime("content_type must be a string"));
        };
        let text = text.to_str()?;
        chosen = CONTENT_TYPES
            .iter()
            .find(|(name, _)| *name == &*text)
            .map(|(_, header)| *header)
            .ok_or_else(|| {
                mlua::Error::runtime(format!("content type {:?} is not allowed", &*text))
            })?;
    }
    Ok(chosen)
}

type Enqueue = Rc<dyn Fn(Method, String, Vec<u8>, &'static str, Function) -> mlua::Result<()>>;

fn enqueue_fn(calls: &Calls) -> Enqueue {
    let (callbacks, queue, outstanding) = (
        calls.callbacks.clone(),
        Rc::clone(&calls.queue),
        Rc::clone(&calls.outstanding),
    );
    Rc::new(move |method, url, body, content_type, callback| {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let rejected =
            (outstanding.get() >= MAX_OUTSTANDING).then(|| "too many pending requests".to_owned());
        callbacks.set(id, callback)?;
        outstanding.set(outstanding.get() + 1);
        queue.borrow_mut().push(Request {
            id,
            method,
            url,
            body,
            content_type,
            rejected,
        });
        Ok(())
    })
}

/// Adds `spotifast.http.get(url, callback)` and
/// `spotifast.http.post(url, body, callback [, {content_type = ...}])`; no
/// other option exists, in particular no headers. The
/// callback gets `{ok, status, body}` or `{ok = false, error}` on a later tick.
pub fn install(lua: &Lua) -> mlua::Result<Calls> {
    let api: Table = lua.globals().get("spotifast")?;
    let calls = Calls {
        callbacks: lua.create_table()?,
        queue: Rc::default(),
        outstanding: Rc::default(),
    };
    let http = lua.create_table()?;
    let enqueue = enqueue_fn(&calls);

    let get = Rc::clone(&enqueue);
    http.set(
        "get",
        lua.create_function(
            move |_, (url, callback, options): (String, Function, Option<Table>)| {
                content_type(options)?;
                get(Method::Get, url, Vec::new(), DEFAULT_CONTENT_TYPE, callback)
            },
        )?,
    )?;
    http.set(
        "post",
        lua.create_function(
            move |_,
                  (url, body, callback, options): (
                String,
                mlua::String,
                Function,
                Option<Table>,
            )| {
                let body = body.as_bytes().to_vec();
                enqueue(Method::Post, url, body, content_type(options)?, callback)
            },
        )?,
    )?;
    api.set("http", http)?;
    Ok(calls)
}
