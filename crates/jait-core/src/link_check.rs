//! Whether an issue link may be added (pure). The single implementation both
//! desktop's dependency picker and the phone's link picker go through (ADR 0020):
//! no self link, no second link between a pair, and no blocking loop. Parent
//! loops ("an issue its own ancestor") are [`crate::hierarchy::Hierarchy::validate_parent`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use crate::models::IssueDependency;

/// Why a link was refused. `Display` is the reason shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    SelfLink,
    AlreadyLinked,
    /// Adding the link would let an issue (indirectly) block itself. `path`
    /// is the existing chain of blockers that closes the loop, from the issue
    /// that would become the blocker's blocker down to the blocker.
    BlockingLoop { path: Vec<String> },
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SelfLink => write!(f, "An issue can't depend on itself"),
            Self::AlreadyLinked => write!(f, "Those issues are already linked"),
            Self::BlockingLoop { .. } => write!(
                f,
                "That would make a blocking loop: the other issue already blocks this one, directly or through a chain"
            ),
        }
    }
}

impl std::error::Error for LinkError {}

/// Check a new stored edge: `source` goes in `blocking_issue_id`, `target` in
/// `blocked_issue_id`, `kind` is `blocks` | `relates` | `duplicates`. `deps` is
/// every existing edge. Only `blocks` edges can loop; every kind is one link
/// per pair, in either order.
pub fn check_new_link(
    deps: &[IssueDependency],
    source: &str,
    target: &str,
    kind: &str,
) -> Result<(), LinkError> {
    if source == target {
        return Err(LinkError::SelfLink);
    }
    let paired = |d: &IssueDependency| {
        (d.blocking_issue_id == source && d.blocked_issue_id == target)
            || (d.blocking_issue_id == target && d.blocked_issue_id == source)
    };
    if deps.iter().any(paired) {
        return Err(LinkError::AlreadyLinked);
    }
    if kind == "blocks" {
        // `source` would block `target`; that loops if `target` already blocks
        // `source` through any chain of `blocks` edges.
        if let Some(path) = blocks_path(deps, target, source) {
            return Err(LinkError::BlockingLoop { path });
        }
    }
    Ok(())
}

/// A chain `from -> ... -> to` along `blocks` edges (each issue blocks the
/// next), if one exists.
fn blocks_path(deps: &[IssueDependency], from: &str, to: &str) -> Option<Vec<String>> {
    let mut next: HashMap<&str, Vec<&str>> = HashMap::new();
    for d in deps.iter().filter(|d| d.kind == "blocks") {
        next.entry(d.blocking_issue_id.as_str())
            .or_default()
            .push(d.blocked_issue_id.as_str());
    }
    let mut prev: HashMap<&str, &str> = HashMap::new();
    let mut seen: HashSet<&str> = HashSet::from([from]);
    let mut queue = VecDeque::from([from]);
    while let Some(cur) = queue.pop_front() {
        if cur == to {
            let mut path = vec![to.to_string()];
            let mut at = to;
            while let Some(p) = prev.get(at) {
                path.push(p.to_string());
                at = p;
            }
            path.reverse();
            return Some(path);
        }
        for &n in next.get(cur).into_iter().flatten() {
            if seen.insert(n) {
                prev.insert(n, cur);
                queue.push_back(n);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dep(a: &str, b: &str, kind: &str) -> IssueDependency {
        IssueDependency {
            id: format!("{a}-{b}"),
            remote_id: None,
            blocking_issue_id: a.into(),
            blocked_issue_id: b.into(),
            kind: kind.into(),
            direction: "blocking".into(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn self_link_and_existing_pair_are_refused_for_every_kind() {
        let deps = [dep("a", "b", "relates")];
        assert_eq!(check_new_link(&deps, "a", "a", "blocks"), Err(LinkError::SelfLink));
        for kind in ["blocks", "relates", "duplicates"] {
            assert_eq!(check_new_link(&deps, "a", "b", kind), Err(LinkError::AlreadyLinked));
            assert_eq!(check_new_link(&deps, "b", "a", kind), Err(LinkError::AlreadyLinked));
        }
    }

    #[test]
    fn direct_and_long_blocking_loops_are_refused_with_the_chain() {
        let deps = [dep("a", "b", "blocks"), dep("b", "c", "blocks"), dep("c", "d", "blocks")];
        // d blocks a would close a -> b -> c -> d -> a.
        assert_eq!(
            check_new_link(&deps, "d", "a", "blocks"),
            Err(LinkError::BlockingLoop {
                path: vec!["a".into(), "b".into(), "c".into(), "d".into()]
            })
        );
    }

    #[test]
    fn forward_links_and_other_kinds_never_loop() {
        let deps = [dep("a", "b", "blocks"), dep("b", "c", "blocks")];
        assert_eq!(check_new_link(&deps, "a", "c", "blocks"), Ok(()));
        assert_eq!(check_new_link(&deps, "d", "a", "blocks"), Ok(()));
        assert_eq!(check_new_link(&deps, "c", "a", "duplicates"), Ok(()));
    }

    #[test]
    fn only_blocks_edges_count_toward_a_loop() {
        let deps = [dep("a", "b", "relates"), dep("b", "c", "blocks")];
        assert_eq!(check_new_link(&deps, "c", "a", "blocks"), Ok(()));
    }

    #[test]
    fn existing_loops_in_bad_data_terminate() {
        let deps = [dep("a", "b", "blocks"), dep("b", "a", "blocks")];
        assert_eq!(check_new_link(&deps, "c", "a", "blocks"), Ok(()));
    }
}
