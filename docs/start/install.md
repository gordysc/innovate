# Install

Innovate publishes ready-made Linux packages on [GitHub Releases](https://github.com/gordysc/innovate/releases/latest). macOS and Windows packages are not published yet; build from source on those platforms.

## Linux packages

Download the package for your distribution and architecture (`x86_64` or `aarch64`) from the latest release:

| System | Package | How to install |
| --- | --- | --- |
| Debian, Ubuntu | `.deb` | `sudo apt install ./innovate*.deb` |
| Other Linux | `.AppImage` | `chmod +x innovate*.AppImage && ./innovate*.AppImage` |
| Any Linux | `.tar.gz` | Extract the archive and run the `innovate` binary |

### Verify a download

Every release includes a `SHA256SUMS` file and a GitHub build provenance attestation.

```sh
sha256sum --ignore-missing -c SHA256SUMS
gh attestation verify innovate*.deb -R gordysc/innovate
```

## Build from source (macOS, Windows, and Linux)

Innovate is written for Linux, macOS, and Windows. To build it yourself:

1. Install [Rust](https://rustup.rs). The workspace requires Rust 1.95 or newer; `rust-toolchain.toml` installs the stable toolchain automatically.
2. On Linux, install the Wayland and keyboard headers:

   ```sh
   sudo apt install libxkbcommon-dev libwayland-dev
   ```

   Use your distribution's equivalent development packages outside Debian and Ubuntu.
3. Clone the repository:

   ```sh
   git clone https://github.com/gordysc/innovate.git
   cd innovate
   ```

Then pick what you want:

| Command | What it does |
| --- | --- |
| `make app/run` | Builds Innovate and runs it, with nothing to install |
| `make app/install` | Builds it and adds it to your app launcher, for you alone |
| `make package/build` | Builds installers for your system into `dist/` |

`make` on its own lists every command.

On Linux, `make app/install` puts the app, its icon and its launcher entry under `~/.local`; add `PREFIX=/some/where` to choose another place. On macOS it puts `Innovate.app` in `~/Applications`. It prints what it installed, and deleting those files uninstalls it.

Without `make`, as on most Windows machines, run `cargo build --release -p innovate`. The app is then at `target/release/innovate` (`target\release\innovate.exe` on Windows).

## Requirements for live tools

Neither Docker nor Aspire is required to launch Innovate or use [demo mode](/start/first-run#try-demo-mode). When you connect to real tools:

- **Docker**: any container engine that exposes the Docker Engine API, including Docker Engine, Docker Desktop, OrbStack, Colima, Rancher Desktop, rootless Docker, or Podman. [Compose](/guides/compose) actions also require the `docker` CLI on `PATH`.
- **Aspire**: the [.NET 11 SDK](https://dotnet.microsoft.com/download/dotnet/11.0) or newer and the [Aspire CLI](https://aspire.dev/get-started/install-cli/) (`dotnet tool install -g Aspire.Cli`). Innovate supports .NET 11 and newer only.

See [Troubleshooting](/help/troubleshooting) if Innovate cannot detect your Docker engine, .NET 11 SDK, or Aspire CLI.
