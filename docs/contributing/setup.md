# Set up

You can build, test, and iterate on Innovate's UI without installing Docker or .NET.

## Prerequisites

1. **Rust**: install via [rustup](https://rustup.rs). `rust-toolchain.toml` selects the stable channel with `rustfmt` and `clippy` (workspace minimum Rust 1.95, Edition 2024).
2. **Linux system headers**: on Debian and Ubuntu, install:

   ```sh
   sudo apt install libxkbcommon-dev libwayland-dev
   ```

   Use your distribution's equivalent development packages elsewhere.
3. **Optional tools for live integration work**:
   - A Docker-compatible engine for `innovate-docker` integration tests.
   - The [.NET 11 SDK](https://dotnet.microsoft.com/download/dotnet/11.0) and Aspire CLI (`dotnet tool install -g Aspire.Cli`) for `innovate-aspire` live AppHost tests.
   - Node 24+ if you are editing the VitePress site in `docs/`.

## Clone and run

```sh
git clone https://github.com/gordysc/innovate.git
cd innovate
make app/demo
```

To run against your real local Docker engine and Aspire tools:

```sh
make app/run   # a release build
make app/dev   # a debug build with logs: quicker to rebuild, slower to run
```

Run `make` to list every command, or `make app/help` for one section. The [Makefile](https://github.com/gordysc/innovate/blob/main/Makefile) prints each command as it runs it, so without `make` you can run the same ones yourself.

Note that `Cargo.toml` sets `opt-level = 1` for dependencies in dev builds so Rune's renderer stays fast while workspace crates recompile quickly.

## Code conventions

- **No `unwrap` or `expect` outside tests.** Return plain errors that explain what went wrong and what to do next.
- **No `unsafe` code** (`unsafe_code = "forbid"`).
- **Only .NET 11 and newer.** Never target, roll forward to, or mention older .NET versions.
- **Never log or commit secrets.** Tokens, API keys, passwords, and connection strings must not appear in logs, error messages, or test fixtures.
- **No color literals in pages.** Use `theme.rs` tokens and `Tone`.
- **Confirm destructive actions.** Route destructive actions through `App::ask` with `ui::dialogs::Confirm`.
- **Plain, short, sentence-case UI text.** Buttons name what they do (`Remove`, `Stop`, `Pull`), not generic verbs like `OK`.
- **Conventional Commits.** PRs are squashed, so PR titles become commit messages (for example, `feat(images): add pull dialog` or `fix(logs): keep the scroll position when filtering`).

## Documentation site

The site in `docs/` uses VitePress:

```sh
make docs/dev     # local preview
make docs/build   # production build (fails on dead links)
```

To regenerate screenshots from the app's demo scenes, see [Demo mode and snapshots](/contributing/demo-and-snapshots#regenerating-documentation-screenshots).
