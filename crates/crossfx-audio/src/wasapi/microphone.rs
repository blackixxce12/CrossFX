//! What the endpoint of the input lane's microphone says about it, for the calibration wizard and
//! Settings > Microphone ([`AudioToUi::Microphone`]): whether it is a Bluetooth one or the
//! computer's own, how its last stream was captured ([`super::raw`]), and its level in Windows.
//!
//! Only read. The level is the user's: CrossFX never writes a microphone's.

use crossfx_core::messages::{AudioToUi, MicrophoneFacts};

use super::{Engine, System, VolumeWatch};

/// The microphone the input lane is attached to.
pub(super) struct Microphone {
    facts: MicrophoneFacts,
    /// Held for its notifications, each of which is an [`super::Event::MicrophoneVolume`].
    _volume: Option<Box<dyn VolumeWatch>>,
}

impl<S: System> Engine<S> {
    /// Windows says that the microphone's level moved: read it with the next beat, however many
    /// steps a call application's own gain control takes until then.
    pub(super) const fn microphone_level_moved(&mut self) {
        self.microphone_level_stale = true;
    }

    /// Follow the input lane's attachment, and tell the GUI what changed.
    pub(super) fn tend_microphone(&mut self) {
        let attached = self.lanes.input.attached.clone();
        let known = self.microphone.as_ref().map(|of| &of.facts.node_name);
        let moved = known != attached.as_ref();
        if moved {
            self.microphone = attached.map(|id| {
                let endpoint = self.endpoints.iter().find(|endpoint| endpoint.id == id);
                Microphone {
                    facts: MicrophoneFacts {
                        bluetooth: endpoint.is_some_and(|endpoint| endpoint.is_bluetooth()),
                        built_in: endpoint.is_some_and(|endpoint| endpoint.is_built_in_array()),
                        raw: None,
                        level_db: None,
                        node_name: id.clone(),
                    },
                    _volume: self.system.watch_microphone_volume(&id),
                }
            });
        }
        let level_moved = std::mem::take(&mut self.microphone_level_stale) || moved;
        let Some(microphone) = self.microphone.as_mut() else {
            if moved {
                self.notify(AudioToUi::Microphone(None));
            }
            return;
        };
        let mut now = microphone.facts.clone();
        if level_moved {
            // Whole decibels: a hair's breadth is not worth waking the window for.
            now.level_db = self
                .system
                .endpoint_level(&now.node_name)
                .map(|level| level.master.round())
                .filter(|level| level.is_finite());
        }
        // The last stream's stands while nobody records.
        let raw = self.lanes.input.stream.as_ref();
        now.raw = raw.and_then(|stream| stream.opened().raw).or(now.raw);
        if moved || now != microphone.facts {
            microphone.facts = now.clone();
            self.notify(AudioToUi::Microphone(Some(now)));
        }
    }
}
