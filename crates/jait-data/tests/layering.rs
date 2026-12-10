//! jait-data is the UI-free data layer (ADR 0017, step 3). It must build without
//! iced and for Android, so no iced dependency, and no source may name the
//! desktop's UI modules or `iced::`. (Importing a desktop module is impossible
//! anyway: this crate cannot see the app.)

use std::fs;
use std::path::{Path, PathBuf};

fn manifest() -> toml::Table {
    let text =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    text.parse().unwrap()
}

#[test]
fn no_dependency_section_names_iced() {
    let m = manifest();
    fn walk(v: &toml::Value, hits: &mut Vec<String>) {
        if let Some(t) = v.as_table() {
            for (k, v) in t {
                if k.starts_with("iced") {
                    hits.push(k.clone());
                }
                walk(v, hits);
            }
        }
    }
    let mut hits = Vec::new();
    walk(&toml::Value::Table(m), &mut hits);
    assert!(hits.is_empty(), "jait-data must not depend on {hits:?}");
}

#[test]
fn sources_do_not_name_iced() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut hits = Vec::new();
    for f in files {
        for (n, line) in fs::read_to_string(&f).unwrap().lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains("iced::") || code.contains("crate::tabs") {
                hits.push(format!("{}:{}", f.display(), n + 1));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "UI imports in jait-data:\n{}",
        hits.join("\n")
    );
}
