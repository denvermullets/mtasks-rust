//! Links in real output (JRST-388): what the engine reports about wrapping and OSC 8
//! (ported from the app's `src/terminal/tests/links.rs`).
mod common;
use common::*;

const URL: &str = "https://example.com/some/long/path/that/wraps";

#[test]
fn a_wrapped_address_is_found_from_either_row() {
    let r = Rig::spawn(sh_config("t1"));
    r.resize(20, 10);
    r.type_line(&format!("echo {URL}"));
    let f = r.wait_for("the wrapped address", |f| f.contains_line("wraps"));
    let first = f.lines().iter().position(|l| l.starts_with("https://")).unwrap();
    assert!(f.rows[first].wrapped, "the engine says the row soft-wraps");
    for (row, col) in [(first, 3u16), (first + 1, 5), (first + 2, 1)] {
        let link = f.link_at(row, col).unwrap_or_else(|| panic!("no link at {row},{col}: {:?}", f.lines()));
        assert_eq!(link.url, URL);
        assert!(!link.explicit);
    }
    assert_eq!(f.link_at(first + 2, 10), None, "past the end of the address");
    r.finish();
}

#[test]
fn an_osc_8_link_reports_its_target_not_its_text() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("printf '\\033]8;;https://real.example/x\\033\\\\click me\\033]8;;\\033\\\\ after\\n'");
    let f = r.wait_for("the link text", |f| f.contains_line("click me after"));
    let row = f.lines().iter().position(|l| l == "click me after").unwrap();
    let link = f.link_at(row, 2).expect("link under the text");
    assert_eq!(link.url, "https://real.example/x");
    assert!(link.explicit);
    assert_eq!(link.spans, vec![(row, 0, 8)]);
    assert_eq!(f.link_at(row, 10), None, "text after the link isn't part of it");
    r.finish();
}
