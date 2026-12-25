//! The Pro window's speed-mode selector and its speed popup (item 3.10, `speed-modes/design.md`
//! §5.2; the owner's answer 9.7 a).
//!
//! Four segments in the title bar's empty span between the menu button and the power button,
//! one per mode, the selected one filled. A click on a segment that is not selected selects that
//! mode, so one click still switches. A click on the selected rate segment, or a secondary click
//! on any rate segment, opens the popup under the title bar: the mode's quick values, the
//! «Скорость» slider, for a mode with the reverb its strength and its type, and «По умолчанию».
//! Normal has a popup only while the reverb is added to it ([`UiState::speed_popup_offered`]), and
//! no speed there. The popup closes on a click outside it and on Esc.
//!
//! While no browser script has ever connected, the three rate segments are greyed
//! ([`UiState::speed_mode_greyed`]): no highlight, no pointing hand and no keyboard focus, as the
//! window's other greyed controls. Unlike those they take a click, of either button: it sends the
//! same action, for which the application offers the script instead of choosing the mode. Their
//! tip, which says how to switch them on, is shown with the help tips hidden and at every «Like
//! the original FxSound LLC» that draws the selector: a grey button without a word is a dead end.
//!
//! The selector's rectangle is no part of the title bar's drag region
//! ([`crate::views::titlebar::is_draggable`]'s companion check in `titlebar::drag_region`), so a
//! press on it is never a window move. It is not drawn while the speed modes are hidden
//! (`UiState::speed_modes_hidden`: the opt-out of 9.15 b, or «Like the original FxSound LLC» =
//! Everything), and the bar is then draggable there again.

use crate::dialogs::draw_fitted;
use crate::layout;
use crate::speed::{
    Translate, mode_label, percent_text_in, rate_slider, rate_text_in, segment_tip, strength_range,
};
use crate::state::{UiAction, UiResponse, UiState};
use crate::theme::{self, FxColor, Palette};
use crate::views::at;
use crate::widgets::icon_button;
use crossfx_core::i18n::tr;
use crossfx_core::{ReverbAlgorithm, SpeedMode, ViewMode};
use egui::{
    Align2, CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

/// The selector's rectangle, window-local: 520 × 28 points centred in the span between the menu
/// button (ends at x = 166) and the power button (starts at x = 868), on the buttons' centre line
/// (y = 28). No rectangle of the original moves.
pub const SELECTOR: Rect = Rect {
    min: pos2(257.0, 14.0),
    max: pos2(777.0, 42.0),
};

/// The segments' label size, in points.
pub const LABEL_PX: f32 = 13.0;

/// How far inside a segment its label keeps from the segment's edges, each side.
pub const LABEL_PAD: f32 = 6.0;

/// The popup's width, in points.
pub const POPUP_WIDTH: f32 = 340.0;

/// How far under the title bar's rule the popup begins.
pub const POPUP_GAP: f32 = 4.0;

/// The popup's distance from the window's edges, at least.
pub const POPUP_MARGIN: f32 = 8.0;

/// The popup's inner margin.
const POPUP_PADDING: f32 = 12.0;

/// Under the reverb types, while more modes than Slowed + Reverb have the reverb.
const REVERB_IS_SHARED: &str =
    "The strength and the type of the reverb are the same in every mode.";

/// The reverb types in one row of the popup: five side by side would leave their names no room.
const REVERB_TYPES_IN_A_ROW: usize = 3;

/// A reverb type's button.
const REVERB_TYPE_HEIGHT: f32 = 24.0;

/// The open popup: which mode it edits, and whether it opened this frame (the click that
/// opened it is no click outside it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeedPopup {
    /// The mode whose rate and reverb the popup edits.
    pub mode: SpeedMode,
    /// Opened this frame.
    pub just_opened: bool,
}

/// The selector's rectangle in a window whose origin is `origin`, while it is drawn: the Pro
/// window with the speed modes shown.
#[must_use]
pub fn selector_rect(state: &UiState, origin: Pos2) -> Option<Rect> {
    (state.view == ViewMode::Pro && !state.speed_modes_hidden).then(|| at(origin, SELECTOR))
}

/// The four segments' rectangles inside `selector`, in [`SpeedMode::ALL`]'s order.
#[must_use]
pub fn segments(selector: Rect) -> [(SpeedMode, Rect); 4] {
    let width = selector.width() / 4.0;
    SpeedMode::ALL.map(|mode| {
        let at = SpeedMode::ALL
            .iter()
            .position(|&other| other == mode)
            .unwrap_or(0);
        #[allow(clippy::cast_precision_loss)]
        let left = selector.left() + width * at as f32;
        (
            mode,
            Rect::from_min_max(
                pos2(left, selector.top()),
                pos2(left + width, selector.bottom()),
            ),
        )
    })
}

/// The room a segment's label has.
#[must_use]
pub fn label_room(segment: Rect) -> f32 {
    segment.width() - 2.0 * LABEL_PAD
}

/// The label colour of a segment that is not selected: the window's text, and greyed, the grey
/// the equalizer's captions have with the power off, which still reads in both palettes.
#[must_use]
pub fn label_colour(palette: Palette, greyed: bool) -> egui::Color32 {
    crate::widgets::equalizer::gain_label_colour(palette, !greyed)
}

/// Where the popup for the segment `segment` opens in a window `window` wide (both in the same
/// coordinates): under the title bar, its left edge under the segment's, moved left as far as it
/// must to stay [`POPUP_MARGIN`] inside the window.
#[must_use]
pub fn popup_pos(segment: Rect, window: Rect) -> Pos2 {
    let top =
        window.top() + layout::TITLE_BAR_HEIGHT + layout::TITLE_BAR_DIVIDER_HEIGHT + POPUP_GAP;
    let left = segment
        .left()
        .min(window.right() - POPUP_MARGIN - POPUP_WIDTH)
        .max(window.left() + POPUP_MARGIN);
    pos2(left, top)
}

/// Draw the selector and, if one is open, its popup, and report what the user did.
pub fn show(
    ui: &mut Ui,
    state: &UiState,
    popup: &mut Option<SpeedPopup>,
    palette: Palette,
    origin: Pos2,
    response: &mut UiResponse,
) {
    let Some(selector) = selector_rect(state, origin) else {
        *popup = None;
        return;
    };
    let painter = ui.painter().clone();
    let radius = CornerRadius::same(6);
    painter.rect_filled(selector, radius, palette.color(FxColor::ControlBackground));

    for (mode, rect) in segments(selector) {
        let selected = state.speed_mode == mode;
        let greyed = state.speed_mode_greyed(mode);
        let id = Id::unique(("crossfx.speed.segment", mode.key()));
        let mut hit = if greyed {
            // Clicks without `Sense::click`'s keyboard focus.
            ui.interact(rect, id, Sense::CLICK)
        } else {
            ui.interact(rect, id, Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
        };
        if greyed || state.crossfx_tips_shown() {
            hit = hit.on_hover_text(icon_button::tooltip_text(
                &segment_tip(state, mode),
                palette,
            ));
        }
        if selected {
            painter.rect_filled(
                rect.shrink(2.0),
                CornerRadius::same(5),
                palette.color(FxColor::ImageButton),
            );
        } else if hit.hovered() && !greyed {
            painter.rect_filled(
                rect.shrink(2.0),
                CornerRadius::same(5),
                palette.color(FxColor::MenuHighlightBackground),
            );
        }
        let colour = if selected {
            palette.color(FxColor::HighlightedText)
        } else {
            label_colour(palette, greyed)
        };
        draw_fitted(
            &painter,
            &mode_label(mode),
            theme::semibold(LABEL_PX),
            colour,
            rect.shrink2(vec2(LABEL_PAD, 0.0)),
            Align2::CENTER_CENTER,
        );

        if greyed {
            if hit.clicked() || hit.secondary_clicked() {
                *popup = None;
                response.push(UiAction::SetSpeedMode(mode));
            }
            continue;
        }
        if hit.clicked() {
            if !selected {
                *popup = None;
                response.push(UiAction::SetSpeedMode(mode));
            } else if state.speed_popup_offered(mode) {
                *popup = match popup {
                    Some(open) if open.mode == mode => None,
                    _ => Some(SpeedPopup {
                        mode,
                        just_opened: true,
                    }),
                };
            }
        }
        if hit.secondary_clicked() && state.speed_popup_offered(mode) {
            *popup = Some(SpeedPopup {
                mode,
                just_opened: true,
            });
        }
    }
    painter.rect_stroke(
        selector,
        radius,
        Stroke::new(1.0, palette.divider()),
        StrokeKind::Inside,
    );

    // The reverb taken out of Normal meanwhile leaves its popup nothing to show.
    *popup = popup.filter(|open| state.speed_popup_offered(open.mode));
    if let Some(open) = *popup {
        let segment = segments(selector)
            .into_iter()
            .find(|(mode, _)| *mode == open.mode)
            .map_or(selector, |(_, rect)| rect);
        let window = Rect::from_min_size(origin, crate::views::window_size(ViewMode::Pro));
        let close = show_popup(
            ui,
            state,
            open,
            popup_pos(segment, window),
            palette,
            response,
            &tr,
        );
        *popup = if close {
            None
        } else {
            Some(SpeedPopup {
                just_opened: false,
                ..open
            })
        };
    }
}

/// The popup for `open` at `pos`, its texts in the translation `tr`. Whether it is to close: a
/// click outside it, or Esc.
#[allow(clippy::too_many_arguments)]
fn show_popup(
    ui: &Ui,
    state: &UiState,
    open: SpeedPopup,
    pos: Pos2,
    palette: Palette,
    response: &mut UiResponse,
    tr: Translate<'_>,
) -> bool {
    let mode = open.mode;
    let mut close = false;
    egui::Area::new(Id::unique("crossfx.speed.popup"))
        .fixed_pos(pos)
        .constrain(false)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(palette.color(FxColor::DefaultFill))
                .stroke(Stroke::new(1.0, palette.divider()))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::same(POPUP_PADDING as i8))
                .show(ui, |ui| {
                    // The frame's one-point stroke on either side is part of the width too.
                    let inner = POPUP_WIDTH - 2.0 * POPUP_PADDING - 2.0;
                    ui.set_width(inner);
                    popup_contents(ui, state, mode, inner, palette, response, tr);
                });
            if !open.just_opened
                && ui.ctx().input(|i| i.pointer.any_click())
                && !ui.rect_contains_pointer(ui.min_rect())
            {
                close = true;
            }
        });
    if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    close
}

/// What the popup holds (design §5.2): the mode's name; its quick values and the speed slider for a
/// mode with a speed; the reverb's strength and type for a mode with the reverb
/// ([`UiState::mode_has_reverb`]); and «По умолчанию».
#[allow(clippy::too_many_arguments)]
fn popup_contents(
    ui: &mut Ui,
    state: &UiState,
    mode: SpeedMode,
    width: f32,
    palette: Palette,
    response: &mut UiResponse,
    tr: Translate<'_>,
) {
    let text = palette.color(FxColor::DefaultText);
    let strong = palette.color(FxColor::HighlightedText);
    ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
    ui.label(
        egui::RichText::new(tr(mode.label()))
            .font(theme::semibold(14.0))
            .color(strong),
    );

    ui.spacing_mut().slider_width = width;

    if let Some(rate) = state.speed_rates.rate(mode) {
        popup_speed(ui, state, mode, rate, width, palette, response, tr);
    }

    // «Сила реверберации», for a mode with the reverb.
    let reverb = state.mode_has_reverb(mode);
    if reverb {
        let percent = state.reverb_strength.percent();
        labelled_value(
            ui,
            &tr("Reverb strength"),
            &percent_text_in(tr, percent),
            width,
            text,
            strong,
        );
        let mut strength = percent;
        let slider = egui::Slider::new(&mut strength, strength_range())
            .step_by(f64::from(crossfx_core::speed::STRENGTH_STEP))
            .show_value(false);
        if ui.add(slider).changed() && strength != percent {
            response.push(UiAction::SetReverbStrength(strength));
        }
        popup_reverb_type(ui, state, width, palette, response, tr);
    }

    // «По умолчанию»: the mode's rate, and with the reverb the strength.
    let defaults = egui::Button::new(
        egui::RichText::new(tr("Default"))
            .font(theme::semibold(12.0))
            .color(text),
    );
    if ui.add(defaults).clicked() {
        if let Some(rate) = mode.default_rate() {
            response.push(UiAction::SetSpeedRate(mode, rate));
        }
        if reverb {
            response.push(UiAction::SetReverbStrength(
                crossfx_core::ReverbStrength::DEFAULT.percent(),
            ));
        }
    }
}

/// The popup's quick values and its speed slider, for a mode at `rate`.
#[allow(clippy::too_many_arguments)]
fn popup_speed(
    ui: &mut Ui,
    state: &UiState,
    mode: SpeedMode,
    rate: f64,
    width: f32,
    palette: Palette,
    response: &mut UiResponse,
    tr: Translate<'_>,
) {
    let text = palette.color(FxColor::DefaultText);
    let strong = palette.color(FxColor::HighlightedText);
    let wide = state.speed_wide_range;
    // The quick values, the current one highlighted.
    ui.horizontal(|ui| {
        let current = crate::speed::hundredths(rate);
        for &value in mode.quick_values_in(wide) {
            let on = crate::speed::hundredths(value) == current;
            let button = egui::Button::new(
                egui::RichText::new(rate_text_in(tr, value))
                    .font(theme::semibold(12.0))
                    .color(if on { strong } else { text }),
            )
            .selected(on)
            .min_size(vec2(52.0, 24.0));
            if ui.add(button).clicked() && !on {
                response.push(UiAction::SetSpeedRate(mode, value));
            }
        }
    });

    // «Скорость».
    labelled_value(
        ui,
        &tr("Playback speed"),
        &rate_text_in(tr, rate),
        width,
        text,
        strong,
    );
    let mut value = rate;
    let Some(slider) = rate_slider(&mut value, mode, wide) else {
        return;
    };
    // Only a move to another step: the slider's own rounding of 0.85 to 0.8500000000000001 is
    // none.
    if ui.add(slider).changed() && crate::speed::hundredths(value) != crate::speed::hundredths(rate)
    {
        response.push(UiAction::SetSpeedRate(mode, value));
    }
}

/// The popup's reverb types, the one in use highlighted, and, where another mode has the reverb
/// too, the word that they and the strength are every mode's.
fn popup_reverb_type(
    ui: &mut Ui,
    state: &UiState,
    width: f32,
    palette: Palette,
    response: &mut UiResponse,
    tr: Translate<'_>,
) {
    let text = palette.color(FxColor::DefaultText);
    let strong = palette.color(FxColor::HighlightedText);
    labelled_value(ui, &tr("Reverb type"), "", width, text, strong);
    let gap = ui.spacing().item_spacing.x;
    let room = (width - gap * (REVERB_TYPES_IN_A_ROW - 1) as f32) / REVERB_TYPES_IN_A_ROW as f32;
    for row in ReverbAlgorithm::ALL.chunks(REVERB_TYPES_IN_A_ROW) {
        ui.horizontal(|ui| {
            for &algorithm in row {
                let on = algorithm == state.reverb_algorithm;
                let button = egui::Button::new(
                    egui::RichText::new(tr(algorithm.label()))
                        .font(theme::semibold(12.0))
                        .color(if on { strong } else { text }),
                )
                .truncate()
                .selected(on);
                let hit = ui.add_sized(vec2(room.floor(), REVERB_TYPE_HEIGHT), button);
                if hit.clicked() && !on {
                    response.push(UiAction::SetReverbAlgorithm(algorithm));
                }
            }
        });
    }
    if state.mode_has_reverb(SpeedMode::Original) || state.mode_has_reverb(SpeedMode::Speed) {
        ui.add(
            egui::Label::new(
                egui::RichText::new(tr(REVERB_IS_SHARED))
                    .font(theme::regular(12.0))
                    .color(palette.color(FxColor::HintText)),
            )
            .wrap(),
        );
    }
}

/// A line with `label` on the left and `value` on the right, `width` wide.
fn labelled_value(
    ui: &mut Ui,
    label: &str,
    value: &str,
    width: f32,
    text: egui::Color32,
    strong: egui::Color32,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    let painter = ui.painter();
    let value_font = theme::semibold(13.0);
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
        label,
        theme::regular(13.0),
        text,
        Rect::from_min_max(
            rect.min,
            pos2(rect.right() - value_width - 8.0, rect.bottom()),
        ),
        Align2::LEFT_CENTER,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UiState;
    use crossfx_core::i18n::{Catalogue, LANGUAGES};
    use egui::{Event, FontId, PointerButton, RawInput};

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::font_definitions());
        ctx
    }

    /// The Pro window, a browser script having connected before.
    fn pro() -> UiState {
        let mut state = without_script();
        state.browser.script_seen = 1;
        state
    }

    /// The Pro window while no browser script has ever connected.
    fn without_script() -> UiState {
        UiState {
            view: ViewMode::Pro,
            ..UiState::default()
        }
    }

    fn frame(
        ctx: &egui::Context,
        state: &UiState,
        popup: &mut Option<SpeedPopup>,
        events: Vec<Event>,
    ) -> Vec<UiAction> {
        let mut response = UiResponse::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                crate::views::window_size(ViewMode::Pro),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            show(
                ui,
                state,
                popup,
                Palette::new(crossfx_core::ThemeMode::Dark),
                Pos2::ZERO,
                &mut response,
            );
        })
        .drop_without_applying_deltas();
        response.actions
    }

    fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    /// Hover, press and release at `pos` with `which`, the actions of the three frames.
    fn click(
        ctx: &egui::Context,
        state: &UiState,
        popup: &mut Option<SpeedPopup>,
        pos: Pos2,
        which: PointerButton,
    ) -> Vec<UiAction> {
        let mut actions = Vec::new();
        for events in [
            vec![Event::PointerMoved(pos)],
            vec![Event::PointerMoved(pos), button(pos, which, true)],
            vec![button(pos, which, false)],
        ] {
            actions.extend(frame(ctx, state, popup, events));
        }
        actions
    }

    fn segment(mode: SpeedMode) -> Rect {
        segments(SELECTOR)
            .into_iter()
            .find(|(m, _)| *m == mode)
            .map(|(_, rect)| rect)
            .expect("a segment")
    }

    #[test]
    fn the_selector_sits_centred_between_the_menu_and_the_power_button_and_moves_nothing() {
        let pro = layout::Chrome::PRO;
        let menu_end = pro.menu.rect().right();
        let power_start = pro.power.rect().left();
        assert_eq!(menu_end, 166.0);
        assert_eq!(power_start, 868.0);
        assert!((SELECTOR.center().x - (menu_end + power_start) / 2.0).abs() < 0.01);
        assert!((SELECTOR.center().y - pro.power.rect().center().y).abs() < 0.01);
        assert_eq!(SELECTOR.size(), vec2(520.0, 28.0));
        // Clear of every button's enlarged hit area, and inside the bar.
        for button in pro.buttons() {
            let hit = icon_button::hit_rect(button.rect(), icon_button::MIN_HIT_SIZE);
            assert!(!hit.intersects(SELECTOR), "{button:?}");
        }
        assert!(SELECTOR.top() > 0.0 && SELECTOR.bottom() < layout::TITLE_BAR_HEIGHT);
        // The wordmark too.
        assert!(!pro.logo.rect().intersects(SELECTOR));
        // Four segments, side by side, covering it.
        let parts = segments(SELECTOR);
        assert_eq!(parts.map(|(mode, _)| mode), SpeedMode::ALL);
        assert_eq!(parts[0].1.left(), SELECTOR.left());
        assert!((parts[3].1.right() - SELECTOR.right()).abs() < 0.01);
        for pair in parts.windows(2) {
            assert!((pair[0].1.right() - pair[1].1.left()).abs() < 0.01);
        }
    }

    #[test]
    fn it_is_drawn_only_in_the_pro_window_with_the_speed_modes_shown() {
        assert_eq!(selector_rect(&pro(), Pos2::ZERO), Some(SELECTOR));
        let lite = UiState {
            view: ViewMode::Lite,
            ..UiState::default()
        };
        assert_eq!(selector_rect(&lite, Pos2::ZERO), None);
        let hidden = UiState {
            speed_modes_hidden: true,
            ..pro()
        };
        assert_eq!(selector_rect(&hidden, Pos2::ZERO), None);
        // Hidden, it reports nothing and an open popup goes.
        let ctx = context();
        let mut popup = Some(SpeedPopup {
            mode: SpeedMode::Slowed,
            just_opened: false,
        });
        let actions = click(
            &ctx,
            &hidden,
            &mut popup,
            segment(SpeedMode::Speed).center(),
            PointerButton::Primary,
        );
        assert!(actions.is_empty(), "{actions:?}");
        assert_eq!(popup, None);
    }

    #[test]
    fn every_label_fits_its_segment_in_every_language() {
        let ctx = context();
        let room = label_room(segment(SpeedMode::SlowedReverb));
        let smallest = LABEL_PX * crate::dialogs::MIN_FIT_SCALE;
        let mut problems = Vec::new();
        ctx.run_ui(RawInput::default(), |ui| {
            for language in &LANGUAGES {
                let catalogue = Catalogue::for_language(language);
                for mode in SpeedMode::ALL {
                    let label = catalogue.get(mode.label()).unwrap_or(mode.label());
                    let width = |size: f32| {
                        ui.fonts_mut(|fonts| {
                            fonts
                                .layout_no_wrap(
                                    label.to_owned(),
                                    FontId::new(size, theme::semibold(size).family),
                                    egui::Color32::PLACEHOLDER,
                                )
                                .size()
                                .x
                        })
                    };
                    if width(smallest) > room {
                        problems.push(format!(
                            "{}: {label:?} is {:.1} wide at {smallest} pt, room {room}",
                            language.code,
                            width(smallest)
                        ));
                    }
                }
            }
        })
        .drop_without_applying_deltas();
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn a_click_on_another_segment_selects_its_mode_and_opens_nothing() {
        let ctx = context();
        let mut popup = None;
        for mode in SpeedMode::ALL {
            let state = UiState {
                speed_mode: if mode == SpeedMode::Original {
                    SpeedMode::Speed
                } else {
                    SpeedMode::Original
                },
                ..pro()
            };
            let actions = click(
                &ctx,
                &state,
                &mut popup,
                segment(mode).center(),
                PointerButton::Primary,
            );
            assert_eq!(actions, vec![UiAction::SetSpeedMode(mode)], "{mode:?}");
            assert_eq!(popup, None);
        }
    }

    #[test]
    fn a_second_click_on_the_selected_rate_segment_opens_the_popup_and_a_third_closes_it() {
        let ctx = context();
        let state = UiState {
            speed_mode: SpeedMode::Slowed,
            ..pro()
        };
        let mut popup = None;
        let at = segment(SpeedMode::Slowed).center();
        let actions = click(&ctx, &state, &mut popup, at, PointerButton::Primary);
        assert!(actions.is_empty(), "{actions:?}");
        assert_eq!(popup.map(|p| p.mode), Some(SpeedMode::Slowed));
        let _ = click(&ctx, &state, &mut popup, at, PointerButton::Primary);
        assert_eq!(popup, None);
        // Normal has none while it has no reverb.
        let normal = UiState {
            speed_mode: SpeedMode::Original,
            ..pro()
        };
        let _ = click(
            &ctx,
            &normal,
            &mut popup,
            segment(SpeedMode::Original).center(),
            PointerButton::Primary,
        );
        assert_eq!(popup, None);
    }

    #[test]
    fn a_secondary_click_on_any_rate_segment_opens_its_popup_without_selecting_it() {
        let ctx = context();
        let state = pro();
        let mut popup = None;
        let actions = click(
            &ctx,
            &state,
            &mut popup,
            segment(SpeedMode::SlowedReverb).center(),
            PointerButton::Secondary,
        );
        assert!(actions.is_empty(), "{actions:?}");
        assert_eq!(popup.map(|p| p.mode), Some(SpeedMode::SlowedReverb));
        // Esc closes it.
        let _ = frame(
            &ctx,
            &state,
            &mut popup,
            vec![Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        assert_eq!(popup, None);
        // Not for Normal.
        let _ = click(
            &ctx,
            &state,
            &mut popup,
            segment(SpeedMode::Original).center(),
            PointerButton::Secondary,
        );
        assert_eq!(popup, None);
    }

    /// The colour of `mode`'s label, whether a highlight lies under it, and the cursor, with the
    /// pointer on its segment.
    fn pointed_at(state: &UiState, mode: SpeedMode) -> (egui::Color32, bool, CursorIcon) {
        let ctx = context();
        let palette = Palette::new(crossfx_core::ThemeMode::Dark);
        let mut seen = None;
        for _ in 0..3 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    crate::views::window_size(ViewMode::Pro),
                )),
                events: vec![Event::PointerMoved(segment(mode).center())],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                show(
                    ui,
                    state,
                    &mut None,
                    palette,
                    Pos2::ZERO,
                    &mut UiResponse::default(),
                );
            });
            let shapes = std::mem::take(&mut output.shapes);
            let colour = shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == mode.label() => {
                    Some(text.galley.job.sections[0].format.color)
                }
                _ => None,
            });
            let highlight = shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Rect(rect)
                    if rect.fill == palette.color(FxColor::MenuHighlightBackground))
            });
            seen = colour.map(|colour| (colour, highlight, output.platform_output.cursor_icon));
            output.drop_without_applying_deltas();
        }
        seen.expect("the label is drawn")
    }

    #[test]
    fn without_a_script_the_rate_segments_are_greyed_and_ordinary_once_one_has_connected() {
        let palette = Palette::new(crossfx_core::ThemeMode::Dark);
        let plain = (
            palette.color(FxColor::DefaultText),
            true,
            CursorIcon::PointingHand,
        );
        let grey = (label_colour(palette, true), false, CursorIcon::Default);
        assert_ne!(plain.0, grey.0);
        let mut state = without_script();
        for mode in [SpeedMode::Slowed, SpeedMode::Speed, SpeedMode::SlowedReverb] {
            state.browser.script_seen = 0;
            assert_eq!(pointed_at(&state, mode), grey, "{mode:?}");
            // The script connects: the next frame draws an ordinary button.
            state.browser.script_seen = 1;
            assert_eq!(pointed_at(&state, mode), plain, "{mode:?}");
        }
        state.browser.script_seen = 0;
        state.speed_mode = SpeedMode::Slowed;
        assert_eq!(pointed_at(&state, SpeedMode::Original), plain);
        // The mode in effect is shown as chosen.
        assert_eq!(
            pointed_at(&state, SpeedMode::Slowed).0,
            palette.color(FxColor::HighlightedText)
        );
    }

    /// Whether the tip of `mode`'s segment is drawn with the pointer resting on it.
    fn tip_is_drawn(state: &UiState, mode: SpeedMode) -> bool {
        let ctx = context();
        ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let tip = segment_tip(state, mode);
        let mut drawn = false;
        for _ in 0..4 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    crate::views::window_size(ViewMode::Pro),
                )),
                events: vec![Event::PointerMoved(segment(mode).center())],
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                show(
                    ui,
                    state,
                    &mut None,
                    Palette::new(crossfx_core::ThemeMode::Dark),
                    Pos2::ZERO,
                    &mut UiResponse::default(),
                );
            });
            drawn = output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == tip)
            });
            output.drop_without_applying_deltas();
        }
        drawn
    }

    #[test]
    fn a_greyed_segment_says_how_to_switch_it_on_with_the_tips_hidden_and_in_the_originals_look() {
        use crossfx_core::WindowsParity;
        for hide_tooltips in [false, true] {
            for windows_parity in [
                WindowsParity::Off,
                WindowsParity::Interface,
                WindowsParity::Sound,
            ] {
                let mut state = UiState {
                    hide_tooltips,
                    windows_parity,
                    ..without_script()
                };
                let case = format!("hidden {hide_tooltips}, {windows_parity:?}");
                let others = state.crossfx_tips_shown();
                assert_eq!(
                    others,
                    !hide_tooltips && windows_parity == WindowsParity::Off
                );
                for silent in [false, true] {
                    state.browser.script_seen = u32::from(silent);
                    state.browser.script_silent = silent;
                    for mode in [SpeedMode::Slowed, SpeedMode::Speed, SpeedMode::SlowedReverb] {
                        assert!(tip_is_drawn(&state, mode), "{case}: {mode:?}");
                    }
                    // Normal is never greyed: its tip goes with the others.
                    assert_eq!(tip_is_drawn(&state, SpeedMode::Original), others, "{case}");
                }
                // With a script that answers, none of them is.
                state.browser.script_silent = false;
                state.browser.script_seen = 1;
                assert_eq!(tip_is_drawn(&state, SpeedMode::Speed), others, "{case}");
            }
        }
    }

    #[test]
    fn a_greyed_segment_sends_every_click_and_opens_no_popup_and_takes_no_focus() {
        let ctx = context();
        let mut state = without_script();
        let mut popup = None;
        let at = segment(SpeedMode::Speed).center();
        for which in [
            PointerButton::Primary,
            PointerButton::Primary,
            PointerButton::Secondary,
        ] {
            let actions = click(&ctx, &state, &mut popup, at, which);
            assert_eq!(
                actions,
                vec![UiAction::SetSpeedMode(SpeedMode::Speed)],
                "{which:?}"
            );
            assert_eq!(popup, None, "{which:?}");
        }
        // Tab goes from Normal past the greyed ones and out.
        let tab = || Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        };
        let walk = |state: &UiState| {
            let ctx = context();
            let mut popup = None;
            let _ = frame(&ctx, state, &mut popup, Vec::new());
            let mut met = Vec::new();
            for _ in 0..4 {
                let _ = frame(&ctx, state, &mut popup, vec![tab()]);
                let _ = frame(&ctx, state, &mut popup, Vec::new());
                if let Some(id) = ctx.memory(egui::Memory::focused)
                    && !met.contains(&id)
                {
                    met.push(id);
                }
            }
            met.len()
        };
        assert_eq!(walk(&state), 1, "Normal alone");
        state.browser.script_seen = 1;
        assert_eq!(walk(&state), 4);
        // A remembered mode, chosen, keeps its popup.
        state.browser.script_seen = 0;
        state.speed_mode = SpeedMode::Speed;
        let actions = click(&ctx, &state, &mut popup, at, PointerButton::Primary);
        assert!(actions.is_empty(), "{actions:?}");
        assert_eq!(popup.map(|p| p.mode), Some(SpeedMode::Speed));
    }

    #[test]
    fn a_click_outside_the_popup_closes_it() {
        let ctx = context();
        let state = pro();
        let mut popup = Some(SpeedPopup {
            mode: SpeedMode::Speed,
            just_opened: false,
        });
        let _ = frame(&ctx, &state, &mut popup, Vec::new());
        assert!(popup.is_some());
        let actions = click(
            &ctx,
            &state,
            &mut popup,
            pos2(900.0, 500.0),
            PointerButton::Primary,
        );
        assert!(actions.is_empty(), "{actions:?}");
        assert_eq!(popup, None);
    }

    #[test]
    fn the_popup_stays_inside_the_window_under_every_segment() {
        let window = Rect::from_min_size(Pos2::ZERO, crate::views::window_size(ViewMode::Pro));
        for (mode, rect) in segments(SELECTOR) {
            let pos = popup_pos(rect, window);
            let popup = Rect::from_min_size(pos, vec2(POPUP_WIDTH, 1.0));
            assert!(popup.left() >= POPUP_MARGIN, "{mode:?}");
            assert!(popup.right() <= window.right() - POPUP_MARGIN, "{mode:?}");
            assert!(pos.y > layout::TITLE_BAR_HEIGHT, "{mode:?}");
        }
    }

    /// The popup of `mode`, drawn in `code`'s table, after a frame to lay it out: its rectangle.
    fn drawn_popup(state: &UiState, mode: SpeedMode, code: &str) -> Rect {
        let table = crate::speed::tests::table(code);
        let ctx = context();
        let open = SpeedPopup {
            mode,
            just_opened: false,
        };
        let window = Rect::from_min_size(Pos2::ZERO, crate::views::window_size(ViewMode::Pro));
        let pos = popup_pos(segment(mode), window);
        for _ in 0..2 {
            let input = RawInput {
                screen_rect: Some(window),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let mut response = UiResponse::default();
                let _ = show_popup(
                    ui,
                    state,
                    open,
                    pos,
                    Palette::new(crossfx_core::ThemeMode::Dark),
                    &mut response,
                    &table,
                );
            })
            .drop_without_applying_deltas();
        }
        ctx.memory(|memory| memory.area_rect(Id::unique("crossfx.speed.popup")))
            .expect("the popup is drawn")
    }

    #[test]
    fn the_popup_renders_in_every_language_inside_the_window() {
        let window = Rect::from_min_size(Pos2::ZERO, crate::views::window_size(ViewMode::Pro));
        let plain = pro();
        // The wide speed range, and the reverb's strength in Speed's popup too.
        let extended = UiState {
            speed_wide_range: true,
            speed_reverb_in_speed: true,
            ..pro()
        };
        let modes = [SpeedMode::Slowed, SpeedMode::Speed, SpeedMode::SlowedReverb];
        for language in &LANGUAGES {
            for (state, mode) in modes
                .map(|mode| (&plain, mode))
                .into_iter()
                .chain(modes.map(|mode| (&extended, mode)))
            {
                let rect = drawn_popup(state, mode, language.code);
                assert!(
                    window.contains_rect(rect),
                    "{} {mode:?}: {rect:?} outside {window:?}",
                    language.code
                );
                assert!(
                    (rect.width() - POPUP_WIDTH).abs() < 1.0,
                    "{} {mode:?}: {} wide",
                    language.code,
                    rect.width()
                );
            }
        }
    }

    #[test]
    fn a_quick_value_sets_the_rate_exactly() {
        let ctx = context();
        let state = UiState {
            speed_mode: SpeedMode::Slowed,
            ..pro()
        };
        let mut popup = Some(SpeedPopup {
            mode: SpeedMode::Slowed,
            just_opened: false,
        });
        let _ = frame(&ctx, &state, &mut popup, Vec::new());
        let _ = frame(&ctx, &state, &mut popup, Vec::new());
        let area = ctx
            .memory(|memory| memory.area_rect(Id::unique("crossfx.speed.popup")))
            .expect("the popup");
        // The first quick value's button: the row under the title, at its left.
        let first = pos2(
            area.left() + POPUP_PADDING + 20.0,
            area.top() + POPUP_PADDING + 34.0,
        );
        let actions = click(&ctx, &state, &mut popup, first, PointerButton::Primary);
        assert_eq!(
            actions,
            vec![UiAction::SetSpeedRate(SpeedMode::Slowed, 0.75)]
        );
        assert!(popup.is_some(), "a click in the popup keeps it open");
    }

    /// The numbers and captions painted in the popup of `mode`.
    fn popup_texts(state: &UiState, mode: SpeedMode) -> Vec<String> {
        let ctx = context();
        let mut texts = Vec::new();
        for _ in 0..2 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    crate::views::window_size(ViewMode::Pro),
                )),
                ..Default::default()
            };
            let mut popup = Some(SpeedPopup {
                mode,
                just_opened: false,
            });
            let output = ctx.run_ui(input, |ui| {
                show(
                    ui,
                    state,
                    &mut popup,
                    Palette::new(crossfx_core::ThemeMode::Dark),
                    Pos2::ZERO,
                    &mut UiResponse::default(),
                );
            });
            texts = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
        }
        texts
    }

    #[test]
    fn the_wide_range_and_the_reverb_in_speed_change_the_popup_and_nothing_else_does() {
        let mut state = pro();
        let has = |state: &UiState, mode, text: &str| {
            popup_texts(state, mode).iter().any(|shown| shown == text)
        };
        assert!(has(&state, SpeedMode::Speed, "1.35×"));
        assert!(!has(&state, SpeedMode::Speed, "4.00×"));
        assert!(!has(&state, SpeedMode::Speed, "Reverb strength"));
        assert!(has(&state, SpeedMode::SlowedReverb, "Reverb strength"));
        state.speed_wide_range = true;
        assert!(has(&state, SpeedMode::Speed, "4.00×"));
        assert!(!has(&state, SpeedMode::Speed, "1.35×"));
        assert!(has(&state, SpeedMode::Slowed, "0.25×"));
        state.speed_reverb_in_speed = true;
        assert!(has(&state, SpeedMode::Speed, "Reverb strength"));
        assert!(!has(&state, SpeedMode::Slowed, "Reverb strength"));
        assert!(!has(&state, SpeedMode::Slowed, "Reverb type"));
    }

    #[test]
    fn normal_with_the_reverb_opens_a_popup_with_its_strength_and_type_and_no_speed() {
        let ctx = context();
        let mut state = UiState {
            speed_mode: SpeedMode::Original,
            speed_reverb_in_normal: true,
            ..pro()
        };
        let at = segment(SpeedMode::Original).center();
        for which in [PointerButton::Primary, PointerButton::Secondary] {
            let mut popup = None;
            let actions = click(&ctx, &state, &mut popup, at, which);
            assert!(actions.is_empty(), "{actions:?}");
            assert_eq!(
                popup.map(|p| p.mode),
                Some(SpeedMode::Original),
                "{which:?}"
            );
        }
        let shown = popup_texts(&state, SpeedMode::Original);
        let has = |text: &str| shown.iter().any(|shown| shown == text);
        assert!(has("Reverb strength") && has("Reverb type"), "{shown:?}");
        assert!(has(REVERB_IS_SHARED), "{shown:?}");
        assert!(!has("Playback speed"), "{shown:?}");
        for algorithm in ReverbAlgorithm::ALL {
            assert!(has(algorithm.label()), "{algorithm:?}: {shown:?}");
        }
        assert!(
            segment_tip(&state, SpeedMode::Original).ends_with("Click again to choose the reverb")
        );

        // The reverb taken out of it, in Settings or by a rule of another window: nothing to show.
        state.speed_reverb_in_normal = false;
        let mut popup = Some(SpeedPopup {
            mode: SpeedMode::Original,
            just_opened: false,
        });
        let _ = frame(&ctx, &state, &mut popup, Vec::new());
        assert_eq!(popup, None);
        assert!(!segment_tip(&state, SpeedMode::Original).contains("Click again"));
    }

    #[test]
    fn slowed_reverb_alone_does_not_speak_of_other_modes() {
        let shown = popup_texts(&pro(), SpeedMode::SlowedReverb);
        assert!(shown.iter().any(|text| text == "Reverb type"), "{shown:?}");
        assert!(!shown.iter().any(|text| text == REVERB_IS_SHARED));
    }

    /// The popup of `mode` open, and where `label` is drawn in it.
    fn place_in_popup(ctx: &egui::Context, state: &UiState, mode: SpeedMode, label: &str) -> Pos2 {
        let mut found = None;
        for _ in 0..2 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    crate::views::window_size(ViewMode::Pro),
                )),
                ..Default::default()
            };
            let mut popup = Some(SpeedPopup {
                mode,
                just_opened: false,
            });
            let output = ctx.run_ui(input, |ui| {
                show(
                    ui,
                    state,
                    &mut popup,
                    Palette::new(crossfx_core::ThemeMode::Dark),
                    Pos2::ZERO,
                    &mut UiResponse::default(),
                );
            });
            found = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                });
            output.drop_without_applying_deltas();
        }
        found.expect("drawn in the popup")
    }

    #[test]
    fn a_reverb_type_is_chosen_in_the_popup_of_every_mode_that_has_the_reverb() {
        for mode in [
            SpeedMode::Original,
            SpeedMode::Speed,
            SpeedMode::SlowedReverb,
        ] {
            let ctx = context();
            let state = UiState {
                speed_mode: mode,
                speed_reverb_in_normal: true,
                speed_reverb_in_speed: true,
                ..pro()
            };
            let open = Some(SpeedPopup {
                mode,
                just_opened: false,
            });
            let mut popup = open;
            let plate = place_in_popup(&ctx, &state, mode, "Plate");
            let actions = click(&ctx, &state, &mut popup, plate, PointerButton::Primary);
            assert_eq!(
                actions,
                vec![UiAction::SetReverbAlgorithm(ReverbAlgorithm::Plate)],
                "{mode:?}"
            );
            assert_eq!(popup, open, "a click in the popup keeps it open");
            // The one in use asks for nothing: a click on it would throw its sliders away.
            let hall = place_in_popup(&ctx, &state, mode, "Hall");
            let actions = click(&ctx, &state, &mut popup, hall, PointerButton::Primary);
            assert!(actions.is_empty(), "{mode:?}: {actions:?}");
            // «По умолчанию»: no speed of Normal's is asked for.
            let default = place_in_popup(&ctx, &state, mode, "Default");
            let actions = click(&ctx, &state, &mut popup, default, PointerButton::Primary);
            let strength = crossfx_core::ReverbStrength::DEFAULT.percent();
            let mut expected = Vec::new();
            if let Some(rate) = mode.default_rate() {
                expected.push(UiAction::SetSpeedRate(mode, rate));
            }
            expected.push(UiAction::SetReverbStrength(strength));
            assert_eq!(actions, expected, "{mode:?}");
        }
    }

    #[test]
    fn the_popups_reverb_types_fit_in_every_language_and_the_popup_fits_the_window() {
        let ctx = context();
        let window = Rect::from_min_size(Pos2::ZERO, crate::views::window_size(ViewMode::Pro));
        let state = UiState {
            speed_mode: SpeedMode::Speed,
            speed_reverb_in_speed: true,
            ..pro()
        };
        let mut problems = Vec::new();
        for language in &LANGUAGES {
            let catalogue = Catalogue::for_language(language);
            let tr = |text: &str| catalogue.get(text).unwrap_or(text).to_owned();
            for _ in 0..3 {
                let input = RawInput {
                    screen_rect: Some(window),
                    ..Default::default()
                };
                let output = ctx.run_ui(input, |ui| {
                    show_popup(
                        ui,
                        &state,
                        SpeedPopup {
                            mode: SpeedMode::Speed,
                            just_opened: false,
                        },
                        popup_pos(segment(SpeedMode::Speed), window),
                        Palette::new(crossfx_core::ThemeMode::Dark),
                        &mut UiResponse::default(),
                        &tr,
                    );
                });
                let elided: Vec<String> = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.elided => {
                            Some(text.galley.text().to_owned())
                        }
                        _ => None,
                    })
                    .collect();
                if !elided.is_empty() {
                    problems.push(format!("{}: cut short: {elided:?}", language.code));
                }
                output.drop_without_applying_deltas();
            }
            let area = ctx
                .memory(|memory| memory.area_rect(Id::unique("crossfx.speed.popup")))
                .expect("the popup");
            if !window.shrink(POPUP_MARGIN).contains_rect(area) {
                problems.push(format!("{}: {area:?} is not in {window:?}", language.code));
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
