use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::error::ApiError;
use crate::db::models::{ProjectStatus, RoadmapCommitment, Team};

// ── Reference shapes used inside Issue/Project/Comment serializers ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecordRef {
    pub id: i64,
    pub name: String,
}

/// An issue's project. Rails adds the owning team (`{id, key}`) so clients can
/// tell another team's project (a cross-team issue) from the home team's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectRef {
    pub id: i64,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<TeamKeyRef>,
}

impl ProjectRef {
    /// What to show for this project on an issue of the team keyed
    /// `home_key`: `KEY · Name` when it belongs to another team.
    pub fn label_for(&self, home_key: Option<&str>) -> String {
        match &self.team {
            Some(t) if Some(t.key.as_str()) != home_key => format!("{} · {}", t.key, self.name),
            _ => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TeamKeyRef {
    pub id: i64,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LabelRef {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParentIssueRef {
    pub id: i64,
    pub identifier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueRef {
    pub id: i64,
    pub identifier: String,
    /// Null when the reader can't open the issue (`accessible: false`), e.g.
    /// a related issue on the home team seen through the project's team.
    #[serde(default)]
    pub title: Option<String>,
    /// False when the reader can't open this issue; absent on older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessible: Option<bool>,
    /// IssueDependency id; present on issue-detail dependency entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependency_id: Option<i64>,
    /// Link direction relative to the detailed issue; present on
    /// `related_issues` / `duplicates` entries only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
}

/// One dependency edge decoded from an issue-detail payload, oriented so
/// `source` is Rails' `blocking_issue` side. `direction` is relative to source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PulledDependency {
    pub dependency_id: i64,
    pub kind: &'static str,
    pub direction: &'static str,
    pub source_remote_id: i64,
    pub target_remote_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserRef {
    pub id: i64,
    pub name: String,
    pub email: String,
}

// ── IssueDto (mirrors Api::V1::IssueSerializer) ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IssueDto {
    pub id: i64,
    pub identifier: String,
    pub title: String,
    pub priority: String,
    pub estimate: Option<i64>,
    pub due_date: Option<String>,
    pub lane: Option<RecordRef>,
    pub assignee: Option<RecordRef>,
    pub creator: Option<RecordRef>,
    pub project: Option<ProjectRef>,
    #[serde(default)]
    pub labels: Vec<LabelRef>,
    pub created_at: String,
    pub updated_at: String,
    /// Remote id of the recurring issue that spawned this issue; null for
    /// hand-made issues. Server-set, never pushed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurring_issue_id: Option<i64>,

    // detail-only (None when the Rails serializer ran with detailed: false)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_issue: Option<ParentIssueRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_issues: Option<Vec<IssueRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_issues: Option<Vec<IssueRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_issues: Option<Vec<IssueRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicates: Option<Vec<IssueRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canceled_at: Option<String>,
    /// Files attached to the issue (detail payload only). `None` when the
    /// payload has no `files` key: that means no files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<AttachmentDto>>,
}

/// One attachment as Rails serializes it under `files` on issues, projects
/// and comments. `id` is the attachment row (what delete takes);
/// `download_url` is `/api/v1/attachments/:id/download`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentDto {
    pub id: i64,
    #[serde(default)]
    pub blob_id: Option<i64>,
    pub filename: String,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub byte_size: i64,
    #[serde(default)]
    pub checksum: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub download_url: Option<String>,
}

impl IssueDto {

    /// Every dependency edge in this (detail) payload, oriented source ->
    /// target. Entries without a `dependency_id` are skipped.
    pub fn dependency_links(&self) -> Vec<PulledDependency> {
        let me = self.id;
        let mut out = Vec::new();
        let mut push = |r: &IssueRef, kind, direction, me_is_source: bool| {
            if let Some(dependency_id) = r.dependency_id {
                let (s, t) = if me_is_source { (me, r.id) } else { (r.id, me) };
                out.push(PulledDependency {
                    dependency_id,
                    kind,
                    direction,
                    source_remote_id: s,
                    target_remote_id: t,
                });
            }
        };
        // blocking_issues: these issues block me (they are the source).
        for r in self.blocking_issues.iter().flatten() {
            push(r, "blocks", "blocking", false);
        }
        for r in self.blocked_issues.iter().flatten() {
            push(r, "blocks", "blocking", true);
        }
        // `relates` is symmetric; orient with this issue as source.
        for r in self.related_issues.iter().flatten() {
            push(r, "relates", "relates", true);
        }
        for r in self.duplicates.iter().flatten() {
            // "duplicated_by": the other issue is the duplicate (source).
            let me_is_source = r.direction.as_deref() != Some("duplicated_by");
            push(r, "duplicates", "duplicates", me_is_source);
        }
        out
    }

}

// ── ProjectDto (mirrors Api::V1::ProjectSerializer) ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectDto {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub status: Option<ProjectStatus>,
    pub priority: String,
    pub lead: Option<RecordRef>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub velocity_score: i64,
    pub completed_issues_count: i64,
    pub total_issues_count: i64,
    pub progress_percentage: i64,
    pub behind_schedule: bool,
    pub roadmap_commitment: Option<RoadmapCommitment>,
    pub created_at: String,
    pub updated_at: String,

    // detail-only
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<LabelRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issues_count: Option<i64>,
    /// Files attached to the project (detail payload only). `None` when the
    /// payload has no `files` key (the index never carries it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<AttachmentDto>>,
}


// ── CommentDto (mirrors Api::V1::CommentSerializer) ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommentDto {
    pub id: i64,
    pub body: String,
    pub parent_id: Option<i64>,
    pub user: Option<UserRef>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replies: Option<Vec<CommentDto>>,
    /// Remote issue id. Only the team comments feed sends it (null for
    /// project comments); the per-issue endpoint omits it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_id: Option<i64>,
    /// Remote project id. Only the team comments feed sends it (set for
    /// project comments, null for issue comments).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<i64>,
    /// Files attached to the comment. `None` when the payload has no `files`
    /// key (the local attachments are then left alone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<AttachmentDto>>,
}



// ── Flat DTOs (no Rails serializer; mirror default AR as_json output) ──
//
// Some Rails index serializers (teams, lanes, labels, members) omit
// `created_at`/`updated_at` to keep list payloads small. The fields are
// modeled as `Option<String>` with `#[serde(default)]` so deserialization
// doesn't fail when the server elides them; conversions back to local models
// fall back to `now()` if absent.

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TeamDto {
    pub id: i64,
    pub name: String,
    pub identifier: String,
    /// "owner" | "admin" | "member"; absent on older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl From<TeamDto> for Team {
    fn from(dto: TeamDto) -> Self {
        let created_at = dto.created_at.unwrap_or_else(crate::db::now_iso);
        let updated_at = dto.updated_at.unwrap_or_else(|| created_at.clone());
        Team {
            id: Uuid::new_v4().to_string(),
            name: dto.name,
            identifier: dto.identifier,
            remote_id: Some(dto.id),
            archived_at: None,
            role: dto.role,
            created_at,
            updated_at,
        }
    }
}

impl TryFrom<&Team> for TeamDto {
    type Error = ApiError;
    fn try_from(t: &Team) -> Result<Self, Self::Error> {
        Ok(TeamDto {
            id: require_remote(t.remote_id, "team")?,
            name: t.name.clone(),
            identifier: t.identifier.clone(),
            role: t.role.clone(),
            created_at: Some(t.created_at.clone()),
            updated_at: Some(t.updated_at.clone()),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LaneDto {
    pub id: i64,
    /// Rails index responses omit `team_id` (the URL path scopes the request).
    /// Default to 0 on deserialize; pull-side callers should overwrite this
    /// with the team_id they used in the URL before calling [`Self::into_model`].
    #[serde(default)]
    pub team_id: i64,
    pub name: String,
    pub color: Option<String>,
    pub position: i32,
    /// Workflow category: backlog, unstarted, started, completed or canceled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}


#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LabelDto {
    pub id: i64,
    /// See note on [`LaneDto::team_id`] — Rails index responses omit this.
    #[serde(default)]
    pub team_id: i64,
    pub name: String,
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}


#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberDto {
    pub id: i64,
    /// See note on [`LaneDto::team_id`] — Rails index responses omit this.
    #[serde(default)]
    pub team_id: i64,
    pub name: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}


// ── Internal helpers ──

pub(crate) fn require_remote(remote_id: Option<i64>, what: &str) -> Result<i64, ApiError> {
    remote_id.ok_or_else(|| {
        ApiError::Decode(format!("{what} has no remote_id; cannot serialize for API"))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// DTOs describe wire shapes only; writing them to SQLite belongs to the
    /// sync layer (ADR 0017 step 1).
    #[test]
    fn dto_module_does_not_depend_on_the_sqlite_crate() {
        let needle = ["rus", "qlite"].concat();
        assert!(!include_str!("dto.rs").contains(&needle));
    }

    #[test]
    fn project_status_serializes_lowercase() {
        for (status, expected) in [
            (ProjectStatus::Backlog, "backlog"),
            (ProjectStatus::Started, "started"),
            (ProjectStatus::Paused, "paused"),
            (ProjectStatus::Completed, "completed"),
            (ProjectStatus::Cancelled, "cancelled"),
        ] {
            let s = serde_json::to_string(&status).unwrap();
            assert_eq!(s, format!("\"{expected}\""));
            let parsed: ProjectStatus = serde_json::from_str(&s).unwrap();
            assert_eq!(parsed, status);
        }
    }

    #[test]
    fn roadmap_commitment_serializes_lowercase() {
        for (rc, expected) in [
            (RoadmapCommitment::Now, "now"),
            (RoadmapCommitment::Next, "next"),
            (RoadmapCommitment::Later, "later"),
        ] {
            let s = serde_json::to_string(&rc).unwrap();
            assert_eq!(s, format!("\"{expected}\""));
        }
    }

    #[test]
    fn team_dto_reads_role_and_tolerates_its_absence() {
        let with: TeamDto =
            serde_json::from_str(r#"{"id":1,"name":"E","identifier":"ENG","role":"admin"}"#)
                .unwrap();
        assert_eq!(with.role.as_deref(), Some("admin"));
        assert_eq!(Team::from(with).role.as_deref(), Some("admin"));
        let without: TeamDto =
            serde_json::from_str(r#"{"id":1,"name":"E","identifier":"ENG"}"#).unwrap();
        assert_eq!(without.role, None);
        assert!(!Team::from(without).is_owner());
    }

    #[test]
    fn lane_dto_decodes_optional_category() {
        let with: LaneDto = serde_json::from_str(
            r##"{"id":1,"name":"Done","color":"#fff","position":2,"category":"canceled"}"##,
        )
        .unwrap();
        assert_eq!(with.category.as_deref(), Some("canceled"));
        let without: LaneDto =
            serde_json::from_str(r##"{"id":1,"name":"Done","color":null,"position":2}"##).unwrap();
        assert_eq!(without.category, None);
    }

    pub(crate) const ISSUE_FIXTURE: &str = r#"{
        "id": 7001,
        "identifier": "APO-42",
        "title": "Wire up auth",
        "priority": "high",
        "estimate": 3,
        "due_date": "2026-05-01",
        "lane": {"id": 11, "name": "In Progress"},
        "assignee": {"id": 33, "name": "Alice"},
        "creator": {"id": 34, "name": "Bob"},
        "project": {"id": 55, "name": "Q2 Roadmap", "team": {"id": 99, "key": "APO"}},
        "labels": [{"id": 22, "name": "bug"}],
        "created_at": "2026-04-20T10:00:00.000Z",
        "updated_at": "2026-04-26T12:00:00.000Z",
        "description": "Implement OAuth flow",
        "parent_issue": null,
        "blocking_issues": [],
        "blocked_issues": [],
        "started_at": "2026-04-21T09:00:00.000Z",
        "completed_at": null,
        "canceled_at": null
    }"#;

    /// Detail dependency entries as emitted by `Api::V1::IssueSerializer`
    /// (`serialize_dependency_issue` / `serialize_links`) for issue 7001.
    fn detail_fixture_with_links() -> IssueDto {
        let mut v: serde_json::Value = serde_json::from_str(ISSUE_FIXTURE).unwrap();
        v["blocking_issues"] = serde_json::json!([
            {"id": 7002, "identifier": "APO-43", "title": "B", "dependency_id": 11}
        ]);
        v["blocked_issues"] = serde_json::json!([
            {"id": 7003, "identifier": "APO-44", "title": "C", "dependency_id": 12}
        ]);
        v["related_issues"] = serde_json::json!([
            {"id": 7004, "identifier": "APO-45", "title": "D", "dependency_id": 13, "direction": "relates"}
        ]);
        v["duplicates"] = serde_json::json!([
            {"id": 7005, "identifier": "APO-46", "title": "E", "dependency_id": 14, "direction": "duplicates"},
            {"id": 7006, "identifier": "APO-47", "title": "F", "dependency_id": 15, "direction": "duplicated_by"}
        ]);
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn detail_parses_dependency_ids_and_link_directions() {
        let dto = detail_fixture_with_links();
        assert_eq!(
            dto.blocking_issues.as_ref().unwrap()[0].dependency_id,
            Some(11)
        );
        let rel = &dto.related_issues.as_ref().unwrap()[0];
        assert_eq!(rel.dependency_id, Some(13));
        assert_eq!(rel.direction.as_deref(), Some("relates"));
        let dups = dto.duplicates.as_ref().unwrap();
        assert_eq!(dups[1].direction.as_deref(), Some("duplicated_by"));
    }

    #[test]
    fn detail_without_dependency_fields_still_decodes() {
        let dto: IssueDto = serde_json::from_str(ISSUE_FIXTURE).unwrap();
        assert!(dto.related_issues.is_none() && dto.duplicates.is_none());
        assert!(dto.dependency_links().is_empty());
    }

    #[test]
    fn dependency_links_are_oriented_source_to_target() {
        let l = detail_fixture_with_links().dependency_links();
        let by_id = |id| l.iter().find(|d| d.dependency_id == id).unwrap();
        // 7002 blocks 7001
        assert_eq!(
            (by_id(11).source_remote_id, by_id(11).target_remote_id),
            (7002, 7001)
        );
        assert_eq!(by_id(11).kind, "blocks");
        // 7001 blocks 7003
        assert_eq!(
            (by_id(12).source_remote_id, by_id(12).target_remote_id),
            (7001, 7003)
        );
        assert_eq!(
            (by_id(13).kind, by_id(13).direction),
            ("relates", "relates")
        );
        // 7001 duplicates 7005; 7006 duplicates 7001
        assert_eq!(
            (by_id(14).source_remote_id, by_id(14).target_remote_id),
            (7001, 7005)
        );
        assert_eq!(
            (by_id(15).source_remote_id, by_id(15).target_remote_id),
            (7006, 7001)
        );
        assert_eq!(by_id(15).direction, "duplicates");
    }

    #[test]
    fn cross_team_project_labels_with_its_team_key() {
        let dto: IssueDto = serde_json::from_value(serde_json::json!({
            "id": 1, "identifier": "APO-7", "title": "t", "priority": "low",
            "estimate": null, "due_date": null, "lane": {"id": 1, "name": "Todo"},
            "assignee": null, "creator": null,
            "project": {"id": 5, "name": "Launch", "team": {"id": 2, "key": "OPS"}},
            "labels": [], "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let project = dto.project.unwrap();
        assert_eq!(project.label_for(Some("OPS")), "Launch");
        assert_eq!(project.label_for(Some("APO")), "OPS · Launch");
        // Older servers send no team: plain name.
        let bare = ProjectRef { id: 5, name: "Launch".into(), team: None };
        assert_eq!(bare.label_for(Some("APO")), "Launch");
    }

    #[test]
    fn inaccessible_related_issue_parses_with_null_title() {
        let r: IssueRef = serde_json::from_value(serde_json::json!({
            "id": 9, "identifier": "APO-9", "title": null, "accessible": false
        }))
        .unwrap();
        assert_eq!((r.title, r.accessible), (None, Some(false)));
    }
}
