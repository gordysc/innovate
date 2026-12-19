# Commands, events, and operations

Everything that crosses between the UI and the backends is defined in `crates/innovate-core/src/message.rs`. The UI sends a `Command` and forgets it; backends respond asynchronously by invoking an `EventSink` callback (`Arc<dyn Fn(Event) + Send + Sync>`).

## How commands flow

`App` holds a `Backend` enum (`crates/innovate/src/backend.rs`):

- `Backend::Live { docker, aspire }` — sends `DockerCommand` and `AspireCommand` over unbounded Tokio `mpsc` channels to the two backend actors.
- `Backend::Channel(std::sync::mpsc::Sender<Command>)` — hands commands to the demo's pretend engine (`demo/engine.rs`) and to tests.
- `Backend::Null` — drops every command, used for headless snapshots.

Commands fall into two groups:

- **Stream and state requests** — fire-and-forget commands (no `Op`), managed mostly by `App::reconcile()` from each page's [`Watches`](/architecture/ui#watches-and-stream-reconciliation):
  - `DockerCommand`: `Refresh`, `MeasureDisk`, `InspectContainer`, `WatchLogs`, `UnwatchLogs`, `WatchStats`, `InspectImage`.
  - `AspireCommand`: `Refresh`, `SetKnown`, `Select`, `WatchMetric`, `Doctor`, `LoadIntegrations`.
- **User operations** — carry an `Op { id: OpId, key: String, title: String }`:
  - `DockerCommand`: `Start`, `Stop`, `Restart`, `Pause`, `Unpause`, `Kill`, `Rename`, `RemoveContainer`, `PruneContainers`, `Run`, `Exec`, `Pull`, `TagImage`, `RemoveImage`, `PruneImages`, `CreateVolume`, `RemoveVolume`, `PruneVolumes`, `CreateNetwork`, `RemoveNetwork`, `Connect`, `Disconnect`, `PruneNetworks`, `PruneBuildCache`, `Compose`.
  - `AspireCommand`: `Discover`, `Start`, `Stop`, `Restart`, `Resource`, `AddIntegration`, `NewProject`, `Export`.

## Life of an operation

<OperationLifecycleDiagram />

1. **Optional confirmation (`App::ask`)**: any destructive action builds a `Confirm` describing what will be lost and passes it to `app.ask(confirm)`. If **Confirm destructive actions** is enabled, the confirmation dialog appears and waits for the user; otherwise the callback runs immediately.
2. **Start (`App::start`)**: allocates a unique `OpId`, inserts a `RunningOp` into `app.ops`, sends the `Command` to the backend, and calls `app.changed()`. Because `RunningOp` stores `op.key` (such as a container ID or AppHost path), any row calling `app.busy(key)` immediately displays a spinner, and the sidebar footer displays the newest running operation.
3. **Background execution and progress**: the backend spawns an async task and emits zero or more `Event::OpProgress { op, fraction, message }` events (for example, Docker layer download bytes or `dotnet restore` / `dotnet build` / `aspire start` stages).
4. **Guaranteed completion (`Event::OpFinished`)**: every `OpId` ends in **exactly one** `Event::OpFinished { op, result }`. In `innovate-docker`, an `OpGuard` enforces this even if the task is aborted or panics—its `Drop` implementation emits an error result if `finish()` was never called.
5. **Apply and settle (`App::apply`)**: removes the `RunningOp` from `app.ops` (clearing the busy indicator) and offers the result to `pages::finished` first:
   - Pages waiting on a specific operation can react inline: `overview::finished` re-measures disk usage after a successful `PruneBuildCache` (returning `false` so the freed-space toast still shows), while `containers::finished` (terminal exec and Run container dialog errors) and `images::finished` (Pull image dialog errors) return `true` when they display the outcome inline to suppress a duplicate toast.
   - Otherwise, `App::finished` shows an **Error** toast (15 seconds) if the operation failed, or a **Success** toast (5 seconds) if the result includes a detail string (such as `Freed 1.2 GB`) or the operation took longer than 3 seconds. Quick, obvious state transitions stay quiet because the table row itself already updated.
6. **Re-sync (`App::changed`)**: recomputes the active page's derived rows and reconciles any stream watches.

## Whole-state vs. incremental events

- **Whole snapshots and status**: `Engine`, `Containers`, `Images`, `Volumes`, `Networks`, `DiskUsage`, `ContainerDetails`, `ImageDetails`, `Tools`, `AppHosts`, `Discovered`, `Resources`, `Instruments`, `Metric`, `TelemetryUnavailable`, `MetricsUnavailable`, `Doctor`, and `Integrations` replace their current state in full.
- **Incremental streams**: `Stats`, `EngineEvent`, `ExecOutput`, `ConsoleLines`, `Logs`, and `Spans` append to bounded in-memory buffers (`20,000` console lines per source; `10,000` structured logs; `10,000` traces; `130` stats samples per container; `200` Docker engine events). `ConsoleLines`, `Logs`, and `Spans` include a `reset: bool` flag so a new AppHost run or container log reconnect cleanly drops older data.
- **Operation and user messages**: `OpProgress`, `OpFinished`, and `Notice`.
- **Selection guard**: `App::apply` drops late Aspire `Resources`, `Logs`, `Spans`, `Instruments`, `Metric`, `TelemetryUnavailable`, `MetricsUnavailable`, and `ConsoleLines` events whose path no longer matches `app.aspire.selected`.
