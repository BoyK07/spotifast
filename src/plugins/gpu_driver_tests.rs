//! The graphics driver permission, against a stand-in driver.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::gpu_driver::{Applied, Driver, Undo};
use super::net_tests::temp_root;
use super::*;

/// Holds one present method value, as a profile would.
#[derive(Default)]
struct Fake {
    value: Mutex<Option<u32>>,
    log: Mutex<Vec<&'static str>>,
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
}

impl Driver for Fake {
    fn native_present(&self, exe: &str) -> Result<Applied, String> {
        self.log.lock().expect("log").push("apply");
        let mut value = self.value.lock().expect("value");
        if *value == Some(0) {
            return Ok(Applied::Active);
        }
        let old = value.replace(0);
        Ok(Applied::Changed(Undo::Value {
            exe: exe.to_owned(),
            value: old,
        }))
    }

    fn restore(&self, undo: &Undo) -> Result<(), String> {
        self.log.lock().expect("log").push("restore");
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
