//! The calibration window's state machine: the rules of hearing it keeps (design §4.1, §4.2),
//! the answers and what they mean (§5.2), and what is saved.

use std::time::{Duration, Instant};

use super::*;

const DEVICE: &str = "{0.0.0.00000000}.{speakers}";

fn stereo() -> Layout {
    Layout::new(&[Some(Position::FrontLeft), Some(Position::FrontRight)])
}

fn surround() -> Layout {
    Layout::new(&[
        Some(Position::FrontLeft),
        Some(Position::FrontRight),
        Some(Position::FrontCentre),
        Some(Position::Lfe),
        Some(Position::SideLeft),
        Some(Position::SideRight),
    ])
}

fn context() -> Context {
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

fn requests(commands: &[Command]) -> Vec<ProbeRequest> {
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

fn ended(wizard: &mut Wizard, generation: u32, now: Instant) {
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
        Some(words::SEEMS_SILENT),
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
    assert_eq!(wizard.view().message.as_deref(), Some(words::TURN_UP));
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
    assert_eq!(wizard.view().message.as_deref(), Some(words::DO_NOT_MATCH));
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
    assert_eq!(
        wizard.view().message.as_deref(),
        Some(words::COULD_NOT_PLAY)
    );
    // A refusal for the device above 100 % says so.
    let request = requests(&wizard.act(OcAction::Play(0), now))
        .pop()
        .expect("asked");
    wizard.refused(request.generation, ProbeRefusal::AboveFull);
    assert_eq!(wizard.view().message.as_deref(), Some(words::ABOVE_FULL));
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
    assert_eq!(wizard.view().message.as_deref(), Some(words::MUTED));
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
    wizard.act(OcAction::Centre(-2.0), now);
    assert_eq!(wizard.draft().levels_db.get("FL"), Some(&-2.0));
    assert_eq!(wizard.draft().levels_db.get("FR"), None);
    wizard.act(OcAction::Centre(9.0), now);
    assert_eq!(wizard.draft().levels_db.get("FL"), None);
    assert_eq!(wizard.draft().levels_db.get("FR"), Some(&-6.0));
    assert_eq!(
        wizard.view().message.as_deref(),
        Some(words::LARGE_DIFFERENCE)
    );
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
    assert_eq!(wizard.view().message.as_deref(), Some(words::TOO_MANY));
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
    assert_eq!(view.notes, [words::ORIGINAL_SOUND]);
    wizard.act(OcAction::Begin, now);
    assert_eq!(wizard.page(), OcPage::Start);
}
