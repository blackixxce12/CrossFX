//! The calibration window's state machine: the rules of hearing it keeps (design §4.1, §4.2),
//! the answers and what they mean (§5.2), and what is saved.

use std::time::{Duration, Instant};

use super::*;
use crossfx_core::calibration::TimingResult;
use crossfx_ui::dialogs::output_calibration::{LET_GO, SWAP_SIDES, USE_CORRECTION};

pub(super) const DEVICE: &str = "{0.0.0.00000000}.{speakers}";

pub(super) fn stereo() -> Layout {
    Layout::new(&[Some(Position::FrontLeft), Some(Position::FrontRight)])
}

pub(super) fn surround() -> Layout {
    Layout::new(&[
        Some(Position::FrontLeft),
        Some(Position::FrontRight),
        Some(Position::FrontCentre),
        Some(Position::Lfe),
        Some(Position::SideLeft),
        Some(Position::SideRight),
    ])
}

pub(super) fn context() -> Context {
    Context {
        name: "Speakers (Realtek)".to_owned(),
        // A headset can call itself speakers: it unlocks nothing.
        form_factor: "Speakers".to_owned(),
        ..Context::default()
    }
}

fn open(layout: Layout) -> (Wizard, Instant) {
    let now = Instant::now();
    (Wizard::open(DEVICE, "", layout, context(), now), now)
}

pub(super) fn requests(commands: &[Command]) -> Vec<ProbeRequest> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Play(request) => Some(request.clone()),
            _ => None,
        })
        .collect()
}

/// Play `channel` and let the lane report it played to its end.
fn play_to_end(wizard: &mut Wizard, channel: usize, now: Instant) -> ProbeRequest {
    let commands = wizard.act(OcAction::Play(channel), now);
    let request = requests(&commands).pop().expect("a test sound");
    ended(wizard, request.generation, now);
    request
}

pub(super) fn ended(wizard: &mut Wizard, generation: u32, now: Instant) {
    wizard.tick(
        ProbeReport {
            generation,
            phase: ProbePhase::Ended,
            slider_limits: false,
        },
        now,
    );
}

fn to_sides(wizard: &mut Wizard, listener: Listener, now: Instant) {
    wizard.act(OcAction::Begin, now);
    assert_eq!(wizard.page(), OcPage::Listening);
    wizard.act(OcAction::Listen(listener), now);
    assert_eq!(wizard.page(), OcPage::Sides);
}

#[test]
fn the_headphones_low_row_holds_until_the_user_says_speakers_whatever_the_device_says() {
    let (mut wizard, now) = open(stereo());
    // The start page plays nothing, and no answer is preselected.
    assert_eq!(
        wizard.view().suggested,
        None,
        "speakers by type suggest nothing"
    );
    to_sides(&mut wizard, Listener::Headphones, now);
    let request = play_to_end(&mut wizard, 0, now);
    assert_eq!(request.listening, Listening::Headphones);
    assert_eq!((request.device.as_str(), request.step), (DEVICE, 0));
    // Built-in speakers, by the user's answer: the speakers' row.
    wizard.act(OcAction::Back, now);
    wizard.act(OcAction::Listen(Listener::BuiltIn), now);
    let request = play_to_end(&mut wizard, 0, now);
    assert_eq!(request.listening, Listening::Speakers);
    // A headset that says what it is is outlined, never chosen.
    let headset = Context {
        form_factor: "Headset".to_owned(),
        ..context()
    };
    let wizard = Wizard::open(DEVICE, "", stereo(), headset, now);
    assert_eq!(wizard.view().suggested, Some(Listener::Headphones));
}

#[test]
fn i_hear_nothing_plays_the_same_channel_a_step_louder_up_to_the_last_step_only() {
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::Headphones, now);
    play_to_end(&mut wizard, 1, now);
    let last = crossfx_dsp::probe::Listening::Headphones.last_step();
    for step in 1..=last {
        let commands = wizard.act(OcAction::Answer(Heard::Nothing), now);
        let request = requests(&commands).pop().expect("played again, louder");
        assert_eq!(request.sound, ProbeSound::Channel(1), "the same channel");
        assert_eq!(request.step, step);
        ended(&mut wizard, request.generation, now);
    }
    // At the last step: nothing louder, the page says the channel seems silent.
    let commands = wizard.act(OcAction::Answer(Heard::Nothing), now);
    assert!(requests(&commands).is_empty());
    assert_eq!(wizard.step(), last);
    assert_eq!(
        wizard.view().message.as_deref(),
        Some(SEEMS_SILENT),
        "English while no table is loaded"
    );
    assert!(!wizard.view().can_louder);
    // A new answer to "What are you listening with?", and a new window, start quietly again.
    wizard.act(OcAction::Back, now);
    wizard.act(OcAction::Listen(Listener::Headphones), now);
    assert_eq!(wizard.step(), 0);
    let (wizard, _) = open(stereo());
    assert_eq!(wizard.step(), 0);
}

#[test]
fn no_answer_and_no_louder_step_before_the_sound_has_started_nor_after_one_not_played() {
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::Headphones, now);
    let commands = wizard.act(OcAction::Play(0), now);
    let first = requests(&commands).pop().expect("a test sound");
    // Still waiting, for a headset to wake: "I hear nothing" and "Louder" are grey and do nothing.
    let view = wizard.view();
    assert!(!view.can_louder && !view.answerable);
    for action in [
        OcAction::Answer(Heard::Nothing),
        OcAction::Louder,
        OcAction::Answer(Heard::Nothing),
        OcAction::Louder,
        OcAction::Answer(Heard::Left),
    ] {
        assert!(requests(&wizard.act(action, now)).is_empty(), "{action:?}");
    }
    assert_eq!(wizard.step(), 0, "the first sound heard is the quietest");
    // It starts: now it can be answered, and "Louder" climbs one step.
    wizard.tick(
        ProbeReport {
            generation: first.generation,
            phase: ProbePhase::Playing,
            slider_limits: false,
        },
        now,
    );
    assert!(wizard.view().can_louder && wizard.view().answerable);
    let louder = requests(&wizard.act(OcAction::Louder, now))
        .pop()
        .expect("one step louder");
    assert_eq!(louder.step, 1);
    // That one could not be played: the step stays, and only Play plays it again.
    wizard.tick(
        ProbeReport {
            generation: louder.generation,
            phase: ProbePhase::Dropped,
            slider_limits: false,
        },
        now,
    );
    assert!(!wizard.view().can_louder && !wizard.view().answerable);
    assert!(requests(&wizard.act(OcAction::Louder, now)).is_empty());
    assert!(requests(&wizard.act(OcAction::Answer(Heard::Nothing), now)).is_empty());
    assert_eq!(wizard.step(), 1);
    let again = requests(&wizard.act(OcAction::Play(0), now))
        .pop()
        .expect("played again");
    assert_eq!(again.step, 1);
}

#[test]
fn the_slider_as_the_limit_greys_louder_and_asks_to_turn_the_volume_up() {
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::Headphones, now);
    let commands = wizard.act(OcAction::Play(0), now);
    let request = requests(&commands).pop().expect("a test sound");
    wizard.tick(
        ProbeReport {
            generation: request.generation,
            phase: ProbePhase::Ended,
            slider_limits: true,
        },
        now,
    );
    assert!(!wizard.view().can_louder);
    let commands = wizard.act(OcAction::Answer(Heard::Nothing), now);
    assert!(
        requests(&commands).is_empty(),
        "louder would change nothing"
    );
    assert_eq!(wizard.view().message.as_deref(), Some(TURN_UP));
    assert!(requests(&wizard.act(OcAction::Louder, now)).is_empty());
}

#[test]
fn headphones_with_a_leveller_behind_crossfx_stay_at_the_first_two_steps() {
    let now = Instant::now();
    let leveller = Context {
        leveller: true,
        ..context()
    };
    let mut wizard = Wizard::open(DEVICE, "", stereo(), leveller, now);
    to_sides(&mut wizard, Listener::Headphones, now);
    play_to_end(&mut wizard, 0, now);
    let request = requests(&wizard.act(OcAction::Louder, now))
        .pop()
        .expect("one step");
    assert_eq!(request.step, 1);
    ended(&mut wizard, request.generation, now);
    assert!(requests(&wizard.act(OcAction::Louder, now)).is_empty());
    assert!(requests(&wizard.act(OcAction::Answer(Heard::Nothing), now)).is_empty());
}

#[test]
fn swapped_sides_are_offered_back_contradictions_are_asked_again_and_one_speaker_is_mono() {
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    play_to_end(&mut wizard, 0, now);
    wizard.act(OcAction::Answer(Heard::Right), now);
    play_to_end(&mut wizard, 1, now);
    wizard.act(OcAction::Answer(Heard::Left), now);
    let view = wizard.view();
    assert!(view.offer_swap);
    assert!(!view.can_next, "swapped is not settled");
    let commands = wizard.act(OcAction::Swap, now);
    assert!(wizard.draft().swap_front);
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::Preview(Some(entry)) if entry.swap_front)),
        "the swap is previewed at once"
    );
    // The sides are heard again, now swapped back.
    play_to_end(&mut wizard, 0, now);
    wizard.act(OcAction::Answer(Heard::Left), now);
    play_to_end(&mut wizard, 1, now);
    wizard.act(OcAction::Answer(Heard::Right), now);
    assert!(wizard.view().can_next);

    // Both on the left: they do not match, and both are asked again.
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    play_to_end(&mut wizard, 0, now);
    wizard.act(OcAction::Answer(Heard::Left), now);
    play_to_end(&mut wizard, 1, now);
    wizard.act(OcAction::Answer(Heard::Left), now);
    assert_eq!(wizard.view().message.as_deref(), Some(DO_NOT_MATCH));
    assert!(!wizard.draft().swap_front);
    assert!(wizard.view().channels.iter().all(|row| row.heard.is_none()));

    // Both in the middle: one speaker; no phase, no middle.
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    play_to_end(&mut wizard, 0, now);
    wizard.act(OcAction::Answer(Heard::Middle), now);
    play_to_end(&mut wizard, 1, now);
    wizard.act(OcAction::Answer(Heard::Middle), now);
    assert!(wizard.view().mono);
    wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Done);
}

fn settled_speakers(seed: u64) -> (Wizard, Instant) {
    let (mut wizard, now) = open(stereo());
    wizard.set_seed(seed);
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    play_to_end(&mut wizard, 0, now);
    wizard.act(OcAction::Answer(Heard::Left), now);
    play_to_end(&mut wizard, 1, now);
    wizard.act(OcAction::Answer(Heard::Right), now);
    wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Phase);
    (wizard, now)
}

fn play_phase(wizard: &mut Wizard, now: Instant) {
    let request = requests(&wizard.act(OcAction::PlayPhase, now))
        .pop()
        .expect("a pair of sounds");
    assert!(matches!(request.sound, ProbeSound::Phase { invert: 1, .. }));
    ended(wizard, request.generation, now);
}

#[test]
fn one_pick_of_the_normal_sound_ends_the_phase_page_without_a_change() {
    let (mut wizard, now) = settled_speakers(7);
    play_phase(&mut wizard, now);
    let normal = if wizard.inverted_first() {
        Pick::Second
    } else {
        Pick::First
    };
    wizard.act(OcAction::Pick(normal), now);
    assert_eq!(wizard.page(), OcPage::Middle);
    assert!(wizard.draft().invert.is_empty());
    // "No difference" the same.
    let (mut wizard, now) = settled_speakers(9);
    play_phase(&mut wizard, now);
    wizard.act(OcAction::Pick(Pick::NoDifference), now);
    assert_eq!(wizard.page(), OcPage::Middle);
    assert!(wizard.draft().invert.is_empty());
}

#[test]
fn five_inverted_picks_of_five_offer_the_correction_which_the_user_must_press() {
    let (mut wizard, now) = settled_speakers(11);
    for _ in 0..PHASE_ROUNDS {
        assert!(!wizard.phase_offered());
        play_phase(&mut wizard, now);
        let inverted = if wizard.inverted_first() {
            Pick::First
        } else {
            Pick::Second
        };
        wizard.act(OcAction::Pick(inverted), now);
        assert_eq!(wizard.page(), OcPage::Phase);
    }
    assert!(wizard.phase_offered());
    assert!(wizard.draft().invert.is_empty(), "offered, not applied");
    // Listening to it does not keep it: leaving the page without pressing puts it back.
    let mut left = wizard.clone();
    let commands = left.act(OcAction::PlayWith, now);
    assert_eq!(left.draft().invert, ["FR"]);
    assert_eq!(
        requests(&commands).pop().map(|r| r.sound),
        Some(ProbeSound::Front)
    );
    left.act(OcAction::Next, now);
    assert_eq!(left.page(), OcPage::Middle);
    assert!(left.draft().invert.is_empty());
    // Pressed: kept, and on to the middle, which balances the pair again.
    wizard.act(OcAction::PlayWith, now);
    wizard.act(OcAction::PlayWithout, now);
    assert!(wizard.draft().invert.is_empty());
    wizard.act(OcAction::UseCorrection, now);
    assert_eq!(wizard.draft().invert, ["FR"]);
    assert_eq!(wizard.page(), OcPage::Middle);
}

#[test]
fn a_guesser_is_led_to_the_correction_in_at_most_one_run_of_thirty_two() {
    let runs = 3_200_u32;
    let mut offered = 0;
    let mut guess = 0x9E37_79B9_7F4A_7C15_u64;
    for run in 0..runs {
        let (mut wizard, now) = settled_speakers(u64::from(run) * 2_654_435_761 + 1);
        loop {
            play_phase(&mut wizard, now);
            guess ^= guess << 13;
            guess ^= guess >> 7;
            guess ^= guess << 17;
            let pick = if guess & 1 == 0 {
                Pick::First
            } else {
                Pick::Second
            };
            wizard.act(OcAction::Pick(pick), now);
            if wizard.page() != OcPage::Phase || wizard.phase_offered() {
                break;
            }
        }
        offered += u32::from(wizard.phase_offered());
    }
    // 1 in 32 is 100 of 3,200; four standard deviations above is about 140.
    assert!(offered <= 140, "{offered} of {runs}");
    assert!(
        offered >= 60,
        "{offered} of {runs}: the page is not guessing-proof by luck"
    );
}

#[test]
fn a_sound_not_started_within_three_seconds_is_given_up_and_said_so() {
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::Headphones, now);
    let request = requests(&wizard.act(OcAction::Play(0), now))
        .pop()
        .expect("asked");
    let waiting = ProbeReport {
        generation: request.generation,
        phase: ProbePhase::Waiting,
        slider_limits: false,
    };
    assert!(
        wizard
            .tick(waiting, now + Duration::from_millis(2_900))
            .is_empty()
    );
    assert!(wizard.is_live());
    let commands = wizard.tick(waiting, now + Duration::from_millis(3_100));
    assert_eq!(commands, [Command::Stop]);
    assert!(!wizard.is_live());
    assert_eq!(wizard.view().message.as_deref(), Some(COULD_NOT_PLAY));
    // A refusal for the device above 100 % says so.
    let request = requests(&wizard.act(OcAction::Play(0), now))
        .pop()
        .expect("asked");
    wizard.refused(request.generation, ProbeRefusal::AboveFull);
    assert_eq!(wizard.view().message.as_deref(), Some(ABOVE_FULL));
    // An effect of an older CrossFX: what to do about it.
    let request = requests(&wizard.act(OcAction::Play(0), now))
        .pop()
        .expect("asked");
    wizard.refused(request.generation, ProbeRefusal::EffectOutdated);
    assert_eq!(wizard.view().message.as_deref(), Some(EFFECT_OUTDATED));
    assert!(!wizard.is_live());
    // Muted: said so.
    let request = requests(&wizard.act(OcAction::Play(0), now))
        .pop()
        .expect("asked");
    wizard.tick(
        ProbeReport {
            generation: request.generation,
            phase: ProbePhase::Muted,
            slider_limits: false,
        },
        now,
    );
    assert_eq!(wizard.view().message.as_deref(), Some(SOUND_MUTED));
}

#[test]
fn escape_stops_a_sound_first_and_closes_with_a_second_and_another_page_stops_it_too() {
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::Headphones, now);
    wizard.act(OcAction::Play(0), now);
    assert_eq!(wizard.act(OcAction::Escape, now), [Command::Stop]);
    let commands = wizard.act(OcAction::Escape, now);
    assert_eq!(commands, [Command::Preview(None), Command::Close]);
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::Headphones, now);
    wizard.act(OcAction::Play(0), now);
    assert!(wizard.act(OcAction::Back, now).contains(&Command::Stop));
    wizard.act(OcAction::Listen(Listener::Headphones), now);
    wizard.act(OcAction::Play(0), now);
    assert_eq!(wizard.interrupt(), [Command::Stop]);
}

#[test]
fn the_middle_cuts_one_side_only_and_the_others_are_cut_in_their_ranges() {
    let (mut wizard, now) = open(surround());
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    for (channel, heard) in [(0, Heard::Left), (1, Heard::Right)] {
        play_to_end(&mut wizard, channel, now);
        wizard.act(OcAction::Answer(heard), now);
    }
    wizard.act(OcAction::Next, now);
    wizard.act(OcAction::Pick(Pick::NoDifference), now);
    // Not answerable before a pair was played: still on the phase page.
    assert_eq!(wizard.page(), OcPage::Phase);
    wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Middle);
    // The knob follows the sound: to the right, the left speaker is lowered, and back.
    wizard.act(OcAction::Centre(2.0), now);
    assert_eq!(wizard.draft().levels_db.get("FL"), Some(&-2.0));
    assert_eq!(wizard.draft().levels_db.get("FR"), None);
    assert_eq!(
        wizard.view().centre_db,
        2.0,
        "the knob stays where it was put"
    );
    wizard.act(OcAction::Centre(-9.0), now);
    assert_eq!(wizard.draft().levels_db.get("FL"), None);
    assert_eq!(wizard.draft().levels_db.get("FR"), Some(&-6.0));
    assert_eq!(wizard.view().centre_db, -6.0);
    assert_eq!(wizard.view().message.as_deref(), Some(LARGE_DIFFERENCE));
    // The subwoofer: cuts only, to −12 dB.
    wizard.act(OcAction::Level(3, 4.0), now);
    assert_eq!(wizard.draft().levels_db.get("LFE"), None);
    wizard.act(OcAction::Level(3, -20.0), now);
    assert_eq!(wizard.draft().levels_db.get("LFE"), Some(&-12.0));
    assert!(
        wizard.draft().speaker_spec().is_ok(),
        "what the middle makes is always within the settings' ranges"
    );
}

#[test]
fn save_keeps_the_entry_and_cancel_puts_back_what_was_there() {
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    for (channel, heard) in [(0, Heard::Right), (1, Heard::Left)] {
        play_to_end(&mut wizard, channel, now);
        wizard.act(OcAction::Answer(heard), now);
    }
    wizard.act(OcAction::Swap, now);
    for (channel, heard) in [(0, Heard::Left), (1, Heard::Right)] {
        play_to_end(&mut wizard, channel, now);
        wizard.act(OcAction::Answer(heard), now);
    }
    wizard.act(OcAction::Next, now);
    wizard.act(OcAction::Next, now);
    wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Done);
    let commands = wizard.act(OcAction::Save, now);
    let saved = commands
        .iter()
        .find_map(|command| match command {
            Command::Save(entry) => Some(entry.clone()),
            _ => None,
        })
        .expect("saved");
    assert!(saved.swap_front && saved.speakers_on);
    assert_eq!(saved.name, "Speakers (Realtek)");
    assert!(commands.ends_with(&[Command::Preview(None), Command::Close]));

    // Cancel: no Save, the preview ends.
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::Headphones, now);
    let commands = wizard.act(OcAction::Close, now);
    assert!(!commands.iter().any(|c| matches!(c, Command::Save(_))));
    assert!(commands.contains(&Command::Preview(None)));
}

#[test]
fn on_windows_a_swap_on_a_card_that_may_share_its_socket_needs_the_tick() {
    let now = Instant::now();
    let shared = Context {
        ask_socket: true,
        ..context()
    };
    let mut wizard = Wizard::open(DEVICE, "", stereo(), shared, now);
    to_sides(&mut wizard, Listener::BuiltIn, now);
    for (channel, heard) in [(0, Heard::Right), (1, Heard::Left)] {
        play_to_end(&mut wizard, channel, now);
        wizard.act(OcAction::Answer(heard), now);
    }
    wizard.act(OcAction::Swap, now);
    for (channel, heard) in [(0, Heard::Left), (1, Heard::Right)] {
        play_to_end(&mut wizard, channel, now);
        wizard.act(OcAction::Answer(heard), now);
    }
    wizard.act(OcAction::Next, now);
    wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Done);
    assert_eq!(wizard.view().socket_tick, Some(false));
    assert!(!wizard.view().can_next);
    assert!(
        !wizard
            .act(OcAction::Save, now)
            .iter()
            .any(|c| matches!(c, Command::Save(_)))
    );
    wizard.act(OcAction::SocketTick(true), now);
    assert!(
        wizard
            .act(OcAction::Save, now)
            .iter()
            .any(|c| matches!(c, Command::Save(_)))
    );
}

#[test]
fn the_last_page_says_what_will_be_saved_in_words_of_its_own_not_the_buttons() {
    let (mut wizard, now) = open(stereo());
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    wizard.draft.swap_front = true;
    wizard.draft.invert = vec!["FR".to_owned()];
    wizard.draft.levels_db.insert("FL".to_owned(), -1.5);
    let summary = wizard.draft_summary().expect("something changes");
    assert_eq!(
        summary,
        "Left and right swapped back; Polarity corrected: Front right; Front left: \u{2212}1.5 dB"
    );
    assert!(!summary.contains(SWAP_SIDES) && !summary.contains(USE_CORRECTION));
}

#[test]
fn channels_without_names_are_not_one_speaker_and_get_no_centre_nor_a_level_of_their_own() {
    let now = Instant::now();
    let unnamed = Layout::new(&[None, None]);
    let mut wizard = Wizard::open(DEVICE, "", unnamed, context(), now);
    let view = wizard.view();
    assert!(!view.mono, "two channels are not one speaker");
    assert!(!view.sides_known);
    assert!(
        view.channels
            .iter()
            .all(|row| !row.adjustable && !row.front)
    );
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    assert_eq!(wizard.view().channels[1].label, "Channel 2");
    // One channel, and a front pair answered "In the middle" twice, are one speaker.
    let mono = Wizard::open(
        DEVICE,
        "",
        Layout::new(&[Some(Position::Mono)]),
        context(),
        now,
    );
    assert!(mono.view().mono);
    let (mut wizard, now) = open(stereo());
    assert!(!wizard.view().mono && wizard.view().sides_known);
    to_sides(&mut wizard, Listener::SeparateSpeakers, now);
    for channel in 0..2 {
        play_to_end(&mut wizard, channel, now);
        wizard.act(OcAction::Answer(Heard::Middle), now);
    }
    assert!(wizard.view().mono);
}

#[test]
fn the_middle_page_says_headphones_may_get_the_levels_where_the_socket_may_share_the_endpoint() {
    let now = Instant::now();
    let shared = Context {
        ask_socket: true,
        ..context()
    };
    assert!(
        Wizard::open(DEVICE, "", stereo(), shared, now)
            .view()
            .socket_shared
    );
    assert!(
        !Wizard::open(DEVICE, "", stereo(), context(), now)
            .view()
            .socket_shared
    );
}

#[test]
fn the_start_page_switches_and_removes_what_is_saved_and_refuses_a_sixty_fifth_device() {
    let now = Instant::now();
    let mut entry = OutputCalibration::new(DEVICE, "");
    entry.speakers_on = true;
    entry.swap_front = true;
    let mut other = OutputCalibration::new("other", "");
    other.name = "Headphones (USB)".to_owned();
    other.speakers_on = true;
    other.swap_front = true;
    let saved = Context {
        table: vec![entry, other],
        ..context()
    };
    let mut wizard = Wizard::open(DEVICE, "", stereo(), saved, now);
    let view = wizard.view();
    assert_eq!(view.channel_check, Some(true));
    assert_eq!(view.others, ["Headphones (USB)"]);
    let commands = wizard.act(OcAction::ChannelCheck(false), now);
    assert!(
        matches!(commands.as_slice(), [Command::Save(entry)] if !entry.speakers_on && entry.swap_front)
    );
    // Both switches off: the entry is still there, said to be switched off, and can be removed.
    let view = wizard.view();
    assert_eq!(view.saved, None);
    assert!(view.saved_off, "not \"Nothing is saved\"");
    assert_eq!(view.channel_check, Some(false));
    let off = {
        let mut entry = OutputCalibration::new(DEVICE, "");
        entry.swap_front = true;
        entry
    };
    assert_eq!(tooltip(&[off], DEVICE, ""), SAVED_OFF);
    assert_eq!(tooltip(&[], DEVICE, ""), NOTHING_SAVED);
    assert_eq!(
        wizard.act(OcAction::RemoveOther(0), now),
        [Command::Remove("other".to_owned(), String::new())]
    );
    let commands = wizard.act(OcAction::Remove, now);
    assert!(commands.contains(&Command::Remove(DEVICE.to_owned(), String::new())));

    // 64 other devices: a new one is not saved.
    let full = Context {
        table: (0..64)
            .map(|index| {
                let mut entry = OutputCalibration::new(&format!("device {index}"), "");
                entry.speakers_on = true;
                entry.swap_front = true;
                entry
            })
            .collect(),
        ..context()
    };
    let mut wizard = Wizard::open(DEVICE, "", stereo(), full, now);
    to_sides(&mut wizard, Listener::Headphones, now);
    for (channel, heard) in [(0, Heard::Left), (1, Heard::Right)] {
        play_to_end(&mut wizard, channel, now);
        wizard.act(OcAction::Answer(heard), now);
    }
    wizard.act(OcAction::Next, now);
    wizard.act(OcAction::Centre(-1.0), now);
    wizard.act(OcAction::Next, now);
    let commands = wizard.act(OcAction::Save, now);
    assert!(!commands.iter().any(|c| matches!(c, Command::Save(_))));
    assert_eq!(wizard.view().message.as_deref(), Some(TOO_MANY));
}

#[test]
fn the_original_sound_mode_offers_no_check_and_says_why() {
    let now = Instant::now();
    let original = Context {
        original_sound: true,
        ..context()
    };
    let mut wizard = Wizard::open(DEVICE, "", stereo(), original, now);
    let view = wizard.view();
    assert!(!view.can_next);
    assert_eq!(view.notes, [ORIGINAL_SOUND]);
    wizard.act(OcAction::Begin, now);
    assert_eq!(wizard.page(), OcPage::Start);
}

#[test]
fn with_the_power_off_or_the_output_elsewhere_no_sound_is_asked_for_and_the_window_says_why() {
    for (silent, why) in [
        (
            Context {
                power_off: true,
                ..mic_context()
            },
            POWER_OFF,
        ),
        (
            Context {
                output_busy: true,
                ..mic_context()
            },
            REFUSAL_OUTPUT_BUSY,
        ),
    ] {
        let (mut wizard, now) = open_with(stereo(), silent.clone());
        let view = wizard.view();
        assert!(!view.can_next);
        assert_eq!(view.notes, [why]);
        wizard.act(OcAction::Begin, now);
        assert_eq!(wizard.page(), OcPage::Start);
        // What is saved can still be edited.
        assert!(view.timing_editable && view.timing_blocked_note.is_none());
        // Back again: the open window goes on.
        wizard.set_context(mic_context());
        assert!(wizard.view().can_next && wizard.view().notes.is_empty());
        wizard.act(OcAction::Begin, now);
        assert_eq!(wizard.page(), OcPage::Listening);

        // The measurement page: refused, with the same reason.
        let (mut wizard, now) = on_measure_page(mic_context());
        wizard.set_context(silent);
        assert_eq!(wizard.view().message.as_deref(), Some(why));
        let commands = wizard.act(OcAction::MeasureStart, now);
        assert!(measure_requests(&commands).is_empty());
    }
}

// ---- the headphone profile (K2) ----------------------------------------------------------------

/// A made-up curve: no measured data is in the repository (design §2).
const MADE_UP: &str = "Preamp: -4.2 dB\n\
    Filter 1: ON LSC Fc 105 Hz Gain 3.5 dB Q 0.70\n\
    Filter 2: ON PK Fc 300 Hz Gain -2.0 dB Q 0.90\n\
    Filter 3: ON PK Fc 3000 Hz Gain 2.5 dB Q 2.00\n\
    Filter 4: ON HSC Fc 9000 Hz Gain -3.0 dB Q 0.70\n";

fn on_profile_page(table: Vec<OutputCalibration>) -> (Wizard, Instant, Vec<Command>) {
    let now = Instant::now();
    let context = Context { table, ..context() };
    let mut wizard = Wizard::open(DEVICE, "", stereo(), context, now);
    let commands = wizard.act(OcAction::OpenProfile, now);
    assert_eq!(wizard.page(), OcPage::Profile);
    (wizard, now, commands)
}

fn previewed(commands: &[Command]) -> Option<&OutputCalibration> {
    commands.iter().find_map(|command| match command {
        Command::Preview(Some(entry)) => Some(entry),
        _ => None,
    })
}

pub(super) fn saved_profile() -> OutputCalibration {
    let mut entry = OutputCalibration::new(DEVICE, "");
    entry.profile = "Made-up One".to_owned();
    entry.profile_on = true;
    entry.preamp_db = -3.0;
    entry.filters = vec!["PK 1000 -2 1".to_owned(), "HSC 8000 -3 0.7".to_owned()];
    entry
}

#[test]
fn the_profile_page_without_a_profile_shows_the_steps_and_plays_nothing() {
    let (mut wizard, now, commands) = on_profile_page(Vec::new());
    assert!(commands.is_empty(), "{commands:?}");
    let view = wizard.view().profile_page.expect("the profile's page");
    assert!(view.curve.is_empty() && !view.saved && !view.changed);
    // autoeq.app opens in the user's browser; CrossFX itself connects to nothing.
    assert_eq!(
        wizard.act(OcAction::OpenAutoEq, now),
        [Command::OpenLink("https://autoeq.app/")]
    );
    // Nothing on this page asks for a test sound, and holding compare with nothing does nothing.
    for action in [
        OcAction::Compare(true),
        OcAction::ChooseFile,
        OcAction::SaveProfile,
        OcAction::Compare(false),
    ] {
        assert!(wizard.act(action, now).is_empty(), "{action:?}");
    }
    assert_eq!(wizard.act(OcAction::Back, now), [Command::Preview(None)]);
    assert_eq!(wizard.page(), OcPage::Start);
}

#[test]
fn a_file_read_plays_at_once_compares_and_is_saved_with_its_name() {
    let (mut wizard, now, _) = on_profile_page(Vec::new());
    let commands = wizard.import(
        Some("Made-up Phones ParametricEQ.txt"),
        Some(MADE_UP.as_bytes()),
    );
    let entry = previewed(&commands).expect("a preview").clone();
    assert!(entry.profile_on && entry.filters.len() == 4);
    assert_eq!(entry.profile, "Made-up Phones");
    assert!(entry.profile_spec().unwrap().is_some());
    let view = wizard.view().profile_page.expect("the profile's page");
    assert_eq!(view.name, "Made-up Phones");
    assert!(view.curve.len() > 100 && view.changed && !view.saved);
    // The profile makes the sound quieter; the page says by how much it gets louder without.
    assert!(
        view.louder_db > 0.5 && view.louder_db < 15.0,
        "{}",
        view.louder_db
    );
    // The curve is the filters' shape: the low shelf lifts the bass, the high shelf lowers the top.
    let (low, high) = (view.curve[0].1, view.curve.last().unwrap().1);
    assert!(low > 2.0 && high < -1.0, "{low} {high}");
    // Hold to compare: the same entry, the profile resting; let go: it plays again.
    assert_eq!(
        wizard.act(OcAction::Compare(true), now),
        [Command::Compared(
            entry.clone(),
            Compare {
                profile: true,
                ..Compare::default()
            }
        )]
    );
    assert!(wizard.view().profile_page.unwrap().comparing);
    assert_eq!(wizard.act(OcAction::Compare(true), now), []);
    assert_eq!(
        wizard.act(OcAction::Compare(false), now),
        [Command::Preview(Some(entry.clone()))]
    );
    let commands = wizard.act(OcAction::SaveProfile, now);
    let mut expected = entry;
    expected.name = "Speakers (Realtek)".to_owned();
    assert_eq!(commands, [Command::Save(expected), Command::Preview(None)]);
    assert_eq!(wizard.page(), OcPage::Start);
    let view = wizard.view();
    assert_eq!(view.profile, Some(true));
    assert!(view.saved.unwrap().contains("Made-up Phones"));
}

#[test]
fn a_file_that_cannot_be_used_is_refused_whole_with_its_sentence_and_changes_nothing() {
    let (mut wizard, _, _) = on_profile_page(Vec::new());
    let good = wizard.import(Some("one.txt"), Some(MADE_UP.as_bytes()));
    assert!(previewed(&good).is_some());
    for (bytes, sentence) in [
        (
            &b"Preamp: -3 dB\nFilter 1: ON PK Fc 100 Hz Gain 2 dB BW Oct 1\n"[..],
            "CrossFX cannot use this file: line 2 is not supported.",
        ),
        (
            &b"GraphicEQ: 20 -1; 40 -2"[..],
            "This is a graphic equalizer file. Choose \"EqualizerAPO ParametricEq\" on the site.",
        ),
        (
            &b"\x89PNG\r\n\x1a\n"[..],
            "CrossFX cannot use this file: line 1 is not supported.",
        ),
        (&b""[..], "This file is not a headphone profile."),
        (
            &b"Preamp: 0 dB\nFilter 1: ON PK Fc 1000 Hz Gain 20 dB Q 1\n"[..],
            "This profile lowers the sound too much.",
        ),
    ] {
        let commands = wizard.import(Some("other.txt"), Some(bytes));
        assert!(commands.is_empty(), "{sentence}: {commands:?}");
        assert_eq!(wizard.view().message.as_deref(), Some(sentence));
        // The profile read before is still the one shown and playing.
        assert_eq!(wizard.view().profile_page.unwrap().name, "one");
    }
    let mut many = String::new();
    for number in 1..=21 {
        many += &format!(
            "Filter {number}: ON PK Fc {} Hz Gain -1 dB Q 1\n",
            100 * number
        );
    }
    assert!(wizard.import(None, Some(many.as_bytes())).is_empty());
    assert_eq!(
        wizard.view().message.as_deref(),
        Some("This profile has more than 20 filters.")
    );
    assert!(wizard.import(Some("gone.txt"), None).is_empty());
    assert_eq!(
        wizard.view().message.as_deref(),
        Some("CrossFX could not read this file.")
    );
    // Pasted text has no file name: the profile has none either.
    let pasted = wizard.import(None, Some(MADE_UP.as_bytes()));
    assert_eq!(previewed(&pasted).unwrap().profile, "");
    assert_eq!(wizard.view().message, None);
}

/// No button that does nothing: the pages still to come have no way to them, and an action for one
/// does nothing either; nor does one for a page whose way is elsewhere.
#[test]
fn the_pages_still_to_come_are_not_offered() {
    use crossfx_ui::dialogs::output_calibration::{MicFileAction, SubwooferAction};
    let (mut wizard, now) = open(stereo());
    let offers = Offers {
        hearing: true,
        catalogue: true,
        subwoofer: true,
        mic_file: true,
        tuning: true,
    };
    assert_eq!(wizard.view().offers, offers);
    for action in [
        OcAction::MicFile(MicFileAction::Open),
        OcAction::Subwoofer(SubwooferAction::Open),
    ] {
        assert!(wizard.act(action, now).is_empty(), "{action:?}");
        assert_eq!(wizard.page(), OcPage::Start);
    }
}

#[test]
fn a_saved_hearing_check_and_response_are_named_switched_and_kept() {
    use crossfx_ui::dialogs::output_calibration::{HearingAction, MicFileAction};
    let mut entry = OutputCalibration::new("card", "");
    entry.hearing_on = true;
    entry.hearing_left_db = vec![0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 3.0];
    entry.response_on = true;
    entry.response_left = vec!["PK 2000 -2.5 1".to_owned()];
    let now = Instant::now();
    let known = Context {
        table: vec![entry.clone()],
        ..context()
    };
    let mut wizard = Wizard::open("card", "", stereo(), known, now);
    let view = wizard.view();
    assert_eq!(
        view.saved.as_deref(),
        Some("Hearing check, Full-range correction")
    );
    assert_eq!(view.hearing_switch, Some(true));
    assert_eq!(view.response_switch, Some(true));
    let off = wizard.act(OcAction::Hearing(HearingAction::On(false)), now);
    entry.hearing_on = false;
    assert_saves(&off, &entry);
    let off = wizard.act(OcAction::MicFile(MicFileAction::ResponseOn(false)), now);
    entry.response_on = false;
    assert_saves(&off, &entry);
    assert!(wizard.view().saved_off);
}

/// Saved and switched on is not yet playing: the window names a part only when the lane plays it
/// (N10-1).
#[test]
fn a_hearing_check_or_response_that_plays_nothing_is_not_named() {
    let shown = |entry: OutputCalibration| {
        let tip = tooltip(std::slice::from_ref(&entry), "card", "");
        let known = Context {
            table: vec![entry],
            ..context()
        };
        let view = Wizard::open("card", "", stereo(), known, Instant::now()).view();
        (view, tip)
    };
    let gains = |gains: &[f32]| OutputCalibration {
        hearing_on: true,
        hearing_left_db: gains.to_vec(),
        ..OutputCalibration::new("card", "")
    };
    let filters = |filters: &[&str]| OutputCalibration {
        response_on: true,
        response_left: filters.iter().map(|&text| text.to_owned()).collect(),
        ..OutputCalibration::new("card", "")
    };
    // Nothing to raise, a gain out of range, a side that is not whole.
    for silent in [
        gains(&[0.0; 7]),
        gains(&[6.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        gains(&[1.0, 2.0, 3.0]),
    ] {
        let (view, tip) = shown(silent);
        assert_eq!(view.saved, None);
        assert!(view.saved_off);
        assert_eq!(tip, SAVED_OFF);
        assert_eq!(view.hearing_switch, Some(true), "the switch stays");
    }
    for silent in [filters(&["PK 1000 0 1"]), filters(&["not a filter"])] {
        let (view, tip) = shown(silent);
        assert_eq!(view.saved, None);
        assert!(view.saved_off);
        assert_eq!(tip, SAVED_OFF);
        assert_eq!(view.response_switch, Some(true), "the switch stays");
    }
    // One that plays is named, beside one that does not.
    let (view, tip) = shown(OutputCalibration {
        response_on: true,
        response_left: vec!["not a filter".to_owned()],
        ..gains(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0])
    });
    assert_eq!(view.saved.as_deref(), Some("Hearing check"));
    assert_eq!(tip, "Hearing check");
    assert!(!view.saved_off);
}

fn assert_saves(commands: &[Command], wanted: &OutputCalibration) {
    let [Command::Save(saved)] = commands else {
        panic!("{commands:?}");
    };
    assert_eq!(saved, wanted);
}

#[test]
fn a_file_reaches_only_the_profiles_page() {
    let (mut wizard, now) = open(stereo());
    assert!(!wizard.takes_profile());
    assert!(
        wizard
            .import(Some("one.txt"), Some(MADE_UP.as_bytes()))
            .is_empty()
    );
    wizard.act(OcAction::OpenProfile, now);
    assert!(wizard.takes_profile());
}

#[test]
fn hold_to_compare_is_let_go_when_the_window_is_hidden_or_the_power_changes() {
    let (mut wizard, now, _) = on_profile_page(Vec::new());
    let entry = previewed(&wizard.import(Some("one.txt"), Some(MADE_UP.as_bytes())))
        .unwrap()
        .clone();
    wizard.act(OcAction::Compare(true), now);
    assert_eq!(wizard.interrupt(), [Command::Preview(Some(entry))]);
    assert!(!wizard.view().profile_page.unwrap().comparing);
    assert_eq!(wizard.interrupt(), []);
    // And when its window has lost the focus.
    wizard.act(OcAction::Compare(true), now);
    let commands = LET_GO.map(|action| wizard.act(action, now)).concat();
    assert!(matches!(commands[..], [Command::Preview(Some(_))]));
    assert!(!wizard.view().profile_page.unwrap().comparing);
    assert!(
        LET_GO
            .iter()
            .all(|&action| wizard.act(action, now).is_empty())
    );
}

#[test]
fn a_saved_profile_is_shown_and_removing_it_keeps_the_speakers_part() {
    // Only a profile: removing it removes the entry.
    let (mut wizard, now, commands) = on_profile_page(vec![saved_profile()]);
    assert!(previewed(&commands).is_some_and(|entry| entry.filters.len() == 2));
    let view = wizard.view().profile_page.unwrap();
    assert!(view.saved && !view.changed && view.name == "Made-up One");
    assert_eq!(
        wizard.act(OcAction::RemoveProfile, now),
        [
            Command::Remove(DEVICE.to_owned(), String::new()),
            Command::Preview(None)
        ]
    );
    assert_eq!(wizard.page(), OcPage::Start);
    assert_eq!(wizard.view().profile, None);
    // A profile beside a channel check: the check stays.
    let mut both = saved_profile();
    both.speakers_on = true;
    both.swap_front = true;
    let (mut wizard, now, _) = on_profile_page(vec![both]);
    let commands = wizard.act(OcAction::RemoveProfile, now);
    assert!(
        matches!(commands.as_slice(), [Command::Save(entry), Command::Preview(None)]
            if entry.swap_front && entry.speakers_on && entry.filters.is_empty()
                && !entry.profile_on && entry.profile.is_empty()),
        "{commands:?}"
    );
}

#[test]
fn a_profile_switched_off_shows_and_plays_on_its_page_and_save_turns_it_on() {
    let mut off = saved_profile();
    off.profile_on = false;
    let (mut wizard, now, commands) = on_profile_page(vec![off]);
    assert!(previewed(&commands).is_some_and(|entry| entry.profile_on));
    assert!(wizard.view().profile_page.unwrap().changed);
    // Cancel: what was saved plays again.
    assert_eq!(wizard.act(OcAction::Back, now), [Command::Preview(None)]);
}

#[test]
fn the_channel_check_keeps_the_profile_saved_or_switched_off_meanwhile() {
    let (mut wizard, now, _) = on_profile_page(Vec::new());
    wizard.import(Some("one.txt"), Some(MADE_UP.as_bytes()));
    wizard.act(OcAction::SaveProfile, now);
    assert_eq!(wizard.draft().filters.len(), 4);
    wizard.act(OcAction::Profile(false), now);
    assert!(!wizard.draft().profile_on);
    wizard.act(OcAction::OpenProfile, now);
    wizard.act(OcAction::Back, now);
    assert!(!wizard.draft().profile_on && wizard.draft().filters.len() == 4);
}

#[test]
fn a_new_profile_is_not_saved_when_the_table_is_full() {
    let table = (0..crossfx_core::calibration::MOST_ENTRIES)
        .map(|index| {
            let mut entry = OutputCalibration::new(&format!("other {index}"), "");
            entry.swap_front = true;
            entry
        })
        .collect();
    let (mut wizard, now, _) = on_profile_page(table);
    wizard.import(Some("one.txt"), Some(MADE_UP.as_bytes()));
    let commands = wizard.act(OcAction::SaveProfile, now);
    assert!(!commands.iter().any(|c| matches!(c, Command::Save(_))));
    assert_eq!(
        wizard.view().message.as_deref(),
        Some("Too many saved devices. Remove one first.")
    );
    assert_eq!(wizard.page(), OcPage::Profile);
}

/// A context with one separate microphone that can be measured (RAW unknown here; the engine
/// would refuse `MicNotRaw' when it cannot open it RAW) and a default.
pub(super) fn mic_context() -> Context {
    Context {
        name: "Speakers (Realtek)".to_owned(),
        form_factor: "Speakers".to_owned(),
        mics: vec![MicOption {
            name: "fifine".to_owned(),
            label: "Microphone (FIFINE)".to_owned(),
            ..MicOption::default()
        }],
        default_mic: Some("fifine".to_owned()),
        ..Context::default()
    }
}

pub(super) fn open_with(layout: Layout, context: Context) -> (Wizard, Instant) {
    let now = Instant::now();
    (Wizard::open(DEVICE, "", layout, context, now), now)
}

/// Put the wizard on the measurement page with the listener answer "Separate speakers", as the
/// start page's button does after asking the listening question.
fn on_measure_page(context: Context) -> (Wizard, Instant) {
    let (mut wizard, now) = open_with(stereo(), context);
    wizard.act(OcAction::OpenMeasure, now);
    // Listener was unanswered: the listening question opens first.
    assert_eq!(wizard.page(), OcPage::Listening);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    assert_eq!(wizard.page(), OcPage::Measure);
    (wizard, now)
}

pub(super) fn measure_requests(commands: &[Command]) -> Vec<MeasureRequest> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Measure(request) => Some(request.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_delay_page_edits_keeps_values_and_saves_with_the_entry() {
    let (mut wizard, now) = open_with(stereo(), context());
    let commands = wizard.act(OcAction::OpenDelays, now);
    assert_eq!(wizard.page(), OcPage::Delays);
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::Preview(Some(_))))
    );
    let view = wizard.view();
    let delays = view.delays_page.expect("delay page view");
    assert_eq!(delays.rows.len(), 2);
    assert_eq!(delays.rows[0].label, "Front left");
    assert_eq!(delays.added_ms, 0.0);
    // Type 1.50 ms on the left: stored, switch on, preview follows, note says 1.50 ms.
    let commands = wizard.act(OcAction::Delay(0, 1.5), now);
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::Preview(Some(_))))
    );
    let draft = wizard.draft();
    assert_eq!(draft.delays_ms.get("FL"), Some(&1.5));
    assert!(draft.timing_on);
    let view = wizard.view();
    assert!((view.delays_page.as_ref().unwrap().added_ms - 1.5).abs() < 1e-6);
    // Out of range and non-finite are refused, keeping the last valid value.
    wizard.act(OcAction::Delay(0, 20.5), now);
    wizard.act(OcAction::Delay(0, -1.0), now);
    wizard.act(OcAction::Delay(0, f32::NAN), now);
    assert_eq!(wizard.draft().delays_ms.get("FL"), Some(&1.5));
    // Reset clears one channel.
    wizard.act(OcAction::ResetDelay(0), now);
    assert!(wizard.draft().delays_ms.is_empty());
    assert!(!wizard.draft().timing_on);
    // Next goes to Done with a preview, Save writes the delays and switches.
    wizard.act(OcAction::Delay(1, 2.0), now);
    let commands = wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Done);
    assert!(commands.iter().any(|command| matches!(command, Command::Preview(Some(entry)) if entry.delays_ms.get("FR") == Some(&2.0))));
    let commands = wizard.act(OcAction::Save, now);
    let saved = commands
        .iter()
        .find_map(|command| match command {
            Command::Save(entry) => Some(entry.clone()),
            _ => None,
        })
        .expect("saved");
    assert_eq!(saved.delays_ms.get("FR"), Some(&2.0));
    assert!(saved.timing_on);
}

#[test]
fn the_saved_switches_keep_their_values_when_switched_off_and_remove_clears_all() {
    let mut entry = OutputCalibration::new(DEVICE, "");
    entry.name = "Speakers (Realtek)".to_owned();
    entry.timing_on = true;
    entry.delays_ms.insert("FR".to_owned(), 1.25);
    entry.room_on = true;
    entry.room_cuts.push("PK 63 -4.5 5.2".to_owned());
    let layout = stereo();
    let context = Context {
        table: vec![entry],
        ..mic_context()
    };
    let (mut wizard, now) = open_with(layout, context);
    let view = wizard.view();
    assert!(view.timing_room && !view.timing_only_headphones);
    assert_eq!(view.delay_switch, Some(true));
    assert_eq!(view.room_switch, Some(true));
    let commands = wizard.act(OcAction::TimingOn(false), now);
    let saved = commands
        .iter()
        .find_map(|command| match command {
            Command::Save(entry) => Some(entry.clone()),
            _ => None,
        })
        .expect("stored");
    assert!(!saved.timing_on);
    assert_eq!(saved.delays_ms.get("FR"), Some(&1.25), "value kept");
    assert!(saved.room_on);
    let commands = wizard.act(OcAction::RoomOn(false), now);
    let saved = commands
        .iter()
        .find_map(|command| match command {
            Command::Save(entry) => Some(entry.clone()),
            _ => None,
        })
        .expect("stored");
    assert!(!saved.room_on);
    assert_eq!(saved.room_cuts, ["PK 63 -4.5 5.2"]);
    // Remove clears the whole entry, delays and cuts included.
    let commands = wizard.act(OcAction::Remove, now);
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::Remove(_, _)))
    );
    assert!(wizard.draft().delays_ms.is_empty() && wizard.draft().room_cuts.is_empty());
}

#[test]
fn headphones_hide_the_timing_block_with_one_line() {
    let (mut wizard, now) = open_with(stereo(), context());
    wizard.act(OcAction::Begin, now);
    wizard.act(OcAction::Listen(Listener::Headphones), now);
    wizard.act(OcAction::Back, now);
    wizard.act(OcAction::Back, now);
    let view = wizard.view();
    assert_eq!(wizard.page(), OcPage::Start);
    assert!(view.timing_only_headphones);
    assert!(!view.timing_room);
    assert!(!view.measure_open);
}

#[test]
fn a_timing_measurement_applies_cuts_and_delays_and_keeps_k1_and_k2() {
    let mut saved = OutputCalibration::new(DEVICE, "");
    saved.name = "Speakers (Realtek)".to_owned();
    saved.speakers_on = true;
    saved.swap_front = true;
    saved.profile = "Example".to_owned();
    saved.profile_on = true;
    saved.filters.push("PK 1000 2 1".to_owned());
    let context = Context {
        table: vec![saved],
        ..mic_context()
    };
    let (mut wizard, now) = on_measure_page(context);
    let view = wizard.view();
    let measure = view.measure_page.unwrap();
    assert_eq!(measure.stage, MeasureStage::Setup);
    assert!(measure.can_measure);
    assert!(
        measure
            .mics
            .iter()
            .any(|mic| mic.selected && mic.label == "Microphone (FIFINE)")
    );
    let commands = wizard.act(OcAction::MeasureStart, now);
    let request = measure_requests(&commands).pop().expect("timing request");
    assert_eq!(request.mic, "fifine");
    assert_eq!(request.listening, Listening::Speakers);
    assert_eq!(
        request.kind,
        MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None]
        }
    );
    assert_eq!(request.step, 0);
    assert!(wizard.is_live());
    let generation = request.generation;
    let outcome = Ok(MeasureOutcome::Timing(TimingResult {
        readings: vec![
            TimingReading {
                position: Position::FrontLeft,
                level_db: 0.0,
                delay_ms: 0.0,
                snr_db: 36.0,
            },
            TimingReading {
                position: Position::FrontRight,
                level_db: -3.0,
                delay_ms: 1.2,
                snr_db: 36.0,
            },
        ],
        snr_db: 36.0,
        marker_db: -10.0,
    }));
    let commands = wizard.measured(generation, outcome);
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::Preview(Some(_))))
    );
    let draft = wizard.draft().clone();
    assert_eq!(
        draft.levels_db.get("FL"),
        Some(&-3.0),
        "quietest is the reference"
    );
    // FR arrives later (farthest), so it needs no delay; the earlier FL is delayed to meet it.
    assert_eq!(draft.delays_ms.get("FL"), Some(&1.2));
    assert!(
        !draft.delays_ms.contains_key("FR"),
        "the latest arrival needs no delay"
    );
    assert!(draft.timing_on);
    assert_eq!(draft.filters, ["PK 1000 2 1"], "K2 profile preserved");
    assert!(draft.swap_front, "K1 check preserved");
    let view = wizard.view();
    let measure = view.measure_page.unwrap();
    assert_eq!(measure.stage, MeasureStage::Timing);
    assert!(measure.timing_can_next);
    assert_eq!(measure.timing_rows.len(), 2);
    assert_eq!(measure.timing_rows[0].level, "0 dB");
    assert_eq!(measure.timing_rows[1].level, "\u{2212}3 dB");
    // Next opens the room bass stage.
    wizard.act(OcAction::Next, now);
    let measure = wizard.view().measure_page.unwrap();
    assert_eq!(measure.stage, MeasureStage::Bass);
    assert_eq!(measure.places.len(), 5);
    assert!(!measure.bass_can_next);
}

#[test]
fn five_bass_places_make_room_cuts_and_save_them() {
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let generation = measure_requests(&commands)[0].generation;
    wizard.measured(
        generation,
        Ok(MeasureOutcome::Timing(TimingResult {
            readings: vec![
                TimingReading {
                    position: Position::FrontLeft,
                    level_db: 0.0,
                    delay_ms: 0.0,
                    snr_db: 40.0,
                },
                TimingReading {
                    position: Position::FrontRight,
                    level_db: 0.0,
                    delay_ms: 0.0,
                    snr_db: 40.0,
                },
            ],
            snr_db: 40.0,
            marker_db: -12.0,
        })),
    );
    wizard.act(OcAction::Next, now);
    let grid = crossfx_dsp::measure::bass_grid();
    let bump = BassPosition {
        response_db: grid
            .iter()
            .map(|&f| {
                let x = (f / 60.0).log2() / 0.10;
                (9.0 * (-0.5 * x * x).exp()) as f32
            })
            .collect(),
        snr_db: 40.0,
        marker_db: 0.0,
    };
    for place in 0..5 {
        let commands = wizard.act(OcAction::MeasurePlace(place), now);
        let request = measure_requests(&commands).pop().expect("bass request");
        assert_eq!(request.kind, MeasureKind::Bass);
        assert_eq!(request.listening, Listening::Speakers);
        assert_eq!(request.step, 0);
        let _ = wizard.measured(request.generation, Ok(MeasureOutcome::Bass(bump.clone())));
    }
    let view = wizard.view();
    let measure = view.measure_page.unwrap();
    assert!(measure.bass_done && measure.bass_can_next);
    assert!(!measure.bass_cuts.is_empty() && measure.bass_cuts.len() <= 6);
    assert!(
        measure
            .bass_notes
            .iter()
            .any(|note| note.contains("Only peaks"))
    );
    assert!(
        !measure.curve_before.is_empty() && measure.curve_before.len() == measure.curve_after.len()
    );
    let draft = wizard.draft().clone();
    assert!(draft.room_on && !draft.room_cuts.is_empty());
    assert!(
        draft
            .room_cuts
            .iter()
            .all(|text| RoomCut::parse(text).is_some())
    );
    let commands = wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Done);
    assert!(commands.iter().any(|command| matches!(command, Command::Preview(Some(entry)) if entry.room_on && entry.room_cuts.len() == draft.room_cuts.len())));
    let saved = wizard
        .act(OcAction::Save, now)
        .into_iter()
        .find_map(|command| match command {
            Command::Save(entry) => Some(entry),
            _ => None,
        })
        .expect("saved");
    assert_eq!(saved.room_cuts, draft.room_cuts);
    assert!(saved.room_on);
}

#[test]
fn surround_timing_runs_the_front_pair_then_the_others_and_skips_lfe() {
    let (mut wizard, now) = open_with(surround(), mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    let commands = wizard.act(OcAction::MeasureStart, now);
    let first = measure_requests(&commands)[0].clone();
    assert_eq!(
        first.kind,
        MeasureKind::Timing {
            channels: [
                Some(Position::FrontLeft),
                Some(Position::FrontRight),
                Some(Position::FrontCentre)
            ]
        }
    );
    let one = |position: Position| TimingReading {
        position,
        level_db: 0.0,
        delay_ms: 0.0,
        snr_db: 40.0,
    };
    let commands = wizard.measured(
        first.generation,
        Ok(MeasureOutcome::Timing(TimingResult {
            readings: vec![
                one(Position::FrontLeft),
                one(Position::FrontRight),
                one(Position::FrontCentre),
            ],
            snr_db: 40.0,
            marker_db: -12.0,
        })),
    );
    let second = measure_requests(&commands).pop().expect("second group");
    // The reference channel (Front left) is repeated in every group for a common timeline.
    assert_eq!(
        second.kind,
        MeasureKind::Timing {
            channels: [
                Some(Position::FrontLeft),
                Some(Position::SideLeft),
                Some(Position::SideRight),
            ]
        },
        "LFE is not measured and the remaining positions follow with the reference"
    );
    wizard.measured(
        second.generation,
        Ok(MeasureOutcome::Timing(TimingResult {
            readings: vec![
                one(Position::FrontLeft),
                one(Position::SideLeft),
                one(Position::SideRight),
            ],
            snr_db: 40.0,
            marker_db: -12.0,
        })),
    );
    let rows = wizard.view().measure_page.unwrap().timing_rows;
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|row| row.label != "Subwoofer"));
}

#[test]
fn measurement_refusals_are_honest_and_stop_hide_and_escape_end_the_burst() {
    // Muted output: refused before sending anything.
    let (mut wizard, now) = on_measure_page(Context {
        muted: true,
        ..mic_context()
    });
    let view = wizard.view();
    assert!(
        view.message
            .as_deref()
            .is_some_and(|text| text.contains("muted"))
    );
    assert!(!view.measure_page.unwrap().can_measure);
    let commands = wizard.act(OcAction::MeasureStart, now);
    assert!(measure_requests(&commands).is_empty());
    let _ = (wizard, now);

    // An outdated effect (and the start page note): the action is gated honestly and never opens the
    // measurement page.
    let (mut wizard, now) = open_with(
        stereo(),
        Context {
            effect_outdated: true,
            ..mic_context()
        },
    );
    assert!(
        wizard
            .view()
            .notes
            .iter()
            .any(|note| note.contains("older CrossFX effect"))
    );
    assert!(!wizard.view().measure_open);
    let commands = wizard.act(OcAction::OpenMeasure, now);
    assert!(commands.is_empty());
    assert_eq!(wizard.page(), OcPage::Start);
    wizard.act(OcAction::OpenDelays, now);
    assert_eq!(wizard.page(), OcPage::Start);
    assert_eq!(wizard.act(OcAction::Next, now), Vec::new());
    assert_eq!(wizard.act(OcAction::Save, now), Vec::new());

    // Bluetooth microphone.
    let (wizard, _now) = on_measure_page(Context {
        mics: vec![MicOption {
            name: "bt".to_owned(),
            label: "Headset (Bluetooth)".to_owned(),
            bluetooth: true,
            ..MicOption::default()
        }],
        default_mic: Some("bt".to_owned()),
        ..Context::default()
    });
    let view = wizard.view();
    assert!(
        view.message
            .as_deref()
            .is_some_and(|text| text.contains("Bluetooth"))
    );
    assert!(!view.measure_page.unwrap().can_measure);

    // A measurement in flight: Stop ends it with StopMeasure, no outcome; Escape too.
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let request = measure_requests(&commands)[0].clone();
    let commands = wizard.act(OcAction::Stop, now);
    assert!(commands.iter().any(
        |command| matches!(command, Command::StopMeasure { generation } if *generation == request.generation)
    ));
    assert!(!wizard.is_live());
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("interrupted"))
    );
    // Interrupt (window hidden, power/mute/mode change) also sends StopMeasure.
    let commands = wizard.act(OcAction::MeasureAgain, now);
    let request = measure_requests(&commands)[0].clone();
    let commands = wizard.interrupt();
    assert!(commands.iter().any(
        |command| matches!(command, Command::StopMeasure { generation } if *generation == request.generation)
    ));
    // Engine refusal is shown and stops waiting.
    let commands = wizard.act(OcAction::MeasureAgain, now);
    let request = measure_requests(&commands)[0].clone();
    wizard.measure_refused(request.generation, MeasureRefusal::MicNotRaw);
    assert!(!wizard.is_live());
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("RAW"))
    );
    // Escape with nothing live closes the window.
    let commands = wizard.act(OcAction::Escape, now);
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::Close))
    );
}

#[test]
fn louder_raises_the_step_and_retries_with_the_new_cap() {
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let first = measure_requests(&commands)[0].clone();
    assert_eq!(first.step, 0);
    wizard.measured(
        first.generation,
        Ok(MeasureOutcome::Timing(TimingResult {
            readings: vec![
                TimingReading {
                    position: Position::FrontLeft,
                    level_db: 0.0,
                    delay_ms: 0.0,
                    snr_db: 25.0,
                },
                TimingReading {
                    position: Position::FrontRight,
                    level_db: 0.0,
                    delay_ms: 0.0,
                    snr_db: 25.0,
                },
            ],
            snr_db: 25.0,
            marker_db: -10.0,
        })),
    );
    let view = wizard.view();
    assert!(view.measure_page.as_ref().unwrap().can_louder);
    let commands = wizard.act(OcAction::Louder, now);
    let second = measure_requests(&commands).pop().expect("retry request");
    assert_eq!(second.step, 1);
    assert_eq!(second.kind, first.kind);
    assert_eq!(wizard.step(), 1);
}

// ---- round 2 findings: deadlines, SNR gates, baseline rollback, repeat, gating ---------------

fn surrounding_7_1() -> Layout {
    Layout::new(&[
        Some(Position::FrontLeft),
        Some(Position::FrontRight),
        Some(Position::FrontCentre),
        Some(Position::Lfe),
        Some(Position::SideLeft),
        Some(Position::SideRight),
        Some(Position::RearLeft),
        Some(Position::RearRight),
    ])
}

fn reading(position: Position, level_db: f32, delay_ms: f32, snr_db: f32) -> TimingReading {
    TimingReading {
        position,
        level_db,
        delay_ms,
        snr_db,
    }
}

fn timing_result(readings: Vec<TimingReading>, snr_db: f32) -> MeasureOutcome {
    MeasureOutcome::Timing(TimingResult {
        readings,
        snr_db,
        marker_db: -12.0,
    })
}

#[test]
fn timing_groups_anchor_every_group_on_one_reference_including_seven_point_one_and_singletons() {
    let (mut wizard, now) = open_with(surrounding_7_1(), mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    let one = |position: Position| reading(position, 0.0, 0.0, 40.0);
    let mut commands = wizard.act(OcAction::MeasureStart, now);
    let expected = [
        MeasureKind::Timing {
            channels: [
                Some(Position::FrontLeft),
                Some(Position::FrontRight),
                Some(Position::FrontCentre),
            ],
        },
        MeasureKind::Timing {
            channels: [
                Some(Position::FrontLeft),
                Some(Position::SideLeft),
                Some(Position::SideRight),
            ],
        },
        MeasureKind::Timing {
            channels: [
                Some(Position::FrontLeft),
                Some(Position::RearLeft),
                Some(Position::RearRight),
            ],
        },
    ];
    let mut seen = Vec::new();
    for (index, expected_kind) in expected.iter().enumerate() {
        let request = measure_requests(&commands).pop().expect("group request");
        assert_eq!(&request.kind, expected_kind, "group {index}");
        seen.push(request.kind);
        let positions = request.kind.positions();
        commands = wizard.measured(
            request.generation,
            Ok(timing_result(
                positions.into_iter().map(one).collect(),
                40.0,
            )),
        );
    }
    assert_eq!(seen.len(), 3);
    assert!(measure_requests(&commands).is_empty(), "all groups sent");
    let rows = wizard.view().measure_page.unwrap().timing_rows;
    assert_eq!(rows.len(), 7, "seven measured positions, LFE skipped");
    assert!(rows.iter().all(|row| row.label != "Subwoofer"));

    // A lone front-left layout is a singleton group with a fixed reference; its level/delay
    // needs no trim.
    let single = Layout::new(&[Some(Position::FrontLeft)]);
    let (mut wizard, now) = open_with(single, mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    let commands = wizard.act(OcAction::MeasureStart, now);
    let request = measure_requests(&commands).pop().expect("singleton group");
    assert_eq!(
        request.kind,
        MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), None, None]
        }
    );
    let _ = wizard.measured(
        request.generation,
        Ok(timing_result(vec![one(Position::FrontLeft)], 40.0)),
    );
    let view = wizard.view();
    assert!(view.measure_page.unwrap().timing_can_next);
    assert!(wizard.draft().levels_db.is_empty() && wizard.draft().delays_ms.is_empty());
}

#[test]
fn timing_retries_louder_again_and_back_replace_trims_and_zero_trim_removes_old() {
    let (mut wizard, now) = on_measure_page(mic_context());
    let first = measure_requests(&wizard.act(OcAction::MeasureStart, now))[0].clone();
    wizard.measured(
        first.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 25.0),
                reading(Position::FrontRight, -3.0, 1.2, 25.0),
            ],
            25.0,
        )),
    );
    assert_eq!(wizard.draft().levels_db.get("FL"), Some(&-3.0));
    assert_eq!(wizard.draft().delays_ms.get("FL"), Some(&1.2));
    assert!(!wizard.draft().delays_ms.contains_key("FR"));
    assert!(wizard.view().measure_page.unwrap().can_louder);

    // Louder restores the pre-measurement baseline before retrying; no second copy accumulates.
    let commands = wizard.act(OcAction::Louder, now);
    assert!(
        wizard.draft().levels_db.is_empty(),
        "baseline restored on Louder"
    );
    assert!(wizard.draft().delays_ms.is_empty() && !wizard.draft().timing_on);
    let louder = measure_requests(&commands).pop().expect("retry");
    assert_eq!(louder.step, 1);
    wizard.measured(
        louder.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, 0.0, 0.0, 40.0),
            ],
            40.0,
        )),
    );
    // Both readings are now equal: zero trims remove the old trims, timing_on goes off.
    assert!(
        wizard.draft().levels_db.is_empty(),
        "zero level trim removes old"
    );
    assert!(
        wizard.draft().delays_ms.is_empty(),
        "zero delay trim removes old"
    );
    assert!(!wizard.draft().timing_on);
    assert!(
        !wizard.view().measure_page.as_ref().unwrap().can_louder,
        "SNR 40 dB needs no Louder"
    );

    // MeasureAgain after successes starts clean again and replaces (not adds) the next trims.
    let commands = wizard.act(OcAction::MeasureAgain, now);
    let again = measure_requests(&commands).pop().expect("again");
    assert_eq!(again.step, 0);
    wizard.measured(
        again.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, -2.0, 0.4, 40.0),
            ],
            40.0,
        )),
    );
    assert_eq!(wizard.draft().levels_db.get("FL"), Some(&-2.0));
    assert_eq!(wizard.draft().delays_ms.get("FL"), Some(&0.4));

    // Partial success in a multi-group layout then failure rolls the partial draft back.
    let (mut wizard, now) = open_with(surround(), mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    let commands = wizard.act(OcAction::MeasureStart, now);
    let first_group = measure_requests(&commands).pop().expect("first group");
    let one = |position: Position| reading(position, -1.0, 0.5, 40.0);
    let commands = wizard.measured(
        first_group.generation,
        Ok(timing_result(
            first_group.kind.positions().into_iter().map(one).collect(),
            40.0,
        )),
    );
    assert!(
        wizard.draft().levels_db.is_empty() && wizard.draft().delays_ms.is_empty(),
        "first group applied only at end"
    );
    let second = measure_requests(&commands).pop().expect("second group");
    let _ = wizard.measured(
        second.generation,
        Err(MeasureFault::TooNoisy { snr_db: 12.0 }),
    );
    assert!(
        wizard.draft().levels_db.is_empty() && wizard.draft().delays_ms.is_empty(),
        "failed attempt restored baseline"
    );
    assert!(!wizard.is_live());
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("noisy"))
    );
    let _ = now;
    let _ = first_group;
}

#[test]
fn a_new_timing_measurement_replaces_the_levels_saved_before_it() {
    // The probe goes past the calibration, so the speakers read the same with the old cut saved.
    for (right, expected) in [(-3.0, Some(-3.0)), (0.0, None)] {
        let mut saved = OutputCalibration::new(DEVICE, "");
        saved.speakers_on = true;
        saved.levels_db.insert("FL".to_owned(), -3.0);
        saved.levels_db.insert("LFE".to_owned(), -4.0);
        let context = Context {
            table: vec![saved],
            ..mic_context()
        };
        let (mut wizard, now) = on_measure_page(context);
        let request = measure_requests(&wizard.act(OcAction::MeasureStart, now))[0].clone();
        wizard.measured(
            request.generation,
            Ok(timing_result(
                vec![
                    reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                    reading(Position::FrontRight, right, 0.0, 40.0),
                ],
                40.0,
            )),
        );
        let levels = &wizard.draft().levels_db;
        assert_eq!(levels.get("FL").copied(), expected);
        assert!(!levels.contains_key("FR"));
        assert_eq!(levels.get("LFE"), Some(&-4.0), "not measured, not touched");

        // Another try and a failure give back what was saved.
        let again = measure_requests(&wizard.act(OcAction::MeasureAgain, now))[0].clone();
        wizard.measured(
            again.generation,
            Err(MeasureFault::TooNoisy { snr_db: 12.0 }),
        );
        assert_eq!(wizard.draft().levels_db.get("FL"), Some(&-3.0));
    }
}

#[test]
fn timing_group_marker_level_mismatch_and_bass_conflict_refuse_only_that_step() {
    // Timing groups compare the repeated reference marker level across captures.
    let (mut wizard, now) = open_with(surround(), mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    let commands = wizard.act(OcAction::MeasureStart, now);
    let first = measure_requests(&commands).pop().expect("first group");
    let one = |position: Position| reading(position, 0.0, 0.0, 40.0);
    let commands = wizard.measured(
        first.generation,
        Ok(MeasureOutcome::Timing(TimingResult {
            readings: first.kind.positions().into_iter().map(one).collect(),
            snr_db: 40.0,
            marker_db: -10.0,
        })),
    );
    let second = measure_requests(&commands).pop().expect("second group");
    wizard.measured(
        second.generation,
        Ok(MeasureOutcome::Timing(TimingResult {
            readings: second.kind.positions().into_iter().map(one).collect(),
            snr_db: 40.0,
            marker_db: -10.8, // 0.8 dB > 0.5 dB: the gain moved between captures
        })),
    );
    assert_eq!(wizard.view().measure_page.unwrap().timing_note, None);
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("microphone volume changed")),
        "{:?}",
        wizard.view().message
    );
    assert!(wizard.draft().levels_db.is_empty() && wizard.draft().delays_ms.is_empty());

    // Bass positions: a conflicting marker level refuses that one place (for Repeat) while the
    // other accepted places and their cuts stay usable.
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let timing = measure_requests(&commands)[0].clone();
    wizard.measured(
        timing.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, 0.0, 0.0, 40.0),
            ],
            40.0,
        )),
    );
    wizard.act(OcAction::Next, now);
    let grid = crossfx_dsp::measure::bass_grid();
    let bump = |fc: f64| BassPosition {
        response_db: grid
            .iter()
            .map(|&f| {
                let x = (f / fc).log2() / 0.10;
                (9.0 * (-0.5 * x * x).exp()) as f32
            })
            .collect(),
        snr_db: 40.0,
        marker_db: 0.0,
    };
    for place in 0..3 {
        let commands = wizard.act(OcAction::MeasurePlace(place), now);
        let request = measure_requests(&commands).pop().expect("bass");
        wizard.measured(request.generation, Ok(MeasureOutcome::Bass(bump(60.0))));
    }
    let commands = wizard.act(OcAction::MeasurePlace(3), now);
    let request = measure_requests(&commands).pop().expect("bass place 4");
    let mut gross = bump(60.0);
    gross.marker_db = 9.0; // > 6 dB from the others: gain moved / bad placement
    let _ = wizard.measured(request.generation, Ok(MeasureOutcome::Bass(gross)));
    let measure = wizard.view().measure_page.unwrap();
    assert!(
        !measure.places[3].done && measure.places[2].done,
        "only the conflicting place is refused: {:?}",
        measure.places
    );
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("microphone volume changed"))
    );
    // Repeat place 4 with a consistent marker, then place 5: all five accepted and cuts made.
    let commands = wizard.act(OcAction::MeasurePlace(3), now);
    let request = measure_requests(&commands).pop().expect("repeat place 4");
    wizard.measured(request.generation, Ok(MeasureOutcome::Bass(bump(60.0))));
    let commands = wizard.act(OcAction::MeasurePlace(4), now);
    let request = measure_requests(&commands).pop().expect("place 5");
    wizard.measured(request.generation, Ok(MeasureOutcome::Bass(bump(60.0))));
    let measure = wizard.view().measure_page.unwrap();
    assert!(measure.places.iter().all(|place| place.done));
    assert!(!measure.bass_cuts.is_empty());
    assert!(measure.bass_done);
}

#[test]
fn louder_is_offered_only_below_thirty_db_and_when_the_volume_does_not_limit_it() {
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let first = measure_requests(&commands)[0].clone();
    // SNR 30 dB is not noisy enough for Louder.
    wizard.measured(
        first.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 30.0),
                reading(Position::FrontRight, 0.0, 0.0, 33.0),
            ],
            30.0,
        )),
    );
    let view = wizard.view();
    let measure = view.measure_page.unwrap();
    assert!(!measure.can_louder);
    assert_eq!(measure.timing_rows[0].quality, "SNR 30 dB");
    assert_eq!(measure.timing_rows[1].quality, "SNR 33 dB");
    assert!(measure_requests(&wizard.act(OcAction::Louder, now)).is_empty());

    // A fresh attempt with SNR 25 dB and the lane's slider limiting this generation: no Louder.
    let commands = wizard.act(OcAction::MeasureAgain, now);
    let second = measure_requests(&commands)[0].clone();
    let _ = wizard.tick(
        ProbeReport {
            generation: second.generation,
            phase: ProbePhase::Playing,
            slider_limits: true,
        },
        now,
    );
    wizard.measured(
        second.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 25.0),
                reading(Position::FrontRight, 0.0, 0.0, 25.0),
            ],
            25.0,
        )),
    );
    assert!(!wizard.view().measure_page.unwrap().can_louder);
    assert!(measure_requests(&wizard.act(OcAction::Louder, now)).is_empty());

    // A new generation's report clears the old generation's volume limit.
    let commands = wizard.act(OcAction::MeasureAgain, now);
    let third = measure_requests(&commands)[0].clone();
    let _ = wizard.tick(
        ProbeReport {
            generation: third.generation,
            phase: ProbePhase::Playing,
            slider_limits: false,
        },
        now,
    );
    wizard.measured(
        third.generation,
        Err(MeasureFault::TooNoisy { snr_db: 18.0 }),
    );
    assert!(wizard.view().measure_page.unwrap().can_louder);
    let commands = wizard.act(OcAction::Louder, now);
    assert_eq!(measure_requests(&commands).pop().unwrap().step, 1);

    // Bass: TooNoisy offers Louder; an accepted place below 30 dB keeps it; a mute refusal
    // blocks both the view and the action.
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let timing = measure_requests(&commands)[0].clone();
    wizard.measured(
        timing.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, 0.0, 0.0, 40.0),
            ],
            40.0,
        )),
    );
    wizard.act(OcAction::Next, now);
    let commands = wizard.act(OcAction::MeasurePlace(0), now);
    let place = measure_requests(&commands).pop().expect("bass place");
    wizard.measured(
        place.generation,
        Err(MeasureFault::TooNoisy { snr_db: 17.0 }),
    );
    assert!(wizard.view().measure_page.unwrap().can_louder);
    let commands = wizard.act(OcAction::Louder, now);
    let retry = measure_requests(&commands).pop().expect("bass louder");
    assert_eq!(retry.kind, MeasureKind::Bass);
    assert_eq!(retry.step, 1);
    let mut noisy_but_ok = BassPosition {
        response_db: vec![0.0; crossfx_dsp::measure::bass_grid().len()],
        snr_db: 25.0,
        marker_db: 0.0,
    };
    wizard.measured(
        retry.generation,
        Ok(MeasureOutcome::Bass(noisy_but_ok.clone())),
    );
    assert!(wizard.view().measure_page.unwrap().can_louder);
    noisy_but_ok.snr_db = 40.0;
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let timing = measure_requests(&commands)[0].clone();
    wizard.measured(
        timing.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, 0.0, 0.0, 40.0),
            ],
            40.0,
        )),
    );
    wizard.act(OcAction::Next, now);
    let commands = wizard.act(OcAction::MeasurePlace(0), now);
    let place = measure_requests(&commands).pop().expect("bass");
    wizard.measured(place.generation, Ok(MeasureOutcome::Bass(noisy_but_ok)));
    assert!(!wizard.view().measure_page.unwrap().can_louder);
    // Muted context while on Bass: Louder is refused before sending.
    wizard.set_context(Context {
        muted: true,
        ..mic_context()
    });
    assert!(!wizard.view().measure_page.unwrap().can_louder);
    assert!(measure_requests(&wizard.act(OcAction::Louder, now)).is_empty());
}

#[test]
fn leaving_the_listening_question_or_starting_again_drops_the_pending_measure() {
    // "Measure with a microphone…" asks the listening question first; Back leaves it without a
    // choice, and the next Start must ask it again rather than jump into the measurement page.
    let (mut wizard, now) = open_with(stereo(), mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    assert_eq!(wizard.page(), OcPage::Listening);
    wizard.act(OcAction::Back, now);
    assert_eq!(wizard.page(), OcPage::Start);
    wizard.act(OcAction::Begin, now);
    assert_eq!(wizard.page(), OcPage::Listening);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    assert_eq!(wizard.page(), OcPage::Sides, "a normal Start, not Measure");

    // The same through Next from the start page.
    let (mut wizard, now) = open_with(stereo(), mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Back, now);
    wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Listening);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    assert_eq!(wizard.page(), OcPage::Sides);

    // Asked directly, Separate speakers still opens the measurement page.
    let (mut wizard, now) = open_with(stereo(), mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::SeparateSpeakers), now);
    assert_eq!(wizard.page(), OcPage::Measure);
}

#[test]
fn a_hung_measurement_is_given_up_at_the_ui_deadline_and_escape_still_stops_it() {
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let request = measure_requests(&commands)[0].clone();
    assert!(wizard.is_live());
    let commands = wizard.tick(
        ProbeReport {
            generation: request.generation,
            phase: ProbePhase::Waiting,
            slider_limits: false,
        },
        now + MEASURE_PENDING_LIMIT + Duration::from_millis(1),
    );
    assert!(commands.iter().any(|command| matches!(
        command,
        Command::StopMeasure { generation } if *generation == request.generation
    )));
    assert!(!wizard.is_live());
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("interrupted"))
    );
    assert!(wizard.draft().levels_db.is_empty() && wizard.draft().delays_ms.is_empty());
}

#[test]
fn back_from_measure_reverts_the_draft_and_preview_and_speakers_on_is_not_forced() {
    // Delay-only and room-only entries do not turn speakers_on on in preview or save.
    let (mut wizard, now) = open_with(stereo(), context());
    let commands = wizard.act(OcAction::OpenDelays, now);
    let preview = previewed(&commands).expect("delay preview");
    assert!(!preview.speakers_on);
    wizard.act(OcAction::Delay(0, 1.5), now);
    let commands = wizard.act(OcAction::Next, now);
    assert_eq!(wizard.page(), OcPage::Done);
    assert!(previewed(&commands).is_some_and(|entry| !entry.speakers_on));
    let saved = wizard
        .act(OcAction::Save, now)
        .into_iter()
        .find_map(|command| match command {
            Command::Save(entry) => Some(entry),
            _ => None,
        })
        .expect("saved");
    assert!(!saved.speakers_on && saved.timing_on);

    // A saved channel check switched off stays off when delays are previewed/saved.
    let mut saved = OutputCalibration::new(DEVICE, "");
    saved.name = "Speakers (Realtek)".to_owned();
    saved.swap_front = true;
    saved.speakers_on = false;
    let (mut wizard, now) = open_with(
        stereo(),
        Context {
            table: vec![saved],
            ..context()
        },
    );
    let commands = wizard.act(OcAction::OpenDelays, now);
    assert!(previewed(&commands).is_some_and(|entry| !entry.speakers_on));

    // Measure: successful timing edits are reverted and the preview ends on Back to Start.
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let timing = measure_requests(&commands)[0].clone();
    wizard.measured(
        timing.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, -3.0, 1.2, 40.0),
            ],
            40.0,
        )),
    );
    assert!(!wizard.draft().delays_ms.is_empty());
    let commands = wizard.act(OcAction::Back, now); // Timing -> Setup restores timing
    assert_eq!(wizard.page(), OcPage::Measure);
    assert!(wizard.draft().delays_ms.is_empty() && wizard.draft().levels_db.is_empty());
    assert!(previewed(&commands).is_some());
    let commands = wizard.act(OcAction::Back, now); // Setup -> Start
    assert_eq!(wizard.page(), OcPage::Start);
    assert_eq!(commands, [Command::Preview(None)]);
    assert!(wizard.draft().delays_ms.is_empty() && !wizard.draft().timing_on);

    // Bass edits: Back reverts the room part and its preview.
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let timing = measure_requests(&commands)[0].clone();
    wizard.measured(
        timing.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, 0.0, 0.0, 40.0),
            ],
            40.0,
        )),
    );
    wizard.act(OcAction::Next, now);
    let grid = crossfx_dsp::measure::bass_grid();
    let bump = BassPosition {
        response_db: grid
            .iter()
            .map(|&f| {
                let x = (f / 60.0).log2() / 0.10;
                (9.0 * (-0.5 * x * x).exp()) as f32
            })
            .collect(),
        snr_db: 40.0,
        marker_db: 0.0,
    };
    for place in 0..5 {
        let commands = wizard.act(OcAction::MeasurePlace(place), now);
        let request = measure_requests(&commands).pop().expect("bass");
        wizard.measured(request.generation, Ok(MeasureOutcome::Bass(bump.clone())));
    }
    assert!(!wizard.draft().room_cuts.is_empty());
    let commands = wizard.act(OcAction::Back, now);
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::Preview(Some(_))))
    );
    let _ = wizard.act(OcAction::Back, now);
    assert!(wizard.draft().room_cuts.is_empty() && !wizard.draft().room_on);
}

#[test]
fn a_bass_place_can_be_repeated_after_all_five_and_the_cuts_are_recomputed() {
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let timing = measure_requests(&commands)[0].clone();
    wizard.measured(
        timing.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, 0.0, 0.0, 40.0),
            ],
            40.0,
        )),
    );
    wizard.act(OcAction::Next, now);
    let grid = crossfx_dsp::measure::bass_grid();
    let bump = |fc: f64| BassPosition {
        response_db: grid
            .iter()
            .map(|&f| {
                let x = (f / fc).log2() / 0.10;
                (9.0 * (-0.5 * x * x).exp()) as f32
            })
            .collect(),
        snr_db: 40.0,
        marker_db: 0.0,
    };
    for place in 0..5 {
        let commands = wizard.act(OcAction::MeasurePlace(place), now);
        let request = measure_requests(&commands).pop().expect("bass");
        wizard.measured(request.generation, Ok(MeasureOutcome::Bass(bump(60.0))));
    }
    let before = wizard.draft().room_cuts.clone();
    assert!(wizard.view().measure_page.unwrap().bass_done);
    // Repeat place 2 on the result screen with a different boom: cuts follow the new data.
    let commands = wizard.act(OcAction::MeasurePlace(2), now);
    let request = measure_requests(&commands).pop().expect("repeat place 3");
    assert_eq!(request.kind, MeasureKind::Bass);
    assert!(
        !wizard.view().measure_page.unwrap().bass_done,
        "re-measuring"
    );
    wizard.measured(request.generation, Ok(MeasureOutcome::Bass(bump(120.0))));
    let measure = wizard.view().measure_page.unwrap();
    assert!(measure.bass_done && measure.bass_can_next);
    let after = wizard.draft().room_cuts.clone();
    assert!(!after.is_empty());
    // The repeated place replaced its old curve, so the recomputed cuts differ.
    assert_ne!(before, after, "cuts recomputed from the new position");
    assert!(
        wizard
            .act(OcAction::MeasurePlace(2), now)
            .iter()
            .any(|c| matches!(c, Command::Measure(_)))
    );
    let _ = (before, after);
}

#[test]
fn a_bass_retry_hides_the_old_result_while_running_and_restores_it_on_stop_error_or_refusal() {
    let (mut wizard, now) = on_measure_page(mic_context());
    let commands = wizard.act(OcAction::MeasureStart, now);
    let timing = measure_requests(&commands)[0].clone();
    wizard.measured(
        timing.generation,
        Ok(timing_result(
            vec![
                reading(Position::FrontLeft, 0.0, 0.0, 40.0),
                reading(Position::FrontRight, 0.0, 0.0, 40.0),
            ],
            40.0,
        )),
    );
    wizard.act(OcAction::Next, now);
    let grid = crossfx_dsp::measure::bass_grid();
    let bump = |fc: f64, snr_db: f32| BassPosition {
        response_db: grid
            .iter()
            .map(|&f| {
                let x = (f / fc).log2() / 0.10;
                (9.0 * (-0.5 * x * x).exp()) as f32
            })
            .collect(),
        snr_db,
        marker_db: 0.0,
    };
    for place in 0..5 {
        let commands = wizard.act(OcAction::MeasurePlace(place), now);
        let request = measure_requests(&commands).pop().expect("bass place");
        wizard.measured(
            request.generation,
            Ok(MeasureOutcome::Bass(bump(
                60.0,
                if place == 4 { 25.0 } else { 40.0 },
            ))),
        );
    }
    let before = wizard.draft().room_cuts.clone();
    let view = wizard.view().measure_page.unwrap();
    assert!(view.bass_done && view.bass_can_next && view.can_louder);
    assert!(!before.is_empty());

    // Louder on the result screen retries the last place with the next step, hides the old
    // result while the retry runs, and Stop restores it with the interrupted note.
    let commands = wizard.act(OcAction::Louder, now);
    let retry = measure_requests(&commands).pop().expect("bass louder");
    assert_eq!(retry.kind, MeasureKind::Bass);
    assert_eq!(retry.step, 1);
    assert!(wizard.is_live());
    assert!(!wizard.view().measure_page.unwrap().bass_done);
    let commands = wizard.act(OcAction::Stop, now);
    assert!(commands.iter().any(
        |command| matches!(command, Command::StopMeasure { generation } if *generation == retry.generation)
    ));
    let view = wizard.view().measure_page.unwrap();
    assert!(view.bass_done && view.bass_can_next);
    assert!(!view.can_louder, "the interrupted note gates Louder");
    assert_eq!(wizard.draft().room_cuts, before);
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("interrupted"))
    );

    // A failed Repeat restores the old result and keeps Louder for the noisy retry result.
    let commands = wizard.act(OcAction::MeasurePlace(1), now);
    let repeat = measure_requests(&commands).pop().expect("repeat");
    assert!(!wizard.view().measure_page.unwrap().bass_done);
    let commands = wizard.measured(
        repeat.generation,
        Err(MeasureFault::TooNoisy { snr_db: 15.0 }),
    );
    assert!(commands.is_empty() || previewed(&commands).is_none());
    let view = wizard.view().measure_page.unwrap();
    assert!(view.bass_done && view.bass_can_next && view.can_louder);
    assert_eq!(wizard.draft().room_cuts, before);
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("noisy"))
    );

    // An engine refusal of a retry restores the old result too.
    let commands = wizard.act(OcAction::MeasurePlace(2), now);
    let repeat = measure_requests(&commands).pop().expect("repeat");
    let _ = wizard.measure_refused(repeat.generation, MeasureRefusal::OutputMuted);
    let view = wizard.view().measure_page.unwrap();
    assert!(view.bass_done && view.bass_can_next);
    assert_eq!(wizard.draft().room_cuts, before);
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("muted"))
    );

    // An internal interrupt restores the old result with the interrupted message.
    let commands = wizard.act(OcAction::MeasurePlace(3), now);
    let repeat = measure_requests(&commands).pop().expect("repeat");
    let commands = wizard.interrupt();
    assert!(commands.iter().any(
        |command| matches!(command, Command::StopMeasure { generation } if *generation == repeat.generation)
    ));
    let view = wizard.view().measure_page.unwrap();
    assert!(view.bass_done && view.bass_can_next);
    assert_eq!(wizard.draft().room_cuts, before);
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("interrupted"))
    );
}

#[test]
fn an_outdated_effect_and_the_original_sound_gate_delays_measure_switches_next_and_save() {
    // Run the same checks in both unsupported modes, with a non-empty stereo layout.
    for context in [
        Context {
            effect_outdated: true,
            ..mic_context()
        },
        Context {
            original_sound: true,
            ..mic_context()
        },
    ] {
        let (mut wizard, now) = open_with(stereo(), context.clone());
        assert!(!wizard.view().timing_editable);
        let _ = wizard.act(OcAction::OpenDelays, now);
        assert_eq!(wizard.page(), OcPage::Start);
        let _ = wizard.act(OcAction::OpenMeasure, now);
        assert_eq!(wizard.page(), OcPage::Start);
        assert_eq!(wizard.act(OcAction::Next, now), Vec::new());
        assert_eq!(wizard.act(OcAction::Save, now), Vec::new());
        assert!(wizard.draft().delays_ms.is_empty() && wizard.draft().room_cuts.is_empty());

        // Open the delay page in a supported mode, then lose support mid-window: every edit
        // and transition is refused immediately and the draft stays untouched.
        let (mut wizard, now) = open_with(stereo(), mic_context());
        wizard.act(OcAction::OpenDelays, now);
        assert_eq!(wizard.page(), OcPage::Delays);
        wizard.set_context(context.clone());
        assert!(wizard.view().timing_blocked_note.is_some());
        let _ = wizard.act(OcAction::Delay(0, 2.0), now);
        assert!(wizard.draft().delays_ms.is_empty());
        let _ = wizard.act(OcAction::Next, now);
        assert_eq!(wizard.page(), OcPage::Delays);
        assert_eq!(wizard.act(OcAction::Save, now), Vec::new());

        // Switches on a saved entry are refused too.
        let mut entry = OutputCalibration::new(DEVICE, "");
        entry.name = "Speakers (Realtek)".to_owned();
        entry.timing_on = true;
        entry.delays_ms.insert("FL".to_owned(), 1.0);
        entry.room_on = true;
        entry.room_cuts.push("PK 63 -4 4".to_owned());
        let (mut wizard, now) = open_with(
            stereo(),
            Context {
                table: vec![entry],
                ..context
            },
        );
        assert!(wizard.act(OcAction::TimingOn(false), now).is_empty());
        assert!(wizard.act(OcAction::RoomOn(false), now).is_empty());
        assert!(
            !wizard
                .act(OcAction::OpenMeasure, now)
                .iter()
                .any(|c| matches!(c, Command::Measure(_)))
        );
    }
}

#[test]
fn the_last_page_says_why_save_is_grey_when_the_calibration_became_unavailable() {
    // The effect says it is an older one only once sound plays: the check may be under way by then.
    for (blocked, why) in [
        (
            Context {
                effect_outdated: true,
                ..context()
            },
            EFFECT_OUTDATED,
        ),
        (
            Context {
                original_sound: true,
                ..context()
            },
            ORIGINAL_SOUND,
        ),
    ] {
        let (mut wizard, now) = open(stereo());
        to_sides(&mut wizard, Listener::SeparateSpeakers, now);
        wizard.draft.levels_db.insert("FL".to_owned(), -1.5);
        wizard.go(OcPage::Done, &mut Vec::new());
        assert!(wizard.view().can_next);
        assert_eq!(wizard.view().message, None);
        let draft = wizard.draft().clone();
        wizard.set_context(blocked);
        assert!(!wizard.view().can_next);
        assert_eq!(wizard.view().message.as_deref(), Some(why));
        wizard.act(OcAction::Save, now);
        assert_eq!(wizard.page(), OcPage::Done);
        // Available again: the same draft is saved.
        wizard.set_context(context());
        assert!(wizard.view().can_next);
        assert_eq!(wizard.view().message, None);
        assert_eq!(wizard.draft(), &draft);
        assert!(
            wizard
                .act(OcAction::Save, now)
                .iter()
                .any(|command| matches!(command, Command::Save(_)))
        );
    }
}

#[test]
fn start_page_measure_reason_and_mic_facts_are_visible_and_honest() {
    // Headphones answer: the start page says why measurement is unavailable.
    let (mut wizard, now) = open_with(stereo(), mic_context());
    wizard.act(OcAction::OpenMeasure, now);
    wizard.act(OcAction::Listen(Listener::Headphones), now);
    wizard.act(OcAction::Back, now);
    wizard.act(OcAction::Back, now);
    let view = wizard.view();
    assert_eq!(wizard.page(), OcPage::Start);
    assert!(!view.measure_open);
    assert!(
        view.notes
            .iter()
            .any(|note| note.contains("only for separate speakers")),
        "{:?}",
        view.notes
    );

    // RAW unsupported fact refuses with MicNotRaw (the engine repeats the authoritative check).
    let raw_unsupported = Context {
        mics: vec![MicOption {
            name: "fifine".to_owned(),
            label: "Microphone (FIFINE)".to_owned(),
            raw_supported: Some(false),
            ..MicOption::default()
        }],
        default_mic: Some("fifine".to_owned()),
        ..Context::default()
    };
    let (wizard, _) = on_measure_page(raw_unsupported);
    assert!(
        wizard
            .view()
            .message
            .as_deref()
            .is_some_and(|text| text.contains("RAW"))
    );
    assert!(!wizard.view().measure_page.unwrap().can_measure);

    // An active effect with no known product still refuses with the generic sentence and adds no
    // empty-name note.
    let (wizard, _) = on_measure_page(Context {
        processed_by: Some(String::new()),
        ..mic_context()
    });
    let view = wizard.view();
    assert!(
        view.message
            .as_deref()
            .is_some_and(|text| text.contains("Sound processing is active"))
    );
    assert!(
        !view.notes.iter().any(|note| note.contains("is processing")),
        "{:?}",
        view.notes
    );
    assert!(!view.measure_page.unwrap().can_measure);

    // Built-in microphone is refused only for the user's "built-in speakers" answer.
    let built_in = Context {
        mics: vec![MicOption {
            name: "array".to_owned(),
            label: "Microphone Array".to_owned(),
            built_in: true,
            ..MicOption::default()
        }],
        default_mic: Some("array".to_owned()),
        ..Context::default()
    };
    let (mut wizard, _now) = on_measure_page(built_in.clone());
    assert!(wizard.view().measure_page.unwrap().can_measure);
    wizard.set_context(Context {
        mics: built_in.mics.clone(),
        default_mic: built_in.default_mic.clone(),
        ..Context::default()
    });
    // Separate speakers do not refuse a built-in mic; a BuiltIn listener would, but the
    // measurement page is only opened from Separate speakers.
    let view = wizard.view();
    assert!(view.measure_page.unwrap().can_measure);
    assert!(
        !view
            .message
            .as_deref()
            .is_some_and(|text| text.contains("built-in"))
    );
}
