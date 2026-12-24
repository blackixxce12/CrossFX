//! The sound mode on Windows: how CrossFX gets at what applications play (item 3.5, the selector
//! design §7). Settings ▸ Experimental ▸ «Режим звука» offers four entries in the owner's order —
//! «APO», «Виртуальный кабель», «Драйвер FxSound (установлен CrossFX)», «Драйвер FxSound
//! (установлен отдельно)» — and "Choose automatically", which is no entry of its own but the
//! absence of a choice ([`AudioMode::Auto`]).
//!
//! # The settings key
//!
//! `audio_mode = "auto" | "apo" | "cable" | "fxsound-crossfx" | "fxsound-other"`, default `auto`,
//! written only when it is not `auto` (§7.7, K2). Every value of the full selector is known from
//! 1.1.0 on, the APO's included, though the APO itself is CrossFX 1.2's: a file that holds `apo` —
//! from `--audio-mode=apo`, or saved by a later version — reads as [`AudioMode::Apo`], runs as
//! "choose automatically without the APO", and is written back unchanged, so 1.2.0 reads 1.1.0's
//! files as they are and needs no migration (D33).
//!
//! The read never fails, and keeps what it cannot understand: an unknown string — a later
//! version's sixth mode, a hand edit — is [`AudioMode::Other`], runs as `auto`, and is written back
//! **verbatim**, so the later version finds its value again after 1.1 saved the file. Only a value
//! that is not a string at all is dropped (logged, read as `auto`, gone at the next save). This is
//! where the key differs from `WindowsParity::from_toml`, which maps what it cannot read to its
//! default and so loses it at the next save; the "never move the file aside to `.bad`" half is the
//! same.
//!
//! A 1.0 file has no key and reads as `auto`; 1.0 itself keeps a 1.1 key in its unknown keys and
//! writes it back. Linux reads, keeps and ignores the key: it has no sound modes
//! ([`crate::Platform::audio_modes`]).

use serde::{Deserialize, Serialize};

mod resolve;

pub use resolve::{
    A9, ApoFacts, CrossfxDriverFacts, DriverState, Edition, Entry, EntryStatus, InputEntry,
    InputEntryStatus, InputFacts, InputPath, InputReason, InputResolution, InputUnavailable,
    MicApoFacts, MicApoPath, ModeFacts, Reason, Resolution, SelectedMicrophone, Unavailable, a9,
    capture_apo_system_supported, capture_microphone_eligible, input_capture_system_supported,
    mic_path_pc_sound_requires_cable, resolve, resolve_input, resolve_mic_path,
};

/// The sound mode the user chose, as `settings.toml` and `--audio-mode` spell it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum AudioMode {
    /// "Choose automatically" (`auto`): no choice of the user's; the precedence decides — in
    /// 1.1.0 a working FxSound driver CrossFX installed, then a working other one, then a virtual
    /// cable.
    #[default]
    Auto,
    /// Entry 1, «APO» (`apo`): CrossFX's own effect in Windows' audio engine, CrossFX 1.2's. In
    /// 1.1.0 never available: it runs as `auto` without the APO, with notice N7.
    Apo,
    /// Entry 2, «Виртуальный кабель» (`cable`): VB-CABLE or another virtual cable.
    Cable,
    /// Entry 3, «Драйвер FxSound (установлен CrossFX)» (`fxsound-crossfx`): FxSound LLC's driver,
    /// installed by CrossFX's setup.
    FxsoundCrossfx,
    /// Entry 4, «Драйвер FxSound (установлен отдельно)» (`fxsound-other`): the same driver,
    /// installed by the original FxSound or another program.
    FxsoundOther,
    /// A value this version does not know, kept exactly as read: it runs as [`AudioMode::Auto`].
    Other(String),
}

impl AudioMode {
    /// Every value this version knows, in the order `--help` and the documentation list them:
    /// "choose automatically", then the four entries in the owner's order.
    pub const KNOWN: [Self; 5] = [
        Self::Auto,
        Self::Apo,
        Self::Cable,
        Self::FxsoundCrossfx,
        Self::FxsoundOther,
    ];

    /// The value as `settings.toml` and `--audio-mode` spell it; an [`AudioMode::Other`] as it was
    /// read.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::Apo => "apo",
            Self::Cable => "cable",
            Self::FxsoundCrossfx => "fxsound-crossfx",
            Self::FxsoundOther => "fxsound-other",
            Self::Other(text) => text,
        }
    }

    /// The known mode `text` names, in any case and with spaces round it; `None` for anything
    /// else. What `--audio-mode` accepts.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        Self::KNOWN
            .into_iter()
            .find(|mode| mode.key().eq_ignore_ascii_case(text))
    }

    /// The mode a `settings.toml` value stands for. Never an error (module docs): a string this
    /// version does not know is kept as [`AudioMode::Other`]; anything but a string is `auto`, with
    /// a warning in the log.
    #[must_use]
    pub fn from_toml(value: &toml::Value) -> Self {
        match value {
            toml::Value::String(text) => Self::parse(text).unwrap_or_else(|| {
                log::warn!(
                    "settings.toml: audio_mode = {value} is not a sound mode this version knows; \
                     choosing automatically, and keeping the value"
                );
                Self::Other(text.clone())
            }),
            other => {
                log::warn!("settings.toml: audio_mode = {other} is not a sound mode; using auto");
                Self::Auto
            }
        }
    }

    /// Whether this is `auto`, which the file does not hold (`skip_serializing_if`).
    #[must_use]
    pub const fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    /// The choice the precedence starts from: the mode itself, except that a value this version
    /// does not know runs as `auto` (module docs). The APO stays the APO here: whether it can run
    /// is the resolver's to say, and in 1.1.0 it says no.
    #[must_use]
    pub fn chosen(&self) -> Self {
        match self {
            Self::Other(_) => Self::Auto,
            known => known.clone(),
        }
    }
}

impl std::fmt::Display for AudioMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key())
    }
}

/// Written as its key; an [`AudioMode::Other`] verbatim.
impl Serialize for AudioMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// The microphone's audio input choice (`audio_input_mode` in `settings.toml`, 1.2.1): `auto`,
/// `apo` (APO for the microphone) or `cable` (virtual cable). It is independent of the output
/// [`AudioMode`]; `auto` keeps the 1.2.0 rule (a free cable wins; on an APO output the capture
/// APO is chosen when the selected microphone is eligible), and an explicit `apo` wins over an
/// installed cable. Unknown values are kept verbatim and run as `auto`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum AudioInputMode {
    /// "Choose automatically" (`auto`): no explicit choice.
    #[default]
    Auto,
    /// "APO" on the Audio input tab (`apo`).
    Apo,
    /// "Virtual cable" (`cable`).
    Cable,
    /// A later version's value, kept verbatim; runs as [`AudioInputMode::Auto`].
    Other(String),
}

impl AudioInputMode {
    /// Every value this version knows.
    pub const KNOWN: [Self; 3] = [Self::Auto, Self::Apo, Self::Cable];

    /// The value as `settings.toml` and `--audio-input-mode` spell it.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::Apo => "apo",
            Self::Cable => "cable",
            Self::Other(text) => text,
        }
    }

    /// The known mode `text` names, in any case and with spaces round it.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        Self::KNOWN
            .into_iter()
            .find(|mode| mode.key().eq_ignore_ascii_case(text))
    }

    /// The mode a `settings.toml` value stands for; never fails (unknown strings kept, other
    /// kinds read as `auto` with a warning).
    #[must_use]
    pub fn from_toml(value: &toml::Value) -> Self {
        match value {
            toml::Value::String(text) => Self::parse(text).unwrap_or_else(|| {
                log::warn!(
                    "settings.toml: audio_input_mode = {value} is not an audio input mode this \
                     version knows; choosing automatically, and keeping the value"
                );
                Self::Other(text.clone())
            }),
            other => {
                log::warn!(
                    "settings.toml: audio_input_mode = {other} is not an audio input mode; \
                     using auto"
                );
                Self::Auto
            }
        }
    }

    /// Whether this is `auto`, which the file does not hold.
    #[must_use]
    pub const fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    /// The choice the resolver starts from: the mode itself, except that an unknown value runs
    /// as `auto`.
    #[must_use]
    pub fn chosen(&self) -> Self {
        match self {
            Self::Other(_) => Self::Auto,
            known => known.clone(),
        }
    }

    /// The input entry an explicit choice names, or `None` for `auto` and unknown values.
    #[must_use]
    pub const fn entry_input(&self) -> Option<crate::audio_mode::InputEntry> {
        match self {
            Self::Apo => Some(crate::audio_mode::InputEntry::Apo),
            Self::Cable => Some(crate::audio_mode::InputEntry::Cable),
            Self::Auto | Self::Other(_) => None,
        }
    }
}

impl std::fmt::Display for AudioInputMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key())
    }
}

/// Written as its key; an [`AudioInputMode::Other`] verbatim.
impl Serialize for AudioInputMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// Never fails: see [`AudioInputMode::from_toml`].
impl<'de> Deserialize<'de> for AudioInputMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        Ok(Self::from_toml(&value))
    }
}

/// Notice A9's record (the selector design §7.7, D34): `audio_mode_notice` in `settings.toml`.
///
/// Absent in a 1.0 file — the one kind of file A9 is for — and written as `checked` into a file
/// 1.1 creates, so a new installation never sees A9. While it is absent, A9 is evaluated at every
/// start ([`a9`]); the start that decides writes `shown` (A9 was shown) or `checked` (it was not),
/// and a start that decides nothing ([`A9::Undecided`]: the driver CrossFX's setup installed still
/// waits for its restart, or this CrossFX is outside the console session) writes nothing.
///
/// Read without ever failing: any value present means "decided". A string this version does not
/// know is kept verbatim ([`UpgradeNotice::Other`]) and written back unchanged; a value that is
/// not a string reads as `checked` and is written so.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UpgradeNotice {
    /// Decided: CrossFX runs what 1.0 would have run, or the file is 1.1's own.
    Checked,
    /// Decided: A9 was shown, once.
    Shown,
    /// A later version's word, kept as it was read.
    Other(String),
}

impl UpgradeNotice {
    /// The value as `settings.toml` spells it.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Checked => "checked",
            Self::Shown => "shown",
            Self::Other(text) => text,
        }
    }

    /// The record a `settings.toml` value stands for: never an error (type docs).
    #[must_use]
    pub fn from_toml(value: &toml::Value) -> Self {
        match value {
            toml::Value::String(text) if text == "checked" => Self::Checked,
            toml::Value::String(text) if text == "shown" => Self::Shown,
            toml::Value::String(text) => Self::Other(text.clone()),
            other => {
                log::warn!(
                    "settings.toml: audio_mode_notice = {other} is not a word this version knows; \
                     taking the notice as decided"
                );
                Self::Checked
            }
        }
    }
}

impl Serialize for UpgradeNotice {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// Never fails: see [`UpgradeNotice::from_toml`].
impl<'de> Deserialize<'de> for UpgradeNotice {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        Ok(Self::from_toml(&value))
    }
}

/// Never fails: see [`AudioMode::from_toml`].
impl<'de> Deserialize<'de> for AudioMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        Ok(Self::from_toml(&value))
    }
}

/// The driver's settings keys, read without ever failing (the driver design §4.7, §4.9): a value
/// of another kind costs that key only, never the file.
pub(crate) mod serde_fields {
    use serde::{Deserialize as _, Deserializer};

    /// `known_processors`: the names in an array of strings, each trimmed, the empty ones and
    /// every value that is no string left out; anything but an array is no list.
    pub(crate) fn names<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        Ok(match toml::Value::deserialize(d)? {
            toml::Value::Array(items) => items
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect(),
            other => {
                log::warn!("settings.toml: known_processors = {other} is not a list of names");
                Vec::new()
            }
        })
    }

    /// `original_fxsound_toasted`: `true`, else `false` (pb16).
    pub(crate) fn flag<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        Ok(match toml::Value::deserialize(d)? {
            toml::Value::Boolean(flag) => flag,
            other => {
                log::warn!(
                    "settings.toml: original_fxsound_toasted = {other} is not true or false"
                );
                false
            }
        })
    }

    /// `fxvad_restart_seen`: a string, else none.
    pub(crate) fn text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        Ok(match toml::Value::deserialize(d)? {
            toml::Value::String(text) => Some(text),
            other => {
                log::warn!("settings.toml: fxvad_restart_seen = {other} is not a time");
                None
            }
        })
    }
}

#[cfg(test)]
mod tests;
