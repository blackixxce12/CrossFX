//! The tonal balance from the window's side: a whole session with a made-up listener, every place of
//! a slider equally loud under the music that plays, what stops it, and that no answer is printed.

use std::time::Duration;

use super::super::Context;
use super::super::tests::{DEVICE, context, requests, stereo};
use super::*;
use crossfx_core::calibration::ProbeReport;
use crossfx_dsp::tuning::response_db;
use crossfx_ui::dialogs::output_calibration::{LET_GO, OcAction, SweepAction};

/// Music with plenty of bass.
const BARS: SpectrumFrame = [0.5, 0.5, 0.4, 0.3, 0.3, 0.25, 0.2, 0.2, 0.1, 0.1];

fn act(wizard: &mut Wizard, action: ToneAction) -> Vec<Command> {
    wizard.act(OcAction::Tone(action), Instant::now())
}

fn page(wizard: &Wizard) -> ToneView {
    wizard.view().tone_page.expect("the balance's page")
}

fn open_with(context: Context) -> (Wizard, Instant) {
    let now = Instant::now();
    let mut wizard = Wizard::open(DEVICE, "", stereo(), context, now);
    wizard.set_seed(7);
    (wizard, now)
}

/// A device with a sweep saved, cuts and a boost, and an earlier balance.
fn tuned() -> Context {
    let mut entry = OutputCalibration::new(DEVICE, "");
    entry.name = "Speakers (Realtek)".to_owned();
    entry.profile_on = true;
    entry.filters = vec!["PK 3000 -3 1".to_owned()];
    entry.sweep_on = true;
    entry.sweep_filters = vec!["PK 6000 -2.1 4".to_owned(), "PK 3300 2 4".to_owned()];
    entry.tone_on = true;
    entry.tone_filters = vec!["PK 400 5 0.7".to_owned()];
    Context {
        table: vec![entry],
        ..context()
    }
}

/// `seconds` of music, ten looks a second.
fn play_music(wizard: &mut Wizard, now: &mut Instant, seconds: u32) -> Vec<Command> {
    (0..seconds * 10)
        .flat_map(|_| {
            *now += Duration::from_millis(100);
            wizard.listen(&BARS, *now)
        })
        .collect()
}

fn start(wizard: &mut Wizard) -> Vec<Command> {
    act(wizard, ToneAction::Open);
    assert_eq!(wizard.page(), OcPage::Tone);
    assert!(act(wizard, ToneAction::Start).is_empty(), "who first");
    act(wizard, ToneAction::Listen(Listener::Headphones));
    let commands = act(wizard, ToneAction::Start);
    assert_eq!(page(wizard).stage, ToneStage::Asking);
    commands
}

fn previewed(commands: &[Command]) -> OutputCalibration {
    match commands {
        [Command::Preview(Some(entry))] => entry.clone(),
        other => panic!("{other:?}"),
    }
}

fn saved(commands: &[Command]) -> OutputCalibration {
    let entry = commands.iter().find_map(|command| match command {
        Command::Save(entry) => Some(entry.clone()),
        _ => None,
    });
    entry.expect("saved")
}

fn filters(texts: &[String]) -> Vec<ProfileFilter> {
    (texts.iter())
        .map(|text| ProfileFilter::parse(text).expect("valid"))
        .collect()
}

/// How far `filters` are from what the listener wants, whatever the common gain, dB: more bass,
/// less presence.
fn distance(filters: &[ProfileFilter]) -> f64 {
    let wanted = |hz: f64| {
        let bass = 6.0 / (1.0 + (hz / 120.0).powi(2));
        bass - 4.0 * (-((hz / 3500.0).log2() / 0.8).powi(2)).exp()
    };
    let left: Vec<f64> = (0..36)
        .map(|step| 25.0 * (f64::from(step) / 4.0).exp2())
        .map(|hz| response_db(filters, hz) - wanted(hz))
        .collect();
    let mean = left.iter().sum::<f64>() / left.len() as f64;
    (left.iter().map(|db| (db - mean).powi(2)).sum::<f64>() / left.len() as f64).sqrt()
}

/// Answer the question that is asked by trying places of the slider.
fn answer(wizard: &mut Wizard) -> Vec<Command> {
    let mut best = (f64::INFINITY, 0.0_f32);
    for step in -10..=10_i8 {
        let value = f32::from(step) / 10.0;
        let commands = act(wizard, ToneAction::Slide(value));
        let entry = if commands.is_empty() {
            wizard.tone_entry()
        } else {
            previewed(&commands)
        };
        let off = distance(&filters(&entry.tone_filters));
        if off < best.0 {
            best = (off, value);
        }
    }
    act(wizard, ToneAction::Slide(best.1));
    act(wizard, ToneAction::Choose)
}

#[test]
fn a_whole_session_comes_closer_to_what_is_wanted_and_is_saved() {
    let (mut wizard, mut now) = open_with(context());
    act(&mut wizard, ToneAction::Open);
    play_music(&mut wizard, &mut now, 5);
    assert!(page(&wizard).music);
    let entry = previewed(&start_again(&mut wizard));
    assert!(entry.tuning_preamp_db < 0.0);
    let mut commands = Vec::new();
    for asked in 0.. {
        let view = page(&wizard);
        if view.stage == ToneStage::Result {
            break;
        }
        assert_eq!((view.asked, view.value, view.touched), (asked, 0.0, false));
        assert_eq!(view.can_finish, asked >= 4);
        assert!(asked < view.most);
        play_music(&mut wizard, &mut now, 1);
        commands = answer(&mut wizard);
    }
    let mut entry = previewed(&commands);
    let found = filters(&entry.tone_filters);
    assert!(
        distance(&found) < 0.6 * distance(&[]),
        "{}",
        distance(&found)
    );
    // The result plays as it will be saved, at the engine's own preamp, and says how loud that
    // makes the music.
    assert_eq!(entry.tuning_preamp_db, 0.0);
    let spec = entry.tuning_spec().expect("plays");
    let design = correction::design(&spec, 48_000.0).expect("plays");
    let loud = wizard.tone.music.weights().of(spec.filters()) + design.preamp_db;
    let stated = entry.tuning_loudness_db.expect("stated");
    assert!((f64::from(stated) - loud).abs() < 0.02, "{stated} {loud}");
    let view = page(&wizard);
    assert_eq!((view.progress, view.can_undo), (1.0, true));
    assert_eq!(view.curve.len(), 160);
    let commands = act(&mut wizard, ToneAction::Compare(true));
    assert!(
        matches!(commands.as_slice(), [Command::Compared(with, resting)]
            if *with == entry && resting.tuning)
    );
    let commands = LET_GO.map(|action| wizard.act(action, now)).concat();
    assert_eq!(commands, [Command::Preview(Some(entry.clone()))]);
    let commands = act(&mut wizard, ToneAction::Save);
    entry.tuning_loudness_db = None;
    assert_eq!(saved(&commands), entry);
    assert!(entry.tone_on && !entry.sweep_on);
    assert_eq!(commands.last(), Some(&Command::Preview(None)));
    assert_eq!(wizard.view().tone_switch, Some(true));
    assert_eq!(wizard.draft.tone_filters, entry.tone_filters);
}

/// From the page that is open.
fn start_again(wizard: &mut Wizard) -> Vec<Command> {
    act(wizard, ToneAction::Listen(Listener::Headphones));
    act(wizard, ToneAction::Start)
}

#[test]
fn every_place_of_a_slider_is_equally_loud_the_saved_sweep_included() {
    for saved in [context(), tuned()] {
        let (mut wizard, mut now) = open_with(saved);
        act(&mut wizard, ToneAction::Open);
        play_music(&mut wizard, &mut now, 5);
        let sweep = wizard
            .saved
            .as_ref()
            .map(|entry| entry.sweep_filters.clone());
        let mut commands = start_again(&mut wizard);
        for _ in 0..4 {
            let level = wizard.tone.level.clone().expect("frozen");
            assert!(level.known && level.db < 0.0);
            let mut heard = vec![previewed(&commands)];
            // The music goes on changing, and the level does not.
            now += Duration::from_millis(100);
            let other: SpectrumFrame = [0.05, 0.05, 0.1, 0.2, 0.3, 0.5, 0.5, 0.4, 0.4, 0.4];
            for value in [-1.0, -0.55, 0.3, 1.0, 0.0] {
                assert!(wizard.listen(&other, now).is_empty());
                heard.push(previewed(&act(&mut wizard, ToneAction::Slide(value))));
            }
            assert_eq!(heard[0], heard[5], "back in the middle is as now");
            for entry in &heard {
                let spec = entry.tuning_spec().expect("the middle has its level too");
                let loud = level.loudness.of(spec.filters()) + f64::from(spec.preamp_db);
                assert!((loud - level.db).abs() < 0.02, "{loud} {}", level.db);
                // And the engine plays it at just that preamp.
                let design = correction::design(&spec, 48_000.0).expect("plays");
                assert!((design.preamp_db - f64::from(spec.preamp_db)).abs() < 0.15);
                // Which is told that it is as loud as any other place.
                assert_eq!(entry.tuning_loudness_db, Some(level.db as f32));
                assert_eq!(
                    Some(&entry.sweep_filters),
                    sweep.as_ref().or(Some(&Vec::new()))
                );
                assert_ne!(entry.tone_filters, ["PK 400 5 0.7"], "from nothing");
            }
            act(&mut wizard, ToneAction::Slide(0.6));
            commands = act(&mut wizard, ToneAction::Choose);
        }
    }
}

#[test]
fn without_music_it_is_pink_noise_until_there_is_enough_or_the_slider_moves() {
    let known = |wizard: &Wizard| wizard.tone.level.as_ref().expect("a level").known;
    let (mut wizard, mut now) = open_with(context());
    start(&mut wizard);
    assert!(!known(&wizard) && !page(&wizard).music);
    // The bars left standing by a lane that sleeps are the app's to leave out: silence.
    for _ in 0..50 {
        now += Duration::from_millis(100);
        assert!(wizard.listen(&SpectrumFrame::default(), now).is_empty());
    }
    let commands = play_music(&mut wizard, &mut now, 2);
    assert!(commands.is_empty() && !known(&wizard) && page(&wizard).music);
    // Enough: once, and the question plays at its level.
    let commands = play_music(&mut wizard, &mut now, 3);
    assert!(previewed(&commands).tuning_preamp_db < 0.0);
    assert!(known(&wizard));

    let (mut wizard, mut now) = open_with(context());
    start(&mut wizard);
    act(&mut wizard, ToneAction::Slide(0.5));
    assert!(play_music(&mut wizard, &mut now, 6).is_empty());
    assert!(!known(&wizard), "not under the hand");
    act(&mut wizard, ToneAction::Choose);
    assert!(known(&wizard), "but for the next one");
}

/// Into the first question, and when the music becomes known in the middle of one or between two:
/// no louder on that music than what played. Every other one has its own level.
#[test]
fn the_sound_gets_no_louder_when_the_questions_begin_or_the_music_becomes_known() {
    // What `entry` does to the music as the wizard knows it now, dB.
    let loud = |wizard: &Wizard, entry: &OutputCalibration| {
        entry.tuning_spec().map_or(0.0, |spec| {
            Played::new(spec, 48_000.0).loudness_db(&wizard.tone.music.weights())
        })
    };
    let stated = |entry: &OutputCalibration| f64::from(entry.tuning_loudness_db.expect("stated"));
    let mut quiet = tuned();
    // Saved, and far quieter than a question needs to be.
    quiet.table[0].tone_filters = vec!["LSC 100 11 0.7".to_owned(), "HSC 2000 -9 0.7".to_owned()];
    let (mut wizard, mut now) = open_with(quiet.clone());
    act(&mut wizard, ToneAction::Open);
    play_music(&mut wizard, &mut now, 5);
    let entry = previewed(&start_again(&mut wizard));
    let before = loud(&wizard, &quiet.table[0]);
    assert!((stated(&entry) - before).abs() < 1e-3, "{before}");
    act(&mut wizard, ToneAction::Slide(0.5));
    let next = previewed(&act(&mut wizard, ToneAction::Choose));
    assert!(
        stated(&next) > stated(&entry) + 0.5,
        "not held down for ever"
    );

    let (mut wizard, mut now) = open_with(context());
    let pink = previewed(&start(&mut wizard));
    let entry = previewed(&play_music(&mut wizard, &mut now, 4));
    assert!(stated(&entry) <= loud(&wizard, &pink) + 1e-3);

    let (mut wizard, mut now) = open_with(context());
    start(&mut wizard);
    let pink = previewed(&act(&mut wizard, ToneAction::Slide(1.0)));
    assert!(play_music(&mut wizard, &mut now, 4).is_empty());
    let entry = previewed(&act(&mut wizard, ToneAction::Choose));
    assert!(stated(&entry) <= loud(&wizard, &pink) + 1e-3);

    // The window hidden in the middle of a later question, and back: what is saved played meanwhile.
    let (mut wizard, mut now) = open_with(quiet.clone());
    act(&mut wizard, ToneAction::Open);
    play_music(&mut wizard, &mut now, 5);
    start_again(&mut wizard);
    act(&mut wizard, ToneAction::Slide(0.5));
    let entry = previewed(&act(&mut wizard, ToneAction::Choose));
    assert!(stated(&entry) > loud(&wizard, &quiet.table[0]) + 0.5);
    wizard.set_context(Context {
        hidden: true,
        ..quiet.clone()
    });
    wizard.interrupt();
    wizard.set_context(quiet.clone());
    let back = previewed(&wizard.tick(ProbeReport::default(), now));
    assert!(stated(&back) <= loud(&wizard, &quiet.table[0]) + 1e-3);
}

/// "Hold to compare" goes by the music as it is known when it is first held, and letting go goes
/// back to the same sound.
#[test]
fn a_result_found_without_music_learns_its_loudness_when_it_is_held() {
    let (mut wizard, mut now) = open_with(tuned());
    start(&mut wizard);
    for _ in 0..4 {
        act(&mut wizard, ToneAction::Slide(1.0));
        act(&mut wizard, ToneAction::Choose);
    }
    let result = previewed(&act(&mut wizard, ToneAction::Finish));
    assert!(play_music(&mut wizard, &mut now, 5).is_empty());
    let mut held = |held| match act(&mut wizard, ToneAction::Compare(held)).as_slice() {
        [Command::Compared(entry, _) | Command::Preview(Some(entry))] => entry.clone(),
        other => panic!("{other:?}"),
    };
    let (first, let_go, again) = (held(true), held(false), held(true));
    assert_ne!(first.tuning_loudness_db, result.tuning_loudness_db);
    assert_eq!(first.tuning_spec(), result.tuning_spec());
    assert_eq!((&let_go, &again), (&first, &first));
}

/// The bars are cleared of the tuning that plays: whatever it is, the music is the same.
#[test]
fn the_music_is_known_apart_from_what_the_tuning_does_to_it() {
    let shelf = filters(&["LSC 100 6 0.7".to_owned()]);
    let heard = |context: Context, raised: bool| {
        let (mut wizard, mut now) = open_with(context);
        act(&mut wizard, ToneAction::Open);
        let spec = (wizard.saved.as_ref()).and_then(OutputCalibration::tuning_spec);
        let design = spec.and_then(|spec| correction::design(&spec, 48_000.0).ok());
        for _ in 0..60 {
            now += Duration::from_millis(100);
            let mut bars = BARS;
            if let Some(design) = design.filter(|_| raised) {
                // Narrow bands, so that one frequency stands for each.
                for (bar, hz) in bars.iter_mut().zip([55.0, 120.0, 210.0]) {
                    *bar *= 10_f64.powf(design.response_db(hz, 48_000.0) / 20.0) as f32;
                }
                for bar in &mut bars[3..] {
                    *bar *= 10_f64.powf(design.preamp_db / 20.0) as f32;
                }
            }
            wizard.listen(&bars, now);
        }
        wizard.tone.music.weights().of(&shelf)
    };
    let mut tuned = OutputCalibration::new(DEVICE, "");
    tuned.tone_on = true;
    tuned.tone_filters = vec!["LSC 90 8 0.7".to_owned()];
    let tuned = Context {
        table: vec![tuned],
        ..context()
    };
    let plain = heard(context(), false);
    assert!((heard(tuned.clone(), true) - plain).abs() < 0.5);
    assert!(
        (heard(tuned, false) - plain).abs() > 0.5,
        "or it would tell"
    );
}

#[test]
fn undo_goes_back_a_question_and_finish_stops_early() {
    let (mut wizard, _) = open_with(tuned());
    let entry = previewed(&start(&mut wizard));
    assert!(entry.tone_filters.is_empty(), "from nothing");
    assert!(!page(&wizard).can_undo);
    assert!(act(&mut wizard, ToneAction::Undo).is_empty());
    assert!(act(&mut wizard, ToneAction::Choose).is_empty(), "untouched");
    assert!(act(&mut wizard, ToneAction::Finish).is_empty(), "too early");
    let regions: Vec<ToneRegion> = (0..4)
        .map(|_| {
            let region = page(&wizard).region;
            act(&mut wizard, ToneAction::Slide(1.0));
            act(&mut wizard, ToneAction::Choose);
            region
        })
        .collect();
    let commands = act(&mut wizard, ToneAction::Finish);
    let found = previewed(&commands);
    assert_eq!(page(&wizard).stage, ToneStage::Result);
    // Nothing beside the balance is another's now.
    assert_eq!(found.sweep_filters, tuned().table[0].sweep_filters);
    assert_eq!(found.filters, tuned().table[0].filters);
    act(&mut wizard, ToneAction::Undo);
    let view = page(&wizard);
    assert_eq!((view.stage, view.asked), (ToneStage::Asking, 3));
    assert_eq!((view.region, view.value), (regions[3], 0.0));
    // Off the questions the saved balance plays, and off the page nothing is left of them.
    assert_eq!(act(&mut wizard, ToneAction::Back), [Command::Preview(None)]);
    assert_eq!(page(&wizard).stage, ToneStage::Intro);
    act(&mut wizard, ToneAction::Back);
    assert_eq!(wizard.page(), OcPage::Start);
    assert_eq!(wizard.view().tone_switch, Some(true));
}

#[test]
fn who_hears_no_difference_is_left_with_nothing_to_save() {
    let (mut wizard, _) = open_with(tuned());
    start(&mut wizard);
    for _ in 0..Balance::most() {
        if page(&wizard).stage == ToneStage::Result {
            break;
        }
        act(&mut wizard, ToneAction::Same);
    }
    let view = page(&wizard);
    assert_eq!(view.stage, ToneStage::Result);
    assert!(view.curve.is_empty());
    assert!(view.saved && act(&mut wizard, ToneAction::Save).is_empty());
    let mut closed = wizard.clone();
    act(&mut closed, ToneAction::Back);
    assert_eq!(
        closed.saved.as_ref().expect("kept").tone_filters,
        ["PK 400 5 0.7"]
    );
    // But the balance that is saved can go from here, and it alone.
    let mut expected = tuned().table[0].clone();
    expected.tone_on = false;
    expected.tone_filters.clear();
    let commands = act(&mut wizard, ToneAction::Remove);
    assert_eq!(saved(&commands), expected);
    assert_eq!(wizard.page(), OcPage::Start);
}

/// The window hidden, the power, the mode, the mute: what is saved plays, the answers stay, and
/// the question goes on where it was.
#[test]
fn an_interruption_gives_way_to_what_is_saved_and_loses_no_answer() {
    let tick = |wizard: &mut Wizard| wizard.tick(ProbeReport::default(), Instant::now());
    let (mut wizard, mut now) = open_with(tuned());
    start(&mut wizard);
    act(&mut wizard, ToneAction::Slide(0.4));
    act(&mut wizard, ToneAction::Choose);
    let there = previewed(&act(&mut wizard, ToneAction::Slide(-0.5)));
    for changed in [
        Context {
            hidden: true,
            ..tuned()
        },
        Context {
            muted: true,
            ..tuned()
        },
        Context {
            effects_off: true,
            ..tuned()
        },
        Context {
            tuning_outdated: true,
            ..tuned()
        },
    ] {
        let hidden = changed.hidden;
        wizard.set_context(changed);
        assert_eq!(wizard.interrupt(), [Command::Preview(None)]);
        assert!(tick(&mut wizard).is_empty());
        if !hidden {
            assert!(!page(&wizard).can_play && wizard.view().message.is_some());
            for action in [ToneAction::Slide(0.9), ToneAction::Same, ToneAction::Choose] {
                assert!(act(&mut wizard, action).is_empty());
            }
            play_music(&mut wizard, &mut now, 1);
        }
        wizard.set_context(tuned());
        let back = previewed(&tick(&mut wizard));
        assert_eq!(back.tone_filters, there.tone_filters);
        assert!(tick(&mut wizard).is_empty(), "once");
        let view = page(&wizard);
        assert_eq!((view.asked, view.value, view.touched), (1, -0.5, true));
    }
    // Stop has nothing to stop here; Escape leaves, with nothing of it left playing.
    assert!(wizard.act(OcAction::Stop, now).is_empty());
    assert_eq!(page(&wizard).asked, 1);
    let commands = wizard.act(OcAction::Escape, now);
    assert_eq!(commands, [Command::Preview(None), Command::Close]);
}

#[test]
fn hold_to_compare_is_let_go_with_the_page() {
    let (mut wizard, now) = open_with(tuned());
    start(&mut wizard);
    for _ in 0..4 {
        act(&mut wizard, ToneAction::Slide(1.0));
        act(&mut wizard, ToneAction::Choose);
    }
    act(&mut wizard, ToneAction::Finish);
    for stop in [OcAction::Stop, OcAction::Louder] {
        act(&mut wizard, ToneAction::Compare(true));
        assert!(requests(&wizard.act(stop, now)).is_empty());
    }
    assert!(page(&wizard).comparing, "Louder is no word of this page's");
    act(&mut wizard, ToneAction::Undo);
    assert!(!page(&wizard).comparing);
}

/// Boosts of both parts at one place: the balance is turned down until both play, and the sweep
/// is not touched.
#[test]
fn a_balance_too_high_for_the_sweep_beside_it_is_turned_down_and_the_sweep_is_not() {
    let kept = filters(&vec!["PK 80 3 1".to_owned(); 2]);
    let new = filters(&["PK 80 12 1".to_owned()]);
    let share = share_beside(&kept, &new);
    assert!((0.6..0.8).contains(&share), "{share}");
    let both = [kept.as_slice(), &scaled(new.clone(), share)].concat();
    assert!(crossfx_dsp::tuning::is_designable(&both));
    assert_eq!(share_beside(&[], &new), 1.0);
    let cuts = filters(&["PK 80 -9 1".to_owned()]);
    assert_eq!(share_beside(&cuts, &new), 1.0);
    assert_eq!(scaled(new.clone(), 1.0), new);
}

#[test]
fn nothing_of_the_answers_is_printed_and_the_page_is_the_only_one_that_listens() {
    let (mut wizard, mut now) = open_with(tuned());
    assert!(!wizard.listens());
    start(&mut wizard);
    assert!(wizard.listens() && !wizard.is_live());
    play_music(&mut wizard, &mut now, 4);
    let commands = act(&mut wizard, ToneAction::Slide(0.35));
    let entry = previewed(&commands);
    let printed = format!("{wizard:?} {commands:?} {:?}", wizard.tone);
    for text in entry.tone_filters.iter().chain(&entry.sweep_filters) {
        assert!(!printed.contains(text.as_str()), "{printed}");
    }
    assert!(!printed.contains("0.35") && !printed.contains("energy"));
    // A page that is open keeps the saved sweep out of its own page's way too.
    act(&mut wizard, ToneAction::Back);
    act(&mut wizard, ToneAction::Back);
    assert!(!wizard.listens());
    assert!(wizard.listen(&BARS, now).is_empty());
    wizard.act(OcAction::Sweep(SweepAction::Open), now);
    assert_eq!(
        wizard.view().sweep_page.expect("open").listener,
        Some(Listener::Headphones),
        "asked once"
    );
}
