//! The devices a lane was on that went by themselves, and get it back.
//!
//! A monitor that sleeps, a dock that is undocked, a USB or Bluetooth headset switched off: the
//! lane moves on, and when the device can be heard again, however long that took and whatever its
//! kind, the lane goes back to it. Unless, since it went:
//!
//! * the user picked another device ([`Preference::picked`]), or the desktop's pick moved the lane;
//! * a device that ranks above it arrived.
//!
//! The list is a stack, the device the lane was on first at the bottom. Off the monitor onto the
//! dock's headset, and off that onto the speakers: whichever comes back first gets the lane, and
//! the monitor takes it from the headset, never the headset from the monitor.
//!
//! A device coming back is no arrival: neither one of the stack, nor one that went around the same
//! time as the device waited for ([`Away::with`], [`TOGETHER`]). A dock takes its headset and its
//! monitor away one after the other, in either order, and brings the headset back seconds before the
//! monitor; and the headset was there, passed over, while the lane was on the monitor.
//!
//! A device that is back but does not open must not keep the lane silent: the lane stays where it
//! plays, and the device is tried again later ([`Preference::refused`]).
//!
//! Without a ranking the original's rules do most of this already: the user's pick is theirs
//! whenever it is there (rule 4), and a device that comes back counts as just added (rule 5). The
//! stack only decides there which of several back at once was the lane's.

use std::time::{Duration, Instant};

use super::{DeviceInfo, Preference, SelectionMemory, find};

/// How long before or after a device another may have gone and still have gone with it. The runs of
/// the rules are what is compared, and one may come a wait for the device later (up to 5 s).
const TOGETHER: Duration = Duration::from_secs(15);

/// When a device that came back and did not open is tried again, in seconds after each refusal in a
/// row. Every try interrupts the sound for a moment, so there are few.
const TRY_AGAIN: [u64; 5] = [2, 4, 8, 15, 30];

/// A device a lane was on that went by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Away {
    /// Its `node.name`.
    pub name: String,
    /// When the rules found it gone.
    at: Instant,
    /// What else went around then ([`TOGETHER`]): back, it is no arrival.
    with: Vec<String>,
    /// How many times in a row it was back and did not open.
    refusals: usize,
    /// It did not open: the lane does not go back to it now.
    rest: Option<Rest>,
}

/// How long a device that did not open is left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rest {
    Until(Instant),
    /// Refused after every try of [`TRY_AGAIN`]: until it goes and comes back, or the user or a
    /// wake has everything tried again.
    UntilItGoes,
}

/// A device that went a moment ago.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gone {
    name: String,
    at: Instant,
}

impl Preference {
    /// The user, or the desktop, picked `name`: no other device gets the lane back any more.
    pub fn picked(&mut self, name: &str) {
        self.away.retain(|away| away.name == name);
    }

    /// `ranking` is about to replace the one in force: a device it leaves out was forgotten by the
    /// user, from the list, and gets nothing back. An empty one only steps aside.
    pub fn forget_unranked(&mut self, ranking: &[String]) {
        let Self {
            away,
            ranking: before,
            ..
        } = self;
        if !ranking.is_empty() {
            away.retain(|away| ranking.contains(&away.name) || !before.contains(&away.name));
        }
    }

    /// Whether `name` is a device of the lane's that went by itself.
    #[must_use]
    pub fn is_away(&self, name: &str) -> bool {
        self.away.iter().any(|away| away.name == name)
    }

    /// `name`, back and chosen, did not open. Whether it is a device the lane goes back to, and the
    /// lane can do without it: the rules pass it over from now on, and choose the device the lane
    /// was on before the try. It is tried again after a while ([`Self::rested`]).
    pub fn refused(&mut self, name: &str, memory: &SelectionMemory, now: Instant) -> bool {
        if !self.awaited(memory).any(|away| away.name == name) {
            return false;
        }
        for away in self.away.iter_mut().filter(|away| away.name == name) {
            away.rest = Some(match TRY_AGAIN.get(away.refusals) {
                Some(&seconds) => Rest::Until(now + Duration::from_secs(seconds)),
                None => Rest::UntilItGoes,
            });
            away.refusals += 1;
        }
        true
    }

    /// Whether a device that did not open may be tried again now: the rules are to run.
    pub fn rested(&mut self, now: Instant) -> bool {
        let mut due = false;
        for away in &mut self.away {
            if matches!(away.rest, Some(Rest::Until(until)) if now >= until) {
                away.rest = None;
                due = true;
            }
        }
        due
    }

    /// Every device that did not open is tried afresh: the user asked, or the system woke.
    pub fn try_refused(&mut self) {
        for away in &mut self.away {
            away.rest = None;
            away.refusals = 0;
        }
    }

    /// The system slept for `time`, if the clock ran on meanwhile: what went just before the sleep
    /// and what went during it went together.
    pub fn slept(&mut self, time: Duration) {
        for at in (self.away.iter_mut().map(|away| &mut away.at))
            .chain(self.gone.iter_mut().map(|gone| &mut gone.at))
        {
            *at += time;
        }
    }

    /// The devices the lane would go back to from the one it is on, first choice first.
    pub fn awaited<'s>(&'s self, memory: &SelectionMemory) -> impl Iterator<Item = &'s Away> {
        self.away
            .iter()
            .take_while(|away| away.name != memory.most_recent_playback)
            // A ranking that has just come into force keeps the user's own pick and nothing else.
            .filter(|away| !self.start_over || away.name == memory.user_selected)
            .filter(|away| away.rest.is_none())
    }

    /// The device that gets the lane back now: the first awaited that can be heard, and that no
    /// device arriving in this very run overtakes.
    pub(super) fn returning<'d>(
        &self,
        real: &[&'d DeviceInfo],
        memory: &SelectionMemory,
        previous_names: &[String],
    ) -> Option<&'d DeviceInfo> {
        self.awaited(memory).find_map(|away| {
            let device = find(real, &away.name)?;
            (device.available && !self.is_overtaken(away, real, previous_names)).then_some(device)
        })
    }

    /// Whether a device that ranks above `away` arrived, rather than came back, since the last run.
    fn is_overtaken(&self, away: &Away, real: &[&DeviceInfo], previous_names: &[String]) -> bool {
        !self.ranking.is_empty()
            && !previous_names.is_empty()
            && real.iter().any(|device| {
                !previous_names.contains(&device.name)
                    && !away.with.contains(&device.name)
                    && !self.is_away(&device.name)
                    && self.rank(&device.name) < self.rank(&away.name)
            })
    }

    /// Keep what went lately, and with which device of the lane's.
    fn note_gone(&mut self, real: &[&DeviceInfo], previous_names: &[String], now: Instant) {
        self.gone
            .retain(|gone| now <= gone.at + TOGETHER && find(real, &gone.name).is_none());
        for name in previous_names {
            if find(real, name).is_none() && !self.gone.iter().any(|gone| gone.name == *name) {
                self.gone.push(Gone {
                    name: name.clone(),
                    at: now,
                });
            }
        }
        for away in &mut self.away {
            for gone in &self.gone {
                if gone.name != away.name
                    && gone.at <= away.at + TOGETHER
                    && !away.with.contains(&gone.name)
                {
                    away.with.push(gone.name.clone());
                }
            }
        }
    }
}

/// After a run of a lane's rules: keep [`Preference::away`] up to what the run saw. `real` is what
/// it chose among ([`super::candidates`]), `previous_names` the snapshot it was given, and `memory`
/// and `preference` are as it had them, its choice not committed and what it spends not yet spent.
///
/// An entry goes only once the lane is committed to its device, so that a device whose stream
/// failed to start is chosen again on the retry.
///
/// `now` is when the run was made.
pub fn note_away(
    preference: &mut Preference,
    memory: &SelectionMemory,
    real: &[&DeviceInfo],
    previous_names: &[String],
    now: Instant,
) {
    if preference.start_over {
        preference.picked(&memory.user_selected);
    }
    if preference.ranking.is_empty() {
        if find(real, &memory.user_selected).is_some() {
            // Rule 4: the lane is the pick's for as long as it is there.
            preference.away.clear();
            return;
        }
    } else {
        let overtaken: Vec<bool> = preference
            .away
            .iter()
            .map(|away| preference.is_overtaken(away, real, previous_names))
            .collect();
        let mut overtaken = overtaken.into_iter();
        preference
            .away
            .retain(|_| !overtaken.next().unwrap_or(false));
    }
    for away in &mut preference.away {
        if find(real, &away.name).is_none() {
            // Gone again: back, it is tried afresh.
            away.rest = None;
            away.refusals = 0;
        }
    }
    preference.note_gone(real, previous_names, now);
    let current = memory.most_recent_playback.as_str();
    if current.is_empty() || (preference.fresh_pick && memory.user_selected != current) {
        // The user has just said where the lane goes: not back to this device, gone or not.
        return;
    }
    let at = preference.away.iter().position(|away| away.name == current);
    match (find(real, current).is_some(), at) {
        // The lane is back on it: nothing after it is awaited.
        (true, Some(at)) => preference.away.truncate(at),
        (true, None) => {}
        // It never left for another device, or went again before the rules next ran.
        (false, Some(at)) => preference.away.truncate(at + 1),
        (false, None) => {
            let with = preference
                .gone
                .iter()
                .map(|gone| gone.name.clone())
                .filter(|name| name != current)
                .collect();
            preference.away.push(Away {
                name: current.to_owned(),
                at: now,
                with,
                refusals: 0,
                rest: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;

    use crossfx_core::DeviceDirection;

    use super::super::{BluezFacts, ChannelMap, FormFactor, choose_device, commit};
    use super::*;

    fn device(name: &str) -> DeviceInfo {
        DeviceInfo {
            object_id: 0,
            object_serial: None,
            card_id: None,
            bluez_address: None,
            name: name.to_owned(),
            description: name.to_owned(),
            nick: name.to_owned(),
            channels: 2,
            rate: None,
            bluez_headset: false,
            bluez: BluezFacts::default(),
            positions: ChannelMap::default_for(2),
            form_factor: FormFactor::Unknown,
            direction: DeviceDirection::Output,
            profile_device: None,
            available: true,
            virtual_source: false,
        }
    }

    /// One lane, run the way both engines run it.
    #[derive(Default)]
    struct Lane {
        memory: SelectionMemory,
        preference: Preference,
        previous: Vec<String>,
        /// How long the lane has run.
        time: Duration,
    }

    /// When every lane of the tests began.
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);

    impl Lane {
        fn now(&self) -> Instant {
            *START + self.time
        }

        fn pass(&mut self, seconds: u64) {
            self.time += Duration::from_secs(seconds);
        }

        fn ranked(names: &[&str]) -> Self {
            Self {
                preference: Preference {
                    ranking: names.iter().map(|&name| name.to_owned()).collect(),
                    ..Preference::default()
                },
                ..Self::default()
            }
        }

        /// What the rules choose with `names` there; one after `~` is there but unheard.
        fn choose(&mut self, names: &[&str]) -> super::super::Selection {
            let devices: Vec<DeviceInfo> = names
                .iter()
                .map(|name| DeviceInfo {
                    available: !name.starts_with('~'),
                    ..device(name.trim_start_matches('~'))
                })
                .collect();
            let selection = choose_device(
                &devices,
                DeviceDirection::Output,
                "ours",
                Some("ours"),
                &self.previous,
                &self.memory,
                &self.preference,
            )
            .expect("a device");
            let real = super::super::candidates(&devices, DeviceDirection::Output, "ours");
            let now = self.now();
            note_away(
                &mut self.preference,
                &self.memory,
                &real,
                &self.previous,
                now,
            );
            self.previous = real.iter().map(|device| device.name.clone()).collect();
            self.preference.fresh_pick = false;
            self.preference.start_over = false;
            selection
        }

        fn run(&mut self, names: &[&str]) -> String {
            let selection = self.choose(names);
            commit(&mut self.memory, &selection);
            selection.target
        }

        fn pick(&mut self, name: &str) {
            self.memory.user_selected = name.to_owned();
            self.preference.fresh_pick = true;
            self.preference.picked(name);
        }
    }

    /// The monitor picked by hand, ranked below the speakers beside it.
    fn on_the_monitor() -> Lane {
        let mut lane = Lane::ranked(&["speakers", "headset", "monitor"]);
        assert_eq!(lane.run(&["speakers", "monitor"]), "speakers");
        lane.pick("monitor");
        assert_eq!(lane.run(&["speakers", "monitor"]), "monitor");
        lane
    }

    #[test]
    fn a_device_picked_by_hand_and_ranked_low_gets_its_lane_back() {
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers", "monitor"]), "monitor");
        // And again: nothing is used up.
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers", "monitor"]), "monitor");
        assert_eq!(lane.run(&["speakers", "monitor"]), "monitor");
        assert!(lane.preference.away.is_empty());
    }

    #[test]
    fn a_monitor_s_port_that_is_only_unheard_is_away_too() {
        // Linux: the node stays, its port says nothing is plugged in.
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers", "~monitor"]), "speakers");
        assert_eq!(lane.run(&["speakers", "~monitor"]), "speakers");
        // With nothing heard at all the lane stays where it is.
        assert_eq!(lane.run(&["~speakers", "~monitor"]), "speakers");
        assert_eq!(lane.run(&["speakers", "monitor"]), "monitor");
    }

    #[test]
    fn another_pick_meanwhile_keeps_the_lane() {
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers", "headset"]), "speakers");
        lane.pick("headset");
        assert_eq!(lane.run(&["speakers", "headset"]), "headset");
        assert_eq!(lane.run(&["speakers", "headset", "monitor"]), "headset");
        // The device the lane is on already counts as a pick as well.
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers"]), "speakers");
        lane.preference.picked("speakers");
        assert_eq!(lane.run(&["speakers", "monitor"]), "speakers");
    }

    #[test]
    fn a_pick_made_before_the_rules_saw_the_device_go_keeps_the_lane_too() {
        let mut lane = on_the_monitor();
        lane.pick("speakers");
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers", "monitor"]), "speakers");
    }

    #[test]
    fn a_pick_of_a_device_that_is_not_there_is_still_not_waited_for() {
        let mut lane = Lane::ranked(&["speakers", "monitor"]);
        assert_eq!(lane.run(&["speakers"]), "speakers");
        lane.pick("monitor");
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers", "monitor"]), "speakers");
    }

    #[test]
    fn a_better_ranked_arrival_meanwhile_keeps_the_lane() {
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers"]), "speakers");
        // The headset ranks below the speakers and above the monitor.
        assert_eq!(lane.run(&["speakers", "headset"]), "speakers");
        assert_eq!(lane.run(&["speakers", "headset", "monitor"]), "speakers");
        // In the same run as the return too: the arrival calls the return off, and ranked below the
        // speakers takes nothing from them itself.
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers", "headset", "monitor"]), "speakers");
        assert_eq!(lane.run(&["speakers", "headset", "monitor"]), "speakers");
        // Ranked above them, it does.
        let mut lane = Lane::ranked(&["headset", "speakers", "monitor"]);
        lane.run(&["speakers", "monitor"]);
        lane.pick("monitor");
        lane.run(&["speakers", "monitor"]);
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers", "headset", "monitor"]), "headset");
    }

    #[test]
    fn a_device_forgotten_while_it_is_away_does_not_have_the_lane_back() {
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers"]), "speakers");
        let ranking = vec!["speakers".to_owned(), "headset".to_owned()];
        lane.preference.forget_unranked(&ranking);
        lane.preference.ranking = ranking;
        assert_eq!(lane.run(&["speakers", "monitor"]), "speakers");
    }

    #[test]
    fn a_worse_ranked_arrival_meanwhile_does_not() {
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers", "unknown"]), "speakers");
        assert_eq!(lane.run(&["speakers", "unknown", "monitor"]), "monitor");
    }

    #[test]
    fn of_two_away_at_once_either_comes_back_and_the_first_has_the_last_word() {
        let away = || {
            let mut lane = Lane::ranked(&["headset", "speakers", "monitor"]);
            assert_eq!(lane.run(&["headset", "speakers", "monitor"]), "headset");
            lane.pick("monitor");
            assert_eq!(lane.run(&["headset", "speakers", "monitor"]), "monitor");
            assert_eq!(lane.run(&["headset", "speakers"]), "headset");
            assert_eq!(lane.run(&["speakers"]), "speakers");
            lane
        };
        // The dock's headset first, though it ranks above the monitor: it came back, as the
        // monitor does.
        let mut lane = away();
        assert_eq!(lane.run(&["headset", "speakers"]), "headset");
        assert_eq!(lane.run(&["headset", "speakers", "monitor"]), "monitor");
        // Both at once.
        let mut lane = away();
        assert_eq!(lane.run(&["headset", "speakers", "monitor"]), "monitor");
    }

    #[test]
    fn what_went_with_the_device_is_no_arrival_when_it_comes_back_first() {
        let mut lane = Lane::ranked(&["headset", "speakers", "monitor"]);
        lane.run(&["headset", "speakers", "monitor"]);
        lane.pick("monitor");
        assert_eq!(lane.run(&["headset", "speakers", "monitor"]), "monitor");
        // Undocked, both in one run; docked again, the headset first.
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["headset", "speakers"]), "headset");
        assert_eq!(lane.run(&["headset", "speakers", "monitor"]), "monitor");
    }

    #[test]
    fn what_went_a_run_before_or_after_the_device_went_with_it() {
        // A dock's two outputs go one event apart. The headset ranks above the monitor.
        for (first, second) in [
            (["speakers", "monitor"], 1),
            // The monitor first: the lane is on the speakers by then.
            (["speakers", "headset"], 1),
            (["speakers", "monitor"], 30),
        ] {
            let mut lane = Lane::ranked(&["speakers", "headset", "monitor"]);
            lane.run(&["speakers", "headset", "monitor"]);
            lane.pick("monitor");
            assert_eq!(lane.run(&["speakers", "headset", "monitor"]), "monitor");
            lane.pass(60);
            lane.run(&first);
            lane.pass(second);
            assert_eq!(lane.run(&["speakers"]), "speakers");
            lane.pass(3600);
            assert_eq!(lane.run(&["speakers", "headset"]), "speakers");
            lane.pass(2);
            let last = lane.run(&["speakers", "headset", "monitor"]);
            if second == 30 {
                assert_eq!(last, "speakers", "pulled by itself, half a minute before");
            } else {
                assert_eq!(last, "monitor", "{first:?}");
            }
        }
        // The lane on the dock's headset, ranked last; the monitor, passed over, goes after it.
        let mut lane = Lane::ranked(&["speakers", "monitor", "headset"]);
        lane.run(&["speakers", "headset", "monitor"]);
        lane.pick("headset");
        lane.run(&["speakers", "headset", "monitor"]);
        assert_eq!(lane.run(&["speakers", "monitor"]), "speakers");
        lane.pass(1);
        assert_eq!(lane.run(&["speakers"]), "speakers");
        lane.pass(60);
        assert_eq!(lane.run(&["speakers", "monitor"]), "speakers");
        assert_eq!(lane.run(&["speakers", "headset", "monitor"]), "headset");
    }

    #[test]
    fn a_night_s_sleep_between_the_two_does_not_part_them() {
        let mut lane = Lane::ranked(&["speakers", "headset", "monitor"]);
        lane.run(&["speakers", "headset", "monitor"]);
        lane.pick("monitor");
        lane.run(&["speakers", "headset", "monitor"]);
        // Undocked and put to sleep at once: the monitor is found gone after the wake.
        assert_eq!(lane.run(&["speakers", "monitor"]), "monitor");
        lane.pass(8 * 3600);
        lane.preference.slept(Duration::from_secs(8 * 3600));
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["speakers", "headset"]), "speakers");
        assert_eq!(lane.run(&["speakers", "headset", "monitor"]), "monitor");
    }

    #[test]
    fn a_device_back_that_does_not_open_is_passed_over_for_a_while() {
        let both = ["speakers", "monitor"];
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers"]), "speakers");
        for seconds in TRY_AGAIN {
            assert_eq!(lane.choose(&both).target, "monitor");
            let now = lane.now();
            assert!(lane.preference.refused("monitor", &lane.memory, now));
            assert_eq!(lane.run(&both), "speakers");
            lane.pass(seconds - 1);
            let now = lane.now();
            assert!(!lane.preference.rested(now));
            assert_eq!(lane.run(&both), "speakers");
            lane.pass(1);
            let now = lane.now();
            assert!(lane.preference.rested(now) && !lane.preference.rested(now));
        }
        assert_eq!(lane.choose(&both).target, "monitor");
        let now = lane.now();
        assert!(lane.preference.refused("monitor", &lane.memory, now));
        lane.pass(3600);
        let now = lane.now();
        assert!(!lane.preference.rested(now), "enough");
        assert_eq!(lane.run(&both), "speakers");
        // Gone and back, it is tried again; and the lane's own device is nobody's to pass over.
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&both), "monitor");
        assert!(!lane.preference.refused("monitor", &lane.memory, now));
    }

    #[test]
    fn a_return_whose_stream_failed_is_chosen_again() {
        let mut lane = on_the_monitor();
        assert_eq!(lane.run(&["speakers"]), "speakers");
        // Chosen, and not committed.
        assert_eq!(lane.choose(&["speakers", "monitor"]).target, "monitor");
        assert_eq!(lane.choose(&["speakers", "monitor"]).target, "monitor");
    }

    #[test]
    fn a_ranking_coming_into_force_keeps_only_the_user_s_own_pick_away() {
        for picked in [false, true] {
            let mut lane = Lane::default();
            lane.memory.original_default = "monitor".to_owned();
            lane.memory.most_recent_default = "monitor".to_owned();
            lane.memory.most_recent_playback = "monitor".to_owned();
            if picked {
                lane.memory.user_selected = "monitor".to_owned();
            }
            assert_eq!(lane.run(&["speakers"]), "speakers");
            lane.preference.ranking = vec!["speakers".to_owned(), "monitor".to_owned()];
            lane.preference.start_over = true;
            assert_eq!(lane.run(&["speakers"]), "speakers");
            let expected = if picked { "monitor" } else { "speakers" };
            assert_eq!(lane.run(&["speakers", "monitor"]), expected);
        }
    }

    #[test]
    fn with_no_ranking_the_lane_s_own_device_is_the_one_of_several_back_at_once() {
        let mut lane = Lane::default();
        lane.memory.original_default = "monitor".to_owned();
        lane.memory.most_recent_default = "monitor".to_owned();
        lane.memory.most_recent_playback = "monitor".to_owned();
        assert_eq!(lane.run(&["headset", "monitor", "speakers"]), "monitor");
        assert_eq!(lane.run(&["speakers"]), "speakers");
        assert_eq!(lane.run(&["headset", "monitor", "speakers"]), "monitor");
        // One device just added takes the lane as ever, rule 5, and the user's pick beats all.
        assert_eq!(lane.run(&["monitor", "speakers", "new"]), "new");
        assert_eq!(lane.run(&["monitor", "speakers"]), "monitor");
        lane.pick("speakers");
        assert_eq!(lane.run(&["monitor", "speakers", "new"]), "speakers");
        assert!(lane.preference.away.is_empty());
    }
}
