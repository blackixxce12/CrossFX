//! The driver gate's kit (driver design rev 3 §8, as the owner's decisions of 2026-12-01 reduce
//! it; package W9): the step files in `packaging/windows/gate-kit/` that Claude runs on the
//! owner's PC for the short driver check (T-M4, Phase B, T-M1, T-M6, Phase D).
//!
//! - On every system: the folder's form — one thin `.cmd` per step of `kit-common.ps1`'s
//!   `$KitSteps`, CRLF, the same three lines naming its step; nothing for the steps the decisions
//!   dropped (C2, C7, C8: T-M5, T-M7–T-M12, T-M8a's live check); the facts the kit compares are
//!   the manifest's and `crossfx-core`'s.
//! - On Windows: `packaging/windows/test-gate-kit.ps1` (the dry runs of the kit's read-only and
//!   composing parts on made-up inputs; nothing installed, deleted or played), and the record rows
//!   it composes for a sitting where every step was ok, put in place of the committed record's
//!   pending T-M1, T-M4 and T-M6: the release gate's rule (`crossfx-core`'s
//!   `tests/support/release_gate.rs`, its one place) takes them for `bundle = true`.

#[path = "../../crossfx-core/tests/support/release_gate.rs"]
mod release_gate;

use std::path::{Path, PathBuf};

fn kit_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/gate-kit")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `$KitSteps`'s names, in the sitting's order, from `kit-common.ps1`.
fn steps() -> Vec<String> {
    let text = read(&kit_dir().join("kit-common.ps1")).replace("\r\n", "\n");
    let start = text
        .find("$KitSteps = [ordered]@{\n")
        .expect("kit-common.ps1 defines $KitSteps");
    let body = &text[start..];
    let body = &body[..body.find("\n}\n").expect("$KitSteps ends")];
    body.lines()
        .skip(1)
        .filter_map(|line| {
            let line = line.trim();
            let name = line.strip_prefix('\'')?;
            Some(name[..name.find('\'')?].to_owned())
        })
        .collect()
}

#[test]
fn every_step_has_its_thin_cmd_and_nothing_else_is_one() {
    let steps = steps();
    assert_eq!(
        steps.first().map(String::as_str),
        Some("01-protect-kit"),
        "the sitting starts by protecting the kit"
    );
    assert_eq!(steps.last().map(String::as_str), Some("99-remove-kit"));
    for step in &steps {
        let path = kit_dir().join(format!("{step}.cmd"));
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let expected = format!(
            "@echo off\r\nrem The CrossFX driver gate kit: the step {step} (kit-step.ps1). It never \
             waits for a key.\r\nsetlocal EnableDelayedExpansion\r\n\"%SystemRoot%\\System32\\\
             WindowsPowerShell\\v1.0\\powershell.exe\" -NoLogo -NoProfile -NonInteractive \
             -ExecutionPolicy Bypass -File \"%~dp0kit-step.ps1\" -Step {step} & exit /b \
             !ERRORLEVEL!\r\n"
        );
        assert_eq!(
            String::from_utf8_lossy(&bytes),
            expected,
            "{step}.cmd is not the step template (CRLF, as .gitattributes keeps it)"
        );
    }
    let mut cmds: Vec<String> = std::fs::read_dir(kit_dir())
        .expect("the kit folder")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter_map(|name| name.strip_suffix(".cmd").map(str::to_owned))
        .collect();
    cmds.sort();
    let mut sorted = steps.clone();
    sorted.sort();
    assert_eq!(
        cmds, sorted,
        "a .cmd that is no step, or a step without one"
    );
    let attributes = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.gitattributes"));
    assert!(attributes.contains("\n/packaging/windows/gate-kit/*.cmd -text\n"));
}

#[test]
fn the_kit_has_no_step_for_the_checks_the_owner_dropped() {
    // The owner's decision of 2026-12-01 (AGENTS.md §2.10): C2 (T-M7–T-M12, T-M8a), C7 (T-M5) and
    // C8 are not performed, nor T-M13 and T-M15; the kit has no step file for them.
    for entry in std::fs::read_dir(kit_dir()).expect("the kit folder") {
        let name = entry
            .expect("an entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        for dropped in [
            "C2-",
            "C7-",
            "C8-",
            "crash",
            "kill",
            "powercfg",
            "exclusive",
            "upgrade",
        ] {
            assert!(
                !name
                    .to_ascii_lowercase()
                    .contains(&dropped.to_ascii_lowercase()),
                "{name}: a step of a check the owner dropped ({dropped})"
            );
        }
    }
    let common = read(&kit_dir().join("kit-common.ps1"));
    for row in ["T-M5", "T-M7", "T-M8a", "T-M10", "T-M13", "T-M15"] {
        assert!(
            !common.contains(&format!("'{row}'")),
            "kit-common.ps1 composes {row}"
        );
    }
}

/// The value of `key = "..."` in the manifest's `[[file]]` whose `role` is `role`.
fn manifest_file_value(manifest: &str, role: &str, key: &str) -> String {
    let start = manifest
        .find(&format!("role = \"{role}\""))
        .unwrap_or_else(|| panic!("no [[file]] of role {role}"));
    let block = &manifest[start..];
    let block = &block[..block.find("[[file]]").unwrap_or(block.len())];
    let line = block
        .lines()
        .find(|l| l.starts_with(&format!("{key} = ")))
        .unwrap_or_else(|| panic!("the {role} file has no {key}"));
    line.split(['"', '\''])
        .nth(1)
        .unwrap_or_else(|| panic!("{line}"))
        .to_owned()
}

/// The value of `$name = '...'` in `kit-common.ps1`.
fn kit_value(common: &str, name: &str) -> String {
    let line = common
        .lines()
        .find(|l| l.starts_with(&format!("${name} = '")))
        .unwrap_or_else(|| panic!("kit-common.ps1 has no ${name}"));
    line.split('\'').nth(1).expect("a quoted value").to_owned()
}

#[test]
fn b6_and_the_reads_compare_the_manifests_and_crossfx_cores_facts() {
    let manifest = read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/fxvad/manifest.toml"),
    );
    let common = read(&kit_dir().join("kit-common.ps1"));
    assert_eq!(
        kit_value(&common, "FxvadPlacedInfSha256"),
        manifest_file_value(&manifest, "inf", "placed_sha256"),
        "B6 compares the placed CRLF INF's SHA-256 (D27), never the stored LF form's"
    );
    assert_eq!(
        kit_value(&common, "FxvadProvider"),
        manifest_file_value(&manifest, "inf", "provider")
    );
    let driver_ver = manifest_file_value(&manifest, "inf", "driver_ver");
    let (date, version) = driver_ver.split_once(',').expect("date,version");
    let mut parts = date.split('/');
    let (month, day, year) = (parts.next(), parts.next(), parts.next());
    assert_eq!(
        kit_value(&common, "FxvadDate"),
        format!("{}-{}-{}", year.unwrap(), month.unwrap(), day.unwrap())
    );
    assert_eq!(kit_value(&common, "FxvadVersion"), version);
    assert!(
        kit_value(&common, "FxvadHardwareId")
            .eq_ignore_ascii_case(crossfx_core::fxvad::HARDWARE_ID)
    );
    assert_eq!(
        kit_value(&common, "FxsoundUpgradeCode"),
        crossfx_core::fxvad::FXSOUND_UPGRADE_CODE
    );
}

#[cfg(windows)]
#[test]
fn the_kits_dry_runs_pass_and_its_rows_pass_the_release_gate() {
    use release_gate::{from_table, gate_refusals, repository_manifest, t_m8a_refusals};
    use std::process::Command;
    use toml::{Table, Value};

    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/test-gate-kit.ps1");
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gate-kit-fixture");
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot is set on Windows");
    let powershell =
        Path::new(&system_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    // As payload_checks.rs: a PowerShell 7 parent's module path would hide 5.1's own modules.
    let output = Command::new(powershell)
        .env_remove("PSModulePath")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script)
        .arg("-WorkDir")
        .arg(&work)
        .output()
        .expect("Windows PowerShell runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains(" passed, 0 failed"),
        "test-gate-kit.ps1 failed ({}):\n{stdout}\n{stderr}",
        output.status
    );

    // The rows of a sitting where every step was ok, in place of the committed pending rows.
    let rows: Table = toml::from_str(&read(&work.join("record-rows.toml")))
        .unwrap_or_else(|e| panic!("the composed rows do not parse: {e}"));
    let rows = rows["check"].as_array().expect("[[check]] rows").clone();
    let ids: Vec<&str> = rows
        .iter()
        .map(|r| r["id"].as_str().expect("an id"))
        .collect();
    assert_eq!(ids, ["T-M4", "T-M1", "T-M6"]);
    let mut record: Table =
        toml::from_str(&read(&release_gate::record_path()).replace("\r\n", "\n"))
            .expect("the committed record parses");
    let checks = record
        .get_mut("check")
        .and_then(Value::as_array_mut)
        .expect("the committed record's rows");
    checks.retain(|c| !ids.contains(&c["id"].as_str().unwrap_or_default()));
    checks.extend(rows);
    let record = from_table(&record).unwrap_or_else(|e| panic!("{e}"));
    let pins = repository_manifest().pins;
    let refused = gate_refusals(&record, &pins);
    assert!(
        refused.is_empty(),
        "the kit's rows for a sitting that passed do not pass the gate: {refused:#?}"
    );
    assert!(t_m8a_refusals(&record).is_empty());
}
