# egui-web-skills

Tools and [Agent Skills](https://docs.claude.com/en/docs/agents-and-tools/agent-skills) for building
[egui](https://github.com/emilk/egui) / eframe **web** apps with coding agents.

egui renders into a single `<canvas>`, so browser automation and AI agents can only guess pixel coordinates.
This repository closes that gap.

| Path | What |
|---|---|
| `crates/egui_a11y_bridge` | egui plugin that keeps egui's AccessKit tree and exposes it on `window.__egui_a11y` (wasm). Find widgets by role and name, click, focus, type, press keys. Also usable in native tests. |
| `tools/egui_a11y.py` | Standard-library-only driver: launches headless Edge/Chrome, prints the widget outline, runs JSON step files, takes screenshots. |
| `skills/egui-web-testing` | Agent skill: how to wire the bridge in, read the screen, write steps, and fix widgets that show up as `Unknown`. |

## Quick start

```rust
// eframe App::new(cc), behind a flag such as ?a11y=1
egui_a11y_bridge::web::expose(&cc.egui_ctx, "__egui_a11y").ok();
```

```bash
python3 tools/egui_a11y.py outline "http://127.0.0.1:8080/?a11y=1"
python3 tools/egui_a11y.py run "http://127.0.0.1:8080/?a11y=1" steps.json --out shots/
```

```json
{"steps": [
  {"click": {"role": "Button", "name": "Settings"}},
  {"type": {"text": "Search"}, "text": "egui"},
  {"expect": {"role": "CheckBox", "name": "Dark mode"}, "checked": true}
]}
```

To use the skill with Claude Code, copy or symlink `skills/egui-web-testing` into your project's `.claude/skills/`.

## Status

- egui / eframe 0.38. eframe's web backend does not forward AccessKit updates to the browser yet; this bridge
  reads them from egui directly through `egui::Plugin::output_hook`, and injects actions in `input_hook`.
- Names: icon-font glyphs (Unicode Private Use Area, e.g. Phosphor or Font Awesome) are left out, so a
  button drawn as "<icon> Save" is found by `{"name_exact": "Save"}`.
- Commands: click, focus, type, key, scroll into view. Drag, hover and multi-touch are not covered (use real
  pointer events at the node's `rect`).

## Development

```bash
cargo test                                   # includes end-to-end tests on a real egui Context
cargo clippy --all-targets -- -D warnings
cargo clippy --target wasm32-unknown-unknown -- -D warnings
```

License: MIT
