//! The Pane split tree (pure data: no Iced, no DB).
//!
//! A tree is a Pane (a Terminal, or empty) or a split: an axis (`along` or
//! `across`, relative to the Dock, see ADR 0005) over 2..=4 weighted children.
//! At most `MAX_PANES` Panes in total, empty ones included.
//!
//! Layout of this module, so parallel work doesn't collide:
//! - types and shape rules live at the top;
//! - JSON (the stored shape) lives in the `JSON` section;
//! - add new operations as separate `impl PaneTree` blocks under their own
//!   `// --- <operation> ---` banner, and their tests in a `#[cfg(test)] mod`
//!   per operation at the bottom (e.g. `mod remove_tests`).
use serde::{Deserialize, Serialize};

use super::TerminalId;

/// Most Panes one tree may hold, empty ones included.
pub const MAX_PANES: usize = 4;
/// A split has between these many children.
pub const MIN_CHILDREN: usize = 2;
pub const MAX_CHILDREN: usize = 4;

/// Direction a split lays its children out, relative to the Dock (ADR 0005):
/// `Along` runs the way the Dock's long edge runs, `Across` runs the other way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitAxis {
    Along,
    Across,
}

/// One node: a Pane or a split.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneNode {
    /// A Pane holding a Terminal, or empty (`None`).
    Pane(Option<TerminalId>),
    Split { axis: SplitAxis, children: Vec<Child> },
}

/// A split's child with its relative size (only ratios matter).
#[derive(Debug, Clone, PartialEq)]
pub struct Child {
    pub weight: f32,
    pub node: PaneNode,
}

/// The whole tree. Wrapper so operations hang off one type.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneTree {
    pub root: PaneNode,
}

/// Why a tree could not be read from JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneTreeError {
    /// Not JSON, or not the agreed shape.
    Malformed(String),
    /// A split with fewer than 2 or more than 4 children.
    ChildCount(usize),
    /// More than `MAX_PANES` Panes in total.
    TooManyPanes(usize),
}

impl std::fmt::Display for PaneTreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(e) => write!(f, "malformed pane tree: {e}"),
            Self::ChildCount(n) => write!(f, "split has {n} children, expected 2-4"),
            Self::TooManyPanes(n) => write!(f, "{n} panes, at most {MAX_PANES}"),
        }
    }
}

impl std::error::Error for PaneTreeError {}

impl PaneNode {
    /// An empty Pane.
    pub fn empty() -> Self {
        Self::Pane(None)
    }

    /// A Pane holding `id`.
    pub fn filled(id: TerminalId) -> Self {
        Self::Pane(Some(id))
    }

    fn collect_panes(&self, out: &mut Vec<Option<TerminalId>>) {
        match self {
            Self::Pane(t) => out.push(*t),
            Self::Split { children, .. } => {
                for c in children {
                    c.node.collect_panes(out);
                }
            }
        }
    }

    fn count_panes(&self) -> usize {
        match self {
            Self::Pane(_) => 1,
            Self::Split { children, .. } => children.iter().map(|c| c.node.count_panes()).sum(),
        }
    }
}

impl PaneTree {
    /// A tree of one empty Pane.
    pub fn single_empty() -> Self {
        Self { root: PaneNode::empty() }
    }

    /// Every Pane's Terminal in reading order (depth-first, children in order);
    /// `None` is an empty Pane. The index here is the Pane's position in tree order.
    pub fn panes(&self) -> Vec<Option<TerminalId>> {
        let mut v = Vec::new();
        self.root.collect_panes(&mut v);
        v
    }

    /// Number of Panes, empty ones included.
    pub fn pane_count(&self) -> usize {
        self.root.count_panes()
    }
}

// --- JSON ---
//
// {"pane": "<key>"} | {"pane": null}
// {"split": "along"|"across", "children": [{"weight": f32, "node": <node>}, ..]}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum NodeJson {
    Split(SplitJson),
    Pane(PaneJson),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SplitJson {
    split: SplitAxis,
    children: Vec<ChildJson>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PaneJson {
    // `deserialize_with` makes the key required (null is fine, absent is not).
    #[serde(deserialize_with = "Option::deserialize")]
    pane: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChildJson {
    weight: f32,
    node: NodeJson,
}

impl PaneTree {
    /// The stored JSON. `key_of` maps a live `TerminalId` to its stable key;
    /// a Terminal with no key is stored as an empty Pane.
    pub fn to_json(&self, key_of: impl Fn(TerminalId) -> Option<String>) -> String {
        let json = node_to_json(&self.root, &key_of);
        serde_json::to_string(&json).expect("pane tree JSON serialises")
    }

    /// Read a stored tree. `id_of` maps a key to a live `TerminalId`; an unknown
    /// key becomes an empty Pane. Rejects bad JSON, splits with fewer than 2 or
    /// more than 4 children, and trees over `MAX_PANES` Panes. Weights are kept
    /// as stored (repairing them is `normalize`'s job).
    pub fn from_json(
        s: &str,
        id_of: impl Fn(&str) -> Option<TerminalId>,
    ) -> Result<Self, PaneTreeError> {
        let json: NodeJson =
            serde_json::from_str(s).map_err(|e| PaneTreeError::Malformed(e.to_string()))?;
        let root = node_from_json(json, &id_of)?;
        let n = root.count_panes();
        if n > MAX_PANES {
            return Err(PaneTreeError::TooManyPanes(n));
        }
        Ok(Self { root })
    }
}

fn node_to_json(n: &PaneNode, key_of: &impl Fn(TerminalId) -> Option<String>) -> NodeJson {
    match n {
        PaneNode::Pane(t) => NodeJson::Pane(PaneJson { pane: t.and_then(key_of) }),
        PaneNode::Split { axis, children } => NodeJson::Split(SplitJson {
            split: *axis,
            children: children
                .iter()
                .map(|c| ChildJson { weight: c.weight, node: node_to_json(&c.node, key_of) })
                .collect(),
        }),
    }
}

fn node_from_json(
    j: NodeJson,
    id_of: &impl Fn(&str) -> Option<TerminalId>,
) -> Result<PaneNode, PaneTreeError> {
    match j {
        NodeJson::Pane(PaneJson { pane }) => Ok(PaneNode::Pane(pane.and_then(|k| id_of(&k)))),
        NodeJson::Split(SplitJson { split, children }) => {
            if !(MIN_CHILDREN..=MAX_CHILDREN).contains(&children.len()) {
                return Err(PaneTreeError::ChildCount(children.len()));
            }
            let children = children
                .into_iter()
                .map(|c| Ok(Child { weight: c.weight, node: node_from_json(c.node, id_of)? }))
                .collect::<Result<Vec<_>, PaneTreeError>>()?;
            Ok(PaneNode::Split { axis: split, children })
        }
    }
}

// --- convert (old Single / Columns / Grid layouts) ---

/// What an old stored panel becomes under the Pane tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Converted {
    pub tree: PaneTree,
    /// Focused Pane as a position in tree order.
    pub focused: usize,
    /// Terminals that sat in hidden slots (past the layout), in slot order.
    /// They go on their own.
    pub unshown: Vec<TerminalId>,
}

impl PaneTree {
    /// Convert an old panel (layout, slot array, divider weights, focused slot).
    ///
    /// Dock-independent: axes are `Along` / `Across`, so a Grid is the same
    /// tree on every Dock (on a side Dock it shows as a sideways 2x2).
    /// - Single: one Pane.
    /// - Columns: an along-split of 2 keeping the first two column weights.
    /// - Grid: an across-split of 2 (row weights), each child an along-split
    ///   of 2 copying the column weights.
    ///
    /// Empty in-layout slots become empty Panes; Terminals in hidden slots are
    /// returned in `unshown`. Weights are copied as stored (`normalize` repairs
    /// bad ones). Slots fill row by row, which is also the tree's reading
    /// order, so the focused slot index is the focused position.
    pub fn from_layout(
        layout: super::panel::Layout,
        panes: &super::panel::Panes,
        splits: &super::panel::Splits,
        focused_slot: usize,
    ) -> Converted {
        use super::panel::Layout;
        let pane = |slot: usize| PaneNode::Pane(panes[slot]);
        let along = |weights: [f32; 2], nodes: [PaneNode; 2]| {
            let [a, b] = nodes;
            PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![
                    Child { weight: weights[0], node: a },
                    Child { weight: weights[1], node: b },
                ],
            }
        };
        let cols = [splits.cols[0], splits.cols[1]];
        let root = match layout {
            Layout::Single => pane(0),
            Layout::Columns => along(cols, [pane(0), pane(1)]),
            Layout::Grid => PaneNode::Split {
                axis: SplitAxis::Across,
                children: vec![
                    Child { weight: splits.rows[0], node: along(cols, [pane(0), pane(1)]) },
                    Child { weight: splits.rows[1], node: along(cols, [pane(2), pane(3)]) },
                ],
            },
        };
        Converted {
            tree: PaneTree { root },
            focused: focused_slot.min(layout.slots() - 1),
            unshown: panes[layout.slots()..].iter().flatten().copied().collect(),
        }
    }
}

#[cfg(test)]
mod json_tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn key_of(id: TerminalId) -> Option<String> {
        Some(format!("k{}", id.0))
    }
    fn id_of(k: &str) -> Option<TerminalId> {
        k.strip_prefix('k')?.parse().ok().map(TerminalId)
    }
    fn child(weight: f32, node: PaneNode) -> Child {
        Child { weight, node }
    }
    fn mixed() -> PaneTree {
        PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![
                    child(0.3, PaneNode::filled(t(1))),
                    child(
                        0.7,
                        PaneNode::Split {
                            axis: SplitAxis::Across,
                            children: vec![
                                child(1.5, PaneNode::empty()),
                                child(0.25, PaneNode::filled(t(2))),
                            ],
                        },
                    ),
                ],
            },
        }
    }

    #[test]
    fn a_mixed_tree_round_trips_unchanged() {
        let tree = mixed();
        let back = PaneTree::from_json(&tree.to_json(key_of), id_of).unwrap();
        assert_eq!(back, tree);
    }

    #[test]
    fn single_panes_round_trip() {
        for tree in [PaneTree::single_empty(), PaneTree { root: PaneNode::filled(t(7)) }] {
            assert_eq!(PaneTree::from_json(&tree.to_json(key_of), id_of).unwrap(), tree);
        }
    }

    #[test]
    fn it_writes_the_agreed_shape() {
        let v: serde_json::Value = serde_json::from_str(&mixed().to_json(key_of)).unwrap();
        let expected = serde_json::json!({
            "split": "along",
            "children": [
                {"weight": 0.3, "node": {"pane": "k1"}},
                {"weight": 0.7, "node": {"split": "across", "children": [
                    {"weight": 1.5, "node": {"pane": null}},
                    {"weight": 0.25, "node": {"pane": "k2"}},
                ]}},
            ],
        });
        // f32 weights print as their shortest form, so compare the non-0.3/0.7 parts exactly.
        assert_eq!(v["split"], expected["split"]);
        assert_eq!(v["children"][0]["node"], expected["children"][0]["node"]);
        assert_eq!(v["children"][1]["node"], expected["children"][1]["node"]);
    }

    #[test]
    fn it_reads_the_agreed_shape() {
        let s = r#"{"split":"across","children":[{"weight":1.0,"node":{"pane":"k4"}},{"weight":2.0,"node":{"pane":null}}]}"#;
        let tree = PaneTree::from_json(s, id_of).unwrap();
        assert_eq!(tree.panes(), vec![Some(t(4)), None]);
    }

    #[test]
    fn an_unknown_key_becomes_an_empty_pane() {
        let tree = PaneTree::from_json(r#"{"pane":"gone"}"#, id_of).unwrap();
        assert_eq!(tree, PaneTree::single_empty());
    }

    #[test]
    fn a_terminal_without_a_key_is_stored_empty() {
        let tree = PaneTree { root: PaneNode::filled(t(1)) };
        assert_eq!(tree.to_json(|_| None), r#"{"pane":null}"#);
    }

    #[test]
    fn panes_list_in_reading_order_with_a_count() {
        let tree = mixed();
        assert_eq!(tree.panes(), vec![Some(t(1)), None, Some(t(2))]);
        assert_eq!(tree.pane_count(), 3);
        assert_eq!(PaneTree::single_empty().pane_count(), 1);
    }

    #[test]
    fn bad_input_is_rejected() {
        let bad = |s: &str| PaneTree::from_json(s, id_of).unwrap_err();
        assert!(matches!(bad("not json"), PaneTreeError::Malformed(_)));
        assert!(matches!(
            bad(r#"{"split":"diagonal","children":[]}"#),
            PaneTreeError::Malformed(_)
        ));
        assert_eq!(
            bad(r#"{"split":"along","children":[{"weight":1,"node":{"pane":null}}]}"#),
            PaneTreeError::ChildCount(1)
        );
        let five = format!(
            r#"{{"split":"along","children":[{}]}}"#,
            vec![r#"{"weight":1,"node":{"pane":null}}"#; 5].join(",")
        );
        assert_eq!(bad(&five), PaneTreeError::ChildCount(5));
    }

    #[test]
    fn more_than_four_panes_in_total_is_rejected() {
        let leaf = r#"{"weight":1,"node":{"pane":null}}"#;
        let inner = format!(
            r#"{{"weight":1,"node":{{"split":"across","children":[{leaf},{leaf},{leaf}]}}}}"#
        );
        let s = format!(r#"{{"split":"along","children":[{leaf},{inner},{leaf}]}}"#);
        assert_eq!(PaneTree::from_json(&s, id_of).unwrap_err(), PaneTreeError::TooManyPanes(5));
    }
}

#[cfg(test)]
mod convert_tests {
    use super::*;
    use crate::terminal::panel::{Layout, Panes, Splits};

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn slots(ids: [Option<u64>; 4]) -> Panes {
        ids.map(|i| i.map(TerminalId))
    }
    fn splits(cols: [f32; 2], rows: [f32; 2]) -> Splits {
        let mut s = Splits::default();
        s.cols[..2].copy_from_slice(&cols);
        s.rows[..2].copy_from_slice(&rows);
        s
    }
    fn leaf(w: f32, id: Option<u64>) -> Child {
        Child { weight: w, node: PaneNode::Pane(id.map(TerminalId)) }
    }
    fn row(axis: SplitAxis, w: f32, children: Vec<Child>) -> Child {
        Child { weight: w, node: PaneNode::Split { axis, children } }
    }

    #[test]
    fn single_becomes_one_pane() {
        let c = PaneTree::from_layout(
            Layout::Single,
            &slots([Some(1), None, None, None]),
            &Splits::default(),
            0,
        );
        assert_eq!(c.tree.root, PaneNode::filled(t(1)));
        assert_eq!(c.focused, 0);
        assert!(c.unshown.is_empty());
    }

    #[test]
    fn columns_become_an_along_split_keeping_the_first_two_weights() {
        let c = PaneTree::from_layout(
            Layout::Columns,
            &slots([Some(1), Some(2), None, None]),
            &splits([3.0, 1.0], [5.0, 5.0]),
            1,
        );
        assert_eq!(
            c.tree.root,
            PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![leaf(3.0, Some(1)), leaf(1.0, Some(2))],
            }
        );
        assert_eq!(c.focused, 1);
    }

    #[test]
    fn grid_becomes_across_rows_each_an_along_split_with_the_column_weights() {
        let c = PaneTree::from_layout(
            Layout::Grid,
            &slots([Some(1), Some(2), Some(3), Some(4)]),
            &splits([2.0, 1.0], [1.0, 4.0]),
            3,
        );
        let expected = PaneNode::Split {
            axis: SplitAxis::Across,
            children: vec![
                row(SplitAxis::Along, 1.0, vec![leaf(2.0, Some(1)), leaf(1.0, Some(2))]),
                row(SplitAxis::Along, 4.0, vec![leaf(2.0, Some(3)), leaf(1.0, Some(4))]),
            ],
        };
        assert_eq!(c.tree.root, expected);
        assert_eq!(c.focused, 3);
        assert_eq!(c.tree.panes(), vec![Some(t(1)), Some(t(2)), Some(t(3)), Some(t(4))]);
    }

    #[test]
    fn empty_in_layout_slots_become_empty_panes() {
        let c = PaneTree::from_layout(
            Layout::Grid,
            &slots([Some(1), None, None, Some(4)]),
            &Splits::default(),
            0,
        );
        assert_eq!(c.tree.panes(), vec![Some(t(1)), None, None, Some(t(4))]);
        assert!(c.unshown.is_empty());
    }

    #[test]
    fn terminals_in_hidden_slots_go_on_their_own() {
        let c = PaneTree::from_layout(
            Layout::Columns,
            &slots([Some(1), None, Some(3), Some(4)]),
            &Splits::default(),
            0,
        );
        assert_eq!(c.tree.panes(), vec![Some(t(1)), None]);
        assert_eq!(c.unshown, vec![t(3), t(4)]);
        let c = PaneTree::from_layout(
            Layout::Single,
            &slots([Some(1), Some(2), None, Some(4)]),
            &Splits::default(),
            0,
        );
        assert_eq!(c.unshown, vec![t(2), t(4)]);
    }

    #[test]
    fn a_focused_slot_past_the_layout_clamps_to_the_last_pane() {
        let c = PaneTree::from_layout(Layout::Columns, &slots([None; 4]), &Splits::default(), 3);
        assert_eq!(c.focused, 1);
    }

    #[test]
    fn a_grid_converts_to_a_dock_independent_across_by_along_two_by_two() {
        // Conversion takes no Dock: a Grid that was 1x4 on a right Dock is the
        // same across/along 2x2 tree as on the bottom. Axes are relative to the
        // Dock, so on a side Dock it shows as a sideways 2x2 (the rect side of
        // that belongs to the rects tests).
        let c = PaneTree::from_layout(
            Layout::Grid,
            &slots([Some(1), Some(2), Some(3), Some(4)]),
            &Splits::default(),
            0,
        );
        let PaneNode::Split { axis: SplitAxis::Across, children } = &c.tree.root else {
            panic!("grid should be an across split, got {:?}", c.tree.root);
        };
        assert_eq!(children.len(), 2);
        for c in children {
            let PaneNode::Split { axis: SplitAxis::Along, children } = &c.node else {
                panic!("row should be an along split, got {:?}", c.node);
            };
            assert_eq!(children.len(), 2);
        }
    }

    #[test]
    fn unknown_layout_names_fall_back_like_from_name() {
        for name in ["", "tabs", "SINGLE", "single"] {
            let c = PaneTree::from_layout(
                Layout::from_name(name),
                &slots([Some(1), Some(2), None, None]),
                &Splits::default(),
                0,
            );
            assert_eq!(c.tree.panes(), vec![Some(t(1))]);
            assert_eq!(c.unshown, vec![t(2)]);
        }
        let c = PaneTree::from_layout(
            Layout::from_name("columns"),
            &slots([Some(1), Some(2), None, None]),
            &Splits::default(),
            0,
        );
        assert_eq!(c.tree.pane_count(), 2);
    }
}
