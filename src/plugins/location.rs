use std::path::PathBuf;

use crate::paths::AppDirs;

/// The folder plugins live in. Portable installs keep the config folder
/// inside `spotifast-data`, so this follows along.
pub fn plugins_dir(dirs: &AppDirs) -> PathBuf {
    dirs.config.join("plugins")
}

/// Which plugins are enabled, and whatever else the host remembers about
/// them. Lives beside the settings file, never inside it.
pub fn state_file(dirs: &AppDirs) -> PathBuf {
    dirs.config.join("plugins.json")
}

/// The state folder's `plugin-storage`: one `<plugin id>.json` per plugin
/// holds what the plugin stored.
pub fn storage_dir(dirs: &AppDirs) -> PathBuf {
    dirs.state.join("plugin-storage")
}

/// The `plugins` folder beside the executable: the release zip ships the
/// starter set there.
pub fn starter_dir() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join("plugins"))
}
