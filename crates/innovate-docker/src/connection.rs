//! Docker Engine discovery, connection, health probing, backoff and friendly error rewriting.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bollard::Docker;
use bollard::errors::Error as BollardError;
use bollard::models::{SystemInfo, SystemVersion};
use innovate_core::docker::{EngineInfo, EngineStatus};
use serde::Deserialize;

use crate::credentials::docker_config_dir;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const CLIENT_TIMEOUT: Duration = Duration::from_secs(120);
const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// Snapshot of environment inputs used to discover candidate Docker endpoints.
#[derive(Clone, Debug, Default)]
pub struct EnvSnapshot {
    pub docker_host: Option<String>,
    pub docker_context: Option<String>,
    pub home: Option<PathBuf>,
    pub xdg_runtime_dir: Option<PathBuf>,
    pub tmpdir: Option<PathBuf>,
    pub uid: Option<u32>,
    pub platform: Option<Platform>,
}

impl EnvSnapshot {
    pub fn capture() -> Self {
        let non_empty = |key: &str| env::var(key).ok().filter(|s| !s.trim().is_empty());
        let non_empty_path = |key: &str| env::var_os(key).filter(|s| !s.is_empty()).map(PathBuf::from);
        let home = if cfg!(windows) { non_empty_path("USERPROFILE") } else { non_empty_path("HOME") };
        let xdg_runtime_dir = non_empty_path("XDG_RUNTIME_DIR");
        let uid = detect_uid(xdg_runtime_dir.as_deref());
        Self {
            docker_host: non_empty("DOCKER_HOST"),
            docker_context: non_empty("DOCKER_CONTEXT"),
            home,
            xdg_runtime_dir,
            tmpdir: non_empty_path("TMPDIR"),
            uid,
            platform: Some(Platform::current()),
        }
    }

    fn platform(&self) -> Platform {
        self.platform.unwrap_or_else(Platform::current)
    }
}

fn detect_uid(xdg_runtime_dir: Option<&Path>) -> Option<u32> {
    if let Some(dir) = xdg_runtime_dir
        && let Some(uid) = dir.file_name().and_then(|n| n.to_str()).and_then(|s| s.parse::<u32>().ok())
    {
        return Some(uid);
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:")
                    && let Some(uid) = rest.split_whitespace().next().and_then(|s| s.parse::<u32>().ok())
                {
                    return Some(uid);
                }
            }
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointCandidate {
    pub uri: String,
    pub explicit: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DiscoveryPlan {
    Candidates(Vec<EndpointCandidate>),
    ContextNotFound { name: String },
}

#[derive(Deserialize)]
struct ConfigContext {
    #[serde(rename = "currentContext", default)]
    current_context: Option<String>,
}

#[derive(Deserialize)]
struct ContextMeta {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Endpoints", default)]
    endpoints: ContextEndpoints,
}

#[derive(Deserialize, Default)]
struct ContextEndpoints {
    #[serde(default)]
    docker: Option<ContextEndpoint>,
}

#[derive(Deserialize)]
struct ContextEndpoint {
    #[serde(rename = "Host", default)]
    host: Option<String>,
}

/// Reads `currentContext` from `<config_dir>/config.json`.
pub fn current_context_from_dir(config_dir: &Path) -> Option<String> {
    let contents = fs::read_to_string(config_dir.join("config.json")).ok()?;
    let cfg: ConfigContext = serde_json::from_str(&contents).ok()?;
    cfg.current_context.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// Looks up a named Docker context under `<config_dir>/contexts/meta/*/meta.json`.
pub fn lookup_context_host(config_dir: &Path, name: &str) -> Option<String> {
    let meta_root = config_dir.join("contexts").join("meta");
    let entries = fs::read_dir(meta_root).ok()?;
    for entry in entries.flatten() {
        let Ok(contents) = fs::read_to_string(entry.path().join("meta.json")) else { continue };
        let Ok(meta) = serde_json::from_str::<ContextMeta>(&contents) else { continue };
        if meta.name == name {
            return meta.endpoints.docker.and_then(|d| d.host).filter(|h| !h.trim().is_empty());
        }
    }
    None
}

/// Builds the ordered list of Docker Engine endpoints to try.
///
/// Order:
/// 1. `DOCKER_HOST` (explicit override; no silent fallback to another daemon).
/// 2. Active `docker context` (`DOCKER_CONTEXT` env or `currentContext` in `config.json`).
/// 3. Platform default and well-known alternatives (Docker Desktop, Colima, OrbStack,
///    Rancher Desktop, rootless Docker, Podman).
pub fn discover_endpoints(env: &EnvSnapshot, config_dir: Option<&Path>) -> DiscoveryPlan {
    if let Some(host) = env.docker_host.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return DiscoveryPlan::Candidates(vec![EndpointCandidate { uri: host.to_owned(), explicit: true }]);
    }

    let mut candidates = Vec::new();
    let mut push = |uri: String, explicit: bool| {
        if !uri.is_empty() && !candidates.iter().any(|c: &EndpointCandidate| c.uri == uri) {
            candidates.push(EndpointCandidate { uri, explicit });
        }
    };

    let active_context = env
        .docker_context
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| (s.to_owned(), true))
        .or_else(|| config_dir.and_then(current_context_from_dir).map(|s| (s, false)));

    if let Some((ctx_name, from_env)) = active_context
        && ctx_name != "default"
    {
        match config_dir.and_then(|dir| lookup_context_host(dir, &ctx_name)) {
            Some(host) => push(host, from_env),
            None if from_env => return DiscoveryPlan::ContextNotFound { name: ctx_name },
            None => {}
        }
    }

    for uri in platform_candidates(env) {
        push(uri, false);
    }

    DiscoveryPlan::Candidates(candidates)
}

fn unix_uri(path: PathBuf) -> String {
    format!("unix://{}", path.display())
}

fn platform_candidates(env: &EnvSnapshot) -> Vec<String> {
    let mut out = Vec::new();
    match env.platform() {
        Platform::Linux => {
            out.push("unix:///var/run/docker.sock".to_owned());
            if let Some(home) = &env.home {
                out.push(unix_uri(home.join(".docker/desktop/docker.sock")));
            }
            if let Some(xdg) = &env.xdg_runtime_dir {
                out.push(unix_uri(xdg.join("docker.sock")));
            }
            if let Some(uid) = env.uid {
                out.push(format!("unix:///run/user/{uid}/docker.sock"));
            }
            if let Some(home) = &env.home {
                out.push(unix_uri(home.join(".colima/default/docker.sock")));
                out.push(unix_uri(home.join(".rd/docker.sock")));
            }
            if let Some(xdg) = &env.xdg_runtime_dir {
                out.push(unix_uri(xdg.join("podman/podman.sock")));
            }
            if let Some(uid) = env.uid {
                out.push(format!("unix:///run/user/{uid}/podman/podman.sock"));
            }
            out.push("unix:///run/podman/podman.sock".to_owned());
        }
        Platform::MacOs => {
            out.push("unix:///var/run/docker.sock".to_owned());
            if let Some(home) = &env.home {
                out.push(unix_uri(home.join(".docker/run/docker.sock")));
                out.push(unix_uri(home.join(".orbstack/run/docker.sock")));
                out.push(unix_uri(home.join(".colima/default/docker.sock")));
                out.push(unix_uri(home.join(".colima/docker.sock")));
                out.push(unix_uri(home.join(".rd/docker.sock")));
                out.push(unix_uri(home.join(".local/share/containers/podman/machine/podman.sock")));
            }
            if let Some(tmp) = &env.tmpdir {
                out.push(unix_uri(tmp.join("podman/podman-machine-default-api.sock")));
            }
        }
        Platform::Windows => {
            out.push("npipe:////./pipe/docker_engine".to_owned());
            out.push("npipe:////./pipe/dockerDesktopLinuxEngine".to_owned());
            out.push("npipe:////./pipe/rancher_desktop".to_owned());
            out.push("npipe:////./pipe/podman-machine-default".to_owned());
        }
    }
    out
}

/// Strips any embedded userinfo (`user:pass@`) from a URL before showing or logging it.
pub fn sanitize_endpoint(endpoint: &str) -> String {
    let Some(scheme_end) = endpoint.find("://") else {
        return endpoint.to_owned();
    };
    let rest = &endpoint[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if let Some(at) = authority.rfind('@') {
        format!("{}{}{}", &endpoint[..scheme_end + 3], &authority[at + 1..], &rest[authority_end..])
    } else {
        endpoint.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailureKind {
    PermissionDenied,
    NotInstalled,
    NotRunning,
    ContextNotFound(String),
    Other(String),
}

/// Builds a user-facing `EngineStatus::Unavailable` tailored to the platform and failure cause.
pub fn unavailable_status(kind: FailureKind, platform: Platform, endpoint: &str) -> EngineStatus {
    let ep = sanitize_endpoint(endpoint);
    let (error, hint) = match (kind, platform) {
        (FailureKind::PermissionDenied, Platform::Linux) => (
            format!("Permission denied connecting to {ep}."),
            "Add your user to the docker group (`sudo usermod -aG docker $USER`) and sign back in, or check the socket permissions."
                .to_owned(),
        ),
        (FailureKind::PermissionDenied, Platform::MacOs) => (
            format!("Permission denied connecting to {ep}."),
            "Check permissions on the Docker socket or restart Docker Desktop.".to_owned(),
        ),
        (FailureKind::PermissionDenied, Platform::Windows) => (
            format!("Permission denied connecting to {ep}."),
            "Add your user to the docker-users group and sign back in, or restart Docker Desktop.".to_owned(),
        ),
        (FailureKind::NotInstalled, Platform::Linux) => (
            "Docker Engine isn't installed.".to_owned(),
            "Install Docker Engine or Podman and start the service; Innovate will connect automatically.".to_owned(),
        ),
        (FailureKind::NotInstalled, Platform::MacOs) => {
            ("Docker isn't installed.".to_owned(), "Install Docker Desktop, OrbStack or Colima and start it.".to_owned())
        }
        (FailureKind::NotInstalled, Platform::Windows) => {
            ("Docker isn't installed.".to_owned(), "Install Docker Desktop and start it.".to_owned())
        }
        (FailureKind::NotRunning, Platform::Linux) => (
            "Docker Engine isn't running.".to_owned(),
            "Start the daemon with `sudo systemctl start docker`, or start Docker Desktop or Podman.".to_owned(),
        ),
        (FailureKind::NotRunning, Platform::MacOs) => {
            ("Docker isn't running.".to_owned(), "Start Docker Desktop, OrbStack or Colima.".to_owned())
        }
        (FailureKind::NotRunning, Platform::Windows) => {
            ("Docker isn't running.".to_owned(), "Start Docker Desktop and wait for the engine to finish starting.".to_owned())
        }
        (FailureKind::ContextNotFound(name), _) => (
            format!("Docker context \"{name}\" wasn't found."),
            "Check DOCKER_CONTEXT or run `docker context ls` to pick an existing context.".to_owned(),
        ),
        (FailureKind::Other(msg), _) => {
            (msg, format!("Check that the Docker Engine is running and reachable at {ep}, or check DOCKER_HOST."))
        }
    };
    EngineStatus::Unavailable { error, hint }
}

/// Capped exponential backoff for reconnecting to the engine.
#[derive(Clone, Copy, Debug)]
pub struct Backoff {
    current: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

impl Backoff {
    pub fn new() -> Self {
        Self { current: INITIAL_BACKOFF }
    }

    pub fn next_delay(&mut self) -> Duration {
        let delay = self.current;
        self.current = (self.current * 2).min(MAX_BACKOFF);
        delay
    }

    pub fn reset(&mut self) {
        self.current = INITIAL_BACKOFF;
    }
}

/// A live connection to the Docker Engine along with its metadata.
#[derive(Clone)]
pub struct Connection {
    pub docker: Docker,
    pub endpoint: String,
    pub info: EngineInfo,
}

/// Attempts to connect to the Docker Engine, trying configured and well-known endpoints.
pub async fn connect() -> Result<Connection, EngineStatus> {
    let env = EnvSnapshot::capture();
    let config_dir = docker_config_dir();
    let platform = env.platform();

    let candidates = match discover_endpoints(&env, config_dir.as_deref()) {
        DiscoveryPlan::Candidates(c) => c,
        DiscoveryPlan::ContextNotFound { name } => {
            return Err(unavailable_status(FailureKind::ContextNotFound(name), platform, ""));
        }
    };

    let mut permission_denied: Option<String> = None;
    let mut explicit_error: Option<(String, FailureKind)> = None;
    let mut saw_refused_or_socket = false;

    for candidate in &candidates {
        match try_endpoint(&candidate.uri).await {
            Ok(conn) => return Ok(conn),
            Err(err_kind) => {
                tracing::debug!(
                    endpoint = %sanitize_endpoint(&candidate.uri),
                    ?err_kind,
                    "docker endpoint probe failed"
                );
                if candidate.explicit {
                    explicit_error = Some((candidate.uri.clone(), err_kind));
                    break;
                }
                match err_kind {
                    FailureKind::PermissionDenied => {
                        permission_denied.get_or_insert_with(|| candidate.uri.clone());
                    }
                    FailureKind::NotRunning => saw_refused_or_socket = true,
                    FailureKind::Other(_) => saw_refused_or_socket = true,
                    FailureKind::NotInstalled | FailureKind::ContextNotFound(_) => {}
                }
            }
        }
    }

    if let Some((endpoint, kind)) = explicit_error {
        return Err(unavailable_status(kind, platform, &endpoint));
    }
    if let Some(endpoint) = permission_denied {
        return Err(unavailable_status(FailureKind::PermissionDenied, platform, &endpoint));
    }
    let default_ep = candidates.first().map(|c| c.uri.as_str()).unwrap_or("");
    let kind = if saw_refused_or_socket || has_container_cli() { FailureKind::NotRunning } else { FailureKind::NotInstalled };
    Err(unavailable_status(kind, platform, default_ep))
}

async fn try_endpoint(endpoint: &str) -> Result<Connection, FailureKind> {
    // Fast pre-check on Unix sockets to distinguish missing socket from permission denied.
    if let Some(socket_path) = endpoint.strip_prefix("unix://") {
        match fs::metadata(socket_path) {
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(FailureKind::NotInstalled),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => return Err(FailureKind::PermissionDenied),
            Err(err) => return Err(FailureKind::Other(format!("Couldn't access socket: {err}."))),
        }
    }

    let probe = Docker::connect_with_host(endpoint).map_err(|err| classify_bollard_error(&err))?.with_timeout(PROBE_TIMEOUT);

    let docker = probe.negotiate_version().await.map_err(|err| classify_bollard_error(&err))?.with_timeout(CLIENT_TIMEOUT);

    let (info_res, version_res) = tokio::join!(docker.info(), docker.version());
    let sys_info = info_res.map_err(|err| classify_bollard_error(&err))?;
    let sys_version = version_res.map_err(|err| classify_bollard_error(&err))?;

    let info = map_engine_info(&sys_info, &sys_version, endpoint);
    Ok(Connection { docker, endpoint: endpoint.to_owned(), info })
}

fn classify_bollard_error(err: &BollardError) -> FailureKind {
    if is_permission_denied(err) {
        return FailureKind::PermissionDenied;
    }
    if is_not_running(err) {
        return FailureKind::NotRunning;
    }
    match err {
        BollardError::SocketNotFoundError(_) => FailureKind::NotInstalled,
        BollardError::DockerContextNotFoundError { name } => FailureKind::ContextNotFound(name.clone()),
        _ => FailureKind::Other(friendly_error(err)),
    }
}

fn is_permission_denied(err: &BollardError) -> bool {
    if let BollardError::IOError { err: io_err } = err
        && io_err.kind() == io::ErrorKind::PermissionDenied
    {
        return true;
    }
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("permission denied") || lower.contains("access is denied")
}

fn is_not_running(err: &BollardError) -> bool {
    if let BollardError::IOError { err: io_err } = err
        && matches!(io_err.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound | io::ErrorKind::BrokenPipe)
    {
        return true;
    }
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("connection refused")
        || lower.contains("no such file or directory")
        || lower.contains("cannot find the file")
        || lower.contains("system cannot find")
        || lower.contains("error trying to connect")
}

fn has_container_cli() -> bool {
    let Some(path_var) = env::var_os("PATH") else { return false };
    let names: &[&str] = if cfg!(windows) { &["docker.exe", "podman.exe"] } else { &["docker", "podman"] };
    for dir in env::split_paths(&path_var) {
        for name in names {
            if dir.join(name).is_file() {
                return true;
            }
        }
    }
    false
}

/// Maps Docker `/info` and `/version` responses into [`EngineInfo`].
pub fn map_engine_info(info: &SystemInfo, version: &SystemVersion, endpoint: &str) -> EngineInfo {
    EngineInfo {
        name: info.name.clone().unwrap_or_default(),
        version: version.version.clone().or_else(|| info.server_version.clone()).unwrap_or_default(),
        api_version: version.api_version.clone().unwrap_or_default(),
        os: info.operating_system.clone().or_else(|| version.os.clone()).unwrap_or_default(),
        arch: info.architecture.clone().or_else(|| version.arch.clone()).unwrap_or_default(),
        kernel: info.kernel_version.clone().or_else(|| version.kernel_version.clone()).unwrap_or_default(),
        cpus: info.ncpu.unwrap_or(0).max(0) as u32,
        memory: info.mem_total.unwrap_or(0).max(0) as u64,
        storage_driver: info.driver.clone().unwrap_or_default(),
        root_dir: info.docker_root_dir.clone().unwrap_or_default(),
        endpoint: sanitize_endpoint(endpoint),
    }
}

/// Rewrites raw Bollard and Docker Engine error messages into plain, actionable sentences.
pub fn friendly_error(err: &BollardError) -> String {
    match err {
        BollardError::DockerResponseServerError { status_code, message } => rewrite_daemon_message(*status_code, message),
        BollardError::DockerStreamError { error } => rewrite_daemon_message(500, error),
        BollardError::RequestTimeoutError => "The Docker Engine didn't respond in time.".to_owned(),
        BollardError::SocketNotFoundError(_) => "Couldn't reach the Docker Engine socket.".to_owned(),
        BollardError::DockerContextNotFoundError { name } => {
            format!("Docker context \"{name}\" wasn't found.")
        }
        BollardError::UnsupportedURISchemeError { uri } => {
            format!("Unsupported Docker endpoint scheme: {}.", sanitize_endpoint(uri))
        }
        BollardError::IOError { err } if err.kind() == io::ErrorKind::PermissionDenied => {
            "Permission denied connecting to the Docker Engine.".to_owned()
        }
        BollardError::IOError { .. } | BollardError::HyperLegacyError { .. } | BollardError::HyperResponseError { .. } => {
            "Lost connection to the Docker Engine.".to_owned()
        }
        other => ensure_sentence(&other.to_string()),
    }
}

/// Rewrites a raw Docker Engine error string into a plain sentence when the raw text is unhelpful.
pub fn rewrite_daemon_message(status_code: u16, raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();

    // Port already in use
    if lower.contains("port is already allocated") || lower.contains("address already in use") {
        if let Some(port) = extract_bound_port(trimmed) {
            return format!("Port {port} is already in use. Choose another host port or stop what's using it.");
        }
        return "That host port is already in use. Choose another port or stop what's using it.".to_owned();
    }

    // Container name already taken
    if lower.contains("the container name") && lower.contains("is already in use") {
        if let Some(name) = extract_quoted_name(trimmed) {
            let clean = name.trim_start_matches('/');
            return format!("A container named \"{clean}\" already exists. Choose another name or remove the existing container.");
        }
        return "A container with that name already exists.".to_owned();
    }

    // Image in use by container
    if lower.contains("image is being used by") || (lower.contains("unable to delete") && lower.contains("must be forced")) {
        return "This image is used by a container. Remove the container first, or force-remove the image.".to_owned();
    }

    // Volume in use
    if lower.contains("volume is in use") {
        return "This volume is in use by a container. Remove the container before deleting the volume.".to_owned();
    }

    // Built-in network or active endpoints
    if lower.contains("pre-defined network") || lower.contains("predefined network") {
        return "Built-in Docker networks can't be removed.".to_owned();
    }
    if lower.contains("has active endpoints") {
        return "This network still has containers attached. Disconnect them before removing it.".to_owned();
    }

    // Container state errors
    if lower.contains("is not running") {
        return "The container isn't running. Start it first.".to_owned();
    }
    if lower.contains("is already paused") {
        return "The container is already paused.".to_owned();
    }
    if lower.contains("is not paused") {
        return "The container isn't paused.".to_owned();
    }

    // Registry auth / missing image
    if lower.contains("pull access denied") || lower.contains("unauthorized") || lower.contains("authentication required") {
        return "Couldn't pull the image: authentication is required or the image doesn't exist. Sign in with `docker login`.".to_owned();
    }
    if lower.contains("manifest unknown") || lower.contains("manifest for") && lower.contains("not found") {
        return "That image tag wasn't found in the registry. Check the image name and tag.".to_owned();
    }

    // Common 404s
    if status_code == 404 {
        if lower.contains("no such container") {
            return "That container no longer exists.".to_owned();
        }
        if lower.contains("no such image") {
            return "That image wasn't found.".to_owned();
        }
        if lower.contains("no such volume") {
            return "That volume no longer exists.".to_owned();
        }
        if lower.contains("no such network") {
            return "That network no longer exists.".to_owned();
        }
    }

    if trimmed.is_empty() {
        return format!("Docker Engine returned status {status_code}.");
    }
    ensure_sentence(trimmed)
}

fn extract_bound_port(msg: &str) -> Option<&str> {
    // Matches "... Bind for 0.0.0.0:8080 failed ..." or "... [::]:8080 ..."
    for token in msg.split_whitespace() {
        if let Some((_, port_part)) = token.rsplit_once(':') {
            let digits = port_part.trim_end_matches(|c: char| !c.is_ascii_digit());
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                return Some(digits);
            }
        }
    }
    None
}

fn extract_quoted_name(msg: &str) -> Option<&str> {
    let (_, after_open) = msg.split_once('"')?;
    let (inside, _) = after_open.split_once('"')?;
    Some(inside)
}

fn ensure_sentence(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return "Docker Engine reported an error.".to_owned();
    }
    let mut chars = trimmed.chars();
    let mut out = String::with_capacity(trimmed.len() + 1);
    if let Some(first) = chars.next() {
        for upper in first.to_uppercase() {
            out.push(upper);
        }
        out.push_str(chars.as_str());
    }
    if !out.ends_with('.') && !out.ends_with('!') && !out.ends_with('?') {
        out.push('.');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_context(dir: &Path, hash: &str, name: &str, host: &str) {
        let meta = dir.join("contexts").join("meta").join(hash);
        fs::create_dir_all(&meta).expect("create context dir");
        let body = format!(r#"{{"Name":"{name}","Endpoints":{{"docker":{{"Host":"{host}"}}}}}}"#);
        fs::write(meta.join("meta.json"), body).expect("write meta.json");
    }

    #[test]
    fn docker_host_overrides_context_and_defaults() {
        let tmp = tempfile::tempdir().expect("tempdir");
        write_context(tmp.path(), "abc", "colima", "unix:///tmp/colima.sock");
        let env = EnvSnapshot {
            docker_host: Some("tcp://127.0.0.1:2375".into()),
            docker_context: Some("colima".into()),
            platform: Some(Platform::Linux),
            ..EnvSnapshot::default()
        };
        assert_eq!(
            discover_endpoints(&env, Some(tmp.path())),
            DiscoveryPlan::Candidates(vec![EndpointCandidate { uri: "tcp://127.0.0.1:2375".into(), explicit: true }])
        );
    }

    #[test]
    fn active_context_comes_before_platform_candidates() {
        let tmp = tempfile::tempdir().expect("tempdir");
        write_context(tmp.path(), "ctx1", "orbstack", "unix:///Users/me/.orbstack/run/docker.sock");
        fs::write(tmp.path().join("config.json"), r#"{"currentContext":"orbstack"}"#).expect("write config");

        let env = EnvSnapshot { home: Some(PathBuf::from("/Users/me")), platform: Some(Platform::MacOs), ..EnvSnapshot::default() };
        let DiscoveryPlan::Candidates(list) = discover_endpoints(&env, Some(tmp.path())) else {
            panic!("expected candidates");
        };
        assert_eq!(list[0].uri, "unix:///Users/me/.orbstack/run/docker.sock");
        assert!(list.iter().any(|c| c.uri == "unix:///var/run/docker.sock"));
        assert!(list.iter().any(|c| c.uri == "unix:///Users/me/.colima/default/docker.sock"));
        // Deduplicated: orbstack should appear only once
        assert_eq!(list.iter().filter(|c| c.uri.contains(".orbstack")).count(), 1);
    }

    #[test]
    fn explicit_missing_docker_context_reports_not_found() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let env = EnvSnapshot { docker_context: Some("missing".into()), platform: Some(Platform::Linux), ..EnvSnapshot::default() };
        assert_eq!(discover_endpoints(&env, Some(tmp.path())), DiscoveryPlan::ContextNotFound { name: "missing".into() });
    }

    #[test]
    fn linux_candidates_include_desktop_rootless_colima_rancher_and_podman() {
        let env = EnvSnapshot {
            home: Some(PathBuf::from("/home/dev")),
            xdg_runtime_dir: Some(PathBuf::from("/run/user/1000")),
            uid: Some(1000),
            platform: Some(Platform::Linux),
            ..EnvSnapshot::default()
        };
        let DiscoveryPlan::Candidates(list) = discover_endpoints(&env, None) else {
            panic!("expected candidates");
        };
        let uris: Vec<&str> = list.iter().map(|c| c.uri.as_str()).collect();
        assert_eq!(uris[0], "unix:///var/run/docker.sock");
        assert!(uris.contains(&"unix:///home/dev/.docker/desktop/docker.sock"));
        assert!(uris.contains(&"unix:///run/user/1000/docker.sock"));
        assert!(uris.contains(&"unix:///home/dev/.colima/default/docker.sock"));
        assert!(uris.contains(&"unix:///home/dev/.rd/docker.sock"));
        assert!(uris.contains(&"unix:///run/user/1000/podman/podman.sock"));
        assert!(uris.contains(&"unix:///run/podman/podman.sock"));
    }

    #[test]
    fn windows_candidates_include_named_pipes() {
        let env = EnvSnapshot { platform: Some(Platform::Windows), ..EnvSnapshot::default() };
        let DiscoveryPlan::Candidates(list) = discover_endpoints(&env, None) else {
            panic!("expected candidates");
        };
        assert_eq!(list[0].uri, "npipe:////./pipe/docker_engine");
    }

    #[test]
    fn sanitizes_credentials_out_of_endpoint_urls() {
        assert_eq!(sanitize_endpoint("https://user:secret@docker.example.com:2376/v1"), "https://docker.example.com:2376/v1");
        assert_eq!(sanitize_endpoint("unix:///var/run/docker.sock"), "unix:///var/run/docker.sock");
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let mut b = Backoff::new();
        assert_eq!(b.next_delay(), Duration::from_secs(1));
        assert_eq!(b.next_delay(), Duration::from_secs(2));
        assert_eq!(b.next_delay(), Duration::from_secs(4));
        assert_eq!(b.next_delay(), Duration::from_secs(8));
        assert_eq!(b.next_delay(), Duration::from_secs(16));
        assert_eq!(b.next_delay(), Duration::from_secs(30));
        assert_eq!(b.next_delay(), Duration::from_secs(30));
        b.reset();
        assert_eq!(b.next_delay(), Duration::from_secs(1));
    }

    #[test]
    fn rewrites_raw_engine_errors_into_plain_sentences() {
        assert_eq!(
            rewrite_daemon_message(
                500,
                "driver failed programming external connectivity on endpoint web: Bind for 0.0.0.0:8080 failed: port is already allocated"
            ),
            "Port 8080 is already in use. Choose another host port or stop what's using it."
        );
        assert_eq!(
            rewrite_daemon_message(409, r#"Conflict. The container name "/cache" is already in use by container "abc"."#),
            r#"A container named "cache" already exists. Choose another name or remove the existing container."#
        );
        assert_eq!(
            rewrite_daemon_message(
                409,
                "conflict: unable to delete 1234 (cannot be forced) - image is being used by running container 5678"
            ),
            "This image is used by a container. Remove the container first, or force-remove the image."
        );
        assert_eq!(
            rewrite_daemon_message(403, "network bridge is a pre-defined network and cannot be removed"),
            "Built-in Docker networks can't be removed."
        );
        assert_eq!(rewrite_daemon_message(404, "No such container: missing"), "That container no longer exists.");
    }

    #[test]
    fn unavailable_hints_match_platform_and_failure() {
        let EngineStatus::Unavailable { error, hint } =
            unavailable_status(FailureKind::PermissionDenied, Platform::Linux, "unix:///var/run/docker.sock")
        else {
            panic!("expected unavailable");
        };
        assert!(error.contains("Permission denied"));
        assert!(hint.contains("usermod -aG docker"));

        let EngineStatus::Unavailable { hint, .. } = unavailable_status(FailureKind::NotRunning, Platform::MacOs, "") else {
            panic!("expected unavailable");
        };
        assert!(hint.contains("OrbStack"));
    }
}
