//! The safety-record canary: every backend's control path must go through the
//! [`Battery::execute`](crate::Battery::execute) default so the write and the
//! device's reply are logged. A new backend that overrides `execute` itself
//! would skip the record, and this test fails on it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_backend_routes_control_writes_through_the_logged_execute() {
    let mut files = Vec::new();
    rust_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/backends"), &mut files);
    assert!(!files.is_empty(), "no backend sources found");
    let mut bypasses: BTreeSet<String> = BTreeSet::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read backend source");
        for (i, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("async fn execute(") || trimmed.starts_with("fn execute(") {
                bypasses.insert(format!("{}:{}", file.display(), i + 1));
            }
        }
    }
    assert!(
        bypasses.is_empty(),
        "these override execute directly and would skip the control record; \
         rename them to execute_impl so the default logs the write:\n{}",
        bypasses.into_iter().collect::<Vec<_>>().join("\n")
    );
}