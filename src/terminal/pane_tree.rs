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

// --- remove ---

impl PaneTree {
    /// Where `id` sits in tree order, if it is showing.
    pub fn position_of_terminal(&self, id: TerminalId) -> Option<usize> {
        self.panes().iter().position(|t| *t == Some(id))
    }

    /// Remove the Pane showing `id` (a Terminal closed, or moved to another Tab).
    /// `focused` is the focused position in tree order. Returns the focused
    /// position to use afterwards, or `None` if `id` isn't showing (tree untouched).
    pub fn remove_terminal(&mut self, id: TerminalId, focused: usize) -> Option<usize> {
        let at = self.position_of_terminal(id)?;
        Some(self.remove_pane_at(at, focused))
    }

    /// Remove the Pane at tree-order `index`. Its siblings keep their weights, so
    /// they grow in proportion; a split left with one child collapses into it,
    /// merging into the parent when they share an axis. Removing the last Pane
    /// leaves one empty Pane. Returns the new focused position: still the same
    /// Pane when that survives, else the Pane that took the removed one's place
    /// (or the last Pane). An out-of-range `index` changes nothing.
    pub fn remove_pane_at(&mut self, index: usize, focused: usize) -> usize {
        let count = self.pane_count();
        if index >= count {
            return focused.min(count - 1);
        }
        if count == 1 {
            self.root = PaneNode::empty();
            return 0;
        }
        remove_nth_pane(&mut self.root, index);
        let focused = if index < focused { focused - 1 } else { focused };
        focused.min(count - 2)
    }
}

/// Remove the `n`th Pane under `node`. True when `node` is that Pane itself, so
/// the caller drops it from its parent.
fn remove_nth_pane(node: &mut PaneNode, n: usize) -> bool {
    let PaneNode::Split { axis, children } = node else {
        return true;
    };
    let (i, n) = locate_child(children, n);
    if remove_nth_pane(&mut children[i].node, n) {
        children.remove(i);
    }
    merge_same_axis(*axis, children);
    if children.len() == 1 {
        let only = children.pop().expect("one child").node;
        *node = only;
    }
    false
}

/// The child holding the `n`th Pane, and that Pane's position within the child.
fn locate_child(children: &[Child], mut n: usize) -> (usize, usize) {
    for (i, c) in children.iter().enumerate() {
        let k = c.node.count_panes();
        if n < k {
            return (i, n);
        }
        n -= k;
    }
    panic!("pane index out of range");
}

/// Flatten children that are splits on `axis` into the list, sharing the child's
/// weight between its own children by their weights (evenly if those are unusable).
fn merge_same_axis(axis: SplitAxis, children: &mut Vec<Child>) {
    for c in std::mem::take(children) {
        match c.node {
            PaneNode::Split { axis: a, children: inner } if a == axis => {
                let sum: f32 = inner.iter().map(|g| g.weight).sum();
                let even = 1.0 / inner.len() as f32;
                for g in inner {
                    let share = if sum.is_finite() && sum > 0.0 { g.weight / sum } else { even };
                    children.push(Child { weight: c.weight * share, node: g.node });
                }
            }
            node => children.push(Child { weight: c.weight, node }),
        }
    }
}

// --- split ---

impl PaneTree {
    /// Whether another Pane fits (fewer than `MAX_PANES`).
    pub fn can_split(&self) -> bool {
        self.pane_count() < MAX_PANES
    }

    /// Split the focused Pane along its longer side, given its size in pixels
    /// (`width`, `height`). A new empty Pane takes half of it, after the focused
    /// one, and the returned position (tree order) is where focus goes. `None`
    /// when `!can_split()` or `focused` is out of range; the tree is untouched.
    ///
    /// `along_horizontal` says which way `Along` runs on the current Dock: true on
    /// a bottom Dock (left to right), false on a side Dock (top to bottom).
    /// A tie (square Pane) splits side by side.
    pub fn split_focused(
        &mut self,
        focused: usize,
        (width, height): (f32, f32),
        along_horizontal: bool,
    ) -> Option<usize> {
        if !self.can_split() || focused >= self.pane_count() {
            return None;
        }
        let side_by_side = width >= height;
        let axis = axis_for(side_by_side, along_horizontal);
        Some(split_pane_at(&mut self.root, focused, axis, false, PaneNode::empty()))
    }
}

/// The tree axis for a screen direction: `horizontal` for a left/right split.
fn axis_for(horizontal: bool, along_horizontal: bool) -> SplitAxis {
    if horizontal == along_horizontal {
        SplitAxis::Along
    } else {
        SplitAxis::Across
    }
}

/// Split the `target`th Pane (tree order) on `axis`, putting `new` before it
/// when `new_first`, else after, each with half of the target's space. Joins the
/// parent split when that is on `axis` too. Returns the new Pane's position.
/// The caller guarantees the 4-Pane cap and that `target` exists.
fn split_pane_at(
    root: &mut PaneNode,
    target: usize,
    axis: SplitAxis,
    new_first: bool,
    new: PaneNode,
) -> usize {
    split_nth_pane(root, target, axis, new_first, new);
    if new_first {
        target
    } else {
        target + 1
    }
}

fn split_nth_pane(node: &mut PaneNode, n: usize, axis: SplitAxis, new_first: bool, new: PaneNode) {
    if matches!(node, PaneNode::Pane(_)) {
        let old = std::mem::replace(node, PaneNode::empty());
        let (a, b) = if new_first { (new, old) } else { (old, new) };
        *node = PaneNode::Split {
            axis,
            children: vec![Child { weight: 1.0, node: a }, Child { weight: 1.0, node: b }],
        };
        return;
    }
    let PaneNode::Split { axis: parent_axis, children } = node else { unreachable!() };
    let (i, n) = locate_child(children, n);
    let is_leaf = matches!(children[i].node, PaneNode::Pane(_));
    if is_leaf && *parent_axis == axis {
        let half = children[i].weight / 2.0;
        children[i].weight = half;
        let at = if new_first { i } else { i + 1 };
        children.insert(at, Child { weight: half, node: new });
    } else {
        split_nth_pane(&mut children[i].node, n, axis, new_first, new);
    }
}

// --- centre drop ---

/// Why a drop is refused (the hit test shows these as the red-tint reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropRefusal {
    /// The Terminal already sits in that Pane ("Already here").
    AlreadyHere,
    /// It would make a fifth Pane ("Four panes is the most").
    FourPanes,
    /// The target position isn't a Pane of this tree.
    NoSuchPane,
}

/// What a centre drop did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CentreDrop {
    /// The dropped Terminal was showing elsewhere; the two traded Panes.
    Swapped,
    /// The dropped Terminal took the Pane. `displaced` is the Terminal that was
    /// there (now showing nowhere: the caller puts it on its own), `None` if the
    /// Pane was empty.
    Replaced { displaced: Option<TerminalId> },
}

impl PaneTree {
    /// Put Terminal `x` in the Pane at tree-order `target`. Sizes stay with the
    /// Panes: a swap only trades the Terminals, a replace only changes the one.
    /// Dropping `x` on its own Pane is `Err(AlreadyHere)`.
    ///
    /// If `x` was in a parked group, the caller removes it there with
    /// `remove_terminal` on the group's tree (which collapses it by the remove
    /// rule); this tree only knows what it shows.
    pub fn drop_on_centre(
        &mut self,
        x: TerminalId,
        target: usize,
    ) -> Result<CentreDrop, DropRefusal> {
        let panes = self.panes();
        let Some(&there) = panes.get(target) else {
            return Err(DropRefusal::NoSuchPane);
        };
        match self.position_of_terminal(x) {
            Some(from) if from == target => Err(DropRefusal::AlreadyHere),
            Some(from) => {
                set_nth_pane(&mut self.root, from, there);
                set_nth_pane(&mut self.root, target, Some(x));
                Ok(CentreDrop::Swapped)
            }
            None => {
                set_nth_pane(&mut self.root, target, Some(x));
                Ok(CentreDrop::Replaced { displaced: there })
            }
        }
    }
}

/// Set the `n`th Pane's Terminal. A no-op if `n` is out of range.
fn set_nth_pane(node: &mut PaneNode, n: usize, value: Option<TerminalId>) {
    fn go(node: &mut PaneNode, n: &mut usize, value: Option<TerminalId>) -> bool {
        match node {
            PaneNode::Pane(t) => {
                if *n == 0 {
                    *t = value;
                    return true;
                }
                *n -= 1;
                false
            }
            PaneNode::Split { children, .. } => children.iter_mut().any(|c| go(&mut c.node, n, value)),
        }
    }
    let mut n = n;
    go(node, &mut n, value);
}

// --- edge drop ---

/// A screen edge of a Pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// What an edge drop did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeDrop {
    /// The tree changed; `focused` is the dropped Terminal's new position.
    Applied { focused: usize },
    /// The result would have the same shape (the Terminal already sits there),
    /// so nothing changed, weights included.
    Unchanged,
}

impl PaneTree {
    /// Drop Terminal `x` on screen edge `edge` of the Pane at tree-order `target`.
    /// If `x` is showing, its Pane goes first (the remove rule), then the target
    /// splits and `x`'s new Pane takes half of it on that edge. A same-axis result
    /// joins the parent split.
    ///
    /// `target` is a position in the tree as it is now. `along_horizontal` is as
    /// in `split_focused`: the screen edge becomes an along or across split
    /// through the Dock (ADR 0005), e.g. the right edge on a left Dock is across.
    ///
    /// Errors leave the tree untouched: `FourPanes` when `x` isn't showing and
    /// there are already four; `AlreadyHere` for a drop on `x`'s own Pane.
    pub fn drop_on_edge(
        &mut self,
        x: TerminalId,
        target: usize,
        edge: Edge,
        along_horizontal: bool,
    ) -> Result<EdgeDrop, DropRefusal> {
        let count = self.pane_count();
        if target >= count {
            return Err(DropRefusal::NoSuchPane);
        }
        let from = self.position_of_terminal(x);
        match from {
            Some(f) if f == target => return Err(DropRefusal::AlreadyHere),
            None if count >= MAX_PANES => return Err(DropRefusal::FourPanes),
            _ => {}
        }
        let before = self.clone();
        let mut at = target;
        if let Some(f) = from {
            self.remove_pane_at(f, 0);
            if target > f {
                at -= 1;
            }
        }
        let horizontal = matches!(edge, Edge::Left | Edge::Right);
        let new_first = matches!(edge, Edge::Left | Edge::Top);
        let axis = axis_for(horizontal, along_horizontal);
        let focused = split_pane_at(&mut self.root, at, axis, new_first, PaneNode::filled(x));
        if same_shape(&before.root, &self.root) {
            *self = before;
            return Ok(EdgeDrop::Unchanged);
        }
        Ok(EdgeDrop::Applied { focused })
    }
}

/// Same splits, axes and Terminals in the same places, weights aside.
fn same_shape(a: &PaneNode, b: &PaneNode) -> bool {
    match (a, b) {
        (PaneNode::Pane(x), PaneNode::Pane(y)) => x == y,
        (
            PaneNode::Split { axis: xa, children: xc },
            PaneNode::Split { axis: ya, children: yc },
        ) => {
            xa == ya
                && xc.len() == yc.len()
                && xc.iter().zip(yc).all(|(x, y)| same_shape(&x.node, &y.node))
        }
        _ => false,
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
mod remove_tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn leaf(w: f32, n: u64) -> Child {
        Child { weight: w, node: PaneNode::filled(t(n)) }
    }
    fn split(axis: SplitAxis, children: Vec<Child>) -> PaneNode {
        PaneNode::Split { axis, children }
    }
    fn tree(root: PaneNode) -> PaneTree {
        PaneTree { root }
    }
    /// A split's child weights as shares of the total.
    fn shares(n: &PaneNode) -> Vec<f32> {
        let PaneNode::Split { children, .. } = n else { panic!("not a split") };
        let sum: f32 = children.iter().map(|c| c.weight).sum();
        children.iter().map(|c| c.weight / sum).collect()
    }
    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn two_panes_collapse_to_one() {
        let mut tr = tree(split(SplitAxis::Along, vec![leaf(1.0, 1), leaf(1.0, 2)]));
        tr.remove_terminal(t(1), 0);
        assert_eq!(tr, tree(PaneNode::filled(t(2))));
    }

    #[test]
    fn three_in_a_row_become_two_and_siblings_grow_proportionally() {
        let mut tr =
            tree(split(SplitAxis::Along, vec![leaf(1.0, 1), leaf(1.0, 2), leaf(2.0, 3)]));
        tr.remove_terminal(t(2), 0);
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(3))]);
        assert!(close(&shares(&tr.root), &[1.0 / 3.0, 2.0 / 3.0]));
    }

    #[test]
    fn a_two_by_two_becomes_an_l() {
        let row = |a, b| Child {
            weight: 1.0,
            node: split(SplitAxis::Along, vec![leaf(1.0, a), leaf(1.0, b)]),
        };
        let mut tr = tree(split(SplitAxis::Across, vec![row(1, 2), row(3, 4)]));
        tr.remove_terminal(t(4), 0);
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(2)), Some(t(3))]);
        // Top row of two over a lone Pane: an L.
        let PaneNode::Split { axis, children } = &tr.root else { panic!() };
        assert_eq!(*axis, SplitAxis::Across);
        assert!(matches!(children[0].node, PaneNode::Split { axis: SplitAxis::Along, .. }));
        assert_eq!(children[1].node, PaneNode::filled(t(3)));
    }

    #[test]
    fn a_collapsed_child_merges_into_a_parent_on_the_same_axis() {
        // along[ 1, across[ 2, along[3,4] ] ]: removing 2 leaves across[along[3,4]],
        // which collapses to along[3,4], which merges into the root's along.
        let inner = split(SplitAxis::Along, vec![leaf(1.0, 3), leaf(3.0, 4)]);
        let mid = split(
            SplitAxis::Across,
            vec![leaf(1.0, 2), Child { weight: 1.0, node: inner }],
        );
        let mut tr = tree(split(
            SplitAxis::Along,
            vec![leaf(1.0, 1), Child { weight: 2.0, node: mid }],
        ));
        tr.remove_terminal(t(2), 0);
        let PaneNode::Split { axis, children } = &tr.root else { panic!() };
        assert_eq!(*axis, SplitAxis::Along);
        assert_eq!(children.len(), 3);
        assert!(children.iter().all(|c| matches!(c.node, PaneNode::Pane(_))));
        // The merged child (2 of 3) shares its weight 1:3 between 3 and 4.
        assert!(close(&shares(&tr.root), &[1.0 / 3.0, 1.0 / 6.0, 0.5]));
    }

    #[test]
    fn removing_the_last_pane_leaves_one_empty_pane() {
        let mut tr = tree(PaneNode::filled(t(1)));
        assert_eq!(tr.remove_terminal(t(1), 0), Some(0));
        assert_eq!(tr, PaneTree::single_empty());
    }

    #[test]
    fn removing_a_terminal_that_isnt_showing_changes_nothing() {
        let mut tr = tree(split(SplitAxis::Along, vec![leaf(1.0, 1), leaf(1.0, 2)]));
        let before = tr.clone();
        assert_eq!(tr.remove_terminal(t(9), 1), None);
        assert_eq!(tr, before);
    }

    #[test]
    fn focus_keeps_pointing_at_a_valid_pane() {
        let mk = || tree(split(SplitAxis::Along, vec![leaf(1.0, 1), leaf(1.0, 2), leaf(1.0, 3)]));
        // Removing a Pane before the focused one shifts focus down with it.
        assert_eq!(mk().remove_terminal(t(1), 2), Some(1));
        // Removing after the focused one leaves it.
        assert_eq!(mk().remove_terminal(t(3), 0), Some(0));
        // Removing the focused Pane focuses the one that took its place...
        assert_eq!(mk().remove_terminal(t(2), 1), Some(1));
        // ...or the last, when it was last.
        assert_eq!(mk().remove_terminal(t(3), 2), Some(1));
    }

    #[test]
    fn empty_panes_can_be_removed_by_position() {
        let mut tr = tree(split(
            SplitAxis::Across,
            vec![leaf(1.0, 1), Child { weight: 1.0, node: PaneNode::empty() }],
        ));
        assert_eq!(tr.remove_pane_at(1, 1), 0);
        assert_eq!(tr, tree(PaneNode::filled(t(1))));
    }
}

#[cfg(test)]
mod split_tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn leaf(w: f32, n: u64) -> Child {
        Child { weight: w, node: PaneNode::filled(t(n)) }
    }
    fn weights(n: &PaneNode) -> Vec<f32> {
        let PaneNode::Split { children, .. } = n else { panic!("not a split") };
        children.iter().map(|c| c.weight).collect()
    }

    #[test]
    fn a_wide_pane_splits_side_by_side_and_a_tall_one_stacked() {
        // Bottom Dock: along is left to right.
        let mut wide = PaneTree { root: PaneNode::filled(t(1)) };
        assert_eq!(wide.split_focused(0, (800.0, 300.0), true), Some(1));
        assert!(matches!(wide.root, PaneNode::Split { axis: SplitAxis::Along, .. }));
        let mut tall = PaneTree { root: PaneNode::filled(t(1)) };
        tall.split_focused(0, (300.0, 800.0), true);
        assert!(matches!(tall.root, PaneNode::Split { axis: SplitAxis::Across, .. }));
    }

    #[test]
    fn on_a_side_dock_side_by_side_is_across() {
        let mut tr = PaneTree { root: PaneNode::filled(t(1)) };
        tr.split_focused(0, (800.0, 300.0), false);
        assert!(matches!(tr.root, PaneNode::Split { axis: SplitAxis::Across, .. }));
    }

    #[test]
    fn a_square_pane_splits_side_by_side() {
        let mut tr = PaneTree { root: PaneNode::filled(t(1)) };
        tr.split_focused(0, (500.0, 500.0), true);
        assert!(matches!(tr.root, PaneNode::Split { axis: SplitAxis::Along, .. }));
    }

    #[test]
    fn the_new_pane_is_empty_follows_the_target_and_takes_half() {
        let mut tr = PaneTree { root: PaneNode::filled(t(1)) };
        let focus = tr.split_focused(0, (800.0, 300.0), true);
        assert_eq!(focus, Some(1));
        assert_eq!(tr.panes(), vec![Some(t(1)), None]);
        assert_eq!(weights(&tr.root), vec![1.0, 1.0]);
    }

    #[test]
    fn a_same_axis_split_joins_the_parent_and_halves_the_targets_weight() {
        let mut tr = PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![leaf(1.0, 1), leaf(3.0, 2)],
            },
        };
        let focus = tr.split_focused(1, (600.0, 300.0), true);
        assert_eq!(focus, Some(2));
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(2)), None]);
        assert_eq!(weights(&tr.root), vec![1.0, 1.5, 1.5]);
    }

    #[test]
    fn a_cross_axis_split_nests_in_the_targets_place() {
        let mut tr = PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![leaf(1.0, 1), leaf(3.0, 2)],
            },
        };
        let focus = tr.split_focused(1, (300.0, 600.0), true);
        assert_eq!(focus, Some(2));
        let PaneNode::Split { children, .. } = &tr.root else { panic!() };
        assert_eq!(children.len(), 2);
        assert_eq!(children[1].weight, 3.0);
        assert!(matches!(children[1].node, PaneNode::Split { axis: SplitAxis::Across, .. }));
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(2)), None]);
    }

    #[test]
    fn a_split_is_refused_at_four_panes() {
        let mut tr = PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![leaf(1.0, 1), leaf(1.0, 2), leaf(1.0, 3), leaf(1.0, 4)],
            },
        };
        let before = tr.clone();
        assert!(!tr.can_split());
        assert_eq!(tr.split_focused(0, (800.0, 300.0), true), None);
        assert_eq!(tr, before);
        assert!(PaneTree::single_empty().can_split());
    }

    #[test]
    fn a_focus_out_of_range_is_refused() {
        let mut tr = PaneTree::single_empty();
        assert_eq!(tr.split_focused(3, (800.0, 300.0), true), None);
        assert_eq!(tr, PaneTree::single_empty());
    }
}

#[cfg(test)]
mod centre_tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn leaf(w: f32, n: u64) -> Child {
        Child { weight: w, node: PaneNode::filled(t(n)) }
    }
    /// along[ 1 (w 1), across[ 2 (w 1), empty (w 3) ] (w 2) ]
    fn sample() -> PaneTree {
        PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![
                    leaf(1.0, 1),
                    Child {
                        weight: 2.0,
                        node: PaneNode::Split {
                            axis: SplitAxis::Across,
                            children: vec![
                                leaf(1.0, 2),
                                Child { weight: 3.0, node: PaneNode::empty() },
                            ],
                        },
                    },
                ],
            },
        }
    }
    /// Every weight in the tree, depth first.
    fn all_weights(n: &PaneNode, out: &mut Vec<f32>) {
        if let PaneNode::Split { children, .. } = n {
            for c in children {
                out.push(c.weight);
                all_weights(&c.node, out);
            }
        }
    }

    #[test]
    fn two_showing_terminals_swap_and_sizes_stay_with_the_panes() {
        let mut tr = sample();
        let (mut before, mut after) = (vec![], vec![]);
        all_weights(&tr.root, &mut before);
        assert_eq!(tr.drop_on_centre(t(2), 0), Ok(CentreDrop::Swapped));
        assert_eq!(tr.panes(), vec![Some(t(2)), Some(t(1)), None]);
        all_weights(&tr.root, &mut after);
        assert_eq!(before, after);
    }

    #[test]
    fn a_hidden_terminal_replaces_and_reports_the_displaced_one() {
        let mut tr = sample();
        assert_eq!(
            tr.drop_on_centre(t(9), 0),
            Ok(CentreDrop::Replaced { displaced: Some(t(1)) })
        );
        assert_eq!(tr.panes(), vec![Some(t(9)), Some(t(2)), None]);
    }

    #[test]
    fn an_empty_pane_is_simply_filled() {
        let mut tr = sample();
        assert_eq!(tr.drop_on_centre(t(9), 2), Ok(CentreDrop::Replaced { displaced: None }));
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(2)), Some(t(9))]);
    }

    #[test]
    fn a_showing_terminal_can_swap_into_an_empty_pane() {
        let mut tr = sample();
        assert_eq!(tr.drop_on_centre(t(1), 2), Ok(CentreDrop::Swapped));
        assert_eq!(tr.panes(), vec![None, Some(t(2)), Some(t(1))]);
    }

    #[test]
    fn dropping_on_its_own_pane_is_already_here_and_changes_nothing() {
        let mut tr = sample();
        let before = tr.clone();
        assert_eq!(tr.drop_on_centre(t(2), 1), Err(DropRefusal::AlreadyHere));
        assert_eq!(tr, before);
    }

    #[test]
    fn a_missing_target_is_refused() {
        let mut tr = sample();
        assert_eq!(tr.drop_on_centre(t(9), 3), Err(DropRefusal::NoSuchPane));
    }

    #[test]
    fn the_dropped_terminal_leaves_its_parked_group_which_collapses() {
        let mut showing = sample();
        let mut group = PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![leaf(1.0, 7), leaf(1.0, 8)],
            },
        };
        assert_eq!(
            showing.drop_on_centre(t(7), 0),
            Ok(CentreDrop::Replaced { displaced: Some(t(1)) })
        );
        group.remove_terminal(t(7), 0);
        assert_eq!(group, PaneTree { root: PaneNode::filled(t(8)) });
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn leaf(w: f32, n: u64) -> Child {
        Child { weight: w, node: PaneNode::filled(t(n)) }
    }
    fn row(axis: SplitAxis, kids: Vec<Child>) -> PaneTree {
        PaneTree { root: PaneNode::Split { axis, children: kids } }
    }
    fn weights(n: &PaneNode) -> Vec<f32> {
        let PaneNode::Split { children, .. } = n else { panic!("not a split") };
        children.iter().map(|c| c.weight).collect()
    }

    #[test]
    fn the_right_edge_on_a_left_dock_becomes_an_across_split() {
        // Left Dock: along runs top to bottom, so along_horizontal is false.
        let mut tr = PaneTree { root: PaneNode::filled(t(1)) };
        let r = tr.drop_on_edge(t(2), 0, Edge::Right, false);
        assert_eq!(r, Ok(EdgeDrop::Applied { focused: 1 }));
        let PaneNode::Split { axis, .. } = &tr.root else { panic!() };
        assert_eq!(*axis, SplitAxis::Across);
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(2))]);
    }

    #[test]
    fn the_same_edge_on_a_bottom_dock_is_along() {
        let mut tr = PaneTree { root: PaneNode::filled(t(1)) };
        tr.drop_on_edge(t(2), 0, Edge::Right, true).unwrap();
        assert!(matches!(tr.root, PaneNode::Split { axis: SplitAxis::Along, .. }));
        let mut tr = PaneTree { root: PaneNode::filled(t(1)) };
        tr.drop_on_edge(t(2), 0, Edge::Top, true).unwrap();
        assert!(matches!(tr.root, PaneNode::Split { axis: SplitAxis::Across, .. }));
    }

    #[test]
    fn left_and_top_put_the_new_pane_first() {
        let mut tr = PaneTree { root: PaneNode::filled(t(1)) };
        assert_eq!(
            tr.drop_on_edge(t(2), 0, Edge::Left, true),
            Ok(EdgeDrop::Applied { focused: 0 })
        );
        assert_eq!(tr.panes(), vec![Some(t(2)), Some(t(1))]);
        let mut tr = PaneTree { root: PaneNode::filled(t(1)) };
        tr.drop_on_edge(t(2), 0, Edge::Bottom, true).unwrap();
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(2))]);
    }

    #[test]
    fn the_new_pane_takes_half_of_the_target_and_joins_a_same_axis_parent() {
        let mut tr = row(SplitAxis::Along, vec![leaf(1.0, 1), leaf(3.0, 2)]);
        tr.drop_on_edge(t(9), 1, Edge::Right, true).unwrap();
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(2)), Some(t(9))]);
        assert_eq!(weights(&tr.root), vec![1.0, 1.5, 1.5]);
    }

    #[test]
    fn a_showing_terminal_moves_its_old_pane_closing_first() {
        // along[1, 2, 3]: drag 1 onto the bottom of 3 (bottom Dock: across).
        let mut tr = row(SplitAxis::Along, vec![leaf(1.0, 1), leaf(1.0, 2), leaf(1.0, 3)]);
        let r = tr.drop_on_edge(t(1), 2, Edge::Bottom, true);
        assert_eq!(r, Ok(EdgeDrop::Applied { focused: 2 }));
        assert_eq!(tr.pane_count(), 3);
        assert_eq!(tr.panes(), vec![Some(t(2)), Some(t(3)), Some(t(1))]);
        let PaneNode::Split { axis, children } = &tr.root else { panic!() };
        assert_eq!(*axis, SplitAxis::Along);
        assert_eq!(children.len(), 2);
        assert!(matches!(children[1].node, PaneNode::Split { axis: SplitAxis::Across, .. }));
    }

    #[test]
    fn the_move_collapse_can_merge_into_the_parents_axis_before_the_split() {
        // across[ along[1,2], 3 ]: move 3 to the right of 1. Removing 3 collapses
        // to along[1,2]; splitting 1 on along joins it: along[1,3,2].
        let top = Child {
            weight: 1.0,
            node: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![leaf(1.0, 1), leaf(1.0, 2)],
            },
        };
        let mut tr = row(SplitAxis::Across, vec![top, leaf(1.0, 3)]);
        tr.drop_on_edge(t(3), 0, Edge::Right, true).unwrap();
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(3)), Some(t(2))]);
        let PaneNode::Split { axis, children } = &tr.root else { panic!() };
        assert_eq!(*axis, SplitAxis::Along);
        assert_eq!(children.len(), 3);
    }

    #[test]
    fn a_drop_that_changes_nothing_is_a_no_op() {
        let mut tr = row(SplitAxis::Along, vec![leaf(1.0, 1), leaf(3.0, 2)]);
        let before = tr.clone();
        // 1 already sits left of 2.
        assert_eq!(tr.drop_on_edge(t(1), 1, Edge::Left, true), Ok(EdgeDrop::Unchanged));
        assert_eq!(tr, before);
        // 2 already sits right of 1.
        assert_eq!(tr.drop_on_edge(t(2), 0, Edge::Right, true), Ok(EdgeDrop::Unchanged));
        assert_eq!(tr, before);
        // But the other side does change it.
        assert!(matches!(
            tr.drop_on_edge(t(1), 1, Edge::Right, true),
            Ok(EdgeDrop::Applied { .. })
        ));
        assert_eq!(tr.panes(), vec![Some(t(2)), Some(t(1))]);
    }

    #[test]
    fn a_fifth_pane_is_refused_but_a_move_within_four_is_allowed() {
        let four = || {
            row(
                SplitAxis::Along,
                vec![leaf(1.0, 1), leaf(1.0, 2), leaf(1.0, 3), leaf(1.0, 4)],
            )
        };
        let mut tr = four();
        assert_eq!(tr.drop_on_edge(t(9), 0, Edge::Top, true), Err(DropRefusal::FourPanes));
        assert_eq!(tr, four());
        assert!(matches!(
            tr.drop_on_edge(t(4), 0, Edge::Top, true),
            Ok(EdgeDrop::Applied { .. })
        ));
        assert_eq!(tr.pane_count(), 4);
        assert_eq!(tr.panes(), vec![Some(t(4)), Some(t(1)), Some(t(2)), Some(t(3))]);
    }

    #[test]
    fn dropping_on_its_own_panes_edge_is_already_here() {
        let mut tr = row(SplitAxis::Along, vec![leaf(1.0, 1), leaf(1.0, 2)]);
        assert_eq!(tr.drop_on_edge(t(1), 0, Edge::Right, true), Err(DropRefusal::AlreadyHere));
    }

    #[test]
    fn an_empty_pane_can_be_the_target() {
        let mut tr = PaneTree::single_empty();
        assert_eq!(
            tr.drop_on_edge(t(1), 0, Edge::Left, true),
            Ok(EdgeDrop::Applied { focused: 0 })
        );
        assert_eq!(tr.panes(), vec![Some(t(1)), None]);
    }

    #[test]
    fn a_missing_target_is_refused() {
        let mut tr = PaneTree::single_empty();
        assert_eq!(tr.drop_on_edge(t(1), 5, Edge::Left, true), Err(DropRefusal::NoSuchPane));
    }
}
