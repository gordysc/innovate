# Overview and command palette

Overview is the home screen of Innovate. It puts active problems at the top, followed by the selected Aspire AppHost, Docker CPU and memory usage, busiest containers, disk usage, and recent Docker engine events.

<AppScreenshot
  name="overview"
  alt="Innovate Overview page showing Needs attention with five issues, the Shop AppHost condition bar, Docker CPU and memory line charts, busiest containers, and disk usage"
  caption="Overview surfaces failed AppHosts, degraded resources, unhealthy containers, and recent error logs first."
/>

## Needs attention

When anything is broken, Overview opens with a **Needs attention** card ordered by urgency:

1. **Failed AppHosts** — projects that failed to start, with the build or launch error.
2. **Failed or degraded Aspire resources** — resources with unhealthy or degraded health reports or a non-zero exit code.
3. **Unhealthy, dead, or restarting Docker containers** — only running unhealthy containers, dead containers, or restarting containers count. Exited containers do not trigger alerts.
4. **Recent error logs** — OpenTelemetry error and critical logs from the last 15 minutes, grouped by resource and message (up to 5 groups, showing repeat counts like `×2`).

Click any row to jump straight to that AppHost, resource inspector, container details, or filtered structured logs. When nothing is failing, the band collapses to a single **Everything looks healthy** summary line.

## AppHost, Docker, and recent activity

Below the attention band, Overview shows:

- **Selected AppHost**: state, Aspire SDK version, PID, quick controls (**Dashboard**, **Restart**, **Stop**, or **Start**), and a proportional resource health bar linking to [Resources](/guides/resources) and error counts in [Structured logs](/guides/logs#structured-logs).
- **Docker compute**: aggregate CPU percentage and memory usage across all running containers over the last two minutes. CPU is drawn as a five-second average, so one-second noise doesn't hide its shape; the figure above the chart is the latest reading. Hover to read both charts at the same moment.
- **Busiest containers**: top 5 running containers ranked by current CPU usage (then memory), with inline sparklines. Clicking a row opens that container's [Stats tab](/guides/containers#stats).
- **Disk usage**: total and reclaimable space across images, containers, volumes, and build cache, with a **Measure disk** button before the first measurement and a refresh button afterwards. Clicking Images, Containers, or Volumes opens that page. When the build cache has reclaimable space, a **Prune** button appears beside **Build cache**; it asks for confirmation first, prunes unused build cache entries, and measures disk usage again afterwards.
- **Recent activity**: the 8 most recent Docker engine events translated into plain English (such as container starts, health transitions, and image pulls). Click an event to open the object it refers to.

## Sidebar and AppHost picker

The left sidebar stays available on every page:

- **AppHost picker**: choose which AppHost all Aspire pages show, or choose **Manage AppHosts…** to open [AppHosts](/guides/apphosts).
- **Live badges**: red pills highlight failing resources and error log counts; muted numbers show total AppHosts, visible resources, running containers, Compose projects, images, volumes, and networks.
- **Activity card**: when an operation is running (such as pulling an image or starting an AppHost), the sidebar footer displays a spinner, status message, and progress bar from any page.
- **Engine indicator**: shows whether Docker is connecting, connected (with version), or unavailable.

## Command palette

Press <kbd>Ctrl</kbd>+<kbd>K</kbd> (<kbd>Cmd</kbd>+<kbd>K</kbd> on macOS) or click **Search** in the sidebar to open the command palette.

<AppScreenshot
  name="palette-search"
  alt="Command palette open over Overview searching for cache, showing the cache Aspire resource, cache-ybrunmvh Docker container, nuget-cache volume, and lifecycle and port actions"
  caption="The command palette fuzzy-matches pages, objects, URLs, and actions in one list."
/>

The palette searches across:

- **Pages**: all 13 pages in the app.
- **AppHosts**: select an AppHost, start/stop/restart it, export telemetry for a running AppHost, or open its web dashboard.
- **Aspire resources**: open a resource in the inspector, open its web URLs in your browser, or run any enabled resource command.
- **Docker containers**: open container details, start/stop/restart/resume a container, or open a published TCP port in your browser.
- **Images, volumes, and networks**: jump directly to any object's inspector.
- **Utility actions**: switch appearance (**System**, **Light**, **Dark**), refresh Docker and Aspire, or run **Aspire Doctor**.

With an empty query, the palette puts your most recently used commands first (up to 20). Multi-word queries such as `stop cache` match across title, subtitle, and keywords, and up to 40 ranked matches display at once.

## Keyboard shortcuts

### Global shortcuts

| Action | Linux / Windows | macOS |
| --- | --- | --- |
| Open or close command palette | <kbd>Ctrl</kbd>+<kbd>K</kbd> | <kbd>Cmd</kbd>+<kbd>K</kbd> |
| Refresh Docker and Aspire | <kbd>Ctrl</kbd>+<kbd>R</kbd> | <kbd>Cmd</kbd>+<kbd>R</kbd> |
| Open Settings | <kbd>Ctrl</kbd>+<kbd>,</kbd> | <kbd>Cmd</kbd>+<kbd>,</kbd> |
| Toggle sidebar | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> | <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> or <kbd>Ctrl</kbd>+<kbd>Cmd</kbd>+<kbd>S</kbd> |
| Jump to pages 1–9 | <kbd>Ctrl</kbd>+<kbd>1</kbd> … <kbd>Ctrl</kbd>+<kbd>9</kbd> | <kbd>Cmd</kbd>+<kbd>1</kbd> … <kbd>Cmd</kbd>+<kbd>9</kbd> |

Number shortcuts map to the first nine pages in sidebar order:

1. Overview
2. AppHosts
3. Resources
4. Console
5. Structured logs
6. Traces
7. Metrics
8. Containers
9. Compose

### Contextual shortcuts

| Where | Keys | Action |
| --- | --- | --- |
| Command palette | <kbd>↑</kbd> / <kbd>↓</kbd>, <kbd>Enter</kbd>, <kbd>Esc</kbd> | Navigate results, run selected command, close palette |
| Search and filter boxes | <kbd>Esc</kbd> | Clear the active search text |
| Console search | <kbd>Enter</kbd> / <kbd>Shift</kbd>+<kbd>Enter</kbd> | Jump to next / previous match |
| Trace waterfall | <kbd>Esc</kbd> | Close span inspector, or return to the traces list |
| Resources graph (focused) | <kbd>+</kbd> or <kbd>=</kbd>, <kbd>-</kbd>, <kbd>0</kbd> | Zoom in, zoom out, fit graph to viewport |
| Container terminal input | <kbd>↑</kbd> / <kbd>↓</kbd>, <kbd>Enter</kbd> | Cycle command history, run command |
