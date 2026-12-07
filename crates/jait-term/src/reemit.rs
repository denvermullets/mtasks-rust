//! VT re-emit: the snapshot fallback for a client that can't read the Host's
//! snapshot format version (docs/adr/0009). The bytes go out as `VtReemit` frames
//! (`jait_proto::envelope::split_reemit`); the client creates an Emulator of the
//! Terminal's size, feeds them, then follows the stream from seq + 1.
//!
//! Known losses (see the `losses` tests): the inactive screen (after quitting vim
//! the shell screen is blank) and soft-wraps (the next resize reflows differently).
use crate::engine::emulator::Emulator;

/// The active screen of `emu` as plain VT bytes. Empty if libghostty fails.
pub fn encode(emu: &Emulator) -> Vec<u8> {
    emu.vt_reemit()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TermTheme;

    fn theme() -> TermTheme {
        TermTheme { fg: [200; 3], bg: [20; 3], cursor: [200; 3], selection: [60; 3], light: false, ansi: [[128; 3]; 16] }
    }

    fn emu(cols: u16, rows: u16) -> Emulator {
        Emulator::new(cols, rows, 100, &theme(), |_| {}, |_| {})
    }

    fn lines(e: &mut Emulator) -> Vec<String> {
        e.invalidate();
        e.frame(false).expect("frame").lines()
    }

    #[test]
    fn reemit_reproduces_the_active_screen() {
        let mut a = emu(40, 6);
        a.feed(b"$ echo hi\r\nhi\r\n\x1b[31mred\x1b[0m plain\r\n$ ");
        let bytes = encode(&a);
        assert!(!bytes.is_empty());
        let mut b = emu(40, 6);
        b.feed(&bytes);
        assert_eq!(lines(&mut b), lines(&mut a));
        a.invalidate();
        b.invalidate();
        let (fa, fb) = (a.frame(false).unwrap(), b.frame(false).unwrap());
        assert_eq!(fa.cursor.map(|c| (c.x, c.y)), fb.cursor.map(|c| (c.x, c.y)), "cursor lands in the same cell");
    }

    #[test]
    fn reemit_reproduces_an_alt_screen_app() {
        let mut a = emu(40, 6);
        a.feed(b"$ vim\r\n\x1b[?1049h\x1b[2J\x1b[H~\r\n~\x1b[6;1H-- INSERT --");
        let mut b = emu(40, 6);
        b.feed(&encode(&a));
        let f = b.frame(false).unwrap();
        assert!(f.alt, "still on the alt screen");
        assert_eq!(f.lines(), lines(&mut a));
    }

    #[test]
    fn losses_the_inactive_screen_is_not_carried() {
        let mut a = emu(40, 6);
        a.feed(b"$ vim notes\r\n\x1b[?1049h\x1b[2J\x1b[H~");
        let mut b = emu(40, 6);
        b.feed(&encode(&a));
        // Quit vim on both: Host restores its shell screen, the re-emitted client has a blank one.
        a.feed(b"\x1b[?1049l");
        b.feed(b"\x1b[?1049l");
        assert_eq!(lines(&mut a)[0], "$ vim notes");
        assert_eq!(lines(&mut b)[0], "", "the client lost the inactive screen");
    }

    #[test]
    fn losses_soft_wraps_do_not_reflow_on_resize() {
        let mut a = emu(10, 4);
        a.feed(b"abcdefghijklmnopqrst"); // wraps softly at col 10
        let mut b = emu(10, 4);
        b.feed(&encode(&a));
        assert_eq!(lines(&mut b)[..2], lines(&mut a)[..2]);
        a.resize(20, 4, 8.0, 16.0);
        b.resize(20, 4, 8.0, 16.0);
        assert_eq!(lines(&mut a)[0], "abcdefghijklmnopqrst", "the Host rejoins the soft-wrapped line");
        assert_ne!(lines(&mut b)[0], lines(&mut a)[0], "the client's rows stay hard-broken");
    }
}
