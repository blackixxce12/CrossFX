use std::sync::Mutex;
use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::cable_names::{Named, Refusal, Stand};
use crossfx_core::messages::AudioToUi;
use crossfx_ui::dialogs::settings::SettingsAction;

use super::*;
use crate::audio_link::{AudioLink, FakeEngine};

const IN: &str = "{0.0.0.00000000}.{da28be9b-345d-4dd8-92be-ea1f9fcc7c74}";

fn renamed() -> CableNames {
    CableNames {
        sides: vec![Named {
            id: "out".to_owned(),
            name: "CrossFX Input".to_owned(),
            adapter: "VB-Audio Virtual Cable".to_owned(),
            direction: DeviceDirection::Input,
            now: "CrossFX Input (VB-Audio Virtual Cable)".to_owned(),
            before: "CABLE Output (VB-Audio Virtual Cable)".to_owned(),
            users: false,
        }],
        lanes: Lanes {
            output: Stand::Unused,
            input: Stand::On(IN.to_owned()),
        },
        ..CableNames::default()
    }
}

fn app() -> (App, FakeEngine) {
    let mut app = App::headless_for_tests();
    let engine = FakeEngine::new();
    app.engine = Some(AudioLink::Fake(engine.clone()));
    app.set_window_shown(true);
    (app, engine)
}

#[test]
fn the_new_names_are_told_once_with_the_old_one_and_the_way_back() {
    let (mut app, _) = app();
    app.receive(AudioToUi::CableNames(CableNames::default()));
    assert_eq!(app.state.notification, None, "no cable, no word");
    app.receive(AudioToUi::CableNames(renamed()));
    let said = app.state.notification.clone().expect("a notice");
    assert_eq!(
        said,
        "The virtual cable has new names: CABLE Output (VB-Audio Virtual Cable) is now CrossFX \
         Input (VB-Audio Virtual Cable). To have the old names back, open Settings > Audio > \
         Cable names…"
    );
    assert_eq!(app.state.notice_link, Some(NoticeLink::CableNames));
    assert!(app.settings.cable_names_told);
    app.state.dismiss_notification();
    app.receive(AudioToUi::CableNames(renamed()));
    assert_eq!(app.state.notification, None);
}

#[test]
fn names_given_in_the_tray_are_told_when_the_window_is_seen() {
    let (mut app, _) = app();
    app.set_window_shown(false);
    app.receive(AudioToUi::CableNames(renamed()));
    assert!(!app.settings.cable_names_told, "nobody has seen it");
    app.set_window_shown(true);
    app.poll_audio_at(Instant::now());
    assert!(app.state.notification.is_some());
    assert!(app.settings.cable_names_told);
}

#[test]
fn a_switch_is_saved_and_said_to_the_engine() {
    let (mut app, engine) = app();
    let mut state = app.settings_state();
    let wish = Wish {
        names: false,
        bare: false,
    };
    app.handle_settings(&SettingsAction::SetCableNames(wish), &mut state);
    assert!(!app.settings.cable_names && !state.settings.cable_names);
    assert_eq!(state.cable_names.wish, wish);
    assert!(engine.take_sent().contains(&UiToAudio::SetCableNames(wish)));
}

#[test]
fn the_helper_runs_on_a_click_alone_and_the_engine_looks_again_after_it() {
    for (result, trouble) in [
        (DriverRunResult::Exited(0), None),
        (DriverRunResult::Cancelled, None),
        (DriverRunResult::Missing, Some(HelperTrouble::Missing)),
        (DriverRunResult::Exited(10), Some(HelperTrouble::Failed)),
    ] {
        let (mut app, engine) = app();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        app.cable_naming = CableNaming::with(move |arguments| {
            seen.lock().expect("asked").push(arguments.to_owned());
            result.clone()
        });
        app.receive(AudioToUi::CableNames(CableNames {
            refused: Some(Refusal::AccessDenied),
            ..renamed()
        }));
        app.poll_audio_at(Instant::now());
        assert_eq!(*asked.lock().expect("asked"), [""; 0], "never by itself");
        engine.take_sent().clear();

        let mut state = app.settings_state();
        app.handle_settings(&SettingsAction::ChangeCableNamesAsAdministrator, &mut state);
        assert!(state.cable_names.busy);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.cable_naming.running.is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
            app.poll_audio_at(Instant::now());
        }
        let pane = app.cable_names_pane();
        assert_eq!((pane.busy, pane.trouble), (false, trouble));
        assert_eq!(
            *asked.lock().expect("asked"),
            [format!("cable-names --give --input {IN}")]
        );
        let sent = engine.take_sent();
        assert!(sent.contains(&UiToAudio::RescanDevices));
        assert!(sent.contains(&UiToAudio::SetCableNames(pane.wish)));
    }
}

#[test]
fn the_helper_is_told_the_switches_and_the_lanes() {
    let lanes = Lanes {
        output: Stand::On(IN.to_owned()),
        input: Stand::Unused,
    };
    let wish = |names, bare| Wish { names, bare };
    assert_eq!(
        helper_arguments(&lanes, wish(true, true)),
        format!("cable-names --give --output {IN} --bare")
    );
    assert_eq!(
        helper_arguments(&lanes, wish(false, true)),
        "cable-names --restore"
    );
    // No lane has a use for the cable: what Windows refused was to put the names back.
    assert_eq!(
        helper_arguments(&Lanes::UNUSED, wish(true, false)),
        "cable-names --restore"
    );
}
