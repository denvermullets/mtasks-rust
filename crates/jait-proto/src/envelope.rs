//! Binary envelope for Terminal streams (JRST-782, ADR 0009 / 0011).
//!
//! One WebSocket binary message carries exactly one frame, at most [`MAX_FRAME`] bytes.
//!
//! ```text
//! offset  size  field
//! 0       1     kind      1 Output, 2 Resize, 3 SnapshotPart, 4 VtReemit
//! 1       1     flags     bit0 READY, bit1 END (snapshot kinds only; else 0)
//! 2       8     seq       u64 big-endian, per Terminal
//! 10      1     id_len    Terminal id length in bytes (1..=255)
//! 11      id_len           Terminal id, UTF-8
//! ..      rest  payload   Output/SnapshotPart/VtReemit: raw bytes
//!                         Resize: cols, rows, cell_w, cell_h as u16 big-endian (8 bytes)
//! ```
//!
//! Output: each frame has its own seq (consecutive when a chunk was split). Resize
//! is an event in the same seq'd stream. Snapshot parts and VT re-emit parts all carry the
//! seq the snapshot is current as of; the client follows from seq + 1. Parts arrive in
//! order. READY marks the part after which the screen can be drawn (history pages follow);
//! END marks the last part. A VT re-emit is the version-mismatch fallback and has no READY.

use std::borrow::Cow;
use std::fmt;

/// Largest frame on the wire, header included.
pub const MAX_FRAME: usize = 64 * 1024;
/// Longest Terminal id the header can carry.
pub const MAX_ID_LEN: usize = 255;

const KIND_OUTPUT: u8 = 1;
const KIND_RESIZE: u8 = 2;
const KIND_SNAPSHOT: u8 = 3;
const KIND_REEMIT: u8 = 4;
const FLAG_READY: u8 = 1;
const FLAG_END: u8 = 2;
const FIXED_HEADER: usize = 11;
const RESIZE_LEN: usize = 8;

/// Terminal size carried in the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Output(Vec<u8>),
    Resize(Size),
    SnapshotPart { ready: bool, end: bool, data: Vec<u8> },
    VtReemit { end: bool, data: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub terminal_id: String,
    pub seq: u64,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvelopeError {
    /// Shorter than the header it declares.
    Truncated,
    /// Longer than [`MAX_FRAME`].
    TooLarge,
    UnknownKind(u8),
    /// Flags set on a kind that doesn't use them, or an unknown flag bit.
    BadFlags(u8),
    EmptyId,
    IdTooLong,
    BadId,
    /// Resize payload isn't 8 bytes.
    BadResize,
    /// Snapshot parts out of order, or a part after END.
    OutOfOrder,
    /// Frame doesn't belong to the snapshot being assembled.
    Mismatch,
}

impl fmt::Display for EnvelopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bad frame: {self:?}")
    }
}
impl std::error::Error for EnvelopeError {}

impl Frame {
    pub fn new(terminal_id: impl Into<String>, seq: u64, body: Body) -> Self {
        Frame { terminal_id: terminal_id.into(), seq, body }
    }

    pub fn encode(&self) -> Result<Vec<u8>, EnvelopeError> {
        let id = self.terminal_id.as_bytes();
        if id.is_empty() {
            return Err(EnvelopeError::EmptyId);
        }
        if id.len() > MAX_ID_LEN {
            return Err(EnvelopeError::IdTooLong);
        }
        let (kind, flags, payload): (u8, u8, Cow<[u8]>) = match &self.body {
            Body::Output(d) => (KIND_OUTPUT, 0, d.as_slice().into()),
            Body::Resize(s) => {
                let mut p = Vec::with_capacity(RESIZE_LEN);
                for v in [s.cols, s.rows, s.cell_w, s.cell_h] {
                    p.extend_from_slice(&v.to_be_bytes());
                }
                (KIND_RESIZE, 0, p.into())
            }
            Body::SnapshotPart { ready, end, data } => (
                KIND_SNAPSHOT,
                if *ready { FLAG_READY } else { 0 } | if *end { FLAG_END } else { 0 },
                data.as_slice().into(),
            ),
            Body::VtReemit { end, data } => {
                (KIND_REEMIT, if *end { FLAG_END } else { 0 }, data.as_slice().into())
            }
        };
        let total = FIXED_HEADER + id.len() + payload.len();
        if total > MAX_FRAME {
            return Err(EnvelopeError::TooLarge);
        }
        let mut out = Vec::with_capacity(total);
        out.push(kind);
        out.push(flags);
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.push(id.len() as u8);
        out.extend_from_slice(id);
        out.extend_from_slice(&payload);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Frame, EnvelopeError> {
        if bytes.len() > MAX_FRAME {
            return Err(EnvelopeError::TooLarge);
        }
        if bytes.len() < FIXED_HEADER {
            return Err(EnvelopeError::Truncated);
        }
        let (kind, flags) = (bytes[0], bytes[1]);
        let seq = u64::from_be_bytes(bytes[2..10].try_into().unwrap());
        let id_len = bytes[10] as usize;
        if id_len == 0 {
            return Err(EnvelopeError::EmptyId);
        }
        let rest = &bytes[FIXED_HEADER..];
        if rest.len() < id_len {
            return Err(EnvelopeError::Truncated);
        }
        let (id, payload) = rest.split_at(id_len);
        let terminal_id = std::str::from_utf8(id).map_err(|_| EnvelopeError::BadId)?.to_owned();
        if flags & !(FLAG_READY | FLAG_END) != 0 {
            return Err(EnvelopeError::BadFlags(flags));
        }
        let ready = flags & FLAG_READY != 0;
        let end = flags & FLAG_END != 0;
        let body = match kind {
            KIND_OUTPUT | KIND_RESIZE if flags != 0 => return Err(EnvelopeError::BadFlags(flags)),
            KIND_OUTPUT => Body::Output(payload.to_vec()),
            KIND_RESIZE => {
                if payload.len() != RESIZE_LEN {
                    return Err(EnvelopeError::BadResize);
                }
                let v = |i: usize| u16::from_be_bytes([payload[i], payload[i + 1]]);
                Body::Resize(Size { cols: v(0), rows: v(2), cell_w: v(4), cell_h: v(6) })
            }
            KIND_SNAPSHOT => Body::SnapshotPart { ready, end, data: payload.to_vec() },
            KIND_REEMIT if ready => return Err(EnvelopeError::BadFlags(flags)),
            KIND_REEMIT => Body::VtReemit { end, data: payload.to_vec() },
            k => return Err(EnvelopeError::UnknownKind(k)),
        };
        Ok(Frame { terminal_id, seq, body })
    }
}

fn chunk_size(terminal_id: &str) -> Result<usize, EnvelopeError> {
    if terminal_id.is_empty() {
        return Err(EnvelopeError::EmptyId);
    }
    if terminal_id.len() > MAX_ID_LEN {
        return Err(EnvelopeError::IdTooLong);
    }
    Ok(MAX_FRAME - FIXED_HEADER - terminal_id.len())
}

/// Split output bytes into frames with consecutive seqs starting at `first_seq`.
/// Empty input gives no frames. The next free seq is `first_seq + frames.len()`.
pub fn split_output(
    terminal_id: &str,
    first_seq: u64,
    bytes: &[u8],
) -> Result<Vec<Frame>, EnvelopeError> {
    let n = chunk_size(terminal_id)?;
    Ok(bytes
        .chunks(n)
        .enumerate()
        .map(|(i, c)| Frame::new(terminal_id, first_seq + i as u64, Body::Output(c.to_vec())))
        .collect())
}

/// Split a snapshot taken as of `seq`. `ready_offset` is the byte offset where the screen
/// part ends (clamped to the length); the part ending there carries READY. The last part
/// carries END.
pub fn split_snapshot(
    terminal_id: &str,
    seq: u64,
    bytes: &[u8],
    ready_offset: usize,
) -> Result<Vec<Frame>, EnvelopeError> {
    let n = chunk_size(terminal_id)?;
    let ready_at = ready_offset.min(bytes.len());
    let (screen, history) = bytes.split_at(ready_at);
    let mut parts: Vec<(bool, &[u8])> = Vec::new();
    if screen.is_empty() {
        parts.push((true, screen));
    } else {
        let chunks: Vec<&[u8]> = screen.chunks(n).collect();
        let last = chunks.len() - 1;
        parts.extend(chunks.into_iter().enumerate().map(|(i, c)| (i == last, c)));
    }
    parts.extend(history.chunks(n).map(|c| (false, c)));
    let last = parts.len() - 1;
    Ok(parts
        .into_iter()
        .enumerate()
        .map(|(i, (ready, c))| {
            Frame::new(
                terminal_id,
                seq,
                Body::SnapshotPart { ready, end: i == last, data: c.to_vec() },
            )
        })
        .collect())
}

/// Split a VT re-emit (version-mismatch fallback) taken as of `seq`.
pub fn split_reemit(terminal_id: &str, seq: u64, bytes: &[u8]) -> Result<Vec<Frame>, EnvelopeError> {
    let n = chunk_size(terminal_id)?;
    if bytes.is_empty() {
        return Ok(vec![Frame::new(terminal_id, seq, Body::VtReemit { end: true, data: vec![] })]);
    }
    let count = bytes.chunks(n).count();
    Ok(bytes
        .chunks(n)
        .enumerate()
        .map(|(i, c)| {
            Frame::new(terminal_id, seq, Body::VtReemit { end: i + 1 == count, data: c.to_vec() })
        })
        .collect())
}

/// What an [`Assembler`] learned from a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// More parts needed.
    Pending,
    /// The screen part is complete: bytes so far are enough to draw. Fires once.
    Ready,
    /// Last part arrived: the whole payload, in order.
    Done(Vec<u8>),
}

/// Reassembles one snapshot (or VT re-emit) from its parts, checking order and identity.
#[derive(Debug, Default)]
pub struct Assembler {
    key: Option<(String, u64, bool)>,
    buf: Vec<u8>,
    ready_at: Option<usize>,
    finished: bool,
}

impl Assembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes received so far.
    pub fn bytes(&self) -> &[u8] {
        &self.buf
    }

    /// Offset where the screen part ended, once READY arrived.
    pub fn ready_at(&self) -> Option<usize> {
        self.ready_at
    }

    pub fn push(&mut self, frame: &Frame) -> Result<Progress, EnvelopeError> {
        let (ready, end, data, is_snapshot) = match &frame.body {
            Body::SnapshotPart { ready, end, data } => (*ready, *end, data, true),
            Body::VtReemit { end, data } => (false, *end, data, false),
            _ => return Err(EnvelopeError::Mismatch),
        };
        if self.finished {
            return Err(EnvelopeError::OutOfOrder);
        }
        let key = (frame.terminal_id.clone(), frame.seq, is_snapshot);
        match &self.key {
            None => self.key = Some(key),
            Some(k) if *k == key => {}
            Some(_) => return Err(EnvelopeError::Mismatch),
        }
        if ready && self.ready_at.is_some() {
            return Err(EnvelopeError::OutOfOrder);
        }
        self.buf.extend_from_slice(data);
        if end {
            self.finished = true;
            return Ok(Progress::Done(std::mem::take(&mut self.buf)));
        }
        if ready {
            self.ready_at = Some(self.buf.len());
            return Ok(Progress::Ready);
        }
        Ok(Progress::Pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b0c2a4e-6f3a-4a52-9d44-2f6f0a1d7c10";

    fn rt(f: Frame) {
        let bytes = f.encode().unwrap();
        assert!(bytes.len() <= MAX_FRAME);
        assert_eq!(Frame::decode(&bytes).unwrap(), f);
    }

    #[test]
    fn every_kind_round_trips() {
        rt(Frame::new(ID, 1, Body::Output(b"hello\x1b[0m".to_vec())));
        rt(Frame::new(ID, u64::MAX, Body::Output(vec![])));
        rt(Frame::new(ID, 2, Body::Resize(Size { cols: 80, rows: 24, cell_w: 9, cell_h: 18 })));
        for (ready, end) in [(false, false), (true, false), (false, true), (true, true)] {
            rt(Frame::new(ID, 3, Body::SnapshotPart { ready, end, data: vec![1, 2, 3] }));
        }
        rt(Frame::new(ID, 4, Body::VtReemit { end: true, data: b"abc".to_vec() }));
        rt(Frame::new(ID, 4, Body::VtReemit { end: false, data: vec![] }));
    }

    #[test]
    fn header_layout_is_stable() {
        let b = Frame::new("ab", 0x0102, Body::Output(vec![9])).encode().unwrap();
        assert_eq!(b, vec![1, 0, 0, 0, 0, 0, 0, 0, 1, 2, 2, b'a', b'b', 9]);
    }

    #[test]
    fn big_output_splits_and_reassembles_in_order() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let frames = split_output(ID, 10, &data).unwrap();
        assert!(frames.len() > 4);
        let mut out = Vec::new();
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.seq, 10 + i as u64);
            let wire = f.encode().unwrap();
            assert!(wire.len() <= MAX_FRAME);
            match Frame::decode(&wire).unwrap().body {
                Body::Output(d) => out.extend(d),
                _ => panic!(),
            }
        }
        assert_eq!(out, data);
        assert!(split_output(ID, 0, &[]).unwrap().is_empty());
    }

    #[test]
    fn snapshot_splits_with_ready_and_end() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 7) as u8).collect();
        let frames = split_snapshot(ID, 5, &data, 100_000).unwrap();
        let mut asm = Assembler::new();
        let mut events = Vec::new();
        for f in &frames {
            let f = Frame::decode(&f.encode().unwrap()).unwrap();
            events.push(asm.push(&f).unwrap());
            if events.last() == Some(&Progress::Ready) {
                assert_eq!(asm.ready_at(), Some(100_000));
                assert_eq!(asm.bytes(), &data[..100_000]);
            }
        }
        assert_eq!(events.iter().filter(|e| **e == Progress::Ready).count(), 1);
        assert_eq!(events.pop(), Some(Progress::Done(data)));
    }

    #[test]
    fn snapshot_edge_cases() {
        let f = split_snapshot(ID, 1, b"abc", 3).unwrap();
        assert_eq!(f.len(), 1);
        assert!(matches!(f[0].body, Body::SnapshotPart { ready: true, end: true, .. }));
        let f = split_snapshot(ID, 1, &[], 0).unwrap();
        assert_eq!(f.len(), 1);
        let f = split_snapshot(ID, 1, b"abc", 0).unwrap();
        assert_eq!(f.len(), 2);
    }

    #[test]
    fn reemit_splits_and_reassembles() {
        let data = vec![7u8; 150_000];
        let frames = split_reemit(ID, 9, &data).unwrap();
        let mut asm = Assembler::new();
        let mut last = Progress::Pending;
        for f in &frames {
            last = asm.push(f).unwrap();
        }
        assert_eq!(last, Progress::Done(data));
    }

    #[test]
    fn assembler_rejects_bad_sequences() {
        let frames = split_snapshot(ID, 1, &vec![0; 150_000], 10).unwrap();
        let mut asm = Assembler::new();
        asm.push(&frames[0]).unwrap();
        let mut other = frames[1].clone();
        other.seq = 2;
        assert_eq!(asm.push(&other), Err(EnvelopeError::Mismatch));
        let mut asm = Assembler::new();
        for f in &frames {
            asm.push(f).unwrap();
        }
        assert_eq!(asm.push(&frames[0]), Err(EnvelopeError::OutOfOrder));
        assert_eq!(
            Assembler::new().push(&Frame::new(ID, 1, Body::Output(vec![]))),
            Err(EnvelopeError::Mismatch)
        );
    }

    #[test]
    fn malformed_frames_error_without_panicking() {
        let good = Frame::new(ID, 1, Body::Resize(Size { cols: 1, rows: 1, cell_w: 1, cell_h: 1 }))
            .encode()
            .unwrap();
        for n in 0..good.len() {
            assert!(Frame::decode(&good[..n]).is_err(), "len {n}");
        }
        let mut bad = good.clone();
        bad[0] = 99;
        assert_eq!(Frame::decode(&bad), Err(EnvelopeError::UnknownKind(99)));
        let mut bad = good.clone();
        bad[1] = 0x80;
        assert_eq!(Frame::decode(&bad), Err(EnvelopeError::BadFlags(0x80)));
        let mut bad = good.clone();
        bad[1] = FLAG_END;
        assert!(Frame::decode(&bad).is_err());
        let mut bad = good.clone();
        bad[10] = 0;
        assert_eq!(Frame::decode(&bad), Err(EnvelopeError::EmptyId));
        let mut bad = good.clone();
        bad[11] = 0xff;
        assert_eq!(Frame::decode(&bad), Err(EnvelopeError::BadId));
        assert_eq!(Frame::decode(&vec![0u8; MAX_FRAME + 1]), Err(EnvelopeError::TooLarge));
        let mut bad = good.clone();
        bad[10] = 255;
        assert_eq!(Frame::decode(&bad), Err(EnvelopeError::Truncated));
        let mut bad =
            Frame::new(ID, 1, Body::VtReemit { end: true, data: vec![] }).encode().unwrap();
        bad[1] = FLAG_READY;
        assert!(Frame::decode(&bad).is_err());
        let mut x: u32 = 12345;
        for len in 0..200 {
            let junk: Vec<u8> = (0..len)
                .map(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x >> 24) as u8
                })
                .collect();
            let _ = Frame::decode(&junk);
        }
    }

    #[test]
    fn encode_rejects_oversize_and_bad_ids() {
        let big = Frame::new(ID, 1, Body::Output(vec![0; MAX_FRAME]));
        assert_eq!(big.encode(), Err(EnvelopeError::TooLarge));
        assert_eq!(Frame::new("", 1, Body::Output(vec![])).encode(), Err(EnvelopeError::EmptyId));
        let long = "x".repeat(256);
        assert_eq!(
            Frame::new(long.clone(), 1, Body::Output(vec![])).encode(),
            Err(EnvelopeError::IdTooLong)
        );
        assert!(split_output(&long, 0, b"a").is_err());
    }

    #[test]
    fn max_size_frame_fits_exactly() {
        let n = MAX_FRAME - FIXED_HEADER - ID.len();
        let f = Frame::new(ID, 1, Body::Output(vec![1; n]));
        assert_eq!(f.encode().unwrap().len(), MAX_FRAME);
        assert_eq!(split_output(ID, 0, &vec![1; n]).unwrap().len(), 1);
        assert_eq!(split_output(ID, 0, &vec![1; n + 1]).unwrap().len(), 2);
    }
}
