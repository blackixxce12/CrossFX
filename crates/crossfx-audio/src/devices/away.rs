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
//! A device coming back is no arrival: neither one of the stack, nor one that went in the same run
//! of the rules as the device waited for ([`Away::with`]). A dock brings its headset back seconds
//! before its monitor, and the headset was there, passed over, while the lane was on the monitor.
//!
//! Without a ranking the original's rules do most of this already: the user's pick is theirs
//! whenever it is there (rule 4), and a device that comes back counts as just added (rule 5). The
//! stack only decides there which of several back at once was the lane's.

use super::{DeviceInfo, Preference, SelectionMemory, find};

/// A device a lane was on that went by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Away {
    /// Its `node.name`.
    pub name: String,
    /// What else went in the same run of the rules: back, it is no arrival.
    pub with: Vec<String>,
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

    /// The devices the lane would go back to from the one it is on, first choice first.
    pub fn awaited<'s>(&'s self, memory: &SelectionMemory) -> impl Iterator<Item = &'s Away> {
        self.away
            .iter()
            .take_while(|away| away.name != memory.most_recent_playback)
            // A ranking that has just come into force keeps the user's own pick and nothing else.
            .filter(|away| !self.start_over || away.name == memory.user_selected)
    }

    /// The device that gets the lane back now: the first awaited that can be heard.
    pub(super) fn returning<'s, 'd>(
        &'s self,
        real: &[&'d DeviceInfo],
        memory: &SelectionMemory,
    ) -> Option<(&'s Away, &'d DeviceInfo)> {
        self.awaited(memory).find_map(|away| {
            let device = find(real, &away.name)?;
            device.available.then_some((away, device))
        })
    }

    /// Whether `device` arrived, rather than came back, while `away` was away.
    pub(super) fn arrived(
        &self,
        device: &DeviceInfo,
        away: &Away,
        previous_names: &[String],
    ) -> bool {
        !previous_names.is_empty()
            && !previous_names.contains(&device.name)
            && !away.with.contains(&device.name)
            && !self.is_away(&device.name)
    }
}

/// After a run of a lane's rules: keep [`Preference::away`] up to what the run saw. `real` is what
/// it chose among ([`super::candidates`]), `previous_names` the snapshot it was given, and `memory`
/// and `preference` are as it had them, its choice not committed and what it spends not yet spent.
///
/// An entry goes only once the lane is committed to its device, so that a device whose stream
/// failed to start is chosen again on the retry.
pub fn note_away(
    preference: &mut Preference,
    memory: &SelectionMemory,
    real: &[&DeviceInfo],
    previous_names: &[String],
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
            .map(|away| {
                real.iter().any(|device| {
                    preference.arrived(device, away, previous_names)
                        && preference.rank(&device.name) < preference.rank(&away.name)
                })
            })
            .collect();
        let mut overtaken = overtaken.into_iter();
        preference
            .away
            .retain(|_| !overtaken.next().unwrap_or(false));
    }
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
            let with = previous_names
                .iter()
                .filter(|name| *name != current && find(real, name).is_none())
                .cloned()
                .collect();
            preference.away.push(Away {
                name: current.to_owned(),
                with,
            });
        }
    }
}

#[cfg(test)]
mod tests {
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
        }
    }

    /// One lane, run the way both engines run it.
    #[derive(Default)]
    struct Lane {
        memory: SelectionMemory,
        preference: Preference,
        previous: Vec<String>,
    }

    impl Lane {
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
            note_away(&mut self.preference, &self.memory, &real, &self.previous);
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
        // In the same run as the return too.
        let mut lane = on_the_monitor();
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
