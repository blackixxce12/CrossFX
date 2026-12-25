//! The two shipping windows.
//!
//! `FxMainWindow` is one frameless desktop component whose *content* is swapped between
//! `FxProView` and `FxLiteView` (`fxsound/Source/GUI/FxWindow.cpp:41-83`); the 56 point title bar
//! above the swap is identical in both. CrossFX keeps that shape: [`titlebar::show`] paints the
//! chrome, [`pro::show`] and [`lite::show`] paint a content area under it, and [`show`] picks the
//! one [`UiState::view`] asks for.
//!
//! Every rectangle here is **absolute, in window coordinates**, exactly as
//! `docs/spec/01-window-layout.md` §9 writes them. Nothing reflows and nothing is laid out by
//! egui's `Layout`: the original is a pixel-exact `setBounds` design and reproducing it means
//! computing the same rectangles every frame and painting into them. The one concession to
//! immediate mode is [`at`], which moves those window-local rectangles to wherever the root
//! [`Ui`] actually begins — `(0, 0)` on Linux, past the shadow's band on Windows
//! ([`window_frame`]), something else in a test.
//!
//! ## What a view is
//!
//! A view is a function, not an object. It reads [`UiState`], mutates only the transient widget
//! state in [`ViewScratch`], and returns the [`UiAction`]s the user produced. Nothing in here
//! writes a preset, retunes the engine or talks to a window manager — including the window drag,
//! which leaves as [`UiAction::DragWindow`] for the application layer to turn into
//! `egui::ViewportCommand::StartDrag`.

pub mod equalizer_controls;
pub mod lite;
pub mod pro;
pub mod speed;
pub mod titlebar;

use crate::assets::{AssetCache, FxImage};
use crate::layout;
use crate::modes::NO_APO_MARK;
use crate::state::{PresetEntry, UiAction, UiResponse, UiState};
use crate::theme::Palette;
use crate::widgets::combo::SectionHeader;
use crate::widgets::{
    EqInteraction, FestiveAnimation, FxComboBox, IconButton, VisualizerAnimation, combo,
    window_frame,
};
use crossfx_core::i18n::tr;
use crossfx_core::{AudioDevice, DeviceDirection, ViewMode, WindowsLook};
use egui::{CornerRadius, Pos2, Rect, Ui, Vec2};

/// Which face of the Pro window's effect column is showing.
///
/// `FxAudioControls::effects_shown_` (`FxAudioControls.cpp:28`, `:41-46`): the five effect
/// sliders first, turned over by the flip button to the equalizer's own controls
/// ([`equalizer_controls`]). Like the original's flag it is the window's and nobody else's — it
/// is not a setting and is not saved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColumnFace {
    /// Face A, `FxEffects`.
    #[default]
    Effects,
    /// Face B, `FxEqualizerControl`.
    EqualizerControls,
}

impl ColumnFace {
    /// The other face.
    #[must_use]
    pub const fn flipped(self) -> Self {
        match self {
            Self::Effects => Self::EqualizerControls,
            Self::EqualizerControls => Self::Effects,
        }
    }
}

/// The widget state that has to survive between frames.
///
/// Everything a view draws is derived from [`UiState`] each frame; this is the small remainder
/// that cannot be — which band is mid-drag, where the spectrum history has got to, whether the
/// window is being moved. The application owns one of these for the lifetime of the window and
/// hands it to whichever view is showing, so switching Pro↔Lite does not restart the visualizer's
/// animation or drop a gesture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ViewScratch {
    /// Which equalizer band or frequency wheel is being dragged or hovered.
    pub eq: EqInteraction,
    /// The spectrum strip's ten-bar history and its release envelope.
    pub visualizer: VisualizerAnimation,
    /// `true` between `drag_started` and `drag_stopped` on the title bar.
    ///
    /// The compositor owns the move once [`UiAction::DragWindow`] has been sent, so this is only
    /// bookkeeping — the original keeps the same flag in `FxWindow::TitleBar::dragging_`
    /// (`FxWindow.cpp:339-358`).
    pub window_drag: bool,
    /// How far the wordmark has crossed from the plain logo to the highlighted one, `0.0..=1.0`
    /// (`FxWindow.cpp:193-208`).
    pub logo_fade: f32,
    /// Which face of the effect column the flip button last turned up.
    pub column_face: ColumnFace,
    /// The Pro window's speed popup, while it is open ([`speed::SpeedPopup`]).
    pub speed_popup: Option<speed::SpeedPopup>,
    /// Elapsed time of the ambient decorations (snowfall, garland, rainbow wordmark). It
    /// advances only while they move ([`UiState::ambient_motion_active`]), and holds still at rest.
    pub festive: FestiveAnimation,
    /// CrossFX frames its window itself: the view draws the line along its edge
    /// ([`window_frame::paint_edge`]). Set by whoever owns the surface, for each frame.
    pub framed: bool,
}

impl ViewScratch {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a window move is in progress.
    #[must_use]
    pub const fn is_dragging_window(&self) -> bool {
        self.window_drag
    }

    /// Forget every gesture and every animation, e.g. after the window was hidden to the tray.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

/// The outer window size for a view (`docs/spec/01-window-layout.md` §5.3's comparison table).
#[must_use]
pub const fn window_size(view: ViewMode) -> Vec2 {
    match view {
        ViewMode::Pro => layout::pro::WINDOW_SIZE,
        ViewMode::Lite => layout::lite::WINDOW_SIZE,
    }
}

/// The whole window, starting at `origin`.
#[must_use]
pub fn window_rect(origin: Pos2, view: ViewMode) -> Rect {
    Rect::from_min_size(origin, window_size(view))
}

/// Move a window-local rectangle to where this window actually starts.
///
/// `layout`'s rectangles are written in the original's window coordinates, which have their origin
/// at the window's top-left corner. Where the surface is the window that is `(0, 0)` and this is the
/// identity; on Windows, inside the band of the window's shadow ([`window_frame`]), and inside any
/// other [`Ui`] that does not start at the origin, it is not.
#[must_use]
pub fn at(origin: Pos2, rect: Rect) -> Rect {
    rect.translate(origin.to_vec2())
}

/// Where this [`Ui`]'s window begins.
#[must_use]
pub fn window_origin(ui: &Ui) -> Pos2 {
    ui.max_rect().min
}

/// The window's body: its rounded background and, where CrossFX frames the window itself
/// ([`ViewScratch::framed`]), the line along its edge. Everything else goes over both.
///
/// `setOpaque(false)` plus a rounded fill is what makes the corners round instead of black
/// (`FxWindow.cpp:131-139`); the backend clear colour must be transparent for it to show.
fn paint_body(ui: &Ui, window: Rect, framed: bool, palette: Palette) {
    ui.painter().rect_filled(
        window,
        CornerRadius::same(layout::WINDOW_CORNER_RADIUS as u8),
        palette.window_background(),
    );
    if framed {
        window_frame::paint_edge(ui.painter(), window, palette);
    }
}

/// Draw whichever window [`UiState::view`] selects.
///
/// Each window brings its face up to date itself ([`pro::show`], [`lite::show`]), as the
/// application draws them without this.
pub fn show(
    ui: &mut Ui,
    state: &UiState,
    scratch: &mut ViewScratch,
    palette: Palette,
    assets: &mut AssetCache,
) -> UiResponse {
    match state.view {
        ViewMode::Pro => pro::show(ui, state, scratch, palette, assets),
        ViewMode::Lite => lite::show(ui, state, scratch, palette, assets),
    }
}

/// Where `FxView::modelChanged` puts the preset list's one separator: at the factory→user boundary
/// (`FxView.cpp:205-225`, `docs/spec/03-controls.md` §8.4 rule 3) — above the run of the user's
/// presets that ends the list.
///
/// `None` when every preset is a factory one, and also when no factory preset comes before the
/// user's — a rule above the top of the list would be a stray line. A user preset that took a
/// factory one's name keeps that one's place among the factory presets, and gets no rule of its
/// own there.
#[must_use]
pub fn first_user_preset(presets: &[PresetEntry]) -> Option<usize> {
    let first = presets.iter().rposition(|preset| preset.factory)? + 1;
    (first < presets.len()).then_some(first)
}

/// How the device list is cut into its `Output` and `Input` runs **(CrossFX addition)**.
///
/// The original lists playback endpoints only (`FxView.cpp:88-96`); CrossFX lists capture
/// devices in the same box, and the audio engine publishes them grouped — every
/// [`DeviceDirection::Output`] device first, then every [`DeviceDirection::Input`] one — so the
/// two runs can be titled and ruled apart without reordering anything. The indices here are
/// indices into `UiState::devices`, which is also what [`UiAction::SelectDevice`] carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceSections {
    /// A title above the first device of each direction, in list order: the row index and the
    /// direction, translated at draw time.
    pub titles: Vec<(usize, DeviceDirection)>,
    /// The rule where the direction changes, `None` when the list holds only one direction.
    pub separator: Option<usize>,
}

/// Where `devices` changes direction and what to call each run — see [`DeviceSections`].
///
/// A run is titled with [`DeviceDirection::label`]; a direction with no devices gets no title, so
/// a machine with no microphone shows `Output` and nothing else, and an empty list shows neither.
/// The rule follows the preset list's convention ([`first_user_preset`]): it sits at the first
/// change of direction and never above the very first row.
#[must_use]
pub fn device_sections(devices: &[AudioDevice]) -> DeviceSections {
    let mut sections = DeviceSections::default();
    let mut current: Option<DeviceDirection> = None;
    for (index, device) in devices.iter().enumerate() {
        if current == Some(device.direction) {
            continue;
        }
        current = Some(device.direction);
        sections.titles.push((index, device.direction));
        if index > 0 && sections.separator.is_none() {
            sections.separator = Some(index);
        }
    }
    sections
}

/// The preset picker, which `FxView` gives to both windows (`FxView.cpp:24-56`).
///
/// The original disables it with the master power (`FxProView.cpp:117-121`, `FxLiteView.cpp:57`).
/// Here it stays live, as the device pickers do (0.4.0 audit R7): the command line and D-Bus pick
/// presets with the power off, so the window refusing to was the two contradicting each other,
/// and a preset can now be chosen before switching on. What the preset sets stays grey until
/// then. It lists the edit direction's presets, and a long name is cut before its `*`, never
/// the `*` itself (audit #26). The box's response is handed back for a tooltip.
///
/// At «Like the original FxSound LLC» = Interface and above both are the original's again: the list
/// goes grey with the power ([`WindowsLook::PresetsNeedPower`]) and a long name is cut with its `*`
/// ([`WindowsLook::ModifiedMarkCut`]).
///
/// A preset with unsaved changes has "Undo Preset Changes" in the closed box, left of the arrow, as
/// in the original since 1.2.18: at every level, and whenever the menu offers it
/// ([`UiState::undo_offered`]). The button takes room from the name, never from the mark: at
/// Interface the mark is cut only where the original's box would cut it without the button.
pub(crate) fn preset_combo(
    ui: &mut Ui,
    state: &UiState,
    palette: Palette,
    assets: &mut AssetCache,
    rect: Rect,
    response: &mut UiResponse,
) -> egui::Response {
    let presets: Vec<String> = state
        .presets
        .iter()
        .map(|preset| combo::preset_label(&preset.name, preset.modified))
        .collect();
    let undo = state.undo_offered();
    let cut_by_the_original = || {
        let room = combo::text_box(rect).width();
        let font = crate::theme::semibold(combo::font_size(rect.height()));
        state
            .selected_preset
            .and_then(|index| presets.get(index))
            .is_some_and(|label| !combo::shows_whole(ui.painter(), label, font, room))
    };
    let keep =
        if state.windows_look(WindowsLook::ModifiedMarkCut) && (!undo || cut_by_the_original()) {
            ""
        } else {
            combo::MODIFIED_SUFFIX
        };
    // On Windows while an application's rule is in force, the closed box shows the heard preset
    // with the application after a middle dot: `Gaming · Battlefield 6` (design S §6); the list's
    // rows keep their plain names. The application suffix is drawn and elided separately from
    // the preset label so its kept `*` is never lost.
    let closed_suffix = state
        .rule_app
        .as_ref()
        .filter(|_| !state.windows_parity.interface())
        .map(|app| format!(" · {app}"));
    let (combo, picked) = FxComboBox::new(&presets, state.selected_preset)
        .enabled(state.presets_offered())
        .keep_suffix(keep)
        .button(undo)
        .closed_suffix(closed_suffix.as_deref())
        .separator_before(first_user_preset(&state.presets))
        .show(ui, rect, palette, assets, "preset_list");
    if let Some(index) = picked {
        response.push(UiAction::SelectPreset(index));
    }
    if undo && !combo::is_open(ui.ctx(), &combo) {
        undo_button(ui, state, palette, assets, rect, &combo, response);
    }
    combo
}

/// The "Undo Preset Changes" button in the preset list's closed box, `rect`.
fn undo_button(
    ui: &mut Ui,
    state: &UiState,
    palette: Palette,
    assets: &mut AssetCache,
    rect: Rect,
    combo: &egui::Response,
    response: &mut UiResponse,
) {
    let place = combo::button_box(rect);
    let label = tr("Undo Preset Changes");
    let button = IconButton::new(FxImage::RestoreDefaultsButton)
        .hover(FxImage::RestoreDefaultsButtonHover)
        .edge_indent(4.0)
        .min_hit_size(0.0)
        .tooltip(&label)
        .hide_tooltips(state.hide_tooltips)
        .show(ui, place, palette, assets, "undo_preset_changes");
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    if button.has_focus() {
        ui.painter().rect_stroke(
            place,
            CornerRadius::same(4),
            egui::Stroke::new(1.0, combo::outline_colour(palette, None, true)),
            egui::StrokeKind::Inside,
        );
    }
    if button.clicked() {
        // The button goes with the changes: the keyboard goes on from the list it stood in.
        if button.has_focus() {
            combo.request_focus();
        }
        response.push(UiAction::UndoPresetChangesFor {
            direction: state.direction,
            name: state.preset().map(|p| p.name.clone()).unwrap_or_default(),
        });
    }
}

/// What a microphone picker says on hover while it shows a Bluetooth headset's microphone
/// **(CrossFX addition, `docs/0.4.0-upstream.md` U9)**. CrossFX's capture of a microphone is
/// passive (U19), so a headset's microphone is woken — and the headset switched from music to its
/// call profile — only by something recording from CrossFX (Input); picked and never recorded from,
/// it neither sounds nor costs anything, which is exactly what looks broken without a word.
pub const BLUETOOTH_MICROPHONE_TIP: &str = "A Bluetooth microphone wakes only while an application \
     records from CrossFX (Input), and then switches its headset to call quality.";

/// Whether `device` is a Bluetooth headset's microphone: under WirePlumber 0.4 the headset's own
/// `bluez_input.<address>.0`, under 0.5 the loopback `bluez_input.<address>` in front of it. The
/// node name says so either way; a form factor of `headset` would take a USB headset in too.
#[must_use]
pub fn is_bluetooth_microphone(device: &AudioDevice) -> bool {
    device.direction == DeviceDirection::Input && device.name.starts_with("bluez_input.")
}

/// The hint a device picker's box gives on hover for the device of `direction` it shows
/// ([`BLUETOOTH_MICROPHONE_TIP`] for a Bluetooth microphone), or `None` — no tooltip at all — for
/// any other device, and while "Hide help tips" is ticked, as for every tip in the window.
#[must_use]
pub fn device_tip(state: &UiState, direction: DeviceDirection) -> Option<String> {
    // Why the list is greyed is said whatever the tips are set to.
    if direction == DeviceDirection::Input && state.microphone_needs_cable {
        return Some(needs_cable_words(state));
    }
    if state.hide_tooltips {
        return None;
    }
    state
        .device_for(direction)
        .filter(|device| is_bluetooth_microphone(device))
        .map(|_| tr(BLUETOOTH_MICROPHONE_TIP))
}

/// Why the microphones are grey, as a click on one says it.
fn needs_cable_words(state: &UiState) -> String {
    crate::dialogs::settings::microphone_needs_cable_notice(state.microphone_could_use_apo)
}

/// What follows the name of a microphone the APO cannot be used on
/// ([`UiState::microphones_without_apo`]): short, for the Settings say why.
fn no_apo_suffix() -> String {
    format!(" · {}", tr(NO_APO_MARK))
}

/// One row of a device menu **(CrossFX addition)**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceRow {
    /// `Off`: detach this lane.
    Off(DeviceDirection),
    /// A device, as an index into `UiState::devices`; picking it attaches its own lane to it.
    Device(usize),
}

/// What a device picker lists, and what each row stands for **(CrossFX addition)**.
///
/// The original's list is its playback endpoints and nothing else (`FxView.cpp:88-96`). With
/// two lanes a device list also has to be able to say *none*: every lane's run of devices starts
/// with an `Off` row that detaches it, and a detached lane's box shows `Off` as its placeholder —
/// dimmed, as the original dims an empty box (`FxTheme.cpp:166-179`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceMenu {
    /// What each row does, in menu order.
    pub rows: Vec<DeviceRow>,
    /// Each row's text: `node.description` for a device — the friendly name, as the original
    /// shows — and the translated `Off` for the rest.
    pub labels: Vec<String>,
    /// A section title above the row at each index, for the list that holds both lanes.
    pub titles: Vec<(usize, DeviceDirection)>,
    /// The one rule the combo draws.
    pub separator: Option<usize>,
    /// The row the closed box shows; `None` draws the `Off` placeholder, unless `unlisted` says
    /// otherwise.
    pub selected: Option<usize>,
    /// With no row selected, the device the lane is on while the list does not carry it
    /// ([`UiState::unlisted`]): the closed box shows its name, not `Off`.
    pub unlisted: Option<String>,
    /// The rows drawn grey: the microphones, with no virtual cable for them
    /// ([`UiState::microphone_needs_cable`]).
    pub greyed: Vec<bool>,
}

impl DeviceMenu {
    /// One lane's list, for the Pro view: `Off`, a rule, then that lane's devices.
    #[must_use]
    pub fn lane(state: &UiState, direction: DeviceDirection) -> Self {
        let mut menu = Self::default();
        menu.push_off(direction);
        let first_device = menu.rows.len();
        menu.push_devices(state, direction);
        if menu.rows.len() > first_device {
            menu.separator = Some(first_device);
        }
        menu.selected = menu.row_of(state.selection(direction));
        menu.note_unlisted(state, direction);
        menu
    }

    /// Both lanes in one list, for the Lite view: each direction titled, as in 0.3.0, with an `Off`
    /// row first under each title, and the rule where the direction changes. The closed box shows
    /// the edit direction's device.
    ///
    /// A direction with no devices gets no section at all — an `Off` with nothing to turn off
    /// would be a row that does nothing.
    #[must_use]
    pub fn both(state: &UiState) -> Self {
        let mut menu = Self::default();
        for (_, direction) in device_sections(&state.devices).titles {
            // A hidden microphone gets no section.
            if direction == DeviceDirection::Input && state.microphone_hidden {
                continue;
            }
            if !menu.rows.is_empty() && menu.separator.is_none() {
                menu.separator = Some(menu.rows.len());
            }
            menu.titles.push((menu.rows.len(), direction));
            menu.push_off(direction);
            menu.push_devices(state, direction);
        }
        menu.selected = menu.row_of(state.selection(state.direction));
        menu.note_unlisted(state, state.direction);
        menu
    }

    fn note_unlisted(&mut self, state: &UiState, direction: DeviceDirection) {
        if self.selected.is_none() {
            self.unlisted = state.unlisted(direction).map(str::to_owned);
        }
    }

    fn push_off(&mut self, direction: DeviceDirection) {
        self.rows.push(DeviceRow::Off(direction));
        self.labels.push(tr("Off"));
        self.greyed.push(false);
    }

    fn push_devices(&mut self, state: &UiState, direction: DeviceDirection) {
        let mark = no_apo_suffix();
        for (index, device) in state.devices.iter().enumerate() {
            if device.direction == direction {
                self.rows.push(DeviceRow::Device(index));
                let marked = direction == DeviceDirection::Input
                    && state.microphones_without_apo.contains(&device.name);
                self.labels.push(if marked {
                    format!("{}{mark}", device.description)
                } else {
                    device.description.clone()
                });
                self.greyed
                    .push(direction == DeviceDirection::Input && state.microphone_needs_cable);
            }
        }
    }

    /// The row showing device `index`, if it is listed.
    fn row_of(&self, index: Option<usize>) -> Option<usize> {
        let index = index?;
        self.rows
            .iter()
            .position(|row| *row == DeviceRow::Device(index))
    }

    /// What picking `row` asks for.
    ///
    /// `Off` detaches its lane and nothing else. A device attaches its own lane — whichever
    /// direction the device is, never the one the list happens to be for — and makes that lane the
    /// edit direction, said first so that the preset list the window shows is already the right
    /// one when the device arrives.
    #[must_use]
    pub fn actions_for(&self, row: usize, state: &UiState) -> Vec<UiAction> {
        match self.rows.get(row) {
            Some(DeviceRow::Off(direction)) => vec![UiAction::detach(*direction)],
            Some(DeviceRow::Device(index)) => {
                let Some(direction) = state.devices.get(*index).map(|d| d.direction) else {
                    return Vec::new();
                };
                if self.greyed.get(row) == Some(&true) {
                    // Nothing changes, the edit direction neither: the application says why.
                    return vec![UiAction::select(direction, *index)];
                }
                let mut actions = Vec::with_capacity(2);
                if direction != state.direction {
                    actions.push(UiAction::SetEditDirection(direction));
                }
                actions.push(UiAction::select(direction, *index));
                actions
            }
            None => Vec::new(),
        }
    }

    /// Draw it and report the pick.
    #[allow(clippy::too_many_arguments)]
    fn show(
        &self,
        ui: &mut Ui,
        state: &UiState,
        palette: Palette,
        assets: &mut AssetCache,
        rect: Rect,
        accent: bool,
        id_salt: &str,
        response: &mut UiResponse,
    ) -> egui::Response {
        let titles: Vec<String> = self
            .titles
            .iter()
            .map(|(_, direction)| tr(direction.label()))
            .collect();
        let headers: Vec<SectionHeader<'_>> = self
            .titles
            .iter()
            .zip(&titles)
            .map(|((row, _), title)| SectionHeader::new(*row, title))
            .collect();
        let placeholder = tr("Off");
        let needs_cable = needs_cable_words(state);
        let mark = no_apo_suffix();
        let (box_response, picked) = FxComboBox::new(&self.labels, self.selected)
            .placeholder(&placeholder)
            .current(self.unlisted.as_deref())
            .separator_before(self.separator)
            .headers(&headers)
            .greyed(&self.greyed, &needs_cable)
            .keep_suffix(&mark)
            .accent(accent)
            .show(ui, rect, palette, assets, id_salt);
        if let Some(row) = picked {
            for action in self.actions_for(row, state) {
                if !response.contains(&action) {
                    response.push(action);
                }
            }
        }
        box_response
    }
}

/// The Pro view's two device pickers, one per lane **(CrossFX addition, 0.4.0 design §1.4)**.
///
/// Each lists its own direction only. Clicking one — to look, to pick, or to turn its lane off —
/// makes its lane the edit direction, and the box of the edit direction carries the accent
/// outline, so the window always says which chain the preset list and the equalizer are for.
pub(crate) fn lane_combos(
    ui: &mut Ui,
    state: &UiState,
    palette: Palette,
    assets: &mut AssetCache,
    origin: Pos2,
    response: &mut UiResponse,
) {
    for (direction, id_salt) in [
        (DeviceDirection::Output, "output_list"),
        (DeviceDirection::Input, "input_list"),
    ] {
        // A hidden microphone has no picker: the speakers' takes both halves, the original's
        // single list.
        if direction == DeviceDirection::Input && state.microphone_hidden {
            continue;
        }
        let menu = DeviceMenu::lane(state, direction);
        let rect = if state.microphone_hidden {
            layout::pro::output_combo_alone()
        } else {
            layout::pro::device_combo(direction)
        };
        let rect = at(origin, rect);
        let edited = state.direction == direction;
        let box_response = menu.show(ui, state, palette, assets, rect, edited, id_salt, response);
        let switch = UiAction::SetEditDirection(direction);
        if box_response.clicked() && !edited && !response.contains(&switch) {
            response.push(switch);
        }
        if let Some(tip) = device_tip(state, direction) {
            let _ = box_response.on_hover_text(tip);
        }
    }
}

/// The Lite view's single device picker, listing both lanes.
pub(crate) fn device_combo(
    ui: &mut Ui,
    state: &UiState,
    palette: Palette,
    assets: &mut AssetCache,
    rect: Rect,
    response: &mut UiResponse,
) {
    let box_response = DeviceMenu::both(state).show(
        ui,
        state,
        palette,
        assets,
        rect,
        false,
        "output_list",
        response,
    );
    // The closed box shows the edit direction's device.
    if let Some(tip) = device_tip(state, state.direction) {
        let _ = box_response.on_hover_text(tip);
    }
}

/// A headless window for the view tests: real fonts, real artwork, frames driven by hand.
#[cfg(test)]
pub(crate) mod testing {
    use super::{ViewScratch, show, window_size};
    use crate::assets::AssetCache;
    use crate::state::{UiAction, UiState};
    use crate::theme::{self, Palette};
    use crossfx_core::ThemeMode;
    use egui::epaint::ClippedShape;
    use egui::{Color32, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

    pub struct Harness {
        pub ctx: egui::Context,
        pub scratch: ViewScratch,
        pub assets: AssetCache,
        pub palette: Palette,
        /// A screen taller than the window, for a test that needs a whole menu on it: the Lite
        /// window is 189 points tall, and a menu longer than that scrolls inside it.
        pub screen: Option<egui::Vec2>,
        /// The modifier keys held from the next frame on.
        pub modifiers: Modifiers,
        /// The modifier keys egui was last told about.
        held: Modifiers,
    }

    impl Harness {
        pub fn new(mode: ThemeMode) -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(theme::font_definitions());
            // Popups fade in over `animation_time`; at zero a painted menu is at full opacity.
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            Self {
                ctx,
                scratch: ViewScratch::new(),
                assets: AssetCache::new(),
                palette: Palette::new(mode),
                screen: None,
                modifiers: Modifiers::default(),
                held: Modifiers::default(),
            }
        }

        /// One frame of whichever view `state` asks for.
        pub fn frame(
            &mut self,
            state: &UiState,
            events: Vec<Event>,
        ) -> (Vec<UiAction>, Vec<ClippedShape>) {
            let screen = self.screen.unwrap_or_else(|| window_size(state.view));
            let mut events = events;
            if self.modifiers != self.held {
                events.insert(0, Event::ModifiersChanged(self.modifiers));
                self.held = self.modifiers;
            }
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let Self {
                ctx,
                scratch,
                assets,
                palette,
                screen: _,
                modifiers: _,
                held: _,
            } = self;
            let mut output = ctx.run_ui(input, |ui| {
                actions = show(ui, state, scratch, *palette, assets).actions;
            });
            let shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();
            (actions, shapes)
        }

        /// Two quiet frames — artwork uploaded, popups laid out — and the second one's shapes.
        pub fn settle(&mut self, state: &UiState) -> Vec<ClippedShape> {
            self.frame(state, Vec::new());
            self.frame(state, Vec::new()).1
        }

        /// Rest the pointer on `pos` past egui's half-second tooltip delay, and every line of text
        /// the last frame painted.
        pub fn rest(&mut self, state: &UiState, pos: Pos2) -> Vec<String> {
            self.frame(state, vec![Event::PointerMoved(pos)]);
            // Sixty quiet frames of a sixtieth each.
            let mut shapes = Vec::new();
            for _ in 0..60 {
                shapes = self.frame(state, Vec::new()).1;
            }
            texts(&shapes).into_iter().map(|(text, ..)| text).collect()
        }

        /// Hover, press and release at `pos`, with everything reported on the way.
        ///
        /// egui hit-tests against the previous pass's rectangles, so a click takes three frames.
        pub fn click(&mut self, state: &UiState, pos: Pos2) -> Vec<UiAction> {
            let modifiers = self.modifiers;
            let press = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            };
            let mut actions = Vec::new();
            for events in [
                vec![Event::PointerMoved(pos)],
                vec![Event::PointerMoved(pos), press(true)],
                vec![press(false)],
            ] {
                actions.extend(self.frame(state, events).0);
            }
            actions
        }
    }

    /// Every line of text painted, with where it landed and its colour.
    pub fn texts(shapes: &[ClippedShape]) -> Vec<(String, Rect, Color32)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    clipped.shape.visual_bounding_rect(),
                    text.fallback_color,
                )),
                _ => None,
            })
            .collect()
    }

    /// Where the one line reading `wanted` below `y` was painted.
    pub fn text_below(shapes: &[ClippedShape], wanted: &str, y: f32) -> Vec<Rect> {
        texts(shapes)
            .into_iter()
            .filter(|(text, rect, _)| text == wanted && rect.top() >= y)
            .map(|(_, rect, _)| rect)
            .collect()
    }

    /// Everything painted, clipped to where it was allowed to be.
    pub fn painted_bounds(shapes: &[ClippedShape]) -> Rect {
        let mut painted = Rect::NOTHING;
        for clipped in shapes {
            let bounds = clipped
                .shape
                .visual_bounding_rect()
                .intersect(clipped.clip_rect);
            if bounds.is_positive() {
                painted = painted.union(bounds);
            }
        }
        painted
    }

    /// The colour of the outline stroked around exactly `rect`, if one was.
    pub fn outline_of(shapes: &[ClippedShape], rect: Rect) -> Option<Color32> {
        shapes.iter().find_map(|clipped| match &clipped.shape {
            Shape::Rect(shape)
                if shape.stroke.width > 0.0
                    && (shape.rect.min - rect.min).length() < 1e-3
                    && (shape.rect.max - rect.max).length() < 1e-3 =>
            {
                Some(shape.stroke.color)
            }
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::PresetEntry;
    use egui::pos2;
    use std::time::Duration;

    /// The frames painted in ten seconds by a window that paints when it asked to, and besides
    /// that every `others` (a pointer moving over it), after a second to settle in. The scratch
    /// it ends with goes with them.
    fn frames_in_ten_seconds(state: &UiState, others: Option<f64>) -> (usize, ViewScratch) {
        let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, window_size(state.view));
        // What an event loop keeps: the earliest frame asked for that is not painted yet.
        let (mut now, mut due) = (0.0_f64, 0.0_f64);
        let mut other = others.unwrap_or(f64::INFINITY);
        let mut frames = 0;
        while now < 11.0 {
            if now >= 1.0 {
                frames += 1;
            }
            if due <= now {
                due = f64::INFINITY;
            }
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(now),
                ..Default::default()
            };
            let testing::Harness {
                ctx,
                scratch,
                assets,
                palette,
                ..
            } = &mut harness;
            let output = ctx.run_ui(input, |ui| {
                let _ = show(ui, state, scratch, *palette, assets);
            });
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            output.drop_without_applying_deltas();
            if delay < Duration::MAX {
                due = due.min(now + delay.as_secs_f64());
            }
            // A frame takes a moment, or one asked for at once would be at the same time.
            now = due.min(other).max(now + 0.001);
            if other <= now {
                other += others.unwrap_or(f64::INFINITY);
            }
        }
        (frames, harness.scratch)
    }

    fn decorated(view: ViewMode) -> UiState {
        UiState {
            view,
            snow_animation: true,
            garland_animation: true,
            rainbow_wordmark: true,
            animate_without_sound: true,
            ..UiState::default()
        }
    }

    #[test]
    fn decorations_without_sound_take_thirty_frames_a_second_and_none_unseen() {
        for view in [ViewMode::Pro, ViewMode::Lite] {
            for power in [true, false] {
                let state = UiState {
                    power,
                    ..decorated(view)
                };
                let (frames, scratch) = frames_in_ten_seconds(&state, None);
                assert!(
                    (270..=304).contains(&frames),
                    "{view:?}, power {power}: {frames} frames in ten seconds"
                );
                // They move, and nothing else does: the visualizer never leaves its rest.
                assert!(scratch.festive.elapsed() > 4.0);
                assert!(scratch.visualizer.is_settled());

                for still in [
                    UiState {
                        out_of_sight: true,
                        ..state.clone()
                    },
                    UiState {
                        windows_parity: crossfx_core::WindowsParity::Interface,
                        ..state.clone()
                    },
                    UiState {
                        animate_without_sound: false,
                        ..state.clone()
                    },
                ] {
                    let (frames, scratch) = frames_in_ten_seconds(&still, None);
                    assert_eq!(frames, 0, "{view:?}, power {power}");
                    assert_eq!(scratch.festive.elapsed(), 0.0);
                }
            }
        }
    }

    #[test]
    fn a_pointer_over_the_window_adds_no_frames_of_the_decorations_and_no_speed() {
        for view in [ViewMode::Pro, ViewMode::Lite] {
            let alone = frames_in_ten_seconds(&decorated(view), None).1;
            let (frames, scratch) = frames_in_ten_seconds(&decorated(view), Some(1.0 / 144.0));
            // The pointer's hundred and forty-four, and the decorations' at most.
            assert!(frames <= 1440 + 304, "{view:?}: {frames}");
            assert!(
                (scratch.festive.elapsed() - alone.festive.elapsed()).abs() < 0.1,
                "{view:?}: {} and {}",
                scratch.festive.elapsed(),
                alone.festive.elapsed()
            );
        }
    }

    fn preset(name: &str, factory: bool) -> PresetEntry {
        PresetEntry {
            name: name.to_owned(),
            factory,
            modified: false,
        }
    }

    fn device(description: &str, direction: DeviceDirection) -> AudioDevice {
        AudioDevice {
            id: 0,
            name: format!("node.{description}"),
            description: description.to_owned(),
            is_default: false,
            direction,
            form_factor: "speaker".into(),
            is_virtual: false,
        }
    }

    #[test]
    fn the_pro_and_lite_windows_bring_their_face_up_to_date_themselves() {
        // The application draws `pro::show` and `lite::show` itself (`Shell::ui` in
        // crossfx-app's `main.rs`), never `show`: a window that left the face to `show` stayed
        // in the one it opened in — a Gilroy the search at start found later, a language changed
        // from the command line — until the Settings window was opened. A frame drawn with the
        // original look's palette has to move the face's record to it, as a change of the user's
        // choice or of the Gilroy found moves it.
        for view in [ViewMode::Pro, ViewMode::Lite] {
            let ctx = egui::Context::default();
            crate::typeface::install(&ctx, false);
            let state = UiState {
                view,
                ..UiState::default()
            };
            let mut scratch = ViewScratch::new();
            let mut assets = AssetCache::new();
            let palette = Palette::new(crossfx_core::ThemeMode::Dark).windows(true);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window_size(view))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let _ = match view {
                    ViewMode::Pro => pro::show(ui, &state, &mut scratch, palette, &mut assets),
                    ViewMode::Lite => lite::show(ui, &state, &mut scratch, palette, &mut assets),
                };
            })
            .drop_without_applying_deltas();
            assert_eq!(
                crate::typeface::tests::installed_for_original_look(&ctx),
                Some(true),
                "{view:?}"
            );
        }
    }

    #[test]
    fn each_view_mode_names_the_window_size_the_spec_tabulates() {
        // docs/spec/01-window-layout.md §8: 1040 x 588 and 550 x 189.
        let pro = window_size(ViewMode::Pro);
        assert!(
            (pro.x - 1040.0).abs() < 1e-4 && (pro.y - 588.0).abs() < 1e-4,
            "{pro:?}"
        );
        let lite = window_size(ViewMode::Lite);
        assert!(
            (lite.x - 550.0).abs() < 1e-4 && (lite.y - 189.0).abs() < 1e-4,
            "{lite:?}"
        );
    }

    #[test]
    fn a_window_rect_starts_where_its_ui_starts() {
        let rect = window_rect(pos2(12.0, 34.0), ViewMode::Lite);
        assert!((rect.left() - 12.0).abs() < 1e-4);
        assert!((rect.top() - 34.0).abs() < 1e-4);
        assert!((rect.right() - (12.0 + 550.0)).abs() < 1e-4);
        assert!((rect.bottom() - (34.0 + 189.0)).abs() < 1e-4);
    }

    #[test]
    fn translating_by_the_origin_leaves_a_window_at_zero_untouched() {
        let panel = layout::pro::panel();
        let moved = at(pos2(0.0, 0.0), panel);
        assert!((moved.min - panel.min).length() < 1e-6);
        assert!((moved.max - panel.max).length() < 1e-6);

        let shifted = at(pos2(5.0, -3.0), panel);
        assert!((shifted.left() - (panel.left() + 5.0)).abs() < 1e-4);
        assert!((shifted.top() - (panel.top() - 3.0)).abs() < 1e-4);
        assert!((shifted.size() - panel.size()).length() < 1e-6);
    }

    #[test]
    fn the_separator_marks_the_boundary_between_factory_and_user_presets() {
        let presets = [
            preset("Flat", true),
            preset("Rock", true),
            preset("My Mix", false),
            preset("Late Night", false),
        ];
        assert_eq!(first_user_preset(&presets), Some(2));
    }

    #[test]
    fn a_user_copy_of_a_factory_preset_keeps_its_place_without_a_rule_above_it() {
        // The store keeps a user "General" where the factory one was; the rule still sits above
        // the user's own presets at the end of the list.
        let presets = [
            preset("General", false),
            preset("Music", true),
            preset("Rock", true),
            preset("My Mix", false),
        ];
        assert_eq!(first_user_preset(&presets), Some(3));
        let shadow_only = [
            preset("Flat", true),
            preset("Rock", false),
            preset("Jazz", true),
        ];
        assert_eq!(first_user_preset(&shadow_only), None);
    }

    #[test]
    fn a_list_with_no_user_presets_gets_no_separator() {
        let presets = [preset("Flat", true), preset("Rock", true)];
        assert_eq!(first_user_preset(&presets), None);
        assert_eq!(first_user_preset(&[]), None);
    }

    #[test]
    fn a_list_that_opens_with_a_user_preset_gets_no_separator_above_its_first_row() {
        let presets = [preset("My Mix", false), preset("Flat", true)];
        assert_eq!(first_user_preset(&presets), None);
    }

    #[test]
    fn an_empty_device_list_has_no_titles_and_no_rule() {
        assert_eq!(device_sections(&[]), DeviceSections::default());
    }

    #[test]
    fn a_list_of_outputs_alone_is_titled_output_once_and_never_ruled() {
        let devices = [
            device("Built-in Audio", DeviceDirection::Output),
            device("Scarlett 2i2", DeviceDirection::Output),
        ];
        let sections = device_sections(&devices);
        assert_eq!(sections.titles, vec![(0, DeviceDirection::Output)]);
        assert_eq!(sections.separator, None);
    }

    #[test]
    fn a_list_of_inputs_alone_is_titled_input_once_and_never_ruled() {
        let devices = [device("Fifine Microphone", DeviceDirection::Input)];
        let sections = device_sections(&devices);
        assert_eq!(sections.titles, vec![(0, DeviceDirection::Input)]);
        assert_eq!(sections.separator, None);
    }

    #[test]
    fn outputs_then_inputs_get_two_titles_and_one_rule_at_the_change_of_direction() {
        // The engine's order: outputs sorted by description, then inputs sorted by description.
        let devices = [
            device("Built-in Audio", DeviceDirection::Output),
            device("Fifine Speakers", DeviceDirection::Output),
            device("Scarlett 2i2", DeviceDirection::Output),
            device("Fifine Microphone", DeviceDirection::Input),
            device("Webcam", DeviceDirection::Input),
        ];
        let sections = device_sections(&devices);
        assert_eq!(
            sections.titles,
            vec![(0, DeviceDirection::Output), (3, DeviceDirection::Input)]
        );
        assert_eq!(sections.separator, Some(3));
        // The titles are the shared contract's words, not a spelling of this module's own.
        assert_eq!(sections.titles[0].1, DeviceDirection::Output);
        assert_eq!(sections.titles[1].1, DeviceDirection::Input);
    }

    #[test]
    fn the_titles_and_the_rule_leave_the_device_indices_alone() {
        // `UiAction::SelectDevice(i)` indexes `state.devices`; the sections only say where to draw
        // decoration, so every header index must be the index of a real device of that direction.
        let devices = [
            device("Built-in Audio", DeviceDirection::Output),
            device("Fifine Microphone", DeviceDirection::Input),
            device("Webcam", DeviceDirection::Input),
        ];
        let sections = device_sections(&devices);
        for header in &sections.titles {
            assert_eq!(devices[header.0].direction, header.1);
        }
        assert_eq!(sections.separator, Some(1));
        assert_eq!(devices[1].direction, DeviceDirection::Input);
        assert_eq!(devices[0].direction, DeviceDirection::Output);
    }

    fn lanes() -> UiState {
        UiState {
            devices: vec![
                device("Speakers", DeviceDirection::Output),
                device("Headphones", DeviceDirection::Output),
                device("Microphone", DeviceDirection::Input),
                device("Webcam", DeviceDirection::Input),
            ],
            selected_output: Some(1),
            selected_input: None,
            ..UiState::default()
        }
    }

    #[test]
    fn a_lane_list_offers_off_first_then_only_its_own_devices() {
        let state = lanes();
        let output = DeviceMenu::lane(&state, DeviceDirection::Output);
        assert_eq!(
            output.rows,
            vec![
                DeviceRow::Off(DeviceDirection::Output),
                DeviceRow::Device(0),
                DeviceRow::Device(1),
            ]
        );
        assert_eq!(output.labels, ["Off", "Speakers", "Headphones"]);
        assert_eq!(
            output.separator,
            Some(1),
            "a rule between Off and the devices"
        );
        assert!(
            output.titles.is_empty(),
            "a list of one direction needs no titles"
        );

        let input = DeviceMenu::lane(&state, DeviceDirection::Input);
        assert_eq!(
            input.rows,
            vec![
                DeviceRow::Off(DeviceDirection::Input),
                DeviceRow::Device(2),
                DeviceRow::Device(3),
            ]
        );
        assert_eq!(input.labels, ["Off", "Microphone", "Webcam"]);
    }

    #[test]
    fn a_lane_list_shows_its_device_or_nothing_for_the_off_placeholder() {
        let state = lanes();
        assert_eq!(
            DeviceMenu::lane(&state, DeviceDirection::Output).selected,
            Some(2),
            "Headphones is row 2, after Off and Speakers"
        );
        assert_eq!(
            DeviceMenu::lane(&state, DeviceDirection::Input).selected,
            None,
            "a detached lane shows the placeholder"
        );
    }

    #[test]
    fn a_lane_on_a_device_the_list_does_not_carry_shows_that_device_and_not_off() {
        // A Bluetooth headset between its profiles: the lane is on, the list lacks the device.
        let state = UiState {
            selected_output: None,
            unlisted_output: Some("WH-1000XM4".to_owned()),
            ..lanes()
        };
        let output = DeviceMenu::lane(&state, DeviceDirection::Output);
        assert_eq!(output.selected, None, "no row is that device");
        assert_eq!(output.unlisted.as_deref(), Some("WH-1000XM4"));
        assert_eq!(
            DeviceMenu::both(&state).unlisted.as_deref(),
            Some("WH-1000XM4")
        );
        let input = DeviceMenu::lane(&state, DeviceDirection::Input);
        assert_eq!(input.unlisted, None, "the microphone lane is off");

        // Drawn as a device is, not as the dimmed Off.
        let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
        let shapes = harness.settle(&state);
        let painted = testing::texts(&shapes);
        let (_, _, colour) = painted
            .iter()
            .find(|(text, _, _)| text == "WH-1000XM4")
            .expect("the device's name in the box");
        let (_, _, speakers_colour) = testing::texts(&harness.settle(&lanes()))
            .into_iter()
            .find(|(text, _, _)| text == "Headphones")
            .expect("a listed device in the box");
        assert_eq!(*colour, speakers_colour);
    }

    #[test]
    fn a_microphone_without_the_apo_is_marked_after_its_name() {
        let state = UiState {
            microphones_without_apo: vec![lanes().devices[3].name.clone()],
            ..lanes()
        };
        for menu in [
            DeviceMenu::lane(&state, DeviceDirection::Input),
            DeviceMenu::both(&state),
        ] {
            let marked: Vec<_> = menu.labels.iter().filter(|l| l.contains("APO")).collect();
            assert_eq!(marked, ["Webcam · no APO"], "{:?}", menu.labels);
        }
        let output = DeviceMenu::lane(&state, DeviceDirection::Output);
        assert_eq!(output.labels, ["Off", "Speakers", "Headphones"]);
    }

    #[test]
    fn a_direction_with_no_devices_is_just_off_and_no_rule() {
        let state = UiState {
            devices: vec![device("Speakers", DeviceDirection::Output)],
            ..UiState::default()
        };
        let input = DeviceMenu::lane(&state, DeviceDirection::Input);
        assert_eq!(input.rows, vec![DeviceRow::Off(DeviceDirection::Input)]);
        assert_eq!(input.separator, None);
    }

    #[test]
    fn picking_off_detaches_that_lane_and_nothing_else() {
        let state = lanes();
        let input = DeviceMenu::lane(&state, DeviceDirection::Input);
        assert_eq!(input.actions_for(0, &state), vec![UiAction::DetachInput]);
        let output = DeviceMenu::lane(&state, DeviceDirection::Output);
        assert_eq!(output.actions_for(0, &state), vec![UiAction::DetachOutput]);
    }

    #[test]
    fn picking_a_device_of_the_other_lane_switches_the_edit_direction_first() {
        let state = lanes();
        let input = DeviceMenu::lane(&state, DeviceDirection::Input);
        assert_eq!(
            input.actions_for(2, &state),
            vec![
                UiAction::SetEditDirection(DeviceDirection::Input),
                UiAction::SelectInput(3)
            ]
        );
        // The edited lane's own list just selects.
        let output = DeviceMenu::lane(&state, DeviceDirection::Output);
        assert_eq!(
            output.actions_for(1, &state),
            vec![UiAction::SelectOutput(0)]
        );
        // A row past the end asks for nothing.
        assert!(output.actions_for(9, &state).is_empty());
    }

    #[test]
    fn the_combined_list_titles_both_lanes_with_an_off_row_under_each_title() {
        let state = lanes();
        let menu = DeviceMenu::both(&state);
        assert_eq!(
            menu.labels,
            [
                "Off",
                "Speakers",
                "Headphones",
                "Off",
                "Microphone",
                "Webcam"
            ]
        );
        assert_eq!(
            menu.titles,
            vec![(0, DeviceDirection::Output), (3, DeviceDirection::Input)]
        );
        assert_eq!(
            menu.separator,
            Some(3),
            "the rule sits above the Input title"
        );
        assert_eq!(menu.rows[0], DeviceRow::Off(DeviceDirection::Output));
        assert_eq!(menu.rows[3], DeviceRow::Off(DeviceDirection::Input));
        assert_eq!(menu.actions_for(3, &state), vec![UiAction::DetachInput]);
        assert_eq!(menu.actions_for(0, &state), vec![UiAction::DetachOutput]);
    }

    #[test]
    fn the_combined_list_shows_the_edit_directions_device() {
        let mut state = lanes();
        state.selected_input = Some(2);
        assert_eq!(DeviceMenu::both(&state).selected, Some(2), "Headphones");
        state.direction = DeviceDirection::Input;
        assert_eq!(DeviceMenu::both(&state).selected, Some(4), "Microphone");
        state.selected_input = None;
        assert_eq!(DeviceMenu::both(&state).selected, None, "Off, dimmed");
    }

    #[test]
    fn the_combined_list_leaves_out_a_direction_with_no_devices() {
        let state = UiState {
            devices: vec![device("Speakers", DeviceDirection::Output)],
            ..UiState::default()
        };
        let menu = DeviceMenu::both(&state);
        assert_eq!(menu.labels, ["Off", "Speakers"]);
        assert_eq!(menu.titles, vec![(0, DeviceDirection::Output)]);
        assert_eq!(menu.separator, None);
        assert_eq!(DeviceMenu::both(&UiState::default()), DeviceMenu::default());
    }

    #[test]
    fn without_a_cable_the_microphones_are_grey_and_say_why_in_both_views() {
        use crate::state::MICROPHONE_NEEDS_CABLE;
        use crossfx_core::ViewMode;
        let grey = crate::widgets::equalizer::gain_label_colour(
            crate::Palette::new(crossfx_core::ThemeMode::Dark),
            false,
        );
        for (view, hide_tooltips) in [
            (ViewMode::Pro, false),
            (ViewMode::Pro, true),
            (ViewMode::Lite, true),
        ] {
            for missing in [true, false] {
                let state = UiState {
                    view,
                    hide_tooltips,
                    microphone_needs_cable: missing,
                    ..lanes()
                };
                let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
                harness.screen = Some(egui::vec2(1000.0, 900.0));
                harness.settle(&state);
                let at = match view {
                    ViewMode::Pro => crate::layout::pro::input_combo().center(),
                    ViewMode::Lite => {
                        let drawn = testing::texts(&harness.settle(&state));
                        let shown = drawn.iter().find(|(text, ..)| text == "Headphones");
                        shown.expect("the list").1.center()
                    }
                };
                harness.click(&state, at);
                let open = testing::texts(&harness.settle(&state));
                let row = |name: &str| {
                    let row = open.iter().rfind(|(text, ..)| text == name);
                    row.unwrap_or_else(|| panic!("{name}: {open:?}")).clone()
                };
                let (_, webcam, colour) = row("Webcam");
                assert_eq!(colour == grey, missing, "{view:?}");
                if view == ViewMode::Lite {
                    assert_ne!(row("Speakers").2, grey);
                }
                let tips = harness.rest(&state, webcam.center());
                let told = tips.iter().any(|text| text == MICROPHONE_NEEDS_CABLE);
                assert_eq!(told, missing, "{view:?}, tips hidden {hide_tooltips}");
                // The click only asks the application, which says why; nothing else changes.
                let actions = harness.click(&state, webcam.center());
                let switched =
                    actions.contains(&UiAction::SetEditDirection(DeviceDirection::Input));
                assert!(actions.contains(&UiAction::SelectInput(3)), "{actions:?}");
                assert_eq!(switched, !missing, "{view:?}: {actions:?}");
            }
        }
    }

    #[test]
    fn grey_microphones_name_the_apo_too_where_it_could_be_used() {
        let mut state = UiState {
            microphone_needs_cable: true,
            ..lanes()
        };
        let tip = |state: &UiState| device_tip(state, DeviceDirection::Input);
        assert_eq!(
            tip(&state).as_deref(),
            Some(crate::state::MICROPHONE_NEEDS_CABLE)
        );
        state.microphone_could_use_apo = true;
        assert_eq!(
            tip(&state).as_deref(),
            Some(crate::dialogs::settings::MICROPHONE_NEEDS_CABLE_APO)
        );
    }

    #[test]
    fn a_hidden_microphone_is_left_out_of_the_combined_list_and_has_no_picker() {
        let mut state = lanes();
        state.microphone_hidden = true;
        let menu = DeviceMenu::both(&state);
        assert_eq!(menu.titles, vec![(0, DeviceDirection::Output)]);
        assert_eq!(menu.separator, None);
        assert!(
            menu.rows.iter().all(|row| match row {
                DeviceRow::Off(direction) => *direction == DeviceDirection::Output,
                DeviceRow::Device(index) =>
                    state.devices[*index].direction == DeviceDirection::Output,
            }),
            "{:?}",
            menu.labels
        );

        // The Pro view draws the speakers' picker alone: a microphone the lane is on is not shown.
        for hidden in [false, true] {
            let mut state = lanes();
            state.selected_input = Some(2);
            state.microphone_hidden = hidden;
            let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
            let painted = testing::texts(&harness.settle(&state));
            assert_eq!(
                painted.iter().any(|(text, _, _)| text == "Microphone"),
                !hidden,
                "{painted:?}"
            );

            // Alone, the speakers' picker spans both halves, as the original's one list did: the
            // microphone's half opens the speakers' list, which offers "Speakers" (not selected,
            // so painted only in the open list).
            harness.click(&state, crate::layout::pro::input_combo().center());
            let open = testing::texts(&harness.settle(&state));
            assert_eq!(
                open.iter().any(|(text, _, _)| text == "Speakers"),
                hidden,
                "{open:?}"
            );
        }
        assert_eq!(
            crate::layout::pro::output_combo_alone(),
            crate::layout::pro::output_combo().union(crate::layout::pro::input_combo())
        );
    }

    #[test]
    fn picking_a_microphone_in_the_combined_list_edits_the_input() {
        let state = lanes();
        let menu = DeviceMenu::both(&state);
        assert_eq!(
            menu.actions_for(4, &state),
            vec![
                UiAction::SetEditDirection(DeviceDirection::Input),
                UiAction::SelectInput(2)
            ]
        );
    }

    /// A Bluetooth headset's microphone, as WirePlumber 0.5 names its loopback.
    fn bluetooth_microphone() -> AudioDevice {
        AudioDevice {
            name: "bluez_input.AC_80_0A_12_34_56".to_owned(),
            description: "WH-1000XM4".to_owned(),
            form_factor: "headset".into(),
            ..device("WH-1000XM4", DeviceDirection::Input)
        }
    }

    /// The window on the microphone's lane, attached to `microphone`, beside some speakers.
    fn on_the_microphone(microphone: AudioDevice) -> UiState {
        let mut state = UiState {
            view: ViewMode::Pro,
            direction: DeviceDirection::Input,
            devices: vec![device("Speakers", DeviceDirection::Output), microphone],
            ..UiState::default()
        };
        state.set_selection(DeviceDirection::Output, Some(0));
        state.set_selection(DeviceDirection::Input, Some(1));
        state
    }

    #[test]
    fn only_a_bluetooth_microphone_s_picker_explains_when_it_wakes() {
        let state = on_the_microphone(bluetooth_microphone());
        assert_eq!(
            device_tip(&state, DeviceDirection::Input).as_deref(),
            Some(BLUETOOTH_MICROPHONE_TIP)
        );
        assert_eq!(device_tip(&state, DeviceDirection::Output), None);

        // A USB headset says `headset` too, and is awake whenever its lane is.
        let usb = AudioDevice {
            name: "alsa_input.usb-Jabra_Evolve2".to_owned(),
            form_factor: "headset".into(),
            ..device("Jabra Evolve2", DeviceDirection::Input)
        };
        assert_eq!(
            device_tip(&on_the_microphone(usb), DeviceDirection::Input),
            None
        );

        // WirePlumber 0.4's own node for the headset's microphone is one as well.
        let old = AudioDevice {
            name: "bluez_input.AC_80_0A_12_34_56.0".to_owned(),
            ..bluetooth_microphone()
        };
        assert!(is_bluetooth_microphone(&old));

        let quiet = UiState {
            hide_tooltips: true,
            ..on_the_microphone(bluetooth_microphone())
        };
        assert_eq!(
            device_tip(&quiet, DeviceDirection::Input),
            None,
            "\"Hide help tips\" hides it"
        );
    }

    #[test]
    fn hovering_a_bluetooth_microphone_s_picker_shows_the_tip() {
        use crate::layout;
        use crossfx_core::ThemeMode;
        use egui::Event;

        let mut harness = testing::Harness::new(ThemeMode::Dark);
        harness.ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let over = layout::pro::device_combo(DeviceDirection::Input).center();
        // A frame to hover, one to lay the tip out, one that paints it.
        let shown = |harness: &mut testing::Harness, state: &UiState| {
            harness.frame(state, vec![Event::PointerMoved(over)]);
            harness.frame(state, Vec::new());
            let (_, shapes) = harness.frame(state, Vec::new());
            testing::texts(&shapes)
                .into_iter()
                .any(|(text, _, _)| text == BLUETOOTH_MICROPHONE_TIP)
        };
        assert!(shown(
            &mut harness,
            &on_the_microphone(bluetooth_microphone())
        ));
        let usb = device("USB microphone", DeviceDirection::Input);
        assert!(!shown(&mut harness, &on_the_microphone(usb)));
    }

    #[test]
    fn a_long_modified_preset_keeps_its_mark_at_off_and_loses_it_with_the_name_at_interface() {
        // 0.4.0 audit #26, and set back at «Like the original FxSound LLC» = Interface
        // (`FxTheme.cpp:128-133` cuts the whole label).
        use crate::layout;
        use crate::widgets::combo;
        use crossfx_core::{ThemeMode, WindowsParity};

        let long = "Evening Headphones Mix For The Late Train Home And Back Again";
        let state = |level: WindowsParity| UiState {
            presets: vec![PresetEntry {
                name: long.to_owned(),
                factory: false,
                modified: true,
            }],
            selected_preset: Some(0),
            windows_parity: level,
            ..UiState::default()
        };
        let closed = layout::pro::preset_combo();
        // Each text painted in the closed box, and whether it was cut.
        let painted = |level: WindowsParity| {
            let mut harness = testing::Harness::new(ThemeMode::Dark);
            let shapes = harness.settle(&state(level));
            shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text)
                        if closed.contains(clipped.shape.visual_bounding_rect().center()) =>
                    {
                        Some((text.galley.text().to_owned(), text.galley.elided))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let off = painted(WindowsParity::Off);
        assert!(
            off.contains(&(combo::MODIFIED_SUFFIX.to_owned(), false)),
            "the mark is drawn whole: {off:?}"
        );
        let windows = painted(WindowsParity::Interface);
        assert_eq!(
            windows,
            [(combo::preset_label(long, true), true)],
            "one label, cut with its mark"
        );
    }

    /// A preset list showing `name`, its changes unsaved or not.
    fn preset_state(view: ViewMode, name: &str, modified: bool) -> UiState {
        UiState {
            view,
            presets: vec![PresetEntry {
                name: name.to_owned(),
                factory: false,
                modified,
            }],
            selected_preset: Some(0),
            ..UiState::default()
        }
    }

    fn preset_box(view: ViewMode) -> Rect {
        match view {
            ViewMode::Pro => crate::layout::pro::preset_combo(),
            ViewMode::Lite => crate::layout::lite::preset_combo(),
        }
    }

    #[test]
    fn a_long_modified_rule_label_keeps_its_star_beside_the_undo_button_in_both_views() {
        use crossfx_core::WindowsParity;
        let long = "Evening Headphones Mix For The Late Train Home And Back Again";
        for view in [ViewMode::Pro, ViewMode::Lite] {
            let rect = preset_box(view);
            let state = UiState {
                windows_parity: WindowsParity::Off,
                rule_app: Some("Battlefield 6".to_owned()),
                ..preset_state(view, long, true)
            };
            let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
            let shapes = harness.settle(&state);
            let boxed: Vec<(String, Rect, bool)> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => {
                        let bounds = clipped.shape.visual_bounding_rect();
                        rect.contains(bounds.center())
                            .then(|| (text.galley.text().to_owned(), bounds, text.galley.elided))
                    }
                    _ => None,
                })
                .collect();
            assert!(
                boxed
                    .iter()
                    .any(|(text, ..)| text == combo::MODIFIED_SUFFIX),
                "{view:?}: the star was lost: {boxed:?}"
            );
            let command_left = combo::button_box(rect).left();
            for (text, bounds, _) in &boxed {
                assert!(
                    bounds.left() >= rect.left() && bounds.right() <= command_left + 0.5,
                    "{view:?}: {text:?} at {bounds:?} crosses the undo button at {command_left}"
                );
            }
            assert!(
                boxed.iter().any(|(_, _, elided)| *elided),
                "{view:?}: the long name was not elided: {boxed:?}"
            );
            let joined: String = boxed.iter().map(|(text, ..)| text.as_str()).collect();
            assert!(
                joined.contains('\u{00b7}'),
                "{view:?}: the application suffix is missing: {boxed:?}"
            );
        }
    }

    #[test]
    fn a_changed_preset_has_an_undo_button_in_its_closed_box_that_does_not_open_the_list() {
        use crossfx_core::WindowsParity;
        let undo = [UiAction::UndoPresetChangesFor {
            direction: crossfx_core::DeviceDirection::Output,
            name: "Rock".to_owned(),
        }];
        for view in [ViewMode::Pro, ViewMode::Lite] {
            let at = combo::button_box(preset_box(view)).center();
            for parity in WindowsParity::SLIDER_LEVELS {
                let state = UiState {
                    windows_parity: parity,
                    ..preset_state(view, "Rock", true)
                };
                let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
                harness.settle(&state);
                assert_eq!(harness.click(&state, at), undo, "{view:?} {parity:?}");
                assert_eq!(harness.click(&state, at), undo, "no list came up over it");

                // With the power off it goes where the menu's item goes grey.
                let off = UiState {
                    power: false,
                    ..state
                };
                let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
                harness.settle(&off);
                let sent = harness.click(&off, at);
                assert_eq!(!sent.is_empty(), off.undo_offered(), "{view:?} {parity:?}");
            }
        }
    }

    #[test]
    fn without_changes_or_with_the_list_open_there_is_no_undo_button() {
        for view in [ViewMode::Pro, ViewMode::Lite] {
            let rect = preset_box(view);
            let at = combo::button_box(rect).center();
            let clean = preset_state(view, "Rock", false);
            let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
            harness.settle(&clean);
            assert!(harness.click(&clean, at).is_empty(), "it opened the list");

            let changed = preset_state(view, "Rock", true);
            let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
            harness.settle(&changed);
            harness.click(&changed, rect.left_center() + egui::vec2(20.0, 0.0));
            harness.settle(&changed);
            assert!(harness.click(&changed, at).is_empty(), "it closed the list");
            harness.settle(&changed);
            assert_eq!(
                harness.click(&changed, at),
                [UiAction::UndoPresetChangesFor {
                    direction: crossfx_core::DeviceDirection::Output,
                    name: "Rock".to_owned(),
                }],
                "and the button is back"
            );
        }
    }

    #[test]
    fn tab_goes_from_the_preset_list_to_the_undo_button_and_enter_presses_it() {
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let state = preset_state(ViewMode::Pro, "Rock", true);
        let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
        harness.settle(&state);
        let mut sent = Vec::new();
        for _ in 0..40 {
            harness.frame(&state, vec![key(egui::Key::Tab)]);
            harness.frame(&state, Vec::new());
            let focused = harness.ctx.memory(egui::Memory::focused);
            if focused == Some(egui::Id::unique("fx_icon_button").with("undo_preset_changes")) {
                sent = harness.frame(&state, vec![key(egui::Key::Enter)]).0;
                harness.frame(&state, Vec::new());
                break;
            }
        }
        assert_eq!(
            sent,
            [UiAction::UndoPresetChangesFor {
                direction: crossfx_core::DeviceDirection::Output,
                name: "Rock".to_owned(),
            }]
        );
        assert_eq!(
            harness.ctx.memory(egui::Memory::focused),
            Some(egui::Id::unique("fx_combo_box").with("preset_list"))
        );
    }

    #[test]
    fn the_undo_button_never_takes_the_mark_of_a_name_the_box_would_hold() {
        use crossfx_core::WindowsParity;
        // Whole in the box's own room, too long beside the button.
        let name = "Evening Headphones";
        for parity in WindowsParity::SLIDER_LEVELS {
            let rect = preset_box(ViewMode::Lite);
            let state = UiState {
                windows_parity: parity,
                ..preset_state(ViewMode::Lite, name, true)
            };
            let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
            let shapes = harness.settle(&state);
            let mark = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == combo::MODIFIED_SUFFIX => {
                        Some(clipped.shape.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{parity:?}: no mark"));
            assert!(
                mark.right() <= combo::button_box(rect).left(),
                "{parity:?}: {mark:?}"
            );
        }
    }

    #[test]
    fn a_rule_shows_the_middle_dot_and_w3_tip_in_both_views() {
        use crate::state::RULE_BY_APP_TOOLTIP;
        use crossfx_core::i18n::tr_args;
        for view in [ViewMode::Pro, ViewMode::Lite] {
            let mut state = preset_state(view, "Gaming", false);
            state.rule_app = Some("Battlefield 6".to_owned());
            let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
            harness.ctx.all_styles_mut(|style| {
                style.interaction.tooltip_delay = 0.0;
                style.interaction.show_tooltips_only_when_still = false;
            });
            let shapes = harness.settle(&state);
            let painted: Vec<String> = testing::texts(&shapes)
                .into_iter()
                .map(|(text, ..)| text)
                .collect();
            let expected = "Gaming \u{00b7} Battlefield 6";
            assert!(painted.concat().contains(expected), "{view:?}: {painted:?}");
            let over = match view {
                ViewMode::Pro => layout::pro::preset_combo().center(),
                ViewMode::Lite => layout::lite::preset_combo().center(),
            };
            let tip = tr_args(RULE_BY_APP_TOOLTIP, &["Battlefield 6"]);
            let shown = harness.rest(&state, over);
            assert!(shown.iter().any(|text| text == &tip), "{view:?}: {shown:?}");
            let hidden = UiState {
                hide_tooltips: true,
                ..state.clone()
            };
            let shown = harness.rest(&hidden, over);
            assert!(!shown.iter().any(|text| text == &tip), "{view:?}");
            // With a hand pick over it, `rule_app` is empty and the box shows the plain name.
            let plain = UiState {
                rule_app: None,
                ..state
            };
            let mut harness = testing::Harness::new(crossfx_core::ThemeMode::Dark);
            let shapes = harness.settle(&plain);
            let painted: Vec<String> = testing::texts(&shapes)
                .into_iter()
                .map(|(text, ..)| text)
                .collect();
            assert!(painted.iter().any(|text| text == "Gaming"), "{view:?}");
            assert!(
                !painted.iter().any(|text| text.contains("Battlefield 6")),
                "{view:?}: {painted:?}"
            );
        }
    }

    #[test]
    fn fresh_scratch_holds_no_gesture_and_no_animation() {
        let scratch = ViewScratch::new();
        assert!(!scratch.is_dragging_window());
        assert!(scratch.eq.dragged_band().is_none());
        assert!(scratch.eq.hovered_band().is_none());
        assert!(scratch.visualizer.is_settled());
        assert!(scratch.logo_fade.abs() < 1e-6);
        assert_eq!(scratch, ViewScratch::default());
    }

    #[test]
    fn resetting_scratch_forgets_a_drag_and_a_running_crossfade() {
        let mut scratch = ViewScratch::new();
        scratch.window_drag = true;
        scratch.logo_fade = 0.4;
        assert!(scratch.is_dragging_window());
        scratch.reset();
        assert!(!scratch.is_dragging_window());
        assert!(scratch.logo_fade.abs() < 1e-6);
    }
}
