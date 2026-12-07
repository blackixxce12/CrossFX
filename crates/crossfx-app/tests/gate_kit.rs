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

/// The sitting's order as `checklist-ru.md` walks it: the table of section 6 and the sections after
/// it. It is `$KitSteps` with `C4-first-start` placed after the interactive install it follows and
/// `tone` after `C1-start-crossfx`, which is what the sitting does.
const SITTING: [&str; 26] = [
    "01-protect-kit",
    "00-precheck",
    "A1-setup-install",
    "A1-stands-aside",
    "A1-setup-uninstall",
    "A2-msi-interactive",
    "A2-msi-uninstall",
    "A2-msi-silent",
    "B3-backup-fxsound",
    "B4-uninstall-fxsound",
    "B6-delete-leftover",
    "C1-setup-install",
    "C1-start-crossfx",
    "tone",
    "C3-setup-uninstall",
    "C4-msi-interactive",
    "C4-first-start",
    "C4-msi-uninstall",
    "C4-msi-silent-addlocal",
    "C4-msi-silent-plain",
    "D1-reinstall-fxsound",
    "D2-restore-fxsound-data",
    "D7-start-fxsound",
    "D8-check",
    "90-record-rows",
    "99-remove-kit",
];

fn russian_text(name: &str) -> String {
    read(&kit_dir().join(name)).replace("\r\n", "\n")
}

/// The step names a Markdown text names as `` `<step>.cmd` ``, in the order of their first mention.
fn steps_in_order_of_mention(text: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for step in steps() {
        if let Some(at) = text.find(&format!("`{step}.cmd`")) {
            found.push((at, step));
        }
    }
    found.sort();
    found.into_iter().map(|(_, step)| step).collect()
}

#[test]
fn the_russian_checklist_walks_every_step_of_the_sitting_in_its_order() {
    let known = steps();
    let mut sitting: Vec<&str> = SITTING.to_vec();
    sitting.sort_unstable();
    let mut all: Vec<&str> = known.iter().map(String::as_str).collect();
    all.sort_unstable();
    assert_eq!(
        sitting, all,
        "SITTING is the kit's steps, no more and no fewer"
    );

    let checklist = russian_text("checklist-ru.md");
    let table_start = checklist
        .find("\n## 6. ")
        .expect("section 6, the order of the steps");
    let phases_start = checklist.find("\n## 7. ").expect("section 7, phase A");
    // The table of section 6: one step per row, in the sitting's order.
    assert_eq!(
        steps_in_order_of_mention(&checklist[table_start..phases_start]),
        SITTING,
        "the table in section 6 does not list the steps in the sitting's order"
    );
    // The sections that describe the steps: each step is first named where it is done.
    assert_eq!(
        steps_in_order_of_mention(&checklist[phases_start..]),
        SITTING,
        "the sections after the table name the steps in another order than the sitting's"
    );
}

#[test]
fn the_russian_checklist_holds_the_owners_decisions() {
    let checklist = russian_text("checklist-ru.md");
    // The three checks, the record and the separate `bundle = true` commit.
    for needle in [
        "T-M4",
        "T-M1",
        "T-M6",
        "release-gate.toml",
        "`bundle = true` ставится отдельным проверенным коммитом",
        "Фаза D выполняется всегда",
        "C:\\ProgramData\\CrossFX-Checks\\fxvad\\",
        "Admin Approval Mode",
        "CrossFX-E1b",
        "msiexec /x",
        "`/force`",
        "Осмотр интерфейса",
        "Драйвер FxSound (установлен CrossFX)",
        "Уступить программе",
        "backup-copied.txt",
        // Fix round 1 of wave 5: the tone's verdict T-M1 needs (pb4), the guard for Git Bash
        // (pb3), the English shots for the README (pc3), the SAC stop and page (pc10, pc2).
        "out\\tone-verdict.txt",
        "crossfx_meter_moved = true",
        "MSYS_NO_PATHCONV=1 cmd.exe /c",
        "time_utc",
        "--language=en",
        "--language=system",
        "Smart App Control включён",
    ] {
        assert!(
            checklist.contains(needle),
            "checklist-ru.md lacks {needle:?}"
        );
    }
    // No section is about a check the owner dropped (2026-12-01): they are named only in the
    // sentence that says there is no step file for them and in the closing section.
    let headings: Vec<&str> = checklist.lines().filter(|l| l.starts_with('#')).collect();
    for dropped in [
        "T-M5", "T-M7", "T-M8", "T-M9", "T-M10", "T-M11", "T-M12", "T-M13", "T-M15",
    ] {
        assert!(
            !headings.iter().any(|h| h.contains(dropped)),
            "a section of checklist-ru.md is about {dropped}, which is not performed"
        );
        assert!(
            checklist.contains(dropped),
            "the closing section names {dropped} as not performed"
        );
    }
    let closing = &checklist[checklist
        .find("\n## 15. ")
        .expect("section 15, what is not performed")..];
    for dropped in ["T-M2", "T-M3", "T-M14", "T-M5", "T-M8a", "T-M13", "T-M15"] {
        assert!(closing.contains(dropped), "section 15 lacks {dropped}");
    }
    assert!(
        checklist.lines().filter(|l| l.starts_with("## ")).count() >= 15,
        "the checklist's sections"
    );
}

/// The steps whose start refuses over a leftover driver devnode: those that run
/// `Assert-PhaseCStart` (C1's and the three C4 installs), by way of the dispatch table.
fn steps_that_start_with_the_phase_c_check() -> Vec<String> {
    let text = read(&kit_dir().join("kit-step.ps1")).replace("\r\n", "\n");
    // The functions whose body calls Assert-PhaseCStart (not its own definition).
    let mut callers: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("function ") {
            let name = rest.split([' ', '{', '(']).next();
            current = name.map(str::to_owned);
        } else if line.contains("Assert-PhaseCStart")
            && let Some(name) = &current
            && name != "Assert-PhaseCStart"
            && !callers.contains(name)
        {
            callers.push(name.clone());
        }
    }
    let mut steps = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('\'') else {
            continue;
        };
        let Some((step, rest)) = rest.split_once('\'') else {
            continue;
        };
        // `= { Assert-KitProtected; Invoke-C1SetupInstall }`: the caller's name, then a space.
        if rest.contains("= {") && callers.iter().any(|c| rest.contains(&format!("{c} "))) {
            steps.push(step.to_owned());
        }
    }
    steps
}

/// D1's command: the installer's own options, then Windows Installer's (the other order is its
/// "Invalid command line", as the check of 2026-12-07 found), in the step and in the checklist.
#[test]
fn d1_gives_the_installers_own_options_first() {
    let step = read(&kit_dir().join("kit-step.ps1"));
    let checklist = russian_text("checklist-ru.md");
    assert!(step.contains(
        "Invoke-KitProcess $installer \"/exenoui /exelog `\"$log`\" /qn /norestart\" 30"
    ));
    assert!(checklist.contains(
        "`fxsound_setup.exe /exenoui /exelog \"out\\D1-fxsound-install.log\" /qn /norestart`"
    ));
}

#[test]
fn section_14_sends_claude_to_no_step_that_refuses_over_a_leftover_devnode() {
    // pc8-r: the row for "D1 refuses over the driver's device left after T-M6" once told Claude to
    // run C1 and C3 again, but C1's start refuses in exactly that state (and a re-run would put a
    // STOPPED result in place of the output T-M1's row stands on).
    let refusing = steps_that_start_with_the_phase_c_check();
    for expected in [
        "C1-setup-install",
        "C4-msi-interactive",
        "C4-msi-silent-addlocal",
        "C4-msi-silent-plain",
    ] {
        assert!(
            refusing.iter().any(|s| s == expected),
            "{expected} runs the Phase C start check ({refusing:?})"
        );
    }
    let checklist = russian_text("checklist-ru.md");
    let start = checklist
        .find("\n## 14. ")
        .expect("section 14, if something goes wrong");
    let end = checklist.find("\n## 15. ").expect("section 15");
    let mut rows_about_the_devnode = 0;
    for row in checklist[start..end]
        .lines()
        .filter(|l| l.starts_with("| D1 ") && l.contains("остаётся устройство"))
    {
        rows_about_the_devnode += 1;
        for step in &refusing {
            let named = format!("`{step}.cmd`");
            if row.contains(&named) {
                assert!(
                    row.contains(&format!("{named} заново не запускать")),
                    "section 14 row names {named}, which refuses over a leftover devnode, \
                     other than to say it is not run again: {row}"
                );
            }
        }
    }
    assert!(
        rows_about_the_devnode >= 1,
        "section 14 has the D1 row for a leftover driver device"
    );
}

#[test]
fn the_checklists_installer_pins_are_the_kits_and_agents_mds() {
    // The table of section 5 (size and SHA-256 of each version's installer) is `$FxsoundReleases`.
    let common = read(&kit_dir().join("kit-common.ps1"));
    let checklist = russian_text("checklist-ru.md");
    let mut seen = 0;
    for line in common.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('\'') else {
            continue;
        };
        let Some((version, rest)) = rest.split_once('\'') else {
            continue;
        };
        if !rest.contains("ProductCode = ") {
            continue;
        }
        let field = |key: &str| -> String {
            let at = rest
                .find(&format!("{key} = "))
                .unwrap_or_else(|| panic!("{version}: no {key}"))
                + key.len()
                + 3;
            rest[at..]
                .split(';')
                .next()
                .unwrap()
                .trim()
                .trim_end_matches('}')
                .trim()
                .trim_matches('\'')
                .to_owned()
        };
        let size: u64 = field("Size").parse().expect("a size");
        let digits = size.to_string();
        let mut grouped = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                grouped.push(' ');
            }
            grouped.push(c);
        }
        let row = format!(
            "| {version} | `{}` | {grouped} | `{}` |",
            field("Release"),
            field("Sha256")
        );
        assert!(
            checklist.contains(&row),
            "checklist-ru.md section 5 lacks the row {row:?} ($FxsoundReleases)"
        );
        seen += 1;
    }
    assert_eq!(seen, 3, "1.2.16.0, 1.2.17.0 and 1.2.18.0");
}

#[test]
fn the_russian_report_template_has_the_owners_sections() {
    let report = russian_text("report-ru.md");
    let headings: Vec<&str> = report.lines().filter(|l| l.starts_with("## ")).collect();
    // What was checked, the result of each check, what was found, the state FxSound was left in.
    for section in [
        "Итог одной строкой",
        "Что проверялось",
        "Результат по проверкам",
        "Что нашли",
        "Состояние FxSound",
        "Запись и что дальше",
    ] {
        assert!(
            headings.iter().any(|h| h.contains(section)),
            "report-ru.md has no section {section:?}"
        );
    }
    for check in ["T-M4", "T-M1", "T-M6"] {
        assert!(report.contains(check), "report-ru.md lacks {check}");
    }
}

#[test]
fn the_russian_texts_name_nobody_and_hint_at_no_affiliation() {
    for name in ["checklist-ru.md", "report-ru.md"] {
        let text = russian_text(name);
        let lower = text.to_lowercase();
        // AGENTS.md §2.2: never "Official Driver"; the driver is FxSound LLC's, named so.
        assert!(
            !lower.contains("official driver"),
            "{name}: \"Official Driver\""
        );
        // AGENTS.md §2.9 and the record's rule: no person, no e-mail, no path of a user profile.
        assert!(!text.contains('@'), "{name}: an `@` (an e-mail address?)");
        assert!(
            !text.contains("C:\\Users\\"),
            "{name}: a path under a user profile"
        );
        assert!(
            !text.contains("Администратор"),
            "{name}: a user profile's name"
        );
        // The one place that speaks of FxSound LLC and CrossFX together says they are not related.
        for line in text.lines().filter(|l| l.contains("FxSound LLC")) {
            for banned in ["партнёр", "официальн", "совместн", "в сотрудничестве"]
            {
                assert!(
                    !line.to_lowercase().contains(banned),
                    "{name}: {line:?} hints at a relation to FxSound LLC ({banned})"
                );
            }
        }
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
