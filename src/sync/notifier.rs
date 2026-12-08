//! How sync-side code hands banners to whatever shows them.
//!
//! Sync decides *what* to announce; the app supplies a `Notifier` that
//! decides *how* (the desktop shows native macOS banners). Nothing here
//! knows about a UI toolkit.

use crate::db::notifications::Banner;

/// Something that can show banners for new Notifications.
pub trait Notifier {
    /// Show each banner. Never called with an empty list (see `post`).
    fn post(&self, banners: Vec<Banner>);
}

/// Hand `banners` to `notifier`; an empty list is dropped.
pub fn post(notifier: &dyn Notifier, banners: Vec<Banner>) {
    if banners.is_empty() {
        return;
    }
    notifier.post(banners);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::notifications::BannerTarget;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Recorder(RefCell<Vec<Vec<Banner>>>);

    impl Notifier for Recorder {
        fn post(&self, banners: Vec<Banner>) {
            self.0.borrow_mut().push(banners);
        }
    }

    fn banner(title: &str) -> Banner {
        Banner { title: title.into(), body: String::new(), target: BannerTarget::Inbox }
    }

    #[test]
    fn banners_reach_the_notifier() {
        let r = Recorder::default();
        post(&r, vec![banner("a"), banner("b")]);
        let calls = r.0.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].len(), 2);
        assert_eq!(calls[0][0].title, "a");
    }

    #[test]
    fn an_empty_list_never_reaches_the_notifier() {
        let r = Recorder::default();
        post(&r, vec![]);
        assert!(r.0.borrow().is_empty());
    }
}
