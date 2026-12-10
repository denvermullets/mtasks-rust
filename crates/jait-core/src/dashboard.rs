//! Dashboard group records, shared with the phone. Storage lives in the desktop's `db::dashboards`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardGroup {
    /// Local uuid.
    pub id: String,
    pub remote_id: Option<i64>,
    /// Local dashboard uuid.
    pub dashboard_id: String,
    pub name: String,
    pub description: String,
    pub color: String,
    pub position: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceType {
    Team,
    Project,
    Label,
}

impl SourceType {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceType::Team => "team",
            SourceType::Project => "project",
            SourceType::Label => "label",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "team" => Some(SourceType::Team),
            "project" => Some(SourceType::Project),
            "label" => Some(SourceType::Label),
            _ => None,
        }
    }
}

/// One source of a group. `include_all` is meaningful for Team and Project only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GroupSource {
    pub source_type: SourceType,
    /// The source's remote id.
    pub remote_id: i64,
    pub include_all: bool,
}
