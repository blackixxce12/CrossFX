//! The page of the hearing check (design R-1): what it is and who listens, the volume, the tones
//! ear by ear, a break between the ears, and what came of it as a graph to compare and to save.
//!
//! What the tones are, which are silent and what the answers mean is the application's
//! (`crossfx-app`'s `output_calibration::hearing`): the page says "Playing…" for every tone, the
//! silent ones too, and its answers can be pressed only once the tone is over, so nothing on it
//! tells one from the other.
//!
//! What the graph shows is what one person hears. It is drawn, and read out to a screen reader;
//! [`HearingView`] prints itself without it, since what is printed can end in a log.

use super::{
    BACK, BUILT_IN_SPEAKERS, HEARING_CHECK, HOLD_TO_COMPARE, LISTEN_HEADPHONES, LISTENING_WITH,
    Listener, NEXT, OcAction, Page, SEPARATE_SPEAKERS, STOP, decibels, is_held, layout,
};
use crate::dialogs::{TextButton, small_font};
use crate::theme::FxColor;
use crossfx_core::calibration::HEARING_HZ;
use crossfx_core::i18n::tr;
use egui::{
    Align2, CornerRadius, Key, Rect, Role, Sense, Stroke, StrokeKind, WidgetInfo, pos2, vec2,
};

pub const NOT_MEDICAL: &str = "This is not a medical test. It only helps CrossFX adjust the sound \
                               a little to what you hear on this device.";
pub const NOT_EACH_EAR: &str = "Speakers cannot test each ear separately.";
pub const SET_VOLUME: &str = "Set the volume you usually listen at and do not change it until the \
                              check ends. Pause other sound and choose a quiet place.";
pub const HOW_LOUD: &str = "CrossFX does not know how loud this really is. Up to 80 dBA for 40 \
                            hours a week is considered safe for adults.";
pub const QUIET_SOUNDS: &str = "The sounds are quiet. Some of them are silent on purpose.";
pub const HOW_LONG: &str = "The check takes up to 8 minutes. You can stop it at any time with \
                            Escape and go on later.";
pub const LEFT_EAR: &str = "Left ear";
pub const RIGHT_EAR: &str = "Right ear";
pub const BOTH_EARS: &str = "Both ears";
pub const AFTER_EACH: &str = "After each sound, say whether you heard it. If you are not sure, say \
                              that you did not.";
pub const PLAYING: &str = "Playing…";
pub const DID_YOU_HEAR: &str = "Did you hear it?";
pub const I_HEARD: &str = "I heard it";
pub const I_DID_NOT: &str = "I did not hear it";
pub const ANSWER_KEYS: &str = "You can also answer with the keys 1 (heard) and 2 (not heard).";
pub const PAUSED: &str = "The check is paused. The last sound will be played again.";
pub const GO_ON: &str = "Continue";
pub const START_AGAIN: &str = "Start again";
pub const TAKE_A_BREAK: &str = "Take a break";
pub const ONE_EAR_DONE: &str = "One ear is done. Continue with the other one when you are ready.";
pub const SKIP_EAR: &str = "Skip this ear";
pub const VOLUME_CHANGED: &str = "The volume changed, so the check has to start again.";
pub const OUTPUT_CHANGED: &str = "The sound output changed, so the check has to start again.";
pub const HEARD_SILENCE: &str =
    "You answered \"heard\" to silence several times. Try this ear again.";
pub const ANSWERS_DISAGREE: &str = "The answers for this ear do not agree. Try again.";
/// Where the device's volume stands behind the tones: the effect.
pub const NO_SOUND_HEARD: &str = "No sound was heard. Turn the volume up a little and start again.";
/// Where the volume the user has at hand, CrossFX's device's, stands in front of them: a tone is
/// only ever turned down to it, and nobody gets here with it that low.
pub const NO_SOUND_HEARD_HERE: &str = "No sound was heard. CrossFX's volume does not change these \
                                       sounds: turn up the headphones, speakers or device itself.";
pub const TURN_BACK: &str = "If you turn the volume up for the check, turn it back down before you \
                             play music.";
pub const NOTHING_TO_ADJUST: &str = "Nothing to adjust: your answers are close to even.";
/// After it, when a check was saved before: closing the page leaves that one as it was.
pub const EARLIER_KEPT: &str = "The hearing check saved earlier is kept until you remove it.";
pub const AT_MOST: &str = "The adjustment is at most 6 dB, and no frequency gets louder than \
                           before; the sound is a little quieter overall.";
pub const WITHOUT_PROFILE: &str = "Without a headphone profile this also evens out part of the \
                                   headphones' own sound.";
pub const SIDES_DIFFER: &str = "The two sides differ noticeably. If this is new to you, a hearing \
                                specialist can check it properly.";
pub const LARGE_LOSS: &str = "Some sounds had to be much louder than others to be heard. If this is \
                              new to you, a hearing specialist can check it properly.";
pub const REMOVE_HEARING: &str = "Remove the hearing check";
/// The start page, while the profile and the full-range response leave a saved check nothing to do.
pub const NOTHING_LEFT: &str = "With the other corrections the hearing check has nothing to adjust, \
                                so it is switched off.";

/// Where the page stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HearingStage {
    /// What it is, and who listens.
    #[default]
    Intro,
    /// The volume and the quiet.
    Prepare,
    /// The tones and their answers.
    Asking,
    /// Stopped in the middle: only the user goes on.
    Paused,
    /// Between the ears.
    Break,
    /// The ear's answers cannot be used.
    Failed,
    /// The ear heard nothing.
    Silent,
    Result,
}

/// The ear the tones are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HearingEar {
    #[default]
    Left,
    Right,
    Both,
}

/// What a specialist should look at, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HearingHint {
    SidesDiffer,
    LargeLoss,
}

/// What the page shows.
#[derive(Clone, PartialEq, Default)]
pub struct HearingView {
    pub stage: HearingStage,
    /// Who listens, by the user's answer here; and what the device suggests, outlined.
    pub listener: Option<Listener>,
    pub suggested: Option<Listener>,
    /// The tones can be played now: Next, Start, Continue and Try again can be pressed. What is in
    /// the way is the window's message.
    pub can_play: bool,
    /// A warning, translated.
    pub note: Option<String>,
    /// A check is saved for the device: it can be removed.
    pub saved: bool,
    pub ear: HearingEar,
    /// How much of the ear is done, 0..=1.
    pub progress: f32,
    /// The tone is over, and has not been answered.
    pub answerable: bool,
    /// The ear that heard nothing can be left out.
    pub can_skip: bool,
    /// The response of the filters found, left and right, `(Hz, dB)` from low to high, and at the
    /// check's own frequencies. Empty while there is no result.
    pub curves: [Vec<(f32, f32)>; 2],
    pub points: [Vec<(f32, f32)>; 2],
    /// There is nothing to adjust.
    pub even: bool,
    pub hint: Option<HearingHint>,
    /// Headphones without a profile.
    pub no_profile: bool,
    /// "Hold to compare" is held.
    pub comparing: bool,
}

/// Without the graph (module docs).
impl std::fmt::Debug for HearingView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HearingView")
            .field("stage", &self.stage)
            .field("ear", &self.ear)
            .field("answerable", &self.answerable)
            .finish_non_exhaustive()
    }
}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HearingAction {
    /// The way here from the start page.
    Open,
    /// To the page before, or off the check: what is not saved is dropped.
    Back,
    /// The start page's switch for the gains saved.
    On(bool),
    Listen(Listener),
    /// On to the volume.
    Next,
    /// The first tone.
    Start,
    /// The tone was heard, or not.
    Answer(bool),
    /// Go on after a stop or the break.
    GoOn,
    /// The same ear from its beginning.
    TryAgain,
    /// Everything from the volume on.
    StartAgain,
    /// Leave out the ear that heard nothing.
    SkipEar,
    /// "Hold to compare" pressed (`true`) or let go.
    Compare(bool),
    Save,
    /// Drop the device's saved check.
    Remove,
}

const fn act(action: HearingAction) -> OcAction {
    OcAction::Hearing(action)
}

fn ear_name(ear: HearingEar) -> String {
    match ear {
        HearingEar::Left => tr(LEFT_EAR),
        HearingEar::Right => tr(RIGHT_EAR),
        HearingEar::Both => tr(BOTH_EARS),
    }
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, view: &HearingView) {
    match view.stage {
        HearingStage::Intro => intro(page, view),
        HearingStage::Prepare => prepare(page, view),
        HearingStage::Asking => asking(page, view),
        HearingStage::Paused => {
            page.heading(&ear_name(view.ear));
            progress(page, view);
            page.words(&tr(PAUSED), 2.0);
            ways_on(page, &[START_AGAIN], (GO_ON, HearingAction::GoOn), view);
        }
        HearingStage::Break => {
            page.heading(&tr(TAKE_A_BREAK));
            page.words(&tr(ONE_EAR_DONE), 2.0);
            ways_on(page, &[], (GO_ON, HearingAction::GoOn), view);
        }
        HearingStage::Failed => {
            page.heading(&ear_name(view.ear));
            ways_on(page, &[], ("Try again", HearingAction::TryAgain), view);
        }
        HearingStage::Silent => {
            page.heading(&ear_name(view.ear));
            page.words(&tr(TURN_BACK), 2.0);
            let skip: &[&str] = if view.can_skip { &[SKIP_EAR] } else { &[] };
            ways_on(page, skip, (START_AGAIN, HearingAction::StartAgain), view);
        }
        HearingStage::Result => result(page, view),
    }
}

/// Back, the other ways there are, and the way on.
fn ways_on(
    page: &mut Page<'_, '_>,
    others: &[&'static str],
    (on, action): (&str, HearingAction),
    view: &HearingView,
) {
    let (back, on) = (tr(BACK), tr(on));
    let others: Vec<(String, HearingAction)> = (others.iter())
        .map(|&label| {
            let action = if label == SKIP_EAR {
                HearingAction::SkipEar
            } else {
                HearingAction::StartAgain
            };
            (tr(label), action)
        })
        .collect();
    let mut right: Vec<(&str, OcAction, bool)> = (others.iter())
        .map(|(label, action)| (label.as_str(), act(*action), true))
        .collect();
    // Starting again leads to the volume first, which can be set with nothing playing.
    let enabled = view.can_play || action == HearingAction::StartAgain;
    right.push((on.as_str(), act(action), enabled));
    page.footer(&[(back.as_str(), act(HearingAction::Back), true)], &right);
}

fn intro(page: &mut Page<'_, '_>, view: &HearingView) {
    page.heading(&tr(HEARING_CHECK));
    page.words(&tr(NOT_MEDICAL), 3.0);
    page.small_line(&tr(LISTENING_WITH), FxColor::HighlightedText, 18.0);
    for (listener, label) in [
        (Listener::Headphones, tr(LISTEN_HEADPHONES)),
        (Listener::SeparateSpeakers, tr(SEPARATE_SPEAKERS)),
        (Listener::BuiltIn, tr(BUILT_IN_SPEAKERS)),
    ] {
        choice(page, view, listener, &label);
    }
    if matches!(
        view.listener,
        Some(Listener::SeparateSpeakers | Listener::BuiltIn)
    ) {
        page.words(&tr(NOT_EACH_EAR), 1.0);
    }
    if let Some(note) = &view.note {
        page.words(note, 2.0);
    }
    let (back, remove, next) = (tr(BACK), tr(REMOVE_HEARING), tr(NEXT));
    let mut left = vec![(back.as_str(), act(HearingAction::Back), true)];
    if view.saved {
        left.push((remove.as_str(), act(HearingAction::Remove), true));
    }
    let enabled = view.can_play && view.listener.is_some();
    page.footer(&left, &[(next.as_str(), act(HearingAction::Next), enabled)]);
}

/// One of the answers to who listens: filled in when it is the user's, outlined when it is only what
/// the device suggests.
fn choice(page: &mut Page<'_, '_>, view: &HearingView, listener: Listener, label: &str) {
    let row = page.row(layout::BUTTON_HEIGHT);
    let rect = Rect::from_min_size(row.min, vec2(row.width().min(320.0), row.height()));
    let chosen = view.listener == Some(listener);
    let response =
        TextButton::new(label).show(page.ui, rect, page.palette, page.id.with(("who", label)));
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, label));
    let colour = page.palette.color(FxColor::HighlightedText);
    if chosen {
        page.ui
            .painter()
            .circle_filled(pos2(rect.right() + 16.0, rect.center().y), 5.0, colour);
    }
    if chosen || (view.listener.is_none() && view.suggested == Some(listener)) {
        page.ui.painter().rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(6),
            Stroke::new(if chosen { 2.0 } else { 1.0 }, colour),
            StrokeKind::Outside,
        );
    }
    if response.clicked() {
        page.response.push(act(HearingAction::Listen(listener)));
    }
}

fn prepare(page: &mut Page<'_, '_>, view: &HearingView) {
    page.heading(&tr(HEARING_CHECK));
    page.words(&tr(SET_VOLUME), 3.0);
    page.words(&tr(HOW_LOUD), 3.0);
    page.words(&tr(QUIET_SOUNDS), 2.0);
    page.words(&tr(HOW_LONG), 3.0);
    let (back, start) = (tr(BACK), tr("Start"));
    page.footer(
        &[(back.as_str(), act(HearingAction::Back), true)],
        &[(start.as_str(), act(HearingAction::Start), view.can_play)],
    );
}

/// How much of the ear is done.
fn progress(page: &mut Page<'_, '_>, view: &HearingView) {
    let rect = page.row(8.0);
    let done = view.progress.clamp(0.0, 1.0);
    let response = page
        .ui
        .interact(rect, page.id.with("progress"), Sense::hover());
    let name = format!("{}: {:.0} %", ear_name(view.ear), done * 100.0);
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, &name));
    let colour = page.palette.color(FxColor::HighlightedText);
    let radius = CornerRadius::same(4);
    let painter = page.ui.painter();
    painter.rect_filled(rect, radius, colour.gamma_multiply(0.2));
    let filled = Rect::from_min_size(rect.min, vec2(rect.width() * done, rect.height()));
    painter.rect_filled(filled, radius, colour);
}

fn asking(page: &mut Page<'_, '_>, view: &HearingView) {
    page.heading(&ear_name(view.ear));
    progress(page, view);
    page.words(&tr(AFTER_EACH), 3.0);
    let now = if view.answerable {
        DID_YOU_HEAR
    } else {
        PLAYING
    };
    page.small_line(&tr(now), FxColor::HighlightedText, 24.0);
    let row = page.row(44.0);
    let half = (row.width() - layout::GAP) / 2.0;
    for (index, (label, heard)) in [(tr(I_HEARD), true), (tr(I_DID_NOT), false)]
        .into_iter()
        .enumerate()
    {
        let left = row.left() + index as f32 * (half + layout::GAP);
        let rect = Rect::from_min_size(pos2(left, row.top()), vec2(half, row.height()));
        let action = act(HearingAction::Answer(heard));
        page.button(rect, &label, action, view.answerable);
    }
    page.words(&tr(ANSWER_KEYS), 2.0);
    if view.answerable && page.response.actions.is_empty() {
        // A key held down is one answer, not one for every tone to come.
        let answer = page.ui.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Key {
                    key: Key::Num1,
                    pressed: true,
                    repeat: false,
                    ..
                } => Some(true),
                egui::Event::Key {
                    key: Key::Num2,
                    pressed: true,
                    repeat: false,
                    ..
                } => Some(false),
                _ => None,
            })
        });
        if let Some(heard) = answer {
            page.response.push(act(HearingAction::Answer(heard)));
        }
    }
    let stop = tr(STOP);
    page.footer(&[], &[(stop.as_str(), OcAction::Stop, true)]);
}

fn result(page: &mut Page<'_, '_>, view: &HearingView) {
    page.heading(&tr(HEARING_CHECK));
    if view.even {
        page.words(&tr(NOTHING_TO_ADJUST), 2.0);
        if view.saved {
            page.words(&tr(EARLIER_KEPT), 2.0);
        }
    } else {
        graph(page, view);
        page.words(&tr(AT_MOST), 3.0);
        if view.no_profile {
            page.words(&tr(WITHOUT_PROFILE), 2.0);
        }
    }
    match view.hint {
        Some(HearingHint::SidesDiffer) => page.words(&tr(SIDES_DIFFER), 3.0),
        Some(HearingHint::LargeLoss) => page.words(&tr(LARGE_LOSS), 3.0),
        None => {}
    }
    let (remove, cancel, save) = (tr(REMOVE_HEARING), tr("Cancel"), tr("Save"));
    let mut left = Vec::new();
    if view.saved {
        left.push((remove.as_str(), act(HearingAction::Remove), true));
    }
    if view.even {
        let close = tr("Close");
        page.footer(&left, &[(close.as_str(), act(HearingAction::Back), true)]);
        return;
    }
    hold(page, view.comparing);
    page.footer(
        &left,
        &[
            (cancel.as_str(), act(HearingAction::Back), true),
            (save.as_str(), act(HearingAction::Save), true),
        ],
    );
}

/// "Hold to compare": the gains rest, level-matched, for as long as it is held — by the pointer, or
/// by Space or Enter while it has the focus.
fn hold(page: &mut Page<'_, '_>, comparing: bool) {
    let row = page.row(layout::BUTTON_HEIGHT);
    let label = tr(HOLD_TO_COMPARE);
    let width = page.label_width(&label).min(row.width());
    let rect = Rect::from_min_size(row.min, vec2(width, row.height()));
    let response = TextButton::new(&label).show(page.ui, rect, page.palette, page.id.with("hold"));
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, comparing, &label));
    let held = is_held(page.ui, &response);
    if held != comparing {
        page.response.push(act(HearingAction::Compare(held)));
    }
}

/// The graph's ends.
const LOWEST_HZ: f32 = 250.0;
const HIGHEST_HZ: f32 = 16_000.0;
const HIGHEST_DB: f32 = 8.0;

fn hz_label(hz: f32) -> String {
    if hz < 1000.0 {
        format!("{hz:.0} Hz")
    } else {
        format!("{:.0} kHz", hz / 1000.0)
    }
}

/// What is raised on each side, the left's line whole with round points and the right's dashed with
/// square ones, so that they are told apart without their colours; and all of it in words for a
/// screen reader.
fn graph(page: &mut Page<'_, '_>, view: &HearingView) {
    let same = view.ear == HearingEar::Both;
    let sides: &[(usize, &str)] = if same {
        &[(0, BOTH_EARS)]
    } else {
        &[(0, LEFT_EAR), (1, RIGHT_EAR)]
    };
    let colours = [FxColor::HighlightedText, FxColor::DefaultText].map(|c| page.palette.color(c));
    let line = |painter: &egui::Painter, points: Vec<egui::Pos2>, side: usize| {
        let stroke = Stroke::new(2.0, colours[side]);
        if side == 0 {
            painter.line(points, stroke);
        } else {
            painter.extend(egui::Shape::dashed_line(&points, stroke, 6.0, 4.0));
        }
    };
    let legend = page.row(16.0);
    let mut x = legend.left();
    for &(side, name) in sides {
        let y = legend.center().y;
        line(page.ui.painter(), vec![pos2(x, y), pos2(x + 28.0, y)], side);
        let drawn = page.ui.painter().text(
            pos2(x + 34.0, y),
            Align2::LEFT_CENTER,
            tr(name),
            small_font(),
            page.palette.color(FxColor::DefaultText),
        );
        x = drawn.right() + 24.0;
    }
    let whole = page.row(110.0);
    let rect = Rect::from_min_max(pos2(whole.left() + 46.0, whole.top()), whole.max)
        .with_max_y(whole.bottom() - 18.0);
    let name = sides
        .iter()
        .map(|&(side, name)| {
            let gains: Vec<String> = (view.points[side].iter())
                .map(|&(hz, db)| format!("{} {}", hz_label(hz), decibels(db.max(0.0))))
                .collect();
            format!("{}: {}", tr(name), gains.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ");
    let response = page
        .ui
        .interact(whole, page.id.with("graph"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &name));
    let faint = colours[0].gamma_multiply(0.15);
    let span = (HIGHEST_HZ / LOWEST_HZ).ln();
    let to_x =
        |hz: f32| rect.left() + ((hz / LOWEST_HZ).ln() / span).clamp(0.0, 1.0) * rect.width();
    let to_y =
        |db: f32| rect.bottom() - 4.0 - (db / HIGHEST_DB).clamp(0.0, 1.0) * (rect.height() - 8.0);
    let painter = page.ui.painter();
    let small = egui::FontId::new(11.0, small_font().family);
    let words = page.palette.color(FxColor::DefaultText);
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, colours[0].gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    for db in [0.0, 3.0, 6.0] {
        let y = to_y(db);
        painter.line_segment(
            [pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(1.0, faint),
        );
        painter.text(
            pos2(rect.left() - 6.0, y),
            Align2::RIGHT_CENTER,
            decibels(db),
            small.clone(),
            words,
        );
    }
    for hz in HEARING_HZ
        .into_iter()
        .filter(|hz| *hz != 3000.0 && *hz != 6000.0)
    {
        let x = to_x(hz);
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.0, faint),
        );
        painter.text(
            pos2(x, rect.bottom() + 3.0),
            Align2::CENTER_TOP,
            hz_label(hz),
            small.clone(),
            words,
        );
    }
    for &(side, _) in sides {
        let at = |&(hz, db): &(f32, f32)| pos2(to_x(hz), to_y(db));
        let finite = |(hz, db): &&(f32, f32)| hz.is_finite() && db.is_finite();
        let curve: Vec<_> = (view.curves[side].iter().filter(finite)).map(at).collect();
        if curve.len() > 1 {
            line(painter, curve, side);
        }
        for point in view.points[side].iter().filter(finite).map(at) {
            if side == 0 {
                painter.circle_filled(point, 3.5, colours[side]);
            } else {
                let square = Rect::from_center_size(point, vec2(6.0, 6.0));
                painter.rect_filled(square, CornerRadius::ZERO, colours[side]);
            }
        }
    }
}

/// The page at each of its stages, filled as full as it gets: for the tests, here and of the crate's
/// text fits.
#[doc(hidden)]
#[must_use]
pub fn every_stage() -> Vec<(&'static str, HearingView)> {
    let full = HearingView {
        listener: Some(Listener::BuiltIn),
        suggested: Some(Listener::Headphones),
        can_play: true,
        note: Some(crossfx_core::i18n::tr_args(
            super::PROCESSED_BY,
            &["Realtek Audio Console"],
        )),
        saved: true,
        progress: 0.4,
        can_skip: true,
        no_profile: true,
        ..HearingView::default()
    };
    let points = |scale: f32| -> Vec<(f32, f32)> {
        (HEARING_HZ.iter().zip(0u8..))
            .map(|(&hz, band)| (hz, f32::from(band) * scale))
            .collect()
    };
    let at = |stage, ear| HearingView {
        stage,
        ear,
        ..full.clone()
    };
    let result = HearingView {
        curves: [points(1.0), points(0.7)],
        points: [points(1.0), points(0.7)],
        hint: Some(HearingHint::LargeLoss),
        ..at(HearingStage::Result, HearingEar::Right)
    };
    vec![
        ("intro", full.clone()),
        ("prepare", at(HearingStage::Prepare, HearingEar::Left)),
        ("asking", at(HearingStage::Asking, HearingEar::Left)),
        (
            "answering",
            HearingView {
                answerable: true,
                ..at(HearingStage::Asking, HearingEar::Both)
            },
        ),
        ("paused", at(HearingStage::Paused, HearingEar::Right)),
        ("break", at(HearingStage::Break, HearingEar::Right)),
        ("failed", at(HearingStage::Failed, HearingEar::Left)),
        ("silent", at(HearingStage::Silent, HearingEar::Left)),
        (
            "even",
            HearingView {
                even: true,
                hint: Some(HearingHint::SidesDiffer),
                ..result.clone()
            },
        ),
        ("result", result),
    ]
}

/// The words of the page and the lines it gives each, for the test over every language.
#[cfg(test)]
pub(super) const WORDS: [(&str, usize); 17] = [
    (NOT_MEDICAL, 3),
    (NOT_EACH_EAR, 1),
    (SET_VOLUME, 3),
    (HOW_LOUD, 3),
    (QUIET_SOUNDS, 2),
    (HOW_LONG, 3),
    (AFTER_EACH, 3),
    (ANSWER_KEYS, 2),
    (PAUSED, 2),
    (ONE_EAR_DONE, 2),
    (TURN_BACK, 2),
    (NOTHING_TO_ADJUST, 2),
    (EARLIER_KEPT, 2),
    (AT_MOST, 3),
    (WITHOUT_PROFILE, 2),
    (SIDES_DIFFER, 3),
    (LARGE_LOSS, 3),
];

/// What the application says over the page's buttons.
#[cfg(test)]
pub(super) const MESSAGES: [&str; 7] = [
    VOLUME_CHANGED,
    OUTPUT_CHANGED,
    HEARD_SILENCE,
    ANSWERS_DISAGREE,
    NO_SOUND_HEARD,
    NO_SOUND_HEARD_HERE,
    NOTHING_LEFT,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Palette;
    use crate::assets::AssetCache;
    use crate::dialogs::output_calibration::{
        OcPage, OutputCalibrationDialog, OutputCalibrationView,
    };
    use crate::dialogs::tests::test_context;
    use crossfx_core::ThemeMode;
    use egui::{Event, Modifiers, PointerButton, Pos2};

    fn window(page: HearingView) -> OutputCalibrationView {
        OutputCalibrationView {
            hearing_page: Some(page),
            ..super::super::tests::sample(OcPage::Hearing)
        }
    }

    /// One frame of the page: what was asked for, and the words drawn with where they are.
    fn frame(
        ctx: &egui::Context,
        page: &HearingView,
        events: Vec<Event>,
    ) -> (Vec<OcAction>, Vec<(String, Rect)>) {
        frame_of(ctx, &window(page.clone()), events)
    }

    fn frame_of(
        ctx: &egui::Context,
        view: &OutputCalibrationView,
        events: Vec<Event>,
    ) -> (Vec<OcAction>, Vec<(String, Rect)>) {
        let mut assets = AssetCache::new();
        let outer = Rect::from_min_size(Pos2::ZERO, view.window_size());
        let input = egui::RawInput {
            screen_rect: Some(outer),
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            actions = OutputCalibrationDialog::new(view)
                .show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Dark),
                    &mut assets,
                    "test",
                )
                .actions;
        });
        output.textures_delta.clear();
        let texts = (std::mem::take(&mut output.shapes).into_iter())
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    Rect::from_min_size(text.pos, text.galley.size()),
                )),
                _ => None,
            })
            .collect();
        (actions, texts)
    }

    fn stage(name: &str) -> HearingView {
        let mut stages = every_stage().into_iter();
        stages.find(|(known, _)| *known == name).expect(name).1
    }

    fn press(key: Key, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn every_stage_draws_and_asks_for_nothing_by_itself() {
        let ctx = test_context();
        for (name, page) in every_stage() {
            let (actions, texts) = frame(&ctx, &page, Vec::new());
            assert!(actions.is_empty(), "{name}: {actions:?}");
            assert!(texts.len() > 3, "{name}");
        }
    }

    #[test]
    fn the_answers_have_keys_and_buttons_only_once_the_tone_is_over() {
        let answer = |heard| [act(HearingAction::Answer(heard))];
        for (name, answers) in [("asking", false), ("answering", true)] {
            let page = stage(name);
            for (key, heard) in [(Key::Num1, true), (Key::Num2, false)] {
                let ctx = test_context();
                let (actions, _) = frame(&ctx, &page, vec![press(key, false)]);
                assert_eq!(actions == answer(heard), answers, "{name}: {key:?}");
                let (actions, _) = frame(&ctx, &page, vec![press(key, true)]);
                assert!(actions.is_empty(), "a key held down is no answer");
            }
            for (label, heard) in [(I_HEARD, true), (I_DID_NOT, false)] {
                let ctx = test_context();
                let (_, texts) = frame(&ctx, &page, Vec::new());
                let at = texts.iter().find(|(text, _)| text == label).expect(label);
                let at = at.1.center();
                let button = |pressed| Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                frame(&ctx, &page, vec![Event::PointerMoved(at)]);
                frame(&ctx, &page, vec![button(true)]);
                let (actions, _) = frame(&ctx, &page, vec![button(false)]);
                assert_eq!(actions == answer(heard), answers, "{name}: {label}");
            }
        }
    }

    /// The comparison lasts as long as the button is held, the pointer still or not: egui itself
    /// drops the press after 0.8 s, and the sound came back under the finger (found live on 1.3.0).
    #[test]
    fn hold_to_compare_lasts_as_long_as_it_is_held() {
        let profile = super::super::tests::sample(OcPage::Profile);
        for (view, wanted) in [
            (window(stage("result")), act(HearingAction::Compare(true))),
            (profile, OcAction::Compare(true)),
        ] {
            let ctx = test_context();
            let (_, texts) = frame_of(&ctx, &view, Vec::new());
            let label = tr(HOLD_TO_COMPARE);
            let at = texts
                .iter()
                .find(|(text, _)| *text == label)
                .expect("the button")
                .1
                .center();
            let button = |pressed, pos| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame_of(&ctx, &view, vec![Event::PointerMoved(at)]);
            frame_of(&ctx, &view, vec![button(true, at)]);
            // Three seconds at 60 frames a second; the hand moves a little after two.
            for n in 0..180 {
                let away = at + egui::vec2(9.0, 3.0);
                let events = if n == 120 {
                    vec![Event::PointerMoved(away)]
                } else {
                    Vec::new()
                };
                let (actions, _) = frame_of(&ctx, &view, events);
                assert!(actions.contains(&wanted), "let go after {n} frames");
            }
            frame_of(&ctx, &view, vec![button(false, at)]);
            let (actions, _) = frame_of(&ctx, &view, Vec::new());
            assert!(!actions.contains(&wanted), "held after the release");
        }
    }

    #[test]
    fn everything_on_a_stage_is_reached_by_tab_and_pressed_by_space() {
        for (name, wanted) in [
            (
                "intro",
                vec![
                    act(HearingAction::Next),
                    act(HearingAction::Listen(Listener::Headphones)),
                ],
            ),
            ("prepare", vec![act(HearingAction::Start)]),
            ("asking", vec![OcAction::Stop]),
            (
                "answering",
                vec![
                    act(HearingAction::Answer(true)),
                    act(HearingAction::Answer(false)),
                ],
            ),
            (
                "paused",
                vec![act(HearingAction::GoOn), act(HearingAction::StartAgain)],
            ),
            (
                "silent",
                vec![act(HearingAction::SkipEar), act(HearingAction::StartAgain)],
            ),
            (
                "result",
                vec![
                    act(HearingAction::Save),
                    act(HearingAction::Compare(true)),
                    act(HearingAction::Remove),
                ],
            ),
        ] {
            let ctx = test_context();
            let page = stage(name);
            let mut reached = Vec::new();
            frame(&ctx, &page, Vec::new());
            for _ in 0..12 {
                frame(&ctx, &page, vec![press(Key::Tab, false)]);
                reached.extend(frame(&ctx, &page, vec![press(Key::Space, false)]).0);
                let up = Event::Key {
                    key: Key::Space,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                };
                reached.extend(frame(&ctx, &page, vec![up]).0);
            }
            for action in wanted {
                assert!(
                    reached.contains(&action),
                    "{name}: {action:?} in {reached:?}"
                );
            }
        }
    }

    /// "Nothing to adjust" with an earlier check saved: closing brings that one back, so the page
    /// says that it is kept (N14-5).
    #[test]
    fn even_answers_say_that_an_earlier_check_is_kept() {
        let ctx = test_context();
        for saved in [true, false] {
            let page = HearingView {
                saved,
                ..stage("even")
            };
            let (_, texts) = frame(&ctx, &page, Vec::new());
            let says = |words: &str| texts.iter().any(|(text, _)| text == words);
            assert!(says(NOTHING_TO_ADJUST));
            assert_eq!(says(EARLIER_KEPT), saved, "{texts:?}");
        }
    }

    /// Translations are longer than the English they are made from: words a third longer have to
    /// fit before there are any.
    #[test]
    fn words_a_third_longer_than_the_english_fit_their_lines() {
        let ctx = test_context();
        let across = layout::CONTENT_SIZE.x - 2.0 * layout::MARGIN;
        crate::dialogs::tests::frame(&ctx, |ui| {
            let messages = MESSAGES.map(|text| (text, 2));
            for (text, lines) in WORDS.into_iter().chain(messages) {
                let words: Vec<&str> = text.split(' ').collect();
                let longer = format!("{text} {}", words[..words.len().div_ceil(3)].join(" "));
                let colour = egui::Color32::PLACEHOLDER;
                let galley = ui.painter().layout(longer, small_font(), colour, across);
                assert!(galley.rows.len() <= lines, "{text}: {}", galley.rows.len());
            }
        });
    }

    #[test]
    fn the_view_prints_nothing_of_the_graph() {
        let printed = format!("{:?}", stage("result"));
        assert!(
            !printed.contains("4.2") && !printed.contains("8000"),
            "{printed}"
        );
    }
}
