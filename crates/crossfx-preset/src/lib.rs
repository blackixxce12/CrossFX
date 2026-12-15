//! Reading and writing FxSound `.fac` preset files.
//!
//! Despite the extension the format is plain text, one `value: description` line at a time, written
//! by `valsSave()` and read by `valsRead()` in `dsp/ptutil/Vals/Valsfile.cpp`. The grammar is
//! documented in `docs/spec/11-preset-format.md`; this module implements it faithfully enough to
//! round-trip every file the original FxSound ships.
//!
//! Three quirks of the original are reproduced deliberately:
//!
//! * numbers are parsed the way C's `%d` / `%g` parse them — leading blanks are skipped and the
//!   scan stops at the first character that cannot continue the number, so `"   0: Param 0"`
//!   yields `0`;
//! * floats are written with C's `%g`, i.e. six significant digits with trailing zeros stripped;
//! * the equalizer block exists only in files of version 9 or newer.
//!
//! One thing is deliberately **not** reproduced from the file it came from: its version. The
//! writer always writes the current one, [`VALS_FILE_VERSION`], as the original's
//! `createValsFromStateInfo` does (`dsp/DfxDspPreset.cpp:278`) — a preset read from an older file
//! is saved as a current one (0.4.0 audit #46).
//!
//! Line endings are accepted as LF or CRLF, with or without a final terminator, because the files
//! in the original FxSound's tree are a mix of all three.

#![forbid(unsafe_code)]

pub mod input;
pub mod input_store;
mod store;
pub mod trash;

pub use input_store::InputPresetStore;
pub use store::{EndBands, PresetEntry, PresetFile, PresetSource, PresetStore, Store};

use crossfx_core::{EqBand, Preset, eq};
use std::fmt::Write as _;

/// Everything that can go wrong reading a preset.
#[derive(Debug, thiserror::Error)]
pub enum PresetError {
    #[error("not a preset file: first line is {found:?}, expected it to start with CLASS1")]
    NotAPreset { found: String },
    #[error("unexpected end of file at line {line}, expected {expected}")]
    UnexpectedEof { line: usize, expected: &'static str },
    #[error("line {line}: expected {expected}, found {found:?}")]
    Malformed {
        line: usize,
        expected: &'static str,
        found: String,
    },
    #[error("line {line}: element index is {found}, expected {expected}")]
    ElementOutOfOrder {
        line: usize,
        found: i64,
        expected: usize,
    },
    #[error("preset has no name")]
    MissingName,
    /// A name the store's list does not hold. Its own variant rather than a `Malformed` at line
    /// zero, because the string reaches the command line and D-Bus, and "line 0: expected a known
    /// preset name" describes a file that was never opened.
    #[error("no preset named {0:?}")]
    Unknown(String),
    /// A name whose file is already another listed preset's. The two names differ only in
    /// characters a filename cannot hold — `Mu:sic` and `Music` are both `Music.fac` — or, on
    /// Windows, whose NTFS folds case, only in case; or the file is there already and listed
    /// under the name inside it, as a hand-copied `Rock.fac` that calls itself "Rock Concert" is.
    /// Writing the second would replace the first's file, or share its autosave when the first is
    /// a factory preset kept under a numbered name, and the list would show one name where two
    /// had been saved. [`crate::Store::save_as`] and [`crate::Store::rename`] refuse it instead.
    ///
    /// Or the volume finds a file under the name that it keeps under another: on Windows
    /// `ROCKCO~1.fac` once NTFS has given `Rock Concert Live.fac` that 8.3 short name. Then
    /// `existing` is the listed preset whose file, autosave or export that is, or, when it is no
    /// listed preset's, the file's own name; [`crate::Store::autosave`] and
    /// [`crate::Store::export`] refuse to write over it too.
    #[error("{name:?} and {existing:?} would share the file {file}")]
    SharedFile {
        name: String,
        existing: String,
        file: String,
    },
    #[error("{0} equalizer bands, the engine supports at most {max}", max = eq::MAX_BANDS)]
    TooManyBands(usize),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The literal first line of every preset file.
const MAGIC: &str = "CLASS1";
/// `VALS_NUM_MAIN_PARAMS`.
const NUM_MAIN_PARAMS: usize = 6;
/// `VALS_NUM_ELEMENT_PARAMS`.
const NUM_ELEMENT_PARAMS: usize = 7;
/// `DFXG_VALS_NUM_APP_DEPEND_INTS`.
const NUM_APP_INTS: usize = 7;
/// The first version that carries an equalizer block.
const EQ_MIN_VERSION: f32 = 9.0;
/// The version every file is written as: `DFXG_VALS_FILE_VERSION` (`dsp/DfxDspPreset.cpp:53`).
pub const VALS_FILE_VERSION: f32 = 9.0;
/// The first version with a bass boost (`dsp/DfxDspPreset.cpp:206-210`).
const BASS_MIN_VERSION: f32 = 3.0;
/// The first version with a headphone flag (`dsp/DfxDspPreset.cpp:226-229`).
const HEADPHONE_MIN_VERSION: f32 = 4.0;
/// `DFXG_VALS_APP_DEPEND_HEADPHONE_INDEX`.
const HEADPHONE_APP_INT: usize = 5;
/// `DFXG_MAX_PRESET_NAME_LENGTH`: what the file format can hold.
pub const MAX_NAME_LEN: usize = 128;

/// Characters stripped from a preset name before it is used, from
/// `FxController::sanitizePresetName` (`fxsound/Source/GUI/FxController.cpp:378`).
///
/// This is the Windows reserved-filename set and it stays reserved on Linux, because a preset name
/// becomes a `.fac` filename (`FxController.cpp:805-808`) and preset files are meant to travel
/// between the two platforms. NUL is stripped as well: no filesystem takes it, and the original
/// never had to say so because a Windows text field cannot type it.
pub const PRESET_NAME_RESERVED: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// Preset names are truncated to this many characters (`FxController.cpp:380-383`, and the
/// interactive editor's `setInputRestrictions(64)` at `FxPresetNameEditor.cpp:52`). Shorter than
/// [`MAX_NAME_LEN`], which is what the *file* can carry; this is what a person may type.
pub const MAX_PRESET_NAME_LEN: usize = 64;

/// Steps 1 and 2 of `FxController::sanitizePresetName` (`FxController.cpp:377-391`): strip the
/// reserved characters, then truncate to [`MAX_PRESET_NAME_LEN`] characters. Surrounding
/// whitespace goes too, because a name that is only spaces is not a name and a trailing space is
/// a filename nobody can see.
///
/// Control characters — a line break, a tab, a carriage return — become a space, a run of them
/// one space, the way the calibration wizard cleans the name it makes. A Windows text field
/// cannot type them, so the original never had to; a pasted `--save_preset="$(xclip -o)"`, a
/// D-Bus call or an imported file's name can. The `.fac` format keeps the name on a line of its
/// own, so a line break in it wrote a file no reader could parse: the preset saved, vanished
/// from the list and could be neither picked nor renamed nor deleted.
///
/// The one sanitiser for every route a name takes to disk. 0.3.0 had two — the command line
/// stripped nine characters and the store replaced three with underscores — and a name typed
/// with a `:` in the window became a file the original could not open. Step 3, the
/// case-insensitive collision check against the existing names (`FxModel.cpp:142-153`), needs the
/// preset list and so belongs to the controller. The order matters and is why
/// `--save_preset="Mu:sic"` is a no-op when a preset named `Music` exists: stripping the `:`
/// produces the collision (`docs/COMMAND_LINE_OPTIONS.md:52`).
#[must_use]
pub fn sanitise_preset_name(name: &str) -> String {
    let mut stripped = String::with_capacity(name.len());
    let mut after_control = false;
    for c in name.chars() {
        if c == '\0' || PRESET_NAME_RESERVED.contains(&c) {
            continue;
        }
        if c.is_control() {
            if !after_control {
                stripped.push(' ');
            }
            after_control = true;
        } else {
            stripped.push(c);
            after_control = false;
        }
    }
    let cut: String = stripped.trim().chars().take(MAX_PRESET_NAME_LEN).collect();
    cut.trim_end().to_owned()
}

/// The most bytes a preset name may take in a `.fac` file: the original's reader takes the name
/// line with `fgets(…, LINE_LENGTH = 128, …)` (`dsp/ptutil/VALS/Valsfile.cpp:38`, `:320-331`),
/// which keeps 127 bytes and the newline has to be one of them, and then drops the name's last byte
/// as that newline. A name of 126 bytes comes back whole; one byte longer and the original cuts it,
/// reads the rest of the line as the next field, and every field after it lands one line late.
pub const MAX_NAME_BYTES: usize = 126;

/// A name for a preset about to be **created** — Save New Preset, Rename Preset, `--save_preset`,
/// an import, the calibration wizard's — made safe for the original and CrossFX alike to read
/// (0.4.0 audit #15): [`sanitise_preset_name`], then cut to [`MAX_NAME_BYTES`] on a character
/// boundary.
///
/// Sixty-four characters is what the original's editor allows, but its file reader counts bytes:
/// sixty-four Cyrillic letters are 128 bytes, and the original read a preset with such a
/// name back shifted by a line. Only new names are cut. A preset already on disk keeps its name
/// and its files — the autosave and export paths come from [`sanitise_preset_name`], which is
/// unchanged — so nothing that exists is orphaned.
///
/// A name whose part before the first dot is one of the names Windows 10 reserves for devices
/// (`CON`, `PRN`, `AUX`, `NUL`, `COM0`–`COM9`, `LPT0`–`LPT9`, in any case, and the superscript
/// forms `COM¹`–`COM³` and `LPT¹`–`LPT³`) gets a `_` after that part: `Aux` is saved as `Aux_`,
/// `Con.mix` as `Con_.mix`. There `Aux.fac` is the device, not a file, and the save, the rename
/// and the export all failed. The rule holds on every platform, because a folder of presets is
/// carried from one to the other.
#[must_use]
pub fn new_preset_name(name: &str) -> String {
    let mut name = sanitise_preset_name(name);
    if let Some(end) = windows_device_name_end(&name) {
        name.insert(end, '_');
        // The `_` is one character more than the 64 the name was cut to.
        name = name.chars().take(MAX_PRESET_NAME_LEN).collect();
        name.truncate(name.trim_end().len());
    }
    if name.len() > MAX_NAME_BYTES {
        let mut end = MAX_NAME_BYTES;
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
        name.truncate(name.trim_end().len());
    }
    name
}

/// Where a `_` goes to keep the file made of `name` from being a Windows 10 device: the byte
/// after the part of `name` before its first dot — trailing spaces left out, Windows ignores them
/// there — when that part is a reserved device name, whatever its case. Windows reads
/// `Aux.v2.fac` as the device too, and so the extension the store adds makes no difference.
fn windows_device_name_end(name: &str) -> Option<usize> {
    let head = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = head.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || {
        // `COM` or `LPT` and one digit, the superscript digits `COM¹`–`COM³` included.
        let mut chars = upper.chars();
        let prefix: String = chars.by_ref().take(3).collect();
        let digit = chars.next();
        (prefix == "COM" || prefix == "LPT")
            && chars.next().is_none()
            && digit.is_some_and(|d| matches!(d, '0'..='9' | '¹' | '²' | '³'))
    };
    reserved.then_some(head.len())
}

/// The two prefixes an installed CrossFX's presets are looked for under — only these, see the
/// manual page's FILES — in their usual order.
#[cfg(not(windows))]
const INSTALL_PREFIXES: [&str; 2] = ["/usr", "/usr/local"];

/// Where an installed CrossFX keeps its shared presets, `<prefix>/share/crossfx`
/// ([`crossfx_core::identity::DIR_NAME`]), in the order the stores search them: the prefix the running binary is installed under first, then the other.
///
/// The order decides which copy a binary gets when both prefixes hold presets — a distribution
/// package under `/usr` and the tarball under `/usr/local`, say. A factory preset found in two
/// directories is listed from the first ([`Store`]), and so is a voice preset, so with `/usr`
/// always first a 0.4.0 binary under `/usr/local` ran with an older package's revoiced genre
/// presets and voice presets instead of its own. A binary under neither prefix — the source tree,
/// or a tarball unpacked elsewhere — keeps the usual order.
#[must_use]
pub fn install_data_dirs() -> Vec<std::path::PathBuf> {
    install_data_dirs_for(std::env::current_exe().ok().as_deref())
}

/// [`install_data_dirs`] for a binary at `exe`: on Windows, the directory the installer put
/// `crossfx.exe` in, whose `presets` folder holds the factory presets beside it.
#[cfg(windows)]
fn install_data_dirs_for(exe: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
    exe.and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf)
        .into_iter()
        .collect()
}

/// [`install_data_dirs`] for a binary at `exe`.
#[cfg(not(windows))]
fn install_data_dirs_for(exe: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
    use std::path::Path;
    // `<prefix>/bin/crossfx`: the prefix is two above the executable.
    let own = exe.and_then(Path::parent).and_then(Path::parent);
    let mut prefixes = INSTALL_PREFIXES.map(Path::new);
    // Stable, so the prefix that is not the binary's keeps its place behind it.
    prefixes.sort_by_key(|prefix| Some(*prefix) != own);
    prefixes
        .into_iter()
        .map(|prefix| prefix.join("share").join(crossfx_core::identity::DIR_NAME))
        .collect()
}

/// The checkout a binary at `exe` runs from, if it runs from one: `<root>/target/debug/crossfx` or
/// `<root>/target/release/crossfx`, where `cargo build` and `cargo run` put it, with `Cargo.toml` a
/// file in `<root>` and `assets/presets` a directory. Its presets are then the ones a developer
/// gets, before any an installed package left: both stores search it first
/// (`PresetStore::with_default_dirs`, [`input::InputPreset::default_dirs`]), and it is the rule
/// `crossfx --self-test` tells a development build from an installed one by, so the two agree.
///
/// The directory names decide; the files only confirm that the checkout is there. A depth would
/// not do: three directories above the Windows installers'
/// `C:\Program Files\CrossFX\crossfx.exe` is `C:\`, where every signed-in account may make a
/// folder, and an `assets\presets` made there stood in for the installed presets of every account
/// on the machine — a planted "General" or "Clean Voice", the default presets, played in their
/// place, administrators' included. Nor would a `Cargo.toml` three directories up: only an
/// administrator may make a file in `C:\`, but the root of a second drive formatted by Windows
/// usually lets any account make one, and a copy from the .zip may be unpacked three levels below
/// any folder. No installation has cargo's `target/<profile>` layout. (A cross build's
/// `target/<triple>/<profile>/crossfx` is not recognised, and never was: three directories above
/// it is `target`.)
#[must_use]
pub fn source_tree_of(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let profile = exe.parent()?;
    let target = profile.parent()?;
    let root = target.parent()?;
    (is_named(profile, &["debug", "release"])
        && is_named(target, &["target"])
        && root.join("Cargo.toml").is_file()
        && root.join("assets").join("presets").is_dir())
    .then(|| root.to_path_buf())
}

/// Whether the last component of `dir` is one of `names`: exactly, except on Windows, whose file
/// names are matched without regard to case, so that `Target\Release` is cargo's `target\release`.
fn is_named(dir: &std::path::Path, names: &[&str]) -> bool {
    dir.file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| {
            names.iter().any(|want| {
                if cfg!(windows) {
                    name.eq_ignore_ascii_case(want)
                } else {
                    name == *want
                }
            })
        })
}

/// Every directory the shipped presets of each of `kinds` — `Factsoft`, `BonusPresets`, `Input` —
/// are looked for in, in search order: the checkout's when the binary runs from one
/// ([`source_tree_of`]), so that a developer running out of `target/release` gets the presets in
/// the working tree rather than the ones an installed package left behind; then each install
/// prefix's, the binary's own first ([`install_data_dirs`]).
///
/// The one list both stores search, the `.fac` one ([`Store`]) and the voice one
/// ([`input::InputPreset::default_dirs`]), so the rule for what counts as a checkout lives in
/// one place.
pub(crate) fn shipped_preset_dirs(kinds: &[&str]) -> Vec<std::path::PathBuf> {
    shipped_preset_dirs_for(std::env::current_exe().ok().as_deref(), kinds)
}

/// [`shipped_preset_dirs`] for a binary at `exe`.
fn shipped_preset_dirs_for(
    exe: Option<&std::path::Path>,
    kinds: &[&str],
) -> Vec<std::path::PathBuf> {
    let checkout = exe.and_then(source_tree_of).map(|root| root.join("assets"));
    checkout
        .into_iter()
        .chain(install_data_dirs_for(exe))
        .flat_map(|data| {
            kinds
                .iter()
                .map(move |kind| data.join("presets").join(kind))
        })
        .collect()
}

/// Parse a `.fac` file.
///
/// `bytes` rather than `&str` because the name line is raw UTF-8 written by a narrow `fprintf`
/// while the rest of the file is ASCII; a file with an invalid byte in the name should still load
/// with the name lossily decoded rather than failing outright.
pub fn parse(bytes: &[u8]) -> Result<Preset, PresetError> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = Lines::new(&text);

    // Line 1 — read, validated on its first whitespace-delimited token, then discarded.
    let magic = lines.next_line("the CLASS1 header")?;
    if magic.split_whitespace().next() != Some(MAGIC) {
        return Err(PresetError::NotAPreset {
            found: magic.to_owned(),
        });
    }

    let version = lines.next_f32("the version")?;

    // Line 3 is the preset name: raw bytes, no `value:` prefix.
    let name = lines.next_line("the preset name")?.trim_end().to_owned();
    if name.is_empty() {
        return Err(PresetError::MissingName);
    }

    // The double-params flag only exists from version 2 onwards.
    let double_params = if version > 1.0 {
        lines.next_i64("the double-params flag")? != 0
    } else {
        false
    };

    let total_elements = lines.next_i64("the element count")?.max(0) as usize;

    let mut main_midi = [0_u8; NUM_MAIN_PARAMS];
    for slot in &mut main_midi {
        *slot = lines.next_i64("a Main value")?.clamp(0, 127) as u8;
        if double_params {
            lines.next_i64("a Main_2 value")?;
        }
    }

    // Every shipped preset has exactly one element whose seven params are zero, but the format
    // allows any number and the reader is strict about their ordering.
    let mut element_params = [0_i32; NUM_ELEMENT_PARAMS];
    for element in 0..total_elements {
        let index = lines.next_i64("an element index")?;
        if index != element as i64 {
            return Err(PresetError::ElementOutOfOrder {
                line: lines.line_no,
                found: index,
                expected: element,
            });
        }
        for slot in &mut element_params {
            let value = lines.next_i64("an element parameter")? as i32;
            // Only the first element's params are kept; the format allows more, no preset uses them.
            if element == 0 {
                *slot = value;
            }
            if double_params {
                lines.next_i64("a Param_2 value")?;
            }
        }
    }

    let num_ints = lines.next_i64("the app-dependent integer count")?.max(0) as usize;
    let num_reals = lines.next_i64("the app-dependent real count")?.max(0) as usize;
    let num_strings = lines.next_i64("the app-dependent string count")?.max(0) as usize;

    let mut app_ints = [0_i32; NUM_APP_INTS];
    for i in 0..num_ints {
        let value = lines.next_i64("an app-dependent integer")? as i32;
        if let Some(slot) = app_ints.get_mut(i) {
            *slot = value;
        }
    }
    for _ in 0..num_reals {
        lines.next_f32("an app-dependent real")?;
    }
    for _ in 0..num_strings {
        lines.next_line("a string label")?;
        lines.next_line("a string value")?;
    }

    // The equalizer block. The writer emits it whenever it holds an EQ handle; the reader only
    // looks for it from version 9 on, and that is the behaviour that matters for compatibility.
    let eq_block = version >= EQ_MIN_VERSION && !lines.is_exhausted();
    let (eq_bands, eq_on) = if eq_block {
        let num_bands = lines.next_i64("the band count")?.max(0) as usize;
        if num_bands > eq::MAX_BANDS {
            return Err(PresetError::TooManyBands(num_bands));
        }
        let on = lines.next_i64("the equalizer on/off flag")? != 0;
        let mut bands = Vec::with_capacity(num_bands);
        for _ in 0..num_bands {
            lines.next_line("a Band label")?;
            let center_hz = lines.next_f32("a band centre frequency")?;
            let boost_db = lines.next_f32("a band boost/cut")?;
            bands.push(EqBand::new(center_hz, boost_db));
        }
        (bands, on)
    } else {
        (eq::default_bands(), true)
    };

    // What an older file does not carry, read the way the original reads it
    // (`dsp/DfxDspPreset.cpp:206-229`), so that saving it again — always as the current version —
    // writes what it meant rather than whatever its slots happened to hold.
    if version < BASS_MIN_VERSION {
        main_midi[crossfx_core::Effect::Bass.vals_index()] = 0;
        app_ints[crossfx_core::Effect::Bass.app_depend_index()] = 0;
    }
    if version < HEADPHONE_MIN_VERSION {
        app_ints[HEADPHONE_APP_INT] = 0;
    }

    Ok(Preset {
        name,
        version,
        main_midi,
        app_ints,
        element_params,
        eq_bands,
        eq_on,
    })
}

/// Serialise a preset back to `.fac` text with LF line endings.
///
/// Byte-identical to what the original writes for any preset it produced, apart from the line
/// ending: the original opens the file in text mode so it emits CRLF. Files in the original
/// tree use both, and the reader accepts either.
///
/// Always as the current version, [`VALS_FILE_VERSION`], whatever `preset.version` says, and so
/// always with the double-params line and the equalizer block its reader expects (0.4.0 audit
/// #46). Writing the version a preset was read with, as this did, made a re-saved version 7 file
/// one whose equalizer block the reader skips — an imported preset lost its curve the moment it
/// was saved — and a version 1 file one whose double-params line the reader takes for the element
/// count, so every field after it shifted.
#[must_use]
pub fn write(preset: &Preset) -> String {
    let mut out = String::with_capacity(1024);

    let _ = writeln!(out, "CLASS1 : Effect Type");
    let _ = writeln!(out, "{}: Version", format_g(VALS_FILE_VERSION));
    let _ = writeln!(out, "{}", one_line(&preset.name));
    let _ = writeln!(out, "0: Double Params Flag");
    let _ = writeln!(out, "1: Total number of elements");

    for (i, value) in preset.main_midi.iter().enumerate() {
        let _ = writeln!(out, "{value}: Main {i}");
    }

    let _ = writeln!(out, "0: Element Number");
    for (i, value) in preset.element_params.iter().enumerate() {
        let _ = writeln!(out, "   {value}: Param {i}");
    }

    let _ = writeln!(
        out,
        "{NUM_APP_INTS}: Number of Application Dependent Integers"
    );
    let _ = writeln!(out, "0: Number of Application Dependent Reals");
    let _ = writeln!(out, "0: Number of Application Dependent Strings");
    for (i, value) in preset.app_ints.iter().enumerate() {
        let _ = writeln!(out, "{value}: Integer[{i}]");
    }

    let _ = writeln!(out, "{}: Number of EQ Bands", preset.eq_bands.len());
    let _ = writeln!(out, "{}: On/Off Flag", i32::from(preset.eq_on));
    for (i, band) in preset.eq_bands.iter().enumerate() {
        let _ = writeln!(out, "Band {}", i + 1);
        let _ = writeln!(out, "   {}: CF", format_g(band.center_hz));
        let _ = writeln!(out, "   {}: Boost/Cut", format_g(band.boost_db));
    }

    out
}

/// `name` as the one line the `.fac` format keeps it on: each run of line breaks a space, as
/// [`sanitise_preset_name`] makes them.
///
/// A line break inside the name would end its line early — the rest of the name read as the
/// double-params flag, and the file unreadable. Every route to a name cleans it first; this is
/// the writer never producing a file it cannot read, whatever it is handed. Only line breaks: a
/// tab a 0.3.0 name may hold reads back as it was written, and changing it would rename the
/// preset under the settings that select it.
fn one_line(name: &str) -> std::borrow::Cow<'_, str> {
    if !name.contains(['\n', '\r']) {
        return std::borrow::Cow::Borrowed(name);
    }
    let mut out = String::with_capacity(name.len());
    let mut after_break = false;
    for c in name.chars() {
        if matches!(c, '\n' | '\r') {
            if !after_break {
                out.push(' ');
            }
            after_break = true;
        } else {
            out.push(c);
            after_break = false;
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Read a preset from disk, taking the display name from the file stem when the file itself
/// carries a different one — which is what the shipping application shows.
pub fn load(path: &std::path::Path) -> Result<Preset, PresetError> {
    let bytes = std::fs::read(path)?;
    parse(&bytes)
}

/// Write a preset to disk, creating parent directories as needed.
///
/// A durable replace rather than a plain write: this is the one function every preset write goes
/// through, including the autosave that fires on each preset switch with unsaved edits and again
/// on shutdown, so an interrupted one would regularly leave a truncated `.fac` where a readable
/// preset used to be.
pub fn save(preset: &Preset, path: &std::path::Path) -> Result<(), PresetError> {
    crossfx_core::atomic::write(path, write(preset).as_bytes())?;
    Ok(())
}

/// As [`save`], but keeps the previous contents as `<path>.fac.bak`.
///
/// For the paths where a *user* replaces a preset they authored. The autosave deliberately does
/// not use this: it rewrites the same files continuously and would bury the directory in copies.
pub fn save_with_backup(preset: &Preset, path: &std::path::Path) -> Result<(), PresetError> {
    crossfx_core::atomic::write_with_backup(path, write(preset).as_bytes())?;
    Ok(())
}

/// C's `%g` with the default precision of six significant digits.
///
/// Used for every float the format carries, so that `62.5` stays `62.5`, `13000` stays `13000`
/// and `4.7244094` becomes `4.72441`.
#[must_use]
pub fn format_g(value: f32) -> String {
    const PRECISION: i32 = 6;

    if value == 0.0 {
        return "0".to_owned();
    }
    if !value.is_finite() {
        return if value.is_nan() {
            "nan".to_owned()
        } else if value > 0.0 {
            "inf".to_owned()
        } else {
            "-inf".to_owned()
        };
    }

    // The exponent %g uses to decide between %e and %f is the one of the *rounded* value.
    let exponent = {
        let raw = f64::from(value.abs()).log10().floor() as i32;
        // Rounding to `PRECISION` significant digits can carry into the next decade (9.999996 -> 10).
        let scale = 10_f64.powi(PRECISION - 1 - raw);
        let rounded = (f64::from(value.abs()) * scale).round() / scale;
        if rounded.log10().floor() as i32 > raw {
            raw + 1
        } else {
            raw
        }
    };

    if !(-4..PRECISION).contains(&exponent) {
        let formatted = format!("{:.*e}", (PRECISION - 1) as usize, value);
        let (mantissa, exp) = formatted
            .split_once('e')
            .unwrap_or((formatted.as_str(), "0"));
        let mantissa = trim_trailing_zeros(mantissa);
        let exp: i32 = exp.parse().unwrap_or(0);
        format!(
            "{mantissa}e{}{:02}",
            if exp < 0 { '-' } else { '+' },
            exp.abs()
        )
    } else {
        let decimals = (PRECISION - 1 - exponent).max(0) as usize;
        trim_trailing_zeros(&format!("{value:.decimals$}"))
    }
}

fn trim_trailing_zeros(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s.to_owned()
    }
}

/// A line-at-a-time cursor that parses numbers the way C's `scanf` does.
struct Lines<'a> {
    inner: std::iter::Peekable<std::str::Lines<'a>>,
    line_no: usize,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            // `str::lines` already treats \r\n as a terminator and tolerates a missing final one.
            inner: text.lines().peekable(),
            line_no: 0,
        }
    }

    fn is_exhausted(&mut self) -> bool {
        self.inner.peek().is_none()
    }

    fn next_line(&mut self, expected: &'static str) -> Result<&'a str, PresetError> {
        self.line_no += 1;
        self.inner.next().ok_or(PresetError::UnexpectedEof {
            line: self.line_no,
            expected,
        })
    }

    fn next_i64(&mut self, expected: &'static str) -> Result<i64, PresetError> {
        let line = self.next_line(expected)?;
        scan_i64(line).ok_or_else(|| PresetError::Malformed {
            line: self.line_no,
            expected,
            found: line.to_owned(),
        })
    }

    fn next_f32(&mut self, expected: &'static str) -> Result<f32, PresetError> {
        let line = self.next_line(expected)?;
        scan_f32(line).ok_or_else(|| PresetError::Malformed {
            line: self.line_no,
            expected,
            found: line.to_owned(),
        })
    }
}

/// C `%d`: skip blanks, take an optional sign and the digits that follow.
fn scan_i64(line: &str) -> Option<i64> {
    let s = line.trim_start();
    let mut end = 0;
    let bytes = s.as_bytes();
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    let digits_start = end;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == digits_start {
        return None;
    }
    s[..end].parse().ok()
}

/// C `%g`: skip blanks, then take a float, stopping at the first character that cannot extend it.
fn scan_f32(line: &str) -> Option<f32> {
    let s = line.trim_start();
    let bytes = s.as_bytes();
    let mut end = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    let mut seen_digit = false;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
        seen_digit = true;
    }
    if end < bytes.len() && bytes[end] == b'.' {
        end += 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
            seen_digit = true;
        }
    }
    if !seen_digit {
        return None;
    }
    // Optional exponent, but only if it is well-formed; otherwise it is not part of the number.
    if end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let mut probe = end + 1;
        if matches!(bytes.get(probe), Some(b'+' | b'-')) {
            probe += 1;
        }
        let exp_digits = probe;
        while probe < bytes.len() && bytes[probe].is_ascii_digit() {
            probe += 1;
        }
        if probe > exp_digits {
            end = probe;
        }
    }
    // A literal `nan` or `inf` cannot get this far — the scan above requires an ASCII digit —
    // but an overflowing magnitude can: `1e40` parses cleanly to `+inf`. That value rides into
    // the preset, and the moment the application autosaves it, `format_g` writes it back as C's
    // `%g` spelling of infinity, which this scanner then refuses. One bad import makes the
    // preset permanently unreadable, by CrossFX and by the original alike. Refusing it
    // here turns it into an error the user is told about at import time instead.
    s[..end]
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::Effect;

    /// A complete version 9 preset, written out here rather than read from `assets/presets`.
    ///
    /// The tests below are about the grammar and about which Main slot feeds which effect, and
    /// neither has anything to do with how a particular preset is voiced. Reading a shipped `.fac`
    /// for its expected numbers turned every retune of that file into a test failure, and the
    /// tempting way out — editing the preset back — would have changed the product to suit the
    /// suite. The shipped files are still covered, by `round_trips_every_shipped_preset` below and
    /// by the checks in `crossfx-dsp`, both of which assert properties rather than particular
    /// values.
    ///
    /// The shape is deliberately that of a real file: leading blanks on the indented lines, a
    /// fractional first-band gain to exercise the `%g` scan, and a zero on the last band.
    const FIXTURE: &str = "\
CLASS1 : Effect Type
9: Version
Fixture
0: Double Params Flag
1: Total number of elements
50: Main 0
20: Main 1
0: Main 2
0: Main 3
60: Main 4
60: Main 5
0: Element Number
   0: Param 0
   0: Param 1
   0: Param 2
   0: Param 3
   0: Param 4
   0: Param 5
   0: Param 6
7: Number of Application Dependent Integers
0: Number of Application Dependent Reals
0: Number of Application Dependent Strings
1: Integer[0]
1: Integer[1]
0: Integer[2]
1: Integer[3]
1: Integer[4]
0: Integer[5]
2: Integer[6]
10: Number of EQ Bands
1: On/Off Flag
Band 1
   62.5: CF
   4.72441: Boost/Cut
Band 2
   115: CF
   3: Boost/Cut
Band 3
   215: CF
   1: Boost/Cut
Band 4
   400: CF
   0: Boost/Cut
Band 5
   900: CF
   -2: Boost/Cut
Band 6
   1600: CF
   0: Boost/Cut
Band 7
   2900: CF
   1: Boost/Cut
Band 8
   5200: CF
   2: Boost/Cut
Band 9
   9000: CF
   1.5: Boost/Cut
Band 10
   13000: CF
   0: Boost/Cut
";

    #[test]
    fn parses_every_field_of_a_version_9_file() {
        let preset = parse(FIXTURE.as_bytes()).expect("parse the fixture");
        assert_eq!(preset.name, "Fixture");
        assert_eq!(preset.version, 9.0);
        // "50: Main 0" .. "60: Main 5"
        assert_eq!(preset.main_midi, [50, 20, 0, 0, 60, 60]);
        assert_eq!(preset.app_ints, [1, 1, 0, 1, 1, 0, 2]);
        assert_eq!(preset.element_params, [0; 7]);
        assert_eq!(preset.eq_bands.len(), 10);
        assert!(preset.eq_on);
        assert_eq!(preset.eq_bands[0], EqBand::new(62.5, 4.72441));
        assert_eq!(preset.eq_bands[9], EqBand::new(13000.0, 0.0));
    }

    #[test]
    fn effect_values_use_the_right_slot() {
        let preset = parse(FIXTURE.as_bytes()).expect("parse");
        // Main 0 = 50 is Fidelity, Main 1 = 20 is Surround, Main 3 = 0 is Ambience.
        assert!((preset.effect(Effect::Fidelity) - 50.0 / 127.0).abs() < 1e-6);
        assert!((preset.effect(Effect::Surround) - 20.0 / 127.0).abs() < 1e-6);
        assert_eq!(preset.effect(Effect::Ambience), 0.0);
        assert!((preset.effect(Effect::DynamicBoost) - 60.0 / 127.0).abs() < 1e-6);
        assert!((preset.effect(Effect::Bass) - 60.0 / 127.0).abs() < 1e-6);
    }

    #[test]
    fn scan_follows_c_conversion_rules() {
        assert_eq!(scan_i64("   0: Param 0"), Some(0));
        assert_eq!(scan_i64("-1: Boost/Cut"), Some(-1));
        assert_eq!(scan_i64("50: Main 0"), Some(50));
        assert_eq!(scan_i64("Band 1"), None);
        assert_eq!(scan_f32("   62.5: CF"), Some(62.5));
        assert_eq!(scan_f32("   4.72441: Boost/Cut"), Some(4.72441));
        assert_eq!(scan_f32("9: Version"), Some(9.0));
        assert_eq!(scan_f32("1e3: x"), Some(1000.0));
        // A bare `e` that is not a valid exponent must not be swallowed.
        assert_eq!(scan_f32("12etc"), Some(12.0));
    }

    #[test]
    fn format_g_matches_c() {
        assert_eq!(format_g(0.0), "0");
        assert_eq!(format_g(9.0), "9");
        assert_eq!(format_g(62.5), "62.5");
        assert_eq!(format_g(13000.0), "13000");
        assert_eq!(format_g(-1.0), "-1");
        assert_eq!(format_g(4.724_409_5), "4.72441");
        assert_eq!(format_g(0.5), "0.5");
        // Six significant digits, then %e above 1e6.
        assert_eq!(format_g(1_000_000.0), "1e+06");
        assert_eq!(format_g(0.000_012_345_6), "1.23456e-05");
    }

    #[test]
    fn rejects_a_file_that_is_not_a_preset() {
        let err = parse(b"hello\nworld\n").unwrap_err();
        assert!(matches!(err, PresetError::NotAPreset { .. }));
    }

    #[test]
    fn accepts_crlf_and_a_missing_final_newline() {
        let crlf = FIXTURE.replace('\n', "\r\n");
        let parsed = parse(crlf.as_bytes()).expect("parse CRLF");
        assert_eq!(parsed.name, "Fixture");

        let truncated = FIXTURE.trim_end_matches('\n');
        let parsed = parse(truncated.as_bytes()).expect("parse without final newline");
        assert_eq!(parsed.eq_bands.len(), 10);
    }

    #[test]
    fn round_trips_every_shipped_preset() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/presets")
            .canonicalize()
            .expect("assets/presets exists");

        let mut checked = 0;
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("read preset dir") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("fac") {
                    continue;
                }

                let bytes = std::fs::read(&path).expect("read preset");
                let first = parse(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let text = write(&first);
                let second = parse(text.as_bytes())
                    .unwrap_or_else(|e| panic!("{} re-parse: {e}", path.display()));

                assert_eq!(first, second, "{} did not round trip", path.display());
                checked += 1;
            }
        }
        assert!(checked >= 30, "only found {checked} presets to check");
    }

    #[test]
    fn a_gain_that_overflows_an_f32_is_refused_rather_than_becoming_infinity() {
        // Before this was rejected the value became `+inf`, survived into the running preset, and
        // was written back by `format_g` in a spelling neither this parser nor the original can
        // read — so a single bad import cost the user the preset for good.
        let good = parse(FIXTURE.as_bytes()).expect("the fixture parses");

        let poisoned = FIXTURE.to_owned();
        let first_band = good.eq_bands[0].boost_db;
        let needle = crate::format_g(first_band);
        assert!(
            poisoned.contains(&needle),
            "the fixture should contain the first band's gain as written"
        );
        let poisoned = poisoned.replacen(&needle, "1e40", 1);

        let err = parse(poisoned.as_bytes()).expect_err("1e40 must not parse");
        assert!(
            matches!(err, PresetError::Malformed { .. }),
            "expected a Malformed error, got {err:?}"
        );
    }

    #[test]
    fn every_value_a_preset_can_carry_survives_being_written_and_read_again() {
        // The property the previous test protects: `parse` and `write` are inverses over exactly
        // the set of values `parse` can produce.
        let preset = parse(FIXTURE.as_bytes()).expect("parse");
        let text = write(&preset);
        let again = parse(text.as_bytes()).expect("reparse what we just wrote");
        assert_eq!(preset, again);
        for band in &again.eq_bands {
            assert!(band.boost_db.is_finite() && band.center_hz.is_finite());
        }
    }

    #[test]
    fn surrounding_whitespace_is_not_part_of_a_preset_name() {
        // A trailing space is a filename nobody can see, and a name that is only spaces is not a
        // name. Spaces inside stay: "Bass Boost" is a shipped preset.
        assert_eq!(sanitise_preset_name("  Rock  "), "Rock");
        assert_eq!(sanitise_preset_name("Bass  Boost"), "Bass  Boost");
        assert_eq!(sanitise_preset_name("   "), "");
    }

    #[test]
    fn nul_is_stripped_like_a_reserved_character() {
        // Not in the original's list only because a Windows text field cannot type it; no
        // filesystem takes it, and `--save_preset` can be handed one by a script.
        assert_eq!(sanitise_preset_name("a\0b"), "ab");
        assert_eq!(sanitise_preset_name("\0"), "");
    }

    #[test]
    fn control_characters_become_a_space_and_a_run_of_them_one_space() {
        // A multi-line string pasted into `--save_preset="$(xclip -o)"` used to come through
        // whole, and the `.fac` it was saved to could not be read back.
        assert_eq!(
            sanitise_preset_name("Line one\nLine two"),
            "Line one Line two"
        );
        assert_eq!(
            sanitise_preset_name("Line one\r\nLine two\n"),
            "Line one Line two"
        );
        assert_eq!(sanitise_preset_name("\tRock\x7f"), "Rock");
        assert_eq!(sanitise_preset_name("a\u{85}b"), "a b", "C1 controls too");
        assert_eq!(sanitise_preset_name("\n\r\t"), "");
        assert_eq!(new_preset_name("Line one\nLine two"), "Line one Line two");
        // NUL is still stripped, not spaced: it never separated two words.
        assert_eq!(sanitise_preset_name("a\0b"), "ab");
    }

    #[test]
    fn a_name_with_a_line_break_is_written_as_a_file_that_reads_back() {
        // Every route cleans a name first; the writer still never produces a file it cannot
        // parse, whatever it is handed.
        let preset = Preset {
            name: "Line one\r\nLine two\r".into(),
            ..Preset::default()
        };
        let again = parse(write(&preset).as_bytes()).expect("reparse what we just wrote");
        assert_eq!(again.name, "Line one Line two");
        // A tab is left as it is: it reads back, and a 0.3.0 name may hold one.
        let tabbed = Preset {
            name: "a\tb".into(),
            ..Preset::default()
        };
        assert_eq!(
            parse(write(&tabbed).as_bytes()).expect("reparse").name,
            "a\tb"
        );
        assert_eq!(again.main_midi, preset.main_midi);
        assert_eq!(again.eq_bands, preset.eq_bands);
    }

    #[test]
    fn every_reserved_character_is_stripped_wherever_it_sits() {
        for c in PRESET_NAME_RESERVED {
            assert_eq!(
                sanitise_preset_name(&format!("{c}Ro{c}ck{c}")),
                "Rock",
                "{c:?}"
            );
        }
        assert_eq!(sanitise_preset_name(r#"<>:"/\|?*"#), "");
        // And nothing else is: the set is deliberately the Windows one, not the shell's, and a
        // shipped preset is called R&B.
        assert_eq!(sanitise_preset_name("R&B"), "R&B");
        assert_eq!(
            sanitise_preset_name("Naïve 'Jazz' (live) #2"),
            "Naïve 'Jazz' (live) #2"
        );
    }

    #[test]
    fn a_long_name_is_cut_to_sixty_four_characters_and_does_not_end_in_a_space() {
        // 63 letters, a space, 6 more letters: the cut lands on the space, and a stem with a
        // trailing space is the filename problem the trim exists for.
        let name = format!("{} {}", "a".repeat(63), "b".repeat(6));
        assert_eq!(name.chars().count(), 70);
        assert_eq!(sanitise_preset_name(&name), "a".repeat(63));
        // The limit is characters, not bytes: a name of two-byte letters keeps 64 of them.
        let wide = "é".repeat(70);
        assert_eq!(
            sanitise_preset_name(&wide).chars().count(),
            MAX_PRESET_NAME_LEN
        );
        // Exactly 64 is not cut at all.
        let exact = "a".repeat(MAX_PRESET_NAME_LEN);
        assert_eq!(sanitise_preset_name(&exact), exact);
    }

    #[test]
    fn reserved_characters_are_stripped_before_the_cut_is_measured() {
        // The original's order (`FxController.cpp:378` before `:380`): the characters that go
        // do not count towards the 64, so ten colons in front of 64 letters leave all 64.
        let name = format!("{}{}", ":".repeat(10), "a".repeat(MAX_PRESET_NAME_LEN));
        assert_eq!(sanitise_preset_name(&name), "a".repeat(MAX_PRESET_NAME_LEN));
    }

    /// The fixture as a file of another version: `version` on its second line and, for a version
    /// 1 file, no double-params line, as `valsSave` writes one (`Valsfile.cpp:93-96`).
    fn fixture_as_version(version: &str) -> String {
        let mut text = FIXTURE.replacen("9: Version", &format!("{version}: Version"), 1);
        if version.parse::<f32>().is_ok_and(|v| v <= 1.0) {
            text = text.replacen("0: Double Params Flag\n", "", 1);
        }
        text
    }

    #[test]
    fn a_preset_read_from_an_older_file_is_written_as_the_current_version() {
        // 0.4.0 audit #46. Imported from a version 7 file, moved on the equalizer, saved: the
        // writer kept "7: Version", the reader skips the equalizer block below version 9, and the
        // curve came back flat after a restart.
        let mut preset = parse(fixture_as_version("7").as_bytes()).expect("a version 7 file");
        assert_eq!(preset.version, 7.0);
        assert_eq!(
            preset.eq_bands,
            eq::default_bands(),
            "version 7 carries no curve"
        );
        preset.eq_bands[3].boost_db = 5.0;

        let text = write(&preset);
        assert!(text.contains("\n9: Version\n"), "{text}");
        let again = parse(text.as_bytes()).expect("reparse");
        assert_eq!(again.eq_bands[3].boost_db, 5.0, "the edited curve survives");
        assert_eq!(again.main_midi, preset.main_midi);
    }

    #[test]
    fn a_version_one_file_reads_right_and_is_saved_as_one_that_reads_right() {
        // A version 1 file has no double-params line. Written back as version 1 with one, as the
        // writer used to, the reader took "0: Double Params Flag" for the element count and every
        // field after it was read one line late.
        let old = parse(fixture_as_version("1").as_bytes()).expect("a version 1 file");
        assert_eq!(old.version, 1.0);
        assert_eq!(old.name, "Fixture");
        let again = parse(write(&old).as_bytes()).expect("reparse what was written");
        assert_eq!(again.name, old.name);
        assert_eq!(again.main_midi, old.main_midi);
        assert_eq!(again.app_ints, old.app_ints);
        assert_eq!(again.element_params, old.element_params);
    }

    #[test]
    fn a_file_older_than_version_three_has_no_bass_and_one_older_than_four_no_headphones() {
        // `DfxDspPreset.cpp:206-229`: before version 3 the file has no bass boost, before 4 no
        // headphone flag. Whatever those slots hold is not a setting.
        let two = parse(fixture_as_version("2").as_bytes()).expect("version 2");
        assert_eq!(two.main_midi[crossfx_core::Effect::Bass.vals_index()], 0);
        assert!(!two.is_effect_on(crossfx_core::Effect::Bass));
        assert_eq!(
            two.app_ints[crossfx_core::Effect::Bass.app_depend_index()],
            0
        );
        let three = parse(
            fixture_as_version("3")
                .replacen("0: Integer[5]", "1: Integer[5]", 1)
                .as_bytes(),
        )
        .expect("version 3");
        assert_eq!(three.main_midi[crossfx_core::Effect::Bass.vals_index()], 60);
        assert_eq!(
            three.app_ints[HEADPHONE_APP_INT], 0,
            "no headphone flag before 4"
        );
        let four = parse(
            fixture_as_version("4")
                .replacen("0: Integer[5]", "1: Integer[5]", 1)
                .as_bytes(),
        )
        .expect("version 4");
        assert_eq!(four.app_ints[HEADPHONE_APP_INT], 1);
    }

    #[test]
    fn a_current_file_is_still_written_back_byte_for_byte() {
        let preset = parse(FIXTURE.as_bytes()).expect("parse");
        assert_eq!(write(&preset), FIXTURE);
    }

    #[test]
    fn a_new_name_is_never_a_windows_device_name() {
        // Review C e19-1: on Windows 10 `Aux.fac` is the device AUX, so the save, the rename and
        // the export of a preset called "Aux" failed with an OS error.
        for reserved in [
            "CON", "prn", "Aux", "nul", "COM0", "COM1", "com9", "LPT0", "LPT1", "lpt9", "COM¹",
            "com²", "LPT³",
        ] {
            let made = new_preset_name(reserved);
            assert_eq!(made, format!("{reserved}_"), "{reserved}");
            assert_eq!(windows_device_name_end(&made), None, "{reserved}");
            // The file name the store makes of it is the name itself, so nothing else is cut.
            assert_eq!(sanitise_preset_name(&made), made, "{reserved}");
            assert_eq!(new_preset_name(&made), made, "once is enough");
        }
        // Windows takes the part before the first dot, and ignores spaces at its end.
        assert_eq!(new_preset_name("Con.mix"), "Con_.mix");
        assert_eq!(new_preset_name("aux.v2.fac"), "aux_.v2.fac");
        assert_eq!(new_preset_name("Nul .copy"), "Nul_ .copy");
        assert_eq!(new_preset_name(" Aux "), "Aux_", "after the sanitiser");
        assert_eq!(
            new_preset_name("A:ux"),
            "Aux_",
            "after the reserved characters"
        );
        // A name that only starts like a device, or holds one, is a file.
        for fine in [
            "Aux_",
            "Console",
            "Con Air",
            "Com10",
            "COM",
            "COMX",
            "LPT",
            "Lpt11",
            "Nul1",
            "AUXX",
            "My Aux",
            "Radio.Con",
            ".Con",
            "Rock",
            "COM¹²",
            // Only the ASCII letters are reserved: this starts with a Cyrillic С.
            "\u{421}OM1",
        ] {
            assert_eq!(new_preset_name(fine), fine, "{fine}");
        }
        // The `_` does not push a name past the 64 characters or the 126 bytes.
        let long = format!("Aux.{}", "x".repeat(MAX_PRESET_NAME_LEN));
        let made = new_preset_name(&long);
        assert_eq!(made.chars().count(), MAX_PRESET_NAME_LEN);
        assert!(made.starts_with("Aux_.x"));
        let wide = format!("Aux.{}", "音".repeat(41));
        let made = new_preset_name(&wide);
        assert!(
            made.len() <= MAX_NAME_BYTES && made.starts_with("Aux_."),
            "{made}"
        );
        // Names already on disk are not this function's business: they keep their files.
        assert_eq!(sanitise_preset_name("Aux"), "Aux");
    }

    #[test]
    fn a_new_name_is_cut_to_what_the_windows_reader_takes_on_a_character_boundary() {
        // 0.4.0 audit #15: 64 Cyrillic letters are 128 bytes, two more than the original's reader
        // keeps, and that preset read back shifted by a line.
        let cyrillic = "я".repeat(MAX_PRESET_NAME_LEN);
        assert_eq!(cyrillic.len(), 128);
        let cut = new_preset_name(&cyrillic);
        assert_eq!(cut, "я".repeat(63));
        assert_eq!(cut.len(), MAX_NAME_BYTES);
        // A three-byte letter never splits: 42 of them are 126 bytes, 43 cannot fit.
        let cjk = "音".repeat(50);
        assert_eq!(new_preset_name(&cjk), "音".repeat(42));
        // A cut that lands after a space does not leave a trailing space.
        let spaced = format!("{} {}", "я".repeat(62), "яя");
        assert_eq!(new_preset_name(&spaced), "я".repeat(62));
        // What fits is left alone, and the sanitiser still runs first.
        assert_eq!(new_preset_name(" Rock:  "), "Rock");
        assert_eq!(
            new_preset_name(&"a".repeat(80)),
            "a".repeat(MAX_PRESET_NAME_LEN)
        );
        // And a name cut this way is one the reader gives back whole.
        let mut preset = parse(FIXTURE.as_bytes()).expect("parse");
        preset.name = cut.clone();
        let text = write(&preset);
        let name_line = text.lines().nth(2).expect("the name line");
        assert!(
            name_line.len() < 128,
            "fits fgets(…, 128, …) with its newline"
        );
        assert_eq!(parse(text.as_bytes()).expect("reparse").name, cut);
    }

    fn data_dirs_for(exe: &str) -> Vec<std::path::PathBuf> {
        install_data_dirs_for(Some(std::path::Path::new(exe)))
    }

    // Not on Windows, which installs CrossFX in one folder (the twin below).
    #[cfg(not(windows))]
    #[test]
    fn a_binary_under_usr_local_takes_its_own_presets_before_a_packages_under_usr() {
        // The tarball's binary beside a distribution package: the package's presets may be an
        // older release's, and the first directory's copy of a name is the one listed.
        assert_eq!(
            data_dirs_for("/usr/local/bin/crossfx"),
            ["/usr/local/share/crossfx", "/usr/share/crossfx"].map(std::path::PathBuf::from)
        );
    }

    // Not on Windows, which installs CrossFX in one folder (the twin below).
    #[cfg(not(windows))]
    #[test]
    fn a_binary_under_usr_takes_its_own_presets_before_those_under_usr_local() {
        assert_eq!(
            data_dirs_for("/usr/bin/crossfx"),
            ["/usr/share/crossfx", "/usr/local/share/crossfx"].map(std::path::PathBuf::from)
        );
    }

    // Not on Windows, which installs CrossFX in one folder (the twin below).
    #[cfg(not(windows))]
    #[test]
    fn a_binary_under_neither_prefix_searches_usr_then_usr_local() {
        for exe in [
            "/home/someone/CrossFX/target/release/crossfx",
            "/opt/crossfx/bin/crossfx",
            "crossfx",
        ] {
            assert_eq!(
                data_dirs_for(exe),
                ["/usr/share/crossfx", "/usr/local/share/crossfx"].map(std::path::PathBuf::from),
                "{exe}"
            );
        }
        assert_eq!(
            install_data_dirs_for(None),
            ["/usr/share/crossfx", "/usr/local/share/crossfx"].map(std::path::PathBuf::from),
            "no executable path to go by"
        );
    }

    /// Windows: the factory presets are where the installer put `crossfx.exe`, wherever that is,
    /// and nowhere else; with no executable path to go by, nowhere.
    #[cfg(windows)]
    #[test]
    fn a_windows_binary_takes_the_presets_installed_beside_it() {
        assert_eq!(
            data_dirs_for(r"C:\Program Files\CrossFX\crossfx.exe"),
            [std::path::PathBuf::from(r"C:\Program Files\CrossFX")]
        );
        assert_eq!(
            data_dirs_for(r"D:\Portable\CrossFX\crossfx.exe"),
            [std::path::PathBuf::from(r"D:\Portable\CrossFX")]
        );
        assert_eq!(
            install_data_dirs_for(None),
            Vec::<std::path::PathBuf>::new()
        );
        // CrossFX's own folder, never the original's: no part of it is `fxsound` in any case,
        // which Windows would take for the original FxSound's.
        for dir in data_dirs_for(r"C:\Program Files\CrossFX\crossfx.exe") {
            assert!(
                !dir.components()
                    .any(|part| part.as_os_str().eq_ignore_ascii_case("fxsound")),
                "{}",
                dir.display()
            );
        }
    }

    #[test]
    fn a_checkout_is_a_cargo_toml_file_and_the_presets_three_directories_above_the_binary() {
        let this_one = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(source_tree_of(&this_one.join("target/release/crossfx")).is_some());

        let tmp = crossfx_core::test_support::ScratchDir::new("preset-source-tree");
        let root = tmp.join("root");
        let exe = root.join("target").join("release").join("crossfx");
        std::fs::create_dir_all(root.join("assets").join("presets").join("Factsoft"))
            .expect("mkdir");
        assert_eq!(
            source_tree_of(&exe),
            None,
            "presets alone: any signed-in user may make the folders in C:\\"
        );
        std::fs::create_dir(root.join("Cargo.toml")).expect("mkdir");
        assert_eq!(
            source_tree_of(&exe),
            None,
            "nor is a folder named Cargo.toml, which anyone may make there too"
        );
        std::fs::remove_dir(root.join("Cargo.toml")).expect("rmdir");
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").expect("write");
        assert_eq!(source_tree_of(&exe), Some(root.clone()));
        std::fs::remove_dir_all(root.join("assets")).expect("rm");
        assert_eq!(source_tree_of(&exe), None, "a manifest without presets");
        assert_eq!(
            source_tree_of(std::path::Path::new("crossfx")),
            None,
            "nothing three directories up to look at"
        );
    }

    #[test]
    fn the_shipped_presets_are_looked_for_in_a_checkout_only_when_the_binary_runs_from_one() {
        // Three directories above `C:\Program Files\CrossFX\crossfx.exe` is `C:\`, where any
        // signed-in user may make `assets\presets\Factsoft`: searched before the installed
        // presets, a folder made there stood in for them for every user of the machine.
        let tmp = crossfx_core::test_support::ScratchDir::new("preset-shipped-dirs");
        let root = tmp.join("root");
        let exe = root
            .join("Program Files")
            .join("CrossFX")
            .join("crossfx.exe");
        let presets = root.join("assets").join("presets");
        for kind in ["Factsoft", "BonusPresets", "Input"] {
            std::fs::create_dir_all(presets.join(kind)).expect("mkdir");
        }
        let installed = install_data_dirs_for(Some(&exe)).len();

        let fac = shipped_preset_dirs_for(Some(&exe), &["Factsoft", "BonusPresets"]);
        let voice = shipped_preset_dirs_for(Some(&exe), &["Input"]);
        assert_eq!(fac.len(), 2 * installed, "{fac:?}");
        assert_eq!(voice.len(), installed, "{voice:?}");
        assert!(
            fac.iter()
                .chain(&voice)
                .all(|dir| !dir.starts_with(&presets)),
            "{fac:?} {voice:?}"
        );

        // With a Cargo.toml there as well, the installed binary still takes nothing from it; one
        // cargo built in the checkout takes the checkout's presets first, then its installed ones.
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").expect("write");
        assert_eq!(
            shipped_preset_dirs_for(Some(&exe), &["Factsoft", "BonusPresets"]),
            fac
        );
        let dev = root.join("target").join("release").join("crossfx.exe");
        let dev_installed = install_data_dirs_for(Some(&dev));
        let fac_in_checkout = shipped_preset_dirs_for(Some(&dev), &["Factsoft", "BonusPresets"]);
        assert_eq!(
            fac_in_checkout[..2],
            [presets.join("Factsoft"), presets.join("BonusPresets")]
        );
        assert_eq!(fac_in_checkout.len(), 2 + 2 * dev_installed.len());
        let voice_in_checkout = shipped_preset_dirs_for(Some(&dev), &["Input"]);
        assert_eq!(voice_in_checkout[..1], [presets.join("Input")]);
        assert_eq!(voice_in_checkout.len(), 1 + dev_installed.len());
    }

    #[test]
    fn both_stores_search_a_checkout_only_when_there_is_one() {
        // A test binary lives inside `target` (`<profile>/deps/…`, or deeper where Cargo keeps its
        // build directory apart), so three directories above it is somewhere in `target`, which
        // is no checkout: neither store may look in `assets/presets` there.
        let exe = std::env::current_exe().expect("the test binary");
        let above = exe
            .parent()
            .and_then(std::path::Path::parent)
            .and_then(std::path::Path::parent)
            .expect("three directories above the test binary");
        assert_eq!(source_tree_of(&exe), None);
        let assets = above.join("assets");
        let fac = PresetStore::with_default_dirs().factory_dirs().to_vec();
        let voice = input::InputPreset::default_dirs();
        assert!(
            fac.iter()
                .chain(&voice)
                .all(|dir| !dir.starts_with(&assets)),
            "{fac:?} {voice:?}"
        );
        assert_eq!(fac, shipped_preset_dirs(&["Factsoft", "BonusPresets"]));
        assert_eq!(voice, shipped_preset_dirs(&["Input"]));
    }
}
