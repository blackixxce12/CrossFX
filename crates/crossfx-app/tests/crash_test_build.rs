//! The crash-test build stays out of releases (the driver design §4.8, "The live check T-M8a";
//! D30, the owner's ДР-6 (б), OD30; T-B10, T-R10).
//!
//! The crash guard's restart after a crash (item 3.15's 18.4) is checked by a build that panics
//! on purpose: the cargo feature `crash-test` of `crossfx-app`, packaged by
//! `packaging/windows/build-windows.ps1 -CrashTest` for the driver gate's kit only, and run bare
//! by the CI leg T-C15. This test holds what keeps it out of everything else:
//! - the feature is declared and off by default;
//! - its marker string is written only in the feature's own code, and in none of the files
//!   compiled into every `crossfx.exe` (T-B10 scans the payloads for it, and would fail every
//!   build if an ordinary file carried it);
//! - `build.rs` refuses the feature under `CROSSFX_RELEASE_BUILD=1`, and `build-windows.ps1`
//!   passes the feature only for `-CrashTest`, which it refuses there too (the refusal itself is
//!   tested by `packaging/windows/test-payload-checks.ps1`, run by `crossfx-driver-setup`'s
//!   `payload_checks` test);
//! - the release and packages workflows never pass `-CrashTest` or the feature.
//!
//! The build script's refusal is a compile failure, which a test cannot provoke without a second
//! cargo on the same target directory; it was run by hand (wave 3b's engineer-3 report).

use std::fs;
use std::path::{Path, PathBuf};

const FEATURE: &str = "crash-test";
/// The crash-test build's marker (`payload-checks.ps1`'s `$CrashTestMarker`). Written out here,
/// in a test that is never shipped.
const MARKER: &str = "CROSSFX_CRASH_TEST_BUILD";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root exists")
}

fn read(relative: &str) -> String {
    let path = repo().join(relative);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} could not be read: {error}", path.display()))
}

fn files_under(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_under(&path, found);
        } else {
            found.push(path);
        }
    }
}

#[test]
fn the_feature_is_declared_and_off_by_default() {
    let manifest = read("crates/crossfx-app/Cargo.toml");
    let features = manifest
        .split("\n[features]\n")
        .nth(1)
        .expect("crossfx-app declares its features");
    let features = features.split("\n[").next().unwrap_or_default();
    assert!(
        features
            .lines()
            .any(|line| line.trim() == "crash-test = []"),
        "{features}"
    );
    assert!(
        !features
            .lines()
            .any(|line| line.trim_start().starts_with("default")),
        "no default feature may carry the crash-test build: {features}"
    );
}

/// The marker is in the source once, as the feature's own constant behind the feature's `cfg`,
/// and in the scan that looks for it; nowhere else a build compiles.
#[test]
fn the_marker_is_written_only_behind_the_feature() {
    let mut sources = Vec::new();
    files_under(&repo().join("crates"), &mut sources);
    let mut holders = Vec::new();
    for path in sources
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
    {
        let text = fs::read_to_string(path).unwrap_or_default();
        if text.contains(MARKER) {
            holders.push(path.strip_prefix(repo()).unwrap_or(path).to_path_buf());
        }
    }
    let holders: Vec<String> = holders
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    let mut want = vec![
        "crates/crossfx-app/src/crash_test.rs".to_owned(),
        "crates/crossfx-app/tests/crash_test_build.rs".to_owned(),
    ];
    want.sort();
    let mut got = holders.clone();
    got.sort();
    assert_eq!(got, want, "files that write the marker out");

    let module = read("crates/crossfx-app/src/crash_test.rs");
    let lines: Vec<&str> = module.lines().collect();
    let uses: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(MARKER))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(uses.len(), 1, "the module writes the marker once");
    let at = uses[0];
    assert_eq!(
        lines[at].trim(),
        format!("const MARKER: &str = \"{MARKER}\";")
    );
    assert_eq!(
        lines[at - 1].trim(),
        "#[cfg(all(windows, feature = \"crash-test\"))]",
        "the marker is compiled only into the crash-test build"
    );
    // Every use of the constant is inside the feature's code: the function that arms the timer.
    let arm = module
        .find("pub fn arm(")
        .expect("the module has the arming function");
    assert!(
        module[..arm]
            .trim_end()
            .ends_with("#[cfg(all(windows, feature = \"crash-test\"))]"),
        "arm() is compiled only into the crash-test build"
    );
    let mut offset = 0;
    for (index, line) in module.split_inclusive('\n').enumerate() {
        if line.contains("MARKER") && index != at && !line.trim_start().starts_with("//") {
            assert!(
                offset > arm,
                "line {} uses the marker outside arm(): {line}",
                index + 1
            );
        }
        offset += line.len();
    }
}

/// Files compiled into every `crossfx.exe` (and into the helper and the DLL), and the files the
/// stage ships beside it: none may hold the marker, or T-B10 fails every build.
#[test]
fn no_file_a_build_ships_or_compiles_in_holds_the_marker() {
    let mut files = vec![
        repo().join("CHANGELOG.md"),
        repo().join("NOTICE"),
        repo().join("LICENSE"),
        repo().join("THIRD-PARTY-NOTICES.txt"),
        repo().join("packaging/windows/README.txt"),
        repo().join("packaging/windows/crossfx.wxs"),
        repo().join("packaging/windows/crossfx.iss"),
        repo().join("packaging/windows/driver-legs.ps1"),
        repo().join("packaging/windows/smoke-test.ps1"),
        repo().join("packaging/windows/fxvad/NOTICE.txt"),
        repo().join("packaging/crossfx.1"),
    ];
    files_under(&repo().join("assets"), &mut files);
    for path in files {
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(MARKER),
            "{} holds the crash-test build's marker",
            path.display()
        );
    }
}

#[test]
fn the_build_script_refuses_the_feature_in_a_release_build() {
    let script = read("crates/crossfx-app/build.rs");
    assert!(script.contains("refuse_the_crash_test_build_in_a_release();"));
    assert!(script.contains("cargo::rerun-if-env-changed=CROSSFX_RELEASE_BUILD"));
    assert!(script.contains("std::env::var_os(\"CARGO_FEATURE_CRASH_TEST\").is_some()"));
    assert!(script.contains("std::env::var(\"CROSSFX_RELEASE_BUILD\")"));
    // Before the Windows target's early return: the refusal holds for every target.
    let call = script
        .find("refuse_the_crash_test_build_in_a_release();")
        .expect("called");
    let target = script
        .find("if std::env::var(\"CARGO_CFG_TARGET_OS\")")
        .expect("the target check");
    assert!(call < target);
}

#[test]
fn the_windows_build_script_enables_it_only_for_crash_test() {
    let script = read("packaging/windows/build-windows.ps1");
    let lines: Vec<&str> = script.lines().collect();
    let uses: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(&format!("'{FEATURE}'")))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(uses.len(), 1, "one place passes the feature to cargo");
    let at = uses[0];
    assert!(
        lines[at].contains(&format!("'--features', '{FEATURE}'")),
        "{}",
        lines[at]
    );
    assert_eq!(
        lines[at - 1].trim(),
        "if ($CrashTest) {",
        "the feature is passed only inside -CrashTest's condition"
    );
    assert!(script.contains("[switch]$CrashTest"));
}

#[test]
fn the_release_workflows_never_build_it() {
    for workflow in [
        ".github/workflows/release.yml",
        ".github/workflows/packages.yml",
    ] {
        let text = read(workflow);
        // T-R10 may name the switch and the suffix in its own checks; what is held here is that
        // no line builds with them.
        for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
            if line.contains("build-windows.ps1") {
                assert!(
                    !line.contains("-CrashTest"),
                    "{workflow} builds the crash-test setup program: {line}"
                );
            }
            if line.contains("cargo ") {
                assert!(
                    !line.contains(FEATURE),
                    "{workflow} builds with {FEATURE}: {line}"
                );
            }
        }
        assert!(
            !text.contains("--all-features"),
            "{workflow} builds with every feature"
        );
    }
}
