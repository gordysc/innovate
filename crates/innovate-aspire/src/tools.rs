//! Locating the Aspire CLI and a .NET 11+ SDK even when launched from a bare desktop environment.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use innovate_core::aspire::{REQUIRED_DOTNET_MAJOR, ToolStatus};
use tokio::process::Command;

use crate::cli::{hide_window, strip_ansi};

/// Resolved executables and environment variables passed to every child process.
#[derive(Clone, Debug)]
pub struct ToolEnv {
    pub aspire_bin: PathBuf,
    pub dotnet_bin: PathBuf,
    pub dotnet_root: PathBuf,
    pub path_env: OsString,
    pub cli_version: String,
    pub sdk_version: String,
}

impl ToolEnv {
    pub fn status(&self) -> ToolStatus {
        ToolStatus::Ready { cli_version: self.cli_version.clone(), sdk_version: self.sdk_version.clone() }
    }
}

/// Probes the machine for a .NET 11+ SDK and the Aspire CLI.
pub async fn detect() -> Result<ToolEnv, ToolStatus> {
    let dotnet = find_dotnet_11().await;
    let aspire = find_aspire_bin();

    match (dotnet, aspire) {
        (None, None) => Err(ToolStatus::Missing {
            missing: ".NET 11 SDK and Aspire CLI".into(),
            help:
                "Install the .NET 11 SDK from https://dot.net/download, then install the Aspire CLI with: dotnet tool install -g Aspire.Cli"
                    .into(),
        }),
        (None, Some(_)) => Err(ToolStatus::Missing {
            missing: ".NET 11 SDK".into(),
            help: "Install the .NET 11 SDK from https://dot.net/download and ensure dotnet is on PATH or in ~/.dotnet.".into(),
        }),
        (Some(_), None) => Err(ToolStatus::Missing {
            missing: "Aspire CLI".into(),
            help: "Install the Aspire CLI with: dotnet tool install -g Aspire.Cli".into(),
        }),
        (Some((dotnet_root, dotnet_bin, sdk_version)), Some(aspire_bin)) => {
            let path_env = build_path_env(&dotnet_root, &aspire_bin);
            let env = ToolEnv { aspire_bin, dotnet_bin, dotnet_root, path_env, cli_version: String::new(), sdk_version };
            match query_cli_version(&env).await {
                Some(cli_version) => Ok(ToolEnv { cli_version, ..env }),
                None => Err(ToolStatus::Missing {
                    missing: "Aspire CLI".into(),
                    help: "The Aspire CLI was found, but couldn't run. Reinstall it with: dotnet tool update -g Aspire.Cli".into(),
                }),
            }
        }
    }
}

/// Returns the user's home directory across Unix and Windows.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

fn exe_name(base: &str) -> String {
    if cfg!(windows) { format!("{base}.exe") } else { base.to_owned() }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_aspire_bin() -> Option<PathBuf> {
    let name = exe_name("aspire");
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }
    if let Some(home) = home_dir() {
        dirs.push(home.join(".aspire").join("bin"));
        dirs.push(home.join(".dotnet").join("tools"));
    }
    for dir in dirs {
        let candidate = dir.join(&name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

async fn find_dotnet_11() -> Option<(PathBuf, PathBuf, String)> {
    let dotnet_name = exe_name("dotnet");
    let mut roots: Vec<PathBuf> = Vec::new();

    if let Some(root) = std::env::var_os("DOTNET_ROOT").filter(|v| !v.is_empty()) {
        roots.push(PathBuf::from(root));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let bin = dir.join(&dotnet_name);
            if is_executable_file(&bin) {
                // Follow symlinks (e.g. /usr/bin/dotnet -> /usr/share/dotnet/dotnet) so DOTNET_ROOT
                // points to the real directory containing `sdk/`.
                if let Ok(real) = std::fs::canonicalize(&bin)
                    && let Some(parent) = real.parent()
                {
                    roots.push(parent.to_path_buf());
                }
                roots.push(dir);
            }
        }
    }
    if let Some(home) = home_dir() {
        roots.push(home.join(".dotnet"));
    }
    roots.extend(platform_dotnet_roots());

    let mut seen: HashSet<PathBuf> = HashSet::new();
    for root in roots {
        let canonical = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        if !seen.insert(canonical.clone()) {
            continue;
        }
        let bin = root.join(&dotnet_name);
        if !is_executable_file(&bin) {
            continue;
        }
        if let Some(sdk) = probe_dotnet_11_sdk(&root, &bin).await {
            return Some((root, bin, sdk));
        }
    }
    None
}

fn platform_dotnet_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut roots = vec![PathBuf::from(r"C:\Program Files\dotnet")];
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            roots.push(PathBuf::from(local).join("Microsoft").join("dotnet"));
        }
        roots
    }
    #[cfg(target_os = "macos")]
    {
        vec![PathBuf::from("/usr/local/share/dotnet"), PathBuf::from("/opt/homebrew/opt/dotnet/libexec")]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        vec![
            PathBuf::from("/usr/share/dotnet"),
            PathBuf::from("/usr/local/share/dotnet"),
            PathBuf::from("/opt/dotnet"),
            PathBuf::from("/snap/dotnet-sdk/current"),
        ]
    }
}

async fn probe_dotnet_11_sdk(root: &Path, bin: &Path) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.arg("--list-sdks");
    cmd.env("DOTNET_ROOT", root);
    cmd.env("DOTNET_NOLOGO", "1");
    cmd.stdin(std::process::Stdio::null());
    cmd.kill_on_drop(true);
    hide_window(&mut cmd);

    let output = cmd.output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_sdk_list(&stdout)
}

async fn query_cli_version(env: &ToolEnv) -> Option<String> {
    let mut cmd = env.aspire_command(["--version"]);
    let output = cmd.output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_cli_version(&stdout)
}

fn build_path_env(dotnet_root: &Path, aspire_bin: &Path) -> OsString {
    let mut entries: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !entries.contains(&p) {
            entries.push(p);
        }
    };

    push_unique(dotnet_root.to_path_buf());
    if let Some(parent) = aspire_bin.parent() {
        push_unique(parent.to_path_buf());
    }
    if let Some(home) = home_dir() {
        push_unique(home.join(".aspire").join("bin"));
        push_unique(home.join(".dotnet").join("tools"));
    }
    if let Some(existing) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&existing) {
            push_unique(p);
        }
    }
    std::env::join_paths(entries).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

/// Picks the newest SDK version with major >= [`REQUIRED_DOTNET_MAJOR`] from `dotnet --list-sdks`.
pub fn parse_sdk_list(output: &str) -> Option<String> {
    let mut best: Option<String> = None;
    for line in output.lines() {
        let Some(token) = line.split_whitespace().next() else {
            continue;
        };
        let Some(major) = parse_major(token) else {
            continue;
        };
        if major < REQUIRED_DOTNET_MAJOR {
            continue;
        }
        if best.as_deref().is_none_or(|cur| compare_versions(token, cur) == Ordering::Greater) {
            best = Some(token.to_owned());
        }
    }
    best
}

/// Extracts the clean version string from `aspire --version`, stripping build metadata (`+<sha>`).
pub fn parse_cli_version(output: &str) -> Option<String> {
    let cleaned = strip_ansi(output);
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let token = trimmed.split_whitespace().next().unwrap_or(trimmed);
        let version = token.split('+').next().unwrap_or(token).trim();
        if version.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Some(version.to_owned());
        }
    }
    None
}

fn parse_major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

/// Compares semantic versions so stable beats prerelease on the same `major.minor.patch`.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    fn key(v: &str) -> (u32, u32, u32, bool, &str) {
        let without_meta = v.split('+').next().unwrap_or(v);
        let (core, pre) = match without_meta.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_meta, None),
        };
        let mut parts = core.split('.').map(|s| s.parse::<u32>().unwrap_or(0));
        let major = parts.next().unwrap_or(0);
        let minor = parts.next().unwrap_or(0);
        let patch = parts.next().unwrap_or(0);
        (major, minor, patch, pre.is_none(), pre.unwrap_or(""))
    }
    key(a).cmp(&key(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_highest_dotnet_11_or_newer_sdk() {
        let sample = "\
11.0.100-rc.3.26522.148 [/home/dev/.dotnet/sdk]
11.0.100 [/home/dev/.dotnet/sdk]
11.0.101 [/home/dev/.dotnet/sdk]
";
        assert_eq!(parse_sdk_list(sample).as_deref(), Some("11.0.101"));
    }

    #[test]
    fn rejects_older_sdks_when_no_supported_sdk_is_present() {
        let sample = "1.0.100 [/usr/share/dotnet/sdk]\n";
        assert_eq!(parse_sdk_list(sample), None);
    }

    #[test]
    fn strips_commit_metadata_from_cli_version() {
        assert_eq!(parse_cli_version("13.6.0+56f3e9c0d216c0c7069dabb49dd0464e4827744f\n").as_deref(), Some("13.6.0"));
        assert_eq!(parse_cli_version("17.0.2\n").as_deref(), Some("17.0.2"));
    }
}
