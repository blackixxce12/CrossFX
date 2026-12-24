//! Settings ▸ Experimental ▸ «Режим звука» / "Audio mode": the selector of the sound mode
//! (item 3.5; the selector design `apo-design.md` §7.0–§7.4, the driver design §4.1).
//!
//! Windows only ([`crossfx_core::Platform::audio_modes`]). One column from y 195 of the pane
//! ([`super::settings::experimental::MODES_Y`]), the budget of §7.1, ending at y 507 of the pane's
//! 510:
//!
//! ```text
//!  24  heading «Режим звука»
//!  96  four rows × 24: ( ) APO · ( ) Virtual cable · ( ) FxSound driver (installed by CrossFX) ·
//!                      ( ) FxSound driver (installed separately)
//!  18  the status line
//!  18  "Choose automatically" (its own line: shown after an explicit pick, the line stays)
//! 126  seven captioned values × 18 (one line each, in every language)
//!  30  one button row: "Details…" and at most one action button
//! 312
//! ```
//!
//! **Entry 1, «APO», is shown but not selectable** in 1.1.0 (D33): drawn greyed, it takes keyboard
//! focus and hover, so that its panel and its reason can be read, and a click, Space or Enter on it
//! changes nothing. An entry that cannot run says why on the status line while it is hovered or
//! focused. The panel under the rows is the hovered or focused entry's, else the selected one's;
//! the entry looked at last keeps it while the pointer or the keyboard focus stays in the selector
//! (design deviation: without that, the buttons of an entry that is not selected — «APO» never is
//! in 1.1.0 — could not be reached from its row). Every long explanation is in the entry's Details
//! dialog ([`super::mode_details`]), which this pane opens with
//! [`SettingsAction::ShowModeDetails`].

use super::settings::{AudioTab, SettingsAction, SettingsState, experimental, parity_row};
use super::{DialogResponse, TextButton, draw_fitted, link_in, normal_font, small_font};
use crate::modes::{
    self, APO_BUSY_TIP, APO_REMOVE, AUDIO_INPUT_HEADING, AUDIO_OUTPUT_HEADING, ApoPrimary,
    CHOOSE_ANOTHER_MICROPHONE, CHOOSE_AUTOMATICALLY, DETAILS, InputLine, Line, ModesPane,
    NO_OTHER_MICROPHONE, REMOVE_DRIVER_BUTTON, REMOVE_DRIVER_NOTE, RIGHT_CLICK_TIP,
};
use crate::state::{GET_VB_CABLE, NoticeLink};
use crate::theme::{FxColor, Palette};
use crossfx_core::apo_offers::Side;
use crossfx_core::audio_mode::{Entry, InputEntry, Reason};
use crossfx_core::i18n::tr;
use crossfx_core::{AudioInputMode, AudioMode};
use egui::{
    Align2, Color32, Context, CornerRadius, CursorIcon, Id, Rect, Sense, Stroke, StrokeKind, Ui,
    pos2, vec2,
};
use std::time::Duration;

/// The pane's vertical budget, point by point (§7.1).
pub mod geometry {
    /// The heading line.
    pub const HEADING_HEIGHT: f32 = 24.0;
    /// One of the four rows.
    pub const ROW_HEIGHT: f32 = 24.0;
    /// The status line.
    pub const STATUS_HEIGHT: f32 = 18.0;
    /// The "Choose automatically" line.
    pub const AUTO_HEIGHT: f32 = 18.0;
    /// One of the seven captioned values.
    pub const DETAIL_HEIGHT: f32 = 18.0;
    /// The button row.
    pub const BUTTONS_HEIGHT: f32 = 30.0;
    /// A button's own height, centred in its row: the VB-CABLE button's.
    pub const BUTTON_HEIGHT: f32 = 24.0;
    /// Between the two buttons.
    pub const BUTTON_GAP: f32 = 10.0;
    /// A button's room round its label, in all: its height, as the VB-CABLE button has it.
    pub const BUTTON_PAD: f32 = BUTTON_HEIGHT;
    /// The radio's diameter, the tick box's side.
    pub const RADIO_SIDE: f32 = super::super::settings::TICK_BOX_SIDE;
    /// Between the radio and the row's label.
    pub const RADIO_GAP: f32 = 10.0;
    /// The caption column of the seven lines is as wide as the longest caption, but not wider
    /// than this: a longer caption is set smaller, and the values keep their room (§7.1: a value
    /// has about 250 points beside a column of 150–160).
    pub const CAPTION_MAX: f32 = 170.0;
    /// Between a caption and its value.
    pub const CAPTION_GAP: f32 = 12.0;
    /// The number of captioned lines.
    pub const DETAIL_LINES: usize = 7;
    /// The pane, top to bottom: 312 points, from y 195 to y 507 of 510.
    pub const TOTAL: f32 = HEADING_HEIGHT
        + 4.0 * ROW_HEIGHT
        + STATUS_HEIGHT
        + AUTO_HEIGHT
        + DETAIL_LINES as f32 * DETAIL_HEIGHT
        + BUTTONS_HEIGHT;
}

/// Where each part of the selector goes, from the pane's rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModeRects {
    /// The tab row (Audio output / Audio input, 24 pt).
    pub heading: Rect,
    /// The Audio output tab hit area (left half of `heading`).
    pub output_tab: Rect,
    /// The Audio input tab hit area (right half of `heading`).
    pub input_tab: Rect,
    /// The four output rows, in the owner's order ([`Entry::ALL`]).
    pub rows: [Rect; 4],
    /// The two input rows (APO, cable).
    pub input_rows: [Rect; 2],
    /// The free note area under the input rows.
    pub input_note: Rect,
    /// The status line.
    pub status: Rect,
    /// The line of the "Choose automatically" link.
    pub auto: Rect,
    /// The seven lines, full width.
    pub details: [Rect; geometry::DETAIL_LINES],
    /// The button row.
    pub buttons: Rect,
}

/// The selector's rectangles in `pane`.
#[must_use]
pub fn rects(pane: Rect) -> ModeRects {
    use geometry::{
        AUTO_HEIGHT, BUTTONS_HEIGHT, DETAIL_HEIGHT, DETAIL_LINES, HEADING_HEIGHT, ROW_HEIGHT,
        STATUS_HEIGHT,
    };
    let row = parity_row(pane);
    let strip = |top: f32, height: f32| {
        Rect::from_min_size(
            pos2(row.left(), pane.top() + experimental::MODES_Y + top),
            vec2(row.width(), height),
        )
    };
    let heading = strip(0.0, HEADING_HEIGHT);
    let mid = heading.left() + heading.width() / 2.0;
    let output_tab = Rect::from_min_max(heading.min, pos2(mid - 8.0, heading.max.y));
    let input_tab = Rect::from_min_max(pos2(mid + 8.0, heading.min.y), heading.max);
    let rows = std::array::from_fn(|i| strip(HEADING_HEIGHT + i as f32 * ROW_HEIGHT, ROW_HEIGHT));
    let input_rows = std::array::from_fn(|i| rows[i]);
    let input_note = Rect::from_min_max(rows[2].min, rows[3].max);
    let status_top = HEADING_HEIGHT + 4.0 * ROW_HEIGHT;
    let status = strip(status_top, STATUS_HEIGHT);
    let auto = strip(status_top + STATUS_HEIGHT, AUTO_HEIGHT);
    let details_top = status_top + STATUS_HEIGHT + AUTO_HEIGHT;
    let details =
        std::array::from_fn(|i| strip(details_top + i as f32 * DETAIL_HEIGHT, DETAIL_HEIGHT));
    let buttons = strip(
        details_top + DETAIL_LINES as f32 * DETAIL_HEIGHT,
        BUTTONS_HEIGHT,
    );
    ModeRects {
        heading,
        output_tab,
        input_tab,
        rows,
        input_rows,
        input_note,
        status,
        auto,
        details,
        buttons,
    }
}

/// The width of one line of `text` in the small font.
fn small_width(ctx: &Context, text: &str) -> f32 {
    ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), small_font(), Color32::PLACEHOLDER)
            .size()
            .x
    })
}

/// The width of the caption column in the language in force: the longest of the seven captions,
/// at most [`geometry::CAPTION_MAX`]. The values start [`geometry::CAPTION_GAP`] after it.
#[must_use]
pub fn caption_column(ctx: &Context) -> f32 {
    Line::ALL
        .into_iter()
        .map(|line| small_width(ctx, &line.caption()))
        .chain(
            crate::modes::InputLine::ALL
                .into_iter()
                .map(|line| small_width(ctx, &line.caption())),
        )
        .fold(0.0_f32, f32::max)
        .ceil()
        .min(geometry::CAPTION_MAX)
}

/// The room of a value on a line of `line_rect`, beside a caption column of `column`.
#[must_use]
pub fn value_rect(line_rect: Rect, column: f32) -> Rect {
    Rect::from_min_max(
        pos2(
            line_rect.left() + column + geometry::CAPTION_GAP,
            line_rect.top(),
        ),
        line_rect.max,
    )
}

/// The room of a caption on a line of `line_rect`.
#[must_use]
pub fn caption_rect(line_rect: Rect, column: f32) -> Rect {
    Rect::from_min_size(line_rect.min, vec2(column, line_rect.height()))
}

/// The room of a row's label: past the radio and its gap.
#[must_use]
pub fn row_label_rect(row: Rect) -> Rect {
    Rect::from_min_max(
        pos2(
            row.left() + geometry::RADIO_SIDE + geometry::RADIO_GAP,
            row.top(),
        ),
        row.max,
    )
}

/// The width of a button labelled `label`: the label in the normal font and the pad, at most
/// `room`.
#[must_use]
pub fn button_width(ctx: &Context, label: &str, room: f32) -> f32 {
    let text = ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
            .size()
            .x
    });
    (text + geometry::BUTTON_PAD).min(room.max(0.0))
}

/// The button row's rectangles: "Details…" first, the primary action — as wide as its label —
/// after it, and the secondary action (`remove`: «Удалить APO…») right-aligned, if each is there.
#[must_use]
pub fn button_rects_with(
    ctx: &Context,
    row: Rect,
    action: Option<&str>,
    remove: Option<&str>,
) -> (Rect, Option<Rect>, Option<Rect>) {
    let top = row.top() + (row.height() - geometry::BUTTON_HEIGHT) / 2.0;
    let place = |left: f32, width: f32| {
        Rect::from_min_size(pos2(left, top), vec2(width, geometry::BUTTON_HEIGHT))
    };
    let details = place(row.left(), button_width(ctx, &tr(DETAILS), row.width()));
    let remove = remove.map(|label| {
        let width = button_width(ctx, label, row.width());
        place(row.right() - width, width)
    });
    let right = remove.map_or(row.right(), |rect| rect.left() - geometry::BUTTON_GAP);
    let action = action.map(|label| {
        let left = details.right() + geometry::BUTTON_GAP;
        place(left, button_width(ctx, label, right - left))
    });
    (details, action, remove)
}

/// The two buttons' rectangles, without a secondary action: "Details…" and the primary action.
#[must_use]
pub fn button_rects(ctx: &Context, row: Rect, action: Option<&str>) -> (Rect, Option<Rect>) {
    let (details, action, _) = button_rects_with(ctx, row, action, None);
    (details, action)
}

/// What one frame of the selector found out about the pointer and the keyboard: the entry the
/// pointer is over, and the one with the keyboard focus.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Attention {
    hovered: Option<Entry>,
    focused: Option<Entry>,
}

impl Attention {
    fn of(self) -> Option<Entry> {
        self.hovered.or(self.focused)
    }
}

/// How long the pointer has to lie still on a row for the row to be the one looked at. A pointer
/// on its way across the rows moves on every frame and never lies still this long.
const LOOK_REST: f32 = 0.15;

/// What the keyboard did last in the selector, kept between frames.
#[derive(Debug, Clone, Copy, Default)]
struct Keyboard {
    /// The widget with the focus, anywhere in the window.
    focus: Option<Id>,
    /// When it got the focus, or a row was pressed last.
    since: f64,
    /// The place of the row that had the focus last.
    row: Option<usize>,
    /// Whether the focus came to that row from one below it.
    up: bool,
}

impl Keyboard {
    /// Bring the record kept under `id` up to this frame, with the place of the row that has the
    /// focus and whether a row was pressed.
    fn follow(ui: &Ui, id: Id, focused: Option<usize>, pressed: bool) -> Self {
        let mut keys: Self = ui.data(|data| data.get_temp(id)).unwrap_or_default();
        let focus = ui.memory(|memory| memory.focused());
        // None in the middle of a frame is the focus on its way from one widget to the next.
        if (focus.is_some() && focus != keys.focus) || pressed {
            keys.focus = focus;
            keys.since = ui.input(|input| input.time);
        }
        if focused.is_some() && focused != keys.row {
            keys.up = focused < keys.row;
            keys.row = focused;
        }
        ui.data_mut(|data| data.insert_temp(id, keys));
        keys
    }

    /// The row the pointer is on and the row with the focus, as far as each counts: the one used
    /// last. A pointer that merely lies on a row does not take the panel and the buttons away from
    /// the row the keyboard is on, nor does the focus a click left on a row take them back while
    /// the pointer goes about the selector.
    fn settle<E>(
        self,
        ui: &Ui,
        hovered: Option<E>,
        focused: Option<E>,
        pointer_inside: bool,
    ) -> (Option<E>, Option<E>) {
        let leads = ui.input(|input| {
            input.time - self.since < f64::from(input.pointer.time_since_last_movement())
        });
        (
            hovered.filter(|_| !leads),
            focused.filter(|_| leads || !pointer_inside),
        )
    }
}

/// What one frame says about which row the panel and the buttons keep once the pointer and the
/// focus have gone on from the rows to the buttons below them.
struct Look<E> {
    hovered: Option<E>,
    focused: Option<E>,
    /// The row clicked, or pressed with Enter or Space, whether or not it can be chosen.
    pressed: Option<E>,
    remembered: Option<E>,
    /// The user's own choice waits for its action button, which the panel shows at rest: the
    /// focus passing down over the other rows does not take it away. Going back up to a row does:
    /// that row is what the user went back for.
    holds: bool,
    /// Whether the pointer or the focus is anywhere in the selector.
    inside: bool,
}

impl<E: Copy + PartialEq> Look<E> {
    /// The row to remember for the next frame.
    ///
    /// The rows lie one under another with the buttons below them all, so the way from any row to
    /// its button leads over every row under it, for the pointer and for Tab alike. A row passed
    /// on that way is not one looked at: the pointer has to rest on it, and the focus, which
    /// stops on every row, does not trade a row with a button of its own for one without.
    /// Pressing a row always says which one is meant.
    fn next(self, ui: &Ui, has_button: impl Fn(E) -> bool) -> Option<E> {
        if self.pressed.is_some() {
            return self.pressed;
        }
        let looked_at = if self.hovered.is_some() {
            self.hovered.filter(|_| {
                let still = ui.input(|input| input.pointer.time_since_last_movement());
                if still < LOOK_REST && self.hovered != self.remembered {
                    ui.ctx()
                        .request_repaint_after(Duration::from_secs_f32(LOOK_REST - still));
                }
                still >= LOOK_REST
            })
        } else {
            self.focused.filter(|&row| {
                !self.holds && (has_button(row) || !self.remembered.is_some_and(&has_button))
            })
        };
        looked_at.or(self.remembered.filter(|_| self.inside))
    }
}

/// A radio: a ring, with a dot inside while `selected`.
fn paint_radio(ui: &Ui, row: Rect, selected: bool, colour: Color32) {
    let side = geometry::RADIO_SIDE;
    let circle = Align2::LEFT_CENTER.align_size_within_rect(vec2(side, side), row);
    ui.painter()
        .circle_stroke(circle.center(), side / 2.0 - 0.75, Stroke::new(1.5, colour));
    if selected {
        ui.painter()
            .circle_filled(circle.center(), side / 2.0 - 4.5, colour);
    }
}

/// One row of the selector. Returns its response.
#[allow(clippy::too_many_arguments)]
fn mode_row(
    ui: &mut Ui,
    rect: Rect,
    entry: Entry,
    selected: bool,
    selectable: bool,
    reason_text: Option<&str>,
    palette: Palette,
    id: Id,
) -> egui::Response {
    // A row that cannot be chosen still takes the pointer and the keyboard focus, so that its
    // panel and its reason can be read (§7.0), and its right-click, which is the group's; the
    // caller ignores its primary click.
    let response = ui.interact(rect, id, Sense::click());
    let label = modes::entry_label(entry);
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::selected(egui::Role::RadioButton, selectable, selected, &label);
        info.hint_text = reason_text.map(str::to_owned);
        info
    });

    let colour = if selectable {
        palette.color(FxColor::HighlightedText)
    } else {
        palette.color(FxColor::HintText)
    };
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(4),
            palette.color_alpha(FxColor::DefaultFill, 0.5),
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.5, palette.color(FxColor::SelectedRowOutline)),
            StrokeKind::Inside,
        );
    }
    paint_radio(ui, rect, selected, colour);
    draw_fitted(
        ui.painter(),
        &label,
        normal_font(),
        colour,
        row_label_rect(rect),
        Align2::LEFT_CENTER,
    );
    if selectable && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

/// Draw the selector in `pane`, and push what the user did onto `response`.
pub fn show(
    ui: &mut Ui,
    pane: Rect,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let chosen = &state.settings.audio_mode;
    let modes_pane: &ModesPane = &state.modes;
    let rects = rects(pane);
    let id = id.with("audio-modes");

    draw_audio_tabs(ui, rects, state, palette, id.with("tabs"), response);
    // The remembered row belongs to one tab (4.2): switching tabs drops both tabs' look-at.
    let last_tab_id = id.with("last-tab");
    let last_tab: Option<AudioTab> = ui.data(|data| data.get_temp::<AudioTab>(last_tab_id));
    if last_tab != Some(state.experimental_audio_tab) {
        ui.data_mut(|data| {
            data.insert_temp(last_tab_id, state.experimental_audio_tab);
            data.insert_temp::<Option<Entry>>(id.with("looked-at"), None);
            data.insert_temp::<Option<InputEntry>>(id.with("input").with("looked-at"), None);
        });
    }
    if state.experimental_audio_tab == AudioTab::Input {
        draw_input_pane(ui, rects, state, palette, id.with("input"), response);
        return;
    }

    // The rows, which decide what the lines under them are about.
    let selected = modes_pane.selected(chosen);
    let explicit = ModesPane::offers_auto(chosen);
    let mut attention = Attention::default();
    let mut focused_at = None;
    let mut pressed = None;
    let mut picked = None;
    let mut reset = false;
    for (index, entry) in Entry::ALL.into_iter().enumerate() {
        let reason = modes_pane.reason(entry);
        let reason_text = reason.map(modes::reason_label);
        let selectable = modes_pane.selectable(entry);
        let mut row = mode_row(
            ui,
            rects.rows[index],
            entry,
            selected == Some(entry),
            selectable,
            reason_text.as_deref(),
            palette,
            id.with(("row", index)),
        );
        if row.hovered() {
            attention.hovered = Some(entry);
        }
        if row.has_focus() {
            attention.focused = Some(entry);
            focused_at = Some(index);
        }
        if row.clicked() {
            pressed = Some(entry);
            // A finger leaves no pointer behind and a screen reader's click no focus: the row
            // keeps its buttons by having the focus.
            row.request_focus();
        }
        if selectable && row.clicked() {
            picked = Some(entry);
        }
        // The right-click on the group is the shortcut for "Choose automatically" (§7.2), with
        // a tip that says so while there is an explicit choice to give back.
        if row.secondary_clicked() && explicit {
            reset = true;
        }
        if explicit && !state.settings.hide_help_tooltips {
            row = row.on_hover_text(tr(RIGHT_CLICK_TIP));
        }
        let _ = row;
    }
    if let Some(entry) = picked {
        if entry == Entry::Apo && modes_pane.reason(entry) == Some(Reason::ApoNotSetUp) {
            // Picking entry 1 while not set up starts the set-up confirmation (rev 4 R4-D42);
            // the saved choice becomes `apo` once the helper succeeds.
            response.push(SettingsAction::ApoSetUp);
        } else {
            // Choosing what already runs by choice changes nothing; choosing what runs by `auto`
            // makes it the user's own choice.
            let mode = entry.mode();
            if *chosen != mode {
                response.push(SettingsAction::SetAudioMode(mode));
            }
        }
    } else if reset {
        response.push(SettingsAction::SetAudioMode(AudioMode::Auto));
    }

    // What the panel and the buttons are about: the row the pointer is on or the keyboard has,
    // and after it the row last looked at ([`Look`]), for as long as the pointer or the focus
    // stays in the selector — so that the buttons of an entry that is not the selected one can be
    // reached from its row. Else the selected entry's, or that of a chosen APO that waits for its
    // action.
    let group = Rect::from_min_max(rects.heading.min, rects.buttons.max);
    let pointer_inside = ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pos| group.contains(pos));
    let mut focus_inside = attention.focused.is_some();
    let keys = Keyboard::follow(ui, id.with("keyboard"), focused_at, pressed.is_some());
    (attention.hovered, attention.focused) =
        keys.settle(ui, attention.hovered, attention.focused, pointer_inside);
    let remembered_id = id.with("looked-at");
    let remembered: Option<Entry> = ui
        .data(|data| data.get_temp::<Option<Entry>>(remembered_id))
        .flatten();
    let looked_at = attention.of().or(remembered);
    let shown = modes_pane.panel_entry(chosen, looked_at);

    // The status line, and under it the link that gives the choice back to `auto`.
    if let Some(status) = modes_pane.status_line(chosen, looked_at) {
        draw_fitted(
            ui.painter(),
            &status,
            small_font(),
            palette.color(FxColor::DefaultText),
            rects.status,
            Align2::LEFT_CENTER,
        );
    }
    if explicit {
        let link = link_in(
            ui,
            rects.auto,
            &tr(CHOOSE_AUTOMATICALLY),
            small_font(),
            palette,
            Align2::LEFT_CENTER,
            id.with("auto"),
        );
        focus_inside |= link.has_focus();
        if link.clicked() {
            response.push(SettingsAction::SetAudioMode(AudioMode::Auto));
        }
    }

    // The seven lines of the panel.
    let column = caption_column(ui.ctx());
    for (line, rect) in Line::ALL.into_iter().zip(rects.details) {
        draw_fitted(
            ui.painter(),
            &line.caption(),
            small_font(),
            palette.color(FxColor::HintText),
            caption_rect(rect, column),
            Align2::LEFT_CENTER,
        );
        draw_fitted(
            ui.painter(),
            &modes::value(shown, line, modes_pane.microphone_cables()),
            small_font(),
            palette.color(FxColor::DefaultText),
            value_rect(rect, column),
            Align2::LEFT_CENTER,
        );
    }

    // The buttons: "Details…" on every entry, its primary action where it has one, and entry 1's
    // secondary «Удалить APO…» while anything is registered or pending.
    let link = modes_pane.action(shown, state.cable_missing);
    let primary = modes_pane.primary_action(shown);
    let action_label = link
        .as_ref()
        .map(NoticeLink::label)
        .or_else(|| primary.map(ApoPrimary::label))
        .or_else(|| modes_pane.options_label(shown));
    let apo_remove = modes_pane.remove_available(shown);
    let driver_remove = modes_pane.remove_driver_available(shown);
    let remove_label = if apo_remove {
        Some(tr(APO_REMOVE))
    } else if driver_remove {
        Some(tr(REMOVE_DRIVER_BUTTON))
    } else {
        None
    };
    let (details_rect, action_rect, remove_rect) = button_rects_with(
        ui.ctx(),
        rects.buttons,
        action_label.as_deref(),
        remove_label.as_deref(),
    );
    let details = TextButton::new(&tr(DETAILS)).show(ui, details_rect, palette, id.with("details"));
    focus_inside |= details.has_focus();
    if details.clicked() {
        response.push(SettingsAction::ShowModeDetails(shown));
    }
    if let (Some(link), Some(label), Some(rect)) = (link, action_label.as_deref(), action_rect) {
        let disabled = link == NoticeLink::InstallDriver && modes_pane.driver_busy;
        let button =
            TextButton::new(label)
                .enabled(!disabled)
                .show(ui, rect, palette, id.with("action"));
        focus_inside |= button.has_focus();
        if button.clicked()
            && !disabled
            && let Some(action) = link_action(link.clone())
        {
            response.push(action);
        }
        if !state.settings.hide_help_tooltips {
            if disabled {
                let _ = button.on_hover_text(tr(APO_BUSY_TIP));
            } else if let Some(note) = link.note() {
                let _ = button.on_hover_text(note);
            }
        }
    } else if let (Some(primary), Some(label), Some(rect)) =
        (primary, action_label.as_deref(), action_rect)
    {
        let disabled = modes_pane.primary_disabled(primary);
        let button =
            TextButton::new(label)
                .enabled(!disabled)
                .show(ui, rect, palette, id.with("action"));
        focus_inside |= button.has_focus();
        if button.clicked() && !disabled {
            response.push(match primary {
                ApoPrimary::SetUp => SettingsAction::ApoSetUp,
                ApoPrimary::Restore | ApoPrimary::StartNow => SettingsAction::ApoRepair,
            });
        }
        if !state.settings.hide_help_tooltips
            && let Some(tip) = modes_pane.primary_tip(primary)
        {
            let _ = button.on_hover_text(tip);
        }
    } else if let (Some(label), Some(rect)) = (action_label.as_deref(), action_rect) {
        let button = TextButton::new(label).show(ui, rect, palette, id.with("options"));
        focus_inside |= button.has_focus();
        if button.clicked() {
            response.push(SettingsAction::OpenEffectSetup(Side::Output));
        }
    }
    if let (Some(label), Some(rect)) = (remove_label.as_deref(), remove_rect) {
        let driver = shown == Entry::FxsoundCrossfx;
        let disabled = if driver {
            modes_pane.driver_busy
        } else {
            modes_pane.remove_disabled()
        };
        let button =
            TextButton::new(label)
                .enabled(!disabled)
                .show(ui, rect, palette, id.with("remove"));
        focus_inside |= button.has_focus();
        if button.clicked() && !disabled {
            response.push(if driver {
                SettingsAction::RemoveDriver
            } else {
                SettingsAction::ApoRemove
            });
        }
        if !state.settings.hide_help_tooltips {
            if driver {
                let tip = if disabled {
                    tr(APO_BUSY_TIP)
                } else {
                    tr(REMOVE_DRIVER_NOTE)
                };
                let _ = button.on_hover_text(tip);
            } else if disabled && let Some(tip) = modes_pane.primary_tip(ApoPrimary::SetUp) {
                let _ = button.on_hover_text(tip);
            }
        }
    }

    // The row looked at is kept while the pointer or the focus is in the selector, and let go
    // of when both have left it.
    let next = Look {
        hovered: attention.hovered,
        focused: attention.focused,
        pressed,
        remembered,
        holds: !keys.up
            && modes_pane
                .primary_action(modes_pane.panel_entry(chosen, None))
                .is_some(),
        inside: pointer_inside || focus_inside,
    }
    .next(ui, |entry| {
        modes_pane.action(entry, state.cable_missing).is_some()
            || modes_pane.primary_action(entry).is_some()
            || modes_pane.options_label(entry).is_some()
            || modes_pane.remove_available(entry)
            || modes_pane.remove_driver_available(entry)
    });
    if next != remembered {
        ui.data_mut(|data| data.insert_temp(remembered_id, next));
        ui.ctx().request_repaint();
    }
}

/// Draw the Audio output / Audio input tabs in the 24-pt heading row (1.2.1). A click or
/// Enter/Space activates a tab; Left/Right on a focused tab switches tabs.
fn draw_audio_tabs(
    ui: &mut Ui,
    rects: ModeRects,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let active = state.experimental_audio_tab;
    let tabs = [
        (AudioTab::Output, rects.output_tab, tr(AUDIO_OUTPUT_HEADING)),
        (AudioTab::Input, rects.input_tab, tr(AUDIO_INPUT_HEADING)),
    ];
    let mut focus_on_tab = false;
    for (tab, rect, label) in tabs {
        let selected = tab == active;
        let response_row = ui.interact(
            rect,
            id.with(("tab", tab == AudioTab::Input)),
            Sense::click(),
        );
        response_row.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, &label)
        });
        if response_row.has_focus() {
            focus_on_tab = true;
        }
        let colour = if selected {
            palette.color(FxColor::HighlightedText)
        } else {
            palette.color(FxColor::DefaultText)
        };
        if selected {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(4),
                palette.color_alpha(FxColor::HighlightedFill, 0.35),
            );
        } else if response_row.hovered() {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(4),
                palette.color_alpha(FxColor::DefaultFill, 0.5),
            );
        }
        if response_row.has_focus() {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.5, palette.color(FxColor::SelectedRowOutline)),
                StrokeKind::Inside,
            );
        }
        draw_fitted(
            ui.painter(),
            &label,
            normal_font(),
            colour,
            rect.shrink2(vec2(8.0, 0.0)),
            Align2::CENTER_CENTER,
        );
        if response_row.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if response_row.clicked() && tab != active {
            response.push(SettingsAction::SetAudioTab(tab));
        }
    }
    if focus_on_tab {
        let left =
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
        let right =
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
        if left && active != AudioTab::Output {
            response.push(SettingsAction::SetAudioTab(AudioTab::Output));
        }
        if right && active != AudioTab::Input {
            response.push(SettingsAction::SetAudioTab(AudioTab::Input));
        }
    }
}

/// One row of the Audio input selector.
#[allow(clippy::too_many_arguments)]
fn input_row(
    ui: &mut Ui,
    rect: Rect,
    entry: InputEntry,
    selected: bool,
    selectable: bool,
    reason_text: Option<&str>,
    palette: Palette,
    id: Id,
) -> egui::Response {
    let response = ui.interact(rect, id, Sense::click());
    let label = modes::input_entry_label(entry);
    response.widget_info(|| {
        let mut info =
            egui::WidgetInfo::selected(egui::Role::RadioButton, selectable, selected, &label);
        info.hint_text = reason_text.map(str::to_owned);
        info
    });
    let colour = if selectable {
        palette.color(FxColor::HighlightedText)
    } else {
        palette.color(FxColor::HintText)
    };
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(4),
            palette.color_alpha(FxColor::DefaultFill, 0.5),
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.5, palette.color(FxColor::SelectedRowOutline)),
            StrokeKind::Inside,
        );
    }
    paint_radio(ui, rect, selected, colour);
    draw_fitted(
        ui.painter(),
        &label,
        normal_font(),
        colour,
        row_label_rect(rect),
        Align2::LEFT_CENTER,
    );
    if selectable && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response
}

/// Draw the Audio input tab (1.2.1).
fn draw_input_pane(
    ui: &mut Ui,
    rects: ModeRects,
    state: &SettingsState,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let chosen = &state.settings.audio_input_mode;
    let modes_pane = &state.modes;
    let selected = modes_pane.input_selected(chosen);
    let explicit = chosen.chosen().entry_input().is_some();
    let mut hovered: Option<InputEntry> = None;
    let mut focused: Option<InputEntry> = None;
    let mut focused_at = None;
    let mut pressed = None;
    let mut picked = None;
    let mut reset = false;
    for (index, entry) in InputEntry::ALL.into_iter().enumerate() {
        let reason = modes_pane.input_reason(entry);
        let reason_text = reason.map(modes::input_reason_label);
        let selectable = modes_pane.input_selectable(entry);
        let mut row = input_row(
            ui,
            rects.input_rows[index],
            entry,
            selected == Some(entry),
            selectable,
            reason_text.as_deref(),
            palette,
            id.with(("row", index)),
        );
        if row.hovered() {
            hovered = Some(entry);
        }
        if row.has_focus() {
            focused = Some(entry);
            focused_at = Some(index);
        }
        if row.clicked() {
            pressed = Some(entry);
            row.request_focus();
        }
        if selectable && row.clicked() {
            picked = Some(entry);
        }
        if row.secondary_clicked() && explicit {
            reset = true;
        }
        if explicit && !state.settings.hide_help_tooltips {
            row = row.on_hover_text(tr(RIGHT_CLICK_TIP));
        }
        let _ = row;
    }
    if let Some(entry) = picked {
        match entry {
            InputEntry::Cable => {
                if *chosen != AudioInputMode::Cable {
                    response.push(SettingsAction::SetAudioInputMode(AudioInputMode::Cable));
                }
            }
            InputEntry::Apo => {
                let off = !state.settings.input_enabled;
                let not_set_up = modes_pane.input_reason(InputEntry::Apo)
                    == Some(crossfx_core::audio_mode::InputReason::NotSetUp)
                    || modes_pane.input_primary_action() == Some(ApoPrimary::SetUp);
                let known = modes_pane.former_port && not_set_up;
                if modes_pane.input_needs_consent() && !off {
                    response.push(SettingsAction::OpenEffectSetup(Side::Microphone));
                } else if off {
                    if *chosen != AudioInputMode::Apo {
                        response.push(SettingsAction::SetAudioInputMode(AudioInputMode::Apo));
                    }
                } else if known {
                    response.push(SettingsAction::OpenEffectSetup(Side::Microphone));
                } else if not_set_up {
                    response.push(SettingsAction::InputApoSetUp);
                } else if *chosen != AudioInputMode::Apo {
                    response.push(SettingsAction::SetAudioInputMode(AudioInputMode::Apo));
                }
            }
        }
    } else if reset {
        response.push(SettingsAction::SetAudioInputMode(AudioInputMode::Auto));
    }

    let group = Rect::from_min_max(rects.heading.min, rects.buttons.max);
    let pointer_inside = ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pos| group.contains(pos));
    let mut focus_inside = focused.is_some();
    let keys = Keyboard::follow(ui, id.with("keyboard"), focused_at, pressed.is_some());
    let (hovered, focused) = keys.settle(ui, hovered, focused, pointer_inside);
    let remembered_id = id.with("looked-at");
    let remembered: Option<InputEntry> = ui
        .data(|data| data.get_temp::<Option<InputEntry>>(remembered_id))
        .flatten();
    let looked_at = hovered.or(focused).or(remembered);
    let shown = modes_pane.input_panel_entry(chosen, looked_at);

    if let Some(status) = modes_pane.input_status_line(chosen, looked_at) {
        draw_fitted(
            ui.painter(),
            &status,
            small_font(),
            palette.color(FxColor::DefaultText),
            rects.status,
            Align2::LEFT_CENTER,
        );
    }
    if explicit {
        let link = link_in(
            ui,
            rects.auto,
            &tr(CHOOSE_AUTOMATICALLY),
            small_font(),
            palette,
            Align2::LEFT_CENTER,
            id.with("auto"),
        );
        focus_inside |= link.has_focus();
        if link.clicked() {
            response.push(SettingsAction::SetAudioInputMode(AudioInputMode::Auto));
        }
    }
    if !state.settings.input_enabled {
        draw_fitted(
            ui.painter(),
            &tr("Microphone processing is off"),
            small_font(),
            palette.color(FxColor::HintText),
            rects.input_note,
            Align2::LEFT_CENTER,
        );
    } else if let Some(verdict) = modes_pane.microphone_verdict() {
        let [first, second, third] = verdict_lines(rects.input_note);
        let said = [Some(&verdict.text), verdict.why.as_ref()];
        for (text, line) in said.into_iter().zip([first, second]) {
            if let Some(text) = text {
                draw_fitted(
                    ui.painter(),
                    text,
                    small_font(),
                    palette.color(FxColor::DefaultText),
                    line,
                    Align2::LEFT_CENTER,
                );
            }
        }
        // A long name or reason is cut in its line; here it is whole.
        let said = Rect::from_min_max(first.min, second.max);
        ui.interact(said, id.with("microphone-verdict"), Sense::hover())
            .on_hover_text(verdict.line());
        if verdict.unfit {
            focus_inside |= other_microphones_line(
                ui,
                third,
                modes_pane,
                state.cable_missing,
                palette,
                id.with("other-microphones"),
                response,
            );
        }
    }

    let column = caption_column(ui.ctx());
    for (line, rect) in InputLine::ALL.into_iter().zip(rects.details) {
        draw_fitted(
            ui.painter(),
            &line.caption(),
            small_font(),
            palette.color(FxColor::HintText),
            caption_rect(rect, column),
            Align2::LEFT_CENTER,
        );
        draw_fitted(
            ui.painter(),
            &modes::input_value(shown, line),
            small_font(),
            palette.color(FxColor::DefaultText),
            value_rect(rect, column),
            Align2::LEFT_CENTER,
        );
    }

    let link = modes_pane.input_action(shown, state.cable_missing);
    let primary = modes_pane.input_primary_action();
    let options = (shown == InputEntry::Apo && primary.is_none())
        .then(|| modes_pane.input_options_label())
        .flatten();
    let action_label = link
        .as_ref()
        .map(NoticeLink::label)
        .or_else(|| primary.map(ApoPrimary::label))
        .or(options);
    let remove = modes_pane.input_remove_available();
    let remove_label = remove.then(|| tr(APO_REMOVE));
    let (details_rect, action_rect, remove_rect) = button_rects_with(
        ui.ctx(),
        rects.buttons,
        action_label.as_deref(),
        remove_label.as_deref(),
    );
    let details = TextButton::new(&tr(DETAILS)).show(ui, details_rect, palette, id.with("details"));
    focus_inside |= details.has_focus();
    if details.clicked() {
        response.push(SettingsAction::ShowInputDetails(shown));
    }
    if let (Some(link), Some(label), Some(rect)) = (link, action_label.as_deref(), action_rect) {
        let button = TextButton::new(label).enabled(!modes_pane.apo_busy).show(
            ui,
            rect,
            palette,
            id.with("action"),
        );
        focus_inside |= button.has_focus();
        if button.clicked()
            && !modes_pane.apo_busy
            && let Some(action) = link_action(link)
        {
            response.push(action);
        }
    } else if let (Some(primary), Some(label), Some(rect)) =
        (primary, action_label.as_deref(), action_rect)
    {
        let disabled = modes_pane.primary_disabled(primary) || !state.settings.input_enabled;
        let button =
            TextButton::new(label)
                .enabled(!disabled)
                .show(ui, rect, palette, id.with("action"));
        focus_inside |= button.has_focus();
        if button.clicked() && !disabled {
            response.push(match primary {
                ApoPrimary::SetUp => SettingsAction::InputApoSetUp,
                ApoPrimary::Restore | ApoPrimary::StartNow => SettingsAction::InputApoRepair,
            });
        }
        if !state.settings.hide_help_tooltips {
            if !state.settings.input_enabled {
                let _ = button.on_hover_text(tr("Microphone processing is off"));
            } else if let Some(tip) = modes_pane.primary_tip(primary) {
                let _ = button.on_hover_text(tip);
            }
        }
    } else if let (Some(label), Some(rect)) = (action_label.as_deref(), action_rect) {
        let enabled = state.settings.input_enabled;
        let button =
            TextButton::new(label)
                .enabled(enabled)
                .show(ui, rect, palette, id.with("options"));
        focus_inside |= button.has_focus();
        if button.clicked() && enabled {
            response.push(SettingsAction::OpenEffectSetup(Side::Microphone));
        }
        if !state.settings.hide_help_tooltips && !enabled {
            let _ = button.on_hover_text(tr("Microphone processing is off"));
        }
    }
    if let (Some(label), Some(rect)) = (remove_label.as_deref(), remove_rect) {
        let disabled = modes_pane.remove_disabled();
        let button =
            TextButton::new(label)
                .enabled(!disabled)
                .show(ui, rect, palette, id.with("remove"));
        focus_inside |= button.has_focus();
        if button.clicked() && !disabled {
            response.push(SettingsAction::InputApoRemove);
        }
        if !state.settings.hide_help_tooltips && disabled {
            let _ = button.on_hover_text(tr(APO_BUSY_TIP));
        }
    }

    let next = Look {
        hovered,
        focused,
        pressed,
        remembered,
        // Only for the APO chosen by the user: where `auto` merely would use it, the cable's
        // "Get VB-CABLE" is as much an answer.
        holds: !keys.up
            && chosen.chosen() == AudioInputMode::Apo
            && modes_pane.input_panel_entry(chosen, None) == InputEntry::Apo
            && modes_pane.input_primary_action().is_some(),
        inside: pointer_inside || focus_inside,
    }
    .next(ui, |entry| {
        modes_pane
            .input_action(entry, state.cable_missing)
            .is_some()
            || (entry == InputEntry::Apo
                && (modes_pane.input_primary_action().is_some()
                    || modes_pane.input_options_label().is_some()))
    });
    if next != remembered {
        ui.data_mut(|data| data.insert_temp(remembered_id, next));
        ui.ctx().request_repaint();
    }
}

/// The three lines of the note area: the word on the selected microphone, why, and the others.
#[must_use]
pub fn verdict_lines(note: Rect) -> [Rect; 3] {
    let height = note.height() / 3.0;
    std::array::from_fn(|index| {
        Rect::from_min_size(
            pos2(note.left(), note.top() + index as f32 * height),
            vec2(note.width(), height),
        )
    })
}

/// How many microphones [`other_microphones_line`] names: more would each be cut to a few letters.
/// The rest are in the microphones' lists, where the ones that do not suit are marked.
pub const OTHER_MICROPHONES: usize = 3;

/// The microphones the APO can be used on in place of the selected one, each a link that chooses
/// it; without any, that there is none and the virtual cable that works with all of them. Returns
/// whether a link has the keyboard focus.
pub(super) fn other_microphones_line(
    ui: &mut Ui,
    line: Rect,
    modes_pane: &ModesPane,
    cable_missing: bool,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) -> bool {
    let others = modes_pane.other_microphones();
    let hint = palette.color(FxColor::HintText);
    if others.is_empty() {
        let mut room = line;
        let mut focused = false;
        if cable_missing {
            let label = tr(GET_VB_CABLE);
            let width = small_width(ui.ctx(), &label).min(line.width() / 2.0);
            let rect = Rect::from_min_max(pos2(line.right() - width, line.top()), line.max);
            room.max.x = rect.left() - geometry::BUTTON_GAP;
            let link = link_in(
                ui,
                rect,
                &label,
                small_font(),
                palette,
                Align2::RIGHT_CENTER,
                id.with("vb-cable"),
            );
            focused = link.has_focus();
            if link.clicked() {
                response.push(SettingsAction::GetVbCable);
            }
        }
        draw_fitted(
            ui.painter(),
            &tr(NO_OTHER_MICROPHONE),
            small_font(),
            hint,
            room,
            Align2::LEFT_CENTER,
        );
        return focused;
    }
    let caption = tr(CHOOSE_ANOTHER_MICROPHONE);
    let width = small_width(ui.ctx(), &caption).min(line.width() / 2.0);
    let caption_rect = Rect::from_min_size(line.min, vec2(width, line.height()));
    draw_fitted(
        ui.painter(),
        &caption,
        small_font(),
        hint,
        caption_rect,
        Align2::LEFT_CENTER,
    );
    let mut left = caption_rect.right() + geometry::BUTTON_GAP;
    let shown = others.len().min(OTHER_MICROPHONES);
    let needs: Vec<f32> = others[..shown]
        .iter()
        .map(|microphone| small_width(ui.ctx(), &microphone.name).ceil())
        .collect();
    let mut focused = false;
    for (index, microphone) in others.into_iter().take(shown).enumerate() {
        // The room is shared alike, and a name takes what the shorter ones after it leave.
        let after = &needs[index + 1..];
        let room = line.right() - left - geometry::BUTTON_GAP * after.len() as f32;
        let share = (room / (after.len() + 1) as f32).max(0.0);
        let taken: f32 = after.iter().map(|need| need.min(share)).sum();
        let width = needs[index].min((room - taken).max(0.0));
        let rect = Rect::from_min_size(pos2(left, line.top()), vec2(width, line.height()));
        let link = link_in(
            ui,
            rect,
            &microphone.name,
            small_font(),
            palette,
            Align2::LEFT_CENTER,
            id.with(&microphone.endpoint),
        );
        focused |= link.has_focus();
        let link = link.on_hover_text(match &microphone.obstacle {
            Some(obstacle) => format!("{}\n{}", microphone.name, modes::obstacle_text(obstacle)),
            None => microphone.name.clone(),
        });
        if link.clicked() {
            response.push(SettingsAction::PickMicrophone(microphone.endpoint.clone()));
        }
        left = rect.right() + geometry::BUTTON_GAP;
    }
    focused
}

/// What a click on an action button does: VB-CABLE's page has an action of its own, the other
/// buttons open the page the link names. `None` for a link with no page, which is a notice's own
/// ("Try again", "Step aside"): no selector button is one.
#[must_use]
pub fn link_action(link: NoticeLink) -> Option<SettingsAction> {
    match link {
        NoticeLink::VbCable => Some(SettingsAction::GetVbCable),
        NoticeLink::InstallDriver => Some(SettingsAction::InstallDriver),
        other => other
            .url()
            .map(|url| SettingsAction::OpenUrl(url.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AssetCache;
    use crate::dialogs::settings::{NavIcons, SettingsDialog, SettingsTab, WINDOW_SIZE};
    use crossfx_core::audio_mode::{
        ApoFacts, CrossfxDriverFacts, DriverState, Edition, ModeFacts, resolve,
    };
    use crossfx_core::i18n;
    use crossfx_core::{AudioInputMode, Platform, Settings, ThemeMode};
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, Shape};

    /// Windows' Experimental pane in the state `chosen`, resolved on `facts`.
    fn state(chosen: AudioMode, facts: Option<ModeFacts>) -> SettingsState {
        let mut state = SettingsState {
            tab: SettingsTab::Experimental,
            platform: Platform::WINDOWS,
            ..SettingsState::new(Settings::default())
        };
        state.modes = ModesPane {
            resolution: facts.map(|facts| resolve(&chosen, &facts)),
            halt: None,
            ..ModesPane::default()
        };
        state.settings.audio_mode = chosen;
        state
    }

    /// The facts of a PC with a cable (or not), CrossFX's driver working (or not installed), and
    /// no other program's driver.
    fn facts(cable: bool, driver: bool) -> ModeFacts {
        ModeFacts {
            apo: ApoFacts {
                shipped: true,
                windows_11: true,
                installed: true,
                eligible_endpoints: 1,
                default_on: true,
                ..ApoFacts::default()
            },
            crossfx_driver: CrossfxDriverFacts {
                devnode: driver.then_some(DriverState::Working),
                edition: Edition::Setup,
                bundled: true,
                ..CrossfxDriverFacts::default()
            },
            cable,
            ..ModeFacts::default()
        }
    }

    fn outer() -> Rect {
        Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE)
    }

    fn pane() -> Rect {
        crate::dialogs::settings::pane_rect(crate::dialogs::content_rect(outer()))
    }

    /// The id of row `index`, as `show` makes it.
    fn row_id(index: usize) -> Id {
        Id::unique("fx_settings_dialog")
            .with("audio-modes")
            .with(("row", index))
    }

    /// What one frame drew and reported.
    struct Frame {
        actions: Vec<SettingsAction>,
        texts: Vec<String>,
        /// Whether the Escape key press was still there for the window to see after the dialog.
        escape_left: bool,
    }

    struct Harness {
        ctx: egui::Context,
        assets: AssetCache,
        icons: NavIcons,
        palette: Palette,
    }

    impl Harness {
        fn new() -> Self {
            let ctx = egui::Context::default();
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            // Fonts exist from the first frame on.
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .drop_without_applying_deltas();
            Self {
                ctx,
                assets: AssetCache::new(),
                icons: NavIcons::new(),
                palette: Palette::new(ThemeMode::Dark),
            }
        }

        fn frame(&mut self, state: &SettingsState, events: Vec<Event>) -> Frame {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE)),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut escape_left = false;
            let mut output = self.ctx.run_ui(input, |ui| {
                let shown = SettingsDialog::new(state).show(
                    ui,
                    outer(),
                    self.palette,
                    &mut self.assets,
                    &mut self.icons,
                );
                actions.extend(shown.actions);
                escape_left = ui.input(|input| input.key_pressed(Key::Escape));
            });
            let texts = std::mem::take(&mut output.shapes)
                .into_iter()
                .filter_map(|clipped| match clipped.shape {
                    Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            Frame {
                actions,
                texts,
                escape_left,
            }
        }

        /// Move the pointer to `pos` and settle there.
        fn point(&mut self, state: &SettingsState, pos: Pos2) -> Frame {
            self.frame(state, vec![Event::PointerMoved(pos)]);
            self.frame(state, vec![])
        }

        /// Move the pointer to `pos` and let it lie there, as one does to read a row's panel.
        fn rest(&mut self, state: &SettingsState, pos: Pos2) -> Frame {
            self.point(state, pos);
            for _ in 0..15 {
                self.frame(state, vec![]);
            }
            self.frame(state, vec![])
        }

        /// A click of `button` at `pos`: the pointer arrives, presses, lets go. Everything the
        /// frames reported, in order.
        fn click(
            &mut self,
            state: &SettingsState,
            pos: Pos2,
            button: PointerButton,
        ) -> Vec<SettingsAction> {
            let press = |pressed| Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let mut all = Vec::new();
            for events in [
                vec![Event::PointerMoved(pos)],
                vec![Event::PointerMoved(pos), press(true)],
                vec![press(false)],
                vec![],
            ] {
                all.extend(self.frame(state, events).actions);
            }
            all
        }

        fn key(&mut self, state: &SettingsState, key: Key) -> Vec<SettingsAction> {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            let mut all = self.frame(state, vec![event(true)]).actions;
            all.extend(self.frame(state, vec![event(false)]).actions);
            all
        }

        fn focus(&mut self, state: &SettingsState, id: Id) {
            self.frame(state, vec![]);
            self.ctx.memory_mut(|memory| memory.request_focus(id));
            self.frame(state, vec![]);
        }
    }

    fn chose(actions: &[SettingsAction]) -> Vec<AudioMode> {
        actions
            .iter()
            .filter_map(|action| match action {
                SettingsAction::SetAudioMode(mode) => Some(mode.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_selector_keeps_to_its_budget_of_312_points_from_y_195_to_y_507() {
        use geometry::*;
        assert!((TOTAL - 312.0).abs() < 1e-4, "{TOTAL}");
        let pane = pane();
        let rects = rects(pane);
        assert!((rects.heading.top() - (pane.top() + 195.0)).abs() < 1e-4);
        assert!((rects.buttons.bottom() - (pane.top() + 507.0)).abs() < 1e-4);
        // Inside the pane's 510, with nothing left over from the lines above it.
        assert!(rects.buttons.bottom() <= pane.top() + CONTENT_HEIGHT);
        // The four rows follow the heading, one status line the rows, the link its own line
        // under it, the seven lines the link and the buttons the lines.
        assert!((rects.rows[0].top() - rects.heading.bottom()).abs() < 1e-4);
        for pair in rects.rows.windows(2) {
            assert!((pair[1].top() - pair[0].bottom()).abs() < 1e-4);
        }
        assert!((rects.status.top() - rects.rows[3].bottom()).abs() < 1e-4);
        assert!((rects.auto.top() - rects.status.bottom()).abs() < 1e-4);
        assert!((rects.details[0].top() - rects.auto.bottom()).abs() < 1e-4);
        assert!((rects.buttons.top() - rects.details[6].bottom()).abs() < 1e-4);
        assert_eq!(rects.details.len(), 7);
    }

    /// The Windows pane is 510 points of content; the selector's budget ends three points above
    /// the bottom of it.
    const CONTENT_HEIGHT: f32 = 510.0;

    #[test]
    fn the_selector_is_drawn_on_windows_and_not_on_linux() {
        let mut harness = Harness::new();
        let windows = state(AudioMode::Auto, Some(facts(true, false)));
        let texts = harness.frame(&windows, vec![]).texts;
        for text in [
            "Audio output",
            "Audio input",
            "APO",
            "Virtual cable",
            "Details…",
        ] {
            assert!(texts.iter().any(|t| t == text), "{text:?} in {texts:?}");
        }
        let mut linux = state(AudioMode::Auto, Some(facts(true, false)));
        linux.platform = Platform::LINUX;
        let texts = harness.frame(&linux, vec![]).texts;
        assert!(
            !texts
                .iter()
                .any(|t| t == "Audio output" || t == "Audio input" || t == "Details…"),
            "{texts:?}"
        );
    }

    #[test]
    fn a_row_chooses_its_entry_where_it_can_run_and_the_apo_row_starts_set_up() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        // A cable and no driver: the cable can be chosen; APO (not set up yet) starts its
        // set-up confirmation, and both driver rows cannot be chosen.
        let no_driver = state(AudioMode::Auto, Some(facts(true, false)));
        let at = |index: usize| rects.rows[index].center();
        assert_eq!(
            chose(&harness.click(&no_driver, at(1), PointerButton::Primary)),
            [AudioMode::Cable]
        );
        assert_eq!(
            harness.click(&no_driver, at(0), PointerButton::Primary),
            [SettingsAction::ApoSetUp],
            "APO not set up opens the set-up action"
        );
        for (index, what) in [(2, "entry 3, not installed"), (3, "entry 4, none")] {
            assert!(
                chose(&harness.click(&no_driver, at(index), PointerButton::Primary)).is_empty(),
                "{what} was chosen"
            );
        }
        // With CrossFX's driver working, its row can be chosen too.
        let driver = state(AudioMode::Auto, Some(facts(true, true)));
        assert_eq!(
            chose(&harness.click(&driver, at(2), PointerButton::Primary)),
            [AudioMode::FxsoundCrossfx]
        );
        assert_eq!(
            harness.click(&driver, at(0), PointerButton::Primary),
            [SettingsAction::ApoSetUp]
        );
        // Entry 2 is always there to be chosen: with no cable the choice is kept, and the
        // status line says why it cannot run.
        let no_cable = state(AudioMode::Auto, Some(facts(false, false)));
        assert_eq!(
            chose(&harness.click(&no_cable, at(1), PointerButton::Primary)),
            [AudioMode::Cable]
        );
    }

    #[test]
    fn space_and_enter_choose_the_focused_row_and_apo_not_set_up_opens_set_up() {
        let mut harness = Harness::new();
        let state = state(AudioMode::Auto, Some(facts(true, false)));
        harness.focus(&state, row_id(1));
        assert_eq!(
            chose(&harness.key(&state, Key::Enter)),
            [AudioMode::Cable],
            "Enter on the cable"
        );
        harness.focus(&state, row_id(0));
        assert_eq!(
            harness.key(&state, Key::Space),
            [SettingsAction::ApoSetUp],
            "Space on APO"
        );
        assert_eq!(
            harness.key(&state, Key::Enter),
            [SettingsAction::ApoSetUp],
            "Enter on APO"
        );
    }

    #[test]
    fn choosing_what_is_already_chosen_changes_nothing_and_pinning_what_auto_runs_does() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let cable = rects.rows[1].center();
        // The cable is the user's choice already.
        let chosen = state(AudioMode::Cable, Some(facts(true, false)));
        assert!(chose(&harness.click(&chosen, cable, PointerButton::Primary)).is_empty());
        // `auto` runs the cable: choosing it makes it the user's own.
        let auto = state(AudioMode::Auto, Some(facts(true, false)));
        assert_eq!(
            chose(&harness.click(&auto, cable, PointerButton::Primary)),
            [AudioMode::Cable]
        );
    }

    #[test]
    fn a_right_click_and_the_link_give_an_explicit_choice_back_to_auto() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let chosen = state(AudioMode::Cable, Some(facts(true, true)));
        for (what, pos) in [
            ("the cable's row", rects.rows[1].center()),
            ("the APO row", rects.rows[0].center()),
            ("entry 3's row", rects.rows[2].center()),
        ] {
            assert_eq!(
                chose(&harness.click(&chosen, pos, PointerButton::Secondary)),
                [AudioMode::Auto],
                "a right-click on {what}"
            );
        }
        // The link is on its own line, under the status line.
        let link = Rect::from_min_size(rects.auto.min, vec2(40.0, rects.auto.height())).center();
        assert_eq!(
            chose(&harness.click(&chosen, link, PointerButton::Primary)),
            [AudioMode::Auto]
        );
        // With `auto` there is nothing to give back: no link, and the right-click does nothing.
        let auto = state(AudioMode::Auto, Some(facts(true, true)));
        assert!(chose(&harness.click(&auto, link, PointerButton::Primary)).is_empty());
        assert!(
            chose(&harness.click(&auto, rects.rows[1].center(), PointerButton::Secondary))
                .is_empty()
        );
        let texts = harness.frame(&auto, vec![]).texts;
        assert!(
            !texts.iter().any(|t| t == "Choose automatically"),
            "{texts:?}"
        );
        let texts = harness.frame(&chosen, vec![]).texts;
        assert!(
            texts.iter().any(|t| t == "Choose automatically"),
            "{texts:?}"
        );
    }

    #[test]
    fn the_status_line_and_the_panel_follow_the_pointer_and_stay_for_the_buttons() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let state = state(AudioMode::Auto, Some(facts(true, false)));
        // At rest: the cable runs by `auto`.
        let texts = harness.frame(&state, vec![]).texts;
        assert!(
            texts.iter().any(|t| t == "Chosen automatically"),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "A virtual cable, e.g. VB-CABLE"),
            "{texts:?}"
        );
        // On the APO row: its reason and its panel.
        let texts = harness.rest(&state, rects.rows[0].center()).texts;
        assert!(texts.iter().any(|t| t == "Not set up yet"), "{texts:?}");
        assert!(
            texts.iter().any(|t| t == "CrossFX's setup.exe or .msi"),
            "{texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "Chosen automatically"),
            "{texts:?}"
        );
        // On the way to its button the pointer leaves the row, and the panel stays.
        let texts = harness.point(&state, rects.details[3].center()).texts;
        assert!(
            texts.iter().any(|t| t == "CrossFX's setup.exe or .msi"),
            "{texts:?}"
        );
        // Out of the selector altogether, and it is the selected entry's again.
        let texts = harness
            .point(&state, pos2(pane().left() + 40.0, pane().top() + 20.0))
            .texts;
        assert!(
            texts.iter().any(|t| t == "Chosen automatically"),
            "{texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "CrossFX's setup.exe or .msi"),
            "{texts:?}"
        );
    }

    #[test]
    fn the_apo_row_takes_the_keyboard_focus_and_shows_its_reason_and_panel() {
        let mut harness = Harness::new();
        let state = state(AudioMode::Auto, Some(facts(true, false)));
        harness.focus(&state, row_id(0));
        let texts = harness.frame(&state, vec![]).texts;
        assert!(texts.iter().any(|t| t == "Not set up yet"), "{texts:?}");
        assert!(
            texts.iter().any(|t| t == "CrossFX's setup.exe or .msi"),
            "{texts:?}"
        );
    }

    #[test]
    fn apo_shows_its_primary_and_remove_buttons_and_respects_the_original_fxsound() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        // Not set up: "Set up…" in the pane, and no "Remove APO…" yet.
        let not_set_up = state(AudioMode::Auto, Some(facts(true, false)));
        harness.rest(&not_set_up, rects.rows[0].center());
        let texts = harness.frame(&not_set_up, vec![]).texts;
        assert!(texts.iter().any(|t| t == "Set up…"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "Remove APO…"), "{texts:?}");
        let (_, action, _) = button_rects_with(&harness.ctx, rects.buttons, Some("Set up…"), None);
        assert_eq!(
            harness.click(
                &not_set_up,
                action.expect("set-up button").center(),
                PointerButton::Primary
            ),
            [SettingsAction::ApoSetUp]
        );
        // Registered and usable: no primary action, "Remove APO…" on the right, and a click on
        // the row chooses APO.
        let mut usable_facts = facts(true, false);
        usable_facts.apo.registered = true;
        let usable = state(AudioMode::Auto, Some(usable_facts));
        harness.rest(&usable, rects.rows[0].center());
        let texts = harness.frame(&usable, vec![]).texts;
        assert!(!texts.iter().any(|t| t == "Set up…"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Remove APO…"), "{texts:?}");
        let (_, _, remove) =
            button_rects_with(&harness.ctx, rects.buttons, None, Some("Remove APO…"));
        assert_eq!(
            harness.click(
                &usable,
                remove.expect("remove button").center(),
                PointerButton::Primary
            ),
            [SettingsAction::ApoRemove]
        );
        assert_eq!(
            chose(&harness.click(&usable, rects.rows[0].center(), PointerButton::Primary)),
            [AudioMode::Apo]
        );
        // Restart pending while the original FxSound runs: "Start now…" disabled, and
        // "Remove APO…" enabled.
        let mut pending_facts = usable_facts;
        pending_facts.apo.restart_pending = true;
        let mut pending = state(AudioMode::Auto, Some(pending_facts));
        pending.modes.original_running = true;
        harness.rest(&pending, rects.rows[0].center());
        let texts = harness.frame(&pending, vec![]).texts;
        assert!(texts.iter().any(|t| t == "Start now…"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Remove APO…"), "{texts:?}");
        let (_, action, _) = button_rects_with(
            &harness.ctx,
            rects.buttons,
            Some("Start now…"),
            Some("Remove APO…"),
        );
        assert!(
            harness
                .click(
                    &pending,
                    action.expect("start now button").center(),
                    PointerButton::Primary
                )
                .is_empty(),
            "disabled while the original runs"
        );
        // Not loaded: "Restore".
        let mut failed_facts = pending_facts;
        failed_facts.apo.restart_pending = false;
        failed_facts.apo.load_failed = true;
        let mut failed = state(AudioMode::Auto, Some(failed_facts));
        failed.modes.original_running = false;
        harness.rest(&failed, rects.rows[0].center());
        let texts = harness.frame(&failed, vec![]).texts;
        assert!(texts.iter().any(|t| t == "Restore"), "{texts:?}");
        let (_, action, _) = button_rects_with(
            &harness.ctx,
            rects.buttons,
            Some("Restore"),
            Some("Remove APO…"),
        );
        assert_eq!(
            harness.click(
                &failed,
                action.expect("restore button").center(),
                PointerButton::Primary
            ),
            [SettingsAction::ApoRepair]
        );
    }

    #[test]
    fn a_pending_output_apo_action_is_reachable_without_hovering_its_row() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let mut pending_facts = facts(true, true);
        pending_facts.apo.restart_pending = true;
        let pending = state(AudioMode::Apo, Some(pending_facts));
        assert_eq!(
            pending.modes.selected(&AudioMode::Apo),
            Some(Entry::FxsoundCrossfx)
        );
        assert_eq!(pending.modes.panel_entry(&AudioMode::Apo, None), Entry::Apo);
        // At rest the panel is APO's and its action button is there.
        let label = ApoPrimary::StartNow.label();
        let frame = harness.frame(&pending, vec![]);
        assert!(frame.texts.iter().any(|t| t == &label), "{:?}", frame.texts);
        let (_, action) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        let action = action.expect("start now button");
        // The pointer passes over the rows below (which remember the last row) and then moves
        // to the button: APO's panel and its "Start now:" button are there again under the
        // pointer, so the click reaches the repair action.
        let _ = harness.point(&pending, rects.rows[3].center());
        let _ = harness.point(&pending, action.center());
        let frame = harness.frame(&pending, vec![]);
        assert!(frame.texts.iter().any(|t| t == &label), "{:?}", frame.texts);
        assert_eq!(
            harness.click(&pending, action.center(), PointerButton::Primary),
            [SettingsAction::ApoRepair]
        );
    }

    #[test]
    fn a_pending_input_apo_action_is_reachable_without_hovering_its_row() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let mut pending_facts = input_facts();
        pending_facts.output_apo = true;
        pending_facts.restart_pending = true;
        let pending = input_state(AudioInputMode::Apo, pending_facts);
        let label = ApoPrimary::StartNow.label();
        let frame = harness.frame(&pending, vec![]);
        assert!(frame.texts.iter().any(|t| t == &label), "{:?}", frame.texts);
        let (_, action) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        let action = action.expect("start now button");
        let _ = harness.point(&pending, rects.input_rows[1].center());
        let _ = harness.point(&pending, action.center());
        let frame = harness.frame(&pending, vec![]);
        assert!(frame.texts.iter().any(|t| t == &label), "{:?}", frame.texts);
        assert_eq!(
            harness.click(&pending, action.center(), PointerButton::Primary),
            [SettingsAction::InputApoRepair]
        );
    }

    /// Presses Tab until the button drawn with `salt` has the focus.
    fn tab_to(harness: &mut Harness, state: &SettingsState, salt: Id) {
        let id = Id::unique("fx_text_button").with(salt);
        for _ in 0..20 {
            if harness.ctx.memory(|memory| memory.focused()) == Some(id) {
                return;
            }
            harness.key(state, Key::Tab);
        }
        panic!("Tab never reached the button");
    }

    #[test]
    fn entry_threes_driver_buttons_are_reached_over_the_row_below_it() {
        let rects = rects(pane());
        let modes_id = Id::unique("fx_settings_dialog").with("audio-modes");
        let mut installable = state(AudioMode::Cable, Some(facts(true, false)));
        installable.modes.driver_install_available = true;
        let mut installed = state(AudioMode::Cable, Some(facts(true, true)));
        installed.modes.driver_remove_available = true;
        // A chosen APO that waits for its restart shows its own button at rest.
        let mut waiting_facts = facts(true, true);
        waiting_facts.apo.restart_pending = true;
        let mut waiting = state(AudioMode::Apo, Some(waiting_facts));
        waiting.modes.driver_remove_available = true;
        for (state, label, name, expected) in [
            (
                &installable,
                "Install driver",
                "action",
                SettingsAction::InstallDriver,
            ),
            (
                &installed,
                "Remove driver",
                "remove",
                SettingsAction::RemoveDriver,
            ),
            (
                &waiting,
                "Remove driver",
                "remove",
                SettingsAction::RemoveDriver,
            ),
        ] {
            let mut harness = Harness::new();
            let ctx = harness.ctx.clone();
            let target = if name == "action" {
                button_rects_with(&ctx, rects.buttons, Some(label), None).1
            } else {
                button_rects_with(&ctx, rects.buttons, None, Some(label)).2
            }
            .expect("the button")
            .center();
            // The pointer rests on row 3 and goes down to the button, over row 4.
            harness.rest(state, rects.rows[2].center());
            for _ in 0..3 {
                harness.point(state, rects.rows[3].center());
            }
            harness.point(state, rects.details[3].center());
            assert_eq!(
                harness.click(state, target, PointerButton::Primary),
                std::slice::from_ref(&expected),
                "{label}: by pointer"
            );
            // Resting on row 4 is looking at it.
            harness.rest(state, rects.rows[3].center());
            let texts = harness.point(state, rects.details[3].center()).texts;
            assert!(!texts.iter().any(|t| t == label), "{texts:?}");
        }
        // The same way with the keyboard.
        for (state, name, expected) in [
            (&installable, "action", SettingsAction::InstallDriver),
            (&installed, "remove", SettingsAction::RemoveDriver),
        ] {
            let mut harness = Harness::new();
            harness.focus(state, row_id(2));
            tab_to(&mut harness, state, modes_id.with(name));
            assert_eq!(harness.key(state, Key::Enter), [expected]);
        }
        // Space on row 4, which has no button, still opens its own Details.
        let mut harness = Harness::new();
        harness.focus(&installable, row_id(2));
        harness.focus(&installable, row_id(3));
        assert!(harness.key(&installable, Key::Space).is_empty());
        tab_to(&mut harness, &installable, modes_id.with("details"));
        assert_eq!(
            harness.key(&installable, Key::Enter),
            [SettingsAction::ShowModeDetails(Entry::FxsoundOther)]
        );
    }

    #[test]
    fn a_chosen_apos_action_stays_for_the_keyboard_over_the_rows_below() {
        let modes_id = Id::unique("fx_settings_dialog").with("audio-modes");
        let mut pending_facts = facts(true, false);
        pending_facts.apo.restart_pending = true;
        let mut pending = state(AudioMode::Apo, Some(pending_facts));
        pending.modes.driver_install_available = true;
        let mut harness = Harness::new();
        harness.focus(&pending, row_id(0));
        tab_to(&mut harness, &pending, modes_id.with("action"));
        assert_eq!(
            harness.key(&pending, Key::Enter),
            [SettingsAction::ApoRepair]
        );
        // Space on row 3, which cannot be chosen, brings its own button.
        harness.focus(&pending, row_id(2));
        assert!(harness.key(&pending, Key::Space).is_empty());
        tab_to(&mut harness, &pending, modes_id.with("action"));
        assert_eq!(
            harness.key(&pending, Key::Enter),
            [SettingsAction::InstallDriver]
        );

        // The Audio input tab: no cable, whose row has a button of its own.
        let mut facts = input_facts();
        facts.output_apo = true;
        facts.restart_pending = true;
        let input = input_state(AudioInputMode::Apo, facts);
        let input_id = modes_id.with("input");
        let mut harness = Harness::new();
        harness.focus(&input, input_id.with(("row", 0_usize)));
        tab_to(&mut harness, &input, input_id.with("action"));
        assert_eq!(
            harness.key(&input, Key::Enter),
            [SettingsAction::InputApoRepair]
        );
    }

    #[test]
    fn a_tapped_row_keeps_its_button_with_no_pointer_left() {
        let rects = rects(pane());
        let mut installable = state(AudioMode::Cable, Some(facts(true, false)));
        installable.modes.driver_install_available = true;
        let mut harness = Harness::new();
        harness.click(&installable, rects.rows[2].center(), PointerButton::Primary);
        harness.frame(&installable, vec![Event::PointerGone]);
        for _ in 0..30 {
            harness.frame(&installable, vec![]);
        }
        let texts = harness.frame(&installable, vec![]).texts;
        assert!(texts.iter().any(|t| t == "Install driver"), "{texts:?}");

        // The Audio input tab: the cable's row beside an APO `auto` would set up.
        let mut facts = input_facts();
        facts.output_apo = true;
        facts.selected =
            crossfx_core::audio_mode::SelectedMicrophone::Eligible { registered: false };
        let auto = input_state(AudioInputMode::Auto, facts);
        let mut harness = Harness::new();
        harness.click(&auto, rects.input_rows[1].center(), PointerButton::Primary);
        harness.frame(&auto, vec![Event::PointerGone]);
        for _ in 0..30 {
            harness.frame(&auto, vec![]);
        }
        let texts = harness.frame(&auto, vec![]).texts;
        let label = NoticeLink::VbCable.label();
        assert!(texts.contains(&label), "{texts:?}");
    }

    #[test]
    fn a_pointer_lying_on_a_row_leaves_the_keyboard_its_own() {
        let rects = rects(pane());
        let modes_id = Id::unique("fx_settings_dialog").with("audio-modes");
        let mut installable = state(AudioMode::Cable, Some(facts(true, false)));
        installable.modes.driver_install_available = true;
        let has = |frame: &Frame| frame.texts.iter().any(|t| t == "Install driver");
        let mut harness = Harness::new();
        harness.rest(&installable, rects.rows[3].center());
        harness.focus(&installable, row_id(2));
        assert!(has(&harness.frame(&installable, vec![])));
        tab_to(&mut harness, &installable, modes_id.with("action"));
        assert_eq!(
            harness.key(&installable, Key::Enter),
            [SettingsAction::InstallDriver]
        );
        // A pointer that moves again is the one that leads.
        let frame = harness.rest(&installable, rects.rows[3].center() + vec2(1.0, 0.0));
        assert!(!has(&frame), "{:?}", frame.texts);
        // Space on the row counts as well, with the focus there all along.
        harness.focus(&installable, row_id(2));
        harness.rest(&installable, rects.rows[3].center());
        harness.key(&installable, Key::Space);
        assert!(has(&harness.frame(&installable, vec![])));
    }

    #[test]
    fn remove_driver_is_reached_with_the_keyboard_beside_a_chosen_apo_that_waits() {
        let modes_id = Id::unique("fx_settings_dialog").with("audio-modes");
        let mut waiting_facts = facts(true, true);
        waiting_facts.apo.restart_pending = true;
        let mut waiting = state(AudioMode::Apo, Some(waiting_facts));
        waiting.modes.driver_remove_available = true;
        let mut harness = Harness::new();
        // Down over the rows the APO's own action stays; back up to row 3 and down again, the
        // buttons are row 3's, and no mode was chosen on the way.
        harness.focus(&waiting, row_id(0));
        tab_to(&mut harness, &waiting, modes_id.with("action"));
        harness.focus(&waiting, row_id(3));
        harness.focus(&waiting, row_id(2));
        tab_to(&mut harness, &waiting, modes_id.with("remove"));
        assert_eq!(
            harness.key(&waiting, Key::Enter),
            [SettingsAction::RemoveDriver]
        );
        // And up to the APO's row for its action.
        harness.focus(&waiting, row_id(0));
        tab_to(&mut harness, &waiting, modes_id.with("action"));
        assert_eq!(
            harness.key(&waiting, Key::Enter),
            [SettingsAction::ApoRepair]
        );
    }

    #[test]
    fn get_vb_cable_stays_under_the_pointer_where_auto_would_set_the_apo_up() {
        let rects = rects(pane());
        let mut facts = input_facts();
        facts.output_apo = true;
        facts.selected =
            crossfx_core::audio_mode::SelectedMicrophone::Eligible { registered: false };
        let auto = input_state(AudioInputMode::Auto, facts);
        let label = NoticeLink::VbCable.label();
        let mut harness = Harness::new();
        // At rest the panel is the APO's, which `auto` would use.
        let texts = harness.frame(&auto, vec![]).texts;
        assert!(texts.contains(&ApoPrimary::SetUp.label()), "{texts:?}");
        let (_, action) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        let action = action.expect("the VB-CABLE button").center();
        harness.rest(&auto, rects.input_rows[1].center());
        let texts = harness.point(&auto, rects.details[3].center()).texts;
        assert!(texts.contains(&label), "{texts:?}");
        assert_eq!(
            harness.click(&auto, action, PointerButton::Primary),
            [SettingsAction::GetVbCable]
        );
        // And with Tab from the row.
        let input_id = Id::unique("fx_settings_dialog")
            .with("audio-modes")
            .with("input");
        let mut harness = Harness::new();
        harness.focus(&auto, input_id.with(("row", 1_usize)));
        tab_to(&mut harness, &auto, input_id.with("action"));
        assert_eq!(harness.key(&auto, Key::Enter), [SettingsAction::GetVbCable]);
    }

    #[test]
    fn details_opens_the_dialog_of_the_entry_looked_at_not_of_the_selected_one() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let state = state(AudioMode::Auto, Some(facts(true, false)));
        let (details, _) = button_rects(&harness.ctx, rects.buttons, None);
        // The pointer visits the APO row, then goes to the button.
        harness.rest(&state, rects.rows[0].center());
        assert_eq!(
            harness.click(&state, details.center(), PointerButton::Primary),
            [SettingsAction::ShowModeDetails(Entry::Apo)]
        );
        // Straight to the button from outside: the selected entry's.
        harness.point(&state, pos2(pane().left() + 40.0, pane().top() + 20.0));
        harness.point(&state, pos2(pane().left() + 40.0, pane().top() + 20.0));
        assert_eq!(
            harness.click(&state, details.center(), PointerButton::Primary),
            [SettingsAction::ShowModeDetails(Entry::Cable)]
        );
    }

    #[test]
    fn the_cable_row_offers_get_vb_cable_while_none_is_installed() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let without = state(AudioMode::Cable, Some(facts(false, false)));
        let label = NoticeLink::VbCable.label();
        let (_, action) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        let action = action.expect("room for the second button");
        let texts = harness.rest(&without, rects.rows[1].center()).texts;
        assert!(
            texts.iter().any(|t| t == "No virtual cable installed"),
            "{texts:?}"
        );
        assert!(texts.contains(&label), "{texts:?}");
        assert_eq!(
            harness.click(&without, action.center(), PointerButton::Primary),
            [SettingsAction::GetVbCable]
        );
        // With a cable there is no such button, and where the pointer was nothing is pressed.
        let with = state(AudioMode::Cable, Some(facts(true, false)));
        harness.rest(&with, rects.rows[1].center());
        let texts = harness.frame(&with, vec![]).texts;
        assert!(!texts.contains(&label), "{texts:?}");
        // Before the engine has said, the application's own read of the cable stands in.
        let mut unknown = state(AudioMode::Auto, None);
        unknown.cable_missing = true;
        harness.rest(&unknown, rects.rows[1].center());
        let texts = harness.frame(&unknown, vec![]).texts;
        assert!(texts.contains(&label), "{texts:?}");
    }

    #[test]
    fn entry_three_shows_its_values_its_reason_and_the_download_button_of_its_edition() {
        // W6, the driver design §4.1: the pointer on entry 3 shows its seven values, the reason
        // on the status line, and "Details…" beside the button its edition's remedy needs.
        use crate::state::CROSSFX_RELEASES_PAGE;
        let rects = rects(pane());
        let mut harness = Harness::new();
        let (details, _) = button_rects(&harness.ctx, rects.buttons, None);

        // The setup edition, the task not chosen: "Download CrossFX setup…".
        let setup = state(AudioMode::Auto, Some(facts(true, false)));
        let label = NoticeLink::CrossfxSetup.label();
        let (_, action) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        let action = action.expect("room for the second button");
        let texts = harness.rest(&setup, rects.rows[2].center()).texts;
        for wanted in [
            "Not installed: tick it in CrossFX's setup",
            "FxSound LLC's driver, from setup",
            "Yes",
            "One at a time",
            "Calls, exclusive sound and more",
            "FxSound device, while processing",
            "Chosen in Audio input",
            "Not installed beside it",
            "Details…",
            "Download CrossFX setup…",
        ] {
            assert!(texts.iter().any(|t| t == wanted), "{wanted:?} in {texts:?}");
        }
        assert_eq!(
            harness.click(&setup, action.center(), PointerButton::Primary),
            [SettingsAction::OpenUrl(CROSSFX_RELEASES_PAGE.to_owned())]
        );
        // "Details…" opens entry 3's dialog, not the selected cable's.
        harness.rest(&setup, rects.rows[2].center());
        assert_eq!(
            harness.click(&setup, details.center(), PointerButton::Primary),
            [SettingsAction::ShowModeDetails(Entry::FxsoundCrossfx)]
        );

        // The `.msi` edition that had the driver: "CrossFX releases…", the same page.
        let msi = state(
            AudioMode::Auto,
            Some(ModeFacts {
                crossfx_driver: CrossfxDriverFacts {
                    edition: Edition::Msi,
                    bundled: true,
                    recorded: true,
                    ..CrossfxDriverFacts::default()
                },
                cable: true,
                ..ModeFacts::default()
            }),
        );
        let label = NoticeLink::CrossfxReleases.label();
        let (_, action) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        let action = action.expect("room for the second button");
        let texts = harness.rest(&msi, rects.rows[2].center()).texts;
        assert!(texts.contains(&label), "{texts:?}");
        assert!(
            texts
                .iter()
                .any(|t| t == "Removed, perhaps with the original FxSound"),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|t| t == "Download CrossFX setup…"));
        assert_eq!(
            harness.click(&msi, action.center(), PointerButton::Primary),
            [SettingsAction::OpenUrl(CROSSFX_RELEASES_PAGE.to_owned())]
        );

        // Where it runs, or its reason has a remedy and no button, there is "Details…" alone.
        let mut working = state(AudioMode::Auto, Some(facts(true, true)));
        let texts = harness.rest(&working, rects.rows[2].center()).texts;
        assert!(texts.iter().any(|t| t == "Details…"), "{texts:?}");
        assert!(!texts.iter().any(|t| t.ends_with("setup…")), "{texts:?}");
        // Entry 4, with no driver of another program: its panel, a reason, and no button.
        let texts = harness.rest(&working, rects.rows[3].center()).texts;
        for wanted in [
            "No FxSound driver from another program",
            "FxSound driver from another program",
            "Same device; CrossFX steps aside",
        ] {
            assert!(texts.iter().any(|t| t == wanted), "{wanted:?} in {texts:?}");
        }
        assert!(
            !texts
                .iter()
                .any(|t| t.ends_with("setup…") || t.ends_with("releases…"))
        );
        // Its dialog opens from its row, and says whose driver it is.
        let (details, _) = button_rects(&harness.ctx, rects.buttons, None);
        assert_eq!(
            harness.click(&working, details.center(), PointerButton::Primary),
            [SettingsAction::ShowModeDetails(Entry::FxsoundOther)]
        );
        working.mode_details = Some(Entry::FxsoundOther);
        let texts = harness.frame(&working, vec![]).texts;
        for wanted in [
            "FxSound driver",
            "Installed by another program. CrossFX is not affiliated with FxSound LLC.",
            "https://github.com/fxsound2/fxsound-driver/tree/v14.1.0.0",
        ] {
            assert!(texts.iter().any(|t| t == wanted), "{wanted:?} in {texts:?}");
        }
    }

    /// Where the dialog's first line is drawn, from the top of the window.
    fn heading_top(harness: &mut Harness, state: &SettingsState, heading: &str) -> f32 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE)),
            ..Default::default()
        };
        let mut output = harness.ctx.run_ui(input, |ui| {
            SettingsDialog::new(state).show(
                ui,
                outer(),
                harness.palette,
                &mut harness.assets,
                &mut harness.icons,
            );
        });
        let top = std::mem::take(&mut output.shapes)
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                Shape::Text(text) if text.galley.text() == heading => Some(text.pos.y),
                _ => None,
            })
            .next_back();
        output.drop_without_applying_deltas();
        top.unwrap_or_else(|| panic!("no {heading:?} drawn"))
    }

    #[test]
    fn the_details_dialogs_open_at_their_top_every_time() {
        let mut harness = Harness::new();
        let closed = state(AudioMode::Auto, Some(facts(true, true)));
        // The first block under the heading is scrolled with it, and is drawn in the dialog alone.
        for entry in [Entry::FxsoundOther, Entry::FxsoundCrossfx] {
            let mut open = state(AudioMode::Auto, Some(facts(true, true)));
            open.mode_details = Some(entry);
            let first = crate::modes::details(entry, &open.modes).blocks[0]
                .text
                .clone();
            harness.frame(&closed, vec![]);
            let top = heading_top(&mut harness, &open, &first);
            assert_eq!(heading_top(&mut harness, &open, &first), top);
            // Scrolled a little, and the position holds while the dialog stays open.
            let middle = outer().center();
            harness.point(&open, middle);
            harness.frame(
                &open,
                vec![Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -30.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: Modifiers::NONE,
                }],
            );
            for _ in 0..60 {
                harness.frame(&open, vec![]);
            }
            let scrolled = heading_top(&mut harness, &open, &first);
            assert!(scrolled < top - 10.0, "{entry:?}: {scrolled} after {top}");
            assert_eq!(heading_top(&mut harness, &open, &first), scrolled);
            // Closed and opened again: at its top, and it stays there.
            harness.frame(&closed, vec![]);
            assert_eq!(heading_top(&mut harness, &open, &first), top, "{entry:?}");
            assert_eq!(heading_top(&mut harness, &open, &first), top, "{entry:?}");
        }
    }

    #[test]
    fn the_details_dialog_covers_settings_and_takes_escape_and_the_pointer_alone() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let mut open = state(AudioMode::Auto, Some(facts(true, false)));
        // Without it, Escape is Settings': it closes.
        let closed = harness.key(&open, Key::Escape);
        assert!(closed.contains(&SettingsAction::Close), "{closed:?}");

        open.mode_details = Some(Entry::Apo);
        let texts = harness.frame(&open, vec![]).texts;
        for text in ["Audio mode details", "APO", crate::modes::APO_DETAILS] {
            assert!(texts.iter().any(|t| t == text), "{text:?} in {texts:?}");
        }
        // Escape closes the dialog, and not Settings; the window never sees the key.
        let escape = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let frame = harness.frame(&open, vec![escape]);
        assert_eq!(frame.actions, [SettingsAction::CloseModeDetails]);
        assert!(!frame.escape_left, "the dialog took the key");
        // What is under it takes no pointer: a click on the cable row chooses nothing.
        assert!(
            chose(&harness.click(&open, rects.rows[1].center(), PointerButton::Primary)).is_empty()
        );
        // Nor the keyboard: Enter on a row that had the focus chooses nothing either.
        harness.focus(&open, row_id(1));
        assert!(chose(&harness.key(&open, Key::Enter)).is_empty());
        // The ✕ of the dialog closes it.
        let outer = outer();
        let close = crate::dialogs::close_button_rect(crate::dialogs::title_bar_rect(outer));
        assert_eq!(
            harness.click(&open, close.center(), PointerButton::Primary),
            [SettingsAction::CloseModeDetails]
        );
    }

    #[test]
    fn entry_three_shows_install_and_remove_driver_buttons_and_hides_them_while_busy() {
        let rects = rects(pane());
        let mut harness = Harness::new();

        // Locally installable: "Install driver" replaces the setup/releases link; clicking it
        // emits InstallDriver, and no Remove driver button is shown.
        let mut installable = state(AudioMode::Auto, Some(facts(true, false)));
        installable.modes.driver_install_available = true;
        harness.rest(&installable, rects.rows[2].center());
        let texts = harness.frame(&installable, vec![]).texts;
        assert!(texts.iter().any(|t| t == "Install driver"), "{texts:?}");
        assert!(
            !texts.iter().any(|t| t == "Download CrossFX setup…"),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|t| t == "Remove driver"), "{texts:?}");
        let (_, action, _) =
            button_rects_with(&harness.ctx, rects.buttons, Some("Install driver"), None);
        assert_eq!(
            harness.click(
                &installable,
                action.expect("install button").center(),
                PointerButton::Primary
            ),
            [SettingsAction::InstallDriver]
        );

        // Busy: the install button is disabled and a click does nothing.
        let mut busy = installable.clone();
        busy.modes.driver_busy = true;
        harness.rest(&busy, rects.rows[2].center());
        assert!(
            harness
                .click(
                    &busy,
                    action.expect("install button").center(),
                    PointerButton::Primary
                )
                .is_empty()
        );

        // Whose devnode is present: secondary "Remove driver" on the right; clicking it emits
        // RemoveDriver. No install action beside it.
        let mut installed = state(
            AudioMode::Auto,
            Some(ModeFacts {
                crossfx_driver: CrossfxDriverFacts {
                    devnode: Some(DriverState::Working),
                    edition: Edition::Setup,
                    bundled: true,
                    ..CrossfxDriverFacts::default()
                },
                cable: true,
                ..ModeFacts::default()
            }),
        );
        installed.modes.driver_remove_available = true;
        harness.rest(&installed, rects.rows[2].center());
        let texts = harness.frame(&installed, vec![]).texts;
        assert!(texts.iter().any(|t| t == "Remove driver"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "Install driver"), "{texts:?}");
        let (_, _, remove) =
            button_rects_with(&harness.ctx, rects.buttons, None, Some("Remove driver"));
        assert_eq!(
            harness.click(
                &installed,
                remove.expect("remove button").center(),
                PointerButton::Primary
            ),
            [SettingsAction::RemoveDriver]
        );
        // While a driver helper runs, Remove driver is disabled too.
        let mut busy_remove = installed.clone();
        busy_remove.modes.driver_busy = true;
        assert!(
            harness
                .click(
                    &busy_remove,
                    remove.expect("remove button").center(),
                    PointerButton::Primary
                )
                .is_empty()
        );
    }

    #[test]
    fn the_apo_details_dialog_offers_remove_apo_when_registered() {
        let mut harness = Harness::new();
        let mut facts = facts(true, false);
        facts.apo.registered = true;
        let mut open = state(AudioMode::Auto, Some(facts));
        open.mode_details = Some(Entry::Apo);
        let frame = harness.frame(&open, vec![]);
        assert!(
            frame.texts.iter().any(|t| t == "Remove APO…"),
            "{:?}",
            frame.texts
        );
        // The dialog's button sits at the bottom right of the content; click it.
        let window = outer();
        let content = crate::dialogs::content_rect(window);
        let label = "Remove APO…";
        let text_width = harness.ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
                .size()
                .x
        });
        let width = text_width + 24.0;
        let place = pos2(
            content.right() - 20.0 - width / 2.0,
            content.bottom() - 10.0 - 12.0,
        );
        assert_eq!(
            harness.click(&open, place, PointerButton::Primary),
            [SettingsAction::ApoRemove]
        );
    }

    #[test]
    fn details_remove_apo_is_disabled_while_the_helper_is_busy() {
        let mut harness = Harness::new();
        let mut facts = facts(true, false);
        facts.apo.registered = true;
        facts.apo.registration_present = true;
        let mut open = state(AudioMode::Auto, Some(facts));
        open.mode_details = Some(Entry::Apo);
        open.modes.apo_busy = true;
        let frame = harness.frame(&open, vec![]);
        assert!(
            frame.texts.iter().any(|t| t == "Remove APO…"),
            "{:?}",
            frame.texts
        );
        let window = outer();
        let content = crate::dialogs::content_rect(window);
        let label = "Remove APO…";
        let text_width = harness.ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
                .size()
                .x
        });
        let width = text_width + 24.0;
        let place = pos2(
            content.right() - 20.0 - width / 2.0,
            content.bottom() - 10.0 - 12.0,
        );
        assert!(
            harness
                .click(&open, place, PointerButton::Primary)
                .is_empty(),
            "a click on the disabled Details Remove button must not send the confirmation"
        );
    }

    #[test]
    fn remove_apo_shows_in_the_pane_and_details_while_enhancements_are_off_or_a_pack_is_active() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        for (enhancements_off, effect_pack) in [(true, false), (false, true)] {
            let mut f = facts(true, false);
            f.apo.registered = true;
            f.apo.registration_present = true;
            f.apo.enhancements_off = enhancements_off;
            f.apo.effect_pack = effect_pack;
            let mut st = state(AudioMode::Auto, Some(f));
            harness.rest(&st, rects.rows[0].center());
            let texts = harness.frame(&st, vec![]).texts;
            assert!(texts.iter().any(|t| t == "Remove APO…"), "{:?}", texts);
            st.mode_details = Some(Entry::Apo);
            let texts = harness.frame(&st, vec![]).texts;
            assert!(texts.iter().any(|t| t == "Remove APO…"), "{texts:?}");
        }
    }

    // ---- 1.2.1: Audio output / Audio input tabs and the input selector -------------------------

    fn input_facts() -> crossfx_core::audio_mode::InputFacts {
        crossfx_core::audio_mode::InputFacts {
            windows_11: true,
            installed: true,
            mic_apo: crossfx_core::apo::MicApo::Default,
            input_enabled: true,
            selected: crossfx_core::audio_mode::SelectedMicrophone::Eligible { registered: true },
            ..crossfx_core::audio_mode::InputFacts::default()
        }
    }

    fn input_state(
        mode: AudioInputMode,
        input_facts: crossfx_core::audio_mode::InputFacts,
    ) -> SettingsState {
        let mut state = state(AudioMode::Auto, Some(facts(true, false)));
        state.settings.audio_input_mode = mode.clone();
        state.settings.input_enabled = input_facts.input_enabled;
        state.experimental_audio_tab = crate::dialogs::settings::AudioTab::Input;
        state.modes.input = Some(crossfx_core::audio_mode::resolve_input(&mode, &input_facts));
        state
    }

    #[test]
    fn the_audio_tabs_draw_and_switch_between_output_and_input() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let output = state(AudioMode::Auto, Some(facts(true, false)));
        let frame = harness.frame(&output, vec![]);
        assert!(frame.texts.iter().any(|t| t == "Audio output"));
        assert!(frame.texts.iter().any(|t| t == "Audio input"));
        // Entry 1 of the output list alone: the input one is not drawn on this tab.
        assert_eq!(frame.texts.iter().filter(|t| *t == "APO").count(), 1);

        assert_eq!(
            harness.click(&output, rects.input_tab.center(), PointerButton::Primary),
            [SettingsAction::SetAudioTab(
                crate::dialogs::settings::AudioTab::Input
            )]
        );
        let mut input = output.clone();
        input.experimental_audio_tab = crate::dialogs::settings::AudioTab::Input;
        let frame = harness.frame(&input, vec![]);
        assert!(frame.texts.iter().any(|t| t == "APO"), "{:?}", frame.texts);
        assert!(frame.texts.iter().any(|t| t == "Virtual cable"));
        assert!(
            frame
                .texts
                .iter()
                .any(|t| t == "Setup.exe or .msi, supported microphone"),
            "{:?}",
            frame.texts
        );
        assert_eq!(
            harness.click(&input, rects.output_tab.center(), PointerButton::Primary),
            [SettingsAction::SetAudioTab(
                crate::dialogs::settings::AudioTab::Output
            )]
        );
    }

    #[test]
    fn a_microphone_waiting_for_a_consent_opens_the_options_and_starts_nothing() {
        use crossfx_core::audio_mode::SelectedMicrophone;
        let rects = rects(pane());
        let mut harness = Harness::new();
        let options = [SettingsAction::OpenEffectSetup(Side::Microphone)];
        let button = |harness: &mut Harness, state: &SettingsState, label: Option<String>| {
            let label = label.expect("a button");
            let texts = harness.frame(state, vec![]).texts;
            assert!(texts.contains(&label), "{label}: {texts:?}");
        };
        for reason in ["vendor_effects", "enhancements_off"] {
            let mut facts = input_facts();
            facts.output_apo = true;
            facts.selected = SelectedMicrophone::Ineligible { reason };
            let mut state = input_state(AudioInputMode::Auto, facts);
            assert!(state.modes.input_needs_consent(), "{reason}");
            let clicked =
                harness.click(&state, rects.input_rows[0].center(), PointerButton::Primary);
            assert_eq!(clicked, options, "{reason}");
            let label = state.modes.input_options_label();
            button(&mut harness, &state, label);
            // Another reason is nobody's to agree to.
            facts.selected = SelectedMicrophone::Ineligible {
                reason: "effect_pack",
            };
            state = input_state(AudioInputMode::Auto, facts);
            assert!(!state.modes.input_needs_consent());
            assert_eq!(state.modes.input_options_label(), None);
        }

        // Not set up, and known from another port: the options, not the plain set-up.
        let mut facts = input_facts();
        facts.output_apo = true;
        facts.selected = SelectedMicrophone::Eligible { registered: false };
        let mut state = input_state(AudioInputMode::Auto, facts);
        assert_eq!(state.modes.input_options_label(), None);
        state.modes.former_port = true;
        assert_eq!(state.modes.input_primary_action(), None);
        let label = state.modes.input_options_label();
        button(&mut harness, &state, label);
        let clicked = harness.click(&state, rects.input_rows[0].center(), PointerButton::Primary);
        assert_eq!(clicked, options);

        // While it runs its options are a button away, and the row chooses as before.
        let mut facts = input_facts();
        facts.output_apo = true;
        let state = input_state(AudioInputMode::Auto, facts);
        assert_eq!(state.modes.input_options_label(), Some(tr("Options…")));
        let label = state.modes.input_options_label();
        button(&mut harness, &state, label);
        // Where the effect cannot be used at all there are none.
        let mut facts = input_facts();
        facts.windows_11 = false;
        let state = input_state(AudioInputMode::Auto, facts);
        assert!(!state.modes.input_options());
    }

    #[test]
    fn input_rows_choose_save_and_start_setup_as_the_design_says() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        // auto on an APO output, eligible microphone not set up yet.
        let mut facts = input_facts();
        facts.output_apo = true;
        facts.selected =
            crossfx_core::audio_mode::SelectedMicrophone::Eligible { registered: false };
        let needs_setup = input_state(AudioInputMode::Auto, facts);
        let row = |index: usize| rects.input_rows[index].center();
        assert_eq!(
            harness.click(&needs_setup, row(0), PointerButton::Primary),
            [SettingsAction::InputApoSetUp]
        );
        let texts = harness.frame(&needs_setup, vec![]).texts;
        assert!(texts.iter().any(|t| t == "Not set up yet"), "{texts:?}");
        assert_eq!(
            harness.click(&needs_setup, row(1), PointerButton::Primary),
            [SettingsAction::SetAudioInputMode(AudioInputMode::Cable)]
        );

        // Explicit cable already chosen: clicking it changes nothing; APO starts setup.
        let cable_state = input_state(AudioInputMode::Cable, facts);
        assert!(
            harness
                .click(&cable_state, row(1), PointerButton::Primary)
                .is_empty()
        );
        assert_eq!(
            harness.click(&cable_state, row(0), PointerButton::Primary),
            [SettingsAction::InputApoSetUp]
        );

        // APO available: clicking chooses the explicit APO choice.
        let mut facts = input_facts();
        facts.output_apo = true;
        let registered = input_state(AudioInputMode::Auto, facts);
        assert_eq!(
            harness.click(&registered, row(0), PointerButton::Primary),
            [SettingsAction::SetAudioInputMode(AudioInputMode::Apo)]
        );
        assert_eq!(
            harness.click(&registered, row(1), PointerButton::Primary),
            [SettingsAction::SetAudioInputMode(AudioInputMode::Cable)]
        );
    }

    #[test]
    fn the_input_auto_link_right_click_and_off_switch_follow_the_choice() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let mut facts = input_facts();
        facts.output_apo = true;
        facts.selected =
            crossfx_core::audio_mode::SelectedMicrophone::Eligible { registered: false };
        let explicit = input_state(AudioInputMode::Apo, facts);
        let frame = harness.frame(&explicit, vec![]);
        assert!(
            frame.texts.iter().any(|t| t == "Choose automatically"),
            "{:?}",
            frame.texts
        );
        let auto_link = pos2(rects.auto.left() + 20.0, rects.auto.center().y);
        assert_eq!(
            harness.click(&explicit, auto_link, PointerButton::Primary),
            [SettingsAction::SetAudioInputMode(AudioInputMode::Auto)]
        );
        assert_eq!(
            harness.click(
                &explicit,
                rects.input_rows[0].center(),
                PointerButton::Secondary
            ),
            [SettingsAction::SetAudioInputMode(AudioInputMode::Auto)]
        );

        // Microphone processing off: clicking APO only saves the choice (no UAC).
        let mut off_facts = input_facts();
        off_facts.input_enabled = false;
        let off = input_state(AudioInputMode::Auto, off_facts);
        let frame = harness.frame(&off, vec![]);
        assert!(
            frame
                .texts
                .iter()
                .any(|t| t == "Microphone processing is off"),
            "{:?}",
            frame.texts
        );
        assert_eq!(
            harness.click(&off, rects.input_rows[0].center(), PointerButton::Primary),
            [SettingsAction::SetAudioInputMode(AudioInputMode::Apo)]
        );
    }

    #[test]
    fn input_unavailable_rows_show_the_reason_and_the_cable_button_opens_vb_cable() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        // Explicit APO unavailable on Windows 10: greyed, not selectable, reason shown.
        let mut win10 = input_facts();
        win10.windows_11 = false;
        win10.output_apo = true;
        let win10 = input_state(AudioInputMode::Apo, win10);
        let frame = harness.rest(&win10, rects.input_rows[0].center());
        assert!(
            frame.texts.iter().any(|t| t == "Windows 11 only"),
            "{:?}",
            frame.texts
        );
        assert!(
            harness
                .click(&win10, rects.input_rows[0].center(), PointerButton::Primary)
                .is_empty(),
            "an unavailable APO row is not selectable"
        );

        // Explicit cable with no cable: keeps the choice, says why and offers VB-CABLE.
        let cable = input_state(AudioInputMode::Cable, input_facts());
        harness.rest(&cable, rects.input_rows[1].center());
        let label = NoticeLink::VbCable.label();
        let (details_rect, action_rect) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        let texts = harness.frame(&cable, vec![]).texts;
        assert!(
            texts.iter().any(|t| t == "No virtual cable installed"),
            "{texts:?}"
        );
        let action = action_rect.expect("the VB-CABLE button");
        assert_eq!(
            harness.click(&cable, action.center(), PointerButton::Primary),
            [SettingsAction::GetVbCable]
        );
        assert_eq!(
            harness.click(&cable, details_rect.center(), PointerButton::Primary),
            [SettingsAction::ShowInputDetails(InputEntry::Cable)]
        );
        assert!(
            harness
                .click(&cable, rects.input_rows[1].center(), PointerButton::Primary)
                .is_empty(),
            "choosing the cable already chosen changes nothing"
        );
    }

    #[test]
    fn an_unfit_microphone_is_told_with_the_reason_and_what_to_choose_instead() {
        use crossfx_core::audio_mode::SelectedMicrophone;
        use crossfx_core::microphone_fit::{MicrophoneFit, MicrophoneObstacle};
        let microphone = |id: &str, obstacle| MicrophoneFit {
            endpoint: id.to_owned(),
            name: format!("Microphone {id}"),
            obstacle,
        };
        let mut facts = input_facts();
        facts.selected = SelectedMicrophone::Ineligible {
            reason: "ineligible",
        };
        let rects = rects(pane());
        let [_, _, line] = verdict_lines(rects.input_note);
        let mut state = input_state(AudioInputMode::Apo, facts);
        state.modes.microphone_id = Some("a".to_owned());
        state.modes.microphones = vec![
            microphone("a", Some(MicrophoneObstacle::Bus("SOUNDWIRE".to_owned()))),
            microphone("b", Some(MicrophoneObstacle::VendorEffects)),
            microphone("c", None),
        ];
        let mut harness = Harness::new();
        let frame = harness.frame(&state, vec![]);
        for text in [
            "APO cannot be used on “Microphone a”.",
            "It is connected through “SOUNDWIRE”, where APO has not been confirmed to work.",
            "Choose another microphone:",
            "Microphone c",
            "Microphone b",
        ] {
            assert!(
                frame.texts.iter().any(|t| t == text),
                "{text}: {:?}",
                frame.texts
            );
        }
        let caption = small_width(&harness.ctx, "Choose another microphone:");
        let first = pos2(
            line.left() + caption + geometry::BUTTON_GAP + 4.0,
            line.center().y,
        );
        assert_eq!(
            harness.click(&state, first, PointerButton::Primary),
            [SettingsAction::PickMicrophone("c".to_owned())]
        );

        // Nothing else to choose: the cable is the way, offered where none is installed.
        state.modes.microphones.truncate(1);
        for missing in [true, false] {
            state.cable_missing = missing;
            let mut harness = Harness::new();
            let frame = harness.frame(&state, vec![]);
            let none = i18n::tr(modes::NO_OTHER_MICROPHONE);
            assert!(frame.texts.contains(&none), "{:?}", frame.texts);
            let at = pos2(line.right() - 4.0, line.center().y);
            let expected: &[SettingsAction] = if missing {
                &[SettingsAction::GetVbCable]
            } else {
                &[]
            };
            assert_eq!(harness.click(&state, at, PointerButton::Primary), expected);
        }
    }

    #[test]
    fn input_primary_actions_and_capture_remove_work_from_the_input_tab() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let registered = |facts: &mut crossfx_core::audio_mode::InputFacts| {
            facts.output_apo = true;
            input_state(AudioInputMode::Apo, *facts)
        };
        let mut pending = input_facts();
        pending.restart_pending = true;
        let pending = registered(&mut pending);
        let label = ApoPrimary::StartNow.label();
        let frame = harness.frame(&pending, vec![]);
        assert!(frame.texts.iter().any(|t| t == &label), "{:?}", frame.texts);
        let (_, action_rect) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        assert_eq!(
            harness.click(
                &pending,
                action_rect.expect("start now").center(),
                PointerButton::Primary
            ),
            [SettingsAction::InputApoRepair]
        );

        let mut not_loaded = input_facts();
        not_loaded.load_failed = true;
        let not_loaded = registered(&mut not_loaded);
        let label = ApoPrimary::Restore.label();
        let frame = harness.frame(&not_loaded, vec![]);
        assert!(frame.texts.iter().any(|t| t == &label), "{:?}", frame.texts);
        let (_, action_rect) = button_rects(&harness.ctx, rects.buttons, Some(&label));
        assert_eq!(
            harness.click(
                &not_loaded,
                action_rect.expect("restore").center(),
                PointerButton::Primary
            ),
            [SettingsAction::InputApoRepair]
        );

        // Capture registration present: the capture-only Remove APO button appears.
        let mut facts = input_facts();
        facts.output_apo = true;
        facts.capture_registered = true;
        let with_capture = input_state(AudioInputMode::Auto, facts);
        let label = i18n::tr("Remove APO…");
        let (_, _, remove_rect) =
            button_rects_with(&harness.ctx, rects.buttons, None, Some(&label));
        let frame = harness.frame(&with_capture, vec![]);
        assert!(frame.texts.iter().any(|t| t == &label), "{:?}", frame.texts);
        assert_eq!(
            harness.click(
                &with_capture,
                remove_rect.expect("remove").center(),
                PointerButton::Primary
            ),
            [SettingsAction::InputApoRemove]
        );
        let mut facts = input_facts();
        facts.output_apo = true;
        let without_capture = input_state(AudioInputMode::Auto, facts);
        let texts = harness.frame(&without_capture, vec![]).texts;
        assert!(!texts.iter().any(|t| t == &label), "{texts:?}");
    }

    fn tab_id(input: bool) -> Id {
        Id::unique("fx_settings_dialog")
            .with("audio-modes")
            .with("tabs")
            .with(("tab", input))
    }

    #[test]
    fn audio_tabs_take_the_keyboard_and_arrows_switch_them() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let mut output = state(AudioMode::Auto, Some(facts(true, false)));
        // Enter on the focused (inactive) Audio input tab switches to it.
        harness.focus(&output, tab_id(true));
        assert_eq!(
            harness.key(&output, Key::Enter),
            [SettingsAction::SetAudioTab(
                crate::dialogs::settings::AudioTab::Input
            )]
        );
        // With Input active, Enter/Space on the Output tab switch back.
        output.experimental_audio_tab = crate::dialogs::settings::AudioTab::Input;
        harness.focus(&output, tab_id(false));
        assert_eq!(
            harness.key(&output, Key::Space),
            [SettingsAction::SetAudioTab(
                crate::dialogs::settings::AudioTab::Output
            )]
        );
        // Arrows on a focused tab switch to the other tab, never past its end.
        output.experimental_audio_tab = crate::dialogs::settings::AudioTab::Output;
        harness.focus(&output, tab_id(false));
        assert_eq!(
            harness.key(&output, Key::ArrowRight),
            [SettingsAction::SetAudioTab(
                crate::dialogs::settings::AudioTab::Input
            )]
        );
        assert!(harness.key(&output, Key::ArrowLeft).is_empty());
        output.experimental_audio_tab = crate::dialogs::settings::AudioTab::Input;
        harness.focus(&output, tab_id(true));
        assert_eq!(
            harness.key(&output, Key::ArrowLeft),
            [SettingsAction::SetAudioTab(
                crate::dialogs::settings::AudioTab::Output
            )]
        );
        assert!(harness.key(&output, Key::ArrowRight).is_empty());
        // Clicking the active tab does nothing.
        let input = {
            let mut s = state(AudioMode::Auto, Some(facts(true, false)));
            s.experimental_audio_tab = crate::dialogs::settings::AudioTab::Input;
            s
        };
        assert!(
            harness
                .click(&input, rects.input_tab.center(), PointerButton::Primary)
                .is_empty()
        );
    }

    #[test]
    fn a_pending_capture_apo_row_is_selectable_and_shows_its_repair_action() {
        let rects = rects(pane());
        let mut harness = Harness::new();
        let mut facts = input_facts();
        facts.output_apo = true;
        facts.restart_pending = true;
        let pending = input_state(AudioInputMode::Auto, facts);
        // From auto, clicking APO saves the explicit choice during its pending restart.
        assert_eq!(
            harness.click(
                &pending,
                rects.input_rows[0].center(),
                PointerButton::Primary
            ),
            [SettingsAction::SetAudioInputMode(AudioInputMode::Apo)]
        );
        // The panel offers the repair action and says the state.
        let texts = harness.frame(&pending, vec![]).texts;
        assert!(
            texts.iter().any(|t| t == "Starts after Windows restarts"),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Restore" || t == "Start now…"),
            "{texts:?}"
        );
    }
}
