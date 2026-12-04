//! Opening a cached Attachment in the system's default app.
//!
//! Cache blobs have no file extension, so the default app couldn't pick a
//! handler. [`materialize`] copies the blob to `<root>/open/<key>/<filename>`
//! first; that folder is not part of the cache index or the outbox.

use std::path::{Path, PathBuf};

use crate::db::attachments::Attachment;

/// Cache key for an Attachment: its blob id when known, else its remote id.
/// `None` for an Attachment that was never uploaded (nothing to download).
pub fn blob_key(a: &Attachment) -> Option<String> {
    match (a.blob_id, a.remote_id) {
        (Some(b), _) => Some(format!("blob-{b}")),
        (None, Some(r)) => Some(format!("att-{r}")),
        (None, None) => None,
    }
}

/// A filename safe to create on disk: path separators and control characters
/// become `_`; empty or dot-only names fall back to `file`.
pub fn safe_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == ':' || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '.') {
        "file".to_string()
    } else {
        cleaned
    }
}

/// Image format of `bytes` from its magic number, as a file extension.
pub fn sniff_image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else {
        None
    }
}

/// `filename` with `.<sniffed>` appended when the bytes are an image but the
/// name has no image extension. Inline images are named after their alt text
/// ("image", "Screenshot 2026-12-04 at 10.15.32"), and an extensionless file
/// makes `open` pick TextEdit instead of Preview (JRST-619).
pub fn with_image_extension(filename: &str, head: &[u8]) -> String {
    let Some(ext) = sniff_image_extension(head) else {
        return filename.to_string();
    };
    let has_image_ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
        });
    if has_image_ext {
        filename.to_string()
    } else {
        format!("{filename}.{ext}")
    }
}

/// Copy a cached blob to `<root>/open/<key>/<safe filename>` and return that
/// path. An image whose name lacks an image extension gets one, so the
/// default app is an image viewer.
pub fn materialize(root: &Path, key: &str, filename: &str, cached: &Path) -> std::io::Result<PathBuf> {
    let dir = root.join("open").join(key);
    std::fs::create_dir_all(&dir)?;
    let mut head = [0u8; 16];
    let n = {
        use std::io::Read;
        std::fs::File::open(cached)?.read(&mut head)?
    };
    let dest = dir.join(safe_filename(&with_image_extension(filename, &head[..n])));
    std::fs::copy(cached, &dest)?;
    Ok(dest)
}

/// Hand `path` to the OS default app (macOS `open`).
pub fn open_in_default_app(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("open").arg(path).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::attachments::UploadState;

    fn att(blob_id: Option<i64>, remote_id: Option<i64>) -> Attachment {
        Attachment {
            id: "l".into(),
            remote_id,
            owner_kind: crate::db::attachments::OwnerKind::Issue,
            owner_id: "o".into(),
            blob_id,
            filename: "a.pdf".into(),
            content_type: "application/pdf".into(),
            byte_size: 1,
            checksum: None,
            created_at: "t".into(),
            upload_state: UploadState::Synced,
            failure_reason: None,
            outbox_path: None,
            upload_kind: crate::db::attachments::UploadKind::Attachment,
            placeholder_uuid: None,
            signed_id: None,
            blob_filename: None,
        }
    }

    #[test]
    fn key_prefers_blob_id_then_remote_id() {
        assert_eq!(blob_key(&att(Some(7), Some(9))).as_deref(), Some("blob-7"));
        assert_eq!(blob_key(&att(None, Some(9))).as_deref(), Some("att-9"));
        assert_eq!(blob_key(&att(None, None)), None);
    }

    #[test]
    fn filenames_cannot_escape_the_folder() {
        assert_eq!(safe_filename("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(safe_filename("Q3 report.pdf"), "Q3 report.pdf");
        assert_eq!(safe_filename(".."), "file");
        assert_eq!(safe_filename("  "), "file");
    }

    #[test]
    fn materialize_copies_under_the_real_filename() {
        let dir = std::env::temp_dir().join(format!("mt-open-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let blob = dir.join("blob");
        std::fs::write(&blob, b"hello").unwrap();
        let out = materialize(&dir, "blob-7", "notes.txt", &blob).unwrap();
        assert_eq!(out, dir.join("open/blob-7/notes.txt"));
        assert_eq!(std::fs::read(&out).unwrap(), b"hello");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0";

    #[test]
    fn extensionless_images_get_their_sniffed_extension() {
        assert_eq!(with_image_extension("image", PNG), "image.png");
        assert_eq!(with_image_extension("Screenshot at 10.15.32", &[0xFF, 0xD8, 0xFF, 0xE0]), "Screenshot at 10.15.32.jpg");
        assert_eq!(with_image_extension("shot.PNG", PNG), "shot.PNG");
        assert_eq!(with_image_extension("photo.jpeg", PNG), "photo.jpeg");
        assert_eq!(with_image_extension("notes", b"hello"), "notes");
        assert_eq!(with_image_extension("a.gif", b"GIF89a.."), "a.gif");
        assert_eq!(with_image_extension("w", b"RIFF\0\0\0\0WEBPVP8 "), "w.webp");
    }

    #[test]
    fn materialize_names_an_extensionless_image_for_preview() {
        let dir = std::env::temp_dir().join(format!("mt-open-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let blob = dir.join("blob");
        std::fs::write(&blob, PNG).unwrap();
        let out = materialize(&dir, "inline-k", "image", &blob).unwrap();
        assert_eq!(out, dir.join("open/inline-k/image.png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
