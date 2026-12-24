//! The options of the effect on one device: what is asked of the helper, what never is, and what
//! the record names before, during and after a run, for every way a run can end.

use super::*;
use crate::app::apo::{ApoCommand, ApoHelperRequest, ApoHelperResult};
use crate::app::effect_setup::parse_plan;
use crossfx_core::apo_offers::{
    Consent, DevicePlan, EffectPlan, EnhancementsOffer, ExclusiveOffer, Offers, PlanFailure,
    PlanReading, PreviousPort, RawOffer, Side, VendorOffer,
};
use crossfx_core::apo_vendor::VendorMode;
use crossfx_ui::dialogs::effect_setup::{EffectSetupAction, SetupNote};
use std::sync::Mutex;

const MIC: &str = "{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}";
const MIC_GUID: &str = "{11111111-1111-4111-8111-111111111111}";
const OTHER: &str = "{0.0.1.00000000}.{22222222-2222-4222-8222-222222222222}";
const OTHER_GUID: &str = "{22222222-2222-4222-8222-222222222222}";
const THIRD_GUID: &str = "{33333333-3333-4333-8333-333333333333}";
const SPEAKERS: &str = "{0.0.0.00000000}.{55555555-5555-4555-8555-555555555555}";
const SPEAKERS_GUID: &str = "{55555555-5555-4555-8555-555555555555}";

/// What the helper's next plan is.
static PLAN: Mutex<Result<EffectPlan, PlanFailure>> = Mutex::new(Err(PlanFailure::Missing));
static OUTPUT_DUE: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn read_test_plan() -> Result<EffectPlan, PlanFailure> {
    PLAN.lock().expect("plan").clone()
}

/// At once and on this thread: the answer is there at the next poll.
fn read_here(
    read: crate::app::effect_setup::ReadPlan,
) -> Option<crossbeam_channel::Receiver<Result<EffectPlan, PlanFailure>>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let _ = tx.send(read());
    Some(rx)
}

fn write_test_output_due(endpoint: &str) -> bool {
    OUTPUT_DUE
        .lock()
        .expect("output due")
        .push(endpoint.to_owned());
    true
}

fn cannot_write_output_due(_endpoint: &str) -> bool {
    false
}

/// A connected microphone with nothing in the way; the callers spoil it.
fn microphone(guid: &str, listed: bool) -> DevicePlan {
    DevicePlan {
        guid: guid.to_owned(),
        name: "Microphone".to_owned(),
        eligible: true,
        reason: None,
        listed,
        restart_pending: false,
        offers: Offers {
            connected: Some(true),
            vendor_effects: Some(VendorOffer::default()),
            raw: Some(RawOffer {
                on: false,
                available: true,
                reason: None,
            }),
            enhancements: EnhancementsOffer::default(),
            exclusive: ExclusiveOffer {
                allowed: Some(true),
                blocked_by_crossfx: false,
                available: true,
            },
            previous_port: None,
        },
    }
}

/// The microphone with the maker's effects on it, `mode` chosen.
fn with_vendor(mut device: DevicePlan, mode: Option<VendorMode>) -> DevicePlan {
    device.eligible = mode.is_some();
    device.reason = mode.is_none().then(|| "vendor_effects".to_owned());
    device.offers.vendor_effects = Some(VendorOffer {
        present: true,
        mode: mode.map(|mode| mode.key().to_owned()),
        beside: true,
        instead: true,
    });
    device
}

fn set_plan(microphones: Vec<DevicePlan>, outputs: Vec<DevicePlan>) {
    *PLAN.lock().expect("plan") = Ok(EffectPlan {
        version: "1.3.0".to_owned(),
        refusal: None,
        settings_record: "absent".to_owned(),
        outputs,
        microphones,
    });
}

fn device(id: &str, name: &str, direction: DeviceDirection) -> crossfx_core::AudioDevice {
    crossfx_core::AudioDevice {
        id: 0,
        name: id.to_owned(),
        description: name.to_owned(),
        is_default: false,
        direction,
        form_factor: String::new(),
        is_virtual: false,
    }
}

/// The app with [`MIC`] selected, connected and in `state`, and `due` and `keep` recorded.
fn with_microphone(state: &'static str, registered: bool, due: &str, keep: &[&str]) -> App {
    let mut a = app(Some(UpgradeNotice::Checked));
    a.run_apo_helper = recording_runner;
    a.wake_capture_task = count_due_wake;
    a.effect_setup.read = read_test_plan;
    a.effect_setup.spawn = read_here;
    a.effect_setup.write_output_due = write_test_output_due;
    a.settings.audio_mode = AudioMode::Auto;
    a.settings.audio_input_mode = AudioInputMode::Auto;
    a.settings.input_enabled = true;
    a.settings.power = true;
    a.state.devices = vec![
        device(MIC, "Microphone (fifine)", DeviceDirection::Input),
        device(OTHER, "Headset", DeviceDirection::Input),
    ];
    a.mode_record = crate::app::mode_record::ModeRecordWriter::hydrated(
        false,
        Some(crate::app::mode_record::ModeRecordSnapshot {
            audio_mode: "auto".to_owned(),
            effective: "cable".to_owned(),
            effective_at: 100,
            mic_apo_due: due.to_owned(),
        }),
    );
    let _ = a
        .mode_record
        .set_mic_apo_keep(keep.iter().map(|&kept| kept.to_owned()).collect());
    select(&mut a, MIC, state, registered);
    a
}

/// The engine's word that `endpoint` is the selected microphone now, with the APO on the output.
fn select(a: &mut App, endpoint: &str, state: &'static str, registered: bool) {
    let selected = if state == "vendor_effects" {
        SelectedMicrophone::Ineligible { reason: state }
    } else {
        SelectedMicrophone::Eligible { registered }
    };
    tell_input(
        a,
        &AudioInputMode::Auto,
        InputFacts {
            selected,
            output_apo: true,
            ..base_input_facts()
        },
    );
    let mut snapshot = capture_snapshot(if registered { "apo" } else { "none" }, state, None);
    snapshot.endpoint = Some(endpoint.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
}

fn due(a: &App) -> String {
    a.mode_record.mic_apo_due().to_owned()
}

fn runs() -> Vec<ApoHelperRequest> {
    APO_RUNS.lock().expect("lock").clone()
}

/// Open the dialog of the microphone and take its plan.
fn open(a: &mut App, side: Side) {
    a.open_effect_setup(side);
    a.poll_effect_setup();
}

fn note(a: &App) -> Option<SetupNote> {
    a.effect_setup_view().and_then(|view| view.note.clone())
}

fn next_result(result: ApoHelperResult) {
    APO_RUNS.lock().expect("lock").clear();
    *APO_NEXT_RESULT.lock().expect("lock") = Some(result);
}

/// The locks of the statics these tests share with the helper's and the due microphone's.
fn alone() -> (
    std::sync::MutexGuard<'static, ()>,
    std::sync::MutexGuard<'static, ()>,
) {
    let due = DUE_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let helper = HELPER_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    OUTPUT_DUE.lock().expect("output due").clear();
    (due, helper)
}

const INSTEAD: Consent = Consent {
    enhancements: false,
    effects: Some(VendorMode::Instead),
    raw: None,
    exclusive_blocked: None,
    previous_port: false,
};

#[test]
fn looking_and_ticking_ask_nothing_of_the_helper_and_the_button_asks_for_what_is_ticked() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    let mut off = with_vendor(microphone(MIC_GUID, false), None);
    off.offers.enhancements = EnhancementsOffer {
        off: true,
        can_turn_on: true,
        changed_by_crossfx: false,
    };
    set_plan(vec![off], Vec::new());
    let mut a = with_microphone("vendor_effects", false, "", &[]);
    open(&mut a, Side::Microphone);
    let view = a.effect_setup_view().expect("open").clone();
    assert_eq!(view.name, "Microphone (fifine)");
    assert_eq!(
        view.ticked,
        Consent::default(),
        "nothing is ticked for them"
    );
    assert!(matches!(view.reading, PlanReading::Device(ref plan) if plan.is_some()));

    // Without the consents that are missing the button does nothing, one of two included.
    a.apply_effect_setup();
    a.tick_effect_setup(INSTEAD);
    a.apply_effect_setup();
    assert!(!a.apo_busy());
    assert!(runs().is_empty());

    let ticked = Consent {
        enhancements: true,
        exclusive_blocked: Some(true),
        ..INSTEAD
    };
    a.tick_effect_setup(ticked);
    a.apply_effect_setup();
    assert!(a.apo_busy());
    wait_for_helper(&mut a);
    let runs = runs();
    assert_eq!(runs.len(), 1);
    let arguments = runs[0].arguments();
    assert_eq!(arguments[0], "repair");
    for wanted in [
        "--capture-only",
        "--restart-audio",
        "--microphone-effects=instead",
        "--microphone-enhancements=on",
        "--microphone-exclusive=block",
    ] {
        assert!(arguments.iter().any(|a| a == wanted), "{arguments:?}");
    }
    assert!(
        !arguments.iter().any(|a| a.starts_with("--microphone-raw")),
        "not ticked, not asked for: {arguments:?}"
    );
}

#[test]
fn a_ticked_set_up_that_windows_shows_is_done_and_chooses_the_microphones_effect() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    set_plan(
        vec![with_vendor(microphone(MIC_GUID, false), None)],
        Vec::new(),
    );
    let mut a = with_microphone("vendor_effects", false, "", &[]);
    open(&mut a, Side::Microphone);
    a.tick_effect_setup(INSTEAD);
    a.apply_effect_setup();
    set_plan(
        vec![with_vendor(
            microphone(MIC_GUID, true),
            Some(VendorMode::Instead),
        )],
        Vec::new(),
    );
    wait_for_helper(&mut a);
    a.poll_effect_setup();
    assert_eq!(note(&a), Some(SetupNote::Done));
    assert_eq!(
        a.effect_setup_view().map(|view| view.ticked),
        Some(Consent::default())
    );
    assert_eq!(a.settings.audio_input_mode, AudioInputMode::Apo);
    assert_eq!(due(&a), MIC_GUID);
}

#[test]
fn an_exit_code_of_nothing_to_do_is_no_success_where_the_microphone_is_gone() {
    let _guards = alone();
    next_result(ApoHelperResult::Nothing);
    set_plan(
        vec![with_vendor(microphone(MIC_GUID, false), None)],
        Vec::new(),
    );
    let mut a = with_microphone("vendor_effects", false, "", &[]);
    open(&mut a, Side::Microphone);
    a.tick_effect_setup(INSTEAD);
    a.apply_effect_setup();
    set_plan(Vec::new(), Vec::new());
    wait_for_helper(&mut a);
    a.poll_effect_setup();
    let said = notices(&a.drain_events());
    assert!(
        said.iter()
            .any(|text| text.contains("fifine") && text.contains("was not set up as you chose")),
        "{said:?}"
    );
    assert!(matches!(note(&a), Some(SetupNote::Said(_))));
    assert_eq!(
        a.effect_setup_view().map(|view| view.reading.clone()),
        Some(PlanReading::Device(Box::new(None)))
    );
}

#[test]
fn a_run_that_changes_nothing_leaves_the_record_as_it_was() {
    let _guards = alone();
    for (result, words) in [
        (ApoHelperResult::Cancelled, "prompt was cancelled"),
        (ApoHelperResult::Refused, "refused the choices"),
        (ApoHelperResult::Failed(20), "settings stay as they were"),
        (ApoHelperResult::Missing, "helper is missing"),
    ] {
        next_result(result.clone());
        set_plan(
            vec![with_vendor(microphone(MIC_GUID, false), None)],
            Vec::new(),
        );
        // Another microphone is set up; this one is refused for the maker's effects, so the
        // record still names that other one.
        let mut a = with_microphone("vendor_effects", false, OTHER_GUID, &[THIRD_GUID]);
        a.users_microphone = Some(OTHER.to_owned());
        open(&mut a, Side::Microphone);
        a.tick_effect_setup(INSTEAD);
        a.apply_effect_setup();
        // While the prompt is up the helper's microphone is recorded, and the one that was due
        // is spared.
        assert_eq!(due(&a), MIC_GUID);
        assert_eq!(a.mode_record.mic_apo_keep(), [OTHER_GUID, THIRD_GUID]);
        wait_for_helper(&mut a);
        assert_eq!(due(&a), OTHER_GUID, "{result:?}");
        assert_eq!(a.mode_record.mic_apo_keep(), [THIRD_GUID], "{result:?}");
        assert_eq!(a.users_microphone.as_deref(), Some(OTHER));
        assert_eq!(a.settings.audio_input_mode, AudioInputMode::Auto);
        let said = notices(&a.drain_events());
        assert!(
            said.iter().any(|text| text.contains(words)),
            "{result:?}: {said:?}"
        );
        // What was ticked is still there to try again.
        assert_eq!(a.effect_setup_view().map(|view| view.ticked), Some(INSTEAD));
    }
}

#[test]
fn a_failed_run_claims_only_what_the_plan_shows_afterwards() {
    let _guards = alone();
    let before = || with_vendor(microphone(MIC_GUID, false), None);
    let after = |device: Vec<DevicePlan>| {
        Ok(EffectPlan {
            version: "1.3.0".to_owned(),
            refusal: None,
            settings_record: "present".to_owned(),
            outputs: Vec::new(),
            microphones: device,
        })
    };
    let mut switched_on = before();
    switched_on.offers.exclusive.allowed = Some(false);
    const AS_IT_WAS: &str = "settings stay as they were";
    const NOT_SO: &str = "was not set up as you chose";
    for (what, plan, words) in [
        ("nothing written", after(vec![before()]), AS_IT_WAS),
        // Written, and then Windows' audio did not start again: neither unchanged nor done, for
        // the removal task may still take it back.
        (
            "all written",
            after(vec![with_vendor(
                microphone(MIC_GUID, true),
                Some(VendorMode::Instead),
            )]),
            NOT_SO,
        ),
        ("a part written", after(vec![switched_on]), NOT_SO),
        ("device gone", after(Vec::new()), NOT_SO),
        ("no plan", Err(PlanFailure::Unreadable), NOT_SO),
    ] {
        for (closed, no_thread) in [(false, false), (true, false), (false, true)] {
            next_result(ApoHelperResult::Failed(20));
            set_plan(vec![before()], Vec::new());
            let mut a = with_microphone("vendor_effects", false, "", &[]);
            open(&mut a, Side::Microphone);
            a.tick_effect_setup(INSTEAD);
            a.apply_effect_setup();
            *PLAN.lock().expect("plan") = plan.clone();
            if closed {
                a.close_effect_setup();
            }
            if no_thread {
                a.effect_setup.spawn = |_| None;
            }
            let words = if no_thread { NOT_SO } else { words };
            wait_for_helper(&mut a);
            a.poll_effect_setup();
            let said = notices(&a.drain_events());
            let about: Vec<_> = said.iter().filter(|text| text.contains("fifine")).collect();
            assert_eq!(about.len(), 1, "{what}: {said:?}");
            assert!(about[0].contains(words), "{what}: {said:?}");
            match note(&a) {
                Some(SetupNote::Said(text)) => assert!(!closed && text.contains(words), "{what}"),
                None => assert!(closed, "{what}"),
                other => panic!("{what}: {other:?}"),
            }
        }
    }
}

#[test]
fn a_helper_that_is_late_keeps_its_microphone_and_the_others() {
    let _guards = alone();
    next_result(ApoHelperResult::Timeout);
    set_plan(vec![microphone(MIC_GUID, false)], Vec::new());
    let mut a = with_microphone("not_set_up", false, OTHER_GUID, &[THIRD_GUID]);
    open(&mut a, Side::Microphone);
    a.apply_effect_setup();
    wait_for_helper(&mut a);
    a.note_mode_record();
    assert_eq!(due(&a), MIC_GUID);
    assert_eq!(a.mode_record.mic_apo_keep(), [OTHER_GUID, THIRD_GUID]);
    let said = notices(&a.drain_events());
    assert!(
        said.iter()
            .any(|text| text.contains("did not finish in time")),
        "{said:?}"
    );
}

#[test]
fn a_microphone_changed_by_windows_during_the_run_does_not_take_its_place() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    set_plan(
        vec![with_vendor(microphone(MIC_GUID, false), None)],
        Vec::new(),
    );
    let mut a = with_microphone("vendor_effects", false, "", &[]);
    open(&mut a, Side::Microphone);
    a.tick_effect_setup(INSTEAD);
    a.apply_effect_setup();
    select(&mut a, OTHER, "not_set_up", false);
    assert_eq!(due(&a), MIC_GUID, "the helper reads it after the prompt");
    assert_eq!(
        a.effect_setup_view().map(|view| view.name.as_str()),
        Some("Microphone (fifine)")
    );
    set_plan(
        vec![
            with_vendor(microphone(MIC_GUID, true), Some(VendorMode::Instead)),
            microphone(OTHER_GUID, false),
        ],
        Vec::new(),
    );
    wait_for_helper(&mut a);
    a.poll_effect_setup();
    a.poll_effect_setup();
    let said = notices(&a.drain_events());
    assert!(
        said.iter()
            .any(|text| text.contains("fifine") && text.contains("another microphone")),
        "{said:?}"
    );
    // The dialog has turned to the one in use, with nothing ticked.
    let view = a.effect_setup_view().expect("open");
    assert_eq!(view.name, "Headset");
    assert_eq!(view.ticked, Consent::default());
    assert_eq!(view.note, Some(SetupNote::OtherMicrophone));
}

#[test]
fn another_microphone_in_use_takes_the_ticks_away_before_anything_is_asked() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    set_plan(
        vec![
            with_vendor(microphone(MIC_GUID, false), None),
            with_vendor(microphone(OTHER_GUID, false), None),
        ],
        Vec::new(),
    );
    let mut a = with_microphone("vendor_effects", false, "", &[]);
    open(&mut a, Side::Microphone);
    a.tick_effect_setup(INSTEAD);
    let mut snapshot = capture_snapshot("none", "vendor_effects", None);
    snapshot.endpoint = Some(OTHER.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
    a.apply_effect_setup();
    assert!(!a.apo_busy());
    assert!(runs().is_empty(), "the consent was for the other one");
    assert_eq!(note(&a), Some(SetupNote::OtherMicrophone));

    // And with no microphone at all the dialog says so.
    let mut snapshot = capture_snapshot("none", "no_microphone", None);
    snapshot.endpoint = None;
    a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
    a.poll_effect_setup();
    a.apply_effect_setup();
    assert!(runs().is_empty());
    assert_eq!(
        a.effect_setup_view().map(|view| view.reading.clone()),
        Some(PlanReading::Device(Box::new(None)))
    );
}

#[test]
fn with_microphone_processing_off_the_button_says_so_and_asks_for_nothing() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    let device = with_vendor(microphone(MIC_GUID, false), None);
    set_plan(vec![device], Vec::new());
    for ticked in [INSTEAD, Consent::default()] {
        let mut a = with_microphone("vendor_effects", false, "", &[]);
        open(&mut a, Side::Microphone);
        a.tick_effect_setup(ticked);
        // Switched off while the options are open.
        a.settings.input_enabled = false;
        let _ = a.drain_events();
        a.apply_effect_setup();
        assert!(!a.apo_busy());
        assert_eq!(
            note(&a),
            Some(SetupNote::Said("Microphone processing is off".to_owned()))
        );
        let said = notices(&a.drain_events());
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(due(&a), "");
        // What was ticked is still there for when it is on again.
        assert_eq!(a.effect_setup_view().map(|view| view.ticked), Some(ticked));
    }
    // The output has nothing to do with it.
    let mut a = with_microphone("vendor_effects", false, "", &[]);
    a.settings.input_enabled = false;
    let speakers = plug_speakers_in(&mut a, true);
    set_plan(Vec::new(), vec![speakers]);
    assert!(runs().is_empty());
    open(&mut a, Side::Output);
    a.tick_effect_setup(BLOCK_EXCLUSIVE);
    a.apply_effect_setup();
    wait_for_helper(&mut a);
    assert_eq!(runs().len(), 1);
}

#[test]
fn an_old_or_missing_helper_is_never_run_with_choices() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    for failure in [
        PlanFailure::OldHelper("1.2.2".to_owned()),
        PlanFailure::Missing,
        PlanFailure::Unreadable,
    ] {
        *PLAN.lock().expect("plan") = Err(failure.clone());
        let mut a = with_microphone("vendor_effects", false, "", &[]);
        open(&mut a, Side::Microphone);
        a.tick_effect_setup(INSTEAD);
        a.apply_effect_setup();
        assert!(!a.apo_busy());
        assert_eq!(
            a.effect_setup_view().map(|view| view.reading.clone()),
            Some(PlanReading::Failed(failure))
        );
        // The helper was replaced meanwhile: "Try again" finds it.
        set_plan(vec![microphone(MIC_GUID, false)], Vec::new());
        a.reread_effect_setup();
        a.poll_effect_setup();
        assert!(matches!(
            a.effect_setup_view().map(|view| view.reading.clone()),
            Some(PlanReading::Device(_))
        ));
    }
    assert!(runs().is_empty());
}

#[test]
fn the_helpers_json_is_told_from_an_older_ones() {
    assert_eq!(
        parse_plan(r#"{"version":"1.2.2","endpoints":[],"capture_endpoints":[]}"#),
        Err(PlanFailure::OldHelper("1.2.2".to_owned()))
    );
    for broken in [
        "",
        "crossfx-apo-setup: refused",
        r#"{"settings_record":"absent"}"#,
        r#"{"version":"1.3.0","settings_record":"absent"}"#,
    ] {
        assert_eq!(parse_plan(broken), Err(PlanFailure::Unreadable), "{broken}");
    }
    let plan = parse_plan(
        r#"{"version":"1.3.0","settings_record":"present","new_key":1,"endpoints":[],
            "capture_endpoints":[{"guid":"{11111111-1111-4111-8111-111111111111}",
            "eligible":true,"already_listed":true,"setup":{
            "enhancements":{"off":false,"can_turn_on":false,"changed_by_crossfx":false},
            "exclusive":{"allowed":true,"blocked_by_crossfx":false,"available":true}}}]}"#,
    )
    .expect("a plan");
    assert!(
        plan.device(Side::Microphone, MIC)
            .is_some_and(|mic| mic.listed)
    );
}

#[test]
fn a_microphone_already_set_up_keeps_its_choice_and_exclusive_control_restarts_nothing() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    set_plan(vec![microphone(MIC_GUID, true)], Vec::new());
    // As 1.2.2 left it: due and registered, no `mic_apo_keep`.
    let mut a = with_microphone("engaged", true, MIC_GUID, &[]);
    assert_eq!(due(&a), MIC_GUID);
    assert!(a.mode_record.mic_apo_keep().is_empty());
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
    open(&mut a, Side::Microphone);
    a.apply_effect_setup();
    assert!(!a.apo_busy(), "nothing to do to it");
    a.tick_effect_setup(Consent {
        exclusive_blocked: Some(true),
        ..Consent::default()
    });
    a.apply_effect_setup();
    wait_for_helper(&mut a);
    let runs = runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].command, ApoCommand::Repair);
    assert!(!runs[0].restart_audio);
    assert_eq!(runs[0].setup, ["--microphone-exclusive=block"]);
    assert_eq!(
        a.settings.audio_input_mode,
        AudioInputMode::Auto,
        "it was in use as it was"
    );
    assert_eq!(due(&a), MIC_GUID);
}

#[test]
fn a_known_microphone_in_another_port_is_offered_its_old_choices() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    let mut moved = with_vendor(microphone(MIC_GUID, false), None);
    moved.eligible = true;
    moved.reason = None;
    moved.offers.previous_port = Some(PreviousPort {
        guid: THIRD_GUID.to_owned(),
        name: "Microphone (2- fifine)".to_owned(),
    });
    set_plan(vec![moved], Vec::new());
    let mut a = with_microphone("not_set_up", false, "", &[]);
    assert!(!a.modes_pane().former_port);
    a.look_for_former_port();
    a.poll_effect_setup();
    assert!(a.modes_pane().former_port);
    open(&mut a, Side::Microphone);
    a.tick_effect_setup(Consent {
        previous_port: true,
        ..Consent::default()
    });
    a.apply_effect_setup();
    wait_for_helper(&mut a);
    assert_eq!(runs()[0].setup, ["--microphone-previous-port"]);
    // Another microphone is another question.
    select(&mut a, OTHER, "not_set_up", false);
    assert!(!a.modes_pane().former_port);
}

#[test]
fn setting_another_microphone_up_gives_the_old_one_up_unless_it_is_only_unplugged() {
    let _guards = alone();
    for unplugged in [true, false] {
        next_result(ApoHelperResult::Changed);
        set_plan(vec![microphone(OTHER_GUID, false)], Vec::new());
        let mut a = with_microphone("engaged", true, MIC_GUID, &[]);
        if unplugged {
            a.state.devices.retain(|device| device.name != MIC);
        }
        // Windows' own change of the default decides nothing.
        select(&mut a, OTHER, "not_set_up", false);
        assert_eq!(due(&a), MIC_GUID);
        assert!(a.mode_record.mic_apo_keep().is_empty());
        open(&mut a, Side::Microphone);
        a.apply_effect_setup();
        assert_eq!(due(&a), OTHER_GUID);
        assert_eq!(a.mode_record.mic_apo_keep(), [MIC_GUID], "until it is done");
        set_plan(vec![microphone(OTHER_GUID, true)], Vec::new());
        wait_for_helper(&mut a);
        a.poll_effect_setup();
        assert_eq!(
            runs()[0].command,
            ApoCommand::Register,
            "an ordinary set-up"
        );
        assert_eq!(due(&a), OTHER_GUID);
        let kept: &[&str] = if unplugged { &[MIC_GUID] } else { &[] };
        assert_eq!(a.mode_record.mic_apo_keep(), kept);
        // The user picks the other one in CrossFX: what was spared is given up.
        a.users_microphone = Some(MIC.to_owned());
        a.microphone_run = None;
        select(&mut a, MIC, "engaged", true);
        assert_eq!(due(&a), MIC_GUID);
        assert!(a.mode_record.mic_apo_keep().is_empty());
    }
}

#[test]
fn nothing_to_do_gives_no_microphone_up() {
    let _guards = alone();
    let wakes = || DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    for from_the_dialog in [true, false] {
        next_result(ApoHelperResult::Nothing);
        DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
        set_plan(vec![microphone(OTHER_GUID, false)], Vec::new());
        let mut a = with_microphone("engaged", true, MIC_GUID, &[THIRD_GUID]);
        select(&mut a, OTHER, "not_set_up", false);
        if from_the_dialog {
            open(&mut a, Side::Microphone);
            a.apply_effect_setup();
        } else {
            a.start_input_apo_set_up();
        }
        let started = wakes();
        // Unplugged while the prompt is up: Windows goes back to the one that is set up.
        set_plan(Vec::new(), Vec::new());
        a.state.devices.retain(|device| device.name != OTHER);
        select(&mut a, MIC, "engaged", true);
        wait_for_helper(&mut a);
        for _ in 0..2 {
            assert_eq!(
                a.mode_record.mic_apo_keep(),
                [MIC_GUID, THIRD_GUID],
                "{from_the_dialog}: still spared"
            );
            assert_eq!(wakes(), started, "{from_the_dialog}");
            // The engine's word on it does not change that.
            select(&mut a, MIC, "engaged", true);
        }
        assert!(a.microphone_run.is_none(), "the run is over");
    }
}

#[test]
fn the_makers_effects_coming_back_do_not_give_the_registration_up() {
    let _guards = alone();
    let mut a = with_microphone("engaged", true, MIC_GUID, &[]);
    a.users_microphone = Some(MIC.to_owned());
    select(&mut a, MIC, "vendor_effects", false);
    assert_eq!(due(&a), MIC_GUID, "the user decides about them");
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn the_outputs_device_is_recorded_before_the_helper_is_asked() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    let mut speakers = microphone(SPEAKERS_GUID, true);
    speakers.offers.vendor_effects = None;
    speakers.offers.raw = None;
    speakers.offers.enhancements = EnhancementsOffer {
        off: true,
        can_turn_on: true,
        changed_by_crossfx: false,
    };
    set_plan(Vec::new(), vec![speakers]);
    let mut a = with_microphone("engaged", true, MIC_GUID, &[]);
    a.state
        .devices
        .push(device(SPEAKERS, "Speakers", DeviceDirection::Output));
    a.apo_status = Some(crossfx_core::apo::ApoStatusSnapshot {
        target: Some(SPEAKERS.to_owned()),
        ..crossfx_core::apo::ApoStatusSnapshot::default()
    });
    open(&mut a, Side::Output);
    a.tick_effect_setup(Consent {
        enhancements: true,
        ..Consent::default()
    });
    a.effect_setup.write_output_due = cannot_write_output_due;
    a.apply_effect_setup();
    assert!(!a.apo_busy(), "the helper would act on another output");
    a.effect_setup.write_output_due = write_test_output_due;
    a.apply_effect_setup();
    wait_for_helper(&mut a);
    assert_eq!(*OUTPUT_DUE.lock().expect("output due"), [SPEAKERS]);
    let runs = runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].setup, ["--output-enhancements=on"]);
    assert!(!runs[0].capture_only);
    assert!(runs[0].restart_audio);
    assert_eq!(due(&a), MIC_GUID, "the microphone is not part of it");
}

/// Speakers the lane plays to, whose plan has nothing in the way.
fn plug_speakers_in(a: &mut App, listed: bool) -> DevicePlan {
    let mut speakers = microphone(SPEAKERS_GUID, listed);
    speakers.offers.vendor_effects = None;
    speakers.offers.raw = None;
    a.state
        .devices
        .push(device(SPEAKERS, "Speakers", DeviceDirection::Output));
    a.apo_status = Some(crossfx_core::apo::ApoStatusSnapshot {
        target: Some(SPEAKERS.to_owned()),
        ..crossfx_core::apo::ApoStatusSnapshot::default()
    });
    speakers
}

const BLOCK_EXCLUSIVE: Consent = Consent {
    enhancements: false,
    effects: None,
    raw: None,
    exclusive_blocked: Some(true),
    previous_port: false,
};

#[test]
fn the_outputs_options_decide_nothing_about_the_microphone() {
    let _guards = alone();
    let wakes = || DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    let record = |a: &App| {
        (
            due(a),
            a.mode_record.mic_apo_keep().to_vec(),
            a.users_microphone.clone(),
        )
    };
    // The speakers are set up and something is ticked, or an ordinary set-up with nothing ticked.
    for (listed, ticked) in [(true, BLOCK_EXCLUSIVE), (false, Consent::default())] {
        for result in [
            ApoHelperResult::Changed,
            ApoHelperResult::Nothing,
            ApoHelperResult::Cancelled,
            ApoHelperResult::Refused,
            ApoHelperResult::Failed(20),
            ApoHelperResult::Timeout,
        ] {
            next_result(result.clone());
            DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
            // One microphone is set up, and Windows has moved to another that could be.
            let mut a = with_microphone("engaged", true, MIC_GUID, &[THIRD_GUID]);
            select(&mut a, OTHER, "not_set_up", false);
            let speakers = plug_speakers_in(&mut a, listed);
            set_plan(Vec::new(), vec![speakers]);
            let before = record(&a);
            assert_eq!(before.0, MIC_GUID);
            open(&mut a, Side::Output);
            a.tick_effect_setup(ticked);
            a.apply_effect_setup();
            assert!(a.apo_busy());
            assert_eq!((record(&a), wakes()), (before.clone(), 0), "{result:?}");
            wait_for_helper(&mut a);
            assert_eq!(runs().len(), 1);
            // The engine says once more what it sees, as it does after every run.
            select(&mut a, OTHER, "not_set_up", false);
            assert_eq!((record(&a), wakes()), (before, 0), "{result:?}");
        }
    }
    // The buttons of the output's own tab still take the microphone in use along.
    for start in [App::start_apo_set_up as fn(&mut App), App::start_apo_repair] {
        next_result(ApoHelperResult::Changed);
        let mut a = with_microphone("engaged", true, MIC_GUID, &[]);
        select(&mut a, OTHER, "not_set_up", false);
        start(&mut a);
        assert_eq!(due(&a), OTHER_GUID);
        wait_for_helper(&mut a);
    }
}

#[test]
fn an_outputs_run_that_fails_takes_nothing_back_from_the_microphones_before_it() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    set_plan(vec![microphone(OTHER_GUID, false)], Vec::new());
    let mut a = with_microphone("engaged", true, MIC_GUID, &[THIRD_GUID]);
    select(&mut a, OTHER, "not_set_up", false);
    open(&mut a, Side::Microphone);
    a.apply_effect_setup();
    wait_for_helper(&mut a);
    assert!(a.microphone_run.is_some(), "the engine has not seen it yet");
    let keep = a.mode_record.mic_apo_keep().to_vec();
    let speakers = plug_speakers_in(&mut a, true);
    set_plan(Vec::new(), vec![speakers]);
    open(&mut a, Side::Output);
    a.tick_effect_setup(BLOCK_EXCLUSIVE);
    next_result(ApoHelperResult::Cancelled);
    a.apply_effect_setup();
    assert!(a.apo_busy());
    wait_for_helper(&mut a);
    assert_eq!(due(&a), OTHER_GUID, "it was set up");
    assert_eq!(a.mode_record.mic_apo_keep(), keep);
    assert_eq!(a.users_microphone.as_deref(), Some(OTHER));
}

#[test]
fn the_panes_actions_reach_the_dialog_and_its_removal_asks_its_question_elsewhere() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    set_plan(vec![microphone(MIC_GUID, true)], Vec::new());
    let mut a = with_microphone("engaged", true, MIC_GUID, &[]);
    let mut state = a.settings_state();
    a.handle_settings(
        &SettingsAction::OpenEffectSetup(Side::Microphone),
        &mut state,
    );
    assert!(state.effect_setup.is_some());
    a.poll_effect_setup();
    a.refresh_settings_state(&mut state);
    assert!(matches!(
        state.effect_setup.as_ref().map(|view| &view.reading),
        Some(PlanReading::Device(_))
    ));
    a.handle_settings(
        &SettingsAction::EffectSetup(EffectSetupAction::Remove),
        &mut state,
    );
    assert!(runs().is_empty());
    a.handle_settings(
        &SettingsAction::EffectSetup(EffectSetupAction::Close),
        &mut state,
    );
    assert!(state.effect_setup.is_none());
}

#[test]
fn a_record_that_cannot_be_written_keeps_the_helper_from_running() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    set_plan(vec![microphone(MIC_GUID, false)], Vec::new());
    let mut a = with_microphone("not_set_up", false, OTHER_GUID, &[]);
    open(&mut a, Side::Microphone);
    a.mode_record.fail();
    a.apply_effect_setup();
    assert!(!a.apo_busy());
    assert!(runs().is_empty(), "it would set the recorded one up");
    let said = notices(&a.drain_events());
    assert!(
        said.iter()
            .any(|text| text.contains("settings stay as they were")),
        "{said:?}"
    );
    assert_eq!(due(&a), OTHER_GUID);
    assert!(a.mode_record.mic_apo_keep().is_empty());
}

#[test]
fn the_meters_let_go_of_the_microphone_while_the_helper_runs() {
    let _guards = alone();
    next_result(ApoHelperResult::Changed);
    set_plan(vec![microphone(MIC_GUID, false)], Vec::new());
    let mut a = with_microphone("not_set_up", false, "", &[]);
    a.wizard_holds_microphone = true;
    // A `--watch --meters` stream's request goes and comes back with it.
    a.watch_input_meters(true);
    assert!(a.microphone_held && a.input_meters_asked);
    open(&mut a, Side::Microphone);
    a.apply_effect_setup();
    assert!(a.apo_busy() && !a.microphone_held && !a.input_meters_asked);
    wait_for_helper(&mut a);
    assert!(a.microphone_held, "and take it again afterwards");
    assert!(a.input_meters_asked);
}

#[test]
fn an_outputs_run_does_not_leave_the_microphones_run_on_the_record_for_good() {
    let _guards = alone();
    for result in [
        ApoHelperResult::Cancelled,
        ApoHelperResult::Changed,
        ApoHelperResult::Failed(1),
    ] {
        next_result(ApoHelperResult::Changed);
        set_plan(vec![microphone(OTHER_GUID, false)], Vec::new());
        let mut a = with_microphone("engaged", true, MIC_GUID, &[THIRD_GUID]);
        select(&mut a, OTHER, "not_set_up", false);
        open(&mut a, Side::Microphone);
        a.apply_effect_setup();
        wait_for_helper(&mut a);
        // The engine has not seen the microphone's effect yet when the output's run ends.
        let speakers = plug_speakers_in(&mut a, true);
        set_plan(Vec::new(), vec![speakers]);
        open(&mut a, Side::Output);
        a.tick_effect_setup(BLOCK_EXCLUSIVE);
        next_result(result.clone());
        a.apply_effect_setup();
        wait_for_helper(&mut a);
        for _ in 0..3 {
            select(&mut a, OTHER, "engaged", true);
        }
        // Another microphone, set up as well, is recorded once the user picks it.
        a.users_microphone = Some(MIC.to_owned());
        for _ in 0..3 {
            select(&mut a, MIC, "engaged", true);
        }
        assert!(a.microphone_run.is_none(), "{result:?}");
        assert_eq!(due(&a), MIC_GUID, "{result:?}");
    }
}
