//! The original's palette, the fonts, and the egui `Visuals` derived from them.
//!
//! The two palettes are transcribed verbatim from `FxTheme::theme_colors_`
//! (`fxsound/Source/GUI/FxTheme.cpp:22-28`). The original stores them as 24-bit RGB and applies an
//! alpha at each use site, so [`Palette::color`] returns an opaque colour and the callers that need
//! transparency say so explicitly — exactly as the C++ does.

use crate::typeface::Weight;
use crossfx_core::{ThemeMode, ThemePreset};
use egui::{Color32, CornerRadius, FontDefinitions, FontId, Stroke, Visuals};

/// Every named colour in the original theme, in `FxColor` order.
///
/// The order matters: it indexes [`DARK`] and [`LIGHT`], which are transcribed as flat arrays so
/// they can be diffed line-by-line against `FxTheme.cpp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum FxColor {
    WindowBackground = 0,
    WidgetBackground = 1,
    MenuBackground = 2,
    Outline = 3,
    DefaultText = 4,
    DefaultFill = 5,
    HighlightedText = 6,
    HighlightedFill = 7,
    MenuText = 8,
    ComboBoxBackground = 9,
    TextButtonBackground = 10,
    ImageButton = 11,
    HintText = 12,
    ValidTextBorder = 13,
    InvalidTextBorder = 14,
    ControlBackground = 15,
    SliderTrack = 16,
    SliderHighlight = 17,
    GraphHigh = 18,
    GraphLow = 19,
    EqStart = 20,
    EqEnd = 21,
    VerticalSliderLow = 22,
    MenuHighlightBackground = 23,
    PanelBackground = 24,
    RowOutline = 25,
    SelectedRowOutline = 26,
}

/// Number of entries in each palette (`FxColor::NumColors`).
pub const NUM_COLORS: usize = 27;

/// `FxTheme::theme_colors_[FxThemeMode::Dark]`.
pub const DARK: [u32; NUM_COLORS] = [
    0x18_1818, 0x18_1818, 0x38_3838, 0x2b_2b2b, 0xb1_b1b1, 0x00_0000, 0xff_ffff, 0x0c_0c0c,
    0xff_ffff, 0x00_0000, 0xd5_1535, 0xe6_3462, 0x7f_7f7f, 0x00_9cdd, 0xd5_1535, 0x0f_0f0f,
    0xe3_3250, 0xf7_546f, 0xd5_1535, 0xfe_566a, 0xef_4b65, 0x74_2834, 0xf3_f3f3, 0x41_4141,
    0x00_0000, 0xb1_b1b1, 0xe6_3462,
];

/// `FxTheme::theme_colors_[FxThemeMode::Light]`.
pub const LIGHT: [u32; NUM_COLORS] = [
    0xf5_f5f5, 0xf5_f5f5, 0xc7_c7c7, 0xfa_fafa, 0x4e_4e4e, 0xff_ffff, 0x00_0000, 0xe0_e0e0,
    0x00_0000, 0xd7_d7d7, 0x1a_c1ff, 0x23_b6eb, 0x7f_7f7f, 0x00_9cdd, 0xd5_1535, 0xe0_e0e0,
    0x0a_4d66, 0x53_ccff, 0x1a_c1ff, 0x72_d8ff, 0x33_c8ff, 0x06_3244, 0x1c_1c1c, 0xb9_b9b9,
    0xc0_c0c0, 0x4e_4e4e, 0x23_b6eb,
];

/// Nord theme palette, adapted from the Nord colour scheme (`theme::Palette`'s credits live in
/// [`crossfx_core::ThemePreset::credit`]).
pub const NORD: [u32; NUM_COLORS] = [
    0x2e_3440, 0x2e_3440, 0x3b_4252, 0x43_4c5e, 0xd8_dee9, 0x24_2933, 0xec_eff4, 0x27_2c36,
    0xec_eff4, 0x24_2933, 0x4c_6a92, 0x88_c0d0, 0x81_92ab, 0x88_c0d0, 0xbf_616a, 0x24_2933,
    0x5e_81ac, 0x88_c0d0, 0x5e_81ac, 0x88_c0d0, 0x8f_bcbb, 0x3b_4f6b, 0xe5_e9f0, 0x4c_566a,
    0x1b_1f27, 0x4c_566a, 0x88_c0d0,
];

/// Gruvbox theme palette.
pub const GRUVBOX: [u32; NUM_COLORS] = [
    0x28_2828, 0x28_2828, 0x3c_3836, 0x50_4945, 0xd5_c4a1, 0x1d_2021, 0xfb_f1c7, 0x1f_2223,
    0xfb_f1c7, 0x1d_2021, 0xb5_490a, 0xfe_8019, 0xa8_9984, 0x8e_c07c, 0xfb_4934, 0x1d_2021,
    0xd6_5d0e, 0xfa_bd2f, 0xd6_5d0e, 0xfa_bd2f, 0xfe_8019, 0x6b_3009, 0xeb_dbb2, 0x50_4945,
    0x14_1617, 0x66_5c54, 0xfe_8019,
];

/// Dracula theme palette.
pub const DRACULA: [u32; NUM_COLORS] = [
    0x28_2a36, 0x28_2a36, 0x38_3b4d, 0x44_475a, 0xd8_dae8, 0x1e_2029, 0xf8_f8f2, 0x21_222c,
    0xf8_f8f2, 0x1e_2029, 0x7b_4bb7, 0xbd_93f9, 0x8b_98c7, 0x8b_e9fd, 0xff_5555, 0x1e_2029,
    0xbd_93f9, 0xff_79c6, 0xbd_93f9, 0xff_79c6, 0xff_79c6, 0x53_3578, 0xf8_f8f2, 0x44_475a,
    0x16_171f, 0x62_72a4, 0xff_79c6,
];

/// Tokyo Night theme palette.
pub const TOKYO_NIGHT: [u32; NUM_COLORS] = [
    0x1a_1b26, 0x1a_1b26, 0x24_283b, 0x33_3a56, 0xa9_b1d6, 0x13_141c, 0xe0_e7ff, 0x16_1721,
    0xe0_e7ff, 0x13_141c, 0x3b_58a3, 0x7a_a2f7, 0x73_7aa2, 0x7d_cfff, 0xf7_768e, 0x13_141c,
    0x7a_a2f7, 0xbb_9af7, 0x7a_a2f7, 0x7d_cfff, 0xbb_9af7, 0x32_3e6e, 0xc0_caf5, 0x34_3b58,
    0x0d_0e14, 0x56_5f89, 0x7a_a2f7,
];

/// Rosé Pine theme palette.
pub const ROSE_PINE: [u32; NUM_COLORS] = [
    0x19_1724, 0x19_1724, 0x26_233a, 0x39_3552, 0xc8_c4dc, 0x12_101b, 0xf2_f0ff, 0x15_1320,
    0xf2_f0ff, 0x12_101b, 0x9e_4263, 0xeb_6f92, 0x90_8caa, 0x9c_cfd8, 0xeb_6f92, 0x12_101b,
    0xeb_6f92, 0xeb_bcba, 0xeb_6f92, 0xc4_a7e7, 0xeb_bcba, 0x5c_2c44, 0xe0_def4, 0x39_3552,
    0x0e_0d16, 0x6e_6a86, 0xeb_bcba,
];

/// Kanagawa theme palette.
pub const KANAGAWA: [u32; NUM_COLORS] = [
    0x1f_1f28, 0x1f_1f28, 0x2a_2a37, 0x3c_3c4f, 0xc8_c093, 0x16_161d, 0xef_ead2, 0x18_1820,
    0xef_ead2, 0x16_161d, 0x45_5f96, 0x7e_9cd8, 0x8e_8a7e, 0x7a_a89f, 0xe4_6876, 0x16_161d,
    0x7e_9cd8, 0xdc_a561, 0x7e_9cd8, 0xdc_a561, 0x95_7fb8, 0x39_4669, 0xdc_d7ba, 0x36_3646,
    0x10_1016, 0x54_546d, 0xdc_a561,
];

/// Everforest theme palette.
pub const EVERFOREST: [u32; NUM_COLORS] = [
    0x2d_353b, 0x2d_353b, 0x3a_464c, 0x4f_5b58, 0xd3_c6aa, 0x23_2a2e, 0xf2_ebd9, 0x26_2d32,
    0xf2_ebd9, 0x23_2a2e, 0x4c_6e42, 0xa7_c080, 0x9d_a9a0, 0x83_c092, 0xe6_7e80, 0x23_2a2e,
    0x83_c092, 0xa7_c080, 0x83_c092, 0xdb_bc7f, 0xa7_c080, 0x38_523e, 0xd3_c6aa, 0x47_5258,
    0x1b_2125, 0x62_706c, 0xa7_c080,
];

/// Christmas festive evergreen & crimson-gold theme palette (CrossFX's own).
pub const CHRISTMAS: [u32; NUM_COLORS] = [
    0x12_201b, 0x12_201b, 0x1d_332b, 0x2b_4a3e, 0xd2_e3db, 0x0b_1411, 0xf7_faf8, 0x0e_1915,
    0xf7_faf8, 0x0b_1411, 0xb0_1c26, 0xe8_3f48, 0x8a_a89b, 0x34_b378, 0xff_5c66, 0x0b_1411,
    0xd9_303b, 0xf5_c542, 0xe8_3f48, 0xf5_c542, 0x34_b378, 0x7a_1c24, 0xf0_f7f4, 0x28_473b,
    0x07_0f0c, 0x43_695a, 0xf5_c542,
];

/// The lightest grey [`Palette::greyed`] gives in the light palette: `#767676`, 3.4:1 on the light
/// `ControlBackground` (`#e0e0e0`) the visualizer and the equalizer are drawn on.
pub const LIGHT_GREY_LIMIT: u8 = 0x76;

/// WCAG 2's contrast ratio between two opaque colours, 1 to 21.
#[must_use]
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    fn channel(value: u8) -> f32 {
        let c = f32::from(value) / 255.0;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    let luminance =
        |c: Color32| 0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b());
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The active palette.
///
/// The theme the window is drawn in: the original's dark or light table, and whether it is the
/// original's theme exactly as it is ([`Palette::windows`]), which «Like the original FxSound LLC»
/// = Interface and above ask for. Every colour the window paints comes through here, so this is
/// also where a theme of a later version gives way to the original's at those levels
/// ([`crossfx_core::LaterFeature::Themes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    mode: ThemeMode,
    preset: ThemePreset,
    windows: bool,
}

impl Palette {
    #[must_use]
    pub const fn new(mode: ThemeMode) -> Self {
        Self {
            mode,
            preset: ThemePreset::Default,
            windows: false,
        }
    }

    /// Apply a global theme preset (`ThemePreset::Default` uses `mode`).
    #[must_use]
    pub const fn with_preset(self, preset: ThemePreset) -> Self {
        Self { preset, ..self }
    }

    /// The effective theme preset: reverts to `Default` when the original's look is in force
    /// ([`Palette::windows`]).
    #[must_use]
    pub const fn preset(self) -> ThemePreset {
        if self.windows {
            ThemePreset::Default
        } else {
            self.preset
        }
    }

    /// The preset asked for before [`Palette::windows`] clamps it to the original's palette.
    #[must_use]
    pub const fn raw_preset(self) -> ThemePreset {
        self.preset
    }

    /// The palette of the original FxSound for Windows exactly as it is, the two legibility repairs
    /// of 0.4.0 undone ([`crossfx_core::WindowsLook::Palette`], 0.4.0 audit #24 and #25): a graph
    /// that is switched off greys by the original's `withSaturation(0)`, which turns the light
    /// theme's blues white, and a rule or a menu's edge is `Outline`, `#fafafa` on the light
    /// window. The dark palette is the same either way.
    #[must_use]
    pub const fn windows(self, windows: bool) -> Self {
        Self { windows, ..self }
    }

    /// Whether this is the original's theme as it is ([`Palette::windows`]).
    #[must_use]
    pub const fn is_windows(self) -> bool {
        self.windows
    }

    #[must_use]
    pub const fn mode(self) -> ThemeMode {
        self.mode
    }

    #[must_use]
    pub const fn is_dark(self) -> bool {
        match self.preset() {
            ThemePreset::Default => matches!(self.mode, ThemeMode::Dark),
            _ => true,
        }
    }

    /// Three representative swatches `[background, accent, secondary accent]` for the theme
    /// cards in Settings ▸ Appearance.
    #[must_use]
    pub const fn preview_swatches(preset: ThemePreset, mode: ThemeMode) -> [Color32; 3] {
        let palette = Self::new(mode).with_preset(preset);
        [
            palette.color(FxColor::WindowBackground),
            palette.color(FxColor::ImageButton),
            palette.color(FxColor::GraphLow),
        ]
    }

    /// An opaque colour from the active palette.
    #[must_use]
    pub const fn color(self, id: FxColor) -> Color32 {
        let table = match self.preset() {
            ThemePreset::Default => match self.mode {
                ThemeMode::Dark => &DARK,
                ThemeMode::Light => &LIGHT,
            },
            ThemePreset::Nord => &NORD,
            ThemePreset::Gruvbox => &GRUVBOX,
            ThemePreset::Dracula => &DRACULA,
            ThemePreset::TokyoNight => &TOKYO_NIGHT,
            ThemePreset::RosePine => &ROSE_PINE,
            ThemePreset::Kanagawa => &KANAGAWA,
            ThemePreset::Everforest => &EVERFOREST,
            ThemePreset::Christmas => &CHRISTMAS,
        };
        let rgb = table[id as usize];
        Color32::from_rgb(
            ((rgb >> 16) & 0xff) as u8,
            ((rgb >> 8) & 0xff) as u8,
            (rgb & 0xff) as u8,
        )
    }

    /// A colour from the active palette at a given alpha, matching the original's
    /// `Colour(...).withAlpha(a)` idiom.
    #[must_use]
    pub fn color_alpha(self, id: FxColor, alpha: f32) -> Color32 {
        let c = self.color(id);
        Color32::from_rgba_unmultiplied(
            c.r(),
            c.g(),
            c.b(),
            (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    /// The fill behind a selected or highlighted row, menu item or segmented pill.
    ///
    /// [`FxColor::TextButtonBackground`], not [`FxColor::ImageButton`]: with
    /// [`Palette::selection_text`] on top it keeps at least 4.5:1 (WCAG AA for small text) in the
    /// Default dark and light palettes and in every custom preset. `ImageButton` behind
    /// `HighlightedText` is 4.17:1 in Default dark and falls to 1.68–3.82:1 in most presets.
    #[must_use]
    pub const fn selection_fill(self) -> Color32 {
        self.color(FxColor::TextButtonBackground)
    }

    /// The text drawn on [`Palette::selection_fill`].
    #[must_use]
    pub const fn selection_text(self) -> Color32 {
        self.color(FxColor::HighlightedText)
    }

    /// The window's background, used for the root clear colour too.
    #[must_use]
    pub const fn window_background(self) -> Color32 {
        self.color(FxColor::WindowBackground)
    }

    /// The line along the window's edge where CrossFX draws it: the background a little towards the
    /// palette's text, so that it shows against the window in every palette without standing out.
    #[must_use]
    pub fn window_edge(self) -> Color32 {
        self.window_background()
            .lerp_to_gamma(self.color(FxColor::HighlightedText), 0.18)
    }

    /// The rounded content panel behind the controls (`PanelBackground` at α 0.2).
    #[must_use]
    pub fn panel_background(self) -> Color32 {
        self.color_alpha(FxColor::PanelBackground, 0.2)
    }

    /// A rule between two areas and the edge of a menu: `Outline`, except in the light palette.
    ///
    /// The light `Outline` is `#fafafa`, 1.04:1 on the `#f5f5f5` window, so the Settings rule and
    /// the hamburger menu's edge the original draws in it are not there at all (0.4.0 audit #25).
    /// The light palette's own `#c0c0c0` — its `PanelBackground` — is used instead; the palette
    /// tables are left as the original's. The original's theme ([`Palette::windows`]) keeps
    /// `Outline`.
    #[must_use]
    pub const fn divider(self) -> Color32 {
        if !self.is_dark() && !self.windows {
            Color32::from_rgb(0xc0, 0xc0, 0xc0)
        } else {
            self.color(FxColor::Outline)
        }
    }

    /// `colour` greyed out, as a graph shows it while what it draws is switched off: the
    /// visualizer with the power off and the equalizer's curve while it is bypassed.
    ///
    /// The original's `Colour::withSaturation(0.0f)` round-trips through HSB and keeps the
    /// brightness, `max(r, g, b)` (`FxVisualizer.cpp:177-199`), which the dark palette keeps. In
    /// the light palette that turns the light blues white, `#1ac1ff` and `#72d8ff` into `#ffffff`
    /// on a `#e0e0e0` panel, 1.3:1, and the graph is gone — "a real legibility bug", which 0.3.0
    /// reproduced (0.4.0 audit #24). There the grey is the colour's luma instead, and no lighter
    /// than [`LIGHT_GREY_LIMIT`], which still reads at 3:1 on the panel. Alpha is kept. The
    /// original's theme ([`Palette::windows`]) keeps the brightness, as the original does, in both
    /// palettes.
    #[must_use]
    pub fn greyed(self, colour: Color32) -> Color32 {
        let [r, g, b, a] = colour.to_srgba_unmultiplied();
        let grey = if self.is_dark() || self.windows {
            r.max(g).max(b)
        } else {
            let luma = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
            (luma.round() as u8).min(LIGHT_GREY_LIMIT)
        };
        Color32::from_rgba_unmultiplied(grey, grey, grey, a)
    }

    /// egui `Visuals` that make stock widgets look like the original's.
    ///
    /// Custom-painted widgets (sliders, the EQ, the visualizer, the title bar) do not read these;
    /// they take colours from the palette directly. This exists so that anything drawn with a
    /// stock egui widget — menus, text edits, scroll bars, tooltips — still matches.
    #[must_use]
    pub fn visuals(self) -> Visuals {
        let mut v = if self.is_dark() {
            Visuals::dark()
        } else {
            Visuals::light()
        };

        let text = self.color(FxColor::DefaultText);
        let highlighted_text = self.color(FxColor::HighlightedText);
        let fill = self.color(FxColor::DefaultFill);
        let accent = self.color(FxColor::TextButtonBackground);

        v.override_text_color = Some(text);
        v.panel_fill = self.window_background();
        v.window_fill = self.window_background();
        v.extreme_bg_color = fill;
        v.faint_bg_color = self.color(FxColor::ControlBackground);
        v.code.bg_color = self.color(FxColor::ControlBackground);
        v.hyperlink_color = highlighted_text;
        v.warn_fg_color = self.color(FxColor::InvalidTextBorder);
        v.error_fg_color = self.color(FxColor::InvalidTextBorder);

        v.window_stroke = Stroke::new(1.0, self.divider());
        v.window_corner_radius = CornerRadius::same(crate::layout::WINDOW_CORNER_RADIUS as u8);
        v.menu_corner_radius = CornerRadius::same(8);

        v.selection.bg_fill = self.color_alpha(FxColor::SliderHighlight, 0.35);
        v.selection.stroke = Stroke::new(1.0, highlighted_text);

        let widgets = &mut v.widgets;
        widgets.noninteractive.bg_fill = self.window_background();
        widgets.noninteractive.weak_bg_fill = self.window_background();
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.divider());
        widgets.noninteractive.fg_stroke = Stroke::new(1.0, text);

        widgets.inactive.bg_fill = self.color(FxColor::ComboBoxBackground);
        widgets.inactive.weak_bg_fill = self.color(FxColor::ComboBoxBackground);
        widgets.inactive.bg_stroke = Stroke::new(1.0, self.color(FxColor::ComboBoxBackground));
        widgets.inactive.fg_stroke = Stroke::new(1.0, text);

        widgets.hovered.bg_fill = self.color(FxColor::MenuHighlightBackground);
        widgets.hovered.weak_bg_fill = self.color(FxColor::MenuHighlightBackground);
        widgets.hovered.bg_stroke = Stroke::new(1.0, self.color(FxColor::ImageButton));
        widgets.hovered.fg_stroke = Stroke::new(1.0, highlighted_text);

        widgets.active.bg_fill = accent;
        widgets.active.weak_bg_fill = accent;
        widgets.active.bg_stroke = Stroke::new(1.0, accent);
        widgets.active.fg_stroke = Stroke::new(1.0, highlighted_text);

        widgets.open.bg_fill = self.color(FxColor::ComboBoxBackground);
        widgets.open.weak_bg_fill = self.color(FxColor::ComboBoxBackground);
        widgets.open.bg_stroke = Stroke::new(1.0, self.color(FxColor::ValidTextBorder));
        widgets.open.fg_stroke = Stroke::new(1.0, text);

        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = CornerRadius::same(8);
        }

        v
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::new(ThemeMode::Dark)
    }
}

/// Font family names registered with egui.
pub use crate::typeface::families as fonts;

/// The fonts of the face the interface is shown in while the original look is off: Manrope, or
/// the Gilroy the user chose when CrossFX found it, with the CJK, Arabic and Thai fallbacks
/// behind either ([`crate::typeface`]).
///
/// The semibold and bold weights are families of their own because the original picks a face per
/// control rather than deriving a weight. A test sets its context in these for the real faces.
#[must_use]
pub fn font_definitions() -> FontDefinitions {
    crate::typeface::shown_definitions(false)
}

/// A [`FontId`] in the regular weight: egui's proportional family.
#[must_use]
pub fn regular(size: f32) -> FontId {
    FontId::new(size, Weight::Regular.family())
}

/// A [`FontId`] in the semibold weight: the original's `getNormalFont()`.
#[must_use]
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, Weight::SemiBold.family())
}

/// A [`FontId`] in the bold weight: the original's `getTitleFont()`.
#[must_use]
pub fn bold(size: f32) -> FontId {
    FontId::new(size, Weight::Bold.family())
}

/// The pitch of the `nav_caption` role's lines, as a share of its size.
///
/// Two lines of the largest caption size, 17 points, take 39.1 of the Settings tab button's 40.
/// Explicit rather than the face's own: with an Arabic face first in the chain the row height
/// would be the face's 2.112 em, and two lines of 12 points would take 50.7.
pub const NAV_CAPTION_PITCH: f32 = 1.15;

/// The `nav_caption` role: a Settings tab's caption set in two lines, Semibold at `size`, with the
/// explicit line pitch [`NAV_CAPTION_PITCH`].
#[must_use]
pub fn nav_caption(size: f32, colour: egui::Color32) -> egui::TextFormat {
    let mut format = egui::TextFormat::simple(semibold(size), colour);
    format.line_height = Some(size * NAV_CAPTION_PITCH);
    format
}

/// Install fonts and visuals on a context. Call once at startup and again on a theme change.
///
/// The face follows the palette: the original's palette is the original look
/// ([`Palette::is_windows`], «Like the original FxSound LLC» = Interface and above), which is set
/// in Gilroy when the user has it ([`crate::typeface::shown`]). From here on the Pro and Lite
/// windows keep the face up to date by themselves, at the top of every frame they draw
/// ([`crate::typeface::sync`]).
pub fn apply(ctx: &egui::Context, palette: Palette) {
    crate::typeface::install(ctx, palette.is_windows());
    ctx.set_visuals(palette.visuals());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_palettes_are_complete() {
        assert_eq!(DARK.len(), NUM_COLORS);
        assert_eq!(LIGHT.len(), NUM_COLORS);
    }

    #[test]
    fn transcription_spot_checks_match_fxtheme_cpp() {
        let dark = Palette::new(ThemeMode::Dark);
        let light = Palette::new(ThemeMode::Light);

        assert_eq!(
            dark.color(FxColor::WindowBackground),
            Color32::from_rgb(0x18, 0x18, 0x18)
        );
        assert_eq!(
            light.color(FxColor::WindowBackground),
            Color32::from_rgb(0xf5, 0xf5, 0xf5)
        );
        // The original's red and its light-theme blue counterpart.
        assert_eq!(
            dark.color(FxColor::TextButtonBackground),
            Color32::from_rgb(0xd5, 0x15, 0x35)
        );
        assert_eq!(
            light.color(FxColor::TextButtonBackground),
            Color32::from_rgb(0x1a, 0xc1, 0xff)
        );
        // InvalidTextBorder is the one colour that is identical in both themes.
        assert_eq!(
            dark.color(FxColor::InvalidTextBorder),
            light.color(FxColor::InvalidTextBorder)
        );
        assert_eq!(
            dark.color(FxColor::HintText),
            light.color(FxColor::HintText)
        );
    }

    #[test]
    fn window_and_widget_background_are_identical_per_theme() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = Palette::new(mode);
            assert_eq!(
                p.color(FxColor::WindowBackground),
                p.color(FxColor::WidgetBackground)
            );
        }
    }

    #[test]
    fn the_light_divider_can_be_seen_on_the_window_and_on_a_menu_and_the_dark_one_is_the_outline() {
        // 0.4.0 audit #25: the light `Outline`, #fafafa, is 1.04:1 on the #f5f5f5 window.
        let light = Palette::new(ThemeMode::Light);
        let outline = light.color(FxColor::Outline);
        assert!(contrast_ratio(outline, light.window_background()) < 1.1);
        for behind in [light.window_background(), light.color(FxColor::DefaultFill)] {
            let ratio = contrast_ratio(light.divider(), behind);
            assert!(ratio > 1.5, "{ratio} on {behind:?}");
        }
        let dark = Palette::new(ThemeMode::Dark);
        assert_eq!(dark.divider(), dark.color(FxColor::Outline));
        // The palette table itself stays the original's.
        assert_eq!(LIGHT[FxColor::Outline as usize], 0xfa_fafa);
    }

    #[test]
    fn the_windows_theme_keeps_the_originals_outline_and_greys_white_in_the_light_palette() {
        // «Like the original FxSound LLC» = Interface: 0.4.0 audit #24 and #25 set back.
        let light = Palette::new(ThemeMode::Light).windows(true);
        assert!(light.is_windows() && !Palette::new(ThemeMode::Light).is_windows());
        assert_eq!(light.divider(), light.color(FxColor::Outline));
        assert_eq!(
            light.greyed(light.color(FxColor::GraphHigh)),
            Color32::WHITE,
            "#1ac1ff by withSaturation(0) is white"
        );
        assert_eq!(
            light.greyed(Color32::from_rgba_unmultiplied(0x1a, 0xc1, 0xff, 191)),
            Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 191)
        );
        // The dark palette is the original's either way.
        let dark = Palette::new(ThemeMode::Dark);
        for id in [FxColor::GraphHigh, FxColor::EqStart, FxColor::SliderTrack] {
            let colour = dark.color(id);
            assert_eq!(dark.windows(true).greyed(colour), dark.greyed(colour));
        }
        assert_eq!(dark.windows(true).divider(), dark.divider());
        // And the light palette off the mode keeps 0.4.0's repairs.
        let fixed = Palette::new(ThemeMode::Light);
        assert_ne!(fixed.divider(), light.divider());
        assert!(fixed.greyed(fixed.color(FxColor::GraphHigh)).r() <= LIGHT_GREY_LIMIT);
    }

    /// `docs/spec/04-equalizer-visualizer.md` §A8's precomputed greys, dark column:
    /// `Colour::withSaturation(0)` keeps HSB brightness, the channel maximum, not a mid grey.
    #[test]
    fn the_dark_palette_greys_as_the_original_does_keeping_the_brightest_channel() {
        let dark = Palette::new(ThemeMode::Dark);
        let spec_table = [
            (FxColor::SliderTrack, 0xe3),
            (FxColor::GraphHigh, 0xd5),
            (FxColor::GraphLow, 0xfe),
            (FxColor::EqStart, 0xef),
            (FxColor::EqEnd, 0x74),
            (FxColor::SliderHighlight, 0xf7),
        ];
        for (id, expected) in spec_table {
            assert_eq!(
                dark.greyed(dark.color(id)),
                Color32::from_rgb(expected, expected, expected),
                "{id:?}"
            );
        }
    }

    #[test]
    fn the_dark_palette_keeps_the_alpha_of_what_it_greys() {
        let dark = Palette::new(ThemeMode::Dark);
        let translucent = dark.color_alpha(FxColor::EqEnd, 0x55 as f32 / 255.0);
        let [r, g, b, a] = dark.greyed(translucent).to_srgba_unmultiplied();
        assert_eq!(a, 0x55);
        assert!(r == g && g == b, "{:?}", [r, g, b]);
        // The grey is `EqEnd`'s own brightest channel, 0x74, and not the premultiplied one, 0x26;
        // storing it premultiplied at a third alpha costs at most one step of rounding.
        assert!(r.abs_diff(0x74) <= 1, "{r:#x}");
    }

    #[test]
    fn the_light_palette_greys_to_luma_no_lighter_than_three_to_one_on_its_panels() {
        // 0.4.0 audit #24: `withSaturation(0)` turned both light graph colours white.
        let light = Palette::new(ThemeMode::Light);
        let panel = light.color(FxColor::ControlBackground);
        for id in [
            FxColor::GraphHigh,
            FxColor::GraphLow,
            FxColor::EqStart,
            FxColor::EqEnd,
            FxColor::SliderTrack,
            FxColor::VerticalSliderLow,
        ] {
            let grey = light.greyed(light.color(id));
            assert!(
                grey.r() == grey.g() && grey.g() == grey.b(),
                "{id:?}: {grey:?}"
            );
            assert!(grey.r() <= LIGHT_GREY_LIMIT, "{id:?}: {grey:?}");
            let ratio = contrast_ratio(grey, panel);
            assert!(
                ratio >= 3.0,
                "{id:?}: {grey:?} is {ratio:.2}:1 on {panel:?}"
            );
        }
        // A dark colour keeps its own luma rather than being lifted to the limit.
        assert_eq!(
            light.greyed(light.color(FxColor::SliderTrack)),
            Color32::from_rgb(0x41, 0x41, 0x41)
        );
        assert_eq!(
            light
                .greyed(Color32::from_rgba_unmultiplied(0x1a, 0xc1, 0xff, 191))
                .a(),
            191
        );
    }

    #[test]
    fn the_contrast_ratio_is_wcags() {
        assert!((contrast_ratio(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 1e-6);
        // #767676 on white is the classic 4.54:1.
        let grey = Color32::from_rgb(0x76, 0x76, 0x76);
        assert!((contrast_ratio(grey, Color32::WHITE) - 4.54).abs() < 0.01);
    }

    #[test]
    fn alpha_helper_preserves_rgb() {
        let p = Palette::default();
        let base = p.color(FxColor::PanelBackground);
        let faded = p.color_alpha(FxColor::PanelBackground, 0.2);
        assert_eq!(
            (faded.r(), faded.g(), faded.b()),
            (base.r(), base.g(), base.b())
        );
        assert_eq!(faded.a(), 51);
    }

    #[test]
    fn every_custom_preset_keeps_readable_contrast_and_gives_way_to_windows_parity() {
        for preset in ThemePreset::ALL {
            let p = Palette::new(ThemeMode::Light).with_preset(preset);
            assert_eq!(
                p.color(FxColor::WindowBackground),
                p.color(FxColor::WidgetBackground),
                "{preset:?}"
            );
            assert_eq!(p.raw_preset(), preset);
            if preset.is_dark_only() {
                assert!(
                    p.is_dark(),
                    "{preset:?} must be dark under a light base mode"
                );
                let bg = p.color(FxColor::WindowBackground);
                assert!(
                    contrast_ratio(p.color(FxColor::DefaultText), bg) >= 4.5,
                    "{preset:?} DefaultText contrast"
                );
                assert!(
                    contrast_ratio(p.color(FxColor::HighlightedText), bg) >= 7.0,
                    "{preset:?} HighlightedText contrast"
                );
                assert!(
                    contrast_ratio(
                        p.color(FxColor::HighlightedText),
                        p.color(FxColor::TextButtonBackground)
                    ) >= 4.0,
                    "{preset:?} TextButton contrast"
                );
                assert!(
                    contrast_ratio(p.color(FxColor::HintText), bg) >= 3.0,
                    "{preset:?} HintText contrast"
                );
                let win = p.windows(true);
                assert_eq!(win.preset(), ThemePreset::Default);
                assert_eq!(win.raw_preset(), preset);
                assert_eq!(
                    win.color(FxColor::WindowBackground),
                    Palette::new(ThemeMode::Light).color(FxColor::WindowBackground)
                );
                assert!(!win.is_dark(), "parity restores the original light palette");
            } else {
                assert!(!p.is_dark(), "the default preset follows the base mode");
                assert_eq!(
                    p.color(FxColor::WindowBackground),
                    Palette::new(ThemeMode::Light).color(FxColor::WindowBackground)
                );
            }
            let swatches = Palette::preview_swatches(preset, ThemeMode::Dark);
            assert_eq!(
                swatches[0],
                Palette::new(ThemeMode::Dark)
                    .with_preset(preset)
                    .window_background()
            );
        }
        // Proof the presets actually change colours rather than aliasing the default table.
        let default_bg = Palette::new(ThemeMode::Dark).window_background();
        for preset in ThemePreset::ALL {
            let p = Palette::new(ThemeMode::Dark).with_preset(preset);
            if preset != ThemePreset::Default {
                assert_ne!(p.window_background(), default_bg, "{preset:?}");
            }
        }
    }

    #[test]
    fn selected_rows_and_pills_meet_small_text_contrast_in_both_modes_and_every_preset() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            for preset in ThemePreset::ALL {
                for windows in [false, true] {
                    let p = Palette::new(mode).with_preset(preset).windows(windows);
                    let case = format!("{mode:?} {preset:?} windows={windows}");
                    let selection = contrast_ratio(p.selection_text(), p.selection_fill());
                    assert!(
                        selection >= 4.5,
                        "{case}: selected row/pill text {:?} on {:?} is {selection:.2}:1",
                        p.selection_text(),
                        p.selection_fill()
                    );
                    // The selected pill/row must stay visibly distinct from the unselected
                    // surface it sits on.
                    assert_ne!(
                        p.selection_fill(),
                        p.color(FxColor::ControlBackground),
                        "{case}: selected fill vanished"
                    );
                    // The other text pairs the Appearance cards and the selected lists draw.
                    for (text, fill) in [
                        (FxColor::HighlightedText, FxColor::ControlBackground),
                        (FxColor::DefaultText, FxColor::ControlBackground),
                        (FxColor::HighlightedText, FxColor::DefaultFill),
                        (FxColor::MenuText, FxColor::DefaultFill),
                    ] {
                        let ratio = contrast_ratio(p.color(text), p.color(fill));
                        assert!(ratio >= 4.5, "{case}: {text:?} on {fill:?} is {ratio:.2}:1");
                    }
                }
            }
        }
    }
}
