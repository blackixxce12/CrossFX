//! What the two pages of the tuning by ear share ([`super::sweep`], [`super::tone`]): who listens,
//! the graph of what is found, a slider, and a comparison that lasts while its button is held.
//!
//! Both pages are for headphones: with speakers it is the room that is heard, and a measurement is
//! there for that. So the question has two answers here, not the three of the other pages.

use super::{
    HOLD_TO_COMPARE, LISTEN_HEADPHONES, LISTENING_WITH, Listener, OcAction, Page, curve, decibels,
    is_held, layout,
};
use crate::dialogs::{TextButton, small_font};
use crate::theme::FxColor;
use crossfx_core::i18n::tr;
use egui::{
    Align2, CornerRadius, EventFilter, Key, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo, pos2, vec2,
};

pub const HEADPHONES_ONLY: &str =
    "This page is for headphones only: with speakers, the room changes the sound too.";
pub const START_QUIETLY: &str = "Start at a low volume and raise it until it is comfortable.";

/// How far off its button a pointer may stray with the button still held: a hand moves a little.
const STRAY: f32 = 12.0;

/// "3.4 kHz": a frequency as short as it can be read.
pub(super) fn hz_text(hz: f32) -> String {
    if hz < 1000.0 {
        format!("{hz:.0} Hz")
    } else {
        format!("{:.1} kHz", hz / 1000.0)
    }
}

/// The question who listens. Anybody but headphones gets a line that ends the matter; `true` where
/// the page has more to say, that is until then.
pub(super) fn who(
    page: &mut Page<'_, '_>,
    listener: Option<Listener>,
    suggested: Option<Listener>,
    action: fn(Listener) -> OcAction,
) -> bool {
    page.small_line(&tr(LISTENING_WITH), FxColor::HighlightedText, 18.0);
    let row = page.row(layout::BUTTON_HEIGHT);
    let half = (row.width() - 2.0 * layout::GAP) / 2.0;
    let headphones = |who: Listener| who == Listener::Headphones;
    let colour = page.palette.color(FxColor::HighlightedText);
    for (label, answer, left) in [
        (tr(LISTEN_HEADPHONES), Listener::Headphones, row.left()),
        (
            tr("Speakers"),
            Listener::SeparateSpeakers,
            row.right() - half,
        ),
    ] {
        let rect = Rect::from_min_size(pos2(left, row.top()), vec2(half, row.height()));
        let same = |who: Option<Listener>| who.map(headphones) == Some(headphones(answer));
        let chosen = same(listener);
        let response = TextButton::new(&label).show(
            page.ui,
            rect,
            page.palette,
            page.id.with(("who", &label)),
        );
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, &label));
        if chosen {
            let dot = pos2(rect.left() + 14.0, rect.center().y);
            page.ui.painter().circle_filled(dot, 4.0, colour);
        }
        if chosen || (listener.is_none() && same(suggested)) {
            page.ui.painter().rect_stroke(
                rect.expand(2.0),
                CornerRadius::same(6),
                Stroke::new(if chosen { 2.0 } else { 1.0 }, colour),
                StrokeKind::Outside,
            );
        }
        if response.clicked() {
            page.response.push(action(answer));
        }
    }
    let go_on = listener.is_none_or(headphones);
    if !go_on {
        page.words(&tr(HEADPHONES_ONLY), 2.0);
    }
    go_on
}

/// Whether the button of `response` is held: by a key, or by the pointer on it or close by. A
/// window without the focus holds nothing, since it may never hear of the key or pointer coming up.
pub(super) fn holds(ui: &Ui, response: &Response) -> bool {
    if !is_held(ui, response) || !ui.input(|i| i.focused) {
        return false;
    }
    let by_pointer = ui.input(|i| i.pointer.any_down());
    let near = response.rect.expand(STRAY);
    !by_pointer || ui.input(|i| i.pointer.latest_pos().is_some_and(|at| near.contains(at)))
}

/// "Hold to compare", as [`super::hearing`]'s, that also ends when the pointer leaves it.
pub(super) fn compare(page: &mut Page<'_, '_>, comparing: bool, action: fn(bool) -> OcAction) {
    let row = page.row(layout::BUTTON_HEIGHT);
    let label = tr(HOLD_TO_COMPARE);
    let width = page.label_width(&label).min(row.width());
    let rect = Rect::from_min_size(row.min, vec2(width, row.height()));
    let response = TextButton::new(&label).show(page.ui, rect, page.palette, page.id.with("hold"));
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, comparing, &label));
    let held = holds(page.ui, &response);
    if held != comparing {
        page.response.push(action(held));
    }
}

/// Keep the arrows a page uses itself from moving the focus.
pub(super) fn keep_arrows(ui: &Ui, horizontal: bool) {
    ui.memory_mut(|memory| {
        if let Some(focused) = memory.focused() {
            let filter = EventFilter {
                horizontal_arrows: horizontal,
                vertical_arrows: !horizontal,
                ..EventFilter::default()
            };
            memory.set_focus_lock_filter(focused, filter);
        }
    });
}

/// What a slider goes over, and how.
pub(super) struct Scale {
    pub low: f32,
    pub high: f32,
    /// What the pointer settles on, and what an arrow moves it by.
    pub fine: f32,
    pub step: f32,
    /// The value that is marked, and that the pointer is drawn to.
    pub middle: Option<f32>,
    /// The left and right arrows are the slider's whatever has the focus.
    pub owns_arrows: bool,
}

/// A slider in `rect`: where it was moved to, if it was, and its response.
pub(super) fn slider(
    page: &mut Page<'_, '_>,
    rect: Rect,
    name: &str,
    value: f32,
    scale: &Scale,
) -> (Option<f32>, Response) {
    let &Scale {
        low,
        high,
        fine,
        step,
        middle,
        owns_arrows,
    } = scale;
    let value = if value.is_finite() { value } else { low }.clamp(low, high);
    let response = page
        .ui
        .interact(rect, page.id.with("slider"), Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::slider(true, f64::from(value), name));
    let track = Rect::from_center_size(
        rect.center(),
        vec2(rect.width() - layout::KNOB, layout::TRACK_HEIGHT),
    );
    let to_x = |value: f32| track.left() + (value - low) / (high - low) * track.width();
    let colour = page.palette.color(FxColor::HighlightedText);
    let painter = page.ui.painter();
    painter.rect_filled(track, CornerRadius::same(2), colour.gamma_multiply(0.3));
    if let Some(middle) = middle {
        let x = to_x(middle);
        painter.line_segment(
            [pos2(x, rect.top() + 2.0), pos2(x, rect.bottom() - 2.0)],
            Stroke::new(2.0, colour.gamma_multiply(0.6)),
        );
    }
    let knob = Rect::from_center_size(
        pos2(to_x(value), rect.center().y),
        Vec2::splat(layout::KNOB),
    );
    painter.rect_filled(knob, CornerRadius::same(7), colour);
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0, colour.gamma_multiply(0.5)),
            StrokeKind::Outside,
        );
    }
    let mut moved = None;
    if let Some(at) = response
        .interact_pointer_pos()
        .filter(|_| response.dragged() || response.clicked())
    {
        let raw = low + (at.x - track.left()) / track.width() * (high - low);
        let settled = (raw / fine).round() * fine;
        moved = Some(match middle {
            Some(middle) if (settled - middle).abs() < 0.02 * (high - low) => middle,
            _ => settled,
        });
    }
    if owns_arrows || response.has_focus() {
        keep_arrows(page.ui, true);
        // Every press of the frame counts: a key held down repeats faster than some frames come.
        let presses = page.ui.input(|i| {
            i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32
        });
        if presses != 0.0 {
            moved = Some(((value / step).round() + presses) * step);
        }
    }
    let moved = (moved.map(|to| to.clamp(low, high))).filter(|to| (to - value).abs() > 1e-4);
    (moved, response)
}

/// Whether the curve has nothing in it.
pub(super) fn is_flat(points: &[(f32, f32)]) -> bool {
    points.iter().all(|(_, db)| db.abs() < 0.05)
}

/// What the graph says to a screen reader: the curve octave by octave.
fn in_words(points: &[(f32, f32)]) -> String {
    let nearest = |hz: f32| {
        let away = |(at, _): &&(f32, f32)| (at.max(1.0) / hz).ln().abs();
        points.iter().min_by(|a, b| away(a).total_cmp(&away(b)))
    };
    let octaves = (0..10).map(|octave| 31.25 * 2.0_f32.powi(octave));
    let words: Vec<String> = octaves
        .filter_map(|hz| nearest(hz).map(|(_, db)| format!("{} {}", hz_text(hz), decibels(*db))))
        .collect();
    words.join(", ")
}

/// The curve of what is found, with its scales, and in words for a screen reader.
pub(super) fn graph(page: &mut Page<'_, '_>, points: &[(f32, f32)], name: &str) {
    let whole = page.row(128.0);
    let rect = Rect::from_min_max(pos2(whole.left() + 46.0, whole.top()), whole.max)
        .with_max_y(whole.bottom() - 18.0);
    let response = (page.ui).interact(whole, page.id.with("graph"), Sense::hover());
    let name = format!("{name}: {}", in_words(points));
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &name));
    curve(page, rect, points);
    let words = page.palette.color(FxColor::DefaultText);
    let small = egui::FontId::new(11.0, small_font().family);
    let painter = page.ui.painter();
    // Where `curve` draws them: ±12 dB, three decades from 20 Hz.
    for db in [-6.0, 0.0, 6.0] {
        let y = rect.center().y - db / 24.0 * (rect.height() - 8.0);
        painter.text(
            pos2(rect.left() - 6.0, y),
            Align2::RIGHT_CENTER,
            decibels(db),
            small.clone(),
            words,
        );
    }
    for (hz, label) in [(100.0_f32, "100 Hz"), (1e3, "1 kHz"), (1e4, "10 kHz")] {
        let x = rect.left() + (hz / 20.0).log10() / 3.0 * rect.width();
        let at = pos2(x, rect.bottom() + 3.0);
        painter.text(at, Align2::CENTER_TOP, label, small.clone(), words);
    }
}

#[cfg(test)]
pub(super) const WORDS: [(&str, usize); 2] = [(HEADPHONES_ONLY, 2), (START_QUIETLY, 2)];

/// What the tests of the two pages share: a page over several frames, with what is done to it.
#[cfg(test)]
pub(super) mod testing {
    use super::*;
    use crate::Palette;
    use crate::assets::AssetCache;
    use crate::dialogs::output_calibration::{OutputCalibrationDialog, OutputCalibrationView};
    use crossfx_core::ThemeMode;
    use egui::{Event, Modifiers, PointerButton, Pos2};

    /// One frame: what was asked for, and the texts painted with where they are.
    pub fn frame(
        ctx: &egui::Context,
        view: &OutputCalibrationView,
        events: Vec<Event>,
    ) -> (Vec<OcAction>, Vec<(String, Rect)>) {
        frame_focused(ctx, view, events, true)
    }

    pub fn frame_focused(
        ctx: &egui::Context,
        view: &OutputCalibrationView,
        events: Vec<Event>,
        focused: bool,
    ) -> (Vec<OcAction>, Vec<(String, Rect)>) {
        let outer = Rect::from_min_size(Pos2::ZERO, view.window_size());
        let mut assets = AssetCache::new();
        let input = egui::RawInput {
            screen_rect: Some(outer),
            events,
            focused,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            actions = OutputCalibrationDialog::new(view)
                .show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Light),
                    &mut assets,
                    "test",
                )
                .actions;
        });
        let texts = crate::views::testing::texts(&std::mem::take(&mut output.shapes));
        output.drop_without_applying_deltas();
        let texts = texts.into_iter().map(|(text, rect, _)| (text, rect));
        (actions, texts.collect())
    }

    pub fn key(key: Key, pressed: bool, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers: Modifiers::NONE,
        }
    }

    pub fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    /// Where the text `label` is.
    pub fn place(ctx: &egui::Context, view: &OutputCalibrationView, label: &str) -> Pos2 {
        let (_, texts) = frame(ctx, view, Vec::new());
        let found = texts.iter().rfind(|(text, _)| text == label);
        found.expect(label).1.center()
    }

    /// Everything Tab reaches and Space presses on the page.
    pub fn by_keyboard(view: &OutputCalibrationView) -> Vec<OcAction> {
        let ctx = crate::dialogs::tests::test_context();
        let mut reached = Vec::new();
        frame(&ctx, view, Vec::new());
        for _ in 0..24 {
            frame(&ctx, view, vec![key(Key::Tab, true, false)]);
            for pressed in [true, false] {
                reached.extend(frame(&ctx, view, vec![key(Key::Space, pressed, false)]).0);
            }
        }
        reached
    }

    /// Words a third longer than the English fit the lines they are given: translations are longer.
    pub fn check_longer(words: &[(&str, usize)]) {
        let ctx = crate::dialogs::tests::test_context();
        let across = layout::CONTENT_SIZE.x - 2.0 * layout::MARGIN;
        crate::dialogs::tests::frame(&ctx, |ui| {
            for (text, lines) in words {
                let words: Vec<&str> = text.split(' ').collect();
                let longer = format!("{text} {}", words[..words.len().div_ceil(3)].join(" "));
                let colour = egui::Color32::PLACEHOLDER;
                let galley = ui.painter().layout(longer, small_font(), colour, across);
                assert!(galley.rows.len() <= *lines, "{text}: {}", galley.rows.len());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_reads_octave_by_octave_and_a_flat_one_is_nothing() {
        let words = in_words(&[(20.0, 1.0), (1000.0, -4.5), (20_000.0, 0.0)]);
        assert!(words.contains("1.0 kHz \u{2212}4.5 dB"), "{words}");
        assert!(words.starts_with("31 Hz +1 dB"), "{words}");
        assert_eq!(in_words(&[]), "");
        assert!(is_flat(&[]) && is_flat(&[(100.0, 0.01)]));
        assert!(!is_flat(&[(100.0, 0.0), (200.0, -1.0)]));
    }

    #[test]
    fn the_words_have_room_to_grow() {
        testing::check_longer(&WORDS);
    }
}
