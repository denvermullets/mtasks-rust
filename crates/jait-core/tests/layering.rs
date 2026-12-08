//! jait-core is the UI-free, network-free, storage-free core (ADR 0017, step 2).
//! It must stay buildable for Android, so its default build may not pull in
//! iced, rusqlite or reqwest, and its sources may not name them without a
//! feature gate.

use std::fs;
use std::path::Path;

const FORBIDDEN: [&str; 3] = ["iced", "rusqlite", "reqwest"];

fn manifest() -> toml::Table {
    let text =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    text.parse().unwrap()
}

#[test]
fn default_dependencies_exclude_ui_storage_and_network() {
    let m = manifest();
    for section in ["dependencies", "build-dependencies"] {
        let Some(deps) = m.get(section).and_then(|d| d.as_table()) else {
            continue;
        };
        for name in FORBIDDEN {
            if let Some(dep) = deps.get(name) {
                let optional = dep
                    .get("optional")
                    .and_then(|o| o.as_bool())
                    .unwrap_or(false);
                assert!(optional, "jait-core must not depend on {name} by default");
            }
        }
    }
}

#[test]
fn no_default_feature_enables_a_forbidden_dependency() {
    let m = manifest();
    let Some(features) = m.get("features").and_then(|f| f.as_table()) else {
        return;
    };
    let default = features
        .get("default")
        .and_then(|d| d.as_array())
        .cloned()
        .unwrap_or_default();
    for f in default {
        let f = f.as_str().unwrap();
        for name in FORBIDDEN {
            assert!(!f.contains(name), "default feature {f} pulls in {name}");
        }
    }
}

#[test]
fn sources_do_not_name_iced_or_reqwest() {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out)
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p)
            }
        }
    }
    let mut files = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        for name in ["iced", "reqwest"] {
            assert!(
                !text.contains(&format!("{name}::")),
                "{} names {name}",
                f.display()
            );
        }
    }
}
