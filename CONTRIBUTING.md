# Contributing

Thanks for helping. Bug reports, ideas and pull requests are all welcome. For anything big, open an
issue first so we can agree on the shape.

## Set up

1. Install [Rust](https://rustup.rs). The right toolchain installs itself.
2. On Linux, install the window system headers: `sudo apt install libxkbcommon-dev libwayland-dev` on
   Debian and Ubuntu, or your distribution's equivalent.
3. `cargo run -p innovate -- --demo` runs the app with made-up data. You don't need Docker or .NET.

[AGENTS.md](AGENTS.md) explains how the code is laid out, how to see your work, and the rules it
follows. It's short, and it's for people too.

The user and architecture docs live in `docs/` (`npm ci && npm run build` inside `docs/`) and publish
to [gordysc.github.io/innovate](https://gordysc.github.io/innovate/).

## Send a pull request

- Run the checks at the end of AGENTS.md.
- Title it as a [Conventional Commit](https://www.conventionalcommits.org), such as
  `fix(logs): keep the scroll position when filtering`. Pull requests are squashed, so the title
  becomes the commit.
- Add a snapshot in light and dark for anything visible.
- Greptile reviews each pull request when you open it. Answer each comment: make a fix, or say why
  you did not.
- Each Greptile review costs money. If a change does not need a review, for example a change to
  comments only, write `skip-greptile` in the title or the description when you open the pull
  request. Greptile starts the review at once, so a word that you add later does not stop it.

## Tests against real tools

Mark a test that needs Docker or an AppHost `#[ignore]`, so the usual run passes anywhere, and run it
with `cargo test --workspace -- --ignored`. It may only touch objects it creates.

## Release

Set the version in `Cargo.toml`, merge, then push a matching tag such as `v0.2.0`. The release
workflow builds and publishes the packages.
