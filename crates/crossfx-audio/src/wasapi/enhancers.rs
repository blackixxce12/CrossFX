//! The effects Windows and the devices' makers apply, read for [`crossfx_core::enhancers`].
//!
//! # What is read
//!
//! For every active output its spatial format, the kinds of effects that run there, whose effects
//! are installed on it and whether its "Audio enhancements" are switched off; for every active
//! microphone whether Voice Clarity is on ([`EffectsSource`], which `com::effects` answers from
//! Windows). Without administrator rights, without a stream, and nothing is written. What fails is
//! unknown, never "off". Windows repeats of an output's effects what each declares of itself, and
//! Dolby's declares a volume leveler of no strength too: that one kind is checked against the
//! makers' own settings, and left out when all of them say that nothing is levelled.
//!
//! # When
//!
//! [`READ_DELAY`] after a lane's stream started, the APO was engaged or the endpoints changed, a
//! burst of them joined into one read, and when the application asks ([`UiToAudio::ReadDeviceEffects`]: the dialog, or a
//! notice that is due), then no sooner than [`READ_APART`] after the last read. No polling. A first read takes a third of a second and nothing
//! bounds it, so each is made on a thread of its own, one at a time (`super::deadline`): once one is
//! out for [`READ_TIMEOUT`] the facts of before are dropped, and no other starts until it is back.
//!
//! [`UiToAudio::ReadDeviceEffects`]: crossfx_core::messages::UiToAudio::ReadDeviceEffects

use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::apo::APO_CAPTURE_MODE_RAW;
use crossfx_core::audio_mode::MicApoPath;
use crossfx_core::enhancers::{
    DeviceEffects, EffectFacts, EffectLanes, Kind, MicrophoneFacts, OutputFacts, Spatial,
    VoiceClarity, names,
};
use crossfx_core::messages::AudioToUi;

use super::deadline::Waited;
use super::endpoints::Endpoint;
use super::{Engine, System, com};

/// How long after a lane's start or a change of the endpoints they are read.
pub(super) const READ_DELAY: Duration = Duration::from_secs(2);

/// How far apart the reads the application asks for are at least.
pub(super) const READ_APART: Duration = Duration::from_secs(5);

/// How long a read may be out before the facts of before are dropped.
pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// The device interface classes of the endpoints (`DEVINTERFACE_AUDIO_RENDER`, `_CAPTURE`).
const RENDER_CLASS: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";
const CAPTURE_CLASS: &str = "{2eef81be-33fa-4800-9670-1cd474972c3f}";

/// The interface path of the endpoint `id`, which the `Windows.Media` classes take: given the
/// MMDevice ID itself, they answer for no device at all, without an error.
pub(super) fn interface_path(id: &str, direction: DeviceDirection) -> String {
    let class = match direction {
        DeviceDirection::Output => RENDER_CLASS,
        DeviceDirection::Input => CAPTURE_CLASS,
    };
    format!(r"\\?\SWD#MMDEVAPI#{id}#{class}")
}

/// What a read asks, of Windows or of a test. `path` is an [`interface_path`], `id` the endpoint's;
/// `None` is an answer that could not be had.
pub(super) trait EffectsSource {
    /// Whether the output takes spatial sound, and the GUID of the format active there.
    fn spatial(&self, path: &str) -> Option<(bool, String)>;
    /// The kinds of effects that run on the output (`AudioEffectType`).
    fn kinds(&self, path: &str) -> Option<Vec<i32>>;
    /// The files of the effects installed on the output.
    fn installed(&self, id: &str) -> Vec<names::EffectFile>;
    /// Whether an effect of `product` ([`names::product`]) levels the volume of the output, by that
    /// product's own settings.
    fn levels_volume(&self, id: &str, product: &str) -> Option<bool>;
    /// Whether the output's "Audio enhancements" are switched off.
    fn enhancements_disabled(&self, id: &str) -> Option<bool>;
    /// The ID of Voice Clarity's effects pack, where Windows has it.
    fn voice_clarity_pack(&self) -> Option<String>;
    /// The status of the effects pack `pack` at the microphone (`AudioEffectsPackStatus`).
    fn pack_status(&self, pack: &str, path: &str) -> Option<i32>;
}

/// An endpoint to read: its ID, the name it is shown by and its direction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    id: String,
    label: String,
    direction: DeviceDirection,
}

impl Wanted {
    /// Every one of `endpoints`.
    pub(super) fn all(endpoints: &[Endpoint]) -> Vec<Self> {
        endpoints
            .iter()
            .map(|endpoint| Self {
                id: endpoint.id.clone(),
                label: endpoint.label().to_owned(),
                direction: endpoint.direction,
            })
            .collect()
    }
}

/// Read `wanted` from `source`.
pub(super) fn read(source: &impl EffectsSource, wanted: &[Wanted]) -> EffectFacts {
    let mut facts = EffectFacts::default();
    let microphones = wanted
        .iter()
        .any(|device| device.direction == DeviceDirection::Input);
    let pack = microphones.then(|| source.voice_clarity_pack()).flatten();
    for Wanted {
        id,
        label,
        direction,
    } in wanted
    {
        let path = interface_path(id, *direction);
        match direction {
            DeviceDirection::Output => {
                let mut products: Vec<String> = Vec::new();
                for product in source.installed(id).iter().filter_map(names::product) {
                    if !products.contains(&product) {
                        products.push(product);
                    }
                }
                let mut kinds: Option<Vec<Kind>> = source
                    .kinds(&path)
                    .map(|kinds| kinds.into_iter().map(Kind::of).collect());
                if let Some(kinds) = &mut kinds
                    && kinds.contains(&Kind::LoudnessEqualizer)
                    && !products.is_empty()
                    && products
                        .iter()
                        .all(|product| source.levels_volume(id, product) == Some(false))
                {
                    // Declared, and by the settings of all who could have declared it without effect.
                    kinds.retain(|kind| *kind != Kind::LoudnessEqualizer);
                }
                facts.outputs.push(OutputFacts {
                    id: id.clone(),
                    label: label.clone(),
                    spatial: source
                        .spatial(&path)
                        .and_then(|(supported, active)| Spatial::of(supported, &active)),
                    kinds,
                    products,
                    program: names::device(label),
                    enhancements_disabled: source.enhancements_disabled(id),
                });
            }
            DeviceDirection::Input => facts.microphones.push(MicrophoneFacts {
                id: id.clone(),
                label: label.clone(),
                voice_clarity: pack
                    .as_deref()
                    .and_then(|pack| source.pack_status(pack, &path))
                    .and_then(VoiceClarity::of),
                program: names::device(label),
            }),
        }
    }
    facts
}

/// [`read`] of Windows, in an apartment joined for it; `None` without one.
pub(super) fn read_windows(wanted: &[Wanted]) -> Option<EffectFacts> {
    // Before the first `Windows.Media` class: the `windows` crate keeps their factories.
    let _apartment = com::keep_apartment()
        .and_then(|()| com::Apartment::join())
        .map_err(|error| log::debug!("no apartment to read the devices' effects in: {error}"))
        .ok()?;
    Some(read(&com::effects::WindowsEffects, wanted))
}

/// When the effects are read, and what came of it.
#[derive(Debug, Default)]
pub(super) struct Reads {
    /// When the next read is due.
    due: Option<Instant>,
    /// When the last one started.
    last: Option<Instant>,
    /// One is out.
    out: bool,
    /// The last request heard, the last one heard when the last read started, and the one `facts`
    /// answer ([`DeviceEffects::answers`]).
    asked: u64,
    reading: u64,
    answers: u64,
    facts: Option<EffectFacts>,
    /// What the GUI was last told.
    told: DeviceEffects,
}

impl Reads {
    /// The authoritative output-endpoint effects check the engine repeats at measurement start:
    /// an active shown effect on `output` refuses measurement with its product name (or empty).
    pub(super) fn measure_refusal(
        &self,
        output: &str,
    ) -> Option<crossfx_core::calibration::MeasureRefusal> {
        let facts = self.facts.as_ref()?.output(output)?;
        let kinds = facts.shown_kinds();
        if kinds.is_empty() {
            return None;
        }
        Some(
            crossfx_core::calibration::MeasureRefusal::DeviceEffectActive(
                facts.products.first().cloned().unwrap_or_default(),
            ),
        )
    }

    /// A lane's stream started, the APO was engaged on a device, or the endpoints changed.
    pub(super) fn devices_changed(&mut self, now: Instant) {
        self.due = Some(now + READ_DELAY);
    }

    /// The application asks for a read: its request `request`.
    pub(super) fn asked(&mut self, request: u64, now: Instant) {
        self.asked = request;
        let due = self.last.map_or(now, |last| now.max(last + READ_APART));
        self.due = Some(self.due.map_or(due, |already| already.min(due)));
    }
}

impl<S: System> Engine<S> {
    /// The engine's beat: take a read that came back, and start one that is due.
    pub(super) fn read_effects(&mut self, now: Instant) {
        if self.effects.out {
            match self.system.effects_read(now) {
                Waited::Pending => {}
                Waited::Done(facts) => {
                    self.effects.out = false;
                    self.effects.facts = Some(facts);
                    self.effects.answers = self.effects.reading;
                }
                Waited::Overdue => {
                    if self.effects.facts.take().is_some() {
                        log::info!("the devices' effects are not known: Windows does not answer");
                    }
                }
                Waited::Lost => {
                    self.effects.out = false;
                    self.effects.facts = None;
                }
            }
        }
        if !self.effects.out && self.effects.due.is_some_and(|due| now >= due) {
            self.effects.due = None;
            self.effects.last = Some(now);
            self.effects.reading = self.effects.asked;
            self.effects.out = self.system.start_effects_read(Wanted::all(&self.endpoints));
            if !self.effects.out {
                self.effects.facts = None;
            }
        }
    }

    /// [`AudioToUi::DeviceEffects`], when it reads otherwise than the GUI was last told.
    pub(super) fn publish_effects(&mut self) {
        let lanes = self.effect_lanes();
        let (told, effects) = (&self.effects.told, &self.effects);
        if told.lanes == lanes && told.answers == effects.answers && told.facts == effects.facts {
            return;
        }
        self.effects.told = DeviceEffects {
            facts: self.effects.facts.clone(),
            answers: self.effects.answers,
            lanes,
        };
        self.notify(AudioToUi::DeviceEffects(self.effects.told.clone()));
    }

    /// The devices CrossFX's processing stands on, for the findings. In the APO modes that is the
    /// one real device the effect is on: there is no second device beside it, so nothing is said of
    /// a virtual one or of a cable, and the rules about those have nothing to compare.
    fn effect_lanes(&self) -> EffectLanes {
        let mut lanes = self.stream_lanes();
        if self.apo_effective() {
            let output = &self.lanes.output;
            let session = &self.apo_session;
            let real = output.target.clone().filter(|_| output.enabled);
            lanes.output_runs =
                session.engaged && real.is_some() && session.active_endpoint == real;
            lanes.real = real;
            lanes.virtual_output = None;
            lanes.virtual_channels = None;
        }
        if self
            .capture_path
            .as_ref()
            .is_some_and(|decision| matches!(decision.path, MicApoPath::Apo))
        {
            let session = &self.capture_session;
            let microphone = self.capture_probe.selected_id.clone();
            lanes.input_runs =
                session.engaged && microphone.is_some() && session.active_endpoint == microphone;
            lanes.raw = self.the_effect_hears_raw().filter(|_| lanes.input_runs);
            lanes.microphone = microphone;
            lanes.cable = None;
        }
        lanes
    }

    /// Whether the microphone's effect works on a RAW stream, which no other effect of Windows' is
    /// on: the program that records decides that, so nothing is known while nobody does — but for a
    /// microphone that has no RAW streams at all.
    fn the_effect_hears_raw(&self) -> Option<bool> {
        self.capture_last_heartbeat
            .as_ref()
            .filter(|_| self.capture_hb_view.fresh)
            .map(|heartbeat| heartbeat.mode == APO_CAPTURE_MODE_RAW)
            .or_else(|| (self.capture_probe.raw_supported == Some(false)).then_some(false))
    }

    /// The devices the two lanes' streams stand on.
    fn stream_lanes(&self) -> EffectLanes {
        let (output, input) = (&self.lanes.output, &self.lanes.input);
        let opened = |lane: &super::Lane| lane.stream.as_ref().map(|stream| stream.opened());
        // What an enabled lane stands on: one switched off stands on nothing.
        let on = |lane: &super::Lane| lane.attachment().map(str::to_owned);
        let (real, microphone) = (on(output), on(input));
        EffectLanes {
            output_runs: output.stream.is_some(),
            virtual_output: output
                .virtual_device
                .as_ref()
                .filter(|_| real.is_some())
                .map(|device| device.render.clone()),
            virtual_channels: opened(output).map(|opened| opened.format.channels),
            real,
            input_runs: input.stream.is_some(),
            raw: opened(input).and_then(|opened| opened.raw),
            cable: input
                .virtual_device
                .as_ref()
                .filter(|_| microphone.is_some())
                .and_then(|device| device.capture.clone()),
            microphone,
        }
    }
}

#[cfg(test)]
mod tests;
