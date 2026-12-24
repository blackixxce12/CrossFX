use super::*;
use crate::audio_link::{AudioLink, FakeEngine};
use crate::notify::{Message, Notifier, Sink};
use crossfx_core::PLATFORM;
use crossfx_core::enhancers::{
    EffectFacts, EffectLanes, Kind, MicrophoneFacts, OutputFacts, Spatial, VoiceClarity,
};
use crossfx_core::messages::AudioToUi;
use crossfx_core::silent_output::{Levels, Silence};
use crossfx_ui::dialogs::settings::SettingsAction;
use crossfx_ui::state::UiAction;

const SPEAKERS: &str = "Speakers (Realtek(R) Audio)";
const MUTED: &str = "No sound: Speakers (Realtek(R) Audio) is muted in Windows.";
const ZERO: &str = "No sound: Speakers (Realtek(R) Audio) is at 0% in Windows.";

struct Delivered(crossbeam_channel::Sender<String>);

impl Sink for Delivered {
    fn deliver(&mut self, message: &Message, _: Option<u32>) -> Option<u32> {
        let _ = self.0.send(message.body.clone());
        Some(1)
    }
}

/// An application in the tray, and a look at what the desktop was sent since the last look.
fn in_the_tray() -> (App, impl Fn(&App) -> Vec<String>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut app = App::headless_for_tests();
    app.notifier = Notifier::with_sink(false, Delivered(tx));
    app.runs_in_the_tray();
    let sent = move |app: &App| {
        assert!(app.notifier.notify(Message::new("marker")));
        std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(5)).ok())
            .take_while(|body| body != "marker")
            .collect()
    };
    (app, sent)
}

/// `label`'s levels, and the silence the engine found there, `found` by the lane or made since.
fn output(label: &str, muted: bool, percent: u8, found: Option<bool>) -> Option<RealOutput> {
    let levels = Levels { muted, percent };
    Some(RealOutput {
        device: format!("id of {label}"),
        label: label.to_owned(),
        levels: Some(levels),
        silence: found.and_then(|found| {
            Some(Silence {
                why: levels.silent()?,
                found,
            })
        }),
        audible: levels.silent().is_none(),
        quiet: quiet_output::Quiet::default(),
    })
}

/// The engine says so, and the application's next poll.
fn hear(app: &mut App, output: Option<RealOutput>) {
    app.receive(AudioToUi::RealOutput(output));
    app.poll_audio();
}

fn up(app: &App) -> Option<&str> {
    app.state.notification.as_deref()
}

fn told(app: &App) -> &[String] {
    &app.settings.device_notices
}

#[test]
fn a_device_found_silent_is_told_on_the_desktop_at_once_and_stands_in_the_window() {
    let (mut app, sent) = in_the_tray();
    // Whatever the power says.
    app.state.power = false;
    // The owner's speakers after the original FxSound: muted and at 0 %.
    hear(&mut app, output(SPEAKERS, true, 0, None));
    assert!(sent(&app).is_empty());
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    assert_eq!(sent(&app), [MUTED]);
    assert_eq!(told(&app), [format!("silent:{SPEAKERS}")]);
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    assert!(sent(&app).is_empty(), "once");

    app.set_window_shown(true);
    assert_eq!(up(&app), Some(MUTED));
    let link = NoticeLink::WindowsSettings(format!("id of {SPEAKERS}"));
    assert_eq!(app.state.notice_link, Some(link.clone()));
    // It stands: gone after its four seconds, and back.
    app.poll_audio_at(Instant::now() + NOTICE_LIFETIME);
    assert_eq!(up(&app), Some(MUTED));
    let events = app.drain_events();
    let notices = events
        .iter()
        .filter(|event| matches!(event, AppEvent::Notice { .. }))
        .count();
    assert_eq!(notices, 1, "the stream hears of it once: {events:?}");
    // Its button, and nothing else, asks for the device's own page.
    assert_eq!(app.device_notices.pages_for_tests, Some(Vec::new()));
    app.handle(&[UiAction::OpenNoticeLink(link)]);
    assert_eq!(
        app.device_notices.pages_for_tests,
        Some(vec![(format!("id of {SPEAKERS}"), DeviceDirection::Output)])
    );

    // Unmuted, and still at 0 %: the other text. Turned up: gone, and forgotten.
    hear(&mut app, output(SPEAKERS, false, 0, Some(true)));
    assert_eq!(up(&app), Some(ZERO));
    hear(&mut app, output(SPEAKERS, false, 40, None));
    assert_eq!(up(&app), None);
    assert!(told(&app).is_empty());
    assert!(sent(&app).is_empty());
    // Found silent again in the same run: told again.
    app.set_window_shown(false);
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    assert_eq!(sent(&app), [MUTED]);
}

#[test]
fn a_mute_made_while_the_lane_plays_is_the_windows_to_say() {
    let (mut app, sent) = in_the_tray();
    hear(&mut app, output(SPEAKERS, true, 60, Some(false)));
    assert!(sent(&app).is_empty() && told(&app).is_empty());
    assert_eq!(up(&app), None);
    app.set_window_shown(true);
    assert_eq!(up(&app), Some(MUTED));
    assert_eq!(told(&app), [format!("silent:{SPEAKERS}")]);

    // With the window open it comes up at once.
    let (mut app, sent) = in_the_tray();
    app.set_window_shown(true);
    hear(&mut app, output(SPEAKERS, true, 60, Some(false)));
    assert_eq!(up(&app), Some(MUTED));
    assert!(sent(&app).is_empty());
}

#[test]
fn with_notifications_hidden_a_silence_waits_for_the_window_through_a_lane_restart() {
    let (mut app, _sent) = in_the_tray();
    app.notifier.set_hidden(true);
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    assert!(told(&app).is_empty(), "nothing was shown");
    // The PC sleeps and wakes.
    hear(&mut app, None);
    hear(&mut app, output(SPEAKERS, true, 0, None));
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    app.set_window_shown(true);
    assert_eq!(up(&app), Some(MUTED));
    assert_eq!(told(&app), [format!("silent:{SPEAKERS}")]);
}

#[test]
fn every_silence_is_an_event_of_its_own() {
    let (mut app, _sent) = in_the_tray();
    app.set_window_shown(true);
    let _ = app.drain_events();
    for _ in 0..2 {
        hear(&mut app, output(SPEAKERS, true, 60, Some(false)));
        // Back up after its four seconds: the same one.
        app.poll_audio_at(Instant::now() + NOTICE_LIFETIME);
        assert_eq!(up(&app), Some(MUTED));
        hear(&mut app, output(SPEAKERS, false, 60, None));
    }
    let notices: Vec<AppEvent> = app
        .drain_events()
        .into_iter()
        .filter(|event| matches!(event, AppEvent::Notice { .. }))
        .collect();
    let muted = AppEvent::Notice {
        message: MUTED.to_owned(),
    };
    assert_eq!(notices, vec![muted; 2]);
}

#[test]
fn a_silence_told_before_is_not_told_at_the_next_start_until_the_device_was_heard() {
    let (mut app, sent) = in_the_tray();
    app.settings.device_notices = vec![format!("silent:{SPEAKERS}"), "later:X".to_owned()];
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    app.set_window_shown(true);
    assert_eq!(up(&app), None);
    assert!(sent(&app).is_empty());
    // Another device is another silence.
    hear(&mut app, None);
    hear(&mut app, output("Headphones", false, 0, Some(true)));
    assert_eq!(up(&app), Some("No sound: Headphones is at 0% in Windows."));
    // The lane moves: that one's notice goes with it.
    hear(&mut app, output(SPEAKERS, false, 30, None));
    assert_eq!(up(&app), None);
    assert_eq!(told(&app), ["later:X", "silent:Headphones"]);
    hear(&mut app, output(SPEAKERS, true, 30, Some(false)));
    assert_eq!(up(&app), Some(MUTED));
    hear(&mut app, None);
    assert_eq!(up(&app), None, "the lane stopped");
}

#[test]
fn a_closed_notice_stays_away_for_as_long_as_the_silence_does() {
    let (mut app, _sent) = in_the_tray();
    app.set_window_shown(true);
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    app.handle(&[UiAction::DismissNotice]);
    app.poll_audio();
    app.set_window_shown(false);
    app.set_window_shown(true);
    hear(&mut app, output(SPEAKERS, false, 0, Some(true)));
    assert_eq!(up(&app), None);
    hear(&mut app, output(SPEAKERS, false, 10, None));
    hear(&mut app, output(SPEAKERS, true, 10, Some(false)));
    assert_eq!(up(&app), Some(MUTED), "heard in between");
}

#[test]
fn another_notice_goes_before_the_silent_devices_and_is_not_taken_down_with_it() {
    let (mut app, _sent) = in_the_tray();
    app.set_window_shown(true);
    app.raise_notice("another");
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    assert_eq!(up(&app), Some("another"));
    app.poll_audio_at(Instant::now() + NOTICE_LIFETIME);
    assert_eq!(up(&app), Some(MUTED));
    app.raise_notice("another");
    hear(&mut app, output(SPEAKERS, false, 10, None));
    assert_eq!(up(&app), Some("another"));
}

// ---- the devices' effects ----------------------------------------------------------------------

const SONIC: Spatial = Spatial::On(Some("Windows Sonic for Headphones"));

/// Spatial sound `real` and `virtual_device`, and the microphone taken `raw` with Voice Clarity on.
fn effects(real: Spatial, virtual_device: Spatial, raw: bool) -> DeviceEffects {
    let output = |id: &str, label: &str, spatial| OutputFacts {
        id: id.to_owned(),
        label: label.to_owned(),
        spatial: Some(spatial),
        kinds: Some(vec![Kind::of(7), Kind::of(15)]),
        products: vec!["Dolby".to_owned()],
        ..OutputFacts::default()
    };
    DeviceEffects {
        // Read after whatever was asked for.
        answers: u64::MAX,
        facts: Some(EffectFacts {
            outputs: vec![
                output("r", "Speakers", real),
                output("v", "FxSound Speakers", virtual_device),
            ],
            microphones: vec![MicrophoneFacts {
                id: "m".to_owned(),
                label: "Microphone".to_owned(),
                voice_clarity: Some(VoiceClarity::Enabled),
                program: None,
            }],
        }),
        lanes: EffectLanes {
            output_runs: true,
            real: Some("r".to_owned()),
            virtual_output: Some("v".to_owned()),
            virtual_channels: Some(2),
            input_runs: true,
            microphone: Some("m".to_owned()),
            raw: Some(raw),
            cable: None,
        },
    }
}

/// An application with the power and the noise reduction on, its window in front, and the two
/// lanes running since `start`.
fn in_front(effects: DeviceEffects, start: Instant) -> App {
    let mut app = App::headless_for_tests();
    app.state.power = true;
    app.input_params.rnnoise = true;
    app.set_window_shown(true);
    app.set_window_focused(true);
    app.device_effects_heard(effects, start);
    app
}

#[test]
fn an_effect_that_works_twice_is_told_once_a_run_after_ten_seconds_in_front() {
    let start = Instant::now();
    let due = start + LANE_RUN;
    let mut app = in_front(effects(SONIC, SONIC, false), start);
    let text = "Spatial sound is on at both Speakers and FxSound Speakers. Switch it off at \
                FxSound Speakers.";
    app.poll_audio_at(due - Duration::from_millis(1));
    assert_eq!(up(&app), None);
    assert_eq!(app.next_deadline(), Some(due));
    // Not while the window is behind others, covered, out of sight, or says something else.
    app.set_window_focused(false);
    app.poll_audio_at(due);
    app.set_window_focused(true);
    app.set_view_covered(true);
    app.poll_audio_at(due);
    app.set_view_covered(false);
    app.set_window_minimised(true);
    app.poll_audio_at(due);
    assert!(up(&app).is_none() && told(&app).is_empty());
    app.set_window_minimised(false);
    app.set_window_focused(true);
    app.raise_notice("another");
    app.poll_audio_at(start);
    assert_eq!(up(&app), Some("another"));
    app.state.dismiss_notification();

    app.poll_audio_at(due);
    assert_eq!(up(&app), Some(text));
    assert_eq!(app.state.notice_link, Some(NoticeLink::DeviceEffects));
    assert_eq!(told(&app), ["spatial_twice:Speakers"], "shown is asked");
    // Up for twelve seconds, and nothing more in this run: the microphone's waits for the next.
    app.poll_audio_at(due + EFFECT_NOTICE - Duration::from_millis(1));
    assert_eq!(up(&app), Some(text));
    app.poll_audio_at(due + EFFECT_NOTICE);
    assert_eq!(up(&app), None);

    let kept = app.settings.device_notices.clone();
    let mut app = in_front(effects(SONIC, SONIC, false), start);
    app.settings.device_notices = kept;
    app.poll_audio_at(due);
    assert_eq!(
        up(&app),
        Some(
            "Windows reports Voice Clarity on for the microphone Microphone, so the voice may be \
             cleaned twice. Switch Voice Clarity off for it."
        )
    );
    assert_eq!(
        told(&app),
        ["spatial_twice:Speakers", "voice_twice:Microphone"]
    );
    // Its button takes it down; the window opens the dialog.
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::DeviceEffects)]);
    assert_eq!(up(&app), None);
}

#[test]
fn the_notice_speaks_only_from_effects_read_since_the_window_came_to_the_front() {
    let start = Instant::now();
    let due = start + LANE_RUN;
    let read = |answers, virtual_device| DeviceEffects {
        answers,
        ..effects(SONIC, virtual_device, true)
    };
    let asked = |engine: &FakeEngine| -> Vec<u64> {
        let sent = engine.take_sent().into_iter();
        sent.filter_map(|message| match message {
            UiToAudio::ReadDeviceEffects(read) => Some(read),
            _ => None,
        })
        .collect()
    };
    // Read at the login, hours ago.
    let mut app = in_front(read(0, SONIC), start);
    let engine = FakeEngine::new();
    app.engine = Some(AudioLink::Fake(engine.clone()));
    app.poll_audio_at(due);
    app.poll_audio_at(due);
    assert_eq!(asked(&engine), [1], "one read, and no polling");
    assert_eq!(app.next_deadline(), None, "the answer wakes it");
    assert_eq!(up(&app), None);
    // Switched off at one of them since: nothing is said, and nothing is used up.
    app.device_effects_heard(read(1, Spatial::Off), due);
    app.poll_audio_at(due);
    assert!(up(&app).is_none() && told(&app).is_empty());

    // On again. The user goes to Windows' settings before the answer is here: it is asked anew.
    app.device_effects_heard(read(1, SONIC), due);
    app.poll_audio_at(due);
    assert_eq!(asked(&engine), [2]);
    app.set_window_focused(false);
    app.device_effects_heard(read(2, SONIC), due);
    app.set_window_focused(true);
    app.poll_audio_at(due);
    assert_eq!(up(&app), None);
    assert_eq!(asked(&engine), [3]);
    app.device_effects_heard(read(3, SONIC), due);
    assert_eq!(app.next_deadline(), Some(due));
    app.poll_audio_at(due);
    assert!(up(&app).is_some());
    assert_eq!(told(&app), ["spatial_twice:Speakers"]);
}

#[test]
fn a_refused_save_is_told_first_and_the_effects_notice_after_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "not = = toml").expect("write");
    crossfx_core::held::left_unread(&path, "");
    let start = Instant::now();
    let due = start + LANE_RUN;
    let mut app = in_front(effects(SONIC, SONIC, true), start);
    app.settings_file = Some(path.clone());
    app.poll_audio_at(due);
    assert!(up(&app).is_some_and(|text| text.starts_with("Your changes are not saved")));
    assert_eq!(app.state.notice_link, None);
    app.state.dismiss_notification();
    app.poll_audio_at(due);
    crossfx_core::held::read_after_all(&path);
    assert!(up(&app).is_some_and(|text| text.starts_with("Spatial sound is on at both")));
    assert_eq!(app.state.notice_link, Some(NoticeLink::DeviceEffects));
    assert_eq!(told(&app), ["spatial_twice:Speakers"]);
}

#[test]
fn a_lane_that_moves_starts_its_ten_seconds_again_and_a_silent_device_goes_first() {
    let start = Instant::now();
    let due = start + LANE_RUN;
    let mut app = in_front(effects(SONIC, SONIC, true), start);
    let mut moved = effects(SONIC, SONIC, true);
    moved.lanes.real = Some("h".to_owned());
    app.device_effects_heard(moved, start + Duration::from_secs(5));
    app.device_effects_heard(effects(SONIC, SONIC, true), start + Duration::from_secs(6));
    app.poll_audio_at(due);
    assert_eq!(up(&app), None);
    hear(&mut app, output(SPEAKERS, true, 0, Some(true)));
    app.poll_audio_at(due + Duration::from_secs(20));
    assert_eq!(up(&app), Some(MUTED));
    hear(&mut app, None);
    app.poll_audio_at(due + Duration::from_secs(20));
    assert!(up(&app).is_some_and(|text| text.starts_with("Spatial sound is on at both")));
}

#[test]
fn facts_and_remarks_raise_no_notice_and_the_desktop_never_hears_of_an_effect() {
    let late = Instant::now() + Duration::from_secs(60);
    for quiet in [
        effects(Spatial::Off, Spatial::Off, true),
        effects(Spatial::Off, SONIC, true),
        effects(SONIC, Spatial::Off, true),
    ] {
        let mut app = in_front(quiet, Instant::now());
        app.poll_audio_at(late);
        assert_eq!(up(&app), None);
        assert!(!app.device_effect_findings().is_empty());
        assert!(told(&app).is_empty());
    }
    let mut app = in_front(effects(SONIC, SONIC, false), Instant::now());
    app.state.power = false;
    app.poll_audio_at(late);
    assert_eq!(up(&app), None, "the power off");

    let (mut app, sent) = in_the_tray();
    app.state.power = true;
    app.device_effects_heard(effects(SONIC, SONIC, false), Instant::now());
    app.poll_audio_at(late);
    assert!(sent(&app).is_empty() && told(&app).is_empty());
}

#[test]
fn the_dialog_reads_the_effects_as_it_comes_to_the_front_and_keeps_what_the_user_keeps() {
    let mut app = in_front(effects(SONIC, SONIC, true), Instant::now());
    let engine = FakeEngine::new();
    app.engine = Some(AudioLink::Fake(engine.clone()));
    for (in_front, read) in [
        (true, Some(1)),
        (true, None),
        (false, None),
        (true, Some(2)),
    ] {
        app.device_effects_in_front(in_front);
        let read: Vec<_> = read.map(UiToAudio::ReadDeviceEffects).into_iter().collect();
        assert_eq!(engine.take_sent(), read);
    }

    let mut state = app.settings_state();
    app.handle_settings(&SettingsAction::ShowDeviceEffects, &mut state);
    app.refresh_settings_state(&mut state);
    assert!(state.device_effects_open);
    let shown = state.device_effects.findings[0].clone();
    assert!(!shown.kept);
    app.handle_settings(
        &SettingsAction::KeepDeviceEffect(shown.finding.clone()),
        &mut state,
    );
    assert!(state.device_effects.findings[0].kept);
    assert_eq!(
        told(&app),
        ["spatial_twice:Speakers", "spatial_twice_kept:Speakers"]
    );
    app.handle_settings(
        &SettingsAction::OpenWindowsSettings("m".to_owned(), DeviceDirection::Input),
        &mut state,
    );
    assert_eq!(
        app.device_notices.pages_for_tests,
        Some(vec![("m".to_owned(), DeviceDirection::Input)])
    );
    app.handle_settings(&SettingsAction::CloseDeviceEffects, &mut state);
    assert!(!state.device_effects_open);
}

#[test]
fn the_status_gives_the_real_outputs_levels_and_the_devices_effects() {
    let status = |app: &App| -> serde_json::Value {
        serde_json::from_str(&crate::commands::status_json(app)).expect("JSON")
    };
    let mut app = in_front(effects(SONIC, SONIC, false), Instant::now());
    hear(&mut app, output(SPEAKERS, true, 0, None));
    let json = status(&app);
    if !PLATFORM.device_effects {
        assert!(json["real_output"].is_null() && json["device_effects"].is_null());
        return;
    }
    assert_eq!(
        json["real_output"],
        serde_json::json!({
            "name": SPEAKERS, "id": format!("id of {SPEAKERS}"), "muted": true, "percent": 0,
            "quiet": false
        })
    );
    let effects = &json["device_effects"];
    assert_eq!(
        effects["outputs"][0],
        serde_json::json!({
            "name": "Speakers", "id": "r", "role": "real",
            "spatial": "Windows Sonic for Headphones",
            "kinds": ["loudness_equalizer", "speaker_protection"], "products": ["Dolby"],
            "enhancements_disabled": null, "program": null
        })
    );
    assert_eq!(
        effects["microphones"],
        serde_json::json!([{
            "name": "Microphone", "id": "m", "role": "chosen", "voice_clarity": "enabled",
            "raw": false, "program": null
        }])
    );
    assert_eq!(
        effects["findings"][0],
        serde_json::json!({ "id": "spatial_twice", "device": "Speakers", "asked": false })
    );
    let text = crate::commands::status_report(&app);
    for line in [
        "real_output: Speakers (Realtek(R) Audio) is muted in Windows",
        "device_effects: spatial_twice Speakers",
        "device_effects: voice_twice Microphone",
    ] {
        assert!(text.lines().any(|found| found == line), "{line} in {text}");
    }

    // Levels that are not known, and a device that can be heard, have no line of their own.
    let unknown = output(SPEAKERS, true, 0, None).map(|output| RealOutput {
        levels: None,
        ..output
    });
    for (heard, muted) in [
        (unknown, serde_json::Value::Null),
        (output(SPEAKERS, false, 7, None), false.into()),
    ] {
        hear(&mut app, heard);
        assert_eq!(status(&app)["real_output"]["muted"], muted);
        assert!(!crate::commands::status_report(&app).contains("real_output:"));
    }
    hear(&mut app, low(SPEAKERS, 20, None));
    assert_eq!(status(&app)["real_output"]["quiet"], true);
    let line = format!("real_output: {SPEAKERS} is at 20 %: it is quieter than Windows shows");
    assert!(crate::commands::status_report(&app).contains(&line));
    let nothing = App::headless_for_tests();
    let json = status(&nothing);
    assert!(json["real_output"].is_null() && json["device_effects"].is_null());
}

/// `label` at `percent`, low, as the lane `found` it or somebody made it.
fn low(label: &str, percent: u8, found: Option<quiet_output::Found>) -> Option<RealOutput> {
    output(label, false, percent, None).map(|output| RealOutput {
        quiet: quiet_output::Quiet {
            low: percent < quiet_output::LOW_BELOW,
            by_hand: false,
            kept: percent >= quiet_output::LOW_BELOW,
            room: Some(percent < 100),
            bypassed: false,
            tell: found,
            enough: percent >= quiet_output::LOW_BELOW,
        },
        ..output
    })
}

fn quiet_text(percent: u8) -> String {
    format!("It is quieter than Windows shows: {SPEAKERS} is at {percent}%.")
}

#[test]
fn a_low_device_is_told_once_with_its_two_buttons() {
    use quiet_output::Found;
    let (mut app, sent) = in_the_tray();
    let id = format!("id of {SPEAKERS}");
    hear(&mut app, low(SPEAKERS, 20, None));
    assert!(sent(&app).is_empty());
    hear(&mut app, low(SPEAKERS, 20, Some(Found::ByTheLane)));
    assert_eq!(sent(&app), [quiet_text(20)]);
    assert_eq!(told(&app), [format!("quiet:{SPEAKERS}")]);
    app.set_window_shown(true);
    assert_eq!(up(&app), Some(quiet_text(20).as_str()));
    let link = app.state.notice_link.clone().expect("a button");
    assert_eq!(link, NoticeLink::Level(id.clone()));
    let second = link.second().expect("and another");
    // Turned up a little: the notice says so, and it is no new event.
    app.drain_events();
    hear(&mut app, low(SPEAKERS, 30, Some(Found::ByTheLane)));
    assert_eq!(up(&app), Some(quiet_text(30).as_str()));
    assert!(app.drain_events().is_empty());

    // "Leave it": gone, and remembered for the device.
    app.handle(&[UiAction::OpenNoticeLink(second)]);
    assert_eq!(up(&app), None);
    assert_eq!(app.settings.quiet_devices, [id]);
    app.settings.device_notices.clear();
    hear(&mut app, None);
    hear(&mut app, low(SPEAKERS, 30, Some(Found::ByTheLane)));
    assert_eq!(up(&app), None);
    // Until its level is 50 % or more.
    hear(&mut app, low(SPEAKERS, 50, None));
    assert!(app.settings.quiet_devices.is_empty());
    hear(&mut app, low(SPEAKERS, 20, Some(Found::TurnedDown)));
    assert_eq!(up(&app), Some(quiet_text(20).as_str()));
    // Closed: it stays away.
    app.handle(&[UiAction::DismissNotice]);
    hear(&mut app, low(SPEAKERS, 21, Some(Found::TurnedDown)));
    assert_eq!(up(&app), None);
    assert!(sent(&app).is_empty());
}

#[test]
fn a_headset_crossfx_cannot_level_has_windows_settings_offered_instead() {
    let mut app = App::headless_for_tests();
    app.set_window_shown(true);
    let mut headset = low(SPEAKERS, 20, Some(quiet_output::Found::ByTheLane));
    if let Some(headset) = headset.as_mut() {
        headset.quiet.by_hand = true;
    }
    hear(&mut app, headset);
    assert_eq!(up(&app), Some(quiet_text(20).as_str()));
    let id = format!("id of {SPEAKERS}");
    let link = app.state.notice_link.clone().expect("a button");
    assert_eq!(link, NoticeLink::LevelByHand(id.clone()));
    assert_eq!(link.second(), Some(NoticeLink::LeaveQuiet(id)));
    assert!(app.quiet_output_row(Instant::now()).by_hand);
}

#[test]
fn level_is_asked_of_the_engine_and_what_came_of_it_is_said() {
    let mut app = App::headless_for_tests();
    app.engine = Some(AudioLink::Fake(FakeEngine::default()));
    app.set_window_shown(true);
    assert_eq!(app.quiet_output_row(Instant::now()).level, None);
    hear(
        &mut app,
        low(SPEAKERS, 20, Some(quiet_output::Found::ByTheLane)),
    );
    let id = format!("id of {SPEAKERS}");
    let row = app.quiet_output_row(Instant::now());
    assert_eq!((row.text, row.level), (quiet_text(20), Some(id.clone())));
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::Level(id.clone()))]);
    assert_eq!(up(&app), None);
    let asked = |app: &App| match &app.engine {
        Some(AudioLink::Fake(engine)) => engine
            .take_sent()
            .iter()
            .filter(|message| **message == UiToAudio::LevelOutput(id.clone()))
            .count(),
        _ => 0,
    };
    assert_eq!(asked(&app), 1);

    for (outcome, said, offered) in [
        (Levelled::InUse, "Another program plays straight to", true),
        (Levelled::TooQuiet, "does not go low enough", true),
        (Levelled::Failed, "could not be changed", true),
        (Levelled::Done, "CrossFX keeps the volume of", false),
    ] {
        if outcome == Levelled::Done {
            hear(&mut app, low(SPEAKERS, 100, None));
        }
        app.receive(AudioToUi::Levelled {
            label: SPEAKERS.to_owned(),
            outcome,
        });
        assert!(
            up(&app).is_some_and(|up| up.contains(said)),
            "{:?}",
            up(&app)
        );
        let now = Instant::now();
        let row = app.quiet_output_row(now);
        assert!(row.text.contains(said) && row.level == Some(id.clone()));
        assert_eq!(row.kept, !offered, "Stop in the place of Level");
        let later = app.quiet_output_row(now + LEVELLED_ROW);
        assert_eq!(later.text == quiet_text(20), offered);
    }
    assert!(told(&app).is_empty(), "levelled: to be told of again");

    // "Stop" counts as "Leave it" once it is done, and only then.
    for (outcome, said) in [
        (Levelled::NotStopped, "could not be changed"),
        (Levelled::Stopped, "no longer changes the volume of"),
    ] {
        app.stop_levelling(id.clone());
        if let Some(AudioLink::Fake(engine)) = &app.engine {
            assert!(
                engine
                    .take_sent()
                    .contains(&UiToAudio::StopLevelling(id.clone()))
            );
        }
        app.receive(AudioToUi::Levelled {
            label: SPEAKERS.to_owned(),
            outcome,
        });
        assert!(up(&app).is_some_and(|up| up.contains(said)));
        let left = app.settings.quiet_devices.contains(&id);
        assert_eq!(left, outcome == Levelled::Stopped);
    }
    hear(
        &mut app,
        low(SPEAKERS, 20, Some(quiet_output::Found::TurnedDown)),
    );
    assert!(!up(&app).is_some_and(|up| up == quiet_text(20)));
}

#[test]
fn the_volume_row_is_always_there_and_says_why_there_is_nothing_to_level() {
    let mut app = App::headless_for_tests();
    let id = format!("id of {SPEAKERS}");
    let at = |percent: u8, muted: bool, change: &dyn Fn(&mut quiet_output::Quiet)| {
        output(SPEAKERS, muted, percent, None).map(|mut output| {
            output.quiet.low = !muted && (1..quiet_output::LOW_BELOW).contains(&percent);
            output.quiet.room = Some(percent < 100);
            change(&mut output.quiet);
            output
        })
    };
    let not_through = "The sound does not go through CrossFX now.";
    let quieter = |percent| quiet_text(percent);
    let own = format!("{SPEAKERS} sets its volume itself.");
    let unknown = format!("The volume of {SPEAKERS} cannot be read.");
    let full = format!("{SPEAKERS} is at its full volume.");
    let muted = format!("No sound: {SPEAKERS} is muted in Windows.");
    let zero = format!("No sound: {SPEAKERS} is at 0% in Windows.");
    let kept = format!("CrossFX keeps the volume of {SPEAKERS} in line with Windows' slider.");
    let no = |_: &mut quiet_output::Quiet| {};
    let by_hand = |quiet: &mut quiet_output::Quiet| quiet.by_hand = true;
    for (output, text, button) in [
        (None, not_through, ""),
        (at(20, false, &no), quieter(20).as_str(), "level"),
        (at(70, false, &no), quieter(70).as_str(), "level"),
        (at(100, false, &no), full.as_str(), ""),
        (
            at(70, false, &|quiet| quiet.room = Some(false)),
            full.as_str(),
            "",
        ),
        (
            at(70, false, &|quiet| quiet.room = None),
            unknown.as_str(),
            "",
        ),
        (at(70, true, &no), muted.as_str(), ""),
        (at(0, false, &no), zero.as_str(), ""),
        (
            at(70, false, &|quiet| quiet.bypassed = true),
            not_through,
            "",
        ),
        (at(20, false, &by_hand), quieter(20).as_str(), "windows"),
        (at(70, false, &by_hand), own.as_str(), "windows"),
        (at(0, false, &by_hand), zero.as_str(), "windows"),
        (
            at(100, false, &|quiet| quiet.kept = true),
            kept.as_str(),
            "stop",
        ),
        (
            at(100, true, &|quiet| quiet.kept = true),
            kept.as_str(),
            "stop",
        ),
    ] {
        // What came of an earlier click does not hide that the device stands otherwise now.
        app.receive(AudioToUi::Levelled {
            label: "Another".to_owned(),
            outcome: Levelled::Done,
        });
        hear(&mut app, at(33, false, &no));
        hear(&mut app, output);
        let row = app.quiet_output_row(Instant::now() + LEVELLED_ROW);
        assert_eq!(row.text, text);
        let said = match (row.level, row.kept, row.by_hand) {
            (None, false, false) => "",
            (Some(of), kept, by_hand) if of == id => match (kept, by_hand) {
                (true, false) => "stop",
                (false, true) => "windows",
                _ => "level",
            },
            other => panic!("{other:?}"),
        };
        assert_eq!(said, button, "{text}");
    }
    // At once, too.
    app.receive(AudioToUi::Levelled {
        label: SPEAKERS.to_owned(),
        outcome: Levelled::Done,
    });
    hear(&mut app, None);
    assert_eq!(app.quiet_output_row(Instant::now()).text, not_through);
}

#[test]
fn in_apo_mode_there_is_nothing_to_level_and_the_row_says_why() {
    use crossfx_core::AudioMode;
    use crossfx_core::audio_mode::{ApoFacts, Entry, ModeFacts, resolve};
    const NOTHING: &str = "In APO mode there is nothing to level: there is no virtual device, \
                           and Windows' slider sets the whole volume.";
    let facts = |registered: bool| ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered,
            registration_present: registered,
            default_on: true,
            ..ApoFacts::default()
        },
        cable: true,
        ..ModeFacts::default()
    };
    let mut app = App::headless_for_tests();
    let tell = |app: &mut App, chosen: AudioMode, registered: bool| {
        let resolution = resolve(&chosen, &facts(registered));
        let effective = resolution.effective;
        app.receive(AudioToUi::AudioMode(resolution));
        effective
    };
    let row = |app: &App| app.quiet_output_row(Instant::now() + LEVELLED_ROW);

    // The APO runs, with the power on or off: grey, its own reason, and no word of a lane's work.
    assert_eq!(tell(&mut app, AudioMode::Apo, true), Some(Entry::Apo));
    for power in [true, false] {
        app.state.power = power;
        let row = row(&app);
        assert_eq!((row.text.as_str(), row.level), (NOTHING, None), "{power}");
        assert!(row.apo && !row.kept && !row.by_hand);
    }
    app.state.power = true;
    // The lane's last word on its device, heard after the change of the mode: still grey.
    hear(
        &mut app,
        low(SPEAKERS, 20, Some(quiet_output::Found::ByTheLane)),
    );
    assert_eq!((row(&app).text.as_str(), row(&app).level), (NOTHING, None));

    // The APO chosen, and the cable in effect: the lane's own rules.
    assert_eq!(tell(&mut app, AudioMode::Apo, false), Some(Entry::Cable));
    let lane = row(&app);
    assert_eq!(lane.text, quiet_text(20));
    assert!(lane.level.is_some() && !lane.apo);
    hear(&mut app, None);
    let lane = row(&app);
    assert_eq!(lane.text, "The sound does not go through CrossFX now.");
    assert!(lane.level.is_none() && !lane.apo);
}
