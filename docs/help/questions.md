# Questions

## Does Innovate replace Docker Desktop?

No. Innovate is a desktop client, not a virtual machine or container engine. It talks to whatever Docker-compatible engine you already run: Docker Engine on Linux, Docker Desktop, OrbStack, Colima, Rancher Desktop, or Podman.

## Does Innovate replace the Aspire web dashboard?

Innovate shows the same resources, console logs, structured logs, distributed traces, and metrics in a native window alongside your Docker objects. Each running AppHost still runs its own Aspire dashboard in the background, and Innovate includes a **Dashboard** button on [Overview](/guides/overview) and [AppHosts](/guides/apphosts) whenever you want to open the web dashboard in your browser.

## Why does Innovate require .NET 11 or newer?

Innovate targets the Aspire CLI and dashboard capabilities shipped with .NET 11 and newer. When you scaffold a project with **New project**, Innovate retargets generated project files, file-based `apphost.cs` files, and `global.json` to `net11.0`.

## Can I use Innovate with only Docker or only Aspire?

Yes. Every Docker page works without .NET or Aspire installed, and every Aspire page works without Docker unless your AppHost starts container resources.

## Does Innovate use Electron or an embedded web view?

No. Innovate is compiled to native machine code in Rust and renders its interface directly on the GPU using [Rune](https://github.com/anomalyco/rune).

## Does Innovate send telemetry or require an account?

No. Innovate collects no analytics, phones home to no service, and requires no login. It also passes `DOTNET_CLI_TELEMETRY_OPTOUT=1` to child `dotnet` and `aspire` processes. See [Security and privacy](/architecture/security) for details.

## Do my AppHosts stop when I close Innovate?

No. `aspire start` launches each AppHost in its own detached background process. Closing Innovate terminates in-flight CLI watchers (`aspire ps --follow`, `aspire describe --follow`, `aspire logs --follow`) and any in-progress build, while leaving already-running AppHosts and Docker containers running.

## Are macOS and Windows supported?

The code supports Linux, macOS, and Windows, including platform-specific Docker endpoints, configuration directories, and window chrome. Ready-made release packages are currently built for Linux (`x86_64` and `aarch64`); on macOS and Windows, [build from source](/start/install#build-from-source-macos-windows-and-linux).

## Can I disable confirmation dialogs?

Yes. Turn off **Confirm destructive actions** in [Settings](/guides/settings) to skip confirmation dialogs for single and bulk removals, container kills, Compose `Down`, network prune, and destructive Aspire resource commands. The **Prune…** dialogs on [Images](/guides/images) and [Volumes](/guides/volumes-and-networks) always open so you can choose which scope to prune before confirming.
