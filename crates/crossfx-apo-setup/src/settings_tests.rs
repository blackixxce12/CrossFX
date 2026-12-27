//! `crate::settings` through the helper's own verbs, on `FakeOs`: whatever a microphone or an
//! output held before CrossFX comes back byte for byte, whichever call failed and wherever a run
//! was cut short.

use std::time::Duration;

use crossfx_core::apo::{CLSID_CAPTURE_APO, MIC_ON_CABLE, MODE_DEFAULT, MODE_RAW, MODE_SPEECH};
use crossfx_core::apo_vendor::{SYSTEM_CONTAINER, VendorMode};
use crossfx_hardening::deadline::Deadline;

use crate::capture::capture_endpoint_listed;
use crate::decide::endpoint_composite_has_clsid;
use crate::engine::{self, Options, Report};
use crate::exit::Exit;
use crate::fake::{FakeOs, bare_endpoint};
use crate::os::{com_matches, com_present, desired_capture_com_state};
use crate::settings::{Flow, RawValue, Request, SettingKey, Setup};
use crate::tests::capture_mic;

const MIC: &str = "{33333333-3333-4333-8333-333333333333}";
const OTHER_MIC: &str = "{44444444-4444-4444-8444-444444444444}";
const THIRD_MIC: &str = "{55555555-5555-4555-8555-555555555555}";
const OUTPUT: &str = "{11111111-1111-4111-8111-111111111111}";
const V1: &str = "{A060C797-0000-4000-8000-000000000001}";
const V2: &str = "{a060d0cb-0000-4000-8000-000000000002}";
const V3: &str = "{A07032BF-0000-4000-8000-000000000003}";
const DLL: &str = r"C:\Program Files\CrossFX\crossfx_apo.dll";

fn list(ids: &[&str]) -> RawValue {
    RawValue::multi_sz(&ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>())
}

/// The same strings as other installers write them: without the final terminator.
fn odd_list(ids: &[&str]) -> RawValue {
    let mut value = list(ids);
    value.bytes.truncate(value.bytes.len() - 2);
    value
}

fn system(values: &[(SettingKey, RawValue)], singles: &[(u32, &str)]) -> FakeOs {
    let mut os = FakeOs::default();
    let mut mic = capture_mic(MIC);
    for (pid, clsid) in singles {
        mic.clsid_lists
            .insert(*pid, crate::os::FxValue::Present(vec![(*clsid).to_owned()]));
    }
    os.capture_endpoints.push(mic);
    os.endpoints.push(bare_endpoint(OUTPUT));
    os.mic_apo_due = Some(format!("{{0.0.1.00000000}}.{MIC}"));
    os.apo_output_due = Some(format!("{{0.0.0.00000000}}.{OUTPUT}"));
    for clsid in [V1, V2, V3] {
        os.machine_clsids.insert(clsid.to_owned());
    }
    for (key, value) in values {
        os.put_setting(Flow::Capture, MIC, *key, Some(value.clone()));
    }
    os
}

/// A laptop microphone as Realtek's driver leaves it.
fn realtek() -> FakeOs {
    system(
        &[
            (SettingKey::ModeList, odd_list(&[V1, V2])),
            (SettingKey::EndpointList, odd_list(&[V3])),
            (
                SettingKey::ModeEffectModes,
                odd_list(&[MODE_DEFAULT, MODE_SPEECH]),
            ),
        ],
        &[],
    )
}

/// A maker that uses only the single values.
fn singles() -> FakeOs {
    system(
        &[(SettingKey::ModeEffectModes, odd_list(&[MODE_DEFAULT]))],
        &[(5, V1), (6, V2), (7, V3)],
    )
}

fn oldest_only() -> FakeOs {
    system(&[], &[(1, V1), (2, V2)])
}

fn plain() -> FakeOs {
    system(
        &[(
            SettingKey::ModeEffectModes,
            odd_list(&[MODE_DEFAULT, MODE_SPEECH]),
        )],
        &[],
    )
}

/// A list the journal of 1.2.x can hold without a loss.
fn tidy() -> FakeOs {
    system(
        &[(
            SettingKey::ModeEffectModes,
            list(&[MODE_DEFAULT, MODE_SPEECH]),
        )],
        &[],
    )
}

fn switched_off() -> FakeOs {
    system(
        &[
            (SettingKey::EnhancementsOffFx, RawValue::dword(1)),
            (SettingKey::ExclusiveAllowed, RawValue::dword(1)),
        ],
        &[],
    )
}

fn run(os: &mut FakeOs, microphone: Request) -> Report {
    let options = Options {
        capture_only: true,
        setup: Setup {
            microphone,
            output: Request::default(),
        },
        ..Options::default()
    };
    engine::repair(
        os,
        &Deadline::starting_now(Duration::from_secs(60)),
        &options,
    )
}

fn run_output(os: &mut FakeOs, output: Request) -> Report {
    let options = Options {
        setup: Setup {
            microphone: Request::default(),
            output,
        },
        ..Options::default()
    };
    engine::repair(
        os,
        &Deadline::starting_now(Duration::from_secs(60)),
        &options,
    )
}

fn remove(os: &mut FakeOs, capture_only: bool) -> Report {
    let options = Options {
        capture_only,
        ..Options::default()
    };
    engine::remove(
        os,
        &Deadline::starting_now(Duration::from_secs(60)),
        &options,
    )
}

/// Every value this feature may touch, as it is, and what the lists it only reads hold.
fn values(os: &mut FakeOs) -> Vec<(Flow, String, SettingKey, Option<RawValue>)> {
    let mut out = Vec::new();
    for (flow, guids) in [
        (
            Flow::Capture,
            os.capture_endpoints
                .iter()
                .map(|ep| ep.guid.clone())
                .collect::<Vec<_>>(),
        ),
        (
            Flow::Render,
            os.endpoints.iter().map(|ep| ep.guid.clone()).collect(),
        ),
    ] {
        for guid in guids {
            for key in SettingKey::ALL {
                if key.allowed_on(flow) {
                    let value = os.setting(flow, &guid, key);
                    out.push((flow, guid.clone(), key, value));
                }
            }
        }
    }
    out
}

fn strings(os: &mut FakeOs, key: SettingKey) -> Vec<String> {
    os.setting(Flow::Capture, MIC, key)
        .and_then(|value| value.strings())
        .unwrap_or_default()
}

fn assert_clean(
    os: &mut FakeOs,
    before: &[(Flow, String, SettingKey, Option<RawValue>)],
    what: &str,
) {
    assert_eq!(values(os), before, "{what}: the values of others");
    assert_eq!(os.settings_record, None, "{what}: the record");
    assert!(
        !os.capture_endpoints.iter().any(capture_endpoint_listed),
        "{what}: our class"
    );
    assert!(!com_present(&os.capture_com), "{what}: COM");
    assert!(
        !os.capture_endpoints.iter().any(|ep| ep.context_key_present),
        "{what}: context"
    );
}

/// What must hold at every moment: our class is in a list only while Windows can load it, and
/// there is a mode for it to run in.
fn assert_loadable(os: &mut FakeOs, what: &str) {
    for ep in os.capture_endpoints.clone() {
        if capture_endpoint_listed(&ep) {
            assert!(
                com_matches(&os.capture_com, &desired_capture_com_state(DLL)),
                "{what}: listed without its class"
            );
            assert!(
                ep.disable_sysfx != crate::os::FxValue::Malformed,
                "{what}: switch"
            );
        }
    }
}

const BESIDE: Request = Request {
    vendor: Some(VendorMode::Beside),
    raw: None,
    enhancements: false,
    exclusive_blocked: None,
    from_previous_port: false,
};
const INSTEAD: Request = Request {
    vendor: Some(VendorMode::Instead),
    ..BESIDE
};
const PLAIN: Request = Request {
    vendor: None,
    ..BESIDE
};
const RAW: Request = Request {
    raw: Some(true),
    ..PLAIN
};

/// A run that could not do what was asked on a microphone set up before, and then cannot install
/// the removal task either, takes nothing from it.
#[test]
fn a_task_failure_takes_nothing_from_a_microphone_the_run_left_as_it_was() {
    type Case = (fn(&mut FakeOs), Request);
    let cases: [Case; 2] = [
        (|os| os.settings_record_unreadable = true, PLAIN),
        (
            |os| {
                os.capture_endpoints[0].effect_pack_active = crate::os::FxValue::Present(true);
                os.capture_endpoints[0].effect_pack_name =
                    crate::os::FxValue::Present("Vendor".into());
            },
            RAW,
        ),
    ];
    for (in_the_way, request) in cases {
        let mut os = realtek();
        run(&mut os, BESIDE);
        in_the_way(&mut os);
        os.fail_install_repair_task = true;
        let (held, com) = (values(&mut os), os.capture_com.clone());
        assert_eq!(run(&mut os, request).exit, Exit::Failed);
        assert!(capture_endpoint_listed(&os.capture_endpoints[0]));
        assert_eq!(values(&mut os), held);
        assert_eq!(os.capture_com, com);
    }
}

type Scenario = (&'static str, fn() -> FakeOs, &'static [Request]);

/// A system and the runs made on it one after the other.
fn scenarios() -> Vec<Scenario> {
    const EVERYTHING: Request = Request {
        vendor: Some(VendorMode::Instead),
        raw: Some(true),
        enhancements: true,
        exclusive_blocked: Some(true),
        from_previous_port: false,
    };
    const RAW_OFF: Request = Request {
        raw: Some(false),
        ..PLAIN
    };
    const BLOCK: Request = Request {
        exclusive_blocked: Some(true),
        ..PLAIN
    };
    const ALLOW: Request = Request {
        exclusive_blocked: Some(false),
        ..PLAIN
    };
    const ENHANCE: Request = Request {
        enhancements: true,
        ..PLAIN
    };
    vec![
        ("beside a composite list", realtek, &[BESIDE]),
        ("instead of a composite list", realtek, &[INSTEAD]),
        ("beside single values", singles, &[BESIDE]),
        ("instead of single values", singles, &[INSTEAD]),
        ("instead of the oldest", oldest_only, &[INSTEAD]),
        ("beside, then instead", realtek, &[BESIDE, INSTEAD]),
        ("beside singles, then instead", singles, &[BESIDE, INSTEAD]),
        ("instead, then beside", singles, &[INSTEAD, BESIDE]),
        ("instead with everything", realtek, &[INSTEAD, EVERYTHING]),
        ("everything at once", switched_off, &[EVERYTHING]),
        ("ordinary, then RAW", plain, &[PLAIN, RAW]),
        ("RAW on and off", plain, &[RAW, RAW_OFF]),
        (
            "exclusive blocked, allowed",
            switched_off,
            &[ENHANCE, BLOCK, ALLOW],
        ),
    ]
}

#[test]
fn every_choice_is_carried_out_and_taken_back_byte_for_byte() {
    for (name, system, runs) in scenarios() {
        let mut os = system();
        let before = values(&mut os);
        for request in runs {
            let report = run(&mut os, *request);
            assert_eq!(report.exit, Exit::Changed, "{name}: {:?}", report.lines);
            assert_loadable(&mut os, name);
            // Asked again, or repaired: nothing to do.
            for again in [*request, PLAIN] {
                let held = values(&mut os);
                let report = run(&mut os, again);
                assert_eq!(report.exit, Exit::Nothing, "{name}: {:?}", report.lines);
                assert_eq!(values(&mut os), held, "{name}");
            }
        }
        assert_eq!(remove(&mut os, true).exit, Exit::Changed, "{name}");
        assert_clean(&mut os, &before, name);
    }
}

#[test]
fn the_lists_hold_what_was_agreed_to() {
    let mut os = realtek();
    run(&mut os, BESIDE);
    assert_eq!(
        strings(&mut os, SettingKey::ModeList),
        [CLSID_CAPTURE_APO, V1, V2]
    );
    assert_eq!(strings(&mut os, SettingKey::EndpointList), [V3]);
    assert_eq!(
        strings(&mut os, SettingKey::ModeEffectModes),
        [MODE_DEFAULT, MODE_SPEECH]
    );
    run(&mut os, INSTEAD);
    assert_eq!(strings(&mut os, SettingKey::ModeList), [CLSID_CAPTURE_APO]);
    assert_eq!(
        strings(&mut os, SettingKey::ModeEffectModes),
        [MODE_DEFAULT]
    );
    assert_eq!(strings(&mut os, SettingKey::EndpointList), [V3]);

    let mut os = singles();
    run(&mut os, BESIDE);
    assert_eq!(strings(&mut os, SettingKey::StreamList), [V1]);
    assert_eq!(
        strings(&mut os, SettingKey::ModeList),
        [CLSID_CAPTURE_APO, V2]
    );
    assert_eq!(strings(&mut os, SettingKey::EndpointList), [V3]);
    run(&mut os, INSTEAD);
    assert!(strings(&mut os, SettingKey::StreamList).is_empty());
    assert!(strings(&mut os, SettingKey::EndpointList).is_empty());

    let mut os = plain();
    run(&mut os, RAW);
    assert_eq!(
        strings(&mut os, SettingKey::ModeEffectModes),
        [MODE_DEFAULT, MODE_RAW]
    );
}

#[test]
fn a_maker_is_never_joined_without_being_asked() {
    for system in [realtek, singles, oldest_only] {
        let mut os = system();
        let before = values(&mut os);
        assert_eq!(run(&mut os, PLAIN).exit, Exit::Nothing);
        assert_clean(&mut os, &before, "not asked");
    }
    // The oldest effects cannot be chained.
    let mut os = oldest_only();
    let before = values(&mut os);
    assert_eq!(run(&mut os, BESIDE).exit, Exit::Failed);
    assert_clean(&mut os, &before, "beside the oldest");
}

/// Every run of every scenario cut short after every changing call, as if the process or the
/// computer died there; then either the program is removed, or the run is repeated and the
/// program removed after it.
#[test]
fn a_run_cut_short_anywhere_loses_nothing() {
    for (name, system, runs) in scenarios() {
        for cut_run in 0..runs.len() {
            for cut in 0.. {
                let mut os = system();
                let before = values(&mut os);
                for request in &runs[..cut_run] {
                    run(&mut os, *request);
                }
                let start = os.mutations;
                os.dead_after = Some(start + cut);
                run(&mut os, runs[cut_run]);
                let finished = os.mutations <= start + cut;
                os.clear_faults();
                let what = format!("{name}, run {cut_run}, cut after {cut}");
                assert_loadable(&mut os, &what);

                let mut again = os.clone();
                let report = remove(&mut os, true);
                assert!(
                    matches!(report.exit, Exit::Changed | Exit::Nothing),
                    "{what}: {:?}",
                    report.lines
                );
                assert_clean(&mut os, &before, &what);

                let report = run(&mut again, runs[cut_run]);
                assert!(
                    matches!(report.exit, Exit::Changed | Exit::Nothing),
                    "{what}, repeated: {:?}",
                    report.lines
                );
                let mut whole = system();
                for request in &runs[..=cut_run] {
                    run(&mut whole, *request);
                }
                assert_eq!(values(&mut again), values(&mut whole), "{what}, repeated");
                remove(&mut again, true);
                assert_clean(&mut again, &before, &format!("{what}, repeated"));
                if finished {
                    break;
                }
            }
        }
    }
}

/// One changing call fails and the run goes on to clean up after itself.
#[test]
fn a_single_failed_write_leaves_the_microphone_as_it_was_or_as_asked() {
    for (name, system, runs) in scenarios() {
        for failed_run in 0..runs.len() {
            for failing in 1.. {
                let mut os = system();
                let before = values(&mut os);
                for request in &runs[..failed_run] {
                    run(&mut os, *request);
                }
                let held = values(&mut os);
                let start = os.mutations;
                os.fail_mutation_at = Some(start + failing);
                run(&mut os, runs[failed_run]);
                let finished = os.mutations < start + failing;
                os.clear_faults();
                let what = format!("{name}, run {failed_run}, call {failing} fails");
                assert_loadable(&mut os, &what);
                let mut whole = system();
                for request in &runs[..=failed_run] {
                    run(&mut whole, *request);
                }
                let now = values(&mut os);
                assert!(
                    now == held || now == values(&mut whole),
                    "{what}: neither the old state nor the new"
                );
                remove(&mut os, true);
                assert_clean(&mut os, &before, &what);
                if finished {
                    break;
                }
            }
        }
    }
}

/// The removal itself is cut short, then finished by another one.
#[test]
fn a_removal_cut_short_anywhere_is_finished_by_the_next() {
    for (name, system, runs) in scenarios() {
        for cut in 0.. {
            let mut os = system();
            let before = values(&mut os);
            for request in runs {
                run(&mut os, *request);
            }
            let start = os.mutations;
            os.dead_after = Some(start + cut);
            remove(&mut os, true);
            let finished = os.mutations <= start + cut;
            os.clear_faults();
            let what = format!("{name}, removal cut after {cut}");
            assert_loadable(&mut os, &what);
            remove(&mut os, true);
            assert_clean(&mut os, &before, &what);
            if finished {
                break;
            }
        }
    }
}

#[test]
fn what_somebody_changed_after_us_is_theirs() {
    // The driver's update wrote its list anew.
    let mut os = realtek();
    run(&mut os, BESIDE);
    let newer = list(&[V3]);
    os.put_setting(
        Flow::Capture,
        MIC,
        SettingKey::ModeList,
        Some(newer.clone()),
    );
    os.put_setting(
        Flow::Capture,
        MIC,
        SettingKey::ExclusiveAllowed,
        Some(RawValue::dword(0)),
    );
    let mut expected = values(&mut os);
    // The endpoint list and the modes were still ours or untouched: as before CrossFX.
    let original = values(&mut realtek());
    for value in &mut expected {
        if value.2 == SettingKey::ModeEffectModes {
            *value = original
                .iter()
                .find(|other| other.1 == value.1 && other.2 == value.2)
                .cloned()
                .expect("the modes");
        }
    }
    let mut repaired = os.clone();
    remove(&mut os, true);
    assert_clean(&mut os, &expected, "rewritten by the driver");
    // A repair takes the new list along, and gives that one back.
    assert_eq!(run(&mut repaired, PLAIN).exit, Exit::Changed);
    assert_eq!(
        strings(&mut repaired, SettingKey::ModeList),
        [CLSID_CAPTURE_APO, V3]
    );
    remove(&mut repaired, true);
    assert_clean(&mut repaired, &expected, "repaired after the driver");

    // Another program put itself into our list.
    let mut os = realtek();
    run(&mut os, INSTEAD);
    os.put_setting(
        Flow::Capture,
        MIC,
        SettingKey::ModeList,
        Some(list(&[V3, CLSID_CAPTURE_APO])),
    );
    remove(&mut os, true);
    assert_eq!(strings(&mut os, SettingKey::ModeList), [V3]);

    // The user switched the enhancements off again, and allowed exclusive control again.
    let mut os = switched_off();
    run(
        &mut os,
        Request {
            enhancements: true,
            exclusive_blocked: Some(true),
            ..PLAIN
        },
    );
    os.put_setting(
        Flow::Capture,
        MIC,
        SettingKey::ExclusiveAllowed,
        Some(RawValue::dword(1)),
    );
    let held = values(&mut os);
    run(&mut os, PLAIN);
    assert_eq!(values(&mut os), held, "a repair does not switch it back");
}

/// A helper of 1.2.x, or the engine's emergency unhook, knows nothing of the record: it takes our
/// class out of the list and deletes a list that is empty then.
#[test]
fn an_older_removal_in_between_does_not_lose_the_makers_list() {
    for (request, left) in [(BESIDE, Some(list(&[V1, V2]))), (INSTEAD, None)] {
        let mut os = realtek();
        let before = values(&mut os);
        run(&mut os, request);
        os.put_setting(Flow::Capture, MIC, SettingKey::ModeList, left);
        remove(&mut os, true);
        assert_clean(&mut os, &before, "taken out in between");
    }
}

/// Beside a maker that uses only the single values our list holds a copy of its mode effect. What
/// an older removal leaves of that list is still the copy: it would hide the maker's own value for
/// good once an update of the driver changes that one.
#[test]
fn a_copy_an_older_removal_left_goes_too() {
    let left_behind = || {
        let mut os = singles();
        run(&mut os, BESIDE);
        os.put_setting(Flow::Capture, MIC, SettingKey::ModeList, Some(list(&[V2])));
        os
    };
    let before = values(&mut singles());
    let mut os = left_behind();
    let mut repaired = os.clone();
    assert_eq!(remove(&mut os, true).exit, Exit::Changed);
    assert_clean(&mut os, &before, "the copy");
    assert_eq!(run(&mut repaired, PLAIN).exit, Exit::Changed);
    assert_eq!(
        strings(&mut repaired, SettingKey::ModeList),
        [CLSID_CAPTURE_APO, V2]
    );
    remove(&mut repaired, true);
    assert_clean(&mut repaired, &before, "the copy, after a repair");

    // The maker's own value is gone: the copy is all that is left of its effect, and stays.
    let mut os = left_behind();
    os.capture_endpoints[0].clsid_lists.remove(&6);
    let mut repaired = os.clone();
    remove(&mut os, true);
    assert_eq!(strings(&mut os, SettingKey::ModeList), [V2]);
    assert_eq!(os.settings_record, None);
    run(&mut repaired, PLAIN);
    assert_eq!(
        strings(&mut repaired, SettingKey::ModeList),
        [CLSID_CAPTURE_APO, V2]
    );
    remove(&mut repaired, true);
    assert_eq!(strings(&mut repaired, SettingKey::ModeList), [V2]);
}

/// The next run after such a removal may change the choice, and may be cut short in the middle: the
/// record still explains the missing list.
#[test]
fn a_run_cut_short_after_an_older_removal_loses_nothing() {
    for (name, system, first, left, then) in [
        (
            "a list of ours alone",
            realtek as fn() -> FakeOs,
            INSTEAD,
            None,
            BESIDE,
        ),
        (
            "beside the maker's list",
            realtek,
            BESIDE,
            Some(list(&[V1, V2])),
            INSTEAD,
        ),
        ("beside a copy", singles, BESIDE, Some(list(&[V2])), INSTEAD),
    ] {
        for cut in 0.. {
            let mut os = system();
            let before = values(&mut os);
            run(&mut os, first);
            os.put_setting(Flow::Capture, MIC, SettingKey::ModeList, left.clone());
            let start = os.mutations;
            os.dead_after = Some(start + cut);
            run(&mut os, then);
            let finished = os.mutations <= start + cut;
            os.clear_faults();
            let what = format!("{name}, cut after {cut}");
            assert_loadable(&mut os, &what);
            remove(&mut os, true);
            assert_clean(&mut os, &before, &what);
            if finished {
                break;
            }
        }
    }
}

/// An update of the driver takes the maker's list away, and ours with it: the old one does not come
/// back over the effects the microphone has now.
#[test]
fn a_list_the_driver_took_away_does_not_come_back() {
    // Ours held the maker's effects too, so no removal of CrossFX's leaves nothing.
    let mut os = realtek();
    run(&mut os, BESIDE);
    os.put_setting(Flow::Capture, MIC, SettingKey::ModeList, None);
    os.capture_endpoints[0]
        .clsid_lists
        .insert(6, crate::os::FxValue::Present(vec![V3.to_owned()]));
    let mut repaired = os.clone();
    assert_eq!(remove(&mut os, true).exit, Exit::Changed);
    assert_eq!(os.setting(Flow::Capture, MIC, SettingKey::ModeList), None);
    assert_eq!(os.settings_record, None);
    // A repair joins the new effect, and a removal after it leaves that one alone.
    let report = run(&mut repaired, PLAIN);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert_eq!(
        strings(&mut repaired, SettingKey::ModeList),
        [CLSID_CAPTURE_APO, V3]
    );
    remove(&mut repaired, true);
    assert_eq!(
        repaired.setting(Flow::Capture, MIC, SettingKey::ModeList),
        None
    );

    // Ours stood alone, so an older removal may have deleted it; but the maker's classes are gone.
    for (known, back) in [(&[V1, V2] as &[&str], true), (&[V1], false), (&[], false)] {
        let mut os = realtek();
        let before = values(&mut os);
        run(&mut os, INSTEAD);
        os.put_setting(Flow::Capture, MIC, SettingKey::ModeList, None);
        os.machine_clsids = known.iter().map(|id| (*id).to_owned()).collect();
        // The same with a repair in between, which writes our list anew.
        let mut repaired = os.clone();
        run(&mut repaired, INSTEAD);
        assert!(capture_endpoint_listed(&repaired.capture_endpoints[0]));
        remove(&mut repaired, true);
        assert_eq!(
            strings(&mut repaired, SettingKey::ModeList).is_empty(),
            !back,
            "repaired, {known:?}"
        );
        remove(&mut os, true);
        assert_eq!(os.settings_record, None);
        if back {
            assert_clean(&mut os, &before, "still registered");
        } else {
            assert_eq!(os.setting(Flow::Capture, MIC, SettingKey::ModeList), None);
        }
    }
    // Our own list, untouched: what was there before goes back whatever became of its classes.
    let mut os = realtek();
    let before = values(&mut os);
    run(&mut os, INSTEAD);
    os.machine_clsids.clear();
    remove(&mut os, true);
    assert_clean(&mut os, &before, "nothing changed in between");
}

/// The driver left the microphone without `FxProperties`: the uninstallation goes through, and what
/// was changed in `Properties` goes back.
#[test]
fn a_microphone_without_its_effects_key_does_not_stop_the_removal() {
    for request in [BESIDE, INSTEAD] {
        let mut os = realtek();
        os.put_setting(
            Flow::Capture,
            MIC,
            SettingKey::ExclusiveAllowed,
            Some(RawValue::dword(1)),
        );
        run(
            &mut os,
            Request {
                exclusive_blocked: Some(true),
                ..request
            },
        );
        run_output(&mut os, PLAIN);
        assert!(endpoint_composite_has_clsid(&os.endpoints[0]));
        for key in SettingKey::ALL {
            if key.in_fx_properties() {
                os.put_setting(Flow::Capture, MIC, key, None);
            }
        }
        os.capture_endpoints[0].has_fx_properties = false;
        let report = engine::unhook(
            &mut os,
            &Deadline::starting_now(Duration::from_secs(60)),
            &Options::default(),
        );
        assert!(
            matches!(report.exit, Exit::Changed | Exit::PendingRemoval),
            "{:?}",
            report.lines
        );
        assert_eq!(
            os.setting(Flow::Capture, MIC, SettingKey::ExclusiveAllowed),
            Some(RawValue::dword(1))
        );
        assert_eq!(os.setting(Flow::Capture, MIC, SettingKey::ModeList), None);
        assert!(!endpoint_composite_has_clsid(&os.endpoints[0]));
        assert_eq!(os.settings_record, None);
        assert!(!com_present(&os.capture_com));
    }
}

#[test]
fn a_refused_wish_leaves_a_working_microphone_alone() {
    let mut os = realtek();
    run(&mut os, BESIDE);
    let held = values(&mut os);
    let record = os.settings_record.clone();
    let report = run(&mut os, RAW);
    assert_eq!(report.exit, Exit::Failed);
    assert!(
        report.lines.iter().any(|l| l.contains("raw_beside_vendor")),
        "{:?}",
        report.lines
    );
    assert_eq!(values(&mut os), held);
    assert_eq!(os.settings_record, record);
    assert!(capture_endpoint_listed(&os.capture_endpoints[0]));
}

#[test]
fn a_damaged_record_blocks_changes_but_not_the_removal() {
    let mut os = realtek();
    run(&mut os, BESIDE);
    os.settings_record_unreadable = true;
    let held = values(&mut os);
    for request in [PLAIN, INSTEAD] {
        assert_eq!(run(&mut os, request).exit, Exit::Failed);
        assert_eq!(values(&mut os), held);
    }
    let report = remove(&mut os, true);
    assert_eq!(report.exit, Exit::Changed);
    assert!(
        report
            .lines
            .iter()
            .any(|line| line == crate::settings::UNREADABLE)
    );
    assert_eq!(strings(&mut os, SettingKey::ModeList), [V1, V2]);
    assert!(!com_present(&os.capture_com));

    // An ordinary microphone needs no record, unless its list could not be given back without.
    let mut os = tidy();
    os.settings_record_unreadable = true;
    assert_eq!(run(&mut os, PLAIN).exit, Exit::Changed);
    let mut os = plain();
    os.settings_record_unreadable = true;
    let held = values(&mut os);
    assert_eq!(run(&mut os, PLAIN).exit, Exit::Failed);
    assert_eq!(values(&mut os), held);
    assert!(!capture_endpoint_listed(&os.capture_endpoints[0]));
}

/// The journal keeps lists as strings; a value those would not give back exactly goes into the
/// record, and only such a one.
#[test]
fn only_a_list_the_journal_would_lose_goes_into_the_record() {
    let mut os = tidy();
    let before = values(&mut os);
    assert_eq!(run(&mut os, PLAIN).exit, Exit::Changed);
    assert_eq!(os.settings_record, None, "an ordinary registration");
    remove(&mut os, true);
    assert_clean(&mut os, &before, "ordinary");

    let single = |text: &str| RawValue {
        kind: 1,
        ..RawValue::multi_sz(&[text.to_owned()])
    };
    for (what, key, value) in [
        (
            "no final terminator",
            SettingKey::ModeEffectModes,
            odd_list(&[MODE_DEFAULT, MODE_SPEECH]),
        ),
        (
            "spaces",
            SettingKey::ModeEffectModes,
            list(&[&format!(" {MODE_DEFAULT} "), MODE_SPEECH]),
        ),
        ("an empty list", SettingKey::ModeEffectModes, list(&[])),
        ("an empty effect list", SettingKey::ModeList, list(&[])),
        ("another type", SettingKey::ModeEffectModes, single("")),
    ] {
        let mut os = system(&[(key, value)], &[]);
        let before = values(&mut os);
        let report = run(&mut os, PLAIN);
        assert_eq!(report.exit, Exit::Changed, "{what}: {:?}", report.lines);
        assert!(os.settings_record.is_some(), "{what}");
        assert_eq!(run(&mut os, PLAIN).exit, Exit::Nothing, "{what}");
        assert_eq!(remove(&mut os, true).exit, Exit::Changed, "{what}");
        assert_clean(&mut os, &before, what);
    }

    // The driver wrote its list again after the registration; the journal knows the one before.
    let mut os = tidy();
    run(&mut os, PLAIN);
    let newer = list(&[MODE_DEFAULT, MODE_RAW]);
    os.put_setting(
        Flow::Capture,
        MIC,
        SettingKey::ModeEffectModes,
        Some(newer.clone()),
    );
    assert_eq!(run(&mut os, PLAIN).exit, Exit::Changed);
    assert_eq!(
        strings(&mut os, SettingKey::ModeEffectModes),
        [MODE_DEFAULT]
    );
    remove(&mut os, true);
    assert_eq!(
        os.setting(Flow::Capture, MIC, SettingKey::ModeEffectModes),
        Some(newer)
    );
}

/// The microphone of a computer that comes from 1.2.2: only CrossFX's effect and Voice Clarity,
/// two channels, and a journal as that version wrote it. An update changes nothing about it.
#[test]
fn a_microphone_set_up_by_1_2_2_is_left_as_it_is() {
    let mut os = tidy();
    {
        let mic = &mut os.capture_endpoints[0];
        mic.effect_pack_name = crate::os::FxValue::Present("voice_clarity".to_owned());
        mic.effect_pack_active = crate::os::FxValue::Present(true);
        mic.context_key_present = true;
    }
    os.capture_context_dacls
        .insert(MIC.to_owned(), os.host.console_user_sid.clone().unwrap());
    os.capture_com = desired_capture_com_state(DLL);
    os.engine_repair_task_present = true;
    os.put_setting(
        Flow::Capture,
        MIC,
        SettingKey::ModeList,
        Some(list(&[CLSID_CAPTURE_APO])),
    );
    os.put_setting(
        Flow::Capture,
        MIC,
        SettingKey::ModeEffectModes,
        Some(list(&[MODE_DEFAULT])),
    );
    let journal = format!(
        r#"{{"schema":1,"version":"1.2.2","run_id":"r","stage":"done",
        "dll_path":"C:\\Program Files\\CrossFX\\crossfx_apo.dll","capture_com_written":true,
        "capture_com_prior":null,"capture_com_changed_by_run":"r","com_written":false,
        "com_prior":null,"com_changed_by_run":null,"com_added_by":null,
        "engine_state_created_by":null,"journal_created_by":"r","endpoints":[{{"flow":"capture",
        "guid":"{MIC}","composite_key":"{{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}},14",
        "composite_prior":null,"composite_written":["{CLSID_CAPTURE_APO}"],
        "modes_key":"{{d3993a3f-99c2-4402-b5ec-a92a0367664b}},6",
        "modes_prior":["{MODE_DEFAULT}","{MODE_SPEECH}"],"modes_written":["{MODE_DEFAULT}"],
        "context_created":true,"context_prior_existed":false,"added_by":"r"}}]}}"#
    );
    os.journal = Some(serde_json::from_str(&journal).expect("a journal of 1.2.2"));
    let held = values(&mut os);
    let kept = os.journal.clone();
    let deadline = || Deadline::starting_now(Duration::from_secs(60));
    let _ = engine::task_c(&mut os, &deadline());
    let _ = engine::register(
        &mut os,
        &deadline(),
        &Options {
            from_installer: true,
            ..Options::default()
        },
    );
    let report = run(&mut os, PLAIN);
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert_eq!(values(&mut os), held);
    assert_eq!(os.settings_record, None);
    let entry = |journal: &Option<crate::os::Journal>| {
        journal
            .as_ref()
            .and_then(|j| j.endpoints.iter().find(|e| e.flow == "capture").cloned())
    };
    assert_eq!(entry(&os.journal), entry(&kept));
    // An explicit choice, and the way back over both notes.
    assert_eq!(run(&mut os, RAW).exit, Exit::Changed);
    assert_eq!(
        strings(&mut os, SettingKey::ModeEffectModes),
        [MODE_DEFAULT, MODE_RAW]
    );
    remove(&mut os, true);
    assert_eq!(strings(&mut os, SettingKey::ModeList), [""; 0]);
    assert_eq!(
        strings(&mut os, SettingKey::ModeEffectModes),
        [MODE_DEFAULT, MODE_SPEECH]
    );
}

/// Windows denies a write and then the clean-up after it as well: what was there before stays on
/// record, in the journal for an ordinary registration, so a later removal still gives it back.
#[test]
fn a_clean_up_that_fails_too_leaves_the_way_back() {
    for (name, system, runs) in scenarios().into_iter().chain([(
        "ordinary, exact",
        tidy as fn() -> FakeOs,
        &[PLAIN] as &'static [Request],
    )]) {
        for failing in 1.. {
            let mut os = system();
            let before = values(&mut os);
            for request in &runs[..runs.len() - 1] {
                run(&mut os, *request);
            }
            let start = os.mutations;
            // Two denied in a row, wherever the second one falls.
            os.fail_mutation_at = Some(start + failing);
            os.fail_next_too = true;
            run(&mut os, runs[runs.len() - 1]);
            let finished = os.mutations < start + failing;
            os.clear_faults();
            let what = format!("{name}, calls {failing} and the next fail");
            assert_loadable(&mut os, &what);
            remove(&mut os, true);
            assert_clean(&mut os, &before, &what);
            if finished {
                break;
            }
        }
    }
}

#[test]
fn an_endpoint_windows_forgot_is_forgotten_too() {
    let mut os = realtek();
    run(&mut os, INSTEAD);
    os.capture_endpoints.clear();
    remove(&mut os, true);
    assert_eq!(os.settings_record, None);
}

fn two_microphones() -> FakeOs {
    let mut os = realtek();
    run(&mut os, BESIDE);
    os.capture_endpoints.push(capture_mic(OTHER_MIC));
    os
}

#[test]
fn a_microphone_stays_registered_whichever_one_is_due() {
    let task = |os: &mut FakeOs| {
        let _ = engine::task_c(os, &Deadline::starting_now(Duration::from_secs(60)));
    };
    let listed = |os: &FakeOs| -> Vec<bool> {
        os.capture_endpoints
            .iter()
            .map(capture_endpoint_listed)
            .collect()
    };
    // Another one is due, picked in CrossFX or made the default by Windows.
    let mut os = two_microphones();
    let held = values(&mut os);
    os.mic_apo_due = Some(OTHER_MIC.to_owned());
    task(&mut os);
    assert_eq!(values(&mut os), held);
    assert!(os.engine_repair_task_present);
    // The other one is set up beside it.
    assert_eq!(run(&mut os, PLAIN).exit, Exit::Changed);
    assert_eq!(listed(&os), [true, true]);
    // A failed set-up of a third takes back that one alone.
    os.capture_endpoints.push(capture_mic(THIRD_MIC));
    os.mic_apo_due = Some(THIRD_MIC.to_owned());
    os.fail_install_repair_task = true;
    assert_eq!(run(&mut os, PLAIN).exit, Exit::Failed);
    os.clear_faults();
    assert_eq!(listed(&os), [true, true, false]);
    assert!(com_present(&os.capture_com));
    // None is due, or the record is damaged or gone: 1.3.0 wrote the empty string with the
    // processing switched off, and another user of the computer may have it in theirs.
    for due in [Some(""), Some(" "), Some("{not-a-guid}"), Some("apo"), None] {
        os.mic_apo_due = due.map(str::to_owned);
        task(&mut os);
        assert_eq!(run(&mut os, PLAIN).exit, Exit::Nothing, "{due:?}");
        run_output(&mut os, PLAIN);
        assert_eq!(listed(&os), [true, true, false], "{due:?}");
        assert!(com_present(&os.capture_com) && os.engine_repair_task_present);
    }
    // A cable carries the microphone: all of them go, the maker's values back.
    os.mic_apo_due = Some(MIC_ON_CABLE.to_owned());
    task(&mut os);
    assert_eq!(listed(&os), [false, false, false]);
    assert_eq!(strings(&mut os, SettingKey::ModeList), [V1, V2]);
    assert!(!com_present(&os.capture_com));
}

#[test]
fn the_due_microphone_stays_set_up_while_it_is_unplugged() {
    for system in [tidy, realtek] {
        let mut os = system();
        run(&mut os, BESIDE);
        let held = values(&mut os);
        os.capture_endpoints[0].present = false;
        os.capture_endpoints[0].devnode_working = false;
        for request in [PLAIN, INSTEAD] {
            run(&mut os, request);
            assert_eq!(values(&mut os), held, "{request:?}");
            assert!(capture_endpoint_listed(&os.capture_endpoints[0]));
        }
        assert_eq!(remove(&mut os, true).exit, Exit::Changed);
        assert_eq!(os.settings_record, None);
    }
}

/// What the microphone [`MIC`] holds.
fn microphone_values(os: &mut FakeOs) -> Vec<(SettingKey, Option<RawValue>)> {
    values(os)
        .into_iter()
        .filter(|(flow, guid, ..)| *flow == Flow::Capture && guid == MIC)
        .map(|(_, _, key, value)| (key, value))
        .collect()
}

/// A run about the output passes the microphone too. That its enhancements were switched off, or
/// that a driver update gave it effects, is no request to take its set-up away; every way of
/// really giving it up still does.
#[test]
fn a_run_about_the_output_leaves_a_microphone_the_user_decides_about() {
    type System = fn() -> FakeOs;
    let cases: [(&str, System, Request, SettingKey, RawValue); 5] = [
        (
            "instead, enhancements off",
            realtek,
            INSTEAD,
            SettingKey::EnhancementsOffFx,
            RawValue::dword(1),
        ),
        (
            "beside, enhancements off",
            realtek,
            BESIDE,
            SettingKey::EnhancementsOffFx,
            RawValue::dword(1),
        ),
        (
            "ordinary, enhancements off",
            tidy,
            PLAIN,
            SettingKey::EnhancementsOffFx,
            RawValue::dword(1),
        ),
        (
            "ordinary, new effects",
            tidy,
            PLAIN,
            SettingKey::EndpointList,
            list(&[V1]),
        ),
        (
            "raw, new effects",
            plain,
            RAW,
            SettingKey::EndpointList,
            list(&[V1]),
        ),
    ];
    for (what, system, request, key, value) in cases {
        let spoiled = || {
            let mut os = system();
            assert_eq!(run(&mut os, request).exit, Exit::Changed, "{what}");
            os.put_setting(Flow::Capture, MIC, key, Some(value.clone()));
            os
        };
        // What it must hold once the effect is given up: its own values, and the later change.
        let mut untouched = system();
        untouched.put_setting(Flow::Capture, MIC, key, Some(value.clone()));
        let given_back = microphone_values(&mut untouched);

        let mut os = spoiled();
        let held = microphone_values(&mut os);
        for output in [OUTPUT_ON, PLAIN] {
            let report = run_output(&mut os, output);
            assert!(
                matches!(report.exit, Exit::Changed | Exit::Nothing),
                "{what}: {:?}",
                report.lines
            );
            assert_eq!(microphone_values(&mut os), held, "{what}");
            assert!(capture_endpoint_listed(&os.capture_endpoints[0]), "{what}");
            assert_loadable(&mut os, what);
        }
        assert!(os.engine_repair_task_present, "{what}");

        type GiveUp = fn(&mut FakeOs);
        let ways: [(&str, GiveUp); 5] = [
            ("on a cable", |os| {
                os.mic_apo_due = Some(MIC_ON_CABLE.to_owned());
                run_output(os, PLAIN);
            }),
            ("on a cable, by the task", |os| {
                os.mic_apo_due = Some(MIC_ON_CABLE.to_owned());
                let _ = engine::task_c(os, &Deadline::starting_now(Duration::from_secs(60)));
            }),
            ("remove --capture-only", |os| {
                remove(os, true);
            }),
            ("remove", |os| {
                remove(os, false);
            }),
            ("remove after a run about the output", |os| {
                run_output(os, PLAIN);
                remove(os, true);
            }),
        ];
        for (way, give_up) in ways {
            let mut os = spoiled();
            give_up(&mut os);
            assert!(
                !capture_endpoint_listed(&os.capture_endpoints[0]),
                "{what}: {way}"
            );
            assert_eq!(microphone_values(&mut os), given_back, "{what}: {way}");
        }
    }
}

#[test]
fn a_microphone_in_another_port_takes_its_choices_along() {
    let container = "{54009C57-1234-5678-8001-010203040506}";
    let moved = || {
        let mut os = realtek();
        os.capture_endpoints[0].container_id = Some(container.to_owned());
        run(
            &mut os,
            Request {
                exclusive_blocked: Some(true),
                ..INSTEAD
            },
        );
        let mut other = realtek().capture_endpoints.remove(0);
        other.guid = OTHER_MIC.to_owned();
        other.container_id = Some(container.to_owned());
        os.capture_endpoints[0].present = false;
        os.capture_endpoints.push(other);
        os.mic_apo_due = Some(OTHER_MIC.to_owned());
        os
    };
    let port = Request {
        from_previous_port: true,
        ..PLAIN
    };
    let mut os = moved();
    let offer = offers(&mut os);
    assert_eq!(
        offer.previous_port.map(|port| port.guid),
        Some(MIC.to_owned())
    );
    // An ordinary run asks for nothing, so the maker's effects still stand in the way.
    assert_eq!(run(&mut os.clone(), PLAIN).exit, Exit::Nothing);
    assert_eq!(run(&mut os, port).exit, Exit::Changed);
    assert!(os.capture_endpoints.iter().all(capture_endpoint_listed));
    assert_eq!(
        os.setting(Flow::Capture, OTHER_MIC, SettingKey::ExclusiveAllowed),
        Some(RawValue::dword(0))
    );
    // Not the same device, still plugged in, or the computer's own container: refused.
    for change in [
        |os: &mut FakeOs| os.capture_endpoints[0].present = true,
        |os: &mut FakeOs| os.capture_endpoints[0].container_id = None,
        |os: &mut FakeOs| {
            for ep in &mut os.capture_endpoints {
                ep.container_id = Some(SYSTEM_CONTAINER.to_owned());
            }
        },
    ] {
        let mut os = moved();
        change(&mut os);
        let held = values(&mut os);
        assert_eq!(offers(&mut os).previous_port, None);
        assert_eq!(run(&mut os, port).exit, Exit::Failed);
        assert_eq!(values(&mut os), held);
    }

    // The former port stays until its choices are taken over, whatever runs first, and after that.
    let task = |os: &mut FakeOs| {
        let _ = engine::task_c(os, &Deadline::starting_now(Duration::from_secs(60)));
    };
    let listed = |os: &FakeOs| -> Vec<bool> {
        os.capture_endpoints
            .iter()
            .map(capture_endpoint_listed)
            .collect()
    };
    {
        let mut os = moved();
        let held = values(&mut os);
        task(&mut os);
        assert_eq!(run(&mut os, PLAIN).exit, Exit::Nothing);
        assert_eq!(values(&mut os), held);
        assert!(com_present(&os.capture_com) && os.engine_repair_task_present);
        // A set-up of the new port that fails leaves the former one as it was.
        let mut failing = os.clone();
        failing.fail_install_repair_task = true;
        assert_eq!(run(&mut failing, port).exit, Exit::Failed);
        assert_eq!(values(&mut failing), held);
        assert!(com_present(&failing.capture_com));

        assert_eq!(
            offers(&mut os).previous_port.map(|port| port.guid),
            Some(MIC.to_owned())
        );
        let report = run(&mut os, port);
        assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
        assert_eq!(listed(&os), [true, true]);
        assert_eq!(
            os.setting(Flow::Capture, OTHER_MIC, SettingKey::ExclusiveAllowed),
            Some(RawValue::dword(0))
        );
        task(&mut os);
        assert_eq!(listed(&os), [true, true]);
        assert!(com_present(&os.capture_com));
        // A removal spares neither.
        let mut os = moved();
        assert_eq!(remove(&mut os, true).exit, Exit::Changed);
        assert_eq!(listed(&os), [false, false]);
        assert_eq!(os.settings_record, None);
        assert!(!com_present(&os.capture_com));
    }
}

fn silent_output() -> FakeOs {
    let mut os = system(&[], &[]);
    os.mic_apo_due = None;
    os.put_setting(
        Flow::Render,
        OUTPUT,
        SettingKey::EnhancementsOffProperties,
        Some(RawValue::dword(1)),
    );
    os
}

const OUTPUT_ON: Request = Request {
    enhancements: true,
    exclusive_blocked: Some(true),
    ..PLAIN
};

#[test]
fn an_outputs_switches_are_changed_for_the_effect_and_given_back() {
    let mut os = silent_output();
    let before = values(&mut os);
    // Not asked: the output stays out of reach.
    run_output(&mut os, PLAIN);
    assert!(!endpoint_composite_has_clsid(&os.endpoints[0]));
    assert_eq!(values(&mut os), before);
    let report = run_output(&mut os, OUTPUT_ON);
    assert_eq!(report.exit, Exit::Changed, "{:?}", report.lines);
    assert!(endpoint_composite_has_clsid(&os.endpoints[0]));
    assert_eq!(
        os.setting(Flow::Render, OUTPUT, SettingKey::EnhancementsOffProperties),
        Some(RawValue::dword(0))
    );
    assert!(os.state.as_ref().is_some_and(|state| state.restart_pending));
    assert_eq!(run_output(&mut os, OUTPUT_ON).exit, Exit::Nothing);
    // The microphone's removal is none of the output's business.
    remove(&mut os, true);
    assert!(os.settings_record.is_some());
    // Without a restart of the audio service the effect's removal only waits for one; the
    // switches are back already.
    assert_eq!(remove(&mut os, false).exit, Exit::PendingRemoval);
    assert_eq!(values(&mut os), before);
    assert_eq!(os.settings_record, None);
}

#[test]
fn smart_app_control_takes_the_switches_back_with_the_effect() {
    let mut os = silent_output();
    let before = values(&mut os);
    run_output(&mut os, OUTPUT_ON);
    os.host.sac_enforcing = true;
    let report = engine::register(
        &mut os,
        &Deadline::starting_now(Duration::from_secs(60)),
        &Options {
            from_installer: true,
            ..Options::default()
        },
    );
    assert_eq!(report.exit, Exit::Nothing, "{:?}", report.lines);
    assert!(!endpoint_composite_has_clsid(&os.endpoints[0]));
    assert_eq!(values(&mut os), before);
    assert_eq!(os.settings_record, None);
}

/// "Pending" would say that the rest finishes by itself. While an output still has a setting of
/// CrossFX's, the removal has failed, says which, and the next one or the finalizer tries again.
#[test]
fn an_output_setting_that_cannot_be_put_back_is_a_failure() {
    let deadline = || Deadline::starting_now(Duration::from_secs(60));
    for whole in [false, true] {
        let mut os = silent_output();
        let before = values(&mut os);
        run_output(&mut os, OUTPUT_ON);
        os.fail_write_setting = true;
        let removal = |os: &mut FakeOs| {
            let options = Options {
                render_only: !whole,
                ..Options::default()
            };
            if whole {
                engine::unhook(os, &deadline(), &options)
            } else {
                engine::remove(os, &deadline(), &options)
            }
        };
        let report = removal(&mut os);
        assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
        assert!(
            report
                .lines
                .iter()
                .any(|line| line.contains(OUTPUT) && line.contains("write_setting"))
                && report
                    .lines
                    .iter()
                    .any(|line| line.contains("could not be put back")),
            "{:?}",
            report.lines
        );
        assert!(!endpoint_composite_has_clsid(&os.endpoints[0]));
        assert!(os.settings_record.is_some());
        let state = os.state.clone().expect("the pending removal");
        assert!(state.pending_removal);
        assert_eq!(state.last_error, "output_settings");
        // Asked again: this time it goes, and only the restart is still missing.
        let mut again = os.clone();
        again.clear_faults();
        assert_eq!(removal(&mut again).exit, Exit::PendingRemoval);
        assert_eq!(values(&mut again), before);
        assert_eq!(again.settings_record, None);
        // Or by the finalizer, after Windows restarted; while it cannot, it keeps the removal.
        os.host.boot_marker += 10_000_000_000;
        assert_eq!(engine::finalize(&mut os, &deadline()).exit, Exit::Failed);
        assert!(os.state.as_ref().is_some_and(|state| state.pending_removal));
        os.clear_faults();
        assert_eq!(engine::finalize(&mut os, &deadline()).exit, Exit::Changed);
        assert_eq!(values(&mut os), before);
        assert_eq!(os.settings_record, None);
    }
}

/// The record of what was changed cannot be read: the removal must not end as if nothing had been.
#[test]
fn a_record_that_cannot_be_read_is_a_failed_removal() {
    let deadline = || Deadline::starting_now(Duration::from_secs(60));
    let render_only = Options {
        render_only: true,
        ..Options::default()
    };
    let mut os = silent_output();
    let before = values(&mut os);
    run_output(&mut os, OUTPUT_ON);
    let record = os.settings_record.clone();
    assert!(record.is_some());
    os.fail_read_settings_record = true;
    let report = engine::remove(&mut os, &deadline(), &render_only);
    assert_eq!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert!(
        report
            .lines
            .iter()
            .any(|line| line.contains("read_settings_record")),
        "{:?}",
        report.lines
    );
    assert!(!endpoint_composite_has_clsid(&os.endpoints[0]));
    assert_eq!(os.settings_record, record);
    // The finalizer does not end the removal either while it cannot read it.
    os.host.boot_marker += 10_000_000_000;
    let mut again = os.clone();
    assert_eq!(engine::finalize(&mut os, &deadline()).exit, Exit::Failed);
    assert!(os.state.as_ref().is_some_and(|state| state.pending_removal));
    os.clear_faults();
    assert_eq!(engine::finalize(&mut os, &deadline()).exit, Exit::Changed);
    assert_eq!(values(&mut os), before);
    assert_eq!(os.settings_record, None);
    // Or the next removal.
    again.clear_faults();
    let report = engine::remove(&mut again, &deadline(), &render_only);
    assert_ne!(report.exit, Exit::Failed, "{:?}", report.lines);
    assert_eq!(values(&mut again), before);
    assert_eq!(again.settings_record, None);

    // Damaged or of a newer version: no later run can do more, so the removal goes through and
    // says what stays, once.
    for whole in [false, true] {
        let mut os = silent_output();
        run_output(&mut os, OUTPUT_ON);
        os.settings_record_unreadable = true;
        let report = if whole {
            engine::unhook(&mut os, &deadline(), &Options::default())
        } else {
            engine::remove(&mut os, &deadline(), &render_only)
        };
        assert_eq!(report.exit, Exit::PendingRemoval, "{:?}", report.lines);
        let said = report
            .lines
            .iter()
            .filter(|line| *line == crate::settings::UNREADABLE);
        assert_eq!(said.count(), 1, "{:?}", report.lines);
        assert!(!endpoint_composite_has_clsid(&os.endpoints[0]));
    }
}

#[test]
fn an_output_that_cannot_be_set_up_keeps_its_switches() {
    // Unknown, gone, or not a device of its own.
    for change in [
        |os: &mut FakeOs| os.apo_output_due = None,
        |os: &mut FakeOs| os.apo_output_due = Some("..\\Capture".to_owned()),
        |os: &mut FakeOs| os.apo_output_due = Some(MIC.to_owned()),
        |os: &mut FakeOs| os.endpoints[0].enumerator = "ROOT".to_owned(),
    ] {
        let mut os = silent_output();
        change(&mut os);
        let before = values(&mut os);
        assert_eq!(run_output(&mut os, OUTPUT_ON).exit, Exit::Refused);
        assert_eq!(values(&mut os), before);
        assert_eq!(os.settings_record, None);
    }
    // Another reason keeps the effect out: the switches go back at once.
    let mut os = silent_output();
    os.endpoints[0].effect_pack_active = crate::os::FxValue::Present(true);
    let before = values(&mut os);
    assert_eq!(run_output(&mut os, OUTPUT_ON).exit, Exit::Failed);
    assert_eq!(values(&mut os), before);
    assert_eq!(os.settings_record, None);
}

#[test]
fn an_outputs_run_cut_short_anywhere_loses_nothing() {
    for dies in [true, false] {
        for cut in 0.. {
            let mut os = silent_output();
            let before = values(&mut os);
            if dies {
                os.dead_after = Some(cut);
            } else {
                os.fail_mutation_at = Some(cut + 1);
            }
            run_output(&mut os, OUTPUT_ON);
            let finished = os.mutations <= cut;
            os.clear_faults();
            let what = format!("cut after {cut}, dies: {dies}");
            let report = engine::unhook(
                &mut os,
                &Deadline::starting_now(Duration::from_secs(60)),
                &Options::default(),
            );
            assert!(
                matches!(
                    report.exit,
                    Exit::Changed | Exit::Nothing | Exit::PendingRemoval
                ),
                "{what}: {:?}",
                report.lines
            );
            assert_eq!(values(&mut os), before, "{what}");
            assert_eq!(os.settings_record, None, "{what}");
            if finished {
                break;
            }
        }
    }
}

fn offers(os: &mut FakeOs) -> crate::offers::MicrophoneOffers {
    os.log.clear();
    let doc = engine::plan(os).expect("plan");
    assert!(os.only_read_only_calls(), "{:?}", os.log);
    let of_due = doc.microphone.setup.expect("the due microphone");
    let listed = doc
        .capture_endpoints
        .iter()
        .find(|ep| Some(&ep.guid) == doc.microphone.due.as_ref())
        .expect("its endpoint");
    assert_eq!(listed.setup, of_due);
    of_due
}

/// Every button `plan` offers works, and every one it does not offer is refused: compared with
/// what `repair` does on the same system.
#[test]
fn plan_offers_exactly_what_repair_carries_out() {
    let mut systems: Vec<(String, FakeOs)> = Vec::new();
    for (name, system) in [
        ("tidy", tidy as fn() -> FakeOs),
        ("plain", plain),
        ("realtek", realtek),
        ("singles", singles),
        ("oldest only", oldest_only),
        ("switched off", switched_off),
    ] {
        systems.push((name.to_owned(), system()));
        let mut off = system();
        off.put_setting(
            Flow::Capture,
            MIC,
            SettingKey::EnhancementsOffFx,
            Some(RawValue::dword(1)),
        );
        systems.push((format!("{name}, enhancements off"), off));
        let mut unloadable = system();
        unloadable.machine_clsids.clear();
        systems.push((format!("{name}, classes gone"), unloadable));
        let mut unplugged = system();
        unplugged.capture_endpoints[0].present = false;
        unplugged.capture_endpoints[0].devnode_working = false;
        systems.push((format!("{name}, unplugged"), unplugged));
        let mut unreadable = system();
        unreadable.settings_record_unreadable = true;
        systems.push((format!("{name}, unreadable record"), unreadable));
        for request in [BESIDE, INSTEAD, RAW] {
            let mut done = system();
            run(&mut done, request);
            systems.push((format!("{name} after {request:?}"), done));
        }
    }
    for (name, mut os) in systems {
        let offer = offers(&mut os);
        let needed = Request {
            enhancements: offer.enhancements.off,
            ..PLAIN
        };
        let settled = Request {
            vendor: (offer.vendor_effects.present && offer.vendor_effects.mode.is_none())
                .then_some(VendorMode::Instead),
            ..needed
        };
        let works = |request: Request| {
            let mut os = os.clone();
            run(&mut os, request).exit != Exit::Failed
                && capture_endpoint_listed(&os.capture_endpoints[0])
        };
        if offer.vendor_effects.present {
            assert_eq!(
                offer.vendor_effects.beside,
                works(Request {
                    vendor: Some(VendorMode::Beside),
                    raw: offer.raw.on.then_some(false),
                    ..needed
                }),
                "{name}: beside"
            );
            assert_eq!(
                offer.vendor_effects.instead,
                works(Request {
                    vendor: Some(VendorMode::Instead),
                    ..needed
                }),
                "{name}: instead"
            );
        } else {
            assert!(!offer.vendor_effects.beside && !offer.vendor_effects.instead);
            assert_eq!(offer.vendor_effects.mode, None, "{name}");
        }
        assert_eq!(
            offer.raw.available,
            works(Request {
                raw: Some(true),
                ..settled
            }),
            "{name}: raw"
        );
        assert_eq!(offer.raw.available, offer.raw.reason.is_none(), "{name}");
        assert_eq!(
            offer.exclusive.available,
            works(Request {
                exclusive_blocked: Some(true),
                ..settled
            }),
            "{name}: exclusive"
        );
        if offer.enhancements.off {
            assert_eq!(
                offer.enhancements.can_turn_on,
                works(settled),
                "{name}: enhancements"
            );
        } else {
            assert!(!offer.enhancements.can_turn_on, "{name}");
        }
    }
}

/// The maker's program adds an effect without a mode list of its own after an ordinary
/// registration: the modes there are CrossFX's, which only the journal knows.
#[test]
fn plan_does_not_take_our_own_modes_for_the_makers() {
    let mut os = system(&[], &[]);
    assert_eq!(run(&mut os, PLAIN).exit, Exit::Changed);
    assert_eq!(os.settings_record, None);
    assert_eq!(
        strings(&mut os, SettingKey::ModeEffectModes),
        [MODE_DEFAULT]
    );
    os.capture_endpoints[0]
        .clsid_lists
        .insert(6, crate::os::FxValue::Present(vec![V1.to_owned()]));
    let offer = offers(&mut os);
    assert!(offer.vendor_effects.present && !offer.vendor_effects.beside);
    assert_eq!(run(&mut os.clone(), BESIDE).exit, Exit::Failed);
    assert!(offer.vendor_effects.instead);
    assert_eq!(run(&mut os, INSTEAD).exit, Exit::Changed);

    // An effect of another place needs no modes, so there is nothing to doubt.
    let mut os = system(&[], &[]);
    run(&mut os, PLAIN);
    os.capture_endpoints[0]
        .clsid_lists
        .insert(7, crate::os::FxValue::Present(vec![V1.to_owned()]));
    assert!(offers(&mut os).vendor_effects.beside);
    assert_eq!(run(&mut os, BESIDE).exit, Exit::Changed);
}

#[test]
fn plan_says_what_was_chosen() {
    // The maker's effects are named also while CrossFX's runs instead of them.
    let mut os = realtek();
    let offer = offers(&mut os);
    assert_eq!(
        (offer.vendor_effects.present, offer.vendor_effects.mode),
        (true, None)
    );
    assert_eq!(offer.exclusive.allowed, Some(true));
    for (request, mode) in [(BESIDE, "beside"), (INSTEAD, "instead")] {
        assert_eq!(run(&mut os, request).exit, Exit::Changed);
        let offer = offers(&mut os);
        assert!(offer.vendor_effects.present);
        assert_eq!(offer.vendor_effects.mode, Some(mode));
        let doc = engine::plan(&mut os).expect("plan");
        assert!(doc.microphone.eligible && doc.microphone.listed, "{mode}");
        assert_eq!(doc.settings_record, "present");
    }
    assert_eq!(offers(&mut realtek()).raw.reason, None);
    let mut beside = realtek();
    run(&mut beside, BESIDE);
    assert_eq!(offers(&mut beside).raw.reason, Some("raw_beside_vendor"));

    let mut os = switched_off();
    let offer = offers(&mut os);
    assert!(offer.enhancements.off && offer.enhancements.can_turn_on);
    run(
        &mut os,
        Request {
            raw: Some(true),
            enhancements: true,
            exclusive_blocked: Some(true),
            ..PLAIN
        },
    );
    let offer = offers(&mut os);
    assert!(offer.raw.on);
    assert!(!offer.enhancements.off && offer.enhancements.changed_by_crossfx);
    assert_eq!(offer.exclusive.allowed, Some(false));
    assert!(offer.exclusive.blocked_by_crossfx);
    let doc = engine::plan(&mut os).expect("plan");
    assert_eq!(
        doc.microphone.planned_modes,
        Some(vec![MODE_DEFAULT.to_owned(), MODE_RAW.to_owned()])
    );

    // A record that cannot be used is said, and the choices that need it are not offered.
    let mut os = realtek();
    run(&mut os, BESIDE);
    os.settings_record_unreadable = true;
    let doc = engine::plan(&mut os).expect("plan");
    assert_eq!(doc.settings_record, "unreadable");
    assert_eq!(doc.microphone.reason, Some("settings_unreadable"));
    assert!(doc.microphone.listed);

    let json = serde_json::to_value(engine::plan(&mut realtek()).expect("plan")).expect("json");
    assert_eq!(
        json["microphone"]["setup"],
        serde_json::json!({
            "connected": true,
            "vendor_effects": {"present": true, "mode": null, "beside": true, "instead": true},
            "raw": {"on": false, "available": true, "reason": null},
            "enhancements": {"off": false, "can_turn_on": false, "changed_by_crossfx": false},
            "exclusive": {"allowed": true, "blocked_by_crossfx": false, "available": true},
            "previous_port": null
        })
    );
    assert_eq!(json["output_due"], OUTPUT);
}

#[test]
fn plan_offers_an_outputs_switches_as_repair_changes_them() {
    let output = |os: &mut FakeOs| engine::plan(os).expect("plan").endpoints[0].setup.clone();
    let mut os = silent_output();
    let before = output(&mut os);
    assert!(before.enhancements.off && before.enhancements.can_turn_on);
    assert_eq!(before.exclusive.allowed, Some(true));
    assert!(before.exclusive.available);
    run_output(&mut os, OUTPUT_ON);
    let after = output(&mut os);
    assert!(!after.enhancements.off && after.enhancements.changed_by_crossfx);
    assert_eq!(after.exclusive.allowed, Some(false));
    assert!(after.exclusive.blocked_by_crossfx);
    for change in [
        |os: &mut FakeOs| os.endpoints[0].enumerator = "ROOT".to_owned(),
        |os: &mut FakeOs| os.endpoints[0].effect_pack_active = crate::os::FxValue::Present(true),
        |os: &mut FakeOs| os.settings_record_unreadable = true,
    ] {
        let mut os = silent_output();
        change(&mut os);
        let offer = output(&mut os);
        assert!(!offer.enhancements.can_turn_on && !offer.exclusive.available);
        assert_ne!(run_output(&mut os, OUTPUT_ON).exit, Exit::Changed);
    }
}

/// The app reads this very JSON (`crossfx_core::apo_offers`): the names of its fields are a
/// contract between two programs that an update can replace one at a time.
#[test]
fn the_app_reads_the_plan_as_it_is_written() {
    use crossfx_core::apo_offers::{EffectPlan, Side};
    use crossfx_core::apo_vendor::VendorMode;

    let read = |os: &mut FakeOs| -> (engine::PlanDocument, EffectPlan) {
        let document = engine::plan(os).expect("a plan");
        let json = serde_json::to_string_pretty(&document).expect("JSON");
        let plan = serde_json::from_str(&json).expect("the app's reading of it");
        (document, plan)
    };
    let mut os = realtek();
    let (document, plan) = read(&mut os);
    assert_eq!(plan.version, document.version);
    assert_eq!(plan.settings_record, "absent");
    assert_eq!(plan.microphones.len(), document.capture_endpoints.len());
    assert_eq!(plan.outputs.len(), document.endpoints.len());
    let guid = document
        .capture_endpoints
        .iter()
        .find(|endpoint| {
            endpoint
                .reason
                .is_some_and(|reason| reason == "vendor_effects")
        })
        .expect("the maker's microphone")
        .guid
        .clone();
    let microphone = plan.device(Side::Microphone, &guid).expect("it");
    assert!(microphone.has_vendor_effects());
    assert!(!microphone.eligible && !microphone.listed);
    let vendor = microphone.offers.vendor_effects.as_ref().expect("offer");
    assert!(vendor.beside && vendor.instead && vendor.mode.is_none());
    assert!(microphone.offers.raw.is_some());

    assert_eq!(run(&mut os, BESIDE).exit, Exit::Changed);
    let (_, plan) = read(&mut os);
    assert_eq!(plan.settings_record, "present");
    let microphone = plan.device(Side::Microphone, &guid).expect("it");
    assert!(microphone.listed);
    assert_eq!(
        microphone
            .offers
            .vendor_effects
            .as_ref()
            .and_then(|v| v.chosen()),
        Some(VendorMode::Beside)
    );
}
