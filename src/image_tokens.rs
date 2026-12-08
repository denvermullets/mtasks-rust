//! Short `[image N]` tokens for pasted images in the comment and reply
//! composers (JRST-615).
//!
//! A paste stores `![image](jait-pending://<uuid>)` (see `files::paste`). That
//! markdown is long and easy to break while editing, so the composer shows
//! `[image N]` instead and keeps a per-draft map from N to the placeholder
//! uuid. [`ImageTokens::expand`] turns the tokens back into the placeholder
//! markdown when the body is saved, so the sync and rewrite path is unchanged.
//!
//! Rules:
//! * Numbers count up per draft and are never reused, even after an image is
//!   removed.
//! * A token with no mapping (its image was removed, or it was typed by hand)
//!   stays literal text.
//! * Blob-URL images (already uploaded) are left as markdown.
//!
//! Pure: no iced, no SQLite.

use jait_core::mentions::{body_segments, BodySegment, ImageBlock, ImageKind, PENDING_SCHEME};

const OPEN: &str = "[image ";

/// The token for image number `n`.
pub fn token(n: u32) -> String {
    format!("{OPEN}{n}]")
}

/// The placeholder markdown a token stands for.
fn placeholder(uuid: &str) -> String {
    format!("![image]({PENDING_SCHEME}{uuid})")
}

/// One `[image N]` in a text, as byte offsets. Only the canonical form counts:
/// one space, decimal digits with no leading zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Found {
    start: usize,
    end: usize,
    n: u32,
}

fn find_tokens(text: &str) -> Vec<Found> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = text[i..].find(OPEN) {
        let start = i + off;
        let digits_at = start + OPEN.len();
        let digits_len = text[digits_at..].bytes().take_while(u8::is_ascii_digit).count();
        let close = digits_at + digits_len;
        let canonical = digits_len > 0
            && text.as_bytes()[digits_at] != b'0'
            && text.as_bytes().get(close) == Some(&b']');
        match canonical.then(|| text[digits_at..close].parse::<u32>().ok()).flatten() {
            Some(n) => {
                out.push(Found { start, end: close + 1, n });
                i = close + 1;
            }
            None => i = digits_at,
        }
    }
    out
}

/// The token map of one composer draft.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageTokens {
    /// Token number to placeholder uuid, in the order they were assigned.
    map: Vec<(u32, String)>,
    /// Lowest number not handed out yet.
    next: u32,
}

impl ImageTokens {
    fn uuid_of(&self, n: u32) -> Option<&str> {
        self.map.iter().find(|(k, _)| *k == n).map(|(_, u)| u.as_str())
    }

    fn number_of(&self, uuid: &str) -> Option<u32> {
        self.map.iter().find(|(_, u)| u == uuid).map(|(k, _)| *k)
    }

    /// A fresh number for `uuid`, above every number used so far and every
    /// token already in `draft` (so a hand-typed `[image 9]` never starts
    /// meaning an image).
    fn assign(&mut self, uuid: &str, draft: &str) -> u32 {
        if let Some(n) = self.number_of(uuid) {
            return n;
        }
        let typed = find_tokens(draft).iter().map(|f| f.n).max().unwrap_or(0);
        let n = self.next.max(typed + 1).max(1);
        self.next = n + 1;
        self.map.push((n, uuid.to_string()));
        n
    }

    /// Replace every pending-placeholder image in `text` with its token,
    /// assigning numbers to uuids not seen yet. `draft` is the rest of the
    /// composer text, checked for hand-typed tokens. Blob images and anything
    /// else stay as they are.
    pub fn collapse(&mut self, text: &str, draft: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for seg in body_segments(text, "") {
            match seg {
                BodySegment::Text(t) => out.push_str(t),
                BodySegment::Image(ImageBlock { kind: ImageKind::Pending(uuid), .. }) => {
                    let context = format!("{draft}{text}");
                    out.push_str(&token(self.assign(uuid, &context)));
                }
                BodySegment::Image(ImageBlock { alt, src, .. }) => {
                    out.push_str(&format!("![{alt}]({src})"));
                }
            }
        }
        out
    }

    /// Replace every mapped token in `text` with its placeholder markdown.
    /// Unmapped tokens and everything else are left byte for byte.
    pub fn expand(&self, text: &str) -> String {
        if self.map.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for f in find_tokens(text) {
            if let Some(uuid) = self.uuid_of(f.n) {
                out.push_str(&text[last..f.start]);
                out.push_str(&placeholder(uuid));
                last = f.end;
            }
        }
        out.push_str(&text[last..]);
        out
    }

    /// Drop `uuid`'s image from `text`: its first token, or failing that its
    /// raw placeholder markdown. The mapping goes too, so the number then reads
    /// as literal text and is never handed out again.
    pub fn remove(&mut self, text: &str, uuid: &str) -> String {
        let removed = match self.number_of(uuid) {
            Some(n) => {
                self.map.retain(|(k, _)| *k != n);
                find_tokens(text)
                    .into_iter()
                    .find(|f| f.n == n)
                    .map(|f| format!("{}{}", &text[..f.start], &text[f.end..]))
            }
            None => None,
        };
        removed.unwrap_or_else(|| jait_core::mentions::strip_placeholder(text, uuid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const U1: &str = "11111111-1111-4111-8111-111111111111";
    const U2: &str = "22222222-2222-4222-8222-222222222222";
    const U3: &str = "33333333-3333-4333-8333-333333333333";

    fn ph(u: &str) -> String {
        placeholder(u)
    }

    #[test]
    fn paste_collapses_to_numbered_tokens() {
        let mut t = ImageTokens::default();
        assert_eq!(t.collapse(&ph(U1), ""), "[image 1]");
        assert_eq!(t.collapse(&ph(U2), "a [image 1]"), "[image 2]");
        assert_eq!(t.expand("a [image 1] b [image 2]"), format!("a {} b {}", ph(U1), ph(U2)));
    }

    #[test]
    fn round_trip_with_several_images() {
        let mut t = ImageTokens::default();
        let md = format!("see {}\nand {} then {} end", ph(U1), ph(U2), ph(U3));
        let draft = t.collapse(&md, "");
        assert_eq!(draft, "see [image 1]\nand [image 2] then [image 3] end");
        assert_eq!(t.expand(&draft), md);
        assert_eq!(t.collapse(&t.clone().expand(&draft), ""), draft);
    }

    #[test]
    fn same_uuid_keeps_its_number() {
        let mut t = ImageTokens::default();
        let md = format!("{} {}", ph(U1), ph(U1));
        assert_eq!(t.collapse(&md, ""), "[image 1] [image 1]");
    }

    #[test]
    fn unmapped_tokens_stay_literal() {
        let mut t = ImageTokens::default();
        t.collapse(&ph(U1), "");
        assert_eq!(t.expand("[image 9] [image 1]"), format!("[image 9] {}", ph(U1)));
        assert_eq!(ImageTokens::default().expand("[image 9]"), "[image 9]");
    }

    #[test]
    fn only_canonical_tokens_expand() {
        let mut t = ImageTokens::default();
        t.collapse(&ph(U1), "");
        for s in ["[image 01]", "[image  1]", "[Image 1]", "[image 1", "[image ]", "[image 1x]"] {
            assert_eq!(t.expand(s), s);
        }
        assert_eq!(t.expand("[image [image 1]"), format!("[image {}", ph(U1)));
    }

    #[test]
    fn numbers_are_not_reused_after_removal() {
        let mut t = ImageTokens::default();
        let draft = t.collapse(&format!("{} {}", ph(U1), ph(U2)), "");
        let draft = t.remove(&draft, U2);
        assert_eq!(draft, "[image 1] ");
        assert_eq!(t.collapse(&ph(U3), &draft), "[image 3]");
        // The removed number, typed again, is literal.
        assert_eq!(t.expand("[image 2]"), "[image 2]");
    }

    #[test]
    fn hand_typed_numbers_are_skipped() {
        let mut t = ImageTokens::default();
        assert_eq!(t.collapse(&ph(U1), "note [image 9] here"), "[image 10]");
        assert_eq!(t.expand("[image 9] [image 10]"), format!("[image 9] {}", ph(U1)));
    }

    #[test]
    fn remove_falls_back_to_raw_markdown() {
        let mut t = ImageTokens::default();
        let text = format!("a {} b", ph(U1));
        assert_eq!(t.remove(&text, U1), "a  b");
    }

    #[test]
    fn blob_images_stay_markdown() {
        let mut t = ImageTokens::default();
        let blob = "![x](/rails/active_storage/blobs/redirect/sig/a.png)";
        let md = format!("{blob} {}", ph(U1));
        assert_eq!(t.collapse(&md, ""), format!("{blob} [image 1]"));
    }

    #[test]
    fn multibyte_text_survives() {
        let mut t = ImageTokens::default();
        let md = format!("héllo 🎉 {} ✓", ph(U1));
        let draft = t.collapse(&md, "");
        assert_eq!(draft, "héllo 🎉 [image 1] ✓");
        assert_eq!(t.expand(&draft), md);
    }
}
