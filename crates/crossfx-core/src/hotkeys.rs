//! Global keyboard shortcuts: what they run, the chords Windows registers, and the settings file's
//! `[hotkeys]` table.
//!
//! Nothing is assigned until the user assigns it, so an update takes no key away from anyone. On
//! Windows each command has a chord of the user's, registered with `RegisterHotKey`; on Linux the
//! desktop owns the keys (the `GlobalShortcuts` portal, or the compositor's own configuration) and
//! the table only remembers that the user set the shortcuts up there ([`HotkeySettings::portal`]).
//!
//! A chord is a **virtual-key code** with its modifiers, never a character: the code is what
//! `RegisterHotKey` takes, and it is the same key whichever keyboard layout is active.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The commands a global shortcut can run: the original's five, in its order
/// (`FxSettingsDialog.cpp:342-344`), and CrossFX's own next speed mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyCommand {
    OnOff,
    OpenClose,
    NextPreset,
    PreviousPreset,
    ChangeOutput,
    NextSpeedMode,
}

impl HotkeyCommand {
    pub const COUNT: usize = 6;

    pub const ALL: [Self; Self::COUNT] = [
        Self::OnOff,
        Self::OpenClose,
        Self::NextPreset,
        Self::PreviousPreset,
        Self::ChangeOutput,
        Self::NextSpeedMode,
    ];

    /// Its name in the settings file, and the portal's shortcut id, which must not change: the
    /// desktop keeps the user's keys under it.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::OnOff => "power",
            Self::OpenClose => "window",
            Self::NextPreset => "next_preset",
            Self::PreviousPreset => "previous_preset",
            Self::ChangeOutput => "next_output",
            Self::NextSpeedMode => "next_speed_mode",
        }
    }

    /// The command [`HotkeyCommand::key`] names.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|command| command.key() == key)
    }

    /// The row's caption, and what the portal is told the shortcut does.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::OnOff => "Turn CrossFX On/Off",
            Self::OpenClose => "Open/Close CrossFX",
            Self::NextPreset => "Use Next Preset",
            Self::PreviousPreset => "Use Previous Preset",
            Self::ChangeOutput => "Change Playback Device",
            Self::NextSpeedMode => "Use Next Speed Mode",
        }
    }

    /// The option of [`crate::identity::BINARY`] that does the same: what a compositor keybinding
    /// runs, forwarded over the control socket, and what a shortcut runs inside CrossFX.
    #[must_use]
    pub const fn command_line(self) -> &'static str {
        match self {
            Self::OnOff => "crossfx --toggle-power",
            Self::OpenClose => "crossfx --toggle-window",
            Self::NextPreset => "crossfx --next-preset",
            Self::PreviousPreset => "crossfx --prev-preset",
            Self::ChangeOutput => "crossfx --next-output",
            Self::NextSpeedMode => "crossfx --next-speed-mode",
        }
    }
}

/// The modifier keys held with a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl Modifiers {
    /// Each with its name, in the order a chord is written in.
    const fn named(self) -> [(bool, &'static str); 4] {
        [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Win"),
        ]
    }

    const fn count(self) -> u8 {
        self.ctrl as u8 + self.alt as u8 + self.shift as u8 + self.win as u8
    }
}

/// Virtual-key codes (`winuser.h`) the rules below name.
mod vk {
    pub const BACK: u16 = 0x08;
    pub const ESCAPE: u16 = 0x1B;
    pub const DELETE: u16 = 0x2E;
    pub const F1: u16 = 0x70;
    pub const F4: u16 = 0x73;
    pub const F13: u16 = 0x7C;
    pub const F24: u16 = 0x87;
}

/// The keys of a chord that are neither letters, digits nor function keys.
const NAMED_KEYS: [(u16, &str); 25] = [
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x2D, "Insert"),
    (vk::DELETE, "Delete"),
    (0x60, "Num0"),
    (0x61, "Num1"),
    (0x62, "Num2"),
    (0x63, "Num3"),
    (0x64, "Num4"),
    (0x65, "Num5"),
    (0x66, "Num6"),
    (0x67, "Num7"),
    (0x68, "Num8"),
    (0x69, "Num9"),
    (0x6A, "NumMultiply"),
    (0x6B, "NumAdd"),
    (0x6D, "NumSubtract"),
    (0x6E, "NumDecimal"),
    (0x6F, "NumDivide"),
];

/// Every virtual-key code a chord can have.
pub fn chord_keys() -> impl Iterator<Item = u16> {
    (u16::from(b'0')..=u16::from(b'9'))
        .chain(u16::from(b'A')..=u16::from(b'Z'))
        .chain(vk::F1..=vk::F24)
        .chain(NAMED_KEYS.iter().map(|(key, _)| *key))
}

/// Why a chord is not one CrossFX registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordError {
    /// A letter or a digit with fewer than two of Ctrl, Alt, Shift and Win.
    NeedsTwoModifiers,
    /// F1–F12, an arrow, a navigation or a numeric-pad key without Ctrl, Alt or Win.
    NeedsModifier,
    /// A key no shortcut can have.
    UnusableKey,
    /// Alt+F4 or Ctrl+Alt+Delete, which are Windows' own; Ctrl+Shift+Esc never gets this far, Esc
    /// being no key of a chord.
    Reserved,
}

/// A key with its modifiers, one CrossFX may register ([`Chord::new`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    modifiers: Modifiers,
    key: u16,
}

impl Chord {
    /// The chord of `key`, a virtual-key code, with `modifiers`.
    ///
    /// # Errors
    /// When the rules do not allow it: a letter or a digit takes at least two of Ctrl, Alt, Shift
    /// and Win; F1–F12, an arrow, Insert, Delete, Home, End, Page Up, Page Down and the numeric pad
    /// at least one of Ctrl, Alt and Win; F13–F24, which few keyboards have, nothing.
    pub const fn new(modifiers: Modifiers, key: u16) -> Result<Self, ChordError> {
        if key == vk::F4 && modifiers.alt && modifiers.count() == 1 {
            return Err(ChordError::Reserved);
        }
        if key == vk::DELETE && modifiers.ctrl && modifiers.alt {
            return Err(ChordError::Reserved);
        }
        match key {
            0x30..=0x39 | 0x41..=0x5A => {
                if modifiers.count() < 2 {
                    return Err(ChordError::NeedsTwoModifiers);
                }
            }
            vk::F13..=vk::F24 => {}
            vk::F1..vk::F13 | 0x21..=0x28 | 0x2D | vk::DELETE | 0x60..=0x6B | 0x6D..=0x6F => {
                if !(modifiers.ctrl || modifiers.alt || modifiers.win) {
                    return Err(ChordError::NeedsModifier);
                }
            }
            _ => return Err(ChordError::UnusableKey),
        }
        Ok(Self { modifiers, key })
    }

    #[must_use]
    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }

    /// The virtual-key code.
    #[must_use]
    pub const fn key(self) -> u16 {
        self.key
    }

    /// The chord as the settings file spells it (`Ctrl+Alt+PageUp`), in any case and with blanks
    /// around the plus signs.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut modifiers = Modifiers::default();
        let mut parts = text.split('+').map(str::trim);
        let key = parts.next_back()?;
        for part in parts {
            let held = match part.to_ascii_lowercase().as_str() {
                "ctrl" => &mut modifiers.ctrl,
                "alt" => &mut modifiers.alt,
                "shift" => &mut modifiers.shift,
                "win" => &mut modifiers.win,
                _ => return None,
            };
            if std::mem::replace(held, true) {
                return None;
            }
        }
        let key = chord_keys().find(|code| key_name(*code).eq_ignore_ascii_case(key))?;
        Self::new(modifiers, key).ok()
    }

    /// The chord with its key called `key`: what the keyboard layout calls it, for the window.
    #[must_use]
    pub fn named(self, key: &str) -> String {
        let mut text = String::new();
        for (held, name) in self.modifiers.named() {
            if held {
                text.push_str(name);
                text.push('+');
            }
        }
        text.push_str(key);
        text
    }
}

impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.named(&key_name(self.key)))
    }
}

/// A key's name in the settings file.
fn key_name(key: u16) -> String {
    if let vk::F1..=vk::F24 = key {
        return format!("F{}", key - vk::F1 + 1);
    }
    if let Some((_, name)) = NAMED_KEYS.iter().find(|(code, _)| *code == key) {
        return (*name).to_owned();
    }
    // A letter's and a digit's code is the character.
    u8::try_from(key).map_or_else(|_| String::new(), |byte| char::from(byte).to_string())
}

/// What a key pressed while a row records comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// A modifier or a lock key: the chord is not finished.
    Waiting,
    /// Esc: the row keeps what it had.
    Cancelled,
    /// Backspace or Delete: the row has no shortcut.
    Cleared,
    Chord(Chord),
    /// Not a chord; the row goes on recording.
    Refused(ChordError),
}

/// What `key` (a virtual-key code) with `modifiers` held means to a row that records.
#[must_use]
pub const fn record(modifiers: Modifiers, key: u16) -> Recorded {
    match key {
        // Shift, Ctrl, Alt; Caps Lock; the IME's own keys; Win; Num and Scroll Lock; the left and
        // right modifiers; what a keyboard sends for a key with no code (Fn).
        0x10..=0x12
        | 0x14..=0x1A
        | 0x1C..=0x1F
        | 0x5B
        | 0x5C
        | 0x90
        | 0x91
        | 0xA0..=0xA5
        | 0xFF => Recorded::Waiting,
        vk::ESCAPE if modifiers.count() == 0 => Recorded::Cancelled,
        vk::BACK | vk::DELETE if modifiers.count() == 0 => Recorded::Cleared,
        // Ctrl+Shift+Esc opens Task Manager before a window hears of it; Ctrl+Esc and Alt+Esc are
        // Windows' as well.
        vk::ESCAPE => Recorded::Refused(ChordError::Reserved),
        _ => match Chord::new(modifiers, key) {
            Ok(chord) => Recorded::Chord(chord),
            Err(why) => Recorded::Refused(why),
        },
    }
}

/// The settings file's `[hotkeys]`: a chord per command, under [`HotkeyCommand::key`], and
/// `portal`. Read without ever failing, and written only when there is something in it.
///
/// An entry this version cannot use — an unknown name, a chord it does not know, or a `hotkeys`
/// that is no table, as the original FxSound's on/off switch of that name was — is ignored with a
/// line in the log and written back as it was read, until the user sets or clears that very
/// command.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HotkeySettings {
    chords: [Option<Chord>; HotkeyCommand::COUNT],
    /// Linux: the user set the shortcuts up in the desktop's portal, so a start asks for them.
    pub portal: bool,
    /// What was read and not understood.
    kept: Option<toml::Value>,
}

/// The table's one key that is no command.
const PORTAL_KEY: &str = "portal";

impl HotkeySettings {
    /// The chord of `command`.
    #[must_use]
    pub const fn chord(&self, command: HotkeyCommand) -> Option<Chord> {
        self.chords[command as usize]
    }

    /// Give `command` a chord, or none.
    pub fn set_chord(&mut self, command: HotkeyCommand, chord: Option<Chord>) {
        self.chords[command as usize] = chord;
        if let Some(toml::Value::Table(kept)) = &mut self.kept {
            kept.remove(command.key());
            if kept.is_empty() {
                self.kept = None;
            }
        }
    }

    /// Nothing to write.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.kept.is_none() && !self.portal && self.chords.iter().all(Option::is_none)
    }

    /// The settings a `hotkeys` value stands for.
    #[must_use]
    pub fn from_toml(value: toml::Value) -> Self {
        let mut read = Self::default();
        let toml::Value::Table(mut table) = value else {
            log::info!("settings: hotkeys is not a table; ignored, and kept in the file");
            read.kept = Some(value);
            return read;
        };
        for command in HotkeyCommand::ALL {
            let chord = table
                .get(command.key())
                .and_then(toml::Value::as_str)
                .and_then(Chord::parse);
            if chord.is_some() {
                read.chords[command as usize] = chord;
                table.remove(command.key());
            }
        }
        if let Some(portal) = table.get(PORTAL_KEY).and_then(toml::Value::as_bool) {
            read.portal = portal;
            table.remove(PORTAL_KEY);
        }
        for (key, value) in &table {
            log::warn!(
                "settings: hotkeys.{key} = {value} is not a shortcut this version knows; ignored, \
                 and kept in the file"
            );
        }
        read.kept = (!table.is_empty()).then_some(toml::Value::Table(table));
        read
    }

    fn to_toml(&self) -> toml::Value {
        let mut table = match &self.kept {
            Some(toml::Value::Table(kept)) => kept.clone(),
            // Not a table: it stays until there is something to write in its place.
            Some(other) if !self.portal && self.chords.iter().all(Option::is_none) => {
                return other.clone();
            }
            _ => toml::Table::new(),
        };
        for command in HotkeyCommand::ALL {
            if let Some(chord) = self.chord(command) {
                table.insert(command.key().to_owned(), chord.to_string().into());
            }
        }
        if self.portal {
            table.insert(PORTAL_KEY.to_owned(), true.into());
        }
        toml::Value::Table(table)
    }
}

impl Serialize for HotkeySettings {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_toml().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for HotkeySettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        toml::Value::deserialize(deserializer).map(Self::from_toml)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    const NONE: Modifiers = Modifiers {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
    };
    const CTRL: Modifiers = Modifiers { ctrl: true, ..NONE };
    const ALT: Modifiers = Modifiers { alt: true, ..NONE };
    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..NONE
    };
    const CTRL_ALT: Modifiers = Modifiers {
        ctrl: true,
        alt: true,
        ..NONE
    };

    fn chord(text: &str) -> Chord {
        Chord::parse(text).unwrap_or_else(|| panic!("{text} is a chord"))
    }

    #[test]
    fn every_chord_there_is_prints_and_reads_back_as_itself() {
        let mut count = 0;
        for bits in 0..16_u8 {
            let modifiers = Modifiers {
                ctrl: bits & 1 != 0,
                alt: bits & 2 != 0,
                shift: bits & 4 != 0,
                win: bits & 8 != 0,
            };
            for key in chord_keys() {
                if let Ok(chord) = Chord::new(modifiers, key) {
                    assert_eq!(Chord::parse(&chord.to_string()), Some(chord), "{chord}");
                    count += 1;
                }
            }
        }
        // 36 letters and digits with two modifiers or more, 37 keys with Ctrl, Alt or Win, F13-F24
        // with any; Alt+F4 and the four Ctrl+Alt+Delete are Windows'.
        assert_eq!(count, 36 * 11 + 37 * 14 + 12 * 16 - 5);
    }

    #[test]
    fn a_chord_is_written_one_way_and_read_in_any_case() {
        assert_eq!(
            chord("win + SHIFT+alt+ctrl+pageup").to_string(),
            "Ctrl+Alt+Shift+Win+PageUp"
        );
        assert_eq!(chord("F13").to_string(), "F13");
        assert_eq!(chord("Ctrl+Num5").key(), 0x65);
        assert_eq!(chord("Ctrl+Alt+A").named("Ф"), "Ctrl+Alt+Ф");
        for text in [
            "",
            "+",
            "A",
            "Ctrl",
            "Ctrl+A",
            "Ctrl+Ctrl+A",
            "Ctrl+Alt+",
            "Ctrl+Alt+Esc",
            "Hyper+Alt+A",
            "Alt+F4",
            "Ctrl+Alt+Delete",
            "Shift+F5",
            "Ctrl+Alt+Ф",
            "F25",
        ] {
            assert_eq!(Chord::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_key_takes_the_modifiers_the_rules_ask_for() {
        let a = u16::from(b'A');
        assert_eq!(Chord::new(CTRL, a), Err(ChordError::NeedsTwoModifiers));
        assert!(Chord::new(CTRL_ALT, a).is_ok());
        assert_eq!(Chord::new(SHIFT, vk::F1), Err(ChordError::NeedsModifier));
        assert!(Chord::new(ALT, vk::F1).is_ok());
        assert_eq!(Chord::new(ALT, vk::F4), Err(ChordError::Reserved));
        assert!(Chord::new(CTRL_ALT, vk::F4).is_ok());
        assert_eq!(Chord::new(CTRL_ALT, vk::DELETE), Err(ChordError::Reserved));
        assert!(Chord::new(CTRL, vk::DELETE).is_ok());
        assert!(Chord::new(NONE, vk::F13).is_ok());
        assert_eq!(Chord::new(CTRL_ALT, 0x0D), Err(ChordError::UnusableKey));
    }

    #[test]
    fn what_a_recording_row_makes_of_a_key() {
        assert_eq!(record(CTRL, 0x11), Recorded::Waiting);
        assert_eq!(record(NONE, 0x14), Recorded::Waiting, "Caps Lock");
        assert_eq!(record(NONE, vk::ESCAPE), Recorded::Cancelled);
        assert_eq!(record(NONE, vk::BACK), Recorded::Cleared);
        assert_eq!(record(NONE, vk::DELETE), Recorded::Cleared);
        assert_eq!(
            record(CTRL, vk::DELETE),
            Recorded::Chord(chord("Ctrl+Delete"))
        );
        assert_eq!(
            record(CTRL, vk::ESCAPE),
            Recorded::Refused(ChordError::Reserved)
        );
        assert_eq!(
            record(CTRL, vk::BACK),
            Recorded::Refused(ChordError::UnusableKey)
        );
        assert_eq!(
            record(NONE, 0x09),
            Recorded::Refused(ChordError::UnusableKey),
            "Tab"
        );
    }

    fn load(text: &str) -> Settings {
        toml::from_str(text).expect("the settings load")
    }

    #[test]
    fn a_1_1_0_file_has_no_shortcuts_and_gains_no_table() {
        let settings = load("power = true\noutput_preset = \"Rock\"\n");
        assert!(settings.hotkeys.is_empty());
        let text = toml::to_string_pretty(&settings).unwrap();
        assert!(!text.contains("hotkeys"), "{text}");
    }

    #[test]
    fn the_table_survives_a_round_trip_with_what_it_does_not_know() {
        let mut settings = load(
            "[hotkeys]\npower = \"ctrl+alt+p\"\nwindow = \"Ctrl+Q\"\nnext_preset = 7\n\
             later = \"Ctrl+Alt+L\"\nportal = true\n",
        );
        let hotkeys = &mut settings.hotkeys;
        assert_eq!(
            hotkeys.chord(HotkeyCommand::OnOff),
            Some(chord("Ctrl+Alt+P"))
        );
        assert_eq!(hotkeys.chord(HotkeyCommand::OpenClose), None);
        assert!(hotkeys.portal);
        // Setting a row replaces the entry of that row that could not be read, and no other.
        hotkeys.set_chord(HotkeyCommand::OpenClose, Some(chord("F13")));
        let text = toml::to_string_pretty(&settings).unwrap();
        let table: toml::Table = toml::from_str(&text).unwrap();
        let expected: toml::Table = toml::from_str(
            "power = \"Ctrl+Alt+P\"\nwindow = \"F13\"\nnext_preset = 7\nlater = \"Ctrl+Alt+L\"\n\
             portal = true\n",
        )
        .unwrap();
        assert_eq!(table["hotkeys"].as_table(), Some(&expected));
        assert_eq!(load(&text).hotkeys, settings.hotkeys);
    }

    #[test]
    fn clearing_the_last_row_drops_the_table() {
        let mut settings = load("[hotkeys]\npower = \"Ctrl+Alt+P\"\n");
        settings.hotkeys.set_chord(HotkeyCommand::OnOff, None);
        assert!(
            !toml::to_string_pretty(&settings)
                .unwrap()
                .contains("hotkeys")
        );
    }

    #[test]
    fn the_originals_hotkeys_switch_is_kept_until_a_shortcut_is_set() {
        let mut settings = load("hotkeys = true\n");
        assert_eq!(settings.hotkeys.chord(HotkeyCommand::OnOff), None);
        let text = toml::to_string_pretty(&settings).unwrap();
        assert!(text.contains("hotkeys = true"), "{text}");
        settings
            .hotkeys
            .set_chord(HotkeyCommand::OnOff, Some(chord("Ctrl+Alt+P")));
        let again = load(&toml::to_string_pretty(&settings).unwrap());
        assert_eq!(
            again.hotkeys.chord(HotkeyCommand::OnOff),
            Some(chord("Ctrl+Alt+P"))
        );
    }

    #[test]
    fn a_command_is_found_by_its_key_and_runs_the_programs_own_option() {
        for command in HotkeyCommand::ALL {
            assert_eq!(HotkeyCommand::from_key(command.key()), Some(command));
            assert!(
                command
                    .command_line()
                    .starts_with(&format!("{} --", crate::identity::BINARY))
            );
        }
        assert_eq!(HotkeyCommand::from_key(PORTAL_KEY), None);
    }
}
