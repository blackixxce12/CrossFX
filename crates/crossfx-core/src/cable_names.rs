//! The names of VB-Audio's virtual cable (Windows, 1.3.0): "CrossFX Output" to play into and
//! "CrossFX Input" to record from, in place of "CABLE Input" and "CABLE Output", whose sense is the
//! cable's own and reads the wrong way round in a list of the PC's devices.
//!
//! An endpoint is shown as `<name> (<adapter>)`, and the two are two properties of its own store:
//! [`What::Name`], which the Sound settings let the user change, and [`What::Adapter`], "VB-Audio
//! Virtual Cable". Only the names are changed unless the user also asks for the second
//! ([`Wish::bare`]), because the adapter's name is what CrossFX 1.2 and other programs know the
//! cable by. This module knows it without: by the parent devnode's service and hardware id
//! ([`is_vb_cable`]), and by the journal of what was changed ([`Journal::adapter_of`]). Cables A to
//! D and the Hi-Fi Cable have no such ids that are known, so their adapter's name always stays.
//!
//! # Someone else's names
//!
//! The device is VB-Audio's and its names may be the user's, so nothing is written that cannot be
//! put back:
//!
//! - what a property held is in the journal, on the disk, **before** it is written ([`carry_out`]);
//!   a run that ends in between leaves an entry that is not `done`, and the next goes on from it;
//!   an entry is likewise no longer `done` before its name goes back, so that a run cut off there
//!   is not taken for the user's own hand;
//! - a name that is neither what CrossFX wrote nor what it found is the user's: it is left, and
//!   left for good until the switch is turned on anew;
//! - a name that was CrossFX's already when this account came to it, with no record of what it had
//!   been, may be another account's doing, whose journal cannot be read and may hold a name of the
//!   user's. The driver's own name is then only a guess ([`Entry::guessed`]), and is written when
//!   the switch is turned off or CrossFX is removed, not when a lane leaves the cable;
//! - a name that is refused undoes the ones given before it, so a cable never keeps half its names;
//! - only a side a lane of CrossFX uses is named ([`Lanes`]): the way in the speakers' lane listens
//!   on, and the way out of the microphone's cable. "CrossFX Input" on the speakers' cable would be
//!   a microphone that gives the PC's sound to a call, and "CrossFX Output" on the microphone's an
//!   output that plays into the voice. The cable's other endpoints keep VB-Audio's names;
//! - a recorded name goes back once a lane has no use for the cable ([`Stand::Unused`]: the APO mode,
//!   FxSound's driver), and not before that is known ([`Stand::Unknown`]): names that went and came
//!   with every start would lose the programs that remember a device by its name.
//!
//! A cable installed again has new endpoints, with VB-Audio's names and nothing in the journal; a
//! cable updated in place keeps its endpoints, and is told from the user's own change back by the
//! date its driver was installed ([`Side::installed`]).
//!
//! Pure: the machine is a [`Machine`], and the tests' is a list. No name is matched in the language
//! of Windows: VB-Audio's are the same in every one, and a side is known by its direction.

use serde::{Deserialize, Serialize};

use crate::DeviceDirection;

/// What applications play into.
pub const OUTPUT: &str = "CrossFX Output";
/// What applications record from.
pub const INPUT: &str = "CrossFX Input";

/// What stands in the adapter's place with [`Wish::bare`], best first: nothing — or, where Windows
/// shows empty brackets for that, CrossFX's name.
pub const ADAPTERS: [&str; 2] = ["", "CrossFX"];

/// The service VB-CABLE's devnode is bound to, and its hardware id (`vbMmeCable64_win10.inf`).
pub const SERVICE: &str = "VBAudioVACMME";
/// See [`SERVICE`].
pub const HARDWARE_ID: &str = "VBAudioVACWDM";
/// The adapter's name VB-CABLE's INF gives it, the same in every language.
pub const ADAPTER: &str = "VB-Audio Virtual Cable";
/// The names VB-CABLE's driver gives its endpoints, likewise: main way in, second one, way out.
const FACTORY: [&str; 3] = ["CABLE Input", "CABLE In 16ch", "CABLE Output"];

/// The file of the user's journal, in `Settings::local_dir()`.
pub const FILE: &str = "cable-names.toml";
/// The journal of what the elevated helper changed: under `HKLM`, in the 64-bit view, one string.
pub const ELEVATED_KEY: &str = r"SOFTWARE\CrossFX\CableNames";
/// The value of [`ELEVATED_KEY`] that holds it.
pub const ELEVATED_VALUE: &str = "Journal";

/// Entries kept at most: ids of cables long gone are dropped first.
const MOST_ENTRIES: usize = 48;

/// Whether a devnode is VB-CABLE's, whatever its endpoints are called.
#[must_use]
pub fn is_vb_cable(service: Option<&str>, hardware_ids: &[String]) -> bool {
    service.is_some_and(|service| service.eq_ignore_ascii_case(SERVICE))
        || hardware_ids
            .iter()
            .any(|id| id.eq_ignore_ascii_case(HARDWARE_ID))
}

/// `name` with the number Windows puts in front of a second device of the same name taken off:
/// "2- vb-audio virtual cable" is "vb-audio virtual cable". A name that only starts with a digit
/// is left as it is.
#[must_use]
pub fn without_instance_number(name: &str) -> &str {
    let rest = name.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() == name.len() {
        return name;
    }
    rest.strip_prefix("- ").unwrap_or(name)
}

/// A cable of VB-Audio's, by its adapter's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VbAudio {
    /// VB-CABLE.
    Cable,
    /// Cables A to D, and the Hi-Fi Cable.
    Other,
}

/// Which cable of VB-Audio's an adapter's name says it is, with or without an instance number.
#[must_use]
pub fn vb_audio(adapter: &str) -> Option<VbAudio> {
    let adapter = adapter.trim().to_lowercase();
    let adapter = without_instance_number(&adapter);
    if adapter.starts_with("vb-audio virtual cable") {
        Some(VbAudio::Cable)
    } else if adapter.starts_with("vb-audio cable ") || adapter.starts_with("vb-audio hi-fi cable")
    {
        Some(VbAudio::Other)
    } else {
        None
    }
}

/// Whether `label`, a device's name as the Sound settings show it, is one CrossFX gives a cable
/// with its adapter's name taken away: all there is to know such a cable by once it is gone.
#[must_use]
pub fn is_our_label(label: &str) -> bool {
    let label = label.trim();
    let name = match label.rsplit_once(" (") {
        Some((name, rest)) => {
            let adapter = rest.trim_end_matches(')').trim();
            if !ADAPTERS.contains(&adapter) {
                return false;
            }
            name
        }
        None => label,
    };
    is_our_name(name)
}

/// Whether an endpoint's own name is one CrossFX gives.
#[must_use]
pub fn is_our_name(name: &str) -> bool {
    [OUTPUT, INPUT].contains(&name.trim())
}

fn is_16ch(name: &str) -> bool {
    name.to_ascii_lowercase().contains("16ch")
}

/// What VB-CABLE's own driver calls the endpoint of `direction` that carries CrossFX's name with
/// no record of what it had, `others` being the names the cable's other playback endpoints had.
///
/// The way in CrossFX names is the one its lane stands on, and that is "CABLE In 16ch" wherever
/// the cable has one: the first by name, as in 1.2. So a cable with another way in that is not
/// that one has lost that one's name; a cable with a single way in never had it.
#[must_use]
pub fn factory_name<'a>(
    direction: DeviceDirection,
    others: impl IntoIterator<Item = &'a str>,
) -> &'static str {
    match direction {
        DeviceDirection::Input => FACTORY[2],
        DeviceDirection::Output if others.into_iter().any(|name| !is_16ch(name)) => FACTORY[1],
        DeviceDirection::Output => FACTORY[0],
    }
}

/// `name (adapter)`, as Windows shows an endpoint.
#[must_use]
pub fn label(name: &str, adapter: &str) -> String {
    if adapter.is_empty() {
        name.to_owned()
    } else {
        format!("{name} ({adapter})")
    }
}

/// One of the two properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// `{a45c254e-df1c-4efd-8020-67d146a850e0},2`: the endpoint's own name.
    Name,
    /// `{b3f8fa53-0004-438e-9003-51a46e139bfc},6`: the adapter's, in brackets after it.
    Adapter,
}

/// An endpoint of a cable of VB-Audio's, active or disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    /// The endpoint ID.
    pub id: String,
    pub direction: DeviceDirection,
    /// [`What::Name`] and [`What::Adapter`] as Windows has them now.
    pub name: String,
    pub adapter: String,
    /// What the sides of one cable share: the parent devnode's instance id, or the adapter's name
    /// where that cannot be read.
    pub cable: String,
    /// VB-CABLE itself, whose names are known (`FACTORY`).
    pub standard: bool,
    /// When the devnode's driver was installed (a FILETIME), 0 where it cannot be read.
    pub installed: u64,
}

impl Side {
    fn now(&self, what: What) -> &str {
        match what {
            What::Name => &self.name,
            What::Adapter => &self.adapter,
        }
    }
}

/// How a lane stands to VB-Audio's cables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Stand {
    /// On this endpoint, by ID: the way in the speakers' lane listens on, or the way out programs
    /// record the microphone from.
    On(String),
    /// On none that is known, for now: the lanes are only coming up, switched off, or their device
    /// is away. A name given before stays.
    #[default]
    Unknown,
    /// It has no use for a cable, and that is settled: the name goes back.
    Unused,
}

impl Stand {
    /// The endpoint it is on.
    #[must_use]
    pub fn on(&self) -> Option<&str> {
        match self {
            Self::On(id) => Some(id),
            Self::Unknown | Self::Unused => None,
        }
    }
}

/// Where the two lanes stand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lanes {
    pub output: Stand,
    pub input: Stand,
}

impl Lanes {
    /// Neither has a use for a cable.
    pub const UNUSED: Self = Self {
        output: Stand::Unused,
        input: Stand::Unused,
    };

    /// The endpoint among `sides` each lane is on, and the name it gets for that.
    fn named<'a>(&self, sides: &'a [Side]) -> impl Iterator<Item = (&'a Side, &'static str)> {
        [
            (&self.output, DeviceDirection::Output, OUTPUT),
            (&self.input, DeviceDirection::Input, INPUT),
        ]
        .into_iter()
        .filter_map(|(stand, direction, name)| {
            let id = stand.on()?;
            let side = sides
                .iter()
                .find(|side| side.direction == direction && side.id.eq_ignore_ascii_case(id))?;
            Some((side, name))
        })
    }

    /// Whether a name CrossFX gave `side`, one of `sides`, stays by where the lanes are.
    fn leave(&self, side: &Side, sides: &[Side]) -> bool {
        let stand = match side.direction {
            DeviceDirection::Output => &self.output,
            DeviceDirection::Input => &self.input,
        };
        match stand {
            Stand::On(id) => side.id.eq_ignore_ascii_case(id),
            Stand::Unused => false,
            // The cable may have become the other lane's alone since.
            Stand::Unknown => !self
                .named(sides)
                .any(|(other, _)| other.direction != side.direction && other.cable == side.cable),
        }
    }
}

/// The two switches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wish {
    /// CrossFX's names for the cable.
    pub names: bool,
    /// And the adapter's name taken away; means nothing without the first.
    pub bare: bool,
}

impl Wish {
    const fn wants(self, what: What) -> bool {
        match what {
            What::Name => self.names,
            What::Adapter => self.names && self.bare,
        }
    }
}

/// One property CrossFX changed, or was about to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The endpoint ID.
    pub id: String,
    pub what: What,
    /// What it held before CrossFX, byte for byte.
    pub before: String,
    /// What CrossFX wrote.
    pub after: String,
    /// The write was read back. An entry without it was cut off, or refused, or its name is on its
    /// way back.
    #[serde(default)]
    pub done: bool,
    /// The user has changed it since: theirs.
    #[serde(default)]
    pub users: bool,
    /// `before` is what VB-CABLE's driver calls the endpoint, for want of any record: another
    /// account's journal may know better. Never of the adapter's name, which nobody can choose.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guessed: bool,
    /// [`Side::installed`] when it was written.
    #[serde(default)]
    pub installed: u64,
}

/// What CrossFX changed and has to put back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Journal {
    pub entries: Vec<Entry>,
}

impl Journal {
    /// The journal `text` holds; empty for one that cannot be read, with the reason.
    ///
    /// # Errors
    /// Why it cannot be read.
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|error| error.to_string())
    }

    /// The text to keep, or `None` when there is nothing to.
    #[must_use]
    pub fn render(&self) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let body = toml::to_string(self).ok()?;
        Some(format!(
            "# The names CrossFX gave the virtual cable, and the ones to put back.\n# Written and \
             removed by CrossFX itself.\n{body}"
        ))
    }

    fn entry(&self, id: &str, what: What) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|entry| entry.what == what && entry.id.eq_ignore_ascii_case(id))
    }

    fn entry_mut(&mut self, id: &str, what: What) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .find(|entry| entry.what == what && entry.id.eq_ignore_ascii_case(id))
    }

    fn remove(&mut self, id: &str, what: What) -> Option<Entry> {
        let at = self
            .entries
            .iter()
            .position(|entry| entry.what == what && entry.id.eq_ignore_ascii_case(id))?;
        Some(self.entries.remove(at))
    }

    fn put(&mut self, entry: Entry) {
        self.remove(&entry.id, entry.what);
        self.entries.push(entry);
    }

    /// The adapter's name the endpoint `id` had before CrossFX took it away: what a cable is
    /// recognised by. An endpoint's ID is its own for good, so what stands there now is no matter.
    #[must_use]
    pub fn adapter_of(&self, id: &str) -> Option<&str> {
        self.entry(id, What::Adapter)
            .map(|entry| entry.before.as_str())
    }

    /// The name the endpoint `id` had before CrossFX's, whatever it is called now: what the lanes
    /// choose their cable by, so that neither CrossFX's names nor one the user gives in place of
    /// them moves a lane.
    #[must_use]
    pub fn name_of(&self, id: &str) -> Option<&str> {
        self.entry(id, What::Name)
            .map(|entry| entry.before.as_str())
    }
}

/// Something to do about one property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Write `value` where `now` stands, `before` being what goes back one day.
    Set {
        id: String,
        what: What,
        now: String,
        before: String,
        value: String,
        installed: u64,
    },
    /// Write `before` back where CrossFX's `after` stands.
    PutBack {
        id: String,
        what: What,
        after: String,
        before: String,
    },
    /// Nothing to write: the journal's entry becomes this, or goes.
    Note(Entry),
    Forget {
        id: String,
        what: What,
    },
}

/// What a side of the cable was called before CrossFX.
fn original<'a>(side: &'a Side, journal: &'a Journal) -> &'a str {
    journal
        .entry(&side.id, What::Name)
        .filter(|entry| entry.after == side.name)
        .map_or(side.name.as_str(), |entry| entry.before.as_str())
}

/// The adapter's name of a VB-CABLE whose own is hidden with no record of it: the one the rest of
/// the cable still has, number and all, else the one its INF gives.
fn factory_adapter(side: &Side, sides: &[Side]) -> String {
    sides
        .iter()
        .find(|other| other.cable == side.cable && vb_audio(&other.adapter).is_some())
        .map_or_else(|| ADAPTER.to_owned(), |other| other.adapter.clone())
}

/// What `what` of `side`, which carries CrossFX's, was: by `elsewhere`, or for VB-CABLE, whose
/// names are known, its driver's; and whether that is a guess ([`Entry::guessed`]). `None` where
/// nobody can say.
fn unrecorded(
    side: &Side,
    sides: &[Side],
    what: What,
    journal: &Journal,
    elsewhere: &Journal,
) -> Option<(String, bool)> {
    let recorded = elsewhere
        .entry(&side.id, what)
        .filter(|entry| entry.after == side.now(what));
    if let Some(entry) = recorded {
        return Some((entry.before.clone(), entry.guessed));
    }
    side.standard.then(|| match what {
        What::Adapter => (factory_adapter(side, sides), false),
        What::Name => {
            let others = sides.iter().filter(|other| {
                other.id != side.id
                    && other.cable == side.cable
                    && other.direction == DeviceDirection::Output
            });
            let had = |other: &'_ Side| -> String {
                journal
                    .name_of(&other.id)
                    .or_else(|| elsewhere.name_of(&other.id))
                    .unwrap_or(&other.name)
                    .to_owned()
            };
            let others: Vec<String> = others.map(had).collect();
            let name = factory_name(side.direction, others.iter().map(String::as_str));
            (name.to_owned(), true)
        }
    })
}

/// What to do so that the cable's names are what `wish` asks, `elsewhere` being another journal —
/// the elevated helper's — that may know what a name was. Names are put back first, so that no two
/// cables ever carry the same one.
#[must_use]
pub fn plan(
    journal: &Journal,
    elsewhere: &Journal,
    sides: &[Side],
    lanes: &Lanes,
    wish: Wish,
) -> Vec<Step> {
    let mut back = Vec::new();
    for entry in &journal.entries {
        let wished = wish.wants(entry.what);
        let side = sides
            .iter()
            .find(|side| side.id.eq_ignore_ascii_case(&entry.id));
        if wished && side.is_none_or(|side| lanes.leave(side, sides)) {
            continue;
        }
        let forget = || Step::Forget {
            id: entry.id.clone(),
            what: entry.what,
        };
        if entry.users {
            if !wished {
                back.push(forget());
            }
            continue;
        }
        let Some(side) = side else {
            // Gone: put back should it return.
            continue;
        };
        let now = side.now(entry.what);
        if now == entry.after {
            if wished && entry.guessed {
                // Another account's, for all that is known here, and what it was is in its journal.
                continue;
            }
            back.push(Step::PutBack {
                id: entry.id.clone(),
                what: entry.what,
                after: entry.after.clone(),
                before: entry.before.clone(),
            });
        } else if !wished || now == entry.before {
            // Back already: by the helper, or by the cable's driver installed over it.
            back.push(forget());
        } else {
            // The user's own name, which a later return to the cable is to leave.
            back.push(Step::Note(Entry {
                users: true,
                ..entry.clone()
            }));
        }
    }

    // Every name before any adapter: a refusal of the second leaves the first ([`carry_out`]).
    let mut set = Vec::new();
    for what in [What::Name, What::Adapter] {
        if !wish.wants(what) {
            continue;
        }
        for (side, name) in lanes.named(sides) {
            // An endpoint whose name is the user's keeps its adapter's too.
            let users = what == What::Adapter
                && journal
                    .entry(&side.id, What::Name)
                    .is_some_and(|entry| entry.users);
            if !users {
                set.extend(step(journal, elsewhere, side, sides, what, name));
            }
        }
    }
    back.extend(set);
    back
}

/// What to do about `what` of `side`, which is to be `name`'s.
fn step(
    journal: &Journal,
    elsewhere: &Journal,
    side: &Side,
    sides: &[Side],
    what: What,
    name: &str,
) -> Option<Step> {
    if what == What::Adapter && !side.standard {
        // Nothing else tells what it is: hidden, it would be a microphone like any other to
        // another account of this PC, and to CrossFX itself without its journal.
        return None;
    }
    let now = side.now(what);
    let value = match what {
        What::Name => name,
        What::Adapter => ADAPTERS[0],
    };
    let ours = |text: &str| match what {
        What::Name => text == value,
        What::Adapter => ADAPTERS.contains(&text),
    };
    let set = |before: &str| {
        Some(Step::Set {
            id: side.id.clone(),
            what,
            now: now.to_owned(),
            before: before.to_owned(),
            value: value.to_owned(),
            installed: side.installed,
        })
    };
    let Some(entry) = journal.entry(&side.id, what) else {
        if !ours(now) {
            return set(now);
        }
        // CrossFX's already, and this user's journal does not say since when: the elevated helper's
        // work, another account's, or a journal that was lost.
        let (before, guessed) = unrecorded(side, sides, what, journal, elsewhere)?;
        return Some(Step::Note(Entry {
            id: side.id.clone(),
            what,
            before,
            after: now.to_owned(),
            done: true,
            users: false,
            guessed,
            installed: side.installed,
        }));
    };
    if entry.users {
        return None;
    }
    if now == entry.after {
        if !ours(now) {
            // Another of CrossFX's names, another version's.
            return set(&entry.before);
        }
        return (!entry.done).then(|| {
            Step::Note(Entry {
                done: true,
                ..entry.clone()
            })
        });
    }
    // Back at what it was: a write that never came to be, a driver installed over it — or, for the
    // adapter's name, which nobody can change by hand, Windows itself. Else the user's own hand.
    if now == entry.before
        && (!entry.done || what == What::Adapter || side.installed != entry.installed)
    {
        return set(now);
    }
    Some(Step::Note(Entry {
        users: true,
        ..entry.clone()
    }))
}

/// [`plan`], and every name of CrossFX's that `wish` and `lanes` do not ask for put back though the
/// journal does not have it. For the uninstall, after which nobody would put them back, and for the
/// helper, which the user has started for just that. Where neither journal says what a name was it
/// is VB-CABLE's own, but only once `wish` asks for no names ([`Entry::guessed`]).
#[must_use]
pub fn plan_thorough(
    journal: &Journal,
    elsewhere: &Journal,
    sides: &[Side],
    lanes: &Lanes,
    wish: Wish,
) -> Vec<Step> {
    let mut steps = plan(journal, elsewhere, sides, lanes, wish);
    for side in sides {
        for what in [What::Name, What::Adapter] {
            let now = side.now(what);
            let ours = match what {
                What::Name => is_our_name(now),
                What::Adapter => ADAPTERS.contains(&now),
            };
            let stays = wish.wants(what) && lanes.leave(side, sides);
            if !ours || stays || journal.entry(&side.id, what).is_some() {
                continue;
            }
            let had = unrecorded(side, sides, what, journal, elsewhere);
            if let Some((before, _)) = had.filter(|(_, guessed)| !(*guessed && wish.wants(what))) {
                steps.push(Step::PutBack {
                    id: side.id.clone(),
                    what,
                    after: now.to_owned(),
                    before,
                });
            }
        }
    }
    steps
}

/// Why a name could not be changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Windows wants an administrator for it.
    AccessDenied,
    /// The journal could not be written, so nothing was changed.
    NoJournal(String),
    /// Windows said yes and the name is not what was written, or is not shown as it should be.
    NotTaken,
    /// Anything else, as Windows says it.
    Failed(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AccessDenied => f.write_str("access denied"),
            Self::NoJournal(why) => write!(f, "the journal cannot be written: {why}"),
            Self::NotTaken => f.write_str("Windows did not take the name"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// The endpoints and the journal's place.
pub trait Machine {
    /// Keep the journal, durably.
    ///
    /// # Errors
    /// Why it cannot be kept.
    fn keep(&mut self, journal: &Journal) -> Result<(), String>;
    /// `what` of the endpoint `id` as it is now.
    ///
    /// # Errors
    /// Why it cannot be read.
    fn read(&mut self, id: &str, what: What) -> Result<String, Refusal>;
    /// The endpoint as Windows shows it, name and adapter in one.
    ///
    /// # Errors
    /// Why it cannot be read.
    fn shown(&mut self, id: &str) -> Result<String, Refusal>;
    /// Write `what` of the endpoint `id`.
    ///
    /// # Errors
    /// Why Windows would not.
    fn write(&mut self, id: &str, what: What, value: &str) -> Result<(), Refusal>;
}

/// One property as it was and as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub id: String,
    pub what: What,
    pub from: String,
    pub to: String,
}

/// What came of the steps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changes: Vec<Change>,
    /// The first refusal. Properties of the same kind given before it in the same run were taken
    /// back.
    pub refused: Option<Refusal>,
}

/// Carry `steps` out, the journal kept before every write and after it.
pub fn carry_out(journal: &mut Journal, steps: Vec<Step>, machine: &mut dyn Machine) -> Outcome {
    let mut outcome = Outcome::default();
    // What each `Set` found, so that a later refusal can undo it: the change, and the entry before.
    let mut given: Vec<(Change, Option<Entry>)> = Vec::new();
    for step in steps {
        match step {
            Step::Note(entry) => {
                journal.put(entry);
                let _ = machine.keep(journal);
            }
            Step::Forget { id, what } => {
                journal.remove(&id, what);
                let _ = machine.keep(journal);
            }
            Step::PutBack {
                id,
                what,
                after,
                before,
            } => {
                unsettle(journal, [(id.as_str(), what)], machine);
                match put_back(&id, what, &after, &before, machine) {
                    Ok(changed) => {
                        journal.remove(&id, what);
                        let _ = machine.keep(journal);
                        outcome.changes.extend(changed);
                    }
                    // The entry stays, for another try — or for the helper's, whose work is then
                    // not the user's hand either.
                    Err(refusal) => outcome.refused = outcome.refused.or(Some(refusal)),
                }
            }
            Step::Set {
                id,
                what,
                now,
                before,
                value,
                installed,
            } => {
                let earlier = journal.entry(&id, what).cloned();
                let entry = Entry {
                    id,
                    what,
                    before,
                    after: value,
                    done: false,
                    users: false,
                    // One name of CrossFX's for another tells nothing new of what it was.
                    guessed: earlier
                        .as_ref()
                        .is_some_and(|earlier| earlier.guessed && earlier.after == now),
                    installed,
                };
                match set(journal, entry, &now, machine) {
                    Ok(Some(change)) => {
                        outcome.changes.push(change.clone());
                        given.push((change, earlier));
                    }
                    Ok(None) => {}
                    Err(refusal) => {
                        outcome.refused = outcome.refused.or(Some(refusal));
                        given.retain(|(change, _)| change.what == what);
                        undo(journal, &mut outcome, given, machine);
                        return outcome;
                    }
                }
            }
        }
    }
    prune(journal);
    outcome
}

/// Have the journal say that these names are going back, before they do: a run cut off between the
/// name and the journal would else leave what looks like the user's own change back, and CrossFX
/// would never name that device again. A journal that cannot be written keeps no name from going
/// back: what it was matters more than what CrossFX calls it.
fn unsettle<'a>(
    journal: &mut Journal,
    going: impl IntoIterator<Item = (&'a str, What)>,
    machine: &mut dyn Machine,
) {
    let mut changed = false;
    for (id, what) in going {
        if let Some(entry) = journal.entry_mut(id, what) {
            changed |= std::mem::replace(&mut entry.done, false);
        }
    }
    if changed {
        let _ = machine.keep(journal);
    }
}

/// Write `before` where `after` stands. Nothing to change where it no longer does.
fn put_back(
    id: &str,
    what: What,
    after: &str,
    before: &str,
    machine: &mut dyn Machine,
) -> Result<Option<Change>, Refusal> {
    if machine.read(id, what)? != after {
        return Ok(None);
    }
    machine.write(id, what, before)?;
    if machine.read(id, what)? != before {
        return Err(Refusal::NotTaken);
    }
    Ok(Some(Change {
        id: id.to_owned(),
        what,
        from: after.to_owned(),
        to: before.to_owned(),
    }))
}

/// One write: `entry` in the journal, then the property, then read back. `None` when the property
/// is no longer what the plan saw.
fn set(
    journal: &mut Journal,
    mut entry: Entry,
    now: &str,
    machine: &mut dyn Machine,
) -> Result<Option<Change>, Refusal> {
    let (id, what) = (entry.id.clone(), entry.what);
    if machine.read(&id, what)? != now {
        return Ok(None);
    }
    let earlier = journal.entry(&id, what).cloned();
    let values: Vec<String> = match what {
        What::Name => vec![entry.after.clone()],
        What::Adapter => ADAPTERS.map(str::to_owned).to_vec(),
    };
    let mut refusal = Refusal::NotTaken;
    for value in values {
        entry.after.clone_from(&value);
        journal.put(entry.clone());
        if let Err(why) = machine.keep(journal) {
            restore_entry(journal, &id, what, earlier);
            return Err(Refusal::NoJournal(why));
        }
        let taken = machine
            .write(&id, what, &value)
            .and_then(|()| Ok(machine.read(&id, what)? == value))
            .and_then(|read| Ok(read && (what == What::Name || shown_well(&machine.shown(&id)?))));
        match taken {
            Ok(true) => {
                entry.done = true;
                journal.put(entry);
                let _ = machine.keep(journal);
                return Ok(Some(Change {
                    id,
                    what,
                    from: now.to_owned(),
                    to: value,
                }));
            }
            Ok(false) => refusal = Refusal::NotTaken,
            Err(why) => refusal = why,
        }
        // Whatever stands there now, what stood there before goes back; if even that fails, the
        // journal keeps the entry.
        if machine.read(&id, what).as_deref() != Ok(now) {
            machine.write(&id, what, now)?;
            if machine.read(&id, what)? != now {
                return Err(Refusal::NotTaken);
            }
        }
        if refusal == Refusal::AccessDenied {
            break;
        }
    }
    restore_entry(journal, &id, what, earlier);
    let _ = machine.keep(journal);
    Err(refusal)
}

/// Whether an endpoint without its adapter's name is shown as a person would write it.
fn shown_well(shown: &str) -> bool {
    let shown = shown.trim();
    !shown.is_empty() && !shown.replace(' ', "").contains("()") && vb_audio_in(shown).is_none()
}

fn vb_audio_in(shown: &str) -> Option<VbAudio> {
    let (_, inside) = shown.rsplit_once('(')?;
    vb_audio(inside.trim_end_matches(')'))
}

fn restore_entry(journal: &mut Journal, id: &str, what: What, earlier: Option<Entry>) {
    journal.remove(id, what);
    if let Some(earlier) = earlier {
        journal.put(earlier);
    }
}

/// Take back what this run gave, last first.
fn undo(
    journal: &mut Journal,
    outcome: &mut Outcome,
    given: Vec<(Change, Option<Entry>)>,
    machine: &mut dyn Machine,
) {
    let going = given
        .iter()
        .map(|(change, _)| (change.id.as_str(), change.what));
    unsettle(journal, going, machine);
    for (change, earlier) in given.into_iter().rev() {
        if put_back(&change.id, change.what, &change.to, &change.from, machine).is_ok() {
            restore_entry(journal, &change.id, change.what, earlier);
            outcome.changes.retain(|made| *made != change);
        }
    }
    let _ = machine.keep(journal);
}

fn prune(journal: &mut Journal) {
    let over = journal.entries.len().saturating_sub(MOST_ENTRIES);
    journal.entries.drain(..over);
}

/// One endpoint of the cable, for a person to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The endpoint ID, and its two properties as they are.
    pub id: String,
    pub name: String,
    pub adapter: String,
    pub direction: DeviceDirection,
    /// As Windows shows it.
    pub now: String,
    /// As it was before CrossFX, and will be again.
    pub before: String,
    /// The name is the user's own: CrossFX leaves it.
    pub users: bool,
}

/// How the cable's names stand: what the engine tells the application (`AudioToUi::CableNames`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CableNames {
    /// The cable's endpoints, the way in first; empty with nothing to say: no lane on a cable, and
    /// no name of CrossFX's anywhere.
    pub sides: Vec<Named>,
    /// Why the names are not what the switches ask.
    pub refused: Option<Refusal>,
    /// Which endpoints are to have CrossFX's names, for the elevated helper ([`Self::of`]): never
    /// [`Stand::Unknown`], which it could not judge.
    pub lanes: Lanes,
    /// The device programs record the processed microphone from, as Windows shows it; `None` while
    /// the microphone's lane is on no cable.
    pub microphone: Option<String>,
}

impl CableNames {
    /// How `sides` stand by the journal, the cables in use or renamed only.
    #[must_use]
    pub fn of(journal: &Journal, sides: &[Side], lanes: &Lanes) -> Self {
        let used: Vec<&str> = lanes
            .named(sides)
            .map(|(side, _)| side.cable.as_str())
            .collect();
        // The helper knows nothing of the lanes: an endpoint whose name only stays for now is told
        // it as one a lane is on, or it would put the name back.
        // Nor does it know which name is the user's.
        let bearer = |direction: DeviceDirection, stand: &Stand, name: &str| {
            sides
                .iter()
                .find(|side| {
                    let users = journal
                        .entry(&side.id, What::Name)
                        .is_some_and(|entry| entry.users);
                    side.direction == direction
                        && (stand.on().is_some() || side.name == name)
                        && lanes.leave(side, sides)
                        && !users
                })
                .map_or(Stand::Unused, |side| Stand::On(side.id.clone()))
        };
        let bearers = Lanes {
            output: bearer(DeviceDirection::Output, &lanes.output, OUTPUT),
            input: bearer(DeviceDirection::Input, &lanes.input, INPUT),
        };
        let mut shown: Vec<Named> = sides
            .iter()
            .filter(|side| {
                used.contains(&side.cable.as_str())
                    || [What::Name, What::Adapter].into_iter().any(|what| {
                        journal
                            .entry(&side.id, what)
                            .is_some_and(|entry| !entry.users && side.now(what) == entry.after)
                    })
            })
            .map(|side| {
                let name = original(side, journal);
                let adapter = journal
                    .entry(&side.id, What::Adapter)
                    .filter(|entry| entry.after == side.adapter)
                    .map_or(side.adapter.as_str(), |entry| entry.before.as_str());
                Named {
                    id: side.id.clone(),
                    name: side.name.clone(),
                    adapter: side.adapter.clone(),
                    direction: side.direction,
                    now: label(&side.name, &side.adapter),
                    before: label(name, adapter),
                    users: journal
                        .entry(&side.id, What::Name)
                        .is_some_and(|entry| entry.users),
                }
            })
            .collect();
        shown.sort_by_key(|side| {
            (
                side.direction == DeviceDirection::Input,
                side.before.clone(),
            )
        });
        let recorded = lanes
            .named(sides)
            .map(|(side, _)| side)
            .find(|side| side.direction == DeviceDirection::Input);
        Self {
            sides: shown,
            refused: None,
            lanes: bearers,
            microphone: recorded.map(|side| label(&side.name, &side.adapter)),
        }
    }

    /// The endpoint to name in a word about the new names, if CrossFX gave any: the one programs
    /// record from while they do, else the one they play into.
    #[must_use]
    pub fn given(&self) -> Option<&Named> {
        let mut given = self.sides.iter().filter(|side| side.now != side.before);
        let first = given.clone().next();
        given
            .find(|side| Some(&side.now) == self.microphone.as_ref())
            .or(first)
    }
}

/// The switches as `settings.toml` has them: a value that is no switch costs that key alone.
pub(crate) mod serde_fields {
    use serde::{Deserialize, Deserializer};

    fn switch<'de, D: Deserializer<'de>>(d: D, key: &str, default: bool) -> Result<bool, D::Error> {
        let value = toml::Value::deserialize(d)?;
        Ok(value.as_bool().unwrap_or_else(|| {
            log::warn!("settings.toml: {key} = {value} is not true or false");
            default
        }))
    }

    pub(crate) fn names<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        switch(d, "cable_names", true)
    }

    pub(crate) fn bare<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        switch(d, "cable_names_bare", false)
    }

    pub(crate) fn told<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        switch(d, "cable_names_told", false)
    }

    pub(crate) const fn on() -> bool {
        true
    }

    #[allow(clippy::trivially_copy_pass_by_ref)] // serde's signature
    pub(crate) const fn is_on(on: &bool) -> bool {
        *on
    }
}

#[cfg(test)]
mod tests;
