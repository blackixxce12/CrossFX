//! The FxSound endpoint's level after the original FxSound (item 3.15's 18.3; the driver design
//! §4.13, D29).
//!
//! In the lane modes the output lane applies the virtual endpoint's own volume after the chain
//! ([`super::com::gain_of`]), and the real device's own volume applies on top. The original FxSound
//! since 1.2.16 keeps "FxSound Speakers" at the real device's level, mirrored both ways (its
//! `sndDevicesVolCallbacks.cpp`: the real device's `GetMasterVolumeLevelScalar` is written onto the
//! FxSound endpoint with `SetMasterVolumeLevelScalar`, the scalar itself). So a lane that takes the
//! FxSound endpoint after the original plays at real × real: at 40 % on both, about twice the
//! attenuation the user heard from the original.
//!
//! The rule, at a lane start in a driver mode (`fxsound-crossfx` or `fxsound-other`) while the
//! original does not run: the FxSound endpoint's scalar `L_f` **is the original's mirror** when it
//! is not the one CrossFX last left there (`L_c`, kept here) and equals the real device's `L_r`
//! within [`MIRROR_EPSILON`] ([`mirrors`]). Then the FxSound endpoint — never the real device — is
//! set to 100 % once, and `L_c = 1.0` is kept: the heard level becomes the real device's own, the
//! one the original played at. Otherwise nothing is written. When the lane stops, the endpoint's
//! scalar then is kept as `L_c`, so a level the user set while CrossFX processed is CrossFX's own
//! the next time — except at a stop made for the original, or while it may have written the
//! mirror (the engine decides that). The real device's volume and mute, the FxSound endpoint's
//! mute, a level saved for putting back later (FxSound's #655): never by this rule. [`super::levelling`]
//! does write the volume of a real device the user had levelled, and keeps the level it leaves on the
//! FxSound endpoint as `L_c` at once, so that it is not taken for the mirror.
//!
//! The file is `%LOCALAPPDATA%\CrossFX\fxsound-level.toml`, one table per entry, keyed by the
//! entry and never by an endpoint ID (the endpoint is the one the classifier finds for the entry
//! at the time; AGENTS.md §6 — FxSound re-creates its endpoint with a new GUID):
//!
//! ```toml
//! [fxsound-other]
//! scalar = 1.0
//! name = "Динамики (FxSound Audio Enhancer)"
//! ```
//!
//! A third table, `levelled`, is there once the user has had a real device levelled
//! ([`super::levelling`], [`Levelled`]); 1.1.1 reads past it.
//!
//! `name` is for the log only. CrossFX 1.0 has no such file: absent, it is read as nothing left
//! (no 1.0 file changes); an unreadable or malformed one counts as absent, table by table. Written
//! whole, to a temporary file that is flushed and renamed over it: after a power cut it is the old
//! one or the new one, never an empty one, which would forget that a device stands at its full level.

use std::path::PathBuf;

use crossfx_core::Settings;
use crossfx_core::audio_mode::Entry;

/// The file's name, in CrossFX's local folder ([`Settings::local_dir`]).
const FILE_NAME: &str = "fxsound-level.toml";

/// How far apart two scalars may be and still be one level: one keyboard volume step (2 %). The
/// original copies the scalar itself, and FxSound's #655 reports its mirror drifting by up to two
/// steps of its own rounding ("33 → 31"), which this still counts as a mirror.
pub(crate) const MIRROR_EPSILON: f32 = 0.02;

/// What `f32` arithmetic on two scalars read back from Windows adds to a difference of exactly one
/// step (0.33 − 0.31 is 0.020000005 in `f32`).
const READ_SLACK: f32 = 1e-4;

/// The level CrossFX last left on an entry's FxSound endpoint.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Left {
    /// The endpoint's master volume scalar, 0.0–1.0.
    pub(crate) scalar: f32,
    /// The endpoint's friendly name when it was written: for the log only.
    pub(crate) name: String,
}

/// What the file keeps, per driver entry.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Levels {
    /// Entry 3, `fxsound-crossfx`.
    pub(crate) crossfx: Option<Left>,
    /// Entry 4, `fxsound-other`.
    pub(crate) other: Option<Left>,
    pub(crate) levelled: Option<Levelled>,
}

/// The real devices the user had levelled ([`super::levelling`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Levelled {
    pub(crate) devices: Vec<Device>,
    /// The virtual devices whose slider is a levelled device's now.
    pub(crate) sliders: Vec<Slider>,
}

/// Where a virtual device stood for the real devices that are not levelled, as its slider was given
/// to a levelled one. The levels are in decibels from its full one.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Slider {
    /// The virtual device's endpoint ID.
    pub(crate) id: String,
    pub(crate) level: f32,
    /// The real devices "Stop" was pressed for, the last one last, and where the slider stands for
    /// each. 1.1.2 knows the last.
    pub(crate) stopped: Vec<(String, f32)>,
    /// The ones listened to at a lower position, which a levelled device had left the slider at.
    /// 1.1.2 reads past them.
    pub(crate) heard: Vec<(String, f32)>,
    /// CrossFX lowered the slider for the device it plays to, or last played to: from where, and to
    /// where. A device that had it higher gets it back, as long as it still stands there. 1.1.2 reads
    /// past it.
    pub(crate) lowered: Option<(f32, f32)>,
}

/// One of them. The levels are its loudest channel's, in decibels from its full level
/// ([`super::levelling::full`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Device {
    /// Its endpoint ID.
    pub(crate) id: String,
    /// How loud it was heard when the output lane last played there: where Windows' slider stood.
    pub(crate) level: f32,
    /// Where the device itself stands, as CrossFX last set or saw it. While CrossFX raises it this
    /// is written before the device is, and while it is lowered after: a run that ends in between
    /// leaves no device up that is said to be down.
    pub(crate) stands: f32,
    /// Its channels' distance to the loudest one, which a device at the bottom of its range loses.
    pub(crate) balance: Vec<f32>,
}

impl Slider {
    /// Where the slider stands for the real device `id`, where that is kept apart from the others.
    pub(crate) fn own(&self, id: &str) -> Option<f32> {
        let mut own = self.stopped.iter().chain(&self.heard);
        own.find(|(own, _)| own == id).map(|(_, level)| *level)
    }
}

impl Levelled {
    pub(crate) fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|device| device.id == id)
    }

    pub(crate) fn slider(&self, id: &str) -> Option<&Slider> {
        self.sliders.iter().find(|slider| slider.id == id)
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.devices.is_empty() && self.sliders.is_empty()
    }

    /// Whether one of them stands louder than it was heard.
    pub(crate) fn one_is_up(&self) -> bool {
        self.devices
            .iter()
            .any(|device| device.stands > device.level + MOVED)
    }
}

/// How far a device may stand, in decibels, from where CrossFX left it and still stand there.
pub(crate) const MOVED: f32 = 0.5;

impl Levels {
    /// What is kept for `entry`; nothing for an entry that is not a driver's.
    pub(crate) const fn get(&self, entry: Entry) -> Option<&Left> {
        match entry {
            Entry::FxsoundCrossfx => self.crossfx.as_ref(),
            Entry::FxsoundOther => self.other.as_ref(),
            Entry::Apo | Entry::Cable => None,
        }
    }

    /// Keep `left` for `entry`; an entry that is not a driver's keeps nothing.
    pub(crate) fn set(&mut self, entry: Entry, left: Left) {
        match entry {
            Entry::FxsoundCrossfx => self.crossfx = Some(left),
            Entry::FxsoundOther => self.other = Some(left),
            Entry::Apo | Entry::Cable => {}
        }
    }
}

/// Whether the entries `entry` names are the ones the rule is for: the two driver modes. The cable
/// is never touched (nothing mirrors a cable's volume), and the APO has no endpoint of its own.
pub(crate) const fn applies_to(entry: Entry) -> bool {
    matches!(entry, Entry::FxsoundCrossfx | Entry::FxsoundOther)
}

/// Whether `a` and `b` are one level ([`MIRROR_EPSILON`]).
fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= MIRROR_EPSILON + READ_SLACK
}

/// Whether the FxSound endpoint at `fxsound` is the original's mirror of the real device at
/// `real`, CrossFX having last left `left` there (the driver design §4.13 step 4): `left` absent or
/// more than a step from `fxsound`, **and** `fxsound` within a step of `real`.
pub(crate) fn mirrors(fxsound: f32, real: f32, left: Option<f32>) -> bool {
    left.is_none_or(|left| !near(fxsound, left)) && near(fxsound, real)
}

/// Whether `scalar` is a level at all: finite, 0.0–1.0.
fn is_level(scalar: f32) -> bool {
    scalar.is_finite() && (0.0..=1.0).contains(&scalar)
}

/// Where the levels are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LevelFile {
    /// `None` when Windows names no local application data folder: nothing is kept.
    path: Option<PathBuf>,
}

impl LevelFile {
    /// The user's file, in CrossFX's local folder (`%LOCALAPPDATA%\CrossFX`): the folder the shell
    /// names, not the environment.
    pub(crate) fn of_user() -> Self {
        Self {
            path: Settings::local_dir().map(|dir| dir.join(FILE_NAME)),
        }
    }

    /// A file at `path`: a test's own.
    #[cfg(test)]
    pub(crate) const fn at(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    /// What the file keeps; nothing for a file that is not there or cannot be read.
    pub(crate) fn read(&self) -> Levels {
        let Some(path) = self.path.as_ref() else {
            return Levels::default();
        };
        match std::fs::read_to_string(path) {
            Ok(text) => parse(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Levels::default(),
            Err(error) => {
                log::warn!("{}: {error}; taken as no level kept", path.display());
                Levels::default()
            }
        }
    }

    /// Keep `levels`, replacing the file. Whether they are kept.
    pub(crate) fn write(&self, levels: &Levels) -> bool {
        let Some(path) = self.path.as_ref() else {
            return false;
        };
        let written = crossfx_core::atomic::write(path, render(levels).as_bytes());
        if let Err(error) = &written {
            log::warn!("{}: {error}", path.display());
        }
        written.is_ok()
    }
}

/// The two tables' names.
const CROSSFX_TABLE: &str = "fxsound-crossfx";
const OTHER_TABLE: &str = "fxsound-other";
const LEVELLED_TABLE: &str = "levelled";

/// The levels a file's `text` keeps. A table that is not there, or has no level in it, is nothing
/// kept for its entry; a file that is no TOML at all keeps nothing.
pub(crate) fn parse(text: &str) -> Levels {
    let table: toml::Table = match text.parse() {
        Ok(table) => table,
        Err(error) => {
            log::warn!("the FxSound endpoint's level file is unreadable ({error}); taken as none");
            return Levels::default();
        }
    };
    let left = |name: &str| -> Option<Left> {
        let entry = table.get(name)?.as_table()?;
        // A whole number is a level too (`scalar = 1`).
        let scalar = entry.get("scalar").and_then(|value| {
            value
                .as_float()
                .or_else(|| value.as_integer().map(|i| i as f64))
        })?;
        #[allow(clippy::cast_possible_truncation)]
        let scalar = scalar as f32;
        is_level(scalar).then(|| Left {
            scalar,
            name: entry
                .get("name")
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
    };
    let levelled = || -> Option<Levelled> {
        let entry = table.get(LEVELLED_TABLE)?.as_table()?;
        #[allow(clippy::cast_possible_truncation)]
        let decibels = |value: &toml::Value| {
            let level = value.as_float()? as f32;
            level.is_finite().then_some(level)
        };
        let list = |key: &str, at: usize| entry.get(key)?.as_array()?.get(at);
        let array = |key: &str| entry.get(key).and_then(toml::Value::as_array);
        let devices: Vec<_> = array("devices")
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(at, id)| {
                Some(Device {
                    id: id.as_str()?.to_owned(),
                    level: list("levels", at).and_then(decibels)?,
                    // Nothing says it was lowered.
                    stands: list("stands", at).and_then(decibels).unwrap_or(0.0),
                    balance: list("balances", at)
                        .and_then(toml::Value::as_array)
                        .and_then(|balance| balance.iter().map(decibels).collect())
                        .unwrap_or_default(),
                })
            })
            .collect();
        let sliders = array("sliders").into_iter().flatten();
        let sliders = sliders
            .filter_map(|slider| {
                let text = |key: &str| Some(slider.get(key)?.as_str()?.to_owned());
                let level = |key: &str| slider.get(key).and_then(decibels);
                let pairs = |ids: &str, levels: &str| -> Vec<(String, f32)> {
                    let array = |key: &str| slider.get(key)?.as_array();
                    let (ids, levels) = (array(ids), array(levels));
                    ids.zip(levels)
                        .into_iter()
                        .flat_map(|(ids, levels)| ids.iter().zip(levels))
                        .filter_map(|(id, level)| Some((id.as_str()?.to_owned(), decibels(level)?)))
                        .collect()
                };
                let mut stopped = pairs("stopped_before", "stopped_before_levels");
                stopped.extend(text("stopped").zip(level("stopped_level")));
                Some(Slider {
                    id: text("device")?,
                    level: level("level")?,
                    stopped,
                    heard: pairs("heard", "heard_levels"),
                    lowered: level("lowered_from").zip(level("lowered_to")),
                })
            })
            .collect();
        let kept = Levelled { devices, sliders };
        (!kept.is_empty()).then_some(kept)
    };
    Levels {
        crossfx: left(CROSSFX_TABLE),
        other: left(OTHER_TABLE),
        levelled: levelled(),
    }
}

/// The file `levels` is kept as.
pub(crate) fn render(levels: &Levels) -> String {
    let mut text = String::from(
        "# The level CrossFX last left on the FxSound endpoint, per sound mode, so that a start \
         after the original\n# FxSound can tell its mirror of the real device's volume from the \
         user's own level. Written by CrossFX itself.\n",
    );
    for (table, left) in [
        (CROSSFX_TABLE, levels.crossfx.as_ref()),
        (OTHER_TABLE, levels.other.as_ref()),
    ] {
        let Some(left) = left else { continue };
        let mut entry = toml::Table::new();
        entry.insert(
            "scalar".to_owned(),
            toml::Value::Float(f64::from(left.scalar)),
        );
        entry.insert("name".to_owned(), toml::Value::String(left.name.clone()));
        let mut outer = toml::Table::new();
        outer.insert(table.to_owned(), toml::Value::Table(entry));
        text.push_str(&toml::to_string(&outer).unwrap_or_default());
    }
    if let Some(levelled) = levels.levelled.as_ref() {
        let float = |level: &f32| toml::Value::Float(f64::from(*level));
        let list = |value: &dyn Fn(&Device) -> toml::Value| {
            toml::Value::Array(levelled.devices.iter().map(value).collect())
        };
        let mut entry = toml::Table::new();
        for (key, values) in [
            ("devices", list(&|it| toml::Value::String(it.id.clone()))),
            ("levels", list(&|it| float(&it.level))),
            ("stands", list(&|it| float(&it.stands))),
            (
                "balances",
                list(&|it| toml::Value::Array(it.balance.iter().map(float).collect())),
            ),
        ] {
            entry.insert(key.to_owned(), values);
        }
        let sliders = levelled.sliders.iter().map(|slider| {
            let mut table = toml::Table::new();
            let id = toml::Value::String(slider.id.clone());
            table.insert("device".to_owned(), id);
            table.insert("level".to_owned(), float(&slider.level));
            let mut before = slider.stopped.as_slice();
            if let Some(((id, level), rest)) = before.split_last() {
                table.insert("stopped".to_owned(), toml::Value::String(id.clone()));
                table.insert("stopped_level".to_owned(), float(level));
                before = rest;
            }
            if let Some((from, to)) = &slider.lowered {
                table.insert("lowered_from".to_owned(), float(from));
                table.insert("lowered_to".to_owned(), float(to));
            }
            for (key, pairs) in [("stopped_before", before), ("heard", &slider.heard)] {
                if pairs.is_empty() {
                    continue;
                }
                let ids = pairs.iter().map(|(id, _)| toml::Value::String(id.clone()));
                table.insert(key.to_owned(), toml::Value::Array(ids.collect()));
                let levels = pairs.iter().map(|(_, level)| float(level)).collect();
                table.insert(format!("{key}_levels"), toml::Value::Array(levels));
            }
            toml::Value::Table(table)
        });
        if !levelled.sliders.is_empty() {
            entry.insert("sliders".to_owned(), toml::Value::Array(sliders.collect()));
        }
        let mut outer = toml::Table::new();
        outer.insert(LEVELLED_TABLE.to_owned(), toml::Value::Table(entry));
        text.push_str(&toml::to_string(&outer).unwrap_or_default());
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(scalar: f32) -> Left {
        Left {
            scalar,
            name: "FxSound Speakers".to_owned(),
        }
    }

    #[test]
    fn the_mirror_is_the_fxsound_level_on_the_real_one_and_not_crossfx_s_own() {
        // No level kept (as after 1.0, or the first time): equal levels are the mirror.
        assert!(mirrors(0.4, 0.4, None));
        // #655's drift of two steps of the original's own rounding (33 → 31) is still one.
        assert!(mirrors(0.31, 0.33, None));
        assert!(mirrors(0.33, 0.31, None));
        // More than a step apart: the user's own level.
        assert!(!mirrors(0.30, 0.33, None));
        assert!(!mirrors(1.0, 0.4, None));
        // CrossFX left a level that differs: the original wrote the endpoint since.
        assert!(mirrors(0.4, 0.4, Some(1.0)));
        // The level is the one CrossFX left: the user's own, even where it equals the real one.
        assert!(!mirrors(0.4, 0.4, Some(0.4)));
        assert!(!mirrors(0.41, 0.4, Some(0.4)));
    }

    #[test]
    fn levels_read_back_as_they_were_written_entry_by_entry() {
        let levels = Levels {
            crossfx: Some(left(1.0)),
            other: Some(Left {
                scalar: 0.35,
                name: "Динамики (FxSound Audio Enhancer)".to_owned(),
            }),
            levelled: Some(Levelled {
                devices: vec![
                    Device {
                        id: "{0.0.0.00000000}.{a}".to_owned(),
                        level: -23.97,
                        stands: 0.0,
                        balance: vec![0.0, -7.5],
                    },
                    Device {
                        id: "b".to_owned(),
                        ..Device::default()
                    },
                ],
                sliders: vec![
                    Slider {
                        id: "{0.0.0.00000000}.{v}".to_owned(),
                        level: -23.97,
                        stopped: Vec::new(),
                        heard: vec![("b".to_owned(), -13.0), ("c".to_owned(), -20.5)],
                        lowered: None,
                    },
                    Slider {
                        id: "w".to_owned(),
                        level: -6.0,
                        stopped: vec![("d".to_owned(), 0.0), ("a".to_owned(), -0.5)],
                        heard: Vec::new(),
                        lowered: Some((0.0, -6.0)),
                    },
                ],
            }),
        };
        assert_eq!(parse(&render(&levels)), levels);
        // "Stop" for the last device leaves where the slider stood for the others.
        let mut stopped = levels.clone();
        if let Some(levelled) = stopped.levelled.as_mut() {
            levelled.devices.clear();
        }
        assert_eq!(parse(&render(&stopped)), stopped);
        let one = Levels {
            other: Some(left(0.5)),
            ..Levels::default()
        };
        let text = render(&one);
        assert!(text.contains("[fxsound-other]"), "{text}");
        assert!(!text.contains("fxsound-crossfx"), "{text}");
        assert!(!text.contains("levelled"), "{text}");
        assert_eq!(parse(&text), one);
        assert_eq!(one.get(Entry::FxsoundOther), Some(&left(0.5)));
        assert_eq!(one.get(Entry::FxsoundCrossfx), None);
        assert_eq!(one.get(Entry::Cable), None);
    }

    #[test]
    fn a_file_that_is_damaged_keeps_nothing_or_only_what_reads() {
        assert_eq!(parse(""), Levels::default());
        assert_eq!(parse("not toml at all ]]"), Levels::default());
        // A table with no level, or one out of range, is nothing for that entry alone.
        let text = "[fxsound-crossfx]\nscalar = \"loud\"\n[fxsound-other]\nscalar = 1\n";
        assert_eq!(
            parse(text),
            Levels {
                crossfx: None,
                other: Some(Left {
                    scalar: 1.0,
                    name: String::new(),
                }),
                levelled: None,
            }
        );
        assert_eq!(
            parse("[fxsound-other]\nscalar = 1.5\n"),
            Levels::default(),
            "no level above 100 %"
        );
        assert_eq!(parse("[fxsound-other]\nscalar = nan\n"), Levels::default());
        // A levelled device without a level is none; one nothing says was lowered is up.
        let text = "[levelled]\ndevices = [\"a\", \"b\", \"c\"]\nlevels = [nan, -6.0]\n";
        let kept = parse(text).levelled.expect("b");
        assert_eq!(kept.devices.len(), 1);
        let b = kept.device("b").expect("b");
        assert!((b.level + 6.0).abs() < 1e-3 && b.stands == 0.0 && b.balance.is_empty());
        assert!(kept.one_is_up());
        let none = parse("[levelled]\ndevices = [\"a\"]\nlevels = []\n");
        assert_eq!(none, Levels::default());
        // Keys nobody wrote are left alone, as a later version's might be.
        assert_eq!(
            parse("version = 2\n[fxsound-other]\nscalar = 0.5\nname = \"x\"\nextra = true\n")
                .other
                .map(|left| left.scalar),
            Some(0.5)
        );
    }

    #[test]
    fn the_file_is_kept_whole_and_read_back() {
        let dir = std::env::temp_dir().join(format!("crossfx-level-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = LevelFile::at(dir.join(FILE_NAME));
        assert_eq!(file.read(), Levels::default(), "no file: nothing kept");
        let levels = Levels {
            other: Some(left(1.0)),
            ..Levels::default()
        };
        assert!(file.write(&levels));
        assert_eq!(file.read(), levels);
        let names = std::fs::read_dir(&dir).expect("the folder");
        assert_eq!(names.count(), 1, "no temporary file is left");
        let _ = std::fs::remove_dir_all(&dir);
        // What could not be kept is said: nothing goes up by it.
        std::fs::write(&dir, "a file where the folder would be").expect("written");
        assert!(!file.write(&levels));
        let _ = std::fs::remove_file(&dir);
        assert!(!LevelFile { path: None }.write(&levels));
    }

    #[test]
    fn the_user_s_file_is_crossfx_s_own_and_local_to_the_machine() {
        // T-U21's rule for this file too: only built, nothing read or written there.
        let Some(path) = LevelFile::of_user().path else {
            return;
        };
        assert!(
            path.ends_with(std::path::Path::new("CrossFX").join(FILE_NAME)),
            "{path:?}"
        );
        assert_eq!(path.parent(), Settings::local_dir().as_deref());
        assert!(
            !path
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case("fxsound")),
            "never the original's own folder: {path:?}"
        );
    }
}
