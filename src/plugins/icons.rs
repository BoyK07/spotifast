//! Plugin icons: reading and decoding them off the UI thread, and keeping
//! what was decoded.
//!
//! An icon is a png or jpeg file. A plugin's own comes from inside its
//! folder, a catalog's from an https URL on the catalog's host. Anything that
//! is not a small, plain png or jpeg is refused, and a refused or missing
//! icon only means the page draws the plugin's initials instead.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use image::imageops::FilterType;
use image::{ImageFormat, ImageReader};

use super::net::{Limits, Method, Request, fetch};
use super::transport::Transport;

/// Largest icon file accepted.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
/// Largest icon side accepted, in pixels.
pub const MAX_SIDE: u32 = 1024;
/// What an icon is kept at: enough for the biggest place the page draws one
/// on a dense screen.
pub const KEPT_SIDE: u32 = 192;
/// Local files decoded at the same time.
const MAX_LOCAL_JOBS: usize = 3;
const REMOTE_TIMEOUT: Duration = Duration::from_secs(10);

/// A decoded icon: square, `KEPT_SIDE` pixels at most.
#[derive(Debug, PartialEq, Eq)]
pub struct Icon {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

/// Where an icon is loaded from.
#[derive(Clone, Debug)]
pub enum Source {
    /// A file inside a plugin folder, named as the manifest names it.
    Local { dir: PathBuf, file: String },
    /// An https URL that must stay on `host`, redirects included.
    Remote { url: String, host: String },
}

/// What the page can draw for an icon right now.
#[derive(Clone, Debug)]
pub enum Shown {
    /// Still being read; the page draws the fallback and asks again.
    Pending,
    /// The icon, and which load it came from (a reload makes a new one).
    Ready(Arc<Icon>, u64),
    /// No icon, or one that was refused.
    Missing,
}

enum Entry {
    Loading(u64),
    Ready(Arc<Icon>, u64),
    Failed,
}

type Job = (String, u64, Result<Icon, String>);

pub struct Store {
    entries: HashMap<String, Entry>,
    next: u64,
    running: Arc<AtomicUsize>,
    sender: Sender<Job>,
    receiver: Receiver<Job>,
}

impl Default for Store {
    fn default() -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        Self {
            entries: HashMap::new(),
            next: 1,
            running: Arc::new(AtomicUsize::new(0)),
            sender,
            receiver,
        }
    }
}

/// Counts a running local job and takes it back when the thread ends, however
/// it ends.
struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Store {
    /// Whether an icon is still being loaded.
    pub fn busy(&self) -> bool {
        self.entries
            .values()
            .any(|entry| matches!(entry, Entry::Loading(_)))
    }

    /// Drops what is kept for keys that start with `prefix`, so the next
    /// look reads them again.
    pub fn forget(&mut self, prefix: &str) {
        self.entries.retain(|key, _| !key.starts_with(prefix));
    }

    pub fn forget_all(&mut self) {
        self.entries.clear();
    }

    /// Takes in the icons that finished loading.
    pub fn poll(&mut self) {
        for (key, ticket, outcome) in self.receiver.try_iter() {
            if !matches!(self.entries.get(&key), Some(Entry::Loading(wanted)) if *wanted == ticket)
            {
                continue;
            }
            let entry = match outcome {
                Ok(icon) => Entry::Ready(Arc::new(icon), ticket),
                Err(_) => Entry::Failed,
            };
            self.entries.insert(key, entry);
        }
    }

    /// The icon filed under `key`. The first look starts loading what
    /// `source` names (it is not called again while the key is known).
    pub fn get(
        &mut self,
        key: &str,
        source: impl FnOnce() -> Option<Source>,
        transport: &mut Transport,
    ) -> Shown {
        self.poll();
        match self.entries.get(key) {
            Some(Entry::Ready(icon, load)) => return Shown::Ready(Arc::clone(icon), *load),
            Some(Entry::Failed) => return Shown::Missing,
            Some(Entry::Loading(_)) => return Shown::Pending,
            None => {}
        }
        let Some(source) = source() else {
            self.entries.insert(key.to_owned(), Entry::Failed);
            return Shown::Missing;
        };
        let ticket = self.next;
        let started = match source {
            Source::Local { dir, file } => {
                if self.running.load(Ordering::SeqCst) >= MAX_LOCAL_JOBS {
                    return Shown::Pending;
                }
                self.start_local(key, ticket, dir, file)
            }
            Source::Remote { url, host } => self.start_remote(key, ticket, transport, url, host),
        };
        if started {
            self.next += 1;
            self.entries.insert(key.to_owned(), Entry::Loading(ticket));
            Shown::Pending
        } else {
            self.entries.insert(key.to_owned(), Entry::Failed);
            Shown::Missing
        }
    }

    fn start_local(&self, key: &str, ticket: u64, dir: PathBuf, file: String) -> bool {
        self.running.fetch_add(1, Ordering::SeqCst);
        let guard = Running(Arc::clone(&self.running));
        let (key, sender) = (key.to_owned(), self.sender.clone());
        std::thread::Builder::new()
            .name("plugin-icon".to_owned())
            .spawn(move || {
                let _guard = guard;
                let outcome = read_local(&dir, &file).and_then(|bytes| decode(&bytes));
                let _ = sender.send((key, ticket, outcome));
            })
            .is_ok()
    }

    fn start_remote(
        &self,
        key: &str,
        ticket: u64,
        transport: &mut Transport,
        url: String,
        host: String,
    ) -> bool {
        let Ok(client) = transport.client() else {
            return false;
        };
        let (key, sender) = (key.to_owned(), self.sender.clone());
        transport
            .spawn(async move {
                let outcome = download(&client, &url, &host).await;
                let outcome = match outcome {
                    Ok(bytes) => tokio::task::spawn_blocking(move || decode(&bytes))
                        .await
                        .unwrap_or_else(|error| Err(error.to_string())),
                    Err(error) => Err(error),
                };
                let _ = sender.send((key, ticket, outcome));
            })
            .is_ok()
    }
}

async fn download(client: &reqwest::Client, url: &str, host: &str) -> Result<Vec<u8>, String> {
    let limits = Limits {
        timeout: REMOTE_TIMEOUT,
        max_response: MAX_FILE_BYTES,
        max_redirects: 3,
        max_body: 0,
        max_in_flight: 1,
    };
    let request = Request {
        id: 0,
        method: Method::Get,
        url: url.to_owned(),
        body: Vec::new(),
        content_type: "text/plain; charset=utf-8",
        rejected: None,
    };
    let check = |raw: &str| {
        let url = crate::http::sane_url(raw)?;
        if url
            .host_str()
            .is_some_and(|found| found.eq_ignore_ascii_case(host))
        {
            Ok(url)
        } else {
            Err("the icon is not on the catalog's host".to_owned())
        }
    };
    let reply = fetch(client, &limits, &request, &check).await?;
    if reply.status != 200 {
        return Err(format!("the server answered {}", reply.status));
    }
    Ok(reply.body)
}

/// Reads the icon file `file` of the plugin folder `dir`. The name must be
/// relative and plain (no `..`, no drive, no links on the way), end in png,
/// jpg or jpeg, and the file must be at most [`MAX_FILE_BYTES`].
pub fn read_local(dir: &Path, file: &str) -> Result<Vec<u8>, String> {
    let named = Path::new(file);
    let extension_ok = named
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["png", "jpg", "jpeg"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        });
    let plain = !file.is_empty()
        && !file.contains(['\\', ':'])
        && named
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    if !plain || !extension_ok {
        return Err("the icon must be a png or jpeg file inside the plugin folder".to_owned());
    }
    let mut path = dir.to_path_buf();
    for part in named.components() {
        path.push(part);
        let meta = std::fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if meta.file_type().is_symlink() {
            return Err("the icon path goes through a link".to_owned());
        }
    }
    let inside = path
        .canonicalize()
        .ok()
        .zip(dir.canonicalize().ok())
        .is_some_and(|(found, root)| found.starts_with(root));
    if !inside {
        return Err("the icon is outside the plugin folder".to_owned());
    }
    let mut reader = std::fs::File::open(&path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err("the icon file is larger than 1 MB".to_owned());
    }
    Ok(bytes)
}

fn format_of(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(ImageFormat::Jpeg)
    } else {
        None
    }
}

/// Decodes a png or jpeg of at most [`MAX_SIDE`] pixels a side into a
/// square [`KEPT_SIDE`] icon (cropped in the middle when it is not square).
/// What the bytes are is decided by their content, not their name.
pub fn decode(bytes: &[u8]) -> Result<Icon, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("the icon file is larger than 1 MB".to_owned());
    }
    let format = format_of(bytes).ok_or_else(|| "the icon is not a png or jpeg".to_owned())?;
    let reader = || ImageReader::with_format(Cursor::new(bytes), format);
    let (width, height) = reader()
        .into_dimensions()
        .map_err(|error| format!("the icon cannot be read: {error}"))?;
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!("the icon is larger than {MAX_SIDE} x {MAX_SIDE}"));
    }
    let decoded = reader()
        .decode()
        .map_err(|error| format!("the icon cannot be read: {error}"))?;
    let side = width.min(height).min(KEPT_SIDE);
    let kept = decoded.resize_to_fill(side, side, FilterType::Triangle);
    let rgba = kept.to_rgba8();
    Ok(Icon {
        size: [rgba.width() as usize, rgba.height() as usize],
        rgba: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(width, height, image::Rgba([200, 30, 60, 255]))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encodes");
        bytes
    }

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbImage::from_pixel(width, height, image::Rgb([20, 120, 220]))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
            .expect("encodes");
        bytes
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "spotifast-icons-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("temp folder");
        dir
    }

    #[test]
    fn decode_accepts_png_and_jpeg_and_keeps_a_square_that_fits() {
        let icon = decode(&png(64, 64)).expect("png");
        assert_eq!(icon.size, [64, 64]);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        let wide = decode(&png(400, 200)).expect("wide png");
        assert_eq!(wide.size, [192, 192]);
        let photo = decode(&jpeg(300, 300)).expect("jpeg");
        assert_eq!(photo.size, [192, 192]);
    }

    #[test]
    fn decode_refuses_huge_pixels_other_formats_and_garbage() {
        let error = decode(&png(1025, 10)).expect_err("too wide");
        assert!(error.contains("1024"), "{error}");
        assert!(decode(&png(1024, 1024)).is_ok());
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[1, 0, 1, 0, 0, 0, 0]);
        assert!(decode(&gif).is_err());
        assert!(decode(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_err());
        assert!(decode(&png(8, 8)[..20]).is_err());
        assert!(decode(&[]).is_err());
        let mut padded = png(8, 8);
        padded.resize(MAX_FILE_BYTES + 1, 0);
        assert!(decode(&padded).is_err());
    }

    #[test]
    fn local_icon_is_read_from_inside_the_folder_only() {
        let dir = folder("inside");
        std::fs::create_dir_all(dir.join("art")).expect("art folder");
        std::fs::write(dir.join("icon.png"), png(8, 8)).expect("icon");
        std::fs::write(dir.join("art").join("Logo.JPG"), jpeg(8, 8)).expect("logo");
        std::fs::write(dir.join("notes.txt"), b"x").expect("text");
        std::fs::write(dir.parent().expect("parent").join("outside.png"), png(8, 8))
            .expect("outside");

        assert!(read_local(&dir, "icon.png").is_ok());
        assert!(read_local(&dir, "art/Logo.JPG").is_ok());
        for refused in [
            "../outside.png",
            "art/../../outside.png",
            "./icon.png",
            "/etc/passwd.png",
            "C:/icon.png",
            "C:icon.png",
            "art\\Logo.JPG",
            "notes.txt",
            "icon.gif",
            "icon",
            "",
            "missing.png",
        ] {
            assert!(read_local(&dir, refused).is_err(), "{refused:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_icon_over_one_megabyte_is_refused() {
        let dir = folder("big");
        std::fs::write(dir.join("icon.png"), vec![0u8; MAX_FILE_BYTES + 1]).expect("big file");
        assert!(read_local(&dir, "icon.png").is_err());
        std::fs::write(dir.join("ok.png"), vec![0u8; MAX_FILE_BYTES]).expect("limit file");
        assert!(read_local(&dir, "ok.png").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn local_icon_through_a_link_is_refused() {
        let dir = folder("links");
        let elsewhere = folder("links-target");
        std::fs::write(elsewhere.join("real.png"), png(8, 8)).expect("target");
        std::os::unix::fs::symlink(elsewhere.join("real.png"), dir.join("icon.png"))
            .expect("file link");
        std::os::unix::fs::symlink(&elsewhere, dir.join("art")).expect("folder link");
        assert!(read_local(&dir, "icon.png").is_err());
        assert!(read_local(&dir, "art/real.png").is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    fn wait(store: &mut Store, key: &str, transport: &mut Transport) -> Shown {
        let started = std::time::Instant::now();
        loop {
            let shown = store.get(key, || None, transport);
            if !matches!(shown, Shown::Pending) || started.elapsed() > Duration::from_secs(10) {
                return shown;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn store_decodes_off_the_calling_thread_and_keeps_the_result() {
        let dir = folder("store");
        std::fs::write(dir.join("icon.png"), png(32, 32)).expect("icon");
        std::fs::write(dir.join("bad.png"), b"not a png").expect("bad");
        let mut transport = Transport::default();
        let mut store = Store::default();
        let local = |file: &str| {
            let (dir, file) = (dir.clone(), file.to_owned());
            move || Some(Source::Local { dir, file })
        };
        assert!(matches!(
            store.get("local:a:icon.png", local("icon.png"), &mut transport),
            Shown::Pending
        ));
        assert!(store.busy());
        assert!(matches!(
            wait(&mut store, "local:a:icon.png", &mut transport),
            Shown::Ready(..)
        ));
        assert!(!store.busy());

        // The source is not asked for again once the key is known.
        let shown = store.get("local:a:icon.png", || panic!("asked twice"), &mut transport);
        assert!(matches!(shown, Shown::Ready(ref icon, _) if icon.size == [32, 32]));

        store.get("local:b:bad.png", local("bad.png"), &mut transport);
        assert!(matches!(
            wait(&mut store, "local:b:bad.png", &mut transport),
            Shown::Missing
        ));

        store.forget("local:a:");
        assert!(matches!(
            store.get("local:a:icon.png", local("icon.png"), &mut transport),
            Shown::Pending
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_never_runs_more_than_a_few_local_jobs_at_once() {
        let dir = folder("cap");
        std::fs::write(dir.join("icon.png"), png(8, 8)).expect("icon");
        let mut transport = Transport::default();
        let mut store = Store::default();
        for at in 0..12 {
            let (dir, key) = (dir.clone(), format!("local:{at}:icon.png"));
            store.get(
                &key,
                move || {
                    Some(Source::Local {
                        dir,
                        file: "icon.png".to_owned(),
                    })
                },
                &mut transport,
            );
            assert!(store.running.load(Ordering::SeqCst) <= MAX_LOCAL_JOBS);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
