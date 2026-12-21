//! Appearance customization types: theme presets and visualizer animation styles.
//!
//! All values deserialize leniently from `settings.toml` so an unknown or mistyped value from a
//! newer version or hand edit only resets that single key to its default.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Attribution of a colour theme adapted from a third-party colour scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThemeCredit {
    /// Name of the scheme, as its authors write it.
    pub scheme: &'static str,
    /// The author or project that publishes the scheme.
    pub author: &'static str,
    /// The licence of the upstream scheme.
    pub licence: &'static str,
    /// The upstream copyright notice, where its licence file has one.
    pub copyright: &'static str,
    /// Address of the upstream repository.
    pub source: &'static str,
}

/// Built-in global theme presets available in Settings ▸ Appearance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ThemePreset {
    /// CrossFX's original dark/light palette controlled by [`crate::ThemeMode`].
    #[default]
    Default,
    /// Arctic, north-bluish palette.
    Nord,
    /// Retro warm earthy palette.
    Gruvbox,
    /// High-contrast dark purple/pink palette.
    Dracula,
    /// Clean night-city indigo/cyan palette.
    TokyoNight,
    /// Muted velvety dusk palette.
    RosePine,
    /// Deep ink & warm amber Japanese woodblock palette.
    Kanagawa,
    /// Soft forest green & warm parchment palette.
    Everforest,
    /// Festive evergreen & crimson-gold palette with optional snowfall and garland animations.
    Christmas,
}

impl ThemePreset {
    /// All presets in UI display order.
    pub const ALL: [Self; 9] = [
        Self::Default,
        Self::Nord,
        Self::Gruvbox,
        Self::Dracula,
        Self::TokyoNight,
        Self::RosePine,
        Self::Kanagawa,
        Self::Everforest,
        Self::Christmas,
    ];

    /// Stable key written to `settings.toml`, CLI APIs, and `--status`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Nord => "nord",
            Self::Gruvbox => "gruvbox",
            Self::Dracula => "dracula",
            Self::TokyoNight => "tokyo-night",
            Self::RosePine => "rose-pine",
            Self::Kanagawa => "kanagawa",
            Self::Everforest => "everforest",
            Self::Christmas => "christmas",
        }
    }

    /// Display name shown on the theme card.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Nord => "Nord",
            Self::Gruvbox => "Gruvbox",
            Self::Dracula => "Dracula",
            Self::TokyoNight => "Tokyo Night",
            Self::RosePine => "Rosé Pine",
            Self::Kanagawa => "Kanagawa",
            Self::Everforest => "Everforest",
            Self::Christmas => "Christmas",
        }
    }

    /// Whether the preset's display name should be passed to `i18n::tr`.
    ///
    /// Proper theme names (`Nord`, `Gruvbox`, `Dracula`, etc.) stay untranslated;
    /// `"Default"` and `"Christmas"` are translated.
    #[must_use]
    pub const fn translatable(self) -> bool {
        matches!(self, Self::Default | Self::Christmas)
    }

    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }

    /// Whether this preset forces a dark surface palette regardless of [`crate::ThemeMode`].
    #[must_use]
    pub const fn is_dark_only(self) -> bool {
        !matches!(self, Self::Default)
    }

    /// The third-party colour scheme this preset is adapted from, with its attribution.
    ///
    /// `None` for CrossFX's own palettes: the default dark/light pair and Christmas.
    #[must_use]
    pub const fn credit(self) -> Option<ThemeCredit> {
        let (scheme, author, licence, copyright, source) = match self {
            Self::Default | Self::Christmas => return None,
            Self::Nord => (
                "Nord",
                "Sven Greb (nordtheme)",
                "MIT",
                "Copyright (c) 2016-present Sven Greb <development@svengreb.de> (https://www.svengreb.de)",
                "https://github.com/nordtheme/nord",
            ),
            Self::Gruvbox => (
                "Gruvbox",
                "Pavel Pertsev (morhetz)",
                "MIT",
                "Copyright (c) Pavel Pertsev",
                "https://github.com/morhetz/gruvbox",
            ),
            Self::Dracula => (
                "Dracula",
                "Zeno Rocha and the Dracula Theme contributors",
                "MIT",
                "Copyright (c) 2023 Dracula Theme",
                "https://github.com/dracula/dracula-theme",
            ),
            Self::TokyoNight => (
                "Tokyo Night",
                "Folke Lemaitre (folke)",
                "Apache-2.0",
                "",
                "https://github.com/folke/tokyonight.nvim",
            ),
            Self::RosePine => (
                "Rosé Pine",
                "Rosé Pine",
                "MIT",
                "Copyright (c) 2023 Rosé Pine",
                "https://github.com/rose-pine/rose-pine-theme",
            ),
            Self::Kanagawa => (
                "Kanagawa",
                "Tommaso Laurenzi (rebelot)",
                "MIT",
                "Copyright (c) 2021 Tommaso Laurenzi",
                "https://github.com/rebelot/kanagawa.nvim",
            ),
            Self::Everforest => (
                "Everforest",
                "sainnhe",
                "MIT",
                "Copyright (c) 2019 sainnhe",
                "https://github.com/sainnhe/everforest",
            ),
        };
        Some(ThemeCredit {
            scheme,
            author,
            licence,
            copyright,
            source,
        })
    }

    /// Parse a preset name or key (case-insensitive; spaces, hyphens and underscores treated alike).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut norm = String::new();
        for c in text.trim().chars() {
            match c {
                '_' | ' ' => norm.push('-'),
                other => norm.extend(other.to_lowercase()),
            }
        }
        match norm.as_str() {
            "default" => Some(Self::Default),
            "nord" => Some(Self::Nord),
            "gruvbox" => Some(Self::Gruvbox),
            "dracula" => Some(Self::Dracula),
            "tokyo-night" | "tokyonight" => Some(Self::TokyoNight),
            "rose-pine" | "rosepine" | "rosé-pine" => Some(Self::RosePine),
            "kanagawa" => Some(Self::Kanagawa),
            "everforest" => Some(Self::Everforest),
            "christmas" | "xmas" => Some(Self::Christmas),
            _ => None,
        }
    }

    /// Lenient TOML decoder that never fails the whole settings file.
    #[must_use]
    pub fn from_toml(value: &toml::Value) -> Self {
        match value {
            toml::Value::String(text) => Self::parse(text).unwrap_or_else(|| {
                log::warn!("settings.toml: theme_preset = {text:?} is unknown; using default");
                Self::Default
            }),
            other => {
                log::warn!("settings.toml: theme_preset = {other} is not a string; using default");
                Self::Default
            }
        }
    }
}

impl Serialize for ThemePreset {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

impl<'de> Deserialize<'de> for ThemePreset {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        Ok(Self::from_toml(&value))
    }
}

/// Audio wave visualization animation modes for the Pro view visualizer strip.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum VisualizerStyle {
    /// Original 100-bar mirrored ripple spectrum.
    #[default]
    Classic,
    /// Smooth cosine-interpolated mirrored audio waveform with glow fill.
    Wave,
    /// 30 smooth vertical spectrum bars with floating peak-hold caps.
    Bars,
    /// 40 rounded-pill symmetric pulse bars with a glowing core line.
    Pulse,
    /// 32x10 glowing LED matrix grid with peak-hold indicators.
    Dots,
    /// Layered translucent flowing sinusoidal aurora ribbons.
    Aurora,
}

impl VisualizerStyle {
    /// All visualizer styles in UI display order.
    pub const ALL: [Self; 6] = [
        Self::Classic,
        Self::Wave,
        Self::Bars,
        Self::Pulse,
        Self::Dots,
        Self::Aurora,
    ];

    /// Stable key written to `settings.toml`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Wave => "wave",
            Self::Bars => "bars",
            Self::Pulse => "pulse",
            Self::Dots => "dots",
            Self::Aurora => "aurora",
        }
    }

    /// English translation key for `i18n::tr`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Wave => "Wave",
            Self::Bars => "Spectrum bars",
            Self::Pulse => "Mirror pulse",
            Self::Dots => "LED matrix",
            Self::Aurora => "Aurora",
        }
    }

    #[must_use]
    pub const fn is_classic(&self) -> bool {
        matches!(self, Self::Classic)
    }

    /// Parse a visualizer style key or label (case-insensitive).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut norm = String::new();
        for c in text.trim().chars() {
            match c {
                '_' | ' ' => norm.push('-'),
                other => norm.extend(other.to_lowercase()),
            }
        }
        match norm.as_str() {
            "classic" => Some(Self::Classic),
            "wave" => Some(Self::Wave),
            "bars" | "spectrum-bars" => Some(Self::Bars),
            "pulse" | "mirror-pulse" => Some(Self::Pulse),
            "dots" | "led-matrix" | "led" => Some(Self::Dots),
            "aurora" => Some(Self::Aurora),
            _ => None,
        }
    }

    /// Lenient TOML decoder that never fails the whole settings file.
    #[must_use]
    pub fn from_toml(value: &toml::Value) -> Self {
        match value {
            toml::Value::String(text) => Self::parse(text).unwrap_or_else(|| {
                log::warn!("settings.toml: visualizer_style = {text:?} is unknown; using classic");
                Self::Classic
            }),
            other => {
                log::warn!(
                    "settings.toml: visualizer_style = {other} is not a string; using classic"
                );
                Self::Classic
            }
        }
    }
}

impl Serialize for VisualizerStyle {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

impl<'de> Deserialize<'de> for VisualizerStyle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        Ok(Self::from_toml(&value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_preset_parses_all_variants_and_aliases() {
        for preset in ThemePreset::ALL {
            assert_eq!(ThemePreset::parse(preset.key()), Some(preset));
            assert_eq!(ThemePreset::parse(preset.name()), Some(preset));
            assert_eq!(
                ThemePreset::parse(&format!("  {}  ", preset.name().to_uppercase())),
                Some(preset)
            );
        }
        assert_eq!(
            ThemePreset::parse("tokyo_night"),
            Some(ThemePreset::TokyoNight)
        );
        assert_eq!(ThemePreset::parse("rose_pine"), Some(ThemePreset::RosePine));
        assert_eq!(ThemePreset::parse("rosé-pine"), Some(ThemePreset::RosePine));
        assert_eq!(ThemePreset::parse("xmas"), Some(ThemePreset::Christmas));
        assert_eq!(ThemePreset::parse("unknown"), None);
    }

    #[test]
    fn theme_preset_lenient_toml_never_errors() {
        assert_eq!(
            ThemePreset::from_toml(&toml::Value::String("Nord".into())),
            ThemePreset::Nord
        );
        assert_eq!(
            ThemePreset::from_toml(&toml::Value::String("nonexistent".into())),
            ThemePreset::Default
        );
        assert_eq!(
            ThemePreset::from_toml(&toml::Value::Integer(42)),
            ThemePreset::Default
        );
    }

    #[test]
    fn third_party_presets_name_their_scheme_author_and_licence() {
        for preset in ThemePreset::ALL {
            match preset.credit() {
                Some(credit) => {
                    assert_eq!(credit.scheme, preset.name(), "{preset:?}");
                    assert!(!credit.author.is_empty(), "{preset:?}");
                    assert!(!credit.licence.is_empty(), "{preset:?}");
                    assert!(credit.source.starts_with("https://"), "{preset:?}");
                }
                None => {
                    assert!(
                        matches!(preset, ThemePreset::Default | ThemePreset::Christmas),
                        "{preset:?} is a third-party scheme without credit"
                    );
                }
            }
        }
        assert_eq!(ThemePreset::Default.credit(), None);
        assert_eq!(ThemePreset::Christmas.credit(), None);
        let nord = ThemePreset::Nord.credit().expect("Nord credit");
        assert_eq!(nord.licence, "MIT");
        assert!(nord.author.contains("Sven Greb"));
        let tokyo = ThemePreset::TokyoNight
            .credit()
            .expect("Tokyo Night credit");
        assert_eq!(tokyo.licence, "Apache-2.0");
        assert_eq!(
            ThemePreset::RosePine
                .credit()
                .expect("Rosé Pine credit")
                .copyright,
            "Copyright (c) 2023 Rosé Pine"
        );
    }

    #[test]
    fn visualizer_style_parses_all_variants_and_aliases() {
        for style in VisualizerStyle::ALL {
            assert_eq!(VisualizerStyle::parse(style.key()), Some(style));
            assert_eq!(VisualizerStyle::parse(style.label()), Some(style));
        }
        assert_eq!(VisualizerStyle::parse("led"), Some(VisualizerStyle::Dots));
        assert_eq!(
            VisualizerStyle::parse("mirror_pulse"),
            Some(VisualizerStyle::Pulse)
        );
        assert_eq!(VisualizerStyle::parse("invalid"), None);
    }

    #[test]
    fn visualizer_style_lenient_toml_never_errors() {
        assert_eq!(
            VisualizerStyle::from_toml(&toml::Value::String("aurora".into())),
            VisualizerStyle::Aurora
        );
        assert_eq!(
            VisualizerStyle::from_toml(&toml::Value::Boolean(true)),
            VisualizerStyle::Classic
        );
    }
}
