# Add a page

Follow this step-by-step pattern when adding a new page to Innovate. Use `crates/innovate/src/pages/containers/mod.rs` and `crates/innovate/src/pages/mod.rs` as live references.

## 1. Extend the core contract (if needed)

If the page needs new data or backend operations:

1. Add domain types to `crates/innovate-core/src/` (no IO).
2. Add new `DockerCommand` / `AspireCommand` and `Event` variants in `crates/innovate-core/src/message.rs`.
3. Implement the command handlers and event emitters in `innovate-docker` or `innovate-aspire`. Every user-initiated command carrying an `Op` must emit exactly one `Event::OpFinished`.

## 2. Add state to `App` and `Route`

In `crates/innovate/src/app.rs`:

1. Add a variant to `Route`, include it in `Route::ALL`, and return its sentence-case title from `Route::title`.
2. Store any new backend data on `Docker` or `Aspire`, and handle the new `Event` variants in `App::apply`.
3. If the page needs on-demand streams, add a field to `Watches` and diff it in `App::reconcile`.

## 3. Create the page module

Add `crates/innovate/src/pages/<name>.rs` (or `<name>/mod.rs` for larger pages) with the standard four-part shape:

```rust
use crate::app::{App, Route, Watches};
use crate::ui::{PageView, Ui, widgets};

#[derive(Default)]
pub struct State {
    // Search inputs, selected row, sort state, open dialog flags...
}

pub fn sync(app: &mut App) {
    // Recompute filtered/sorted indices and clear stale selections.
}

pub fn watches(app: &App, want: &mut Watches) {
    // Optional: request streams needed only while this page is visible.
}

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let body = widgets::empty(k, &crate::icons::OVERVIEW, "Nothing yet", "Data shows here.", None);
    PageView::new(Route::MyPage.title(), body)
}
```

Follow these rules inside the module:

- End every event handler that mutates state with `app.changed()`.
- Check `crates/innovate/src/ui/widgets.rs` before building custom controls.
- Use `theme.rs` tokens and `Tone`; never hardcode color values.
- Put `.min_h(0.0)` / `.min_w(0.0)` on scrollable or truncating flex children, `.wrap()` on multi-line text, and `.key(...)` on conditional siblings.
- Route destructive actions through `App::ask(Confirm::new(...))`.
- Adapt columns and layout to `ui.room(app, inspector_open)` so the page stays usable down to `860x520`.

## 4. Wire the page into the shell

1. Register the module and `State` field in `crates/innovate/src/pages/mod.rs` (`Pages`, `view`, `sync`, `watches`, and `finished` if the page handles its own operation completion).
2. Add a sidebar row in `crates/innovate/src/ui/mod.rs` (`sidebar`).
3. Add entries for the new page's objects and actions in `crates/innovate/src/ui/palette.rs` (`entries` and `execute`).

## 5. Add demo data, scenes, and tests

1. Populate realistic demo data in `crates/innovate/src/demo.rs`.
2. Add scenes (default, inspector, dialogs, empty/loading/unavailable states) to `SCENES` in `crates/innovate/src/launch.rs`.
3. Add unit tests for filtering, sorting, validation, and command dispatch, plus snapshot checks in light and dark at `1280x800` and `860x520`.
