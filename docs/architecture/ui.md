# The UI and Rune

The `innovate` crate renders the entire desktop interface with [Rune](https://github.com/anomalyco/rune) and `rune-kit`. All state lives in one struct, updates pass through one reconciliation bottleneck, and every page follows the same module shape.

## State and `App::changed()`

`App` (`crates/innovate/src/app.rs`) holds everything the window renders:

- `settings` and `settings_path` (`None` in demo mode and tests)
- `backend` (`Live`, `Channel`, or `Null`)
- `route` (one of the 13 `Route` variants), `sidebar` and `inspector` `PaneState`s, `now: Timestamp`
- `docker: Docker` and `aspire: Aspire` domain caches
- `consoles: HashMap<LogSource, Console>` (bounded 20,000-line `AnsiLog` buffers)
- `ops: BTreeMap<OpId, RunningOp>`, `toasts: Vec<ToastItem>`, `confirm: Option<Confirm>`, `export_host: Option<String>`, `palette: Palette`, `host_menu: bool`
- `pages: Pages` (the per-page `State` struct for each of the 13 pages), `glide: Glide` (shared chart glide timing), and the latest normal window size saved on close/quit

One rule keeps derived data and backend streams consistent: **every state-changing handler ends with `app.changed()`**. (`App::apply`, `App::navigate`, and `App::start` call it automatically.)

`App::changed()` does two things:

1. Calls `pages::sync(self)` for the **currently visible route only**. Other pages catch up when you navigate to them, so off-screen tables never waste CPU filtering or sorting.
2. Calls `self.reconcile()` to diff active backend streams.

## Watches and stream reconciliation

Pages never send `WatchStats`, `WatchLogs`, `InspectContainer`, `InspectImage`, or `WatchMetric` directly inside click handlers. Instead, each page implements `watches(&App, &mut Watches)` to declare what streams it needs right now:

| Active page | Requested watches |
| --- | --- |
| Overview, Compose | `stats = true` |
| Containers | `stats = true`, `container_details` for the open container (re-requested if its state changes), and `container_logs` when the Logs tab is open |
| Images | `image_details` for the open image |
| Metrics | `metric = Some((selected_id, window_seconds))` when not paused |
| All pages | `app_host = app.aspire.selected` |

`App::reconcile()` compares the new `Watches` struct against the previous one and sends commands **only for the fields that changed**. Navigating away from Containers stops stats and log streams automatically.

## Page contract and shell layout

Every module under `crates/innovate/src/pages/` follows the same contract (`pages/mod.rs`):

- `State`: implements `Default` and lives in `Pages`.
- `view(&App, &mut Ui) -> PageView`: returns title, optional subtitle, toolbar actions, optional filter band, scrollable body, and optional right-hand inspector.
- `sync(&mut App)`: computes filtered/sorted row indices and cached plots or layouts; pages with expensive derived data (Console, Structured logs, Traces, Metrics, Resources graph) guard `sync` with a lightweight `SyncKey` so 1-second ticks do zero redundant work.
- `watches(&App, &mut Watches)` (optional): declares needed backend streams.

`ui/mod.rs` wraps every `PageView` in a `rune_kit::shell::SplitView` with a resizable sidebar (`200–340 pt`), toolbar, optional filter strip, page body, optional resizable inspector (`320–720 pt`), and an overlay layer (`ui.layer`) for menus, popovers, dialogs, the command palette, and toasts.

## Theme and status semantics

`crates/innovate/src/theme.rs` defines the entire palette from a `PaletteSeed` (graphite backgrounds, crisp foregrounds, and one periwinkle accent: `#8f98ff` in dark mode, `#4f57e0` in light mode) plus `Tokens` in OKLCH space for Aspire, Docker, and an 8-hue chart series that avoids red (reserved for failure).

`crates/innovate/src/ui/chart.rs` draws every line chart. A `Timeline` puts container samples on one shared clock of whole seconds, with gaps where nothing was sampled. The curve is monotone, so it passes through every point and never draws a peak that wasn't there. As each second arrives, the renderer slides the line into place on its own, without rebuilding the view.

- Pages never write literal color values.
- `Tone` (`Good`, `Busy`, `Warn`, `Bad`, `Idle`) maps every Aspire condition, AppHost state, log severity, and container state to one consistent color, always paired with words beside the dot.
- A unit test (`text_meets_wcag_aa_on_every_surface_it_sits_on`) asserts that base, muted, and accent text meet WCAG AA (`>= 4.5:1`) on `page`, `bg_base`, and `layer_01` in both themes.

## Rune patterns worth knowing

Innovate pins Rune to a single commit across `Cargo.toml`. Four Rune behaviors show up across the pages:

- **Shrinking children**: flex items do not shrink below their content size unless given `.min_h(0.0)` or `.min_w(0.0)`. Scrollable panels and truncating labels set these explicitly.
- **Line wrapping**: text stays on one line unless `.wrap()` or `.wrap_anywhere()` is called.
- **Keys on dynamic siblings**: sibling elements that appear and disappear conditionally need a `.key(...)` so Rune preserves focus, hover, and scroll state across frames.
- **Overlays**: menus, popovers, dialogs, and toasts push themselves onto `ui.layer`, which `rune_kit::root(body, ui.layer)` renders above the shell.
