//! Registry credential lookup from `~/.docker/config.json` (`auths`, `credsStore`, `credHelpers`).
//!
//! Secrets, tokens and passwords never enter logs or error messages.

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use bollard::auth::DockerCredentials;
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::process;

const DOCKER_HUB_REGISTRY: &str = "docker.io";
const DOCKER_HUB_SERVER_URL: &str = "https://index.docker.io/v1/";
const HELPER_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Default, Deserialize)]
pub struct DockerConfigFile {
    #[serde(default)]
    pub auths: HashMap<String, AuthEntry>,
    #[serde(rename = "credsStore", default)]
    pub creds_store: Option<String>,
    #[serde(rename = "credHelpers", default)]
    pub cred_helpers: HashMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct AuthEntry {
    #[serde(default)]
    pub auth: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub identitytoken: Option<String>,
    #[serde(default)]
    pub registrytoken: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HelperResponse {
    #[serde(rename = "Username", default)]
    username: String,
    #[serde(rename = "Secret", default)]
    secret: String,
    #[serde(rename = "ServerURL", default)]
    server_url: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum CredentialPlan {
    /// Invoke `docker-credential-<program> get`, trying `server_urls` in order, then optional inline fallback.
    Helper {
        program: String,
        server_urls: Vec<String>,
        fallback: Option<DockerCredentials>,
    },
    Inline(DockerCredentials),
    None,
}

/// Locates `$DOCKER_CONFIG` or `~/.docker`.
pub fn docker_config_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("DOCKER_CONFIG").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    home_dir().map(|home| home.join(".docker"))
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    let key = "HOME";
    #[cfg(windows)]
    let key = "USERPROFILE";
    env::var_os(key).filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Extracts the registry hostname (with optional port) from an image reference.
pub fn extract_registry(reference: &str) -> String {
    let trimmed = reference.trim();
    if let Some((first, _rest)) = trimmed.split_once('/')
        && (first.contains('.') || first.contains(':') || first.eq_ignore_ascii_case("localhost"))
    {
        return normalize_registry(first);
    }
    DOCKER_HUB_REGISTRY.to_owned()
}

/// Normalises a registry key from `config.json` (stripping scheme/path and Docker Hub aliases).
pub fn normalize_registry(key: &str) -> String {
    let stripped = key.trim().strip_prefix("https://").or_else(|| key.trim().strip_prefix("http://")).unwrap_or_else(|| key.trim());
    let host = stripped.split('/').next().unwrap_or(stripped).to_ascii_lowercase();
    match host.as_str() {
        "index.docker.io" | "registry-1.docker.io" | "registry.hub.docker.com" | "docker.io" => DOCKER_HUB_REGISTRY.to_owned(),
        _ => host,
    }
}

/// Parses `config.json` content into a [`DockerConfigFile`].
pub fn parse_config(contents: &str) -> Option<DockerConfigFile> {
    serde_json::from_str(contents).ok()
}

/// Decodes a standard base64 `username:password` string from `auths.<registry>.auth`.
pub fn decode_auth_field(encoded: &str) -> Option<(String, String)> {
    let bytes = decode_base64(encoded)?;
    let decoded = String::from_utf8(bytes).ok()?;
    let (user, pass) = decoded.split_once(':')?;
    Some((user.to_owned(), pass.to_owned()))
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    let mut padding = 0usize;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return None;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        vals.push(v);
    }
    if padding > 2 {
        return None;
    }

    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    let (chunks, rem) = vals.as_chunks::<4>();
    for chunk in chunks {
        out.push((chunk[0] << 2) | (chunk[1] >> 4));
        out.push((chunk[1] << 4) | (chunk[2] >> 2));
        out.push((chunk[2] << 6) | chunk[3]);
    }
    match rem.len() {
        0 => {}
        1 => return None,
        2 => {
            out.push((rem[0] << 2) | (rem[1] >> 4));
        }
        3 => {
            out.push((rem[0] << 2) | (rem[1] >> 4));
            out.push((rem[1] << 4) | (rem[2] >> 2));
        }
        _ => unreachable!(),
    }
    Some(out)
}

fn inline_from_entry(server_address: &str, entry: &AuthEntry) -> Option<DockerCredentials> {
    let mut creds = DockerCredentials {
        serveraddress: Some(server_address.to_owned()),
        identitytoken: entry.identitytoken.clone().filter(|s| !s.is_empty()),
        registrytoken: entry.registrytoken.clone().filter(|s| !s.is_empty()),
        ..Default::default()
    };

    if let Some(auth) = entry.auth.as_deref().filter(|s| !s.is_empty())
        && let Some((user, pass)) = decode_auth_field(auth)
    {
        creds.username = Some(user);
        creds.password = Some(pass);
    }
    if let Some(user) = entry.username.as_deref().filter(|s| !s.is_empty()) {
        creds.username = Some(user.to_owned());
    }
    if let Some(pass) = entry.password.as_deref().filter(|s| !s.is_empty()) {
        creds.password = Some(pass.to_owned());
    }

    let has_secret = creds.username.is_some() || creds.password.is_some() || creds.identitytoken.is_some() || creds.registrytoken.is_some();
    has_secret.then_some(creds)
}

fn find_inline_auth(config: &DockerConfigFile, registry: &str) -> Option<(String, DockerCredentials)> {
    // Prefer an exact key match before falling back to normalised registry matching.
    if let Some((key, entry)) = config.auths.get_key_value(registry)
        && let Some(creds) = inline_from_entry(key, entry)
    {
        return Some((key.clone(), creds));
    }
    let mut keys: Vec<&String> = config.auths.keys().collect();
    keys.sort();
    for key in keys {
        if normalize_registry(key) == registry
            && let Some(entry) = config.auths.get(key)
            && let Some(creds) = inline_from_entry(key, entry)
        {
            return Some((key.clone(), creds));
        }
    }
    None
}

fn helper_server_urls(registry: &str, matched_key: Option<&str>) -> Vec<String> {
    let mut urls = Vec::new();
    let mut push_unique = |s: String| {
        if !s.is_empty() && !urls.contains(&s) {
            urls.push(s);
        }
    };
    if let Some(k) = matched_key {
        push_unique(k.to_owned());
    }
    if registry == DOCKER_HUB_REGISTRY {
        push_unique(DOCKER_HUB_SERVER_URL.to_owned());
        push_unique(DOCKER_HUB_REGISTRY.to_owned());
    } else {
        push_unique(registry.to_owned());
        push_unique(format!("https://{registry}"));
    }
    urls
}

/// Decides how to fetch credentials for `reference` from a parsed `config.json`.
pub fn plan_for_image(config: &DockerConfigFile, reference: &str) -> CredentialPlan {
    let registry = extract_registry(reference);
    let inline = find_inline_auth(config, &registry);

    // 1. Per-registry credHelpers take precedence. An empty string explicitly disables helpers.
    let helper_match = config.cred_helpers.get_key_value(&registry).or_else(|| {
        let mut keys: Vec<&String> = config.cred_helpers.keys().collect();
        keys.sort();
        keys.into_iter().find(|k| normalize_registry(k) == registry).and_then(|k| config.cred_helpers.get_key_value(k))
    });

    if let Some((key, helper)) = helper_match {
        let helper = helper.trim();
        if !helper.is_empty() {
            return CredentialPlan::Helper {
                program: helper.to_owned(),
                server_urls: helper_server_urls(&registry, Some(key)),
                fallback: inline.map(|(_, c)| c),
            };
        }
        return match inline {
            Some((_, creds)) => CredentialPlan::Inline(creds),
            None => CredentialPlan::None,
        };
    }

    // 2. Default credsStore if configured.
    if let Some(store) = config.creds_store.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let auth_key = inline
            .as_ref()
            .map(|(k, _)| k.as_str())
            .or_else(|| config.auths.keys().find(|k| normalize_registry(k) == registry).map(String::as_str));
        return CredentialPlan::Helper {
            program: store.to_owned(),
            server_urls: helper_server_urls(&registry, auth_key),
            fallback: inline.map(|(_, c)| c),
        };
    }

    // 3. Inline `auths`.
    match inline {
        Some((_, creds)) => CredentialPlan::Inline(creds),
        None => CredentialPlan::None,
    }
}

/// Looks up registry credentials for `reference` from the user's Docker config directory.
pub async fn lookup_for_image(reference: &str) -> Option<DockerCredentials> {
    let dir = docker_config_dir()?;
    lookup_in_dir(&dir, reference).await
}

async fn lookup_in_dir(config_dir: &Path, reference: &str) -> Option<DockerCredentials> {
    let path = config_dir.join("config.json");
    let contents = tokio::fs::read_to_string(&path).await.ok()?;
    let config = parse_config(&contents)?;
    match plan_for_image(&config, reference) {
        CredentialPlan::None => None,
        CredentialPlan::Inline(creds) => Some(creds),
        CredentialPlan::Helper { program, server_urls, fallback } => {
            for url in &server_urls {
                if let Some(creds) = run_credential_helper(&program, url).await {
                    return Some(creds);
                }
            }
            fallback
        }
    }
}

async fn run_credential_helper(helper: &str, server_url: &str) -> Option<DockerCredentials> {
    // Reject helpers containing path separators so config.json cannot execute arbitrary paths.
    if helper.contains('/') || helper.contains('\\') || helper.contains("..") {
        tracing::warn!(helper, "ignoring invalid docker credential helper name");
        return None;
    }
    let binary = format!("docker-credential-{helper}");
    let spawned = process::command(&binary)
        .arg("get")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // A helper waiting on a locked keychain is dropped at the timeout, so don't leave it running.
        .kill_on_drop(true)
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(err) => {
            tracing::debug!(helper = %binary, kind = ?err.kind(), "credential helper unavailable");
            return None;
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(server_url.as_bytes()).await;
        let _ = stdin.shutdown().await;
    }

    let output = match tokio::time::timeout(HELPER_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(_)) | Err(_) => {
            tracing::debug!(helper = %binary, "credential helper timed out or failed");
            return None;
        }
    };

    if !output.status.success() {
        return None;
    }

    let parsed: HelperResponse = serde_json::from_slice(&output.stdout).ok()?;
    if parsed.secret.is_empty() && parsed.username.is_empty() {
        return None;
    }

    let server = parsed.server_url.filter(|s| !s.is_empty()).unwrap_or_else(|| server_url.to_owned());
    // Docker credential helpers represent an identity token with the sentinel username `<token>`.
    if parsed.username == "<token>" {
        Some(DockerCredentials { identitytoken: Some(parsed.secret), serveraddress: Some(server), ..Default::default() })
    } else {
        Some(DockerCredentials {
            username: (!parsed.username.is_empty()).then_some(parsed.username),
            password: (!parsed.secret.is_empty()).then_some(parsed.secret),
            serveraddress: Some(server),
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_registry_from_image_references() {
        assert_eq!(extract_registry("redis"), "docker.io");
        assert_eq!(extract_registry("redis:8.2"), "docker.io");
        assert_eq!(extract_registry("library/redis:8.2"), "docker.io");
        assert_eq!(extract_registry("myorg/myapp:v1"), "docker.io");
        assert_eq!(extract_registry("docker.io/library/redis:8.2"), "docker.io");
        assert_eq!(extract_registry("index.docker.io/library/redis"), "docker.io");
        assert_eq!(extract_registry("ghcr.io/gordysc/innovate:latest"), "ghcr.io");
        assert_eq!(extract_registry("mcr.microsoft.com/dotnet/aspnet:11.0"), "mcr.microsoft.com");
        assert_eq!(extract_registry("localhost:5000/app:v2"), "localhost:5000");
        assert_eq!(extract_registry("localhost/app@sha256:abcdef"), "localhost");
    }

    #[test]
    fn normalises_registry_keys() {
        assert_eq!(normalize_registry("https://index.docker.io/v1/"), "docker.io");
        assert_eq!(normalize_registry("registry-1.docker.io"), "docker.io");
        assert_eq!(normalize_registry("https://ghcr.io/"), "ghcr.io");
        assert_eq!(normalize_registry("http://LocalHost:5000/v2/"), "localhost:5000");
    }

    #[test]
    fn decodes_base64_auth_including_colons_in_password() {
        // "alice:s3:cr3t" -> "YWxpY2U6czM6Y3IzdA=="
        assert_eq!(decode_auth_field("YWxpY2U6czM6Y3IzdA=="), Some(("alice".into(), "s3:cr3t".into())));
        // Unpadded base64
        assert_eq!(decode_auth_field("YWxpY2U6czM6Y3IzdA"), Some(("alice".into(), "s3:cr3t".into())));
        assert_eq!(decode_auth_field("not!valid!base64"), None);
    }

    #[test]
    fn plans_cred_helpers_before_creds_store_and_auths() {
        let json = r#"{
            "auths": {
                "https://index.docker.io/v1/": { "auth": "YWxpY2U6cGFzcw==" },
                "ghcr.io": { "identitytoken": "tok-123" },
                "quay.io": { "auth": "Ym9iOnNlY3JldA==" }
            },
            "credsStore": "desktop",
            "credHelpers": {
                "ghcr.io": "ecr-login",
                "quay.io": ""
            }
        }"#;
        let cfg = parse_config(json).expect("valid config");

        // ghcr.io uses its dedicated credHelper with inline fallback
        match plan_for_image(&cfg, "ghcr.io/org/app:1") {
            CredentialPlan::Helper { program, server_urls, fallback } => {
                assert_eq!(program, "ecr-login");
                assert!(server_urls.contains(&"ghcr.io".to_owned()));
                assert_eq!(fallback.and_then(|c| c.identitytoken).as_deref(), Some("tok-123"));
            }
            other => panic!("expected Helper, got {other:?}"),
        }

        // quay.io explicitly disabled helpers with "", so it goes straight to inline auth
        match plan_for_image(&cfg, "quay.io/org/app:1") {
            CredentialPlan::Inline(creds) => {
                assert_eq!(creds.username.as_deref(), Some("bob"));
                assert_eq!(creds.password.as_deref(), Some("secret"));
            }
            other => panic!("expected Inline, got {other:?}"),
        }

        // Docker Hub falls back to credsStore with canonical server URL
        match plan_for_image(&cfg, "redis:8.2") {
            CredentialPlan::Helper { program, server_urls, fallback } => {
                assert_eq!(program, "desktop");
                assert_eq!(server_urls[0], "https://index.docker.io/v1/");
                assert_eq!(fallback.and_then(|c| c.username).as_deref(), Some("alice"));
            }
            other => panic!("expected Helper, got {other:?}"),
        }
    }

    #[test]
    fn inline_auths_without_store() {
        let json = r#"{
            "auths": {
                "https://index.docker.io/v1/": { "auth": "dXNlcjpwdw==" },
                "empty.example.com": {}
            }
        }"#;
        let cfg = parse_config(json).expect("valid config");
        match plan_for_image(&cfg, "nginx:latest") {
            CredentialPlan::Inline(creds) => {
                assert_eq!(creds.username.as_deref(), Some("user"));
                assert_eq!(creds.password.as_deref(), Some("pw"));
            }
            other => panic!("expected Inline, got {other:?}"),
        }
        assert_eq!(plan_for_image(&cfg, "empty.example.com/app"), CredentialPlan::None);
        assert_eq!(plan_for_image(&cfg, "other.example.com/app"), CredentialPlan::None);
    }
}
