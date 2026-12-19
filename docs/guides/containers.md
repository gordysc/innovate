# Containers

The Containers page lists every Docker container on your engine, with live CPU and memory metrics, bulk actions, a Run container dialog, and a five-tab inspector.

<AppScreenshot
  name="container-details"
  alt="Containers page showing ten containers with Aspire and Compose badges, inline CPU sparklines, and the Details tab of the inspector for cache-ybrunmvh with an Open resource link back to Aspire"
  caption="Containers managed by Aspire or Compose carry ownership badges and link directly back to their Aspire resource or Compose stack."
/>

## Filtering, sorting, and bulk actions

- **Filter**: search by container name, image, ID, or owner (`aspire` or a Compose project name), and switch between **All**, **Running**, and **Stopped**. Press <kbd>Esc</kbd> to clear the search box.
- **Sort**: sort by **Name**, **Status**, **Image**, **CPU**, **Memory**, or **Created**. Names break ties so rows do not jump around while live stats update.
- **Published ports**: clicking a published TCP port chip opens `http://localhost:<port>` in your browser.
- **Row actions**: right-click any row for lifecycle actions (**Start**, **Stop**, **Restart**, **Pause**, **Resume**, **Kill**, **Remove**), **Rename…**, published port links, **Open `<resource>` in Aspire** (for Aspire containers), and **Copy ID**.
- **Bulk selection**: tick the row checkboxes (or multi-select rows) to reveal the bulk action bar for **Start**, **Stop**, and **Remove**.

## Run a new container

Click **+ Run** in the toolbar (or **Run container…** from any image on [Images](/guides/images)) to open the **Run container** dialog:

- **Image** (required): pulled automatically with live download/extract progress if not already local.
- **Name** and **Command**: optional container name (validated against Docker's naming rules) and shell-style command override (supports `'...'`, `"..."`, and `\` escapes).
- **Ports**: add any number of host-to-container TCP or UDP port mappings.
- **Environment**: add `KEY=value` pairs.
- **Mounts**: attach named `volume`, host `bind`, or `tmpfs` mounts, optionally marked read-only.
- **Network and restart policy**: choose a network and restart policy (`No`, `Unless stopped`, `Always`, or `On failure`), or check **Remove container automatically when it exits** (mutually exclusive with a restart policy).

If the container fails to start after creation, Innovate removes the newly created container and its anonymous volumes so failed runs do not leave orphan objects behind.

## Inspector tabs

Clicking a container opens the five-tab inspector on the right, with quick icon buttons in its header for lifecycle actions (**Start**, **Stop**, **Restart**, **Pause**, or **Resume** depending on state), **Rename**, and **Remove** (**Kill** is in the row context menu).

### Details

Shows an ownership banner with a one-click jump to **Open resource** (for Aspire-managed containers) or **Open Compose** (for Compose services), followed by container ID, command, start time, exit code, error, restart policy, working folder, hostname, published ports (with browser links), attached networks and IPs, and mounts.

### Logs

Streams the container's last 2,000 lines and follows new output live (up to 20,000 lines kept in memory), automatically resuming across container restarts without duplicating lines.

- **Search**: inline find bar with match count and next/previous navigation.
- **Controls**: toggle **Wrap lines** (overrides the [Settings](/guides/settings) preference for this view), toggle **Show timestamps**, toggle **Follow** (scrolling up pauses follow and shows a **Jump to end** bar), **Clear logs** (clears Innovate's in-memory view only), and **Save logs** to a `.log` or `.txt` file.

### Inspect

Displays three sections:

- **Environment**: every environment variable is masked as `••••••••` by default. Reveal individual keys with the eye icon, copy values directly, or click **Reveal all** / **Hide all**.
- **Labels**: all container labels with per-row copy buttons.
- **Raw JSON**: searchable output of `docker inspect` with line numbers and a **Copy JSON** button. Environment values stay masked until **Reveal all** is active, and **Copy JSON** copies what the viewer shows.

### Terminal

Runs shell commands inside a running container via Docker exec (`/bin/sh -c <command>`), streaming stdout and stderr with ANSI color support. Images without `/bin/sh` (such as distroless or scratch images) cannot run shell commands here.

<AppScreenshot
  name="container-terminal"
  alt="Containers page with the Terminal tab open on cache-ybrunmvh showing redis-cli ping returning PONG and a failing cat command in red, with the shell prompt input at the bottom"
  caption="The Terminal tab runs commands via Docker exec with per-container output history and Up/Down command recall."
/>

- Press <kbd>Enter</kbd> (or click the run icon) to execute a command.
- Press <kbd>↑</kbd> and <kbd>↓</kbd> to cycle through previous commands while preserving your current draft.
- Click the broom icon to clear the terminal transcript (in-memory only).
- If the container is stopped or paused, a warning callout lets you **Start** or **Resume** it right from the tab.

### Stats

Plots up to two minutes of live 1-second samples across four charts: **CPU**, **Memory** (usage vs. limit, excluding inactive file cache), **Network** (received and sent bytes/s), and **Disk** (read and written bytes/s). All but memory are drawn as five-second averages, and the figures above each chart are the latest readings. Hover to read all four at the same moment. Innovate only samples containers while a page shows their usage, so a line breaks where you were elsewhere.

<AppScreenshot
  name="container-stats"
  alt="Containers page with the Stats tab open on cache-ybrunmvh showing live line charts for CPU, Memory, Network received/sent, and Disk read/written"
  caption="Stats streams only run while you are viewing Overview, Compose, or Containers."
/>

## Destructive actions

Every destructive action on Containers asks for confirmation first (unless **Confirm destructive actions** is turned off in [Settings](/guides/settings)). When a container belongs to an Aspire AppHost, the confirmation dialog warns that killing or removing it may disrupt the running AppHost.

- **Kill**: sends `SIGKILL` immediately without letting the container save state.
- **Remove** (single container): stops the container first if running and permanently deletes everything written inside the container's writable layer. Includes an unchecked option **Also remove its anonymous volumes**.
- **Remove** (bulk): stops any selected running containers first and permanently removes all selected containers. Includes an unchecked option **Also remove their anonymous volumes**.
- **Remove stopped** (toolbar): runs `docker container prune`, permanently removing every stopped container and reporting how many were removed and how much disk space was freed.
