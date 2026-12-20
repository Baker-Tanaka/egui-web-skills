//! A plain, serializable copy of one AccessKit tree update, and queries over it.
//!
//! egui sends the whole tree every frame, so the latest update is the whole UI.
//! Node ids are `u64` hashes; they are written as strings because JavaScript numbers lose precision above 2^53.

use egui::accesskit::{self, Action, Role, Toggled, TreeUpdate};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// One widget (or container) on screen.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NodeInfo {
    /// AccessKit node id as a decimal string. Stable while the widget keeps its egui `Id`.
    pub id: String,
    /// AccessKit role, e.g. `Button`, `CheckBox`, `TextInput`, `Label`.
    pub role: String,
    /// Accessible name (the button text, the label of a field, ...). Empty when there is none.
    pub name: String,
    /// Current value of a text field, slider, combo box, ...
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Hover text or description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Hint text of an empty text field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// `[x, y, width, height]` in CSS pixels from the top-left of the egui canvas.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f64; 4]>,
    /// The widget does not accept input.
    #[serde(skip_serializing_if = "is_false")]
    pub disabled: bool,
    /// Check box / toggle state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    /// Selected (selectable labels, tabs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    /// Expanded (collapsing headers, combo boxes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded: Option<bool>,
    /// Has keyboard focus.
    #[serde(skip_serializing_if = "is_false")]
    pub focused: bool,
    /// The widget reacts to a click (AccessKit `Click` action).
    #[serde(skip_serializing_if = "is_false")]
    pub clickable: bool,
    /// Parent node id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Depth from the root (root = 0).
    pub depth: usize,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The whole UI at one frame.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Snapshot {
    /// Frame counter of the bridge when this tree was produced.
    pub frame: u64,
    /// egui zoom factor (points to CSS pixels).
    pub zoom: f32,
    /// Nodes in tree order (depth first from the root).
    pub nodes: Vec<NodeInfo>,
}

/// Which nodes to pick. Every given field must match. Text matching ignores case.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Query {
    /// Exact node id (from a snapshot).
    pub id: Option<String>,
    /// Role, e.g. `Button` (case-insensitive).
    pub role: Option<String>,
    /// Substring of the name.
    pub name: Option<String>,
    /// Whole name (after trimming).
    pub name_exact: Option<String>,
    /// Substring of the value.
    pub value: Option<String>,
    /// Substring of name, value, description or placeholder.
    pub text: Option<String>,
    /// Pick the n-th match (0-based) when several nodes match.
    pub index: Option<usize>,
    /// Only nodes that react to a click.
    pub clickable: Option<bool>,
}

/// Why a query did not give exactly one node.
#[derive(Clone, Debug, PartialEq)]
pub enum FindError {
    NotFound(String),
    Ambiguous(String),
}

impl std::fmt::Display for FindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(m) | Self::Ambiguous(m) => f.write_str(m),
        }
    }
}

/// How many candidates an ambiguity error lists.
const MAX_CANDIDATES: usize = 8;

fn role_name(role: Role) -> String {
    format!("{role:?}")
}

fn rect_of(node: &accesskit::Node, zoom: f64) -> Option<[f64; 4]> {
    node.bounds().map(|r| {
        let round = |v: f64| (v * zoom * 10.0).round() / 10.0;
        [
            round(r.x0),
            round(r.y0),
            round(r.x1 - r.x0),
            round(r.y1 - r.y0),
        ]
    })
}

/// egui puts a label's text in `value`; use it as the name so `{"name": ...}` finds plain text too.
/// Icon-font glyphs (Private Use Area) are dropped, so a button drawn as "<icon> Save" is named "Save".
fn name_of(node: &accesskit::Node) -> String {
    let label = node.label().unwrap_or_default();
    let raw = if label.trim().is_empty() && node.role() == Role::Label {
        node.value().unwrap_or_default()
    } else {
        label
    };
    without_icons(raw)
}

/// Is `c` in a Private Use Area (where icon fonts put their glyphs)?
fn is_private_use(c: char) -> bool {
    matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

fn without_icons(text: &str) -> String {
    if !text.chars().any(is_private_use) {
        return text.trim().to_owned();
    }
    let kept: String = text.chars().filter(|&c| !is_private_use(c)).collect();
    // "\u{E30C} Save" leaves a leading space; "a \u{F0001} b" keeps the single space it had
    kept.split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned()
}

fn info(
    node: &accesskit::Node,
    id: u64,
    parent: Option<u64>,
    depth: usize,
    focused: bool,
    zoom: f64,
) -> NodeInfo {
    let toggled = node.toggled().map(|t| t == Toggled::True);
    NodeInfo {
        id: id.to_string(),
        role: role_name(node.role()),
        name: name_of(node),
        value: node.value().map(str::to_owned),
        description: node.description().or(node.tooltip()).map(str::to_owned),
        placeholder: node.placeholder().map(str::to_owned),
        rect: rect_of(node, zoom),
        disabled: node.is_disabled(),
        checked: toggled,
        // egui reports the "selected" state of buttons and tabs as `toggled`
        selected: node.is_selected().or(match node.role() {
            Role::CheckBox | Role::Switch | Role::RadioButton => None,
            _ => toggled,
        }),
        expanded: node.is_expanded(),
        focused,
        clickable: node.supports_action(Action::Click),
        parent: parent.map(|p| p.to_string()),
        depth,
    }
}

impl Snapshot {
    /// Copy a full tree update. Nodes not reachable from the root are appended at the end (depth 0).
    pub fn from_update(update: &TreeUpdate, frame: u64, zoom: f32) -> Self {
        let by_id: HashMap<u64, &accesskit::Node> =
            update.nodes.iter().map(|(id, n)| (id.0, n)).collect();
        let focus = update.focus.0;
        let zoom64 = f64::from(zoom);
        let mut nodes = Vec::with_capacity(update.nodes.len());
        let mut seen = std::collections::HashSet::with_capacity(update.nodes.len());
        let root = update.tree.as_ref().map(|t| t.root.0);
        // Depth first, iterative (deep UIs must not overflow the wasm stack).
        let mut stack: Vec<(u64, Option<u64>, usize)> =
            root.into_iter().map(|r| (r, None, 0)).collect();
        while let Some((id, parent, depth)) = stack.pop() {
            let Some(node) = by_id.get(&id) else { continue };
            if !seen.insert(id) || node.role() == Role::TextRun {
                continue;
            }
            nodes.push(info(node, id, parent, depth, id == focus, zoom64));
            for child in node.children().iter().rev() {
                stack.push((child.0, Some(id), depth + 1));
            }
        }
        for (id, node) in &update.nodes {
            if seen.insert(id.0) && node.role() != Role::TextRun {
                nodes.push(info(node, id.0, None, 0, id.0 == focus, zoom64));
            }
        }
        Self { frame, zoom, nodes }
    }

    /// The node with this id.
    pub fn get(&self, id: &str) -> Option<&NodeInfo> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The node itself if it takes clicks, else its nearest ancestor that does.
    pub fn clickable_self_or_ancestor<'a>(&'a self, node: &'a NodeInfo) -> Option<&'a NodeInfo> {
        let mut cur = Some(node);
        while let Some(n) = cur {
            if n.clickable {
                return Some(n);
            }
            cur = n.parent.as_deref().and_then(|p| self.get(p));
        }
        None
    }

    /// All nodes matching the query (ignores `index`).
    pub fn find_all(&self, q: &Query) -> Vec<&NodeInfo> {
        self.nodes.iter().filter(|n| matches(n, q)).collect()
    }

    /// Exactly one node: the only match, or the `index`-th one.
    pub fn find(&self, q: &Query) -> Result<&NodeInfo, FindError> {
        let all = self.find_all(q);
        if let Some(i) = q.index {
            return all.get(i).copied().ok_or_else(|| {
                FindError::NotFound(format!(
                    "only {} node(s) match {q:?}, no index {i}",
                    all.len()
                ))
            });
        }
        match all.as_slice() {
            [] => Err(FindError::NotFound(format!("no node matches {q:?}"))),
            [one] => Ok(one),
            many => {
                let list: Vec<String> = many
                    .iter()
                    .take(MAX_CANDIDATES)
                    .map(|n| outline_line(n))
                    .collect();
                Err(FindError::Ambiguous(format!(
                    "{} nodes match {q:?}; add \"index\" or narrow it:\n{}",
                    many.len(),
                    list.join("\n")
                )))
            }
        }
    }

    /// A short indented outline for reading by people and LLMs. Unnamed containers are skipped (their children are kept).
    pub fn outline(&self) -> String {
        self.nodes
            .iter()
            .filter(|n| worth_listing(n))
            .map(|n| format!("{}{}", "  ".repeat(n.depth.min(12)), outline_line(n)))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn worth_listing(n: &NodeInfo) -> bool {
    !n.name.is_empty()
        || n.value.is_some()
        || n.clickable
        || n.focused
        || n.role == "TextInput"
        || n.role == "MultilineTextInput"
}

fn outline_line(n: &NodeInfo) -> String {
    let mut s = format!("{} {:?}", n.role, n.name);
    if let Some(v) = n.value.as_ref().filter(|v| v.trim() != n.name) {
        s.push_str(&format!(" value={v:?}"));
    }
    for (flag, on) in [("disabled", n.disabled), ("focused", n.focused)] {
        if on {
            s.push(' ');
            s.push_str(flag);
        }
    }
    for (flag, v) in [
        ("checked", n.checked),
        ("selected", n.selected),
        ("expanded", n.expanded),
    ] {
        if let Some(v) = v {
            s.push_str(&format!(" {flag}={v}"));
        }
    }
    if let Some([x, y, w, h]) = n.rect {
        s.push_str(&format!(" @{x:.0},{y:.0} {w:.0}x{h:.0}"));
    }
    s.push_str(&format!(" #{}", n.id));
    s
}

fn contains(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.to_lowercase())
}

fn matches(n: &NodeInfo, q: &Query) -> bool {
    let opt = |v: &Option<String>, needle: &str| v.as_deref().is_some_and(|h| contains(h, needle));
    q.id.as_ref().is_none_or(|id| *id == n.id)
        && q.role
            .as_ref()
            .is_none_or(|r| r.eq_ignore_ascii_case(&n.role))
        && q.name.as_ref().is_none_or(|s| contains(&n.name, s))
        && q.name_exact
            .as_ref()
            .is_none_or(|s| n.name.to_lowercase() == s.trim().to_lowercase())
        && q.value.as_ref().is_none_or(|s| opt(&n.value, s))
        && q.text.as_ref().is_none_or(|s| {
            contains(&n.name, s)
                || opt(&n.value, s)
                || opt(&n.description, s)
                || opt(&n.placeholder, s)
        })
        && q.clickable.is_none_or(|c| c == n.clickable)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use egui::accesskit::{Node, NodeId, Rect, TreeId, TreeInfo};

    /// root ─┬─ panel ─┬─ Button "保存"
    ///       │         └─ Button "保存して閉じる" (disabled)
    ///       ├─ TextInput "検索" value "rust" (focused)
    ///       └─ CheckBox "自動" checked
    #[test]
    fn icon_font_glyphs_are_dropped_from_names() {
        // Icon fonts (Phosphor, Font Awesome, ...) put their glyphs in the Private Use Area.
        // A name like "\u{E30C} 論文を探す" should read and match as "論文を探す".
        let mut button = Node::new(Role::Button);
        button.set_label("\u{E30C} 論文を探す");
        assert_eq!(name_of(&button), "論文を探す");
        let mut icon_only = Node::new(Role::Button);
        icon_only.set_label("\u{E272}");
        assert_eq!(name_of(&icon_only), "");
        let mut middle = Node::new(Role::Label);
        middle.set_value("保存 \u{F0001} して閉じる");
        assert_eq!(name_of(&middle), "保存 して閉じる");
    }

    pub(crate) fn sample() -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_children(vec![NodeId(2), NodeId(5), NodeId(6), NodeId(7)]);
        let mut panel = Node::new(Role::GenericContainer);
        panel.set_children(vec![NodeId(3), NodeId(4)]);
        let mut save = Node::new(Role::Button);
        save.set_label("保存");
        save.add_action(Action::Click);
        save.add_action(Action::Focus);
        save.set_bounds(Rect {
            x0: 10.0,
            y0: 20.0,
            x1: 60.0,
            y1: 40.0,
        });
        let mut save_close = Node::new(Role::Button);
        save_close.set_label("保存して閉じる");
        save_close.add_action(Action::Click);
        save_close.set_disabled();
        let mut search = Node::new(Role::TextInput);
        search.set_label("検索");
        search.set_value("rust");
        search.add_action(Action::Focus);
        let mut auto = Node::new(Role::CheckBox);
        auto.set_label("自動");
        auto.set_toggled(Toggled::True);
        auto.add_action(Action::Click);
        // A clickable card whose text is a Label (egui puts label text in `value`) with a TextRun inside.
        let mut card = Node::new(Role::Button);
        card.add_action(Action::Click);
        card.set_children(vec![NodeId(8)]);
        let mut title = Node::new(Role::Label);
        title.set_value("カードの題");
        title.set_children(vec![NodeId(9)]);
        let mut run = Node::new(Role::TextRun);
        run.set_value("カードの題");
        // Ids above 2^53 must survive the trip to JavaScript.
        let big = u64::MAX - 1;
        let mut orphan = Node::new(Role::Label);
        orphan.set_label("浮いた札");
        TreeUpdate {
            nodes: vec![
                (NodeId(1), root),
                (NodeId(2), panel),
                (NodeId(3), save),
                (NodeId(4), save_close),
                (NodeId(5), search),
                (NodeId(6), auto),
                (NodeId(7), card),
                (NodeId(8), title),
                (NodeId(9), run),
                (NodeId(big), orphan),
            ],
            tree: Some(TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(5),
        }
    }

    fn q(f: impl FnOnce(&mut Query)) -> Query {
        let mut q = Query::default();
        f(&mut q);
        q
    }

    #[test]
    fn the_tree_is_copied_in_order_with_parents_depths_and_flags() {
        let s = Snapshot::from_update(&sample(), 7, 1.0);
        let roles: Vec<&str> = s.nodes.iter().map(|n| n.role.as_str()).collect();
        assert_eq!(
            roles,
            [
                "Window",
                "GenericContainer",
                "Button",
                "Button",
                "TextInput",
                "CheckBox",
                "Button",
                "Label",
                "Label"
            ]
        );
        assert_eq!(s.frame, 7);
        let save = &s.nodes[2];
        assert_eq!(
            (save.name.as_str(), save.parent.as_deref(), save.depth),
            ("保存", Some("2"), 2)
        );
        assert!(save.clickable && !save.disabled);
        assert!(s.nodes[3].disabled);
        assert!(s.nodes[4].focused);
        assert_eq!(s.nodes[4].value.as_deref(), Some("rust"));
        assert_eq!(s.nodes[5].checked, Some(true));
        // a label's text is its name; TextRuns (duplicates of the label) are left out
        assert_eq!(
            (s.nodes[7].name.as_str(), s.nodes[7].parent.as_deref()),
            ("カードの題", Some("7"))
        );
        assert!(s.nodes.iter().all(|n| n.role != "TextRun"));
        // unreachable node is kept at the end
        assert_eq!(s.nodes[8].id, (u64::MAX - 1).to_string());
    }

    #[test]
    fn a_toggled_button_or_tab_reads_as_selected() {
        let mut tab = Node::new(Role::Tab);
        tab.set_toggled(Toggled::True);
        let mut root = Node::new(Role::Window);
        root.set_children(vec![NodeId(2)]);
        let u = TreeUpdate {
            nodes: vec![(NodeId(1), root), (NodeId(2), tab)],
            tree: Some(TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(1),
        };
        let s = Snapshot::from_update(&u, 0, 1.0);
        assert_eq!(
            (s.nodes[1].selected, s.nodes[1].checked),
            (Some(true), Some(true))
        );
        // a check box stays a check box
        let s = Snapshot::from_update(&sample(), 0, 1.0);
        assert_eq!(s.nodes[5].selected, None);
    }

    #[test]
    fn rects_are_in_css_pixels_and_ids_are_strings_in_json() {
        let s = Snapshot::from_update(&sample(), 0, 1.5);
        assert_eq!(s.nodes[2].rect, Some([15.0, 30.0, 75.0, 30.0]));
        let json = serde_json::to_string(&s).unwrap();
        assert!(
            json.contains(&format!("\"id\":\"{}\"", u64::MAX - 1)),
            "{json}"
        );
        // unset flags are left out to keep the payload small
        assert!(!json.contains("\"disabled\":false"));
    }

    #[test]
    fn queries_match_role_and_text_ignoring_case() {
        let s = Snapshot::from_update(&sample(), 0, 1.0);
        assert_eq!(s.find_all(&q(|q| q.role = Some("button".into()))).len(), 3);
        assert_eq!(
            s.find(&q(|q| q.name_exact = Some("保存".into())))
                .unwrap()
                .id,
            "3"
        );
        assert_eq!(
            s.find(&q(|q| q.value = Some("RUST".into()))).unwrap().id,
            "5"
        );
        assert_eq!(s.find(&q(|q| q.text = Some("rus".into()))).unwrap().id, "5");
        assert_eq!(
            s.find(&q(|q| q.id = Some("6".into()))).unwrap().name,
            "自動"
        );
        assert_eq!(
            s.find(&q(|q| {
                q.name = Some("保存".into());
                q.index = Some(1)
            }))
            .unwrap()
            .id,
            "4"
        );
    }

    #[test]
    fn ambiguous_and_missing_queries_explain_themselves() {
        let s = Snapshot::from_update(&sample(), 0, 1.0);
        match s.find(&q(|q| q.name = Some("保存".into()))) {
            Err(FindError::Ambiguous(m)) => {
                assert!(m.contains("2 nodes") && m.contains("保存して閉じる"), "{m}")
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            s.find(&q(|q| q.name = Some("ない".into()))),
            Err(FindError::NotFound(_))
        ));
        assert!(matches!(
            s.find(&q(|q| {
                q.role = Some("CheckBox".into());
                q.index = Some(3)
            })),
            Err(FindError::NotFound(_))
        ));
    }

    #[test]
    fn unknown_query_fields_are_rejected() {
        assert!(serde_json::from_str::<Query>(r#"{"label":"保存"}"#).is_err());
        assert!(serde_json::from_str::<Query>(r#"{"name":"保存","role":"Button"}"#).is_ok());
    }

    #[test]
    fn the_outline_skips_unnamed_containers_and_shows_state() {
        let out = Snapshot::from_update(&sample(), 0, 1.0).outline();
        assert!(!out.contains("GenericContainer"), "{out}");
        assert!(out.contains("    Button \"保存\" @10,20 50x20 #3"), "{out}");
        assert!(
            out.contains("Button \"保存して閉じる\" disabled #4"),
            "{out}"
        );
        assert!(
            out.contains("TextInput \"検索\" value=\"rust\" focused #5"),
            "{out}"
        );
        assert!(out.contains("CheckBox \"自動\" checked=true #6"), "{out}");
    }
}
