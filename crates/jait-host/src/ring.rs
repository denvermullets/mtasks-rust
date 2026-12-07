//! The replay ring: a Terminal's most recent encoded stream frames, kept so a
//! client that was away can be caught up from its `last_seq` without a snapshot
//! (ADR 0011). Plain type: no locking, no I/O. One ring per Open Terminal,
//! shared by every client; the owner thread pushes, joiners read.

use std::collections::VecDeque;

/// Capacity of a Terminal's ring, in encoded bytes.
pub const RING_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub struct Ring {
    frames: VecDeque<(u64, Vec<u8>)>,
    bytes: usize,
    cap: usize,
    /// Highest seq that has been evicted (0 = none). A client at or past this
    /// seq still has every frame it needs.
    floor: u64,
    /// Seq of the newest frame pushed (0 = none).
    newest: u64,
}

impl Ring {
    pub fn new() -> Ring {
        Ring::with_capacity(RING_BYTES)
    }

    pub fn with_capacity(cap: usize) -> Ring {
        Ring { frames: VecDeque::new(), bytes: 0, cap, floor: 0, newest: 0 }
    }

    /// Record an encoded frame. Seqs must increase. Oldest frames are evicted
    /// until the ring fits its capacity (a lone oversized frame is kept).
    pub fn push(&mut self, seq: u64, encoded: Vec<u8>) {
        self.bytes += encoded.len();
        self.newest = seq;
        self.frames.push_back((seq, encoded));
        while self.bytes > self.cap && self.frames.len() > 1 {
            if let Some((s, f)) = self.frames.pop_front() {
                self.bytes -= f.len();
                self.floor = s;
            }
        }
    }

    pub fn newest(&self) -> u64 {
        self.newest
    }

    pub fn len_bytes(&self) -> usize {
        self.bytes
    }

    /// The frames after `last_seq`, oldest first, if the ring still has every
    /// one of them. `None` means a snapshot is needed: `last_seq` is older than
    /// the ring, or newer than anything sent (the client's state is not this
    /// stream's). `Some(empty)` means the client is already current.
    pub fn since(&self, last_seq: u64) -> Option<Vec<&[u8]>> {
        if last_seq < self.floor || last_seq > self.newest {
            return None;
        }
        Some(self.frames.iter().filter(|(s, _)| *s > last_seq).map(|(_, f)| f.as_slice()).collect())
    }
}

impl Default for Ring {
    fn default() -> Ring {
        Ring::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(n: usize) -> Vec<u8> {
        vec![0; n]
    }

    #[test]
    fn empty_ring_is_current_only_at_zero() {
        let r = Ring::new();
        assert_eq!(r.since(0), Some(vec![]));
        assert_eq!(r.since(1), None);
    }

    #[test]
    fn returns_exactly_the_frames_after_last_seq() {
        let mut r = Ring::new();
        for s in 1..=5 {
            r.push(s, vec![s as u8]);
        }
        assert_eq!(r.since(2), Some(vec![&[3u8][..], &[4], &[5]]));
        assert_eq!(r.since(5), Some(vec![]));
        assert_eq!(r.since(0).unwrap().len(), 5);
    }

    #[test]
    fn ahead_of_the_stream_needs_a_snapshot() {
        let mut r = Ring::new();
        r.push(1, frame(1));
        assert_eq!(r.since(2), None);
    }

    #[test]
    fn evicts_oldest_past_capacity() {
        let mut r = Ring::with_capacity(10);
        for s in 1..=5 {
            r.push(s, frame(4));
        }
        assert!(r.len_bytes() <= 10);
        // frames 4 and 5 remain (8 bytes); floor = 3
        assert_eq!(r.since(3).unwrap().len(), 2);
        assert_eq!(r.since(2), None);
        assert_eq!(r.since(5), Some(vec![]));
    }

    #[test]
    fn gap_in_seqs_is_fine_when_not_evicted() {
        let mut r = Ring::new();
        r.push(3, frame(1));
        r.push(7, frame(1));
        assert_eq!(r.since(3).unwrap().len(), 1);
    }

    #[test]
    fn a_single_oversized_frame_is_kept() {
        let mut r = Ring::with_capacity(2);
        r.push(1, frame(5));
        assert_eq!(r.since(0).unwrap().len(), 1);
    }
}
