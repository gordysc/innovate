# Testing

Innovate separates fast offline unit and headless UI tests (which run everywhere in CI) from live integration tests that talk to a real Docker daemon or Aspire AppHost.

## Standard checks before pushing

Run all three checks locally before opening or updating a pull request:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI (`.github/workflows/ci.yml`) runs these checks on `ubuntu-latest` with `--locked` on every push to `main` and every pull request, unless only `docs/` and Markdown files changed. `THIRD_PARTY_NOTICES.md` still runs them, because the app compiles it in.

If you changed files in `docs/`, also run:

```sh
cd docs
npm ci
npm run build
```

VitePress fails the build on any dead internal link or anchor.

## Unit and headless UI tests

Because `App` takes a `Backend` enum (`Backend::Channel` or `Backend::Null`), tests in `crates/innovate/` can:

- Drive `App::apply`, `App::navigate`, `App::start`, and page `sync` functions directly and assert exact outgoing `Command`s on a channel.
- Instantiate a headless Rune runtime (`rune::App::new(launch::spec()).headless_runtime((1280.0, 800.0), ...)`), simulate pointer clicks and key presses, and assert state transitions.
- Render every scene in `SCENES` across light/dark themes and sizes (see `crates/innovate/tests/scenes.rs`).
- Verify WCAG AA text contrast across surfaces (`crates/innovate/src/theme.rs`).

## Live integration tests (`#[ignore]`)

Tests that talk to a real Docker Engine or a real .NET 11 Aspire AppHost are marked `#[ignore]` so `cargo test --workspace` always passes without external services:

- `crates/innovate-docker/tests/integration.rs`
- `crates/innovate-aspire/tests/live_apphost.rs`

Run ignored tests explicitly when you have those tools running:

```sh
cargo test --workspace -- --ignored
```

**Strict isolation rule:** live tests and manual verification may only touch Docker containers, images, volumes, networks, or AppHosts that they created themselves. Never run prune commands or remove unrelated objects on a developer's machine.
