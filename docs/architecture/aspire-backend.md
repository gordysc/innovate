# The Aspire backend

`crates/innovate-aspire` combines three local data sources—the Aspire CLI, the running AppHost's HTTPS dashboard telemetry API, and the dashboard's read-only SQLite database—because each source owns a different part of Aspire's runtime state.

<AspireDataSourcesDiagram />

## Finding .NET 11 and the Aspire CLI

Desktop apps launched from an application menu often start without shell startup files (`~/.bashrc`, `~/.zshrc`). `tools.rs` locates both tools reliably:

- **`.NET 11+ SDK`**: checks `DOTNET_ROOT`, `PATH` (following symlinks like `/usr/bin/dotnet` to find the real root containing `sdk/`), `~/.dotnet`, and standard platform paths (`/usr/share/dotnet`, `/usr/local/share/dotnet`, `/opt/dotnet`, `/snap/dotnet-sdk/current`, `/opt/homebrew/opt/dotnet/libexec`, `C:\Program Files\dotnet`, `%LOCALAPPDATA%\Microsoft\dotnet`). It runs `dotnet --list-sdks` and picks the highest SDK with major version `>= 11`.
- **`aspire` CLI**: checks `PATH`, `~/.aspire/bin`, and `~/.dotnet/tools`, then queries `aspire --version`.

Every child process spawned by `ToolEnv` receives the resolved `DOTNET_ROOT`, augmented `PATH`, `DOTNET_NOLOGO=1`, `DOTNET_CLI_TELEMETRY_OPTOUT=1`, `--nologo --non-interactive` (for `aspire`), `kill_on_drop(true)`, and hidden console windows on Windows.

## What comes from the Aspire CLI

The CLI owns AppHost lifecycle, resource state, console logs, scaffolding, and diagnostics:

- **Running AppHosts (`hosts.rs`)**: `aspire ps --format Json` followed by `aspire ps --format Json --follow` streams running AppHosts. `HostRegistry` merges them with remembered paths from `settings.json` using canonicalized paths and overlays transient `Starting`, `Stopping`, and `Failed` states.
- **Starting an AppHost**: runs `dotnet restore`, then `dotnet build --no-restore`, then `aspire start --apphost <path> --no-build --format Json`, emitting progress at each stage. Compiler, MSBuild, NuGet, and CLI errors are stripped of ANSI codes and redacted by `extract_build_errors`. Because `aspire start` detaches the AppHost into its own process group, closing Innovate does not stop running AppHosts.
- **Resources (`resources.rs`)**: runs `aspire describe --format Json --include-hidden` once to discover every resource—including the hidden `aspire-dashboard`—and then follows live updates with `aspire describe --format Json --follow` (throttled to at most 5 snapshots per second).
- **Console output (`console.rs`)**: streams `aspire logs --format Json --follow -t`, batching every 50 ms or 200 lines. A `ConsoleDeduper` keeps a 20,000-line replay window so CLI reconnects within the same run do not duplicate already-shown lines while still allowing genuinely repeated log messages.
- **One-shot commands (`commands.rs`, `new_project.rs`, `discovery.rs`)**: `aspire resource`, `aspire doctor --format Json`, `aspire integration list --format Json`, `aspire add`, `aspire export --apphost <path> --output <staged-zip>` (written beside the chosen destination and renamed into place so replacing an existing file works safely and failed exports clean up the temporary archive), `aspire new` (followed by `.NET 11` retargeting of `.csproj`, `.fsproj`, `.props`, `.targets`, `apphost.cs`, and `global.json`), and recursive filesystem AppHost discovery.

## What comes from the dashboard telemetry API

`aspire describe --include-hidden` exposes the hidden `aspire-dashboard` resource. Before redacting sensitive environment variables from the emitted `Resource`, `resources.rs` extracts a `DashboardInfo` containing:

- `base_url` (preferring the dashboard's `https` endpoint, stripped of paths and login tokens),
- `api_key` (`DASHBOARD__API__PRIMARYAPIKEY`, wrapped in a `SecretString`),
- `app_name` (`ASPIRE_DASHBOARD_APPLICATION_NAME`), and
- `started_at` (used to match the active SQLite run folder).

`supervise_telemetry` watches for changes to `DashboardInfo` and spawns two streaming HTTPS clients (`telemetry.rs`) authenticated with the `x-api-key` header:

- `GET /api/telemetry/logs?follow=true` — streams NDJSON OTLP log envelopes, sorts records by `aspire.log_id` to prevent reconnect cutoffs, and batches updates every 50 ms (or 200 entries).
- `GET /api/telemetry/spans?follow=true` — streams NDJSON OTLP span envelopes, deduplicates by `(trace_id, span_id)` (capped at 50,000 seen keys), and batches updates every 50 ms (or 200 spans).

Why use the dashboard API instead of the CLI? The dashboard already aggregates live OTLP streams in memory with structured attributes, span parent-child IDs, events, and links that the CLI's console log stream does not carry.

## What comes from the SQLite metrics database

Aspire's dashboard stores OpenTelemetry metrics in a local SQLite WAL database under `~/.aspire/dashboard/runs/<RunId>/dashboard.db`, alongside a `run.json` metadata file. Because the dashboard's HTTP telemetry API streams logs and spans rather than querying historical metric buckets, `metrics.rs` reads this SQLite database directly:

1. **Matching the active run**: scans `~/.aspire/dashboard/runs/*/run.json` for an active run (`EndedAtUtc` empty) whose `ApplicationName` matches the AppHost and whose `StartedAtUtc` is within 60 seconds of the dashboard resource's start time. It never settles on an older ended run when a new start time is known.
2. **Read-only access**: opens `dashboard.db` with `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`, a 500 ms busy timeout, and `PRAGMA query_only = ON`, so Innovate can never modify or lock out the dashboard writer.
3. **Selective 1-second polling**: checks `telemetry_metric_instruments` once per second and emits `Event::Instruments` only when the list changes. It queries `telemetry_metric_points` (converting .NET `DateTime.Ticks` and decoding little-endian histogram `bucket_counts` and `explicit_bounds` BLOBs) **only** for the single instrument currently selected on the [Metrics](/guides/metrics) page.
4. **Schema resilience**: reads `dashboard_schema.version` (tested against 18, from Aspire 13.6, and 31, from Aspire 17). Point times are .NET ticks in the older ones and Unix nanoseconds in the newer ones, and the reader asks the table which it has. A later version that keeps the same tables still works; otherwise Innovate sends `Event::MetricsUnavailable` with the version, and logs and traces carry on.

## Session lifecycle

`Backend` maintains at most one active `Session` for the currently selected running AppHost. Each `Session` owns `TaskGuard`s for the resource watcher, console watcher, telemetry supervisor, and metrics poller. Switching AppHosts, stopping the AppHost, or detecting a restart (a new PID or dashboard URL) drops the old `Session`—immediately aborting all child watchers—and emits empty `reset: true` events so stale logs and traces clear before the new run begins.
