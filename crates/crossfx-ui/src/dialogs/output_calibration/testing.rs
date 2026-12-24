//! What the tests of the pages with a file of their own share.

use super::*;
use crate::dialogs::tests::{every_translation, test_context};
use crossfx_core::ThemeMode;
use egui::{Event, Modifiers, PointerButton, Pos2};

/// The texts of `keys` that need more than `lines` lines of the small font across `width`, in any
/// language, each with its argument put in place of every `%s`.
pub(super) fn lines_that_do_not_fit(
    keys: &[(&str, &str)],
    lines: usize,
    width: f32,
) -> Vec<String> {
    let ctx = test_context();
    let mut problems = Vec::new();
    crate::dialogs::tests::frame(&ctx, |ui| {
        for (key, argument) in keys {
            for (code, text) in every_translation(key) {
                let text = text.replace("%s", argument);
                let laid = (ui.painter()).layout(text, small_font(), egui::Color32::WHITE, width);
                if laid.rows.len() > lines {
                    problems.push(format!("{code}: {key:?} needs {} lines", laid.rows.len()));
                }
            }
        }
    });
    problems
}

/// Click the last text `label` that `view` paints; what the window reports. Drawing it also
/// checks that the page ends over its message (`OutputCalibrationDialog::show`).
pub(super) fn click(view: &OutputCalibrationView, label: &str) -> Vec<OcAction> {
    let ctx = test_context();
    let mut assets = AssetCache::new();
    let outer = Rect::from_min_size(Pos2::ZERO, view.window_size());
    let mut frame = |events: Vec<Event>| {
        let input = egui::RawInput {
            screen_rect: Some(outer),
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            let palette = Palette::new(ThemeMode::Dark);
            let dialog = OutputCalibrationDialog::new(view);
            actions.extend(
                dialog
                    .show(ui, outer, palette, &mut assets, "click")
                    .actions,
            );
        });
        let texts = crate::views::testing::texts(&std::mem::take(&mut output.shapes));
        output.drop_without_applying_deltas();
        (actions, texts)
    };
    let (_, texts) = frame(Vec::new());
    let place = texts.iter().rfind(|(text, _, _)| text == label);
    let Some(pos) = place.map(|(_, rect, _)| rect.center()) else {
        panic!("{label} is not on the page");
    };
    let press = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    [Event::PointerMoved(pos), press(true), press(false)]
        .into_iter()
        .flat_map(|event| frame(vec![event]).0)
        .collect()
}
