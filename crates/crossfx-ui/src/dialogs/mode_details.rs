//! The Details dialog of the sound-mode selector (item 3.5; the selector design §7.0, §7.3, the
//! driver design §4.1): the long forms of an entry's seven lines, and where the entry has a state
//! to fix, what to do about it.
//!
//! The "Details…" button on every entry opens it, over Settings, in a pane of the same size and
//! chrome as the changelog's: the title, a heading with the entry's name, and the paragraphs,
//! scrollable and wrapped, since the dialog is where the text grows — every value on the selector's
//! own panel is one line. It is part of the Settings window ([`super::settings::SettingsDialog`]
//! draws it last, over a dimmed backdrop that takes the pointer), so that it is a window state of
//! Settings alone: Escape and the ✕ close it and not Settings. It opens at its top every time.

use super::effect_setup::OPTIONS;
use super::{ChromeResponse, DialogChrome, DialogResponse, TextButton, frame_rect};
use crate::AssetCache;
use crate::modes::{APO_BUSY_TIP, APO_REMOVE, ModeDetails};
use crate::theme::{self, FxColor, Palette};
use crossfx_core::i18n::tr;
use egui::{
    Color32, CornerRadius, Id, Key, Modifiers, Rect, RichText, ScrollArea, Sense, Ui, UiBuilder,
    Vec2, pos2, vec2,
};

/// The same window as Settings, so that opening one over the other changes nothing about the
/// frame.
pub const WINDOW_SIZE: Vec2 = super::settings::WINDOW_SIZE;

/// Horizontal and vertical inset of the text from the content area.
pub const TEXT_INSET: Vec2 = vec2(20.0, 10.0);

/// Room kept at the right of the text for the scroll bar.
pub const SCROLL_BAR_ROOM: f32 = 16.0;

/// How dark the backdrop over Settings is: the one the changelog and the wizard have.
pub const BACKDROP_ALPHA: u8 = 160;

/// What the dialog asks of its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModeDetailsAction {
    /// The ✕ or Escape.
    Close,
    /// A link block was clicked: open its address in the browser (pa7).
    OpenUrl(String),
    /// Entry 1's secondary «Удалить APO…» button.
    RemoveApo,
    /// The button to the effect's options on the device in use.
    Options,
}

/// The face a block's caption is set in.
fn caption_font() -> egui::FontId {
    theme::semibold(14.0)
}

/// The face the paragraphs are set in.
pub(super) fn body_font() -> egui::FontId {
    theme::regular(14.0)
}

/// The width the paragraphs wrap at, inside the content area `content`.
#[must_use]
pub fn text_width(content: Rect) -> f32 {
    content.width() - TEXT_INSET.x * 2.0 - SCROLL_BAR_ROOM
}

/// Whether the dialog opens with this frame: it was not drawn in the one before. Read off the
/// frames rather than off its closing, since Settings can go with the dialog still open in it.
pub(super) fn just_opened(ui: &Ui, id: Id) -> bool {
    let frame = ui.ctx().cumulative_frame_nr();
    let last = ui.data_mut(|d| {
        let last = d.get_temp::<u64>(id);
        d.insert_temp(id, frame);
        last
    });
    // The same frame again is a second pass of it.
    last.is_none_or(|last| last != frame && last + 1 != frame)
}

/// The dialog.
pub struct ModeDetailsPane<'a> {
    details: &'a ModeDetails,
}

impl<'a> ModeDetailsPane<'a> {
    #[must_use]
    pub fn new(details: &'a ModeDetails) -> Self {
        Self { details }
    }

    /// Draw the whole window into `outer`, which should be [`WINDOW_SIZE`], over a backdrop that
    /// dims what is behind it and takes the pointer, as a modal pane does.
    pub fn show(
        self,
        ui: &mut Ui,
        outer: Rect,
        palette: Palette,
        assets: &mut AssetCache,
        id_salt: Id,
    ) -> DialogResponse<ModeDetailsAction> {
        let id = id_salt.with("fx_mode_details");
        let mut response = DialogResponse::default();

        let frame = frame_rect(outer);
        ui.interact(frame, id.with("backdrop"), Sense::click_and_drag());
        ui.painter().rect_filled(
            frame,
            CornerRadius::same(super::WINDOW_CORNER_RADIUS as u8),
            Color32::from_black_alpha(BACKDROP_ALPHA),
        );

        let ChromeResponse {
            content,
            close_clicked,
            drag_started,
        } = DialogChrome::titled(&self.details.title).show(
            ui,
            outer,
            palette,
            assets,
            id.with("chrome"),
        );
        response.drag_started = drag_started;
        response.push_if(close_clicked, ModeDetailsAction::Close);
        // Escape is the dialog's while it is open: taken, so that nothing else — Settings' own
        // Escape, the window's — acts on it too.
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        response.push_if(escape, ModeDetailsAction::Close);

        let inner = Rect::from_min_max(content.min + TEXT_INSET, content.max - TEXT_INSET);
        let button_height = 24.0;
        let mut text_bottom = inner.bottom();
        if self.details.options {
            let label = tr(OPTIONS);
            let label_width = ui
                .painter()
                .layout_no_wrap(label.clone(), super::normal_font(), Color32::PLACEHOLDER)
                .size()
                .x;
            let width = (label_width + button_height).min(inner.width() / 2.0 - 6.0);
            let rect = Rect::from_min_size(
                pos2(inner.left(), inner.bottom() - button_height),
                vec2(width, button_height),
            );
            let button = TextButton::new(&label).show(ui, rect, palette, id.with("options"));
            response.push_if(button.clicked(), ModeDetailsAction::Options);
            text_bottom = rect.top() - 8.0;
        }
        if self.details.remove_apo {
            let label = tr(APO_REMOVE);
            let label_width = ui
                .painter()
                .layout_no_wrap(label.clone(), super::normal_font(), Color32::PLACEHOLDER)
                .size()
                .x;
            // Beside the options' button each has half of the row.
            let room = if self.details.options {
                inner.width() / 2.0 - 6.0
            } else {
                inner.width()
            };
            let width = (label_width + button_height).min(room);
            let rect = Rect::from_min_size(
                pos2(inner.right() - width, inner.bottom() - button_height),
                vec2(width, button_height),
            );
            let busy = self.details.apo_busy;
            let button =
                TextButton::new(&label)
                    .enabled(!busy)
                    .show(ui, rect, palette, id.with("remove"));
            if button.clicked() && !busy {
                response.push(ModeDetailsAction::RemoveApo);
            }
            if busy {
                let _ = button.on_hover_text(tr(APO_BUSY_TIP));
            }
            text_bottom = rect.top() - 8.0;
        }
        let text_inner = Rect::from_min_max(inner.min, pos2(inner.right(), text_bottom));
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(text_inner)
                .id_salt(id.with("text")),
        );
        child.set_clip_rect(text_inner);
        let body = palette.color(FxColor::DefaultText);
        let heading = palette.color(FxColor::HighlightedText);
        let mut text = ScrollArea::vertical()
            .id_salt(id.with("scroll"))
            .auto_shrink([false, false]);
        // Opened at its top, wherever it was last scrolled to: egui keeps the position by id.
        if just_opened(ui, id.with("drawn")) {
            text = text.vertical_scroll_offset(0.0);
        }
        text.show(&mut child, |ui| {
            ui.set_width(text_width(content));
            ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
            if let Some(name) = &self.details.heading {
                ui.label(
                    RichText::new(name)
                        .font(super::normal_font())
                        .color(heading),
                );
                ui.add_space(6.0);
            }
            for block in &self.details.blocks {
                if let Some(caption) = &block.caption {
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(caption).font(caption_font()).color(heading),
                        )
                        .wrap(),
                    );
                }
                if block.link {
                    // The project's link look (`super::link`): the body's colour, underlined,
                    // the pointing hand on hover; wrapped like the paragraphs.
                    let clicked = ui
                        .add(
                            egui::Label::new(
                                RichText::new(&block.text)
                                    .font(body_font())
                                    .color(body)
                                    .underline(),
                            )
                            .wrap()
                            .sense(Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked();
                    response.push_if(clicked, ModeDetailsAction::OpenUrl(block.text.clone()));
                } else {
                    ui.add(
                        egui::Label::new(RichText::new(&block.text).font(body_font()).color(body))
                            .wrap(),
                    );
                }
            }
        });
        response
    }
}
