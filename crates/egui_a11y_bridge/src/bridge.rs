//! The egui plugin: keeps the latest AccessKit tree and feeds queued command steps into the input.

use crate::command::{Command, Step, plan};
use crate::snapshot::Snapshot;
use egui::accesskit::TreeUpdate;
use egui::{Context, FullOutput, RawInput};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

/// Most steps waiting at once (a caller looping on `act` cannot grow memory without bound).
pub const MAX_PENDING_STEPS: usize = 256;

#[derive(Default)]
struct Shared {
    latest: Option<TreeUpdate>,
    zoom: f32,
    frame: u64,
    queue: VecDeque<Step>,
}

/// Handle to the bridge. Cheap to clone; all clones see the same state.
#[derive(Clone, Default)]
pub struct Bridge {
    shared: Arc<Mutex<Shared>>,
}

struct BridgePlugin {
    shared: Arc<Mutex<Shared>>,
}

fn lock(m: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl egui::Plugin for BridgePlugin {
    fn debug_name(&self) -> &'static str {
        "egui_a11y_bridge"
    }

    fn input_hook(&mut self, _ctx: &Context, input: &mut RawInput) {
        if let Some(step) = lock(&self.shared).queue.pop_front() {
            input.events.extend(step);
        }
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut FullOutput) {
        let mut s = lock(&self.shared);
        s.frame += 1;
        s.zoom = ctx.zoom_factor();
        if let Some(update) = &output.platform_output.accesskit_update {
            s.latest = Some(update.clone());
        }
        // Keep frames coming until every queued step has been delivered (and one more frame to show its effect).
        if !s.queue.is_empty() {
            ctx.request_repaint();
        }
    }
}

impl Bridge {
    /// Turn on AccessKit in `ctx` and register the plugin. Call once, e.g. in your app's `new`.
    pub fn install(ctx: &Context) -> Self {
        ctx.enable_accesskit();
        let bridge = Self::default();
        ctx.add_plugin(BridgePlugin {
            shared: Arc::clone(&bridge.shared),
        });
        ctx.request_repaint();
        bridge
    }

    /// The UI as of the last finished frame (empty before the first frame).
    pub fn snapshot(&self) -> Snapshot {
        let s = lock(&self.shared);
        s.latest.as_ref().map_or_else(Snapshot::default, |u| {
            Snapshot::from_update(u, s.frame, s.zoom)
        })
    }

    /// Frames finished so far. Wait for it to grow by `pending() + 1` after `act` before reading the result.
    pub fn frame(&self) -> u64 {
        lock(&self.shared).frame
    }

    /// Steps not yet delivered.
    pub fn pending(&self) -> usize {
        lock(&self.shared).queue.len()
    }

    /// Queue a command against the current tree. Returns how many frames it needs.
    /// The caller must make egui run (`ctx.request_repaint()`); the web glue does this for you.
    pub fn act(&self, cmd: &Command) -> Result<usize, String> {
        let steps = plan(cmd, &self.snapshot())?;
        let mut s = lock(&self.shared);
        if s.queue.len() + steps.len() > MAX_PENDING_STEPS {
            return Err(format!(
                "too many pending steps ({}); wait for the UI to catch up",
                s.queue.len()
            ));
        }
        let n = steps.len();
        s.queue.extend(steps);
        Ok(n)
    }

    /// `act` from JSON (see [`Command`]).
    pub fn act_json(&self, json: &str) -> Result<usize, String> {
        let cmd: Command = serde_json::from_str(json).map_err(|e| format!("bad command: {e}"))?;
        self.act(&cmd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::Query;

    /// A tiny app: a counter button, a disabled button, a check box and a text field.
    struct App {
        clicks: u32,
        on: bool,
        text: String,
    }

    impl App {
        fn ui(&mut self, root: &mut egui::Ui) {
            egui::CentralPanel::default().show(root, |ui| {
                if ui.button("数える").clicked() {
                    self.clicks += 1;
                }
                ui.add_enabled(false, egui::Button::new("押せない"));
                ui.checkbox(&mut self.on, "自動");
                ui.add(egui::TextEdit::singleline(&mut self.text).hint_text("検索語"));
            });
        }
    }

    fn input() -> RawInput {
        RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 300.0),
            )),
            ..RawInput::default()
        }
    }

    fn frames(ctx: &Context, app: &mut App, n: usize) {
        for _ in 0..n {
            let mut out = ctx.run_ui(input(), |ui| app.ui(ui));
            out.textures_delta.clear();
        }
    }

    fn setup() -> (Context, Bridge, App) {
        let ctx = Context::default();
        let bridge = Bridge::install(&ctx);
        let mut app = App {
            clicks: 0,
            on: false,
            text: "古い".into(),
        };
        frames(&ctx, &mut app, 2);
        (ctx, bridge, app)
    }

    #[test]
    fn a_real_egui_frame_shows_up_in_the_snapshot() {
        let (_ctx, bridge, _app) = setup();
        let s = bridge.snapshot();
        assert_eq!(s.frame, 2);
        let button = s
            .find(&Query {
                role: Some("Button".into()),
                name: Some("数える".into()),
                ..Query::default()
            })
            .unwrap();
        assert!(button.clickable && button.rect.is_some(), "{button:?}");
        let off = s
            .find(&Query {
                name: Some("押せない".into()),
                ..Query::default()
            })
            .unwrap();
        assert!(off.disabled);
        let field = s
            .find(&Query {
                role: Some("TextInput".into()),
                ..Query::default()
            })
            .unwrap();
        assert_eq!(field.value.as_deref(), Some("古い"));
    }

    #[test]
    fn click_check_and_type_change_the_app_state() {
        let (ctx, bridge, mut app) = setup();
        assert_eq!(
            bridge.act_json(r#"{"action":"click","target":{"name":"数える"}}"#),
            Ok(1)
        );
        frames(&ctx, &mut app, 1);
        assert_eq!(app.clicks, 1);

        bridge
            .act_json(r#"{"action":"click","target":{"role":"CheckBox"}}"#)
            .unwrap();
        frames(&ctx, &mut app, 1);
        assert!(app.on);

        let n = bridge
            .act_json(r#"{"action":"type","target":{"role":"TextInput"},"text":"新しい"}"#)
            .unwrap();
        frames(&ctx, &mut app, n + 1);
        assert_eq!(app.text, "新しい");
        assert_eq!(bridge.pending(), 0);
        let field = bridge.snapshot();
        let field = field
            .find(&Query {
                role: Some("TextInput".into()),
                ..Query::default()
            })
            .unwrap();
        assert!(field.focused);
    }

    #[test]
    fn refused_commands_queue_nothing() {
        let (_ctx, bridge, _app) = setup();
        assert!(
            bridge
                .act_json(r#"{"action":"click","target":{"name":"押せない"}}"#)
                .unwrap_err()
                .contains("disabled")
        );
        assert!(
            bridge
                .act_json("not json")
                .unwrap_err()
                .starts_with("bad command")
        );
        assert_eq!(bridge.pending(), 0);
    }

    #[test]
    fn the_queue_is_bounded() {
        let (_ctx, bridge, _app) = setup();
        let click = r#"{"action":"click","target":{"name":"数える"}}"#;
        for _ in 0..MAX_PENDING_STEPS {
            bridge.act_json(click).unwrap();
        }
        assert!(bridge.act_json(click).unwrap_err().contains("too many"));
    }
}
