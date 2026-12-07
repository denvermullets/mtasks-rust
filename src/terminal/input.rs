//! Key routing while a Terminal has focus. Pure: no engine, no app state.
use iced::keyboard::key::Code;
use iced::keyboard::Modifiers;

use jait_proto::control;

use super::{KeyInput, KeyMods, MouseAction, MouseButton, MouseInput, TermKey, WheelInput};

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// Cmd+J.
    ToggleFocus,
    /// Cmd+K.
    Palette,
    /// Cmd+V.
    Paste,
    /// Cmd+C: copy the selection. Ctrl+C is not this; it goes to the program.
    Copy,
    /// Cmd+1 to Cmd+9: the Tab at this zero-based position.
    Tab(usize),
    /// Cmd+W: close the active Tab (its Terminals with it).
    CloseTab,
    /// Cmd+T: a new Tab on the active Tab's page.
    NewTab,
    /// Cmd+Shift+T: reopen the most recently closed Tab.
    ReopenTab,
    /// Cmd+] or Cmd+Option+Right (1), Cmd+[ or Cmd+Option+Left (-1): focus
    /// the next or previous Tab.
    CycleTab(isize),
    /// Cmd+B: collapse or expand the app's teams sidebar.
    ToggleSidebar,
    /// Cmd+P: go to the next Terminal that Needs you.
    NextNeedsYou,
    /// Cmd+Shift+L: show or hide the Claude panel.
    ToggleClaudePanel,
    /// Cmd+Shift+U: open the Session archive.
    OpenSessionArchive,
    /// Cmd+Shift+] (1) and Cmd+Shift+[ (-1): focus the next or previous pane.
    CyclePane(i32),
    /// Cmd+Shift+J: hide the panel. Terminals keep running.
    Hide,
    Send(KeyInput),
    Ignore,
}

/// What a key does while a Terminal has focus. Command keys never reach the
/// shell: Cmd+J, Cmd+Shift+J, Cmd+T, Cmd+Shift+T, Cmd+Option+Left/Right, B, K, P, Shift+L, Shift+U, C, V, W, [, ], Shift+[, Shift+] and 1 to 9 are the app's, and Cmd+Q is reserved
/// (Quit is the native menu item; other Command chords do nothing here, so no
/// program ever sees one).
pub fn route(code: Code, mods: Modifiers, text: Option<&str>) -> Route {
    if let Some(key) = editing_key(code, mods) {
        return Route::Send(key);
    }
    if mods.logo() {
        return match code {
            Code::KeyJ if mods.shift() => Route::Hide,
            Code::KeyJ => Route::ToggleFocus,
            Code::KeyK => Route::Palette,
            Code::KeyV => Route::Paste,
            Code::BracketRight if mods.shift() => Route::CyclePane(1),
            Code::BracketLeft if mods.shift() => Route::CyclePane(-1),
            Code::BracketRight => Route::CycleTab(1),
            Code::BracketLeft => Route::CycleTab(-1),
            Code::KeyC => Route::Copy,
            Code::KeyW => Route::CloseTab,
            Code::KeyT if !mods.shift() => Route::NewTab,
            Code::KeyT if mods.shift() => Route::ReopenTab,
            Code::ArrowLeft if mods.alt() => Route::CycleTab(-1),
            Code::ArrowRight if mods.alt() => Route::CycleTab(1),
            Code::KeyB if !mods.shift() => Route::ToggleSidebar,
            Code::KeyP if !mods.shift() => Route::NextNeedsYou,
            Code::KeyL if mods.shift() => Route::ToggleClaudePanel,
            Code::KeyU if mods.shift() => Route::OpenSessionArchive,
            c => tab_position(c).map_or(Route::Ignore, Route::Tab),
        };
    }
    let Some(key) = term_key(code) else {
        return Route::Ignore;
    };
    // Control characters and macOS function-key text must not reach the
    // encoder as text.
    let text = text
        .filter(|t| {
            t.chars()
                .all(|c| !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&c))
        })
        .map(str::to_string);
    Route::Send(KeyInput {
        key,
        mods: KeyMods {
            shift: mods.shift(),
            alt: mods.alt(),
            ctrl: mods.control(),
            logo: false,
        },
        text,
        option_as_alt: true,
    })
}

/// Mac line editing, as the shell's own keys: Cmd+Delete is `^U`, Cmd+Left
/// `^A`, Cmd+Right `^E`, Option+Left `ESC b` and Option+Right `ESC f`.
/// (Option is Alt everywhere, so `ESC b` is Alt+B.)
fn editing_key(code: Code, mods: Modifiers) -> Option<KeyInput> {
    let (ch, ctrl, alt) = if mods.logo() && !mods.alt() && !mods.control() {
        match code {
            Code::Backspace => ('u', true, false),
            Code::ArrowLeft => ('a', true, false),
            Code::ArrowRight => ('e', true, false),
            _ => return None,
        }
    } else if mods.alt() && !mods.logo() && !mods.control() && !mods.shift() {
        match code {
            Code::ArrowLeft => ('b', false, true),
            Code::ArrowRight => ('f', false, true),
            _ => return None,
        }
    } else {
        return None;
    };
    Some(KeyInput {
        key: TermKey::Char(ch),
        mods: KeyMods { shift: false, alt, ctrl, logo: false },
        text: None,
        option_as_alt: true,
    })
}

fn tab_position(code: Code) -> Option<usize> {
    let digits = [
        Code::Digit1,
        Code::Digit2,
        Code::Digit3,
        Code::Digit4,
        Code::Digit5,
        Code::Digit6,
        Code::Digit7,
        Code::Digit8,
        Code::Digit9,
    ];
    digits.iter().position(|d| *d == code)
}

pub fn term_key(code: Code) -> Option<TermKey> {
    use TermKey as K;
    let ch = |c: char| Some(K::Char(c));
    match code {
        Code::KeyA => ch('a'),
        Code::KeyB => ch('b'),
        Code::KeyC => ch('c'),
        Code::KeyD => ch('d'),
        Code::KeyE => ch('e'),
        Code::KeyF => ch('f'),
        Code::KeyG => ch('g'),
        Code::KeyH => ch('h'),
        Code::KeyI => ch('i'),
        Code::KeyJ => ch('j'),
        Code::KeyK => ch('k'),
        Code::KeyL => ch('l'),
        Code::KeyM => ch('m'),
        Code::KeyN => ch('n'),
        Code::KeyO => ch('o'),
        Code::KeyP => ch('p'),
        Code::KeyQ => ch('q'),
        Code::KeyR => ch('r'),
        Code::KeyS => ch('s'),
        Code::KeyT => ch('t'),
        Code::KeyU => ch('u'),
        Code::KeyV => ch('v'),
        Code::KeyW => ch('w'),
        Code::KeyX => ch('x'),
        Code::KeyY => ch('y'),
        Code::KeyZ => ch('z'),
        Code::Digit0 => ch('0'),
        Code::Digit1 => ch('1'),
        Code::Digit2 => ch('2'),
        Code::Digit3 => ch('3'),
        Code::Digit4 => ch('4'),
        Code::Digit5 => ch('5'),
        Code::Digit6 => ch('6'),
        Code::Digit7 => ch('7'),
        Code::Digit8 => ch('8'),
        Code::Digit9 => ch('9'),
        Code::Backquote => ch('`'),
        Code::Backslash => ch('\\'),
        Code::BracketLeft => ch('['),
        Code::BracketRight => ch(']'),
        Code::Comma => ch(','),
        Code::Equal => ch('='),
        Code::Minus => ch('-'),
        Code::Period => ch('.'),
        Code::Quote => ch('\''),
        Code::Semicolon => ch(';'),
        Code::Slash => ch('/'),
        Code::Numpad0 => ch('0'),
        Code::Numpad1 => ch('1'),
        Code::Numpad2 => ch('2'),
        Code::Numpad3 => ch('3'),
        Code::Numpad4 => ch('4'),
        Code::Numpad5 => ch('5'),
        Code::Numpad6 => ch('6'),
        Code::Numpad7 => ch('7'),
        Code::Numpad8 => ch('8'),
        Code::Numpad9 => ch('9'),
        Code::NumpadDecimal => ch('.'),
        Code::NumpadComma => ch(','),
        Code::NumpadAdd => ch('+'),
        Code::NumpadSubtract => ch('-'),
        Code::NumpadMultiply => ch('*'),
        Code::NumpadDivide => ch('/'),
        Code::NumpadEqual => ch('='),
        Code::Space => Some(K::Space),
        Code::Enter | Code::NumpadEnter => Some(K::Enter),
        Code::Escape => Some(K::Escape),
        Code::Backspace => Some(K::Backspace),
        Code::Tab => Some(K::Tab),
        Code::Delete => Some(K::Delete),
        Code::Insert => Some(K::Insert),
        Code::Home => Some(K::Home),
        Code::End => Some(K::End),
        Code::PageUp => Some(K::PageUp),
        Code::PageDown => Some(K::PageDown),
        Code::ArrowUp => Some(K::ArrowUp),
        Code::ArrowDown => Some(K::ArrowDown),
        Code::ArrowLeft => Some(K::ArrowLeft),
        Code::ArrowRight => Some(K::ArrowRight),
        Code::F1 => Some(K::F(1)),
        Code::F2 => Some(K::F(2)),
        Code::F3 => Some(K::F(3)),
        Code::F4 => Some(K::F(4)),
        Code::F5 => Some(K::F(5)),
        Code::F6 => Some(K::F(6)),
        Code::F7 => Some(K::F(7)),
        Code::F8 => Some(K::F(8)),
        Code::F9 => Some(K::F(9)),
        Code::F10 => Some(K::F(10)),
        Code::F11 => Some(K::F(11)),
        Code::F12 => Some(K::F(12)),
        _ => None,
    }
}

// Host input (JRST-823): the app's input types as the Host protocol's. Plain
// and one-to-one; `key_event` takes the key by value so its text moves, not
// copies.

fn mods(m: KeyMods) -> control::Mods {
    control::Mods { shift: m.shift, alt: m.alt, ctrl: m.ctrl, logo: m.logo }
}

pub fn host_key(k: KeyInput) -> control::KeyEvent {
    let key = match k.key {
        TermKey::Char(c) => control::Key::Char(c),
        TermKey::Space => control::Key::Space,
        TermKey::Enter => control::Key::Enter,
        TermKey::Escape => control::Key::Escape,
        TermKey::Backspace => control::Key::Backspace,
        TermKey::Tab => control::Key::Tab,
        TermKey::Delete => control::Key::Delete,
        TermKey::Insert => control::Key::Insert,
        TermKey::Home => control::Key::Home,
        TermKey::End => control::Key::End,
        TermKey::PageUp => control::Key::PageUp,
        TermKey::PageDown => control::Key::PageDown,
        TermKey::ArrowUp => control::Key::ArrowUp,
        TermKey::ArrowDown => control::Key::ArrowDown,
        TermKey::ArrowLeft => control::Key::ArrowLeft,
        TermKey::ArrowRight => control::Key::ArrowRight,
        TermKey::F(n) => control::Key::F(n),
    };
    control::KeyEvent { key, mods: mods(k.mods), text: k.text, option_as_alt: k.option_as_alt }
}

pub fn host_mouse(m: MouseInput) -> control::MouseEvent {
    let button = |b| match b {
        MouseButton::Left => control::MouseButton::Left,
        MouseButton::Middle => control::MouseButton::Middle,
        MouseButton::Right => control::MouseButton::Right,
    };
    let action = match m.action {
        MouseAction::Press(b) => control::MouseAction::Press(button(b)),
        MouseAction::Release(b) => control::MouseAction::Release(button(b)),
        MouseAction::Move => control::MouseAction::Move,
    };
    control::MouseEvent { action, col: m.col, row: m.row, mods: mods(m.mods) }
}

pub fn host_wheel(w: WheelInput) -> control::WheelEvent {
    control::WheelEvent { rows: w.rows, col: w.col, row: w.row, mods: mods(w.mods) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_keys_go_to_the_terminal_with_their_text() {
        let Route::Send(k) = route(Code::KeyJ, Modifiers::empty(), Some("j")) else {
            panic!("j must reach the shell, not the board");
        };
        assert_eq!(k.key, TermKey::Char('j'));
        assert_eq!(k.text.as_deref(), Some("j"));
        assert!(k.option_as_alt);
    }

    #[test]
    fn ctrl_c_reaches_the_program() {
        let Route::Send(k) = route(Code::KeyC, Modifiers::CTRL, Some("\u{3}")) else {
            panic!("Ctrl+C must be sent");
        };
        assert!(k.mods.ctrl);
        assert_eq!(k.text, None, "control characters are never sent as text");
    }

    #[test]
    fn reserved_command_keys_stay_with_the_app() {
        assert_eq!(route(Code::KeyJ, Modifiers::LOGO, None), Route::ToggleFocus);
        assert_eq!(route(Code::KeyJ, Modifiers::LOGO | Modifiers::SHIFT, None), Route::Hide);
        assert_eq!(route(Code::KeyK, Modifiers::LOGO, None), Route::Palette);
        assert_eq!(route(Code::KeyV, Modifiers::LOGO, None), Route::Paste);
        assert_eq!(route(Code::KeyX, Modifiers::LOGO, Some("x")), Route::Ignore);
    }

    #[test]
    fn cmd_c_copies_and_is_never_sent_while_ctrl_c_still_is() {
        assert_eq!(route(Code::KeyC, Modifiers::LOGO, Some("c")), Route::Copy);
        assert!(matches!(route(Code::KeyC, Modifiers::CTRL, None), Route::Send(_)));
        let other = route(Code::KeyC, Modifiers::LOGO | Modifiers::SHIFT, None);
        assert!(!matches!(other, Route::Send(_)), "no Command chord reaches the shell");
    }

    #[test]
    fn cmd_digits_pick_a_tab_and_other_reserved_keys_are_never_sent() {
        assert_eq!(route(Code::Digit1, Modifiers::LOGO, Some("1")), Route::Tab(0));
        assert_eq!(route(Code::Digit9, Modifiers::LOGO, Some("9")), Route::Tab(8));
        assert_eq!(route(Code::Digit0, Modifiers::LOGO, Some("0")), Route::Ignore);
        assert_eq!(route(Code::KeyQ, Modifiers::LOGO, None), Route::Ignore);
        assert_eq!(route(Code::KeyW, Modifiers::LOGO, None), Route::CloseTab);
        assert_eq!(route(Code::KeyT, Modifiers::LOGO, None), Route::NewTab);
        assert_eq!(route(Code::KeyT, Modifiers::LOGO | Modifiers::SHIFT, None), Route::ReopenTab);
        assert_eq!(route(Code::ArrowLeft, Modifiers::LOGO | Modifiers::ALT, None), Route::CycleTab(-1));
        assert_eq!(route(Code::ArrowRight, Modifiers::LOGO | Modifiers::ALT, None), Route::CycleTab(1));
        assert_eq!(route(Code::KeyB, Modifiers::LOGO, Some("b")), Route::ToggleSidebar);
        assert_eq!(route(Code::KeyP, Modifiers::LOGO, Some("p")), Route::NextNeedsYou);
        assert!(matches!(route(Code::KeyP, Modifiers::empty(), Some("p")), Route::Send(_)));
    }

    #[test]
    fn cmd_shift_l_and_u_are_the_apps_and_never_reach_the_shell() {
        let shift = Modifiers::LOGO | Modifiers::SHIFT;
        assert_eq!(route(Code::KeyL, shift, Some("L")), Route::ToggleClaudePanel);
        assert_eq!(route(Code::KeyU, shift, Some("U")), Route::OpenSessionArchive);
        assert_eq!(route(Code::KeyL, Modifiers::LOGO, Some("l")), Route::Ignore);
        assert_eq!(route(Code::KeyU, Modifiers::LOGO, Some("u")), Route::Ignore);
        assert!(matches!(route(Code::KeyL, Modifiers::empty(), Some("l")), Route::Send(_)));
    }

    #[test]
    fn cmd_brackets_cycle_panes_and_never_reach_the_shell() {
        assert_eq!(route(Code::BracketRight, Modifiers::LOGO, Some("]")), Route::CycleTab(1));
        assert_eq!(route(Code::BracketLeft, Modifiers::LOGO, Some("[")), Route::CycleTab(-1));
        let shift = Modifiers::LOGO | Modifiers::SHIFT;
        assert_eq!(route(Code::BracketRight, shift, Some("}")), Route::CyclePane(1));
        assert_eq!(route(Code::BracketLeft, shift, Some("{")), Route::CyclePane(-1));
        assert!(matches!(route(Code::BracketLeft, Modifiers::empty(), Some("[")), Route::Send(_)));
    }

    fn sent(code: Code, mods: Modifiers) -> (char, bool, bool) {
        let Route::Send(k) = route(code, mods, None) else {
            panic!("{code:?} must be sent");
        };
        let TermKey::Char(c) = k.key else {
            panic!("expected a letter chord");
        };
        assert!(!k.mods.logo && k.text.is_none() && k.option_as_alt);
        (c, k.mods.ctrl, k.mods.alt)
    }

    #[test]
    fn mac_editing_keys_become_shell_editing_chords() {
        assert_eq!(sent(Code::Backspace, Modifiers::LOGO), ('u', true, false));
        assert_eq!(sent(Code::ArrowLeft, Modifiers::LOGO), ('a', true, false));
        assert_eq!(sent(Code::ArrowRight, Modifiers::LOGO), ('e', true, false));
        assert_eq!(sent(Code::ArrowLeft, Modifiers::ALT), ('b', false, true));
        assert_eq!(sent(Code::ArrowRight, Modifiers::ALT), ('f', false, true));
    }

    #[test]
    fn option_letters_are_alt_not_composed_text() {
        let Route::Send(k) = route(Code::KeyB, Modifiers::ALT, Some("\u{222b}")) else {
            panic!("Option+B must be sent");
        };
        assert!(k.mods.alt && k.option_as_alt);
        assert_eq!(k.key, TermKey::Char('b'));
    }

    #[test]
    fn plain_arrows_and_option_backspace_are_untouched() {
        let Route::Send(k) = route(Code::ArrowLeft, Modifiers::empty(), None) else {
            panic!();
        };
        assert_eq!(k.key, TermKey::ArrowLeft);
        let Route::Send(k) = route(Code::Backspace, Modifiers::ALT, None) else {
            panic!();
        };
        assert_eq!((k.key, k.mods.alt), (TermKey::Backspace, true));
    }

    #[test]
    fn numpad_keys_reach_the_shell_as_their_characters() {
        let cases = [
            (Code::Numpad0, '0'),
            (Code::Numpad5, '5'),
            (Code::Numpad9, '9'),
            (Code::NumpadDecimal, '.'),
            (Code::NumpadAdd, '+'),
            (Code::NumpadSubtract, '-'),
            (Code::NumpadMultiply, '*'),
            (Code::NumpadDivide, '/'),
            (Code::NumpadEqual, '='),
        ];
        for (code, c) in cases {
            let text = c.to_string();
            let Route::Send(k) = route(code, Modifiers::empty(), Some(&text)) else {
                panic!("{code:?} must reach the shell");
            };
            assert_eq!(k.key, TermKey::Char(c));
            assert_eq!(k.text.as_deref(), Some(text.as_str()));
        }
        let Route::Send(k) = route(Code::NumpadEnter, Modifiers::empty(), Some("\r")) else {
            panic!("numpad Enter must be sent");
        };
        assert_eq!(k.key, TermKey::Enter);
    }

    #[test]
    fn a_key_maps_to_the_host_event_with_mods_text_and_option_as_alt() {
        let k = KeyInput {
            key: TermKey::Char('b'),
            mods: KeyMods { shift: false, alt: true, ctrl: true, logo: false },
            text: Some("b".into()),
            option_as_alt: true,
        };
        let e = host_key(k);
        assert_eq!(e.key, control::Key::Char('b'));
        assert_eq!(e.mods, control::Mods { shift: false, alt: true, ctrl: true, logo: false });
        assert_eq!(e.text.as_deref(), Some("b"));
        assert!(e.option_as_alt);
        let f = host_key(KeyInput { key: TermKey::F(5), mods: KeyMods::default(), text: None, option_as_alt: false });
        assert_eq!(f.key, control::Key::F(5));
        assert_eq!(f.text, None);
    }

    #[test]
    fn every_named_key_maps_to_its_own_host_key() {
        let pairs = [
            (TermKey::Space, control::Key::Space),
            (TermKey::Enter, control::Key::Enter),
            (TermKey::Escape, control::Key::Escape),
            (TermKey::Backspace, control::Key::Backspace),
            (TermKey::Tab, control::Key::Tab),
            (TermKey::Delete, control::Key::Delete),
            (TermKey::Insert, control::Key::Insert),
            (TermKey::Home, control::Key::Home),
            (TermKey::End, control::Key::End),
            (TermKey::PageUp, control::Key::PageUp),
            (TermKey::PageDown, control::Key::PageDown),
            (TermKey::ArrowUp, control::Key::ArrowUp),
            (TermKey::ArrowDown, control::Key::ArrowDown),
            (TermKey::ArrowLeft, control::Key::ArrowLeft),
            (TermKey::ArrowRight, control::Key::ArrowRight),
        ];
        for (k, want) in pairs {
            let e = host_key(KeyInput { key: k, mods: KeyMods::default(), text: None, option_as_alt: false });
            assert_eq!(e.key, want);
        }
    }

    #[test]
    fn mouse_and_wheel_map_to_host_events() {
        let m = MouseInput {
            action: MouseAction::Press(MouseButton::Right),
            col: -2,
            row: 7,
            mods: KeyMods { shift: true, ..KeyMods::default() },
        };
        let e = host_mouse(m);
        assert_eq!(e.action, control::MouseAction::Press(control::MouseButton::Right));
        assert_eq!((e.col, e.row), (-2, 7));
        assert!(e.mods.shift && !e.mods.ctrl);
        let up = host_mouse(MouseInput { action: MouseAction::Release(MouseButton::Left), ..m });
        assert_eq!(up.action, control::MouseAction::Release(control::MouseButton::Left));
        let mv = host_mouse(MouseInput { action: MouseAction::Move, ..m });
        assert_eq!(mv.action, control::MouseAction::Move);
        let w = host_wheel(WheelInput { rows: -1.5, col: 3, row: 4, mods: KeyMods { alt: true, ..KeyMods::default() } });
        assert_eq!((w.rows, w.col, w.row), (-1.5, 3, 4));
        assert!(w.mods.alt);
    }

    #[test]
    fn macos_function_key_text_is_dropped() {
        let Route::Send(k) = route(Code::ArrowUp, Modifiers::empty(), Some("\u{F700}")) else {
            panic!("arrow must be sent");
        };
        assert_eq!(k.text, None);
        assert_eq!(k.key, TermKey::ArrowUp);
    }
}
