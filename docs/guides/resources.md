# Resources and graph

The Resources page shows every resource in the selected Aspire AppHost—projects, containers, databases, executables, and parameters—either as a nested tree table or as an interactive dependency graph.

<AppScreenshot
  name="resources-inspector"
  alt="Resources page in Table mode showing Shop resources with basket-api selected and the right-side inspector displaying Inspect links, Commands, Details, URLs, and Health reports"
  caption="Table mode nests child resources under their parent and opens full details in the resizable inspector."
/>

## Filtering and hidden resources

Use the filter bar below the toolbar to narrow down resources:

- **Search**: filters by resource name, display name, type, source, state, or URL. Press <kbd>Esc</kbd> to clear.
- **State**: filter by **All states**, **Healthy**, **Issues** (failed or degraded), **Pending**, or **Idle**.
- **Type**: filter by resource kind (such as `Project`, `Container`, or `PostgresDatabase`).
- **Parameters toggle**: includes parameters, secrets and connection strings, which hold values and don't run. It's off at first, but one that still needs a value always shows. It matches **Show Aspire parameters** in [Settings](/guides/settings).
- **Hidden toggle**: includes internal Aspire plumbing such as `aspire-dashboard` and rebuilders. This toggle stays synchronized with **Show hidden Aspire resources** in [Settings](/guides/settings).

## Table view

In **Table** mode, resources with a `Parent` relationship nest under their parent row (for example, `shopdb` under `postgres`) with expand and collapse arrows. Columns adapt to the available panel width: **Name**, **State**, **Started**, **Source**, **URLs** (clickable web links), and **Actions** (start/stop, restart, open console, and **More actions**, which opens the inspector).

Right-click any row for a context menu with all resource commands, jump links to **Console**, **Structured logs**, **Traces**, **Metrics**, **View container** (for container-backed resources), and **Copy resource name**.

## Dependency graph view

Switch the toolbar toggle to **Graph** to inspect how resources depend on one another.

<AppScreenshot
  name="resources-graph"
  alt="Resources page in Graph mode showing Shop services arranged in layers with arrows connecting webfrontend to catalog-api and basket-api, and on to cache, shopdb, messaging, and postgres"
  caption="Graph mode lays out dependencies automatically and dims unrelated nodes when you hover or select a service."
/>

- **Edges**: solid arrows represent `Reference` and `WaitFor` dependencies; dashed arrows represent `Parent` relationships; warning-colored dashed arrows mark reversed cycle edges.
- **Focus highlighting**: hovering or selecting a node highlights its immediate edges and dims unrelated nodes.
- **Navigation**: drag the canvas to pan, scroll or pinch to zoom (or use <kbd>+</kbd>/<kbd>=</kbd>, <kbd>-</kbd>, and <kbd>0</kbd> when focused), or use the zoom HUD (`-`, zoom percentage button to reset to `100%`, `+`, and **Fit**) in the bottom-right corner. Clicking a node opens it in the inspector; clicking empty space closes the inspector.

## Resource inspector

Clicking any resource in either view opens the inspector pane on the right:

- **Inspect**: one-click jumps to **Console**, **Logs**, **Traces**, **Metrics**, and—when backed by Docker—**Container** (which opens that container on the [Containers](/guides/containers) page).
- **Commands**: runs Aspire resource commands such as `Start`, `Stop`, `Restart`, or custom commands like `Clear cache`.
- **Details**: full resource name, type, state, health, exit code, timestamps, source, PID, project path, and container image.
- **URLs**: clickable `http://` and `https://` links plus copy buttons for all endpoints.
- **Health reports**: every health check with status, description, and a copyable exception block when failing.
- **Relationships**: clickable outgoing (`Reference`, `WaitFor`, `Parent`) and incoming (`Referenced by`, `Child`) links.
- **Volumes and Environment**: mounted volumes and environment variables. Sensitive values redacted by Aspire or Innovate display a lock icon and **Hidden (sensitive)**.

## Destructive actions

- **Destructive resource commands**: any Aspire resource command whose name, display name, or description contains a destructive keyword (`delete`, `remove`, `destroy`, `drop`, `purge`, `reset`, `clear`, `wipe`, `kill`, `erase`, `truncate`) is styled as a danger action and asks for confirmation before running (unless **Confirm destructive actions** is turned off in [Settings](/guides/settings)).
