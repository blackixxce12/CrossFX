//! The calibration of speakers and headphones (AGENTS.md 3.13, design §5): the channel check.
//!
//! A pane over Settings, as the microphone's wizard is: a titled [`DialogChrome`] over a dimmed
//! backdrop. Its pages are the design's (§5.2): what is saved for the device, who listens, which
//! side each channel is heard from, the phase of a pair of separate speakers, the middle, and the
//! end with Save and Cancel. Until Save, everything is a preview; Cancel puts back what was there.
//!
//! ## Pure view
//!
//! [`OutputCalibrationDialog`] borrows an [`OutputCalibrationView`] and returns what the user
//! pressed ([`OcAction`]). The test sound, its cap and its steps, the answers and what they mean,
//! the preview and the saving are the application's state machine (`crossfx-app`'s
//! `output_calibration`); nothing here sees a meter, a clock or the settings. Messages arrive
//! translated.
//!
//! ## Keyboard
//!
//! Tab goes from control to control, Space and Enter press the one in focus — a play button plays
//! — and the arrows move a slider in focus by half a decibel. Escape is [`OcAction::Escape`]: the
//! application stops a sound that plays with it, and closes the window with a second one. Every
//! control carries its name for a screen reader.

use super::{
    DialogChrome, DialogResponse, TextButton, draw_truncated, draw_wrapped, normal_font, small_font,
};
use crate::assets::AssetCache;
use crate::theme::{FxColor, Palette};
use crossfx_core::i18n::{tr, tr_args};
use egui::{
    Align2, CornerRadius, Id, Key, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
    pos2, vec2,
};

// =============================================================================================
// The words
// =============================================================================================

/// Settings ▸ Audio's button, and the window's title.
pub const CALIBRATE: &str = "Calibrate…";
pub const TITLE: &str = "Speaker and headphone calibration";
pub const NOTHING_SAVED: &str = "Nothing is saved for this device.";
/// The start page and Settings > Audio's tooltip, for an entry whose two switches are off.
pub const SAVED_OFF: &str = "The calibration saved for this device is switched off.";
pub const CHANNEL_CHECK: &str = "Channel check";
pub const HEADPHONE_PROFILE: &str = "Headphone profile";
pub const REMOVE_CALIBRATION: &str = "Remove calibration";
pub const OTHER_DEVICES: &str = "Other devices";
pub const LISTENING_WITH: &str = "What are you listening with?";
pub const LISTEN_HEADPHONES: &str = "Headphones";
pub const SEPARATE_SPEAKERS: &str = "Separate speakers";
pub const BUILT_IN_SPEAKERS: &str = "Speakers in a laptop or monitor";
pub const PAUSE_OTHER: &str = "Pause other sound. The test starts quietly.";
pub const PLAY: &str = "Play the sound";
pub const STOP: &str = "Stop the sound";
pub const LOUDER: &str = "Louder";
pub const WHERE_HEARD: &str = "Where did you hear it?";
pub const ON_THE_LEFT: &str = "On the left";
pub const ON_THE_RIGHT: &str = "On the right";
pub const IN_THE_MIDDLE: &str = "In the middle";
pub const HEAR_NOTHING: &str = "I hear nothing";
pub const TURN_UP: &str = "Turn the volume up and try again.";
pub const SEEMS_SILENT: &str = "This channel seems to be silent. Check the cable.";
pub const NO_SUBWOOFER: &str = "Without a subwoofer this is normal.";
pub const SWAPPED: &str = "Left and right are swapped. CrossFX can swap them back.";
pub const SWAP_SIDES: &str = "Swap sides";
pub const DO_NOT_MATCH: &str = "The answers do not match. Try again.";
pub const ONE_SPEAKER: &str =
    "This device plays both sides through one speaker, so there is nothing to balance.";
pub const WHICH_FULLER: &str = "Which sound is fuller and comes from the middle?";
pub const FIRST: &str = "First";
pub const SECOND: &str = "Second";
pub const NO_DIFFERENCE: &str = "No difference";
pub const WRONG_WAY_ROUND: &str = "One speaker seems to be connected the wrong way round (plus and \
                                   minus swapped). CrossFX can correct it.";
pub const WITHOUT_CORRECTION: &str = "Without the correction";
pub const WITH_CORRECTION: &str = "With the correction";
pub const USE_CORRECTION: &str = "Use the correction";
/// The last page's list of what will be saved: the sides swapped back, a polarity turned (%s is
/// the speaker's name).
pub const SIDES_SWAPPED: &str = "Left and right swapped back";
pub const POLARITY_CORRECTED: &str = "Polarity corrected: %s";
/// The middle page of a device whose channels are not named left and right.
pub const NO_SIDES: &str = "CrossFX cannot tell which channel is left and which is right.";
pub const PLACE_EQUALLY: &str = "Place both speakers equally far from you.";
pub const MOVE_SLIDER: &str = "Move the slider until the sound is in the middle.";
pub const LARGE_DIFFERENCE: &str = "The difference is large. Check where the speakers stand.";
pub const BALANCE_OFF_CENTRE: &str =
    "Balance in CrossFX is not in the middle. The test sound follows it.";
pub const PROCESSED_BY: &str = "%s is processing the sound of this device. Switch it off for the \
                                check.";
pub const NO_HEADPHONES_HERE: &str = "I do not plug headphones into this device.";
pub const SAME_FOR_HEADPHONES: &str =
    "Headphones plugged into this device may get the same calibration.";
pub const SOUND_MUTED: &str = "The sound is muted. Turn it on and try again.";
pub const ABOVE_FULL: &str = "Set the device's volume to 100 % or less and try again.";
pub const COULD_NOT_PLAY: &str = "CrossFX could not play the test sound.";
pub const TOO_MANY: &str = "Too many saved devices. Remove one first.";
pub const ORIGINAL_SOUND: &str =
    "The calibration is off while \"Like the original FxSound LLC\" includes the sound.";
pub const CHECK_DONE: &str = "The check is done. Save it for this device?";
pub const NOTHING_CHANGED: &str = "The check found nothing to change.";
pub const NEXT: &str = "Next";
pub const BACK: &str = "Back";
/// A channel at a position the calibration does not name.
pub const CHANNEL_N: &str = "Channel %s";

// The headphone profile (K2, design §2 and §5.2).
/// The start page's way to the profile's page.
pub const OPEN_PROFILE: &str = "Headphone profile…";
pub const PROFILE_INTRO: &str =
    "Evens out the sound of your headphones. Presets work on top of it.";
pub const PROFILE_STEP_1: &str = "1. Open autoeq.app and find your headphones. If there are \
                                  several entries, take the first one with exactly your model's name.";
pub const PROFILE_STEP_2: &str = "2. In \"Select equalizer app\" choose \"EqualizerAPO \
                                  ParametricEq\" and press the download arrow. You do not need to \
                                  install Equalizer APO.";
pub const PROFILE_STEP_3: &str = "3. Choose the downloaded file here.";
pub const OPEN_AUTOEQ: &str = "Open autoeq.app";
pub const CHOOSE_FILE: &str = "Choose the file…";
pub const DROP_OR_PASTE: &str = "You can also drop the file on this window or paste its text.";
pub const NOT_EVERY_MODEL: &str =
    "Not every model is listed. A profile for another model will not fit.";
pub const PROFILE_QUIETER: &str = "The sound is quieter with the profile: this headroom keeps \
                                   loud passages clean. Turn the volume up if you need to.";
pub const LOUDER_WITHOUT: &str = "Without the profile the sound will be louder by about %s dB.";
pub const HOLD_TO_COMPARE: &str = "Hold to compare";
pub const REMOVE_PROFILE: &str = "Remove the profile";
pub const SPEAKERS_TOO: &str =
    "If speakers play through this device too, they get the profile as well.";
pub const LINE_NOT_SUPPORTED: &str = "CrossFX cannot use this file: line %s is not supported.";
pub const GRAPHIC_EQ: &str =
    "This is a graphic equalizer file. Choose \"EqualizerAPO ParametricEq\" on the site.";
pub const LOWERS_TOO_MUCH: &str = "This profile lowers the sound too much.";
pub const TOO_MANY_FILTERS: &str = "This profile has more than %s filters.";
pub const NOT_A_PROFILE: &str = "This file is not a headphone profile.";
pub const COULD_NOT_READ: &str = "CrossFX could not read this file.";

/// What each channel is called, by its position's settings key (`crossfx_core::calibration::
/// Position::name`); `None` for a position without a name of its own.
#[must_use]
pub fn position_label(key: &str) -> Option<String> {
    match key {
        "MONO" => Some(tr("Mono")),
        "FL" => Some(tr("Front left")),
        "FR" => Some(tr("Front right")),
        "FC" => Some(tr("Centre")),
        "LFE" => Some(tr("Subwoofer")),
        "SL" => Some(tr("Side left")),
        "SR" => Some(tr("Side right")),
        "RL" => Some(tr("Rear left")),
        "RR" => Some(tr("Rear right")),
        "RC" => Some(tr("Rear centre")),
        "FLC" => Some(tr("Front left of centre")),
        "FRC" => Some(tr("Front right of centre")),
        "TC" => Some(tr("Top centre")),
        _ => None,
    }
}

// =============================================================================================
// The view model
// =============================================================================================

/// The window's pages (design §5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OcPage {
    Start,
    Listening,
    Sides,
    Phase,
    Middle,
    Done,
    /// The headphone profile (K2), opened from the start page.
    Profile,
}

/// Who listens, by the user's answer on the second page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Listener {
    Headphones,
    SeparateSpeakers,
    BuiltIn,
}

/// Where the user heard a channel's sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Heard {
    Left,
    Right,
    Middle,
    Nothing,
}

/// The phase page's answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pick {
    First,
    Second,
    NoDifference,
}

/// One channel of the lane, as the pages list it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelRow {
    pub label: String,
    /// What the user answered for it on the sides page.
    pub heard: Option<Heard>,
    /// Its level on the middle page, dB: 0 or a cut.
    pub level_db: f32,
    /// How far it may be cut, dB (negative).
    pub lowest_db: f32,
    /// One of the front pair: the middle page's centre slider sets it, not a slider of its own.
    pub front: bool,
    /// Its position is known, so it can have a level ("Channel 3" cannot).
    pub adjustable: bool,
}

/// What the window shows (module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct OutputCalibrationView {
    /// The device's name, under the title.
    pub device: String,
    pub page: OcPage,
    /// What is saved for the device, in words; `None` for nothing.
    pub saved: Option<String>,
    /// An entry is saved for the device, but both its switches are off: the start page says so and
    /// still offers to remove it.
    pub saved_off: bool,
    /// The switches of the start page, for what is saved.
    pub channel_check: Option<bool>,
    pub profile: Option<bool>,
    /// The other devices with a calibration, by name.
    pub others: Vec<String>,
    /// The start page's warnings, translated.
    pub notes: Vec<String>,
    /// The listener the device suggests, outlined; nothing is chosen for the user.
    pub suggested: Option<Listener>,
    pub channels: Vec<ChannelRow>,
    /// The channel the answers are for: the last one played.
    pub current: Option<usize>,
    /// A test sound is asked for or plays.
    pub playing: bool,
    /// "Louder" can do something.
    pub can_louder: bool,
    /// The channel played last has been heard playing: its answers can be given.
    pub answerable: bool,
    /// What the page says over its buttons, translated.
    pub message: Option<String>,
    /// The sides page offers "Swap sides".
    pub offer_swap: bool,
    /// The phase page: a pair of sounds has been played, so it can be answered; the correction
    /// is offered.
    pub phase_answerable: bool,
    pub phase_offer: bool,
    /// The middle page's centre, dB, where the knob and the sound are: below 0 the right side is
    /// lowered, so the sound moves left; above 0 the left side.
    pub centre_db: f32,
    /// The front pair's sound is one speaker's: nothing to balance.
    pub mono: bool,
    /// The layout names a front pair: there is a middle to find between left and right.
    pub sides_known: bool,
    /// On Windows, a card whose speakers and headphone socket may be one endpoint: the middle page
    /// says that headphones may get the same levels.
    pub socket_shared: bool,
    /// The middle page asks for the speakers' placement first.
    pub speakers: bool,
    /// The tick "I do not plug headphones into this device", when it is asked for, and whether it
    /// is ticked.
    pub socket_tick: Option<bool>,
    /// "Next" (or "Save" on the last page) can be pressed.
    pub can_next: bool,
    /// The headphone profile's page; `None` on the other pages.
    pub profile_page: Option<ProfileView>,
}

/// The headphone profile's page (K2).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProfileView {
    /// The profile shown: its name (empty for one without) and its curve, `(Hz, dB)` from low to
    /// high. An empty curve: no profile yet, the page shows the three steps.
    pub name: String,
    pub curve: Vec<(f32, f32)>,
    /// How much louder the sound gets without it, dB (positive).
    pub louder_db: f32,
    /// "Hold to compare" is held.
    pub comparing: bool,
    /// A profile is saved for the device: it can be removed.
    pub saved: bool,
    /// The profile shown is not the saved one: Save can be pressed.
    pub changed: bool,
    /// The device may also play through speakers (design §5.2).
    pub speakers_too: bool,
    /// A warning, translated: the calibration is off in «Like the original FxSound LLC».
    pub note: Option<String>,
}

impl OutputCalibrationView {
    /// The window's outer size.
    #[must_use]
    pub fn window_size(&self) -> Vec2 {
        layout::WINDOW_SIZE
    }
}

/// What the user did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OcAction {
    /// The ✕, or Cancel: nothing is saved, what was there plays again.
    Close,
    /// Escape: a sound playing stops; with none, the window closes.
    Escape,
    ChannelCheck(bool),
    Profile(bool),
    Remove,
    RemoveOther(usize),
    /// The start page's Start.
    Begin,
    Listen(Listener),
    /// Play one channel.
    Play(usize),
    /// Play both front speakers.
    PlayFront,
    Stop,
    Louder,
    Answer(Heard),
    Swap,
    /// The phase page's pair of sounds.
    PlayPhase,
    Pick(Pick),
    PlayWithout,
    PlayWith,
    UseCorrection,
    /// The middle page's centre slider, dB.
    Centre(f32),
    /// Another channel's level, dB.
    Level(usize, f32),
    SocketTick(bool),
    Next,
    Back,
    Save,
    /// The start page's way to the headphone profile.
    OpenProfile,
    /// Open autoeq.app in the user's browser.
    OpenAutoEq,
    /// The file picker (the shell runs it and hands the file to the application).
    ChooseFile,
    /// "Hold to compare" pressed (`true`) or let go.
    Compare(bool),
    /// Keep the profile shown for the device.
    SaveProfile,
    /// Drop the device's profile.
    RemoveProfile,
}

/// Where things are, in points.
pub mod layout {
    use egui::{Vec2, vec2};

    pub const CONTENT_SIZE: Vec2 = vec2(560.0, 480.0);
    /// Outer size: the content and the chrome around it.
    pub const WINDOW_SIZE: Vec2 = vec2(570.0, 567.0);
    pub const MARGIN: f32 = 20.0;
    pub const DEVICE_HEIGHT: f32 = 20.0;
    pub const HEADING_HEIGHT: f32 = 26.0;
    pub const ROW: f32 = 30.0;
    pub const GAP: f32 = 6.0;
    pub const BUTTON_HEIGHT: f32 = 30.0;
    pub const MESSAGE_HEIGHT: f32 = 40.0;
    /// The narrowest a button is, and the room around its label.
    pub const BUTTON_MIN: f32 = 80.0;
    pub const BUTTON_PADDING: f32 = 12.0;
    /// The slider's track and knob.
    pub const TRACK_HEIGHT: f32 = 4.0;
    pub const KNOB: f32 = 14.0;
    /// What an arrow key moves a slider by, dB.
    pub const SLIDER_STEP_DB: f32 = 0.5;
}

// =============================================================================================
// Drawing
// =============================================================================================

/// The window. See the module docs.
pub struct OutputCalibrationDialog<'a> {
    view: &'a OutputCalibrationView,
}

impl<'a> OutputCalibrationDialog<'a> {
    #[must_use]
    pub fn new(view: &'a OutputCalibrationView) -> Self {
        Self { view }
    }

    /// Draw it into `outer`, which should be [`OutputCalibrationView::window_size`].
    pub fn show(
        self,
        ui: &mut Ui,
        outer: Rect,
        palette: Palette,
        assets: &mut AssetCache,
        id_salt: impl std::hash::Hash + std::fmt::Debug,
    ) -> DialogResponse<OcAction> {
        let view = self.view;
        let id = Id::unique("fx_output_calibration").with(id_salt);
        let mut response = DialogResponse::default();
        let chrome =
            DialogChrome::titled(&tr(TITLE)).show(ui, outer, palette, assets, id.with("chrome"));
        response.push_if(chrome.close_clicked, OcAction::Close);
        response.push_if(ui.input(|i| i.key_pressed(Key::Escape)), OcAction::Escape);
        let content = chrome.content;
        let mut page = Page {
            ui,
            content,
            palette,
            id: id.with(view.page),
            response: &mut response,
            y: content.top(),
        };
        page.small_line(&view.device, FxColor::DefaultText, layout::DEVICE_HEIGHT);
        match view.page {
            OcPage::Start => start(&mut page, view),
            OcPage::Listening => listening(&mut page, view),
            OcPage::Sides => sides(&mut page, view),
            OcPage::Phase => phase(&mut page, view),
            OcPage::Middle => middle(&mut page, view),
            OcPage::Done => done(&mut page, view),
            OcPage::Profile => profile(&mut page, view),
        }
        // What a page draws keeps above its message and buttons, eight channels and all.
        #[cfg(test)]
        assert!(
            page.y <= page.buttons_top() - layout::MESSAGE_HEIGHT + 0.5,
            "{:?} runs into its message: {} > {}",
            view.page,
            page.y,
            page.buttons_top() - layout::MESSAGE_HEIGHT
        );
        // The middle page's levels reach headphones on a socket that shares the endpoint: said
        // where its messages go, which a page of eight channels has room for, until one comes.
        let socket = (view.page == OcPage::Middle && view.socket_shared && !view.mono)
            .then(|| tr(SAME_FOR_HEADPHONES));
        if let Some(message) = view.message.as_ref().or(socket.as_ref()) {
            page.message(message);
        }
        response
    }
}

/// A page being drawn, top to bottom.
struct Page<'u, 'r> {
    ui: &'u mut Ui,
    content: Rect,
    palette: Palette,
    id: Id,
    response: &'r mut DialogResponse<OcAction>,
    /// Where the next row starts.
    y: f32,
}

impl Page<'_, '_> {
    fn row(&mut self, height: f32) -> Rect {
        let rect = Rect::from_min_max(
            pos2(self.content.left() + layout::MARGIN, self.y),
            pos2(self.content.right() - layout::MARGIN, self.y + height),
        );
        self.y += height + layout::GAP;
        rect
    }

    fn small_line(&mut self, text: &str, colour: FxColor, height: f32) {
        let rect = self.row(height);
        draw_truncated(
            self.ui.painter(),
            text,
            small_font(),
            self.palette.color(colour),
            rect,
            Align2::LEFT_CENTER,
        );
    }

    fn heading(&mut self, text: &str) {
        let rect = self.row(layout::HEADING_HEIGHT);
        draw_truncated(
            self.ui.painter(),
            text,
            normal_font(),
            self.palette.color(FxColor::HighlightedText),
            rect,
            Align2::LEFT_CENTER,
        );
    }

    /// Words in the small font over `lines` lines.
    fn words(&mut self, text: &str, lines: f32) {
        let rect = self.row(lines * 18.0);
        draw_wrapped(
            self.ui.painter(),
            text,
            small_font(),
            self.palette.color(FxColor::DefaultText),
            rect,
        );
    }

    /// The message over the buttons, in the highlighted colour.
    fn message(&mut self, text: &str) {
        let rect = Rect::from_min_max(
            pos2(
                self.content.left() + layout::MARGIN,
                self.buttons_top() - layout::GAP - layout::MESSAGE_HEIGHT,
            ),
            pos2(
                self.content.right() - layout::MARGIN,
                self.buttons_top() - layout::GAP,
            ),
        );
        draw_wrapped(
            self.ui.painter(),
            text,
            small_font(),
            self.palette.color(FxColor::HighlightedText),
            rect,
        );
    }

    fn buttons_top(&self) -> f32 {
        self.content.bottom() - layout::MARGIN / 2.0 - layout::BUTTON_HEIGHT
    }

    fn label_width(&self, label: &str) -> f32 {
        let font = super::text_button_font(layout::BUTTON_HEIGHT);
        let text = self
            .ui
            .painter()
            .layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER)
            .size()
            .x;
        (text + 2.0 * layout::BUTTON_PADDING).max(layout::BUTTON_MIN)
    }

    /// A button at `rect`, named for a screen reader, that emits `action`.
    fn button(&mut self, rect: Rect, label: &str, action: OcAction, enabled: bool) -> bool {
        let response = TextButton::new(label).enabled(enabled).show(
            self.ui,
            rect,
            self.palette,
            self.id.with(("button", label)),
        );
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
        let clicked = response.clicked();
        self.response.push_if(clicked, action);
        clicked
    }

    /// Buttons in a row from the left of the next row, each as wide as its label.
    fn button_row(&mut self, buttons: &[(&str, OcAction, bool)]) {
        let row = self.row(layout::BUTTON_HEIGHT);
        let mut x = row.left();
        for (label, action, enabled) in buttons {
            let width = self
                .label_width(label)
                .min(row.right() - x)
                .max(layout::BUTTON_MIN / 2.0);
            let rect = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
            self.button(rect, label, *action, *enabled);
            x += width + layout::GAP;
        }
    }

    /// The page's own buttons at the bottom: `left` from the left edge, `right` from the right
    /// edge, the last of them rightmost.
    fn footer(&mut self, left: &[(&str, OcAction, bool)], right: &[(&str, OcAction, bool)]) {
        let top = self.buttons_top();
        let mut x = self.content.left() + layout::MARGIN;
        for (label, action, enabled) in left {
            let width = self.label_width(label);
            let rect = Rect::from_min_size(pos2(x, top), vec2(width, layout::BUTTON_HEIGHT));
            self.button(rect, label, *action, *enabled);
            x += width + layout::GAP;
        }
        let mut x = self.content.right() - layout::MARGIN;
        for (label, action, enabled) in right.iter().rev() {
            let width = self.label_width(label);
            x -= width;
            let rect = Rect::from_min_size(pos2(x, top), vec2(width, layout::BUTTON_HEIGHT));
            self.button(rect, label, *action, *enabled);
            x -= layout::GAP;
        }
    }

    /// A tick box with its words; emits `action(!checked)` when pressed.
    fn tick(&mut self, label: &str, checked: bool, action: fn(bool) -> OcAction) {
        let rect = self.row(layout::ROW - 6.0);
        let id = self.id.with(("tick", label));
        let response = self.ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, checked, label));
        let colour = self.palette.color(FxColor::HighlightedText);
        let side = 16.0;
        let tick = Align2::LEFT_CENTER.align_size_within_rect(Vec2::splat(side), rect);
        self.ui.painter().rect_stroke(
            tick,
            CornerRadius::same(4),
            Stroke::new(1.5, colour),
            StrokeKind::Inside,
        );
        if checked {
            self.ui
                .painter()
                .rect_filled(tick.shrink(4.0), CornerRadius::same(2), colour);
        }
        if response.has_focus() {
            self.ui.painter().rect_stroke(
                rect.expand(1.0),
                CornerRadius::same(4),
                Stroke::new(1.0, colour.gamma_multiply(0.5)),
                StrokeKind::Outside,
            );
        }
        let words = Rect::from_min_max(pos2(tick.right() + 10.0, rect.top()), rect.max);
        draw_truncated(
            self.ui.painter(),
            label,
            normal_font(),
            colour,
            words,
            Align2::LEFT_CENTER,
        );
        self.response.push_if(response.clicked(), action(!checked));
    }

    /// A horizontal slider over `range` dB at `value`, named `label`; emits `action(new)` when
    /// moved by the pointer or by the arrows in focus, in steps of half a decibel.
    fn slider(
        &mut self,
        rect: Rect,
        label: &str,
        value: f32,
        range: (f32, f32),
        action: &dyn Fn(f32) -> OcAction,
    ) {
        let id = self.id.with(("slider", label));
        let response = self.ui.interact(rect, id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::slider(true, f64::from(value), label));
        let (low, high) = range;
        let track = Rect::from_center_size(
            rect.center(),
            vec2(rect.width() - layout::KNOB, layout::TRACK_HEIGHT),
        );
        let to_x = |db: f32| track.left() + (db - low) / (high - low) * track.width();
        let colour = self.palette.color(FxColor::HighlightedText);
        self.ui
            .painter()
            .rect_filled(track, CornerRadius::same(2), colour.gamma_multiply(0.3));
        let knob = Rect::from_center_size(
            pos2(to_x(value.clamp(low, high)), rect.center().y),
            Vec2::splat(layout::KNOB),
        );
        self.ui
            .painter()
            .rect_filled(knob, CornerRadius::same(7), colour);
        if response.has_focus() {
            self.ui.painter().rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0, colour.gamma_multiply(0.5)),
                StrokeKind::Outside,
            );
        }
        let step = layout::SLIDER_STEP_DB;
        let snap = |db: f32| ((db / step).round() * step).clamp(low, high);
        let mut moved = None;
        if let Some(at) = response
            .interact_pointer_pos()
            .filter(|_| response.dragged() || response.clicked())
        {
            let db = low + (at.x - track.left()) / track.width() * (high - low);
            moved = Some(snap(db));
        }
        if response.has_focus() {
            let (left, right) = self.ui.input(|i| {
                (
                    i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown),
                    i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp),
                )
            });
            if left {
                moved = Some(snap(value - step));
            } else if right {
                moved = Some(snap(value + step));
            }
        }
        if let Some(db) = moved.filter(|db| (db - value).abs() > f32::EPSILON) {
            self.response.push(action(db));
        }
    }
}

fn start(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(TITLE));
    match &view.saved {
        Some(saved) => page.words(saved, 1.0),
        None if view.saved_off => page.words(&tr(SAVED_OFF), 2.0),
        None => page.words(&tr(NOTHING_SAVED), 1.0),
    }
    if let Some(on) = view.channel_check {
        page.tick(&tr(CHANNEL_CHECK), on, OcAction::ChannelCheck);
    }
    if let Some(on) = view.profile {
        page.tick(&tr(HEADPHONE_PROFILE), on, OcAction::Profile);
    }
    let open_profile = tr(OPEN_PROFILE);
    page.button_row(&[(open_profile.as_str(), OcAction::OpenProfile, true)]);
    for note in &view.notes {
        page.words(note, 2.0);
    }
    // As many of the other devices as there is room for above the message, at most four.
    let room = page.buttons_top() - layout::MESSAGE_HEIGHT - page.y - 18.0 - layout::GAP;
    let fit = ((room / (26.0 + layout::GAP)).floor().max(0.0) as usize).min(4);
    if !view.others.is_empty() && fit > 0 {
        page.small_line(&tr(OTHER_DEVICES), FxColor::HighlightedText, 18.0);
        let remove = tr(REMOVE_CALIBRATION);
        for (index, name) in view.others.iter().enumerate().take(fit) {
            let row = page.row(26.0);
            let width = page.label_width(&remove);
            let button = Rect::from_min_max(pos2(row.right() - width, row.top()), row.max);
            draw_truncated(
                page.ui.painter(),
                name,
                small_font(),
                page.palette.color(FxColor::DefaultText),
                Rect::from_min_max(row.min, pos2(button.left() - layout::GAP, row.bottom())),
                Align2::LEFT_CENTER,
            );
            page.button(button, &remove, OcAction::RemoveOther(index), true);
        }
    }
    let (remove, close, begin) = (tr(REMOVE_CALIBRATION), tr("Close"), tr("Start"));
    let left: &[(&str, OcAction, bool)] = if view.saved.is_some() || view.saved_off {
        &[(remove.as_str(), OcAction::Remove, true)]
    } else {
        &[]
    };
    page.footer(
        left,
        &[
            (close.as_str(), OcAction::Close, true),
            (begin.as_str(), OcAction::Begin, view.can_next),
        ],
    );
}

fn listening(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(LISTENING_WITH));
    page.words(&tr(PAUSE_OTHER), 1.0);
    for (listener, label) in [
        (Listener::Headphones, tr(LISTEN_HEADPHONES)),
        (Listener::SeparateSpeakers, tr(SEPARATE_SPEAKERS)),
        (Listener::BuiltIn, tr(BUILT_IN_SPEAKERS)),
    ] {
        let row = page.row(layout::BUTTON_HEIGHT);
        let rect = Rect::from_min_size(row.min, vec2(row.width().min(320.0), row.height()));
        page.button(rect, &label, OcAction::Listen(listener), true);
        if view.suggested == Some(listener) {
            page.ui.painter().rect_stroke(
                rect.expand(2.0),
                CornerRadius::same(6),
                Stroke::new(1.0, page.palette.color(FxColor::HighlightedText)),
                StrokeKind::Outside,
            );
        }
    }
    let back = tr(BACK);
    page.footer(&[(back.as_str(), OcAction::Back, true)], &[]);
}

/// Play and stop, and Louder, for the sides and the middle.
fn sound_buttons(page: &mut Page<'_, '_>, view: &OutputCalibrationView, play: Option<OcAction>) {
    let (stop, louder, play_label) = (tr(STOP), tr(LOUDER), tr(PLAY));
    let mut buttons = Vec::new();
    if let Some(play) = play {
        buttons.push((play_label.as_str(), play, !view.playing));
    }
    buttons.push((stop.as_str(), OcAction::Stop, view.playing));
    buttons.push((louder.as_str(), OcAction::Louder, view.can_louder));
    page.button_row(&buttons);
}

fn heard_text(heard: Heard) -> String {
    match heard {
        Heard::Left => tr(ON_THE_LEFT),
        Heard::Right => tr(ON_THE_RIGHT),
        Heard::Middle => tr(IN_THE_MIDDLE),
        Heard::Nothing => tr(HEAR_NOTHING),
    }
}

fn sides(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(WHERE_HEARD));
    // A button for each channel, with the answer beside it.
    let columns = if view.channels.len() > 4 { 2 } else { 1 };
    let rows = view.channels.len().div_ceil(columns);
    let area = page.row(rows as f32 * (layout::BUTTON_HEIGHT + layout::GAP));
    let width = area.width() / columns as f32;
    for (index, channel) in view.channels.iter().enumerate() {
        let (column, line) = (index / rows, index % rows);
        let cell = Rect::from_min_size(
            pos2(
                area.left() + column as f32 * width,
                area.top() + line as f32 * (layout::BUTTON_HEIGHT + layout::GAP),
            ),
            vec2(width - layout::GAP, layout::BUTTON_HEIGHT),
        );
        let button = Rect::from_min_size(cell.min, vec2(cell.width() * 0.55, cell.height()));
        page.button(button, &channel.label, OcAction::Play(index), !view.playing);
        if view.current == Some(index) {
            page.ui.painter().rect_stroke(
                button.expand(2.0),
                CornerRadius::same(6),
                Stroke::new(1.0, page.palette.color(FxColor::HighlightedText)),
                StrokeKind::Outside,
            );
        }
        if let Some(heard) = channel.heard {
            draw_truncated(
                page.ui.painter(),
                &heard_text(heard),
                small_font(),
                page.palette.color(FxColor::DefaultText),
                Rect::from_min_max(pos2(button.right() + layout::GAP, cell.top()), cell.max),
                Align2::LEFT_CENTER,
            );
        }
    }
    sound_buttons(page, view, None);
    if view.current.is_some() {
        let answers = [
            (tr(ON_THE_LEFT), Heard::Left),
            (tr(ON_THE_RIGHT), Heard::Right),
            (tr(IN_THE_MIDDLE), Heard::Middle),
            (tr(HEAR_NOTHING), Heard::Nothing),
        ];
        let buttons: Vec<(&str, OcAction, bool)> = answers
            .iter()
            .map(|(label, heard)| (label.as_str(), OcAction::Answer(*heard), view.answerable))
            .collect();
        page.button_row(&buttons);
    }
    let swap = tr(SWAP_SIDES);
    if view.offer_swap {
        page.button_row(&[(swap.as_str(), OcAction::Swap, true)]);
    }
    let (back, next) = (tr(BACK), tr(NEXT));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[(next.as_str(), OcAction::Next, view.can_next)],
    );
}

fn phase(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(WHICH_FULLER));
    if view.phase_offer {
        let (without, with, using) = (
            tr(WITHOUT_CORRECTION),
            tr(WITH_CORRECTION),
            tr(USE_CORRECTION),
        );
        page.words(&tr(WRONG_WAY_ROUND), 2.0);
        page.button_row(&[
            (without.as_str(), OcAction::PlayWithout, !view.playing),
            (with.as_str(), OcAction::PlayWith, !view.playing),
        ]);
        page.button_row(&[(using.as_str(), OcAction::UseCorrection, true)]);
    } else {
        sound_buttons(page, view, Some(OcAction::PlayPhase));
        let (first, second, none) = (tr(FIRST), tr(SECOND), tr(NO_DIFFERENCE));
        let answerable = view.phase_answerable && !view.playing;
        page.button_row(&[
            (first.as_str(), OcAction::Pick(Pick::First), answerable),
            (second.as_str(), OcAction::Pick(Pick::Second), answerable),
            (
                none.as_str(),
                OcAction::Pick(Pick::NoDifference),
                answerable,
            ),
        ]);
    }
    let (back, next) = (tr(BACK), tr(NEXT));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[(next.as_str(), OcAction::Next, view.can_next)],
    );
}

fn middle(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    if view.mono {
        page.heading(&tr(MOVE_SLIDER));
        page.words(&tr(ONE_SPEAKER), 2.0);
    } else if !view.sides_known {
        // Channels without names: no middle to find, levels only for those with a position.
        page.words(&tr(NO_SIDES), 2.0);
        sound_buttons(page, view, None);
        level_rows(page, view);
    } else {
        page.heading(&tr(MOVE_SLIDER));
        if view.speakers {
            page.words(&tr(PLACE_EQUALLY), 1.0);
        }
        sound_buttons(page, view, Some(OcAction::PlayFront));
        // The centre: the front pair's names at either end, the value under it.
        let row = page.row(layout::ROW);
        let front: Vec<&ChannelRow> = view.channels.iter().filter(|row| row.front).collect();
        let (left, right) = match front.as_slice() {
            [left, right, ..] => (left.label.as_str(), right.label.as_str()),
            _ => ("", ""),
        };
        let side = row.width() * 0.25;
        let painter = page.ui.painter();
        let colour = page.palette.color(FxColor::DefaultText);
        draw_truncated(
            painter,
            left,
            small_font(),
            colour,
            Rect::from_min_size(row.min, vec2(side, row.height())),
            Align2::LEFT_CENTER,
        );
        draw_truncated(
            painter,
            right,
            small_font(),
            colour,
            Rect::from_min_max(pos2(row.right() - side, row.top()), row.max),
            Align2::RIGHT_CENTER,
        );
        let track = Rect::from_min_max(
            pos2(row.left() + side, row.top()),
            pos2(row.right() - side, row.bottom()),
        );
        let centre = tr(MOVE_SLIDER);
        page.slider(
            track,
            &centre,
            view.centre_db,
            (-6.0, 6.0),
            &OcAction::Centre,
        );
        page.small_line(&centre_text(view.centre_db), FxColor::DefaultText, 16.0);
        level_rows(page, view);
    }
    let (back, next) = (tr(BACK), tr(NEXT));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[(next.as_str(), OcAction::Next, view.can_next)],
    );
}

/// Every channel but the front pair that has a position: a sound of its own and a level, cuts only.
fn level_rows(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    for (index, channel) in view.channels.iter().enumerate() {
        if channel.front || !channel.adjustable {
            continue;
        }
        let row = page.row(layout::BUTTON_HEIGHT);
        let button = Rect::from_min_size(row.min, vec2(row.width() * 0.35, row.height()));
        page.button(button, &channel.label, OcAction::Play(index), !view.playing);
        let track = Rect::from_min_max(
            pos2(button.right() + layout::GAP, row.top()),
            pos2(row.right() - 60.0, row.bottom()),
        );
        let level = move |db: f32| OcAction::Level(index, db);
        page.slider(
            track,
            &channel.label,
            channel.level_db,
            (channel.lowest_db, 0.0),
            &level,
        );
        draw_truncated(
            page.ui.painter(),
            &decibels(channel.level_db),
            small_font(),
            page.palette.color(FxColor::DefaultText),
            Rect::from_min_max(pos2(row.right() - 56.0, row.top()), row.max),
            Align2::RIGHT_CENTER,
        );
    }
}

fn done(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    let changed = view.saved.is_some();
    let heading = if changed {
        tr(CHECK_DONE)
    } else {
        tr(NOTHING_CHANGED)
    };
    page.heading(&heading);
    if let Some(saved) = &view.saved {
        page.words(saved, 2.0);
    }
    if let Some(ticked) = view.socket_tick {
        page.tick(&tr(NO_HEADPHONES_HERE), ticked, OcAction::SocketTick);
        page.words(&tr(SAME_FOR_HEADPHONES), 2.0);
    }
    let (back, cancel, save) = (tr(BACK), tr("Cancel"), tr("Save"));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[
            (cancel.as_str(), OcAction::Close, true),
            (save.as_str(), OcAction::Save, view.can_next),
        ],
    );
}

/// The headphone profile's page (K2): the three steps to a file while there is no profile; the
/// profile's name, its curve and "Hold to compare" once there is one.
fn profile(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    let shown = view.profile_page.clone().unwrap_or_default();
    page.heading(&tr(HEADPHONE_PROFILE));
    let (open, choose) = (tr(OPEN_AUTOEQ), tr(CHOOSE_FILE));
    if shown.curve.is_empty() {
        page.words(&tr(PROFILE_INTRO), 2.0);
        page.words(&tr(PROFILE_STEP_1), 3.0);
        page.words(&tr(PROFILE_STEP_2), 3.0);
        page.words(&tr(PROFILE_STEP_3), 1.0);
        page.button_row(&[
            (open.as_str(), OcAction::OpenAutoEq, true),
            (choose.as_str(), OcAction::ChooseFile, true),
        ]);
        page.words(&tr(DROP_OR_PASTE), 2.0);
        page.words(&tr(NOT_EVERY_MODEL), 2.0);
        let back = tr(BACK);
        page.footer(&[(back.as_str(), OcAction::Back, true)], &[]);
        return;
    }
    let name = if shown.name.is_empty() {
        tr(HEADPHONE_PROFILE)
    } else {
        shown.name.clone()
    };
    page.small_line(&name, FxColor::HighlightedText, 20.0);
    let rect = page.row(120.0);
    curve(page, rect, &shown.curve);
    page.words(&tr(PROFILE_QUIETER), 2.0);
    // "About" a whole decibel: no decimal sign to get wrong in any language.
    if shown.louder_db >= 0.5 {
        let louder = format!("{:.0}", shown.louder_db.round());
        page.words(&tr_args(LOUDER_WITHOUT, &[&louder]), 1.0);
    }
    if shown.speakers_too {
        page.words(&tr(SPEAKERS_TOO), 2.0);
    }
    if let Some(note) = &shown.note {
        page.words(note, 2.0);
    }
    // "Hold to compare": the profile rests, level-matched, for as long as it is held — by the
    // pointer, or by Space or Enter while it has the focus.
    let row = page.row(layout::BUTTON_HEIGHT);
    let hold = tr(HOLD_TO_COMPARE);
    let width = page.label_width(&hold).min(row.width());
    let rect = Rect::from_min_size(row.min, vec2(width, row.height()));
    let response = TextButton::new(&hold).show(page.ui, rect, page.palette, page.id.with("hold"));
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, shown.comparing, &hold));
    let keys = response.has_focus()
        && page
            .ui
            .input(|i| i.key_down(Key::Space) || i.key_down(Key::Enter));
    let held = response.is_pointer_button_down_on() || keys;
    if held != shown.comparing {
        page.response.push(OcAction::Compare(held));
    }
    let mut x = rect.right() + layout::GAP;
    for (label, action) in [
        (&choose, OcAction::ChooseFile),
        (&open, OcAction::OpenAutoEq),
    ] {
        let width = page.label_width(label).min(row.right() - x);
        if width < layout::BUTTON_MIN / 2.0 {
            break;
        }
        let rect = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
        page.button(rect, label, action, true);
        x += width + layout::GAP;
    }
    let (remove, cancel, save) = (tr(REMOVE_PROFILE), tr("Cancel"), tr("Save"));
    let left: &[(&str, OcAction, bool)] = if shown.saved {
        &[(remove.as_str(), OcAction::RemoveProfile, true)]
    } else {
        &[]
    };
    page.footer(
        left,
        &[
            (cancel.as_str(), OcAction::Back, true),
            (save.as_str(), OcAction::SaveProfile, shown.changed),
        ],
    );
}

/// The profile's curve in `rect`: 20 Hz to 20 kHz on a logarithmic scale, ±12 dB, a line at 0 dB
/// and faint ones at 100 Hz, 1 kHz and 10 kHz.
fn curve(page: &mut Page<'_, '_>, rect: Rect, points: &[(f32, f32)]) {
    const LOWEST_HZ: f32 = 20.0;
    const HIGHEST_HZ: f32 = 20_000.0;
    const RANGE_DB: f32 = 12.0;
    let colour = page.palette.color(FxColor::HighlightedText);
    let painter = page.ui.painter();
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, colour.gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    let span = (HIGHEST_HZ / LOWEST_HZ).log10();
    let to_x = |hz: f32| {
        let share = ((hz.max(LOWEST_HZ) / LOWEST_HZ).log10() / span).clamp(0.0, 1.0);
        rect.left() + share * rect.width()
    };
    let to_y = |db: f32| {
        let share = 0.5 - db.clamp(-RANGE_DB, RANGE_DB) / (2.0 * RANGE_DB);
        rect.top() + 4.0 + share * (rect.height() - 8.0)
    };
    for hz in [100.0, 1_000.0, 10_000.0] {
        let x = to_x(hz);
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.0, colour.gamma_multiply(0.15)),
        );
    }
    painter.line_segment(
        [pos2(rect.left(), to_y(0.0)), pos2(rect.right(), to_y(0.0))],
        Stroke::new(1.0, colour.gamma_multiply(0.4)),
    );
    let line: Vec<_> = points
        .iter()
        .filter(|(hz, db)| hz.is_finite() && db.is_finite())
        .map(|&(hz, db)| pos2(to_x(hz), to_y(db)))
        .collect();
    if line.len() > 1 {
        painter.line(line, Stroke::new(2.0, colour));
    }
}

/// "−1.5 dB", with a true minus sign; 0 without one.
#[must_use]
pub fn decibels(db: f32) -> String {
    let db = (db * 2.0).round() / 2.0;
    if db == 0.0 {
        "0 dB".to_owned()
    } else if db < 0.0 {
        format!("\u{2212}{} dB", trim(-db))
    } else {
        format!("+{} dB", trim(db))
    }
}

fn trim(db: f32) -> String {
    if db.fract() == 0.0 {
        format!("{db:.0}")
    } else {
        format!("{db:.1}")
    }
}

/// What the centre slider says: which side is lowered, the arrow towards it, and by how much. The
/// knob moves the other way, towards where the sound goes.
fn centre_text(centre_db: f32) -> String {
    match centre_db {
        db if db < 0.0 => format!("{} \u{2192}", decibels(db)),
        db if db > 0.0 => format!("\u{2190} {}", decibels(-db)),
        _ => decibels(0.0),
    }
}

/// A channel's label: its position's name, or "Channel n" (1-based) for one without.
#[must_use]
pub fn channel_label(key: Option<&str>, index: usize) -> String {
    key.and_then(position_label)
        .unwrap_or_else(|| tr_args(CHANNEL_N, &[&(index + 1).to_string()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_read_in_half_decibels_with_a_true_minus() {
        assert_eq!(decibels(0.0), "0 dB");
        assert_eq!(decibels(-1.5), "\u{2212}1.5 dB");
        assert_eq!(decibels(-6.0), "\u{2212}6 dB");
        assert_eq!(decibels(-0.26), "\u{2212}0.5 dB");
        // The knob left of the middle: the right side is lowered.
        assert_eq!(centre_text(-2.0), "\u{2212}2 dB \u{2192}");
        assert_eq!(centre_text(1.0), "\u{2190} \u{2212}1 dB");
    }

    #[test]
    fn every_position_has_a_name_and_others_are_numbered() {
        for key in [
            "MONO", "FL", "FR", "FC", "LFE", "SL", "SR", "RL", "RR", "RC", "FLC", "FRC", "TC",
        ] {
            assert!(position_label(key).is_some(), "{key}");
        }
        assert_eq!(channel_label(None, 2), "Channel 3");
        assert_eq!(channel_label(Some("FL"), 0), "Front left");
    }

    fn sample(page: OcPage) -> OutputCalibrationView {
        let names = ["FL", "FR", "FC", "LFE", "SL", "SR", "RL", "RR"];
        OutputCalibrationView {
            device: "Speakers (Realtek(R) Audio)".to_owned(),
            page,
            saved: Some("Channel check".to_owned()),
            saved_off: false,
            channel_check: Some(true),
            profile: Some(false),
            others: vec!["Headphones (USB)".to_owned(), "HDMI".to_owned()],
            notes: vec![ORIGINAL_SOUND.to_owned()],
            suggested: Some(Listener::Headphones),
            channels: names
                .iter()
                .enumerate()
                .map(|(index, key)| ChannelRow {
                    label: channel_label(Some(key), index),
                    heard: (index < 2).then_some(Heard::Left),
                    level_db: -1.5,
                    lowest_db: if index < 2 { -6.0 } else { -12.0 },
                    front: index < 2,
                    adjustable: true,
                })
                .collect(),
            current: Some(1),
            playing: false,
            can_louder: true,
            answerable: true,
            message: Some(DO_NOT_MATCH.to_owned()),
            offer_swap: true,
            phase_answerable: true,
            phase_offer: page == OcPage::Phase,
            centre_db: -2.0,
            mono: false,
            sides_known: true,
            socket_shared: true,
            speakers: true,
            socket_tick: Some(false),
            can_next: true,
            profile_page: (page == OcPage::Profile).then(|| ProfileView {
                name: "Made-up Headphones".to_owned(),
                curve: (0..200)
                    .map(|point| {
                        let hz = 20.0 * 1000.0_f32.powf(point as f32 / 199.0);
                        (hz, -6.0 + 4.0 * (hz / 100.0).ln().sin())
                    })
                    .collect(),
                louder_db: 5.4,
                comparing: false,
                saved: true,
                changed: true,
                speakers_too: true,
                note: Some(ORIGINAL_SOUND.to_owned()),
            }),
        }
    }

    const PAGES: [OcPage; 7] = [
        OcPage::Start,
        OcPage::Listening,
        OcPage::Sides,
        OcPage::Phase,
        OcPage::Middle,
        OcPage::Done,
        OcPage::Profile,
    ];

    #[test]
    fn the_profile_page_draws_its_steps_without_a_profile_and_reports_compare() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        let ctx = super::super::tests::test_context();
        let mut assets = AssetCache::new();
        let mut view = sample(OcPage::Profile);
        view.profile_page = Some(ProfileView::default());
        view.message = Some(LINE_NOT_SUPPORTED.to_owned());
        super::super::tests::frame(&ctx, |ui| {
            let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
            let response = OutputCalibrationDialog::new(&view).show(
                ui,
                outer,
                Palette::new(ThemeMode::Dark),
                &mut assets,
                "test",
            );
            assert!(response.actions.is_empty());
        });
        // "Hold to compare" shown as held while nothing holds it: it is let go.
        let mut view = sample(OcPage::Profile);
        if let Some(profile) = view.profile_page.as_mut() {
            profile.comparing = true;
        }
        let mut actions = Vec::new();
        super::super::tests::frame(&ctx, |ui| {
            let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
            actions = OutputCalibrationDialog::new(&view)
                .show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Light),
                    &mut assets,
                    "test",
                )
                .actions;
        });
        assert_eq!(actions, [OcAction::Compare(false)]);
    }

    #[test]
    fn every_page_draws_with_eight_channels_in_both_palettes_and_escape_is_reported() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        let ctx = super::super::tests::test_context();
        let mut assets = AssetCache::new();
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            for page in PAGES {
                let view = sample(page);
                super::super::tests::frame(&ctx, |ui| {
                    let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
                    let response = OutputCalibrationDialog::new(&view).show(
                        ui,
                        outer,
                        Palette::new(mode),
                        &mut assets,
                        "test",
                    );
                    assert!(response.actions.is_empty(), "{page:?}");
                });
            }
        }
        let view = sample(OcPage::Sides);
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut actions = Vec::new();
        ctx.run_ui(input, |ui| {
            let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
            actions = OutputCalibrationDialog::new(&view)
                .show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Dark),
                    &mut assets,
                    "test",
                )
                .actions;
        })
        .drop_without_applying_deltas();
        assert_eq!(actions, [OcAction::Escape]);
    }

    /// The start page of an entry whose switches are both off offers to remove it, and the middle
    /// page of channels without names draws without a centre slider and with no slider for a
    /// channel without a position.
    #[test]
    fn an_entry_switched_off_can_be_removed_and_unnamed_channels_get_no_centre() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        let ctx = super::super::tests::test_context();
        let mut assets = AssetCache::new();
        let draw = |view: &OutputCalibrationView, assets: &mut AssetCache| {
            super::super::tests::frame(&ctx, |ui| {
                let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
                let response = OutputCalibrationDialog::new(view).show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Dark),
                    assets,
                    "test",
                );
                assert!(response.actions.is_empty());
            });
        };
        let mut start = sample(OcPage::Start);
        start.saved = None;
        start.saved_off = true;
        draw(&start, &mut assets);
        let mut middle = sample(OcPage::Middle);
        middle.sides_known = false;
        for row in &mut middle.channels {
            row.front = false;
            row.adjustable = false;
        }
        draw(&middle, &mut assets);
    }

    /// Every language's words of the window stay in the room the pages give them: a heading or a
    /// tick on one line, a note over the lines it is given (a longer one is clipped, never
    /// painted over what is below), a message over two, each row of buttons in the row, and a
    /// channel's name on its button without being squeezed below the smallest size a label is
    /// set at.
    #[test]
    fn every_language_fits_the_words_of_the_window_in_the_room_the_pages_give_them() {
        use crossfx_core::i18n::{Catalogue, LANGUAGES};
        let ctx = super::super::tests::test_context();
        let across = layout::CONTENT_SIZE.x - 2.0 * layout::MARGIN;
        let mut problems = Vec::new();
        super::super::tests::frame(&ctx, |ui| {
            let painter = ui.painter();
            let rows = |text: &str, font: egui::FontId, width: f32| {
                painter
                    .layout(text.to_owned(), font, egui::Color32::PLACEHOLDER, width)
                    .rows
                    .len()
            };
            let one_line = |text: &str, font: egui::FontId| {
                painter
                    .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
                    .size()
                    .x
            };
            for language in &LANGUAGES {
                let table = Catalogue::for_language(language);
                let say = |key: &str| table.get(key).unwrap_or(key).to_owned();
                let code = language.code;
                // A heading and a tick: one line.
                for key in [
                    TITLE,
                    LISTENING_WITH,
                    WHERE_HEARD,
                    WHICH_FULLER,
                    MOVE_SLIDER,
                    CHECK_DONE,
                    NOTHING_CHANGED,
                    HEADPHONE_PROFILE,
                    CHANNEL_CHECK,
                    NO_HEADPHONES_HERE,
                ] {
                    let text = say(key);
                    if one_line(&text, normal_font()) > across - 30.0 {
                        problems.push(format!("{code}: {key:?} is wider than its line"));
                    }
                }
                // A note over the lines the page gives it.
                let polarity = say(POLARITY_CORRECTED).replace("%s", &say("Front right"));
                let summary = format!(
                    "{}; {polarity}; {}: \u{2212}1.5 dB",
                    say(SIDES_SWAPPED),
                    say("Front left")
                );
                let notes: [(&str, String, usize); 21] = [
                    (NOTHING_SAVED, say(NOTHING_SAVED), 1),
                    (SAVED_OFF, say(SAVED_OFF), 2),
                    (NO_SIDES, say(NO_SIDES), 2),
                    (POLARITY_CORRECTED, summary, 2),
                    (PAUSE_OTHER, say(PAUSE_OTHER), 1),
                    (PLACE_EQUALLY, say(PLACE_EQUALLY), 1),
                    (PROFILE_STEP_3, say(PROFILE_STEP_3), 1),
                    (LOUDER_WITHOUT, say(LOUDER_WITHOUT).replace("%s", "12"), 1),
                    (BALANCE_OFF_CENTRE, say(BALANCE_OFF_CENTRE), 2),
                    (
                        PROCESSED_BY,
                        say(PROCESSED_BY).replace("%s", "Realtek Audio Console"),
                        2,
                    ),
                    (ORIGINAL_SOUND, say(ORIGINAL_SOUND), 2),
                    (WRONG_WAY_ROUND, say(WRONG_WAY_ROUND), 2),
                    (ONE_SPEAKER, say(ONE_SPEAKER), 2),
                    (SAME_FOR_HEADPHONES, say(SAME_FOR_HEADPHONES), 2),
                    (PROFILE_INTRO, say(PROFILE_INTRO), 2),
                    (DROP_OR_PASTE, say(DROP_OR_PASTE), 2),
                    (NOT_EVERY_MODEL, say(NOT_EVERY_MODEL), 2),
                    (PROFILE_QUIETER, say(PROFILE_QUIETER), 2),
                    (SPEAKERS_TOO, say(SPEAKERS_TOO), 2),
                    (PROFILE_STEP_1, say(PROFILE_STEP_1), 3),
                    (PROFILE_STEP_2, say(PROFILE_STEP_2), 3),
                ];
                for (key, text, lines) in &notes {
                    if rows(text, small_font(), across) > *lines {
                        problems.push(format!("{code}: {key:?} needs more than {lines} lines"));
                    }
                }
                // A message: two lines; the silent channel's two sentences share them.
                let silent = format!("{} {}", say(SEEMS_SILENT), say(NO_SUBWOOFER));
                let mut messages = vec![
                    ("the silent channel and the subwoofer".to_owned(), silent),
                    (TURN_UP.to_owned(), say(TURN_UP)),
                    (SWAPPED.to_owned(), say(SWAPPED)),
                    (DO_NOT_MATCH.to_owned(), say(DO_NOT_MATCH)),
                    (LARGE_DIFFERENCE.to_owned(), say(LARGE_DIFFERENCE)),
                    (SOUND_MUTED.to_owned(), say(SOUND_MUTED)),
                    (ABOVE_FULL.to_owned(), say(ABOVE_FULL)),
                    (COULD_NOT_PLAY.to_owned(), say(COULD_NOT_PLAY)),
                    (TOO_MANY.to_owned(), say(TOO_MANY)),
                    (GRAPHIC_EQ.to_owned(), say(GRAPHIC_EQ)),
                    (LOWERS_TOO_MUCH.to_owned(), say(LOWERS_TOO_MUCH)),
                    (NOT_A_PROFILE.to_owned(), say(NOT_A_PROFILE)),
                    (COULD_NOT_READ.to_owned(), say(COULD_NOT_READ)),
                ];
                messages.push((
                    LINE_NOT_SUPPORTED.to_owned(),
                    say(LINE_NOT_SUPPORTED).replace("%s", "128"),
                ));
                messages.push((
                    TOO_MANY_FILTERS.to_owned(),
                    say(TOO_MANY_FILTERS).replace("%s", "20"),
                ));
                for (key, text) in &messages {
                    if rows(text, small_font(), across) > 2 {
                        problems.push(format!("{code}: the message {key:?} needs three lines"));
                    }
                }
                // A row of buttons, each as wide as its label.
                let font = super::super::text_button_font(layout::BUTTON_HEIGHT);
                let button = |key: &str| {
                    (one_line(&say(key), font.clone()) + 2.0 * layout::BUTTON_PADDING)
                        .max(layout::BUTTON_MIN)
                };
                let button_rows: [(&str, Vec<&str>); 9] = [
                    (
                        "the sides' answers",
                        vec![ON_THE_LEFT, ON_THE_RIGHT, IN_THE_MIDDLE, HEAR_NOTHING],
                    ),
                    ("the sound's buttons", vec![PLAY, STOP, LOUDER]),
                    ("the phase answers", vec![FIRST, SECOND, NO_DIFFERENCE]),
                    (
                        "the polarity buttons",
                        vec![WITHOUT_CORRECTION, WITH_CORRECTION],
                    ),
                    ("the profile's buttons", vec![OPEN_AUTOEQ, CHOOSE_FILE]),
                    (
                        "the first page's footer",
                        vec![REMOVE_CALIBRATION, "Close", "Start"],
                    ),
                    ("the middle page's footer", vec![BACK, "Cancel", "Save"]),
                    (
                        "the profile page's footer",
                        vec![REMOVE_PROFILE, "Cancel", "Save"],
                    ),
                    ("the footer's pair", vec![BACK, NEXT]),
                ];
                for (what, keys) in &button_rows {
                    let used: f32 = keys.iter().map(|key| button(key)).sum::<f32>()
                        + layout::GAP * (keys.len() as f32 - 1.0);
                    if used > across {
                        problems.push(format!("{code}: {what} need {used:.0} in {across:.0}"));
                    }
                }
                // The profile page's row: Hold to compare, then Choose the file in full, then
                // Open autoeq.app in what is left, squeezed no further than a label may be.
                let (hold, choose, open) = (
                    button(HOLD_TO_COMPARE),
                    button(CHOOSE_FILE),
                    button(OPEN_AUTOEQ),
                );
                let left = across - hold - choose - 2.0 * layout::GAP;
                if left < 0.0 || left < open * super::super::MIN_BUTTON_FIT_SCALE {
                    problems.push(format!(
                        "{code}: the compare row leaves {left:.0} for {open:.0}"
                    ));
                }
                // The listening choices are 320 wide each.
                for key in [LISTEN_HEADPHONES, SEPARATE_SPEAKERS, BUILT_IN_SPEAKERS] {
                    if button(key) * super::super::MIN_BUTTON_FIT_SCALE > 320.0 {
                        problems.push(format!("{code}: {key:?} is squeezed too far in 320"));
                    }
                }
                // A channel's name on its button: 55 % of half the row's width.
                let cell = (across / 2.0 - layout::GAP) * 0.55;
                let mut names = vec![
                    "Front left",
                    "Front right",
                    "Centre",
                    "Subwoofer",
                    "Side left",
                    "Side right",
                    "Rear left",
                    "Rear right",
                    "Rear centre",
                    "Front left of centre",
                    "Front right of centre",
                    "Top centre",
                ]
                .into_iter()
                .map(say)
                .collect::<Vec<_>>();
                names.push(say(CHANNEL_N).replace("%s", "12"));
                for name in &names {
                    let wanted = one_line(name, font.clone()) + 2.0 * layout::BUTTON_PADDING;
                    if wanted * super::super::MIN_BUTTON_FIT_SCALE > cell {
                        problems.push(format!("{code}: {name:?} is squeezed too far in {cell:.0}"));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_window_fits_its_content_and_chrome() {
        assert_eq!(
            super::super::outer_size(layout::CONTENT_SIZE),
            layout::WINDOW_SIZE
        );
    }
}
