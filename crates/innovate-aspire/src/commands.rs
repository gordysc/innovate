//! One-shot Aspire CLI commands: `doctor`, integrations, resource commands and export.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use innovate_core::aspire::{CheckStatus, DoctorCheck, Integration};
use serde::Deserialize;

use crate::cli::{CliError, extract_build_errors, redact_secrets, run_checked, run_output};
use crate::tools::ToolEnv;

static EXPORT_NONCE: AtomicU64 = AtomicU64::new(0);

/// Runs `aspire doctor --format Json` and returns parsed diagnostic checks.
pub async fn doctor(tools: &ToolEnv) -> Result<Vec<DoctorCheck>, CliError> {
    let cmd = tools.aspire_command(["doctor", "--format", "Json"]);
    let out = run_output(cmd, "aspire doctor").await?;
    // `aspire doctor` can exit non-zero when a check fails while still printing valid JSON.
    if let Ok(checks) = parse_doctor_json(&out.stdout) {
        return Ok(checks);
    }
    if out.success {
        return Err(CliError::Failed { message: "Couldn't parse output from aspire doctor.".into() });
    }
    let detail = extract_build_errors(&out.stdout, &out.stderr);
    Err(CliError::Failed { message: if detail.is_empty() { "aspire doctor failed.".into() } else { detail } })
}

/// Lists available Aspire hosting integrations for the AppHost at `path`.
pub async fn load_integrations(tools: &ToolEnv, path: &str) -> Result<Vec<Integration>, CliError> {
    let cmd = tools.aspire_command(["integration", "list", "--apphost", path, "--format", "Json"]);
    let stdout = run_checked(cmd, "aspire integration list").await?;
    parse_integrations_json(&stdout).map_err(|e| CliError::Failed { message: format!("Couldn't parse integration list: {e}") })
}

/// Adds a hosting integration package to the AppHost at `path`.
pub async fn add_integration(tools: &ToolEnv, path: &str, package: &str, version: &str) -> Result<Option<String>, CliError> {
    let mut args = vec!["add", package, "--apphost", path];
    let version = version.trim();
    if !version.is_empty() {
        args.push("--version");
        args.push(version);
    }
    let cmd = tools.aspire_command(args);
    run_checked(cmd, "aspire add").await?;
    Ok(Some(format!("Added {package}")))
}

/// Executes a resource command (such as `start`, `stop`, `restart`, `rebuild`) on `resource`.
pub async fn run_resource_command(tools: &ToolEnv, path: &str, resource: &str, command: &str) -> Result<Option<String>, CliError> {
    let cmd = tools.aspire_command(["resource", resource, command, "--apphost", path]);
    run_checked(cmd, "aspire resource").await?;
    Ok(None)
}

/// Removes a staged temporary file if an export fails or is cancelled before it can be moved into place.
struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn staged_export_path(parent: &Path) -> PathBuf {
    let pid = std::process::id();
    loop {
        let nonce = EXPORT_NONCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".innovate-export-{pid}-{nonce}.zip"));
        if !candidate.exists() {
            return candidate;
        }
    }
}

/// Exports resources and telemetry for the AppHost at `path` to a zip archive at `output`.
///
/// Writes to a fresh `.zip` beside `output` first, then moves it into place. That way replacing an
/// existing file chosen in the save dialog always works even if `aspire export` refuses to
/// overwrite, and a failed or cancelled export leaves any earlier file untouched.
pub async fn export_telemetry(tools: &ToolEnv, path: &str, output: &str) -> Result<Option<String>, CliError> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return Err(CliError::Failed { message: "Choose where to save the export.".into() });
    }
    let dest = PathBuf::from(trimmed);
    if tokio::fs::metadata(&dest).await.is_ok_and(|meta| meta.is_dir()) {
        return Err(CliError::Failed { message: "Choose a file path, not a folder.".into() });
    }
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    match tokio::fs::metadata(parent).await {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(CliError::Failed { message: format!("{} isn't a folder.", parent.display()) }),
        Err(_) => return Err(CliError::Failed { message: format!("Folder doesn't exist: {}", parent.display()) }),
    }

    let staged = staged_export_path(parent);
    let mut guard = TempFileGuard::new(staged.clone());
    let mut cmd = tools.aspire_command(["export", "--apphost", path]);
    cmd.arg("--output").arg(&staged);
    run_checked(cmd, "aspire export").await?;

    if tokio::fs::metadata(&staged).await.is_err() {
        return Err(CliError::Failed { message: "aspire export finished without creating the zip file.".into() });
    }

    if let Err(err) = tokio::fs::rename(&staged, &dest).await {
        // On Windows `rename` doesn't overwrite an existing file.
        if dest.exists() && tokio::fs::remove_file(&dest).await.is_ok() {
            tokio::fs::rename(&staged, &dest)
                .await
                .map_err(|e| CliError::Failed { message: format!("Couldn't replace {}: {e}", dest.display()) })?;
        } else {
            return Err(CliError::Failed { message: format!("Couldn't save export to {}: {err}", dest.display()) });
        }
    }
    guard.disarm();
    Ok(Some(format!("Exported to {trimmed}")))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DoctorPayload {
    Wrapped { checks: Vec<RawDoctorCheck> },
    List(Vec<RawDoctorCheck>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDoctorCheck {
    #[serde(default)]
    category: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    fix: Option<String>,
    #[serde(default)]
    link: Option<String>,
    #[serde(default)]
    details: Option<String>,
}

/// Parses `aspire doctor --format Json` output into [`DoctorCheck`]s.
pub fn parse_doctor_json(json: &str) -> Result<Vec<DoctorCheck>, serde_json::Error> {
    let trimmed = json.trim();
    let raw = match serde_json::from_str::<DoctorPayload>(trimmed)? {
        DoctorPayload::Wrapped { checks } | DoctorPayload::List(checks) => checks,
    };
    Ok(raw
        .into_iter()
        .map(|c| DoctorCheck {
            category: c.category,
            name: c.name,
            status: parse_check_status(&c.status),
            message: redact_secrets(&c.message),
            fix: c.fix.filter(|s| !s.is_empty()).map(|s| redact_secrets(&s)),
            link: c.link.filter(|s| !s.is_empty()),
            details: c.details.filter(|s| !s.is_empty()).map(|s| redact_secrets(&s)),
        })
        .collect())
}

fn parse_check_status(status: &str) -> CheckStatus {
    match status.trim().to_ascii_lowercase().as_str() {
        "pass" | "passed" | "ok" | "success" => CheckStatus::Pass,
        "fail" | "failed" | "error" => CheckStatus::Fail,
        _ => CheckStatus::Warning,
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum IntegrationsPayload {
    List(Vec<RawIntegration>),
    Wrapped { integrations: Vec<RawIntegration> },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIntegration {
    #[serde(default)]
    name: String,
    #[serde(default)]
    package: String,
    #[serde(default)]
    version: String,
}

/// Parses `aspire integration list --format Json` output into [`Integration`]s.
pub fn parse_integrations_json(json: &str) -> Result<Vec<Integration>, serde_json::Error> {
    let trimmed = json.trim();
    let raw = match serde_json::from_str::<IntegrationsPayload>(trimmed)? {
        IntegrationsPayload::List(items) | IntegrationsPayload::Wrapped { integrations: items } => items,
    };
    Ok(raw
        .into_iter()
        .filter(|i| !i.name.is_empty() || !i.package.is_empty())
        .map(|i| Integration { name: i.name, package: i.package, version: i.version })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_doctor_json_with_extra_and_missing_fields() {
        let fixture = r#"{
          "checks": [
            {
              "category": "sdk",
              "name": "dotnet-sdk",
              "status": "pass",
              "message": ".NET 11.0.101 installed (x64)",
              "unknownField": 123
            },
            {
              "category": "environment",
              "name": "dev-certs",
              "status": "warning",
              "message": "HTTPS development certificate is only partially trusted",
              "fix": "Run aspire certs trust",
              "link": "https://aka.ms/aspire-prerequisites#dev-certs",
              "details": "Certificate needs trust"
            },
            {
              "category": "container",
              "name": "docker",
              "status": "fail",
              "message": "Docker daemon not reachable"
            }
          ],
          "summary": { "passed": 1, "warnings": 1, "failed": 1 }
        }"#;
        let checks = parse_doctor_json(fixture).expect("parse doctor");
        assert_eq!(checks.len(), 3);
        assert_eq!(checks[0].status, CheckStatus::Pass);
        assert_eq!(checks[0].fix, None);
        assert_eq!(checks[1].status, CheckStatus::Warning);
        assert_eq!(checks[1].link.as_deref(), Some("https://aka.ms/aspire-prerequisites#dev-certs"));
        assert_eq!(checks[2].status, CheckStatus::Fail);
    }

    #[test]
    fn parses_integrations_json_with_unknown_fields() {
        let fixture = r#"[
          {
            "name": "redis",
            "package": "Aspire.Hosting.Redis",
            "version": "17.0.2",
            "extra": true
          },
          {
            "name": "postgres",
            "package": "Aspire.Hosting.PostgreSQL"
          }
        ]"#;
        let items = parse_integrations_json(fixture).expect("parse integrations");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "redis");
        assert_eq!(items[0].package, "Aspire.Hosting.Redis");
        assert_eq!(items[0].version, "17.0.2");
        assert_eq!(items[1].version, "");
    }

    #[cfg(unix)]
    fn fake_tools(dir: &Path, script: &str) -> ToolEnv {
        use std::os::unix::fs::PermissionsExt;
        let aspire_bin = dir.join("aspire");
        std::fs::write(&aspire_bin, script).expect("write fake aspire");
        std::fs::set_permissions(&aspire_bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        ToolEnv {
            aspire_bin,
            dotnet_bin: dir.join("dotnet"),
            dotnet_root: dir.to_path_buf(),
            path_env: std::env::var_os("PATH").unwrap_or_default(),
            cli_version: "13.6.0".into(),
            sdk_version: "11.0.101".into(),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn export_telemetry_writes_new_file_and_replaces_existing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Fake `aspire export` that refuses to overwrite an existing `--output` path.
        let script = r#"#!/bin/sh
out=""
while [ $# -gt 0 ]; do
    if [ "$1" = "--output" ]; then
        out="$2"
        shift 2
    else
        shift
    fi
done
if [ -e "$out" ]; then
    echo "error: file already exists" >&2
    exit 1
fi
printf 'PK-new-export' > "$out"
"#;
        let tools = fake_tools(dir.path(), script);
        let dest = dir.path().join("Shop-telemetry.zip");

        let detail =
            export_telemetry(&tools, "/src/Shop/Shop.AppHost.csproj", dest.to_str().expect("utf8")).await.expect("exports new file");
        assert_eq!(detail.as_deref(), Some(format!("Exported to {}", dest.display()).as_str()));
        assert_eq!(std::fs::read(&dest).expect("read"), b"PK-new-export");

        // Replace an already-existing file cleanly.
        std::fs::write(&dest, b"old-content").expect("seed existing");
        export_telemetry(&tools, "/src/Shop/Shop.AppHost.csproj", dest.to_str().expect("utf8")).await.expect("replaces existing file");
        assert_eq!(std::fs::read(&dest).expect("read replaced"), b"PK-new-export");

        // No staged temp files left behind.
        let leftover: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".innovate-export-"))
            .collect();
        assert!(leftover.is_empty(), "leftover temp files: {leftover:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn export_telemetry_failure_preserves_existing_file_and_cleans_up_temp() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = r#"#!/bin/sh
out=""
while [ $# -gt 0 ]; do
    if [ "$1" = "--output" ]; then
        out="$2"
        shift 2
    else
        shift
    fi
done
printf 'partial' > "$out"
echo "Error: AppHost is not running" >&2
exit 1
"#;
        let tools = fake_tools(dir.path(), script);
        let dest = dir.path().join("Shop-telemetry.zip");
        std::fs::write(&dest, b"previous-good-export").expect("seed");

        let err = export_telemetry(&tools, "/src/Shop/Shop.AppHost.csproj", dest.to_str().expect("utf8")).await.expect_err("should fail");
        assert!(err.to_string().contains("AppHost is not running"), "{err}");
        assert_eq!(std::fs::read(&dest).expect("read original"), b"previous-good-export");

        let leftover: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".innovate-export-"))
            .collect();
        assert!(leftover.is_empty(), "leftover temp files: {leftover:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn export_telemetry_rejects_blank_or_directory_output() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tools = fake_tools(dir.path(), "#!/bin/sh\nexit 0\n");

        assert!(export_telemetry(&tools, "/a", "   ").await.is_err());
        assert!(export_telemetry(&tools, "/a", dir.path().to_str().expect("utf8")).await.is_err());
        assert!(export_telemetry(&tools, "/a", dir.path().join("missing/out.zip").to_str().expect("utf8")).await.is_err());
    }
}
