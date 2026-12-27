//! The dialog "Cable names" (Windows): the two switches of the names CrossFX gives VB-Audio's
//! virtual cable ([`crossfx_core::cable_names`]), what its devices are called now, and what they
//! were called before.
//!
//! "Cable names…" in Settings ▸ Audio opens it, while CrossFX stands on such a cable or has named
//! one, and so does the notice of the new names. It is drawn over Settings as "Device effects" is.

use super::mode_details::{self, BACKDROP_ALPHA, TEXT_INSET, text_width};
use super::settings::{SettingsAction, toggle_response};
use super::{ChromeResponse, DialogChrome, DialogResponse, TextButton, frame_rect, normal_font};
use crate::AssetCache;
use crate::theme::{FxColor, Palette};
use crossfx_core::cable_names::{CableNames, Refusal, Wish};
use crossfx_core::i18n::{tr, tr_args};
use egui::{
    Color32, CornerRadius, Id, Key, Modifiers, Rect, RichText, ScrollArea, Sense, Ui, UiBuilder,
    vec2,
};

/// The dialog's title.
pub const CABLE_NAMES_TITLE: &str = "Cable names";
/// The first switch.
pub const NAMES_SWITCH: &str = "Name the virtual cable CrossFX";
/// Each side by itself: with the microphone on no cable there is no "CrossFX Input" to look for.
pub const NAMES_NOTE: &str = "The device programs play into is called CrossFX Output while CrossFX \
                              uses the cable for the sound, and the one they record from CrossFX \
                              Input while it uses the cable for the microphone.";
/// The names follow the sound mode, and a program may keep a device by its name.
pub const BY_NAME_NOTE: &str =
    "When a name changes, choose the device once more in programs that remember it by its name.";
/// The second.
pub const BARE_SWITCH: &str = "Hide “VB-Audio Virtual Cable” too (not recommended)";
pub const BARE_NOTE: &str = "Programs that look for the cable by that name, CrossFX 1.2 and older \
                             among them, then no longer find it. Cables A to D and the Hi-Fi Cable \
                             keep that name.";
/// A device that has a new name: the new one and the old one.
pub const NOW_AND_BEFORE: &str = "%s, before: %s";
/// One whose name the user has changed since.
pub const USERS_NAME: &str = "%s: your own name, which CrossFX leaves as it is";
/// Which device to record from.
pub const RECORD_FROM: &str =
    "For your processed voice, choose this microphone in your call program: %s.";
pub const WAY_BACK: &str = "To have the old names back, clear the first box. Uninstalling CrossFX \
                            brings them back too.";
pub const NO_CABLE_NOW: &str = "CrossFX uses no VB-Audio virtual cable now.";
/// Why the names are not what the boxes say. The first box's change may have been made and only the
/// second's refused, so none of these says that nothing was changed.
pub const REFUSED_ADMINISTRATOR: &str = "Windows lets only an administrator make this change.";
pub const REFUSED_NOT_TAKEN: &str = "Windows did not take this change.";
pub const REFUSED_NO_RECORD: &str =
    "This change is not made: CrossFX could not write down the old name (%s).";
pub const REFUSED: &str = "This change failed: %s";
pub const AS_ADMINISTRATOR: &str = "Change as administrator…";
/// What came of the helper.
pub const HELPER_MISSING: &str =
    "That needs a CrossFX installed by its setup program or its .msi package.";
pub const HELPER_FAILED: &str = "The names could not be changed, even as administrator.";

const ROW_HEIGHT: f32 = 24.0;

/// What came of "Change as administrator…", where there is something to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperTrouble {
    Missing,
    Failed,
}

/// What the dialog says, filled in by the application while Settings is open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CableNamesPane {
    pub wish: Wish,
    pub names: CableNames,
    /// The helper is at work.
    pub busy: bool,
    pub trouble: Option<HelperTrouble>,
}

impl CableNamesPane {
    /// Whether Settings has a button for the dialog.
    #[must_use]
    pub fn offered(&self) -> bool {
        !self.names.sides.is_empty() || self.names.refused.is_some()
    }

    /// The devices' lines.
    #[must_use]
    pub fn devices(&self) -> Vec<String> {
        if self.names.sides.is_empty() {
            return vec![tr(NO_CABLE_NOW)];
        }
        self.names
            .sides
            .iter()
            .map(|side| {
                if side.users {
                    tr_args(USERS_NAME, &[&side.now])
                } else if side.now == side.before {
                    side.now.clone()
                } else {
                    tr_args(NOW_AND_BEFORE, &[&side.now, &side.before])
                }
            })
            .collect()
    }

    /// Why the names are not as the boxes say.
    #[must_use]
    pub fn refusal(&self) -> Option<String> {
        self.names.refused.as_ref().map(|refusal| match refusal {
            Refusal::AccessDenied => tr(REFUSED_ADMINISTRATOR),
            Refusal::NotTaken => tr(REFUSED_NOT_TAKEN),
            Refusal::NoJournal(why) => tr_args(REFUSED_NO_RECORD, &[why]),
            Refusal::Failed(why) => tr_args(REFUSED, &[why]),
        })
    }

    fn trouble(&self) -> Option<String> {
        self.trouble.map(|trouble| match trouble {
            HelperTrouble::Missing => tr(HELPER_MISSING),
            HelperTrouble::Failed => tr(HELPER_FAILED),
        })
    }
}

/// The dialog.
pub struct CableNamesDialog<'a> {
    pane: &'a CableNamesPane,
}

impl<'a> CableNamesDialog<'a> {
    #[must_use]
    pub const fn new(pane: &'a CableNamesPane) -> Self {
        Self { pane }
    }

    /// Draw the whole window into `outer`, which should be [`mode_details::WINDOW_SIZE`], over a
    /// backdrop that dims what is behind it and takes the pointer.
    pub fn show(
        self,
        ui: &mut Ui,
        outer: Rect,
        palette: Palette,
        assets: &mut AssetCache,
        id_salt: Id,
    ) -> DialogResponse<SettingsAction> {
        let id = id_salt.with("fx_cable_names");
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
        } = DialogChrome::titled(&tr(CABLE_NAMES_TITLE)).show(
            ui,
            outer,
            palette,
            assets,
            id.with("chrome"),
        );
        response.drag_started = drag_started;
        response.push_if(close_clicked, SettingsAction::CloseCableNames);
        // Taken, so that neither Settings nor the window acts on it too.
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        response.push_if(escape, SettingsAction::CloseCableNames);

        let inner = Rect::from_min_max(content.min + TEXT_INSET, content.max - TEXT_INSET);
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).id_salt(id.with("text")));
        child.set_clip_rect(inner);
        let mut text = ScrollArea::vertical()
            .id_salt(id.with("scroll"))
            .auto_shrink([false, false]);
        if mode_details::just_opened(ui, id.with("drawn")) {
            text = text.vertical_scroll_offset(0.0);
        }
        text.show(&mut child, |ui| {
            ui.set_width(text_width(content));
            ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
            self.body(ui, palette, id, &mut response);
        });
        response
    }

    fn body(
        &self,
        ui: &mut Ui,
        palette: Palette,
        id: Id,
        response: &mut DialogResponse<SettingsAction>,
    ) {
        let pane = self.pane;
        let strong = palette.color(FxColor::HighlightedText);
        let plain = palette.color(FxColor::DefaultText);
        let wish = pane.wish;
        for (salt, label, notes, on, enabled, turned) in [
            (
                "names",
                tr(NAMES_SWITCH),
                vec![tr(NAMES_NOTE), tr(BY_NAME_NOTE)],
                wish.names,
                !pane.busy,
                Wish {
                    names: !wish.names,
                    ..wish
                },
            ),
            (
                "bare",
                tr(BARE_SWITCH),
                vec![tr(BARE_NOTE)],
                wish.bare,
                !pane.busy && wish.names,
                Wish {
                    bare: !wish.bare,
                    ..wish
                },
            ),
        ] {
            let size = vec2(ui.available_width(), ROW_HEIGHT);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let toggle = toggle_response(ui, rect, &label, on, enabled, palette, id.with(salt));
            response.push_if(toggle.clicked(), SettingsAction::SetCableNames(turned));
            for note in notes {
                paragraph(ui, note, plain);
            }
            ui.add_space(8.0);
        }
        if let Some(refusal) = pane.refusal() {
            paragraph(ui, refusal, strong);
            if pane.names.refused == Some(Refusal::AccessDenied) && !pane.busy {
                administrator_button(ui, palette, id, response);
            }
        }
        if let Some(trouble) = pane.trouble() {
            paragraph(ui, trouble, strong);
        }
        ui.add_space(8.0);
        for device in pane.devices() {
            paragraph(ui, device, strong);
        }
        ui.add_space(8.0);
        if let Some(microphone) = &pane.names.microphone {
            paragraph(ui, tr_args(RECORD_FROM, &[microphone]), plain);
        }
        if pane.names.given().is_some() {
            paragraph(ui, tr(WAY_BACK), plain);
        }
    }
}

fn administrator_button(
    ui: &mut Ui,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let label = tr(AS_ADMINISTRATOR);
    let text = ui
        .painter()
        .layout_no_wrap(label.clone(), normal_font(), Color32::PLACEHOLDER)
        .size()
        .x;
    let size = vec2((text + ROW_HEIGHT).min(ui.available_width()), ROW_HEIGHT);
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let button = TextButton::new(&label).show(ui, rect, palette, id.with("administrator"));
    response.push_if(
        button.clicked(),
        SettingsAction::ChangeCableNamesAsAdministrator,
    );
}

fn paragraph(ui: &mut Ui, text: String, colour: Color32) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .font(mode_details::body_font())
                .color(colour),
        )
        .wrap(),
    );
}

#[cfg(test)]
#[path = "cable_names/tests.rs"]
mod tests;
