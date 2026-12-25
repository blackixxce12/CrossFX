//! Settings ▸ Browser's additions of 1.3.0 (`R-speed`): the wide speed range (R-10), the original
//! pitch (R-5), the reverb in Normal and Speed (R-11), the rules for sites (R-6), and the keys and
//! the badge on the page (R-7 to R-9).
//!
//! The pane itself is [`super::settings`]'s: one column of items, laid out and scrolled there.
//! This file gives the items of these groups, their heights, and draws them. Everything is off
//! until the user turns it on, and hidden with the speed modes: the pane shows none of it while
//! they are switched off, and «Like the original FxSound LLC» hides the whole tab.
//!
//! What the user has begun and not finished — an address half typed, a key being recorded — is
//! neither a setting nor the controller's: [`Editing`], kept by egui between two frames and gone
//! as soon as the pane is out of sight.

use super::settings::{
    BROWSER_BUTTON_GAP, BROWSER_BUTTON_HEIGHT, BROWSER_GAP, BROWSER_SLIDER_HEIGHT,
    BROWSER_SWITCH_HEIGHT, BROWSER_VALUE_HEIGHT, BrowserItem, BrowserTone, HOTKEY_KEYS,
    HOTKEY_NOT_SET, SettingsAction, SettingsState, browser_button_width, browser_text_style,
    browser_value_line, toggle_response,
};
use super::{
    DialogResponse, TextButton, draw_fitted, draw_truncated, draw_wrapped, normal_font, small_font,
};
use crate::assets::{AssetCache, FxImage};
use crate::speed::{Translate, from_hundredths, hundredths, rate_slider, rate_text};
use crate::theme::{FxColor, Palette};
use crate::widgets::FxComboBox;
use crate::widgets::icon_button::{self, IconButton};
use crossfx_core::i18n::tr;
use crossfx_core::page_tools::HOLD_RATE_RANGE;
use crossfx_core::site_rules::{MAX_SITE_RULES, normalise_site};
use crossfx_core::speed::RATE_STEP;
use crossfx_core::{PageAction, PageKey, PageTools, Settings, SiteRules, SpeedMode};
use egui::{
    Align2, Color32, Context, CornerRadius, CursorIcon, Id, Key, Rect, Role, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use std::collections::HashSet;

// ---------------------------------------------------------------------------------------------
// Texts
// ---------------------------------------------------------------------------------------------

/// Under the first switch while the power is off: everything of this tab waits for it.
pub const POWER_OFF: &str = "The power is off: players in the browser play at their own speed, \
                             and no mode, reverb, rule, key or badge works until it is on.";

/// R-10's switch.
pub const WIDE_RANGE: &str = "Wider speed range (0.25×–4×)";
/// The line under it.
pub const WIDE_RANGE_NOTE: &str = "Very fast speeds need a fast connection: when a player cannot \
                                   keep up, it goes back to its own speed.";
/// While an older script polls: it takes no speed outside its own range.
pub const WIDE_RANGE_NEEDS_SCRIPT: &str =
    "Speeds below 0.5× and above 2× need the newer browser script. Update it below.";

/// R-5's switch.
pub const KEEP_PITCH: &str = "Keep the original pitch";
/// The line under it.
pub const KEEP_PITCH_NOTE: &str = "The speed changes without making voices and music higher or \
                                   lower. Far from 1× the sound gets rougher.";

/// The caption over R-11's two switches, which are named as their modes are.
pub const REVERB_ALSO_IN: &str = "Also add the reverb in:";
/// The line under them.
pub const REVERB_ALSO_IN_NOTE: &str = "Videos and tracks in the browser then get the reverb, \
                                       speech too; live streams do not. Where the browser cannot \
                                       add it itself, CrossFX adds it to everything it plays.";
/// While an older script polls: it knows the reverb with a speed only.
pub const REVERB_NEEDS_SCRIPT: &str =
    "The reverb in Normal needs the newer browser script. Update it below.";
/// The modes that have such a switch, in their order.
pub const REVERB_ALSO_MODES: [SpeedMode; 2] = [SpeedMode::Original, SpeedMode::Speed];

/// R-6's heading.
pub const SITES: &str = "Sites";
/// What the list is for, and what no rule changes: the script leaves live streams alone.
pub const SITES_NOTE: &str = "A site added here has a speed mode of its own, whatever mode CrossFX \
                              is in. Live streams play as they are.";
/// How far a rule reaches.
pub const SITES_REACH: &str = "A rule also covers the site's subdomains and its players embedded \
                               in other pages. With the power off no rule applies.";
/// What a rule makes the script send (`browser::site_print` in `crossfx-app`).
pub const SITES_PRIVACY: &str = "While there is a rule, the script in each page with a player \
                                 also sends CrossFX, on this computer only, a keyed fingerprint \
                                 of the site's name: from it CrossFX can tell only whether the \
                                 site has a rule. Pages never see this list.";
/// While an older script polls: it sends no fingerprint, so no rule is found for it.
pub const SITES_NEED_SCRIPT: &str = "Site rules need the newer browser script. Update it below.";
/// The button that opens the form.
pub const ADD_SITE: &str = "Add a site…";
/// The form's field.
pub const SITE_ADDRESS: &str = "Site address";
/// The mode's list, in the form and in a rule: its name for a screen reader, and the form's
/// caption.
pub const SITE_MODE: &str = "Speed mode on this site";
/// Ticked, the rule follows the mode's speed; unticked, it has one of its own.
pub const MODES_OWN_SPEED: &str = "The mode's own speed";
/// The form's buttons.
pub const ADD: &str = "Add";
pub const CANCEL: &str = "Cancel";
/// The ✕ of a rule.
pub const REMOVE: &str = "Remove";
/// Why the form does not add a site. A home server's address opens in the browser all the same, so
/// it is said that such a one can have no rule, not that it is none.
pub const NOT_A_SITE: &str = "Type a site's name, such as example.com. IP addresses and names \
                              without a dot cannot have a rule.";
pub const SITE_TWICE: &str = "There is a rule for this site already";
/// [`MAX_SITE_RULES`] rules, or a longer list written by hand.
pub const SITES_FULL: &str = "The list is full: only the first %s rules work.";
/// A site the script never runs on ([`never_changed`]).
pub const NO_EFFECT: &str = "CrossFX never changes calls, messengers and game portals, so a rule \
                             has no effect there.";
/// A rule written by hand or by a later version.
pub const NOT_SUPPORTED: &str = "Not supported by this version";

/// R-7's heading.
pub const PAGE_KEYS: &str = "Keys on the page";
/// Where they work.
pub const PAGE_KEYS_NOTE: &str = "The keys work on the page where a player is, while the keyboard \
                                  is on that page. They change only that tab.";
/// What the last of them does (R-9).
pub const LOOP_NOTE: &str = "A–B repeat: the first press marks the start, the second the end, the \
                             third stops the repeat.";
/// A key is a place on the keyboard, whatever is printed on it.
pub const KEY_NAMES: &str = "Keys are named as on a US keyboard and work in any layout.";
/// The box that records.
pub const PRESS_A_KEY: &str = "Press a key";
/// While it records, and why a key was not taken. The numeric pad is spoken of because egui names
/// its digits, its - and its / as the main part's, while to a page they are other keys: pressed
/// here, one stands for a key that it is not.
pub const KEY_RULE: &str = "Only a letter, digit or sign, alone or with Shift. A digit, - or / of \
                            the numeric pad is saved as the same key of the main part and works \
                            only there.";
/// A key two actions would have; the first `%s` is the key.
pub const KEY_TAKEN: &str = "%s is already used: %s";
/// Their two buttons.
pub const SUGGESTED_KEYS: &str = "Use suggested keys";
pub const CLEAR_KEYS: &str = "Clear all";
/// The speed the Hold key gives.
pub const HOLD_SPEED: &str = "Speed while held";

/// R-8's switch.
pub const PAGE_BADGE: &str = "Show the CFX badge on pages with a player";
/// What it is for.
pub const PAGE_BADGE_NOTE: &str = "A small button with the current speed; a click on it opens the \
                                   speed and repeat controls for that tab.";
/// What it gives away.
pub const PAGE_BADGE_PRIVACY: &str =
    "Pages can see the badge and so tell that CrossFX is installed.";
/// While an older script polls.
pub const TOOLS_NEED_SCRIPT: &str =
    "The keys and the badge need the newer browser script. Update it below.";

// ---------------------------------------------------------------------------------------------
// Sites the script never runs on
// ---------------------------------------------------------------------------------------------

/// The script's `@exclude` lines for one site (`assets/browser/crossfx.user.js.in`).
///
/// A function and not a table: a table of strings in this crate is interface text to the audit of
/// the translations (`crossfx-core/tests/translations.rs`), and these are not to be translated.
const fn excluded_sites() -> [&'static str; 7] {
    [
        "meet.google.com",
        "teams.microsoft.com",
        "teams.live.com",
        "teams.cloud.microsoft",
        "web.telegram.org",
        "web.whatsapp.com",
        "app.slack.com",
    ]
}

/// Those for a site with its subdomains.
const fn excluded_with_subdomains() -> [&'static str; 7] {
    [
        "zoom.us",
        "discord.com",
        "itch.zone",
        "itch.io",
        "poki.com",
        "poki-gdn.com",
        "crazygames.com",
    ]
}

/// Whether the script never runs on `host`, so that a rule for it does nothing.
#[must_use]
pub fn never_changed(host: &str) -> bool {
    excluded_sites().contains(&host)
        || excluded_with_subdomains().iter().any(|site| {
            host.strip_suffix(site)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
}

// ---------------------------------------------------------------------------------------------
// What the user has begun
// ---------------------------------------------------------------------------------------------

/// The form under «Add a site…».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteDraft {
    /// What is typed: a name or a whole link.
    pub text: String,
    /// The mode the site is to have. Normal at first: keeping one site as it is, is the commonest
    /// rule.
    pub mode: SpeedMode,
    /// Its own speed, or the mode's.
    pub hundredths: Option<u32>,
    /// «Add» was pressed on this text: what is wrong with it is said from then on, and not while
    /// the first letters of an address are typed.
    pub tried: bool,
    /// The field has been given the keyboard.
    pub focused: bool,
}

impl Default for SiteDraft {
    fn default() -> Self {
        Self {
            text: String::new(),
            mode: SpeedMode::Original,
            hundredths: None,
            tried: false,
            focused: false,
        }
    }
}

/// Why the site of a [`SiteDraft`] cannot be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteProblem {
    NotASite,
    Twice,
    Full,
}

impl SiteDraft {
    /// Why this cannot be added to `rules`; the controller refuses the same without a word
    /// ([`SettingsAction::AddSiteRule`]).
    #[must_use]
    pub fn problem(&self, rules: &SiteRules) -> Option<SiteProblem> {
        let Some(site) = normalise_site(&self.text) else {
            return Some(SiteProblem::NotASite);
        };
        let rules = rules.as_slice();
        if rules
            .iter()
            .any(|rule| rule.host().as_ref() == Some(&site.host))
        {
            Some(SiteProblem::Twice)
        } else {
            (rules.len() >= MAX_SITE_RULES).then_some(SiteProblem::Full)
        }
    }
}

/// A key being recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recording {
    /// For what.
    pub action: PageAction,
    /// Why the last key pressed was not taken.
    pub refused: Option<KeyRefusal>,
}

/// Why a key is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRefusal {
    /// No page tool can have it: [`KEY_RULE`].
    Unusable,
    /// Another action has it.
    Used(PageKey, PageAction),
}

/// What the user has begun in the pane and not finished.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Editing {
    /// The form under «Add a site…», while it is open.
    pub draft: Option<SiteDraft>,
    /// The key box that listens, if one does.
    pub recording: Option<Recording>,
}

/// [`Editing`] between two frames, with the frame it was drawn in.
#[derive(Debug, Clone)]
struct Kept {
    editing: Editing,
    frame: u64,
}

impl Editing {
    fn id() -> Id {
        Id::unique("fx_browser_extras.editing")
    }

    /// What was begun by the last frame; nothing when the pane was not drawn in it, so that a tab
    /// or a window opened again starts afresh and no key box listens out of sight.
    #[must_use]
    pub fn load(ctx: &Context) -> Self {
        let now = ctx.cumulative_frame_nr();
        ctx.data(|data| data.get_temp::<Kept>(Self::id()))
            .filter(|kept| kept.frame + 1 >= now)
            .map(|kept| kept.editing)
            .unwrap_or_default()
    }

    /// Keep it for the next frame.
    pub fn store(self, ctx: &Context) {
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|data| {
            data.insert_temp(
                Self::id(),
                Kept {
                    editing: self,
                    frame,
                },
            );
        });
    }
}

// ---------------------------------------------------------------------------------------------
// The items
// ---------------------------------------------------------------------------------------------

/// An item of the pane that is drawn here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtraItem {
    /// [`WIDE_RANGE`].
    WideSwitch,
    /// [`KEEP_PITCH`].
    PitchSwitch,
    /// The switches of [`REVERB_ALSO_MODES`], side by side.
    ReverbSwitches,
    /// The rule at this place in the settings' list, a card of these parts.
    Rule(usize, Vec<CardPart>),
    /// «Add a site…».
    AddSite,
    /// The form it opens, a card too.
    Draft(Vec<CardPart>),
    /// What a page action is, and its key.
    KeyRow(PageAction),
    /// [`SUGGESTED_KEYS`] and [`CLEAR_KEYS`].
    KeyButtons,
    /// [`HOLD_SPEED`] and its slider.
    HoldSpeed,
    /// [`PAGE_BADGE`].
    BadgeSwitch,
}

/// A row of a site's card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardPart {
    /// The site and the ✕.
    Site,
    /// [`SITE_ADDRESS`] and the field.
    Field,
    /// [`SITE_MODE`]'s caption, in the form.
    ModeCaption,
    /// The mode's list, and the speed in force at its right.
    Mode,
    /// [`MODES_OWN_SPEED`].
    OwnSpeed,
    /// The slider of a speed of its own.
    Speed,
    /// Something to say of it.
    Line(String, BrowserTone),
    /// [`ADD`] and [`CANCEL`].
    Buttons,
}

fn text(text: String, tone: BrowserTone) -> BrowserItem {
    BrowserItem::Text { text, tone }
}

fn note(string: String) -> BrowserItem {
    text(string, BrowserTone::Note)
}

fn status(string: String) -> BrowserItem {
    text(string, BrowserTone::Status)
}

/// `line` while an older script than the additions need polls, and the update button is indeed
/// below: with no script that answers it is at the pane's top, and that is said there.
fn needs_script(state: &SettingsState, wanted: bool, line: String) -> Option<BrowserItem> {
    let browser = &state.browser;
    (wanted && browser.script_lacks_additions() && !browser.script_missing()).then(|| status(line))
}

/// What the first switch's note is followed by with the power off.
#[must_use]
pub fn power_items(tr: Translate<'_>, state: &SettingsState) -> Option<BrowserItem> {
    (!state.settings.power).then(|| status(tr(POWER_OFF)))
}

/// The wide range and the pitch, under the speed's own controls.
#[must_use]
pub fn speed_items(tr: Translate<'_>, state: &SettingsState) -> Vec<BrowserItem> {
    let mut items = vec![
        BrowserItem::Extra(ExtraItem::WideSwitch),
        note(tr(WIDE_RANGE_NOTE)),
    ];
    items.extend(needs_script(
        state,
        state.settings.speed_wide_range,
        tr(WIDE_RANGE_NEEDS_SCRIPT),
    ));
    items.push(BrowserItem::Extra(ExtraItem::PitchSwitch));
    items.push(note(tr(KEEP_PITCH_NOTE)));
    items
}

/// The reverb in Normal and Speed, under the reverb's own controls.
#[must_use]
pub fn reverb_items(tr: Translate<'_>, state: &SettingsState) -> Vec<BrowserItem> {
    let mut items = vec![
        text(tr(REVERB_ALSO_IN), BrowserTone::Heading),
        BrowserItem::Extra(ExtraItem::ReverbSwitches),
        note(tr(REVERB_ALSO_IN_NOTE)),
    ];
    items.extend(needs_script(
        state,
        state.settings.speed_reverb_in_normal,
        tr(REVERB_NEEDS_SCRIPT),
    ));
    items
}

/// The rules for sites, and the keys and the badge on the page, each group with its gap under it.
#[must_use]
pub fn page_items(tr: Translate<'_>, state: &SettingsState, editing: &Editing) -> Vec<BrowserItem> {
    let mut items = site_items(tr, state, editing);
    items.push(BrowserItem::Gap);
    items.extend(key_items(tr, state, editing));
    items.push(BrowserItem::Gap);
    items.push(BrowserItem::Extra(ExtraItem::BadgeSwitch));
    items.push(note(tr(PAGE_BADGE_NOTE)));
    items.push(note(tr(PAGE_BADGE_PRIVACY)));
    items.extend(needs_script(
        state,
        state.settings.page_tools.is_active(),
        tr(TOOLS_NEED_SCRIPT),
    ));
    items.push(BrowserItem::Gap);
    items
}

fn site_items(tr: Translate<'_>, state: &SettingsState, editing: &Editing) -> Vec<BrowserItem> {
    let rules = &state.settings.speed_site_rules;
    let mut items = vec![
        text(tr(SITES), BrowserTone::Heading),
        note(tr(SITES_NOTE)),
        note(tr(SITES_REACH)),
    ];
    // As `SiteRules::active` goes through them: a second rule for a site does not act.
    let mut seen = HashSet::new();
    for (index, rule) in rules.as_slice().iter().enumerate() {
        let mut parts = vec![CardPart::Site];
        if rule.is_supported() {
            let mode = rule.speed_mode().unwrap_or_default();
            mode_parts(&mut parts, mode, rule.rate.is_some());
            let host = rule.host().unwrap_or_default();
            if never_changed(&host) {
                parts.push(CardPart::Line(tr(NO_EFFECT), BrowserTone::Status));
            }
            if !seen.insert(host) {
                parts.push(CardPart::Line(tr(SITE_TWICE), BrowserTone::Status));
            }
        } else {
            parts.push(CardPart::Line(tr(NOT_SUPPORTED), BrowserTone::Status));
        }
        items.push(BrowserItem::Extra(ExtraItem::Rule(index, parts)));
    }
    items.extend(needs_script(
        state,
        !rules.as_slice().is_empty(),
        tr(SITES_NEED_SCRIPT),
    ));
    if rules.as_slice().len() >= MAX_SITE_RULES {
        items.push(status(full_line(tr)));
    } else if let Some(draft) = &editing.draft {
        items.push(BrowserItem::Extra(ExtraItem::Draft(draft_parts(
            tr, draft, rules,
        ))));
    } else {
        items.push(BrowserItem::Extra(ExtraItem::AddSite));
    }
    items.push(note(tr(SITES_PRIVACY)));
    items
}

fn full_line(tr: Translate<'_>) -> String {
    tr(SITES_FULL).replacen("%s", &MAX_SITE_RULES.to_string(), 1)
}

/// The rows of a card that say what the site does: the mode and, where it has a speed, whose.
fn mode_parts(parts: &mut Vec<CardPart>, mode: SpeedMode, own: bool) {
    parts.push(CardPart::Mode);
    if mode.is_rate_mode() {
        parts.push(CardPart::OwnSpeed);
        if own {
            parts.push(CardPart::Speed);
        }
    }
}

fn draft_parts(tr: Translate<'_>, draft: &SiteDraft, rules: &SiteRules) -> Vec<CardPart> {
    let mut parts = vec![CardPart::Field];
    let line = match draft.problem(rules) {
        Some(SiteProblem::NotASite) => draft.tried.then(|| tr(NOT_A_SITE)),
        Some(SiteProblem::Twice) => Some(tr(SITE_TWICE)),
        Some(SiteProblem::Full) => Some(full_line(tr)),
        None => normalise_site(&draft.text)
            .filter(|site| never_changed(&site.host))
            .map(|_| tr(NO_EFFECT)),
    };
    parts.extend(line.map(|line| CardPart::Line(line, BrowserTone::Status)));
    parts.push(CardPart::ModeCaption);
    mode_parts(&mut parts, draft.mode, draft.hundredths.is_some());
    parts.push(CardPart::Buttons);
    parts
}

fn key_items(tr: Translate<'_>, state: &SettingsState, editing: &Editing) -> Vec<BrowserItem> {
    let tools = &state.settings.page_tools;
    let mut items = vec![
        text(tr(PAGE_KEYS), BrowserTone::Heading),
        note(tr(PAGE_KEYS_NOTE)),
    ];
    for action in PageAction::ALL {
        items.push(BrowserItem::Extra(ExtraItem::KeyRow(action)));
        match editing.recording {
            Some(recording) if recording.action == action => {
                match recording.refused {
                    Some(KeyRefusal::Unusable) => items.push(status(tr(KEY_RULE))),
                    Some(KeyRefusal::Used(key, by)) => items.push(status(taken_line(tr, key, by))),
                    None => items.push(note(tr(KEY_RULE))),
                }
                items.push(note(tr(HOTKEY_KEYS)));
            }
            _ => items.extend(first_owner(tools, action).map(|(key, by)| {
                // Written so by hand: the page gives the key to the first of the two.
                status(taken_line(tr, key, by))
            })),
        }
    }
    items.push(BrowserItem::Extra(ExtraItem::KeyButtons));
    items.push(note(tr(LOOP_NOTE)));
    items.push(note(tr(KEY_NAMES)));
    items.push(BrowserItem::Extra(ExtraItem::HoldSpeed));
    items
}

/// The key of `action` with the action before it that has the same one and so has it on the page.
fn first_owner(tools: &PageTools, action: PageAction) -> Option<(PageKey, PageAction)> {
    let key = tools.key(action)?;
    let (owner, _) = tools.keys().find(|(_, other)| *other == key)?;
    (owner != action).then_some((key, owner))
}

fn taken_line(tr: Translate<'_>, key: PageKey, by: PageAction) -> String {
    tr(KEY_TAKEN)
        .replacen("%s", &key.label(), 1)
        .replacen("%s", &tr(by.label()), 1)
}

// ---------------------------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------------------------

/// A card's room around its rows, and its corner.
const CARD_PAD: f32 = 10.0;
const CARD_CORNER: u8 = 6;
/// The site's row.
const SITE_HEIGHT: f32 = 22.0;
/// The ✕'s side.
const REMOVE_SIDE: f32 = 18.0;
/// Seconds: a click on a ✕ sooner after another belongs to the same double click, as Windows
/// counts them by default. egui's own 0.3 s would let a slow one through.
const REMOVE_PAUSE: f64 = 0.5;
/// The address' field.
const FIELD_HEIGHT: f32 = 28.0;
/// The mode's list.
const MODE_HEIGHT: f32 = 28.0;
const MODE_WIDTH: f32 = 220.0;
/// A page key's row, and its box at the right.
const KEY_HEIGHT: f32 = 28.0;
const KEY_WIDTH: f32 = 160.0;
/// The most characters of an address: the longest site name is 253, and a link pasted whole may
/// carry a long path, which is cut.
const MAX_ADDRESS: usize = 4096;

/// A card's rows with their rectangles, from its top left `origin`, `width` wide with its padding,
/// and the card's height.
#[must_use]
pub fn card_layout(
    ctx: &Context,
    tr: Translate<'_>,
    parts: &[CardPart],
    origin: egui::Pos2,
    width: f32,
) -> (Vec<Rect>, f32) {
    let palette = Palette::new(crossfx_core::ThemeMode::Dark);
    let inner = width - 2.0 * CARD_PAD;
    let mut y = origin.y + CARD_PAD;
    let mut rects = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            y += BROWSER_GAP;
        }
        let height = match part {
            CardPart::Site => SITE_HEIGHT,
            CardPart::Field => BROWSER_VALUE_HEIGHT + 4.0 + FIELD_HEIGHT,
            CardPart::ModeCaption => BROWSER_VALUE_HEIGHT,
            CardPart::Mode => MODE_HEIGHT,
            CardPart::OwnSpeed => BROWSER_SWITCH_HEIGHT,
            CardPart::Speed => BROWSER_SLIDER_HEIGHT,
            CardPart::Line(line, tone) => {
                let (font, colour) = browser_text_style(*tone, palette);
                ctx.fonts_mut(|fonts| fonts.layout(line.clone(), font, colour, inner))
                    .size()
                    .y
            }
            CardPart::Buttons => button_row_height(ctx, &[tr(ADD), tr(CANCEL)], inner),
        };
        rects.push(Rect::from_min_size(
            pos2(origin.x + CARD_PAD, y),
            vec2(inner, height),
        ));
        y += height;
    }
    (rects, y + CARD_PAD - origin.y)
}

/// The height of `item` at `width`.
#[must_use]
pub fn height(ctx: &Context, tr: Translate<'_>, item: &ExtraItem, width: f32) -> f32 {
    match item {
        ExtraItem::WideSwitch
        | ExtraItem::PitchSwitch
        | ExtraItem::ReverbSwitches
        | ExtraItem::BadgeSwitch => BROWSER_SWITCH_HEIGHT,
        ExtraItem::Rule(_, parts) | ExtraItem::Draft(parts) => {
            card_layout(ctx, tr, parts, egui::Pos2::ZERO, width).1
        }
        ExtraItem::AddSite => BROWSER_BUTTON_HEIGHT,
        ExtraItem::KeyRow(_) => KEY_HEIGHT,
        ExtraItem::KeyButtons => {
            button_row_height(ctx, &[tr(SUGGESTED_KEYS), tr(CLEAR_KEYS)], width)
        }
        ExtraItem::HoldSpeed => BROWSER_VALUE_HEIGHT + 2.0 + BROWSER_SLIDER_HEIGHT,
    }
}

/// Text buttons from `rect`'s top left, left to right and on to a new row where the next one does
/// not fit.
#[must_use]
pub fn button_row(ctx: &Context, labels: &[String; 2], rect: Rect) -> [Rect; 2] {
    let size = |label: &str| {
        vec2(
            browser_button_width(ctx, label, rect.width()),
            BROWSER_BUTTON_HEIGHT,
        )
    };
    let first = Rect::from_min_size(rect.min, size(&labels[0]));
    let second = size(&labels[1]);
    let beside = first.right() + BROWSER_BUTTON_GAP;
    let at = if beside + second.x > rect.right() + 0.5 {
        pos2(rect.left(), first.bottom() + BROWSER_BUTTON_GAP)
    } else {
        pos2(beside, rect.top())
    };
    [first, Rect::from_min_size(at, second)]
}

fn button_row_height(ctx: &Context, labels: &[String; 2], width: f32) -> f32 {
    let row = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 0.0));
    button_row(ctx, labels, row)[1].bottom()
}

/// The two halves of [`ExtraItem::ReverbSwitches`]' row.
#[must_use]
pub fn reverb_switch_rects(row: Rect) -> [(SpeedMode, Rect); 2] {
    let (left, right) = row.split_left_right_at_fraction(0.5);
    [
        (REVERB_ALSO_MODES[0], left.with_max_x(left.right() - 4.0)),
        (REVERB_ALSO_MODES[1], right.with_min_x(right.left() + 4.0)),
    ]
}

/// The ✕ of a card's first row.
#[must_use]
pub fn remove_rect(row: Rect) -> Rect {
    Rect::from_center_size(
        pos2(row.right() - REMOVE_SIDE / 2.0, row.center().y),
        egui::Vec2::splat(REMOVE_SIDE),
    )
}

/// The mode's list in its row.
#[must_use]
pub fn mode_rect(row: Rect) -> Rect {
    Rect::from_min_size(row.min, vec2(MODE_WIDTH.min(row.width()), row.height()))
}

/// The box of a page key in its row.
#[must_use]
pub fn key_rect(row: Rect) -> Rect {
    row.with_min_x(row.right() - KEY_WIDTH)
}

// ---------------------------------------------------------------------------------------------
// Recording a key
// ---------------------------------------------------------------------------------------------

/// What the keyboard said to a box that records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    /// Escape.
    Cancel,
    /// Backspace or Delete: the action is to have no key.
    Clear,
    Key(PageKey),
    /// A key, or a chord, that no page tool can have.
    Unusable,
}

/// The `KeyboardEvent.code` of a key egui names by its place; `None` for every key a page tool
/// cannot have. Of the numeric pad's keys egui tells only the + from the main part's: its digits,
/// - and / come out as the main part's here, as [`KEY_RULE`] says.
fn page_code(key: Key) -> Option<String> {
    let sign = match key {
        Key::Backtick => "Backquote",
        Key::Minus => "Minus",
        Key::Equals => "Equal",
        Key::OpenBracket => "BracketLeft",
        Key::CloseBracket => "BracketRight",
        Key::Backslash => "Backslash",
        Key::IntlBackslash => "IntlBackslash",
        Key::Semicolon => "Semicolon",
        Key::Quote => "Quote",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Slash => "Slash",
        Key::Plus => "NumpadAdd",
        _ => {
            let name = key.name();
            let mut chars = name.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_uppercase() => Some(format!("Key{c}")),
                (Some(c), None) if c.is_ascii_digit() => Some(format!("Digit{c}")),
                _ => None,
            };
        }
    };
    Some(sign.to_owned())
}

/// The first thing `events` say to a box that records. A modifier or a lock alone says nothing
/// yet, and neither does a key that is held down from before.
fn heard(events: &[egui::Event]) -> Option<Heard> {
    events.iter().find_map(|event| match event {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat: false,
            modifiers,
        } => match key {
            Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
            | Key::CapsLock
            | Key::NumLock
            | Key::ScrollLock => None,
            Key::Escape => Some(Heard::Cancel),
            Key::Backspace | Key::Delete if modifiers.is_none() => Some(Heard::Clear),
            _ => Some(
                // By its place alone. What a layout calls the key is no code: on a keyboard egui
                // does not know the place of, a name would be a guess.
                physical_key
                    .filter(|_| !(modifiers.ctrl || modifiers.alt || modifiers.command))
                    .and_then(page_code)
                    .and_then(|code| PageKey::new(&code, modifiers.shift))
                    .map_or(Heard::Unusable, Heard::Key),
            ),
        },
        // What egui makes of Ctrl+C, Ctrl+X and Ctrl+V.
        egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) => Some(Heard::Unusable),
        _ => None,
    })
}

fn key_box_id(id: Id, action: PageAction) -> Id {
    id.with(("page-key", action))
}

/// Before the pane is drawn: a box that records takes everything the keyboard says, so that Tab,
/// Enter and Escape mean nothing to the window meanwhile. It stops when the keyboard has gone
/// from it, by a click elsewhere.
pub(super) fn listen(
    ui: &Ui,
    tools: &PageTools,
    editing: &mut Editing,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let Some(recording) = editing.recording.as_mut() else {
        return;
    };
    let action = recording.action;
    let own = key_box_id(id, action);
    if !ui.is_enabled() || !ui.memory(|memory| memory.has_focus(own)) {
        editing.recording = None;
        return;
    }
    ui.memory_mut(|memory| {
        memory.set_focus_lock_filter(
            own,
            egui::EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            },
        );
    });
    let said = ui.input_mut(|input| {
        let said = heard(&input.events);
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key { .. }
                    | egui::Event::Text(_)
                    | egui::Event::Copy
                    | egui::Event::Cut
                    | egui::Event::Paste(_)
            )
        });
        said
    });
    match said {
        None => {}
        Some(Heard::Cancel) => editing.recording = None,
        Some(Heard::Clear) => {
            response.push(SettingsAction::SetPageKey(action, None));
            editing.recording = None;
        }
        Some(Heard::Unusable) => recording.refused = Some(KeyRefusal::Unusable),
        Some(Heard::Key(key)) => {
            if let Some(by) = tools.used_by(action, key) {
                recording.refused = Some(KeyRefusal::Used(key, by));
            } else {
                response.push(SettingsAction::SetPageKey(action, Some(key)));
                editing.recording = None;
            }
        }
    }
}

/// After the pane is drawn, and an open list in it has had its Escape: with the form open, Escape
/// closes the form and not the window.
pub(super) fn escape(ui: &Ui, editing: &mut Editing) {
    if editing.draft.is_some()
        && ui.is_enabled()
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape))
    {
        editing.draft = None;
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

/// Bring a control that the keyboard has just come to into sight, and show that it has it.
fn focus_mark(ui: &Ui, control: &egui::Response, rect: Rect, palette: Palette) {
    if control.gained_focus() {
        control.scroll_to_me(None);
    }
    if control.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(5),
            Stroke::new(1.0, palette.color(FxColor::HighlightedText)),
            StrokeKind::Outside,
        );
    }
}

/// A switch, called `name` to a screen reader. Whether it was pressed.
#[allow(clippy::too_many_arguments)]
fn switch(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    name: &str,
    on: bool,
    palette: Palette,
    id: Id,
) -> bool {
    let shown = toggle_response(ui, rect, label, on, true, palette, id);
    shown.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, name));
    let side = super::settings::TICK_BOX_SIDE;
    let tick = Align2::LEFT_CENTER.align_size_within_rect(egui::Vec2::splat(side), rect);
    focus_mark(ui, &shown, tick.expand(1.0), palette);
    shown.clicked()
}

/// A text button, with the same marks.
fn button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    enabled: bool,
    palette: Palette,
    id: Id,
) -> egui::Response {
    let shown = TextButton::new(label)
        .enabled(enabled)
        .show(ui, rect, palette, id);
    shown.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    focus_mark(ui, &shown, rect.shrink(1.0), palette);
    shown
}

/// A slider over the whole of `rect`, `caption` to a screen reader with the value as `text` says
/// it. Whether it moved.
pub(super) fn slider(
    ui: &mut Ui,
    rect: Rect,
    slider: egui::Slider<'_>,
    caption: &str,
    value: f64,
    text: &str,
) -> bool {
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.spacing_mut().slider_width = rect.width();
        let shown = ui.add(slider);
        shown.widget_info(|| {
            let mut info = WidgetInfo::slider(true, value, caption);
            info.current_text_value = Some(text.to_owned());
            info
        });
        if shown.gained_focus() {
            shown.scroll_to_me(None);
        }
        shown.changed()
    })
    .inner
}

/// Draw `item` in `rect` and report what was done with it.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut Ui,
    item: &ExtraItem,
    rect: Rect,
    state: &SettingsState,
    editing: &mut Editing,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let settings = &state.settings;
    let mut plain_switch = |ui: &mut Ui, label: &str, on: bool, action: SettingsAction| {
        let id = id.with(("extra-switch", &action_name(&action)));
        if switch(ui, rect, label, label, on, palette, id) {
            response.push(action);
        }
    };
    match item {
        ExtraItem::WideSwitch => {
            let on = settings.speed_wide_range;
            plain_switch(
                ui,
                &tr(WIDE_RANGE),
                on,
                SettingsAction::SetSpeedWideRange(!on),
            );
        }
        ExtraItem::PitchSwitch => {
            let on = settings.speed_keep_pitch;
            plain_switch(
                ui,
                &tr(KEEP_PITCH),
                on,
                SettingsAction::SetSpeedKeepPitch(!on),
            );
        }
        ExtraItem::BadgeSwitch => {
            let on = settings.page_tools.badge();
            plain_switch(ui, &tr(PAGE_BADGE), on, SettingsAction::SetPageBadge(!on));
        }
        ExtraItem::ReverbSwitches => {
            for (mode, rect) in reverb_switch_rects(rect) {
                let on = settings.mode_has_reverb(mode);
                let label = tr(mode.label());
                let name = format!("{} {label}", tr(REVERB_ALSO_IN));
                let id = id.with(("reverb-in", mode.key()));
                if switch(ui, rect, &label, &name, on, palette, id) {
                    response.push(SettingsAction::SetModeReverb { mode, on: !on });
                }
            }
        }
        ExtraItem::Rule(index, parts) => {
            rule_card(
                ui, *index, parts, rect, settings, palette, assets, id, response,
            );
        }
        ExtraItem::AddSite => {
            let label = tr(ADD_SITE);
            let width = browser_button_width(ui.ctx(), &label, rect.width());
            let at = Rect::from_min_size(rect.min, vec2(width, rect.height()));
            if button(ui, at, &label, true, palette, id.with("add-site")).clicked() {
                editing.draft = Some(SiteDraft::default());
            }
        }
        ExtraItem::Draft(parts) => {
            draft_card(
                ui, parts, rect, settings, editing, palette, assets, id, response,
            );
        }
        ExtraItem::KeyRow(action) => {
            key_row(ui, *action, rect, settings, editing, palette, id);
        }
        ExtraItem::KeyButtons => {
            let tools = &settings.page_tools;
            let labels = [tr(SUGGESTED_KEYS), tr(CLEAR_KEYS)];
            let rects = button_row(ui.ctx(), &labels, rect);
            let suggested = PageAction::ALL
                .iter()
                .all(|&action| tools.key(action) == Some(action.suggested()));
            let any = PageAction::ALL
                .iter()
                .any(|&action| tools.key(action).is_some());
            for (index, (enabled, action)) in [
                (!suggested, SettingsAction::UseSuggestedPageKeys),
                (any, SettingsAction::ClearPageKeys),
            ]
            .into_iter()
            .enumerate()
            {
                let id = id.with(("page-keys", index));
                if button(ui, rects[index], &labels[index], enabled, palette, id).clicked() {
                    response.push(action);
                }
            }
        }
        ExtraItem::HoldSpeed => {
            let rate = settings.page_tools.hold_rate();
            let caption = tr(HOLD_SPEED);
            let shown = rate_text(rate);
            let line = rect.with_max_y(rect.top() + BROWSER_VALUE_HEIGHT);
            browser_value_line(ui, line, &caption, &shown, palette);
            let mut value = rate;
            let bar = egui::Slider::new(&mut value, HOLD_RATE_RANGE)
                .step_by(RATE_STEP)
                .logarithmic(true)
                .show_value(false);
            let below = rect.with_min_y(line.bottom() + 2.0);
            let moved = slider(ui, below, bar, &caption, rate, &shown);
            if moved && hundredths(value) != hundredths(rate) {
                response.push(SettingsAction::SetPageHoldRate(hundredths(value)));
            }
        }
    }
}

/// What tells one plain switch's id from another's: which it is, not which way it goes.
const fn action_name(action: &SettingsAction) -> &'static str {
    match action {
        SettingsAction::SetSpeedWideRange(_) => "wide",
        SettingsAction::SetSpeedKeepPitch(_) => "pitch",
        _ => "badge",
    }
}

/// A card's outline: the panes' own backgrounds are too near each other to tell one site from the
/// next by a fill.
fn card(ui: &Ui, rect: Rect, palette: Palette) {
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(CARD_CORNER),
        Stroke::new(1.0, palette.divider()),
        StrokeKind::Inside,
    );
}

/// What a site does, as a card shows and changes it.
#[derive(Clone, Copy)]
struct SitePlays {
    mode: SpeedMode,
    /// Its own speed; `None` is the mode's.
    own: Option<f64>,
}

/// What the user did with the rows of [`mode_parts`].
enum SiteChange {
    Mode(SpeedMode),
    Speed(Option<u32>),
}

/// Draw one of [`mode_parts`]' rows of the site called `site`.
#[allow(clippy::too_many_arguments)]
fn mode_part(
    ui: &mut Ui,
    part: &CardPart,
    row: Rect,
    plays: SitePlays,
    site: &str,
    settings: &Settings,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
) -> Option<SiteChange> {
    let SitePlays { mode, own } = plays;
    let wide = settings.speed_wide_range;
    let own = own.and_then(|rate| mode.snap_rate_in(rate, wide));
    let rate = own.or_else(|| settings.speed_rates().rate(mode));
    match part {
        CardPart::Mode => {
            let labels = SpeedMode::ALL.map(|mode| tr(mode.label()));
            let selected = SpeedMode::ALL.iter().position(|&other| other == mode);
            let at = mode_rect(row);
            let (list, picked) = FxComboBox::new(&labels, selected).keyboard(true).show(
                ui,
                at,
                palette,
                assets,
                id.with("mode"),
            );
            list.widget_info(|| {
                let name = format!("{site}, {}: {}", tr(SITE_MODE), tr(mode.label()));
                WidgetInfo::labeled(Role::ComboBox, true, name)
            });
            if list.gained_focus() {
                list.scroll_to_me(None);
            }
            if let Some(rate) = rate {
                ui.painter().text(
                    row.right_center(),
                    Align2::RIGHT_CENTER,
                    rate_text(rate),
                    crate::theme::semibold(13.0),
                    palette.color(FxColor::HighlightedText),
                );
            }
            picked
                .map(|index| SpeedMode::ALL[index])
                .filter(|&picked| picked != mode)
                .map(SiteChange::Mode)
        }
        CardPart::OwnSpeed => {
            let label = tr(MODES_OWN_SPEED);
            let name = format!("{site}, {label}");
            switch(
                ui,
                row,
                &label,
                &name,
                own.is_none(),
                palette,
                id.with("own"),
            )
            // Unticked, the site keeps the speed it had: the slider starts from there.
            .then(|| {
                SiteChange::Speed(if own.is_none() {
                    rate.map(hundredths)
                } else {
                    None
                })
            })
        }
        CardPart::Speed => {
            let rate = rate?;
            let mut value = rate;
            let bar = rate_slider(&mut value, mode, wide)?;
            let caption = format!("{site}, {}", tr("Playback speed"));
            let moved = slider(ui, row, bar, &caption, rate, &rate_text(rate));
            (moved && hundredths(value) != hundredths(rate))
                .then(|| SiteChange::Speed(Some(hundredths(value))))
        }
        _ => None,
    }
}

/// Whether this click on a rule's ✕ is one of its own, and not the next of a double click whose
/// first has removed a rule: the card below has come up under the pointer since, and there is
/// neither a question nor an undo. `last` keeps when a ✕ was last clicked.
fn first_of_its_series(ui: &Ui, last: Id) -> bool {
    let now = ui.input(|input| input.time);
    let before = ui.data_mut(|data| {
        let before = data.get_temp::<f64>(last);
        data.insert_temp(last, now);
        before
    });
    before.is_none_or(|before| now - before >= REMOVE_PAUSE)
}

/// The rule at `index` of the settings' list.
#[allow(clippy::too_many_arguments)]
fn rule_card(
    ui: &mut Ui,
    index: usize,
    parts: &[CardPart],
    rect: Rect,
    settings: &Settings,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let rules = settings.speed_site_rules.as_slice();
    let Some(rule) = rules.get(index) else {
        return;
    };
    let last_click = id.with("site-rule-removed");
    // By its site and not by its place, which the next rule takes when this one goes: what the
    // window knows of a card, the keyboard's focus first, is not to pass to another site's. Only a
    // file written by hand has a site twice.
    let twin = rules[..index]
        .iter()
        .filter(|other| other.site == rule.site)
        .count();
    let id = id.with(("site-rule", rule.site.as_str(), twin));
    card(ui, rect, palette);
    let (rows, _) = card_layout(ui.ctx(), &tr, parts, rect.min, rect.width());
    let plays = SitePlays {
        mode: rule.speed_mode().unwrap_or_default(),
        own: rule.rate,
    };
    for (part, row) in parts.iter().zip(rows) {
        match part {
            CardPart::Site => {
                let remove = remove_rect(row);
                let name = format!("{}: {}", tr(REMOVE), rule.site);
                let cross = IconButton::new(FxImage::RemoveButton)
                    .min_hit_size(REMOVE_SIDE)
                    .tooltip(&tr(REMOVE))
                    .hide_tooltips(settings.hide_help_tooltips)
                    .show(ui, remove, palette, assets, id.with("remove"));
                cross.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                focus_mark(ui, &cross, remove, palette);
                if cross.clicked() && first_of_its_series(ui, last_click) {
                    response.push(SettingsAction::RemoveSiteRule(index));
                    // Else a twin, which takes this card's id, would take the focus with it, and
                    // a key still held down would remove it too.
                    cross.surrender_focus();
                }
                site_name(
                    ui,
                    &rule.site,
                    row.with_max_x(remove.left() - 8.0),
                    palette,
                    id,
                );
            }
            CardPart::Line(line, tone) => {
                let (font, colour) = browser_text_style(*tone, palette);
                draw_wrapped(ui.painter(), line, font, colour, row);
            }
            _ => {
                let change = mode_part(
                    ui, part, row, plays, &rule.site, settings, palette, assets, id,
                );
                response.actions.extend(change.map(|change| match change {
                    SiteChange::Mode(mode) => SettingsAction::SetSiteRuleMode(index, mode),
                    SiteChange::Speed(speed) => SettingsAction::SetSiteRuleRate(index, speed),
                }));
            }
        }
    }
}

/// A site's name on its card; one too long for it is cut, and whole in its tip, whatever is said
/// of the help tips: it is no help, it is the name.
fn site_name(ui: &Ui, site: &str, rect: Rect, palette: Palette, id: Id) {
    let colour = palette.color(FxColor::HighlightedText);
    // An entry without one, written by hand.
    let site = if site.trim().is_empty() { "—" } else { site };
    let font = super::fitted_font(ui.ctx(), site, normal_font(), rect.width());
    let whole = crate::widgets::combo::shows_whole(ui.painter(), site, font.clone(), rect.width());
    draw_truncated(ui.painter(), site, font, colour, rect, Align2::LEFT_CENTER);
    if !whole {
        ui.interact(rect, id.with("site"), Sense::hover())
            .on_hover_text(icon_button::tooltip_text(site, palette));
    }
}

/// The form under «Add a site…».
#[allow(clippy::too_many_arguments)]
fn draft_card(
    ui: &mut Ui,
    parts: &[CardPart],
    rect: Rect,
    settings: &Settings,
    editing: &mut Editing,
    palette: Palette,
    assets: &mut AssetCache,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let Some(draft) = &mut editing.draft else {
        return;
    };
    let id = id.with("site-draft");
    card(ui, rect, palette);
    let (rows, _) = card_layout(ui.ctx(), &tr, parts, rect.min, rect.width());
    let (mut add, mut cancel) = (false, false);
    for (part, row) in parts.iter().zip(rows) {
        match part {
            CardPart::Field => add |= address_field(ui, draft, row, palette, id),
            CardPart::ModeCaption => {
                draw_fitted(
                    ui.painter(),
                    &tr(SITE_MODE),
                    crate::theme::regular(13.0),
                    palette.color(FxColor::DefaultText),
                    row,
                    Align2::LEFT_CENTER,
                );
            }
            CardPart::Line(line, tone) => {
                let (font, colour) = browser_text_style(*tone, palette);
                draw_wrapped(ui.painter(), line, font, colour, row);
            }
            CardPart::Buttons => {
                let labels = [tr(ADD), tr(CANCEL)];
                let [first, second] = button_row(ui.ctx(), &labels, row);
                add |= button(ui, first, &labels[0], true, palette, id.with("add")).clicked();
                cancel = button(ui, second, &labels[1], true, palette, id.with("cancel")).clicked();
            }
            _ => {
                let plays = SitePlays {
                    mode: draft.mode,
                    own: draft.hundredths.map(from_hundredths),
                };
                let site = tr(ADD_SITE);
                match mode_part(ui, part, row, plays, &site, settings, palette, assets, id) {
                    Some(SiteChange::Mode(mode)) => {
                        draft.mode = mode;
                        // As a rule's: a speed of Slowed is none of Speed's.
                        draft.hundredths = None;
                    }
                    Some(SiteChange::Speed(speed)) => draft.hundredths = speed,
                    None => {}
                }
            }
        }
    }
    if add {
        if draft.problem(&settings.speed_site_rules).is_none() {
            response.push(SettingsAction::AddSiteRule {
                site: draft.text.trim().to_owned(),
                mode: draft.mode,
                hundredths: draft.hundredths,
            });
            editing.draft = None;
            return;
        }
        draft.tried = true;
        // Back to what is to be put right.
        draft.focused = false;
    }
    if cancel {
        editing.draft = None;
    }
}

/// The address' caption and field. Whether Enter was pressed in it.
fn address_field(ui: &mut Ui, draft: &mut SiteDraft, row: Rect, palette: Palette, id: Id) -> bool {
    let caption = tr(SITE_ADDRESS);
    let line = row.with_max_y(row.top() + BROWSER_VALUE_HEIGHT);
    draw_fitted(
        ui.painter(),
        &caption,
        crate::theme::regular(13.0),
        palette.color(FxColor::DefaultText),
        line,
        Align2::LEFT_CENTER,
    );
    let named = ui.interact(line, id.with("caption"), Sense::hover());
    named.widget_info(|| WidgetInfo::labeled(Role::Label, true, &caption));

    let field = row.with_min_y(row.bottom() - FIELD_HEIGHT);
    ui.painter().rect_filled(
        field,
        CornerRadius::same(5),
        palette.color(FxColor::ControlBackground),
    );
    let inner = field.shrink2(vec2(8.0, 2.0));
    let edit = ui
        .place(
            inner,
            egui::TextEdit::singleline(&mut draft.text)
                .id(id.with("address"))
                .font(normal_font())
                .text_color(palette.color(FxColor::DefaultText))
                .char_limit(MAX_ADDRESS)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .align(Align2::LEFT_CENTER)
                .min_size(inner.size())
                .desired_width(inner.width()),
        )
        .labelled_by(named.id);
    if !draft.focused {
        edit.request_focus();
        edit.scroll_to_me(None);
        draft.focused = true;
    }
    if edit.changed() {
        draft.tried = false;
    }
    let border = if edit.has_focus() {
        palette.color(FxColor::HighlightedText)
    } else {
        palette.divider()
    };
    ui.painter().rect_stroke(
        field,
        CornerRadius::same(5),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
}

/// A page action's name and the box with its key: a click, or Enter or Space with the focus in
/// it, records, as in Settings ▸ General ▸ "Keyboard shortcuts".
fn key_row(
    ui: &mut Ui,
    action: PageAction,
    row: Rect,
    settings: &Settings,
    editing: &mut Editing,
    palette: Palette,
    id: Id,
) {
    let label = tr(action.label());
    let field = key_rect(row);
    draw_fitted(
        ui.painter(),
        &label,
        small_font(),
        palette.color(FxColor::DefaultText),
        row.with_max_x(field.left() - 8.0),
        Align2::LEFT_CENTER,
    );
    let recording = editing
        .recording
        .is_some_and(|recording| recording.action == action);
    let key = settings.page_tools.key(action);
    let shown = if recording {
        tr(PRESS_A_KEY)
    } else {
        key.map_or_else(|| tr(HOTKEY_NOT_SET), PageKey::label)
    };
    let placed = ui.interact(field, key_box_id(id, action), Sense::click());
    placed.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{label}: {shown}")));
    if placed.gained_focus() {
        placed.scroll_to_me(None);
    }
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
    let colour: Color32 = palette.color(if recording || key.is_none() {
        FxColor::HintText
    } else {
        FxColor::DefaultText
    });
    draw_fitted(
        ui.painter(),
        &shown,
        small_font(),
        colour,
        field.shrink2(vec2(8.0, 0.0)),
        Align2::CENTER_CENTER,
    );
    if placed.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if placed.clicked() {
        editing.recording = (!recording).then_some(Recording {
            action,
            refused: None,
        });
        placed.request_focus();
    }
}

#[cfg(test)]
mod tests;
