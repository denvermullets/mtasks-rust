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

// --- normalize (repair on read) ---
//
// Works on the stored JSON, not on a parsed `PaneTree`, because the repair
// rules need what `from_json` hides: an unknown key (which `from_json` turns
// into an empty Pane) must remove its Pane, and a tree with the wrong number
// of children or Panes must be repaired and not rejected.
//
// NOTE for the JRST-581 merger: `collapse_split` / `merge_same_axis` below
// duplicate the collapse rule ("remove a Pane; a split with one child collapses
// into it, merging with its parent on the same axis") that `remove` needs.
// They are private to this block on purpose; dedupe by having one of the two
// call the other.

/// One stored tree and its focused position (a Pane position in tree order).
#[derive(Debug, Clone, Copy)]
pub struct StoredTree<'a> {
    pub json: &'a str,
    pub focused: usize,
}

/// A repaired tree with its focused position.
#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedTree {
    pub tree: PaneTree,
    pub focused: usize,
}

/// Result of `normalize`.
#[derive(Debug, Clone, PartialEq)]
pub struct Normalized {
    /// The showing tree.
    pub showing: NormalizedTree,
    /// Parked groups that survived, in input order (groups left with one Pane
    /// are gone).
    pub groups: Vec<NormalizedTree>,
    /// Terminals that lost their Pane (damaged tree, over the cap, dissolved
    /// group) and go on their own, in the order met, each once.
    pub on_their_own: Vec<TerminalId>,
}

/// The one repair pass, run on read. `showing` is the showing tree, `groups`
/// the parked groups in order. `id_of` maps a stored key to a live Terminal
/// (`None` = unknown). The rules run per tree, showing tree first, then groups,
/// sharing the set of Terminals already placed:
/// 1. unparseable JSON becomes a single empty Pane (its Terminals, where they
///    can still be read, go on their own);
/// 2. an unknown key, or one already placed, removes its Pane (collapse rule);
/// 3. past `MAX_PANES` Panes, the first 4 in tree order stay, the rest go on
///    their own;
/// 4. a split with no children is dropped, with one child collapses into it,
///    and same-axis nesting merges;
/// 5. a non-finite or non-positive weight resets that split's weights to even;
/// 6. a focused position out of range becomes the first Pane;
/// 7. a parked group left with one Pane dissolves (its Terminal goes on its own).
///
/// Idempotent: the output, written with `to_json` and fed back, is unchanged.
pub fn normalize(
    showing: StoredTree<'_>,
    groups: &[StoredTree<'_>],
    id_of: impl Fn(&str) -> Option<TerminalId>,
) -> Normalized {
    let mut placed = std::collections::HashSet::new();
    let mut on_their_own = Vec::new();
    let mut one = |stored: &StoredTree<'_>| {
        normalize_one(stored, &id_of, &mut placed, &mut on_their_own)
    };
    let showing = one(&showing);
    let mut kept = Vec::new();
    let mut dissolved = Vec::new();
    for g in groups {
        let n = one(g);
        if n.tree.pane_count() > 1 {
            kept.push(n);
        } else {
            dissolved.extend(n.tree.panes().into_iter().flatten());
        }
    }
    for id in dissolved {
        push_once(&mut on_their_own, id);
    }
    Normalized { showing, groups: kept, on_their_own }
}

fn push_once(v: &mut Vec<TerminalId>, id: TerminalId) {
    if !v.contains(&id) {
        v.push(id);
    }
}

/// A node as stored, before any repair: any child count, unknown keys kept as
/// strings, weights that may be junk (`NAN` stands for "not a usable number").
enum RawNode {
    Pane(Option<String>),
    Split { axis: SplitAxis, children: Vec<(f32, RawNode)> },
}

fn raw_from_value(v: &serde_json::Value) -> Option<RawNode> {
    let o = v.as_object()?;
    if let Some(split) = o.get("split") {
        let axis = match split.as_str()? {
            "along" => SplitAxis::Along,
            "across" => SplitAxis::Across,
            _ => return None,
        };
        let children = o
            .get("children")?
            .as_array()?
            .iter()
            .map(|c| {
                let c = c.as_object()?;
                let weight = c.get("weight").and_then(|w| w.as_f64()).map_or(f32::NAN, |w| w as f32);
                Some((weight, raw_from_value(c.get("node")?)?))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(RawNode::Split { axis, children })
    } else {
        match o.get("pane")? {
            serde_json::Value::Null => Some(RawNode::Pane(None)),
            serde_json::Value::String(k) => Some(RawNode::Pane(Some(k.clone()))),
            _ => None,
        }
    }
}

/// Every Pane key anywhere in `v`, whatever the surrounding shape.
fn harvest_keys(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::Object(o) => {
            for (k, v) in o {
                match (k.as_str(), v) {
                    ("pane", serde_json::Value::String(s)) => out.push(s.clone()),
                    _ => harvest_keys(v, out),
                }
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|v| harvest_keys(v, out)),
        _ => {}
    }
}

fn normalize_one(
    stored: &StoredTree<'_>,
    id_of: &impl Fn(&str) -> Option<TerminalId>,
    placed: &mut std::collections::HashSet<TerminalId>,
    on_their_own: &mut Vec<TerminalId>,
) -> NormalizedTree {
    let value: Option<serde_json::Value> = serde_json::from_str(stored.json).ok();
    let raw = value.as_ref().and_then(raw_from_value);
    let Some(raw) = raw else {
        // Rule 1.
        if let Some(v) = &value {
            let mut keys = Vec::new();
            harvest_keys(v, &mut keys);
            for id in keys.iter().filter_map(|k| id_of(k)) {
                if placed.insert(id) {
                    push_once(on_their_own, id);
                }
            }
        }
        return NormalizedTree { tree: PaneTree::single_empty(), focused: 0 };
    };
    // Rule 2.
    let node = prune_unplaceable(raw, id_of, placed).unwrap_or(PaneNode::Split {
        axis: SplitAxis::Along,
        children: Vec::new(),
    });
    // Rule 3.
    let mut budget = MAX_PANES;
    let mut overflow = Vec::new();
    let node = cap_panes(node, &mut budget, &mut overflow).unwrap_or(PaneNode::Split {
        axis: SplitAxis::Along,
        children: Vec::new(),
    });
    for id in overflow {
        push_once(on_their_own, id);
    }
    // Rule 4, then 5.
    let mut root = collapse_split(node).unwrap_or_else(PaneNode::empty);
    reset_bad_weights(&mut root);
    let tree = PaneTree { root };
    // Rule 6.
    let focused = if stored.focused < tree.pane_count() { stored.focused } else { 0 };
    NormalizedTree { tree, focused }
}

/// Rule 2. A split may come back with no children; rule 4 drops it.
fn prune_unplaceable(
    raw: RawNode,
    id_of: &impl Fn(&str) -> Option<TerminalId>,
    placed: &mut std::collections::HashSet<TerminalId>,
) -> Option<PaneNode> {
    match raw {
        RawNode::Pane(None) => Some(PaneNode::empty()),
        RawNode::Pane(Some(key)) => {
            let id = id_of(&key)?;
            placed.insert(id).then(|| PaneNode::filled(id))
        }
        RawNode::Split { axis, children } => Some(PaneNode::Split {
            axis,
            children: children
                .into_iter()
                .filter_map(|(weight, n)| {
                    Some(Child { weight, node: prune_unplaceable(n, id_of, placed)? })
                })
                .collect(),
        }),
    }
}

/// Rule 3: keep the first `budget` Panes in tree order; the Terminals of the
/// rest go to `overflow`.
fn cap_panes(node: PaneNode, budget: &mut usize, overflow: &mut Vec<TerminalId>) -> Option<PaneNode> {
    match node {
        PaneNode::Pane(t) => {
            if *budget > 0 {
                *budget -= 1;
                Some(PaneNode::Pane(t))
            } else {
                overflow.extend(t);
                None
            }
        }
        PaneNode::Split { axis, children } => Some(PaneNode::Split {
            axis,
            children: children
                .into_iter()
                .filter_map(|c| {
                    Some(Child { weight: c.weight, node: cap_panes(c.node, budget, overflow)? })
                })
                .collect(),
        }),
    }
}

fn weight_is_usable(w: f32) -> bool {
    w.is_finite() && w > 0.0
}

/// Rule 4, bottom-up: drop a split with no children, collapse one with a
/// single child into that child, merge a child split on the parent's axis into
/// the parent. A merged child's weights are scaled so the pair keeps the share
/// the child had; if any weight involved is unusable the merged weights are
/// left unusable, so rule 5 resets the parent to even.
fn collapse_split(node: PaneNode) -> Option<PaneNode> {
    let PaneNode::Split { axis, children } = node else {
        return Some(node);
    };
    let mut out: Vec<Child> = Vec::new();
    for c in children {
        let Some(node) = collapse_split(c.node) else { continue };
        match node {
            PaneNode::Split { axis: inner, children: grand } if inner == axis => {
                out.extend(merge_same_axis(c.weight, grand));
            }
            node => out.push(Child { weight: c.weight, node }),
        }
    }
    match out.len() {
        0 => None,
        1 => Some(out.remove(0).node),
        _ => Some(PaneNode::Split { axis, children: out }),
    }
}

/// `grand` (a same-axis child's children) lifted into its parent, sharing the
/// `weight` the child had there.
fn merge_same_axis(weight: f32, grand: Vec<Child>) -> Vec<Child> {
    let sum: f32 = grand.iter().map(|g| g.weight).sum();
    let usable = weight_is_usable(weight)
        && sum.is_finite()
        && sum > 0.0
        && grand.iter().all(|g| weight_is_usable(g.weight));
    grand
        .into_iter()
        .map(|g| Child {
            weight: if usable { g.weight / sum * weight } else { f32::NAN },
            node: g.node,
        })
        .collect()
}

/// Rule 5.
fn reset_bad_weights(node: &mut PaneNode) {
    if let PaneNode::Split { children, .. } = node {
        if !children.iter().all(|c| weight_is_usable(c.weight)) {
            children.iter_mut().for_each(|c| c.weight = 1.0);
        }
        children.iter_mut().for_each(|c| reset_bad_weights(&mut c.node));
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

#[cfg(test)]
mod normalize_tests {
    use super::*;
    use serde_json::json;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn key_of(id: TerminalId) -> Option<String> {
        Some(format!("k{}", id.0))
    }
    /// Keys k1..k9 are live Terminals; anything else is unknown.
    fn id_of(k: &str) -> Option<TerminalId> {
        let n: u64 = k.strip_prefix('k')?.parse().ok()?;
        (1..=9).contains(&n).then_some(TerminalId(n))
    }
    fn p(k: &str) -> serde_json::Value {
        json!({"pane": k})
    }
    fn empty() -> serde_json::Value {
        json!({"pane": null})
    }
    fn split(axis: &str, kids: Vec<(serde_json::Value, serde_json::Value)>) -> serde_json::Value {
        json!({"split": axis, "children": kids.into_iter()
            .map(|(w, n)| json!({"weight": w, "node": n})).collect::<Vec<_>>()})
    }
    fn even(axis: &str, nodes: Vec<serde_json::Value>) -> serde_json::Value {
        split(axis, nodes.into_iter().map(|n| (json!(1.0), n)).collect())
    }
    fn run(showing: &serde_json::Value, focused: usize) -> Normalized {
        let s = showing.to_string();
        normalize(StoredTree { json: &s, focused }, &[], id_of)
    }
    fn run_groups(showing: &serde_json::Value, groups: &[(serde_json::Value, usize)]) -> Normalized {
        let s = showing.to_string();
        let g: Vec<String> = groups.iter().map(|(v, _)| v.to_string()).collect();
        let g: Vec<StoredTree> = g
            .iter()
            .zip(groups)
            .map(|(json, (_, focused))| StoredTree { json, focused: *focused })
            .collect();
        normalize(StoredTree { json: &s, focused: 0 }, &g, id_of)
    }
    fn weights(n: &PaneNode) -> Vec<f32> {
        match n {
            PaneNode::Split { children, .. } => children.iter().map(|c| c.weight).collect(),
            _ => vec![],
        }
    }
    /// Valid: 2..=4 children per split, no same-axis nesting, <= 4 Panes,
    /// usable weights.
    fn assert_valid(tree: &PaneTree) {
        fn go(n: &PaneNode) {
            if let PaneNode::Split { axis, children } = n {
                assert!((MIN_CHILDREN..=MAX_CHILDREN).contains(&children.len()));
                for c in children {
                    assert!(weight_is_usable(c.weight));
                    if let PaneNode::Split { axis: a, .. } = &c.node {
                        assert_ne!(a, axis, "same-axis nesting");
                    }
                    go(&c.node);
                }
            }
        }
        go(&tree.root);
        assert!(tree.pane_count() <= MAX_PANES);
    }
    fn assert_idempotent(n: &Normalized) {
        let again = |nt: &NormalizedTree| {
            let s = nt.tree.to_json(key_of);
            normalize(StoredTree { json: &s, focused: nt.focused }, &[], id_of).showing
        };
        assert_valid(&n.showing.tree);
        assert_eq!(&again(&n.showing), &n.showing);
        for g in &n.groups {
            assert_valid(&g.tree);
            assert_eq!(&again(g), g);
        }
    }

    #[test]
    fn rule1_unparseable_json_becomes_a_single_empty_pane() {
        for bad in ["", "not json", "{\"split\":\"diagonal\",\"children\":[]}", "[1,2]", "{\"pane\":5}"] {
            let n = normalize(StoredTree { json: bad, focused: 3 }, &[], id_of);
            assert_eq!(n.showing.tree, PaneTree::single_empty());
            assert_eq!(n.showing.focused, 0);
            assert!(n.on_their_own.is_empty());
            assert_idempotent(&n);
        }
    }

    #[test]
    fn rule1_terminals_still_readable_in_a_damaged_tree_go_on_their_own() {
        // Valid JSON, wrong shape (bad axis): its keys can still be read.
        let v = json!({"split": "diagonal", "children": [
            {"weight": 1, "node": p("k1")}, {"weight": 1, "node": p("k2")}, {"weight": 1, "node": p("zz")}]});
        let n = run(&v, 0);
        assert_eq!(n.showing.tree, PaneTree::single_empty());
        assert_eq!(n.on_their_own, vec![t(1), t(2)]);
    }

    #[test]
    fn rule2_an_unknown_key_removes_its_pane_and_siblings_close_up() {
        let v = split("along", vec![(json!(1), p("k1")), (json!(2), p("gone")), (json!(3), p("k2"))]);
        let n = run(&v, 0);
        assert_eq!(n.showing.tree.panes(), vec![Some(t(1)), Some(t(2))]);
        assert_eq!(weights(&n.showing.tree.root), vec![1.0, 3.0]);
        assert_idempotent(&n);
    }

    #[test]
    fn rule2_an_unknown_key_alone_leaves_one_empty_pane_not_a_hole() {
        let n = run(&p("gone"), 0);
        assert_eq!(n.showing.tree, PaneTree::single_empty());
    }

    #[test]
    fn rule2_a_key_already_placed_is_removed_in_this_tree_and_across_trees() {
        let dup = even("along", vec![p("k1"), p("k1"), p("k2")]);
        let n = run(&dup, 0);
        assert_eq!(n.showing.tree.panes(), vec![Some(t(1)), Some(t(2))]);

        let showing = even("along", vec![p("k1"), p("k2")]);
        let g1 = even("along", vec![p("k2"), p("k3"), p("k4")]);
        let g2 = even("along", vec![p("k4"), p("k5"), p("k1")]);
        let n = run_groups(&showing, &[(g1, 0), (g2, 0)]);
        assert_eq!(n.groups[0].tree.panes(), vec![Some(t(3)), Some(t(4))]);
        // g2 keeps only k5 once k4 and k1 are taken, so it dissolves.
        assert_eq!(n.groups.len(), 1);
        assert_eq!(n.on_their_own, vec![t(5)]);
    }

    #[test]
    fn rule3_past_four_panes_the_first_four_in_tree_order_stay() {
        let v = even(
            "along",
            vec![p("k1"), even("across", vec![p("k2"), p("k3")]), p("k4"), p("k5")],
        );
        let n = run(&v, 0);
        assert_eq!(n.showing.tree.panes(), vec![Some(t(1)), Some(t(2)), Some(t(3)), Some(t(4))]);
        assert_eq!(n.on_their_own, vec![t(5)]);
        assert_idempotent(&n);
    }

    #[test]
    fn rule3_empty_panes_count_toward_the_cap() {
        let v = even("along", vec![empty(), empty(), empty(), empty(), p("k1"), p("k2")]);
        let n = run(&v, 0);
        assert_eq!(n.showing.tree.panes(), vec![None, None, None, None]);
        assert_eq!(n.on_their_own, vec![t(1), t(2)]);
    }

    #[test]
    fn rule4_empty_splits_are_dropped_and_single_child_splits_collapse() {
        let v = even(
            "along",
            vec![
                split("across", vec![]),
                even("across", vec![even("along", vec![p("k1")])]),
                p("k2"),
            ],
        );
        let n = run(&v, 0);
        assert_eq!(n.showing.tree.panes(), vec![Some(t(1)), Some(t(2))]);
        match &n.showing.tree.root {
            PaneNode::Split { axis: SplitAxis::Along, children } => {
                assert!(children.iter().all(|c| matches!(c.node, PaneNode::Pane(_))));
            }
            other => panic!("{other:?}"),
        }
        assert_idempotent(&n);
        let n = run(&split("along", vec![]), 0);
        assert_eq!(n.showing.tree, PaneTree::single_empty());
    }

    #[test]
    fn rule4_same_axis_nesting_merges_keeping_the_childs_share() {
        let v = split(
            "along",
            vec![
                (json!(1), p("k1")),
                (json!(3), split("along", vec![(json!(1), p("k2")), (json!(3), p("k3"))])),
            ],
        );
        let n = run(&v, 0);
        assert_eq!(n.showing.tree.panes(), vec![Some(t(1)), Some(t(2)), Some(t(3))]);
        assert_eq!(weights(&n.showing.tree.root), vec![1.0, 0.75, 2.25]);
        assert_idempotent(&n);
    }

    #[test]
    fn rule4_a_collapse_that_lands_on_the_parents_axis_merges() {
        // across[ along[k1] ... ] -> the single child's split joins its parent.
        let v = even(
            "along",
            vec![even("across", vec![even("along", vec![p("k1"), p("k2")])]), p("k3")],
        );
        let n = run(&v, 0);
        match &n.showing.tree.root {
            PaneNode::Split { axis: SplitAxis::Along, children } => assert_eq!(children.len(), 3),
            other => panic!("{other:?}"),
        }
        assert_idempotent(&n);
    }

    #[test]
    fn rule5_a_bad_weight_resets_that_splits_weights_to_even() {
        for bad in [json!(0), json!(-2), json!(null), json!("x"), json!(1e300)] {
            let v = split(
                "along",
                vec![
                    (json!(2), p("k1")),
                    (bad.clone(), split("across", vec![(json!(3), p("k2")), (json!(1), p("k3"))])),
                ],
            );
            let n = run(&v, 0);
            if bad == json!(1e300) {
                // Finite as f64 but not as f32.
                assert_eq!(weights(&n.showing.tree.root), vec![1.0, 1.0]);
            } else {
                assert_eq!(weights(&n.showing.tree.root), vec![1.0, 1.0], "{bad}");
            }
            // The other split's good weights are left alone.
            let PaneNode::Split { children, .. } = &n.showing.tree.root else { panic!() };
            assert_eq!(weights(&children[1].node), vec![3.0, 1.0]);
            assert_idempotent(&n);
        }
    }

    #[test]
    fn rule6_a_focused_position_out_of_range_becomes_the_first_pane() {
        let v = even("along", vec![p("k1"), p("k2")]);
        assert_eq!(run(&v, 1).showing.focused, 1);
        assert_eq!(run(&v, 2).showing.focused, 0);
        assert_eq!(run(&v, 99).showing.focused, 0);
        // Out of range only after a repair shrank the tree.
        let v = even("along", vec![p("k1"), p("gone")]);
        assert_eq!(run(&v, 1).showing.focused, 0);
    }

    #[test]
    fn rule7_a_group_left_with_one_pane_dissolves() {
        let showing = p("k1");
        let g1 = even("along", vec![p("k2"), p("gone")]);
        let g2 = even("along", vec![p("k3"), p("k4")]);
        let n = run_groups(&showing, &[(g1, 0), (g2, 1)]);
        assert_eq!(n.groups.len(), 1);
        assert_eq!(n.groups[0].tree.panes(), vec![Some(t(3)), Some(t(4))]);
        assert_eq!(n.groups[0].focused, 1);
        assert_eq!(n.on_their_own, vec![t(2)]);
        assert_idempotent(&n);
    }

    #[test]
    fn a_valid_tree_passes_through_unchanged() {
        let v = split(
            "across",
            vec![
                (json!(1.5), even("along", vec![p("k1"), empty()])),
                (json!(0.5), p("k2")),
            ],
        );
        let n = run(&v, 2);
        let expected = PaneTree::from_json(&v.to_string(), id_of).unwrap();
        assert_eq!(n.showing, NormalizedTree { tree: expected, focused: 2 });
        assert!(n.on_their_own.is_empty());
    }

    #[test]
    fn several_rules_combine() {
        // Unknown key + duplicate + 5 panes + same-axis nest + bad weight + bad focus.
        let v = split(
            "along",
            vec![
                (json!(1), p("k1")),
                (json!(0), p("nope")),
                (json!(1), p("k1")),
                (json!(2), split("along", vec![(json!(1), p("k2")), (json!(1), p("k3"))])),
                (json!(1), even("across", vec![p("k4"), p("k5")])),
            ],
        );
        let n = run(&v, 9);
        assert_eq!(n.showing.tree.panes(), vec![Some(t(1)), Some(t(2)), Some(t(3)), Some(t(4))]);
        assert_eq!(n.showing.focused, 0);
        assert_eq!(n.on_their_own, vec![t(5)]);
        // The across split lost k5 and collapsed to k4; the bad weight (0)
        // was on a removed Pane, so weights stay as they were.
        assert_eq!(weights(&n.showing.tree.root), vec![1.0, 1.0, 1.0, 1.0]);
        assert_idempotent(&n);
    }
}
