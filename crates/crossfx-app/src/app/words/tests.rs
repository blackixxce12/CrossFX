//! The language switched with each notice up and waiting (finding o2).

use super::*;
use crate::audio_link::{AudioLink, FakeEngine};
use crate::events::AppEvent;
use crate::notify::{Message, Notifier, Sink};
use crossfx_audio::AudioError;
use crossfx_core::DeviceDirection::{Input, Output};
use crossfx_core::audio_mode::Entry;
use crossfx_core::i18n::{Catalogue, LANGUAGES};
use crossfx_core::messages::AudioToUi;
use crossfx_core::silent_output::{Levels, RealOutput, Silence, Why};
use crossfx_ui::dialogs::settings::SettingsAction;
use crossfx_ui::modes::{A9, N1, N2, N3, N8, N10, N11};
use crossfx_ui::state::{NOTICE_LIFETIME, NoticeLink, UiAction};
use std::time::{Duration, Instant};

/// Set in the process that runs the checks: the language is the whole process's, and the other
/// tests run beside this one.
const ALONE: &str = "CROSSFX_LANGUAGE_TEST";

/// Run the test `name` of this module in a process of its own; whether this is that process.
fn alone(name: &str) -> bool {
    if std::env::var_os(ALONE).is_some() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("this test binary"))
        .args([
            "--exact",
            &format!("app::words::tests::{name}"),
            "--nocapture",
        ])
        .env(ALONE, "1")
        .output()
        .expect("it starts again");
    let said = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}"
    );
    false
}

struct Delivered(crossbeam_channel::Sender<String>);

impl Sink for Delivered {
    fn deliver(&mut self, message: &Message, _: Option<u32>) -> Option<u32> {
        let _ = self.0.send(message.body.clone());
        Some(1)
    }
}

/// `key` as the Russian table has it, its arguments in place.
fn ru(key: &str, args: &[&str]) -> String {
    let table = LANGUAGES
        .iter()
        .find(|language| language.code == "ru")
        .expect("Russian");
    let mut text = Catalogue::for_language(table)
        .get(key)
        .unwrap_or_else(|| panic!("not in the Russian table: {key}"))
        .to_owned();
    for (at, arg) in args.iter().enumerate() {
        text = text.replace(&format!("%{}$s", at + 1), arg);
    }
    for arg in args {
        text = text.replacen("%s", arg, 1);
    }
    text
}

/// The language chosen as Settings > General does.
fn switch(app: &mut App, code: &str) {
    let mut state = app.settings_state();
    app.handle_settings(
        &SettingsAction::SetLanguage(Some(code.to_owned())),
        &mut state,
    );
}

fn up(app: &App) -> Option<&str> {
    app.state.notification.as_deref()
}

/// What the stream was told since the last look.
fn told(app: &mut App) -> Vec<String> {
    app.drain_events()
        .into_iter()
        .filter_map(|event| match event {
            AppEvent::Notice { message } => Some(message),
            _ => None,
        })
        .collect()
}

fn error(direction: crossfx_core::DeviceDirection, error: &AudioError) -> AudioToUi {
    AudioToUi::Error {
        direction: Some(direction),
        message: error.to_string(),
    }
}

fn silent(label: &str) -> AudioToUi {
    AudioToUi::RealOutput(Some(RealOutput {
        device: "id".to_owned(),
        label: label.to_owned(),
        levels: Some(Levels {
            muted: true,
            percent: 40,
        }),
        silence: Some(Silence {
            why: Why::Muted,
            found: true,
        }),
        audible: false,
        quiet: crossfx_core::quiet_output::Quiet::default(),
    }))
}

fn hint() -> AudioToUi {
    AudioToUi::ProbableProcessor {
        name: "Sonar.exe".to_owned(),
        device: "FxSound Speakers".to_owned(),
    }
}

fn app() -> App {
    assert!(crossfx_core::i18n::set_language("en"));
    let mut app = App::headless_for_tests();
    app.engine = Some(AudioLink::Fake(FakeEngine::default()));
    app
}

#[test]
fn a_notice_never_keeps_another_language_than_the_window() {
    if !alone("a_notice_never_keeps_another_language_than_the_window") {
        return;
    }
    let silent_key = crossfx_ui::state::silent_notice(Why::Muted, "%s");
    type Raise = Box<dyn Fn(&mut App)>;
    let hear = |message: AudioToUi| -> Raise { Box::new(move |app| app.receive(message.clone())) };
    let cases: Vec<(&str, Raise, String)> = vec![
        (
            "N1",
            hear(error(Output, &AudioError::VirtualDeviceInExclusiveUse)),
            ru(N1, &[]),
        ),
        (
            "N2",
            hear(error(Output, &AudioError::DeviceInExclusiveUse)),
            ru(N2, &[]),
        ),
        (
            "N3",
            hear(error(Input, &AudioError::DeviceInExclusiveUse)),
            ru(N3, &[]),
        ),
        (
            "N8",
            hear(error(Output, &AudioError::SteppedAsideForAnotherProgram)),
            ru(N8, &[]),
        ),
        (
            "N10",
            hear(hint()),
            ru(N10, &["Sonar.exe", "FxSound Speakers"]),
        ),
        ("N11", Box::new(App::restarted_after_a_crash), ru(N11, &[])),
        (
            "A9",
            Box::new(|app| {
                let words =
                    Words::new(|| crossfx_ui::modes::a9(Entry::FxsoundCrossfx, Entry::Cable));
                app.raise_for_the_window(words, None, None);
            }),
            ru(
                A9,
                &[
                    &ru(Entry::FxsoundCrossfx.label(), &[]),
                    &ru(Entry::Cable.label(), &[]),
                ],
            ),
        ),
        (
            "silent",
            hear(silent("Speakers")),
            ru(&silent_key, &["Speakers"]),
        ),
        (
            "a file",
            Box::new(|app| {
                app.raise_about_a_file(Words::new(|| {
                    crossfx_core::i18n::tr_args(
                        "Your changes are not saved: CrossFX cannot read %s",
                        &["settings.toml"],
                    )
                }));
            }),
            ru(
                "Your changes are not saved: CrossFX cannot read %s",
                &["settings.toml"],
            ),
        ),
    ];
    for (name, raise, russian) in &cases {
        // Up while the language changes: it changes with it, its button and its time kept, and the
        // stream is not told again, then or when the notice comes back.
        let mut app = app();
        app.state.power = true;
        app.set_window_shown(true);
        raise(&mut app);
        app.poll_audio();
        let english = up(&app)
            .unwrap_or_else(|| panic!("{name} is up"))
            .to_owned();
        let (link, clock) = (
            app.state.notice_link.clone(),
            app.state.notice_clock.clone(),
        );
        assert_eq!(told(&mut app), [english.as_str()], "{name}");
        let _ = app.take_tray_refresh();
        switch(&mut app, "ru");
        assert_eq!(up(&app), Some(russian.as_str()), "{name}, up");
        assert_eq!(app.state.notice_link, link, "{name}");
        assert_eq!(
            app.state.notice_clock.as_ref().map(|(_, at)| *at),
            clock.map(|(_, at)| at),
            "{name}"
        );
        assert!(app.take_tray_refresh(), "{name}: the tray is drawn again");
        app.poll_audio_at(Instant::now() + NOTICE_LIFETIME);
        assert!(
            up(&app).is_none_or(|text| text == russian),
            "{name}: {:?}",
            up(&app)
        );
        assert!(told(&mut app).is_empty(), "{name}: told once");
        // Closed, whatever the language it was raised in.
        if up(&app).is_some() {
            app.handle(&[UiAction::DismissNotice]);
            app.poll_audio();
            assert_eq!(up(&app), None, "{name}: dismissed");
        }

        // Raised with the window away, and shown in the language in force when it comes.
        let mut app = self::app();
        app.state.power = true;
        raise(&mut app);
        let before = told(&mut app).len();
        switch(&mut app, "ru");
        app.set_window_shown(true);
        app.poll_audio();
        assert_eq!(up(&app), Some(russian.as_str()), "{name}, waiting");
        assert!(told(&mut app).len() + before <= 1, "{name}: told once");
    }
}

#[test]
fn a_notice_whose_words_cannot_follow_goes_and_a_desktop_alert_follows() {
    if !alone("a_notice_whose_words_cannot_follow_goes_and_a_desktop_alert_follows") {
        return;
    }
    let mut app = app();
    app.set_window_shown(true);
    app.raise_notice("Renamed Rock to Jazz");
    switch(&mut app, "ru");
    assert_eq!(up(&app), None);

    // An alert that waits its minute in the tray goes out in the language in force then.
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut app = self::app();
    app.notifier = Notifier::with_sink(false, Delivered(tx));
    app.state.power = true;
    app.runs_in_the_tray();
    app.receive(error(Output, &AudioError::DeviceInExclusiveUse));
    app.set_language("ru");
    app.poll_audio_at(Instant::now() + super::super::alerts::GRACE * 2);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).as_deref(),
        Ok(ru(N2, &[]).as_str())
    );
    // What the window keeps of the browser script follows too.
    assert_eq!(
        app.state.browser.managers,
        crate::browser::managers::recommended(
            crate::browser::managers::SCRIPTCAT_STATUS,
            &crossfx_core::i18n::tr
        )
    );
    assert_eq!(app.state.notice_link, None::<NoticeLink>);
}
