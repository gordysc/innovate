# What Innovate is

Innovate is a native desktop app that puts the .NET Aspire dashboard and a Docker manager in one window. You can start an AppHost, follow a failing request from its distributed trace to its structured logs, and inspect the Docker container behind that service without switching tools.

Innovate is written in Rust and rendered on the GPU with [Rune](https://github.com/anomalyco/rune). It does not embed a browser, requires no sign-in, and collects no telemetry.

## What you can do with it

**Aspire**

- Discover, start, stop, restart, and create .NET 11 AppHosts, add hosting integrations, and export telemetry to a `.zip` archive from [AppHosts](/guides/apphosts).
- Inspect running services in a nested table or an interactive dependency graph on [Resources](/guides/resources).
- Read live stdout and stderr in [Console](/guides/logs#console-output) and filter OpenTelemetry records in [Structured logs](/guides/logs#structured-logs).
- Open request waterfalls in [Traces](/guides/traces) and chart counters, gauges, and histograms in [Metrics](/guides/metrics).

**Docker**

- Run, stop, pause, rename, inspect, and remove [Containers](/guides/containers), with live CPU, memory, network, and disk charts, logs, and a shell.
- Manage [Compose](/guides/compose) stacks with per-service status and resource totals.
- Pull, tag, inspect layers of, and prune [Images](/guides/images).
- Create, inspect, and prune [Volumes and networks](/guides/volumes-and-networks), attach or detach containers from networks, and prune the Docker build cache from [Overview](/guides/overview).

**Together**

- Jump directly from an Aspire container resource to its Docker container, or from a container back to its Aspire resource.
- Start on [Overview](/guides/overview) to see failed AppHosts, degraded resources, unhealthy containers, and recent error logs first.
- Press <kbd>Ctrl</kbd>+<kbd>K</kbd> (<kbd>Cmd</kbd>+<kbd>K</kbd> on macOS) to search pages, AppHosts, resources, containers, images, volumes, networks, and actions.

## Works with one tool or both

Docker and Aspire are independent inside Innovate. If you only use Docker, every Docker page works without .NET or Aspire installed. If you only run .NET 11 Aspire projects that do not need containers, the Aspire pages work without a Docker daemon.

## Next steps

- [Install Innovate](/start/install) on Linux, or build from source on macOS or Windows.
- Try every screen without Docker or .NET in [First run and demo mode](/start/first-run).
- Read [Architecture](/architecture/overview) to see how the app is built.
