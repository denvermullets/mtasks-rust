//! Reading the new complete lines of one growing JSONL file.
//!
//! `FileTail::poll` is the one place a transcript file is read while the
//! watcher follows it: it `stat`s first and never opens a file that did not
//! change size. Whatever it reads is handed on as `NewLines`; every consumer
//! of a file's new lines (Transcript rows, gauge figures, and the archive
//! import) takes them from that single read (see `Watcher::on_new_lines`).

use crate::claude::transcript::reader::{complete_len, Fed, TranscriptReader};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The most bytes read per poll. A longer backlog (a big session opened for
/// the first time) arrives over several polls, each a small batch of rows.
pub const CHUNK: usize = 4 * 1024 * 1024;

/// A file's change marker: modified time (epoch ns) and size.
pub type Stamp = (u128, u64);

pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((modified.as_nanos(), meta.len()))
}

/// The new complete lines read from one file in one poll (a Subagent's file
/// or the session's main transcript).
pub struct NewLines<'a> {
    pub session_id: &'a str,
    /// The file the lines are from.
    pub path: &'a Path,
    /// The bytes of the file the lines cover (whole lines, from a line
    /// boundary), and those bytes.
    pub range: std::ops::Range<u64>,
    pub bytes: &'a [u8],
    /// The file shrank or was rewritten: this is a read from the start again,
    /// and whatever was derived from earlier reads must be thrown away.
    pub restarted: bool,
}

/// What one poll found.
pub struct Polled {
    pub fed: Fed,
    /// The bytes of the file `fed` covers, and where they start and end.
    pub range: std::ops::Range<u64>,
    pub bytes: Vec<u8>,
    pub restarted: bool,
    /// More is waiting: poll again right away rather than at the next interval.
    pub more: bool,
}

pub struct FileTail {
    path: PathBuf,
    /// Bytes consumed so far (a line boundary).
    offset: u64,
    /// The file size at the last poll that read all of it.
    seen_len: u64,
    reader: TranscriptReader,
}

impl FileTail {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn new(path: PathBuf) -> Self {
        FileTail { path, offset: 0, seen_len: 0, reader: TranscriptReader::new() }
    }

    /// New complete lines since the last poll. `None` when the file is
    /// missing, did not change size (it is not opened then), or only has a
    /// partial last line so far.
    pub fn poll(&mut self) -> Option<Polled> {
        let len = std::fs::metadata(&self.path).ok()?.len();
        let mut restarted = false;
        if len < self.seen_len {
            self.offset = 0;
            self.seen_len = 0;
            self.reader = TranscriptReader::new();
            restarted = true;
        }
        if len == self.seen_len && !restarted {
            return None;
        }
        let mut file = std::fs::File::open(&self.path).ok()?;
        let remaining = len.saturating_sub(self.offset);
        let mut want = (remaining as usize).min(CHUNK);
        let start = self.offset;
        let (read, fed, mut buf) = loop {
            let mut buf = vec![0u8; want];
            file.seek(SeekFrom::Start(self.offset)).ok()?;
            let got = read_full(&mut file, &mut buf);
            buf.truncate(got);
            // A single line longer than the chunk: widen until it fits.
            if complete_len(&buf) == 0 && got == want && (want as u64) < remaining {
                want = (want * 2).min(remaining as usize);
                continue;
            }
            let fed = self.reader.feed(&buf);
            break (got as u64, fed, buf);
        };
        self.offset += fed.consumed as u64;
        let more = read < remaining;
        if !more {
            self.seen_len = len;
        }
        if fed.consumed == 0 && !restarted {
            return None;
        }
        buf.truncate(fed.consumed);
        Some(Polled { range: start..self.offset, bytes: buf, fed, restarted, more })
    }
}

fn read_full(file: &mut std::fs::File, buf: &mut [u8]) -> usize {
    let mut done = 0;
    while done < buf.len() {
        match file.read(&mut buf[done..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => done += n,
        }
    }
    done
}
