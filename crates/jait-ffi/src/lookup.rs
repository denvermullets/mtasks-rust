//! Quick lookups for the Reference preview (JRAN-65, ADR 0019). The logic is in
//! `jait_data::db::quick_lookup`; this is the UniFFI surface over it.

use jait_data::db::quick_lookup as q;

use crate::{CoreError, JaitCore};

/// The summary the Reference preview shows for an issue key.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueSummary {
    /// Local row id (for Open here / Open in new Tab).
    pub id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
    pub lane_name: String,
    /// `#RRGGBB` when the team set one.
    pub lane_color: Option<String>,
    pub assignee_name: Option<String>,
    /// "Urgent", "High", "Medium", "Low" or "No priority".
    pub priority_label: String,
}

/// The summary the Reference preview shows for an @mention.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemberSummary {
    pub id: String,
    pub name: String,
    /// What follows the @ when this member is mentioned.
    pub handle: String,
}

#[uniffi::export]
impl JaitCore {
    /// The summary for issue key `key` ("COR-12", case-insensitive, a leading `#`
    /// is fine); `None` when no such issue is stored locally. Synchronous SQLite
    /// read: call it off the main thread.
    pub fn issue_summary(&self, key: String) -> Result<Option<IssueSummary>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        q::issue_summary_by_key(&conn, &key)
            .map(|o| {
                o.map(|s| IssueSummary {
                    id: s.id,
                    key: s.key,
                    title: s.title,
                    lane_name: s.lane_name,
                    lane_color: s.lane_color,
                    assignee_name: s.assignee_name,
                    priority_label: s.priority_label,
                })
            })
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    /// The summary for the member mentioned as `handle` (case-insensitive, a
    /// leading `@` is fine); `None` when no such member is stored locally.
    pub fn member_summary(&self, handle: String) -> Result<Option<MemberSummary>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        q::member_summary_by_handle(&conn, &handle)
            .map(|o| o.map(|m| MemberSummary { id: m.id, name: m.name, handle: m.handle }))
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}
