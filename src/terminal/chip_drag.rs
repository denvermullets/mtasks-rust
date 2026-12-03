//! A drag of a strip chip (JRST-594): a press on a chip is a click until the
//! pointer travels `GRIP_THRESHOLD` from where it first was; then it is a drag
//! that carries the chip's Terminal. The state machine only; what a drop does
//! to the Pane tree lives in `TerminalState`.
use super::state::GRIP_THRESHOLD;
use super::TerminalId;

/// A press on a chip, held.
pub(super) struct ChipDrag {
    /// The Terminal the chip stands for.
    pub id: TerminalId,
    /// The chip was the shown one: a click on it renames it.
    pub active: bool,
    /// The first pointer sample after the press (iced's press has no position).
    start: Option<(f32, f32)>,
    /// The press has travelled far enough to be a drag.
    pub moving: bool,
    /// Where the pointer is, window pixels.
    pub pos: (f32, f32),
    /// The pointer is inside the window (a release outside cancels).
    pub inside: bool,
}

impl ChipDrag {
    pub fn press(id: TerminalId, active: bool) -> Self {
        ChipDrag { id, active, start: None, moving: false, pos: (0.0, 0.0), inside: true }
    }

    /// A pointer sample. Returns whether this one started the drag.
    pub fn sample(&mut self, x: f32, y: f32, inside: bool) -> bool {
        self.pos = (x, y);
        self.inside = inside;
        let (sx, sy) = *self.start.get_or_insert((x, y));
        let starts = !self.moving && (x - sx).hypot(y - sy) >= GRIP_THRESHOLD;
        if starts {
            self.moving = true;
        }
        starts
    }
}
