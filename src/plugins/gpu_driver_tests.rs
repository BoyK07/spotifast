//! The graphics driver permission, against a stand-in driver.

use std::cell::RefCell;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::gpu_driver::drs::{self, Present, ProfileInfo, Profiles};
use super::gpu_driver::{Applied, Driver, DriverError, Undo};
use super::net_tests::temp_root;
use super::*;

/// Holds one present method value, as a profile would.
#[derive(Default)]
struct Fake {
    value: Mutex<Option<u32>>,
    log: Mutex<Vec<&'static str>>,
    /// What an already native value is reported with.
    ours: Mutex<Option<Undo>>,
    panics: Mutex<bool>,
    restore_error: Mutex<Option<DriverError>>,
}

impl Fake {
    fn holding(value: Option<u32>) -> Arc<Self> {
        let fake = Self::default();
        *fake.value.lock().expect("value") = value;
        Arc::new(fake)
    }

    fn value(&self) -> Option<u32> {
        *self.value.lock().expect("value")
    }

    fn log(&self) -> Vec<&'static str> {
        self.log.lock().expect("log").clone()
    }

    fn panic(&self, panics: bool) {
        *self.panics.lock().expect("panics") = panics;
    }

    fn fail_restore(&self, error: Option<DriverError>) {
        *self.restore_error.lock().expect("error") = error;
    }
}

impl Driver for Fake {
    fn native_present(&self, exe: &str) -> Result<Applied, DriverError> {
        self.log.lock().expect("log").push("apply");
        assert!(!*self.panics.lock().expect("panics"), "driver blew up");
        let mut value = self.value.lock().expect("value");
        if *value == Some(0) {
            return Ok(Applied::Active(self.ours.lock().expect("ours").clone()));
        }
        let old = value.replace(0);
        Ok(Applied::Changed(Undo::Value {
            exe: exe.to_owned(),
            value: old,
        }))
    }

    fn restore(&self, undo: &Undo) -> Result<(), DriverError> {
        self.log.lock().expect("log").push("restore");
        assert!(!*self.panics.lock().expect("panics"), "driver blew up");
        if let Some(error) = self.restore_error.lock().expect("error").clone() {
            return Err(error);
        }
        if let Undo::Value { value, .. } = undo {
            *self.value.lock().expect("value") = *value;
        }
        Ok(())
    }
}

const ASK: &str = r#"spotifast.gpu.native_present(function(status, reason)
  spotifast.toast(status .. "|" .. tostring(reason))
end)"#;

fn write_plugin(root: &Path, id: &str, gpu_driver: bool, lua: &str) {
    let manifest = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi_version = 1\n\
         entry = \"main.lua\"\n[permissions]\ngpu_driver = {gpu_driver}\n"
    );
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).expect("create dir");
    std::fs::write(dir.join("plugin.toml"), manifest).expect("manifest");
    std::fs::write(dir.join("main.lua"), lua).expect("entry");
}

fn host(root: &Path, state: &str, driver: Arc<dyn Driver>) -> PluginHost {
    let mut host = PluginHost::default();
    host.set_gpu_driver(driver);
    host.set_state(state::State::parse(state));
    host.load_dir(root);
    host
}

/// Ticks until no driver job is left, returning every toast on the way.
fn settle(host: &mut PluginHost) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut toasts = Vec::new();
    loop {
        for notice in host.tick(Observation::default()) {
            if let Notice::Toast { message, .. } = notice {
                toasts.push(message);
            }
        }
        if !host.gpu_busy() {
            return toasts;
        }
        assert!(Instant::now() < deadline, "the driver job never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn saved(host: &mut PluginHost) -> String {
    host.take_unsaved_state().unwrap_or_default()
}

#[test]
fn a_plugin_without_the_owners_permission_is_denied_and_the_driver_is_untouched() {
    let root = temp_root();
    write_plugin(&root, "fix", true, ASK);
    let fake = Fake::holding(None);
    let mut host = host(&root, "", fake.clone());
    assert_eq!(host.gpu_driver_approval("fix"), Approval::Pending);
    assert_eq!(
        settle(&mut host),
        ["denied|gpu driver access is not permitted for this plugin"]
    );
    host.set_gpu_driver_approval("fix", false);
    assert_eq!(host.gpu_driver_approval("fix"), Approval::Denied);
    assert_eq!(
        settle(&mut host),
        ["denied|gpu driver access is not permitted for this plugin"]
    );
    assert!(fake.log().is_empty());
    assert_eq!(fake.value(), None);
}

#[test]
fn a_plugin_that_does_not_declare_it_is_denied_and_cannot_be_granted() {
    let root = temp_root();
    write_plugin(&root, "plain", false, ASK);
    let fake = Fake::holding(None);
    let mut host = host(&root, "", fake.clone());
    host.set_gpu_driver_approval("plain", true);
    assert_eq!(host.gpu_driver_approval("plain"), Approval::NotNeeded);
    assert_eq!(
        settle(&mut host),
        ["denied|gpu driver access is not permitted for this plugin"]
    );
    assert!(fake.log().is_empty());
}

#[test]
fn allowing_reruns_the_plugin_which_sets_native_present_once_and_remembers_the_old_value() {
    let root = temp_root();
    write_plugin(&root, "fix", true, ASK);
    let fake = Fake::holding(Some(1));
    let mut host = host(&root, "", fake.clone());
    settle(&mut host);
    host.set_gpu_driver_approval("fix", true);
    assert_eq!(settle(&mut host), ["applied|nil"]);
    assert_eq!(fake.value(), Some(0));
    let text = saved(&mut host);
    assert!(text.contains("\"gpu_driver\": true"), "{text}");
    assert!(text.contains("gpu_driver_undo"), "{text}");

    let mut again = host_from(&root, &text, fake.clone());
    assert_eq!(again.gpu_driver_approval("fix"), Approval::Granted);
    assert_eq!(settle(&mut again), ["active|nil"]);
    assert_eq!(fake.log(), ["apply", "apply"]);
    assert_eq!(
        again.gpu_driver_undo(),
        Some(Undo::Value {
            exe: exe(),
            value: Some(1)
        }),
        "the record still holds the value from before the first change"
    );
}

fn host_from(root: &Path, state: &str, driver: Arc<dyn Driver>) -> PluginHost {
    host(root, state, driver)
}

fn exe() -> String {
    std::env::current_exe()
        .expect("exe")
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned()
}

/// A host whose plugin `fix` changed the setting from `Some(1)`.
fn applied(root: &Path, fake: &Arc<Fake>) -> PluginHost {
    write_plugin(root, "fix", true, ASK);
    let mut host = host(
        root,
        r#"{"plugins":{"fix":{"permissions":{"gpu_driver":true}}}}"#,
        fake.clone(),
    );
    assert_eq!(settle(&mut host), ["applied|nil"]);
    host
}

#[test]
fn switching_the_plugin_off_puts_the_old_value_back_and_forgets_the_record() {
    let root = temp_root();
    let fake = Fake::holding(Some(1));
    let mut host = applied(&root, &fake);
    host.set_enabled("fix", false);
    settle(&mut host);
    assert_eq!(fake.value(), Some(1));
    assert_eq!(fake.log(), ["apply", "restore"]);
    assert_eq!(host.gpu_driver_undo(), None);
    assert!(!saved(&mut host).contains("gpu_driver_undo"));
}

#[test]
fn revoking_the_permission_puts_the_old_value_back() {
    let root = temp_root();
    let fake = Fake::holding(None);
    let mut host = applied(&root, &fake);
    host.set_gpu_driver_approval("fix", false);
    assert_eq!(
        settle(&mut host),
        ["denied|gpu driver access is not permitted for this plugin"]
    );
    assert_eq!(fake.value(), None);
    assert_eq!(host.gpu_driver_undo(), None);
}

#[test]
fn uninstalling_the_plugin_puts_the_old_value_back() {
    let root = temp_root();
    let fake = Fake::holding(Some(2));
    let mut host = applied(&root, &fake);
    host.uninstall("fix");
    settle(&mut host);
    assert!(!root.join("fix").exists());
    assert_eq!(fake.value(), Some(2));
    assert_eq!(host.gpu_driver_undo(), None);
}

#[test]
fn a_change_left_from_an_earlier_run_is_put_back_at_start_unless_a_plugin_keeps_it() {
    let root = temp_root();
    write_plugin(&root, "fix", true, "-- quiet");
    let record = format!(r#""gpu_driver_undo":{{"exe":"{}","value":1}}"#, exe());

    let fake = Fake::holding(Some(0));
    let kept =
        format!(r#"{{"plugins":{{"fix":{{"permissions":{{"gpu_driver":true}}}}}},{record}}}"#);
    let mut host = host(&root, &kept, fake.clone());
    settle(&mut host);
    assert!(fake.log().is_empty(), "an allowed plugin keeps it");

    let off = format!(
        r#"{{"plugins":{{"fix":{{"enabled":false,"permissions":{{"gpu_driver":true}}}}}},{record}}}"#
    );
    let mut host = host_from(&root, &off, fake.clone());
    settle(&mut host);
    assert_eq!(fake.log(), ["restore"]);
    assert_eq!(fake.value(), Some(1));
    assert!(!saved(&mut host).contains("gpu_driver_undo"));
}

#[test]
fn without_a_supported_driver_the_plugin_hears_why() {
    let root = temp_root();
    write_plugin(&root, "fix", true, ASK);
    let mut host = PluginHost::default();
    host.set_state(state::State::parse(
        r#"{"plugins":{"fix":{"permissions":{"gpu_driver":true}}}}"#,
    ));
    host.load_dir(&root);
    let toasts = settle(&mut host);
    assert_eq!(
        toasts,
        ["unsupported|only NVIDIA drivers on Windows have this setting"]
    );
    assert_eq!(host.gpu_driver_undo(), None);
}

#[test]
fn a_plugin_can_wait_for_at_most_four_answers() {
    let root = temp_root();
    let five = "for _ = 1, 5 do spotifast.gpu.native_present(function() end) end";
    write_plugin(&root, "greedy", true, five);
    let host = host(&root, "", Fake::holding(None));
    let status = host
        .plugins()
        .find(|info| info.id == "greedy")
        .map(|info| &info.status);
    assert!(
        matches!(status, Some(Status::Failed(error)) if error.contains("too many pending gpu requests")),
        "{status:?}"
    );
}

#[test]
fn the_manifest_flag_is_a_bool_that_defaults_to_false() {
    let base = "id = \"a\"\nname = \"a\"\nversion = \"1\"\napi_version = 1\nentry = \"main.lua\"\n";
    let parse = |extra: &str| Manifest::parse(&format!("{base}{extra}"));
    assert!(!parse("").expect("plain").permissions.gpu_driver);
    assert!(
        parse("[permissions]\ngpu_driver = true\n")
            .expect("declared")
            .permissions
            .gpu_driver
    );
    assert!(parse("[permissions]\ngpu_driver = \"yes\"\n").is_err());
}

#[test]
fn undo_records_survive_plugins_json() {
    for undo in [
        Undo::DeleteProfile {
            exe: "spotifast.exe".to_owned(),
            profile: "Spotifast 2".to_owned(),
        },
        Undo::Value {
            exe: "spotifast.exe".to_owned(),
            value: Some(1),
        },
        Undo::Value {
            exe: "spotifast.exe".to_owned(),
            value: None,
        },
    ] {
        let mut state = state::State::default();
        assert!(state.set_gpu_driver_undo(Some(&undo)));
        let again = state::State::parse(&state.encode().expect("encode"));
        assert_eq!(again.gpu_driver_undo(), Some(undo));
    }
}

#[test]
fn a_panicking_driver_call_fails_that_call_alone_and_the_next_one_works() {
    let root = temp_root();
    let fake = Fake::holding(Some(1));
    fake.panic(true);
    write_plugin(&root, "fix", true, ASK);
    let mut host = host(
        &root,
        r#"{"plugins":{"fix":{"permissions":{"gpu_driver":true}}}}"#,
        fake.clone(),
    );
    assert_eq!(settle(&mut host), ["unsupported|the driver call failed"]);
    assert!(!host.gpu_busy());
    fake.panic(false);
    host.reload("fix");
    assert_eq!(settle(&mut host), ["applied|nil"]);
}

#[test]
fn a_panicking_restore_keeps_the_record_for_a_later_try() {
    let root = temp_root();
    let fake = Fake::holding(Some(1));
    let mut host = applied(&root, &fake);
    fake.panic(true);
    host.set_enabled("fix", false);
    settle(&mut host);
    assert!(!host.gpu_busy());
    assert!(host.gpu_driver_undo().is_some());
    fake.panic(false);
    host.reload("fix");
    settle(&mut host);
    assert_eq!(fake.value(), Some(1));
    assert_eq!(host.gpu_driver_undo(), None);
}

#[test]
fn without_an_nvidia_driver_any_more_the_record_is_dropped_quietly() {
    let root = temp_root();
    let fake = Fake::holding(Some(1));
    let mut host = applied(&root, &fake);
    fake.fail_restore(Some(DriverError::Missing("no NVIDIA driver".to_owned())));
    host.set_enabled("fix", false);
    assert!(settle(&mut host).is_empty(), "no toast");
    assert_eq!(host.gpu_driver_undo(), None);
}

#[test]
fn a_restore_that_keeps_failing_is_reported_once_per_run() {
    let root = temp_root();
    let fake = Fake::holding(Some(1));
    let mut host = applied(&root, &fake);
    fake.fail_restore(Some(DriverError::Failed("broken".to_owned())));
    host.set_enabled("fix", false);
    assert_eq!(
        settle(&mut host),
        ["Couldn't put the NVIDIA setting back: broken"]
    );
    host.reload("fix");
    assert!(settle(&mut host).is_empty());
    assert_eq!(fake.log(), ["apply", "restore", "restore"]);
    assert!(host.gpu_driver_undo().is_some(), "kept for the next run");
}

#[test]
fn an_already_native_profile_made_for_spotifast_is_recorded_so_it_can_be_removed() {
    let root = temp_root();
    let fake = Fake::holding(Some(0));
    let ours = Undo::DeleteProfile {
        exe: exe(),
        profile: "Spotifast".to_owned(),
    };
    *fake.ours.lock().expect("ours") = Some(ours.clone());
    write_plugin(&root, "fix", true, ASK);
    let mut host = host(
        &root,
        r#"{"plugins":{"fix":{"permissions":{"gpu_driver":true}}}}"#,
        fake.clone(),
    );
    assert_eq!(settle(&mut host), ["active|nil"]);
    assert_eq!(host.gpu_driver_undo(), Some(ours));
    host.set_enabled("fix", false);
    settle(&mut host);
    assert_eq!(fake.log(), ["apply", "restore"]);
    assert_eq!(host.gpu_driver_undo(), None);
}

/// One profile of the stand-in profile store.
#[derive(Clone, Default)]
struct Entry {
    name: String,
    apps: Vec<String>,
    own: Option<u32>,
    predefined: Option<u32>,
    others: u32,
}

fn entry(name: &str, apps: &[&str], own: Option<u32>) -> Entry {
    Entry {
        name: name.to_owned(),
        apps: apps.iter().map(|app| (*app).to_owned()).collect(),
        own,
        ..Entry::default()
    }
}

/// NVIDIA's profiles as the driver keeps them, in memory.
#[derive(Default)]
struct Store {
    profiles: RefCell<Vec<Option<Entry>>>,
    global: Option<u32>,
}

impl Store {
    fn with(global: Option<u32>, entries: Vec<Entry>) -> Self {
        Self {
            profiles: RefCell::new(entries.into_iter().map(Some).collect()),
            global,
        }
    }

    fn named(&self, name: &str) -> Option<Entry> {
        self.profiles
            .borrow()
            .iter()
            .flatten()
            .find(|entry| entry.name == name)
            .cloned()
    }

    fn edit(&self, name: &str, change: fn(&mut Entry)) {
        let mut profiles = self.profiles.borrow_mut();
        let entry = profiles
            .iter_mut()
            .flatten()
            .find(|entry| entry.name == name)
            .expect("profile");
        change(entry);
    }

    fn with_entry<T>(
        &self,
        profile: usize,
        read: impl FnOnce(&mut Entry) -> T,
    ) -> Result<T, String> {
        let mut profiles = self.profiles.borrow_mut();
        let entry = profiles
            .get_mut(profile)
            .and_then(Option::as_mut)
            .ok_or("no such profile")?;
        Ok(read(entry))
    }
}

impl Profiles for Store {
    type Profile = usize;

    fn profile_of(&self, exe: &str) -> Result<Option<usize>, String> {
        Ok(self.profiles.borrow().iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|entry| entry.apps.iter().any(|app| app == exe))
        }))
    }

    fn find_profile(&self, name: &str) -> Result<Option<usize>, String> {
        Ok(self
            .profiles
            .borrow()
            .iter()
            .position(|entry| entry.as_ref().is_some_and(|entry| entry.name == name)))
    }

    fn info(&self, profile: usize) -> Result<ProfileInfo, String> {
        self.with_entry(profile, |entry| ProfileInfo {
            name: entry.name.clone(),
            apps: u32::try_from(entry.apps.len()).unwrap_or(u32::MAX),
            settings: u32::from(entry.own.is_some())
                + u32::from(entry.predefined.is_some())
                + entry.others,
        })
    }

    fn present(&self, profile: usize) -> Result<Option<Present>, String> {
        let global = self.global;
        self.with_entry(profile, |entry| {
            let own = entry.own.map(|value| Present { value, own: true });
            let inherited = entry
                .predefined
                .or(global)
                .map(|value| Present { value, own: false });
            own.or(inherited)
        })
    }

    fn set_present(&self, profile: usize, value: u32) -> Result<(), String> {
        self.with_entry(profile, |entry| entry.own = Some(value))
    }

    fn delete_present(&self, profile: usize) -> Result<(), String> {
        self.with_entry(profile, |entry| entry.own = None)
    }

    fn create_native_profile(&self, exe: &str) -> Result<String, String> {
        let name = if self.find_profile("Spotifast")?.is_some() {
            "Spotifast 2"
        } else {
            "Spotifast"
        };
        self.profiles
            .borrow_mut()
            .push(Some(entry(name, &[exe], Some(0))));
        Ok(name.to_owned())
    }

    fn delete_profile(&self, profile: usize) -> Result<(), String> {
        self.profiles.borrow_mut()[profile] = None;
        Ok(())
    }

    fn save(&self) -> Result<(), String> {
        Ok(())
    }
}

const EXE: &str = "spotifast.exe";

type Case = (fn(&mut Entry), bool);

fn value_undo(value: Option<u32>) -> Applied {
    Applied::Changed(Undo::Value {
        exe: EXE.to_owned(),
        value,
    })
}

#[test]
fn a_value_inherited_from_the_global_profile_is_put_back_by_removing_spotifasts_own() {
    let store = Store::with(Some(1), vec![entry("Games", &[EXE, "game.exe"], None)]);
    let applied = drs::native_present(&store, EXE).expect("apply");
    assert_eq!(applied, value_undo(None));
    assert_eq!(store.named("Games").expect("games").own, Some(0));
    let Applied::Changed(undo) = applied else {
        unreachable!("checked above")
    };
    drs::restore(&store, &undo).expect("restore");
    let games = store.named("Games").expect("profile kept");
    assert_eq!(games.own, None);
    assert_eq!(games.apps.len(), 2);
}

#[test]
fn a_predefined_value_is_put_back_by_removing_spotifasts_own() {
    let mut games = entry("Games", &[EXE], None);
    games.predefined = Some(1);
    let store = Store::with(None, vec![games]);
    assert_eq!(drs::native_present(&store, EXE), Ok(value_undo(None)));
}

#[test]
fn a_value_the_profile_sets_itself_is_put_back() {
    let store = Store::with(Some(2), vec![entry("Games", &[EXE], Some(1))]);
    assert_eq!(drs::native_present(&store, EXE), Ok(value_undo(Some(1))));
    let undo = Undo::Value {
        exe: EXE.to_owned(),
        value: Some(1),
    };
    drs::restore(&store, &undo).expect("restore");
    assert_eq!(store.named("Games").expect("games").own, Some(1));
}

#[test]
fn an_already_native_profile_made_for_spotifast_alone_is_taken_as_ours() {
    let store = Store::with(None, vec![entry("Spotifast", &[EXE], Some(0))]);
    let ours = Undo::DeleteProfile {
        exe: EXE.to_owned(),
        profile: "Spotifast".to_owned(),
    };
    assert_eq!(
        drs::native_present(&store, EXE),
        Ok(Applied::Active(Some(ours.clone())))
    );
    drs::restore(&store, &ours).expect("restore");
    assert!(store.named("Spotifast").is_none());
}

#[test]
fn an_already_native_profile_holding_more_is_not_taken() {
    let mut extra_setting = entry("Spotifast", &[EXE], Some(0));
    extra_setting.others = 1;
    for profile in [
        entry("Spotifast", &[EXE, "other.exe"], Some(0)),
        extra_setting,
        entry("My games", &[EXE], Some(0)),
    ] {
        let store = Store::with(None, vec![profile]);
        assert_eq!(drs::native_present(&store, EXE), Ok(Applied::Active(None)));
    }
}

#[test]
fn a_created_profile_left_alone_is_deleted_and_one_the_owner_added_to_only_loses_the_setting() {
    // Each owner edit, and whether the profile is kept after it.
    let cases: [Case; 3] = [
        (|_| {}, false),
        (|entry| entry.apps.push("other.exe".to_owned()), true),
        (|entry| entry.others = 1, true),
    ];
    for (change, kept) in cases {
        let store = Store::with(None, Vec::new());
        let created = drs::native_present(&store, EXE).expect("apply");
        let undo = Undo::DeleteProfile {
            exe: EXE.to_owned(),
            profile: "Spotifast".to_owned(),
        };
        assert_eq!(created, Applied::Changed(undo.clone()));
        store.edit("Spotifast", change);
        drs::restore(&store, &undo).expect("restore");
        match store.named("Spotifast") {
            Some(profile) => {
                assert!(kept, "an untouched profile is deleted");
                assert_eq!(profile.own, None);
            }
            None => assert!(!kept, "a profile the owner added to is kept"),
        }
    }
}

#[test]
fn a_profile_of_that_name_without_the_program_is_left_alone() {
    let store = Store::with(None, vec![entry("Spotifast", &["other.exe"], Some(0))]);
    let undo = Undo::DeleteProfile {
        exe: EXE.to_owned(),
        profile: "Spotifast".to_owned(),
    };
    drs::restore(&store, &undo).expect("restore");
    assert_eq!(store.named("Spotifast").expect("kept").own, Some(0));
}
