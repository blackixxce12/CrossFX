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

/// The setup program's driver page names the source by the manifest's tag and the first eight
/// digits of its commit (design §12.4; `crossfx.iss`'s `FxvadSourceTag`, `FxvadSourceCommit`), so a
/// pin bump that misses the setup fails here.
#[test]
fn the_setup_programs_driver_page_names_the_manifests_source() {
    let m = manifest();
    let source = table(&m, "source");
    let path = fxvad_dir().join("../crossfx.iss");
    let iss = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n");
    let tag = string(source, "tag", "[source]");
    let commit = string(source, "commit", "[source]");
    for line in [
        format!("#define FxvadSourceTag \"{tag}\""),
        format!("#define FxvadSourceCommit \"{}\"", &commit[..8]),
    ] {
        assert!(
            iss.lines().any(|l| l.trim() == line),
            "crossfx.iss lacks {line:?}"
        );
    }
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
            for key in [
                "placed_eol",
                "placed_size",
                "placed_sha256",
                "placed_git_blob",
            ] {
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
        // T-R1 refuses the placed form in the tree by its blob id too (pa3).
        let placed_blob = string(f, "placed_git_blob", path);
        assert!(is_hex(placed_blob, 40), "{path}: placed_git_blob is pinned");
        assert_ne!(
            placed_blob,
            string(f, "git_blob", path),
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
    // `git hash-object --no-filters` of those CRLF bytes (computed on 2026-11-30 from the design's
    // local clone, its SHA-256 and size checked against the two lines above; design §2.1a
    // abbreviates it as 11819699…).
    assert_eq!(
        string(inf, "placed_git_blob", "the INF"),
        "1181969998c1fe1375e930d494b88c13e4f2fd8b"
    );
}

/// 1.1.0's pin: the placed INF of FxSound LLC's 14.1.0.0 package (§2.1a).
const FIRST_BUNDLED_INF: &str = "ba175cfddd91b87bdda3f1df2a70249e1742e846b843381eb0438b70f91a110a";

/// `pin-history.toml` (fix round 1 of wave 2, pc8): R3 recognises a package an earlier CrossFX
/// added only if that release's pin is the current one or listed there. So a pin bump must move
/// the pin it replaces into the history, both hashes complete, and never drop an entry: from
/// 1.1.0 on, 14.1.0.0's placed INF is the manifest's or the history's.
#[test]
fn a_pin_bump_keeps_every_earlier_pin_in_the_history() {
    let history: Table =
        toml::from_str(&text("pin-history.toml")).expect("pin-history.toml is TOML");
    assert_eq!(integer(&history, "schema", "pin-history.toml"), 1);
    for key in history.keys() {
        assert!(
            key == "schema" || key == "pin",
            "pin-history.toml: unknown key {key}"
        );
    }
    let pins: Vec<&Table> = history
        .get("pin")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|v| v.as_table().expect("a [[pin]] table"))
                .collect()
        })
        .unwrap_or_default();
    let m = manifest();
    let current_inf = files(&m)
        .into_iter()
        .find(|f| f.get("role").and_then(Value::as_str) == Some("inf"))
        .map(|f| string(f, "placed_sha256", "the INF").to_owned())
        .expect("the INF");
    let mut seen = BTreeSet::new();
    for p in &pins {
        let what = "a [[pin]] of pin-history.toml";
        assert!(
            ["x64", "arm64"].contains(&string(p, "arch", what)),
            "{what}: arch"
        );
        assert!(
            fxvad::DriverVersion::parse(string(p, "version", what)).is_some(),
            "{what}: version"
        );
        let inf = string(p, "inf_sha256", what);
        assert!(is_hex(inf, 64), "{what}: inf_sha256 is complete");
        assert!(
            is_hex(string(p, "cat_sha256", what), 64),
            "{what}: cat_sha256 is complete"
        );
        assert_ne!(
            inf, current_inf,
            "{what}: the current pin is the manifest's, not history"
        );
        assert!(seen.insert(inf.to_owned()), "{what}: {inf} twice");
    }
    assert!(
        current_inf == FIRST_BUNDLED_INF || seen.contains(FIRST_BUNDLED_INF),
        "the manifest's INF is no longer 1.1.0's pin: move that pin (with its catalog's SHA-256) \
         into pin-history.toml in the same commit, so that R3 still removes the packages 1.1.0 \
         added"
    );
    // The text keeps to fetch-fxvad.ps1's subset too, as the manifest does.
    for (n, line) in text("pin-history.toml").lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t == "[[pin]]" {
            continue;
        }
        let ok = t.split_once('=').is_some_and(|(key, value)| {
            key.trim()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && in_subset(value.trim())
        });
        assert!(ok, "pin-history.toml:{}: outside the subset: {line}", n + 1);
    }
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

// ---- T-R4's release half and T-R6 (design §7.3, §12; package W4) ----

/// A file of the repository, LF line ends, or `None` where it does not exist (yet: the README's
/// driver section and `NOTICE` are W8's).
fn repo_text(relative: &str) -> Option<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    std::fs::read_to_string(path)
        .ok()
        .map(|t| t.replace("\r\n", "\n"))
}

/// The texts that name the driver's source to users (§12.3, §12.4, §6.2): `NOTICE.txt` is held by
/// `notice_txt_agrees_with_the_manifest` above.
const SOURCE_TEXTS: [&str; 4] = [
    "README.md",
    "NOTICE",
    "packaging/windows/README.txt",
    "CHANGELOG.md",
];

/// T-R6: no paragraph that names the driver's source tag or commit calls it what the 2021 binary
/// was built or compiled from, or its exact source (§12.1: it predates the tag).
#[test]
fn no_text_calls_the_tag_the_binarys_source() {
    let m = manifest();
    let source = table(&m, "source");
    let tag = string(source, "tag", "[source]");
    let commit = string(source, "commit", "[source]");
    let mut texts: Vec<(String, String)> = SOURCE_TEXTS
        .iter()
        .filter_map(|name| repo_text(name).map(|t| ((*name).to_owned(), t)))
        .collect();
    texts.push(("NOTICE.txt".to_owned(), text("NOTICE.txt")));
    for (name, text) in &texts {
        for paragraph in text.split("\n\n") {
            let names_it = paragraph.contains(tag)
                || paragraph.contains(&commit[..8])
                || paragraph.contains("fxsound-driver");
            if !names_it {
                continue;
            }
            let flat = paragraph
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            for banned in ["built from", "compiled from", "the exact source"] {
                assert!(
                    !flat.contains(banned),
                    "{name}: a paragraph naming {tag} says {banned:?} (design §12, T-R6): {paragraph}"
                );
            }
        }
    }
}

/// The HTML tags a README may use; any other angle-bracketed word outside code is a placeholder.
const HTML_TAGS: [&str; 26] = [
    "a", "b", "br", "code", "details", "div", "em", "hr", "i", "img", "kbd", "li", "ol", "p",
    "picture", "pre", "small", "span", "strong", "sub", "summary", "sup", "table", "td", "tr",
    "ul",
];

/// The placeholders a text still holds (`<fork URL>`, `<date>`, `<TODO>`): angle-bracketed words
/// outside fenced blocks and code spans that are no HTML tag. A Markdown autolink or an e-mail
/// address (`/`, `:`, `@` inside) is no placeholder.
fn placeholders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut visible = String::new();
        let mut code = false;
        for c in line.chars() {
            if c == '`' {
                code = !code;
            } else if !code {
                visible.push(c);
            }
        }
        let mut rest = visible.as_str();
        while let Some(start) = rest.find('<') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('>') else { break };
            let inner = &after[..end];
            let word = inner
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                && inner
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " _.-".contains(c));
            if word && !HTML_TAGS.contains(&inner.to_ascii_lowercase().as_str()) {
                found.push(format!("<{inner}>"));
            }
            rest = &after[end + 1..];
        }
    }
    found
}

#[test]
fn placeholders_are_found_outside_code_and_html() {
    let text = "a <fork URL> b `<id>` <br> <code>x</code> <TODO> <https://x.y/z> <a@b.c>\n\
                ```\n<inside a fence>\n```\n<p align=\"center\"> <date>";
    assert_eq!(placeholders(text), ["<fork URL>", "<TODO>", "<date>"]);
}

/// T-R4's release half: a release whose installers carry the driver (`bundle = true`) names its
/// source in the README, `NOTICE` and `README.txt` as §12 writes it — the tag's URL, the commit,
/// the predates clause, the attached archive and the fork — and carries what FxSound LLC's
/// conditions and rev 3 §2.6 ask of all three (fix round 1 of wave 3b, pc2): both copyright lines,
/// the redistribution consent (fxsound-driver#10, fxsound-app#668, now Discussion #683), the
/// sentence that CrossFX is not affiliated with FxSound LLC, and no placeholder left. The wording
/// is W8's. `release.yml`'s verify job runs it with `CROSSFX_RELEASE_GATE` set (as it runs
/// `release_gate.rs`'s entry) and requires its last line, which says what it did; without the
/// variable there is nothing to check and it says so.
#[test]
fn a_driver_release_names_the_drivers_source_honestly() {
    let m = manifest();
    if std::env::var_os("CROSSFX_RELEASE_GATE").is_none() {
        eprintln!("CROSSFX_RELEASE_GATE is not set: not a release run, nothing checked");
        return;
    }
    if !bundle(&m) {
        eprintln!(
            "T-R4 (release half): bundle = false, the release carries no driver: nothing to check"
        );
        return;
    }
    let source = table(&m, "source");
    let tag = string(source, "tag", "[source]");
    let commit = string(source, "commit", "[source]");
    let fork = string(source, "fork", "[source]");
    let archive = string(source, "archive", "[source]");
    assert!(!fork.is_empty(), "a driver release without the fork (OA1)");
    for name in ["README.md", "NOTICE", "packaging/windows/README.txt"] {
        let text = repo_text(name).unwrap_or_else(|| panic!("{name} is missing"));
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for needle in [
            format!("https://github.com/fxsound2/fxsound-driver/tree/{tag}"),
            commit[..8].to_owned(),
            "predates that tag".to_owned(),
            archive.to_owned(),
            fork.to_owned(),
            // Both copyright lines (rev 2 §2.6, §6.4 T-R4).
            "Copyright (C) 2021 FxSound LLC".to_owned(),
            "Portions Copyright (c) 1997-2000 Microsoft Corporation".to_owned(),
            // The redistribution consent (rev 3 §2.6, OD1; AGENTS.md §3.4).
            "https://github.com/fxsound2/fxsound-driver/issues/10".to_owned(),
            "https://github.com/fxsound2/fxsound-app/discussions/683".to_owned(),
            // F5, F6: the credit with no suggestion of affiliation.
            "not affiliated with FxSound LLC".to_owned(),
        ] {
            assert!(
                flat.contains(&needle),
                "{name} lacks {needle:?} (design §2.6, §12.3, §12.4, T-R4)"
            );
        }
        let left = placeholders(&text);
        assert!(
            left.is_empty(),
            "{name} keeps placeholders: {left:?} (T-R4)"
        );
    }
    eprintln!(
        "T-R4 (release half): README.md, NOTICE and packaging/windows/README.txt name the driver's \
         source, licences and consent as section 12 and section 2.6 write them"
    );
}
