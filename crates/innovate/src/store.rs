//! Loads and saves [`Settings`] as JSON in the platform's config folder.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use innovate_core::settings::Settings;

/// `$XDG_CONFIG_HOME/innovate`, `~/Library/Application Support/Innovate` or `%APPDATA%\Innovate`.
pub fn config_dir() -> Option<PathBuf> {
    let var = |name: &str| env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(target_os = "windows") {
        var("APPDATA").map(|d| d.join("Innovate"))
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|d| d.join("Library/Application Support/Innovate"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|d| d.join(".config"))).map(|d| d.join("innovate"))
    }
}

pub fn settings_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("settings.json"))
}

/// The saved settings, or the defaults when there are none or they can't be read.
pub fn load(path: &Path) -> Settings {
    match fs::read(path) {
        Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|error| {
            tracing::warn!(%error, path = %path.display(), "ignoring unreadable settings");
            Settings::default()
        }),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%error, path = %path.display(), "could not read settings");
            }
            Settings::default()
        }
    }
}

/// Writes beside the file and renames over it, so a crash can't leave half a file.
pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(settings)?)?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_survive_corruption() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("nested/settings.json");
        assert_eq!(load(&path), Settings::default());

        let settings = Settings { wrap_logs: true, app_hosts: vec!["/a".into()], ..Settings::default() };
        save(&path, &settings).expect("saves");
        assert_eq!(load(&path), settings);

        fs::write(&path, "{ not json").expect("writes");
        assert_eq!(load(&path), Settings::default());
    }
}
