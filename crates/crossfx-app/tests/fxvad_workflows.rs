//! The two driver-package workflows hold to what the driver design says of them (rev 3 §2.4,
//! §2.10, D27; rev 2 §2.4, §2.10, §6.4 T-R9): the first-pin job runs only by hand, fetches with
//! `-FirstPin -ProveLfRejected -ProbePolicies` into the runner's temporary folder, deletes it at
//! the end and uploads, caches and publishes nothing; the drift job runs weekly and by hand,
//! read-only, and runs the drift check against the repository's own files and the network, never
//! its fixture mode; and no other workflow may pass `-FirstPin` or set the variable it needs.
//! actionlint (ci.yml's `workflows` job) checks their syntax; this test checks their meaning.
//!
//! Pure: it reads files of the tree, on every system.

use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn workflow(name: &str) -> String {
    let path = repo().join(".github/workflows").join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// The lines of the workflow outside comments.
fn code(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty())
        .collect()
}

/// The keys directly under the top-level `key:` block (two spaces in).
fn children(text: &str, key: &str) -> Vec<String> {
    let lines = code(text);
    let Some(start) = lines.iter().position(|l| *l == format!("{key}:")) else {
        panic!("no top-level {key}:");
    };
    lines[start + 1..]
        .iter()
        .take_while(|l| l.starts_with(' '))
        .filter(|l| {
            l.starts_with("  ") && !l.starts_with("   ") && !l.trim_start().starts_with('-')
        })
        .map(|l| {
            l.trim()
                .trim_end_matches(':')
                .split(':')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn assert_read_only(name: &str, text: &str) {
    assert_eq!(
        children(text, "permissions"),
        ["contents"],
        "{name}: read-only"
    );
    assert!(
        code(text).iter().any(|l| l.trim() == "contents: read"),
        "{name}: contents: read"
    );
    for banned in [
        "actions/upload-artifact",
        "actions/cache",
        "Swatinem/rust-cache",
        "action-gh-release",
        "gh release",
        "git push",
        ": write",
        "CROSSFX_RELEASE_BUILD: \"1\"",
    ] {
        assert!(
            !code(text).iter().any(|l| l.contains(banned)),
            "{name}: {banned}"
        );
    }
    assert!(
        code(text)
            .iter()
            .any(|l| l.contains("persist-credentials: false")),
        "{name}: the checkout keeps no credentials"
    );
}

#[test]
fn the_first_pin_job_runs_by_hand_only_and_keeps_nothing() {
    let name = "fxvad-first-pin.yml";
    let text = workflow(name);
    assert_eq!(
        children(&text, "on"),
        ["workflow_dispatch"],
        "{name}: by hand only"
    );
    assert_read_only(name, &text);
    let lines = code(&text);
    assert!(
        lines
            .iter()
            .any(|l| l.trim() == "CROSSFX_FXVAD_FIRST_PIN: \"1\""),
        "{name}: the variable -FirstPin needs"
    );
    let fetch: Vec<&&str> = lines
        .iter()
        .filter(|l| l.contains("fetch-fxvad.ps1"))
        .collect();
    assert_eq!(fetch.len(), 1, "{name}: one fetch");
    for flag in [
        "-FirstPin",
        "-ProveLfRejected",
        "-ProbePolicies",
        "-OutDir $out",
    ] {
        assert!(fetch[0].contains(flag), "{name}: fetch-fxvad.ps1 {flag}");
    }
    for local in [
        "-FromDir",
        "-PackageGitDir",
        "-SourceGitDir",
        "-AllowDownload",
        "-TestHooks",
        "CROSSFX_FXVAD_DIR",
    ] {
        assert!(
            !lines.iter().any(|l| l.contains(local)),
            "{name}: {local} (CI fetches from GitHub only)"
        );
    }
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Join-Path $env:RUNNER_TEMP 'fxvad'")),
        "{name}: the bytes go to RUNNER_TEMP"
    );
    // The clean-up step runs whatever happened and removes the output and both side folders.
    let cleanup = text
        .split("- name: Remove the fetched files")
        .nth(1)
        .unwrap_or_else(|| panic!("{name}: no clean-up step"));
    assert!(cleanup.contains("if: always()"));
    for folder in ["'fxvad'", "'fxvad.partial'", "'fxvad.work'"] {
        assert!(cleanup.contains(folder), "{name}: removes {folder}");
    }
}

#[test]
fn the_drift_job_runs_weekly_and_by_hand_read_only() {
    let name = "fxvad-drift.yml";
    let text = workflow(name);
    assert_eq!(
        children(&text, "on"),
        ["schedule", "workflow_dispatch"],
        "{name}: weekly and by hand, never on a push"
    );
    let lines = code(&text);
    let crons: Vec<&&str> = lines.iter().filter(|l| l.contains("cron:")).collect();
    assert_eq!(crons.len(), 1, "{name}: one schedule");
    let cron = crons[0]
        .split('"')
        .nth(1)
        .expect("a quoted cron expression");
    let fields: Vec<&str> = cron.split_whitespace().collect();
    assert_eq!(fields.len(), 5, "{name}: {cron}");
    assert!(
        fields[2] == "*" && fields[3] == "*" && fields[4].parse::<u8>().is_ok_and(|d| d <= 6),
        "{name}: weekly ({cron})"
    );
    assert_read_only(name, &text);
    let checks: Vec<&&str> = lines
        .iter()
        .filter(|l| l.contains("check-fxvad-drift.ps1"))
        .collect();
    assert_eq!(checks.len(), 1, "{name}: one drift check");
    for flag in ["-ApiFixtureDir", "-Manifest", "-Watch", "-AllowNetwork"] {
        assert!(
            !checks[0].contains(flag),
            "{name}: the check reads the repository's own files and GitHub ({flag})"
        );
    }
    assert!(
        lines.iter().any(|l| l.trim() == "exit $LASTEXITCODE"),
        "{name}: a finding fails the job"
    );
    assert!(
        !lines.iter().any(|l| l.contains("fetch-fxvad.ps1")),
        "{name}: the drift job fetches no driver package"
    );
}

#[test]
fn no_other_workflow_takes_the_first_pins_switch() {
    let dir = repo().join(".github/workflows");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".yml") || n.ends_with(".yaml"))
        .collect();
    names.sort();
    assert!(names.contains(&"fxvad-first-pin.yml".to_owned()));
    assert!(names.contains(&"fxvad-drift.yml".to_owned()));
    for name in names.iter().filter(|n| *n != "fxvad-first-pin.yml") {
        let text = workflow(name);
        for line in code(&text) {
            assert!(
                !line.contains("-FirstPin") && !line.contains("CROSSFX_FXVAD_FIRST_PIN"),
                "{name}: -FirstPin is the first-pin job's alone (rev 2 §2.4): {line}"
            );
        }
    }
}
