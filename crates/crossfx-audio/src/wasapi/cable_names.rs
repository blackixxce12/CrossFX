//! The virtual cable's names (`crossfx_core::cable_names`): when the engine has them given and put
//! back. What is written, and where, is `crossfx_policy::cable`'s.
//!
//! Nothing is done before the application has said what the user wants
//! ([`UiToAudio::SetCableNames`](crossfx_core::UiToAudio::SetCableNames)), and then once for every
//! state of the switches, the lanes and the endpoints: a refusal is not tried again until one of
//! them changes or the message comes again.

use crossfx_core::cable_names::{self, CableNames, Journal, Lanes, Wish};
use crossfx_core::messages::AudioToUi;

use super::endpoints::{Endpoint, VirtualDevice, VirtualKind};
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

/// Whether a cable of `kind` is one of VB-Audio's, the only ones CrossFX names: Virtual Audio
/// Cable's lines are the user's to name in its own control panel, and are paired by those names.
const fn is_vb_audio(kind: VirtualKind) -> bool {
    matches!(kind, VirtualKind::VbCable | VirtualKind::VbAudioCable)
}

impl<S: System> Engine<S> {
    /// Have the cable's names follow the switches and the lanes, and tell the application how they
    /// stand. The last thing after the lanes' rules, so that they are named by where they are.
    pub(super) fn follow_cable_names(&mut self) {
        let Some(wish) = self.naming.wish else {
            return;
        };
        if self.endpoint_retry.is_some() || self.asleep_since.is_some() {
            return;
        }
        let on = |lane: &Lane| -> Option<String> {
            let device: &VirtualDevice = lane.virtual_device.as_ref()?;
            (lane.enabled && is_vb_audio(device.kind)).then(|| device.render.clone())
        };
        let seen = Seen {
            lanes: Lanes {
                output: on(&self.lanes.output),
                input: on(&self.lanes.input),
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

/// Give the endpoints whose adapter's name CrossFX took away the one they had
/// ([`Endpoint::adapter_was`]), by the journals: what a cable is recognised, paired and put in
/// order by. The journals are read only while some endpoint is no hardware's and no cable's by its
/// own adapter's name.
pub(super) fn recognise(endpoints: &mut [Endpoint]) {
    recognise_by(endpoints, || {
        [
            crossfx_policy::cable::users_journal().unwrap_or_default(),
            crossfx_policy::cable::elevated_journal(),
        ]
    });
}

fn recognise_by(endpoints: &mut [Endpoint], journals: impl FnOnce() -> [Journal; 2]) {
    let nameless = |endpoint: &&mut Endpoint| {
        !endpoint.on_hardware_bus() && cable_names::vb_audio(&endpoint.interface_name).is_none()
    };
    let mut nameless = endpoints.iter_mut().filter(nameless).peekable();
    if nameless.peek().is_none() {
        return;
    }
    let journals = journals();
    for endpoint in nameless {
        endpoint.adapter_was = journals
            .iter()
            .find_map(|journal| journal.adapter_of(&endpoint.id))
            .map(str::to_owned);
    }
}

#[cfg(test)]
mod tests {
    use crossfx_core::cable_names::{Entry, What};

    use super::super::endpoints::{self, tests as fixtures};
    use super::*;

    fn renamed(endpoint: Endpoint, name: &str) -> Endpoint {
        Endpoint {
            friendly_name: name.to_owned(),
            description: name.to_owned(),
            interface_name: String::new(),
            ..endpoint
        }
    }

    fn journal(endpoints: &[Endpoint]) -> Journal {
        Journal {
            entries: endpoints
                .iter()
                .map(|endpoint| Entry {
                    id: endpoint.id.clone(),
                    what: What::Adapter,
                    before: endpoint.interface_name.clone(),
                    after: String::new(),
                    done: true,
                    users: false,
                    installed: 0,
                })
                .collect(),
        }
    }

    /// The names and the adapter's gone, as the second switch leaves them, two cables are still two
    /// cables: known, paired, in the same order, and no microphone for the effect.
    #[test]
    fn cables_with_no_adapter_s_name_are_known_by_the_journal() {
        let [first_in, first_out] = fixtures::cable();
        let [other_in, other_out] = fixtures::cable_a();
        let was = [first_in, first_out, other_in, other_out];
        let mut now = [
            renamed(was[0].clone(), cable_names::OUTPUT),
            renamed(was[1].clone(), "CABLE Output"),
            renamed(was[2].clone(), "CABLE-A Input"),
            renamed(was[3].clone(), cable_names::INPUT),
        ];
        assert_eq!(now[3].virtual_kind(), None, "nothing says what it is");
        recognise_by(&mut now, || [Journal::default(), journal(&was)]);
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
    fn the_journals_are_not_read_for_a_pc_whose_devices_all_have_names() {
        let [cable_in, cable_out] = fixtures::cable();
        let mut endpoints = [
            fixtures::speakers(),
            fixtures::microphone(),
            cable_in,
            cable_out,
        ];
        recognise_by(&mut endpoints, || unreachable!("nothing to look up"));
        assert!(
            endpoints
                .iter()
                .all(|endpoint| endpoint.adapter_was.is_none())
        );
    }
}
