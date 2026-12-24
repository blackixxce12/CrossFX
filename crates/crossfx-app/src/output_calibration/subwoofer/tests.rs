//! The page's rules, on readings made up here: what is asked for, shown, previewed and kept.

use std::time::{Duration, Instant};

use super::super::tests::{DEVICE, measure_requests, mic_context, open_with, stereo, surround};
use super::super::{Context, Listener, OcAction, OutputCalibrationView};
use super::*;
use crossfx_core::calibration::{Layout, MEASURE_PENDING_LIMIT, ProbeReport};
use crossfx_ui::dialogs::output_calibration::subwoofer::{
    SUB_BLUETOOTH, SUB_NO_CHANNEL, SUB_WEAK_BASS,
};
use crossfx_ui::dialogs::output_calibration::{EFFECT_OUTDATED, POWER_OFF, REFUSAL_NOT_RAW};

/// A room: the subwoofer `late_ms` after the fronts and `loud_db` over them, turned round or not;
/// the fronts fall under 70 Hz.
fn reading(late_ms: f64, loud_db: f64, inverted: bool) -> SubReading {
    let grid = crossfx_dsp::subwoofer::grid();
    let front = grid
        .iter()
        .map(|&hz| [(hz / 70.0).min(1.0).powi(2) as f32, 0.0]);
    let sub = grid.iter().map(|&hz| {
        let loud = 10.0_f64.powf(loud_db / 20.0) * if inverted { -1.0 } else { 1.0 };
        let angle = -std::f64::consts::TAU * hz * late_ms * 0.001;
        [(loud * angle.cos()) as f32, (loud * angle.sin()) as f32]
    });
    SubReading {
        front: front.collect(),
        sub: sub.collect(),
        snr_db: 45.0,
    }
}

fn on_page(layout: Layout, context: Context) -> (Wizard, Instant) {
    let (mut wizard, now) = open_with(layout, context);
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    assert_eq!(wizard.page(), OcPage::Measure);
    assert!(wizard.view().offers.subwoofer);
    wizard.act(OcAction::Subwoofer(SubwooferAction::Open), now);
    assert_eq!(wizard.page(), OcPage::Subwoofer);
    (wizard, now)
}

fn act(wizard: &mut Wizard, action: SubwooferAction, now: Instant) -> Vec<Command> {
    wizard.act(OcAction::Subwoofer(action), now)
}

/// The engine's answer to the request `commands` ask for.
fn answer(
    wizard: &mut Wizard,
    commands: &[Command],
    outcome: Result<SubReading, MeasureFault>,
) -> Vec<Command> {
    let request = measure_requests(commands).pop().expect("a request");
    assert_eq!(request.kind, MeasureKind::Sub);
    assert_eq!(request.device, DEVICE);
    wizard.measured(request.generation, outcome.map(MeasureOutcome::Sub))
}

/// Both runs with the same reading; what the second one leads to.
fn measure(wizard: &mut Wizard, reading: &SubReading, now: Instant) -> Vec<Command> {
    let commands = act(wizard, SubwooferAction::Measure, now);
    assert!(message(wizard).contains("1 of 2"));
    let commands = answer(wizard, &commands, Ok(reading.clone()));
    assert!(message(wizard).contains("2 of 2"), "the second by itself");
    answer(wizard, &commands, Ok(reading.clone()))
}

fn page(view: &OutputCalibrationView) -> &SubwooferView {
    view.subwoofer_page.as_ref().expect("the page")
}

fn message(wizard: &Wizard) -> String {
    wizard.view().message.unwrap_or_default()
}

fn previewed(commands: &[Command]) -> Option<OutputCalibration> {
    let preview = commands.iter().rev().find_map(|command| match command {
        Command::Preview(entry) => Some(entry.clone()),
        _ => None,
    });
    preview.expect("a preview, or its end")
}

fn saved(commands: &[Command]) -> OutputCalibration {
    let entry = commands.iter().find_map(|command| match command {
        Command::Save(entry) => Some(entry.clone()),
        _ => None,
    });
    entry.expect("saved")
}

fn with_entry(change: impl FnOnce(&mut OutputCalibration)) -> Context {
    let mut entry = OutputCalibration::new(DEVICE, "");
    change(&mut entry);
    Context {
        table: vec![entry],
        ..mic_context()
    }
}

fn delay(entry: &OutputCalibration, key: &str) -> f32 {
    entry.delays_ms.get(key).copied().unwrap_or(0.0)
}

#[test]
fn two_runs_find_a_late_subwoofer_and_save_makes_the_others_wait() {
    let (mut wizard, now) = on_page(surround(), mic_context());
    let commands = measure(&mut wizard, &reading(5.0, 0.0, false), now);
    let preview = previewed(&commands).expect("it plays at once");
    for key in ["FL", "FR", "FC", "SL", "SR"] {
        assert!(
            (delay(&preview, key) - 5.0).abs() < 0.1,
            "{key}: {preview:?}"
        );
    }
    assert_eq!(delay(&preview, "LFE"), 0.0);
    assert!(preview.timing_on && preview.invert.is_empty() && preview.levels_db.is_empty());

    let view = wizard.view();
    let result = page(&view).result.clone().expect("a result");
    assert_eq!(result.found, [tr_args(SUB_LATER, &["5.0"])]);
    assert_eq!(result.effect[1], tr_args(SUB_OTHERS, &["5.0"]));
    assert!(result.can_save && result.lower.is_none());
    assert!(!page(&view).can_louder && page(&view).can_measure);

    let commands = act(&mut wizard, SubwooferAction::Save, now);
    assert_eq!(saved(&commands), preview);
    assert_eq!(previewed(&commands), None);
    assert_eq!(wizard.page(), OcPage::Start);
    assert_eq!(wizard.draft().delays_ms, preview.delays_ms);

    // Once more: the measurement went past what is saved, and there is nothing left to do.
    wizard.act(OcAction::OpenMeasure, now);
    act(&mut wizard, SubwooferAction::Open, now);
    let commands = measure(&mut wizard, &reading(5.0, 0.0, false), now);
    assert_eq!(previewed(&commands), None);
    assert_eq!(message(&wizard), SUB_NOTHING);
    let view = wizard.view();
    assert!(!page(&view).result.as_ref().unwrap().can_save);
    assert!(act(&mut wizard, SubwooferAction::Save, now).is_empty());
}

#[test]
fn an_early_subwoofer_waits_and_the_speakers_keep_their_differences() {
    let context = with_entry(|entry| {
        entry.timing_on = true;
        for (key, ms) in [("FL", 1.0), ("FR", 2.0), ("SL", 6.0), ("LFE", 9.0)] {
            entry.delays_ms.insert(key.to_owned(), ms);
        }
    });
    // Both are counted from the fronts' mean, 1.5 ms, and not from the 9 ms there were.
    let (mut wizard, now) = on_page(surround(), context.clone());
    let commands = measure(&mut wizard, &reading(-4.0, 0.0, false), now);
    let entry = previewed(&commands).expect("a change");
    assert!((delay(&entry, "LFE") - 5.5).abs() < 0.1, "{entry:?}");
    let keys = ["FL", "FR", "FC", "SL", "SR"];
    assert_eq!(
        keys.map(|key| delay(&entry, key)),
        [1.0, 2.0, 0.0, 6.0, 0.0]
    );

    let (mut wizard, now) = on_page(surround(), context);
    let commands = measure(&mut wizard, &reading(4.0, 0.0, false), now);
    let entry = previewed(&commands).expect("a change");
    assert_eq!(delay(&entry, "LFE"), 0.0);
    let first = delay(&entry, "FC");
    assert!((first - 2.5).abs() < 0.1, "{entry:?}");
    let apart = keys.map(|key| ((delay(&entry, key) - first) * 100.0).round() / 100.0);
    assert_eq!(apart, [1.0, 2.0, 0.0, 6.0, 0.0]);
}

#[test]
fn a_difference_past_the_delays_there_are_is_said_and_not_kept() {
    for (late, others) in [(26.0, 0.0), (-26.0, 0.0), (12.0, 15.0)] {
        let context = with_entry(|entry| {
            entry.timing_on = true;
            entry.delays_ms.insert("SL".to_owned(), others);
        });
        let (mut wizard, now) = on_page(surround(), context);
        let commands = measure(&mut wizard, &reading(late, 0.0, false), now);
        assert_eq!(previewed(&commands), None, "{late}");
        assert_eq!(message(&wizard), SUB_TOO_FAR);
        assert!(act(&mut wizard, SubwooferAction::Save, now).is_empty());
    }
}

#[test]
fn the_polarity_is_a_tick_and_goes_against_the_fronts_as_they_are_saved() {
    let turned_lfe = |entry: &OutputCalibration| turned(entry, Position::Lfe);
    // The subwoofer's cable the wrong way round, or the fronts' polarity turned and the
    // subwoofer's not: either way its own has to be turned.
    for fronts_turned in [false, true] {
        let context = with_entry(|entry| {
            entry.speakers_on = true;
            entry.swap_front = true;
            if fronts_turned {
                entry.invert = vec!["FL".to_owned(), "FR".to_owned()];
            }
        });
        let (mut wizard, now) = on_page(surround(), context.clone());
        let commands = measure(&mut wizard, &reading(0.0, 0.0, !fronts_turned), now);
        let entry = previewed(&commands).expect("a polarity to turn");
        assert!(turned_lfe(&entry) && entry.swap_front && entry.speakers_on);
        let result = page(&wizard.view()).result.clone().expect("a result");
        // The tick is the subwoofer against the fronts, as they are wired.
        assert_eq!(result.turn, Some(!fronts_turned), "{result:?}");
        // The other way round only a delay is left, and it does what it can.
        let commands = act(&mut wizard, SubwooferAction::Turn(fronts_turned), now);
        assert!(previewed(&commands).is_none_or(|entry| !turned_lfe(&entry)));
        let commands = act(&mut wizard, SubwooferAction::Turn(!fronts_turned), now);
        assert_eq!(previewed(&commands).as_ref(), Some(&entry));
        assert_eq!(saved(&act(&mut wizard, SubwooferAction::Save, now)), entry);

        // Where they already agree nothing is touched.
        let (mut wizard, now) = on_page(surround(), context);
        let commands = measure(&mut wizard, &reading(0.0, 0.0, fronts_turned), now);
        assert_eq!(previewed(&commands), None);
        assert_eq!(message(&wizard), SUB_NOTHING);
    }
}

#[test]
fn a_speakers_part_switched_off_stays_off_and_only_the_delay_is_offered() {
    let context = with_entry(|entry| {
        entry.speakers_on = false;
        entry.levels_db.insert("FL".to_owned(), -3.0);
    });
    let (mut wizard, now) = on_page(surround(), context);
    let commands = measure(&mut wizard, &reading(3.0, 9.0, true), now);
    let result = page(&wizard.view()).result.clone().expect("a result");
    assert_eq!((result.turn, result.lower), (None, None));
    if let Some(entry) = previewed(&commands) {
        assert!(!entry.speakers_on && entry.invert.is_empty(), "{entry:?}");
    }
}

#[test]
fn speakers_of_another_layout_keep_their_differences_too() {
    let with = |delays: &[(&str, f32)]| {
        with_entry(|entry| {
            entry.timing_on = true;
            for &(key, ms) in delays {
                entry.delays_ms.insert(key.to_owned(), ms);
            }
        })
    };
    // Measured with rear speakers, which this layout has not.
    let context = with(&[("RL", 2.0), ("RR", 2.0), ("RC", 18.0), ("other", 2.0)]);
    let (mut wizard, now) = on_page(surround(), context.clone());
    let commands = measure(&mut wizard, &reading(5.0, 0.0, false), now);
    let entry = previewed(&commands).expect("a change");
    assert!((delay(&entry, "FL") - 5.0).abs() < 0.1, "{entry:?}");
    for key in ["RL", "RR"] {
        let apart = delay(&entry, key) - delay(&entry, "FL");
        assert!((apart - 2.0).abs() < 0.02, "{key}: {entry:?}");
    }
    assert_eq!((delay(&entry, "LFE"), delay(&entry, "RC")), (0.0, 20.0));
    assert_eq!(delay(&entry, "other"), 2.0, "no speaker's name");

    // Nobody here has to wait: they stay as they are.
    let (mut wizard, now) = on_page(surround(), context);
    let commands = measure(&mut wizard, &reading(-4.0, 0.0, false), now);
    let entry = previewed(&commands).expect("a change");
    assert_eq!(
        ["RL", "RR", "RC"].map(|key| delay(&entry, key)),
        [2.0, 2.0, 18.0]
    );

    // A delay all of this layout's speakers share is taken off, and off the others with it.
    let all = ["FL", "FR", "FC", "SL", "SR", "LFE"].map(|key| (key, 3.0));
    let context = with(&[&all[..], &[("RL", 5.0), ("RR", 1.0)]].concat());
    let (mut wizard, now) = on_page(surround(), context);
    let commands = measure(&mut wizard, &reading(-4.0, 0.0, false), now);
    let entry = previewed(&commands).expect("a change");
    assert_eq!(
        ["FL", "RL", "RR"].map(|key| delay(&entry, key)),
        [0.0, 2.0, 0.0]
    );
    assert!(
        !entry.delays_ms.contains_key("RR"),
        "no delay is kept as none"
    );
}

#[test]
fn delays_switched_off_are_not_switched_on_again() {
    let off = with_entry(|entry| {
        entry.timing_on = false;
        entry.delays_ms.insert("FC".to_owned(), 5.0);
    });
    // The subwoofer needs a delay: it alone gets one, and the page says what becomes of the others.
    let (mut wizard, now) = on_page(surround(), off.clone());
    let commands = measure(&mut wizard, &reading(-4.0, 0.0, false), now);
    let entry = previewed(&commands).expect("a delay");
    assert!((delay(&entry, "LFE") - 4.0).abs() < 0.1, "{entry:?}");
    assert!(entry.timing_on && delay(&entry, "FC") == 0.0, "{entry:?}");
    let result = page(&wizard.view()).result.clone().expect("a result");
    assert!(result.effect.contains(&tr(SUB_OFF_DELAYS)), "{result:?}");

    // Only the polarity is wrong: the delays stay as they are, and off.
    let (mut wizard, now) = on_page(surround(), off);
    let commands = measure(&mut wizard, &reading(0.0, 0.0, true), now);
    let entry = previewed(&commands).expect("a polarity to turn");
    assert!(turned(&entry, Position::Lfe));
    assert!(!entry.timing_on && delay(&entry, "FC") == 5.0, "{entry:?}");
    let result = page(&wizard.view()).result.clone().expect("a result");
    assert!(!result.effect.contains(&tr(SUB_OFF_DELAYS)), "{result:?}");

    // Those that play are kept, and nothing is said of them.
    let on = with_entry(|entry| {
        entry.timing_on = true;
        entry.delays_ms.insert("FC".to_owned(), 5.0);
    });
    let (mut wizard, now) = on_page(surround(), on);
    let commands = measure(&mut wizard, &reading(-4.0, 0.0, false), now);
    let entry = previewed(&commands).expect("a delay");
    assert_eq!(delay(&entry, "FC"), 5.0);
    let result = page(&wizard.view()).result.clone().expect("a result");
    assert!(!result.effect.contains(&tr(SUB_OFF_DELAYS)), "{result:?}");
}

#[test]
fn a_loud_subwoofer_is_turned_down_only_by_its_tick_and_a_quiet_one_never_up() {
    let (mut wizard, now) = on_page(surround(), mic_context());
    let commands = measure(&mut wizard, &reading(0.0, 10.0, false), now);
    assert_eq!(previewed(&commands), None, "nothing by itself");
    let result = page(&wizard.view()).result.clone().expect("a result");
    let (down, on) = result.lower.expect("the subwoofer is the louder");
    assert!((down - 10.0).abs() < 1.0 && !on && !result.can_save);
    let commands = act(&mut wizard, SubwooferAction::Lower(true), now);
    let entry = previewed(&commands).expect("turned down");
    assert_eq!(entry.levels_db.get("LFE"), Some(&-down));
    assert!(entry.speakers_on && entry.delays_ms.is_empty());
    assert_eq!(saved(&act(&mut wizard, SubwooferAction::Save, now)), entry);

    let (mut wizard, now) = on_page(surround(), mic_context());
    let commands = measure(&mut wizard, &reading(0.0, -8.0, false), now);
    assert_eq!(previewed(&commands), None);
    let result = page(&wizard.view()).result.clone().expect("a result");
    assert_eq!(result.lower, None);
    assert!(
        result.advice[0].contains("subwoofer up by about 8"),
        "{result:?}"
    );
}

#[test]
fn where_it_is_not_possible_the_page_says_why_and_measures_nothing() {
    let refused = |layout: Layout, context: Context, why: &str| {
        let (mut wizard, now) = on_page(layout, context);
        assert_eq!(message(&wizard), why);
        assert!(!page(&wizard.view()).can_measure);
        assert!(act(&mut wizard, SubwooferAction::Measure, now).is_empty());
        assert!(!wizard.is_live());
    };
    refused(stereo(), mic_context(), SUB_NO_CHANNEL);
    let centre = Layout::new(&[Some(Position::FrontCentre), Some(Position::Lfe)]);
    refused(centre, mic_context(), SUB_NO_CHANNEL);
    let opposite = with_entry(|entry| entry.invert = vec!["FR".to_owned()]);
    refused(surround(), opposite, SUB_OPPOSITE_FRONTS);
    let off = Context {
        power_off: true,
        ..mic_context()
    };
    refused(surround(), off, POWER_OFF);

    // What comes up while the page is open.
    let (mut wizard, now) = on_page(surround(), mic_context());
    measure(&mut wizard, &reading(5.0, 0.0, false), now);
    wizard.set_context(Context {
        effect_outdated: true,
        ..mic_context()
    });
    assert_eq!(message(&wizard), EFFECT_OUTDATED);
    assert!(!page(&wizard.view()).result.as_ref().unwrap().can_save);
    assert!(act(&mut wizard, SubwooferAction::Save, now).is_empty());

    // What only the engine knows.
    for (reason, why) in [
        (MeasureRefusal::BluetoothOutput, SUB_BLUETOOTH),
        (MeasureRefusal::MicNotRaw, REFUSAL_NOT_RAW),
        (MeasureRefusal::NoSubwooferChannel, SUB_NO_CHANNEL),
    ] {
        let (mut wizard, now) = on_page(surround(), mic_context());
        let commands = act(&mut wizard, SubwooferAction::Measure, now);
        let request = measure_requests(&commands).pop().expect("a request");
        wizard.measure_refused(request.generation, reason);
        assert_eq!(message(&wizard), why);
        assert!(!wizard.is_live());
        // Back on the measurement page nothing is left of it.
        act(&mut wizard, SubwooferAction::Back, now);
        assert_eq!(wizard.page(), OcPage::Measure);
        assert_eq!(wizard.view().message, None);
    }
}

#[test]
fn whatever_ends_a_run_ends_both_and_leaves_no_preview() {
    type End = fn(&mut Wizard, Instant) -> Vec<Command>;
    let ends: [End; 6] = [
        |wizard, now| wizard.act(OcAction::Stop, now),
        |wizard, now| wizard.act(OcAction::Escape, now),
        |wizard, _| wizard.interrupt(),
        |wizard, _| wizard.close(),
        |wizard, now| act(wizard, SubwooferAction::Back, now),
        |wizard, now| {
            wizard.tick(
                ProbeReport::default(),
                now + MEASURE_PENDING_LIMIT + Duration::from_secs(1),
            )
        },
    ];
    for (index, end) in ends.into_iter().enumerate() {
        for second in [false, true] {
            let (mut wizard, now) = on_page(surround(), mic_context());
            let mut commands = act(&mut wizard, SubwooferAction::Measure, now);
            if second {
                commands = answer(&mut wizard, &commands, Ok(reading(5.0, 0.0, false)));
            }
            let generation = measure_requests(&commands)[0].generation;
            let after = end(&mut wizard, Instant::now());
            assert!(
                after.contains(&Command::StopMeasure { generation }),
                "{index}, second: {second}"
            );
            assert!(!wizard.is_live());
            // The recording that was under way comes to nothing.
            let late = Ok(MeasureOutcome::Sub(reading(5.0, 0.0, false)));
            assert!(wizard.measured(generation, late).is_empty());
            assert!(wizard.subwoofer.found.is_none());
        }
    }
}

#[test]
fn a_bad_recording_is_said_and_a_quiet_one_can_be_played_louder() {
    let (mut wizard, now) = on_page(surround(), mic_context());
    let commands = act(&mut wizard, SubwooferAction::Measure, now);
    assert_eq!(measure_requests(&commands)[0].step, 0);
    let commands = answer(&mut wizard, &commands, Err(MeasureFault::WeakBass));
    assert!(commands.is_empty());
    assert_eq!(message(&wizard), SUB_WEAK_BASS);
    assert!(page(&wizard.view()).can_louder);
    let commands = act(&mut wizard, SubwooferAction::Louder, now);
    assert_eq!(measure_requests(&commands)[0].step, 1);
    // The two runs disagree: the subwoofer moved, or something else was heard.
    let commands = answer(&mut wizard, &commands, Ok(reading(5.0, 0.0, false)));
    assert_eq!(measure_requests(&commands)[0].step, 1);
    let commands = answer(&mut wizard, &commands, Ok(reading(8.0, 0.0, false)));
    assert!(commands.is_empty());
    let mismatch = measure_fault_text(&MeasureFault::RepeatMismatch);
    assert_eq!(message(&wizard), mismatch);
    assert!(!page(&wizard.view()).can_louder);
    assert!(act(&mut wizard, SubwooferAction::Louder, now).is_empty());
    // A new start on another page is a quiet one again.
    act(&mut wizard, SubwooferAction::Back, now);
    assert_eq!(wizard.step(), 0);

    // Nothing heard of the fronts where the subwoofer plays, and an answer that is not a reading.
    let mut apart = reading(0.0, 0.0, false);
    let grid = crossfx_dsp::subwoofer::grid();
    for ((&hz, front), sub) in grid.iter().zip(&mut apart.front).zip(&mut apart.sub) {
        *front = [if hz > 130.0 { 1.0 } else { 0.001 }, 0.0];
        *sub = [if hz < 60.0 { 1.0 } else { 0.001 }, 0.0];
    }
    act(&mut wizard, SubwooferAction::Open, now);
    measure(&mut wizard, &apart, now);
    assert_eq!(message(&wizard), SUB_NO_SHARED);
    let mut broken = reading(0.0, 0.0, false);
    broken.sub[3] = [f32::NAN; 2];
    measure(&mut wizard, &broken, now);
    assert!(wizard.subwoofer.found.is_none());
}

#[test]
fn a_full_table_keeps_nothing_and_says_so() {
    let table = (0..crossfx_core::calibration::MOST_ENTRIES)
        .map(|index| OutputCalibration::new(&format!("device {index}"), ""))
        .collect();
    let context = Context {
        table,
        ..mic_context()
    };
    let (mut wizard, now) = on_page(surround(), context);
    measure(&mut wizard, &reading(5.0, 0.0, false), now);
    assert!(act(&mut wizard, SubwooferAction::Save, now).is_empty());
    assert_eq!(message(&wizard), message_text(Message::TooMany));
    assert_eq!(wizard.page(), OcPage::Subwoofer);
}
