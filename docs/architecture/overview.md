# Architecture

Innovate is a Rust workspace of four crates with a strict boundary between rendering and IO. The desktop window never touches the network, filesystem, Docker socket, or child processes directly—aside from loading and saving `settings.json`. Logs you save are written on a thread of their own. Backends never import or touch the UI.

<CrateDiagram />

## The four crates

| Crate | Responsibility | Workspace dependencies |
| --- | --- | --- |
| `innovate-core` | Domain types (`Container`, `Resource`, `LogEntry`, `Span`, `Trace`, `MetricData`, `Settings`) and the `Command` / `Event` contract in `message.rs`. Zero IO. | none |
| `innovate-docker` | Talks to the Docker Engine API through `bollard`, streams events/stats/logs, reads Docker registry credentials, and runs `docker compose` via the CLI. | `innovate-core` |
| `innovate-aspire` | Detects the .NET 11+ SDK and Aspire CLI, watches running AppHosts and resources, streams OTLP logs and traces over HTTPS, and reads metrics from SQLite. | `innovate-core` |
| `innovate` | Application state (`App`), 13 pages, shared widgets, command palette, theme, demo simulator, snapshot runner, and app startup (`launch.rs`). | `innovate-core`, `innovate-docker`, `innovate-aspire` |

The entire workspace compiles with `unsafe_code = "forbid"`, `unused_must_use = "deny"`, and Clippy warnings denied in CI.

## Why the UI does no IO

Keeping IO out of the UI crate gives Innovate three practical properties:

1. **The window never blocks.** Frame rendering runs synchronously on the UI thread with Rune. Slow image pulls, unresponsive Docker daemons, or `dotnet build` runs execute on a background 2-worker Tokio runtime and report progress as events.
2. **Every page is testable and snapshottable without real tools.** Because `App` talks to a [`Backend`](/architecture/commands-and-events#how-commands-flow) enum (`Live`, `Channel`, or `Null`), unit tests and `--demo` snapshots drive the real UI code with deterministic in-memory data and assert exact outgoing `Command`s without a Docker daemon or .NET SDK.
3. **Whole-state snapshots keep UI state consistent.** Backends emit complete lists (for example, `Event::Containers(Vec<Container>)` rather than add/remove deltas), so a dropped or repeated event cannot leave stale rows behind.

## Startup and event batching

In `crates/innovate/src/launch.rs`:

1. With `--demo`, or in headless snapshot mode (`--snap` / `--tree`), Innovate skips the Tokio runtime and shows made-up data. Snapshots use `Backend::Null`. The demo window uses `Backend::Channel`, and `demo/engine.rs` answers each command as an engine would.
2. In live mode, Innovate creates a 2-worker Tokio runtime, loads `settings.json`, creates an unbounded `mpsc` event channel, and spawns `innovate_docker::spawn` and `innovate_aspire::spawn`.
3. A background loop reads from the event channel and drains every immediately available event into a single batch, applying the whole burst in one UI update (`handle.update(...)`) so high-volume streams cost one frame rather than one per event.
4. A 1-second interval timer calls `App::tick(Timestamp::now())` to refresh relative timestamps and expire old toasts.
5. When the window closes, `launch.rs` calls `runtime.shutdown_background()` so the app exits immediately without waiting on mid-flight requests.
