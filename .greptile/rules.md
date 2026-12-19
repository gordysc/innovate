The repository's own rules are in AGENTS.md. Flag anything that breaks them, above all:

- Tokens, API keys, registry credentials or sensitive environment values reaching a log, an error, a
  toast or a fixture.
- A destructive Docker or Aspire action that doesn't go through `App::ask`.
- A `DockerCommand` or `AspireCommand` that carries an `Op` but can return without exactly one
  `Event::OpFinished`.
- IO, blocking calls or sleeps on the UI thread, and work in a page's `sync` or `view` that grows with
  the data when nothing changed.
- Streams or tasks that outlive the watch, selection or connection that started them.
- `unwrap`, `expect` or slicing that can panic on real data outside tests.
- Colour as the only sign of a state, and colour literals outside `theme.rs`.

Formatting and lint are checked by CI, so leave them out.
