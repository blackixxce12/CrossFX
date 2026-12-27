//! The options of CrossFX's effect on one device: what in Windows stands in its way, what can be
//! changed about it, and the user's consent to each change by itself.
//!
//! Drawn over Settings like the Details dialog ([`super::mode_details`]). Nothing is ticked for
//! the user, and nothing in Windows changes before the button at the bottom is pressed and the
//! administrator prompt is answered. Every choice says beside it what it changes and what comes
//! back when CrossFX's effect is removed. What can be offered is the elevated helper's own answer
//! ([`crossfx_core::apo_offers`]); the controller asks it and carries the consent out.

use crossfx_core::apo::{MIC_APO, MicApo};
use crossfx_core::apo_offers::{Consent, DevicePlan, Missing, PlanFailure, PlanReading, Side};
use crossfx_core::apo_vendor::VendorMode;
use crossfx_core::audio_mode::InputReason;
use crossfx_core::i18n::{tr, tr_args};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Id, Key, Modifiers, Rect, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};

use super::mode_details::{BACKDROP_ALPHA, TEXT_INSET, body_font, just_opened, text_width};
use super::settings::{TICK_BOX_CORNER, TICK_BOX_GAP, TICK_BOX_SIDE};
use super::{ChromeResponse, DialogChrome, DialogResponse, TextButton, frame_rect, normal_font};
use crate::AssetCache;
use crate::modes::{
    APO_BUSY_TIP, APO_REMOVE, APO_SET_UP, WAITING_FOR_THE_ORIGINAL, apo_missing_notice,
    input_reason_label,
};
use crate::theme::{self, FxColor, Palette};

/// The window's title for a microphone.
pub const TITLE_MICROPHONE: &str = "Microphone effect options";
/// The window's title for a playback device.
pub const TITLE_OUTPUT: &str = "Output effect options";
/// Under the title.
pub const NOTHING_YET: &str = "Nothing changes in Windows until you press the button below and allow it as an administrator. Agree only to what you want.";
/// While the helper is asked.
pub const READING: &str = "Reading the device's settings in Windows…";
/// The helper of CrossFX `%s` is installed, which has none of this.
pub const OLD_HELPER: &str = "The installed setup helper is from CrossFX %s and does not know these options. Run CrossFX's setup program again.";
/// The helper gave no usable answer.
pub const UNREADABLE: &str = "CrossFX could not read the device's settings in Windows.";
/// The device is not there.
pub const NOT_CONNECTED: &str = "This device is not connected now.";
/// The effect is on the device.
pub const IS_SET_UP: &str = "CrossFX's effect is set up on this device.";
/// The effect is not on the device.
pub const IS_NOT_SET_UP: &str = "CrossFX's effect is not set up on this device yet.";

/// Caption: Windows' switch is off.
pub const ENHANCEMENTS_OFF: &str = "Audio enhancements are off";
const ENHANCEMENTS_OFF_WHY: &str =
    "While they are off, Windows runs no effect on this device, CrossFX's included.";
const ENHANCEMENTS_TICK: &str = "Turn on audio enhancements";
const ENHANCEMENTS_HINT: &str = "The maker's effects start too, if the device has any. Removing CrossFX's effect turns the enhancements off again.";
/// Caption: CrossFX has turned the switch on.
const ENHANCEMENTS_ON: &str = "Audio enhancements";
const ENHANCEMENTS_OURS: &str =
    "CrossFX turned them on. Removing CrossFX's effect turns them off again.";

const VENDOR_CAPTION: &str = "The maker's own effects";
const VENDOR_WHY: &str = "The microphone's maker has set up effects of its own. Choose how CrossFX's effect runs with them. Removing it brings the maker's settings back exactly as they were.";
const VENDOR_BESIDE: &str = "Together with the maker's effects";
const VENDOR_BESIDE_HINT: &str = "The voice may be cleaned twice. If Windows cannot run them together, it may turn off every effect of this microphone: then choose the other way.";
const VENDOR_INSTEAD: &str = "Instead of the maker's effect";
const VENDOR_INSTEAD_HINT: &str = "CrossFX's effect takes the maker's place. Effects that the maker has put elsewhere in Windows keep running.";

const RAW_CAPTION: &str = "Programs that ask for the raw microphone";
const RAW_TICK: &str = "Process programs that ask for the raw microphone";
const RAW_HINT: &str = "Such browsers and call programs usually remove noise and echo themselves, so the voice may be processed twice. Windows decides whether it runs the effect for them.";
const RAW_BESIDE: &str = "Not possible together with the maker's effects.";

const EXCLUSIVE_CAPTION: &str = "Exclusive control";
const EXCLUSIVE_WHY: &str =
    "A program that takes exclusive control of the device bypasses CrossFX's effect.";
const EXCLUSIVE_TICK: &str = "Don't let programs take exclusive control";
const EXCLUSIVE_HINT: &str = "Such programs then share the device, or cannot use it. Removing CrossFX's effect brings the setting back.";
const EXCLUSIVE_UNKNOWN: &str = "Windows does not say how this is set.";

const PORT_CAPTION: &str = "Known from another port";
const PORT_WHY: &str =
    "CrossFX's effect is set up on this microphone in the port it was in before: “%s”.";
/// The tick, and the button of the selector that leads here.
pub const PORT_TICK: &str = "Set up again on this port";
const PORT_HINT: &str = "With the same choices as there. The other port keeps its own.";

const NOT_POSSIBLE: &str = "Not possible on this device.";
/// The record of what CrossFX changed cannot be used.
const RECORD_UNREADABLE: &str = "CrossFX's record of what it changed in Windows cannot be read, so it changes nothing more here.";
/// The reason of a device the effect cannot be used on.
const UNFIT: &str = "CrossFX's effect cannot be used on this device.";

const NEEDS_ENHANCEMENTS: &str = "The effect cannot run until audio enhancements are on.";
const NEEDS_EFFECTS: &str = "Choose how to run with the maker's effects.";
const MAY_STOP: &str = "Sound and recording may stop briefly.";
const TAKE_BACK: &str = "“Remove APO…” brings back everything CrossFX changed on this device.";
/// The button for a device that is set up.
pub const APPLY: &str = "Apply…";
/// The button that leads here from the selector and the Microphone tab.
pub const OPTIONS: &str = "Options…";
const TRY_AGAIN: &str = "Try again";

const NOTE_DONE: &str = "Done: Windows now has what you chose.";
const NOTE_RESTART: &str = "Starts after Windows restarts";
const NOTE_OTHER_MICROPHONE: &str =
    "Another microphone is in use now. These are its options; choose again.";

/// The notice after a run whose choices Windows does not show: `%s` is the device.
pub const NOT_AS_ASKED_NOTICE: &str = "“%s” was not set up as you chose. Open its options in CrossFX's settings to see how it is set now.";
/// The notice after a run the helper could not carry out: `%s` is the device.
pub const NOT_POSSIBLE_NOTICE: &str =
    "“%s” could not be set up as you chose: its settings stay as they were.";
/// The notice after a run during which the microphone changed: `%s` is the one set up.
pub const OTHER_MICROPHONE_NOTICE: &str =
    "CrossFX's effect was set up on “%s”, but another microphone is in use now.";
/// The notice when the choices were refused: the helper knows none of them, or runs elsewhere.
pub const REFUSED_NOTICE: &str = "The setup helper refused the choices, so nothing was changed. Run CrossFX's setup program again.";

/// What became of the last press of the button, said in the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupNote {
    /// Carried out, and seen in Windows.
    Done,
    /// The device looked at is another one than a moment ago; the choices were let go of.
    OtherMicrophone,
    /// Something else, translated.
    Said(String),
}

/// What the dialog shows, kept by the controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectSetupView {
    /// Microphone or output.
    pub side: Side,
    /// The device's name as CrossFX shows it.
    pub name: String,
    /// The helper's word on the device.
    pub reading: PlanReading,
    /// What the user has ticked, and not yet asked for.
    pub ticked: Consent,
    /// What became of the last press.
    pub note: Option<SetupNote>,
}

/// What the dialog asks of its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectSetupAction {
    /// The ✕ or Escape.
    Close,
    /// The choices are these now; nothing is carried out.
    Tick(Consent),
    /// Carry the choices out.
    Apply,
    /// Read the plan again.
    Reread,
    /// Remove CrossFX's effect, which brings everything back.
    Remove,
}

/// One paragraph or choice of the dialog, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A caption over what follows.
    Caption(String),
    /// A paragraph.
    Text(String),
    /// A choice: its label, whether it is on, what a click makes of the ticks — `None` while it
    /// is out of use — and whether it is one of several.
    Choice {
        /// The label.
        label: String,
        /// On.
        on: bool,
        /// The ticks after a click.
        click: Option<Consent>,
        /// Drawn as a radio.
        radio: bool,
    },
}

/// The dialog's title.
#[must_use]
pub fn title(side: Side) -> String {
    match side {
        Side::Microphone => tr(TITLE_MICROPHONE),
        Side::Output => tr(TITLE_OUTPUT),
    }
}

/// The label of why the effect cannot be used on `device`.
#[must_use]
pub fn unfit_label(device: &DevicePlan) -> String {
    match device.reason.as_deref() {
        Some("settings_unreadable") => tr(RECORD_UNREADABLE),
        Some(reason) => match InputReason::from_endpoint_code(reason) {
            InputReason::Ineligible => tr(UNFIT),
            known => input_reason_label(known),
        },
        None => tr(NOT_POSSIBLE),
    }
}

/// What the dialog says about `device`, and offers.
#[must_use]
pub fn items(device: &DevicePlan, ticked: &Consent, mic_apo: MicApo) -> Vec<Item> {
    let caption = |text: &str| Item::Caption(tr(text));
    let text = |text: &str| Item::Text(tr(text));
    let offers = &device.offers;
    let mut out = vec![text(if device.listed {
        IS_SET_UP
    } else {
        IS_NOT_SET_UP
    })];
    if device.restart_pending {
        out.push(text(NOTE_RESTART));
    }

    if offers.enhancements.off {
        out.push(caption(ENHANCEMENTS_OFF));
        out.push(text(ENHANCEMENTS_OFF_WHY));
        out.push(Item::Choice {
            label: tr(ENHANCEMENTS_TICK),
            on: ticked.enhancements,
            click: offers.enhancements.can_turn_on.then_some(Consent {
                enhancements: !ticked.enhancements,
                ..*ticked
            }),
            radio: false,
        });
        out.push(if offers.enhancements.can_turn_on {
            text(ENHANCEMENTS_HINT)
        } else {
            Item::Text(unfit_label(device))
        });
    } else if offers.enhancements.changed_by_crossfx {
        out.push(caption(ENHANCEMENTS_ON));
        out.push(text(ENHANCEMENTS_OURS));
    }

    if let Some(port) = &offers.previous_port {
        out.push(caption(PORT_CAPTION));
        out.push(Item::Text(tr_args(PORT_WHY, &[&port.name])));
        out.push(Item::Choice {
            label: tr(PORT_TICK),
            on: ticked.previous_port,
            click: Some(Consent {
                previous_port: !ticked.previous_port,
                ..*ticked
            }),
            radio: false,
        });
        out.push(text(PORT_HINT));
    }

    let after = device.effects_after(ticked);
    if let Some(vendor) = offers
        .vendor_effects
        .as_ref()
        .filter(|vendor| vendor.present)
    {
        out.push(caption(VENDOR_CAPTION));
        out.push(text(VENDOR_WHY));
        for (mode, label, hint) in [
            (VendorMode::Beside, VENDOR_BESIDE, VENDOR_BESIDE_HINT),
            (VendorMode::Instead, VENDOR_INSTEAD, VENDOR_INSTEAD_HINT),
        ] {
            let possible = vendor.allows(mode);
            out.push(Item::Choice {
                label: tr(label),
                on: after == Some(mode),
                click: possible.then_some(Consent {
                    effects: Some(mode),
                    // A tick for RAW would silently go nowhere beside the maker's effects.
                    raw: ticked.raw.filter(|&on| !on || mode != VendorMode::Beside),
                    ..*ticked
                }),
                radio: true,
            });
            out.push(text(if possible { hint } else { NOT_POSSIBLE }));
        }
    }

    if device.shows_raw(mic_apo)
        && let Some(raw) = &offers.raw
    {
        let beside = after == Some(VendorMode::Beside);
        let on = !beside && ticked.raw.unwrap_or(raw.on);
        let possible = !beside && (on || device.can_raw(ticked, mic_apo));
        out.push(caption(RAW_CAPTION));
        out.push(Item::Choice {
            label: tr(RAW_TICK),
            on,
            click: possible.then_some(Consent {
                raw: Some(!on),
                ..*ticked
            }),
            radio: false,
        });
        out.push(text(if beside {
            RAW_BESIDE
        } else if possible {
            RAW_HINT
        } else {
            NOT_POSSIBLE
        }));
    }

    out.push(caption(EXCLUSIVE_CAPTION));
    out.push(text(EXCLUSIVE_WHY));
    let on = ticked
        .exclusive_blocked
        .unwrap_or(offers.exclusive.blocked());
    let known = offers.exclusive.allowed.is_some();
    let possible = known && (on || offers.exclusive.blocked() || offers.exclusive.available);
    out.push(Item::Choice {
        label: tr(EXCLUSIVE_TICK),
        on,
        click: possible.then_some(Consent {
            exclusive_blocked: Some(!on),
            ..*ticked
        }),
        radio: false,
    });
    out.push(text(if possible {
        EXCLUSIVE_HINT
    } else if known {
        NOT_POSSIBLE
    } else {
        EXCLUSIVE_UNKNOWN
    }));

    if device.listed {
        out.push(text(TAKE_BACK));
    }
    out
}

/// The line over the button: what is still missing for it, or what pressing it does.
#[must_use]
pub fn footnote(device: &DevicePlan, request: &Result<Consent, Missing>) -> Option<String> {
    match request {
        Ok(asked) => asked.restarts_audio(device).then(|| tr(MAY_STOP)),
        Err(Missing::Device) => Some(tr(NOT_CONNECTED)),
        Err(Missing::Enhancements) => Some(tr(NEEDS_ENHANCEMENTS)),
        Err(Missing::Effects) => Some(tr(NEEDS_EFFECTS)),
        Err(Missing::Refused) => Some(unfit_label(device)),
        Err(Missing::Change) => None,
    }
}

/// Why there is nothing to show, translated.
#[must_use]
pub fn failure_label(failure: &PlanFailure) -> String {
    match failure {
        PlanFailure::Missing => apo_missing_notice(),
        PlanFailure::OldHelper(version) => tr_args(OLD_HELPER, &[version]),
        PlanFailure::Unreadable => tr(UNREADABLE),
    }
}

/// The dialog.
pub struct EffectSetupDialog<'a> {
    view: &'a EffectSetupView,
    busy: bool,
    original_running: bool,
}

impl<'a> EffectSetupDialog<'a> {
    /// The dialog of `view`; `busy` while the elevated helper runs, `original_running` while the
    /// original FxSound does, beside which a device that is set up is not set up anew.
    #[must_use]
    pub const fn new(view: &'a EffectSetupView, busy: bool, original_running: bool) -> Self {
        Self {
            view,
            busy,
            original_running,
        }
    }

    /// Draw the whole window into `outer`, over a backdrop that dims what is behind it and takes
    /// the pointer.
    pub fn show(
        self,
        ui: &mut Ui,
        outer: Rect,
        palette: Palette,
        assets: &mut AssetCache,
        id_salt: Id,
    ) -> DialogResponse<EffectSetupAction> {
        let id = id_salt.with("fx_effect_setup");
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
        } = DialogChrome::titled(&title(self.view.side)).show(
            ui,
            outer,
            palette,
            assets,
            id.with("chrome"),
        );
        response.drag_started = drag_started;
        response.push_if(close_clicked, EffectSetupAction::Close);
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        response.push_if(escape, EffectSetupAction::Close);

        let inner = Rect::from_min_max(content.min + TEXT_INSET, content.max - TEXT_INSET);
        let device = match &self.view.reading {
            PlanReading::Device(device) => device.as_ref().as_ref(),
            _ => None,
        };
        let request = device.map(|device| device.request(&self.view.ticked, MIC_APO));
        let text_bottom = self.buttons(
            ui,
            inner,
            device.zip(request.as_ref()),
            palette,
            id,
            &mut response,
        );

        let text_inner = Rect::from_min_max(inner.min, pos2(inner.right(), text_bottom));
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(text_inner)
                .id_salt(id.with("text")),
        );
        child.set_clip_rect(text_inner);
        let mut area = ScrollArea::vertical()
            .id_salt(id.with("scroll"))
            .auto_shrink([false, false]);
        if just_opened(ui, id.with("drawn")) {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show(&mut child, |ui| {
            ui.set_width(text_width(content));
            ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
            let heading = palette.color(FxColor::HighlightedText);
            let paragraph = |ui: &mut Ui, text: &str| {
                let text = RichText::new(text)
                    .font(body_font())
                    .color(palette.color(FxColor::DefaultText));
                ui.add(egui::Label::new(text).wrap());
            };
            ui.add(
                egui::Label::new(
                    RichText::new(&self.view.name)
                        .font(normal_font())
                        .color(heading),
                )
                .wrap(),
            );
            if let Some(note) = &self.view.note {
                let text = match note {
                    SetupNote::Done => tr(NOTE_DONE),
                    SetupNote::OtherMicrophone => tr(NOTE_OTHER_MICROPHONE),
                    SetupNote::Said(text) => text.clone(),
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .font(theme::semibold(14.0))
                            .color(heading),
                    )
                    .wrap(),
                );
            }
            let device = match &self.view.reading {
                PlanReading::Unknown | PlanReading::Reading => {
                    paragraph(ui, &tr(READING));
                    return;
                }
                PlanReading::Failed(failure) => {
                    paragraph(ui, &failure_label(failure));
                    return;
                }
                PlanReading::Device(device) => match device.as_ref() {
                    Some(device) if device.connected() => device,
                    _ => {
                        paragraph(ui, &tr(NOT_CONNECTED));
                        return;
                    }
                },
            };
            paragraph(ui, &tr(NOTHING_YET));
            for (index, item) in items(device, &self.view.ticked, MIC_APO)
                .into_iter()
                .enumerate()
            {
                match item {
                    Item::Caption(text) => {
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(text)
                                    .font(theme::semibold(14.0))
                                    .color(heading),
                            )
                            .wrap(),
                        );
                    }
                    Item::Text(text) => paragraph(ui, &text),
                    Item::Choice {
                        label,
                        on,
                        click,
                        radio,
                    } => {
                        let click = click.filter(|_| !self.busy);
                        let id = id.with(("choice", index));
                        if choice(ui, &label, on, click.is_some(), radio, palette, id)
                            && let Some(ticked) = click
                        {
                            response.push(EffectSetupAction::Tick(ticked));
                        }
                    }
                }
            }
        });
        response
    }

    /// The row of buttons at the bottom and the line over it; returns where the text ends.
    fn buttons(
        &self,
        ui: &mut Ui,
        inner: Rect,
        device: Option<(&DevicePlan, &Result<Consent, Missing>)>,
        palette: Palette,
        id: Id,
        response: &mut DialogResponse<EffectSetupAction>,
    ) -> f32 {
        let height = 24.0;
        let top = inner.bottom() - height;
        let width = |ui: &Ui, label: &str| {
            let text = ui
                .painter()
                .layout_no_wrap(label.to_owned(), normal_font(), Color32::PLACEHOLDER)
                .size()
                .x;
            (text + height).min((inner.width() - 12.0) / 2.0)
        };
        let place =
            |left: f32, width: f32| Rect::from_min_size(pos2(left, top), vec2(width, height));
        let failed = matches!(
            &self.view.reading,
            PlanReading::Failed(_) | PlanReading::Device(_)
        ) && device.is_none_or(|(device, _)| !device.connected());
        if failed {
            let label = tr(TRY_AGAIN);
            let rect = place(inner.left(), width(ui, &label));
            if TextButton::new(&label)
                .enabled(!self.busy)
                .show(ui, rect, palette, id.with("again"))
                .clicked()
            {
                response.push(EffectSetupAction::Reread);
            }
            return top - 8.0;
        }
        let Some((device, request)) = device else {
            return inner.bottom();
        };
        let label = if device.listed {
            tr(APPLY)
        } else {
            tr(APO_SET_UP)
        };
        let original = device.listed && self.original_running;
        let button = TextButton::new(&label)
            .enabled(request.is_ok() && !self.busy && !original)
            .show(
                ui,
                place(inner.left(), width(ui, &label)),
                palette,
                id.with("apply"),
            );
        if button.clicked() && request.is_ok() && !self.busy && !original {
            response.push(EffectSetupAction::Apply);
        }
        if device.listed {
            let label = tr(APO_REMOVE);
            let width = width(ui, &label);
            let button = TextButton::new(&label).enabled(!self.busy).show(
                ui,
                place(inner.right() - width, width),
                palette,
                id.with("remove"),
            );
            if button.clicked() && !self.busy {
                response.push(EffectSetupAction::Remove);
            }
        }
        let line = if self.busy {
            Some(tr(APO_BUSY_TIP))
        } else if original {
            Some(tr(WAITING_FOR_THE_ORIGINAL))
        } else {
            footnote(device, request)
        };
        let Some(line) = line else {
            return top - 8.0;
        };
        let galley = ui.painter().layout(
            line,
            body_font(),
            palette.color(FxColor::HintText),
            inner.width(),
        );
        let line_top = top - 8.0 - galley.size().y;
        ui.painter()
            .galley(pos2(inner.left(), line_top), galley, Color32::PLACEHOLDER);
        line_top - 8.0
    }
}

/// A tick box or a radio with a label that wraps. Returns whether it was clicked.
fn choice(
    ui: &mut Ui,
    label: &str,
    on: bool,
    enabled: bool,
    radio: bool,
    palette: Palette,
    id: Id,
) -> bool {
    let colour = palette.color(if enabled {
        FxColor::HighlightedText
    } else {
        FxColor::HintText
    });
    let left = TICK_BOX_SIDE + TICK_BOX_GAP;
    let width = ui.available_width();
    let galley = ui
        .painter()
        .layout(label.to_owned(), normal_font(), colour, width - left);
    let height = galley.size().y.max(TICK_BOX_SIDE) + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let box_ = Align2::LEFT_CENTER.align_size_within_rect(Vec2::splat(TICK_BOX_SIDE), rect);
    let stroke = Stroke::new(1.5, colour);
    if radio {
        ui.painter()
            .circle_stroke(box_.center(), TICK_BOX_SIDE / 2.0 - 0.75, stroke);
        if on {
            ui.painter()
                .circle_filled(box_.center(), TICK_BOX_SIDE / 2.0 - 4.5, colour);
        }
    } else {
        ui.painter().rect_stroke(
            box_,
            CornerRadius::same(TICK_BOX_CORNER as u8),
            stroke,
            StrokeKind::Inside,
        );
        if on {
            let tick = box_.shrink(4.0);
            let elbow = pos2(
                tick.left() + tick.width() * 0.36,
                tick.top() + tick.height() * 0.82,
            );
            let stroke = Stroke::new(2.0, colour);
            ui.painter()
                .line_segment([pos2(tick.left(), tick.center().y), elbow], stroke);
            ui.painter()
                .line_segment([elbow, pos2(tick.right(), tick.top())], stroke);
        }
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(TICK_BOX_CORNER as u8),
            Stroke::new(1.0, colour),
            StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        pos2(rect.left() + left, rect.center().y - galley.size().y / 2.0),
        galley,
        colour,
    );
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::apo_offers::{
        EnhancementsOffer, ExclusiveOffer, Offers, PreviousPort, RawOffer, VendorOffer,
    };

    fn device(vendor: bool, off: bool, listed: bool) -> DevicePlan {
        DevicePlan {
            guid: "{11111111-1111-4111-8111-111111111111}".to_owned(),
            name: "Microphone".to_owned(),
            eligible: !vendor && !off,
            reason: None,
            listed,
            restart_pending: false,
            offers: Offers {
                connected: Some(true),
                vendor_effects: Some(VendorOffer {
                    present: vendor,
                    mode: None,
                    beside: vendor,
                    instead: vendor,
                }),
                raw: Some(RawOffer {
                    on: false,
                    available: true,
                    reason: None,
                }),
                enhancements: EnhancementsOffer {
                    off,
                    can_turn_on: off,
                    changed_by_crossfx: false,
                },
                exclusive: ExclusiveOffer {
                    allowed: Some(true),
                    blocked_by_crossfx: false,
                    available: true,
                },
                previous_port: None,
            },
        }
    }

    /// The labels of the choices, on or off, and what a click on each makes of the ticks.
    fn choices(device: &DevicePlan, ticked: &Consent) -> Vec<(String, bool, Option<Consent>)> {
        items(device, ticked, MIC_APO)
            .into_iter()
            .filter_map(|item| match item {
                Item::Choice {
                    label, on, click, ..
                } => Some((label, on, click)),
                _ => None,
            })
            .collect()
    }

    fn says(device: &DevicePlan, text: &str) -> bool {
        items(device, &Consent::default(), MIC_APO).contains(&Item::Text(text.to_owned()))
    }

    #[test]
    fn nothing_is_ticked_for_the_user_and_every_choice_changes_only_itself() {
        let device = device(true, true, false);
        let nothing = Consent::default();
        let choices = choices(&device, &nothing);
        let labels: Vec<&str> = choices.iter().map(|(label, ..)| label.as_str()).collect();
        assert_eq!(
            labels,
            [
                ENHANCEMENTS_TICK,
                VENDOR_BESIDE,
                VENDOR_INSTEAD,
                RAW_TICK,
                EXCLUSIVE_TICK
            ]
        );
        assert!(choices.iter().all(|(_, on, _)| !on));
        let made: Vec<Consent> = choices.iter().filter_map(|(.., click)| *click).collect();
        assert_eq!(
            made,
            [
                Consent {
                    enhancements: true,
                    ..nothing
                },
                Consent {
                    effects: Some(VendorMode::Beside),
                    ..nothing
                },
                Consent {
                    effects: Some(VendorMode::Instead),
                    ..nothing
                },
                Consent {
                    raw: Some(true),
                    ..nothing
                },
                Consent {
                    exclusive_blocked: Some(true),
                    ..nothing
                },
            ]
        );
    }

    #[test]
    fn raw_is_out_of_use_beside_the_makers_effects_and_absent_where_the_effect_refuses_it() {
        let device = device(true, false, false);
        let beside = Consent {
            effects: Some(VendorMode::Beside),
            ..Consent::default()
        };
        let raw = |ticked: &Consent| {
            choices(&device, ticked)
                .into_iter()
                .find(|(label, ..)| label == RAW_TICK)
        };
        assert_eq!(raw(&beside), Some((RAW_TICK.to_owned(), false, None)));
        // Going over to "together" lets go of a tick for RAW, instead of refusing it later.
        let instead_raw = Consent {
            effects: Some(VendorMode::Instead),
            raw: Some(true),
            ..Consent::default()
        };
        assert_eq!(raw(&instead_raw).map(|(_, on, _)| on), Some(true));
        let clicked = choices(&device, &instead_raw)
            .into_iter()
            .find(|(label, ..)| label == VENDOR_BESIDE)
            .and_then(|(.., click)| click);
        assert_eq!(clicked, Some(beside));
        // An output has no such choice at all.
        let mut output = device.clone();
        output.offers.raw = None;
        output.offers.vendor_effects = None;
        let labels: Vec<String> = choices(&output, &Consent::default())
            .into_iter()
            .map(|(label, ..)| label)
            .collect();
        assert_eq!(labels, [EXCLUSIVE_TICK]);
    }

    #[test]
    fn it_says_what_is_taken_back_and_what_is_in_the_way() {
        let mut set_up = device(false, false, true);
        set_up.offers.enhancements.changed_by_crossfx = true;
        assert!(says(&set_up, IS_SET_UP) && says(&set_up, TAKE_BACK));
        assert!(says(&set_up, ENHANCEMENTS_OURS));
        let mut fresh = device(true, true, false);
        assert!(says(&fresh, IS_NOT_SET_UP) && !says(&fresh, TAKE_BACK));
        assert!(says(&fresh, ENHANCEMENTS_HINT) && says(&fresh, VENDOR_WHY));
        fresh.offers.previous_port = Some(PreviousPort {
            guid: String::new(),
            name: "USB".to_owned(),
        });
        assert!(says(&fresh, &tr_args(PORT_WHY, &["USB"])));

        let foot = |device: &DevicePlan, ticked: Consent| {
            footnote(device, &device.request(&ticked, MIC_APO))
        };
        let fresh = device(true, true, false);
        assert_eq!(
            foot(&fresh, Consent::default()).as_deref(),
            Some(NEEDS_ENHANCEMENTS)
        );
        let on = Consent {
            enhancements: true,
            ..Consent::default()
        };
        assert_eq!(foot(&fresh, on).as_deref(), Some(NEEDS_EFFECTS));
        assert_eq!(
            foot(&device(false, false, false), Consent::default()).as_deref(),
            Some(MAY_STOP)
        );
        assert_eq!(foot(&set_up, Consent::default()), None);
        let mut damaged = device(true, false, false);
        damaged.reason = Some("settings_unreadable".to_owned());
        damaged.offers.vendor_effects = Some(VendorOffer {
            present: true,
            ..VendorOffer::default()
        });
        assert_eq!(
            foot(&damaged, Consent::default()).as_deref(),
            Some(RECORD_UNREADABLE)
        );
        assert!(failure_label(&PlanFailure::OldHelper("1.2.2".to_owned())).contains("1.2.2"));
    }
}
