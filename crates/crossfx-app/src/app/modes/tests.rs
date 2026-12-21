//! The sound mode in the controller (S3): `--status`'s `audio_mode` and `apo`, the text lines,
//! `--watch`'s `audio_mode` event and `--audio-mode` (T-A11's 1.1.0 rows), and the notices N7,
//! E3 and A9 (T-A6's A9 rows at the controller, D34).

#[cfg(windows)]
use crossfx_audio::APO_ORIGINAL_FXSOUND_RUNNING;
#[cfg(windows)]
use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::{
    ApoFacts, CrossfxDriverFacts, DriverState, Edition, ModeFacts, Resolution, UpgradeNotice,
    resolve,
};
use crossfx_core::messages::{AudioToUi, UiToAudio};
use crossfx_core::{AudioMode, PLATFORM};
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
        assert_eq!(object.len(), 10);
        for key in [
            "default_on",
            "fresh",
            "heartbeat",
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
    moved.other_driver = Some(DriverState::DisabledDevice);
    tell(&mut a, resolved(&AudioMode::FxsoundCrossfx, moved));
    assert!(notices(&a.drain_events()).is_empty());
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
          cable”. To go back, choose it in Settings > Experimental > Audio mode."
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

static HELPER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static APO_RUNS: std::sync::Mutex<Vec<crate::app::apo::ApoHelperRequest>> =
    std::sync::Mutex::new(Vec::new());
static APO_NEXT_RESULT: std::sync::Mutex<Option<crate::app::apo::ApoHelperResult>> =
    std::sync::Mutex::new(None);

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
    assert!(engine.take_sent().contains(&UiToAudio::DisengageApo));
    wait_for_helper(&mut a);
    let runs = APO_RUNS.lock().expect("lock").clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].command, crate::app::apo::ApoCommand::Remove);
    assert_eq!(runs[0].arguments(), ["remove", "--restart-audio"]);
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
    let mut a = app(Some(UpgradeNotice::Checked));
    a.mode_record = crate::app::mode_record::ModeRecordWriter::hydrated(
        false,
        Some(crate::app::mode_record::ModeRecordSnapshot {
            audio_mode: "auto".to_owned(),
            effective: "cable".to_owned(),
            effective_at: 111,
        }),
    );
    a.set_audio_mode(AudioMode::Cable);
    assert_eq!(
        a.mode_record.last(),
        Some(&crate::app::mode_record::ModeRecordSnapshot {
            audio_mode: "cable".to_owned(),
            effective: "cable".to_owned(),
            effective_at: 111,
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
    // Busy: start_apo_remove returns before any DisengageApo or helper run.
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
        "a busy click must not send DisengageApo or refresh anything"
    );
    assert!(a.apo_busy());
    // Spawn failure: no DisengageApo is sent, RefreshApo and the saved mode restore are.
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
    assert!(!sent.contains(&UiToAudio::DisengageApo), "{sent:?}");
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
        command: crate::app::apo::ApoCommand::Remove,
        select_on_success: false,
        restore_engine_mode: true,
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
