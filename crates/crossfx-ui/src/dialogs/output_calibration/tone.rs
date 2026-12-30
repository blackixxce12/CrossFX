//! The page of the tonal balance: questions about the user's own music, each a slider between two
//! sounds, and what came of the answers as a curve to compare and to save.
//!
//! The slider's ends are A and B and nothing more: were one called "more bass", the answer would
//! be about the word. The heading names the region in question, so that one knows where to listen,
//! and the middle is marked as what plays now.
//!
//! What is found is one person's taste. It is drawn, and read out to a screen reader;
//! [`ToneView`] prints itself without it, since what is printed can end in a log.

use super::by_ear::{self, START_QUIETLY, Scale};
use super::{
    BACK, Listener, NO_DIFFERENCE, NOTHING_CHANGED, OcAction, Page, TONAL_BALANCE, layout,
};
use crate::dialogs::browser_extras::REMOVE;
use crate::dialogs::{normal_font, small_font};
use crate::theme::FxColor;
use crossfx_core::i18n::{tr, tr_args};
use egui::{Align2, CornerRadius, Key, Rect, Role, Sense, WidgetInfo, pos2, vec2};

pub const TONE_ABOUT: &str = "Answer 4 to 12 short questions while your own music plays. The \
                              result is not the one correct sound: it is the sound you like.";
/// "Flat" is the name of a factory preset, the same in every language.
pub const TONE_PRESET: &str =
    "Choose the preset \"Flat\" first: any other preset changes what you hear.";
pub const TONE_MUSIC: &str = "Play music you know well, in any program.";
pub const TONE_HOW: &str = "Move the slider to where the music sounds best to you. What the ends \
                            do is not shown on purpose.";
pub const TONE_KEYS: &str = "Keys: Left and Right move the slider, Enter chooses, 0 means no \
                             difference.";
pub const TONE_BASS: &str = "Bass";
pub const TONE_LOW_MID: &str = "Lower middle";
pub const TONE_MID: &str = "Middle";
pub const TONE_PRESENCE: &str = "Upper middle";
pub const TONE_TREBLE: &str = "Treble";
pub const TONE_QUESTION: &str = "Question %s, at most %s";
pub const TONE_AS_NOW: &str = "As now";
pub const TONE_CHOOSE: &str = "Choose this";
pub const TONE_UNDO: &str = "Undo";
pub const TONE_FINISH: &str = "Finish";

/// What an arrow key moves the slider by.
const STEP: f32 = 0.05;

/// Where the page stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToneStage {
    /// What it is, and who listens.
    #[default]
    Intro,
    Asking,
    Result,
}

/// Where in the music the question is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToneRegion {
    #[default]
    Bass,
    LowMid,
    Mid,
    Presence,
    Treble,
}

/// What the page shows.
#[derive(Clone, PartialEq, Default)]
pub struct ToneView {
    pub stage: ToneStage,
    /// Who listens, by the user's answer here; and what the device suggests, outlined.
    pub listener: Option<Listener>,
    pub suggested: Option<Listener>,
    /// The questions can be asked now. What is in the way is the window's message.
    pub can_play: bool,
    /// Music plays: there is something to judge by.
    pub music: bool,
    /// A warning, translated.
    pub note: Option<String>,
    /// A balance is saved for the device: it can be removed.
    pub saved: bool,
    /// Where the slider is, -1..=1; 0 is what played before the question.
    pub value: f32,
    pub region: ToneRegion,
    /// The answers given, and the most questions there can be.
    pub asked: usize,
    pub most: usize,
    /// How sure the answers have made it, 0..=1.
    pub progress: f32,
    pub can_undo: bool,
    /// There are answers enough to stop here.
    pub can_finish: bool,
    /// The response of what is found, `(Hz, dB)` from low to high.
    pub curve: Vec<(f32, f32)>,
    /// "Hold to compare" is held.
    pub comparing: bool,
    /// The slider was moved in this question: a place on it can be chosen.
    pub touched: bool,
}

/// Without the answers (module docs).
impl std::fmt::Debug for ToneView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToneView")
            .field("stage", &self.stage)
            .field("music", &self.music)
            .field("asked", &self.asked)
            .finish_non_exhaustive()
    }
}

/// What the user did on the page, and what of its own the rest of the window offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToneAction {
    /// The way here from the start page.
    Open,
    /// The start page's switch for the balance saved.
    On(bool),
    /// To the page before, or off the balance: what is not saved is dropped.
    Back,
    Listen(Listener),
    /// The first question.
    Start,
    /// The slider, -1..=1.
    Slide(f32),
    /// No difference is heard.
    Same,
    /// The place where the slider stands.
    Choose,
    /// The answer before is taken back.
    Undo,
    /// No more questions.
    Finish,
    /// "Hold to compare" pressed (`true`) or let go.
    Compare(bool),
    Save,
    /// Drop the device's saved balance.
    Remove,
}

const fn act(action: ToneAction) -> OcAction {
    OcAction::Tone(action)
}

/// Draw it. The device's name is above it, the message (`OutputCalibrationView::message`) below.
pub(super) fn draw(page: &mut Page<'_, '_>, view: &ToneView) {
    match view.stage {
        ToneStage::Intro => intro(page, view),
        ToneStage::Asking => asking(page, view),
        ToneStage::Result => result(page, view),
    }
}

fn intro(page: &mut Page<'_, '_>, view: &ToneView) {
    page.heading(&tr(TONAL_BALANCE));
    page.words(&tr(TONE_ABOUT), 3.0);
    let listen = |who| act(ToneAction::Listen(who));
    if by_ear::who(page, view.listener, view.suggested, listen) {
        page.words(&tr(START_QUIETLY), 2.0);
        page.words(&tr(TONE_PRESET), 2.0);
        if !view.music {
            page.words(&tr(TONE_MUSIC), 1.0);
        }
        if let Some(note) = &view.note {
            page.words(note, 2.0);
        }
    }
    let (back, remove, start) = (tr(BACK), tr(REMOVE), tr("Start"));
    let mut left = vec![(back.as_str(), act(ToneAction::Back), true)];
    if view.saved {
        left.push((remove.as_str(), act(ToneAction::Remove), true));
    }
    let enabled = view.can_play && view.listener == Some(Listener::Headphones);
    page.footer(&left, &[(start.as_str(), act(ToneAction::Start), enabled)]);
}

/// How far the questions are, as a bar and in words.
fn progress(page: &mut Page<'_, '_>, view: &ToneView) {
    let most = view.most.max(1);
    let number = (view.asked + 1).min(most);
    let words = tr_args(TONE_QUESTION, &[&number.to_string(), &most.to_string()]);
    let rect = page.row(8.0);
    let done = if view.progress.is_finite() {
        view.progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let response = (page.ui).interact(rect, page.id.with("progress"), Sense::hover());
    let name = format!("{words}: {:.0} %", done * 100.0);
    response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, &name));
    let colour = page.palette.color(FxColor::HighlightedText);
    let radius = CornerRadius::same(4);
    let painter = page.ui.painter();
    painter.rect_filled(rect, radius, colour.gamma_multiply(0.2));
    let filled = Rect::from_min_size(rect.min, vec2(rect.width() * done, rect.height()));
    painter.rect_filled(filled, radius, colour);
    page.small_line(&words, FxColor::DefaultText, 18.0);
}

fn asking(page: &mut Page<'_, '_>, view: &ToneView) {
    let region = match view.region {
        ToneRegion::Bass => tr(TONE_BASS),
        ToneRegion::LowMid => tr(TONE_LOW_MID),
        ToneRegion::Mid => tr(TONE_MID),
        ToneRegion::Presence => tr(TONE_PRESENCE),
        ToneRegion::Treble => tr(TONE_TREBLE),
    };
    page.heading(&region);
    progress(page, view);
    if view.music {
        page.words(&tr(TONE_HOW), 3.0);
    } else {
        page.small_line(&tr(TONE_MUSIC), FxColor::HighlightedText, 54.0);
    }
    let slider = ends(page, view, &region);
    let row = page.row(44.0);
    let half = (row.width() - layout::GAP) / 2.0;
    let place = |index: f32| {
        let left = row.left() + index * (half + layout::GAP);
        Rect::from_min_size(pos2(left, row.top()), vec2(half, row.height()))
    };
    let (choose, same) = (act(ToneAction::Choose), act(ToneAction::Same));
    page.button(place(0.0), &tr(TONE_CHOOSE), choose, view.touched);
    page.button(place(1.0), &tr(NO_DIFFERENCE), same, true);
    page.words(&tr(TONE_KEYS), 2.0);
    if let Some(note) = &view.note {
        page.words(note, 2.0);
    }
    let (back, undo, finish) = (tr(BACK), tr(TONE_UNDO), tr(TONE_FINISH));
    page.footer(
        &[
            (back.as_str(), act(ToneAction::Back), true),
            (undo.as_str(), act(ToneAction::Undo), view.can_undo),
        ],
        &[(finish.as_str(), act(ToneAction::Finish), view.can_finish)],
    );
    if !page.response.actions.is_empty() {
        return;
    }
    // Enter is the button's where a button has the focus. A key held down is one answer, not one
    // for every question to come.
    let focused = page.ui.memory(|memory| memory.focused());
    let enter = view.touched && focused.is_none_or(|id| id == slider);
    let answer = page.ui.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if !modifiers.any() => match key {
                Key::Enter if enter => Some(ToneAction::Choose),
                Key::Num0 => Some(ToneAction::Same),
                _ => None,
            },
            _ => None,
        })
    });
    if let Some(answer) = answer {
        page.response.push(act(answer));
    }
}

/// The slider between A and B with "as now" under its middle. The letters are not translated: they
/// are names, and say as little in any language.
fn ends(page: &mut Page<'_, '_>, view: &ToneView, region: &str) -> egui::Id {
    let row = page.row(34.0);
    let colour = page.palette.color(FxColor::HighlightedText);
    let side = 26.0;
    for (at, align, letter) in [
        (row.left_center(), Align2::LEFT_CENTER, "A"),
        (row.right_center(), Align2::RIGHT_CENTER, "B"),
    ] {
        (page.ui.painter()).text(at, align, letter, normal_font(), colour);
    }
    let rect = row.shrink2(vec2(side, 0.0));
    let scale = Scale {
        low: -1.0,
        high: 1.0,
        fine: 0.01,
        step: STEP,
        middle: Some(0.0),
        owns_arrows: true,
    };
    let as_now = tr(TONE_AS_NOW);
    let name = format!("{region}: A \u{2013} B, 0 = {as_now}");
    let (moved, response) = by_ear::slider(page, rect, &name, view.value, &scale);
    if let Some(value) = moved {
        page.response.push(act(ToneAction::Slide(value)));
    }
    page.y -= layout::GAP;
    let under = page.row(18.0);
    let words = page.palette.color(FxColor::DefaultText);
    (page.ui.painter()).text(
        under.center(),
        Align2::CENTER_CENTER,
        as_now,
        small_font(),
        words,
    );
    response.id
}

fn result(page: &mut Page<'_, '_>, view: &ToneView) {
    page.heading(&tr(TONAL_BALANCE));
    let (undo, remove) = (tr(TONE_UNDO), tr(REMOVE));
    let mut left = Vec::new();
    if view.can_undo {
        left.push((undo.as_str(), act(ToneAction::Undo), true));
    }
    if by_ear::is_flat(&view.curve) {
        page.words(&tr(NOTHING_CHANGED), 2.0);
        // Closing brings back the balance that is saved.
        if view.saved {
            left.push((remove.as_str(), act(ToneAction::Remove), true));
        }
        let close = tr("Close");
        page.footer(&left, &[(close.as_str(), act(ToneAction::Back), true)]);
        return;
    }
    by_ear::graph(page, &view.curve, &tr(TONAL_BALANCE));
    if let Some(note) = &view.note {
        page.words(note, 2.0);
    }
    if !view.music {
        page.words(&tr(TONE_MUSIC), 1.0);
    }
    by_ear::compare(page, view.comparing, |held| act(ToneAction::Compare(held)));
    let (cancel, save) = (tr("Cancel"), tr("Save"));
    page.footer(
        &left,
        &[
            (cancel.as_str(), act(ToneAction::Back), true),
            (save.as_str(), act(ToneAction::Save), true),
        ],
    );
}

/// The page at each of its stages, filled as full as it gets: for the tests, here and of the crate's
/// text fits.
#[doc(hidden)]
#[must_use]
pub fn every_stage() -> Vec<(&'static str, ToneView)> {
    let full = ToneView {
        listener: Some(Listener::Headphones),
        suggested: Some(Listener::Headphones),
        can_play: true,
        note: Some(tr_args(super::PROCESSED_BY, &["Realtek Audio Console"])),
        saved: true,
        value: 0.35,
        asked: 9,
        most: 12,
        progress: 0.6,
        can_undo: true,
        can_finish: true,
        curve: vec![(20.0, 3.5), (200.0, 1.0), (2000.0, -4.0), (20_000.0, 6.5)],
        touched: true,
        ..ToneView::default()
    };
    let asking = |region| ToneView {
        stage: ToneStage::Asking,
        region,
        ..full.clone()
    };
    vec![
        ("intro", full.clone()),
        (
            "speakers",
            ToneView {
                listener: Some(Listener::BuiltIn),
                ..full.clone()
            },
        ),
        ("silent", asking(ToneRegion::Bass)),
        ("low mid", asking(ToneRegion::LowMid)),
        ("mid", asking(ToneRegion::Mid)),
        ("presence", asking(ToneRegion::Presence)),
        (
            "asking",
            ToneView {
                music: true,
                ..asking(ToneRegion::Treble)
            },
        ),
        (
            "nothing",
            ToneView {
                stage: ToneStage::Result,
                curve: Vec::new(),
                ..full.clone()
            },
        ),
        (
            "result",
            ToneView {
                stage: ToneStage::Result,
                ..full
            },
        ),
    ]
}

/// The words of the page and the lines it gives each, for the test over every language.
#[cfg(test)]
pub(super) const WORDS: [(&str, usize); 6] = [
    (TONE_ABOUT, 3),
    (TONE_PRESET, 2),
    (TONE_MUSIC, 1),
    (TONE_HOW, 3),
    (TONE_KEYS, 2),
    (NOTHING_CHANGED, 2),
];

#[cfg(test)]
mod tests {
    use super::super::by_ear::testing::{button, by_keyboard, check_longer, frame, key, place};
    use super::super::testing::click;
    use super::super::{OcPage, OutputCalibrationView};
    use super::*;
    use crate::dialogs::tests::test_context;
    use egui::Event;

    fn window(page: ToneView) -> OutputCalibrationView {
        OutputCalibrationView {
            tone_page: Some(page),
            ..super::super::tests::sample(OcPage::Tone)
        }
    }

    fn stage(name: &str) -> ToneView {
        let mut stages = every_stage().into_iter();
        stages.find(|(known, _)| *known == name).expect(name).1
    }

    fn pressed(view: &ToneView, which: Key, repeat: bool) -> Vec<OcAction> {
        let (ctx, view) = (test_context(), window(view.clone()));
        frame(&ctx, &view, Vec::new());
        if repeat {
            frame(&ctx, &view, vec![key(which, true, false)]);
        }
        frame(&ctx, &view, vec![key(which, true, repeat)]).0
    }

    #[test]
    fn every_stage_draws_and_asks_for_nothing_by_itself() {
        for (name, page) in every_stage() {
            let (actions, texts) = frame(&test_context(), &window(page), Vec::new());
            assert!(actions.is_empty(), "{name}: {actions:?}");
            assert!(texts.len() > 3, "{name}");
        }
    }

    #[test]
    fn the_keys_move_the_slider_and_answer_once() {
        let asking = stage("asking");
        let slid = |actions: Vec<OcAction>| match actions[..] {
            [OcAction::Tone(ToneAction::Slide(to))] => to,
            _ => panic!("{actions:?}"),
        };
        for (which, to) in [(Key::ArrowLeft, 0.30), (Key::ArrowRight, 0.40)] {
            for repeat in [false, true] {
                assert!((slid(pressed(&asking, which, repeat)) - to).abs() < 1e-5);
            }
        }
        for (which, action) in [
            (Key::Enter, ToneAction::Choose),
            (Key::Num0, ToneAction::Same),
        ] {
            assert_eq!(pressed(&asking, which, false), [act(action)]);
            assert_eq!(pressed(&asking, which, true), [], "a held key is no answer");
        }
        let end = ToneView {
            value: 1.0,
            touched: false,
            ..asking
        };
        assert_eq!(pressed(&end, Key::ArrowRight, false), [], "at its end");
        assert_eq!(pressed(&end, Key::Enter, false), [], "nothing to choose");
    }

    /// Enter on a button is that button's, and the arrows stay the slider's there.
    #[test]
    fn a_button_in_focus_keeps_enter_and_leaves_the_arrows() {
        let (ctx, view) = (test_context(), window(stage("asking")));
        frame(&ctx, &view, Vec::new());
        for _ in 0..12 {
            frame(&ctx, &view, vec![key(Key::Tab, true, false)]);
            frame(&ctx, &view, vec![key(Key::Tab, false, false)]);
            frame(&ctx, &view, Vec::new());
            let before = ctx.memory(|memory| memory.focused());
            let (moved, _) = frame(&ctx, &view, vec![key(Key::ArrowLeft, true, false)]);
            assert!(
                matches!(moved[..], [OcAction::Tone(ToneAction::Slide(_))]),
                "{moved:?}"
            );
            frame(&ctx, &view, vec![key(Key::ArrowLeft, false, false)]);
            assert_eq!(ctx.memory(|memory| memory.focused()), before);
            let (actions, _) = frame(&ctx, &view, vec![key(Key::Enter, true, false)]);
            assert!(actions.len() <= 1, "{actions:?}");
            frame(&ctx, &view, vec![key(Key::Enter, false, false)]);
        }
    }

    #[test]
    fn the_pointer_slides_and_is_drawn_to_the_middle() {
        let (ctx, view) = (test_context(), window(stage("asking")));
        let middle = place(&ctx, &view, TONE_AS_NOW) - vec2(0.0, 26.0);
        for (off, wanted) in [(4.0, 0.0), (117.0, 0.5)] {
            let at = middle + vec2(off, 0.0);
            frame(&ctx, &view, vec![Event::PointerMoved(at)]);
            frame(&ctx, &view, vec![button(at, true)]);
            let (actions, _) = frame(&ctx, &view, vec![button(at, false)]);
            let [OcAction::Tone(ToneAction::Slide(to))] = actions[..] else {
                panic!("{actions:?}");
            };
            assert!((to - wanted).abs() < 0.03, "{to}");
        }
    }

    #[test]
    fn everything_on_a_stage_is_reached_by_tab_and_pressed_by_space() {
        use ToneAction::{Back, Choose, Compare, Finish, Listen, Remove, Same, Save, Start, Undo};
        for (name, wanted) in [
            (
                "intro",
                vec![Back, Remove, Start, Listen(Listener::Headphones)],
            ),
            ("speakers", vec![Listen(Listener::SeparateSpeakers), Back]),
            ("asking", vec![Choose, Same, Undo, Finish, Back]),
            ("result", vec![Compare(true), Undo, Back, Save]),
            ("nothing", vec![Undo, Remove, Back]),
        ] {
            let reached = by_keyboard(&window(stage(name)));
            for action in wanted {
                assert!(reached.contains(&act(action)), "{name}: {action:?}");
            }
        }
    }

    #[test]
    fn a_flat_result_offers_to_remove_the_balance_that_is_saved_and_only_that() {
        for (name, saved, offered) in [
            ("nothing", true, true),
            ("nothing", false, false),
            ("result", true, false),
        ] {
            let page = ToneView {
                saved,
                ..stage(name)
            };
            let (_, texts) = frame(&test_context(), &window(page), Vec::new());
            let shown = texts.iter().any(|(text, _)| text == REMOVE);
            assert_eq!(shown, offered, "{name} {saved}");
        }
    }

    #[test]
    fn only_headphones_that_can_play_go_on() {
        let start = |page: ToneView| click(&window(page), "Start");
        let intro = stage("intro");
        assert_eq!(start(intro.clone()), [act(ToneAction::Start)]);
        for (listener, can_play) in [
            (None, true),
            (Some(Listener::SeparateSpeakers), true),
            (Some(Listener::BuiltIn), true),
            (Some(Listener::Headphones), false),
        ] {
            let page = ToneView {
                listener,
                can_play,
                ..intro.clone()
            };
            assert_eq!(start(page), []);
        }
    }

    /// Without music there is nothing to judge by: the page says so in place of how to answer.
    #[test]
    fn silence_asks_for_music() {
        for (name, silent) in [("silent", true), ("asking", false)] {
            let (_, texts) = frame(&test_context(), &window(stage(name)), Vec::new());
            let says = |words: &str| texts.iter().any(|(text, _)| text == words);
            assert_eq!((says(TONE_MUSIC), says(TONE_HOW)), (silent, !silent));
        }
    }

    #[test]
    fn the_words_have_room_to_grow() {
        check_longer(&WORDS);
    }

    #[test]
    fn the_view_prints_nothing_of_the_taste() {
        let printed = format!("{:?}", stage("result"));
        assert!(!printed.contains("6.5") && !printed.contains("0.35"));
    }
}
