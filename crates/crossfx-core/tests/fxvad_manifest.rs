//! T-U1 (driver design rev 3 §7.1, §2.3, §7.4; rev 2 §2.3, §6.1): the driver package's manifest,
//! `packaging/windows/fxvad/manifest.toml`, against [`crossfx_core::fxvad`], against
//! `NOTICE.txt` beside it, and against the release gate's rule.
//!
//! The manifest is the one source of truth for the driver's bytes, and `crossfx_core::fxvad` is
//! the one place of the constants the app, the self-test and the helper share (wave 1). This test
//! is what ties the two together: the bundled version and date, the source tag and commit, the
//! INF's ids. It also holds the manifest to the part of TOML `fetch-fxvad.ps1` can read without a
//! TOML library, and holds `bundle = true` to a `release-gate.toml` that passes §7.4's rule for
//! these very pins (the rule is `support/release_gate.rs`'s, tested on fixtures in
//! `release_gate.rs`; T-R8 repeats it at release time, package W4).
//!
//! Pure: it reads three files of the tree and nothing of the machine, on every system.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crossfx_core::fxvad::{self, DriverKind};
use toml::{Table, Value};

#[path = "support/release_gate.rs"]
mod release_gate;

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

/// `bundle = true` only beside a `release-gate.toml` that passes §7.4's rule for these very pins,
/// with the owner's fork and every SHA-256 (§2.3, §7.4; the rule is `support/release_gate.rs`'s,
/// tested in `release_gate.rs`). With `bundle = false` the record, which exists from the start
/// with the owner's decisions and the rows still pending, keeps its form and names these pins, so
/// that a pin bump cannot leave a stale record behind (§2.10, §7.4).
#[test]
fn bundle_true_stands_only_beside_a_passed_release_gate() {
    let facts = release_gate::manifest_facts(&manifest());
    let record = release_gate::repository_record();
    if !facts.bundle {
        if let Some(record) = record {
            let record = record.unwrap_or_else(|e| panic!("{e}"));
            let refusals = release_gate::form_refusals(&record, &facts.pins);
            assert!(refusals.is_empty(), "release-gate.toml: {refusals:#?}");
        }
        return;
    }
    let record = record
        .expect("bundle = true without packaging/windows/fxvad/release-gate.toml")
        .unwrap_or_else(|e| panic!("{e}"));
    // The record's half of T-R8 without T-M8a: §7.4 makes T-M8a a release-level check, not a
    // condition of the bundle = true commit.
    let refusals = release_gate::release_refusals(&record, &facts, false);
    assert!(
        refusals.is_empty(),
        "bundle = true, but release-gate.toml or the manifest: {refusals:#?}"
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
