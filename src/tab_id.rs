//! A Tab's identity. UI-free and database-free, so the db layer can store it
//! without importing the Tab rules in `tabs`.

/// A Tab's identity (ADR 0004). Stable for the life of the Tab: it survives
/// relaunch, reopening a closed Tab, and the Tab moving to another page.
/// Parked state, panel state and stored rows are all looked up by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(uuid::Uuid);

impl TabId {
    /// A fresh id, for a Tab that is being opened.
    pub fn new() -> Self {
        TabId(uuid::Uuid::new_v4())
    }

    /// The id as a plain uuid (the Claude watcher names tabs by it).
    pub fn uuid(&self) -> uuid::Uuid {
        self.0
    }

    /// Read a stored id back; `None` if the text isn't one.
    pub fn parse(text: &str) -> Option<Self> {
        uuid::Uuid::parse_str(text).ok().map(TabId)
    }
}

impl Default for TabId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for TabId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.as_hyphenated())
    }
}

#[cfg(test)]
mod layering {
    //! ADR 0017 step 1: the data layer must not reach into UI modules, so it
    //! can move to `jait-data` later. A cheap source scan keeps it true.
    use std::path::Path;

    fn scan(dir: &Path, hits: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, hits);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            // open_tabs stores the desktop-only Tab set; it moves with the
            // desktop tables, not with jait-data.
            if path.ends_with("open_tabs.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                if code.contains("crate::tabs") || code.contains("crate::body_hover") || code.contains("iced::") {
                    hits.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                }
            }
        }
    }

    #[test]
    fn db_and_api_import_no_ui_modules() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut hits = Vec::new();
        scan(&root.join("db"), &mut hits);
        scan(&root.join("api"), &mut hits);
        assert!(hits.is_empty(), "UI imports in the data layer:\n{}", hits.join("\n"));
    }
}
