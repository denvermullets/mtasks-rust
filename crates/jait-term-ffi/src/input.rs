//! C10 (JRAN-184): the phone types into a Terminal. `send_key` sends a named
//! key with modifiers (the Host encodes it with the emulator's modes, ADR 0007)
//! and `paste` sends text (the Host brackets it when the program asked). Either
//! makes this phone the Input holder, and the PTY follows the size it reported
//! (ADRs 0007, 0011). Both block for the Host's answer via `replies::Replies`.

use std::time::Duration;

use jait_proto::control::{Call, ErrorCode, Key, KeyEvent, Mods, Outcome, Response};

use crate::error::TermError;
use crate::TermCore;

const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// A key the phone can press. `Char` is the character the key types unshifted
/// (the first character of `ch`; an empty `ch` is `InvalidKey`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TermKey {
    Char { ch: String },
    Space,
    Enter,
    Escape,
    Backspace,
    Tab,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    /// F1 to F12.
    F { n: u8 },
}

/// Modifier keys held with a key. Shift+Tab is `Tab` with `shift`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct KeyMods {
    #[uniffi(default = false)]
    pub shift: bool,
    #[uniffi(default = false)]
    pub alt: bool,
    #[uniffi(default = false)]
    pub ctrl: bool,
}

/// One key for `sendKeys`: the same three things `sendKey` takes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeyPress {
    pub key: TermKey,
    pub mods: KeyMods,
    #[uniffi(default = None)]
    pub text: Option<String>,
}

fn key_event(key: TermKey, mods: KeyMods, text: Option<String>) -> Result<KeyEvent, TermError> {
    let key = match key {
        TermKey::Char { ch } => Key::Char(ch.chars().next().ok_or(TermError::InvalidKey)?),
        TermKey::Space => Key::Space,
        TermKey::Enter => Key::Enter,
        TermKey::Escape => Key::Escape,
        TermKey::Backspace => Key::Backspace,
        TermKey::Tab => Key::Tab,
        TermKey::Delete => Key::Delete,
        TermKey::Insert => Key::Insert,
        TermKey::Home => Key::Home,
        TermKey::End => Key::End,
        TermKey::PageUp => Key::PageUp,
        TermKey::PageDown => Key::PageDown,
        TermKey::ArrowUp => Key::ArrowUp,
        TermKey::ArrowDown => Key::ArrowDown,
        TermKey::ArrowLeft => Key::ArrowLeft,
        TermKey::ArrowRight => Key::ArrowRight,
        TermKey::F { n } if (1..=12).contains(&n) => Key::F(n),
        TermKey::F { .. } => return Err(TermError::InvalidKey),
    };
    Ok(KeyEvent {
        key,
        mods: Mods { shift: mods.shift, alt: mods.alt, ctrl: mods.ctrl, logo: false },
        text,
        // Alt on a phone keyboard is plain Alt (ESC prefix), not a Mac Option key.
        option_as_alt: true,
    })
}

/// A `Done {}` answer is success; an error answer is `HostRefused(message)`.
fn done(r: Response) -> Result<(), TermError> {
    match r.outcome {
        Outcome::Ok(_) => Ok(()),
        Outcome::Err(e) if e.code == ErrorCode::Invalid => Err(TermError::InvalidKey),
        Outcome::Err(e) => Err(TermError::HostRefused(e.message)),
    }
}

impl TermCore {
    /// Send `call` and wait for its `Done`. Blocking; the shared path for
    /// every input call (C11's compose-send builds on `paste_text`).
    fn ask_done(&self, host_id: &str, call: Call) -> Result<(), TermError> {
        let live = self.live()?;
        done(self.replies.ask(host_id, || live.call(host_id, call).ok(), ANSWER_WITHIN)?)
    }

    /// Paste `text` into a Terminal and wait for the Host to take it. The one
    /// paste call: `paste` exposes it; C11 sends the compose line with it, then
    /// Enter through `send_key`. The Host brackets the text only while the
    /// program has bracketed paste on.
    pub(crate) fn paste_text(&self, host_id: &str, terminal_id: &str, text: &str) -> Result<(), TermError> {
        self.ask_done(host_id, Call::Paste { terminal_id: terminal_id.into(), text: text.into() })
    }
}

#[uniffi::export]
impl TermCore {
    /// Send a line typed in the Compose line: `text` as one paste (bracketed
    /// when the program asked, multi-line stays one paste), then one Enter.
    /// Empty text sends just Enter. If the paste fails, Enter is not sent.
    /// Same holder, blocking and error rules as `sendKey`.
    pub fn compose_send(&self, host_id: String, terminal_id: String, text: String) -> Result<(), TermError> {
        if !text.is_empty() {
            self.paste_text(&host_id, &terminal_id, &text)?;
        }
        let enter = key_event(TermKey::Enter, KeyMods::default(), None)?;
        self.ask_done(&host_id, Call::Key { terminal_id, key: enter })
    }

    /// Press a key in a Terminal. `text` is what the key typed, already shifted
    /// (for printable keys; null for named keys). The Host encodes it with the
    /// Terminal's current modes (application cursor and so on). Makes this
    /// phone the Input holder, so the PTY takes the size reported with
    /// `reportSize`. Blocking (up to 10 s): call off the main thread, never
    /// from a callback. Throws `NotConnected`, `InvalidKey`, or `HostRefused`
    /// (for example a stopped Terminal).
    pub fn send_key(
        &self,
        host_id: String,
        terminal_id: String,
        key: TermKey,
        mods: KeyMods,
        text: Option<String>,
    ) -> Result<(), TermError> {
        let event = key_event(key, mods, text)?;
        self.ask_done(&host_id, Call::Key { terminal_id, key: event })
    }

    /// Press several keys in order, as `sendKey` would one at a time, but in
    /// one round trip: every key goes out before any answer is awaited, so
    /// typing faster than the link's latency does not queue up behind it. The
    /// Host takes them in order. If any key is invalid nothing is sent
    /// (`InvalidKey`). Otherwise the first refusal wins (`HostRefused`), and the
    /// keys after it were still sent. Blocking (up to 10 s for the batch); an
    /// empty list does nothing.
    pub fn send_keys(&self, host_id: String, terminal_id: String, keys: Vec<KeyPress>) -> Result<(), TermError> {
        if keys.is_empty() {
            return Ok(());
        }
        let events = keys.into_iter().map(|k| key_event(k.key, k.mods, k.text)).collect::<Result<Vec<_>, _>>()?;
        let live = self.live()?;
        let answers = self.replies.ask_all(
            &host_id,
            events,
            |key| live.call(&host_id, Call::Key { terminal_id: terminal_id.clone(), key }).ok(),
            ANSWER_WITHIN,
        )?;
        answers.into_iter().try_for_each(done)
    }

    /// Paste text into a Terminal (bracketed when the program asked for it).
    /// Same holder, blocking and error rules as `sendKey`.
    pub fn paste(&self, host_id: String, terminal_id: String, text: String) -> Result<(), TermError> {
        self.paste_text(&host_id, &terminal_id, &text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_tab_and_ctrl_char_map_through() {
        let e = key_event(TermKey::Tab, KeyMods { shift: true, ..Default::default() }, None).unwrap();
        assert_eq!((e.key, e.mods.shift), (Key::Tab, true));
        let e = key_event(TermKey::Char { ch: "c".into() }, KeyMods { ctrl: true, ..Default::default() }, None).unwrap();
        assert_eq!((e.key, e.mods.ctrl), (Key::Char('c'), true));
    }

    #[test]
    fn bad_keys_are_invalid() {
        assert!(matches!(key_event(TermKey::Char { ch: String::new() }, KeyMods::default(), None), Err(TermError::InvalidKey)));
        assert!(matches!(key_event(TermKey::F { n: 13 }, KeyMods::default(), None), Err(TermError::InvalidKey)));
    }
}
