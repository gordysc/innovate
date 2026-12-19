# Working on Innovate

Innovate is a native desktop app for .NET Aspire and Docker, in Rust, drawn with
[Rune](https://github.com/anomalyco/rune). This guide is for anyone changing it, human or not.

## Layout

| Crate | Holds | Depends on |
| --- | --- | --- |
| `innovate-core` | Types, and the `Command`/`Event` contract in `message.rs`. No IO. | nothing of ours |
| `innovate-docker` | The Docker Engine backend (bollard) | core |
| `innovate-aspire` | The Aspire backend: CLI, dashboard telemetry API, metrics database | core |
| `innovate` | The app: state, pages, widgets, launch | all |

The UI sends `Command`s and forgets them. Backends answer with `Event`s through an `EventSink`.
The UI never does IO, and a backend never touches the UI.

## The app crate

- `app.rs`: `App` is all the state. `App::apply` takes events. Every handler that changes state
  ends with `s.changed()`, which re-syncs the page and starts or stops backend streams.
- `pages/`: one module each, with `State`, `view`, `sync` and (optionally) `watches`. See
  `pages/mod.rs` for the contract and `pages/containers.rs` for the pattern to follow.
- `ui/widgets.rs`: shared pieces. Look here before building one. `ui/dialogs.rs` has `Confirm`,
  which every destructive action goes through with `App::ask`, and shared dialogs such as telemetry
  export. `ui/chart.rs` draws every line chart.
- `theme.rs`: colours by meaning. Never write a colour literal in a page. `Tone` maps every kind of
  status to one set of colours, and a status always has words beside its colour.
- `demo.rs`: a made-up machine that every page must look right with. `demo/engine.rs` answers its
  commands, so a new command needs an answer there. `launch.rs` lists `SCENES`. Add one for each
  state worth seeing.

Operations: `app.start(key, "Stopping cache", |op| DockerCommand::Stop { op, id })`. The key marks
its row busy (`app.busy(key)`), and a failure shows as a toast without more work.

## See your work

```sh
cargo run -p innovate -- --demo                       # the app, with made-up data
cargo run -p innovate -- --snap out.png --scene containers --theme dark --size 1280x800 --settle
cargo run -p innovate -- --tree tree.json --scene containers  # the element tree as JSON
cargo run -p innovate                                 # the real thing
```

The [Makefile](Makefile) wraps these and more; `make` lists them.

Look at a snapshot of every page you change, in light and dark, at 1280x800 and 860x520.

## Rune, briefly

Pinned to one revision; its source is under `~/.cargo/git/checkouts/rune-*/`. Useful reading:
`crates/rune-kit/examples/{shell,table}.rs`, `examples/kit-gallery/src/stories/` and the doc
comments. Surprises: items don't shrink unless told to, so a scrolling or truncating child needs
`.min_h(0.0)` or `.min_w(0.0)`; text stays on one line without `.wrap()`; sibling elements that
come and go need a `.key()`; menus and dialogs push themselves onto `ui.layer`.

## Rules

- Only .NET 11 and newer. Never target, roll forward to, or mention older versions.
- Tokens, API keys and connection strings never reach a log, an error message or a fixture.
- Nothing destructive without `App::ask`. Tests and manual checks touch only Docker objects they
  made themselves; never prune on a developer's machine.
- No `unwrap` or `expect` outside tests. Errors say what went wrong and what to do about it.
- Comments say why, when the code can't. Delete code instead of commenting it out.
- UI text is sentence case, plain and short. Buttons name what they do.

## Before you push

`make check/all`, which runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Commits and PR titles are Conventional Commits, such as `feat(images): add pull dialog`.
