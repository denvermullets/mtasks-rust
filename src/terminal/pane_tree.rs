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

// --- focus cycling and new-Terminal placement ---

/// Where `PaneTree::place_new` put a Terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// Tree-order index of the Pane that now holds the new Terminal.
    pub pane: usize,
    /// The Terminal that was in that Pane and got pushed out (it should be
    /// shown on its own by the caller). `None` when an empty Pane was used.
    pub displaced: Option<TerminalId>,
}

fn pane_slot_mut<'a>(
    node: &'a mut PaneNode,
    target: usize,
    seen: &mut usize,
) -> Option<&'a mut Option<TerminalId>> {
    match node {
        PaneNode::Pane(t) => {
            let here = *seen;
            *seen += 1;
            (here == target).then_some(t)
        }
        PaneNode::Split { children, .. } => {
            for c in children {
                if let Some(slot) = pane_slot_mut(&mut c.node, target, seen) {
                    return Some(slot);
                }
            }
            None
        }
    }
}

impl PaneTree {
    /// The Pane (tree-order index) focus moves to from `focused`, going
    /// `forward` or back in reading order, skipping empty Panes and wrapping.
    /// `None` when no Pane is filled (nothing to cycle to). If `focused` is the
    /// only filled Pane, it returns `focused`. `focused` may itself be empty or
    /// out of range; the move then starts from that position.
    pub fn cycle_focus(&self, focused: usize, forward: bool) -> Option<usize> {
        let panes = self.panes();
        let n = panes.len();
        (1..=n)
            .map(|step| if forward { (focused + step) % n } else { (focused % n + n - step % n) % n })
            .find(|&i| panes[i].is_some())
    }

    /// Put `id` in the first empty Pane in tree order; with none, in the Pane
    /// at `focused` (clamped to the last Pane), reporting what it displaced.
    pub fn place_new(&mut self, id: TerminalId, focused: usize) -> Placement {
        let panes = self.panes();
        let pane = match panes.iter().position(|p| p.is_none()) {
            Some(i) => i,
            None => focused.min(panes.len() - 1),
        };
        let slot = pane_slot_mut(&mut self.root, pane, &mut 0).expect("index is in range");
        let displaced = slot.replace(id);
        Placement { pane, displaced }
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
mod focus_tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn tree(slots: &[Option<u64>]) -> PaneTree {
        let children = slots
            .iter()
            .map(|s| Child { weight: 1.0, node: PaneNode::Pane(s.map(t)) })
            .collect();
        PaneTree { root: PaneNode::Split { axis: SplitAxis::Along, children } }
    }

    #[test]
    fn forward_and_back_follow_tree_order_and_wrap() {
        let tr = tree(&[Some(1), Some(2), Some(3)]);
        assert_eq!(tr.cycle_focus(0, true), Some(1));
        assert_eq!(tr.cycle_focus(2, true), Some(0));
        assert_eq!(tr.cycle_focus(1, false), Some(0));
        assert_eq!(tr.cycle_focus(0, false), Some(2));
    }

    #[test]
    fn empty_panes_are_skipped() {
        let tr = tree(&[Some(1), None, None, Some(2)]);
        assert_eq!(tr.cycle_focus(0, true), Some(3));
        assert_eq!(tr.cycle_focus(3, false), Some(0));
        assert_eq!(tr.cycle_focus(3, true), Some(0));
    }

    #[test]
    fn nested_trees_cycle_in_reading_order() {
        let tr = PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![
                    Child { weight: 1.0, node: PaneNode::filled(t(1)) },
                    Child {
                        weight: 1.0,
                        node: PaneNode::Split {
                            axis: SplitAxis::Across,
                            children: vec![
                                Child { weight: 1.0, node: PaneNode::filled(t(2)) },
                                Child { weight: 1.0, node: PaneNode::filled(t(3)) },
                            ],
                        },
                    },
                ],
            },
        };
        assert_eq!(tr.cycle_focus(1, true), Some(2));
        assert_eq!(tr.cycle_focus(0, false), Some(2));
    }

    #[test]
    fn cycling_is_a_no_op_with_no_filled_pane() {
        assert_eq!(PaneTree::single_empty().cycle_focus(0, true), None);
        assert_eq!(tree(&[None, None]).cycle_focus(1, false), None);
    }

    #[test]
    fn a_lone_filled_pane_cycles_to_itself() {
        let tr = tree(&[None, Some(1)]);
        assert_eq!(tr.cycle_focus(1, true), Some(1));
        assert_eq!(tr.cycle_focus(1, false), Some(1));
    }

    #[test]
    fn cycling_from_an_empty_focused_pane_lands_on_a_filled_one() {
        let tr = tree(&[Some(1), None, Some(2)]);
        assert_eq!(tr.cycle_focus(1, true), Some(2));
        assert_eq!(tr.cycle_focus(1, false), Some(0));
    }

    #[test]
    fn a_new_terminal_takes_the_first_empty_pane() {
        let mut tr = tree(&[Some(1), None, None]);
        let p = tr.place_new(t(9), 0);
        assert_eq!(p, Placement { pane: 1, displaced: None });
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(9)), None]);
    }

    #[test]
    fn with_no_empty_pane_it_replaces_the_focused_one_and_reports_it() {
        let mut tr = tree(&[Some(1), Some(2)]);
        let p = tr.place_new(t(9), 1);
        assert_eq!(p, Placement { pane: 1, displaced: Some(t(2)) });
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(9))]);
    }

    #[test]
    fn a_single_empty_pane_is_filled() {
        let mut tr = PaneTree::single_empty();
        assert_eq!(tr.place_new(t(5), 0), Placement { pane: 0, displaced: None });
        assert_eq!(tr.panes(), vec![Some(t(5))]);
    }
}
