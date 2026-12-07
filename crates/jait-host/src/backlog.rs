//! Unsent-backlog accounting for one client and one Terminal (ADR 0009/0011).
//!
//! The Host queues live frames for a client faster than a slow client may read
//! them. Past [`CAP`] unsent bytes the Host stops queueing, drops what is still
//! queued and sends a fresh snapshot instead, so a flood costs one snapshot per
//! catch-up and the queue stays bounded. Plain type: no I/O, no locking (the
//! caller shares it behind a mutex between the producer and the connection's
//! writer).
//!
//! Dropping works by generation: each queued frame remembers the generation it
//! was charged under; [`Backlog::reset`] bumps it, and the writer discards any
//! frame whose generation is stale instead of sending it.

/// Unsent live bytes allowed per client and Terminal.
pub const CAP: usize = 256 * 1024;

/// What happened to a frame offered to [`Backlog::charge`].
#[derive(Debug, PartialEq, Eq)]
pub enum Charge {
    /// Queue it; pass this generation to [`Backlog::sent`] / [`Backlog::is_stale`].
    Queue(u64),
    /// Over the cap: do not queue; drop the backlog and send a snapshot.
    Overflow,
}

#[derive(Debug, Default)]
pub struct Backlog {
    bytes: usize,
    generation: u64,
}

impl Backlog {
    pub fn new() -> Backlog {
        Backlog::default()
    }

    /// Account for `len` more unsent bytes, unless that passes `cap`.
    pub fn charge(&mut self, len: usize, cap: usize) -> Charge {
        if self.bytes + len > cap {
            return Charge::Overflow;
        }
        self.bytes += len;
        Charge::Queue(self.generation)
    }

    /// Account for `len` bytes that must be queued whatever the cap (a catch-up
    /// snapshot). Returns the generation to charge them under, so the next
    /// reset drops a snapshot nobody has read yet along with the rest.
    pub fn force(&mut self, len: usize) -> u64 {
        self.bytes += len;
        self.generation
    }

    /// A frame charged under `generation` left the queue (written or discarded).
    pub fn sent(&mut self, generation: u64, len: usize) {
        if generation == self.generation {
            self.bytes = self.bytes.saturating_sub(len);
        }
    }

    /// True if frames charged under `generation` were dropped by a reset.
    pub fn is_stale(&self, generation: u64) -> bool {
        generation != self.generation
    }

    /// Drop everything queued: the backlog is empty and older frames are stale.
    pub fn reset(&mut self) {
        self.generation += 1;
        self.bytes = 0;
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_that_keeps_up_never_overflows() {
        let mut b = Backlog::new();
        for _ in 0..10_000 {
            let Charge::Queue(g) = b.charge(60_000, CAP) else { panic!("overflow") };
            b.sent(g, 60_000);
        }
        assert_eq!(b.bytes(), 0);
    }

    #[test]
    fn overflow_when_unsent_bytes_pass_the_cap() {
        let mut b = Backlog::new();
        assert_eq!(b.charge(100, 250), Charge::Queue(0));
        assert_eq!(b.charge(100, 250), Charge::Queue(0));
        assert_eq!(b.charge(100, 250), Charge::Overflow);
        assert_eq!(b.bytes(), 200);
    }

    #[test]
    fn a_forced_snapshot_is_dropped_by_the_next_reset() {
        let mut b = Backlog::new();
        let g = b.force(300_000);
        assert_eq!(b.bytes(), 300_000);
        b.reset();
        assert!(b.is_stale(g));
    }

    #[test]
    fn reset_makes_queued_frames_stale_and_empties_the_backlog() {
        let mut b = Backlog::new();
        let Charge::Queue(g) = b.charge(200, 250) else { panic!() };
        b.reset();
        assert!(b.is_stale(g));
        // The writer discarding the stale frame must not underflow or leak.
        b.sent(g, 200);
        assert_eq!(b.bytes(), 0);
        assert_eq!(b.charge(200, 250), Charge::Queue(1));
        b.sent(g, 200);
        assert_eq!(b.bytes(), 200, "a stale frame does not free the new generation");
    }
}
