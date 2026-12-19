# Security and privacy

Innovate is a local developer tool. It connects only to your local container engine, local Aspire CLI, local AppHost dashboard, and registries you explicitly pull images from.

## No telemetry and no accounts

- Innovate has no analytics, crash reporting, update checker, or user accounts.
- Every `dotnet` and `aspire` child process spawned by `innovate-aspire` sets `DOTNET_CLI_TELEMETRY_OPTOUT=1`.
- This documentation site uses no analytics scripts, no external fonts, and no third-party CDNs.

## Keeping secrets out of logs, errors, and state

Multiple layers prevent tokens, API keys, passwords, and connection strings from leaking:

- **Dashboard API keys**: `DASHBOARD__API__PRIMARYAPIKEY` is wrapped in `SecretString` (`innovate-aspire/src/resources.rs`), whose `Debug` implementation always prints `[redacted]`.
- **Aspire environment redaction**: `is_sensitive_key` removes values from `Resource.environment` and `Resource.properties` for any key matching `APIKEY`, `API_KEY`, `TOKEN`, `PASSWORD`, `SECRET`, `PRIVATEKEY`, `PRIVATE_KEY`, `CREDENTIAL`, `CONNECTIONSTRINGS__*`, `OTEL_EXPORTER_OTLP_HEADERS`, or `AUTHORIZATION` before the `Resource` reaches the UI.
- **Dashboard login tokens**: `strip_login_token` removes `?t=` and `?token=` query parameters from `Resource.urls` and `Resource.dashboard_url`.
- **CLI error redaction**: `redact_secrets` (`innovate-aspire/src/cli.rs`) strips query tokens (`?t=`, `&t=`, `?token=`, `&token=`) and quoted or unquoted values after keys such as `x-api-key`, `x-otlp-api-key`, `password`, `pwd`, `apikey`, `api_key`, `primaryapikey`, `browsertoken`, `sharedaccesskey`, `accountkey`, `access_token`, `token`, and `secret` before build errors, `aspire doctor` messages, or connection errors reach logs or the UI.
- **Docker endpoint URLs**: `sanitize_endpoint` strips any `user:pass@` userinfo from `DOCKER_HOST` URLs before displaying or logging them.
- **Container environment masking**: the [Containers Inspect tab](/guides/containers#inspect) masks every environment variable as `••••••••` in both the environment list and the raw JSON viewer until you explicitly reveal a key or click **Reveal all**.
- **Registry credential helpers**: `innovate-docker/src/credentials.rs` rejects any helper name containing `/`, `\`, or `..` so a malformed `config.json` cannot invoke an arbitrary path, runs `docker-credential-<helper>` with a 5-second timeout and `kill_on_drop(true)`, and never logs returned secrets.
- **Telemetry export warning**: exporting an AppHost's telemetry via `aspire export` writes logs and environment details into a `.zip` archive, so Innovate always displays a warning dialog (`ui/dialogs.rs`) before opening the save dialog.

## Safe external links

URLs displayed in Innovate come from untrusted sources such as running containers and Aspire resources. `App::open_url` (`crates/innovate/src/app.rs`) accepts only `http://` and `https://` addresses and refuses every other scheme (`file://`, `ssh://`, custom OS protocol handlers, etc.), reporting an error toast instead of handing the string to the operating system.

## Loopback-only self-signed TLS and no redirects

Local Aspire dashboards commonly serve HTTPS with a self-signed .NET development certificate. `innovate-aspire/src/telemetry.rs` builds its `reqwest` client with:

- `danger_accept_invalid_certs(true)` **only** when the parsed URL host is a loopback address (`localhost`, `*.localhost`, `127.0.0.0/8`, or `::1`). Non-loopback URLs always enforce normal TLS certificate verification.
- `reqwest::redirect::Policy::none()` so a loopback endpoint cannot redirect a request carrying `x-api-key` to another host.

## Filesystem and memory safety

- **No `unsafe` Rust**: the workspace sets `unsafe_code = "forbid"` in `Cargo.toml`.
- **Symlink-safe project retargeting**: when `New project` retargets generated files to `net11.0`, `retarget_directory` inspects entries with `fs::symlink_metadata` and skips all file and directory symlinks so it cannot modify anything outside the new project folder.
- **Read-only SQLite access**: `metrics.rs` opens `dashboard.db` with `SQLITE_OPEN_READ_ONLY` and `PRAGMA query_only = ON`.
- **Confirmation before destructive actions**: every destructive action goes through a confirmation prompt (see each page's **Destructive actions** section and [Settings](/guides/settings)).
