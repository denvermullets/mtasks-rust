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

/// What a Claude pane shows: the tab's focused Claude session (`Following`)
/// or one session by id (`Pinned`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudePane {
    Following,
    Pinned(String),
}

/// What a Pane holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneContent {
    Empty,
    Terminal(TerminalId),
    Claude(ClaudePane),
}

impl PaneContent {
    /// The Terminal held, if it is one.
    pub fn terminal(&self) -> Option<TerminalId> {
        match self {
            Self::Terminal(id) => Some(*id),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub fn is_claude(&self) -> bool {
        matches!(self, Self::Claude(_))
    }

    /// A Terminal, or empty for `None`.
    pub fn from_terminal(id: Option<TerminalId>) -> Self {
        id.map_or(Self::Empty, Self::Terminal)
    }
}

/// One node: a Pane or a split.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneNode {
    /// A Pane: empty, a Terminal, or a Claude pane.
    Pane(PaneContent),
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
        Self::Pane(PaneContent::Empty)
    }

    /// A Pane holding `id`.
    pub fn filled(id: TerminalId) -> Self {
        Self::Pane(PaneContent::Terminal(id))
    }

    /// A Pane holding a Claude pane.
    pub fn claude(c: ClaudePane) -> Self {
        Self::Pane(PaneContent::Claude(c))
    }

    fn collect_panes(&self, out: &mut Vec<PaneContent>) {
        match self {
            Self::Pane(t) => out.push(t.clone()),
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

    /// Every Pane's content in reading order (depth-first, children in order).
    /// The index here is the Pane's position in tree order.
    pub fn contents(&self) -> Vec<PaneContent> {
        let mut v = Vec::new();
        self.root.collect_panes(&mut v);
        v
    }

    /// Every Pane's Terminal in reading order; `None` is a Pane with no
    /// Terminal (empty, or a Claude pane: use `contents` to tell them apart).
    pub fn panes(&self) -> Vec<Option<TerminalId>> {
        self.contents().iter().map(PaneContent::terminal).collect()
    }

    /// The Claude panes, with their tree-order positions.
    pub fn claude_panes(&self) -> Vec<(usize, ClaudePane)> {
        self.contents()
            .into_iter()
            .enumerate()
            .filter_map(|(i, c)| match c {
                PaneContent::Claude(p) => Some((i, p)),
                _ => None,
            })
            .collect()
    }

    /// Position of the following Claude pane, if the tree has one.
    pub fn following_position(&self) -> Option<usize> {
        self.claude_panes().into_iter().find(|(_, c)| *c == ClaudePane::Following).map(|(i, _)| i)
    }

    /// Number of Panes, empty ones included.
    pub fn pane_count(&self) -> usize {
        self.root.count_panes()
    }
}

// --- layout (rects per Dock) ---

/// The one rectangle type (`window_arrangement::Rect`). In this module it is in
/// panel-body pixels, origin at the body's top-left; elsewhere it is in window
/// points.
pub use crate::window_arrangement::Rect;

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
            out.panes.push(PaneRect { index: out.panes.len(), terminal: t.terminal(), rect: r })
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
// {"claude": null} (following) | {"claude": "<session id>"} (pinned)
// {"split": "along"|"across", "children": [{"weight": f32, "node": <node>}, ..]}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum NodeJson {
    Split(SplitJson),
    Pane(PaneJson),
    Claude(ClaudeJson),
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

/// `{"claude": null}` is a following Claude pane, `{"claude": "<session id>"}`
/// one pinned to that session.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaudeJson {
    #[serde(deserialize_with = "Option::deserialize")]
    claude: Option<String>,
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
        PaneNode::Pane(PaneContent::Claude(c)) => NodeJson::Claude(ClaudeJson {
            claude: match c {
                ClaudePane::Following => None,
                ClaudePane::Pinned(id) => Some(id.clone()),
            },
        }),
        PaneNode::Pane(t) => NodeJson::Pane(PaneJson { pane: t.terminal().and_then(key_of) }),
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
        NodeJson::Pane(PaneJson { pane }) => {
            Ok(PaneNode::Pane(PaneContent::from_terminal(pane.and_then(|k| id_of(&k)))))
        }
        NodeJson::Claude(ClaudeJson { claude }) => Ok(PaneNode::claude(match claude {
            None => ClaudePane::Following,
            Some(id) => ClaudePane::Pinned(id),
        })),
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

/// Test fixtures: one Pane ("single"), two side by side ("columns") or two
/// by two ("grid"), filled from `panes` row by row. `cols` and `rows` are the
/// split weights.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub fn shape(name: &str, panes: [Option<TerminalId>; MAX_PANES], cols: [f32; 2], rows: [f32; 2]) -> PaneTree {
        let pane = |slot: usize| PaneNode::Pane(PaneContent::from_terminal(panes[slot]));
        let along = |a: PaneNode, b: PaneNode| PaneNode::Split {
            axis: SplitAxis::Along,
            children: vec![Child { weight: cols[0], node: a }, Child { weight: cols[1], node: b }],
        };
        let root = match name {
            "single" => pane(0),
            "columns" => along(pane(0), pane(1)),
            "grid" => PaneNode::Split {
                axis: SplitAxis::Across,
                children: vec![
                    Child { weight: rows[0], node: along(pane(0), pane(1)) },
                    Child { weight: rows[1], node: along(pane(2), pane(3)) },
                ],
            },
            other => panic!("no fixture shape {other}"),
        };
        PaneTree { root }
    }

    /// `shape` with even weights, as stored JSON holding record `keys`.
    pub fn shape_json(name: &str, keys: [Option<&str>; MAX_PANES]) -> String {
        let ids = std::array::from_fn(|slot| keys[slot].map(|_| TerminalId(slot as u64)));
        shape(name, ids, [1.0; 2], [1.0; 2]).to_json(|id| keys[id.0 as usize].map(str::to_string))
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
/// 7. a parked group left with one Pane dissolves (its Terminal goes on its own);
/// 8. only the first following Claude pane of the Tab (showing tree first, then
///    groups) stays; later ones are removed like an unknown key. Pinned Claude
///    panes are never limited.
///
/// Idempotent: the output, written with `to_json` and fed back, is unchanged.
pub fn normalize(
    showing: StoredTree<'_>,
    groups: &[StoredTree<'_>],
    id_of: impl Fn(&str) -> Option<TerminalId>,
) -> Normalized {
    let mut placed = std::collections::HashSet::new();
    let mut following = false;
    let mut on_their_own = Vec::new();
    let mut one = |stored: &StoredTree<'_>| {
        normalize_one(stored, &id_of, &mut placed, &mut following, &mut on_their_own)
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
    /// A Claude pane: `None` follows, `Some` is pinned to that session id.
    Claude(Option<String>),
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
    } else if let Some(c) = o.get("claude") {
        match c {
            serde_json::Value::Null => Some(RawNode::Claude(None)),
            serde_json::Value::String(id) => Some(RawNode::Claude(Some(id.clone()))),
            _ => None,
        }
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
    following: &mut bool,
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
    let node = prune_unplaceable(raw, id_of, placed, following).unwrap_or(PaneNode::Split {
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
    following: &mut bool,
) -> Option<PaneNode> {
    match raw {
        RawNode::Pane(None) => Some(PaneNode::empty()),
        RawNode::Claude(Some(session)) => Some(PaneNode::claude(ClaudePane::Pinned(session))),
        RawNode::Claude(None) => {
            let first = !std::mem::replace(following, true);
            first.then(|| PaneNode::claude(ClaudePane::Following))
        }
        RawNode::Pane(Some(key)) => {
            let id = id_of(&key)?;
            placed.insert(id).then(|| PaneNode::filled(id))
        }
        RawNode::Split { axis, children } => Some(PaneNode::Split {
            axis,
            children: children
                .into_iter()
                .filter_map(|(weight, n)| {
                    Some(Child { weight, node: prune_unplaceable(n, id_of, placed, following)? })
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
                overflow.extend(t.terminal());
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
    // Collapse each child first (dropping empty splits), then lift same-axis ones.
    let mut out: Vec<Child> = children
        .into_iter()
        .filter_map(|c| collapse_split(c.node).map(|node| Child { weight: c.weight, node }))
        .collect();
    flatten_same_axis(axis, &mut out);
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
) -> Option<&'a mut PaneContent> {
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
        let panes = self.contents();
        let n = panes.len();
        (1..=n)
            .map(|step| if forward { (focused + step) % n } else { (focused % n + n - step % n) % n })
            .find(|&i| !panes[i].is_empty())
    }

    /// The Pane a new Terminal goes in: the first empty one, else `focused`
    /// (clamped), else (it being a Claude pane) the first Terminal's.
    pub fn slot_for_new(&self, focused: usize) -> usize {
        let panes = self.contents();
        let focused = focused.min(panes.len() - 1);
        panes
            .iter()
            .position(PaneContent::is_empty)
            .or_else(|| (!panes[focused].is_claude()).then_some(focused))
            .or_else(|| panes.iter().position(|p| p.terminal().is_some()))
            .unwrap_or(focused)
    }

    /// Put `id` in the first empty Pane in tree order; with none, in the Pane
    /// at `focused` (clamped to the last Pane), reporting what it displaced. A
    /// Claude pane is not displaced while a Terminal's Pane can be: when
    /// `focused` is one, the first Terminal Pane takes the new Terminal.
    pub fn place_new(&mut self, id: TerminalId, focused: usize) -> Placement {
        let pane = self.slot_for_new(focused);
        let slot= pane_slot_mut(&mut self.root, pane, &mut 0).expect("index is in range");
        let displaced = std::mem::replace(slot, PaneContent::Terminal(id)).terminal();
        Placement { pane, displaced }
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
    flatten_same_axis(*axis, children);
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

/// Flatten children that are splits on `axis` into the list, via the shared
/// `merge_same_axis`. The one same-axis lift loop: remove and `collapse_split`
/// (normalize) both call it.
fn flatten_same_axis(axis: SplitAxis, children: &mut Vec<Child>) {
    for c in std::mem::take(children) {
        match c.node {
            PaneNode::Split { axis: a, children: inner } if a == axis => {
                children.extend(merge_same_axis(c.weight, inner));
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
        let panes = self.contents();
        let Some(there) = panes.get(target).cloned() else {
            return Err(DropRefusal::NoSuchPane);
        };
        match self.position_of_terminal(x) {
            Some(from) if from == target => Err(DropRefusal::AlreadyHere),
            Some(from) => {
                set_nth_pane(&mut self.root, from, there);
                set_nth_pane(&mut self.root, target, PaneContent::Terminal(x));
                Ok(CentreDrop::Swapped)
            }
            None => {
                set_nth_pane(&mut self.root, target, PaneContent::Terminal(x));
                Ok(CentreDrop::Replaced { displaced: there.terminal() })
            }
        }
    }
}

impl PaneTree {
    /// Replace the content of the Pane at tree-order `at`. A no-op past the end.
    pub fn set_pane(&mut self, at: usize, content: PaneContent) {
        set_nth_pane(&mut self.root, at, content);
    }
}

/// Set the `n`th Pane's content. A no-op if `n` is out of range.
fn set_nth_pane(node: &mut PaneNode, n: usize, value: PaneContent) {
    fn go(node: &mut PaneNode, n: &mut usize, value: &PaneContent) -> bool {
        match node {
            PaneNode::Pane(t) => {
                if *n == 0 {
                    *t = value.clone();
                    return true;
                }
                *n -= 1;
                false
            }
            PaneNode::Split { children, .. } => children.iter_mut().any(|c| go(&mut c.node, n, value)),
        }
    }
    let mut n = n;
    go(node, &mut n, &value);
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

// --- drop-zone hit test ---

/// Share of a Pane's width/height each edge band takes.
pub const EDGE_BAND: f32 = 0.25;

/// Which part of a Pane the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropZone {
    Centre,
    Edge(Edge),
}

/// What a valid drop would do (the chip's label).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropKind {
    /// Centre, the Terminal is showing elsewhere: "⇄ Swap".
    Swap,
    /// Centre, the Terminal isn't showing: "⇄ Show here".
    ShowHere,
    /// Edge: a new Pane opens on that edge.
    Split(Edge),
}

impl DropKind {
    /// The label shown while hovering.
    pub fn label(self) -> &'static str {
        match self {
            DropKind::Swap => "⇄ Swap",
            DropKind::ShowHere => "⇄ Show here",
            DropKind::Split(_) => "Split",
        }
    }
}

impl DropRefusal {
    /// The reason shown in the red tint.
    pub fn reason(self) -> &'static str {
        match self {
            DropRefusal::AlreadyHere => "Already here",
            DropRefusal::FourPanes => "Four panes is the most",
            DropRefusal::NoSuchPane => "No such pane",
        }
    }
}

/// The hit test's answer: a Pane, the zone, and whether releasing there works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DropTarget {
    /// Tree-order position of the Pane (as `drop_on_centre`/`drop_on_edge` take).
    pub pane: usize,
    pub zone: DropZone,
    pub verdict: Result<DropKind, DropRefusal>,
}

/// The zone of `rect` the point is in, or `None` outside it. Each edge band is
/// the outer `EDGE_BAND` of the width (left/right) or height (top/bottom); in
/// overlaps the nearest edge wins (ties: Top, Bottom, Left, Right). With
/// `edges == false` the whole rect is the centre.
pub fn zone_in(rect: Rect, px: f32, py: f32, edges: bool) -> Option<DropZone> {
    if !rect.contains(px, py) {
        return None;
    }
    if !edges {
        return Some(DropZone::Centre);
    }
    let (bw, bh) = (rect.w * EDGE_BAND, rect.h * EDGE_BAND);
    let candidates = [
        (Edge::Top, py - rect.y, bh),
        (Edge::Bottom, rect.y + rect.h - py, bh),
        (Edge::Left, px - rect.x, bw),
        (Edge::Right, rect.x + rect.w - px, bw),
    ];
    let mut best: Option<(Edge, f32)> = None;
    for (edge, dist, band) in candidates {
        if dist < band && best.map_or(true, |(_, d)| dist < d) {
            best = Some((edge, dist));
        }
    }
    Some(best.map_or(DropZone::Centre, |(e, _)| DropZone::Edge(e)))
}

impl PaneTree {
    /// Whether dropping `x` on `zone` of Pane `target` would work, decided by
    /// running the real drop on a clone so the verdict never disagrees with
    /// release.
    pub fn drop_verdict(
        &self,
        x: TerminalId,
        target: usize,
        zone: DropZone,
        dock: Dock,
    ) -> Result<DropKind, DropRefusal> {
        let mut probe = self.clone();
        match zone {
            DropZone::Centre => probe.drop_on_centre(x, target).map(|d| match d {
                CentreDrop::Swapped => DropKind::Swap,
                CentreDrop::Replaced { .. } => DropKind::ShowHere,
            }),
            DropZone::Edge(edge) => {
                let along_horizontal = screen_axis(SplitAxis::Along, dock) == ScreenAxis::Horizontal;
                probe
                    .drop_on_edge(x, target, edge, along_horizontal)
                    .map(|_| DropKind::Split(edge))
            }
        }
    }

    /// Which drop target the pointer (panel-body pixels, same space as
    /// `layout`) is over while dragging Terminal `x`; `None` outside every Pane
    /// (gaps included). Edge bands are always offered; one that would make a
    /// fifth Pane carries `Err(FourPanes)` (the Terminal's own move within four
    /// Panes stays valid), while centres still swap or show here.
    pub fn hit_test(
        &self,
        size: (f32, f32),
        dock: Dock,
        pointer: (f32, f32),
        x: TerminalId,
    ) -> Option<DropTarget> {
        self.layout(size, dock).panes.iter().find_map(|p| {
            let zone = zone_in(p.rect, pointer.0, pointer.1, true)?;
            Some(DropTarget { pane: p.index, zone, verdict: self.drop_verdict(x, p.index, zone, dock) })
        })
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

#[cfg(test)]
mod focus_tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn tree(slots: &[Option<u64>]) -> PaneTree {
        let children = slots
            .iter()
            .map(|s| Child { weight: 1.0, node: PaneNode::Pane(PaneContent::from_terminal(s.map(t))) })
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

#[cfg(test)]
mod hit_test_tests {
    use super::*;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    fn many(n: u64) -> PaneTree {
        PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: (1..=n).map(|i| Child { weight: 1.0, node: PaneNode::filled(t(i)) }).collect(),
            },
        }
    }

    #[test]
    fn bands_are_the_outer_quarter() {
        let rc = r(0.0, 0.0, 100.0, 80.0);
        assert_eq!(zone_in(rc, 10.0, 40.0, true), Some(DropZone::Edge(Edge::Left)));
        assert_eq!(zone_in(rc, 90.0, 40.0, true), Some(DropZone::Edge(Edge::Right)));
        assert_eq!(zone_in(rc, 50.0, 10.0, true), Some(DropZone::Edge(Edge::Top)));
        assert_eq!(zone_in(rc, 50.0, 70.0, true), Some(DropZone::Edge(Edge::Bottom)));
        assert_eq!(zone_in(rc, 50.0, 40.0, true), Some(DropZone::Centre));
        assert_eq!(zone_in(rc, 24.9, 40.0, true), Some(DropZone::Edge(Edge::Left)));
        assert_eq!(zone_in(rc, 25.0, 40.0, true), Some(DropZone::Centre));
        assert_eq!(zone_in(rc, 50.0, 19.9, true), Some(DropZone::Edge(Edge::Top)));
        assert_eq!(zone_in(rc, 50.0, 20.0, true), Some(DropZone::Centre));
    }

    #[test]
    fn corners_go_to_the_nearest_edge() {
        let rc = r(0.0, 0.0, 100.0, 80.0);
        assert_eq!(zone_in(rc, 5.0, 15.0, true), Some(DropZone::Edge(Edge::Left)));
        assert_eq!(zone_in(rc, 15.0, 5.0, true), Some(DropZone::Edge(Edge::Top)));
        assert_eq!(zone_in(rc, 95.0, 70.0, true), Some(DropZone::Edge(Edge::Right)));
        assert_eq!(zone_in(rc, 80.0, 75.0, true), Some(DropZone::Edge(Edge::Bottom)));
        // Exact tie in the corner is deterministic: Top before the sides.
        assert_eq!(zone_in(rc, 5.0, 5.0, true), Some(DropZone::Edge(Edge::Top)));
    }

    #[test]
    fn outside_is_none() {
        let rc = r(10.0, 10.0, 100.0, 80.0);
        assert_eq!(zone_in(rc, 9.9, 50.0, true), None);
        assert_eq!(zone_in(rc, 110.0, 50.0, true), None);
        let tr = many(2);
        assert_eq!(tr.hit_test((200.0, 100.0), Dock::Bottom, (-5.0, 50.0), t(1)), None);
        assert_eq!(tr.hit_test((200.0, 100.0), Dock::Bottom, (50.0, 500.0), t(1)), None);
    }

    #[test]
    fn four_panes_offer_edges_as_refused_and_centres_as_before() {
        let tr = many(4);
        let size = (400.0, 100.0);
        let layout = tr.layout(size, Dock::Bottom);
        for p in &layout.panes {
            let at = |x: f32, y: f32| tr.hit_test(size, Dock::Bottom, (x, y), t(9)).unwrap();
            let centre = at(p.rect.x + p.rect.w / 2.0, p.rect.y + p.rect.h / 2.0);
            assert_eq!((centre.zone, centre.pane), (DropZone::Centre, p.index));
            assert_eq!(centre.verdict, Ok(DropKind::ShowHere));
            let edge = at(p.rect.x + 1.0, p.rect.y + p.rect.h / 2.0);
            assert_eq!(edge.zone, DropZone::Edge(Edge::Left));
            assert_eq!(edge.verdict, Err(DropRefusal::FourPanes));
        }
        // A Terminal already showing can still move to another Pane's edge.
        let moved = tr.hit_test(size, Dock::Bottom, (layout.panes[3].rect.x + 1.0, 50.0), t(1)).unwrap();
        assert_eq!(moved.zone, DropZone::Edge(Edge::Left));
        assert!(moved.verdict.is_ok(), "{:?}", moved.verdict);
    }

    #[test]
    fn own_pane_is_already_here() {
        let tr = many(2);
        let l = tr.layout((200.0, 100.0), Dock::Bottom);
        let own = &l.panes[0].rect;
        let c = tr.hit_test((200.0, 100.0), Dock::Bottom, (own.x + own.w / 2.0, 50.0), t(1)).unwrap();
        assert_eq!(c.verdict, Err(DropRefusal::AlreadyHere));
        let e = tr.hit_test((200.0, 100.0), Dock::Bottom, (own.x + 1.0, 50.0), t(1)).unwrap();
        assert_eq!(e.zone, DropZone::Edge(Edge::Left));
        assert_eq!(e.verdict, Err(DropRefusal::AlreadyHere));
    }

    #[test]
    fn centre_says_swap_or_show_here() {
        let tr = many(2);
        let l = tr.layout((200.0, 100.0), Dock::Bottom);
        let other = &l.panes[1].rect;
        let mid = (other.x + other.w / 2.0, 50.0);
        assert_eq!(tr.hit_test((200.0, 100.0), Dock::Bottom, mid, t(1)).unwrap().verdict, Ok(DropKind::Swap));
        assert_eq!(tr.hit_test((200.0, 100.0), Dock::Bottom, mid, t(7)).unwrap().verdict, Ok(DropKind::ShowHere));
        assert_eq!(DropKind::Swap.label(), "⇄ Swap");
        assert_eq!(DropKind::ShowHere.label(), "⇄ Show here");
    }

    #[test]
    fn a_fifth_pane_is_refused_with_its_reason() {
        let tr = many(4);
        let v = tr.drop_verdict(t(9), 0, DropZone::Edge(Edge::Left), Dock::Bottom);
        assert_eq!(v, Err(DropRefusal::FourPanes));
        assert_eq!(DropRefusal::FourPanes.reason(), "Four panes is the most");
        assert_eq!(DropRefusal::AlreadyHere.reason(), "Already here");
    }

    #[test]
    fn verdict_agrees_with_the_real_drop_everywhere() {
        let size = (300.0, 120.0);
        for dock in [Dock::Bottom, Dock::Left, Dock::Right] {
            for tr in [many(2), many(4), PaneTree::single_empty()] {
                for dragged in [t(1), t(3), t(9)] {
                    let ah = screen_axis(SplitAxis::Along, dock) == ScreenAxis::Horizontal;
                    let mut y = 0.0;
                    while y < size.1 {
                        let mut x = 0.0;
                        while x < size.0 {
                            if let Some(hit) = tr.hit_test(size, dock, (x, y), dragged) {
                                let mut real = tr.clone();
                                let ok = match hit.zone {
                                    DropZone::Centre => real.drop_on_centre(dragged, hit.pane).is_ok(),
                                    DropZone::Edge(e) => real.drop_on_edge(dragged, hit.pane, e, ah).is_ok(),
                                };
                                assert_eq!(ok, hit.verdict.is_ok());
                            }
                            x += 7.0;
                        }
                        y += 7.0;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod claude_pane_tests {
    use super::*;
    use serde_json::json;

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }
    fn key_of(id: TerminalId) -> Option<String> {
        Some(format!("k{}", id.0))
    }
    fn id_of(k: &str) -> Option<TerminalId> {
        k.strip_prefix('k')?.parse().ok().map(TerminalId)
    }
    fn child(node: PaneNode) -> Child {
        Child { weight: 1.0, node }
    }
    fn following() -> PaneNode {
        PaneNode::claude(ClaudePane::Following)
    }
    fn pinned(id: &str) -> PaneNode {
        PaneNode::claude(ClaudePane::Pinned(id.into()))
    }
    fn row(nodes: Vec<PaneNode>) -> PaneTree {
        PaneTree {
            root: PaneNode::Split { axis: SplitAxis::Along, children: nodes.into_iter().map(child).collect() },
        }
    }

    #[test]
    fn both_claude_forms_round_trip() {
        let tr = row(vec![PaneNode::filled(t(1)), following(), pinned("sess-1")]);
        let back = PaneTree::from_json(&tr.to_json(key_of), id_of).unwrap();
        assert_eq!(back, tr);
        let single = PaneTree { root: pinned("abc") };
        assert_eq!(PaneTree::from_json(&single.to_json(key_of), id_of).unwrap(), single);
    }

    #[test]
    fn the_stored_forms_are_null_for_following_and_the_id_for_pinned() {
        let v: serde_json::Value = serde_json::from_str(&PaneTree { root: following() }.to_json(key_of)).unwrap();
        assert_eq!(v, json!({"claude": null}));
        let v: serde_json::Value = serde_json::from_str(&PaneTree { root: pinned("s") }.to_json(key_of)).unwrap();
        assert_eq!(v, json!({"claude": "s"}));
    }

    #[test]
    fn terminals_only_trees_still_load() {
        let old = r#"{"split":"along","children":[{"weight":1.0,"node":{"pane":"k1"}},{"weight":1.0,"node":{"pane":null}}]}"#;
        let tr = PaneTree::from_json(old, id_of).unwrap();
        assert_eq!(tr.panes(), vec![Some(t(1)), None]);
        let n = normalize(StoredTree { json: old, focused: 0 }, &[], id_of);
        assert_eq!(n.showing.tree, tr);
    }

    #[test]
    fn extra_following_panes_are_dropped_on_load() {
        let s = json!({"split": "along", "children": [
            {"weight": 1.0, "node": {"claude": null}},
            {"weight": 1.0, "node": {"pane": "k1"}},
            {"weight": 1.0, "node": {"claude": null}},
            {"weight": 1.0, "node": {"claude": "s1"}},
        ]})
        .to_string();
        let n = normalize(StoredTree { json: &s, focused: 0 }, &[], id_of);
        assert_eq!(
            n.showing.tree.contents(),
            vec![
                PaneContent::Claude(ClaudePane::Following),
                PaneContent::Terminal(t(1)),
                PaneContent::Claude(ClaudePane::Pinned("s1".into())),
            ]
        );
    }

    #[test]
    fn one_following_pane_per_tab_counts_parked_groups_too() {
        let showing = json!({"split": "along", "children": [
            {"weight": 1.0, "node": {"pane": "k1"}}, {"weight": 1.0, "node": {"claude": null}}]})
        .to_string();
        let group = json!({"split": "along", "children": [
            {"weight": 1.0, "node": {"pane": "k2"}}, {"weight": 1.0, "node": {"claude": null}}]})
        .to_string();
        let n = normalize(
            StoredTree { json: &showing, focused: 0 },
            &[StoredTree { json: &group, focused: 0 }],
            id_of,
        );
        assert_eq!(n.showing.tree.following_position(), Some(1));
        // The group's following pane went; one Pane is left, so it dissolves.
        assert!(n.groups.is_empty());
        assert_eq!(n.on_their_own, vec![t(2)]);
    }

    #[test]
    fn pinned_panes_are_not_limited_and_normalising_is_idempotent() {
        let s = json!({"split": "along", "children": [
            {"weight": 1.0, "node": {"claude": "a"}},
            {"weight": 1.0, "node": {"claude": "b"}},
            {"weight": 1.0, "node": {"claude": null}}]})
        .to_string();
        let n = normalize(StoredTree { json: &s, focused: 0 }, &[], id_of);
        assert_eq!(n.showing.tree.pane_count(), 3);
        let again = n.showing.tree.to_json(key_of);
        let n2 = normalize(StoredTree { json: &again, focused: 0 }, &[], id_of);
        assert_eq!(n2.showing.tree, n.showing.tree);
    }

    #[test]
    fn past_the_cap_the_first_four_panes_stay_claude_ones_included() {
        let s = json!({"split": "along", "children": [
            {"weight": 1.0, "node": {"pane": "k1"}}, {"weight": 1.0, "node": {"pane": "k2"}},
            {"weight": 1.0, "node": {"pane": "k3"}}, {"weight": 1.0, "node": {"claude": "x"}}]})
        .to_string();
        let n = normalize(StoredTree { json: &s, focused: 0 }, &[], id_of);
        assert_eq!(n.showing.tree.pane_count(), 4);
        assert!(n.on_their_own.is_empty());
    }

    #[test]
    fn a_claude_pane_splits_like_a_terminal_pane() {
        let mut tr = PaneTree { root: following() };
        assert_eq!(tr.split_focused(0, (100.0, 50.0), true), Some(1));
        assert_eq!(tr.contents(), vec![PaneContent::Claude(ClaudePane::Following), PaneContent::Empty]);
        let mut full = row(vec![PaneNode::filled(t(1)), following(), pinned("s"), PaneNode::empty()]);
        assert!(!full.can_split());
        assert_eq!(full.split_focused(1, (100.0, 50.0), true), None);
    }

    #[test]
    fn removing_a_claude_pane_collapses_like_a_terminal() {
        let mut tr = row(vec![PaneNode::filled(t(1)), following(), PaneNode::filled(t(2))]);
        let focused = tr.remove_pane_at(1, 2);
        assert_eq!(focused, 1);
        assert_eq!(tr.panes(), vec![Some(t(1)), Some(t(2))]);
        let mut two = row(vec![PaneNode::filled(t(1)), following()]);
        two.remove_pane_at(1, 0);
        assert_eq!(two, PaneTree { root: PaneNode::filled(t(1)) });
        let mut alone = PaneTree { root: following() };
        alone.remove_pane_at(0, 0);
        assert_eq!(alone, PaneTree::single_empty());
    }

    #[test]
    fn removing_a_terminal_leaves_the_claude_pane() {
        let mut tr = row(vec![PaneNode::filled(t(1)), following()]);
        assert_eq!(tr.remove_terminal(t(1), 0), Some(0));
        assert_eq!(tr, PaneTree { root: following() });
    }

    #[test]
    fn focus_cycles_through_claude_panes_but_skips_empty_ones() {
        let tr = row(vec![PaneNode::filled(t(1)), PaneNode::empty(), following()]);
        assert_eq!(tr.cycle_focus(0, true), Some(2));
        assert_eq!(tr.cycle_focus(2, true), Some(0));
        assert_eq!(tr.cycle_focus(0, false), Some(2));
    }

    #[test]
    fn a_new_terminal_never_displaces_a_claude_pane_while_a_terminal_can_go() {
        let mut tr = row(vec![PaneNode::filled(t(1)), following()]);
        let placed = tr.place_new(t(2), 1);
        assert_eq!((placed.pane, placed.displaced), (0, Some(t(1))));
        assert_eq!(tr.following_position(), Some(1));
        // An empty Pane still comes first.
        let mut tr = row(vec![following(), PaneNode::empty()]);
        assert_eq!(tr.place_new(t(3), 0).pane, 1);
    }

    #[test]
    fn a_centre_drop_swaps_with_a_claude_pane_and_replaces_it_when_x_is_not_showing() {
        let mut tr = row(vec![PaneNode::filled(t(1)), following()]);
        assert_eq!(tr.drop_on_centre(t(1), 1), Ok(CentreDrop::Swapped));
        assert_eq!(tr.contents(), vec![PaneContent::Claude(ClaudePane::Following), PaneContent::Terminal(t(1))]);
        let mut tr = row(vec![PaneNode::filled(t(1)), following()]);
        assert_eq!(tr.drop_on_centre(t(5), 1), Ok(CentreDrop::Replaced { displaced: None }));
    }

    #[test]
    fn an_edge_drop_beside_a_claude_pane_respects_the_four_pane_limit() {
        let mut tr = row(vec![PaneNode::filled(t(1)), following(), pinned("s"), PaneNode::filled(t(2))]);
        assert_eq!(tr.drop_on_edge(t(9), 1, Edge::Left, true), Err(DropRefusal::FourPanes));
        let mut tr = row(vec![PaneNode::filled(t(1)), following()]);
        assert!(tr.drop_on_edge(t(9), 1, Edge::Right, true).is_ok());
        assert_eq!(tr.pane_count(), 3);
    }

    #[test]
    fn layout_gives_a_claude_pane_a_rect_with_no_terminal() {
        let tr = row(vec![PaneNode::filled(t(1)), following()]);
        let l = tr.layout((400.0, 200.0), Dock::Bottom);
        assert_eq!(l.panes.len(), 2);
        assert_eq!(l.panes[1].terminal, None);
    }
}
