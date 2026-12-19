# The Docker backend

`crates/innovate-docker` connects to any Docker Engine API-compatible daemon via `bollard`, keeps object lists synchronized from engine events, streams container stats and logs on demand, and runs Compose actions through the `docker` CLI.

## Connecting to an engine

`connection.rs` discovers candidate endpoints in strict priority order:

1. **`DOCKER_HOST`**: treated as an explicit override. If it fails, Innovate reports the error and does not silently fall back to another daemon.
2. **Active Docker context**: checks `DOCKER_CONTEXT` (explicit) or `currentContext` in `$DOCKER_CONFIG/config.json` (default `~/.docker/config.json`) and reads the host URI from `contexts/meta/*/meta.json`.
3. **Platform defaults and alternatives**:
   - **Linux**: `/var/run/docker.sock`, `~/.docker/desktop/docker.sock`, `$XDG_RUNTIME_DIR/docker.sock`, `/run/user/<uid>/docker.sock`, Colima (`~/.colima/default/docker.sock`), Rancher Desktop (`~/.rd/docker.sock`), and rootless/rootful Podman sockets.
   - **macOS**: `/var/run/docker.sock`, Docker Desktop (`~/.docker/run/docker.sock`), OrbStack (`~/.orbstack/run/docker.sock`), Colima, Rancher Desktop, and Podman machine sockets.
   - **Windows**: `npipe:////./pipe/docker_engine`, `dockerDesktopLinuxEngine`, `rancher_desktop`, and `podman-machine-default`.

On Unix sockets, Innovate checks socket metadata first so it can distinguish **not installed / not running** from **permission denied** and return a platform-specific fix hint. After negotiating API version with a 5-second probe timeout (and switching to a 120-second client timeout), it fetches `/info` and `/version` and emits `Event::Engine(EngineStatus::Connected)`.

When unavailable, the backend retries with capped exponential backoff (`1s → 2s → 4s → 8s → 16s → 30s`). Sending `DockerCommand::Refresh` resets backoff and probes immediately. While disconnected, any incoming user operation fails immediately with `Event::OpFinished` rather than hanging.

## Engine events and coalesced list refreshes

Once connected, `run_connected` opens the Docker `/events` stream **before** requesting initial lists, anchored at the current Unix second so changes during startup are never missed.

- Each Docker event is forwarded to the UI as `Event::EngineEvent` (shown in Overview's Recent activity) and mapped to a `RefreshSet` mask indicating which lists (`Containers`, `Images`, `Volumes`, `Networks`) changed.
- Event-triggered refreshes coalesce behind a **150 ms** timer (`EVENT_COALESCE`) so bursts like `docker compose up` produce one refresh instead of dozens.
- `RefreshScheduler` runs list fetches in background tasks off the command loop so slow endpoints never block user commands. It enforces:
  - **At most one in-flight refresh plus one queued follow-up** per list kind.
  - **Monotonic per-list generations** so an older slow fetch can never overwrite a newer result.
  - **Connection generations** so results from a dropped connection are discarded after reconnect.
- When the container list updates, `apply_list_payload` recomputes image container counts and volume user lists immediately and updates `StatsManager`'s set of running container IDs.
- Network list refreshes inspect each network concurrently (up to 8 at a time) because newer Docker API versions omit attached containers from `GET /networks`.
- Disk usage (`/system/df?verbose=true`) runs once in the background after connect and on demand via `DockerCommand::MeasureDisk`, populating both `Event::DiskUsage` and per-volume sizes.

## Stats and log streams

- **Container stats (`StatsManager`)**: stays completely idle until the UI sends `DockerCommand::WatchStats(true)` (only active on Overview, Compose, and Containers). When enabled, it opens one streaming `/containers/{id}/stats` connection per running container, computes CPU percentage (handling both Linux cgroups and Windows containers), subtracts inactive file cache (`total_inactive_file` / `inactive_file`) from memory usage, calculates network and block IO byte rates from deltas, and flushes all latest samples in **one `Event::Stats` per second**.
- **Container logs (`LogManager`)**: starts on `WatchLogs { id }` and stops on `UnwatchLogs { id }`. It requests the last 2,000 lines with timestamps, splits arbitrary UTF-8 byte chunks cleanly into lines (up to 256 KB per line), batches emissions to at most once every **100 ms**, and tracks how far stdout and stderr each got in a `LogCursor`, so reconnecting neither repeats a line nor loses one that was cut off.

## Operations, registry credentials, and Compose

- **Operations (`operations.rs`)**: every user command runs in its own task wrapped in an `OpGuard`. The tasks belong to the connection, so losing the engine or closing the app stops them. Raw Docker daemon errors are rewritten by `rewrite_daemon_message` into plain sentences (for example, port conflicts, duplicate container names, in-use images/volumes, and 404s).
- **Image pulls and credentials (`credentials.rs`)**: before pulling an image, Innovate resolves credentials from `$DOCKER_CONFIG/config.json` in Docker's standard order: per-registry `credHelpers` → global `credsStore` → inline `auths` (base64 or token). Pull progress aggregates bytes across all downloading and extracting layers, throttled to every 100 ms.
- **Compose (`compose.rs`)**: Docker's HTTP Engine API does not implement Compose orchestration, so Compose actions (`Up`, `Stop`, `Restart`, `Down`) spawn `docker compose -p <project>`. Innovate sets `DOCKER_HOST` to the exact connected endpoint and removes `DOCKER_CONTEXT` so `docker compose` always targets the same engine. If config files exist on disk, `-f` and `--project-directory` are passed; for `Stop`, `Restart`, and `Down`, missing files are omitted so projects can still be torn down by name.
