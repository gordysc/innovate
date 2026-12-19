# Contributing

Thanks for helping. Bug reports, ideas and pull requests are all welcome. For anything big, open an
issue first so we can agree on the shape.

## Set up

1. Install [Rust](https://rustup.rs). The right toolchain installs itself.
2. On Linux, install the window system headers: `sudo apt install libxkbcommon-dev libwayland-dev` on
   Debian and Ubuntu, or your distribution's equivalent.
3. `make app/demo` runs the app with made-up data. You don't need Docker or .NET.

`make` lists everyday commands, and `make check/help` shows one section. Each prints the command it
runs, so you can also run that yourself.

[AGENTS.md](AGENTS.md) explains how the code is laid out, how to see your work, and the rules it
follows. It's short, and it's for people too.

The user and architecture docs live in `docs/` (`make docs/dev` to work on them) and publish to [gordysc.github.io/innovate](https://gordysc.github.io/innovate/).

## Send a pull request

- Run `make check/all` (and `make docs/build` if you changed `docs/`).
- Title it as a [Conventional Commit](https://www.conventionalcommits.org), such as
  `fix(logs): keep the scroll position when filtering`. Pull requests are squashed, so the title
  becomes the commit.
- Add a snapshot in light and dark for anything visible.
- Greptile does not review a pull request when you open it, because each review costs money. If a
  change needs a review, ask the owner to start one. Answer each comment that Greptile makes: make
  a fix, or say why you did not.

## Tests against real tools

Mark a test that needs Docker or an AppHost `#[ignore]`, so the usual run passes anywhere, and run it
with `make check/live`. It may only touch objects it creates.

## Release

Set the version in `Cargo.toml`, merge, then push a matching tag such as `v0.2.0`. The release
workflow builds and publishes Linux (`x86_64` and `arm64`) packages. See
[docs/contributing/releases.md](docs/contributing/releases.md) for details, including the manual
`macos_and_windows` option.
