//! The Settings window: a side nav and nine panes.
//!
//! Port of `FxSettingsDialog` (`GUI/FxSettingsDialog.{h,cpp}`) and of the device-priority list it
//! owns (`GUI/FxOutputPreference.{h,cpp}`). 610 × 597 outside, 600 × 510 of content, nine tab
//! buttons down the left and one pane to the right of a vertical rule
//! (`docs/spec/06-dialogs.md` §1). The original has three; the other three are CrossFX's, each
//! in the row the next button would have had in the original's own grid:
//!
//! - **Microphone** (0.4.0 design §1.4, §8): the global overrides over every voice preset, echo
//!   cancellation and the calibration wizard's entry point, built from the same checkbox, stepper
//!   and text button as the original's three, and the microphones' priority list, each row with
//!   the voice preset of its microphone in the Audio pane's row.
//! - **Applications** (`docs/0.4.0-apps.md`, "Interface"): every application that has played or
//!   recorded through CrossFX, each with a preset of its own per direction or CrossFX's, in a list
//!   built from the device priority list's box, combo, ✕ and rules.
//! - **Experimental** (`docs/0.5.0-windows-parity.md`): «Как в оригинальном FxSound LLC» /
//!   "Like the original FxSound LLC", one slider of three positions (four from 0.6.0) with a line
//!   under it that says what the position does. Always the last tab, and never hidden: it is the
//!   way back from every level. On Windows it also holds «Режим звука» / "Audio mode", the
//!   sound mode's selector (item 3.5, [`super::mode_pane`]): four rows, the state of the one that
//!   runs, seven lines about the entry looked at and a button row, with the entry's Details
//!   dialog ([`super::mode_details`]) opened over the window.
//!
//! ## Pure view
//!
//! [`SettingsDialog`] borrows [`SettingsState`] **immutably** and returns a
//! [`DialogResponse<SettingsAction>`]. Nothing here writes a setting, reorders a device, deletes a
//! preset file or even changes the selected tab: the app layer applies every action and hands the
//! new state back next frame, which is the same contract [`crate::state`] sets for the main
//! window. It is also what makes the whole window testable without a sound server, a settings
//! file or a compositor.
//!
//! ## Three deliberate departures
//!
//! 1. **The hotkey rows start empty, and there are six.** The original ships five chords and a
//!    "Disable keyboard shortcuts" checkbox; CrossFX assigns nothing until the user does, so there
//!    is nothing for such a checkbox to switch off. On Windows a row records the chord pressed in
//!    it ([`HotkeyPane::Editors`]). On Linux the desktop owns the keys: its `GlobalShortcuts`
//!    portal asks for them ([`HotkeyPane::Portal`]), or, without one, the rows are a reference
//!    table of the commands to bind in the compositor ([`HotkeyPane::Commands`]).
//! 2. **"Automatic updates" is gone.** `updater.exe /silent` has no analogue in CrossFX, which has
//!    no updater and installs nothing by itself; §9.6 says to drop the toggle and keep the key,
//!    and `crossfx_core::settings` already documents it as inert. The Maintenance section says so
//!    in one line instead of offering a switch that does nothing. What CrossFX does have, since
//!    1.1.1, is an update check by consent that downloads nothing: its own block, below.
//! 3. **"Reset presets to factory defaults" asks first, and does less.** The original deletes every
//!    user preset file with no confirmation at all (`FxController.cpp:1334-1382`, Open question
//!    4). CrossFX's reset discards unsaved changes and keeps every saved preset, so the button
//!    is offered only while some preset has unsaved changes. It only emits
//!    [`SettingsAction::ResetPresets`]; the window puts a [`super::MessageBox`] in front of it
//!    that says what it does (0.4.0 audit #21).
//!
//! `launch_toggle_`, on the other hand, is *restored*: the original hides "Launch on system
//! startup" behind `OperatingSystemType == Windows7` (`FxSettingsDialog.cpp:402-406`), so nobody
//! has seen it since 2015. It is always shown: on Linux it writes CrossFX's autostart entry,
//! `~/.config/autostart/io.github.blackixxce12.CrossFX.desktop` (§9.6), and on Windows its own
//! `CrossFX` Run value.

use super::browser_extras::{self, Editing, ExtraItem, SITES};
use super::cable_names::CableNamesPane;
use super::device_effects::DeviceEffectsPane;
use super::effect_setup::{OPTIONS, PORT_TICK};
use super::output_calibration::CALIBRATE;
use super::{
    ChromeResponse, DialogChrome, DialogResponse, TextButton, draw_fitted, draw_truncated,
    draw_wrapped, link, link_in, normal_font, small_font, title_font,
};
use crate::assets::{AssetCache, FxImage, rasterise};
use crate::modes::{APO_RESTORE, APO_SET_UP, APO_START_NOW, ApoPrimary, ModesPane, NO_APO_MARK};
use crate::speed::Translate;
use crate::state::{
    BrowserSummary, CABLE_NAMES_BUTTON, DEVICE_EFFECTS_BUTTON, ECHO_LISTENING_HINT, ECHO_REFERENCE,
    EchoCancelTrouble, GET_VB_CABLE, LEVEL_BUTTON, LEVEL_NOTE, MICROPHONE_NEEDS_CABLE, NO_CABLE,
    OPEN_WINDOWS_SETTINGS, PC_SOUND_IN_APO_MODE, PC_SOUND_MIC, PC_SOUND_MIC_HINT, PcSoundTrouble,
    RULE_BY_APP_FRONT, RULE_BY_APP_HEADING, RULE_BY_APP_NO_APPS, RULE_BY_APP_ONE_PRESET,
    SCRIPT_FETCHED_NOTICE, STOP_LEVELLING_BUTTON, STOP_LEVELLING_NOTE, VB_CABLE_EXPLAINED,
};
use crate::theme::{FxColor, Palette};
use crate::widgets::FxComboBox;
use crate::widgets::icon_button::{self, IconButton};
use crate::widgets::slider::{self, FxSlider};
use crossfx_core::apo_offers::Side;
use crossfx_core::audio_mode::Entry;
use crossfx_core::enhancers::Finding;
use crossfx_core::i18n::tr_args;
use crossfx_core::reverb::{
    DAMPING_RANGE_HZ, HIGH_PASS_RANGE_HZ, LOW_PASS_RANGE_HZ, PRE_DELAY_RANGE_MS, RT60_RANGE,
    STEREO_WIDTH_RANGE,
};
use crossfx_core::settings::VISUALIZER_INTENSITIES;
use crossfx_core::{
    AppKey, AudioMode, DeEsserMode, DenoiseChannelsOverride, DereverbLevel, DeviceDirection,
    EchoListening, InterfaceFont, NoiseSuppressionOverride, PageAction, PageKey, ParityClass,
    Platform, ReverbAlgorithm, ReverbConfig, Settings, SpeedMode, ThemeMode, ThemePreset,
    VisualizerStyle, WindowsLook, WindowsParity,
};
use egui::{
    Align2, Color32, Context, CornerRadius, CursorIcon, Id, Key, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, UiBuilder, Vec2, pos2, vec2,
};
use std::collections::HashMap;

// =============================================================================================
// Window and nav geometry (`docs/spec/06-dialogs.md` §1.3)
// =============================================================================================

/// `SettingsComponent::WIDTH` × `HEIGHT` (`FxSettingsDialog.h:190-191`).
use crossfx_core::i18n::{self, tr};

/// `SettingsComponent`'s content size. The nine tab buttons need the extra sixty points below
/// the original's 510: Experimental sits at `(20, 530, 150, 40)`, ending at 570.
pub const CONTENT_SIZE: Vec2 = vec2(600.0, 570.0);
/// Outer window size, from the shared formula.
pub const WINDOW_SIZE: Vec2 = vec2(610.0, 657.0);
/// `SettingsComponent::BUTTON_X` (`FxSettingsDialog.h:201`).
pub const BUTTON_X: f32 = 20.0;
/// `SettingsComponent::BUTTON_Y` — where the first tab button starts (`FxSettingsDialog.h:202`).
pub const BUTTON_Y: f32 = 50.0;
/// `BUTTON_WIDTH` × `BUTTON_HEIGHT` (`FxSettingsDialog.h:203-204`).
pub const BUTTON_SIZE: Vec2 = vec2(150.0, 40.0);
/// Vertical gap between tab buttons (`FxSettingsDialog.cpp:122-123`).
pub const BUTTON_GAP: f32 = 20.0;
/// `SettingsComponent::SEPARATOR_X` (`FxSettingsDialog.h:205`) — the pane starts one point right.
pub const SEPARATOR_X: f32 = 152.0;
/// `SettingsPane::X_MARGIN` (`FxSettingsDialog.h:85`).
pub const X_MARGIN: f32 = 20.0;
/// `SettingsPane::Y_MARGIN` (`FxSettingsDialog.h:86`).
pub const Y_MARGIN: f32 = 5.0;
/// `SettingsPane::TITLE_HEIGHT` (`FxSettingsDialog.h:87`).
pub const TITLE_HEIGHT: f32 = 24.0;

/// The tab button's icon square: side = button height, corner = height / 4
/// (`FxSettingsDialog.cpp:58-60`).
pub const NAV_ICON_CORNER: f32 = BUTTON_SIZE.y / 4.0;
/// The icon is drawn in that square `reduced(10, 10)` (`FxSettingsDialog.cpp:62`).
pub const NAV_ICON_INSET: f32 = 10.0;
/// The label starts `height + 5` points in (`FxSettingsDialog.cpp:73-75`).
pub const NAV_LABEL_GAP: f32 = 5.0;
/// How far short of the rule a tab's caption stops (0.4.0 audit #29).
pub const NAV_LABEL_CLEARANCE: f32 = 6.0;
/// The smallest a tab's caption is set in to fit, before it is elided: 0.7 of the normal font,
/// the least a JUCE label squeezes a line to (`Font::getDefaultMinimumHorizontalScaleFactor`).
pub const MIN_NAV_FONT: f32 = 12.0;

/// The pane, to the right of the rule.
///
/// The original computes `(SEPARATOR_X + 1, 1, getWidth() - SEPARATOR_X + 1, getHeight() - 1)`
/// (`FxSettingsDialog.cpp:125`), and `153 + 449 = 602` overhangs the 600-point content by two
/// points — a sign error. `docs/spec/06-dialogs.md` §1.3 says to use 447 and to note the
/// difference, which is what this does; every widget inside is then derived from *this* rect, so
/// the panes are two points narrower than the original's and nothing else moves.
#[must_use]
pub fn pane_rect(content: Rect) -> Rect {
    Rect::from_min_max(
        pos2(content.left() + SEPARATOR_X + 1.0, content.top() + 1.0),
        pos2(content.right(), content.bottom()),
    )
}

/// The vertical rule between the nav and the pane.
///
/// `FxSettingsDialog::paint` draws this at *window* x 152 while `SettingsComponent` lays the pane
/// out at *content* x 153, and the content is offset by `SHADOW_WIDTH`, so the original's line
/// lands five points to the left of the pane's edge and shows through the tab buttons' labels
/// (§1.2). Drawn once, whole, at the pane's edge, here; the captions stop short of it
/// ([`nav_label_rect`]).
#[must_use]
pub fn divider_x(content: Rect) -> f32 {
    pane_rect(content).left() - 1.0
}

/// One of the nine tab buttons: `(20, 50, 150, 40)`, `(20, 110, …)`, `(20, 170, …)`
/// (`FxSettingsDialog.cpp:121-123`), and CrossFX's six next rows of the same grid — Microphone
/// at `(20, 230, …)`, Applications at `(20, 290, …)`, Browser at `(20, 350, …)`, Appearance at
/// `(20, 410, …)`, Assistant at `(20, 470, …)` and Experimental at `(20, 530, …)`.
#[must_use]
pub fn nav_button_rect(content: Rect, index: usize) -> Rect {
    Rect::from_min_size(
        pos2(
            content.left() + BUTTON_X,
            content.top() + BUTTON_Y + index as f32 * (BUTTON_SIZE.y + BUTTON_GAP),
        ),
        BUTTON_SIZE,
    )
}

/// Where a tab button's caption goes: from `height + 5` points in, as the original's
/// (`FxSettingsDialog.cpp:73-75`), to [`NAV_LABEL_CLEARANCE`] short of the rule — 81 points.
///
/// The original's box is `width - height + 5` wide, 115 points, and runs past the rule at 87: its
/// three English captions stop short of it, but a translation did not (Bosnian `Opšte Opcije` for
/// General, about 103 points), nor do CrossFX's `Microphone` and `Applications` in English (about
/// 93 and 98), and the rule ran through them — 0.3.0 broke the rule around them instead, which
/// hid the collision and left the text over the pane's edge (0.4.0 audit #29). A caption now fits
/// this box: [`nav_caption_font`] sets one too long for it in a smaller size.
#[must_use]
pub fn nav_label_rect(button: Rect) -> Rect {
    let left = button.left() + button.height() + NAV_LABEL_GAP;
    // The button's own left is `BUTTON_X` into the content, and the rule `SEPARATOR_X`.
    let rule = button.left() - BUTTON_X + SEPARATOR_X;
    Rect::from_min_max(
        pos2(left, button.top()),
        pos2(rule - NAV_LABEL_CLEARANCE, button.bottom()),
    )
}

/// Where the original sets a tab's caption: `height + 5` points in and `width - height + 5`
/// wide, 115 points, past the rule (`FxSettingsDialog.cpp:73-75`). The button, 150 points wide,
/// clips what runs further. What «Like the original FxSound LLC» = Interface and above caption the
/// original's three tabs in ([`WindowsLook::NavCaptions`], 0.4.0 audit #29 set back).
#[must_use]
pub fn windows_nav_label_rect(button: Rect) -> Rect {
    let left = button.left() + button.height() + NAV_LABEL_GAP;
    Rect::from_min_size(
        pos2(left, button.top()),
        vec2(
            button.width() - button.height() + NAV_LABEL_GAP,
            button.height(),
        ),
    )
}

/// The font a tab's caption is set in: the normal font where the caption fits [`nav_label_rect`],
/// and otherwise the largest size down to [`MIN_NAV_FONT`] that does, in half points. A caption
/// too long even for that is elided at the smallest size by `draw_truncated`.
///
/// A smaller size rather than an ellipsis: `Applicati…` would not say which pane the button opens,
/// and JUCE's own labels squeeze a line that does not fit rather than cut it. egui cannot squeeze
/// a glyph sideways, so the whole caption is set smaller; the other captions keep the normal font.
#[must_use]
pub fn nav_caption_font(ctx: &Context, text: &str, room: f32) -> egui::FontId {
    let width = |size: f32| {
        ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(
                    text.to_owned(),
                    crate::theme::semibold(size),
                    Color32::PLACEHOLDER,
                )
                .size()
                .x
        })
    };
    let normal = width(super::NORMAL_FONT);
    if normal <= room || normal <= 0.0 {
        return normal_font();
    }
    // Width follows the size closely; start from the proportion and step down to be sure.
    let mut size = ((super::NORMAL_FONT * room / normal) * 2.0).floor() / 2.0;
    size = size.clamp(MIN_NAV_FONT, super::NORMAL_FONT);
    while size > MIN_NAV_FONT && width(size) > room {
        size = (size - 0.5).max(MIN_NAV_FONT);
    }
    crate::theme::semibold(size)
}

/// How a tab's caption is set: one line where it fits one, as [`nav_caption_font`] sets it, and
/// otherwise two, broken where the translation marks a long word ([`i18n::BREAK`], drawn as a
/// hyphen at the end of the first line) or at a space — whichever lets the two lines be set
/// largest.
///
/// Two lines are what CrossFX's own long captions need: «Экспериментальное» is 117.6 points
/// even at 12 points, in a box of 81, and an ellipsis would not say which pane the button opens.
/// They are set in the `nav_caption` role ([`crate::theme::nav_caption`]), whose line pitch is
/// explicit so that the two lines stay inside the 40-point button whichever face comes first in
/// the chain.
#[derive(Debug, Clone, PartialEq)]
pub struct NavCaption {
    /// One line, or two.
    pub lines: Vec<String>,
    /// The size they are set in.
    pub size: f32,
}

impl NavCaption {
    /// The caption as it is laid out: one line in the tab's font, or two in the `nav_caption`
    /// role, one under the other.
    #[must_use]
    pub fn layout(&self, ctx: &Context, colour: Color32) -> std::sync::Arc<egui::Galley> {
        let mut job = egui::text::LayoutJob::default();
        if let [line] = self.lines.as_slice() {
            job.append(
                line,
                0.0,
                egui::TextFormat::simple(crate::theme::semibold(self.size), colour),
            );
        } else {
            job.append(
                &self.lines.join("\n"),
                0.0,
                crate::theme::nav_caption(self.size, colour),
            );
        }
        ctx.fonts_mut(|fonts| fonts.layout_job(job))
    }
}

/// [`NavCaption`] for `text` in `room` points: `text` as [`i18n::tr_breakable`] gives it, with the
/// translation's break marks in it.
#[must_use]
pub fn nav_caption(ctx: &Context, text: &str, room: f32) -> NavCaption {
    let whole = text.replace(i18n::BREAK, "");
    let width = |text: &str, size: f32| {
        ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(
                    text.to_owned(),
                    crate::theme::semibold(size),
                    Color32::PLACEHOLDER,
                )
                .size()
                .x
        })
    };
    let font = nav_caption_font(ctx, &whole, room);
    if width(&whole, font.size) <= room {
        return NavCaption {
            lines: vec![whole],
            size: font.size,
        };
    }
    // Every place the caption may break: at a mark, with a hyphen, and at a space.
    let mut breaks: Vec<(String, String)> = Vec::new();
    for (at, _) in text.match_indices(i18n::BREAK) {
        let first = text[..at].replace(i18n::BREAK, "");
        let second = text[at + i18n::BREAK.len()..].replace(i18n::BREAK, "");
        breaks.push((
            format!("{}-", first.trim_end()),
            second.trim_start().to_owned(),
        ));
    }
    for (at, space) in text.char_indices().filter(|(_, c)| c.is_whitespace()) {
        let first = text[..at].replace(i18n::BREAK, "");
        let second = text[at + space.len_utf8()..].replace(i18n::BREAK, "");
        if !first.trim().is_empty() && !second.trim().is_empty() {
            breaks.push((first.trim().to_owned(), second.trim().to_owned()));
        }
    }
    // For each, the largest size in half points both lines fit at; the largest of those wins, and
    // of two at one size the better balanced.
    let mut best: Option<(f32, f32, (String, String))> = None;
    for (first, second) in breaks {
        let mut size = super::NORMAL_FONT;
        let fits = loop {
            let widest = width(&first, size).max(width(&second, size));
            if widest <= room {
                break Some(widest);
            }
            if size <= MIN_NAV_FONT {
                break None;
            }
            size = (size - 0.5).max(MIN_NAV_FONT);
        };
        if let Some(widest) = fits {
            let better = best.as_ref().is_none_or(|(best_size, best_widest, _)| {
                size > *best_size || (size == *best_size && widest < *best_widest)
            });
            if better {
                best = Some((size, widest, (first, second)));
            }
        }
    }
    match best {
        Some((size, _, (first, second))) => NavCaption {
            lines: vec![first, second],
            size,
        },
        // Nowhere to break, or no break that fits: one line at the smallest size, elided.
        None => NavCaption {
            lines: vec![whole],
            size: font.size,
        },
    }
}

/// A pane's title: `(20, 5, paneWidth - 20, 24)` (`FxSettingsDialog.cpp:168-172`).
#[must_use]
pub fn pane_title_rect(pane: Rect) -> Rect {
    Rect::from_min_size(
        pos2(pane.left() + X_MARGIN, pane.top() + Y_MARGIN),
        vec2(pane.width() - X_MARGIN, TITLE_HEIGHT),
    )
}

// =============================================================================================
// Tabs
// =============================================================================================

/// Which pane is showing. Audio is selected at construction (`FxSettingsDialog.cpp:93`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsTab {
    #[default]
    Audio,
    General,
    Help,
    /// CrossFX's fourth pane: the microphone's global settings and the calibration wizard.
    /// Appended rather than slotted in beside Audio, so the original's three keep their rows.
    Microphone,
    /// CrossFX's fifth: a preset of its own for each application (`docs/0.4.0-apps.md`).
    Applications,
    /// CrossFX's sixth: «Браузер» / "Browser", the speed modes' settings and the browser script
    /// (item 3.10, `speed-modes/design.md` §5.2). Shown to everyone, and hidden only at «Like the
    /// original FxSound LLC» = Everything; it holds the switch that hides the speed modes.
    Browser,
    /// CrossFX's seventh: «Оформление» / "Appearance", the global theme presets, visualizer
    /// styles and festive effects (item 3.10's appearance wave). At «Like the original FxSound
    /// LLC» = Interface and Interface and sound the pane is one line disabling the themes plus
    /// the less-motion switch, and it is hidden at Everything.
    Appearance,
    /// CrossFX's eighth: «Помощник (MCP)» / "Assistant (MCP)" (`mcp/design.md`, 1.2.0): the
    /// switch that lets an AI assistant's `crossfx --mcp` bridge control the output lane, the
    /// data warning and the ready-made assistant configuration snippet. Hidden at Everything.
    Assistant,
    /// CrossFX's ninth, and always the last: «Как в оригинальном FxSound LLC» / "Like the
    /// original FxSound LLC" (`docs/0.5.0-windows-parity.md`).
    Experimental,
}

impl SettingsTab {
    /// In nav order.
    pub const ALL: [Self; 9] = [
        Self::Audio,
        Self::General,
        Self::Help,
        Self::Microphone,
        Self::Applications,
        Self::Browser,
        Self::Appearance,
        Self::Assistant,
        Self::Experimental,
    ];

    /// The tab button's caption — also the component's name, which is what `TRANS` is given
    /// (`FxSettingsDialog.cpp:92-105`).
    #[must_use]
    pub const fn nav_label(self) -> &'static str {
        match self {
            Self::Audio => "Audio",
            Self::General => "General",
            Self::Help => "Help",
            Self::Microphone => "Microphone",
            Self::Applications => "Applications",
            Self::Browser => "Browser",
            Self::Appearance => "Appearance",
            Self::Assistant => "Assistant",
            Self::Experimental => "Experimental",
        }
    }

    /// The pane's own heading, which is **not** the same string as the tab's for General
    /// (`FxSettingsDialog.cpp:336`).
    #[must_use]
    pub const fn pane_title(self) -> &'static str {
        match self {
            Self::Audio => "Audio",
            Self::General => "General Preferences",
            Self::Help => "Help",
            Self::Microphone => "Microphone",
            Self::Applications => "Applications",
            Self::Browser => "Browser",
            Self::Appearance => "Appearance",
            Self::Assistant => "Assistant (MCP)",
            Self::Experimental => "Experimental",
        }
    }

    /// The icon in the tab button's rounded square.
    #[must_use]
    pub const fn icon(self) -> NavIcon {
        match self {
            Self::Audio => NavIcon::Speaker,
            Self::General => NavIcon::Settings,
            Self::Help => NavIcon::Question,
            Self::Microphone => NavIcon::Microphone,
            Self::Applications => NavIcon::Applications,
            Self::Browser => NavIcon::Browser,
            Self::Appearance => NavIcon::Appearance,
            Self::Assistant => NavIcon::Assistant,
            Self::Experimental => NavIcon::Experimental,
        }
    }

    #[must_use]
    const fn index(self) -> usize {
        match self {
            Self::Audio => 0,
            Self::General => 1,
            Self::Help => 2,
            Self::Microphone => 3,
            Self::Applications => 4,
            Self::Browser => 5,
            Self::Appearance => 6,
            Self::Assistant => 7,
            Self::Experimental => 8,
        }
    }

    /// Whether the original has this tab: Audio, General and Help.
    #[must_use]
    pub const fn windows_has(self) -> bool {
        matches!(self, Self::Audio | Self::General | Self::Help)
    }

    /// Whether `platform` has what the tab sets: every tab but Applications, whose per-application
    /// presets need PipeWire's routing ([`Platform::app_presets`]).
    #[must_use]
    pub const fn offered_on(self, platform: Platform) -> bool {
        match self {
            Self::Applications => platform.app_presets,
            Self::Audio
            | Self::General
            | Self::Help
            | Self::Microphone
            | Self::Browser
            | Self::Appearance
            | Self::Assistant
            | Self::Experimental => true,
        }
    }

    /// Whether the tab has a button with `settings` on `platform`: offered there, and for
    /// Microphone not hidden ([`Settings::microphone_hidden`]: at «Like the original FxSound LLC» =
    /// Everything, and where the microphone is not shown by default until Experimental's
    /// "Microphone processing" allows it), and for Browser not hidden by Everything
    /// ([`WindowsParity::speed_modes_hidden`]; its own switch, «Показывать режимы скорости», hides
    /// the speed modes everywhere but in this tab, which holds it).
    #[must_use]
    pub fn shown(self, platform: Platform, settings: &Settings) -> bool {
        self.offered_on(platform)
            && !(self == Self::Microphone && settings.microphone_hidden(platform))
            && !(self == Self::Browser && settings.windows_parity.speed_modes_hidden())
            && !(self == Self::Appearance && settings.windows_parity.offered_or_below().full())
            && !(self == Self::Assistant && settings.windows_parity.offered_or_below().full())
    }

    /// The row of the nav the tab's button takes on `platform` with `settings`: its place among
    /// the tabs shown there ([`SettingsTab::shown`]), so that a tab a platform lacks, or a hidden
    /// microphone's, leaves no gap.
    #[must_use]
    pub fn row(self, platform: Platform, settings: &Settings) -> usize {
        Self::ALL
            .into_iter()
            .take(self.index())
            .filter(|tab| tab.shown(platform, settings))
            .count()
    }

    /// The level of «Like the original FxSound LLC» at which this tab stops being what it is in
    /// CrossFX (`docs/0.5.0-windows-parity.md`, "Classification"). Exhaustive on purpose: a new tab
    /// does not compile until its level is decided.
    ///
    /// The original's three keep their place at every level — what changes inside them is
    /// classified with the things themselves. CrossFX's Microphone, Applications, Browser and
    /// Appearance panes are hidden at Everything. Experimental never is: it is the way back.
    #[must_use]
    pub const fn parity_class(self) -> ParityClass {
        match self {
            Self::Audio | Self::General | Self::Help | Self::Experimental => ParityClass::Never,
            Self::Microphone
            | Self::Applications
            | Self::Browser
            | Self::Appearance
            | Self::Assistant => ParityClass::Full,
        }
    }
}

// =============================================================================================
// The nine nav icons
// =============================================================================================

/// The side-nav artwork.
///
/// The original's three are the only images in the app that `FxTheme`'s table does not hold: the
/// dialog loads them straight from `BinaryData` (`FxSettingsDialog.cpp:92-105`), and they have no
/// per-theme variant - they are drawn in the same neutral grey in both palettes. The other six,
/// `microphone.svg`, `applications.svg`, `experimental.svg`, `browser.svg`,
/// `customization.svg` and `assistant.svg`, are CrossFX's own, drawn to match: a 24-point grid,
/// one `#7E7E7E` fill and 1.5-point strokes, like `speaker.svg`.
/// [`crate::AssetCache`] is keyed by [`FxImage`] and has nowhere to put them, so [`NavIcons`] is
/// the same rasterise-once-and-keep-the-texture cache with its own key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavIcon {
    /// `speaker.svg`.
    Speaker,
    /// `settings.svg`.
    Settings,
    /// `question.svg`.
    Question,
    /// `microphone.svg`.
    Microphone,
    /// `applications.svg`: a window with its title bar.
    Applications,
    /// `experimental.svg`: a flask.
    Experimental,
    /// `browser.svg`: a browser window with a play mark: the speed modes' tab.
    Browser,
    /// `customization.svg`: a painter's palette, for the appearance tab.
    Appearance,
    /// `assistant.svg`: a speech bubble with a spark, for the assistant (MCP) tab.
    Assistant,
}

const NAV_SVGS: [&[u8]; 9] = [
    include_bytes!("../../../../assets/images/speaker.svg"),
    include_bytes!("../../../../assets/images/settings.svg"),
    include_bytes!("../../../../assets/images/question.svg"),
    include_bytes!("../../../../assets/images/microphone.svg"),
    include_bytes!("../../../../assets/images/applications.svg"),
    include_bytes!("../../../../assets/images/experimental.svg"),
    include_bytes!("../../../../assets/images/browser.svg"),
    include_bytes!("../../../../assets/images/customization.svg"),
    include_bytes!("../../../../assets/images/assistant.svg"),
];

impl NavIcon {
    /// The raw SVG bytes.
    #[must_use]
    pub fn svg_bytes(self) -> &'static [u8] {
        NAV_SVGS[self as usize]
    }
}

/// Textures for the nine nav icons, one per physical size.
///
/// Held by the application next to its [`crate::AssetCache`]; `load_texture` must never run per
/// frame.
#[derive(Default)]
pub struct NavIcons {
    textures: HashMap<(NavIcon, u32, u32), TextureHandle>,
}

impl std::fmt::Debug for NavIcons {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NavIcons")
            .field("textures", &self.textures.len())
            .finish()
    }
}

impl NavIcons {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A texture for `icon` at `size_points`, rasterised at the context's current scale.
    pub fn texture(
        &mut self,
        ctx: &Context,
        icon: NavIcon,
        size_points: Vec2,
    ) -> Option<&TextureHandle> {
        let scale = ctx.pixels_per_point().max(0.1);
        let width_px = (size_points.x * scale).round().max(1.0) as u32;
        let height_px = (size_points.y * scale).round().max(1.0) as u32;
        let key = (icon, width_px, height_px);

        if let std::collections::hash_map::Entry::Vacant(slot) = self.textures.entry(key) {
            let image = rasterise(icon.svg_bytes(), width_px, height_px)?;
            let handle = ctx.load_texture(
                format!("{icon:?}-{width_px}x{height_px}"),
                image,
                TextureOptions::LINEAR,
            );
            slot.insert(handle);
        }
        self.textures.get(&key)
    }

    /// Drop every cached texture.
    pub fn clear(&mut self) {
        self.textures.clear();
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }
}

// =============================================================================================
// Hotkeys (`docs/spec/06-dialogs.md` §1.8, §9.5)
// =============================================================================================

use crossfx_core::hotkeys::ChordError;
pub use crossfx_core::hotkeys::HotkeyCommand;

/// What Settings ▸ General ▸ "Keyboard shortcuts" shows. Live state: the app layer fills it in
/// while the window is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyPane {
    /// Windows: a row per command, whose chord the user records in it.
    Editors {
        rows: [HotkeyRow; HotkeyCommand::COUNT],
        /// The row waiting for a chord.
        recording: Option<HotkeyCommand>,
    },
    /// Linux without the `GlobalShortcuts` portal, or before it has answered: the commands to bind
    /// in the compositor.
    Commands,
    /// Linux with the portal: the keys the desktop says it gave each command.
    Portal {
        triggers: [Option<String>; HotkeyCommand::COUNT],
        /// The desktop is being asked; the button waits.
        asking: bool,
        /// The desktop did not set the shortcuts up when last asked.
        failed: bool,
    },
}

/// One command's row on Windows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HotkeyRow {
    /// The chord, as the user's keyboard layout names it.
    pub chord: Option<String>,
    /// Why the chord does not work, why the last one pressed was not taken, or what it costs.
    pub problem: Option<HotkeyProblem>,
}

/// What a row says under itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyProblem {
    /// The chord the user pressed is not one a shortcut can have.
    Chord(ChordError),
    /// Another row has this chord.
    Used { chord: String, by: HotkeyCommand },
    /// Another program holds it.
    Taken(String),
    /// Windows did not register it, for another reason.
    Refused(String),
    /// It works, and takes these characters, which the keyboard layout types with AltGr.
    Types(String),
}

impl HotkeyProblem {
    /// The line, translated.
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            Self::Chord(ChordError::NeedsTwoModifiers) => {
                tr("Hold at least two of Ctrl, Alt, Shift and Win with a letter or a digit.")
            }
            Self::Chord(ChordError::NeedsModifier) => tr("Hold Ctrl, Alt or Win with this key."),
            Self::Chord(ChordError::UnusableKey) => tr("A shortcut cannot use this key."),
            Self::Chord(ChordError::Reserved) => tr("Windows keeps this shortcut for itself."),
            Self::Used { chord, by } => {
                let command = *by;
                i18n::tr_args("%s is already used: %s", &[chord, &tr(command.label())])
            }
            Self::Taken(chord) => i18n::tr_args("%s is taken by another program", &[chord]),
            Self::Refused(chord) => i18n::tr_args("Windows does not allow %s", &[chord]),
            Self::Types(signs) => i18n::tr_args("No longer typed with AltGr: %s", &[signs]),
        }
    }
}

impl HotkeyPane {
    /// What a window opened on `platform` shows before anything is known.
    #[must_use]
    pub fn on(platform: Platform) -> Self {
        if platform.compositor_shortcuts {
            Self::Commands
        } else {
            Self::Editors {
                rows: Default::default(),
                recording: None,
            }
        }
    }

    /// Whether `command`'s row has a line under it.
    fn has_problem(&self, command: HotkeyCommand) -> bool {
        matches!(self, Self::Editors { rows, .. } if rows[command as usize].problem.is_some())
    }

    /// The note between the heading and the rows.
    const fn note(&self) -> Option<(&'static str, f32)> {
        match self {
            Self::Editors { .. } => None,
            Self::Commands => Some((HOTKEY_NOTE, general::NOTE_HEIGHT)),
            Self::Portal { failed: true, .. } => {
                Some((PORTAL_FAILED_NOTE, general::PORTAL_NOTE_HEIGHT))
            }
            Self::Portal { .. } => Some((PORTAL_NOTE, general::PORTAL_NOTE_HEIGHT)),
        }
    }
}

/// A row with no chord.
pub const HOTKEY_NOT_SET: &str = "Not set";
/// A row that records.
pub const HOTKEY_PRESS: &str = "Press a shortcut";
/// At the end of the heading's row while a row records.
pub const HOTKEY_KEYS: &str = "Esc: cancel, Backspace: clear";
/// The button that asks the desktop's portal.
pub const HOTKEY_SET_UP: &str = "Set up shortcuts…";
/// What the note above the rows says where the desktop's portal owns the keys.
pub const PORTAL_NOTE: &str = "Your desktop assigns the keys: it asks you for them.";
/// The same, after the desktop refused or failed.
pub const PORTAL_FAILED_NOTE: &str = "The desktop did not set the shortcuts up.";

/// What the note above the command table says: no portal here, so the compositor's configuration.
pub const HOTKEY_NOTE: &str = "This desktop has no global shortcuts portal. Bind these commands in your compositor's configuration: each one reaches the running CrossFX.";
/// The shipped example the note points at.
pub const HOTKEY_EXAMPLE_FILE: &str = "packaging/hyprland.conf.example";
/// Heading of the hotkey block, which replaces the original's "Disable keyboard shortcuts".
pub const HOTKEY_TITLE: &str = "Keyboard shortcuts";

// =============================================================================================
// Languages (`docs/spec/06-dialogs.md` §1.8)
// =============================================================================================

/// One entry of the language list.
///
/// The original's `FxLanguage` cycled through its 30 codes with two arrows up to 1.2.16 and is a
/// drop-down since 1.2.17, as here since 1.1.3; CrossFX puts the desktop
/// session's language first — the entry a fresh install is on — and then the same languages,
/// minus Hungarian, which the original's binary never actually shipped a table for: English, then
/// the rest in the order of their own names ([`i18n::LANGUAGES`], 0.4.0 audit #28).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageChoice {
    /// Follow the desktop session (`Settings::language_follows_system`).
    System,
    /// One of [`i18n::LANGUAGES`], by code.
    Code(&'static str),
}

impl LanguageChoice {
    /// Every entry, in order.
    #[must_use]
    pub fn all() -> Vec<Self> {
        Self::all_at(WindowsParity::Off)
    }

    /// Every entry at a level of «Like the original FxSound LLC»: [`LanguageChoice::all`], or
    /// from Interface on the system entry and then the original's order ([`i18n::WINDOWS_ORDER`],
    /// [`WindowsLook::LanguageOrder`]) — the order only; every language keeps its own name.
    #[must_use]
    pub fn all_at(level: WindowsParity) -> Vec<Self> {
        let codes: Vec<&'static str> = if level.windows_look(WindowsLook::LanguageOrder) {
            i18n::WINDOWS_ORDER.to_vec()
        } else {
            i18n::LANGUAGES
                .iter()
                .map(|language| language.code)
                .collect()
        };
        std::iter::once(Self::System)
            .chain(codes.into_iter().map(Self::Code))
            .collect()
    }

    /// The entry the settings are on right now. An explicit code is read as
    /// [`i18n::canonical_code`] reads it (`uk` is Ukrainian's `ua`); one with no table falls back to
    /// the system entry, which is also what [`i18n::resolve`] does with it.
    #[must_use]
    pub fn current(settings: &Settings) -> Self {
        if settings.language_follows_system {
            return Self::System;
        }
        i18n::canonical_code(&settings.language).map_or(Self::System, Self::Code)
    }

    /// What the list shows: the native name, untranslated, as `getLanguageName` returns it
    /// (`FxController.cpp:2471-2594`) — and, for the system entry, which language that is.
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::System => format!(
                "{} · {}",
                tr("System language"),
                i18n::native_name(i18n::system_language())
            ),
            Self::Code(code) => i18n::native_name(code).to_owned(),
        }
    }

    /// What [`SettingsAction::SetLanguage`] carries for this entry: `None` follows the system.
    #[must_use]
    pub fn setting(self) -> Option<String> {
        match self {
            Self::System => None,
            Self::Code(code) => Some(code.to_owned()),
        }
    }
}

/// One row of a device priority list (`FxOutputPreference.cpp:104-181`): the Audio pane's of
/// outputs, or the Microphone pane's of microphones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePriority {
    /// `node.name` — stable across restarts, and what `device_configs` is keyed on. Also the id
    /// salt for the row's preset combo, because salting by row index would leave an open popup
    /// attached to the wrong device after a reorder (`docs/spec/06-dialogs.md` §9.2).
    pub id: String,
    /// `node.description`, what the row shows after its `"1. "` rank prefix.
    pub name: String,
    /// The preset the device remembers: an index into [`SettingsState::presets`] for an output,
    /// into [`SettingsState::input_presets`] for a microphone, or `None` for the
    /// `"Select preset"` placeholder — a device that remembers nothing, or a preset that is gone.
    pub preset: Option<usize>,
    /// `false` for a remembered device that is not currently usable: the name greys out
    /// (`FxOutputPreference.cpp:141`).
    pub connected: bool,
    /// `false` for a device that is not enumerated at all any more: the ✕ appears, and only then
    /// (`FxOutputPreference.cpp:130`).
    pub present: bool,
}

impl DevicePriority {
    /// `sprintf("%d. ", row + 1) + device_name` (`FxOutputPreference.cpp:140`).
    #[must_use]
    pub fn label(&self, index: usize) -> String {
        format!("{}. {}", index + 1, self.name)
    }
}

/// One application of Settings ▸ Applications (`docs/0.4.0-apps.md`, "Interface").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRow {
    /// Which application: the store's key for it, handed back in [`SettingsAction::SetAppPreset`]
    /// and [`SettingsAction::ForgetApp`]. Also the id salt of the row's combos, so that an open
    /// popup stays with its application when the list reorders under it.
    pub app: AppKey,
    /// What the row shows: [`AppKey::display`].
    pub name: String,
    /// Whether it plays or records now: drawn with a dot, full colour and first, where a
    /// remembered one is grey, as a device that is not connected is in the priority lists.
    pub running: bool,
    /// Whether its own preset is in force on Windows: the dot is filled for this application
    /// there (item 3.6, design S §6).
    pub in_force: bool,
    /// Whether the store also holds a rule this pane does not show — on Windows an input rule is
    /// kept but unused and has no combo; it still gives the ✕ something to forget.
    pub hidden_input_rule: bool,
    /// A combo per direction the application has used, outputs first — both when that is not
    /// known — each with the preset chosen for it.
    pub lanes: Vec<AppLane>,
}

/// One of an [`AppRow`]'s combos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppLane {
    pub direction: DeviceDirection,
    /// The preset the application runs through in this direction, or `None` for CrossFX's own.
    /// A name the direction's list does not carry — a preset removed behind CrossFX's back —
    /// is shown dimmed: the application follows CrossFX's preset until it is back.
    pub preset: Option<String>,
}

impl AppRow {
    /// Whether the ✕ has anything to forget: the row of an application that is not running, a
    /// preset of its own in a shown lane, or a hidden input rule on Windows. A running
    /// application that follows CrossFX's preset in every lane it has rules in is remembered
    /// again the moment it is forgotten, so its ✕ would do nothing, and it has none.
    #[must_use]
    pub fn can_forget(&self) -> bool {
        !self.running
            || self.hidden_input_rule
            || self.lanes.iter().any(|lane| lane.preset.is_some())
    }

    /// How many lines the row takes: one per combo, and one for a row with none.
    #[must_use]
    pub fn lines(&self) -> usize {
        self.lanes.len().max(1)
    }
}

/// Everything the Settings window draws.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsState {
    /// The persisted settings, read-only here: every change leaves as a [`SettingsAction`].
    pub settings: Settings,
    /// Which pane is showing.
    pub tab: SettingsTab,
    /// The output device priority list, in priority order. Output devices only: a microphone
    /// remembers its voice preset in the same settings, and has its row in
    /// [`SettingsState::microphones`].
    pub devices: Vec<DevicePriority>,
    /// The microphones' priority list, in priority order, for the Microphone pane. Each row's
    /// preset counts in [`SettingsState::input_presets`].
    pub microphones: Vec<DevicePriority>,
    /// The latest capture APO ("CrossFX microphone") status (plan 3.2): drives the Microphone
    /// pane's path line, read-only "Chosen by Windows" echo row, RAW hint and setup button.
    pub capture_microphone: Option<crossfx_core::apo::ApoMicrophoneSnapshot>,
    /// This copy can use the capture APO (Windows 11 x64 installed copy shipping it): the
    /// no-cable notice prefers it over VB-CABLE where it is true.
    pub capture_apo_supported: bool,
    /// The selected row of the Audio pane's list, which is what ▲/▼ and Shift+Up/Shift+Down act
    /// on.
    pub selected_device: Option<usize>,
    /// Every speakers' preset name, for the Audio pane's per-device preset combos and the
    /// Applications pane's output combos.
    pub presets: Vec<String>,
    /// Every voice preset name, for the Microphone pane's per-device preset combos and the
    /// Applications pane's input combos.
    pub input_presets: Vec<String>,
    /// Settings ▸ Applications: the applications playing or recording now, then the ones
    /// remembered, most recently seen first.
    pub apps: Vec<AppRow>,
    /// Whether the reset has anything to do: the button is enabled iff some preset, on either lane,
    /// has unsaved changes. The original also enables it with any user preset saved
    /// (`FxSettingsDialog.cpp:210-220`), because its reset deletes them; this one keeps them
    /// (0.4.0 audit #21).
    pub can_reset_presets: bool,
    /// The application version, shown as `"v" + version` and never translated
    /// (`FxSettingsDialog.cpp:542`). Pass `env!("CARGO_PKG_VERSION")`.
    pub version: String,
    /// Whether CrossFX starts with the session.
    ///
    /// Not part of [`Settings`], and deliberately so: the original reads it live out of
    /// `HKCU\…\CurrentVersion\Run` rather than from its own settings file
    /// (`FxController.cpp:2789-2812`), and CrossFX's equivalent is its own `CrossFX` Run value on
    /// Windows and, on Linux, the existence of
    /// `~/.config/autostart/io.github.blackixxce12.CrossFX.desktop` with `Hidden=false`
    /// (`docs/spec/06-dialogs.md` §9.6). The app layer reads them and fills this in.
    pub launch_on_startup: bool,
    /// Whether PipeWire's echo canceller is actually loaded, why not when the engine says, and
    /// whether the microphone lane is delivering — live state rather than settings, so the app
    /// layer refreshes them while the window is open. `settings.echo_cancel` is what the user
    /// asked for; these are what they got.
    pub echo_cancel_running: bool,
    pub echo_cancel_trouble: Option<EchoCancelTrouble>,
    /// Whether the PC's sound is actually being mixed into the microphone (Windows, 1.2), and
    /// why not while the setting is on.
    pub pc_sound_running: bool,
    pub pc_sound_trouble: Option<PcSoundTrouble>,
    pub input_processing: bool,
    /// Whether a microphone is selected. Calibration measures one, so without it the button is
    /// disabled rather than opening a wizard with nothing to listen to (0.4.0 design §8).
    pub has_microphone: bool,
    /// The last calibration was of another microphone than the lane's: its numbers are not shown,
    /// and [`SettingsState::settings`] keeps the record.
    pub calibrated_another_microphone: bool,
    /// The microphone is captured otherwise than when it was calibrated
    /// ([`crossfx_core::settings::CalibrationRecord::capture_changed`]).
    pub capture_changed: bool,
    /// The calibrated preset of the lane's microphone, shown in place of another one's numbers.
    pub own_calibrated_preset: Option<String>,
    /// Settings ▸ Experimental's "Smooth moves in WirePlumber". Not part of [`Settings`], for the
    /// reason [`SettingsState::launch_on_startup`] is not: it is two files in WirePlumber's own
    /// directories, and the app layer reads them and fills this in.
    pub wireplumber_hook: WirePlumberHook,
    /// Settings ▸ General ▸ "Interface font": the Gilroy CrossFX found, and what the last action
    /// there came to. Live state, as the hook's is: the app layer fills it in; the choice itself
    /// is `settings.interface_font`.
    pub font: FontPane,
    /// The platform the window is drawn for: this build's ([`crossfx_core::PLATFORM`]). What it
    /// lacks is not drawn — the Applications tab, echo cancellation, the WirePlumber hook, the
    /// Wayland note over the shortcuts — and the parity mode's tip names D-Bus only where there is
    /// one. A field rather than the constant, so that a test can draw either platform's window on
    /// either.
    pub platform: Platform,
    /// On Windows, no virtual cable of any maker's is installed: Settings ▸ Audio offers
    /// VB-Audio's page for VB-CABLE (["Get VB-CABLE…"](crate::state::GET_VB_CABLE)) under the
    /// device list. The app layer reads it and fills it in; never set on Linux, and not drawn
    /// there.
    pub cable_missing: bool,
    /// On Windows, what Settings ▸ Audio says of the real output's volume under the device list. The
    /// app layer fills it in, whatever there is to say.
    pub quiet_output: Option<QuietOutputRow>,
    /// Settings ▸ Audio ▸ "Calibrate…" (AGENTS.md 3.13): what is saved for the device the output
    /// lane plays on, for the button's tooltip; `None` while it plays on none, when the button is
    /// grey. The app layer fills it in.
    pub output_calibration: Option<String>,
    /// Settings ▸ Microphone ▸ "Echo reference": the playback devices the echo canceller can take
    /// its far end from, after "Automatic" — the real ones the engine lists, and a pick that is
    /// not listed now ([`Platform::echo_reference`]: Windows). The app layer fills it in.
    pub echo_references: Vec<EchoReferenceChoice>,
    /// Settings ▸ Browser: what is known of the browser script (`UiState::browser`), for the
    /// status lines, the warnings and the install button's label. The app layer fills it in.
    pub browser: BrowserSummary,
    /// The rate mode Settings ▸ Browser's controls edit, as picked there; `None` until a pick:
    /// the selected rate mode, else Slowed ([`SettingsState::picked_speed_mode`]).
    pub speed_pick: Option<SpeedMode>,
    /// The line under Settings ▸ Browser's buttons, translated: what the last of them came to
    /// when it is worth saying («Ссылка скопирована», or why no page could be opened).
    pub browser_message: Option<String>,
    /// When [`SettingsState::browser_message`] was set: it goes [`BROWSER_MESSAGE_LIFETIME`]
    /// later, or as soon as the connection it speaks of changes.
    pub browser_message_at: Option<std::time::Instant>,
    /// A link «Скопировать ссылку» made, for the window layer to put on the clipboard (it has
    /// the egui context; the app layer does not). Taken by the window as soon as it is set.
    pub browser_clipboard: Option<String>,
    /// Settings ▸ Assistant (MCP): the ready-made assistant configuration snippet for this
    /// executable (`{"mcpServers":{"crossfx":{"command":"…","args":["--mcp"]}}}`), built by the app
    /// from `std::env::current_exe()`.
    pub mcp_snippet: String,
    /// A snippet «Скопировать настройку» made, for the window layer to put on the clipboard;
    /// taken as soon as it is set.
    pub mcp_clipboard: Option<String>,
    /// When the last «Скопировать настройку» happened: "Configuration copied" stays up for
    /// [`MCP_COPIED_LIFETIME`].
    pub mcp_copied_at: Option<std::time::Instant>,
    /// Settings ▸ Experimental ▸ «Режим звука» (item 3.5; Windows, [`Platform::audio_modes`]):
    /// which entry runs, why the others cannot, what stops it. Live state: the app layer fills it
    /// in from the engine's resolution while the window is open; the choice itself is
    /// `settings.audio_mode`.
    pub modes: ModesPane,
    /// The entry whose Details dialog is open over the pane, if one is: set and cleared by
    /// [`SettingsAction::ShowModeDetails`] and [`SettingsAction::CloseModeDetails`], a state of the
    /// window alone.
    pub mode_details: Option<Entry>,
    /// The engine's audio input resolution (Windows, 1.2.1): independent of the output.
    pub audio_input: Option<crossfx_core::audio_mode::InputResolution>,
    /// Which sub-tab of the Experimental audio selector is showing (UI state only).
    pub experimental_audio_tab: AudioTab,
    /// The open Audio input child entry's Details dialog, if any.
    pub input_mode_details: Option<crossfx_core::audio_mode::InputEntry>,
    /// The options of CrossFX's effect on a device, while their dialog is up. The controller's.
    pub effect_setup: Option<super::effect_setup::EffectSetupView>,
    /// The dialog "Device effects" (Windows, [`Platform::device_effects`]): what it says. Live
    /// state, as [`SettingsState::modes`] is.
    pub device_effects: DeviceEffectsPane,
    /// That dialog is open over the window: set and cleared by
    /// [`SettingsAction::ShowDeviceEffects`] and [`SettingsAction::CloseDeviceEffects`], and set by
    /// the notice that leads to it.
    pub device_effects_open: bool,
    /// The dialog "Cable names" (Windows, [`super::cable_names`]): what it says, live, and whether
    /// it is open, as with "Device effects".
    pub cable_names: CableNamesPane,
    pub cable_names_open: bool,
    /// Settings ▸ General ▸ "Keyboard shortcuts".
    pub hotkeys: HotkeyPane,
    /// Settings ▸ Help: what the update check says.
    pub updates: UpdatesPane,
    /// Settings ▸ Help: what "Save diagnostics…" says.
    pub diagnostics: DiagnosticsPane,
}

/// What Settings ▸ Help says under "Check for updates once a day". The switch itself is
/// `settings.update_check`.
/// The two sub-tabs of Experimental's audio selector (1.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AudioTab {
    /// "Audio output": the sound mode selector.
    #[default]
    Output,
    /// "Audio input": the microphone input selector.
    Input,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdatesPane {
    /// A check runs: "Check now" waits for it.
    pub checking: bool,
    /// What the last one came to, translated.
    pub line: Option<String>,
    /// The line names a newer version, and opens its page.
    pub newer: bool,
}

/// What Settings ▸ Help says at "Save diagnostics…".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiagnosticsPane {
    /// The file is being chosen or written.
    pub busy: bool,
    /// What came of it, translated.
    pub line: Option<String>,
}

/// A playback device "Echo reference" offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EchoReferenceChoice {
    /// The endpoint's ID: what `Settings::echo_reference` saves and the engine is told.
    pub id: String,
    /// Its name, as the device lists show it.
    pub label: String,
}

/// What Settings ▸ General says about Gilroy under "Interface font".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontPane {
    /// The Gilroy CrossFX found: in its own data folder, where "Add Gilroy files…" copies the
    /// user's files, or installed on the system.
    pub gilroy: GilroyFound,
    /// Whether the Gilroy found lacks letters the language in force needs, which leaves the
    /// window in Manrope (`typeface::GilroyFaces::sets`).
    pub lacks_letters: bool,
    /// What the last "Add Gilroy files…" or "Buy Gilroy" came to, when it was not what was
    /// asked; `None` once it was.
    pub message: Option<FontMessage>,
}

/// How much of Gilroy CrossFX found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GilroyFound {
    /// No Gilroy face at all.
    #[default]
    None,
    /// Some of its faces, not all three the window is set in: Regular, SemiBold or Medium, Bold.
    Incomplete,
    /// All three.
    Whole,
}

/// What an action under "Interface font" came to, when it was not what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontMessage {
    /// Of the files the user picked, these are not Gilroy faces the window uses, by file name.
    LeftOut(Vec<String>),
    /// The Gilroy files could not be copied into CrossFX's folder.
    NotCopied,
    /// The file picker could not be opened.
    NoPicker,
    /// The store's page could not be opened.
    NoBrowser,
}

/// The designer's own store for Gilroy, which "Buy Gilroy" opens: Radomir Tinkov's family on
/// MyFonts. CrossFX neither sells nor downloads it.
pub const GILROY_STORE: &str = "https://www.myfonts.com/collections/gilroy-font-radomir-tinkov";

/// "Smooth moves in WirePlumber" (roadmap 0.5.0 §7, D5): CrossFX's hook in the user's WirePlumber,
/// which fades the streams WirePlumber moves itself — a device picked in the desktop's sound
/// settings among them — as CrossFX fades the ones it moves (`crossfx_audio::wireplumber_hook`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WirePlumberHook {
    /// Whether it can be offered: WirePlumber 0.5 or later is installed. Unticked and greyed out
    /// otherwise, with the line saying why.
    pub available: bool,
    /// Whether it is ticked: the hook's files are where WirePlumber reads them.
    pub on: bool,
    /// Whether the WirePlumber that runs has read them as they are.
    pub restart: WirePlumberRestart,
}

/// Whether the WirePlumber that runs has what the tick box says: it reads the hook's files only
/// when it starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WirePlumberRestart {
    /// It has, or no WirePlumber runs to say otherwise.
    #[default]
    NotNeeded,
    /// It started before the box was last ticked or unticked: "Restart WirePlumber" is offered.
    Due,
    /// A restart was asked for and WirePlumber is still the one from before — it was not started
    /// by systemd, or systemd could not restart it. The next login brings the change.
    Failed,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self::new(Settings::default())
    }
}

impl SettingsState {
    /// Whether the audio input choice names or uses the capture APO (1.2.1, independent of the
    /// output mode).
    #[must_use]
    pub fn capture_apo_mode(&self) -> bool {
        self.settings.audio_input_mode.chosen() == crossfx_core::AudioInputMode::Apo
            || self
                .audio_input
                .as_ref()
                .is_some_and(crossfx_core::audio_mode::InputResolution::wants_the_apo)
    }

    /// Whether the host facts in the input resolution allow the capture APO at all (Windows 11
    /// x64, installed copy, Smart App Control not enforcing, build ships it).
    #[must_use]
    pub fn capture_system_supported(&self) -> bool {
        if !crossfx_core::apo::MIC_APO.shipped() {
            return false;
        }
        if let Some(input) = &self.audio_input {
            return crossfx_core::audio_mode::input_capture_system_supported(&input.facts);
        }
        self.modes.resolution.as_ref().is_some_and(|resolution| {
            let apo = resolution.facts.apo;
            apo.shipped && apo.windows_11 && !apo.arm64 && apo.installed && !apo.smart_app_control
        })
    }

    /// Whether Settings > Audio offers VB-CABLE under the devices: on Windows, with no virtual
    /// cable installed, while the output could use one ([`ModesPane::output_wants_cable`]). The
    /// microphone's own offer is the Microphone tab's.
    #[must_use]
    pub fn output_offers_cable(&self) -> bool {
        self.platform == Platform::WINDOWS
            && self.cable_missing
            && self.modes.output_wants_cable(&self.settings.audio_mode)
    }

    /// Whether a microphone may be picked without a virtual cable: the host supports the capture
    /// APO, the input can use or set up the capture APO, and the engine has reported the capture
    /// snapshot.
    #[must_use]
    pub fn capture_can_pick_microphone(&self) -> bool {
        self.capture_microphone.is_some()
            && self.capture_apo_mode()
            && self.capture_system_supported()
    }

    /// Whether the Microphone pane draws the capture APO layout (the path line, the read-only
    /// echo reference and the setup button).
    #[must_use]
    pub fn capture_pane_active(&self) -> bool {
        self.capture_microphone.as_ref().is_some_and(|snapshot| {
            self.capture_system_supported()
                && self.capture_apo_mode()
                && matches!(snapshot.path.as_str(), "apo" | "none")
        })
    }

    /// The capture APO path line, translated, when the pane is in its capture layout. Path
    /// `none` shows the honest reason (setup states with their button, vendor effects, format,
    /// memory, or "needs a virtual cable") — never "other effects are on" for every reason.
    #[must_use]
    pub fn capture_path_line(&self) -> Option<String> {
        let snapshot = self.capture_microphone.as_ref()?;
        if snapshot.path == "apo" {
            Some(
                if crossfx_core::apo::MIC_APO == crossfx_core::apo::MicApo::CommunicationsOnly {
                    tr(MIC_CAPTURE_PATH_COMMS)
                } else {
                    tr(MIC_CAPTURE_PATH)
                },
            )
        } else if snapshot.path == "none" && self.capture_pane_active() {
            if let Some(verdict) = self.microphone_obstacle() {
                return Some(verdict.text);
            }
            let text = match snapshot.state.as_str() {
                "not_set_up" => tr("Not set up yet"),
                "not_registered" => tr(MIC_CAPTURE_NOT_REGISTERED),
                "restart_pending" => tr("Starts after Windows restarts"),
                "not_loaded" => tr("Windows did not load CrossFX's effect"),
                "needs_cable" | "lane_mode" => tr(MIC_CAPTURE_NOT_PROCESSED),
                "input_off" => tr("Microphone processing is off"),
                "no_microphone" => tr("No microphone is selected."),
                "no_cable" => tr("No virtual cable installed"),
                "needs_second_cable" => tr("Needs a second cable"),
                "cable_in_use" => tr("The virtual cable is in use by another program"),
                "pc_sound_in_mic" => {
                    tr("PC's sound with the microphone is on; it needs a virtual cable")
                }
                "vendor_effects" => tr(MIC_CAPTURE_VENDOR_EFFECTS),
                "enhancements_off" => tr(MIC_CAPTURE_ENHANCEMENTS_OFF),
                "effect_pack" => tr("An effect pack of Windows is in use"),
                "ineligible" | "malformed_fx" => crate::modes::input_reason_of(
                    crossfx_core::audio_mode::InputReason::Ineligible,
                    self.modes.microphone.as_deref(),
                ),
                "device_format" | "unsupported_format" => tr(MIC_CAPTURE_FORMAT),
                "out_of_memory" => tr(MIC_CAPTURE_OUT_OF_MEMORY),
                "windows_10" => tr("Windows 11 only"),
                "arm64" => tr("Not available on ARM64 in this version"),
                "smart_app_control" => tr("Blocked by Windows security"),
                "other_session" => tr("In use by CrossFX in another user's session"),
                "mic_apo_none" => tr("Not in this version"),
                "not_installed" => tr("Only with CrossFX's setup or .msi"),
                _ => tr(MIC_CAPTURE_NOT_PROCESSED),
            };
            Some(text)
        } else {
            None
        }
    }

    /// The word on the selected microphone while something stands in the APO's way on it.
    fn microphone_obstacle(&self) -> Option<crate::modes::MicrophoneVerdict> {
        self.modes
            .microphone_verdict()
            .filter(|verdict| verdict.why.is_some())
    }

    /// Whether the Microphone pane names the other microphones, in the row of the set-up button:
    /// the APO is due, and cannot be used on the selected one.
    fn offers_other_microphones(&self) -> bool {
        self.capture_pane_active()
            && self
                .capture_microphone
                .as_ref()
                .is_some_and(|snapshot| snapshot.path == "none")
            && self
                .modes
                .microphone_verdict()
                .is_some_and(|verdict| verdict.unfit)
    }

    /// Path E's action when the capture APO is due on the microphone but not set up, registration
    /// incomplete, not loaded or waiting for a restart: one confirmation and UAC, like entry 1.
    /// None on a microphone the APO cannot be used on, where the row names others.
    #[must_use]
    pub fn capture_setup_action(&self) -> Option<SettingsAction> {
        if self.offers_other_microphones() {
            return None;
        }
        if self.capture_setup_by_options() {
            return Some(SettingsAction::OpenEffectSetup(Side::Microphone));
        }
        Some(match self.capture_setup_primary()? {
            ApoPrimary::SetUp => SettingsAction::InputApoSetUp,
            ApoPrimary::Restore | ApoPrimary::StartNow => SettingsAction::InputApoRepair,
        })
    }

    /// Whether the set-up goes through the effect's options: Windows or the microphone's maker
    /// stands in its way and the user has to agree to a change, or the microphone is known from
    /// another port.
    fn capture_setup_by_options(&self) -> bool {
        self.capture_pane_active()
            && self.capture_microphone.as_ref().is_some_and(|snapshot| {
                snapshot.path == "none"
                    && match snapshot.state.as_str() {
                        "vendor_effects" | "enhancements_off" => true,
                        "not_set_up" => self.modes.former_port,
                        _ => false,
                    }
            })
    }

    /// Which of the selector's primary actions the capture APO's button is, for the state it is
    /// in: the two are out of use at the same times ([`ModesPane::primary_disabled`]).
    #[must_use]
    pub fn capture_setup_primary(&self) -> Option<ApoPrimary> {
        let snapshot = self.capture_microphone.as_ref()?;
        if snapshot.path != "none" || !self.capture_pane_active() {
            return None;
        }
        match snapshot.state.as_str() {
            "not_set_up" | "vendor_effects" | "enhancements_off" => Some(ApoPrimary::SetUp),
            "not_registered" | "not_loaded" => Some(ApoPrimary::Restore),
            "restart_pending" => Some(ApoPrimary::StartNow),
            _ => None,
        }
    }

    /// The label of the capture APO's setup/repair/start-now button, matching the state.
    #[must_use]
    pub fn capture_setup_label(&self) -> Option<String> {
        let snapshot = self.capture_microphone.as_ref()?;
        if snapshot.path != "none" || !self.capture_pane_active() {
            return None;
        }
        match snapshot.state.as_str() {
            "not_set_up" if self.modes.former_port => Some(tr(PORT_TICK)),
            "not_set_up" | "vendor_effects" | "enhancements_off" => Some(tr(APO_SET_UP)),
            "not_registered" | "not_loaded" => Some(tr(APO_RESTORE)),
            "restart_pending" => Some(tr(APO_START_NOW)),
            _ => None,
        }
    }

    /// The read-only echo reference value in the capture APO path: "Chosen by Windows: %s".
    #[must_use]
    pub fn capture_echo_value(&self) -> Option<String> {
        let snapshot = self
            .capture_microphone
            .as_ref()
            .filter(|snapshot| snapshot.path == "apo")?;
        let reference = snapshot
            .reference
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| tr(AUTOMATIC));
        Some(tr_args(MIC_CAPTURE_ECHO_READONLY, &[&reference]))
    }

    /// The read-only echo row's hover text by `REF_ROLE` (`unknown`/`console` -> console).
    #[must_use]
    pub fn capture_echo_hover(&self) -> String {
        if crossfx_core::apo::REF_ROLE.names_communications() {
            tr(MIC_CAPTURE_ECHO_HOVER_COMMS)
        } else {
            tr(MIC_CAPTURE_ECHO_HOVER_CONSOLE)
        }
    }

    /// The RAW hint only where the microphone supports RAW and the effect is not given RAW streams
    /// too, its browser variant chosen by `BROWSER_RAW` (the Voice Clarity note lives in the
    /// selector's Details).
    #[must_use]
    pub fn capture_raw_hint(&self) -> Option<String> {
        let snapshot = self
            .capture_microphone
            .as_ref()
            .filter(|snapshot| snapshot.path == "apo")?;
        (snapshot.raw_supported == Some(true) && !snapshot.raw_processed).then(|| {
            if crossfx_core::apo::BROWSER_RAW.names_browsers() {
                tr(MIC_CAPTURE_RAW_HINT)
            } else {
                tr(MIC_CAPTURE_RAW_HINT_NO_BROWSER)
            }
        })
    }

    /// The hover of the path line: what there is to say of the live meters, and the RAW hint.
    #[must_use]
    pub fn capture_path_hover(&self) -> Option<String> {
        use crossfx_core::apo::CaptureMetersState as Meters;
        let meters = self
            .capture_microphone
            .as_ref()
            .filter(|snapshot| snapshot.path == "apo")
            .and_then(|snapshot| match snapshot.meters {
                // "This page" would be the Settings: closing them closes no microphone.
                Meters::Listening => Some(tr(MIC_METERS_LISTENING_MAIN_WINDOW)),
                meters => capture_meters_note(meters),
            });
        // The line may be too long for its place: here it is whole.
        let obstacle = self
            .microphone_obstacle()
            .filter(|_| meters.is_none())
            .map(|verdict| verdict.line());
        let lines: Vec<String> = meters
            .into_iter()
            .chain(obstacle)
            .chain(self.capture_raw_hint())
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// Whether the output runs through the APO.
    fn output_runs_the_apo(&self) -> bool {
        self.modes
            .resolution
            .as_ref()
            .is_some_and(|resolution| resolution.effective == Some(Entry::Apo))
    }

    /// Why no microphone can be calibrated now; `None` when one can.
    #[must_use]
    pub fn calibrate_microphone_inert(&self) -> Option<String> {
        let needs_cable =
            self.cable_missing && self.platform == Platform::WINDOWS && !self.capture_apo_supported;
        if needs_cable {
            // An unfit microphone has a way out besides the cable: another one.
            let obstacle = self
                .microphone_obstacle()
                .filter(|_| self.capture_pane_active());
            Some(obstacle.map_or_else(
                || self.microphone_needs_cable_hint(),
                |verdict| verdict.line(),
            ))
        } else {
            (!self.has_microphone).then(|| tr("No microphone is selected."))
        }
    }

    /// The no-cable hover/notice text, preferring the capture APO wording where supported.
    #[must_use]
    pub fn microphone_needs_cable_hint(&self) -> String {
        microphone_needs_cable_notice(self.capture_apo_supported)
    }

    #[must_use]
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            tab: SettingsTab::default(),
            devices: Vec::new(),
            microphones: Vec::new(),
            capture_microphone: None,
            capture_apo_supported: false,
            selected_device: None,
            presets: Vec::new(),
            input_presets: Vec::new(),
            apps: Vec::new(),
            can_reset_presets: false,
            version: String::new(),
            launch_on_startup: false,
            echo_cancel_running: false,
            echo_cancel_trouble: None,
            pc_sound_running: false,
            pc_sound_trouble: None,
            input_processing: false,
            has_microphone: false,
            calibrated_another_microphone: false,
            capture_changed: false,
            own_calibrated_preset: None,
            wireplumber_hook: WirePlumberHook::default(),
            font: FontPane::default(),
            platform: crossfx_core::PLATFORM,
            cable_missing: false,
            quiet_output: None,
            output_calibration: None,
            echo_references: Vec::new(),
            browser: BrowserSummary::default(),
            speed_pick: None,
            browser_message: None,
            browser_message_at: None,
            browser_clipboard: None,
            mcp_snippet: String::new(),
            mcp_clipboard: None,
            mcp_copied_at: None,
            modes: ModesPane::default(),
            mode_details: None,
            audio_input: None,
            experimental_audio_tab: AudioTab::Output,
            input_mode_details: None,
            effect_setup: None,
            device_effects: DeviceEffectsPane::default(),
            device_effects_open: false,
            cable_names: CableNamesPane::default(),
            cable_names_open: false,
            hotkeys: HotkeyPane::on(crossfx_core::PLATFORM),
            updates: UpdatesPane::default(),
            diagnostics: DiagnosticsPane::default(),
        }
    }

    /// Set the line under Settings ▸ Browser's buttons (`None`: no line), its clock started at
    /// `now`.
    pub fn set_browser_message(&mut self, message: Option<String>, now: std::time::Instant) {
        self.browser_message_at = message.is_some().then_some(now);
        self.browser_message = message;
    }

    /// Note that the assistant configuration was just copied, starting the two-second
    /// "Configuration copied" line's clock.
    pub fn set_mcp_copied(&mut self, now: std::time::Instant) {
        self.mcp_copied_at = Some(now);
    }

    /// How long "Configuration copied" has left at `now`, while it is up.
    #[must_use]
    pub fn mcp_copied_remaining(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        let at = self.mcp_copied_at?;
        Some(MCP_COPIED_LIFETIME.saturating_sub(now.saturating_duration_since(at)))
    }

    /// Take "Configuration copied" down once its [`MCP_COPIED_LIFETIME`] is over at `now`.
    pub fn refresh_mcp_copied(&mut self, now: std::time::Instant) {
        if self.mcp_copied_remaining(now) == Some(std::time::Duration::ZERO) {
            self.mcp_copied_at = None;
        }
    }

    /// Take the line under Settings ▸ Browser's buttons down once it has been up for
    /// [`BROWSER_MESSAGE_LIFETIME`] at `now`, or once `live` — what is known of the browser script
    /// now — differs in the connection the line spoke of: whether the server listens, whether all
    /// its ports are busy, whether a script polls. Then take `live` in.
    pub fn refresh_browser(&mut self, live: &BrowserSummary, now: std::time::Instant) {
        let connection = |b: &BrowserSummary| (b.listening, b.ports_busy, b.frames > 0);
        if connection(&self.browser) != connection(live) {
            self.set_browser_message(None, now);
        }
        if self.browser != *live {
            self.browser.clone_from(live);
        }
        if self.browser_message_remaining(now) == Some(std::time::Duration::ZERO) {
            self.set_browser_message(None, now);
        }
    }

    /// How long the line under Settings ▸ Browser's buttons has left at `now`, while it is up:
    /// what the window wakes for.
    #[must_use]
    pub fn browser_message_remaining(
        &self,
        now: std::time::Instant,
    ) -> Option<std::time::Duration> {
        let at = self.browser_message_at?;
        Some(BROWSER_MESSAGE_LIFETIME.saturating_sub(now.saturating_duration_since(at)))
    }

    /// The echo reference combo's items — "Automatic", then each device's name — and the one
    /// selected: "Automatic" without a pick, the pick's row when it is listed, none when it is not
    /// (the closed box then shows the saved ID).
    #[must_use]
    pub fn echo_reference_items(&self) -> (Vec<String>, Option<usize>) {
        let items = std::iter::once(tr(AUTOMATIC))
            .chain(self.echo_references.iter().map(|c| c.label.clone()))
            .collect();
        let selected = match self.settings.echo_reference.as_deref() {
            None => Some(0),
            Some(pick) => self
                .echo_references
                .iter()
                .position(|c| c.id == pick)
                .map(|at| at + 1),
        };
        (items, selected)
    }

    /// The rate mode Settings ▸ Browser's controls edit (design §5.2): the one picked there, else
    /// the selected mode when it is a rate mode, else Slowed.
    #[must_use]
    pub fn picked_speed_mode(&self) -> SpeedMode {
        match self.speed_pick {
            Some(mode) if mode.is_rate_mode() => mode,
            _ if self.settings.speed_mode.is_rate_mode() => self.settings.speed_mode,
            _ => SpeedMode::Slowed,
        }
    }

    /// `"v1.1.25"` (`FxSettingsDialog.cpp:542`).
    #[must_use]
    pub fn version_text(&self) -> String {
        format!("v{}", self.version)
    }

    /// The line under "Your PC's sound along with the microphone", or `None` when there is
    /// nothing to say: off, mixing, or the microphone not running yet. A blocked isolation or a
    /// capture Windows refused says why, translated.
    #[must_use]
    pub fn pc_sound_status(&self) -> Option<String> {
        if !self.settings.pc_sound_in_mic || self.pc_sound_running {
            return None;
        }
        self.pc_sound_trouble.and_then(PcSoundTrouble::reason)
    }

    /// The tooltip of "Your PC's sound along with the microphone": what it does, and, while the
    /// microphone goes through the APO, that it cannot be had there.
    #[must_use]
    pub fn pc_sound_hint(&self) -> String {
        let hint = tr(PC_SOUND_MIC_HINT);
        if self.capture_pane_active() {
            format!("{hint}\n\n{}", tr(PC_SOUND_IN_APO_MODE))
        } else {
            hint
        }
    }

    /// The line under "Echo cancellation", or `None` when there is nothing to say. It says
    /// `unavailable` only for a fault: the engine gave a reason, which follows the word, short and
    /// translated — or the microphone lane is delivering and the canceller still is not there.
    /// Ticked with no microphone, or with one that is not delivering yet, the canceller is simply
    /// not needed yet, and nothing is wrong (the same honesty rule the readout strip keeps, 0.4.0
    /// design §7).
    #[must_use]
    pub fn echo_cancel_status(&self) -> Option<String> {
        if !self.settings.echo_cancel || self.echo_cancel_running {
            return None;
        }
        match self.echo_cancel_trouble {
            Some(trouble) => Some(match trouble.reason() {
                Some(reason) => format!("{} · {reason}", tr("unavailable")),
                None => tr("unavailable"),
            }),
            None => self.input_processing.then(|| tr("unavailable")),
        }
    }

    /// The last calibration, if it says something about the lane's microphone.
    fn shown_calibration(&self) -> Option<&crossfx_core::settings::CalibrationRecord> {
        self.settings
            .calibration
            .as_ref()
            .filter(|_| !self.calibrated_another_microphone)
    }

    /// The name of the lane's microphone's own preset, when the last calibration was another's.
    fn earlier_calibration(&self) -> Option<&str> {
        self.own_calibrated_preset
            .as_deref()
            .filter(|_| self.calibrated_another_microphone)
    }

    /// The last calibration, as the pane prints it: `Floor −48 dB · Speech −19 dB · 2026-09-23`, or
    /// the name of the preset an earlier one made for this microphone, or that it no longer fits.
    #[must_use]
    pub fn calibration_text(&self) -> String {
        match self.shown_calibration() {
            Some(_) if self.capture_changed => tr(CALIBRATE_AGAIN),
            Some(record) => format!(
                "{} {} · {} {} · {}",
                tr("Floor"),
                super::whole_db(record.noise_floor_db),
                tr("Speech"),
                super::whole_db(record.speech_rms_db),
                super::iso_date(record.unix_time),
            ),
            None => self
                .earlier_calibration()
                .map_or_else(|| tr(NOT_CALIBRATED), str::to_owned),
        }
    }

    /// The row above `index`, if it can move up.
    #[must_use]
    pub fn can_move_up(&self, index: usize) -> bool {
        index > 0 && index < self.devices.len()
    }

    /// Whether `index` can move down.
    #[must_use]
    pub fn can_move_down(&self, index: usize) -> bool {
        index + 1 < self.devices.len()
    }
}

/// Something the user did in the Settings window.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsAction {
    /// A tab button was pressed. Plain radio behaviour (`FxSettingsDialog.cpp:131-163`).
    SelectTab(SettingsTab),

    // ---- audio pane ---------------------------------------------------------------------------
    /// A device row was clicked; it becomes the one ▲/▼ and Shift+Up/Down act on.
    SelectDeviceRow(usize),
    /// Swap this row with the one above and persist (`FxOutputPreference.cpp:238-248`).
    MoveDeviceUp(usize),
    /// Swap with the one below (`:250-260`).
    MoveDeviceDown(usize),
    /// Forget a device that is no longer present (`:262-272`).
    RemoveDevice(usize),
    /// Bind a preset to a device, by the name the combo showed: row `device` of the Audio pane's
    /// list and a speakers' preset for [`DeviceDirection::Output`], of the Microphone pane's and
    /// a voice preset for [`DeviceDirection::Input`]. If the row is the device its lane is on now,
    /// the app also applies the preset live (`FxOutputPreference.cpp:63-75`).
    ///
    /// A name rather than an index into [`SettingsState::presets`], so that a store that changed
    /// under the open pane — a save or delete from the command line — cannot bind another preset.
    SetDevicePreset {
        direction: DeviceDirection,
        device: usize,
        preset: String,
    },
    /// `prioritize_new_output` — a newly seen device goes to the top of the list rather than the
    /// bottom (`DeviceConfig.cpp:57`, `:78-85`).
    SetPrioritizeNewOutput(bool),
    /// `follow_system_default` — the priority lists stop choosing the device and the system's
    /// default does (U4, the original's issue #629). A CrossFX addition.
    SetFollowSystemDefault(bool),
    /// The user asked to restore the factory presets.
    ///
    /// **Destructive** in the original, which deletes every user preset file with no
    /// confirmation whatsoever (`FxController.cpp:1353-1366`). Here it discards the unsaved
    /// changes of every preset and deletes nothing, and the window asks first
    /// (`docs/spec/06-dialogs.md` Open question 4, 0.4.0 audit #21).
    ResetPresets,

    // ---- general pane -------------------------------------------------------------------------
    /// A new UI language: a code from [`i18n::LANGUAGES`], or `None` to follow the desktop
    /// session (see [`LanguageChoice`]).
    SetLanguage(Option<String>),
    /// Write or remove CrossFX's start-up entry (§9.6): the autostart file
    /// `~/.config/autostart/io.github.blackixxce12.CrossFX.desktop` on Linux, the `CrossFX` Run
    /// value on Windows.
    SetLaunchOnStartup(bool),
    /// `hide_help_tooltips` — suppresses every control tooltip in the main window.
    SetHideHelpTips(bool),
    /// `hide_notifications` — suppresses the desktop notifications.
    SetHideNotifications(bool),
    /// Show the shipped `packaging/hyprland.conf.example`. The app knows where its own data files
    /// were installed; this crate must not guess.
    ShowHotkeyExample,
    /// Record the next chord pressed for this command; on the row that records already, stop.
    RecordHotkey(HotkeyCommand),
    /// "Set up shortcuts…": ask the desktop's portal.
    SetUpHotkeys,
    /// Something under "Interface font": the face chosen, or one of Gilroy's two buttons.
    Font(FontAction),
    /// Settings ▸ Audio's "Get VB-CABLE…": open VB-Audio's page ([`crate::state::VB_CABLE_PAGE`]).
    GetVbCable,
    /// Choose the microphone of this device id, as the main window's list does.
    PickMicrophone(String),

    // ---- help pane ----------------------------------------------------------------------------
    /// Open a URL in the user's browser.
    OpenUrl(String),
    /// Show the bundled changelog — what the original's "Changelog" link opened on the web
    /// (`FxSettingsDialog.cpp:474-475`); CrossFX carries it in the package instead.
    ShowChangelog,
    /// Show the folder that holds the third-party notices CrossFX is installed with: the licences
    /// of the crates it is built from, of its fonts, and of the FxSound driver where the installer
    /// carried it (the driver design §4.1, §12.4). The app knows where its own files were
    /// installed; this crate must not guess.
    ShowThirdPartyNotices,
    /// "Check for updates once a day" ticked or unticked.
    SetUpdateCheck(bool),
    /// "Check now": ask GitHub for the newest version, whatever the switch says.
    CheckForUpdates,
    /// The line that names a newer version was clicked: open its page.
    OpenNewRelease,
    /// "Save diagnostics…": choose a file, and write the report into it.
    SaveDiagnostics,

    // ---- microphone pane ----------------------------------------------------------------------
    /// The noise-suppression level over every voice preset, or `Preset` to follow each preset.
    SetNoiseSuppression(NoiseSuppressionOverride),
    /// The denoiser's channel mode over every voice preset, or `Preset` to follow each preset.
    SetDenoiseChannels(DenoiseChannelsOverride),
    /// Where the de-esser puts its band.
    SetDeEsserMode(DeEsserMode),
    /// Late-reverberation suppression on the microphone.
    SetDereverb(DereverbLevel),
    /// The echo canceller in front of the microphone (PipeWire's on Linux, the lane's own on
    /// Windows). The app layer also tells the audio thread, which answers with whether it
    /// actually runs.
    SetEchoCancel(bool),
    /// «Звук компьютера вместе с микрофоном» / "Your PC's sound along with the microphone":
    /// `Settings::pc_sound_in_mic` (Windows, 1.2).
    SetPcSoundInMic(bool),
    /// «Источник эха» / "Echo reference": the playback device the echo canceller takes its far
    /// end from, by its ID, or `None` for "Automatic" ([`Platform::echo_reference`]: Windows).
    SetEchoReference(Option<String>),
    /// What the user hears the PC on, beside "Echo cancellation" (Windows).
    SetEchoListening(EchoListening),
    /// Open the calibration wizard. Only emitted while a microphone is selected.
    OpenCalibration,
    /// Settings ▸ Audio ▸ "Calibrate…": open the calibration of speakers and headphones for the
    /// device the output lane plays on (AGENTS.md 3.13). Only emitted while it plays on one.
    OpenOutputCalibration,
    /// Swap this row of the Input Device Preference with the one above.
    MoveMicrophoneUp(usize),
    /// Swap it with the one below.
    MoveMicrophoneDown(usize),
    /// Forget a microphone that is no longer present.
    RemoveMicrophone(usize),

    // ---- applications pane --------------------------------------------------------------------
    /// Run the application's `direction` through `preset`, or through CrossFX's own with `None`
    /// (`docs/0.4.0-apps.md`). By name, for the reason [`SettingsAction::SetDevicePreset`] is.
    SetAppPreset {
        app: AppKey,
        direction: DeviceDirection,
        preset: Option<String>,
    },
    /// Forget an application: its presets, and its row unless it is running (the ✕).
    ForgetApp(AppKey),

    // ---- appearance pane ----------------------------------------------------------------------
    /// A theme card: the global theme preset (`ThemePreset::Default` is the dark/light pair).
    SetThemePreset(ThemePreset),
    /// The dark/light base mode while the default preset is selected.
    SetThemeMode(ThemeMode),
    /// A visualizer card: the animation style of the Pro spectrum strip.
    SetVisualizerStyle(VisualizerStyle),
    /// The slider under the visualizer cards: the intensity, in percent of the original's.
    SetVisualizerIntensity(u32),
    /// The snowfall overlay switch.
    SetSnowAnimation(bool),
    /// The festive garland overlay switch.
    SetGarlandAnimation(bool),
    /// The rainbow wordmark switch.
    SetRainbowWordmark(bool),
    /// "Animate without sound too".
    SetAnimateWithoutSound(bool),

    // ---- experimental pane --------------------------------------------------------------------
    /// «Как в оригинальном FxSound LLC» / "Like the original FxSound LLC" moved to this level: a
    /// click on a position or its label, an arrow key, a wheel notch, a right-click (back to Off),
    /// or a drag let go — never the positions a drag passes on its way.
    SetWindowsParity(WindowsParity),
    /// «Обработка микрофона» / "Microphone processing" ticked or unticked, where it is offered:
    /// on a platform whose microphone is not shown by default ([`Platform::microphone_by_default`],
    /// Windows in 1.0; neither platform since 1.1.0): `Settings::windows_microphone`.
    SetWindowsMicrophone(bool),
    /// "Smooth moves in WirePlumber" ticked or unticked: install CrossFX's hook in the user's
    /// WirePlumber, or take it away. Only emitted while it is available.
    SetWirePlumberHook(bool),
    /// "Restart WirePlumber", so that it reads the hook's files as they are now. The window asks
    /// first: the sound stops for a moment. Only emitted while a restart is due.
    RestartWirePlumber,
    /// «Режим звука» (item 3.5; Windows): a row of the selector was chosen — a click, Space or
    /// Enter on an entry that can be chosen — or, with [`AudioMode::Auto`], "Choose automatically"
    /// or a right-click on the rows was pressed. `Settings::audio_mode`, saved and sent to the
    /// engine, which resolves it.
    SetAudioMode(AudioMode),
    /// «Подробнее…» on the selector: open `entry`'s Details dialog over the pane. Changes nothing
    /// but the pane ([`SettingsState::mode_details`]).
    ShowModeDetails(Entry),
    /// The Details dialog's ✕ or Escape.
    CloseModeDetails,
    /// Entry 1's «Настроить…» or a click on its row while not set up: the window asks its
    /// confirmation, then the elevated helper registers the APO and the choice is saved `apo`.
    ApoSetUp,
    /// Entry 1's «Восстановить» or «Запустить сейчас…»: the window asks its confirmation, then
    /// the elevated helper repairs the registration.
    ApoRepair,
    /// Entry 1's secondary «Удалить APO…»: the window asks its confirmation, then the engine is
    /// told to disengage and the elevated helper removes the registration.
    ApoRemove,
    /// The audio sub-tab was pressed (Audio output / Audio input).
    SetAudioTab(AudioTab),
    /// Audio input: the microphone's input mode was chosen (`audio_input_mode`), saved and sent
    /// to the engine; independent of the output mode.
    SetAudioInputMode(crossfx_core::AudioInputMode),
    /// Audio input: its primary set-up action (confirmation, helper `--capture-only`).
    InputApoSetUp,
    /// Audio input: its restore/start-now action (confirmation, helper `--capture-only`).
    InputApoRepair,
    /// Audio input: the capture-only Remove APO action.
    InputApoRemove,
    /// Open the options of CrossFX's effect on the device in use.
    OpenEffectSetup(crossfx_core::apo_offers::Side),
    /// What the dialog of those options asks for.
    EffectSetup(super::effect_setup::EffectSetupAction),
    /// Audio input: open the Details dialog of `entry`.
    ShowInputDetails(crossfx_core::audio_mode::InputEntry),
    /// The Audio input Details dialog's close button or Escape.
    CloseInputModeDetails,
    /// Entry 3's «Удалить драйвер»: the window asks its confirmation, then the helper's dry run
    /// decides whether a question about another program's driver is needed before the elevated
    /// removal.
    RemoveDriver,
    /// Entry 3's «Установить драйвер»: the window asks its confirmation, then the elevated helper
    /// installs the FxSound driver CrossFX's setup carries. Also the notice's install link.
    InstallDriver,

    // ---- the dialog "Device effects" ([`super::device_effects`]; Windows) ---------------------
    /// Settings ▸ Audio ▸ "Device effects…": open the dialog over the window.
    ShowDeviceEffects,
    /// The dialog's ✕ or Escape.
    CloseDeviceEffects,
    /// "Keep" under a finding: it is said from now on without its buttons.
    KeepDeviceEffect(Finding),
    /// "Open Windows settings": the page of the device with this endpoint ID there.
    OpenWindowsSettings(String, DeviceDirection),

    // ---- the dialog "Cable names" ([`super::cable_names`]; Windows) ----------------------------
    /// Settings ▸ Audio ▸ "Cable names…": open the dialog over the window.
    ShowCableNames,
    /// The dialog's ✕ or Escape.
    CloseCableNames,
    /// Its two switches, as they are to be.
    SetCableNames(crossfx_core::cable_names::Wish),
    /// "Change as administrator…": the elevated helper does what Windows refused CrossFX.
    ChangeCableNamesAsAdministrator,

    /// A click on a greyed microphone, with no virtual cable installed.
    MicrophoneNeedsCable,
    /// Settings ▸ Audio ▸ "Level", for the real output with this endpoint ID
    /// ([`SettingsState::quiet_output`]).
    LevelOutput(String),
    /// "Stop" in its place, for a levelled one.
    StopLevelling(String),

    // ---- browser pane (item 3.10, `speed-modes/design.md` §5.2) -------------------------------
    /// «Показывать режимы скорости» ticked or unticked: `!Settings::speed_modes_off`.
    SetSpeedModesShown(bool),
    /// The three-way picker chose the rate mode the controls under it edit. Changes nothing but
    /// the pane.
    PickSpeedMode(SpeedMode),
    /// A rate mode's rate, in hundredths (a quick value, the slider, or «По умолчанию»): whole
    /// numbers, so that the action compares exactly.
    SetSpeedRate { mode: SpeedMode, hundredths: u32 },
    /// Slowed + Reverb's reverb strength, per cent.
    SetReverbStrength(u8),
    /// Slowed + Reverb's reverb type and acoustic sliders.
    SetReverbConfig(ReverbConfig),
    /// «Запоминать режим скорости после перезапуска».
    SetSpeedRemember(bool),
    /// «Keep the original pitch».
    SetSpeedKeepPitch(bool),
    /// «Wider speed range (0.25×–4×)»: off, the speeds outside the ordinary range come back into
    /// it.
    SetSpeedWideRange(bool),
    /// «Also add the reverb in: Normal» and «… Speed». The other two modes have no such switch,
    /// and asking for one changes nothing.
    SetModeReverb { mode: SpeedMode, on: bool },
    /// «Add a site…»: what the user typed, a link or a name, with the mode and the site's own
    /// speed in hundredths (`None`: the mode's). The pane checks it first
    /// ([`crossfx_core::site_rules::normalise_site`], the list for a second rule and for
    /// [`crossfx_core::site_rules::MAX_SITE_RULES`]); one that cannot be added changes nothing.
    AddSiteRule {
        site: String,
        mode: SpeedMode,
        hundredths: Option<u32>,
    },
    /// The mode of the rule at this place in `Settings::speed_site_rules`; its own speed goes
    /// with the old mode.
    SetSiteRuleMode(usize, SpeedMode),
    /// Its own speed in hundredths, or the mode's.
    SetSiteRuleRate(usize, Option<u32>),
    /// «Remove».
    RemoveSiteRule(usize),
    /// «Show the CFX badge on pages with a player».
    SetPageBadge(bool),
    /// «Speed while held», in hundredths.
    SetPageHoldRate(u32),
    /// A key on the page, or none.
    SetPageKey(PageAction, Option<PageKey>),
    /// «Use suggested keys».
    UseSuggestedPageKeys,
    /// «Clear all».
    ClearPageKeys,
    /// «Установить скрипт для браузера…», «Обновить скрипт для браузера…» or «Установить
    /// заново…»: an `install` link opened in the browser, the script following in its own tab.
    InstallBrowserScript,
    /// «Проверить»: a `check` link opened in the browser, the landing page only.
    CheckBrowserScript,
    /// «Скопировать ссылку»: a `link` link put on the clipboard, nothing opened.
    CopyBrowserLink,

    // ---- assistant pane (MCP, 1.2.0) ----------------------------------------------------------
    /// «Разрешить помощнику управлять CrossFX»: the consent switch (`Settings::mcp_enabled`).
    /// Takes effect at once; an assistant call is refused while it is off.
    SetMcpEnabled(bool),
    /// «Скопировать настройку»: the assistant configuration snippet goes to the clipboard,
    /// nothing is opened.
    CopyMcpConfig,

    /// Close the window — the ✕ or Escape (`FxSettingsDialog.cpp:78-88`). The caller then runs
    /// the equivalent of `FxController::refreshOutputList()` (`FxMainWindow.cpp:454`).
    Close,
}

/// What Settings ▸ General ▸ "Interface font" asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontAction {
    /// The option moved to this face. `interface_font` is written as it is: Gilroy chosen and
    /// not found keeps the window in Manrope, and the pane says what to do about it.
    Choose(InterfaceFont),
    /// "Buy Gilroy": open [`GILROY_STORE`] in the user's browser.
    Buy,
    /// "Add Gilroy files…": the file picker, for the files the user licensed, which the app reads,
    /// checks and copies into CrossFX's own folder, and sets the window in at once.
    AddFiles,
}

// =============================================================================================
// The window
// =============================================================================================

/// What everything in the window is named after.
fn dialog_id() -> Id {
    Id::unique("fx_settings_dialog")
}

/// The Settings window.
pub struct SettingsDialog<'a> {
    state: &'a SettingsState,
}

impl<'a> SettingsDialog<'a> {
    #[must_use]
    pub fn new(state: &'a SettingsState) -> Self {
        Self { state }
    }

    /// Forget a drag that chooses nothing until it is let go: its window is closing, or has lost
    /// the focus and will not hear of the button that comes up.
    pub fn forget_drag(ctx: &egui::Context) {
        ctx.data_mut(|d| d.remove::<ParityDrag>(parity_drag_id(dialog_id())));
    }

    /// Draw the whole window into `outer`, which should be [`WINDOW_SIZE`].
    pub fn show(
        self,
        ui: &mut Ui,
        outer: Rect,
        palette: Palette,
        assets: &mut AssetCache,
        icons: &mut NavIcons,
    ) -> DialogResponse<SettingsAction> {
        let id = dialog_id();
        let mut response = DialogResponse::default();
        // The face chosen in the General pane, or the Gilroy just added there, at once.
        crate::typeface::sync(ui.ctx(), palette.is_windows());

        let ChromeResponse {
            content,
            close_clicked,
            drag_started,
        } = DialogChrome::titled(&tr("Settings")).show(
            ui,
            outer,
            palette,
            assets,
            id.with("chrome"),
        );
        response.drag_started = drag_started;
        response.push_if(close_clicked, SettingsAction::Close);
        // A Details dialog open over the pane (item 3.5) has the Escape: it takes it when it is
        // drawn, below, and closes alone.
        let details = self.state.mode_details;
        let input_details = self.state.input_mode_details;
        let effects = self.state.device_effects_open;
        let setup = self.state.effect_setup.as_ref();
        let cable = self.state.cable_names_open;
        let covered =
            details.is_some() || input_details.is_some() || effects || cable || setup.is_some();

        // What is under the dialog takes neither the pointer nor the keyboard focus: drawn
        // disabled, at full strength, since the dialog's own backdrop dims it.
        if covered {
            ui.scope(|ui| {
                ui.style_mut().visuals.disabled_alpha = 1.0;
                ui.disable();
                self.draw_under(ui, content, palette, assets, icons, id, &mut response);
            });
        } else {
            self.draw_under(ui, content, palette, assets, icons, id, &mut response);
        }
        // Asked only now that the pane is drawn: an open list in it (the language's) has taken
        // the Escape that closes it, and the pane stays.
        response.push_if(
            !covered && ui.input(|i| i.key_pressed(Key::Escape)),
            SettingsAction::Close,
        );
        // A drag cut short by closing the pane chose nothing: its preview goes with the pane,
        // so the next time the pane is drawn it is not taken for a drag let go.
        if response.actions.contains(&SettingsAction::Close) {
            Self::forget_drag(ui.ctx());
        }
        if effects {
            let shown = super::device_effects::DeviceEffectsDialog::new(&self.state.device_effects)
                .show(ui, outer, palette, assets, id.with("device-effects"));
            response.drag_started |= shown.drag_started;
            for action in shown.actions {
                response.push(action);
            }
        } else if cable {
            let shown = super::cable_names::CableNamesDialog::new(&self.state.cable_names).show(
                ui,
                outer,
                palette,
                assets,
                id.with("cable-names"),
            );
            response.drag_started |= shown.drag_started;
            for action in shown.actions {
                response.push(action);
            }
        } else if let Some(setup) = setup {
            use super::effect_setup::{EffectSetupAction, EffectSetupDialog};
            let modes = &self.state.modes;
            let shown = EffectSetupDialog::new(setup, modes.apo_busy, modes.original_running).show(
                ui,
                outer,
                palette,
                assets,
                id.with("effect-setup"),
            );
            response.drag_started |= shown.drag_started;
            for action in shown.actions {
                response.push(match (action, setup.side) {
                    // With the question every removal asks first.
                    (EffectSetupAction::Remove, Side::Microphone) => SettingsAction::InputApoRemove,
                    (EffectSetupAction::Remove, Side::Output) => SettingsAction::ApoRemove,
                    (action, _) => SettingsAction::EffectSetup(action),
                });
            }
        } else if let Some(entry) = details {
            // The Details dialog of the sound-mode selector, over everything.
            let view = crate::modes::details(entry, &self.state.modes);
            let shown = super::mode_details::ModeDetailsPane::new(&view).show(
                ui,
                outer,
                palette,
                assets,
                id.with("mode-details"),
            );
            response.drag_started |= shown.drag_started;
            for action in shown.actions {
                response.push(match action {
                    super::mode_details::ModeDetailsAction::Close => {
                        SettingsAction::CloseModeDetails
                    }
                    // The driver's source address (pa7): opened as every link of Settings is.
                    super::mode_details::ModeDetailsAction::OpenUrl(url) => {
                        SettingsAction::OpenUrl(url)
                    }
                    super::mode_details::ModeDetailsAction::RemoveApo => SettingsAction::ApoRemove,
                    super::mode_details::ModeDetailsAction::Options => {
                        SettingsAction::OpenEffectSetup(Side::Output)
                    }
                });
            }
        } else if let Some(entry) = input_details {
            let view = crate::modes::input_details(entry, &self.state.modes);
            let shown = super::mode_details::ModeDetailsPane::new(&view).show(
                ui,
                outer,
                palette,
                assets,
                id.with("input-mode-details"),
            );
            response.drag_started |= shown.drag_started;
            for action in shown.actions {
                response.push(match action {
                    super::mode_details::ModeDetailsAction::Close => {
                        SettingsAction::CloseInputModeDetails
                    }
                    super::mode_details::ModeDetailsAction::OpenUrl(url) => {
                        SettingsAction::OpenUrl(url)
                    }
                    super::mode_details::ModeDetailsAction::RemoveApo => {
                        SettingsAction::InputApoRemove
                    }
                    super::mode_details::ModeDetailsAction::Options => {
                        SettingsAction::OpenEffectSetup(Side::Microphone)
                    }
                });
            }
        }
        response
    }

    /// The window's tabs and the pane of the tab shown, in the content area `content`.
    #[allow(clippy::too_many_arguments)]
    fn draw_under(
        &self,
        ui: &mut Ui,
        content: Rect,
        palette: Palette,
        assets: &mut AssetCache,
        icons: &mut NavIcons,
        id: Id,
        response: &mut DialogResponse<SettingsAction>,
    ) {
        // §1.2's rule, drawn once, whole, at the pane's edge; the captions stop short of it.
        ui.painter().vline(
            divider_x(content),
            content.y_range(),
            Stroke::new(1.0, palette.divider()),
        );

        let windows_captions = self
            .state
            .settings
            .windows_parity
            .offered_or_below()
            .windows_look(WindowsLook::NavCaptions);
        let platform = self.state.platform;
        let settings = &self.state.settings;
        // A tab the platform lacks, or the hidden microphone's, has no button, and is never
        // shown: the first tab is instead.
        let shown = if self.state.tab.shown(platform, settings) {
            self.state.tab
        } else {
            SettingsTab::default()
        };
        for tab in SettingsTab::ALL {
            if !tab.shown(platform, settings) {
                continue;
            }
            let rect = nav_button_rect(content, tab.row(platform, settings));
            let windows_caption = windows_captions && tab.windows_has();
            if nav_button(ui, rect, tab, shown == tab, windows_caption, palette, icons) {
                response.push(SettingsAction::SelectTab(tab));
            }
        }

        let pane = pane_rect(content);
        let title = if shown == self.state.tab {
            tr(self.state.tab.pane_title())
        } else {
            // `SettingsTab::default()`'s.
            tr("Audio")
        };
        draw_truncated(
            ui.painter(),
            &title,
            title_font(),
            palette.color(FxColor::HighlightedText),
            pane_title_rect(pane),
            Align2::LEFT_CENTER,
        );

        match shown {
            SettingsTab::Audio => {
                audio_pane(ui, pane, self.state, palette, assets, id, response);
            }
            SettingsTab::General => {
                general_pane(ui, pane, self.state, palette, assets, id, response);
            }
            SettingsTab::Help => help_pane(ui, pane, self.state, palette, id, response),
            SettingsTab::Microphone => {
                microphone_pane(ui, pane, self.state, palette, assets, id, response);
            }
            SettingsTab::Applications => {
                applications_pane(ui, pane, self.state, palette, assets, id, response);
            }
            SettingsTab::Browser => {
                browser_pane(ui, pane, self.state, palette, assets, id, response);
            }
            SettingsTab::Appearance => {
                appearance_pane(ui, pane, self.state, palette, id, response);
            }
            SettingsTab::Assistant => assistant_pane(ui, pane, self.state, palette, id, response),
            SettingsTab::Experimental => {
                experimental_pane(ui, pane, self.state, palette, assets, id, response);
            }
        }
    }
}

/// One tab button (`FxSettingsDialog.cpp:46-76`). Returns whether it was clicked.
///
/// `windows_caption` sets the caption as the original does: the normal font on one line in
/// [`windows_nav_label_rect`], cut with an ellipsis there and clipped by the button, so a long
/// translation runs into the rule as it does in the original ([`WindowsLook::NavCaptions`]).
fn nav_button(
    ui: &mut Ui,
    rect: Rect,
    tab: SettingsTab,
    selected: bool,
    windows_caption: bool,
    palette: Palette,
    icons: &mut NavIcons,
) -> bool {
    let response = ui.interact(
        rect,
        Id::unique("fx_settings_nav").with(tab.nav_label()),
        Sense::click(),
    );

    let square = Rect::from_min_size(rect.min, Vec2::splat(rect.height()));
    let fill = if selected {
        palette.color(FxColor::MenuHighlightBackground)
    } else {
        palette.color(FxColor::MenuBackground)
    };
    ui.painter()
        .rect_filled(square, CornerRadius::same(NAV_ICON_CORNER as u8), fill);

    let art = square.shrink(NAV_ICON_INSET);
    if let Some(texture) = icons.texture(ui.ctx(), tab.icon(), art.size()) {
        ui.painter().image(
            texture.id(),
            art,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    let colour = if selected {
        palette.color(FxColor::HighlightedText)
    } else {
        palette.color(FxColor::DefaultText)
    };
    if windows_caption {
        draw_truncated(
            &ui.painter().with_clip_rect(rect),
            &tr(tab.nav_label()),
            normal_font(),
            colour,
            windows_nav_label_rect(rect),
            Align2::LEFT_CENTER,
        );
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        return response.clicked();
    }
    let label = nav_label_rect(rect);
    let caption = nav_caption(
        ui.ctx(),
        &i18n::tr_breakable(tab.nav_label()),
        label.width(),
    );
    if let [line] = caption.lines.as_slice() {
        draw_truncated(
            ui.painter(),
            line,
            crate::theme::semibold(caption.size),
            colour,
            label,
            Align2::LEFT_CENTER,
        );
    } else {
        let galley = caption.layout(ui.ctx(), colour);
        let placed = Align2::LEFT_CENTER.align_size_within_rect(galley.size(), label);
        ui.painter().galley(placed.min, galley, colour);
    }

    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response.clicked()
}

// =============================================================================================
// Audio pane (`docs/spec/06-dialogs.md` §1.6)
// =============================================================================================

/// Audio-pane geometry (`FxSettingsDialog.h:101-109`, `.cpp:241-262`).
pub mod audio {
    /// `GROUP_MARGIN` — how far the backdrop spreads past the widgets it groups.
    pub const GROUP_MARGIN: f32 = 10.0;
    /// `ENDPOINT_Y` — y of the "Output Device Preference" heading.
    pub const ENDPOINT_Y: f32 = 50.0;
    /// `LABEL_WIDTH` × `LABEL_HEIGHT` of that heading.
    /// The original's 220 (`FxSettingsDialog.cpp:243`) fits its English caption and nothing
    /// longer; nothing sits to the caption's right, so CrossFX lets it run to the group's edge.
    pub const LABEL_WIDTH: f32 = 400.0;
    pub const LABEL_HEIGHT: f32 = 14.0;
    /// `OUTPUT_PREFERENCE_HEIGHT`.
    pub const LIST_HEIGHT: f32 = 260.0;
    /// `TOGGLE_BUTTON_HEIGHT`.
    pub const TOGGLE_HEIGHT: f32 = 30.0;
    /// `RESET_PRESETS_BUTTON_WIDTH` — the reset button never gets narrower than this.
    pub const RESET_MIN_WIDTH: f32 = 220.0;
    /// `MAX_BUTTON_WIDTH` — nor wider than this.
    pub const RESET_MAX_WIDTH: f32 = 315.0;
    /// `BUTTON_HEIGHT`, per line of label.
    pub const RESET_LINE_HEIGHT: f32 = 24.0;
    /// The reset button grows to at most three lines (`FxSettingsDialog.cpp:296`).
    pub const RESET_MAX_LINES: usize = 3;
    /// The group backdrop's corner (`FxSettingsDialog.cpp:270`).
    pub const GROUP_CORNER: f32 = 8.0;
    /// …and its alpha over `DefaultFill` (`FxSettingsDialog.cpp:268`).
    pub const GROUP_ALPHA: f32 = 0.2;
}

/// `"Output Device Preference"` (`FxSettingsDialog.cpp:281`).
pub const OUTPUT_PREFERENCE_TITLE: &str = "Output Device Preference";
/// `"Prioritize new output devices"` (`FxSettingsDialog.cpp:283`).
pub const PRIORITIZE_NEW_OUTPUT: &str = "Prioritize new output devices";
/// `"Reset presets to factory defaults"` (`FxSettingsDialog.cpp:285`).
pub const RESET_PRESETS: &str = "Reset presets to factory defaults";
/// The list's tooltip (`FxOutputPreference.cpp:316`).
pub const PRIORITY_TOOLTIP: &str = "Use Shift+Up or Shift+Down to change the device priority";
/// The switch under the list that hands the choice of device to the system (U4, the original's
/// issue #629). A CrossFX addition.
pub const FOLLOW_SYSTEM_DEFAULT: &str = "Follow the system's default device";
/// Why "Prioritize" is grey while [`FOLLOW_SYSTEM_DEFAULT`] is ticked.
pub const PRIORITIZE_WHILE_FOLLOWING: &str =
    "Not used while the system's default device is followed.";
/// What the list's order does in APO mode, where the engine works where the sound goes.
pub const ORDER_IN_APO_MODE: &str = "In APO mode CrossFX works on Windows' default playback \
                                     device, whatever the order of this list.";
/// The two switches there: they are the microphones' too.
pub const SWITCH_IN_APO_MODE: &str = "In APO mode CrossFX works on Windows' default playback \
                                      device: this switch is for microphones only.";
/// Why "Calibrate…" is grey: the output lane is on no device.
pub const CALIBRATE_NO_DEVICE: &str = "CrossFX plays on no device now: there is nothing to \
                                       calibrate.";

/// `(20, 50, 220, 14)`.
#[must_use]
pub fn output_title_rect(pane: Rect) -> Rect {
    Rect::from_min_size(
        pos2(pane.left() + X_MARGIN, pane.top() + audio::ENDPOINT_Y),
        vec2(audio::LABEL_WIDTH, audio::LABEL_HEIGHT),
    )
}

/// `(20, 74, paneWidth - 50, 260)` — the width is `paneW - (X_MARGIN + 5) * 2`
/// (`FxSettingsDialog.cpp:246-248`).
#[must_use]
pub fn output_list_rect(pane: Rect) -> Rect {
    Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            output_title_rect(pane).bottom() + 10.0,
        ),
        vec2(pane.width() - (X_MARGIN + 5.0) * 2.0, audio::LIST_HEIGHT),
    )
}

/// `(20, 344, paneWidth - 50, 30)` (`FxSettingsDialog.cpp:250-251`).
#[must_use]
pub fn prioritize_toggle_rect(pane: Rect) -> Rect {
    let list = output_list_rect(pane);
    Rect::from_min_size(
        pos2(list.left(), list.bottom() + 10.0),
        vec2(list.width(), audio::TOGGLE_HEIGHT),
    )
}

/// `(20, 384, paneWidth - 50, 30)`: "Follow the system's default device", CrossFX's second
/// checkbox, ten points under the original's as the General pane spaces its own.
#[must_use]
pub fn follow_toggle_rect(pane: Rect) -> Rect {
    let above = prioritize_toggle_rect(pane);
    Rect::from_min_size(
        pos2(above.left(), above.bottom() + 10.0),
        vec2(above.width(), audio::TOGGLE_HEIGHT),
    )
}

/// The rounded backdrop behind the heading, the list and the two checkboxes: each edge ten points
/// out (`FxSettingsDialog.cpp:254-258`), grown by CrossFX's second checkbox.
#[must_use]
pub fn group_rect(pane: Rect) -> Rect {
    let title = output_title_rect(pane);
    Rect::from_min_max(
        pos2(
            title.left() - audio::GROUP_MARGIN,
            title.top() - audio::GROUP_MARGIN,
        ),
        pos2(
            output_list_rect(pane).right() + audio::GROUP_MARGIN,
            follow_toggle_rect(pane).bottom() + audio::GROUP_MARGIN,
        ),
    )
}

/// `resizeResetButton` (`FxSettingsDialog.cpp:289-315`).
///
/// `text_width` is the label measured in the button's own font; `getBestWidthForHeight` adds the
/// button's height to it **[JUCE semantics]**. The height is 24 per line of label, up to three;
/// the width is clamped into `220..=315`.
#[must_use]
pub fn reset_button_size(label: &str, text_width: f32) -> Vec2 {
    let explicit = label.lines().count().max(1);
    // The original only counted explicit line breaks; a translation wider than the button's
    // maximum wraps inside it, so those lines are counted too, or the second line would hang
    // out of the bottom of the button (CrossFX addition).
    let usable = audio::RESET_MAX_WIDTH - audio::RESET_LINE_HEIGHT;
    let wrapped = (text_width / usable).ceil().max(1.0) as usize;
    let lines = explicit.max(wrapped).clamp(1, audio::RESET_MAX_LINES) as f32;
    let height = audio::RESET_LINE_HEIGHT * lines;
    // `min(MAX_BUTTON_WIDTH)` and then `if (width < RESET_PRESETS_BUTTON_WIDTH) width = …`, which
    // is a clamp written out (`FxSettingsDialog.cpp:308-313`).
    let width = (text_width + height).clamp(audio::RESET_MIN_WIDTH, audio::RESET_MAX_WIDTH);
    vec2(width, height)
}

/// `(20, 444, …)` — thirty points below the last checkbox (`FxSettingsDialog.cpp:259-260`), which
/// is CrossFX's "Follow the system's default device"; the original's is at 404.
#[must_use]
pub fn reset_button_rect(pane: Rect, size: Vec2) -> Rect {
    Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            follow_toggle_rect(pane).bottom() + 30.0,
        ),
        size,
    )
}

/// Where the Audio pane's device list ends on Windows, and what is under it: the row about the real
/// output's volume ([`SettingsState::quiet_output`]) and, where the output could use a virtual cable
/// and none is installed ([`SettingsState::output_offers_cable`]), the offer of VB-CABLE. Nothing moves with what they say.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputLayout {
    /// The list, as tall as a whole number of rows.
    pub list: Rect,
    /// What is said of the volume: [`output_layout::TEXT_LINES`] lines.
    pub text: Rect,
    /// The row of its button, from the left.
    pub button: Rect,
    /// The offer's row: the button, and a few words beside it.
    pub offer: Option<Rect>,
}

/// [`OutputLayout`]'s measures.
pub mod output_layout {
    /// The rows of devices in view, without the offer and with it.
    pub const ROWS: f32 = 4.0;
    pub const ROWS_WITH_OFFER: f32 = 3.0;
    pub const TEXT_LINES: f32 = 3.0;
    /// A line of the text, in whichever script.
    pub const LINE: f32 = 17.0;
    /// Between the list and the text, and between the text and the button.
    pub const TEXT_GAP: f32 = 6.0;
    pub const BUTTON_GAP: f32 = 4.0;
    /// The offer: two lines of words, and what is over it.
    pub const OFFER_HEIGHT: f32 = 34.0;
    pub const OFFER_GAP: f32 = 6.0;
    /// What all of it takes of the ten points between the original's list and its checkbox.
    pub const BELOW: f32 = 5.0;
}

/// The Audio pane between its heading and its checkboxes, on Windows.
#[must_use]
pub fn output_layout(pane: Rect, offer: bool) -> OutputLayout {
    use output_layout as at;
    let room = output_list_rect(pane);
    let (left, right) = (room.left(), room.right());
    let row =
        |top: f32, height: f32| Rect::from_min_max(pos2(left, top), pos2(right, top + height));
    let rows = if offer { at::ROWS_WITH_OFFER } else { at::ROWS };
    let list = row(
        room.top(),
        rows * device_row::HEIGHT + 2.0 * device_row::LIST_INSET_Y,
    );
    let text = row(list.bottom() + at::TEXT_GAP, at::TEXT_LINES * at::LINE);
    let button = row(text.bottom() + at::BUTTON_GAP, general::FONT_BUTTON_HEIGHT);
    OutputLayout {
        list,
        text,
        button,
        offer: offer.then(|| row(button.bottom() + at::OFFER_GAP, at::OFFER_HEIGHT)),
    }
}

/// What Settings ▸ Audio says of the real output's volume ([`crossfx_core::quiet_output`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuietOutputRow {
    /// How it stands, why there is nothing to level, or what came of "Level" or "Stop".
    pub text: String,
    /// The endpoint ID the button is for; without one it is "Level", and grey.
    pub level: Option<String>,
    /// "Stop" in "Level"'s place: CrossFX keeps the device's volume.
    pub kept: bool,
    /// CrossFX cannot level it: Windows' settings are offered instead.
    pub by_hand: bool,
    /// The output runs through the APO: "Level" stays grey, and without its tooltip, which tells
    /// what CrossFX's own playback would do to the device.
    pub apo: bool,
}

/// A button at the left of `row`, as wide as its `label` needs, and the words beside it.
#[must_use]
pub fn button_and_words(ctx: &Context, row: Rect, label: &str) -> (Rect, Rect) {
    let text = ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
            .size()
            .x
    });
    let height = general::FONT_BUTTON_HEIGHT;
    let button = Rect::from_min_size(
        pos2(row.left(), row.center().y - height / 2.0),
        vec2((text + height).min(row.width()), height),
    );
    let words = pos2(button.right() + general::FONT_LINE_GAP * 2.0, row.top());
    (button, Rect::from_min_max(words, row.max))
}

/// `text` in the small font, its lines in the middle of `rect`; what is over `lines` ends in "…".
fn draw_lines(ui: &Ui, text: &str, lines: usize, colour: Color32, rect: Rect) {
    let mut job =
        egui::text::LayoutJob::simple(text.to_owned(), small_font(), colour, rect.width());
    job.wrap.max_rows = lines;
    let galley = ui.painter().layout_job(job);
    let top = rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(pos2(rect.left(), top.round()), galley, colour);
}

/// "Calibrate…" at the right end of `row`, the row of "Level" (Windows), as wide as its `label`
/// needs — or, beside a left button `left` wide that leaves it less, the rest of the row, where
/// its label is set smaller ([`super::text_button_label_font`]; "Open Windows settings" in
/// Bulgarian).
#[must_use]
pub fn calibrate_output_rect(ctx: &Context, row: Rect, label: &str, left: f32) -> Rect {
    let text = ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
            .size()
            .x
    });
    let height = general::FONT_BUTTON_HEIGHT;
    let room = row.width() - left - 2.0 * general::FONT_LINE_GAP;
    let width = (text + height).min(room).max(0.0);
    Rect::from_min_size(
        pos2(row.right() - width, row.center().y - height / 2.0),
        vec2(width, height),
    )
}

/// "Device effects…", and "Get VB-CABLE…" on the Microphone pane (Windows): at the right of the pane's
/// title row, as wide as its `label` needs. The rows under it are full in every language.
#[must_use]
pub fn title_row_button_rect(ctx: &Context, pane: Rect, label: &str) -> Rect {
    let row = pane_title_rect(pane);
    let text = ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
            .size()
            .x
    });
    let width = (text + TITLE_HEIGHT).min(row.width() / 2.0);
    Rect::from_min_max(
        pos2(group_rect(pane).right() - width, row.top()),
        pos2(group_rect(pane).right(), row.bottom()),
    )
}

/// "Cable names…": at the left of `button`, the title row's own, as wide as its `label` needs and
/// the title of the pane, "Audio", leaves.
#[must_use]
pub fn beside_title_row_button_rect(ctx: &Context, pane: Rect, button: Rect, label: &str) -> Rect {
    let (text, title) = ctx.fonts_mut(|fonts| {
        let mut width = |text: String, font| {
            fonts
                .layout_no_wrap(text, font, Color32::PLACEHOLDER)
                .size()
                .x
        };
        (
            width(label.to_owned(), normal_font()),
            width(tr("Audio"), title_font()),
        )
    });
    let right = button.left() - 10.0;
    let room = right - pane_title_rect(pane).left() - title - 10.0;
    let width = (text + TITLE_HEIGHT).min(room.max(0.0));
    Rect::from_min_max(
        pos2(right - width, button.top()),
        pos2(right, button.bottom()),
    )
}

/// The label of the button under what is said of the real output's volume.
fn level_label(quiet: &QuietOutputRow) -> String {
    if quiet.kept {
        tr(STOP_LEVELLING_BUTTON)
    } else if quiet.by_hand {
        tr(OPEN_WINDOWS_SETTINGS)
    } else {
        tr(LEVEL_BUTTON)
    }
}

/// What is said of the real output's volume, and its button.
fn quiet_output_row(
    ui: &mut Ui,
    layout: OutputLayout,
    quiet: &QuietOutputRow,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    draw_lines(
        ui,
        &quiet.text,
        output_layout::TEXT_LINES as usize,
        palette.color(FxColor::DefaultText),
        layout.text,
    );
    let label = level_label(quiet);
    let note = if quiet.kept {
        Some(tr(STOP_LEVELLING_NOTE))
    } else if quiet.by_hand || quiet.apo {
        None
    } else {
        Some(tr(LEVEL_NOTE))
    };
    let (button, _) = button_and_words(ui.ctx(), layout.button, &label);
    let mut hit = TextButton::new(&label).enabled(quiet.level.is_some()).show(
        ui,
        button,
        palette,
        id.with("level-output"),
    );
    if let Some(note) = note {
        hit = hit.on_hover_text(note);
    }
    if let Some(device) = quiet.level.clone().filter(|_| hit.clicked()) {
        response.push(if quiet.kept {
            SettingsAction::StopLevelling(device)
        } else if quiet.by_hand {
            SettingsAction::OpenWindowsSettings(device, DeviceDirection::Output)
        } else {
            SettingsAction::LevelOutput(device)
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn audio_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    if state.platform.device_effects {
        let label = tr(DEVICE_EFFECTS_BUTTON);
        let rect = title_row_button_rect(ui.ctx(), pane, &label);
        if TextButton::new(&label)
            .show(ui, rect, palette, id.with("device-effects-button"))
            .clicked()
        {
            response.push(SettingsAction::ShowDeviceEffects);
        }
        if state.cable_names.offered() {
            let label = tr(CABLE_NAMES_BUTTON);
            let rect = beside_title_row_button_rect(ui.ctx(), pane, rect, &label);
            if TextButton::new(&label)
                .show(ui, rect, palette, id.with("cable-names-button"))
                .clicked()
            {
                response.push(SettingsAction::ShowCableNames);
            }
        }
    }
    ui.painter().rect_filled(
        group_rect(pane),
        CornerRadius::same(audio::GROUP_CORNER as u8),
        palette.color_alpha(FxColor::DefaultFill, audio::GROUP_ALPHA),
    );

    draw_truncated(
        ui.painter(),
        &tr(OUTPUT_PREFERENCE_TITLE),
        normal_font(),
        palette.color(FxColor::HighlightedText),
        output_title_rect(pane),
        Align2::LEFT_CENTER,
    );

    let windows = state.platform == Platform::WINDOWS;
    let layout = windows.then(|| output_layout(pane, state.output_offers_cable()));
    output_preference(
        ui,
        layout.map_or_else(|| output_list_rect(pane), |layout| layout.list),
        state,
        palette,
        assets,
        id.with("outputs"),
        response,
    );
    if let Some((layout, quiet)) = layout.zip(state.quiet_output.as_ref()) {
        quiet_output_row(ui, layout, quiet, palette, id, response);
    }
    // "Calibrate…": at the right end of the row only "Level" has (Windows), or of the pane's title
    // row, which only Windows fills (design §5.1). No row of devices is lost.
    let calibrate = tr(CALIBRATE);
    let rect = layout.map_or_else(
        || title_row_button_rect(ui.ctx(), pane, &calibrate),
        |layout| {
            let left = state.quiet_output.as_ref().map_or(0.0, |quiet| {
                let label = level_label(quiet);
                button_and_words(ui.ctx(), layout.button, &label).0.width()
            });
            calibrate_output_rect(ui.ctx(), layout.button, &calibrate, left)
        },
    );
    let hit = TextButton::new(&calibrate)
        .enabled(state.output_calibration.is_some())
        .show(ui, rect, palette, id.with("calibrate-output"));
    hit.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            state.output_calibration.is_some(),
            &calibrate,
        )
    });
    let hit = match &state.output_calibration {
        Some(tip) => hit.on_hover_text(tip),
        None => hit.on_hover_text(tr(CALIBRATE_NO_DEVICE)),
    };
    if hit.clicked() && state.output_calibration.is_some() {
        response.push(SettingsAction::OpenOutputCalibration);
    }
    if let Some(offer) = layout.and_then(|layout| layout.offer) {
        let label = tr(GET_VB_CABLE);
        let (button, words) = button_and_words(ui.ctx(), offer, &label);
        let hit = TextButton::new(&label).show(ui, button, palette, id.with("vb-cable"));
        if hit.on_hover_text(tr(VB_CABLE_EXPLAINED)).clicked() {
            response.push(SettingsAction::GetVbCable);
        }
        let colour = palette.color(FxColor::HintText);
        draw_lines(ui, &tr(NO_CABLE), 2, colour, words);
        ui.interact(words, id.with("vb-cable-words"), Sense::hover())
            .on_hover_text(tr(VB_CABLE_EXPLAINED));
    }

    // While the system's default decides, the list places a new device but no longer picks one,
    // so "Prioritize" has nothing to say and is greyed out. In APO mode both switches still hold
    // for the microphones, and say that for the speakers they do not.
    let following = state.settings.follow_system_default;
    let note = state.output_runs_the_apo().then(|| tr(SWITCH_IN_APO_MODE));
    let mut hit = toggle_response(
        ui,
        prioritize_toggle_rect(pane),
        &tr(PRIORITIZE_NEW_OUTPUT),
        state.settings.prioritize_new_output,
        !following,
        palette,
        id.with("prioritize"),
    );
    if following {
        hit = hit.on_hover_text(tr(PRIORITIZE_WHILE_FOLLOWING));
    } else if let Some(note) = &note {
        hit = hit.on_hover_text(note);
    }
    if hit.clicked() {
        response.push(SettingsAction::SetPrioritizeNewOutput(
            !state.settings.prioritize_new_output,
        ));
    }
    let mut hit = toggle_response(
        ui,
        follow_toggle_rect(pane),
        &tr(FOLLOW_SYSTEM_DEFAULT),
        following,
        true,
        palette,
        id.with("follow"),
    );
    if let Some(note) = &note {
        hit = hit.on_hover_text(note);
    }
    if hit.clicked() {
        response.push(SettingsAction::SetFollowSystemDefault(!following));
    }

    let reset_label = tr(RESET_PRESETS);
    let text_width = ui
        .painter()
        .layout_no_wrap(reset_label.clone(), normal_font(), Color32::PLACEHOLDER)
        .size()
        .x;
    let size = reset_button_size(&reset_label, text_width);
    if TextButton::new(&reset_label)
        .enabled(state.can_reset_presets)
        .show(ui, reset_button_rect(pane, size), palette, id.with("reset"))
        .clicked()
    {
        response.push(SettingsAction::ResetPresets);
    }
}

// ---------------------------------------------------------------------------------------------
// The device priority list (`docs/spec/06-dialogs.md` §1.7)
// ---------------------------------------------------------------------------------------------

/// Row geometry (`FxOutputPreference.h:35-37`, `:103`).
pub mod device_row {
    /// `ROW_HEIGHT`.
    pub const HEIGHT: f32 = 40.0;
    /// `BUTTON_WIDTH` — the ▲, ▼ and ✕ buttons are square.
    pub const BUTTON_WIDTH: f32 = 18.0;
    /// `MARGIN`.
    pub const MARGIN: f32 = 5.0;
    /// `PRESET_LIST_WIDTH`.
    pub const PRESET_WIDTH: f32 = 150.0;
    /// The container's rounded corner (`FxOutputPreference.cpp:360`).
    pub const CORNER: f32 = 8.0;
    /// The list is inset `reduced(5, 10)` inside it (`FxOutputPreference.cpp:364`).
    pub const LIST_INSET_X: f32 = 5.0;
    pub const LIST_INSET_Y: f32 = 10.0;
    /// An unselected row's separator is half a point thick; a selected one's is a whole point
    /// (`FxOutputPreference.cpp:183-195`).
    pub const SEPARATOR_THICKNESS: f32 = 0.5;
    pub const SELECTED_SEPARATOR_THICKNESS: f32 = 1.0;
    /// The outline alpha of an unselected row's preset combo (`FxOutputPreference.cpp:156`).
    pub const UNSELECTED_OUTLINE_ALPHA: f32 = 0.5;
}

/// The ▲ button: at the margin, but pulled in half a button's width on the last row, where there
/// is no ▼ beside it (`FxOutputPreference.cpp:108-118`).
#[must_use]
pub fn up_button_rect(row: Rect, index: usize, count: usize) -> Rect {
    let x = if index + 1 < count {
        device_row::MARGIN
    } else {
        device_row::MARGIN + device_row::BUTTON_WIDTH / 2.0
    };
    button_square(row, x)
}

/// The ▼ button: immediately right of ▲, or in ▲'s place on the first row, which has no ▲
/// (`FxOutputPreference.cpp:119-127`).
#[must_use]
pub fn down_button_rect(row: Rect, index: usize, count: usize) -> Rect {
    let x = if index == 0 {
        device_row::MARGIN + device_row::BUTTON_WIDTH / 2.0
    } else {
        up_button_rect(row, index, count).right() - row.left()
    };
    button_square(row, x)
}

/// The ✕ button.
///
/// The original computes `bounds.getWidth() - BUTTON_WIDTH - MARGIN` where `bounds` is the row
/// `reduced(2)` (`FxOutputPreference.cpp:129`) — a width used as an x, which lands the button four
/// points left of where the five-point margin implies. Corrected here: the ✕ is a margin in from
/// the inset row's right edge, like everything else.
///
/// Centred in the row's own height, so the Microphone pane's shorter rows use it too.
#[must_use]
pub fn remove_button_rect(row: Rect) -> Rect {
    let bounds = row.shrink(2.0);
    Rect::from_min_size(
        pos2(
            bounds.right() - device_row::MARGIN - device_row::BUTTON_WIDTH,
            row.top() + (row.height() - device_row::BUTTON_WIDTH) / 2.0,
        ),
        Vec2::splat(device_row::BUTTON_WIDTH),
    )
}

/// The per-device preset combo: 150 wide, full inset height, left of the ✕
/// (`FxOutputPreference.cpp:133`).
#[must_use]
pub fn preset_combo_rect(row: Rect) -> Rect {
    let bounds = row.shrink(2.0);
    Rect::from_min_size(
        pos2(
            remove_button_rect(row).left() - device_row::PRESET_WIDTH - device_row::MARGIN,
            bounds.top(),
        ),
        vec2(device_row::PRESET_WIDTH, bounds.height()),
    )
}

/// The device name: from past both arrow buttons to a margin short of the combo
/// (`FxOutputPreference.cpp:135-137`).
#[must_use]
pub fn device_name_rect(row: Rect) -> Rect {
    let bounds = row.shrink(2.0);
    let left = row.left() + device_row::MARGIN * 2.0 + device_row::BUTTON_WIDTH * 2.0;
    Rect::from_min_max(
        pos2(left, bounds.top()),
        pos2(
            preset_combo_rect(row).left() - device_row::MARGIN,
            bounds.bottom(),
        ),
    )
}

/// An 18-point button `x` into the row, centred in the row's height.
fn button_square(row: Rect, x: f32) -> Rect {
    Rect::from_min_size(
        pos2(
            row.left() + x,
            row.top() + (row.height() - device_row::BUTTON_WIDTH) / 2.0,
        ),
        Vec2::splat(device_row::BUTTON_WIDTH),
    )
}

#[allow(clippy::too_many_arguments)]
fn output_preference(
    ui: &mut Ui,
    rect: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(device_row::CORNER as u8),
        palette.color(FxColor::WidgetBackground),
    );
    let list = rect.shrink2(vec2(device_row::LIST_INSET_X, device_row::LIST_INSET_Y));
    let count = state.devices.len();

    let hovered = ui.interact(rect, id.with("list"), Sense::hover());
    if !state.settings.hide_help_tooltips {
        // `ListBox::setTooltip` (`FxOutputPreference.cpp:316`), suppressed by the General pane's
        // "Hide help tips" checkbox like every other tooltip in the app.
        let tip = if state.output_runs_the_apo() {
            tr(ORDER_IN_APO_MODE)
        } else {
            PRIORITY_TOOLTIP.to_owned()
        };
        let _ = hovered.on_hover_text(
            egui::RichText::new(tip)
                .font(small_font())
                .color(palette.color(FxColor::DefaultText)),
        );
    }

    ui.scope_builder(UiBuilder::new().max_rect(list).id_salt(id), |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let mut area = egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(list.height())
            .auto_shrink([false, false]);
        let next = id.with("next-offset");
        if let Some(offset) = ui.data_mut(|data| data.remove_temp::<f32>(next)) {
            area = area.vertical_scroll_offset(offset);
        }
        let scrolled = area.show(ui, |ui| {
            for (index, device) in state.devices.iter().enumerate() {
                let (row, click) = ui.allocate_exact_size(
                    vec2(ui.available_width(), device_row::HEIGHT),
                    Sense::click(),
                );
                let selected = state.selected_device == Some(index);
                if click.clicked() {
                    response.push(SettingsAction::SelectDeviceRow(index));
                }
                if state.output_runs_the_apo() {
                    // The list's own tip is seen only beside its rows.
                    click.on_hover_text(tr(ORDER_IN_APO_MODE));
                }
                let list = RowList {
                    direction: DeviceDirection::Output,
                    count,
                    presets: &state.presets,
                    marks: &[],
                };
                device_row(
                    ui, row, index, device, selected, list, palette, assets, response,
                );
            }
        });
        if state.platform == Platform::WINDOWS {
            rest_on_a_row(ui, &scrolled, next);
        }
    });

    // `keyPressed` moves the selected row while the list has keyboard focus
    // (`FxOutputPreference.cpp:339-351`). There is no invisible focus target here, so the gate is
    // simply "a row is selected", which is the same condition from the user's side.
    if let Some(index) = state.selected_device {
        let (up, down) = ui.input(|i| {
            (
                i.modifiers.shift && i.key_pressed(Key::ArrowUp),
                i.modifiers.shift && i.key_pressed(Key::ArrowDown),
            )
        });
        if up && state.can_move_up(index) {
            response.push(SettingsAction::MoveDeviceUp(index));
        }
        if down && state.can_move_down(index) {
            response.push(SettingsAction::MoveDeviceDown(index));
        }
    }
}

/// Where the list of outputs stands while somebody scrolls it and until it has come to rest.
#[derive(Debug, Clone, Copy)]
struct Scrolling {
    /// Where it rested before.
    from: f32,
    /// Where it stood in the last frame, or was put for this one.
    offset: f32,
    /// When it was last scrolled, by [`egui::InputState::time`].
    at: f64,
}

/// Once nobody has scrolled the list for [`SETTLE_AFTER`], it comes to rest with whole rows in view:
/// on the nearest one, but never back where it came from, so that the smallest turn of a smooth wheel
/// gets somewhere. `next` keeps where it goes with the next frame.
///
/// That somebody scrolls is seen by the list itself: it has used up the wheel's turn by now.
fn rest_on_a_row(ui: &Ui, scrolled: &egui::scroll_area::ScrollAreaOutput<()>, next: Id) {
    let id = next.with("scrolling");
    let (now, held) =
        ui.input(|input| (input.time, input.pointer.any_down() || input.any_touches()));
    let offset = scrolled.state.clamped_offset().y;
    let mut list = ui
        .data(|data| data.get_temp::<Scrolling>(id))
        .unwrap_or(Scrolling {
            from: offset,
            offset,
            at: f64::NEG_INFINITY,
        });
    if held || scrolled.state.velocity().y != 0.0 || (offset - list.offset).abs() > 0.01 {
        list.at = now;
    }
    list.offset = offset;
    let last = (scrolled.content_size.y - scrolled.inner_rect.height()).max(0.0);
    let row = device_row::HEIGHT;
    let mut rest = (offset / row).round() * row;
    if (rest - list.from).abs() < 0.01 && (offset - rest).abs() > 1.0 {
        rest += row.copysign(offset - rest);
    }
    let rest = rest.clamp(0.0, last);
    if (rest - offset).abs() < 0.01 {
        if now - list.at >= SETTLE_AFTER {
            list.from = offset;
        }
    } else if now - list.at < SETTLE_AFTER {
        let wait = std::time::Duration::from_secs_f64(SETTLE_AFTER);
        ui.ctx().request_repaint_after(wait);
    } else {
        let step = SETTLE_SPEED * ui.input(|input| input.stable_dt).min(0.05);
        list.offset += (rest - offset).clamp(-step, step);
        ui.data_mut(|data| data.insert_temp(next, list.offset));
        ui.ctx().request_repaint();
    }
    ui.data_mut(|data| data.insert_temp(id, list));
}

/// How long nobody has scrolled the list before it comes to rest, in seconds: more than a notch of the
/// wheel takes to play out.
const SETTLE_AFTER: f64 = 0.15;

/// How fast it goes then, in points a second.
const SETTLE_SPEED: f32 = 300.0;

/// Which of the two priority lists a row is drawn in: what its buttons and its combo ask for,
/// how many rows the list has, and the presets its combo offers — the speakers' `.fac` presets
/// on the Audio pane, the voice presets on the Microphone pane.
#[derive(Clone, Copy)]
struct RowList<'a> {
    direction: DeviceDirection,
    count: usize,
    presets: &'a [String],
    /// The devices with [`NO_APO_MARK`] after their name: their ids, and why.
    marks: &'a [(String, String)],
}

impl RowList<'_> {
    const fn move_up(self, row: usize) -> SettingsAction {
        match self.direction {
            DeviceDirection::Output => SettingsAction::MoveDeviceUp(row),
            DeviceDirection::Input => SettingsAction::MoveMicrophoneUp(row),
        }
    }

    const fn move_down(self, row: usize) -> SettingsAction {
        match self.direction {
            DeviceDirection::Output => SettingsAction::MoveDeviceDown(row),
            DeviceDirection::Input => SettingsAction::MoveMicrophoneDown(row),
        }
    }

    const fn remove(self, row: usize) -> SettingsAction {
        match self.direction {
            DeviceDirection::Output => SettingsAction::RemoveDevice(row),
            DeviceDirection::Input => SettingsAction::RemoveMicrophone(row),
        }
    }

    /// The id every widget of a row is salted from: the device's `node.name`, under the list's
    /// own key, so that an open popup stays with its device when the list reorders under it.
    fn row_id(self, device: &DevicePriority) -> Id {
        let list = match self.direction {
            DeviceDirection::Output => "fx_device_row",
            DeviceDirection::Input => "fx_microphone_row",
        };
        Id::unique(list).with(&device.id)
    }
}

/// One row of a priority list (`FxOutputPreference.cpp:104-195`): ▲ and ▼, the ranked name over
/// its rule, the preset combo, and the ✕ of a device that is not there. The Audio pane's rows are
/// 40 points tall and one of them can be selected; the Microphone pane's are shorter and never
/// are, and are otherwise the same row.
#[allow(clippy::too_many_arguments)]
fn device_row(
    ui: &mut Ui,
    row: Rect,
    index: usize,
    device: &DevicePriority,
    selected: bool,
    list: RowList<'_>,
    palette: Palette,
    assets: &mut AssetCache,
    response: &mut DialogResponse<SettingsAction>,
) {
    let id = list.row_id(device);
    let count = list.count;

    // The arrows swap to the accent-coloured "selected" artwork for the selected row, and hover
    // to it otherwise (`FxOutputPreference.cpp:148-155`).
    if index > 0 {
        let button = if selected {
            IconButton::new(FxImage::ArrowUpSelected)
        } else {
            IconButton::new(FxImage::ArrowUp).hover(FxImage::ArrowUpSelected)
        };
        if button
            .min_hit_size(device_row::BUTTON_WIDTH)
            .show(
                ui,
                up_button_rect(row, index, count),
                palette,
                assets,
                id.with("up"),
            )
            .clicked()
        {
            response.push(list.move_up(index));
        }
    }
    if index + 1 < count {
        let button = if selected {
            IconButton::new(FxImage::ArrowDownSelected)
        } else {
            IconButton::new(FxImage::ArrowDown).hover(FxImage::ArrowDownSelected)
        };
        if button
            .min_hit_size(device_row::BUTTON_WIDTH)
            .show(
                ui,
                down_button_rect(row, index, count),
                palette,
                assets,
                id.with("down"),
            )
            .clicked()
        {
            response.push(list.move_down(index));
        }
    }
    // The ✕ only exists for an entry whose device is not there any anymore
    // (`FxOutputPreference.cpp:130`).
    if !device.present
        && IconButton::new(FxImage::RemoveButton)
            .min_hit_size(device_row::BUTTON_WIDTH)
            .show(
                ui,
                remove_button_rect(row),
                palette,
                assets,
                id.with("remove"),
            )
            .clicked()
    {
        response.push(list.remove(index));
    }

    let name = device_name_rect(row);
    let colour = if device.connected {
        palette.color(FxColor::DefaultText)
    } else {
        palette.color(FxColor::HintText)
    };
    let mark = list.marks.iter().find(|(marked, _)| *marked == device.id);
    let mut text = name;
    if let Some((_, why)) = mark {
        // At the end of the name's room, so that a long name is cut and not the mark.
        let drawn = draw_truncated(
            ui.painter(),
            &tr(NO_APO_MARK),
            small_font(),
            palette.color(FxColor::HintText),
            Rect::from_min_max(pos2(name.center().x, name.top()), name.max),
            Align2::RIGHT_CENTER,
        );
        text.max.x = drawn.left() - device_row::MARGIN;
        ui.interact(name, id.with("no-apo"), Sense::hover())
            .on_hover_text(why);
    }
    draw_truncated(
        ui.painter(),
        &device.label(index),
        normal_font(),
        colour,
        text,
        Align2::LEFT_CENTER,
    );

    // `drawLine(x, bottom - 0.5, right, bottom - 1.0)` gives the selected row's rule a half-point
    // slope (`FxOutputPreference.cpp:188`). Drawn flat.
    let (thickness, rule) = if selected {
        (
            device_row::SELECTED_SEPARATOR_THICKNESS,
            palette.color(FxColor::SelectedRowOutline),
        )
    } else {
        (
            device_row::SEPARATOR_THICKNESS,
            palette.color(FxColor::RowOutline),
        )
    };
    ui.painter().hline(
        name.left()..=name.right(),
        name.bottom() - 0.5,
        Stroke::new(thickness, rule),
    );

    let (_, picked) = FxComboBox::new(list.presets, device.preset)
        .placeholder(&tr("Select preset"))
        .show(
            ui,
            preset_combo_rect(row),
            palette,
            assets,
            id.with("preset"),
        );
    if let Some(preset) = picked.and_then(|picked| list.presets.get(picked)) {
        response.push(SettingsAction::SetDevicePreset {
            direction: list.direction,
            device: index,
            preset: preset.clone(),
        });
    }

    // The combo's own outline is the row's selection marker: full strength when selected, half
    // when not (`FxOutputPreference.cpp:150`, `:156`).
    let outline = if selected {
        palette.color(FxColor::SelectedRowOutline)
    } else {
        palette.color_alpha(FxColor::RowOutline, device_row::UNSELECTED_OUTLINE_ALPHA)
    };
    ui.painter().rect_stroke(
        preset_combo_rect(row),
        CornerRadius::same(
            crate::widgets::combo::corner_radius(preset_combo_rect(row).height()) as u8,
        ),
        Stroke::new(1.0, outline),
        StrokeKind::Inside,
    );
}

// =============================================================================================
// General pane (`docs/spec/06-dialogs.md` §1.8)
// =============================================================================================

/// General-pane geometry (`FxSettingsDialog.h:137-143`, `.cpp:420-448`).
pub mod general {
    use super::X_MARGIN;

    /// `LANGUAGE_SWITCH_Y`.
    pub const LANGUAGE_Y: f32 = 50.0;
    /// `FxLanguage`'s own size (`FxLanguage.cpp:40-48`).
    /// The original's switch is 180 wide (`FxLanguage.h:31`); CrossFX's first entry names the
    /// language it resolves to ("System language · Русский"), which needs the room.
    pub const LANGUAGE_WIDTH: f32 = 300.0;
    pub const LANGUAGE_HEIGHT: f32 = 30.0;
    /// `TOGGLE_BUTTON_HEIGHT`.
    pub const TOGGLE_HEIGHT: f32 = 30.0;
    /// Gap from the language switch to the first checkbox (`FxSettingsDialog.cpp:426`).
    pub const GAP_AFTER_LANGUAGE: f32 = 20.0;
    /// Gap from "Launch on system startup" to the next checkbox — twenty, not ten
    /// (`FxSettingsDialog.cpp:430`).
    pub const GAP_AFTER_LAUNCH: f32 = 20.0;
    /// Gap between the remaining checkboxes (`FxSettingsDialog.cpp:436`, `:439`).
    pub const GAP_BETWEEN_TOGGLES: f32 = 10.0;
    /// `HOTKEY_LABEL_X = X_MARGIN + 25`.
    pub const HOTKEY_X: f32 = X_MARGIN + 25.0;
    /// `HOTKEY_LABEL_HEIGHT`.
    pub const HOTKEY_ROW_HEIGHT: f32 = 20.0;
    /// `HOTKEY_LABEL_HEIGHT + 10` (`FxSettingsDialog.cpp:446`).
    pub const HOTKEY_PITCH: f32 = HOTKEY_ROW_HEIGHT + 10.0;
    /// The pitch under a note, which leaves the sixth row, the next speed mode's, less room.
    pub const HOTKEY_PITCH_UNDER_NOTE: f32 = HOTKEY_ROW_HEIGHT + 7.0;
    /// The chord's box on Windows reaches this far above and below its row.
    pub const HOTKEY_BOX_OUTSET: f32 = 3.0;
    /// The line under a row that says why a chord was not taken.
    pub const HOTKEY_PROBLEM_HEIGHT: f32 = 20.0;
    /// `FxHotkeyLabel::HOTKEY_LABEL_WIDTH` — the command's name column
    /// (`FxHotkeyLabel.h:56`, `.cpp:34-43`).
    /// The original's 170 (`FxHotkeyLabel.cpp:56`) plus the chord column it no longer needs: on
    /// Wayland the binding lives in the compositor, so the row shows the command to bind instead.
    pub const HOTKEY_NAME_WIDTH: f32 = 200.0;
    /// A one-point gutter, as in `.withX(171)`.
    /// The original's columns touch (`FxHotkeyLabel.cpp:56-60`); a translated command name
    /// runs right up to the command line without a gutter, so CrossFX keeps ten points clear.
    pub const HOTKEY_GUTTER: f32 = 10.0;
    /// Height of the note above the command table: three lines of the small font.
    pub const NOTE_HEIGHT: f32 = 54.0;
    /// Height of the note above the portal's rows: two lines.
    pub const PORTAL_NOTE_HEIGHT: f32 = 38.0;
    /// The "Interface font" row: the checkboxes' height, in the slot under them that the
    /// original's fourth, "Disable keyboard shortcuts", had.
    pub const FONT_ROW_HEIGHT: f32 = TOGGLE_HEIGHT;
    /// Its stepper: the Microphone pane's.
    pub const FONT_STEPPER_WIDTH: f32 = 200.0;
    /// Between its caption and its stepper, as on the Microphone pane.
    pub const FONT_LABEL_GAP: f32 = 10.0;
    /// Between the row and the lines under it, and between those lines.
    pub const FONT_LINE_GAP: f32 = 5.0;
    /// "Buy Gilroy" and "Add Gilroy files…": a line of the reset button's height each…
    pub const FONT_BUTTON_HEIGHT: f32 = 24.0;
    /// …side by side, this far apart.
    pub const FONT_BUTTON_GAP: f32 = 10.0;
    /// Between the font's row, or the lines under it, and the shortcuts' heading.
    pub const GAP_BEFORE_SHORTCUTS: f32 = 5.0;
    /// Kept clear under the last row.
    pub const BOTTOM_MARGIN: f32 = 4.0;
    /// When what the pane holds is taller than the pane, everything from here down scrolls: the
    /// pane's title stays.
    pub const SCROLL_TOP: f32 = 40.0;
}

/// The caption of the face option.
pub const INTERFACE_FONT: &str = "Interface font";
/// Under it, with Gilroy chosen and none found: what Gilroy is — the original FxSound's look, and
/// a typeface sold by its designer — and what to do about it.
pub const GILROY_EXPLAINED: &str = "Gilroy, the font of the original FxSound, is Radomir Tinkov's \
commercial typeface, so CrossFX cannot include it. You can buy a licence and add its files here.";
/// The same, with some of Gilroy found and not all three faces.
pub const GILROY_INCOMPLETE: &str = "Some of Gilroy is missing: add its Regular, SemiBold (or \
Medium) and Bold files.";
/// The button that opens [`GILROY_STORE`].
pub const BUY_GILROY: &str = "Buy Gilroy";
/// The button that opens the file picker.
pub const ADD_GILROY_FILES: &str = "Add Gilroy files…";
/// The note by the option whenever Gilroy is chosen: whose files they are.
pub const GILROY_LICENCE: &str = "The files are used only on this computer, and your licence has \
to allow it.";
/// With a Gilroy found that lacks letters of the language in force.
pub const GILROY_LACKS_LETTERS: &str = "Gilroy lacks letters of this language, so Manrope is \
used.";
/// With Manrope chosen, a Gilroy found and the original look on: `%s` is the mode's name, which
/// each language puts in its own quotation marks.
pub const ORIGINAL_LOOK_USES_GILROY: &str = "“%s” uses Gilroy while it is on.";
/// Files the user picked that were not added — not a Gilroy face the window uses, or not
/// readable: `%s` is their names.
pub const GILROY_LEFT_OUT: &str =
    "Not added: %s. CrossFX uses Gilroy Regular, Medium, SemiBold and Bold.";
/// The files could not be copied into CrossFX's folder.
pub const GILROY_NOT_COPIED: &str = "The Gilroy files could not be copied.";
/// The file picker could not be opened.
pub const NO_FILE_PICKER: &str = "Could not open the file picker";
/// The store's page could not be opened.
pub const NO_BROWSER: &str = "Could not open the link";

/// `"Launch on system startup"` (`FxSettingsDialog.cpp:337`).
pub const LAUNCH_ON_STARTUP: &str = "Launch on system startup";
/// `"Hide help tips for audio controls"` (`FxSettingsDialog.cpp:338`).
pub const HIDE_HELP_TIPS: &str = "Hide help tips for audio controls";
/// `"Hide notifications"` (`FxSettingsDialog.cpp:339`).
pub const HIDE_NOTIFICATIONS: &str = "Hide notifications";

/// `(20, 50, 180, 30)`.
#[must_use]
pub fn language_rect(pane: Rect) -> Rect {
    Rect::from_min_size(
        pos2(pane.left() + X_MARGIN, pane.top() + general::LANGUAGE_Y),
        vec2(general::LANGUAGE_WIDTH, general::LANGUAGE_HEIGHT),
    )
}

/// The three checkboxes: `(20, 100, …)`, `(20, 150, …)`, `(20, 190, …)`.
///
/// The gaps are not uniform — twenty below the language switch, twenty below
/// "Launch on system startup", ten between the rest (`FxSettingsDialog.cpp:426-439`). These are
/// the y values the original only ever reaches with `launch_toggle_` visible, which it is there
/// only on Windows 7; here it always is.
#[must_use]
pub fn toggle_rect(pane: Rect, index: usize) -> Rect {
    let mut top = language_rect(pane).bottom() + general::GAP_AFTER_LANGUAGE;
    for previous in 0..index {
        top += general::TOGGLE_HEIGHT
            + if previous == 0 {
                general::GAP_AFTER_LAUNCH
            } else {
                general::GAP_BETWEEN_TOGGLES
            };
    }
    Rect::from_min_size(
        pos2(pane.left() + X_MARGIN, top),
        vec2(pane.width() - X_MARGIN, general::TOGGLE_HEIGHT),
    )
}

/// The "Interface font" row: the caption and its stepper, in the slot the original's fourth
/// checkbox, "Disable keyboard shortcuts", had — ten points under the third
/// (`FxSettingsDialog.cpp:438-440`), as wide as the Microphone pane's rows.
#[must_use]
pub fn font_row_rect(pane: Rect) -> Rect {
    let last = toggle_rect(pane, 2);
    Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            last.bottom() + general::GAP_BETWEEN_TOGGLES,
        ),
        vec2(pane.width() - X_MARGIN * 2.0, general::FONT_ROW_HEIGHT),
    )
}

/// The face's stepper, flush with the row's right end.
#[must_use]
pub fn font_stepper_rect(pane: Rect) -> Rect {
    let row = font_row_rect(pane);
    Rect::from_min_size(
        pos2(row.right() - general::FONT_STEPPER_WIDTH, row.top()),
        vec2(general::FONT_STEPPER_WIDTH, row.height()),
    )
}

/// "Interface font", from the margin to a gap short of the stepper.
#[must_use]
pub fn font_caption_rect(pane: Rect) -> Rect {
    let row = font_row_rect(pane);
    Rect::from_min_max(
        row.min,
        pos2(
            font_stepper_rect(pane).left() - general::FONT_LABEL_GAP,
            row.bottom(),
        ),
    )
}

/// Where the General pane puts what follows the font's row, for `font_lines` points of lines and
/// buttons under that row ([`font_lines`]) and what `hotkeys` shows.
///
/// The shortcuts start five points under them. On Linux a note stands between their heading and
/// their rows, and at the right end of the heading's row the link to the example configuration, or
/// the portal's button; on Windows there is neither, and a row whose chord was not taken has a line
/// of its own under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeneralLayout {
    /// The lines and buttons under the font's row.
    pub font_lines: Rect,
    /// The shortcut table's heading, its row as wide as the pane allows.
    pub hotkey_title: Rect,
    /// The note under the heading: who owns the keys.
    pub hotkey_note: Option<Rect>,
    /// The rows: `(45, …, paneWidth - 45, 20)`, thirty apart (`FxSettingsDialog.cpp:442-447`).
    pub hotkey_rows: [Rect; HotkeyCommand::COUNT],
    /// The bottom of the last row, and of the line under it.
    hotkeys_bottom: f32,
}

impl GeneralLayout {
    #[must_use]
    pub fn new(pane: Rect, font_lines: f32, hotkeys: &HotkeyPane) -> Self {
        let row = font_row_rect(pane);
        let lines = Rect::from_min_size(
            pos2(
                row.left(),
                row.bottom()
                    + if font_lines > 0.0 {
                        general::FONT_LINE_GAP
                    } else {
                        0.0
                    },
            ),
            vec2(row.width(), font_lines.max(0.0)),
        );
        let hotkey_title = Rect::from_min_size(
            pos2(
                pane.left() + X_MARGIN,
                lines.bottom() + general::GAP_BEFORE_SHORTCUTS,
            ),
            vec2(pane.width() - X_MARGIN * 2.0, general::HOTKEY_ROW_HEIGHT),
        );
        // As wide as the original's rows, to the pane's edge.
        let hotkey_note = hotkeys.note().map(|(_, height)| {
            Rect::from_min_size(
                pos2(hotkey_title.left(), hotkey_title.bottom() + 5.0),
                vec2(pane.width() - X_MARGIN, height),
            )
        });
        let pitch = if hotkey_note.is_some() {
            general::HOTKEY_PITCH_UNDER_NOTE
        } else {
            general::HOTKEY_PITCH
        };
        let mut top = hotkey_note.unwrap_or(hotkey_title).bottom() + 5.0;
        let mut hotkeys_bottom = top;
        let hotkey_rows = HotkeyCommand::ALL.map(|command| {
            let row = Rect::from_min_size(
                pos2(pane.left() + general::HOTKEY_X, top),
                vec2(pane.width() - general::HOTKEY_X, general::HOTKEY_ROW_HEIGHT),
            );
            let line = if hotkeys.has_problem(command) {
                general::HOTKEY_PROBLEM_HEIGHT
            } else {
                0.0
            };
            hotkeys_bottom = row.bottom() + line;
            top += pitch + line;
            row
        });
        Self {
            font_lines: lines,
            hotkey_title,
            hotkey_note,
            hotkey_rows,
            hotkeys_bottom,
        }
    }

    /// The bottom of the last row, and of the line under it.
    #[must_use]
    pub const fn bottom(&self) -> f32 {
        self.hotkeys_bottom
    }
}

/// One line, or a few, under the "Interface font" row ([`font_lines`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontLine {
    /// Text in the small font, wrapped to the row; `note` sets it in the hint colour.
    Text { text: String, note: bool },
    /// "Buy Gilroy" and "Add Gilroy files…", side by side.
    Buttons,
}

/// What stands under the "Interface font" row, top to bottom: nothing for Manrope as it is; for
/// Gilroy chosen and found, the note on whose the files are; for Gilroy chosen and not found, what
/// Gilroy is, the two buttons and the note. And what the last action came to, when it went wrong.
#[must_use]
pub fn font_lines(state: &SettingsState) -> Vec<FontLine> {
    let text = |text: String| FontLine::Text { text, note: false };
    let note = || FontLine::Text {
        text: tr(GILROY_LICENCE),
        note: true,
    };
    let pane = &state.font;
    let original_look = state.settings.windows_parity.offered_or_below().interface();
    let mut lines = match (state.settings.interface_font, pane.gilroy) {
        (InterfaceFont::Gilroy, GilroyFound::Whole) if pane.lacks_letters => {
            vec![text(tr(GILROY_LACKS_LETTERS)), note()]
        }
        (InterfaceFont::Gilroy, GilroyFound::Whole) => vec![note()],
        (InterfaceFont::Gilroy, GilroyFound::None) => {
            vec![text(tr(GILROY_EXPLAINED)), FontLine::Buttons, note()]
        }
        (InterfaceFont::Gilroy, GilroyFound::Incomplete) => {
            vec![text(tr(GILROY_INCOMPLETE)), FontLine::Buttons, note()]
        }
        // The original look sets the window in a Gilroy that is there, whatever was chosen.
        (InterfaceFont::Manrope, GilroyFound::Whole) if original_look && !pane.lacks_letters => {
            let mode = parity_title();
            vec![text(i18n::tr_args(ORIGINAL_LOOK_USES_GILROY, &[&mode]))]
        }
        (InterfaceFont::Manrope, _) => Vec::new(),
    };
    if let Some(message) = &pane.message {
        lines.push(text(match message {
            FontMessage::LeftOut(names) => i18n::tr_args(GILROY_LEFT_OUT, &[&names.join(", ")]),
            FontMessage::NotCopied => tr(GILROY_NOT_COPIED),
            FontMessage::NoPicker => tr(NO_FILE_PICKER),
            FontMessage::NoBrowser => tr(NO_BROWSER),
        }));
    }
    lines
}

/// How tall `line` is in a row `width` wide.
fn font_line_height(ctx: &Context, line: &FontLine, width: f32) -> f32 {
    match line {
        FontLine::Text { text, .. } => ctx.fonts_mut(|fonts| {
            fonts
                .layout(text.clone(), small_font(), Color32::PLACEHOLDER, width)
                .size()
                .y
        }),
        FontLine::Buttons => general::FONT_BUTTON_HEIGHT,
    }
}

/// How tall `lines` stand, one under the other.
#[must_use]
pub fn font_lines_height(ctx: &Context, lines: &[FontLine], width: f32) -> f32 {
    let gaps = lines.len().saturating_sub(1) as f32 * general::FONT_LINE_GAP;
    lines
        .iter()
        .map(|line| font_line_height(ctx, line, width))
        .sum::<f32>()
        + gaps
}

/// "Buy Gilroy" and "Add Gilroy files…" in `row`, `labels` being the two as translated: each as
/// wide as its label and a button's height more (`getBestWidthForHeight`), no narrower than a
/// third of the row and no wider than half of it less the gap.
#[must_use]
pub fn gilroy_button_rects(ctx: &Context, row: Rect, labels: [&str; 2]) -> [Rect; 2] {
    let widest = (row.width() - general::FONT_BUTTON_GAP) / 2.0;
    let narrowest = (row.width() / 3.0).min(widest);
    let mut left = row.left();
    labels.map(|label| {
        let text = ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
                .size()
                .x
        });
        let width = (text + general::FONT_BUTTON_HEIGHT).clamp(narrowest, widest);
        let rect = Rect::from_min_size(
            pos2(left, row.top()),
            vec2(width, general::FONT_BUTTON_HEIGHT),
        );
        left = rect.right() + general::FONT_BUTTON_GAP;
        rect
    })
}

#[allow(clippy::too_many_arguments)]
fn general_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let lines = font_lines(state);
    let height = font_lines_height(ui.ctx(), &lines, font_row_rect(pane).width());
    let needed = GeneralLayout::new(pane, height, &state.hotkeys).bottom() + general::BOTTOM_MARGIN;
    if needed <= pane.bottom() {
        general_contents(
            ui, pane, &lines, height, state, palette, assets, id, response,
        );
        return;
    }
    // Taller than the pane — Gilroy explained under the font's row, or a long translation —
    // everything under the title scrolls, rather than anything being cut off.
    let viewport = Rect::from_min_max(
        pos2(pane.left(), pane.top() + general::SCROLL_TOP),
        pane.max,
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(viewport)
            .id_salt(id.with("general")),
        |ui| {
            // The bar stays up, thin and over the pane's margin: without it, a row cut at the
            // pane's edge would be all that said there is more under it.
            ui.style_mut().spacing.scroll = egui::style::ScrollStyle::thin();
            egui::ScrollArea::vertical()
                .id_salt(id.with("general-scroll"))
                .auto_shrink([false, false])
                .max_height(viewport.height())
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show_viewport(ui, |ui, visible| {
                    ui.set_min_size(vec2(viewport.width(), needed - viewport.top()));
                    // egui keeps the bar's room out of the content's clip; the bar floats over
                    // the pane's margin instead, and the note under the shortcuts' heading, which
                    // wraps to the pane's edge, keeps its last point.
                    ui.set_clip_rect(ui.clip_rect().with_max_x(pane.right()));
                    let scrolled = pane.translate(vec2(0.0, -visible.min.y));
                    general_contents(
                        ui, scrolled, &lines, height, state, palette, assets, id, response,
                    );
                });
        },
    );
}

/// Everything the General pane draws, laid out in `pane` — the pane itself, or a copy of it
/// moved up by as far as the pane is scrolled.
#[allow(clippy::too_many_arguments)]
fn general_contents(
    ui: &mut Ui,
    pane: Rect,
    lines: &[FontLine],
    lines_height: f32,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let layout = GeneralLayout::new(pane, lines_height, &state.hotkeys);
    let choice = LanguageChoice::current(&state.settings);
    if let Some(next) = language_list(
        ui,
        language_rect(pane),
        choice,
        state.settings.windows_parity.offered_or_below(),
        palette,
        assets,
        id.with("language"),
    ) {
        response.push(SettingsAction::SetLanguage(next.setting()));
    }

    let toggles = [
        (
            tr(LAUNCH_ON_STARTUP),
            state.launch_on_startup,
            SettingsAction::SetLaunchOnStartup(!state.launch_on_startup),
        ),
        (
            tr(HIDE_HELP_TIPS),
            state.settings.hide_help_tooltips,
            SettingsAction::SetHideHelpTips(!state.settings.hide_help_tooltips),
        ),
        (
            tr(HIDE_NOTIFICATIONS),
            state.settings.hide_notifications,
            SettingsAction::SetHideNotifications(!state.settings.hide_notifications),
        ),
    ];
    for (index, (label, checked, action)) in toggles.into_iter().enumerate() {
        if toggle(
            ui,
            toggle_rect(pane, index),
            &label,
            checked,
            true,
            palette,
            id.with(("toggle", index)),
        ) {
            response.push(action);
        }
    }

    interface_font(
        ui, pane, &layout, lines, state, palette, assets, id, response,
    );

    hotkey_block(ui, &layout, &state.hotkeys, palette, id, response);
}

/// "Keyboard shortcuts": the heading and what ends its row, the note, and the rows.
fn hotkey_block(
    ui: &mut Ui,
    layout: &GeneralLayout,
    hotkeys: &HotkeyPane,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    // What ends the heading's row; the heading has what is left of it.
    let row = layout.hotkey_title;
    let mut title = row;
    match hotkeys {
        HotkeyPane::Commands => {
            let placed = super::link_in(
                ui,
                row,
                HOTKEY_EXAMPLE_FILE,
                small_font(),
                palette,
                Align2::RIGHT_CENTER,
                id.with("hotkey-example"),
            );
            if placed.clicked() {
                response.push(SettingsAction::ShowHotkeyExample);
            }
            title.set_right(placed.rect.left() - general::HOTKEY_GUTTER);
        }
        HotkeyPane::Portal { asking, .. } => {
            let button = Rect::from_min_max(
                pos2(row.center().x, row.top() - general::HOTKEY_BOX_OUTSET),
                pos2(row.right(), row.bottom() + general::HOTKEY_BOX_OUTSET),
            );
            if TextButton::new(&tr(HOTKEY_SET_UP))
                .enabled(!asking)
                .show(ui, button, palette, id.with("hotkey-set-up"))
                .clicked()
            {
                response.push(SettingsAction::SetUpHotkeys);
            }
            title.set_right(button.left() - general::HOTKEY_GUTTER);
        }
        HotkeyPane::Editors { recording, .. } if recording.is_some() => {
            let hint = Rect::from_min_max(pos2(row.center().x, row.top()), row.max);
            draw_fitted(
                ui.painter(),
                &tr(HOTKEY_KEYS),
                small_font(),
                palette.color(FxColor::HintText),
                hint,
                Align2::RIGHT_CENTER,
            );
            title.set_right(hint.left() - general::HOTKEY_GUTTER);
        }
        HotkeyPane::Editors { .. } => {}
    }
    draw_fitted(
        ui.painter(),
        &tr(HOTKEY_TITLE),
        normal_font(),
        palette.color(FxColor::HighlightedText),
        title,
        Align2::LEFT_CENTER,
    );
    if let (Some(rect), Some((note, _))) = (layout.hotkey_note, hotkeys.note()) {
        draw_wrapped(
            ui.painter(),
            &tr(note),
            small_font(),
            palette.color(FxColor::DefaultText),
            rect,
        );
    }

    let names = hotkey_name_font(ui.ctx());
    for (row, command) in layout.hotkey_rows.into_iter().zip(HotkeyCommand::ALL) {
        let value = hotkey_row(ui, row, command, &names, palette);
        match hotkeys {
            HotkeyPane::Editors { rows, recording } => {
                let shown = &rows[command as usize];
                let recording = *recording == Some(command);
                if hotkey_editor(ui, value, shown, recording, command, palette, id) {
                    response.push(SettingsAction::RecordHotkey(command));
                }
                if let Some(problem) = &shown.problem {
                    draw_fitted(
                        ui.painter(),
                        &problem.line(),
                        small_font(),
                        palette.color(FxColor::HighlightedText),
                        Rect::from_min_max(
                            pos2(row.left(), row.bottom() + general::HOTKEY_BOX_OUTSET),
                            pos2(value.right(), row.bottom() + general::HOTKEY_PROBLEM_HEIGHT),
                        ),
                        Align2::LEFT_CENTER,
                    );
                }
            }
            HotkeyPane::Commands => {
                draw_truncated(
                    ui.painter(),
                    command.command_line(),
                    small_font(),
                    palette.color(FxColor::DefaultText),
                    value,
                    Align2::LEFT_CENTER,
                );
            }
            HotkeyPane::Portal { triggers, .. } => {
                let trigger = triggers[command as usize]
                    .clone()
                    .unwrap_or_else(|| tr(HOTKEY_NOT_SET));
                draw_fitted(
                    ui.painter(),
                    &trigger,
                    small_font(),
                    palette.color(FxColor::DefaultText),
                    value,
                    Align2::LEFT_CENTER,
                );
            }
        }
    }
}

/// "Interface font": its caption and stepper, and what stands under them ([`font_lines`]).
#[allow(clippy::too_many_arguments)]
fn interface_font(
    ui: &mut Ui,
    pane: Rect,
    layout: &GeneralLayout,
    lines: &[FontLine],
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    super::draw_fitted(
        ui.painter(),
        &tr(INTERFACE_FONT),
        normal_font(),
        palette.color(FxColor::HighlightedText),
        font_caption_rect(pane),
        Align2::LEFT_CENTER,
    );
    let chosen = state.settings.interface_font;
    // A face's own name, never translated.
    if let Some(steps) = stepper(
        ui,
        font_stepper_rect(pane),
        chosen.name(),
        palette,
        assets,
        id.with("interface-font"),
    ) {
        response.push(SettingsAction::Font(FontAction::Choose(cycle(
            &InterfaceFont::ALL,
            chosen,
            steps,
        ))));
    }

    let width = layout.font_lines.width();
    let mut top = layout.font_lines.top();
    for line in lines {
        let height = font_line_height(ui.ctx(), line, width);
        let rect = Rect::from_min_size(pos2(layout.font_lines.left(), top), vec2(width, height));
        match line {
            FontLine::Text { text, note } => {
                let colour = if *note {
                    palette.color(FxColor::HintText)
                } else {
                    palette.color(FxColor::DefaultText)
                };
                draw_wrapped(ui.painter(), text, small_font(), colour, rect);
            }
            FontLine::Buttons => {
                let (buy_label, add_label) = (tr(BUY_GILROY), tr(ADD_GILROY_FILES));
                let [buy, add] = gilroy_button_rects(ui.ctx(), rect, [&buy_label, &add_label]);
                if TextButton::new(&buy_label)
                    .show(ui, buy, palette, id.with("buy-gilroy"))
                    .clicked()
                {
                    response.push(SettingsAction::Font(FontAction::Buy));
                }
                if TextButton::new(&add_label)
                    .show(ui, add, palette, id.with("add-gilroy"))
                    .clicked()
                {
                    response.push(SettingsAction::Font(FontAction::AddFiles));
                }
            }
        }
        top = rect.bottom() + general::FONT_LINE_GAP;
    }
}

/// The font the hotkey table's names are set in: the small font, or the size down to
/// [`super::MIN_FIT_SCALE`] of it the longest name needs to fit its column — one size for the
/// five, so the column reads as one. Russian "Использовать предыдущий шаблон" and German
/// "Vorherige Voreinstellung verwenden" were cut at the small font's size (E6b).
#[must_use]
pub fn hotkey_name_font(ctx: &Context) -> egui::FontId {
    let names = HotkeyCommand::ALL.map(|command| tr(command.label()));
    hotkey_names_font(ctx, &names)
}

/// [`hotkey_name_font`] for these five names.
fn hotkey_names_font(ctx: &Context, names: &[String]) -> egui::FontId {
    names
        .iter()
        .map(|name| super::fitted_font(ctx, name, small_font(), general::HOTKEY_NAME_WIDTH))
        .min_by(|a, b| a.size.total_cmp(&b.size))
        .unwrap_or_else(small_font)
}

/// A row's name column; returns the place for what stands beside it: the command to bind, the
/// desktop's trigger, or the chord's box.
fn hotkey_row(
    ui: &Ui,
    rect: Rect,
    command: HotkeyCommand,
    name_font: &egui::FontId,
    palette: Palette,
) -> Rect {
    let name = Rect::from_min_size(rect.min, vec2(general::HOTKEY_NAME_WIDTH, rect.height()));
    draw_truncated(
        ui.painter(),
        &tr(command.label()),
        name_font.clone(),
        palette.color(FxColor::DefaultText),
        name,
        Align2::LEFT_CENTER,
    );
    Rect::from_min_max(
        pos2(name.right() + general::HOTKEY_GUTTER, rect.top()),
        pos2(rect.right() - X_MARGIN, rect.bottom()),
    )
}

/// A row's box with its chord, `FxHotkeyEditor`'s rounded border (`FxHotkeyLabel.cpp:56-222`) and
/// all: a click, or Enter or Space with the focus in it, records. True when pressed.
fn hotkey_editor(
    ui: &mut Ui,
    rect: Rect,
    row: &HotkeyRow,
    recording: bool,
    command: HotkeyCommand,
    palette: Palette,
    id: Id,
) -> bool {
    let field = rect.expand2(vec2(0.0, general::HOTKEY_BOX_OUTSET));
    let placed = ui.interact(field, id.with(("hotkey", command)), Sense::click());
    let text = if recording {
        tr(HOTKEY_PRESS)
    } else {
        row.chord.clone().unwrap_or_else(|| tr(HOTKEY_NOT_SET))
    };
    placed.widget_info(|| {
        let name = format!("{}: {text}", tr(command.label()));
        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
    });
    let corner = CornerRadius::same(5);
    ui.painter()
        .rect_filled(field, corner, palette.color(FxColor::ControlBackground));
    if recording || placed.has_focus() {
        ui.painter().rect_stroke(
            field,
            corner,
            Stroke::new(
                if recording { 2.0 } else { 1.0 },
                palette.color(FxColor::HighlightedText),
            ),
            StrokeKind::Inside,
        );
    }
    let colour = if recording || row.chord.is_none() {
        FxColor::HintText
    } else {
        FxColor::DefaultText
    };
    draw_fitted(
        ui.painter(),
        &text,
        small_font(),
        palette.color(colour),
        field.shrink2(vec2(8.0, 0.0)),
        Align2::CENTER_CENTER,
    );
    if placed.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    placed.clicked()
}

/// The languages, each under its own name ([`LanguageChoice::all_at`]), in a drop-down where the
/// original's `FxLanguage` stands. Returns the entry the user picked, if it is another.
fn language_list(
    ui: &mut Ui,
    rect: Rect,
    choice: LanguageChoice,
    level: WindowsParity,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
) -> Option<LanguageChoice> {
    let all = LanguageChoice::all_at(level);
    let items: Vec<String> = all.iter().map(|entry| entry.label()).collect();
    let selected = all.iter().position(|entry| *entry == choice);
    let (_, picked) = FxComboBox::new(&items, selected)
        .separator_before(Some(1))
        .keyboard(true)
        .show(ui, rect, palette, assets, id);
    picked
        .filter(|&picked| Some(picked) != selected)
        .map(|picked| all[picked])
}

/// The box of the original's `FxLanguage` (`FxLanguage.h:29-38`, `.cpp:40-111`), for any short
/// list: ‹ and › either side of the current value.
/// Returns `-1` or `+1` when an arrow was pressed; the caller decides what that moves to, and
/// every caller wraps, so neither arrow is ever disabled.
fn stepper(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
) -> Option<isize> {
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(5),
        palette.color(FxColor::ControlBackground),
    );

    let arrow = |index: f32| {
        Rect::from_min_size(
            pos2(
                rect.left()
                    + if index < 0.0 {
                        10.0
                    } else {
                        rect.width() - 14.0 - 10.0
                    },
                rect.top() + 4.0,
            ),
            vec2(14.0, 22.0),
        )
    };
    let prev = IconButton::new(FxImage::ArrowPrev)
        .disabled_image(FxImage::ArrowPrevBW)
        .show(ui, arrow(-1.0), palette, assets, id.with("prev"))
        .clicked();
    let next = IconButton::new(FxImage::ArrowNext)
        .disabled_image(FxImage::ArrowNextBW)
        .show(ui, arrow(1.0), palette, assets, id.with("next"))
        .clicked();

    draw_truncated(
        ui.painter(),
        label,
        normal_font(),
        palette.color(FxColor::DefaultText),
        stepper_label_rect(rect),
        Align2::CENTER_CENTER,
    );

    match (prev, next) {
        (true, _) => Some(-1),
        (_, true) => Some(1),
        _ => None,
    }
}

/// Where a stepper's value is written: between the two arrows, as `FxLanguage` writes it.
#[must_use]
pub fn stepper_label_rect(rect: Rect) -> Rect {
    Rect::from_min_size(
        pos2(rect.left() + 24.0, rect.top() + 4.0),
        vec2(rect.width() - 48.0, 22.0),
    )
}

/// The value `steps` away from `current` in `all`, wrapping in both directions — what every
/// stepper in this window does with an arrow press. A `current` not in the list steps from the
/// first entry.
#[must_use]
pub fn cycle<T: Copy + PartialEq>(all: &[T], current: T, steps: isize) -> T {
    let count = all.len() as isize;
    let at = all.iter().position(|v| *v == current).unwrap_or(0) as isize;
    all[(at + steps).rem_euclid(count) as usize]
}

// =============================================================================================
// Microphone pane (0.4.0 design §1.4, §7, §8)
// =============================================================================================

/// Microphone-pane geometry. The original has no such pane, so these numbers are CrossFX's,
/// chosen from the other three panes' own: rows start at the same `y = 50`, a stepper is the
/// language switch's 30 points tall, the checkbox is `TOGGLE_BUTTON_HEIGHT`, and the button is the
/// reset button's shape. Everything is ten points apart — the steppers' own gap, and the General
/// pane's between its checkboxes — which is what leaves room under the calibration line for four
/// rows of the microphones' priority list, each with its preset combo. On Windows, whose pane has
/// the «Источник эха» row more, the grid is five points apart (`COMPACT_GAP`), so that the four
/// rows stay (`microphone_gap`).
pub mod microphone {
    /// y of the first row, as in every other pane.
    pub const FIRST_ROW_Y: f32 = 50.0;
    /// A stepper row: `FxLanguage`'s height…
    pub const ROW_HEIGHT: f32 = 30.0;
    /// …ten points apart, the General pane's gap between checkboxes.
    pub const ROW_PITCH: f32 = ROW_HEIGHT + 10.0;
    /// The stepper's width: `FxLanguage`'s 180 (`FxLanguage.h:31`) and twenty more, so that
    /// "Linked stereo" and its translations fit between the arrows.
    pub const STEPPER_WIDTH: f32 = 200.0;
    /// Between a row's caption and its stepper.
    pub const LABEL_GAP: f32 = 10.0;
    /// The four stepper rows: noise suppression, denoiser channels, de-esser, de-reverb.
    pub const STEPPER_ROWS: usize = 4;
    /// The steppers' own gap: the checkbox is the fifth row of their grid.
    pub const GAP_BEFORE_TOGGLE: f32 = 10.0;
    /// `TOGGLE_BUTTON_HEIGHT`.
    pub const TOGGLE_HEIGHT: f32 = 30.0;
    /// One line of the small font, for the echo canceller's status and the last calibration.
    pub const LINE_HEIGHT: f32 = 20.0;
    /// The same line on Windows, where the second checkbox leaves less room (1.2).
    pub const PC_LINE_HEIGHT: f32 = 18.0;
    /// The second checkbox's row on Windows: shorter than [`TOGGLE_HEIGHT`], with the tick box's
    /// usual side length.
    pub const PC_TOGGLE_HEIGHT: f32 = 24.0;
    /// The microphones' rows on Windows with the second checkbox: 30 points, still above the
    /// combo's small-font threshold.
    pub const PC_PREFERENCE_ROW_HEIGHT: f32 = 30.0;
    /// The grid's gap on Windows with the second checkbox (1.2).
    pub const PC_GAP: f32 = 2.0;
    /// Above the button, and above the last-calibration line.
    pub const GAP_BEFORE_BUTTON: f32 = 10.0;
    pub const GAP_BEFORE_RECORD: f32 = 10.0;
    /// Above the Input Device Preference heading, as above the button.
    pub const GAP_BEFORE_PREFERENCE: f32 = 10.0;
    /// A row of the microphones' priority list: the Audio pane's row — ▲ and ▼, the name, the
    /// 150-point preset combo and the ✕, laid out by the same functions — 32 points tall rather
    /// than 40, so that four fit. Its combo is the row less two points above and below, as the
    /// Audio pane's is: 28 points, which sets its text in the combo's small face, as the
    /// Applications pane's 30-point combos are.
    pub const PREFERENCE_ROW_HEIGHT: f32 = 32.0;
    /// Rows the list shows before it scrolls.
    pub const PREFERENCE_ROWS: usize = 4;
    /// The rows are inset this far inside the list's rounded box on every side.
    pub const PREFERENCE_INSET: f32 = 5.0;
    /// Kept clear under the list, the pane's last ten points.
    pub const BOTTOM_MARGIN: f32 = 10.0;
    /// The grid's gap where the pane has Windows' «Источник эха» row as well
    /// (`microphone_gap`): half the ten points, the panes' own `Y_MARGIN`. Its seven gaps — three
    /// between the steppers, and those above the checkbox, the button, the last-calibration line and
    /// the list's heading — give back 35 points, more than the row's 30, and the four rows of the
    /// list fit under it with eight to spare.
    pub const COMPACT_GAP: f32 = 5.0;
}

/// Settings > Microphone in the capture APO path: the path line, the comms-only variant, the
/// not-processed lines, the read-only echo row and its hover, the RAW hints (the Voice Clarity
/// note is in the selector's Details) and the no-cable notice that prefers the capture APO where
/// it is supported.
pub const MIC_CAPTURE_PATH: &str = "Processed in Windows by CrossFX's effect";
/// The `CommunicationsOnly` build's path line.
pub const MIC_CAPTURE_PATH_COMMS: &str = "Processed in Windows for call apps";
/// Path `none` under APO mode: no cable installed and the capture APO not registered.
pub const MIC_CAPTURE_NOT_PROCESSED: &str = "Not processed: needs a virtual cable";
/// Path `none` not set up yet, pressing Restore.
pub const MIC_CAPTURE_NOT_REGISTERED: &str = "Not set up, press Repair";
/// Path `none` on a microphone with the maker's own effects.
pub const MIC_CAPTURE_VENDOR_EFFECTS: &str = "Has the maker's own effects";
/// Path `none` with audio enhancements off.
pub const MIC_CAPTURE_ENHANCEMENTS_OFF: &str = "Audio enhancements are off";
/// Path `none` when the microphone's format is outside the capture APO's scope.
pub const MIC_CAPTURE_FORMAT: &str = "Format outside 8–384 kHz, 1–8 channels";
/// Path `none` when Windows' audio had too little memory for the effect.
pub const MIC_CAPTURE_OUT_OF_MEMORY: &str = "Windows' audio had too little memory";
/// The read-only `Echo reference` value in the capture APO path (`%s` = the reference name or
/// "Automatic" before a heartbeat names it).
pub const MIC_CAPTURE_ECHO_READONLY: &str = "Chosen by Windows: %s";
/// Its hover for `ref_role` console/unknown: the console playback device and the remedy.
pub const MIC_CAPTURE_ECHO_HOVER_CONSOLE: &str = "Windows uses its default output device. To \
                                                   remove a call's echo, make the device the call \
                                                   app plays to the default.";
/// Its hover for `ref_role` communications: the communications playback device and the remedy.
pub const MIC_CAPTURE_ECHO_HOVER_COMMS: &str = "Windows uses its default communications device. To \
                                                remove a call's echo, make the device the call app \
                                                plays to the default communications device.";
/// The RAW hint when browsers were seen opening RAW (`browser_raw` not false).
pub const MIC_CAPTURE_RAW_HINT: &str =
    "Apps that open the microphone in RAW mode, such as browsers, get it unprocessed.";
/// The RAW hint without the browser example (`browser_raw = "false"`).
pub const MIC_CAPTURE_RAW_HINT_NO_BROWSER: &str =
    "Apps that open the microphone in RAW mode get it unprocessed.";
/// The live meters of the capture APO while nobody records: CrossFX keeps the microphone open for
/// them, which Windows shows.
pub const MIC_METERS_LISTENING: &str = "Windows shows the microphone icon while this page is open";
/// The same, said in the Settings: what keeps the microphone open is the main window behind them.
pub const MIC_METERS_LISTENING_MAIN_WINDOW: &str =
    "Windows shows the microphone icon while the main window shows the microphone";
/// No live meters: Windows still runs the effect of an earlier version.
pub const MIC_METERS_OLD_EFFECT: &str = "The live meter starts after Windows restarts";
/// No live meters, and no processing: a program had the microphone open before CrossFX was
/// switched on, and the effect starts with the first opening after no program has it open.
pub const MIC_METERS_HELD_BEFORE: &str = "Unprocessed until no program has the microphone open";
/// No live meters: Windows' microphone privacy setting is off for programs.
pub const MIC_METERS_DENIED: &str =
    "Windows' privacy settings do not let CrossFX use the microphone";
/// No live meters: a program records in exclusive mode, past every effect.
pub const MIC_METERS_IN_USE: &str = "Another program holds the microphone in exclusive mode";
/// No live meters: the microphone could not be opened for them.
pub const MIC_METERS_NO_MICROPHONE: &str = "The microphone could not be opened for the live meter";
/// No live meters: the microphone was open, and the effect gave none.
pub const MIC_METERS_NO_ANSWER: &str =
    "Windows does not run CrossFX's effect on the microphone now";

/// What is to be said of the live meters of the capture APO, translated: nothing while they simply
/// work or are not looked at.
#[must_use]
pub fn capture_meters_note(meters: crossfx_core::apo::CaptureMetersState) -> Option<String> {
    use crossfx_core::apo::CaptureMetersState as Meters;
    match meters {
        Meters::Off | Meters::Waiting | Meters::Live => None,
        Meters::Listening => Some(tr(MIC_METERS_LISTENING)),
        Meters::OldEffect => Some(tr(MIC_METERS_OLD_EFFECT)),
        Meters::HeldBefore => Some(tr(MIC_METERS_HELD_BEFORE)),
        Meters::Denied => Some(tr(MIC_METERS_DENIED)),
        Meters::InUse => Some(tr(MIC_METERS_IN_USE)),
        Meters::NoMicrophone => Some(tr(MIC_METERS_NO_MICROPHONE)),
        Meters::NoAnswer => Some(tr(MIC_METERS_NO_ANSWER)),
    }
}

/// The no-cable notice where the capture APO is supported: APO mode processes the microphone
/// without a cable.
pub const MICROPHONE_NEEDS_CABLE_APO: &str = "Process the microphone with APO or through a \
                                               virtual cable (VB-CABLE). \
                                               Choose in Settings > Experimental > Audio input.";

/// Whether no cable can be chosen for the microphone, preferring the capture APO wording where
/// `capture_apo_supported`.
#[must_use]
pub fn microphone_needs_cable_notice(capture_apo_supported: bool) -> String {
    if capture_apo_supported {
        tr(MICROPHONE_NEEDS_CABLE_APO)
    } else {
        tr(MICROPHONE_NEEDS_CABLE)
    }
}

/// `"Noise suppression"`.
pub const NOISE_SUPPRESSION: &str = "Noise suppression";
/// `"Denoiser channels"`.
pub const DENOISER_CHANNELS: &str = "Denoiser channels";
/// `"De-esser"` — the readout strip's word for the same stage.
pub const DE_ESSER: &str = "De-esser";
/// `"De-reverb"`.
pub const DE_REVERB: &str = "De-reverb";
/// `"Echo cancellation"`.
pub const ECHO_CANCELLATION: &str = "Echo cancellation";
/// The echo reference's first item: the far end chosen by the engine's rules.
pub const AUTOMATIC: &str = "Automatic";
/// The wizard's entry point (0.4.0 design §8).
pub const CALIBRATE_MICROPHONE: &str = "Calibrate microphone…";
/// The heading of the microphones' priority list (U4), after the Audio pane's "Output Device
/// Preference".
pub const INPUT_PREFERENCE_TITLE: &str = "Input Device Preference";
/// What the last-calibration line says before the wizard has ever run.
pub const NOT_CALIBRATED: &str = "Not calibrated yet";
/// What it says once the calibrated numbers no longer fit the microphone.
pub const CALIBRATE_AGAIN: &str = "The microphone's signal has changed: calibrate again";

/// The ten-point gap of the Microphone pane's grid on `platform` — between the steppers, above
/// the checkbox, the button and the last-calibration line, and above the list's heading — or
/// [`microphone::COMPACT_GAP`] where the pane has Windows' «Источник эха» row as well
/// ([`Platform::echo_reference`]): seven gaps five points shorter, so that the microphones'
/// list keeps its four rows under it (the owner's answer of 2026-11-23, «Вернуть четыре строки»).
/// Linux's pane is set as it always was.
#[must_use]
pub const fn microphone_gap(platform: Platform) -> f32 {
    if platform.pc_sound_mic {
        microphone::PC_GAP
    } else if platform.echo_cancel && platform.echo_reference {
        microphone::COMPACT_GAP
    } else {
        microphone::GAP_BEFORE_TOGGLE
    }
}

/// The height of a small line in the Microphone pane: [`microphone::PC_LINE_HEIGHT`] where the
/// second checkbox is (Windows, 1.2), [`microphone::LINE_HEIGHT`] elsewhere.
#[must_use]
pub const fn microphone_line_height(platform: Platform) -> f32 {
    if platform.pc_sound_mic {
        microphone::PC_LINE_HEIGHT
    } else {
        microphone::LINE_HEIGHT
    }
}

/// The height of a row of the microphones' list: [`microphone::PC_PREFERENCE_ROW_HEIGHT`] where
/// the second checkbox is, [`microphone::PREFERENCE_ROW_HEIGHT`] elsewhere.
#[must_use]
pub const fn microphone_preference_row_height(platform: Platform) -> f32 {
    if platform.pc_sound_mic {
        microphone::PC_PREFERENCE_ROW_HEIGHT
    } else {
        microphone::PREFERENCE_ROW_HEIGHT
    }
}

/// One of the four stepper rows: the whole row, caption and stepper together.
#[must_use]
pub fn microphone_row_rect(pane: Rect, index: usize) -> Rect {
    microphone_row_rect_on(pane, index, Platform::LINUX)
}

/// [`microphone_row_rect`] on `platform`, whose grid is [`microphone_gap`] apart.
#[must_use]
pub fn microphone_row_rect_on(pane: Rect, index: usize, platform: Platform) -> Rect {
    let pitch = microphone::ROW_HEIGHT + microphone_gap(platform);
    Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            pane.top() + microphone::FIRST_ROW_Y + index as f32 * pitch,
        ),
        vec2(pane.width() - X_MARGIN * 2.0, microphone::ROW_HEIGHT),
    )
}

/// A row's stepper, flush with the pane's right margin.
#[must_use]
pub fn microphone_stepper_rect(pane: Rect, index: usize) -> Rect {
    microphone_stepper_rect_on(pane, index, Platform::LINUX)
}

/// [`microphone_stepper_rect`] on `platform`.
#[must_use]
pub fn microphone_stepper_rect_on(pane: Rect, index: usize, platform: Platform) -> Rect {
    let row = microphone_row_rect_on(pane, index, platform);
    Rect::from_min_size(
        pos2(row.right() - microphone::STEPPER_WIDTH, row.top()),
        vec2(microphone::STEPPER_WIDTH, row.height()),
    )
}

/// A row's caption, from the margin to a gap short of its stepper.
#[must_use]
pub fn microphone_label_rect(pane: Rect, index: usize) -> Rect {
    microphone_label_rect_on(pane, index, Platform::LINUX)
}

/// [`microphone_label_rect`] on `platform`.
#[must_use]
pub fn microphone_label_rect_on(pane: Rect, index: usize, platform: Platform) -> Rect {
    let row = microphone_row_rect_on(pane, index, platform);
    Rect::from_min_max(
        row.min,
        pos2(
            microphone_stepper_rect_on(pane, index, platform).left() - microphone::LABEL_GAP,
            row.bottom(),
        ),
    )
}

/// The "Echo cancellation" checkbox, ten points below the last stepper: the fifth row of their
/// grid.
#[must_use]
pub fn echo_toggle_rect(pane: Rect) -> Rect {
    echo_toggle_rect_on(pane, Platform::LINUX)
}

/// [`echo_toggle_rect`] on `platform`: the fifth row of its grid.
#[must_use]
pub fn echo_toggle_rect_on(pane: Rect, platform: Platform) -> Rect {
    let last = microphone_row_rect_on(pane, microphone::STEPPER_ROWS - 1, platform);
    Rect::from_min_size(
        pos2(last.left(), last.bottom() + microphone_gap(platform)),
        vec2(last.width(), microphone::TOGGLE_HEIGHT),
    )
}

/// What the user hears the PC on ([`EchoListening`]): a combo in the steppers' column of the "Echo
/// cancellation" row, on the platform that has the choice ([`Platform::echo_reference`]).
#[must_use]
pub fn echo_listening_combo_rect(pane: Rect) -> Rect {
    let row = echo_toggle_rect_on(pane, Platform::WINDOWS);
    Rect::from_min_max(
        pos2(row.right() - microphone::STEPPER_WIDTH, row.top()),
        row.max,
    )
}

/// The echo canceller's status line, directly under the checkbox and indented to its caption.
#[must_use]
pub fn echo_status_rect(pane: Rect) -> Rect {
    echo_status_rect_on(pane, Platform::LINUX)
}

/// [`echo_status_rect`] on `platform`.
#[must_use]
pub fn echo_status_rect_on(pane: Rect, platform: Platform) -> Rect {
    let toggle = echo_toggle_rect_on(pane, platform);
    let indent = TICK_BOX_SIDE + TICK_BOX_GAP;
    Rect::from_min_size(
        pos2(toggle.left() + indent, toggle.bottom()),
        vec2(toggle.width() - indent, microphone_line_height(platform)),
    )
}

/// The "Your PC's sound along with the microphone" checkbox, under the echo reference's row on
/// Windows ([`Platform::pc_sound_mic`]): the second checkbox of the pane's grid.
#[must_use]
pub fn pc_sound_toggle_rect_on(pane: Rect, platform: Platform) -> Rect {
    let above = if platform.echo_reference {
        echo_reference_row_rect(pane)
    } else {
        echo_status_rect_on(pane, platform)
    };
    let row = microphone_row_rect_on(pane, 0, platform);
    Rect::from_min_size(
        pos2(row.left(), above.bottom() + microphone_gap(platform)),
        vec2(row.width(), microphone::PC_TOGGLE_HEIGHT),
    )
}

/// The PC sound status line, directly under its checkbox and indented to its caption.
#[must_use]
pub fn pc_sound_status_rect_on(pane: Rect, platform: Platform) -> Rect {
    let toggle = pc_sound_toggle_rect_on(pane, platform);
    let indent = TICK_BOX_SIDE + TICK_BOX_GAP;
    Rect::from_min_size(
        pos2(toggle.left() + indent, toggle.bottom()),
        vec2(toggle.width() - indent, microphone_line_height(platform)),
    )
}

/// "Calibrate microphone…", sized like the reset button (see [`reset_button_size`]).
#[must_use]
pub fn calibrate_button_rect(pane: Rect, size: Vec2) -> Rect {
    Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            echo_status_rect(pane).bottom() + microphone::GAP_BEFORE_BUTTON,
        ),
        size,
    )
}

/// «Источник эха» / "Echo reference" ([`Platform::echo_reference`]): the row directly under the
/// echo canceller's status line, from the status line's indent to the right margin, as tall as
/// the checkbox — on Windows, the only platform that has it.
#[must_use]
pub fn echo_reference_row_rect(pane: Rect) -> Rect {
    let status = echo_status_rect_on(pane, Platform::WINDOWS);
    let row = microphone_row_rect_on(pane, 0, Platform::WINDOWS);
    Rect::from_min_max(
        pos2(status.left(), status.bottom()),
        pos2(row.right(), status.bottom() + microphone::TOGGLE_HEIGHT),
    )
}

/// The echo reference's combo, in the steppers' column: as wide as a stepper, flush with the
/// right margin.
#[must_use]
pub fn echo_reference_combo_rect(pane: Rect) -> Rect {
    let row = echo_reference_row_rect(pane);
    Rect::from_min_size(
        pos2(row.right() - microphone::STEPPER_WIDTH, row.top()),
        vec2(microphone::STEPPER_WIDTH, row.height()),
    )
}

/// The echo reference's caption, from the status line's indent to a gap short of its combo.
#[must_use]
pub fn echo_reference_label_rect(pane: Rect) -> Rect {
    let row = echo_reference_row_rect(pane);
    Rect::from_min_max(
        row.min,
        pos2(
            echo_reference_combo_rect(pane).left() - microphone::LABEL_GAP,
            row.bottom(),
        ),
    )
}

/// "Calibrate microphone…" on `platform`: under the echo canceller's line where the platform has
/// one ([`Platform::echo_cancel`]) — under the echo reference's row where there is one as well
/// ([`Platform::echo_reference`]) — and ten points under the last stepper, in the checkbox's
/// place, where it does not. What stands under the button follows it down or up.
#[must_use]
pub fn calibrate_button_rect_on(pane: Rect, size: Vec2, platform: Platform) -> Rect {
    if platform.pc_sound_mic {
        return Rect::from_min_size(
            pos2(
                pane.left() + X_MARGIN,
                pc_sound_status_rect_on(pane, platform).bottom() + microphone_gap(platform),
            ),
            size,
        );
    }
    if platform.echo_cancel && platform.echo_reference {
        return Rect::from_min_size(
            pos2(
                pane.left() + X_MARGIN,
                echo_reference_row_rect(pane).bottom() + microphone_gap(platform),
            ),
            size,
        );
    }
    if platform.echo_cancel {
        return calibrate_button_rect(pane, size);
    }
    let last = microphone_row_rect(pane, microphone::STEPPER_ROWS - 1);
    Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            last.bottom() + microphone::GAP_BEFORE_TOGGLE,
        ),
        size,
    )
}

/// The last calibration's one line, under the button.
#[must_use]
pub fn calibration_record_rect(pane: Rect, button: Rect) -> Rect {
    calibration_record_rect_on(pane, button, Platform::LINUX)
}

/// [`calibration_record_rect`] on `platform`.
#[must_use]
pub fn calibration_record_rect_on(pane: Rect, button: Rect, platform: Platform) -> Rect {
    Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            button.bottom() + microphone_gap(platform),
        ),
        vec2(
            pane.width() - X_MARGIN * 2.0,
            microphone_line_height(platform),
        ),
    )
}

/// "Input Device Preference": the Microphone pane's heading for its priority list, ten points
/// under the last-calibration line, as wide as the Audio pane's list.
#[must_use]
pub fn input_preference_title_rect(pane: Rect, button: Rect) -> Rect {
    input_preference_title_rect_on(pane, button, Platform::LINUX)
}

/// [`input_preference_title_rect`] on `platform`.
#[must_use]
pub fn input_preference_title_rect_on(pane: Rect, button: Rect, platform: Platform) -> Rect {
    let record = calibration_record_rect_on(pane, button, platform);
    Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            record.bottom() + microphone_gap(platform),
        ),
        vec2(output_list_rect(pane).width(), audio::LABEL_HEIGHT),
    )
}

/// The microphones' priority list, ten points under its heading as the Audio pane's is: four
/// rows tall, or as many whole rows as are left above the pane's bottom margin if that is less —
/// fewer only under a calibration button of two or three lines, which no translation's label
/// needs. Whole rows, so that the last one shown is never cut through; the list scrolls to the
/// rest.
#[must_use]
pub fn input_preference_list_rect(pane: Rect, button: Rect) -> Rect {
    input_preference_list_rect_on(pane, button, Platform::LINUX)
}

/// [`input_preference_list_rect`] on `platform`: four rows on Windows too, under its «Источник
/// эха» row, since its grid is [`microphone_gap`] apart.
#[must_use]
pub fn input_preference_list_rect_on(pane: Rect, button: Rect, platform: Platform) -> Rect {
    let title = input_preference_title_rect_on(pane, button, platform);
    let top = title.bottom() + if platform.pc_sound_mic { 2.0 } else { 10.0 };
    let inset = microphone::PREFERENCE_INSET * 2.0;
    let row_height = microphone_preference_row_height(platform);
    let room = (pane.bottom() - microphone::BOTTOM_MARGIN - top).max(0.0);
    let rows = ((room - inset) / row_height + 1e-3)
        .floor()
        .clamp(0.0, microphone::PREFERENCE_ROWS as f32);
    let height = if rows >= 1.0 {
        rows * row_height + inset
    } else {
        room
    };
    Rect::from_min_size(pos2(title.left(), top), vec2(title.width(), height))
}

/// The four stepper rows as the pane draws them: caption, the value shown, and the action one
/// step either way would emit. A function rather than four copies of the drawing code, and what
/// the tests read to check that every arrow means what it says.
#[must_use]
pub fn microphone_rows(settings: &Settings) -> [(String, String, [SettingsAction; 2]); 4] {
    let noise = settings.noise_suppression;
    let channels = settings.denoise_channels;
    let deesser = settings.deesser_mode;
    let dereverb = settings.dereverb;
    let all_noise = NoiseSuppressionOverride::ALL;
    let all_channels = DenoiseChannelsOverride::ALL;
    let all_deesser = DeEsserMode::ALL;
    let all_dereverb = DereverbLevel::ALL;
    [
        (
            tr(NOISE_SUPPRESSION),
            tr(noise.label()),
            [-1, 1].map(|s| SettingsAction::SetNoiseSuppression(cycle(&all_noise, noise, s))),
        ),
        (
            tr(DENOISER_CHANNELS),
            tr(channels.label()),
            [-1, 1].map(|s| SettingsAction::SetDenoiseChannels(cycle(&all_channels, channels, s))),
        ),
        (
            tr(DE_ESSER),
            tr(deesser.label()),
            [-1, 1].map(|s| SettingsAction::SetDeEsserMode(cycle(&all_deesser, deesser, s))),
        ),
        (
            tr(DE_REVERB),
            tr(dereverb.label()),
            [-1, 1].map(|s| SettingsAction::SetDereverb(cycle(&all_dereverb, dereverb, s))),
        ),
    ]
}

/// The label "Calibrate microphone…" is given, and the size it is drawn at.
fn calibrate_button_size(ui: &Ui) -> (String, Vec2) {
    let label = tr(CALIBRATE_MICROPHONE);
    let text_width = ui
        .painter()
        .layout_no_wrap(label.clone(), normal_font(), Color32::PLACEHOLDER)
        .size()
        .x;
    let size = reset_button_size(&label, text_width);
    (label, size)
}

#[allow(clippy::too_many_arguments)]
fn microphone_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let needs_cable =
        state.cable_missing && state.platform == Platform::WINDOWS && !state.capture_apo_supported;
    if needs_cable {
        let label = tr(GET_VB_CABLE);
        let rect = title_row_button_rect(ui.ctx(), pane, &label);
        let hit = TextButton::new(&label).show(ui, rect, palette, id.with("vb-cable"));
        if hit.on_hover_text(tr(VB_CABLE_EXPLAINED)).clicked() {
            response.push(SettingsAction::GetVbCable);
        }
    }
    for (index, (caption, value, [back, forward])) in
        microphone_rows(&state.settings).into_iter().enumerate()
    {
        draw_truncated(
            ui.painter(),
            &caption,
            normal_font(),
            palette.color(FxColor::HighlightedText),
            microphone_label_rect_on(pane, index, state.platform),
            Align2::LEFT_CENTER,
        );
        match stepper(
            ui,
            microphone_stepper_rect_on(pane, index, state.platform),
            &value,
            palette,
            assets,
            id.with(("microphone-row", index)),
        ) {
            Some(steps) if steps < 0 => response.push(back),
            Some(_) => response.push(forward),
            None => {}
        }
    }

    // The echo canceller, where there is one: PipeWire's on Linux, the lane's own on Windows.
    if state.platform.echo_cancel {
        let mut rect = echo_toggle_rect_on(pane, state.platform);
        if state.platform.echo_reference {
            let combo = echo_listening_combo_rect(pane);
            // Half the usual gap: the longest caption (Ukrainian) needs it.
            rect.max.x = combo.left() - microphone::LABEL_GAP / 2.0;
            echo_listening(ui, combo, state, palette, assets, id, response);
        }
        if toggle(
            ui,
            rect,
            &tr(ECHO_CANCELLATION),
            state.settings.echo_cancel,
            true,
            palette,
            id.with("echo-cancel"),
        ) {
            response.push(SettingsAction::SetEchoCancel(!state.settings.echo_cancel));
        }
        if state.capture_pane_active() {
            let mut status_rect = echo_status_rect_on(pane, Platform::WINDOWS);
            if state
                .capture_microphone
                .as_ref()
                .is_some_and(|snapshot| snapshot.path == "apo")
            {
                // The way to the effect's options while it runs, at the end of the line that
                // says it does.
                let label = tr(OPTIONS);
                let width = ui
                    .painter()
                    .layout_no_wrap(label.clone(), small_font(), Color32::PLACEHOLDER)
                    .size()
                    .x;
                let rect = Rect::from_min_max(
                    pos2(status_rect.right() - width, status_rect.top()),
                    status_rect.max,
                );
                status_rect.max.x = rect.left() - microphone::LABEL_GAP;
                if link_in(
                    ui,
                    rect,
                    &label,
                    small_font(),
                    palette,
                    Align2::RIGHT_CENTER,
                    id.with("capture-options"),
                )
                .clicked()
                {
                    response.push(SettingsAction::OpenEffectSetup(Side::Microphone));
                }
            }
            if let Some(line) = state.capture_path_line() {
                draw_truncated(
                    ui.painter(),
                    &line,
                    small_font(),
                    palette.color(FxColor::HintText),
                    status_rect,
                    Align2::LEFT_CENTER,
                );
                let over = ui.interact(status_rect, id.with("capture-path"), Sense::hover());
                if let Some(hover) = state.capture_path_hover() {
                    over.on_hover_text(hover);
                }
            }
            if let Some(action) = state.capture_setup_action() {
                let label = state
                    .capture_setup_label()
                    .unwrap_or_else(|| tr(APO_SET_UP));
                let row = echo_reference_row_rect(pane);
                // The options only open; what may not run now is out of use in them.
                let primary = state
                    .capture_setup_primary()
                    .filter(|_| !state.capture_setup_by_options());
                let disabled = primary.is_some_and(|it| state.modes.primary_disabled(it));
                let button = TextButton::new(&label).enabled(!disabled).show(
                    ui,
                    row,
                    palette,
                    id.with("capture-setup"),
                );
                if button.clicked() && !disabled {
                    response.push(action);
                }
                if !state.settings.hide_help_tooltips
                    && let Some(tip) = primary.and_then(|it| state.modes.primary_tip(it))
                {
                    let _ = button.on_hover_text(tip);
                }
            } else if state.offers_other_microphones() {
                super::mode_pane::other_microphones_line(
                    ui,
                    echo_reference_row_rect(pane),
                    &state.modes,
                    state.cable_missing,
                    palette,
                    id.with("other-microphones"),
                    response,
                );
            } else if state.capture_echo_value().is_some() {
                let row = echo_reference_row_rect(pane);
                let label = tr(ECHO_REFERENCE);
                let label_width = ui
                    .painter()
                    .layout_no_wrap(label.clone(), normal_font(), Color32::PLACEHOLDER)
                    .size()
                    .x
                    .min(row.width());
                let label_rect =
                    Rect::from_min_max(row.min, pos2(row.left() + label_width, row.bottom()));
                draw_truncated(
                    ui.painter(),
                    &label,
                    normal_font(),
                    palette.color(FxColor::HighlightedText),
                    label_rect,
                    Align2::LEFT_CENTER,
                );
                if let Some(value) = state.capture_echo_value() {
                    let value_rect = Rect::from_min_max(
                        pos2(row.left() + label_width + microphone::LABEL_GAP, row.top()),
                        row.max,
                    );
                    draw_fitted(
                        ui.painter(),
                        &value,
                        small_font(),
                        palette.color(FxColor::DefaultText),
                        value_rect,
                        Align2::LEFT_CENTER,
                    );
                }
                let over = ui.interact(row, id.with("capture-echo"), Sense::hover());
                over.on_hover_text(state.capture_echo_hover());
            }
        } else {
            if let Some(status) = state.echo_cancel_status() {
                draw_truncated(
                    ui.painter(),
                    &status,
                    small_font(),
                    palette.color(FxColor::HintText),
                    echo_status_rect_on(pane, state.platform),
                    Align2::LEFT_CENTER,
                );
            }
            if state.platform.echo_reference {
                echo_reference(ui, pane, state, palette, assets, id, response);
            }
        }
    }

    // "Your PC's sound along with the microphone" (Windows, 1.2): under the echo reference's row,
    // its short honest explanation in the tooltip and any blocked-isolation reason on its line.
    if state.platform.pc_sound_mic {
        let hit = toggle_response(
            ui,
            pc_sound_toggle_rect_on(pane, state.platform),
            &tr(PC_SOUND_MIC),
            state.settings.pc_sound_in_mic,
            true,
            palette,
            id.with("pc-sound"),
        )
        .on_hover_text(state.pc_sound_hint());
        if hit.clicked() {
            response.push(SettingsAction::SetPcSoundInMic(
                !state.settings.pc_sound_in_mic,
            ));
        }
        if let Some(status) = state.pc_sound_status() {
            draw_truncated(
                ui.painter(),
                &status,
                small_font(),
                palette.color(FxColor::HintText),
                pc_sound_status_rect_on(pane, state.platform),
                Align2::LEFT_CENTER,
            );
        }
    }

    let (label, size) = calibrate_button_size(ui);
    let button = calibrate_button_rect_on(pane, size, state.platform);
    let inert = state.calibrate_microphone_inert();
    let hit = TextButton::new(&label).enabled(inert.is_none()).show(
        ui,
        button,
        palette,
        id.with("calibrate"),
    );
    if hit.clicked() {
        response.push(SettingsAction::OpenCalibration);
    }
    if let Some(why) = inert {
        hit.on_hover_text(why);
    }

    // The capture APO path may add a wrapped note under the calibration button: the RAW hint while
    // it runs (the Voice Clarity note is in the selector's Details), what stands in its way while
    // it does not. The preference heading and list then follow it down, keeping the remaining
    // room (the list scrolls).
    let raw_hint = state.capture_raw_hint().or_else(|| {
        let shown = state.platform.echo_cancel && state.capture_pane_active();
        state.microphone_obstacle().filter(|_| shown)?.why
    });
    let hint_rect = raw_hint.as_ref().map(|_| {
        let top = button.bottom() + microphone_gap(state.platform);
        Rect::from_min_size(
            pos2(pane.left() + X_MARGIN, top),
            vec2(pane.width() - X_MARGIN * 2.0, 40.0),
        )
    });
    let record_rect = match hint_rect {
        Some(hint) => Rect::from_min_size(
            pos2(hint.left(), hint.bottom() + microphone_gap(state.platform)),
            vec2(hint.width(), microphone::LINE_HEIGHT),
        ),
        None => calibration_record_rect_on(pane, button, state.platform),
    };
    if let (Some(text), Some(hint)) = (&raw_hint, hint_rect) {
        draw_wrapped(
            ui.painter(),
            text,
            small_font(),
            palette.color(FxColor::HintText),
            hint,
        );
    }
    let colour = if state.shown_calibration().is_some() || state.earlier_calibration().is_some() {
        palette.color(FxColor::DefaultText)
    } else {
        palette.color(FxColor::HintText)
    };
    draw_truncated(
        ui.painter(),
        &state.calibration_text(),
        small_font(),
        colour,
        record_rect,
        Align2::LEFT_CENTER,
    );

    let title_rect = Rect::from_min_size(
        pos2(
            pane.left() + X_MARGIN,
            record_rect.bottom() + microphone_gap(state.platform),
        ),
        vec2(output_list_rect(pane).width(), audio::LABEL_HEIGHT),
    );
    draw_truncated(
        ui.painter(),
        &tr(INPUT_PREFERENCE_TITLE),
        normal_font(),
        palette.color(FxColor::HighlightedText),
        title_rect,
        Align2::LEFT_CENTER,
    );
    let top = title_rect.bottom() + 10.0;
    let inset = microphone::PREFERENCE_INSET * 2.0;
    let room = (pane.bottom() - microphone::BOTTOM_MARGIN - top).max(0.0);
    let rows = ((room - inset) / microphone::PREFERENCE_ROW_HEIGHT + 1e-3)
        .floor()
        .clamp(0.0, microphone::PREFERENCE_ROWS as f32);
    let list_height = if rows >= 1.0 {
        rows * microphone::PREFERENCE_ROW_HEIGHT + inset
    } else {
        room
    };
    let list_rect = Rect::from_min_size(
        pos2(title_rect.left(), top),
        vec2(title_rect.width(), list_height),
    );
    input_preference(
        ui,
        list_rect,
        state,
        palette,
        assets,
        id.with("microphones"),
        response,
    );
}

/// The choice of [`EchoListening`]. Greyed out while echo cancellation is off.
fn echo_listening(
    ui: &mut Ui,
    rect: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let items = EchoListening::ALL.map(|choice| tr(choice.label()));
    let selected = EchoListening::ALL
        .iter()
        .position(|choice| *choice == state.settings.echo_listening);
    let (combo, picked) = FxComboBox::new(&items, selected)
        .enabled(state.settings.echo_cancel)
        .show(ui, rect, palette, assets, id.with("echo-listening"));
    if !state.settings.hide_help_tooltips {
        let _ = combo.on_hover_text(tr(ECHO_LISTENING_HINT));
    }
    if let Some(choice) = picked
        .filter(|&picked| Some(picked) != selected)
        .and_then(|picked| EchoListening::ALL.get(picked))
    {
        response.push(SettingsAction::SetEchoListening(*choice));
    }
}

/// «Источник эха» / "Echo reference" and its combo: "Automatic" first, then the playback devices
/// the user may hear ([`SettingsState::echo_references`]). Greyed out while echo cancellation is
/// off: the pick is kept, and has nothing to choose for.
fn echo_reference(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    draw_truncated(
        ui.painter(),
        &tr(ECHO_REFERENCE),
        normal_font(),
        palette.color(FxColor::HighlightedText),
        echo_reference_label_rect(pane),
        Align2::LEFT_CENTER,
    );
    let (items, selected) = state.echo_reference_items();
    let unlisted = state
        .settings
        .echo_reference
        .as_deref()
        .filter(|_| selected.is_none());
    let (_, picked) = FxComboBox::new(&items, selected)
        .enabled(state.settings.echo_cancel)
        .current(unlisted)
        .separator_before(Some(1))
        .show(
            ui,
            echo_reference_combo_rect(pane),
            palette,
            assets,
            id.with("echo-reference"),
        );
    if let Some(picked) = picked.filter(|&picked| Some(picked) != selected) {
        let pick = picked
            .checked_sub(1)
            .and_then(|index| state.echo_references.get(index))
            .map(|choice| choice.id.clone());
        if picked == 0 || pick.is_some() {
            response.push(SettingsAction::SetEchoReference(pick));
        }
    }
}

/// The microphones' priority list (U4): the Audio pane's list, in rows short enough for four to
/// fit under the calibration line. ▲ and ▼ move a microphone, ✕ forgets one that is not there,
/// the one the input lane is on is drawn in full colour, and each row's combo gives its
/// microphone a voice preset of its own ([`SettingsAction::SetDevicePreset`] for
/// [`DeviceDirection::Input`]). No row is selected: the list moves by its arrows alone.
#[allow(clippy::too_many_arguments)]
fn input_preference(
    ui: &mut Ui,
    rect: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    if rect.height() <= 0.0 {
        return;
    }
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(device_row::CORNER as u8),
        palette.color(FxColor::WidgetBackground),
    );
    let rows = rect.shrink(microphone::PREFERENCE_INSET);
    // The list stays pickable whenever the capture APO path may take a microphone (system,
    // mode and snapshot present), even if the selected microphone itself is ineligible and
    // the pane still offers VB-CABLE for it: pickable and supported are different questions.
    let needs_cable = state.cable_missing
        && state.platform == Platform::WINDOWS
        && !state.capture_can_pick_microphone();
    let marks: Vec<(String, String)> = state
        .microphones
        .iter()
        .filter_map(|device| {
            let why = state
                .modes
                .microphone_mark(&device.id, &state.settings.audio_input_mode)?;
            Some((device.id.clone(), why))
        })
        .collect();
    let list = RowList {
        direction: DeviceDirection::Input,
        count: state.microphones.len(),
        presets: &state.input_presets,
        marks: &marks,
    };
    ui.scope_builder(UiBuilder::new().max_rect(rows).id_salt(id), |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(rows.height())
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let row_height = microphone_preference_row_height(state.platform);
                for (index, device) in state.microphones.iter().enumerate() {
                    let (row, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), row_height),
                        Sense::hover(),
                    );
                    if !needs_cable {
                        device_row(
                            ui, row, index, device, false, list, palette, assets, response,
                        );
                        continue;
                    }
                    // Grey and out of use: the order of the list picks a microphone too.
                    ui.scope(|ui| {
                        ui.disable();
                        device_row(
                            ui, row, index, device, false, list, palette, assets, response,
                        );
                    });
                    let over = ui.interact(row, id.with(("needs-cable", index)), Sense::click());
                    if over
                        .on_hover_text(state.microphone_needs_cable_hint())
                        .clicked()
                    {
                        response.push(SettingsAction::MicrophoneNeedsCable);
                    }
                }
            });
    });
}

// =============================================================================================
// Applications pane (`docs/0.4.0-apps.md`, "Interface")
// =============================================================================================

/// Applications-pane geometry: the device priority list's box, insets, margins, ✕ and rules, with
/// a row of one line per combo.
pub mod applications {
    /// y of the list: where every pane's first row starts.
    pub const LIST_Y: f32 = 50.0;
    /// Kept clear under the list, as under the Microphone pane's.
    pub const BOTTOM_MARGIN: f32 = 10.0;
    /// A combo's height: the tallest the combo still sets its text in the small face at
    /// (`combo::SMALL_FONT_MAX_HEIGHT`), which is what lets a preset name fit beside a caption.
    pub const COMBO_HEIGHT: f32 = 30.0;
    /// One line of a row: a combo, and the two points above and below it the device row insets
    /// its own by.
    pub const LINE_HEIGHT: f32 = COMBO_HEIGHT + 4.0;
    /// The preset combo: the device row's 150 and five more, so that its text box holds
    /// "CrossFX's preset" whole in English.
    pub const PRESET_WIDTH: f32 = 155.0;
    /// The dot of a running application.
    pub const DOT_DIAMETER: f32 = 6.0;
    /// The most a direction caption is given; a longer one is elided. The captions are measured
    /// each frame in the language in force, so a short language leaves the room to the names.
    /// Finnish `Sisääntulo`, the longest the tables have, is about 67.
    pub const CAPTION_MAX_WIDTH: f32 = 72.0;
    /// The empty list's text is wrapped this far inside the box.
    pub const EMPTY_TEXT_INSET: f32 = 20.0;
}

/// The first entry of every combo: follow the lane's own preset.
pub const FOLLOW_PRESET: &str = "CrossFX's preset";
/// What the empty list says.
pub const NO_APPLICATIONS: &str = "No application has played or recorded through CrossFX yet";

/// Where the Windows "Preset by application" heading and its two lines sit above the list, in
/// pane-local coordinates.
pub mod windows_applications {
    use super::*;
    /// The heading `Preset by application` (W0): under the pane's title.
    pub const HEADING_Y: f32 = 34.0;
    pub const HEADING_HEIGHT: f32 = 20.0;
    /// W1: one preset at a time, applies to all the sound. Room for wrapped lines in the
    /// longest languages.
    pub const ONE_PRESET_Y: f32 = 58.0;
    pub const ONE_PRESET_HEIGHT: f32 = 60.0;
    /// W2: while something else plays, only the window in front switches.
    pub const FRONT_Y: f32 = 122.0;
    pub const FRONT_HEIGHT: f32 = 58.0;
    /// The list starts under the three.
    pub const LIST_Y: f32 = 184.0;

    /// The heading's rect.
    #[must_use]
    pub fn heading_rect(pane: Rect) -> Rect {
        Rect::from_min_size(
            pos2(pane.left() + X_MARGIN, pane.top() + HEADING_Y),
            vec2(pane.width() - X_MARGIN * 2.0, HEADING_HEIGHT),
        )
    }

    /// W1's rect.
    #[must_use]
    pub fn one_preset_rect(pane: Rect) -> Rect {
        Rect::from_min_size(
            pos2(pane.left() + X_MARGIN, pane.top() + ONE_PRESET_Y),
            vec2(pane.width() - X_MARGIN * 2.0, ONE_PRESET_HEIGHT),
        )
    }

    /// W2's rect.
    #[must_use]
    pub fn front_rect(pane: Rect) -> Rect {
        Rect::from_min_size(
            pos2(pane.left() + X_MARGIN, pane.top() + FRONT_Y),
            vec2(pane.width() - X_MARGIN * 2.0, FRONT_HEIGHT),
        )
    }
}

/// The list: at the pane's first row, as wide as the Audio pane's, down to the bottom margin.
#[must_use]
pub fn app_list_rect(pane: Rect) -> Rect {
    Rect::from_min_max(
        pos2(pane.left() + X_MARGIN, pane.top() + applications::LIST_Y),
        pos2(
            pane.left() + X_MARGIN + output_list_rect(pane).width(),
            pane.bottom() - applications::BOTTOM_MARGIN,
        ),
    )
}

/// Where the rows scroll: the list inset as the device list's is (`reduced(5, 10)`).
#[must_use]
pub fn app_rows_rect(list: Rect) -> Rect {
    list.shrink2(vec2(device_row::LIST_INSET_X, device_row::LIST_INSET_Y))
}

/// Line `line` of a row that starts at `row`'s top.
#[must_use]
pub fn app_line_rect(row: Rect, line: usize) -> Rect {
    Rect::from_min_size(
        pos2(
            row.left(),
            row.top() + line as f32 * applications::LINE_HEIGHT,
        ),
        vec2(row.width(), applications::LINE_HEIGHT),
    )
}

/// A line's preset combo: left of where the ✕ goes, on every line, so that the combos of every
/// row stand in one column.
#[must_use]
pub fn app_combo_rect(line: Rect) -> Rect {
    Rect::from_min_size(
        pos2(
            remove_button_rect(line).left() - device_row::MARGIN - applications::PRESET_WIDTH,
            line.center().y - applications::COMBO_HEIGHT / 2.0,
        ),
        vec2(applications::PRESET_WIDTH, applications::COMBO_HEIGHT),
    )
}

/// A line's direction caption, `caption_width` wide and right against its combo.
#[must_use]
pub fn app_caption_rect(line: Rect, caption_width: f32) -> Rect {
    let bounds = line.shrink(2.0);
    let right = app_combo_rect(line).left() - device_row::MARGIN;
    Rect::from_min_max(
        pos2(right - caption_width, bounds.top()),
        pos2(right, bounds.bottom()),
    )
}

/// The running dot, a margin in from the row, in the first line's middle.
#[must_use]
pub fn app_dot_rect(line: Rect) -> Rect {
    let bounds = line.shrink(2.0);
    Rect::from_center_size(
        pos2(
            bounds.left() + device_row::MARGIN + applications::DOT_DIAMETER / 2.0,
            line.center().y,
        ),
        Vec2::splat(applications::DOT_DIAMETER),
    )
}

/// The application's name: past the dot, to a margin short of the caption.
#[must_use]
pub fn app_name_rect(line: Rect, caption_width: f32) -> Rect {
    let bounds = line.shrink(2.0);
    Rect::from_min_max(
        pos2(
            app_dot_rect(line).right() + device_row::MARGIN,
            bounds.top(),
        ),
        pos2(
            app_caption_rect(line, caption_width).left() - device_row::MARGIN,
            bounds.bottom(),
        ),
    )
}

/// How wide the captions are drawn: the wider of the two as measured, up to
/// [`applications::CAPTION_MAX_WIDTH`].
#[must_use]
pub fn app_caption_width(measured: f32) -> f32 {
    measured
        .max(0.0)
        .ceil()
        .min(applications::CAPTION_MAX_WIDTH)
}

/// A combo's entries: CrossFX's preset, then the direction's presets.
fn app_preset_items(presets: &[String]) -> Vec<String> {
    std::iter::once(tr(FOLLOW_PRESET))
        .chain(presets.iter().cloned())
        .collect()
}

/// Which of `app_preset_items` a lane shows: CrossFX's for `None`, the preset's own entry, or
/// nothing — the name dimmed as a placeholder — for a preset the list does not carry.
#[must_use]
pub fn app_preset_index(presets: &[String], preset: Option<&str>) -> Option<usize> {
    match preset {
        None => Some(0),
        Some(name) => presets.iter().position(|p| p == name).map(|i| i + 1),
    }
}

#[allow(clippy::too_many_arguments)]
fn applications_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let windows = !state.platform.app_presets_at_once;
    if windows {
        ui.painter().text(
            windows_applications::heading_rect(pane).left_center(),
            Align2::LEFT_CENTER,
            tr(RULE_BY_APP_HEADING),
            normal_font(),
            palette.color(FxColor::HighlightedText),
        );
        draw_wrapped(
            ui.painter(),
            &tr(RULE_BY_APP_ONE_PRESET),
            small_font(),
            palette.color(FxColor::HintText),
            windows_applications::one_preset_rect(pane),
        );
        draw_wrapped(
            ui.painter(),
            &tr(RULE_BY_APP_FRONT),
            small_font(),
            palette.color(FxColor::HintText),
            windows_applications::front_rect(pane),
        );
    }
    let list = if windows {
        Rect::from_min_max(
            pos2(
                pane.left() + X_MARGIN,
                pane.top() + windows_applications::LIST_Y,
            ),
            pos2(
                pane.left() + X_MARGIN + output_list_rect(pane).width(),
                pane.bottom() - applications::BOTTOM_MARGIN,
            ),
        )
    } else {
        app_list_rect(pane)
    };
    ui.painter().rect_filled(
        list,
        CornerRadius::same(device_row::CORNER as u8),
        palette.color(FxColor::WidgetBackground),
    );
    let rows = app_rows_rect(list);

    if state.apps.is_empty() {
        // Wrapped and centred line by line in the middle of the box, clipped to it.
        let colour = palette.color(FxColor::HintText);
        let width = rows.width() - applications::EMPTY_TEXT_INSET * 2.0;
        let empty = if windows {
            tr(RULE_BY_APP_NO_APPS)
        } else {
            tr(NO_APPLICATIONS)
        };
        let mut job = egui::text::LayoutJob::simple(empty, small_font(), colour, width.max(0.0));
        job.halign = egui::Align::Center;
        let galley = ui.painter().layout_job(job);
        let at = pos2(rows.center().x, rows.center().y - galley.size().y / 2.0);
        ui.painter()
            .with_clip_rect(rows.intersect(ui.painter().clip_rect()))
            .galley(at, galley, colour);
        return;
    }

    let captions = DeviceDirection::ALL.map(|direction| tr(direction.label()));
    let caption_width = app_caption_width(
        captions
            .iter()
            .map(|caption| {
                ui.painter()
                    .layout_no_wrap(caption.clone(), small_font(), Color32::PLACEHOLDER)
                    .size()
                    .x
            })
            .fold(0.0, f32::max),
    );
    let items = [
        app_preset_items(&state.presets),
        app_preset_items(&state.input_presets),
    ];
    let names = [&state.presets, &state.input_presets];

    ui.scope_builder(UiBuilder::new().max_rect(rows).id_salt(id), |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        egui::ScrollArea::vertical()
            .id_salt(id.with("applications"))
            .max_height(rows.height())
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for app in &state.apps {
                    let lines = if windows {
                        app.lanes
                            .iter()
                            .filter(|lane| lane.direction == DeviceDirection::Output)
                            .count()
                            .max(1)
                    } else {
                        app.lines()
                    };
                    let (row, _) = ui.allocate_exact_size(
                        vec2(
                            ui.available_width(),
                            lines as f32 * applications::LINE_HEIGHT,
                        ),
                        Sense::hover(),
                    );
                    // The store keeps up to 500 applications: a row scrolled out of sight takes
                    // its room and draws nothing.
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    app_row(
                        ui,
                        row,
                        app,
                        AppRowStyle {
                            caption_width,
                            captions: &captions,
                            items: &items,
                            names,
                            windows,
                        },
                        palette,
                        assets,
                        response,
                    );
                }
            });
    });
}

/// What every row of the list shares, worked out once a frame.
struct AppRowStyle<'a> {
    caption_width: f32,
    /// `Output` and `Input`, translated, in [`DeviceDirection::ALL`]'s order.
    captions: &'a [String; 2],
    /// Each direction's combo entries ([`app_preset_items`]) and its presets' own names.
    items: &'a [Vec<String>; 2],
    names: [&'a Vec<String>; 2],
    /// Windows: output combos only, and the dot filled for the application in force.
    windows: bool,
}

#[allow(clippy::too_many_arguments)]
fn app_row(
    ui: &mut Ui,
    row: Rect,
    app: &AppRow,
    style: AppRowStyle<'_>,
    palette: Palette,
    assets: &mut AssetCache,
    response: &mut DialogResponse<SettingsAction>,
) {
    let id = Id::unique("fx_app_row").with(&app.app);
    let first = app_line_rect(row, 0);

    let dot_filled = if style.windows {
        app.in_force
    } else {
        app.running
    };
    if dot_filled {
        ui.painter().circle_filled(
            app_dot_rect(first).center(),
            applications::DOT_DIAMETER / 2.0,
            palette.color(FxColor::SelectedRowOutline),
        );
    }
    let name = app_name_rect(first, style.caption_width);
    let colour = if app.running {
        palette.color(FxColor::DefaultText)
    } else {
        palette.color(FxColor::HintText)
    };
    draw_truncated(
        ui.painter(),
        &app.name,
        normal_font(),
        colour,
        name,
        Align2::LEFT_CENTER,
    );

    let output_only: Vec<&AppLane> = app
        .lanes
        .iter()
        .filter(|lane| lane.direction == DeviceDirection::Output)
        .collect();
    let fallback;
    let lanes: Vec<&AppLane> = if style.windows {
        if output_only.is_empty() {
            fallback = AppLane {
                direction: DeviceDirection::Output,
                preset: None,
            };
            vec![&fallback]
        } else {
            output_only
        }
    } else {
        app.lanes.iter().collect()
    };
    for (line, lane) in lanes.into_iter().enumerate() {
        let line = app_line_rect(row, line);
        let lane_index = match lane.direction {
            DeviceDirection::Output => 0,
            DeviceDirection::Input => 1,
        };
        draw_truncated(
            ui.painter(),
            &style.captions[lane_index],
            small_font(),
            palette.color(FxColor::HintText),
            app_caption_rect(line, style.caption_width),
            Align2::RIGHT_CENTER,
        );

        let names = style.names[lane_index];
        let selected = app_preset_index(names, lane.preset.as_deref());
        let combo = app_combo_rect(line);
        let (_, picked) = FxComboBox::new(&style.items[lane_index], selected)
            .placeholder(lane.preset.as_deref().unwrap_or_default())
            .separator_before(Some(1))
            .show(ui, combo, palette, assets, id.with(lane.direction.key()));
        if let Some(picked) = picked.filter(|&picked| Some(picked) != selected) {
            let preset = picked
                .checked_sub(1)
                .and_then(|index| names.get(index))
                .cloned();
            if picked == 0 || preset.is_some() {
                response.push(SettingsAction::SetAppPreset {
                    app: app.app.clone(),
                    direction: lane.direction,
                    preset,
                });
            }
        }
        // The device row's unselected outline, so the two lists' combos look alike
        // (`FxOutputPreference.cpp:156`).
        ui.painter().rect_stroke(
            combo,
            CornerRadius::same(crate::widgets::combo::corner_radius(combo.height()) as u8),
            Stroke::new(
                1.0,
                palette.color_alpha(FxColor::RowOutline, device_row::UNSELECTED_OUTLINE_ALPHA),
            ),
            StrokeKind::Inside,
        );
    }

    if app.can_forget()
        && IconButton::new(FxImage::RemoveButton)
            .min_hit_size(device_row::BUTTON_WIDTH)
            .show(
                ui,
                remove_button_rect(first),
                palette,
                assets,
                id.with("forget"),
            )
            .clicked()
    {
        response.push(SettingsAction::ForgetApp(app.app.clone()));
    }

    // The device rows' half-point rule, under the whole row: a row can be two lines tall, and the
    // rule is what says where the next application starts.
    let bounds = row.shrink(2.0);
    ui.painter().hline(
        bounds.left() + device_row::MARGIN..=bounds.right() - device_row::MARGIN,
        row.bottom() - 0.5,
        Stroke::new(
            device_row::SEPARATOR_THICKNESS,
            palette.color(FxColor::RowOutline),
        ),
    );
}

// =============================================================================================
// Experimental pane (`docs/0.5.0-windows-parity.md`)
// =============================================================================================

/// Experimental-pane geometry, on the General pane's grid: the heading where the language switch
/// is, the slider under it, the positions' labels under their detents, and the hint.
pub mod experimental {
    /// y of the heading.
    pub const HEADING_Y: f32 = 50.0;
    /// Height of the heading.
    pub const HEADING_HEIGHT: f32 = 24.0;
    /// y of the slider.
    pub const SLIDER_Y: f32 = 85.0;
    /// The slider's height, every slider's in the original.
    pub const SLIDER_HEIGHT: f32 = 18.0;
    /// y of the positions' labels.
    pub const LABELS_Y: f32 = 110.0;
    /// Room for two lines of a label in the small font.
    pub const LABELS_HEIGHT: f32 = 36.0;
    /// y of the hint.
    pub const HINT_Y: f32 = 155.0;
    /// Height of the hint's one line.
    pub const HINT_HEIGHT: f32 = 20.0;
    /// y of "Smooth moves in WirePlumber": twenty under the hint, as the General pane's first
    /// checkbox is under the language switch.
    pub const HOOK_Y: f32 = 195.0;
    /// The checkbox's height, the Microphone pane's.
    pub const HOOK_HEIGHT: f32 = 30.0;
    /// Room for three lines of the small font: the lines under the checkbox.
    pub const HOOK_LINE_HEIGHT: f32 = 54.0;
    /// Above "Restart WirePlumber", as above the Microphone pane's button.
    pub const GAP_BEFORE_RESTART: f32 = 10.0;
    /// y of "Microphone processing": the hook's place, since the only platform that ever offered
    /// it — Windows in 1.0, whose microphone was not shown by default — has no WirePlumber.
    pub const MICROPHONE_Y: f32 = HOOK_Y;
    /// y of «Режим звука», the sound mode's selector (item 3.5): the hook's place too, since
    /// Windows is the platform that has it ([`crate::dialogs::mode_pane`]).
    pub const MODES_Y: f32 = HOOK_Y;
    /// Room for seven lines of the small font: the warning under the checkbox, in every language.
    pub const MICROPHONE_WARNING_HEIGHT: f32 = 126.0;
}

/// The heading over the slider, the mode's one name on Linux and on Windows. It names the
/// original FxSound by its maker: CrossFX has a Windows build of its own, so "like Windows" would
/// no longer say which program the mode follows.
pub const LIKE_ORIGINAL_TITLE: &str = "Like the original FxSound LLC";
/// The slider's tooltip: what no level takes away. Shown unless help tips are hidden.
pub const LIKE_ORIGINAL_TIP: &str = "Always kept: the preset trash and autosave, CrossFX's own \
fixes, click-free switching and the command line. No setting is deleted.";
/// The same tooltip where CrossFX serves D-Bus ([`Platform::dbus`]), which no level takes away
/// either.
pub const LIKE_ORIGINAL_TIP_DBUS: &str = "Always kept: the preset trash and autosave, CrossFX's \
own fixes, click-free switching, the command line and D-Bus. No setting is deleted.";

/// The line under the position `shown`: [`WindowsParity::hint`]'s, the same on both platforms.
#[must_use]
pub fn parity_hint(shown: WindowsParity) -> String {
    tr(shown.hint())
}

/// The heading, «Like the original FxSound LLC».
#[must_use]
pub fn parity_title() -> String {
    tr(LIKE_ORIGINAL_TITLE)
}

/// The checkbox of CrossFX's hook in WirePlumber.
pub const WIREPLUMBER_HOOK: &str = "Smooth moves in WirePlumber";
/// The line under it: what it does, and whose settings it changes.
pub const WIREPLUMBER_HOOK_HINT: &str = "Fades the sound WirePlumber moves, as when the desktop picks another device. Changes WirePlumber's settings.";
/// The line under it where there is no WirePlumber 0.5.
pub const WIREPLUMBER_TOO_OLD: &str = "Needs WirePlumber 0.5 or newer.";
/// The line under it once it was ticked or unticked, until WirePlumber restarts.
pub const WIREPLUMBER_RESTART_DUE: &str = "WirePlumber takes the change when it restarts.";
/// The line under it when a restart was asked for and did not happen.
pub const WIREPLUMBER_RESTART_FAILED: &str =
    "WirePlumber could not be restarted here. It takes the change at your next login.";
/// The button that restarts WirePlumber, after asking.
pub const RESTART_WIREPLUMBER: &str = "Restart WirePlumber";

/// The checkbox that allows the microphone where it is not shown by default
/// ([`Platform::microphone_by_default`]; Windows in 1.0, neither platform since 1.1.0):
/// `Settings::windows_microphone`.
pub const MICROPHONE_PROCESSING: &str = "Microphone processing";
/// The warning under it, always shown where the checkbox is: what keeps a call free of echo, and
/// what the lane needs. 1.0's text said CrossFX did not cancel echo on Windows yet; since 1.1.0 it
/// does, so the warning points at the canceller instead (integration design §7.1).
pub const MICROPHONE_PROCESSING_WARNING: &str = "In calls, keep “Echo cancellation” on in the \
Microphone settings: without it the other person may hear themselves. Needs a virtual cable of its \
own (VB-CABLE).";

/// "Smooth moves in WirePlumber": a checkbox the width of the row.
#[must_use]
pub fn wireplumber_hook_rect(pane: Rect) -> Rect {
    let row = parity_row(pane);
    Rect::from_min_size(
        pos2(row.left(), pane.top() + experimental::HOOK_Y),
        vec2(row.width(), experimental::HOOK_HEIGHT),
    )
}

/// The lines under the checkbox, indented to its caption, as the echo canceller's status is.
#[must_use]
pub fn wireplumber_line_rect(pane: Rect) -> Rect {
    let toggle = wireplumber_hook_rect(pane);
    let indent = TICK_BOX_SIDE + TICK_BOX_GAP;
    Rect::from_min_size(
        pos2(toggle.left() + indent, toggle.bottom()),
        vec2(toggle.width() - indent, experimental::HOOK_LINE_HEIGHT),
    )
}

/// "Restart WirePlumber", sized like the reset button (see [`reset_button_size`]), under the
/// lines at the pane's margin, as "Calibrate microphone…" is under the echo canceller's.
#[must_use]
pub fn restart_wireplumber_rect(pane: Rect, size: Vec2) -> Rect {
    Rect::from_min_size(
        pos2(
            parity_row(pane).left(),
            wireplumber_line_rect(pane).bottom() + experimental::GAP_BEFORE_RESTART,
        ),
        size,
    )
}

/// "Microphone processing": a checkbox the width of the row, where the hook is on Linux.
#[must_use]
pub fn microphone_processing_rect(pane: Rect) -> Rect {
    let row = parity_row(pane);
    Rect::from_min_size(
        pos2(row.left(), pane.top() + experimental::MICROPHONE_Y),
        vec2(row.width(), experimental::HOOK_HEIGHT),
    )
}

/// The warning under it, indented to its caption, as the hook's lines are.
#[must_use]
pub fn microphone_warning_rect(pane: Rect) -> Rect {
    let toggle = microphone_processing_rect(pane);
    let indent = TICK_BOX_SIDE + TICK_BOX_GAP;
    Rect::from_min_size(
        pos2(toggle.left() + indent, toggle.bottom()),
        vec2(
            toggle.width() - indent,
            experimental::MICROPHONE_WARNING_HEIGHT,
        ),
    )
}

impl WirePlumberHook {
    /// The line under the checkbox, untranslated.
    #[must_use]
    pub const fn line(self) -> &'static str {
        match (self.available, self.restart) {
            (_, WirePlumberRestart::Due) => WIREPLUMBER_RESTART_DUE,
            (_, WirePlumberRestart::Failed) => WIREPLUMBER_RESTART_FAILED,
            (false, WirePlumberRestart::NotNeeded) => WIREPLUMBER_TOO_OLD,
            (true, WirePlumberRestart::NotNeeded) => WIREPLUMBER_HOOK_HINT,
        }
    }
}

/// The row the heading, the labels and the hint share: the pane less a margin each side.
#[must_use]
pub fn parity_row(pane: Rect) -> Rect {
    Rect::from_min_max(
        pos2(pane.left() + X_MARGIN, pane.top()),
        pos2(pane.right() - X_MARGIN, pane.bottom()),
    )
}

/// The heading, "Like the original FxSound LLC".
#[must_use]
pub fn parity_heading_rect(pane: Rect) -> Rect {
    let row = parity_row(pane);
    Rect::from_min_size(
        pos2(row.left(), pane.top() + experimental::HEADING_Y),
        vec2(row.width(), experimental::HEADING_HEIGHT),
    )
}

/// The label of position `index`: the row in equal columns, one per position offered
/// ([`WindowsParity::SLIDER_LEVELS`]: three in 0.5.0; Everything is a fourth from 0.6.0).
#[must_use]
pub fn parity_label_rect(pane: Rect, index: usize) -> Rect {
    let row = parity_row(pane);
    let column = row.width() / WindowsParity::SLIDER_LEVELS.len() as f32;
    Rect::from_min_size(
        pos2(
            row.left() + index as f32 * column,
            pane.top() + experimental::LABELS_Y,
        ),
        vec2(column, experimental::LABELS_HEIGHT),
    )
}

/// The slider: sized so that its track runs from the first label's centre to the last's, and
/// each of its positions sits over its own label.
#[must_use]
pub fn parity_slider_rect(pane: Rect) -> Rect {
    let first = parity_label_rect(pane, 0).center().x;
    let last = parity_label_rect(pane, WindowsParity::SLIDER_LEVELS.len() - 1)
        .center()
        .x;
    // `slider::track_rect` starts the track one thumb radius in and ends it five short.
    Rect::from_min_size(
        pos2(
            first - slider::THUMB_RADIUS,
            pane.top() + experimental::SLIDER_Y,
        ),
        vec2(
            last - first + slider::THUMB_RADIUS * 6.0,
            experimental::SLIDER_HEIGHT,
        ),
    )
}

/// The one line under the labels that says what the position does.
#[must_use]
pub fn parity_hint_rect(pane: Rect) -> Rect {
    let row = parity_row(pane);
    Rect::from_min_size(
        pos2(row.left(), pane.top() + experimental::HINT_Y),
        vec2(row.width(), experimental::HINT_HEIGHT),
    )
}

/// Where a drag of the «Like the original FxSound LLC» thumb is, while the button is held, and the
/// frame that last saw it held on the slider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ParityDrag {
    level: WindowsParity,
    /// [`egui::Context::cumulative_frame_nr`] of the last frame the pane was drawn with the
    /// button held on the slider. A let-go counts only on the frame straight after it: a preview
    /// any older belongs to a drag the pane stopped seeing (Settings closed, another tab, the
    /// window hidden) and is dropped unapplied.
    seen: u64,
}

/// Where [`experimental_pane`] keeps its [`ParityDrag`] between frames.
fn parity_drag_id(id: Id) -> Id {
    id.with("parity-drag")
}

/// «Как в оригинальном FxSound LLC» / "Like the original FxSound LLC": the positions offered, Off
/// to Interface and sound in 0.5.0 ([`WindowsParity::SLIDER_LEVELS`]; Everything arrives in 0.6.0).
///
/// Nothing is applied while a drag is on its way: the pane remembers where the thumb is until the
/// pointer lets go, and shows that position's label and hint meanwhile, so a drag from Off to
/// Interface and sound never passes Interface on to the application, and one cut short — Escape
/// with the button held, the pane closed or not drawn before the let-go — passes nothing on at
/// all ([`ParityDrag`]). A click on a
/// position or on its label, an arrow key, a wheel notch and a right-click (back to Off, as every
/// slider resets) apply at once.
#[allow(clippy::too_many_arguments)]
fn experimental_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let current = state.settings.windows_parity;
    let heading = parity_title();
    draw_truncated(
        ui.painter(),
        &heading,
        normal_font(),
        palette.color(FxColor::HighlightedText),
        parity_heading_rect(pane),
        Align2::LEFT_CENTER,
    );

    let preview_id = parity_drag_id(id);
    let frame = ui.ctx().cumulative_frame_nr();
    let preview = match ui.data(|d| d.get_temp::<ParityDrag>(preview_id)) {
        Some(drag) if drag.seen + 1 >= frame => Some(drag.level),
        Some(_) => {
            // A drag the pane lost sight of before it let go: nothing was chosen.
            ui.data_mut(|d| d.remove::<ParityDrag>(preview_id));
            None
        }
        None => None,
    };
    // A level past the last position offered — Everything, which a later version's
    // settings.toml may hold and this one runs as Interface and sound — shows at the last.
    let shown = preview.unwrap_or(current).offered_or_below();
    let mut position = shown.index() as f32;
    let last = (WindowsParity::SLIDER_LEVELS.len() - 1) as f32;
    let mut slider = FxSlider::new(&mut position, 0.0, last, 1.0)
        .default_value(0.0)
        .resets(true)
        .show(
            ui,
            parity_slider_rect(pane),
            palette,
            assets,
            id.with("parity"),
        );
    let moved = WindowsParity::from_index(position.round().max(0.0) as usize);
    let mut chosen = None;
    if slider.is_pointer_button_down_on() {
        if moved != shown || preview.is_some() {
            let drag = ParityDrag {
                level: moved,
                seen: frame,
            };
            ui.data_mut(|d| d.insert_temp(preview_id, drag));
        }
    } else if preview.is_some() {
        ui.data_mut(|d| d.remove::<ParityDrag>(preview_id));
        // The drag let go: this is the position it chose. With the button still held it was
        // Escape that ended it (egui aborts a drag on Escape), and a drag cancelled chooses
        // nothing.
        if !ui.input(|i| i.pointer.primary_down()) {
            chosen = Some(moved);
        }
    } else if slider.changed() {
        chosen = Some(moved);
    }
    let shown = if chosen.is_some() || slider.is_pointer_button_down_on() {
        moved
    } else {
        shown
    };

    let hint = parity_hint(shown);
    let label = tr(shown.label());
    slider.widget_info(|| {
        let mut info = egui::WidgetInfo::slider(true, shown.index() as f64, &heading);
        info.current_text_value = Some(label.clone());
        info.hint_text = Some(hint.clone());
        info
    });
    if !state.settings.hide_help_tooltips {
        // D-Bus is kept where there is one to keep.
        let kept = if state.platform.dbus {
            tr(LIKE_ORIGINAL_TIP_DBUS)
        } else {
            tr(LIKE_ORIGINAL_TIP)
        };
        slider = slider.on_hover_text(icon_button::tooltip_text(
            &slider::with_reset_tip(Some(&kept)),
            palette,
        ));
    }
    let _ = slider;

    for level in WindowsParity::SLIDER_LEVELS {
        let rect = parity_label_rect(pane, level.index());
        let colour = if level == shown {
            palette.color(FxColor::HighlightedText)
        } else {
            palette.color(FxColor::DefaultText)
        };
        draw_centred_wrapped(ui.painter(), &tr(level.label()), small_font(), colour, rect);
        let click = ui.interact(
            rect,
            id.with(("parity-label", level.index())),
            Sense::click(),
        );
        if click.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if click.clicked() {
            chosen = Some(level);
        }
    }

    super::draw_fitted(
        ui.painter(),
        &hint,
        small_font(),
        palette.color(FxColor::DefaultText),
        parity_hint_rect(pane),
        Align2::LEFT_CENTER,
    );

    if let Some(level) = chosen
        && level != current
    {
        response.push(SettingsAction::SetWindowsParity(level));
    }

    // Where there is no WirePlumber, there is nothing to make smooth.
    if state.platform.wireplumber {
        wireplumber_hook(ui, pane, state.wireplumber_hook, palette, id, response);
    }
    // Where the microphone is not an ordinary feature, it waits to be allowed.
    if !state.platform.microphone_by_default {
        microphone_processing(ui, pane, state, palette, id, response);
    }
    // Where CrossFX can reach the sound in more than one way, the way is the user's to choose.
    if state.platform.audio_modes && state.platform.microphone_by_default {
        super::mode_pane::show(ui, pane, state, palette, id, response);
    }
}

/// «Обработка микрофона» / "Microphone processing" and the warning under it, which is always
/// there: ticked or not, it says what keeps a call free of echo.
fn microphone_processing(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let on = state.settings.windows_microphone;
    if toggle(
        ui,
        microphone_processing_rect(pane),
        &tr(MICROPHONE_PROCESSING),
        on,
        true,
        palette,
        id.with("microphone-processing"),
    ) {
        response.push(SettingsAction::SetWindowsMicrophone(!on));
    }
    draw_wrapped(
        ui.painter(),
        &tr(MICROPHONE_PROCESSING_WARNING),
        small_font(),
        palette.color(FxColor::HintText),
        microphone_warning_rect(pane),
    );
}

/// "Smooth moves in WirePlumber", the line under it, and "Restart WirePlumber" while a restart is
/// due (roadmap 0.5.0 §7, D5). Greyed out without WirePlumber 0.5 — ticked all the same if the
/// hook is there, so that it can still be taken away.
fn wireplumber_hook(
    ui: &mut Ui,
    pane: Rect,
    hook: WirePlumberHook,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    if toggle(
        ui,
        wireplumber_hook_rect(pane),
        &tr(WIREPLUMBER_HOOK),
        hook.on,
        hook.available || hook.on,
        palette,
        id.with("wireplumber-hook"),
    ) {
        response.push(SettingsAction::SetWirePlumberHook(!hook.on));
    }
    draw_wrapped(
        ui.painter(),
        &tr(hook.line()),
        small_font(),
        palette.color(FxColor::HintText),
        wireplumber_line_rect(pane),
    );
    if hook.restart == WirePlumberRestart::Due {
        let label = tr(RESTART_WIREPLUMBER);
        let text_width = ui
            .painter()
            .layout_no_wrap(label.clone(), normal_font(), Color32::PLACEHOLDER)
            .size()
            .x;
        let button = restart_wireplumber_rect(pane, reset_button_size(&label, text_width));
        if TextButton::new(&label)
            .show(ui, button, palette, id.with("restart-wireplumber"))
            .clicked()
        {
            response.push(SettingsAction::RestartWirePlumber);
        }
    }
}

/// `text` wrapped to `rect`'s width with each line centred in it, from its top, clipped to it.
/// Returns the size the text came out at.
fn draw_centred_wrapped(
    painter: &egui::Painter,
    text: &str,
    font: egui::FontId,
    colour: Color32,
    rect: Rect,
) -> Vec2 {
    let galley = centred_wrapped(painter.ctx(), text, font, colour, rect.width());
    let size = galley.size();
    painter
        .with_clip_rect(rect)
        .galley(pos2(rect.center().x, rect.top()), galley, colour);
    size
}

/// The galley [`draw_centred_wrapped`] draws: `text` wrapped at `width`, its lines centred on x 0.
fn centred_wrapped(
    ctx: &Context,
    text: &str,
    font: egui::FontId,
    colour: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(font, colour),
    );
    job.wrap.max_width = width.max(0.0);
    job.halign = egui::Align::Center;
    ctx.fonts_mut(|fonts| fonts.layout_job(job))
}

// =============================================================================================
// Browser pane (item 3.10, `speed-modes/design.md` §3.3, §5.2)
// =============================================================================================
//
// The speed modes' settings and the browser script, for everyone (the owner's answers 9.8 a and
// 9.15 b): the switch that hides the speed modes, the rate of each rate mode and the reverb's
// strength, the remember switch, what the script is doing, the three buttons and the notes. Laid
// out top to bottom as one column ([`browser_layout`]) and drawn in a scroll area under the
// title, because its height depends on what there is to say and on the language.

/// «Показывать режимы скорости»: unticked hides the speed modes everywhere but in this tab, and
/// stops CrossFX's local server.
pub const SHOW_SPEED_MODES: &str = "Show the speed modes";
/// The line under it.
pub const SHOW_SPEED_MODES_NOTE: &str = "When off, the speed modes leave the window, the menu \
                                         and the tray, players in the browser play at normal \
                                         speed, and CrossFX stops its local server for the \
                                         browser script.";
/// The caption over the three-way picker.
pub const SPEED_PICKER_CAPTION: &str = "Adjust the mode:";
/// The strength's caption while it applies to Slowed + Reverb alone, whichever mode is picked.
pub const REVERB_STRENGTH_OF: &str = "Reverb strength (%s)";
/// «Запоминать режим скорости после перезапуска» (the owner's answer 9.5).
pub const REMEMBER_SPEED_MODE: &str = "Remember the speed mode after a restart";
/// The line under it (answers 9.5 and 9.N3 a).
pub const REMEMBER_SPEED_MODE_NOTE: &str = "When on, CrossFX starts with the last speed mode, \
                                            and the tray icon shows a mark while the mode is not \
                                            Normal.";
/// The status's first line while a script polls.
pub const SCRIPT_CONNECTED: &str = "Connected, script revision %s";
/// The key was made anew: every copy installed before is shut out (design §2.4).
pub const SCRIPT_KEY_LOST: &str = "The script's key was lost: install the script again.";
/// The heading of the short checklist under "never seen" and "silent" (design §2.4, §5.3).
pub const SCRIPT_CHECKLIST: &str = "If the script does not connect, check:";
/// A manager CrossFX does not support runs the script (`unsupported_handlers`, design §2.1).
pub const UNSUPPORTED_MANAGER: &str = "The script runs in a manager CrossFX does not support, \
                                       which may update it over plain HTTP from 127.0.0.1: \
                                       remove the script there and use %s.";
/// Requests under a dead install link: Greasemonkey 4's update check (design §2.4).
pub const GREASEMONKEY_UNSUPPORTED: &str =
    "Greasemonkey is not supported: remove the script there and use %s.";
/// A ScriptCat frame polls while ScriptCat is not official (design §2.1, 9.N2).
pub const SCRIPTCAT_UNOFFICIAL: &str = "ScriptCat is not officially supported: it should work, \
                                        but not every CrossFX check has confirmed it (see the \
                                        README). More reliable: %s.";
/// The install button (design §5.2, item 5).
pub const INSTALL_BROWSER_SCRIPT: &str = "Install the browser script…";
/// It, while a polling script is older than the one served.
pub const UPDATE_BROWSER_SCRIPT: &str = "Update the browser script…";
/// It, after the key was made anew.
pub const INSTALL_AGAIN: &str = "Install again…";
/// «Проверить» (item 6): the landing page only.
pub const CHECK_SCRIPT: &str = "Check";
/// Its hover note.
pub const CHECK_SCRIPT_TIP: &str =
    "Opens a CrossFX page in the browser that checks whether the script answers there.";
/// «Скопировать ссылку» (item 7): the landing page's link on the clipboard, nothing opened.
pub const COPY_LINK: &str = "Copy link";
/// Its hover note.
pub const COPY_LINK_TIP: &str = "Copies the link of a CrossFX page that installs the script, for \
                                 a browser that is not your default one.";
/// What «Скопировать ссылку» came to.
pub const LINK_COPIED: &str = "Link copied";
/// How long the line under the buttons («Ссылка скопирована», or why no page could be opened)
/// stays up, unless the connection it speaks of changes first (review ua6).
pub const BROWSER_MESSAGE_LIFETIME: std::time::Duration = std::time::Duration::from_secs(8);
/// The managers line (item 8): the list follows `SCRIPTCAT_STATUS`.
pub const NEEDS_MANAGER: &str = "Needs a script manager: %s.";
/// The Chromium switch (item 8).
pub const CHROMIUM_SWITCH: &str = "In Chrome, Edge, Brave and other Chromium browsers, turn on \
                                   “Allow User Scripts” for the manager once (Opera: also \
                                   Developer mode).";
/// The checklists' last line, here and on the install page.
pub const TABS_RELOADED: &str = "the tabs with players are reloaded after installing (F5); if that \
     is not enough, the browser has been closed completely and opened again.";
/// Reload the tabs (item 8).
pub const RELOAD_TABS: &str = "Reload open tabs after installing.";
/// One manager only (item 8).
pub const ONE_MANAGER: &str = "Install the script in one manager only.";
/// A site at normal speed (item 8); `%s` is [`SITES`].
pub const PER_SITE: &str = "To keep a site at normal speed, add a rule for it under “%s”.";
/// Removal (item 9).
pub const REMOVE_SCRIPT: &str = "To remove the script, delete “CrossFX speed modes” in the \
                                 manager. Uninstalling CrossFX does not remove it: without \
                                 CrossFX, players play at normal speed, and after 14 days the \
                                 script goes to sleep.";
/// The reverb's scope where the applications share one output lane: Linux keeps the whole output
/// (the owner's answer 2), so nothing more is promised there (item 10, fix r-4).
pub const REVERB_SCOPE_LINUX: &str = "Where the browser cannot add the reverb itself, CrossFX \
                                      adds it to everything it plays.";
/// The same where there are no per-application presets yet (Windows).
pub const REVERB_SCOPE_WINDOWS: &str = "Where the browser cannot add the reverb itself, CrossFX \
                                        adds it to everything it plays until per-application \
                                        presets arrive.";

/// The gap between two items of one group.
pub const BROWSER_GAP: f32 = 6.0;
/// The gap between two groups.
pub const BROWSER_GROUP_GAP: f32 = 16.0;
/// A switch's row.
pub const BROWSER_SWITCH_HEIGHT: f32 = 24.0;
/// The picker's row.
pub const BROWSER_PICKER_HEIGHT: f32 = 28.0;
/// The quick values' row.
pub const BROWSER_QUICK_HEIGHT: f32 = 26.0;
/// A caption with its value at the right.
pub const BROWSER_VALUE_HEIGHT: f32 = 18.0;
/// A slider's row.
pub const BROWSER_SLIDER_HEIGHT: f32 = 20.0;
/// A text button's height.
pub const BROWSER_BUTTON_HEIGHT: f32 = 30.0;
/// A text button's room either side of its label.
pub const BROWSER_BUTTON_PAD: f32 = 14.0;
/// The gap between two buttons of a row, and between two rows of buttons.
pub const BROWSER_BUTTON_GAP: f32 = 8.0;
/// How narrow a text button gets.
pub const BROWSER_BUTTON_MIN: f32 = 72.0;
/// How far below the pane's title the scroll area begins.
pub const BROWSER_TOP_GAP: f32 = 10.0;
/// The room kept at the right of the column for the scroll bar.
pub const BROWSER_SCROLL_BAR: f32 = 12.0;
/// The picker's labels, in points.
pub const PICKER_LABEL_PX: f32 = 13.0;
/// How far inside a picker segment its label keeps, each side.
pub const PICKER_LABEL_PAD: f32 = 6.0;
/// The gap between two quick values.
pub const QUICK_GAP: f32 = 6.0;
/// How wide a quick value gets at most.
pub const QUICK_MAX: f32 = 72.0;

/// The rate modes, in the picker's order: «Замедленный / Ускоренный / Замедленный + реверб».
pub const PICKER_MODES: [SpeedMode; 3] =
    [SpeedMode::Slowed, SpeedMode::Speed, SpeedMode::SlowedReverb];

/// How a text of the pane is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserTone {
    /// A group's caption: the normal font, highlighted.
    Heading,
    /// A status line or a warning: the small font, in the text colour.
    Status,
    /// A note: the small font, in the hint colour.
    Note,
}

/// One item of the pane, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserItem {
    /// «Показывать режимы скорости».
    ShowSwitch,
    /// A text wrapped to the column.
    Text { text: String, tone: BrowserTone },
    /// The three-way picker of the rate mode the controls under it edit.
    Picker,
    /// The picked mode's quick values.
    QuickValues,
    /// «Скорость» and the picked mode's rate.
    RateValue,
    /// Its slider.
    RateSlider,
    /// «Сила реверберации (Замедленный + реверб)» and the strength; the mode is not named once
    /// another one has the reverb too.
    StrengthValue,
    /// Its slider.
    StrengthSlider,
    /// «По умолчанию».
    Defaults,
    /// «Запоминать режим скорости после перезапуска».
    RememberSwitch,
    /// The five reverb types, in [`ReverbAlgorithm::ALL`] order.
    ReverbAlgorithm,
    /// One of the six acoustic sliders of the chosen reverb type (the seventh is the strength).
    ReverbSlider(ReverbField),
    /// The reset button for the chosen reverb type's defaults.
    ReverbReset,
    /// The install, check and copy-link buttons.
    Buttons,
    /// An addition of 1.3.0.
    Extra(ExtraItem),
    /// The gap between two groups.
    Gap,
}

/// The six acoustic sliders of Slowed + Reverb's chosen type; the seventh slider is the existing
/// reverb strength (wet/dry mix) above them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReverbField {
    /// Decay time RT60, seconds.
    Rt60,
    /// Pre-delay, milliseconds.
    PreDelay,
    /// Damping corner, Hz.
    Damping,
    /// Low cut (high-pass) corner, Hz.
    LowCut,
    /// High cut (low-pass) corner, Hz.
    HighCut,
    /// Stereo width multiplier.
    StereoWidth,
}

/// The configuration the reverb controls show and edit: the stored one, except for the
/// untouched default Hall, whose values are the effective legacy Hall resolution for the
/// current strength and tuning (`CROSSFX_HALL_TUNE`: RT60 decay, pre-delay, damping, high-pass,
/// low-pass and width) rather than the stored 2.64 s placeholder and default constants. Reading
/// it keeps the displayed value honest; editing a slider starts from it, so the first edit of
/// another field keeps the decaying tail and acoustic corners it had instead of jumping to
/// 2.64 s or the untuned defaults. (`wet_db` has no field in `ReverbConfig`: the custom curve
/// always uses the standard strength mapping; the dev tuning variable's `wet_db` belongs to
/// the legacy Hall path alone.)
fn effective_reverb_config(settings: &Settings) -> ReverbConfig {
    let config = settings.reverb_config();
    if config.is_default() {
        let strength = settings.reverb_strength().percent();
        let resolved = config.resolve(strength);
        ReverbConfig {
            algorithm: ReverbAlgorithm::Hall,
            rt60_s: resolved.rt60_s,
            pre_delay_ms: resolved.pre_delay_ms,
            damping_hz: resolved.damping_hz,
            hp_hz: resolved.hp_hz,
            lp_hz: resolved.lp_hz,
            stereo_width: resolved.stereo_width,
        }
    } else {
        config
    }
}

impl ReverbField {
    /// The six fields, top to bottom.
    pub const ALL: [Self; 6] = [
        Self::Rt60,
        Self::PreDelay,
        Self::Damping,
        Self::LowCut,
        Self::HighCut,
        Self::StereoWidth,
    ];

    /// The caption, a translation key.
    #[must_use]
    pub const fn caption(self) -> &'static str {
        match self {
            Self::Rt60 => "Decay (RT60)",
            Self::PreDelay => "Pre-delay",
            Self::Damping => "Damping",
            Self::LowCut => "Low cut",
            Self::HighCut => "High cut",
            Self::StereoWidth => "Stereo width",
        }
    }

    fn range(self) -> std::ops::RangeInclusive<f64> {
        let to_f64 = |range: std::ops::RangeInclusive<f32>| {
            f64::from(*range.start())..=f64::from(*range.end())
        };
        match self {
            Self::Rt60 => to_f64(RT60_RANGE),
            Self::PreDelay => to_f64(PRE_DELAY_RANGE_MS),
            Self::Damping => to_f64(DAMPING_RANGE_HZ),
            Self::LowCut => to_f64(HIGH_PASS_RANGE_HZ),
            Self::HighCut => to_f64(LOW_PASS_RANGE_HZ),
            Self::StereoWidth => to_f64(STEREO_WIDTH_RANGE),
        }
    }

    fn step(self) -> f64 {
        match self {
            Self::Rt60 => 0.01,
            Self::PreDelay => 1.0,
            Self::Damping => 1.0,
            Self::LowCut => 10.0,
            Self::HighCut => 100.0,
            Self::StereoWidth => 0.05,
        }
    }

    fn get(self, config: &ReverbConfig) -> f64 {
        f64::from(match self {
            Self::Rt60 => config.rt60_s,
            Self::PreDelay => config.pre_delay_ms,
            Self::Damping => config.damping_hz,
            Self::LowCut => config.hp_hz,
            Self::HighCut => config.lp_hz,
            Self::StereoWidth => config.stereo_width,
        })
    }

    fn set(self, mut config: ReverbConfig, value: f64) -> ReverbConfig {
        #[allow(clippy::cast_possible_truncation)]
        let value = value as f32;
        match self {
            Self::Rt60 => config.rt60_s = value,
            Self::PreDelay => config.pre_delay_ms = value,
            Self::Damping => config.damping_hz = value,
            Self::LowCut => config.hp_hz = value,
            Self::HighCut => config.lp_hz = value,
            Self::StereoWidth => config.stereo_width = value,
        }
        config.sanitised()
    }

    fn value_text(self, config: &ReverbConfig) -> String {
        match self {
            Self::Rt60 => format!("{:.2} s", config.rt60_s),
            Self::PreDelay => format!("{:.0} ms", config.pre_delay_ms),
            Self::Damping => format!("{:.0} Hz", config.damping_hz),
            Self::LowCut => format!("{:.0} Hz", config.hp_hz),
            Self::HighCut => format!("{:.0} Hz", config.lp_hz),
            Self::StereoWidth => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let percent = (config.stereo_width * 100.0).round().clamp(0.0, 200.0) as u8;
                crate::speed::percent_text(percent)
            }
        }
    }
}

/// The five equal segments of the reverb-type selector in its row, in
/// [`ReverbAlgorithm::ALL`] order.
#[must_use]
pub fn reverb_algorithm_segments(row: Rect) -> [(ReverbAlgorithm, Rect); 5] {
    let width = row.width() / 5.0;
    let mut at = 0.0_f32;
    ReverbAlgorithm::ALL.map(|algorithm| {
        let left = row.left() + width * at;
        at += 1.0;
        (
            algorithm,
            Rect::from_min_max(pos2(left, row.top()), pos2(left + width, row.bottom())),
        )
    })
}

/// The reset button's rectangle in a row of `width`.
#[must_use]
pub fn reverb_reset_rect(ctx: &Context, label: &str, row: Rect) -> Rect {
    Rect::from_min_size(
        row.min,
        vec2(
            browser_button_width(ctx, label, row.width()),
            BROWSER_BUTTON_HEIGHT,
        ),
    )
}

/// A button of the pane's button row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserButton {
    /// «Установить скрипт для браузера…» / «Обновить…» / «Установить заново…».
    Install,
    /// «Проверить».
    Check,
    /// «Скопировать ссылку».
    CopyLink,
}

/// The install button's label (design §5.2, item 5): «Установить заново…» after a key change,
/// «Обновить скрипт для браузера…» while a polling script is older than the one served, else
/// «Установить скрипт для браузера…».
#[must_use]
pub fn install_label(tr: Translate<'_>, browser: &BrowserSummary) -> String {
    if browser.key_lost {
        tr(INSTALL_AGAIN)
    } else if browser
        .oldest_script
        .is_some_and(|oldest| oldest < browser.script)
    {
        tr(UPDATE_BROWSER_SCRIPT)
    } else {
        tr(INSTALL_BROWSER_SCRIPT)
    }
}

/// The three buttons' labels, in their order.
#[must_use]
pub fn browser_button_labels(
    tr: Translate<'_>,
    browser: &BrowserSummary,
) -> [(BrowserButton, String); 3] {
    [
        (BrowserButton::Install, install_label(tr, browser)),
        (BrowserButton::Check, tr(CHECK_SCRIPT)),
        (BrowserButton::CopyLink, tr(COPY_LINK)),
    ]
}

/// The managers every recommendation names (`BrowserSummary::managers`), or the two-name form
/// before the app has said.
fn managers(tr: Translate<'_>, browser: &BrowserSummary) -> String {
    if browser.managers.is_empty() {
        tr("Tampermonkey or Violentmonkey")
    } else {
        browser.managers.clone()
    }
}

/// `text` with its `%s` filled.
fn filled(text: String, arg: &str) -> String {
    text.replacen("%s", arg, 1)
}

/// Whether the short checklist is shown: no frame polls, the ports are free, and the script was
/// never seen or has been silent for a day or more (design §2.4).
#[must_use]
pub fn shows_checklist(browser: &BrowserSummary) -> bool {
    browser.frames == 0
        && !browser.ports_busy
        && (browser.script_seen == 0 || browser.last_seen_days.is_some_and(|days| days >= 1))
}

/// What the pane shows, top to bottom (design §5.2, items 1–10), in the translation `tr`.
///
/// While no script has ever connected, or the one that did does not answer
/// ([`BrowserSummary::script_missing`], the rule that greys the speed modes), the pane is where the user is sent to install one, so the status and the
/// buttons come right under the switch, in sight without scrolling in every language, then the
/// manager and the browser switch they need (live check, b4).
#[must_use]
pub fn browser_items(tr: Translate<'_>, state: &SettingsState) -> Vec<BrowserItem> {
    browser_items_with(tr, state, &Editing::default())
}

/// [`browser_items`] with what the user has begun in the pane.
#[must_use]
pub fn browser_items_with(
    tr: Translate<'_>,
    state: &SettingsState,
    editing: &Editing,
) -> Vec<BrowserItem> {
    let text = |text: String, tone| BrowserItem::Text { text, tone };
    let browser = &state.browser;
    let mut items = vec![
        BrowserItem::ShowSwitch,
        text(tr(SHOW_SPEED_MODES_NOTE), BrowserTone::Note),
    ];
    // Unticked: the switch and its note, nothing else (§5.2).
    if state.settings.speed_modes_off {
        return items;
    }
    items.extend(browser_extras::power_items(tr, state));

    // 5–7. The buttons, and what the last of them came to.
    let mut buttons = vec![BrowserItem::Buttons];
    if browser.script_fetched {
        buttons.push(text(tr(SCRIPT_FETCHED_NOTICE), BrowserTone::Status));
    }
    if let Some(message) = &state.browser_message {
        buttons.push(text(message.clone(), BrowserTone::Status));
    }
    // 8. What the script needs before anything else.
    let needs = [
        filled(tr(NEEDS_MANAGER), &managers(tr, browser)),
        tr(CHROMIUM_SWITCH),
    ]
    .map(|note| text(note, BrowserTone::Note));
    // 8–10. The other notes.
    let notes = [
        tr(RELOAD_TABS),
        tr(ONE_MANAGER),
        filled(tr(PER_SITE), &tr(SITES)),
        tr(REMOVE_SCRIPT),
        if state.platform.app_presets {
            tr(REVERB_SCOPE_LINUX)
        } else {
            tr(REVERB_SCOPE_WINDOWS)
        },
    ]
    .map(|note| text(note, BrowserTone::Note));

    items.push(BrowserItem::Gap);
    if browser.script_missing() {
        items.extend(browser_status_items(tr, state));
        items.extend(buttons);
        items.extend(needs);
        // The switch the first line names is the note right above it here.
        items.extend(browser_checklist(
            browser,
            tr("the browser's “Allow User Scripts” switch for the manager;"),
            tr,
        ));
        items.push(BrowserItem::Gap);
        items.extend(browser_mode_items(tr, state, editing));
    } else {
        items.extend(browser_mode_items(tr, state, editing));
        items.extend(browser_status_items(tr, state));
        items.extend(browser_checklist(
            browser,
            tr("the browser's “Allow User Scripts” switch for the manager (see the steps below);"),
            tr,
        ));
        items.extend(buttons);
        items.push(BrowserItem::Gap);
        items.extend(needs);
    }
    items.extend(notes);
    items
}

/// Items 2 and 3 of the pane, with the gap under them: the speed of each rate mode, the reverb's
/// strength and the chosen type's acoustic sliders, and remembering, with the additions of 1.3.0
/// each beside what it adds to, and the ones for single sites and for the page under them.
fn browser_mode_items(
    tr: Translate<'_>,
    state: &SettingsState,
    editing: &Editing,
) -> Vec<BrowserItem> {
    let text = |text: String, tone| BrowserItem::Text { text, tone };
    let mut items = vec![
        text(tr(SPEED_PICKER_CAPTION), BrowserTone::Heading),
        BrowserItem::Picker,
        BrowserItem::QuickValues,
        BrowserItem::RateValue,
        BrowserItem::RateSlider,
        BrowserItem::StrengthValue,
        BrowserItem::StrengthSlider,
        BrowserItem::Defaults,
        BrowserItem::Gap,
    ];
    items.extend(browser_extras::speed_items(tr, state));
    items.extend([
        BrowserItem::Gap,
        BrowserItem::RememberSwitch,
        text(tr(REMEMBER_SPEED_MODE_NOTE), BrowserTone::Note),
        BrowserItem::Gap,
        text(tr("Reverb type"), BrowserTone::Heading),
        BrowserItem::ReverbAlgorithm,
    ]);
    items.extend(ReverbField::ALL.into_iter().map(BrowserItem::ReverbSlider));
    items.push(BrowserItem::ReverbReset);
    items.push(BrowserItem::Gap);
    items.extend(browser_extras::reverb_items(tr, state));
    items.push(BrowserItem::Gap);
    items.extend(browser_extras::page_items(tr, state, editing));
    items
}

/// Item 4 of the pane: what the script is doing, and what is wrong with it.
fn browser_status_items(tr: Translate<'_>, state: &SettingsState) -> Vec<BrowserItem> {
    let text = |text: String, tone| BrowserItem::Text { text, tone };
    let browser = &state.browser;
    let mut items = Vec::new();
    if browser.frames > 0 && !browser.script_silent {
        let revision = browser.oldest_script.unwrap_or(browser.script);
        items.push(text(
            filled(tr(SCRIPT_CONNECTED), &revision.to_string()),
            BrowserTone::Status,
        ));
    }
    let reverb = state.settings.speed_reverb_asked();
    for line in crate::speed::status_lines_for(tr, reverb, browser) {
        items.push(text(line, BrowserTone::Status));
    }
    let list = managers(tr, browser);
    if browser.key_lost {
        items.push(text(tr(SCRIPT_KEY_LOST), BrowserTone::Status));
    }
    if browser.unsupported_handlers > 0 {
        items.push(text(
            filled(tr(UNSUPPORTED_MANAGER), &list),
            BrowserTone::Status,
        ));
    }
    if browser.stale_install_fetches > 0 {
        items.push(text(
            filled(tr(GREASEMONKEY_UNSUPPORTED), &list),
            BrowserTone::Status,
        ));
    }
    if browser.scriptcat_unofficial {
        items.push(text(
            filled(tr(SCRIPTCAT_UNOFFICIAL), &list),
            BrowserTone::Status,
        ));
    }
    items
}

/// The short checklist of item 4 ([`shows_checklist`]), `switch` being its line about the
/// browser's “Allow User Scripts” switch; nothing while it is not shown.
fn browser_checklist(
    browser: &BrowserSummary,
    switch: String,
    tr: Translate<'_>,
) -> Vec<BrowserItem> {
    if !shows_checklist(browser) {
        return Vec::new();
    }
    let note = |text: String| BrowserItem::Text {
        text,
        tone: BrowserTone::Note,
    };
    let mut items = vec![note(tr(SCRIPT_CHECKLIST))];
    items.extend(
        [
            switch,
            tr("the manager's site access: “On all sites”;"),
            tr("the script is turned on in the manager;"),
            tr("this is not a private window;"),
            tr(TABS_RELOADED),
        ]
        .map(|line| note(format!("• {line}"))),
    );
    items
}

/// The font and colour of a text of `tone`.
pub(super) fn browser_text_style(tone: BrowserTone, palette: Palette) -> (egui::FontId, Color32) {
    match tone {
        BrowserTone::Heading => (normal_font(), palette.color(FxColor::HighlightedText)),
        BrowserTone::Status => (small_font(), palette.color(FxColor::DefaultText)),
        BrowserTone::Note => (small_font(), palette.color(FxColor::HintText)),
    }
}

/// The pane's column: under the title, the pane's margin in from its left, and the scroll bar's
/// room short of its right.
#[must_use]
pub fn browser_body_rect(pane: Rect) -> Rect {
    Rect::from_min_max(
        pos2(
            pane.left() + X_MARGIN,
            pane_title_rect(pane).bottom() + BROWSER_TOP_GAP,
        ),
        pos2(pane.right() - X_MARGIN / 2.0, pane.bottom() - Y_MARGIN),
    )
}

/// The width the items are laid out at in `body`: the scroll bar keeps its room.
#[must_use]
pub fn browser_column_width(body: Rect) -> f32 {
    body.width() - BROWSER_SCROLL_BAR
}

/// The pane's items with their rectangles, from `origin` down, `width` wide, and the column's
/// whole height.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserLayout {
    pub items: Vec<(BrowserItem, Rect)>,
    pub height: f32,
}

/// A text button's width for `label`: the label and its room, at least [`BROWSER_BUTTON_MIN`]
/// and at most `room`.
pub(super) fn browser_button_width(ctx: &Context, label: &str, room: f32) -> f32 {
    let text = ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(
                label.to_owned(),
                super::text_button_font(BROWSER_BUTTON_HEIGHT),
                Color32::PLACEHOLDER,
            )
            .size()
            .x
    });
    (text + 2.0 * BROWSER_BUTTON_PAD)
        .max(BROWSER_BUTTON_MIN)
        .min(room)
}

/// The three buttons in `rect`'s width, from its top left, left to right and on to a new row
/// where the next one does not fit.
#[must_use]
pub fn browser_buttons(
    ctx: &Context,
    labels: &[(BrowserButton, String)],
    rect: Rect,
) -> Vec<(BrowserButton, Rect)> {
    let mut placed = Vec::new();
    let mut x = rect.left();
    let mut y = rect.top();
    for (button, label) in labels {
        let width = browser_button_width(ctx, label, rect.width());
        if x > rect.left() && x + width > rect.right() + 0.5 {
            x = rect.left();
            y += BROWSER_BUTTON_HEIGHT + BROWSER_BUTTON_GAP;
        }
        placed.push((
            *button,
            Rect::from_min_size(pos2(x, y), vec2(width, BROWSER_BUTTON_HEIGHT)),
        ));
        x += width + BROWSER_BUTTON_GAP;
    }
    placed
}

/// «По умолчанию»'s rectangle in its row.
#[must_use]
pub fn browser_defaults_rect(ctx: &Context, label: &str, row: Rect) -> Rect {
    Rect::from_min_size(
        row.min,
        vec2(
            browser_button_width(ctx, label, row.width()),
            BROWSER_BUTTON_HEIGHT,
        ),
    )
}

/// The three picker segments in the picker's row, in [`PICKER_MODES`]' order.
#[must_use]
pub fn picker_segments(row: Rect) -> [(SpeedMode, Rect); 3] {
    let width = row.width() / 3.0;
    let mut at = 0.0;
    PICKER_MODES.map(|mode| {
        let left = row.left() + width * at;
        at += 1.0;
        (
            mode,
            Rect::from_min_max(pos2(left, row.top()), pos2(left + width, row.bottom())),
        )
    })
}

/// The quick values of `mode`, of the ordinary speed range or the `wide` one, in their row: equal,
/// at most [`QUICK_MAX`] wide, from the left.
#[must_use]
pub fn quick_value_rects(mode: SpeedMode, wide: bool, row: Rect) -> Vec<(f64, Rect)> {
    let values = mode.quick_values_in(wide);
    if values.is_empty() {
        return Vec::new();
    }
    #[allow(clippy::cast_precision_loss)]
    let count = values.len() as f32;
    let width = ((row.width() - QUICK_GAP * (count - 1.0)) / count).min(QUICK_MAX);
    let mut x = row.left();
    values
        .iter()
        .map(|&value| {
            let rect = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
            x += width + QUICK_GAP;
            (value, rect)
        })
        .collect()
}

/// Lay `items` out from `origin` down, `width` wide, as the pane draws them in the translation
/// `tr` (which the buttons' row needs, to know whether it wraps).
#[must_use]
pub fn browser_layout(
    ctx: &Context,
    tr: Translate<'_>,
    state: &SettingsState,
    items: Vec<BrowserItem>,
    origin: egui::Pos2,
    width: f32,
) -> BrowserLayout {
    let palette = Palette::new(crossfx_core::ThemeMode::Dark);
    let labels = browser_button_labels(tr, &state.browser);
    let mut placed = Vec::with_capacity(items.len());
    let mut y = origin.y;
    let mut after_item = false;
    for item in items {
        if item == BrowserItem::Gap {
            y += BROWSER_GROUP_GAP;
            after_item = false;
            continue;
        }
        if after_item {
            y += BROWSER_GAP;
        }
        let height = match &item {
            BrowserItem::ShowSwitch | BrowserItem::RememberSwitch => BROWSER_SWITCH_HEIGHT,
            BrowserItem::Text { text, tone } => {
                let (font, colour) = browser_text_style(*tone, palette);
                ctx.fonts_mut(|fonts| fonts.layout(text.clone(), font, colour, width))
                    .size()
                    .y
            }
            BrowserItem::Picker => BROWSER_PICKER_HEIGHT,
            BrowserItem::QuickValues => BROWSER_QUICK_HEIGHT,
            BrowserItem::RateValue | BrowserItem::StrengthValue => BROWSER_VALUE_HEIGHT,
            BrowserItem::RateSlider | BrowserItem::StrengthSlider => BROWSER_SLIDER_HEIGHT,
            BrowserItem::ReverbAlgorithm => BROWSER_PICKER_HEIGHT,
            BrowserItem::ReverbSlider(_) => BROWSER_VALUE_HEIGHT + 2.0 + BROWSER_SLIDER_HEIGHT,
            BrowserItem::ReverbReset => BROWSER_BUTTON_HEIGHT,
            BrowserItem::Defaults => BROWSER_BUTTON_HEIGHT,
            BrowserItem::Buttons => {
                let row = Rect::from_min_size(pos2(origin.x, 0.0), vec2(width, 0.0));
                browser_buttons(ctx, &labels, row)
                    .last()
                    .map_or(BROWSER_BUTTON_HEIGHT, |(_, last)| last.bottom())
            }
            BrowserItem::Extra(extra) => browser_extras::height(ctx, tr, extra, width),
            BrowserItem::Gap => 0.0,
        };
        placed.push((
            item,
            Rect::from_min_size(pos2(origin.x, y), vec2(width, height)),
        ));
        y += height;
        after_item = true;
    }
    BrowserLayout {
        items: placed,
        height: y - origin.y,
    }
}

/// Settings ▸ Browser (design §5.2).
fn browser_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let body = browser_body_rect(pane);
    let width = browser_column_width(body);
    let mut editing = if state.settings.speed_modes_off {
        Editing::default()
    } else {
        Editing::load(ui.ctx())
    };
    let begun = editing.clone();
    browser_extras::listen(ui, &state.settings.page_tools, &mut editing, id, response);
    let items = browser_items_with(&tr, state, &editing);
    // Taller than the pane in most states and languages: the column scrolls under the title,
    // its bar thin and in the room the column leaves at the right, as the General pane's.
    ui.scope_builder(
        UiBuilder::new().max_rect(body).id_salt(id.with("browser")),
        |ui| {
            ui.style_mut().spacing.scroll = egui::style::ScrollStyle::thin();
            egui::ScrollArea::vertical()
                .id_salt(id.with("browser-scroll"))
                .auto_shrink([false, false])
                .max_height(body.height())
                .show(ui, |ui| {
                    let origin = ui.cursor().min;
                    let layout = browser_layout(ui.ctx(), &tr, state, items, origin, width);
                    ui.allocate_rect(
                        Rect::from_min_size(origin, vec2(width, layout.height)),
                        Sense::hover(),
                    );
                    for (item, rect) in &layout.items {
                        if let BrowserItem::Extra(extra) = item {
                            browser_extras::show(
                                ui,
                                extra,
                                *rect,
                                state,
                                &mut editing,
                                palette,
                                assets,
                                id,
                                response,
                            );
                        } else {
                            browser_item(ui, item, *rect, state, palette, id, response);
                        }
                    }
                });
        },
    );
    browser_extras::escape(ui, &mut editing);
    if editing != begun {
        // What the column lists has changed with it.
        ui.ctx().request_repaint();
    }
    editing.store(ui.ctx());
}

/// Draw one item of the pane in `rect` and report what was done with it.
#[allow(clippy::too_many_lines)]
fn browser_item(
    ui: &mut Ui,
    item: &BrowserItem,
    rect: Rect,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let settings = &state.settings;
    let picked = state.picked_speed_mode();
    let text_colour = palette.color(FxColor::DefaultText);
    let strong = palette.color(FxColor::HighlightedText);
    match item {
        BrowserItem::ShowSwitch => {
            let shown = !settings.speed_modes_off;
            if toggle(
                ui,
                rect,
                &tr(SHOW_SPEED_MODES),
                shown,
                true,
                palette,
                id.with("show-speed-modes"),
            ) {
                response.push(SettingsAction::SetSpeedModesShown(!shown));
            }
        }
        BrowserItem::RememberSwitch => {
            let on = settings.speed_mode_remember;
            if toggle(
                ui,
                rect,
                &tr(REMEMBER_SPEED_MODE),
                on,
                true,
                palette,
                id.with("remember-speed-mode"),
            ) {
                response.push(SettingsAction::SetSpeedRemember(!on));
            }
        }
        BrowserItem::Text { text, tone } => {
            let (font, colour) = browser_text_style(*tone, palette);
            draw_wrapped(ui.painter(), text, font, colour, rect);
        }
        BrowserItem::Picker => {
            let painter = ui.painter().clone();
            painter.rect_filled(
                rect,
                CornerRadius::same(6),
                palette.color(FxColor::ControlBackground),
            );
            for (mode, segment) in picker_segments(rect) {
                let selected = mode == picked;
                let hit = ui.interact(segment, id.with(("speed-pick", mode.key())), Sense::click());
                if selected {
                    painter.rect_filled(
                        segment.shrink(2.0),
                        CornerRadius::same(5),
                        palette.selection_fill(),
                    );
                } else if hit.hovered() {
                    painter.rect_filled(
                        segment.shrink(2.0),
                        CornerRadius::same(5),
                        palette.color(FxColor::MenuHighlightBackground),
                    );
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                draw_fitted(
                    &painter,
                    &tr(mode.label()),
                    crate::theme::semibold(PICKER_LABEL_PX),
                    if selected { strong } else { text_colour },
                    segment.shrink2(vec2(PICKER_LABEL_PAD, 0.0)),
                    Align2::CENTER_CENTER,
                );
                if hit.clicked() && !selected {
                    response.push(SettingsAction::PickSpeedMode(mode));
                }
            }
            painter.rect_stroke(
                rect,
                CornerRadius::same(6),
                Stroke::new(1.0, palette.divider()),
                StrokeKind::Inside,
            );
        }
        BrowserItem::QuickValues => {
            let current = settings
                .speed_rates()
                .rate(picked)
                .map(crate::speed::hundredths);
            let painter = ui.painter().clone();
            for (value, cell) in quick_value_rects(picked, settings.speed_wide_range, rect) {
                let hundredths = crate::speed::hundredths(value);
                let on = current == Some(hundredths);
                let hit = ui.interact(cell, id.with(("speed-quick", hundredths)), Sense::click());
                let fill = if on {
                    palette.selection_fill()
                } else if hit.hovered() {
                    palette.color(FxColor::MenuHighlightBackground)
                } else {
                    palette.color(FxColor::ControlBackground)
                };
                painter.rect_filled(cell, CornerRadius::same(5), fill);
                draw_fitted(
                    &painter,
                    &crate::speed::rate_text(value),
                    crate::theme::semibold(12.0),
                    if on { strong } else { text_colour },
                    cell.shrink2(vec2(4.0, 0.0)),
                    Align2::CENTER_CENTER,
                );
                if hit.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if hit.clicked() && !on {
                    response.push(SettingsAction::SetSpeedRate {
                        mode: picked,
                        hundredths,
                    });
                }
            }
        }
        BrowserItem::RateValue => {
            let rate = settings.speed_rates().rate(picked).unwrap_or(1.0);
            browser_value_line(
                ui,
                rect,
                &tr("Playback speed"),
                &crate::speed::rate_text(rate),
                palette,
            );
        }
        BrowserItem::StrengthValue => {
            // The strength is Slowed + Reverb's, whichever mode is picked, and every other mode's
            // that has the reverb too.
            let others = browser_extras::REVERB_ALSO_MODES
                .iter()
                .any(|&mode| settings.mode_has_reverb(mode));
            let caption = if others {
                tr("Reverb strength")
            } else {
                filled(tr(REVERB_STRENGTH_OF), &tr(SpeedMode::SlowedReverb.label()))
            };
            browser_value_line(
                ui,
                rect,
                &caption,
                &crate::speed::percent_text(settings.reverb_strength().percent()),
                palette,
            );
        }
        BrowserItem::RateSlider => {
            let Some(rate) = settings.speed_rates().rate(picked) else {
                return;
            };
            let mut value = rate;
            let Some(slider) =
                crate::speed::rate_slider(&mut value, picked, settings.speed_wide_range)
            else {
                return;
            };
            let changed = ui
                .scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                    ui.spacing_mut().slider_width = rect.width();
                    ui.add(slider).changed()
                })
                .inner;
            // Only a move to another step: the slider's own rounding of 0.85 to
            // 0.8500000000000001 is none.
            let hundredths = crate::speed::hundredths(value);
            if changed && hundredths != crate::speed::hundredths(rate) {
                response.push(SettingsAction::SetSpeedRate {
                    mode: picked,
                    hundredths,
                });
            }
        }
        BrowserItem::StrengthSlider => {
            let percent = settings.reverb_strength().percent();
            let mut strength = percent;
            let slider = egui::Slider::new(&mut strength, crate::speed::strength_range())
                .step_by(f64::from(crossfx_core::speed::STRENGTH_STEP))
                .show_value(false);
            let changed = ui
                .scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                    ui.spacing_mut().slider_width = rect.width();
                    ui.add(slider).changed()
                })
                .inner;
            if changed && strength != percent {
                response.push(SettingsAction::SetReverbStrength(strength));
            }
        }
        BrowserItem::Defaults => {
            let label = tr("Default");
            let button = browser_defaults_rect(ui.ctx(), &label, rect);
            if TextButton::new(&label)
                .show(ui, button, palette, id.with("speed-defaults"))
                .clicked()
            {
                if let Some(rate) = picked.default_rate() {
                    response.push(SettingsAction::SetSpeedRate {
                        mode: picked,
                        hundredths: crate::speed::hundredths(rate),
                    });
                }
                if settings.mode_has_reverb(picked) {
                    response.push(SettingsAction::SetReverbStrength(
                        crossfx_core::ReverbStrength::DEFAULT.percent(),
                    ));
                }
            }
        }
        BrowserItem::ReverbAlgorithm => {
            let current = settings.reverb_config().algorithm;
            let painter = ui.painter().clone();
            painter.rect_filled(
                rect,
                CornerRadius::same(6),
                palette.color(FxColor::ControlBackground),
            );
            for (algorithm, segment) in reverb_algorithm_segments(rect) {
                let selected = algorithm == current;
                let label = tr(algorithm.label());
                let hit = ui.interact(
                    segment,
                    id.with(("reverb-alg", algorithm.key())),
                    Sense::click(),
                );
                hit.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, &label)
                });
                if selected {
                    painter.rect_filled(
                        segment.shrink(2.0),
                        CornerRadius::same(5),
                        palette.color(FxColor::ImageButton),
                    );
                } else if hit.hovered() {
                    painter.rect_filled(
                        segment.shrink(2.0),
                        CornerRadius::same(5),
                        palette.color(FxColor::MenuHighlightBackground),
                    );
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                draw_fitted(
                    &painter,
                    &label,
                    crate::theme::semibold(12.0),
                    if selected { strong } else { text_colour },
                    segment.shrink2(vec2(4.0, 0.0)),
                    Align2::CENTER_CENTER,
                );
                if hit.clicked() && !selected {
                    response.push(SettingsAction::SetReverbConfig(
                        ReverbConfig::for_algorithm(algorithm),
                    ));
                }
            }
            painter.rect_stroke(
                rect,
                CornerRadius::same(6),
                Stroke::new(1.0, palette.divider()),
                StrokeKind::Inside,
            );
        }
        BrowserItem::ReverbSlider(field) => {
            let stored = settings.reverb_config();
            let config = effective_reverb_config(settings);
            let caption = tr(field.caption());
            let shown_value = field.value_text(&config);
            let value_rect =
                Rect::from_min_size(rect.min, vec2(rect.width(), BROWSER_VALUE_HEIGHT));
            browser_value_line(ui, value_rect, &caption, &shown_value, palette);
            let slider_rect = Rect::from_min_size(
                pos2(rect.left(), value_rect.bottom() + 2.0),
                vec2(rect.width(), BROWSER_SLIDER_HEIGHT),
            );
            let current = field.get(&config);
            let range = field.range();
            let step = field.step();
            let start = *range.start();
            // Start on the slider's own step grid so its first frame does not round the
            // configured value and report that rounding as a user change.
            let mut value = start + ((current - start) / step).round() * step;
            let (changed, accessible_value) = ui
                .scope_builder(UiBuilder::new().max_rect(slider_rect), |ui| {
                    ui.spacing_mut().slider_width = slider_rect.width();
                    let slider = egui::Slider::new(&mut value, range)
                        .step_by(step)
                        .show_value(false);
                    let slider_response = ui.add(slider);
                    slider_response.widget_info(|| {
                        let mut info = egui::WidgetInfo::slider(true, value, &caption);
                        info.current_text_value = Some(shown_value.clone());
                        info
                    });
                    (slider_response.changed(), value)
                })
                .inner;
            if changed {
                // From the default Hall the first edit materialises the effective RT60 (the
                // strength's decay) on `config` before applying this field's new value.
                let next = field.set(config, accessible_value);
                if next != stored {
                    response.push(SettingsAction::SetReverbConfig(next));
                }
            }
        }
        BrowserItem::ReverbReset => {
            let label = tr("Reset reverb defaults");
            let button = reverb_reset_rect(ui.ctx(), &label, rect);
            if TextButton::new(&label)
                .show(ui, button, palette, id.with("reverb-reset"))
                .clicked()
            {
                let algorithm = settings.reverb_config().algorithm;
                response.push(SettingsAction::SetReverbConfig(
                    ReverbConfig::for_algorithm(algorithm),
                ));
                response.push(SettingsAction::SetReverbStrength(
                    crossfx_core::ReverbStrength::DEFAULT.percent(),
                ));
            }
        }
        BrowserItem::Buttons => {
            let labels = browser_button_labels(&tr, &state.browser);
            for ((button, rect), (_, label)) in browser_buttons(ui.ctx(), &labels, rect)
                .into_iter()
                .zip(&labels)
            {
                let mut clicked = TextButton::new(label).show(
                    ui,
                    rect,
                    palette,
                    id.with(("browser-button", button as u8)),
                );
                if !settings.hide_help_tooltips {
                    let tip = match button {
                        BrowserButton::Install => None,
                        BrowserButton::Check => Some(tr(CHECK_SCRIPT_TIP)),
                        BrowserButton::CopyLink => Some(tr(COPY_LINK_TIP)),
                    };
                    if let Some(tip) = tip {
                        clicked = clicked.on_hover_text(icon_button::tooltip_text(&tip, palette));
                    }
                }
                if clicked.clicked() {
                    response.push(match button {
                        BrowserButton::Install => SettingsAction::InstallBrowserScript,
                        BrowserButton::Check => SettingsAction::CheckBrowserScript,
                        BrowserButton::CopyLink => SettingsAction::CopyBrowserLink,
                    });
                }
            }
        }
        // Drawn by the pane, with what the user has begun there.
        BrowserItem::Extra(_) | BrowserItem::Gap => {}
    }
}

// =============================================================================================
// Assistant pane (MCP, 1.2.0)
// =============================================================================================

/// Settings ▸ Assistant (MCP): the consent switch, the direct data warning, the connection
/// snippet and the limits the assistant works under.
pub const ASSISTANT_INTRO: &str = "CrossFX can be asked to control the sound of your speakers \
                                     from an AI assistant that supports MCP (Claude Desktop, \
                                     Cursor, VS Code and others). There is no network port: the \
                                     assistant starts crossfx --mcp itself, and it talks to the \
                                     running CrossFX over its protected local control channel.";
/// The consent switch.
pub const ASSISTANT_ALLOW: &str = "Allow the assistant to control CrossFX";
/// The line under the switch while it is off.
pub const ASSISTANT_OFF_NOTE: &str = "The assistant will be refused while this switch is off.";
/// The direct data warning: names of devices and playing programs reach the assistant.
pub const ASSISTANT_DATA_WARNING: &str = "Warning: the assistant receives the names of your \
                                           playback devices and of the programs playing now, and \
                                           those names are sent to the assistant's service. \
                                           CrossFX does not open a network port and does not send \
                                           files, the microphone or passwords to the assistant.";
/// The heading over the configuration snippet.
pub const ASSISTANT_CONNECTION: &str = "Connection";
/// What to do with the snippet.
pub const ASSISTANT_CONNECTION_NOTE: &str = "Paste this setting into the MCP section of your \
                                              assistant and restart the assistant. CrossFX must \
                                              be running for the assistant to reach it. No \
                                              network port is opened.";
/// The copy button.
pub const ASSISTANT_COPY_CONFIG: &str = "Copy configuration";
/// The two-second line after copying.
pub const ASSISTANT_COPIED: &str = "Configuration copied";
/// The limits and behaviour paragraph.
pub const ASSISTANT_LIMITS_NOTE: &str = "The assistant can lower the master gain and bass \
                                         without limit, and can raise them by no more than 3 dB \
                                         per request and never above the level you set yourself. \
                                         Equalizer and effects are not raised above your values \
                                         either. It cannot save, delete or rename presets, and it \
                                         has no access to the microphone's devices or settings. \
                                         The power switch is global: turning the sound off also \
                                         stops the microphone's processing. The assistant's \
                                         ceiling is kept in memory only; after a restart the saved \
                                         level, including assistant changes, is the limit. Its \
                                         changes are visible in the window and are undone like \
                                         ordinary edits.";
/// The line saying the switch is immediate.
pub const ASSISTANT_TAKES_EFFECT_NOTE: &str = "This setting takes effect at once; an already \
                                               running bridge is refused at its next request.";
/// How long "Configuration copied" stays up.
pub const MCP_COPIED_LIFETIME: std::time::Duration = std::time::Duration::from_secs(2);
/// The gap between items of the assistant column.
const ASSISTANT_GAP: f32 = 6.0;
/// The gap between groups of the assistant column.
const ASSISTANT_GROUP_GAP: f32 = 16.0;
/// The switch row's height.
const ASSISTANT_SWITCH_HEIGHT: f32 = 24.0;
/// The copy button's height.
const ASSISTANT_BUTTON_HEIGHT: f32 = 30.0;

/// How a text of the assistant pane is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssistantTone {
    /// A group's caption, normal font, highlighted.
    Heading,
    /// The direct data warning: normal font, the text colour, not a footnote.
    Warning,
    /// A status line, small font, text colour.
    Status,
    /// A note, small font, hint colour.
    Note,
    /// The configuration snippet, small font, text colour.
    Code,
}

/// One item of the assistant pane, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantItem {
    /// «Allow the assistant to control CrossFX».
    Switch,
    /// Wrapped text.
    Text { text: String, tone: AssistantTone },
    /// «Copy configuration».
    CopyButton,
    /// The gap between groups.
    Gap,
}

/// The assistant pane's items in the translation `tr`.
#[must_use]
pub fn assistant_items(tr: Translate<'_>, state: &SettingsState) -> Vec<AssistantItem> {
    let text = |text: String, tone| AssistantItem::Text { text, tone };
    let mut items = vec![
        text(tr(ASSISTANT_INTRO), AssistantTone::Note),
        AssistantItem::Gap,
        AssistantItem::Switch,
    ];
    if !state.settings.mcp_enabled {
        items.push(text(tr(ASSISTANT_OFF_NOTE), AssistantTone::Note));
    }
    items.push(text(tr(ASSISTANT_DATA_WARNING), AssistantTone::Warning));
    items.push(AssistantItem::Gap);
    items.push(text(tr(ASSISTANT_CONNECTION), AssistantTone::Heading));
    items.push(text(tr(ASSISTANT_CONNECTION_NOTE), AssistantTone::Note));
    if !state.mcp_snippet.is_empty() {
        items.push(text(state.mcp_snippet.clone(), AssistantTone::Code));
    }
    items.push(AssistantItem::CopyButton);
    if state.mcp_copied_at.is_some() {
        items.push(text(tr(ASSISTANT_COPIED), AssistantTone::Status));
    }
    items.push(AssistantItem::Gap);
    items.push(text(tr(ASSISTANT_LIMITS_NOTE), AssistantTone::Note));
    items.push(text(tr(ASSISTANT_TAKES_EFFECT_NOTE), AssistantTone::Note));
    items
}

fn assistant_text_style(tone: AssistantTone, palette: Palette) -> (egui::FontId, Color32) {
    match tone {
        AssistantTone::Heading => (normal_font(), palette.color(FxColor::HighlightedText)),
        AssistantTone::Warning => (normal_font(), palette.color(FxColor::DefaultText)),
        AssistantTone::Status | AssistantTone::Code => {
            (small_font(), palette.color(FxColor::DefaultText))
        }
        AssistantTone::Note => (small_font(), palette.color(FxColor::HintText)),
    }
}

/// The assistant pane's items with their rectangles and the column's whole height.
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantLayout {
    pub items: Vec<(AssistantItem, Rect)>,
    pub height: f32,
}

/// Lay the assistant pane's items out from `origin` down, `width` wide, wrapped to that width.
#[must_use]
pub fn assistant_layout(
    ctx: &Context,
    _tr: Translate<'_>,
    items: Vec<AssistantItem>,
    origin: egui::Pos2,
    width: f32,
) -> AssistantLayout {
    let palette = Palette::new(crossfx_core::ThemeMode::Dark);
    let mut placed = Vec::with_capacity(items.len());
    let mut y = origin.y;
    let mut after_item = false;
    for item in items {
        if item == AssistantItem::Gap {
            y += ASSISTANT_GROUP_GAP;
            after_item = false;
            continue;
        }
        if after_item {
            y += ASSISTANT_GAP;
        }
        let height = match &item {
            AssistantItem::Switch => ASSISTANT_SWITCH_HEIGHT,
            AssistantItem::CopyButton => ASSISTANT_BUTTON_HEIGHT,
            AssistantItem::Text { text, tone } => {
                let (font, colour) = assistant_text_style(*tone, palette);
                ctx.fonts_mut(|fonts| fonts.layout(text.clone(), font, colour, width))
                    .size()
                    .y
            }
            AssistantItem::Gap => 0.0,
        };
        placed.push((
            item,
            Rect::from_min_size(pos2(origin.x, y), vec2(width, height)),
        ));
        y += height;
        after_item = true;
    }
    AssistantLayout {
        items: placed,
        height: y - origin.y,
    }
}

/// Settings ▸ Assistant (MCP).
fn assistant_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let body = browser_body_rect(pane);
    let width = browser_column_width(body);
    let items = assistant_items(&tr, state);
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(body)
            .id_salt(id.with("assistant")),
        |ui| {
            ui.style_mut().spacing.scroll = egui::style::ScrollStyle::thin();
            egui::ScrollArea::vertical()
                .id_salt(id.with("assistant-scroll"))
                .auto_shrink([false, false])
                .max_height(body.height())
                .show(ui, |ui| {
                    let origin = ui.cursor().min;
                    let layout = assistant_layout(ui.ctx(), &tr, items, origin, width);
                    ui.allocate_rect(
                        Rect::from_min_size(origin, vec2(width, layout.height)),
                        Sense::hover(),
                    );
                    for (item, rect) in &layout.items {
                        assistant_item(ui, item, *rect, state, palette, id, response);
                    }
                });
        },
    );
}

fn assistant_item(
    ui: &mut Ui,
    item: &AssistantItem,
    rect: Rect,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    match item {
        AssistantItem::Switch => {
            let on = state.settings.mcp_enabled;
            if toggle(
                ui,
                rect,
                &tr(ASSISTANT_ALLOW),
                on,
                true,
                palette,
                id.with("mcp-enabled"),
            ) {
                response.push(SettingsAction::SetMcpEnabled(!on));
            }
        }
        AssistantItem::Text { text, tone } => {
            let (font, colour) = assistant_text_style(*tone, palette);
            draw_wrapped(ui.painter(), text, font, colour, rect);
        }
        AssistantItem::CopyButton => {
            let label = tr(ASSISTANT_COPY_CONFIG);
            let width = browser_button_width(ui.ctx(), &label, rect.width());
            let button = Rect::from_min_size(rect.min, vec2(width, ASSISTANT_BUTTON_HEIGHT));
            if TextButton::new(&label)
                .show(ui, button, palette, id.with("mcp-copy"))
                .clicked()
            {
                response.push(SettingsAction::CopyMcpConfig);
            }
        }
        AssistantItem::Gap => {}
    }
}

/// A caption at the left of `rect` and its value at the right, the caption set smaller before
/// it is cut where the two do not fit.
pub(super) fn browser_value_line(
    ui: &Ui,
    rect: Rect,
    caption: &str,
    value: &str,
    palette: Palette,
) {
    let painter = ui.painter();
    let strong = palette.color(FxColor::HighlightedText);
    let value_font = crate::theme::semibold(13.0);
    let value_width = painter
        .layout_no_wrap(value.to_owned(), value_font.clone(), strong)
        .size()
        .x;
    painter.text(
        rect.right_center(),
        Align2::RIGHT_CENTER,
        value,
        value_font,
        strong,
    );
    draw_fitted(
        painter,
        caption,
        crate::theme::regular(13.0),
        palette.color(FxColor::DefaultText),
        Rect::from_min_max(
            rect.min,
            pos2(rect.right() - value_width - 8.0, rect.bottom()),
        ),
        Align2::LEFT_CENTER,
    );
}

// =============================================================================================
// Help pane (`docs/spec/06-dialogs.md` §1.9)
// =============================================================================================

/// Help-pane geometry (`FxSettingsDialog.h:165-170`, `.cpp:512-524`).
pub mod help {
    /// `TEXT_Y` — y of the first section title.
    pub const TEXT_Y: f32 = 50.0;
    /// `TITLE_HEIGHT` of a section heading.
    pub const SECTION_HEIGHT: f32 = 24.0;
    /// `TEXT_HEIGHT` of a line of body text.
    pub const TEXT_HEIGHT: f32 = 20.0;
    /// `HYPERLINK_HEIGHT`.
    pub const LINK_HEIGHT: f32 = 24.0;
    /// Links and the body text under a heading are indented five points past it
    /// (`FxSettingsDialog.cpp:519`).
    pub const INDENT: f32 = 5.0;
    /// Gap from a heading to its text, and from that text to its link.
    pub const GAP: f32 = 10.0;
    /// Gap from a section's last row to the next heading (`FxSettingsDialog.cpp:523`).
    pub const SECTION_GAP: f32 = 20.0;
    /// A text button of CrossFX's own.
    pub const BUTTON_HEIGHT: f32 = 30.0;
    /// Gap between the rows of a block of CrossFX's own.
    pub const ROW_GAP: f32 = 6.0;
    /// The Linux note under the update switch: two lines.
    pub const NOTE_HEIGHT: f32 = 40.0;
    /// The note under "Save diagnostics…": five lines.
    pub const DIAGNOSTICS_NOTE_HEIGHT: f32 = 96.0;
}

/// `"Version"` (`FxSettingsDialog.cpp:472`).
pub const VERSION_TITLE: &str = "Version";
/// `"Changelog"` (`FxSettingsDialog.cpp:474`).
pub const CHANGELOG_LINK: &str = "Changelog";
/// The link under "Changelog" that shows where the licences and notices of the third-party
/// software CrossFX is made of are (the driver design §4.1: "Help > Third-party notices").
pub const THIRD_PARTY_NOTICES_LINK: &str = "Third-party notices";
/// The update check's switch.
pub const CHECK_FOR_UPDATES: &str = "Check for updates once a day";
/// Under it on Linux.
pub const PACKAGES_UPDATE: &str =
    "CrossFX installed as a package is updated by your package manager.";
/// Its button, which works with the switch off too.
pub const CHECK_NOW: &str = "Check now";
/// The button that writes the report.
pub const SAVE_DIAGNOSTICS: &str = "Save diagnostics…";
/// Under it: what the report holds.
pub const DIAGNOSTICS_NOTE: &str = "The report holds the names of your audio devices and of the \
programs that use them. Look through it before you send it to anyone; CrossFX sends it nowhere.";

/// The first four rows of the Help pane, top to bottom — what is left of the original's eight
/// (`docs/spec/06-dialogs.md` §1.9), and CrossFX's own link to its third-party notices under the
/// changelog's. "Support" and its "Help center" link pointed at the original's website; the
/// changelog is bundled and shown in-app instead. CrossFX's own update check and diagnostics follow
/// ([`help_blocks`]).
#[must_use]
fn help_rows(pane: Rect) -> [Rect; 4] {
    let left = pane.left() + X_MARGIN;
    let width = pane.width() - X_MARGIN;
    let indent = left + help::INDENT;
    let indent_width = width - help::INDENT;

    let version_title = Rect::from_min_size(
        pos2(left, pane.top() + help::TEXT_Y),
        vec2(width, help::SECTION_HEIGHT),
    );
    let version_text = Rect::from_min_size(
        pos2(left, version_title.bottom() + help::GAP),
        vec2(width, help::TEXT_HEIGHT),
    );
    let changelog = Rect::from_min_size(
        pos2(indent, version_text.bottom() + help::GAP),
        vec2(indent_width, help::LINK_HEIGHT),
    );
    // Links are one under another, as a list of them is, with no gap.
    let notices = Rect::from_min_size(
        pos2(indent, changelog.bottom()),
        vec2(indent_width, help::LINK_HEIGHT),
    );
    [version_title, version_text, changelog, notices]
}

/// Where CrossFX's own two blocks of the Help pane are, under [`help_rows`].
#[derive(Debug, Clone, Copy)]
struct HelpBlocks {
    switch: Rect,
    /// Linux alone.
    packages: Option<Rect>,
    check: Rect,
    update_line: Rect,
    save: Rect,
    diagnostics_line: Rect,
    diagnostics_note: Rect,
}

fn help_blocks(pane: Rect, platform: Platform) -> HelpBlocks {
    let left = pane.left() + X_MARGIN;
    let width = pane.width() - 2.0 * X_MARGIN;
    let mut top = help_rows(pane)[3].bottom() + help::SECTION_GAP;
    let mut row = |height: f32, gap: f32| {
        let row = Rect::from_min_size(pos2(left, top), vec2(width, height));
        top = row.bottom() + gap;
        row
    };
    HelpBlocks {
        switch: row(help::SECTION_HEIGHT, help::ROW_GAP),
        packages: (platform == Platform::LINUX).then(|| row(help::NOTE_HEIGHT, help::ROW_GAP)),
        check: row(help::BUTTON_HEIGHT, help::ROW_GAP),
        update_line: row(help::TEXT_HEIGHT, help::SECTION_GAP),
        save: row(help::BUTTON_HEIGHT, help::ROW_GAP),
        diagnostics_line: row(help::TEXT_HEIGHT, help::ROW_GAP),
        diagnostics_note: row(help::DIAGNOSTICS_NOTE_HEIGHT, 0.0),
    }
}

/// A text button as wide as its label, at the left of `row`.
fn help_button_rect(ctx: &Context, label: &str, row: Rect) -> Rect {
    Rect::from_min_size(
        row.min,
        vec2(browser_button_width(ctx, label, row.width()), row.height()),
    )
}

/// The Help pane's update check and diagnostics.
fn help_tools(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let blocks = help_blocks(pane, state.platform);
    let text = palette.color(FxColor::DefaultText);
    let hint = palette.color(FxColor::HintText);

    let on = state.settings.update_check == Some(true);
    if toggle(
        ui,
        blocks.switch,
        &tr(CHECK_FOR_UPDATES),
        on,
        true,
        palette,
        id.with("update-check"),
    ) {
        response.push(SettingsAction::SetUpdateCheck(!on));
    }
    if let Some(rect) = blocks.packages {
        draw_wrapped(ui.painter(), &tr(PACKAGES_UPDATE), small_font(), hint, rect);
    }
    let label = tr(CHECK_NOW);
    if TextButton::new(&label)
        .enabled(!state.updates.checking)
        .show(
            ui,
            help_button_rect(ui.ctx(), &label, blocks.check),
            palette,
            id.with("check-now"),
        )
        .clicked()
    {
        response.push(SettingsAction::CheckForUpdates);
    }
    if let Some(line) = &state.updates.line {
        if state.updates.newer {
            let font = super::fitted_font(ui.ctx(), line, small_font(), blocks.update_line.width());
            if super::link_in(
                ui,
                blocks.update_line,
                line,
                font,
                palette,
                Align2::LEFT_CENTER,
                id.with("new-release"),
            )
            .clicked()
            {
                response.push(SettingsAction::OpenNewRelease);
            }
        } else {
            draw_fitted(
                ui.painter(),
                line,
                small_font(),
                text,
                blocks.update_line,
                Align2::LEFT_CENTER,
            );
        }
    }

    let label = tr(SAVE_DIAGNOSTICS);
    if TextButton::new(&label)
        .enabled(!state.diagnostics.busy)
        .show(
            ui,
            help_button_rect(ui.ctx(), &label, blocks.save),
            palette,
            id.with("save-diagnostics"),
        )
        .clicked()
    {
        response.push(SettingsAction::SaveDiagnostics);
    }
    if let Some(line) = &state.diagnostics.line {
        draw_fitted(
            ui.painter(),
            line,
            small_font(),
            text,
            blocks.diagnostics_line,
            Align2::LEFT_CENTER,
        );
    }
    draw_wrapped(
        ui.painter(),
        &tr(DIAGNOSTICS_NOTE),
        small_font(),
        hint,
        blocks.diagnostics_note,
    );
}

fn help_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let [version_title, version_text, changelog, notices] = help_rows(pane);

    draw_truncated(
        ui.painter(),
        &tr(VERSION_TITLE),
        normal_font(),
        palette.color(FxColor::HighlightedText),
        version_title,
        Align2::LEFT_CENTER,
    );
    // Never translated (`FxSettingsDialog.cpp:542`).
    draw_truncated(
        ui.painter(),
        &state.version_text(),
        small_font(),
        palette.color(FxColor::DefaultText),
        version_text,
        Align2::LEFT_CENTER,
    );
    if link(
        ui,
        changelog,
        &tr(CHANGELOG_LINK),
        palette,
        Align2::LEFT_TOP,
        id.with("changelog"),
    )
    .clicked()
    {
        response.push(SettingsAction::ShowChangelog);
    }
    if link(
        ui,
        notices,
        &tr(THIRD_PARTY_NOTICES_LINK),
        palette,
        Align2::LEFT_TOP,
        id.with("third-party-notices"),
    )
    .clicked()
    {
        response.push(SettingsAction::ShowThirdPartyNotices);
    }
    help_tools(ui, pane, state, palette, id, response);
}

// =============================================================================================
// The checkbox
// =============================================================================================

/// The tick box's side **[JUCE semantics]**.
///
/// `FxTheme` overrides neither `drawToggleButton` nor `drawTickBox`, and the JUCE modules are not
/// vendored in this tree, so the tick's size, its inset and the label's offset have **no citable
/// value** (`docs/spec/06-dialogs.md` Open question 1). These three numbers are CrossFX's own.
pub const TICK_BOX_SIDE: f32 = 18.0;
/// Gap between the tick box and its label **[JUCE semantics]**.
pub const TICK_BOX_GAP: f32 = 10.0;
/// The tick box's corner **[JUCE semantics]**.
pub const TICK_BOX_CORNER: f32 = 4.0;

/// A `juce::ToggleButton`. Tick colour and text colour are both `TextButton::textColourOnId`, i.e.
/// `HighlightedText` (`FxSettingsDialog.cpp:352-353`). Returns whether it was clicked.
fn toggle(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    checked: bool,
    enabled: bool,
    palette: Palette,
    id: Id,
) -> bool {
    toggle_response(ui, rect, label, checked, enabled, palette, id).clicked()
}

pub(super) fn toggle_response(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    checked: bool,
    enabled: bool,
    palette: Palette,
    id: Id,
) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);

    let colour = if enabled {
        palette.color(FxColor::HighlightedText)
    } else {
        palette.color(FxColor::HintText)
    };
    let box_ = Align2::LEFT_CENTER.align_size_within_rect(Vec2::splat(TICK_BOX_SIDE), rect);
    ui.painter().rect_stroke(
        box_,
        CornerRadius::same(TICK_BOX_CORNER as u8),
        Stroke::new(1.5, colour),
        StrokeKind::Inside,
    );
    if checked {
        let tick = box_.shrink(4.0);
        let stroke = Stroke::new(2.0, colour);
        let elbow = pos2(
            tick.left() + tick.width() * 0.36,
            tick.top() + tick.height() * 0.82,
        );
        ui.painter()
            .line_segment([pos2(tick.left(), tick.center().y), elbow], stroke);
        ui.painter()
            .line_segment([elbow, pos2(tick.right(), tick.top())], stroke);
    }

    // JUCE draws a toggle's text with `drawFittedText`, which squeezes a line too long for the
    // button before it cuts it: Polish and Japanese "Hide help tips for audio controls" are set
    // smaller rather than elided.
    draw_fitted(
        ui.painter(),
        label,
        normal_font(),
        colour,
        Rect::from_min_max(
            pos2(box_.right() + TICK_BOX_GAP, rect.top()),
            pos2(rect.right(), rect.bottom()),
        ),
        Align2::LEFT_CENTER,
    );

    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

// =============================================================================================
// Appearance pane (`SettingsTab::Appearance`)
// =============================================================================================

const APPEARANCE_SECTION_GAP: f32 = 14.0;
const APPEARANCE_ITEM_GAP: f32 = 8.0;
const THEME_CARD_HEIGHT: f32 = 48.0;
const THEME_CARD_GAP: f32 = 8.0;
const VIS_CARD_HEIGHT: f32 = 60.0;
const VIS_CARD_GAP: f32 = 8.0;
const APPEARANCE_SWITCH_GAP: f32 = 6.0;
/// The caption of the visualizer's intensity, and the slider under it.
const INTENSITY_CAPTION_HEIGHT: f32 = 18.0;
const INTENSITY_SLIDER_HEIGHT: f32 = 20.0;

fn measure_wrapped_height(ctx: &Context, text: &str, font: egui::FontId, width: f32) -> f32 {
    ctx.fonts_mut(|fonts| fonts.layout(text.to_owned(), font, Color32::PLACEHOLDER, width))
        .size()
        .y
        .max(16.0)
}

fn appearance_theme_name(preset: ThemePreset) -> String {
    if preset.translatable() {
        match preset {
            ThemePreset::Default => tr("Default"),
            ThemePreset::Christmas => tr("Christmas"),
            _ => preset.name().to_owned(),
        }
    } else {
        preset.name().to_owned()
    }
}

fn appearance_visualizer_name(style: VisualizerStyle) -> String {
    match style {
        VisualizerStyle::Classic => tr("Classic"),
        VisualizerStyle::Wave => tr("Wave"),
        VisualizerStyle::Bars => tr("Spectrum bars"),
        VisualizerStyle::Pulse => tr("Mirror pulse"),
        VisualizerStyle::Dots => tr("LED matrix"),
        VisualizerStyle::Aurora => tr("Aurora"),
    }
}

/// The slider under the visualizer cards.
const VISUALIZER_INTENSITY: &str = "Visualizer intensity";
/// Under it.
const VISUALIZER_INTENSITY_NOTE: &str =
    "How strongly the visualizer moves with the sound. The sound itself does not change.";
/// The step of the slider, in percent.
const VISUALIZER_INTENSITY_STEP: f64 = 10.0;

/// Under "Animate without sound too", while there is a decoration for it to move.
const ANIMATE_WITHOUT_SOUND_NOTE: &str = "Snow, the garland and the rainbow wordmark then move in \
     silence and with CrossFX switched off too, for as long as the window is on screen. This uses \
     more of the processor and the battery.";
/// Under it while there is none, and it is grey.
const ANIMATE_WITHOUT_SOUND_NOTHING: &str =
    "Turn on snowfall, the garland or the rainbow wordmark first: there is nothing to animate.";

/// The text of the line disabling the appearance choices under «Like the original FxSound LLC».
fn appearance_disabled_line() -> String {
    tr("Disabled by «%s»").replacen("%s", &tr("Like the original FxSound LLC"), 1)
}

#[allow(clippy::too_many_lines)]
fn appearance_pane(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let body = browser_body_rect(pane);
    let width = browser_column_width(body);
    let text_colour = palette.color(FxColor::DefaultText);
    let strong = palette.color(FxColor::HighlightedText);
    let accent = palette.color(FxColor::ImageButton);

    // «Like the original FxSound LLC» = Interface and above: the themes, visualizers and
    // festive effects give way to the original's look, and the tab is one line saying so (not the
    // whole pane with inert cards, and never moving the nav buttons).
    if state.settings.windows_parity.offered_or_below().interface() {
        let note = appearance_disabled_line();
        let note_h = measure_wrapped_height(ui.ctx(), &note, small_font(), width);
        let origin = pos2(body.left(), body.top() + APPEARANCE_ITEM_GAP);
        draw_wrapped(
            ui.painter(),
            &note,
            small_font(),
            palette.color(FxColor::HintText),
            Rect::from_min_size(origin, vec2(width, note_h)),
        );
        return;
    }

    let theme_cols = 2usize;
    let theme_rows = ThemePreset::ALL.len().div_ceil(theme_cols);
    let vis_cols = 2usize;
    let vis_rows = VisualizerStyle::ALL.len().div_ceil(vis_cols);
    let card_w = ((width - THEME_CARD_GAP) / theme_cols as f32).floor();
    let vis_w = ((width - VIS_CARD_GAP) / vis_cols as f32).floor();

    let christmas_note =
        tr("Christmas turns snowfall and garland on automatically unless you change them.");
    let christmas_note_h = measure_wrapped_height(ui.ctx(), &christmas_note, small_font(), width);
    let intensity_note = tr(VISUALIZER_INTENSITY_NOTE);
    let intensity_note_h = measure_wrapped_height(ui.ctx(), &intensity_note, small_font(), width);
    // Under "Animate without sound too": what it costs, or why it is grey.
    let decorated = state.settings.snow_active()
        || state.settings.garland_active()
        || state.settings.rainbow_wordmark;
    let silent_note = if decorated {
        tr(ANIMATE_WITHOUT_SOUND_NOTE)
    } else {
        tr(ANIMATE_WITHOUT_SOUND_NOTHING)
    };
    let silent_note_h = measure_wrapped_height(ui.ctx(), &silent_note, small_font(), width);
    let switches = 4usize;
    let mut total_h = 20.0 + APPEARANCE_ITEM_GAP; // "Theme" heading
    total_h += theme_rows as f32 * THEME_CARD_HEIGHT
        + (theme_rows.saturating_sub(1)) as f32 * THEME_CARD_GAP;
    if state.settings.theme_preset.is_default() {
        total_h += APPEARANCE_ITEM_GAP + 28.0;
    }
    total_h += APPEARANCE_SECTION_GAP;
    total_h += 20.0 + APPEARANCE_ITEM_GAP; // "Audio visualizer" heading
    total_h +=
        vis_rows as f32 * VIS_CARD_HEIGHT + (vis_rows.saturating_sub(1)) as f32 * VIS_CARD_GAP;
    total_h +=
        APPEARANCE_ITEM_GAP + INTENSITY_CAPTION_HEIGHT + INTENSITY_SLIDER_HEIGHT + intensity_note_h;
    total_h += APPEARANCE_SECTION_GAP;
    total_h += 20.0 + APPEARANCE_ITEM_GAP; // "Effects & animations" heading
    total_h += switches as f32 * BROWSER_SWITCH_HEIGHT
        + (switches.saturating_sub(1)) as f32 * APPEARANCE_SWITCH_GAP;
    total_h += APPEARANCE_ITEM_GAP + christmas_note_h;
    total_h += APPEARANCE_ITEM_GAP + silent_note_h;
    total_h += APPEARANCE_ITEM_GAP;

    ui.scope_builder(
        UiBuilder::new()
            .max_rect(body)
            .id_salt(id.with("appearance")),
        |ui| {
            ui.style_mut().spacing.scroll = egui::style::ScrollStyle::thin();
            egui::ScrollArea::vertical()
                .id_salt(id.with("appearance-scroll"))
                .auto_shrink([false, false])
                .max_height(body.height())
                .show(ui, |ui| {
                    let origin = ui.cursor().min;
                    ui.allocate_rect(
                        Rect::from_min_size(origin, vec2(width, total_h)),
                        Sense::hover(),
                    );
                    let mut y = origin.y;

                    // Section 1: Theme
                    draw_truncated(
                        ui.painter(),
                        &tr("Theme"),
                        normal_font(),
                        strong,
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, 20.0)),
                        Align2::LEFT_CENTER,
                    );
                    y += 20.0 + APPEARANCE_ITEM_GAP;

                    for (idx, preset) in ThemePreset::ALL.into_iter().enumerate() {
                        let col = idx % theme_cols;
                        let row = idx / theme_cols;
                        let card = Rect::from_min_size(
                            pos2(
                                origin.x + col as f32 * (card_w + THEME_CARD_GAP),
                                y + row as f32 * (THEME_CARD_HEIGHT + THEME_CARD_GAP),
                            ),
                            vec2(card_w, THEME_CARD_HEIGHT),
                        );
                        let selected = state.settings.theme_preset == preset;
                        let label = appearance_theme_name(preset);
                        let hit = ui.interact(
                            card,
                            id.with(("theme-preset", preset.key())),
                            Sense::click(),
                        );
                        hit.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::RadioButton,
                                true,
                                selected,
                                &label,
                            )
                        });
                        let fill = if hit.hovered() && !selected {
                            palette.color(FxColor::MenuHighlightBackground)
                        } else {
                            palette.color(FxColor::ControlBackground)
                        };
                        let border = if selected {
                            Stroke::new(2.0, accent)
                        } else {
                            Stroke::new(1.0, palette.divider())
                        };
                        ui.painter().rect_filled(card, CornerRadius::same(7), fill);
                        ui.painter().rect_stroke(
                            card,
                            CornerRadius::same(7),
                            border,
                            StrokeKind::Inside,
                        );
                        if hit.has_focus() {
                            ui.painter().rect_stroke(
                                card.expand(1.0),
                                CornerRadius::same(7),
                                Stroke::new(1.5, palette.color(FxColor::SelectedRowOutline)),
                                StrokeKind::Outside,
                            );
                        }

                        let sw = Palette::preview_swatches(preset, state.settings.theme_mode);
                        let p = Palette::new(state.settings.theme_mode).with_preset(preset);
                        let swatches = [sw[0], sw[1], sw[2], p.color(FxColor::HighlightedText)];
                        let sw_gap = 4.0;
                        let sw_w = ((card.width() - 16.0 - 3.0 * sw_gap) / 4.0).max(8.0);
                        let sw_y = card.top() + 6.0;
                        for (s_idx, colour) in swatches.into_iter().enumerate() {
                            let sw_rect = Rect::from_min_size(
                                pos2(card.left() + 8.0 + s_idx as f32 * (sw_w + sw_gap), sw_y),
                                vec2(sw_w, 12.0),
                            );
                            ui.painter()
                                .rect_filled(sw_rect, CornerRadius::same(3), colour);
                        }

                        let label_rect = Rect::from_min_max(
                            pos2(card.left() + 5.0, card.top() + 22.0),
                            pos2(card.right() - 5.0, card.bottom() - 4.0),
                        );
                        draw_fitted(
                            ui.painter(),
                            &label,
                            crate::theme::semibold(12.5),
                            if selected { strong } else { text_colour },
                            label_rect,
                            Align2::CENTER_CENTER,
                        );

                        if hit.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        if hit.clicked() && !selected {
                            response.push(SettingsAction::SetThemePreset(preset));
                        }
                    }
                    y += theme_rows as f32 * THEME_CARD_HEIGHT
                        + (theme_rows.saturating_sub(1)) as f32 * THEME_CARD_GAP;

                    if state.settings.theme_preset.is_default() {
                        y += APPEARANCE_ITEM_GAP;
                        let pill_w = (width - 8.0) / 2.0;
                        for (idx, (mode, label)) in [
                            (ThemeMode::Dark, tr("Dark")),
                            (ThemeMode::Light, tr("Light")),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let pill = Rect::from_min_size(
                                pos2(origin.x + idx as f32 * (pill_w + 8.0), y),
                                vec2(pill_w, 28.0),
                            );
                            let selected = state.settings.theme_mode == mode;
                            let hit = ui.interact(
                                pill,
                                id.with(("theme-mode", idx as u8)),
                                Sense::click(),
                            );
                            hit.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::RadioButton,
                                    true,
                                    selected,
                                    &label,
                                )
                            });
                            let fill = if selected {
                                palette.selection_fill()
                            } else if hit.hovered() {
                                palette.color(FxColor::MenuHighlightBackground)
                            } else {
                                palette.color(FxColor::ControlBackground)
                            };
                            ui.painter().rect_filled(pill, CornerRadius::same(6), fill);
                            if selected {
                                ui.painter().rect_stroke(
                                    pill,
                                    CornerRadius::same(6),
                                    Stroke::new(1.5, accent),
                                    StrokeKind::Inside,
                                );
                            }
                            if hit.has_focus() {
                                ui.painter().rect_stroke(
                                    pill.expand(1.0),
                                    CornerRadius::same(6),
                                    Stroke::new(1.5, palette.color(FxColor::SelectedRowOutline)),
                                    StrokeKind::Outside,
                                );
                            }
                            draw_fitted(
                                ui.painter(),
                                &label,
                                crate::theme::semibold(12.5),
                                if selected {
                                    palette.selection_text()
                                } else {
                                    text_colour
                                },
                                pill.shrink2(vec2(6.0, 0.0)),
                                Align2::CENTER_CENTER,
                            );
                            if hit.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            if hit.clicked() && !selected {
                                response.push(SettingsAction::SetThemeMode(mode));
                            }
                        }
                        y += 28.0;
                    }
                    y += APPEARANCE_SECTION_GAP;

                    // Section 2: Audio visualizer
                    draw_truncated(
                        ui.painter(),
                        &tr("Audio visualizer"),
                        normal_font(),
                        strong,
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, 20.0)),
                        Align2::LEFT_CENTER,
                    );
                    y += 20.0 + APPEARANCE_ITEM_GAP;

                    for (idx, style) in VisualizerStyle::ALL.into_iter().enumerate() {
                        let col = idx % vis_cols;
                        let row = idx / vis_cols;
                        let card = Rect::from_min_size(
                            pos2(
                                origin.x + col as f32 * (vis_w + VIS_CARD_GAP),
                                y + row as f32 * (VIS_CARD_HEIGHT + VIS_CARD_GAP),
                            ),
                            vec2(vis_w, VIS_CARD_HEIGHT),
                        );
                        let selected = state.settings.visualizer_style == style;
                        let label = appearance_visualizer_name(style);
                        let hit =
                            ui.interact(card, id.with(("vis-style", style.key())), Sense::click());
                        hit.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::RadioButton,
                                true,
                                selected,
                                &label,
                            )
                        });
                        let fill = if hit.hovered() && !selected {
                            palette.color(FxColor::MenuHighlightBackground)
                        } else {
                            palette.color(FxColor::ControlBackground)
                        };
                        let border = if selected {
                            Stroke::new(2.0, accent)
                        } else {
                            Stroke::new(1.0, palette.divider())
                        };
                        ui.painter().rect_filled(card, CornerRadius::same(7), fill);
                        ui.painter().rect_stroke(
                            card,
                            CornerRadius::same(7),
                            border,
                            StrokeKind::Inside,
                        );
                        if hit.has_focus() {
                            ui.painter().rect_stroke(
                                card.expand(1.0),
                                CornerRadius::same(7),
                                Stroke::new(1.5, palette.color(FxColor::SelectedRowOutline)),
                                StrokeKind::Outside,
                            );
                        }

                        let preview = Rect::from_min_max(
                            pos2(card.left() + 10.0, card.top() + 7.0),
                            pos2(card.right() - 10.0, card.top() + 33.0),
                        );
                        paint_visualizer_mini_preview(ui.painter(), preview, style, accent);

                        let label_rect = Rect::from_min_max(
                            pos2(card.left() + 5.0, card.top() + 36.0),
                            pos2(card.right() - 5.0, card.bottom() - 4.0),
                        );
                        draw_fitted(
                            ui.painter(),
                            &label,
                            crate::theme::semibold(12.0),
                            if selected { strong } else { text_colour },
                            label_rect,
                            Align2::CENTER_CENTER,
                        );

                        if hit.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        if hit.clicked() && !selected {
                            response.push(SettingsAction::SetVisualizerStyle(style));
                        }
                    }
                    y += vis_rows as f32 * VIS_CARD_HEIGHT
                        + (vis_rows.saturating_sub(1)) as f32 * VIS_CARD_GAP
                        + APPEARANCE_ITEM_GAP;

                    let intensity = state.settings.visualizer_intensity;
                    let shown = format!("{intensity}%");
                    let caption = tr(VISUALIZER_INTENSITY);
                    let line = Rect::from_min_size(
                        pos2(origin.x, y),
                        vec2(width, INTENSITY_CAPTION_HEIGHT),
                    );
                    let value_w = 48.0;
                    draw_fitted(
                        ui.painter(),
                        &caption,
                        normal_font(),
                        text_colour,
                        line.with_max_x(line.right() - value_w),
                        Align2::LEFT_CENTER,
                    );
                    draw_fitted(
                        ui.painter(),
                        &shown,
                        normal_font(),
                        strong,
                        line.with_min_x(line.right() - value_w),
                        Align2::RIGHT_CENTER,
                    );
                    y += INTENSITY_CAPTION_HEIGHT;
                    // On the slider's own step grid, so that a percent written by hand is not
                    // rounded by the first frame and saved as though the user had moved it.
                    let least = f64::from(*VISUALIZER_INTENSITIES.start());
                    let steps = (f64::from(intensity) - least) / VISUALIZER_INTENSITY_STEP;
                    let before = least + steps.round() * VISUALIZER_INTENSITY_STEP;
                    let mut value = before;
                    let range = least..=f64::from(*VISUALIZER_INTENSITIES.end());
                    let bar = egui::Slider::new(&mut value, range)
                        .step_by(VISUALIZER_INTENSITY_STEP)
                        .show_value(false);
                    let at = Rect::from_min_size(
                        pos2(origin.x, y),
                        vec2(width, INTENSITY_SLIDER_HEIGHT),
                    );
                    let moved =
                        browser_extras::slider(ui, at, bar, &caption, f64::from(intensity), &shown);
                    let chosen = value.round() as u32;
                    if moved && chosen != before.round() as u32 {
                        response.push(SettingsAction::SetVisualizerIntensity(chosen));
                    }
                    y += INTENSITY_SLIDER_HEIGHT;
                    draw_wrapped(
                        ui.painter(),
                        &intensity_note,
                        small_font(),
                        palette.color(FxColor::HintText),
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, intensity_note_h)),
                    );
                    y += intensity_note_h + APPEARANCE_SECTION_GAP;

                    // Section 3: Effects & animations
                    draw_truncated(
                        ui.painter(),
                        &tr("Effects & animations"),
                        normal_font(),
                        strong,
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, 20.0)),
                        Align2::LEFT_CENTER,
                    );
                    y += 20.0 + APPEARANCE_ITEM_GAP;

                    let snow_on = state.settings.snow_active();
                    if toggle(
                        ui,
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, BROWSER_SWITCH_HEIGHT)),
                        &tr("Snowfall animation"),
                        snow_on,
                        true,
                        palette,
                        id.with("appearance-snow"),
                    ) {
                        response.push(SettingsAction::SetSnowAnimation(!snow_on));
                    }
                    y += BROWSER_SWITCH_HEIGHT + APPEARANCE_SWITCH_GAP;

                    let garland_on = state.settings.garland_active();
                    if toggle(
                        ui,
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, BROWSER_SWITCH_HEIGHT)),
                        &tr("Festive garland"),
                        garland_on,
                        true,
                        palette,
                        id.with("appearance-garland"),
                    ) {
                        response.push(SettingsAction::SetGarlandAnimation(!garland_on));
                    }
                    y += BROWSER_SWITCH_HEIGHT + APPEARANCE_SWITCH_GAP;

                    let rainbow_on = state.settings.rainbow_wordmark;
                    if toggle(
                        ui,
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, BROWSER_SWITCH_HEIGHT)),
                        &tr("Rainbow wordmark"),
                        rainbow_on,
                        true,
                        palette,
                        id.with("appearance-rainbow"),
                    ) {
                        response.push(SettingsAction::SetRainbowWordmark(!rainbow_on));
                    }
                    y += BROWSER_SWITCH_HEIGHT + APPEARANCE_SWITCH_GAP;

                    let silent_on = state.settings.animate_without_sound && decorated;
                    if toggle(
                        ui,
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, BROWSER_SWITCH_HEIGHT)),
                        &tr("Animate without sound too"),
                        silent_on,
                        decorated,
                        palette,
                        id.with("appearance-without-sound"),
                    ) {
                        response.push(SettingsAction::SetAnimateWithoutSound(!silent_on));
                    }
                    y += BROWSER_SWITCH_HEIGHT + APPEARANCE_ITEM_GAP;
                    draw_wrapped(
                        ui.painter(),
                        &silent_note,
                        small_font(),
                        palette.color(FxColor::HintText),
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, silent_note_h)),
                    );
                    y += silent_note_h + APPEARANCE_ITEM_GAP;

                    draw_wrapped(
                        ui.painter(),
                        &christmas_note,
                        small_font(),
                        palette.color(FxColor::HintText),
                        Rect::from_min_size(pos2(origin.x, y), vec2(width, christmas_note_h)),
                    );
                });
        },
    );
}

#[allow(clippy::too_many_lines)]
fn paint_visualizer_mini_preview(
    painter: &egui::Painter,
    rect: Rect,
    style: VisualizerStyle,
    accent: Color32,
) {
    let mid_y = rect.center().y;
    let soft = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 140);
    match style {
        VisualizerStyle::Classic => {
            let samples = [0.25_f32, 0.55, 0.85, 0.45, 0.95, 0.65, 0.4, 0.75, 0.35];
            let step = rect.width() / samples.len() as f32;
            for (i, amp) in samples.into_iter().enumerate() {
                let x = rect.left() + step * (i as f32 + 0.5);
                let h = rect.height() * 0.46 * amp;
                painter.line_segment(
                    [pos2(x, mid_y - h), pos2(x, mid_y + h)],
                    Stroke::new(2.0, accent),
                );
            }
        }
        VisualizerStyle::Wave => {
            let mut top = Vec::with_capacity(17);
            for i in 0..=16 {
                let t = i as f32 / 16.0;
                let amp = (t * std::f32::consts::TAU * 1.5).sin().abs() * 0.42 + 0.08;
                top.push(pos2(
                    rect.left() + t * rect.width(),
                    mid_y - amp * rect.height(),
                ));
            }
            painter.add(egui::Shape::line(top, Stroke::new(2.0, accent)));
            painter.line_segment(
                [pos2(rect.left(), mid_y), pos2(rect.right(), mid_y)],
                Stroke::new(1.0, soft),
            );
        }
        VisualizerStyle::Bars => {
            let bars = [0.35_f32, 0.7, 0.95, 0.55, 0.82, 0.48, 0.65];
            let gap = 3.0;
            let bar_w = (rect.width() - gap * (bars.len() - 1) as f32) / bars.len() as f32;
            for (i, amp) in bars.into_iter().enumerate() {
                let h = rect.height() * amp;
                let r = Rect::from_min_size(
                    pos2(rect.left() + i as f32 * (bar_w + gap), rect.bottom() - h),
                    vec2(bar_w.max(2.0), h),
                );
                painter.rect_filled(r, CornerRadius::same(2), accent);
            }
        }
        VisualizerStyle::Pulse => {
            let amps = [0.3_f32, 0.75, 1.0, 0.65, 0.9, 0.5];
            let gap = 4.0;
            let bar_w = (rect.width() - gap * (amps.len() - 1) as f32) / amps.len() as f32;
            for (i, amp) in amps.into_iter().enumerate() {
                let h = (rect.height() * amp).max(4.0);
                let r = Rect::from_center_size(
                    pos2(rect.left() + bar_w * 0.5 + i as f32 * (bar_w + gap), mid_y),
                    vec2(bar_w.max(3.0), h),
                );
                painter.rect_filled(r, CornerRadius::same(4), accent);
            }
        }
        VisualizerStyle::Dots => {
            let heights = [2_usize, 3, 2, 3, 2, 1];
            let cols = heights.len();
            let rows = 3_usize;
            let dx = rect.width() / cols as f32;
            let dy = rect.height() / rows as f32;
            for (c, &h) in heights.iter().enumerate() {
                for r in 0..rows {
                    let lit = rows - 1 - r < h;
                    let col = if lit {
                        accent
                    } else {
                        soft.gamma_multiply(0.45)
                    };
                    painter.circle_filled(
                        pos2(
                            rect.left() + dx * (c as f32 + 0.5),
                            rect.top() + dy * (r as f32 + 0.5),
                        ),
                        2.3,
                        col,
                    );
                }
            }
        }
        VisualizerStyle::Aurora => {
            for (layer, phase) in [(soft, 0.0_f32), (accent, 1.3_f32)] {
                let mut pts = Vec::with_capacity(17);
                for i in 0..=16 {
                    let t = i as f32 / 16.0;
                    let y =
                        mid_y + (t * std::f32::consts::TAU + phase).sin() * rect.height() * 0.28;
                    pts.push(pos2(rect.left() + t * rect.width(), y));
                }
                painter.add(egui::Shape::line(pts, Stroke::new(2.0, layer)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{every_translation, frame, test_context};
    use super::*;
    use crossfx_core::ThemeMode;

    fn content() -> Rect {
        Rect::from_min_size(pos2(5.0, 62.0), CONTENT_SIZE)
    }

    /// The pane the *original* lays its widgets out in: two points wider than CrossFX's, so the
    /// spec's tables can be checked against the same functions.
    fn original_pane() -> Rect {
        Rect::from_min_size(pos2(158.0, 63.0), vec2(449.0, 509.0))
    }

    fn local(pane: Rect, r: Rect) -> Rect {
        r.translate(-pane.min.to_vec2())
    }

    /// The state of a window drawn as CrossFX draws it — the window these tests
    /// describe, on whichever platform they run. Windows' own is drawn where a test says so.
    fn linux() -> SettingsState {
        SettingsState {
            platform: Platform::LINUX,
            ..SettingsState::default()
        }
    }

    fn populated() -> SettingsState {
        let devices = vec![
            DevicePriority {
                id: "alsa_output.pci-0000_00_1f.3".into(),
                name: "Speakers".into(),
                preset: Some(1),
                connected: true,
                present: true,
            },
            DevicePriority {
                id: "bluez_output.AC_12".into(),
                name: "Headphones".into(),
                preset: None,
                connected: false,
                present: false,
            },
        ];
        SettingsState {
            version: "0.1.0".into(),
            presets: vec!["General".into(), "Rock".into(), "Jazz".into()],
            devices,
            selected_device: Some(0),
            can_reset_presets: true,
            ..linux()
        }
    }

    #[test]
    fn the_window_is_six_hundred_and_ten_by_six_hundred_and_fifty_seven() {
        assert!((super::super::outer_size(CONTENT_SIZE) - WINDOW_SIZE).length() < 1e-4);
    }

    #[test]
    fn the_original_three_tab_buttons_keep_their_rows_and_crossfx_six_take_the_next() {
        // FxSettingsDialog.cpp:121-123, in content-local coordinates, and CrossFX's fourth to
        // ninth on the same sixty-point pitch: Browser at (20, 350, 150, 40), Appearance at
        // (20, 410, 150, 40), Assistant at (20, 470, 150, 40), Experimental at (20, 530, 150, 40).
        // The pitch stays the original's at every Windows-parity level, so the original's own
        // three buttons never move.
        let content = content();
        for (index, top) in [
            (0, 50.0),
            (1, 110.0),
            (2, 170.0),
            (3, 230.0),
            (4, 290.0),
            (5, 350.0),
            (6, 410.0),
            (7, 470.0),
            (8, 530.0),
        ] {
            let button = local(content, nav_button_rect(content, index));
            assert!((button.min - pos2(20.0, top)).length() < 1e-4, "{button:?}");
            assert!((button.size() - vec2(150.0, 40.0)).length() < 1e-4);
        }
        assert_eq!(
            SettingsTab::ALL.map(SettingsTab::index),
            [0, 1, 2, 3, 4, 5, 6, 7, 8],
            "the nav order is the index order"
        );
        assert_eq!(SettingsTab::ALL[3], SettingsTab::Microphone);
        assert_eq!(SettingsTab::Microphone.icon(), NavIcon::Microphone);
        assert_eq!(SettingsTab::ALL[4], SettingsTab::Applications);
        assert_eq!(SettingsTab::Applications.icon(), NavIcon::Applications);
        assert_eq!(SettingsTab::Applications.nav_label(), "Applications");
        assert_eq!(SettingsTab::Applications.pane_title(), "Applications");
        assert_eq!(SettingsTab::ALL[5], SettingsTab::Browser);
        assert_eq!(SettingsTab::Browser.icon(), NavIcon::Browser);
        assert_eq!(SettingsTab::Browser.nav_label(), "Browser");
        assert_eq!(SettingsTab::Browser.pane_title(), "Browser");
        assert_eq!(SettingsTab::ALL[6], SettingsTab::Appearance);
        assert_eq!(SettingsTab::Appearance.icon(), NavIcon::Appearance);
        assert_eq!(SettingsTab::Appearance.nav_label(), "Appearance");
        assert_eq!(SettingsTab::Appearance.pane_title(), "Appearance");
        assert_eq!(SettingsTab::ALL[7], SettingsTab::Assistant);
        assert_eq!(SettingsTab::Assistant.icon(), NavIcon::Assistant);
        assert_eq!(SettingsTab::Assistant.nav_label(), "Assistant");
        assert_eq!(SettingsTab::Assistant.pane_title(), "Assistant (MCP)");
        assert_eq!(SettingsTab::ALL[8], SettingsTab::Experimental);
        assert_eq!(SettingsTab::Experimental.icon(), NavIcon::Experimental);
        assert_eq!(SettingsTab::Experimental.nav_label(), "Experimental");
        assert_eq!(SettingsTab::Experimental.pane_title(), "Experimental");
        // The ninth button, Experimental, ends at 570 of the content's 570, in the same column:
        // the original pitch and size still fit, with no change to the original's rows.
        let last = nav_button_rect(content, 8);
        assert!((local(content, last).bottom() - 570.0).abs() < 1e-4);
        assert!(last.bottom() <= content.bottom() + 1e-4);
        assert!((last.left() - nav_button_rect(content, 0).left()).abs() < 1e-4);
        assert_eq!(BUTTON_Y, 50.0);
        assert_eq!(BUTTON_GAP, 20.0);
        // The assistant tab is offered on both platforms and belongs to the Everything class,
        // hidden when that level is offered; the Experimental tab stays last.
        assert!(SettingsTab::Assistant.offered_on(Platform::LINUX));
        assert!(SettingsTab::Assistant.offered_on(Platform::WINDOWS));
        assert_eq!(SettingsTab::Assistant.parity_class(), ParityClass::Full);
        assert!(SettingsTab::Assistant.shown(Platform::LINUX, &Settings::default()));
        assert!(SettingsTab::Assistant.shown(Platform::WINDOWS, &Settings::default()));
        assert_eq!(SettingsTab::ALL.last(), Some(&SettingsTab::Experimental));
    }

    #[test]
    fn the_pane_is_two_points_narrower_than_the_originals_overhanging_one() {
        let content = content();
        let pane = pane_rect(content);
        assert!((pane.left() - (content.left() + 153.0)).abs() < 1e-4);
        assert!((pane.top() - (content.top() + 1.0)).abs() < 1e-4);
        // The original's `getWidth() - SEPARATOR_X + 1` is 449 and overhangs by two points; 447
        // stops exactly at the content's edge.
        assert!((pane.width() - 447.0).abs() < 1e-4, "{pane:?}");
        assert!((pane.right() - content.right()).abs() < 1e-4);
        assert!((pane.height() - 569.0).abs() < 1e-4);
        // The rule sits at the pane's edge, not five points to its left as in the original.
        assert!((divider_x(content) - (pane.left() - 1.0)).abs() < 1e-4);
    }

    #[test]
    fn the_audio_panes_widgets_match_the_specs_table_when_given_the_originals_pane() {
        // docs/spec/06-dialogs.md §1.6, which is derived from the 449-wide pane.
        let pane = original_pane();
        let expect = |r: Rect, min: egui::Pos2, size: Vec2| {
            let r = local(pane, r);
            assert!(
                (r.min - min).length() < 1e-4,
                "{r:?} should start at {min:?}"
            );
            assert!(
                (r.size() - size).length() < 1e-4,
                "{r:?} should be {size:?}"
            );
        };
        expect(pane_title_rect(pane), pos2(20.0, 5.0), vec2(429.0, 24.0));
        expect(output_title_rect(pane), pos2(20.0, 50.0), vec2(400.0, 14.0));
        expect(output_list_rect(pane), pos2(20.0, 74.0), vec2(399.0, 260.0));
        expect(
            prioritize_toggle_rect(pane),
            pos2(20.0, 344.0),
            vec2(399.0, 30.0),
        );
        // CrossFX's second checkbox ten points under the original's, the group grown to hold it
        // and the reset button moved down by as much.
        expect(
            follow_toggle_rect(pane),
            pos2(20.0, 384.0),
            vec2(399.0, 30.0),
        );
        expect(group_rect(pane), pos2(10.0, 40.0), vec2(419.0, 384.0));
        // The reset button's row, whatever its measured width comes out as.
        let row = local(pane, reset_button_rect(pane, vec2(220.0, 24.0)));
        assert!((row.min - pos2(20.0, 444.0)).length() < 1e-4, "{row:?}");
    }

    #[test]
    fn the_follow_checkbox_asks_for_the_opposite_of_what_it_shows_and_greys_prioritize() {
        let pane = shown_pane();
        let follow = follow_toggle_rect(pane).left_center() + vec2(9.0, 0.0);
        let prioritize = prioritize_toggle_rect(pane).left_center() + vec2(9.0, 0.0);
        let mut state = populated();
        assert_eq!(
            click_settings(&state, follow),
            [SettingsAction::SetFollowSystemDefault(true)]
        );
        assert_eq!(
            click_settings(&state, prioritize),
            [SettingsAction::SetPrioritizeNewOutput(true)]
        );
        state.settings.follow_system_default = true;
        assert_eq!(
            click_settings(&state, follow),
            [SettingsAction::SetFollowSystemDefault(false)]
        );
        // While the system decides, where a new device goes decides nothing.
        assert!(click_settings(&state, prioritize).is_empty());
    }

    /// What the window says of the point `at` when the pointer rests there.
    fn tip_over(state: &SettingsState, at: egui::Pos2) -> Vec<String> {
        let mut window = Window::new(ThemeMode::Dark);
        window.ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let _ = window.frame(state, Vec::new());
        let before = painted(&window.frame(state, Vec::new()).1);
        // A frame to hover, one to lay the tip out, one that paints it.
        window.frame(state, vec![egui::Event::PointerMoved(at)]);
        window.frame(state, Vec::new());
        let mut after = painted(&window.frame(state, Vec::new()).1);
        after.retain(|text| !before.contains(text));
        after
    }

    /// The settings on Windows with the output on the APO.
    fn in_apo_mode() -> SettingsState {
        use crossfx_core::audio_mode::{ModeFacts, Resolution, resolve};
        let mut state = populated();
        state.platform = Platform::WINDOWS;
        state.modes.resolution = Some(Resolution {
            effective: Some(Entry::Apo),
            ..resolve(&AudioMode::Apo, &ModeFacts::default())
        });
        state
    }

    #[test]
    fn the_devices_switches_say_what_they_do_in_apo_mode_and_why_one_is_grey() {
        let pane = shown_pane();
        let prioritize = prioritize_toggle_rect(pane).left_center() + vec2(9.0, 0.0);
        let follow = follow_toggle_rect(pane).left_center() + vec2(9.0, 0.0);
        // In APO mode both work, for the microphones.
        let mut state = in_apo_mode();
        assert_eq!(
            click_settings(&state, prioritize),
            [SettingsAction::SetPrioritizeNewOutput(true)]
        );
        for at in [prioritize, follow] {
            assert_eq!(tip_over(&state, at), [SWITCH_IN_APO_MODE]);
        }
        let list = output_list_rect(pane);
        let row = pos2(list.left() + 60.0, list.top() + 30.0);
        assert_eq!(tip_over(&state, row), [ORDER_IN_APO_MODE]);
        state.settings.follow_system_default = true;
        assert_eq!(tip_over(&state, prioritize), [PRIORITIZE_WHILE_FOLLOWING]);
        // In another mode there is nothing to add.
        state.modes.resolution = None;
        assert_eq!(tip_over(&state, follow), [""; 0]);
        assert_eq!(tip_over(&state, row), [""; 0]);
    }

    #[test]
    fn grey_calibration_buttons_say_what_is_missing() {
        let mut state = microphone_state();
        state.platform = Platform::WINDOWS;
        assert_eq!(state.calibrate_microphone_inert(), None);
        state.has_microphone = false;
        assert_eq!(
            state.calibrate_microphone_inert().as_deref(),
            Some("No microphone is selected.")
        );
        // Without a cable that comes first: with it there is a microphone to select.
        state.cable_missing = true;
        assert_eq!(
            state.calibrate_microphone_inert().as_deref(),
            Some(MICROPHONE_NEEDS_CABLE)
        );
        state.capture_apo_supported = true;
        state.has_microphone = true;
        assert_eq!(state.calibrate_microphone_inert(), None);

        let mut state = in_apo_mode();
        assert_eq!(state.output_calibration, None);
        state.quiet_output = None;
        let layout = output_layout(shown_pane(), state.output_offers_cable());
        let button = pos2(layout.button.right() - 10.0, layout.button.center().y);
        assert_eq!(tip_over(&state, button), [CALIBRATE_NO_DEVICE]);
        state.output_calibration = Some("as it is".to_owned());
        assert_eq!(tip_over(&state, button), ["as it is"]);
    }

    #[test]
    fn the_pcs_sound_says_that_the_apo_cannot_add_it_only_where_the_apo_is() {
        let mut state = microphone_state();
        assert_eq!(state.pc_sound_hint(), PC_SOUND_MIC_HINT);
        state.capture_microphone = Some(crossfx_core::apo::ApoMicrophoneSnapshot {
            path: "apo".to_owned(),
            ..crossfx_core::apo::ApoMicrophoneSnapshot::default()
        });
        state.settings.audio_input_mode = crossfx_core::AudioInputMode::Apo;
        state.audio_input = Some(crossfx_core::audio_mode::resolve_input(
            &crossfx_core::AudioInputMode::Apo,
            &crossfx_core::audio_mode::InputFacts {
                windows_11: true,
                installed: true,
                mic_apo: crossfx_core::apo::MicApo::Default,
                ..crossfx_core::audio_mode::InputFacts::default()
            },
        ));
        assert!(state.capture_pane_active());
        assert!(state.pc_sound_hint().ends_with(PC_SOUND_IN_APO_MODE));
    }

    #[test]
    fn every_languages_hotkey_names_fit_their_column_set_no_smaller_than_seven_tenths() {
        // E6b: Russian "Использовать следующий шаблон" and German "Nächste Voreinstellung
        // verwenden" were cut to "Использовать следующий ш…" and "Nächste Voreinstellung verwe…".
        let ctx = test_context();
        let mut problems = Vec::new();
        let per_command = HotkeyCommand::ALL.map(|command| every_translation(command.label()));
        frame(&ctx, |ui| {
            for language in 0..per_command[0].len() {
                let code = per_command[0][language].0;
                let names: Vec<String> = per_command
                    .iter()
                    .map(|all| all[language].1.clone())
                    .collect();
                let font = hotkey_names_font(ui.ctx(), &names);
                for name in &names {
                    let used = ui
                        .painter()
                        .layout_no_wrap(name.clone(), font.clone(), Color32::PLACEHOLDER)
                        .size()
                        .x;
                    if used > general::HOTKEY_NAME_WIDTH {
                        problems.push(format!("{code}: {name:?} is {used:.0} at {}", font.size));
                    }
                }
                // One size for the column; the small font wherever every name fits it.
                if code == "en" {
                    assert_eq!(font, small_font());
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_languages_reset_button_stays_inside_the_audio_pane() {
        let ctx = test_context();
        let pane = pane_rect(content());
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            for (code, label) in every_translation(RESET_PRESETS) {
                let width = ui
                    .painter()
                    .layout_no_wrap(label.clone(), normal_font(), Color32::PLACEHOLDER)
                    .size()
                    .x;
                let button = reset_button_rect(pane, reset_button_size(&label, width));
                if button.bottom() > pane.bottom() {
                    problems.push(format!("{code}: {label:?} ends at {:.0}", button.bottom()));
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_language_fits_the_follow_checkbox_and_the_input_preference_heading() {
        let ctx = test_context();
        let pane = pane_rect(content());
        let follow_room = follow_toggle_rect(pane).width() - TICK_BOX_SIDE - TICK_BOX_GAP;
        let heading_room =
            input_preference_title_rect(pane, calibrate_button_rect(pane, vec2(220.0, 24.0)))
                .width();
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            for (key, room) in [
                (FOLLOW_SYSTEM_DEFAULT, follow_room),
                (INPUT_PREFERENCE_TITLE, heading_room),
            ] {
                for (code, text) in every_translation(key) {
                    let used = ui
                        .painter()
                        .layout_no_wrap(text.clone(), normal_font(), Color32::PLACEHOLDER)
                        .size()
                        .x;
                    if used > room {
                        problems.push(format!("{code}: {text:?} is {used:.0} in {room:.0}"));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_language_fits_the_pc_sound_checkbox_and_its_status_lines() {
        let ctx = test_context();
        let pane = pane_rect(content());
        let platform = Platform::WINDOWS;
        let toggle = pc_sound_toggle_rect_on(pane, platform);
        let room = toggle.width() - TICK_BOX_SIDE - TICK_BOX_GAP;
        let line = pc_sound_status_rect_on(pane, platform);
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            for (code, text) in every_translation(PC_SOUND_MIC) {
                let used = ui
                    .painter()
                    .layout_no_wrap(text.clone(), normal_font(), Color32::PLACEHOLDER)
                    .size();
                if used.x > room || used.y > toggle.height() + 1.0 {
                    problems.push(format!(
                        "{code}: {text:?} is {used:?} in {room:.0}x{}",
                        toggle.height()
                    ));
                }
            }
            for key in [
                "Not added: this Windows cannot exclude recording programs",
                "Not added: could not check recording programs",
                "Not added: no playback device",
                "Not added: Windows refused the capture",
            ] {
                for (code, text) in every_translation(key) {
                    let used = ui
                        .painter()
                        .layout_no_wrap(text.clone(), small_font(), Color32::PLACEHOLDER)
                        .size();
                    if used.x > line.width() || used.y > line.height() + 1.0 {
                        problems.push(format!(
                            "{code}: {text:?} is {used:?} in {:.0}x{}",
                            line.width(),
                            line.height()
                        ));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_reset_button_is_clamped_between_two_twenty_and_three_fifteen() {
        // FxSettingsDialog.cpp:308-313.
        let one_line = reset_button_size(RESET_PRESETS, 10.0);
        assert!((one_line.y - 24.0).abs() < 1e-4);
        assert!(
            (one_line.x - 220.0).abs() < 1e-4,
            "a tiny label should still be 220 wide"
        );

        let wide = reset_button_size(RESET_PRESETS, 1000.0);
        assert!((wide.x - 315.0).abs() < 1e-4, "{wide:?}");
        // …and a label that has to wrap gets a line per wrap, so the text stays inside: 400
        // points of text in a 291-point line is two lines.
        let translated = reset_button_size(RESET_PRESETS, 400.0);
        assert!((translated.y - 48.0).abs() < 1e-4, "{translated:?}");
        assert!(
            (wide.y - 72.0).abs() < 1e-4,
            "1000 points wraps to the three-line cap: {wide:?}"
        );

        // Height is 24 per line, up to three; a fourth line does not make it taller.
        let two = reset_button_size("Reset presets to\nfactory defaults", 10.0);
        assert!((two.y - 48.0).abs() < 1e-4);
        let many = reset_button_size("a\nb\nc\nd\ne", 10.0);
        assert!((many.y - 72.0).abs() < 1e-4, "{many:?}");
    }

    #[test]
    fn a_device_row_lays_out_like_the_specs_diagram() {
        // docs/spec/06-dialogs.md §1.7 for a 389 x 40 row: buttons at y 11, the combo 150 wide.
        let row = Rect::from_min_size(pos2(0.0, 0.0), vec2(389.0, 40.0));
        let middle_up = up_button_rect(row, 1, 3);
        assert!(
            (middle_up.min - pos2(5.0, 11.0)).length() < 1e-4,
            "{middle_up:?}"
        );
        assert!((middle_up.size() - vec2(18.0, 18.0)).length() < 1e-4);

        let middle_down = down_button_rect(row, 1, 3);
        assert!((middle_down.left() - 23.0).abs() < 1e-4, "{middle_down:?}");

        // The first row has no ▲, so its ▼ moves into the gap; the last has no ▼, so its ▲ does.
        assert!((down_button_rect(row, 0, 3).left() - 14.0).abs() < 1e-4);
        assert!((up_button_rect(row, 2, 3).left() - 14.0).abs() < 1e-4);

        let combo = preset_combo_rect(row);
        assert!((combo.width() - 150.0).abs() < 1e-4);
        assert!((combo.top() - 2.0).abs() < 1e-4);
        assert!((combo.height() - 36.0).abs() < 1e-4);

        let name = device_name_rect(row);
        assert!((name.left() - 46.0).abs() < 1e-4, "{name:?}");
        assert!((name.right() - (combo.left() - 5.0)).abs() < 1e-4);
    }

    #[test]
    fn the_remove_button_is_a_margin_in_from_the_row_not_four_points_further_left() {
        // FxOutputPreference.cpp:129 uses `bounds.getWidth()` where `bounds.getRight()` is meant,
        // which would put a 389 point row's ✕ at x 366 instead of 364. CrossFX corrects it.
        let row = Rect::from_min_size(pos2(0.0, 0.0), vec2(389.0, 40.0));
        let remove = remove_button_rect(row);
        assert!(
            (remove.right() - (389.0 - 2.0 - 5.0)).abs() < 1e-4,
            "{remove:?}"
        );
        assert!((remove.size() - vec2(18.0, 18.0)).length() < 1e-4);
        assert!((remove.top() - 11.0).abs() < 1e-4);
    }

    #[test]
    fn nothing_in_a_device_row_overlaps_anything_else() {
        let row = Rect::from_min_size(pos2(0.0, 0.0), vec2(389.0, 40.0));
        let name_left = device_name_rect(row).left();
        for (index, count) in [(0, 3), (1, 3), (2, 3), (0, 1)] {
            // A button only has a rect worth checking on the rows that draw it: the first row has
            // no ▲ and the last no ▼ (`FxOutputPreference.cpp:100-101`).
            let up = (index > 0).then(|| up_button_rect(row, index, count));
            let down = (index + 1 < count).then(|| down_button_rect(row, index, count));
            if let (Some(up), Some(down)) = (up, down) {
                assert!(up.right() <= down.left() + 1e-4, "{up:?} overlaps {down:?}");
            }
            for button in [up, down].into_iter().flatten() {
                assert!(
                    button.right() <= name_left + 1e-4,
                    "{button:?} runs under the device name"
                );
            }
        }
        assert!(device_name_rect(row).right() <= preset_combo_rect(row).left());
        assert!(preset_combo_rect(row).right() <= remove_button_rect(row).left());
    }

    #[test]
    fn a_device_row_is_numbered_from_one() {
        let device = DevicePriority {
            id: "id".into(),
            name: "Speakers (Realtek)".into(),
            preset: None,
            connected: true,
            present: true,
        };
        assert_eq!(device.label(0), "1. Speakers (Realtek)");
        assert_eq!(device.label(9), "10. Speakers (Realtek)");
    }

    #[test]
    fn the_general_pane_keeps_the_originals_hotkey_column_geometry() {
        let pane = original_pane();
        let language = local(pane, language_rect(pane));
        assert!(
            (language.min - pos2(20.0, 50.0)).length() < 1e-4,
            "{language:?}"
        );
        assert!((language.size() - vec2(300.0, 30.0)).length() < 1e-4);

        // Exactly where the original puts them once `launch_toggle_` is visible: 20 below the
        // switch, 20 below the launch checkbox, then 10 apart (`FxSettingsDialog.cpp:426-439`).
        for (index, top) in [(0, 100.0), (1, 150.0), (2, 190.0)] {
            let row = local(pane, toggle_rect(pane, index));
            assert!((row.min - pos2(20.0, top)).length() < 1e-4, "{row:?}");
            assert!((row.size() - vec2(429.0, 30.0)).length() < 1e-4);
        }
        // …the interface font's row in the slot "Disable keyboard shortcuts" used to occupy…
        let font = local(pane, font_row_rect(pane));
        assert!((font.min - pos2(20.0, 230.0)).length() < 1e-4, "{font:?}");
        assert!((font.height() - 30.0).abs() < 1e-4);
        // …and the shortcut table five points under it.
        for (hotkeys, pitch) in [
            (HotkeyPane::on(Platform::LINUX), 27.0),
            (HotkeyPane::on(Platform::WINDOWS), 30.0),
        ] {
            let layout = GeneralLayout::new(pane, 0.0, &hotkeys);
            let title = local(pane, layout.hotkey_title);
            assert!((title.top() - 265.0).abs() < 1e-4, "{title:?}");
            let first = layout.hotkey_note.unwrap_or(layout.hotkey_title);
            assert!(first.bottom() <= layout.hotkey_rows[0].top());

            // Six rows, thirty apart on Windows, indented to x 45 and 20 tall — all as in the original.
            for row in &layout.hotkey_rows {
                assert!((row.left() - (pane.left() + 45.0)).abs() < 1e-4);
                assert!((row.height() - 20.0).abs() < 1e-4);
            }
            for pair in layout.hotkey_rows.windows(2) {
                assert!((pair[1].top() - pair[0].top() - pitch).abs() < 1e-4);
            }
            // And the whole of it fits the pane without scrolling.
            assert!(layout.bottom() + general::BOTTOM_MARGIN <= pane.bottom());
        }
        // The note is Linux's; a chord that was not taken makes room for its line on Windows.
        let linux = GeneralLayout::new(pane, 0.0, &HotkeyPane::on(Platform::LINUX));
        assert!(linux.hotkey_note.is_some());
        let windows = GeneralLayout::new(pane, 0.0, &HotkeyPane::on(Platform::WINDOWS));
        assert!(windows.hotkey_note.is_none());
        let refused = GeneralLayout::new(pane, 0.0, &recording(HotkeyCommand::NextPreset));
        assert_eq!(refused.hotkey_rows[2], windows.hotkey_rows[2]);
        for index in 3..HotkeyCommand::COUNT {
            let moved = refused.hotkey_rows[index].top() - windows.hotkey_rows[index].top();
            assert!((moved - general::HOTKEY_PROBLEM_HEIGHT).abs() < 1e-4);
        }
        assert!(refused.bottom() + general::BOTTOM_MARGIN <= pane.bottom());
    }

    /// Windows' rows, `command`'s recording after a chord that was not taken.
    fn recording(command: HotkeyCommand) -> HotkeyPane {
        let mut rows: [HotkeyRow; HotkeyCommand::COUNT] = Default::default();
        rows[command as usize] = HotkeyRow {
            chord: Some("Ctrl+Alt+P".to_owned()),
            problem: Some(HotkeyProblem::Taken("Ctrl+Alt+N".to_owned())),
        };
        HotkeyPane::Editors {
            rows,
            recording: Some(command),
        }
    }

    #[test]
    fn a_click_on_a_shortcuts_box_records_it_and_linux_has_no_box() {
        let content = content();
        let mut state = SettingsState {
            tab: SettingsTab::General,
            hotkeys: HotkeyPane::on(Platform::WINDOWS),
            platform: Platform::WINDOWS,
            ..SettingsState::default()
        };
        for command in HotkeyCommand::ALL {
            let layout = GeneralLayout::new(pane_rect(content), 0.0, &state.hotkeys);
            let row = layout.hotkey_rows[command as usize];
            let at = pos2(row.right() - 60.0, row.center().y);
            assert_eq!(
                click_settings(&state, at),
                [SettingsAction::RecordHotkey(command)]
            );
        }
        state.hotkeys = HotkeyPane::Commands;
        state.platform = Platform::LINUX;
        let layout = GeneralLayout::new(pane_rect(content), 0.0, &state.hotkeys);
        let row = layout.hotkey_rows[0];
        assert!(click_settings(&state, pos2(row.right() - 60.0, row.center().y)).is_empty());
        // The portal's button asks the desktop, unless it is being asked already.
        for asking in [false, true] {
            state.hotkeys = HotkeyPane::Portal {
                triggers: Default::default(),
                asking,
                failed: false,
            };
            let title = GeneralLayout::new(pane_rect(content), 0.0, &state.hotkeys).hotkey_title;
            let pressed = click_settings(&state, pos2(title.right() - 30.0, title.center().y));
            assert_eq!(pressed == [SettingsAction::SetUpHotkeys], !asking);
        }
    }

    #[test]
    fn every_languages_hotkey_note_fits_the_box_it_is_wrapped_into() {
        // Measured with the real faces, because a note that overflows would be painted straight
        // over the first row of the table. Chinese lines are taller for the CJK face.
        let ctx = test_context();
        let pane = pane_rect(content());
        let portal = |failed| HotkeyPane::Portal {
            triggers: Default::default(),
            asking: false,
            failed,
        };
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            for hotkeys in [HotkeyPane::Commands, portal(false), portal(true)] {
                let (note, _) = hotkeys.note().expect("a note");
                let box_ = GeneralLayout::new(pane, 0.0, &hotkeys)
                    .hotkey_note
                    .expect("its box");
                for (code, text) in every_translation(note) {
                    let size = ui
                        .painter()
                        .layout(text, small_font(), Color32::PLACEHOLDER, box_.width())
                        .size();
                    if size.y > box_.height() || size.x > box_.width() {
                        problems.push(format!("{code}: {size:?} in {:?}", box_.size()));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_hotkey_commands_are_the_originals_five_in_order_and_the_next_speed_mode() {
        let expected = [
            ("Turn CrossFX On/Off", "crossfx --toggle-power"),
            ("Open/Close CrossFX", "crossfx --toggle-window"),
            ("Use Next Preset", "crossfx --next-preset"),
            ("Use Previous Preset", "crossfx --prev-preset"),
            ("Change Playback Device", "crossfx --next-output"),
            ("Use Next Speed Mode", "crossfx --next-speed-mode"),
        ];
        assert_eq!(expected.len(), HotkeyCommand::COUNT);
        for (command, (label, line)) in HotkeyCommand::ALL.into_iter().zip(expected) {
            assert_eq!(command.label(), label);
            assert_eq!(command.command_line(), line);
            // Every row names a command a compositor can actually run: the program's own.
            assert!(
                command
                    .command_line()
                    .starts_with(&format!("{} --", crossfx_core::identity::BINARY)),
                "{:?} offers {}",
                command,
                command.command_line()
            );
        }
    }

    #[test]
    fn the_language_list_starts_with_the_system_entry_and_then_the_originals_list() {
        let all = LanguageChoice::all();
        assert_eq!(all[0], LanguageChoice::System);
        assert_eq!(all.len(), 1 + i18n::LANGUAGES.len());
        assert_eq!(all[1], LanguageChoice::Code("en"));
        assert_eq!(all[2], LanguageChoice::Code("id"), "Bahasa Indonesia");
        assert_eq!(all[all.len() - 1], LanguageChoice::Code("ko"), "한국어");
        // No Hungarian: the original's binary declares it but never shipped its table.
        assert!(!all.contains(&LanguageChoice::Code("hu")));
    }

    #[test]
    fn at_interface_the_language_list_runs_in_the_windows_order_with_the_same_names() {
        // 0.4.0 audit #28 set back at «Like the original FxSound LLC» = Interface
        // (`FxLanguage.cpp:25`): the order only; Türkçe, ไทย and Čeština keep their real names.
        let level = WindowsParity::Interface;
        let all = LanguageChoice::all_at(level);
        assert_eq!(all.len(), LanguageChoice::all().len());
        assert_eq!(
            all[..6],
            [
                LanguageChoice::System,
                LanguageChoice::Code("en"),
                LanguageChoice::Code("ar"),
                LanguageChoice::Code("ba"),
                LanguageChoice::Code("bg"),
                LanguageChoice::Code("hr"),
            ]
        );
        assert_eq!(all[all.len() - 1], LanguageChoice::Code("zh-TW"));
        assert_eq!(LanguageChoice::Code("tr").label(), "Türkçe");
        // Off keeps the order of the names.
        assert_eq!(
            LanguageChoice::all_at(WindowsParity::Off),
            LanguageChoice::all()
        );
    }

    #[test]
    fn the_current_choice_follows_the_settings_and_falls_back_to_the_system() {
        let mut settings = Settings::default();
        assert_eq!(LanguageChoice::current(&settings), LanguageChoice::System);
        settings.choose_language(Some("ru"));
        assert_eq!(
            LanguageChoice::current(&settings),
            LanguageChoice::Code("ru")
        );
        assert_eq!(LanguageChoice::Code("ru").setting().as_deref(), Some("ru"));
        assert_eq!(LanguageChoice::System.setting(), None);
        // An explicit code without a table (an old settings file, say) is the system entry.
        settings.choose_language(Some("hu"));
        assert_eq!(LanguageChoice::current(&settings), LanguageChoice::System);
        // The ISO spelling of one with a table is that table (0.4.0 audit #28).
        settings.choose_language(Some("uk"));
        assert_eq!(
            LanguageChoice::current(&settings),
            LanguageChoice::Code("ua")
        );
    }

    /// A window that draws the language list alone, in CrossFX's faces or the original look's.
    fn language_window(original_look: bool) -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::typeface::shown_definitions(original_look));
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .drop_without_applying_deltas();
        ctx
    }

    #[test]
    fn every_languages_own_name_has_its_glyphs_in_the_bundled_faces() {
        let mut missing = Vec::new();
        for original_look in [false, true] {
            let ctx = language_window(original_look);
            ctx.fonts_mut(|fonts| {
                for language in &i18n::LANGUAGES {
                    let name = i18n::native_name(language.code);
                    for c in name.chars().filter(|c| *c != ' ') {
                        for font in [crate::theme::semibold(14.0), crate::theme::semibold(17.0)] {
                            if !fonts.has_glyph(&font, c) {
                                missing.push(format!("{}: {c:?} of {name}", language.code));
                            }
                        }
                    }
                }
            });
        }
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn the_system_entry_is_shown_whole_in_the_closed_box_in_every_language() {
        let box_rect = language_rect(original_pane());
        let room = crate::widgets::combo::text_box(box_rect).width();
        let font = crate::theme::semibold(crate::widgets::combo::font_size(box_rect.height()));
        let ctx = language_window(false);
        ctx.run_ui(egui::RawInput::default(), |ui| {
            for (code, text) in every_translation("System language") {
                // The session's language is most likely the window's own; the longest name is for
                // a window set to another.
                let own = if code == "en" { "pt-br" } else { code };
                let label = format!("{text} · {}", i18n::native_name(own));
                assert!(
                    crate::widgets::combo::shows_whole(ui.painter(), &label, font.clone(), room),
                    "{code}: {label}"
                );
            }
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn a_language_is_picked_from_the_list_at_every_level_of_the_original() {
        for level in WindowsParity::ALL {
            let ctx = language_window(level != WindowsParity::Off);
            let mut assets = AssetCache::new();
            let rect = Rect::from_min_size(pos2(20.0, 50.0), vec2(300.0, 30.0));
            let mut frame = |events: Vec<egui::Event>| {
                let mut picked = None;
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    let next = language_list(
                        ui,
                        rect,
                        LanguageChoice::Code("ru"),
                        level,
                        Palette::new(crossfx_core::ThemeMode::Dark),
                        &mut assets,
                        Id::unique("language"),
                    );
                    picked = picked.or(next);
                })
                .drop_without_applying_deltas();
                picked
            };
            let button = |pressed| egui::Event::PointerButton {
                pos: rect.center(),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            let key = |key| {
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::default(),
                }]
            };
            let open = [
                vec![egui::Event::PointerMoved(rect.center())],
                vec![button(true)],
                vec![button(false)],
                Vec::new(),
            ];
            for events in open.clone() {
                assert_eq!(frame(events), None);
            }
            // The same one again changes nothing.
            assert_eq!(frame(key(egui::Key::Enter)), None, "{level:?}");
            for events in open {
                assert_eq!(frame(events), None);
            }
            assert_eq!(frame(key(egui::Key::Home)), None);
            assert_eq!(frame(key(egui::Key::ArrowDown)), None);
            assert_eq!(
                frame(key(egui::Key::Enter)),
                Some(LanguageChoice::Code("en")),
                "{level:?}"
            );
        }
    }

    /// pb1: Esc in the open language list closes the list, and Settings only at the next Esc.
    #[test]
    fn escape_in_the_open_language_list_closes_the_list_and_not_settings() {
        let state = SettingsState {
            tab: SettingsTab::General,
            ..linux()
        };
        let mut window = Window::new(ThemeMode::Dark);
        let painted = |window: &mut Window| {
            let (actions, shapes) = window.frame(&state, Vec::new());
            assert_eq!(actions, []);
            crate::views::testing::texts(&shapes).len()
        };
        painted(&mut window);
        let shut = painted(&mut window);
        let combo = language_rect(shown_pane());
        assert_eq!(window.click(&state, combo.center()), []);
        assert!(painted(&mut window) > shut, "the list is open");

        let escape = || {
            vec![
                key_event(egui::Key::Escape, true),
                key_event(egui::Key::Escape, false),
            ]
        };
        let (actions, _) = window.frame(&state, escape());
        assert_eq!(actions, [], "Settings stays");
        assert_eq!(painted(&mut window), shut, "the list is shut");

        let (actions, _) = window.frame(&state, escape());
        assert_eq!(actions, [SettingsAction::Close]);
    }

    #[test]
    fn the_list_shows_native_names_and_names_the_system_language() {
        assert_eq!(LanguageChoice::Code("pt").label(), "Português");
        assert_eq!(LanguageChoice::Code("pt-br").label(), "Português (Brasil)");
        assert_eq!(LanguageChoice::Code("tr").label(), "Türkçe");
        let system = LanguageChoice::System.label();
        assert!(
            system.contains(i18n::native_name(i18n::system_language())),
            "{system}"
        );
    }

    #[test]
    fn the_help_pane_matches_the_specs_table() {
        // docs/spec/06-dialogs.md §1.9.
        let pane = original_pane();
        let [version_title, version_text, changelog, notices] = help_rows(pane);
        let expect = |r: Rect, min: egui::Pos2, size: Vec2| {
            let r = local(pane, r);
            assert!(
                (r.min - min).length() < 1e-4,
                "{r:?} should start at {min:?}"
            );
            assert!(
                (r.size() - size).length() < 1e-4,
                "{r:?} should be {size:?}"
            );
        };
        expect(version_title, pos2(20.0, 50.0), vec2(429.0, 24.0));
        expect(version_text, pos2(20.0, 84.0), vec2(429.0, 20.0));
        expect(changelog, pos2(25.0, 114.0), vec2(424.0, 24.0));
        // CrossFX's own row, under the changelog's.
        expect(notices, pos2(25.0, 138.0), vec2(424.0, 24.0));
    }

    #[test]
    fn the_help_pane_has_two_links_under_the_version_and_each_does_its_own_thing() {
        // "Changelog" shows the bundled list of changes; "Third-party notices" (the driver design
        // §4.1) asks the application to show the folder the notices are installed in, on either
        // platform.
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let state = SettingsState {
                tab: SettingsTab::Help,
                platform,
                ..SettingsState::default()
            };
            let [_, _, changelog, notices] = help_rows(shown_pane());
            // A link answers where its text is: at the start of its row.
            let on = |row: Rect| pos2(row.left() + 8.0, row.center().y);
            let mut window = Window::new(ThemeMode::Dark);
            assert_eq!(
                window.click(&state, on(changelog)),
                [SettingsAction::ShowChangelog],
                "{platform:?}"
            );
            let mut window = Window::new(ThemeMode::Dark);
            assert_eq!(
                window.click(&state, on(notices)),
                [SettingsAction::ShowThirdPartyNotices],
                "{platform:?}"
            );
            // The rows are one under another, so a click is on one link only.
            assert!(notices.top() >= changelog.bottom());
        }
        assert_eq!(THIRD_PARTY_NOTICES_LINK, "Third-party notices");
    }

    #[test]
    fn the_help_panes_update_check_and_diagnostics_each_ask_for_their_own_thing() {
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let mut state = SettingsState {
                tab: SettingsTab::Help,
                platform,
                ..SettingsState::default()
            };
            let blocks = help_blocks(shown_pane(), platform);
            let on = |row: Rect| pos2(row.left() + 9.0, row.center().y);
            let click = |state: &SettingsState, row: Rect| {
                Window::new(ThemeMode::Dark).click(state, on(row))
            };
            assert_eq!(
                click(&state, blocks.switch),
                [SettingsAction::SetUpdateCheck(true)]
            );
            state.settings.update_check = Some(true);
            assert_eq!(
                click(&state, blocks.switch),
                [SettingsAction::SetUpdateCheck(false)]
            );
            assert_eq!(
                click(&state, blocks.check),
                [SettingsAction::CheckForUpdates]
            );
            assert_eq!(
                click(&state, blocks.save),
                [SettingsAction::SaveDiagnostics]
            );
            // A plain line is no link; a newer version's is.
            state.updates.line = Some("a line of text".to_owned());
            assert_eq!(click(&state, blocks.update_line), []);
            state.updates.newer = true;
            assert_eq!(
                click(&state, blocks.update_line),
                [SettingsAction::OpenNewRelease]
            );
            state.updates.checking = true;
            state.diagnostics.busy = true;
            assert_eq!(click(&state, blocks.check), []);
            assert_eq!(click(&state, blocks.save), []);
        }
    }

    #[test]
    fn the_help_panes_blocks_stay_in_the_pane_and_hold_every_languages_notes() {
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let blocks = help_blocks(shown_pane(), platform);
            assert!(blocks.diagnostics_note.bottom() <= shown_pane().bottom() - 8.0);
            assert_eq!(blocks.packages.is_some(), platform == Platform::LINUX);
        }
        let ctx = test_context();
        frame(&ctx, |ui| {
            let width = shown_pane().width() - 2.0 * X_MARGIN;
            for (key, height) in [
                (PACKAGES_UPDATE, help::NOTE_HEIGHT),
                (DIAGNOSTICS_NOTE, help::DIAGNOSTICS_NOTE_HEIGHT),
            ] {
                for (language, text) in every_translation(key) {
                    let galley = ui
                        .painter()
                        .layout(text, small_font(), Color32::WHITE, width);
                    assert!(
                        galley.size().y <= height,
                        "{language}: {key:?} is {} tall",
                        galley.size().y
                    );
                }
            }
        });
    }

    #[test]
    fn the_version_string_is_not_translated_and_carries_its_v() {
        let state = SettingsState {
            version: "1.1.25".into(),
            ..linux()
        };
        assert_eq!(state.version_text(), "v1.1.25");
    }

    #[test]
    fn the_defaults_match_the_persistence_table() {
        // docs/spec/06-dialogs.md §8.
        let settings = Settings::default();
        assert!(!settings.prioritize_new_output);
        assert!(!settings.hide_help_tooltips);
        assert!(!settings.hide_notifications);
        assert_eq!(settings.language, "en");
        assert!(settings.language_follows_system);
        assert_eq!(settings.max_user_presets, 120);
        assert!(!settings.run_minimized);
    }

    #[test]
    fn a_row_can_only_move_where_there_is_room() {
        let state = populated();
        assert!(!state.can_move_up(0));
        assert!(state.can_move_down(0));
        assert!(state.can_move_up(1));
        assert!(!state.can_move_down(1));
        // An index past the end cannot move at all.
        assert!(!state.can_move_up(9));
        assert!(!state.can_move_down(9));
    }

    #[test]
    fn every_pane_draws_in_both_palettes_and_asks_for_nothing_on_its_own() {
        let ctx = test_context();
        let mut assets = AssetCache::new();
        let mut icons = NavIcons::new();
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let mut state = populated();
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            for tab in SettingsTab::ALL {
                state.tab = tab;
                frame(&ctx, |ui| {
                    let response = SettingsDialog::new(&state).show(
                        ui,
                        outer,
                        Palette::new(mode),
                        &mut assets,
                        &mut icons,
                    );
                    assert!(
                        response.is_empty(),
                        "{tab:?} in {mode:?} emitted {:?}",
                        response.actions
                    );
                });
            }
        }
        // The nine nav icons were rasterised exactly once each per size.
        assert!(!icons.is_empty());
        let cached = icons.len();
        icons.clear();
        assert!(icons.is_empty());
        assert_eq!(cached, 9);
    }

    #[test]
    fn an_empty_device_list_and_an_empty_preset_list_still_draw() {
        let ctx = test_context();
        let mut assets = AssetCache::new();
        let mut icons = NavIcons::new();
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let state = linux();
        frame(&ctx, |ui| {
            let response = SettingsDialog::new(&state).show(
                ui,
                outer,
                Palette::new(ThemeMode::Dark),
                &mut assets,
                &mut icons,
            );
            assert!(response.is_empty());
        });
    }

    #[test]
    fn the_nine_nav_icons_rasterise() {
        for icon in [
            NavIcon::Speaker,
            NavIcon::Settings,
            NavIcon::Question,
            NavIcon::Microphone,
            NavIcon::Applications,
            NavIcon::Experimental,
            NavIcon::Browser,
            NavIcon::Appearance,
            NavIcon::Assistant,
        ] {
            let raster = rasterise(icon.svg_bytes(), 20, 20)
                .unwrap_or_else(|| panic!("{icon:?} failed to render"));
            assert_eq!(raster.resolution(), [20, 20]);
            assert!(
                raster.pixels().iter().any(|p| p.a() > 0),
                "{icon:?} rendered blank"
            );
        }
    }

    #[test]
    fn crossfx_own_icons_are_the_same_single_grey_as_the_others() {
        // Every inked pixel of CrossFX's icons is #7E7E7E, as in `speaker.svg`: no second colour,
        // and nothing themed, because the nav icons have no per-theme variant.
        for icon in [
            NavIcon::Microphone,
            NavIcon::Applications,
            NavIcon::Experimental,
            NavIcon::Browser,
            NavIcon::Appearance,
            NavIcon::Assistant,
        ] {
            let raster = rasterise(icon.svg_bytes(), 48, 48).expect("renders");
            let mut inked = 0;
            for pixel in raster.pixels() {
                let [r, g, b, a] = pixel.to_srgba_unmultiplied();
                if a > 64 {
                    inked += 1;
                    for channel in [r, g, b] {
                        assert!(
                            channel.abs_diff(0x7E) <= 2,
                            "{icon:?}: a pixel of {r:02x}{g:02x}{b:02x}"
                        );
                    }
                }
            }
            // A capsule, a cradle and a stand; a window and its title bar: a real share of the
            // square, but far from all of it.
            let share = inked as f32 / raster.pixels().len() as f32;
            assert!(
                (0.1..0.5).contains(&share),
                "{icon:?}: {share} of the square is inked"
            );
        }
    }

    #[test]
    fn the_applications_icon_is_a_window_with_its_title_bar_filled() {
        // Rendered at 24, one pixel per unit of the grid: the bar across the top is solid, the
        // window's inside is empty, and its frame is there on both sides.
        let raster = rasterise(NavIcon::Applications.svg_bytes(), 24, 24).expect("renders");
        let alpha = |x: usize, y: usize| raster.pixels()[y * 24 + x].a();
        assert!(alpha(12, 6) > 200, "the title bar is filled");
        assert!(alpha(12, 14) == 0, "the window is empty inside");
        assert!(
            alpha(4, 14) > 100 && alpha(19, 14) > 100,
            "the frame's sides"
        );
        assert!(alpha(12, 19) > 100, "the frame's bottom");
        assert!(
            alpha(0, 0) == 0 && alpha(23, 23) == 0,
            "the corners are clear"
        );
    }

    // ---- the microphone pane ------------------------------------------------------------------

    fn microphone_state() -> SettingsState {
        SettingsState {
            tab: SettingsTab::Microphone,
            has_microphone: true,
            ..populated()
        }
    }

    /// Every rectangle the Microphone pane draws into on `platform`, by name, for a button of
    /// `button_size`: on Windows with its «Источник эха» row, caption and combo.
    fn microphone_rects(pane: Rect, button_size: Vec2, platform: Platform) -> Vec<(String, Rect)> {
        let mut rects = Vec::new();
        for index in 0..microphone::STEPPER_ROWS {
            rects.push((
                format!("caption {index}"),
                microphone_label_rect_on(pane, index, platform),
            ));
            rects.push((
                format!("stepper {index}"),
                microphone_stepper_rect_on(pane, index, platform),
            ));
        }
        let button = calibrate_button_rect_on(pane, button_size, platform);
        rects.extend([
            ("echo".to_owned(), echo_toggle_rect_on(pane, platform)),
            (
                "echo status".to_owned(),
                echo_status_rect_on(pane, platform),
            ),
            ("calibrate".to_owned(), button),
            (
                "record".to_owned(),
                calibration_record_rect_on(pane, button, platform),
            ),
            (
                "preference heading".to_owned(),
                input_preference_title_rect_on(pane, button, platform),
            ),
            (
                "preference list".to_owned(),
                input_preference_list_rect_on(pane, button, platform),
            ),
        ]);
        if platform.echo_reference {
            rects.extend([
                ("echo reference".to_owned(), echo_reference_label_rect(pane)),
                (
                    "echo reference combo".to_owned(),
                    echo_reference_combo_rect(pane),
                ),
            ]);
        }
        if platform.pc_sound_mic {
            rects.extend([
                (
                    "pc sound".to_owned(),
                    pc_sound_toggle_rect_on(pane, platform),
                ),
                (
                    "pc sound status".to_owned(),
                    pc_sound_status_rect_on(pane, platform),
                ),
            ]);
        }
        rects
    }
    #[test]
    fn the_microphone_pane_lays_out_on_the_other_panes_grid() {
        let pane = pane_rect(content());
        // Four stepper rows forty apart from the y every pane starts at, captions from the margin.
        for (index, top) in [(0, 50.0), (1, 90.0), (2, 130.0), (3, 170.0)] {
            let caption = local(pane, microphone_label_rect(pane, index));
            let stepper = local(pane, microphone_stepper_rect(pane, index));
            assert!(
                (caption.min - pos2(20.0, top)).length() < 1e-4,
                "{caption:?}"
            );
            // 447 - 20 - 200: the stepper is flush with the right margin.
            assert!(
                (stepper.min - pos2(227.0, top)).length() < 1e-4,
                "{stepper:?}"
            );
            assert!((stepper.size() - vec2(200.0, 30.0)).length() < 1e-4);
            assert!((caption.right() - 217.0).abs() < 1e-4, "{caption:?}");
        }
        // The checkbox ten below the last stepper — the fifth row of their grid — its status line
        // under it and indented to its caption, the button ten below that.
        let echo = local(pane, echo_toggle_rect(pane));
        assert!((echo.min - pos2(20.0, 210.0)).length() < 1e-4, "{echo:?}");
        assert!((echo.size() - vec2(407.0, 30.0)).length() < 1e-4);
        let status = local(pane, echo_status_rect(pane));
        assert!(
            (status.min - pos2(48.0, 240.0)).length() < 1e-4,
            "{status:?}"
        );
        let button = local(pane, calibrate_button_rect(pane, vec2(220.0, 24.0)));
        assert!(
            (button.min - pos2(20.0, 270.0)).length() < 1e-4,
            "{button:?}"
        );
        let record = local(
            pane,
            calibration_record_rect(pane, calibrate_button_rect(pane, vec2(220.0, 24.0))),
        );
        assert!(
            (record.min - pos2(20.0, 304.0)).length() < 1e-4,
            "{record:?}"
        );
        // The microphones' priority list: its heading ten under the record line, the list ten
        // under that, as wide as the Audio pane's, four 32-point rows and the insets tall, and
        // clear of the bottom margin.
        let button = calibrate_button_rect(pane, vec2(220.0, 24.0));
        let heading = local(pane, input_preference_title_rect(pane, button));
        assert!(
            (heading.min - pos2(20.0, 334.0)).length() < 1e-4,
            "{heading:?}"
        );
        let list = local(pane, input_preference_list_rect(pane, button));
        assert!((list.min - pos2(20.0, 358.0)).length() < 1e-4, "{list:?}");
        assert!(
            (list.size() - vec2(397.0, 4.0 * 32.0 + 10.0)).length() < 1e-4,
            "{list:?}"
        );
        assert!(list.bottom() <= pane.height() - microphone::BOTTOM_MARGIN);
    }

    #[test]
    fn four_microphones_fit_the_list_under_every_languages_calibration_button() {
        // Every translation of the button's label fits one line of it (see
        // `every_language_fits_the_microphone_captions_and_values_between_their_edges`), and a
        // one-line button of any width leaves the list its four whole rows.
        let pane = pane_rect(content());
        for width in [audio::RESET_MIN_WIDTH, audio::RESET_MAX_WIDTH] {
            let button = calibrate_button_rect(pane, vec2(width, audio::RESET_LINE_HEIGHT));
            let rows =
                input_preference_list_rect(pane, button).shrink(microphone::PREFERENCE_INSET);
            let fit = rows.height() / microphone::PREFERENCE_ROW_HEIGHT;
            assert!(
                (fit - microphone::PREFERENCE_ROWS as f32).abs() < 1e-4,
                "{fit} rows fit a button {width} wide"
            );
        }
        let ctx = test_context();
        frame(&ctx, |ui| {
            for (code, text) in every_translation(CALIBRATE_MICROPHONE) {
                let used = ui
                    .painter()
                    .layout_no_wrap(text.clone(), normal_font(), Color32::PLACEHOLDER)
                    .size()
                    .x;
                assert_eq!(
                    reset_button_size(&text, used).y,
                    audio::RESET_LINE_HEIGHT,
                    "{code}: {text:?} wraps"
                );
            }
        });
    }

    #[test]
    fn a_microphones_row_is_the_audio_panes_row_eight_points_shorter() {
        // The same functions lay both out: every column is where the Audio pane's is, the
        // buttons are centred in the shorter row, and the combo is the row less two points each
        // side, which the combo sets in its small face.
        let width = 387.0;
        let row = Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(width, microphone::PREFERENCE_ROW_HEIGHT),
        );
        let audio_row = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, device_row::HEIGHT));
        for (short, tall) in [
            (up_button_rect(row, 1, 3), up_button_rect(audio_row, 1, 3)),
            (
                down_button_rect(row, 1, 3),
                down_button_rect(audio_row, 1, 3),
            ),
            (remove_button_rect(row), remove_button_rect(audio_row)),
        ] {
            assert!((short.top() - 7.0).abs() < 1e-4, "{short:?}");
            assert!(row.contains_rect(short), "{short:?}");
            assert_eq!(short.x_range(), tall.x_range());
        }
        let combo = preset_combo_rect(row);
        assert_eq!(combo.x_range(), preset_combo_rect(audio_row).x_range());
        assert!((combo.size() - vec2(device_row::PRESET_WIDTH, 28.0)).length() < 1e-4);
        assert!((combo.top() - 2.0).abs() < 1e-4, "{combo:?}");
        assert_eq!(
            crate::widgets::combo::font_size(combo.height()),
            crate::widgets::combo::SMALL_FONT
        );
        let name = device_name_rect(row);
        assert_eq!(name.x_range(), device_name_rect(audio_row).x_range());
        assert!(name.left() >= down_button_rect(row, 1, 3).right());
        assert!(name.right() <= combo.left());
        assert!(combo.right() <= remove_button_rect(row).left());
        assert!(row.contains_rect(combo) && row.contains_rect(name));
    }

    /// The Microphone pane with three microphones ranked, the second one gone: the first has
    /// `Headset`, the voice preset of index 1, the second remembers `Streaming`, and the third
    /// nothing, or a preset since deleted.
    fn ranked_microphones() -> SettingsState {
        let row = |id: &str, name: &str, preset, connected, present| DevicePriority {
            id: id.into(),
            name: name.into(),
            preset,
            connected,
            present,
        };
        SettingsState {
            microphones: vec![
                row("alsa_input.usb", "USB Microphone", Some(1), true, true),
                row("bluez_input.AC_12", "Headset", Some(2), false, false),
                row("alsa_input.pci", "Built-in", None, false, true),
            ],
            input_presets: vec!["Clean Voice".into(), "Headset".into(), "Streaming".into()],
            ..microphone_state()
        }
    }

    /// The row the Microphone pane draws at `index`, with no scrolling.
    fn microphone_list_row(index: usize) -> Rect {
        let pane = shown_pane();
        let list = input_preference_list_rect(pane, calibrate_button_rect(pane, vec2(220.0, 24.0)))
            .shrink(microphone::PREFERENCE_INSET);
        Rect::from_min_size(
            pos2(
                list.left(),
                list.top() + index as f32 * microphone::PREFERENCE_ROW_HEIGHT,
            ),
            vec2(list.width(), microphone::PREFERENCE_ROW_HEIGHT),
        )
    }

    #[test]
    fn the_arrows_of_the_microphones_list_move_that_microphone() {
        let state = ranked_microphones();
        let count = state.microphones.len();
        assert_eq!(
            click_settings(
                &state,
                down_button_rect(microphone_list_row(0), 0, count).center()
            ),
            [SettingsAction::MoveMicrophoneDown(0)]
        );
        assert_eq!(
            click_settings(
                &state,
                up_button_rect(microphone_list_row(1), 1, count).center()
            ),
            [SettingsAction::MoveMicrophoneUp(1)]
        );
        assert_eq!(
            click_settings(
                &state,
                down_button_rect(microphone_list_row(1), 1, count).center()
            ),
            [SettingsAction::MoveMicrophoneDown(1)]
        );
        assert_eq!(
            click_settings(
                &state,
                up_button_rect(microphone_list_row(2), 2, count).center()
            ),
            [SettingsAction::MoveMicrophoneUp(2)]
        );
        // The name is not a control.
        assert!(
            click_settings(&state, device_name_rect(microphone_list_row(0)).center()).is_empty()
        );
    }

    #[test]
    fn only_a_microphone_that_is_gone_can_be_forgotten() {
        let state = ranked_microphones();
        assert_eq!(
            click_settings(&state, remove_button_rect(microphone_list_row(1)).center()),
            [SettingsAction::RemoveMicrophone(1)]
        );
        assert!(
            click_settings(&state, remove_button_rect(microphone_list_row(0)).center()).is_empty()
        );
        assert!(
            click_settings(&state, remove_button_rect(microphone_list_row(2)).center()).is_empty()
        );
    }

    #[test]
    fn each_microphone_shows_its_own_voice_preset_or_the_placeholder() {
        let state = ranked_microphones();
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let mut window = Window::new(mode);
            window.frame(&state, Vec::new());
            let (_, shapes) = window.frame(&state, Vec::new());
            let texts = crate::views::testing::texts(&shapes);
            let placeholder = Palette::new(mode).color_alpha(
                FxColor::DefaultText,
                crate::widgets::combo::PLACEHOLDER_ALPHA,
            );
            for (row, wanted, dimmed) in [
                (0, "Headset", false),
                (1, "Streaming", false),
                (2, "Select preset", true),
            ] {
                let combo = preset_combo_rect(microphone_list_row(row));
                let shown: Vec<_> = texts
                    .iter()
                    .filter(|(_, rect, _)| combo.contains(rect.center()))
                    .collect();
                assert_eq!(shown.len(), 1, "row {row}: {shown:?}");
                let (text, rect, colour) = shown[0];
                assert_eq!(text, wanted, "row {row}");
                assert_eq!(*colour == placeholder, dimmed, "row {row}");
                assert!(
                    combo.contains_rect(*rect),
                    "row {row}: {rect:?} in {combo:?}"
                );
            }
        }
    }

    #[test]
    fn a_microphones_combo_offers_the_voice_presets_and_asks_for_the_one_picked_for_it() {
        let state = ranked_microphones();
        // The list the combo opens: the voice presets, and none of the speakers' `.fac` ones.
        let combo = preset_combo_rect(microphone_list_row(2));
        let mut window = Window::new(ThemeMode::Dark);
        let count = |shapes: &[egui::epaint::ClippedShape], wanted: &str| {
            crate::views::testing::texts(shapes)
                .into_iter()
                .filter(|(text, _, _)| text == wanted)
                .count()
        };
        let (_, closed) = window.frame(&state, Vec::new());
        window.click(&state, combo.center());
        let (_, open) = window.frame(&state, Vec::new());
        for voice in &state.input_presets {
            assert_eq!(
                count(&open, voice),
                count(&closed, voice) + 1,
                "{voice} is offered once"
            );
        }
        // `General` is also a tab's caption: only what the open list adds counts.
        for music in &state.presets {
            assert_eq!(
                count(&open, music),
                count(&closed, music),
                "{music} is offered"
            );
        }

        for (row, entry) in [(0, "Streaming"), (1, "Clean Voice"), (2, "Headset")] {
            let mut window = Window::new(ThemeMode::Light);
            assert_eq!(
                window.pick(&state, preset_combo_rect(microphone_list_row(row)), entry),
                [SettingsAction::SetDevicePreset {
                    direction: IN,
                    device: row,
                    preset: entry.to_owned(),
                }],
                "row {row}"
            );
        }
    }

    /// Everything the Microphone pane paints for `state`, with where each shape may be seen.
    fn microphone_shapes(state: &SettingsState, mode: ThemeMode) -> Vec<(egui::Shape, Rect)> {
        let ctx = test_context();
        let mut assets = AssetCache::new();
        let pane = shown_pane();
        let mut shapes = Vec::new();
        // Twice: the artwork is uploaded on the first.
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE)),
                ..Default::default()
            };
            let mut response = DialogResponse::default();
            let mut output = ctx.run_ui(input, |ui| {
                microphone_pane(
                    ui,
                    pane,
                    state,
                    Palette::new(mode),
                    &mut assets,
                    Id::unique("fx_settings_dialog"),
                    &mut response,
                );
            });
            assert!(response.is_empty(), "{:?}", response.actions);
            shapes = std::mem::take(&mut output.shapes)
                .into_iter()
                .map(|clipped| {
                    let bounds = clipped
                        .shape
                        .visual_bounding_rect()
                        .intersect(clipped.clip_rect);
                    (clipped.shape, bounds)
                })
                .filter(|(_, bounds)| bounds.is_positive())
                .collect();
            output.drop_without_applying_deltas();
        }
        shapes
    }

    #[test]
    fn four_microphones_and_their_combos_fit_the_list_and_nothing_in_the_pane_overlaps() {
        // Four microphones with long names, each with a preset, and a fifth that scrolls: what
        // the list paints stays in its box, and no two texts of the pane touch.
        let mut state = ranked_microphones();
        state.microphones.extend([
            DevicePriority {
                id: "alsa_input.usb-C920".into(),
                name: "HD Pro Webcam C920 Analogue Stereo".into(),
                preset: Some(0),
                connected: false,
                present: true,
            },
            DevicePriority {
                id: "alsa_input.dock".into(),
                name: "Dock Microphone".into(),
                preset: None,
                connected: false,
                present: false,
            },
        ]);
        state.settings.echo_cancel = true;
        state.echo_cancel_trouble = Some(EchoCancelTrouble::NotLoaded);
        state.settings.calibration = Some(crossfx_core::settings::CalibrationRecord::default());
        let pane = shown_pane();
        let button = calibrate_button_rect(pane, vec2(220.0, 24.0));
        let list = input_preference_list_rect(pane, button);
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let shapes = microphone_shapes(&state, mode);
            for (shape, bounds) in &shapes {
                assert!(
                    pane.expand(0.5).contains_rect(*bounds),
                    "{bounds:?} leaves the pane: {shape:?}"
                );
                if bounds.top() >= list.top() {
                    assert!(
                        list.expand(0.5).contains_rect(*bounds),
                        "{bounds:?} leaves the list {list:?}: {shape:?}"
                    );
                }
            }
            let texts: Vec<(String, Rect)> = shapes
                .iter()
                .filter_map(|(shape, bounds)| match shape {
                    egui::Shape::Text(text) => Some((text.galley.text().to_owned(), *bounds)),
                    _ => None,
                })
                .collect();
            // The four rows in sight, each with its name and its combo's text.
            for row in 0..microphone::PREFERENCE_ROWS {
                let rect = microphone_list_row(row);
                let inside = texts
                    .iter()
                    .filter(|(_, at)| rect.contains_rect(*at))
                    .count();
                assert_eq!(inside, 2, "row {row}: {texts:?}");
            }
            for (i, (a_text, a)) in texts.iter().enumerate() {
                for (b_text, b) in &texts[i + 1..] {
                    assert!(
                        !a.intersects(*b) || a.intersect(*b).area() <= 1e-3,
                        "{a_text:?} {a:?} overlaps {b_text:?} {b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn nothing_in_the_microphone_pane_overlaps_or_leaves_it_even_with_a_three_line_button() {
        let pane = pane_rect(content());
        // The smallest and the largest button `reset_button_size` can hand back, on Linux and on
        // Windows with its «Источник эха» row on the compact grid.
        for (button, platform) in [vec2(220.0, 24.0), vec2(315.0, 72.0)]
            .into_iter()
            .flat_map(|button| [(button, Platform::LINUX), (button, Platform::WINDOWS)])
        {
            let rects = microphone_rects(pane, button, platform);
            for (name, rect) in &rects {
                assert!(pane.contains_rect(*rect), "{name} {rect:?} leaves the pane");
                assert!(
                    rect.left() >= pane.left() + X_MARGIN - 1e-4
                        && rect.right() <= pane.right() - X_MARGIN + 1e-4,
                    "{name} {rect:?} is outside the margins"
                );
                assert!(
                    rect.top() >= pane_title_rect(pane).bottom(),
                    "{name} runs under the title"
                );
            }
            for (i, (a_name, a)) in rects.iter().enumerate() {
                for (b_name, b) in &rects[i + 1..] {
                    // The status line sits inside the checkbox's own column, under it.
                    assert!(
                        a.intersect(*b).area() <= 1e-3 || !a.intersects(*b),
                        "{a_name} {a:?} overlaps {b_name} {b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_english_captions_and_values_fit_the_microphone_pane_unelided() {
        // Measured with the real faces. A translation may be elided; the source language must not.
        let ctx = test_context();
        let pane = pane_rect(content());
        frame(&ctx, |ui| {
            let width = |text: &str, font| {
                ui.painter()
                    .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
                    .size()
                    .x
            };
            for index in 0..microphone::STEPPER_ROWS {
                let caption = [NOISE_SUPPRESSION, DENOISER_CHANNELS, DE_ESSER, DE_REVERB][index];
                let room = microphone_label_rect(pane, index).width();
                let used = width(caption, normal_font());
                assert!(used <= room, "{caption:?} is {used} in {room}");
            }
            let values = NoiseSuppressionOverride::ALL
                .map(NoiseSuppressionOverride::label)
                .into_iter()
                .chain(DenoiseChannelsOverride::ALL.map(DenoiseChannelsOverride::label))
                .chain(DeEsserMode::ALL.map(DeEsserMode::label))
                .chain(DereverbLevel::ALL.map(DereverbLevel::label));
            let room = stepper_label_rect(microphone_stepper_rect(pane, 0)).width();
            for value in values {
                let used = width(value, normal_font());
                assert!(
                    used <= room,
                    "{value:?} is {used} between arrows {room} apart"
                );
            }
            let record = "Floor −48 dB · Speech −19 dB · 2026-09-23";
            let used = width(record, small_font());
            let room =
                calibration_record_rect(pane, calibrate_button_rect(pane, vec2(220.0, 24.0)))
                    .width();
            assert!(used <= room, "the record line is {used} in {room}");
        });
    }

    #[test]
    fn every_arrow_on_a_microphone_row_steps_one_value_and_wraps() {
        let mut settings = Settings::default();
        let rows = microphone_rows(&settings);
        assert_eq!(
            rows.clone().map(|(_, value, _)| value),
            ["Preset", "Preset", "Classic", "Off"].map(str::to_owned)
        );
        assert_eq!(
            rows.map(|(_, _, actions)| actions),
            [
                [
                    SettingsAction::SetNoiseSuppression(NoiseSuppressionOverride::Strong),
                    SettingsAction::SetNoiseSuppression(NoiseSuppressionOverride::Off),
                ],
                [
                    SettingsAction::SetDenoiseChannels(DenoiseChannelsOverride::Independent),
                    SettingsAction::SetDenoiseChannels(DenoiseChannelsOverride::Mono),
                ],
                [
                    SettingsAction::SetDeEsserMode(DeEsserMode::Adaptive),
                    SettingsAction::SetDeEsserMode(DeEsserMode::Adaptive),
                ],
                [
                    SettingsAction::SetDereverb(DereverbLevel::Strong),
                    SettingsAction::SetDereverb(DereverbLevel::Light),
                ],
            ]
        );

        // From the far end, forward wraps back to the start.
        settings.noise_suppression = NoiseSuppressionOverride::Strong;
        settings.denoise_channels = DenoiseChannelsOverride::Linked;
        settings.dereverb = DereverbLevel::Medium;
        let rows = microphone_rows(&settings);
        assert_eq!(
            rows[0].2[1],
            SettingsAction::SetNoiseSuppression(NoiseSuppressionOverride::Preset)
        );
        assert_eq!(
            rows[1].2,
            [
                SettingsAction::SetDenoiseChannels(DenoiseChannelsOverride::Mono),
                SettingsAction::SetDenoiseChannels(DenoiseChannelsOverride::Independent),
            ]
        );
        assert_eq!(rows[3].1, "Medium");
        // `Light` reads Mild, as it does everywhere else.
        settings.noise_suppression = NoiseSuppressionOverride::Light;
        assert_eq!(microphone_rows(&settings)[0].1, "Mild");
    }

    #[test]
    fn cycle_wraps_both_ways_and_starts_from_the_top_for_a_stranger() {
        let all = [1, 2, 3];
        assert_eq!(cycle(&all, 1, -1), 3);
        assert_eq!(cycle(&all, 3, 1), 1);
        assert_eq!(cycle(&all, 2, 1), 3);
        assert_eq!(cycle(&all, 2, 4), 3);
        assert_eq!(cycle(&all, 9, 1), 2);
    }

    #[test]
    fn the_echo_line_speaks_only_when_asked_for_and_not_running() {
        let mut state = microphone_state();
        state.input_processing = true;
        assert_eq!(state.echo_cancel_status(), None, "not asked for");
        state.settings.echo_cancel = true;
        state.echo_cancel_running = true;
        assert_eq!(state.echo_cancel_status(), None, "running");
        state.echo_cancel_running = false;
        assert_eq!(
            state.echo_cancel_status().as_deref(),
            Some("unavailable"),
            "the microphone delivers and the canceller is not there"
        );
        state.echo_cancel_trouble = Some(EchoCancelTrouble::NotLoaded);
        assert_eq!(
            state.echo_cancel_status().as_deref(),
            Some("unavailable · the echo canceller could not be loaded")
        );
        state.echo_cancel_trouble = Some(EchoCancelTrouble::Other);
        assert_eq!(
            state.echo_cancel_status().as_deref(),
            Some("unavailable"),
            "a reason this version cannot name is not printed"
        );
    }

    #[test]
    fn echo_cancellation_ticked_before_it_is_needed_is_not_called_unavailable() {
        // Microphone lane off, or on and not delivering yet: the canceller is only loaded once
        // the lane has its pair, and not having it then is nothing wrong.
        let mut state = microphone_state();
        state.settings.echo_cancel = true;
        state.input_processing = false;
        assert_eq!(state.echo_cancel_status(), None);
        // A reason the engine gave still counts without a microphone.
        state.echo_cancel_trouble = Some(EchoCancelTrouble::WaitingForSpeakers);
        assert_eq!(
            state.echo_cancel_status().as_deref(),
            Some("unavailable · waiting for the speakers")
        );
    }

    #[test]
    fn the_last_calibration_reads_floor_speech_and_date_or_says_there_is_none() {
        let mut state = microphone_state();
        assert_eq!(state.calibration_text(), "Not calibrated yet");
        state.settings.calibration = Some(crossfx_core::settings::CalibrationRecord {
            noise_floor_db: -48.3,
            speech_rms_db: -18.6,
            speech_peak_db: -4.0,
            clipped_ratio: 0.0,
            unix_time: 1_790_121_600,
            preset: "Calibrated — fifine".to_owned(),
            device: "alsa_input.usb-fifine".to_owned(),
            capture_raw: None,
            device_level_db: None,
            extra: Default::default(),
        });
        assert_eq!(
            state.calibration_text(),
            "Floor −48 dB · Speech −19 dB · 2026-09-23"
        );
    }

    /// Click `at` in a Settings window drawing `state`, and collect what the three frames emitted.
    fn click_settings(state: &SettingsState, at: egui::Pos2) -> Vec<SettingsAction> {
        let ctx = test_context();
        let mut assets = AssetCache::new();
        let mut icons = NavIcons::new();
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let mut actions = Vec::new();
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerMoved(at), button(true)],
            vec![button(false)],
        ] {
            let input = egui::RawInput {
                screen_rect: Some(outer),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                actions.extend(
                    SettingsDialog::new(state)
                        .show(
                            ui,
                            outer,
                            Palette::new(ThemeMode::Dark),
                            &mut assets,
                            &mut icons,
                        )
                        .actions,
                );
            })
            .drop_without_applying_deltas();
        }
        actions
    }

    /// The pane as `SettingsDialog::show` lays it out in a window at the origin.
    fn shown_pane() -> Rect {
        pane_rect(shown_content())
    }

    /// The content rectangle of the window [`Window`] draws.
    fn shown_content() -> Rect {
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        super::super::content_rect(outer)
    }

    #[test]
    fn the_microphone_tab_button_selects_the_microphone_pane() {
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let content = super::super::content_rect(outer);
        let actions = click_settings(&populated(), nav_button_rect(content, 3).center());
        assert_eq!(
            actions,
            [SettingsAction::SelectTab(SettingsTab::Microphone)]
        );
    }

    #[test]
    fn the_arrows_of_a_microphone_row_emit_that_rows_setting() {
        let state = microphone_state();
        let pane = shown_pane();
        for index in 0..microphone::STEPPER_ROWS {
            let stepper = microphone_stepper_rect(pane, index);
            let [back, forward] = microphone_rows(&state.settings)[index].2.clone();
            let left = pos2(stepper.left() + 17.0, stepper.center().y);
            let right = pos2(stepper.right() - 17.0, stepper.center().y);
            assert_eq!(click_settings(&state, left), [back], "‹ on row {index}");
            assert_eq!(click_settings(&state, right), [forward], "› on row {index}");
            // The value between the arrows is not a control.
            assert!(click_settings(&state, stepper.center()).is_empty());
        }
    }

    #[test]
    fn the_echo_checkbox_asks_for_the_opposite_of_what_it_shows() {
        let mut state = microphone_state();
        let at = echo_toggle_rect(shown_pane()).left_center() + vec2(9.0, 0.0);
        assert_eq!(
            click_settings(&state, at),
            [SettingsAction::SetEchoCancel(true)]
        );
        state.settings.echo_cancel = true;
        assert_eq!(
            click_settings(&state, at),
            [SettingsAction::SetEchoCancel(false)]
        );

        // Windows only: "Your PC's sound along with the microphone", with the blocked-isolation
        // reason on its own line while the setting is on and not mixing.
        let mut windows = state.clone();
        windows.platform = Platform::WINDOWS;
        let pane = shown_pane();
        let pc_at = pc_sound_toggle_rect_on(pane, Platform::WINDOWS).left_center() + vec2(9.0, 0.0);
        assert_eq!(
            click_settings(&windows, pc_at),
            [SettingsAction::SetPcSoundInMic(true)]
        );
        windows.settings.pc_sound_in_mic = true;
        assert_eq!(
            click_settings(&windows, pc_at),
            [SettingsAction::SetPcSoundInMic(false)]
        );
        let (_, linux_shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
        assert!(
            !painted(&linux_shapes)
                .iter()
                .any(|text| text == PC_SOUND_MIC),
            "Linux has no such checkbox"
        );
        windows.settings.pc_sound_in_mic = true;
        windows.pc_sound_running = false;
        windows.pc_sound_trouble = Some(PcSoundTrouble::OldWindows);
        assert_eq!(
            windows.pc_sound_status().as_deref(),
            Some("Not added: this Windows cannot exclude recording programs")
        );
        windows.pc_sound_trouble = None;
        assert_eq!(
            windows.pc_sound_status(),
            None,
            "microphone off or starting"
        );
        windows.pc_sound_trouble = Some(PcSoundTrouble::Unknown);
        windows.pc_sound_running = true;
        assert_eq!(windows.pc_sound_status(), None, "running");
    }

    #[test]
    fn calibrate_opens_the_wizard_only_with_a_microphone_selected() {
        let mut state = microphone_state();
        // The button's top-left corner is where it starts whatever its measured width.
        let at = calibrate_button_rect(shown_pane(), vec2(220.0, 24.0)).min + vec2(20.0, 12.0);
        assert_eq!(
            click_settings(&state, at),
            [SettingsAction::OpenCalibration]
        );
        state.has_microphone = false;
        assert!(
            click_settings(&state, at).is_empty(),
            "a disabled button clicked"
        );
    }

    #[test]
    fn without_a_cable_the_microphone_pane_is_out_of_use_and_offers_one() {
        use crate::views::testing::texts;
        let mut state = microphone_state();
        state.platform = Platform::WINDOWS;
        state.microphones = vec![
            DevicePriority {
                id: "a".to_owned(),
                name: "Webcam".to_owned(),
                preset: None,
                connected: true,
                present: true,
            };
            2
        ];
        state.microphones[1].id = "b".to_owned();
        state.settings.hide_help_tooltips = true;
        for (platform, missing) in [
            (Platform::WINDOWS, true),
            (Platform::WINDOWS, false),
            (Platform::LINUX, true),
        ] {
            state.platform = platform;
            state.cable_missing = missing;
            let grey = missing && platform == Platform::WINDOWS;
            let mut window = Window::new(ThemeMode::Dark);
            window.frame(&state, Vec::new());
            let drawn = texts(&window.frame(&state, Vec::new()).1);
            let at = |label: &str| drawn.iter().find(|(text, ..)| text == label).map(|t| t.1);
            assert_eq!(at(GET_VB_CABLE).is_some(), grey);
            if let Some(button) = at(GET_VB_CABLE) {
                assert_eq!(
                    window.click(&state, button.center()),
                    [SettingsAction::GetVbCable]
                );
            }
            let name = at("1. Webcam").expect("listed");
            // The name, the arrow before it and the preset list after it.
            let arrow = pos2(name.left() - 20.0, name.center().y);
            for spot in [name.center(), arrow] {
                let asked = window.click(&state, spot);
                assert_eq!(
                    asked == [SettingsAction::MicrophoneNeedsCable],
                    grey,
                    "{asked:?}"
                );
            }
            let calibrate = at(CALIBRATE_MICROPHONE).expect("there");
            let asked = window.click(&state, calibrate.center());
            assert_eq!(asked.is_empty(), grey, "{asked:?}");
        }
    }

    /// Effects that cannot be read stand under the same reason as the maker's own, and nobody can
    /// agree to them: no "Set up…" there, but the microphones the APO can be used on.
    #[test]
    fn a_microphone_with_unreadable_effects_names_others_and_offers_no_set_up() {
        use crate::views::testing::texts;
        use crossfx_core::apo::ApoMicrophoneSnapshot;
        use crossfx_core::audio_mode::{InputFacts, SelectedMicrophone, resolve_input};
        use crossfx_core::microphone_fit::{MicrophoneFit, MicrophoneObstacle};
        for (obstacle, sets_up) in [
            (MicrophoneObstacle::Unreadable, false),
            (MicrophoneObstacle::VendorEffects, true),
        ] {
            let facts = InputFacts {
                windows_11: true,
                installed: true,
                mic_apo: crossfx_core::apo::MicApo::Default,
                input_enabled: true,
                output_apo: true,
                selected: SelectedMicrophone::Ineligible {
                    reason: "vendor_effects",
                },
                ..InputFacts::default()
            };
            let chosen = crossfx_core::AudioInputMode::Apo;
            let mut state = microphone_state();
            state.platform = Platform::WINDOWS;
            state.has_microphone = true;
            state.settings.audio_mode = AudioMode::Apo;
            state.settings.audio_input_mode = chosen.clone();
            state.settings.input_enabled = true;
            state.capture_apo_supported = true;
            state.audio_input = Some(resolve_input(&chosen, &facts));
            state.modes = ModesPane {
                input: state.audio_input.clone(),
                microphone_id: Some("this".to_owned()),
                microphones: [("this", Some(obstacle.clone())), ("other", None)]
                    .map(|(id, obstacle)| MicrophoneFit {
                        endpoint: id.to_owned(),
                        name: format!("The {id} one"),
                        obstacle,
                    })
                    .to_vec(),
                ..ModesPane::default()
            };
            state.capture_microphone = Some(ApoMicrophoneSnapshot {
                path: "none".to_owned(),
                state: "vendor_effects".to_owned(),
                reason: Some("vendor_effects".to_owned()),
                ..ApoMicrophoneSnapshot::default()
            });
            assert_eq!(state.modes.input_needs_consent(), sets_up, "{obstacle:?}");
            assert_eq!(
                state.capture_setup_action(),
                sets_up.then_some(SettingsAction::OpenEffectSetup(Side::Microphone)),
                "{obstacle:?}"
            );
            let mut window = Window::new(ThemeMode::Dark);
            window.frame(&state, Vec::new());
            let drawn = texts(&window.frame(&state, Vec::new()).1);
            let shows = |part: &str| drawn.iter().any(|(text, ..)| text.contains(part));
            assert_eq!(shows("The other one"), !sets_up, "{drawn:?}");
            assert_eq!(shows(&tr(APO_SET_UP)), sets_up, "{drawn:?}");
        }
    }

    #[test]
    fn the_capture_setup_button_is_out_of_use_when_the_selectors_is() {
        use crate::views::testing::texts;
        use crossfx_core::apo::ApoMicrophoneSnapshot;
        use crossfx_core::audio_mode::{ApoFacts, ModeFacts, resolve};
        let facts = ModeFacts {
            apo: ApoFacts {
                shipped: true,
                windows_11: true,
                installed: true,
                eligible_endpoints: 1,
                registered: true,
                registration_present: true,
                default_on: true,
                ..ApoFacts::default()
            },
            ..ModeFacts::default()
        };
        for (snapshot, action, runs_beside_the_original) in [
            ("not_set_up", SettingsAction::InputApoSetUp, true),
            (
                "vendor_effects",
                SettingsAction::OpenEffectSetup(Side::Microphone),
                true,
            ),
            (
                "enhancements_off",
                SettingsAction::OpenEffectSetup(Side::Microphone),
                true,
            ),
            ("not_registered", SettingsAction::InputApoRepair, false),
            ("not_loaded", SettingsAction::InputApoRepair, false),
            ("restart_pending", SettingsAction::InputApoRepair, false),
        ] {
            for (busy, original) in [(false, false), (true, false), (false, true)] {
                let mut state = microphone_state();
                state.platform = Platform::WINDOWS;
                state.has_microphone = true;
                state.settings.audio_mode = AudioMode::Apo;
                state.settings.audio_input_mode = crossfx_core::AudioInputMode::Apo;
                state.settings.input_enabled = true;
                state.capture_apo_supported = true;
                state.modes = ModesPane {
                    resolution: Some(resolve(&AudioMode::Apo, &facts)),
                    apo_busy: busy,
                    original_running: original,
                    ..ModesPane::default()
                };
                state.capture_microphone = Some(ApoMicrophoneSnapshot {
                    path: "none".to_owned(),
                    state: snapshot.to_owned(),
                    ..ApoMicrophoneSnapshot::default()
                });
                let label = state.capture_setup_label().expect("a button");
                let mut window = Window::new(ThemeMode::Dark);
                window.frame(&state, Vec::new());
                let drawn = texts(&window.frame(&state, Vec::new()).1);
                let button = drawn
                    .iter()
                    .find(|(text, ..)| *text == label)
                    .expect("drawn")
                    .1;
                let asked = window.click(&state, button.center());
                // The options only open, whatever runs.
                let opens = matches!(action, SettingsAction::OpenEffectSetup(_));
                if (busy && !opens) || (original && !runs_beside_the_original) {
                    assert!(asked.is_empty(), "{snapshot} {busy} {original}: {asked:?}");
                } else {
                    assert_eq!(
                        asked,
                        std::slice::from_ref(&action),
                        "{snapshot} {busy} {original}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_effects_options_are_a_link_beside_the_path_and_lie_over_the_window() {
        use super::super::effect_setup::{EffectSetupAction, EffectSetupView};
        use crate::views::testing::texts;
        use crossfx_core::apo::ApoMicrophoneSnapshot;
        use crossfx_core::apo_offers::{Consent, PlanFailure, PlanReading};
        use crossfx_core::audio_mode::{ApoFacts, ModeFacts, resolve};
        let facts = ModeFacts {
            apo: ApoFacts {
                shipped: true,
                windows_11: true,
                installed: true,
                eligible_endpoints: 1,
                registered: true,
                registration_present: true,
                default_on: true,
                ..ApoFacts::default()
            },
            ..ModeFacts::default()
        };
        let mut state = microphone_state();
        state.platform = Platform::WINDOWS;
        state.has_microphone = true;
        state.settings.audio_mode = AudioMode::Apo;
        state.settings.audio_input_mode = crossfx_core::AudioInputMode::Apo;
        state.settings.input_enabled = true;
        state.capture_apo_supported = true;
        state.modes = ModesPane {
            resolution: Some(resolve(&AudioMode::Apo, &facts)),
            ..ModesPane::default()
        };
        state.capture_microphone = Some(ApoMicrophoneSnapshot {
            path: "apo".to_owned(),
            state: "engaged".to_owned(),
            ..ApoMicrophoneSnapshot::default()
        });
        let mut window = Window::new(ThemeMode::Dark);
        let find = |window: &mut Window, state: &SettingsState, label: &str| {
            window.frame(state, Vec::new());
            texts(&window.frame(state, Vec::new()).1)
                .into_iter()
                .find(|(text, ..)| text == label)
                .map(|(_, rect, ..)| rect)
        };
        let link = find(&mut window, &state, OPTIONS).expect("the link");
        assert_eq!(
            window.click(&state, link.center()),
            [SettingsAction::OpenEffectSetup(Side::Microphone)]
        );
        state.effect_setup = Some(EffectSetupView {
            side: Side::Microphone,
            name: "Microphone".to_owned(),
            reading: PlanReading::Failed(PlanFailure::Unreadable),
            ticked: Consent::default(),
            note: None,
        });
        let again = find(&mut window, &state, "Try again").expect("the button");
        assert_eq!(
            window.click(&state, again.center()),
            [SettingsAction::EffectSetup(EffectSetupAction::Reread)]
        );
    }

    #[test]
    fn the_path_lines_hover_says_where_the_live_meters_stand() {
        use crossfx_core::apo::{ApoMicrophoneSnapshot, CaptureMetersState};
        let mut state = microphone_state();
        let mut hover = |path: &str, meters, raw_supported| {
            state.capture_microphone = Some(ApoMicrophoneSnapshot {
                path: path.to_owned(),
                meters,
                raw_supported,
                ..ApoMicrophoneSnapshot::default()
            });
            state.capture_path_hover()
        };
        assert_eq!(hover("apo", CaptureMetersState::Live, Some(false)), None);
        let listening = hover("apo", CaptureMetersState::Listening, Some(true));
        let listening = listening.expect("two lines");
        assert_eq!(listening.lines().count(), 2, "{listening}");
        assert!(listening.starts_with(MIC_METERS_LISTENING_MAIN_WINDOW));
        assert!(
            !listening.contains("this page"),
            "it is not the Settings that keep the microphone open: {listening}"
        );
        let old = hover("apo", CaptureMetersState::OldEffect, None);
        assert_eq!(old.as_deref(), Some(MIC_METERS_OLD_EFFECT));
        let held = hover("apo", CaptureMetersState::HeldBefore, None);
        assert_eq!(held.as_deref(), Some(MIC_METERS_HELD_BEFORE));
        assert_eq!(hover("cable", CaptureMetersState::Listening, None), None);
    }

    #[test]
    fn the_raw_hint_is_not_said_where_the_effect_gets_raw_too() {
        use crossfx_core::apo::ApoMicrophoneSnapshot;
        let mut state = microphone_state();
        let mut hint = |raw_processed| {
            state.capture_microphone = Some(ApoMicrophoneSnapshot {
                path: "apo".to_owned(),
                raw_supported: Some(true),
                raw_processed,
                ..ApoMicrophoneSnapshot::default()
            });
            (state.capture_raw_hint(), state.capture_path_hover())
        };
        let said = hint(false).0.expect("the hint");
        assert!(said.contains("unprocessed"), "{said}");
        assert_eq!(hint(true), (None, None));
    }

    #[test]
    fn capture_pane_with_ineligible_microphone_offers_vb_cable_and_keeps_list_pickable() {
        use crate::views::testing::texts;
        use crossfx_core::apo::ApoMicrophoneSnapshot;
        use crossfx_core::audio_mode::{ApoFacts, ModeFacts, resolve};
        let facts = ModeFacts {
            apo: ApoFacts {
                shipped: true,
                windows_11: true,
                installed: true,
                eligible_endpoints: 1,
                registered: true,
                registration_present: true,
                default_on: true,
                ..ApoFacts::default()
            },
            ..ModeFacts::default()
        };
        let mut state = microphone_state();
        state.platform = Platform::WINDOWS;
        state.cable_missing = true;
        state.has_microphone = true;
        state.settings.hide_help_tooltips = true;
        state.settings.audio_mode = AudioMode::Apo;
        state.settings.audio_input_mode = crossfx_core::AudioInputMode::Apo;
        state.settings.input_enabled = true;
        state.modes = ModesPane {
            resolution: Some(resolve(&AudioMode::Apo, &facts)),
            ..ModesPane::default()
        };
        state.microphones = vec![DevicePriority {
            id: "a".to_owned(),
            name: "Webcam".to_owned(),
            preset: None,
            connected: true,
            present: true,
        }];
        state.capture_microphone = Some(ApoMicrophoneSnapshot {
            path: "none".to_owned(),
            state: "vendor_effects".to_owned(),
            reason: Some("vendor_effects".to_owned()),
            ..ApoMicrophoneSnapshot::default()
        });
        state.capture_apo_supported = false;
        assert!(state.capture_can_pick_microphone());
        assert!(!state.capture_apo_supported);
        let mut window = Window::new(ThemeMode::Dark);
        window.frame(&state, Vec::new());
        let drawn = texts(&window.frame(&state, Vec::new()).1);
        let at = |label: &str| drawn.iter().find(|(text, ..)| text == label).map(|t| t.1);
        // The selected microphone is ineligible (no APO promise) so VB-CABLE is still offered.
        let button = at(GET_VB_CABLE).expect("VB-CABLE offer for an ineligible microphone");
        assert_eq!(
            window.click(&state, button.center()),
            [SettingsAction::GetVbCable]
        );
        // The list stays pickable because the capture APO path can still take a microphone.
        let row = at("1. Webcam").expect("listed");
        let asked = window.click(&state, row.center());
        assert!(
            !asked.contains(&SettingsAction::MicrophoneNeedsCable),
            "the pickable list must not send the no-cable action: {asked:?}"
        );
        // An eligible selected microphone hides the VB-CABLE offer and keeps the list pickable.
        state.capture_microphone = Some(ApoMicrophoneSnapshot {
            path: "apo".to_owned(),
            state: "engaged".to_owned(),
            ..ApoMicrophoneSnapshot::default()
        });
        state.capture_apo_supported = true;
        assert!(state.capture_can_pick_microphone());
        let mut window = Window::new(ThemeMode::Dark);
        window.frame(&state, Vec::new());
        let drawn = texts(&window.frame(&state, Vec::new()).1);
        let at = |label: &str| drawn.iter().find(|(text, ..)| text == label).map(|t| t.1);
        assert!(at(GET_VB_CABLE).is_none(), "supported APO hides VB-CABLE");
        let row = at("1. Webcam").expect("listed");
        let asked = window.click(&state, row.center());
        assert!(
            !asked.contains(&SettingsAction::MicrophoneNeedsCable),
            "the list remains pickable: {asked:?}"
        );
    }

    #[test]
    fn the_microphone_pane_draws_every_state_without_asking_for_anything() {
        let ctx = test_context();
        let mut assets = AssetCache::new();
        let mut icons = NavIcons::new();
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let mut calibrated = microphone_state();
        calibrated.settings.echo_cancel = true;
        calibrated.echo_cancel_trouble = Some(EchoCancelTrouble::NotLoaded);
        calibrated.settings.calibration =
            Some(crossfx_core::settings::CalibrationRecord::default());
        calibrated.settings.noise_suppression = NoiseSuppressionOverride::Strong;
        calibrated.settings.denoise_channels = DenoiseChannelsOverride::Linked;
        let no_microphone = SettingsState {
            has_microphone: false,
            ..microphone_state()
        };
        for state in [
            microphone_state(),
            calibrated,
            no_microphone,
            ranked_microphones(),
        ] {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                frame(&ctx, |ui| {
                    let response = SettingsDialog::new(&state).show(
                        ui,
                        outer,
                        Palette::new(mode),
                        &mut assets,
                        &mut icons,
                    );
                    assert!(response.is_empty(), "{:?}", response.actions);
                });
            }
        }
    }

    // ---- fitting every language -----------------------------------------------------------------

    #[test]
    fn every_language_fits_the_microphone_captions_and_values_between_their_edges() {
        // A translation that is elided in its own row is one the pane cannot show; the captions
        // were chosen, and some translations shortened, until none is.
        let ctx = test_context();
        let pane = pane_rect(content());
        let caption_room = microphone_label_rect(pane, 0).width();
        let value_room = stepper_label_rect(microphone_stepper_rect(pane, 0)).width();
        let echo_room = echo_toggle_rect(pane).width() - TICK_BOX_SIDE - TICK_BOX_GAP;
        let values: Vec<&str> = NoiseSuppressionOverride::ALL
            .map(NoiseSuppressionOverride::label)
            .into_iter()
            .chain(DenoiseChannelsOverride::ALL.map(DenoiseChannelsOverride::label))
            .chain(DeEsserMode::ALL.map(DeEsserMode::label))
            .chain(DereverbLevel::ALL.map(DereverbLevel::label))
            .collect();
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            let mut check_in = |key: &str, room: f32, font: egui::FontId| {
                for (code, text) in every_translation(key) {
                    let used = ui
                        .painter()
                        .layout_no_wrap(text.clone(), font.clone(), Color32::PLACEHOLDER)
                        .size()
                        .x;
                    if used > room {
                        problems.push(format!("{code}: {text:?} is {used:.0} in {room:.0}"));
                    }
                }
            };
            for line in [NOT_CALIBRATED, CALIBRATE_AGAIN] {
                check_in(line, pane.width() - X_MARGIN * 2.0, small_font());
            }
            let mut check = |key: &str, room: f32| check_in(key, room, normal_font());
            for caption in [NOISE_SUPPRESSION, DENOISER_CHANNELS, DE_ESSER, DE_REVERB] {
                check(caption, caption_room);
            }
            for value in &values {
                check(value, value_room);
            }
            check(ECHO_CANCELLATION, echo_room);
            check(
                CALIBRATE_MICROPHONE,
                audio::RESET_MAX_WIDTH - audio::RESET_LINE_HEIGHT,
            );
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// Every translation of every tab's caption, with the font [`nav_caption_font`] sets it in and
    /// the width it comes to.
    /// Every tab's caption in every language, as [`nav_caption`] sets it in `room`, with the
    /// width of its widest line.
    fn fitted_captions(ui: &Ui, room: f32) -> Vec<(SettingsTab, String, NavCaption, f32)> {
        let mut all = Vec::new();
        for tab in SettingsTab::ALL {
            for (code, text) in every_translation(tab.nav_label()) {
                let caption = nav_caption(ui.ctx(), &text, room);
                let widest = caption
                    .lines
                    .iter()
                    .map(|line| {
                        ui.painter()
                            .layout_no_wrap(
                                line.clone(),
                                crate::theme::semibold(caption.size),
                                Color32::PLACEHOLDER,
                            )
                            .size()
                            .x
                    })
                    .fold(0.0, f32::max);
                all.push((tab, format!("{code}: {text}"), caption, widest));
            }
        }
        all
    }

    #[test]
    fn a_tabs_caption_box_ends_six_points_short_of_the_rule() {
        // 0.4.0 audit #29: the original's box ran 28 points past the rule.
        let content = content();
        for tab in SettingsTab::ALL {
            let label = nav_label_rect(nav_button_rect(content, tab.index()));
            assert!(
                (divider_x(content) - label.right() - NAV_LABEL_CLEARANCE).abs() < 1e-4,
                "{tab:?}: {label:?}"
            );
            assert!((label.width() - 81.0).abs() < 1e-4, "{label:?}");
            let button = nav_button_rect(content, tab.index());
            assert!((label.left() - (button.left() + 45.0)).abs() < 1e-4);
            assert_eq!(label.y_range(), button.y_range());
        }
    }

    #[test]
    fn every_languages_tab_captions_fit_whole_short_of_the_rule() {
        // Set smaller where they must, or in two lines, but never elided: every caption of the
        // thirty languages fits at or above the smallest size, and two lines fit the button.
        let ctx = test_context();
        let content = content();
        let room = nav_label_rect(nav_button_rect(content, 0)).width();
        frame(&ctx, |ui| {
            let mut problems = Vec::new();
            for (tab, text, caption, widest) in fitted_captions(ui, room) {
                let height = caption.layout(ui.ctx(), Color32::WHITE).size().y;
                if widest > room || caption.size < MIN_NAV_FONT || height > BUTTON_SIZE.y {
                    problems.push(format!(
                        "{tab:?} {text}: {:?} {widest:.1} × {height:.1} at {}",
                        caption.lines, caption.size
                    ));
                }
                if caption.lines.iter().any(|line| line.contains('{')) {
                    problems.push(format!("{tab:?} {text}: the break mark shows"));
                }
            }
            assert!(problems.is_empty(), "{}", problems.join("\n"));
        });
    }

    #[test]
    fn the_windows_caption_box_is_the_originals_and_runs_past_the_rule() {
        // `FxSettingsDialog.cpp:73-75`: from `height + 5` in, `width - height + 5` wide.
        let content = content();
        for tab in SettingsTab::ALL {
            let button = nav_button_rect(content, tab.index());
            let label = windows_nav_label_rect(button);
            assert!((label.left() - (button.left() + 45.0)).abs() < 1e-4);
            assert!((label.width() - 115.0).abs() < 1e-4, "{label:?}");
            assert!(label.right() > divider_x(content));
            assert_eq!(label.y_range(), button.y_range());
        }
        assert!(SettingsTab::Audio.windows_has() && SettingsTab::Help.windows_has());
        assert!(!SettingsTab::Microphone.windows_has());
        assert!(!SettingsTab::Experimental.windows_has());
    }

    #[test]
    fn at_interface_the_three_windows_tabs_caption_in_the_normal_font_clipped_by_their_button() {
        // 0.4.0 audit #29 set back at «Like the original FxSound LLC» = Interface; CrossFX's own
        // tabs keep the fitted caption.
        let caption = |level: WindowsParity, wanted: &str| {
            let mut window = Window::new(ThemeMode::Dark);
            let mut state = experimental_state(level);
            state.tab = SettingsTab::Audio;
            window.frame(&state, Vec::new());
            let (_, shapes) = window.frame(&state, Vec::new());
            shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == wanted => Some((
                        clipped.clip_rect,
                        text.galley.job.sections[0].format.font_id.size,
                        clipped.shape.visual_bounding_rect(),
                    )),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no {wanted:?} at {level:?}"))
        };
        for level in [WindowsParity::Interface, WindowsParity::Sound] {
            for tab in [SettingsTab::Audio, SettingsTab::General, SettingsTab::Help] {
                let (clip, size, _) = caption(level, tab.nav_label());
                let button = nav_button_rect(shown_content(), tab.index());
                assert_eq!(clip, button, "{tab:?}");
                assert_eq!(size, super::super::NORMAL_FONT, "{tab:?}");
            }
            let (clip, size, bounds) = caption(level, "Microphone");
            assert!(size < super::super::NORMAL_FONT, "fitted: {size}");
            assert!(
                bounds.right() <= divider_x(shown_content()),
                "{bounds:?} {clip:?}"
            );
        }
        // Off: every caption stops short of the rule.
        let (clip, _, bounds) = caption(WindowsParity::Off, "Audio");
        assert_ne!(clip, nav_button_rect(shown_content(), 0));
        assert!(bounds.right() <= divider_x(shown_content()));
    }

    #[test]
    fn a_caption_that_fits_keeps_the_normal_font_and_only_a_long_one_is_set_smaller() {
        // In English the original's three captions keep getNormalFont(); CrossFX's Microphone,
        // Applications, Appearance and Experimental, about 93, 98, 92 and 90 points in it, come
        // down to fit 81.
        let ctx = test_context();
        let content = content();
        let room = nav_label_rect(nav_button_rect(content, 0)).width();
        frame(&ctx, |ui| {
            for (tab, text, caption, widest) in fitted_captions(ui, room) {
                if !text.starts_with("en: ") {
                    continue;
                }
                assert_eq!(caption.lines.len(), 1, "{text}");
                let long = matches!(
                    tab,
                    SettingsTab::Microphone
                        | SettingsTab::Applications
                        | SettingsTab::Appearance
                        | SettingsTab::Experimental
                );
                assert_eq!(
                    caption.size < super::super::NORMAL_FONT,
                    long,
                    "{text} at {}",
                    caption.size
                );
                if long {
                    // As large as fits, to the half point.
                    assert!(widest > room - 5.0, "{text}: {widest} in {room}");
                }
            }
        });
    }

    #[test]
    fn a_long_word_breaks_where_the_translation_marks_it_and_shows_a_hyphen_there() {
        // «Экспериментальное» is 117.6 points even at the smallest size, in 81.
        let ctx = test_context();
        frame(&ctx, |ui| {
            let caption = nav_caption(ui.ctx(), "Эксперимен{-}тальное", 81.0);
            assert_eq!(caption.lines, ["Эксперимен-", "тальное"]);
            assert!(caption.size >= MIN_NAV_FONT);
            // A caption that fits one line keeps it, and the mark does not show.
            let short = nav_caption(ui.ctx(), "Ау{-}дио", 81.0);
            assert_eq!(short.lines, ["Аудио"]);
            assert_eq!(short.size, super::super::NORMAL_FONT);
        });
    }

    #[test]
    fn a_caption_of_two_words_breaks_at_the_space_that_sets_it_largest() {
        let ctx = test_context();
        frame(&ctx, |ui| {
            // About 115 points at the smallest size, and each word well inside 81 at a larger one.
            let caption = nav_caption(ui.ctx(), "Postavke aplikacija", 81.0);
            assert_eq!(caption.lines, ["Postavke", "aplikacija"]);
            assert!(caption.size > MIN_NAV_FONT, "{caption:?}");
        });
    }

    #[test]
    fn two_lines_of_the_nav_caption_role_fit_the_button_whatever_face_draws_them() {
        // The role's pitch is explicit: an Arabic face first in the chain would otherwise make
        // each line 2.112 em tall, and two lines of 12 points 50.7.
        let ctx = test_context();
        frame(&ctx, |ui| {
            for text in [["Eksperimen-", "talno"], ["تجريبية", "الإعدادات"]] {
                let mut size = MIN_NAV_FONT;
                while size <= super::super::NORMAL_FONT {
                    let caption = NavCaption {
                        lines: text.iter().map(|line| (*line).to_owned()).collect(),
                        size,
                    };
                    let height = caption.layout(ui.ctx(), Color32::WHITE).size().y;
                    assert!(height <= BUTTON_SIZE.y, "{text:?} at {size}: {height}");
                    size += 0.5;
                }
            }
        });
    }

    #[test]
    fn a_caption_too_long_even_at_the_smallest_size_is_elided_there() {
        let ctx = test_context();
        frame(&ctx, |ui| {
            let text = "Einstellungen für Anwendungen und Geräte";
            let font = nav_caption_font(ui.ctx(), text, 81.0);
            assert_eq!(font.size, MIN_NAV_FONT);
            let painter = ui.painter();
            let label = Rect::from_min_size(pos2(0.0, 0.0), vec2(81.0, 40.0));
            let placed = draw_truncated(
                painter,
                text,
                font,
                Color32::WHITE,
                label,
                Align2::LEFT_CENTER,
            );
            assert!(placed.width() <= 81.0 + 0.01, "{placed:?}");
        });
    }

    #[test]
    fn the_rule_is_one_whole_line_down_the_content_in_the_divider_colour() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let palette = Palette::new(mode);
            let mut window = Window::new(mode);
            let (_, shapes) = window.frame(&linux(), Vec::new());
            let content = content();
            let rule = divider_x(content);
            let lines: Vec<(egui::Pos2, egui::Pos2)> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::LineSegment { points, stroke }
                        if (points[0].x - rule).abs() < 1e-3
                            && (points[1].x - rule).abs() < 1e-3
                            && stroke.color == palette.divider() =>
                    {
                        Some((points[0], points[1]))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(lines.len(), 1, "{mode:?}: {lines:?}");
            let (top, bottom) = lines[0];
            assert!((top.y - content.top()).abs() < 1e-3, "{top:?}");
            assert!((bottom.y - content.bottom()).abs() < 1e-3, "{bottom:?}");
        }
    }

    // ---- the applications pane ----------------------------------------------------------------

    fn key(binary: &str, name: &str) -> AppKey {
        AppKey {
            binary: binary.to_owned(),
            name: name.to_owned(),
            flatpak: String::new(),
        }
    }

    fn lane(direction: DeviceDirection, preset: Option<&str>) -> AppLane {
        AppLane {
            direction,
            preset: preset.map(str::to_owned),
        }
    }

    const OUT: DeviceDirection = DeviceDirection::Output;
    const IN: DeviceDirection = DeviceDirection::Input;

    /// The feature's example and its neighbours, as the app lists them: the running ones first.
    ///
    /// - Battlefield 6 plays through Gaming.
    /// - Discord records through Headset and plays through CrossFX's preset.
    /// - Firefox plays through CrossFX's preset, and so has nothing for its ✕ to forget.
    /// - Brave is remembered, with Volume Boost.
    /// - Spotify is remembered from an earlier session, lanes unknown: both combos.
    /// - Chromium's rule names a preset that is not there any more.
    fn apps_state() -> SettingsState {
        SettingsState {
            tab: SettingsTab::Applications,
            presets: ["General", "Music", "Gaming", "Volume Boost"]
                .map(str::to_owned)
                .to_vec(),
            input_presets: ["Clean", "Headset"].map(str::to_owned).to_vec(),
            apps: vec![
                AppRow {
                    app: key("bf6.exe", "Battlefield 6"),
                    name: "Battlefield 6".into(),
                    running: true,
                    in_force: false,
                    hidden_input_rule: false,
                    lanes: vec![lane(OUT, Some("Gaming"))],
                },
                AppRow {
                    app: key("Discord", "Discord"),
                    name: "Discord".into(),
                    running: true,
                    in_force: false,
                    hidden_input_rule: false,
                    lanes: vec![lane(OUT, None), lane(IN, Some("Headset"))],
                },
                AppRow {
                    app: key("firefox", "Firefox"),
                    name: "Firefox".into(),
                    running: true,
                    in_force: false,
                    hidden_input_rule: false,
                    lanes: vec![lane(OUT, None)],
                },
                AppRow {
                    app: key("brave", "Brave"),
                    name: "Brave".into(),
                    running: false,
                    in_force: false,
                    hidden_input_rule: false,
                    lanes: vec![lane(OUT, Some("Volume Boost"))],
                },
                AppRow {
                    app: key("spotify", "Spotify"),
                    name: "Spotify".into(),
                    running: false,
                    in_force: false,
                    hidden_input_rule: false,
                    lanes: vec![lane(OUT, None), lane(IN, None)],
                },
                AppRow {
                    app: key("chromium", "Chromium"),
                    name: "Chromium".into(),
                    running: false,
                    in_force: false,
                    hidden_input_rule: false,
                    lanes: vec![lane(OUT, Some("Loudness"))],
                },
            ],
            ..populated()
        }
    }

    /// `state`'s applications and forty more, some with names far too long for their room.
    fn crowded_state() -> SettingsState {
        let mut state = apps_state();
        for index in 0..40 {
            let name = if index % 3 == 0 {
                format!("An application with a very long name indeed, number {index}")
            } else {
                format!("App {index}")
            };
            state.apps.push(AppRow {
                app: key(&format!("app{index}"), &name),
                name,
                running: index % 5 == 0,
                in_force: false,
                hidden_input_rule: false,
                lanes: match index % 3 {
                    0 => vec![lane(OUT, Some("Music"))],
                    1 => vec![lane(IN, Some("Clean"))],
                    _ => vec![lane(OUT, None), lane(IN, None)],
                },
            });
        }
        state
    }

    /// Where the pane shown in a window at the origin draws the row at `index`, unscrolled.
    fn app_row(state: &SettingsState, index: usize) -> Rect {
        let rows = app_rows_rect(app_list_rect(shown_pane()));
        let lines: usize = state.apps[..index].iter().map(AppRow::lines).sum();
        Rect::from_min_size(
            pos2(
                rows.left(),
                rows.top() + lines as f32 * applications::LINE_HEIGHT,
            ),
            vec2(
                rows.width(),
                state.apps[index].lines() as f32 * applications::LINE_HEIGHT,
            ),
        )
    }

    /// A Settings window kept across frames, so that a combo opened in one can be picked from in
    /// the next.
    struct Window {
        ctx: egui::Context,
        assets: AssetCache,
        icons: NavIcons,
        mode: ThemeMode,
        /// The frames a second.
        rate: f32,
    }

    impl Window {
        fn new(mode: ThemeMode) -> Self {
            let ctx = test_context();
            // Popups fade in over `animation_time`; at zero a painted menu is whole at once.
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            Self {
                ctx,
                assets: AssetCache::new(),
                icons: NavIcons::new(),
                mode,
                rate: 60.0,
            }
        }

        fn frame(
            &mut self,
            state: &SettingsState,
            events: Vec<egui::Event>,
        ) -> (Vec<SettingsAction>, Vec<egui::epaint::ClippedShape>) {
            let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
            let input = egui::RawInput {
                screen_rect: Some(outer),
                events,
                predicted_dt: 1.0 / self.rate,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let Self {
                ctx,
                assets,
                icons,
                mode,
                ..
            } = self;
            let mut output = ctx.run_ui(input, |ui| {
                actions = SettingsDialog::new(state)
                    .show(ui, outer, Palette::new(*mode), assets, icons)
                    .actions;
            });
            let shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();
            (actions, shapes)
        }

        /// A frame of the main window with the Settings pane closed: `events` reach no pane.
        fn closed_frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE)),
                events,
                ..Default::default()
            };
            self.ctx
                .run_ui(input, |_| {})
                .drop_without_applying_deltas();
        }

        fn click(&mut self, state: &SettingsState, at: egui::Pos2) -> Vec<SettingsAction> {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            let mut actions = Vec::new();
            for events in [
                vec![egui::Event::PointerMoved(at)],
                vec![egui::Event::PointerMoved(at), button(true)],
                vec![button(false)],
            ] {
                actions.extend(self.frame(state, events).0);
            }
            actions
        }

        /// Open the combo at `combo` and pick the entry reading `entry`.
        fn pick(&mut self, state: &SettingsState, combo: Rect, entry: &str) -> Vec<SettingsAction> {
            let mut actions = self.click(state, combo.center());
            let (_, shapes) = self.frame(state, Vec::new());
            // The last one painted: the list is in the foreground layer, which is painted after
            // every closed box that might read the same.
            let at = crate::views::testing::texts(&shapes)
                .into_iter()
                .rfind(|(text, rect, _)| text == entry && !combo.contains(rect.center()))
                .map(|(_, rect, _)| rect.center())
                .unwrap_or_else(|| panic!("no {entry:?} in the open list"));
            actions.extend(self.click(state, at));
            actions
        }
    }

    /// Everything the Applications pane paints for `state`, clipped to where it may be.
    fn applications_shapes(state: &SettingsState, mode: ThemeMode) -> Vec<(egui::Shape, Rect)> {
        let ctx = test_context();
        let mut assets = AssetCache::new();
        let pane = shown_pane();
        let mut shapes = Vec::new();
        // Twice: the artwork is uploaded on the first.
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE)),
                ..Default::default()
            };
            let mut response = DialogResponse::default();
            let mut output = ctx.run_ui(input, |ui| {
                applications_pane(
                    ui,
                    pane,
                    state,
                    Palette::new(mode),
                    &mut assets,
                    Id::unique("fx_settings_dialog"),
                    &mut response,
                );
            });
            assert!(response.is_empty(), "{:?}", response.actions);
            shapes = std::mem::take(&mut output.shapes)
                .into_iter()
                .map(|clipped| {
                    let bounds = clipped
                        .shape
                        .visual_bounding_rect()
                        .intersect(clipped.clip_rect);
                    (clipped.shape, bounds)
                })
                .filter(|(_, bounds)| bounds.is_positive())
                .collect();
            output.drop_without_applying_deltas();
        }
        shapes
    }

    #[test]
    fn the_applications_list_fills_the_pane_under_its_first_row() {
        let pane = pane_rect(content());
        let list = local(pane, app_list_rect(pane));
        // At the y every pane's first row starts, as wide as the Audio pane's list, and down to
        // the Microphone pane's bottom margin.
        assert!((list.min - pos2(20.0, 50.0)).length() < 1e-4, "{list:?}");
        assert!(
            (list.width() - output_list_rect(pane).width()).abs() < 1e-4,
            "{list:?}"
        );
        assert!((list.bottom() - (pane.height() - 10.0)).abs() < 1e-4);
        // The rows are inset inside it as the device list's are.
        let rows = app_rows_rect(app_list_rect(pane));
        assert!((rows.left() - app_list_rect(pane).left() - 5.0).abs() < 1e-4);
        assert!((rows.top() - app_list_rect(pane).top() - 10.0).abs() < 1e-4);
    }

    #[test]
    fn an_application_line_lays_out_like_a_device_row() {
        // A 387-point row, as in the Audio pane's list.
        let line = Rect::from_min_size(pos2(0.0, 0.0), vec2(387.0, applications::LINE_HEIGHT));
        let device = Rect::from_min_size(pos2(0.0, 0.0), vec2(387.0, device_row::HEIGHT));
        // The ✕ is the device row's, in the same column.
        let remove = remove_button_rect(line);
        assert!(
            (remove.left() - remove_button_rect(device).left()).abs() < 1e-4,
            "{remove:?}"
        );
        assert!((remove.center().y - line.center().y).abs() < 1e-4);
        // The combo is a margin left of it, a compact 30 points tall, centred in its line.
        let combo = app_combo_rect(line);
        assert!((combo.right() - (remove.left() - 5.0)).abs() < 1e-4);
        assert!(
            (combo.size() - vec2(155.0, 30.0)).length() < 1e-4,
            "{combo:?}"
        );
        assert!((combo.top() - 2.0).abs() < 1e-4, "{combo:?}");
        // The caption is right against it, the name from past the dot to the caption.
        let caption = app_caption_rect(line, 47.0);
        assert!((caption.right() - (combo.left() - 5.0)).abs() < 1e-4);
        assert!((caption.width() - 47.0).abs() < 1e-4);
        let dot = app_dot_rect(line);
        assert!((dot.left() - 7.0).abs() < 1e-4, "{dot:?}");
        assert!((dot.center().y - line.center().y).abs() < 1e-4);
        let name = app_name_rect(line, 47.0);
        assert!((name.left() - (dot.right() + 5.0)).abs() < 1e-4, "{name:?}");
        assert!((name.right() - (caption.left() - 5.0)).abs() < 1e-4);
    }

    #[test]
    fn nothing_in_an_application_line_overlaps_anything_else_whatever_the_caption() {
        let line = Rect::from_min_size(pos2(0.0, 0.0), vec2(387.0, applications::LINE_HEIGHT));
        for caption_width in [0.0, 33.0, 47.0, 60.0, applications::CAPTION_MAX_WIDTH] {
            let rects = [
                ("dot", app_dot_rect(line)),
                ("name", app_name_rect(line, caption_width)),
                ("caption", app_caption_rect(line, caption_width)),
                ("combo", app_combo_rect(line)),
                ("forget", remove_button_rect(line)),
            ];
            for (name, rect) in &rects {
                assert!(line.contains_rect(*rect), "{name} {rect:?} leaves its line");
            }
            for pair in rects.windows(2) {
                let ((a_name, a), (b_name, b)) = (pair[0], pair[1]);
                assert!(
                    a.right() <= b.left() + 1e-4,
                    "{a_name} {a:?} runs into {b_name} {b:?} with a {caption_width} caption"
                );
            }
        }
        // The widest caption still leaves the name more room than the caption.
        let name = app_name_rect(line, applications::CAPTION_MAX_WIDTH);
        assert!(name.width() > applications::CAPTION_MAX_WIDTH, "{name:?}");
    }

    #[test]
    fn a_row_is_a_line_per_combo_and_its_lines_stack_without_a_gap() {
        let state = apps_state();
        assert_eq!(
            state.apps.iter().map(AppRow::lines).collect::<Vec<_>>(),
            [1, 2, 1, 1, 2, 1]
        );
        let row = app_row(&state, 1);
        let first = app_line_rect(row, 0);
        let second = app_line_rect(row, 1);
        assert!((first.bottom() - second.top()).abs() < 1e-4);
        assert!((second.bottom() - row.bottom()).abs() < 1e-4);
        assert!(app_combo_rect(first).bottom() < app_combo_rect(second).top());
        // A row with no lane at all still takes one line.
        let bare = AppRow {
            lanes: Vec::new(),
            ..state.apps[0].clone()
        };
        assert_eq!(bare.lines(), 1);
    }

    #[test]
    fn only_a_row_with_something_to_forget_offers_its_cross() {
        let state = apps_state();
        let can: Vec<bool> = state.apps.iter().map(AppRow::can_forget).collect();
        // Firefox is running and follows CrossFX's preset: forgetting it would change nothing.
        assert_eq!(can, [true, true, false, true, true, true]);
        // A running application with only an unseen input rule (Windows keeps it, unused) has
        // something to forget though its shown lane follows CrossFX's preset.
        let mut hidden = state.apps[2].clone();
        assert!(!hidden.can_forget());
        hidden.hidden_input_rule = true;
        assert!(hidden.can_forget());
    }

    #[test]
    fn a_combo_shows_crossfx_preset_its_own_or_a_missing_one_dimmed() {
        let presets = ["General", "Gaming"].map(str::to_owned);
        assert_eq!(app_preset_index(&presets, None), Some(0));
        assert_eq!(app_preset_index(&presets, Some("General")), Some(1));
        assert_eq!(app_preset_index(&presets, Some("Gaming")), Some(2));
        assert_eq!(app_preset_index(&presets, Some("Loudness")), None);
        assert_eq!(
            app_preset_items(&presets),
            ["CrossFX's preset", "General", "Gaming"].map(str::to_owned)
        );
    }

    #[test]
    fn a_caption_is_given_what_it_measures_up_to_the_most_the_pane_allows() {
        assert!((app_caption_width(46.3) - 47.0).abs() < 1e-4);
        assert!((app_caption_width(0.0)).abs() < 1e-4);
        assert!((app_caption_width(400.0) - applications::CAPTION_MAX_WIDTH).abs() < 1e-4);
    }

    #[test]
    fn the_applications_tab_button_selects_its_pane() {
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let content = super::super::content_rect(outer);
        let actions = click_settings(&populated(), nav_button_rect(content, 4).center());
        assert_eq!(
            actions,
            [SettingsAction::SelectTab(SettingsTab::Applications)]
        );
    }

    #[test]
    fn picking_a_preset_gives_the_application_its_own_and_the_first_entry_takes_it_back() {
        let state = apps_state();
        let mut window = Window::new(ThemeMode::Dark);
        let battlefield = app_combo_rect(app_line_rect(app_row(&state, 0), 0));
        assert_eq!(
            window.pick(&state, battlefield, "Volume Boost"),
            [SettingsAction::SetAppPreset {
                app: key("bf6.exe", "Battlefield 6"),
                direction: OUT,
                preset: Some("Volume Boost".into()),
            }]
        );
        let mut window = Window::new(ThemeMode::Dark);
        assert_eq!(
            window.pick(&state, battlefield, "CrossFX's preset"),
            [SettingsAction::SetAppPreset {
                app: key("bf6.exe", "Battlefield 6"),
                direction: OUT,
                preset: None,
            }]
        );
    }

    #[test]
    fn each_combo_of_a_row_speaks_for_its_own_direction_and_lists_that_directions_presets() {
        let state = apps_state();
        let discord = app_row(&state, 1);
        let mut window = Window::new(ThemeMode::Light);
        assert_eq!(
            window.pick(&state, app_combo_rect(app_line_rect(discord, 1)), "Clean"),
            [SettingsAction::SetAppPreset {
                app: key("Discord", "Discord"),
                direction: IN,
                preset: Some("Clean".into()),
            }]
        );
        let mut window = Window::new(ThemeMode::Light);
        assert_eq!(
            window.pick(&state, app_combo_rect(app_line_rect(discord, 0)), "Gaming"),
            [SettingsAction::SetAppPreset {
                app: key("Discord", "Discord"),
                direction: OUT,
                preset: Some("Gaming".into()),
            }]
        );
    }

    #[test]
    fn picking_what_a_combo_already_shows_asks_for_nothing() {
        let state = apps_state();
        let mut window = Window::new(ThemeMode::Dark);
        let battlefield = app_combo_rect(app_line_rect(app_row(&state, 0), 0));
        assert!(window.pick(&state, battlefield, "Gaming").is_empty());
        let mut window = Window::new(ThemeMode::Dark);
        let firefox = app_combo_rect(app_line_rect(app_row(&state, 2), 0));
        assert!(window.pick(&state, firefox, "CrossFX's preset").is_empty());
    }

    #[test]
    fn a_rule_naming_a_missing_preset_shows_it_dimmed_and_can_be_taken_back() {
        let state = apps_state();
        let chromium = app_combo_rect(app_line_rect(app_row(&state, 5), 0));
        let mut window = Window::new(ThemeMode::Dark);
        window.frame(&state, Vec::new());
        let (_, shapes) = window.frame(&state, Vec::new());
        let shown: Vec<(String, Color32)> = crate::views::testing::texts(&shapes)
            .into_iter()
            .filter(|(_, rect, _)| chromium.contains(rect.center()))
            .map(|(text, _, colour)| (text, colour))
            .collect();
        let palette = Palette::new(ThemeMode::Dark);
        assert_eq!(
            shown,
            [(
                "Loudness".to_owned(),
                palette.color_alpha(
                    FxColor::DefaultText,
                    crate::widgets::combo::PLACEHOLDER_ALPHA
                )
            )]
        );
        let mut window = Window::new(ThemeMode::Dark);
        assert_eq!(
            window.pick(&state, chromium, "CrossFX's preset"),
            [SettingsAction::SetAppPreset {
                app: key("chromium", "Chromium"),
                direction: OUT,
                preset: None,
            }]
        );
    }

    #[test]
    fn the_cross_forgets_that_application_and_only_where_it_is_drawn() {
        let state = apps_state();
        for (index, expected) in [
            (0, Some(key("bf6.exe", "Battlefield 6"))),
            (1, Some(key("Discord", "Discord"))),
            (2, None),
            (3, Some(key("brave", "Brave"))),
            (4, Some(key("spotify", "Spotify"))),
        ] {
            let cross = remove_button_rect(app_line_rect(app_row(&state, index), 0));
            assert_eq!(
                click_settings(&state, cross.center()),
                expected
                    .into_iter()
                    .map(SettingsAction::ForgetApp)
                    .collect::<Vec<_>>(),
                "row {index}"
            );
        }
        // The name and the caption are not controls, nor is the second line's end.
        let discord = app_row(&state, 1);
        for at in [
            app_name_rect(app_line_rect(discord, 0), 47.0).center(),
            app_caption_rect(app_line_rect(discord, 1), 47.0).center(),
            remove_button_rect(app_line_rect(discord, 1)).center(),
        ] {
            assert!(click_settings(&state, at).is_empty(), "{at:?}");
        }
    }

    #[test]
    fn a_running_application_has_a_dot_and_full_colour_and_a_remembered_one_neither() {
        let state = apps_state();
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let palette = Palette::new(mode);
            let shapes = applications_shapes(&state, mode);
            let dots: Vec<Rect> = shapes
                .iter()
                .filter_map(|(shape, bounds)| match shape {
                    egui::Shape::Circle(circle)
                        if circle.fill == palette.color(FxColor::SelectedRowOutline) =>
                    {
                        Some(*bounds)
                    }
                    _ => None,
                })
                .collect();
            let expected: Vec<Rect> = (0..3)
                .map(|index| app_dot_rect(app_line_rect(app_row(&state, index), 0)))
                .collect();
            assert_eq!(dots.len(), 3, "{mode:?}: {dots:?}");
            for (dot, want) in dots.iter().zip(&expected) {
                assert!((dot.center() - want.center()).length() < 0.5, "{dot:?}");
            }
            let colour_of = |name: &str| {
                shapes.iter().find_map(|(shape, _)| match shape {
                    egui::Shape::Text(text) if text.galley.text() == name => {
                        Some(text.fallback_color)
                    }
                    _ => None,
                })
            };
            assert_eq!(
                colour_of("Battlefield 6"),
                Some(palette.color(FxColor::DefaultText))
            );
            assert_eq!(colour_of("Brave"), Some(palette.color(FxColor::HintText)));
        }
    }

    #[test]
    fn nothing_the_applications_pane_paints_escapes_its_list_in_either_palette() {
        let list = app_list_rect(shown_pane());
        for state in [
            apps_state(),
            crowded_state(),
            SettingsState {
                apps: Vec::new(),
                ..apps_state()
            },
        ] {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let shapes = applications_shapes(&state, mode);
                assert!(!shapes.is_empty());
                for (shape, bounds) in &shapes {
                    assert!(
                        list.expand(0.5).contains_rect(*bounds),
                        "{mode:?}: {bounds:?} leaves the list {list:?}: {shape:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn no_two_rows_overlap_and_every_text_stays_in_its_own_row() {
        let state = crowded_state();
        let rows = app_rows_rect(app_list_rect(shown_pane()));
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let shapes = applications_shapes(&state, mode);
            let combos: Vec<Rect> = shapes
                .iter()
                .filter_map(|(shape, bounds)| match shape {
                    egui::Shape::Rect(rect)
                        if (rect.rect.size()
                            - vec2(applications::PRESET_WIDTH, applications::COMBO_HEIGHT))
                        .length()
                            < 1e-3
                            && rect.fill != Color32::TRANSPARENT =>
                    {
                        Some(*bounds)
                    }
                    _ => None,
                })
                .collect();
            let texts: Vec<Rect> = shapes
                .iter()
                .filter_map(|(shape, bounds)| {
                    matches!(shape, egui::Shape::Text(_)).then_some(*bounds)
                })
                .collect();
            // Every row the list shows before it scrolls has its combos drawn.
            let visible_lines = (rows.height() / applications::LINE_HEIGHT).floor() as usize;
            assert!(combos.len() >= visible_lines, "{} combos", combos.len());
            for (i, a) in combos.iter().enumerate() {
                for b in &combos[i + 1..] {
                    assert!(!a.intersects(*b), "combo {a:?} overlaps combo {b:?}");
                }
            }
            for (i, a) in texts.iter().enumerate() {
                for b in &texts[i + 1..] {
                    assert!(
                        a.intersect(*b).area() < 1.0,
                        "text {a:?} overlaps text {b:?}"
                    );
                }
                // A text is either a combo's own, inside it, or clear of every combo.
                let inside = combos.iter().any(|combo| combo.contains_rect(*a));
                let clear = combos.iter().all(|combo| !combo.intersects(*a));
                assert!(inside || clear, "text {a:?} straddles a combo");
            }
            // And each unscrolled row's name lies in that row's first line.
            for index in 0..6 {
                let line = app_line_rect(app_row(&state, index), 0);
                let name = &state.apps[index].name;
                let drawn = shapes.iter().find_map(|(shape, bounds)| match shape {
                    egui::Shape::Text(text) if text.galley.text() == name => Some(*bounds),
                    _ => None,
                });
                let drawn = drawn.unwrap_or_else(|| panic!("{name} not drawn"));
                assert!(
                    line.contains_rect(drawn),
                    "{name} {drawn:?} is not in {line:?}"
                );
            }
        }
    }

    /// Where each of `names` is painted in `shapes`, clipped or not.
    fn painted_names(
        shapes: &[egui::epaint::ClippedShape],
        names: &[&str],
    ) -> Vec<(String, Rect, Rect)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if names.contains(&text.galley.text()) => Some((
                    text.galley.text().to_owned(),
                    clipped.shape.visual_bounding_rect(),
                    clipped.clip_rect,
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_long_list_scrolls_inside_the_pane_and_draws_only_the_rows_in_sight() {
        let state = crowded_state();
        let list = app_list_rect(shown_pane());
        let rows = app_rows_rect(list);
        let first = state.apps[0].name.as_str();
        // The last row whose name is short enough to be painted whole, one row from the end.
        let last = state.apps[state.apps.len() - 2].name.as_str();
        assert_eq!(last, "App 38");
        let mut window = Window::new(ThemeMode::Dark);
        window.frame(&state, Vec::new());
        let (_, shapes) = window.frame(&state, Vec::new());
        let painted = painted_names(&shapes, &[first, last]);
        assert_eq!(
            painted
                .iter()
                .map(|(name, ..)| name.as_str())
                .collect::<Vec<_>>(),
            [first],
            "the last row is out of sight, so not painted at all"
        );

        // A long turn of the wheel over the list brings the last row in and takes the first out.
        let over = rows.center();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -10_000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        };
        window.frame(&state, vec![egui::Event::PointerMoved(over)]);
        window.frame(&state, vec![egui::Event::PointerMoved(over), wheel]);
        let mut shapes = Vec::new();
        for _ in 0..30 {
            shapes = window.frame(&state, Vec::new()).1;
        }
        let painted = painted_names(&shapes, &[first, last]);
        assert_eq!(
            painted
                .iter()
                .map(|(name, ..)| name.as_str())
                .collect::<Vec<_>>(),
            [last],
            "{painted:?}"
        );
        let (_, drawn, clip) = &painted[0];
        assert!(
            rows.contains_rect(drawn.intersect(*clip)),
            "{drawn:?} clipped to {clip:?} leaves {rows:?}"
        );
        // The list clips what scrolls to its rows, top and bottom.
        assert!(
            clip.top() >= rows.top() - 0.5 && clip.bottom() <= rows.bottom() + 0.5,
            "{clip:?} lets rows past {rows:?}"
        );
    }

    #[test]
    fn an_empty_list_says_why_it_is_empty_inside_its_box() {
        let state = SettingsState {
            apps: Vec::new(),
            ..apps_state()
        };
        let rows = app_rows_rect(app_list_rect(shown_pane()));
        let shapes = applications_shapes(&state, ThemeMode::Dark);
        let texts: Vec<(String, Rect)> = shapes
            .iter()
            .filter_map(|(shape, bounds)| match shape {
                egui::Shape::Text(text) => Some((text.galley.text().to_owned(), *bounds)),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 1, "{texts:?}");
        assert_eq!(texts[0].0, NO_APPLICATIONS);
        assert!(rows.contains_rect(texts[0].1));
        // Centred, give or take the snap to whole pixels.
        assert!(
            (texts[0].1.center() - rows.center()).length() < 1.5,
            "{:?} in {rows:?}",
            texts[0].1
        );
    }

    #[test]
    fn the_applications_pane_draws_every_state_without_asking_for_anything() {
        let ctx = test_context();
        let mut assets = AssetCache::new();
        let mut icons = NavIcons::new();
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let no_presets = SettingsState {
            presets: Vec::new(),
            input_presets: Vec::new(),
            ..apps_state()
        };
        for state in [
            apps_state(),
            crowded_state(),
            no_presets,
            SettingsState {
                apps: Vec::new(),
                ..apps_state()
            },
        ] {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                frame(&ctx, |ui| {
                    let response = SettingsDialog::new(&state).show(
                        ui,
                        outer,
                        Palette::new(mode),
                        &mut assets,
                        &mut icons,
                    );
                    assert!(response.is_empty(), "{:?}", response.actions);
                });
            }
        }
    }

    #[test]
    fn the_english_follow_entry_the_captions_and_the_examples_names_fit_whole() {
        // Measured with the real faces. A translation may be elided, but only one listed in
        // `FOLLOW_PRESET_ELIDED`; the source language must not.
        let ctx = test_context();
        let line = app_line_rect(app_row(&apps_state(), 0), 0);
        frame(&ctx, |ui| {
            let width = |text: &str, font| {
                ui.painter()
                    .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
                    .size()
                    .x
            };
            let combo = app_combo_rect(line);
            let font = crate::theme::semibold(crate::widgets::combo::font_size(combo.height()));
            let room = crate::widgets::combo::text_box(combo).width();
            for entry in [FOLLOW_PRESET, "Volume Boost", "Headset"] {
                let used = width(entry, font.clone());
                assert!(used <= room, "{entry:?} is {used} in {room}");
            }
            let caption =
                app_caption_width(width("Output", small_font()).max(width("Input", small_font())));
            assert!(caption < applications::CAPTION_MAX_WIDTH);
            let room = app_name_rect(line, caption).width();
            for name in ["Battlefield 6", "Discord", "Brave", "Google Chrome"] {
                let used = width(name, normal_font());
                assert!(used <= room, "{name:?} is {used} in {room}");
            }
        });
    }

    /// The languages whose entry for CrossFX's preset ([`FOLLOW_PRESET`]) is cut with `…` in the
    /// Applications page's combos, as the original's combos cut any label too long for them
    /// (`FxTheme.cpp:130`), in the tables' order. Held exactly: a language that comes to fit
    /// leaves the list, and every other one must be shown whole.
    const FOLLOW_PRESET_ELIDED: &[&str] =
        &["nl", "no", "sl", "fi", "sv", "vi", "tr", "bg", "th", "ja"];

    #[test]
    fn every_languages_follow_entry_is_shown_whole_in_the_applications_combo_but_the_listed_ones() {
        // E6b: German, cut short as "Preset von …", says "Wie CrossFX" instead; before the tag,
        // Italian ("Come CrossFX") and Arabic, cut before the name ("قالب CrossFX", the word the
        // Arabic table uses for a preset), went the same way. Russian ran half a point past its
        // room and was still drawn whole, egui letting a line do so — so this asks the combo's
        // own layout.
        let ctx = test_context();
        let combo = app_combo_rect(app_line_rect(app_row(&apps_state(), 0), 0));
        let font = crate::theme::semibold(crate::widgets::combo::font_size(combo.height()));
        let room = crate::widgets::combo::text_box(combo).width();
        let mut elided = Vec::new();
        frame(&ctx, |ui| {
            for (code, text) in every_translation(FOLLOW_PRESET) {
                if !crate::widgets::combo::shows_whole(ui.painter(), &text, font.clone(), room) {
                    elided.push(format!("{code}: {text:?}"));
                }
            }
        });
        for code in ["en", "de", "ru", "it", "ar", "zh-CN"] {
            let prefix = format!("{code}: ");
            assert!(
                !elided.iter().any(|entry| entry.starts_with(&prefix)),
                "{code} is cut: {elided:?}"
            );
        }
        let codes: Vec<&str> = elided
            .iter()
            .map(|entry| entry.split(':').next().unwrap_or_default())
            .collect();
        assert_eq!(codes, FOLLOW_PRESET_ELIDED, "{}", elided.join("\n"));
    }

    /// Every translation of `key`, in `font`, that is wider than `room`.
    fn wider_than(ui: &Ui, key: &str, font: &egui::FontId, room: f32) -> Vec<String> {
        every_translation(key)
            .into_iter()
            .filter_map(|(code, text)| {
                let used = ui
                    .painter()
                    .layout_no_wrap(text.clone(), font.clone(), Color32::PLACEHOLDER)
                    .size()
                    .x;
                (used > room).then(|| format!("{code}: {text:?} is {used:.1} in {room:.1}"))
            })
            .collect()
    }

    #[test]
    fn a_tabs_caption_box_ends_short_of_the_lists_painted_over_the_nav_rows() {
        // The Applications list runs down past the last tab row and the Audio pane's covers all
        // but the first, both from x 173 and both painted after the nav, so a caption that
        // reached one would lose its last glyphs under it with no ellipsis — German
        // `Anwendungen`, about 114 points, did in the original's 115-point box. The box now ends
        // at the rule, well short of either, and every caption fits it
        // (`every_languages_tab_captions_fit_whole_short_of_the_rule`).
        const CLEARANCE: f32 = 4.0;
        let content = content();
        let pane = pane_rect(content);
        let edge = app_list_rect(pane)
            .left()
            .min(output_list_rect(pane).left());
        for tab in SettingsTab::ALL {
            let label = nav_label_rect(nav_button_rect(content, tab.index()));
            assert!(label.right() + CLEARANCE <= edge, "{tab:?}: {label:?}");
        }
    }

    #[test]
    fn the_lists_the_captions_stop_short_of_lie_across_the_tab_rows() {
        let content = content();
        let pane = pane_rect(content);
        for tab in SettingsTab::ALL {
            let row = nav_button_rect(content, tab.index()).center().y;
            assert!(app_list_rect(pane).y_range().contains(row), "{tab:?}");
            // The Audio pane's list starts below the first row and ends above the sixth, Browser;
            // Appearance, Assistant and Experimental sit below it too.
            assert_eq!(
                output_list_rect(pane).y_range().contains(row),
                !matches!(
                    tab,
                    SettingsTab::Audio
                        | SettingsTab::Browser
                        | SettingsTab::Appearance
                        | SettingsTab::Assistant
                        | SettingsTab::Experimental
                ),
                "{tab:?}"
            );
        }
    }

    #[test]
    fn every_languages_direction_captions_fit_the_room_the_rows_keep_for_them() {
        let ctx = test_context();
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            for direction in DeviceDirection::ALL {
                problems.extend(wider_than(
                    ui,
                    direction.label(),
                    &small_font(),
                    applications::CAPTION_MAX_WIDTH,
                ));
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_languages_empty_list_text_fits_the_box_it_is_wrapped_into() {
        let ctx = test_context();
        let rows = app_rows_rect(app_list_rect(pane_rect(content())));
        let width = rows.width() - applications::EMPTY_TEXT_INSET * 2.0;
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            for (code, text) in every_translation(NO_APPLICATIONS) {
                let size = ui
                    .painter()
                    .layout(text.clone(), small_font(), Color32::PLACEHOLDER, width)
                    .size();
                if size.x > width || size.y > rows.height() {
                    problems.push(format!("{code}: {text:?} is {size:?}"));
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    // ---- the Experimental pane ---------------------------------------------------------------

    fn experimental_state(level: WindowsParity) -> SettingsState {
        let mut state = SettingsState {
            tab: SettingsTab::Experimental,
            ..linux()
        };
        state.settings.windows_parity = level;
        state
    }

    /// Where the slider's position for `level` is, in a window at the origin.
    fn detent(level: WindowsParity) -> egui::Pos2 {
        let track = slider::track_rect(parity_slider_rect(shown_pane()));
        let last = (WindowsParity::SLIDER_LEVELS.len() - 1) as f32;
        pos2(
            track.left() + track.width() * level.index() as f32 / last,
            track.center().y,
        )
    }

    fn pointer(at: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    #[test]
    fn appearance_pane_offers_the_theme_and_visualizer_cards() {
        let content = content();
        let pane = pane_rect(content);
        let body = browser_body_rect(pane);
        let width = browser_column_width(body);
        let card_w = ((width - THEME_CARD_GAP) / 2.0).floor();
        let vis_w = ((width - VIS_CARD_GAP) / 2.0).floor();

        let mut state = populated();
        state.tab = SettingsTab::Appearance;
        state.settings.theme_preset = ThemePreset::Default;
        let (actions, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
        assert!(actions.is_empty());
        let texts: Vec<String> = crate::views::testing::texts(&shapes)
            .into_iter()
            .map(|(text, _, _)| text)
            .collect();
        for preset in ThemePreset::ALL {
            let name = appearance_theme_name(preset);
            assert!(texts.iter().any(|text| text == &name), "{name}: {texts:?}");
        }
        for style in VisualizerStyle::ALL {
            let name = appearance_visualizer_name(style);
            assert!(texts.iter().any(|text| text == &name), "{name}: {texts:?}");
        }

        // A theme card click emits the preset; the second card in the top row is Nord.
        let nord = pos2(
            body.left() + card_w + THEME_CARD_GAP + card_w / 2.0,
            body.top() + 20.0 + APPEARANCE_ITEM_GAP + THEME_CARD_HEIGHT / 2.0,
        );
        assert_eq!(
            Window::new(ThemeMode::Dark).click(&state, nord),
            [SettingsAction::SetThemePreset(ThemePreset::Nord)]
        );

        // A visualizer card click emits the style; Wave is the second card of the first row.
        let theme_block = 5.0 * THEME_CARD_HEIGHT + 4.0 * THEME_CARD_GAP;
        let default_pills = APPEARANCE_ITEM_GAP + 28.0;
        let vis_top = body.top()
            + 20.0
            + APPEARANCE_ITEM_GAP
            + theme_block
            + default_pills
            + APPEARANCE_SECTION_GAP
            + 20.0
            + APPEARANCE_ITEM_GAP;
        let wave = pos2(
            body.left() + vis_w + VIS_CARD_GAP + vis_w / 2.0,
            vis_top + VIS_CARD_HEIGHT / 2.0,
        );
        assert_eq!(
            Window::new(ThemeMode::Dark).click(&state, wave),
            [SettingsAction::SetVisualizerStyle(VisualizerStyle::Wave)]
        );
    }

    #[test]
    fn appearance_pills_draw_readable_selection_colours_in_both_default_modes() {
        use crate::theme::contrast_ratio;
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let palette = Palette::new(mode);
            let mut state = populated();
            state.tab = SettingsTab::Appearance;
            state.settings.theme_preset = ThemePreset::Default;
            state.settings.theme_mode = mode;
            let (_, shapes) = Window::new(mode).frame(&state, Vec::new());
            assert!(
                shapes.iter().any(|clipped| matches!(
                    &clipped.shape,
                    egui::Shape::Rect(rect)
                        if rect.fill == palette.selection_fill()
                )),
                "{mode:?}: the selected pill is not painted in the selection fill"
            );
            let texts = crate::views::testing::texts(&shapes);
            let selected = if mode == ThemeMode::Dark {
                "Dark"
            } else {
                "Light"
            };
            let other = if mode == ThemeMode::Dark {
                "Light"
            } else {
                "Dark"
            };
            let selected_colour = texts
                .iter()
                .find(|(text, _, _)| text == selected)
                .map(|(_, _, colour)| *colour)
                .unwrap_or_else(|| panic!("{mode:?}: no {selected:?} pill"));
            let other_colour = texts
                .iter()
                .find(|(text, _, _)| text == other)
                .map(|(_, _, colour)| *colour)
                .unwrap_or_else(|| panic!("{mode:?}: no {other:?} pill"));
            assert_eq!(selected_colour, palette.selection_text(), "{mode:?}");
            assert_eq!(
                other_colour,
                palette.color(FxColor::DefaultText),
                "{mode:?}"
            );
            let ratio = contrast_ratio(selected_colour, palette.selection_fill());
            assert!(
                ratio >= 4.5,
                "{mode:?}: selected pill contrast is {ratio:.2}:1"
            );
        }
    }

    #[test]
    fn appearance_cards_and_pills_focus_and_are_radio_buttons_for_accesskit() {
        let content = content();
        let body = browser_body_rect(pane_rect(content));
        let width = browser_column_width(body);
        let card_w = ((width - THEME_CARD_GAP) / 2.0).floor();
        let vis_w = ((width - VIS_CARD_GAP) / 2.0).floor();

        let mut state = populated();
        state.tab = SettingsTab::Appearance;
        state.settings.theme_preset = ThemePreset::Default;
        state.settings.theme_mode = ThemeMode::Dark;
        state.settings.visualizer_style = VisualizerStyle::Classic;

        let theme_top = body.top() + 20.0 + APPEARANCE_ITEM_GAP;
        let nord = Rect::from_min_size(
            pos2(body.left() + card_w + THEME_CARD_GAP, theme_top),
            vec2(card_w, THEME_CARD_HEIGHT),
        );
        let theme_block = 5.0 * THEME_CARD_HEIGHT + 4.0 * THEME_CARD_GAP;
        let pill_y = theme_top + theme_block + APPEARANCE_ITEM_GAP;
        let pill_w = (width - 8.0) / 2.0;
        let pill = Rect::from_min_size(pos2(body.left(), pill_y), vec2(pill_w, 28.0));
        let vis_top = pill_y + 28.0 + APPEARANCE_SECTION_GAP + 20.0 + APPEARANCE_ITEM_GAP;
        let classic = Rect::from_min_size(pos2(body.left(), vis_top), vec2(vis_w, VIS_CARD_HEIGHT));

        let root = Id::unique("fx_settings_dialog");
        let palette = Palette::new(ThemeMode::Dark);
        for (projected, id) in [
            (nord, root.with(("theme-preset", ThemePreset::Nord.key()))),
            (pill, root.with(("theme-mode", 0_u8))),
            (
                classic,
                root.with(("vis-style", VisualizerStyle::Classic.key())),
            ),
        ] {
            let mut window = Window::new(ThemeMode::Dark);
            window.ctx.memory_mut(|memory| memory.request_focus(id));
            let (_, shapes) = window.frame(&state, Vec::new());
            let expected = projected.expand(1.0);
            assert!(
                shapes.iter().any(|clipped| matches!(
                    &clipped.shape,
                    egui::Shape::Rect(shape)
                        if shape.stroke.width == 1.5
                            && shape.stroke.color == palette.color(FxColor::SelectedRowOutline)
                            && (shape.rect.min - expected.min).length() < 1e-3
                            && (shape.rect.max - expected.max).length() < 1e-3
                )),
                "no focus ring around {projected:?}"
            );
        }

        // AccessKit sees the theme cards, the Dark/Light pills and the visualizer cards as radio
        // buttons with their labels and selected state.
        let ctx = test_context();
        ctx.enable_accesskit();
        let mut assets = AssetCache::new();
        let mut icons = NavIcons::new();
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(outer),
                ..Default::default()
            },
            |ui| {
                let response = SettingsDialog::new(&state).show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Dark),
                    &mut assets,
                    &mut icons,
                );
                assert!(response.actions.is_empty());
            },
        );
        let update = output
            .platform_output
            .accesskit_update
            .take()
            .expect("accesskit tree update");
        output.drop_without_applying_deltas();
        let mut radios = std::collections::BTreeMap::new();
        for (_, node) in update.nodes {
            if node.role() == egui::accesskit::Role::RadioButton
                && let Some(label) = node.label()
            {
                radios.insert(
                    label.to_owned(),
                    node.toggled() == Some(egui::accesskit::Toggled::True),
                );
            }
        }
        let expect =
            |label: String, selected: bool, radios: &std::collections::BTreeMap<String, bool>| {
                assert_eq!(
                    radios.get(&label),
                    Some(&selected),
                    "{label:?} should be a RadioButton selected={selected}: {radios:?}"
                );
            };
        for preset in ThemePreset::ALL {
            expect(
                appearance_theme_name(preset),
                preset == ThemePreset::Default,
                &radios,
            );
        }
        expect("Dark".to_owned(), true, &radios);
        expect("Light".to_owned(), false, &radios);
        for style in VisualizerStyle::ALL {
            expect(
                appearance_visualizer_name(style),
                style == VisualizerStyle::Classic,
                &radios,
            );
        }
    }

    #[test]
    fn appearance_pane_at_interface_is_one_line_and_never_moves_the_nav() {
        let content = content();
        let mut state = populated();
        state.tab = SettingsTab::Appearance;
        state.settings.windows_parity = WindowsParity::Interface;
        let mut window = Window::new(ThemeMode::Dark);
        let (_, shapes) = window.frame(&state, Vec::new());
        let texts: Vec<String> = crate::views::testing::texts(&shapes)
            .into_iter()
            .map(|(text, _, _)| text)
            .collect();
        assert!(
            texts.iter().any(|text| text == &appearance_disabled_line()),
            "{texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|text| text == &appearance_theme_name(ThemePreset::Nord)),
            "{texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == &tr("Audio visualizer")),
            "{texts:?}"
        );
        // The nav buttons stay where the original puts them at every parity level.
        for (tab, index) in [
            (SettingsTab::Audio, 0usize),
            (SettingsTab::General, 1),
            (SettingsTab::Help, 2),
            (SettingsTab::Assistant, 7),
            (SettingsTab::Experimental, 8),
        ] {
            let expected = nav_button_rect(content, tab.row(Platform::LINUX, &state.settings));
            assert_eq!(expected, nav_button_rect(content, index), "{tab:?}");
        }
    }

    #[test]
    fn the_visualizers_intensity_is_set_on_the_slider_under_its_cards() {
        let body = browser_body_rect(shown_pane());
        let mut state = populated();
        state.tab = SettingsTab::Appearance;
        state.settings.visualizer_intensity = 150;
        let mut window = Window::new(ThemeMode::Dark);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -260.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        };
        window.frame(&state, vec![egui::Event::PointerMoved(body.center())]);
        window.frame(
            &state,
            vec![egui::Event::PointerMoved(body.center()), wheel],
        );
        let mut shapes = Vec::new();
        for _ in 0..90 {
            shapes = window.frame(&state, Vec::new()).1;
        }
        let texts = crate::views::testing::texts(&shapes);
        assert!(texts.iter().any(|(text, _, _)| text == "150%"), "{texts:?}");
        let caption = texts
            .iter()
            .find(|(text, _, _)| text == &tr(VISUALIZER_INTENSITY))
            .map(|(_, rect, _)| *rect)
            .expect("the slider's caption");
        let row = caption.center().y + (INTENSITY_CAPTION_HEIGHT + INTENSITY_SLIDER_HEIGHT) / 2.0;
        assert!(row + 20.0 < body.bottom(), "{row} is not in {body:?}");
        let right = body.left() + browser_column_width(body) - 1.0;
        // Said at the press and at the release: this window's settings stay as they were.
        let mut asked = window.click(&state, pos2(right, row));
        asked.dedup();
        assert_eq!(asked, [SettingsAction::SetVisualizerIntensity(400)]);

        // A percent between the steps, written by hand, is shown and left as it is.
        state.settings.visualizer_intensity = 255;
        for _ in 0..3 {
            assert!(window.frame(&state, Vec::new()).0.is_empty());
        }
    }

    #[test]
    fn animating_without_sound_is_offered_with_a_decoration() {
        let body = browser_body_rect(shown_pane());
        // The switch and its line are at the bottom of the pane: scrolled to, and clicked there.
        let click = |state: &SettingsState| {
            let mut window = Window::new(ThemeMode::Dark);
            let wheel = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -5000.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::default(),
            };
            window.frame(state, vec![egui::Event::PointerMoved(body.center())]);
            window.frame(state, vec![egui::Event::PointerMoved(body.center()), wheel]);
            let mut shapes = Vec::new();
            for _ in 0..90 {
                shapes = window.frame(state, Vec::new()).1;
            }
            let texts = crate::views::testing::texts(&shapes);
            let switch = texts
                .iter()
                .find(|(text, _, _)| text == &tr("Animate without sound too"))
                .map(|(_, rect, _)| rect.center())
                .expect("the switch");
            assert!(body.contains(switch), "{switch:?} is not in {body:?}");
            let notes = [ANIMATE_WITHOUT_SOUND_NOTE, ANIMATE_WITHOUT_SOUND_NOTHING]
                .map(|note| texts.iter().any(|(text, _, _)| text == &tr(note)));
            (window.click(state, switch), notes)
        };

        let mut state = populated();
        state.tab = SettingsTab::Appearance;
        assert_eq!(
            click(&state),
            (Vec::new(), [false, true]),
            "nothing to move"
        );
        state.settings.rainbow_wordmark = true;
        assert_eq!(
            click(&state),
            (
                vec![SettingsAction::SetAnimateWithoutSound(true)],
                [true, false]
            )
        );
        state.settings.animate_without_sound = true;
        assert_eq!(
            click(&state).0,
            [SettingsAction::SetAnimateWithoutSound(false)]
        );
    }

    #[test]
    fn the_experimental_tab_button_selects_the_experimental_pane() {
        let outer = Rect::from_min_size(pos2(0.0, 0.0), WINDOW_SIZE);
        let content = super::super::content_rect(outer);
        let actions = click_settings(&populated(), nav_button_rect(content, 8).center());
        assert_eq!(
            actions,
            [SettingsAction::SelectTab(SettingsTab::Experimental)]
        );
        let actions = click_settings(&populated(), nav_button_rect(content, 7).center());
        assert_eq!(actions, [SettingsAction::SelectTab(SettingsTab::Assistant)]);
        let actions = click_settings(&populated(), nav_button_rect(content, 6).center());
        assert_eq!(
            actions,
            [SettingsAction::SelectTab(SettingsTab::Appearance)]
        );
        let actions = click_settings(&populated(), nav_button_rect(content, 5).center());
        assert_eq!(actions, [SettingsAction::SelectTab(SettingsTab::Browser)]);
    }

    #[test]
    fn every_tab_declares_the_level_that_hides_it() {
        // Exhaustive in the code; the decisions of the contract pinned here
        // (`docs/0.5.0-windows-parity.md` §3).
        for tab in SettingsTab::ALL {
            let expected = match tab {
                SettingsTab::Audio
                | SettingsTab::General
                | SettingsTab::Help
                | SettingsTab::Experimental => ParityClass::Never,
                SettingsTab::Microphone
                | SettingsTab::Applications
                | SettingsTab::Browser
                | SettingsTab::Appearance
                | SettingsTab::Assistant => ParityClass::Full,
            };
            assert_eq!(tab.parity_class(), expected, "{tab:?}");
        }
        // The way back is never hidden, whatever the level.
        for level in WindowsParity::ALL {
            assert!(!level.changes(SettingsTab::Experimental.parity_class()));
        }
    }

    #[test]
    fn each_position_of_the_slider_sits_over_its_own_label() {
        let pane = shown_pane();
        for level in WindowsParity::SLIDER_LEVELS {
            let label = parity_label_rect(pane, level.index());
            assert!(
                (detent(level).x - label.center().x).abs() < 1e-3,
                "{level:?}: {:?} over {label:?}",
                detent(level)
            );
        }
        // Heading, slider, labels and hint, top to bottom, inside the pane's margins.
        let slider = parity_slider_rect(pane);
        assert!(parity_heading_rect(pane).bottom() <= slider.top());
        assert!(slider.bottom() <= parity_label_rect(pane, 0).top());
        assert!(parity_label_rect(pane, 0).bottom() <= parity_hint_rect(pane).top());
        let row = parity_row(pane);
        assert!(slider.left() >= row.left() && slider.right() <= row.right());
        assert!(parity_label_rect(pane, 2).right() <= row.right() + 1e-3);
    }

    #[test]
    fn the_slider_offers_off_interface_and_interface_and_sound_and_not_everything_yet() {
        let state = experimental_state(WindowsParity::Off);
        let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
        let texts: Vec<String> = crate::views::testing::texts(&shapes)
            .into_iter()
            .map(|(text, _, _)| text)
            .collect();
        for level in WindowsParity::SLIDER_LEVELS {
            assert!(texts.iter().any(|text| text == level.label()), "{texts:?}");
        }
        assert!(
            !texts.iter().any(|text| text == WindowsParity::Full.label()),
            "{texts:?}"
        );
    }

    #[test]
    fn a_click_on_a_position_or_on_its_label_applies_it_and_the_one_chosen_asks_for_nothing() {
        let state = experimental_state(WindowsParity::Off);
        let mut window = Window::new(ThemeMode::Dark);
        assert_eq!(
            window.click(&state, detent(WindowsParity::Interface)),
            [SettingsAction::SetWindowsParity(WindowsParity::Interface)]
        );
        let mut window = Window::new(ThemeMode::Dark);
        let label = parity_label_rect(shown_pane(), WindowsParity::Sound.index());
        assert_eq!(
            window.click(&state, label.center()),
            [SettingsAction::SetWindowsParity(WindowsParity::Sound)]
        );
        let mut window = Window::new(ThemeMode::Dark);
        assert_eq!(window.click(&state, detent(WindowsParity::Off)), []);
    }

    #[test]
    fn a_drag_applies_the_position_it_is_let_go_at_and_none_it_passes() {
        // From Off to Interface and sound: Interface is passed and never applied.
        let state = experimental_state(WindowsParity::Off);
        let mut window = Window::new(ThemeMode::Dark);
        let primary = egui::PointerButton::Primary;
        let from = detent(WindowsParity::Off);
        let to = detent(WindowsParity::Sound);
        let mut actions = Vec::new();
        actions.extend(
            window
                .frame(&state, vec![egui::Event::PointerMoved(from)])
                .0,
        );
        actions.extend(
            window
                .frame(
                    &state,
                    vec![
                        egui::Event::PointerMoved(from),
                        pointer(from, primary, true),
                    ],
                )
                .0,
        );
        for step in 1..=12 {
            let at = from + (to - from) * (step as f32 / 12.0);
            actions.extend(window.frame(&state, vec![egui::Event::PointerMoved(at)]).0);
        }
        assert_eq!(actions, [], "nothing is applied while the drag is on");
        actions.extend(window.frame(&state, vec![pointer(to, primary, false)]).0);
        actions.extend(window.frame(&state, Vec::new()).0);
        assert_eq!(
            actions,
            [SettingsAction::SetWindowsParity(WindowsParity::Sound)]
        );
    }

    /// Press the thumb at Off and drag it to Interface and sound without letting go.
    fn drag_to_sound_and_hold(window: &mut Window, state: &SettingsState) -> Vec<SettingsAction> {
        let primary = egui::PointerButton::Primary;
        let from = detent(WindowsParity::Off);
        let to = detent(WindowsParity::Sound);
        let mut actions = window.frame(state, vec![egui::Event::PointerMoved(from)]).0;
        actions.extend(
            window
                .frame(
                    state,
                    vec![
                        egui::Event::PointerMoved(from),
                        pointer(from, primary, true),
                    ],
                )
                .0,
        );
        for step in 1..=12 {
            let at = from + (to - from) * (step as f32 / 12.0);
            actions.extend(window.frame(state, vec![egui::Event::PointerMoved(at)]).0);
        }
        actions
    }

    #[test]
    fn a_drag_cut_short_by_escape_applies_nothing_when_the_pane_opens_again() {
        let state = experimental_state(WindowsParity::Off);
        let mut window = Window::new(ThemeMode::Dark);
        let mut actions = drag_to_sound_and_hold(&mut window, &state);
        // Escape with the button still held: the pane closes, and the level stays Off.
        actions.extend(
            window
                .frame(
                    &state,
                    vec![
                        key_event(egui::Key::Escape, true),
                        key_event(egui::Key::Escape, false),
                    ],
                )
                .0,
        );
        assert_eq!(actions, [SettingsAction::Close]);
        // The button is let go with the pane closed, and time passes.
        let to = detent(WindowsParity::Sound);
        window.closed_frame(vec![pointer(to, egui::PointerButton::Primary, false)]);
        for _ in 0..5 {
            window.closed_frame(Vec::new());
        }
        // Opened again on Experimental: nothing is asked for, and the thumb is back at Off.
        let mut actions = Vec::new();
        for _ in 0..3 {
            actions.extend(window.frame(&state, Vec::new()).0);
        }
        assert_eq!(actions, []);
    }

    #[test]
    fn a_drag_the_pane_stopped_seeing_before_it_let_go_applies_nothing() {
        // Not closed through the pane (hidden, or another tab drawn): the preview is still in
        // memory, but no frame of the pane saw the let-go.
        let state = experimental_state(WindowsParity::Off);
        let mut window = Window::new(ThemeMode::Dark);
        let mut actions = drag_to_sound_and_hold(&mut window, &state);
        let to = detent(WindowsParity::Sound);
        window.closed_frame(vec![pointer(to, egui::PointerButton::Primary, false)]);
        window.closed_frame(Vec::new());
        for _ in 0..3 {
            actions.extend(window.frame(&state, Vec::new()).0);
        }
        assert_eq!(actions, []);
    }

    fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    #[test]
    fn an_arrow_key_on_the_focused_slider_moves_it_one_position_and_applies_it_at_once() {
        let state = experimental_state(WindowsParity::Off);
        let mut window = Window::new(ThemeMode::Dark);
        // Focused as Tab focuses it, by the slider's own id.
        let mut actions = window.frame(&state, Vec::new()).0;
        window.ctx.memory_mut(|m| {
            m.request_focus(
                Id::unique("fx_slider").with(Id::unique("fx_settings_dialog").with("parity")),
            );
        });
        actions.extend(window.frame(&state, Vec::new()).0);
        assert_eq!(actions, []);
        for events in [
            vec![key_event(egui::Key::ArrowRight, true)],
            vec![key_event(egui::Key::ArrowRight, false)],
            Vec::new(),
        ] {
            actions.extend(window.frame(&state, events).0);
        }
        assert_eq!(
            actions,
            [SettingsAction::SetWindowsParity(WindowsParity::Interface)]
        );
    }

    #[test]
    fn a_wheel_notch_over_the_slider_moves_it_one_position_and_applies_it_at_once() {
        let state = experimental_state(WindowsParity::Off);
        let mut window = Window::new(ThemeMode::Dark);
        let over = detent(WindowsParity::Interface);
        let mut actions = Vec::new();
        for events in [
            vec![egui::Event::PointerMoved(over)],
            vec![
                egui::Event::PointerMoved(over),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: vec2(0.0, 1.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            Vec::new(),
            Vec::new(),
        ] {
            actions.extend(window.frame(&state, events).0);
        }
        assert_eq!(
            actions,
            [SettingsAction::SetWindowsParity(WindowsParity::Interface)]
        );
    }

    #[test]
    fn a_right_click_on_the_slider_goes_back_to_off() {
        let state = experimental_state(WindowsParity::Sound);
        let mut window = Window::new(ThemeMode::Dark);
        let at = detent(WindowsParity::Interface);
        let secondary = egui::PointerButton::Secondary;
        let mut actions = Vec::new();
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![egui::Event::PointerMoved(at), pointer(at, secondary, true)],
            vec![pointer(at, secondary, false)],
            Vec::new(),
        ] {
            actions.extend(window.frame(&state, events).0);
        }
        assert_eq!(
            actions,
            [SettingsAction::SetWindowsParity(WindowsParity::Off)]
        );
    }

    #[test]
    fn a_double_click_on_the_slider_goes_back_to_off() {
        let state = experimental_state(WindowsParity::Sound);
        let mut window = Window::new(ThemeMode::Dark);
        let at = detent(WindowsParity::Sound);
        let mut actions = Vec::new();
        for pressed in [None, Some(true), Some(false), Some(true), Some(false), None] {
            let mut events = vec![egui::Event::PointerMoved(at)];
            events
                .extend(pressed.map(|pressed| pointer(at, egui::PointerButton::Primary, pressed)));
            actions.extend(window.frame(&state, events).0);
        }
        assert_eq!(
            actions,
            [SettingsAction::SetWindowsParity(WindowsParity::Off)]
        );
    }

    #[test]
    fn every_languages_positions_fit_two_lines_under_their_own_detent() {
        let ctx = test_context();
        let pane = pane_rect(content());
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            for level in WindowsParity::SLIDER_LEVELS {
                let rect = parity_label_rect(pane, level.index());
                for (code, text) in every_translation(level.label()) {
                    let galley = centred_wrapped(
                        ui.ctx(),
                        &text,
                        small_font(),
                        Color32::PLACEHOLDER,
                        rect.width(),
                    );
                    let rows = galley.rows.len();
                    let size = galley.size();
                    if rows > 2 || size.x > rect.width() + 0.01 || size.y > rect.height() {
                        problems.push(format!(
                            "{code}: {text:?} is {size:?} in {} rows, room {:?}",
                            rows,
                            rect.size()
                        ));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_languages_hints_fit_one_line_of_the_pane_at_the_small_font() {
        // The pane's one line, at the small font itself: no language's hint is set smaller.
        let ctx = test_context();
        let room = parity_hint_rect(pane_rect(content())).width();
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            for level in WindowsParity::ALL {
                problems.extend(wider_than(ui, level.hint(), &small_font(), room));
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_languages_heading_and_pane_title_fit_their_rows() {
        let ctx = test_context();
        let pane = pane_rect(content());
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            problems.extend(wider_than(
                ui,
                LIKE_ORIGINAL_TITLE,
                &normal_font(),
                parity_heading_rect(pane).width(),
            ));
            // A pane title is never broken: the break mark is taken out of it.
            for tab in SettingsTab::ALL {
                for (code, text) in every_translation(tab.pane_title()) {
                    let text = text.replace(crossfx_core::i18n::BREAK, "");
                    let used = ui
                        .painter()
                        .layout_no_wrap(text.clone(), title_font(), Color32::PLACEHOLDER)
                        .size()
                        .x;
                    if used > pane_title_rect(pane).width() {
                        problems.push(format!("{tab:?} {code}: {text:?} is {used:.1}"));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    // ---- Smooth moves in WirePlumber ------------------------------------------------------

    fn with_hook(available: bool, on: bool, restart: WirePlumberRestart) -> SettingsState {
        let mut state = experimental_state(WindowsParity::Off);
        state.wireplumber_hook = WirePlumberHook {
            available,
            on,
            restart,
        };
        state
    }

    /// What the pane draws for `state`, as text.
    fn experimental_texts(state: &SettingsState) -> Vec<String> {
        let mut window = Window::new(ThemeMode::Dark);
        let (_, shapes) = window.frame(state, Vec::new());
        crate::views::testing::texts(&shapes)
            .into_iter()
            .map(|(text, _, _)| text)
            .collect()
    }

    #[test]
    fn the_hooks_box_the_lines_under_it_and_its_button_sit_under_the_slider_inside_the_pane() {
        let pane = shown_pane();
        let hook = wireplumber_hook_rect(pane);
        let line = wireplumber_line_rect(pane);
        let button = restart_wireplumber_rect(pane, vec2(audio::RESET_MAX_WIDTH, 24.0));
        assert!(parity_hint_rect(pane).bottom() < hook.top());
        assert!(hook.bottom() <= line.top() && line.bottom() <= button.top());
        let row = parity_row(pane);
        for rect in [hook, line, button] {
            assert!(
                rect.left() >= row.left() && rect.right() <= row.right() + 1e-3,
                "{rect:?} in {row:?}"
            );
        }
        assert!(button.bottom() <= pane.bottom());
    }

    #[test]
    fn ticking_smooth_moves_in_wireplumber_asks_for_the_hook_and_unticking_takes_it_away() {
        let at = wireplumber_hook_rect(shown_pane()).left_center() + vec2(5.0, 0.0);
        let off = with_hook(true, false, WirePlumberRestart::NotNeeded);
        assert_eq!(
            click_settings(&off, at),
            [SettingsAction::SetWirePlumberHook(true)]
        );
        let on = with_hook(true, true, WirePlumberRestart::NotNeeded);
        assert_eq!(
            click_settings(&on, at),
            [SettingsAction::SetWirePlumberHook(false)]
        );
    }

    #[test]
    fn without_wireplumber_0_5_the_box_cannot_be_ticked_but_a_hook_left_there_can_be_unticked() {
        let at = wireplumber_hook_rect(shown_pane()).left_center() + vec2(5.0, 0.0);
        let unavailable = with_hook(false, false, WirePlumberRestart::NotNeeded);
        assert_eq!(click_settings(&unavailable, at), []);
        assert!(experimental_texts(&unavailable).contains(&WIREPLUMBER_TOO_OLD.to_owned()));
        let left_there = with_hook(false, true, WirePlumberRestart::NotNeeded);
        assert_eq!(
            click_settings(&left_there, at),
            [SettingsAction::SetWirePlumberHook(false)]
        );
    }

    #[test]
    fn restart_wireplumber_is_offered_only_while_a_restart_is_due() {
        let button = |state: &SettingsState| {
            experimental_texts(state).contains(&RESTART_WIREPLUMBER.to_owned())
        };
        for (restart, line, offered) in [
            (WirePlumberRestart::NotNeeded, WIREPLUMBER_HOOK_HINT, false),
            (WirePlumberRestart::Due, WIREPLUMBER_RESTART_DUE, true),
            (
                WirePlumberRestart::Failed,
                WIREPLUMBER_RESTART_FAILED,
                false,
            ),
        ] {
            let state = with_hook(true, true, restart);
            assert_eq!(button(&state), offered, "{restart:?}");
            let texts = experimental_texts(&state);
            // Wrapped: each of the line's words is drawn.
            let drawn = texts.join(" ");
            assert!(
                line.split_whitespace().all(|word| drawn.contains(word)),
                "{restart:?}: {texts:?}"
            );
        }
        let due = with_hook(true, false, WirePlumberRestart::Due);
        let ctx = test_context();
        let label = RESTART_WIREPLUMBER;
        let mut width = 0.0;
        frame(&ctx, |ui| {
            width = ui
                .painter()
                .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
                .size()
                .x;
        });
        let at = restart_wireplumber_rect(shown_pane(), reset_button_size(label, width)).center();
        assert_eq!(
            click_settings(&due, at),
            [SettingsAction::RestartWirePlumber]
        );
    }

    #[test]
    fn every_language_fits_the_hooks_box_its_lines_and_its_button() {
        let ctx = test_context();
        let pane = pane_rect(content());
        let box_room = wireplumber_hook_rect(pane).width() - TICK_BOX_SIDE - TICK_BOX_GAP;
        let line = wireplumber_line_rect(pane);
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            problems.extend(wider_than(ui, WIREPLUMBER_HOOK, &normal_font(), box_room));
            for key in [
                WIREPLUMBER_HOOK_HINT,
                WIREPLUMBER_TOO_OLD,
                WIREPLUMBER_RESTART_DUE,
                WIREPLUMBER_RESTART_FAILED,
            ] {
                for (code, text) in every_translation(key) {
                    let size = ui
                        .painter()
                        .layout(
                            text.clone(),
                            small_font(),
                            Color32::PLACEHOLDER,
                            line.width(),
                        )
                        .size();
                    if size.y > line.height() || size.x > line.width() {
                        problems.push(format!("{code}: {text:?} is {size:?} in {:?}", line.size()));
                    }
                }
            }
            for (code, text) in every_translation(RESTART_WIREPLUMBER) {
                let used = ui
                    .painter()
                    .layout_no_wrap(text.clone(), normal_font(), Color32::PLACEHOLDER)
                    .size()
                    .x;
                if reset_button_size(&text, used).y > audio::RESET_LINE_HEIGHT {
                    problems.push(format!("{code}: {text:?} wraps"));
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    // ---- Microphone processing (Windows in 1.0) ---------------------------------------------

    /// Windows as 1.0 was: the microphone not shown by default, the switch offered.
    const WINDOWS_1_0: Platform = Platform {
        microphone_by_default: false,
        ..Platform::WINDOWS
    };

    fn windows_experimental(allowed: bool) -> SettingsState {
        let mut state = experimental_state(WindowsParity::Off);
        state.platform = WINDOWS_1_0;
        state.settings.windows_microphone = allowed;
        state
    }

    #[test]
    fn microphone_processing_and_its_warning_are_windows_own_and_the_warning_is_always_there() {
        // The only platform that ever offered the box has no WirePlumber, whose place it takes.
        const { assert!(!WINDOWS_1_0.microphone_by_default && !Platform::WINDOWS.wireplumber) };
        for allowed in [false, true] {
            let drawn = experimental_texts(&windows_experimental(allowed)).join(" ");
            assert!(drawn.contains(MICROPHONE_PROCESSING), "{drawn}");
            assert!(
                MICROPHONE_PROCESSING_WARNING
                    .split_whitespace()
                    .all(|word| drawn.contains(word)),
                "{allowed}: {drawn}"
            );
        }
        let linux = experimental_texts(&experimental_state(WindowsParity::Off)).join(" ");
        assert!(!linux.contains(MICROPHONE_PROCESSING), "{linux}");
        assert!(!linux.contains("VB-CABLE"), "{linux}");
    }

    #[test]
    fn the_switch_is_drawn_exactly_where_the_microphone_is_not_shown_by_default() {
        // Since 1.1.0 neither platform draws it; a platform whose microphone is not an ordinary
        // feature would, whatever its echo canceller.
        for (platform, drawn) in [
            (Platform::WINDOWS, false),
            (Platform::LINUX, false),
            (WINDOWS_1_0, true),
            (
                Platform {
                    echo_cancel: false,
                    ..WINDOWS_1_0
                },
                true,
            ),
            (
                Platform {
                    microphone_by_default: false,
                    ..Platform::LINUX
                },
                true,
            ),
            (
                Platform {
                    echo_cancel: false,
                    ..Platform::WINDOWS
                },
                false,
            ),
        ] {
            for allowed in [false, true] {
                let mut state = experimental_state(WindowsParity::Off);
                state.platform = platform;
                state.settings.windows_microphone = allowed;
                let texts = experimental_texts(&state).join(" ");
                assert_eq!(
                    texts.contains(MICROPHONE_PROCESSING),
                    drawn,
                    "{platform:?} {allowed}: {texts}"
                );
                // The warning under the switch is what names the cable: the sound mode's panel
                // (item 3.5) names VB-CABLE too, on every platform that has it, so the warning
                // is looked for whole.
                assert_eq!(
                    texts.contains(MICROPHONE_PROCESSING_WARNING),
                    drawn,
                    "{platform:?}: {texts}"
                );
            }
        }
        // And the pane keeps what it has without it: the parity slider, on Windows as on Linux.
        let mut windows = experimental_state(WindowsParity::Off);
        windows.platform = Platform::WINDOWS;
        assert!(SettingsTab::Experimental.shown(Platform::WINDOWS, &windows.settings));
        let texts = experimental_texts(&windows).join(" ");
        assert!(texts.contains(LIKE_ORIGINAL_TITLE), "{texts}");
    }

    #[test]
    fn ticking_microphone_processing_allows_the_microphone_and_unticking_hides_it() {
        let pane = shown_pane();
        let box_rect = microphone_processing_rect(pane);
        let warning = microphone_warning_rect(pane);
        assert!(parity_hint_rect(pane).bottom() < box_rect.top());
        assert!(box_rect.bottom() <= warning.top() && warning.bottom() <= pane.bottom());
        let at = box_rect.left_center() + vec2(5.0, 0.0);
        assert_eq!(
            click_settings(&windows_experimental(false), at),
            [SettingsAction::SetWindowsMicrophone(true)]
        );
        assert_eq!(
            click_settings(&windows_experimental(true), at),
            [SettingsAction::SetWindowsMicrophone(false)]
        );
    }

    #[test]
    fn every_language_fits_microphone_processing_and_its_warning() {
        let ctx = test_context();
        let pane = pane_rect(content());
        let box_room = microphone_processing_rect(pane).width() - TICK_BOX_SIDE - TICK_BOX_GAP;
        let warning = microphone_warning_rect(pane);
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            problems.extend(wider_than(
                ui,
                MICROPHONE_PROCESSING,
                &normal_font(),
                box_room,
            ));
            for (code, text) in every_translation(MICROPHONE_PROCESSING_WARNING) {
                let size = ui
                    .painter()
                    .layout(
                        text.clone(),
                        small_font(),
                        Color32::PLACEHOLDER,
                        warning.width(),
                    )
                    .size();
                if size.y > warning.height() || size.x > warning.width() {
                    problems.push(format!(
                        "{code}: {text:?} is {size:?} in {:?}",
                        warning.size()
                    ));
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_language_fits_calibrate_beside_level_and_beside_the_audio_panes_title() {
        use crossfx_core::i18n::{Catalogue, LANGUAGES};
        let ctx = test_context();
        let pane = pane_rect(content());
        let row = output_layout(pane, false).button;
        let title = pane_title_rect(pane);
        let height = general::FONT_BUTTON_HEIGHT;
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            let width = |text: &str| {
                ui.painter()
                    .layout_no_wrap(text.to_owned(), normal_font(), Color32::PLACEHOLDER)
                    .size()
                    .x
            };
            for language in &LANGUAGES {
                let table = Catalogue::for_language(language);
                let say = |key: &str| table.get(key).unwrap_or(key).to_owned();
                let calibrate = width(&say(CALIBRATE)) + height;
                // Windows: the widest of what the row's left button can say, and the gap.
                let level = [LEVEL_BUTTON, STOP_LEVELLING_BUTTON, OPEN_WINDOWS_SETTINGS]
                    .into_iter()
                    .map(|key| width(&say(key)) + height)
                    .fold(0.0_f32, f32::max);
                // Readable: never squeezed below the smallest a button's label is set at.
                let room = row.width() - level - 2.0 * general::FONT_LINE_GAP;
                if room < calibrate * super::super::MIN_BUTTON_FIT_SCALE {
                    problems.push(format!(
                        "{}: level {level:.1} and calibrate {calibrate:.1} in {:.1}",
                        language.code,
                        row.width()
                    ));
                }
                // Linux: the title row, the pane's heading at its left.
                let heading = width(&say(OUTPUT_PREFERENCE_TITLE));
                let button = calibrate.max(width(&say(CALIBRATE)) + TITLE_HEIGHT);
                if heading + button > title.width() {
                    problems.push(format!(
                        "{}: the title {heading:.1} and calibrate {button:.1} in {:.1}",
                        language.code,
                        title.width()
                    ));
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_language_fits_the_echo_reference_and_the_windows_cancellers_status_lines() {
        use crossfx_core::i18n::{Catalogue, LANGUAGES};
        let ctx = test_context();
        let pane = pane_rect(content());
        let caption = echo_reference_label_rect(pane).width();
        // The combo's text, short of its arrow.
        let combo = echo_reference_combo_rect(pane).width() - 30.0;
        let status = echo_status_rect(pane).width();
        let mut problems = Vec::new();
        frame(&ctx, |ui| {
            problems.extend(wider_than(ui, ECHO_REFERENCE, &normal_font(), caption));
            problems.extend(wider_than(ui, AUTOMATIC, &normal_font(), combo));
            for choice in EchoListening::ALL {
                problems.extend(wider_than(ui, choice.label(), &normal_font(), combo));
            }
            // The checkbox's caption, short of the combo beside it.
            let caption = echo_listening_combo_rect(pane).left()
                - microphone::LABEL_GAP / 2.0
                - echo_toggle_rect_on(pane, Platform::WINDOWS).left()
                - TICK_BOX_SIDE
                - TICK_BOX_GAP;
            problems.extend(wider_than(ui, ECHO_CANCELLATION, &normal_font(), caption));
            // The status lines as the pane prints them, each language's words together.
            for language in &LANGUAGES {
                let table = Catalogue::for_language(language);
                let say = |key: &str| table.get(key).unwrap_or(key).to_owned();
                let reasons = [
                    say(crate::state::NO_ECHO_REFERENCE).replacen("%s", &say(ECHO_REFERENCE), 1),
                    say("the speakers are in use by another application"),
                ];
                for reason in reasons {
                    let text = format!("{} · {reason}", say("unavailable"));
                    let used = ui
                        .painter()
                        .layout_no_wrap(text.clone(), small_font(), Color32::PLACEHOLDER)
                        .size()
                        .x;
                    if used > status {
                        problems.push(format!(
                            "{}: {text:?} is {used:.1} in {status:.1}",
                            language.code
                        ));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_pane_shows_the_chosen_positions_hint_and_draws_in_both_palettes() {
        for level in WindowsParity::SLIDER_LEVELS {
            let state = experimental_state(level);
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let mut window = Window::new(mode);
                let (actions, shapes) = window.frame(&state, Vec::new());
                assert_eq!(actions, [], "{level:?}");
                let texts: Vec<String> = crate::views::testing::texts(&shapes)
                    .into_iter()
                    .map(|(text, _, _)| text)
                    .collect();
                assert!(
                    texts.iter().any(|text| text == level.hint()),
                    "{level:?}: {texts:?}"
                );
                assert!(
                    texts.iter().any(|text| text == LIKE_ORIGINAL_TITLE),
                    "{texts:?}"
                );
            }
        }
    }

    // ---- the platform and the interface font ---------------------------------------------------

    /// Every line of text a frame painted.
    fn painted(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        crate::views::testing::texts(shapes)
            .into_iter()
            .map(|(text, _, _)| text)
            .collect()
    }

    #[test]
    fn every_platform_has_every_tab_and_its_nav_leaves_no_gap() {
        // Since 1.2 Windows has the Applications tab too (item 3.6, design S §6).
        let defaults = Settings::default();
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            for tab in SettingsTab::ALL {
                assert!(tab.offered_on(platform), "{tab:?} on {platform:?}");
                assert_eq!(tab.row(platform, &defaults), tab.index(), "{tab:?}");
            }
        }
        assert!(SettingsTab::Applications.offered_on(Platform::WINDOWS));
        let allowed = Settings {
            windows_microphone: true,
            ..Settings::default()
        };
        let rows: Vec<usize> = SettingsTab::ALL
            .into_iter()
            .filter(|tab| tab.shown(Platform::WINDOWS, &allowed))
            .map(|tab| tab.row(Platform::WINDOWS, &allowed))
            .collect();
        assert_eq!(rows, (0..SettingsTab::ALL.len()).collect::<Vec<_>>());

        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let state = SettingsState {
                tab: SettingsTab::Applications,
                platform,
                ..linux()
            };
            let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
            let texts = painted(&shapes);
            assert!(texts.iter().any(|text| text == "Applications"), "{texts:?}");
            assert!(
                !texts.iter().any(|text| text == OUTPUT_PREFERENCE_TITLE),
                "{texts:?}"
            );
        }
    }

    #[test]
    fn the_microphone_tab_is_shown_on_both_and_hidden_only_where_it_is_not_by_default() {
        // Since 1.1.0 the microphone is an ordinary feature on Windows as on Linux.
        let defaults = Settings::default();
        assert!(SettingsTab::Microphone.shown(Platform::WINDOWS, &defaults));
        assert!(SettingsTab::Microphone.shown(Platform::LINUX, &defaults));
        // Where it is not shown by default (Windows in 1.0), the tab waits for "Microphone
        // processing", with no gap where it was: Experimental moves up to Microphone's row.
        let windows_1_0 = Platform {
            microphone_by_default: false,
            ..Platform::WINDOWS
        };
        assert!(!SettingsTab::Microphone.shown(windows_1_0, &defaults));
        let rows: Vec<usize> = SettingsTab::ALL
            .into_iter()
            .filter(|tab| tab.shown(windows_1_0, &defaults))
            .map(|tab| tab.row(windows_1_0, &defaults))
            .collect();
        assert_eq!(rows, (0..SettingsTab::ALL.len() - 1).collect::<Vec<_>>());

        // Asked for anyway — the tray's microphone item, a remembered tab — the hidden pane shows
        // the first one instead, and its tab is drawn nowhere; ticked, it is back.
        for (platform, allowed, shown) in [
            (Platform::WINDOWS, false, true),
            (Platform::WINDOWS, true, true),
            (windows_1_0, false, false),
            (windows_1_0, true, true),
            (Platform::LINUX, false, true),
        ] {
            let mut state = SettingsState {
                tab: SettingsTab::Microphone,
                platform,
                ..linux()
            };
            state.settings.windows_microphone = allowed;
            let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
            let texts = painted(&shapes);
            assert_eq!(
                texts.iter().any(|text| text == "Microphone"),
                shown,
                "{platform:?} {allowed}: {texts:?}"
            );
            assert_eq!(
                texts.iter().any(|text| text == OUTPUT_PREFERENCE_TITLE),
                !shown,
                "{platform:?} {allowed}: {texts:?}"
            );
        }
    }

    #[test]
    fn both_platforms_name_the_mode_after_the_original_fxsound_llc_and_linux_keeps_d_bus() {
        // One name and one set of lines on Linux and on Windows: CrossFX has a Windows build of
        // its own, so a name or a line that said "Windows" would not say which program it means.
        assert_eq!(parity_title(), LIKE_ORIGINAL_TITLE);
        for level in WindowsParity::ALL {
            let hint = parity_hint(level);
            assert_eq!(hint, level.hint());
            assert!(
                !hint.contains("Windows") && !hint.contains("Linux"),
                "{hint}"
            );
        }
        // What no level takes away names D-Bus only where there is a D-Bus to keep.
        assert!(LIKE_ORIGINAL_TIP_DBUS.contains("D-Bus") && !LIKE_ORIGINAL_TIP.contains("D-Bus"));

        // Drawn: the same heading and hint on both, the platform's own tip over the slider, and
        // WirePlumber's hook only where there is one.
        let over = parity_slider_rect(shown_pane()).center();
        for (platform, tip, hook) in [
            (Platform::LINUX, LIKE_ORIGINAL_TIP_DBUS, true),
            (Platform::WINDOWS, LIKE_ORIGINAL_TIP, false),
        ] {
            let state = SettingsState {
                platform,
                ..experimental_state(WindowsParity::Off)
            };
            let mut window = Window::new(ThemeMode::Dark);
            window.ctx.all_styles_mut(|style| {
                style.interaction.tooltip_delay = 0.0;
                style.interaction.show_tooltips_only_when_still = false;
            });
            // A frame to hover, one to lay the tip out, one that paints it.
            window.frame(&state, vec![egui::Event::PointerMoved(over)]);
            window.frame(&state, Vec::new());
            let (_, shapes) = window.frame(&state, Vec::new());
            let texts = painted(&shapes);
            assert!(
                texts.iter().any(|text| text == LIKE_ORIGINAL_TITLE),
                "{texts:?}"
            );
            assert!(
                texts.contains(&parity_hint(WindowsParity::Off)),
                "{texts:?}"
            );
            assert!(
                texts.iter().any(|text| text.contains(tip)),
                "{platform:?}: {texts:?}"
            );
            assert_eq!(
                texts.iter().any(|text| text.contains("D-Bus")),
                platform.dbus,
                "{texts:?}"
            );
            assert_eq!(
                texts.iter().any(|text| text == WIREPLUMBER_HOOK),
                hook,
                "{texts:?}"
            );
        }
    }

    #[test]
    fn windows_has_its_echo_canceller_and_the_echo_reference_under_it_and_the_button_follows() {
        let pane = pane_rect(content());
        let size = vec2(200.0, 30.0);
        let on_linux = calibrate_button_rect_on(pane, size, Platform::LINUX);
        assert_eq!(on_linux, calibrate_button_rect(pane, size));
        // Windows: the reference's row under the status line, the button a compact gap under that.
        let row = echo_reference_row_rect(pane);
        let status = echo_status_rect_on(pane, Platform::WINDOWS);
        assert!((row.top() - status.bottom()).abs() < 1e-4);
        assert!((row.left() - status.left()).abs() < 1e-4);
        let pc_status = pc_sound_status_rect_on(pane, Platform::WINDOWS);
        let pc_toggle = pc_sound_toggle_rect_on(pane, Platform::WINDOWS);
        assert!((pc_toggle.top() - row.bottom() - microphone_gap(Platform::WINDOWS)).abs() < 1e-4);
        assert!((pc_status.top() - pc_toggle.bottom()).abs() < 1e-4);
        let on_windows = calibrate_button_rect_on(pane, size, Platform::WINDOWS);
        assert!(
            (on_windows.top() - pc_status.bottom() - microphone_gap(Platform::WINDOWS)).abs()
                < 1e-4,
            "{on_windows:?} {pc_status:?}"
        );
        assert!((on_windows.left() - on_linux.left()).abs() < 1e-4);
        // The combo in the steppers' column, the caption beside it.
        let combo = echo_reference_combo_rect(pane);
        let stepper = microphone_stepper_rect(pane, 0);
        assert!((combo.left() - stepper.left()).abs() < 1e-4, "{combo:?}");
        assert!((combo.right() - stepper.right()).abs() < 1e-4, "{combo:?}");
        assert!(echo_reference_label_rect(pane).right() < combo.left());
        // A platform with no canceller has the button in the checkbox's place.
        let none = Platform {
            echo_cancel: false,
            echo_reference: false,
            pc_sound_mic: false,
            ..Platform::WINDOWS
        };
        let in_its_place = calibrate_button_rect_on(pane, size, none);
        assert!(in_its_place.top() < on_linux.top(), "{in_its_place:?}");
        let last = microphone_row_rect(pane, microphone::STEPPER_ROWS - 1);
        assert!(in_its_place.top() >= last.bottom());

        for (platform, echo, reference) in [
            (Platform::LINUX, true, false),
            (Platform::WINDOWS, true, true),
            (none, false, false),
        ] {
            let state = SettingsState {
                tab: SettingsTab::Microphone,
                platform,
                has_microphone: true,
                ..linux()
            };
            let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
            let texts = painted(&shapes);
            assert_eq!(
                texts.iter().any(|text| text == ECHO_CANCELLATION),
                echo,
                "{platform:?}: {texts:?}"
            );
            assert_eq!(
                texts.iter().any(|text| text == ECHO_REFERENCE),
                reference,
                "{platform:?}: {texts:?}"
            );
            assert_eq!(
                texts.iter().any(|text| text == AUTOMATIC),
                reference,
                "{platform:?}: {texts:?}"
            );
            assert_eq!(
                texts.iter().any(|text| text == PC_SOUND_MIC),
                platform.pc_sound_mic,
                "{platform:?}: {texts:?}"
            );
            assert!(
                texts.iter().any(|text| text == CALIBRATE_MICROPHONE),
                "{texts:?}"
            );
        }
    }

    #[test]
    fn the_microphones_list_keeps_four_whole_rows_under_the_echo_reference_too() {
        // The owner's answer of 2026-11-23, «Вернуть четыре строки»: four rows on Windows too,
        // under its «Источник эха» row and the PC-sound checkbox (1.2), for every width a
        // one-line button can have.
        let pane = pane_rect(content());
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            for width in [audio::RESET_MIN_WIDTH, audio::RESET_MAX_WIDTH] {
                let button =
                    calibrate_button_rect_on(pane, vec2(width, audio::RESET_LINE_HEIGHT), platform);
                let list = input_preference_list_rect_on(pane, button, platform);
                let fit = list.shrink(microphone::PREFERENCE_INSET).height()
                    / microphone_preference_row_height(platform);
                assert!((fit - 4.0).abs() < 1e-4, "{platform:?}: {fit} rows");
                assert!(list.bottom() <= pane.bottom() - microphone::BOTTOM_MARGIN + 1e-3);
            }
        }
    }

    #[test]
    fn linux_keeps_its_microphone_pane_and_windows_sets_its_own_five_points_apart() {
        let pane = pane_rect(content());
        // Linux: every rectangle as it always was (the plain functions are Linux's, pinned by
        // `the_microphone_pane_lays_out_on_the_other_panes_grid`).
        assert!((microphone_gap(Platform::LINUX) - 10.0).abs() < 1e-6);
        let button = calibrate_button_rect(pane, vec2(220.0, 24.0));
        assert_eq!(
            calibrate_button_rect_on(pane, button.size(), Platform::LINUX),
            button
        );
        for index in 0..microphone::STEPPER_ROWS {
            assert_eq!(
                microphone_row_rect_on(pane, index, Platform::LINUX),
                microphone_row_rect(pane, index)
            );
            assert_eq!(
                microphone_label_rect_on(pane, index, Platform::LINUX),
                microphone_label_rect(pane, index)
            );
            assert_eq!(
                microphone_stepper_rect_on(pane, index, Platform::LINUX),
                microphone_stepper_rect(pane, index)
            );
        }
        assert_eq!(
            echo_toggle_rect_on(pane, Platform::LINUX),
            echo_toggle_rect(pane)
        );
        assert_eq!(
            echo_status_rect_on(pane, Platform::LINUX),
            echo_status_rect(pane)
        );
        assert_eq!(
            calibration_record_rect_on(pane, button, Platform::LINUX),
            calibration_record_rect(pane, button)
        );
        assert_eq!(
            input_preference_title_rect_on(pane, button, Platform::LINUX),
            input_preference_title_rect(pane, button)
        );
        assert_eq!(
            input_preference_list_rect_on(pane, button, Platform::LINUX),
            input_preference_list_rect(pane, button)
        );

        // Windows: two points apart, a second checkbox and its status line under the echo
        // reference, rows of the list 30 points tall so four still fit.
        let windows = Platform::WINDOWS;
        assert!((microphone_gap(windows) - microphone::PC_GAP).abs() < 1e-6);
        assert!(
            (microphone_gap(Platform {
                pc_sound_mic: false,
                ..Platform::WINDOWS
            }) - microphone::COMPACT_GAP)
                .abs()
                < 1e-6
        );
        for (index, top) in [(0, 50.0), (1, 82.0), (2, 114.0), (3, 146.0)] {
            let row = local(pane, microphone_row_rect_on(pane, index, windows));
            assert!((row.min - pos2(20.0, top)).length() < 1e-4, "{row:?}");
            assert!((row.size() - vec2(407.0, 30.0)).length() < 1e-4);
        }
        let at = |rect: Rect| local(pane, rect).min;
        assert!((at(echo_toggle_rect_on(pane, windows)) - pos2(20.0, 178.0)).length() < 1e-4);
        assert!((at(echo_status_rect_on(pane, windows)) - pos2(48.0, 208.0)).length() < 1e-4);
        assert!((at(echo_reference_row_rect(pane)) - pos2(48.0, 226.0)).length() < 1e-4);
        assert!((at(pc_sound_toggle_rect_on(pane, windows)) - pos2(20.0, 258.0)).length() < 1e-4);
        assert!((at(pc_sound_status_rect_on(pane, windows)) - pos2(48.0, 282.0)).length() < 1e-4);
        let button = calibrate_button_rect_on(pane, vec2(220.0, 24.0), windows);
        assert!(
            (at(button) - pos2(20.0, 302.0)).length() < 1e-4,
            "{button:?}"
        );
        let record = calibration_record_rect_on(pane, button, windows);
        assert!(
            (at(record) - pos2(20.0, 328.0)).length() < 1e-4,
            "{record:?}"
        );
        let heading = input_preference_title_rect_on(pane, button, windows);
        assert!(
            (at(heading) - pos2(20.0, 348.0)).length() < 1e-4,
            "{heading:?}"
        );
        let list = local(pane, input_preference_list_rect_on(pane, button, windows));
        assert!((list.min - pos2(20.0, 364.0)).length() < 1e-4, "{list:?}");
        assert!(
            (list.size() - vec2(397.0, 4.0 * 30.0 + 10.0)).length() < 1e-4,
            "{list:?}"
        );
        // At least eight points to spare above the bottom margin (the taller nine-tab window
        // leaves the pane more room below the same top-anchored grid).
        assert!(
            pane.height() - microphone::BOTTOM_MARGIN - list.bottom() >= 8.0 - 1e-3,
            "{list:?} in {pane:?}"
        );
    }

    #[test]
    fn the_fourth_microphone_of_the_windows_list_is_drawn_and_answers_its_arrows() {
        // Five microphones on Windows: the fourth row is in view, under the second checkbox and
        // its status line, and its arrows move it; the fifth scrolls.
        let row_height = microphone_preference_row_height(Platform::WINDOWS);
        let row = |index: usize| DevicePriority {
            id: format!("{{0.0.1.00000000}}.{{mic-{index}}}"),
            name: format!("Microphone {index}"),
            preset: None,
            connected: index == 0,
            present: true,
        };
        let state = SettingsState {
            platform: Platform::WINDOWS,
            microphones: (0..5).map(row).collect(),
            ..microphone_state()
        };
        let pane = shown_pane();
        let button = calibrate_button_rect_on(pane, vec2(220.0, 24.0), Platform::WINDOWS);
        let list = input_preference_list_rect_on(pane, button, Platform::WINDOWS)
            .shrink(microphone::PREFERENCE_INSET);
        let at = |index: usize| {
            Rect::from_min_size(
                pos2(list.left(), list.top() + index as f32 * row_height),
                vec2(list.width(), row_height),
            )
        };
        assert!(list.contains_rect(at(3)), "{list:?}");
        assert!(!list.contains_rect(at(4)), "the fifth scrolls");
        assert!(pc_sound_status_rect_on(pane, Platform::WINDOWS).bottom() <= list.top());
        assert_eq!(
            click_settings(&state, down_button_rect(at(3), 3, 5).center()),
            [SettingsAction::MoveMicrophoneDown(3)]
        );
        assert_eq!(
            click_settings(&state, up_button_rect(at(3), 3, 5).center()),
            [SettingsAction::MoveMicrophoneUp(3)]
        );
        // The fourth row's number and name are drawn with the rest (the list numbers its rows).
        let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
        assert!(
            painted(&shapes)
                .iter()
                .any(|text| text == "4. Microphone 3")
        );
    }

    fn echo_reference_state() -> SettingsState {
        let mut state = SettingsState {
            tab: SettingsTab::Microphone,
            platform: Platform::WINDOWS,
            has_microphone: true,
            echo_references: vec![
                EchoReferenceChoice {
                    id: "{0.0.0.00000000}.{speakers}".into(),
                    label: "Speakers (Realtek)".into(),
                },
                EchoReferenceChoice {
                    id: "{0.0.0.00000000}.{headphones}".into(),
                    label: "Headphones".into(),
                },
            ],
            ..linux()
        };
        state.settings.echo_cancel = true;
        state
    }

    #[test]
    fn what_the_user_listens_on_is_picked_beside_the_checkbox() {
        let mut state = echo_reference_state();
        let combo = echo_listening_combo_rect(shown_pane());
        for choice in [EchoListening::Headphones, EchoListening::Speakers] {
            assert_eq!(
                Window::new(ThemeMode::Dark).pick(&state, combo, choice.label()),
                [SettingsAction::SetEchoListening(choice)]
            );
        }
        state.settings.echo_cancel = false;
        assert_eq!(click_settings(&state, combo.center()), [], "greyed out");
        // Linux has no such choice, and its checkbox the whole row.
        state.platform = Platform::LINUX;
        let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
        assert!(!painted(&shapes).iter().any(|text| text == AUTOMATIC));
    }

    #[test]
    fn the_echo_reference_offers_automatic_first_and_picks_by_the_devices_id() {
        let mut state = echo_reference_state();
        let (items, selected) = state.echo_reference_items();
        assert_eq!(items, ["Automatic", "Speakers (Realtek)", "Headphones"]);
        assert_eq!(selected, Some(0), "no pick is Automatic");
        state.settings.echo_reference = Some("{0.0.0.00000000}.{headphones}".into());
        assert_eq!(state.echo_reference_items().1, Some(2));
        // A pick that is not listed now selects nothing; the closed box shows what was saved.
        state.settings.echo_reference = Some("{gone}".into());
        assert_eq!(state.echo_reference_items().1, None);
        let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
        assert!(painted(&shapes).iter().any(|t| t == "{gone}"));

        // Opened, a row is a pick by its ID, the first one Automatic.
        let combo = echo_reference_combo_rect(shown_pane());
        state.settings.echo_reference = None;
        assert_eq!(
            Window::new(ThemeMode::Dark).pick(&state, combo, "Headphones"),
            [SettingsAction::SetEchoReference(Some(
                "{0.0.0.00000000}.{headphones}".into()
            ))]
        );
        state.settings.echo_reference = Some("{0.0.0.00000000}.{headphones}".into());
        assert_eq!(
            Window::new(ThemeMode::Dark).pick(&state, combo, AUTOMATIC),
            [SettingsAction::SetEchoReference(None)]
        );
        // Picking what it shows asks for nothing.
        assert!(
            Window::new(ThemeMode::Dark)
                .pick(&state, combo, "Headphones")
                .is_empty()
        );
    }

    #[test]
    fn the_echo_reference_is_greyed_out_while_echo_cancellation_is_off() {
        let mut state = echo_reference_state();
        state.settings.echo_cancel = false;
        let combo = echo_reference_combo_rect(shown_pane());
        let mut window = Window::new(ThemeMode::Dark);
        assert!(window.click(&state, combo.center()).is_empty());
        // Nothing opened: "Headphones" is painted nowhere.
        let (_, shapes) = window.frame(&state, Vec::new());
        assert!(!painted(&shapes).iter().any(|t| t == "Headphones"));
    }

    #[test]
    fn the_lines_under_the_interface_font_say_what_there_is_to_say() {
        use InterfaceFont::{Gilroy, Manrope};
        let state = |font, gilroy, lacks_letters, level| {
            let mut state = SettingsState {
                tab: SettingsTab::General,
                ..linux()
            };
            state.settings.interface_font = font;
            state.settings.windows_parity = level;
            state.font = FontPane {
                gilroy,
                lacks_letters,
                message: None,
            };
            state
        };
        let text = |text: &str| FontLine::Text {
            text: text.to_owned(),
            note: false,
        };
        let note = FontLine::Text {
            text: GILROY_LICENCE.to_owned(),
            note: true,
        };
        let off = WindowsParity::Off;
        // Manrope as it is: nothing to say, whatever was found.
        assert!(font_lines(&state(Manrope, GilroyFound::None, false, off)).is_empty());
        assert!(font_lines(&state(Manrope, GilroyFound::Whole, false, off)).is_empty());
        // Gilroy chosen and not all there: what it is, the two buttons, whose files they are.
        assert_eq!(
            font_lines(&state(Gilroy, GilroyFound::None, false, off)),
            [text(GILROY_EXPLAINED), FontLine::Buttons, note.clone()]
        );
        assert_eq!(
            font_lines(&state(Gilroy, GilroyFound::Incomplete, false, off)),
            [text(GILROY_INCOMPLETE), FontLine::Buttons, note.clone()]
        );
        // Found: the note; found without the language's letters, why the window is in Manrope.
        assert_eq!(
            font_lines(&state(Gilroy, GilroyFound::Whole, false, off)),
            std::slice::from_ref(&note)
        );
        assert_eq!(
            font_lines(&state(Gilroy, GilroyFound::Whole, true, off)),
            [text(GILROY_LACKS_LETTERS), note]
        );
        // The original look sets the window in a Gilroy that is there, and the pane says so.
        assert_eq!(
            font_lines(&state(
                Manrope,
                GilroyFound::Whole,
                false,
                WindowsParity::Interface
            )),
            [text(&i18n::tr_args(
                ORIGINAL_LOOK_USES_GILROY,
                &[LIKE_ORIGINAL_TITLE]
            ))]
        );
        // And what the last action came to, last.
        let mut left_out = state(Gilroy, GilroyFound::None, false, off);
        left_out.font.message = Some(FontMessage::LeftOut(vec![
            "Gilroy-Light.ttf".to_owned(),
            "notes.txt".to_owned(),
        ]));
        assert_eq!(
            font_lines(&left_out).last(),
            Some(&text(&i18n::tr_args(
                GILROY_LEFT_OUT,
                &["Gilroy-Light.ttf, notes.txt"]
            )))
        );
    }

    #[test]
    fn the_font_option_steps_to_the_other_face_and_gilroys_buttons_ask_for_theirs() {
        let mut state = SettingsState {
            tab: SettingsTab::General,
            ..linux()
        };
        let stepper = font_stepper_rect(pane_rect(content()));
        // The › arrow, as `stepper` places it.
        let next = pos2(stepper.right() - 17.0, stepper.top() + 15.0);
        assert_eq!(
            Window::new(ThemeMode::Dark).click(&state, next),
            [SettingsAction::Font(FontAction::Choose(
                InterfaceFont::Gilroy
            ))]
        );
        state.settings.interface_font = InterfaceFont::Gilroy;
        assert_eq!(
            Window::new(ThemeMode::Dark).click(&state, next),
            [SettingsAction::Font(FontAction::Choose(
                InterfaceFont::Manrope
            ))]
        );

        // Chosen and not found: the two buttons, on both platforms, each asking for its own.
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            state.platform = platform;
            let mut window = Window::new(ThemeMode::Dark);
            let (_, shapes) = window.frame(&state, Vec::new());
            let at = |label: &str| {
                crate::views::testing::texts(&shapes)
                    .into_iter()
                    .find(|(text, _, _)| text == label)
                    .map(|(_, rect, _)| rect.center())
                    .unwrap_or_else(|| panic!("{label} is not drawn"))
            };
            let (buy, add) = (at(BUY_GILROY), at(ADD_GILROY_FILES));
            assert_eq!(
                window.click(&state, buy),
                [SettingsAction::Font(FontAction::Buy)]
            );
            assert_eq!(
                window.click(&state, add),
                [SettingsAction::Font(FontAction::AddFiles)]
            );
        }
        // Found, there is nothing to buy or add.
        state.font.gilroy = GilroyFound::Whole;
        let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
        let texts = painted(&shapes);
        assert!(
            !texts
                .iter()
                .any(|text| text == BUY_GILROY || text == ADD_GILROY_FILES),
            "{texts:?}"
        );
        assert!(texts.iter().any(|text| text == GILROY_LICENCE), "{texts:?}");
    }

    #[test]
    fn the_designers_store_is_the_page_buy_gilroy_opens() {
        assert_eq!(
            GILROY_STORE,
            "https://www.myfonts.com/collections/gilroy-font-radomir-tinkov"
        );
    }

    #[test]
    fn a_low_output_is_said_under_the_device_list_with_level_beside_it() {
        let text = "It is quieter than Windows shows: Speakers is at 20%.";
        let mut state = SettingsState {
            platform: Platform::WINDOWS,
            quiet_output: Some(QuietOutputRow {
                text: text.to_owned(),
                level: Some("id".to_owned()),
                kept: false,
                by_hand: false,
                apo: false,
            }),
            ..SettingsState::default()
        };
        for missing in [false, true] {
            state.cable_missing = missing;
            let layout = output_layout(pane_rect(content()), missing);
            let mut window = Window::new(ThemeMode::Dark);
            let (_, shapes) = window.frame(&state, Vec::new());
            let found = crate::views::testing::texts(&shapes);
            let at = |label: &str| found.iter().find(|(text, ..)| text == label).map(|t| t.1);
            let (said, button) = (at(text).expect("said"), at(LEVEL_BUTTON).expect("offered"));
            assert!(layout.text.contains_rect(said) && layout.button.contains_rect(button));
            assert_eq!(
                window.click(&state, button.center()),
                [SettingsAction::LevelOutput("id".to_owned())]
            );
        }
        // A device CrossFX cannot level: Windows' settings instead.
        if let Some(quiet) = state.quiet_output.as_mut() {
            quiet.by_hand = true;
        }
        let mut window = Window::new(ThemeMode::Dark);
        let (_, shapes) = window.frame(&state, Vec::new());
        let found = crate::views::testing::texts(&shapes);
        assert!(!found.iter().any(|(text, ..)| text == LEVEL_BUTTON));
        let button = found
            .iter()
            .find(|(text, ..)| text == OPEN_WINDOWS_SETTINGS)
            .expect("offered");
        assert_eq!(
            window.click(&state, button.1.center()),
            [SettingsAction::OpenWindowsSettings(
                "id".to_owned(),
                DeviceDirection::Output
            )]
        );
        // A levelled one: "Stop".
        if let Some(quiet) = state.quiet_output.as_mut() {
            (quiet.kept, quiet.by_hand) = (true, false);
        }
        let mut window = Window::new(ThemeMode::Dark);
        let (_, shapes) = window.frame(&state, Vec::new());
        let found = crate::views::testing::texts(&shapes);
        let button = found
            .iter()
            .find(|(text, ..)| text == STOP_LEVELLING_BUTTON)
            .expect("offered");
        assert_eq!(
            window.click(&state, button.1.center()),
            [SettingsAction::StopLevelling("id".to_owned())]
        );
        // Nothing to level: "Level" is grey, and a click on it does nothing. Linux has none of it.
        if let Some(quiet) = state.quiet_output.as_mut() {
            (quiet.level, quiet.kept) = (None, false);
        }
        let mut window = Window::new(ThemeMode::Dark);
        let (_, shapes) = window.frame(&state, Vec::new());
        let found = crate::views::testing::texts(&shapes);
        let button = found
            .iter()
            .find(|(text, ..)| text == LEVEL_BUTTON)
            .expect("there");
        assert!(window.click(&state, button.1.center()).is_empty());
        assert!(found.iter().any(|(drawn, ..)| drawn == text));
        state.platform = Platform::LINUX;
        let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
        let texts = painted(&shapes);
        assert!(!texts.iter().any(|t| t == text || t == LEVEL_BUTTON));
    }

    #[test]
    fn the_device_list_shows_whole_rows_over_the_volume_and_the_offer() {
        let pane = pane_rect(content());
        let below = prioritize_toggle_rect(pane).top();
        for (offer, rows) in [(false, 4.0), (true, 3.0)] {
            let layout = output_layout(pane, offer);
            let inner = layout.list.height() - 2.0 * device_row::LIST_INSET_Y;
            assert_eq!(inner, rows * device_row::HEIGHT);
            let mut bottom = layout.list.bottom();
            for next in [Some(layout.text), Some(layout.button), layout.offer] {
                let Some(next) = next else { continue };
                assert!(next.top() > bottom, "{next:?}");
                bottom = next.bottom();
            }
            assert!(bottom + output_layout::BELOW <= below + 0.01, "{bottom}");
        }
        // Scrolled by part of a row, the list comes to rest on a whole one.
        let state = SettingsState {
            platform: Platform::WINDOWS,
            cable_missing: true,
            devices: (0..7)
                .map(|at| DevicePriority {
                    id: format!("id {at}"),
                    name: "Speakers".to_owned(),
                    preset: None,
                    connected: true,
                    present: true,
                })
                .collect(),
            ..SettingsState::default()
        };
        let list = output_layout(pane, true).list;
        // What is turned at once, how often, how many seconds apart, and the row that is first then. A
        // notch of the wheel is a line, and that a row; a smooth wheel and a touch pad send less.
        use egui::MouseWheelUnit::{Line, Point};
        for (unit, turn, times, apart, first) in [
            (Point, -50.0, 1, 0.0, 2),
            (Line, -1.0, 1, 0.0, 2),
            (Line, -1.0, 2, 0.1, 3),
            (Line, -1.0, 3, 0.5, 4),
            (Line, -1.0, 9, 0.5, 5),
            (Line, -0.25, 1, 0.0, 2),
            (Line, -0.25, 4, 0.05, 2),
            (Line, -0.25, 2, 0.5, 3),
            (Point, -3.0, 20, 0.0, 3),
        ] {
            for rate in [30.0, 60.0, 144.0] {
                let case = format!("{times} times {turn} {unit:?}, {apart} s apart, at {rate} Hz");
                let mut window = Window::new(ThemeMode::Dark);
                window.rate = rate;
                window.frame(&state, vec![egui::Event::PointerMoved(list.center())]);
                let mut turns = |delta: f32, times: usize| {
                    for _ in 0..times {
                        let wheel = egui::Event::MouseWheel {
                            unit,
                            delta: vec2(0.0, delta),
                            phase: egui::TouchPhase::Move,
                            source: egui::MouseWheelSource::Wheel,
                            modifiers: egui::Modifiers::NONE,
                        };
                        window.frame(&state, vec![wheel]);
                        for _ in 0..(apart * rate) as usize {
                            window.frame(&state, Vec::new());
                        }
                    }
                    for _ in 0..rate as usize {
                        window.frame(&state, Vec::new());
                    }
                    let (_, shapes) = window.frame(&state, Vec::new());
                    // The rows in view whole, by their numbers.
                    crate::views::testing::texts(&shapes)
                        .into_iter()
                        .filter(|(text, ..)| text.starts_with(char::is_numeric))
                        .filter(|(_, at, _)| {
                            let y = at.center().y - list.top() - device_row::LIST_INSET_Y;
                            let row = y / device_row::HEIGHT;
                            (0.0..3.0).contains(&row) && (row.fract() - 0.5).abs() < 0.2
                        })
                        .map(|(text, ..)| text.chars().take_while(char::is_ascii_digit).collect())
                        .collect::<Vec<String>>()
                };
                let rows = [first, first + 1, first + 2].map(|row| row.to_string());
                assert_eq!(turns(turn, times), rows, "{case}");
                assert_eq!(turns(-100.0 * turn, 1), ["1", "2", "3"], "{case}, and back");
            }
        }
    }

    #[test]
    fn on_windows_with_no_cable_the_audio_pane_offers_vb_cables_page() {
        let mut state = SettingsState {
            platform: Platform::WINDOWS,
            cable_missing: true,
            ..SettingsState::default()
        };
        let mut window = Window::new(ThemeMode::Dark);
        let (_, shapes) = window.frame(&state, Vec::new());
        let found = crate::views::testing::texts(&shapes);
        let at = |label: &str| {
            found
                .iter()
                .find(|(text, _, _)| text == label)
                .map(|(_, rect, _)| *rect)
                .unwrap_or_else(|| panic!("{label} is not drawn"))
        };
        let (button, words) = (at(GET_VB_CABLE), at(NO_CABLE));
        let offer = output_layout(pane_rect(content()), true).offer;
        let offer = offer.expect("an offer");
        assert!(offer.contains_rect(button) && offer.contains_rect(words));
        assert!(words.left() > button.right());
        assert_eq!(
            window.click(&state, button.center()),
            [SettingsAction::GetVbCable]
        );
        // A cable installed (VB-Audio's or another), or Linux: no offer.
        for (platform, missing) in [(Platform::WINDOWS, false), (Platform::LINUX, true)] {
            state.platform = platform;
            state.cable_missing = missing;
            let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
            let texts = painted(&shapes);
            assert!(
                !texts.iter().any(|text| text == GET_VB_CABLE),
                "{platform:?}, missing {missing}: {texts:?}"
            );
        }
    }

    #[test]
    fn the_audio_pane_offers_no_cable_where_the_output_runs_without_one() {
        use crossfx_core::audio_mode::{ApoFacts, DriverState, ModeFacts, resolve};
        let apo = ModeFacts {
            apo: ApoFacts {
                shipped: true,
                windows_11: true,
                installed: true,
                eligible_endpoints: 1,
                registered: true,
                registration_present: true,
                default_on: true,
                ..ApoFacts::default()
            },
            ..ModeFacts::default()
        };
        let driver = ModeFacts {
            other_driver: Some(DriverState::Working),
            ..ModeFacts::default()
        };
        for (chosen, facts, offered) in [
            (AudioMode::Apo, apo, false),
            (AudioMode::Auto, apo, false),
            // The user wants the cable, and CrossFX runs something else meanwhile.
            (AudioMode::Cable, apo, true),
            (AudioMode::Auto, driver, false),
            // Nothing runs: a cable is one way out.
            (AudioMode::Auto, ModeFacts::default(), true),
        ] {
            let mut state = SettingsState {
                platform: Platform::WINDOWS,
                cable_missing: true,
                ..SettingsState::default()
            };
            state.settings.audio_mode = chosen.clone();
            state.modes.resolution = Some(resolve(&chosen, &facts));
            let (_, shapes) = Window::new(ThemeMode::Dark).frame(&state, Vec::new());
            let drawn = painted(&shapes);
            for text in [GET_VB_CABLE, NO_CABLE] {
                assert_eq!(
                    drawn.iter().any(|drawn| drawn == text),
                    offered,
                    "{chosen:?}: {drawn:?}"
                );
            }
        }
    }

    #[test]
    fn the_volume_row_and_the_vb_cable_offer_fit_in_every_language() {
        use crate::dialogs::tests::{every_translation, test_context};
        use crate::state::{
            KEPT_OUTPUT, LEVEL_APO, LEVEL_FAILED, LEVEL_FULL, LEVEL_IN_USE, LEVEL_NOT_THROUGH,
            LEVEL_OWN, LEVEL_ROW_NAME_CHARS, LEVEL_TOO_QUIET, LEVEL_UNKNOWN, LEVEL_VIRTUAL,
            LEVELLING_STOPPED, QUIET_OUTPUT, SILENT_MUTED, SILENT_ZERO, level_row_name,
        };
        let ctx = test_context();
        let layout = output_layout(pane_rect(content()), true);
        let offer = layout.offer.expect("an offer");
        let long = level_row_name("Динамики (2- Realtek(R) USB Audio and More Audio)");
        assert_eq!(long.chars().count(), LEVEL_ROW_NAME_CHARS);
        let names = ["Speakers (Realtek(R) Audio)", &long];
        let mut problems = Vec::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut fits = |what: &str, text: String, width: f32, height: f32| {
                let laid = ui
                    .painter()
                    .layout(text, small_font(), Color32::PLACEHOLDER, width)
                    .size();
                if laid.y > height || laid.x > width {
                    problems.push(format!("{what}: {laid} of {width} x {height}"));
                }
            };
            for key in [
                QUIET_OUTPUT,
                KEPT_OUTPUT,
                LEVELLING_STOPPED,
                LEVEL_FAILED,
                LEVEL_TOO_QUIET,
                LEVEL_IN_USE,
                LEVEL_FULL,
                LEVEL_APO,
                LEVEL_NOT_THROUGH,
                LEVEL_OWN,
                LEVEL_UNKNOWN,
                LEVEL_VIRTUAL,
                SILENT_MUTED,
                SILENT_ZERO,
            ] {
                for (code, text) in every_translation(key) {
                    for name in names {
                        let text = text.replacen("%s", name, 1).replacen("%s", "20 %", 1);
                        let room = layout.text;
                        fits(
                            &format!("{code}: {text}"),
                            text.clone(),
                            room.width(),
                            room.height(),
                        );
                    }
                }
            }
            let words = every_translation(NO_CABLE);
            for ((code, label), (_, text)) in every_translation(GET_VB_CABLE).iter().zip(words) {
                let (_, room) = button_and_words(ui.ctx(), offer, label);
                fits(
                    &format!("{code}: {text}"),
                    text.clone(),
                    room.width(),
                    room.height(),
                );
            }
            for key in [
                LEVEL_BUTTON,
                STOP_LEVELLING_BUTTON,
                OPEN_WINDOWS_SETTINGS,
                GET_VB_CABLE,
            ] {
                for (code, label) in every_translation(key) {
                    let (button, _) = button_and_words(ui.ctx(), layout.button, &label);
                    if button.width() >= layout.button.width() {
                        problems.push(format!("{code}: {label:?} is as wide as the pane"));
                    }
                }
            }
        })
        .drop_without_applying_deltas();
        assert!(problems.is_empty(), "{problems:#?}");
    }

    // ---- the browser pane (item 3.10) ------------------------------------------------------

    fn browser_state(platform: Platform) -> SettingsState {
        SettingsState {
            tab: SettingsTab::Browser,
            platform,
            ..SettingsState::default()
        }
    }

    /// A script connected: three frames, two players.
    fn connected() -> BrowserSummary {
        BrowserSummary {
            listening: true,
            frames: 3,
            playing: 2,
            script: 1,
            oldest_script: Some(1),
            script_seen: 1,
            ..BrowserSummary::default()
        }
    }

    fn texts(items: &[BrowserItem]) -> Vec<&str> {
        items
            .iter()
            .filter_map(|item| match item {
                BrowserItem::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn english(key: &str) -> String {
        key.to_owned()
    }

    /// The pane's items with their rectangles where the window draws them unscrolled.
    fn browser_rects(state: &SettingsState) -> Vec<(BrowserItem, Rect)> {
        let ctx = test_context();
        let body = browser_body_rect(shown_pane());
        let mut items = Vec::new();
        frame(&ctx, |ui| {
            items = browser_layout(
                ui.ctx(),
                &english,
                state,
                browser_items(&english, state),
                body.min,
                browser_column_width(body),
            )
            .items;
        });
        items
    }

    fn browser_rect(state: &SettingsState, wanted: &BrowserItem) -> Rect {
        browser_rects(state)
            .into_iter()
            .find(|(item, _)| item == wanted)
            .map(|(_, rect)| rect)
            .unwrap_or_else(|| panic!("no {wanted:?}"))
    }

    #[test]
    fn the_browser_tab_sits_before_experimental_and_everyone_has_it() {
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let mut settings = Settings::default();
            assert!(SettingsTab::Browser.shown(platform, &settings));
            // Its own switch never hides it: it holds the switch.
            settings.speed_modes_off = true;
            assert!(SettingsTab::Browser.shown(platform, &settings));
            assert_eq!(
                SettingsTab::Experimental.row(platform, &settings),
                SettingsTab::Assistant.row(platform, &settings) + 1,
                "Experimental stays last"
            );
            assert_eq!(
                SettingsTab::Assistant.row(platform, &settings),
                SettingsTab::Appearance.row(platform, &settings) + 1,
                "Assistant sits between Appearance and Experimental"
            );
            assert_eq!(
                SettingsTab::Appearance.row(platform, &settings),
                SettingsTab::Browser.row(platform, &settings) + 1,
                "Appearance sits between Browser and Assistant"
            );
            // Hidden exactly where «Like the original FxSound LLC» hides the speed modes.
            for level in WindowsParity::ALL {
                settings.windows_parity = level;
                assert_eq!(
                    SettingsTab::Browser.shown(platform, &settings),
                    !level.speed_modes_hidden(),
                    "{level:?}"
                );
            }
        }
        assert_eq!(SettingsTab::Browser.parity_class(), ParityClass::Full);
        assert!(!SettingsTab::Browser.windows_has());
    }

    #[test]
    fn unticked_the_tab_shows_its_switch_and_note_and_nothing_else() {
        let mut state = browser_state(Platform::LINUX);
        state.settings.speed_modes_off = true;
        state.browser = connected();
        assert_eq!(
            browser_items(&english, &state),
            [
                BrowserItem::ShowSwitch,
                BrowserItem::Text {
                    text: SHOW_SPEED_MODES_NOTE.to_owned(),
                    tone: BrowserTone::Note,
                },
            ]
        );
    }

    /// A script connected once and has been silent for four days.
    fn silent() -> BrowserSummary {
        BrowserSummary {
            script: 1,
            script_seen: 1,
            last_seen_days: Some(4),
            ..BrowserSummary::default()
        }
    }

    #[test]
    fn until_a_script_connects_the_tab_starts_with_the_status_and_the_buttons() {
        // Live check, b4: the notice and the greyed modes send the user here to install the
        // script, and its button was at the bottom of the column, out of sight.
        let mut state = browser_state(Platform::WINDOWS);
        state.browser_message = Some(LINK_COPIED.to_owned());
        assert!(state.browser.script_missing());
        let items = browser_items(&english, &state);
        let text = |text: &str, tone| BrowserItem::Text {
            text: text.to_owned(),
            tone,
        };
        assert_eq!(
            items[..9],
            [
                BrowserItem::ShowSwitch,
                text(SHOW_SPEED_MODES_NOTE, BrowserTone::Note),
                BrowserItem::Gap,
                text(
                    "The browser script has not connected yet",
                    BrowserTone::Status
                ),
                BrowserItem::Buttons,
                text(LINK_COPIED, BrowserTone::Status),
                text(
                    "Needs a script manager: Tampermonkey or Violentmonkey.",
                    BrowserTone::Note
                ),
                text(CHROMIUM_SWITCH, BrowserTone::Note),
                text(SCRIPT_CHECKLIST, BrowserTone::Note),
            ]
        );
        // The switch's note is above the checklist here, not below it.
        assert_eq!(
            items[9],
            text(
                "• the browser's “Allow User Scripts” switch for the manager;",
                BrowserTone::Note
            )
        );
        // The same items as once a script has connected, but for that line and the status line.
        let mut seen = state.clone();
        seen.browser = silent();
        let count = |items: &[BrowserItem]| {
            items
                .iter()
                .filter(|item| **item != BrowserItem::Gap)
                .count()
        };
        assert_eq!(count(&items), count(&browser_items(&english, &seen)));
        // Not while it cannot be known whether one ever connected, nor while one polls.
        for browser in [
            silent(),
            connected(),
            BrowserSummary {
                script_unknown: true,
                ..BrowserSummary::default()
            },
        ] {
            state.browser = browser;
            let items = browser_items(&english, &state);
            let at = |wanted: &BrowserItem| items.iter().position(|item| item == wanted);
            assert!(at(&BrowserItem::Picker) < at(&BrowserItem::Buttons));
        }
    }

    #[test]
    fn the_install_button_is_in_sight_without_scrolling_until_a_script_connects() {
        use crate::speed::tests::table;
        let ctx = test_context();
        let body = browser_body_rect(shown_pane());
        for language in &crossfx_core::i18n::LANGUAGES {
            let tr = table(language.code);
            // What can be said over the buttons then: every line at once.
            let everything = BrowserSummary {
                key_lost: true,
                stale_install_fetches: 1,
                port_line: Some(
                    tr("Port %s is in use by another program. CrossFX is running on port %s.")
                        .replacen("%s", "27463", 1)
                        .replacen("%s", "21463", 1),
                ),
                reverb_trouble: Some(crate::state::SpeedReverbTrouble::OriginalFxSound),
                ..BrowserSummary::default()
            };
            let busy = BrowserSummary {
                ports_busy: true,
                ..BrowserSummary::default()
            };
            for browser in [BrowserSummary::default(), busy, everything] {
                let mut state = browser_state(Platform::WINDOWS);
                state.settings.speed_mode = SpeedMode::SlowedReverb;
                state.browser = browser;
                // The longer list, which the app gives while ScriptCat is official.
                state.browser.managers = tr("Tampermonkey, Violentmonkey or ScriptCat");
                assert!(state.browser.script_missing());
                frame(&ctx, |ui| {
                    let layout = browser_layout(
                        ui.ctx(),
                        &tr,
                        &state,
                        browser_items(&tr, &state),
                        body.min,
                        browser_column_width(body),
                    );
                    let row = layout
                        .items
                        .iter()
                        .find(|(item, _)| *item == BrowserItem::Buttons)
                        .expect("the buttons")
                        .1;
                    let labels = browser_button_labels(&tr, &state.browser);
                    let (button, install) = browser_buttons(ui.ctx(), &labels, row)[0];
                    assert_eq!(button, BrowserButton::Install);
                    assert!(
                        install.bottom() <= body.bottom(),
                        "{}: the install button ends at {}, the pane at {}: {:?}",
                        language.code,
                        install.bottom(),
                        body.bottom(),
                        state.browser
                    );
                });
            }
        }
    }

    #[test]
    fn the_tab_lists_the_designs_items_in_their_order() {
        let mut state = browser_state(Platform::LINUX);
        state.browser = silent();
        let items = browser_items(&english, &state);
        let kinds: Vec<BrowserItem> = items
            .iter()
            .filter(|item| !matches!(item, BrowserItem::Text { .. } | BrowserItem::Gap))
            .cloned()
            .collect();
        let mut expected = vec![
            BrowserItem::ShowSwitch,
            BrowserItem::Picker,
            BrowserItem::QuickValues,
            BrowserItem::RateValue,
            BrowserItem::RateSlider,
            BrowserItem::StrengthValue,
            BrowserItem::StrengthSlider,
            BrowserItem::Defaults,
            BrowserItem::Extra(ExtraItem::WideSwitch),
            BrowserItem::Extra(ExtraItem::PitchSwitch),
            BrowserItem::RememberSwitch,
            BrowserItem::ReverbAlgorithm,
        ];
        expected.extend(ReverbField::ALL.into_iter().map(BrowserItem::ReverbSlider));
        expected.push(BrowserItem::ReverbReset);
        expected.extend([ExtraItem::ReverbSwitches, ExtraItem::AddSite].map(BrowserItem::Extra));
        expected.extend(
            crossfx_core::PageAction::ALL
                .map(ExtraItem::KeyRow)
                .map(BrowserItem::Extra),
        );
        expected.extend(
            [
                ExtraItem::KeyButtons,
                ExtraItem::HoldSpeed,
                ExtraItem::BadgeSwitch,
            ]
            .map(BrowserItem::Extra),
        );
        expected.push(BrowserItem::Buttons);
        assert_eq!(kinds, expected);
        let lines = texts(&items);
        assert_eq!(lines[0], SHOW_SPEED_MODES_NOTE);
        assert_eq!(lines[1], SPEED_PICKER_CAPTION);
        // The additions' own notes are `browser_extras`'.
        assert_eq!(lines[4], REMEMBER_SPEED_MODE_NOTE);
        assert_eq!(lines[5], "Reverb type");
        // Silent for days: the status line, then the short checklist of §5.3.
        let silent = lines
            .iter()
            .position(|line| *line == "The browser script has been silent for days: 4")
            .expect("the status line");
        assert_eq!(lines[silent + 1], SCRIPT_CHECKLIST);
        assert!(
            lines[silent + 2..silent + 7]
                .iter()
                .all(|line| line.starts_with("• "))
        );
        // The notes after the buttons, the managers line first and the reverb's scope last.
        let notes = &lines[lines.len() - 7..];
        assert_eq!(
            notes[0],
            "Needs a script manager: Tampermonkey or Violentmonkey."
        );
        assert_eq!(
            &notes[1..6],
            [
                CHROMIUM_SWITCH,
                RELOAD_TABS,
                ONE_MANAGER,
                "To keep a site at normal speed, add a rule for it under “Sites”.",
                REMOVE_SCRIPT
            ]
        );
        assert_eq!(notes[6], REVERB_SCOPE_LINUX);
        // Windows has per-application presets since 1.2 too, so its note is the Linux one as
        // well (design S §5).
        let windows = browser_items(&english, &browser_state(Platform::WINDOWS));
        assert_eq!(texts(&windows).last().copied(), Some(REVERB_SCOPE_LINUX));
        // The managers line follows what the app says of ScriptCat's status.
        let mut official = browser_state(Platform::LINUX);
        official.browser.managers = "Tampermonkey, Violentmonkey or ScriptCat".to_owned();
        assert!(
            texts(&browser_items(&english, &official))
                .contains(&"Needs a script manager: Tampermonkey, Violentmonkey or ScriptCat.")
        );
    }

    #[test]
    fn the_status_says_each_thing_only_while_it_applies() {
        let mut state = browser_state(Platform::LINUX);
        state.browser = connected();
        let plain: Vec<String> = texts(&browser_items(&english, &state))
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(plain.contains(&"Connected, script revision 1".to_owned()));
        assert!(plain.contains(&"Players CrossFX is changing: 2".to_owned()));
        for absent in [
            SCRIPT_CHECKLIST,
            SCRIPT_KEY_LOST,
            "The script is installed in more than one manager: keep it in one.",
        ] {
            assert!(!plain.iter().any(|line| line == absent), "{absent}");
        }
        for start in ["The script runs in a manager", "Greasemonkey", "ScriptCat"] {
            assert!(!plain.iter().any(|line| line.starts_with(start)), "{start}");
        }

        state.browser = BrowserSummary {
            duplicates: 1,
            unsupported_handlers: 2,
            stale_install_fetches: 1,
            scriptcat_unofficial: true,
            key_lost: true,
            reverb_trouble: Some(crate::state::SpeedReverbTrouble::NoOutputLane),
            ..connected()
        };
        state.settings.speed_mode = SpeedMode::SlowedReverb;
        let all: Vec<String> = texts(&browser_items(&english, &state))
            .into_iter()
            .map(str::to_owned)
            .collect();
        let list = "Tampermonkey or Violentmonkey";
        for present in [
            "Reverb unavailable: CrossFX has no output device".to_owned(),
            "The script is installed in more than one manager: keep it in one.".to_owned(),
            SCRIPT_KEY_LOST.to_owned(),
            UNSUPPORTED_MANAGER.replace("%s", list),
            GREASEMONKEY_UNSUPPORTED.replace("%s", list),
            SCRIPTCAT_UNOFFICIAL.replace("%s", list),
        ] {
            assert!(all.contains(&present), "{present}");
        }

        // Silent for days: the checklist again; the ports busy: their line and no checklist.
        state.browser = BrowserSummary {
            script: 1,
            script_seen: 1,
            last_seen_days: Some(4),
            ..BrowserSummary::default()
        };
        let silent = texts(&browser_items(&english, &state)).join("\n");
        assert!(silent.contains("The browser script has been silent for days: 4"));
        assert!(silent.contains(SCRIPT_CHECKLIST));
        state.browser = BrowserSummary {
            ports_busy: true,
            ..BrowserSummary::default()
        };
        let busy = texts(&browser_items(&english, &state)).join("\n");
        assert!(busy.contains("all of CrossFX's ports are busy"));
        assert!(!busy.contains(SCRIPT_CHECKLIST));
        // What the last button came to, right under the buttons.
        state.browser_message = Some(LINK_COPIED.to_owned());
        let items = browser_items(&english, &state);
        let buttons = items
            .iter()
            .position(|item| *item == BrowserItem::Buttons)
            .expect("the buttons");
        assert_eq!(
            items[buttons + 1],
            BrowserItem::Text {
                text: LINK_COPIED.to_owned(),
                tone: BrowserTone::Status,
            }
        );
    }

    #[test]
    fn the_line_under_the_browser_buttons_goes_with_its_time_or_its_connection() {
        // Review ua6: «Ссылка скопирована» and the failure lines stayed for as long as the pane was
        // open, the ports-busy line even after the ports were free and the status said connected.
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let busy = BrowserSummary {
            ports_busy: true,
            ..BrowserSummary::default()
        };
        let mut state = SettingsState {
            browser: busy.clone(),
            ..SettingsState::default()
        };
        state.set_browser_message(Some("busy".to_owned()), start);
        state.refresh_browser(&busy, start + Duration::from_secs(1));
        assert_eq!(state.browser_message.as_deref(), Some("busy"));
        assert_eq!(
            state.browser_message_remaining(start + Duration::from_secs(1)),
            Some(BROWSER_MESSAGE_LIFETIME - Duration::from_secs(1))
        );
        // Counts that change while the connection stays: the line stays.
        let busy_counted = BrowserSummary {
            last_seen_days: Some(2),
            ..busy.clone()
        };
        state.refresh_browser(&busy_counted, start + Duration::from_secs(2));
        assert_eq!(state.browser_message.as_deref(), Some("busy"));
        assert_eq!(state.browser, busy_counted, "the counts are taken in");
        // The ports free and a script polls: the line goes at once.
        let connected = connected();
        state.refresh_browser(&connected, start + Duration::from_secs(3));
        assert_eq!(state.browser_message, None);
        assert_eq!(state.browser_message_at, None);
        assert_eq!(state.browser, connected);
        assert_eq!(state.browser_message_remaining(start), None);
        // «Ссылка скопирована» goes on time.
        state.set_browser_message(Some(LINK_COPIED.to_owned()), start);
        state.refresh_browser(&connected, start + BROWSER_MESSAGE_LIFETIME / 2);
        assert_eq!(state.browser_message.as_deref(), Some(LINK_COPIED));
        state.refresh_browser(&connected, start + BROWSER_MESSAGE_LIFETIME);
        assert_eq!(state.browser_message, None);
    }

    #[test]
    fn the_install_button_says_install_update_or_install_again() {
        let mut browser = connected();
        assert_eq!(install_label(&english, &browser), INSTALL_BROWSER_SCRIPT);
        browser.script = 2;
        assert_eq!(install_label(&english, &browser), UPDATE_BROWSER_SCRIPT);
        browser.key_lost = true;
        assert_eq!(install_label(&english, &browser), INSTALL_AGAIN);
        assert_eq!(
            install_label(&english, &BrowserSummary::default()),
            INSTALL_BROWSER_SCRIPT
        );
        let labels = browser_button_labels(&english, &connected());
        assert_eq!(labels[1], (BrowserButton::Check, CHECK_SCRIPT.to_owned()));
        assert_eq!(labels[2], (BrowserButton::CopyLink, COPY_LINK.to_owned()));
    }

    #[test]
    fn the_picker_edits_the_selected_rate_mode_else_slowed_until_a_pick() {
        let mut state = browser_state(Platform::LINUX);
        assert_eq!(state.picked_speed_mode(), SpeedMode::Slowed);
        state.settings.speed_mode = SpeedMode::Speed;
        assert_eq!(state.picked_speed_mode(), SpeedMode::Speed);
        state.speed_pick = Some(SpeedMode::SlowedReverb);
        assert_eq!(state.picked_speed_mode(), SpeedMode::SlowedReverb);
        // Normal is no pick.
        state.speed_pick = Some(SpeedMode::Original);
        assert_eq!(state.picked_speed_mode(), SpeedMode::Speed);
        assert_eq!(
            PICKER_MODES,
            [SpeedMode::Slowed, SpeedMode::Speed, SpeedMode::SlowedReverb]
        );
    }

    #[test]
    fn the_column_lays_its_items_out_top_to_bottom_without_overlap_in_every_language() {
        use crate::speed::tests::table;
        let ctx = test_context();
        let body = browser_body_rect(shown_pane());
        let width = browser_column_width(body);
        let mut states = Vec::new();
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let mut state = browser_state(platform);
            states.push(state.clone());
            state.browser = BrowserSummary {
                duplicates: 1,
                unsupported_handlers: 1,
                stale_install_fetches: 1,
                scriptcat_unofficial: true,
                key_lost: true,
                ..connected()
            };
            state.browser_message = Some(LINK_COPIED.to_owned());
            states.push(state);
        }
        for language in &crossfx_core::i18n::LANGUAGES {
            let tr = table(language.code);
            for state in &states {
                frame(&ctx, |ui| {
                    let layout = browser_layout(
                        ui.ctx(),
                        &tr,
                        state,
                        browser_items(&tr, state),
                        body.min,
                        width,
                    );
                    let mut bottom = body.top();
                    for (item, rect) in &layout.items {
                        assert!(rect.top() >= bottom - 0.01, "{}: {item:?}", language.code);
                        assert!(
                            rect.left() >= body.left() && rect.right() <= body.right(),
                            "{}: {item:?} {rect:?}",
                            language.code
                        );
                        bottom = rect.bottom();
                    }
                    assert!((layout.height - (bottom - body.top())).abs() < 0.01);
                    // The buttons keep to the column, two rows at most.
                    let labels = browser_button_labels(&tr, &state.browser);
                    let row = Rect::from_min_size(body.min, vec2(width, 0.0));
                    let placed = browser_buttons(ui.ctx(), &labels, row);
                    for (button, rect) in &placed {
                        assert!(
                            rect.right() <= row.right() + 0.5,
                            "{}: {button:?}",
                            language.code
                        );
                    }
                    let last_row = placed.last().expect("three buttons").1.top();
                    assert!(
                        last_row <= row.top() + BROWSER_BUTTON_HEIGHT + BROWSER_BUTTON_GAP + 0.5,
                        "{}: three rows of buttons",
                        language.code
                    );
                    // Every picker label fits its segment at the size it is fitted to.
                    let picker = Rect::from_min_size(body.min, vec2(width, BROWSER_PICKER_HEIGHT));
                    for (mode, segment) in picker_segments(picker) {
                        let label = tr(mode.label());
                        let room = segment.width() - 2.0 * PICKER_LABEL_PAD;
                        let font = super::super::fitted_font(
                            ui.ctx(),
                            &label,
                            crate::theme::semibold(PICKER_LABEL_PX),
                            room,
                        );
                        let drawn = ui
                            .painter()
                            .layout_no_wrap(label.clone(), font, Color32::WHITE)
                            .size()
                            .x;
                        assert!(
                            drawn <= room + 0.5,
                            "{}: {label} {drawn} > {room}",
                            language.code
                        );
                    }
                });
            }
        }
    }

    #[test]
    fn the_browser_panes_controls_ask_for_what_they_show() {
        // A script has connected: the controls are in sight without scrolling.
        let mut state = browser_state(Platform::LINUX);
        state.browser = connected();
        let tick = |row: Rect| pos2(row.left() + TICK_BOX_SIDE / 2.0, row.center().y);
        // The switch, ticked: hides.
        let switch = browser_rect(&state, &BrowserItem::ShowSwitch);
        assert_eq!(
            click_settings(&state, tick(switch)),
            [SettingsAction::SetSpeedModesShown(false)]
        );
        // The picker: another mode is a pick; the picked one asks for nothing.
        let segments = picker_segments(browser_rect(&state, &BrowserItem::Picker));
        assert_eq!(
            click_settings(&state, segments[1].1.center()),
            [SettingsAction::PickSpeedMode(SpeedMode::Speed)]
        );
        assert!(click_settings(&state, segments[0].1.center()).is_empty());
        // A quick value of the picked mode (Slowed at 0.85): 0.80.
        let quick = quick_value_rects(
            SpeedMode::Slowed,
            false,
            browser_rect(&state, &BrowserItem::QuickValues),
        );
        assert_eq!(
            click_settings(&state, quick[1].1.center()),
            [SettingsAction::SetSpeedRate {
                mode: SpeedMode::Slowed,
                hundredths: 80
            }]
        );
        assert!(
            click_settings(&state, quick[2].1.center()).is_empty(),
            "0.85 is the rate"
        );
        // Remembering, off: on.
        let remember = browser_rect(&state, &BrowserItem::RememberSwitch);
        assert_eq!(
            click_settings(&state, tick(remember)),
            [SettingsAction::SetSpeedRemember(true)]
        );
        // «По умолчанию» on Slowed + Reverb: its rate and the strength.
        let mut reverb = state.clone();
        reverb.speed_pick = Some(SpeedMode::SlowedReverb);
        reverb.settings.speed_rate_slowed_reverb = 0.7;
        reverb.settings.speed_reverb_strength = 70;
        let defaults = browser_rect(&reverb, &BrowserItem::Defaults);
        assert_eq!(
            click_settings(&reverb, pos2(defaults.left() + 20.0, defaults.center().y)),
            [
                SettingsAction::SetSpeedRate {
                    mode: SpeedMode::SlowedReverb,
                    hundredths: 85
                },
                SettingsAction::SetReverbStrength(50),
            ]
        );
        // On Speed, the rate alone.
        let mut speed = state;
        speed.speed_pick = Some(SpeedMode::Speed);
        speed.settings.speed_rate_speed = 1.4;
        let defaults = browser_rect(&speed, &BrowserItem::Defaults);
        assert_eq!(
            click_settings(&speed, pos2(defaults.left() + 20.0, defaults.center().y)),
            [SettingsAction::SetSpeedRate {
                mode: SpeedMode::Speed,
                hundredths: 125
            }]
        );
    }

    #[test]
    fn the_three_buttons_ask_for_install_check_and_a_link() {
        // The buttons come after the speed controls and the status (design §5.2), under the
        // pane's edge: the column is turned to its end first, then each label is clicked where it
        // is painted.
        let mut state = browser_state(Platform::LINUX);
        state.browser = connected();
        let body = browser_body_rect(shown_pane());
        let mut window = Window::new(ThemeMode::Dark);
        let over = body.center();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -10_000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        };
        window.frame(&state, vec![egui::Event::PointerMoved(over)]);
        window.frame(&state, vec![egui::Event::PointerMoved(over), wheel]);
        let mut shapes = Vec::new();
        for _ in 0..30 {
            shapes = window.frame(&state, Vec::new()).1;
        }
        let painted = |label: &str| {
            shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} is painted"))
        };
        for (label, action) in [
            (INSTALL_BROWSER_SCRIPT, SettingsAction::InstallBrowserScript),
            (CHECK_SCRIPT, SettingsAction::CheckBrowserScript),
            (COPY_LINK, SettingsAction::CopyBrowserLink),
        ] {
            let at = painted(label);
            assert!(body.contains(at), "{label} at {at:?}, in sight");
            let mut actions = Vec::new();
            for events in [
                vec![egui::Event::PointerMoved(at)],
                vec![
                    egui::Event::PointerMoved(at),
                    pointer(at, egui::PointerButton::Primary, true),
                ],
                vec![pointer(at, egui::PointerButton::Primary, false)],
            ] {
                actions.extend(window.frame(&state, events).0);
            }
            assert_eq!(actions, [action], "{label}");
        }
    }

    #[test]
    fn the_browser_column_scrolls_to_its_last_note() {
        // Never seen, with the checklist: taller than the pane; a long turn of the wheel brings
        // the last note into sight and keeps it inside the column.
        let state = browser_state(Platform::WINDOWS);
        let body = browser_body_rect(shown_pane());
        let last = browser_rects(&state).last().expect("items").1;
        assert!(last.bottom() > body.bottom(), "taller than the pane");
        let mut window = Window::new(ThemeMode::Dark);
        let over = body.center();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -10_000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        };
        window.frame(&state, vec![egui::Event::PointerMoved(over)]);
        window.frame(&state, vec![egui::Event::PointerMoved(over), wheel]);
        let mut shapes = Vec::new();
        for _ in 0..30 {
            shapes = window.frame(&state, Vec::new()).1;
        }
        let note = tr(REVERB_SCOPE_LINUX);
        let (rect, clip) = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == note => {
                    Some((text.visual_bounding_rect(), clipped.clip_rect))
                }
                _ => None,
            })
            .expect("the last note is painted");
        assert!(
            clip.contains_rect(rect.shrink(0.5)) && clip.bottom() <= body.bottom() + 0.5,
            "{rect:?} in {clip:?}"
        );
    }

    // ---- the reverb type and its seven controls (item 3.10, 1.2) -----------------------------

    /// The settings' reverb controls show the strength's RT60 for the default Hall, not the
    /// stored 2.64 s placeholder, and materialise it on the first edit.
    #[test]
    fn the_default_hall_shows_and_materialises_the_strengths_rt60() {
        let mut settings = Settings::default();
        for (strength, shown, rt60) in [
            (10_u8, "2.19 s", 2.189_f32),
            (50, "2.64 s", 2.64),
            (100, "3.46 s", 3.456),
        ] {
            settings.speed_reverb_strength = strength;
            let config = effective_reverb_config(&settings);
            let expected = settings.reverb_config().resolve(strength).rt60_s;
            assert!((expected - rt60).abs() < 0.01, "{strength}: {expected}");
            assert!(
                (ReverbField::Rt60.get(&config) - f64::from(expected)).abs() < 1e-6,
                "{strength}: shown RT60"
            );
            assert_eq!(ReverbField::Rt60.value_text(&config), shown, "{strength}");
            // Editing another slider from the default Hall keeps the current decay: the
            // materialised config resolves to the same RT60 as the legacy Hall did.
            let next = ReverbField::PreDelay.set(config, 40.0);
            assert!(!next.is_default());
            assert_eq!(next.pre_delay_ms, 40.0);
            assert_eq!(next.rt60_s, expected, "{strength}: materialised RT60");
            // Every other acoustic field is the resolved legacy Hall value too (dev tuning).
            let resolved = settings.reverb_config().resolve(strength);
            assert_eq!(next.damping_hz, resolved.damping_hz, "{strength}");
            assert_eq!(next.hp_hz, resolved.hp_hz, "{strength}");
            assert_eq!(next.lp_hz, resolved.lp_hz, "{strength}");
            assert_eq!(next.stereo_width, resolved.stereo_width, "{strength}");
            let after = next.resolve(strength).rt60_s;
            assert!(
                (f64::from(after) - f64::from(expected)).abs() < 1e-5,
                "{strength}: decay jumped from {expected} to {after}"
            );
            assert!(
                (f64::from(next.resolve(strength).wet_db)
                    - f64::from(settings.reverb_config().resolve(strength).wet_db))
                .abs()
                    < 1e-5,
                "{strength}: wet level changed"
            );
        }
        // A stored custom config is shown as stored, never replaced by the strength's RT60.
        settings.speed_reverb_config = ReverbConfig {
            algorithm: ReverbAlgorithm::Plate,
            rt60_s: 1.25,
            ..ReverbConfig::for_algorithm(ReverbAlgorithm::Plate)
        };
        let config = effective_reverb_config(&settings);
        assert_eq!(config, settings.reverb_config());
        assert_eq!(ReverbField::Rt60.value_text(&config), "1.25 s");
    }

    /// A wheel scroll over the browser column in `window`; gives the scroll time to settle.
    fn browser_wheel(window: &mut Window, state: &SettingsState, delta_y: f32) {
        let body = browser_body_rect(shown_pane());
        let over = body.center();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, delta_y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        };
        window.frame(state, vec![egui::Event::PointerMoved(over)]);
        window.frame(state, vec![egui::Event::PointerMoved(over), wheel]);
        for _ in 0..30 {
            window.frame(state, Vec::new());
        }
    }

    /// The painted rectangle of `wanted` in the browser pane's body, if it is in sight now.
    fn painted_in_browser(
        window: &mut Window,
        state: &SettingsState,
        wanted: &str,
    ) -> Option<Rect> {
        let body = browser_body_rect(shown_pane());
        let (_, shapes) = window.frame(state, Vec::new());
        shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == wanted => {
                let rect = text.visual_bounding_rect();
                (body.contains(rect.center()) && clipped.clip_rect.contains(rect.center()))
                    .then_some(rect)
            }
            _ => None,
        })
    }

    /// Scroll the browser column down until `wanted` is painted in sight with its row's slider
    /// clear of the column's bottom edge; its rectangle.
    fn scroll_browser_to(window: &mut Window, state: &SettingsState, wanted: &str) -> Rect {
        let body = browser_body_rect(shown_pane());
        for _ in 0..80 {
            if let Some(rect) = painted_in_browser(window, state, wanted)
                && rect.center().y > body.top() + 20.0
                && rect.center().y < body.bottom() - 70.0
            {
                return rect;
            }
            browser_wheel(window, state, -80.0);
        }
        panic!("{wanted:?} never came into sight");
    }

    #[test]
    fn the_reverb_type_and_all_six_sliders_and_reset_ask_for_their_changes() {
        let mut state = browser_state(Platform::WINDOWS);
        state.browser = connected();
        let mut window = Window::new(ThemeMode::Dark);
        // The five algorithm segments: a click on another type sends that type's defaults; the
        // selected one sends nothing.
        let _ = scroll_browser_to(&mut window, &state, &tr("Room"));
        for algorithm in ReverbAlgorithm::ALL {
            let label = tr(algorithm.label());
            let rect = scroll_browser_to(&mut window, &state, &label);
            let actions = window.click(&state, rect.center());
            if algorithm == ReverbAlgorithm::Hall {
                assert!(actions.is_empty(), "selected type: {actions:?}");
            } else {
                assert_eq!(
                    actions,
                    [SettingsAction::SetReverbConfig(
                        ReverbConfig::for_algorithm(algorithm)
                    )],
                    "{algorithm:?}"
                );
            }
        }
        // Each of the six acoustic sliders changes its own field on a click on its track, and
        // from the default Hall the config it sends keeps the current effective RT60.
        let effective_rt60 = state.settings.reverb_config().resolve(50).rt60_s;
        for field in ReverbField::ALL {
            let caption = tr(field.caption());
            let caption_rect = scroll_browser_to(&mut window, &state, &caption);
            let item = browser_rect(&state, &BrowserItem::ReverbSlider(field));
            let at = pos2(
                item.left() + item.width() * 0.82,
                caption_rect.center().y + 21.0,
            );
            let actions = window.click(&state, at);
            let configs: Vec<ReverbConfig> = actions
                .into_iter()
                .map(|action| match action {
                    SettingsAction::SetReverbConfig(config) => config,
                    other => panic!("{field:?}: unexpected action {other:?}"),
                })
                .collect();
            assert!(!configs.is_empty(), "{field:?}: no SetReverbConfig");
            for config in configs {
                assert_ne!(
                    config,
                    state.settings.reverb_config(),
                    "{field:?}: unchanged config"
                );
                assert!(
                    (config.rt60_s - effective_rt60).abs() < 1e-4 || field == ReverbField::Rt60,
                    "{field:?}: RT60 jumped from {effective_rt60} to {}",
                    config.rt60_s
                );
                assert_eq!(config.algorithm, ReverbAlgorithm::Hall, "{field:?}");
                if field != ReverbField::Rt60 {
                    let old = field.get(&state.settings.reverb_config());
                    let new = field.get(&config);
                    assert!((new - old).abs() > 1e-4, "{field:?}: {old} -> {new}");
                } else {
                    assert!(
                        (config.rt60_s - state.settings.reverb_config().rt60_s).abs() > 1e-4,
                        "Rt60 did not move"
                    );
                }
            }
        }
        // Reset: the current type's defaults and strength 50.
        let mut changed = state.clone();
        changed.settings.speed_reverb_config = ReverbConfig {
            rt60_s: 0.95,
            pre_delay_ms: 120.0,
            ..ReverbConfig::for_algorithm(ReverbAlgorithm::Plate)
        };
        changed.settings.speed_reverb_strength = 70;
        let label = tr("Reset reverb defaults");
        let rect = scroll_browser_to(&mut window, &changed, &label);
        assert_eq!(
            window.click(&changed, rect.center()),
            [
                SettingsAction::SetReverbConfig(ReverbConfig::for_algorithm(
                    ReverbAlgorithm::Plate
                )),
                SettingsAction::SetReverbStrength(50),
            ]
        );
    }

    #[test]
    fn a_custom_type_at_strength_ten_and_hundred_shows_and_sends_the_effective_rt60() {
        let mut state = browser_state(Platform::WINDOWS);
        state.browser = connected();
        for (strength, shown, wanted) in [(10_u8, "2.19 s", 2.189_f32), (100, "3.46 s", 3.456)] {
            let mut window = Window::new(ThemeMode::Dark);
            state.settings.speed_reverb_strength = strength;
            let caption = tr("Decay (RT60)");
            let caption_rect = scroll_browser_to(&mut window, &state, &caption);
            let (_, shapes) = window.frame(&state, Vec::new());
            assert!(
                shapes.iter().any(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => text.galley.text() == shown,
                    _ => false,
                }),
                "{strength}: {shown} is painted"
            );
            // First edit of a *different* slider: the sent config keeps the strength's RT60.
            let pre_caption = tr("Pre-delay");
            let pre_rect = scroll_browser_to(&mut window, &state, &pre_caption);
            let item = browser_rect(&state, &BrowserItem::ReverbSlider(ReverbField::PreDelay));
            let actions = window.click(
                &state,
                pos2(
                    item.left() + item.width() * 0.75,
                    pre_rect.center().y + 21.0,
                ),
            );
            let config = actions
                .into_iter()
                .find_map(|action| match action {
                    SettingsAction::SetReverbConfig(config) => Some(config),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{strength}: no SetReverbConfig"));
            assert!(
                (config.rt60_s - wanted).abs() < 0.01,
                "{strength}: sent RT60 {} against {wanted}",
                config.rt60_s
            );
            assert!(
                (config.rt60_s - 2.64).abs() > 0.1,
                "{strength}: sent the stored 2.64 placeholder"
            );
            // Keep the caption_rect use (rt60 row was in sight).
            assert!(caption_rect.height() > 0.0);
        }
    }

    #[test]
    fn an_off_grid_stored_reverb_config_asks_for_nothing_on_the_first_frames() {
        let mut state = browser_state(Platform::WINDOWS);
        state.browser = connected();
        state.settings.speed_reverb_config = ReverbConfig {
            algorithm: ReverbAlgorithm::Plate,
            rt60_s: 1.234,
            pre_delay_ms: 12.7,
            damping_hz: 7_777.7,
            hp_hz: 123.4,
            lp_hz: 12_345.0,
            stereo_width: 0.77,
        };
        let mut window = Window::new(ThemeMode::Dark);
        for _ in 0..4 {
            let (actions, _) = window.frame(&state, Vec::new());
            assert!(actions.is_empty(), "first frames asked for {actions:?}");
        }
        // Scrolling through the whole column, every slider's first frame is still silent.
        for _ in 0..30 {
            browser_wheel(&mut window, &state, -800.0);
        }
        let (actions, _) = window.frame(&state, Vec::new());
        assert!(actions.is_empty(), "scrolling asked for {actions:?}");
    }

    // ---- the assistant (MCP) pane -------------------------------------------------------------
    #[test]
    fn the_assistant_pane_paints_its_warning_snippet_and_controls_and_returns_their_actions() {
        let mut state = SettingsState {
            tab: SettingsTab::Assistant,
            ..SettingsState::default()
        };
        state.mcp_snippet = r#"{"mcpServers":{"crossfx":{"command":"C:\\Program Files\\CrossFX\\crossfx.exe","args":["--mcp"]}}}"#.to_owned();
        let items_texts = |items: Vec<AssistantItem>| -> Vec<String> {
            items
                .into_iter()
                .filter_map(|item| match item {
                    AssistantItem::Text { text, .. } => Some(text),
                    _ => None,
                })
                .collect()
        };
        let off_texts = items_texts(assistant_items(&english, &state));
        assert!(off_texts.iter().any(|text| text == ASSISTANT_OFF_NOTE));
        assert!(off_texts.iter().any(|text| text == ASSISTANT_DATA_WARNING));
        assert!(off_texts.iter().any(|text| text == &state.mcp_snippet));
        assert!(off_texts.iter().any(|text| text == ASSISTANT_INTRO));
        assert!(off_texts.iter().any(|text| text == ASSISTANT_LIMITS_NOTE));

        state.settings.mcp_enabled = true;
        let on_texts = items_texts(assistant_items(&english, &state));
        assert!(!on_texts.iter().any(|text| text == ASSISTANT_OFF_NOTE));

        // The direct data warning is translated in Russian and still names CrossFX.
        let ru = every_translation(ASSISTANT_DATA_WARNING)
            .into_iter()
            .find(|(code, _)| *code == "ru")
            .expect("Russian warning")
            .1;
        assert!(ru.contains("CrossFX"));
        assert_ne!(ru, ASSISTANT_DATA_WARNING);

        let mut window = Window::new(ThemeMode::Dark);
        let (_, shapes) = window.frame(&state, Vec::new());
        let painted: Vec<String> = crate::views::testing::texts(&shapes)
            .into_iter()
            .map(|(text, _, _)| text)
            .collect();
        assert!(painted.iter().any(|text| text == &tr(ASSISTANT_ALLOW)));
        assert!(painted.iter().any(|text| text == &tr(ASSISTANT_CONNECTION)));
        assert!(painted.iter().any(|text| text == &state.mcp_snippet));
        assert!(
            painted
                .iter()
                .any(|text| text == &tr(ASSISTANT_COPY_CONFIG))
        );

        let body = browser_body_rect(shown_pane());
        let ctx = test_context();
        let mut layout = None;
        frame(&ctx, |ui| {
            layout = Some(assistant_layout(
                ui.ctx(),
                &english,
                assistant_items(&english, &state),
                body.min,
                browser_column_width(body),
            ));
        });
        let layout = layout.expect("assistant layout");
        let rect_of = |wanted: &AssistantItem| {
            layout
                .items
                .iter()
                .find(|(item, _)| item == wanted)
                .map(|(_, rect)| *rect)
                .unwrap_or_else(|| panic!("no {wanted:?}"))
        };
        assert_eq!(
            Window::new(ThemeMode::Dark).click(&state, rect_of(&AssistantItem::Switch).center()),
            [SettingsAction::SetMcpEnabled(false)]
        );
        let copy_slot = rect_of(&AssistantItem::CopyButton);
        let copy_width = browser_button_width(&ctx, &tr(ASSISTANT_COPY_CONFIG), copy_slot.width());
        let copy_button =
            Rect::from_min_size(copy_slot.min, vec2(copy_width, ASSISTANT_BUTTON_HEIGHT));
        assert_eq!(
            Window::new(ThemeMode::Dark).click(&state, copy_button.center()),
            [SettingsAction::CopyMcpConfig]
        );
    }

    #[test]
    fn the_windows_applications_pane_shows_the_heading_lines_output_combos_and_force_dot() {
        use crate::state::{
            RULE_BY_APP_FRONT, RULE_BY_APP_HEADING, RULE_BY_APP_NO_APPS, RULE_BY_APP_ONE_PRESET,
        };
        let mut state = apps_state();
        state.platform = Platform::WINDOWS;
        state.apps[0].in_force = true;
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let palette = Palette::new(mode);
            let shapes = applications_shapes(&state, mode);
            let painted: Vec<String> = shapes
                .iter()
                .filter_map(|(shape, _)| match shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            for key in [
                RULE_BY_APP_HEADING,
                RULE_BY_APP_ONE_PRESET,
                RULE_BY_APP_FRONT,
            ] {
                assert!(
                    painted.iter().any(|text| text.as_str() == key),
                    "{mode:?}: {key:?} in {painted:?}"
                );
            }
            assert!(
                !painted.iter().any(|text| text == &tr("Input")),
                "{mode:?}: no input combos on Windows"
            );
            let combos = shapes
                .iter()
                .filter(|(shape, _)| match shape {
                    egui::Shape::Rect(rect) => {
                        (rect.rect.size()
                            - vec2(applications::PRESET_WIDTH, applications::COMBO_HEIGHT))
                        .length()
                            < 1e-3
                            && rect.fill != Color32::TRANSPARENT
                    }
                    _ => false,
                })
                .count();
            assert_eq!(
                combos,
                state.apps.len(),
                "{mode:?}: one output combo per row"
            );
            let dots = shapes
                .iter()
                .filter(|(shape, _)| match shape {
                    egui::Shape::Circle(circle) => {
                        circle.fill == palette.color(FxColor::SelectedRowOutline)
                    }
                    _ => false,
                })
                .count();
            assert_eq!(
                dots, 1,
                "{mode:?}: only the application in force has a filled dot"
            );
        }
        state.apps.clear();
        let shapes = applications_shapes(&state, ThemeMode::Dark);
        assert!(
            shapes.iter().any(|(shape, _)| match shape {
                egui::Shape::Text(text) => text.galley.text() == tr(RULE_BY_APP_NO_APPS),
                _ => false,
            }),
            "the empty list says W5"
        );
    }
}
