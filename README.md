<div align="center">

<img src="assets/icon.svg" width="96" height="96" alt="">

# Innovate

**Your Aspire apps and everything Docker, in one native window.**

[![CI](https://github.com/gordysc/innovate/actions/workflows/ci.yml/badge.svg)](https://github.com/gordysc/innovate/actions/workflows/ci.yml)
[![Docs](https://github.com/gordysc/innovate/actions/workflows/docs.yml/badge.svg)](https://gordysc.github.io/innovate/)
[![Release](https://img.shields.io/github/v/release/gordysc/innovate)](https://github.com/gordysc/innovate/releases/latest)
[![MIT license](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

</div>

Innovate puts the [Aspire](https://aspire.dev) dashboard and a full Docker manager side by side, so
you can follow a failing request from its trace, to its logs, to the container it died in. It's a
small native app for Linux, macOS and Windows, written in Rust and drawn on the GPU with
[Rune](https://github.com/anomalyco/rune). There's no browser inside it, no account and no telemetry.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/public/screenshots/overview-dark.webp">
  <img src="docs/public/screenshots/overview-light.webp" alt="Innovate's Overview: problems first, then the running Aspire app, and Docker's CPU, memory and disk use">
</picture>

| Follow a request | See how it fits together |
| --- | --- |
| ![A trace's waterfall with one span open](docs/public/screenshots/trace-waterfall-dark.webp) | ![Aspire resources as a graph](docs/public/screenshots/resources-graph-dark.webp) |

## What it does

**Aspire**

- Find, start, stop and restart AppHosts, make new ones, and add integrations.
- See resources as a table or a graph, with health, URLs, environment and commands.
- Read console logs, structured logs, traces and metrics, live.

**Docker**

- Run, stop, inspect and remove containers, with live CPU, memory, network and disk charts, logs,
  and a shell.
- Pull, tag and prune images, and look inside their layers.
- Manage volumes, networks and Compose projects.

**Both at once**

- Jump between an Aspire resource and the container behind it.
- <kbd>Ctrl</kbd>/<kbd>⌘</kbd> <kbd>K</kbd> goes anywhere and does anything.
- An overview that starts with what needs attention.

## Install

Get the latest build from [Releases](https://github.com/gordysc/innovate/releases/latest).

| System | File | Notes |
| --- | --- | --- |
| Debian, Ubuntu | `.deb` | `sudo apt install ./innovate*.deb` |
| Other Linux | `.AppImage` | Make it executable and run it. A `.tar.gz` is there too. |

There are no ready-made macOS or Windows packages yet. The app is written for both, so
[build it](#build-it) there.

`SHA256SUMS` has the checksums, and `gh attestation verify <file> -R gordysc/innovate` proves a file
was built here.

### What it needs

- **Docker**: any engine with the Docker API, including Docker Desktop, OrbStack, Colima, Rancher
  Desktop and Podman.
- **Aspire**: the [.NET 11 SDK](https://dotnet.microsoft.com/download) and the
  [Aspire CLI](https://aspire.dev/get-started/install-cli/). AppHosts must target .NET 11.

Either one works without the other.

## Try it without Docker or .NET

```sh
innovate --demo
```

## Build it

```sh
git clone https://github.com/gordysc/innovate
cd innovate
make app/run       # build it and run it, with nothing to install
make app/install   # or add it to your app launcher, without an installer
```

`make` on its own lists everything else. No `make`? `cargo run --release -p innovate` works anywhere.

You need [Rust](https://rustup.rs). On Linux you also need the `libxkbcommon` and `libwayland`
development packages. [CONTRIBUTING.md](CONTRIBUTING.md) has the rest.

## How it works

```mermaid
flowchart LR
  ui[Innovate window] -- commands --> docker[innovate-docker]
  ui -- commands --> aspire[innovate-aspire]
  docker -- events --> ui
  aspire -- events --> ui
  docker <--> engine[(Docker Engine API)]
  aspire <--> cli[Aspire CLI]
  aspire <--> dash[AppHost dashboard]
```

The window never waits on anything: it sends commands and draws whatever the backends last reported.
Resources and console output come from the Aspire CLI. Logs and traces come from the dashboard that
each AppHost already runs, and metrics from the database it keeps.

Read the [documentation](https://gordysc.github.io/innovate/) for full guides, architecture notes,
and troubleshooting.

## License

[MIT](LICENSE). Bundled fonts and icons are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
Innovate isn't affiliated with Docker, Inc. or Microsoft.
