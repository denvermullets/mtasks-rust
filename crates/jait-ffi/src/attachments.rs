//! Attachments, the upload commands and Pending upload states (JRAN-73, ADR 0019).
//! An Attachment is a file on an issue; a Pending upload is one that is queued,
//! on its way or failed. Uploads go through the same outbox and sync queue as
//! desktop (`jait_data::db::attachments`), so they obey Rails' 25 MB cap and
//! type list (`jait_data::files::validate`), checked before anything is queued.

use std::path::Path;

use jait_data::db::attachments::{self as store, Attachment, NewPending, OwnerKind, UploadState};
use jait_data::db::queries;
use jait_data::files::cache::FileCache;
use jait_data::files::outbox;
use jait_data::files::validate::{content_type_for_filename, validate_upload, UploadKind, Validation};

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// Where a file is in its life.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum UploadStatus {
    /// On the server: a real Attachment.
    Synced,
    /// Queued (⏳). The bytes have not reached the server yet.
    Queued,
    /// The bytes are uploaded and the server is being asked to attach them.
    Uploading,
    /// The server refused it for good. `reason` is ready to show; `retryUpload`
    /// re-queues it, `removeUpload` drops it.
    Failed { reason: String },
}

/// What the file is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AttachmentKind {
    /// Listed on the Attachments strip.
    File,
    /// An image in the Markdown body, shown as `![image](jait-pending://<uuid>)`
    /// until it lands. Not for the strip.
    InlineImage,
}

/// One file of an issue, real or pending.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AttachmentItem {
    /// Local id (what change events carry for `EntityKind.Attachment`, and what
    /// `retryUpload`, `removeUpload` and `openAttachment` take). Stable while the
    /// file goes from pending to a real Attachment.
    pub id: String,
    pub name: String,
    pub content_type: String,
    pub size_bytes: u64,
    /// "1.5 KB", "1.2 MB".
    pub size_label: String,
    pub is_image: bool,
    pub kind: AttachmentKind,
    pub status: UploadStatus,
    /// Inline images: the uuid in the body's `jait-pending://<uuid>`.
    pub placeholder_uuid: Option<String>,
    /// While pending or failed, the file's private copy on the phone, so a
    /// thumbnail can show before the upload lands.
    pub local_path: Option<String>,
}

/// What `attachFile` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AttachOutcome {
    /// Queued; it shows at once as a Pending upload.
    Queued { attachment: AttachmentItem },
    /// Not queued (too big, a refused type, unreadable, issue gone). `reason` is ready to show.
    Refused { reason: String },
}

/// What `attachInlineImage` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum InlineImageOutcome {
    /// Queued. Insert `markdown` at the cursor: it renders as pending until the
    /// upload lands, and the body saves with the real image once it has.
    Queued { markdown: String, attachment: AttachmentItem },
    Refused { reason: String },
}

fn storage(e: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(e.to_string())
}

/// "999 B", "1.5 KB", "1.2 MB" (1024-based, one decimal), as desktop shows it.
fn format_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1024.0 {
        return format!("{bytes} B");
    }
    let (mut v, mut unit) = (b, "B");
    for next in ["KB", "MB", "GB"] {
        v /= 1024.0;
        unit = next;
        if v < 1024.0 {
            break;
        }
    }
    format!("{v:.1} {unit}")
}

fn item(a: Attachment) -> AttachmentItem {
    let status = match a.upload_state {
        UploadState::Synced => UploadStatus::Synced,
        UploadState::Failed => UploadStatus::Failed {
            reason: a.failure_reason.clone().unwrap_or_else(|| "Upload failed".into()),
        },
        UploadState::Pending if a.signed_id.is_some() => UploadStatus::Uploading,
        UploadState::Pending => UploadStatus::Queued,
    };
    let size = a.byte_size.max(0) as u64;
    let local_path = match a.upload_state {
        UploadState::Synced => None,
        _ => a.outbox_path.clone(),
    };
    AttachmentItem {
        is_image: a.content_type.starts_with("image/"),
        kind: match a.upload_kind {
            UploadKind::Attachment => AttachmentKind::File,
            UploadKind::InlineImage => AttachmentKind::InlineImage,
        },
        size_label: format_size(size),
        size_bytes: size,
        id: a.id,
        name: a.filename,
        content_type: a.content_type,
        status,
        placeholder_uuid: a.placeholder_uuid,
        local_path,
    }
}

/// A filename safe to create on disk.
fn safe_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':') || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '.') {
        "file".into()
    } else {
        cleaned
    }
}

impl JaitCore {
    /// Validate `path`, copy it to the outbox and queue its upload on `issue_id`.
    fn queue_upload(&self, issue_id: &str, path: &str, kind: UploadKind) -> Result<Result<Attachment, String>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        if queries::get_issue(&conn, issue_id).map_err(storage)?.is_none() {
            return Ok(Err("That issue no longer exists".into()));
        }
        let src = Path::new(path);
        let filename = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        let size = match std::fs::metadata(src) {
            Ok(m) => m.len(),
            Err(e) => return Ok(Err(format!("{filename}: can't read file ({e})."))),
        };
        let content_type = content_type_for_filename(&filename);
        if let Validation::Refused(reason) = validate_upload(&filename, size, content_type, kind) {
            return Ok(Err(reason));
        }
        let staged = match outbox::stage(&jait_data::files::outbox_dir(self.storage().files_root()), src) {
            Ok(s) => s,
            Err(e) => return Ok(Err(format!("{filename}: can't copy file ({e})."))),
        };
        let new = NewPending {
            owner_kind: OwnerKind::Issue,
            owner_id: issue_id.to_string(),
            filename: filename.clone(),
            content_type: content_type.unwrap_or("application/octet-stream").to_string(),
            byte_size: staged.byte_size as i64,
            checksum: staged.checksum.clone(),
            outbox_path: staged.path.to_string_lossy().into_owned(),
            kind,
            placeholder_uuid: (kind == UploadKind::InlineImage).then(|| uuid::Uuid::new_v4().to_string()),
        };
        drop(conn);
        let added = self.local_write(Vec::new(), |c| store::add_pending(c, &new));
        match added {
            Ok(a) => {
                self.announce(vec![EntityChange { kind: EntityKind::Attachment, ids: vec![a.id.clone()] }]);
                Ok(Ok(a))
            }
            Err(e) => {
                let _ = outbox::remove(&staged.path);
                Err(e)
            }
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// The issue's files: real Attachments (server order) followed by Pending
    /// uploads (oldest first), including inline images still on their way (kind
    /// `InlineImage`; leave those off the strip). Empty for an unknown issue.
    /// Synchronous SQLite read: call off the main thread, and re-run it on an
    /// `EntityKind.Attachment` event.
    pub fn issue_attachments(&self, issue_id: String) -> Result<Vec<AttachmentItem>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        Ok(store::list_for_owner(&conn, OwnerKind::Issue, &issue_id)
            .map_err(storage)?
            .into_iter()
            .map(item)
            .collect())
    }

    /// Queue the file at `path` (a file the app copied somewhere readable, named
    /// with its real extension) as an Attachment of the issue. It shows at once as
    /// a Pending upload (an `Attachment` change event fires), uploads on the next
    /// sync and becomes a real Attachment when Rails accepts it. A file over 25 MB,
    /// empty, unreadable or of a type Rails refuses is `Refused` with nothing
    /// queued. The core keeps its own copy, so the app may delete `path` after.
    pub fn attach_file(&self, issue_id: String, path: String) -> Result<AttachOutcome, CoreError> {
        Ok(match self.queue_upload(&issue_id, &path, UploadKind::Attachment)? {
            Ok(a) => AttachOutcome::Queued { attachment: item(a) },
            Err(reason) => AttachOutcome::Refused { reason },
        })
    }

    /// Queue an image for the issue's description and return the Markdown to
    /// insert at the cursor (`![image](jait-pending://<uuid>)`). Same checks as
    /// `attachFile`, and the file must be an image. The Markdown renders as
    /// pending until the upload lands; saving the body then sends the real image.
    /// While a body holds the placeholder, the body's push waits for the upload.
    pub fn attach_inline_image(&self, issue_id: String, path: String) -> Result<InlineImageOutcome, CoreError> {
        Ok(match self.queue_upload(&issue_id, &path, UploadKind::InlineImage)? {
            Ok(a) => {
                let uuid = a.placeholder_uuid.clone().unwrap_or_default();
                InlineImageOutcome::Queued {
                    markdown: format!("![image]({}{uuid})", jait_core::mentions::PENDING_SCHEME),
                    attachment: item(a),
                }
            }
            Err(reason) => InlineImageOutcome::Refused { reason },
        })
    }

    /// Re-queue a failed upload. False when the file is not failed.
    pub fn retry_upload(&self, attachment_id: String) -> Result<bool, CoreError> {
        let retried = self.local_write(
            vec![EntityChange { kind: EntityKind::Attachment, ids: vec![attachment_id.clone()] }],
            |c| store::retry_failed(c, &attachment_id),
        )?;
        Ok(retried)
    }

    /// Drop a Pending or failed upload (the user removed it) and its private
    /// copy. False when there is no such upload; a real Attachment is not touched.
    pub fn remove_upload(&self, attachment_id: String) -> Result<bool, CoreError> {
        let removed = self.local_write(
            vec![EntityChange { kind: EntityKind::Attachment, ids: vec![attachment_id.clone()] }],
            |c| store::remove_staged(c, &attachment_id),
        )?;
        if let Some(path) = &removed {
            let _ = outbox::remove(Path::new(path));
        }
        Ok(removed.is_some())
    }

    /// A path the app can open the file from (give it to a FileProvider): the
    /// private copy for a pending or failed file, else the downloaded file
    /// (fetched now if it is not on the phone yet, and kept in the cache).
    /// `None` for an unknown id. Blocks on the download: call off the main
    /// thread. Fails with `Network` when the download does.
    pub fn open_attachment(&self, attachment_id: String) -> Result<Option<String>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let Some(a) = store::get(&conn, &attachment_id).map_err(storage)? else { return Ok(None) };
        if a.upload_state != UploadState::Synced {
            return Ok(a.outbox_path);
        }
        let Some(remote_id) = a.remote_id else { return Ok(None) };
        let key = match a.blob_id {
            Some(b) => format!("blob-{b}"),
            None => format!("att-{remote_id}"),
        };
        let root = self.storage().files_root();
        let cache = FileCache::new(root);
        let cached = match cache.get(&conn, &key).map_err(storage)? {
            Some(p) => p,
            None => {
                let client = self.client().ok_or(CoreError::MissingToken)?.map_err(|e| CoreError::Network(e.to_string()))?;
                let bytes = self
                    .runtime()
                    .block_on(jait_data::api::attachments::download(&client, remote_id))
                    .map_err(|e| CoreError::Network(e.to_string()))?;
                cache.put(&conn, &key, &bytes).map_err(storage)?
            }
        };
        // The cache keeps blobs without an extension; the viewer needs the name.
        let dir = root.join("open").join(&key);
        std::fs::create_dir_all(&dir).map_err(storage)?;
        let out = dir.join(safe_filename(&a.filename));
        std::fs::copy(&cached, &out).map_err(storage)?;
        Ok(Some(out.to_string_lossy().into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChangeListener;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::json;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(10);

    struct Recorder(Mutex<std::sync::mpsc::Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn attachment_json(id: i64, name: &str, size: usize) -> serde_json::Value {
        json!({"id": id, "blob_id": 900 + id, "filename": name, "content_type": "text/plain",
               "byte_size": size, "checksum": "x", "created_at": "2026-01-02T00:00:00.000Z",
               "download_url": format!("/api/v1/attachments/{id}/download")})
    }

    /// Team 5 with issue 1, a direct-upload route and a blob target, all fine.
    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        let put_url = format!("{}/blob-target", rails.base_url());
        rails.json("GET", "/api/v1/teams", json!([{"id": 5, "name": "Core", "identifier": "COR", "role": "owner"}]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([
            {"id": 11, "name": "Backlog", "color": "#6B7280", "position": 0, "category": "backlog"}]));
        rails.json("GET", "/api/v1/teams/5/issues", json!([{
            "id": 1, "identifier": "COR-1", "title": "Issue 1", "priority": "medium", "estimate": null,
            "due_date": null, "lane": {"id": 11, "name": "Backlog"}, "assignee": null, "creator": null,
            "project": null, "labels": [], "created_at": "2026-01-01T00:00:00.000Z",
            "updated_at": "2026-01-01T00:00:00.000Z"}]));
        rails.on("POST", "/api/v1/direct_uploads", move |_| {
            Reply::ok(json!({"signed_id": "sig-1", "filename": "notes.txt",
                             "direct_upload": {"url": put_url, "headers": {}}}))
        });
        rails.json("PUT", "/blob-target", json!({}));
        rails.on("POST", "/api/v1/teams/5/issues/1/attachments", |_| Reply {
            status: 201,
            body: json!([attachment_json(77, "notes.txt", 5)]),
        });
        rails
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let end = Instant::now() + WAIT;
        while !cond() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn queue_len(core: &JaitCore) -> i32 {
        jait_data::db::sync_queue::pending_count(&core.storage().open().unwrap()).unwrap()
    }

    struct Env {
        core: Arc<JaitCore>,
        events: Receiver<Vec<EntityChange>>,
        issue: String,
        dir: std::path::PathBuf,
    }

    fn synced(rails: &FakeRails, tag: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("jait-ffi-att-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core.start_sync().unwrap();
        let count = || -> i64 {
            core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM issues", [], |r| r.get(0)).unwrap()
        };
        wait_for(|| count() == 1);
        core.stop_sync();
        let (tx, events) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        std::thread::sleep(Duration::from_millis(100));
        while events.try_recv().is_ok() {}
        let issue = core
            .storage()
            .open()
            .unwrap()
            .query_row("SELECT id FROM issues WHERE remote_id = 1", [], |r| r.get(0))
            .unwrap();
        Env { core, events, issue, dir }
    }

    fn file(env: &Env, name: &str, bytes: &[u8]) -> String {
        let p = env.dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn queued(o: AttachOutcome) -> AttachmentItem {
        match o {
            AttachOutcome::Queued { attachment } => attachment,
            other => panic!("expected Queued, got {other:?}"),
        }
    }

    fn sync_once(core: &JaitCore) {
        core.start_sync().unwrap();
        wait_for(|| queue_len(core) == 0);
        core.stop_sync();
    }

    #[test]
    fn an_attached_file_is_pending_at_once_and_becomes_a_real_attachment() {
        let rails = rails();
        let env = synced(&rails, "happy");
        let path = file(&env, "notes.txt", b"hello");

        let a = queued(env.core.attach_file(env.issue.clone(), path.clone()).unwrap());
        assert_eq!((a.name.as_str(), a.content_type.as_str(), a.size_bytes), ("notes.txt", "text/plain", 5));
        assert_eq!(a.status, UploadStatus::Queued);
        assert_eq!(a.kind, AttachmentKind::File);
        assert_eq!(env.events.recv_timeout(WAIT).unwrap(), vec![EntityChange { kind: EntityKind::Attachment, ids: vec![a.id.clone()] }]);
        let listed = env.core.issue_attachments(env.issue.clone()).unwrap();
        assert_eq!(listed, vec![a.clone()]);
        // The core kept its own copy: the app can delete the source.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(std::fs::read(a.local_path.as_ref().unwrap()).unwrap(), b"hello");

        // Stop only after the cycle's events are out (stopping aborts the driver).
        env.core.start_sync().unwrap();
        wait_for(|| queue_len(&env.core) == 0);

        let listed = env.core.issue_attachments(env.issue.clone()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, a.id, "same id before and after");
        assert_eq!(listed[0].status, UploadStatus::Synced);
        assert_eq!(listed[0].local_path, None);
        assert_eq!(rails.requests_to("POST", "/api/v1/direct_uploads").len(), 1);
        assert_eq!(rails.requests_to("POST", "/api/v1/teams/5/issues/1/attachments").len(), 1);
        // The synced state reached the app as an event too.
        let end = Instant::now() + WAIT;
        let mut saw = false;
        while !saw && Instant::now() < end {
            if let Ok(c) = env.events.recv_timeout(Duration::from_millis(100)) {
                saw = c.iter().any(|c| c.kind == EntityKind::Attachment);
            }
        }
        assert!(saw, "a change event when the upload landed");
        env.core.stop_sync();
    }

    #[test]
    fn a_refused_upload_shows_failed_and_retry_requeues_it() {
        let rails = rails();
        rails.on("POST", "/api/v1/direct_uploads", |_| Reply {
            status: 422,
            body: json!({"errors": ["Blob is not allowed"]}),
        });
        let env = synced(&rails, "fail");
        let a = queued(env.core.attach_file(env.issue.clone(), file(&env, "notes.txt", b"hello")).unwrap());

        sync_once(&env.core);

        let listed = env.core.issue_attachments(env.issue.clone()).unwrap();
        let UploadStatus::Failed { reason } = &listed[0].status else { panic!("{:?}", listed[0]) };
        assert!(reason.contains("Blob is not allowed"), "{reason}");
        assert_eq!(listed[0].id, a.id);
        assert!(listed[0].local_path.is_some(), "the file is kept for retry");
        assert_eq!(queue_len(&env.core), 0);

        // Retrying only works on a failed file, and queues it again.
        assert!(!env.core.retry_upload("nope".into()).unwrap());
        assert!(env.core.retry_upload(a.id.clone()).unwrap());
        assert_eq!(env.core.issue_attachments(env.issue.clone()).unwrap()[0].status, UploadStatus::Queued);
        assert!(queue_len(&env.core) > 0);

        // Rails accepts it this time.
        let put_url = format!("{}/blob-target", rails.base_url());
        rails.on("POST", "/api/v1/direct_uploads", move |_| {
            Reply::ok(json!({"signed_id": "sig-2", "filename": "notes.txt", "direct_upload": {"url": put_url, "headers": {}}}))
        });
        sync_once(&env.core);
        assert_eq!(env.core.issue_attachments(env.issue.clone()).unwrap()[0].status, UploadStatus::Synced);
    }

    #[test]
    fn a_file_too_big_empty_or_of_a_refused_type_is_rejected_before_it_is_queued() {
        let rails = rails();
        let env = synced(&rails, "refuse");
        let big = env.dir.join("big.png");
        std::fs::File::create(&big).unwrap().set_len(25 * 1024 * 1024 + 1).unwrap();
        let cases = [
            (big.to_string_lossy().into_owned(), "too large"),
            (file(&env, "logo.svg", b"<svg/>"), "not allowed"),
            (file(&env, "empty.txt", b""), "empty"),
            (file(&env, "tool.exe", b"MZ"), "unknown file type"),
            (env.dir.join("gone.txt").to_string_lossy().into_owned(), "can't read"),
        ];
        for (path, why) in cases {
            match env.core.attach_file(env.issue.clone(), path.clone()).unwrap() {
                AttachOutcome::Refused { reason } => assert!(reason.contains(why), "{path}: {reason}"),
                other => panic!("{path}: {other:?}"),
            }
        }
        // The cap itself is fine.
        let exact = env.dir.join("exact.png");
        std::fs::File::create(&exact).unwrap().set_len(25 * 1024 * 1024).unwrap();
        queued(env.core.attach_file(env.issue.clone(), exact.to_string_lossy().into_owned()).unwrap());
        // Only that one reached the queue and the listing.
        assert_eq!(env.core.issue_attachments(env.issue.clone()).unwrap().len(), 1);
        assert_eq!(queue_len(&env.core), 2, "upload + attach for the one good file");
        // An unknown issue is refused too.
        let p = file(&env, "ok.txt", b"x");
        assert!(matches!(env.core.attach_file("nope".into(), p).unwrap(), AttachOutcome::Refused { .. }));
    }

    #[test]
    fn an_inline_image_returns_pending_markdown_and_must_be_an_image() {
        let rails = rails();
        let env = synced(&rails, "inline");
        let doc = file(&env, "notes.pdf", b"%PDF");
        assert!(matches!(
            env.core.attach_inline_image(env.issue.clone(), doc).unwrap(),
            InlineImageOutcome::Refused { reason } if reason.contains("not an image")
        ));

        let png = file(&env, "shot.png", b"\x89PNG\r\n\x1a\nrest");
        let InlineImageOutcome::Queued { markdown, attachment } =
            env.core.attach_inline_image(env.issue.clone(), png).unwrap()
        else {
            panic!()
        };
        let uuid = attachment.placeholder_uuid.clone().unwrap();
        assert_eq!(markdown, format!("![image](jait-pending://{uuid})"));
        assert_eq!(attachment.kind, AttachmentKind::InlineImage);
        assert!(attachment.is_image);
        assert_eq!(attachment.status, UploadStatus::Queued);
        // Inline images upload but have no attach step.
        assert_eq!(queue_len(&env.core), 1);

        // Once the bytes are up it is Uploading, still tied to the same placeholder.
        sync_once(&env.core);
        let listed = env.core.issue_attachments(env.issue.clone()).unwrap();
        assert_eq!(listed[0].status, UploadStatus::Uploading);
        assert_eq!(listed[0].placeholder_uuid.as_deref(), Some(uuid.as_str()));
        assert!(rails.requests_to("POST", "/api/v1/teams/5/issues/1/attachments").is_empty());
    }

    #[test]
    fn a_pending_upload_can_be_removed_but_a_real_attachment_cannot() {
        let rails = rails();
        let env = synced(&rails, "remove");
        let a = queued(env.core.attach_file(env.issue.clone(), file(&env, "notes.txt", b"hello")).unwrap());
        let copy = a.local_path.clone().unwrap();
        assert!(env.core.remove_upload(a.id.clone()).unwrap());
        assert!(env.core.issue_attachments(env.issue.clone()).unwrap().is_empty());
        assert!(!std::path::Path::new(&copy).exists());
        assert!(!env.core.remove_upload(a.id).unwrap());

        let b = queued(env.core.attach_file(env.issue.clone(), file(&env, "notes.txt", b"hello")).unwrap());
        sync_once(&env.core);
        assert!(!env.core.remove_upload(b.id).unwrap(), "synced files are not Pending uploads");
        assert_eq!(env.core.issue_attachments(env.issue.clone()).unwrap().len(), 1);
    }

    #[test]
    fn opening_gives_a_named_local_file_downloading_once() {
        let rails = rails();
        rails.on("GET", "/api/v1/attachments/77/download", |_| Reply::ok(json!("downloaded")));
        let env = synced(&rails, "open");
        let a = queued(env.core.attach_file(env.issue.clone(), file(&env, "notes.txt", b"hello")).unwrap());
        // Pending: the private copy, no download.
        let pending = env.core.open_attachment(a.id.clone()).unwrap().unwrap();
        assert_eq!(std::fs::read(&pending).unwrap(), b"hello");

        sync_once(&env.core);
        let path = env.core.open_attachment(a.id.clone()).unwrap().unwrap();
        assert!(path.ends_with("notes.txt"), "{path}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "\"downloaded\"");
        env.core.open_attachment(a.id).unwrap().unwrap();
        assert_eq!(rails.requests_to("GET", "/api/v1/attachments/77/download").len(), 1);
        assert_eq!(env.core.open_attachment("nope".into()).unwrap(), None);
    }

    #[test]
    fn sizes_read_in_the_largest_fitting_unit() {
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(1_258_291), "1.2 MB");
    }
}
