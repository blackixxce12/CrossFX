use super::*;

const SECOND: Duration = Duration::from_secs(1);

/// A watch on a clock of its own, a server that listens, and a script that asks as told.
struct Bench {
    watch: ScriptWatch,
    now: Instant,
    start: Instant,
    facts: Facts,
    /// How often the user was told, and what the engine was last asked.
    told: usize,
    engine: bool,
    /// A browser can be heard, which only a watching engine says.
    sound: bool,
    said: bool,
}

impl Bench {
    /// A script that was seen before, half a minute after the start; `needs_script` is in effect.
    fn new(needs_script: bool) -> Self {
        let now = Instant::now() + Duration::from_secs(1000);
        let mut bench = Self {
            watch: ScriptWatch::default(),
            now,
            start: now,
            facts: Facts {
                listening: true,
                questions: 0,
                last: Duration::ZERO,
                seen: true,
                needs_script,
            },
            told: 0,
            engine: false,
            sound: false,
            said: false,
        };
        bench.run(30, None);
        bench
    }

    fn step(&mut self) {
        let step = self.watch.step(self.facts, self.now);
        if let Some(watch) = step.watch {
            self.engine = watch;
            self.said = false;
        }
        self.told += usize::from(step.tell);
        if self.engine && self.said != self.sound {
            self.said = self.sound;
            self.watch.audible(self.sound, self.now);
        }
    }

    /// `seconds` in halves of one, the script asking every `question` of them.
    fn run(&mut self, seconds: u64, question: Option<u64>) {
        for half in 0..seconds * 2 {
            self.now += SECOND / 2;
            if question.is_some_and(|every| half % every == 0) {
                self.facts.questions += 1;
            }
            self.step();
        }
    }
}

#[test]
fn a_script_removed_while_a_video_plays_is_silent_after_fifteen_seconds_and_told_of_after_five() {
    let mut bench = Bench::new(true);
    bench.sound = true;
    bench.run(60, Some(1));
    assert!(!bench.engine, "nobody is looked for while a script asks");
    assert_eq!((bench.watch.silent(), bench.told), (false, 0));
    // Removed, and the page reloaded.
    bench.run(4, None);
    assert!(bench.engine && bench.told == 0);
    bench.run(5, None);
    assert_eq!((bench.watch.silent(), bench.told), (false, 1));
    bench.run(11, None);
    assert!(bench.watch.silent());
    bench.run(600, None);
    assert_eq!(bench.told, 1, "once");
    // Nothing plays: it stays as it is.
    bench.sound = false;
    bench.run(600, None);
    assert!(bench.watch.silent());
    // A page with the script: the first question ends it.
    bench.facts.questions += 1;
    bench.step();
    assert!(!bench.watch.silent() && !bench.engine);
    // A mode chosen again has it said again.
    bench.sound = true;
    bench.run(30, Some(1));
    bench.watch.mode_chosen();
    bench.run(30, None);
    assert_eq!((bench.watch.silent(), bench.told), (true, 2));
}

#[test]
fn going_between_players_and_sites_the_script_leaves_alone_is_said_once() {
    // A track, then a game or a messenger's video, over and over.
    let mut bench = Bench::new(true);
    bench.sound = true;
    for _ in 0..5 {
        bench.run(60, Some(1));
        assert!(!bench.watch.silent());
        bench.run(60, None);
        assert!(bench.watch.silent());
    }
    assert_eq!(bench.told, 1);
}

#[test]
fn what_was_said_of_the_silence_is_over_with_the_first_question_or_the_server() {
    let mut bench = Bench::new(true);
    bench.sound = true;
    bench.run(10, None);
    assert_eq!((bench.watch.silent(), bench.told), (false, 1));
    bench.facts.questions += 1;
    assert!(bench.watch.step(bench.facts, bench.now).over);
    bench.facts.questions += 1;
    assert!(!bench.watch.step(bench.facts, bench.now).over);
    bench.run(60, None);
    bench.facts.listening = false;
    assert!(bench.watch.step(bench.facts, bench.now).over);
    assert!(!bench.watch.step(bench.facts, bench.now).over);
}

#[test]
fn a_mode_chosen_before_the_page_is_open_says_nothing() {
    let mut bench = Bench::new(true);
    bench.run(3600, None);
    assert!(bench.engine, "looked for, and nothing is heard");
    assert_eq!((bench.watch.silent(), bench.told), (false, 0));
    // The page opens: its sound, and the script with it.
    bench.sound = true;
    bench.run(2, None);
    bench.run(60, Some(1));
    assert_eq!((bench.watch.silent(), bench.told), (false, 0));
}

#[test]
fn a_paused_player_asks_every_five_seconds_and_a_tab_left_behind_once_a_minute() {
    // Another browser plays without the script: the paused page's script answers for both.
    let mut bench = Bench::new(true);
    bench.sound = true;
    bench.run(300, Some(10));
    assert_eq!((bench.watch.silent(), bench.told), (false, 0));
    assert!(!bench.engine);
    // Its tab has been out of sight for long: at most one mistake, until its pace is known.
    bench.run(120, Some(120));
    let told = bench.told;
    assert!(told <= 1);
    bench.run(1800, Some(120));
    assert_eq!((bench.watch.silent(), bench.told), (false, told));
}

#[test]
fn short_sounds_add_up_only_within_half_a_minute() {
    let mut bench = Bench::new(false);
    // Three seconds in every ten: nine of thirty.
    for _ in 0..20 {
        bench.sound = true;
        bench.run(3, None);
        bench.sound = false;
        bench.run(7, None);
    }
    assert!(!bench.watch.silent());
    // Seven in every ten: twenty-one.
    for _ in 0..3 {
        bench.sound = true;
        bench.run(7, None);
        bench.sound = false;
        bench.run(3, None);
    }
    assert!(bench.watch.silent());
    assert_eq!(bench.told, 0, "no rate mode is in effect");
}

#[test]
fn without_a_listening_server_nothing_is_judged_and_a_new_one_waits_for_the_first_question() {
    let mut bench = Bench::new(true);
    bench.sound = true;
    bench.run(30, None);
    assert!(bench.watch.silent());
    // The ports busy, or the speed modes hidden.
    bench.facts.listening = false;
    bench.step();
    assert!(!bench.watch.silent() && !bench.engine);
    bench.run(60, None);
    assert!(!bench.watch.silent());
    assert_eq!(bench.watch.deadline(bench.facts, bench.now), None);
    // It listens again: a script that found nobody looks again up to fifteen seconds later.
    bench.facts.listening = true;
    bench.watch.mode_chosen();
    let told = bench.told;
    bench.run(19, None);
    assert!(!bench.engine && bench.told == told);
    bench.run(60, Some(1));
    assert_eq!((bench.watch.silent(), bench.told), (false, told));
}

#[test]
fn nobody_is_looked_for_without_a_script_seen_or_a_need_of_one() {
    let mut bench = Bench::new(false);
    bench.facts.seen = false;
    bench.sound = true;
    bench.run(60, None);
    assert!(!bench.engine);
    assert_eq!(bench.watch.deadline(bench.facts, bench.now), None);
    // A mode chosen on the command line, and no script ever: the user is told, and nothing is
    // said to have gone silent.
    bench.facts.needs_script = true;
    bench.watch.mode_chosen();
    bench.run(60, None);
    assert_eq!((bench.watch.silent(), bench.told), (false, 1));
}

#[test]
fn it_wakes_the_application_only_when_something_may_be_due() {
    let mut bench = Bench::new(true);
    assert!(bench.start < bench.now);
    assert_eq!(
        bench.watch.deadline(bench.facts, bench.now),
        None,
        "watching, and nothing is heard"
    );
    bench.watch.audible(true, bench.now);
    assert_eq!(
        bench.watch.deadline(bench.facts, bench.now),
        Some(bench.now + TELL_AFTER)
    );
    bench.now += TELL_AFTER;
    bench.watch.step(bench.facts, bench.now);
    assert_eq!(
        bench.watch.deadline(bench.facts, bench.now),
        Some(bench.now + SILENT_AFTER - TELL_AFTER)
    );
    bench.now += SILENT_AFTER - TELL_AFTER;
    bench.watch.step(bench.facts, bench.now);
    assert!(bench.watch.silent());
    assert_eq!(bench.watch.deadline(bench.facts, bench.now), None);
}
