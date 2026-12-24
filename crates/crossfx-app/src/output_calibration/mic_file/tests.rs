//! The page's rules, on files and readings made up here: what is kept, asked for, shown,
//! previewed and saved.

use std::time::{Duration, Instant};

use super::super::tests::{DEVICE, measure_requests, mic_context, open_with, stereo};
use super::super::{Context, Listener, OcAction};
use super::*;
use crossfx_core::calibration::{Layout, MEASURE_PENDING_LIMIT, MeasureRefusal, ProbeReport};
use crossfx_ui::dialogs::output_calibration::{EFFECT_OUTDATED, REFUSAL_NOT_RAW};

/// A file of a microphone that shows 6 dB too much at 120 Hz and, rising from 2 kHz on, 5 dB at
/// 10 kHz.
fn file() -> String {
    let bump = |hz: f64| 6.0 * (-0.5 * ((hz / 120.0).log2() / 0.10).powi(2)).exp();
    let rise = |hz: f64| (hz / 2_000.0).log2().max(0.0) * 5.0 / 5.0_f64.log2();
    let lines = (0..=264).map(|step| {
        let hz = 10.0 * 2.0_f64.powf(f64::from(step) / 24.0);
        format!("{hz:.3}\t{:.3}\r\n", bump(hz) + rise(hz))
    });
    format!("\"SERNO: 7000001\"\r\n{}", lines.collect::<String>())
}

/// A place whose bass booms at `hz`, as a microphone that hears evenly records it.
fn bass(hz: f64) -> BassPosition {
    let boom = |at: f64| 9.0 * (-0.5 * ((at / hz).log2() / 0.10).powi(2)).exp();
    BassPosition {
        response_db: bass_grid().iter().map(|&at| boom(at) as f32).collect(),
        snr_db: 40.0,
        marker_db: 0.0,
    }
}

/// A place whose left speaker has a wide hill of `db` at 1.5 kHz.
fn range(db: f64) -> FullReading {
    let hill = |hz: f64| db * (-0.5 * ((hz / 1_500.0).log2() / 0.5).powi(2)).exp();
    let grid = full_range::grid();
    FullReading {
        left_db: grid.iter().map(|&hz| hill(hz) as f32).collect(),
        right_db: vec![0.0; grid.len()],
        snr_db: 40.0,
    }
}

/// The same readings, recorded by the microphone of [`file`].
fn recorded(mut bass: BassPosition, mut range: FullReading) -> (BassPosition, FullReading) {
    let parsed = mic_file::parse(file().as_bytes()).expect("it reads");
    let mic = MicCalibration {
        low_hz: parsed.low_hz,
        high_hz: parsed.high_hz,
        points_db: parsed.points_db,
        ..MicCalibration::default()
    };
    for (db, hz) in bass.response_db.iter_mut().zip(bass_grid()) {
        *db += mic.excess_db(hz as f32).expect("covered");
    }
    for side in [&mut range.left_db, &mut range.right_db] {
        for (db, hz) in side.iter_mut().zip(full_range::grid()) {
            *db += mic.excess_db(hz as f32).expect("covered");
        }
    }
    (bass, range)
}

fn on_page(layout: Layout, context: Context) -> (Wizard, Instant) {
    let (mut wizard, now) = open_with(layout, context);
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    assert!(wizard.view().offers.mic_file);
    wizard.act(OcAction::MicFile(MicFileAction::Open), now);
    assert_eq!(wizard.page(), OcPage::MicFile);
    (wizard, now)
}

fn act(wizard: &mut Wizard, action: MicFileAction, now: Instant) -> Vec<Command> {
    wizard.act(OcAction::MicFile(action), now)
}

fn page(wizard: &Wizard) -> MicFileView {
    wizard.view().mic_file_page.expect("the page")
}

fn full(wizard: &Wizard) -> FullRangeView {
    page(wizard).full.expect("the measurement")
}

fn message(wizard: &Wizard) -> String {
    wizard.view().message.unwrap_or_default()
}

/// On to the whole range with [`file`] in place.
fn measuring(context: Context) -> (Wizard, Instant) {
    let (mut wizard, now) = on_page(stereo(), context);
    wizard.import(Some("7000001.txt"), Some(file().as_bytes()));
    act(&mut wizard, MicFileAction::Full, now);
    assert_eq!(full(&wizard).places.len(), 5);
    (wizard, now)
}

/// Place `at` whole: its bass, and its whole range by itself.
fn measure(
    wizard: &mut Wizard,
    at: usize,
    (bass, range): (BassPosition, FullReading),
    now: Instant,
) -> Vec<Command> {
    let commands = act(wizard, MicFileAction::Place(at), now);
    let first = measure_requests(&commands).pop().expect("the bass");
    assert_eq!(
        (first.kind, first.device.as_str()),
        (MeasureKind::Bass, DEVICE)
    );
    assert!(full(wizard).playing && full(wizard).places[at].active);
    let commands = wizard.measured(first.generation, Ok(MeasureOutcome::Bass(bass)));
    let second = measure_requests(&commands).pop().expect("the whole range");
    let pair = [Some(Position::FrontLeft), Some(Position::FrontRight)];
    assert_eq!(second.kind, MeasureKind::Full { channels: pair });
    wizard.measured(second.generation, Ok(MeasureOutcome::Full(range)))
}

fn previewed(commands: &[Command]) -> Option<OutputCalibration> {
    let preview = commands.iter().rev().find_map(|command| match command {
        Command::Preview(entry) => Some(entry.clone()),
        _ => None,
    });
    preview.expect("a preview, or its end")
}

#[test]
fn a_file_is_kept_for_its_microphone_as_soon_as_it_is_read() {
    let (mut wizard, now) = on_page(stereo(), mic_context());
    assert_eq!(message(&wizard), tr(FULL_NEEDS_FILE));
    assert!(!page(&wizard).can_measure);
    assert!(act(&mut wizard, MicFileAction::Full, now).is_empty());
    assert!(page(&wizard).full.is_none(), "not without a file");

    let commands = wizard.import(Some("C:\\Somebody\\umik.txt"), Some(file().as_bytes()));
    let [Command::KeepMicFile(kept)] = &commands[..] else {
        panic!("{commands:?}");
    };
    assert_eq!(
        (kept.device.as_str(), kept.file.as_str()),
        ("fifine", "umik.txt")
    );
    assert_eq!(kept.name, "Microphone (FIFINE)");
    let shown = page(&wizard).file.expect("the file");
    assert_eq!((shown.serial.as_str(), shown.inverted), ("7000001", false));
    assert!((shown.at_10_khz_db.expect("covered") - 5.0).abs() < 0.05);
    assert_eq!(message(&wizard), "");
    assert!(page(&wizard).can_measure);

    // The tick turns it round, for the page and for what is kept.
    let commands = act(&mut wizard, MicFileAction::Inverted(true), now);
    assert!(matches!(&commands[..], [Command::KeepMicFile(kept)] if kept.inverted));
    let turned = page(&wizard).file.expect("the file");
    assert!((turned.at_10_khz_db.expect("covered") + 5.0).abs() < 0.05);

    // A file that is none changes nothing, and is said.
    for (bytes, why) in [
        (Some(&b"30000 inf\n"[..]), "line 1"),
        (Some(&b"Filter 1: ON PK\n"[..]), MIC_NOT_A_FILE),
        (None, COULD_NOT_READ),
    ] {
        assert!(wizard.import(Some("bad.txt"), bytes).is_empty());
        assert!(message(&wizard).contains(why), "{}", message(&wizard));
        assert_eq!(page(&wizard).file.as_ref(), Some(&turned));
    }
    let commands = act(&mut wizard, MicFileAction::Remove, now);
    assert_eq!(commands, [Command::RemoveMicFile("fifine".to_owned())]);
    assert!(page(&wizard).file.is_none());
    assert_eq!(message(&wizard), tr(FULL_NEEDS_FILE));
}

#[test]
fn a_file_of_a_microphone_of_the_same_name_is_offered_and_not_taken() {
    let (mut wizard, _) = on_page(stereo(), mic_context());
    let commands = wizard.import(Some("one.txt"), Some(file().as_bytes()));
    let [Command::KeepMicFile(kept)] = &commands[..] else {
        panic!("{commands:?}");
    };
    let moved = MicCalibration {
        device: "another port".to_owned(),
        ..kept.clone()
    };
    let known = |files: Vec<MicCalibration>| Context {
        mic_files: files,
        ..mic_context()
    };
    let (mut wizard, now) = on_page(stereo(), known(vec![moved.clone()]));
    assert_eq!(page(&wizard).offer.as_deref(), Some("one.txt"));
    assert!(page(&wizard).file.is_none() && !page(&wizard).can_measure);
    let commands = act(&mut wizard, MicFileAction::UseSaved, now);
    assert_eq!(commands, [Command::KeepMicFile(kept.clone())]);
    assert!(page(&wizard).file.is_some() && page(&wizard).offer.is_none());

    // Two of the name, or another name: no offer.
    let second = MicCalibration {
        device: "a third port".to_owned(),
        ..moved.clone()
    };
    let other = MicCalibration {
        name: "Another microphone".to_owned(),
        ..moved.clone()
    };
    for files in [vec![moved, second], vec![other]] {
        let (mut wizard, now) = on_page(stereo(), known(files));
        assert_eq!(page(&wizard).offer, None);
        assert!(act(&mut wizard, MicFileAction::UseSaved, now).is_empty());
    }
}

#[test]
fn five_places_correct_the_speakers_and_not_the_microphone() {
    let (mut wizard, now) = measuring(mic_context());
    let place = || recorded(bass(60.0), range(8.0));
    for at in 0..4 {
        assert!(measure(&mut wizard, at, place(), now).is_empty());
        assert!(full(&wizard).places[at].done && full(&wizard).result.is_none());
    }
    let commands = measure(&mut wizard, 4, place(), now);
    let entry = previewed(&commands).expect("it plays at once");
    // The microphone's own hills, at 120 Hz and over 2 kHz, are in neither.
    assert!(
        entry.room_on && entry.room_cuts.len() == 1,
        "{:?}",
        entry.room_cuts
    );
    assert!(entry.room_cuts[0].starts_with("PK 6") || entry.room_cuts[0].starts_with("PK 5"));
    assert!(entry.response_on && !entry.response_left.is_empty());
    assert!(
        entry.response_right.is_empty(),
        "{:?}",
        entry.response_right
    );
    let spec = entry.response_spec().expect("it reads").expect("it plays");
    assert!(verify_response(&spec).is_ok());
    assert!(
        spec.left()
            .iter()
            .any(|filter| filter.gain_db < -2.0 && filter.fc < 3_000.0)
    );
    let result = full(&wizard).result.expect("all five");
    assert!(
        result.can_save && result.notes[0].contains("Hz −"),
        "{:?}",
        result.notes
    );
    assert!(result.curves.iter().flatten().all(|line| line.len() > 40));

    // Any place again: the old result stays until the new recording is whole.
    let commands = act(&mut wizard, MicFileAction::Place(2), now);
    assert!(full(&wizard).playing && full(&wizard).result.is_some());
    assert!(
        act(&mut wizard, MicFileAction::Save, now).is_empty(),
        "not meanwhile"
    );
    let request = measure_requests(&commands).pop().expect("the bass");
    wizard.measured(request.generation, Err(MeasureFault::Clipped));
    assert_eq!(message(&wizard), measure_fault_text(&MeasureFault::Clipped));
    assert!(full(&wizard).places[2].done);

    let commands = act(&mut wizard, MicFileAction::Save, now);
    assert!(
        commands.contains(&Command::Save(entry.clone())),
        "{commands:?}"
    );
    assert!(commands.contains(&Command::Preview(None)));
    assert_eq!(wizard.page(), OcPage::Start);
    assert_eq!(wizard.view().response_switch, Some(true));
    assert_eq!(wizard.draft().response_left, entry.response_left);
}

/// N14-6: the preview plays the hearing check's gains as "Save" keeps them.
#[test]
fn a_saved_hearing_check_follows_the_response_in_the_preview_too() {
    let at = vec![-55.0, -55.0, -55.0, -40.0, -30.0, -25.0, -20.0];
    let mut checked = OutputCalibration::new(DEVICE, "");
    checked.name = "Speakers".to_owned();
    checked.hearing_on = true;
    checked.hearing_left_at.clone_from(&at);
    checked.hearing_right_at = at;
    checked.hearing_left_db = vec![0.0, 0.0, 0.0, 1.0, 5.0, 4.0, 4.0];
    checked
        .hearing_right_db
        .clone_from(&checked.hearing_left_db);
    let (mut wizard, now) = measuring(Context {
        table: vec![checked.clone()],
        ..mic_context()
    });
    let place = || recorded(bass(60.0), range(8.0));
    let last = (0..5)
        .map(|at| measure(&mut wizard, at, place(), now))
        .last();
    let heard = previewed(&last.expect("five")).expect("it plays at once");
    assert!(heard.response_on && heard.hearing_on);
    assert!(heard.hearing_left_db != checked.hearing_left_db);
    assert_eq!(heard.hearing_left_at, checked.hearing_left_at);
    let commands = act(&mut wizard, MicFileAction::Save, now);
    assert!(commands.contains(&Command::Save(heard)), "{commands:?}");
}

#[test]
fn even_speakers_get_no_filters_and_what_was_saved_is_replaced() {
    let mut saved = OutputCalibration::new(DEVICE, "");
    saved.name = "Speakers (Realtek)".to_owned();
    saved.speakers_on = true;
    saved.levels_db.insert("FL".to_owned(), -2.0);
    let flat = || {
        let mut even = bass(60.0);
        even.response_db.fill(0.0);
        recorded(even, range(0.0))
    };
    let table = |entry: &OutputCalibration| Context {
        table: vec![entry.clone()],
        ..mic_context()
    };
    let (mut wizard, now) = measuring(table(&saved));
    let last = (0..5)
        .map(|at| measure(&mut wizard, at, flat(), now))
        .last();
    assert_eq!(previewed(&last.expect("five")), None, "nothing to change");
    let result = full(&wizard).result.expect("all five");
    assert_eq!(result.notes, [tr(NO_BOOM), tr(FULL_NOTHING)]);
    assert!(!result.can_save && act(&mut wizard, MicFileAction::Save, now).is_empty());

    // An older correction that is no longer called for goes, and nothing else does.
    let mut corrected = saved.clone();
    corrected.room_on = true;
    corrected.room_cuts = vec!["PK 63 -4.5 5.2".to_owned()];
    corrected.response_on = true;
    corrected.response_right = vec!["PK 2000 -2.5 1".to_owned()];
    let (mut wizard, now) = measuring(table(&corrected));
    let last = (0..5)
        .map(|at| measure(&mut wizard, at, flat(), now))
        .last();
    assert_eq!(previewed(&last.expect("five")), Some(saved.clone()));
    assert!(full(&wizard).result.expect("all five").can_save);

    // With nothing else in it the entry goes too: none is kept that says "switched off" of nothing.
    let mut alone = corrected;
    alone.levels_db.clear();
    alone.speakers_on = false;
    let (mut wizard, now) = measuring(table(&alone));
    for at in 0..5 {
        measure(&mut wizard, at, flat(), now);
    }
    let commands = act(&mut wizard, MicFileAction::Save, now);
    let gone = Command::Remove(DEVICE.to_owned(), String::new());
    assert!(commands.contains(&gone), "{commands:?}");
    assert!(!(commands.iter()).any(|command| matches!(command, Command::Save(_))));
    let view = wizard.view();
    assert!(view.saved.is_none() && !view.saved_off);
}

#[test]
fn whatever_ends_a_place_leaves_the_others_and_no_half_of_it() {
    type End = fn(&mut Wizard, Instant) -> Vec<Command>;
    let ends: [End; 4] = [
        |wizard, now| wizard.act(OcAction::Stop, now),
        |wizard, now| wizard.act(OcAction::Escape, now),
        |wizard, _| wizard.interrupt(),
        |wizard, now| {
            let late = now + MEASURE_PENDING_LIMIT + Duration::from_secs(1);
            wizard.tick(ProbeReport::default(), late)
        },
    ];
    for (which, end) in ends.into_iter().enumerate() {
        for in_the_bass in [true, false] {
            let (mut wizard, now) = measuring(mic_context());
            measure(&mut wizard, 0, (bass(60.0), range(0.0)), now);
            let commands = act(&mut wizard, MicFileAction::Place(1), now);
            let mut request = measure_requests(&commands).pop().expect("the bass");
            if !in_the_bass {
                let heard = Ok(MeasureOutcome::Bass(bass(60.0)));
                let commands = wizard.measured(request.generation, heard);
                request = measure_requests(&commands).pop().expect("the whole range");
            }
            let generation = request.generation;
            let commands = end(&mut wizard, Instant::now());
            assert!(
                commands.contains(&Command::StopMeasure { generation }),
                "{which}"
            );
            assert_eq!(
                message(&wizard),
                measure_fault_text(&MeasureFault::Interrupted)
            );
            let places = full(&wizard).places;
            assert!(places[0].done && !places[1].done && !places[1].active);
            // Its answer comes too late for anything.
            let late = Ok(MeasureOutcome::Full(range(0.0)));
            assert!(wizard.measured(generation, late).is_empty());
            // And the next begins with the bass.
            measure(&mut wizard, 1, (bass(60.0), range(0.0)), now);
            assert!(full(&wizard).places[1].done);
        }
    }
    // Leaving drops all of it; first back to the file, then to the measurement page.
    let (mut wizard, now) = measuring(mic_context());
    act(&mut wizard, MicFileAction::Place(0), now);
    let commands = act(&mut wizard, MicFileAction::Back, now);
    assert!(matches!(commands[0], Command::StopMeasure { .. }));
    assert!(commands.contains(&Command::Preview(None)));
    assert!(page(&wizard).full.is_none() && page(&wizard).file.is_some());
    act(&mut wizard, MicFileAction::Back, now);
    assert_eq!(wizard.page(), OcPage::Measure);
}

#[test]
fn where_it_is_not_possible_the_page_says_why() {
    let one = Layout::new(&[Some(Position::Mono)]);
    let (mut wizard, _) = on_page(one, mic_context());
    wizard.import(None, Some(file().as_bytes()));
    assert_eq!(
        message(&wizard),
        tr(NO_SIDES),
        "the file still serves the bass"
    );
    assert!(page(&wizard).file.is_some() && !page(&wizard).can_measure);

    let (mut wizard, now) = measuring(mic_context());
    let mut not_raw = mic_context();
    not_raw.mics[0].raw_supported = Some(false);
    not_raw.mic_files.clone_from(&wizard.context.mic_files);
    wizard.set_context(not_raw);
    assert_eq!(message(&wizard), tr(REFUSAL_NOT_RAW));
    assert!(act(&mut wizard, MicFileAction::Place(0), now).is_empty());

    let (mut wizard, now) = measuring(mic_context());
    let old = Context {
        effect_outdated: true,
        mic_files: wizard.context.mic_files.clone(),
        ..mic_context()
    };
    wizard.set_context(old);
    assert_eq!(message(&wizard), tr(EFFECT_OUTDATED));
    assert!(act(&mut wizard, MicFileAction::Place(0), now).is_empty());

    // A rate too low for the sweeps, before any bass plays; one that is not known is no reason.
    for (rate, fits) in [(32_000, false), (48_000, true), (0, true)] {
        let (mut wizard, now) = measuring(mic_context());
        let slow = Context {
            output_rate: rate,
            mic_files: wizard.context.mic_files.clone(),
            ..mic_context()
        };
        wizard.set_context(slow);
        assert_eq!(page(&wizard).can_measure, fits, "{rate}");
        let why = if fits {
            String::new()
        } else {
            tr(FULL_LOW_RATE)
        };
        assert_eq!(message(&wizard), why, "{rate}");
        let commands = act(&mut wizard, MicFileAction::Place(0), now);
        assert_eq!(!measure_requests(&commands).is_empty(), fits, "{rate}");
    }

    // The engine's own word.
    let (mut wizard, now) = measuring(mic_context());
    let commands = act(&mut wizard, MicFileAction::Place(0), now);
    let request = measure_requests(&commands).pop().expect("the bass");
    wizard.measure_refused(request.generation, MeasureRefusal::MicNotRaw);
    assert_eq!(message(&wizard), tr(REFUSAL_NOT_RAW));
    assert!(!full(&wizard).playing && !full(&wizard).places[0].active);

    // No microphone at all: no file for it either.
    let none = Context {
        mics: Vec::new(),
        ..mic_context()
    };
    let (mut wizard, _) = on_page(stereo(), none);
    assert!(!page(&wizard).has_mic);
    assert!(wizard.import(None, Some(file().as_bytes())).is_empty());
}

#[test]
fn another_microphone_or_file_starts_the_places_afresh() {
    let (mut wizard, now) = measuring(mic_context());
    measure(&mut wizard, 0, (bass(60.0), range(0.0)), now);
    // A file dropped in the middle of it is not taken.
    assert!(wizard.import(None, Some(file().as_bytes())).is_empty());
    let mut other = mic_context();
    other.mic_files.clone_from(&wizard.context.mic_files);
    other.mics[0].name = "second".to_owned();
    other.default_mic = Some("second".to_owned());
    wizard.set_context(other.clone());
    assert_eq!(message(&wizard), tr(FULL_NEEDS_FILE), "it has none");
    let mut file = other.mic_files[0].clone();
    file.device = "second".to_owned();
    other.mic_files.push(file);
    wizard.set_context(other);
    act(&mut wizard, MicFileAction::Place(1), now);
    let places = full(&wizard).places;
    assert!(!places[0].done && places[1].active);
}

#[test]
fn a_noisy_place_can_be_played_louder_and_a_moved_gain_is_said() {
    let (mut wizard, now) = measuring(mic_context());
    let commands = act(&mut wizard, MicFileAction::Place(0), now);
    let request = measure_requests(&commands).pop().expect("the bass");
    let step = request.step;
    wizard.measured(
        request.generation,
        Err(MeasureFault::TooNoisy { snr_db: 9.0 }),
    );
    assert!(full(&wizard).can_louder);
    let commands = act(&mut wizard, MicFileAction::Louder, now);
    let request = measure_requests(&commands).pop().expect("again");
    assert_eq!((request.kind, request.step), (MeasureKind::Bass, step + 1));
    let commands = wizard.measured(request.generation, Ok(MeasureOutcome::Bass(bass(60.0))));
    let request = measure_requests(&commands).pop().expect("the whole range");
    assert_eq!(request.step, step + 1);
    wizard.measured(request.generation, Ok(MeasureOutcome::Full(range(0.0))));
    assert!(!full(&wizard).can_louder, "loud enough");

    let commands = act(&mut wizard, MicFileAction::Place(1), now);
    let request = measure_requests(&commands).pop().expect("the bass");
    let mut moved = bass(60.0);
    moved.marker_db = 9.0;
    assert!(
        wizard
            .measured(request.generation, Ok(MeasureOutcome::Bass(moved)))
            .is_empty()
    );
    assert_eq!(
        message(&wizard),
        measure_fault_text(&MeasureFault::GainMoved)
    );
    assert!(!full(&wizard).places[1].done);
}

#[test]
fn the_measurement_page_s_own_bass_leaves_the_microphone_out_too() {
    let (mut wizard, _) = on_page(stereo(), mic_context());
    wizard.import(None, Some(file().as_bytes()));
    let kept = wizard.context.mic_files[0].clone();
    let even = without_the_microphone(vec![recorded(bass(60.0), range(0.0)).0], Some(&kept));
    for (db, expected) in even[0].response_db.iter().zip(&bass(60.0).response_db) {
        assert!((db - expected).abs() < 1e-3);
    }
    let raw = vec![bass(60.0)];
    assert_eq!(without_the_microphone(raw.clone(), None), raw);
    // A file from 100 Hz on: under it the recording's own shape stays.
    let mut short = kept;
    let from = mic_file::grid(short.low_hz, short.high_hz);
    let skip = from.iter().filter(|&&hz| hz < 100.0).count();
    short.low_hz = 100.0;
    short.points_db.drain(..skip);
    assert!(short.is_valid());
    let left = without_the_microphone(raw.clone(), Some(&short));
    let shift = left[0].response_db[0] - raw[0].response_db[0];
    for ((db, own), hz) in left[0]
        .response_db
        .iter()
        .zip(&raw[0].response_db)
        .zip(bass_grid())
    {
        assert!(hz > 99.0 || (db - own - shift).abs() < 1e-3);
    }
}
