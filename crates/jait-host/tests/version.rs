use std::process::Command;

fn app_version() -> String {
    let manifest = include_str!("../../../Cargo.toml");
    let mut in_package = false;
    for line in manifest.lines() {
        if line.starts_with('[') {
            in_package = line.trim() == "[package]";
        } else if in_package && line.starts_with("version") {
            return line.split('"').nth(1).unwrap().to_string();
        }
    }
    panic!("no [package] version in root Cargo.toml");
}

#[test]
fn version_flag_prints_the_app_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_jait-host"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        format!("jait-host {}", app_version())
    );
}
