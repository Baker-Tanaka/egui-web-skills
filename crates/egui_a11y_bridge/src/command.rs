//! Commands from a test or an agent, turned into egui input events.
//!
//! A command becomes a list of steps; the bridge feeds one step per frame so that, for example,
//! a text field has focus before the text arrives.

use crate::snapshot::{NodeInfo, Query, Snapshot};
use egui::accesskit::{self, Action, ActionRequest, NodeId, TreeId};
use egui::{Event, Key, Modifiers};
use serde::Deserialize;

/// What to do. JSON: `{"action": "click", "target": {"role": "Button", "name": "Save"}}`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// AccessKit `Click` (egui treats it as a primary click).
    Click { target: Query },
    /// Give keyboard focus.
    Focus { target: Query },
    /// Focus a text field and type. `replace` selects all first (default true).
    Type {
        target: Query,
        text: String,
        #[serde(default = "yes")]
        replace: bool,
    },
    /// Press and release a key on whatever has focus, e.g. `{"key": "Enter"}` or `{"key": "A", "modifiers": ["command"]}`.
    Key {
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    /// Scroll the nearest scroll area so the widget is visible.
    ScrollIntoView { target: Query },
}

fn yes() -> bool {
    true
}

/// Events for one frame.
pub type Step = Vec<Event>;

/// Longest text one `type` command may send (keeps a runaway caller from freezing the UI).
pub const MAX_TEXT_CHARS: usize = 10_000;

fn request(node: &NodeInfo, action: Action) -> Result<Event, String> {
    let id: u64 = node
        .id
        .parse()
        .map_err(|_| format!("bad node id {:?}", node.id))?;
    Ok(Event::AccessKitActionRequest(ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: NodeId(id),
        data: None,
    }))
}

fn usable<'a>(s: &'a Snapshot, q: &Query) -> Result<&'a NodeInfo, String> {
    let node = s.find(q).map_err(|e| e.to_string())?;
    if node.disabled {
        return Err(format!("{} {:?} is disabled", node.role, node.name));
    }
    Ok(node)
}

fn modifiers(names: &[String]) -> Result<Modifiers, String> {
    names.iter().try_fold(Modifiers::NONE, |m, name| {
        let add = match name.to_ascii_lowercase().as_str() {
            "command" | "cmd" => Modifiers::COMMAND,
            "ctrl" | "control" => Modifiers::CTRL,
            "shift" => Modifiers::SHIFT,
            "alt" | "option" => Modifiers::ALT,
            "mac_cmd" | "meta" => Modifiers::MAC_CMD,
            other => {
                return Err(format!(
                    "unknown modifier {other:?} (use command, ctrl, shift, alt, mac_cmd)"
                ));
            }
        };
        Ok(m | add)
    })
}

fn key_press(key: Key, modifiers: Modifiers) -> Step {
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .collect()
}

/// Turn a command into per-frame steps against the current tree.
pub fn plan(cmd: &Command, s: &Snapshot) -> Result<Vec<Step>, String> {
    match cmd {
        Command::Click { target } => {
            let found = usable(s, target)?;
            // Text inside a clickable card or row: press the card.
            let node = s.clickable_self_or_ancestor(found).ok_or_else(|| {
                format!(
                    "{} {:?} does not take clicks (nor does any parent)",
                    found.role, found.name
                )
            })?;
            if node.disabled {
                return Err(format!("{} {:?} is disabled", node.role, node.name));
            }
            Ok(vec![vec![request(node, Action::Click)?]])
        }
        Command::Focus { target } => Ok(vec![vec![request(usable(s, target)?, Action::Focus)?]]),
        Command::ScrollIntoView { target } => {
            let node = s.find(target).map_err(|e| e.to_string())?;
            Ok(vec![vec![request(node, Action::ScrollIntoView)?]])
        }
        Command::Type {
            target,
            text,
            replace,
        } => {
            if text.chars().count() > MAX_TEXT_CHARS {
                return Err(format!("text is longer than {MAX_TEXT_CHARS} characters"));
            }
            let node = usable(s, target)?;
            if !node.role.ends_with("Input") {
                return Err(format!("{} {:?} is not a text field", node.role, node.name));
            }
            let mut steps = vec![vec![request(node, Action::Focus)?]];
            if *replace {
                steps.push(key_press(Key::A, Modifiers::COMMAND));
            }
            steps.push(vec![Event::Text(text.clone())]);
            Ok(steps)
        }
        Command::Key {
            key,
            modifiers: names,
        } => {
            let k = Key::from_name(key).ok_or_else(|| {
                format!("unknown key {key:?} (egui names, e.g. Enter, Escape, Tab, A)")
            })?;
            Ok(vec![key_press(k, modifiers(names)?)])
        }
    }
}

/// The AccessKit action a step asks for, if any (for logs and tests).
pub fn action_of(event: &Event) -> Option<(accesskit::Action, u64)> {
    match event {
        Event::AccessKitActionRequest(r) => Some((r.action, r.target_node.0)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::tests::sample;

    fn snap() -> Snapshot {
        Snapshot::from_update(&sample(), 0, 1.0)
    }

    fn cmd(json: &str) -> Command {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn click_targets_the_one_matching_node() {
        let steps = plan(
            &cmd(r#"{"action":"click","target":{"name_exact":"保存"}}"#),
            &snap(),
        )
        .unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(action_of(&steps[0][0]), Some((Action::Click, 3)));
    }

    #[test]
    fn clicking_text_presses_the_nearest_clickable_ancestor() {
        let steps = plan(
            &cmd(r#"{"action":"click","target":{"name":"カードの題"}}"#),
            &snap(),
        )
        .unwrap();
        assert_eq!(action_of(&steps[0][0]), Some((Action::Click, 7)));
    }

    #[test]
    fn disabled_unclickable_and_ambiguous_targets_are_refused() {
        let s = snap();
        let err = plan(&cmd(r#"{"action":"click","target":{"name":"閉じる"}}"#), &s).unwrap_err();
        assert!(err.contains("disabled"), "{err}");
        let err = plan(
            &cmd(r#"{"action":"click","target":{"role":"TextInput"}}"#),
            &s,
        )
        .unwrap_err();
        assert!(err.contains("does not take clicks"), "{err}");
        let err = plan(&cmd(r#"{"action":"click","target":{"name":"保存"}}"#), &s).unwrap_err();
        assert!(err.contains("2 nodes"), "{err}");
    }

    #[test]
    fn type_focuses_then_selects_all_then_sends_text_on_separate_frames() {
        let steps = plan(
            &cmd(r#"{"action":"type","target":{"role":"TextInput"},"text":"egui"}"#),
            &snap(),
        )
        .unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(action_of(&steps[0][0]), Some((Action::Focus, 5)));
        assert!(
            matches!(steps[1][0], Event::Key { key: Key::A, pressed: true, modifiers, .. } if modifiers.command)
        );
        assert!(matches!(steps[1][1], Event::Key { pressed: false, .. }));
        assert_eq!(steps[2], vec![Event::Text("egui".into())]);
        let append = plan(
            &cmd(r#"{"action":"type","target":{"role":"TextInput"},"text":"x","replace":false}"#),
            &snap(),
        )
        .unwrap();
        assert_eq!(append.len(), 2);
    }

    #[test]
    fn type_works_on_password_and_other_input_fields() {
        for role in [
            "PasswordInput",
            "SearchInput",
            "EmailInput",
            "MultilineTextInput",
        ] {
            let node = NodeInfo {
                id: "9".into(),
                role: role.into(),
                name: String::new(),
                value: None,
                description: None,
                placeholder: None,
                rect: None,
                disabled: false,
                checked: None,
                selected: None,
                expanded: None,
                focused: false,
                clickable: false,
                parent: None,
                depth: 0,
            };
            let s = Snapshot {
                frame: 0,
                zoom: 1.0,
                nodes: vec![node],
            };
            let c = cmd(r#"{"action":"type","target":{"id":"9"},"text":"x"}"#);
            assert!(plan(&c, &s).is_ok(), "{role}");
        }
    }

    #[test]
    fn type_refuses_non_text_fields_and_huge_text() {
        let err = plan(
            &cmd(r#"{"action":"type","target":{"name":"自動"},"text":"x"}"#),
            &snap(),
        )
        .unwrap_err();
        assert!(err.contains("not a text field"), "{err}");
        let long = "a".repeat(MAX_TEXT_CHARS + 1);
        let c = Command::Type {
            target: Query {
                role: Some("TextInput".into()),
                ..Query::default()
            },
            text: long,
            replace: true,
        };
        assert!(plan(&c, &snap()).unwrap_err().contains("longer"));
    }

    #[test]
    fn keys_and_modifiers_use_egui_names() {
        let steps = plan(&cmd(r#"{"action":"key","key":"Enter"}"#), &snap()).unwrap();
        assert!(matches!(
            steps[0][0],
            Event::Key {
                key: Key::Enter,
                pressed: true,
                ..
            }
        ));
        let steps = plan(
            &cmd(r#"{"action":"key","key":"Z","modifiers":["command","shift"]}"#),
            &snap(),
        )
        .unwrap();
        assert!(
            matches!(steps[0][0], Event::Key { modifiers, .. } if modifiers.command && modifiers.shift)
        );
        assert!(
            plan(&cmd(r#"{"action":"key","key":"NoSuchKey"}"#), &snap())
                .unwrap_err()
                .contains("unknown key")
        );
        assert!(
            plan(
                &cmd(r#"{"action":"key","key":"A","modifiers":["hyper"]}"#),
                &snap()
            )
            .unwrap_err()
            .contains("unknown modifier")
        );
    }

    #[test]
    fn unknown_actions_and_fields_do_not_parse() {
        assert!(serde_json::from_str::<Command>(r#"{"action":"drag","target":{}}"#).is_err());
        assert!(
            serde_json::from_str::<Command>(r#"{"action":"click","target":{},"force":true}"#)
                .is_err()
        );
    }
}
