//! Web glue: puts the bridge on `window[name]` so page JavaScript (Playwright, CDP, an agent's eval) can use it.
//!
//! ```js
//! const a = window.__egui_a11y;
//! a.outline();                                   // indented text of the UI
//! a.find({ role: "Button", name: "Save" });      // matching nodes (array)
//! a.click({ name_exact: "Save" });               // => { ok: true, frames: 1, until: 42 }
//! a.type({ role: "TextInput" }, "hello");
//! a.act({ action: "key", key: "Enter" });
//! a.frame() >= result.until                      // the command has been seen by the UI
//! ```

use crate::bridge::Bridge;
use egui::Context;
use js_sys::{JSON, Object, Reflect};
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;

fn to_js(json: &str) -> JsValue {
    JSON::parse(json).unwrap_or(JsValue::NULL)
}

fn result(bridge: &Bridge, r: Result<usize, String>) -> JsValue {
    let json = match r {
        Ok(frames) => {
            let until = bridge.frame() + bridge.pending() as u64 + 1;
            serde_json::json!({ "ok": true, "frames": frames, "until": until })
        }
        Err(error) => serde_json::json!({ "ok": false, "error": error }),
    };
    to_js(&json.to_string())
}

fn stringify(v: &JsValue) -> String {
    JSON::stringify(v)
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_else(|| "null".into())
}

fn set(obj: &Object, key: &str, value: &JsValue) -> Result<(), JsValue> {
    Reflect::set(obj, &JsValue::from_str(key), value).map(|_| ())
}

fn act(bridge: &Bridge, ctx: &Context, cmd_json: String) -> JsValue {
    let r = bridge.act_json(&cmd_json);
    if r.is_ok() {
        ctx.request_repaint();
    }
    result(bridge, r)
}

/// Install the bridge in `ctx` and expose it as `window[global_name]` (e.g. `"__egui_a11y"`).
pub fn expose(ctx: &Context, global_name: &str) -> Result<Bridge, JsValue> {
    let bridge = Bridge::install(ctx);
    let obj = Object::new();
    set(
        &obj,
        "version",
        &JsValue::from_str(env!("CARGO_PKG_VERSION")),
    )?;

    let b = bridge.clone();
    let f = Closure::<dyn Fn() -> JsValue>::new(move || {
        to_js(&serde_json::to_string(&b.snapshot()).unwrap_or_default())
    });
    set(&obj, "snapshot", &f.into_js_value())?;

    let b = bridge.clone();
    let f = Closure::<dyn Fn() -> JsValue>::new(move || JsValue::from_str(&b.snapshot().outline()));
    set(&obj, "outline", &f.into_js_value())?;

    let b = bridge.clone();
    let f =
        Closure::<dyn Fn(JsValue) -> JsValue>::new(move |q: JsValue| {
            match serde_json::from_str::<crate::Query>(&stringify(&q)) {
                Ok(q) => {
                    let s = b.snapshot();
                    to_js(&serde_json::to_string(&s.find_all(&q)).unwrap_or_default())
                }
                Err(e) => to_js(
                    &serde_json::json!({ "ok": false, "error": format!("bad query: {e}") })
                        .to_string(),
                ),
            }
        });
    set(&obj, "find", &f.into_js_value())?;

    let (b, c) = (bridge.clone(), ctx.clone());
    let f = Closure::<dyn Fn(JsValue) -> JsValue>::new(move |cmd: JsValue| {
        act(&b, &c, stringify(&cmd))
    });
    set(&obj, "act", &f.into_js_value())?;

    let (b, c) = (bridge.clone(), ctx.clone());
    let f = Closure::<dyn Fn(JsValue) -> JsValue>::new(move |q: JsValue| {
        act(
            &b,
            &c,
            format!(r#"{{"action":"click","target":{}}}"#, stringify(&q)),
        )
    });
    set(&obj, "click", &f.into_js_value())?;

    let (b, c) = (bridge.clone(), ctx.clone());
    let f = Closure::<dyn Fn(JsValue, JsValue) -> JsValue>::new(
        move |q: JsValue, text: JsValue| {
            let cmd = serde_json::json!({ "action": "type", "text": text.as_string().unwrap_or_default() });
            let mut cmd = cmd.to_string();
            cmd.truncate(cmd.len() - 1);
            act(&b, &c, format!(r#"{cmd},"target":{}}}"#, stringify(&q)))
        },
    );
    set(&obj, "type", &f.into_js_value())?;

    let b = bridge.clone();
    let f = Closure::<dyn Fn() -> JsValue>::new(move || JsValue::from_f64(b.frame() as f64));
    set(&obj, "frame", &f.into_js_value())?;

    let b = bridge.clone();
    let f = Closure::<dyn Fn() -> JsValue>::new(move || JsValue::from_f64(b.pending() as f64));
    set(&obj, "pending", &f.into_js_value())?;

    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    set(&window, global_name, &obj)?;
    Ok(bridge)
}
