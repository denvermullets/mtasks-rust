//! Snapshot encode (docs/adr/0009): a libghostty binary snapshot of a Terminal, screen
//! first, then history. The bytes are libghostty's own record stream: a 10-byte envelope
//! (`"GHOSTSNP"` + u16 LE version), then CRC'd records. Everything a client needs to draw
//! comes before the READY marker; older history pages and FINISH follow it. JRST-780 decodes.
use libghostty_vt::snapshot::Decoder;
use libghostty_vt::Terminal;
use std::io::Read;

/// Bytes of unfinished escape sequence a Terminal remembers, so a snapshot can be taken
/// mid-sequence. Host and clients must agree (ADR 0009).
pub const CONTINUATION_MAX_BYTES: usize = 64 * 1024;

/// An encoded snapshot. `bytes[..ready_offset]` ends exactly after the READY record: a
/// client can decode and draw from that prefix alone. `bytes[ready_offset..]` is history
/// pages then FINISH. Feeds `jait_proto` `split_snapshot(id, seq, bytes, ready_offset)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The snapshot format version (libghostty's envelope version, bytes 8..10).
    pub format: u32,
    pub bytes: Vec<u8>,
    pub ready_offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotError {
    /// libghostty refused to encode (for example, continuation tracking was off).
    Encode(String),
    /// The encoded bytes did not parse as a snapshot (an internal error).
    Malformed(String),
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapshotError::Encode(e) => write!(f, "snapshot encode failed: {e}"),
            SnapshotError::Malformed(e) => write!(f, "snapshot is malformed: {e}"),
        }
    }
}
impl std::error::Error for SnapshotError {}

/// Counts bytes the decoder consumes, so the READY offset is exact.
struct Counting<'a> {
    rest: &'a [u8],
    read: usize,
}
impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.rest.read(buf)?;
        self.read += n;
        Ok(n)
    }
}

pub(super) fn encode(term: &mut Terminal<'static, 'static>) -> Result<Snapshot, SnapshotError> {
    let mut bytes = Vec::new();
    term.encode_snapshot(&mut bytes).map_err(|e| SnapshotError::Encode(e.to_string()))?;
    if bytes.len() < 10 || &bytes[..8] != b"GHOSTSNP" {
        return Err(SnapshotError::Malformed("missing envelope".into()));
    }
    let format = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    // Decode up to READY from a reader that counts what it consumes.
    let mut src = Counting { rest: &bytes, read: 0 };
    let ready = {
        let decoder = Decoder::new(&mut src).map_err(|e| SnapshotError::Malformed(e.to_string()))?;
        decoder.ready().map(drop).map_err(|e| SnapshotError::Malformed(e.to_string()))
    };
    ready?;
    let ready_offset = src.read;
    Ok(Snapshot { format, bytes, ready_offset })
}

/// Decode a whole snapshot into a Terminal, keeping continuation tracking on so it can be
/// snapshotted again. History is applied page by page (newest first).
pub(super) fn decode(bytes: &[u8]) -> Result<Terminal<'static, 'static>, SnapshotError> {
    let bad = |e: libghostty_vt::Error| SnapshotError::Malformed(e.to_string());
    let mut decoder = Decoder::new_buf(bytes).map_err(bad)?;
    decoder.set_max_continuation_bytes(CONTINUATION_MAX_BYTES).map_err(bad)?;
    decoder.set_retain_continuation(true).map_err(bad)?;
    decoder.decode().map_err(bad)
}

/// Decode only the renderable prefix of a snapshot (everything through READY): the
/// Terminal can be drawn and fed live bytes at once. Its older history is not
/// restored; a client that wants it decodes the whole snapshot when it has arrived.
pub(super) fn decode_ready(prefix: &[u8]) -> Result<Terminal<'static, 'static>, SnapshotError> {
    let bad = |e: libghostty_vt::Error| SnapshotError::Malformed(e.to_string());
    let mut decoder = Decoder::new_buf(prefix).map_err(bad)?;
    decoder.set_max_continuation_bytes(CONTINUATION_MAX_BYTES).map_err(bad)?;
    decoder.set_retain_continuation(true).map_err(bad)?;
    Ok(decoder.ready().map_err(bad)?.into_terminal())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(rows: usize) -> Terminal<'static, 'static> {
        let mut t: Terminal<'static, 'static> = Terminal::new(80, 24).unwrap();
        t.set_scrollback_max_lines(Some(rows)).unwrap();
        t.set_continuation_max_bytes(CONTINUATION_MAX_BYTES).unwrap();
        t
    }

    #[test]
    fn ready_prefix_decodes_alone_and_one_byte_less_does_not() {
        let mut t = term(10_000);
        t.vt_write(b"hello\r\n");
        let s = encode(&mut t).unwrap();
        assert!(s.ready_offset > 10 && s.ready_offset <= s.bytes.len());
        assert!(Decoder::new_buf(&s.bytes[..s.ready_offset]).unwrap().ready().is_ok());
        assert!(Decoder::new_buf(&s.bytes[..s.ready_offset - 1]).unwrap().ready().is_err());
    }

    #[test]
    fn the_ready_prefix_alone_restores_a_drawable_terminal() {
        let mut t = term(10_000);
        t.vt_write(b"hello\r\n");
        let s = encode(&mut t).unwrap();
        let t2 = decode_ready(&s.bytes[..s.ready_offset]).unwrap();
        assert_eq!((t2.cols().unwrap(), t2.rows().unwrap()), (80, 24));
        assert!(decode_ready(&s.bytes[..s.ready_offset - 1]).is_err());
    }
}
