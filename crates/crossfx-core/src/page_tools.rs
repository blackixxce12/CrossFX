//! The page tools of the browser script (1.3.0, R-7 to R-9): the keys that work on a page with a
//! player, the speed while a key is held, and the CFX badge. The settings file's `[page_tools]`.
//!
//! Nothing is assigned and the badge is off until the user turns something on, so an update takes
//! no key away from any page. The tools act inside their own tab only: the page never tells
//! CrossFX anything (`crossfx-app`'s `browser::api` serves the tools, one way).
//!
//! A key is a **physical key**, spelt as `KeyboardEvent.code` spells it (`KeyZ`), never a
//! character: it is the same key whichever keyboard layout is active. The global shortcuts'
//! [`crate::hotkeys::Chord`] does not fit: it asks a letter for two modifiers, and a page must
//! never lose a chord with Ctrl, Alt or Win, which belong to the browser, to `AltGr` and to the
//! switching of layouts.

use std::ops::RangeInclusive;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::speed::{RATE_STEP, round_to_step};

/// The speed while the Hold key is down, by default.
pub const HOLD_RATE_DEFAULT: f64 = 2.0;
/// The range of the speed while the Hold key is down.
pub const HOLD_RATE_RANGE: RangeInclusive<f64> = 1.05..=4.0;
/// How far one press of Slower or Faster goes; the script holds the same number.
pub const PAGE_RATE_STEP: f64 = 5.0 * RATE_STEP;

/// What a key on the page does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageAction {
    /// One step slower.
    Slower,
    /// One step faster.
    Faster,
    /// Back to the speed CrossFX gives the page.
    Reset,
    /// [`PageTools::hold_rate`] while the key is down.
    Hold,
    /// Set A, set B, stop the repeat, in turn.
    Loop,
}

impl PageAction {
    pub const COUNT: usize = 5;

    /// In the order the window lists them.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Slower,
        Self::Faster,
        Self::Reset,
        Self::Hold,
        Self::Loop,
    ];

    /// Its name in the settings file and in the protocol (`page.keys[].a`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Slower => "slower",
            Self::Faster => "faster",
            Self::Reset => "reset",
            Self::Hold => "hold",
            Self::Loop => "loop",
        }
    }

    /// The English label, the key of the translation tables.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Slower => "Slower",
            Self::Faster => "Faster",
            Self::Reset => "Normal speed",
            Self::Hold => "Hold to speed up",
            Self::Loop => "A–B repeat",
        }
    }

    /// The key «Use suggested keys» gives it.
    #[must_use]
    pub const fn suggested(self) -> PageKey {
        let code = match self {
            Self::Slower => "KeyZ",
            Self::Faster => "KeyX",
            Self::Reset => "KeyC",
            Self::Hold => "KeyV",
            Self::Loop => "KeyB",
        };
        PageKey { code, shift: true }
    }
}

/// Every key a page tool can have: its `KeyboardEvent.code`, and what a US keyboard prints on it.
/// Letters, digits, signs and the numeric pad; never an arrow, a function key, Tab, Esc, Enter,
/// Space or a modifier, which pages and browsers live by.
const KEYS: [(&str, &str); 65] = [
    ("KeyA", "A"),
    ("KeyB", "B"),
    ("KeyC", "C"),
    ("KeyD", "D"),
    ("KeyE", "E"),
    ("KeyF", "F"),
    ("KeyG", "G"),
    ("KeyH", "H"),
    ("KeyI", "I"),
    ("KeyJ", "J"),
    ("KeyK", "K"),
    ("KeyL", "L"),
    ("KeyM", "M"),
    ("KeyN", "N"),
    ("KeyO", "O"),
    ("KeyP", "P"),
    ("KeyQ", "Q"),
    ("KeyR", "R"),
    ("KeyS", "S"),
    ("KeyT", "T"),
    ("KeyU", "U"),
    ("KeyV", "V"),
    ("KeyW", "W"),
    ("KeyX", "X"),
    ("KeyY", "Y"),
    ("KeyZ", "Z"),
    ("Digit0", "0"),
    ("Digit1", "1"),
    ("Digit2", "2"),
    ("Digit3", "3"),
    ("Digit4", "4"),
    ("Digit5", "5"),
    ("Digit6", "6"),
    ("Digit7", "7"),
    ("Digit8", "8"),
    ("Digit9", "9"),
    ("Backquote", "`"),
    ("Minus", "-"),
    ("Equal", "="),
    ("BracketLeft", "["),
    ("BracketRight", "]"),
    ("Backslash", "\\"),
    ("IntlBackslash", "<"),
    ("Semicolon", ";"),
    ("Quote", "'"),
    ("Comma", ","),
    ("Period", "."),
    ("Slash", "/"),
    ("IntlRo", "ろ"),
    ("IntlYen", "¥"),
    ("Numpad0", "Num0"),
    ("Numpad1", "Num1"),
    ("Numpad2", "Num2"),
    ("Numpad3", "Num3"),
    ("Numpad4", "Num4"),
    ("Numpad5", "Num5"),
    ("Numpad6", "Num6"),
    ("Numpad7", "Num7"),
    ("Numpad8", "Num8"),
    ("Numpad9", "Num9"),
    ("NumpadAdd", "Num+"),
    ("NumpadSubtract", "Num-"),
    ("NumpadMultiply", "Num*"),
    ("NumpadDivide", "Num/"),
    ("NumpadDecimal", "Num."),
];

/// The `KeyboardEvent.code` of every key a page tool can have; the script has the same list.
pub fn page_codes() -> impl Iterator<Item = &'static str> {
    KEYS.iter().map(|(code, _)| *code)
}

/// The one modifier a page key may have, as the settings file spells it.
const SHIFT: &str = "Shift";

/// One physical key, alone or with Shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageKey {
    code: &'static str,
    shift: bool,
}

impl PageKey {
    /// The key whose `KeyboardEvent.code` is `code`, in any case; `None` for a key no page tool
    /// can have.
    ///
    /// Shift does not go with the numeric pad's digits and its decimal point: Windows takes Shift
    /// back before such a key press (it means Home, End, the arrows then), so the page would see
    /// the key without it and the tool would never run.
    #[must_use]
    pub fn new(code: &str, shift: bool) -> Option<Self> {
        let (code, _) = KEYS
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(code))?;
        if shift
            && let Some(pad) = code.strip_prefix("Numpad")
            && (pad == "Decimal" || pad.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return None;
        }
        Some(Self { code, shift })
    }

    /// The key as the settings file spells it (`Shift+KeyZ`), in any case and with blanks around
    /// the plus sign.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.split_once('+') {
            None => Self::new(text.trim(), false),
            Some((modifier, code)) if modifier.trim().eq_ignore_ascii_case(SHIFT) => {
                Self::new(code.trim(), true)
            }
            Some(_) => None,
        }
    }

    /// Its `KeyboardEvent.code`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        self.code
    }

    /// Whether Shift is held with it.
    #[must_use]
    pub const fn shift(self) -> bool {
        self.shift
    }

    /// The key for the window: what a US keyboard prints on it, `Shift+Z`.
    #[must_use]
    pub fn label(self) -> String {
        let name = KEYS
            .iter()
            .find(|(code, _)| *code == self.code)
            .map_or(self.code, |(_, name)| name);
        if self.shift {
            format!("{SHIFT}+{name}")
        } else {
            name.to_owned()
        }
    }
}

impl std::fmt::Display for PageKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.shift {
            write!(f, "{SHIFT}+")?;
        }
        f.write_str(self.code)
    }
}

const BADGE_KEY: &str = "badge";
const HOLD_RATE_KEY: &str = "hold_rate";

/// The settings file's `[page_tools]`. Read without ever failing, and written only when there is
/// something in it.
///
/// An entry this version cannot use — an unknown name, a key it does not know, a value of the
/// wrong type, or a `page_tools` that is no table — is ignored with a line in the log and written
/// back as it was read, until the user sets that very entry.
#[derive(Debug, Clone, PartialEq)]
pub struct PageTools {
    badge: bool,
    hold_rate: f64,
    keys: [Option<PageKey>; PageAction::COUNT],
    /// What was read and not understood.
    kept: Option<toml::Value>,
}

impl Default for PageTools {
    fn default() -> Self {
        Self {
            badge: false,
            hold_rate: HOLD_RATE_DEFAULT,
            keys: [None; PageAction::COUNT],
            kept: None,
        }
    }
}

impl PageTools {
    /// Whether pages with a player show the CFX badge.
    #[must_use]
    pub const fn badge(&self) -> bool {
        self.badge
    }

    /// Show the badge, or not. Whether anything changed.
    pub fn set_badge(&mut self, on: bool) -> bool {
        self.forget_kept(BADGE_KEY);
        std::mem::replace(&mut self.badge, on) != on
    }

    /// The speed while the Hold key is down.
    #[must_use]
    pub const fn hold_rate(&self) -> f64 {
        self.hold_rate
    }

    /// Set it, on its step and in its range. Whether anything changed: never for a rate that is
    /// not a finite number.
    pub fn set_hold_rate(&mut self, rate: f64) -> bool {
        let Some(rate) = snap_hold_rate(rate) else {
            return false;
        };
        self.forget_kept(HOLD_RATE_KEY);
        std::mem::replace(&mut self.hold_rate, rate).to_bits() != rate.to_bits()
    }

    /// The key of `action`.
    #[must_use]
    pub const fn key(&self, action: PageAction) -> Option<PageKey> {
        self.keys[action as usize]
    }

    /// Give `action` a key, or none. Whether anything changed. Two actions may be given one key
    /// here; only the first of them has it on the page ([`PageTools::keys`]).
    pub fn set_key(&mut self, action: PageAction, key: Option<PageKey>) -> bool {
        let forgot = self.forget_kept(action.key());
        std::mem::replace(&mut self.keys[action as usize], key) != key || forgot
    }

    /// The action, other than `action`, that has `key` already: «This key is used above».
    #[must_use]
    pub fn used_by(&self, action: PageAction, key: PageKey) -> Option<PageAction> {
        PageAction::ALL
            .into_iter()
            .find(|other| *other != action && self.key(*other) == Some(key))
    }

    /// «Use suggested keys»: every action's own. Whether anything changed.
    pub fn use_suggested_keys(&mut self) -> bool {
        let mut changed = false;
        for action in PageAction::ALL {
            changed |= self.set_key(action, Some(action.suggested()));
        }
        changed
    }

    /// «Clear all»: no action has a key. Whether anything changed.
    pub fn clear_keys(&mut self) -> bool {
        let mut changed = false;
        for action in PageAction::ALL {
            changed |= self.set_key(action, None);
        }
        changed
    }

    /// The keys that work on the page, each with its action; a key two actions were given (by hand,
    /// in the file) is the first one's.
    pub fn keys(&self) -> impl Iterator<Item = (PageAction, PageKey)> + '_ {
        PageAction::ALL
            .into_iter()
            .enumerate()
            .filter_map(|(index, action)| {
                let key = self.keys[index]?;
                (!self.keys[..index].contains(&Some(key))).then_some((action, key))
            })
    }

    /// Whether the page has anything to do: the badge, or a key.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.badge || self.keys.iter().any(Option::is_some)
    }

    /// Nothing to write.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The user set this entry: what was read there and not understood goes. Whether there was
    /// anything.
    fn forget_kept(&mut self, key: &str) -> bool {
        let Some(toml::Value::Table(kept)) = &mut self.kept else {
            return false;
        };
        let forgot = kept.remove(key).is_some();
        if kept.is_empty() {
            self.kept = None;
        }
        forgot
    }

    /// The tools a `page_tools` value stands for.
    #[must_use]
    pub fn from_toml(value: toml::Value) -> Self {
        let mut read = Self::default();
        let toml::Value::Table(mut table) = value else {
            log::warn!("settings.toml: page_tools is not a table; ignored, and kept in the file");
            read.kept = Some(value);
            return read;
        };
        if let Some(badge) = table.get(BADGE_KEY).and_then(toml::Value::as_bool) {
            read.badge = badge;
            table.remove(BADGE_KEY);
        }
        if let Some(rate) = table
            .get(HOLD_RATE_KEY)
            .and_then(crate::speed::number_from_toml)
            .and_then(snap_hold_rate)
        {
            read.hold_rate = rate;
            table.remove(HOLD_RATE_KEY);
        }
        for action in PageAction::ALL {
            let key = table
                .get(action.key())
                .and_then(toml::Value::as_str)
                .and_then(PageKey::parse);
            if key.is_some() {
                read.keys[action as usize] = key;
                table.remove(action.key());
            }
        }
        for (key, value) in &table {
            log::warn!(
                "settings.toml: page_tools.{key} = {value} is nothing this version knows; \
                 ignored, and kept in the file"
            );
        }
        read.kept = (!table.is_empty()).then_some(toml::Value::Table(table));
        read
    }

    fn to_toml(&self) -> toml::Value {
        let mut table = match &self.kept {
            Some(toml::Value::Table(kept)) => kept.clone(),
            // Not a table: it stays until there is something to write in its place.
            Some(other)
                if *self
                    == (Self {
                        kept: self.kept.clone(),
                        ..Self::default()
                    }) =>
            {
                return other.clone();
            }
            _ => toml::Table::new(),
        };
        if self.badge {
            table.insert(BADGE_KEY.to_owned(), true.into());
        }
        if self.hold_rate.to_bits() != HOLD_RATE_DEFAULT.to_bits() {
            table.insert(HOLD_RATE_KEY.to_owned(), self.hold_rate.into());
        }
        for action in PageAction::ALL {
            if let Some(key) = self.key(action) {
                table.insert(action.key().to_owned(), key.to_string().into());
            }
        }
        toml::Value::Table(table)
    }
}

/// `rate` on the step and in [`HOLD_RATE_RANGE`]; `None` for one that is not a finite number.
fn snap_hold_rate(rate: f64) -> Option<f64> {
    rate.is_finite()
        .then(|| round_to_step(rate).clamp(*HOLD_RATE_RANGE.start(), *HOLD_RATE_RANGE.end()))
}

impl Serialize for PageTools {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_toml().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PageTools {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        toml::Value::deserialize(deserializer).map(Self::from_toml)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    fn key(text: &str) -> PageKey {
        PageKey::parse(text).unwrap_or_else(|| panic!("{text} is a page key"))
    }

    fn read(text: &str) -> Settings {
        toml::from_str(text).expect("the settings never fail on page_tools")
    }

    fn table(text: &str) -> toml::Value {
        toml::Value::Table(text.parse().expect("a table"))
    }

    #[test]
    fn every_key_there_is_prints_and_reads_back_as_itself() {
        let mut count = 0;
        for (code, name) in KEYS {
            assert!(!name.is_empty());
            for shift in [false, true] {
                if let Some(key) = PageKey::new(code, shift) {
                    assert_eq!(PageKey::parse(&key.to_string()), Some(key), "{key}");
                    count += 1;
                }
            }
        }
        // Every one alone, and all but the numeric pad's ten digits and decimal point with Shift.
        assert_eq!(count, 2 * KEYS.len() - 11);
        assert_eq!(key(" shift + keyz ").to_string(), "Shift+KeyZ");
        assert_eq!(key("KeyZ").label(), "Z");
        assert_eq!(key("Shift+BracketLeft").label(), "Shift+[");
    }

    #[test]
    fn the_keys_pages_and_browsers_live_by_are_refused() {
        for text in [
            "",
            "+",
            "Shift",
            "Shift+",
            "Z",
            "я",
            "ArrowLeft",
            "F1",
            "F13",
            "Tab",
            "Escape",
            "Enter",
            "NumpadEnter",
            "Space",
            "Backspace",
            "ShiftLeft",
            "Ctrl+KeyZ",
            "Alt+KeyZ",
            "Win+KeyZ",
            "Ctrl+Shift+KeyZ",
            "Shift+Shift+KeyZ",
            "Shift+Numpad1",
            "Shift+NumpadDecimal",
        ] {
            assert_eq!(PageKey::parse(text), None, "{text:?}");
        }
        assert!(PageKey::parse("Numpad1").is_some());
        assert!(PageKey::parse("Shift+NumpadAdd").is_some());
    }

    #[test]
    fn nothing_is_on_by_default_and_nothing_is_written() {
        let tools = PageTools::default();
        assert!(!tools.badge());
        assert_eq!(tools.hold_rate(), 2.0);
        assert_eq!(tools.keys().count(), 0);
        assert!(!tools.is_active());
        assert!(tools.is_empty());
        let text = toml::to_string_pretty(&Settings::default()).expect("serialise");
        assert!(!text.contains("page_tools"), "{text}");
    }

    #[test]
    fn the_tools_round_trip_through_the_file() {
        let mut settings = Settings::default();
        assert!(settings.page_tools.set_badge(true));
        assert!(!settings.page_tools.set_badge(true));
        assert!(settings.page_tools.set_hold_rate(3.0));
        assert!(
            settings
                .page_tools
                .set_key(PageAction::Slower, Some(key("Shift+Comma")))
        );
        let text = toml::to_string_pretty(&settings).expect("serialise");
        assert!(text.contains("[page_tools]"), "{text}");
        assert!(text.contains("slower = \"Shift+Comma\""), "{text}");
        assert!(text.contains("hold_rate = 3.0"), "{text}");
        assert!(!text.contains("faster"), "{text}");
        assert_eq!(read(&text).page_tools, settings.page_tools);
    }

    #[test]
    fn the_held_speed_stays_on_its_step_and_in_its_range() {
        let mut tools = PageTools::default();
        for (asked, got) in [(1.0, 1.05), (9.0, 4.0), (2.504, 2.5), (1.337, 1.34)] {
            tools.set_hold_rate(asked);
            assert_eq!(tools.hold_rate(), got, "{asked}");
        }
        assert!(!tools.set_hold_rate(f64::NAN));
        assert_eq!(tools.hold_rate(), 1.34);
        assert!(tools.set_hold_rate(2.0));
        assert!(tools.is_empty(), "the default is not written");
        assert_eq!(
            PageTools::from_toml(table("hold_rate = 3")).hold_rate(),
            3.0
        );
    }

    #[test]
    fn what_is_not_understood_is_kept_word_for_word_and_does_nothing() {
        let text = "slower = \"Ctrl+KeyZ\"\nfaster = 7\nhold_rate = \"fast\"\nbadge = \"yes\"\n\
                    reset = \"KeyC\"\nfuture = [1, 2]\n";
        let tools = PageTools::from_toml(table(text));
        assert!(!tools.badge());
        assert_eq!(tools.hold_rate(), 2.0);
        assert_eq!(
            tools.keys().collect::<Vec<_>>(),
            [(PageAction::Reset, key("KeyC"))]
        );
        assert_eq!(tools.to_toml(), table(text));

        // Setting an entry replaces what was kept there, and nothing else.
        let mut set = tools.clone();
        assert!(set.set_key(PageAction::Slower, None), "the kept value goes");
        assert!(set.set_key(PageAction::Faster, Some(key("KeyX"))));
        set.set_badge(false);
        set.set_hold_rate(2.0);
        assert_eq!(
            set.to_toml(),
            table("faster = \"KeyX\"\nreset = \"KeyC\"\nfuture = [1, 2]\n")
        );

        // Something that is no table stays until there is something to write.
        let mut odd = PageTools::from_toml(true.into());
        assert!(!odd.is_active());
        assert!(!odd.is_empty());
        assert_eq!(odd.to_toml(), toml::Value::Boolean(true));
        odd.set_badge(true);
        assert_eq!(odd.to_toml(), table("badge = true"));
    }

    #[test]
    fn a_bad_table_never_costs_the_rest_of_the_file() {
        let settings = read("page_tools = 5\nspeed_modes_off = true\n");
        assert!(settings.speed_modes_off);
        let text = toml::to_string_pretty(&settings).expect("serialise");
        assert!(text.contains("page_tools = 5"), "{text}");
    }

    #[test]
    fn one_key_does_one_thing() {
        let mut tools = PageTools::default();
        assert!(tools.use_suggested_keys());
        assert!(!tools.use_suggested_keys());
        assert_eq!(tools.keys().count(), PageAction::COUNT);
        assert_eq!(
            tools.used_by(PageAction::Faster, key("Shift+KeyZ")),
            Some(PageAction::Slower)
        );
        assert_eq!(tools.used_by(PageAction::Slower, key("Shift+KeyZ")), None);
        tools.set_key(PageAction::Loop, Some(key("Shift+KeyZ")));
        assert_eq!(
            tools.keys().map(|(action, _)| action).collect::<Vec<_>>(),
            [
                PageAction::Slower,
                PageAction::Faster,
                PageAction::Reset,
                PageAction::Hold
            ],
            "the first action with a key has it"
        );
        assert!(tools.is_active());
        assert!(tools.clear_keys());
        assert!(!tools.clear_keys());
        assert!(!tools.is_active());
        assert!(tools.is_empty());
    }
}
