//! The sound mode in the controller (S3): `--status`'s `audio_mode` and `apo`, the text lines,
//! `--watch`'s `audio_mode` event and `--audio-mode` (T-A11's 1.1.0 rows), and the notices N7,
//! E3 and A9 (T-A6's A9 rows at the controller, D34).

#[cfg(windows)]
use crossfx_audio::APO_ORIGINAL_FXSOUND_RUNNING;
#[cfg(windows)]
use crossfx_core::DeviceDirection;
use crossfx_core::apo::ApoMicrophoneSnapshot;
use crossfx_core::apo::{MIC_ON_CABLE, MicApo};
use crossfx_core::audio_mode::{
    ApoFacts, CrossfxDriverFacts, DriverState, Edition, InputFacts, InputPath, InputReason,
    InputResolution, ModeFacts, Resolution, SelectedMicrophone, UpgradeNotice,
    input_capture_system_supported, resolve, resolve_input,
};
use crossfx_core::messages::{AudioToUi, UiToAudio};
use crossfx_core::{AudioInputMode, AudioMode, PLATFORM};
#[cfg(windows)]
use crossfx_ui::modes::APO_CALLS_NOTICE;
use serde_json::Value;

use super::NO_AUDIO_MODES;
use crate::App;
use crate::audio_link::{AudioLink, FakeEngine};
use crate::cli::Command;
use crate::commands::run;
#[cfg(windows)]
use crate::events::AppEvent;

/// A headless controller whose settings file is a 1.0 one (no A9 record yet) unless `record`.
fn app(record: Option<UpgradeNotice>) -> App {
    let mut app = App::headless_for_tests();
    app.settings.audio_mode_notice = record;
    // The window is up: A9 is raised at once (a hidden start keeps it for the window, pb3).
    app.set_window_shown(true);
    app
}

/// The APO's facts on a host that can set it up and has not yet.
fn apo_not_set_up() -> ApoFacts {
    ApoFacts {
        shipped: true,
        windows_11: true,
        installed: true,
        eligible_endpoints: 1,
        default_on: true,
        ..ApoFacts::default()
    }
}

/// A cable and nothing else.
fn cable() -> ModeFacts {
    ModeFacts {
        apo: apo_not_set_up(),
        cable: true,
        ..ModeFacts::default()
    }
}

/// The driver CrossFX's setup installed, working, beside a cable.
fn crossfx_driver_and_cable() -> ModeFacts {
    ModeFacts {
        apo: apo_not_set_up(),
        cable: true,
        crossfx_driver: CrossfxDriverFacts {
            devnode: Some(DriverState::Working),
            edition: Edition::Setup,
            bundled: true,
            recorded: true,
            ..CrossfxDriverFacts::default()
        },
        ..ModeFacts::default()
    }
}

fn resolved(mode: &AudioMode, facts: ModeFacts) -> Resolution {
    resolve(mode, &facts)
}

fn tell(app: &mut App, resolution: Resolution) {
    app.receive(AudioToUi::AudioMode(resolution));
}

fn base_input_facts() -> InputFacts {
    InputFacts {
        windows_11: true,
        installed: true,
        mic_apo: MicApo::Default,
        input_enabled: true,
        selected: SelectedMicrophone::Eligible { registered: true },
        ..InputFacts::default()
    }
}

fn tell_input(app: &mut App, chosen: &AudioInputMode, facts: InputFacts) -> InputResolution {
    let resolution = resolve_input(chosen, &facts);
    app.receive(AudioToUi::AudioInput(resolution.clone()));
    resolution
}

fn input_facts_from(
    facts: &ModeFacts,
    selected: SelectedMicrophone,
    output_apo: bool,
) -> InputFacts {
    InputFacts {
        windows_11: facts.apo.windows_11,
        arm64: facts.apo.arm64,
        installed: facts.apo.installed,
        smart_app_control: facts.apo.smart_app_control,
        outside_console: facts.apo.outside_console,
        mic_apo: MicApo::Default,
        input_enabled: true,
        selected,
        output_apo,
        ..InputFacts::default()
    }
}

fn status(app: &mut App) -> Value {
    let outcome = run(app, &[Command::Status { json: true }]);
    assert!(!outcome.failed, "{}", outcome.stderr);
    serde_json::from_str(&outcome.stdout).expect("--status --json is JSON")
}

fn status_text(app: &mut App) -> String {
    run(app, &[Command::Status { json: false }]).stdout
}

#[cfg(windows)]
fn notices(events: &[AppEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            AppEvent::Notice { message } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_status_carries_the_sound_mode_on_windows_and_null_on_linux() {
    // Rev 4 R4-D42: `audio_mode` whole, `apo` the full status object in a build that ships it
    // (`{ "shipped": false }` only otherwise).
    let mut a = app(Some(UpgradeNotice::Checked));
    let json = status(&mut a);
    assert!(
        json["audio_mode"].is_null(),
        "before the engine said: {json}"
    );
    if PLATFORM.audio_modes {
        if crossfx_core::apo::APO_SHIPPED {
            assert_eq!(json["apo"]["shipped"], true);
            assert_eq!(json["apo"]["state"], "not_set_up");
            assert_eq!(json["apo"]["registered"], false);
            assert_eq!(json["apo"]["render_slot"], "efx");
            assert_eq!(json["apo"]["default_on"], true);
            assert!(json["apo"]["heartbeat"].is_null());
            assert_eq!(json["apo"]["fresh"], false);
        } else {
            assert_eq!(json["apo"], serde_json::json!({ "shipped": false }));
        }
    } else {
        assert!(json["apo"].is_null());
    }

    tell(&mut a, resolved(&AudioMode::Auto, cable()));
    let json = status(&mut a);
    if !PLATFORM.audio_modes {
        assert!(json["audio_mode"].is_null() && json["apo"].is_null());
        return;
    }
    let mode = &json["audio_mode"];
    assert_eq!(mode["chosen"], "auto");
    assert_eq!(mode["effective"], "cable");
    assert!(mode["reason"].is_null());
    assert!(mode["waiting"].is_null());
    let ids: Vec<&str> = mode["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|entry| entry["id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, ["apo", "cable", "fxsound-crossfx", "fxsound-other"]);
    assert_eq!(
        mode["entries"][0],
        serde_json::json!({ "id": "apo", "available": false, "reason": "not_set_up" })
    );
    assert_eq!(
        mode["entries"][1],
        serde_json::json!({ "id": "cable", "available": true, "reason": null })
    );
    assert_eq!(mode["entries"][2]["reason"], "zip_edition");
    assert_eq!(mode["entries"][3]["reason"], "no_driver");
    if crossfx_core::apo::APO_SHIPPED {
        assert_eq!(json["apo"]["shipped"], true);
        assert_eq!(json["apo"]["state"], "not_set_up");
        assert_eq!(json["apo"]["registered"], false);
        assert_eq!(json["apo"]["removed_by_user"], false);
        assert_eq!(json["apo"]["registered_by"], serde_json::Value::Null);
        assert_eq!(json["apo"]["pending_removal"], false);
        assert!(json["apo"]["heartbeat"].is_null());
        assert_eq!(json["apo"]["fresh"], false);
        let object = json["apo"].as_object().expect("object");
        assert_eq!(object.len(), 11);
        for key in [
            "default_on",
            "fresh",
            "heartbeat",
            "microphone",
            "pending_removal",
            "registered",
            "registered_by",
            "removed_by_user",
            "render_slot",
            "shipped",
            "state",
        ] {
            assert!(object.contains_key(key), "{key} missing");
        }
    } else {
        assert_eq!(json["apo"], serde_json::json!({ "shipped": false }));
    }
    assert_eq!(json["schema"], 1, "additive under schema 1");
}

#[cfg(windows)]
#[test]
fn an_explicit_apo_runs_as_auto_without_it_and_says_why() {
    let mut a = app(Some(UpgradeNotice::Checked));
    tell(&mut a, resolved(&AudioMode::Apo, cable()));
    let json = status(&mut a);
    assert_eq!(json["audio_mode"]["chosen"], "apo");
    assert_eq!(json["audio_mode"]["effective"], "cable");
    assert_eq!(json["audio_mode"]["reason"], "not_set_up");
    let text = status_text(&mut a);
    assert!(
        text.contains("\naudio_mode: cable (apo), unavailable: not_set_up\n"),
        "{text}"
    );
    assert!(text.contains("\napo: not_set_up\n"), "{text}");
    // N7, the reason as a sentence of its own.
    assert_eq!(
        notices(&a.drain_events()),
        ["“APO” is unavailable, so CrossFX uses “Virtual cable”. Not set up yet."]
    );
}

#[test]
fn the_text_status_says_the_mode_and_the_apo_on_windows_only() {
    let mut a = app(Some(UpgradeNotice::Checked));
    let text = status_text(&mut a);
    if PLATFORM.audio_modes {
        assert!(text.contains("\naudio_mode: unknown (auto)\n"), "{text}");
        assert!(
            text.contains("\napo: not_set_up\n") || text.contains("\napo: not_in_this_version\n"),
            "{text}"
        );
    } else {
        assert!(
            !text.contains("audio_mode:") && !text.contains("apo:"),
            "{text}"
        );
    }
    tell(
        &mut a,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    let text = status_text(&mut a);
    if PLATFORM.audio_modes {
        assert!(
            text.contains("\naudio_mode: fxsound-crossfx (auto)\n"),
            "{text}"
        );
    }
    // Every line is still `key: value`, the `windows_parity` line followed by the mode's.
    for line in text.lines() {
        assert!(line.contains(": "), "{line:?}");
    }
}

#[cfg(windows)]
#[test]
fn the_mode_waits_while_the_original_fxsound_holds_the_device() {
    let mut a = app(Some(UpgradeNotice::Checked));
    // The stand-aside is remembered only while there is an engine (`refresh_speed`).
    a.engine = Some(AudioLink::Fake(FakeEngine::new()));
    let other = ModeFacts {
        other_driver: Some(DriverState::Working),
        ..ModeFacts::default()
    };
    tell(&mut a, resolved(&AudioMode::Auto, other));
    a.drain_events();
    a.receive(AudioToUi::Warning {
        direction: Some(DeviceDirection::Output),
        message: crossfx_core::i18n::tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING),
    });
    assert_eq!(status(&mut a)["audio_mode"]["waiting"], "original_fxsound");
    assert!(
        status_text(&mut a)
            .contains("\naudio_mode: fxsound-other (auto), waiting: original_fxsound\n")
    );
    // Said on the stream when it starts waiting, and again when the lane processes.
    let events = a.drain_events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            AppEvent::AudioMode(status) if status.waiting == Some("original_fxsound")
        )),
        "{events:?}"
    );
    a.receive(AudioToUi::Status {
        direction: DeviceDirection::Output,
        status: crossfx_core::AudioStatus {
            processing: true,
            ..crossfx_core::AudioStatus::default()
        },
    });
    assert!(status(&mut a)["audio_mode"]["waiting"].is_null());
    assert!(
        a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::AudioMode(status) if status.waiting.is_none()))
    );
    // The engine was put in by hand, so the lanes' states are unsaid here; the mode is not.
    let unsaid = a.published.unsaid(&a);
    assert!(
        !unsaid
            .iter()
            .any(|event| matches!(event, AppEvent::AudioMode(_))),
        "{unsaid:?}"
    );
}

#[cfg(windows)]
#[test]
fn watch_says_the_mode_once_per_change() {
    let mut a = app(Some(UpgradeNotice::Checked));
    tell(&mut a, resolved(&AudioMode::Auto, cable()));
    let events: Vec<AppEvent> = a
        .drain_events()
        .into_iter()
        .filter(|event| matches!(event, AppEvent::AudioMode(_)))
        .collect();
    assert_eq!(events.len(), 1, "{events:?}");
    let event = &events[0];
    assert_eq!(event.name(), "audio_mode");
    let plain = event.to_plain();
    assert!(
        plain.starts_with("audio_mode chosen=auto effective=cable reason= waiting= entries="),
        "{plain}"
    );
    let json: Value = serde_json::from_str(&event.to_json(7)).expect("JSON");
    assert_eq!(json["event"], "audio_mode");
    assert_eq!(json["effective"], "cable");
    assert_eq!(json["entries"][0]["reason"], "not_set_up");

    // The same resolution again says nothing; another one says it.
    tell(&mut a, resolved(&AudioMode::Auto, cable()));
    assert!(
        !a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::AudioMode(_)))
    );
    tell(
        &mut a,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    assert!(a.drain_events().iter().any(
        |event| matches!(event, AppEvent::AudioMode(s) if s.effective == Some("fxsound-crossfx"))
    ));
    assert!(a.published.unsaid(&a).is_empty());
    // The `apo` event name is reserved: nothing says it in 1.1.0.
}

#[test]
fn audio_mode_saves_the_choice_and_notes_the_apo_and_linux() {
    let mut a = app(Some(UpgradeNotice::Checked));
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    tell(&mut a, resolved(&AudioMode::Auto, cable()));
    let outcome = run(&mut a, &[Command::AudioMode(AudioMode::Apo)]);
    assert!(
        !outcome.failed,
        "a note, never a failure: {}",
        outcome.stderr
    );
    assert_eq!(a.settings().audio_mode, AudioMode::Apo, "saved");
    if PLATFORM.audio_modes {
        assert_eq!(outcome.stderr, super::APO_NEEDS_SETUP_NOTE);
        let outcome = run(&mut a, &[Command::AudioMode(AudioMode::FxsoundOther)]);
        assert!(!outcome.failed && outcome.stderr.is_empty(), "{outcome:?}");
        assert_eq!(a.settings().audio_mode, AudioMode::FxsoundOther);
        let outcome = run(&mut a, &[Command::AudioMode(AudioMode::Auto)]);
        assert!(!outcome.failed && outcome.stderr.is_empty());
        assert_eq!(a.settings().audio_mode, AudioMode::Auto);
    } else {
        assert_eq!(outcome.stderr, NO_AUDIO_MODES);
    }
    // Every choice goes to the engine, which resolves it (Linux's ignores it).
    let sent: Vec<AudioMode> = engine
        .take_sent()
        .into_iter()
        .filter_map(|message| match message {
            UiToAudio::SetAudioMode(mode) => Some(mode),
            _ => None,
        })
        .collect();
    assert_eq!(sent.first(), Some(&AudioMode::Apo), "{sent:?}");
}

#[cfg(windows)]
#[test]
fn the_apo_note_is_deterministic_and_points_to_the_settings_page() {
    let a = app(Some(UpgradeNotice::Checked));
    assert_eq!(
        a.audio_mode_note(&AudioMode::Apo).as_deref(),
        Some(super::APO_NEEDS_SETUP_NOTE)
    );
    assert!(
        super::APO_NEEDS_SETUP_NOTE.contains("Settings > Experimental")
            && !super::APO_NEEDS_SETUP_NOTE.contains("in development")
    );
    let mut a = app(Some(UpgradeNotice::Checked));
    tell(&mut a, resolved(&AudioMode::Auto, ModeFacts::default()));
    assert_eq!(
        a.audio_mode_note(&AudioMode::Apo).as_deref(),
        Some(super::APO_NEEDS_SETUP_NOTE)
    );
    assert_eq!(a.audio_mode_note(&AudioMode::Cable), None);
}

#[cfg(windows)]
#[test]
fn n7_is_raised_once_per_unavailable_choice() {
    let mut a = app(Some(UpgradeNotice::Checked));
    let not_ticked = ModeFacts {
        cable: true,
        crossfx_driver: CrossfxDriverFacts {
            edition: Edition::Setup,
            bundled: true,
            ..CrossfxDriverFacts::default()
        },
        ..ModeFacts::default()
    };
    tell(&mut a, resolved(&AudioMode::FxsoundCrossfx, not_ticked));
    assert_eq!(
        notices(&a.drain_events()),
        [
            "“FxSound driver (installed by CrossFX)” is unavailable, so CrossFX uses “Virtual \
          cable”. Not installed: tick it in CrossFX's setup."
        ]
    );
    // Another entry's reason moving is no news for N7.
    let mut moved = not_ticked;
    moved.microphone_cables = 2;
    tell(&mut a, resolved(&AudioMode::FxsoundCrossfx, moved));
    let n = notices(&a.drain_events());
    assert!(n.is_empty(), "{n:?}");
    // A choice that runs says nothing; the same unavailable one again is news.
    tell(&mut a, resolved(&AudioMode::Cable, moved));
    tell(&mut a, resolved(&AudioMode::FxsoundCrossfx, moved));
    assert_eq!(notices(&a.drain_events()).len(), 1);
    // `auto`, and nothing at all to run, are never N7.
    tell(&mut a, resolved(&AudioMode::Auto, moved));
    tell(
        &mut a,
        resolved(&AudioMode::FxsoundCrossfx, ModeFacts::default()),
    );
    assert!(notices(&a.drain_events()).is_empty());
}

#[cfg(windows)]
#[test]
fn a9_is_shown_once_to_a_1_0_cable_user_whom_the_setups_driver_moved() {
    // T-A6's A9 rows at the controller (D34).
    let mut a = app(None);
    tell(
        &mut a,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    assert_eq!(
        notices(&a.drain_events()),
        [
            "CrossFX 1.1 now uses “FxSound driver (installed by CrossFX)” instead of “Virtual \
          cable”. To go back, choose it in Settings > Experimental > Audio output."
        ]
    );
    assert_eq!(a.settings().audio_mode_notice, Some(UpgradeNotice::Shown));
    // Once: later resolutions of the run, and a later run with the record, say nothing.
    tell(&mut a, resolved(&AudioMode::Auto, cable()));
    tell(
        &mut a,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    // No A9 again. The driver's going in between is a loss, which N4 tells on Windows (W7; the
    // driver design §4.9: `cable()` has no record, so the ordinary text).
    let expected: Vec<String> = if PLATFORM.audio_modes {
        vec![crossfx_ui::modes::DriverNotice::NotInstalled.text(Edition::Setup)]
    } else {
        Vec::new()
    };
    assert_eq!(notices(&a.drain_events()), expected);
    let mut later = app(Some(UpgradeNotice::Shown));
    tell(
        &mut later,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    assert!(notices(&later.drain_events()).is_empty());
    // A file 1.1 created never sees it.
    let mut new = app(Some(UpgradeNotice::Checked));
    tell(
        &mut new,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    assert!(notices(&new.drain_events()).is_empty());
}

#[cfg(windows)]
#[test]
fn a9_is_not_shown_where_1_0_would_have_run_the_same() {
    // Without a cable (1.0 ran nothing), with another program's driver beside entry 3 (1.0 ran
    // that), or with entry 4 effective: recorded as checked, no notice.
    let no_cable = ModeFacts {
        cable: false,
        ..crossfx_driver_and_cable()
    };
    let beside_another = ModeFacts {
        other_driver: Some(DriverState::Working),
        ..crossfx_driver_and_cable()
    };
    let entry_four = ModeFacts {
        cable: true,
        other_driver: Some(DriverState::Working),
        ..ModeFacts::default()
    };
    for facts in [no_cable, beside_another, entry_four, cable()] {
        let mut a = app(None);
        tell(&mut a, resolved(&AudioMode::Auto, facts));
        assert!(notices(&a.drain_events()).is_empty(), "{facts:?}");
        assert_eq!(
            a.settings().audio_mode_notice,
            Some(UpgradeNotice::Checked),
            "{facts:?}"
        );
    }
}

#[cfg(windows)]
#[test]
fn a_start_waiting_for_the_drivers_restart_decides_nothing_and_the_next_one_shows_a9() {
    // The 1.0 cable user's upgrade installed the driver with exit 30; the start before the
    // restart runs on the cable and writes no key; the first start after it shows A9.
    let pending = ModeFacts {
        cable: true,
        crossfx_driver: CrossfxDriverFacts {
            devnode: Some(DriverState::NoEndpoint),
            edition: Edition::Setup,
            bundled: true,
            recorded: true,
            restart_pending: true,
            ..CrossfxDriverFacts::default()
        },
        ..ModeFacts::default()
    };
    let mut before = app(None);
    tell(&mut before, resolved(&AudioMode::Auto, pending));
    assert!(notices(&before.drain_events()).is_empty());
    assert_eq!(before.settings().audio_mode_notice, None, "no key written");
    // Outside the console session nothing is decided either.
    let mut elsewhere = app(None);
    let outside = ModeFacts {
        outside_console: true,
        ..crossfx_driver_and_cable()
    };
    tell(&mut elsewhere, resolved(&AudioMode::Auto, outside));
    assert_eq!(elsewhere.settings().audio_mode_notice, None);

    let mut after = app(None);
    tell(
        &mut after,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    assert_eq!(notices(&after.drain_events()).len(), 1);
    assert_eq!(
        after.settings().audio_mode_notice,
        Some(UpgradeNotice::Shown)
    );
}

#[cfg(windows)]
#[test]
fn a9_at_a_hidden_start_waits_for_the_window_and_is_recorded_only_once_seen() {
    // pb3: CrossFX autostarts hidden; A9 lived four seconds unseen and was recorded as shown.
    let mut hidden = App::headless_for_tests();
    tell(
        &mut hidden,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    assert!(
        notices(&hidden.drain_events()).is_empty(),
        "kept for the window"
    );
    assert_eq!(hidden.settings().audio_mode_notice, None, "not seen yet");
    hidden.set_window_shown(true);
    assert_eq!(notices(&hidden.drain_events()).len(), 1);
    assert_eq!(
        hidden.settings().audio_mode_notice,
        Some(UpgradeNotice::Shown)
    );
    // A run that never shows it records nothing: the next start decides again.
    let mut never = App::headless_for_tests();
    tell(
        &mut never,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    assert_eq!(never.settings().audio_mode_notice, None);
}

#[cfg(windows)]
#[test]
fn e3_offers_the_driver_where_crossfxs_setup_can_install_it_and_vb_cable_elsewhere() {
    use crossfx_audio::AudioError;
    use crossfx_ui::state::NoticeLink;
    let no_mode = |edition: Edition, bundled: bool| ModeFacts {
        crossfx_driver: CrossfxDriverFacts {
            edition,
            bundled,
            ..CrossfxDriverFacts::default()
        },
        ..ModeFacts::default()
    };
    let error = || AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: AudioError::NoVirtualDevice.to_string(),
    };
    for (edition, link) in [
        (Edition::Setup, NoticeLink::CrossfxSetup),
        (Edition::Msi, NoticeLink::CrossfxReleases),
    ] {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.read_cable_missing = || true;
        tell(&mut a, resolved(&AudioMode::Auto, no_mode(edition, true)));
        a.receive(error());
        assert_eq!(
            a.state.notification.as_deref(),
            Some("No playback device: add the FxSound driver"),
            "{edition:?}"
        );
        assert_eq!(a.state.notice_link, Some(link), "{edition:?}");
    }
    // The .zip, an installer without the driver, and before the engine said: 1.0's text and
    // VB-CABLE's link, unchanged.
    for facts in [
        Some(no_mode(Edition::Zip, true)),
        Some(no_mode(Edition::Setup, false)),
        None,
    ] {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.read_cable_missing = || true;
        if let Some(facts) = facts {
            tell(&mut a, resolved(&AudioMode::Auto, facts));
        }
        a.receive(error());
        assert_eq!(
            a.state.notification.as_deref(),
            Some("No virtual playback device: install VB-CABLE"),
            "{facts:?}"
        );
        assert_eq!(a.state.notice_link, Some(NoticeLink::VbCable));
    }
}

/// The owner, 2026-12-27: a set-up of the APO restarted the audio service, and the window told them
/// to install VB-CABLE.
#[cfg(windows)]
#[test]
fn an_apo_that_only_waits_for_the_audio_service_sends_nobody_to_a_cable() {
    let apo = |change: fn(&mut ApoFacts)| {
        let mut facts = ApoFacts {
            registration_present: true,
            ..apo_not_set_up()
        };
        change(&mut facts);
        resolved(
            &AudioMode::Apo,
            ModeFacts {
                apo: facts,
                ..ModeFacts::default()
            },
        )
    };
    use crate::app::modes::NO_MODE_WAIT;
    use std::time::Instant;
    let running = apo(|facts| facts.registered = true);
    assert_eq!(running.effective, Some(Entry::Apo));
    let error = || AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::NoVirtualDevice.to_string(),
    };
    let gone = |resolution: &Resolution| {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.read_cable_missing = || true;
        tell(&mut a, resolution.clone());
        a.drain_events();
        a.receive(error());
        assert_eq!(a.state.notification, None);
        assert!(a.next_deadline().is_some(), "looked at again");
        a
    };
    let later = |a: &mut App| a.poll_audio_at(Instant::now() + NO_MODE_WAIT * 2);
    // Another notice may follow the APO's coming back; none of a cable.
    let no_cable = |a: &mut App| {
        let said = notices(&a.drain_events());
        !said.iter().any(|said| said.contains("VB-CABLE"))
    };
    // The service went with every device, and is back.
    let nothing_there = apo(|facts| facts.eligible_endpoints = 0);
    let mut a = gone(&nothing_there);
    tell(&mut a, running.clone());
    later(&mut a);
    assert!(no_cable(&mut a));
    // Not back while the helper runs: its end is told of, not a cable.
    let mut a = gone(&nothing_there);
    a.apo_busy = true;
    later(&mut a);
    assert!(no_cable(&mut a));
    // Not back at all.
    a.apo_busy = false;
    a.poll_audio_at(Instant::now() + NO_MODE_WAIT * 4);
    assert_eq!(
        a.state.notification.as_deref(),
        Some("No virtual playback device: install VB-CABLE")
    );
    // A restart is what it waits for, said until the restart.
    let mut a = gone(&apo(|facts| facts.restart_pending = true));
    later(&mut a);
    assert_eq!(
        a.state.notification.as_deref(),
        Some(crossfx_ui::modes::APO_REMEDY_RESTART_PENDING)
    );
    assert_eq!(a.state.notice_link, None);
    // Taken down once the APO is there. A10 would put its own words in its place: said already.
    a.apo_calls_notified = true;
    tell(&mut a, running.clone());
    assert_eq!(a.state.notification, None);
    // The effect is there and did not load, or is not set up: what brings it back, and no cable.
    let not_loaded = |facts: &mut ApoFacts| {
        facts.registered = true;
        facts.load_failed = true;
    };
    for (resolution, remedy) in [
        (apo(not_loaded), crossfx_ui::modes::APO_REMEDY_NOT_LOADED),
        (apo(|_| {}), crossfx_ui::modes::APO_REMEDY_NOT_SET_UP),
    ] {
        for chosen in [AudioMode::Auto, AudioMode::Apo] {
            let mut a = gone(&resolved(&chosen, resolution.facts));
            later(&mut a);
            assert_eq!(a.state.notification.as_deref(), Some(remedy), "{chosen}");
            assert_eq!(a.state.notice_link, None);
            a.apo_calls_notified = true;
            tell(&mut a, running.clone());
            assert_eq!(a.state.notification, None);
        }
        // Whoever chose a cable, or removed the APO, is told of the cable.
        let mut a = gone(&resolved(&AudioMode::Cable, resolution.facts));
        later(&mut a);
        assert!(!no_cable(&mut a), "{remedy}");
    }
    let mut a = gone(&apo(|facts| facts.removed_by_user = true));
    later(&mut a);
    assert!(!no_cable(&mut a));
    // The helper ends just before the wait does: the wait begins anew, for the engine has yet to
    // see what the run left.
    let mut a = gone(&nothing_there);
    let (tx, rx) = crossbeam_channel::bounded(1);
    a.apo_busy = true;
    a.apo_helper = Some(rx);
    let started = Instant::now();
    tx.send(crate::app::apo::ApoRunResult {
        run: crate::app::apo::ApoRun {
            microphone: None,
            command: crate::app::apo::ApoCommand::Repair,
            select_on_success: false,
            select_input_on_success: false,
            restore_engine_mode: false,
            input: false,
        },
        result: crate::app::apo::ApoHelperResult::Failed(1),
    })
    .unwrap();
    a.poll_audio_at(started + NO_MODE_WAIT * 3 / 4);
    assert!(!a.apo_busy());
    a.poll_audio_at(started + NO_MODE_WAIT * 3 / 2);
    assert!(no_cable(&mut a), "the end of the helper's run");
    a.poll_audio_at(started + NO_MODE_WAIT * 4);
    assert!(!no_cable(&mut a), "still nothing there");
    // The system slept through the wait.
    let mut a = gone(&nothing_there);
    a.system_sleeping(true);
    later(&mut a);
    assert!(no_cable(&mut a), "asleep");
    a.no_mode_due = Some(Instant::now());
    a.system_sleeping(false);
    a.poll_audio_at(Instant::now() + NO_MODE_WAIT / 2);
    assert!(no_cable(&mut a), "just awake");
    tell(&mut a, running);
    later(&mut a);
    assert!(no_cable(&mut a), "awake, and the APO is back");
}

#[test]
fn e3s_driver_variant_and_its_links_fit_the_lite_strip_in_every_language() {
    // The selector design §7.9: both of E3's variants fit the Lite window's one-line strip, the
    // cause, the remedy and the button, at no less than the smallest size the strip sets its line
    // in (1.0's variant is `the_cable_notices_and_their_link_fit_the_lite_strip_in_every_language`).
    use crossfx_core::i18n::{Catalogue, LANGUAGES};
    use crossfx_ui::modes::E3_DRIVER;
    use crossfx_ui::state::{CROSSFX_RELEASES_LINK, DOWNLOAD_SETUP_LINK};
    use crossfx_ui::views::lite::{NOTICE_LINK_GAP, notice_strip_font};
    let room = crossfx_ui::layout::lite::notification().width() - 1.0;
    let smallest = crossfx_ui::views::pro::caption_font(crossfx_ui::views::lite::NOTICE_FONT_PX)
        .size
        * crossfx_ui::dialogs::MIN_FIT_SCALE;
    let ctx = eframe::egui::Context::default();
    ctx.set_fonts(crossfx_ui::theme::font_definitions());
    let mut problems = Vec::new();
    ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
        for language in &LANGUAGES {
            let table = Catalogue::for_language(language);
            let line = table.get(E3_DRIVER).unwrap_or(E3_DRIVER).to_owned();
            for key in [DOWNLOAD_SETUP_LINK, CROSSFX_RELEASES_LINK] {
                let label = table.get(key).unwrap_or(key).to_owned();
                let font = notice_strip_font(ui.ctx(), &line, std::slice::from_ref(&label), room);
                let width = |text: &str| {
                    ui.painter()
                        .layout_no_wrap(
                            text.to_owned(),
                            font.clone(),
                            eframe::egui::Color32::PLACEHOLDER,
                        )
                        .size()
                        .x
                };
                let total = width(&line) + NOTICE_LINK_GAP + width(&label);
                if total > room || font.size < smallest - 0.01 {
                    problems.push(format!(
                        "{}: {line:?} and {label:?} are {total:.0} of {room} at {}",
                        language.code, font.size
                    ));
                }
            }
        }
    })
    .drop_without_applying_deltas();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_driver_notices_buttons_leave_the_lite_strip_most_of_its_room_in_every_language() {
    // N1–N3 and N8 carry "Try again", N10 carries "Step aside for <name>", N8 of a processor
    // "Process in CrossFX again" (1.1.5): a button beside a one-line text that the strip elides to
    // what the button leaves. The button itself is never elided as a whole, so in every language
    // "Try again" takes at most a third of the strip at the size the strip sets its line in (the
    // notice's whole text is the strip's tooltip), and "Process in CrossFX again" at most half.
    // N10's names the program, elided to STEP_ASIDE_NAME_CHARS (rev 2 §4.9; the owner's decision
    // of 2026-12-06), and takes at most half: the worst case is that many of the widest characters
    // a name can have, in the widest table.
    use crossfx_core::i18n::{Catalogue, LANGUAGES};
    use crossfx_ui::state::{
        PROCESS_AGAIN_LINK, STEP_ASIDE_FOR, STEP_ASIDE_LINK, STEP_ASIDE_NAME_CHARS, TRY_AGAIN_LINK,
        elide_program_name,
    };
    let worst_names: Vec<String> = ["W", "M", "Ш", "Щ", "中", "ש", "م"]
        .iter()
        .map(|c| elide_program_name(&c.repeat(STEP_ASIDE_NAME_CHARS + 5)))
        .collect();
    let mut widest = (0.0_f32, String::new());
    use crossfx_ui::views::lite::{NOTICE_FONT_PX, NOTICE_LINK_GAP};
    let room = crossfx_ui::layout::lite::notification().width() - 1.0;
    let font = crossfx_ui::views::pro::caption_font(NOTICE_FONT_PX);
    let ctx = eframe::egui::Context::default();
    ctx.set_fonts(crossfx_ui::theme::font_definitions());
    let mut problems = Vec::new();
    ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
        for language in &LANGUAGES {
            let table = Catalogue::for_language(language);
            let step_aside = table.get(STEP_ASIDE_FOR).unwrap_or(STEP_ASIDE_FOR);
            // A plain button takes at most a third of the strip; N10's with its elided name at most
            // half, leaving the notice's text the other half.
            let labels = [TRY_AGAIN_LINK, STEP_ASIDE_LINK]
                .iter()
                .map(|key| (table.get(key).unwrap_or(key).to_owned(), 3.0))
                .chain(std::iter::once((
                    table
                        .get(PROCESS_AGAIN_LINK)
                        .unwrap_or(PROCESS_AGAIN_LINK)
                        .to_owned(),
                    2.0,
                )))
                .chain(
                    worst_names
                        .iter()
                        .map(|name| (step_aside.replacen("%s", name, 1), 2.0)),
                );
            for (label, share) in labels {
                let width = ui
                    .painter()
                    .layout_no_wrap(
                        label.clone(),
                        font.clone(),
                        eframe::egui::Color32::PLACEHOLDER,
                    )
                    .size()
                    .x
                    + NOTICE_LINK_GAP;
                if width > widest.0 {
                    widest = (width, format!("{}: {label}", language.code));
                }
                if width > room / share {
                    problems.push(format!(
                        "{}: {label:?} takes {width:.0} of the strip's {room}",
                        language.code
                    ));
                }
            }
        }
    })
    .drop_without_applying_deltas();
    eprintln!(
        "the widest button: {:.0} of the strip's {room} ({})",
        widest.0, widest.1
    );
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

// ---- the selector pane in the controller (S2) ----------------------------------------------

use crossfx_core::audio_mode::Entry;
use crossfx_ui::dialogs::settings::SettingsAction;
#[cfg(windows)]
use crossfx_ui::modes::Halt;

#[test]
fn the_open_settings_pane_follows_the_engines_resolution_and_the_command_line() {
    let mut a = app(Some(UpgradeNotice::Checked));
    let mut state = a.settings_state();
    assert_eq!(state.modes.resolution, None, "before the engine says");
    assert_eq!(state.modes.halt, None);
    assert_eq!(state.settings.audio_mode, AudioMode::Auto);

    tell(
        &mut a,
        resolved(&AudioMode::Auto, crossfx_driver_and_cable()),
    );
    a.refresh_settings_state(&mut state);
    let resolution = state.modes.resolution.as_ref().expect("the resolution");
    assert_eq!(resolution.effective, Some(Entry::FxsoundCrossfx));
    assert_eq!(state.modes, a.modes_pane());

    // `--audio-mode` changes the choice under an open pane.
    let outcome = run(&mut a, &[Command::AudioMode(AudioMode::Cable)]);
    assert!(!outcome.failed, "{}", outcome.stderr);
    a.refresh_settings_state(&mut state);
    assert_eq!(state.settings.audio_mode, AudioMode::Cable);
}

#[test]
fn the_selectors_actions_save_the_choice_tell_the_engine_and_open_the_dialog() {
    let mut a = app(Some(UpgradeNotice::Checked));
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    let mut state = a.settings_state();
    a.handle_settings(&SettingsAction::SetAudioMode(AudioMode::Cable), &mut state);
    assert_eq!(a.settings().audio_mode, AudioMode::Cable, "saved");
    assert_eq!(
        state.settings.audio_mode,
        AudioMode::Cable,
        "the pane's copy"
    );
    assert!(
        engine
            .take_sent()
            .contains(&UiToAudio::SetAudioMode(AudioMode::Cable))
    );
    // "Choose automatically" gives the choice back, saved the same way.
    a.handle_settings(&SettingsAction::SetAudioMode(AudioMode::Auto), &mut state);
    assert_eq!(a.settings().audio_mode, AudioMode::Auto);
    assert!(
        engine
            .take_sent()
            .contains(&UiToAudio::SetAudioMode(AudioMode::Auto))
    );
    // The Details dialog is a state of the pane alone: nothing is saved or sent.
    a.handle_settings(&SettingsAction::ShowModeDetails(Entry::Apo), &mut state);
    assert_eq!(state.mode_details, Some(Entry::Apo));
    a.handle_settings(&SettingsAction::CloseModeDetails, &mut state);
    assert_eq!(state.mode_details, None);
    assert!(engine.take_sent().is_empty());
}

#[cfg(windows)]
#[test]
fn the_pane_says_what_stops_the_lane_in_the_trays_order() {
    let mut a = app(Some(UpgradeNotice::Checked));
    a.engine = Some(AudioLink::Fake(FakeEngine::new()));
    let other = ModeFacts {
        other_driver: Some(DriverState::Working),
        ..ModeFacts::default()
    };
    tell(&mut a, resolved(&AudioMode::Auto, other));
    assert_eq!(a.modes_halt(), None);
    assert_eq!(a.modes_pane().halt, None);

    // The original FxSound holds the device: the lane waits.
    a.receive(AudioToUi::Warning {
        direction: Some(DeviceDirection::Output),
        message: crossfx_core::i18n::tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING),
    });
    assert_eq!(a.modes_halt(), Some(Halt::WaitingForTheOriginal));

    // Another application's exclusive use comes before it, as in the tray's tooltip.
    a.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::VirtualDeviceInExclusiveUse.to_string(),
    });
    assert_eq!(a.modes_halt(), Some(Halt::ExclusiveUse));
    assert_eq!(a.modes_pane().halt, Some(Halt::ExclusiveUse));
    assert_eq!(
        a.tray_trouble().as_deref(),
        Some(crossfx_ui::modes::STOPPED_EXCLUSIVE),
        "the tooltip says the same"
    );

    // The lane processes again: nothing stands in the way.
    a.receive(AudioToUi::Status {
        direction: DeviceDirection::Output,
        status: crossfx_core::AudioStatus {
            processing: true,
            ..crossfx_core::AudioStatus::default()
        },
    });
    assert_eq!(a.modes_halt(), None);
}

#[cfg(windows)]
#[test]
fn another_users_crossfx_has_the_lane_in_the_pane_too() {
    let mut a = app(Some(UpgradeNotice::Checked));
    a.engine = Some(AudioLink::Fake(FakeEngine::new()));
    tell(&mut a, resolved(&AudioMode::Auto, cable()));
    a.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::SteppedAsideForAnotherSession.to_string(),
    });
    assert_eq!(a.modes_halt(), Some(Halt::OtherSession));
}

#[cfg(windows)]
fn hb_with(state: crossfx_core::apo::ApoAckState) -> crossfx_core::apo::ApoHeartbeat {
    crossfx_core::apo::ApoHeartbeat {
        pid: 42,
        lock_serial: 7,
        mode: 0,
        applied_generation: 10,
        applied_major: 1,
        applied_minor: 0,
        known_minor: 0,
        channel_mask: 3,
        state,
        sample_rate: 48_000,
        channels: 2,
        frames_total: 1000,
        processed_frames: 900,
        written_at: 123_456,
        budget_left_frames: 384_000,
    }
}

#[cfg(windows)]
fn registered_apo_facts() -> ModeFacts {
    let mut facts = cable();
    facts.apo.registered = true;
    facts
}

#[cfg(windows)]
#[test]
fn apo_status_carries_the_record_the_heartbeat_and_freshness() {
    let mut a = app(Some(UpgradeNotice::Checked));
    a.read_apo_record = || crate::app::apo::ApoRecordInfo {
        registered_by: Some("run-1".to_owned()),
        pending_removal: false,
    };
    tell(&mut a, resolved(&AudioMode::Auto, registered_apo_facts()));
    let json = status(&mut a);
    assert_eq!(json["apo"]["shipped"], true);
    assert_eq!(json["apo"]["registered"], true);
    assert_eq!(json["apo"]["state"], "usable");
    assert_eq!(json["apo"]["registered_by"], "run-1");
    assert_eq!(json["apo"]["pending_removal"], false);
    assert!(json["apo"]["heartbeat"].is_null());
    assert_eq!(json["apo"]["fresh"], false);

    // A snapshot without a heartbeat keeps heartbeat null and fresh false.
    a.receive(AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        fresh: false,
        processing: false,
        engaged: true,
        target: Some("Speakers".to_owned()),
        ..crossfx_core::apo::ApoStatusSnapshot::default()
    }));
    let json = status(&mut a);
    assert!(json["apo"]["heartbeat"].is_null());
    assert_eq!(json["apo"]["fresh"], false);

    // A fresh processing heartbeat: every field named 1:1, state as a string.
    let heartbeat = hb_with(crossfx_core::apo::ApoAckState::Processing);
    a.receive(AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        heartbeat: Some(heartbeat),
        fresh: true,
        processing: true,
        engaged: true,
        target: Some("Speakers".to_owned()),
        load_failed: false,
        applied_change_generation: 10,
    }));
    let json = status(&mut a);
    assert_eq!(json["apo"]["fresh"], true);
    let hb = &json["apo"]["heartbeat"];
    assert_eq!(hb["pid"], 42);
    assert_eq!(hb["lock_serial"], 7);
    assert_eq!(hb["mode"], 0);
    assert_eq!(hb["applied_generation"], 10);
    assert_eq!(hb["applied_major"], 1);
    assert_eq!(hb["applied_minor"], 0);
    assert_eq!(hb["state"], "processing");
    assert_eq!(hb["sample_rate"], 48_000);
    assert_eq!(hb["channels"], 2);
    assert_eq!(hb["frames_total"], 1000);
    assert_eq!(hb["processed_frames"], 900);
    assert_eq!(hb["written_at"], 123_456);
    assert_eq!(hb["budget_left_frames"], 384_000);
    for (state, word) in [
        (crossfx_core::apo::ApoAckState::PassThrough, "pass_through"),
        (crossfx_core::apo::ApoAckState::Disengaged, "disengaged"),
        (
            crossfx_core::apo::ApoAckState::UnsupportedFormat,
            "unsupported_format",
        ),
        (crossfx_core::apo::ApoAckState::OutOfMemory, "out_of_memory"),
        (
            crossfx_core::apo::ApoAckState::FxSoundEndpoint,
            "fxsound_endpoint",
        ),
    ] {
        assert_eq!(
            crate::commands::ApoHeartbeatStatus::of(&hb_with(state)).state,
            word
        );
    }
}

#[cfg(windows)]
#[test]
fn apo_watch_ignores_renewals_and_speaks_when_the_state_changes() {
    let mut a = app(Some(UpgradeNotice::Checked));
    tell(&mut a, resolved(&AudioMode::Auto, registered_apo_facts()));
    let _ = a.drain_events();
    let mut heartbeat = hb_with(crossfx_core::apo::ApoAckState::Processing);
    let snapshot = |heartbeat: crossfx_core::apo::ApoHeartbeat, processing: bool| {
        AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
            heartbeat: Some(heartbeat),
            fresh: true,
            processing,
            engaged: true,
            target: Some("Speakers".to_owned()),
            load_failed: false,
            applied_change_generation: 10,
        })
    };
    a.receive(snapshot(heartbeat, true));
    let events = a.drain_events();
    let apo: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, AppEvent::Apo(_)))
        .collect();
    assert_eq!(apo.len(), 1, "{events:?}");
    assert_eq!(apo[0].name(), "apo");
    let json: Value = serde_json::from_str(&apo[0].to_json(1)).expect("JSON");
    assert_eq!(json["event"], "apo");
    assert_eq!(json["shipped"], true);
    assert_eq!(json["heartbeat"]["state"], "processing");
    assert_eq!(json["fresh"], true);
    // A renewal: only the frames, generation, timestamp and exact budget move.
    heartbeat.frames_total += 960;
    heartbeat.processed_frames += 960;
    heartbeat.applied_generation += 1;
    heartbeat.written_at += 1;
    heartbeat.budget_left_frames -= 960;
    a.receive(snapshot(heartbeat, true));
    assert!(
        !a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_))),
        "a renewal is no event"
    );
    // The state changes: an event.
    heartbeat.state = crossfx_core::apo::ApoAckState::PassThrough;
    a.receive(snapshot(heartbeat, false));
    assert!(
        a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_)))
    );
    // The budget runs out: its class changes.
    heartbeat.budget_left_frames = 0;
    a.receive(snapshot(heartbeat, false));
    assert!(
        a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_)))
    );
    assert!(a.published.unsaid(&a).is_empty());
}

#[cfg(windows)]
#[test]
fn apo_watch_ignores_snapshot_only_fields_and_renewals_but_emits_applied_changes() {
    let mut a = app(Some(UpgradeNotice::Checked));
    tell(&mut a, resolved(&AudioMode::Auto, registered_apo_facts()));
    let _ = a.drain_events();
    let mut heartbeat = hb_with(crossfx_core::apo::ApoAckState::Processing);
    // Engaged-only and target-only snapshot changes do not move the JSON object: no event, and
    // no byte-identical duplicate.
    a.receive(AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        heartbeat: None,
        fresh: false,
        processing: false,
        engaged: false,
        target: None,
        load_failed: false,
        applied_change_generation: 0,
    }));
    let _ = a.drain_events();
    a.receive(AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        heartbeat: None,
        fresh: false,
        processing: false,
        engaged: true,
        target: Some("Speakers".to_owned()),
        load_failed: false,
        applied_change_generation: 0,
    }));
    assert!(
        !a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_))),
        "engaged-only/target-only change must not emit a duplicate apo event"
    );
    a.receive(AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        heartbeat: None,
        fresh: false,
        processing: false,
        engaged: true,
        target: Some("Headphones".to_owned()),
        load_failed: true,
        applied_change_generation: 0,
    }));
    assert!(
        !a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_))),
        "target/load_failed snapshot-only changes are not part of the JSON object"
    );
    // A real parameter/event apply: heartbeat.applied_generation and the snapshot's applied
    // change generation both move -> one event carrying the new applied_generation.
    a.receive(AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        heartbeat: Some(heartbeat),
        fresh: true,
        processing: true,
        engaged: true,
        target: Some("Speakers".to_owned()),
        load_failed: false,
        applied_change_generation: 10,
    }));
    let _ = a.drain_events();
    heartbeat.applied_generation = 11;
    a.receive(AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        heartbeat: Some(heartbeat),
        fresh: true,
        processing: true,
        engaged: true,
        target: Some("Speakers".to_owned()),
        load_failed: false,
        applied_change_generation: 11,
    }));
    let events = a.drain_events();
    let apo: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, AppEvent::Apo(_)))
        .collect();
    assert_eq!(apo.len(), 1, "{events:?}");
    let json: Value = serde_json::from_str(&apo[0].to_json(1)).expect("JSON");
    assert_eq!(json["heartbeat"]["applied_generation"], 11);
    assert!(
        json.get("applied_change_generation").is_none(),
        "the snapshot helper field stays out of the status JSON"
    );
    // A lease renewal (generation/timestamp/frames move, applied change stays) emits nothing.
    heartbeat.applied_generation = 12;
    heartbeat.written_at += 2_000_000;
    heartbeat.frames_total += 96_000;
    heartbeat.processed_frames += 96_000;
    a.receive(AudioToUi::ApoStatus(crossfx_core::apo::ApoStatusSnapshot {
        heartbeat: Some(heartbeat),
        fresh: true,
        processing: true,
        engaged: true,
        target: Some("Speakers".to_owned()),
        load_failed: false,
        applied_change_generation: 11,
    }));
    assert!(
        !a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_))),
        "a renewal-only generation must not emit an apo event"
    );
}

#[cfg(windows)]
static HELPER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(windows)]
static APO_RUNS: std::sync::Mutex<Vec<crate::app::apo::ApoHelperRequest>> =
    std::sync::Mutex::new(Vec::new());
#[cfg(windows)]
static APO_NEXT_RESULT: std::sync::Mutex<Option<crate::app::apo::ApoHelperResult>> =
    std::sync::Mutex::new(None);

#[cfg(windows)]
fn recording_runner(
    request: crate::app::apo::ApoHelperRequest,
) -> crate::app::apo::ApoHelperResult {
    APO_RUNS.lock().expect("lock").push(request);
    APO_NEXT_RESULT
        .lock()
        .expect("lock")
        .take()
        .unwrap_or(crate::app::apo::ApoHelperResult::Changed)
}

#[cfg(windows)]
fn wait_for_helper(a: &mut App) {
    for _ in 0..400 {
        a.poll_audio();
        if !a.apo_busy() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the helper thread did not finish");
}

#[cfg(windows)]
#[test]
fn set_up_clears_the_record_refreshes_and_saves_the_apo_choice_on_success() {
    let _guard = HELPER_TEST_LOCK.lock().expect("lock");
    APO_RUNS.lock().expect("lock").clear();
    *APO_NEXT_RESULT.lock().expect("lock") = Some(crate::app::apo::ApoHelperResult::Changed);
    let mut a = app(Some(UpgradeNotice::Checked));
    a.run_apo_helper = recording_runner;
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    let mut state = a.settings_state();
    a.handle_settings(
        &crossfx_ui::dialogs::settings::SettingsAction::ApoSetUp,
        &mut state,
    );
    assert!(a.apo_busy());
    wait_for_helper(&mut a);
    assert!(!a.apo_busy());
    assert_eq!(
        a.settings().audio_mode,
        AudioMode::Apo,
        "saved after success"
    );
    let runs = APO_RUNS.lock().expect("lock").clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].command, crate::app::apo::ApoCommand::Register);
    assert!(runs[0].restart_audio);
    let args = runs[0].arguments();
    assert_eq!(args[0], "register");
    assert!(args.iter().any(|arg| arg.starts_with("--record-id=")));
    assert!(args.iter().any(|arg| arg == "--restart-audio"));
    assert!(!args.iter().any(|arg| arg.contains("--dll")));
    let sent = engine.take_sent();
    assert!(sent.contains(&UiToAudio::RefreshApo), "{sent:?}");
    assert!(
        sent.contains(&UiToAudio::SetAudioMode(AudioMode::Apo)),
        "{sent:?}"
    );
}

#[cfg(windows)]
#[test]
fn remove_disengages_engine_only_keeps_the_choice_and_reports_pending_removal() {
    let _guard = HELPER_TEST_LOCK.lock().expect("lock");
    APO_RUNS.lock().expect("lock").clear();
    *APO_NEXT_RESULT.lock().expect("lock") = Some(crate::app::apo::ApoHelperResult::Changed);
    let mut a = app(Some(UpgradeNotice::Checked));
    a.run_apo_helper = recording_runner;
    a.read_apo_record = || crate::app::apo::ApoRecordInfo {
        registered_by: None,
        pending_removal: true,
    };
    a.settings.audio_mode = AudioMode::Cable;
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    tell(&mut a, resolved(&AudioMode::Cable, cable()));
    let mut state = a.settings_state();
    a.handle_settings(
        &crossfx_ui::dialogs::settings::SettingsAction::ApoRemove,
        &mut state,
    );
    // The engine is told to disengage the APO without the saved choice changing.
    assert_eq!(a.settings().audio_mode, AudioMode::Cable);
    assert!(engine.take_sent().contains(&UiToAudio::DisengageApoOutput));
    wait_for_helper(&mut a);
    let runs = APO_RUNS.lock().expect("lock").clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].command, crate::app::apo::ApoCommand::Remove);
    assert_eq!(
        runs[0].arguments(),
        ["remove", "--restart-audio", "--render-only"],
        "the Audio output tab removes only the render registration"
    );
    let sent = engine.take_sent();
    assert!(sent.contains(&UiToAudio::RefreshApo), "{sent:?}");
    assert!(
        sent.contains(&UiToAudio::SetAudioMode(AudioMode::Cable)),
        "the saved choice is restored for the engine: {sent:?}"
    );
    assert_eq!(a.settings().audio_mode, AudioMode::Cable);
    assert!(
        notices(&a.drain_events())
            .iter()
            .any(|text| text.contains("will finish being removed")),
        "pending removal is told"
    );
}

#[cfg(windows)]
#[test]
fn a_cancelled_or_failed_helper_says_so_and_saves_nothing() {
    let _guard = HELPER_TEST_LOCK.lock().expect("lock");
    for (result, expected) in [
        (
            crate::app::apo::ApoHelperResult::Cancelled,
            "administrator prompt was cancelled",
        ),
        (
            crate::app::apo::ApoHelperResult::Refused,
            "could not be changed (code 10)",
        ),
        (
            crate::app::apo::ApoHelperResult::Failed(20),
            "could not be changed (code 20)",
        ),
        (
            crate::app::apo::ApoHelperResult::Timeout,
            "did not finish in time",
        ),
        (
            crate::app::apo::ApoHelperResult::Missing,
            "helper is missing",
        ),
    ] {
        APO_RUNS.lock().expect("lock").clear();
        *APO_NEXT_RESULT.lock().expect("lock") = Some(result.clone());
        let mut a = app(Some(UpgradeNotice::Checked));
        a.run_apo_helper = recording_runner;
        let mut state = a.settings_state();
        a.handle_settings(
            &crossfx_ui::dialogs::settings::SettingsAction::ApoSetUp,
            &mut state,
        );
        wait_for_helper(&mut a);
        assert_eq!(a.settings().audio_mode, AudioMode::Auto, "nothing saved");
        let texts = notices(&a.drain_events());
        assert!(
            texts.iter().any(|text| text.contains(expected)),
            "{result:?}: {texts:?}"
        );
    }
    assert_eq!(
        crate::app::apo::result_from_exit_code(0),
        crate::app::apo::ApoHelperResult::Changed
    );
    assert_eq!(
        crate::app::apo::result_from_exit_code(2),
        crate::app::apo::ApoHelperResult::Nothing
    );
    assert_eq!(
        crate::app::apo::result_from_exit_code(3),
        crate::app::apo::ApoHelperResult::PendingRemoval
    );
    assert!(crate::app::apo::ApoHelperResult::PendingRemoval.succeeded());
    assert_eq!(
        crate::app::apo::result_from_exit_code(1223),
        crate::app::apo::ApoHelperResult::Cancelled
    );
    assert_eq!(
        crate::app::apo::result_from_exit_code(10),
        crate::app::apo::ApoHelperResult::Refused
    );
}

#[test]
fn the_mode_record_follows_the_resolution_and_mirrors_the_saved_choice() {
    if !PLATFORM.audio_modes {
        return;
    }
    let mut a = app(Some(UpgradeNotice::Checked));
    a.set_audio_mode(AudioMode::Cable);
    assert!(
        a.mode_record.last().is_none(),
        "no effective=\"\" is written before the first resolution"
    );
    tell(&mut a, resolved(&AudioMode::Cable, cable()));
    let after_resolution = a.mode_record.last().expect("record").clone();
    assert_eq!(after_resolution.effective, "cable");
    assert_eq!(after_resolution.audio_mode, "cable");
    let at = after_resolution.effective_at;
    // Mirroring the choice keeps the effective change's time.
    a.set_audio_mode(AudioMode::Auto);
    let mirrored = a.mode_record.last().expect("record").clone();
    assert_eq!(mirrored.audio_mode, "auto");
    assert_eq!(mirrored.effective, "cable");
    assert_eq!(mirrored.effective_at, at);
    // The record survives the clean exit with the same effective entry.
    a.shutdown();
    let at_exit = a.mode_record.last().expect("record").clone();
    assert_eq!(at_exit.effective, "cable");
    assert_eq!(at_exit.audio_mode, "auto");
    assert_eq!(at_exit.effective_at, at);
}

#[test]
fn a_restarted_app_hydrated_from_the_stored_record_keeps_effective_at() {
    if !PLATFORM.audio_modes {
        return;
    }
    let mut a = app(Some(UpgradeNotice::Checked));
    a.mode_record = crate::app::mode_record::ModeRecordWriter::hydrated(
        false,
        Some(crate::app::mode_record::ModeRecordSnapshot {
            audio_mode: "auto".to_owned(),
            effective: "cable".to_owned(),
            effective_at: 111,
            mic_apo_due: String::new(),
        }),
    );
    a.set_audio_mode(AudioMode::Cable);
    assert_eq!(
        a.mode_record.last(),
        Some(&crate::app::mode_record::ModeRecordSnapshot {
            audio_mode: "cable".to_owned(),
            effective: "cable".to_owned(),
            effective_at: 111,
            mic_apo_due: String::new(),
        }),
        "a settings save before resolution mirrors only the choice"
    );
    tell(&mut a, resolved(&AudioMode::Cable, cable()));
    assert_eq!(
        a.mode_record.last().map(|record| record.effective_at),
        Some(111),
        "the same effective entry after a restart keeps its original time"
    );
}

#[cfg(windows)]
#[test]
fn the_apo_original_fxsound_warning_a1_is_recognized_and_not_wrapped_in_n6() {
    let mut a = app(Some(UpgradeNotice::Checked));
    a.engine = Some(AudioLink::Fake(FakeEngine::new()));
    let mut facts = cable();
    facts.apo.registered = true;
    facts.apo.registration_present = true;
    tell(&mut a, resolved(&AudioMode::Apo, facts));
    a.drain_events();
    let message = crossfx_core::i18n::tr(APO_ORIGINAL_FXSOUND_RUNNING);
    assert_ne!(
        message,
        crossfx_core::i18n::tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING)
    );
    a.receive(AudioToUi::Warning {
        direction: Some(DeviceDirection::Output),
        message: message.clone(),
    });
    assert!(
        a.original_fxsound_running(),
        "A1 sets the original-running flag"
    );
    assert_eq!(status(&mut a)["audio_mode"]["waiting"], "original_fxsound");
    let texts = notices(&a.drain_events());
    assert_eq!(texts, [message], "A1 is shown as it stands");
    assert!(
        !texts[0].contains("To keep the original FxSound from starting with Windows"),
        "A1 must not be wrapped in N6"
    );
    assert!(!a.settings.original_fxsound_toasted);
}

#[cfg(windows)]
#[test]
fn apo_calls_notice_a10_is_shown_once_per_run_only_when_apo_is_effective_and_input_is_off() {
    let mut a = app(Some(UpgradeNotice::Checked));
    a.settings.input_enabled = false;
    let mut facts = cable();
    facts.apo.registered = true;
    facts.apo.registration_present = true;
    a.drain_events();
    tell(&mut a, resolved(&AudioMode::Apo, facts));
    assert_eq!(status(&mut a)["audio_mode"]["effective"], "apo");
    let texts = notices(&a.drain_events());
    assert_eq!(
        texts
            .iter()
            .filter(|text| **text == crossfx_core::i18n::tr(APO_CALLS_NOTICE))
            .count(),
        1,
        "{texts:?}"
    );
    // A later resolution change with APO still effective does not repeat A10.
    tell(
        &mut a,
        resolved(
            &AudioMode::Apo,
            ModeFacts {
                apo: facts.apo,
                cable: false,
                ..ModeFacts::default()
            },
        ),
    );
    let texts = notices(&a.drain_events());
    assert!(
        !texts
            .iter()
            .any(|text| *text == crossfx_core::i18n::tr(APO_CALLS_NOTICE)),
        "A10 is shown once per run: {texts:?}"
    );
    // With the microphone processing on, or APO not effective, A10 does not appear.
    let mut b = app(Some(UpgradeNotice::Checked));
    b.settings.input_enabled = true;
    b.drain_events();
    let mut facts_b = cable();
    facts_b.apo.registered = true;
    facts_b.apo.registration_present = true;
    tell(&mut b, resolved(&AudioMode::Apo, facts_b));
    assert!(
        !notices(&b.drain_events())
            .iter()
            .any(|text| { *text == crossfx_core::i18n::tr(APO_CALLS_NOTICE) })
    );
    let mut c = app(Some(UpgradeNotice::Checked));
    c.settings.input_enabled = false;
    c.drain_events();
    tell(&mut c, resolved(&AudioMode::Auto, cable()));
    assert!(
        !notices(&c.drain_events())
            .iter()
            .any(|text| { *text == crossfx_core::i18n::tr(APO_CALLS_NOTICE) })
    );
}

#[test]
fn a_build_without_the_apo_serializes_only_shipped_false_and_says_not_in_this_version() {
    let status = crate::commands::ApoStatus {
        shipped: false,
        details: None,
    };
    assert_eq!(
        serde_json::to_value(&status).expect("JSON"),
        serde_json::json!({ "shipped": false })
    );
    assert_eq!(status.state(), "not_in_this_version");
    assert_eq!(status.event_fields(), vec![("shipped", Value::from(false))]);
    assert_eq!(
        status.watch_key(None),
        crate::commands::ApoWatchKey::NotShipped
    );
}

#[cfg(windows)]
#[test]
fn remove_while_busy_sends_nothing_and_a_lost_or_unspawned_helper_restores_the_engine() {
    // Busy: start_apo_remove returns before any DisengageApoOutput or helper run.
    let mut a = app(Some(UpgradeNotice::Checked));
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    a.settings.audio_mode = AudioMode::Cable;
    tell(&mut a, resolved(&AudioMode::Cable, cable()));
    let _ = engine.take_sent();
    a.apo_busy = true;
    a.start_apo_remove();
    assert!(
        engine.take_sent().is_empty(),
        "a busy click must not send DisengageApoOutput or refresh anything"
    );
    assert!(a.apo_busy());
    // Spawn failure: no DisengageApoOutput is sent, RefreshApo and the saved mode restore are.
    let mut a = app(Some(UpgradeNotice::Checked));
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    a.settings.audio_mode = AudioMode::Cable;
    tell(&mut a, resolved(&AudioMode::Cable, cable()));
    a.drain_events();
    a.apo_spawn = |_, _, _, _| None;
    a.start_apo_remove();
    assert!(!a.apo_busy());
    let sent = engine.take_sent();
    assert!(!sent.contains(&UiToAudio::DisengageApoOutput), "{sent:?}");
    assert!(sent.contains(&UiToAudio::RefreshApo), "{sent:?}");
    assert!(
        sent.contains(&UiToAudio::SetAudioMode(AudioMode::Cable)),
        "the saved mode is restored after a failed removal start: {sent:?}"
    );
    assert!(
        notices(&a.drain_events())
            .iter()
            .any(|text| text.contains("helper is missing"))
    );
    // A helper thread that dies without sending (Disconnected): RefreshApo and mode restore too.
    let mut a = app(Some(UpgradeNotice::Checked));
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    a.settings.audio_mode = AudioMode::Cable;
    tell(&mut a, resolved(&AudioMode::Cable, cable()));
    a.drain_events();
    let (tx, rx) = crossbeam_channel::bounded(1);
    drop(tx);
    a.apo_busy = true;
    a.apo_helper = Some(rx);
    a.apo_run = Some(crate::app::apo::ApoRun {
        microphone: None,
        command: crate::app::apo::ApoCommand::Remove,
        select_on_success: false,
        select_input_on_success: false,
        restore_engine_mode: true,
        input: false,
    });
    assert!(a.poll_apo_helper());
    assert!(!a.apo_busy());
    let sent = engine.take_sent();
    assert!(sent.contains(&UiToAudio::RefreshApo), "{sent:?}");
    assert!(
        sent.contains(&UiToAudio::SetAudioMode(AudioMode::Cable)),
        "{sent:?}"
    );
    assert!(
        notices(&a.drain_events())
            .iter()
            .any(|text| text.contains("could not be changed (code 1)"))
    );
}

fn capture_heartbeat(
    state: crossfx_core::apo::ApoAckState,
) -> crossfx_core::apo::ApoCaptureHeartbeat {
    let mut hb = crossfx_core::apo::ApoCaptureHeartbeat {
        pid: 4321,
        lock_serial: 1,
        mode: 0,
        applied_generation: 1,
        applied_major: 1,
        applied_minor: 0,
        state,
        sample_rate: 48_000,
        channels: 1,
        echo_cancel: true,
        cap_held: true,
        echo_verdict: crossfx_core::apo::EchoVerdict::Removed,
        ref_rate: 48_000,
        ref_channels: 1,
        ref_packets: 600,
        frames_total: 48_000,
        processed_frames: 24_000,
        written_at: 134_000_000_000_000_000,
        budget_left_frames: 4800,
        ..crossfx_core::apo::ApoCaptureHeartbeat::default()
    };
    hb.set_reference_id("{0.0.0.00000000}.{speakers}");
    hb
}

fn capture_snapshot(
    path: &str,
    state: &str,
    heartbeat: Option<crossfx_core::apo::ApoCaptureHeartbeat>,
) -> crossfx_core::apo::ApoMicrophoneSnapshot {
    crossfx_core::apo::ApoMicrophoneSnapshot {
        path: path.to_owned(),
        endpoint: Some("{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}".to_owned()),
        state: state.to_owned(),
        reference: Some("Speakers (Realtek(R) Audio)".to_owned()),
        echo: Some("removed".to_owned()),
        cap_held: Some(true),
        reference_packets: Some(600),
        raw_supported: Some(true),
        raw_processed: false,
        heartbeat,
        fresh: heartbeat.is_some(),
        engaged: path == "apo" && state == "engaged",
        processing: state == "engaged",
        load_failed: false,
        reason: None,
        pc_sound_in_mic_blocked: false,
        meters: crossfx_core::apo::CaptureMetersState::Listening,
        alignment: Some(crossfx_core::apo::CaptureAlignment {
            stamps_used: true,
            mic_age_us: 10_000,
            reference_age_us: -20_000,
            packets: 600,
            gap_frames: 1,
            late_frames: 2,
            dropped_frames: 3,
            jumps: 4,
            delay_ms: Some(12),
        }),
        microphones: Vec::new(),
    }
}

#[test]
fn the_pane_knows_whether_the_effect_is_given_raw_too() {
    let mut a = app(Some(UpgradeNotice::Checked));
    assert!(!a.modes_pane().raw_processed);
    for raw_processed in [true, false] {
        a.receive(AudioToUi::ApoMicrophone(Some(
            crossfx_core::apo::ApoMicrophoneSnapshot {
                raw_processed,
                ..capture_snapshot("apo", "engaged", None)
            },
        )));
        assert_eq!(a.modes_pane().raw_processed, raw_processed);
    }
}

#[test]
fn the_status_carries_apo_microphone_additively_and_prefers_the_capture_apo_notice() {
    if !PLATFORM.audio_modes {
        return;
    }
    let mut a = app(Some(UpgradeNotice::Checked));
    let hb = capture_heartbeat(crossfx_core::apo::ApoAckState::Processing);
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "apo",
        "engaged",
        Some(hb),
    ))));
    let json = status(&mut a);
    let mic = &json["apo"]["microphone"];
    assert_eq!(mic["path"], "apo");
    assert_eq!(
        mic["endpoint"],
        "{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}"
    );
    assert_eq!(mic["state"], "engaged");
    assert_eq!(mic["reference"], "Speakers (Realtek(R) Audio)");
    assert_eq!(mic["echo"], "removed");
    assert_eq!(mic["cap_held"], true);
    assert_eq!(mic["reference_packets"], 600);
    assert_eq!(mic["raw_supported"], true);
    assert_eq!(mic["fresh"], true);
    assert_eq!(mic["heartbeat"]["state"], "processing");
    assert_eq!(
        mic["heartbeat"]["reference_id"],
        "{0.0.0.00000000}.{speakers}"
    );
    assert_eq!(mic["heartbeat"]["echo_verdict"], "removed");
    assert_eq!(mic["heartbeat"]["cap_held"], true);
    assert_eq!(mic["heartbeat"]["reference_packets"], 600);
    assert_eq!(mic["heartbeat"]["frames_total"], 48_000);
    assert_eq!(mic["heartbeat"]["processed_frames"], 24_000);
    assert_eq!(mic["meters"], "listening");
    let keys: Vec<&String> = mic["alignment"]
        .as_object()
        .expect("object")
        .keys()
        .collect();
    assert_eq!(keys.len(), 9, "{keys:?}");
    assert_eq!(mic["alignment"]["stamps_used"], true);
    assert_eq!(mic["alignment"]["reference_age_us"], -20_000);
    assert_eq!(mic["alignment"]["jumps"], 4);
    assert_eq!(mic["alignment"]["delay_ms"], 12);
    assert_eq!(
        a.state.capture_meters,
        crossfx_core::apo::CaptureMetersState::Listening,
        "the window is told as well"
    );
    let text = status_text(&mut a);
    assert!(
        text.contains(
            "\nmicrophone: path=apo state=engaged echo=removed cap_held=true fresh=true\n"
        ),
        "{text}"
    );
    // With no snapshot yet the object is present (never null while the capture APO ships), but
    // no field beyond the path is exposed outside path "apo".
    let fresh_app = app(Some(UpgradeNotice::Checked));
    let mut fresh_app = fresh_app;
    let json = status(&mut fresh_app);
    assert_eq!(json["apo"]["microphone"]["path"], "none");
    assert!(json["apo"]["microphone"]["state"].is_null());
    assert!(json["apo"]["microphone"]["endpoint"].is_null());
    assert!(json["apo"]["microphone"]["raw_supported"].is_null());
    assert!(json["apo"]["microphone"]["fresh"] == false);

    // Cable and none hide every leaked internal field in the public object while the internal
    // snapshot keeps them for the UI and due policy.
    for (path, state) in [("cable", "disengaged"), ("none", "vendor_effects")] {
        let mut a = app(Some(UpgradeNotice::Checked));
        let hb = capture_heartbeat(crossfx_core::apo::ApoAckState::Processing);
        let mut snap = capture_snapshot(path, state, Some(hb));
        snap.endpoint = Some("{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}".to_owned());
        snap.raw_supported = Some(true);
        snap.reference = Some("Speakers".to_owned());
        snap.echo = Some("removed".to_owned());
        snap.fresh = true;
        a.receive(AudioToUi::ApoMicrophone(Some(snap.clone())));
        assert_eq!(a.apo_microphone_snapshot(), Some(&snap), "internal kept");
        let json = status(&mut a);
        let mic = &json["apo"]["microphone"];
        assert_eq!(mic["path"], path);
        assert!(mic["endpoint"].is_null(), "{mic}");
        assert!(mic["state"].is_null(), "{mic}");
        assert!(mic["reference"].is_null(), "{mic}");
        assert!(mic["echo"].is_null(), "{mic}");
        assert!(mic["cap_held"].is_null(), "{mic}");
        assert!(mic["reference_packets"].is_null(), "{mic}");
        assert!(mic["raw_supported"].is_null(), "{mic}");
        assert!(mic["heartbeat"].is_null(), "{mic}");
        assert_eq!(mic["fresh"], false, "{mic}");
        assert!(mic["meters"].is_null(), "{mic}");
        assert!(mic["alignment"].is_null(), "{mic}");
        assert_eq!(
            a.state.capture_meters,
            crossfx_core::apo::CaptureMetersState::Off
        );
    }
    // Build without the capture APO (`mic_apo = none`) has `apo.microphone: null`.
    assert!(
        crate::commands::apo_microphone_status(
            Some(&capture_snapshot("apo", "engaged", None)),
            false
        )
        .is_none()
    );
}

/// VB-1: the effect works for another program while nobody asks for its meters: before the first
/// ones, and while the helper has the microphone. The strip shows no value then, and the zeros
/// it has are none: it said that the noise reduction cannot run at this rate.
#[cfg(windows)]
#[test]
fn the_strip_takes_the_meters_nobody_asked_for_as_not_known() {
    use crossfx_core::apo::CaptureMetersState as Meters;
    let mut a = app(Some(UpgradeNotice::Checked));
    a.settings.input_enabled = true;
    a.state.denoise_on = true;
    a.state.denoise_level = crossfx_core::DenoiseLevel::Medium;
    a.receive(AudioToUi::Status {
        direction: DeviceDirection::Input,
        status: crossfx_core::AudioStatus {
            processing: true,
            sample_rate: 48_000,
            channels: 1,
            ..Default::default()
        },
    });
    let mut strip = |meters| {
        a.receive(AudioToUi::ApoMicrophone(Some(ApoMicrophoneSnapshot {
            meters,
            ..capture_snapshot("apo", "engaged", None)
        })));
        a.state.selected_input = Some(0);
        assert!(a.state.input_active, "the effect works");
        let told = status(&mut a)["apo"]["microphone"]["meters"].clone();
        let texts = crossfx_ui::views::pro::strip_slots(&a.state).map(|slot| slot.text);
        (a.state.capture_meters, texts, told)
    };
    let (_, waiting, _) = strip(Meters::Waiting);
    let (state, texts, told) = strip(Meters::Off);
    assert_eq!((state, texts), (Meters::Waiting, waiting));
    assert_eq!(told, "off", "the status keeps the engine's word");
    let (state, texts, _) = strip(Meters::Live);
    assert_eq!(state, Meters::Live);
    assert_ne!(texts, strip(Meters::Off).1, "live zeros are values");
}

#[cfg(windows)]
#[test]
fn capture_watch_ignores_renewals_and_frames_but_emits_state_echo_cap_reference_and_freshness() {
    if !PLATFORM.audio_modes {
        return;
    }
    let mut a = app(Some(UpgradeNotice::Checked));
    tell(&mut a, resolved(&AudioMode::Auto, cable()));
    let mut hb = capture_heartbeat(crossfx_core::apo::ApoAckState::Processing);
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "apo",
        "engaged",
        Some(hb),
    ))));
    let events = a.drain_events();
    let apo: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, AppEvent::Apo(_)))
        .collect();
    assert_eq!(apo.len(), 1, "{events:?}");
    let json: Value = serde_json::from_str(&apo[0].to_json(1)).expect("JSON");
    assert_eq!(json["microphone"]["path"], "apo");
    assert_eq!(json["microphone"]["state"], "engaged");
    // Renewal: frames, generation, timestamp, packet count and exact budget move.
    hb.frames_total += 960;
    hb.processed_frames += 960;
    hb.applied_generation += 1;
    hb.written_at += 1;
    hb.budget_left_frames -= 960;
    hb.ref_packets += 17;
    let mut renewed = capture_snapshot("apo", "engaged", Some(hb));
    renewed.reference_packets = Some(617);
    a.receive(AudioToUi::ApoMicrophone(Some(renewed)));
    assert!(
        !a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_))),
        "a renewal is no event"
    );
    // Echo verdict changes: an event.
    hb.echo_verdict = crossfx_core::apo::EchoVerdict::Heard;
    let mut changed = capture_snapshot("apo", "engaged", Some(hb));
    changed.echo = Some("heard".to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(changed)));
    assert!(
        a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_)))
    );
    // Cap released: an event.
    hb.cap_held = false;
    let mut changed = capture_snapshot("apo", "engaged", Some(hb));
    changed.cap_held = Some(false);
    a.receive(AudioToUi::ApoMicrophone(Some(changed)));
    assert!(
        a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_)))
    );
    // Reference changes: an event.
    hb.set_reference_id("{0.0.0.00000000}.{other}");
    let mut changed = capture_snapshot("apo", "engaged", Some(hb));
    changed.reference = Some("Headphones".to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(changed)));
    assert!(
        a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_)))
    );
    // Freshness change: an event.
    let mut stale = capture_snapshot("apo", "disengaged", None);
    stale.fresh = false;
    a.receive(AudioToUi::ApoMicrophone(Some(stale)));
    assert!(
        a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::Apo(_)))
    );
}

#[test]
fn the_due_capture_microphone_is_recorded_and_cleared_with_the_path() {
    if !PLATFORM.audio_modes {
        return;
    }
    let mut a = app(Some(UpgradeNotice::Checked));
    let facts = ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        },
        ..ModeFacts::default()
    };
    a.settings.audio_mode = AudioMode::Apo;
    a.settings.input_enabled = true;
    a.settings.power = true;
    tell(&mut a, resolved(&AudioMode::Apo, facts));
    let needs_setup = InputFacts {
        output_apo: true,
        selected: SelectedMicrophone::Eligible { registered: false },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, needs_setup);
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "none",
        "not_set_up",
        None,
    ))));
    assert_eq!(
        a.mic_apo_due(),
        Some("{11111111-1111-4111-8111-111111111111}".to_owned()),
        "auto with an APO output and an eligible unregistered mic: due as bare braced GUID"
    );
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some("{11111111-1111-4111-8111-111111111111}")
    );
    // The maker's effects are for the user to decide about: the record stays, even though the user
    // picked this microphone.
    a.users_microphone = capture_snapshot("", "", None).endpoint;
    let vendor = InputFacts {
        selected: SelectedMicrophone::Ineligible {
            reason: "vendor_effects",
        },
        ..needs_setup
    };
    tell_input(&mut a, &AudioInputMode::Auto, vendor);
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "none",
        "vendor_effects",
        None,
    ))));
    assert_eq!(a.mic_apo_due(), None);
    assert_eq!(
        a.mode_record.mic_apo_due(),
        "{11111111-1111-4111-8111-111111111111}"
    );
    // The microphone the user picked cannot have the effect at all (an effect pack): due cleared
    // and task woken.
    let pack = InputFacts {
        selected: SelectedMicrophone::Ineligible {
            reason: "effect_pack",
        },
        ..needs_setup
    };
    tell_input(&mut a, &AudioInputMode::Auto, pack);
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "none",
        "effect_pack",
        None,
    ))));
    assert_eq!(a.mic_apo_due(), Some(String::new()));
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some("")
    );
    // PC-sound-in-mic blocked path: not due.
    let pc_sound = InputFacts {
        pc_sound_in_mic: true,
        ..base_input_facts()
    };
    let pc_sound = InputFacts {
        output_apo: true,
        ..pc_sound
    };
    tell_input(&mut a, &AudioInputMode::Auto, pc_sound);
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "none",
        "pc_sound_in_mic",
        None,
    ))));
    assert_eq!(a.mic_apo_due(), Some(String::new()));
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some("")
    );
    // The path is due again with the unregistered eligible mic...
    tell_input(&mut a, &AudioInputMode::Auto, needs_setup);
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "none",
        "not_set_up",
        None,
    ))));
    assert_eq!(
        a.mic_apo_due(),
        Some("{11111111-1111-4111-8111-111111111111}".to_owned())
    );
    // ...and a free virtual cable takes auto's path, clearing the due microphone.
    let cable = InputFacts {
        cable_installed: true,
        cable_free: true,
        output_apo: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, cable);
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "cable",
        "disengaged",
        None,
    ))));
    assert_eq!(a.mic_apo_due(), Some(String::new()));
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some("")
    );
    // Microphone processing off: not due.
    a.settings.input_enabled = false;
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "apo", "engaged", None,
    ))));
    assert_eq!(a.mic_apo_due(), Some(String::new()));
    a.settings.input_enabled = true;
    // Without a capture snapshot or an input resolution the due is unknown: the stored record
    // is preserved and the removal task is not woken.
    let mut fresh = app(Some(UpgradeNotice::Checked));
    fresh.settings.audio_mode = AudioMode::Apo;
    fresh.settings.input_enabled = true;
    fresh.mode_record = crate::app::mode_record::ModeRecordWriter::hydrated(
        false,
        Some(crate::app::mode_record::ModeRecordSnapshot {
            audio_mode: "apo".to_owned(),
            effective: "apo".to_owned(),
            effective_at: 100,
            mic_apo_due: "{stored}".to_owned(),
        }),
    );
    tell(&mut fresh, resolved(&AudioMode::Apo, facts));
    assert_eq!(fresh.mic_apo_due(), None);
    fresh.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "apo", "engaged", None,
    ))));
    assert_eq!(fresh.mic_apo_due(), None, "no input resolution yet");
    assert_eq!(
        fresh
            .mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some("{stored}"),
        "unknown due preserves the stored registration"
    );
    let auto_apo = InputFacts {
        output_apo: true,
        ..base_input_facts()
    };
    tell_input(&mut fresh, &AudioInputMode::Auto, auto_apo);
    assert_eq!(
        fresh.mic_apo_due(),
        Some("{11111111-1111-4111-8111-111111111111}".to_owned())
    );
    assert!(fresh.capture_apo_supported());
    assert!(
        fresh.state.microphone_could_use_apo,
        "the main window's list says the same"
    );
    assert_eq!(
        crossfx_ui::dialogs::settings::microphone_needs_cable_notice(fresh.capture_apo_supported()),
        crossfx_ui::dialogs::settings::MICROPHONE_NEEDS_CABLE_APO
    );
}

#[test]
fn supported_capture_apo_cable_notice_has_no_vb_cable_link_and_ineligible_keeps_it() {
    if !PLATFORM.audio_modes {
        return;
    }
    let facts = ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        },
        ..ModeFacts::default()
    };
    let mut a = app(Some(UpgradeNotice::Checked));
    a.settings.audio_mode = AudioMode::Apo;
    a.settings.input_enabled = true;
    a.read_cable_missing = || true;
    tell(&mut a, resolved(&AudioMode::Apo, facts));
    let auto_apo = InputFacts {
        output_apo: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, auto_apo);
    a.receive(AudioToUi::ApoMicrophone(Some(
        crossfx_core::apo::ApoMicrophoneSnapshot {
            path: "apo".to_owned(),
            state: "engaged".to_owned(),
            ..crossfx_core::apo::ApoMicrophoneSnapshot::default()
        },
    )));
    assert!(a.capture_apo_supported());
    a.receive(AudioToUi::Error {
        direction: None,
        message: crossfx_audio::AudioError::NoVirtualInputDevice.to_string(),
    });
    assert_eq!(
        a.state.notification.as_deref(),
        Some(crossfx_ui::dialogs::settings::MICROPHONE_NEEDS_CABLE_APO)
    );
    assert_eq!(
        a.state.notice_link,
        Some(crossfx_ui::state::NoticeLink::AudioInput),
        "the notice points at Audio input"
    );

    a.receive(AudioToUi::ApoMicrophone(Some(
        crossfx_core::apo::ApoMicrophoneSnapshot {
            path: "none".to_owned(),
            state: "vendor_effects".to_owned(),
            reason: Some("vendor_effects".to_owned()),
            ..crossfx_core::apo::ApoMicrophoneSnapshot::default()
        },
    )));
    let vendor = InputFacts {
        selected: SelectedMicrophone::Ineligible {
            reason: "vendor_effects",
        },
        ..auto_apo
    };
    tell_input(&mut a, &AudioInputMode::Auto, vendor);
    assert!(!a.capture_apo_supported());
    a.receive(AudioToUi::Error {
        direction: None,
        message: crossfx_audio::AudioError::NoVirtualInputDevice.to_string(),
    });
    assert_eq!(
        a.state.notification.as_deref(),
        Some(crossfx_ui::state::MICROPHONE_NEEDS_CABLE)
    );
    assert_eq!(
        a.state.notice_link,
        Some(crossfx_ui::state::NoticeLink::VbCable),
        "an ineligible microphone keeps the VB-CABLE remedy and its link"
    );
}

#[test]
fn auto_input_without_a_cable_still_offers_audio_input_when_the_apo_can_be_selected() {
    if !PLATFORM.audio_modes {
        return;
    }
    let facts = ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: false,
            registration_present: false,
            default_on: true,
            ..ApoFacts::default()
        },
        crossfx_driver: CrossfxDriverFacts {
            devnode: Some(DriverState::Working),
            edition: Edition::Setup,
            bundled: true,
            recorded: true,
            ..CrossfxDriverFacts::default()
        },
        ..ModeFacts::default()
    };
    let mut a = app(Some(UpgradeNotice::Checked));
    a.settings.audio_mode = AudioMode::Auto;
    a.settings.audio_input_mode = AudioInputMode::Auto;
    a.settings.input_enabled = true;
    a.read_cable_missing = || true;
    tell(&mut a, resolved(&AudioMode::Auto, facts));
    assert_eq!(
        a.audio_mode.as_ref().and_then(|r| r.effective),
        Some(Entry::FxsoundCrossfx),
        "output is not APO"
    );
    let auto_no_cable = InputFacts {
        output_apo: false,
        selected: SelectedMicrophone::Eligible { registered: true },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, auto_no_cable);
    a.receive(AudioToUi::ApoMicrophone(Some(
        crossfx_core::apo::ApoMicrophoneSnapshot {
            path: "none".to_owned(),
            state: "no_cable".to_owned(),
            reason: Some("no_cable".to_owned()),
            endpoint: Some("{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}".to_owned()),
            ..crossfx_core::apo::ApoMicrophoneSnapshot::default()
        },
    )));
    assert_eq!(
        a.audio_input.as_ref().map(|r| r.path),
        Some(crossfx_core::audio_mode::InputPath::None(
            crossfx_core::audio_mode::InputReason::NoCable
        ))
    );
    assert!(
        a.capture_apo_supported(),
        "the APO entry is selectable on this microphone regardless of the resolved auto path"
    );
    a.receive(AudioToUi::Error {
        direction: None,
        message: crossfx_audio::AudioError::NoVirtualInputDevice.to_string(),
    });
    assert_eq!(
        a.state.notification.as_deref(),
        Some(crossfx_ui::dialogs::settings::MICROPHONE_NEEDS_CABLE_APO)
    );
    assert_eq!(
        a.state.notice_link,
        Some(crossfx_ui::state::NoticeLink::AudioInput),
        "the notice opens Experimental > Audio input"
    );
}

#[test]
fn capture_support_and_pickability_are_gated_on_system_facts_and_selected_eligibility() {
    if !PLATFORM.audio_modes {
        return;
    }
    let supported_facts =
        |windows_11: bool, arm64: bool, smart_app_control: bool, installed: bool| ModeFacts {
            apo: ApoFacts {
                shipped: true,
                windows_11,
                arm64,
                installed,
                smart_app_control,
                eligible_endpoints: 1,
                registered: true,
                registration_present: true,
                default_on: true,
                ..ApoFacts::default()
            },
            ..ModeFacts::default()
        };
    let with_snapshot = |facts: ModeFacts, snapshot: Option<ApoMicrophoneSnapshot>| {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.settings.audio_mode = AudioMode::Apo;
        a.settings.input_enabled = true;
        a.settings.audio_input_mode = AudioInputMode::Apo;
        tell(&mut a, resolved(&AudioMode::Apo, facts));
        let selected = match snapshot.as_ref() {
            Some(s) if s.state == "not_set_up" => {
                SelectedMicrophone::Eligible { registered: false }
            }
            Some(s) if s.state == "vendor_effects" => SelectedMicrophone::Ineligible {
                reason: "vendor_effects",
            },
            _ => SelectedMicrophone::Eligible { registered: true },
        };
        let input_facts = input_facts_from(&facts, selected, true);
        tell_input(&mut a, &AudioInputMode::Apo, input_facts);
        if let Some(snapshot) = snapshot {
            a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
        }
        a
    };
    // Eligible mic, APO effective: supported and pickable without a cable.
    let mut a = with_snapshot(
        supported_facts(true, false, false, true),
        Some(capture_snapshot("apo", "engaged", None)),
    );
    assert!(a.capture_apo_supported());
    assert!(a.capture_microphone_pickable());
    // Setup state not_set_up is an allowed eligible state.
    a = with_snapshot(
        supported_facts(true, false, false, true),
        Some(capture_snapshot("none", "not_set_up", None)),
    );
    assert!(a.capture_apo_supported());
    // Realtek vendor effects: no APO promise, but the explicit APO input still lets the mic be
    // picked (so another eligible microphone can be chosen).
    a = with_snapshot(
        supported_facts(true, false, false, true),
        Some(capture_snapshot("none", "vendor_effects", None)),
    );
    assert!(!a.capture_apo_supported());
    assert!(a.capture_microphone_pickable());
    // Win10, ARM64, SAC and portable copies: unsupported and not pickable without a cable.
    for facts in [
        supported_facts(false, false, false, true),
        supported_facts(true, true, false, true),
        supported_facts(true, false, true, true),
        supported_facts(true, false, false, false),
    ] {
        let a = with_snapshot(facts, Some(capture_snapshot("none", "not_set_up", None)));
        assert!(!a.capture_apo_supported());
        assert!(!a.capture_microphone_pickable());
    }
    // No resolution facts yet (startup race) or no snapshot: nothing promised.
    let mut no_res = app(Some(UpgradeNotice::Checked));
    no_res.settings.audio_mode = AudioMode::Apo;
    no_res.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "none",
        "not_set_up",
        None,
    ))));
    assert!(!no_res.capture_apo_supported());
    let no_snapshot = with_snapshot(supported_facts(true, false, false, true), None);
    assert!(!no_snapshot.capture_apo_supported());
    assert!(!no_snapshot.capture_microphone_pickable());
    // The system support predicate on the input facts matches the host gates.
    for (win11, arm64, sac, installed, expected) in [
        (true, false, false, true, true),
        (false, false, false, true, false),
        (true, true, false, true, false),
        (true, false, true, true, false),
        (true, false, false, false, false),
    ] {
        let facts = input_facts_from(
            &supported_facts(win11, arm64, sac, installed),
            SelectedMicrophone::Eligible { registered: true },
            true,
        );
        assert_eq!(input_capture_system_supported(&facts), expected);
    }
    // APO mode chosen while the render effect is not set up yet: the capture resolver reports
    // not_set_up for the eligible microphone (setup path works), never "apo".
    let mic_facts = crossfx_core::audio_mode::MicApoFacts {
        cable_installed: false,
        windows_11: true,
        arm64: false,
        installed: true,
        smart_app_control: false,
        apo_effective: false,
        apo_chosen: true,
        mic_apo: MicApo::Default,
        input_enabled: true,
        selected: SelectedMicrophone::Eligible { registered: false },
        pc_sound_in_mic: false,
    };
    assert_eq!(
        crossfx_core::audio_mode::resolve_mic_path(&mic_facts),
        crossfx_core::audio_mode::MicApoPath::None {
            reason: "not_set_up"
        }
    );
    let outside = crossfx_core::audio_mode::MicApoFacts {
        apo_chosen: false,
        apo_effective: false,
        ..mic_facts
    };
    assert_eq!(
        crossfx_core::audio_mode::resolve_mic_path(&outside),
        crossfx_core::audio_mode::MicApoPath::None {
            reason: "lane_mode"
        }
    );
}

static DUE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static DUE_WAKES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn count_due_wake() {
    DUE_WAKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

#[test]
fn capture_due_is_kept_during_input_setup_and_cleared_on_switch_or_ineligible() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    let mic_id = "{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}";
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let mut a = app(Some(UpgradeNotice::Checked));
    a.wake_capture_task = count_due_wake;
    a.settings.audio_mode = AudioMode::Auto;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    a.settings.input_enabled = true;
    a.settings.power = true;
    tell(&mut a, resolved(&AudioMode::Auto, ModeFacts::default()));
    let needs_setup = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: false },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, needs_setup);
    let mut snap = capture_snapshot("none", "lane_mode", None);
    snap.endpoint = Some(mic_id.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(snap)));
    assert_eq!(
        a.mic_apo_due(),
        Some(mic_guid.to_owned()),
        "explicit APO not set up: due as the set-up target"
    );
    // Helper run in progress: the due GUID is written synchronously before the helper starts.
    a.apo_busy = true;
    a.apo_input_setup = true;
    a.note_mode_record();
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some(mic_guid)
    );
    // Successful helper completion keeps the due through the race until the engine resolves.
    a.apo_busy = false;
    a.apo_input_setup = false;
    a.apo_completion_pending = true;
    a.apo_input_completion = true;
    a.note_mode_record();
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    // The new input resolution arrives while the capture snapshot is still the old lane_mode:
    // completion stays pending (due never empties, no wake).
    let wakes_before = DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    let registered = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: true },
        ..needs_setup
    };
    tell_input(&mut a, &AudioInputMode::Apo, registered);
    assert!(a.apo_completion_pending);
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    assert_eq!(
        DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed),
        wakes_before
    );
    // The capture snapshot confirms the APO path: pending clears, due stays, still no wake.
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "apo", "engaged", None,
    ))));
    assert!(!a.apo_completion_pending);
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    assert_eq!(
        DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed),
        wakes_before
    );
    // Explicit cable with a free cable: once it carries the microphone, the effect is taken off.
    let cable = InputFacts {
        capture_registered: true,
        cable_installed: true,
        cable_free: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Cable, cable);
    a.settings.audio_input_mode = AudioInputMode::Cable;
    assert_eq!(a.mic_apo_due(), None);
    tell_microphone_lane(&mut a, true);
    assert_eq!(a.mic_apo_due().as_deref(), Some(MIC_ON_CABLE));
    a.settings.audio_input_mode = AudioInputMode::Apo;
    assert_eq!(
        DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed),
        wakes_before + 1
    );
    // The user's microphone ineligible with explicit APO: genuinely unavailable fallback, nothing
    // due. Known once the snapshot that names it is there.
    a.users_microphone = Some(mic_id.to_owned());
    let wakes = DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    let vendor = InputFacts {
        selected: SelectedMicrophone::Ineligible {
            reason: "vendor_effects",
        },
        ..needs_setup
    };
    tell_input(&mut a, &AudioInputMode::Apo, vendor);
    assert_eq!(a.mic_apo_due(), None);
    let state = InputReason::NoCable.code();
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "none", state, None,
    ))));
    assert_eq!(a.mic_apo_due(), Some(String::new()));
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), wakes);
}

#[test]
fn a_transient_microphone_loss_during_an_apo_helper_keeps_the_stored_due() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    let mic_id = "{0.0.1.00000000}.{22222222-2222-4222-8222-222222222222}";
    let mic_guid = "{22222222-2222-4222-8222-222222222222}";
    let mut a = app(Some(UpgradeNotice::Checked));
    a.wake_capture_task = count_due_wake;
    a.settings.audio_mode = AudioMode::Auto;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    a.settings.input_enabled = true;
    a.settings.power = true;
    tell(&mut a, resolved(&AudioMode::Auto, ModeFacts::default()));
    let needs_setup = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: false },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, needs_setup);
    let mut snap = capture_snapshot("none", "lane_mode", None);
    snap.endpoint = Some(mic_id.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(snap)));
    a.apo_busy = true;
    a.apo_input_setup = true;
    a.note_mode_record();
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some(mic_guid)
    );
    let wakes = DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    // The helper restarts Audiosrv and the engine briefly reports no microphone: the stored
    // due must survive so task C does not remove the registration just made.
    tell_input(
        &mut a,
        &AudioInputMode::Apo,
        InputFacts {
            selected: SelectedMicrophone::None,
            ..base_input_facts()
        },
    );
    assert_eq!(a.mic_apo_due(), None);
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some(mic_guid)
    );
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), wakes);
    // The same holds while the helper's successful completion awaits resolution.
    a.apo_busy = false;
    a.apo_input_setup = false;
    a.apo_completion_pending = true;
    a.apo_input_completion = true;
    a.note_mode_record();
    assert_eq!(a.mic_apo_due(), None);
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), wakes);
    // An explicit cable that carries the microphone still takes the effect off during a run.
    a.settings.audio_input_mode = AudioInputMode::Cable;
    let cable = InputFacts {
        capture_registered: true,
        cable_installed: true,
        cable_free: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Cable, cable);
    tell_microphone_lane(&mut a, true);
    assert_eq!(a.mic_apo_due().as_deref(), Some(MIC_ON_CABLE));
    assert_eq!(
        DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed),
        wakes + 1
    );
}

#[test]
fn apo_completion_pending_survives_audio_mode_before_new_capture_snapshot() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    let mic_id = "{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}";
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let facts = ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        },
        ..ModeFacts::default()
    };
    let mut a = app(Some(UpgradeNotice::Checked));
    a.wake_capture_task = count_due_wake;
    a.settings.audio_mode = AudioMode::Auto;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    a.settings.input_enabled = true;
    a.settings.power = true;
    tell(&mut a, resolved(&AudioMode::Auto, ModeFacts::default()));
    let needs_setup = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: false },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, needs_setup);
    let mut old = capture_snapshot("none", "lane_mode", None);
    old.endpoint = Some(mic_id.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(old)));
    // Helper registered the capture APO; the old snapshot still reports lane_mode.
    a.apo_busy = false;
    a.apo_completion_pending = true;
    a.apo_input_completion = true;
    a.note_mode_record();
    let wakes = DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    // The input resolution becomes APO while the capture snapshot is still the old lane_mode:
    // pending stays, due GUID kept, no wake.
    let registered = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: true },
        ..needs_setup
    };
    tell_input(&mut a, &AudioInputMode::Apo, registered);
    assert!(a.apo_completion_pending);
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some(mic_guid)
    );
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), wakes);
    // The new capture snapshot confirms the APO path: pending clears, due stays the same.
    a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
        "apo", "engaged", None,
    ))));
    assert!(!a.apo_completion_pending);
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), wakes);
    // A non-APO effective resolution after completion still clears pending and the due.
    let mut b = app(Some(UpgradeNotice::Checked));
    b.wake_capture_task = count_due_wake;
    b.settings.audio_mode = AudioMode::Auto;
    b.settings.audio_input_mode = AudioInputMode::Apo;
    b.settings.input_enabled = true;
    b.settings.power = true;
    tell(&mut b, resolved(&AudioMode::Auto, ModeFacts::default()));
    tell_input(&mut b, &AudioInputMode::Apo, needs_setup);
    let mut old = capture_snapshot("none", "lane_mode", None);
    old.endpoint = Some(mic_id.to_owned());
    b.receive(AudioToUi::ApoMicrophone(Some(old)));
    b.apo_completion_pending = true;
    b.apo_input_completion = true;
    let win10 = InputFacts {
        windows_11: false,
        ..needs_setup
    };
    tell_input(&mut b, &AudioInputMode::Apo, win10);
    assert!(!b.apo_completion_pending);
    assert_eq!(b.mic_apo_due(), Some(String::new()));
    let _ = facts;
}

#[test]
fn startup_resolution_then_capture_snapshot_never_clears_a_stored_due_with_an_empty_write() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    let facts = ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        },
        ..ModeFacts::default()
    };
    let stored = "{22222222-2222-4222-8222-222222222222}";
    let mut a = app(Some(UpgradeNotice::Checked));
    a.wake_capture_task = count_due_wake;
    a.settings.audio_mode = AudioMode::Apo;
    a.settings.input_enabled = true;
    a.settings.power = true;
    a.mode_record = crate::app::mode_record::ModeRecordWriter::hydrated(
        false,
        Some(crate::app::mode_record::ModeRecordSnapshot {
            audio_mode: "auto".to_owned(),
            effective: "cable".to_owned(),
            effective_at: 100,
            mic_apo_due: stored.to_owned(),
        }),
    );
    // Startup order: AudioMode arrives before AudioInput and ApoMicrophone. The due is unknown,
    // so the stored record survives and the removal task is not woken.
    tell(&mut a, resolved(&AudioMode::Apo, facts));
    assert_eq!(a.mic_apo_due(), None);
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some(stored)
    );
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
    // The capture snapshot arrives before the input resolution: still unknown, still no wake.
    let mut snap = capture_snapshot("apo", "engaged", None);
    snap.endpoint = Some(format!("{{0.0.1.00000000}}.{stored}"));
    a.receive(AudioToUi::ApoMicrophone(Some(snap.clone())));
    assert_eq!(a.mic_apo_due(), None);
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
    // The input resolution arrives with auto on the APO output: same due -> no wake.
    let auto_apo = InputFacts {
        output_apo: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, auto_apo);
    assert_eq!(a.mic_apo_due(), Some(stored.to_owned()));
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some(stored)
    );
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
    // A different eligible microphone the user picked -> updated; nothing is removed for it.
    snap.endpoint = Some("{0.0.1.00000000}.{33333333-3333-4333-8333-333333333333}".to_owned());
    a.users_microphone.clone_from(&snap.endpoint);
    a.receive(AudioToUi::ApoMicrophone(Some(snap)));
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some("{33333333-3333-4333-8333-333333333333}")
    );
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn an_unplugged_microphone_keeps_its_due_and_never_wakes_the_removal_task() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let stored = |a: &App| {
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.clone())
            .unwrap_or_default()
    };
    let wakes = || DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    let connected = InputFacts {
        output_apo: true,
        capture_registered: true,
        ..base_input_facts()
    };
    let unplugged = InputFacts {
        selected: SelectedMicrophone::None,
        ..connected
    };
    let unplugged_with_cable = InputFacts {
        cable_installed: true,
        cable_free: true,
        ..unplugged
    };
    let gone = || {
        let mut snapshot = capture_snapshot("none", "no_microphone", None);
        snapshot.endpoint = None;
        AudioToUi::ApoMicrophone(Some(snapshot))
    };
    let start = |mode: &AudioInputMode| {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.wake_capture_task = count_due_wake;
        a.settings.audio_mode = AudioMode::Apo;
        a.settings.audio_input_mode = mode.clone();
        a.settings.input_enabled = true;
        a.settings.power = true;
        tell(&mut a, resolved(&AudioMode::Apo, ModeFacts::default()));
        tell_input(&mut a, mode, connected);
        a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
            "apo", "engaged", None,
        ))));
        assert_eq!(stored(&a), mic_guid);
        DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
        a
    };
    for (mode, away) in [
        (AudioInputMode::Apo, unplugged),
        (AudioInputMode::Apo, unplugged_with_cable),
        (AudioInputMode::Auto, unplugged),
    ] {
        let mut a = start(&mode);
        tell_input(&mut a, &mode, away);
        assert_eq!(a.mic_apo_due(), None, "{mode:?}: not known while unplugged");
        a.receive(gone());
        assert_eq!(a.mic_apo_due(), None);
        assert_eq!(stored(&a), mic_guid, "{mode:?}: the record is kept");
        assert_eq!(wakes(), 0, "{mode:?}: nothing is removed");
        // Plugged in again: the same microphone, still nothing to remove.
        tell_input(&mut a, &mode, connected);
        a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
            "apo", "engaged", None,
        ))));
        assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
        assert_eq!(wakes(), 0);
    }
    // Nor does what decides against the APO, with the microphone unplugged: the cable chosen, a
    // free cable under `auto`, another output under `auto`, the PC's sound along with the
    // microphone, and the processing switched off.
    for (mode, away) in [
        (AudioInputMode::Cable, unplugged_with_cable),
        (AudioInputMode::Auto, unplugged_with_cable),
        (
            AudioInputMode::Auto,
            InputFacts {
                output_apo: false,
                ..unplugged
            },
        ),
        (
            AudioInputMode::Apo,
            InputFacts {
                pc_sound_in_mic: true,
                ..unplugged
            },
        ),
    ] {
        let mut a = start(&AudioInputMode::Apo);
        a.settings.audio_input_mode = mode.clone();
        tell_input(&mut a, &mode, away);
        assert_eq!(a.mic_apo_due(), None, "{mode:?} {away:?}");
        assert_eq!((stored(&a).as_str(), wakes()), (mic_guid, 0));
    }
    // With no microphone left it waits; another live one is due when the user picks it.
    let mut a = start(&AudioInputMode::Apo);
    tell_input(&mut a, &AudioInputMode::Apo, unplugged);
    a.receive(gone());
    assert_eq!((stored(&a).as_str(), wakes()), (mic_guid, 0));
    let other = "{44444444-4444-4444-8444-444444444444}";
    tell_input(&mut a, &AudioInputMode::Apo, connected);
    assert_eq!((stored(&a).as_str(), wakes()), (mic_guid, 0));
    let mut snapshot = capture_snapshot("none", "not_set_up", None);
    snapshot.endpoint = Some(format!("{{0.0.1.00000000}}.{other}"));
    a.users_microphone.clone_from(&snapshot.endpoint);
    a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
    assert_eq!((stored(&a).as_str(), wakes()), (other, 0));
    // The processing switched off.
    let mut a = start(&AudioInputMode::Apo);
    tell_input(&mut a, &AudioInputMode::Apo, unplugged);
    a.settings.input_enabled = false;
    assert_eq!(a.mic_apo_due(), None);
}

/// The cable's entry can be chosen with no cable installed, and the owner of 1.3.0 did, out of
/// curiosity: his microphone's effect went at once and did not come back with the APO chosen again.
#[test]
fn choosing_a_cable_that_is_not_there_leaves_the_microphones_effect_set_up() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let stored = |a: &App| {
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.clone())
            .unwrap_or_default()
    };
    let wakes = || DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    let working = InputFacts {
        output_apo: true,
        capture_registered: true,
        ..base_input_facts()
    };
    let shown = |a: &mut App, path: &InputPath| {
        let state = path.reason().map_or("engaged", InputReason::code);
        a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
            path.key(),
            state,
            None,
        ))));
    };
    let mut a = app(Some(UpgradeNotice::Checked));
    a.wake_capture_task = count_due_wake;
    a.settings.audio_mode = AudioMode::Apo;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    a.settings.input_enabled = true;
    a.settings.power = true;
    tell(&mut a, resolved(&AudioMode::Apo, ModeFacts::default()));
    let path = tell_input(&mut a, &AudioInputMode::Apo, working).path;
    shown(&mut a, &path);
    assert_eq!(stored(&a), mic_guid);
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    // No cable at all; then one that another program holds.
    for (facts, reason) in [
        (working, InputReason::NoCable),
        (
            InputFacts {
                cable_installed: true,
                cable_in_use: true,
                ..working
            },
            InputReason::CableInUse,
        ),
    ] {
        a.settings.audio_input_mode = AudioInputMode::Cable;
        let path = tell_input(&mut a, &AudioInputMode::Cable, facts).path;
        assert_eq!(path.reason(), Some(reason));
        shown(&mut a, &path);
        assert_eq!((stored(&a).as_str(), wakes()), (mic_guid, 0), "{reason:?}");
        // Back to the APO, which works at once.
        a.settings.audio_input_mode = AudioInputMode::Apo;
        let path = tell_input(&mut a, &AudioInputMode::Apo, facts).path;
        assert_eq!(path, InputPath::Apo);
        shown(&mut a, &path);
        assert_eq!((stored(&a).as_str(), wakes()), (mic_guid, 0), "{reason:?}");
    }
    // Removed by the user's own word with the cable chosen: nothing is due any more.
    a.settings.audio_input_mode = AudioInputMode::Cable;
    let removed = InputFacts {
        capture_registered: false,
        selected: SelectedMicrophone::Eligible { registered: false },
        ..working
    };
    let path = tell_input(&mut a, &AudioInputMode::Cable, removed).path;
    shown(&mut a, &path);
    assert_eq!(stored(&a), "");
    // Set up again, and due again.
    a.settings.audio_input_mode = AudioInputMode::Apo;
    let path = tell_input(&mut a, &AudioInputMode::Apo, working).path;
    shown(&mut a, &path);
    assert_eq!(stored(&a), mic_guid);
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    // A cable that does carry the microphone takes the effect's place, as before.
    a.settings.audio_input_mode = AudioInputMode::Cable;
    let free = InputFacts {
        cable_installed: true,
        cable_free: true,
        ..working
    };
    let path = tell_input(&mut a, &AudioInputMode::Cable, free).path;
    assert_eq!(path, InputPath::Cable);
    shown(&mut a, &path);
    tell_microphone_lane(&mut a, true);
    assert_eq!((stored(&a).as_str(), wakes()), (MIC_ON_CABLE, 1));
}

/// "Computer's sound with the microphone" needs a cable: switched on and off again without one, it
/// took the effect off the microphone of the owner, and only another set-up brought it back.
#[test]
fn the_pcs_sound_without_a_cable_leaves_the_microphones_effect_set_up() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let working = InputFacts {
        output_apo: true,
        capture_registered: true,
        ..base_input_facts()
    };
    for mode in [AudioInputMode::Apo, AudioInputMode::Auto] {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.wake_capture_task = count_due_wake;
        a.settings.audio_mode = AudioMode::Apo;
        a.settings.audio_input_mode = mode.clone();
        a.settings.input_enabled = true;
        a.settings.power = true;
        tell(&mut a, resolved(&AudioMode::Apo, ModeFacts::default()));
        let shown = |a: &mut App, facts: InputFacts| {
            let path = tell_input(a, &mode, facts).path;
            let state = path.reason().map_or("engaged", InputReason::code);
            a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
                path.key(),
                state,
                None,
            ))));
            let due = a
                .mode_record
                .last()
                .map(|record| record.mic_apo_due.clone());
            (path, due.unwrap_or_default())
        };
        assert_eq!(
            shown(&mut a, working),
            (InputPath::Apo, mic_guid.to_owned())
        );
        DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
        let on = InputFacts {
            pc_sound_in_mic: true,
            ..working
        };
        let (path, due) = shown(&mut a, on);
        assert!(matches!(path, InputPath::None(_)), "{path:?}");
        assert_eq!(due, mic_guid, "{mode:?} {path:?}");
        assert_eq!(
            shown(&mut a, working),
            (InputPath::Apo, mic_guid.to_owned())
        );
        assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
        // Nor does a cable that carries both: nobody chose it, and it would be gone with the PC's
        // sound switched off again.
        let cable = InputFacts {
            cable_installed: true,
            cable_free: true,
            ..on
        };
        assert_eq!(shown(&mut a, cable).0, InputPath::Cable);
        tell_microphone_lane(&mut a, true);
        assert_eq!(a.mode_record.mic_apo_due(), mic_guid, "{mode:?}");
        assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
    }
}

/// The engine's word on whether the microphone's lane carries sound.
fn tell_microphone_lane(a: &mut App, processing: bool) {
    a.receive(AudioToUi::Status {
        direction: DeviceDirection::Input,
        status: crossfx_core::AudioStatus {
            processing,
            ..crossfx_core::AudioStatus::default()
        },
    });
}

/// Only another administrator prompt brings the microphone's effect back, so CrossFX never takes
/// it off by itself while no cable carries the microphone: whatever stands in the way of the
/// effect, whatever is chosen or switched off, and whichever microphone is picked. Every reason
/// the engine can give is here.
#[test]
fn nothing_but_a_cable_that_carries_the_microphone_takes_its_effect_off() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    const MIC: &str = "{11111111-1111-4111-8111-111111111111}";
    const PICKED: &str = "{0.0.1.00000000}.{44444444-4444-4444-8444-444444444444}";
    let wakes = || DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    let working = InputFacts {
        output_apo: true,
        capture_registered: true,
        ..base_input_facts()
    };
    let start = |mode: &AudioInputMode| {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.wake_capture_task = count_due_wake;
        a.settings.audio_mode = AudioMode::Apo;
        a.settings.audio_input_mode = AudioInputMode::Apo;
        a.settings.input_enabled = true;
        a.settings.power = true;
        tell(&mut a, resolved(&AudioMode::Apo, ModeFacts::default()));
        tell_input(&mut a, &AudioInputMode::Apo, working);
        a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
            "apo", "engaged", None,
        ))));
        // The effect's own status is the lane's too.
        tell_microphone_lane(&mut a, true);
        assert_eq!(a.mode_record.mic_apo_due(), MIC);
        DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
        a.settings.audio_input_mode = mode.clone();
        a
    };
    let microphone = |reason: &'static str| InputFacts {
        selected: SelectedMicrophone::Ineligible { reason },
        ..working
    };
    let taken = InputFacts {
        cable_installed: true,
        ..working
    };
    let in_the_way = |reason: InputReason| match reason {
        InputReason::NotSetUp => InputFacts {
            selected: SelectedMicrophone::Eligible { registered: false },
            ..working
        },
        InputReason::RestartPending => InputFacts {
            restart_pending: true,
            capture_pending: true,
            ..working
        },
        InputReason::NotLoaded => InputFacts {
            load_failed: true,
            ..working
        },
        InputReason::Windows10 => InputFacts {
            windows_11: false,
            ..working
        },
        InputReason::Arm64 => InputFacts {
            arm64: true,
            ..working
        },
        InputReason::NotInstalled => InputFacts {
            installed: false,
            ..working
        },
        InputReason::SmartAppControl => InputFacts {
            smart_app_control: true,
            ..working
        },
        InputReason::OtherSession => InputFacts {
            outside_console: true,
            ..working
        },
        InputReason::MicApoNone => InputFacts {
            mic_apo: MicApo::None,
            ..working
        },
        InputReason::NoCable => InputFacts {
            output_apo: false,
            ..working
        },
        InputReason::NeedsSecondCable => InputFacts {
            output_claims_cable: true,
            ..taken
        },
        InputReason::CableInUse => InputFacts {
            cable_in_use: true,
            ..taken
        },
        InputReason::EnhancementsOff
        | InputReason::VendorEffects
        | InputReason::EffectPack
        | InputReason::DeviceFormat
        | InputReason::Ineligible => microphone(reason.code()),
        InputReason::InputOff => InputFacts {
            input_enabled: false,
            ..working
        },
        InputReason::NoMicrophone => InputFacts {
            selected: SelectedMicrophone::None,
            ..working
        },
        InputReason::PcSoundInMic => InputFacts {
            pc_sound_in_mic: true,
            ..working
        },
    };
    let modes = [
        AudioInputMode::Apo,
        AudioInputMode::Auto,
        AudioInputMode::Cable,
    ];
    for reason in InputReason::ALL {
        for mode in &modes {
            for (enabled, power) in [(true, true), (false, true), (true, false)] {
                for picked in [None, Some(PICKED)] {
                    let what = format!("{reason:?} {mode:?} {enabled} {power} {picked:?}");
                    let facts = in_the_way(reason);
                    let mut a = start(mode);
                    a.settings.input_enabled = enabled;
                    a.settings.power = power;
                    a.note_mode_record();
                    assert_eq!(wakes(), 0, "{what}: the switch alone");
                    if let Some(picked) = picked {
                        a.users_microphone = Some(picked.to_owned());
                    }
                    let facts = InputFacts {
                        input_enabled: facts.input_enabled && enabled,
                        ..facts
                    };
                    let resolution = tell_input(&mut a, mode, facts);
                    if enabled && *mode == AudioInputMode::Apo {
                        let said = [
                            resolution.path.reason(),
                            resolution
                                .status(crossfx_core::audio_mode::InputEntry::Apo)
                                .reason,
                            resolution
                                .status(crossfx_core::audio_mode::InputEntry::Cable)
                                .reason,
                        ];
                        assert!(said.contains(&Some(reason)), "{what}: {said:?}");
                    }
                    let state = resolution
                        .path
                        .reason()
                        .map_or("engaged", InputReason::code);
                    let mut snapshot = capture_snapshot(resolution.path.key(), state, None);
                    if facts.selected == SelectedMicrophone::None {
                        snapshot.endpoint = None;
                    } else if let Some(picked) = picked {
                        snapshot.endpoint = Some(picked.to_owned());
                    }
                    a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
                    tell_microphone_lane(&mut a, true);
                    tell_microphone_lane(&mut a, false);
                    assert_ne!(a.mode_record.mic_apo_due(), MIC_ON_CABLE, "{what}");
                    if picked.is_none() {
                        assert_eq!(a.mode_record.mic_apo_due(), MIC, "{what}");
                    }
                    assert_eq!(wakes(), 0, "{what}");
                }
            }
        }
    }
    // A cable: once it carries the microphone, not when it is chosen, and not one that `auto` found
    // or that stands in for the APO the user chose.
    let free = InputFacts {
        cable_free: true,
        ..taken
    };
    let stands_in = InputFacts {
        pc_sound_in_mic: true,
        ..free
    };
    for (mode, facts, takes) in [
        (AudioInputMode::Cable, free, true),
        (AudioInputMode::Auto, free, false),
        (AudioInputMode::Auto, stands_in, false),
        (AudioInputMode::Cable, stands_in, true),
        (AudioInputMode::Apo, stands_in, false),
    ] {
        let mut a = start(&mode);
        let path = tell_input(&mut a, &mode, facts).path;
        assert_eq!(path, InputPath::Cable);
        a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
            "cable",
            "disengaged",
            None,
        ))));
        tell_microphone_lane(&mut a, false);
        assert_eq!((a.mode_record.mic_apo_due(), wakes()), (MIC, 0), "{mode:?}");
        tell_microphone_lane(&mut a, true);
        let (due, woken) = if takes { (MIC_ON_CABLE, 1) } else { (MIC, 0) };
        assert_eq!(
            (a.mode_record.mic_apo_due(), wakes()),
            (due, woken),
            "{mode:?}"
        );
        // The removal may not have come about, or may have failed: with the cable gone again it is
        // not to come later.
        let gone = InputFacts {
            cable_in_use: true,
            ..taken
        };
        for facts in [
            gone,
            InputFacts {
                input_enabled: false,
                ..gone
            },
        ] {
            tell_microphone_lane(&mut a, true);
            let path = tell_input(&mut a, &mode, facts).path;
            assert_ne!(path, InputPath::Cable);
            a.note_mode_record();
            let left = if takes { "" } else { MIC };
            assert_eq!(a.mode_record.mic_apo_due(), left, "{mode:?} {path:?}");
        }
    }
}

/// A copy no installer made shares the record with an installed CrossFX: tried out beside it, with
/// a free cable or without one, with the microphone on or off, it leaves the installation's
/// microphone effect alone (found live on 1.3.0's `.zip`, whose start took it off).
#[test]
fn a_copy_no_installer_made_never_gives_up_the_installations_microphone() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let zip = InputFacts {
        installed: false,
        ..base_input_facts()
    };
    let with_cable = InputFacts {
        cable_installed: true,
        cable_free: true,
        ..zip
    };
    for mode in [
        AudioInputMode::Apo,
        AudioInputMode::Auto,
        AudioInputMode::Cable,
    ] {
        for facts in [zip, with_cable] {
            let mut a = app(Some(UpgradeNotice::Checked));
            a.wake_capture_task = count_due_wake;
            a.settings.audio_mode = AudioMode::Apo;
            a.settings.audio_input_mode = mode.clone();
            a.settings.input_enabled = true;
            a.settings.power = true;
            a.mode_record.update("apo", None, 1, Some(mic_guid));
            DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
            tell(&mut a, resolved(&AudioMode::Apo, ModeFacts::default()));
            let path = tell_input(&mut a, &mode, facts).path;
            a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
                path.key(),
                "not_installed",
                None,
            ))));
            assert_eq!(a.mic_apo_due(), None, "{mode:?} {facts:?}");
            a.settings.input_enabled = false;
            assert_eq!(a.mic_apo_due(), None, "{mode:?} {facts:?}: switched off");
            a.note_mode_record();
            let stored = a
                .mode_record
                .last()
                .map(|record| record.mic_apo_due.clone());
            assert_eq!(stored.as_deref(), Some(mic_guid), "{mode:?} {facts:?}");
            assert_eq!(
                DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed),
                0,
                "{mode:?} {facts:?}: nothing is removed"
            );
        }
    }
    // Started with the microphone saved as off, it hears of the output before it knows that no
    // installer made it.
    let mut a = app(Some(UpgradeNotice::Checked));
    a.wake_capture_task = count_due_wake;
    a.settings.audio_mode = AudioMode::Apo;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    a.settings.input_enabled = false;
    a.mode_record.update("apo", None, 1, Some(mic_guid));
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    tell(&mut a, resolved(&AudioMode::Apo, ModeFacts::default()));
    let stored = |a: &App| {
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.clone())
    };
    assert_eq!(stored(&a).as_deref(), Some(mic_guid));
    let off = InputFacts {
        input_enabled: false,
        ..zip
    };
    tell_input(&mut a, &AudioInputMode::Apo, off);
    assert_eq!(stored(&a).as_deref(), Some(mic_guid));
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
    // Nor does the installation itself, its microphone switched off.
    let installed = InputFacts {
        installed: true,
        capture_registered: true,
        ..off
    };
    tell_input(&mut a, &AudioInputMode::Apo, installed);
    assert_eq!(stored(&a).as_deref(), Some(mic_guid));
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn a_headset_that_was_also_the_only_output_keeps_its_microphones_due_under_auto() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let stored = |a: &App| {
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.clone())
            .unwrap_or_default()
    };
    let wakes = || DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    let output = ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        },
        ..ModeFacts::default()
    };
    let mut no_output = output;
    no_output.apo.eligible_endpoints = 0;
    no_output.apo.registered = false;
    let connected = InputFacts {
        output_apo: true,
        ..base_input_facts()
    };
    let without_output = InputFacts {
        output_apo: false,
        ..connected
    };
    let unplugged = InputFacts {
        selected: SelectedMicrophone::None,
        ..without_output
    };
    let start = |mode: &AudioMode| {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.wake_capture_task = count_due_wake;
        a.settings.audio_mode = mode.clone();
        a.settings.input_enabled = true;
        a.settings.power = true;
        tell(&mut a, resolved(mode, output));
        tell_input(&mut a, &AudioInputMode::Auto, connected);
        a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
            "apo", "engaged", None,
        ))));
        assert_eq!(stored(&a), mic_guid);
        DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
        a
    };
    for mode in [AudioMode::Auto, AudioMode::Apo] {
        // As the engine tells it: the output's resolution, the input's on the microphone it had,
        // then on none; and back in the same order.
        let mut a = start(&mode);
        tell(&mut a, resolved(&mode, no_output));
        tell_input(&mut a, &AudioInputMode::Auto, without_output);
        assert_eq!(
            a.mic_apo_due(),
            None,
            "{mode:?}: only the output is gone yet"
        );
        tell_input(&mut a, &AudioInputMode::Auto, unplugged);
        let mut gone = capture_snapshot("none", "no_cable", None);
        gone.endpoint = None;
        a.receive(AudioToUi::ApoMicrophone(Some(gone)));
        assert_eq!(a.mic_apo_due(), None);
        assert_eq!((stored(&a).as_str(), wakes()), (mic_guid, 0), "{mode:?}");
        tell(&mut a, resolved(&mode, output));
        tell_input(&mut a, &AudioInputMode::Auto, connected);
        a.receive(AudioToUi::ApoMicrophone(Some(capture_snapshot(
            "apo", "engaged", None,
        ))));
        assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
        assert_eq!((stored(&a).as_str(), wakes()), (mic_guid, 0), "{mode:?}");
    }
    // Another output there is what `auto` takes even with the headset back, or the output chosen:
    // that decides, and so does the PC's sound along with the microphone. Nothing is set up here,
    // so there is nothing to take off.
    let mut a = start(&AudioMode::Auto);
    let with_cable = ModeFacts {
        cable: true,
        ..no_output
    };
    a.settings.audio_mode = AudioMode::Cable;
    tell(&mut a, resolved(&AudioMode::Cable, with_cable));
    tell_input(&mut a, &AudioInputMode::Auto, unplugged);
    assert_eq!((stored(&a).as_str(), wakes()), ("", 0));
    let mut a = start(&AudioMode::Auto);
    tell(&mut a, resolved(&AudioMode::Auto, no_output));
    let pc_sound = InputFacts {
        pc_sound_in_mic: true,
        ..without_output
    };
    tell_input(&mut a, &AudioInputMode::Auto, pc_sound);
    assert_eq!((stored(&a).as_str(), wakes()), ("", 0));
}

#[test]
fn a_microphone_windows_moved_to_takes_nothing_from_the_one_that_is_registered() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    const HEADSET: &str = "{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}";
    const BUILT_IN: &str = "{0.0.1.00000000}.{44444444-4444-4444-8444-444444444444}";
    let guid = |id: &str| crossfx_core::apo::canonical_endpoint_guid(id).expect("an endpoint id");
    let stored = |a: &App| a.mode_record.mic_apo_due().to_owned();
    let wakes = || DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    let facts = |selected| InputFacts {
        output_apo: true,
        capture_registered: true,
        selected,
        ..base_input_facts()
    };
    // The resolution first, then the snapshot, as the engine sends the two.
    let on = |a: &mut App, mode: &AudioInputMode, id: &str, selected| {
        let resolution = tell_input(a, mode, facts(selected));
        let (path, state) = match resolution.path {
            InputPath::None(reason) => ("none", reason.code()),
            path => (path.key(), "engaged"),
        };
        let mut snapshot = capture_snapshot(path, state, None);
        snapshot.endpoint = Some(id.to_owned());
        a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
    };
    let registered = SelectedMicrophone::Eligible { registered: true };
    let others = [
        SelectedMicrophone::Eligible { registered: false },
        SelectedMicrophone::Ineligible {
            reason: "vendor_effects",
        },
        SelectedMicrophone::Ineligible {
            reason: "ineligible",
        },
    ];
    let start = |mode: &AudioInputMode| {
        let mut a = app(Some(UpgradeNotice::Checked));
        a.wake_capture_task = count_due_wake;
        a.settings.audio_mode = AudioMode::Apo;
        a.settings.audio_input_mode = mode.clone();
        a.settings.input_enabled = true;
        a.settings.power = true;
        a.state.devices = [HEADSET, BUILT_IN]
            .map(|id| crossfx_core::AudioDevice {
                id: 0,
                name: id.to_owned(),
                description: id.to_owned(),
                is_default: false,
                direction: crossfx_core::DeviceDirection::Input,
                form_factor: String::new(),
                is_virtual: false,
            })
            .to_vec();
        tell(&mut a, resolved(&AudioMode::Apo, ModeFacts::default()));
        on(&mut a, mode, HEADSET, registered);
        assert_eq!(
            stored(&a),
            guid(HEADSET),
            "nothing was due: the first one is"
        );
        DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
        a
    };
    for mode in [AudioInputMode::Apo, AudioInputMode::Auto] {
        for other in others {
            for picked in [None, Some(HEADSET)] {
                // The headset, picked in CrossFX or not, is unplugged and Windows moves to the
                // built-in microphone, and back.
                let mut a = start(&mode);
                a.users_microphone = picked.map(str::to_owned);
                on(&mut a, &mode, BUILT_IN, other);
                assert_eq!(
                    (stored(&a), wakes()),
                    (guid(HEADSET), 0),
                    "{mode:?} {other:?} {picked:?}"
                );
                on(&mut a, &mode, HEADSET, registered);
                assert_eq!((stored(&a), wakes()), (guid(HEADSET), 0));
            }
            // The user picks the built-in one themselves: it is the due one if it can have the
            // effect, and the headset stays set up either way.
            let mut a = start(&mode);
            a.handle(&[crossfx_ui::state::UiAction::SelectInput(1)]);
            assert_eq!((stored(&a), wakes()), (guid(HEADSET), 0), "not there yet");
            on(&mut a, &mode, BUILT_IN, other);
            let due = match other {
                SelectedMicrophone::Eligible { .. } => guid(BUILT_IN),
                _ => guid(HEADSET),
            };
            assert_eq!((stored(&a), wakes()), (due, 0), "{mode:?} {other:?}");
        }
        // Or sets the effect up while Windows is on it, from either tab.
        for input in [false, true] {
            let mut a = start(&mode);
            a.apo_spawn = |_, _, _, _| Some(crossbeam_channel::bounded(1).1);
            on(&mut a, &mode, BUILT_IN, others[0]);
            if input {
                a.start_input_apo_set_up();
            } else {
                a.start_apo_set_up();
            }
            assert_eq!(
                (stored(&a), wakes()),
                (guid(BUILT_IN), 0),
                "{mode:?} {input}"
            );
        }
        // The output's repair says nothing of a microphone that cannot have the effect.
        let mut a = start(&mode);
        a.apo_spawn = |_, _, _, _| Some(crossbeam_channel::bounded(1).1);
        on(&mut a, &mode, BUILT_IN, others[1]);
        a.start_apo_repair();
        a.apo_busy = false;
        a.note_mode_record();
        assert_eq!((stored(&a), wakes()), (guid(HEADSET), 0));
    }
}

// ---- 1.2.1: the Audio input tab's controller, status, watch and helper actions ---------------

#[test]
fn audio_input_choice_is_saved_sent_and_notes_the_input_setup() {
    let mut a = app(Some(UpgradeNotice::Checked));
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    let outcome = run(&mut a, &[Command::AudioInputMode(AudioInputMode::Apo)]);
    assert!(
        !outcome.failed,
        "a note, never a failure: {}",
        outcome.stderr
    );
    assert_eq!(a.settings().audio_input_mode, AudioInputMode::Apo);
    if PLATFORM.audio_modes {
        assert_eq!(outcome.stderr, super::INPUT_APO_NEEDS_SETUP_NOTE);
        assert!(super::INPUT_APO_NEEDS_SETUP_NOTE.contains("Audio input"));
        assert!(
            !super::INPUT_APO_NEEDS_SETUP_NOTE.contains("another input"),
            "the note must not promise a cable fallback that explicit APO does not do"
        );
        let outcome = run(&mut a, &[Command::AudioInputMode(AudioInputMode::Cable)]);
        assert!(!outcome.failed && outcome.stderr.is_empty(), "{outcome:?}");
        assert_eq!(a.settings().audio_input_mode, AudioInputMode::Cable);
        let outcome = run(&mut a, &[Command::AudioInputMode(AudioInputMode::Auto)]);
        assert!(!outcome.failed && outcome.stderr.is_empty());
        assert_eq!(a.settings().audio_input_mode, AudioInputMode::Auto);
    } else {
        assert_eq!(outcome.stderr, super::NO_AUDIO_MODES);
    }
    let sent: Vec<AudioInputMode> = engine
        .take_sent()
        .into_iter()
        .filter_map(|message| match message {
            UiToAudio::SetAudioInputMode(mode) => Some(mode),
            _ => None,
        })
        .collect();
    assert_eq!(sent.first(), Some(&AudioInputMode::Apo), "{sent:?}");
    // The output choice was never touched.
    assert_eq!(a.settings().audio_mode, AudioMode::Auto);
}

#[cfg(windows)]
#[test]
fn audio_input_status_json_text_and_watch_follow_the_independent_resolution() {
    let mut a = app(Some(UpgradeNotice::Checked));
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    // Before any resolution the JSON field is null and the text has no line for it.
    let json = status(&mut a);
    assert!(json["audio_input"].is_null(), "{json}");
    assert!(!status_text(&mut a).contains("audio_input:"));
    // Explicit APO unavailable on Windows 10 with a free cable: fallback to the cable, the
    // unavailable pair in status, N7 once.
    a.settings.audio_input_mode = AudioInputMode::Apo;
    let facts = InputFacts {
        windows_11: false,
        cable_installed: true,
        cable_free: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, facts);
    let json = status(&mut a);
    let input = &json["audio_input"];
    assert_eq!(input["chosen"], "apo");
    assert_eq!(input["path"], "cable");
    assert_eq!(input["effective"], "cable");
    assert!(input["intended"].is_null());
    assert!(input["state"].is_null());
    assert_eq!(input["unavailable"]["id"], "apo");
    assert_eq!(input["unavailable"]["reason"], "windows_10");
    assert_eq!(input["entries"][0]["id"], "apo");
    assert_eq!(input["entries"][0]["available"], false);
    assert_eq!(input["entries"][0]["reason"], "windows_10");
    assert_eq!(input["entries"][1]["id"], "cable");
    assert_eq!(input["entries"][1]["available"], true);
    assert!(input["entries"][1]["reason"].is_null());
    assert_eq!(input["capture_registered"], false);
    assert_eq!(input["capture_pending"], false);
    let text = status_text(&mut a);
    assert!(
        text.contains("\naudio_input: cable (apo), unavailable: apo windows_10\n"),
        "{text}"
    );
    let events = a.drain_events();
    assert_eq!(
        notices(&events),
        [crossfx_ui::modes::input_n7(
            crossfx_core::audio_mode::InputUnavailable {
                entry: crossfx_core::audio_mode::InputEntry::Apo,
                reason: crossfx_core::audio_mode::InputReason::Windows10,
            },
            crossfx_core::audio_mode::InputEntry::Cable,
        )]
    );
    let input_events: Vec<&AppEvent> = events
        .iter()
        .filter(|event| matches!(event, AppEvent::AudioInput(_)))
        .collect();
    assert_eq!(input_events.len(), 1, "{events:?}");
    let event = input_events[0];
    assert_eq!(event.name(), "audio_input");
    let plain = event.to_plain();
    assert!(
        plain.starts_with("audio_input chosen=apo path=cable effective=cable intended= state="),
        "{plain}"
    );
    assert!(
        plain.contains("unavailable.id=apo unavailable.reason=windows_10"),
        "{plain}"
    );
    let watch_json: Value = serde_json::from_str(&event.to_json(7)).expect("JSON");
    assert_eq!(watch_json["event"], "audio_input");
    assert_eq!(watch_json["path"], "cable");
    assert_eq!(watch_json["unavailable"]["reason"], "windows_10");
    assert_eq!(watch_json["entries"][0]["reason"], "windows_10");
    // The same resolution again is no news; a changed one says it.
    tell_input(&mut a, &AudioInputMode::Apo, facts);
    assert!(
        !a.drain_events()
            .iter()
            .any(|event| matches!(event, AppEvent::AudioInput(_)))
    );
    let cable = InputFacts {
        cable_installed: true,
        cable_free: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Cable, cable);
    let events = a.drain_events();
    assert!(events.iter().any(|event| matches!(
        event,
        AppEvent::AudioInput(status) if status.chosen == "cable" && status.path == "cable"
    )));
    assert!(
        !notices(&events)
            .iter()
            .any(|text| text.contains("unavailable")),
        "a running choice raises no N7: {events:?}"
    );
    assert!(
        !a.published
            .unsaid(&a)
            .iter()
            .any(|event| matches!(event, AppEvent::AudioInput(_)))
    );
    // Text status for a running auto input: `audio_input: cable (auto)`.
    let auto = InputFacts {
        cable_installed: true,
        cable_free: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, auto);
    assert!(
        status_text(&mut a).contains("\naudio_input: cable (auto)\n"),
        "{}",
        status_text(&mut a)
    );
}

#[cfg(windows)]
#[test]
fn input_n7_is_raised_once_per_unavailable_choice() {
    let mut a = app(Some(UpgradeNotice::Checked));
    a.settings.audio_input_mode = AudioInputMode::Cable;
    let no_cable = base_input_facts();
    tell_input(&mut a, &AudioInputMode::Cable, no_cable);
    // Explicit cable with no cable has no effective entry: nothing to name as the fallback, so no
    // N7 (the selector's panel and Details say why).
    assert!(notices(&a.drain_events()).is_empty());
    // Explicit APO unavailable with a free cable: N7 names the fallback cable once.
    a.settings.audio_input_mode = AudioInputMode::Apo;
    let win10 = InputFacts {
        windows_11: false,
        cable_installed: true,
        cable_free: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, win10);
    let n7 = notices(&a.drain_events());
    assert_eq!(n7.len(), 1, "{n7:?}");
    assert!(n7[0].contains("“APO for the microphone”"), "{n7:?}");
    assert!(n7[0].contains("Virtual cable"), "{n7:?}");
    // An unrelated reason moving does not repeat N7; returning to a running choice and back does.
    let mut moved = win10;
    moved.capture_registered = true;
    tell_input(&mut a, &AudioInputMode::Apo, moved);
    assert!(notices(&a.drain_events()).is_empty());
    tell_input(&mut a, &AudioInputMode::Apo, base_input_facts());
    let _ = a.drain_events();
    tell_input(&mut a, &AudioInputMode::Apo, moved);
    assert_eq!(notices(&a.drain_events()).len(), 1);
    // Auto never raises an input N7.
    tell_input(&mut a, &AudioInputMode::Auto, win10);
    assert!(notices(&a.drain_events()).is_empty());
}

#[cfg(windows)]
#[test]
fn the_input_tab_actions_save_choose_and_run_the_capture_only_helper() {
    let _guard = HELPER_TEST_LOCK.lock().expect("lock");
    APO_RUNS.lock().expect("lock").clear();
    let mut a = app(Some(UpgradeNotice::Checked));
    a.run_apo_helper = recording_runner;
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    a.settings.audio_input_mode = AudioInputMode::Auto;
    a.settings.audio_mode = AudioMode::Cable;
    tell(&mut a, resolved(&AudioMode::Cable, cable()));
    tell_input(&mut a, &AudioInputMode::Auto, base_input_facts());
    let mut state = a.settings_state();
    // Choosing the explicit input saves it, mirrors it in the open pane and tells the engine.
    a.handle_settings(
        &SettingsAction::SetAudioInputMode(AudioInputMode::Apo),
        &mut state,
    );
    assert_eq!(a.settings().audio_input_mode, AudioInputMode::Apo);
    assert_eq!(state.settings.audio_input_mode, AudioInputMode::Apo);
    assert!(
        engine
            .take_sent()
            .contains(&UiToAudio::SetAudioInputMode(AudioInputMode::Apo))
    );
    // Set up: register --capture-only --restart-audio, saved explicit apo on success, output
    // choice and render mode untouched.
    *APO_NEXT_RESULT.lock().expect("lock") = Some(crate::app::apo::ApoHelperResult::Changed);
    a.settings.audio_input_mode = AudioInputMode::Auto;
    a.handle_settings(&SettingsAction::InputApoSetUp, &mut state);
    assert!(a.apo_busy());
    wait_for_helper(&mut a);
    assert_eq!(a.settings().audio_input_mode, AudioInputMode::Apo);
    assert_eq!(a.settings().audio_mode, AudioMode::Cable);
    let runs = APO_RUNS.lock().expect("lock").clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].command, crate::app::apo::ApoCommand::Register);
    assert!(runs[0].capture_only);
    let args = runs[0].arguments();
    assert_eq!(args[0], "register");
    assert!(args.contains(&"--capture-only".to_owned()), "{args:?}");
    assert!(args.contains(&"--restart-audio".to_owned()), "{args:?}");
    let sent = engine.take_sent();
    assert!(
        sent.contains(&UiToAudio::SetAudioInputMode(AudioInputMode::Apo)),
        "{sent:?}"
    );
    assert!(sent.contains(&UiToAudio::RefreshApo), "{sent:?}");
    assert!(
        !sent.contains(&UiToAudio::SetAudioMode(AudioMode::Apo)),
        "the output mode is not changed by an input setup: {sent:?}"
    );
    // Repair: capture-only too, and no choice changes.
    APO_RUNS.lock().expect("lock").clear();
    *APO_NEXT_RESULT.lock().expect("lock") = Some(crate::app::apo::ApoHelperResult::Changed);
    a.settings.audio_input_mode = AudioInputMode::Auto;
    a.handle_settings(&SettingsAction::InputApoRepair, &mut state);
    wait_for_helper(&mut a);
    assert_eq!(a.settings().audio_input_mode, AudioInputMode::Auto);
    let runs = APO_RUNS.lock().expect("lock").clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].command, crate::app::apo::ApoCommand::Repair);
    let args = runs[0].arguments();
    assert_eq!(args[0], "repair");
    assert!(args.contains(&"--capture-only".to_owned()), "{args:?}");
    assert!(args.contains(&"--restart-audio".to_owned()), "{args:?}");
    // Remove: capture-only, disengages the engine briefly and leaves both choices alone.
    APO_RUNS.lock().expect("lock").clear();
    *APO_NEXT_RESULT.lock().expect("lock") = Some(crate::app::apo::ApoHelperResult::Changed);
    a.settings.audio_mode = AudioMode::Cable;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    let _ = engine.take_sent();
    a.handle_settings(&SettingsAction::InputApoRemove, &mut state);
    assert!(engine.take_sent().contains(&UiToAudio::DisengageApoInput));
    wait_for_helper(&mut a);
    assert_eq!(a.settings().audio_input_mode, AudioInputMode::Apo);
    assert_eq!(a.settings().audio_mode, AudioMode::Cable);
    let runs = APO_RUNS.lock().expect("lock").clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].command, crate::app::apo::ApoCommand::Remove);
    assert_eq!(
        runs[0].arguments(),
        ["remove", "--restart-audio", "--capture-only"]
    );
    let sent = engine.take_sent();
    assert!(sent.contains(&UiToAudio::RefreshApo), "{sent:?}");
    // A busy helper refuses input removal without sending anything.
    a.apo_busy = true;
    let _ = engine.take_sent();
    a.start_input_apo_remove();
    assert!(engine.take_sent().is_empty());
    a.apo_busy = false;
    // Details are pane state alone.
    a.handle_settings(
        &SettingsAction::ShowInputDetails(crossfx_core::audio_mode::InputEntry::Apo),
        &mut state,
    );
    assert_eq!(
        state.input_mode_details,
        Some(crossfx_core::audio_mode::InputEntry::Apo)
    );
    a.handle_settings(&SettingsAction::CloseInputModeDetails, &mut state);
    assert_eq!(state.input_mode_details, None);
    // Switching the sub-tab is pane state alone and closes an open Details dialog.
    state.mode_details = Some(Entry::Apo);
    a.handle_settings(
        &SettingsAction::SetAudioTab(crossfx_ui::dialogs::settings::AudioTab::Input),
        &mut state,
    );
    assert_eq!(
        state.experimental_audio_tab,
        crossfx_ui::dialogs::settings::AudioTab::Input
    );
    assert_eq!(state.mode_details, None);
}

#[cfg(windows)]
#[test]
fn the_capture_due_is_unknown_for_a_chosen_cable_that_is_not_there_and_empty_with_input_off() {
    let mut a = app(Some(UpgradeNotice::Checked));
    a.settings.audio_input_mode = AudioInputMode::Cable;
    a.settings.input_enabled = true;
    a.settings.power = true;
    let mut snap = capture_snapshot("none", "not_set_up", None);
    snap.endpoint = Some("{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}".to_owned());
    let no_cable = InputFacts {
        capture_registered: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Cable, no_cable);
    a.receive(AudioToUi::ApoMicrophone(Some(snap.clone())));
    assert_eq!(a.mic_apo_due(), None, "explicit cable without a cable");
    // Input off with a stale APO path: never due, no helper.
    a.settings.input_enabled = false;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    let apo = InputFacts {
        output_apo: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, apo);
    a.receive(AudioToUi::ApoMicrophone(Some(snap)));
    assert_eq!(a.mic_apo_due(), Some(String::new()), "processing off");
}

#[cfg(windows)]
#[test]
fn input_setup_from_a_cable_path_records_the_due_microphone_and_keeps_it_through_completion() {
    let _guard = HELPER_TEST_LOCK.lock().expect("lock");
    APO_RUNS.lock().expect("lock").clear();
    *APO_NEXT_RESULT.lock().expect("lock") = Some(crate::app::apo::ApoHelperResult::Changed);
    let mic_id = "{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}";
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let mut a = app(Some(UpgradeNotice::Checked));
    a.run_apo_helper = recording_runner;
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    a.settings.audio_mode = AudioMode::Apo;
    a.settings.audio_input_mode = AudioInputMode::Auto;
    a.settings.input_enabled = true;
    a.settings.power = true;
    let mut mode_facts = cable();
    mode_facts.apo.registered = true;
    mode_facts.apo.registration_present = true;
    tell(&mut a, resolved(&AudioMode::Apo, mode_facts));
    // Auto with a free cable runs on the cable, while the eligible microphone is not set up yet;
    // clicking the APO row starts InputApoSetUp from this cable path.
    let facts = InputFacts {
        cable_installed: true,
        cable_free: true,
        output_apo: true,
        selected: SelectedMicrophone::Eligible { registered: false },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, facts);
    let mut snap = capture_snapshot("cable", "disengaged", None);
    snap.endpoint = Some(mic_id.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(snap)));
    assert_eq!(
        a.mic_apo_due(),
        Some(String::new()),
        "cable path is not due"
    );
    let mut state = a.settings_state();
    a.handle_settings(&SettingsAction::InputApoSetUp, &mut state);
    assert!(a.apo_busy());
    assert_eq!(
        a.mic_apo_due(),
        Some(mic_guid.to_owned()),
        "the helper finds the selected microphone GUID while the path is still the cable"
    );
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some(mic_guid)
    );
    wait_for_helper(&mut a);
    assert_eq!(a.settings().audio_input_mode, AudioInputMode::Apo);
    assert_eq!(
        a.mic_apo_due(),
        Some(mic_guid.to_owned()),
        "completion keeps the due until the new resolution and snapshot confirm"
    );
    let runs = APO_RUNS.lock().expect("lock").clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0].arguments().first().map(String::as_str),
        Some("register")
    );
    assert!(runs[0].capture_only);
    // The new live resolution (explicit APO, registered) confirms the set-up.
    let registered = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: true },
        ..facts
    };
    tell_input(&mut a, &AudioInputMode::Apo, registered);
    assert!(
        !a.apo_completion_pending,
        "the APO path confirms the set-up"
    );
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    let mut live = capture_snapshot("apo", "engaged", None);
    live.endpoint = Some(mic_id.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(live)));
    assert!(!a.apo_completion_pending);
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
}

#[test]
fn startup_input_off_before_the_lane_attaches_preserves_the_stored_due() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    let stored = "{44444444-4444-4444-8444-444444444444}";
    let mut a = app(Some(UpgradeNotice::Checked));
    a.wake_capture_task = count_due_wake;
    a.settings.audio_mode = AudioMode::Apo;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    a.settings.input_enabled = true;
    a.settings.power = true;
    a.mode_record = crate::app::mode_record::ModeRecordWriter::hydrated(
        false,
        Some(crate::app::mode_record::ModeRecordSnapshot {
            audio_mode: "apo".to_owned(),
            effective: "apo".to_owned(),
            effective_at: 100,
            mic_apo_due: stored.to_owned(),
        }),
    );
    // Startup order: the engine resolves capture facts before the input lane has its device,
    // so it reports input_off with facts.input_enabled == false while the settings lane is on.
    let off = InputFacts {
        input_enabled: false,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, off);
    let mut snap = capture_snapshot("none", "input_off", None);
    snap.endpoint = Some(format!("{{0.0.1.00000000}}.{stored}"));
    a.receive(AudioToUi::ApoMicrophone(Some(snap)));
    assert_eq!(
        a.mic_apo_due(),
        None,
        "a startup input_off with the settings lane on is unknown, not an empty due"
    );
    assert_eq!(
        a.mode_record
            .last()
            .map(|record| record.mic_apo_due.as_str()),
        Some(stored),
        "the stored due is preserved"
    );
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
    // After the lane attaches the real resolution confirms the same due: no wake.
    let live = InputFacts {
        input_enabled: true,
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, live);
    assert_eq!(a.mic_apo_due(), Some(stored.to_owned()));
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[cfg(windows)]
#[test]
fn input_setup_completion_ignores_a_stale_resolution_and_keeps_the_due() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    let _guard = HELPER_TEST_LOCK.lock().expect("lock");
    APO_RUNS.lock().expect("lock").clear();
    *APO_NEXT_RESULT.lock().expect("lock") = Some(crate::app::apo::ApoHelperResult::Changed);
    if !PLATFORM.audio_modes {
        return;
    }
    DUE_WAKES.store(0, std::sync::atomic::Ordering::Relaxed);
    let mic_id = "{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}";
    let mic_guid = "{11111111-1111-4111-8111-111111111111}";
    let mut a = app(Some(UpgradeNotice::Checked));
    a.wake_capture_task = count_due_wake;
    a.run_apo_helper = recording_runner;
    let engine = FakeEngine::new();
    a.engine = Some(AudioLink::Fake(engine.clone()));
    a.settings.audio_mode = AudioMode::Auto;
    a.settings.audio_input_mode = AudioInputMode::Auto;
    a.settings.input_enabled = true;
    a.settings.power = true;
    let mut snap = capture_snapshot("cable", "disengaged", None);
    snap.endpoint = Some(mic_id.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(snap.clone())));
    let old_facts = InputFacts {
        cable_installed: true,
        cable_free: true,
        output_apo: false,
        selected: SelectedMicrophone::Eligible { registered: false },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, old_facts);
    let mut state = a.settings_state();
    a.handle_settings(&SettingsAction::InputApoSetUp, &mut state);
    wait_for_helper(&mut a);
    assert_eq!(a.settings().audio_input_mode, AudioInputMode::Apo);
    assert!(a.apo_completion_pending);
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    let wakes = DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed);
    // A stale resolution (the old choice Auto, no cable, non-APO output) arrives before the new
    // choice's resolution: it must not clear the completion hold or clear the due.
    let stale = InputFacts {
        cable_installed: false,
        cable_free: false,
        output_apo: false,
        selected: SelectedMicrophone::Eligible { registered: true },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Auto, stale);
    assert!(
        a.apo_completion_pending,
        "a stale resolution with the old choice must not clear the input completion"
    );
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), wakes);
    // The new explicit APO resolution arrives:
    let live_facts = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: true },
        ..base_input_facts()
    };
    tell_input(&mut a, &AudioInputMode::Apo, live_facts);
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    let mut live = capture_snapshot("apo", "engaged", None);
    live.endpoint = Some(mic_id.to_owned());
    a.receive(AudioToUi::ApoMicrophone(Some(live)));
    assert!(!a.apo_completion_pending);
    assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
    assert_eq!(DUE_WAKES.load(std::sync::atomic::Ordering::Relaxed), wakes);
}

#[cfg(windows)]
#[test]
fn a_cancelled_or_failed_input_setup_clears_the_hold_and_rewrites_the_due() {
    let _guard = HELPER_TEST_LOCK.lock().expect("lock");
    if !PLATFORM.audio_modes {
        return;
    }
    APO_RUNS.lock().expect("lock").clear();
    for result in [
        crate::app::apo::ApoHelperResult::Cancelled,
        crate::app::apo::ApoHelperResult::Failed(20),
    ] {
        *APO_NEXT_RESULT.lock().expect("lock") = Some(result.clone());
        let mic_id = "{0.0.1.00000000}.{11111111-1111-4111-8111-111111111111}";
        let mic_guid = "{11111111-1111-4111-8111-111111111111}";
        let mut a = app(Some(UpgradeNotice::Checked));
        a.run_apo_helper = recording_runner;
        let engine = FakeEngine::new();
        a.engine = Some(AudioLink::Fake(engine));
        a.settings.audio_mode = AudioMode::Auto;
        a.settings.audio_input_mode = AudioInputMode::Auto;
        a.settings.input_enabled = true;
        a.settings.power = true;
        a.mode_record = crate::app::mode_record::ModeRecordWriter::hydrated(
            false,
            Some(crate::app::mode_record::ModeRecordSnapshot {
                audio_mode: "auto".to_owned(),
                effective: "cable".to_owned(),
                effective_at: 100,
                mic_apo_due: mic_guid.to_owned(),
            }),
        );
        tell(&mut a, resolved(&AudioMode::Auto, ModeFacts::default()));
        let mut snap = capture_snapshot("cable", "disengaged", None);
        snap.endpoint = Some(mic_id.to_owned());
        a.receive(AudioToUi::ApoMicrophone(Some(snap)));
        let facts = InputFacts {
            cable_installed: true,
            cable_free: true,
            output_apo: false,
            selected: SelectedMicrophone::Eligible { registered: false },
            ..base_input_facts()
        };
        tell_input(&mut a, &AudioInputMode::Auto, facts);
        let mut state = a.settings_state();
        a.handle_settings(&SettingsAction::InputApoSetUp, &mut state);
        assert!(a.apo_input_setup);
        assert_eq!(a.mic_apo_due(), Some(mic_guid.to_owned()));
        wait_for_helper(&mut a);
        assert_eq!(a.settings().audio_input_mode, AudioInputMode::Auto);
        assert!(!a.apo_input_setup);
        assert!(!a.apo_completion_pending);
        assert!(!a.apo_input_completion);
        assert_eq!(
            a.mic_apo_due(),
            Some(String::new()),
            "{result:?}: a failed/cancelled input set-up must not leave the due armed"
        );
        assert_eq!(
            a.mode_record
                .last()
                .map(|record| record.mic_apo_due.as_str()),
            Some("")
        );
    }
}

/// A cable picked in the list, while the engine has the effect on the real microphone: the record
/// the helper registers by names that one, and the window says which one a reason is about.
#[test]
fn a_picked_cable_never_becomes_the_effects_microphone() {
    let _due_guard = DUE_TEST_LOCK.lock().expect("due lock");
    if !PLATFORM.audio_modes {
        return;
    }
    const CABLE: &str = "{0.0.1.00000000}.{22222222-2222-4222-8222-222222222222}";
    let mut snapshot = capture_snapshot("apo", "engaged", None);
    let real = snapshot.endpoint.clone().expect("a microphone");
    let due = crossfx_core::apo::canonical_endpoint_guid(&real).expect("an endpoint id");
    let mut a = app(Some(UpgradeNotice::Checked));
    a.settings.audio_mode = AudioMode::Apo;
    a.settings.audio_input_mode = AudioInputMode::Apo;
    a.settings.input_enabled = true;
    a.settings.power = true;
    a.state.devices = [
        (real.as_str(), "Line In (USB Audio)"),
        (CABLE, "CABLE Output"),
    ]
    .map(|(id, description)| crossfx_core::AudioDevice {
        id: 0,
        name: id.to_owned(),
        description: description.to_owned(),
        is_default: false,
        direction: crossfx_core::DeviceDirection::Input,
        form_factor: String::new(),
        is_virtual: id == CABLE,
    })
    .to_vec();
    tell(&mut a, resolved(&AudioMode::Apo, ModeFacts::default()));
    a.users_microphone = Some(CABLE.to_owned());
    let facts = |selected| InputFacts {
        output_apo: true,
        selected,
        ..base_input_facts()
    };
    tell_input(
        &mut a,
        &AudioInputMode::Apo,
        facts(SelectedMicrophone::Eligible { registered: true }),
    );
    a.receive(AudioToUi::ApoMicrophone(Some(snapshot.clone())));
    assert_eq!(a.mode_record.mic_apo_due(), due);

    tell_input(
        &mut a,
        &AudioInputMode::Apo,
        facts(SelectedMicrophone::Ineligible {
            reason: "ineligible",
        }),
    );
    snapshot.path = "none".to_owned();
    snapshot.state = "ineligible".to_owned();
    a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
    assert_eq!(a.mode_record.mic_apo_due(), due);
    let line = a
        .modes_pane()
        .input_status_line(&AudioInputMode::Apo, None)
        .expect("a status line");
    assert!(line.ends_with(": Line In (USB Audio)"), "{line}");
}

#[cfg(windows)]
mod effect_setup;

/// Two microphones on a PC with no cable, the first selected and impossible for the APO, which the
/// second is good for.
fn beside_a_microphone_without_the_apo(
    chosen: &AudioInputMode,
    output_apo: bool,
) -> (App, InputFacts) {
    use crossfx_core::DeviceDirection;
    use crossfx_core::microphone_fit::{MicrophoneFit, MicrophoneObstacle};
    let ids = ["built-in", "usb"];
    let facts = InputFacts {
        output_apo,
        selected: SelectedMicrophone::Ineligible {
            reason: "ineligible",
        },
        ..base_input_facts()
    };
    let mut a = app(Some(UpgradeNotice::Checked));
    a.settings.input_enabled = true;
    a.state.microphone_hidden = false;
    a.cable_missing = true;
    a.read_cable_missing = || true;
    a.state.devices = ids
        .map(|id| crossfx_core::AudioDevice {
            id: 0,
            name: id.to_owned(),
            description: format!("Microphone ({id})"),
            is_default: false,
            direction: DeviceDirection::Input,
            form_factor: String::new(),
            is_virtual: false,
        })
        .to_vec();
    a.settings.audio_input_mode = chosen.clone();
    let output = if output_apo {
        AudioMode::Apo
    } else {
        AudioMode::Auto
    };
    tell(&mut a, resolved(&output, ModeFacts::default()));
    tell_input(&mut a, chosen, facts);
    let mut snapshot = capture_snapshot("none", "ineligible", None);
    snapshot.endpoint = Some(ids[0].to_owned());
    // The engine's names and order are its own, and it knows of a cable the list leaves out.
    snapshot.microphones = [
        (ids[1], None),
        ("cable", Some(MicrophoneObstacle::Virtual)),
        (
            ids[0],
            Some(MicrophoneObstacle::Bus("SOUNDWIRE".to_owned())),
        ),
    ]
    .map(|(id, obstacle)| MicrophoneFit {
        endpoint: id.to_owned(),
        name: id.to_owned(),
        obstacle,
    })
    .to_vec();
    a.receive(AudioToUi::ApoMicrophone(Some(snapshot)));
    (a, facts)
}

#[test]
fn a_microphone_without_the_apo_is_marked_and_another_can_be_chosen_from_the_settings() {
    use crossfx_core::DeviceDirection;
    if !PLATFORM.audio_modes {
        return;
    }
    let ids = ["built-in", "usb"];
    let (mut a, facts) = beside_a_microphone_without_the_apo(&AudioInputMode::Auto, true);

    let marked = |a: &App, id: &str| {
        let marks = &a.state.microphones_without_apo;
        marks.iter().any(|marked| marked == id)
    };
    assert!(marked(&a, ids[0]) && !marked(&a, ids[1]));
    let pane = a.modes_pane();
    let verdict = pane.microphone_verdict().expect("a word on it");
    assert!(verdict.unfit);
    assert_eq!(
        verdict.text,
        "APO cannot be used on “Microphone (built-in)”."
    );
    let others: Vec<_> = pane.other_microphones();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0].name, "Microphone (usb)");
    // Without a cable the microphones used to be out of use here, the fitting one too: with the
    // choice left to CrossFX there was no way out.
    assert!(a.capture_microphone_pickable());
    assert!(!a.state.microphone_needs_cable);

    let mut settings = a.settings_state();
    a.handle_settings(
        &crossfx_ui::dialogs::settings::SettingsAction::PickMicrophone(ids[1].to_owned()),
        &mut settings,
    );
    assert_eq!(a.settings.device_name(DeviceDirection::Input), ids[1]);
    assert_eq!(a.state.selection(DeviceDirection::Input), Some(1));
    // Unplugged between the drawing and the click: nothing changes.
    a.pick_microphone("gone");
    assert_eq!(a.settings.device_name(DeviceDirection::Input), ids[1]);

    // Through a cable any microphone will do, and none is marked.
    a.set_audio_input_mode(AudioInputMode::Cable);
    tell_input(&mut a, &AudioInputMode::Cable, facts);
    assert!(a.state.microphones_without_apo.is_empty());
}

/// The output is not the APO's, so with no cable the microphone goes nowhere: the link to another
/// microphone chose nothing and asked for a cable.
#[test]
fn another_microphone_for_the_apo_brings_the_apo_with_it() {
    use crossfx_core::DeviceDirection;
    if !PLATFORM.audio_modes {
        return;
    }
    for chosen in [AudioInputMode::Auto, AudioInputMode::Cable] {
        let (mut a, _) = beside_a_microphone_without_the_apo(&chosen, false);
        let engine = crate::audio_link::FakeEngine::new();
        a.engine = Some(crate::audio_link::AudioLink::Fake(engine.clone()));
        let verdict = a.modes_pane().microphone_verdict();
        assert!(verdict.is_some_and(|it| it.unfit), "the link is drawn");
        assert!(!a.capture_microphone_pickable());
        let mut settings = a.settings_state();
        a.handle_settings(
            &crossfx_ui::dialogs::settings::SettingsAction::PickMicrophone("usb".to_owned()),
            &mut settings,
        );
        assert_eq!(a.settings.device_name(DeviceDirection::Input), "usb");
        assert_eq!(a.settings.audio_input_mode, AudioInputMode::Apo);
        assert_eq!(settings.settings.audio_input_mode, AudioInputMode::Apo);
        let sent = engine.take_sent();
        let at = |wanted: &UiToAudio| sent.iter().position(|it| it == wanted);
        let mode = at(&UiToAudio::SetAudioInputMode(AudioInputMode::Apo));
        let pick = at(&UiToAudio::SelectDevice {
            node_name: "usb".to_owned(),
            direction: DeviceDirection::Input,
        });
        assert!(mode.is_some() && mode < pick, "{sent:?}");
        assert_eq!(a.state.notification, None, "no word of a cable");
    }
}

/// `auto` with the output in the APO mode and no cable: "Off" in the microphones' list, and back.
#[test]
fn a_microphone_switched_off_in_the_apo_mode_is_switched_on_from_the_list() {
    use crossfx_core::DeviceDirection;
    if !PLATFORM.audio_modes {
        return;
    }
    let (mut a, facts) = beside_a_microphone_without_the_apo(&AudioInputMode::Auto, true);
    a.detach_lane(DeviceDirection::Input);
    let off = InputFacts {
        input_enabled: false,
        ..facts
    };
    tell_input(&mut a, &AudioInputMode::Auto, off);
    assert!(!a.settings.input_enabled);
    assert!(!a.state.microphone_needs_cable, "the list is not grey");
    a.select_device(1, DeviceDirection::Input);
    assert!(a.settings.input_enabled);
    assert_eq!(a.state.selection(DeviceDirection::Input), Some(1));
    assert_eq!(a.state.notification, None);
}
