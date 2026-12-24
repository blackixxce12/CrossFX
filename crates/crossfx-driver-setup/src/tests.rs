//! The helper's rows on the fake system (driver design rev 2 §6.1, rev 3 §7.1): T-U3 (the
//! compiled-in hashes, exit 12), T-U4 (the decision table, each crash point and its recovery, the
//! per-row undo), T-U5 (the remove table with the FxSound check split, exit 9), T-U18 (the record
//! through the engine), T-U25 (`rollback --record-id`), T-U27 and T-U29 (`FxvadOutcome` and its
//! time on every exit), T-I1's fake half (`plan` changes nothing) and T-U32's helper rows (the first
//! defaults, D28: `tests/first_defaults.rs`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Duration;

use crossfx_core::fxvad::{
    self, DefaultsRestore, DevnodeStep, DriverKind, DriverVer, PackageEntry, RecordData,
    RecordState, RegValue, Role, TagData, filetime_to_iso, tag_pid,
};
use crossfx_hardening::deadline::Deadline;

use crate::decide::{self, Action, RemovePlan, Step};
use crate::engine::{self, Options, Report};
use crate::exit::Exit;
use crate::facts::{Arch, BoundDriver, DevnodeInfo, Facts, ProductQuery, TagState};
use crate::fake::{self, Fake, FakeClock, FakeRecord, InstallEnds};
use crate::package::{self, Pins};

const RUN_ID: &str = "{AAAAAAAA-0000-4000-8000-000000000001}";

fn options() -> Options {
    Options {
        crossfx: "CrossFX 1.1.0".into(),
        pins: fake::pins(),
        ..Options::default()
    }
}

fn deadline(fake: &Fake) -> Deadline<FakeClock> {
    Deadline::new(fake.clock(), engine::INSTALL_LIMIT)
}

fn install_with(fake: &mut Fake, record: &mut FakeRecord, options: &Options) -> Report {
    let deadline = deadline(fake);
    engine::install(fake, record, &deadline, options)
}

fn install(fake: &mut Fake, record: &mut FakeRecord) -> Report {
    install_with(fake, record, &options())
}

fn remove_with(fake: &mut Fake, record: &mut FakeRecord, dry_run: bool) -> Report {
    let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
    let options = Options {
        dry_run,
        ..options()
    };
    engine::remove(fake, record, &deadline, &options)
}

fn read(record: &FakeRecord) -> Option<RecordData> {
    engine::read_record(record).expect("the fake reads")
}

fn crossfx_devnodes(fake: &Fake) -> Vec<&DevnodeInfo> {
    fake.devnodes
        .iter()
        .filter(|d| d.hardware_ids.first().map(String::as_str) == Some(fxvad::HARDWARE_ID))
        .collect()
}

/// The facts the fake gives, read as `plan` reads them.
fn facts(fake: &mut Fake, record: &FakeRecord) -> Facts {
    engine::gather(fake, record).expect("the fake reads")
}

/// A machine after a clean CrossFX install, the run's calls forgotten.
fn installed() -> (Fake, FakeRecord) {
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    fake.calls.clear();
    fake.outcome.clear();
    (fake, record)
}

// ---- T-U3: the compiled-in hashes -----------------------------------------------------------------

/// The manifest's `[[file]]` tables with `from = "package"`, read here without the build script.
fn manifest_package() -> Vec<(String, String, String, String, u64)> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/fxvad/manifest.toml");
    let text = std::fs::read_to_string(path).expect("the manifest");
    let mut out = Vec::new();
    for table in text.split("[[file]]").skip(1) {
        let get = |key: &str| {
            table
                .lines()
                .map(str::trim)
                .find_map(|line| {
                    let (k, v) = line.split_once('=')?;
                    (k.trim() == key).then(|| {
                        v.trim()
                            .trim_matches(|c| c == '"' || c == '\'')
                            .split('"')
                            .next()
                            .unwrap_or("")
                            .to_owned()
                    })
                })
                .unwrap_or_default()
        };
        if get("from") != "package" {
            continue;
        }
        let role = get("role");
        let (sha, size) = if role == "inf" {
            (get("placed_sha256"), get("placed_size"))
        } else {
            (get("sha256"), get("size"))
        };
        out.push((
            role,
            get("arch"),
            get("install_as"),
            sha.to_ascii_lowercase(),
            size.parse().unwrap_or(0),
        ));
    }
    out
}

#[test]
fn t_u3_the_compiled_in_hashes_are_the_manifests() {
    let manifest = manifest_package();
    let compiled: Vec<(String, String, String, String, u64)> = package::PACKAGE_FILES
        .iter()
        .map(|f| {
            (
                f.role.to_owned(),
                f.arch.to_owned(),
                f.install_as.to_owned(),
                f.sha256.to_owned(),
                f.size,
            )
        })
        .collect();
    assert_eq!(compiled, manifest);
    // The INF by its placed CRLF bytes (D27), never the stored LF form.
    let inf = Pins::default().file("inf", "x64").expect("the INF");
    assert_eq!(inf.sha256, fake::INF_SHA);
    assert_eq!(inf.size, 5334);
    assert_eq!(package::MANIFEST_DRIVER_VER, "03/17/2021,14.1.0.0");
    assert_eq!(
        DriverVer::parse_inf(package::MANIFEST_DRIVER_VER),
        Facts::bundled()
    );
    // `bundle` as the manifest says it (false until the release gate, W9's commit sets it).
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/fxvad/manifest.toml"),
    )
    .expect("the manifest");
    let bundle = text
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix("bundle"))
        .and_then(|rest| rest.trim().strip_prefix('='))
        .map(|value| value.trim().starts_with("true"));
    assert_eq!(Some(package::MANIFEST_BUNDLE), bundle);
}

#[test]
fn t_u3_the_earlier_pins_are_pin_history_tomls() {
    // pc8: what R3 accepts besides this build's pin is exactly the history file's [[pin]] tables.
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packaging/windows/fxvad/pin-history.toml"),
    )
    .expect("pin-history.toml");
    let mut listed: Vec<(String, String, String, String)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line == "[[pin]]" {
            listed.push(Default::default());
            continue;
        }
        let (Some(pin), Some((key, value))) = (listed.last_mut(), line.split_once('=')) else {
            continue;
        };
        if line.starts_with('#') {
            continue;
        }
        let value = value.trim().trim_matches('"').to_owned();
        match key.trim() {
            "arch" => pin.0 = value,
            "version" => pin.1 = value,
            "inf_sha256" => pin.2 = value,
            "cat_sha256" => pin.3 = value,
            _ => {}
        }
    }
    let compiled: Vec<(String, String, String, String)> = package::EARLIER_PINS
        .iter()
        .map(|p| {
            (
                p.arch.to_owned(),
                p.version.to_owned(),
                p.inf_sha256.to_owned(),
                p.cat_sha256.to_owned(),
            )
        })
        .collect();
    assert_eq!(compiled, listed);
    assert_eq!(Pins::default().1, package::EARLIER_PINS);
}

#[test]
fn t_u5_r3_removes_a_package_an_earlier_crossfx_added_after_a_pin_bump() {
    // pc8: the record's entry names the earlier release's package (its INF and catalog are an
    // earlier pin, not this build's): R3 recognises it and removes it.
    for known in [true, false] {
        let (mut fake, mut record) = installed();
        fake.store[0].inf_sha = fake::OLD_INF_SHA.into();
        fake.store[0].cat_sha = if known {
            fake::OLD_CAT_SHA.into()
        } else {
            fake::CAT_SHA.into()
        };
        let Some(RegValue::MultiSz(lines)) = record.values.get(fxvad::value::PACKAGES).cloned()
        else {
            panic!("the record lists its packages")
        };
        let lines = lines
            .iter()
            .map(|l| l.replace(fake::INF_SHA, fake::OLD_INF_SHA))
            .collect();
        record
            .values
            .insert(fxvad::value::PACKAGES.into(), RegValue::MultiSz(lines));
        let report = remove_with(&mut fake, &mut record, false);
        assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
        assert_eq!(
            fake.store.is_empty(),
            known,
            "known pair {known}: {:#?}",
            report.lines
        );
    }
}

#[test]
fn t_u3_the_link_flags_are_the_hardening_crates() {
    assert_eq!(
        package::LINKED_DELAY_LOADED,
        crossfx_hardening::dll::DELAY_LOADED
    );
    assert_eq!(
        package::LINKED_DEPENDENT_LOAD_FLAG,
        crossfx_hardening::dll::DEPENDENT_LOAD_FLAG
    );
}

/// No `/DELAYLOAD` without an import (LNK4199, wave 5): every DLL the build delay-loads has a
/// function the real `Os` calls, named here per DLL. A DLL dropped from the code, or one added to
/// the list without code, fails here before the linker warns (T-B6 then holds the built PE to the
/// same list exactly). The bin's own test harness is not built (`test = false` in Cargo.toml):
/// `main.rs` has no tests and calls nothing of newdev.dll, so the harness would warn too.
#[test]
fn every_delay_loaded_dll_is_called() {
    let code = [
        include_str!("win.rs"),
        include_str!("win_defaults.rs"),
        include_str!("../../crossfx-policy/src/lib.rs"),
    ]
    .concat();
    let calls = |dll: &str| -> &[&str] {
        match dll {
            "newdev.dll" => &[
                "DiInstallDevice(",
                "DiUninstallDevice(",
                "DiRollbackDriver(",
            ],
            "msi.dll" => &["MsiEnumRelatedProductsW(", "MsiGetProductInfoExW("],
            "cfgmgr32.dll" => &["CM_Locate_DevNodeW(", "CM_Get_DevNode_Status("],
            "wtsapi32.dll" => &["WTSQuerySessionInformationW("],
            "propsys.dll" => &["PropVariantToStringAlloc("],
            other => panic!("{other} is delay-loaded, but this test names no call of it"),
        }
    };
    for dll in package::LINKED_DELAY_LOADED {
        for call in calls(dll) {
            assert!(
                code.contains(call),
                "{dll}: the real Os no longer calls {call}"
            );
        }
    }
    let manifest = include_str!("../Cargo.toml").replace("\r\n", "\n");
    assert!(
        manifest.contains(
            "[[bin]]\nname = \"crossfx-driver-setup\"\npath = \"src/main.rs\"\ntest = false\n"
        ),
        "the bin's test harness is built again: it would link /DELAYLOAD:newdev.dll without an import"
    );
}

#[test]
fn t_u3_this_builds_pins_are_the_manifests_and_install_those_bytes() {
    // The first pin (OA2, run 47648937171): the manifest pins every file of the package, and the
    // real build holds each to the manifest's hash (the INF by its placed bytes, D27).
    let pins = Pins::default();
    let manifest = include_str!("../../../packaging/windows/fxvad/manifest.toml");
    for role in ["inf", "sys", "cat"] {
        let file = pins.file(role, "x64").expect(role);
        assert!(package::is_hash(file.sha256), "{role}: {:?}", file.sha256);
        let key = if role == "inf" {
            "placed_sha256"
        } else {
            "sha256"
        };
        assert!(
            manifest
                .lines()
                .any(|l| l.trim() == format!("{key} = \"{}\"", file.sha256)),
            "{role}: {} is not the manifest's {key}",
            file.sha256
        );
    }
    // A package with exactly those bytes installs.
    let mut fake = Fake::new();
    let dir = Path::new(fake::IMAGE).parent().unwrap().to_path_buf();
    fake.files.clear();
    for file in pins.0 {
        fake.files.insert(
            dir.join(file.install_as.replace('/', "\\")),
            file.sha256.to_owned(),
        );
    }
    let mut record = FakeRecord::default();
    let report = install_with(&mut fake, &mut record, &Options { pins, ..options() });
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
}

/// A build whose manifest pins no `.sys` hash (a pin bump in review): the made-up package of the
/// tests with the `.sys`'s hash left empty.
static UNPINNED_FILES: [package::PackageFile; 3] = [
    fake::FAKE_FILES[0],
    package::PackageFile {
        sha256: "",
        ..fake::FAKE_FILES[1]
    },
    fake::FAKE_FILES[2],
];

#[test]
fn t_u3_a_build_without_a_pin_refuses_the_unpinned_binary() {
    // An empty hash refuses the file, whatever is beside the helper: nothing unpinned installs.
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let report = install_with(
        &mut fake,
        &mut record,
        &Options {
            pins: Pins(&UNPINNED_FILES, &fake::FAKE_EARLIER),
            ..options()
        },
    );
    assert_eq!(report.exit, Exit::PackageDamaged);
    assert!(
        report.lines.iter().any(|l| l.contains("no hash pinned")),
        "{:#?}",
        report.lines
    );
    assert_eq!(fake.changes(), vec!["!outcome 12"]);
    assert!(record.values.is_empty());
}

#[test]
fn t_u3_a_changed_byte_or_a_missing_file_refuses_install_and_changes_nothing() {
    let dir = Path::new(fake::IMAGE).parent().unwrap().to_path_buf();
    let sys = dir.join(r"drivers\fxvad\x64\fxvad.sys");
    let cat = dir.join(r"drivers\fxvad\x64\fxvadntamd64.cat");
    for case in 0..2 {
        let mut fake = Fake::new();
        if case == 0 {
            fake.files.insert(
                sys.clone(),
                "3111111111111111111111111111111111111111111111111111111111111111".into(),
            );
        } else {
            fake.files.remove(&cat);
        }
        let mut record = FakeRecord::default();
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::PackageDamaged, "{case}");
        assert_eq!(fake.changes(), vec!["!outcome 12"]);
        assert!(record.values.is_empty());
    }
}

#[test]
fn t_u3_remove_never_reads_the_package_files() {
    let (mut fake, mut record) = installed();
    fake.files.clear();
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(fake.calls.iter().all(|c| !c.starts_with("file ")));
    assert!(crossfx_devnodes(&fake).is_empty());
}

// ---- T-U4: the decision table (pure) -----------------------------------------------------------------

fn decide_on(fake: &mut Fake, record: &FakeRecord, owned_only: bool) -> decide::Decision {
    decide::decide(&facts(fake, record), owned_only)
}

#[test]
fn t_u4_row_1_fxsound_installed_by_either_half_decides_first() {
    for (product, process) in [
        (ProductQuery::Installed, false),
        (ProductQuery::Failed(1603), false),
        (ProductQuery::NotInstalled, true),
    ] {
        let (mut fake, mut record) = installed();
        // Even an interrupted install is not touched while FxSound is installed.
        record.values.insert(
            fxvad::value::STATE.into(),
            RegValue::Sz("Installing".into()),
        );
        fake.product = product;
        fake.process = process;
        let decision = decide_on(&mut fake, &record, false);
        assert!(decision.steps.is_empty());
        assert_eq!(decision.summary_exit(), Exit::FxsoundInstalled);
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::FxsoundInstalled);
        assert_eq!(fake.changes(), vec!["!outcome 3"]);
        assert!(
            !fake.calls.contains(&"begin".to_owned()),
            "no refusal before row 1"
        );
    }
}

#[test]
fn t_u4_row_2_the_wrong_architecture() {
    let mut fake = Fake::new();
    fake.native = Arch::Arm64;
    let mut record = FakeRecord::default();
    assert_eq!(
        decide_on(&mut fake, &record, false).summary_exit(),
        Exit::WrongArch
    );
    assert_eq!(install(&mut fake, &mut record).exit, Exit::WrongArch);
    assert_eq!(fake.changes(), vec!["!outcome 11"]);
}

#[test]
fn t_u4_row_5_another_programs_device_working_broken_disabled_or_driverless() {
    // Working → 5; broken (code 10) → 6; disabled (code 22) → 6; driverless → 6.
    for (case, expected) in [
        (0, Exit::OtherWorking),
        (1, Exit::OtherNotWorking),
        (2, Exit::OtherNotWorking),
        (3, Exit::OtherNotWorking),
    ] {
        let mut fake = Fake::new();
        fake.add_other(r"ROOT\MEDIA\0000", case == 0);
        if case == 2 {
            fake.devnodes[0].problem = Some(22);
        }
        if case == 3 {
            let d = &mut fake.devnodes[0];
            d.service = None;
            d.driver = None;
            d.problem = Some(28);
        }
        let mut record = FakeRecord::default();
        assert_eq!(
            decide_on(&mut fake, &record, false).summary_exit(),
            expected
        );
        assert_eq!(install(&mut fake, &mut record).exit, expected);
        assert_eq!(
            fake.changes(),
            vec![format!("!outcome {}", expected.code())]
        );
    }
}

#[test]
fn t_u4_row_5_also_beside_crossfxs_own_device() {
    let (mut fake, mut record) = installed();
    fake.add_other(r"ROOT\MEDIA\0000", true);
    assert_eq!(install(&mut fake, &mut record).exit, Exit::OtherWorking);
    assert_eq!(fake.changes(), vec!["!outcome 5"]);
}

#[test]
fn t_u4_a_dfx_device_does_not_block() {
    let mut fake = Fake::new();
    fake.add_other(r"ROOT\MEDIA\0000", true);
    let dfx = &mut fake.devnodes[0];
    dfx.kind = DriverKind::Dfx;
    dfx.service = Some("DFX12".into());
    let mut record = FakeRecord::default();
    assert_eq!(
        decide_on(&mut fake, &record, false).action,
        Action::Install { stage: true }
    );
    assert_eq!(install(&mut fake, &mut record).exit, Exit::Changed);
}

#[test]
fn t_u4_rows_6_to_9_on_crossfxs_own_device() {
    // Row 6: current → 2, nothing changed.
    let (mut fake, mut record) = installed();
    assert_eq!(install(&mut fake, &mut record).exit, Exit::Nothing);
    assert_eq!(fake.changes(), vec!["!outcome 2"]);
    // Row 9: disabled in Device Manager, or its endpoint in Sound settings → 7.
    for endpoint in [false, true] {
        let (mut fake, mut record) = installed();
        let instance = crossfx_devnodes(&fake)[0].instance_id.clone();
        let d = fake.devnode_mut(&instance).unwrap();
        if endpoint {
            d.endpoint_disabled = true;
        } else {
            d.problem = Some(22);
            d.started = false;
        }
        assert_eq!(install(&mut fake, &mut record).exit, Exit::Disabled);
        assert_eq!(fake.changes(), vec!["!outcome 7"]);
    }
    // Row 8: a problem code other than 22 → repair.
    let (mut fake, record) = installed();
    let instance = crossfx_devnodes(&fake)[0].instance_id.clone();
    let d = fake.devnode_mut(&instance).unwrap();
    d.problem = Some(28);
    d.started = false;
    assert!(matches!(
        decide_on(&mut fake, &record, false).action,
        Action::Repair { stage: false, .. }
    ));
    // Row 7: an older bound driver → update.
    let (mut fake, record) = installed();
    let instance = crossfx_devnodes(&fake)[0].instance_id.clone();
    fake.devnode_mut(&instance)
        .unwrap()
        .driver
        .as_mut()
        .unwrap()
        .ver = DriverVer::parse_inf("01/01/2020,13.0.0.0");
    assert_eq!(
        decide_on(&mut fake, &record, false).action,
        Action::Update { instance }
    );
}

#[test]
fn t_u4_row_10_a_stale_record_is_deleted_then_row_11() {
    let (mut fake, mut record) = installed();
    fake.devnodes.clear();
    let decision = decide_on(&mut fake, &record, false);
    assert_eq!(decision.steps, vec![Step::DeleteStale]);
    assert_eq!(decision.action, Action::Install { stage: false });
    // --owned-only stops there.
    let owned = decide_on(&mut fake, &record, true);
    assert_eq!(owned.steps, vec![Step::DeleteStale]);
    assert_eq!(owned.summary_exit(), Exit::Nothing);
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert_eq!(crossfx_devnodes(&fake).len(), 1);
}

#[test]
fn t_u4_row_11_a_newer_staged_package_skips_e1_and_binds() {
    let mut fake = Fake::new();
    let newer = DriverVer::parse_inf("06/01/2023,14.2.0.0").unwrap();
    fake.stage_fxsound(
        "oem9.inf",
        newer,
        "9999999999999999999999999999999999999999999999999999999999999999",
    );
    let mut record = FakeRecord::default();
    let facts = facts(&mut fake, &record);
    assert_eq!(facts.version_that_binds(), Some(newer));
    assert_eq!(
        decide::decide(&facts, false).action,
        Action::Install { stage: false }
    );
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(fake.changes().iter().all(|c| !c.starts_with("!stage")));
    let devnode = crossfx_devnodes(&fake)[0];
    assert_eq!(devnode.driver.as_ref().unwrap().inf_path, "oem9.inf");
    let committed = read(&record).unwrap();
    assert!(committed.packages.is_empty(), "this run listed no package");
    assert_eq!(committed.installed_version.as_deref(), Some("14.2.0.0"));
}

#[test]
fn t_u4_row_11_an_older_staged_package_does_not_skip_e1() {
    let mut fake = Fake::new();
    let older = DriverVer::parse_inf("01/01/2020,13.0.0.0").unwrap();
    fake.stage_fxsound(
        "oem9.inf",
        older,
        "8888888888888888888888888888888888888888888888888888888888888888",
    );
    let mut record = FakeRecord::default();
    assert_eq!(
        decide_on(&mut fake, &record, false).action,
        Action::Install { stage: true }
    );
    assert_eq!(install(&mut fake, &mut record).exit, Exit::Changed);
    let devnode = crossfx_devnodes(&fake)[0];
    assert_ne!(devnode.driver.as_ref().unwrap().inf_path, "oem9.inf");
}

#[test]
fn t_u4_plan_and_install_take_no_memory_integrity_input() {
    let mut fake = Fake::new();
    let record = FakeRecord::default();
    let facts = facts(&mut fake, &record);
    let decision = decide::decide(&facts, false);
    let text = crate::json::plan(&facts, &decision, "CrossFX 1.1.0")
        .to_string()
        .to_ascii_lowercase();
    for word in ["memory", "integrity", "hvci", "deviceguard", "device_guard"] {
        assert!(!text.contains(word), "{word} in {text}");
    }
}

// ---- T-U4: the transaction ------------------------------------------------------------------------------

#[test]
fn t_u4_a_full_install_runs_e0_to_e6_in_order_and_commits_the_record() {
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let start = fake.now;
    let report = install_with(
        &mut fake,
        &mut record,
        &Options {
            record_id: Some(RUN_ID.into()),
            ..options()
        },
    );
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    // The setup program's finish page reads this line (crossfx.iss).
    assert!(
        report.lines.iter().any(|l| l == "setup.action=install"),
        "{:#?}",
        report.lines
    );
    let changes: Vec<String> = fake
        .changes()
        .iter()
        .map(|c| c.split(' ').next().unwrap().to_owned())
        .collect();
    assert_eq!(
        changes,
        [
            "!stage",
            "!create",
            "!register",
            "!tag",
            "!install",
            // E6 commits (the record, then the tag's pid 9 and pid 5) before the settle window.
            "!tag",
            "!set-default",
            "!set-default",
            "!set-default",
            "!outcome"
        ]
    );
    let committed = read(&record).unwrap();
    assert_eq!(committed.record_id, RUN_ID);
    assert_eq!(committed.state, Some(RecordState::Installed));
    assert_eq!(committed.devnode_step, Some(DevnodeStep::Installed));
    assert_eq!(committed.hardware_id.as_deref(), Some(fxvad::HARDWARE_ID));
    assert_eq!(committed.installed_by.as_deref(), Some("CrossFX 1.1.0"));
    assert_eq!(
        committed.source_commit.as_deref(),
        Some(fxvad::SOURCE_COMMIT)
    );
    assert_eq!(
        committed.packages,
        vec![PackageEntry {
            published_name: "oem40.inf".into(),
            inf_sha256: fake::INF_SHA.into(),
            added: true,
            version: "14.1.0.0".into(),
        }]
    );
    // The defaults (D28): all three roles Windows moved are back after the settle window.
    assert_eq!(committed.defaults_restore, Some(DefaultsRestore::Done));
    assert_eq!(committed.defaults_user.as_deref(), Some(fake::OWNER_SID));
    assert_eq!(committed.defaults_moved, Some(Role::ALL.to_vec()));
    assert_eq!(committed.defaults_restored, Some(Role::ALL.to_vec()));
    // DeviceFirstInstallDate in wave 1's form, and the tag's pid 9 the same FILETIME.
    let devnode = crossfx_devnodes(&fake)[0].clone();
    let first = devnode.first_install_date.unwrap();
    assert_eq!(committed.device_first_install_date, Some(first));
    assert_eq!(
        record.values.get(fxvad::value::DEVICE_FIRST_INSTALL_DATE),
        Some(&RegValue::Sz(filetime_to_iso(first)))
    );
    let TagState::Read(tag) = &devnode.tag else {
        panic!("tagged")
    };
    assert_eq!(tag.first_install_date, Some(first));
    assert_eq!(tag.record_id.as_deref(), Some(RUN_ID));
    assert!(tag.created_by_crossfx);
    assert_eq!(tag.inf_sha256.as_deref(), Some(fake::INF_SHA));
    assert_eq!(tag.packages, committed.packages);
    // The app's reader sees CrossFX's device.
    let app = fxvad::Record::from_values(|n| record.values.get(n).cloned()).unwrap();
    assert_eq!(
        fxvad::ownership(Some(&app.keys), &devnode.ownership_devnode()),
        fxvad::Ownership::CrossFx
    );
    // T-U27/T-U29: the outcome, once, at the end of the run, never older than its start.
    assert_eq!(fake.outcome.len(), 1);
    assert_eq!(fake.outcome[0].0, 0);
    assert!(fake.outcome[0].1 >= start);
}

#[test]
fn t_u4_a_restart_request_is_exit_30_with_the_state_reboot_pending() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Reboot;
    let mut record = FakeRecord::default();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::RestartNeeded, "{:#?}", report.lines);
    let committed = read(&record).unwrap();
    assert_eq!(committed.state, Some(RecordState::RebootPending));
    assert_eq!(committed.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(
        fake.outcome.last().map(|o| o.0),
        Some(fxvad::OUTCOME_RESTART_PENDING)
    );
    // The app reads it as a restart still due until the next boot.
    let (code, time) = *fake.outcome.last().unwrap();
    assert!(fxvad::restart_pending(
        Some(code),
        Some(time),
        Some(time - 1)
    ));
    assert!(!fxvad::restart_pending(
        Some(code),
        Some(time),
        Some(time + 1)
    ));
}

#[test]
fn t_u4_a_failed_load_is_undone_completely() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Code10;
    let mut record = FakeRecord::default();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
    assert!(crossfx_devnodes(&fake).is_empty());
    assert!(fake.store.is_empty(), "the package this run added went");
    assert!(record.values.is_empty());
    assert!(record.key_removed >= 1);
    assert_eq!(fake.outcome, vec![(20, fake.outcome[0].1)]);
    assert_eq!(fxvad::install_failed(Some(20)), Some(20));
}

#[test]
fn t_u4_no_endpoint_fails_while_the_audio_services_run_and_is_skipped_otherwise() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::NoEndpoint;
    let mut record = FakeRecord::default();
    assert_eq!(install(&mut fake, &mut record).exit, Exit::Failed);
    assert!(crossfx_devnodes(&fake).is_empty());
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::NoEndpoint;
    fake.platform.audio_services = Some(false);
    let mut record = FakeRecord::default();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed);
    assert!(
        report
            .lines
            .iter()
            .any(|l| l.contains("endpoint check is skipped"))
    );
}

#[test]
fn t_u4_an_incomplete_undo_is_exit_21() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Code10;
    fake.fail = Some("!uninstall-device");
    let mut record = FakeRecord::default();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::RollbackIncomplete, "{:#?}", report.lines);
    assert_eq!(fake.outcome.last().map(|o| o.0), Some(21));
}

/// Exit 21 says "run this setup again to complete the undo": the record stays, in state
/// `Installing`, so that the next run's row 3 retries it; without the record that run would adopt
/// the tagged device (row 4) and repair it, i.e. install the driver again (inst-1).
#[test]
fn t_u4_an_incomplete_undo_keeps_the_record_and_the_next_run_completes_it() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Code10;
    fake.fail = Some("!uninstall-device");
    let mut record = FakeRecord::default();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::RollbackIncomplete, "{:#?}", report.lines);
    let kept = read(&record).expect("the record of the run whose undo did not finish stays");
    assert_eq!(kept.state, Some(RecordState::Installing));
    assert_eq!(crossfx_devnodes(&fake).len(), 1, "the device stayed");
    // The next run, with the driver task unticked (`--owned-only`), on a machine where the
    // removal works now: it undoes what stayed and installs nothing.
    fake.fail = None;
    fake.install_ends = InstallEnds::Works;
    fake.calls.clear();
    let next = install_with(
        &mut fake,
        &mut record,
        &Options {
            owned_only: true,
            ..options()
        },
    );
    assert_eq!(next.exit, Exit::Nothing, "{:#?}", next.lines);
    assert!(next.lines.iter().any(|l| l.contains("row 3")));
    assert!(crossfx_devnodes(&fake).is_empty(), "the undo is complete");
    assert!(fake.store.is_empty(), "no package left over");
    assert!(
        read(&record).is_none(),
        "the record goes with the last part"
    );
    assert!(!fake.changes().iter().any(|c| c.starts_with("!install")));
}

/// A second try that fails too does not wedge the helper: row 3 forgets the record as before,
/// what stayed is logged, and the table goes on.
#[test]
fn t_u4_a_retry_of_an_incomplete_undo_that_fails_again_still_drops_the_record() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Code10;
    fake.fail = Some("!uninstall-device");
    let mut record = FakeRecord::default();
    assert_eq!(
        install(&mut fake, &mut record).exit,
        Exit::RollbackIncomplete
    );
    assert!(read(&record).is_some());
    fake.calls.clear();
    let next = install_with(
        &mut fake,
        &mut record,
        &Options {
            owned_only: true,
            ..options()
        },
    );
    assert!(next.lines.iter().any(|l| l.contains("row 3")));
    assert!(
        next.lines
            .iter()
            .any(|l| l == "record deleted: the interrupted or failed install was undone"),
        "{:#?}",
        next.lines
    );
    assert!(
        !next.lines.iter().any(|l| l.contains("did not settle")),
        "{:#?}",
        next.lines
    );
    assert!(read(&record).is_none_or(|r| r.state != Some(RecordState::Installing)));
}

#[test]
fn t_u4_an_intent_that_cannot_be_written_changes_nothing_on_the_system() {
    let mut fake = Fake::new();
    let mut record = FakeRecord {
        fail_write: Some(fxvad::value::RECORD_ID),
        ..FakeRecord::default()
    };
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Failed);
    assert_eq!(fake.changes(), vec!["!outcome 20"]);
}

/// Crash after `point`, then run `install` again: the recovery (row 3) undoes the interrupted run,
/// and row 11 installs anew.
fn crash_and_recover(point: &'static str) {
    let mut fake = Fake::new();
    fake.crash_after = Some(point);
    let mut record = FakeRecord::default();
    let crashed = catch_unwind(AssertUnwindSafe(|| install(&mut fake, &mut record)));
    assert!(crashed.is_err(), "{point}: the run aborted");
    fake.element = None; // An aborted process's in-memory element dies with it.
    let interrupted = read(&record).expect("the write-ahead record");
    assert_eq!(interrupted.state, Some(RecordState::Installing), "{point}");
    // `plan` reports the decision after the recovery.
    let decision = decide_on(&mut fake, &record, false);
    assert_eq!(decision.steps.first(), Some(&Step::Recover), "{point}");
    assert!(matches!(decision.action, Action::Install { .. }), "{point}");
    fake.crash_after = None;
    fake.calls.clear();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed, "{point}: {:#?}", report.lines);
    assert!(report.lines.iter().any(|l| l.contains("row 3")), "{point}");
    let devnodes = crossfx_devnodes(&fake);
    assert_eq!(devnodes.len(), 1, "{point}: one CrossFX device, never two");
    let committed = read(&record).unwrap();
    assert_eq!(committed.state, Some(RecordState::Installed));
    assert_eq!(
        committed.device_instance_id.as_deref(),
        Some(devnodes[0].instance_id.as_str())
    );
    assert_ne!(committed.record_id, interrupted.record_id, "a fresh run");
    assert!(
        fake.store.len() <= 1,
        "{point}: no package left over: {:?}",
        fake.store
    );
}

#[test]
fn t_u4_a_crash_after_e1_is_recovered() {
    crash_and_recover("!stage");
}

#[test]
fn t_u4_a_crash_after_the_element_is_created_is_recovered() {
    crash_and_recover("!create");
}

#[test]
fn t_u4_a_crash_after_dif_registerdevice_is_recovered() {
    // The devnode is registered while the record still says `Created`: the exact spelling, no
    // driver and no tag identify it.
    crash_and_recover("!register");
}

#[test]
fn t_u4_a_crash_after_e3_is_recovered() {
    crash_and_recover("!tag");
}

#[test]
fn t_u4_a_crash_after_e4_is_recovered() {
    crash_and_recover("!install");
}

#[test]
fn t_u4_the_recovery_never_touches_a_device_that_is_not_the_runs() {
    let mut fake = Fake::new();
    fake.crash_after = Some("!register");
    let mut record = FakeRecord::default();
    let _ = catch_unwind(AssertUnwindSafe(|| install(&mut fake, &mut record)));
    // Another program installs a driver on the recorded devnode meanwhile.
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    let d = fake.devnode_mut(&instance).unwrap();
    d.hardware_ids = vec![r"Root\FXVAD".into()];
    d.driver = Some(BoundDriver {
        inf_path: "oem3.inf".into(),
        original_name: Some("fxvad.inf".into()),
        provider: Some("FxSound".into()),
        ver: Some(fake::bundle()),
    });
    d.started = true;
    d.problem = None;
    fake.crash_after = None;
    let report = install(&mut fake, &mut record);
    assert!(
        !fake
            .changes()
            .iter()
            .any(|c| c.starts_with("!uninstall-device")),
        "{:#?}",
        report.lines
    );
    assert!(fake.devnode_mut(&instance).is_some());
    // That device is now another program's: row 5.
    assert_eq!(report.exit, Exit::OtherWorking);
}

#[test]
fn t_u4_a_time_out_changes_nothing_more_and_the_next_run_recovers() {
    let mut fake = Fake::new();
    fake.slow = Some("!register");
    let mut record = FakeRecord::default();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::TimeLimit, "{:#?}", report.lines);
    assert!(!fake.changes().iter().any(|c| c.starts_with("!tag")));
    assert!(!fake.changes().iter().any(|c| c.starts_with("!uninstall")));
    assert_eq!(
        read(&record).unwrap().devnode_step,
        Some(DevnodeStep::Registered)
    );
    assert_eq!(fake.outcome.last().map(|o| o.0), Some(13));
    fake.slow = None;
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert_eq!(crossfx_devnodes(&fake).len(), 1);
}

#[test]
fn t_u4_row_7_updates_crossfxs_device_and_keeps_its_record_id() {
    let (mut fake, mut record) = installed();
    let before = read(&record).unwrap();
    let instance = before.device_instance_id.clone().unwrap();
    // CrossFX's devnode runs an older package; the bundle is not staged any more.
    fake.store.clear();
    let old = DriverVer::parse_inf("01/01/2020,13.0.0.0").unwrap();
    fake.stage_fxsound(
        "oem5.inf",
        old,
        "5555555555555555555555555555555555555555555555555555555555555555",
    );
    let d = fake.devnode_mut(&instance).unwrap();
    d.driver = Some(BoundDriver {
        inf_path: "oem5.inf".into(),
        original_name: Some("fxvad.inf".into()),
        provider: Some("FxSound".into()),
        ver: Some(old),
    });
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(report.lines.iter().any(|l| l == "setup.action=update"));
    let after = read(&record).unwrap();
    assert_eq!(after.record_id, before.record_id);
    assert_eq!(after.state, Some(RecordState::Installed));
    assert_eq!(
        after.previous.as_deref(),
        Some("oem5.inf;13.0.0.0;2020-01-01")
    );
    assert_eq!(after.installed_version.as_deref(), Some("14.1.0.0"));
    let bound = &fake.devnode_mut(&instance).unwrap().driver.clone().unwrap();
    assert_ne!(bound.inf_path, "oem5.inf");
    assert!(
        fake.changes()
            .iter()
            .any(|c| c.starts_with(&format!("!install {instance}")))
    );
}

/// CrossFX's device on an older driver `oem5.inf` (13.0.0.0), the bundle no longer staged: row 7.
fn on_an_older_driver() -> (Fake, FakeRecord, String) {
    let (mut fake, record) = installed();
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    fake.store.clear();
    let old = DriverVer::parse_inf("01/01/2020,13.0.0.0").unwrap();
    fake.stage_fxsound(
        "oem5.inf",
        old,
        "5555555555555555555555555555555555555555555555555555555555555555",
    );
    fake.devnode_mut(&instance).unwrap().driver = Some(BoundDriver {
        inf_path: "oem5.inf".into(),
        original_name: Some("fxvad.inf".into()),
        provider: Some("FxSound".into()),
        ver: Some(old),
    });
    (fake, record, instance)
}

#[test]
fn t_u4_a_failed_update_that_changed_no_driver_rolls_nothing_back() {
    // pc3: E1 or E4 refused — the device still runs the driver it had, so `DiRollbackDriver`
    // (which installs the device's backup driver, not this run's undo) is never called.
    for point in ["!stage", "!install"] {
        let (mut fake, mut record, instance) = on_an_older_driver();
        fake.fail = Some(point);
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Failed, "{point}: {:#?}", report.lines);
        assert!(
            !fake
                .changes()
                .iter()
                .any(|c| c.starts_with("!rollback-driver")),
            "{point}: {:?}",
            fake.changes()
        );
        let kept = read(&record).unwrap();
        assert_eq!(kept.state, Some(RecordState::Installed));
        assert_eq!(kept.device_driver_inf_path.as_deref(), Some("oem5.inf"));
        assert_eq!(
            fake.devnode_mut(&instance)
                .unwrap()
                .driver
                .as_ref()
                .unwrap()
                .inf_path,
            "oem5.inf"
        );
    }
}

#[test]
fn t_u4_a_failed_update_that_bound_the_wrong_driver_rolls_it_back() {
    // E4 bound a package whose version is below the bundle's: E5 fails after the driver changed,
    // so the previous driver is put back.
    let (mut fake, mut record, instance) = on_an_older_driver();
    fake.stage_fxsound(
        "oem9.inf",
        DriverVer::parse_inf("01/01/2019,12.0.0.0").unwrap(),
        fake::INF_SHA,
    );
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
    assert!(
        fake.changes()
            .iter()
            .any(|c| c.starts_with(&format!("!rollback-driver {instance}"))),
        "{:?}",
        fake.changes()
    );
    assert_eq!(read(&record).unwrap().state, Some(RecordState::Installed));
}

#[test]
fn t_u18_a_cleared_value_is_deleted_from_the_record() {
    // pb7: a row-8 repair of a driverless devnode clears `Previous` and the device's driver path;
    // the journal must not keep the values an earlier row 7 wrote.
    let (mut fake, mut record) = installed();
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    record.values.insert(
        fxvad::value::PREVIOUS.into(),
        RegValue::Sz("oem5.inf;13.0.0.0;2020-01-01".into()),
    );
    let d = fake.devnode_mut(&instance).unwrap();
    d.problem = Some(28);
    d.started = false;
    d.driver = None;
    fake.fail = Some("!install");
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
    assert_eq!(record.values.get(fxvad::value::PREVIOUS), None);
    assert_eq!(
        record.values.get(fxvad::value::DEVICE_DRIVER_INF_PATH),
        None
    );
    let kept = read(&record).unwrap();
    assert_eq!(kept.previous, None);
    assert_eq!(kept.device_driver_inf_path, None);
}

#[test]
fn t_u4_row_8_repairs_crossfxs_device() {
    let (mut fake, mut record) = installed();
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    let d = fake.devnode_mut(&instance).unwrap();
    d.problem = Some(28);
    d.started = false;
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(report.lines.iter().any(|l| l == "setup.action=repair"));
    let d = fake.devnode_mut(&instance).unwrap();
    assert!(d.working());
    assert!(
        !fake
            .changes()
            .iter()
            .any(|c| c.starts_with("!rollback-driver"))
    );
}

#[test]
fn t_u4_row_4_rebuilds_the_record_from_the_tag() {
    let (mut fake, mut record) = installed();
    let original = read(&record).unwrap();
    record.values.clear();
    let decision = decide_on(&mut fake, &record, false);
    assert!(matches!(decision.steps.as_slice(), [Step::Rebuild { .. }]));
    assert_eq!(decision.summary_exit(), Exit::Nothing);
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
    let rebuilt = read(&record).unwrap();
    assert_eq!(rebuilt.record_id, original.record_id);
    assert_eq!(rebuilt.device_instance_id, original.device_instance_id);
    assert_eq!(rebuilt.packages, original.packages);
}

#[test]
fn t_u4_owned_only_never_creates_a_device() {
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let report = install_with(
        &mut fake,
        &mut record,
        &Options {
            owned_only: true,
            ..options()
        },
    );
    assert_eq!(report.exit, Exit::Nothing);
    assert_eq!(fake.changes(), vec!["!outcome 2"]);
    // The setup program's finish page tells this exit 2 from "up to date" (crossfx.iss, which
    // compares with 'none').
    assert_eq!(crate::json::SETUP_ACTION_NONE, "none");
    assert!(
        report.lines.iter().any(|l| l == "setup.action=none"),
        "{:#?}",
        report.lines
    );
}

/// `--owned-only` on CrossFX's working, current device: exit 2 as well, and no
/// `setup.action=none`, so that the finish page says it is up to date (crossfx.iss).
#[test]
fn t_u4_owned_only_on_a_current_device_is_not_none() {
    let (mut fake, mut record) = installed();
    let report = install_with(
        &mut fake,
        &mut record,
        &Options {
            owned_only: true,
            ..options()
        },
    );
    assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
    assert!(
        !report.lines.iter().any(|l| l.starts_with("setup.action=")),
        "{:#?}",
        report.lines
    );
}

#[test]
fn t_u4_e0s_refusals_come_before_any_change() {
    for (case, exit) in [(0, Exit::Refused), (1, Exit::Refused), (2, Exit::TimeLimit)] {
        let mut fake = Fake::new();
        match case {
            0 => fake.elevated = false,
            1 => fake.in_place = false,
            _ => fake.lock_busy = true,
        }
        let mut record = FakeRecord::default();
        assert_eq!(install(&mut fake, &mut record).exit, exit);
        // T-U27 (pb3): a run refused for its token or its place writes nothing at all, not even
        // the outcome; a busy lock is a real time-out of an installed helper, and is recorded.
        let expected: Vec<String> = if case == 2 {
            vec![format!("!outcome {}", exit.code())]
        } else {
            Vec::new()
        };
        assert_eq!(fake.changes(), expected, "case {case}");
        assert!(fake.outcome.is_empty() || case == 2);
        assert!(record.values.is_empty());
    }
}

#[test]
fn t_u27_a_copy_refused_for_its_place_keeps_the_last_outcome() {
    // An exit-30 install, then an elevated copy of the helper run from elsewhere before the
    // restart: the 30 that R11's loss check needs survives.
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Reboot;
    let mut record = FakeRecord::default();
    assert_eq!(install(&mut fake, &mut record).exit, Exit::RestartNeeded);
    let before = fake.outcome.clone();
    fake.in_place = false;
    // A copy elsewhere, against a machine where a change would be decided (a fresh record).
    let mut other = FakeRecord::default();
    fake.devnodes.clear();
    let report = install(&mut fake, &mut other);
    assert_eq!(report.exit, Exit::Refused, "{:#?}", report.lines);
    assert_eq!(
        fake.outcome, before,
        "FxvadOutcome and its time are left as they were"
    );
}

#[test]
fn t_u4_a_record_id_that_is_not_a_guid_is_refused() {
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let report = install_with(
        &mut fake,
        &mut record,
        &Options {
            record_id: Some(r"..\..\x".into()),
            ..options()
        },
    );
    assert_eq!(report.exit, Exit::Refused);
    assert_eq!(fake.changes(), vec!["!outcome 10"]);
}

// ---- T-U18 through the engine ---------------------------------------------------------------------------

#[test]
fn t_u18_a_newer_record_version_survives_an_update() {
    let (mut fake, mut record) = installed();
    record
        .values
        .insert(fxvad::value::RECORD_VERSION.into(), RegValue::Dword(5));
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    let d = fake.devnode_mut(&instance).unwrap();
    d.problem = Some(28);
    d.started = false;
    assert_eq!(install(&mut fake, &mut record).exit, Exit::Changed);
    assert_eq!(
        record.values.get(fxvad::value::RECORD_VERSION),
        Some(&RegValue::Dword(5))
    );
}

// ---- T-U5: remove -------------------------------------------------------------------------------------------

#[test]
fn t_u5_r1_fxsounds_product_keeps_the_device_and_deletes_the_record() {
    for product in [ProductQuery::Installed, ProductQuery::Failed(1610)] {
        let (mut fake, mut record) = installed();
        fake.product = product;
        fake.files.clear();
        let devices_before = fake.devnodes.clone();
        let store_before = fake.store.len();
        let report = remove_with(&mut fake, &mut record, false);
        assert_eq!(report.exit, Exit::FxsoundInstalled, "{:#?}", report.lines);
        assert!(record.values.is_empty(), "the record goes");
        assert_eq!(fake.devnodes, devices_before, "the tagged device stays");
        assert_eq!(fake.store.len(), store_before);
        assert!(fake.changes().is_empty(), "{:?}", fake.changes());
        assert!(report.lines.iter().any(|l| l.contains("ROOT\\MEDIA\\0007")));
        // The uninstaller's text names it from this line (crossfx.iss).
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.as_str() == "setup.kept=ROOT\\MEDIA\\0007"),
            "{:#?}",
            report.lines
        );
        // A later CrossFX finds the device by its tag (row 4) once FxSound is gone.
        fake.product = ProductQuery::NotInstalled;
        assert!(matches!(
            decide_on(&mut fake, &record, false).steps.as_slice(),
            [Step::Rebuild { .. }]
        ));
    }
}

#[test]
fn t_u5_only_a_process_named_fxsound_exe_is_exit_9_and_changes_nothing() {
    let (mut fake, mut record) = installed();
    fake.process = true;
    let values_before = record.values.clone();
    let devices_before = fake.devnodes.clone();
    for dry in [true, false] {
        let report = remove_with(&mut fake, &mut record, dry);
        assert_eq!(report.exit, Exit::FxsoundRunning, "{:#?}", report.lines);
        assert_eq!(Exit::FxsoundRunning.code(), 9);
        assert_eq!(record.values, values_before, "the record stays");
        assert_eq!(fake.devnodes, devices_before, "the device stays");
        assert!(fake.changes().is_empty());
        assert!(!fake.calls.contains(&"begin".to_owned()));
    }
    // forget and rollback keep everything too.
    let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
    let report = engine::forget(&mut fake, &mut record, &deadline, &options());
    assert_eq!(report.exit, Exit::FxsoundRunning);
    assert_eq!(record.values, values_before);
    // With the program closed, R2 onwards removes it.
    fake.process = false;
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(crossfx_devnodes(&fake).is_empty());
}

#[test]
fn t_u5_neither_removes_the_device_its_package_and_the_record() {
    let (mut fake, mut record) = installed();
    let dry = remove_with(&mut fake, &mut record, true);
    assert_eq!(dry.exit, Exit::Changed);
    assert!(fake.changes().is_empty(), "the dry run changes nothing");
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    let changes: Vec<String> = fake
        .changes()
        .iter()
        .map(|c| c.split(' ').next().unwrap().to_owned())
        .collect();
    assert_eq!(
        changes,
        ["!declined", "!uninstall-device", "!uninstall-package"]
    );
    assert!(crossfx_devnodes(&fake).is_empty());
    assert!(fake.store.is_empty());
    assert!(record.values.is_empty());
    // Nothing left: R2.
    assert_eq!(
        remove_with(&mut fake, &mut record, false).exit,
        Exit::Nothing
    );
}

#[test]
fn t_u5_the_shared_device_signal_is_exit_4_on_the_dry_run() {
    for change in ["date", "inf"] {
        let (mut fake, mut record) = installed();
        let instance = read(&record).unwrap().device_instance_id.unwrap();
        let d = fake.devnode_mut(&instance).unwrap();
        if change == "date" {
            d.install_date = Some(d.install_date.unwrap() + 1);
        } else {
            d.driver.as_mut().unwrap().inf_path = "oem77.inf".into();
        }
        assert_eq!(
            remove_with(&mut fake, &mut record, true).exit,
            Exit::SharedDevice
        );
        assert!(fake.changes().is_empty());
    }
}

/// Review C, e15-2 and DRV-A3: a CrossFX that runs in a session nobody is at (another account's,
/// after fast user switching) plays through the device, so both `remove` and `remove --dry-run`
/// keep it with exit 15 (distinct from exit 4, a foreign driver on CrossFX's device); the setup
/// program's uninstaller and the `.msi`'s command line both answer with `forget`.
#[test]
fn t_u5_a_crossfx_in_a_session_nobody_is_at_is_exit_15_and_keeps_the_device() {
    let (mut fake, mut record) = installed();
    // Nobody elsewhere: R2 as before.
    let report = remove_with(&mut fake, &mut record, true);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(fake.calls.contains(&"crossfx".to_owned()));
    fake.calls.clear();
    fake.crossfx_unattended = true;
    let values_before = record.values.clone();
    let devices_before = fake.devnodes.clone();
    let report = remove_with(&mut fake, &mut record, true);
    assert_eq!(report.exit, Exit::Unattended, "{:#?}", report.lines);
    assert_eq!(report.exit.code(), 15);
    assert!(report.lines.iter().any(|l| l.contains("R2d")));
    assert_eq!(record.values, values_before, "a dry run changes nothing");
    assert_eq!(fake.devnodes, devices_before);
    assert!(fake.changes().is_empty(), "{:?}", fake.changes());
    // A real `remove` refuses too, before writing the marker or touching anything.
    fake.calls.clear();
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::Unattended, "{:#?}", report.lines);
    assert_eq!(record.values, values_before, "remove changes nothing");
    assert_eq!(fake.devnodes, devices_before);
    assert!(fake.changes().is_empty(), "{:?}", fake.changes());
    assert!(
        !fake.declined,
        "no decline is recorded for an unattended session"
    );
    // What both installers then run: forget keeps the device, tagged, and drops the record.
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
    let report = engine::forget(&mut fake, &mut record, &deadline, &options());
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(record.values.is_empty());
    assert!(fake.devnode_mut(&instance).is_some_and(|d| d.present));
    assert!(!fake.changes().iter().any(|c| c.starts_with("!uninstall")));
}

#[test]
fn t_u5_the_session_question_is_asked_only_where_a_device_is_crossfxs_to_remove() {
    // R1 (FxSound's product), exit 9 (only its process), a device another installer has driven
    // since (R2b, which says exit 4 already), and nothing of CrossFX's: none looks at the sessions.
    let (mut fake, mut record) = installed();
    fake.crossfx_unattended = true;
    fake.product = ProductQuery::Installed;
    assert_eq!(
        remove_with(&mut fake, &mut record, true).exit,
        Exit::FxsoundInstalled
    );
    assert!(
        !fake.calls.contains(&"crossfx".to_owned()),
        "R1 does not look at the sessions: {:?}",
        fake.calls
    );
    fake.product = ProductQuery::NotInstalled;
    fake.process = true;
    assert_eq!(
        remove_with(&mut fake, &mut record, true).exit,
        Exit::FxsoundRunning
    );
    assert!(
        !fake.calls.contains(&"crossfx".to_owned()),
        "exit 9 does not look at the sessions: {:?}",
        fake.calls
    );
    fake.process = false;
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    let d = fake.devnode_mut(&instance).unwrap();
    d.install_date = Some(d.install_date.unwrap() + 1);
    assert_eq!(
        remove_with(&mut fake, &mut record, true).exit,
        Exit::Unattended,
        "unattended wins over a shared device: the device is kept"
    );
    let mut clean = Fake::new();
    clean.crossfx_unattended = true;
    let mut empty = FakeRecord::default();
    assert_eq!(
        remove_with(&mut clean, &mut empty, true).exit,
        Exit::Nothing
    );
    assert!(!clean.calls.contains(&"crossfx".to_owned()));
    // Without another installer's driver, the dry run says the new exit 15, not 4.
    let (mut fake2, mut record2) = installed();
    let instance2 = read(&record2).unwrap().device_instance_id.unwrap();
    let d2 = fake2.devnode_mut(&instance2).unwrap();
    d2.install_date = Some(d2.install_date.unwrap() + 1);
    fake2.crossfx_unattended = true;
    assert_eq!(
        remove_with(&mut fake2, &mut record2, true).exit,
        Exit::Unattended
    );
    fake2.crossfx_unattended = false;
    assert_eq!(
        remove_with(&mut fake2, &mut record2, true).exit,
        Exit::SharedDevice
    );
    // And the real remove of a shared device without another session still works (the
    // user's explicit Yes after the question).
    let report = remove_with(&mut fake2, &mut record2, false);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
}

#[test]
fn t_u5_a_crossfx_that_is_the_users_own_or_active_is_not_unattended() {
    use crate::facts::crossfx_in_an_unattended_session as unattended;
    // Session 1 is where the user sits (active), 2 is another account that switched away
    // (disconnected), 0 is services.
    let active = |id: u32| match id {
        1 => Some(true),
        0 | 2 => Some(false),
        _ => None,
    };
    // No CrossFX at all.
    assert!(!unattended(Some(1), [], active));
    // The helper's own session, whatever its state: the setup program's own copies, which its
    // uninstaller closes (and the .msi's, in session 0, which Windows Installer does).
    assert!(!unattended(Some(1), [Some(1)], active));
    assert!(!unattended(Some(0), [Some(0), Some(0)], active));
    assert!(!unattended(Some(2), [Some(2)], active));
    // The .msi's helper (session 0): the user's active session is not unattended, the account
    // that switched away is.
    assert!(!unattended(Some(0), [Some(1)], active));
    assert!(unattended(Some(0), [Some(1), Some(2)], active));
    assert!(unattended(Some(0), [Some(2)], active));
    // The setup program's helper, in session 1: another account's disconnected session counts, and
    // so does services' session 0.
    assert!(unattended(Some(1), [Some(1), Some(2)], active));
    assert!(unattended(Some(1), [Some(0)], active));
    // Where Windows does not say - a process without a session, a session the list lacks, the
    // helper's own session or the list itself - the device stays.
    assert!(unattended(Some(1), [None], active));
    assert!(unattended(Some(1), [Some(7)], active));
    assert!(unattended(None, [Some(2)], active));
    assert!(unattended(Some(1), [Some(1), Some(2)], |_| None));
    assert!(!unattended(Some(1), [Some(1)], |_| None));
}

#[test]
fn t_u5_a_package_whose_bytes_differ_is_never_deleted() {
    let (mut fake, mut record) = installed();
    // The name now holds another vendor's package.
    fake.store[0].inf_sha = "7".repeat(64);
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::Changed);
    assert!(
        !fake
            .changes()
            .iter()
            .any(|c| c.starts_with("!uninstall-package"))
    );
    assert_eq!(fake.store.len(), 1);
    assert!(report.lines.iter().any(|l| l.contains("kept")));
    // The catalog differing keeps it as well.
    let (mut fake, mut record) = installed();
    fake.store[0].cat_sha = "6".repeat(64);
    let _ = remove_with(&mut fake, &mut record, false);
    assert_eq!(fake.store.len(), 1);
}

#[test]
fn t_u5_never_a_device_crossfx_does_not_own() {
    let (mut fake, mut record) = installed();
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    // CrossFX's device went; another program's FxSound device took the same instance id.
    fake.devnodes.clear();
    fake.add_other(&instance, true);
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(
        !fake
            .changes()
            .iter()
            .any(|c| c.starts_with("!uninstall-device"))
    );
    assert_eq!(fake.devnodes.len(), 1);
    assert!(record.values.is_empty());
}

#[test]
fn t_u5_a_tag_without_a_record_is_rebuilt_then_removed() {
    let (mut fake, mut record) = installed();
    record.values.clear();
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(crossfx_devnodes(&fake).is_empty());
    assert!(record.values.is_empty());
}

#[test]
fn t_u5_r1b_refusals_after_r1() {
    let (mut fake, mut record) = installed();
    fake.elevated = false;
    assert_eq!(
        remove_with(&mut fake, &mut record, false).exit,
        Exit::Refused
    );
    assert!(fake.changes().is_empty());
    // The dry run needs no elevation.
    assert_eq!(
        remove_with(&mut fake, &mut record, true).exit,
        Exit::Changed
    );
    fake.native = Arch::Arm64;
    assert_eq!(
        remove_with(&mut fake, &mut record, false).exit,
        Exit::WrongArch
    );
}

#[test]
fn t_u5_decide_remove_on_its_own() {
    let (mut fake, record) = installed();
    let f = facts(&mut fake, &record);
    assert!(matches!(
        decide::decide_remove(&f),
        RemovePlan::Remove { shared: false, .. }
    ));
    let mut process = f.clone();
    process.fxsound.process = true;
    assert_eq!(decide::decide_remove(&process), RemovePlan::FxsoundRunning);
    assert_eq!(
        decide::decide_remove(&process).dry_run_exit(),
        Exit::FxsoundRunning
    );
}

#[test]
fn forget_keeps_the_device_and_marks_its_tag() {
    let (mut fake, mut record) = installed();
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
    let report = engine::forget(&mut fake, &mut record, &deadline, &options());
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(record.values.is_empty());
    let d = fake.devnode_mut(&instance).unwrap();
    let TagState::Read(tag) = &d.tag else {
        panic!("tagged")
    };
    assert!(
        tag.kept_at_uninstall
            .as_deref()
            .is_some_and(|t| t.starts_with("kept at uninstall "))
    );
    assert!(!fake.changes().iter().any(|c| c.starts_with("!uninstall")));
}

// ---- T-U25: rollback --record-id ------------------------------------------------------------------------------

fn rollback(fake: &mut Fake, record: &mut FakeRecord, id: &str) -> Report {
    let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
    let options = Options {
        record_id: Some(id.into()),
        ..options()
    };
    engine::rollback(fake, record, &deadline, &options)
}

#[test]
fn t_u25_rollback_undoes_only_the_matching_run() {
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let run = Options {
        record_id: Some(RUN_ID.into()),
        ..options()
    };
    assert_eq!(
        install_with(&mut fake, &mut record, &run).exit,
        Exit::Changed
    );
    fake.calls.clear();
    // Another id: nothing.
    let other = rollback(
        &mut fake,
        &mut record,
        "{BBBBBBBB-0000-4000-8000-000000000002}",
    );
    assert_eq!(other.exit, Exit::Nothing);
    assert!(fake.changes().is_empty());
    assert!(!record.values.is_empty());
    // The run's id, in any case: the devnode, the package and the record go.
    let report = rollback(&mut fake, &mut record, &RUN_ID.to_ascii_lowercase());
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(crossfx_devnodes(&fake).is_empty());
    assert!(fake.store.is_empty());
    assert!(record.values.is_empty());
    // Again: nothing is left of it.
    assert_eq!(rollback(&mut fake, &mut record, RUN_ID).exit, Exit::Nothing);
}

/// An incomplete rollback keeps the record too, and the same rollback, run again, finishes it.
#[test]
fn t_u25_an_incomplete_rollback_keeps_the_record_for_the_next_try() {
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let run = Options {
        record_id: Some(RUN_ID.into()),
        ..options()
    };
    install_with(&mut fake, &mut record, &run);
    fake.calls.clear();
    fake.fail = Some("!uninstall-device");
    let first = rollback(&mut fake, &mut record, RUN_ID);
    assert_eq!(first.exit, Exit::RollbackIncomplete, "{:#?}", first.lines);
    assert!(read(&record).is_some(), "{:#?}", first.lines);
    assert_eq!(crossfx_devnodes(&fake).len(), 1, "the device stayed");
    fake.fail = None;
    let second = rollback(&mut fake, &mut record, RUN_ID);
    assert_eq!(second.exit, Exit::Changed, "{:#?}", second.lines);
    assert!(crossfx_devnodes(&fake).is_empty());
    assert!(fake.store.is_empty());
    assert!(record.values.is_empty());
}

#[test]
fn t_u25_rollback_never_runs_while_fxsound_is_installed_or_with_a_bad_id() {
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let run = Options {
        record_id: Some(RUN_ID.into()),
        ..options()
    };
    install_with(&mut fake, &mut record, &run);
    fake.calls.clear();
    fake.product = ProductQuery::Installed;
    assert_eq!(
        rollback(&mut fake, &mut record, RUN_ID).exit,
        Exit::FxsoundInstalled
    );
    fake.product = ProductQuery::NotInstalled;
    assert_eq!(
        rollback(&mut fake, &mut record, "not-a-guid").exit,
        Exit::Nothing
    );
    assert!(fake.changes().is_empty());
    assert!(!crossfx_devnodes(&fake).is_empty());
}

#[test]
fn t_u25_an_update_run_keeps_the_old_record_id_so_its_rollback_id_matches_nothing() {
    let (mut fake, mut record) = installed();
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    let d = fake.devnode_mut(&instance).unwrap();
    d.problem = Some(28);
    d.started = false;
    let run = Options {
        owned_only: true,
        record_id: Some(RUN_ID.into()),
        ..options()
    };
    assert_eq!(
        install_with(&mut fake, &mut record, &run).exit,
        Exit::Changed
    );
    assert_eq!(rollback(&mut fake, &mut record, RUN_ID).exit, Exit::Nothing);
    assert_eq!(crossfx_devnodes(&fake).len(), 1);
}

// ---- T-U27, T-U29: the outcome on every exit ----------------------------------------------------------------

#[test]
fn t_u27_t_u29_the_outcome_is_written_on_every_install_exit_at_the_runs_end() {
    type Setup = Box<dyn Fn(&mut Fake, &mut FakeRecord)>;
    let scenarios: Vec<(Exit, Setup)> = vec![
        (Exit::Changed, Box::new(|_, _| {})),
        (
            Exit::FxsoundInstalled,
            Box::new(|f, _| f.product = ProductQuery::Installed),
        ),
        (Exit::WrongArch, Box::new(|f, _| f.native = Arch::Arm64)),
        (
            Exit::OtherWorking,
            Box::new(|f, _| f.add_other(r"ROOT\MEDIA\0000", true)),
        ),
        (
            Exit::OtherNotWorking,
            Box::new(|f, _| f.add_other(r"ROOT\MEDIA\0000", false)),
        ),
        (Exit::PackageDamaged, Box::new(|f, _| f.files.clear())),
        (Exit::TimeLimit, Box::new(|f, _| f.slow = Some("!create"))),
        (
            Exit::Failed,
            Box::new(|f, _| f.install_ends = InstallEnds::Code10),
        ),
        (
            Exit::RollbackIncomplete,
            Box::new(|f, _| {
                f.install_ends = InstallEnds::Code10;
                f.fail = Some("!uninstall-device");
            }),
        ),
        (
            Exit::RestartNeeded,
            Box::new(|f, _| f.install_ends = InstallEnds::Reboot),
        ),
    ];
    for (expected, setup) in scenarios {
        let mut fake = Fake::new();
        let mut record = FakeRecord::default();
        setup(&mut fake, &mut record);
        let start = fake.now;
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, expected, "{:#?}", report.lines);
        assert_eq!(fake.outcome.len(), 1, "{expected:?}: written once");
        let (code, time) = fake.outcome[0];
        assert_eq!(code, u32::from(expected.code()));
        assert!(
            time >= start,
            "{expected:?}: never older than the run's start"
        );
        assert_eq!(
            fake.changes().last().map(String::as_str),
            Some(format!("!outcome {code}").as_str()),
            "{expected:?}: at the end of the run"
        );
        // The app's reading of it (entry 3's `install_failed`).
        let failed = fxvad::install_failed(Some(code)).is_some();
        assert_eq!(
            failed,
            matches!(
                expected,
                Exit::PackageDamaged | Exit::TimeLimit | Exit::Failed | Exit::RollbackIncomplete
            ),
            "{expected:?}"
        );
    }
}

#[test]
fn t_u27_only_install_writes_the_outcome() {
    let (mut fake, mut record) = installed();
    let _ = remove_with(&mut fake, &mut record, true);
    let _ = remove_with(&mut fake, &mut record, false);
    assert!(fake.outcome.is_empty());
}

// ---- T-I1, the fake half: plan changes nothing ------------------------------------------------------------------

#[test]
fn t_i1_plan_reads_and_changes_nothing() {
    for state in 0..3 {
        let (mut fake, mut record) = installed();
        match state {
            0 => {}
            1 => {
                record.values.insert(
                    fxvad::value::STATE.into(),
                    RegValue::Sz("Installing".into()),
                );
            }
            _ => {
                record.values.clear();
                fake.devnodes.clear();
            }
        }
        let values = record.values.clone();
        let devnodes = fake.devnodes.clone();
        let store = fake.store.len();
        let (facts, decision) = engine::plan(&mut fake, &record, false).expect("plan");
        assert!(fake.changes().is_empty(), "{:?}", fake.changes());
        assert!(
            !fake.calls.contains(&"begin".to_owned()),
            "plan needs no elevation"
        );
        assert_eq!(record.values, values);
        assert_eq!(fake.devnodes, devnodes);
        assert_eq!(fake.store.len(), store);
        let json = crate::json::plan(&facts, &decision, "CrossFX 1.1.0");
        for key in [
            "helper",
            "fxsound",
            "native",
            "platform",
            "bundled",
            "source",
            "version_that_binds",
            "devnodes",
            "staged",
            "record",
            "decision",
            "last_run",
        ] {
            assert!(json.get(key).is_some(), "{key}");
        }
        assert_eq!(json["bundled"], "03/17/2021,14.1.0.0");
        assert_eq!(json["source"]["commit"], fxvad::SOURCE_COMMIT);
        assert_eq!(
            json["decision"]["exit"],
            u64::from(decision.summary_exit().code())
        );
    }
}

/// The lines the setup program's driver page reads from plain `plan --summary` (crossfx.iss,
/// `PlanValue`; rev 2 §3.4.1): the version that will bind, and another program's device by its
/// problem code, driver and instance id — never CrossFX's own.
#[test]
fn the_plan_gives_the_setup_its_lines() {
    let mut fake = Fake::new();
    let record = FakeRecord::default();
    let lines = crate::json::setup_lines(&facts(&mut fake, &record));
    assert_eq!(lines, ["setup.binds=14.1.0.0, 2021-03-17"]);

    let mut fake = Fake::new();
    fake.add_other(r"ROOT\MEDIA\0007", false);
    let lines = crate::json::setup_lines(&facts(&mut fake, &record));
    assert_eq!(
        lines,
        [
            "setup.binds=14.1.0.0, 2021-03-17",
            r"setup.other=10|14.1.0.0, 2021-03-17|ROOT\MEDIA\0007",
        ]
    );
    let d = &mut fake.devnodes[0];
    d.driver = None;
    d.problem = None;
    d.started = true;
    let lines = crate::json::setup_lines(&facts(&mut fake, &record));
    assert_eq!(lines[1], r"setup.other=||ROOT\MEDIA\0007");

    let (mut fake, record) = installed();
    let lines = crate::json::setup_lines(&facts(&mut fake, &record));
    assert!(
        lines.iter().all(|l| !l.starts_with("setup.other=")),
        "{lines:?}"
    );
}

#[test]
fn the_plan_json_names_crossfxs_device_and_its_record() {
    let (mut fake, record) = installed();
    let (facts, decision) = engine::plan(&mut fake, &record, false).unwrap();
    let json = crate::json::plan(&facts, &decision, "CrossFX 1.1.0");
    assert_eq!(json["devnodes"][0]["ownership"], "crossfx");
    assert_eq!(json["devnodes"][0]["hardware_id"], fxvad::HARDWARE_ID);
    assert_eq!(json["record"]["state"], "Installed");
    assert_eq!(json["decision"]["row"], 6);
    // D28: the first install put every role Windows moved back (T-M1 reads this block).
    assert_eq!(json["last_run"]["defaults_restore"], "done");
    assert_eq!(json["last_run"]["defaults_user"], fake::OWNER_SID);
    let all = ["console", "multimedia", "communications"];
    assert_eq!(json["last_run"]["defaults_moved"], serde_json::json!(all));
    assert_eq!(
        json["last_run"]["defaults_restored"],
        serde_json::json!(all)
    );
    assert_eq!(
        json["last_run"]["defaults_before"],
        serde_json::json!([
            format!("console={}", fake::SPEAKERS),
            format!("multimedia={}", fake::SPEAKERS),
            format!("communications={}", fake::HEADSET),
        ])
    );
}

// ---- the record's and the tag's formats are crossfx-core's -----------------------------------------------------

#[test]
fn the_helper_writes_only_the_records_known_values() {
    let (_, record) = installed();
    for name in record.values.keys() {
        assert!(fxvad::RECORD_VALUE_NAMES.contains(&name.as_str()), "{name}");
    }
    // And the tag only its known pids.
    let tag = TagData::created("{x}", "CrossFX 1.1.0", 1, fake::INF_SHA, "x64");
    for (pid, _) in tag.to_properties() {
        assert!((tag_pid::RECORD_ID..=tag_pid::KEPT_AT_UNINSTALL).contains(&pid));
    }
}

#[test]
fn the_engine_constants_are_rev_2s() {
    assert_eq!(engine::INSTALL_LIMIT, Duration::from_secs(180));
    assert_eq!(engine::REMOVE_LIMIT, Duration::from_secs(120));
    assert_eq!(engine::ENDPOINT_WAIT, Duration::from_secs(30));
    assert!(engine::is_guid(RUN_ID));
    assert!(!engine::is_guid("AAAAAAAA-0000-4000-8000-000000000001"));
}

// ---- T-U32: the first defaults (D28) ----

mod first_defaults;

// ---- fix round 1 of wave 2: two runs at once, interrupted installs met by remove, restarts ----

mod races_and_restarts;

// ---- the CI-only parts (rev 2 section 6.3): T-C5's faults, T-C0's acceptance, T-C6's guards ----

mod ci_parts;

// ---- 1.2.0: FxvadDeclined, the user's removal/decline marker the installers and app read ----

mod declined_marker {
    use super::*;

    #[test]
    fn a_successful_remove_sets_the_declined_marker_before_the_removal_and_install_clears_it() {
        let (mut fake, mut record) = installed();
        assert!(!fake.declined);
        let report = remove_with(&mut fake, &mut record, false);
        assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
        assert!(fake.declined, "the removal records the user's choice");
        let changes = fake.changes();
        let marker = changes
            .iter()
            .position(|c| c == "!declined 1")
            .expect("the marker is written");
        let removed = changes
            .iter()
            .position(|c| c.starts_with("!uninstall-device"))
            .expect("the device is removed");
        assert!(
            marker < removed,
            "the marker goes in before removal: {changes:?}"
        );

        // An explicit install empties the marker again, before it changes the device.
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
        assert!(!fake.declined, "the successful install clears the marker");
        let changes = fake.changes();
        let cleared = changes
            .iter()
            .position(|c| c == "!declined 0")
            .expect("the marker is cleared");
        let staged = changes
            .iter()
            .position(|c| c.starts_with("!stage"))
            .expect("the package is staged");
        assert!(
            cleared < staged,
            "the marker is cleared before install: {changes:?}"
        );
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.contains("declined marker is cleared"))
        );
    }

    #[test]
    fn a_dry_run_and_forget_leave_the_marker_alone() {
        let (mut fake, mut record) = installed();
        let dry = remove_with(&mut fake, &mut record, true);
        assert_eq!(dry.exit, Exit::Changed);
        assert!(!fake.declined, "a dry run changes nothing");
        assert!(!fake.changes().iter().any(|c| c.starts_with("!declined")));

        // `forget` keeps the device; it does not record a removal.
        let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
        let _report = engine::forget(&mut fake, &mut record, &deadline, &options());
        assert!(!fake.declined);
        assert!(!fake.changes().iter().any(|c| c.starts_with("!declined")));
    }

    #[test]
    fn a_failed_install_keeps_the_declined_marker() {
        let mut fake = Fake::new();
        fake.declined = true;
        fake.fail = Some("!stage");
        let mut record = FakeRecord::default();
        let report = install(&mut fake, &mut record);
        assert!(
            !matches!(report.exit, Exit::Changed | Exit::RestartNeeded),
            "{:#?}",
            report.lines
        );
        assert!(fake.declined, "only a successful install clears the marker");
        let changes = fake.changes();
        assert!(changes.contains(&"!declined 0".to_owned()), "{changes:?}");
        assert_eq!(
            changes
                .iter()
                .rev()
                .find(|c| c.starts_with("!declined"))
                .map(String::as_str),
            Some("!declined 1"),
            "the marker is put back after the failure: {changes:?}"
        );
        assert!(record.values.is_empty());
    }

    #[test]
    fn a_failed_marker_clear_aborts_an_install_before_any_change() {
        let mut fake = Fake::new();
        fake.declined = true;
        fake.fail = Some("!declined");
        let mut record = FakeRecord::default();
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
        assert!(fake.declined, "the marker alone stays");
        assert!(
            fake.changes()
                .iter()
                .all(|c| c == "!declined 0" || c == "!outcome 20"),
            "no install change: {:?}",
            fake.changes()
        );
        assert!(record.values.is_empty());
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.contains("declined marker could not be changed")),
            "{:#?}",
            report.lines
        );

        // Row 6 (driver already current): the failed clear is a failure too, with the driver
        // left as it was.
        let (mut fake, mut record) = installed();
        fake.declined = true;
        fake.fail = Some("!declined");
        fake.calls.clear();
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
        assert!(fake.declined);
        assert_eq!(crossfx_devnodes(&fake).len(), 1);
        assert!(
            fake.changes()
                .iter()
                .all(|c| c.starts_with("!declined") || c == "!outcome 20"),
            "{:?}",
            fake.changes()
        );
    }

    #[test]
    fn a_failed_marker_write_aborts_a_remove_before_any_change() {
        let (mut fake, mut record) = installed();
        fake.fail = Some("!declined");
        let values_before = record.values.clone();
        let devices_before = fake.devnodes.clone();
        let report = remove_with(&mut fake, &mut record, false);
        assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
        assert!(!fake.declined);
        assert_eq!(record.values, values_before);
        assert_eq!(fake.devnodes, devices_before);
        assert!(
            fake.changes()
                .iter()
                .all(|c| !c.starts_with("!uninstall") && !c.starts_with("!remove")),
            "{:?}",
            fake.changes()
        );
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.contains("declined marker could not be changed")),
            "{:#?}",
            report.lines
        );
    }

    #[test]
    fn a_failed_remove_after_the_marker_write_puts_the_marker_back() {
        let (mut fake, mut record) = installed();
        let instance = read(&record).unwrap().device_instance_id.unwrap();
        fake.fail = Some("!uninstall-device");
        let report = remove_with(&mut fake, &mut record, false);
        assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
        assert!(
            !fake.declined,
            "nothing was removed, so the decline is not recorded"
        );
        let changes = fake.changes();
        assert!(changes.contains(&"!declined 1".to_owned()), "{changes:?}");
        assert!(
            changes.last().is_some_and(|c| c == "!declined 0"),
            "{changes:?}"
        );
        assert!(fake.devnode_mut(&instance).is_some_and(|d| d.present));
    }

    /// The device is gone but the run ends in a failure further on: the user's choice stays
    /// recorded, or the next upgrade would install the driver again.
    #[test]
    fn a_removal_that_fails_after_the_device_is_gone_keeps_the_decline() {
        let (mut fake, mut record) = installed();
        let instance = read(&record).unwrap().device_instance_id.unwrap();
        record.fail_remove_key = true;
        let report = remove_with(&mut fake, &mut record, false);
        assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
        assert!(fake.devnode_mut(&instance).is_none_or(|d| !d.present));
        assert!(fake.declined, "{:#?}", report.lines);
    }

    #[test]
    fn row_six_clears_a_stale_marker_on_nothing_but_row_eleven_keeps_the_decline() {
        // Row 6: current driver, stale declined marker from a removal that left it or an older
        // build; an explicit install clears it even though nothing else changes (exit 2).
        let (mut fake, mut record) = installed();
        fake.declined = true;
        fake.calls.clear();
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
        assert!(!fake.declined, "row 6 clears the stale marker");
        assert!(fake.changes().iter().any(|c| c == "!declined 0"));
        assert!(fake.changes().iter().any(|c| c == "!outcome 2"));

        // Row 11: --owned-only with nothing of CrossFX's is not an install; the user's decline
        // stays.
        let mut fake = Fake::new();
        fake.declined = true;
        let mut record = FakeRecord::default();
        let report = install_with(
            &mut fake,
            &mut record,
            &Options {
                owned_only: true,
                ..options()
            },
        );
        assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
        assert!(fake.declined, "row 11 never clears the user's decline");
        assert!(!fake.changes().iter().any(|c| c.starts_with("!declined")));
        assert!(report.lines.iter().any(|l| l == "setup.action=none"));
    }

    #[test]
    fn row_six_takes_the_change_guard_and_writes_nothing_out_of_place_or_unelevated() {
        // Row 6 is "nothing to do", but clearing a stale marker is an HKLM write and the outcome
        // is written too: both need E0's guard. A copy elsewhere (even elevated) and an
        // unelevated run keep the row's exit, change nothing and write no outcome.
        for declined in [false, true] {
            for (case, elevated, in_place) in
                [("out of place", true, false), ("unelevated", false, true)]
            {
                let (mut fake, mut record) = installed();
                fake.declined = declined;
                fake.elevated = elevated;
                fake.in_place = in_place;
                fake.calls.clear();
                let report = install(&mut fake, &mut record);
                assert_eq!(
                    report.exit,
                    Exit::Nothing,
                    "{case}, declined {declined}: {:#?}",
                    report.lines
                );
                assert_eq!(fake.declined, declined, "{case}: the marker is left");
                assert!(
                    fake.changes().is_empty(),
                    "{case}, declined {declined}: {:?}",
                    fake.changes()
                );
                assert!(
                    fake.outcome.is_empty(),
                    "{case}, declined {declined}: no outcome"
                );
                assert!(
                    report.lines.iter().any(|l| l.contains("refused")),
                    "{case}, declined {declined}: the refusal is logged: {:#?}",
                    report.lines
                );
            }
        }

        // The installed, elevated, in-place row 6 takes the lock before it writes the marker (or
        // the outcome when no marker needs clearing).
        let (mut fake, mut record) = installed();
        fake.declined = true;
        fake.calls.clear();
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
        assert!(!fake.declined, "row 6 clears the stale marker");
        let begin = fake
            .calls
            .iter()
            .position(|c| c == "begin")
            .expect("row 6 takes the single-run guard");
        let clear = fake
            .calls
            .iter()
            .position(|c| c == "!declined 0")
            .expect("the marker is cleared");
        assert!(begin < clear, "{:?}", fake.calls);

        let (mut fake, mut record) = installed();
        fake.calls.clear();
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
        assert_eq!(fake.changes(), vec!["!outcome 2"]);
        let begin = fake
            .calls
            .iter()
            .position(|c| c == "begin")
            .expect("row 6 takes the single-run guard");
        let outcome = fake
            .calls
            .iter()
            .position(|c| c == "!outcome 2")
            .expect("the outcome is written");
        assert!(begin < outcome, "{:?}", fake.calls);
    }

    #[test]
    fn the_marker_constant_is_the_installers_value() {
        assert_eq!(crossfx_core::fxvad::FXVAD_DECLINED, "FxvadDeclined");
    }
}
