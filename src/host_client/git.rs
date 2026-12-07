//! The git bars the Host sends (JRST-832): the last `Event::Git` per Terminal.
//! Plain data; the app runs no git of its own for a Host Terminal.

use std::collections::HashMap;
use std::sync::Arc;

use jait_proto::control::GitBar;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostGit {
    bars: HashMap<String, Arc<GitBar>>,
}

impl HostGit {
    /// Fold in one event (`None`: the Terminal is in no repo). Returns whether
    /// anything differs, so an identical resend does not redraw.
    pub fn apply(&mut self, terminal_id: &str, repo: Option<GitBar>) -> bool {
        match repo {
            Some(bar) => {
                if self.bars.get(terminal_id).is_some_and(|b| **b == bar) {
                    return false;
                }
                self.bars.insert(terminal_id.to_string(), Arc::new(bar));
                true
            }
            None => self.bars.remove(terminal_id).is_some(),
        }
    }

    /// Forget everything (link lost or re-made: the Host resends on attach).
    pub fn clear(&mut self) -> bool {
        let had = !self.bars.is_empty();
        self.bars.clear();
        had
    }

    #[allow(dead_code)]
    pub fn get(&self, terminal_id: &str) -> Option<&Arc<GitBar>> {
        self.bars.get(terminal_id)
    }

    pub fn all(&self) -> &HashMap<String, Arc<GitBar>> {
        &self.bars
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(branch: &str) -> GitBar {
        GitBar { root: "/r".into(), branch: Some(branch.into()), ..GitBar::default() }
    }

    #[test]
    fn a_new_bar_is_a_change_and_an_identical_one_is_not() {
        let mut g = HostGit::default();
        assert!(g.apply("t", Some(bar("main"))));
        assert!(!g.apply("t", Some(bar("main"))));
        assert!(g.apply("t", Some(bar("dev"))));
        assert_eq!(g.get("t").unwrap().branch.as_deref(), Some("dev"));
    }

    #[test]
    fn no_repo_removes_the_bar() {
        let mut g = HostGit::default();
        g.apply("t", Some(bar("main")));
        assert!(g.apply("t", None));
        assert!(!g.apply("t", None));
        assert!(g.get("t").is_none());
    }

    #[test]
    fn clear_reports_whether_it_held_anything() {
        let mut g = HostGit::default();
        assert!(!g.clear());
        g.apply("t", Some(bar("main")));
        assert!(g.clear());
        assert!(g.all().is_empty());
    }
}
