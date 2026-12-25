//! The virtual cable's names (`crossfx_core::cable_names`): when the engine has them given and put
//! back. What is written, and where, is `crossfx_policy::cable`'s.
//!
//! Nothing is done before the application has said what the user wants
//! ([`UiToAudio::SetCableNames`](crossfx_core::UiToAudio::SetCableNames)), and then once for every
//! state of the switches, the lanes and the endpoints: a refusal is not tried again until one of
//! them changes or the message comes again.

use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::{Entry, InputPath, InputReason};
use crossfx_core::cable_names::{self, CableNames, Journal, Lanes, Stand, Wish};
use crossfx_core::messages::AudioToUi;

// Virtual Audio Cable's lines are the user's to name in its own control panel, and are paired by
// those names: CrossFX names VB-Audio's cables alone.
use super::endpoints::{self, Endpoint, VirtualDevice, VirtualKind, is_vb_audio};
use super::{Engine, Lane, System};

/// What the names were last looked at for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    lanes: Lanes,
    /// The cables' endpoints: ID, name, adapter.
    endpoints: Vec<(String, String, String)>,
}

/// The engine's part of the names.
#[derive(Debug, Default)]
pub(super) struct Naming {
    wish: Option<Wish>,
    seen: Option<Seen>,
    told: CableNames,
}

impl Naming {
    /// The user's word, in this run for the first time or anew.
    pub(super) fn wish(&mut self, wish: Wish) {
        self.wish = Some(wish);
        self.seen = None;
    }
}

impl<S: System> Engine<S> {
    /// How the speakers' lane stands to VB-Audio's cables. Not on one is [`Stand::Unused`] only
    /// where the sound mode that runs is another: a lane that is switched off, still coming up or
    /// without its device in the cable mode is on its way back.
    fn output_stand(&self) -> Stand {
        match self.mode.as_ref().and_then(|mode| mode.effective) {
            Some(Entry::Apo | Entry::FxsoundCrossfx | Entry::FxsoundOther) => Stand::Unused,
            Some(Entry::Cable) | None => {
                on(&self.lanes.output, |device| Some(device.render.clone()))
            }
        }
    }

    /// Likewise the microphone's. Its lane starts detached at every start and is switched on once
    /// the application has seen the device, so that "off" is no word of what the user wants; the
    /// APO's path is, and so is a cable that is the speakers' or the user's own, whose way out
    /// gives the PC's sound.
    fn input_stand(&self) -> Stand {
        let Some(path) = self.capture_path.as_ref().map(|path| path.resolution.path) else {
            return Stand::Unknown;
        };
        if self.input_uses_capture_rules() {
            return Stand::Unused;
        }
        match path {
            InputPath::None(InputReason::CableInUse | InputReason::NeedsSecondCable) => {
                Stand::Unused
            }
            _ => on(&self.lanes.input, |device| device.capture.clone()),
        }
    }

    /// Have the cable's names follow the switches and the lanes, and tell the application how they
    /// stand. The last thing after the lanes' rules, so that they are named by where they are.
    pub(super) fn follow_cable_names(&mut self) {
        let Some(wish) = self.naming.wish else {
            return;
        };
        // The names are the PC's: they follow the CrossFX in front of the user, or two sessions with
        // two sound modes would each undo the other's.
        if self.endpoint_retry.is_some() || self.asleep_since.is_some() || !self.console {
            return;
        }
        let seen = Seen {
            lanes: Lanes {
                output: self.output_stand(),
                input: self.input_stand(),
            },
            endpoints: self
                .endpoints
                .iter()
                .filter(|endpoint| endpoint.virtual_kind().is_some_and(is_vb_audio))
                .map(|endpoint| {
                    (
                        endpoint.id.clone(),
                        endpoint.description.clone(),
                        endpoint.interface_name.clone(),
                    )
                })
                .collect(),
        };
        if self.naming.seen.as_ref() == Some(&seen) {
            return;
        }
        let names = if seen.endpoints.is_empty() {
            CableNames::default()
        } else {
            self.system.name_cable(&seen.lanes, wish)
        };
        // Windows tells of a changed name by a property the engine does not listen to: whether the
        // list is out of date is asked of the names themselves.
        let stale = names.sides.iter().any(|side| {
            self.endpoints.iter().any(|endpoint| {
                endpoint.id == side.id && endpoint.description != side.name
                    || endpoint.id == side.id && endpoint.interface_name != side.adapter
            })
        });
        self.devices_dirty |= stale;
        self.naming.seen = Some(seen);
        if names != self.naming.told {
            self.naming.told = names.clone();
            self.notify(AudioToUi::CableNames(names));
        }
    }
}

/// The endpoint of VB-Audio's cable `lane` is on, by `side`, while it is on.
fn on(lane: &Lane, side: impl FnOnce(&VirtualDevice) -> Option<String>) -> Stand {
    lane.virtual_device
        .as_ref()
        .filter(|device| lane.enabled && is_vb_audio(device.kind))
        .and_then(side)
        .map_or(Stand::Unknown, Stand::On)
}

/// Put back every name CrossFX gave the virtual cable, as this user and on this thread: the
/// uninstall's (`crossfx.exe --uninstalling`). What it did and could not do is in the log.
pub fn restore() {
    let _apartment = match super::com::Apartment::join() {
        Ok(apartment) => apartment,
        Err(error) => {
            log::warn!("the virtual cable's names: {error}");
            return;
        }
    };
    let outcome = crossfx_policy::cable::restore();
    if outcome.changes.is_empty() && outcome.refused.is_none() {
        log::info!("the virtual cable has no name of CrossFX's");
    }
}

/// Give the endpoints CrossFX renamed the names they had ([`Endpoint::name_was`],
/// [`Endpoint::adapter_was`]): what a cable is recognised, paired and put in order by. The journals
/// say them, and are read only while some endpoint is on no hardware's bus. Where neither has a
/// word of a name of CrossFX's — a journal lost, another account of this PC — VB-CABLE's own stands
/// in, so that its lane does not leave it for that.
pub(super) fn recognise(endpoints: &mut [Endpoint]) {
    recognise_by(endpoints, || {
        [
            crossfx_policy::cable::users_journal().unwrap_or_default(),
            crossfx_policy::cable::elevated_journal(),
        ]
    });
}

fn recognise_by(endpoints: &mut [Endpoint], journals: impl FnOnce() -> [Journal; 2]) {
    if endpoints.iter().all(Endpoint::on_hardware_bus) {
        return;
    }
    let journals = journals();
    for endpoint in endpoints.iter_mut().filter(|e| !e.on_hardware_bus()) {
        let recorded = |of: fn(&Journal, &str) -> Option<String>| {
            journals
                .iter()
                .find_map(|journal| of(journal, &endpoint.id))
        };
        let name = recorded(|journal, id| journal.name_of(id).map(str::to_owned));
        let adapter = recorded(|journal, id| journal.adapter_of(id).map(str::to_owned));
        endpoint.name_was = name;
        // One that stands there is the best word of itself: Windows numbers it.
        endpoint.adapter_was =
            adapter.filter(|_| cable_names::vb_audio(&endpoint.interface_name).is_none());
    }
    let unrecorded: Vec<(usize, Option<String>, Option<String>)> = endpoints
        .iter()
        .enumerate()
        .filter(|(_, endpoint)| endpoint.virtual_kind() == Some(VirtualKind::VbCable))
        .map(|(at, endpoint)| {
            let of_its_cable = |other: &&Endpoint| {
                other.id != endpoint.id && endpoints::one_cable(endpoint, other) == Some(true)
            };
            // The rest of the cable may still have the adapter's name.
            let adapter = cable_names::vb_audio(endpoint.adapter())
                .is_none()
                .then(|| {
                    endpoints
                        .iter()
                        .filter(of_its_cable)
                        .find(|other| cable_names::vb_audio(other.adapter()).is_some())
                        .map(|other| other.adapter().to_owned())
                })
                .flatten();
            let nameless =
                endpoint.name_was.is_none() && cable_names::is_our_name(&endpoint.description);
            let name = nameless.then(|| {
                let others = endpoints
                    .iter()
                    .filter(of_its_cable)
                    .filter(|other| other.direction == DeviceDirection::Output);
                cable_names::factory_name(endpoint.direction, others.map(Endpoint::own_name))
                    .to_owned()
            });
            (at, name, adapter)
        })
        .collect();
    for (at, name, adapter) in unrecorded {
        if let Some(endpoint) = endpoints.get_mut(at) {
            endpoint.name_was = name.or(endpoint.name_was.take());
            endpoint.adapter_was = adapter.or(endpoint.adapter_was.take());
        }
    }
}

#[cfg(test)]
mod tests {
    use crossfx_core::cable_names::{Entry, INPUT, OUTPUT, What};

    use super::super::endpoints::{self, OutputKinds, Parent, tests as fixtures};
    use super::*;

    const ADAPTER: &str = "VB-Audio Virtual Cable";
    const ADAPTER_2: &str = "2- VB-Audio Virtual Cable";

    /// `endpoint` with its driver's devnode read.
    fn behind(endpoint: Endpoint, instance: &str) -> Endpoint {
        Endpoint {
            parent: Some(Parent {
                instance_id: instance.to_owned(),
                service: Some(cable_names::SERVICE.to_owned()),
                ..Parent::default()
            }),
            ..endpoint
        }
    }

    /// VB-CABLE with both its ways in and its way out, in the order Windows may list them.
    fn whole_cable() -> Vec<Endpoint> {
        let [cable_in, cable_out] = fixtures::cable();
        [cable_in, fixtures::cable_16ch(), cable_out]
            .map(|endpoint| behind(endpoint, r"ROOT\MEDIA\0001"))
            .to_vec()
    }

    /// A second one beside it, whose adapter Windows numbers.
    fn second_whole_cable() -> Vec<Endpoint> {
        whole_cable()
            .into_iter()
            .map(|endpoint| Endpoint {
                id: format!("{}-2", endpoint.id),
                friendly_name: endpoint.friendly_name.replace(ADAPTER, ADAPTER_2),
                interface_name: ADAPTER_2.to_owned(),
                ..behind(endpoint, r"ROOT\MEDIA\0002")
            })
            .collect()
    }

    /// `endpoint` called `name`, its adapter's name hidden or not, as Windows then lists it.
    fn called(endpoint: &Endpoint, name: &str, bare: bool) -> Endpoint {
        let adapter = if bare { "" } else { &endpoint.interface_name };
        Endpoint {
            friendly_name: cable_names::label(name, adapter),
            description: name.to_owned(),
            interface_name: adapter.to_owned(),
            ..endpoint.clone()
        }
    }

    /// The record of what `endpoint` was before CrossFX gave it `after`.
    fn record(endpoint: &Endpoint, after: &str, bare: bool) -> Vec<Entry> {
        let entry = |what, before: &str, after: &str| Entry {
            id: endpoint.id.clone(),
            what,
            before: before.to_owned(),
            after: after.to_owned(),
            done: true,
            users: false,
            guessed: false,
            installed: 0,
        };
        let mut entries = vec![entry(What::Name, &endpoint.description, after)];
        if bare {
            entries.push(entry(What::Adapter, &endpoint.interface_name, ""));
        }
        entries
    }

    type Chosen = (Option<String>, Option<(String, Option<String>)>);

    /// What the lanes stand on now, the speakers in the cable mode.
    fn chosen(endpoints: &[Endpoint]) -> Chosen {
        let plan = endpoints::plan(endpoints, OutputKinds::Cables, true, None, |_| false);
        (
            plan.output.map(|device| device.render),
            plan.input.map(|device| (device.render, device.capture)),
        )
    }

    /// What CrossFX 1.2.2 stood on among the same endpoints: kind, the whole name, ID; and for the
    /// microphone the first whose way out is not the speakers'.
    fn chosen_by_1_2_2(endpoints: &[Endpoint]) -> Chosen {
        let mut ways_in: Vec<&Endpoint> = endpoints
            .iter()
            .filter(|e| e.direction == DeviceDirection::Output && e.virtual_kind().is_some())
            .collect();
        ways_in.sort_by_key(|e| (e.virtual_kind(), e.label().to_owned(), e.id.clone()));
        let way_out = |of: &Endpoint| {
            endpoints
                .iter()
                .find(|e| {
                    e.direction == DeviceDirection::Input && e.interface_name == of.interface_name
                })
                .map(|e| e.id.clone())
        };
        let speakers = ways_in.first().copied();
        let taken = speakers.and_then(way_out);
        let microphone = ways_in.iter().find_map(|way_in| {
            let out = way_out(way_in).filter(|out| Some(out) != taken.as_ref())?;
            Some((way_in.id.clone(), Some(out)))
        });
        (speakers.map(|e| e.id.clone()), microphone)
    }

    /// The sets of cables an update from 1.2.2 can meet.
    fn sets() -> Vec<(&'static str, Vec<Endpoint>)> {
        let old = fixtures::cable().map(|e| behind(e, r"ROOT\MEDIA\0001"));
        let mut unread = whole_cable();
        unread.extend(second_whole_cable());
        for endpoint in &mut unread {
            endpoint.parent = None;
        }
        let two = [whole_cable(), second_whole_cable()].concat();
        // A name of the user's own from before is what 1.2.2 went by too.
        let mut own = two.clone();
        own[4] = called(&own[4], "Zoom", false);
        own[1] = called(&own[1], "Games", false);
        vec![
            ("one with 16ch", whole_cable()),
            ("one without 16ch", old.to_vec()),
            ("two with 16ch", two),
            ("two, their devnodes unread", unread),
            ("two, with names of the user's", own),
            (
                "one and a Cable A",
                [whole_cable(), fixtures::cable_a().to_vec()].concat(),
            ),
        ]
    }

    /// Each side a lane of `lanes` stands on called as CrossFX calls it, and the record of it.
    fn named(before: &[Endpoint], lanes: &Chosen, bare: bool) -> (Vec<Endpoint>, Journal) {
        let mut now = before.to_vec();
        let mut journal = Journal::default();
        let microphone = lanes.1.as_ref().and_then(|(_, out)| out.clone());
        for (id, name) in [(lanes.0.clone(), OUTPUT), (microphone, INPUT)] {
            let Some(at) = before.iter().position(|e| Some(&e.id) == id.as_ref()) else {
                continue;
            };
            now[at] = called(&before[at], name, bare);
            journal.entries.extend(record(&before[at], name, bare));
        }
        (now, journal)
    }

    #[test]
    fn an_update_from_1_2_2_and_the_names_move_no_lane() {
        for (set, before) in sets() {
            let expected = chosen_by_1_2_2(&before);
            assert!(expected.0.is_some(), "{set}");
            let mut updated = before.clone();
            recognise_by(&mut updated, || [Journal::default(), Journal::default()]);
            assert_eq!(chosen(&updated), expected, "{set}: just updated");
            for bare in [false, true] {
                // Cable A keeps its adapter's name whatever the switch says.
                let bare = bare
                    && before
                        .iter()
                        .all(|e| e.interface_name != "VB-Audio Cable A");
                let (now, journal) = named(&before, &expected, bare);
                for journals in [
                    [journal.clone(), Journal::default()],
                    [Journal::default(), journal.clone()],
                ] {
                    let mut now = now.clone();
                    recognise_by(&mut now, || journals);
                    assert_eq!(chosen(&now), expected, "{set}, bare: {bare}");
                }
                // The user calls the renamed way in their own name now.
                let mut theirs = now.clone();
                for endpoint in theirs.iter_mut().filter(|e| e.description == OUTPUT) {
                    *endpoint = called(endpoint, "Zz", false);
                }
                recognise_by(&mut theirs, || [journal, Journal::default()]);
                assert_eq!(chosen(&theirs), expected, "{set}, the user's name");
            }
        }
    }

    /// The journal lost, or another account's: "CrossFX Output" alone would sort after "CABLE
    /// Input", and the speakers' lane would leave its device.
    #[test]
    fn a_lost_journal_moves_no_lane_either() {
        for (set, before) in sets() {
            if set.contains("user's") {
                // What only the journal knew is not to be had again.
                continue;
            }
            let expected = chosen_by_1_2_2(&before);
            let (mut now, _) = named(&before, &expected, false);
            recognise_by(&mut now, || [Journal::default(), Journal::default()]);
            assert_eq!(chosen(&now), expected, "{set}");
        }
        // With the adapter's name hidden as well, the rest of the cable still has it.
        let before = [whole_cable(), second_whole_cable()].concat();
        let expected = chosen_by_1_2_2(&before);
        let (mut now, _) = named(&before, &expected, true);
        recognise_by(&mut now, || [Journal::default(), Journal::default()]);
        assert_eq!(chosen(&now), expected);
    }

    /// The PC's sound never comes into the microphone, whichever endpoints of the speakers' cable
    /// have lost their adapter's name, their devnode or their record: every combination, with one
    /// cable and with two.
    #[test]
    fn the_microphone_is_never_given_the_speakers_cable() {
        let mut kept = 0;
        for second in [false, true] {
            let mut was = whole_cable();
            if second {
                was.extend(second_whole_cable());
            }
            let cable_of = |id: &str| {
                let endpoint = was.iter().find(|e| e.id == id).expect("listed");
                endpoint.interface_name.clone()
            };
            // Which of the first cable's three endpoints has its name hidden, its devnode unread
            // and its record kept.
            for bits in 0..512_u32 {
                let bit = |at: usize| bits & (1 << at) != 0;
                let mut now = was.clone();
                let mut journal = Journal::default();
                for at in 0..3 {
                    let name = [OUTPUT, OUTPUT, INPUT][at];
                    if bit(at) {
                        now[at] = called(&was[at], name, true);
                    }
                    if bit(at + 3) {
                        now[at].parent = None;
                    }
                    if bit(at) && bit(at + 6) {
                        journal.entries.extend(record(&was[at], name, true));
                    }
                }
                recognise_by(&mut now, || [journal, Journal::default()]);
                let (speakers, microphone) = chosen(&now);
                if let Some((way_in, way_out)) = microphone {
                    let speakers = speakers.expect("the speakers choose first");
                    kept += 1;
                    let way_out = way_out.expect("a way out");
                    assert!(second, "{bits:09b}");
                    assert_ne!(cable_of(&way_in), cable_of(&speakers), "{bits:09b}");
                    assert_ne!(cable_of(&way_out), cable_of(&speakers), "{bits:09b}");
                }
            }
        }
        assert!(kept > 400, "a second cable is the microphone's: {kept}");
    }

    /// The names and the adapter's gone, as the second switch leaves them, two cables are still two
    /// cables: known, paired, in the same order, and no microphone for the effect.
    #[test]
    fn cables_with_no_adapter_s_name_are_known_by_the_journal() {
        let [first_in, first_out] = fixtures::cable();
        let [other_in, other_out] = fixtures::cable_a();
        let was = [first_in, first_out, other_in, other_out];
        let names = [OUTPUT, "CABLE Output", "CABLE-A Input", INPUT];
        let mut now: Vec<Endpoint> = was
            .iter()
            .zip(names)
            .map(|(e, n)| called(e, n, true))
            .collect();
        let journal = Journal {
            entries: was.iter().flat_map(|e| record(e, "", true)).collect(),
        };
        assert_eq!(now[3].virtual_kind(), None, "nothing says what it is");
        recognise_by(&mut now, || [Journal::default(), journal]);
        for (now, was) in now.iter().zip(&was) {
            assert_eq!(now.virtual_kind(), was.virtual_kind());
            assert!(!now.may_have_the_effect());
        }
        for side in [0, 2] {
            assert_eq!(
                endpoints::capture_twin(&now[side], &now).map(|twin| &twin.id),
                Some(&was[side + 1].id)
            );
        }
    }

    #[test]
    fn the_journals_are_not_read_for_a_pc_with_hardware_alone() {
        let mut endpoints = [fixtures::speakers(), fixtures::microphone()];
        recognise_by(&mut endpoints, || unreachable!("nothing to look up"));
        assert!(
            endpoints
                .iter()
                .all(|e| e.name_was.is_none() && e.adapter_was.is_none())
        );
    }
}
