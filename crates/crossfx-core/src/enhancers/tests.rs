use super::*;

const REAL: &str = "{0.0.0.00000000}.{real}";
const VIRTUAL: &str = "{0.0.0.00000000}.{virtual}";
const MIC: &str = "{0.0.1.00000000}.{mic}";
const CABLE: &str = "{0.0.1.00000000}.{cable}";
const ON: Processing = Processing {
    power: true,
    noise_reduction: true,
};
const SONIC: Option<Spatial> = Some(Spatial::On(Some("Windows Sonic for Headphones")));

fn output(id: &str, label: &str, spatial: Option<Spatial>, kinds: &[i32]) -> OutputFacts {
    OutputFacts {
        id: id.to_owned(),
        label: label.to_owned(),
        spatial,
        kinds: Some(kinds.iter().copied().map(Kind::of).collect()),
        ..OutputFacts::default()
    }
}

fn microphone(id: &str, label: &str, voice_clarity: Option<VoiceClarity>) -> MicrophoneFacts {
    MicrophoneFacts {
        id: id.to_owned(),
        label: label.to_owned(),
        voice_clarity,
        program: None,
    }
}

/// The owner's PC as it was read on 2026-12-07: spatial sound off at both devices, the Realtek
/// speakers' own effects running, Voice Clarity on at the microphone and CrossFX taking it RAW.
fn this_pc() -> DeviceEffects {
    DeviceEffects {
        answers: 0,
        facts: Some(EffectFacts {
            outputs: vec![
                output(REAL, "Speakers", Some(Spatial::Off), &[7, 9, 15]),
                output(VIRTUAL, "FxSound Speakers", Some(Spatial::Off), &[0]),
            ],
            microphones: vec![
                microphone(MIC, "Microphone", Some(VoiceClarity::Enabled)),
                microphone(CABLE, "CABLE Output", None),
            ],
        }),
        lanes: EffectLanes {
            output_runs: true,
            real: Some(REAL.to_owned()),
            virtual_output: Some(VIRTUAL.to_owned()),
            virtual_channels: Some(2),
            input_runs: true,
            microphone: Some(MIC.to_owned()),
            raw: Some(true),
            cable: Some(CABLE.to_owned()),
        },
    }
}

fn with_spatial(real: Option<Spatial>, virtual_device: Option<Spatial>) -> DeviceEffects {
    let mut effects = this_pc();
    let outputs = &mut effects.facts.as_mut().expect("facts").outputs;
    outputs[0].spatial = real;
    outputs[0].kinds = Some(Vec::new());
    outputs[1].spatial = virtual_device;
    effects
}

fn ids(found: &[Finding]) -> Vec<FindingId> {
    found.iter().map(|finding| finding.id).collect()
}

#[test]
fn zeros_are_off_only_where_spatial_sound_is_supported() {
    let zeros = "{00000000-0000-0000-0000-000000000000}";
    assert_eq!(Spatial::of(true, zeros), Some(Spatial::Off));
    assert_eq!(Spatial::of(true, ""), Some(Spatial::Off));
    assert_eq!(Spatial::of(false, zeros), None, "a device not found");
    assert_eq!(Spatial::of(false, ""), None);
    assert_eq!(
        Spatial::of(true, "{b53d940c-b846-4831-9f76-d102b9b725a0}"),
        SONIC
    );
    let unknown = Spatial::of(true, "{12345678-0000-0000-0000-000000000000}");
    assert_eq!(unknown, Some(Spatial::On(None)));
    assert_eq!(unknown.map(Spatial::key), Some("unknown_format"));
}

#[test]
fn this_pc_has_one_remark_and_no_notice() {
    let effects = this_pc();
    let found = findings(&effects, ON);
    assert_eq!(ids(&found), [FindingId::DeviceEffects]);
    assert!(!found[0].id.is_notice());
    let real = effects.facts.as_ref().and_then(|facts| facts.output(REAL));
    assert_eq!(
        real.map(OutputFacts::shown_kinds),
        Some(vec![ShownKind::VolumeLevelling, ShownKind::VirtualSurround]),
        "speaker protection is never shown"
    );
}

#[test]
fn spatial_sound_at_both_devices_is_the_notice_and_at_the_wrong_one_a_remark() {
    for (place, off, other) in [
        (SpatialPlace::Real, VIRTUAL, (Some(Spatial::Off), SONIC)),
        (SpatialPlace::Virtual, REAL, (SONIC, Some(Spatial::Off))),
    ] {
        // On at both, a format nobody knows included.
        for real in [SONIC, Some(Spatial::On(None))] {
            let found = findings_at(place, &with_spatial(real, SONIC), ON);
            assert_eq!(ids(&found), [FindingId::SpatialTwice], "{place:?}");
            assert_eq!(found[0].label, "Speakers", "kept under the real device");
            assert_eq!(found[0].change, off, "{place:?}");
        }
        // On only where it belongs, and nowhere.
        let only_there = with_spatial(other.1, other.0);
        assert!(findings_at(place, &only_there, ON).is_empty(), "{place:?}");
        // On only where it does not.
        let found = findings_at(place, &with_spatial(other.0, other.1), ON);
        assert_eq!(ids(&found), [FindingId::SpatialOtherPlace], "{place:?}");
        assert_eq!(found[0].change, off);
        // One side unknown: nothing is said.
        for (real, virtual_device) in [(None, SONIC), (SONIC, None), (None, None)] {
            let effects = with_spatial(real, virtual_device);
            assert!(findings_at(place, &effects, ON).is_empty(), "{place:?}");
        }
    }
}

#[test]
fn nothing_is_found_with_the_power_off_the_lanes_held_or_nothing_read() {
    let mut effects = with_spatial(SONIC, SONIC);
    effects.lanes.raw = Some(false);
    assert_eq!(
        ids(&findings(&effects, ON)),
        [FindingId::SpatialTwice, FindingId::VoiceTwice]
    );
    let off = Processing { power: false, ..ON };
    assert!(findings(&effects, off).is_empty());
    // Standing aside for the original FxSound: the devices named, the lanes held.
    let mut held = effects.clone();
    (held.lanes.output_runs, held.lanes.input_runs) = (false, false);
    assert!(findings(&held, ON).is_empty());
    effects.facts = None;
    assert!(findings(&effects, ON).is_empty());
}

#[test]
fn an_active_format_hides_the_virtual_kinds_it_is() {
    let headphones = |spatial| output(REAL, "Headphones", spatial, &[9, 10, 0, 15]);
    assert!(headphones(SONIC).shown_kinds().is_empty());
    assert_eq!(
        headphones(Some(Spatial::Off)).shown_kinds(),
        [ShownKind::VirtualSurround]
    );
    let mut effects = this_pc();
    effects.facts.as_mut().expect("facts").outputs[0] = headphones(SONIC);
    assert!(findings(&effects, ON).is_empty());
}

#[test]
fn the_voice_is_cleaned_twice_only_in_crossfx_s_own_path() {
    let voice = |raw, noise_reduction, cable| {
        let mut effects = with_spatial(Some(Spatial::Off), Some(Spatial::Off));
        effects.lanes.raw = raw;
        effects.facts.as_mut().expect("facts").microphones[1].voice_clarity = cable;
        let found = findings(
            &effects,
            Processing {
                power: true,
                noise_reduction,
            },
        );
        ids(&found)
    };
    assert!(voice(Some(true), true, None).is_empty(), "RAW");
    assert!(voice(None, true, None).is_empty(), "unknown");
    assert!(voice(Some(false), false, None).is_empty(), "Flat");
    assert_eq!(voice(Some(false), true, None), [FindingId::VoiceTwice]);
    let on = Some(VoiceClarity::Enabled);
    assert_eq!(voice(Some(true), true, on), [FindingId::VoiceCable]);
    assert!(voice(Some(true), false, on).is_empty());
    assert!(!FindingId::VoiceCable.is_notice());
}

#[test]
fn a_finding_is_asked_once_for_a_label_whatever_the_endpoint_s_id() {
    let mut notices = Vec::new();
    let found = findings(&with_spatial(SONIC, SONIC), ON).remove(0);
    assert!(!found.asked(&notices));
    assert!(found.ask(&mut notices));
    assert_eq!(notices, ["spatial_twice:Speakers"]);
    let again = Finding {
        device: "another id".to_owned(),
        ..found
    };
    assert!(again.asked(&notices));
    // Shown is not kept, and kept is shown.
    assert!(!again.kept(&notices));
    notices.clear();
    assert!(again.keep(&mut notices));
    assert!(!again.keep(&mut notices));
    assert!(again.asked(&notices) && again.kept(&notices));
    assert_eq!(
        notices,
        ["spatial_twice:Speakers", "spatial_twice_kept:Speakers"]
    );
    let headphones = Finding {
        label: "Headphones".to_owned(),
        ..again
    };
    assert!(!headphones.asked(&notices));
}

#[test]
fn the_roles_are_the_lanes_devices() {
    let lanes = this_pc().lanes;
    for (id, role) in [
        (REAL, "real"),
        (VIRTUAL, "virtual"),
        (MIC, "chosen"),
        (CABLE, "cable"),
        ("elsewhere", "other"),
    ] {
        assert_eq!(lanes.role(id), role);
    }
    assert_eq!(EffectLanes::default().role(REAL), "other");
}
