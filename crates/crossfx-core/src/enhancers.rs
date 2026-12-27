//! The sound enhancers of Windows and of the devices: what is known of them, and what is worth
//! telling (Windows only).
//!
//! Windows' spatial sound (Windows Sonic, Dolby Atmos, DTS), the effects a device's maker installs
//! on it, and Voice Clarity on a microphone work beside CrossFX. CrossFX reads them
//! ([`EffectFacts`], read by `crossfx_audio` without administrator rights and without a stream)
//! and changes none of them: Windows does not let it. What it says follows from [`findings`], a
//! pure function.
//!
//! Every fact is an [`Option`], and **unknown is not "off"**: a finding needs known facts on both
//! sides.
//!
//! The one rule the user is given is "Switch spatial sound on at X and leave it off at Y", with
//! their own devices' names. [`SPATIAL_PLACE`] says which of the two X is.

use crate::device_notices;

pub mod dolby;
pub mod names;

/// Which of the output lane's two devices spatial sound belongs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpatialPlace {
    /// The device the user hears.
    Real,
    /// The device CrossFX takes the sound from.
    Virtual,
}

/// Where spatial sound belongs. At the real device it is applied after CrossFX: always heard,
/// and never twice. Whether the virtual device's is heard at all has not been measured; its price
/// is that games and films in 5.1 or 7.1 reach the user as stereo, which the dialog says.
pub const SPATIAL_PLACE: SpatialPlace = SpatialPlace::Real;

impl SpatialPlace {
    /// The output lane's devices as X, where spatial sound goes on, and Y, where it stays off.
    #[must_use]
    pub fn on_and_off(self, lanes: &EffectLanes) -> Option<(&str, &str)> {
        let (real, virtual_device) = (lanes.real.as_deref()?, lanes.virtual_output.as_deref()?);
        Some(match self {
            Self::Real => (real, virtual_device),
            Self::Virtual => (virtual_device, real),
        })
    }
}

/// The spatial sound of an output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spatial {
    Off,
    /// On, with the format's name, or `None` for a format this version does not know.
    On(Option<&'static str>),
}

impl Spatial {
    /// What Windows answers for an output, whether spatial sound is `supported` there and the GUID
    /// of the `active` format, as a fact. All zeros (or nothing) is "off" only where spatial sound
    /// is supported: a device Windows could not find answers the same, without an error.
    #[must_use]
    pub fn of(supported: bool, active: &str) -> Option<Self> {
        let guid = active.trim().trim_matches(['{', '}']).to_ascii_uppercase();
        if guid.is_empty() || guid == "00000000-0000-0000-0000-000000000000" {
            return supported.then_some(Self::Off);
        }
        Some(Self::On(
            names::SPATIAL_FORMATS
                .iter()
                .find(|(format, _)| *format == guid)
                .map(|(_, name)| *name),
        ))
    }

    /// Whether a format is active.
    #[must_use]
    pub fn is_on(self) -> bool {
        matches!(self, Self::On(_))
    }

    /// As `--status --json` writes it.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On(Some(name)) => name,
            Self::On(None) => "unknown_format",
        }
    }
}

/// A kind of effect Windows reports as running on an output
/// (`Windows.Media.Effects.AudioEffectType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Equalizer,
    LoudnessEqualizer,
    BassBoost,
    VirtualSurround,
    VirtualHeadphones,
    /// A kind no sentence names, by its key: in the status and nowhere else.
    Unnamed(&'static str),
}

impl Kind {
    /// The kind of `AudioEffectType`'s value `kind`.
    #[must_use]
    pub fn of(kind: i32) -> Self {
        match kind {
            6 => Self::Equalizer,
            7 => Self::LoudnessEqualizer,
            8 => Self::BassBoost,
            9 => Self::VirtualSurround,
            10 => Self::VirtualHeadphones,
            1 => Self::Unnamed("acoustic_echo_cancellation"),
            2 => Self::Unnamed("noise_suppression"),
            3 => Self::Unnamed("automatic_gain_control"),
            4 => Self::Unnamed("beam_forming"),
            5 => Self::Unnamed("constant_tone_removal"),
            11 => Self::Unnamed("speaker_fill"),
            12 => Self::Unnamed("room_correction"),
            13 => Self::Unnamed("bass_management"),
            14 => Self::Unnamed("environmental_effects"),
            15 => Self::Unnamed("speaker_protection"),
            16 => Self::Unnamed("speaker_compensation"),
            17 => Self::Unnamed("dynamic_range_compression"),
            18 => Self::Unnamed("far_field_beam_forming"),
            19 => Self::Unnamed("deep_noise_suppression"),
            _ => Self::Unnamed("other"),
        }
    }

    /// As `--status --json` writes it.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Equalizer => "equalizer",
            Self::LoudnessEqualizer => "loudness_equalizer",
            Self::BassBoost => "bass_boost",
            Self::VirtualSurround => "virtual_surround",
            Self::VirtualHeadphones => "virtual_headphones",
            Self::Unnamed(key) => key,
        }
    }
}

/// A kind of effect the dialog has a word for, in the order it lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShownKind {
    Equalizer,
    VolumeLevelling,
    BassBoost,
    VirtualSurround,
}

/// What is known of one active output.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutputFacts {
    /// The endpoint's ID, which is the device's name among the devices.
    pub id: String,
    /// The name it is shown by.
    pub label: String,
    /// Its spatial sound.
    pub spatial: Option<Spatial>,
    /// The kinds of effects that run on it, as its maker declares them.
    pub kinds: Option<Vec<Kind>>,
    /// Whose effects are installed on it ([`names::product`]): installed, which does not mean
    /// running.
    pub products: Vec<String>,
    /// The program whose virtual device it is ([`names::device`]): for the status only.
    pub program: Option<&'static str>,
    /// Whether the device's "Audio enhancements" are switched off; `None` when Windows keeps no
    /// word on it. For the status only.
    pub enhancements_disabled: Option<bool>,
}

impl OutputFacts {
    /// The kinds the dialog shows as "working now": virtual surround is left out while a spatial
    /// format is active, because it is that format. Speaker protection and the rest are never
    /// shown, so that no advice can be read as "switch protection off".
    #[must_use]
    pub fn shown_kinds(&self) -> Vec<ShownKind> {
        let kinds = self.kinds.as_deref().unwrap_or_default();
        let spatial = self.spatial.is_some_and(Spatial::is_on);
        let runs = |kind: ShownKind| match kind {
            ShownKind::Equalizer => kinds.contains(&Kind::Equalizer),
            ShownKind::VolumeLevelling => kinds.contains(&Kind::LoudnessEqualizer),
            ShownKind::BassBoost => kinds.contains(&Kind::BassBoost),
            ShownKind::VirtualSurround => {
                !spatial
                    && (kinds.contains(&Kind::VirtualSurround)
                        || kinds.contains(&Kind::VirtualHeadphones))
            }
        };
        [
            ShownKind::Equalizer,
            ShownKind::VolumeLevelling,
            ShownKind::BassBoost,
            ShownKind::VirtualSurround,
        ]
        .into_iter()
        .filter(|kind| runs(*kind))
        .collect()
    }
}

/// Voice Clarity on a microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceClarity {
    Enabled,
    NotEnabled,
    NotSupported,
}

impl VoiceClarity {
    /// `AudioEffectsPackStatus`'s value `status` as a fact.
    #[must_use]
    pub fn of(status: i32) -> Option<Self> {
        match status {
            0 => Some(Self::NotEnabled),
            1 => Some(Self::Enabled),
            2 => Some(Self::NotSupported),
            _ => None,
        }
    }

    /// As `--status --json` writes it.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::NotEnabled => "not_enabled",
            Self::NotSupported => "not_supported",
        }
    }
}

/// What is known of one active recording endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MicrophoneFacts {
    /// The endpoint's ID, which is the device's name among the devices.
    pub id: String,
    /// The name it is shown by.
    pub label: String,
    pub voice_clarity: Option<VoiceClarity>,
    /// The program whose virtual device it is ([`names::device`]): for the status only.
    pub program: Option<&'static str>,
}

/// One read of every active device.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EffectFacts {
    pub outputs: Vec<OutputFacts>,
    pub microphones: Vec<MicrophoneFacts>,
}

impl EffectFacts {
    #[must_use]
    pub fn output(&self, id: &str) -> Option<&OutputFacts> {
        self.outputs.iter().find(|output| output.id == id)
    }

    #[must_use]
    pub fn microphone(&self, id: &str) -> Option<&MicrophoneFacts> {
        self.microphones
            .iter()
            .find(|microphone| microphone.id == id)
    }
}

/// The devices the two lanes stand on, by endpoint ID. A lane that is held (the power off, the
/// original FxSound running, a device waited for) still names them, and does not run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EffectLanes {
    /// The output lane plays.
    pub output_runs: bool,
    /// R: the real device it plays to.
    pub real: Option<String>,
    /// V: the virtual playback device it takes the sound from.
    pub virtual_output: Option<String>,
    /// How many channels V's sound has, while the lane plays.
    pub virtual_channels: Option<u16>,
    /// The microphone lane's stream runs.
    pub input_runs: bool,
    /// The microphone it stands on.
    pub microphone: Option<String>,
    /// Whether that stream takes the microphone RAW, without Windows' own processing.
    pub raw: Option<bool>,
    /// The recording side of the cable it plays into: what calls record from.
    pub cable: Option<String>,
}

impl EffectLanes {
    /// The role of the endpoint `id`, as `--status --json` writes it.
    #[must_use]
    pub fn role(&self, id: &str) -> &'static str {
        let is = |device: &Option<String>| device.as_deref() == Some(id);
        if is(&self.real) {
            "real"
        } else if is(&self.virtual_output) {
            "virtual"
        } else if is(&self.microphone) {
            "chosen"
        } else if is(&self.cable) {
            "cable"
        } else {
            "other"
        }
    }
}

/// What the engine tells the application ([`crate::messages::AudioToUi::DeviceEffects`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceEffects {
    /// The last read; `None` before the first, and while one has not come back in time.
    pub facts: Option<EffectFacts>,
    /// The last [`crate::messages::UiToAudio::ReadDeviceEffects`] the read of `facts` started
    /// after; 0 for none. Whoever asked knows by it that the facts are not from before.
    pub answers: u64,
    pub lanes: EffectLanes,
}

/// What the application knows and the engine does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Processing {
    /// The power is on.
    pub power: bool,
    /// CrossFX's noise reduction really runs on the microphone: the preset's, or the user's level.
    pub noise_reduction: bool,
}

/// What a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingId {
    /// A spatial format is active at both of the output lane's devices. A notice.
    SpatialTwice,
    /// Voice Clarity and CrossFX's noise reduction both clean the microphone lane's sound. A notice.
    VoiceTwice,
    /// A spatial format is active only where the rule wants it off.
    SpatialOtherPlace,
    /// Voice Clarity is on at the cable calls record from, so that the voice may be cleaned twice.
    VoiceCable,
    /// Effects the dialog has a word for run on the real device.
    DeviceEffects,
}

impl FindingId {
    /// As the status and [`crate::Settings::device_notices`] write it.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::SpatialTwice => "spatial_twice",
            Self::VoiceTwice => "voice_twice",
            Self::SpatialOtherPlace => "spatial_other_place",
            Self::VoiceCable => "voice_cable",
            Self::DeviceEffects => "device_effects",
        }
    }

    /// Whether it raises a notice; the others are remarks in the dialog.
    #[must_use]
    pub fn is_notice(self) -> bool {
        matches!(self, Self::SpatialTwice | Self::VoiceTwice)
    }
}

/// Something worth telling about the devices' effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub id: FindingId,
    /// The endpoint ID and the label of the device it is kept under: the real device, or the
    /// microphone side.
    pub device: String,
    pub label: String,
    /// The endpoint ID of the device to change, whose page in Windows' settings helps.
    pub change: String,
}

impl Finding {
    /// Whether it was shown before.
    #[must_use]
    pub fn asked(&self, notices: &[String]) -> bool {
        device_notices::contains(notices, self.id.key(), &self.label)
    }

    /// It is shown now. Whether `notices` changed.
    pub fn ask(&self, notices: &mut Vec<String>) -> bool {
        device_notices::add(notices, self.id.key(), &self.label)
    }

    /// Whether the user chose "Keep": the dialog goes on saying it, without its buttons. Apart from
    /// [`Self::asked`], since one that was only shown keeps them.
    #[must_use]
    pub fn kept(&self, notices: &[String]) -> bool {
        device_notices::contains(notices, &self.kept_id(), &self.label)
    }

    /// The user chose "Keep". Whether `notices` changed.
    pub fn keep(&self, notices: &mut Vec<String>) -> bool {
        let asked = self.ask(notices);
        device_notices::add(notices, &self.kept_id(), &self.label) || asked
    }

    fn kept_id(&self) -> String {
        format!("{}_kept", self.id.key())
    }
}

/// What is worth telling, the notices first, with spatial sound belonging at [`SPATIAL_PLACE`].
#[must_use]
pub fn findings(effects: &DeviceEffects, processing: Processing) -> Vec<Finding> {
    findings_at(SPATIAL_PLACE, effects, processing)
}

/// [`findings`], with spatial sound belonging at `place`.
#[must_use]
pub fn findings_at(
    place: SpatialPlace,
    effects: &DeviceEffects,
    processing: Processing,
) -> Vec<Finding> {
    let DeviceEffects { facts, lanes, .. } = effects;
    let Some(facts) = facts.as_ref().filter(|_| processing.power) else {
        return Vec::new();
    };
    let mut notices = Vec::new();
    let mut remarks = Vec::new();
    let real = lanes
        .real
        .as_deref()
        .filter(|_| lanes.output_runs)
        .and_then(|id| facts.output(id));

    if let Some(real) = real
        && let Some((on, off)) = place.on_and_off(lanes)
    {
        let spatial = |id: &str| facts.output(id).and_then(|output| output.spatial);
        if let (Some(at_on), Some(at_off)) = (spatial(on), spatial(off))
            && at_off.is_on()
        {
            let (id, found) = if at_on.is_on() {
                (FindingId::SpatialTwice, &mut notices)
            } else {
                (FindingId::SpatialOtherPlace, &mut remarks)
            };
            found.push(Finding {
                id,
                device: real.id.clone(),
                label: real.label.clone(),
                change: off.to_owned(),
            });
        }
    }
    if lanes.input_runs && processing.noise_reduction {
        let clarity = |id: &Option<String>| {
            id.as_deref()
                .and_then(|id| facts.microphone(id))
                .filter(|microphone| microphone.voice_clarity == Some(VoiceClarity::Enabled))
        };
        let microphone = clarity(&lanes.microphone)
            .filter(|_| lanes.raw == Some(false))
            .map(|microphone| (FindingId::VoiceTwice, microphone));
        let cable = clarity(&lanes.cable).map(|microphone| (FindingId::VoiceCable, microphone));
        for (id, microphone) in microphone.into_iter().chain(cable) {
            let found = if id.is_notice() {
                &mut notices
            } else {
                &mut remarks
            };
            found.push(Finding {
                id,
                device: microphone.id.clone(),
                label: microphone.label.clone(),
                change: microphone.id.clone(),
            });
        }
    }
    if let Some(real) = real
        && !real.shown_kinds().is_empty()
    {
        remarks.push(Finding {
            id: FindingId::DeviceEffects,
            device: real.id.clone(),
            label: real.label.clone(),
            change: real.id.clone(),
        });
    }
    notices.append(&mut remarks);
    notices
}

#[cfg(test)]
mod tests;
