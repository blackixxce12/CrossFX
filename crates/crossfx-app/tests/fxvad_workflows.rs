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
    // By hand only: directly, or through ci.yml's dispatch (run = first-pin) while main lacks this
    // file (wave 5, ci-dispatch); never on a push, a pull request or a schedule.
    assert_eq!(
        children(&text, "on"),
        ["workflow_dispatch", "workflow_call"],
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

// ---- W4 (design rev 3 §3.9, §7.2–§7.4, §8): the Windows jobs, the legs, the kit, the release ----

/// The text of the job `id` (from `  <id>:` to the next job at the same indent), comments
/// included.
fn job<'a>(text: &'a str, id: &str) -> &'a str {
    let head = format!("\n  {id}:\n");
    let start = text.find(&head).unwrap_or_else(|| panic!("no job {id}")) + 1;
    let body = start + head.len() - 1;
    let mut end = text.len();
    let mut offset = body;
    for line in text[body..].split_inclusive('\n') {
        let is_job = line.starts_with("  ")
            && !line.starts_with("   ")
            && !line[2..].starts_with('#')
            && line.trim_end().ends_with(':');
        if is_job {
            end = offset;
            break;
        }
        offset += line.len();
    }
    &text[start..end]
}

/// The position of the first code line of `block` that contains `needle`.
fn at(block: &str, needle: &str) -> usize {
    let mut offset = 0;
    for line in block.split_inclusive('\n') {
        if !line.trim_start().starts_with('#') && line.contains(needle) {
            return offset;
        }
        offset += line.len();
    }
    panic!("no code line with {needle:?}")
}

#[test]
fn the_windows_packages_are_the_lite_and_the_installers_jobs() {
    let name = "packages.yml";
    let text = workflow(name);
    assert_eq!(
        children(&text, "jobs"),
        ["package", "windows-lite", "windows-installers"],
        "{name}: the Linux matrix and the two Windows jobs of §3.9"
    );
    // The driver input (1.2.0's APO files are in every x64 edition installer: no input switches
    // them on or off; R4-D43) and the release input release.yml sets.
    assert_eq!(
        text.matches("      driver:\n").count(),
        2,
        "{name}: driver as workflow_call's and workflow_dispatch's input"
    );
    assert_eq!(text.matches("        type: boolean\n").count(), 3);
    assert!(text.contains("      release:\n"));
    assert!(text.contains("  CROSSFX_RELEASE_BUILD: ${{ inputs.release && '1' || '0' }}\n"));
    // Never the gate's builds, the CI-only installers or the legs (ci.yml's and
    // fxvad-gate-kit.yml's; release.yml runs this file).
    for line in code(&text) {
        for banned in [
            "-CrashTest",
            "-UpgradeStamp",
            "-CiVariants",
            "crash-test",
            "driver-legs.ps1",
            "gate-kit.ps1",
            "-ApoStep",
        ] {
            assert!(!line.contains(banned), "{name}: {banned}: {line}");
        }
    }

    let lite = job(&text, "windows-lite");
    for banned in [
        "fetch-fxvad.ps1",
        "-Driver",
        "-FxvadDir",
        "driver-setup",
        ".msi",
    ] {
        assert!(
            !code(lite).iter().any(|l| l.contains(banned)),
            "windows-lite never fetches or packs the driver: {banned}"
        );
    }
    assert!(lite.contains("run: packaging\\windows\\build-windows.ps1 -Edition lite\n"));
    assert!(lite.contains("run: packaging\\windows\\smoke-test.ps1 -Edition lite\n"));
    for upload in [
        "name: package-windows-lite\n          path: dist/*.zip\n",
        "name: windows-binaries\n          path: target/release/crossfx.exe\n",
        "name: windows-build-record-lite\n          path: target/windows-package/build-record.txt\n",
    ] {
        assert!(lite.contains(upload), "windows-lite uploads {upload}");
    }
    assert!(at(lite, "smoke-test.ps1") < at(lite, "name: package-windows-lite"));

    let installers = job(&text, "windows-installers");
    assert!(installers.contains("if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') {"));
    assert!(at(installers, "RUNNER_ENVIRONMENT") < at(installers, "actions/checkout"));
    assert!(installers.contains("DRIVER_INPUT: ${{ inputs.driver && 'true' || 'false' }}"));
    // The driver: a tag's build by the manifest's bundle, a dispatch by its input, else none.
    assert!(installers.contains("if ($env:TAG_BUILD -eq 'true') {\n            $driver = $bundle"));
    assert!(installers.contains(
        "} elseif ($env:GITHUB_EVENT_NAME -eq 'workflow_dispatch' -and $env:DRIVER_INPUT -eq 'true') {"
    ));
    let builds: Vec<&str> = code(installers)
        .into_iter()
        .filter(|l| l.contains("build-windows.ps1"))
        .collect();
    assert_eq!(builds.len(), 2, "with the driver and without it");
    for line in &builds {
        for flag in [
            "-Edition installers",
            "-FxvadDir $fxvad",
            "-AdminImage $image",
        ] {
            assert!(line.contains(flag), "windows-installers: {flag}: {line}");
        }
    }
    assert_eq!(builds.iter().filter(|l| l.contains(" -Driver ")).count(), 1);
    assert!(installers.contains("packaging\\windows\\fetch-fxvad.ps1 -OutDir $out -Only licences"));
    // Order: fetch, build (T-B9 inside), source archive, smoke test, gather, upload, record.
    let order = [
        "fetch-fxvad.ps1 -OutDir $out",
        "build-windows.ps1 -Edition installers",
        "fetch-fxvad.ps1 -SourceZip",
        "smoke-test.ps1 -InstallOnThisMachine -Edition installers",
        "name: Gather the artefact",
        "name: package-windows-installers",
        "name: windows-build-record-installers",
    ];
    for pair in order.windows(2) {
        assert!(
            at(installers, pair[0]) < at(installers, pair[1]),
            "windows-installers: {} before {}",
            pair[0],
            pair[1]
        );
    }
    // A driver-bearing upload carries the source archive in the same artefact (§2.8).
    assert!(installers.contains(
        "if ($zips.Count -ne 1) { throw \"the driver's installers without exactly one source archive ($($zips.Count))\" }"
    ));
    assert!(installers.contains("path: ${{ runner.temp }}/package-windows-installers/*"));
    // The driver's staged files never reach the cache.
    let cleanup = installers
        .split("- name: Remove the driver's staged files")
        .nth(1)
        .expect("the clean-up step");
    assert!(cleanup.contains("if: always()"));
    assert!(cleanup.contains("'target\\windows-package'"));
}

#[test]
fn ci_runs_the_driver_legs_on_a_hosted_runner_only() {
    let name = "ci.yml";
    let text = workflow(name);
    assert!(text.contains("  workflow_dispatch:\n    inputs:\n"));
    assert!(text.contains("    with:\n      driver: ${{ inputs.driver == true }}\n"));
    let legs = job(&text, "windows-driver-legs");
    assert!(legs.contains("    needs: packages\n    runs-on: windows-2025\n"));
    assert!(at(legs, "RUNNER_ENVIRONMENT") < at(legs, "actions/checkout"));
    for banned in ["actions/cache", "Swatinem/rust-cache"] {
        assert!(
            !code(legs)
                .iter()
                .any(|l| l.contains(banned) && !l.contains("download")),
            "{name}: the legs cache and publish nothing: {banned}"
        );
    }
    assert_eq!(
        code(legs)
            .iter()
            .filter(|l| l.contains("actions/upload-artifact"))
            .count(),
        1,
        "{name}: the legs upload their logs only"
    );
    // The published files of this run, the CI-only builds of this job.
    assert!(legs.contains(
        "name: package-windows-installers\n          path: ${{ runner.temp }}/published\n"
    ));
    assert!(legs.contains(
        "packaging\\windows\\build-windows.ps1 -Edition installers -CiVariants -FxvadDir"
    ));
    for leg in [
        "driver-legs.ps1 -Leg T-C2 -PublishedMsi",
        "driver-legs.ps1 -Leg T-C3, T-C4, T-C4m, T-C4r, T-C10m -Branch $env:PROBE_BRANCH",
        "driver-legs.ps1 -Leg T-C0 -CiServerSetup",
        "driver-legs.ps1 -Leg T-C5, T-C6 -Branch $env:PROBE_BRANCH",
        "driver-legs.ps1 -Leg T-C15 -CrashTestExe",
        // T-C13 and T-C14 need neither the package nor branch A or B (pb1).
        "driver-legs.ps1 -Leg T-C13, T-C14 -PublishedSetup $setup[0].FullName -PublishedMsi $msi[0].FullName `\n            -DecoyDll $decoy",
        "rustc --edition 2021 --crate-type cdylib -C panic=abort -C opt-level=2 -C target-feature=+crt-static -o $decoy packaging\\windows\\decoy-dll.rs",
    ] {
        assert!(legs.contains(leg), "{name}: {leg}");
    }
    assert!(at(legs, "-Leg T-C2 ") < at(legs, "-Leg T-C13, T-C14"));
    assert!(at(legs, "-Leg T-C13, T-C14") < at(legs, "name: The logs hold no driver bytes"));
    // The CI-only binaries: T-C15's crossfx.exe, the helper's CI-only build (T-C0, T-C5, branch A)
    // and the foreign-devnode tool (T-C6), each with its feature, in its own target folder, never
    // target\release.
    let feature: Vec<&str> = code(legs)
        .into_iter()
        .filter(|l| l.contains("--features"))
        .collect();
    assert_eq!(feature.len(), 3, "{feature:#?}");
    for wanted in [
        "-p crossfx-driver-setup --bin crossfx-driver-setup --features ci-faults,ci-server-accept --target-dir target-ci",
        "-p crossfx-driver-setup --example foreign-devnode --features ci-foreign-devnode --target-dir target-ci",
        "--features crash-test --target-dir target-ci",
    ] {
        assert!(
            feature.iter().any(|l| l.contains(wanted)),
            "{name}: {wanted}"
        );
    }
    // The branch: T-C0 after the CI-only installers (which carry the CI-only helper), and every
    // leg that needs a branch after T-C0, fed from its output.
    assert!(legs.contains("        id: probe\n"));
    assert!(
        at(legs, "name: The CI-only helper and tool")
            < at(legs, "name: Build the CI-only installers")
    );
    assert!(legs.contains(
        "-CiVariants -FxvadDir (Join-Path $env:RUNNER_TEMP 'fxvad') `\n            -CiHelper target-ci\\release\\crossfx-driver-setup.exe\n"
    ));
    assert!(at(legs, "name: Build the CI-only installers") < at(legs, "-Leg T-C0 "));
    assert!(at(legs, "-Leg T-C0 ") < at(legs, "-Leg T-C3, T-C4"));
    assert!(at(legs, "-Leg T-C0 ") < at(legs, "-Leg T-C5, T-C6"));
    assert!(at(legs, "-Leg T-C5, T-C6") < at(legs, "name: The logs hold no driver bytes"));
    assert_eq!(
        legs.matches("PROBE_BRANCH: ${{ steps.probe.outputs.branch }}")
            .count(),
        2
    );
    assert!(!legs.contains("-Branch none"));
    // T-C5 in branch none needs T-C0's refusal point too (wave 5 fix round 1, pa1): no fault can
    // fire at or after it.
    assert!(legs.contains(
        "PROBE_REFUSED: ${{ steps.probe.outputs.refused }}\n        run: |\n          packaging\\windows\\driver-legs.ps1 -Leg T-C5, T-C6 -Branch $env:PROBE_BRANCH -RefusedAt $env:PROBE_REFUSED `"
    ));
    assert!(!legs.contains("-RefusedAt none"));
    // The live tests of wave 2: exactly these, with --ignored, nowhere else in the workflow.
    let ignored: Vec<String> = code(&text)
        .iter()
        .filter(|l| l.contains("--ignored"))
        .map(|l| l.trim().to_owned())
        .collect();
    assert_eq!(
        ignored,
        [
            "cargo test --locked -p crossfx-driver-setup --test live -- --ignored",
            "cargo test --locked -p crossfx-hardening --test live -- --ignored",
        ]
    );
    assert!(legs.contains("cargo test --locked -p crossfx-hardening --test live -- --ignored"));
    // The logs hold no byte of the driver.
    assert!(
        at(legs, "name: The logs hold no driver bytes")
            < at(legs, "name: windows-driver-legs-logs")
    );
}

/// v1-3 (wave 3b fix round 2) and v2-1, closed by wave 5 (E2): the helper's CI-only pieces of
/// rev 2's W2 row — the cargo features `ci-faults` (T-C5) and `ci-server-accept` (T-C0's probe and
/// branch A), and `examples/foreign-devnode.rs` (T-C6) with its feature `ci-foreign-devnode` —
/// exist, and their legs are wired in `driver-legs.ps1` and `ci.yml`'s windows-driver-legs job;
/// no text calls them a missing W2 follow-up any more. The day a piece goes, its leg goes with it.
#[test]
fn t_c0_t_c5_and_t_c6_are_wired_with_the_helpers_ci_only_pieces() {
    let helper = repo().join("crates/crossfx-driver-setup");
    let cargo =
        std::fs::read_to_string(helper.join("Cargo.toml")).expect("the helper's Cargo.toml");
    let declares = |feature: &str| {
        cargo
            .lines()
            .any(|l| l.trim_start().starts_with(&format!("{feature} = []")))
    };
    let has_tool = helper.join("examples/foreign-devnode.rs").exists();
    let ci = workflow("ci.yml");
    let legs = job(&ci, "windows-driver-legs");
    let names_leg = |id: &str| {
        code(legs).iter().any(|l| {
            l.contains("-Leg")
                && l.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                    .any(|w| w == id)
        })
    };
    let script = std::fs::read_to_string(repo().join("packaging/windows/driver-legs.ps1"))
        .expect("driver-legs.ps1")
        .replace("\r\n", "\n");
    for (id, exists, piece) in [
        (
            "T-C0",
            declares("ci-server-accept"),
            "the helper's ci-server-accept feature",
        ),
        (
            "T-C5",
            declares("ci-faults"),
            "the helper's ci-faults feature",
        ),
        (
            "T-C6",
            has_tool && declares("ci-foreign-devnode"),
            "examples/foreign-devnode.rs",
        ),
    ] {
        assert!(exists, "{piece} is gone, but {id} needs it");
        assert!(
            names_leg(id),
            "{piece} exists: {id} is wired into ci.yml's windows-driver-legs job"
        );
        assert!(
            script.contains(&format!("if ($Leg -contains '{id}') {{")),
            "driver-legs.ps1 runs {id}"
        );
    }
    assert!(cargo.contains(
        "[[example]]\nname = \"foreign-devnode\"\npath = \"examples/foreign-devnode.rs\"\nrequired-features = [\"ci-foreign-devnode\"]\n"
    ));
    for (name, text) in [
        ("ci.yml", ci.as_str()),
        ("driver-legs.ps1", script.as_str()),
    ] {
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            !flat.contains("W2 follow-up") && !flat.contains("Not yet: T-C5"),
            "{name} still calls T-C5 and T-C6 a missing W2 follow-up"
        );
    }
}

/// The helper's CI-only build and the tool exist in `ci.yml`'s legs job alone (rev 2 §6.3: "so
/// that nothing CI-only can reach a packaged artefact"): no other workflow names their features,
/// the tool or `-CiHelper`, and the release sets `CROSSFX_RELEASE_BUILD`, under which the helper's
/// build script refuses them (T-B4, as T-B10 for the crash-test build).
#[test]
fn the_helpers_ci_only_build_is_the_legs_jobs_alone() {
    let ci = workflow("ci.yml");
    let legs = job(&ci, "windows-driver-legs");
    let words = [
        "ci-faults",
        "ci-server-accept",
        "ci-foreign-devnode",
        "foreign-devnode",
        "-CiHelper",
        "--ci-fault-after",
        "--ci-probe",
    ];
    let outside_legs = ci.replace(legs, "");
    for word in words {
        assert!(
            !code(&outside_legs).iter().any(|l| l.contains(word)),
            "ci.yml names {word} outside the legs job"
        );
    }
    let dir = repo().join(".github/workflows");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let file = entry.unwrap().file_name().into_string().unwrap();
        if !file.ends_with(".yml") || file == "ci.yml" {
            continue;
        }
        let text = workflow(&file);
        for word in words {
            assert!(
                !code(&text).iter().any(|l| l.contains(word)),
                "{file} names {word}: the helper's CI-only build belongs to ci.yml's legs job"
            );
        }
    }
    assert!(workflow("release.yml").contains("CROSSFX_RELEASE_BUILD: \"1\""));
    let build = std::fs::read_to_string(repo().join("crates/crossfx-driver-setup/build.rs"))
        .expect("the helper's build.rs");
    for variable in [
        "CARGO_FEATURE_CI_FAULTS",
        "CARGO_FEATURE_CI_SERVER_ACCEPT",
        "CARGO_FEATURE_CI_FOREIGN_DEVNODE",
    ] {
        assert!(
            build.contains(&format!("\"{variable}\"")),
            "build.rs: {variable}"
        );
    }
    assert!(build.contains("refused under CROSSFX_RELEASE_BUILD=1"));
    assert!(build.contains("    refuse_ci_only_in_a_release();\n"));
    // T-B4 in every Windows build: the packed helper is not the CI-only build and refuses its
    // flags by name, after its --version line proved it the tree's ordinary build.
    let script = std::fs::read_to_string(repo().join("packaging/windows/build-windows.ps1"))
        .expect("build-windows.ps1")
        .replace("\r\n", "\n");
    let version = script
        .find("    if ($helperSaid -cne \"CrossFX $treeVersion\") {")
        .expect("the helper's --version check");
    let refused = script
        .find("    Assert-CiFlagsRefused $helper\n")
        .expect("T-B4's flag check");
    assert!(version < refused);
    assert!(script.contains("    Assert-NoCiOnlyMarker 'the helper' @($helper)\n"));
    assert!(script.contains("Assert-NoCiOnlyMarker $scannedWhat $scanned.ToArray()\n"));
}
#[test]
fn the_gate_kit_is_built_by_hand_in_one_job_and_never_published() {
    let name = "fxvad-gate-kit.yml";
    let text = workflow(name);
    assert_eq!(
        children(&text, "on"),
        ["workflow_dispatch", "workflow_call"]
    );
    // The call (ci.yml's run = gate-kit) takes the same ref input as the dispatch.
    assert_eq!(
        text.matches(
            "      ref:
        description: Git ref to build; empty means "
        )
        .count(),
        2
    );
    assert_eq!(children(&text, "jobs"), ["gate-kit"]);
    assert_eq!(children(&text, "permissions"), ["contents"]);
    for banned in [
        "actions/cache",
        "Swatinem/rust-cache",
        "CROSSFX_RELEASE_BUILD: \"1\"",
        "name: package-",
        ": write",
    ] {
        assert!(
            !code(&text).iter().any(|l| l.contains(banned)),
            "{name}: {banned}"
        );
    }
    assert!(at(&text, "RUNNER_ENVIRONMENT") < at(&text, "actions/checkout"));
    let order = [
        "fetch-fxvad.ps1 -OutDir",
        "build-windows.ps1 -Edition installers -Driver -FxvadDir (Join-Path $env:RUNNER_TEMP 'fxvad') -AdminImage",
        "smoke-test.ps1 -InstallOnThisMachine -Edition installers",
        "-UpgradeStamp -Binary target\\release\\crossfx.exe -AdminImage",
        "-Driver -FxvadDir (Join-Path $env:RUNNER_TEMP 'fxvad') -CrashTest",
        "fetch-fxvad.ps1 -SourceZip",
        "gate-kit.ps1 -OutDir",
        "name: fxvad-gate-kit\n",
        "name: fxvad-gate-sha256sums",
    ];
    for pair in order.windows(2) {
        assert!(
            at(&text, pair[0]) < at(&text, pair[1]),
            "{name}: {} before {}",
            pair[0],
            pair[1]
        );
    }
}

#[test]
fn the_release_checks_what_it_publishes_before_it_publishes() {
    let name = "release.yml";
    let text = workflow(name);
    assert!(text.contains("\nenv:\n  CROSSFX_RELEASE_BUILD: \"1\"\n"));
    assert!(text.contains("      ref: ${{ needs.verify.outputs.tag }}\n      release: true\n"));
    let verify = job(&text, "verify");
    assert!(verify.contains("*crashtest* | *upgradetest*)"));
    assert!(verify.contains("CROSSFX_RELEASE_GATE: windows"));
    assert!(verify.contains(
        "cargo test --locked -p crossfx-core --test release_gate -- --exact the_release_gate_admits_this_release"
    ));
    assert!(verify.contains("cargo test --locked -p crossfx-core --test fxvad_manifest"));
    // Each of the two tests' own last line is required (pc4): a renamed test runs zero tests.
    for (needle, file, function) in [
        (
            "grep -q 'T-R8: release-gate.toml admits this release' \"$RUNNER_TEMP/t-r8.log\"",
            "crates/crossfx-core/tests/release_gate.rs",
            "\nfn the_release_gate_admits_this_release() {\n",
        ),
        (
            "grep -q 'T-R4 (release half): ' \"$RUNNER_TEMP/t-r4.log\"",
            "crates/crossfx-core/tests/fxvad_manifest.rs",
            "\nfn a_driver_release_names_the_drivers_source_honestly() {\n",
        ),
    ] {
        assert!(verify.contains(needle), "{name}: {needle}");
        let source = std::fs::read_to_string(repo().join(file))
            .unwrap()
            .replace("\r\n", "\n");
        assert!(
            source.contains(&format!("#[test]{function}")),
            "{file}: a top-level #[test]{function}"
        );
    }
    let gate =
        std::fs::read_to_string(repo().join("crates/crossfx-core/tests/release_gate.rs")).unwrap();
    assert!(gate.contains("\"T-R8: release-gate.toml admits this release (bundle = {}"));
    let texts = std::fs::read_to_string(repo().join("crates/crossfx-core/tests/fxvad_manifest.rs"))
        .unwrap();
    // Both branches (bundle = false, and the texts checked) print the line the step requires.
    assert_eq!(texts.matches("\"T-R4 (release half): ").count(), 2);
    assert_eq!(texts.matches("\"T-R4 (release half): README.md").count(), 1);
    // With the driver, the fork holds the tag at the commit (pc5), before the tests.
    assert!(verify.contains("        if: steps.driver.outputs.bundle == 'true'\n"));
    assert!(verify.contains("refs=$(GIT_TERMINAL_PROMPT=0 git ls-remote --tags \"$fork\")"));
    assert!(at(verify, "git ls-remote --tags") < at(verify, "--test release_gate"));
    let publish = job(&text, "publish");
    let order = [
        "pattern: package-*",
        "pattern: windows-build-record-*",
        "bash packaging/check-release-assets.sh dist windows-build-records",
        "name: One SHA256SUMS for everything",
        "name: Release notes from CHANGELOG.md",
        "T-R3: the release notes lack",
        "uses: softprops/action-gh-release",
    ];
    for pair in order.windows(2) {
        assert!(
            at(publish, pair[0]) < at(publish, pair[1]),
            "{name}: {} before {}",
            pair[0],
            pair[1]
        );
    }
    // The build records are never merged into what is published.
    assert!(
        publish
            .contains("pattern: windows-build-record-*\n          path: windows-build-records\n")
    );
}

/// One rule for the manifest's `bundle` line (fix round 1 of wave 3b, pa3): packages.yml reads it
/// with payload-checks.ps1's `Get-ManifestBundle`, release.yml with `packaging/manifest-bundle.sh`
/// (both: top level only, a comment after the value, exactly one line; held to the same cases by
/// `test-payload-checks.ps1` and `packaging/test-check-release-assets.sh`), and no workflow reads
/// it with a pattern of its own.
#[test]
fn every_workflow_reads_the_bundle_line_by_the_one_rule() {
    let packages = workflow("packages.yml");
    let installers = job(&packages, "windows-installers");
    assert!(installers.contains(
        "          . .\\packaging\\windows\\payload-checks.ps1\n          $bundle = Get-ManifestBundle (Join-Path $PWD 'packaging\\windows\\fxvad\\manifest.toml')\n"
    ));
    let release = workflow("release.yml");
    assert!(job(&release, "verify").contains(
        "if ! bundle=$(bash packaging/manifest-bundle.sh packaging/windows/fxvad/manifest.toml); then"
    ));
    let dir = repo().join(".github/workflows");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let file = entry.unwrap().file_name().into_string().unwrap();
        if !file.ends_with(".yml") {
            continue;
        }
        for line in code(&workflow(&file)) {
            assert!(
                !line.contains("^bundle") && !line.contains("bundle *="),
                "{file}: the bundle line read by a pattern of its own: {line}"
            );
        }
    }
    let script = std::fs::read_to_string(repo().join("packaging/manifest-bundle.sh")).unwrap();
    assert!(
        script.contains("line ~ /^[ \\t]*\\[/ { exit }"),
        "top level only"
    );
    assert!(
        script.contains("sub(/[ \\t]*(#.*)?$/, \"\", v)"),
        "a comment after the value"
    );
    let checks =
        std::fs::read_to_string(repo().join("packaging/windows/payload-checks.ps1")).unwrap();
    assert!(checks.contains("'^bundle\\s*=\\s*(true|false)\\s*(#.*)?$'"));
}

/// The release's last gate and the bundle reader run on fixtures on every push (pb6, pc7), beside
/// the workflows lint, not first at a tag.
#[test]
fn ci_runs_the_release_checks_fixture_test() {
    let text = workflow("ci.yml");
    let lint = job(&text, "workflows");
    assert!(lint.contains("    runs-on: ubuntu-24.04\n"));
    assert!(lint.contains(
        "CROSSFX_TEST_DIR=\"$RUNNER_TEMP/release-assets-fixture\" bash packaging/test-check-release-assets.sh\n"
    ));
    let test =
        std::fs::read_to_string(repo().join("packaging/test-check-release-assets.sh")).unwrap();
    for case in [
        "bash \"$script\" \"$d/assets\" \"$d/records\"",
        "bash \"$bundle_script\"",
        "a record of a .msi whose administrative image was not checked",
        "grep failing with status 2 on the scan",
        "the marker in a .zip entry named a[1].fac",
        "a .msi 7z cannot read",
    ] {
        assert!(test.contains(case), "test-check-release-assets.sh: {case}");
    }
}

/// The parameters a script under `packaging/windows` declares in its top-level `param(` block,
/// lower-cased, with the common parameters every `[CmdletBinding()]` script takes.
fn declared_parameters(script: &str) -> Vec<String> {
    let text = std::fs::read_to_string(repo().join("packaging/windows").join(script))
        .unwrap_or_else(|e| panic!("{script}: {e}"))
        .replace("\r\n", "\n");
    let start = text
        .find("\nparam(\n")
        .unwrap_or_else(|| panic!("{script}: no param( block"));
    let end = start
        + text[start..]
            .find("\n)\n")
            .unwrap_or_else(|| panic!("{script}: the param( block does not end"));
    let mut names: Vec<String> = text[start..end]
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = &line[line.rfind(']')? + 1..];
            let name = rest.strip_prefix('$')?;
            let name: String = name
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            (!name.is_empty()).then(|| name.to_ascii_lowercase())
        })
        .collect();
    names.extend(["verbose", "debug", "erroraction"].map(str::to_owned));
    names
}

/// Every `-Name` a workflow passes to a script under `packaging\windows` at the top level of its
/// command (outside parentheses and quotes), with the script's name, line by line (a line ending
/// in a backtick continues on the next).
fn script_calls(text: &str) -> Vec<(String, String, String)> {
    let mut calls = Vec::new();
    let lines = code(text);
    let mut i = 0;
    while i < lines.len() {
        let mut command = lines[i].trim().to_owned();
        while command.ends_with('`') && i + 1 < lines.len() {
            command.pop();
            i += 1;
            command.push(' ');
            command.push_str(lines[i].trim());
        }
        i += 1;
        let Some(at) = command.find("packaging\\windows\\") else {
            continue;
        };
        let after = &command[at + "packaging\\windows\\".len()..];
        let Some(end) = after.find(".ps1") else {
            continue;
        };
        let script = format!("{}.ps1", &after[..end]);
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        for token in after[end + 4..].split_whitespace() {
            let top = depth == 0 && quote.is_none();
            if top
                && let Some(name) = token.strip_prefix('-')
                && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && name.chars().all(|c| c.is_ascii_alphanumeric())
            {
                calls.push((script.clone(), name.to_ascii_lowercase(), command.clone()));
            }
            for c in token.chars() {
                match (quote, c) {
                    (None, '\'' | '"') => quote = Some(c),
                    (Some(q), c) if c == q => quote = None,
                    (None, '(') => depth += 1,
                    (None, ')') => depth -= 1,
                    _ => {}
                }
            }
        }
    }
    calls
}

/// No workflow passes a script a parameter it does not declare (fix round 1 of wave 3b: ci.yml
/// passed `-CrashTestExe` to driver-legs.ps1, whose `param(` block lacked it, so T-C15 would have
/// stopped at its first run on the binding error).
#[test]
fn every_script_call_in_the_workflows_names_declared_parameters() {
    let dir = repo().join(".github/workflows");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let file = entry.unwrap().file_name().into_string().unwrap();
        if !file.ends_with(".yml") {
            continue;
        }
        for (script, name, command) in script_calls(&workflow(&file)) {
            seen += 1;
            assert!(
                declared_parameters(&script).contains(&name),
                "{file}: {script} declares no -{name}: {command}"
            );
        }
    }
    assert!(seen > 30, "only {seen} parameters found in the workflows");
    // The legs' own: T-C13, T-C14 and T-C15 with what they need.
    let legs = declared_parameters("driver-legs.ps1");
    for name in [
        "crashtestexe",
        "n11line",
        "n11log",
        "decoydll",
        "publishedsetup",
    ] {
        assert!(legs.iter().any(|n| n == name), "driver-legs.ps1: -{name}");
    }
    let calls = script_calls(
        "        run: packaging\\windows\\x.ps1 -A b `\n            -C (Join-Path $d '-E') -F 'g -H' \"-I\"\n",
    );
    let names: Vec<&str> = calls.iter().map(|(_, n, _)| n.as_str()).collect();
    assert_eq!(names, ["a", "c", "f"]);
}

/// 1.2.0 (R4-D43): candidate installers carry the APO files with no `apo_step` switch; CI
/// builds and tests the standalone `apo/` workspace (x64 and an aarch64-pc-windows-msvc
/// build-only check), fetches its own `Cargo.lock` for the shipped notices and audits it;
/// release.yml checks its version stamps and refuses a tag until the APO release gate record
/// admits it (R4-D45; the gate's own rule is tested in windows_installers.rs and
/// packaging/test-check-apo-gate.sh).
#[test]
fn ci_and_release_carry_1_2_0s_apo_workspace_gate_and_version_stamps() {
    for file in [
        "ci.yml",
        "release.yml",
        "packages.yml",
        "fxvad-drift.yml",
        "fxvad-first-pin.yml",
        "fxvad-gate-kit.yml",
    ] {
        let text = workflow(file);
        for line in code(&text) {
            assert!(
                line.trim() != "apo:"
                    && !line.contains("-ApoStep")
                    && !line.contains("ApoStep=")
                    && !line.contains("apo_step"),
                "{file}: no apo_step switch in 1.2.0 candidate builds (R4-D43): {line}"
            );
        }
    }
    let ci = workflow("ci.yml");
    let windows = job(&ci, "windows");
    for wanted in [
        "rustup target add aarch64-pc-windows-msvc",
        "name: APO workspace (x64 tests and build, ARM64 check)",
        "working-directory: apo",
        "cargo test --release --workspace --no-fail-fast",
        "cargo build --release --locked -p crossfx-apo --lib --target-dir \"$env:GITHUB_WORKSPACE\\target\"",
        "cargo check --locked --workspace --target aarch64-pc-windows-msvc",
        "cargo clippy --workspace --all-targets --all-features -- -D warnings",
        "cargo fetch --locked",
    ] {
        assert!(
            windows.contains(wanted),
            "ci.yml windows job lacks {wanted}"
        );
    }
    // The APO workspace's own lockfile is fetched in every job that compares the notices, and
    // audited beside the root Cargo.lock.
    for id in ["check", "test-arch", "windows"] {
        assert!(
            job(&ci, id).contains("name: Crates of the APO workspace\n") || id == "windows",
            "ci.yml {id} does not fetch the APO workspace's crates"
        );
    }
    assert!(ci.contains("working-directory: apo\n        run: cargo fetch --locked"));
    assert!(ci.contains(
        "working-directory: apo\n        run: runuser -u tester -- cargo fetch --locked"
    ));
    let audit = job(&ci, "audit");
    assert!(audit.contains("name: Dependency audit of the APO workspace"));
    assert!(audit.contains("working-directory: apo"));
    // release.yml version stamps and the APO release gate.
    let release = workflow("release.yml");
    let verify = job(&release, "verify");
    assert!(verify.contains("check \"apo/Cargo.toml [workspace.package] version\""));
    assert!(verify.contains("check \"apo/Cargo.lock crossfx-apo version\""));
    assert!(verify.contains("crates/crossfx-apo-setup version.workspace"));
    assert!(verify.contains("apo/crossfx-apo (crossfx_apo) version.workspace"));
    assert!(verify.contains("name: The APO release gate (R4-D45)"));
    assert!(verify.contains("CROSSFX_RELEASE_BUILD=1 bash packaging/check-apo-gate.sh packaging/windows/apo/release-gate.toml"));
    // packages.yml's Windows handlers build the APO workspace through build-windows.ps1 for the
    // installers and the lite job never carries the APO files.
    let packages = workflow("packages.yml");
    for id in ["package"] {
        let body = job(&packages, id);
        for line in code(body) {
            assert!(
                !line.contains("crossfx_apo")
                    && !line.contains("crossfx-apo-setup")
                    && !line.contains("apo/Cargo.toml"),
                "packages.yml Linux leg {id} names an APO build input: {line}"
            );
        }
    }
    assert!(packages.contains("hashFiles('Cargo.lock', 'apo/Cargo.lock')"));
}

/// ci-dispatch (wave 5): GitHub dispatches only workflows on the default branch, and main holds
/// 1.0.0's files until 1.1.0 is released, so ci.yml (which main has) calls the first pin and the
/// gate's kit on a dispatch with `run`. Such a dispatch runs nothing else; a push, a pull request
/// or a dispatch with `run = ci` runs every ordinary job as before; the two called files are
/// called by ci.yml alone, read-only, and neither shares ci.yml's concurrency group.
#[test]
fn ci_dispatches_the_first_pin_and_the_gate_kit_and_nothing_else_with_them() {
    let text = workflow("ci.yml");
    for input in [
        "      run:\n        description: What to run - ci (the ordinary CI), first-pin (the driver's first pin, OA2) or gate-kit (the driver gate's kit)\n        required: false\n        type: choice\n        options: [ci, first-pin, gate-kit]\n        default: ci\n",
        "      kit_ref:\n",
    ] {
        assert!(text.contains(input), "ci.yml: {input}");
    }
    // The ordinary jobs: each runs only for ci (an empty run is a push, a pull request or a tag).
    let ordinary = [
        "check",
        "test-arch",
        "windows",
        "workflows",
        "packages",
        "windows-driver-legs",
        "manpage",
        "userscript",
        "browser-e2e",
        "bitexact",
        "audit",
    ];
    assert_eq!(
        children(&text, "jobs"),
        ordinary
            .iter()
            .copied()
            .chain(["first-pin", "gate-kit"])
            .collect::<Vec<_>>()
    );
    for id in ordinary {
        let body = job(&text, id);
        let ifs: Vec<&str> = code(body)
            .into_iter()
            .filter(|l| l.starts_with("    if:"))
            .collect();
        assert_eq!(
            ifs,
            ["    if: (inputs.run || 'ci') == 'ci'"],
            "ci.yml: {id} runs on every push and for run = ci only"
        );
    }
    for (id, file, run) in [
        ("first-pin", "fxvad-first-pin.yml", "first-pin"),
        ("gate-kit", "fxvad-gate-kit.yml", "gate-kit"),
    ] {
        let body = job(&text, id);
        assert!(
            body.contains(&format!(
                "    if: inputs.run == '{run}'\n    uses: ./.github/workflows/{file}\n"
            )),
            "ci.yml: {id}"
        );
        assert!(
            body.contains("    permissions:\n      contents: read\n"),
            "ci.yml: {id} is read-only"
        );
        assert!(!code(body).iter().any(|l| l.contains("secrets:")), "{id}");
        // Called by ci.yml alone.
        for other in [
            "packages.yml",
            "release.yml",
            "fxvad-drift.yml",
            "fxvad-first-pin.yml",
            "fxvad-gate-kit.yml",
        ] {
            assert!(
                !code(&workflow(other))
                    .iter()
                    .any(|l| l.contains(&format!("uses: ./.github/workflows/{file}"))),
                "{other} calls {file}"
            );
        }
        // Its own concurrency group, never ci.yml's (a called workflow in its caller's group waits
        // on itself), and never cancelled.
        let called = workflow(file);
        let group = code(&called)
            .into_iter()
            .find(|l| l.trim_start().starts_with("group:"))
            .unwrap_or_else(|| panic!("{file}: no concurrency group"));
        assert!(!group.contains("ci-"), "{file}: {group}");
        assert!(called.contains("  cancel-in-progress: false\n"), "{file}");
    }
    assert!(job(&text, "gate-kit").contains("    with:\n      ref: ${{ inputs.kit_ref }}\n"));
    // ci.yml's own group names the run, and only an ordinary run is cancelled by a newer one.
    assert!(text.contains(
        "  group: ci-${{ github.workflow }}-${{ github.ref }}-${{ inputs.run || 'ci' }}\n  cancel-in-progress: ${{ (inputs.run || 'ci') == 'ci' }}\n"
    ));
}

/// playwright-install (wave 5): the browsers' install is bounded (its own timeout, three attempts
/// of six minutes, a minute's connection timeout, DEBUG=pw:install) and runs under the image's
/// Node.js LTS, the tests under the pinned one; and `npm ci` has the committed lockfile, whose
/// root is package.json's pin and whose every package comes from the npm registry with a sha512.
#[test]
fn the_browser_job_installs_bounded_from_the_committed_lockfile() {
    let text = workflow("ci.yml");
    let e2e = job(&text, "browser-e2e");
    for wanted in [
        "    timeout-minutes: 45\n",
        "        timeout-minutes: 22\n",
        "          DEBUG: pw:install\n",
        "          PLAYWRIGHT_DOWNLOAD_CONNECTION_TIMEOUT: '60000'\n",
        "              18|20|22|24) node=$candidate; break ;;\n",
        "          for attempt in 1 2 3; do\n",
        "timeout --kill-after=30s 6m \"$node\" node_modules/playwright/cli.js install --with-deps chromium firefox || status=$?\n",
        "echo \"::error::Playwright's browsers did not install in three attempts",
        "npm ci --ignore-scripts --no-audit --no-fund\n",
        "        run: node assets/browser/e2e/run-e2e.js\n",
    ] {
        assert!(e2e.contains(wanted), "browser-e2e: {wanted}");
    }
    assert!(
        !code(e2e)
            .iter()
            .any(|l| l.contains("npx --no-install playwright install"))
    );
    let dir = repo().join("assets/browser/e2e");
    let package = std::fs::read_to_string(dir.join("package.json")).unwrap();
    let lock = std::fs::read_to_string(dir.join("package-lock.json"))
        .expect("assets/browser/e2e/package-lock.json is committed")
        .replace("\r\n", "\n");
    assert!(package.contains("\"playwright\": \"1.55.0\""));
    assert!(lock.contains(
        "    \"\": {\n      \"name\": \"crossfx-browser-e2e\",\n      \"version\": \"1.0.0\",\n      \"license\": \"AGPL-3.0-or-later\",\n      \"devDependencies\": {\n        \"playwright\": \"1.55.0\"\n      }\n    },\n"
    ));
    let packages: Vec<&str> = lock
        .lines()
        .filter_map(|l| l.trim().strip_prefix("\"node_modules/"))
        .collect();
    assert_eq!(
        packages,
        ["fsevents\": {", "playwright\": {", "playwright-core\": {"]
    );
    assert_eq!(
        lock.matches("\"resolved\": \"https://registry.npmjs.org/")
            .count(),
        3
    );
    assert_eq!(lock.matches("\"integrity\": \"sha512-").count(), 3);
    for (name, version) in [
        ("playwright", "1.55.0"),
        ("playwright-core", "1.55.0"),
        ("fsevents", "2.3.2"),
    ] {
        assert!(lock.contains(&format!(
            "\"resolved\": \"https://registry.npmjs.org/{name}/-/{name}-{version}.tgz\""
        )));
    }
}
