//! The driver's release gate, `packaging/windows/fxvad/release-gate.toml` (driver design rev 3
//! §7.4): its strict parser, the record's form, §7.4's rule for `bundle = true` (T-U1) and the
//! half of T-R8 that reads the record at release time (T-M8a, for every release with a Windows
//! asset, `bundle = false` included).
//!
//! The one place of the rule. Two test targets include this file with `#[path]`:
//! `fxvad_manifest.rs` (T-U1: `bundle = true` only beside a record that passes) and
//! `release_gate.rs` (the rule's own tests on fixtures, the committed record's form, and the
//! release entry that `release.yml` runs with `CROSSFX_RELEASE_GATE` set, package W4). Each uses
//! a part of it, hence `dead_code` is allowed here.
//!
//! The record is written by hand after the owner's checks (package W9), so it is parsed strictly:
//! an unknown key (a typo, or the withdrawn `finding_step` form of T-M2), a value of the wrong
//! type or a missing pin is a refusal, never a default. Pure: it reads files of the tree only.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml::{Table, Value};

/// `packaging/windows/fxvad`.
pub fn fxvad_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/fxvad")
}

/// The record's path beside the manifest.
pub fn record_path() -> PathBuf {
    fxvad_dir().join("release-gate.toml")
}

/// A file of `packaging/windows/fxvad`, its lines ending in LF whatever the checkout made of them.
pub fn text(name: &str) -> String {
    let path = fxvad_dir().join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// The rows of §7.4 that make the gate for `bundle = true` (C6, D21), as the owner's decisions of
/// 2026-12-01 reduce it: T-M1, T-M4 and T-M6 performed and passed; T-M5 passed or the owner's
/// record of 2026-12-01; T-M2, T-M3 and T-M14 the owner's earlier records of not performing them.
pub const GATE_ROWS: [&str; 7] = ["T-M1", "T-M2", "T-M3", "T-M4", "T-M5", "T-M6", "T-M14"];
/// The gate rows the short driver check performs (AGENTS.md §2.10, 2026-12-01): always passed.
pub const PERFORMED_ROWS: [&str; 3] = ["T-M1", "T-M4", "T-M6"];
/// The date of the owner's decision that cut 1.1.0's manual checks to one short driver check
/// (AGENTS.md §2.10, 2026-12-01 ≈00:50): T-M5, T-M7–T-M12 and T-M8a's live check not performed.
pub const CUT_DECISION_DATE: &str = "2026-12-01";
/// The gate rows that may be passed or the owner's record of [`CUT_DECISION_DATE`].
pub const CUT_GATE_ROWS: [&str; 1] = ["T-M5"];
/// The rows the owner decided not to perform (OD24, OD23, OD7), with their decision dates.
pub const OWNER_NOT_PERFORMED: [(&str, Option<&str>); 3] = [
    ("T-M2", Some("2026-11-29")),
    ("T-M3", Some("2026-11-29")),
    // OD7's date; §7.4's rule does not insist on it, a T-M14 record without the date stands.
    ("T-M14", None),
];
/// The checks planned in Phase C beside the gate, `gate = false` (ДР-5 (а), D20, OD21).
pub const PLANNED_ROWS: [&str; 6] = ["T-M7", "T-M8", "T-M9", "T-M10", "T-M11", "T-M12"];
/// 18.4's live check (ДР-6 (б), OD30): `gate = false`, `release_required = true`.
pub const RELEASE_ROW: &str = "T-M8a";
/// The three default roles of D28.
pub const ROLES: [&str; 3] = ["console", "multimedia", "communications"];
/// The two driver-bearing installers.
pub const INSTALLERS: [&str; 2] = ["setup", "msi"];
/// C4's two driver-adding `.msi` installs (scope fix round 4, V3-3).
pub const MSI_INSTALLS: [&str; 2] = ["interactive", "addlocal"];
/// T-M8a's `effective_mode` (§7.4; scope fix round 5, R4-3).
pub const T_M8A_MODES: [&str; 3] = ["fxsound-crossfx", "cable", "none"];
/// The guard's restart arguments (D30, §4.8).
pub const RESTART_ARGUMENTS: &str = "--hide --after-crash";
/// The version suffix of the crash-test build (D30, T-R10).
pub const CRASH_TEST_SUFFIX: &str = "-crashtest";

/// The fields of T-M1 for the defaults (D28, per installer; scope fix rounds 3 and 4).
const D28_FIELDS: [&str; 7] = [
    "defaults_moved_setup",
    "defaults_restored_setup",
    "defaults_moved_msi_interactive",
    "defaults_moved_msi_addlocal",
    "defaults_restored_msi",
    "msi_session0_matches_user",
    "msi_session0_diverged_in",
];
/// The fields of T-M8a's result (§7.4).
const T_M8A_FIELDS: [&str; 7] = [
    "restored_build",
    "effective_mode",
    "exit_code",
    "restarted_with",
    "restarts",
    "n11_shown",
    "last_panic_file",
];
/// The fields that describe the machine a gate row ran on (§7.4's T-M1 template).
const MACHINE_FIELDS: [&str; 5] = [
    "machine",
    "apo_step",
    "memory_integrity",
    "secure_boot",
    "leftover_fxsound_package",
];

/// The pins a record was passed for; a pin bump (rev 2 §2.10) invalidates it.
#[derive(Clone, Debug)]
pub struct Pins {
    pub package_commit: String,
    pub sys_git_blob: String,
    pub source_commit: String,
}

/// What the gate needs from `manifest.toml`.
#[derive(Clone, Debug)]
pub struct ManifestFacts {
    pub bundle: bool,
    pub pins: Pins,
    /// `[source] fork` (OA1); empty until the owner's fork exists.
    pub fork: String,
    /// The `path` of every `[[file]]` whose `sha256` is still empty (OA2).
    pub unpinned: Vec<String>,
}

fn manifest_string<'a>(t: &'a Table, key: &str, what: &str) -> &'a str {
    t.get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{what} has no string {key}"))
}

fn manifest_table<'a>(t: &'a Table, key: &str) -> &'a Table {
    t.get(key)
        .and_then(Value::as_table)
        .unwrap_or_else(|| panic!("the manifest has no [{key}]"))
}

/// The manifest's facts the gate reads.
pub fn manifest_facts(m: &Table) -> ManifestFacts {
    let files: Vec<&Table> = m
        .get("file")
        .and_then(Value::as_array)
        .expect("the manifest has [[file]] entries")
        .iter()
        .map(|v| v.as_table().expect("a [[file]] entry is a table"))
        .collect();
    let sys = files
        .iter()
        .find(|f| f.get("role").and_then(Value::as_str) == Some("sys"))
        .expect("a sys file");
    let source = manifest_table(m, "source");
    ManifestFacts {
        bundle: m
            .get("bundle")
            .and_then(Value::as_bool)
            .expect("the manifest has bundle = true | false"),
        pins: Pins {
            package_commit: manifest_string(manifest_table(m, "package"), "commit", "[package]")
                .to_owned(),
            sys_git_blob: manifest_string(sys, "git_blob", "the sys").to_owned(),
            source_commit: manifest_string(source, "commit", "[source]").to_owned(),
        },
        fork: manifest_string(source, "fork", "[source]").to_owned(),
        unpinned: files
            .iter()
            .filter(|f| f.get("sha256").and_then(Value::as_str) == Some(""))
            .map(|f| manifest_string(f, "path", "a [[file]]").to_owned())
            .collect(),
    }
}

/// `packaging/windows/fxvad/manifest.toml`'s facts.
pub fn repository_manifest() -> ManifestFacts {
    manifest_facts(&toml::from_str(&text("manifest.toml")).expect("manifest.toml is TOML"))
}

/// The record (§7.4). Every key is named here; any other key is refused.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: i64,
    pub package_commit: String,
    pub sys_git_blob: String,
    pub source_commit: String,
    #[serde(default)]
    pub check: Vec<Check>,
}

/// One `[[check]]` row. Which keys a row may carry depends on its id and its result; the form
/// check below says which.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    /// Only `gate = false` is ever written: on the planned rows and on T-M8a.
    pub gate: Option<bool>,
    /// Only on T-M8a, and there `true`.
    pub release_required: Option<bool>,
    /// `passed`, `failed`, `not_performed`, or `pending` (not run yet: what the committed record
    /// holds before the owner's sittings; every rule refuses it).
    pub result: String,
    pub installer: Option<Vec<String>>,
    pub date: Option<String>,
    pub machine: Option<String>,
    pub crossfx_build: Option<String>,
    pub apo_step: Option<bool>,
    pub memory_integrity: Option<String>,
    pub secure_boot: Option<String>,
    pub leftover_fxsound_package: Option<bool>,
    // D28, T-M1 only.
    pub defaults_moved_setup: Option<Vec<String>>,
    pub defaults_restored_setup: Option<bool>,
    pub defaults_moved_msi_interactive: Option<Vec<String>>,
    pub defaults_moved_msi_addlocal: Option<Vec<String>>,
    pub defaults_restored_msi: Option<bool>,
    pub msi_session0_matches_user: Option<bool>,
    pub msi_session0_diverged_in: Option<Vec<String>>,
    // A row not performed: the owner's decision.
    pub decided_by: Option<String>,
    pub decision_date: Option<String>,
    pub reason: Option<String>,
    // T-M8a only.
    pub restored_build: Option<String>,
    pub effective_mode: Option<String>,
    pub exit_code: Option<String>,
    pub restarted_with: Option<String>,
    pub restarts: Option<i64>,
    pub n11_shown: Option<bool>,
    pub last_panic_file: Option<bool>,
    pub notes: Option<String>,
}

impl Check {
    /// The names of the optional keys this row carries.
    fn present(&self) -> BTreeSet<&'static str> {
        let mut set = BTreeSet::new();
        let mut put = |name: &'static str, here: bool| {
            if here {
                set.insert(name);
            }
        };
        put("installer", self.installer.is_some());
        put("date", self.date.is_some());
        put("machine", self.machine.is_some());
        put("crossfx_build", self.crossfx_build.is_some());
        put("apo_step", self.apo_step.is_some());
        put("memory_integrity", self.memory_integrity.is_some());
        put("secure_boot", self.secure_boot.is_some());
        put(
            "leftover_fxsound_package",
            self.leftover_fxsound_package.is_some(),
        );
        put("defaults_moved_setup", self.defaults_moved_setup.is_some());
        put(
            "defaults_restored_setup",
            self.defaults_restored_setup.is_some(),
        );
        put(
            "defaults_moved_msi_interactive",
            self.defaults_moved_msi_interactive.is_some(),
        );
        put(
            "defaults_moved_msi_addlocal",
            self.defaults_moved_msi_addlocal.is_some(),
        );
        put(
            "defaults_restored_msi",
            self.defaults_restored_msi.is_some(),
        );
        put(
            "msi_session0_matches_user",
            self.msi_session0_matches_user.is_some(),
        );
        put(
            "msi_session0_diverged_in",
            self.msi_session0_diverged_in.is_some(),
        );
        put("decided_by", self.decided_by.is_some());
        put("decision_date", self.decision_date.is_some());
        put("reason", self.reason.is_some());
        put("restored_build", self.restored_build.is_some());
        put("effective_mode", self.effective_mode.is_some());
        put("exit_code", self.exit_code.is_some());
        put("restarted_with", self.restarted_with.is_some());
        put("restarts", self.restarts.is_some());
        put("n11_shown", self.n11_shown.is_some());
        put("last_panic_file", self.last_panic_file.is_some());
        set
    }

    fn has_reason(&self) -> bool {
        self.reason.as_deref().is_some_and(|r| !r.trim().is_empty())
    }
}

/// The record, parsed strictly.
pub fn parse(text: &str) -> Result<Record, String> {
    toml::from_str(&text.replace("\r\n", "\n"))
        .map_err(|e| format!("release-gate.toml does not parse: {e}"))
}

/// A record given as a table (the fixtures edit tables).
pub fn from_table(table: &Table) -> Result<Record, String> {
    parse(&toml::to_string(table).expect("a table serialises"))
}

/// The committed record, if there is one.
pub fn repository_record() -> Option<Result<Record, String>> {
    match std::fs::read_to_string(record_path()) {
        Ok(text) => Some(parse(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{}: {e}", record_path().display()),
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `YYYY-MM-DD` with a month and a day that exist (no placeholder such as `2026-12-..`).
pub fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let number = |r: std::ops::Range<usize>| {
        s.get(r)
            .filter(|p| p.bytes().all(|c| c.is_ascii_digit()))
            .and_then(|p| p.parse::<u32>().ok())
    };
    let (Some(year), Some(month), Some(day)) = (number(0..4), number(5..7), number(8..10)) else {
        return false;
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    year >= 2026 && (1..=days).contains(&day)
}

/// `0x` and eight hex digits (either case), as an NTSTATUS.
pub fn ntstatus(s: &str) -> Option<u32> {
    let digits = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// An error-severity NTSTATUS: the top two bits set (`0xC…`, e.g. `0xC0000409`, `0xC0000005`);
/// never 1, which is `taskkill /F` and «Снять задачу» (D30).
pub fn is_error_ntstatus(s: &str) -> bool {
    ntstatus(s).is_some_and(|v| v >> 30 == 0b11)
}

/// `CI run <id>, <version>` (§7.4's `crossfx_build`) as (run id, version).
pub fn ci_build(s: &str) -> Option<(&str, &str)> {
    let (run, version) = s.strip_prefix("CI run ")?.split_once(", ")?;
    let ok_run = !run.is_empty() && run.bytes().all(|b| b.is_ascii_digit());
    let ok_version = !version.is_empty()
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'+');
    (ok_run && ok_version).then_some((run, version))
}

fn list_refusals(
    no: &mut Vec<String>,
    id: &str,
    key: &str,
    list: Option<&Vec<String>>,
    allowed: &[&str],
    may_be_empty: bool,
) {
    let Some(list) = list else { return };
    let mut seen = BTreeSet::new();
    for item in list {
        if !allowed.contains(&item.as_str()) {
            no.push(format!("{id}: {key} names '{item}' (allowed: {allowed:?})"));
        }
        if !seen.insert(item.as_str()) {
            no.push(format!("{id}: {key} names '{item}' twice"));
        }
    }
    if list.is_empty() && !may_be_empty {
        no.push(format!("{id}: {key} is empty"));
    }
}

/// The record's form, whatever the manifest's `bundle`: the pins are the manifest's, every row is
/// one of §7.4's, once, with the keys its id and result allow and well-formed values. This holds
/// for the committed record at every commit, before and after the owner's sittings.
pub fn form_refusals(r: &Record, pins: &Pins) -> Vec<String> {
    let mut no = Vec::new();
    if r.schema != 1 {
        no.push(format!("schema is {}, not 1", r.schema));
    }
    for (key, have, want) in [
        ("package_commit", &r.package_commit, &pins.package_commit),
        ("sys_git_blob", &r.sys_git_blob, &pins.sys_git_blob),
        ("source_commit", &r.source_commit, &pins.source_commit),
    ] {
        if have != want {
            no.push(format!(
                "{key} is {have}, not the manifest's {want} (a pin bump invalidates the record)"
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for c in &r.check {
        let id = c.id.as_str();
        if !seen.insert(id) {
            no.push(format!("{id} twice"));
        }
        let gate_row = GATE_ROWS.contains(&id);
        let known = gate_row || PLANNED_ROWS.contains(&id) || id == RELEASE_ROW;
        if !known {
            no.push(format!(
                "{id} is no row of §7.4 (T-M3a is withdrawn and its id not reused; T-M13 is \
                 1.2.0's, in the APO's own record)"
            ));
            continue;
        }
        match (gate_row, c.gate) {
            (_, Some(true)) => no.push(format!("{id}: gate = true (only gate = false is written)")),
            (true, Some(false)) => no.push(format!(
                "{id} is a gate row; gate = false would take it out of the gate"
            )),
            (false, None) => no.push(format!(
                "{id} is no gate row; a planned check carries gate = false"
            )),
            _ => {}
        }
        match (id == RELEASE_ROW, c.release_required) {
            (true, Some(true)) => {}
            (true, _) => no.push(format!("{id}: release_required = true is missing")),
            (false, Some(_)) => no.push(format!("{id}: release_required is T-M8a's alone")),
            (false, None) => {}
        }
        let result = c.result.as_str();
        if !["passed", "failed", "not_performed", "pending"].contains(&result) {
            no.push(format!(
                "{id}: result '{result}' (passed | failed | not_performed | pending)"
            ));
        }

        let present = c.present();
        let decision = ["decided_by", "decision_date", "reason"];
        if result == "not_performed" {
            if c.decided_by.as_deref() != Some("owner") {
                no.push(format!(
                    "{id}: not_performed without decided_by = \"owner\""
                ));
            }
            if !c.decision_date.as_deref().is_some_and(is_date)
                && !(id == "T-M14" && c.decision_date.is_none())
            {
                no.push(format!("{id}: not_performed without a decision_date"));
            }
            if !c.has_reason() {
                no.push(format!("{id}: not_performed without a reason"));
            }
        } else {
            for key in decision {
                if present.contains(key) {
                    no.push(format!("{id}: {key} belongs to a not_performed row"));
                }
            }
        }
        // The header's promise (pa4): a pending row carries no result's fields, so a half-filled
        // row never reads as a check that ran.
        if result == "pending" {
            for key in present.iter().filter(|k| !decision.contains(k)) {
                no.push(format!(
                    "{id}: {key} is a result's field; a pending row carries none"
                ));
            }
        }
        // §7.4's template: a passed gate row records when, where and on which build it ran.
        if result == "passed" && gate_row {
            for (key, here) in [
                ("date", c.date.is_some()),
                ("machine", c.machine.is_some()),
                ("crossfx_build", c.crossfx_build.is_some()),
            ] {
                if !here {
                    no.push(format!(
                        "{id}: a passed gate row records its {key} (§7.4's template)"
                    ));
                }
            }
        }
        for key in &present {
            let allowed = match *key {
                "installer" | "date" | "crossfx_build" => true,
                k if decision.contains(&k) => true,
                k if D28_FIELDS.contains(&k) => id == "T-M1",
                k if T_M8A_FIELDS.contains(&k) => id == RELEASE_ROW,
                k if MACHINE_FIELDS.contains(&k) => gate_row,
                _ => false,
            };
            if !allowed {
                no.push(format!("{id}: {key} is not a key of this row"));
            }
        }

        if let Some(date) = &c.date
            && !is_date(date)
        {
            no.push(format!("{id}: date '{date}' is not YYYY-MM-DD"));
        }
        if let Some(date) = &c.decision_date
            && !is_date(date)
        {
            no.push(format!("{id}: decision_date '{date}' is not YYYY-MM-DD"));
        }
        list_refusals(
            &mut no,
            id,
            "installer",
            c.installer.as_ref(),
            &INSTALLERS,
            false,
        );
        for (key, list) in [
            ("defaults_moved_setup", &c.defaults_moved_setup),
            (
                "defaults_moved_msi_interactive",
                &c.defaults_moved_msi_interactive,
            ),
            (
                "defaults_moved_msi_addlocal",
                &c.defaults_moved_msi_addlocal,
            ),
        ] {
            // Empty is an observation too: no role moved (D28's "no move → nothing").
            list_refusals(&mut no, id, key, list.as_ref(), &ROLES, true);
        }
        list_refusals(
            &mut no,
            id,
            "msi_session0_diverged_in",
            c.msi_session0_diverged_in.as_ref(),
            &MSI_INSTALLS,
            true,
        );
        if let (Some(matches), Some(diverged)) =
            (c.msi_session0_matches_user, &c.msi_session0_diverged_in)
            && matches != diverged.is_empty()
        {
            no.push(format!(
                "{id}: msi_session0_matches_user = {matches} disagrees with \
                 msi_session0_diverged_in = {diverged:?}"
            ));
        }
        for (key, value) in [
            ("memory_integrity", &c.memory_integrity),
            ("secure_boot", &c.secure_boot),
        ] {
            if let Some(v) = value
                && v != "on"
                && v != "off"
            {
                no.push(format!("{id}: {key} '{v}' (on | off, as A0 read it)"));
            }
        }
        if c.apo_step == Some(true) {
            no.push(format!(
                "{id}: apo_step = true (no 1.1.0 build carries the APO, D25)"
            ));
        }
        if let Some(machine) = &c.machine
            && (machine.contains('@') || machine.trim().is_empty())
        {
            no.push(format!(
                "{id}: machine names a person or nothing (AGENTS.md §2.9): {machine}"
            ));
        }
        if let Some(mode) = &c.effective_mode
            && !T_M8A_MODES.contains(&mode.as_str())
        {
            no.push(format!(
                "{id}: effective_mode '{mode}' (allowed: {T_M8A_MODES:?})"
            ));
        }
        if let Some(code) = &c.exit_code
            && ntstatus(code).is_none()
        {
            no.push(format!(
                "{id}: exit_code '{code}' is not 0x and eight hex digits"
            ));
        }
        if c.restarts.is_some_and(|n| n < 0) {
            no.push(format!("{id}: restarts is negative"));
        }
        for (key, build) in [
            ("crossfx_build", &c.crossfx_build),
            ("restored_build", &c.restored_build),
        ] {
            if let Some(b) = build
                && ci_build(b).is_none()
            {
                no.push(format!(
                    "{id}: {key} '{b}' is not \"CI run <id>, <version>\""
                ));
            }
        }
    }
    no
}

/// The owner's record of not performing `id` (T-M2, T-M3: 2026-11-29; T-M14: 2026-11-17, the
/// date optional; T-M5 and T-M8a: 2026-12-01), or why the row is not it.
fn owner_record_refusals(c: &Check, date: Option<&str>) -> Vec<String> {
    let mut no = Vec::new();
    let id = c.id.as_str();
    let date_ok = match date {
        Some(d) => c.decision_date.as_deref() == Some(d),
        None => c.decision_date.as_deref().is_none_or(|d| d == "2026-11-17"),
    };
    if c.result != "not_performed"
        || c.decided_by.as_deref() != Some("owner")
        || !date_ok
        || !c.has_reason()
    {
        no.push(format!(
            "{id} is not the owner's not_performed record{}",
            date.map(|d| format!(" of {d}")).unwrap_or_default()
        ));
    }
    no
}

fn row<'a>(r: &'a Record, id: &str) -> Option<&'a Check> {
    r.check.iter().find(|c| c.id == id)
}

/// §7.4's rule for `bundle = true` (T-U1 at test time, T-R8 at release), as the owner's decisions
/// of 2026-12-01 reduce it: the record's form, the short driver check's rows T-M1, T-M4 and T-M6
/// passed (T-M1 and T-M6 for both installers, T-M1's D28 fields), T-M5 passed or the owner's
/// record of 2026-12-01, T-M2 and T-M3 only as the owner's records of 2026-11-29, T-M14 passed or
/// the owner's record, no other gate row not performed. Rows with `gate = false` are not looked at here (T-M8a is
/// [`t_m8a_refusals`]'s). Empty when `bundle = true` may stand beside the record.
pub fn gate_refusals(r: &Record, pins: &Pins) -> Vec<String> {
    let mut no = form_refusals(r, pins);
    let both_installers = |c: &Check| {
        c.installer
            .as_ref()
            .map(|l| l.iter().map(String::as_str).collect::<BTreeSet<_>>())
            == Some(BTreeSet::from(INSTALLERS))
    };
    for id in PERFORMED_ROWS.iter().chain(CUT_GATE_ROWS.iter()).copied() {
        let cut = CUT_GATE_ROWS.contains(&id);
        match row(r, id) {
            None => no.push(format!("{id} missing")),
            // T-M5: the owner's record of 2026-12-01 stands in for a pass.
            Some(c) if cut && c.result == "not_performed" => {
                no.extend(owner_record_refusals(c, Some(CUT_DECISION_DATE)));
            }
            Some(c) if c.result != "passed" => {
                no.push(format!("{id} is not passed ({})", c.result));
                if c.result == "not_performed" {
                    no.push(format!(
                        "{id} is not_performed (only T-M2, T-M3 and T-M14 may be, and T-M5 as \
                         the owner's record of {CUT_DECISION_DATE}; T-M1, T-M4 and T-M6 are the \
                         short driver check's)"
                    ));
                }
            }
            Some(c) if (id == "T-M1" || id == "T-M6") && !both_installers(c) => {
                no.push(format!("{id} is not passed for both installers"));
            }
            Some(_) => {}
        }
    }
    if let Some(c) = row(r, "T-M1") {
        for (key, value) in [
            ("defaults_restored_setup", c.defaults_restored_setup),
            ("defaults_restored_msi", c.defaults_restored_msi),
            ("msi_session0_matches_user", c.msi_session0_matches_user),
        ] {
            if value != Some(true) {
                no.push(format!("T-M1: {key} is not true"));
            }
        }
        for (key, list) in [
            (
                "defaults_moved_msi_interactive",
                &c.defaults_moved_msi_interactive,
            ),
            (
                "defaults_moved_msi_addlocal",
                &c.defaults_moved_msi_addlocal,
            ),
        ] {
            if list.is_none() {
                no.push(format!("T-M1: no {key} list"));
            }
        }
        if c.msi_session0_diverged_in
            .as_ref()
            .is_none_or(|l| !l.is_empty())
        {
            no.push("T-M1: msi_session0_diverged_in is not an empty list".to_owned());
        }
    }
    for (id, date) in OWNER_NOT_PERFORMED {
        match row(r, id) {
            None => no.push(format!("{id} missing")),
            Some(c) if id == "T-M14" && c.result == "passed" => {}
            Some(c) => no.extend(owner_record_refusals(c, date)),
        }
    }
    no
}

/// T-R8's half that reads the record (§2.8, §7.4; ДР-6 (б), OD30; scope fix rounds 5 and 6; the
/// owner's decision of 2026-12-01): every release with a Windows asset, `bundle = false`
/// included, needs T-M8a either as the owner's not_performed record of 2026-12-01 (the live check
/// dropped; 18.4 itself ships, checked by CI's T-C15 and the unit tests) or passed — an
/// error-severity exit code, the guard's one restart with `--hide --after-crash`, N11 shown,
/// `last-panic.txt` written after the step's start, an effective mode of §7.4, and the gate's
/// build put back after the crash-test build of the same CI run. Never pending, never failed,
/// never another not_performed.
pub fn t_m8a_refusals(r: &Record) -> Vec<String> {
    let mut no = Vec::new();
    let Some(c) = row(r, RELEASE_ROW) else {
        return vec![format!("{RELEASE_ROW} missing")];
    };
    if c.result == "not_performed" {
        let found = owner_record_refusals(c, Some(CUT_DECISION_DATE));
        if found.is_empty() {
            return no;
        }
        no.extend(found);
        no.push(format!(
            "{RELEASE_ROW} is not passed (not_performed): only the owner's record of \
             {CUT_DECISION_DATE} stands in for a pass (AGENTS.md §2.10)"
        ));
        return no;
    }
    if c.result != "passed" {
        no.push(format!(
            "{RELEASE_ROW} is not passed ({}): a failed one is repeated on the fixed build; \
             not_performed only as the owner's record of {CUT_DECISION_DATE}",
            c.result
        ));
    }
    if !c.date.as_deref().is_some_and(is_date) {
        no.push(format!("{RELEASE_ROW}: no date"));
    }
    match c.exit_code.as_deref() {
        Some(code) if is_error_ntstatus(code) => {}
        other => no.push(format!(
            "{RELEASE_ROW}: exit_code {} is not an error-severity NTSTATUS (never 1)",
            other.unwrap_or("(none)")
        )),
    }
    if c.restarted_with.as_deref() != Some(RESTART_ARGUMENTS) {
        no.push(format!(
            "{RELEASE_ROW}: restarted_with is not \"{RESTART_ARGUMENTS}\""
        ));
    }
    if c.restarts != Some(1) {
        no.push(format!("{RELEASE_ROW}: restarts is not 1"));
    }
    for (key, value) in [
        ("n11_shown", c.n11_shown),
        ("last_panic_file", c.last_panic_file),
    ] {
        if value != Some(true) {
            no.push(format!("{RELEASE_ROW}: {key} is not true"));
        }
    }
    if !c
        .effective_mode
        .as_deref()
        .is_some_and(|m| T_M8A_MODES.contains(&m))
    {
        no.push(format!(
            "{RELEASE_ROW}: no effective_mode of {T_M8A_MODES:?}"
        ));
    }
    let crash = c.crossfx_build.as_deref().and_then(ci_build);
    let restored = c.restored_build.as_deref().and_then(ci_build);
    match (crash, restored) {
        (Some((crash_run, crash_version)), Some((restored_run, restored_version))) => {
            if restored_version.contains(CRASH_TEST_SUFFIX) {
                no.push(format!(
                    "{RELEASE_ROW}: restored_build is a crash-test build ({restored_version})"
                ));
            }
            if crash_version != format!("{restored_version}{CRASH_TEST_SUFFIX}") {
                no.push(format!(
                    "{RELEASE_ROW}: crossfx_build {crash_version} is not the crash-test build of \
                     restored_build {restored_version}"
                ));
            }
            if crash_run != restored_run {
                no.push(format!(
                    "{RELEASE_ROW}: the crash-test build (run {crash_run}) and the restored build \
                     (run {restored_run}) are not of the same CI run"
                ));
            }
        }
        _ => no.push(format!(
            "{RELEASE_ROW}: crossfx_build and restored_build must both be \"CI run <id>, <version>\""
        )),
    }
    no
}

/// Everything the record decides for a release (T-R8's record half; the zip, its top folder, the
/// other assets and T-B5/T-B9 are `release.yml`'s own checks, package W4): the record's form for
/// these pins; T-M8a when the release has a Windows asset; and with `bundle = true` §7.4's rule,
/// the owner's fork (OA1) and every SHA-256 (OA2).
pub fn release_refusals(r: &Record, m: &ManifestFacts, windows_asset: bool) -> Vec<String> {
    let mut no = if m.bundle {
        gate_refusals(r, &m.pins)
    } else {
        form_refusals(r, &m.pins)
    };
    if windows_asset {
        no.extend(t_m8a_refusals(r));
    }
    if m.bundle {
        if m.fork.is_empty() {
            no.push("bundle = true without the owner's fork ([source] fork, OA1)".to_owned());
        }
        for path in &m.unpinned {
            no.push(format!("bundle = true, but {path} has no SHA-256 (OA2)"));
        }
    }
    no
}
