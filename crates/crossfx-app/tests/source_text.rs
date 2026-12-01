//! The sources carry no control characters (fix round 1 of wave 4, pb13): a script that wrote
//! `drivers\fxvad` through an escaping layer once left `drivers<FF>xvad` in a doc comment, which
//! rustdoc then showed as "driversxvad" and a search for the folder's name missed.

use std::path::{Path, PathBuf};

/// Every `.rs` file under `dir`, `target` folders left out.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == "target") {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_source_file_or_the_man_page_holds_a_control_character() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    files.push(root.join("packaging/crossfx.1"));
    assert!(files.len() > 100, "the sources were found: {}", files.len());
    let mut found = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read");
        for (number, line) in text.lines().enumerate() {
            if line
                .chars()
                .any(|c| c.is_control() && c != '\t' && c != '\r')
            {
                found.push(format!("{}:{}", file.display(), number + 1));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}
