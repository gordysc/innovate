//! Starting the `docker` CLI and credential helpers the way a desktop app has to.

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use tokio::process::Command;

/// A command that finds Docker's tools even when the app was opened from a dock or start menu,
/// where `PATH` is often bare, and that never flashes a console window on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    if let Some(path) = search_path(env::var_os("PATH"), home_dir()) {
        cmd.env("PATH", path);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn home_dir() -> Option<PathBuf> {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// `current` with the places Docker Desktop, Homebrew, OrbStack and Rancher Desktop install their
/// tools added to the end, so whatever the user already has wins.
fn search_path(current: Option<OsString>, home: Option<PathBuf>) -> Option<OsString> {
    let mut dirs: Vec<PathBuf> = current.as_deref().map(|p| env::split_paths(p).collect()).unwrap_or_default();
    let mut extra: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        if let Some(files) = env::var_os("ProgramFiles") {
            extra.push(PathBuf::from(files).join("Docker").join("Docker").join("resources").join("bin"));
        }
    } else {
        extra.extend(["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/bin"].map(PathBuf::from));
        if cfg!(target_os = "macos") {
            extra.push("/Applications/Docker.app/Contents/Resources/bin".into());
        }
    }
    if let Some(home) = home {
        extra.extend([".docker/bin", ".orbstack/bin", ".rd/bin"].map(|dir| home.join(dir)));
    }
    for dir in extra {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    env::join_paths(dirs).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_users_path_first_and_adds_each_place_once() {
        let current = env::join_paths(["first", "second"]).expect("join");
        let home = PathBuf::from("home");
        let once = search_path(Some(current), Some(home.clone())).expect("path");
        let dirs: Vec<PathBuf> = env::split_paths(&once).collect();
        assert_eq!(dirs[..2], [PathBuf::from("first"), PathBuf::from("second")]);
        assert!(dirs.contains(&home.join(".docker/bin")));
        assert_eq!(search_path(Some(once.clone()), Some(home)), Some(once));
    }
}
