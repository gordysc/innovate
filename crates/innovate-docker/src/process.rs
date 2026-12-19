//! Starting the `docker` CLI and credential helpers the way a desktop app has to.
//!
//! An app opened from a dock, start menu or launcher doesn't get the `PATH` a terminal has, so
//! `docker` and its helpers may not be found by name. [`command`] fixes that in one place.

// `OsStr` and `OsString` are the operating system's own kind of text, which isn't always valid
// UTF-8, unlike `str` and `String`. Environment variables and file paths use them.
use std::env;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use tokio::process::Command;

/// A command that finds Docker's tools even when the app was opened from a dock or start menu,
/// where `PATH` is often bare, and that never flashes a console window on Windows.
///
/// `program` is the name or path of what to run. `impl AsRef<OsStr>` accepts anything that can be
/// borrowed as an `OsStr`: a `&str`, a `String`, a `Path` and so on. The returned
/// [`tokio::process::Command`] has not been started; add arguments, then `.spawn()` or `.output()`
/// it, and `.await` the result.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    // Only set `PATH` when a value could be built. This changes the child's environment, not ours.
    if let Some(path) = search_path(env::var_os("PATH"), home_dir()) {
        cmd.env("PATH", path);
    }
    // `#[cfg(windows)]` compiles this block on Windows only. It is simply absent on other systems.
    #[cfg(windows)]
    {
        // A flag from the Windows API that stops a console window opening for the child process.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// The user's home folder, or `None` when the variable isn't set or is empty.
fn home_dir() -> Option<PathBuf> {
    // `cfg!(windows)` is an ordinary `bool` known at compile time, unlike `#[cfg]`, which removes
    // code. Both branches must compile everywhere.
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// `current` with the places Docker Desktop, Homebrew, OrbStack and Rancher Desktop install their
/// tools added to the end, so whatever the user already has wins.
///
/// `current` is the existing `PATH` and `home` is the user's home folder; both are optional so
/// tests can pass them in. Folders already present aren't added twice. Returns `None` only if a
/// folder can't be joined into a `PATH` value, such as one with a `:` in its name on Unix.
fn search_path(current: Option<OsString>, home: Option<PathBuf>) -> Option<OsString> {
    // `as_deref` turns `&Option<OsString>` into `Option<&OsStr>`, which `split_paths` accepts.
    // `unwrap_or_default` gives an empty list when `PATH` was unset, and is not an `unwrap` that
    // can panic.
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
        // `contains` compares whole paths, so a duplicate is skipped and the user's order kept.
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    // `join_paths` uses the right separator (`:` or `;`). `.ok()` turns its `Result` into an
    // `Option`, dropping the error because the caller then simply leaves `PATH` as it was.
    env::join_paths(dirs).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user's own folders stay first, the known Docker folders are added, and running it on its
    /// own output adds nothing more.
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
