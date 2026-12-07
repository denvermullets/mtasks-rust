//! Sets `JAIT_APP_VERSION` from the root Cargo.toml's `[package]` version, so
//! a release bump of the app is the only version change the Host needs.

fn main() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    println!("cargo:rerun-if-changed={path}");
    let manifest = std::fs::read_to_string(path).expect("read root Cargo.toml");
    let mut in_package = false;
    for line in manifest.lines() {
        if line.starts_with('[') {
            in_package = line.trim() == "[package]";
        } else if in_package && line.starts_with("version") {
            let version = line.split('"').nth(1).expect("quoted version");
            println!("cargo:rustc-env=JAIT_APP_VERSION={version}");
            return;
        }
    }
    panic!("no [package] version in root Cargo.toml");
}
