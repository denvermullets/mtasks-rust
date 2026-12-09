//! JRST-825: who else is typing into a Terminal (ADR 0011). Plain data, so it
//! is unit-tested. The Host's roster names each Terminal's Input holder; the
//! desktop holding it is the normal case and shows nothing, another device
//! holding it shows a badge on the Pane.

use std::collections::HashMap;

use jait_proto::control::{ClientKind, RosterEntry};

/// The badge text for a Terminal a paired device holds, e.g. "On iPhone".
/// `None` when nobody holds it or the desktop does.
pub fn badge(entry: &RosterEntry) -> Option<String> {
    let h = entry.input_holder.as_ref().filter(|h| h.kind != ClientKind::Desktop)?;
    Some(match h.device_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => format!("On {name}"),
        None => "On another device".to_string(),
    })
}

/// The badges to show, by Host Terminal id. Empty when nothing is held away.
pub fn badges(entries: &[RosterEntry]) -> HashMap<String, String> {
    entries.iter().filter_map(|e| Some((e.terminal_id.clone(), badge(e)?))).collect()
}

/// A rectangle as (x, y, width, height).
pub type Rect = (f32, f32, f32, f32);

/// The bands of a `bounds`-sized Pane left outside a `grid`-sized Terminal
/// drawn at its top-left: right of it, then under it. Empty when it fills.
pub fn margins(grid: (f32, f32), bounds: (f32, f32)) -> Vec<Rect> {
    let (gw, gh) = (grid.0.min(bounds.0), grid.1.min(bounds.1));
    let mut out = Vec::new();
    if bounds.0 > gw {
        out.push((gw, 0.0, bounds.0 - gw, bounds.1));
    }
    if bounds.1 > gh {
        out.push((0.0, gh, gw, bounds.1 - gh));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::{InputHolder, TerminalState};

    fn entry(id: &str, holder: Option<InputHolder>) -> RosterEntry {
        RosterEntry {
            terminal_id: id.into(),
            name: id.into(),
            tab_id: None,
            state: TerminalState::Idle,
            busy: false,
            input_holder: holder,
            ended: None,
            need: None,
            sidebar: None,
            position: 0,
        }
    }

    fn device(name: Option<&str>) -> Option<InputHolder> {
        Some(InputHolder { kind: ClientKind::Device, device_name: name.map(str::to_string) })
    }

    #[test]
    fn a_device_holder_is_named() {
        assert_eq!(badge(&entry("a", device(Some("iPhone")))).as_deref(), Some("On iPhone"));
    }

    #[test]
    fn a_nameless_device_still_gets_a_badge() {
        assert_eq!(badge(&entry("a", device(None))).as_deref(), Some("On another device"));
        assert_eq!(badge(&entry("a", device(Some("  ")))).as_deref(), Some("On another device"));
    }

    #[test]
    fn nobody_or_the_desktop_shows_nothing() {
        assert_eq!(badge(&entry("a", None)), None);
        let desktop = Some(InputHolder { kind: ClientKind::Desktop, device_name: None });
        assert_eq!(badge(&entry("a", desktop)), None);
    }

    #[test]
    fn badges_are_keyed_by_terminal_and_skip_the_rest() {
        let b = badges(&[entry("a", device(Some("iPad"))), entry("b", None)]);
        assert_eq!(b.len(), 1);
        assert_eq!(b["a"], "On iPad");
    }

    #[test]
    fn margins_surround_a_smaller_grid_on_the_right_and_below() {
        assert_eq!(margins((100.0, 50.0), (300.0, 200.0)), vec![(100.0, 0.0, 200.0, 200.0), (0.0, 50.0, 100.0, 150.0)]);
    }

    #[test]
    fn a_grid_that_fills_the_pane_has_no_margin() {
        assert!(margins((300.0, 200.0), (300.0, 200.0)).is_empty());
        assert!(margins((400.0, 300.0), (300.0, 200.0)).is_empty());
    }
}
