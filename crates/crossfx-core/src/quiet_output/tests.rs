use super::*;

const BEAT: Duration = Duration::from_millis(200);
const MUSIC: f32 = 0.2;
const FULL: Option<Levels> = Some(Levels {
    muted: false,
    percent: 100,
});

fn at(percent: u8) -> Option<Levels> {
    Some(Levels {
        muted: false,
        percent,
    })
}

struct Lane {
    watch: Watch,
    now: Instant,
    levels: Option<Levels>,
}

impl Lane {
    fn start(device: &str, percent: u8) -> Self {
        let mut lane = Self {
            watch: Watch::default(),
            now: Instant::now(),
            levels: None,
        };
        lane.moves(device, percent);
        lane
    }

    fn moves(&mut self, device: &str, percent: u8) {
        self.levels = at(percent);
        let standing = Standing::of(self.levels, Some(20.0));
        self.watch.lane(self.now, device, standing, FULL);
    }

    fn set(&mut self, levels: Option<Levels>) {
        self.levels = levels;
        self.watch.real(self.now, Standing::of(levels, Some(20.0)));
    }

    fn play(&mut self, seconds: f32, peak: f32) -> Option<Found> {
        for _ in 0..(seconds / BEAT.as_secs_f32()).round() as usize {
            self.now += BEAT;
            self.watch.beat(self.now, peak);
        }
        self.watch.quiet().tell
    }

    fn output(&self) -> RealOutput {
        RealOutput {
            device: self.watch.device.clone(),
            label: format!("{} (Realtek)", self.watch.device),
            levels: self.levels,
            silence: None,
            audible: true,
            quiet: self.watch.quiet(),
        }
    }
}

#[test]
fn low_is_below_half_with_something_left_to_raise() {
    assert_eq!(Standing::of(at(49), Some(11.0)), Standing::Low);
    assert_eq!(Standing::of(at(1), Some(60.0)), Standing::Low);
    assert_eq!(Standing::of(at(50), Some(10.0)), Standing::Enough);
    // A device that goes to +12 dB, at 0 dB with its slider below the middle.
    assert_eq!(Standing::of(at(45), Some(0.5)), Standing::Enough);
    assert_eq!(Standing::of(at(45), Some(-3.0)), Standing::Enough);
    assert_eq!(Standing::of(at(0), Some(65.0)), Standing::Unknown);
    let muted = |percent| {
        Some(Levels {
            muted: true,
            percent,
        })
    };
    assert_eq!(Standing::of(muted(20), Some(20.0)), Standing::Unknown);
    assert_eq!(Standing::of(muted(60), Some(5.0)), Standing::Enough);
    for room in [None, Some(f32::NAN)] {
        assert_eq!(Standing::of(at(20), room), Standing::Unknown);
    }
    assert_eq!(Standing::of(None, Some(20.0)), Standing::Unknown);
}

#[test]
fn a_device_found_low_at_the_start_is_told_after_three_seconds_of_one_sound() {
    let mut lane = Lane::start("a", 20);
    assert!(lane.watch.quiet().low);
    assert_eq!(lane.play(30.0, 0.0), None);
    // Short sounds with pauses between them.
    for _ in 0..5 {
        assert_eq!(lane.play(2.0, MUSIC), None);
        assert_eq!(lane.play(2.0, 0.0), None);
    }
    assert_eq!(lane.play(3.0, MUSIC), None);
    assert_eq!(lane.play(0.2, MUSIC), Some(Found::ByTheLane));
    // Turned up while the notice stands, and only then forgotten.
    lane.set(at(50));
    assert_eq!(lane.watch.quiet().tell, None);
    assert!(lane.watch.quiet().enough);
}

#[test]
fn a_device_the_lane_changes_to_is_told_at_once() {
    let mut lane = Lane::start("a", 80);
    lane.play(10.0, MUSIC);
    lane.moves("b", 30);
    assert_eq!(lane.play(0.8, 0.0), None);
    assert_eq!(lane.play(0.2, 0.0), Some(Found::ByTheLane));
    // A headset that gets its level back as it connects.
    lane.moves("c", 10);
    lane.play(0.6, 0.0);
    lane.set(at(70));
    assert_eq!(lane.play(10.0, MUSIC), None);
    // Muted in Windows' slider: nothing is expected to be heard.
    lane.moves("b", 30);
    lane.watch.virtual_device(at(0));
    assert_eq!(lane.play(10.0, 0.0), None);
}

#[test]
fn a_device_turned_down_is_told_at_the_first_sound_that_starts_a_minute_later() {
    let mut lane = Lane::start("a", 100);
    lane.play(10.0, MUSIC);
    lane.set(at(20));
    assert_eq!(lane.play(300.0, MUSIC), None, "the same sound");
    lane.set(at(100));
    lane.set(at(20));
    lane.play(50.0, 0.0);
    assert_eq!(lane.play(20.0, MUSIC), None, "started too soon");
    lane.play(1.2, 0.0);
    assert_eq!(lane.play(2.0, MUSIC), None);
    // A mute in between, and a stream started anew, change nothing of it.
    lane.set(Some(Levels {
        muted: true,
        percent: 20,
    }));
    assert_eq!(lane.watch.quiet(), Quiet::default());
    lane.set(at(20));
    lane.moves("a", 20);
    assert_eq!(lane.play(4.0, MUSIC), Some(Found::TurnedDown));
}

/// The two lists of the settings, and the application's side.
#[derive(Default)]
struct App {
    telling: Telling,
    notices: Vec<String>,
    left: Vec<String>,
}

impl App {
    fn hear(&mut self, lane: &Lane, window: bool) -> Tell {
        self.telling.next(
            Some(&lane.output()),
            window,
            true,
            &mut self.notices,
            &mut self.left,
        )
    }
}

#[test]
fn it_is_told_once_and_again_after_the_device_was_turned_up() {
    let mut lane = Lane::start("a", 20);
    let mut app = App::default();
    assert_eq!(app.hear(&lane, true), Tell::default());
    lane.play(6.0, MUSIC);
    let tell = app.hear(&lane, false);
    assert_eq!(tell.notice, Some(("a (Realtek)".to_owned(), 20)));
    assert!(tell.desktop && tell.save);
    assert_eq!(app.notices, ["quiet:a (Realtek)"]);
    let again = app.hear(&lane, true);
    assert!(again.notice.is_some() && !again.desktop && !again.save);
    app.telling.dismissed();
    assert_eq!(app.hear(&lane, true), Tell::default());
    // The next run knows of it.
    app.telling = Telling::default();
    assert_eq!(app.hear(&lane, true), Tell::default());
    lane.set(at(80));
    assert!(app.hear(&lane, true).save);
    assert!(app.notices.is_empty());
    // Turned down by somebody: the window, never the desktop.
    lane.set(at(20));
    lane.play(61.0, 0.0);
    lane.play(4.0, MUSIC);
    let tell = app.hear(&lane, false);
    assert!(tell.notice.is_some() && !tell.desktop && !tell.save);
    assert!(app.hear(&lane, true).save);
}

#[test]
fn leave_it_holds_for_that_device_until_its_level_is_half_or_more() {
    let mut lane = Lane::start("a", 20);
    let mut app = App {
        left: vec!["b".to_owned(), "a".to_owned()],
        ..App::default()
    };
    lane.play(6.0, MUSIC);
    assert_eq!(app.hear(&lane, true), Tell::default());
    lane.set(at(49));
    lane.play(6.0, MUSIC);
    assert_eq!(app.hear(&lane, true), Tell::default());
    // At 100 % for a moment as it connects: not forgotten.
    lane.moves("a", 100);
    assert!(!app.hear(&lane, true).save);
    lane.play(5.0, 0.0);
    assert!(app.hear(&lane, true).save);
    assert_eq!(app.left, ["b"]);
}
