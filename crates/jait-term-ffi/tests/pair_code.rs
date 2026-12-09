use jait_term_ffi::{parse_pair_code, TermError};

const TOKEN: &str = "abcdef0123456789";

#[test]
fn a_valid_payload_gives_the_target() {
    let t = parse_pair_code(format!("jait://pair?host=mac.tail1.ts.net&id=h-1&token={TOKEN}&name=Denver%27s%20Mac")).unwrap();
    assert_eq!(t.address, "mac.tail1.ts.net");
    assert_eq!(t.host_id.as_deref(), Some("h-1"));
    assert_eq!(t.token, TOKEN);
    assert_eq!(t.name, "Denver's Mac");
}

#[test]
fn an_old_desktop_without_a_name_falls_back_to_the_first_label() {
    let t = parse_pair_code(format!("jait://pair?host=denvers-mac.tail1.ts.net&token={TOKEN}")).unwrap();
    assert_eq!(t.name, "denvers-mac");
    assert_eq!(t.host_id, None);
}

#[test]
fn a_sign_in_code_is_named_as_the_wrong_kind() {
    let r = parse_pair_code("jait://signin?url=https%3A%2F%2Fjait.example.com&code=3mJr7AoUXx2Wqd5Tq9ZhKbPn".into());
    assert!(matches!(r, Err(TermError::WrongKindSignInCode)), "{r:?}");
}

#[test]
fn anything_else_is_not_a_jait_code() {
    for t in ["", "hello", "https://example.com", "jait://pair", "jait://pair?host=a"] {
        let r = parse_pair_code(t.into());
        assert!(matches!(r, Err(TermError::NotJaitCode)), "{t}: {r:?}");
    }
}
