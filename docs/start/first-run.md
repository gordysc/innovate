# First run and demo mode

When you launch Innovate, it connects to your local Docker engine and checks for the .NET 11 SDK and Aspire CLI in the background. The window opens immediately and updates as each backend reports in.

## What happens on first launch

- **Docker connects automatically.** Innovate checks `DOCKER_HOST`, your active Docker context, and standard socket or named-pipe paths for Docker Engine, Docker Desktop, OrbStack, Colima, Rancher Desktop, rootless Docker, and Podman. See [The Docker backend](/architecture/docker-backend#connecting-to-an-engine) for the exact search order.
- **Aspire detects tools and running AppHosts.** Innovate looks for `dotnet` with a .NET 11+ SDK and the `aspire` CLI, then runs `aspire ps` to list any running AppHosts. If an AppHost is already running and none is selected yet, Innovate selects it automatically.
- **Neither tool is ready yet.** If Docker is unavailable and no AppHosts are configured, [Overview](/guides/overview) shows a welcome screen with setup cards for Docker Engine and Aspire, plus a link to [Settings](/guides/settings) to run environment checks.

To add an existing AppHost project that is not running yet, open [AppHosts](/guides/apphosts) and choose **Open folder…**, or click **New project** to scaffold a .NET 11 starter AppHost.

## Where settings live

Innovate saves preferences, the last window size, and remembered AppHost paths (up to 50) as JSON in your platform's configuration directory:

| Platform | Settings file |
| --- | --- |
| Linux | `$XDG_CONFIG_HOME/innovate/settings.json` (defaults to `~/.config/innovate/settings.json`) |
| macOS | `~/Library/Application Support/Innovate/settings.json` |
| Windows | `%APPDATA%\Innovate\settings.json` |

Settings are written to a temporary file first and atomically renamed into place. Unknown or missing fields are ignored, so settings survive upgrades and downgrades.

## Try demo mode

You can explore every page with built-in sample data—no Docker daemon, .NET SDK, or Aspire CLI required:

```sh
innovate --demo
```

Or from a source checkout:

```sh
cargo run -p innovate -- --demo
```

Demo mode loads a simulated machine with a running `Shop` AppHost, a stopped `Billing` AppHost, a failed `lab` AppHost, healthy and unhealthy resources, structured logs, distributed traces, metrics, Compose services, containers, images, volumes, and networks. Starting, stopping, creating and removing things works on that simulated machine, and charts keep moving. Nothing in demo mode touches your real Docker daemon, real files, or saved `settings.json`.

## Next steps

- Learn the layout and shortcuts in [Overview and command palette](/guides/overview).
- Start or discover your first project in [AppHosts](/guides/apphosts).
- Manage running containers in [Containers](/guides/containers).
