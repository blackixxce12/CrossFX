//! T-U1 (driver design rev 3 §7.1, §2.3, §7.4; rev 2 §2.3, §6.1): the driver package's manifest,
//! `packaging/windows/fxvad/manifest.toml`, against [`crossfx_core::fxvad`], against
//! `NOTICE.txt` beside it, and against the release gate's rule.
//!
//! The manifest is the one source of truth for the driver's bytes, and `crossfx_core::fxvad` is
//! the one place of the constants the app, the self-test and the helper share (wave 1). This test
//! is what ties the two together: the bundled version and date, the source tag and commit, the
//! INF's ids. It also holds the manifest to the part of TOML `fetch-fxvad.ps1` can read without a
//! TOML library, and holds `bundle = true` to a `release-gate.toml` that passes §7.4's rule for
//! these very pins (T-R8 repeats the rule at release time, package W4).
//!
//! Pure: it reads three files of the tree and nothing of the machine, on every system.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crossfx_core::fxvad::{self, DriverKind};
use toml::{Table, Value};

fn fxvad_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/fxvad")
}

/// A file of `packaging/windows/fxvad`, its lines ending in LF whatever the checkout made of them.
fn text(name: &str) -> String {
    let path = fxvad_dir().join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

fn manifest() -> Table {
    toml::from_str(&text("manifest.toml")).expect("manifest.toml is TOML")
}

fn table<'a>(t: &'a Table, key: &str) -> &'a Table {
    t.get(key)
        .and_then(Value::as_table)
        .unwrap_or_else(|| panic!("the manifest has no [{key}]"))
}

fn string<'a>(t: &'a Table, key: &str, what: &str) -> &'a str {
    t.get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{what} has no string {key}"))
}

fn integer(t: &Table, key: &str, what: &str) -> i64 {
    t.get(key)
        .and_then(Value::as_integer)
        .unwrap_or_else(|| panic!("{what} has no whole number {key}"))
}

fn files(m: &Table) -> Vec<&Table> {
    m.get("file")
        .and_then(Value::as_array)
        .expect("the manifest has [[file]] entries")
        .iter()
        .map(|v| v.as_table().expect("a [[file]] entry is a table"))
        .collect()
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn bundle(m: &Table) -> bool {
    m.get("bundle")
        .and_then(Value::as_bool)
        .expect("the manifest has bundle = true | false")
}

/// "03/17/2021,14.1.0.0" as ("2021-03-17", 14.1.0.0).
fn driver_ver(s: &str) -> (String, fxvad::DriverVersion) {
    let (date, version) = s.split_once(',').expect("driver_ver is <date>,<version>");
    let parts: Vec<&str> = date.split('/').collect();
    assert_eq!(parts.len(), 3, "driver_ver's date is MM/DD/YYYY: {date}");
    let iso = format!("{}-{}-{}", parts[2], parts[0], parts[1]);
    let version = fxvad::DriverVersion::parse(version).expect("driver_ver's version parses");
    (iso, version)
}

/// The value grammar `fetch-fxvad.ps1`'s `ConvertFrom-ManifestValue` accepts, after the `=`.
fn in_subset(value: &str) -> bool {
    let rest = if let Some(body) = value.strip_prefix('"') {
        match body.find('"') {
            Some(end) if !body[..end].contains('\\') => &body[end + 1..],
            _ => return false,
        }
    } else if let Some(body) = value.strip_prefix('\'') {
        match body.find('\'') {
            Some(end) => &body[end + 1..],
            None => return false,
        }
    } else {
        let end = value.find(char::is_whitespace).unwrap_or(value.len());
        let word = &value[..end];
        let number = word.strip_prefix('-').unwrap_or(word);
        let ok = word == "true"
            || word == "false"
            || (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
        if !ok {
            return false;
        }
        &value[end..]
    };
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

#[test]
fn the_manifest_keeps_to_the_part_of_toml_fetch_fxvad_reads() {
    for (n, line) in text("manifest.toml").lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let header =
            |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let ok = if let Some(rest) = t.strip_prefix("[[") {
            rest.split_once("]]").is_some_and(|(name, after)| {
                name == "file" && (after.trim().is_empty() || after.trim().starts_with('#'))
            })
        } else if let Some(rest) = t.strip_prefix('[') {
            rest.split_once(']').is_some_and(|(name, after)| {
                header(name) && (after.trim().is_empty() || after.trim().starts_with('#'))
            })
        } else if let Some((key, value)) = t.split_once('=') {
            header(key.trim()) && in_subset(value.trim())
        } else {
            false
        };
        assert!(ok, "manifest.toml:{}: outside the subset: {line}", n + 1);
    }
}

#[test]
fn every_field_is_present_and_well_formed() {
    let m = manifest();
    assert_eq!(integer(&m, "schema", "the manifest"), 1);
    let _ = bundle(&m);
    let package = table(&m, "package");
    let source = table(&m, "source");
    for (t, what) in [(package, "[package]"), (source, "[source]")] {
        assert!(string(t, "repository", what).starts_with("https://github.com/"));
        assert!(!string(t, "tag", what).is_empty());
        assert!(is_hex(string(t, "commit", what), 40), "{what} commit");
    }
    assert_eq!(
        string(package, "repository", "[package]"),
        "https://github.com/fxsound2/fxsound-app"
    );
    assert_eq!(
        string(source, "repository", "[source]"),
        "https://github.com/fxsound2/fxsound-driver"
    );
    let fork = string(source, "fork", "[source]");
    assert!(
        fork.is_empty() || fork.starts_with("https://github.com/"),
        "[source] fork is empty (OA1 not done) or a GitHub URL: {fork}"
    );
    let verify = table(&m, "verify");
    assert_eq!(
        string(verify, "signer", "[verify]"),
        "Microsoft Windows Hardware Compatibility Publisher"
    );
    assert!(["pa", "kp", "default"].contains(&string(verify, "signtool_policy", "[verify]")));

    let mut roles = Vec::new();
    let mut targets = BTreeSet::new();
    for f in files(&m) {
        let path = string(f, "path", "a [[file]]");
        let what = format!("[[file]] {path}");
        let role = string(f, "role", &what);
        let from = string(f, "from", &what);
        let install_as = string(f, "install_as", &what);
        assert!(install_as.starts_with("drivers/fxvad/") && !install_as.contains(".."));
        assert!(targets.insert(install_as), "{install_as} twice");
        assert!(integer(f, "size", &what) > 0, "{what} size");
        assert!(is_hex(string(f, "git_blob", &what), 40), "{what} git_blob");
        let sha = string(f, "sha256", &what);
        assert!(sha.is_empty() || is_hex(sha, 64), "{what} sha256");
        match role {
            "inf" | "sys" | "cat" => {
                assert_eq!(from, "package", "{what}");
                assert_eq!(string(f, "arch", &what), "x64", "{what}: x64 only in 1.1");
                assert!(path.starts_with("Installer/Drivers/Version14/win10/x64/"));
                assert_eq!(
                    install_as,
                    format!("drivers/fxvad/x64/{}", path.rsplit('/').next().unwrap())
                );
            }
            "licence" => {
                assert_eq!(from, "source", "{what}");
                assert!(!f.contains_key("arch"), "{what}: a licence has no arch");
                assert!(
                    is_hex(sha, 64),
                    "{what}: a licence is pinned from the start"
                );
            }
            other => panic!("{what}: unknown role {other}"),
        }
        roles.push((role, path));
    }
    let names: BTreeSet<&str> = roles
        .iter()
        .map(|(_, p)| p.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(
        names,
        BTreeSet::from([
            "LICENSE",
            "fxvad.inf",
            "fxvad.sys",
            "fxvadntamd64.cat",
            "license.rtf"
        ]),
        "exactly the three x64 files and the two licences (design §2.1; no fxdevcon, no DFX)"
    );
}

#[test]
fn the_bundled_driver_and_its_source_are_crossfx_cores() {
    let m = manifest();
    let source = table(&m, "source");
    assert_eq!(string(source, "tag", "[source]"), fxvad::SOURCE_TAG);
    assert_eq!(string(source, "commit", "[source]"), fxvad::SOURCE_COMMIT);
    assert_eq!(
        string(source, "archive", "[source]"),
        format!("fxsound-driver-{}-source.zip", fxvad::SOURCE_TAG),
        "fetch-fxvad.ps1 -SourceZip and T-R8 derive the top folder from this name"
    );

    let infs: Vec<&Table> = files(&m)
        .into_iter()
        .filter(|f| f.get("role").and_then(Value::as_str) == Some("inf"))
        .collect();
    let arches: BTreeSet<&str> = infs.iter().map(|f| string(f, "arch", "the INF")).collect();
    let bundled: BTreeSet<&str> = fxvad::BUNDLED.iter().map(|b| b.arch).collect();
    assert_eq!(
        arches, bundled,
        "fxvad::BUNDLED and the manifest's INFs name the same arches"
    );
    for inf in infs {
        let arch = string(inf, "arch", "the INF");
        let b = fxvad::bundled_for(arch).expect("bundled");
        let (date, version) = driver_ver(string(inf, "driver_ver", "the INF"));
        assert_eq!(date, b.date, "fxvad::BUNDLED's date for {arch}");
        assert_eq!(version, b.version, "fxvad::BUNDLED's version for {arch}");

        // The INF's facts step 5 checks are crossfx_core::fxvad's ids.
        let id = |key: &str| {
            let value = string(inf, key, "the INF");
            fxvad::DEVICE_IDS
                .iter()
                .find(|(i, _)| i.eq_ignore_ascii_case(value))
                .map(|(_, kind)| *kind)
        };
        assert_eq!(id("hardware_id"), Some(DriverKind::Fxvad));
        assert_eq!(id("compatible_id"), Some(DriverKind::Fxvad));
        assert!(
            string(inf, "hardware_id", "the INF").eq_ignore_ascii_case(fxvad::HARDWARE_ID),
            "the INF's model matches the hardware id the helper writes"
        );
        assert_eq!(string(inf, "provider", "the INF"), "FxSound");
        assert_eq!(string(inf, "models", "the INF"), "NTamd64");
        assert_eq!(string(inf, "catalog", "the INF"), "fxvadntamd64.cat");
    }
}

#[test]
fn the_inf_pins_its_stored_form_and_its_placed_crlf_form() {
    let m = manifest();
    for f in files(&m) {
        let path = string(f, "path", "a [[file]]");
        let role = string(f, "role", path);
        if role != "inf" {
            for key in ["placed_eol", "placed_size", "placed_sha256"] {
                assert!(
                    !f.contains_key(key),
                    "{path}: only the INF is placed differently ({key})"
                );
            }
            continue;
        }
        assert_eq!(string(f, "placed_eol", path), "crlf", "D27");
        let size = integer(f, "size", path);
        let placed = integer(f, "placed_size", path);
        // Every LF becomes CR LF: the placed form is longer by the number of lines, at most double.
        assert!(
            placed > size && placed <= 2 * size,
            "{path}: placed_size {placed}, size {size}"
        );
        let placed_sha = string(f, "placed_sha256", path);
        assert!(
            is_hex(placed_sha, 64),
            "{path}: placed_sha256 is pinned (design §2.1a)"
        );
        assert_ne!(
            placed_sha,
            string(f, "sha256", path),
            "{path}: the two forms differ"
        );
    }
    // The values the design measured offline on 2026-11-30 (§2.1a): 164 lines.
    let inf = files(&m)
        .into_iter()
        .find(|f| f.get("role").and_then(Value::as_str) == Some("inf"))
        .unwrap();
    assert_eq!(integer(inf, "size", "the INF"), 5170);
    assert_eq!(integer(inf, "placed_size", "the INF"), 5170 + 164);
    assert_eq!(
        string(inf, "sha256", "the INF"),
        "b7049bfce3bd60ede027518785d3087c48f546e0ff082af634eb9d819c81d273"
    );
    assert_eq!(
        string(inf, "placed_sha256", "the INF"),
        "ba175cfddd91b87bdda3f1df2a70249e1742e846b843381eb0438b70f91a110a"
    );
}

/// The pins `release-gate.toml` must name (§7.4): a pin bump invalidates the gate.
struct Pins {
    package_commit: String,
    sys_git_blob: String,
    source_commit: String,
}

fn pins(m: &Table) -> Pins {
    let sys = files(m)
        .into_iter()
        .find(|f| f.get("role").and_then(Value::as_str) == Some("sys"))
        .expect("a sys file");
    Pins {
        package_commit: string(table(m, "package"), "commit", "[package]").to_owned(),
        sys_git_blob: string(sys, "git_blob", "the sys").to_owned(),
        source_commit: string(table(m, "source"), "commit", "[source]").to_owned(),
    }
}

const GATE_ROWS: [&str; 7] = ["T-M1", "T-M2", "T-M3", "T-M4", "T-M5", "T-M6", "T-M14"];
const ROLES: [&str; 3] = ["console", "multimedia", "communications"];

/// What §7.4's rule refuses in `gate` for `pins`; empty when the record lets `bundle = true` stand.
/// The rows with `gate = false` (T-M7–T-M12, T-M8a) are not gate rows and are ignored here: T-R8
/// reads T-M8a at release time.
fn gate_refusals(gate: &Table, pins: &Pins) -> Vec<String> {
    let mut no = Vec::new();
    if gate.get("schema").and_then(Value::as_integer) != Some(1) {
        no.push("schema is not 1".to_owned());
    }
    for (key, want) in [
        ("package_commit", &pins.package_commit),
        ("sys_git_blob", &pins.sys_git_blob),
        ("source_commit", &pins.source_commit),
    ] {
        if gate.get(key).and_then(Value::as_str) != Some(want.as_str()) {
            no.push(format!("{key} is not the manifest's {want}"));
        }
    }
    let Some(checks) = gate.get("check").and_then(Value::as_array) else {
        no.push("no [[check]] rows".to_owned());
        return no;
    };
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for c in checks {
        let Some(c) = c.as_table() else {
            no.push("a [[check]] is not a table".to_owned());
            continue;
        };
        let Some(id) = c.get("id").and_then(Value::as_str) else {
            no.push("a [[check]] without an id".to_owned());
            continue;
        };
        if !seen.insert(id.to_owned()) {
            no.push(format!("{id} twice"));
        }
        match c.get("gate") {
            None => {}
            Some(Value::Boolean(false)) => continue,
            Some(other) => {
                no.push(format!(
                    "{id}: gate = {other} (only gate = false is written)"
                ));
                continue;
            }
        }
        if !GATE_ROWS.contains(&id) {
            no.push(format!(
                "{id} is no gate row; a planned check carries gate = false"
            ));
            continue;
        }
        rows.push((id, c));
    }
    let result = |c: &Table| {
        c.get("result")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let flag = |c: &Table, key: &str| c.get(key).and_then(Value::as_bool) == Some(true);
    let reason = |c: &Table| {
        c.get("reason")
            .and_then(Value::as_str)
            .is_some_and(|r| !r.trim().is_empty())
    };
    let row = |id: &str| rows.iter().find(|(i, _)| *i == id).map(|(_, c)| *c);
    let both_installers = |c: &Table| {
        let set: BTreeSet<&str> = c
            .get("installer")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        set == BTreeSet::from(["msi", "setup"])
    };
    for id in ["T-M1", "T-M4", "T-M5", "T-M6"] {
        match row(id) {
            None => no.push(format!("{id} missing")),
            Some(c) if result(c) != "passed" => no.push(format!("{id} is not passed")),
            Some(c) if (id == "T-M1" || id == "T-M6") && !both_installers(c) => {
                no.push(format!("{id} is not passed for both installers"));
            }
            Some(_) => {}
        }
    }
    if let Some(c) = row("T-M1") {
        for key in [
            "defaults_restored_setup",
            "defaults_restored_msi",
            "msi_session0_matches_user",
        ] {
            if !flag(c, key) {
                no.push(format!("T-M1: {key} is not true"));
            }
        }
        for key in [
            "defaults_moved_msi_interactive",
            "defaults_moved_msi_addlocal",
        ] {
            match c.get(key).and_then(Value::as_array) {
                None => no.push(format!("T-M1: no {key} list")),
                Some(list) => {
                    if !list
                        .iter()
                        .all(|r| r.as_str().is_some_and(|r| ROLES.contains(&r)))
                    {
                        no.push(format!("T-M1: {key} names something other than a role"));
                    }
                }
            }
        }
        if c.get("msi_session0_diverged_in")
            .and_then(Value::as_array)
            .is_none_or(|a| !a.is_empty())
        {
            no.push("T-M1: msi_session0_diverged_in is not an empty list".to_owned());
        }
    }
    // T-M2 and T-M3 have no procedure any more (the owner's decisions of 2026-11-29): only the
    // owner's record of not performing them.
    for id in ["T-M2", "T-M3"] {
        match row(id) {
            None => no.push(format!("{id} missing")),
            Some(c) => {
                if result(c) != "not_performed"
                    || c.get("decided_by").and_then(Value::as_str) != Some("owner")
                    || c.get("decision_date").and_then(Value::as_str) != Some("2026-11-29")
                    || !reason(c)
                {
                    no.push(format!(
                        "{id} is not the owner's not_performed record of 2026-11-29"
                    ));
                }
                if c.contains_key("finding_step") || c.contains_key("finding") {
                    no.push(format!("{id}: the withdrawn fallback form (finding_step)"));
                }
            }
        }
    }
    match row("T-M14") {
        None => no.push("T-M14 missing".to_owned()),
        Some(c) => match result(c).as_str() {
            "passed" => {}
            "not_performed"
                if c.get("decided_by").and_then(Value::as_str) == Some("owner")
                    && reason(c)
                    && c.get("decision_date")
                        .and_then(Value::as_str)
                        .is_none_or(|d| d == "2026-11-17") => {}
            _ => no.push("T-M14 is neither passed nor the owner's not_performed record".to_owned()),
        },
    }
    for (id, c) in &rows {
        let r = result(c);
        if !["passed", "failed", "not_performed"].contains(&r.as_str()) {
            no.push(format!("{id}: result '{r}'"));
        }
        if r == "not_performed" && !["T-M2", "T-M3", "T-M14"].contains(id) {
            no.push(format!("{id} is not_performed"));
        }
    }
    no
}

#[test]
fn bundle_true_stands_only_beside_a_passed_release_gate() {
    let m = manifest();
    let gate_path = fxvad_dir().join("release-gate.toml");
    if !bundle(&m) {
        // The driver-free installers need no gate record. One that exists before the owner's
        // checks (a template, the owner's not_performed records) still names these pins, so that
        // a pin bump cannot leave a stale record behind (design §2.10, §7.4).
        if let Ok(text) = std::fs::read_to_string(&gate_path) {
            let gate: Table =
                toml::from_str(&text.replace("\r\n", "\n")).expect("release-gate.toml is TOML");
            let p = pins(&m);
            for (key, want) in [
                ("package_commit", &p.package_commit),
                ("sys_git_blob", &p.sys_git_blob),
                ("source_commit", &p.source_commit),
            ] {
                assert_eq!(
                    gate.get(key).and_then(Value::as_str),
                    Some(want.as_str()),
                    "release-gate.toml's {key} is not the manifest's"
                );
            }
        }
        return;
    }
    let source = table(&m, "source");
    assert!(
        !string(source, "fork", "[source]").is_empty(),
        "bundle = true needs the owner's fork (OA1)"
    );
    for f in files(&m) {
        let path = string(f, "path", "a [[file]]");
        assert!(
            is_hex(string(f, "sha256", path), 64),
            "bundle = true: {path} has no SHA-256 (OA2)"
        );
    }
    let gate: Table = toml::from_str(
        &std::fs::read_to_string(&gate_path)
            .unwrap_or_else(|e| panic!("bundle = true without {}: {e}", gate_path.display()))
            .replace("\r\n", "\n"),
    )
    .expect("release-gate.toml is TOML");
    let refusals = gate_refusals(&gate, &pins(&m));
    assert!(
        refusals.is_empty(),
        "bundle = true, but release-gate.toml: {refusals:#?}"
    );
}

/// §7.4's template, filled in as the owner's PC would pass it.
fn passed_gate(p: &Pins) -> Table {
    let text = format!(
        r#"
schema = 1
package_commit = "{}"
sys_git_blob   = "{}"
source_commit  = "{}"

[[check]]
id = "T-M1"
installer = ["setup", "msi"]
result = "passed"
date = "2026-12-08"
machine = "owner's PC: Windows 11 Home x64, build 26300"
apo_step = false
defaults_moved_setup = ["console", "multimedia", "communications"]
defaults_restored_setup = true
defaults_moved_msi_interactive = ["console", "multimedia", "communications"]
defaults_moved_msi_addlocal = ["console", "multimedia", "communications"]
defaults_restored_msi = true
msi_session0_matches_user = true
msi_session0_diverged_in = []

[[check]]
id = "T-M2"
result = "not_performed"
decided_by = "owner"
decision_date = "2026-11-29"
reason = "fxsound-app#701; the owner decided not to check Secure Boot on this PC."

[[check]]
id = "T-M3"
result = "not_performed"
decided_by = "owner"
decision_date = "2026-11-29"
reason = "fxsound-driver#10; the owner decided not to check it on this PC."

[[check]]
id = "T-M4"
result = "passed"

[[check]]
id = "T-M5"
result = "passed"

[[check]]
id = "T-M6"
installer = ["msi", "setup"]
result = "passed"

[[check]]
id = "T-M7"
gate = false
result = "failed"

[[check]]
id = "T-M8a"
gate = false
release_required = true
result = "failed"

[[check]]
id = "T-M14"
result = "not_performed"
decided_by = "owner"
decision_date = "2026-11-17"
reason = "No Windows 10 PC; the owner decided that the driver ships on Windows 10 without a manual check."
"#,
        p.package_commit, p.sys_git_blob, p.source_commit
    );
    toml::from_str(&text).expect("the fixture gate is TOML")
}

fn check_mut<'a>(gate: &'a mut Table, id: &str) -> &'a mut Table {
    gate.get_mut("check")
        .and_then(Value::as_array_mut)
        .unwrap()
        .iter_mut()
        .map(|v| v.as_table_mut().unwrap())
        .find(|c| c.get("id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("no {id} in the fixture"))
}

fn refused_with(edit: impl FnOnce(&mut Table), needle: &str) {
    let p = pins(&manifest());
    let mut gate = passed_gate(&p);
    edit(&mut gate);
    let refusals = gate_refusals(&gate, &p);
    assert!(
        refusals.iter().any(|r| r.contains(needle)),
        "expected a refusal naming '{needle}', got {refusals:#?}"
    );
}

#[test]
fn the_gate_rule_accepts_the_owners_passed_record() {
    let p = pins(&manifest());
    let refusals = gate_refusals(&passed_gate(&p), &p);
    assert!(refusals.is_empty(), "{refusals:#?}");
    // T-M14 passed (a Windows 10 PC after all) is as good as the owner's record.
    let mut gate = passed_gate(&p);
    let c = check_mut(&mut gate, "T-M14");
    c.insert("result".into(), "passed".into());
    c.remove("decided_by");
    assert!(gate_refusals(&gate, &p).is_empty());
}

#[test]
fn the_gate_rule_refuses_other_pins() {
    refused_with(
        |g| {
            g.insert("sys_git_blob".into(), "0".repeat(40).into());
        },
        "sys_git_blob",
    );
    refused_with(
        |g| {
            g.insert("package_commit".into(), "1".repeat(40).into());
        },
        "package_commit",
    );
    refused_with(
        |g| {
            g.remove("source_commit");
        },
        "source_commit",
    );
}

#[test]
fn the_gate_rule_needs_t_m1_and_t_m4_to_t_m6_passed_and_both_installers() {
    for id in ["T-M1", "T-M4", "T-M5", "T-M6"] {
        refused_with(
            |g| {
                check_mut(g, id).insert("result".into(), "failed".into());
            },
            &format!("{id} is not passed"),
        );
    }
    for id in ["T-M1", "T-M6"] {
        refused_with(
            |g| {
                check_mut(g, id).insert("installer".into(), Value::Array(vec!["setup".into()]));
            },
            &format!("{id} is not passed for both installers"),
        );
    }
    refused_with(
        |g| {
            let checks = g.get_mut("check").and_then(Value::as_array_mut).unwrap();
            checks.retain(|c| c.get("id").and_then(Value::as_str) != Some("T-M5"));
        },
        "T-M5 missing",
    );
    refused_with(
        |g| {
            check_mut(g, "T-M4").insert("result".into(), "not_performed".into());
        },
        "T-M4 is not_performed",
    );
}

#[test]
fn the_gate_rule_needs_t_m1s_defaults_fields() {
    for key in [
        "defaults_restored_setup",
        "defaults_restored_msi",
        "msi_session0_matches_user",
    ] {
        refused_with(
            |g| {
                check_mut(g, "T-M1").insert(key.into(), false.into());
            },
            key,
        );
        refused_with(
            |g| {
                check_mut(g, "T-M1").remove(key);
            },
            key,
        );
    }
    for key in [
        "defaults_moved_msi_interactive",
        "defaults_moved_msi_addlocal",
    ] {
        refused_with(
            |g| {
                check_mut(g, "T-M1").remove(key);
            },
            key,
        );
    }
    refused_with(
        |g| {
            check_mut(g, "T-M1").insert(
                "msi_session0_diverged_in".into(),
                Value::Array(vec!["addlocal".into()]),
            );
        },
        "msi_session0_diverged_in",
    );
}

#[test]
fn the_gate_rule_takes_t_m2_and_t_m3_only_as_the_owners_records() {
    for id in ["T-M2", "T-M3"] {
        for (key, value) in [
            ("result", Value::from("passed")),
            ("result", Value::from("failed")),
            ("decided_by", Value::from("agent")),
            ("decision_date", Value::from("2026-11-30")),
            ("reason", Value::from("  ")),
        ] {
            refused_with(
                |g| {
                    check_mut(g, id).insert(key.into(), value);
                },
                &format!("{id} is not the owner's not_performed record"),
            );
        }
        for key in ["decided_by", "decision_date", "reason"] {
            refused_with(
                |g| {
                    check_mut(g, id).remove(key);
                },
                &format!("{id} is not the owner's not_performed record"),
            );
        }
    }
    // ДР-2 (а)'s fallback form for T-M2 is withdrawn with the switch (OD24, §15).
    refused_with(
        |g| {
            check_mut(g, "T-M2").insert("finding_step".into(), "A0".into());
        },
        "finding_step",
    );
}

#[test]
fn the_gate_rule_takes_t_m14_passed_or_as_the_owners_record() {
    refused_with(
        |g| {
            check_mut(g, "T-M14").insert("result".into(), "failed".into());
        },
        "T-M14",
    );
    refused_with(
        |g| {
            check_mut(g, "T-M14").remove("reason");
        },
        "T-M14",
    );
    refused_with(
        |g| {
            check_mut(g, "T-M14").insert("decided_by".into(), "agent".into());
        },
        "T-M14",
    );
}

#[test]
fn the_gate_rule_ignores_the_planned_rows_and_refuses_unknown_gate_rows() {
    // T-M7 and T-M8a are failed in the fixture and the record still passes (gate = false).
    let p = pins(&manifest());
    assert!(gate_refusals(&passed_gate(&p), &p).is_empty());
    refused_with(
        |g| {
            check_mut(g, "T-M7").remove("gate");
        },
        "T-M7 is no gate row",
    );
    refused_with(
        |g| {
            check_mut(g, "T-M7").insert("gate".into(), true.into());
        },
        "T-M7: gate = true",
    );
    refused_with(
        |g| {
            let checks = g.get_mut("check").and_then(Value::as_array_mut).unwrap();
            let copy = checks[0].clone();
            checks.push(copy);
        },
        "T-M1 twice",
    );
}

#[test]
fn notice_txt_agrees_with_the_manifest() {
    let m = manifest();
    let notice = text("NOTICE.txt");
    let package = table(&m, "package");
    let source = table(&m, "source");
    let package_commit = string(package, "commit", "[package]");
    let tag = string(source, "tag", "[source]");
    let commit = string(source, "commit", "[source]");
    let inf = files(&m)
        .into_iter()
        .find(|f| f.get("role").and_then(Value::as_str) == Some("inf"))
        .unwrap();
    let (_, version) = driver_ver(string(inf, "driver_ver", "the INF"));
    let date = string(inf, "driver_ver", "the INF")
        .split(',')
        .next()
        .unwrap();
    let release = string(package, "tag", "[package]").trim_start_matches('v');
    let expected = [
        format!(
            "https://github.com/fxsound2/fxsound-app/tree/{package_commit}/Installer/Drivers/Version14/win10/x64"
        ),
        format!("(FxSound {release})"),
        format!("DriverVer {date}, {version}"),
        format!("https://github.com/fxsound2/fxsound-driver/tree/{tag}"),
        format!("(fxsound-driver {tag}, commit {commit})."),
        string(source, "archive", "[source]").to_owned(),
        // Both copyright lines (rev 2 §2.6, T-R4).
        "fxvad: Copyright (C) 2021 FxSound LLC.".to_owned(),
        "Portions Copyright (c) 1997-2000 Microsoft Corporation, all rights reserved".to_owned(),
    ];
    let flat = notice.split_whitespace().collect::<Vec<_>>().join(" ");
    for e in expected {
        assert!(flat.contains(&e), "NOTICE.txt lacks {e:?}");
    }
    // §12.2: the binary predates the tag and is no build of it.
    for sentence in [
        "The binary in this package was built by FxSound LLC in 2021 and predates that tag; it is \
         not a build of the tag, and the tag is the source as FxSound LLC published it.",
        // §2.6, D27: why the placed INF differs from the repository's blob.
        "fxvad.inf has the Windows (CRLF) line endings that its signature covers, which the \
         fxsound-app repository stores as LF.",
        // §2.6, OD1: the redistribution paragraph and both links.
        "https://github.com/fxsound2/fxsound-app/issues/668 (now \
         https://github.com/fxsound2/fxsound-app/discussions/683).",
        "In https://github.com/fxsound2/fxsound-driver/issues/10 FxSound LLC said that it is fine \
         with CrossFX redistributing the driver on the same licensing terms and acknowledgement \
         requirements.",
        "CrossFX is not affiliated with FxSound LLC.",
        "(setup program: /MERGETASKS=\"fxvad\"; .msi: ADDLOCAL=ALL)",
    ] {
        assert!(flat.contains(sentence), "NOTICE.txt lacks {sentence:?}");
    }
    // The fork: a placeholder until OA1, then the manifest's URL and no placeholder.
    let fork = string(source, "fork", "[source]");
    if fork.is_empty() {
        assert!(
            notice.contains("<fork URL>"),
            "NOTICE.txt keeps the <fork URL> placeholder"
        );
    } else {
        assert!(notice.contains(fork) && !notice.contains("<fork URL>"));
    }
    assert!(
        !notice.replace("<fork URL>", "").contains('<'),
        "a placeholder other than <fork URL> in NOTICE.txt"
    );
    for banned in [
        "Official Driver",
        "official driver",
        "built from",
        "compiled from",
        "the exact source",
    ] {
        assert!(
            !notice.contains(banned),
            "NOTICE.txt says {banned:?} (design §12, T-R6)"
        );
    }
    for (n, line) in notice.lines().enumerate() {
        assert!(
            line.chars().count() <= 100 || line.trim_start().starts_with("from https://"),
            "NOTICE.txt:{} is longer than 100 columns",
            n + 1
        );
    }
}
