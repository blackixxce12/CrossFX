//! The page of the subwoofer's alignment (design R-4).
//!
//! Before the measurement it says where the microphone goes, what is played and what the alignment
//! is good for; after it, what was found, what "Save" would do about it, and what only the user can
//! do. The words come made up by the application (`crossfx-app`'s `output_calibration::subwoofer`),
//! which knows the numbers; this file has the texts and their places.

use super::{
    BACK, LOUDER, MEASURE, MEASURE_AGAIN, MICROPHONE, OcAction, PAUSE_OTHER, Page, STOP, layout,
};
use crate::theme::FxColor;
use crossfx_core::i18n::{tr, tr_args};

pub const SUBWOOFER_ALIGNMENT: &str = "Subwoofer alignment";
pub const SUB_INTRO: &str = "Place the microphone where you listen. CrossFX plays the front \
                             speakers, then the subwoofer, and does it twice.";
pub const SUB_ABOUT: &str = "This helps sound that has its own subwoofer channel, such as films. \
                             CrossFX does not move the bass of stereo sound to the subwoofer.";
pub const SUB_AFTER_SPEAKERS: &str =
    "If you measure the speakers again later, align the subwoofer again too.";
pub const SUB_RUN: &str = "Measuring… %s of 2";
pub const SUB_LATER: &str = "The subwoofer arrives %s ms later than the front speakers.";
pub const SUB_EARLIER: &str = "The subwoofer arrives %s ms earlier than the front speakers.";
pub const SUB_TURN: &str = "Turn the subwoofer's polarity";
pub const SUB_TOGETHER: &str = "Together they should be about %s dB stronger around the \
                                crossover. This is calculated, not measured.";
pub const SUB_UP: &str = "Turn the subwoofer up by about %s dB with its own knob.";
pub const SUB_DOWN: &str = "Turn the subwoofer down by %s dB";
pub const SUB_FILMS: &str =
    "Films expect a loud subwoofer: turn it down only if it is too loud for you.";
pub const SUB_CROSSOVER: &str = "Try the crossover knob near %s Hz. CrossFX cannot turn it.";
pub const SUB_LOW_FRONTS: &str = "The front speakers play very low bass too. If a receiver sends \
                                  it to the subwoofer, this result may be wrong.";
pub const SUB_OTHERS: &str =
    "The other speakers are delayed by %s ms. Video may look slightly early.";
pub const SUB_OFF_DELAYS: &str = "The switched-off delays are replaced.";
pub const SUB_TOO_FAR: &str = "The difference is over 20 ms. Look for a delay setting in the \
                               subwoofer or receiver.";
pub const SUB_NOTHING: &str = "Nothing to align: they already work together.";
pub const SUB_NO_CHANNEL: &str = "This device has no separate subwoofer channel, so CrossFX \
                                  cannot align it. Use the knobs on the subwoofer.";
pub const SUB_BLUETOOTH: &str =
    "Bluetooth changes the delay all the time, so alignment is not possible.";
pub const SUB_WEAK_BASS: &str = "The microphone does not hear enough bass to align the subwoofer.";
pub const SUB_OPPOSITE_FRONTS: &str = "One front speaker is connected the wrong way round. \
                                       Swap plus and minus on it first.";
pub const SUB_NO_SHARED: &str = "The subwoofer and the front speakers play no common bass, so \
                                 there is nothing to align.";

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SubwooferView {
    /// The microphone picked on the measurement page.
    pub mic: String,
    /// A measurement is asked for or plays.
    pub playing: bool,
    /// The measurement can start: the device, the microphone and the mode allow it.
    pub can_measure: bool,
    pub can_louder: bool,
    /// What was found, once both runs agree.
    pub result: Option<SubwooferResult>,
}

/// What was found, in words.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SubwooferResult {
    /// Who arrives later and by how much; what the polarity's tick does is said after it.
    pub found: Vec<String>,
    /// "Turn the subwoofer's polarity": shown where it helps, `Some(ticked)`.
    pub turn: Option<bool>,
    /// What "Save" would bring, and what it costs.
    pub effect: Vec<String>,
    /// "Save" puts new delays in the place of saved ones that are switched off.
    pub replaces_off_delays: bool,
    /// "Turn the subwoofer down by n dB": shown where the subwoofer is the louder, n and ticked.
    pub lower: Option<(f32, bool)>,
    /// What only the user can do.
    pub advice: Vec<String>,
    /// There is something to keep.
    pub can_save: bool,
}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SubwooferAction {
    /// The way here from the measurement page.
    Open,
    Back,
    /// Measure, or measure again: two runs.
    Measure,
    /// Measure again, a step louder.
    Louder,
    /// The polarity's tick, and the level's.
    Turn(bool),
    Lower(bool),
    Save,
}

/// Decibels to turn by, as a person reads them.
fn half_db(db: f32) -> String {
    let db = (db * 2.0).round() / 2.0;
    format!("{db:.*}", usize::from(db.fract() != 0.0))
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, view: &SubwooferView) {
    let act = OcAction::Subwoofer;
    page.heading(&tr(SUBWOOFER_ALIGNMENT));
    if let Some(result) = &view.result {
        for line in &result.found {
            page.words(line, 2.0);
        }
        if let Some(turn) = result.turn {
            page.tick(&tr(SUB_TURN), turn, |on| {
                OcAction::Subwoofer(SubwooferAction::Turn(on))
            });
        }
        for line in &result.effect {
            page.words(line, 2.0);
        }
        if result.replaces_off_delays {
            page.words(&tr(SUB_OFF_DELAYS), 1.0);
        }
        if let Some((db, on)) = result.lower {
            page.tick(&tr_args(SUB_DOWN, &[&half_db(db)]), on, |on| {
                OcAction::Subwoofer(SubwooferAction::Lower(on))
            });
            page.words(&tr(SUB_FILMS), 2.0);
        }
        for line in &result.advice {
            page.words(line, 2.0);
        }
    } else {
        page.words(&tr(SUB_INTRO), 2.0);
        let mic = format!("{}: {}", tr(MICROPHONE), view.mic);
        page.small_line(&mic, FxColor::HighlightedText, 18.0);
        page.words(&tr(PAUSE_OTHER), 1.0);
        page.y += layout::GAP;
        page.words(&tr(SUB_ABOUT), 3.0);
        page.words(&tr(SUB_AFTER_SPEAKERS), 2.0);
    }
    let louder_offered = view.can_louder && !view.playing;
    if view.playing || louder_offered {
        let (stop, louder) = (tr(STOP), tr(LOUDER));
        page.button_row(&[
            (stop.as_str(), OcAction::Stop, view.playing),
            (
                louder.as_str(),
                act(SubwooferAction::Louder),
                louder_offered,
            ),
        ]);
    }
    let measure = if view.result.is_some() {
        tr(MEASURE_AGAIN)
    } else {
        tr(MEASURE)
    };
    let (back, save) = (tr(BACK), tr("Save"));
    let ready = view.can_measure && !view.playing;
    let leave = (back.as_str(), act(SubwooferAction::Back), true);
    let start = (measure.as_str(), act(SubwooferAction::Measure), ready);
    match &view.result {
        Some(result) => page.footer(
            &[leave, start],
            &[(
                save.as_str(),
                act(SubwooferAction::Save),
                result.can_save && !view.playing,
            )],
        ),
        None => page.footer(&[leave], &[start]),
    }
}

/// The fullest pages there can be, for the tests of what fits.
#[doc(hidden)]
#[must_use]
pub fn fullest(mic: &str) -> [SubwooferView; 3] {
    let setup = SubwooferView {
        mic: mic.to_owned(),
        playing: false,
        can_measure: true,
        can_louder: true,
        result: None,
    };
    let result = SubwooferResult {
        found: vec![tr_args(SUB_EARLIER, &["12.35"])],
        turn: Some(true),
        effect: vec![
            tr_args(SUB_TOGETHER, &["6.5"]),
            tr_args(SUB_OTHERS, &["12.35"]),
        ],
        replaces_off_delays: true,
        lower: Some((7.5, false)),
        advice: vec![tr(SUB_LOW_FRONTS)],
        can_save: true,
    };
    let done = SubwooferView {
        result: Some(result),
        ..setup.clone()
    };
    let playing = SubwooferView {
        playing: true,
        can_measure: false,
        can_louder: false,
        ..setup.clone()
    };
    [setup, playing, done]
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
            (SUB_INTRO, ""),
            (SUB_AFTER_SPEAKERS, ""),
            (SUB_LATER, "12.35"),
            (SUB_EARLIER, "12.35"),
            (SUB_TOGETHER, "12.5"),
            (SUB_UP, "12.5"),
            (SUB_FILMS, ""),
            (SUB_CROSSOVER, "120"),
            (SUB_LOW_FRONTS, ""),
            (SUB_OTHERS, "12.35"),
            // The messages over the buttons.
            (SUB_RUN, "2"),
            (SUB_TOO_FAR, ""),
            (SUB_NOTHING, ""),
            (SUB_NO_CHANNEL, ""),
            (SUB_BLUETOOTH, ""),
            (SUB_WEAK_BASS, ""),
            (SUB_OPPOSITE_FRONTS, ""),
            (SUB_NO_SHARED, ""),
        ];
        let mut problems = lines_that_do_not_fit(&two, 2, across);
        problems.extend(lines_that_do_not_fit(&[(SUB_ABOUT, "")], 3, across));
        problems.extend(lines_that_do_not_fit(&[(SUB_OFF_DELAYS, "")], 1, across));
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_page_s_controls_ask_for_what_they_say() {
        let [setup, playing, done] = fullest("Microphone (USB)");
        let press = |view: &SubwooferView, name: &str| {
            let mut whole = sample(OcPage::Subwoofer);
            whole.subwoofer_page = Some(view.clone());
            click(&whole, name)
        };
        let sub = |action| vec![OcAction::Subwoofer(action)];
        assert_eq!(press(&setup, MEASURE), sub(SubwooferAction::Measure));
        assert_eq!(press(&setup, LOUDER), sub(SubwooferAction::Louder));
        assert_eq!(press(&setup, BACK), sub(SubwooferAction::Back));
        assert_eq!(press(&playing, STOP), [OcAction::Stop]);
        assert_eq!(press(&playing, MEASURE), [], "one at a time");
        assert_eq!(press(&done, SUB_TURN), sub(SubwooferAction::Turn(false)));
        assert_eq!(
            press(&done, "Turn the subwoofer down by 7.5 dB"),
            sub(SubwooferAction::Lower(true))
        );
        assert_eq!(press(&done, MEASURE_AGAIN), sub(SubwooferAction::Measure));
        assert_eq!(press(&done, "Save"), sub(SubwooferAction::Save));
        let mut nothing = done;
        if let Some(result) = nothing.result.as_mut() {
            result.can_save = false;
        }
        assert_eq!(press(&nothing, "Save"), []);
    }

    #[test]
    fn decibels_to_turn_by_read_in_halves() {
        assert_eq!(half_db(7.5), "7.5");
        assert_eq!(half_db(3.0), "3");
        assert_eq!(half_db(3.2), "3");
    }
}
