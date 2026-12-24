//! The helper's tests on `FakeOs` (T-A5, rev 4 R4-D41 plus the review corrections): eligibility
//! rows, the from-installer table, register/repair, the two-phase remove/unhook, rollback by run
//! id, crash recovery, write failures and their reverts, the copy bound, the restart policy, the
//! plan/status no-write rule and the CLI's refusals. Nothing here touches the real registry,
//! services, devices or the file system.

use std::collections::BTreeMap;
use std::time::Duration;

use crossfx_core::apo::MODE_DEFAULT;
use crossfx_hardening::Refusal;
use crossfx_hardening::deadline::{Deadline, SystemClock};
use crossfx_hardening::lock::LockError;

use crate::capture::capture_endpoint_listed;
use crate::cli::{self, Command, ItemChoice};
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
    OUTCOME_REMOVED, OUTCOME_ROLLED_BACK, Stage, com_matches, com_present, desired_com_state,
};

const GUID_A: &str = "{11111111-1111-4111-8111-111111111111}";
const GUID_B: &str = "{22222222-2222-4222-8222-222222222222}";
const MIC_GUID: &str = "{33333333-3333-4333-8333-333333333333}";
const VENDOR: &str = "{AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA}";
const OTHER: &str = "{BBBBBBBB-BBBB-4BBB-8BBB-BBBBBBBBBBBB}";
const SID1: &str = "S-1-5-21-1001";
const SID2: &str = "S-1-5-21-2002";
const RUN_A: &str = "AAAA1111-1111-4111-8111-111111111111";
const RUN_B: &str = "BBBB2222-2222-4222-8222-222222222222";
type EpCase = (&'static str, Box<dyn Fn(&mut crate::os::EndpointSnapshot)>);
type FakeCase = (&'static str, Box<dyn Fn(&mut FakeOs)>);

fn deadline() -> Deadline<SystemClock> {
    Deadline::starting_now(crate::engine::RUN_LIMIT)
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

fn from_installer_with(fake: &mut FakeOs, outcome: DriverOutcome, apo: ItemChoice) -> Exit {
    let options = Options {
        apo,
        ..from_installer_options(outcome, true)
    };
    engine::register(fake, &deadline(), &options).exit
}

#[test]
fn an_unticked_apo_is_not_registered_and_later_installers_remember_it() {
    let mut fake = one_endpoint_fake();
    let exit = from_installer_with(&mut fake, DriverOutcome::NotRun, ItemChoice::Off);
    assert_eq!(exit, Exit::Nothing);
    let state = fake.state.clone().expect("state");
    assert!(!state.registered && state.removed_by_user);
    assert!(!com_present(&fake.com));

    // The next silent upgrade says nothing: still not added. Ticked again: registered, and the
    // refusal is forgotten.
    let exit = from_installer_with(&mut fake, DriverOutcome::NotRun, ItemChoice::Auto);
    assert_eq!(exit, Exit::Nothing);
    assert!(!com_present(&fake.com));
    let exit = from_installer_with(&mut fake, DriverOutcome::NotRun, ItemChoice::On);
    assert_eq!(exit, Exit::Changed);
    let state = fake.state.clone().expect("state");
    assert!(state.registered && !state.removed_by_user);
}

#[test]
fn a_ticked_apo_is_registered_beside_the_driver_and_an_unoffered_one_never() {
    let mut fake = one_endpoint_fake();
    let exit = from_installer_with(&mut fake, DriverOutcome::Code(0), ItemChoice::On);
    assert_eq!(exit, Exit::Changed);
    assert!(com_present(&fake.com));

    let mut fake = one_endpoint_fake();
    let exit = from_installer_with(&mut fake, DriverOutcome::NotRun, ItemChoice::Keep);
    assert_eq!(exit, Exit::Nothing);
    assert!(!com_present(&fake.com));
    assert!(!fake.state.expect("state").removed_by_user);
}

#[test]
fn an_unticked_apo_leaves_a_registration_and_windows_10_stays_untouched() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let _ = from_installer_with(&mut fake, DriverOutcome::Code(0), ItemChoice::Off);
    assert!(com_present(&fake.com));
    let state = fake.state.clone().expect("state");
    assert!(state.registered && !state.removed_by_user);

    let mut fake = one_endpoint_fake();
    fake.host.windows_build = Some(19_045);
    let exit = from_installer_with(&mut fake, DriverOutcome::NotRun, ItemChoice::On);
    assert_eq!(exit, Exit::Nothing);
    assert!(!com_present(&fake.com));
    assert!(fake.state.is_none());
}

pub fn capture_mic(guid: &str) -> crate::os::CaptureEndpointSnapshot {
    crate::os::CaptureEndpointSnapshot {
        guid: guid.to_owned(),
        friendly_name: "Microphone (fifine)".to_owned(),
        adapter_name: "fifine".to_owned(),
        enumerator: "USB".to_owned(),
        service: Some("usbaudio".to_owned()),
        hardware_ids: vec!["USB\\VID_1234".to_owned()],
        compatible_ids: Vec::new(),
        devnode_working: true,
        has_fx_properties: true,
        disable_sysfx: FxValue::Absent,
        effect_pack_name: FxValue::Absent,
        effect_pack_active: FxValue::Absent,
        combined_bluetooth: false,
        clsid_lists: BTreeMap::new(),
        composite_mfx: FxValue::Absent,
        capture_modes: FxValue::Absent,
        format_channels: FxValue::Present(2),
        context_key_present: false,
        container_id: None,
        present: true,
    }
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
        capture_com_written: false,
        capture_com_prior: None,
        capture_com_changed_by_run: None,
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
        capture_restart_pending: false,
        capture_audiosrv_pid: 0,
        capture_boot_id: 0,
        pending_removal: true,
        pending_remove_files: false,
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
    assert_eq!(Exit::PendingRemoval.code(), 3);
    assert!(Exit::PendingRemoval.to_string().starts_with("3 ("));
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
    // Unregistered vendor CLSID fails the copy bound; with no eligible endpoint nothing is
    // written at all: no COM, no journal and EngineState stays Registered=0/nothing (SEC-A3).
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].single_efx = FxValue::Present(vec![VENDOR.to_owned()]);
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
    let state = fake.state.as_ref().expect("state");
    assert!(!state.registered);
    assert_eq!(state.last_outcome, OUTCOME_NOTHING);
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
        assert_eq!(report.exit, Exit::Nothing, "{reason}: {:?}", report.lines);
        assert_eq!(fake.com, ComState::default(), "{reason}");
        assert!(fake.journal.is_none(), "{reason}");
        let state = fake.state.as_ref().expect("state");
        assert!(!state.registered, "{reason}");
        assert_eq!(state.last_outcome, OUTCOME_NOTHING, "{reason}");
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
        assert!(!doc.registered);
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
        capture_restart_pending: false,
        capture_audiosrv_pid: 0,
        capture_boot_id: 0,
        pending_removal: false,
        pending_remove_files: false,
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
    // A failed FxSound devnode does not count as present; with another eligible endpoint the
    // from-installer run registers when due.
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].service = Some("fxvad".into());
    fake.endpoints[0].devnode_working = false;
    fake.endpoints.push(bare_endpoint(GUID_B));
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.state.as_ref().unwrap().registered);
    assert_eq!(
        fake.endpoints[1].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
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
    assert_eq!(report.exit, Exit::PendingRemoval);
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
fn path_e_with_capture_combined_restart_after_render_and_capture_writes() {
    let mut fake = one_endpoint_fake();
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.mic_apo_due = Some(MIC_GUID.to_owned());
    fake.clear_log();
    let report = register(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.audiosrv.pid, 1001);
    let state = fake.state.as_ref().expect("state");
    assert!(!state.restart_pending);
    assert!(!state.capture_restart_pending);
    assert_eq!(state.audiosrv_pid, 1001);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![CLSID.to_owned()])
    );
    let mic = fake
        .capture_endpoints
        .iter()
        .find(|ep| ep.guid == MIC_GUID)
        .expect("capture mic");
    assert_eq!(
        mic.composite_mfx,
        FxValue::Present(vec![crate::capture::CAPTURE_CLSID.to_owned()])
    );
    assert_eq!(
        mic.capture_modes,
        FxValue::Present(vec![crossfx_core::apo::MODE_DEFAULT.to_owned()])
    );
}

#[test]
fn path_e_with_capture_render_already_configured_and_capture_changed_restarts() {
    let mut fake = one_endpoint_fake();
    // First run settles render alone (nothing capture-relevant is due yet).
    assert_eq!(
        register(&mut fake, &opts_repair(true, false)).exit,
        Exit::Changed
    );
    let state = fake.state.as_ref().expect("state");
    assert!(!state.restart_pending);
    assert!(!state.capture_restart_pending);
    // Now the microphone becomes due: render needs nothing, capture changes.
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.mic_apo_due = Some(MIC_GUID.to_owned());
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.audiosrv.pid, 1002);
    let state = fake.state.as_ref().expect("state");
    assert!(!state.restart_pending);
    assert!(!state.capture_restart_pending);
    assert_eq!(state.audiosrv_pid, 1002);
    let mic = fake
        .capture_endpoints
        .iter()
        .find(|ep| ep.guid == MIC_GUID)
        .expect("capture mic");
    assert_eq!(
        mic.composite_mfx,
        FxValue::Present(vec![crate::capture::CAPTURE_CLSID.to_owned()])
    );
}

#[test]
fn path_e_with_capture_only_pending_restarts_audiosrv_on_repair() {
    let mut fake = one_endpoint_fake();
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.mic_apo_due = Some(MIC_GUID.to_owned());
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    {
        let pid = fake.audiosrv.pid;
        let state = fake.state.as_mut().expect("state");
        assert!(state.capture_restart_pending);
        // Simulate render already settled: only the capture pending add remains.
        state.restart_pending = false;
        state.audiosrv_pid = pid;
    }
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.audiosrv.pid, 1001);
    let state = fake.state.as_ref().expect("state");
    assert!(!state.restart_pending);
    assert!(!state.capture_restart_pending);
    assert_eq!(state.capture_audiosrv_pid, 0);
    assert_eq!(state.capture_boot_id, 0);
    assert_eq!(state.audiosrv_pid, 1001);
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
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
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
        assert_eq!(
            report.exit,
            Exit::PendingRemoval,
            "{label}: {:?}",
            report.lines
        );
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
    assert_eq!(report.exit, Exit::PendingRemoval);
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
fn remove_rescan_cleans_clsid_from_all_four_lists_preserving_foreign() {
    // Missing journal, tampered/stray entries: our CLSID is removed from all four FX lists
    // (composite/single EFX and MFX) while every foreign CLSID and its order is preserved.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.journal = None;
    fake.endpoints[0].composite_efx =
        FxValue::Present(vec![VENDOR.to_owned(), CLSID.to_owned(), OTHER.to_owned()]);
    fake.endpoints[0].single_efx = FxValue::Present(vec![CLSID.to_owned(), VENDOR.to_owned()]);
    fake.endpoints[0].composite_mfx = FxValue::Present(vec![OTHER.to_owned(), CLSID.to_owned()]);
    fake.endpoints[0].single_mfx = FxValue::Present(vec![CLSID.to_owned()]);
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(
        fake.endpoints[0].composite_efx,
        FxValue::Present(vec![VENDOR.to_owned(), OTHER.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].single_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[0].composite_mfx,
        FxValue::Present(vec![OTHER.to_owned()])
    );
    assert_eq!(fake.endpoints[0].single_mfx, FxValue::Absent);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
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
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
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
        assert_eq!(report.exit, Exit::PendingRemoval, "blocker {blocker}");
        assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
        let state = fake.state.as_ref().unwrap();
        assert!(state.pending_removal && state.restart_pending);
        assert!(!state.removed_by_user);
    }
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let report = unhook(&mut fake, &opts_unhook(None, true, true));
    assert_eq!(report.exit, Exit::PendingRemoval);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.state.as_ref().unwrap().pending_removal);
}

// -------------------------------------------------------------------------------------------------
// Rollback by run id
// -------------------------------------------------------------------------------------------------

#[test]
fn rollback_of_a_successful_register_is_a_complete_immediate_undo_then_noop_install_is_clean() {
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
    // SEC-A5: the rollback is a complete immediate undo, without a restart and without
    // PendingRemoval: lists restored, COM/AudioEngine prior restored, created context key
    // deleted, the run's journal and EngineState gone.
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert_eq!(fake.audiosrv.pid, 1000);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
    assert_eq!(log_count(&fake, "delete_state"), 1);
    assert_eq!(log_count(&fake, "delete_journal"), 1);
    // A subsequent installer no-op on the clean host leaves a clean EngineState (Registered=0,
    // nothing) with no stale PendingRemoval and no journal.
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    let state = fake.state.as_ref().expect("no-op state");
    assert!(!state.registered);
    assert!(!state.pending_removal);
    assert!(!state.restart_pending);
    assert_eq!(state.last_outcome, OUTCOME_NOTHING);
    assert!(state.last_error.is_empty());
    assert!(fake.journal.is_none());
    assert_eq!(fake.com, ComState::default());
    let doc = plan(&mut fake).expect("plan");
    assert!(!doc.registered);
    assert!(!doc.pending_removal);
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
    assert!(!fake.endpoints[1].context_key_present);
    assert!(fake.endpoints[0].context_key_present);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    let journal = fake.journal.as_ref().unwrap();
    assert_eq!(journal.endpoints.len(), 1);
    assert_eq!(journal.endpoints[0].added_by, RUN_A);
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered);
    assert!(!state.pending_removal);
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
fn rollback_restores_prior_com_values_of_an_upgrade_without_restart() {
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
    // Rollback restores the old COM values exactly, deletes the context keys this run created and
    // removes its journal and EngineState immediately; it never restarts and never leaves pending
    // state (SEC-A5), even when --restart-audio was passed.
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_A), true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, prior);
    assert_eq!(fake.audiosrv.pid, 1000);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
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
    // The context key did not exist before this run: rollback deletes what the run created
    // (SEC-A5: a complete immediate undo of the run's additions).
    assert!(!fake.endpoints[0].context_key_present);
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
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
        capture_com_written: false,
        capture_com_prior: None,
        capture_com_changed_by_run: None,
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

// -------------------------------------------------------------------------------------------------
// SEC-A1: MSI deferred driver outcome via --run-start
// -------------------------------------------------------------------------------------------------

fn run_start_options(run_start: u64) -> Options {
    Options {
        from_installer: true,
        run_start: Some(run_start),
        apo_default_on: true,
        ..Options::default()
    }
}

#[test]
fn run_start_resolves_this_runs_driver_outcome_at_run_time() {
    // Codes 30/0/2 (working driver) and 5/3 (an FxSound driver present) suppress registration.
    for code in [30, 0, 2, 5, 3] {
        let mut fake = one_endpoint_fake();
        fake.fxvad_outcome = Some(code);
        fake.fxvad_outcome_time = Some(1000);
        let report = register(&mut fake, &run_start_options(1000));
        assert_eq!(
            report.exit,
            Exit::Nothing,
            "code {code}: {:?}",
            report.lines
        );
        assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
        assert_eq!(fake.com, ComState::default());
        assert!(fake.journal.is_none());
        let state = fake.state.as_ref().expect("state ensured");
        assert!(!state.registered);
        assert_eq!(state.last_outcome, OUTCOME_NOTHING);
    }
    // A newer value works too; stale (time < run start), missing or absent values are not_run and
    // therefore register when due.
    for (outcome, time, expect_registered) in [
        (Some(0), Some(1001), false),
        (Some(30), Some(999), true),
        (Some(30), None, true),
        (None, Some(1000), true),
        (None, None, true),
        (Some(6), Some(1000), true),
        (Some(20), Some(1000), true),
    ] {
        let mut fake = one_endpoint_fake();
        fake.fxvad_outcome = outcome;
        fake.fxvad_outcome_time = time;
        let report = register(&mut fake, &run_start_options(1000));
        assert_eq!(
            report.exit,
            if expect_registered {
                Exit::Changed
            } else {
                Exit::Nothing
            },
            "{outcome:?} {time:?}: {:?}",
            report.lines
        );
        assert_eq!(
            fake.state.as_ref().unwrap().registered,
            expect_registered,
            "{outcome:?} {time:?}"
        );
    }
    // A registry read error fails closed without mutating anything.
    let mut fake = one_endpoint_fake();
    fake.fail_fxvad_outcome = true;
    let report = register(&mut fake, &run_start_options(1000));
    assert_eq!(report.exit, Exit::Failed);
    assert!(!mutated_system(&fake), "{:?}", fake.log);
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
}

// -------------------------------------------------------------------------------------------------
// SEC-A3: zero eligible endpoints never register COM / a claiming journal
// -------------------------------------------------------------------------------------------------

fn assert_nothing_registered(fake: &FakeOs) {
    assert_eq!(fake.com, ComState::default(), "no COM/AudioEngine written");
    assert!(
        fake.journal.is_none(),
        "no Done journal claiming registration"
    );
    assert_eq!(log_count(fake, "write_com"), 0);
    assert_eq!(log_count(fake, "write_journal"), 0);
    assert_eq!(log_count(fake, "set_composite"), 0);
    let state = fake.state.as_ref().expect("EngineState ensured");
    assert!(!state.registered);
    assert!(!state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_NOTHING);
    assert!(state.last_error.is_empty());
}

#[test]
fn fresh_zero_eligible_endpoints_is_a_noop_state_and_claims_no_registration() {
    // No playback device at all, fresh from-installer.
    let mut fake = FakeOs::default();
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_nothing_registered(&fake);
    assert_eq!(log_count(&fake, "schedule_finalize_task"), 0);
    let doc = plan(&mut fake).expect("plan");
    assert!(!doc.registered);
    assert!(!doc.pending_removal);

    // All endpoints ineligible (enhancements off).
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].disable_sysfx = FxValue::Present(1);
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_nothing_registered(&fake);

    // Explicit register and repair on a fresh host with zero endpoints.
    let mut fake = FakeOs::default();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Nothing);
    assert_nothing_registered(&fake);
    let mut fake = FakeOs::default();
    assert_eq!(repair(&mut fake, &reg_opts()).exit, Exit::Nothing);
    assert_nothing_registered(&fake);

    // A staged DLL on a fresh host with no eligible endpoint is still a strict no-op state.
    let mut fake = FakeOs {
        dll_staged_present: true,
        dll_staged_pe_ok: true,
        ..FakeOs::default()
    };
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_nothing_registered(&fake);
    assert!(fake.dll_final_present);
    assert!(!fake.dll_staged_present);
}

#[test]
fn repair_existing_registration_with_endpoints_absent_preserves_ownership() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let prior_com = desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll");
    assert!(com_matches(&fake.com, &prior_com));
    let prior_journal = fake.journal.clone().expect("journal");
    let prior_state = fake.state.clone().expect("state");
    // The endpoint disappears (unplugged / key gone): repair keeps every prior fact.
    fake.endpoints.clear();
    fake.context_dacls.clear();
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert!(com_matches(&fake.com, &prior_com));
    assert_eq!(fake.journal.as_ref(), Some(&prior_journal));
    assert_eq!(fake.state.as_ref(), Some(&prior_state));
    assert_eq!(log_count(&fake, "write_com"), 0);
    assert_eq!(log_count(&fake, "write_journal"), 0);
    assert_eq!(log_count(&fake, "write_state"), 0);
    assert!(fake.endpoints.is_empty());
    // From-installer upgrade with endpoints absent is also a no-op when the DLL did not change.
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_eq!(fake.journal.as_ref(), Some(&prior_journal));
    assert_eq!(fake.state.as_ref(), Some(&prior_state));
    // Upgrade with a staged DLL: existing ownership preserved, replaced DLL counts as a change
    // needing a restart (SEC-A8) even though no endpoint is currently present.
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.journal.as_ref(), Some(&prior_journal));
    assert!(com_matches(&fake.com, &prior_com));
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered);
    assert!(state.restart_pending);
    assert_eq!(state.last_outcome, OUTCOME_REGISTERED);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert_eq!(log_count(&fake, "write_journal"), 0);
}

// -------------------------------------------------------------------------------------------------
// SEC-A8: DLL replacement is a change, restart-pending included, .old cleaned after restart
// -------------------------------------------------------------------------------------------------

#[test]
fn staged_dll_replacement_counts_as_change_and_old_is_removed_after_restart() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    // Settle the registration with a restart: no restart pending, no .old left.
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(!fake.state.as_ref().unwrap().restart_pending);
    assert_eq!(fake.audiosrv.pid, 1001);
    assert!(!fake.dll_old_present);

    // Upgrade: a staged .new replaces the DLL even though COM and all lists already match.
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(!fake.dll_staged_present);
    assert!(
        !fake.dll_old_present,
        ".old deleted after the successful restart"
    );
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.audiosrv.pid, 1002);
    assert_eq!(log_count(&fake, "remove_old_dll"), 1);
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered);
    assert!(!state.restart_pending);
    assert_eq!(state.last_outcome, OUTCOME_REGISTERED);
    assert!(state.last_error.is_empty());
    assert!(
        report
            .lines
            .iter()
            .any(|line| line.contains("removed the previous APO DLL"))
    );

    // Same replacement without --restart-audio: still Changed, RestartPending = 1, .old kept.
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.dll_old_present);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered);
    assert!(state.restart_pending);
    // Blocked restart (active session): pending, .old kept.
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.active_sessions.insert(GUID_A.to_owned());
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.dll_old_present);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.state.as_ref().unwrap().restart_pending);
    fake.active_sessions.clear();

    // From-installer register with a staged .new and a working driver over an existing
    // registration: Changed (not downgraded to 2) and RestartPending = 1, never restarts.
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.clear_log();
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.state.as_ref().unwrap().restart_pending);
    assert!(fake.dll_old_present);

    // A failed .old cleanup is logged best-effort and does not fail the restart.
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.fail_remove_old_dll = true;
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert!(fake.dll_old_present);
    assert!(
        report
            .lines
            .iter()
            .any(|line| line.contains("could not remove the previous APO DLL"))
    );
    assert!(!fake.state.as_ref().unwrap().restart_pending);
}

#[test]
fn failed_repair_after_dll_replacement_keeps_restart_pending() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert_eq!(
        repair(&mut fake, &opts_repair(true, false)).exit,
        Exit::Changed
    );
    assert!(!fake.state.as_ref().unwrap().restart_pending);
    // Break COM so the repair attempts a COM write, then make that write fail after finalizing
    // the staged DLL.
    fake.com = ComState::default();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.fail_write_com = true;
    let report = repair(&mut fake, &opts_repair(false, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(fake.dll_old_present);
    let state = fake.state.as_ref().unwrap();
    assert!(state.restart_pending, "replaced DLL still needs a restart");
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    // The failed rollback left COM at its prior (default) value; a later start-now repair
    // finishes, restarts Audiosrv and cleans `.old`.
    fake.clear_faults();
    fake.clear_log();
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(!fake.dll_old_present);
    assert!(!fake.state.as_ref().unwrap().restart_pending);
    assert_eq!(log_count(&fake, "remove_old_dll"), 1);
}

#[test]
fn early_read_errors_after_dll_replacement_persist_restart_pending_and_recover() {
    for (fail_com, expected_error) in [(true, "com_read"), (false, "audiosrv_status")] {
        let mut fake = one_endpoint_fake();
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        assert_eq!(
            repair(&mut fake, &opts_repair(true, false)).exit,
            Exit::Changed
        );
        assert!(!fake.state.as_ref().unwrap().restart_pending);
        assert!(!fake.dll_old_present);
        fake.dll_staged_present = true;
        fake.dll_staged_pe_ok = true;
        if fail_com {
            fake.fail_read_com = true;
        } else {
            fake.fail_audiosrv_status = true;
        }
        let report = repair(&mut fake, &opts_repair(false, false));
        assert_eq!(
            report.exit,
            Exit::Failed,
            "{expected_error}: {:?}",
            report.lines
        );
        assert!(fake.dll_old_present);
        let state = fake.state.as_ref().expect("failed state recorded");
        assert!(state.registered, "existing registration kept");
        assert!(
            state.restart_pending,
            "{expected_error}: replaced DLL needs a restart"
        );
        assert_eq!(state.last_outcome, OUTCOME_FAILED);
        assert_eq!(state.last_error, expected_error);
        assert!(
            report
                .lines
                .iter()
                .any(|line| line.contains("restart stays pending"))
        );
        // Clear the fault: a later start-now repair finishes and removes `.old` after restart.
        fake.clear_faults();
        fake.clear_log();
        let report = repair(&mut fake, &opts_repair(true, false));
        assert_eq!(
            report.exit,
            Exit::Changed,
            "{expected_error}: {:?}",
            report.lines
        );
        assert!(!fake.dll_old_present);
        assert!(!fake.state.as_ref().unwrap().restart_pending);
        assert_eq!(log_count(&fake, "remove_old_dll"), 1);
    }
}

#[test]
fn no_endpoint_race_after_precheck_rolls_back_com_and_journal() {
    let mut fake = one_endpoint_fake();
    fake.disappear_on_first_read = true;
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(
        log_count(&fake, "write_com") == 1 && log_count(&fake, "restore_com_state") == 1,
        "{:?}",
        fake.log
    );
    let journal = fake.journal.as_ref().expect("rolled-back journal kept");
    assert_eq!(journal.stage, Stage::RolledBack);
    assert!(journal.endpoints.is_empty());
    assert!(!journal.com_written);
    let state = fake.state.as_ref().expect("failed state");
    assert!(!state.registered);
    assert!(!state.restart_pending);
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "no_endpoint");
    assert!(fake.endpoints.is_empty());
}

// -------------------------------------------------------------------------------------------------
// SEC-A2 / SEC-A4: pending removal keeps files, schedules the finalizer, finalizer finishes
// -------------------------------------------------------------------------------------------------

fn finalize(fake: &mut FakeOs) -> engine::Report {
    engine::finalize(fake, &deadline())
}

fn fake_after_reboot(fake: &mut FakeOs) {
    fake.host.boot_marker = fake.host.boot_marker.saturating_add(10_000_000_000);
}

#[test]
fn pending_unhook_schedules_finalizer_keeps_files_and_finalizes_after_reboot() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    // Fail the active-session check (as the MSI LocalSystem action in session 0 does): phase 2
    // must be deferred, the files stay loadable, and the finalizer task is scheduled.
    fake.active_check_error = true;
    fake.clear_log();
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
    assert!(
        !fake.file_cleanup_spawned,
        "installers must not delete files yet"
    );
    assert!(fake.finalize_task_present);
    assert_eq!(log_count(&fake, "schedule_finalize_task"), 1);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal);
    assert!(state.pending_remove_files);
    assert!(state.restart_pending);
    assert!(!state.registered);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_some());
    assert!(
        report
            .lines
            .iter()
            .any(|line| line.contains("removal finishes after Windows restart"))
    );

    // The same boot cannot prove the old audiodg is gone: the finalizer waits and keeps everything
    // (including when the tick-derived boot marker drifts slightly between runs).
    fake.clear_log();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
    assert!(fake.finalize_task_present);
    assert!(fake.state.as_ref().unwrap().pending_removal);
    assert_eq!(log_count(&fake, "remove_com"), 0);
    assert_eq!(log_count(&fake, "delete_journal"), 0);
    assert_eq!(log_count(&fake, "schedule_file_cleanup_after_exit"), 0);
    let base = fake.host.boot_marker;
    fake.host.boot_marker = base + 1_000_000;
    assert_eq!(finalize(&mut fake).exit, Exit::PendingRemoval);
    assert!(fake.state.as_ref().unwrap().pending_removal);
    fake.host.boot_marker = base;

    // After a Windows restart the scheduled finalizer finishes the pending removal and schedules
    // the fixed file cleanup after its own exit (uninstaller-created pending) — but only after
    // state and task cleanup succeeded.
    fake_after_reboot(&mut fake);
    fake.clear_log();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.state.is_none());
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(!fake.finalize_task_present);
    assert!(fake.file_cleanup_spawned);
    assert_eq!(log_count(&fake, "schedule_file_cleanup_after_exit"), 1);
    assert_eq!(log_count(&fake, "delete_state"), 1);
    assert_eq!(log_count(&fake, "delete_finalize_task"), 1);
    let cleanup = fake
        .log
        .iter()
        .position(|entry| entry == "schedule_file_cleanup_after_exit")
        .unwrap();
    let delete_state = fake
        .log
        .iter()
        .position(|entry| entry == "delete_state")
        .unwrap();
    let delete_task = fake
        .log
        .iter()
        .position(|entry| entry == "delete_finalize_task")
        .unwrap();
    assert!(
        delete_state < cleanup && delete_task < cleanup,
        "file cleanup is scheduled only after state and task cleanup"
    );
}

#[test]
fn app_remove_pending_finalizer_cleans_registry_and_state_only() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.clear_log();
    let report = remove(&mut fake, &opts_remove(false, false));
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
    assert!(fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned);
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal);
    assert!(!state.pending_remove_files, "app remove leaves app files");
    assert!(state.removed_by_user);

    fake_after_reboot(&mut fake);
    fake.clear_log();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(!fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned, "files stay for the app");
    assert_eq!(log_count(&fake, "schedule_file_cleanup_after_exit"), 0);
    let state = fake.state.as_ref().expect("remove keeps EngineState");
    assert!(!state.registered);
    assert!(!state.pending_removal);
    assert!(!state.pending_remove_files);
    assert!(!state.restart_pending);
    assert!(state.removed_by_user);
    assert_eq!(state.last_outcome, OUTCOME_REMOVED);
    assert!(state.last_error.is_empty());
}

#[test]
fn finalizer_noop_removes_a_stale_task_and_never_touches_registration() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.finalize_task_present = true;
    fake.clear_log();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert!(!fake.finalize_task_present);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_some());
    assert!(fake.state.is_some());
    assert_eq!(log_count(&fake, "remove_com"), 0);
    assert_eq!(log_count(&fake, "delete_journal"), 0);
    // No EngineState at all with a stale task: also just removes the task.
    let mut fake = FakeOs {
        finalize_task_present: true,
        ..FakeOs::default()
    };
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Nothing);
    assert!(!fake.finalize_task_present);
}

#[test]
fn finalizer_refuses_when_not_elevated_or_busy() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, false, false)).exit,
        Exit::PendingRemoval
    );
    for refusal in [
        Refusal::NotElevated,
        Refusal::Place(crossfx_hardening::place::PlaceRefusal::Network {
            path: r"\\server\share\crossfx-apo-setup.exe".into(),
        }),
    ] {
        fake.fail_begin_change = Some(refusal);
        fake.clear_log();
        let report = finalize(&mut fake);
        assert_eq!(report.exit, Exit::Refused);
        assert!(!mutated_system(&fake), "{:?}", fake.log);
        assert!(fake.state.as_ref().unwrap().pending_removal);
        assert!(fake.finalize_task_present);
    }
}

#[test]
fn finalizer_task_create_failure_keeps_pending_and_says_rerun_after_restart() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.fail_schedule_finalize = true;
    let report = remove(&mut fake, &opts_remove(false, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(!fake.finalize_task_present);
    assert!(fake.state.as_ref().unwrap().pending_removal);
    assert!(fake.journal.is_some());
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    let text = report.lines.join("\n");
    assert!(text.contains("could not be scheduled"), "{text}");
    assert!(text.contains("unhook --restart-audio"), "{text}");
    assert!(text.contains("after Windows restarts"), "{text}");
}

#[test]
fn finalizer_task_delete_failure_restores_pending_state_and_stays_recoverable() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, false, false)).exit,
        Exit::PendingRemoval
    );
    fake_after_reboot(&mut fake);
    fake.fail_delete_finalize = true;
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(fake.finalize_task_present);
    let state = fake.state.as_ref().expect("pending state restored");
    assert!(state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "task_delete");
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
    assert!(
        report
            .lines
            .iter()
            .any(|line| line.contains("scheduled finalizer task could not be removed"))
    );
    // Retrying on the next start finishes cleanly with the restored state and task.
    fake.clear_faults();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.state.is_none());
    assert!(!fake.finalize_task_present);
    // A stale task with no pending removal and a failed delete is surfaced too.
    let mut fake = FakeOs {
        finalize_task_present: true,
        fail_delete_finalize: true,
        ..FakeOs::default()
    };
    assert_eq!(finalize(&mut fake).exit, Exit::Failed);
    // If the pending state cannot even be restored after the task delete failed, the state stays
    // gone and the task removes itself cleanly at the next start.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, false, false)).exit,
        Exit::PendingRemoval
    );
    fake_after_reboot(&mut fake);
    fake.fail_delete_finalize = true;
    fake.fail_write_state = true;
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(fake.state.is_none());
    assert!(fake.finalize_task_present);
    assert!(
        report
            .lines
            .iter()
            .any(|line| line.contains("pending state could not be restored"))
    );
    fake.clear_faults();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert!(!fake.finalize_task_present);
    assert!(fake.state.is_none());
}

#[test]
fn finalizer_rescan_cleans_all_four_lists_and_fails_closed_on_unreadable() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_check_error = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::PendingRemoval
    );
    fake_after_reboot(&mut fake);
    // Another endpoint carries our CLSID in all four lists (tampered/stray), beside foreign
    // entries: the finalizer's bounded rescan removes only our CLSID and preserves the foreign
    // ones, then finishes phase 2.
    let mut other = bare_endpoint(GUID_B);
    other.composite_efx = FxValue::Present(vec![CLSID.to_owned(), VENDOR.to_owned()]);
    other.single_efx = FxValue::Present(vec![VENDOR.to_owned(), CLSID.to_owned()]);
    other.composite_mfx = FxValue::Present(vec![OTHER.to_owned(), CLSID.to_owned()]);
    other.single_mfx = FxValue::Present(vec![CLSID.to_owned()]);
    fake.endpoints.push(other);
    fake.clear_log();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.state.is_none());
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(!fake.finalize_task_present);
    assert!(fake.file_cleanup_spawned);
    assert_eq!(
        fake.endpoints[1].composite_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[1].single_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[1].composite_mfx,
        FxValue::Present(vec![OTHER.to_owned()])
    );
    assert_eq!(fake.endpoints[1].single_mfx, FxValue::Absent);

    // A malformed list fails closed before any registry deletion, keeping pending state, COM,
    // context keys, journal and task for the next retry.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_check_error = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::PendingRemoval
    );
    fake_after_reboot(&mut fake);
    let mut bad = bare_endpoint(GUID_B);
    bad.composite_mfx = FxValue::Malformed;
    bad.single_efx = FxValue::Present(vec![CLSID.to_owned()]);
    fake.endpoints.push(bad);
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_some());
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal);
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "list_unreadable");
    // Once fixed, the next finalizer run cleans and finishes.
    fake.endpoints.pop();
    fake.clear_log();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.state.is_none());
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
    assert!(!fake.finalize_task_present);
    assert!(fake.file_cleanup_spawned);

    // A write failure on a single-list cleanup also keeps everything pending and retries.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_check_error = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::PendingRemoval
    );
    fake_after_reboot(&mut fake);
    let mut other = bare_endpoint(GUID_B);
    other.single_efx = FxValue::Present(vec![CLSID.to_owned(), VENDOR.to_owned()]);
    fake.endpoints.push(other);
    fake.fail_fx_list_for = Some((GUID_B.to_owned(), crate::os::FxList::SingleEfx));
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned);
    assert_eq!(fake.state.as_ref().unwrap().last_error, "unhook_write");
    assert!(fake.journal.is_some());
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    fake.clear_faults();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.state, None);
    assert_eq!(
        fake.endpoints[1].single_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert!(fake.file_cleanup_spawned);
}

#[test]
fn finalizer_file_cleanup_failure_keeps_pending_state_and_task() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_check_error = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::PendingRemoval
    );
    fake_after_reboot(&mut fake);
    fake.fail_file_cleanup = true;
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(fake.finalize_task_present);
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal);
    assert!(state.pending_remove_files);
    assert_eq!(state.last_error, "file_cleanup");
}

#[test]
fn reinstall_before_reboot_clears_pending_remove_files_so_the_finalizer_keeps_new_files() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_check_error = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::PendingRemoval
    );
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_remove_files);
    assert!(fake.finalize_task_present);
    // A reinstall runs register --from-installer (driver working -> NoopEnsureState): the
    // scheduled finalizer must clean registry/journal/state but leave the reinstalled files.
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal);
    assert!(!state.pending_remove_files);
    fake_after_reboot(&mut fake);
    fake.clear_log();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.state.is_none());
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());
    assert!(!fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned, "reinstalled files stay");
}

#[test]
fn manual_unhook_after_scheduler_failure_cleans_files_after_completion() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_sessions.insert(GUID_A.to_owned());
    fake.fail_schedule_finalize = true;
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(!fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned);
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal);
    assert!(state.pending_remove_files, "uninstaller-created pending");
    // Manual completion after the restart finishes phase 2 and schedules the same fixed
    // post-exit file cleanup, so no dangling APO helper/DLL remain.
    fake.active_sessions.clear();
    fake.clear_log();
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
    assert!(!fake.finalize_task_present);
    assert!(fake.file_cleanup_spawned);
    assert_eq!(log_count(&fake, "schedule_file_cleanup_after_exit"), 1);
    assert!(
        report
            .lines
            .iter()
            .any(|line| { line.contains("APO files will be removed after this process exits") })
    );
}

#[test]
fn manual_unhook_task_delete_failure_keeps_files_and_fails_without_cleanup() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_check_error = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::PendingRemoval
    );
    assert!(fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned);
    // Manual completion after the restart cannot delete the scheduled task: it must fail
    // nonzero, keep the helper/DLL (no post-exit cleanup spawn) so the remaining ONSTART task
    // can run, find no pending state and remove itself at the next start.
    fake.active_check_error = false;
    fake.fail_delete_finalize = true;
    fake.clear_log();
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
    assert!(fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned);
    assert_eq!(log_count(&fake, "schedule_file_cleanup_after_exit"), 0);
    assert!(report.lines.iter().any(|line| {
        line.contains("could not remove the scheduled finalizer task")
            && line.contains("APO files stay in place")
            && line.contains("removes itself at the next Windows start")
    }));
    // The remaining task runs `finalize` with no pending state and removes itself cleanly.
    fake.clear_faults();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert!(!fake.finalize_task_present);
    assert!(fake.state.is_none());
}

#[test]
fn manual_unhook_file_cleanup_schedule_failure_reports_failed() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_sessions.insert(GUID_A.to_owned());
    fake.fail_schedule_finalize = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::Failed
    );
    fake.active_sessions.clear();
    fake.fail_schedule_finalize = false;
    fake.fail_file_cleanup = true;
    fake.clear_log();
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(fake.state.is_none());
    assert!(!fake.file_cleanup_spawned);
    assert!(
        report
            .lines
            .iter()
            .any(|line| { line.contains("the APO files could not be scheduled for removal") })
    );
}

#[test]
fn finalizer_state_delete_failure_keeps_pending_and_skips_file_cleanup() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_check_error = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::PendingRemoval
    );
    fake_after_reboot(&mut fake);
    fake.fail_delete_state = true;
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(!fake.file_cleanup_spawned);
    assert!(fake.finalize_task_present);
    let state = fake.state.as_ref().expect("pending state kept");
    assert!(state.pending_removal);
    assert!(state.pending_remove_files);
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "state_delete");
    // Registry cleanup already done, but files/task wait for the retry.
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    fake.clear_faults();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.state.is_none());
    assert!(!fake.finalize_task_present);
    assert!(fake.file_cleanup_spawned);
}

#[test]
fn finalizer_file_cleanup_restore_failure_leaves_task_self_removable() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_check_error = true;
    assert_eq!(
        unhook(&mut fake, &opts_unhook(None, true, false)).exit,
        Exit::PendingRemoval
    );
    fake_after_reboot(&mut fake);
    fake.fail_file_cleanup = true;
    fake.fail_write_state = true;
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(fake.state.is_none());
    assert!(fake.finalize_task_present);
    assert!(!fake.file_cleanup_spawned);
    assert!(
        report
            .lines
            .iter()
            .any(|line| line.contains("state restored=false, task restored=true"))
    );
    fake.clear_faults();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert!(!fake.finalize_task_present);
}

#[test]
fn later_restart_unhook_removes_the_scheduled_finalizer_task() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert_eq!(
        remove(&mut fake, &opts_remove(false, false)).exit,
        Exit::PendingRemoval
    );
    assert!(fake.finalize_task_present);
    assert_eq!(
        remove(&mut fake, &opts_remove(true, false)).exit,
        Exit::Changed
    );
    assert!(!fake.finalize_task_present);
}

// -------------------------------------------------------------------------------------------------
// SEC-A6: endpoint read errors fail closed during removal
// -------------------------------------------------------------------------------------------------

#[test]
fn remove_endpoint_read_error_keeps_com_context_journal() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.fail_read_endpoint = Some(GUID_A.to_owned());
    fake.clear_log();
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_some());
    assert_ne!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(log_count(&fake, "remove_com"), 0);
    let state = fake.state.as_ref().unwrap();
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "residue");
    // Clearing the fault lets a later run finish.
    fake.clear_faults();
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
}

#[test]
fn remove_endpoint_list_error_keeps_com_context_journal() {
    // Rescan failure after phase 1.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.list_endpoint_calls = 0;
    fake.fail_list_endpoints_at = Some(2);
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_some());
    assert_eq!(log_count(&fake, "remove_com"), 0);
    let state = fake.state.as_ref().unwrap();
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "scan_failed");
    // Initial enumeration failure: nothing is written or deleted.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.list_endpoint_calls = 0;
    fake.fail_list_endpoints_at = Some(1);
    fake.clear_log();
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "remove_com"), 0);
    assert_eq!(log_count(&fake, "delete_composite"), 0);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    assert!(fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_some());
}

#[test]
fn register_endpoint_list_and_read_errors_fail_closed_without_claiming_registration() {
    // Enumeration error before any write.
    let mut fake = one_endpoint_fake();
    fake.fail_list_endpoints_at = Some(1);
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(!mutated_system(&fake), "{:?}", fake.log);
    assert_eq!(fake.com, ComState::default());
    assert!(fake.journal.is_none());

    // Read error in the loop: no endpoint gets registered; COM/journal are rolled back.
    let mut fake = one_endpoint_fake();
    fake.fail_read_endpoint = Some(GUID_A.to_owned());
    let report = register(&mut fake, &reg_opts());
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert_eq!(
        fake.journal.as_ref().map(|j| j.stage),
        Some(Stage::RolledBack)
    );
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    let state = fake.state.as_ref().expect("state");
    assert!(!state.registered);
    assert_eq!(state.last_outcome, OUTCOME_FAILED);
    assert_eq!(state.last_error, "endpoint_read");
}

#[test]
fn active_render_sessions_with_empty_guids_is_fail_closed() {
    use crate::os::Os as _;
    let mut fake = FakeOs::default();
    assert!(fake.active_render_sessions(&[]));
    // And the removal path treats an empty affected set as uncertain rather than free.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    // Tampered journal with no listed endpoint: affected is true (tampered) while there is no
    // GUID to inspect; the uncertain set must not allow a restart.
    fake.endpoints[0].composite_efx = FxValue::Absent;
    fake.endpoints[0].efx_modes = FxValue::Absent;
    fake.journal_tampered = true;
    let report = remove(&mut fake, &opts_remove(true, false));
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.state.as_ref().unwrap().pending_removal);
}

// -------------------------------------------------------------------------------------------------
// SEC-A7: SAC cleanup rescans uncovered listed endpoints even with a Done journal
// -------------------------------------------------------------------------------------------------

#[test]
fn sac_cleanup_with_done_journal_removes_uncovered_listed_endpoint() {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert_eq!(fake.journal.as_ref().unwrap().stage, Stage::Done);
    // A second render endpoint has our CLSID without a journal entry (e.g. user-edited
    // FxProperties): under SAC enforcing it must be removed, not wedge cleanup with exit 20.
    let mut other = bare_endpoint(GUID_B);
    other.composite_efx = FxValue::Present(vec![CLSID.to_owned()]);
    other.single_efx = FxValue::Present(vec![VENDOR.to_owned(), CLSID.to_owned()]);
    other.composite_mfx = FxValue::Present(vec![CLSID.to_owned(), OTHER.to_owned()]);
    other.single_mfx = FxValue::Present(vec![CLSID.to_owned()]);
    fake.endpoints.push(other);
    fake.host.sac_enforcing = true;
    fake.clear_log();
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert_eq!(fake.endpoints[0].efx_modes, FxValue::Absent);
    assert_eq!(fake.endpoints[1].composite_efx, FxValue::Absent);
    assert_eq!(
        fake.endpoints[1].single_efx,
        FxValue::Present(vec![VENDOR.to_owned()])
    );
    assert_eq!(
        fake.endpoints[1].composite_mfx,
        FxValue::Present(vec![OTHER.to_owned()])
    );
    assert_eq!(fake.endpoints[1].single_mfx, FxValue::Absent);
    assert!(com_matches(
        &fake.com,
        &desired_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll")
    ));
    let state = fake.state.as_ref().unwrap();
    assert!(!state.registered);
    assert_eq!(state.last_outcome, OUTCOME_NOTHING);
    assert_eq!(state.last_error, "smart_app_control");
    assert!(state.restart_pending);
    assert!(state.pending_removal);
    assert!(!state.pending_remove_files);
    assert!(fake.finalize_task_present);
    assert_eq!(fake.journal.as_ref().unwrap().stage, Stage::Removing);
    // The scheduled finalizer finishes the registry cleanup after a reboot, keeping app files.
    fake_after_reboot(&mut fake);
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.endpoints[0].context_key_present);
    assert!(fake.journal.is_none());
    assert!(fake.state.is_none());
    assert!(!fake.file_cleanup_spawned);
}

// -------------------------------------------------------------------------------------------------
// SEC-A6/negative parsing: random CLI and journal bytes never panic
// -------------------------------------------------------------------------------------------------

#[test]
fn random_cli_and_journal_inputs_never_panic() {
    fn next(seed: &mut u64) -> u64 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *seed >> 33
    }
    let mut seed = 0x1234_5678_9abc_def0_u64;
    for _ in 0..2000 {
        let len = (next(&mut seed) % 48) as usize;
        let arg: String = (0..len)
            .map(|_| {
                let r = next(&mut seed);
                let choices = b"--=runstartrecordidvdll0189abcXYZ_/\\{}:' \t";
                choices[(r as usize) % choices.len()] as char
            })
            .collect();
        let args: Vec<String> = arg.split_whitespace().take(4).map(str::to_owned).collect();
        let _ = cli::parse(&args);
        let _ = cli::parse(&[arg.clone(), "--dll=x".to_owned()]);
        let _ = cli::parse_record_id(&arg);
        let _ = cli::parse_run_start(&arg);
        let json_like: String = (0..len)
            .map(|_| {
                let r = next(&mut seed);
                let choices = b"{}[]\":,truefalsn0123456789-._\\ ";
                choices[(r as usize) % choices.len()] as char
            })
            .collect();
        if let Ok(journal) = serde_json::from_str::<Journal>(&json_like) {
            let _ = validate_journal(&journal);
        }
        let _ = serde_json::from_str::<EngineState>(&json_like);
    }
}

// -------------------------------------------------------------------------------------------------
// 1.2.1: capture-only register/repair and per-side removal
// -------------------------------------------------------------------------------------------------

#[test]
fn capture_only_register_and_repair_never_touch_render() {
    let mut fake = one_endpoint_fake();
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.mic_apo_due = Some(MIC_GUID.to_owned());
    let render_before = fake.endpoints[0].clone();
    let options = Options {
        capture_only: true,
        apo_default_on: true,
        ..Options::default()
    };
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
    assert!(com_present(&fake.capture_com));
    assert_eq!(
        fake.endpoints[0], render_before,
        "render endpoint untouched"
    );
    assert_eq!(log_count(&fake, "set_composite"), 0);
    assert_eq!(log_count(&fake, "write_com"), 0);
    assert_eq!(log_count(&fake, "write_capture_com"), 1);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    let state = fake.state.as_ref().expect("state");
    assert!(!state.registered);
    assert!(state.capture_restart_pending);
    assert!(!state.restart_pending);

    // Repair with an empty render endpoint list must not fail closed on render: the capture
    // restart rule looks only at capture endpoints and recording sessions.
    fake.endpoints.clear();
    fake.clear_log();
    let repair_options = Options {
        capture_only: true,
        restart_audio: true,
        apo_default_on: true,
        ..Options::default()
    };
    let report = repair(&mut fake, &repair_options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.audiosrv.pid, 1001);
    let state = fake.state.as_ref().expect("state");
    assert!(!state.capture_restart_pending);
    assert_eq!(state.capture_audiosrv_pid, 0);
    assert_eq!(state.capture_boot_id, 0);
    assert!(!state.registered);
    assert!(!state.restart_pending);
}

#[test]
fn capture_only_restart_waits_for_active_recording_and_keeps_render_pending() {
    let mut fake = one_endpoint_fake();
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.mic_apo_due = Some(MIC_GUID.to_owned());
    let options = Options {
        capture_only: true,
        apo_default_on: true,
        ..Options::default()
    };
    assert_eq!(register(&mut fake, &options).exit, Exit::Changed);
    {
        let state = fake.state.as_mut().unwrap();
        state.restart_pending = true;
        state.audiosrv_pid = fake.audiosrv.pid;
    }
    fake.active_capture.insert(MIC_GUID.to_owned());
    fake.clear_log();
    let repair_options = Options {
        capture_only: true,
        restart_audio: true,
        apo_default_on: true,
        ..Options::default()
    };
    let report = repair(&mut fake, &repair_options);
    assert_ne!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(
        fake.active_capture_check_calls
            .iter()
            .any(|call| call == &vec![MIC_GUID.to_owned()]),
        "{:?}",
        fake.active_capture_check_calls
    );
    let state = fake.state.as_ref().unwrap();
    assert!(state.capture_restart_pending);
    assert!(state.restart_pending, "render pending untouched");
    assert_eq!(
        log_count(&fake, "active_render_sessions"),
        0,
        "capture-only restart never uses the render-session fail-closed check"
    );
}

#[test]
fn capture_only_refuses_tampered_journal_bad_hosts_and_foreign_dll_without_writes() {
    let base = || {
        let mut fake = one_endpoint_fake();
        fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
        fake.mic_apo_due = Some(MIC_GUID.to_owned());
        fake
    };
    let options = Options {
        capture_only: true,
        restart_audio: true,
        apo_default_on: true,
        ..Options::default()
    };
    let mut fake = base();
    fake.journal_tampered = true;
    fake.clear_log();
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::JournalTampered, "{:?}", report.lines);
    assert!(!mutated_system(&fake), "{:?}", fake.log);
    assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));

    for edit in [
        |fake: &mut FakeOs| fake.host.windows_build = Some(19045),
        |fake: &mut FakeOs| fake.host.sac_enforcing = true,
        |fake: &mut FakeOs| fake.host.console_user_sid = None,
        |fake: &mut FakeOs| fake.host.native_arch = NativeArch::Arm64,
    ] {
        let mut fake = base();
        edit(&mut fake);
        fake.clear_log();
        let report = register(&mut fake, &options);
        assert_eq!(report.exit, Exit::Refused, "{:?}", report.lines);
        assert!(!mutated_system(&fake), "{:?}", fake.log);
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
    }

    let mut fake = base();
    fake.dll_final_present = false;
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = false;
    fake.clear_log();
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::WrongArchOrDll, "{:?}", report.lines);
    assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
}

fn register_render_and_capture() -> FakeOs {
    let mut fake = one_endpoint_fake();
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.mic_apo_due = Some(MIC_GUID.to_owned());
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert!(com_present(&fake.com));
    assert!(com_present(&fake.capture_com));
    assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
    fake
}

#[test]
fn remove_capture_only_leaves_render_registration_intact() {
    let mut fake = register_render_and_capture();
    fake.clear_log();
    let options = Options {
        capture_only: true,
        restart_audio: true,
        apo_default_on: true,
        ..Options::default()
    };
    let report = remove(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
    assert!(!com_present(&fake.capture_com));
    assert!(com_present(&fake.com), "render COM stays");
    assert!(
        matches!(&fake.endpoints[0].composite_efx, FxValue::Present(list) if list.iter().any(|e| e.eq_ignore_ascii_case(CLSID)))
    );
    let journal = fake.journal.as_ref().expect("render journal kept");
    assert!(journal.endpoints.iter().all(|entry| entry.flow == "render"));
    assert!(journal.endpoints.iter().any(|entry| entry.guid == GUID_A));
    let state = fake.state.as_ref().expect("state");
    assert!(state.registered, "render remains registered");
    assert!(!state.capture_restart_pending);
    assert_eq!(state.capture_audiosrv_pid, 0);
}

#[test]
fn remove_render_only_leaves_capture_registration_and_journal_intact() {
    let mut fake = register_render_and_capture();
    fake.clear_log();
    let options = Options {
        render_only: true,
        restart_audio: true,
        apo_default_on: true,
        ..Options::default()
    };
    let report = remove(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.com, ComState::default(), "render COM removed");
    assert!(
        !matches!(&fake.endpoints[0].composite_efx, FxValue::Present(list) if list.iter().any(|e| e.eq_ignore_ascii_case(CLSID))),
        "render lists cleared"
    );
    assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
    assert!(com_present(&fake.capture_com), "capture COM stays");
    let journal = fake.journal.as_ref().expect("capture journal kept");
    assert_eq!(journal.stage, Stage::Done);
    assert_eq!(journal.endpoints.len(), 1);
    assert!(
        journal
            .endpoints
            .iter()
            .all(|entry| entry.flow == "capture")
    );
    let state = fake.state.as_ref().expect("state");
    assert!(!state.registered);
    assert!(state.removed_by_user);
    assert!(!state.pending_removal);
}

#[test]
fn render_only_pending_finalizer_preserves_capture() {
    let mut fake = register_render_and_capture();
    fake.clear_log();
    let options = Options {
        render_only: true,
        restart_audio: false,
        apo_default_on: true,
        ..Options::default()
    };
    let report = remove(&mut fake, &options);
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
    assert!(fake.finalize_task_present);
    let journal = fake.journal.as_ref().expect("journal kept while pending");
    assert!(
        journal
            .endpoints
            .iter()
            .any(|entry| entry.flow == "capture")
    );
    assert!(journal.endpoints.iter().any(|entry| entry.flow == "render"));

    fake_after_reboot(&mut fake);
    fake.clear_log();
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(!fake.finalize_task_present);
    assert_eq!(fake.com, ComState::default(), "render COM removed");
    assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
    assert!(com_present(&fake.capture_com), "capture COM preserved");
    let journal = fake.journal.as_ref().expect("capture journal preserved");
    assert_eq!(journal.stage, Stage::Done);
    assert_eq!(journal.endpoints.len(), 1);
    assert!(
        journal
            .endpoints
            .iter()
            .all(|entry| entry.flow == "capture")
    );
    let state = fake.state.as_ref().expect("state");
    assert!(!state.pending_removal);
    assert!(!state.registered);
    assert!(state.removed_by_user);
    assert!(
        report
            .lines
            .iter()
            .any(|line| line.contains("microphone registration stays")),
        "{:?}",
        report.lines
    );
}

fn settled_render_registration() -> FakeOs {
    let mut fake = one_endpoint_fake();
    // No capture registration: the microphone is not due in these tests.
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    assert!(fake.state.as_ref().is_some_and(|state| state.registered));
    // Simulate a render registration that is already live (restart settled).
    let report = repair(&mut fake, &opts_repair(true, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    let state = fake.state.as_ref().expect("state");
    assert!(state.registered);
    assert!(!state.restart_pending);
    assert!(!state.capture_restart_pending);
    assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
    fake
}

#[test]
fn capture_only_dll_replacement_records_and_restarts_live_render_registration() {
    // Staged DLL, render registered, capture not registered, restart requested and allowed:
    // the shared DLL replacement restarts Audiosrv, cleans .old and settles the pending state.
    let mut fake = settled_render_registration();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.clear_log();
    let options = Options {
        capture_only: true,
        restart_audio: true,
        apo_default_on: true,
        ..Options::default()
    };
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(!fake.dll_staged_present);
    assert!(
        !fake.dll_old_present,
        ".old removed after the successful restart"
    );
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert_eq!(fake.audiosrv.pid, 1002);
    let state = fake.state.as_ref().expect("state");
    assert!(state.registered, "render stays registered");
    assert!(!state.restart_pending);
    assert!(!state.capture_restart_pending);
    assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
    // The render journal and COM are untouched.
    let journal = fake.journal.as_ref().expect("render journal kept");
    assert!(journal.endpoints.iter().any(|entry| entry.flow == "render"));
    assert!(com_present(&fake.com), "render COM stays");

    // Blocked by an active render session: no restart, render RestartPending stays, .old kept.
    let mut fake = settled_render_registration();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.active_sessions.insert(GUID_A.to_owned());
    fake.clear_log();
    fake.active_check_calls.clear();
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.dll_old_present);
    assert_eq!(
        fake.active_check_calls,
        vec![vec![GUID_A.to_owned()]],
        "the render session check runs for the shared DLL replacement"
    );
    let state = fake.state.as_ref().expect("state");
    assert!(state.registered);
    assert!(state.restart_pending, "render restart pending is recorded");
    assert!(!state.capture_restart_pending);

    // No restart requested: pending is recorded and no Audiosrv restart runs.
    let mut fake = settled_render_registration();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.clear_log();
    let report = register(
        &mut fake,
        &Options {
            capture_only: true,
            restart_audio: false,
            apo_default_on: true,
            ..Options::default()
        },
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.dll_old_present);
    assert!(fake.state.as_ref().expect("state").restart_pending);
}

#[test]
fn capture_only_restart_settles_an_older_render_restart_pending() {
    let mut fake = register_render_and_capture();
    {
        let state = fake.state.as_mut().expect("state");
        assert!(state.restart_pending);
        assert!(state.capture_restart_pending);
    }
    fake.clear_log();
    let report = repair(
        &mut fake,
        &Options {
            capture_only: true,
            restart_audio: true,
            apo_default_on: true,
            ..Options::default()
        },
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    let state = fake.state.as_ref().expect("state");
    assert!(!state.capture_restart_pending);
    assert_eq!(state.capture_audiosrv_pid, 0);
    assert_eq!(state.capture_boot_id, 0);
    assert!(
        !state.restart_pending,
        "the restarted Audiosrv loaded the render registration too"
    );
}

#[test]
fn capture_only_never_revives_a_render_restart_pending_of_an_earlier_boot() {
    let options = Options {
        capture_only: true,
        restart_audio: true,
        apo_default_on: true,
        ..Options::default()
    };
    // Render registered without a restart, then Windows restarted: the flag is still 1, but its
    // boot marker says it is over. The microphone is set up afterwards.
    let after_reboot = || {
        let mut fake = one_endpoint_fake();
        fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        assert!(fake.state.as_ref().unwrap().restart_pending);
        fake_after_reboot(&mut fake);
        fake.mic_apo_due = Some(MIC_GUID.to_owned());
        fake
    };
    let mut fake = after_reboot();
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
    assert!(!fake.state.as_ref().unwrap().restart_pending);

    // A failed restart keeps the old marker, so the old flag stays over.
    let mut fake = after_reboot();
    let before = fake.state.clone().unwrap();
    fake.fail_restart_audio = true;
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    let state = fake.state.as_ref().unwrap();
    assert_eq!(state.boot_id, before.boot_id);
    assert_eq!(state.audiosrv_pid, before.audiosrv_pid);
    assert!(state.capture_restart_pending);

    // A DLL replaced now makes the render restart really pending: with this boot's marker.
    let mut fake = after_reboot();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.active_sessions.insert(GUID_A.to_owned());
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    let state = fake.state.as_ref().unwrap();
    assert!(state.restart_pending);
    assert_eq!(state.boot_id, fake.host.boot_marker);
}

#[test]
fn failed_capture_sync_keeps_an_active_capture_restart_pending() {
    let mut fake = settled_render_registration();
    let aud_pid = fake.audiosrv.pid;
    {
        let state = fake.state.as_mut().expect("state");
        state.capture_restart_pending = true;
        state.capture_audiosrv_pid = aud_pid;
        state.capture_boot_id = fake.host.boot_marker;
    }
    fake.mic_apo_due = Some(String::new());
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.fail_list_capture_endpoints = true;
    fake.clear_log();
    let options = Options {
        capture_only: true,
        restart_audio: true,
        apo_default_on: true,
        ..Options::default()
    };
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    let state = fake.state.as_ref().expect("state");
    assert!(
        state.capture_restart_pending,
        "a failed capture sync must not clear the active capture pending marker"
    );
    assert_eq!(state.capture_audiosrv_pid, aud_pid);
    assert_eq!(state.capture_boot_id, fake.host.boot_marker);
}

// -------------------------------------------------------------------------------------------------
// The installer over a microphone-only registration (R2-1, R2-5)
// -------------------------------------------------------------------------------------------------

fn capture_only_options() -> Options {
    Options {
        capture_only: true,
        apo_default_on: true,
        ..Options::default()
    }
}

/// A user who only set the microphone up (`register --capture-only`), the pending restart settled,
/// and whose next installer has staged a new DLL.
fn microphone_only_then_staged_dll() -> FakeOs {
    let mut fake = one_endpoint_fake();
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.mic_apo_due = Some(MIC_GUID.to_owned());
    let report = register(&mut fake, &capture_only_options());
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
    let state = fake.state.as_mut().expect("state");
    assert!(!state.registered);
    state.capture_restart_pending = false;
    state.capture_audiosrv_pid = 0;
    state.capture_boot_id = 0;
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake.clear_log();
    fake
}

fn assert_render_untouched(fake: &FakeOs) {
    assert_eq!(fake.com, ComState::default(), "no render COM");
    assert_eq!(fake.endpoints, vec![bare_endpoint(GUID_A)]);
    assert!(!fake.state.as_ref().is_some_and(|state| state.registered));
}

fn assert_microphone_kept(fake: &FakeOs) {
    assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
    assert!(com_present(&fake.capture_com));
    let journal = fake.journal.as_ref().expect("the microphone's journal");
    assert!(validate_journal(journal));
    assert!(
        journal
            .endpoints
            .iter()
            .any(|e| e.flow == "capture" && e.guid == MIC_GUID)
    );
}

#[test]
fn from_installer_never_reads_a_microphone_only_journal_as_a_render_registration() {
    // A working driver, and an explicit cable: neither may get the render APO.
    for (outcome, mode) in [
        (DriverOutcome::Code(0), None),
        (DriverOutcome::NotRun, Some("cable".to_owned())),
    ] {
        let mut fake = microphone_only_then_staged_dll();
        fake.saved_audio_mode = mode;
        let journal = fake.journal.clone();
        let report = register(&mut fake, &from_installer_options(outcome, true));
        assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
        assert_render_untouched(&fake);
        assert_microphone_kept(&fake);
        assert_eq!(fake.journal, journal);
        // The microphone gets the new DLL, and the restart it still needs is recorded.
        assert!(!fake.dll_staged_present);
        assert!(fake.dll_old_present);
        assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
        let state = fake.state.as_ref().expect("state");
        assert!(state.capture_restart_pending);
        assert_eq!(state.capture_audiosrv_pid, fake.audiosrv.pid);
        assert_eq!(state.capture_boot_id, fake.host.boot_marker);
        assert!(!state.restart_pending);
        // The same installer again: nothing staged, nothing to do.
        let report = register(&mut fake, &from_installer_options(outcome, true));
        assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    }
}

#[test]
fn from_installer_after_a_render_only_removal_still_updates_the_microphones_dll() {
    let mut fake = register_render_and_capture();
    let report = remove(
        &mut fake,
        &Options {
            render_only: true,
            restart_audio: true,
            apo_default_on: true,
            ..Options::default()
        },
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    let endpoints = fake.endpoints.clone();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(!fake.dll_staged_present);
    assert_eq!(fake.endpoints, endpoints);
    assert_eq!(fake.com, ComState::default());
    assert_microphone_kept(&fake);
    let state = fake.state.as_ref().expect("state");
    assert!(state.removed_by_user);
    assert!(!state.registered);
    assert!(state.capture_restart_pending);
}

#[test]
fn from_installer_reports_a_dll_it_could_not_replace_and_keeps_the_microphone() {
    let mut fake = microphone_only_then_staged_dll();
    fake.fail_finalize_dll = true;
    let options = from_installer_options(DriverOutcome::Code(0), true);
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_render_untouched(&fake);
    assert_microphone_kept(&fake);

    let mut fake = microphone_only_then_staged_dll();
    fake.dll_staged_pe_ok = false;
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::WrongArchOrDll, "{:?}", report.lines);
    assert_render_untouched(&fake);
    assert_microphone_kept(&fake);

    // Without a microphone registration the no-op leaves the staged file for a later set-up.
    let mut fake = one_endpoint_fake();
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert!(fake.dll_staged_present);
    assert_eq!(log_count(&fake, "finalize_dll"), 0);
}

#[test]
fn a_dll_replaced_for_the_render_apo_marks_the_microphone_pending_too() {
    // An upgrade with both APOs registered and settled.
    let mut fake = register_render_and_capture();
    assert_eq!(
        repair(&mut fake, &opts_repair(true, false)).exit,
        Exit::Changed
    );
    assert!(!fake.state.as_ref().unwrap().capture_restart_pending);
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered && state.restart_pending);
    assert!(state.capture_restart_pending);
    assert_eq!(state.capture_audiosrv_pid, fake.audiosrv.pid);

    // The render APO is due, but no playback endpoint is eligible.
    let mut fake = microphone_only_then_staged_dll();
    fake.endpoints.clear();
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::NotRun, true),
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_microphone_kept(&fake);
    let state = fake.state.as_ref().unwrap();
    assert!(!state.registered);
    assert!(state.capture_restart_pending);
}

#[test]
fn rollback_over_a_microphone_only_journal_keeps_it_and_claims_no_render_registration() {
    let mut fake = microphone_only_then_staged_dll();
    let capture_entries = fake.journal.as_ref().unwrap().endpoints.clone();
    // The render APO is due here (no driver, `auto`), then Windows Installer rolls back.
    let mut options = from_installer_options(DriverOutcome::NotRun, true);
    options.record_id = Some(RUN_B.into());
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.state.as_ref().unwrap().registered);

    let report = unhook(&mut fake, &opts_unhook(Some(RUN_B), false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_render_untouched(&fake);
    assert_microphone_kept(&fake);
    let journal = fake.journal.as_ref().unwrap();
    assert_eq!(journal.endpoints, capture_entries);
    assert!(journal.capture_com_written);
    assert!(!journal.com_written);
    assert!(journal.com_prior.is_none());
    let state = fake.state.as_ref().unwrap();
    assert!(!state.restart_pending);
    assert!(
        state.capture_restart_pending,
        "the replaced DLL still has to load for the microphone"
    );
    // The next installer with a working driver leaves the render APO alone.
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_render_untouched(&fake);
}

#[test]
fn records_of_earlier_versions_still_lead_to_the_right_installer_decision() {
    // 1.2.1/1.2.2 rolled back over a microphone and left Registered = 1 with no render entry.
    let mut fake = microphone_only_then_staged_dll();
    {
        let state = fake.state.as_mut().unwrap();
        state.registered = true;
        state.version = "1.2.2".into();
        state.last_outcome = OUTCOME_ROLLED_BACK.into();
    }
    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_render_untouched(&fake);
    assert_microphone_kept(&fake);

    // A 1.2.0 journal has no capture fields at all: it is still read, and still an earlier
    // render registration, with or without the state and with the endpoint list reset meanwhile.
    let json = format!(
        r#"{{"schema":1,"version":"1.2.0","run_id":"{RUN_A}","stage":"done",
        "dll_path":"C:\\Program Files\\CrossFX\\crossfx_apo.dll","com_written":true,
        "com_prior":null,"com_changed_by_run":null,"com_added_by":"{RUN_A}",
        "engine_state_created_by":"{RUN_A}","journal_created_by":"{RUN_A}",
        "endpoints":[{{"flow":"render","guid":"{GUID_A}","composite_key":"{PKEY_COMPOSITE_EFX}",
        "composite_prior":null,"composite_written":["{CLSID}"],
        "modes_key":"{}","modes_prior":null,"modes_written":["{MODE_DEFAULT}"],
        "context_created":true,"context_prior_existed":false,"added_by":"{RUN_A}"}}]}}"#,
        decide::PKEY_EFX_MODES_KEY
    );
    let journal: Journal = serde_json::from_str(&json).expect("a 1.2.0 journal parses");
    assert!(validate_journal(&journal));
    assert!(engine::previous_registration(Some(&journal), None, &[]));
    let registered = EngineState {
        registered: true,
        ..EngineState::fresh("1.2.0", 1, 1, 1)
    };
    assert!(engine::previous_registration(
        Some(&journal),
        Some(&registered),
        &[]
    ));
    // A registration whose journal is gone or empty is still believed.
    assert!(engine::previous_registration(None, Some(&registered), &[]));
    let mut empty = journal;
    empty.endpoints.clear();
    assert!(engine::previous_registration(
        Some(&empty),
        Some(&registered),
        &[]
    ));
}

// -------------------------------------------------------------------------------------------------
// Another program's effect added after the registration (R2-4)
// -------------------------------------------------------------------------------------------------

/// One endpoint with the composite and single lists given (modes present, vendors registered).
fn endpoint_with_lists(composite: Option<&[&str]>, single: Option<&[&str]>) -> FakeOs {
    let list = |values: Option<&[&str]>| match values {
        Some(values) => FxValue::Present(values.iter().map(|v| (*v).to_owned()).collect()),
        None => FxValue::Absent,
    };
    let mut fake = one_endpoint_fake();
    fake.endpoints[0].composite_efx = list(composite);
    fake.endpoints[0].single_efx = list(single);
    fake.endpoints[0].efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
    fake.machine_clsids.insert(VENDOR.to_owned());
    fake.machine_clsids.insert(OTHER.to_owned());
    fake
}

fn set_composite_list(fake: &mut FakeOs, values: &[&str]) {
    fake.endpoints[0].composite_efx =
        FxValue::Present(values.iter().map(|v| (*v).to_owned()).collect());
}

#[test]
fn removal_keeps_an_effect_another_program_added_before_a_repair() {
    type Row<'a> = (
        Option<&'a [&'a str]>, // composite before CrossFX
        Option<&'a [&'a str]>, // single list
        &'a [&'a str],         // composite another program left
        Option<&'a [&'a str]>, // composite after the removal
    );
    let rows: [Row<'_>; 5] = [
        (
            Some(&[VENDOR]),
            None,
            &[OTHER, CLSID, VENDOR],
            Some(&[OTHER, VENDOR]),
        ),
        (None, None, &[OTHER, CLSID], Some(&[OTHER])),
        // The vendor's entry gone, another in its place.
        (Some(&[VENDOR]), None, &[OTHER, CLSID], Some(&[OTHER])),
        // Our copy of the single list, only reordered: the whole value was ours.
        (None, Some(&[VENDOR]), &[VENDOR, CLSID], None),
        // The same copy with another program's entry added: that one stays, with the copy.
        (
            None,
            Some(&[VENDOR]),
            &[OTHER, CLSID, VENDOR],
            Some(&[OTHER, VENDOR]),
        ),
    ];
    for (before, single, changed, after) in rows {
        let mut fake = endpoint_with_lists(before, single);
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        set_composite_list(&mut fake, changed);
        let report = repair(&mut fake, &opts_repair(false, false));
        assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
        assert!(
            matches!(&fake.endpoints[0].composite_efx, FxValue::Present(list) if list[0] == CLSID)
        );
        let report = remove(&mut fake, &opts_remove(true, false));
        assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
        let expected = after.map_or(FxValue::Absent, |values| {
            FxValue::Present(values.iter().map(|v| (*v).to_owned()).collect())
        });
        assert_eq!(
            fake.endpoints[0].composite_efx, expected,
            "{before:?} {changed:?}"
        );
    }
}

#[test]
fn removal_does_not_follow_the_lossy_prior_of_an_earlier_versions_repair() {
    // What a 1.2.0-1.2.2 repair recorded over [OTHER, OUR, VENDOR]: written with OTHER, the prior
    // without it. The list is in order now, so no repair of this version touches the entry.
    for (prior, foreign) in [
        (Some(vec![VENDOR.to_owned()]), vec![OTHER, VENDOR]),
        (None, vec![OTHER]),
    ] {
        let mut fake = endpoint_with_lists(None, None);
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        let mut written = vec![CLSID];
        written.extend(&foreign);
        set_composite_list(&mut fake, &written);
        let journal = fake.journal.as_mut().unwrap();
        journal.version = "1.2.2".into();
        journal.endpoints[0].composite_prior = prior;
        journal.endpoints[0].composite_written = written.iter().map(|v| (*v).into()).collect();
        assert!(validate_journal(journal));
        let report = remove(&mut fake, &opts_remove(true, false));
        assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
        assert_eq!(
            fake.endpoints[0].composite_efx,
            FxValue::Present(foreign.iter().map(|v| (*v).to_owned()).collect())
        );
    }
}

// -------------------------------------------------------------------------------------------------
// A failed repair of a registered microphone (R2-6)
// -------------------------------------------------------------------------------------------------

#[test]
fn a_failed_repair_leaves_a_registered_microphone_as_it_was() {
    type Fault = fn(&mut FakeOs);
    let faults: [(&str, Fault); 4] = [
        ("context keys", |fake| {
            fake.fail_context_for = Some(MIC_GUID.to_owned());
        }),
        ("task", |fake| fake.fail_install_repair_task = true),
        // Another program reset the mode list, so this repair has something to write.
        ("journal", |fake| {
            fake.capture_endpoints[0].capture_modes = FxValue::Absent;
            fake.fail_write_journal_at = Some(fake.journal_writes + 1);
        }),
        ("task after a list write", |fake| {
            fake.capture_endpoints[0].capture_modes = FxValue::Absent;
            fake.fail_install_repair_task = true;
        }),
    ];
    for (name, fault) in faults {
        let mut fake = one_endpoint_fake();
        fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
        fake.mic_apo_due = Some(MIC_GUID.to_owned());
        assert_eq!(
            register(&mut fake, &capture_only_options()).exit,
            Exit::Changed
        );
        assert!(fake.engine_repair_task_present);
        fault(&mut fake);
        let journal = fake.journal.clone();
        let com = fake.capture_com.clone();
        let mut options = capture_only_options();
        options.record_id = Some(RUN_B.into());
        let report = repair(&mut fake, &options);
        assert_eq!(report.exit, Exit::Failed, "{name}: {:?}", report.lines);
        assert_microphone_kept(&fake);
        assert_eq!(fake.capture_com, com, "{name}");
        assert!(fake.engine_repair_task_present, "{name}");
        assert!(
            fake.capture_endpoints[0].context_key_present,
            "{name}: the context key stays"
        );
        if name != "task after a list write" {
            assert_eq!(fake.journal, journal, "{name}");
        }
        // Once the fault has passed, the same repair finishes.
        fake.clear_faults();
        let report = repair(&mut fake, &options);
        assert!(
            matches!(report.exit, Exit::Changed | Exit::Nothing),
            "{name}: {:?}",
            report.lines
        );
        assert_microphone_kept(&fake);
        assert!(matches!(
            &fake.capture_endpoints[0].capture_modes,
            FxValue::Present(_)
        ));
    }
}

// -------------------------------------------------------------------------------------------------
// Smart App Control and the microphone (R2-7)
// -------------------------------------------------------------------------------------------------

fn assert_microphone_gone(fake: &FakeOs) {
    assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
    assert_eq!(fake.capture_com, ComState::default());
    assert!(!fake.capture_endpoints[0].context_key_present);
    assert!(!fake.engine_repair_task_present);
    if let Some(journal) = &fake.journal {
        assert!(journal.endpoints.iter().all(|e| e.flow != "capture"));
        assert!(!journal.capture_com_written);
    }
}

#[test]
fn an_installer_under_smart_app_control_removes_the_microphone_registration_too() {
    let options = from_installer_options(DriverOutcome::NotRun, true);
    // The microphone alone.
    let mut fake = microphone_only_then_staged_dll();
    fake.host.sac_enforcing = true;
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_microphone_gone(&fake);
    assert_render_untouched(&fake);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);

    // With the render APO: both, and the render part still waits for its phase 2.
    let mut fake = register_render_and_capture();
    fake.host.sac_enforcing = true;
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_microphone_gone(&fake);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert!(com_present(&fake.com));
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal);
    assert!(!state.capture_restart_pending);
    assert_eq!(fake.journal.as_ref().unwrap().stage, Stage::Removing);

    // With the render APO removed by the user (no previous render registration).
    let mut fake = microphone_only_then_staged_dll();
    fake.state.as_mut().unwrap().removed_by_user = true;
    fake.host.sac_enforcing = true;
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_microphone_gone(&fake);

    // A microphone that cannot be cleaned is a failure, and the render cleanup still runs.
    let mut fake = register_render_and_capture();
    fake.host.sac_enforcing = true;
    fake.fail_list_capture_endpoints = true;
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert!(fake.state.as_ref().unwrap().pending_removal);
}

// -------------------------------------------------------------------------------------------------
// A failed set-up over a pending removal (R2-8)
// -------------------------------------------------------------------------------------------------

#[test]
fn a_failed_set_up_leaves_a_pending_removal_to_its_finalizer() {
    type Fault = fn(&mut FakeOs);
    let faults: [(&str, Fault); 5] = [
        ("every endpoint", |fake| {
            fake.fail_composite_write_for = Some(GUID_A.to_owned());
        }),
        ("journal before COM", |fake| {
            fake.com.threading_model = Some("Free".into());
            fake.fail_write_journal_at = Some(fake.journal_writes + 1);
        }),
        ("COM write", |fake| {
            fake.com.threading_model = Some("Free".into());
            fake.fail_write_com = true;
        }),
        ("COM read-back", |fake| {
            fake.com.threading_model = Some("Free".into());
            fake.corrupt_com_write = true;
        }),
        ("journal before the endpoint", |fake| {
            fake.fail_write_journal_at = Some(fake.journal_writes + 1);
        }),
    ];
    for (name, fault) in faults {
        let mut fake = one_endpoint_fake();
        assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
        let report = remove(&mut fake, &opts_remove(false, false));
        assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
        fault(&mut fake);
        let report = register(&mut fake, &reg_opts());
        assert_eq!(report.exit, Exit::Failed, "{name}: {:?}", report.lines);
        let state = fake.state.as_ref().unwrap();
        assert!(state.pending_removal, "{name}");
        assert!(state.removed_by_user, "{name}");
        assert!(!state.registered, "{name}");
        assert_eq!(state.last_outcome, OUTCOME_FAILED, "{name}");
        assert!(fake.finalize_task_present, "{name}");

        // The finalizer of the next start still finds its work and leaves nothing behind.
        fake.clear_faults();
        fake_after_reboot(&mut fake);
        let report = finalize(&mut fake);
        assert_eq!(report.exit, Exit::Changed, "{name}: {:?}", report.lines);
        assert_eq!(fake.com, ComState::default(), "{name}");
        assert!(!fake.endpoints[0].context_key_present, "{name}");
        assert!(fake.journal.is_none(), "{name}");
        assert!(!fake.finalize_task_present, "{name}");
        assert!(fake.state.as_ref().unwrap().removed_by_user, "{name}");
    }
    // Uninstalled with the removal pending, installed again before the restart, and the set-up
    // fails: the finalizer still cleans the registry, but not the files just installed.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_sessions.insert(GUID_A.to_owned());
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
    assert!(fake.state.as_ref().unwrap().pending_remove_files);
    fake.fail_composite_write_for = Some(GUID_A.to_owned());
    let mut options = reg_opts();
    options.record_id = Some(RUN_B.into());
    assert_eq!(register(&mut fake, &options).exit, Exit::Failed);
    let state = fake.state.as_ref().unwrap();
    assert!(state.pending_removal && !state.pending_remove_files);
    fake.clear_faults();
    fake_after_reboot(&mut fake);
    assert_eq!(finalize(&mut fake).exit, Exit::Changed);
    assert_eq!(fake.com, ComState::default());
    assert!(!fake.file_cleanup_spawned);
    assert!(fake.dll_final_present);

    // A set-up that succeeds does end the pending removal.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let _ = remove(&mut fake, &opts_remove(false, false));
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let state = fake.state.as_ref().unwrap();
    assert!(state.registered && !state.pending_removal && !state.removed_by_user);
}

// -------------------------------------------------------------------------------------------------
// The clock corrected while a microphone restart is pending (R3-4)
// -------------------------------------------------------------------------------------------------

#[test]
fn from_installer_does_not_believe_a_rollbacks_flag_after_the_microphone_was_removed() {
    // The .msi rollback of 1.2.1/1.2.2 over a microphone-only journal, then the microphone
    // removed by that version, which leaves the flag.
    let mut fake = microphone_only_then_staged_dll();
    let state = fake.state.as_mut().expect("state");
    state.registered = true;
    state.last_outcome = OUTCOME_ROLLED_BACK.to_owned();
    let mut capture_only = opts_remove(false, false);
    capture_only.capture_only = true;
    assert_eq!(remove(&mut fake, &capture_only).exit, Exit::Changed);
    let state = fake.state.as_ref().expect("state");
    assert!(state.registered && state.last_outcome == OUTCOME_ROLLED_BACK);

    let report = register(
        &mut fake,
        &from_installer_options(DriverOutcome::Code(0), true),
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, FxValue::Absent);
    assert!(!fake.state.as_ref().expect("state").registered);
}

#[test]
fn a_rollback_takes_back_an_apo_its_run_put_back_over_a_pending_uninstall() {
    let mut fake = reinstalled_over_a_pending_uninstall();
    let before = fake.endpoints[0].composite_efx.clone();
    let mut options = from_installer_options(DriverOutcome::NotRun, true);
    options.record_id = Some(RUN_B.to_owned());
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_ne!(fake.endpoints[0].composite_efx, before);

    let report = unhook(&mut fake, &opts_unhook(Some(RUN_B), false, false));
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, before);
    assert!(fake.state.as_ref().is_none_or(|s| !s.registered));
}

#[test]
fn a_rollback_keeps_an_apo_its_run_only_put_back_after_the_list_was_cleared() {
    let mut fake = one_endpoint_fake();
    let mut options = reg_opts();
    options.record_id = Some(RUN_A.to_owned());
    assert_eq!(register(&mut fake, &options).exit, Exit::Changed);
    let registered = fake.endpoints[0].composite_efx.clone();
    // An update of the device's driver clears its effects; the upgrade puts the APO back.
    fake.endpoints[0].composite_efx = FxValue::Absent;
    let mut options = from_installer_options(DriverOutcome::NotRun, true);
    options.record_id = Some(RUN_B.to_owned());
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(fake.endpoints[0].composite_efx, registered);

    // The upgrade fails and is rolled back: the APO was set up long before it.
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_B), false, false));
    assert_eq!(fake.endpoints[0].composite_efx, registered, "{report:?}");
    assert!(fake.state.as_ref().expect("state").registered);
    let journal = fake.journal.as_ref().expect("journal");
    assert_eq!(journal.endpoints.len(), 1);
    assert_eq!(journal.endpoints[0].added_by, RUN_A);
}

#[test]
fn a_rollback_keeps_an_apo_its_run_only_put_back_after_the_list_was_replaced() {
    let mut fake = one_endpoint_fake();
    let mut options = reg_opts();
    options.record_id = Some(RUN_A.to_owned());
    assert_eq!(register(&mut fake, &options).exit, Exit::Changed);
    // An update of the device's driver writes a list of its own; the upgrade puts the APO back.
    let vendor = FxValue::Present(vec![VENDOR.to_owned()]);
    fake.endpoints[0].composite_efx = vendor.clone();
    let mut options = from_installer_options(DriverOutcome::NotRun, true);
    options.record_id = Some(RUN_B.to_owned());
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    let registered = fake.endpoints[0].composite_efx.clone();
    assert!(crate::decide::endpoint_composite_has_clsid(
        &fake.endpoints[0]
    ));

    // The upgrade fails and is rolled back: the APO was set up long before it.
    let report = unhook(&mut fake, &opts_unhook(Some(RUN_B), false, false));
    assert_eq!(fake.endpoints[0].composite_efx, registered, "{report:?}");
    assert!(fake.state.as_ref().expect("state").registered);
    assert_eq!(
        fake.journal.as_ref().expect("journal").endpoints[0].added_by,
        RUN_A
    );
    // The removal leaves the driver's new list.
    let _ = remove(&mut fake, &opts_remove(false, false));
    assert_eq!(fake.endpoints[0].composite_efx, vendor);

    // Over a removal that waited for a restart it is a registration of the run's own, as ever.
    let mut fake = reinstalled_over_a_pending_uninstall();
    fake.endpoints[0].composite_efx = vendor.clone();
    let mut options = from_installer_options(DriverOutcome::NotRun, true);
    options.record_id = Some(RUN_B.to_owned());
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    let _ = unhook(&mut fake, &opts_unhook(Some(RUN_B), false, false));
    assert_eq!(fake.endpoints[0].composite_efx, vendor);
}

#[test]
fn no_run_short_of_time_begins_an_audiosrv_restart() {
    let short = || Deadline::starting_now(Duration::from_secs(60));
    let restart = Options {
        restart_audio: true,
        ..reg_opts()
    };
    // Set-up of the render APO: registered, the restart pending.
    let mut fake = one_endpoint_fake();
    let report = crate::engine::register(&mut fake, &short(), &restart);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    let state = fake.state.as_ref().expect("state");
    assert!(state.registered && state.restart_pending);
    // The microphone alone.
    let mut fake = one_endpoint_fake();
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    fake.mic_apo_due = Some(MIC_GUID.to_owned());
    let mut options = capture_only_options();
    options.restart_audio = true;
    options.no_restart = false;
    let report = crate::engine::register(&mut fake, &short(), &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
    assert!(fake.state.as_ref().expect("state").capture_restart_pending);
    // Removal: it finishes after a Windows restart.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let report = crate::engine::unhook(&mut fake, &short(), &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "restart_audiosrv"), 0);
}

/// CrossFX with the render APO, uninstalled while sound was playing (exit 3): the files wait for
/// the finalizer. Then its files are installed again, before Windows restarts.
fn reinstalled_over_a_pending_uninstall() -> FakeOs {
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    fake.active_sessions.insert(GUID_A.to_owned());
    let report = unhook(&mut fake, &opts_unhook(None, true, false));
    assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
    assert!(fake.state.as_ref().expect("state").pending_remove_files);
    fake.dll_staged_present = true;
    fake.dll_staged_pe_ok = true;
    fake
}

#[test]
fn no_failed_set_up_lets_the_finalizer_delete_the_files_of_a_new_installation() {
    // `true`: the run ends before it can write the state, and crossfx.exe alone tells.
    let cases: Vec<(bool, FakeCase)> = vec![
        (false, ("no failure", Box::new(|_| {}))),
        (
            false,
            (
                "DLL finalize",
                Box::new(|f: &mut FakeOs| f.fail_finalize_dll = true),
            ),
        ),
        (
            false,
            (
                "DLL of another machine",
                Box::new(|f: &mut FakeOs| f.dll_staged_pe_ok = false),
            ),
        ),
        (
            false,
            (
                "no console user",
                Box::new(|f: &mut FakeOs| f.host.console_user_sid = None),
            ),
        ),
        (
            false,
            (
                "COM read",
                Box::new(|f: &mut FakeOs| f.fail_read_com = true),
            ),
        ),
        (
            false,
            (
                "endpoint enumeration",
                Box::new(|f: &mut FakeOs| {
                    f.fail_list_endpoints_at = Some(f.list_endpoint_calls + 1);
                }),
            ),
        ),
        (
            false,
            (
                "no playback device",
                Box::new(|f: &mut FakeOs| f.endpoints.clear()),
            ),
        ),
        (
            false,
            (
                "no playback device, nothing staged",
                Box::new(|f: &mut FakeOs| {
                    f.endpoints.clear();
                    f.dll_staged_present = false;
                }),
            ),
        ),
        (
            false,
            (
                "list write",
                Box::new(|f: &mut FakeOs| {
                    f.fail_composite_write_for = Some(GUID_A.to_owned());
                }),
            ),
        ),
        (
            true,
            (
                "journal read",
                Box::new(|f: &mut FakeOs| f.fail_read_journal = true),
            ),
        ),
        (
            true,
            (
                "state write",
                Box::new(|f: &mut FakeOs| f.fail_write_state = true),
            ),
        ),
    ];
    for (only_the_app_tells, (name, fault)) in cases {
        let mut fake = reinstalled_over_a_pending_uninstall();
        let endpoints = fake.endpoints.clone();
        let sid = fake.host.console_user_sid.clone();
        fault(&mut fake);
        let _ = register(
            &mut fake,
            &from_installer_options(DriverOutcome::NotRun, true),
        );
        fake.clear_faults();
        fake.fail_composite_write_for = None;
        fake.endpoints = endpoints;
        fake.host.console_user_sid = sid;
        assert!(!fake.file_cleanup_spawned);
        fake.app_installed = only_the_app_tells;
        fake_after_reboot(&mut fake);
        let report = finalize(&mut fake);
        assert!(!fake.file_cleanup_spawned, "{name}: {:?}", report.lines);
    }
    // The uninstall itself, not followed by an installation: the files go.
    let mut fake = reinstalled_over_a_pending_uninstall();
    fake_after_reboot(&mut fake);
    let report = finalize(&mut fake);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.file_cleanup_spawned);
}

#[test]
fn a_clock_correction_does_not_end_a_pending_microphone_restart() {
    let pending = || {
        let mut fake = one_endpoint_fake();
        fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
        fake.mic_apo_due = Some(MIC_GUID.to_owned());
        assert_eq!(
            register(&mut fake, &capture_only_options()).exit,
            Exit::Changed
        );
        assert!(fake.state.as_ref().unwrap().capture_restart_pending);
        fake
    };
    const SECOND: u64 = 10_000_000;
    // The same Audiosrv, the clock moved by a minute: task C keeps the flag, "start now" restarts.
    for back in [false, true] {
        let mut fake = pending();
        fake.host.boot_marker = if back {
            fake.host.boot_marker - 60 * SECOND
        } else {
            fake.host.boot_marker + 60 * SECOND
        };
        let report = engine::task_c(&mut fake, &deadline());
        assert_ne!(report.exit, Exit::Failed, "{:?}", report.lines);
        assert!(fake.state.as_ref().unwrap().capture_restart_pending);
        let mut options = capture_only_options();
        options.restart_audio = true;
        let report = repair(&mut fake, &options);
        assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
        assert_eq!(log_count(&fake, "restart_audiosrv"), 1);
        assert!(!fake.state.as_ref().unwrap().capture_restart_pending);
    }
    // Another Audiosrv, or a marker further off: over.
    for edit in [
        |fake: &mut FakeOs| fake.audiosrv.pid += 1,
        |fake: &mut FakeOs| fake.host.boot_marker += 121 * SECOND,
    ] {
        let mut fake = pending();
        edit(&mut fake);
        let _ = engine::task_c(&mut fake, &deadline());
        assert!(!fake.state.as_ref().unwrap().capture_restart_pending);
    }
    // The finalizer still tells a reboot within the two minutes from the same boot.
    let mut fake = one_endpoint_fake();
    assert_eq!(register(&mut fake, &reg_opts()).exit, Exit::Changed);
    let _ = remove(&mut fake, &opts_remove(false, false));
    fake.host.boot_marker += 60 * SECOND;
    assert_eq!(finalize(&mut fake).exit, Exit::Changed);
}

// -------------------------------------------------------------------------------------------------
// The repair task's rights (R3-2)
// -------------------------------------------------------------------------------------------------

#[test]
fn an_upgrade_registers_the_repair_task_of_a_microphone_again() {
    let options = from_installer_options(DriverOutcome::Code(0), true);
    let mut fake = microphone_only_then_staged_dll();
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "install_engine_repair_task"), 1);
    // A failure leaves the earlier task and does not fail the installer's step.
    let mut fake = microphone_only_then_staged_dll();
    fake.fail_install_repair_task = true;
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(fake.engine_repair_task_present);
    assert_microphone_kept(&fake);
    // No microphone, no task.
    let mut fake = one_endpoint_fake();
    fake.capture_endpoints = vec![capture_mic(MIC_GUID)];
    let report = register(&mut fake, &options);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_eq!(log_count(&fake, "install_engine_repair_task"), 0);
}
