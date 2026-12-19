//! One-shot Aspire CLI commands: `doctor`, integrations, resource commands and export.

use innovate_core::aspire::{CheckStatus, DoctorCheck, Integration};
use serde::Deserialize;

use crate::cli::{CliError, extract_build_errors, redact_secrets, run_checked, run_output};
use crate::tools::ToolEnv;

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

/// Exports resources and telemetry for the AppHost at `path` to a zip archive at `output`.
pub async fn export_telemetry(tools: &ToolEnv, path: &str, output: &str) -> Result<Option<String>, CliError> {
    let cmd = tools.aspire_command(["export", "--apphost", path, "--output", output]);
    run_checked(cmd, "aspire export").await?;
    Ok(Some(format!("Exported to {output}")))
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
}
