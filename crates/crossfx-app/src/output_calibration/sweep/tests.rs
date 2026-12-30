//! The sweep from the window's side: a whole session with a made-up listener, what a press means on
//! the window's clock, what ends a pass and what it leaves, and that no mark is printed or lost.

use std::time::Duration;

use super::super::tests::{DEVICE, context, requests, stereo};
use super::super::{Context, Layout, sound_longest};
use super::*;
use crossfx_core::calibration::{Listening, ProbeRefusal, ProbeRequest};
use crossfx_ui::dialogs::output_calibration::{
    EFFECT_OUTDATED, LET_GO, OcAction, POWER_OFF, SOUND_MUTED, ToneAction,
};

/// The time between two looks of the window.
const TICK: Duration = Duration::from_millis(20);

fn act(wizard: &mut Wizard, action: SweepAction, now: Instant) -> Vec<Command> {
    wizard.act(OcAction::Sweep(action), now)
}

fn page(wizard: &Wizard) -> SweepView {
    wizard.view().sweep_page.expect("the sweep's page")
}

fn open_with(context: Context) -> (Wizard, Instant) {
    let now = Instant::now();
    (Wizard::open(DEVICE, "", stereo(), context, now), now)
}

fn with_table(entry: OutputCalibration) -> Context {
    Context {
        table: vec![entry],
        ..context()
    }
}

/// An entry with something of every kind, the tuning's two parts among it.
fn full_entry() -> OutputCalibration {
    let mut entry = OutputCalibration::new(DEVICE, "");
    entry.name = "Speakers (Realtek)".to_owned();
    entry.profile_on = true;
    entry.profile = "Acme".to_owned();
    entry.filters = vec!["PK 3000 -3 1".to_owned()];
    entry.speakers_on = true;
    entry.levels_db.insert("FL".to_owned(), -1.0);
    entry.sweep_on = true;
    entry.sweep_filters = vec!["PK 6000 -2.1 4".to_owned()];
    entry.tone_on = true;
    entry.tone_filters = vec!["LSC 30 3 0.7".to_owned()];
    entry
}

fn only(commands: &[Command]) -> ProbeRequest {
    let mut requests = requests(commands);
    assert_eq!(requests.len(), 1, "{commands:?}");
    requests.remove(0)
}

fn sweep_of(request: &ProbeRequest) -> SweepSound {
    match request.sound {
        ProbeSound::Sweep(sweep) => sweep,
        other => panic!("{other:?}"),
    }
}

fn report(request: &ProbeRequest, phase: ProbePhase) -> ProbeReport {
    ProbeReport {
        generation: request.generation,
        phase,
        slider_limits: false,
    }
}

fn previewed(commands: &[Command]) -> Option<OutputCalibration> {
    commands.iter().rev().find_map(|command| match command {
        Command::Preview(Some(entry)) => Some(entry.clone()),
        _ => None,
    })
}

fn saved(commands: &[Command]) -> OutputCalibration {
    let entry = commands.iter().find_map(|command| match command {
        Command::Save(entry) => Some(entry.clone()),
        _ => None,
    });
    entry.expect("saved")
}

/// To the first pass.
fn start(wizard: &mut Wizard, now: Instant) -> ProbeRequest {
    act(wizard, SweepAction::Open, now);
    assert_eq!(wizard.page(), OcPage::Sweep);
    assert!(act(wizard, SweepAction::Start, now).is_empty(), "who first");
    act(wizard, SweepAction::Listen(Listener::Headphones), now);
    only(&act(wizard, SweepAction::Start, now))
}

/// Somebody who holds the key while the tone is between two frequencies, as late as people are.
type Holds = (SweepHeard, f64, f64);

/// The lane plays `request` from `now` on to its end or until `until` seconds into its sound, and
/// `holds` are held in it. The commands of the end.
fn play_through(
    wizard: &mut Wizard,
    request: &ProbeRequest,
    now: &mut Instant,
    holds: &[Holds],
    until: f64,
) -> Vec<Command> {
    let sweep = sweep_of(request);
    let lead = MUSIC_OUT_SECONDS + SILENCE_SECONDS;
    // The lane waits for packets first.
    *now += Duration::from_millis(300);
    let begins = *now;
    let mut held = None;
    let mut commands = Vec::new();
    loop {
        let since = (*now - begins).as_secs_f64() - lead;
        let over = since >= sweep_seconds(&sweep);
        let phase = if over {
            ProbePhase::Ended
        } else {
            ProbePhase::Playing
        };
        commands.extend(wizard.tick(report(request, phase), *now));
        if over || since >= until {
            return commands;
        }
        if since >= 0.0 {
            let shown = page(wizard).at_hz.expect("where it is");
            assert!((f64::from(shown) / sweep_hz(&sweep, since) - 1.0).abs() < 1e-3);
            let heard = sweep_hz(&sweep, (since - 0.19).max(0.0));
            let hold = (holds.iter()).find(|(_, low, high)| (*low..=*high).contains(&heard));
            match (held, hold) {
                (None, Some(&(what, ..))) => {
                    assert!(act(wizard, SweepAction::Press(what), *now).is_empty());
                    assert_eq!(page(wizard).pressed, Some(what));
                    held = Some(what);
                }
                (Some(_), None) => {
                    assert!(act(wizard, SweepAction::Release, *now).is_empty());
                    assert_eq!(page(wizard).pressed, None);
                    held = None;
                }
                _ => {}
            }
        } else {
            assert_eq!(page(wizard).at_hz, None, "no sound yet");
            act(wizard, SweepAction::Press(SweepHeard::Louder), *now);
            assert_eq!(page(wizard).pressed, None, "nothing to mark yet");
        }
        *now += TICK;
    }
}

const PEAK: Holds = (SweepHeard::Louder, 3000.0, 3600.0);
const DIP: Holds = (SweepHeard::Quieter, 5000.0, 6200.0);

#[test]
fn a_whole_session_marks_reviews_and_saves_and_a_second_pass_goes_the_other_way() {
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, now);
    assert_eq!((first.listening, first.step), (Listening::Headphones, 0));
    assert_eq!(sweep_of(&first), once(48_000.0, false, false));
    let view = page(&wizard);
    assert_eq!((view.stage, view.at_hz), (SweepStage::Playing, None));
    assert!(wizard.is_live());
    let commands = play_through(&mut wizard, &first, &mut now, &[PEAK, DIP], f64::MAX);

    // Both are found where they were heard, and play at once at the usual strength.
    let view = page(&wizard);
    assert_eq!((view.stage, view.picked), (SweepStage::Review, 0));
    assert_eq!(view.marks.len(), 2);
    for (mark, (_, low, high)) in view.marks.iter().zip([PEAK, DIP]) {
        let middle = (low * high).sqrt();
        assert!((f64::from(mark.hz) / middle).log2().abs() < 0.02);
        assert!((f64::from(mark.width_oct) - (high / low).log2()).abs() < 0.03);
        assert_eq!(mark.refused, None);
    }
    let entry = previewed(&commands).expect("heard at once");
    let spec = entry.tuning_spec().expect("plays");
    assert_eq!(spec.filters().len(), 2);
    assert!((spec.filters()[0].gain_db + 2.1).abs() < 1e-5);
    assert!(!wizard.is_live());

    // The picked place goes round; what changes is heard in that very sound.
    let round = only(&act(&mut wizard, SweepAction::Loop(true), now));
    let sound = sweep_of(&round);
    assert!(sound.round && round.step == 0);
    assert!(page(&wizard).playing);
    wizard.tick(report(&round, ProbePhase::Playing), now);
    let commands = act(&mut wizard, SweepAction::Stronger, now);
    let [Command::Preview(Some(stronger))] = commands.as_slice() else {
        panic!("no new sound: {commands:?}");
    };
    assert_ne!(stronger.sweep_filters, entry.sweep_filters);
    // Until the mark leaves the round.
    let moved = (0..20)
        .map(|_| act(&mut wizard, SweepAction::Higher, now))
        .find(|commands| !requests(commands).is_empty())
        .expect("the range moves in the end");
    assert!(sweep_of(&only(&moved)).high > sound.high);
    assert!(matches!(moved[0], Command::Preview(Some(_))), "first");
    // On to the next one, which goes round too, and to the result, which is music's.
    let next = only(&act(&mut wizard, SweepAction::NextMark, now));
    assert!(sweep_of(&next).round);
    assert_eq!(page(&wizard).picked, 1);
    let commands = act(&mut wizard, SweepAction::NextMark, now);
    assert_eq!(commands, [Command::Stop]);
    let view = page(&wizard);
    assert_eq!(view.stage, SweepStage::Result);
    assert!(view.curve.iter().any(|(_, db)| *db < -1.0));

    // Again: the other way, through what is found; a mark on top of another is one more.
    let again = only(&act(&mut wizard, SweepAction::Again, now));
    assert!(sweep_of(&again).falls);
    play_through(&mut wizard, &again, &mut now, &[DIP], f64::MAX);
    let view = page(&wizard);
    assert_eq!((view.stage, view.picked), (SweepStage::Review, 2));
    assert_eq!(view.marks.len(), 3);
    let middle = (DIP.1 * DIP.2).sqrt();
    assert!((f64::from(view.marks[2].hz) / middle).log2().abs() < 0.02);
    act(&mut wizard, SweepAction::NextMark, now);

    // Compared, then saved at half the strength.
    act(&mut wizard, SweepAction::Strength(0.5), now);
    let commands = act(&mut wizard, SweepAction::Compare(true), now);
    let [Command::Compared(entry, resting)] = commands.as_slice() else {
        panic!("{commands:?}");
    };
    assert!(resting.tuning && !resting.profile && !resting.hearing);
    let commands = act(&mut wizard, SweepAction::Compare(false), now);
    assert_eq!(commands, [Command::Preview(Some(entry.clone()))]);
    let commands = act(&mut wizard, SweepAction::Save, now);
    let kept = saved(&commands);
    assert_eq!(kept, *entry);
    assert!(kept.sweep_on && !kept.tone_on && kept.tuning_preamp_db == 0.0);
    assert_eq!(commands.last(), Some(&Command::Preview(None)));
    assert_eq!(wizard.page(), OcPage::Start);
    assert_eq!(wizard.view().sweep_switch, Some(true));
    assert_eq!(wizard.view().tone_switch, None);
    assert_eq!(wizard.draft.sweep_filters, kept.sweep_filters);
}

#[test]
fn a_pass_without_a_mark_goes_back_and_with_something_saved_to_the_result() {
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, now);
    play_through(&mut wizard, &first, &mut now, &[], f64::MAX);
    assert_eq!(page(&wizard).stage, SweepStage::Intro);

    let (mut wizard, mut now) = open_with(with_table(full_entry()));
    let first = start(&mut wizard, now);
    let commands = play_through(&mut wizard, &first, &mut now, &[], f64::MAX);
    let view = page(&wizard);
    assert_eq!((view.stage, view.marks.len()), (SweepStage::Result, 1));
    // Untouched, it is what was saved, to the letter.
    assert_eq!(previewed(&commands), None);
    let commands = act(&mut wizard, SweepAction::Save, now);
    assert_eq!(saved(&commands), full_entry());
}

/// A saved sweep is taken up as marks that make the same filters, and refined.
#[test]
fn a_saved_sweep_comes_back_as_its_marks_and_the_balance_stays() {
    let texts = ["PK 6200 -3 5", "PK 2400 -8.8 1.6", "PK 3300 2.4 3.1"];
    let filters = texts.map(|text| ProfileFilter::parse(text).expect("valid"));
    let strength = strength_of(&filters);
    assert!((strength - 8.8 / 9.0).abs() < 1e-6);
    for filter in &filters {
        let back = mark_of(filter, strength).expect("a mark").filter();
        assert_eq!(back.fc, filter.fc);
        assert!((f64::from(back.gain_db) * strength - f64::from(filter.gain_db)).abs() < 0.02);
        assert!(
            (back.q / filter.q - 1.0).abs() < 0.02,
            "{} {}",
            back.q,
            filter.q
        );
    }
    assert_eq!(strength_of(&[]), STRENGTH);
    let shelf = ProfileFilter::parse("LSC 100 2 0.7").expect("valid");
    assert_eq!(mark_of(&shelf, 0.7), None);

    let (mut wizard, mut now) = open_with(with_table(full_entry()));
    let first = start(&mut wizard, now);
    let commands = play_through(&mut wizard, &first, &mut now, &[PEAK], f64::MAX);
    let entry = previewed(&commands).expect("both marks play");
    assert_eq!(entry.sweep_filters.len(), 2);
    let kept = ProfileFilter::parse(&entry.sweep_filters[0]).expect("valid");
    assert!((kept.gain_db + 2.1).abs() < 0.02 && kept.fc == 6000.0);
    act(&mut wizard, SweepAction::NextMark, now);
    let kept = saved(&act(&mut wizard, SweepAction::Save, now));
    let mut expected = full_entry();
    expected.sweep_filters.clone_from(&kept.sweep_filters);
    assert_eq!(kept, expected, "nothing but the sweep's part differs");
    // Started again: it is as it was saved; and removed, the balance stays.
    act(&mut wizard, SweepAction::Open, now);
    assert_eq!(page(&wizard).marks.len(), 2);
    let kept = saved(&act(&mut wizard, SweepAction::Remove, now));
    assert!(kept.sweep_filters.is_empty() && !kept.sweep_on && kept.tone_on);
    assert_eq!(wizard.view().sweep_switch, None);
    assert!(wizard.draft.sweep_filters.is_empty());
}

/// Every place dropped, the saved ones among them: closing keeps what is saved, and Remove on the
/// result takes it out and nothing else.
#[test]
fn a_saved_sweep_goes_from_a_result_with_every_place_dropped() {
    for remove in [false, true] {
        let (mut wizard, mut now) = open_with(with_table(full_entry()));
        let first = start(&mut wizard, now);
        play_through(&mut wizard, &first, &mut now, &[PEAK], f64::MAX);
        assert_eq!(page(&wizard).marks.len(), 2);
        for _ in 0..2 {
            act(&mut wizard, SweepAction::Drop, now);
        }
        act(&mut wizard, SweepAction::NextMark, now);
        let view = page(&wizard);
        assert!(view.stage == SweepStage::Result && view.marks.is_empty() && view.saved);
        assert!(act(&mut wizard, SweepAction::Save, now).is_empty());
        if !remove {
            let commands = act(&mut wizard, SweepAction::Back, now);
            assert_eq!(commands, [Command::Preview(None)]);
            assert_eq!(wizard.saved, Some(full_entry()));
            continue;
        }
        let commands = act(&mut wizard, SweepAction::Remove, now);
        let mut expected = full_entry();
        expected.sweep_on = false;
        expected.sweep_filters.clear();
        assert_eq!(saved(&commands), expected);
        assert_eq!(commands.last(), Some(&Command::Preview(None)));
        assert_eq!(wizard.page(), OcPage::Start);
        assert_eq!(wizard.view().sweep_switch, None);
    }
}

#[test]
fn a_sweep_alone_removed_takes_its_entry_along() {
    let mut entry = OutputCalibration::new(DEVICE, "");
    entry.sweep_on = true;
    entry.sweep_filters = vec!["PK 6000 -2.1 4".to_owned()];
    let (mut wizard, now) = open_with(with_table(entry));
    act(&mut wizard, SweepAction::Open, now);
    let commands = act(&mut wizard, SweepAction::Remove, now);
    assert!(commands.contains(&Command::Remove(DEVICE.to_owned(), String::new())));
    assert!(wizard.saved.is_none() && wizard.draft.sweep_filters.is_empty());
}

#[test]
fn whatever_stops_a_pass_ends_the_held_mark_there_and_keeps_what_was_found() {
    type Stops = fn(&mut Wizard, &ProbeRequest, Instant) -> Vec<Command>;
    let stops: [(&str, bool, Stops); 7] = [
        ("Stop", true, |wizard, _, now| {
            wizard.act(OcAction::Stop, now)
        }),
        ("Escape", true, |wizard, _, now| {
            wizard.act(OcAction::Escape, now)
        }),
        ("hidden", true, |wizard, _, _| wizard.interrupt()),
        ("muted", true, |wizard, request, now| {
            wizard.set_context(Context {
                muted: true,
                ..context()
            });
            wizard.tick(report(request, ProbePhase::Playing), now)
        }),
        ("dropped", false, |wizard, request, now| {
            wizard.tick(report(request, ProbePhase::Dropped), now)
        }),
        ("refused", false, |wizard, request, now| {
            wizard.refused(request.generation, ProbeRefusal::EffectOutdated);
            wizard.tick(ProbeReport::default(), now)
        }),
        ("asleep", true, |wizard, request, now| {
            let later = now + Duration::from_secs(40);
            wizard.tick(report(request, ProbePhase::Playing), later)
        }),
    ];
    for (what, says_stop, stop) in stops {
        let (mut wizard, mut now) = open_with(context());
        let first = start(&mut wizard, now);
        // In the middle of the peak.
        play_through(&mut wizard, &first, &mut now, &[PEAK], 10.2);
        assert_eq!(page(&wizard).pressed, Some(SweepHeard::Louder), "{what}");
        let commands = stop(&mut wizard, &first, now);
        assert_eq!(commands.contains(&Command::Stop), says_stop, "{what}");
        assert!(requests(&commands).is_empty() && !commands.contains(&Command::Close));
        let view = page(&wizard);
        assert_eq!((view.stage, view.pressed), (SweepStage::Review, None));
        assert_eq!(view.marks.len(), 1, "{what}");
        assert!(!wizard.is_live(), "{what}");
        // The page's own release comes after, and means nothing any more.
        let commands = LET_GO.map(|action| wizard.act(action, now)).concat();
        assert!(commands.is_empty() && page(&wizard).marks.len() == 1);
    }
}

#[test]
fn an_old_effect_is_told_whether_it_says_so_itself_or_only_when_asked() {
    // Asked: the refusal is the window's message, and nothing was found.
    let (mut wizard, now) = open_with(context());
    let first = start(&mut wizard, now);
    wizard.refused(first.generation, ProbeRefusal::EffectOutdated);
    wizard.tick(ProbeReport::default(), now);
    assert_eq!(page(&wizard).stage, SweepStage::Intro);
    assert_eq!(wizard.view().message.as_deref(), Some(EFFECT_OUTDATED));
    // Heard while the page is open: both pages say so, and nothing else of the window does.
    let old = Context {
        tuning_outdated: true,
        ..context()
    };
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, now);
    play_through(&mut wizard, &first, &mut now, &[], 1.0);
    wizard.set_context(old.clone());
    let commands = wizard.tick(report(&first, ProbePhase::Playing), now);
    assert!(commands.contains(&Command::Stop));
    assert!(!page(&wizard).can_play);
    assert_eq!(wizard.view().message.as_deref(), Some(EFFECT_OUTDATED));
    assert!(requests(&act(&mut wizard, SweepAction::Start, now)).is_empty());
    act(&mut wizard, SweepAction::Back, now);
    let view = wizard.view();
    assert!(view.offers.tuning && view.offers.hearing && view.timing_editable && view.can_next);
    assert!(view.notes.is_empty(), "{:?}", view.notes);
    wizard.act(OcAction::Tone(ToneAction::Open), now);
    assert_eq!(wizard.view().message.as_deref(), Some(EFFECT_OUTDATED));
}

#[test]
fn it_is_offered_to_a_pair_and_plays_only_where_it_is_heard() {
    let now = Instant::now();
    for (layout, rate, offered) in [
        (stereo(), 0, true),
        (stereo(), 48_000, true),
        (stereo(), 16_000, false),
        (Layout::new(&[None]), 48_000, false),
    ] {
        let context = Context { rate, ..context() };
        let mut wizard = Wizard::open(DEVICE, "", layout, context, now);
        assert_eq!(wizard.view().offers.tuning, offered);
        act(&mut wizard, SweepAction::Open, now);
        assert_eq!(wizard.page() == OcPage::Sweep, offered);
    }
    for (changed, message) in [
        (
            Context {
                muted: true,
                ..context()
            },
            Some(SOUND_MUTED),
        ),
        (
            Context {
                power_off: true,
                ..context()
            },
            Some(POWER_OFF),
        ),
        (
            Context {
                effects_off: true,
                ..context()
            },
            Some(POWER_OFF),
        ),
        (
            Context {
                leveller: true,
                processed_by: Some("Acme".to_owned()),
                ..context()
            },
            None,
        ),
        (
            Context {
                original_sound: true,
                ..context()
            },
            None,
        ),
    ] {
        let (mut wizard, now) = open_with(changed);
        act(&mut wizard, SweepAction::Open, now);
        act(&mut wizard, SweepAction::Listen(Listener::Headphones), now);
        assert!(!page(&wizard).can_play);
        assert!(requests(&act(&mut wizard, SweepAction::Start, now)).is_empty());
        let said = wizard.view().message.expect("why");
        assert!(message.is_none_or(|message| message == said), "{said}");
    }
    // Speakers end the matter, also those named on another page.
    let (mut wizard, now) = open_with(context());
    wizard.listener = Some(Listener::SeparateSpeakers);
    act(&mut wizard, SweepAction::Open, now);
    assert!(act(&mut wizard, SweepAction::Start, now).is_empty());
    act(&mut wizard, SweepAction::Listen(Listener::Headphones), now);
    let first = only(&act(&mut wizard, SweepAction::Start, now));
    assert_eq!(first.listening, Listening::Headphones, "the quiet row");
}

#[test]
fn louder_begins_the_pass_again_a_step_up_to_the_last_and_every_opening_is_quiet() {
    let (mut wizard, mut now) = open_with(context());
    wizard.listener = Some(Listener::SeparateSpeakers);
    let mut request = start(&mut wizard, now);
    assert!(!page(&wizard).can_louder, "not before it plays");
    let last = crossfx_dsp::probe::Listening::Headphones.last_step();
    for step in 1..=last {
        play_through(&mut wizard, &request, &mut now, &[], 2.0);
        assert!(page(&wizard).can_louder);
        request = only(&act(&mut wizard, SweepAction::Louder, now));
        assert_eq!(request.step, step);
        assert!(!sweep_of(&request).falls);
        assert_eq!(page(&wizard).at_hz, None);
    }
    // What was marked before the last "Louder" stays, and is heard through.
    play_through(&mut wizard, &request, &mut now, &[PEAK], f64::MAX);
    assert!(!page(&wizard).can_louder);
    assert_eq!(page(&wizard).marks.len(), 1);
    // The round is as loud as the pass was.
    assert_eq!(
        only(&act(&mut wizard, SweepAction::Loop(true), now)).step,
        last
    );
    act(&mut wizard, SweepAction::Back, now);
    act(&mut wizard, SweepAction::Back, now);
    assert_eq!((wizard.page(), wizard.step()), (OcPage::Start, 0));
    assert_eq!(start(&mut wizard, now).step, 0);
    // The slider in front of the tone is the limit: no step helps, and the page says what does.
    let (mut wizard, now) = open_with(context());
    let first = start(&mut wizard, now);
    let limited = ProbeReport {
        slider_limits: true,
        ..report(&first, ProbePhase::Playing)
    };
    wizard.tick(limited, now);
    let view = page(&wizard);
    assert!(!view.can_louder && view.note.is_some());
}

#[test]
fn louder_in_the_middle_keeps_the_marks_of_the_pass_and_plays_them() {
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, now);
    play_through(&mut wizard, &first, &mut now, &[PEAK], 14.0);
    let commands = act(&mut wizard, SweepAction::Louder, now);
    assert!(previewed(&commands).is_some_and(|entry| entry.sweep_filters.len() == 1));
    let second = only(&commands);
    play_through(&mut wizard, &second, &mut now, &[DIP], f64::MAX);
    let view = page(&wizard);
    assert_eq!(
        (view.marks.len(), view.picked),
        (2, 0),
        "one review of both"
    );
}

/// A pass takes tens of seconds and is not given up, and a lane that fell silent is.
#[test]
fn a_pass_is_waited_for_as_long_as_it_lasts_and_no_longer() {
    let sound = ProbeSound::Sweep(once(48_000.0, false, false));
    assert!(sound_longest(sound) > Duration::from_secs(24));
    assert!(sound_longest(sound) < Duration::from_secs(32));
    assert!(sound_longest(ProbeSound::Front) < Duration::from_secs(8));
    let (mut wizard, now) = open_with(context());
    let first = start(&mut wizard, now);
    // It never began.
    let commands = wizard.tick(ProbeReport::default(), now + Duration::from_secs(4));
    assert_eq!(commands, [Command::Stop]);
    assert_eq!(page(&wizard).stage, SweepStage::Intro);
    assert!(wizard.view().message.is_some());
    assert!(first.step == 0);
}

#[test]
fn eight_places_are_all_there_are_and_a_refused_one_never_plays() {
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, now);
    // Taps at nine places, two of them in the ear's own null; the last is one too many.
    let begins = now + Duration::from_millis(300);
    wizard.tick(report(&first, ProbePhase::Playing), begins);
    for tap in 0..9 {
        now = begins + Duration::from_millis(2400 * (tap + 1));
        wizard.tick(report(&first, ProbePhase::Playing), now);
        assert_eq!(page(&wizard).full, tap >= 8);
        act(&mut wizard, SweepAction::Press(SweepHeard::Quieter), now);
        act(&mut wizard, SweepAction::Release, now);
    }
    assert_eq!(page(&wizard).marks.len(), MOST_SWEEP_FILTERS);
    let commands = wizard.act(OcAction::Stop, now);
    let view = page(&wizard);
    let refused = view.marks.iter().filter(|mark| mark.refused.is_some());
    let refused = refused.count();
    assert!(refused > 0 && refused < 8);
    let entry = previewed(&commands).expect("the others play");
    assert_eq!(entry.sweep_filters.len(), 8 - refused);
    // Dropped, there is room again.
    act(&mut wizard, SweepAction::Drop, now);
    assert!(!page(&wizard).full);
    // All but the refused gone: nothing to save, however hard it is tried.
    while let Some(index) = (page(&wizard).marks.iter()).position(|mark| mark.refused.is_none()) {
        act(&mut wizard, SweepAction::Pick(index), now);
        act(&mut wizard, SweepAction::Drop, now);
    }
    while page(&wizard).stage == SweepStage::Review {
        act(&mut wizard, SweepAction::NextMark, now);
    }
    assert!(act(&mut wizard, SweepAction::Save, now).is_empty());
    // At the top of the sweep it is the end of hearing.
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, now);
    let top = [(SweepHeard::Quieter, 13_500.0, 20_000.0)];
    let commands = play_through(&mut wizard, &first, &mut now, &top, f64::MAX);
    assert_eq!(
        page(&wizard).marks[0].refused.as_deref(),
        Some(SWEEP_EDGE),
        "held to the end"
    );
    assert!(previewed(&commands).is_none_or(|entry| entry.sweep_filters.is_empty()));
}

#[test]
fn out_of_sight_the_saved_calibration_plays_and_the_page_comes_back_as_it_was() {
    let (mut wizard, mut now) = open_with(with_table(full_entry()));
    let first = start(&mut wizard, now);
    let commands = play_through(&mut wizard, &first, &mut now, &[PEAK], f64::MAX);
    let entry = previewed(&commands).expect("plays");
    act(&mut wizard, SweepAction::NextMark, now);
    act(&mut wizard, SweepAction::Compare(true), now);
    assert_eq!(wizard.interrupt(), [Command::Preview(None)]);
    assert!(!page(&wizard).comparing);
    let hidden = Context {
        hidden: true,
        ..with_table(full_entry())
    };
    wizard.set_context(hidden);
    assert!(wizard.tick(ProbeReport::default(), now).is_empty());
    wizard.set_context(with_table(full_entry()));
    let commands = wizard.tick(ProbeReport::default(), now);
    assert_eq!(commands, [Command::Preview(Some(entry))]);
    assert!(wizard.tick(ProbeReport::default(), now).is_empty(), "once");
    // The round stops too, with its mark kept.
    let again = only(&act(&mut wizard, SweepAction::Again, now));
    play_through(&mut wizard, &again, &mut now, &[DIP], f64::MAX);
    act(&mut wizard, SweepAction::Loop(true), now);
    assert_eq!(wizard.interrupt(), [Command::Stop, Command::Preview(None)]);
    assert_eq!(page(&wizard).stage, SweepStage::Review);
    assert!(!page(&wizard).playing);
    // Escape with nothing playing leaves, and so do Back and Close: the preview ends.
    let commands = wizard.act(OcAction::Escape, now);
    assert_eq!(commands, [Command::Preview(None), Command::Close]);
}

/// Every other page's save and preview has both parts as they are saved, and a part switched off
/// stays off.
#[test]
fn saving_another_page_neither_loses_a_part_nor_brings_one_back() {
    let both = |entry: &OutputCalibration| {
        (
            entry.sweep_on,
            entry.sweep_filters.clone(),
            entry.tone_on,
            entry.tone_filters.clone(),
        )
    };
    let (mut wizard, now) = open_with(with_table(full_entry()));
    let off = saved(&act(&mut wizard, SweepAction::On(false), now));
    assert!(!off.sweep_on && off.tone_on);
    let expected = both(&off);
    for action in [
        OcAction::Profile(false),
        OcAction::ChannelCheck(false),
        OcAction::Profile(true),
    ] {
        assert_eq!(both(&saved(&wizard.act(action, now))), expected);
    }
    // The channel check's draft: previewed and saved whole.
    wizard.act(OcAction::OpenDelays, now);
    let commands = wizard.act(OcAction::Delay(0, 2.0), now);
    assert_eq!(both(&previewed(&commands).expect("heard")), expected);
    wizard.act(OcAction::Next, now);
    assert_eq!(both(&saved(&wizard.act(OcAction::Save, now))), expected);
    // Removed on its own page, the draft does not bring it back.
    let (mut wizard, now) = open_with(with_table(full_entry()));
    act(&mut wizard, SweepAction::Open, now);
    act(&mut wizard, SweepAction::Remove, now);
    wizard.act(OcAction::OpenDelays, now);
    wizard.act(OcAction::Delay(0, 2.0), now);
    wizard.act(OcAction::Next, now);
    let kept = saved(&wizard.act(OcAction::Save, now));
    assert!(kept.sweep_filters.is_empty() && kept.tone_on);
    // Another profile changes neither.
    let (mut wizard, now) = open_with(with_table(full_entry()));
    wizard.act(OcAction::OpenProfile, now);
    wizard.import(
        Some("other.txt"),
        Some(b"Filter 1: ON PK Fc 900 Hz Gain -4 dB Q 1"),
    );
    let kept = saved(&wizard.act(OcAction::SaveProfile, now));
    assert_eq!(both(&kept), both(&full_entry()));
    assert_ne!(kept.filters, full_entry().filters);
    // All of it removed is all of it.
    wizard.act(OcAction::Remove, now);
    assert!(wizard.draft.tone_filters.is_empty());
}

/// Without the tuning's keys the window asks the engine for exactly what it did.
#[test]
fn an_older_entry_is_previewed_as_before() {
    let mut entry = full_entry();
    entry.sweep_on = false;
    entry.sweep_filters.clear();
    entry.tone_on = false;
    entry.tone_filters.clear();
    let (mut wizard, now) = open_with(with_table(entry.clone()));
    wizard.act(OcAction::OpenDelays, now);
    let commands = wizard.act(OcAction::Delay(0, 2.0), now);
    entry.delays_ms.insert("FL".to_owned(), 2.0);
    entry.timing_on = true;
    let previewed = previewed(&commands).expect("heard");
    assert_eq!(previewed, entry);
    assert_eq!(previewed.spec().tuning, None);
    assert_eq!(wizard.view().sweep_switch, None);
}

#[test]
fn the_parts_are_named_and_nothing_of_them_is_printed() {
    let entry = full_entry();
    let table = [entry.clone()];
    let tip = super::super::tooltip(&table, DEVICE, "");
    assert!(tip.ends_with("Sweep, Tonal balance"), "{tip}");
    let mut off = entry.clone();
    off.sweep_on = false;
    let tip = super::super::tooltip(&[off], DEVICE, "");
    assert!(!tip.contains("Sweep") && tip.contains("Tonal balance"));

    let (mut wizard, mut now) = open_with(with_table(entry));
    let first = start(&mut wizard, now);
    play_through(&mut wizard, &first, &mut now, &[PEAK], f64::MAX);
    let round = act(&mut wizard, SweepAction::Loop(true), now);
    let printed = format!("{:?} {:?} {round:?}", wizard.sweep, wizard.sent);
    let sound = sweep_of(&only(&round));
    for personal in [
        format!("low: {}", sound.low),
        format!("high: {}", sound.high),
        "Mark {".to_owned(),
        "-2.1".to_owned(),
        "gain".to_owned(),
    ] {
        assert!(!printed.contains(&personal), "{personal}: {printed}");
    }
    let printed = format!("{wizard:?}");
    assert!(!printed.contains("-2.1") && !printed.contains("PK 6000"));
}
