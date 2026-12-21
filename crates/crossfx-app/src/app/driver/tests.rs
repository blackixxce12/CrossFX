//! The driver's app surface (W7): the loss rule of N4 and N5 (T-U28's 1.1.0 rows), the notices of
//! the engine's lane errors (N1–N3, N8, N9) and their persisting state, N6's hint, N10's answer
//! and its desktop notification, N8 of a processor and the end of its stand-aside, N11 and the
//! tray's line.

use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::{
    CrossfxDriverFacts, DriverState, Edition, Entry, ModeFacts, Reason, Resolution, resolve,
};
use crossfx_core::i18n::tr_args;
use crossfx_core::messages::{AudioToUi, UiToAudio};
use crossfx_core::{AudioMode, PLATFORM};
use crossfx_ui::modes::{self, DriverNotice, N1_NAMED, N2_NAMED, N3_NAMED, N9_NAMED};
use crossfx_ui::state::{NoticeLink, UiAction};

use super::{Aside, Hold, LaneTrouble, LossDecision, TroubleNames, loss_notice};
use crate::App;
use crate::audio_link::{AudioLink, FakeEngine};
use crate::events::AppEvent;

/// The install time of the "restart pending" driver in these tests: 2026-11-30T12:00:00Z.
const INSTALLED_AT: u64 = 134_405_136_000_000_000;

/// R11's mark for [`INSTALLED_AT`].
fn mark() -> String {
    crossfx_core::fxvad::filetime_to_iso(INSTALLED_AT)
}

/// The driver CrossFX's setup installed, in `devnode`'s state (or absent), beside a cable.
fn ours(devnode: Option<DriverState>, recorded: bool) -> ModeFacts {
    ModeFacts {
        cable: true,
        crossfx_driver: CrossfxDriverFacts {
            devnode,
            edition: Edition::Setup,
            bundled: true,
            recorded,
            ..CrossfxDriverFacts::default()
        },
        ..ModeFacts::default()
    }
}

/// The same after an install that asked for a restart, Windows booted since (R11's candidate).
fn after_restart(devnode: Option<DriverState>) -> ModeFacts {
    let mut facts = ours(devnode, true);
    facts.crossfx_driver.outcome = Some(crossfx_core::fxvad::OUTCOME_RESTART_PENDING);
    facts.crossfx_driver.restarted_after = Some(INSTALLED_AT);
    facts
}

/// Another program's driver in `state`, beside a cable.
fn theirs(state: Option<DriverState>) -> ModeFacts {
    ModeFacts {
        cable: true,
        other_driver: state,
        ..ModeFacts::default()
    }
}

fn auto(facts: &ModeFacts) -> Resolution {
    resolve(&AudioMode::Auto, facts)
}

fn decide(before: &ModeFacts, now: &ModeFacts, seen: Option<&str>) -> LossDecision {
    loss_notice(Some(&auto(before)), &auto(now), seen)
}

// ---- T-U28's 1.1.0 rows: the loss rule --------------------------------------------------------

#[test]
fn every_driver_loss_goes_to_the_cable_with_n4_and_the_gone_variant_where_crossfx_had_it() {
    let working = ours(Some(DriverState::Working), true);
    assert_eq!(auto(&working).effective, Some(Entry::FxsoundCrossfx));
    // The record had it, and it is gone: "is gone", and `auto` moves to the cable.
    let gone = ours(None, true);
    assert_eq!(auto(&gone).effective, Some(Entry::Cable));
    assert_eq!(
        decide(&working, &gone, None),
        LossDecision {
            notice: Some(DriverNotice::Gone),
            seen: None,
            not_started: None,
        }
    );
    // No record (an older install): the ordinary text.
    let working = ours(Some(DriverState::Working), false);
    assert_eq!(
        decide(&working, &ours(None, false), None).notice,
        Some(DriverNotice::NotInstalled)
    );
    // Another program's driver gone: the ordinary text too, and no cable means none (E3's).
    let mut none = theirs(None);
    none.cable = false;
    assert_eq!(auto(&none).effective, None);
    assert_eq!(
        decide(&theirs(Some(DriverState::Working)), &none, None).notice,
        Some(DriverNotice::NotInstalled)
    );
}

#[test]
fn a_devnode_that_stays_but_stops_working_is_n5_in_its_state_and_another_programs_variant() {
    let working = ours(Some(DriverState::Working), true);
    for (state, reason) in [
        (DriverState::DisabledDevice, Reason::DisabledDevice),
        (DriverState::DisabledEndpoint, Reason::DisabledEndpoint),
        (DriverState::Problem(52), Reason::ProblemCode(52)),
        (DriverState::NoEndpoint, Reason::NoEndpoint),
    ] {
        assert_eq!(
            decide(&working, &ours(Some(state), true), None).notice,
            Some(DriverNotice::Broken(reason)),
            "{state:?}"
        );
        assert_eq!(
            decide(
                &theirs(Some(DriverState::Working)),
                &theirs(Some(state)),
                None
            )
            .notice,
            Some(DriverNotice::OtherBroken),
            "{state:?}"
        );
    }
    // Another session's CrossFX took the lane: N9, never N4 or N5.
    assert_eq!(
        decide(
            &working,
            &ours(Some(DriverState::HeldElsewhere), true),
            None
        )
        .notice,
        Some(DriverNotice::OtherSession)
    );
}

#[test]
fn nothing_is_lost_at_a_runs_first_resolution_or_where_the_driver_still_runs() {
    // The first resolution of a run has no `before`.
    assert_eq!(
        loss_notice(None, &auto(&ours(None, true)), None),
        LossDecision {
            notice: None,
            seen: None,
            not_started: None,
        }
    );
    // The user moved to the cable; the driver still works.
    let working = ours(Some(DriverState::Working), true);
    let chosen_cable = resolve(&AudioMode::Cable, &working);
    assert_eq!(
        loss_notice(Some(&auto(&working)), &chosen_cable, None).notice,
        None
    );
    // From the cable nothing is lost.
    assert_eq!(decide(&theirs(None), &ours(None, true), None).notice, None);
    // The driver CrossFX installed comes back while another's runs: nothing either.
    assert_eq!(decide(&working, &working, None).notice, None);
}

#[test]
fn r11s_loss_is_n4s_exit_30_variant_whatever_the_devnode_and_never_n5() {
    for devnode in [
        None,
        Some(DriverState::Problem(10)),
        Some(DriverState::Problem(39)),
        Some(DriverState::Problem(52)),
        Some(DriverState::DisabledDevice),
        Some(DriverState::DisabledEndpoint),
        Some(DriverState::NoEndpoint),
    ] {
        let now = after_restart(devnode);
        // Entry 3's reason tells the devnode's state (§4.1).
        let reason = auto(&now).status(Entry::FxsoundCrossfx).reason;
        assert!(reason.is_some(), "{devnode:?}");
        // At the run's first resolution, and after a resolution that had the driver too: no
        // working driver on this resolution — the mark handed back for N4's exit-30 variant once
        // the wait for a driver still arriving is over (pb4), nothing said yet, and never N5.
        for before in [None, Some(auto(&ours(Some(DriverState::Working), true)))] {
            assert_eq!(
                loss_notice(before.as_ref(), &auto(&now), None),
                LossDecision {
                    notice: None,
                    seen: None,
                    not_started: Some(mark()),
                },
                "{devnode:?}"
            );
        }
        // Once per loss: with the mark written, not again — and neither N5 nor N4's other texts.
        assert_eq!(
            loss_notice(None, &auto(&now), Some(&mark())).notice,
            None,
            "{devnode:?}"
        );
    }
}

#[test]
fn before_the_restart_nothing_is_lost_and_a_driver_that_started_makes_later_losses_ordinary() {
    // Still pending: `restarted_after` is none, entry 3 reads `restart_pending`, no notice.
    let mut pending = ours(None, true);
    pending.crossfx_driver.outcome = Some(crossfx_core::fxvad::OUTCOME_RESTART_PENDING);
    pending.crossfx_driver.restart_pending = true;
    assert_eq!(
        auto(&pending).status(Entry::FxsoundCrossfx).reason,
        Some(Reason::RestartPending)
    );
    assert_eq!(
        loss_notice(None, &auto(&pending), None),
        LossDecision {
            notice: None,
            seen: None,
            not_started: None,
        }
    );
    // After the boot the driver works: the mark is written, nothing said.
    let started = after_restart(Some(DriverState::Working));
    assert_eq!(
        loss_notice(None, &auto(&started), None),
        LossDecision {
            notice: None,
            seen: Some(mark()),
            not_started: None,
        }
    );
    // Another program's driver working counts as an FxSound driver working (no R11 loss).
    let mut theirs_work = after_restart(None);
    theirs_work.other_driver = Some(DriverState::Working);
    assert_eq!(loss_notice(None, &auto(&theirs_work), None).notice, None);
    // It then goes: the ordinary rows, "is gone" where the record had it, N5 for a problem code.
    assert_eq!(
        decide(&started, &after_restart(None), Some(&mark())).notice,
        Some(DriverNotice::Gone)
    );
    assert_eq!(
        decide(
            &started,
            &after_restart(Some(DriverState::Problem(52))),
            Some(&mark())
        )
        .notice,
        Some(DriverNotice::Broken(Reason::ProblemCode(52)))
    );
    // A newer install with its own restart is judged again.
    let mut newer = after_restart(None);
    newer.crossfx_driver.restarted_after = Some(INSTALLED_AT + 10_000_000);
    assert_eq!(
        loss_notice(None, &auto(&newer), Some(&mark())).not_started,
        Some(crossfx_core::fxvad::filetime_to_iso(
            INSTALLED_AT + 10_000_000
        ))
    );
}

#[test]
fn the_texts_say_what_the_design_says_and_n4_offers_the_setup_never_the_apo() {
    assert!(
        DriverNotice::NotInstalled
            .text(Edition::Setup)
            .starts_with("The FxSound driver is not installed.")
    );
    assert!(
        DriverNotice::Gone
            .text(Edition::Setup)
            .contains("perhaps removed with the original FxSound")
    );
    assert!(
        DriverNotice::NotStartedAfterRestart
            .text(Edition::Setup)
            .starts_with(
                "The FxSound driver installed by CrossFX's setup did not start after the restart."
            )
    );
    assert_eq!(
        DriverNotice::Broken(Reason::ProblemCode(52)).text(Edition::Setup),
        "The FxSound driver is installed but not working (code 52)."
    );
    for notice in [
        DriverNotice::NotInstalled,
        DriverNotice::Gone,
        DriverNotice::NotStartedAfterRestart,
    ] {
        assert!(notice.offers_the_setup());
        let text = notice.text(Edition::Setup);
        assert!(
            !text.contains("APO") && !text.contains("administrator"),
            "{text}"
        );
    }
    for notice in [
        DriverNotice::Broken(Reason::DisabledDevice),
        DriverNotice::OtherBroken,
        DriverNotice::OtherSession,
    ] {
        assert!(!notice.offers_the_setup());
    }
}

// ---- the lane errors: N1–N3, N8, N9 -----------------------------------------------------------

#[test]
fn the_engines_lane_errors_are_told_apart_by_their_text() {
    use crossfx_audio::AudioError;
    let of = |direction, error: AudioError| LaneTrouble::of(direction, &error.to_string());
    let output = Some(DeviceDirection::Output);
    let input = Some(DeviceDirection::Input);
    assert_eq!(
        of(output, AudioError::VirtualDeviceInExclusiveUse),
        Some(LaneTrouble::Exclusive {
            direction: DeviceDirection::Output,
            hold: Hold::VirtualDevice
        })
    );
    assert_eq!(
        of(input, AudioError::DeviceInExclusiveUse),
        Some(LaneTrouble::Exclusive {
            direction: DeviceDirection::Input,
            hold: Hold::Device
        })
    );
    // An error naming no lane is the output lane's.
    assert_eq!(
        of(None, AudioError::DeviceInExclusiveUse),
        Some(LaneTrouble::Exclusive {
            direction: DeviceDirection::Output,
            hold: Hold::Device
        })
    );
    assert_eq!(
        of(output, AudioError::SteppedAsideForAnotherProgram),
        Some(LaneTrouble::Aside(Aside::AnotherProgram))
    );
    assert_eq!(
        of(output, AudioError::SteppedAsideForAnotherSession),
        Some(LaneTrouble::Aside(Aside::AnotherSession))
    );
    assert_eq!(of(output, AudioError::NoVirtualDevice), None);
    // The notices: N1, N2, N3 (both holds), N8 with "Try again"; N9 without.
    let notice = |direction, hold| LaneTrouble::Exclusive { direction, hold }.notice(None);
    assert_eq!(
        notice(DeviceDirection::Output, Hold::VirtualDevice),
        (modes::N1.to_owned(), Some(NoticeLink::TryAgain))
    );
    assert_eq!(
        notice(DeviceDirection::Output, Hold::Device),
        (modes::N2.to_owned(), Some(NoticeLink::TryAgain))
    );
    for hold in [Hold::VirtualDevice, Hold::Device] {
        assert_eq!(
            notice(DeviceDirection::Input, hold),
            (modes::N3.to_owned(), Some(NoticeLink::TryAgain))
        );
    }
    assert_eq!(
        LaneTrouble::Aside(Aside::AnotherProgram).notice(None),
        (modes::N8.to_owned(), Some(NoticeLink::TryAgain))
    );
    assert_eq!(
        LaneTrouble::Aside(Aside::AnotherSession).notice(None),
        (modes::N9.to_owned(), None)
    );
}

fn with_engine() -> (App, FakeEngine) {
    let mut app = App::headless_for_tests();
    let engine = FakeEngine::new();
    app.engine = Some(AudioLink::Fake(engine.clone()));
    (app, engine)
}

fn notices(app: &mut App) -> Vec<String> {
    app.drain_events()
        .into_iter()
        .filter_map(|event| match event {
            AppEvent::Notice { message } => Some(message),
            _ => None,
        })
        .collect()
}

fn processing(app: &mut App, direction: DeviceDirection) {
    let status = crossfx_core::AudioStatus {
        processing: true,
        ..crossfx_core::AudioStatus::default()
    };
    app.receive(AudioToUi::Status { direction, status });
}

#[test]
fn an_exclusive_hold_persists_in_the_status_and_the_tray_until_the_lane_processes_again() {
    let (mut app, engine) = with_engine();
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::VirtualDeviceInExclusiveUse.to_string(),
    });
    assert_eq!(notices(&mut app), [modes::N1.to_owned()]);
    assert_eq!(app.state.notice_link, Some(NoticeLink::TryAgain));
    assert_eq!(app.exclusive_hold(), [Some(Hold::VirtualDevice), None]);
    assert_eq!(
        app.tray_trouble().as_deref(),
        Some(modes::STOPPED_EXCLUSIVE)
    );
    assert!(
        app.tray_state()
            .tooltip()
            .contains(&format!("\n{}\n", modes::STOPPED_EXCLUSIVE))
    );
    let json = status(&app);
    if PLATFORM.audio_modes {
        assert_eq!(
            json["exclusive_hold"],
            serde_json::json!({ "output": "virtual_device", "input": null })
        );
    } else {
        assert!(json["exclusive_hold"].is_null());
    }

    // "Try again": one restart of the engine's lanes.
    let _ = engine.take_sent();
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::TryAgain)]);
    assert!(engine.take_sent().contains(&UiToAudio::Restart));

    // The lane processes: the hold is over.
    processing(&mut app, DeviceDirection::Output);
    assert_eq!(app.exclusive_hold(), [None, None]);
    assert_eq!(app.tray_trouble(), None);
}

#[test]
fn a_stand_aside_for_another_session_is_n9_and_the_tray_says_so() {
    let (mut app, _engine) = with_engine();
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::SteppedAsideForAnotherSession.to_string(),
    });
    assert_eq!(notices(&mut app), [modes::N9.to_owned()]);
    assert_eq!(app.state.notice_link, None);
    assert_eq!(app.stands_aside(), Some(Aside::AnotherSession));
    assert_eq!(
        app.tray_trouble().as_deref(),
        Some(modes::STOPPED_OTHER_SESSION)
    );
    processing(&mut app, DeviceDirection::Output);
    assert_eq!(app.stands_aside(), None);
}

#[test]
fn n6_ends_the_engines_sentence_names_the_original_and_toasts_once_ever() {
    let (mut app, _engine) = with_engine();
    let warning = crossfx_core::i18n::tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING);
    for _ in 0..2 {
        app.receive(AudioToUi::Warning {
            direction: Some(DeviceDirection::Output),
            message: warning.clone(),
        });
    }
    let said = notices(&mut app);
    assert_eq!(said.len(), 2);
    // One text: the engine's sentence, its full stop, and the hint naming the original (pb1).
    assert_eq!(said[0], modes::n6(&warning));
    assert!(
        said[0].contains("sound. To keep the original FxSound from starting with Windows"),
        "{}",
        said[0]
    );
    // The toast once ever, recorded in the settings (pb16).
    assert!(app.settings.original_fxsound_toasted);
    assert!(app.original_fxsound_running());
    assert_eq!(
        app.tray_trouble().as_deref(),
        Some(modes::WAITING_FOR_THE_ORIGINAL)
    );
    // Another warning is raised as it came.
    app.receive(AudioToUi::Warning {
        direction: None,
        message: "something else".to_owned(),
    });
    assert_eq!(notices(&mut app), ["something else".to_owned()]);

    // A run restarted after a crash: N11's toast goes first, and N6's never replaces it.
    let (mut app, _engine) = with_engine();
    app.restarted_after_a_crash();
    app.receive(AudioToUi::Warning {
        direction: Some(DeviceDirection::Output),
        message: warning,
    });
    assert!(
        !app.settings.original_fxsound_toasted,
        "kept for a run without a crash"
    );
}

#[test]
fn n10_stands_until_answered_and_step_aside_keeps_the_name_and_tells_the_engine() {
    let (mut app, engine) = with_engine();
    app.receive(AudioToUi::ProbableProcessor {
        name: "Sonvect.exe".to_owned(),
        device: "FxSound Speakers".to_owned(),
    });
    // The window is not shown: kept for it.
    assert!(notices(&mut app).is_empty());
    app.set_window_shown(true);
    let text = modes::n10("Sonvect.exe", "FxSound Speakers");
    assert_eq!(notices(&mut app), std::slice::from_ref(&text));
    assert_eq!(
        app.state.notice_link,
        Some(NoticeLink::StepAside("Sonvect.exe".to_owned()))
    );
    // It stands past its four seconds, without telling the stream again (pb8).
    let later = std::time::Instant::now() + crossfx_ui::state::NOTICE_LIFETIME;
    app.poll_audio_at(later);
    assert_eq!(app.state.notification.as_deref(), Some(text.as_str()));
    assert_eq!(
        app.state.notice_link,
        Some(NoticeLink::StepAside("Sonvect.exe".to_owned()))
    );
    assert!(notices(&mut app).is_empty());
    let _ = engine.take_sent();
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::StepAside(
        "Sonvect.exe".to_owned(),
    ))]);
    assert!(
        engine
            .take_sent()
            .contains(&UiToAudio::StepAsideFor("Sonvect.exe".to_owned()))
    );
    assert_eq!(app.settings.known_processors, ["Sonvect.exe"]);
    // Answered: it no longer stands.
    app.poll_audio_at(later + crossfx_ui::state::NOTICE_LIFETIME);
    assert_eq!(app.state.notification, None);
    // The next start's engine knows it.
    let options = crate::app::engine_start_options(&app.settings, "en");
    assert_eq!(options.known_processors, ["Sonvect.exe"]);
    // Answered: a second press does nothing, and the same name is never kept twice.
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::StepAside(
        "Sonvect.exe".to_owned(),
    ))]);
    assert!(engine.take_sent().is_empty());
    app.receive(AudioToUi::ProbableProcessor {
        name: "SONVECT.EXE".to_owned(),
        device: "FxSound Speakers".to_owned(),
    });
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::StepAside(
        "SONVECT.EXE".to_owned(),
    ))]);
    assert_eq!(app.settings.known_processors, ["Sonvect.exe"]);
}

#[test]
fn n10_behind_a_minimised_window_waits_for_it_and_a_dismissal_answers_no() {
    let (mut app, engine) = with_engine();
    app.set_window_shown(true);
    app.set_window_minimised(true);
    app.receive(AudioToUi::ProbableProcessor {
        name: "Sonar.exe".to_owned(),
        device: "FxSound Speakers".to_owned(),
    });
    assert!(notices(&mut app).is_empty(), "out of sight (pb8)");
    app.set_window_minimised(false);
    let text = modes::n10("Sonar.exe", "FxSound Speakers");
    assert_eq!(notices(&mut app), [text]);
    // Dismissed: answered "no", never back in this run, nothing sent.
    let _ = engine.take_sent();
    app.handle(&[UiAction::DismissNotice]);
    app.poll_audio_at(std::time::Instant::now());
    assert_eq!(app.state.notification, None);
    app.set_window_shown(false);
    app.set_window_shown(true);
    assert_eq!(app.state.notification, None);
    assert!(engine.take_sent().is_empty());
    assert!(app.settings.known_processors.is_empty());
}

#[test]
fn a_latched_lanes_notice_stands_with_try_again_until_the_lane_processes() {
    // pb2: N1–N3 and N8 are persistent while latched.
    let (mut app, engine) = with_engine();
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::DeviceInExclusiveUse.to_string(),
    });
    assert_eq!(notices(&mut app), [modes::N2.to_owned()]);
    // Raised while hidden, it lived its four seconds unseen.
    let later = std::time::Instant::now() + crossfx_ui::state::NOTICE_LIFETIME;
    app.poll_audio_at(later);
    assert_eq!(app.state.notification, None);
    // The window comes up: it is there, with its button, and stays past four seconds.
    app.set_window_shown(true);
    assert_eq!(app.state.notification.as_deref(), Some(modes::N2));
    assert_eq!(app.state.notice_link, Some(NoticeLink::TryAgain));
    app.poll_audio_at(later + crossfx_ui::state::NOTICE_LIFETIME);
    assert_eq!(app.state.notification.as_deref(), Some(modes::N2));
    assert_eq!(app.state.notice_link, Some(NoticeLink::TryAgain));
    assert!(notices(&mut app).is_empty(), "brought back, not said again");
    // Another notice takes the slot for its four seconds, then the latched one is back.
    app.raise_notice("something else");
    assert_eq!(app.state.notification.as_deref(), Some("something else"));
    let after = std::time::Instant::now() + crossfx_ui::state::NOTICE_LIFETIME * 3;
    app.poll_audio_at(after);
    app.poll_audio_at(after + crossfx_ui::state::NOTICE_LIFETIME);
    assert_eq!(app.state.notification.as_deref(), Some(modes::N2));
    // Dismissed: down until the window is next shown; the tray still says why.
    app.handle(&[UiAction::DismissNotice]);
    app.poll_audio_at(after + crossfx_ui::state::NOTICE_LIFETIME * 2);
    assert_eq!(app.state.notification, None);
    assert!(app.tray_trouble().is_some());
    app.set_window_shown(false);
    app.set_window_shown(true);
    assert_eq!(app.state.notification.as_deref(), Some(modes::N2));
    // "Try again": one attempt, and the notice down; it comes back only if the engine says so.
    let _ = engine.take_sent();
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::TryAgain)]);
    assert!(engine.take_sent().contains(&UiToAudio::Restart));
    app.poll_audio_at(after + crossfx_ui::state::NOTICE_LIFETIME * 3);
    assert_eq!(app.state.notification, None);
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::DeviceInExclusiveUse.to_string(),
    });
    assert_eq!(app.state.notification.as_deref(), Some(modes::N2));
    // The lane processes: the notice goes with the latch, and does not come back.
    processing(&mut app, DeviceDirection::Output);
    assert_eq!(app.state.notification, None);
    app.poll_audio_at(after + crossfx_ui::state::NOTICE_LIFETIME * 4);
    assert_eq!(app.state.notification, None);
}

#[test]
fn the_tray_redraws_when_its_trouble_line_changes_and_says_nothing_of_it_while_off() {
    // pb7.
    let (mut app, _engine) = with_engine();
    let _ = app.take_tray_refresh();
    let warning = crossfx_core::i18n::tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING);
    app.receive(AudioToUi::Warning {
        direction: Some(DeviceDirection::Output),
        message: warning,
    });
    assert!(app.take_tray_refresh());
    assert!(!app.take_tray_refresh());
    // The original quits: the lane processes, and the tooltip's line goes with no event.
    processing(&mut app, DeviceDirection::Output);
    assert_eq!(app.tray_trouble(), None);
    assert!(app.take_tray_refresh(), "redrawn without the waiting line");
    // A hold, then the power off: no trouble line, no latch in --status; on, nothing stale.
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::DeviceInExclusiveUse.to_string(),
    });
    assert!(app.tray_trouble().is_some());
    let _ = app.take_tray_refresh();
    app.handle(&[UiAction::TogglePower]);
    assert_eq!(app.tray_trouble(), None);
    assert_eq!(app.exclusive_hold(), [None, None]);
    assert!(app.take_tray_refresh());
    assert!(!app.original_fxsound_running());
    app.handle(&[UiAction::TogglePower]);
    assert_eq!(app.tray_trouble(), None);
}

/// N11's line goes into the guard's log in the tests' own folder, never into the user's
/// `%LOCALAPPDATA%\CrossFX` (wave 5 fix round 1, pb13): a test run on the sitting's PC must not
/// make CrossFX's local folder before any install.
#[cfg(windows)]
#[test]
fn n11s_log_line_goes_to_the_tests_folder_not_the_users() {
    let mut app = App::headless_for_tests();
    let dir = app
        .driver
        .local_dir_for_tests
        .clone()
        .expect("the tests' folder");
    assert!(dir.starts_with(std::env::temp_dir()), "{}", dir.display());
    assert_ne!(Some(dir.clone()), crossfx_core::Settings::local_dir());
    // The line goes where the tests' folder says: here a folder of this test's own inside it, so
    // that the other headless applications' lines (and the log's rotation at its cap, which the
    // shared folder reaches after enough runs) never stand in the way of the read.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let own = dir.join(format!("n11-{}-{nanos}", std::process::id()));
    app.driver.local_dir_for_tests = Some(own.clone());
    app.restarted_after_a_crash();
    let log = std::fs::read_to_string(own.join(crate::guard::GUARD_LOG)).expect("the log");
    let _ = std::fs::remove_dir_all(&own);
    assert_eq!(
        log,
        format!(
            "crossfx {} --after-crash: notice N11: {}\n",
            std::process::id(),
            modes::N11
        )
    );
}

/// A writer that keeps every `write` call apart.
#[derive(Default)]
struct Writes(Vec<Vec<u8>>);

impl std::io::Write for Writes {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.push(buf.to_vec());
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// N11's line reaches the guard's log in one write (n11s-flaky): the tests' headless applications
/// append to one log from parallel threads, and a line in pieces (`writeln!` on an unbuffered
/// file: the text, each argument, the line end) could interleave with another thread's.
#[test]
fn n11s_log_line_is_one_write() {
    let mut writes = Writes::default();
    super::log_n11(&mut writes, 4242).expect("written");
    assert_eq!(
        writes.0,
        [format!("crossfx 4242 --after-crash: notice N11: {}\n", modes::N11).into_bytes()],
        "one write of the whole line"
    );
}

#[test]
fn n11_is_kept_for_the_window_and_shown_once_when_it_comes_up() {
    let mut app = App::headless_for_tests();
    app.restarted_after_a_crash();
    assert!(
        notices(&mut app).is_empty(),
        "hidden: nothing in the window yet"
    );
    app.set_window_shown(true);
    assert_eq!(notices(&mut app), [modes::N11.to_owned()]);
    app.set_window_shown(false);
    app.set_window_shown(true);
    assert!(notices(&mut app).is_empty(), "once");
}

#[test]
fn a_driver_loss_raises_n4_instead_of_n7_with_the_setups_link() {
    if !PLATFORM.audio_modes {
        return;
    }
    let (mut app, _engine) = with_engine();
    app.settings.audio_mode_notice = Some(crossfx_core::audio_mode::UpgradeNotice::Checked);
    let chosen = AudioMode::FxsoundCrossfx;
    app.receive(AudioToUi::AudioMode(resolve(
        &chosen,
        &ours(Some(DriverState::Working), true),
    )));
    let _ = notices(&mut app);
    app.receive(AudioToUi::AudioMode(resolve(&chosen, &ours(None, true))));
    assert_eq!(notices(&mut app), [DriverNotice::Gone.text(Edition::Setup)]);
    assert_eq!(app.state.notice_link, Some(NoticeLink::CrossfxSetup));
    // The `.msi` edition's "is gone" says how the `.msi` brings it back (pb5).
    let (mut app, _engine) = with_engine();
    app.settings.audio_mode_notice = Some(crossfx_core::audio_mode::UpgradeNotice::Checked);
    let msi = |devnode| {
        let mut facts = ours(devnode, true);
        facts.crossfx_driver.edition = Edition::Msi;
        resolve(&chosen, &facts)
    };
    app.receive(AudioToUi::AudioMode(msi(Some(DriverState::Working))));
    let _ = notices(&mut app);
    app.receive(AudioToUi::AudioMode(msi(None)));
    assert_eq!(notices(&mut app), [DriverNotice::Gone.text(Edition::Msi)]);
    assert_eq!(app.state.notice_link, Some(NoticeLink::CrossfxReleases));
}

#[test]
fn a_driver_loss_with_local_files_offers_install_driver_and_names_the_button() {
    if !PLATFORM.audio_modes {
        return;
    }
    let chosen = AudioMode::FxsoundCrossfx;
    for edition in [Edition::Setup, Edition::Msi] {
        let (mut app, _engine) = with_engine();
        app.settings.audio_mode_notice = Some(crossfx_core::audio_mode::UpgradeNotice::Checked);
        app.serve_driver_setup_with(
            crate::app::driver_setup::DriverSetupAvailability {
                helper_present: true,
                package_present: true,
            },
            crate::wake::Waker::new(),
        );
        let mut facts = ours(Some(DriverState::Working), true);
        facts.crossfx_driver.edition = edition;
        app.receive(AudioToUi::AudioMode(resolve(&chosen, &facts)));
        let _ = notices(&mut app);
        facts.crossfx_driver.devnode = None;
        app.receive(AudioToUi::AudioMode(resolve(&chosen, &facts)));
        assert_eq!(
            notices(&mut app),
            [DriverNotice::Gone.text_with(edition, true)],
            "{edition:?}"
        );
        assert_eq!(
            app.state.notice_link,
            Some(NoticeLink::InstallDriver),
            "{edition:?}"
        );
        // Without the helper or package the old installer instructions stay.
        let mut plain = App::headless_for_tests();
        plain.settings.audio_mode_notice = Some(crossfx_core::audio_mode::UpgradeNotice::Checked);
        plain.serve_driver_setup_with(
            crate::app::driver_setup::DriverSetupAvailability::default(),
            crate::wake::Waker::new(),
        );
        let plain_facts = |devnode| {
            let mut facts = ours(devnode, true);
            facts.crossfx_driver.edition = edition;
            facts
        };
        plain.receive(AudioToUi::AudioMode(resolve(
            &chosen,
            &plain_facts(Some(DriverState::Working)),
        )));
        let _ = notices(&mut plain);
        plain.receive(AudioToUi::AudioMode(resolve(&chosen, &plain_facts(None))));
        assert_eq!(notices(&mut plain), [DriverNotice::Gone.text(edition)]);
        assert_eq!(
            plain.state.notice_link,
            Some(if edition == Edition::Msi {
                NoticeLink::CrossfxReleases
            } else {
                NoticeLink::CrossfxSetup
            })
        );
    }
}

#[test]
fn r11s_notice_waits_for_a_driver_still_arriving_then_for_the_window_and_marks_once_seen() {
    if !PLATFORM.audio_modes {
        return;
    }
    // pb4: at the start after the restart the endpoint is not there yet; two seconds later the
    // driver works. Nothing is said, and the restart is judged.
    let (mut app, _engine) = with_engine();
    app.settings.audio_mode_notice = Some(crossfx_core::audio_mode::UpgradeNotice::Checked);
    let start = std::time::Instant::now();
    app.receive(AudioToUi::AudioMode(auto(&after_restart(Some(
        DriverState::NoEndpoint,
    )))));
    assert!(notices(&mut app).is_empty(), "not judged on one resolution");
    assert_eq!(app.settings.fxvad_restart_seen, None);
    app.receive(AudioToUi::AudioMode(auto(&after_restart(Some(
        DriverState::Working,
    )))));
    app.poll_audio_at(start + super::R11_GRACE * 2);
    assert!(notices(&mut app).is_empty());
    assert_eq!(app.settings.fxvad_restart_seen, Some(mark()));

    // pb3, pb4: no driver for the whole wait, at a hidden start. A toast, and the window's notice
    // the first time it is in sight; the mark only then.
    let (mut app, _engine) = with_engine();
    app.settings.audio_mode_notice = Some(crossfx_core::audio_mode::UpgradeNotice::Checked);
    let start = std::time::Instant::now();
    app.receive(AudioToUi::AudioMode(auto(&after_restart(Some(
        DriverState::Problem(52),
    )))));
    assert!(
        app.next_deadline()
            .is_some_and(|due| due <= start + super::R11_GRACE + std::time::Duration::from_secs(1))
    );
    app.poll_audio_at(start + super::R11_GRACE / 2);
    assert!(notices(&mut app).is_empty(), "still waiting");
    app.poll_audio_at(start + super::R11_GRACE * 2);
    assert!(notices(&mut app).is_empty(), "hidden: kept for the window");
    assert_eq!(app.settings.fxvad_restart_seen, None, "not seen yet");
    // Judged once in the run: later resolutions say nothing more of it.
    app.receive(AudioToUi::AudioMode(auto(&after_restart(None))));
    assert!(notices(&mut app).is_empty());
    app.set_window_shown(true);
    assert_eq!(
        notices(&mut app),
        [DriverNotice::NotStartedAfterRestart.text(Edition::Setup)]
    );
    assert_eq!(app.state.notice_link, Some(NoticeLink::CrossfxSetup));
    assert_eq!(app.settings.fxvad_restart_seen, Some(mark()));
    app.set_window_shown(false);
    app.set_window_shown(true);
    assert!(notices(&mut app).is_empty(), "once");

    // A run that never shows it records nothing: the next start judges again.
    let (mut app, _engine) = with_engine();
    app.settings.audio_mode_notice = Some(crossfx_core::audio_mode::UpgradeNotice::Checked);
    let start = std::time::Instant::now();
    app.receive(AudioToUi::AudioMode(auto(&after_restart(None))));
    app.poll_audio_at(start + super::R11_GRACE * 2);
    assert_eq!(app.settings.fxvad_restart_seen, None);
    // And a driver that works after all takes the kept notice back unseen.
    app.receive(AudioToUi::AudioMode(auto(&after_restart(Some(
        DriverState::Working,
    )))));
    app.set_window_shown(true);
    assert!(notices(&mut app).is_empty());
    assert_eq!(app.settings.fxvad_restart_seen, Some(mark()));
}

#[test]
fn the_status_names_the_driver_its_edition_and_the_originals_detection() {
    if !PLATFORM.audio_modes {
        let app = App::headless_for_tests();
        let json = status(&app);
        for key in [
            "fxsound_driver",
            "edition",
            "exclusive_hold",
            "original_fxsound_running",
        ] {
            assert!(json[key].is_null(), "{key} on Linux");
        }
        return;
    }
    let mut app = App::headless_for_tests();
    let json = status(&app);
    assert!(json["fxsound_driver"].is_null() && json["edition"].is_null());
    assert_eq!(json["original_fxsound_running"], false);
    let mut facts = ours(Some(DriverState::Problem(52)), true);
    facts.crossfx_driver.outcome = Some(0);
    facts.crossfx_driver.installed_version = crossfx_core::fxvad::DriverVersion::parse("14.1.0.0");
    facts.crossfx_driver.installed_date = crossfx_core::fxvad::DriverDate::parse_iso("2021-03-17");
    app.receive(AudioToUi::AudioMode(auto(&facts)));
    let json = status(&app);
    assert_eq!(
        json["fxsound_driver"],
        serde_json::json!({
            "present": true,
            "kind": "fxvad",
            "version": "14.1.0.0",
            "date": "2021-03-17",
            "installed_by": "crossfx",
            "problem": "problem_code",
            "problem_code": 52,
            "held_by_other_session": false,
            "last_install_outcome": 0,
        })
    );
    assert_eq!(json["edition"], "setup");
    let text =
        crate::commands::run(&mut app, &[crate::cli::Command::Status { json: false }]).stdout;
    assert!(
        text.contains("fxsound_driver: crossfx fxvad 14.1.0.0 (2021-03-17), problem_code 52\n"),
        "{text}"
    );
    // The version is the installed driver's, as CrossFX's record keeps it, never this build's pin
    // (pb17): an older driver still installed says so, and a record that holds none says nothing.
    facts.crossfx_driver.installed_version = crossfx_core::fxvad::DriverVersion::parse("14.0.2.0");
    facts.crossfx_driver.installed_date = crossfx_core::fxvad::DriverDate::parse_iso("2020-05-06");
    app.receive(AudioToUi::AudioMode(auto(&facts)));
    let json = status(&app);
    assert_eq!(json["fxsound_driver"]["version"], "14.0.2.0");
    assert_eq!(json["fxsound_driver"]["date"], "2020-05-06");
    facts.crossfx_driver.installed_version = None;
    facts.crossfx_driver.installed_date = None;
    app.receive(AudioToUi::AudioMode(auto(&facts)));
    let json = status(&app);
    assert!(json["fxsound_driver"]["version"].is_null());
    assert!(json["fxsound_driver"]["date"].is_null());
    let text =
        crate::commands::run(&mut app, &[crate::cli::Command::Status { json: false }]).stdout;
    assert!(
        text.contains("fxsound_driver: crossfx fxvad, problem_code 52\n"),
        "{text}"
    );
    // Another program's DFX driver, held by another session.
    let mut facts = theirs(Some(DriverState::HeldElsewhere));
    facts.other_kind = Some(crossfx_core::fxvad::DriverKind::Dfx);
    app.receive(AudioToUi::AudioMode(auto(&facts)));
    let json = status(&app);
    let driver = &json["fxsound_driver"];
    assert_eq!(driver["installed_by"], "other");
    assert_eq!(driver["kind"], "dfx");
    assert!(driver["version"].is_null());
    assert_eq!(driver["held_by_other_session"], true);
    assert_eq!(driver["problem"], "other_session");
    // None at all.
    app.receive(AudioToUi::AudioMode(auto(&theirs(None))));
    let json = status(&app);
    assert_eq!(json["fxsound_driver"]["present"], false);
    assert!(json["fxsound_driver"]["installed_by"].is_null());
    let text =
        crate::commands::run(&mut app, &[crate::cli::Command::Status { json: false }]).stdout;
    assert!(text.contains("fxsound_driver: none\n"), "{text}");
}

/// `--status --json`, parsed.
fn status(app: &App) -> serde_json::Value {
    serde_json::from_str(&crate::commands::status_json(app)).expect("JSON")
}

// ---- the devices' and the program's names (rev 2 §4.9; the owner's decision of 2026-12-06) ----

fn names(device: Option<&str>, given_back_to: Option<&str>) -> TroubleNames {
    TroubleNames {
        device: device.map(str::to_owned),
        given_back_to: given_back_to.map(str::to_owned),
        program: None,
    }
}

#[test]
fn n1_to_n3_and_n9_name_their_devices_where_the_engine_knows_them() {
    let speakers = "Speakers (Realtek(R) Audio)";
    let fxsound = "FxSound Speakers (FxSound Audio Enhancer)";
    let exclusive = |direction, hold, names: &TroubleNames| {
        LaneTrouble::Exclusive { direction, hold }.notice(Some(names))
    };
    // N1: the virtual device held and the real one the sound went back to.
    assert_eq!(
        exclusive(
            DeviceDirection::Output,
            Hold::VirtualDevice,
            &names(Some(fxsound), Some(speakers))
        ),
        (
            tr_args(N1_NAMED, &[fxsound, speakers]),
            Some(NoticeLink::TryAgain)
        )
    );
    // N1 needs both: with one name only, today's wording.
    for half in [names(Some(fxsound), None), names(None, Some(speakers))] {
        assert_eq!(
            exclusive(DeviceDirection::Output, Hold::VirtualDevice, &half).0,
            modes::N1
        );
    }
    // N2 and N3 name the device held.
    assert_eq!(
        exclusive(
            DeviceDirection::Output,
            Hold::Device,
            &names(Some(speakers), None)
        )
        .0,
        tr_args(N2_NAMED, &[speakers])
    );
    for hold in [Hold::VirtualDevice, Hold::Device] {
        assert_eq!(
            exclusive(
                DeviceDirection::Input,
                hold,
                &names(Some("CABLE In 16ch"), None)
            )
            .0,
            tr_args(N3_NAMED, &["CABLE In 16ch"])
        );
        assert_eq!(
            exclusive(DeviceDirection::Input, hold, &names(None, None)).0,
            modes::N3
        );
    }
    // N9 names the device; N8 names none.
    assert_eq!(
        LaneTrouble::Aside(Aside::AnotherSession)
            .notice(Some(&names(Some(fxsound), None)))
            .0,
        tr_args(N9_NAMED, &[fxsound])
    );
    assert_eq!(
        LaneTrouble::Aside(Aside::AnotherProgram)
            .notice(Some(&names(Some(fxsound), None)))
            .0,
        modes::N8
    );
    // Every named text keeps the name whole and in its place.
    for key in [N2_NAMED, N3_NAMED, N9_NAMED] {
        assert_eq!(key.matches("%s").count(), 1, "{key}");
    }
    assert_eq!(N1_NAMED.matches("%s").count(), 2);
}

#[test]
fn the_engines_device_names_reach_the_notices_and_stand_with_them() {
    let (mut app, _engine) = with_engine();
    app.set_window_shown(true);
    let fxsound = "FxSound Speakers (FxSound Audio Enhancer)";
    let speakers = "Speakers (Realtek(R) Audio)";
    // The engine's names, then its error: N1 says both.
    app.receive(AudioToUi::TroubleDevices {
        direction: DeviceDirection::Output,
        device: Some(fxsound.to_owned()),
        given_back_to: Some(speakers.to_owned()),
        program: None,
    });
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::VirtualDeviceInExclusiveUse.to_string(),
    });
    let named = tr_args(N1_NAMED, &[fxsound, speakers]);
    assert_eq!(notices(&mut app), std::slice::from_ref(&named));
    // It stands with its names past its four seconds.
    let later = std::time::Instant::now() + crossfx_ui::state::NOTICE_LIFETIME;
    app.poll_audio_at(later);
    assert_eq!(app.state.notification.as_deref(), Some(named.as_str()));
    // The lane processes: the names go with the hold, and the next hold without names says
    // today's wording.
    processing(&mut app, DeviceDirection::Output);
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::DeviceInExclusiveUse.to_string(),
    });
    assert_eq!(notices(&mut app), [modes::N2.to_owned()]);
    processing(&mut app, DeviceDirection::Output);

    // The microphone's names are its own lane's: N3 with the device held.
    app.receive(AudioToUi::TroubleDevices {
        direction: DeviceDirection::Input,
        device: Some("Microphone (fifine)".to_owned()),
        given_back_to: None,
        program: None,
    });
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Input),
        message: crossfx_audio::AudioError::DeviceInExclusiveUse.to_string(),
    });
    assert_eq!(
        notices(&mut app),
        [tr_args(N3_NAMED, &["Microphone (fifine)"])]
    );

    // N9 with the device another session's CrossFX uses; no name known: today's N9.
    let (mut app, _engine) = with_engine();
    app.receive(AudioToUi::TroubleDevices {
        direction: DeviceDirection::Output,
        device: Some(fxsound.to_owned()),
        given_back_to: None,
        program: None,
    });
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::SteppedAsideForAnotherSession.to_string(),
    });
    assert_eq!(notices(&mut app), [tr_args(N9_NAMED, &[fxsound])]);
    app.driver_power_off();
    app.receive(AudioToUi::TroubleDevices {
        direction: DeviceDirection::Output,
        device: None,
        given_back_to: None,
        program: None,
    });
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::SteppedAsideForAnotherSession.to_string(),
    });
    assert_eq!(notices(&mut app), [modes::N9.to_owned()]);
}

#[test]
fn n10s_button_names_its_program_and_acts_on_it_alone() {
    use crossfx_ui::state::{
        STEP_ASIDE_FOR, STEP_ASIDE_NAME_CHARS, elide_program_name, step_aside_label,
    };
    let (mut app, engine) = with_engine();
    app.set_window_shown(true);
    app.receive(AudioToUi::ProbableProcessor {
        name: "SteelSeriesSonar.exe".to_owned(),
        device: "FxSound Speakers".to_owned(),
    });
    let link = app.state.notice_link.clone().expect("N10's button");
    assert_eq!(
        link,
        NoticeLink::StepAside("SteelSeriesSonar.exe".to_owned())
    );
    // The button names the program, elided; the notice keeps the whole name.
    assert_eq!(link.label(), step_aside_label("SteelSeriesSonar.exe"));
    assert_eq!(
        link.label(),
        crossfx_core::i18n::tr_args(
            STEP_ASIDE_FOR,
            &[&elide_program_name("SteelSeriesSonar.exe")]
        )
    );
    let elided = elide_program_name("SteelSeriesSonar.exe");
    assert_eq!(elided.chars().count(), STEP_ASIDE_NAME_CHARS);
    assert!(
        elided.ends_with('…') && "SteelSeriesSonar.exe".starts_with(elided.trim_end_matches('…'))
    );
    assert_eq!(elide_program_name("Sonar.exe"), "Sonar.exe");
    assert!(
        app.state
            .notification
            .as_deref()
            .is_some_and(|text| text.contains("SteelSeriesSonar.exe"))
    );
    // A button of another program's notice (answered or replaced) does nothing.
    let _ = engine.take_sent();
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::StepAside(
        "Other.exe".to_owned(),
    ))]);
    assert!(engine.take_sent().is_empty());
    assert!(app.settings.known_processors.is_empty());
    // Its own acts on it.
    app.receive(AudioToUi::ProbableProcessor {
        name: "SteelSeriesSonar.exe".to_owned(),
        device: "FxSound Speakers".to_owned(),
    });
    app.handle(&[UiAction::OpenNoticeLink(link)]);
    assert_eq!(
        engine.take_sent(),
        [UiToAudio::StepAsideFor("SteelSeriesSonar.exe".to_owned())]
    );
    assert_eq!(app.settings.known_processors, ["SteelSeriesSonar.exe"]);
}

#[test]
fn n10_goes_by_itself_once_the_program_has_gone_and_is_forgotten_unseen() {
    // Finding o1: the owner's window kept the notice of a program that had ended.
    let hint = |name: &str| AudioToUi::ProbableProcessor {
        name: name.to_owned(),
        device: "FxSound Speakers".to_owned(),
    };
    let gone = |name: &str| AudioToUi::ProcessorGone {
        name: name.to_owned(),
    };
    let sonar = modes::n10("Sonar.exe", "FxSound Speakers");
    let (mut app, _engine) = with_engine();
    // Not shown yet: forgotten.
    app.receive(hint("Sonar.exe"));
    app.receive(gone("Sonar.exe"));
    app.set_window_shown(true);
    assert_eq!(app.state.notification, None);
    assert!(notices(&mut app).is_empty());
    // Up: it goes, with its button, and may come once more.
    app.receive(hint("Sonar.exe"));
    assert_eq!(app.state.notification.as_deref(), Some(sonar.as_str()));
    app.receive(gone("SONAR.exe"));
    app.poll_audio();
    assert_eq!(app.state.notification, None);
    assert_eq!(app.state.notice_link, None);
    app.receive(hint("Sonar.exe"));
    assert_eq!(notices(&mut app), [sonar.clone(), sonar.clone()]);
    // Another program's notice does not take this one's place for good, nor its end this one.
    app.receive(hint("Other.exe"));
    app.receive(gone("Other.exe"));
    app.poll_audio();
    assert_eq!(app.state.notification.as_deref(), Some(sonar.as_str()));
    // Dismissed: down, nothing sent; the engine decides whether it asks once more in the run
    // (after the program had gone), and then it is asked (1.1.5, the design's item 7).
    app.handle(&[UiAction::DismissNotice]);
    app.poll_audio();
    assert_eq!(app.state.notification, None);
    app.receive(gone("Sonar.exe"));
    let _ = notices(&mut app);
    app.receive(hint("Sonar.exe"));
    assert_eq!(notices(&mut app), [sonar]);
}

/// A sink that keeps every desktop notification whole.
struct Toasts(crossbeam_channel::Sender<crate::notify::Message>);

impl crate::notify::Sink for Toasts {
    fn deliver(&mut self, message: &crate::notify::Message, _: Option<u32>) -> Option<u32> {
        let _ = self.0.send(message.clone());
        Some(1)
    }
}

/// An application with an engine whose desktop notifications are read back.
fn with_toasts() -> (
    App,
    FakeEngine,
    crossbeam_channel::Receiver<crate::notify::Message>,
) {
    let (mut app, engine) = with_engine();
    let (tx, rx) = crossbeam_channel::unbounded();
    app.notifier = crate::notify::Notifier::with_sink(false, Toasts(tx));
    (app, engine, rx)
}

/// What the desktop was sent until now: the notifier's thread delivers, so a marker of the test's
/// own closes the list.
fn toasts(app: &App, rx: &crossbeam_channel::Receiver<crate::notify::Message>) -> Vec<String> {
    let _ = app
        .notifier
        .notify(crate::notify::Message::new("-- marker --"));
    let mut said = Vec::new();
    while let Ok(message) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
        if message.body == "-- marker --" {
            break;
        }
        assert!(
            message.opens_window,
            "N10's toast opens the window: {message:?}"
        );
        assert!(message.link.is_none());
        said.push(message.body);
    }
    said
}

/// N10 while the window is out of sight (the owner's answer of 2026-12-16): a desktop
/// notification as well, once per program in a run, whose click opens the window — where the
/// question stands. Never while the window is in sight.
#[test]
fn n10_out_of_sight_is_a_desktop_notification_once_per_program_in_a_run() {
    let hint = |name: &str| AudioToUi::ProbableProcessor {
        name: name.to_owned(),
        device: "FxSound Speakers".to_owned(),
    };
    let gone = |name: &str| AudioToUi::ProcessorGone {
        name: name.to_owned(),
    };
    // In the tray.
    let (mut app, _engine, rx) = with_toasts();
    app.receive(hint("Sonar.exe"));
    assert_eq!(toasts(&app, &rx), [modes::n10_toast("Sonar.exe")]);
    // Asked again in the run: once is enough for the desktop.
    app.receive(gone("Sonar.exe"));
    app.receive(hint("SONAR.exe"));
    assert_eq!(toasts(&app, &rx), Vec::<String>::new());
    // Another program has its own.
    app.receive(hint("Krisp.exe"));
    assert_eq!(toasts(&app, &rx), [modes::n10_toast("Krisp.exe")]);
    // The click brings the window up: the question stands there.
    app.set_window_shown(true);
    assert_eq!(
        app.state.notification.as_deref(),
        Some(modes::n10("Krisp.exe", "FxSound Speakers").as_str())
    );
    // In sight: the window alone says it.
    app.receive(hint("Voicemod.exe"));
    assert_eq!(toasts(&app, &rx), Vec::<String>::new());
    // Behind a minimised window: out of sight.
    let (mut app, _engine, rx) = with_toasts();
    app.set_window_shown(true);
    app.set_window_minimised(true);
    app.receive(hint("Sonar.exe"));
    assert_eq!(toasts(&app, &rx), [modes::n10_toast("Sonar.exe")]);
    // A run restarted after a crash whose N11 toast went out: N10's never replaces it (pb16),
    // and the question stands in the window when it is next in sight (review y-6).
    let (mut app, _engine, rx) = with_toasts();
    app.driver.crash_toasted = true;
    app.receive(hint("Sonar.exe"));
    assert_eq!(toasts(&app, &rx), Vec::<String>::new());
    app.set_window_shown(true);
    assert_eq!(
        app.state.notification.as_deref(),
        Some(modes::n10("Sonar.exe", "FxSound Speakers").as_str())
    );
}

/// N8 of a program the user let process the sound: it names the program and the FxSound device,
/// stands with "Process in CrossFX again", and the tray and the selector say "Stopped: <program>
/// processes the sound" — until the lane processes again.
#[test]
fn n8_of_a_processor_names_it_and_process_again_tells_the_engine() {
    use crossfx_ui::modes::{Halt, N8_PROCESSOR, STOPPED_PROCESSOR};
    let (mut app, engine) = with_engine();
    app.set_window_shown(true);
    app.receive(AudioToUi::TroubleDevices {
        direction: DeviceDirection::Output,
        device: Some("FxSound Speakers".to_owned()),
        given_back_to: None,
        program: Some("Sonar.exe".to_owned()),
    });
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::SteppedAsideForProcessor.to_string(),
    });
    let text = tr_args(N8_PROCESSOR, &["Sonar.exe", "FxSound Speakers"]);
    assert_eq!(notices(&mut app), std::slice::from_ref(&text));
    assert_eq!(app.state.notice_link, Some(NoticeLink::ProcessAgain));
    assert_eq!(app.stands_aside(), Some(Aside::Processor));
    assert_eq!(app.stands_aside_for(), Some("Sonar.exe"));
    let stopped = tr_args(STOPPED_PROCESSOR, &["Sonar.exe"]);
    app.state.power = true;
    assert_eq!(app.tray_trouble().as_deref(), Some(stopped.as_str()));
    assert_eq!(
        app.modes_halt(),
        Some(Halt::Processor("Sonar.exe".to_owned()))
    );
    // It stands past its four seconds.
    let later = std::time::Instant::now() + crossfx_ui::state::NOTICE_LIFETIME;
    app.poll_audio_at(later);
    assert_eq!(app.state.notification.as_deref(), Some(text.as_str()));
    // "Process in CrossFX again": the engine is told; the notice goes down and stays down.
    let _ = engine.take_sent();
    app.handle(&[UiAction::OpenNoticeLink(NoticeLink::ProcessAgain)]);
    assert_eq!(engine.take_sent(), [UiToAudio::ProcessAgain]);
    app.poll_audio_at(later + crossfx_ui::state::NOTICE_LIFETIME);
    assert_eq!(app.state.notification, None);
    // The lane processes: nothing stops it any more.
    processing(&mut app, DeviceDirection::Output);
    assert_eq!(app.stands_aside(), None);
    assert_eq!(app.tray_trouble(), None);
    assert_eq!(app.modes_halt(), None);
    // Without the names (none heard): the fight guard's wording, still with its own button.
    let (mut app, _engine) = with_engine();
    app.receive(AudioToUi::Error {
        direction: Some(DeviceDirection::Output),
        message: crossfx_audio::AudioError::SteppedAsideForProcessor.to_string(),
    });
    assert_eq!(notices(&mut app), [modes::N8.to_owned()]);
    assert_eq!(app.state.notice_link, Some(NoticeLink::ProcessAgain));
}

/// The stand-aside the engine ends by itself is said in the window: the program closed, or it
/// processes nothing (rule 5) — now with the window in sight, else the first time it is.
#[test]
fn a_stand_aside_that_ends_by_itself_is_said_in_the_window() {
    use crossfx_core::messages::AsideEnd;
    use crossfx_ui::modes::{PROCESSOR_CLOSED, PROCESSOR_IDLE};
    let ended = |why| AudioToUi::StepAsideEnded {
        name: "Sonar.exe".to_owned(),
        device: "FxSound Speakers".to_owned(),
        why,
    };
    let (mut app, _engine) = with_engine();
    app.set_window_shown(true);
    app.receive(ended(AsideEnd::Closed));
    assert_eq!(
        notices(&mut app),
        [tr_args(PROCESSOR_CLOSED, &["Sonar.exe"])]
    );
    assert_eq!(app.state.notice_link, None);
    app.receive(ended(AsideEnd::NotProcessing));
    assert_eq!(
        notices(&mut app),
        [tr_args(PROCESSOR_IDLE, &["Sonar.exe", "FxSound Speakers"])]
    );
    // In the tray: kept for the window.
    let (mut app, _engine) = with_engine();
    app.receive(ended(AsideEnd::Closed));
    assert!(notices(&mut app).is_empty());
    app.set_window_shown(true);
    assert_eq!(
        notices(&mut app),
        [tr_args(PROCESSOR_CLOSED, &["Sonar.exe"])]
    );
}
