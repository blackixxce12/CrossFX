//! The hearing check from the window's side: a whole check with made-up listeners, what stops it
//! and what only the user starts again, what is saved, and that none of it is printed.

use super::super::tests::{DEVICE, context, ended, requests, saved_profile, stereo};
use super::super::{Context, Layout};
use super::*;
use crossfx_core::calibration::{ProbeRefusal, ProbeRequest, TONE_SILENT};
use crossfx_ui::dialogs::output_calibration::{Heard, LET_GO, MicFileAction, OcAction};

/// Somebody who hears a tone at each frequency from this many decibels under the loudest on.
type Listens = [u8; HEARING_BANDS];

const EVEN: [Listens; 2] = [[45; HEARING_BANDS]; 2];
/// The high frequencies are heard late, on the right more so.
const SLOPING: [Listens; 2] = [[55, 55, 55, 40, 30, 25, 20], [55, 55, 55, 35, 25, 20, 15]];

fn act(wizard: &mut Wizard, action: HearingAction, now: Instant) -> Vec<Command> {
    wizard.act(OcAction::Hearing(action), now)
}

fn page(wizard: &Wizard) -> HearingView {
    wizard.view().hearing_page.expect("the check's page")
}

fn open_with(context: Context) -> (Wizard, Instant) {
    let now = Instant::now();
    (Wizard::open(DEVICE, "", stereo(), context, now), now)
}

/// The first tone of the check, asked for.
fn start(wizard: &mut Wizard, listener: Listener, now: Instant) -> ProbeRequest {
    act(wizard, HearingAction::Open, now);
    assert_eq!(wizard.page(), OcPage::Hearing);
    assert!(act(wizard, HearingAction::Next, now).is_empty());
    assert_eq!(page(wizard).stage, HearingStage::Intro, "who listens first");
    act(wizard, HearingAction::Listen(listener), now);
    act(wizard, HearingAction::Next, now);
    assert_eq!(page(wizard).stage, HearingStage::Prepare);
    let commands = act(wizard, HearingAction::Start, now);
    only(&commands)
}

fn only(commands: &[Command]) -> ProbeRequest {
    let mut requests = requests(commands);
    assert_eq!(requests.len(), 1, "{commands:?}");
    requests.remove(0)
}

fn tone(request: &ProbeRequest) -> (Ear, usize, u8) {
    let ProbeSound::Tone { ear, hz, down } = request.sound else {
        panic!("not a tone: {request:?}");
    };
    (ear, usize::from(hz), down)
}

/// Answer `request` and every tone after it, until the check stands elsewhere.
fn go_through(
    wizard: &mut Wizard,
    mut request: ProbeRequest,
    now: &mut Instant,
    mut heard: impl FnMut(Ear, usize, u8) -> bool,
) -> Vec<Command> {
    for _ in 0..400 {
        ended(wizard, request.generation, *now);
        let (ear, hz, down) = tone(&request);
        let answer = HearingAction::Answer(heard(ear, hz, down));
        let commands = act(wizard, answer, *now);
        if page(wizard).stage != HearingStage::Asking {
            return commands;
        }
        assert!(commands.is_empty(), "the next tone waits: {commands:?}");
        assert!(wizard.is_live(), "the clock is looked at");
        *now += PAUSE + Duration::from_millis(PAUSE_VARIES_MS);
        request = only(&wizard.tick(ProbeReport::default(), *now));
    }
    panic!("the check does not end");
}

fn hears(listener: [Listens; 2]) -> impl FnMut(Ear, usize, u8) -> bool {
    move |ear, hz, down| down != TONE_SILENT && down <= listener[usize::from(ear == Ear::Right)][hz]
}

/// Both ears on headphones, to the result.
fn check(wizard: &mut Wizard, listener: [Listens; 2], now: &mut Instant) -> Vec<Command> {
    let first = start(wizard, Listener::Headphones, *now);
    assert_eq!(tone(&first).0, Ear::Left);
    go_through(wizard, first, now, hears(listener));
    assert_eq!(page(wizard).stage, HearingStage::Break);
    assert!(wizard.tick(ProbeReport::default(), *now).is_empty());
    let second = only(&act(wizard, HearingAction::GoOn, *now));
    assert_eq!(tone(&second).0, Ear::Right);
    let commands = go_through(wizard, second, now, hears(listener));
    assert_eq!(page(wizard).stage, HearingStage::Result);
    commands
}

fn saved(commands: &[Command]) -> OutputCalibration {
    commands
        .iter()
        .find_map(|command| match command {
            Command::Save(entry) => Some(entry.clone()),
            _ => None,
        })
        .expect("saved")
}

fn with_table(entry: OutputCalibration) -> Context {
    Context {
        table: vec![entry],
        ..context()
    }
}

#[test]
fn a_sloping_loss_is_found_drawn_compared_and_saved() {
    let (mut wizard, mut now) = open_with(context());
    let commands = check(&mut wizard, SLOPING, &mut now);
    let [Command::Preview(Some(entry))] = commands.as_slice() else {
        panic!("the result plays at once: {commands:?}");
    };
    let entry = entry.clone();
    assert!(entry.hearing_on && !entry.hearing_both);
    let spec = entry.hearing_spec().expect("valid").expect("plays");
    assert!(spec.right_db[6] > 0.0 && spec.left_db[0] == 0.0);
    // The graph is what the filters do, not what was asked of them.
    let view = page(&wizard);
    assert!(!view.even && view.no_profile);
    let designed = SideDesigned::hearing(&spec, 48_000.0).expect("filters");
    for side in [0, 1] {
        assert_eq!(view.points[side].len(), HEARING_BANDS);
        for &(hz, db) in &view.points[side] {
            let plays = designed.response_db(f64::from(hz))[side] - designed.preamp_db;
            assert!((f64::from(db) - plays).abs() < 1e-3);
        }
    }
    // Held, the gains rest; let go, they play.
    let held = act(&mut wizard, HearingAction::Compare(true), now);
    assert!(matches!(held.as_slice(), [Command::Compared(with, resting)]
            if *with == entry && resting.hearing));
    assert!(page(&wizard).comparing);
    assert_eq!(
        wizard.interrupt(),
        [Command::Preview(Some(entry.clone()))],
        "hidden, it is let go"
    );
    act(&mut wizard, HearingAction::Compare(true), now);
    assert!(page(&wizard).comparing);
    let commands = LET_GO.map(|action| wizard.act(action, now)).concat();
    assert_eq!(commands, [Command::Preview(Some(entry.clone()))]);
    assert!(!page(&wizard).comparing, "its window has lost the focus");
    let commands = act(&mut wizard, HearingAction::Save, now);
    assert_eq!(saved(&commands), entry);
    assert_eq!(wizard.page(), OcPage::Start);
    assert_eq!(wizard.view().hearing_switch, Some(true));
    // What the channel check saves next still has it.
    assert_eq!(wizard.draft.hearing_left_at, entry.hearing_left_at);
}

#[test]
fn even_answers_are_told_so_and_cannot_be_saved() {
    let (mut wizard, mut now) = open_with(context());
    check(&mut wizard, EVEN, &mut now);
    assert!(page(&wizard).even);
    assert!(act(&mut wizard, HearingAction::Save, now).is_empty());
    assert_eq!(page(&wizard).stage, HearingStage::Result);
    let left = act(&mut wizard, HearingAction::Back, now);
    assert_eq!(left, [Command::Preview(None)]);
}

#[test]
fn speakers_are_asked_about_once_for_both_ears_and_are_no_louder_than_headphones() {
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, Listener::SeparateSpeakers, now);
    assert_eq!(
        first.listening,
        crossfx_core::calibration::Listening::Headphones
    );
    assert_eq!(first.step, 0);
    let commands = go_through(&mut wizard, first, &mut now, |ear, hz, down| {
        assert_eq!(ear, Ear::Both);
        down != TONE_SILENT && down <= SLOPING[0][hz]
    });
    let [Command::Preview(Some(entry))] = commands.as_slice() else {
        panic!("{commands:?}");
    };
    assert!(entry.hearing_both);
    assert_eq!(entry.hearing_left_db, entry.hearing_right_db);
    assert!(!page(&wizard).no_profile, "that is about headphones");
    // The channel check's own question is not answered by it: louder steps stay locked.
    assert_eq!(wizard.listener, None);
}

#[test]
fn who_answers_silence_or_hears_nothing_is_told_and_nothing_is_found() {
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, Listener::Headphones, now);
    go_through(&mut wizard, first, &mut now, |_, _, _| true);
    assert_eq!(page(&wizard).stage, HearingStage::Failed);
    assert_eq!(wizard.view().message.as_deref(), Some(HEARD_SILENCE));
    assert!(wizard.tick(ProbeReport::default(), now).is_empty());
    // Again, and nothing is heard: this ear may be left out, but not both.
    for left in [true, false] {
        let action = if left {
            HearingAction::TryAgain
        } else {
            HearingAction::GoOn
        };
        let again = only(&act(&mut wizard, action, now));
        go_through(&mut wizard, again, &mut now, |_, _, _| false);
        let view = page(&wizard);
        assert_eq!((view.stage, view.can_skip), (HearingStage::Silent, left));
        assert_eq!(wizard.view().message.as_deref(), Some(NO_SOUND_HEARD_HERE));
        act(&mut wizard, HearingAction::SkipEar, now);
    }
    assert_eq!(page(&wizard).stage, HearingStage::Silent);
    act(&mut wizard, HearingAction::StartAgain, now);
    assert_eq!(page(&wizard).stage, HearingStage::Prepare);
}

#[test]
fn who_hears_nothing_is_told_of_the_volume_that_changes_the_tones() {
    // The effect plays in front of the device's volume. With a driver, a cable or PipeWire the
    // tones are capped behind CrossFX's own, which would only make the music louder (N14-2).
    for (mode, message) in [
        (Some(Entry::Apo), NO_SOUND_HEARD),
        (Some(Entry::FxsoundCrossfx), NO_SOUND_HEARD_HERE),
        (Some(Entry::Cable), NO_SOUND_HEARD_HERE),
        (None, NO_SOUND_HEARD_HERE),
    ] {
        let (mut wizard, mut now) = open_with(Context { mode, ..context() });
        let first = start(&mut wizard, Listener::Headphones, now);
        go_through(&mut wizard, first, &mut now, |_, _, _| false);
        assert_eq!(page(&wizard).stage, HearingStage::Silent, "{mode:?}");
        assert_eq!(wizard.view().message.as_deref(), Some(message), "{mode:?}");
    }
}

#[test]
fn nothing_on_the_page_tells_a_silent_tone_from_the_others() {
    let (mut wizard, mut now) = open_with(context());
    let mut request = start(&mut wizard, Listener::Headphones, now);
    let (mut silent, mut heard) = (Vec::new(), Vec::new());
    for _ in 0..40 {
        let mut playing = page(&wizard);
        playing.progress = 0.0;
        let message = wizard.view().message;
        assert!(!playing.answerable);
        // An answer before the tone is over is none.
        assert!(act(&mut wizard, HearingAction::Answer(true), now).is_empty());
        assert!(!wizard.hearing_is_due());
        ended(&mut wizard, request.generation, now);
        assert!(page(&wizard).answerable);
        let (ear, hz, down) = tone(&request);
        let views = if down == TONE_SILENT {
            &mut silent
        } else {
            &mut heard
        };
        views.push((playing, message));
        let answer = HearingAction::Answer(hears(EVEN)(ear, hz, down));
        act(&mut wizard, answer, now);
        // Nor is a second answer to one tone.
        assert!(act(&mut wizard, HearingAction::Answer(true), now).is_empty());
        if page(&wizard).stage != HearingStage::Asking {
            break;
        }
        now += Duration::from_secs(2);
        request = only(&wizard.tick(ProbeReport::default(), now));
    }
    assert!(!silent.is_empty() && !heard.is_empty());
    for view in silent.iter().chain(&heard) {
        assert!(*view == heard[0]);
    }
}

#[test]
fn whatever_stops_a_tone_pauses_the_check_and_only_continue_plays_it_again() {
    type Stops = fn(&mut Wizard, Instant) -> Vec<Command>;
    let stops: [(&str, Stops); 4] = [
        ("Stop", |wizard, now| wizard.act(OcAction::Stop, now)),
        ("Escape", |wizard, now| wizard.act(OcAction::Escape, now)),
        ("hidden, power or mode", |wizard, _| wizard.interrupt()),
        ("the power's note", |wizard, now| {
            let off = Context {
                power_off: true,
                ..context()
            };
            wizard.set_context(off);
            let commands = wizard.tick(ProbeReport::default(), now);
            wizard.set_context(context());
            commands
        }),
    ];
    for (what, stop) in stops {
        let (mut wizard, now) = open_with(context());
        let first = start(&mut wizard, Listener::Headphones, now);
        let commands = stop(&mut wizard, now);
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, Command::Stop)),
            "{what}: {commands:?}"
        );
        assert_eq!(page(&wizard).stage, HearingStage::Paused, "{what}");
        for seconds in 1..20 {
            let later = now + Duration::from_secs(seconds);
            assert!(
                wizard.tick(ProbeReport::default(), later).is_empty(),
                "{what}"
            );
        }
        assert!(act(&mut wizard, HearingAction::Answer(true), now).is_empty());
        let again = only(&act(&mut wizard, HearingAction::GoOn, now));
        assert_eq!(again.sound, first.sound, "{what}");
        assert_ne!(again.generation, first.generation);
    }
}

#[test]
fn escape_between_a_tone_and_its_answer_pauses_and_does_not_close() {
    let (mut wizard, now) = open_with(context());
    let first = start(&mut wizard, Listener::Headphones, now);
    ended(&mut wizard, first.generation, now);
    let commands = wizard.act(OcAction::Escape, now);
    assert!(!commands.contains(&Command::Close), "{commands:?}");
    assert_eq!(page(&wizard).stage, HearingStage::Paused);
    assert!(wizard.act(OcAction::Escape, now).contains(&Command::Close));
}

#[test]
fn a_tone_cut_off_or_refused_is_not_answered() {
    // The effect let go of it, or something else plays there.
    let (mut wizard, now) = open_with(context());
    let first = start(&mut wizard, Listener::Headphones, now);
    let dropped = ProbeReport {
        generation: first.generation,
        phase: ProbePhase::Dropped,
        slider_limits: false,
    };
    assert!(requests(&wizard.tick(dropped, now)).is_empty());
    assert_eq!(page(&wizard).stage, HearingStage::Paused);
    let again = only(&act(&mut wizard, HearingAction::GoOn, now));
    wizard.refused(again.generation, ProbeRefusal::Elsewhere);
    wizard.tick(ProbeReport::default(), now);
    assert_eq!(page(&wizard).stage, HearingStage::Paused);
    assert!(wizard.view().message.is_some());
    // The engine never answers: the check does not wait for ever.
    only(&act(&mut wizard, HearingAction::GoOn, now));
    let later = now + Duration::from_secs(60);
    assert!(requests(&wizard.tick(ProbeReport::default(), later)).is_empty());
    assert_eq!(page(&wizard).stage, HearingStage::Paused);
}

#[test]
fn a_tone_that_starts_and_never_ends_pauses_the_check() {
    // The lane fell asleep under it: its last word stands at "Playing" for ever (N14-1).
    let (mut wizard, now) = open_with(context());
    let first = start(&mut wizard, Listener::Headphones, now);
    let playing = ProbeReport {
        generation: first.generation,
        phase: ProbePhase::Playing,
        slider_limits: false,
    };
    // The longest a sound may take, its wait to start included, is waited out.
    for tenths in 0..=66 {
        let at = now + Duration::from_millis(100 * tenths);
        assert!(wizard.tick(playing, at).is_empty(), "{tenths}");
    }
    assert_eq!(page(&wizard).stage, HearingStage::Asking);
    let later = now + Duration::from_secs(8);
    assert_eq!(wizard.tick(playing, later), [Command::Stop]);
    assert_eq!(page(&wizard).stage, HearingStage::Paused);
    assert!(wizard.view().message.is_some(), "and says why");
    assert!(wizard.tick(playing, later).is_empty(), "once");
    assert!(act(&mut wizard, HearingAction::Answer(true), later).is_empty());
    let again = only(&act(&mut wizard, HearingAction::GoOn, later));
    assert_eq!(again.sound, first.sound);
    ended(
        &mut wizard,
        again.generation,
        later + Duration::from_secs(2),
    );
    assert!(page(&wizard).answerable);
}

#[test]
fn another_volume_mode_mute_or_rate_starts_the_check_again() {
    let at = |db: f32| ProbeVolume {
        levels_db: vec![db; 2],
        muted: false,
    };
    let restarted = |wizard: &Wizard, commands: &[Command], message: &str| {
        assert!(requests(commands).is_empty());
        assert_eq!(page(wizard).stage, HearingStage::Prepare);
        assert_eq!(wizard.view().message.as_deref(), Some(message));
        assert!(wizard.hearing.test.is_none(), "nothing answered is kept");
    };
    let (mut wizard, now) = open_with(context());
    start(&mut wizard, Listener::Headphones, now);
    assert!(wizard.tone_volume(&at(-12.0)).is_empty());
    assert!(wizard.tone_volume(&at(-12.1)).is_empty());
    let commands = wizard.tone_volume(&at(-9.0));
    assert!(commands.contains(&Command::Stop), "{commands:?}");
    restarted(&wizard, &commands, VOLUME_CHANGED);
    // While paused too: the answers before it were given at another volume.
    act(&mut wizard, HearingAction::Start, now);
    wizard.tone_volume(&at(-9.0));
    wizard.act(OcAction::Stop, now);
    let commands = wizard.tone_volume(&at(-20.0));
    restarted(&wizard, &commands, VOLUME_CHANGED);
    for (changed, message) in [
        (
            Context {
                mode: Some(Entry::Apo),
                ..context()
            },
            OUTPUT_CHANGED,
        ),
        (
            Context {
                rate: 16_000,
                ..context()
            },
            OUTPUT_CHANGED,
        ),
        (
            Context {
                muted: true,
                ..context()
            },
            VOLUME_CHANGED,
        ),
    ] {
        let (mut wizard, now) = open_with(context());
        let first = start(&mut wizard, Listener::Headphones, now);
        ended(&mut wizard, first.generation, now);
        act(&mut wizard, HearingAction::Answer(true), now);
        let later = now + Duration::from_secs(2);
        only(&wizard.tick(ProbeReport::default(), later));
        wizard.set_context(changed);
        let commands = wizard.tick(ProbeReport::default(), now);
        assert!(commands.contains(&Command::Stop), "{commands:?}");
        restarted(&wizard, &commands, message);
    }
}

#[test]
fn an_effects_rate_known_only_while_it_plays_starts_nothing_again() {
    let at = |rate| Context {
        rate,
        mode: Some(Entry::Apo),
        ..context()
    };
    let (mut wizard, mut now) = open_with(at(48_000));
    let first = start(&mut wizard, Listener::Headphones, now);
    // The first tone plays, and the effect says what it runs at.
    wizard.set_context(at(16_000));
    go_through(&mut wizard, first, &mut now, |ear, hz, down| {
        assert!(tone_fits(hz as u8, 16_000.0));
        hears(SLOPING)(ear, hz, down)
    });
    assert_eq!(page(&wizard).stage, HearingStage::Break);
    // Silence, and it says nothing again.
    wizard.set_context(at(48_000));
    assert!(wizard.tick(ProbeReport::default(), now).is_empty());
    assert_eq!(page(&wizard).stage, HearingStage::Break);
    let second = only(&act(&mut wizard, HearingAction::GoOn, now));
    go_through(&mut wizard, second, &mut now, |ear, hz, down| {
        assert!(tone_fits(hz as u8, 16_000.0));
        hears(SLOPING)(ear, hz, down)
    });
    assert_eq!(page(&wizard).stage, HearingStage::Result);
}

#[test]
fn a_slider_too_low_for_the_tone_starts_again_on_a_lane_and_says_nothing_of_the_effect() {
    for (mode, stage) in [
        (None, HearingStage::Prepare),
        (Some(Entry::Apo), HearingStage::Asking),
    ] {
        let (mut wizard, now) = open_with(Context { mode, ..context() });
        let first = start(&mut wizard, Listener::Headphones, now);
        let limited = ProbeReport {
            generation: first.generation,
            phase: ProbePhase::Ended,
            slider_limits: true,
        };
        wizard.tick(limited, now);
        assert_eq!(page(&wizard).stage, stage, "{mode:?}");
        assert_eq!(page(&wizard).answerable, mode.is_some());
    }
}

#[test]
fn no_tone_is_played_muted_behind_a_leveller_or_with_the_power_off() {
    for blocked in [
        Context {
            muted: true,
            ..context()
        },
        Context {
            leveller: true,
            processed_by: Some("DTS".to_owned()),
            ..context()
        },
        Context {
            power_off: true,
            ..context()
        },
    ] {
        let (mut wizard, now) = open_with(context());
        act(&mut wizard, HearingAction::Open, now);
        act(
            &mut wizard,
            HearingAction::Listen(Listener::Headphones),
            now,
        );
        act(&mut wizard, HearingAction::Next, now);
        wizard.set_context(blocked);
        assert!(!page(&wizard).can_play);
        assert!(wizard.view().message.is_some());
        assert!(act(&mut wizard, HearingAction::Start, now).is_empty());
    }
}

#[test]
fn a_low_rate_leaves_eight_kilohertz_out_and_one_channel_has_no_check() {
    let low = Context {
        rate: 16_000,
        ..context()
    };
    let (mut wizard, mut now) = open_with(low);
    let first = start(&mut wizard, Listener::SeparateSpeakers, now);
    let commands = go_through(&mut wizard, first, &mut now, |_, hz, down| {
        assert!(tone_fits(hz as u8, 16_000.0), "{hz}");
        down != TONE_SILENT && down <= SLOPING[0][hz]
    });
    let [Command::Preview(Some(entry))] = commands.as_slice() else {
        panic!("{commands:?}");
    };
    assert_eq!(entry.hearing_left_db[6], 0.0);
    assert!(page(&wizard).points[0].len() < HEARING_BANDS);

    let mono = Layout::new(&[Some(crossfx_core::calibration::Position::Mono)]);
    let mut wizard = Wizard::open(DEVICE, "", mono, context(), now);
    assert!(!wizard.view().offers.hearing);
    assert!(act(&mut wizard, HearingAction::Open, now).is_empty());
    assert_eq!(wizard.page(), OcPage::Start);
}

/// An entry with a profile and a check of `SLOPING`'s kind.
fn with_check() -> OutputCalibration {
    let at = vec![-55.0, -55.0, -55.0, -40.0, -30.0, -25.0, -20.0];
    let mut entry = OutputCalibration {
        hearing_on: true,
        hearing_left_at: at.clone(),
        hearing_right_at: at,
        ..OutputCalibration::new(DEVICE, "")
    };
    let thresholds = entry.hearing_thresholds().expect("a whole set");
    put_gains(&mut entry, &gains(&thresholds, &[[0.0; HEARING_BANDS]; 2]));
    entry
}

#[test]
fn another_profile_works_the_gains_out_again_and_the_same_one_leaves_them() {
    let was = with_check();
    let mut same = was.clone();
    same.name = "renamed".to_owned();
    let before = same.clone();
    refit_hearing(&was, &mut same);
    assert!(same == before);
    // A profile that raises the highs itself leaves less to raise.
    let mut lifted = was.clone();
    lifted.profile = "One".to_owned();
    lifted.profile_on = true;
    lifted.preamp_db = -12.0;
    lifted.filters = vec!["HSC 2500 12 0.7".to_owned()];
    refit_hearing(&was, &mut lifted);
    let sum = |entry: &OutputCalibration| entry.hearing_left_db.iter().sum::<f32>();
    assert!(sum(&lifted) < sum(&was));
    assert_eq!(lifted.hearing_left_at, was.hearing_left_at);
    // And back: what was.
    let mut back = lifted.clone();
    back.profile_on = false;
    refit_hearing(&lifted, &mut back);
    assert_eq!(back.hearing_left_db, was.hearing_left_db);
    // Gains whose thresholds are damaged stay.
    let mut damaged = lifted.clone();
    damaged.hearing_left_at.pop();
    let kept = damaged.hearing_left_db.clone();
    damaged.profile_on = false;
    refit_hearing(&lifted, &mut damaged);
    assert_eq!(damaged.hearing_left_db, kept);
}

#[test]
fn a_check_the_profile_leaves_nothing_to_do_is_off_until_a_profile_does() {
    let mut entry = with_check();
    // A slight loss, which this profile makes up for alone.
    let at = vec![-55.0, -55.0, -55.0, -50.0, -45.0, -40.0, -35.0];
    entry.hearing_left_at.clone_from(&at);
    entry.hearing_right_at = at;
    entry.profile = "One".to_owned();
    entry.preamp_db = -12.0;
    entry.filters = vec!["HSC 2000 12 0.7".to_owned()];
    let thresholds = entry.hearing_thresholds().expect("a whole set");
    put_gains(&mut entry, &gains(&thresholds, &[[0.0; HEARING_BANDS]; 2]));
    let (mut wizard, now) = open_with(with_table(entry.clone()));
    let on = saved(&wizard.act(OcAction::Profile(true), now));
    assert!(!on.hearing_on, "nothing left to raise");
    assert_eq!(wizard.view().hearing_switch, Some(false));
    assert_eq!(wizard.view().message.as_deref(), Some(NOTHING_LEFT));
    let off = saved(&wizard.act(OcAction::Profile(false), now));
    assert!(off.hearing_on);
    assert_eq!(off.hearing_left_db, entry.hearing_left_db);
    // Off by the user's own hand it stays off.
    wizard.act(OcAction::Hearing(HearingAction::On(false)), now);
    wizard.act(OcAction::Profile(true), now);
    let off = saved(&wizard.act(OcAction::Profile(false), now));
    assert!(!off.hearing_on);
}

/// `entry` with a response that lowers the left speaker around 2 kHz and raises it at 6 kHz.
fn with_response(mut entry: OutputCalibration, on: bool) -> OutputCalibration {
    entry.response_on = on;
    entry.response_left = vec!["PK 2000 -5 1".to_owned(), "PK 6000 3 1".to_owned()];
    entry
}

fn in_range(entry: &OutputCalibration) -> bool {
    HearingSpec::new(
        entry.hearing_left_db.clone().try_into().expect("seven"),
        entry.hearing_right_db.clone().try_into().expect("seven"),
    )
    .is_some()
}

/// N14-6: the tones passed through no response, and music does now.
#[test]
fn a_response_switched_on_works_the_gains_out_again_and_off_brings_them_back() {
    let entry = with_response(with_check(), false);
    let (mut wizard, now) = open_with(with_table(entry.clone()));
    let mut switch = |on| {
        let action = MicFileAction::ResponseOn(on);
        saved(&wizard.act(OcAction::MicFile(action), now))
    };
    let on = switch(true);
    assert!(on.hearing_left_db[5] < entry.hearing_left_db[5], "raised");
    assert!(on.hearing_left_db[2] >= entry.hearing_left_db[2]);
    assert!(in_range(&on) && on.hearing_on);
    // Again, and nothing adds up; off, and it is what it was.
    assert!(switch(true) == on);
    assert!(switch(false) == entry);
    assert!(switch(true) == on);
    assert!(switch(false) == entry);
    // The channel check saves its draft whole: it has the same.
    assert_eq!(wizard.draft().hearing_left_db, entry.hearing_left_db);

    // Gone for good, as a measurement that finds nothing leaves it.
    let mut without = on.clone();
    without.response_on = false;
    without.response_left.clear();
    refit_hearing(&on, &mut without);
    assert_eq!(without.hearing_left_db, entry.hearing_left_db);
    // A path that is damaged: the gains stay.
    let mut damaged = entry.clone();
    damaged.hearing_left_path_db = vec![1.0];
    damaged.response_on = true;
    refit_hearing(&entry, &mut damaged);
    assert_eq!(damaged.hearing_left_db, entry.hearing_left_db);
}

/// The check was made through the response: its gains stand while it plays, and only then.
#[test]
fn a_check_made_through_a_response_keeps_what_it_did() {
    for swapped in [false, true] {
        let mut entry = with_response(OutputCalibration::new(DEVICE, ""), true);
        entry.speakers_on = swapped;
        entry.swap_front = swapped;
        let (mut wizard, mut now) = open_with(with_table(entry));
        check(&mut wizard, SLOPING, &mut now);
        let made = saved(&act(&mut wizard, HearingAction::Save, now));
        let at = made.hearing_thresholds().expect("a whole set");
        let spec = gains(&at, &[[0.0; HEARING_BANDS]; 2]);
        assert_eq!(made.hearing_left_db, spec.left_db);
        assert_eq!(made.hearing_right_db, spec.right_db);
        // The swap stands before the response: the left side came out of the right speaker.
        let path = made.hearing_path().expect("whole");
        let (through, past) = (path[usize::from(swapped)], path[usize::from(!swapped)]);
        assert!(through[2] < -4.0 && through[5] > 2.0, "{through:?}");
        assert_eq!(past, [0.0; HEARING_BANDS]);

        let mut switch = |action| saved(&wizard.act(action, now));
        let response = |on| OcAction::MicFile(MicFileAction::ResponseOn(on));
        let off = switch(response(false));
        assert!(off.hearing_left_db != made.hearing_left_db || swapped);
        assert!(off.hearing_right_db != made.hearing_right_db || !swapped);
        assert!(in_range(&off));
        assert!(switch(response(true)) == made);
        if swapped {
            let straight = switch(OcAction::ChannelCheck(false));
            assert!(straight.hearing_right_db != made.hearing_right_db);
            assert!(switch(OcAction::ChannelCheck(true)) == made);
        }
        // Removed, it leaves nothing behind.
        act(&mut wizard, HearingAction::Open, now);
        let gone = saved(&act(&mut wizard, HearingAction::Remove, now));
        assert!(gone.hearing_left_path_db.is_empty() && gone.hearing_right_path_db.is_empty());
    }
}

#[test]
fn a_check_made_without_a_response_says_nothing_of_one() {
    let (mut wizard, mut now) = open_with(context());
    check(&mut wizard, SLOPING, &mut now);
    let made = saved(&act(&mut wizard, HearingAction::Save, now));
    assert!(made.hearing_left_path_db.is_empty() && made.hearing_right_path_db.is_empty());
}

/// The same by the profile page's own buttons.
#[test]
fn a_profile_saved_or_removed_on_its_page_rests_the_check_and_brings_it_back() {
    let mut entry = with_check();
    entry.name = "Headphones".to_owned();
    let at = vec![-55.0, -55.0, -55.0, -50.0, -45.0, -40.0, -35.0];
    entry.hearing_left_at.clone_from(&at);
    entry.hearing_right_at = at;
    let thresholds = entry.hearing_thresholds().expect("a whole set");
    put_gains(&mut entry, &gains(&thresholds, &[[0.0; HEARING_BANDS]; 2]));
    let (mut wizard, now) = open_with(with_table(entry.clone()));
    wizard.act(OcAction::OpenProfile, now);
    let file = b"Preamp: -12 dB\nFilter 1: ON HSC Fc 2000 Hz Gain 12 dB Q 0.7\n";
    let commands = wizard.import(Some("One ParametricEQ.txt"), Some(file));
    let [Command::Preview(Some(heard))] = commands.as_slice() else {
        panic!("{commands:?}");
    };
    assert!(!heard.hearing_on, "nothing left to raise");
    let on = saved(&wizard.act(OcAction::SaveProfile, now));
    assert!(on == *heard, "what was heard is what is saved");
    assert_eq!(wizard.view().message.as_deref(), Some(NOTHING_LEFT));
    wizard.act(OcAction::OpenProfile, now);
    let off = saved(&wizard.act(OcAction::RemoveProfile, now));
    assert!(off.hearing_on && off.hearing_left_db == entry.hearing_left_db);
    assert_eq!(wizard.view().message, None);
}

#[test]
fn a_check_that_rests_is_not_spoken_of_once_everything_is_removed() {
    let mut entry = with_check();
    put_gains(
        &mut entry,
        &gains(&[[-55.0; HEARING_BANDS]; 2], &[[0.0; HEARING_BANDS]; 2]),
    );
    entry.hearing_on = false;
    let (mut wizard, now) = open_with(with_table(entry));
    act(&mut wizard, HearingAction::On(true), now);
    assert_eq!(wizard.view().message.as_deref(), Some(NOTHING_LEFT));
    wizard.act(OcAction::Remove, now);
    assert_eq!(wizard.view().message, None);
}

/// "Louder" on the channel check's pages plays the last sound of theirs again, never a tone.
#[test]
fn a_tone_is_not_played_again_by_the_channel_check() {
    let (mut wizard, mut now) = open_with(context());
    let first = start(&mut wizard, Listener::Headphones, now);
    go_through(&mut wizard, first, &mut now, hears(EVEN));
    act(&mut wizard, HearingAction::Back, now);
    wizard.act(OcAction::Begin, now);
    wizard.act(OcAction::Listen(Listener::Headphones), now);
    assert_eq!(wizard.page(), OcPage::Sides);
    assert!(!wizard.view().can_louder, "nothing was played here");
    assert!(wizard.act(OcAction::Louder, now).is_empty());
    // One of its own is.
    let played = only(&wizard.act(OcAction::Play(0), now));
    ended(&mut wizard, played.generation, now);
    let louder = only(&wizard.act(OcAction::Louder, now));
    assert_eq!(louder.sound, ProbeSound::Channel(0));
}

/// The channel check left halfway still plays what it was trying: the tones must not.
#[test]
fn the_tones_pass_through_what_is_saved_alone() {
    let (mut wizard, now) = open_with(context());
    wizard.act(OcAction::Begin, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    wizard.act(OcAction::Level(0, -6.0), now);
    wizard.act(OcAction::Back, now);
    wizard.act(OcAction::Back, now);
    assert_eq!(wizard.page(), OcPage::Start);
    let commands = act(&mut wizard, HearingAction::Open, now);
    assert!(commands.contains(&Command::Preview(None)), "{commands:?}");
}

#[test]
fn a_saved_check_is_removed_alone_and_the_entry_with_it_when_nothing_else_is_in_it() {
    let mut both = saved_profile();
    copy_check(&with_check(), &mut both);
    let (mut wizard, now) = open_with(with_table(both));
    act(&mut wizard, HearingAction::Open, now);
    assert!(page(&wizard).saved);
    let commands = act(&mut wizard, HearingAction::Remove, now);
    assert_eq!(saved(&commands), saved_profile());
    assert_eq!(wizard.view().hearing_switch, None);

    let (mut wizard, now) = open_with(with_table(with_check()));
    act(&mut wizard, HearingAction::Open, now);
    let commands = act(&mut wizard, HearingAction::Remove, now);
    let gone = Command::Remove(DEVICE.to_owned(), String::new());
    assert!(commands.contains(&gone), "{commands:?}");
    assert_eq!(wizard.view().saved, None);
}

/// The answers and the result are told to nobody but the settings file: nothing of a whole check is
/// logged, and what the window prints of itself says none of it.
#[test]
fn a_whole_check_prints_and_logs_no_threshold_and_no_gain() {
    use std::cell::RefCell;
    thread_local!(static LINES: RefCell<String> = const { RefCell::new(String::new()) });
    struct Kept;
    impl log::Log for Kept {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            LINES.with_borrow_mut(|lines| *lines += &format!("{}\n", record.args()));
        }
        fn flush(&self) {}
    }
    log::set_logger(&Kept).expect("the only logger of these tests");
    log::set_max_level(log::LevelFilter::Trace);
    let (mut wizard, mut now) = open_with(context());
    let mut printed = String::new();
    let commands = check(&mut wizard, SLOPING, &mut now);
    printed += &format!("{commands:?} {wizard:?} {:?}", wizard.view());
    let commands = act(&mut wizard, HearingAction::Save, now);
    let entry = saved(&commands);
    printed += &format!("{commands:?} {wizard:?} {:?}", wizard.view());
    log::set_max_level(log::LevelFilter::Off);
    assert_eq!(LINES.take(), "");
    for number in (entry.hearing_left_at.iter())
        .chain(&entry.hearing_right_at)
        .chain(entry.hearing_left_db.iter().chain(&entry.hearing_right_db))
        .filter(|number| number.abs() > 1.0)
    {
        assert!(!printed.contains(&format!(" {number:?}")), "{number}");
    }
}

#[test]
fn an_answer_to_the_channel_check_does_nothing_here() {
    let (mut wizard, now) = open_with(context());
    let first = start(&mut wizard, Listener::Headphones, now);
    ended(&mut wizard, first.generation, now);
    let before = page(&wizard);
    assert!(wizard.act(OcAction::Answer(Heard::Nothing), now).is_empty());
    assert!(wizard.act(OcAction::Louder, now).is_empty());
    assert!(page(&wizard) == before);
}

/// Somebody who hears worse with the right ear, in headphones wired the wrong way round: what the
/// check plays for the left ear sounds in the right one.
const CROSSED: [Listens; 2] = [[55, 55, 55, 35, 25, 20, 15], EVEN[0]];

/// The sides of a saved check: what plays, what was found, what its tones passed through.
fn sides_of(entry: &OutputCalibration) -> [[Vec<f32>; 3]; 2] {
    [
        [
            entry.hearing_left_db.clone(),
            entry.hearing_left_at.clone(),
            entry.hearing_left_path_db.clone(),
        ],
        [
            entry.hearing_right_db.clone(),
            entry.hearing_right_at.clone(),
            entry.hearing_right_path_db.clone(),
        ],
    ]
}

fn exchanged([left, right]: [[Vec<f32>; 3]; 2]) -> [[Vec<f32>; 3]; 2] {
    [right, left]
}

/// VG-1: the gains go to the ears they were found for, also when the front pair is swapped after
/// the check: in the preview, in what is saved, after another refit by the app, and back again.
#[test]
fn a_swap_after_the_check_takes_the_gains_along_with_the_ears() {
    let (mut wizard, mut now) = open_with(context());
    check(&mut wizard, CROSSED, &mut now);
    let made = saved(&act(&mut wizard, HearingAction::Save, now));
    assert_ne!(made.hearing_left_db, made.hearing_right_db);
    let swapped = exchanged(sides_of(&made));

    let preview = |commands: &[Command]| {
        (commands.iter().rev())
            .find_map(|command| match command {
                Command::Preview(entry) => Some(entry.clone()),
                _ => None,
            })
            .flatten()
            .expect("the draft plays")
    };
    wizard.act(OcAction::Begin, now);
    let commands = wizard.act(OcAction::Listen(Listener::Headphones), now);
    assert_eq!(sides_of(&preview(&commands)), sides_of(&made));
    // On, off and on again: each preview is worked out from what is saved, not from the last one.
    for swap in [true, false, true] {
        let entry = preview(&wizard.act(OcAction::Swap, now));
        assert_eq!(entry.swap_front, swap);
        let expected = if swap {
            swapped.clone()
        } else {
            sides_of(&made)
        };
        assert_eq!(sides_of(&entry), expected, "swapped: {swap}");
    }
    let entry = wizard.output_entry();
    let kept = saved(&wizard.store(entry));
    assert!(kept.swap_front && kept.speakers_on && kept.hearing_on);
    assert_eq!(sides_of(&kept), swapped);
    // The app fits what it is handed to its table once more.
    let mut again = kept.clone();
    refit_hearing(&made, &mut again);
    assert!(again == kept);
    // Read back from the settings and saved once more with nothing changed: the same.
    let read: OutputCalibration =
        toml::from_str(&toml::to_string(&kept).expect("toml")).expect("read back");
    assert_eq!(sides_of(&read), swapped);
    let (mut wizard, now) = open_with(with_table(read));
    let entry = wizard.output_entry();
    assert_eq!(sides_of(&saved(&wizard.store(entry))), swapped);

    // The start page's switch takes the swap off, and puts it on.
    let off = saved(&wizard.act(OcAction::ChannelCheck(false), now));
    assert_eq!(sides_of(&off), sides_of(&made));
    let on = saved(&wizard.act(OcAction::ChannelCheck(true), now));
    assert_eq!(sides_of(&on), swapped);
}

/// VH-2: a side that could not be read goes with its ear in the draft too, and a new check takes
/// the place of what could not be read. No save has a key twice, which nothing could read back.
#[test]
fn a_side_that_was_not_read_never_meets_new_numbers_under_its_key() {
    let read_back = |entry: &OutputCalibration| -> OutputCalibration {
        let text = toml::to_string(entry).expect("toml");
        toml::from_str(&text).unwrap_or_else(|error| panic!("{error}"))
    };
    let mut damaged = with_check();
    damaged.speakers_on = true;
    damaged.swap_front = true;
    damaged.hearing_left_db.clear();
    let odd = toml::Value::String("later".to_owned());
    damaged.extra.insert("hearing_left_db".to_owned(), odd);
    let (mut wizard, now) = open_with(with_table(damaged.clone()));
    let off = saved(&wizard.act(OcAction::ChannelCheck(false), now));
    assert!(read_back(&off).extra.contains_key("hearing_right_db"));
    assert_eq!(off.hearing_left_db, damaged.hearing_right_db);
    let draft = wizard.output_entry();
    let kept = saved(&wizard.store(draft));
    assert!(read_back(&kept) == kept);
    assert!(kept.extra.contains_key("hearing_right_db"), "kept as read");

    let (mut wizard, mut now) = open_with(with_table(damaged));
    check(&mut wizard, SLOPING, &mut now);
    let made = saved(&act(&mut wizard, HearingAction::Save, now));
    assert!(made.extra.is_empty() && made.hearing_spec().is_ok());
    assert!(read_back(&made) == made);
}

/// VG-1, through a full-range response: the gains are worked out again there, from thresholds and a
/// path that went along; and a check made through a swap knows its ears with the swap off.
#[test]
fn a_swap_through_a_response_takes_the_whole_check_along() {
    let mut entry = with_response(OutputCalibration::new(DEVICE, ""), true);
    entry.speakers_on = false;
    entry.swap_front = true;
    let (mut wizard, mut now) = open_with(with_table(entry));
    check(&mut wizard, CROSSED, &mut now);
    let made = saved(&act(&mut wizard, HearingAction::Save, now));
    assert_ne!(made.hearing_left_path_db, made.hearing_right_path_db);
    let on = saved(&wizard.act(OcAction::ChannelCheck(true), now));
    assert_eq!(sides_of(&on), exchanged(sides_of(&made)));
    let mut again = on.clone();
    refit_hearing(&made, &mut again);
    assert!(again == on, "the app's own refit");
    assert!(saved(&wizard.act(OcAction::ChannelCheck(false), now)) == made);
}

/// VG-1: an entry without a check, of 1.2 or of now, has nothing to exchange.
#[test]
fn a_swap_without_a_check_adds_nothing_to_the_entry() {
    let mut entry = OutputCalibration::new(DEVICE, "");
    entry.speakers_on = true;
    entry.swap_front = true;
    let (mut wizard, now) = open_with(with_table(entry.clone()));
    let off = saved(&wizard.act(OcAction::ChannelCheck(false), now));
    entry.speakers_on = false;
    entry.name.clone_from(&off.name);
    assert!(off == entry);
}

/// VG-2: the start page plays what is saved, so that its switches are heard, also after a channel
/// check that was left on its way; the check's draft is heard again once it goes on.
#[test]
fn the_start_page_after_an_abandoned_channel_check_plays_what_is_saved() {
    let last_preview = |commands: &[Command]| {
        (commands.iter().rev()).find_map(|command| match command {
            Command::Preview(entry) => Some(entry.clone()),
            _ => None,
        })
    };
    let (mut wizard, now) = open_with(with_table(with_check()));
    wizard.act(OcAction::Begin, now);
    wizard.act(OcAction::Listen(Listener::Headphones), now);
    let swapped = last_preview(&wizard.act(OcAction::Swap, now)).flatten();
    assert!(swapped.is_some_and(|entry| entry.swap_front));
    let mut commands = wizard.act(OcAction::Back, now);
    assert_ne!(wizard.page(), OcPage::Start);
    assert!(last_preview(&commands).is_none_or(|entry| entry.is_some()));
    commands.extend(wizard.act(OcAction::Back, now));
    assert_eq!(wizard.page(), OcPage::Start);
    commands.extend(act(&mut wizard, HearingAction::On(false), now));
    assert!(last_preview(&commands) == Some(None), "the preview is over");
    assert!(!saved(&commands).hearing_on);

    wizard.act(OcAction::Begin, now);
    let commands = wizard.act(OcAction::Listen(Listener::Headphones), now);
    let draft = last_preview(&commands).flatten().expect("the draft again");
    assert!(draft.swap_front && !draft.hearing_on);
}
