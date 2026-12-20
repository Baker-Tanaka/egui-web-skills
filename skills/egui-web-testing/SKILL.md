---
name: egui-web-testing
description: Test and drive an egui / eframe web app (wasm, canvas) by widget role and name instead of pixel coordinates, using egui's AccessKit tree through egui_a11y_bridge. Use when you need to click buttons, type into fields, check UI state, or take screenshots of an egui web UI, when coordinate clicks keep breaking, or when adding automated UI checks to an egui project.
---

# egui web testing by role and name

egui draws everything into one `<canvas>`, so DOM tools (Playwright selectors, accessibility snapshots) see nothing.
egui still builds an **AccessKit tree** of every widget each frame (role, name, value, state, bounds), but
eframe's web backend drops it (`accesskit_update: _, // not currently implemented`).
`egui_a11y_bridge` keeps that tree and puts it on `window.__egui_a11y`, so a test or agent can do:

```js
__egui_a11y.outline()                                  // read the screen as text
__egui_a11y.click({ role: "Button", name: "Save" })    // press by name
__egui_a11y.type({ role: "TextInput" }, "hello")       // focus, select all, type
```

Clicks go through AccessKit action requests, so egui runs its normal path (`response.clicked()` is true).
No coordinates, so layout changes, zoom, themes and window sizes do not break the test.

## 1. Add the bridge to the app (once)

```toml
# Cargo.toml of the web crate (wasm32 only is fine)
egui_a11y_bridge = { git = "https://github.com/Baker-Tanaka/egui-web-skills" }  # or a path / submodule
```

```rust
// in your eframe App::new(cc)
let on = web_sys::window()
    .and_then(|w| w.location().search().ok())
    .is_some_and(|s| s.trim_start_matches('?').split('&').any(|p| p == "a11y=1"));
if on {
    let _ = egui_a11y_bridge::web::expose(&cc.egui_ctx, "__egui_a11y");
}
```

Keep it behind a flag: building the tree costs a little every frame. Matching egui version: the crate uses `egui 0.38`.

## 2. Read the screen first

```bash
python3 tools/egui_a11y.py outline "http://127.0.0.1:8080/?a11y=1" [--cookie session=...]
```

Each line: `Role "name" value=… state @x,y wxh #id` (x, y in CSS px from the canvas top-left).
Pick queries from what you see; do not guess names.

## 3. Write steps

```json
{"steps": [
  {"wait_for": {"role": "Button", "name": "Library"}},
  {"click": {"role": "Button", "name": "Library"}},
  {"expect": {"role": "Button", "name": "Library"}, "selected": true},
  {"type": {"text": "Search"}, "text": "diffusion"},
  {"key": "Enter"},
  {"wait_for": {"text": "results"}, "timeout": 15000},
  {"shot": "after-search"}
]}
```

```bash
python3 tools/egui_a11y.py run "http://127.0.0.1:8080/?a11y=1" steps.json --out shots/
```

It stops at the first failing step and exits 1, with the reason (no match, several matches listed, disabled, ...).

### Query fields (all must match, text ignores case)

| field | matches |
|---|---|
| `role` | `Button`, `CheckBox`, `TextInput`, `MultilineTextInput`, `Tab`, `Label`, `ComboBox`, `Slider`, ... |
| `name` / `name_exact` | substring / whole accessible name (button text, label text) |
| `value` | substring of a field's current value |
| `text` | substring of name, value, hover text or **placeholder** (handy for empty text fields) |
| `id` | node id from a snapshot (stable while the widget keeps its egui `Id`) |
| `index` | pick the n-th when several match (otherwise ambiguity is an error that lists candidates) |
| `clickable` | only nodes that take clicks |

Clicking text inside a clickable card/row presses the nearest clickable ancestor.

### Commands (`__egui_a11y.act({...})`)

`click`, `focus`, `type` (`replace` default true), `key` (egui key names: `Enter`, `Escape`, `Tab`, `A`, with
`modifiers`: `command`, `ctrl`, `shift`, `alt`), `scroll_into_view`. `act` returns `{ok, frames, until}`;
wait until `frame() >= until` before reading the result (the driver does this).

## 4. When a widget is missing or nameless

- **`Unknown` role, or not clickable**: a custom widget made with `allocate_exact_size` / `interact` without
  telling AccessKit what it is. Fix the app (this also helps screen readers):
  ```rust
  let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
  response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
  ```
  For a clickable `Frame`/card, `WidgetInfo::new(egui::Role::Button)` is enough; its text comes from the labels inside.
- **Text fields that are DOM `<input>` overlays** (common for IME / mobile keyboards) are not in the tree.
  Use normal DOM selectors for them.
- **Painted-only content** (plots, graphs, canvases inside egui) has no nodes. Use `pointer_click` on the
  surrounding widget, or a real mouse event at `rect` + canvas offset.
- **Nothing at all**: the URL flag is missing, or the page reloaded and dropped the query string
  (persist the flag in `sessionStorage`).

## 5. Tips

- Start every script with `wait_for`: the bridge is ready on the first frame, but the app may still be
  showing a loading or login screen while it waits for its own API calls.
- `selected` covers buttons/tabs (egui reports it as AccessKit `toggled`); `checked` is for check boxes.
- egui merges label text into `name` for `Label` nodes; raw `TextRun` nodes are dropped.
- The tree only contains what was laid out this frame: scroll first (`scroll_into_view`) for long lists that
  are culled, and open collapsed sections before looking inside.
- Ids are `u64` hashes and are strings in JSON (JavaScript numbers lose precision above 2^53).
- Pair with screenshots for visual review: the tree tells *what* is there, a screenshot tells *how it looks*.
