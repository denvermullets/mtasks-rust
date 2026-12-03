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

use super::panel::{Dock, MIN_TRACK, PANE_GAP};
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

// --- layout (rects per Dock) ---

/// A rectangle in panel-body pixels, origin at the body's top-left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// A screen direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenAxis {
    Horizontal,
    Vertical,
}

/// Where a split sits in the tree: child indices from the root (empty = root).
pub type SplitPath = Vec<usize>;

/// One Pane's place on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneRect {
    /// Position in tree (reading) order, same as `PaneTree::panes()`.
    pub index: usize,
    pub terminal: Option<TerminalId>,
    pub rect: Rect,
}

/// The gap between two siblings of a split, as a draggable strip.
#[derive(Debug, Clone, PartialEq)]
pub struct DividerRect {
    /// The split this divider belongs to.
    pub split: SplitPath,
    /// Sits after child `after` (and before `after + 1`).
    pub after: usize,
    /// Which way the split lays out, so a drag reads the matching pointer axis.
    pub axis: ScreenAxis,
    /// The hit rect: the full gap, spanning the split's cross extent.
    pub rect: Rect,
}

/// Every Pane and divider rect of a tree.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TreeLayout {
    pub panes: Vec<PaneRect>,
    pub dividers: Vec<DividerRect>,
}

/// Which screen axis a split on `axis` runs, on `dock` (ADR 0005): along is
/// left to right on a bottom Dock and top to bottom on a side Dock. Anything
/// that is not `Bottom` is a side Dock, so a `Left` variant needs no change here.
pub fn screen_axis(axis: SplitAxis, dock: Dock) -> ScreenAxis {
    let along_horizontal = matches!(dock, Dock::Bottom);
    match (axis, along_horizontal) {
        (SplitAxis::Along, true) | (SplitAxis::Across, false) => ScreenAxis::Horizontal,
        _ => ScreenAxis::Vertical,
    }
}

/// A weight that can be laid out: finite and positive, else even (1.0).
fn usable(w: f32) -> f32 {
    if w.is_finite() && w > 0.0 { w } else { 1.0 }
}

/// Pixels each child gets along a split's axis from `total`, gaps left out.
fn track_sizes(children: &[Child], total: f32) -> Vec<f32> {
    let room = (total - PANE_GAP * (children.len() - 1) as f32).max(0.0);
    let sum: f32 = children.iter().map(|c| usable(c.weight)).sum();
    children.iter().map(|c| room * usable(c.weight) / sum).collect()
}

fn lay_out(node: &PaneNode, r: Rect, dock: Dock, path: &mut SplitPath, out: &mut TreeLayout) {
    match node {
        PaneNode::Pane(t) => {
            out.panes.push(PaneRect { index: out.panes.len(), terminal: *t, rect: r })
        }
        PaneNode::Split { axis, children } => {
            let sa = screen_axis(*axis, dock);
            let total = if sa == ScreenAxis::Horizontal { r.w } else { r.h };
            let mut at = if sa == ScreenAxis::Horizontal { r.x } else { r.y };
            let n = children.len();
            for (i, (c, size)) in children.iter().zip(track_sizes(children, total)).enumerate() {
                let (cr, gap) = match sa {
                    ScreenAxis::Horizontal => (
                        Rect { x: at, w: size, ..r },
                        Rect { x: at + size, w: PANE_GAP, ..r },
                    ),
                    ScreenAxis::Vertical => (
                        Rect { y: at, h: size, ..r },
                        Rect { y: at + size, h: PANE_GAP, ..r },
                    ),
                };
                path.push(i);
                lay_out(&c.node, cr, dock, path, out);
                path.pop();
                if i + 1 < n {
                    out.dividers.push(DividerRect {
                        split: path.clone(),
                        after: i,
                        axis: sa,
                        rect: gap,
                    });
                }
                at += size + PANE_GAP;
            }
        }
    }
}

impl PaneTree {
    /// Where every Pane and divider goes in a panel body of `size` (w, h) on
    /// `dock`. Weights scale proportionally, so resizing the body just calls
    /// this again; there is no minimum (the "too small" notice reads the sizes).
    pub fn layout(&self, size: (f32, f32), dock: Dock) -> TreeLayout {
        let mut out = TreeLayout::default();
        let body = Rect { x: 0.0, y: 0.0, w: size.0.max(0.0), h: size.1.max(0.0) };
        lay_out(&self.root, body, dock, &mut Vec::new(), &mut out);
        out
    }
}

// --- divider drag and reset ---

/// The split at `path` and the pixel extent it lays out along, in a body of `size`.
fn split_at<'a>(
    root: &'a PaneNode,
    size: (f32, f32),
    dock: Dock,
    path: &[usize],
) -> Option<(&'a [Child], f32)> {
    let (mut node, mut w, mut h) = (root, size.0.max(0.0), size.1.max(0.0));
    for &i in path {
        let PaneNode::Split { axis, children } = node else { return None };
        let horizontal = screen_axis(*axis, dock) == ScreenAxis::Horizontal;
        let sizes = track_sizes(children, if horizontal { w } else { h });
        if horizontal { w = *sizes.get(i)? } else { h = *sizes.get(i)? }
        node = &children.get(i)?.node;
    }
    let PaneNode::Split { axis, children } = node else { return None };
    let total = if screen_axis(*axis, dock) == ScreenAxis::Horizontal { w } else { h };
    Some((children, total))
}

fn split_children_mut<'a>(root: &'a mut PaneNode, path: &[usize]) -> Option<&'a mut Vec<Child>> {
    let mut node = root;
    for &i in path {
        let PaneNode::Split { children, .. } = node else { return None };
        node = &mut children.get_mut(i)?.node;
    }
    match node {
        PaneNode::Split { children, .. } => Some(children),
        PaneNode::Pane(_) => None,
    }
}

impl PaneTree {
    /// The tree after the divider after child `after` of the split at `split`
    /// moved `delta` pixels (right or down is positive) from where it is now,
    /// in a body of `size` on `dock`. Only the two children beside it change
    /// (a nested split rescales as a whole). Neither goes under `MIN_TRACK`,
    /// or half the pair when the pair is smaller than two tracks. A path or
    /// index that doesn't name a divider returns the tree unchanged.
    pub fn drag_divider(
        &self,
        size: (f32, f32),
        dock: Dock,
        split: &[usize],
        after: usize,
        delta: f32,
    ) -> PaneTree {
        let mut out = self.clone();
        let Some((children, total)) = split_at(&self.root, size, dock, split) else { return out };
        if after + 1 >= children.len() {
            return out;
        }
        let tracks = track_sizes(children, total);
        let pair = tracks[after] + tracks[after + 1];
        if pair <= 0.0 || !delta.is_finite() {
            return out;
        }
        let min = MIN_TRACK.min(pair / 2.0);
        let first = (tracks[after] + delta).clamp(min, pair - min);
        let kids = split_children_mut(&mut out.root, split).expect("path was just resolved");
        let sum = usable(kids[after].weight) + usable(kids[after + 1].weight);
        kids[after].weight = sum * first / pair;
        kids[after + 1].weight = sum - kids[after].weight;
        out
    }

    /// The tree with the split at `split` made even again (the double-click
    /// reset): all its children's weights equal. Nested splits keep theirs.
    /// An unknown path returns the tree unchanged.
    pub fn reset_split(&self, split: &[usize]) -> PaneTree {
        let mut out = self.clone();
        if let Some(kids) = split_children_mut(&mut out.root, split) {
            for c in kids {
                c.weight = 1.0;
            }
        }
        out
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
mod layout_tests {
    use super::*;

    fn leaf(w: f32) -> Child {
        Child { weight: w, node: PaneNode::empty() }
    }
    fn split(axis: SplitAxis, weight: f32, children: Vec<Child>) -> Child {
        Child { weight, node: PaneNode::Split { axis, children } }
    }
    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    fn rects(t: &PaneTree, size: (f32, f32), dock: Dock) -> Vec<Rect> {
        t.layout(size, dock).panes.iter().map(|p| p.rect).collect()
    }
    /// 2x2: along of two, each an across of two.
    fn grid() -> PaneTree {
        let col = |w| split(SplitAxis::Across, w, vec![leaf(1.0), leaf(1.0)]);
        PaneTree {
            root: PaneNode::Split { axis: SplitAxis::Along, children: vec![col(1.0), col(1.0)] },
        }
    }
    fn two(weights: (f32, f32)) -> PaneTree {
        PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![leaf(weights.0), leaf(weights.1)],
            },
        }
    }

    #[test]
    fn a_single_pane_fills_the_body() {
        let l = PaneTree::single_empty().layout((300.0, 200.0), Dock::Bottom);
        assert_eq!(l.panes[0].rect, r(0.0, 0.0, 300.0, 200.0));
        assert!(l.dividers.is_empty());
    }

    #[test]
    fn along_runs_left_to_right_on_a_bottom_dock() {
        let l = two((1.0, 3.0)).layout((408.0, 100.0), Dock::Bottom);
        assert_eq!(l.panes[0].rect, r(0.0, 0.0, 100.0, 100.0));
        assert_eq!(l.panes[1].rect, r(108.0, 0.0, 300.0, 100.0));
        assert_eq!(l.dividers.len(), 1);
        assert_eq!(l.dividers[0].rect, r(100.0, 0.0, 8.0, 100.0));
        assert_eq!(l.dividers[0].axis, ScreenAxis::Horizontal);
        assert_eq!((l.dividers[0].split.len(), l.dividers[0].after), (0, 0));
    }

    #[test]
    fn along_runs_top_to_bottom_on_a_right_dock() {
        let l = two((1.0, 3.0)).layout((100.0, 408.0), Dock::Right);
        assert_eq!(l.panes[0].rect, r(0.0, 0.0, 100.0, 100.0));
        assert_eq!(l.panes[1].rect, r(0.0, 108.0, 100.0, 300.0));
        assert_eq!(l.dividers[0].rect, r(0.0, 100.0, 100.0, 8.0));
        assert_eq!(l.dividers[0].axis, ScreenAxis::Vertical);
    }

    #[test]
    fn a_two_by_two_on_a_bottom_dock() {
        let got = rects(&grid(), (408.0, 208.0), Dock::Bottom);
        assert_eq!(
            got,
            vec![
                r(0.0, 0.0, 200.0, 100.0),
                r(0.0, 108.0, 200.0, 100.0),
                r(208.0, 0.0, 200.0, 100.0),
                r(208.0, 108.0, 200.0, 100.0),
            ]
        );
        let l = grid().layout((408.0, 208.0), Dock::Bottom);
        // One between the columns, one inside each column.
        assert_eq!(l.dividers.len(), 3);
        assert_eq!(l.dividers[0].rect, r(0.0, 100.0, 200.0, 8.0));
        assert_eq!(l.dividers[0].split, vec![0]);
        assert_eq!(l.dividers[1].rect, r(200.0, 0.0, 8.0, 208.0));
        assert!(l.dividers[1].split.is_empty());
        assert_eq!(l.dividers[2].rect, r(208.0, 100.0, 200.0, 8.0));
        assert_eq!(l.dividers[2].split, vec![1]);
    }

    #[test]
    fn a_two_by_two_on_a_side_dock_is_sideways() {
        let got = rects(&grid(), (208.0, 408.0), Dock::Right);
        assert_eq!(
            got,
            vec![
                r(0.0, 0.0, 100.0, 200.0),
                r(108.0, 0.0, 100.0, 200.0),
                r(0.0, 208.0, 100.0, 200.0),
                r(108.0, 208.0, 100.0, 200.0),
            ]
        );
    }

    #[test]
    fn panes_scale_proportionally_with_the_body_and_have_no_minimum() {
        let t = two((1.0, 3.0));
        let big = rects(&t, (808.0, 100.0), Dock::Bottom);
        assert_eq!((big[0].w, big[1].w), (200.0, 600.0));
        let tiny = rects(&t, (28.0, 100.0), Dock::Bottom);
        assert_eq!((tiny[0].w, tiny[1].w), (5.0, 15.0));
        let none = rects(&t, (4.0, 100.0), Dock::Bottom);
        assert_eq!((none[0].w, none[1].w), (0.0, 0.0));
    }

    #[test]
    fn unusable_weights_lay_out_as_even() {
        let got = rects(&two((0.0, f32::NAN)), (208.0, 50.0), Dock::Bottom);
        assert_eq!((got[0].w, got[1].w), (100.0, 100.0));
    }

    #[test]
    fn panes_carry_their_terminal_and_reading_order() {
        let t = PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![
                    Child { weight: 1.0, node: PaneNode::filled(TerminalId(5)) },
                    leaf(1.0),
                ],
            },
        };
        let l = t.layout((208.0, 50.0), Dock::Bottom);
        assert_eq!((l.panes[0].index, l.panes[0].terminal), (0, Some(TerminalId(5))));
        assert_eq!((l.panes[1].index, l.panes[1].terminal), (1, None));
    }
}

#[cfg(test)]
mod drag_tests {
    use super::*;

    fn leaf() -> Child {
        Child { weight: 1.0, node: PaneNode::empty() }
    }
    fn row(n: usize) -> PaneTree {
        PaneTree {
            root: PaneNode::Split { axis: SplitAxis::Along, children: vec![leaf(); n] },
        }
    }
    fn widths(t: &PaneTree, size: (f32, f32), dock: Dock) -> Vec<f32> {
        let horizontal = dock == Dock::Bottom;
        t.layout(size, dock).panes.iter().map(|p| if horizontal { p.rect.w } else { p.rect.h }).collect()
    }
    fn near(got: Vec<f32>, want: &[f32]) {
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.01), "{got:?} != {want:?}");
    }

    #[test]
    fn a_drag_moves_size_between_its_two_children_only() {
        let t = row(3);
        let size = (316.0, 50.0);
        near(widths(&t, size, Dock::Bottom), &[100.0, 100.0, 100.0]);
        let d = t.drag_divider(size, Dock::Bottom, &[], 0, 30.0);
        near(widths(&d, size, Dock::Bottom), &[130.0, 70.0, 100.0]);
    }

    #[test]
    fn a_drag_clamps_at_the_minimum_track() {
        let t = row(3);
        let size = (316.0, 50.0);
        let d = t.drag_divider(size, Dock::Bottom, &[], 1, 500.0);
        near(widths(&d, size, Dock::Bottom), &[100.0, 140.0, MIN_TRACK]);
        let d = t.drag_divider(size, Dock::Bottom, &[], 1, -500.0);
        near(widths(&d, size, Dock::Bottom), &[100.0, MIN_TRACK, 140.0]);
    }

    #[test]
    fn a_pair_smaller_than_two_tracks_clamps_at_half() {
        let t = row(2);
        let size = (100.0, 50.0); // 92 px of room, pair of 92 < 120
        let d = t.drag_divider(size, Dock::Bottom, &[], 0, 50.0);
        near(widths(&d, size, Dock::Bottom), &[46.0, 46.0]);
    }

    #[test]
    fn there_is_no_divider_after_the_last_child_or_off_the_tree() {
        let t = row(3);
        let size = (316.0, 50.0);
        assert_eq!(t.drag_divider(size, Dock::Bottom, &[], 2, 10.0), t);
        assert_eq!(t.drag_divider(size, Dock::Bottom, &[0], 0, 10.0), t);
    }

    #[test]
    fn a_drag_keeps_its_share_as_the_body_resizes() {
        let t = row(2).drag_divider((408.0, 50.0), Dock::Bottom, &[], 0, 100.0);
        near(widths(&t, (408.0, 50.0), Dock::Bottom), &[300.0, 100.0]);
        near(widths(&t, (808.0, 50.0), Dock::Bottom), &[600.0, 200.0]);
    }

    #[test]
    fn a_drag_on_a_side_dock_reads_the_height() {
        let t = row(2);
        let size = (50.0, 408.0);
        let d = t.drag_divider(size, Dock::Right, &[], 0, 100.0);
        near(widths(&d, size, Dock::Right), &[300.0, 100.0]);
    }

    #[test]
    fn a_nested_split_is_dragged_by_its_own_extent_and_a_neighbour_rescales_whole() {
        // Along [ pane | across [pane, pane] ] on a bottom Dock, 208 wide, 208 tall.
        let inner = PaneNode::Split { axis: SplitAxis::Across, children: vec![leaf(), leaf()] };
        let t = PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![leaf(), Child { weight: 1.0, node: inner }],
            },
        };
        let size = (208.0, 208.0);
        // Drag the inner divider (vertical axis, 100 + 100 tall).
        let d = t.drag_divider(size, Dock::Bottom, &[1], 0, 20.0);
        let rs = d.layout(size, Dock::Bottom).panes;
        near(vec![rs[0].rect.h, rs[1].rect.h, rs[2].rect.h], &[208.0, 120.0, 80.0]);
        // Drag the outer divider: the nested split scales as a whole.
        let d = t.drag_divider(size, Dock::Bottom, &[], 0, 40.0);
        let rs = d.layout(size, Dock::Bottom).panes;
        near(vec![rs[0].rect.w, rs[1].rect.w, rs[2].rect.w], &[140.0, 60.0, 60.0]);
    }

    #[test]
    fn reset_evens_that_split_only() {
        let mut t = row(3).drag_divider((316.0, 50.0), Dock::Bottom, &[], 0, 30.0);
        if let PaneNode::Split { children, .. } = &mut t.root {
            children[2].node = PaneNode::Split {
                axis: SplitAxis::Across,
                children: vec![
                    Child { weight: 3.0, node: PaneNode::empty() },
                    Child { weight: 1.0, node: PaneNode::empty() },
                ],
            };
        }
        let r = t.reset_split(&[]);
        let PaneNode::Split { children, .. } = &r.root else { panic!() };
        assert!(children.iter().all(|c| c.weight == 1.0));
        let PaneNode::Split { children: inner, .. } = &children[2].node else { panic!() };
        assert_eq!((inner[0].weight, inner[1].weight), (3.0, 1.0));
        assert_eq!(t.reset_split(&[0]), t);
    }
}
