use super::*;

const MUTED: Option<Levels> = Some(Levels {
    muted: true,
    percent: 40,
});
const ZERO: Option<Levels> = Some(Levels {
    muted: false,
    percent: 0,
});
const BOTH: Option<Levels> = Some(Levels {
    muted: true,
    percent: 0,
});
const FULL: Option<Levels> = Some(Levels {
    muted: false,
    percent: 100,
});
const BEAT: Duration = Duration::from_millis(200);
const MUSIC: f32 = 0.2;

/// A [`Watch`] with a clock of its own.
struct Lane {
    watch: Watch,
    now: Instant,
}

impl Lane {
    fn start(real: Option<Levels>, virtual_device: Option<Levels>) -> Self {
        let now = Instant::now();
        Self {
            watch: Watch::new(now, real, virtual_device, false),
            now,
        }
    }

    /// The lane's stream starts anew on the same device, which is at `real` by then.
    fn again(&mut self, real: Option<Levels>) {
        let by_somebody = self.watch.silenced_by_somebody();
        self.watch = Watch::new(self.now, real, FULL, by_somebody);
    }

    /// `seconds` of beats that each bring `peak`; whether there is a silence to tell of then.
    fn play(&mut self, seconds: f32, peak: f32) -> Option<Silence> {
        for _ in 0..(seconds / BEAT.as_secs_f32()).round() as usize {
            self.now += BEAT;
            self.watch.beat(self.now, peak);
        }
        self.watch.silence()
    }

    fn real(&mut self, levels: Option<Levels>) -> Option<Silence> {
        self.watch.real(self.now, levels);
        self.watch.silence()
    }

    fn output(&self, device: &str) -> RealOutput {
        RealOutput {
            device: device.to_owned(),
            label: format!("{device} (Realtek)"),
            levels: self.watch.levels(),
            silence: self.watch.silence(),
            audible: self.watch.audible(),
            quiet: crate::quiet_output::Quiet::default(),
        }
    }
}

fn found(why: Why) -> Option<Silence> {
    Some(Silence { why, found: true })
}

#[test]
fn zero_is_what_windows_shows_as_zero() {
    let silent = |muted, scalar| Levels::new(muted, scalar).map(Levels::silent);
    assert_eq!(silent(false, 0.0), Some(Some(Why::Zero)));
    assert_eq!(silent(false, 0.004), Some(Some(Why::Zero)));
    assert_eq!(silent(false, 0.01), Some(None));
    assert_eq!(silent(true, 1.0), Some(Some(Why::Muted)));
    assert_eq!(silent(true, 0.0), Some(Some(Why::Muted)), "muted first");
    assert_eq!(silent(false, f32::NAN), None);
}

#[test]
fn the_owner_s_case_and_each_half_of_it_are_found() {
    // After the original FxSound: the speakers muted and at 0 %, the FxSound device at 100 %.
    for (levels, why) in [(BOTH, Why::Muted), (MUTED, Why::Muted), (ZERO, Why::Zero)] {
        let mut lane = Lane::start(levels, FULL);
        assert_eq!(lane.play(5.0, MUSIC), None, "the first 5 s are not judged");
        assert_eq!(lane.play(2.8, MUSIC), None);
        assert_eq!(lane.play(0.4, MUSIC), found(why));
        assert!(!lane.watch.audible());
    }
}

#[test]
fn unmuted_but_still_at_zero_is_the_same_silence_for_the_other_reason() {
    let mut lane = Lane::start(BOTH, FULL);
    assert_eq!(lane.play(9.0, MUSIC), found(Why::Muted));
    assert_eq!(lane.real(ZERO), found(Why::Zero));
    assert_eq!(lane.play(30.0, 0.0), found(Why::Zero), "it stands");
    assert_eq!(lane.real(FULL), None);
    assert!(lane.watch.audible());
}

#[test]
fn nothing_is_said_when_the_virtual_device_is_silent_or_a_level_is_unknown() {
    for (real, virtual_device) in [
        (BOTH, MUTED),
        (BOTH, ZERO),
        (BOTH, None),
        (None, FULL),
        (FULL, FULL),
    ] {
        let mut lane = Lane::start(real, virtual_device);
        assert_eq!(lane.play(60.0, MUSIC), None, "{real:?} {virtual_device:?}");
    }
    // Levels no longer readable: nothing is known, and nothing said.
    let mut lane = Lane::start(BOTH, FULL);
    assert!(lane.play(9.0, MUSIC).is_some());
    assert_eq!(lane.real(None), None);
    assert!(!lane.watch.audible(), "nor is it heard");
}

#[test]
fn the_virtual_device_muted_meanwhile_voids_the_count_and_keeps_a_silence_that_stands() {
    let mut lane = Lane::start(MUTED, FULL);
    lane.play(7.8, MUSIC);
    lane.watch.virtual_device(lane.now, MUTED);
    assert_eq!(lane.play(5.0, MUSIC), None);
    lane.watch.virtual_device(lane.now, FULL);
    assert_eq!(lane.play(2.8, MUSIC), None, "counted from the start again");
    assert_eq!(lane.play(0.6, MUSIC), found(Why::Muted));
    lane.watch.virtual_device(lane.now, MUTED);
    assert_eq!(lane.watch.silence(), found(Why::Muted));
}

#[test]
fn silence_and_a_quiet_passage_are_not_sound_to_miss() {
    let mut lane = Lane::start(MUTED, FULL);
    assert_eq!(lane.play(60.0, 0.0), None);
    assert_eq!(lane.play(60.0, LOUD), None, "-60 dBFS is not above it");
    // Two loud seconds in every eleven are too few.
    for _ in 0..5 {
        assert_eq!(lane.play(1.0, MUSIC), None);
        assert_eq!(lane.play(10.0, 0.0), None);
    }
    // Three moments of a second apiece within ten are enough.
    lane.play(0.4, MUSIC);
    lane.play(2.6, 0.0);
    lane.play(0.4, MUSIC);
    lane.play(2.6, 0.0);
    assert_eq!(lane.play(1.2, MUSIC), found(Why::Muted));
}

#[test]
fn levels_set_back_in_the_first_five_seconds_are_what_the_lane_found() {
    // A driver lifts the device after 2 s.
    let mut lane = Lane::start(ZERO, FULL);
    lane.play(2.0, MUSIC);
    lane.real(FULL);
    assert!(!lane.watch.audible(), "not judged yet");
    assert_eq!(lane.play(30.0, MUSIC), None);
    assert!(lane.watch.audible());
    // One mutes it after 2 s, as Windows had it.
    let mut lane = Lane::start(FULL, FULL);
    lane.play(2.0, MUSIC);
    lane.real(MUTED);
    assert_eq!(lane.play(10.0, MUSIC), found(Why::Muted));
}

#[test]
fn a_mute_made_while_the_lane_played_there_is_not_one_it_found() {
    let by_somebody = Some(Silence {
        why: Why::Muted,
        found: false,
    });
    let mut lane = Lane::start(FULL, FULL);
    lane.play(8.0, MUSIC);
    // What was played before the mute does not count towards it.
    assert_eq!(lane.real(MUTED), None);
    assert_eq!(lane.play(2.8, MUSIC), None);
    assert_eq!(lane.play(0.6, MUSIC), by_somebody);
    // A silence it did find, heard in between, is somebody's the next time.
    let mut lane = Lane::start(MUTED, FULL);
    assert_eq!(lane.play(9.0, MUSIC), found(Why::Muted));
    lane.real(FULL);
    lane.real(MUTED);
    assert_eq!(lane.play(4.0, MUSIC), by_somebody);
    // Muted exactly between the 5 s and the next beat: by then the lane had settled.
    let mut lane = Lane::start(FULL, FULL);
    lane.play(4.8, MUSIC);
    lane.now += BEAT;
    lane.real(MUTED);
    assert_eq!(lane.play(5.0, MUSIC), by_somebody);
}

#[test]
fn a_mute_somebody_made_stays_theirs_when_the_stream_starts_anew() {
    let by_somebody = Some(Silence {
        why: Why::Muted,
        found: false,
    });
    let mut lane = Lane::start(FULL, FULL);
    lane.play(8.0, MUSIC);
    lane.real(MUTED);
    // Twice, the second time before the first 5 s are over, and with the levels unknown between.
    lane.again(MUTED);
    lane.play(2.0, MUSIC);
    lane.again(None);
    lane.real(MUTED);
    assert_eq!(lane.play(9.0, MUSIC), by_somebody);
    lane.again(MUTED);
    assert_eq!(lane.play(9.0, MUSIC), by_somebody);
    // Heard meanwhile: what the next stream finds is found.
    lane.again(FULL);
    lane.real(MUTED);
    assert_eq!(lane.play(9.0, MUSIC), found(Why::Muted));
    // And one that was found stays so.
    lane.again(MUTED);
    assert_eq!(lane.play(9.0, MUSIC), found(Why::Muted));
}

/// The application's side: the settings' list, kept from one start to the next.
#[derive(Default)]
struct App {
    telling: Telling,
    notices: Vec<String>,
    /// "Hide notifications".
    notifications_hidden: bool,
}

impl App {
    fn hear(&mut self, output: &RealOutput, window: bool) -> Tell {
        let desktop = !self.notifications_hidden;
        self.telling
            .next(Some(output), window, desktop, &mut self.notices)
    }

    fn lane_stops(&mut self) -> Tell {
        self.telling.next(None, true, true, &mut self.notices)
    }

    fn restart(&mut self) {
        self.telling = Telling::default();
    }
}

fn silent_lane(levels: Option<Levels>) -> Lane {
    let mut lane = Lane::start(levels, FULL);
    assert!(lane.play(9.0, MUSIC).is_some());
    lane
}

#[test]
fn a_silence_is_told_once_and_again_only_after_the_device_was_heard() {
    let mut app = App::default();
    let mut lane = silent_lane(BOTH);
    let label = "speakers (Realtek)".to_owned();
    let tell = app.hear(&lane.output("speakers"), true);
    assert_eq!(tell.notice, Some((Why::Muted, label.clone())));
    assert!(!tell.desktop && tell.save);
    assert_eq!(app.notices, ["silent:speakers (Realtek)"]);
    // It stands, with the other text once unmuted, and is not saved again.
    lane.real(ZERO);
    let tell = app.hear(&lane.output("speakers"), true);
    assert_eq!(tell.notice, Some((Why::Zero, label)));
    assert!(!tell.desktop && !tell.save);
    // The lane stops, or CrossFX starts anew: not told again.
    assert_eq!(app.lane_stops(), Tell::default());
    assert_eq!(app.hear(&lane.output("speakers"), true), Tell::default());
    app.restart();
    for window in [true, false] {
        let tell = app.hear(&silent_lane(BOTH).output("speakers"), window);
        assert_eq!(tell, Tell::default());
    }
    // Heard at last: the notice goes, and so does the entry.
    lane.real(FULL);
    let tell = app.hear(&lane.output("speakers"), true);
    assert_eq!(tell.notice, None);
    assert!(tell.save && app.notices.is_empty());
    app.restart();
    let tell = app.hear(&silent_lane(MUTED).output("speakers"), true);
    assert!(tell.notice.is_some() && tell.save);
}

#[test]
fn a_device_briefly_up_while_its_driver_settles_is_not_heard() {
    let mut app = App::default();
    app.hear(&silent_lane(MUTED).output("speakers"), true);
    app.restart();
    let mut lane = Lane::start(FULL, FULL);
    lane.play(1.0, MUSIC);
    assert!(!app.hear(&lane.output("speakers"), true).save);
    lane.real(MUTED);
    lane.play(9.0, MUSIC);
    assert_eq!(app.hear(&lane.output("speakers"), true), Tell::default());
}

#[test]
fn a_hidden_window_has_the_desktop_tell_of_a_silence_found_and_of_no_other() {
    let mut app = App::default();
    let output = silent_lane(ZERO).output("speakers");
    let tell = app.hear(&output, false);
    assert!(tell.desktop && tell.save && tell.notice.is_some());
    assert!(!app.hear(&output, false).desktop, "once");
    let tell = app.hear(&output, true);
    assert!(tell.notice.is_some() && !tell.save, "and it stands there");

    // Muted while the lane played there: nothing outside the window.
    let mut app = App::default();
    let mut lane = Lane::start(FULL, FULL);
    lane.play(8.0, MUSIC);
    lane.real(MUTED);
    lane.play(4.0, MUSIC);
    let tell = app.hear(&lane.output("speakers"), false);
    assert!(!tell.desktop && !tell.save && app.notices.is_empty());
    // The window opened on it shows it, and then it is told.
    let tell = app.hear(&lane.output("speakers"), true);
    assert!(tell.notice.is_some() && tell.save && !tell.desktop);
}

#[test]
fn a_silence_the_desktop_cannot_show_waits_for_the_window() {
    let mut app = App {
        notifications_hidden: true,
        ..App::default()
    };
    let tell = app.hear(&silent_lane(MUTED).output("speakers"), false);
    assert!(tell.notice.is_some() && !tell.desktop && !tell.save);
    // Neither a lane that starts anew nor another start of CrossFX takes it for told.
    app.lane_stops();
    assert!(!app.hear(&silent_lane(MUTED).output("speakers"), false).save);
    app.restart();
    let tell = app.hear(&silent_lane(MUTED).output("speakers"), true);
    assert!(tell.notice.is_some() && tell.save && !tell.desktop);
}

#[test]
fn every_device_has_a_silence_of_its_own() {
    let mut app = App::default();
    assert!(
        app.hear(&silent_lane(MUTED).output("speakers"), true)
            .notice
            .is_some()
    );
    // The lane moves to another silent device without a word in between.
    let tell = app.hear(&silent_lane(ZERO).output("headphones"), true);
    assert_eq!(
        tell.notice,
        Some((Why::Zero, "headphones (Realtek)".to_owned()))
    );
    assert_eq!(app.notices.len(), 2);
    // Back on the first one: told already. Heard there, only its own entry goes.
    let mut lane = silent_lane(MUTED);
    assert_eq!(app.hear(&lane.output("speakers"), true), Tell::default());
    lane.real(FULL);
    assert!(app.hear(&lane.output("speakers"), true).save);
    assert_eq!(app.notices, ["silent:headphones (Realtek)"]);
}

#[test]
fn a_notice_the_user_closed_stays_away() {
    let mut app = App::default();
    let mut lane = silent_lane(BOTH);
    assert!(app.hear(&lane.output("speakers"), true).notice.is_some());
    app.telling.dismissed();
    lane.real(ZERO);
    assert_eq!(app.hear(&lane.output("speakers"), true), Tell::default());
}
