//! The dialog "Device effects" (Windows): what Windows and the devices' makers do to the sound
//! beside CrossFX, and what is worth changing ([`crossfx_core::enhancers`]).
//!
//! "Device effects…" in Settings ▸ Audio opens it, and the notice of a finding. It is drawn over
//! Settings as the sound modes' Details dialog is ([`super::mode_details`]), with the same size,
//! chrome and scrolling. Top to bottom:
//!
//! 1. where spatial sound goes on and where it stays off, with the user's own devices' names;
//! 2. a line for the real device and one for the virtual one, and the microphone while Voice
//!    Clarity is on there;
//! 3. under the device it is about, each finding: a notice's with "Open Windows settings" and
//!    "Keep", until it is kept; a remark's as one sentence.
//!
//! What is not known, or has nothing to say, is left out: there is no "none". CrossFX changes none
//! of this; the button opens the device's page in Windows' settings.

use super::mode_details::{self, BACKDROP_ALPHA, TEXT_INSET, text_width};
use super::settings::SettingsAction;
use super::{ChromeResponse, DialogChrome, DialogResponse, TextButton, frame_rect, normal_font};
use crate::AssetCache;
use crate::state::OPEN_WINDOWS_SETTINGS;
use crate::theme::{FxColor, Palette};
use crossfx_core::DeviceDirection;
use crossfx_core::enhancers::{
    DeviceEffects, EffectFacts, Finding, FindingId, OutputFacts, SPATIAL_PLACE, ShownKind, Spatial,
    SpatialPlace, VoiceClarity,
};
use crossfx_core::i18n::{tr, tr_args};
use egui::{
    Color32, CornerRadius, Id, Key, Modifiers, Rect, RichText, ScrollArea, Sense, Ui, UiBuilder,
    vec2,
};

/// The dialog's title.
pub const DEVICE_EFFECTS_TITLE: &str = "Device effects";
/// Where nothing is known yet: no lane runs, or Windows has not answered.
pub const NOTHING_KNOWN: &str = "Nothing is known about your devices' effects yet.";

/// The rule, with the device where spatial sound goes on and the one where it stays off.
pub const SPATIAL_RULE: &str = "Switch spatial sound on at %s and leave it off at %s.";
/// Its price while spatial sound belongs on the real device, with the virtual one's name.
pub const SPATIAL_RULE_PRICE: &str = "Games and films in 5.1 or 7.1 then reach you as stereo. If \
                                      that matters to you, try switching it on only at %s.";

pub const SPATIAL_OFF: &str = "spatial sound off";
pub const SPATIAL_FORMAT: &str = "spatial sound: %s";
pub const SPATIAL_ON: &str = "spatial sound on";
pub const WORKING_NOW: &str = "working now: %s";
pub const INSTALLED: &str = "installed effects: %s";
pub const DEVICE_EFFECTS_REMARK: &str = "If the sound is harsh or its volume jumps, try switching \
                                         these effects off in the program of the device's maker.";

pub const CLARITY_FOR_OTHERS: &str =
    "Voice Clarity is on for other programs; CrossFX takes this microphone without it";
pub const CLARITY_ON: &str = "Voice Clarity is on";

pub const SPATIAL_TWICE: &str = "Spatial sound is on at both %s and %s. Switch it off at %s.";
/// What Windows reports, and no more: whether Voice Clarity runs in a stream CrossFX's effect is
/// on is not known.
pub const VOICE_TWICE: &str = "Windows reports Voice Clarity on for the microphone %s, so the \
                               voice may be cleaned twice. Switch Voice Clarity off for it.";
pub const SPATIAL_OTHER_PLACE: &str = "Spatial sound is on at %s. If you don't like the sound, \
                                       switch it off there and on at %s.";
pub const VOICE_CABLE: &str = "Voice Clarity is on at %s, so the voice may be cleaned twice.";

/// The button that keeps a finding as it is.
pub const KEEP: &str = "Keep";
/// What to do on the page [`OPEN_WINDOWS_SETTINGS`] opens.
pub const SWITCH_SPATIAL_OFF: &str = "Switch spatial sound off there.";
pub const SWITCH_CLARITY_OFF: &str = "Switch Voice Clarity off there.";

const BUTTON_HEIGHT: f32 = 24.0;
const BUTTON_GAP: f32 = 10.0;

/// A finding as the dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownFinding {
    pub finding: Finding,
    /// The user chose "Keep".
    pub kept: bool,
}

/// What the dialog says, filled in by the application while Settings is open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceEffectsPane {
    pub effects: DeviceEffects,
    pub findings: Vec<ShownFinding>,
    /// "Open Windows settings" opens the device's own page (Windows 11), not the list of devices.
    pub own_page: bool,
}

/// One paragraph of the dialog, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// The rule, set apart.
    Rule(String),
    /// A device's line, which opens its part.
    Device(String),
    Text(String),
    /// The two buttons of a finding, with what to do on the page the first one opens.
    Buttons(Finding, String),
}

/// What `finding` says in the dialog, and as a notice; `None` without the names it needs.
#[must_use]
pub fn finding_text(effects: &DeviceEffects, finding: &Finding) -> Option<String> {
    finding_text_at(SPATIAL_PLACE, effects, finding)
}

fn finding_text_at(
    place: SpatialPlace,
    effects: &DeviceEffects,
    finding: &Finding,
) -> Option<String> {
    let spatial = || {
        let (on, off) = place.on_and_off(&effects.lanes)?;
        let facts = effects.facts.as_ref()?;
        Some((
            facts.output(on)?.label.as_str(),
            facts.output(off)?.label.as_str(),
        ))
    };
    Some(match finding.id {
        FindingId::SpatialTwice => {
            let (on, off) = spatial()?;
            tr_args(SPATIAL_TWICE, &[on, off, off])
        }
        FindingId::SpatialOtherPlace => {
            let (on, off) = spatial()?;
            tr_args(SPATIAL_OTHER_PLACE, &[off, on])
        }
        FindingId::VoiceTwice => tr_args(VOICE_TWICE, &[&finding.label]),
        FindingId::VoiceCable => tr_args(VOICE_CABLE, &[&finding.label]),
        FindingId::DeviceEffects => tr(DEVICE_EFFECTS_REMARK),
    })
}

impl DeviceEffectsPane {
    /// The dialog's paragraphs.
    #[must_use]
    pub fn blocks(&self) -> Vec<Block> {
        self.blocks_at(SPATIAL_PLACE)
    }

    fn blocks_at(&self, place: SpatialPlace) -> Vec<Block> {
        let mut blocks = Vec::new();
        if let Some(facts) = &self.effects.facts {
            self.outputs(place, facts, &mut blocks);
            self.microphone(place, facts, &mut blocks);
        }
        if blocks.is_empty() {
            blocks.push(Block::Text(tr(NOTHING_KNOWN)));
        }
        blocks
    }

    fn outputs(&self, place: SpatialPlace, facts: &EffectFacts, blocks: &mut Vec<Block>) {
        let lanes = &self.effects.lanes;
        let output = |id: &Option<String>| id.as_deref().and_then(|id| facts.output(id));
        let (real, virtual_device) = (output(&lanes.real), output(&lanes.virtual_output));
        // Without a word on spatial sound from either device, as on Windows before 1809, no rule.
        if let (Some(real), Some(virtual_device)) = (real, virtual_device)
            && (real.spatial.is_some() || virtual_device.spatial.is_some())
        {
            let (on, off) = match place {
                SpatialPlace::Real => (real, virtual_device),
                SpatialPlace::Virtual => (virtual_device, real),
            };
            blocks.push(Block::Rule(tr_args(SPATIAL_RULE, &[&on.label, &off.label])));
            if place == SpatialPlace::Real && lanes.virtual_channels == Some(2) {
                blocks.push(Block::Text(tr_args(
                    SPATIAL_RULE_PRICE,
                    &[&virtual_device.label],
                )));
            }
        }
        if let Some(real) = real {
            blocks.extend(output_line(real, true));
            self.findings(place, &[FindingId::DeviceEffects], blocks);
        }
        if let Some(virtual_device) = virtual_device {
            blocks.extend(output_line(virtual_device, false));
        }
        self.findings(
            place,
            &[FindingId::SpatialTwice, FindingId::SpatialOtherPlace],
            blocks,
        );
    }

    fn microphone(&self, place: SpatialPlace, facts: &EffectFacts, blocks: &mut Vec<Block>) {
        let lanes = &self.effects.lanes;
        if let Some(microphone) = lanes
            .microphone
            .as_deref()
            .and_then(|id| facts.microphone(id))
            .filter(|microphone| microphone.voice_clarity == Some(VoiceClarity::Enabled))
        {
            let clarity = if lanes.raw == Some(true) {
                tr(CLARITY_FOR_OTHERS)
            } else {
                tr(CLARITY_ON)
            };
            blocks.push(Block::Device(format!("{}: {clarity}", microphone.label)));
        }
        self.findings(
            place,
            &[FindingId::VoiceTwice, FindingId::VoiceCable],
            blocks,
        );
    }

    /// The findings of `ids`, in that order.
    fn findings(&self, place: SpatialPlace, ids: &[FindingId], blocks: &mut Vec<Block>) {
        for id in ids {
            for ShownFinding { finding, kept } in &self.findings {
                if finding.id != *id {
                    continue;
                }
                let Some(text) = finding_text_at(place, &self.effects, finding) else {
                    continue;
                };
                blocks.push(Block::Text(text));
                let there = match id {
                    FindingId::SpatialTwice => tr(SWITCH_SPATIAL_OFF),
                    FindingId::VoiceTwice => tr(SWITCH_CLARITY_OFF),
                    _ => continue,
                };
                if !kept {
                    // A list of devices opens on no device in particular: the name goes first.
                    let there = if self.own_page {
                        there
                    } else {
                        format!("{}. {there}", self.label(&finding.change))
                    };
                    blocks.push(Block::Buttons(finding.clone(), there));
                }
            }
        }
    }

    fn label(&self, id: &str) -> &str {
        let facts = self.effects.facts.as_ref();
        facts
            .and_then(|facts| facts.output(id).map(|output| &output.label))
            .or_else(|| facts.and_then(|facts| facts.microphone(id).map(|found| &found.label)))
            .map_or("", String::as_str)
    }
}

/// `output`'s line: its spatial sound, and with `effects` the effects that run and whose effects
/// are installed. `None` while nothing of it is known.
fn output_line(output: &OutputFacts, effects: bool) -> Option<Block> {
    let mut parts = Vec::new();
    match output.spatial {
        Some(Spatial::Off) => parts.push(tr(SPATIAL_OFF)),
        Some(Spatial::On(Some(format))) => parts.push(tr_args(SPATIAL_FORMAT, &[format])),
        Some(Spatial::On(None)) => parts.push(tr(SPATIAL_ON)),
        None => {}
    }
    if effects {
        let kinds: Vec<String> = output.shown_kinds().into_iter().map(kind_word).collect();
        if !kinds.is_empty() {
            parts.push(tr_args(WORKING_NOW, &[&kinds.join(", ")]));
        }
        if !output.products.is_empty() {
            parts.push(tr_args(INSTALLED, &[&output.products.join(", ")]));
        }
    }
    (!parts.is_empty()).then(|| Block::Device(format!("{}: {}", output.label, parts.join("; "))))
}

fn kind_word(kind: ShownKind) -> String {
    match kind {
        ShownKind::Equalizer => tr("equaliser"),
        ShownKind::VolumeLevelling => tr("volume levelling"),
        ShownKind::BassBoost => tr("bass boost"),
        ShownKind::VirtualSurround => tr("virtual surround"),
    }
}

/// The dialog.
pub struct DeviceEffectsDialog<'a> {
    pane: &'a DeviceEffectsPane,
}

impl<'a> DeviceEffectsDialog<'a> {
    #[must_use]
    pub fn new(pane: &'a DeviceEffectsPane) -> Self {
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
        let id = id_salt.with("fx_device_effects");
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
        } = DialogChrome::titled(&tr(DEVICE_EFFECTS_TITLE)).show(
            ui,
            outer,
            palette,
            assets,
            id.with("chrome"),
        );
        response.drag_started = drag_started;
        response.push_if(close_clicked, SettingsAction::CloseDeviceEffects);
        // Taken, so that neither Settings nor the window acts on it too.
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        response.push_if(escape, SettingsAction::CloseDeviceEffects);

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
            for block in self.pane.blocks() {
                match block {
                    Block::Rule(text) => {
                        ui.add(
                            egui::Label::new(
                                RichText::new(text)
                                    .font(normal_font())
                                    .color(palette.color(FxColor::HighlightedText)),
                            )
                            .wrap(),
                        );
                    }
                    Block::Device(text) => {
                        ui.add_space(12.0);
                        paragraph(ui, text, palette.color(FxColor::HighlightedText));
                    }
                    Block::Text(text) => {
                        paragraph(ui, text, palette.color(FxColor::DefaultText));
                    }
                    Block::Buttons(finding, there) => {
                        buttons(ui, &finding, &there, palette, id, &mut response);
                    }
                }
            }
        });
        response
    }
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

/// "Open Windows settings" and "Keep", side by side or one under the other where a language is too
/// long for that, and `there`, what to do on the page the first one opens.
fn buttons(
    ui: &mut Ui,
    finding: &Finding,
    there: &str,
    palette: Palette,
    id: Id,
    response: &mut DialogResponse<SettingsAction>,
) {
    let direction = match finding.id {
        FindingId::VoiceTwice | FindingId::VoiceCable => DeviceDirection::Input,
        _ => DeviceDirection::Output,
    };
    let id = id.with(finding.id.key());
    let offered = [
        (
            tr(OPEN_WINDOWS_SETTINGS),
            SettingsAction::OpenWindowsSettings(finding.change.clone(), direction),
        ),
        (tr(KEEP), SettingsAction::KeepDeviceEffect(finding.clone())),
    ];
    let room = ui.available_width();
    let widths = offered.each_ref().map(|(label, _)| {
        let text = ui
            .painter()
            .layout_no_wrap(label.clone(), normal_font(), Color32::PLACEHOLDER)
            .size()
            .x;
        (text + BUTTON_HEIGHT).min(room)
    });
    let beside = widths[0] + BUTTON_GAP + widths[1] <= room;
    ui.add_space(4.0);
    let rows = if beside {
        BUTTON_HEIGHT
    } else {
        BUTTON_HEIGHT * 2.0 + BUTTON_GAP
    };
    let (area, _) = ui.allocate_exact_size(vec2(room, rows), Sense::hover());
    let mut at = area.min;
    for ((label, action), width) in offered.into_iter().zip(widths) {
        let rect = Rect::from_min_size(at, vec2(width, BUTTON_HEIGHT));
        if TextButton::new(&label)
            .show(ui, rect, palette, id.with(&label))
            .clicked()
        {
            response.push(action);
        }
        if beside {
            at.x += width + BUTTON_GAP;
        } else {
            at.y += BUTTON_HEIGHT + BUTTON_GAP;
        }
    }
    paragraph(ui, there.to_owned(), palette.color(FxColor::DefaultText));
    ui.add_space(4.0);
}

#[cfg(test)]
#[path = "device_effects/tests.rs"]
mod tests;
