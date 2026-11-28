//! The one graphics driver setting a plugin may change, with the owner's
//! permission: NVIDIA's OpenGL present method for Spotifast's own executable.
//!
//! The driver's default presents OpenGL through a DXGI swapchain, which keeps
//! a window-sized buffer for every resize. Presenting natively does not. The
//! driver reads the setting when the program starts, so a change shows at the
//! next start.
//!
//! Talking to the driver takes a good part of a second, so it runs on a
//! thread of its own and the result reaches the plugin's callback on a later
//! tick, like an HTTP reply.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use mlua::{Function, Lua, Table, Value};
use serde_json::{Map, Value as Json};

#[cfg(all(windows, not(test)))]
mod nvapi;

/// What the owner sees when a plugin calls without permission.
pub const NOT_PERMITTED: &str = "gpu driver access is not permitted for this plugin";
/// Calls one plugin may have waiting for an answer.
const MAX_PENDING: usize = 4;

static NEXT_ID: AtomicI64 = AtomicI64::new(1);

/// How to put the setting back the way it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undo {
    /// The executable had no profile: delete the one created for it.
    DeleteProfile { exe: String, profile: String },
    /// The executable's own profile held `value` (`None`: it did not set it).
    Value { exe: String, value: Option<u32> },
}

impl Undo {
    pub fn to_json(&self) -> Json {
        let mut map = Map::new();
        match self {
            Self::DeleteProfile { exe, profile } => {
                map.insert("exe".to_owned(), Json::from(exe.as_str()));
                map.insert("delete_profile".to_owned(), Json::from(profile.as_str()));
            }
            Self::Value { exe, value } => {
                map.insert("exe".to_owned(), Json::from(exe.as_str()));
                map.insert("value".to_owned(), value.map_or(Json::Null, Json::from));
            }
        }
        Json::Object(map)
    }

    pub fn from_json(json: &Json) -> Option<Self> {
        let exe = json.get("exe")?.as_str()?.to_owned();
        if let Some(profile) = json.get("delete_profile") {
            let profile = profile.as_str()?.to_owned();
            return Some(Self::DeleteProfile { exe, profile });
        }
        let value = match json.get("value")? {
            Json::Null => None,
            number => Some(u32::try_from(number.as_u64()?).ok()?),
        };
        Some(Self::Value { exe, value })
    }
}

/// What asking for native present did.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Applied {
    /// It was native already; nothing changed.
    Active,
    /// It is native now, from the next start; `Undo` puts it back.
    Changed(Undo),
}

/// The graphics driver, behind a trait so tests can stand in for it.
pub trait Driver: Send + Sync {
    fn native_present(&self, exe: &str) -> Result<Applied, String>;
    fn restore(&self, undo: &Undo) -> Result<(), String>;
}

/// Anything but Windows with an NVIDIA driver.
#[cfg_attr(all(windows, not(test)), allow(dead_code))]
struct Unsupported;

impl Driver for Unsupported {
    fn native_present(&self, _exe: &str) -> Result<Applied, String> {
        Err("only NVIDIA drivers on Windows have this setting".to_owned())
    }

    fn restore(&self, _undo: &Undo) -> Result<(), String> {
        Err("only NVIDIA drivers on Windows have this setting".to_owned())
    }
}

/// The driver of this machine. Tests never reach the real one.
pub fn platform() -> Arc<dyn Driver> {
    #[cfg(all(windows, not(test)))]
    {
        Arc::new(nvapi::Nvapi)
    }
    #[cfg(not(all(windows, not(test))))]
    {
        Arc::new(Unsupported)
    }
}

/// The file name the driver knows this program by.
fn exe_name() -> Option<String> {
    let path = std::env::current_exe().ok()?;
    Some(path.file_name()?.to_str()?.to_owned())
}

/// What a plugin's callback gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Active,
    Applied,
    Unsupported(String),
    Denied,
}

impl Answer {
    fn parts(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Active => ("active", None),
            Self::Applied => ("applied", None),
            Self::Unsupported(reason) => ("unsupported", Some(reason)),
            Self::Denied => ("denied", Some(NOT_PERMITTED)),
        }
    }
}

enum Job {
    Apply { plugin: String, call: i64 },
    Restore(Undo),
}

pub enum Finished {
    Applied {
        plugin: String,
        call: i64,
        result: Result<Applied, String>,
    },
    Restored {
        undo: Undo,
        result: Result<(), String>,
    },
}

/// Runs driver jobs one after another on a thread started at the first job.
pub struct Worker {
    driver: Arc<dyn Driver>,
    jobs: Option<Sender<Job>>,
    sender: Sender<Finished>,
    receiver: Receiver<Finished>,
    in_flight: usize,
    restoring: bool,
}

impl Default for Worker {
    fn default() -> Self {
        Self::new(platform())
    }
}

impl Worker {
    pub fn new(driver: Arc<dyn Driver>) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            driver,
            jobs: None,
            sender,
            receiver,
            in_flight: 0,
            restoring: false,
        }
    }

    pub fn busy(&self) -> bool {
        self.in_flight > 0
    }

    /// Whether a restore is queued or running.
    pub fn restoring(&self) -> bool {
        self.restoring
    }

    pub fn apply(&mut self, plugin: &str, call: i64) {
        self.send(Job::Apply {
            plugin: plugin.to_owned(),
            call,
        });
    }

    pub fn restore(&mut self, undo: Undo) {
        self.restoring = true;
        self.send(Job::Restore(undo));
    }

    pub fn finished(&mut self) -> Vec<Finished> {
        let done: Vec<Finished> = self.receiver.try_iter().collect();
        self.in_flight = self.in_flight.saturating_sub(done.len());
        if done
            .iter()
            .any(|done| matches!(done, Finished::Restored { .. }))
        {
            self.restoring = false;
        }
        done
    }

    fn send(&mut self, job: Job) {
        self.in_flight += 1;
        let job = match &self.jobs {
            Some(jobs) => match jobs.send(job) {
                Ok(()) => return,
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        let (jobs, queue) = mpsc::channel::<Job>();
        let driver = Arc::clone(&self.driver);
        let results = self.sender.clone();
        let started = std::thread::Builder::new()
            .name("gpu-driver".to_owned())
            .spawn(move || {
                for job in queue {
                    let finished = run(driver.as_ref(), job);
                    if results.send(finished).is_err() {
                        return;
                    }
                }
            });
        match started {
            Ok(_) => {
                let _ = jobs.send(job);
                self.jobs = Some(jobs);
            }
            Err(error) => {
                let _ = self.sender.send(fail(job, error.to_string()));
            }
        }
    }
}

fn run(driver: &dyn Driver, job: Job) -> Finished {
    match job {
        Job::Apply { plugin, call } => {
            let result = exe_name()
                .ok_or_else(|| "the program's file name is unknown".to_owned())
                .and_then(|exe| driver.native_present(&exe));
            Finished::Applied {
                plugin,
                call,
                result,
            }
        }
        Job::Restore(undo) => {
            let result = driver.restore(&undo);
            Finished::Restored { undo, result }
        }
    }
}

fn fail(job: Job, error: String) -> Finished {
    match job {
        Job::Apply { plugin, call } => Finished::Applied {
            plugin,
            call,
            result: Err(error),
        },
        Job::Restore(undo) => Finished::Restored {
            undo,
            result: Err(error),
        },
    }
}

/// The Lua side: calls waiting for an answer and their callbacks.
pub struct Calls {
    callbacks: Table,
    queue: Rc<RefCell<Vec<i64>>>,
}

impl Calls {
    pub fn take(&self) -> Vec<i64> {
        std::mem::take(&mut self.queue.borrow_mut())
    }

    /// Calls the callback waiting for `id`; one nobody waits for is dropped.
    pub fn deliver(&self, id: i64, answer: &Answer) -> mlua::Result<()> {
        let Some(callback) = self.callbacks.get::<Option<Function>>(id)? else {
            return Ok(());
        };
        self.callbacks.set(id, Value::Nil)?;
        let (status, reason) = answer.parts();
        callback.call::<()>((status, reason))
    }
}

/// Adds `spotifast.gpu.native_present(callback)`. The callback gets
/// `status, reason` on a later tick: `"active"`, `"applied"`,
/// `"unsupported", reason` or `"denied", reason`.
pub fn install(lua: &Lua) -> mlua::Result<Calls> {
    let api: Table = lua.globals().get("spotifast")?;
    let calls = Calls {
        callbacks: lua.create_table()?,
        queue: Rc::default(),
    };
    let gpu = lua.create_table()?;
    let (callbacks, queue) = (calls.callbacks.clone(), Rc::clone(&calls.queue));
    gpu.set(
        "native_present",
        lua.create_function(move |_, callback: Function| {
            if callbacks.pairs::<i64, Function>().count() >= MAX_PENDING {
                return Err(mlua::Error::runtime("too many pending gpu requests"));
            }
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            callbacks.set(id, callback)?;
            queue.borrow_mut().push(id);
            Ok(())
        })?,
    )?;
    api.set("gpu", gpu)?;
    Ok(calls)
}
