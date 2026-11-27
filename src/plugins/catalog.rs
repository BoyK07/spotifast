//! The plugin catalog: an `index.json` in the fork's repository that lists
//! plugins people can install, and the downloads that install or update
//! them. See `plugins/CATALOG.md` for the file format.
//!
//! The index and every download are fetched over https on the backend
//! runtime. A download is unpacked only after its sha256 matches the index;
//! the index itself is trusted no further than that (it names what to fetch
//! and how it must hash, nothing else).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;

use super::install::{self, Expected, MAX_ZIP_BYTES, is_sha256_hex};
use super::manifest::{Manifest, valid_id};
use super::net::{Limits, Method, Request, fetch};
use super::transport::Transport;

/// Where the fork publishes its catalog.
pub const INDEX_URL: &str =
    "https://raw.githubusercontent.com/BoyK07/spotifast/main/plugins/index.json";
/// The only `format` this build reads.
pub const FORMAT: u32 = 1;
const MAX_INDEX_BYTES: usize = 512 * 1024;
const MAX_ENTRIES: usize = 500;
const MAX_NAME_CHARS: usize = 100;
const MAX_TEXT_CHARS: usize = 400;
const MAX_VERSION_CHARS: usize = 40;
/// A loaded catalog is used this long before the section fetches it again.
const FRESH_FOR: Duration = Duration::from_secs(15 * 60);
/// A failed fetch is not retried sooner than this.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// One plugin the catalog offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// An https URL of a png or jpeg icon; unusable ones are dropped.
    pub icon: Option<String>,
    pub url: String,
    pub sha256: String,
}

#[derive(Deserialize)]
struct RawEntry {
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
    /// Any JSON: a wrong type is no reason to refuse the entry.
    #[serde(default)]
    icon: Value,
    url: String,
    sha256: String,
}

/// Letters, digits and `.+-`: a version is used in file names and URLs.
pub fn valid_version(version: &str) -> bool {
    (1..=MAX_VERSION_CHARS).contains(&version.len())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
}

/// Text for display: no control characters and none of the invisible or
/// direction-changing ones that could make an entry look like another.
pub(super) fn plain_text(text: &str, limit: usize) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.chars()
        .filter(|c| !hidden(*c))
        .collect::<String>()
        .trim()
        .chars()
        .take(limit)
        .collect()
}

impl RawEntry {
    fn check(self) -> Result<CatalogEntry, String> {
        if !valid_id(&self.id) {
            return Err(format!("invalid id {:?}", self.id));
        }
        let name = plain_text(&self.name, MAX_NAME_CHARS + 1);
        let version = self.version.trim().to_owned();
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("{}: invalid name", self.id));
        }
        if !valid_version(&version) {
            return Err(format!("{}: invalid version", self.id));
        }
        let sha256 = self.sha256.trim().to_ascii_lowercase();
        if !is_sha256_hex(&sha256) {
            return Err(format!("{}: sha256 must be 64 hex digits", self.id));
        }
        let url = crate::http::sane_url(&self.url)
            .map_err(|error| format!("{}: {error}", self.id))?
            .to_string();
        Ok(CatalogEntry {
            id: self.id,
            name,
            version,
            author: plain_text(&self.author, MAX_TEXT_CHARS),
            description: plain_text(&self.description, MAX_TEXT_CHARS),
            icon: self
                .icon
                .as_str()
                .and_then(|icon| crate::http::sane_url(icon).ok())
                .map(|icon| icon.to_string()),
            url,
            sha256,
        })
    }
}

/// Reads `index.json`. An entry that does not pass the checks is skipped, so
/// one bad community entry never hides the others; an unreadable file or an
/// unknown `format` is an error. The first entry of an id wins.
pub fn parse_index(bytes: &[u8]) -> Result<Vec<CatalogEntry>, String> {
    if bytes.len() > MAX_INDEX_BYTES {
        return Err("the catalog is too large".to_owned());
    }
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("the catalog is not JSON: {error}"))?;
    let format = root.get("format").and_then(Value::as_u64);
    if format != Some(u64::from(FORMAT)) {
        return Err(format!("the catalog format is not {FORMAT}"));
    }
    let Some(plugins) = root.get("plugins").and_then(Value::as_array) else {
        return Err("the catalog has no plugins list".to_owned());
    };
    let mut seen = HashSet::new();
    Ok(plugins
        .iter()
        .take(MAX_ENTRIES)
        .filter_map(|raw| serde_json::from_value::<RawEntry>(raw.clone()).ok())
        .filter_map(|raw| raw.check().ok())
        .filter(|entry| seen.insert(entry.id.clone()))
        .collect())
}

/// `(numbers, is_prerelease)` of a version such as `1.2.3`, `v1.2`,
/// `1.0.0-beta`; `None` when it does not start with numbers.
fn parse_version(text: &str) -> Option<(Vec<u64>, bool)> {
    let text = text.trim().trim_start_matches('v');
    let text = text.split('+').next().unwrap_or("");
    let (core, pre) = match text.split_once('-') {
        Some((core, _)) => (core, true),
        None => (text, false),
    };
    let numbers: Option<Vec<u64>> = core.split('.').map(|part| part.parse().ok()).collect();
    numbers
        .filter(|numbers| !numbers.is_empty())
        .map(|n| (n, pre))
}

/// Whether the catalog's `offered` version is newer than the `installed` one.
/// A version that is not numbers never counts as an update.
pub fn is_newer(offered: &str, installed: &str) -> bool {
    let Some((offered, offered_pre)) = parse_version(offered) else {
        return false;
    };
    let Some((installed, installed_pre)) = parse_version(installed) else {
        return true;
    };
    let width = offered.len().max(installed.len());
    let pad = |mut numbers: Vec<u64>| {
        numbers.resize(width, 0);
        numbers
    };
    match pad(offered).cmp(&pad(installed)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => installed_pre && !offered_pre,
        std::cmp::Ordering::Less => false,
    }
}

/// Where the catalog stands, for the section to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Not fetched yet.
    Idle,
    Loading,
    Ready,
    /// The last fetch failed; whatever was loaded before stays listed.
    Failed(String),
}

enum Job {
    Index(Result<Vec<CatalogEntry>, String>),
    Installed(Box<Installed>),
}

/// What an install or update came to.
#[derive(Debug)]
pub struct Installed {
    pub id: String,
    pub name: String,
    /// An installed plugin was replaced, as opposed to a fresh install.
    pub replaced: bool,
    pub result: Result<Manifest, String>,
}

pub struct Market {
    entries: Vec<CatalogEntry>,
    status: Status,
    settled_at: Option<Instant>,
    installing: HashSet<String>,
    index_url: String,
    pub(super) index_limits: Limits,
    pub(super) download_limits: Limits,
    sender: Sender<Job>,
    receiver: Receiver<Job>,
}

impl Default for Market {
    fn default() -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        Self {
            entries: Vec::new(),
            status: Status::Idle,
            settled_at: None,
            installing: HashSet::new(),
            index_url: INDEX_URL.to_owned(),
            index_limits: Limits {
                timeout: Duration::from_secs(15),
                max_response: MAX_INDEX_BYTES,
                max_redirects: 5,
                max_body: 0,
                max_in_flight: 1,
            },
            download_limits: Limits {
                timeout: Duration::from_secs(60),
                max_response: MAX_ZIP_BYTES,
                max_redirects: 5,
                max_body: 0,
                max_in_flight: 1,
            },
            sender,
            receiver,
        }
    }
}

impl Market {
    /// Reads the catalog from `url` instead of the fork's.
    #[cfg(test)]
    pub fn set_index_url(&mut self, url: &str) {
        url.clone_into(&mut self.index_url);
    }

    pub fn index_url(&self) -> &str {
        &self.index_url
    }

    /// Fills the catalog with sample entries, or marks it unreachable.
    #[cfg(feature = "demo")]
    pub fn demo(&mut self, offline: bool) {
        let entry =
            |id: &str, name: &str, version: &str, author: &str, description: &str| CatalogEntry {
                id: id.into(),
                name: name.into(),
                version: version.into(),
                author: author.into(),
                description: description.into(),
                icon: None,
                url: format!("https://example.com/{id}.zip"),
                sha256: "0".repeat(64),
            };
        self.entries = vec![
            entry(
                "scrobbler",
                "Scrobbler",
                "1.2.0",
                "Kasia",
                "Sends every finished track to your Last.fm profile.",
            ),
            entry(
                "sleep-timer",
                "Sleep timer",
                "0.4.1",
                "Sam",
                "Fades the music out and pauses after a set time.",
            ),
        ];
        self.status = if offline {
            Status::Failed("could not reach raw.githubusercontent.com".to_owned())
        } else {
            Status::Ready
        };
        self.settled_at = Some(Instant::now());
    }

    pub fn entries(&self) -> &[CatalogEntry] {
        &self.entries
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn busy(&self) -> bool {
        self.status == Status::Loading || !self.installing.is_empty()
    }

    pub fn is_installing(&self, id: &str) -> bool {
        self.installing.contains(id)
    }

    /// Whether the section should ask for the catalog again.
    pub fn stale(&self, now: Instant) -> bool {
        let wait = match self.status {
            Status::Loading => return false,
            Status::Idle => return true,
            Status::Ready => FRESH_FOR,
            Status::Failed(_) => RETRY_AFTER,
        };
        self.settled_at
            .is_none_or(|at| now.saturating_duration_since(at) >= wait)
    }

    /// Fetches the index in the background. Does nothing while a fetch runs.
    pub fn refresh(&mut self, transport: &mut Transport) {
        if self.status == Status::Loading {
            return;
        }
        let spawned = transport.client().and_then(|client| {
            let (url, limits, sender) = (
                self.index_url.clone(),
                self.index_limits.clone(),
                self.sender.clone(),
            );
            transport.spawn(async move {
                let outcome = download(&client, &limits, &url).await;
                let _ = sender.send(Job::Index(outcome.and_then(|body| parse_index(&body))));
            })
        });
        match spawned {
            Ok(()) => self.status = Status::Loading,
            Err(error) => self.fail(error),
        }
    }

    fn fail(&mut self, error: String) {
        self.status = Status::Failed(error);
        self.settled_at = Some(Instant::now());
    }

    /// Downloads, verifies and unpacks `entry` into `plugins`, replacing an
    /// installed version only when everything checked out. An `Err` means
    /// nothing was started.
    pub fn install(
        &mut self,
        transport: &mut Transport,
        plugins: PathBuf,
        entry: &CatalogEntry,
        replace: bool,
    ) -> Result<(), String> {
        if !self.installing.insert(entry.id.clone()) {
            return Ok(());
        }
        let started = transport.client().and_then(|client| {
            let (entry, limits, sender) = (
                entry.clone(),
                self.download_limits.clone(),
                self.sender.clone(),
            );
            transport.spawn(async move {
                let result =
                    download_and_install(&client, &limits, &plugins, &entry, replace).await;
                let _ = sender.send(Job::Installed(Box::new(Installed {
                    id: entry.id,
                    name: entry.name,
                    replaced: replace,
                    result,
                })));
            })
        });
        if started.is_err() {
            self.installing.remove(&entry.id);
        }
        started
    }

    /// Takes in what the background work produced since the last call and
    /// returns the installs that finished.
    pub fn finished(&mut self) -> Vec<Installed> {
        let mut installs = Vec::new();
        for job in self.receiver.try_iter() {
            match job {
                Job::Index(Ok(entries)) => {
                    self.entries = entries;
                    self.status = Status::Ready;
                    self.settled_at = Some(Instant::now());
                }
                Job::Index(Err(error)) => {
                    self.status = Status::Failed(error);
                    self.settled_at = Some(Instant::now());
                }
                Job::Installed(done) => {
                    self.installing.remove(&done.id);
                    installs.push(*done);
                }
            }
        }
        installs
    }
}

async fn download(client: &reqwest::Client, limits: &Limits, url: &str) -> Result<Vec<u8>, String> {
    let request = Request {
        id: 0,
        method: Method::Get,
        url: url.to_owned(),
        body: Vec::new(),
        content_type: "text/plain; charset=utf-8",
        rejected: None,
    };
    let check = |raw: &str| -> Result<Url, String> { crate::http::sane_url(raw) };
    let reply = fetch(client, limits, &request, &check).await?;
    if reply.status != 200 {
        return Err(format!("the server answered {}", reply.status));
    }
    Ok(reply.body)
}

async fn download_and_install(
    client: &reqwest::Client,
    limits: &Limits,
    plugins: &std::path::Path,
    entry: &CatalogEntry,
    replace: bool,
) -> Result<Manifest, String> {
    let bytes = download(client, limits, &entry.url).await?;
    let (plugins, entry) = (plugins.to_owned(), entry.clone());
    tokio::task::spawn_blocking(move || {
        let expected = Expected {
            id: &entry.id,
            version: &entry.version,
            sha256: &entry.sha256,
        };
        install::install_zip(&plugins, &expected, &bytes, replace)
    })
    .await
    .map_err(|error| error.to_string())?
}
