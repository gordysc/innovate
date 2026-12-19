# Install

Innovate publishes ready-made Linux packages on [GitHub Releases](https://github.com/gordysc/innovate/releases/latest). There are no macOS or Windows packages yet, and nobody has tested Innovate on macOS or Windows—build from source to try it on those systems.

## Linux packages

Releases include Linux `x86_64` (`x64`) and `aarch64` (`arm64`) packages built on Ubuntu 22.04. They require **glibc 2.35 or newer** (Ubuntu 22.04+, Debian 12+, Fedora 36+, Arch Linux, and other recent distributions).

Download the file for your system and architecture from the latest release:

| System | Package | How to install |
| --- | --- | --- |
| Debian, Ubuntu | `.deb` | `sudo apt install ./innovate*.deb` |
| Other Linux | `.AppImage` | `chmod +x innovate*.AppImage && ./innovate*.AppImage` |
| Any Linux | `.tar.gz` | Extract the archive and run the `innovate` binary |

### Verify a download

Every release includes a `SHA256SUMS` file and a GitHub build provenance attestation for each package.

```sh
sha256sum --ignore-missing -c SHA256SUMS
gh attestation verify innovate*.deb -R gordysc/innovate
```

## Build from source (Linux, macOS, and Windows)

Innovate's code includes platform support for Linux, macOS, and Windows, but **nobody has tested it on macOS or Windows yet**. If you build it there and hit a bug, please open an issue.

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
| `make app/run` | Builds Innovate in release mode and runs it, with nothing to install |
| `make app/install` | Builds it and adds it to your app launcher for your user only |
| `make package/build` | Builds installers for this system into `dist/` |

`make` on its own lists every command.

- On Linux, `make app/install` installs the binary, icon, and `.desktop` launcher entry under `~/.local` (pass `PREFIX=/some/where` to choose another folder). `make package/build` defaults to `FORMATS=deb,tar-gz`; pass `FORMATS=deb,appimage,tar-gz` if `appimagetool` is installed.
- On macOS, `make app/install` builds `Innovate.app` and copies it to `~/Applications`, and `make package/build` defaults to `FORMATS=dmg,app-zip`. Both macOS targets are untested.
- Deleting the files that `make app/install` prints uninstalls the app.

Without `make` (such as on Windows), run:

```sh
cargo build --release --locked -p innovate
```

The binary is written to `target/release/innovate` (`target\release\innovate.exe` on Windows).

Maintainers can also trigger macOS and Windows builds on demand in GitHub Actions; see [Releases](/contributing/releases#manual-builds-for-macos-and-windows).

## Requirements for live tools

Neither Docker nor Aspire is required to launch Innovate or use [demo mode](/start/first-run#try-demo-mode). When you connect to real tools:

- **Docker**: any container engine that exposes the Docker Engine API, including Docker Engine, Docker Desktop, OrbStack, Colima, Rancher Desktop, rootless Docker, or Podman. [Compose](/guides/compose) actions also require the `docker` CLI on `PATH`.
- **Aspire**: the [.NET 11 SDK](https://dotnet.microsoft.com/download/dotnet/11.0) or newer and the [Aspire CLI](https://aspire.dev/get-started/install-cli/) (`dotnet tool install -g Aspire.Cli`). Innovate supports .NET 11 and newer only.

See [Troubleshooting](/help/troubleshooting) if Innovate cannot detect your Docker engine, .NET 11 SDK, or Aspire CLI.
