# Demo mode and snapshots

Every page in Innovate must look right with deterministic demo data. Rune's headless mode lets you render any registered scene to a PNG or inspect its layout tree as text from the command line.

## Demo data and scenes

- `crates/innovate/src/demo.rs` builds a complete simulated `App` (`demo::app(Backend::Null)`) containing Aspire AppHosts, resources, console output, structured logs, traces, metrics, Docker containers, Compose projects, images, volumes, networks, disk usage, and engine events.
- `crates/innovate/src/demo/engine.rs` answers the demo window's commands by changing that state. Give it an answer for each new command, or the operation never finishes in the demo.
- `crates/innovate/src/launch.rs` exports `SCENES`: a list of `(name, setup_fn)` pairs for every state worth checking—empty states, loading states, inspectors, modals, errors, and populated views.

Whenever you add a new page, dialog, or notable visual state, add a scene to `SCENES` in `launch.rs`.

## Taking snapshots

Rune's headless flags (`--snap`, `--tree`, `--scene`, `--list-scenes`, `--help`) are built into debug builds, and can be enabled in release builds with `--features tooling`.

List every registered scene name:

```sh
cargo run -p innovate -- --list-scenes
```

Render any scene to a PNG file (or use `make app/snap SCENE=containers THEME=light SIZE=860x520`):

```sh
cargo run -p innovate -- \
  --snap out.png \
  --scene containers \
  --theme dark \
  --size 1280x800 \
  --scale 2 \
  --settle
```

Write the rendered element tree as JSON without saving an image:

```sh
cargo run -p innovate -- --tree tree.json --scene containers
```

Before opening a pull request that changes anything visible, inspect snapshots of every changed page in **four combinations**:

- Dark theme at `1280x800`
- Light theme at `1280x800`
- Dark theme at `860x520` (the app's minimum window size)
- Light theme at `860x520`

Include a light and dark snapshot in your pull request description for visible UI changes.

## Regenerating documentation screenshots

The script `docs/scripts/screenshots.sh` captures every scene used in this documentation site in both light and dark themes at `1280x800` with `--scale 2` and encodes them as WebP files in `docs/public/screenshots/`.

```sh
# Build the debug binary and retake every screenshot
make docs/screenshots

# Or call the script directly with an already-built binary
./docs/scripts/screenshots.sh ./target/debug/innovate
```

The script requires `cwebp`, ImageMagick (`magick`), or `ffmpeg`. Keep the total size of `docs/public/screenshots/` under roughly 6 MB, and inspect every updated image before committing.
