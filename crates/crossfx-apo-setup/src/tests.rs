//! The helper's tests on `FakeOs` (T-A5, rev 4 R4-D41 plus the review corrections): eligibility
//! rows, the from-installer table, register/repair, the two-phase remove/unhook, rollback by run
//! id, crash recovery, write failures and their reverts, the copy bound, the restart policy, the
//! plan/status no-write rule and the CLI's refusals. Nothing here touches the real registry,
//! services, devices or the file system.

use std::time::Duration;

use crossfx_core::apo::MODE_DEFAULT;
use crossfx_hardening::Refusal;
use crossfx_hardening::deadline::{Deadline, SystemClock};
use crossfx_hardening::lock::LockError;

use crate::cli::{self, Command};
use crate::decide::{
    self, APO_DEFAULT_ON, CLSID, DriverOutcome, FromInstallerAction, FromInstallerInput,
    PKEY_COMPOSITE_EFX, SavedAudioMode, decide_from_installer,
};
use crate::engine::{self, Options, VERSION, plan, validate_journal};
use crate::exit::Exit;
use crate::fake::{FakeOs, bare_endpoint};
use crate::os::{
    ComState, EndpointEntry, EngineState, FxValue, JOURNAL_SCHEMA, Journal, NativeArch,
    OUTCOME_FAILED, OUTCOME_NOTHING, OUTCOME_PARTIAL, OUTCOME_PENDING_REMOVAL, OUTCOME_REGISTERED,
    OUTCOME_REMOVED, OUTCOME_ROLLED_BACK, Stage, com_matches, desired_com_state,
};

const GUID_A: &str = "{11111111-1111-4111-8111-111111111111}";
const GUID_B: &str = "{22222222-2222-4222-8222-222222222222}";
const VENDOR: &str = "{AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA}";
const OTHER: &str = "{BBBBBBBB-BBBB-4BBB-8BBB-BBBBBBBBBBBB}";
const SID1: &str = "S-1-5-21-1001";
const SID2: &str = "S-1-5-21-2002";
const RUN_A: &str = "AAAA1111-1111-4111-8111-111111111111";
const RUN_B: &str = "BBBB2222-2222-4222-8222-222222222222";
type EpCase = (&'static str, Box<dyn Fn(&mut crate::os::EndpointSnapshot)>);
type FakeCase = (&'static str, Box<dyn Fn(&mut FakeOs)>);

fn deadline() -> Deadline<SystemClock> {
    Deadline::starting_now(Duration::from_secs(60))
}

fn reg_opts() -> Options {
    Options {
        apo_default_on: true,
        ..Options::default()
    }
}

fn register(fake: &mut FakeOs, options: &Options) -> engine::Report {
    engine::register(fake, &deadline(), options)
}

fn repair(fake: &mut FakeOs, options: &Options) -> engine::Report {
    engine::repair(fake, &deadline(), options)
}

fn remove(fake: &mut FakeOs, options: &Options) -> engine::Report {
    engine::remove(fake, &deadline(), options)
}

fn unhook(fake: &mut FakeOs, options: &Options) -> engine::Report {
    engine::unhook(fake, &deadline(), options)
}

fn opts_repair(restart_audio: bool, no_restart: bool) -> Options {
    Options {
        restart_audio,
        no_restart,
        apo_default_on: true,
        ..Options::default()
    }
}

fn opts_remove(restart_audio: bool, no_restart: bool) -> Options {
    Options {
        restart_audio,
        no_restart,
        apo_default_on: true,
        ..Options::default()
    }
}

fn opts_unhook(record_id: Option<&str>, restart_audio: bool, no_restart: bool) -> Options {
    Options {
        record_id: record_id.map(str::to_owned),
        restart_audio,
        no_restart,
        apo_default_on: true,
        ..Options::default()
    }
}

fn from_installer_options(outcome: DriverOutcome, default_on: bool) -> Options {
    Options {
        from_installer: true,
        driver_outcome: outcome,
        apo_default_on: default_on,
        ..Options::default()
    }
}

fn one_endpoint_fake() -> FakeOs {
    let mut fake = FakeOs::default();
    fake.endpoints.push(bare_endpoint(GUID_A));
    fake
}

fn log_count(fake: &FakeOs, call: &str) -> usize {
    fake.log
        .iter()
        .filter(|entry| entry.split(':').next() == Some(call))
        .count()
}

fn mutated_system(fake: &FakeOs) -> bool {
    log_count(fake, "write_state") > 0
        || log_count(fake, "write_journal") > 0
        || log_count(fake, "write_com") > 0
        || log_count(fake, "set_composite") > 0
        || log_count(fake, "set_modes") > 0
        || log_count(fake, "ensure_context_keys") > 0
        || log_count(fake, "delete_state") > 0
        || log_count(fake, "delete_journal") > 0
        || log_count(fake, "remove_com") > 0
        || log_count(fake, "delete_composite") > 0
        || log_count(fake, "delete_modes") > 0
        || log_count(fake, "delete_context_keys") > 0
        || log_count(fake, "restart_audiosrv") > 0
}

// -------------------------------------------------------------------------------------------------
// plan / status
// -------------------------------------------------------------------------------------------------

#[test]
fn plan_is_read_only_same_model_and_carries_the_contract_keys() {
    let mut fake = one_endpoint_fake();
    fake.journal = Some(Journal {
        schema: JOURNAL_SCHEMA,
        version: "1.1.5".into(),
        run_id: RUN_A.into(),
        stage: Stage::Done,
        dll_path: r"C:\Program Files\CrossFX\crossfx_apo.dll".into(),
        com_written: false,
        com_prior: None,
        com_changed_by_run: None,
        com_added_by: None,
        engine_state_created_by: None,
        journal_created_by: RUN_A.into(),
        endpoints: Vec::new(),
    });
    let doc = plan(&mut fake).expect("plan");
    assert!(
        fake.only_read_only_calls(),
        "plan wrote or read the journal: {:?}",
        fake.log
    );
    assert!(!fake.log.iter().any(|l| l == "read_journal"));
    assert!(!fake.log.iter().any(|l| l.starts_with("begin_change")));
    assert!(doc.supported);
    assert_eq!(doc.refusal, None);
    assert!(!doc.registered);
    assert!(!doc.removed_by_user);
    assert!(!doc.restart_pending);
    assert!(!doc.pending_removal);
    assert_eq!(doc.last_outcome, None);
    assert!(doc.journal_present);
    assert!(doc.pe_ok);
    assert!(doc.dll_exists);
    assert!(doc.dll_path.ends_with(r"CrossFX\crossfx_apo.dll"));
    assert_eq!(doc.host.windows_build, Some(26_300));
    assert!(doc.host.windows_11);
    assert!(doc.host.native_x64);
    assert_eq!(doc.host.native_arch, "x64");
    assert_eq!(doc.endpoints.len(), 1);
    let ep = &doc.endpoints[0];
    assert_eq!(ep.guid, GUID_A);
    assert!(ep.eligible);
    assert_eq!(ep.reason, None);
    assert_eq!(ep.slot, "efx");
    assert!(!ep.already_listed);
    assert_eq!(ep.composite_state, "absent");
    assert_eq!(ep.planned_composite, Some(vec![CLSID.to_owned()]));
    assert_eq!(ep.planned_modes, Some(vec![MODE_DEFAULT.to_owned()]));

    let json = serde_json::to_value(&doc).expect("json");
    for key in [
        "supported",
        "refusal",
        "host",
        "registered",
        "registration",
        "removed_by_user",
        "restart_pending",
        "pending_removal",
        "last_outcome",
        "last_error",
        "engine_state",
        "dll_path",
        "pe_ok",
        "dll_exists",
        "dll_staged",
        "journal_present",
        "com",
        "endpoints",
    ] {
        assert!(json.get(key).is_some(), "missing JSON key {key}");
    }
    assert!(json["endpoints"][0]["slot"] == "efx");
    assert!(json["endpoints"][0]["eligible"] == true);
    // The text form carries the same facts.
    let text = engine::plan_text(&doc).join("\n");
    assert!(text.contains("supported: yes"));
    assert!(text.contains("slot efx"));
}

#[test]
fn plan_and_status_refuse_nothing_but_report_host_refusals() {
    for (mutate, code) in [
        (
            Box::new(|f: &mut FakeOs| f.host.windows_build = Some(19_045))
                as Box<dyn Fn(&mut FakeOs)>,
            "windows_10",
        ),
        (
            Box::new(|f: &mut FakeOs| f.host.native_arch = NativeArch::Arm64)
                as Box<dyn Fn(&mut FakeOs)>,
            "arm64",
        ),
        (
            Box::new(|f: &mut FakeOs| f.host.native_arch = NativeArch::Other)
                as Box<dyn Fn(&mut FakeOs)>,
            "not_x64",
        ),
        (
            Box::new(|f: &mut FakeOs| f.host.sac_enforcing = true) as Box<dyn Fn(&mut FakeOs)>,
            "smart_app_control",
        ),
        (
            Box::new(|f: &mut FakeOs| f.host.console_user_sid = None) as Box<dyn Fn(&mut FakeOs)>,
            "console_sid_missing",
        ),
    ] {
        let mut fake = one_endpoint_fake();
        mutate(&mut fake);
        let doc = plan(&mut fake).expect("plan");
        assert!(!doc.supported, "{code}");
        assert_eq!(doc.refusal, Some(code));
        assert!(fake.only_read_only_calls());
    }
}

#[test]
fn plan_reports_endpoint_states_and_engine_state_fields() {
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].disable_sysfx = FxValue::Present(1);
    let mut second = bare_endpoint(GUID_B);
    second.effect_pack_active = FxValue::Present(true);
    fake.endpoints.push(second);
    fake.state = Some(EngineState {
        registered: false,
        registered_by: RUN_A.into(),
        version: VERSION.into(),
        at: 123,
        restart_pending: true,
        removed_by_user: true,
        audiosrv_pid: 1000,
        boot_id: 99,
        last_outcome: OUTCOME_PENDING_REMOVAL.into(),
        last_error: String::new(),
        pending_removal: true,
    });
    let doc = plan(&mut fake).expect("plan");
    assert_eq!(doc.endpoints[0].reason, Some("enhancements_off"));
    assert!(!doc.endpoints[0].eligible);
    assert_eq!(doc.endpoints[1].reason, Some("effect_pack"));
    assert!(doc.removed_by_user);
    assert!(doc.restart_pending);
    assert!(doc.pending_removal);
    assert_eq!(doc.last_outcome.as_deref(), Some(OUTCOME_PENDING_REMOVAL));
    let state = doc.engine_state.expect("state object");
    assert!(state.removed_by_user);
    assert!(state.restart_pending);
    assert!(state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_PENDING_REMOVAL);
    assert!(fake.only_read_only_calls());
}

#[test]
fn plan_scans_registered_after_a_real_registration() {
    let mut fake = one_endpoint_fake();
    // Plan and status produce the same document shape; the engine::plan function is the one both
    // verbs call in lib.rs.
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.clear_log();
    let doc = plan(&mut fake).expect("plan");
    assert!(doc.registered);
    assert!(doc.registration.com_class_present);
    assert!(doc.registration.audio_engine_present);
    assert!(doc.registration.dll_present);
    assert!(doc.registration.endpoint_listed);
    assert!(doc.registration.context_key_present);
    assert!(doc.endpoints[0].already_listed);
    assert!(doc.com.inproc_matches_compiled);
    assert_eq!(doc.last_outcome.as_deref(), Some(OUTCOME_REGISTERED));
    assert!(fake.only_read_only_calls());
}

#[test]
fn status_does_not_read_the_admin_journal_even_when_it_exists() {
    let mut fake = one_endpoint_fake();
    fake.journal_tampered = true;
    let doc = plan(&mut fake).expect("plan");
    assert!(doc.journal_present);
    assert!(!fake.log.iter().any(|l| l == "read_journal"));
}

// -------------------------------------------------------------------------------------------------
// CLI and generic pure rules
// -------------------------------------------------------------------------------------------------

#[test]
fn cli_refuses_every_argument_that_could_name_a_dll_key_or_endpoint() {
    let bad = [
        "register --dll C:\\evil.dll",
        "repair --dll=C:\\evil.dll",
        "unhook --dll=x",
        "remove --key=SOFTWARE\\CrossFX\\Engine",
        "plan --json --dll=C:\\x.dll",
        "register --record-id ../../x",
        "register --record-id {}",
        "repair --record-id",
        "remove --from-installer",
        "unhook --driver-outcome=0",
        "status extra",
        "--dll",
    ];
    for line in bad {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        let parsed = cli::parse(&args);
        assert!(parsed.is_err(), "{line} was accepted");
    }
    // `--dll` gets the explicit explanation.
    let err = cli::parse(&["register".into(), "--dll=x".into()]).unwrap_err();
    assert!(err.contains("--dll is not an option"), "{err}");
    // plan and status have identical parsed semantics apart from the verb name.
    match cli::parse(&["plan".into(), "--json".into()]).unwrap() {
        Command::Plan { json } => assert!(json),
        other => panic!("{other:?}"),
    }
    match cli::parse(&["status".into(), "--json".into()]).unwrap() {
        Command::Status { json } => assert!(json),
        other => panic!("{other:?}"),
    }
}

#[test]
fn exit_codes_table_and_helpers() {
    assert_eq!(Exit::Changed.code(), 0);
    assert_eq!(Exit::Nothing.code(), 2);
    assert_eq!(Exit::Refused.code(), 10);
    assert_eq!(Exit::WrongArchOrDll.code(), 11);
    assert_eq!(Exit::JournalTampered.code(), 12);
    assert_eq!(Exit::TimeLimit.code(), 13);
    assert_eq!(Exit::Failed.code(), 20);
}

#[test]
fn interface_iid_is_derived_from_the_bindings_not_typed_by_hand() {
    let iid = crate::os::apo_interface_iid();
    assert!(decide::is_braced_guid(&iid), "{iid}");
    assert_eq!(iid, engine::interface_iid());
    assert!(iid.starts_with('{') && iid.ends_with('}'));
}

#[test]
fn journal_validation_rejects_tampering() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let good = fake.journal.clone().expect("journal");
    assert!(validate_journal(&good));
    let mut wrong_schema = good.clone();
    wrong_schema.schema = 2;
    assert!(!validate_journal(&wrong_schema));
    let mut wrong_key = good.clone();
    wrong_key.endpoints[0].composite_key = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7".into();
    assert!(!validate_journal(&wrong_key));
    let mut wrong_guid = good.clone();
    wrong_guid.endpoints[0].guid = r"..\..\x".into();
    assert!(!validate_journal(&wrong_guid));
    let mut bad_mode = good.clone();
    bad_mode.endpoints[0].modes_written = Some(vec!["not-a-guid".into()]);
    assert!(!validate_journal(&bad_mode));
    let mut dup = good.clone();
    dup.endpoints.push(good.endpoints[0].clone());
    assert!(!validate_journal(&dup));
    let mut no_prior = good.clone();
    no_prior.com_changed_by_run = Some(RUN_A.into());
    no_prior.com_prior = None;
    assert!(!validate_journal(&no_prior));
    // JSON round-trip of the journal is stable.
    let text = serde_json::to_string(&good).unwrap();
    assert_eq!(serde_json::from_str::<Journal>(&text).unwrap(), good);
}

#[test]
fn pure_from_installer_table_covers_default_on_off_and_all_outcomes() {
    let base = FromInstallerInput {
        win11: true,
        x64: true,
        sac: false,
        driver_outcome: DriverOutcome::NotRun,
        pnp_fxsound_working: false,
        existing_registration: false,
        removed_by_user: false,
        saved_mode: SavedAudioMode::Auto,
        default_on: true,
    };
    assert_eq!(decide_from_installer(base), FromInstallerAction::Register);
    assert_eq!(
        decide_from_installer(FromInstallerInput {
            default_on: false,
            ..base
        }),
        FromInstallerAction::NoopEnsureState
    );
    assert_eq!(
        decide_from_installer(FromInstallerInput {
            default_on: false,
            saved_mode: SavedAudioMode::Apo,
            ..base
        }),
        FromInstallerAction::Register
    );
    assert_eq!(
        decide_from_installer(FromInstallerInput {
            default_on: true,
            saved_mode: SavedAudioMode::Other,
            ..base
        }),
        FromInstallerAction::NoopEnsureState
    );
    assert_eq!(APO_DEFAULT_ON, crossfx_core::apo::APO_DEFAULT_ON);
    // The helper's due table follows the core build constant exactly.
    let core_default = FromInstallerInput {
        default_on: crossfx_core::apo::APO_DEFAULT_ON,
        ..base
    };
    let expected = if crossfx_core::apo::APO_DEFAULT_ON {
        FromInstallerAction::Register
    } else {
        FromInstallerAction::NoopEnsureState
    };
    assert_eq!(decide_from_installer(core_default), expected);
}

// -------------------------------------------------------------------------------------------------
// Preconditions / refusals: no writes
// -------------------------------------------------------------------------------------------------

#[test]
fn mutating_verbs_refuse_unelevated_or_busy_with_no_writes() {
    for (refusal, expected) in [
        (Refusal::NotElevated, Exit::Refused),
        (Refusal::Lock(LockError::Busy), Exit::TimeLimit),
    ] {
        for verb in 0..4 {
            let mut fake = one_endpoint_fake();
            fake.fail_begin_change = Some(refusal.clone());
            let report = match verb {
                0 => register(&mut fake, &reg_opts()),
                1 => repair(&mut fake, &opts_repair(false, false)),
                2 => remove(&mut fake, &opts_remove(false, false)),
                _ => unhook(&mut fake, &opts_unhook(None, false, false)),
            };
            assert_eq!(report.exit, expected, "verb {verb}");
            assert!(!mutated_system(&fake), "verb {verb} wrote: {:?}", fake.log);
            assert!(!fake.log.iter().any(|l| l.starts_with("write_")));
            assert!(!fake.log.iter().any(|l| l.starts_with("set_")));
            assert!(!fake.log.iter().any(|l| l.starts_with("ensure_")));
        }
    }
}

#[test]
fn explicit_register_and_repair_refuse_unsupported_hosts_and_missing_sid_without_writes() {
    for (mutate, label) in [
        (
            Box::new(|f: &mut FakeOs| f.host.windows_build = Some(19_045))
                as Box<dyn Fn(&mut FakeOs)>,
            "win10",
        ),
        (
            Box::new(|f: &mut FakeOs| f.host.native_arch = NativeArch::Arm64)
                as Box<dyn Fn(&mut FakeOs)>,
            "arm64",
        ),
        (
            Box::new(|f: &mut FakeOs| f.host.native_arch = NativeArch::Other)
                as Box<dyn Fn(&mut FakeOs)>,
            "other",
        ),
        (
            Box::new(|f: &mut FakeOs| f.host.sac_enforcing = true) as Box<dyn Fn(&mut FakeOs)>,
            "sac",
        ),
        (
            Box::new(|f: &mut FakeOs| f.host.console_user_sid = None) as Box<dyn Fn(&mut FakeOs)>,
            "sid",
        ),
    ] {
        let mut fake = one_endpoint_fake();
        mutate(&mut fake);
        for report in [
            register(&mut fake, &reg_opts()),
            repair(&mut fake, &opts_repair(false, false)),
        ] {
            assert_eq!(report.exit, Exit::Refused, "{label}");
        }
        assert!(!mutated_system(&fake), "{label} wrote: {:?}", fake.log);
        assert_eq!(log_count(&fake, "write_journal"), 0);
        assert_eq!(log_count(&fake, "finalize_dll"), 0);
    }
}

#[test]
fn wrong_architecture_or_missing_or_invalid_dll_is_exit_11_without_registry_writes() {
    // Missing final and no staged file.
    let mut fake = one_endpoint_fake();
    fake.dll_final_present = false;
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::WrongArchOrDll);
    assert_eq!(log_count(&fake, "write_journal"), 0);
    assert_eq!(log_count(&fake, "write_com"), 0);
    assert_eq!(log_count(&fake, "write_state"), 0);
    assert!(!mutated_system(&fake));

    // Final exists with the wrong PE machine.
    let mut fake = one_endpoint_fake();
    fake.dll_final_pe_ok = false;
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::WrongArchOrDll);
    assert!(!mutated_system(&fake));

    // Staged `.new` with the wrong PE machine is refused and stays staged.
    let mut fake = one_endpoint_fake();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = false;
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::WrongArchOrDll);
    assert!(fake.dll_staged_present);
    assert!(!mutated_system(&fake));
}

#[test]
fn staged_good_dll_is_finalized_first_and_old_is_kept_for_cleanup() {
    let mut fake = one_endpoint_fake();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Changed);
    assert!(fake.dll_final_present);
    assert!(!fake.dll_staged_present);
    assert!(fake.dll_old_present);
    // The DLL step ran before any journal/COM write.
    let finalize = fake.log.iter().position(|l| l == "finalize_dll").unwrap();
    let first_journal = fake.log.iter().position(|l| l == "write_journal").unwrap();
    assert!(finalize < first_journal);
}

#[test]
fn tampered_journal_refuses_register_repair_and_record_rollback_without_writes() {
    for verb in 0..3 {
        let mut fake = one_endpoint_fake();
        fake.journal_tampered = true;
        let report = match verb {
            0 => register(&mut fake, &reg_opts()),
            1 => repair(&mut fake, &opts_repair(false, false)),
            _ => unhook(&mut fake, &opts_unhook(Some(RUN_A), false, false)),
        };
        assert_eq!(report.exit, Exit::JournalTampered, "verb {verb}");
        assert!(!mutated_system(&fake), "verb {verb}: {:?}", fake.log);
    }
}

// -------------------------------------------------------------------------------------------------
// Register / repair core
// -------------------------------------------------------------------------------------------------

#[test]
fn register_clean_slot_writes_com_context_efx_and_state_in_order() {
    let mut fake = one_endpoint_fake();
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    let ep = &fake.endpoints[0];
    assert_eq!(ep.composite_efx, FxValue::Present(vec![CLSID.to_owned()]));
    assert_eq!(
        ep.efx_modes,
        FxValue::Present(vec![MODE_DEFAULT.to_owned()])
    );
    assert!(ep.context_key_present);
    assert_eq!(
        fake.context_dacls.get(GUID_A).map(String::as_str),
        Some(SID1)
    );
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    let journal = fake.journal.as_ref().expect("journal");
    assert_eq!(journal.stage, Stage::Done);
    assert_eq!(journal.schema, JOURNAL_SCHEMA);
    assert!(journal.com_written);
    assert!(journal.com_prior.is_some());
    assert_eq!(
        journal.com_added_by.as_deref(),
        Some(journal.run_id.as_str())
    );
    assert_eq!(
        journal.engine_state_created_by.as_deref(),
        Some(journal.run_id.as_str())
    );
    assert_eq!(journal.journal_created_by, journal.run_id);
    let entry = &journal.endpoints[0];
    assert_eq!(entry.flow, "render");
    assert_eq!(entry.guid, GUID_A);
    assert_eq!(entry.composite_key, PKEY_COMPOSITE_EFX);
    assert_eq!(entry.modes_key, decide::PKEY_EFX_MODES_KEY);
    assert_eq!(entry.composite_prior, None);
    assert_eq!(entry.composite_written, vec![CLSID.to_owned()]);
    assert_eq!(entry.modes_prior, None);
    assert_eq!(entry.modes_written, Some(vec![MODE_DEFAULT.to_owned()]));
    assert!(entry.context_created);
    assert!(!entry.context_prior_existed);
    assert_eq!(entry.added_by, journal.run_id);
    let state = fake.state.as_ref().expect("state");
    assert!(state.registered);
    assert_eq!(state.registered_by, journal.run_id);
    assert_eq!(state.version, VERSION);
    assert!(!state.removed_by_user);
    assert!(state.restart_pending);
    assert!(!state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_REGISTERED);
    assert!(state.last_error.is_empty());
    assert_eq!(state.audiosrv_pid, 1000);
    assert_eq!(state.boot_id, fake.host.boot_marker);
    assert!(state.at > 0);
    // Default is no restart.
    assert_eq!(fake.audiosrv.pid, 1000);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    // Ordering: finalize DLL, COM, context key, then endpoint lists; EngineState last.
    let pos = |name: &str| {
        fake.log
            .iter()
            .position(|l| l.split(':').next() == Some(name))
            .unwrap()
    };
    assert!(pos("finalize_dll") < pos("write_com"));
    assert!(pos("write_com") < pos("ensure_context_keys"));
    assert!(pos("ensure_context_keys") < pos("set_modes"));
    assert!(pos("set_modes") < pos("set_composite"));
    assert!(pos("set_composite") < pos("write_state"));
    // Journal write-ahead precedes COM and list mutations; EngineState is mirrored last.
    let first_journal = pos("write_journal");
    assert!(first_journal < pos("write_com"));
    assert!(pos("write_journal") < pos("write_state"));
}

#[test]
fn register_is_idempotent_and_preserves_vendor_values_and_efx_modes() {
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].composite_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
    fake.endpoints[0].single_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    fake.endpoints[0].composite_mfx = FxValue::Present(vec![OTHER.to_owned()]);
    fake.endpoints[0].single_mfx = FxValue::Present(vec![OTHER.to_owned()]);
    fake.endpoints[0].disable_sysfx = FxValue::Present(0);
    fake.endpoints[0].effect_pack_active = FxValue::Present(false);
    let first = register(&mut fake, &reg_opts());
    assert_eq!(first.exit, Exit::Changed);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned(), VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].efx_modes,
        FxValue::Present(vec![MODE_DEFAULT.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].single_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].composite_mfx,
        FxValue::Present(vec![OTHER.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].single_mfx,
        FxValue::Present(vec![OTHER.to_owned()])
    );
    assert_eq!(fake.endpoints[0].disable_sysfx, FxValue::Present(0));
    let entry = &fake.journal.as_ref().unwrap().endpoints[0];
    assert_eq!(entry.composite_prior, Some(vec![VENDOR.to_owned()]));
    assert_eq!(
        entry.composite_written,
        vec![CLSID.to_owned(), VENDOR.to_owned()]
    );
    assert_eq!(entry.modes_prior, Some(vec![MODE_DEFAULT.to_owned()]));
    assert_eq!(entry.modes_written, None);
    // The test endpoint started without a context key; this first run created it.
    assert!(entry.context_created);
    assert!(!entry.context_prior_existed);
    let run1 = fake.state.as_ref().unwrap().registered_by.clone();

    // A second repair changes nothing: exit 2 and no write_state.
    fake.clear_log();
    let second = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(second.exit, Exit::Nothing, "{:?}", second.lines);
    assert_eq!(log_count(&fake, "write_state"), 0);
    assert_eq!(log_count(&fake, "write_journal"), 0);
    assert_eq!(log_count(&fake, "set_composite"), 0);
    assert_eq!(fake.state.as_ref().unwrap().registered_by, run1);
}

#[test]
fn existing_composite_containing_crossfx_not_first_is_reordered_and_prior_kept_for_cas() {
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].composite_efx = FxValue::Present(vec![VENDOR.to_owned(), CLSID.to_owned()]);
    fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
    let report = register(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned(), VENDOR.to_owned()])
    );
    let entry = &fake.journal.as_ref().unwrap().endpoints[0];
    // Adopted externally present CLSID: the prior recorded for CAS is the vendor list without
    // our CLSID, so a later restore never leaves the CLSID behind.
    assert_eq!(entry.composite_prior, Some(vec![VENDOR.to_owned()]));
    assert_eq!(
        entry.composite_written,
        vec![CLSID.to_owned(), VENDOR.to_owned()]
    );
    // The lookahead list is untouched by registration.
    assert_eq!(fake.endpoints[0].single_efx, FxValue::Absent);
}

#[test]
fn single_only_endpoint_copies_under_the_copy_bound_and_never_modifies_single_list() {
    // Unregistered vendor CLSID fails the copy bound; nothing is written for the endpoint but
    // COM and EngineState are still registered when it is the only endpoint.
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].single_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.as_ref().unwrap().endpoints.is_empty());
    assert!(fake.state.as_ref().unwrap().registered);
    let doc = plan(&mut fake).expect("plan");
    assert_eq!(doc.endpoints[0].reason, Some("copy_bound"));
    assert!(!doc.registered);

    // Registered vendor CLSID: copied as [CrossFX, vendor], modes [DEFAULT], single untouched.
    let mut fake = one_endpoint_fake();
    fake.machine_clsids.insert(VENDOR.to_owned());
    fake.endpoints[0].single_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned(), VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].efx_modes,
        FxValue::Present(vec![MODE_DEFAULT.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].single_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    let entry = &fake.journal.as_ref().unwrap().endpoints[0];
    assert_eq!(entry.composite_prior, None);
    // Removal with a successful restart restores by deleting composite (prior absent) and
    // leaves the single list untouched.
    fake.clear_log();
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert_eq!(
        fake.endpoints[0].single_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
}

#[test]
fn skipped_endpoints_are_recognized_states_not_registered_and_reported() {
    let cases: Vec<EpCase> = vec![
        (
            "enhancements_off",
            Box::new(|ep| ep.disable_sysfx = FxValue::Present(1)),
        ),
        (
            "effect_pack",
            Box::new(|ep| ep.effect_pack_active = FxValue::Present(true)),
        ),
        (
            "combined_bluetooth",
            Box::new(|ep| ep.combined_bluetooth = true),
        ),
        (
            "missing_fx_properties",
            Box::new(|ep| ep.has_fx_properties = false),
        ),
        (
            "fxsound_endpoint",
            Box::new(|ep| ep.service = Some("fxvad".into())),
        ),
        ("not_hardware", Box::new(|ep| ep.enumerator = "ROOT".into())),
        (
            "malformed_fx",
            Box::new(|ep| ep.composite_efx = FxValue::Malformed),
        ),
        (
            "no_default_mode",
            Box::new(|ep| {
                ep.efx_modes = FxValue::Present(vec![OTHER.to_owned()]);
            }),
        ),
        (
            "vendor_without_modes",
            Box::new(|ep| ep.composite_efx = FxValue::Present(vec![VENDOR.to_owned()])),
        ),
    ];
    for (reason, mutate) in cases {
        let mut fake = one_endpoint_fake();
        mutate(&mut fake.endpoints[0]);
        let report = register(&mut fake, &reg_opts());
        assert_eq!(report.exit, Exit::Changed, "{reason}");
        let ep = &fake.endpoints[0];
        match reason {
            "enhancements_off" => {
                assert_eq!(ep.composite_efx, FxValue::Absent);
                assert_eq!(ep.disable_sysfx, FxValue::Present(1));
            }
            "effect_pack" => {
                assert_eq!(ep.composite_efx, FxValue::Absent);
                assert_eq!(ep.effect_pack_active, FxValue::Present(true));
            }
            "combined_bluetooth" => {
                assert_eq!(ep.composite_efx, FxValue::Absent);
                assert!(ep.combined_bluetooth);
            }
            "no_default_mode" => {
                assert_eq!(ep.composite_efx, FxValue::Absent);
                assert_eq!(ep.efx_modes, FxValue::Present(vec![OTHER.to_owned()]));
            }
            "vendor_without_modes" => {
                assert_eq!(ep.composite_efx, FxValue::Present(vec![VENDOR.to_owned()]));
                assert_eq!(ep.efx_modes, FxValue::Absent);
            }
            "malformed_fx" => assert_eq!(ep.composite_efx, FxValue::Malformed),
            _ => assert_eq!(ep.composite_efx, FxValue::Absent, "{reason}"),
        }
        assert!(!ep.context_key_present, "{reason}");
        let doc = plan(&mut fake).expect("plan");
        assert_eq!(doc.endpoints[0].reason, Some(reason));
        assert!(!doc.endpoints[0].eligible);
        assert!(
            fake.journal.as_ref().unwrap().endpoints.is_empty(),
            "{reason}"
        );
    }
}

#[test]
fn effect_pack_present_but_not_enabled_is_inactive() {
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].effect_pack_active = FxValue::Present(false);
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
}

#[test]
fn register_with_one_failed_endpoint_keeps_the_good_one_and_exits_20_partial() {
    let mut fake = FakeOs::default();
    fake.endpoints.push(bare_endpoint(GUID_A));
    fake.endpoints.push(bare_endpoint(GUID_B));
    fake.fail_composite_write_for = Some(GUID_B.to_owned());
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    // Good endpoint stays registered.
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    assert!(fake.endpoints[0].context_key_present);
    // Failed endpoint's modes and context were reverted and its CLSID is absent.
    assert_eq!(fake.endpoints[1].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[1].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[1].context_key_present);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    let journal = fake.journal.as_ref().expect("journal");
    assert_eq!(journal.stage, Stage::Done);
    assert_eq!(journal.endpoints.len(), 1);
    assert_eq!(journal.endpoints[0].guid, GUID_A);
    let state = fake.state.as_ref().expect("state");
    assert!(state.registered);
    assert_eq!(state.last_outcome, OUTCOME_PARTIAL);
    assert!(!state.last_error.is_empty());
    assert!(state.restart_pending);
}

#[test]
fn register_total_endpoint_failure_rolls_back_com_and_leaves_a_failed_state() {
    let mut fake = one_endpoint_fake();
    fake.fail_composite_write_for = Some(GUID_A.to_owned());
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.com, ComState::default());
    let journal = fake.journal.as_ref().expect("journal kept");
    assert_eq!(journal.stage, Stage::RolledBack);
    assert!(journal.endpoints.is_empty());
    assert!(!journal.com_written);
    let state = fake.state.as_ref().expect("state");
    assert!(!state.registered);
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "composite_write");
    assert!(!state.restart_pending);
}

#[test]
fn com_write_failure_and_readback_mismatch_roll_back_before_endpoints() {
    let mut fake = one_endpoint_fake();
    fake.fail_write_com = true;
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed);
    assert_eq!(fake.com, ComState::default());
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.state.as_ref().unwrap().last_error, "com_write");
    assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_FAILED);
    assert_eq!(fake.journal.as_ref().unwrap().stage, Stage::RolledBack);

    let mut fake = one_endpoint_fake();
    fake.corrupt_com_write = true;
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed);
    assert_eq!(fake.com, ComState::default());
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.state.as_ref().unwrap().last_error, "com_verify");
}

#[test]
fn journal_write_failure_before_com_changes_nothing_and_records_the_step() {
    let mut fake = one_endpoint_fake();
    fake.fail_write_journal_at = Some(1);
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed);
    assert_eq!(log_count(&fake, "write_com"), 0);
    assert_eq!(log_count(&fake, "set_composite"), 0);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.com, ComState::default());
    assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_FAILED);
    assert_eq!(fake.state.as_ref().unwrap().last_error, "journal_write");
}

#[test]
fn endpoint_readback_mismatch_reverts_the_endpoint_and_reports_failure() {
    let mut fake = one_endpoint_fake();
    fake.drop_clsid_on_composite_write = Some(GUID_A.to_owned());
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.state.as_ref().unwrap().last_error, "composite_verify");
    assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_FAILED);
    assert_eq!(fake.com, ComState::default());
}

#[test]
fn modes_readback_mismatch_reverts_modes_and_context() {
    let mut fake = one_endpoint_fake();
    fake.drop_modes_on_write = Some(GUID_A.to_owned());
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.state.as_ref().unwrap().last_error, "modes_verify");
}

#[test]
fn context_key_failure_skips_endpoint_without_leaving_modes_or_com_untouched() {
    let mut fake = one_endpoint_fake();
    fake.fail_context_for = Some(GUID_A.to_owned());
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.state.as_ref().unwrap().last_error, "context_key");
    assert_eq!(fake.com, ComState::default());
}

// -------------------------------------------------------------------------------------------------
// register --from-installer
// -------------------------------------------------------------------------------------------------

#[test]
fn from_installer_noop_rows_never_write_anything_on_unsupported_hosts() {
    for mutate in [
        Box::new(|f: &mut FakeOs| f.host.windows_build = Some(19_045)) as Box<dyn Fn(&mut FakeOs)>,
        Box::new(|f: &mut FakeOs| f.host.native_arch = NativeArch::Arm64),
        Box::new(|f: &mut FakeOs| f.host.native_arch = NativeArch::Other),
    ] {
        let mut fake = one_endpoint_fake();
        mutate(&mut fake);
        let report = register(
            &mut fake,
            &from_installer_options(DriverOutcome::NotRun, true),
        );
        assert_eq!(report.exit, Exit::Nothing);
        assert!(!mutated_system(&fake), "{:?}", fake.log);
        assert!(fake.state.is_none());
        assert!(fake.journal.is_none());
    }
}

#[test]
fn from_installer_sac_without_previous_registration_is_a_silent_noop() {
    let mut fake = one_endpoint_fake();
    fake.host.sac_enforcing = true;
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing);
    assert!(!mutated_system(&fake));
    assert!(fake.state.is_none());
}

#[test]
fn from_installer_due_rows_register_and_not_due_rows_only_ensure_state() {
    // Due: no working driver, default-on, clean host.
    let mut fake = one_endpoint_fake();
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered);
    assert_eq!(state.last_outcome, OUTCOME_REGISTERED);
    assert!(state.restart_pending);
    assert!(!state.removed_by_user);
    assert_eq!(fake.audiosrv.pid, 1000);

    // From-installer never restarts Audiosrv even if the flag is passed.
    let mut fake = one_endpoint_fake();
    let mut opts = from_installer_options(DriverOutcome::NotRun, true);
    opts.restart_audio = true;
    let report = register(&mut fake, &opts);
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert_eq!(fake.audiosrv.pid, 1000);
    assert!(fake.state.as_ref().unwrap().restart_pending);

    // Working driver outcomes 0, 30, 2 and present outcomes 5, 3: no-op, ensure state.
    for outcome in [
        DriverOutcome::Code(0),
        DriverOutcome::Code(30),
        DriverOutcome::Code(2),
        DriverOutcome::Code(5),
        DriverOutcome::Code(3),
    ] {
        let mut fake = one_endpoint_fake();
        let report = register(&mut fake, &from_installer_options(outcome, true));
        assert_eq!(report.exit, Exit::Nothing, "{outcome:?}");
        assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
        assert_eq!(fake.com, ComState::default());
        assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
        let state = fake.state.as_ref().expect("state ensured");
        assert!(!state.registered);
        assert_eq!(state.last_outcome, OUTCOME_NOTHING);
        assert!(state.last_error.is_empty());
        assert!(!state.removed_by_user);
        // A second no-op does not rewrite the state.
        fake.clear_log();
        let report = register(&mut fake, &from_installer_options(outcome, true));
        assert_eq!(report.exit, Exit::Nothing);
        assert_eq!(log_count(&fake, "write_state"), 0);
    }

    // Outcome 6, 20, unknown numeric and not_run are not working: register when due.
    for outcome in [
        DriverOutcome::Code(6),
        DriverOutcome::Code(20),
        DriverOutcome::Code(99),
        DriverOutcome::NotRun,
    ] {
        let mut fake = one_endpoint_fake();
        let report = register(&mut fake, &from_installer_options(outcome, true));
        assert_eq!(report.exit, Exit::Changed, "{outcome:?}");
        assert!(fake.state.as_ref().unwrap().registered);
    }

    // Default-off with no saved choice: not due.
    for outcome in [
        DriverOutcome::NotRun,
        DriverOutcome::Code(6),
        DriverOutcome::Code(20),
    ] {
        let mut fake = one_endpoint_fake();
        let report = register(&mut fake, &from_installer_options(outcome, false));
        assert_eq!(report.exit, Exit::Nothing, "{outcome:?}");
        assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
        assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_NOTHING);
    }
    // Default-off with saved `apo`: due.
    let mut fake = one_endpoint_fake();
    fake.saved_audio_mode = Some("apo".into());
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, false),
    );
    assert_eq!(report.exit, Exit::Changed);
    assert!(fake.state.as_ref().unwrap().registered);
    // Explicit cable/driver modes never trigger the default-on path; auto does.
    let mut fake = one_endpoint_fake();
    fake.saved_audio_mode = Some("cable".into());
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_NOTHING);
    let mut fake = one_endpoint_fake();
    fake.saved_audio_mode = Some("fxsound-crossfx".into());
    assert_eq!(
        register(
            &mut fake,
            &from_installer_options(DriverOutcome::NotRun, true)
        )
        .exit,
        Exit::Nothing
    );
    let mut fake = one_endpoint_fake();
    fake.saved_audio_mode = Some("auto".into());
    assert_eq!(
        register(
            &mut fake,
            &from_installer_options(DriverOutcome::NotRun, false)
        )
        .exit,
        Exit::Nothing
    );
    assert_eq!(
        register(
            &mut fake,
            &from_installer_options(DriverOutcome::NotRun, true)
        )
        .exit,
        Exit::Changed
    );
}

#[test]
fn from_installer_removed_by_user_is_a_noop_preserving_the_flag() {
    let mut fake = one_endpoint_fake();
    fake.state = Some(EngineState {
        registered: false,
        registered_by: String::new(),
        version: VERSION.into(),
        at: 1,
        restart_pending: false,
        removed_by_user: true,
        audiosrv_pid: 1000,
        boot_id: 134_000_000_000_000_000,
        last_outcome: OUTCOME_REMOVED.into(),
        last_error: String::new(),
        pending_removal: false,
    });
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.com, ComState::default());
    let state = fake.state.as_ref().unwrap();
    assert!(state.removed_by_user);
    assert!(!state.registered);
    assert_eq!(state.last_outcome, OUTCOME_NOTHING);
}

#[test]
fn from_installer_pnp_fxsound_working_devnode_skips_registration() {
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].service = Some("fxvad".into());
    fake.endpoints[0].devnode_working = true;
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert!(!fake.state.as_ref().unwrap().registered);
    assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_NOTHING);
    // A failed FxSound devnode does not count as present.
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].service = Some("fxvad".into());
    fake.endpoints[0].devnode_working = false;
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Changed);
    assert!(fake.state.as_ref().unwrap().registered);
}

#[test]
fn from_installer_existing_registration_is_repointed_regardless_of_due_check() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    // Simulate an upgrade needing a COM repair while the endpoint stays listed.
    fake.com = ComState::default();
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.state.as_ref().unwrap().registered);
    // With everything already complete and driver working, the upgrade is a no-op (exit 2).
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Nothing);
}

#[test]
fn from_installer_with_previous_registration_and_sac_performs_cleanup_and_defers_com() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.host.sac_enforcing = true;
    fake.clear_log();
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    // Lists are cleared (phase 1) ...
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    // ... COM, context key and journal are kept pending a restart, with the SAC refusal recorded.
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    let journal = fake.journal.as_ref().expect("journal kept");
    assert_eq!(journal.stage, Stage::Removing);
    let state = fake.state.as_ref().unwrap();
    assert!(!state.registered);
    assert_eq!(state.last_outcome, OUTCOME_NOTHING);
    assert_eq!(state.last_error, "smart_app_control");
    assert!(state.restart_pending);
    assert!(state.pending_removal);
    assert!(!state.removed_by_user);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    // A later unhook --restart-audio (SAC now off in the fake) finishes phase 2.
    fake.host.sac_enforcing = false;
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
    assert_eq!(fake.audiosrv.pid, 1001);
}

// -------------------------------------------------------------------------------------------------
// Repair
// -------------------------------------------------------------------------------------------------

#[test]
fn repair_renews_context_dacl_after_console_user_switch() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert_eq!(
        fake.context_dacls.get(GUID_A).map(String::as_str),
        Some(SID1)
    );
    fake.host.console_user_sid = Some(SID2.into());
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(
        fake.context_dacls.get(GUID_A).map(String::as_str),
        Some(SID2)
    );
    assert_eq!(log_count(&fake, "ensure_context_keys"), 1);
    assert_eq!(log_count(&fake, "set_composite"), 0);
    assert_eq!(log_count(&fake, "write_com"), 0);
    // Second repair for the same user changes nothing.
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Nothing);
    assert_eq!(log_count(&fake, "write_state"), 0);
}

#[test]
fn repair_renews_context_dacl_on_listed_but_ineligible_endpoint_without_removing_it() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.endpoints[0].disable_sysfx = FxValue::Present(1);
    fake.host.console_user_sid = Some(SID2.into());
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(
        fake.context_dacls.get(GUID_A).map(String::as_str),
        Some(SID2)
    );
    // The CLSID stays in the list (removal only by remove/unhook), modes untouched.
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    assert_eq!(log_count(&fake, "set_composite"), 0);
    let doc = plan(&mut fake).expect("plan");
    assert_eq!(doc.endpoints[0].reason, Some("enhancements_off"));
}

#[test]
fn repair_after_remove_pending_re_registers_and_clears_removed_by_user() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let report = remove(&mut fake, &opts_remove(false, false));
    assert_eq!(report.exit, Exit::Changed);
    assert!(fake.state.as_ref().unwrap().removed_by_user);
    assert!(!fake.state.as_ref().unwrap().registered);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    // Repair with no restart confirmation: lists come back, RestartPending = 1, exit 0.
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].efx_modes,
        FxValue::Present(vec![MODE_DEFAULT.to_owned()])
    );
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered);
    assert!(!state.removed_by_user);
    assert!(!state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_REGISTERED);
    assert!(state.restart_pending);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
}

#[test]
fn repair_with_restart_audio_obeys_d18_and_updates_pid_and_pending() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert!(fake.state.as_ref().unwrap().restart_pending);
    // All conditions hold: restart runs, RestartPending = 0, AudiosrvPid updated, exit 0.
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.audiosrv.pid, 1001);
    let state = fake.state.as_ref().unwrap();
    assert!(!state.restart_pending);
    assert_eq!(state.audiosrv_pid, 1001);
    // The active-session check was made on the registered endpoint.
    assert!(
        fake.active_check_calls
            .iter()
            .any(|guids| guids.contains(&GUID_A.to_owned()))
    );

    // Restart pending again after a change; each D18 blocker prevents the restart and leaves
    // RestartPending = 1, but the repair still reports 0 (requested, still pending).
    let blockers: Vec<FakeCase> = vec![
        (
            "original installed",
            Box::new(|f: &mut FakeOs| f.host.original_fxsound_installed = true),
        ),
        (
            "fxSound running",
            Box::new(|f: &mut FakeOs| f.host.original_fxsound_running = true),
        ),
        (
            "active session",
            Box::new(|f: &mut FakeOs| {
                f.active_sessions.insert(GUID_A.to_owned());
            }),
        ),
        (
            "active check error",
            Box::new(|f: &mut FakeOs| f.active_check_error = true),
        ),
    ];
    for (label, block) in blockers {
        let mut fake = one_endpoint_fake();
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        // A change that needs a restart: drop the context key so repair rewrites it.
        fake.endpoints[0].context_key_present = false;
        block(&mut fake);
        fake.clear_log();
        let report = repair(&mut fake, &opts_repair(true, false));
        // Context key recreated -> changed -> exit 0; restart did not run.
        assert_eq!(report.exit, Exit::Changed, "{label}: {:?}", report.lines);
        assert_eq!(log_count(&fake, "restart_audiosrv"), 0, "{label}");
        assert_eq!(fake.audiosrv.pid, 1000, "{label}");
        let state = fake.state.as_ref().unwrap();
        assert!(state.restart_pending, "{label}");
    }

    // --no-restart wins over --restart-audio.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, true));
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.state.as_ref().unwrap().restart_pending);

    // Restart failure: exit 20, RestartPending stays 1, LastError audiosrv_restart, lists intact.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.fail_restart_audio = true;
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.audiosrv.pid, 1000);
    let state = fake.state.as_ref().unwrap();
    assert!(state.restart_pending);
    assert_eq!(state.last_outcome, OUTCOME_PARTIAL);
    assert_eq!(state.last_error, "audiosrv_restart");
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
}

#[test]
fn repair_start_now_on_pending_registration_without_changes_restarts_and_exits_0() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert!(!fake.state.as_ref().unwrap().restart_pending);
    // Now nothing is pending: repair --restart-audio is a no-op (2) and does not restart.
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Nothing);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
}

// -------------------------------------------------------------------------------------------------
// Remove / unhook: two-phase removal and CAS
// -------------------------------------------------------------------------------------------------

#[test]
fn remove_without_restart_clears_lists_keeps_com_and_context_pending() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.clear_log();
    let report = remove(&mut fake, &opts_remove(false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    // Phase 2 deferred: COM, context key and journal kept; DLL untouched.
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    let journal = fake.journal.as_ref().expect("journal kept");
    assert_eq!(journal.stage, Stage::Removing);
    assert!(!journal.endpoints.is_empty());
    let state = fake.state.as_ref().unwrap();
    assert!(!state.registered);
    assert!(state.removed_by_user);
    assert!(state.restart_pending);
    assert!(state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_PENDING_REMOVAL);
    assert!(state.last_error.is_empty());
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert_eq!(log_count(&fake, "delete_journal"), 0);
    assert_eq!(fake.audiosrv.pid, 1000);

    // A later remove --restart-audio with conditions holding restarts and finishes phase 2.
    fake.clear_log();
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.audiosrv.pid, 1001);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    let state = fake.state.as_ref().expect("remove keeps EngineState");
    assert!(!state.registered);
    assert!(state.removed_by_user);
    assert!(!state.restart_pending);
    assert!(!state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_REMOVED);
    assert!(state.last_error.is_empty());
    assert_eq!(state.audiosrv_pid, 1001);
    assert_eq!(state.version, VERSION);
}

#[test]
fn remove_with_restart_audio_finishes_in_one_run_when_allowed() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.clear_log();
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    let state = fake.state.as_ref().unwrap();
    assert!(state.removed_by_user);
    assert_eq!(state.last_outcome, OUTCOME_REMOVED);
    assert!(!state.restart_pending);
    assert!(!state.pending_removal);
}

#[test]
fn remove_d18_blockers_and_no_restart_leave_pending_without_restarting() {
    let blockers: Vec<FakeCase> = vec![
        (
            "original installed",
            Box::new(|f: &mut FakeOs| f.host.original_fxsound_installed = true),
        ),
        (
            "fxSound running",
            Box::new(|f: &mut FakeOs| f.host.original_fxsound_running = true),
        ),
        (
            "active session",
            Box::new(|f: &mut FakeOs| {
                f.active_sessions.insert(GUID_A.to_owned());
            }),
        ),
        (
            "active check error",
            Box::new(|f: &mut FakeOs| f.active_check_error = true),
        ),
    ];
    for (label, block) in blockers {
        let mut fake = one_endpoint_fake();
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        fake.endpoints[0].context_key_present = true;
        block(&mut fake);
        let report = remove(&mut fake, &opts_remove(true, false));
        assert_eq!(report.exit, Exit::Changed, "{label}: {:?}", report.lines);
        assert_eq!(log_count(&fake, "restart_audiosrv"), 0, "{label}");
        assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent, "{label}");
        assert!(
            com_matches(
                &fake.com,
                &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
            ),
            "{label}"
        );
        assert!(fake.endpoints[0].context_key_present, "{label}");
        let state = fake.state.as_ref().unwrap();
        assert!(
            state.pending_removal && state.restart_pending && state.removed_by_user,
            "{label}"
        );
        assert_eq!(state.last_outcome, OUTCOME_PENDING_REMOVAL, "{label}");
    }
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let report = remove(&mut fake, &opts_remove(true, true));
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.state.as_ref().unwrap().pending_removal);
}

#[test]
fn remove_restart_failure_keeps_pending_and_exits_20() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.fail_restart_audio = true;
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.audiosrv.pid, 1000);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal);
    assert!(state.restart_pending);
    assert!(state.removed_by_user);
    assert_eq!(state.last_outcome, OUTCOME_PENDING_REMOVAL);
    assert_eq!(state.last_error, "audiosrv_restart");
}

#[test]
fn remove_on_clean_machine_marks_removed_by_user_and_exits_2() {
    let mut fake = FakeOs::default();
    let report = remove(&mut fake, &opts_remove(false, false));
    assert_eq!(report.exit, Exit::Nothing);
    let state = fake.state.as_ref().expect("remove creates EngineState");
    assert!(!state.registered);
    assert!(state.removed_by_user);
    assert!(!state.restart_pending);
    assert!(!state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_NOTHING);
    assert!(state.last_error.is_empty());
    assert!(fake.journal.is_none());
}

#[test]
fn remove_restores_vendor_composite_exactly_and_leaves_other_vendor_values() {
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].composite_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
    fake.endpoints[0].single_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    fake.endpoints[0].composite_mfx = FxValue::Present(vec![OTHER.to_owned()]);
    fake.endpoints[0].single_mfx = FxValue::Present(vec![OTHER.to_owned()]);
    fake.endpoints[0].disable_sysfx = FxValue::Present(0);
    fake.endpoints[0].effect_pack_active = FxValue::Present(false);
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned(), VENDOR.to_owned()])
    );
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].efx_modes,
        FxValue::Present(vec![MODE_DEFAULT.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].single_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].composite_mfx,
        FxValue::Present(vec![OTHER.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].single_mfx,
        FxValue::Present(vec![OTHER.to_owned()])
    );
    assert_eq!(fake.endpoints[0].disable_sysfx, FxValue::Present(0));
    assert_eq!(
        fake.endpoints[0].effect_pack_active,
        FxValue::Present(false)
    );
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
}

#[test]
fn remove_cas_removes_only_crossfx_when_another_program_changed_the_list_and_modes() {
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].composite_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    // Another program appends a CLSID and extends the modes list.
    fake.endpoints[0].composite_efx =
        FxValue::Present(vec![CLSID.to_owned(), VENDOR.to_owned(), OTHER.to_owned()]);
    fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned(), OTHER.to_owned()]);
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    // Only our CLSID was removed; vendor additions and modified modes survive.
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![VENDOR.to_owned(), OTHER.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].efx_modes,
        FxValue::Present(vec![MODE_DEFAULT.to_owned(), OTHER.to_owned()])
    );
}

#[test]
fn remove_with_tampered_or_missing_journal_rescans_removes_only_clsid_and_never_modes() {
    for tamper in [false, true] {
        let mut fake = one_endpoint_fake();
        fake.endpoints[0].composite_efx = FxValue::Present(vec![VENDOR.to_owned()]);
        fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        if tamper {
            fake.journal = None;
            fake.journal_tampered = true;
        } else {
            fake.journal = None;
        }
        let report = remove(&mut fake, &opts_remove(true, false));
        assert_eq!(
            report.exit,
            Exit::Changed,
            "tamper={tamper}: {:?}",
            report.lines
        );
        assert_eq!(
            fake.endpoints[0].composite_efx,
            FxValue::Present(vec![VENDOR.to_owned()])
        );
        // Modes cannot be restored without the journal; our DEFAULT list is left alone.
        assert_eq!(
            fake.endpoints[0].efx_modes,
            FxValue::Present(vec![MODE_DEFAULT.to_owned()])
        );
        assert!(!fake.endpoints[0].context_key_present);
        assert_eq!(fake.com, ComState::default());
        assert!(fake.journal.is_none());
        assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_REMOVED);
    }
}

#[test]
fn remove_with_missing_journal_but_clean_list_residue_cleans_com_and_state() {
    // Only an external single-list reference remains: residue must block COM deletion (exit 20).
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.journal = None;
    fake.endpoints[0].single_efx = FxValue::Present(vec![CLSID.to_owned()]);
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    let state = fake.state.as_ref().unwrap();
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "residue");
    // After the external reference goes away, a later remove --restart-audio finishes.
    fake.endpoints[0].single_efx = FxValue::Absent;
    fake.clear_faults();
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_REMOVED);
}

#[test]
fn remove_write_failure_keeps_com_context_and_journal_with_exit_20() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.fail_delete_composite_for = Some(GUID_A.to_owned());
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_some());
    let state = fake.state.as_ref().unwrap();
    assert!(!state.registered);
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "residue");
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert_eq!(log_count(&fake, "remove_com"), 0);
}

#[test]
fn remove_unreadable_list_residue_blocks_com_deletion() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let mut other = bare_endpoint(GUID_B);
    other.composite_mfx = FxValue::Malformed;
    fake.endpoints.push(other);
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    let state = fake.state.as_ref().unwrap();
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "list_unreadable");
}

#[test]
fn unhook_with_restart_deletes_everything_including_engine_state() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.audiosrv.pid, 1001);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
}

#[test]
fn unhook_without_restart_is_pending_then_a_later_restart_run_completes() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let report = unhook(&mut fake, &opts_unhook(None, false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    let state = fake.state.as_ref().unwrap();
    assert!(!state.registered);
    assert!(state.restart_pending);
    assert!(state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_PENDING_REMOVAL);
    assert!(!state.removed_by_user, "unhook never sets RemovedByUser");
    assert_eq!(fake.journal.as_ref().unwrap().stage, Stage::Unhooking);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);

    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
}

#[test]
fn unhook_on_clean_machine_exits_2_and_leaves_engine_state_absent() {
    let mut fake = FakeOs::default();
    let report = unhook(&mut fake, &opts_unhook(None, false, false));
    assert_eq!(report.exit, Exit::Nothing);
    assert!(fake.state.is_none());
    assert!(fake.journal.is_none());
}

#[test]
fn unhook_with_blockers_stays_pending_and_respects_no_restart() {
    for blocker in 0..3 {
        let mut fake = one_endpoint_fake();
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        match blocker {
            0 => fake.host.original_fxsound_installed = true,
            1 => {
                fake.active_sessions.insert(GUID_A.to_owned());
            }
            _ => fake.active_check_error = true,
        }
        let report = unhook(&mut fake, &opts_unhook(None, true, false));
        assert_eq!(report.exit, Exit::Changed, "blocker {blocker}");
        assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
        let state = fake.state.as_ref().unwrap();
        assert!(state.pending_removal && state.restart_pending);
        assert!(!state.removed_by_user);
    }
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let report = unhook(&mut fake, &opts_unhook(None, true, true));
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.state.as_ref().unwrap().pending_removal);
}

// -------------------------------------------------------------------------------------------------
// Rollback by run id
// -------------------------------------------------------------------------------------------------

#[test]
fn rollback_of_a_successful_register_undone_without_restart_then_finalized_by_restart_unhook() {
    let mut fake = one_endpoint_fake();
    let opts = Options {
        record_id: Some(RUN_A.into()),
        apo_default_on: true,
        ..Options::default()
    };
    assert_eq!(register(&mut fake, &opts).exit, Exit::Changed);
    assert_eq!(fake.journal.as_ref().unwrap().endpoints[0].added_by, RUN_A);
    fake.clear_log();
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_A), false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    // Lists are restored; no restart happened; COM, context key and journal stay pending.
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert_eq!(fake.audiosrv.pid, 1000);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(fake.endpoints[0].context_key_present);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    let state = fake.state.as_ref().unwrap();
    assert!(!state.registered);
    assert!(state.restart_pending);
    assert!(state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_PENDING_REMOVAL);
    assert!(!state.removed_by_user);
    assert!(fake.journal.as_ref().unwrap().endpoints.is_empty());
    // A later unhook --restart-audio removes COM, context keys, journal and state.
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
}

#[test]
fn rollback_of_unknown_run_is_a_no_op_with_no_writes() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.clear_log();
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_B), false, false));
    assert_eq!(report.exit, Exit::Nothing);
    assert!(!mutated_system(&fake), "{:?}", fake.log);
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_B), false, false));
    assert_eq!(report.exit, Exit::Nothing);

    // No journal at all: also nothing.
    let mut fake = one_endpoint_fake();
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_A), false, false));
    assert_eq!(report.exit, Exit::Nothing);
    assert!(!mutated_system(&fake));
}

#[test]
fn rollback_of_a_failed_register_run_removes_its_journal_and_created_engine_state() {
    let mut fake = one_endpoint_fake();
    fake.fail_composite_write_for = Some(GUID_A.to_owned());
    let opts = Options {
        record_id: Some(RUN_A.into()),
        apo_default_on: true,
        ..Options::default()
    };
    let report = register(&mut fake, &opts);
    assert_eq!(report.exit, Exit::Failed);
    assert_eq!(fake.journal.as_ref().unwrap().stage, Stage::RolledBack);
    assert_eq!(fake.com, ComState::default());
    assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_FAILED);
    fake.clear_faults();
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_A), false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
    assert_eq!(fake.com, ComState::default());
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
}

#[test]
fn rollback_of_a_second_run_keeps_the_earlier_registration() {
    let mut fake = one_endpoint_fake();
    let run_a = Options {
        record_id: Some(RUN_A.into()),
        apo_default_on: true,
        ..Options::default()
    };
    assert_eq!(register(&mut fake, &run_a).exit, Exit::Changed);
    // A second endpoint appears and is registered by repair run B.
    fake.endpoints.push(bare_endpoint(GUID_B));
    let run_b = Options {
        record_id: Some(RUN_B.into()),
        apo_default_on: true,
        ..Options::default()
    };
    assert_eq!(repair(&mut fake, &run_b).exit, Exit::Changed);
    let journal = fake.journal.as_ref().unwrap();
    assert_eq!(journal.endpoints.len(), 2);
    assert!(journal.endpoints.iter().any(|e| e.added_by == RUN_A));
    assert!(journal.endpoints.iter().any(|e| e.added_by == RUN_B));

    let report = unhook(&mut fake, &opts_unhook(Some(RUN_B), false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    // Endpoint B is undone; endpoint A and COM stay.
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    assert_eq!(fake.endpoints[1].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[1].efx_modes, FxValue::Absent);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    let journal = fake.journal.as_ref().unwrap();
    assert_eq!(journal.endpoints.len(), 1);
    assert_eq!(journal.endpoints[0].added_by, RUN_A);
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered);
    assert_eq!(state.last_outcome, OUTCOME_ROLLED_BACK);
    // Full unhook with restart then removes the earlier registration too.
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
}

#[test]
fn rollback_with_restart_restores_prior_com_values_of_an_upgrade() {
    let mut fake = one_endpoint_fake();
    let mut prior = desired_com_state(r"C:\Old\crossfx_apo.dll");
    prior.clsid_default = Some("Old CrossFX Audio Processing Object".into());
    prior.threading_model = Some("Free".into());
    prior.audio_engine_values.insert(
        "FriendlyName".into(),
        Some(crate::os::RegData::Sz("Old CrossFX APO".into())),
    );
    prior.audio_engine_values.insert(
        "APOInterface0".into(),
        Some(crate::os::RegData::Sz(
            "{00000000-0000-0000-0000-000000000000}".into(),
        )),
    );
    fake.com = prior.clone();
    let opts = Options {
        record_id: Some(RUN_A.into()),
        apo_default_on: true,
        ..Options::default()
    };
    assert_eq!(register(&mut fake, &opts).exit, Exit::Changed);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.state.as_ref().unwrap().registered);
    // Rollback with the user's restart confirmation restores the old COM values exactly, deletes
    // the context keys this run created and removes its journal and EngineState.
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_A), true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, prior);
    assert_eq!(fake.audiosrv.pid, 1001);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
}

#[test]
fn rollback_cas_restores_vendor_prior_when_current_equals_written() {
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].composite_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
    let opts = Options {
        record_id: Some(RUN_A.into()),
        apo_default_on: true,
        ..Options::default()
    };
    assert_eq!(register(&mut fake, &opts).exit, Exit::Changed);
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_A), false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].efx_modes,
        FxValue::Present(vec![MODE_DEFAULT.to_owned()])
    );
    // Context key was not created by this run (it existed before): it stays.
    assert!(fake.endpoints[0].context_key_present);
}

// -------------------------------------------------------------------------------------------------
// Crash recovery and idempotency
// -------------------------------------------------------------------------------------------------

fn seeded_interrupted_journal(applied: bool) -> (FakeOs, Journal) {
    let mut fake = one_endpoint_fake();
    fake.com = desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll");
    if applied {
        fake.endpoints[0].composite_efx = FxValue::Present(vec![CLSID.to_owned()]);
        fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
        fake.endpoints[0].context_key_present = true;
        fake.context_dacls
            .insert(GUID_A.to_owned(), SID1.to_owned());
    }
    let entry = EndpointEntry {
        flow: "render".into(),
        guid: GUID_A.into(),
        composite_key: PKEY_COMPOSITE_EFX.into(),
        composite_prior: None,
        composite_written: vec![CLSID.to_owned()],
        modes_key: decide::PKEY_EFX_MODES_KEY.into(),
        modes_prior: None,
        modes_written: Some(vec![MODE_DEFAULT.to_owned()]),
        context_created: true,
        context_prior_existed: false,
        added_by: RUN_A.into(),
    };
    let journal = Journal {
        schema: JOURNAL_SCHEMA,
        version: VERSION.into(),
        run_id: RUN_A.into(),
        stage: Stage::Registering,
        dll_path: r"C:\Program Files\CrossFX\crossfx_apo.dll".into(),
        com_written: true,
        com_prior: Some(ComState::default()),
        com_changed_by_run: Some(RUN_A.into()),
        com_added_by: Some(RUN_A.into()),
        engine_state_created_by: Some(RUN_A.into()),
        journal_created_by: RUN_A.into(),
        endpoints: vec![entry],
    };
    fake.journal = Some(journal.clone());
    (fake, journal)
}

#[test]
fn interrupted_register_with_write_applied_recovers_idempotently() {
    let (mut fake, _) = seeded_interrupted_journal(true);
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(report.lines.iter().any(|l| l.contains("recovery")));
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    let journal = fake.journal.as_ref().unwrap();
    assert_eq!(journal.stage, Stage::Done);
    assert_eq!(journal.endpoints[0].added_by, RUN_A);
    assert!(fake.state.as_ref().unwrap().registered);
    // A second run is a no-op.
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Nothing);
}

#[test]
fn interrupted_register_with_write_not_applied_is_redone() {
    let (mut fake, _) = seeded_interrupted_journal(false);
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(report.lines.iter().any(|l| l.contains("recovery")));
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].efx_modes,
        FxValue::Present(vec![MODE_DEFAULT.to_owned()])
    );
    assert!(fake.endpoints[0].context_key_present);
    let journal = fake.journal.as_ref().unwrap();
    assert_eq!(journal.stage, Stage::Done);
    assert_eq!(journal.endpoints[0].added_by, RUN_A);
    assert!(fake.state.as_ref().unwrap().registered);
    // Rollback of the interrupted run's id undoes its lists.
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_A), false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
}

#[test]
fn interrupted_removal_after_phase_one_finishes_phase_two_after_restart() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    // Simulate a crash after phase 1 cleared the lists but before phase 2: journal stage is
    // Removing with entries, COM and context keys remain.
    fake.endpoints[0].composite_efx = FxValue::Absent;
    fake.endpoints[0].efx_modes = FxValue::Absent;
    fake.journal.as_mut().unwrap().stage = Stage::Removing;
    fake.clear_log();
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert_eq!(fake.state.as_ref().unwrap().last_outcome, OUTCOME_REMOVED);
}

// -------------------------------------------------------------------------------------------------
// Misc pure/unit rules
// -------------------------------------------------------------------------------------------------

#[test]
fn status_plan_function_is_deterministic_and_reports_journal_present_only_read_only() {
    let mut fake = one_endpoint_fake();
    fake.journal_tampered = true;
    fake.clear_log();
    let doc1 = plan(&mut fake).expect("plan");
    let doc2 = plan(&mut fake).expect("plan");
    assert_eq!(
        serde_json::to_value(&doc1).unwrap(),
        serde_json::to_value(&doc2).unwrap()
    );
    assert!(fake.only_read_only_calls());
    assert!(doc1.journal_present);
}
