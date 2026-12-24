//! Whether the browser script still answers (findings o3 and o4 of 1.1.0).
//!
//! The script asks CrossFX for its mode only on a page with a player: twice a second while it
//! plays, every five seconds while it is paused, about once a minute in a tab that has been out of
//! sight for long. So its silence alone proves nothing; a browser that can be heard while nothing
//! asks does. [`ScriptWatch`] decides when the engine looks for such a browser
//! (`UiToAudio::WatchBrowsers`), what the answers come to, and when the user is told.
//!
//! - **Quiet** is a script that has missed its next question: the engine is asked only then.
//! - **Silent** is [`SILENT_AFTER`] of a browser's sound within [`WINDOW`], and no question since
//!   the count began. The first question ends it; with nothing playing it stays as it is.
//! - **A notice** is due after [`TELL_AFTER`] of that sound while a rate mode is in effect: once,
//!   until a mode is chosen again. A script that talks in between does not bring it back: the
//!   script leaves some sites alone (web messengers, game portals), and whoever goes from a page
//!   with a player to one of those would be told again each time (pa1).
//!
//! In memory only, on the clock it is given.

use std::time::{Duration, Instant};

/// How much of a browser's sound within [`WINDOW`] says that the script is silent.
pub(super) const SILENT_AFTER: Duration = Duration::from_secs(15);
/// How much of it has the user told, while a rate mode is in effect.
pub(super) const TELL_AFTER: Duration = Duration::from_secs(5);
/// The sound that counts is this recent.
pub(super) const WINDOW: Duration = Duration::from_secs(30);
/// How long after the server came up nothing is judged: a script that found no CrossFX looks for
/// it again up to 15 s later.
pub(super) const FIRST_QUESTION: Duration = Duration::from_secs(20);

/// The time between two questions where it is not known: a paused player's.
const USUAL_GAP: Duration = Duration::from_secs(5);
/// A longer silence than this between two questions is a script that was away, not a slow one.
const LONGEST_GAP: Duration = Duration::from_secs(70);

/// What a step is judged on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Facts {
    /// The server listens without trouble, and the speed modes are shown.
    pub(super) listening: bool,
    /// How many questions the server has had, and how long ago the last came.
    pub(super) questions: u64,
    pub(super) last: Duration,
    /// A script has connected before.
    pub(super) seen: bool,
    /// Something in effect needs the script: a mode, or in Normal the reverb or a rule for a site.
    pub(super) needs_script: bool,
}

/// What a step came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Step {
    /// Ask the engine to look for a browser that can be heard, or to stop.
    pub(super) watch: Option<bool>,
    /// Tell the user now.
    pub(super) tell: bool,
    /// A script answered, or nothing is judged any more: what was said of its silence is over.
    pub(super) over: bool,
}

/// See the module's notes.
#[derive(Debug)]
pub(super) struct ScriptWatch {
    /// The latest time it was given: an earlier one is taken as this.
    latest: Option<Instant>,
    /// Since when the server listens.
    listening: Option<Instant>,
    /// The questions counted so far, the last one's time, and the usual time between two.
    questions: u64,
    last: Option<Instant>,
    gap: Duration,
    /// The engine looks.
    watching: bool,
    /// A browser can be heard since, and the spans before.
    audible: Option<Instant>,
    heard: Vec<(Instant, Instant)>,
    silent: bool,
    /// The user is to be told of a silent script: a mode was chosen since the last time.
    tell: bool,
}

impl Default for ScriptWatch {
    fn default() -> Self {
        Self {
            latest: None,
            listening: None,
            questions: 0,
            last: None,
            gap: USUAL_GAP,
            watching: false,
            audible: None,
            heard: Vec::new(),
            silent: false,
            // A mode remembered from the last run counts as chosen.
            tell: true,
        }
    }
}

impl ScriptWatch {
    /// The script does not answer.
    pub(super) const fn silent(&self) -> bool {
        self.silent
    }

    /// Whether the next question is to be heard of at once.
    pub(super) const fn waits_for_a_question(&self) -> bool {
        self.watching || self.silent
    }

    /// The user chose a mode, or added what else needs the script.
    pub(super) const fn mode_chosen(&mut self) {
        self.tell = true;
    }

    fn no_earlier(&mut self, now: Instant) -> Instant {
        let now = self.latest.map_or(now, |latest| latest.max(now));
        self.latest = Some(now);
        now
    }

    /// The engine's word on whether a browser can be heard.
    pub(super) fn audible(&mut self, audible: bool, now: Instant) {
        let now = self.no_earlier(now);
        if !self.watching {
            return;
        }
        if audible {
            self.audible.get_or_insert(now);
        } else if let Some(since) = self.audible.take() {
            self.heard.push((since, now));
        }
    }

    /// The sound heard within the window that ends at `now`.
    fn sound(&self, now: Instant) -> Duration {
        let spans = self.heard.iter().copied();
        spans
            .chain(self.audible.map(|since| (since, now)))
            .map(|(from, to)| {
                let old = now.saturating_duration_since(from).saturating_sub(WINDOW);
                to.saturating_duration_since(from).saturating_sub(old)
            })
            .sum()
    }

    fn forget_the_sound(&mut self) {
        self.audible = None;
        self.heard.clear();
    }

    /// When the script has missed its next question, if it is to be judged at all.
    fn quiet_from(&self) -> Option<Instant> {
        let first = self.listening? + FIRST_QUESTION;
        Some(match self.last {
            // Half as long again as it usually takes, and a second for the way.
            Some(last) => last + self.gap + self.gap / 2 + Duration::from_secs(1),
            None => first,
        })
    }

    /// Judge `facts` at `now`.
    pub(super) fn step(&mut self, facts: Facts, now: Instant) -> Step {
        let now = self.no_earlier(now);
        let mut over = false;
        if !facts.listening {
            let over = self.waits_for_a_question();
            let watch = self.watching.then_some(false);
            *self = Self {
                tell: self.tell,
                latest: self.latest,
                ..Self::default()
            };
            return Step {
                watch,
                over,
                ..Step::default()
            };
        }
        if self.listening.is_none() {
            self.listening = Some(now);
            self.questions = 0;
        }
        if facts.questions > self.questions {
            let count = u32::try_from(facts.questions - self.questions).unwrap_or(u32::MAX);
            self.questions = facts.questions;
            let before = self.last;
            let at = now.checked_sub(facts.last).unwrap_or(now);
            let at = before.map_or(at, |before| at.max(before));
            let gap = before.map(|before| at.saturating_duration_since(before) / count);
            self.gap = gap.filter(|gap| *gap <= LONGEST_GAP).unwrap_or(USUAL_GAP);
            self.last = Some(at);
            over = self.waits_for_a_question();
            self.silent = false;
            self.forget_the_sound();
        }
        let quiet = self.quiet_from().is_some_and(|from| now >= from);
        let watching = quiet && (facts.seen || facts.needs_script);
        let watch = (watching != self.watching).then_some(watching);
        self.watching = watching;
        if !watching {
            self.forget_the_sound();
            return Step {
                watch,
                over,
                ..Step::default()
            };
        }
        self.heard
            .retain(|(_, to)| now.saturating_duration_since(*to) < WINDOW);
        let sound = self.sound(now);
        // One that never connected has its own word for it.
        self.silent |= facts.seen && sound >= SILENT_AFTER;
        let tell = self.tell && facts.needs_script && sound >= TELL_AFTER;
        self.tell &= !tell;
        Step { watch, tell, over }
    }

    /// When the next step is due, with nothing new to judge: the script's next question missed, or
    /// enough of a browser's sound if it goes on.
    pub(super) fn deadline(&self, facts: Facts, now: Instant) -> Option<Instant> {
        if !facts.listening || !(facts.seen || facts.needs_script) {
            return None;
        }
        if !self.watching {
            return self.quiet_from();
        }
        self.audible?;
        let now = self.latest.map_or(now, |latest| latest.max(now));
        let sound = self.sound(now);
        [
            (self.tell && facts.needs_script).then_some(TELL_AFTER),
            (facts.seen && !self.silent).then_some(SILENT_AFTER),
        ]
        .into_iter()
        .flatten()
        .map(|enough| now + enough.saturating_sub(sound).max(Duration::from_millis(200)))
        .min()
    }
}

#[cfg(test)]
mod tests;
