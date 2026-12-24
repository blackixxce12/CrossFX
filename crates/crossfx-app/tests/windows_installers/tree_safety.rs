//! T-R7 (driver design rev 2 §6.4, rev 3 §1 rows F1 and O2, §7.3): the whole tree, every text file
//! but `target/`, `.git/`, `dist/`, `docs/spec/` (the original's own description) and the test
//! fixtures, held against four lists, case-insensitively and through the spellings code joins a
//! path with (Rust's `\\` and raw strings, `/`, Inno's `{localappdata}` and the like, WiX's
//! `[AppDataFolder]`, PowerShell's `$env:`):
//!
//! - **(a) the original FxSound's places** (O2): its folders in the application data and under
//!   Program Files and `%ProgramData%`, its keys under `Software` (HKCU and HKLM), its
//!   AppUserModelID, its Run value, its scheduled task `FxSound\Update`, `schtasks`, its
//!   power-request override (`REQUESTSOVERRIDE`), a path joined to `"fxsound"`, and a registry or
//!   file verb on a line that names FxSound;
//! - **(b) what the driver's code never does** (rev 2 §3.2.1): `INSTALLFLAG_FORCE`,
//!   `UpdateDriverForPlugAndPlayDevices`, `DiUninstallDriver`, `SUOI_FORCEDELETE`, `DIURFLAG_`,
//!   `SetupDiRemoveDevice`, FxSound's own installer tools (`fxdevcon`, `DfxSetupDrv`), its keys
//!   `Software\DFX`, and `MMDevices`;
//! - **(c) the driver's ids and service names** (`ROOT\FXVAD`, `*FXVAD`, `DFX12`, `DFX11_1`,
//!   `DFX11_0`), which only `crossfx-core::fxvad` defines;
//! - **(d) the helper's link flags** (T-B6 checks the built PE in CI).
//!
//! Every hit of (a)–(c) is a comment, a document, a test asserting that a path is **not** such a
//! place, or a fixture, and is listed below with its reason: a file, the list it hits and how many
//! lines. A Markdown document is one by its kind. A new hit — or one more line in a listed file —
//! fails this test until it is read and listed; no code path, script or installer may read, write
//! or delete such a place. One exception, since 1.1.1: the audio engine reads, and never writes,
//! Windows' `Role:N` values of an audio endpoint, to guess the user's device at a first start.

use std::fs;
use std::path::Path;

/// The directories never read, as paths from the repository's root with `/`.
const SKIPPED_DIRS: [&str; 7] = [
    ".git",
    "target",
    "apo/target",
    "dist",
    "docs/spec",
    "crates/crossfx-audio/tests/fixtures",
    "node_modules",
];

/// Which list a line hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// (a) a place of the original FxSound's.
    Place,
    /// (b) a call or a tool the driver's code never uses.
    Forbidden,
    /// (c) the driver's ids or service names outside `crossfx-core::fxvad`.
    HardwareId,
}

/// One line of the tree that hits a list.
#[derive(Debug, Clone)]
pub struct Hit {
    pub path: String,
    pub rule: Rule,
    pub line: usize,
    pub text: String,
}

/// A line as the lists read it: lower case, Rust's and C's doubled backslash single, `/` as `\`.
fn normalised(line: &str) -> String {
    line.to_lowercase().replace("\\\\", "\\").replace('/', "\\")
}

/// Whether `line` holds `base`, then at most `gap` characters, then `name`.
fn joined(line: &str, base: &str, gap: usize, name: &str) -> bool {
    let mut from = 0;
    while let Some(at) = line[from..].find(base) {
        let end = from + at + base.len();
        let rest = &line[end..];
        let window: String = rest.chars().take(gap + name.chars().count()).collect();
        if window.contains(name) {
            return true;
        }
        from = end;
    }
    false
}

/// (a): the original's places.
fn hits_place(line: &str) -> bool {
    const BASES: [&str; 17] = [
        "appdata",
        "localappdata",
        "userappdata",
        "commonappdata",
        "appdatafolder",
        "localappdatafolder",
        "programdata",
        "program files",
        "programfiles",
        "programfiles64folder",
        "{pf}",
        "{autopf}",
        "{commonpf}",
        "software",
        "appusermodelid",
        "currentversion\\run",
        "join(",
    ];
    if BASES.iter().any(|base| joined(line, base, 3, "fxsound")) {
        return true;
    }
    if [
        "fxsound\\update",
        "schtasks",
        "requestsoverride",
        "\\v fxsound",
        "-name fxsound",
        "-name 'fxsound",
        "-name \"fxsound",
        "runvalue 'fxsound'",
        "runvalue \"fxsound\"",
    ]
    .iter()
    .any(|needle| line.contains(needle))
    {
        return true;
    }
    const VERBS: [&str; 14] = [
        "regsetvalue",
        "regdeletevalue",
        "regdeletekey",
        "regcreatekey",
        "regopenkey",
        "new-itemproperty",
        "set-itemproperty",
        "remove-itemproperty",
        "remove-item",
        "new-item",
        "reg add",
        "reg delete",
        "reg.exe add",
        "reg.exe delete",
    ];
    VERBS.iter().any(|verb| {
        line.find(verb)
            .is_some_and(|at| line[at + verb.len()..].contains("fxsound"))
    })
}

/// (b): what the driver's code never uses.
fn hits_forbidden(line: &str) -> bool {
    [
        "installflag_force",
        "updatedriverforplugandplaydevices",
        "diuninstalldriver",
        "suoi_forcedelete",
        "diurflag_",
        "setupdiremovedevice",
        "fxdevcon",
        "dfxsetupdrv",
        "software\\dfx",
        "mmdevices",
    ]
    .iter()
    .any(|needle| line.contains(needle))
}

/// (c): the driver's ids and service names (`crossfx_core::fxvad::{HARDWARE_ID, DEVICE_IDS,
/// SERVICES}`): `ROOT\FXVAD`, `*FXVAD`, and the older DFX drivers' `DFX12`, `DFX11_1`, `DFX11_0`.
fn hits_hardware_id(line: &str) -> bool {
    ["root\\fxvad", "*fxvad", "dfx12", "dfx11_1", "dfx11_0"]
        .iter()
        .any(|id| line.contains(id))
}

/// Every text file of the tree, as (path from the root with `/`, text).
fn tree(root: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .unwrap_or_else(|error| panic!("{} could not be listed: {error}", dir.display()));
        for entry in entries {
            let entry = entry.expect("a directory entry");
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("under the root")
                .to_string_lossy()
                .replace('\\', "/");
            let kind = entry.file_type().expect("a file type");
            if kind.is_dir() {
                if !SKIPPED_DIRS.contains(&relative.as_str()) {
                    stack.push(path);
                }
            } else if kind.is_file() {
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                if bytes.contains(&0) {
                    continue;
                }
                if let Ok(text) = String::from_utf8(bytes) {
                    files.push((relative, text));
                }
            }
        }
    }
    files.sort();
    files
}

/// Every hit of (a)–(c) in the tree under `root`. (c) leaves out the one file that defines the
/// hardware id.
pub fn hits(root: &Path) -> Vec<Hit> {
    let mut found = Vec::new();
    for (path, text) in tree(root) {
        for (index, line) in text.lines().enumerate() {
            let line_n = normalised(line);
            let mut push = |rule| {
                found.push(Hit {
                    path: path.clone(),
                    rule,
                    line: index + 1,
                    text: line.trim().chars().take(160).collect(),
                });
            };
            if hits_place(&line_n) {
                push(Rule::Place);
            }
            if hits_forbidden(&line_n) {
                push(Rule::Forbidden);
            }
            if hits_hardware_id(&line_n) && path != "crates/crossfx-core/src/fxvad.rs" {
                push(Rule::HardwareId);
            }
        }
    }
    found
}

#[test]
fn the_lists_find_what_they_are_for() {
    for place in [
        r#"%APPDATA%\FxSound\FxSound.settings"#,
        r#"ExpandConstant('{localappdata}\FxSound')"#,
        r#"Path::new(&local).join("fxsound")"#,
        r#"HKCU\\Software\\FxSound\\Settings"#,
        r#"[LocalAppDataFolder]FxSound"#,
        r#"$env:LOCALAPPDATA\FxSound"#,
        r#"C:\Program Files\FxSound LLC\FxSound\FxSound.exe"#,
        r#"%ProgramData%\FxSound LLC"#,
        r#"schtasks /delete /tn "FxSound\Update""#,
        r#"Remove-ItemProperty -Path $runKey -Name FxSound"#,
        r#"RegDeleteValue(HKEY_CURRENT_USER, 'Software\...\Run', 'FxSound')"#,
    ] {
        assert!(hits_place(&normalised(place)), "{place}");
    }
    for clean in [
        "FxSound LLC's FxSound Audio Enhancer driver",
        r#"%LOCALAPPDATA%\CrossFX"#,
        "the original FxSound is installed",
        r#"HKLM\SOFTWARE\CrossFX\Fxvad"#,
    ] {
        assert!(!hits_place(&normalised(clean)), "{clean}");
    }
    assert!(hits_forbidden(&normalised(
        "SetupDiCallClassInstaller with DIURFLAG_NO_REMOVE_INF"
    )));
    assert!(hits_forbidden(&normalised(r#"HKLM\\Software\\DFX\\23"#)));
    assert!(hits_hardware_id(&normalised(r#"r"ROOT\FXVAD""#)));
    assert!(hits_hardware_id(&normalised("\"Root\\\\FXVAD\"")));
}

/// This file: it holds the lists themselves.
const SELF: &str = "crates/crossfx-app/tests/windows_installers/tree_safety.rs";

/// The reviewed hits: (file, list, how many lines, why each is allowed). A Markdown document is
/// allowed by its kind and is not listed.
const ALLOWED: &[(&str, Rule, usize, &str)] = &[
    (
        "apo/crossfx-apo-harness/src/lib.rs",
        Rule::Forbidden,
        1,
        "the COM/DSP harness's fake endpoint store and comment (tests only, never audiodg)",
    ),
    (
        "apo/crossfx-apo/src/watcher.rs",
        Rule::Forbidden,
        3,
        "the render APO watcher reads the endpoint's FxProperties User key through CAPX (read-only path, R4-D38)",
    ),
    (
        "crates/crossfx-apo-setup/src/decide.rs",
        Rule::HardwareId,
        1,
        "the helper's fake-system test builds an FxSound devnode to prove it is ineligible",
    ),
    (
        "crates/crossfx-apo-setup/src/engine.rs",
        Rule::Place,
        1,
        "a doc comment on the original FxSound installed check (D18)",
    ),
    (
        "crates/crossfx-apo-setup/src/os.rs",
        Rule::Forbidden,
        4,
        "doc comments naming the render endpoint registry path the helper reads",
    ),
    (
        "crates/crossfx-apo-setup/src/os.rs",
        Rule::Place,
        1,
        "a doc comment on the original FxSound installed check (D18)",
    ),
    (
        "crates/crossfx-apo-setup/src/settings.rs",
        Rule::Forbidden,
        2,
        "doc comments naming the two endpoint registry roots of a recorded device's side",
    ),
    (
        "crates/crossfx-apo-setup/src/win.rs",
        Rule::Forbidden,
        4,
        "the render and capture endpoint registry roots the helper scans (read-only for the \
         capture side), its comment on the serialized capture device format, and the comment \
         explaining KEY_SET_VALUE on existing endpoint keys",
    ),
    (
        "crates/crossfx-apo-setup/src/win.rs",
        Rule::Place,
        14,
        "the read-only check that %ProgramFiles%\\FxSound LLC exists (D18), and the delete/query \
         with schtasks.exe from System32 of the helper's own two tasks, CrossFXApoFinalize and \
         `CrossFX Engine Repair` (both are registered through Task Scheduler COM/XML with a fixed \
         action of the compiled-in helper, `finalize` and `task-c`; a doc comment says why not \
         with schtasks; never FxSound's task or any path from the command line)",
    ),
    (
        "crates/crossfx-core/src/apo.rs",
        Rule::Forbidden,
        1,
        "a doc comment naming the capture endpoint registry path the helper and engine read \
         (never write) to evaluate capture APO eligibility",
    ),
    (
        "crates/crossfx-app/src/win/apo_state.rs",
        Rule::Forbidden,
        4,
        "the app reads the render and capture endpoint lists to probe the APO registrations \
         (registry read only)",
    ),
    (
        "crates/crossfx-app/tests/windows_installers.rs",
        Rule::Place,
        1,
        "a test that the installers name none of the original's keys",
    ),
    (
        "crates/crossfx-audio/src/wasapi/apo.rs",
        Rule::Forbidden,
        3,
        "doc comments and the capture endpoint registry root the engine reads (never writes) \
         to evaluate capture APO eligibility, the serialized device format and removal",
    ),
    (
        "crates/crossfx-audio/src/wasapi/com.rs",
        Rule::Forbidden,
        1,
        "a doc comment naming the audio endpoint registry key for the COM helpers",
    ),
    (
        "crates/crossfx-audio/src/wasapi/tests/apo_mode.rs",
        Rule::Place,
        1,
        "the APO mode test's fake original FxSound process image (tests only)",
    ),
    (
        "crates/crossfx-audio/src/devices.rs",
        Rule::Forbidden,
        1,
        "a doc comment on parsing the original's exported settings, never its key",
    ),
    (
        "crates/crossfx-audio/src/wasapi/com/cfgmgr.rs",
        Rule::HardwareId,
        4,
        "tests of the hardware-id parser (cfg(test)), FxSound's and the DFX drivers' ids",
    ),
    (
        "crates/crossfx-audio/src/wasapi/com/effects.rs",
        Rule::Forbidden,
        1,
        "where Windows lists its effects packs, read to find Voice Clarity's: the module opens \
         keys for reading only",
    ),
    (
        "crates/crossfx-audio/src/wasapi/com/install.rs",
        Rule::Forbidden,
        1,
        "the endpoints' key, read and never written: when Windows last used one as a default, and \
         its effects",
    ),
    (
        "crates/crossfx-audio/src/wasapi/driver/tests.rs",
        Rule::HardwareId,
        4,
        "test devnodes in FxSound's and CrossFX's spellings",
    ),
    (
        "crates/crossfx-audio/src/wasapi/original.rs",
        Rule::Place,
        2,
        "a doc comment and a test path: the original is found by its process image only",
    ),
    (
        "crates/crossfx-audio/src/wasapi/tests.rs",
        Rule::Place,
        2,
        "fake process images of the original in the engine's tests",
    ),
    (
        "crates/crossfx-core/src/fxvad.rs",
        Rule::Forbidden,
        1,
        "a doc comment on how FxSound's own installer spells the hardware id",
    ),
    (
        "crates/crossfx-core/src/fxvad/tests.rs",
        Rule::HardwareId,
        23,
        "the classifier's tests in FxSound's, the DFX drivers' and CrossFX's spellings",
    ),
    (
        "crates/crossfx-core/src/identity.rs",
        Rule::Place,
        2,
        "a doc comment: the original's folders, which CrossFX never touches",
    ),
    (
        "crates/crossfx-core/src/settings.rs",
        Rule::Place,
        5,
        "doc comments: the original's folders, which CrossFX never reads",
    ),
    (
        "crates/crossfx-core/tests/fxvad_manifest.rs",
        Rule::Forbidden,
        1,
        "a test message: the manifest names no fxdevcon and no DFX file",
    ),
    (
        "crates/crossfx-driver-setup/src/cli.rs",
        Rule::HardwareId,
        1,
        "a test that the helper refuses a hardware id on its command line",
    ),
    (
        "crates/crossfx-driver-setup/src/decide.rs",
        Rule::HardwareId,
        1,
        "a doc comment",
    ),
    (
        "crates/crossfx-driver-setup/src/engine.rs",
        Rule::HardwareId,
        1,
        "a doc comment",
    ),
    (
        "crates/crossfx-driver-setup/src/facts.rs",
        Rule::HardwareId,
        2,
        "doc comments",
    ),
    (
        "crates/crossfx-driver-setup/src/fake.rs",
        Rule::HardwareId,
        2,
        "the fake system's FxSound devnode (tests only)",
    ),
    (
        "crates/crossfx-driver-setup/src/lib.rs",
        Rule::Forbidden,
        3,
        "the doc comment listing what the helper never does",
    ),
    (
        "crates/crossfx-driver-setup/src/os.rs",
        Rule::HardwareId,
        2,
        "doc comments",
    ),
    (
        "crates/crossfx-driver-setup/src/tests.rs",
        Rule::HardwareId,
        2,
        "test devnodes in FxSound's spelling and with a DFX service",
    ),
    (
        "crates/crossfx-driver-setup/src/tests/races_and_restarts.rs",
        Rule::HardwareId,
        1,
        "a test message",
    ),
    (
        "crates/crossfx-driver-setup/src/win.rs",
        Rule::HardwareId,
        1,
        "a doc comment",
    ),
    (
        "crates/crossfx-hardening/src/eligible.rs",
        Rule::HardwareId,
        1,
        "a test that a hardware id selects no endpoint",
    ),
    (
        "crates/crossfx-preset/src/store.rs",
        Rule::Place,
        1,
        "a doc comment: the original's preset folder, never read",
    ),
    (
        "packaging/check-release-assets.sh",
        Rule::HardwareId,
        1,
        "the release's own check refuses an asset whose name says fxsound or fxvad (T-R8): a file \
         name, matched in a release folder, never a device or a driver",
    ),
    (
        "packaging/windows/driver-legs.ps1",
        Rule::HardwareId,
        5,
        "the CI-only legs look for the devnodes by this id (held to crossfx-core by a test) and \
         say so in comments",
    ),
    (
        "packaging/windows/driver-legs.ps1",
        Rule::Place,
        1,
        "the CI-only legs refuse a runner where a process named FxSound runs: a process name, \
         read-only (D5)",
    ),
    (
        "packaging/windows/fxvad/drift.toml",
        Rule::Forbidden,
        2,
        "the drift job watches FxSound's installer tools (x64 and ARM64) in fxsound-app, never ships them",
    ),
    (
        "packaging/windows/fxvad/manifest.toml",
        Rule::HardwareId,
        2,
        "the INF's own hardware and compatible ids, which the fetch checks",
    ),
    (
        "packaging/windows/fxvad/test-check-fxvad-drift.ps1",
        Rule::Forbidden,
        4,
        "the drift check's test fixture",
    ),
    (
        "packaging/windows/fxvad/test-fetch-fxvad.ps1",
        Rule::HardwareId,
        2,
        "the fetch check's test fixtures",
    ),
    (
        "packaging/windows/build-windows.ps1",
        Rule::Forbidden,
        1,
        "the help text of T-B2, which refuses FxSound's installer tools in any payload",
    ),
    (
        "packaging/windows/payload-checks.ps1",
        Rule::Forbidden,
        1,
        "T-B2's pattern of FxSound's installer tools, which fails a build that packs one",
    ),
    (
        "packaging/windows/test-payload-checks.ps1",
        Rule::Forbidden,
        6,
        "made-up file names that T-B2's, T-B3's and the gate kit's tests expect to fail",
    ),
    // The driver gate kit (W9): the short driver check Claude runs on the owner's PC. Its Phase B
    // and Phase D are AGENTS.md §2.4's backup, uninstall and restore of the original FxSound —
    // the one place the owner allows them (2026-11-17, 2026-12-01) — and B5/B6 read the package
    // the original leaves; nothing else of the original's is touched (its HKLM\Software\DFX\23
    // and power-request override only read). The kit is never part of an installer or a release.
    (
        "packaging/windows/gate-kit/kit-common.ps1",
        Rule::Place,
        3,
        "the original's program, started in Phase D as the Start menu does, and the registry roots Phase D may restore",
    ),
    (
        "packaging/windows/gate-kit/kit-common.ps1",
        Rule::Forbidden,
        4,
        "the DFX root Phase D imports back (HKCU, AGENTS.md §2.4's backup) and the comment on the HKLM DFX keys it only compares (fix round 1 of wave 5, pb2)",
    ),
    (
        "packaging/windows/gate-kit/kit-common.ps1",
        Rule::HardwareId,
        2,
        "the hardware id the kit's read-only checks look for, and a comment",
    ),
    (
        "packaging/windows/gate-kit/kit-step.ps1",
        Rule::Place,
        18,
        "Phase B's backup of %APPDATA%\\FxSound and %LOCALAPPDATA%\\FxSound, Phase D's copy-back and read-only comparison, B5's read of the power-request override (AGENTS.md §2.4)",
    ),
    (
        "packaging/windows/gate-kit/kit-step.ps1",
        Rule::Forbidden,
        9,
        "Phase B's exports of the DFX keys, B5's read of HKLM\\Software\\DFX\\23, the pre-check's read-only FxProperties scan, comments (D2's HKLM DFX comparison: fix round 1 of wave 5, pb2)",
    ),
    (
        "packaging/windows/test-gate-kit.ps1",
        Rule::Place,
        6,
        "made-up .reg keys and backup files of the kit's dry runs",
    ),
    (
        "packaging/windows/test-gate-kit.ps1",
        Rule::Forbidden,
        2,
        "made-up .reg keys the kit's dry runs take or refuse",
    ),
];

#[test]
fn t_r7_every_hit_in_the_tree_is_a_reviewed_one() {
    use std::collections::BTreeMap;
    let root = super::repo();
    let mut found: BTreeMap<(String, Rule), Vec<Hit>> = BTreeMap::new();
    for hit in hits(&root) {
        if hit.path == SELF || hit.path.ends_with(".md") {
            continue;
        }
        found
            .entry((hit.path.clone(), hit.rule))
            .or_default()
            .push(hit);
    }
    let mut wrong = Vec::new();
    for ((path, rule), lines) in &found {
        let allowed = ALLOWED
            .iter()
            .find(|(p, r, _, _)| p == path && r == rule)
            .map(|(_, _, n, _)| *n);
        if allowed != Some(lines.len()) {
            wrong.push(format!(
                "{path} hits {rule:?} on {} lines ({} allowed):\n{}",
                lines.len(),
                allowed.map_or_else(|| "none".to_owned(), |n| n.to_string()),
                lines
                    .iter()
                    .map(|h| format!("    {}: {}", h.line, h.text))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
    }
    for (path, rule, n, _) in ALLOWED {
        if !found.contains_key(&((*path).to_owned(), *rule)) {
            wrong.push(format!(
                "{path} is listed for {rule:?} ({n}) but hits nothing now"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "T-R7: read each line, then list it in ALLOWED with its reason, or remove it:\n{}",
        wrong.join("\n")
    );
}

/// (d) The helper's link flags: the DLL search restricted to System32 for its static imports and
/// the non-KnownDLLs delay-loaded (T-B6 reads the built PE in CI).
#[test]
fn t_r7_the_helper_links_with_its_dll_search_flags() {
    let build = fs::read_to_string(super::repo().join("crates/crossfx-driver-setup/build.rs"))
        .expect("the helper's build script");
    for wanted in [
        "const DEPENDENT_LOAD_FLAG: u32 = 0x800;",
        "cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:{DEPENDENT_LOAD_FLAG:#x}",
        "cargo::rustc-link-arg-bins=/DELAYLOAD:{dll}",
        "cargo::rustc-link-arg-bins=delayimp.lib",
    ] {
        assert!(build.contains(wanted), "build.rs lost {wanted}");
    }
}
