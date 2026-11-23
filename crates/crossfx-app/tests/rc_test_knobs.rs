//! The release candidate's test knob stays out of releases (item 3.10, design §8.1 and §8.3, fix
//! r-7).
//!
//! The owner's live check L7 needs CrossFX to serve the browser script one revision higher than
//! the installed one, to try a manager's update. A release candidate built with the cargo feature
//! `rc-test-knobs` does that while `CROSSFX_SCRIPT_REV_BUMP=1` is set. This test holds the three
//! things that keep it a candidate's knob only:
//! - a build without the feature ignores the variable (and one with it honours exactly `1`);
//! - `packaging/windows/build-windows.ps1` turns the feature on only for an `-rc` version;
//! - the release workflow, and the packages workflow it calls, never turn it on, nor build with
//!   every feature, nor pass the Windows build script a version.

use std::fs;
use std::path::{Path, PathBuf};

use crossfx_app::browser::script::{REV_BUMP_VARIABLE, SCRIPT_REV, revision_bump, served_rev};

const FEATURE: &str = "rc-test-knobs";

/// The repository this test binary was built from.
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

#[test]
fn the_variable_is_the_one_the_checklist_files_set() {
    assert_eq!(REV_BUMP_VARIABLE, "CROSSFX_SCRIPT_REV_BUMP");
}

#[cfg(not(feature = "rc-test-knobs"))]
#[test]
fn a_build_without_the_feature_ignores_the_variable() {
    for value in [None, Some("1"), Some(" 1 "), Some("2"), Some("yes")] {
        assert_eq!(revision_bump(value), 0, "{value:?}");
    }
    // Whatever the environment holds: such a build does not read the variable at all.
    assert_eq!(served_rev(), SCRIPT_REV);
}

#[cfg(feature = "rc-test-knobs")]
#[test]
fn a_candidate_build_raises_the_revision_by_one_for_exactly_one() {
    assert_eq!(revision_bump(Some("1")), 1);
    assert_eq!(revision_bump(Some(" 1 ")), 1);
    for value in [
        None,
        Some(""),
        Some("0"),
        Some("2"),
        Some("true"),
        Some("-1"),
    ] {
        assert_eq!(revision_bump(value), 0, "{value:?}");
    }
    // The variable as this process sees it, read the way the app reads it.
    let value = std::env::var(REV_BUMP_VARIABLE).ok();
    assert_eq!(served_rev(), SCRIPT_REV + revision_bump(value.as_deref()));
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
            .any(|line| line.trim() == "rc-test-knobs = []"),
        "{features}"
    );
    assert!(
        !features
            .lines()
            .any(|line| line.trim_start().starts_with("default")),
        "no default feature may carry the knob: {features}"
    );
}

#[test]
fn the_windows_build_script_enables_it_only_for_a_release_candidate() {
    let script = read("packaging/windows/build-windows.ps1");
    let lines: Vec<&str> = script.lines().collect();
    let uses: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains("'rc-test-knobs'"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(uses.len(), 1, "one place passes the feature to cargo");
    let at = uses[0];
    assert!(
        lines[at].contains("'--features', 'rc-test-knobs'"),
        "{}",
        lines[at]
    );
    assert_eq!(
        lines[at - 1].trim(),
        "if ($Version -match '-rc(\\.?[0-9]+)?$') {",
        "the feature is passed only inside the release candidate's condition"
    );
    // The tree's version, which a run without -Version builds, is never a candidate's.
    let manifest = read("Cargo.toml");
    let version = manifest
        .split("[workspace.package]")
        .nth(1)
        .and_then(|section| {
            section
                .lines()
                .find(|line| line.trim_start().starts_with("version"))
        })
        .expect("the workspace version");
    assert!(!version.contains("-rc"), "{version}");
    assert!(
        !script.contains("--all-features"),
        "the packed binary is never built with every feature"
    );
}

#[test]
fn the_release_workflows_never_enable_it() {
    for workflow in [
        ".github/workflows/release.yml",
        ".github/workflows/packages.yml",
    ] {
        let text = read(workflow);
        assert!(!text.contains(FEATURE), "{workflow} names {FEATURE}");
        assert!(
            !text.contains(REV_BUMP_VARIABLE),
            "{workflow} names {REV_BUMP_VARIABLE}"
        );
        assert!(
            !text.contains("--all-features"),
            "{workflow} builds with every feature"
        );
        assert!(
            !text.contains("--features"),
            "{workflow} picks features: check that none is {FEATURE}"
        );
        // The Windows packages take the tree's version, which is never a candidate's.
        for line in text
            .lines()
            .filter(|line| line.contains("build-windows.ps1"))
        {
            assert!(
                !line.contains("-Version"),
                "{workflow} passes the Windows build a version: {line}"
            );
        }
    }
}
