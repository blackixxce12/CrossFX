//! The page of the sweep: a tone that rises or falls, two buttons held where it got louder or
//! quieter, the places marked that way one by one, and what comes of them as a curve to compare and
//! to save.
//!
//! A mark is where the button went down and where it came up, so the page owes the application
//! both: [`SweepAction::Press`] once, and [`SweepAction::Release`] once whatever ends it — the key
//! or the pointer coming up, the pointer leaving the button, the window losing the focus, the
//! sound ending or the page going ([`Hold`]).
//!
//! What is marked is what one person hears. It is drawn, and read out to a screen reader;
//! [`SweepView`] and [`SweepMark`] print themselves without it, since what is printed can end in a
//! log.

use super::by_ear::{self, START_QUIETLY, Scale, hz_text};
use super::{
    BACK, LOUDER, Listener, NEXT, NOTHING_CHANGED, OcAction, Page, STOP, SWEEP, decibels, layout,
};
use crate::dialogs::browser_extras::REMOVE;
use crate::dialogs::{TextButton, draw_truncated, small_font};
use crate::theme::FxColor;
use crossfx_core::i18n::{tr, tr_args};
use egui::{
    Align2, CornerRadius, Id, Key, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2,
    vec2,
};

pub const SWEEP_ABOUT: &str = "A quiet tone goes from low to high. Hold a button while it sounds \
                               louder or quieter than before, and CrossFX evens out that place.";
pub const SWEEP_SEAT: &str = "A jump in the tone can also come from how the headphones sit. Move \
                              them a little and listen again.";
/// Before the first pass, and in the review of the place of one.
pub const SWEEP_DIPS: &str = "Narrow dips high in the treble are not raised: that would only strain \
                              the headphones.";
/// Of a quieter place at the very top, which is where hearing ends rather than a dip.
pub const SWEEP_EDGE: &str = "The tone fades away at the top here, so it is not raised.";
pub const SWEEP_NOISE: &str = "Noise instead of a tone";
pub const SWEEP_GOT_LOUDER: &str = "It got louder";
pub const SWEEP_GOT_QUIETER: &str = "It got quieter";
pub const SWEEP_KEYS: &str = "You can also hold the Up key (louder) or the Down key (quieter).";
pub const SWEEP_FULL: &str = "No more places can be marked.";
pub const SWEEP_PLACE: &str = "Place %s of %s";
pub const SWEEP_PEAK: &str = "It sounded louder here, so CrossFX turns it down.";
pub const SWEEP_DIP: &str = "It sounded quieter here, so CrossFX turns it up a little.";
pub const SWEEP_FREQUENCY: &str = "Frequency";
pub const SWEEP_STRENGTH: &str = "Strength";
pub const SWEEP_WIDTH: &str = "Width";
pub const SWEEP_LOOP: &str = "Repeat this place";
pub const SWEEP_DROP: &str = "Drop this place";
pub const SWEEP_OTHER_WAY: &str = "Sweep again the other way";

/// Where the page stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SweepStage {
    /// What it is, and who listens.
    #[default]
    Intro,
    /// The tone, and the buttons to hold.
    Playing,
    /// The places marked, one at a time.
    Review,
    Result,
}

/// What the user heard the tone do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SweepHeard {
    Louder,
    Quieter,
}

/// One place marked.
#[derive(Clone, PartialEq, Default)]
pub struct SweepMark {
    pub hz: f32,
    /// What is done about it: below 0 it is turned down, since it was heard louder.
    pub db: f32,
    pub width_oct: f32,
    /// Why nothing is done about it, translated.
    pub refused: Option<String>,
}

impl std::fmt::Debug for SweepMark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SweepMark").finish_non_exhaustive()
    }
}

impl SweepMark {
    /// Where it begins and ends, Hz.
    fn ends(&self) -> (f32, f32) {
        let half = 2.0_f32.powf(self.width_oct.clamp(0.0, 10.0) / 2.0);
        (self.hz / half, self.hz * half)
    }

    fn heard(&self) -> SweepHeard {
        if self.db > 0.0 {
            SweepHeard::Quieter
        } else {
            SweepHeard::Louder
        }
    }
}

/// What the page shows.
#[derive(Clone, PartialEq, Default)]
pub struct SweepView {
    pub stage: SweepStage,
    /// Who listens, by the user's answer here; and what the device suggests, outlined.
    pub listener: Option<Listener>,
    pub suggested: Option<Listener>,
    /// The tone can be played now. What is in the way is the window's message.
    pub can_play: bool,
    /// A warning, translated.
    pub note: Option<String>,
    /// A sweep is saved for the device: it can be removed.
    pub saved: bool,
    /// Noise in a narrow band instead of a tone.
    pub noise: bool,
    /// The sweep plays; on the review, the place shown plays in a loop.
    pub playing: bool,
    pub can_louder: bool,
    /// Where the sweep is.
    pub at_hz: Option<f32>,
    /// Where it goes from and to, the lower first.
    pub range_hz: (f32, f32),
    /// The button the application takes for held.
    pub pressed: Option<SweepHeard>,
    pub marks: Vec<SweepMark>,
    /// There is no room for another mark.
    pub full: bool,
    /// The mark the review is at.
    pub picked: usize,
    /// How much of the correction is used, 0..=1.
    pub strength: f32,
    /// The response of what is found, `(Hz, dB)` from low to high.
    pub curve: Vec<(f32, f32)>,
    /// "Hold to compare" is held.
    pub comparing: bool,
}

/// Without the marks (module docs).
impl std::fmt::Debug for SweepView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SweepView")
            .field("stage", &self.stage)
            .field("playing", &self.playing)
            .finish_non_exhaustive()
    }
}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SweepAction {
    /// The way here from the start page.
    Open,
    /// The start page's switch for the sweep saved.
    On(bool),
    /// To the page before, or off the sweep: what is not saved is dropped.
    Back,
    Listen(Listener),
    /// Noise instead of a tone.
    Noise(bool),
    Start,
    /// Once more, the other way.
    Again,
    Louder,
    /// A button or its key went down.
    Press(SweepHeard),
    /// It came up, or cannot be known to be down any more.
    Release,
    /// Look at this mark.
    Pick(usize),
    Stronger,
    Weaker,
    Lower,
    Higher,
    Wider,
    Narrower,
    /// Take the mark shown away.
    Drop,
    /// On to the mark after, and from the last one to the result.
    NextMark,
    /// The mark shown sounds round and round.
    Loop(bool),
    /// How much of the correction to use, 0..=1.
    Strength(f32),
    /// "Hold to compare" pressed (`true`) or let go.
    Compare(bool),
    Save,
    /// Drop the device's saved sweep.
    Remove,
}

const fn act(action: SweepAction) -> OcAction {
    OcAction::Sweep(action)
}

/// What the page has told the application of its two buttons, kept from frame to frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Hold {
    /// Pressed, and not released yet.
    told: Option<SweepHeard>,
    /// What is still down has had its press, or came down when none was wanted: it takes a new one.
    spent: bool,
}

/// What one frame saw of them.
#[derive(Debug, Clone, Copy, Default)]
struct Seen {
    /// Held, by the pointer or a key: louder, quieter.
    held: [bool; 2],
    /// Went down and came up within the frame.
    tapped: Option<SweepHeard>,
    /// No key of the page's and no pointer button is down.
    free: bool,
    /// A press is wanted now.
    wanted: bool,
}

impl Hold {
    /// What to tell the application, in order.
    fn step(&mut self, seen: Seen) -> Vec<SweepAction> {
        let held = |heard: SweepHeard| seen.held[usize::from(heard == SweepHeard::Quieter)];
        let mut says = Vec::new();
        if seen.free {
            self.spent = false;
        }
        if let Some(told) = self.told {
            if !seen.wanted || !held(told) {
                self.told = None;
                self.spent = !seen.free;
                says.push(SweepAction::Release);
            }
            return says;
        }
        if !seen.wanted {
            self.spent = !seen.free;
        } else if !self.spent {
            let down = [SweepHeard::Louder, SweepHeard::Quieter]
                .into_iter()
                .find(|&heard| held(heard));
            if let Some(heard) = down {
                self.told = Some(heard);
                says.push(SweepAction::Press(heard));
            } else if let Some(heard) = seen.tapped {
                says.extend([SweepAction::Press(heard), SweepAction::Release]);
            }
        }
        says
    }
}

/// Where the page `page_id` keeps its [`Hold`].
fn hold_id(page_id: Id) -> Id {
    page_id.with("held")
}

/// A button still told of as held once its page is not drawn: the release is owed. `page_id` is the
/// sweep page's.
pub(super) fn left(ui: &Ui, page_id: Id) -> Option<OcAction> {
    let hold = ui.data_mut(|data| data.remove_temp::<Hold>(hold_id(page_id)))?;
    hold.told.map(|_| act(SweepAction::Release))
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, view: &SweepView) {
    if view.stage != SweepStage::Playing
        && let Some(release) = left(page.ui, page.id)
    {
        page.response.push(release);
    }
    match view.stage {
        SweepStage::Intro => intro(page, view),
        SweepStage::Playing => playing(page, view),
        SweepStage::Review => review(page, view),
        SweepStage::Result => result(page, view),
    }
}

fn intro(page: &mut Page<'_, '_>, view: &SweepView) {
    page.heading(&tr(SWEEP));
    page.words(&tr(SWEEP_ABOUT), 3.0);
    let listen = |who| act(SweepAction::Listen(who));
    if by_ear::who(page, view.listener, view.suggested, listen) {
        page.words(&tr(START_QUIETLY), 2.0);
        page.words(&tr(SWEEP_SEAT), 2.0);
        page.words(&tr(SWEEP_DIPS), 2.0);
        page.tick(&tr(SWEEP_NOISE), view.noise, |on| {
            act(SweepAction::Noise(on))
        });
        if let Some(note) = &view.note {
            page.words(note, 2.0);
        }
    }
    let (back, remove, start) = (tr(BACK), tr(REMOVE), tr("Start"));
    let mut left = vec![(back.as_str(), act(SweepAction::Back), true)];
    if view.saved {
        left.push((remove.as_str(), act(SweepAction::Remove), true));
    }
    let enabled = view.can_play && view.listener == Some(Listener::Headphones);
    page.footer(&left, &[(start.as_str(), act(SweepAction::Start), enabled)]);
}

fn playing(page: &mut Page<'_, '_>, view: &SweepView) {
    page.heading(&tr(SWEEP));
    strip(page, view);
    let row = page.row(64.0);
    let half = (row.width() - layout::GAP) / 2.0;
    // Nothing can be marked before the tone is heard. A mark begun is let end, even the last.
    let can_mark = view.playing && view.at_hz.is_some() && (!view.full || view.pressed.is_some());
    let mut seen = Seen {
        wanted: can_mark && page.ui.input(|i| i.focused),
        ..Seen::default()
    };
    for (index, (label, heard)) in [
        (tr(SWEEP_GOT_LOUDER), SweepHeard::Louder),
        (tr(SWEEP_GOT_QUIETER), SweepHeard::Quieter),
    ]
    .into_iter()
    .enumerate()
    {
        let left = row.left() + index as f32 * (half + layout::GAP);
        let rect = Rect::from_min_size(pos2(left, row.top()), vec2(half, row.height()));
        let id = page.id.with(("heard", index));
        let response =
            (TextButton::new(&label).enabled(can_mark)).show(page.ui, rect, page.palette, id);
        let down = view.pressed == Some(heard);
        response.widget_info(|| WidgetInfo::selected(Role::Button, can_mark, down, &label));
        if down {
            page.ui.painter().rect_stroke(
                rect,
                CornerRadius::same(6),
                Stroke::new(2.0, page.palette.color(FxColor::HighlightedText)),
                StrokeKind::Outside,
            );
        }
        if can_mark {
            seen.held[index] = by_ear::holds(page.ui, &response);
            if response.clicked() {
                seen.tapped = Some(heard);
            }
        }
    }
    by_ear::keep_arrows(page.ui, false);
    page.ui.input(|input| {
        for (index, (key, heard)) in [
            (Key::ArrowUp, SweepHeard::Louder),
            (Key::ArrowDown, SweepHeard::Quieter),
        ]
        .into_iter()
        .enumerate()
        {
            seen.held[index] |= input.key_down(key);
            // Down and up between two frames: `key_down` never saw it.
            let tapped = input.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key: pressed, pressed: true, repeat: false, .. }
                    if *pressed == key)
            });
            if tapped {
                seen.tapped = Some(heard);
            }
        }
        let keys = [Key::ArrowUp, Key::ArrowDown, Key::Space, Key::Enter];
        seen.free = !input.pointer.any_down() && !keys.iter().any(|key| input.key_down(*key));
    });
    let id = hold_id(page.id);
    let mut hold: Hold = page.ui.data(|data| data.get_temp(id)).unwrap_or_default();
    let mut says = hold.step(seen);
    if says.is_empty() && hold.told.is_none() && view.pressed.is_some() {
        // The application holds what this page knows nothing of.
        says.push(SweepAction::Release);
    }
    page.ui.data_mut(|data| data.insert_temp(id, hold));
    for action in says {
        page.response.push(act(action));
    }
    page.words(&tr(SWEEP_KEYS), 2.0);
    if view.full {
        page.small_line(&tr(SWEEP_FULL), FxColor::HighlightedText, 18.0);
    }
    if let Some(note) = &view.note {
        page.words(note, 2.0);
    }
    let (louder, stop) = (tr(LOUDER), tr(STOP));
    page.footer(
        &[(louder.as_str(), act(SweepAction::Louder), view.can_louder)],
        &[(stop.as_str(), OcAction::Stop, true)],
    );
}

/// The frequencies the sweep goes over, with the place it is at and the marks made: a hill for what
/// got louder, a hollow for what got quieter, only outlined where nothing is done about it.
fn strip(page: &mut Page<'_, '_>, view: &SweepView) {
    let known = |hz: f32| hz.is_finite() && hz > 0.0;
    let (low, high) = match view.range_hz {
        (low, high) if known(low) && known(high) && high > low => (low, high),
        _ => (1000.0, 16_000.0),
    };
    let at = view.at_hz.filter(|hz| known(*hz));
    let now = at.map_or_else(|| "\u{2026}".to_owned(), hz_text);
    page.small_line(&now, FxColor::HighlightedText, 18.0);
    let whole = page.row(96.0);
    let rect = whole.with_max_y(whole.bottom() - 18.0);
    let marks: Vec<String> = (view.marks.iter())
        .map(|mark| {
            let way = match mark.heard() {
                SweepHeard::Louder => "+",
                SweepHeard::Quieter => "\u{2212}",
            };
            format!("{} {way}", hz_text(mark.hz))
        })
        .collect();
    let name = format!("{}: {now}; {}", tr(SWEEP), marks.join(", "));
    let response = (page.ui).interact(whole, page.id.with("strip"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &name));
    let span = (high / low).ln();
    let to_x = |hz: f32| rect.left() + ((hz / low).ln() / span).clamp(0.0, 1.0) * rect.width();
    let colour = page.palette.color(FxColor::HighlightedText);
    let words = page.palette.color(FxColor::DefaultText);
    let small = egui::FontId::new(11.0, small_font().family);
    let painter = page.ui.painter();
    let middle = rect.center().y;
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, colour.gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [pos2(rect.left(), middle), pos2(rect.right(), middle)],
        Stroke::new(1.0, colour.gamma_multiply(0.3)),
    );
    for hz in (0..11).map(|octave| 31.25 * 2.0_f32.powi(octave)) {
        if hz < low * 0.99 || hz > high * 1.01 {
            continue;
        }
        let x = to_x(hz);
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.0, colour.gamma_multiply(0.15)),
        );
        let label = if hz < 1000.0 {
            hz_text(hz)
        } else {
            format!("{:.0} kHz", hz / 1000.0)
        };
        let under = pos2(x, rect.bottom() + 3.0);
        painter.text(under, Align2::CENTER_TOP, label, small.clone(), words);
    }
    for mark in view.marks.iter().filter(|mark| known(mark.hz)) {
        let (from, to) = mark.ends();
        // Wide enough to be seen, however narrow it is.
        let centre = to_x(mark.hz);
        let (from, to) = (to_x(from).min(centre - 4.0), to_x(to).max(centre + 4.0));
        let height = match mark.heard() {
            SweepHeard::Louder => -26.0,
            SweepHeard::Quieter => 26.0,
        };
        let points = vec![
            pos2(from, middle),
            pos2(centre, middle + height),
            pos2(to, middle),
        ];
        let fill = if mark.refused.is_some() {
            egui::Color32::TRANSPARENT
        } else {
            colour.gamma_multiply(0.45)
        };
        let outline = Stroke::new(1.5, colour.gamma_multiply(0.8));
        painter.add(egui::Shape::convex_polygon(points, fill, outline));
    }
    if let Some(hz) = at {
        let x = to_x(hz);
        let wide = if view.pressed.is_some() { 4.0 } else { 2.0 };
        painter.line_segment(
            [pos2(x, rect.top() + 2.0), pos2(x, rect.bottom() - 2.0)],
            Stroke::new(wide, words),
        );
        painter.circle_filled(pos2(x, middle), 3.0 + wide, words);
    }
}

fn review(page: &mut Page<'_, '_>, view: &SweepView) {
    let next = tr(NEXT);
    let back = tr(BACK);
    let picked = view.picked.min(view.marks.len().saturating_sub(1));
    let Some(mark) = view.marks.get(picked) else {
        page.heading(&tr(SWEEP));
        page.words(&tr(NOTHING_CHANGED), 2.0);
        other_way(page, view);
        page.footer(
            &[(back.as_str(), act(SweepAction::Back), true)],
            &[(next.as_str(), act(SweepAction::NextMark), true)],
        );
        return;
    };
    let count = view.marks.len().to_string();
    let place = |index: usize| tr_args(SWEEP_PLACE, &[&(index + 1).to_string(), &count]);
    page.heading(&place(picked));
    chips(page, view, picked, &place);
    match (&mark.refused, mark.heard()) {
        // The reason alone: nothing is done about this place.
        (Some(refused), _) => {
            let rect = page.row(36.0);
            let colour = page.palette.color(FxColor::HighlightedText);
            crate::dialogs::draw_wrapped(page.ui.painter(), refused, small_font(), colour, rect);
        }
        (None, SweepHeard::Louder) => page.words(&tr(SWEEP_PEAK), 2.0),
        (None, SweepHeard::Quieter) => page.words(&tr(SWEEP_DIP), 2.0),
    }
    let (from, to) = mark.ends();
    let width = format!("{} \u{2013} {}", hz_text(from), hz_text(to));
    for (label, value, less, more) in [
        (
            tr(SWEEP_FREQUENCY),
            hz_text(mark.hz),
            SweepAction::Lower,
            SweepAction::Higher,
        ),
        (
            tr(SWEEP_STRENGTH),
            decibels(mark.db),
            SweepAction::Weaker,
            SweepAction::Stronger,
        ),
        (
            tr(SWEEP_WIDTH),
            width,
            SweepAction::Narrower,
            SweepAction::Wider,
        ),
    ] {
        change(page, &label, &value, act(less), act(more));
    }
    page.tick(&tr(SWEEP_LOOP), view.playing, |on| {
        act(SweepAction::Loop(on))
    });
    let (drop, louder) = (tr(SWEEP_DROP), tr(LOUDER));
    page.button_row(&[
        (drop.as_str(), act(SweepAction::Drop), true),
        (louder.as_str(), act(SweepAction::Louder), view.can_louder),
    ]);
    page.footer(
        &[(back.as_str(), act(SweepAction::Back), true)],
        &[(next.as_str(), act(SweepAction::NextMark), true)],
    );
}

/// The marks in a row, to go to any of them.
fn chips(
    page: &mut Page<'_, '_>,
    view: &SweepView,
    picked: usize,
    place: &dyn Fn(usize) -> String,
) {
    let row = page.row(24.0);
    let each = layout::GAP + row.width();
    let width = (each / view.marks.len().max(1) as f32 - layout::GAP).min(80.0);
    for (index, mark) in view.marks.iter().enumerate() {
        let left = row.left() + index as f32 * (width + layout::GAP);
        let rect = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()));
        let label = hz_text(mark.hz);
        let id = page.id.with(("mark", index));
        let response = TextButton::new(&label).show(page.ui, rect, page.palette, id);
        let name = format!("{}: {label}", place(index));
        let chosen = index == picked;
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, &name));
        if chosen {
            page.ui.painter().rect_stroke(
                rect.expand(1.0),
                CornerRadius::same(6),
                Stroke::new(2.0, page.palette.color(FxColor::HighlightedText)),
                StrokeKind::Outside,
            );
        }
        if response.clicked() && !chosen {
            page.response.push(act(SweepAction::Pick(index)));
        }
    }
}

/// One of a mark's numbers between the buttons that lower and raise it.
fn change(page: &mut Page<'_, '_>, label: &str, value: &str, less: OcAction, more: OcAction) {
    let row = page.row(26.0);
    let (minus, plus) = ("\u{2212}", "+");
    let button = 44.0;
    let from = row.left() + 190.0;
    let words = page.palette.color(FxColor::DefaultText);
    let name = Rect::from_min_max(row.min, pos2(from - layout::GAP, row.bottom()));
    let at = Align2::LEFT_CENTER;
    draw_truncated(page.ui.painter(), label, small_font(), words, name, at);
    let first = Rect::from_min_size(pos2(from, row.top()), vec2(button, row.height()));
    let last = Rect::from_min_size(
        pos2(row.right() - button, row.top()),
        vec2(button, row.height()),
    );
    page.button_named(first, minus, &format!("{label}: {minus}"), less, true);
    page.button_named(last, plus, &format!("{label}: {plus}"), more, true);
    let between = Rect::from_min_max(first.right_top(), last.left_bottom()).shrink2(vec2(4.0, 0.0));
    let spoken = format!("{label}: {value}");
    let response = (page.ui).interact(between, page.id.with(("value", label)), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));
    let colour = page.palette.color(FxColor::HighlightedText);
    let at = Align2::CENTER_CENTER;
    draw_truncated(page.ui.painter(), value, small_font(), colour, between, at);
}

/// "Sweep again the other way", on a row of its own.
fn other_way(page: &mut Page<'_, '_>, view: &SweepView) {
    let again = tr(SWEEP_OTHER_WAY);
    page.button_row(&[(again.as_str(), act(SweepAction::Again), view.can_play)]);
}

fn result(page: &mut Page<'_, '_>, view: &SweepView) {
    page.heading(&tr(SWEEP));
    // By the marks, not by the curve: with the strength at 0 it is flat, and the slider stays.
    if view.marks.iter().all(|mark| mark.refused.is_some()) {
        page.words(&tr(NOTHING_CHANGED), 2.0);
        other_way(page, view);
        let (remove, close) = (tr(REMOVE), tr("Close"));
        // Closing brings back what is saved, which may be just what was dropped here.
        let left: &[(&str, OcAction, bool)] = if view.saved {
            &[(remove.as_str(), act(SweepAction::Remove), true)]
        } else {
            &[]
        };
        page.footer(left, &[(close.as_str(), act(SweepAction::Back), true)]);
        return;
    }
    by_ear::graph(page, &view.curve, &tr(SWEEP));
    let row = page.row(26.0);
    let name = tr(SWEEP_STRENGTH);
    let words = page.palette.color(FxColor::DefaultText);
    let label = Rect::from_min_size(row.min, vec2(150.0, row.height()));
    let at = Align2::LEFT_CENTER;
    draw_truncated(page.ui.painter(), &name, small_font(), words, label, at);
    let share = format!("{:.0} %", view.strength.clamp(0.0, 1.0) * 100.0);
    let value = Rect::from_min_max(pos2(row.right() - 56.0, row.top()), row.max);
    let at = Align2::RIGHT_CENTER;
    draw_truncated(page.ui.painter(), &share, small_font(), words, value, at);
    let track = Rect::from_min_max(
        pos2(label.right() + layout::GAP, row.top()),
        pos2(value.left() - layout::GAP, row.bottom()),
    );
    let scale = Scale {
        low: 0.0,
        high: 1.0,
        fine: 0.05,
        step: 0.05,
        middle: None,
        owns_arrows: false,
    };
    let (moved, _) = by_ear::slider(page, track, &name, view.strength, &scale);
    if let Some(strength) = moved {
        page.response.push(act(SweepAction::Strength(strength)));
    }
    by_ear::compare(page, view.comparing, |held| act(SweepAction::Compare(held)));
    other_way(page, view);
    if let Some(note) = &view.note {
        page.words(note, 2.0);
    }
    let (cancel, save) = (tr("Cancel"), tr("Save"));
    page.footer(
        &[],
        &[
            (cancel.as_str(), act(SweepAction::Back), true),
            (save.as_str(), act(SweepAction::Save), true),
        ],
    );
}

/// The page at each of its stages, filled as full as it gets: for the tests, here and of the crate's
/// text fits.
#[doc(hidden)]
#[must_use]
pub fn every_stage() -> Vec<(&'static str, SweepView)> {
    let note = tr_args(super::PROCESSED_BY, &["Realtek Audio Console"]);
    // As many as there can be, the last with the longest numbers.
    let marks: Vec<SweepMark> = (0..8_u8)
        .map(|index| SweepMark {
            hz: 1100.0 * 1.45_f32.powi(i32::from(index)),
            db: if index % 2 == 0 { -8.5 } else { 2.5 },
            width_oct: 0.6,
            refused: (index == 7).then(|| note.clone()),
        })
        .collect();
    let full = SweepView {
        listener: Some(Listener::Headphones),
        suggested: Some(Listener::Headphones),
        can_play: true,
        note: Some(note),
        saved: true,
        noise: true,
        playing: true,
        can_louder: true,
        at_hz: Some(3400.0),
        range_hz: (1000.0, 16_000.0),
        marks,
        picked: 7,
        strength: 0.85,
        curve: vec![(20.0, 0.0), (1000.0, 0.0), (3000.0, -8.5), (20_000.0, 0.0)],
        ..SweepView::default()
    };
    let at = |stage| SweepView {
        stage,
        ..full.clone()
    };
    vec![
        ("intro", full.clone()),
        (
            "speakers",
            SweepView {
                listener: Some(Listener::SeparateSpeakers),
                ..full.clone()
            },
        ),
        ("playing", at(SweepStage::Playing)),
        (
            "full",
            SweepView {
                full: true,
                ..at(SweepStage::Playing)
            },
        ),
        (
            "starting",
            SweepView {
                playing: false,
                at_hz: None,
                marks: Vec::new(),
                ..at(SweepStage::Playing)
            },
        ),
        ("review", at(SweepStage::Review)),
        (
            "peak",
            SweepView {
                picked: 0,
                ..at(SweepStage::Review)
            },
        ),
        (
            "nothing marked",
            SweepView {
                marks: Vec::new(),
                ..at(SweepStage::Review)
            },
        ),
        (
            "nothing found",
            SweepView {
                marks: Vec::new(),
                ..at(SweepStage::Result)
            },
        ),
        ("result", at(SweepStage::Result)),
    ]
}

/// The words of the page and the lines it gives each, for the test over every language.
#[cfg(test)]
pub(super) const WORDS: [(&str, usize); 8] = [
    (SWEEP_ABOUT, 3),
    (SWEEP_SEAT, 2),
    (SWEEP_DIPS, 2),
    (SWEEP_EDGE, 2),
    (SWEEP_KEYS, 2),
    (SWEEP_FULL, 1),
    (SWEEP_PEAK, 2),
    (SWEEP_DIP, 2),
];

#[cfg(test)]
mod tests {
    use super::super::by_ear::testing::{
        button, by_keyboard, check_longer, frame, frame_focused, key, place,
    };
    use super::super::testing::click;
    use super::super::{HOLD_TO_COMPARE, OcPage, OutputCalibrationView};
    use super::*;
    use crate::dialogs::tests::test_context;
    use egui::{Event, Pos2};

    fn window(page: SweepView) -> OutputCalibrationView {
        OutputCalibrationView {
            sweep_page: Some(page),
            ..super::super::tests::sample(OcPage::Sweep)
        }
    }

    fn stage(name: &str) -> SweepView {
        let mut stages = every_stage().into_iter();
        stages.find(|(known, _)| *known == name).expect(name).1
    }

    /// The page as the application keeps it: what it says of its buttons comes back in the view.
    struct Live {
        ctx: egui::Context,
        view: SweepView,
        focused: bool,
    }

    impl Live {
        fn new() -> Self {
            let mut live = Self {
                ctx: test_context(),
                view: stage("playing"),
                focused: true,
            };
            live.frame(Vec::new());
            live
        }

        fn frame(&mut self, events: Vec<Event>) -> Vec<SweepAction> {
            let view = window(self.view.clone());
            let (actions, _) = frame_focused(&self.ctx, &view, events, self.focused);
            let actions = actions.into_iter().map(|action| match action {
                OcAction::Sweep(action) => action,
                other => panic!("{other:?}"),
            });
            let actions: Vec<SweepAction> = actions.collect();
            for action in &actions {
                match action {
                    SweepAction::Press(heard) => self.view.pressed = Some(*heard),
                    SweepAction::Release => self.view.pressed = None,
                    _ => {}
                }
            }
            actions
        }

        /// A second of frames in which nothing happens.
        fn wait(&mut self) -> Vec<SweepAction> {
            (0..60).flat_map(|_| self.frame(Vec::new())).collect()
        }

        fn place(&self, label: &str) -> Pos2 {
            place(&self.ctx, &window(self.view.clone()), label)
        }

        /// Hold the button `label` by the pointer.
        fn hold(&mut self, label: &str) -> Vec<SweepAction> {
            let at = self.place(label);
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![button(at, true)])
        }
    }

    const LOUD: SweepAction = SweepAction::Press(SweepHeard::Louder);
    const QUIET: SweepAction = SweepAction::Press(SweepHeard::Quieter);

    #[test]
    fn every_stage_draws_and_asks_for_nothing_by_itself() {
        for (name, page) in every_stage() {
            let (actions, texts) = frame(&test_context(), &window(page), Vec::new());
            assert!(actions.is_empty(), "{name}: {actions:?}");
            assert!(texts.len() > 3, "{name}");
        }
    }

    #[test]
    fn a_key_held_is_one_press_and_one_release() {
        for (which, press) in [(Key::ArrowUp, LOUD), (Key::ArrowDown, QUIET)] {
            let mut live = Live::new();
            assert_eq!(live.frame(vec![key(which, true, false)]), [press]);
            for _ in 0..90 {
                assert_eq!(live.frame(vec![key(which, true, true)]), []);
            }
            let up = live.frame(vec![key(which, false, false)]);
            assert_eq!(up, [SweepAction::Release]);
            assert_eq!(live.wait(), []);
            // Down and up before the next frame: a tap where the tone is.
            let tap = vec![key(which, true, false), key(which, false, false)];
            assert_eq!(live.frame(tap), [press, SweepAction::Release]);
            assert_eq!(live.wait(), []);
        }
    }

    #[test]
    fn the_pointer_held_is_one_press_however_long_and_one_release() {
        for (label, press) in [(SWEEP_GOT_LOUDER, LOUD), (SWEEP_GOT_QUIETER, QUIET)] {
            let mut live = Live::new();
            assert_eq!(live.hold(label), [press]);
            assert_eq!(live.wait(), []);
            let at = live.place(label) + vec2(9.0, 3.0);
            assert_eq!(live.frame(vec![Event::PointerMoved(at)]), []);
            assert_eq!(live.wait(), []);
            assert_eq!(live.frame(vec![button(at, false)]), [SweepAction::Release]);
            assert_eq!(live.wait(), []);
        }
    }

    #[test]
    fn the_pointer_off_the_button_or_the_window_releases_until_a_new_press() {
        for gone in [Event::PointerMoved(pos2(30.0, 500.0)), Event::PointerGone] {
            let mut live = Live::new();
            assert_eq!(live.hold(SWEEP_GOT_LOUDER), [LOUD]);
            let at = live.place(SWEEP_GOT_LOUDER);
            assert_eq!(live.frame(vec![gone]), [SweepAction::Release]);
            // Back over it, still down: that press is over.
            assert_eq!(live.frame(vec![Event::PointerMoved(at)]), []);
            assert_eq!(live.wait(), []);
            assert_eq!(live.frame(vec![button(at, false)]), []);
            assert_eq!(live.wait(), []);
            assert_eq!(live.hold(SWEEP_GOT_LOUDER), [LOUD]);
        }
    }

    #[test]
    fn the_window_losing_the_focus_releases_both_ways_of_holding() {
        for by_key in [true, false] {
            let mut live = Live::new();
            let pressed = if by_key {
                live.frame(vec![key(Key::ArrowDown, true, false)])
            } else {
                live.hold(SWEEP_GOT_QUIETER)
            };
            assert_eq!(pressed, [QUIET]);
            live.focused = false;
            let lost = live.frame(vec![Event::WindowFocused(false)]);
            assert_eq!(lost, [SweepAction::Release]);
            assert_eq!(live.wait(), []);
            live.focused = true;
            assert_eq!(live.frame(vec![Event::WindowFocused(true)]), []);
        }
    }

    #[test]
    fn the_sound_or_the_page_going_releases() {
        // The sound ends under the finger, and the next one wants a new press.
        let mut live = Live::new();
        live.frame(vec![key(Key::ArrowUp, true, false)]);
        live.view.playing = false;
        assert_eq!(live.wait(), [SweepAction::Release]);
        live.view.playing = true;
        assert_eq!(live.wait(), []);

        // The next stage.
        let mut live = Live::new();
        live.frame(vec![key(Key::ArrowUp, true, false)]);
        live.view.stage = SweepStage::Review;
        assert_eq!(live.wait(), [SweepAction::Release]);

        // Another page of the window.
        let mut live = Live::new();
        live.frame(vec![key(Key::ArrowUp, true, false)]);
        let start = super::super::tests::sample(OcPage::Start);
        let released = [act(SweepAction::Release)];
        assert_eq!(frame(&live.ctx, &start, Vec::new()).0, released);
        assert_eq!(frame(&live.ctx, &start, Vec::new()).0, []);
    }

    #[test]
    fn nothing_is_marked_before_the_tone_or_past_the_last_place() {
        for name in ["starting", "full"] {
            let mut live = Live::new();
            live.view = stage(name);
            live.frame(Vec::new());
            for which in [Key::ArrowUp, Key::ArrowDown] {
                assert_eq!(live.frame(vec![key(which, true, false)]), [], "{name}");
                assert_eq!(live.frame(vec![key(which, false, false)]), [], "{name}");
            }
            assert_eq!(live.hold(SWEEP_GOT_LOUDER), [], "{name}");
        }
        // The mark that fills the last place is let end.
        let mut live = Live::new();
        live.frame(vec![key(Key::ArrowUp, true, false)]);
        live.view.full = true;
        assert_eq!(live.wait(), []);
        let up = live.frame(vec![key(Key::ArrowUp, false, false)]);
        assert_eq!(up, [SweepAction::Release]);
    }

    /// The application may hold what the page never pressed, after a window was closed over it.
    #[test]
    fn a_press_the_page_does_not_know_is_released() {
        let mut live = Live::new();
        live.view.pressed = Some(SweepHeard::Louder);
        assert_eq!(live.wait(), [SweepAction::Release]);
    }

    /// Both keys: the first one counts until it is up, and the other does not take over.
    #[test]
    fn two_keys_at_once_are_the_first_ones_mark() {
        let mut live = Live::new();
        live.frame(vec![key(Key::ArrowDown, true, false)]);
        assert_eq!(live.frame(vec![key(Key::ArrowUp, true, false)]), []);
        let up = live.frame(vec![key(Key::ArrowDown, false, false)]);
        assert_eq!(up, [SweepAction::Release]);
        assert_eq!(live.wait(), []);
        assert_eq!(live.frame(vec![key(Key::ArrowUp, false, false)]), []);
    }

    #[test]
    fn everything_on_a_stage_is_reached_by_tab_and_pressed_by_space() {
        use SweepAction::{
            Again, Back, Compare, Drop, Higher, Listen, Loop, Louder, Lower, Narrower, NextMark,
            Noise, Pick, Release, Remove, Save, Start, Stronger, Weaker, Wider,
        };
        for (name, wanted) in [
            (
                "intro",
                vec![
                    Listen(Listener::Headphones),
                    Noise(false),
                    Remove,
                    Start,
                    Back,
                ],
            ),
            ("playing", vec![LOUD, QUIET, Release, Louder]),
            (
                "review",
                vec![
                    Pick(0),
                    Lower,
                    Higher,
                    Weaker,
                    Stronger,
                    Narrower,
                    Wider,
                    Loop(false),
                    Drop,
                    Louder,
                    NextMark,
                    Back,
                ],
            ),
            ("nothing marked", vec![Again, Back, NextMark]),
            ("nothing found", vec![Again, Remove, Back]),
            ("result", vec![Compare(true), Again, Back, Save]),
        ] {
            let reached = by_keyboard(&window(stage(name)));
            for action in wanted {
                assert!(reached.contains(&act(action)), "{name}: {action:?}");
            }
            assert_eq!(reached.contains(&OcAction::Stop), name == "playing");
        }
    }

    /// What is said of a place is what is done about it: of a refused one, only why.
    #[test]
    fn a_refused_place_is_not_said_to_be_turned_up() {
        let review = |picked: usize| {
            let page = SweepView {
                picked,
                ..stage("review")
            };
            let refused = page.marks[picked].refused.clone();
            let (_, texts) = frame(&test_context(), &window(page), Vec::new());
            let says = |words: &str| texts.iter().any(|(text, _)| text == words);
            let why = refused.is_some_and(|why| says(&why));
            (says(SWEEP_PEAK), says(SWEEP_DIP), why)
        };
        assert_eq!(review(0), (true, false, false));
        assert_eq!(review(5), (false, true, false));
        assert_eq!(review(7), (false, false, true));
    }

    /// With every place dropped or refused there is nothing to save, and what is saved can go.
    #[test]
    fn an_empty_result_offers_to_remove_what_is_saved_and_only_that() {
        let empty = stage("nothing found");
        let refused = SweepView {
            marks: vec![SweepMark {
                refused: Some(tr(SWEEP_DIPS)),
                ..SweepMark::default()
            }],
            ..empty.clone()
        };
        for page in [empty, refused] {
            let remove = [act(SweepAction::Remove)];
            assert_eq!(click(&window(page.clone()), REMOVE), remove);
            let unsaved = SweepView {
                saved: false,
                ..page
            };
            let (_, texts) = frame(&test_context(), &window(unsaved), Vec::new());
            assert!(texts.iter().all(|(text, _)| text != REMOVE));
        }
        let (_, texts) = frame(&test_context(), &window(stage("result")), Vec::new());
        assert!(
            texts.iter().all(|(text, _)| text != REMOVE),
            "Save is there"
        );
    }

    #[test]
    fn only_headphones_that_can_play_go_on() {
        let start = |page: SweepView| click(&window(page), "Start");
        let intro = stage("intro");
        assert_eq!(start(intro.clone()), [act(SweepAction::Start)]);
        for (listener, can_play) in [
            (None, true),
            (Some(Listener::SeparateSpeakers), true),
            (Some(Listener::Headphones), false),
        ] {
            let page = SweepView {
                listener,
                can_play,
                ..intro.clone()
            };
            assert_eq!(start(page), []);
        }
    }

    #[test]
    fn the_strength_moves_by_its_arrows_and_stays_in_its_range() {
        for (strength, which, wanted) in [
            (0.5, Key::ArrowRight, Some(0.55)),
            (0.5, Key::ArrowLeft, Some(0.45)),
            (1.0, Key::ArrowRight, None),
        ] {
            let view = window(SweepView {
                strength,
                ..stage("result")
            });
            // The arrows on every control of the page: only the slider's move it.
            let mut moved = Vec::new();
            for tabs in 1..8 {
                let ctx = test_context();
                frame(&ctx, &view, Vec::new());
                for _ in 0..tabs {
                    frame(&ctx, &view, vec![key(Key::Tab, true, false)]);
                    frame(&ctx, &view, vec![key(Key::Tab, false, false)]);
                }
                moved.extend(frame(&ctx, &view, vec![key(which, true, false)]).0);
            }
            let to = moved.iter().find_map(|action| match action {
                OcAction::Sweep(SweepAction::Strength(to)) => Some(*to),
                _ => None,
            });
            match (to, wanted) {
                (Some(to), Some(wanted)) => assert!((to - wanted).abs() < 1e-5, "{to}"),
                (to, wanted) => assert_eq!(to, wanted),
            }
        }
    }

    /// The comparison lasts while it is held, and ends when the pointer or the focus goes.
    #[test]
    fn hold_to_compare_ends_with_the_pointer_or_the_focus_gone() {
        for lost in [false, true] {
            let ctx = test_context();
            let mut page = stage("result");
            let at = place(&ctx, &window(page.clone()), HOLD_TO_COMPARE);
            let held = [act(SweepAction::Compare(true))];
            frame(&ctx, &window(page.clone()), vec![Event::PointerMoved(at)]);
            let (pressed, _) = frame(&ctx, &window(page.clone()), vec![button(at, true)]);
            assert_eq!(pressed, held);
            page.comparing = true;
            for _ in 0..120 {
                assert_eq!(frame(&ctx, &window(page.clone()), Vec::new()).0, []);
            }
            let events = if lost {
                Vec::new()
            } else {
                vec![Event::PointerMoved(pos2(300.0, 60.0))]
            };
            let (actions, _) = frame_focused(&ctx, &window(page), events, !lost);
            assert_eq!(actions, [act(SweepAction::Compare(false))]);
        }
    }

    #[test]
    fn the_words_have_room_to_grow() {
        check_longer(&WORDS);
    }

    #[test]
    fn neither_the_view_nor_a_mark_prints_what_was_heard() {
        let page = stage("result");
        let printed = format!("{page:?} {:?}", page.marks);
        for personal in ["8.5", "1100", "0.85", "0.6"] {
            assert!(!printed.contains(personal), "{printed}");
        }
    }
}
