//! The values of others that CrossFX changes only on the user's word, and how each one comes back:
//! the maker's effect lists of a microphone («beside»/«instead»), its mode list when it includes
//! RAW, "audio enhancements off" (`Disable_SysFx`) and "allow exclusive control", the last two for
//! an output as well.
//!
//! # The record
//! `HKLM\SOFTWARE\CrossFX\EndpointSettings`, next to the journal and apart from it: the journal's
//! format refuses unknown fields, so a field for this in it would make the journal unreadable for
//! an older helper, and that helper must still be able to unhook. Only administrators may write
//! the record; users may read it, as they may the endpoint values it repeats, so that `plan`
//! can say without elevation what was chosen and which of the maker's effects are set aside. The
//! record holds, per endpoint, the user's choices and for every value we changed what was there
//! before — its registry type and bytes, not an interpretation of them.
//!
//! # The order that loses nothing
//! 1. The record is written and flushed first and names every value about to change. While a value
//!    we wrote earlier is being replaced by another of ours, both are named ([`Change::replaced`]);
//!    a value going back to what it was stays in the record until it is back.
//! 2. Each value is read again, compared with what the plan was made on, written, and read back.
//! 3. The record is written once more in its final form.
//!
//! So whatever moment a run is cut short at, the record on disk explains every value of ours, and
//! the next `repair` completes the change while `remove` undoes it.
//!
//! # Giving a value back ([`given_back`])
//! Exactly what we wrote goes back to what was there before. A list somebody changed since then
//! keeps the change and loses only CrossFX's class. A value without a trace of ours is left alone —
//! with one exception: the mode-effect list is exactly ours without CrossFX's class. That is what
//! an older helper, or the engine's own emergency unhook, leaves: they know nothing of this record,
//! take our class out, and delete a list that held nothing else. So what was there before goes
//! back, but only while Windows still knows its classes; and a copy of the maker's single effect
//! that we had put into the list goes only while the single value is still there to take over.
//! A list that also held the maker's effects is never deleted by those: then somebody else did, as
//! an update of the driver does, and the maker's old list must not come back over the new effects.
//!
//! Values in `FxProperties` go back only while the endpoint has that key at all. Without it there
//! is no list of ours either, and what is changed in `Properties` still goes back.

use crossfx_core::apo::{
    CLSID_CAPTURE_APO, MODE_DEFAULT, MODE_RAW, MicApo, PKEY_CAPTURE_MFX_MODES, capture_mode_list,
};
use crossfx_core::apo_vendor::{
    PKEY_EXCLUSIVE_ALLOWED, VendorEffects, VendorMode, capture_vendor_effects, carried_effects,
};
use serde::{Deserialize, Serialize};

use crate::decide::{is_braced_guid, normalized_list};
use crate::os::{CaptureEndpointSnapshot, EndpointEntry, FxValue, Os, OsError};

/// The record's registry key, beside the journal's.
pub const RECORD_KEY: &str = r"SOFTWARE\CrossFX\EndpointSettings";
/// The record's value (REG_SZ JSON).
pub const RECORD_VALUE: &str = "RecordJson";
/// The record's format version.
pub const RECORD_SCHEMA: u32 = 1;
/// No list or switch of an endpoint is anywhere near this long; a longer one is not taken over.
const VALUE_MAX_LEN: usize = 16 * 1024;

const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;
const REG_MULTI_SZ: u32 = 7;

/// Which side of the sound an endpoint is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flow {
    /// An output, `MMDevices\Audio\Render`.
    Render,
    /// A microphone, `MMDevices\Audio\Capture`.
    Capture,
}

/// The values this module may touch. There are no others: a record naming anything else is not
/// one of ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingKey {
    /// `{d04e05a6-…},13`: stream effects (only the maker's, copied from their single value).
    StreamList,
    /// `{d04e05a6-…},15`: endpoint effects (likewise).
    EndpointList,
    /// `{d3993a3f-…},6`: the modes the mode effects run in.
    ModeEffectModes,
    /// `{d04e05a6-…},14`: mode effects, where CrossFX's microphone effect lives.
    ModeList,
    /// `Disable_SysFx` in `FxProperties`.
    EnhancementsOffFx,
    /// `Disable_SysFx` in `Properties`.
    EnhancementsOffProperties,
    /// "Allow applications to take exclusive control of this device" in `Properties`.
    ExclusiveAllowed,
}

impl SettingKey {
    /// Every key, in the order values are written: what the list refers to before the list.
    pub const ALL: [Self; 7] = [
        Self::EnhancementsOffFx,
        Self::EnhancementsOffProperties,
        Self::ExclusiveAllowed,
        Self::StreamList,
        Self::EndpointList,
        Self::ModeEffectModes,
        Self::ModeList,
    ];

    /// The compiled-in value name.
    #[must_use]
    pub const fn value_name(self) -> &'static str {
        match self {
            Self::StreamList => "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13",
            Self::EndpointList => "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15",
            Self::ModeEffectModes => PKEY_CAPTURE_MFX_MODES,
            Self::ModeList => "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14",
            Self::EnhancementsOffFx | Self::EnhancementsOffProperties => {
                "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5"
            }
            Self::ExclusiveAllowed => PKEY_EXCLUSIVE_ALLOWED,
        }
    }

    /// Whether the value lives in `FxProperties` (else in `Properties`).
    #[must_use]
    pub const fn in_fx_properties(self) -> bool {
        !matches!(
            self,
            Self::EnhancementsOffProperties | Self::ExclusiveAllowed
        )
    }

    /// Whether the value is a list of class or mode ids (else a DWORD switch).
    #[must_use]
    pub const fn is_list(self) -> bool {
        matches!(
            self,
            Self::StreamList | Self::EndpointList | Self::ModeEffectModes | Self::ModeList
        )
    }

    /// Whether the value may be changed on `flow`: an output only has the two switches.
    #[must_use]
    pub const fn allowed_on(self, flow: Flow) -> bool {
        matches!(flow, Flow::Capture) || !self.is_list()
    }
}

/// A registry value as it is: type and bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawValue {
    /// The registry type's number.
    pub kind: u32,
    /// The bytes, in hexadecimal in the record.
    #[serde(with = "hex_bytes")]
    pub bytes: Vec<u8>,
}

impl RawValue {
    /// A `REG_MULTI_SZ` of `list`.
    #[must_use]
    pub fn multi_sz(list: &[String]) -> Self {
        let mut bytes = Vec::new();
        for text in list {
            bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            bytes.extend([0, 0]);
        }
        bytes.extend([0, 0]);
        Self {
            kind: REG_MULTI_SZ,
            bytes,
        }
    }

    /// A `REG_DWORD`.
    #[must_use]
    pub fn dword(value: u32) -> Self {
        Self {
            kind: REG_DWORD,
            bytes: value.to_le_bytes().to_vec(),
        }
    }

    /// The strings of a `REG_MULTI_SZ` or `REG_SZ`; `None` for another type or broken text.
    #[must_use]
    pub fn strings(&self) -> Option<Vec<String>> {
        if !matches!(self.kind, REG_MULTI_SZ | REG_SZ) || !self.bytes.len().is_multiple_of(2) {
            return None;
        }
        let units: Vec<u16> = self
            .bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        units
            .split(|&unit| unit == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf16(part).ok())
            .collect()
    }

    /// The number of a `REG_DWORD`.
    #[must_use]
    pub fn number(&self) -> Option<u32> {
        if self.kind != REG_DWORD {
            return None;
        }
        self.bytes
            .as_slice()
            .try_into()
            .ok()
            .map(u32::from_le_bytes)
    }
}

mod hex_bytes {
    use serde::{Deserialize as _, Deserializer, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            for nibble in [byte >> 4, byte & 0xF] {
                text.push(char::from_digit(u32::from(nibble), 16).unwrap_or('0'));
            }
        }
        serializer.serialize_str(&text)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        let digits: Option<Vec<u32>> = text.chars().map(|digit| digit.to_digit(16)).collect();
        let digits = digits.ok_or_else(|| D::Error::custom("not hexadecimal"))?;
        if !digits.len().is_multiple_of(2) {
            return Err(D::Error::custom("half a byte"));
        }
        digits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[high, low]| u8::try_from(high * 16 + low).map_err(D::Error::custom))
            .collect()
    }
}

/// One value we changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    /// Which value.
    pub key: SettingKey,
    /// What was there before CrossFX (`null`: no value).
    pub prior: Option<RawValue>,
    /// What we wrote.
    pub written: RawValue,
    /// Our earlier value while it is being replaced by [`Self::written`]; gone once it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<RawValue>,
}

impl Change {
    fn is_ours(&self, current: Option<&RawValue>) -> bool {
        current.is_some_and(|value| {
            *value == self.written || self.replaced.as_ref().is_some_and(|old| old == value)
        })
    }

    /// Our own mode-effect list of which `current` is what a removal without this record leaves:
    /// the same list without CrossFX's class, or no list where it held that class alone.
    fn remains_of(&self, current: Option<&RawValue>) -> Option<&RawValue> {
        if self.key != SettingKey::ModeList {
            return None;
        }
        let left = match current {
            None => Vec::new(),
            // An empty list is not something a removal leaves.
            Some(value) => value.strings().filter(|list| !list.is_empty())?,
        };
        [Some(&self.written), self.replaced.as_ref()]
            .into_iter()
            .flatten()
            .find(|ours| {
                ours.strings().is_some_and(|list| {
                    list.iter()
                        .filter(|id| !is_our_clsid(id))
                        .map(|id| id.trim().to_ascii_lowercase())
                        .eq(left.iter().map(|id| id.trim().to_ascii_lowercase()))
                })
            })
    }
}

/// The user's lasting choices for one endpoint: a plain `repair` or an update keeps them. The two
/// Windows switches are not among them. They can be changed in Windows' own settings as well, and
/// a later `repair` must not fight what the user set there; each is changed once, when asked, and
/// only remembered as a [`Change`] to give back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choices {
    /// «Beside» or «instead» of the maker's effects; `None`: not asked, so such a microphone is
    /// refused.
    #[serde(default, with = "vendor_key")]
    pub vendor: Option<VendorMode>,
    /// The effect also runs for programs that ask for the raw microphone.
    #[serde(default)]
    pub raw: bool,
}

mod vendor_key {
    use crossfx_core::apo_vendor::VendorMode;
    use serde::{Deserialize as _, Deserializer, Serializer, de::Error as _};

    #[allow(clippy::trivially_copy_pass_by_ref, clippy::ref_option)]
    pub fn serialize<S: Serializer>(
        mode: &Option<VendorMode>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match mode {
            Some(mode) => serializer.serialize_some(mode.key()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<VendorMode>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|key| VendorMode::from_key(&key).ok_or_else(|| D::Error::custom("unknown mode")))
            .transpose()
    }
}

/// What this run's command line asks for (`--microphone-…`, `--output-…`): only fixed choices,
/// never a device, a key or a value. `None`/`false` leaves what is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Request {
    /// `--…-effects=beside|instead` (microphone only).
    pub vendor: Option<VendorMode>,
    /// `--microphone-raw=on|off`.
    pub raw: Option<bool>,
    /// `--…-enhancements=on`.
    pub enhancements: bool,
    /// `--…-exclusive=block|allow`.
    pub exclusive_blocked: Option<bool>,
    /// `--from-previous-port`: take over the choices of the same microphone's former port.
    pub from_previous_port: bool,
}

impl Request {
    /// Nothing is asked for.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `choices` with this request applied.
    #[must_use]
    pub fn over(&self, choices: Choices) -> Choices {
        Choices {
            vendor: self.vendor.or(choices.vendor),
            raw: self.raw.unwrap_or(choices.raw),
        }
    }
}

/// One endpoint's part of the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Output or microphone.
    pub flow: Flow,
    /// The endpoint's key name.
    pub guid: String,
    /// The user's choices.
    pub choices: Choices,
    /// The values changed for them.
    pub changes: Vec<Change>,
}

/// What a run asks for on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Setup {
    /// The due microphone.
    pub microphone: Request,
    /// The output the app plays to.
    pub output: Request,
}

/// The whole record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// [`RECORD_SCHEMA`].
    pub schema: u32,
    /// One entry per endpoint.
    pub entries: Vec<Entry>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            schema: RECORD_SCHEMA,
            entries: Vec::new(),
        }
    }
}

impl Record {
    /// The entry of an endpoint.
    #[must_use]
    pub fn entry(&self, flow: Flow, guid: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|entry| entry.flow == flow && entry.guid.eq_ignore_ascii_case(guid))
    }

    /// Whether CrossFX forbids exclusive control of an endpoint.
    #[must_use]
    pub fn blocks_exclusive(&self, flow: Flow, guid: &str) -> bool {
        self.entry(flow, guid).is_some_and(|entry| {
            entry.changes.iter().any(|change| {
                change.key == SettingKey::ExclusiveAllowed && change.written.number() == Some(0)
            })
        })
    }

    fn without(&self, flow: Flow, guid: &str) -> Self {
        let mut record = self.clone();
        record
            .entries
            .retain(|entry| !(entry.flow == flow && entry.guid.eq_ignore_ascii_case(guid)));
        record
    }

    fn with(&self, entry: Entry) -> Self {
        let mut record = self.without(entry.flow, &entry.guid);
        record.entries.push(entry);
        record
    }

    /// Whether the record is one this helper may act on: its format, only known values, only our
    /// own shapes among what we "wrote". (Only administrators may write the key; this guards against
    /// a damaged value and a later format, not against an attacker.)
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.schema == RECORD_SCHEMA
            && self.entries.iter().enumerate().all(|(index, entry)| {
                is_braced_guid(&entry.guid)
                    && !self.entries[..index].iter().any(|other| {
                        other.flow == entry.flow && other.guid.eq_ignore_ascii_case(&entry.guid)
                    })
                    && entry.changes.iter().enumerate().all(|(index, change)| {
                        change.key.allowed_on(entry.flow)
                            && !entry.changes[..index]
                                .iter()
                                .any(|other| other.key == change.key)
                            && written_is_ours(change.key, &change.written)
                            && change
                                .replaced
                                .as_ref()
                                .is_none_or(|old| written_is_ours(change.key, old))
                            && change
                                .prior
                                .as_ref()
                                .is_none_or(|prior| prior.bytes.len() <= VALUE_MAX_LEN)
                    })
            })
    }
}

fn is_our_clsid(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case(CLSID_CAPTURE_APO)
}

fn written_is_ours(key: SettingKey, value: &RawValue) -> bool {
    if !key.is_list() {
        return matches!(value.number(), Some(0 | 1));
    }
    let Some(list) = value.strings() else {
        return false;
    };
    if value.kind != REG_MULTI_SZ
        || value.bytes.len() > VALUE_MAX_LEN
        || list.is_empty()
        || !list.iter().all(|id| is_braced_guid(id))
    {
        return false;
    }
    let ours = list.iter().filter(|id| is_our_clsid(id)).count();
    match key {
        SettingKey::ModeList => ours == 1 && is_our_clsid(&list[0]),
        SettingKey::ModeEffectModes => list.iter().any(|m| m.eq_ignore_ascii_case(MODE_DEFAULT)),
        _ => ours == 0,
    }
}

/// The result of reading the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordRead {
    /// There is none.
    Absent,
    /// A record of ours.
    Present(Record),
    /// Something is there that this helper does not understand.
    Unreadable,
}

/// The value `key` should have once CrossFX lets go of it, given what is there now.
///
/// # Errors
/// The list there now cannot be read as one, so whether it names CrossFX's class is unknown.
fn given_back<O: Os>(
    os: &mut O,
    guid: &str,
    change: &Change,
    current: Option<&RawValue>,
) -> Result<Option<RawValue>, OsError> {
    if change.is_ours(current) {
        return Ok(change.prior.clone());
    }
    if change.key != SettingKey::ModeList {
        return Ok(current.cloned());
    }
    let back = if change.remains_of(current).is_some() {
        if current.is_some()
            && names_nothing(change.prior.as_ref())
            && !has_single_mode_effect(os, guid)?
        {
            // Our copy is the only place left that names the maker's effect.
            return Ok(current.cloned());
        }
        change.prior.clone()
    } else {
        without_our_clsid(current, change.prior.as_ref())?
    };
    // The list there is not the one we wrote, so time has passed since: effects Windows does not
    // know any more would only be in the way of those the microphone has now.
    if back.as_ref() != current && !every_class_registered(os, back.as_ref()) {
        return without_our_clsid(current, None);
    }
    Ok(back)
}

fn names_nothing(list: Option<&RawValue>) -> bool {
    list.and_then(RawValue::strings)
        .is_none_or(|list| list.is_empty())
}

/// Whether the maker's single mode-effect value (`{d04e05a6-…},6`) names an effect.
fn has_single_mode_effect<O: Os>(os: &mut O, guid: &str) -> Result<bool, OsError> {
    Ok(os
        .read_capture_endpoint(guid)?
        .and_then(|ep| normalized_list(ep.clsid_lists.get(&6)?).ok().flatten())
        .is_some_and(|list| !list.is_empty()))
}

/// Whether Windows can create every effect a list names.
fn every_class_registered<O: Os>(os: &mut O, list: Option<&RawValue>) -> bool {
    list.and_then(RawValue::strings)
        .unwrap_or_default()
        .iter()
        .all(|id| os.machine_clsid_registered(id.trim()))
}

/// A mode-effect list without CrossFX's class: untouched when it does not name it, `prior` when
/// nothing is left. No list stays no list.
fn without_our_clsid(
    current: Option<&RawValue>,
    prior: Option<&RawValue>,
) -> Result<Option<RawValue>, OsError> {
    let Some(value) = current else {
        return Ok(None);
    };
    let list = value
        .strings()
        .ok_or(OsError::new("mode-effect list malformed", 13))?;
    let rest: Vec<String> = list
        .iter()
        .filter(|id| !is_our_clsid(id))
        .cloned()
        .collect();
    let untouched = rest.len() == list.len();
    if rest.is_empty() && !(untouched && prior.is_none()) {
        Ok(prior.cloned())
    } else if untouched {
        Ok(Some(value.clone()))
    } else {
        Ok(Some(RawValue::multi_sz(&rest)))
    }
}

/// One value on its way from what is there to what the choices ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    key: SettingKey,
    found: Option<RawValue>,
    target: Option<RawValue>,
}

/// What a run is about to do to one endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    flow: Flow,
    guid: String,
    steps: Vec<Step>,
    before: Record,
    ahead: Record,
    after: Record,
}

impl Plan {
    /// Whether anything is written, the record included.
    #[must_use]
    pub fn changes_anything(&self) -> bool {
        !self.steps.is_empty() || self.before != self.after
    }

    /// Whether Windows has to rebuild its audio graph (restart the audio service) for it.
    #[must_use]
    pub fn needs_restart(&self) -> bool {
        self.steps
            .iter()
            .any(|step| step.key != SettingKey::ExclusiveAllowed)
    }

    /// The composite list this plan leaves, for `plan`/`status`.
    #[must_use]
    pub fn final_list(&self, key: SettingKey) -> Option<Vec<String>> {
        self.after
            .entry(self.flow, &self.guid)
            .and_then(|entry| entry.changes.iter().find(|change| change.key == key))
            .and_then(|change| change.written.strings())
    }

    /// Step 1: the record names what is about to change. Must be on disk before the journal gives
    /// up its own note of the mode list, and before any value is written.
    ///
    /// # Errors
    /// The record could not be written.
    pub fn write_ahead<O: Os>(&self, os: &mut O) -> Result<(), OsError> {
        if self.ahead == self.before {
            return Ok(());
        }
        store(os, &self.ahead)
    }

    /// Steps 2 and 3: the values, each compared, written and read back, then the final record.
    /// A failure leaves the rest unwritten; [`Self::undo`] takes back what was.
    ///
    /// # Errors
    /// A value changed under the run, or could not be read, written or verified.
    pub fn write_values<O: Os>(&self, os: &mut O) -> Result<(), OsError> {
        for step in &self.steps {
            let current = os.read_setting(self.flow, &self.guid, step.key)?;
            if current == step.target {
                continue;
            }
            if current != step.found {
                return Err(OsError::new("endpoint setting changed meanwhile", 13));
            }
            os.write_setting(self.flow, &self.guid, step.key, step.target.as_ref())?;
            if os.read_setting(self.flow, &self.guid, step.key)? != step.target {
                return Err(OsError::new("endpoint setting read-back", 13));
            }
        }
        // The write-ahead record describes the result just as truly, only with more words: a
        // failure here is not one of the change, and the next run tidies up.
        if self.after != self.ahead {
            let _ = store(os, &self.after);
        }
        Ok(())
    }

    /// Take back what [`Self::write_values`] wrote. The record goes back to what it was only when
    /// every value has; otherwise the write-ahead one stays, for `remove` and the next `repair`.
    ///
    /// # Errors
    /// A value or the record could not be written back.
    pub fn undo<O: Os>(&self, os: &mut O) -> Result<(), OsError> {
        let mut result = Ok(());
        for step in self.steps.iter().rev() {
            let undone = os
                .read_setting(self.flow, &self.guid, step.key)
                .and_then(|current| {
                    if current == step.target && current != step.found {
                        os.write_setting(self.flow, &self.guid, step.key, step.found.as_ref())
                    } else {
                        Ok(())
                    }
                });
            result = result.and(undone);
        }
        result?;
        store(os, &self.before)
    }
}

fn store<O: Os>(os: &mut O, record: &Record) -> Result<(), OsError> {
    if record.entries.is_empty() {
        return os.delete_settings_record();
    }
    if !record.is_valid() {
        return Err(OsError::new("endpoint settings record", 13));
    }
    os.write_settings_record(record)
}

/// The record, or why it cannot be used.
///
/// # Errors
/// It could not be read, or is not one of ours.
pub fn load<O: Os>(os: &mut O) -> Result<Record, OsError> {
    match os.read_settings_record()? {
        RecordRead::Absent => Ok(Record::default()),
        RecordRead::Present(record) if record.is_valid() => Ok(record),
        RecordRead::Present(_) | RecordRead::Unreadable => {
            Err(OsError::new("endpoint settings record unreadable", 13))
        }
    }
}

/// The value of `key` on an endpoint without CrossFX, and whether the record knows the key.
fn baseline<O: Os>(
    os: &mut O,
    flow: Flow,
    guid: &str,
    key: SettingKey,
    entry: Option<&Entry>,
    journal: Option<&EndpointEntry>,
) -> Result<(Option<RawValue>, Option<RawValue>), OsError> {
    let current = os.read_setting(flow, guid, key)?;
    if current
        .as_ref()
        .is_some_and(|value| value.bytes.len() > VALUE_MAX_LEN)
    {
        return Err(OsError::new("endpoint setting too long", 13));
    }
    let change = entry.and_then(|entry| entry.changes.iter().find(|change| change.key == key));
    let base = match (change, key) {
        (Some(change), _) => given_back(os, guid, change, current.as_ref())?,
        // Registered the ordinary way so far: the journal knows what was there before.
        (None, SettingKey::ModeList) => without_our_clsid(current.as_ref(), None)?,
        (None, SettingKey::ModeEffectModes) => {
            let list = current.as_ref().and_then(RawValue::strings);
            match journal.and_then(|journal| {
                (journal.modes_written.is_some() && journal.modes_written == list)
                    .then_some(&journal.modes_prior)
            }) {
                Some(prior) => prior.as_deref().map(RawValue::multi_sz),
                None => current.clone(),
            }
        }
        (None, _) => current.clone(),
    };
    Ok((current, base))
}

/// Build the plan that turns the values in `found` into `targets`, with `base` as the way back.
fn plan_of(record: &Record, flow: Flow, guid: &str, choices: Choices, values: Vec<Wanted>) -> Plan {
    let old = record.entry(flow, guid);
    let mut steps = Vec::new();
    let mut ahead = Vec::new();
    let mut after = Vec::new();
    for Wanted {
        key,
        found,
        base,
        target,
    } in values
    {
        let old_change = old.and_then(|entry| entry.changes.iter().find(|c| c.key == key));
        // What is there now differs from the way back, so it is ours: by this record, or, for a
        // microphone registered the ordinary way, by the journal, which is about to let go of it.
        // What an older removal left of our list is explained by that list: the record names it
        // until the new one is there, or a run cut short in between would lose the way back.
        let ours_now = found
            .clone()
            .filter(|value| found != base && written_is_ours(key, value))
            .or_else(|| old_change?.remains_of(found.as_ref()).cloned());
        if target == base {
            // Ours no longer: the way back stays on record until the value is back.
            if found != target {
                ahead.extend(old_change.cloned().or_else(|| {
                    ours_now.map(|written| Change {
                        key,
                        prior: base,
                        written,
                        replaced: None,
                    })
                }));
            }
        } else if let Some(written) = target.clone() {
            let change = Change {
                key,
                prior: base,
                replaced: None,
                written,
            };
            after.push(change.clone());
            ahead.push(Change {
                replaced: ours_now.filter(|value| *value != change.written),
                ..change
            });
        }
        if found != target {
            steps.push(Step { key, found, target });
        }
    }
    // Nothing chosen and nothing changed: nothing to remember.
    let with = |changes: Vec<Change>| {
        if changes.is_empty() && choices == Choices::default() {
            record.without(flow, guid)
        } else {
            record.with(Entry {
                flow,
                guid: guid.to_owned(),
                choices,
                changes,
            })
        }
    };
    Plan {
        flow,
        guid: guid.to_owned(),
        steps,
        before: record.clone(),
        ahead: with(ahead),
        after: with(after),
    }
}

struct Wanted {
    key: SettingKey,
    found: Option<RawValue>,
    base: Option<RawValue>,
    target: Option<RawValue>,
}

/// The two switches every endpoint has: changed when `request` says so, else left as they are now.
fn wanted_switches<O: Os>(
    os: &mut O,
    flow: Flow,
    guid: &str,
    entry: Option<&Entry>,
    request: &Request,
) -> Result<Vec<Wanted>, OsError> {
    let mut out = Vec::new();
    let mut in_fx_properties = false;
    // Windows reads `FxProperties` first and `Properties` only when the value is not there, so
    // only the place that says "off" is changed; nothing is added where nothing was.
    for key in [
        SettingKey::EnhancementsOffFx,
        SettingKey::EnhancementsOffProperties,
        SettingKey::ExclusiveAllowed,
    ] {
        let (found, base) = baseline(os, flow, guid, key, entry, None)?;
        let number = base.as_ref().and_then(RawValue::number);
        let target = match (key, request.exclusive_blocked) {
            (SettingKey::ExclusiveAllowed, Some(true)) if number != Some(0) => {
                Some(RawValue::dword(0))
            }
            (SettingKey::ExclusiveAllowed, Some(false)) if number == Some(0) => {
                Some(RawValue::dword(1))
            }
            (SettingKey::ExclusiveAllowed, Some(_)) => base.clone(),
            (SettingKey::ExclusiveAllowed, None) => found.clone(),
            _ if request.enhancements && number == Some(1) && !in_fx_properties => {
                Some(RawValue::dword(0))
            }
            _ => found.clone(),
        };
        in_fx_properties |= key == SettingKey::EnhancementsOffFx && base.is_some();
        out.push(Wanted {
            key,
            found,
            base,
            target,
        });
    }
    Ok(out)
}

/// Why a microphone's choices cannot be carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The endpoint's reason code.
    Reason(&'static str),
    /// Something could not be read.
    Os(OsError),
}

impl From<OsError> for Refusal {
    fn from(error: OsError) -> Self {
        Self::Os(error)
    }
}

/// A microphone's plan and the endpoint as the ordinary eligibility check should see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophonePlan {
    /// What to write.
    pub plan: Plan,
    /// The endpoint with the maker's effects and the switched-off enhancements dealt with. Every
    /// other rule is still judged by `evaluate_capture`.
    pub view: CaptureEndpointSnapshot,
    /// The modes the microphone's effects run in once this is carried out.
    pub modes: Vec<String>,
}

/// Plan a microphone's settings for `choices` and the switches of `request`. Never writes.
///
/// # Errors
/// The maker's effects do not allow the chosen mode (`vendor_effects`), RAW was asked for next to
/// them (`raw_beside_vendor`), a value is malformed, or a read failed.
pub fn plan_microphone<O: Os>(
    os: &mut O,
    record: &Record,
    ep: &CaptureEndpointSnapshot,
    journal: Option<&EndpointEntry>,
    choices: Choices,
    request: &Request,
    mic_apo: MicApo,
) -> Result<MicrophonePlan, Refusal> {
    let entry = record.entry(Flow::Capture, &ep.guid);
    let mut values = wanted_switches(os, Flow::Capture, &ep.guid, entry, request)?;
    let mut lists = Vec::new();
    for key in [
        SettingKey::StreamList,
        SettingKey::EndpointList,
        SettingKey::ModeEffectModes,
        SettingKey::ModeList,
    ] {
        let (found, base) = baseline(os, Flow::Capture, &ep.guid, key, entry, journal)?;
        let list = match &base {
            None => Vec::new(),
            Some(value) => {
                let list = value.strings().map_or(FxValue::Malformed, FxValue::Present);
                normalized_list(&list)
                    .map_err(|_| Refusal::Reason("malformed_fx"))?
                    .unwrap_or_default()
            }
        };
        lists.push((key, found, base, list));
    }
    let of = |wanted: SettingKey| -> Vec<String> {
        lists
            .iter()
            .find(|(key, ..)| *key == wanted)
            .map(|(.., list)| list.clone())
            .unwrap_or_default()
    };
    let base_modes = of(SettingKey::ModeEffectModes);
    let mut malformed = false;
    let mut singles = std::collections::BTreeMap::new();
    for (&pid, value) in &ep.clsid_lists {
        match normalized_list(value) {
            Ok(list) => {
                singles.insert(pid, list.unwrap_or_default());
            }
            Err(_) => malformed |= !matches!(pid, 13..=15),
        }
    }
    if malformed {
        return Err(Refusal::Reason("vendor_effects"));
    }
    let list_of = |pid: u32| match pid {
        13 => of(SettingKey::StreamList),
        14 => of(SettingKey::ModeList),
        15 => of(SettingKey::EndpointList),
        other => singles.get(&other).cloned().unwrap_or_default(),
    };
    let effects = capture_vendor_effects(
        &list_of,
        (!base_modes.is_empty()).then_some(base_modes.as_slice()),
        &mut |clsid| os.machine_clsid_registered(clsid),
    );
    let vendor = match (effects.present, choices.vendor) {
        (false, _) => None,
        (true, Some(mode)) if effects.allows(mode) => Some(mode),
        (true, _) => return Err(Refusal::Reason("vendor_effects")),
    };
    if choices.raw && vendor == Some(VendorMode::Beside) {
        // The mode list belongs to every effect of the list: RAW in it would run the maker's
        // effect where the maker never allowed it, on sound a program asked for untouched.
        return Err(Refusal::Reason("raw_beside_vendor"));
    }
    let ours = CLSID_CAPTURE_APO.to_owned();
    let mut modes = capture_mode_list(mic_apo);
    if choices.raw {
        modes.push(MODE_RAW.to_owned());
    }
    let carried = match vendor {
        Some(VendorMode::Beside) => {
            for mode in &base_modes {
                if !modes.iter().any(|known| known.eq_ignore_ascii_case(mode)) {
                    modes.push(mode.clone());
                }
            }
            Some(carried_effects(&list_of))
        }
        _ => None,
    };
    for (key, found, base, list) in lists {
        let copy = |carried: Vec<String>| {
            if carried.is_empty() || !list.is_empty() {
                base.clone()
            } else {
                Some(RawValue::multi_sz(&carried))
            }
        };
        let target = match (key, &carried) {
            (SettingKey::StreamList, Some(carried)) => copy(carried.stream.clone()),
            (SettingKey::EndpointList, Some(carried)) => copy(carried.endpoint.clone()),
            (SettingKey::ModeList, Some(carried)) => Some(RawValue::multi_sz(
                &std::iter::once(ours.clone())
                    .chain(carried.mode.iter().cloned())
                    .collect::<Vec<_>>(),
            )),
            (SettingKey::ModeList, None) => Some(RawValue::multi_sz(std::slice::from_ref(&ours))),
            // The same modes, however they are written down: not ours to rewrite.
            (SettingKey::ModeEffectModes, _) if same_ids(&modes, &base_modes) => base.clone(),
            (SettingKey::ModeEffectModes, _) => Some(RawValue::multi_sz(&modes)),
            _ => base.clone(),
        };
        values.push(Wanted {
            key,
            found,
            base,
            target,
        });
    }
    let switched_on = values.iter().any(|value| {
        matches!(
            value.key,
            SettingKey::EnhancementsOffFx | SettingKey::EnhancementsOffProperties
        ) && value.found != value.target
    });
    let mut view = ep.clone();
    view.clsid_lists.clear();
    view.composite_mfx = FxValue::Absent;
    view.capture_modes = if base_modes.is_empty() {
        FxValue::Absent
    } else if vendor == Some(VendorMode::Instead) {
        // Our own list replaces the maker's: what it holds does not matter.
        FxValue::Present(modes.clone())
    } else {
        FxValue::Present(base_modes)
    };
    if switched_on && view.disable_sysfx == FxValue::Present(1) {
        view.disable_sysfx = FxValue::Present(0);
    }
    Ok(MicrophonePlan {
        plan: plan_of(record, Flow::Capture, &ep.guid, choices, values),
        view,
        modes,
    })
}

fn same_ids(a: &[String], b: &[String]) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|id| b.iter().any(|other| other.eq_ignore_ascii_case(id)))
}

/// The maker's effects of a microphone as they are without CrossFX, for `plan`/`status`.
pub fn vendor_effects_of<O: Os>(
    os: &mut O,
    record: Option<&Record>,
    ep: &CaptureEndpointSnapshot,
) -> VendorEffects {
    let entry = record.and_then(|record| record.entry(Flow::Capture, &ep.guid));
    let mut lists = std::collections::BTreeMap::new();
    for (&pid, value) in &ep.clsid_lists {
        let Ok(list) = normalized_list(value) else {
            return VendorEffects {
                present: true,
                ..VendorEffects::default()
            };
        };
        lists.insert(pid, list.unwrap_or_default());
    }
    let mut modes = normalized_list(&ep.capture_modes).ok().flatten();
    for change in entry.into_iter().flat_map(|entry| &entry.changes) {
        let current = os.read_setting(Flow::Capture, &ep.guid, change.key);
        let base = current
            .and_then(|current| given_back(os, &ep.guid, change, current.as_ref()))
            .ok()
            .flatten()
            .and_then(|value| value.strings());
        match change.key {
            SettingKey::StreamList => drop(lists.insert(13, base.unwrap_or_default())),
            SettingKey::ModeList => drop(lists.insert(14, base.unwrap_or_default())),
            SettingKey::EndpointList => drop(lists.insert(15, base.unwrap_or_default())),
            SettingKey::ModeEffectModes => modes = base,
            _ => {}
        }
    }
    capture_vendor_effects(
        &|pid| lists.get(&pid).cloned().unwrap_or_default(),
        modes.as_deref(),
        &mut |clsid| os.machine_clsid_registered(clsid),
    )
}

/// Plan an output's two switches. Never writes.
///
/// # Errors
/// A read failed.
pub fn plan_output<O: Os>(
    os: &mut O,
    record: &Record,
    guid: &str,
    request: &Request,
) -> Result<Plan, OsError> {
    let entry = record.entry(Flow::Render, guid);
    let values = wanted_switches(os, Flow::Render, guid, entry, request)?;
    Ok(plan_of(
        record,
        Flow::Render,
        guid,
        Choices::default(),
        values,
    ))
}

/// Give back every value CrossFX changed on one endpoint and forget it. Whether anything changed.
///
/// `gone` is an endpoint Windows no longer knows: there is nothing left to give back to.
///
/// # Errors
/// A value could not be given back; the record keeps the endpoint, so the next run tries again.
pub fn restore<O: Os>(os: &mut O, flow: Flow, guid: &str, gone: bool) -> Result<bool, OsError> {
    // A record this helper does not understand names nothing it could give back; the caller still
    // takes CrossFX's own class out, and says so ([`unreadable`]).
    let record = match os.read_settings_record()? {
        RecordRead::Present(record) if record.is_valid() => record,
        _ => return Ok(false),
    };
    let Some(entry) = record.entry(flow, guid) else {
        return Ok(false);
    };
    let mut changed = false;
    if !gone {
        // A driver can leave a microphone without the whole key: there is nothing in it to take
        // out or to give back to, and a write would fail now and every time after.
        let no_fx_properties = flow == Flow::Capture
            && os
                .read_capture_endpoint(guid)?
                .is_some_and(|ep| !ep.has_fx_properties);
        // Our own list first: the maker's copies and modes are of no use to it any more.
        for change in SettingKey::ALL
            .iter()
            .rev()
            .filter_map(|key| entry.changes.iter().find(|change| change.key == *key))
            .filter(|change| !(no_fx_properties && change.key.in_fx_properties()))
        {
            let current = os.read_setting(flow, guid, change.key)?;
            let target = given_back(os, guid, change, current.as_ref())?;
            if target == current {
                continue;
            }
            os.write_setting(flow, guid, change.key, target.as_ref())?;
            if os.read_setting(flow, guid, change.key)? != target {
                return Err(OsError::new("endpoint setting read-back", 13));
            }
            changed = true;
        }
    }
    store(os, &record.without(flow, guid))?;
    Ok(changed)
}

/// The line for a run that takes CrossFX out while the record cannot be used.
pub const UNREADABLE: &str = "settings: the record of changed endpoint values is damaged or of a \
     newer version; only CrossFX's own effect is taken out, the values it names stay as they are";

/// Whether there is a record this helper cannot use.
pub fn unreadable<O: Os>(os: &mut O) -> bool {
    load(os).is_err()
}

/// Whether the record is there and readable, but damaged or of a newer version.
pub fn damaged<O: Os>(os: &mut O) -> bool {
    match os.read_settings_record() {
        Ok(RecordRead::Present(record)) => !record.is_valid(),
        Ok(RecordRead::Unreadable) => true,
        Ok(RecordRead::Absent) | Err(_) => false,
    }
}

/// The endpoints of `flow` the record names; none when it cannot be read.
pub fn recorded<O: Os>(os: &mut O, flow: Flow) -> Vec<String> {
    load(os)
        .map(|record| {
            record
                .entries
                .iter()
                .filter(|entry| entry.flow == flow)
                .map(|entry| entry.guid.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Give back the settings of every output (`remove`, `unhook`, `finalize`). Returns whether
/// anything changed and what went wrong. A record Windows does not let us read now is a failure:
/// it may name switches, and it stays for the next run. One that is damaged or of a newer version
/// is not: no later run could do more with it ([`damaged`]).
pub fn restore_outputs<O: Os>(os: &mut O) -> (bool, Vec<String>) {
    let mut changed = false;
    let mut lines = Vec::new();
    if let Err(error) = os.read_settings_record() {
        lines.push(format!(
            "settings: the record of changed endpoint values could not be read: {error}"
        ));
        return (changed, lines);
    }
    for guid in recorded(os, Flow::Render) {
        let result = os
            .read_endpoint(&guid)
            .and_then(|ep| restore(os, Flow::Render, &guid, ep.is_none()));
        match result {
            Ok(done) => changed |= done,
            Err(error) => lines.push(format!("settings: output {guid}: {error}")),
        }
    }
    (changed, lines)
}
