# Compose

The Compose page groups Docker Compose containers into one card per project, showing per-service health, published ports, aggregate CPU and memory usage, and project-wide lifecycle controls.

<AppScreenshot
  name="compose"
  alt="Compose page showing the blog project card with 2 of 3 running, working directory, total CPU and memory, Up/Stop/Restart/Down buttons, and rows for backup, db, and web services"
  caption="Compose projects are derived automatically from Docker container labels and controlled through the docker compose CLI."
/>

## Project cards and services

Innovate detects Compose projects automatically from container labels (`com.docker.compose.project`, `com.docker.compose.service`, `com.docker.compose.project.working_dir`, and `com.docker.compose.project.config_files`).

Each project card shows:

- **Status summary**: how many services are running out of the total, highlighted red if any service is unhealthy.
- **Metadata**: working folder and combined CPU percentage and memory usage across the project's running containers.
- **Service table**: each service's Compose service name (and container name when different), status, published ports (clicking a TCP port opens `http://localhost:<port>` in your browser), CPU, and memory. Clicking any service row opens that container's Details tab on the [Containers](/guides/containers) page.

Use the search bar to filter by project name, working folder, service name, container name, or image. Press <kbd>Esc</kbd> to clear.

## Project actions

Buttons at the top right of each card invoke `docker compose -p <project>` against the same Docker endpoint Innovate is connected to:

- **Up**: runs `docker compose up -d` using the project's config files and working directory. If Docker did not report the project's config files, **Up** is disabled with an inline explanation.
- **Stop**: runs `docker compose stop`.
- **Restart**: runs `docker compose restart`.
- **Down**: runs `docker compose down`.

`Stop`, `Restart`, and `Down` still work even if the original Compose files are no longer on disk, because Innovate omits `-f` and `--project-directory` when those files are missing.

## Destructive actions

- **Down**: stops and removes every container in the Compose project along with the default networks created for that project. Named volumes stay intact. Innovate names the number of containers that will be removed and asks for confirmation first (unless **Confirm destructive actions** is turned off in [Settings](/guides/settings)).
