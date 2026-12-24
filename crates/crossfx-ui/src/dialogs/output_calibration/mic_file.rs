//! The page of the measured microphone's file (design R-2), and of what the file makes possible: the
//! measurement of the whole range.
//!
//! It has two faces. The first is the file: which one it is, what it covers, and what is taken off
//! the recordings because of it, drawn before anything is measured. The second is the measurement
//! itself, five places as for the room's bass, and what came of it. The words with numbers in them come
//! made up by the application (`crossfx-app`'s `output_calibration::mic_file`); this file has the
//! texts and their places.

use super::{
    BACK, BASS_HEADING, CHOOSE_FILE, DROP_OR_PASTE, FULL_RANGE, LOUDER, MEASURE, MICROPHONE,
    OPEN_MIC_FILE, OcAction, PAUSE_OTHER, PLACE_N, Page, PlaceRow, REPEAT, STOP, curve,
    draw_truncated, layout, position_label, small_font,
};
use crate::theme::FxColor;
use crossfx_core::i18n::{tr, tr_args};
use egui::{Align2, CornerRadius, Rect, Stroke, StrokeKind, pos2};

pub const MIC_ABOUT: &str = "A measurement microphone comes with a file of its own. With it \
                             CrossFX can correct the whole range, not only the bass.";
pub const MIC_SERIAL: &str = "This file is for: %s";
pub const MIC_COVERS: &str = "The file covers %s–%s Hz. CrossFX corrects nothing outside it.";
pub const MIC_ADDS: &str = "CrossFX subtracts what the microphone adds: %s dB at 10 kHz.";
pub const MIC_ANGLE: &str = "If the file is for 90 degrees, point the microphone at the ceiling; \
                             for 0 degrees, between the speakers.";
pub const MIC_INVERTED: &str = "The file holds corrections to add";
pub const MIC_OFFER: &str = "There is a saved file for a microphone of this name: %s";
pub const MIC_USE_SAVED: &str = "Use this file";
pub const MIC_REMOVE: &str = "Remove the microphone file";
pub const MIC_COMMAS: &str =
    "CrossFX cannot tell whether the commas in this file are decimal points.";
pub const MIC_NOT_A_FILE: &str = "This does not look like a microphone's calibration file.";
pub const MIC_TOO_NARROW: &str = "The file does not cover enough of the range.";
pub const FULL_MEASURE: &str = "Full range";
pub const FULL_NEEDS_FILE: &str =
    "Full-range correction needs the microphone's own calibration file.";
pub const FULL_LOW_RATE: &str = "This output's sample rate is too low for the full range.";
pub const FULL_INTRO: &str = "At each of five places CrossFX plays the bass, then each front \
                              speaker over the whole range. Start where you listen and move the \
                              microphone a little each time.";
pub const FULL_CURVES: &str =
    "Thin line: as measured. Thick line: with the correction, calculated.";
pub const FULL_NOTHING: &str = "Above the bass there is nothing to correct.";
pub const FULL_DIFFER: &str =
    "The measured places differ too much in part of the range, so that part is left alone.";

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MicFileView {
    /// The microphone picked on the measurement page.
    pub mic: String,
    /// There is a microphone for a file to be chosen for.
    pub has_mic: bool,
    pub file: Option<MicFileInfo>,
    /// Without one: the name of a file kept for a microphone of the same name.
    pub offer: Option<String>,
    /// The measurement can start: the file, the device, the microphone and the mode allow it.
    pub can_measure: bool,
    /// The second face, once "Full range" was pressed.
    pub full: Option<FullRangeView>,
}

/// The microphone's file, as it was read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MicFileInfo {
    pub name: String,
    /// Empty when the file names none.
    pub serial: String,
    pub low_hz: f32,
    pub high_hz: f32,
    /// What is subtracted at 10 kHz, dB; `None` when the file does not go that far.
    pub at_10_khz_db: Option<f32>,
    pub inverted: bool,
    /// What is subtracted, `(Hz, dB)`.
    pub curve: Vec<(f32, f32)>,
}

/// The measurement of the whole range.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FullRangeView {
    pub places: Vec<PlaceRow>,
    /// A measurement is asked for or plays.
    pub playing: bool,
    pub can_louder: bool,
    /// What came of it, once all the places are measured.
    pub result: Option<FullRangeResult>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FullRangeResult {
    /// What is done about the bass, and what there is to say of the range above it.
    pub notes: Vec<String>,
    /// The left and the right front speaker against the target, `(Hz, dB)`: as measured, and with
    /// the correction.
    pub curves: [[Vec<(f32, f32)>; 2]; 2],
    /// There is something to keep.
    pub can_save: bool,
}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MicFileAction {
    /// The way here from the measurement page.
    Open,
    /// Back to the file, or to the measurement page.
    Back,
    /// The start page's switch for the full-range response saved.
    ResponseOn(bool),
    /// Use the file kept for a microphone of this name.
    UseSaved,
    /// The file's tick: it holds corrections.
    Inverted(bool),
    Remove,
    /// On to the measurement of the whole range.
    Full,
    /// Measure this place (0..5), or measure it again.
    Place(usize),
    /// Measure the last place again, a step louder.
    Louder,
    Save,
}

/// Decibels with one place and a true minus sign.
fn tenths(db: f32) -> String {
    let db = (db * 10.0).round() / 10.0 + 0.0;
    format!("{db:.1}").replace('-', "−")
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, view: &MicFileView) {
    match &view.full {
        Some(full) => draw_full(page, view, full),
        None => draw_file(page, view),
    }
}

fn act(action: MicFileAction) -> OcAction {
    OcAction::MicFile(action)
}

fn draw_file(page: &mut Page<'_, '_>, view: &MicFileView) {
    page.heading(tr(OPEN_MIC_FILE).trim_end_matches('…'));
    let mic = match &view.file {
        Some(file) if !file.name.is_empty() => format!("{}: {}", view.mic, file.name),
        _ => format!("{}: {}", tr(MICROPHONE), view.mic),
    };
    page.small_line(&mic, FxColor::HighlightedText, 18.0);
    let (choose, remove) = (tr(CHOOSE_FILE), tr(MIC_REMOVE));
    let choose = (choose.as_str(), OcAction::ChooseFile, view.has_mic);
    if let Some(file) = &view.file {
        if !file.serial.is_empty() {
            let serial = tr_args(MIC_SERIAL, &[&file.serial]);
            page.small_line(&serial, FxColor::DefaultText, 18.0);
        }
        let hz = [file.low_hz, file.high_hz].map(|hz| format!("{hz:.0}"));
        page.words(&tr_args(MIC_COVERS, &[&hz[0], &hz[1]]), 2.0);
        if let Some(db) = file.at_10_khz_db {
            page.words(&tr_args(MIC_ADDS, &[&tenths(db)]), 2.0);
        }
        page.tick(&tr(MIC_INVERTED), file.inverted, |on| {
            OcAction::MicFile(MicFileAction::Inverted(on))
        });
        let rect = page.row(76.0);
        curve(page, rect, &file.curve);
        page.words(&tr(MIC_ANGLE), 2.0);
        page.button_row(&[choose, (remove.as_str(), act(MicFileAction::Remove), true)]);
    } else {
        page.words(&tr(MIC_ABOUT), 3.0);
        page.button_row(&[choose]);
        page.words(&tr(DROP_OR_PASTE), 2.0);
        if let Some(name) = &view.offer {
            page.words(&tr_args(MIC_OFFER, &[name]), 3.0);
            let take = tr(MIC_USE_SAVED);
            page.button_row(&[(take.as_str(), act(MicFileAction::UseSaved), view.has_mic)]);
        }
    }
    let (back, full) = (tr(BACK), tr(FULL_MEASURE));
    page.footer(
        &[(back.as_str(), act(MicFileAction::Back), true)],
        &[(full.as_str(), act(MicFileAction::Full), view.can_measure)],
    );
}

fn draw_full(page: &mut Page<'_, '_>, view: &MicFileView, full: &FullRangeView) {
    page.heading(&tr(FULL_RANGE));
    let ready = view.can_measure && !full.playing;
    match &full.result {
        None => {
            page.words(&tr(FULL_INTRO), 3.0);
            page.words(&tr(PAUSE_OTHER), 1.0);
            let (measure, repeat) = (tr(MEASURE), tr(REPEAT));
            for (index, place) in full.places.iter().enumerate() {
                let row = page.row(26.0);
                let label = if place.done { &repeat } else { &measure };
                let left = row.right() - page.label_width(label);
                let button = Rect::from_min_max(pos2(left, row.top()), row.max);
                let words = Rect::from_min_max(row.min, pos2(left - layout::GAP, row.bottom()));
                draw_truncated(
                    page.ui.painter(),
                    &place.label,
                    small_font(),
                    page.palette.color(if place.active {
                        FxColor::HighlightedText
                    } else {
                        FxColor::DefaultText
                    }),
                    words,
                    Align2::LEFT_CENTER,
                );
                page.button(button, label, act(MicFileAction::Place(index)), ready);
            }
        }
        // Any one place can be measured again, by its number.
        Some(_) => {
            let row = page.row(26.0);
            let repeat = tr(REPEAT);
            let width = 36.0 + layout::GAP;
            let left = row.right() - width * full.places.len() as f32;
            draw_truncated(
                page.ui.painter(),
                &repeat,
                small_font(),
                page.palette.color(FxColor::DefaultText),
                Rect::from_min_max(row.min, pos2(left - layout::GAP, row.bottom())),
                Align2::LEFT_CENTER,
            );
            for (index, place) in full.places.iter().enumerate() {
                let x = left + layout::GAP + index as f32 * width;
                let rect = Rect::from_min_max(pos2(x, row.top()), pos2(x + 36.0, row.bottom()));
                let name = format!("{repeat} {}", place.label);
                let number = (index + 1).to_string();
                let action = act(MicFileAction::Place(index));
                page.button_named(rect, &number, &name, action, ready);
            }
        }
    }
    let louder_offered = full.can_louder && !full.playing;
    if full.playing || louder_offered {
        let (stop, louder) = (tr(STOP), tr(LOUDER));
        page.button_row(&[
            (stop.as_str(), OcAction::Stop, full.playing),
            (louder.as_str(), act(MicFileAction::Louder), louder_offered),
        ]);
    }
    if let Some(result) = &full.result {
        for note in &result.notes {
            page.words(note, 2.0);
        }
        page.words(&tr(FULL_CURVES), 2.0);
        sides(page, &result.curves);
    }
    let (back, save) = (tr(BACK), tr("Save"));
    let leave = (back.as_str(), act(MicFileAction::Back), true);
    match &full.result {
        Some(result) => page.footer(
            &[leave],
            &[(
                save.as_str(),
                act(MicFileAction::Save),
                result.can_save && !full.playing,
            )],
        ),
        None => page.footer(&[leave], &[]),
    }
}

/// Both speakers' curves, side by side, in what is left of the page over its message.
fn sides(page: &mut Page<'_, '_>, curves: &[[Vec<(f32, f32)>; 2]; 2]) {
    let bottom = page.buttons_top() - layout::MESSAGE_HEIGHT - layout::GAP;
    let whole = page.row(bottom - page.y);
    page.y = bottom;
    let half = (whole.width() - layout::GAP) / 2.0;
    for (side, (lines, key)) in curves.iter().zip(["FL", "FR"]).enumerate() {
        let x = whole.left() + side as f32 * (half + layout::GAP);
        let label = Rect::from_min_max(pos2(x, whole.top()), pos2(x + half, whole.top() + 18.0));
        draw_truncated(
            page.ui.painter(),
            &position_label(key).unwrap_or_else(|| key.to_owned()),
            small_font(),
            page.palette.color(FxColor::DefaultText),
            label,
            Align2::LEFT_CENTER,
        );
        let chart = Rect::from_min_max(pos2(x, label.bottom()), pos2(x + half, whole.bottom()));
        chart_of(page, chart, lines);
    }
}

/// As measured, thin, and with the correction, thick: 300 Hz to 10 kHz, ±12 dB around the target.
fn chart_of(page: &Page<'_, '_>, rect: Rect, lines: &[Vec<(f32, f32)>; 2]) {
    const HZ: (f32, f32) = (300.0, 10_000.0);
    const RANGE_DB: f32 = 12.0;
    let (plain, bright) = (
        page.palette.color(FxColor::DefaultText),
        page.palette.color(FxColor::HighlightedText),
    );
    let painter = page.ui.painter();
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, plain.gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    let to_x = |hz: f32| {
        let share = (hz / HZ.0).ln() / (HZ.1 / HZ.0).ln();
        rect.left() + share.clamp(0.0, 1.0) * rect.width()
    };
    let to_y = |db: f32| {
        let share = 0.5 - db.clamp(-RANGE_DB, RANGE_DB) / (2.0 * RANGE_DB);
        rect.top() + 4.0 + share * (rect.height() - 8.0)
    };
    let faint = Stroke::new(1.0, plain.gamma_multiply(0.15));
    let x = to_x(1_000.0);
    painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], faint);
    let target = Stroke::new(1.0, plain.gamma_multiply(0.4));
    painter.line_segment(
        [pos2(rect.left(), to_y(0.0)), pos2(rect.right(), to_y(0.0))],
        target,
    );
    let strokes = [
        Stroke::new(1.0, plain.gamma_multiply(0.7)),
        Stroke::new(2.0, bright),
    ];
    for (line, stroke) in lines.iter().zip(strokes) {
        let points: Vec<_> = (line.iter())
            .filter(|(hz, db)| *hz > 0.0 && hz.is_finite() && db.is_finite())
            .map(|&(hz, db)| pos2(to_x(hz), to_y(db)))
            .collect();
        if points.len() > 1 {
            painter.line(points, stroke);
        }
    }
}

/// The fullest pages there can be, for the tests of what fits.
#[doc(hidden)]
#[must_use]
pub fn fullest(mic: &str) -> [MicFileView; 5] {
    let none = MicFileView {
        mic: mic.to_owned(),
        has_mic: true,
        offer: Some("7000001_90deg.txt".to_owned()),
        ..MicFileView::default()
    };
    let wave = |hz: f32| (hz.ln() * 4.0).sin() * 8.0;
    let line = |share: f32| -> Vec<(f32, f32)> {
        (0..58)
            .map(|step| 350.0 * 2.0_f32.powf(step as f32 / 12.0))
            .map(|hz| (hz, share * wave(hz)))
            .collect()
    };
    let file = MicFileView {
        file: Some(MicFileInfo {
            name: "7000001_90deg.txt".to_owned(),
            serial: "7000001".to_owned(),
            low_hz: 10.054,
            high_hz: 20_016.8,
            at_10_khz_db: Some(-12.34),
            inverted: true,
            curve: line(0.5),
        }),
        offer: None,
        can_measure: true,
        ..none.clone()
    };
    let places = |done: usize, active: Option<usize>| -> Vec<PlaceRow> {
        (0..5)
            .map(|index| PlaceRow {
                label: tr_args(PLACE_N, &[&(index + 1).to_string()]),
                done: index < done,
                active: active == Some(index),
            })
            .collect()
    };
    let full = |full: FullRangeView| MicFileView {
        full: Some(full),
        ..file.clone()
    };
    let measuring = full(FullRangeView {
        places: places(2, Some(2)),
        playing: true,
        ..FullRangeView::default()
    });
    let quiet = full(FullRangeView {
        places: places(2, None),
        can_louder: true,
        ..FullRangeView::default()
    });
    let cuts = "120.5 Hz −12.5 dB, ".repeat(5) + "120.5 Hz −12.5 dB";
    let done = full(FullRangeView {
        places: places(5, None),
        playing: false,
        can_louder: true,
        result: Some(FullRangeResult {
            notes: vec![format!("{}: {cuts}", tr(BASS_HEADING)), tr(FULL_DIFFER)],
            curves: [[line(1.0), line(0.4)], [line(-1.0), line(-0.4)]],
            can_save: true,
        }),
    });
    [none, file, measuring, quiet, done]
}

#[cfg(test)]
mod tests {
    use super::super::testing::{click, lines_that_do_not_fit};
    use super::super::tests::sample;
    use super::super::{OcPage, layout};
    use super::*;

    #[test]
    fn the_words_fit_their_lines_in_every_language() {
        let across = layout::CONTENT_SIZE.x - 2.0 * layout::MARGIN;
        let two = [
            (MIC_COVERS, "20017"),
            (MIC_ADDS, "−12.3"),
            (MIC_ANGLE, ""),
            (FULL_CURVES, ""),
            (FULL_NOTHING, ""),
            (FULL_DIFFER, ""),
            // The messages over the buttons.
            (FULL_NEEDS_FILE, ""),
            (FULL_LOW_RATE, ""),
            (MIC_COMMAS, ""),
            (MIC_NOT_A_FILE, ""),
            (MIC_TOO_NARROW, ""),
        ];
        let mut problems = lines_that_do_not_fit(&two, 2, across);
        let three = [
            (MIC_ABOUT, ""),
            (MIC_OFFER, "7000001_90deg.txt"),
            (FULL_INTRO, ""),
        ];
        problems.extend(lines_that_do_not_fit(&three, 3, across));
        let one = [(MIC_SERIAL, "7000001")];
        problems.extend(lines_that_do_not_fit(&one, 1, across));
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_page_s_controls_ask_for_what_they_say() {
        let [none, file, measuring, quiet, done] = fullest("Microphone (USB)");
        let press = |view: &MicFileView, name: &str| {
            let mut whole = sample(OcPage::MicFile);
            whole.mic_file_page = Some(view.clone());
            click(&whole, name)
        };
        let act = |action| vec![OcAction::MicFile(action)];
        assert_eq!(press(&none, CHOOSE_FILE), [OcAction::ChooseFile]);
        assert_eq!(press(&none, MIC_USE_SAVED), act(MicFileAction::UseSaved));
        assert_eq!(press(&none, FULL_MEASURE), [], "not without a file");
        assert_eq!(press(&none, BACK), act(MicFileAction::Back));
        assert_eq!(press(&file, CHOOSE_FILE), [OcAction::ChooseFile]);
        assert_eq!(press(&file, MIC_REMOVE), act(MicFileAction::Remove));
        assert_eq!(
            press(&file, MIC_INVERTED),
            act(MicFileAction::Inverted(false))
        );
        assert_eq!(press(&file, FULL_MEASURE), act(MicFileAction::Full));
        assert_eq!(press(&measuring, STOP), [OcAction::Stop]);
        assert_eq!(press(&measuring, MEASURE), [], "one at a time");
        assert_eq!(press(&quiet, MEASURE), act(MicFileAction::Place(4)));
        assert_eq!(press(&quiet, REPEAT), act(MicFileAction::Place(1)));
        assert_eq!(press(&quiet, LOUDER), act(MicFileAction::Louder));
        assert_eq!(press(&done, "3"), act(MicFileAction::Place(2)));
        assert_eq!(press(&done, LOUDER), act(MicFileAction::Louder));
        assert_eq!(press(&done, "Save"), act(MicFileAction::Save));
        let mut nothing = done;
        if let Some(result) = nothing.full.as_mut().and_then(|full| full.result.as_mut()) {
            result.can_save = false;
        }
        assert_eq!(press(&nothing, "Save"), []);
        let mut deaf = none;
        deaf.has_mic = false;
        assert_eq!(press(&deaf, CHOOSE_FILE), []);
    }

    #[test]
    fn the_whole_page_of_the_result_is_over_its_message_with_every_row() {
        let [.., done] = fullest("Microphone (USB)");
        let mut whole = sample(OcPage::MicFile);
        whole.mic_file_page = Some(done);
        whole.message = Some(tr(FULL_NOTHING));
        // `show` asserts it; the curves keep a height one can read.
        assert_eq!(click(&whole, "5").len(), 1);
    }

    #[test]
    fn decibels_have_one_place_and_a_true_minus() {
        assert_eq!(tenths(-1.26), "−1.3");
        assert_eq!(tenths(-0.04), "0.0");
        assert_eq!(tenths(2.0), "2.0");
    }
}
