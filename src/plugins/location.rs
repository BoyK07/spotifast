use std::path::PathBuf;

use crate::paths::AppDirs;

/// The folder plugins live in. Portable installs keep the config folder
/// inside `spotifast-data`, so this follows along.
pub fn plugins_dir(dirs: &AppDirs) -> PathBuf {
    dirs.config.join("plugins")
}
