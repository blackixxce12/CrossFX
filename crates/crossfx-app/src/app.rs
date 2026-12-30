//! The controller: the one place that turns what the user did into real effects.
//!
//! This is the port of `FxController` (`fxsound/Source/GUI/FxController.cpp`, 2914 lines), minus
//! its broadcaster. The original is a singleton that every view reaches into; here the data flows
//! one way:
//!
//! ```text
//!   UiState ──► views render ──► UiResponse(Vec<UiAction>) ──► App::handle ──┐
//!      ▲                                                                      │
//!      └──────────── meters, device list, preset list ◄────────── engine ◄────┘
//! ```
//!
//! Nothing below the views knows about egui, and nothing in the UI crate knows about PipeWire or
//! the file system, so each half can be tested without the other.

use crossfx_audio::EngineHandle;
use crossfx_core::{
    AudioDevice, DeviceDirection, DspCompat, Effect, EqBand, Preset, Settings, ThemeMode,
    ThemePreset, ViewMode, WindowsParity,
    messages::{AudioToUi, DspEvent, DspParams, InputDspParams, Meters, UiToAudio},
    scale,
};
use crossfx_dsp::preset::{
    MusicControls, MusicLevels, bands_of, ladder_in, music_controls, write_music_params,
};
use crossfx_preset::{
    EndBands, InputPresetStore, PresetFile, PresetStore, Store, input::InputPreset,
};
use crossfx_ui::{
    AssetCache, Palette, UiAction, UiState,
    dialogs::{
        CalibrationAction, CalibrationView, ExportState, ImportState, ImportSummary,
        OverwriteChoice, PresetsAction,
    },
    modes::E3_DRIVER,
    state::{EqSolo, NoticeLink, PresetEntry, VB_CABLE_PAGE},
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::audio_link::{AudioLink, FakeEngine};
use crate::calibration::{
    self, Calibration, CalibrationState, Command as CalibrationCommand, Lane,
};
use crate::cli::PresetCommand;
use crate::events::{AppEvent, LaneState, Published};
use crate::notify::{Message, Notifier};
use crate::priority;
use crossfx_core::apo::CaptureMetersState;
use crossfx_core::i18n::{self, tr, tr_args};
use crossfx_core::settings::CalibrationRecord;
use crossfx_ui::dialogs::settings::{DevicePriority, LINK_COPIED, SettingsState};

mod alerts;
pub(crate) mod apo;
mod cable_names;
mod device_notices;
mod driver;
pub mod driver_setup;
pub(crate) mod effect_setup;
mod hotkeys;
mod mcp;
#[cfg(test)]
mod mcp_tests;
pub(crate) mod mode_record;
mod modes;
mod output_calibration;
mod per_app;
mod speed;
mod updates;
mod wireplumber;
mod words;

pub use driver::{Aside, Hold, LaneTrouble, LossDecision, loss_notice};
pub use driver_setup::DriverPrompt;
pub use per_app::{
    AppRuleRefusal, ListedApp, NamedAppRule, apps_named, list_apps, unseen_description, unseen_key,
};
pub use speed::{
    REINSTALL_NOTICE, RETRY_INTERVAL, RateRefusal, ReverbReason, ReverbState, SPEED_MODES_HIDDEN,
    WATCH_INTERVAL,
};
pub use updates::UPDATE_QUESTION;
pub use words::Words;

/// The characters `PresetNameInputFilter` strips from a typed preset name
/// (`FxPresetNameEditor.cpp:6-33`): the Windows reserved-filename set, kept on Linux so a preset
/// saved here can be copied to the original FxSound for Windows unchanged
/// (`docs/spec/03-controls.md` §11.2).
pub const FORBIDDEN_PRESET_NAME_CHARS: &str = "<>:\"/\\|?*";

/// `setInputRestrictions(64)` (`FxPresetNameEditor.cpp:52`, `FxMainWindow.cpp:58`).
pub const MAX_PRESET_NAME_CHARS: usize = 64;

/// How long after the engine first reports a new per-device volume ([`AudioToUi::TargetVolume`])
/// the settings file is written. Counted from the first report, not the last, so a volume that
/// keeps moving is still saved about once a second, and a mixer drag costs one write rather than
/// one per step. Whatever is still unsaved at exit is written by [`App::shutdown`].
const VOLUME_SAVE_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// How long unsaved edits wait before they are stashed in their autosave, counted from the first
/// edit since the last stash (0.4.0 audit #47): the original's `FxController` stashes the selected
/// preset's edits once a minute (`FxController.cpp:2101-2110`), and CrossFX only did on a switch
/// and on the way out, so a crash, a `SIGKILL` or a compositor going down lost every edit since
/// the preset was picked. A minute of quiet costs nothing: the deadline is one [`Instant`], set by
/// an edit and cleared by the stash.
pub const AUTOSAVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// `FxModel::isPresetNameValid` (`FxModel.cpp:142-153`): a name can be used for a new preset when
/// it is not blank and no preset already has it, compared case-insensitively.
#[must_use]
pub fn preset_name_available(existing: &[PresetEntry], name: &str) -> bool {
    name_available_among(existing.iter().map(|p| p.name.as_str()), name)
}

/// [`preset_name_available`] over any list of names: a store's own entries, which an import
/// asks after every file it adds, rather than the list the picker last showed.
fn name_available_among<'a>(existing: impl IntoIterator<Item = &'a str>, name: &str) -> bool {
    let wanted = name.trim();
    if wanted.is_empty() {
        return false;
    }
    let wanted = wanted.to_lowercase();
    !existing.into_iter().any(|p| p.to_lowercase() == wanted)
}

/// [`preset_name_available`] for renaming the preset `old`: the preset does not stand in its own
/// way, so a rename that changes only letter case — `rock` to `Rock` — is allowed (0.4.0 audit
/// #19; the original checks against every preset, itself included, `FxPresetNameEditor.cpp:104-117`,
/// and refused it). Renaming a preset to exactly its own name is not a rename.
#[must_use]
pub fn rename_name_available(existing: &[PresetEntry], old: &str, name: &str) -> bool {
    let wanted = name.trim();
    if wanted.is_empty() || wanted == old {
        return false;
    }
    let wanted = wanted.to_lowercase();
    !existing
        .iter()
        .any(|p| p.name != old && p.name.to_lowercase() == wanted)
}

/// Why a preset command is refused: the reasons the hamburger menu greys an item out
/// (`FxMainWindow.cpp:536-543`), which the command line, the control socket and D-Bus answer with
/// rather than doing what the menu would never offer (the original's `FxController.cpp:377-448`).
/// One rule, [`App::preset_command_allowed`], for all of them.
///
/// The text ([`std::fmt::Display`]) is what `crossfx` prints on stderr and what a D-Bus caller
/// gets with `io.github.blackixxce12.CrossFX.Error.Refused`: English, and naming the options that
/// get round it, like every other refusal of the command path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// `--preset` with a name the edit direction's list does not have; whether the other lane's
    /// list has it, which is what the message then says how to reach.
    UnknownPreset {
        lane: DeviceDirection,
        name: String,
        other_lane_has_it: bool,
    },
    /// Nothing is selected to save, overwrite, undo, rename or delete.
    NoPresetSelected,
    /// Overwrite with no unsaved changes: there is nothing to save.
    NothingToSave {
        preset: String,
    },
    /// Save New Preset of a preset with no unsaved changes at «Как в оригинальном FxSound LLC» =
    /// Interface and above, where it is offered only with changes, as in the original (0.4.0 audit
    /// #17).
    NothingToSaveAsNew {
        preset: String,
    },
    /// Undo with no unsaved changes.
    NothingToUndo {
        preset: String,
    },
    /// Overwrite or Undo while an application's preset is still heard after its rule ended and the
    /// user's own is due back: they would act on a preset the user did not choose.
    OwnPresetDue {
        preset: String,
    },
    /// Overwrite of a preset that ships with CrossFX, which would leave a user copy shadowing it.
    FactoryOverwrite {
        preset: String,
    },
    FactoryRename {
        preset: String,
    },
    FactoryDelete {
        preset: String,
    },
    /// Rename of a preset with unsaved changes: what moves is the saved file, and the edits would
    /// be left behind under a name that is gone.
    UnsavedChanges {
        preset: String,
    },
    /// Save New Preset or Rename to a name a preset already has, compared case-insensitively.
    NameTaken {
        name: String,
    },
    /// Save New Preset or Rename to a blank name.
    EmptyName,
    /// Save New Preset at the user-preset cap ([`App::max_user_presets`]).
    LimitReached {
        max: usize,
    },
}

impl Refusal {
    /// Whether the name is all that is wrong: Save New Preset and Rename Preset open an editor
    /// under their row that asks for the name and checks it as it is typed, so the row itself is
    /// offered whatever the name.
    #[must_use]
    pub const fn is_about_the_name(&self) -> bool {
        matches!(self, Self::NameTaken { .. } | Self::EmptyName)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownPreset {
                lane,
                name,
                other_lane_has_it,
            } => {
                write!(f, "no {} preset is called {name:?}", lane.key())?;
                if *other_lane_has_it {
                    let other = lane.other();
                    write!(
                        f,
                        "; it is {} preset, so add --edit={} to select it",
                        lane_noun(other),
                        other.key()
                    )?;
                }
                Ok(())
            }
            Self::OwnPresetDue { preset } => f.write_str(&per_app::own_preset_due_text(preset)),
            Self::NoPresetSelected => f.write_str("no preset is selected"),
            Self::NothingToSave { preset } => {
                write!(f, "{preset:?} has no unsaved changes to save")
            }
            Self::NothingToSaveAsNew { preset } => write!(
                f,
                "{preset:?} has no unsaved changes: with \"Like the original FxSound LLC\" on, a \
                 new preset is saved from unsaved changes only, as in the original; \
                 --windows-parity=off saves a copy"
            ),
            Self::NothingToUndo { preset } => {
                write!(f, "{preset:?} has no unsaved changes to undo")
            }
            Self::FactoryOverwrite { preset } => write!(
                f,
                "{preset:?} is a factory preset and cannot be overwritten; save the changes as a \
                 new preset with --save_preset"
            ),
            Self::FactoryRename { preset } => {
                write!(f, "{preset:?} is a factory preset and cannot be renamed")
            }
            Self::FactoryDelete { preset } => {
                write!(f, "{preset:?} is a factory preset and cannot be deleted")
            }
            Self::UnsavedChanges { preset } => write!(
                f,
                "{preset:?} has unsaved changes; save them with --overwrite_preset or drop them \
                 with --undo_preset before renaming it"
            ),
            Self::NameTaken { name } => write!(f, "a preset called {name:?} already exists"),
            Self::EmptyName => f.write_str("a preset name cannot be empty"),
            Self::LimitReached { max } => write!(
                f,
                "the limit of {max} user presets is reached; delete one before saving another"
            ),
        }
    }
}

/// "an output" / "an input", for a message about a lane's preset.
const fn lane_noun(lane: DeviceDirection) -> &'static str {
    match lane {
        DeviceDirection::Output => "an output",
        DeviceDirection::Input => "an input",
    }
}

/// Which of the hamburger menu's preset items are offered: each is
/// [`App::preset_command_allowed`] for its command (`FxMainWindow.cpp:536-543`), with the power on
/// or off (0.4.0 audit R7). Export and Import are not preset commands; they are offered whether or
/// not the preset has unsaved changes (0.4.0 audit #18), except at «Как в оригинальном FxSound LLC»
/// = Interface and above, where unsaved changes grey them out as in the original, and the power off
/// greys out all seven.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PresetMenu {
    pub save_new: bool,
    pub overwrite: bool,
    pub undo: bool,
    pub rename: bool,
    pub delete: bool,
    pub export: bool,
    pub import: bool,
}

/// What the window shows for one lane: the design's `ChainControls` (0.4.0 design §1.4), of which
/// [`App`] keeps one per lane ([`App::lane_controls`]).
///
/// A lane's controls live in [`UiState`] while that lane is the edit direction, because that is
/// what the views read and write. Switching the edit direction stores them in the lane's slot and
/// puts the other lane's back, so a look at the speakers' list never costs an unsaved equalizer
/// move on the microphone, and never re-applies a preset under a chain that is running. The
/// published snapshots (`params`, `input_params`) are what the engine runs; this is only what the
/// window shows.
#[derive(Debug, Clone)]
struct LaneControls {
    presets: Vec<PresetEntry>,
    selected_preset: Option<usize>,
    effects: [f32; Effect::COUNT],
    eq_on: bool,
    eq_bands: Vec<EqBand>,
    filter_q: f32,
    master_gain_db: f32,
    balance_db: f32,
    volume_leveling: f32,
    gate_on: bool,
    compressor_on: bool,
    deesser_on: bool,
    denoise_on: bool,
}

impl LaneControls {
    fn take(state: &UiState) -> Self {
        Self {
            presets: state.presets.clone(),
            selected_preset: state.selected_preset,
            effects: state.effects,
            eq_on: state.eq_on,
            eq_bands: state.eq_bands.clone(),
            filter_q: state.filter_q,
            master_gain_db: state.master_gain_db,
            balance_db: state.balance_db,
            volume_leveling: state.volume_leveling,
            gate_on: state.gate_on,
            compressor_on: state.compressor_on,
            deesser_on: state.deesser_on,
            denoise_on: state.denoise_on,
        }
    }

    fn put(self, state: &mut UiState) {
        state.presets = self.presets;
        state.selected_preset = self.selected_preset;
        state.effects = self.effects;
        state.eq_on = self.eq_on;
        state.eq_bands = self.eq_bands;
        state.filter_q = self.filter_q;
        state.master_gain_db = self.master_gain_db;
        state.balance_db = self.balance_db;
        state.volume_leveling = self.volume_leveling;
        state.gate_on = self.gate_on;
        state.compressor_on = self.compressor_on;
        state.deesser_on = self.deesser_on;
        state.denoise_on = self.denoise_on;
    }
}

/// What the selected voice preset itself says about the stages the Settings pane can override.
///
/// Captured when a preset is applied, because the published snapshot holds the *effective* values
/// — the override written over the preset — and an override set back to `Preset` has to find what
/// the preset said underneath it (0.4.0 design §2 & 3: the settings win when not `Preset`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PresetVoicing {
    /// The master switch, which a preset with no `[denoise]` table and `rnnoise = false` leaves
    /// off whatever its level says.
    pub(crate) rnnoise: bool,
    pub(crate) denoise_level: crossfx_core::DenoiseLevel,
    pub(crate) denoise_channels: crossfx_core::DenoiseChannelMode,
    /// The preset's own row, which may differ from its level's: kept whenever the level in force
    /// is the preset's.
    pub(crate) denoise_control: crossfx_core::DenoiseControl,
    pub(crate) deesser_mode: crossfx_core::DeEsserMode,
    pub(crate) dereverb: crossfx_core::DereverbLevel,
}

impl PresetVoicing {
    fn of(params: &InputDspParams) -> Self {
        Self {
            rnnoise: params.rnnoise,
            denoise_level: params.denoise_level,
            denoise_channels: params.denoise_channels,
            denoise_control: params.denoise_control,
            deesser_mode: params.deesser_mode,
            dereverb: params.dereverb,
        }
    }
}

/// Write the Settings pane's microphone settings over what the voice preset said.
///
/// - **Noise suppression** and **denoiser channels** are overrides: `Preset` follows the preset,
///   anything else wins. A pinned level also decides the master switch — `Off` stops the stage,
///   any other level runs it even on a preset that has no denoiser — and brings its own table
///   row, unless it is the level the preset already names, whose tuned row is kept.
/// - **De-esser mode** and **de-reverb** have no `Preset` choice, so they are read as "at least":
///   `Classic` and `Off`, the defaults, leave the preset's choice alone, and `Adaptive` or a
///   de-reverb level ask for more than a preset that says less. A shipped preset that asks for the
///   adaptive de-esser (Gaming Headset) keeps it on a fresh install; the design's "off unless a
///   preset or the setting asks" (§7) is the same rule for the de-reverb.
pub(crate) fn apply_microphone_settings(
    params: &mut InputDspParams,
    preset: &PresetVoicing,
    settings: &Settings,
) {
    use crossfx_core::{DeEsserMode, DenoiseLevel, DereverbLevel};

    let level = settings.noise_suppression.resolve(preset.denoise_level);
    params.denoise_level = level;
    params.denoise_control = if level == preset.denoise_level {
        preset.denoise_control
    } else {
        level.control()
    };
    params.rnnoise = match settings.noise_suppression.level() {
        Some(pinned) => pinned != DenoiseLevel::Off,
        None => preset.rnnoise,
    };
    params.denoise_channels = settings.denoise_channels.resolve(preset.denoise_channels);

    params.deesser_mode = if settings.deesser_mode == DeEsserMode::Adaptive {
        DeEsserMode::Adaptive
    } else {
        preset.deesser_mode
    };
    let rank = |level: DereverbLevel| DereverbLevel::ALL.iter().position(|l| *l == level);
    params.dereverb = if rank(settings.dereverb) > rank(preset.dereverb) {
        settings.dereverb
    } else {
        preset.dereverb
    };
}

/// A lane's controls as the kind of preset file that lane keeps: a `.fac` for the speakers, a TOML
/// voice preset for the microphone.
///
/// Every path that writes a preset — Save, Save New Preset, the autosave on switching away and the
/// one on the way out — builds one of these from the lane it is about and hands it to that lane's
/// store ([`App::autosave_lane_preset`], [`App::save_lane_preset`]). 0.3.0 built a `.fac` from the
/// window whichever lane it showed, so saving on a microphone filed the voice preset's equalizer
/// as a music preset named after it, in the speakers' store; with the kind carried in the type,
/// a voice preset has no route into the `.fac` store at all.
#[derive(Debug, Clone, PartialEq)]
enum LanePreset {
    Music(Preset),
    Voice(InputPreset),
}

impl LanePreset {
    fn name(&self) -> &str {
        match self {
            Self::Music(preset) => &preset.name,
            Self::Voice(preset) => &preset.name,
        }
    }

    fn direction(&self) -> DeviceDirection {
        match self {
            Self::Music(_) => DeviceDirection::Output,
            Self::Voice(_) => DeviceDirection::Input,
        }
    }
}

/// What the controller asks of a lane's preset store that does not depend on the file format:
/// the list, the unsaved-changes shadow, delete, rename, import and export. Both stores are a
/// [`Store`], so both answer through the one implementation below; loading, applying and saving
/// a preset do depend on the format and go through [`LanePreset`] instead.
///
/// Errors are the store's own message: they reach the log, and the window says only which preset
/// the operation failed on.
trait LaneStore {
    fn entries(&self) -> &[crossfx_preset::PresetEntry];
    /// The extension the store's files carry, without the dot — what Import looks for.
    fn extension(&self) -> &'static str;
    /// Whether an export of `name` to `dir` replaces a file ([`Store::export_replaces`]).
    fn export_replaces(&self, name: &str, dir: &Path) -> bool;
    fn rescan(&mut self);
    fn clear_autosave(&mut self, name: &str);
    /// Move a user preset to the trash ([`Store::delete`], 0.4.0 audit #16).
    fn delete(&mut self, name: &str) -> Result<(), String>;
    /// Give the user preset `old` the name `new`, moving its file and its autosave rather than
    /// copying and deleting them ([`Store::rename`], 0.4.0 audit #19).
    fn rename(&mut self, old: &str, new: &str) -> Result<(), String>;
    fn import(&mut self, source: &Path) -> Result<String, String>;
    fn export(&self, name: &str, dir: &Path, end_bands: EndBands) -> Result<PathBuf, String>;
}

impl<F: PresetFile> LaneStore for Store<F> {
    fn entries(&self) -> &[crossfx_preset::PresetEntry] {
        Store::entries(self)
    }

    fn extension(&self) -> &'static str {
        F::EXTENSION
    }

    fn export_replaces(&self, name: &str, dir: &Path) -> bool {
        Store::<F>::export_replaces(name, dir)
    }

    fn rescan(&mut self) {
        Store::rescan(self);
    }

    fn clear_autosave(&mut self, name: &str) {
        Store::clear_autosave(self, name);
    }

    fn delete(&mut self, name: &str) -> Result<(), String> {
        match Store::delete(self, name).map_err(|err| err.to_string())? {
            Some(crossfx_preset::trash::Discarded::Trash(path)) => {
                log::info!("{name}: moved to the trash as {}", path.display());
            }
            Some(crossfx_preset::trash::Discarded::Backup(path)) => {
                log::info!("{name}: kept as {}", path.display());
            }
            None => {}
        }
        Ok(())
    }

    fn rename(&mut self, old: &str, new: &str) -> Result<(), String> {
        Store::rename(self, old, new).map_err(|err| err.to_string())
    }

    fn import(&mut self, source: &Path) -> Result<String, String> {
        Store::import(self, source).map_err(|err| err.to_string())
    }

    fn export(&self, name: &str, dir: &Path, end_bands: EndBands) -> Result<PathBuf, String> {
        Store::export_with(self, name, dir, end_bands).map_err(|err| err.to_string())
    }
}

/// A `--output` or `--input` that arrived before the device list did (see
/// [`App::select_device_when_listed`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingDevice {
    lane: DeviceDirection,
    /// The name as the command line gave it, resolved once the list exists.
    name: String,
    /// A preset picked for `lane` while the name was waiting, which the device keeps when it is
    /// selected instead of bringing back the one it remembers — as it would had the list been
    /// there, the device selected first and the preset picked after it.
    preset: Option<String>,
}

/// An output picked in CrossFX that the engine has not answered about yet, and what the pick
/// replaced ([`App::output_picks`]).
struct OutputPick {
    picked: String,
    /// The preset in use before; `None` when one was picked along with the device.
    preset: Option<String>,
    /// The saved device before, and what the engine had last been told of it
    /// ([`App::announced_device`]).
    saved: String,
    announced: Option<String>,
}

/// Everything the running application owns.
pub struct App {
    /// What the views draw.
    pub state: UiState,
    /// The snapshot published to the audio thread.
    params: DspParams,
    input_params: InputDspParams,
    /// What the selected voice preset said before the Settings pane's overrides were written
    /// over it (see [`apply_microphone_settings`]).
    input_voicing: PresetVoicing,
    /// The audio thread's reason the echo canceller is not running, for the Settings pane.
    echo_cancel_detail: String,
    /// Why the PC's sound is not mixed into the microphone while asked for, or empty.
    pc_sound_detail: String,
    /// What the running echo canceller last reported finding (Windows: the microphone lane's
    /// own, `AudioToUi::EchoCancelStats`); `None` while it does not run.
    echo_cancel_stats: Option<crossfx_core::messages::EchoCancelStats>,
    /// The real device the output lane plays to, its mute and slider (Windows,
    /// `AudioToUi::RealOutput`); `None` while the lane does not play.
    real_output: Option<crossfx_core::silent_output::RealOutput>,
    /// What the engine knows of the microphone the input lane is attached to (Windows,
    /// `AudioToUi::Microphone`).
    microphone_facts: Option<crossfx_core::messages::MicrophoneFacts>,
    /// Real endpoint facts of the input devices (`AudioToUi::InputDeviceFacts`), used by the
    /// calibration wizard instead of guessing from localized descriptions.
    input_device_facts: Vec<crossfx_core::messages::InputDeviceFacts>,
    /// What is known of the devices' effects (Windows, `AudioToUi::DeviceEffects`).
    device_effects: crossfx_core::enhancers::DeviceEffects,
    /// The virtual cable's names ([`cable_names`]).
    cable_naming: cable_names::CableNaming,
    /// What the user is told of both ([`device_notices`]).
    device_notices: device_notices::DeviceNotices,
    /// The stage ordering the selected voice preset names, as last told to the audio thread.
    /// Not part of the snapshot, because the audio thread cannot act on it in place: a chain is
    /// built, not set, and the building happens on its main loop.
    input_chain: String,
    /// The microphone's presets: the shipped voice set, read-only, and the user's own under
    /// `presets/Input/`, with their unsaved edits under `Input/AutoSave/` (0.4.0 design §1.4).
    ///
    /// A separate store from `presets`, not a second source for the same one: a `.fac` and a voice
    /// preset describe different chains, and a name can mean one thing in each.
    voice_presets: InputPresetStore,
    /// Whether a device list has ever arrived from the audio thread.
    ///
    /// The control socket answers as soon as the GUI thread is up, which is before PipeWire has
    /// finished enumerating. Until this is true, "no device is called that" and "no device list
    /// yet" are the same observation, and they call for opposite answers.
    devices_seen: bool,
    /// The last thing the audio thread said about each lane, outputs first (see
    /// [`lane_index`]), for `--status` and `--watch`.
    audio_status: [crossfx_core::AudioStatus; 2],
    /// What each lane is attached to, as the engine last said ([`AudioToUi::Attached`]); `None`
    /// while the lane has no nodes. Outputs first.
    attached: [Option<String>; 2],
    /// Per lane, whether the engine has said what the lane is attached to since start-up — any
    /// [`AudioToUi::Attached`]. Until it has, an enabled lane is shown on the device the settings
    /// file names ([`App::unlisted_device`]).
    attachment_heard: [bool; 2],
    /// The device each lane was asked to attach to and the engine has not answered about yet —
    /// the user's pick, or the saved device announced at start-up. Outputs first. Shown in the
    /// lane's combo in place of what the lane is attached to (see [`lane_selection`]), because it
    /// is where the lane is going: a device list or news about the other lane arriving in the
    /// meantime does not take the pick back. The lane's next [`AudioToUi::Attached`] or error is
    /// the engine's answer and ends it, so it never outlives that answer.
    requested_device: [Option<String>; 2],
    /// The outputs picked and not answered about yet, the earliest first: what a pick APO mode
    /// cannot take gives back ([`App::output_pick_refused`]). More than one only when the user
    /// picks again before the engine has answered ([`App::answer_output_picks`]).
    output_picks: VecDeque<OutputPick>,
    /// The device each lane's preset goes with, outputs first: the saved device at start-up, then
    /// every device the lane attaches to. Unlike `attached` it outlives a detach, a reconnect and
    /// the wait for a lane's first attachment, so a lane that attaches to the device it was
    /// already on has not moved (see [`AudioToUi::Attached`]), and a preset picked in the meantime
    /// — `--preset` at a cold start among them — stays. `None` only for a lane with no saved
    /// device that has not attached yet.
    preset_device: [Option<String>; 2],
    /// When the per-device volumes the engine reported last, or the visualizer's intensity being
    /// dragged, are due to be written to the settings file (see [`VOLUME_SAVE_DELAY`]).
    volume_save_due: Option<Instant>,
    /// When the unsaved edits are next due to be stashed in their autosaves ([`AUTOSAVE_INTERVAL`]
    /// after the first edit since the last time), or `None` while nothing has been edited since.
    autosave_due: Option<Instant>,
    /// The equalizer band being soloed in the window and what the lane plays meanwhile, with the
    /// lane it was started on ([`UiAction::SoloBand`]). Played, never stored: it is laid over the
    /// snapshot on its way to the audio thread ([`App::played_params`]) and nowhere else.
    solo: Option<(DeviceDirection, EqSolo)>,
    /// A `--output` or `--input` that arrived before the list did, waiting for it — at most one
    /// per lane, so `--output X --input Y` at login waits for both.
    pending_devices: Vec<PendingDevice>,
    /// Persisted settings, saved when they change rather than on a timer.
    settings: Settings,
    /// Factory and user presets.
    presets: PresetStore,
    /// The speakers' preset as loaded, so "undo changes" has something to go back to and a save
    /// keeps what the window has no control for.
    loaded_preset: Option<Preset>,
    /// The microphone's voice preset as loaded, for the same two reasons: a voice preset saved
    /// from the window keeps its gate, compressor, de-esser, denoiser and chain, none of which the
    /// window can move. Kept per lane, as `loaded_preset` is, so either lane can be saved or
    /// stashed whichever one the window shows.
    loaded_voice: Option<InputPreset>,
    /// The audio engine, or `None` when PipeWire could not be reached.
    engine: Option<AudioLink>,
    /// Rasterised artwork.
    pub assets: AssetCache,
    /// Whether the settings file needs writing.
    settings_dirty: bool,
    /// `false` in tests, so a test run can never write over the user's real settings file.
    persist: bool,
    /// Where a test that looks at the settings' saves has them written.
    #[cfg(test)]
    settings_file: Option<PathBuf>,
    /// The files a save of which was refused this run because, held through the load, they are
    /// not files CrossFX can write its changes into ([`App::save_failed`]): each is told once.
    refused_saves: Vec<PathBuf>,
    /// The notices the desktop hears while the window is out of sight ([`alerts`]).
    alerts: alerts::Alerts,
    /// The notice last put up: its text then, and its words ([`words`]).
    notice_up: Option<(String, Words)>,
    /// Where Export Presets writes. A field rather than a constant so the tests can point it at
    /// a scratch directory instead of the user's documents.
    export_dir: PathBuf,
    /// The device selection last handed to the engine for each lane, outputs first, so a saved
    /// choice goes out once per appearance of that device rather than on every device list (see
    /// [`saved_device_to_announce`]).
    announced_device: [Option<String>; 2],
    /// The desktop-notification worker (`docs/spec/06-dialogs.md` §6.6).
    notifier: Notifier,
    /// Toasts are held back until construction is over: adopting the saved preset at start-up
    /// is not something to announce.
    notifications_armed: bool,
    /// The "CrossFX in system tray" tip is shown once per process (`FxController.cpp:920-926`).
    tray_tip_shown: bool,
    /// Each lane's controls, outputs first ([`lane_index`]) — the design's
    /// `PerDirection<ChainControls>` (§1.4), in the `[_; 2]` form every other per-lane field here
    /// takes.
    ///
    /// The edit direction's slot is empty: its controls are in [`UiState`], live, where the views
    /// read and write them. The other lane's slot holds that lane's controls exactly as the window
    /// last left them, unsaved edits and all. Start-up enters both lanes
    /// ([`App::adopt_saved_presets`]), so from then on the lane not being edited always has its
    /// controls here; a slot is otherwise empty only for a lane an app has never shown, which
    /// only [`App::headless_for_tests`] builds.
    lane_controls: [Option<LaneControls>; 2],
    /// What changed since the last [`App::drain_events`], in the order it changed: the one source
    /// of `--watch`, the D-Bus signals and the tray (0.4.0 design §10). Filled at each mutation,
    /// never by comparing the whole state on a timer.
    events: Vec<AppEvent>,
    /// What those events have said so far, so that a mutation which leaves a thing as the stream
    /// last described it says nothing (see [`Published`]).
    published: Published,
    /// Something the tray draws changed that no event names: the theme, the language, the preset
    /// list under an unchanged selection, or sound starting or stopping on the shown lane (see
    /// [`App::take_tray_refresh`]).
    tray_stale: bool,
    /// The calibration wizard, while it is open (0.4.0 design §8): driven from
    /// [`App::poll_audio`] with the input lane's meters, drawn through [`App::calibration_view`].
    calibration: Option<CalibrationState>,
    /// The calibration window for speakers and headphones (AGENTS.md 3.13), while it is open:
    /// driven from [`App::poll_audio`] with the output lane's meters (`app/output_calibration`).
    output_calibration: Option<crate::output_calibration::Wizard>,
    /// The list of headphone profiles that window can search. `None` until
    /// [`App::serve_updates`], which only the running program calls: no test asks a server.
    headphone_list: Option<crate::catalogue::Shelf>,
    /// The real device and port the output lane plays on, as the engine last said
    /// (`AudioToUi::CalibrationPlace`): what the window keeps its entry under.
    calibration_place: Option<(String, String)>,
    /// The power and «Like the original FxSound LLC»'s sound when the window last looked: a
    /// change stops a test sound.
    calibration_sound_state: (bool, bool, bool, Option<crossfx_core::audio_mode::Entry>),
    /// The device ranking each lane's engine was last given ([`UiToAudio::SetDevicePriority`]),
    /// outputs first, so that a ranking goes out when it changes rather than with every device
    /// list (see [`crate::priority`]).
    priority_sent: [Option<UiToAudio>; 2],
    /// The system is asleep, or about to be: logind said `PrepareForSleep(true)` and has not said
    /// `false` since (U13, [`App::system_sleeping`]). Only so that the same word is said to the
    /// engine once: the silence while the system sleeps is the engine's, not the snapshots'.
    sleeping: bool,
    /// Per-application presets (`docs/0.4.0-apps.md`): the store of what the user chose for each
    /// application, the applications playing and recording now, and the routes the engine was
    /// last given for them (see [`per_app`]).
    apps: per_app::AppPresets,
    /// The window is up ([`App::set_window_shown`]): its microphone meters can be looking.
    window_shown: bool,
    /// The window is up but minimised ([`App::set_window_minimised`]):
    /// a change made now is out of sight, like one made with no window at all.
    window_minimised: bool,
    /// The window has the focus ([`App::set_window_focused`]): one behind others is not looked at.
    window_focused: bool,
    /// The calibration wizard's hold on the microphone, as it last asked (U9, U19).
    wizard_holds_microphone: bool,
    /// What the engine was last told about holding the microphone awake
    /// ([`UiToAudio::KeepInputAwake`], [`App::hold_microphone_as_needed`]).
    microphone_held: bool,
    /// A `--watch --meters` stream is open ([`App::watch_input_meters`]).
    input_meters_watched: bool,
    /// What the engine was last told about it ([`UiToAudio::WatchInputMeters`]).
    input_meters_asked: bool,
    /// Depth of an [`App::in_lane`] detour: while the window temporarily shows another lane the
    /// microphone hold is not recomputed until the edit lane is back in place.
    in_lane_depth: u32,
    /// True while [`App::mcp_call`] runs: its own edits are assistant changes and must not reset
    /// the governor's user ceilings.
    mcp_internal: bool,
    /// Settings ▸ Experimental's "Smooth moves in WirePlumber": CrossFX's hook in the user's
    /// WirePlumber, and the WirePlumber it goes into (roadmap 0.5.0 §7, D5).
    wireplumber: wireplumber::WirePlumberHost,
    /// On Windows, no virtual cable of any maker's is installed, as last read: the notice of a
    /// missing virtual device links to VB-CABLE's page, and Settings ▸ Audio offers it. Never
    /// on Linux.
    cable_missing: bool,
    /// How that is read: [`crate::platform::cable_missing`], or a test's answer.
    read_cable_missing: fn() -> bool,
    /// The speed modes' side: the browser server, the reverb gate, what the stream said of them
    /// (item 3.10, [`speed`]).
    browser: speed::BrowserLink,
    /// The assistant's output-lane envelope (`mcp_enabled` switch; [`crate::mcp::governor`]):
    /// held in memory only and never saved; non-assistant actions reset the affected ceilings to
    /// the current values (even when unchanged), while assistant calls never raise them. After a
    /// restart the saved level, including assistant changes, becomes the ceiling.
    governor: crate::mcp::governor::McpGovernor,
    /// The global keyboard shortcuts ([`hotkeys`]).
    hotkeys: hotkeys::HotkeyLink,
    /// The update check and "Save diagnostics…" ([`updates`]).
    help_tools: updates::HelpTools,
    /// The speed modes' reverb the speakers' chain was last given ([`App::mode_reverb`]).
    params_sent_reverb: crossfx_core::ModeReverb,
    /// The sound mode as the Windows engine last resolved it (`AudioToUi::AudioMode`, item 3.5):
    /// what the selector, `--status`, `--watch` and the notices N7, E3 and A9 say. `None` before
    /// the engine first read the endpoints, without an engine, and always on Linux, which has no
    /// sound modes.
    audio_mode: Option<crossfx_core::audio_mode::Resolution>,
    /// The microphone's audio input resolution (Windows, 1.2.1; `AudioToUi::AudioInput`):
    /// independent of the output sound mode, for the Audio input tab, status and mic_apo_due.
    audio_input: Option<crossfx_core::audio_mode::InputResolution>,
    /// An input APO set-up/repair helper run is in progress or just finished: `mic_apo_due`
    /// keeps the selected microphone GUID until the new input resolution/snapshot arrives.
    apo_input_setup: bool,
    /// The completion pending belongs to the input side (set on a succeeded input helper run).
    apo_input_completion: bool,
    /// The FxSound driver's app surface (`driver`): what the lanes' trouble and the notices N1–N11
    /// keep between the engine's messages.
    driver: driver::DriverSurface,
    /// The FxSound driver's install/remove actions, the once-only offer and their helper runs.
    driver_setup: driver_setup::DriverTools,
    /// The latest live APO status from the engine (`AudioToUi::ApoStatus`, rev 4 R4-D42):
    /// `--status --json`'s `heartbeat`/`fresh`, `--watch`'s `apo` event and the selector's pane.
    apo_status: Option<crossfx_core::apo::ApoStatusSnapshot>,
    /// The latest live capture APO ("CrossFX microphone") status from the engine
    /// (`AudioToUi::ApoMicrophone`, plan 3.2): `--status`'s `apo.microphone`, `--watch`, the
    /// selector, the microphone pane and the `mic_apo_due` record.
    apo_microphone: Option<crossfx_core::apo::ApoMicrophoneSnapshot>,
    /// Wakes the hidden SYSTEM capture-removal task best-effort when a cable took the microphone; a
    /// no-op in tests and off Windows.
    wake_capture_task: fn(),
    /// What `EngineState` says for the status: `registered_by` and `pending_removal`.
    apo_record: apo::ApoRecordInfo,
    /// Reads `EngineState`'s record (a test's seam never touches the registry).
    read_apo_record: fn() -> apo::ApoRecordInfo,
    /// Runs the elevated helper (a test's seam never raises a prompt).
    run_apo_helper: fn(apo::ApoHelperRequest) -> apo::ApoHelperResult,
    /// The helper thread's answer channel, while a run is in progress.
    apo_helper: Option<crossbeam_channel::Receiver<apo::ApoRunResult>>,
    /// Spawns the helper run thread (a test's seam makes spawn failure testable).
    apo_spawn: apo::ApoSpawn,
    /// The run in progress, for the lost-thread (`Disconnected`) branch and its mode restore.
    apo_run: Option<apo::ApoRun>,
    /// The elevated helper is running: every APO action is disabled.
    apo_busy: bool,
    /// A successful register/repair just finished: keep `mic_apo_due` until the engine's next
    /// resolution or capture snapshot arrives, so the stale pre-setup resolution cannot clear
    /// the registration the helper just wrote.
    apo_completion_pending: bool,
    /// When the window says that nothing can play through CrossFX, if that is still so then: the
    /// APO comes back within moments of the audio service ([`App::hold_no_mode`]).
    no_mode_due: Option<Instant>,
    /// The microphone endpoint the user's own word is on in this run: the one they picked last, or
    /// the one selected as they started a set-up, repair or removal of its effect. Only that word
    /// moves or clears `mic_apo_due` over a microphone; one Windows made the default does not.
    users_microphone: Option<String>,
    /// The microphone's lane was last heard to carry its sound to a virtual cable.
    microphone_on_cable: bool,
    /// The microphone a set-up or repair of its effect is about, from its start until the engine
    /// has seen its end ([`effect_setup`]).
    microphone_run: Option<effect_setup::MicrophoneRun>,
    /// The options of CrossFX's effect on a device: the helper's plan, the dialog, the choices.
    effect_setup: effect_setup::EffectSetups,
    /// Notice A10 was already raised this run (once per run, APO effective with microphone
    /// processing off).
    apo_calls_notified: bool,
    /// The paper record `HKCU\Software\CrossFX\Mode`: written on resolution changes, settings
    /// saves and clean exit; a in-memory record in tests.
    mode_record: mode_record::ModeRecordWriter,
}

impl App {
    /// Build the application state, load the settings and presets, and adopt the saved presets.
    ///
    /// A missing sound server is not fatal: the UI comes up, says so, and keeps working, which is
    /// far more useful than refusing to start.
    ///
    /// What the audio thread says wakes the GUI thread through `waker` (0.4.0 design §12): the
    /// engine's notifications are carried to the controller by a thread of their own that wakes
    /// it for each ([`crate::wake::forward`]).
    #[must_use]
    pub fn new(engine: Option<EngineHandle>, waker: &crate::wake::Waker) -> Self {
        let settings = Settings::load();
        crate::fonts::install(&settings, waker);
        let mut presets = PresetStore::with_default_dirs();
        presets.rescan();
        let mut voice_presets = InputPresetStore::with_default_dirs();
        voice_presets.rescan();
        let notifier = Notifier::new(settings.hide_notifications);
        let mut app = Self::start(
            settings,
            presets,
            voice_presets,
            engine.map(|engine| AudioLink::engine(engine, waker)),
            notifier,
            true,
        );
        // A file another program held through the load ([`crossfx_core::held`]): this run is on
        // the defaults where the user's file says otherwise, and the user is told which file and
        // why.
        for path in [
            Settings::config_path(),
            crossfx_core::AppRules::config_path(),
        ] {
            if crossfx_core::held::is_left_unread(&path) {
                let name = shown_name(&path);
                app.raise_about_a_file(Words::new(move || tr_args(
                    "%s was in use by another program: CrossFX started on the defaults and will save your changes into it",
                    &[&name],
                )));
            }
        }
        app
    }

    /// The start-up every run goes through, whatever the engine is: build the state from the
    /// settings, tell the engine what the settings file asks of it ([`startup_messages`]), and
    /// bring both lanes up on their saved presets, publishing both snapshots.
    fn start(
        settings: Settings,
        presets: PresetStore,
        voice_presets: InputPresetStore,
        engine: Option<AudioLink>,
        notifier: Notifier,
        persist: bool,
    ) -> Self {
        // A test's engine goes with a test's answer, not with what this machine has installed.
        let read_cable_missing = if matches!(engine, Some(AudioLink::Fake(_))) {
            || false
        } else {
            crate::platform::cable_missing
        };
        let cable_missing = read_cable_missing();
        let mut app = Self {
            state: UiState {
                power: settings.power,
                theme: settings.theme_mode,
                theme_preset: settings.theme_preset,
                visualizer_style: settings.visualizer_style,
                visualizer_intensity: settings.visualizer_intensity,
                snow_animation: settings.snow_active(),
                garland_animation: settings.garland_active(),
                rainbow_wordmark: settings.rainbow_wordmark,
                animate_without_sound: settings.animate_without_sound,
                view: settings.view,
                filter_q: settings.filter_q,
                master_gain_db: settings.master_gain,
                balance_db: settings.balance,
                volume_leveling: settings.volume_leveling,
                hide_tooltips: settings.hide_help_tooltips,
                windows_parity: settings.windows_parity.offered_or_below(),
                microphone_hidden: settings.microphone_hidden(crossfx_core::PLATFORM),
                // Until the engine's first input resolution and capture snapshot say whether
                // the capture APO is usable here, no microphone is known to be pickable without
                // a cable; `refresh_microphone_cable` updates this as soon as they arrive.
                microphone_needs_cable: cable_missing,
                pc_sound_on: settings.pc_sound_in_mic,
                ..UiState::default()
            },
            params: DspParams::default(),
            input_params: unvoiced_input_params(),
            input_voicing: PresetVoicing::of(&unvoiced_input_params()),
            echo_cancel_detail: String::new(),
            pc_sound_detail: String::new(),
            echo_cancel_stats: None,
            real_output: None,
            microphone_facts: None,
            input_device_facts: Vec::new(),
            device_effects: crossfx_core::enhancers::DeviceEffects::default(),
            cable_naming: cable_names::CableNaming::default(),
            device_notices: device_notices::DeviceNotices::default(),
            input_chain: crossfx_preset::input::DEFAULT_CHAIN.to_owned(),
            voice_presets,
            devices_seen: false,
            audio_status: [crossfx_core::AudioStatus::default(); 2],
            attached: [None, None],
            attachment_heard: [false, false],
            requested_device: [None, None],
            output_picks: VecDeque::new(),
            preset_device: DeviceDirection::ALL.map(|lane| {
                Some(settings.device_name(lane))
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
            }),
            volume_save_due: None,
            autosave_due: None,
            solo: None,
            pending_devices: Vec::new(),
            settings,
            presets,
            loaded_preset: None,
            loaded_voice: None,
            engine,
            assets: AssetCache::new(),
            settings_dirty: false,
            persist,
            #[cfg(test)]
            settings_file: None,
            refused_saves: Vec::new(),
            alerts: alerts::Alerts::default(),
            notice_up: None,
            export_dir: if persist {
                default_export_dir()
            } else {
                std::env::temp_dir().join("crossfx-test-export")
            },
            announced_device: [None, None],
            notifier,
            notifications_armed: false,
            tray_tip_shown: false,
            lane_controls: [None, None],
            events: Vec::new(),
            published: Published::default(),
            tray_stale: false,
            calibration: None,
            output_calibration: None,
            headphone_list: None,
            calibration_place: None,
            calibration_sound_state: (false, false, false, None),
            priority_sent: [None, None],
            sleeping: false,
            // `apps.toml`, beside the settings file. A run that must not write the user's files
            // keeps its choices in memory, as it keeps its settings.
            apps: if persist {
                per_app::AppPresets::load()
            } else {
                per_app::AppPresets::default()
            },
            window_shown: false,
            window_minimised: false,
            window_focused: false,
            wizard_holds_microphone: false,
            microphone_held: false,
            input_meters_watched: false,
            input_meters_asked: false,
            in_lane_depth: 0,
            mcp_internal: false,
            // The user's WirePlumber only for a run that may write the user's files, and never on
            // Windows, which has none to look for: the option shows unavailable there.
            wireplumber: if persist && cfg!(target_os = "linux") {
                wireplumber::WirePlumberHost::of_user()
            } else {
                wireplumber::WirePlumberHost::none()
            },
            cable_missing,
            read_cable_missing,
            browser: speed::BrowserLink::default(),
            governor: crate::mcp::governor::McpGovernor::default(),
            hotkeys: hotkeys::HotkeyLink::default(),
            help_tools: updates::HelpTools::default(),
            params_sent_reverb: crossfx_core::ModeReverb::Off,
            audio_mode: None,
            audio_input: None,
            apo_input_setup: false,
            apo_input_completion: false,
            no_mode_due: None,
            driver: driver::DriverSurface::default(),
            driver_setup: driver_setup::DriverTools::new(persist),
            apo_status: None,
            apo_microphone: None,
            wake_capture_task: apo::wake_capture_for(persist),
            apo_record: apo::ApoRecordInfo::default(),
            read_apo_record: apo::read_record_for(persist),
            run_apo_helper: apo::run_helper_for(persist),
            apo_helper: None,
            apo_spawn: apo::spawn_apo_helper,
            apo_run: None,
            apo_busy: false,
            apo_completion_pending: false,
            users_microphone: None,
            microphone_on_cable: false,
            microphone_run: None,
            effect_setup: effect_setup::EffectSetups::new(persist),
            apo_calls_notified: false,
            mode_record: mode_record::ModeRecordWriter::new_loaded(persist && cfg!(windows)),
        };
        // A hook an earlier CrossFX installed is this build's from now on.
        app.wireplumber.bring_up_to_date();

        // What the settings file asks of the audio thread before it does anything else. See
        // [`startup_messages`].
        for message in startup_messages(&app.settings) {
            app.send(message);
        }
        app.priority_sent =
            DeviceDirection::ALL.map(|lane| Some(device_priority(&app.settings, lane)));

        app.adopt_saved_presets();
        // Every per-application rule the store has, with the presets and levels just adopted: the
        // engine knows them before any application's stream reaches it.
        app.app_presets_changed();
        // Each enabled lane shows the device the settings file names until the first device list
        // and the engine's word arrive, rather than `Off`, which it is not.
        app.place_lane_selections();
        app.notifications_armed = true;
        // Start-up is where the stream starts from, not news: a subscriber's first line is the
        // status document, which already says all of it.
        app.start_the_stream_here();
        app
    }

    /// An app started the way [`App::new`] starts one — from `settings`, these presets and these
    /// voice presets — against `engine`, a stand-in that records what it is told. Nothing is
    /// written to the settings file, nothing reaches the desktop's notifications and no page of
    /// Windows' settings is opened; the stores write where they were pointed.
    ///
    /// The same as [`App::start_as_given_for_tests`] since 1.1.0: it used to allow 1.0's
    /// "Microphone processing" first, which no longer decides whether the microphone's lane
    /// comes up on either platform.
    #[doc(hidden)]
    #[must_use]
    pub fn start_for_tests(
        settings: Settings,
        presets: PresetStore,
        voices: InputPresetStore,
        engine: &FakeEngine,
    ) -> Self {
        Self::start_as_given_for_tests(settings, presets, voices, engine)
    }

    /// [`App::start_for_tests`] from `settings` exactly.
    #[doc(hidden)]
    #[must_use]
    pub fn start_as_given_for_tests(
        settings: Settings,
        presets: PresetStore,
        voices: InputPresetStore,
        engine: &FakeEngine,
    ) -> Self {
        let mut app = Self::start(
            settings,
            presets,
            voices,
            Some(AudioLink::Fake(engine.clone())),
            Notifier::new(true),
            false,
        );
        app.device_notices.open_no_pages();
        app
    }

    /// Bring **both** lanes up on the presets the settings file remembers for them.
    ///
    /// Both, not only the one the window was last editing: the engine runs every enabled lane,
    /// whichever the window edits, so a restart that loaded only the edit direction's preset left
    /// the speakers flat — every effect at zero — for anyone whose window was last on the
    /// microphone, and a microphone running beside them unvoiced. The lane off screen goes first,
    /// loaded exactly the way a first visit loads it, and its controls go to its slot of
    /// [`App::lane_controls`]; the edit direction is entered the same way, so each lane's controls
    /// are seeded from its own chain and nothing of one reaches the other. Called while toasts are
    /// still held back, so none of this is announced.
    fn adopt_saved_presets(&mut self) {
        // The speakers' while the microphone is hidden, whatever the file says (at Everything).
        let edit = self.settings.edit_direction();
        self.state.direction = edit.other();
        self.enter_lane_for_the_first_time(edit.other());
        self.set_edit_direction(edit);
    }

    /// The palette the views should use: the theme chosen, and from «Как в оригинальном
    /// FxSound LLC» = Interface on the original's own ([`Palette::windows`]).
    #[must_use]
    pub fn palette(&self) -> Palette {
        Palette::new(self.state.theme)
            .with_preset(self.state.theme_preset)
            .windows(
                self.windows_parity()
                    .windows_look(crossfx_core::WindowsLook::Palette),
            )
    }

    /// `true` when the audio engine is running.
    #[must_use]
    pub const fn has_audio(&self) -> bool {
        self.engine.is_some()
    }

    /// When the controller next has something to do that nothing will wake it for: the notice to
    /// take down after its four seconds, the per-device volumes to write, the store of
    /// per-application presets to write, a cold start's wait for the streams to end
    /// ([`App::hold_app_presets`]). `None` while there is nothing of the kind; the pump's
    /// keepalive covers what is left (0.4.0 design §12).
    ///
    /// A notice written straight into [`UiState::notification`] has no clock until the next poll
    /// stamps it, so it asks for that poll now.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        let notice = self
            .state
            .notification
            .as_ref()
            .map(|text| match &self.state.notice_clock {
                Some((stamped, since)) if stamped == text => {
                    *since + crossfx_ui::state::NOTICE_LIFETIME
                }
                _ => Instant::now(),
            });
        notice
            .into_iter()
            .chain(self.volume_save_due)
            .chain(self.autosave_due)
            .chain(self.app_rules_due())
            .chain(self.speed_deadline())
            .chain(self.driver_deadline())
            .chain(self.effect_notice_deadline())
            .chain(self.alert_deadline())
            .chain(self.no_mode_due)
            .chain(self.rule_deadline(Instant::now()))
            .min()
    }

    /// The channel the audio thread's notifications arrive on, for the headless pump to wait on
    /// — not to read from: [`App::poll_audio`] does that. `None` without an engine.
    #[must_use]
    pub fn audio_notifications(&self) -> Option<&crossbeam_channel::Receiver<AudioToUi>> {
        self.engine.as_ref().and_then(AudioLink::notifications)
    }

    /// Pull everything the audio thread has published. Call once per frame, before rendering.
    pub fn poll_audio(&mut self) {
        self.poll_audio_at(Instant::now());
    }

    /// [`App::poll_audio`] at `now`, which the tests choose so they can step a calibration run
    /// through its phases without waiting them out.
    pub(crate) fn poll_audio_at(&mut self, now: Instant) {
        // A notice is up for four seconds (0.4.0 design, §11). The views only draw it; this is
        // the one place that times it, engine or no engine.
        self.state.expire_notification(now);
        // The per-device volumes are written a while after they start moving, not on every step
        // of a mixer drag; the next flush of the settings takes them (see `VOLUME_SAVE_DELAY`).
        if self.volume_save_due.is_some_and(|due| due <= now) {
            self.volume_save_due = None;
            self.settings_dirty = true;
        }
        // Unsaved edits a minute old go to their autosave (see `AUTOSAVE_INTERVAL`).
        if self.autosave_due.is_some_and(|due| due <= now) {
            self.autosave_due = None;
            self.autosave_unsaved_presets();
        }
        // The applications seen playing since the store was last written, likewise a while later;
        // a write that failed, again; a cold start's wait for the streams, over.
        self.app_rules_tick(now);
        // The browser server's edges and counts, and the stream's held events.
        self.poll_browser(now);
        // R11's wait, and the driver's notices that stand or wait for the window (pb2-pb4, pb8).
        // Before the driver's notices: a standing one comes back the moment none is up.
        self.tend_help_tools(now);
        self.tend_driver_notices(now);
        self.tend_effect_notice(now);
        self.tend_alerts(now);
        // A finished elevated helper run, with or without an engine (rev 4 R4-D42).
        let ran = self.apo_busy;
        self.poll_apo_helper();
        if ran && !self.apo_busy {
            // The engine has yet to read what the run left.
            self.wait_for_the_mode_anew(now);
        }
        self.tend_no_mode(now);
        self.poll_effect_setup();
        self.poll_driver_setup(now);
        self.poll_cable_helper();

        let was_playing = self.sound_is_processed();
        let Some(engine) = self.engine.as_mut() else {
            // Nothing will ever flow: a run that was started waits out its wake-up and says so.
            self.drive_calibration(now, &Meters::default(), false);
            return;
        };

        // Each lane publishes its own meters: the picture is the edited lane's, the microphone's
        // telemetry the input lane's (see [`show_meters`]).
        let shown = engine.meters(self.state.direction);
        let microphone = engine.meters(DeviceDirection::Input);
        let played = engine.meters(DeviceDirection::Output);
        show_meters(&mut self.state, &shown, &microphone);

        // Drained first and acted on after, in arrival order, once the engine is no longer
        // borrowed: a device list and a pick call back into the whole controller.
        let messages: Vec<AudioToUi> = std::iter::from_fn(|| engine.try_recv()).collect();
        for message in messages {
            self.receive_at(message, now);
        }
        // The rule's slow glide and any automatic switch that waited for the user's hand.
        self.advance_glide(now);
        self.tend_app_rule(now);

        // Sound is playing on the shown lane only while the lane is running, as its own status
        // says. The meters come from inside the lane's process callback, so a lane whose node
        // went to sleep — its last client gone in the middle of a song — leaves its last meters
        // standing, `active` and all: the visualizer froze on its last frame and was repainted
        // thirty times a second for as long as nothing played, and the logo and the tray's icon
        // stayed lit. After the messages, so a status that says the lane started counts at once.
        if !lane_running(&self.state, self.state.direction) {
            self.state.audio_active = false;
        }
        // The tray's processing icon is the logo's and the visualizer's "sound is playing", which
        // no event names: redrawn when it starts or stops, not on every buffer.
        if self.sound_is_processed() != was_playing {
            self.tray_stale = true;
        }

        // After the lists: selecting a device calls back into the whole controller.
        if self.devices_seen && !self.pending_devices.is_empty() {
            self.apply_pending_device();
        }

        // Last, so the wizard sees the lane as this poll left it: attached, processing, listed.
        let playing = self.calibration.is_some() && self.computer_is_heard(&played, &microphone);
        self.drive_calibration(now, &microphone, playing);
        let played = self
            .engine
            .as_mut()
            .map(|engine| engine.meters(DeviceDirection::Output))
            .unwrap_or_default();
        self.drive_output_calibration(&played, now);
        self.hold_microphone_as_needed();
    }

    /// Whether sound passes through the shown lane's processing, for `--status`'s `audio` and the
    /// tray's icon: its meters say so ([`UiState::audio_active`]), with one exception. The effect
    /// on a microphone writes its meters only while the microphone's page is in sight, and it works
    /// whether or not anybody looks: without them its own word, the lane's status, is taken.
    pub(crate) fn sound_is_processed(&self) -> bool {
        use crossfx_core::apo::CaptureMetersState;
        self.state.audio_active
            || (self.state.direction == DeviceDirection::Input
                && lane_running(&self.state, DeviceDirection::Input)
                && self.apo_microphone.as_ref().is_some_and(|microphone| {
                    microphone.processing
                        && !matches!(
                            microphone.meters,
                            CaptureMetersState::Live | CaptureMetersState::Listening
                        )
                }))
    }

    /// Act on one thing the audio thread said. Crate-visible so the tests of what follows from a
    /// message — `--watch`'s events among them — can say it without an engine.
    #[allow(dead_code)] // the tests' clockless entry point
    pub(crate) fn receive(&mut self, message: AudioToUi) {
        self.receive_at(message, Instant::now());
    }

    /// [`App::receive`] at `now`: the clock the rule's waiting and glide use.
    pub(crate) fn receive_at(&mut self, message: AudioToUi, now: Instant) {
        // What the speed modes' reverb needs to know of the output lane (design §4.5).
        match &message {
            AudioToUi::Warning {
                direction: Some(DeviceDirection::Output),
                message,
            } => self.original_fxsound_heard(message),
            AudioToUi::Status {
                direction: DeviceDirection::Output,
                status,
            } if status.processing => self.output_lane_processing(),
            _ => {}
        }
        self.receive_one(message, now);
        self.refresh_speed();
        // The original FxSound's stand-aside is `audio_mode.waiting` too.
        self.note_audio_mode();
        self.note_apo();
    }

    fn receive_one(&mut self, message: AudioToUi, now: Instant) {
        match message {
            // A test sound of the calibration window that was not played: the window says why.
            AudioToUi::ProbeRefused { generation, reason } => {
                self.output_calibration_refused(generation, reason);
            }
            AudioToUi::ToneVolume(volume) => self.output_calibration_volume(&volume),
            AudioToUi::MeasureRefused { generation, reason } => {
                self.output_calibration_measure_refused(generation, reason);
            }
            AudioToUi::Measurement {
                generation,
                outcome,
            } => {
                self.output_calibration_measured(generation, outcome);
            }
            AudioToUi::CalibrationPlace(place) => self.calibration_place_heard(place),
            // In arrival order, so a device that vanished in one list and came back in the next
            // is announced afresh.
            AudioToUi::Devices(devices) => {
                // A cable installed or taken away changes the list: Settings ▸ Audio offers VB-CABLE's
                // page only while there is none.
                self.read_cables();
                for message in self.adopt_device_list(devices) {
                    self.send(message);
                }
            }
            // Each lane says how it is doing on its own, so a lane's activity is never the other
            // lane's left over: `--status`, `--watch` and the strip's Floor slot read it. A lane
            // the user has switched off is never active, whatever a status that was already on its
            // way when the lane was detached says.
            AudioToUi::Status { direction, status } => {
                let processing = status.processing && self.settings.lane_enabled(direction);
                set_lane_active(&mut self.state, direction, processing);
                // Whatever held the lane, or made it stand aside, is over (N1–N3, N8, N9).
                if status.processing {
                    self.lane_processes(direction);
                }
                self.audio_status[lane_index(direction)] = status;
                self.note_audio(direction);
                if direction == DeviceDirection::Input {
                    self.note_microphone_lane(processing);
                }
            }
            // What a lane is really attached to, and the engine's answer to whatever the lane was
            // asked to do: the request ends here, and the combo shows the attachment (see
            // [`lane_selection`]).
            // A lane with no nodes processes nothing, whatever its last status said; the status
            // that says so follows on the engine's next tick.
            //
            // A move to another device that nobody here asked for — the engine's own rules after
            // a hotplug, a device gone, a priority — brings that device's preset with it, as a
            // pick in the window does, and quietly, as the original's device-change handler does
            // (`FxController.cpp:1645-1658`, `setPreset(…, false)`). A move the window, the tray,
            // the command line or the announcement of the saved device asked for brought it
            // already, when it was asked for.
            //
            // "Another device" is one other than the device the lane's preset goes with
            // ([`App::preset_device`]), as the original moves the preset only for a device other
            // than the one it already shows: a lane attaching for the first time to its saved
            // device, or coming back after a reconnect to the one it was on, has not moved, and a
            // preset picked while it waited — `--preset` at a cold start — stays.
            AudioToUi::Attached {
                direction,
                node_name,
            } => {
                if node_name.is_none() {
                    set_lane_active(&mut self.state, direction, false);
                    self.note_audio(direction);
                }
                let slot = lane_index(direction);
                let requested = self.requested_device[slot].take();
                let (taken, refused) = if direction == DeviceDirection::Output {
                    self.answer_output_picks(node_name.as_deref())
                } else {
                    (false, None)
                };
                // A pick brought its preset when it was made, one still on its way included.
                let picked = taken
                    || (direction == DeviceDirection::Output && !self.output_picks.is_empty());
                let moved_on_its_own = node_name.is_some()
                    && node_name != self.preset_device[slot]
                    && node_name != requested
                    && !picked;
                self.attached[slot].clone_from(&node_name);
                // The answer was to an earlier pick: the combo goes on showing the last one.
                if direction == DeviceDirection::Output
                    && let Some(last) = self.output_picks.back().map(|pick| pick.picked.clone())
                {
                    self.note_request(direction, &last);
                }
                self.attachment_heard[slot] = true;
                if node_name.is_some() {
                    self.preset_device[slot].clone_from(&node_name);
                }
                self.save_the_microphone_for_a_gone_cable();
                self.show_lane_selections();
                // Only a pick made here, never the saved device announced at the start.
                if let Some(pick) = refused
                    && let Some(stays) = node_name.as_deref()
                {
                    self.output_pick_refused(pick, stays);
                } else if moved_on_its_own && let Some(node_name) = node_name {
                    self.quietly(|app| app.bring_back_device_preset(direction, &node_name));
                }
            }
            AudioToUi::Disconnected { reason } => {
                // Nothing is processed while the connection is down. Each lane's next status
                // after the reconnect says when it is again.
                for direction in DeviceDirection::ALL {
                    set_lane_active(&mut self.state, direction, false);
                    self.note_audio(direction);
                }
                // The reason is the engine's log line in English ("restart requested" for a core
                // error or a restart), so it goes to the log and the window says only what
                // happened, in the user's language — as for an `AudioToUi::Error`.
                log::info!("audio disconnected, shown to the user: {reason}");
                self.raise_notice(Words::new(|| tr("Audio disconnected")));
                // `"Output Disconnected"` (`FxController.cpp:1170`).
                self.notify(Message::output_disconnected());
            }
            // A hidden microphone has no lane to be in trouble: whatever was on its way when it
            // was hidden is logged, and no notice about its cable is shown.
            AudioToUi::Error {
                direction: Some(DeviceDirection::Input),
                message,
            } if self.microphone_hidden() => {
                log::info!("audio engine error about the hidden microphone, not shown: {message}");
            }
            AudioToUi::Error { direction, message } => {
                // An error about a lane is the engine's answer to what that lane was asked for: a
                // device it could not attach is not shown as though it had been.
                if direction == Some(DeviceDirection::Output) {
                    self.output_picks.clear();
                }
                if let Some(direction) = direction
                    && self.requested_device[lane_index(direction)]
                        .take()
                        .is_some()
                {
                    self.show_lane_selections();
                }
                // The engine's text is a log line in English; the window says it in a sentence
                // of the user's language.
                log::info!("audio engine error shown to the user: {message}");
                // The driver design's own notices, with their buttons and their persisting state:
                // exclusive use (N1–N3) and the stand-asides (N8, N9).
                if self.lane_trouble_heard(direction, &message) {
                    return;
                }
                if self.hold_no_mode(&message, now) {
                    return;
                }
                self.say_engine_error(&message);
            }
            // Something that works but that the user should know — one Bluetooth headset on both
            // lanes, which drops its music to call quality (U9). Already translated.
            AudioToUi::Warning { message, .. } => {
                // N6: the original FxSound runs; its hint and its one toast (the driver design §4.9).
                // In APO mode the engine sends notice A1 instead; it is shown as it stands and
                // never wrapped in N6's hint about the lane's virtual device.
                if speed::is_apo_original_fxsound_warning(&message) {
                    self.original_fxsound_notice_apo();
                } else if speed::is_original_fxsound_warning(&message) {
                    self.original_fxsound_notice();
                } else {
                    self.raise_notice(message);
                }
            }
            AudioToUi::EchoCancel { running, detail } => {
                self.state.echo_cancel_running = running;
                // The window says why in a few translated words; the engine's own text, a module
                // path and an OS error among them, is in its log and on the event stream.
                self.state.echo_cancel_trouble = echo_cancel_trouble(&detail);
                self.echo_cancel_detail = detail;
                if !running {
                    // What a canceller that no longer runs found is no news of the next one.
                    self.echo_cancel_stats = None;
                }
                self.note_echo_cancel();
            }
            // Kept for the status (`--status`) and the Settings pane's line: what the output
            // holds, the lane's own measure beside the canceller's estimates.
            AudioToUi::EchoCancelStats(stats) => self.echo_cancel_stats = Some(stats),
            AudioToUi::PcSoundInMic { running, detail } => {
                self.state.pc_sound_running = running;
                self.state.pc_sound_trouble = pc_sound_trouble(&detail);
                self.pc_sound_detail = detail;
                self.note_pc_sound();
            }
            AudioToUi::RememberedDefault {
                direction,
                node_name,
            } => {
                // Straight to the settings file. The audio thread's own copy dies with the
                // process, and the three ways a process dies without warning — SIGKILL, the OOM
                // killer, a power cut — are exactly the ones that leave the session default
                // naming a node that is gone.
                if self.settings.remembered_default(direction) != node_name {
                    self.settings.set_remembered_default(direction, &node_name);
                    self.settings_dirty = true;
                }
            }
            // A device the desktop picked as the system's default while the lane follows it: the
            // lane's device from now on, as a pick in CrossFX would be, so the next start begins
            // there (0.4.0 began on the device last picked in CrossFX). Nothing goes back to the
            // engine, which has moved the lane already; and with the priority list in force
            // meanwhile, a pick on its way is the list's to decide, and not kept. In APO mode the
            // list decides nothing, and a pick the engine marks so is kept with one too: but for a
            // cable, where the next start would leave the sound unheard.
            AudioToUi::DesktopPick {
                direction,
                node_name,
                in_apo_mode,
            } => {
                let cable = || {
                    let mut devices = self.state.devices.iter();
                    devices.any(|device| device.name == node_name && device.is_virtual)
                };
                if (self.settings.follow_system_default || (in_apo_mode && !cable()))
                    && self.settings.device_name(direction) != node_name
                {
                    log::info!(
                        "the desktop picked {node_name} for the {} lane, which follows the \
                         system's default device: kept for the next start",
                        direction.key()
                    );
                    self.settings.set_device_name(direction, &node_name);
                    self.settings_dirty = true;
                    if !self.settings.follow_system_default {
                        // Announced with the next device list, it would be a fresh pick to the
                        // engine, and take the lane from what the list has chosen since.
                        self.announced_device[lane_index(direction)] = Some(node_name);
                    }
                }
            }
            // The volume of CrossFX's own node while attached to one device (U10), so the next
            // pair built for that device starts where the user left it. Remembered at once, and
            // written with the next flush once `VOLUME_SAVE_DELAY` has passed: a mixer drag
            // reports every step, and one file write per step is what that must not cost.
            AudioToUi::TargetVolume(volume) => {
                // The first one for a device is what its pair started at, not a level the user
                // set: no reason to replace the one in a settings file that was held at the start.
                let remembered = if self.settings.knows_volume_of(&volume) {
                    self.settings.remember_target_volume(volume)
                } else {
                    self.settings
                        .by_itself(&Settings::config_path(), |settings| {
                            settings.remember_target_volume(volume)
                        })
                };
                if remembered {
                    self.volume_save_due
                        .get_or_insert_with(|| Instant::now() + VOLUME_SAVE_DELAY);
                }
            }
            // Every application playing or recording, in full: remembered in the store, matched
            // against the rules, and the routes that follow sent on (see [`per_app`]).
            AudioToUi::AppStreams(streams) => self.adopt_app_streams(streams),
            // Who is in force on Windows (item 3.6, design S): the rule's preset loads or the
            // user's own comes back.
            AudioToUi::AppInForce(wanted) => self.adopt_app_in_force(wanted, now),
            // The sound mode's resolution (Windows): kept for the selector, `--status` and
            // `--watch`, with the notices N7 and A9 that follow from it ([`modes`]).
            AudioToUi::AudioMode(resolution) => self.adopt_audio_mode(resolution),
            AudioToUi::AudioInput(resolution) => self.adopt_audio_input(resolution),
            AudioToUi::DefaultHandedBack {
                direction,
                released,
            } => self.default_handed_back(direction, released),
            // The APO's live status (Windows; rev 4 R4-D42): kept for `--status --json`'s
            // `heartbeat`/`fresh`, `--watch`'s `apo` event and the selector's pane.
            AudioToUi::ApoStatus(snapshot) => {
                self.apo_status = Some(snapshot);
                self.note_apo();
            }
            // The capture APO's live status (Windows; plan 3.2): kept for `--status --json`'s
            // `apo.microphone`, `--watch`, the selector, the microphone pane and the
            // `mic_apo_due` record; a cable in the effect's place wakes the removal task.
            AudioToUi::ApoMicrophone(snapshot) => {
                if self.apo_microphone != snapshot {
                    // `Off` is a lane's word to the strip: its meters come with the sound. The
                    // effect works on while nobody asks for its own, and what is not known yet
                    // is no zero.
                    self.state.capture_meters = snapshot
                        .as_ref()
                        .filter(|snapshot| snapshot.path == "apo")
                        .map_or(CaptureMetersState::Off, |snapshot| match snapshot.meters {
                            CaptureMetersState::Off => CaptureMetersState::Waiting,
                            told => told,
                        });
                    self.apo_microphone = snapshot;
                    self.clear_apo_completion_when_resolved();
                    self.refresh_microphone_cable();
                    self.note_mode_record();
                    self.note_apo();
                }
            }
            AudioToUi::CaptureApoHold { token, outcome } => {
                apo::capture_apo_hold_heard(self, token, outcome);
            }
            // A probable other processor of the FxSound device (Windows; the driver design §4.7):
            // notice N10 with its "Step aside" button, which sends `UiToAudio::StepAsideFor` and
            // keeps the name in the settings; nothing is done on the question alone.
            AudioToUi::ProbableProcessor { name, device } => {
                self.probable_processor(name, device);
            }
            AudioToUi::ProcessorGone { name } => self.processor_gone(&name),
            // The stand-aside for a program the user chose ended by itself: said in the window.
            AudioToUi::StepAsideEnded { name, device, why } => {
                self.step_aside_ended(name, device, why);
            }
            AudioToUi::BrowserAudible(audible) => self.browser_audible(audible),
            // The devices the lane's next error names (N1–N3, N9; the driver design rev 2 §4.9).
            AudioToUi::TroubleDevices {
                direction,
                device,
                given_back_to,
                program,
            } => self.trouble_devices(direction, device, given_back_to, program),
            AudioToUi::RealOutput(output) => self.real_output_heard(output),
            AudioToUi::Microphone(facts) => self.microphone_facts = facts,
            AudioToUi::InputDeviceFacts(facts) => self.input_device_facts = facts,
            AudioToUi::Levelled { label, outcome } => {
                self.levelled(label, outcome, Instant::now());
            }
            AudioToUi::DeviceEffects(effects) => self.device_effects_heard(effects, Instant::now()),
            AudioToUi::CableNames(names) => self.cable_names_heard(names),
        }
    }

    /// Hand a control-plane request to the engine, when there is one.
    fn send(&self, message: UiToAudio) {
        if let Some(engine) = &self.engine {
            engine.send(message);
        }
    }

    /// Take a device list from the engine, and say what, if anything, the engine has to be told.
    ///
    /// Every device in it joins the priority list the first time it is seen (U4,
    /// [`priority::learn`]), and the list is shown in that order — the combos, the tray and
    /// `--next-output` all read it from here. What the engine is told, in order: a ranking that
    /// changed, the saved devices ([`App::saved_devices_for_engine`]), and last a lane's move to a
    /// newcomer that *Prioritize new output devices* put at the top of its list, which the
    /// engine's own rules, run before the list got here, could not have known to make.
    ///
    /// Each lane shows what it has been asked to attach to and the engine has not answered about
    /// yet, else what the engine says it is attached to, found again in the new list (see
    /// [`lane_selection`]). A detached lane shows nothing: that is what `Off` means.
    fn adopt_device_list(&mut self, mut devices: Vec<AudioDevice>) -> Vec<UiToAudio> {
        self.devices_seen = true;
        let attached = [self.attached[0].as_deref(), self.attached[1].as_deref()];
        let learned = self
            .settings
            .by_itself(&Settings::config_path(), |settings| {
                priority::learn(settings, &devices, attached)
            });
        if learned.changed {
            self.settings_dirty = true;
        }
        priority::sort_by_rank(&mut devices, &self.settings);
        self.state.devices = devices;
        self.note_device_list();
        // Where each lane stands is settled step by step below — the list, the saved devices
        // announced, a newcomer taken — and said once, where it ends up.
        self.place_lane_selections();
        self.save_the_microphone_for_a_gone_cable();
        let mut messages = self.device_priority_messages();
        messages.extend(self.saved_devices_for_engine());
        for (direction, newcomer) in DeviceDirection::ALL.into_iter().zip(learned.promoted) {
            if let Some(newcomer) = newcomer {
                messages.extend(self.promote(direction, &newcomer));
            }
        }
        self.note_lane_devices();
        messages
    }

    /// Save the microphone the lane is on in place of a cable that is not there to pick any more,
    /// uninstalled or CrossFX's own now: versions before 1.3 let one be saved, and it named no
    /// microphone. A cable still listed is the user's to keep.
    fn save_the_microphone_for_a_gone_cable(&mut self) {
        let input = DeviceDirection::Input;
        let listed = |name: &str| {
            self.state
                .devices
                .iter()
                .find(|device| device.direction == input && device.name == name)
        };
        let Some(real) = self
            .attached(input)
            .and_then(listed)
            .filter(|device| !device.is_virtual)
            .map(|device| device.name.clone())
        else {
            return;
        };
        if !saves_a_cable(&self.settings) || listed(self.settings.device_name(input)).is_some() {
            return;
        }
        log::info!("the saved microphone was a virtual cable; saving the one in use, {real}");
        self.settings.set_device_name(input, &real);
        self.settings_dirty = true;
        // The lane is on it: nothing to announce, and no pick of the user's.
        self.announced_device[lane_index(input)] = Some(real);
    }

    /// The rankings the engine has not been given yet ([`device_priority`]), each lane's once per
    /// change — of the list, or of where a device the list does not name yet goes.
    fn device_priority_messages(&mut self) -> Vec<UiToAudio> {
        let mut messages = Vec::new();
        for direction in DeviceDirection::ALL {
            let message = device_priority(&self.settings, direction);
            let sent = &mut self.priority_sent[lane_index(direction)];
            if sent.as_ref() != Some(&message) {
                *sent = Some(message.clone());
                messages.push(message);
            }
        }
        messages
    }

    /// The priority list moved — a row up or down, one removed, the *Follow the system's default
    /// device* switch — so the lists the window and the tray show are put in its new order, and
    /// the engine is given the new ranking.
    ///
    /// A new ranking moves no lane by itself, as dragging a row of the original's list moves
    /// nothing (`FxOutputPreference.cpp:238-262`): the lane's device stays until a better-ranked
    /// one arrives or it goes.
    fn device_priority_changed(&mut self) {
        let mut devices = self.state.devices.clone();
        priority::sort_by_rank(&mut devices, &self.settings);
        if devices != self.state.devices {
            // The tray lists them in this order too, and no event names an order.
            self.state.devices = devices;
            self.tray_stale = true;
        }
        self.show_lane_selections();
        for message in self.device_priority_messages() {
            self.send(message);
        }
    }

    /// Move `lane` to `newcomer`, a device seen for the first time that *Prioritize new output
    /// devices* has just put at the top of the lane's list — the original's `updateOutputs` taking
    /// a newcomer that ranks above the current device (`FxController.cpp:1558-1584`), which ends in
    /// `setOutput` and so becomes the device the lane is saved on.
    ///
    /// Nothing for a lane that is switched off, for one already on it, or while the system's
    /// default decides, as it always does for an output that runs the APO: none of those is the
    /// list's to move. Never a virtual cable either, which
    /// [`priority::learn`] neither puts first nor names here: one just installed is no device
    /// anybody plugged in to listen to, and a cable the app picked would be the user's pick to
    /// the engine, and saved as their device. Quietly, as the engine's own moves are, and without
    /// touching the edit direction: the user plugged something in, and did not ask to look at it.
    fn promote(&mut self, lane: DeviceDirection, newcomer: &str) -> Option<UiToAudio> {
        let cable =
            self.state.devices.iter().any(|device| {
                device.direction == lane && device.name == newcomer && device.is_virtual
            });
        if !self.settings.lane_enabled(lane)
            || self.settings.follow_system_default
            || self.attached(lane) == Some(newcomer)
            || cable
            || (lane == DeviceDirection::Output && self.output_runs_the_apo())
            || (lane == DeviceDirection::Input && self.cable_missing)
        {
            return None;
        }
        self.settings.set_device_name(lane, newcomer);
        self.settings_dirty = true;
        self.announced_device[lane_index(lane)] = Some(newcomer.to_owned());
        self.note_request(lane, newcomer);
        self.place_lane_selections();
        Some(UiToAudio::SelectDevice {
            node_name: newcomer.to_owned(),
            direction: lane,
        })
    }

    /// Point each lane's combo at the device it is on (see [`lane_selection`]), and tell the
    /// stream.
    fn show_lane_selections(&mut self) {
        self.place_lane_selections();
        self.note_lane_devices();
    }

    /// [`App::show_lane_selections`] without telling the stream yet, for a path that settles the
    /// lanes in several steps and says where they end up once.
    fn place_lane_selections(&mut self) {
        for direction in DeviceDirection::ALL {
            let selection = lane_selection(
                &self.settings,
                &self.state.devices,
                direction,
                self.attached[lane_index(direction)].as_deref(),
                self.requested_device[lane_index(direction)].as_deref(),
            );
            // Without a cable no microphone can be on, unless the capture APO path in APO mode
            // processes it: then the list says Off only outside APO mode, and the saved choice
            // is left for when there is a cable.
            let off = direction == DeviceDirection::Input
                && self.cable_missing
                && !self.capture_microphone_pickable();
            let selection = selection.filter(|_| !off);
            self.state.set_selection(direction, selection);
            let unlisted = (selection.is_none() && !off)
                .then(|| self.unlisted_device(direction))
                .flatten();
            self.state.set_unlisted(direction, unlisted);
        }
    }

    /// Say the engine's error `message` in the window: what is missing, and the way to it.
    pub(super) fn say_engine_error(&mut self, message: &str) {
        // No mode at all where the FxSound driver CrossFX's setup installs can be offered:
        // notice E3's driver variant, with CrossFX's releases (the selector design §7.9).
        if let Some(link) = self.e3_driver_link(message) {
            let text = Words::new(|| tr(E3_DRIVER));
            self.alert(&text, alerts::Cause::NoMode);
            self.raise_notice(text);
            self.state.notice_link = Some(link);
            return;
        }
        // Looked at now, not at start: the user may have installed a cable since.
        let needs_cable = needs_a_virtual_cable(message);
        if needs_cable {
            self.read_cables();
        }
        let no_input = crossfx_audio::AudioError::NoVirtualInputDevice.to_string();
        let supported = self.capture_apo_supported();
        let text = if self.cable_missing && message == no_input {
            Words::new(move || {
                crossfx_ui::dialogs::settings::microphone_needs_cable_notice(supported)
            })
        } else {
            let message = message.to_owned();
            Words::new(move || engine_error_notice(&message))
        };
        if message == crossfx_audio::AudioError::NoVirtualDevice.to_string() {
            self.alert(&text, alerts::Cause::NoMode);
        } else if message == no_input {
            self.alert(&text, alerts::Cause::NoMicrophoneCable);
        }
        self.raise_notice(text);
        // Nothing to work through, and no cable to stand on: the notice links to VB-CABLE's
        // page when the capture APO wording wasn't used; otherwise it opens the Audio
        // input tab where both paths are chosen (1.2.1).
        if needs_cable && self.cable_missing {
            self.state.notice_link = Some(if supported {
                NoticeLink::AudioInput
            } else {
                NoticeLink::VbCable
            });
        }
    }

    /// Look whether a virtual cable is installed, for what depends on it: the microphones are greyed
    /// while none is ([`UiState::microphone_needs_cable`]).
    fn read_cables(&mut self) {
        let missing = (self.read_cable_missing)();
        if missing == self.cable_missing {
            return;
        }
        self.cable_missing = missing;
        self.state.microphone_needs_cable = missing && !self.capture_microphone_pickable();
        self.tray_stale = true;
        self.show_lane_selections();
        if !missing {
            for supported in [false, true] {
                self.take_down_the_notice(&Words::new(move || {
                    crossfx_ui::dialogs::settings::microphone_needs_cable_notice(supported)
                }));
            }
        }
    }

    /// Refresh the no-cable flag and the lane selections after the sound mode or cable state
    /// changed: APO mode with the capture APO lets the microphone be picked without a cable.
    pub(super) fn refresh_microphone_cable(&mut self) {
        self.mark_microphones();
        self.state.microphone_could_use_apo = self.capture_apo_supported();
        let needs = self.cable_missing && !self.capture_microphone_pickable();
        if self.state.microphone_needs_cable != needs {
            self.state.microphone_needs_cable = needs;
            self.tray_stale = true;
            self.show_lane_selections();
        }
    }

    /// Whether no microphone can be picked for want of a virtual cable, looked at now: one may have
    /// been installed a moment ago.
    pub fn microphone_needs_cable_now(&mut self) -> bool {
        self.read_cables();
        self.cable_missing
    }

    /// Say why no microphone can be picked, with the way to a cable: where the capture APO is
    /// supported the notice prefers the Audio input tab (both paths are chosen there), otherwise
    /// it links to VB-CABLE's page.
    fn say_microphone_needs_cable(&mut self) {
        let supported = self.capture_apo_supported();
        self.raise_notice(Words::new(move || {
            crossfx_ui::dialogs::settings::microphone_needs_cable_notice(supported)
        }));
        self.state.notice_link = Some(if supported {
            NoticeLink::AudioInput
        } else {
            NoticeLink::VbCable
        });
        self.keep_the_notice_longer();
    }

    /// The tray's "Get VB-CABLE…". Whether the page was opened.
    pub fn open_vb_cable_page(&mut self) -> bool {
        self.open_link(VB_CABLE_PAGE)
    }

    /// The name to show for `direction`'s lane when it is on and the list does not carry its
    /// device: the device it is attached to, or else the one it was asked for, or else — until
    /// the engine has said anything about the lane — the one the settings file names. `None` for
    /// a lane that is off, and for one the engine has said is attached to nothing: that is `Off`.
    ///
    /// Without it an enabled lane whose device is missing from the list for a moment — a
    /// Bluetooth headset between its two profiles, which the engine rides out on the same
    /// device, or the moments before the first list — would look exactly like a lane the user
    /// switched off, in the combo, the tray and the readout strip alike.
    fn unlisted_device(&self, direction: DeviceDirection) -> Option<String> {
        if !self.settings.lane_enabled(direction) {
            return None;
        }
        let slot = lane_index(direction);
        let saved = self.settings.device_name(direction);
        let node = self.attached[slot]
            .as_deref()
            .or(self.requested_device[slot].as_deref())
            .or_else(|| (!self.attachment_heard[slot] && !saved.is_empty()).then_some(saved))?;
        // The name the priority list learnt when the device was last listed.
        Some(
            self.settings
                .device_configs
                .iter()
                .find(|config| config.direction == direction && config.device_id == node)
                .map_or_else(|| node.to_owned(), |config| config.device_name.clone()),
        )
    }

    /// Record that `lane` has been asked to attach to `node_name`, so its combo can show the
    /// request until the engine answers. Asking for what the lane is already attached to needs no
    /// answer, and the engine sends none.
    fn note_request(&mut self, lane: DeviceDirection, node_name: &str) {
        let slot = lane_index(lane);
        self.requested_device[slot] =
            (self.attached[slot].as_deref() != Some(node_name)).then(|| node_name.to_owned());
    }

    /// The engine starts with the output lane enabled and attached by the device rules alone, and
    /// the input lane detached; each enabled lane's saved choice reaches it from here, the first
    /// time that device is listed (see [`saved_device_to_announce`]). Outputs first.
    ///
    /// Never the edit direction: that says which chain the window shows, and looking at the other
    /// lane's list must not change what the engine runs (0.4.0 design, §1.1) — least of all
    /// attach a lane the user switched off.
    ///
    /// Each announcement is also a request the lane's combo shows until the engine answers it, so
    /// a microphone brought back at start-up reads as that microphone rather than `Off` for the
    /// moment before its lane is attached.
    fn saved_devices_for_engine(&mut self) -> Vec<UiToAudio> {
        let messages: Vec<UiToAudio> = DeviceDirection::ALL
            .into_iter()
            .filter_map(|direction| {
                saved_device_to_announce(
                    &self.settings,
                    &self.state.devices,
                    direction,
                    self.attached[lane_index(direction)].is_some(),
                    &mut self.announced_device[lane_index(direction)],
                )
            })
            .collect();
        let mut requested = false;
        for message in &messages {
            if let UiToAudio::SelectDevice {
                node_name,
                direction,
            } = message
            {
                self.note_request(*direction, node_name);
                requested = true;
            }
        }
        if requested {
            self.place_lane_selections();
        }
        // The saved device comes back with the preset it remembers, as a device the engine moves
        // to does (see `AudioToUi::Attached`), when the lane really was on another device: the
        // headphones' own preset when they are plugged back in, or when the engine's rules
        // attached the lane to the speakers before the list came. A lane still on, or still
        // waiting for, the device its preset goes with ([`App::preset_device`]) keeps its preset:
        // at an ordinary start that is the saved one, or whatever was picked before the list came
        // — `--preset` at a cold start among them — which the saved device must not overwrite.
        for message in &messages {
            if let UiToAudio::SelectDevice {
                node_name,
                direction,
            } = message
                && self.preset_device[lane_index(*direction)]
                    .as_ref()
                    .is_some_and(|was| was != node_name)
            {
                self.quietly(|app| app.bring_back_device_preset(*direction, node_name));
                // The lane's preset is this device's from now on: should the engine leave the lane
                // where it was (APO mode, a device without the effect), its answer brings back the
                // preset of the device that plays.
                self.preset_device[lane_index(*direction)] = Some(node_name.clone());
            }
        }
        messages
    }

    /// Do `act` with the desktop notifications held back: for a preset the controller moves on
    /// the engine's word rather than the user's, which the original moves with
    /// `setPreset(…, false)` (`FxController.cpp:1645-1658`).
    fn quietly(&mut self, act: impl FnOnce(&mut Self)) {
        let armed = std::mem::replace(&mut self.notifications_armed, false);
        act(self);
        self.notifications_armed = armed;
    }

    /// Act on everything the views reported this frame.
    pub fn handle(&mut self, actions: &[UiAction]) {
        for action in actions {
            self.handle_one(action.clone());
            self.note_user_action_ceilings(action);
        }
        // The view, the lane the window edits, the power and the microphone's lane all decide
        // whether the microphone meters are in sight.
        self.hold_microphone_as_needed();
        self.save_settings_if_dirty();
    }

    /// A non-assistant action that changed — or deliberately re-chose — governed output values
    /// makes what is there now the user's ceiling, even if the value stayed numerically the same.
    /// Assistant edits carry `mcp_internal` and never move a ceiling.
    fn note_user_action_ceilings(&mut self, action: &UiAction) {
        use crate::mcp::governor::Param;
        if self.mcp_internal {
            return;
        }
        match action {
            UiAction::SelectPreset(_)
            | UiAction::UndoPresetChanges
            | UiAction::RestoreDefaults
            | UiAction::DeletePreset
                if self.state.direction == DeviceDirection::Output =>
            {
                self.note_user_ceilings_all();
            }
            UiAction::DetachOutput => self.note_user_ceilings_all(),
            UiAction::SetMasterGain(_) if self.state.direction == DeviceDirection::Output => {
                self.note_user_ceilings_params(&[Param::Master]);
            }
            UiAction::SetEffect(effect, _) => {
                let param = match effect {
                    Effect::Bass => Param::Bass,
                    Effect::Fidelity => Param::Effect(0),
                    Effect::Ambience => Param::Effect(1),
                    Effect::Surround => Param::Effect(2),
                    Effect::DynamicBoost => Param::Effect(3),
                };
                self.note_user_ceilings_params(&[param]);
            }
            UiAction::SetBandGain(band, _) if self.state.direction == DeviceDirection::Output => {
                self.note_user_ceilings_params(&[Param::Eq(*band)]);
            }
            UiAction::SetBandCount(_) if self.state.direction == DeviceDirection::Output => {
                self.note_user_ceilings_bands();
            }
            _ => {}
        }
    }

    /// Write the settings file if anything in it changed — once per batch of actions rather than
    /// once per action.
    fn save_settings_if_dirty(&mut self) {
        if self.settings_dirty {
            // The saved choice is mirrored in the paper record at every settings save.
            self.note_mode_record();
            #[cfg(test)]
            if let Some(path) = self.settings_file.clone() {
                if let Err(err) = self.settings.save_to(&path) {
                    self.save_failed(&path, &err);
                }
                self.settings_dirty = false;
                return;
            }
            if self.persist
                && let Err(err) = self.settings.save()
            {
                log::warn!("could not save settings: {err}");
                self.save_failed(&Settings::config_path(), &err);
            }
            self.settings_dirty = false;
        }
    }

    fn handle_one(&mut self, action: UiAction) {
        match action {
            UiAction::TogglePower => {
                // The window ends a solo when the power goes off; this ends it for a switch the
                // window never saw, from the tray or the command line.
                self.drop_solo();
                self.state.power = !self.state.power;
                self.settings.power = self.state.power;
                if !self.state.power {
                    // What held a lane is no longer what stops it (pb7).
                    self.driver_power_off();
                }
                self.settings_dirty = true;
                self.note_power();
                if !self.state.power {
                    // Power off: the override ends and the user's own preset is back in the window
                    // at once ([] goes to the engine below; design S §5).
                    self.end_rule_on_power_off(Instant::now());
                }
                self.sync_params_from_state();
                // Off hands the session defaults back to the real devices, so the system's sound
                // no longer passes through CrossFX at all; on takes them again (U12, the original's
                // `powerOn` → `restoreDefaultPlaybackDevice`, `FxController.cpp:1727-1748`). The
                // combos follow: while off they show the system's default device.
                for message in default_claims(self.state.power) {
                    self.send(message);
                }
                self.show_lane_selections();
                // Coming back from a bypass the engine starts the effects and the equalizer from
                // rest on its own (`Chain::set_power`, `Engine::apply`), but resumes the leveller,
                // as the original does. The reset clears that too, and the power button is the one
                // recovery a user with broken-sounding audio will reach for first, so it has to be
                // the one that clears every history. Both the tray and `--power` route here.
                // Power is one switch over both chains, so both lanes are reset.
                if self.state.power
                    && let Some(engine) = &self.engine
                {
                    for direction in DeviceDirection::ALL {
                        engine.send_event(direction, DspEvent::ResetFilterState);
                    }
                }
            }
            UiAction::ToggleView => {
                // Lite has no equalizer to let go of a soloed band on.
                self.end_solo();
                self.state.view = match self.state.view {
                    ViewMode::Pro => ViewMode::Lite,
                    ViewMode::Lite => ViewMode::Pro,
                };
                self.settings.view = self.state.view;
                self.settings_dirty = true;
            }
            UiAction::ToggleTheme => {
                self.state.theme = match self.state.theme {
                    ThemeMode::Dark => ThemeMode::Light,
                    ThemeMode::Light => ThemeMode::Dark,
                };
                self.settings.theme_mode = self.state.theme;
                self.settings_dirty = true;
                // The artwork differs per theme, so the old textures will never be used again.
                self.assets.clear();
                // The tray's Theme items tick the one in force.
                self.tray_stale = true;
            }

            UiAction::SelectPreset(index) => self.pick_preset(index),
            UiAction::SavePreset => self.save_preset(None),
            UiAction::SavePresetAs(name) => self.save_preset(Some(name)),
            UiAction::UndoPresetChanges => self.undo_preset_changes(),
            UiAction::UndoPresetChangesFor { direction, name } => {
                self.undo_preset_changes_opened_for(direction, &name);
            }
            UiAction::DeletePreset => self.delete_preset(),

            UiAction::SelectDevice(index) => {
                // The tray and the command line name a device, not a lane: the device's own
                // direction says which lane it is for.
                if let Some(direction) = self.state.devices.get(index).map(|d| d.direction) {
                    self.select_device(index, direction);
                }
            }
            UiAction::SelectOutput(index) => self.select_device(index, DeviceDirection::Output),
            UiAction::SelectInput(index) => self.select_device(index, DeviceDirection::Input),
            UiAction::DetachOutput => self.detach_lane(DeviceDirection::Output),
            // A hidden microphone keeps the lane's key as it is, for when it is shown again.
            UiAction::DetachInput => {
                if !self.microphone_hidden() {
                    self.detach_lane(DeviceDirection::Input);
                }
            }
            UiAction::SetEditDirection(direction) => {
                self.set_edit_direction(direction);
            }
            UiAction::DismissNotice => self.dismiss_notice(),
            UiAction::HoldNotice => self.state.hold_notification(Instant::now()),
            // The driver's notices act rather than open a page (the driver design §4.6, §4.7).
            UiAction::OpenNoticeLink(NoticeLink::TryAgain) => self.try_the_device_again(),
            UiAction::OpenNoticeLink(NoticeLink::StepAside(name)) => {
                self.step_aside_for_the_processor(name);
            }
            UiAction::OpenNoticeLink(NoticeLink::ProcessAgain) => self.process_in_crossfx_again(),
            UiAction::OpenNoticeLink(NoticeLink::NewRelease) => self.open_new_release(),
            UiAction::OpenNoticeLink(NoticeLink::Level(device)) => self.level_output(device),
            UiAction::OpenNoticeLink(NoticeLink::LeaveQuiet(device)) => self.leave_quiet(device),
            UiAction::OpenNoticeLink(
                NoticeLink::WindowsSettings(device) | NoticeLink::LevelByHand(device),
            ) => {
                self.open_windows_settings(&device, DeviceDirection::Output);
            }
            // The window opens the dialog.
            UiAction::OpenNoticeLink(NoticeLink::DeviceEffects | NoticeLink::CableNames) => {
                self.state.dismiss_notification();
            }
            // The window opens Settings > Experimental > Audio input.
            UiAction::OpenNoticeLink(NoticeLink::AudioInput) => {
                self.state.dismiss_notification();
            }
            // The offer's (and N4/E3's) button installs the driver straight away: the UAC prompt
            // is the answer it asks for. The Settings button asks its confirmation first.
            UiAction::OpenNoticeLink(NoticeLink::InstallDriver) => {
                self.note_driver_offer_clicked();
                self.start_driver_install();
            }
            UiAction::OpenNoticeLink(link) => match link.url() {
                Some(url) => {
                    self.open_link(url);
                }
                // The browser script's page is CrossFX's own, made for this click (design §5.2).
                None => {
                    self.install_browser_script_or_say();
                }
            },

            // The speed modes (item 3.10, design §5.2): the selector, the menus, the trays and
            // Settings ▸ Browser.
            UiAction::SetSpeedMode(mode) => {
                if let Err(err) = self.set_speed_mode_from_the_window(mode) {
                    log::info!("speed mode {mode} not chosen: {err}");
                }
            }
            UiAction::SetSpeedRate(mode, rate) => self.set_speed_rate(mode, rate),
            UiAction::SetReverbStrength(percent) => self.set_reverb_strength(percent),
            UiAction::SetReverbAlgorithm(algorithm) => {
                self.set_reverb_config(crossfx_core::ReverbConfig::for_algorithm(algorithm));
            }
            UiAction::SetSpeedRemember(on) => self.set_speed_mode_remember(on),
            UiAction::SetSpeedModesShown(shown) => self.set_speed_modes_off(!shown),

            // The five effects, the balance and the volume leveller are the music chain's alone,
            // so they go to the speakers whichever lane the window shows: a command line or a
            // D-Bus call made while the microphone is edited sets what the speakers run, marks
            // the music preset, and leaves the voice preset alone (see `set_music_control`).
            UiAction::SetEffect(effect, value) => self.set_music_control(|app| {
                app.state.effects[effect as usize] = value.clamp(0.0, scale::SLIDER_MAX);
                app.mark_preset_modified();
            }),
            UiAction::SetBandGain(band, gain_db) => {
                if let Some(slot) = self.state.eq_bands.get_mut(band) {
                    slot.boost_db =
                        gain_db.clamp(crossfx_core::eq::MIN_GAIN_DB, crossfx_core::eq::MAX_GAIN_DB);
                    self.mark_preset_modified();
                    self.sync_params_from_state();
                }
            }
            UiAction::SetBandFrequency(band, hz) => {
                if let Some(slot) = self.state.eq_bands.get_mut(band) {
                    slot.center_hz = hz;
                    self.mark_preset_modified();
                    self.sync_params_from_state();
                }
            }
            UiAction::SoloBand(solo) => self.set_solo(solo),
            UiAction::SetEqEnabled(on) => {
                self.state.eq_on = on;
                self.mark_preset_modified();
                self.sync_params_from_state();
            }
            UiAction::SetBandCount(count) => {
                self.set_band_count(count);
            }
            UiAction::SetFilterQ(q) => {
                self.state.filter_q = q.clamp(1.0, 3.0);
                match self.state.direction {
                    // On the speakers the width is a setting over every `.fac`, as the original's.
                    DeviceDirection::Output => {
                        self.settings.filter_q = self.state.filter_q;
                        self.settings_dirty = true;
                    }
                    // On a voice it is the preset's own equalizer width, which a save writes into
                    // the preset's `[eq]`: an edit to the preset, as the makeup gain is. Written
                    // into the settings it would hand the speakers a voice's number.
                    DeviceDirection::Input => self.mark_preset_modified(),
                }
                self.sync_params_from_state();
            }
            UiAction::RestoreDefaults => self.restore_defaults(),

            UiAction::SetMasterGain(db) => {
                self.state.master_gain_db = db.clamp(-20.0, 20.0);
                match self.state.direction {
                    // The speakers' master gain is a setting over every `.fac`, as the original's.
                    DeviceDirection::Output => {
                        self.settings.master_gain = self.state.master_gain_db;
                        self.settings_dirty = true;
                    }
                    // On a voice it is the preset's own makeup, which a save writes into the
                    // preset: moving it is an edit to the preset like an equalizer move.
                    DeviceDirection::Input => self.mark_preset_modified(),
                }
                self.sync_params_from_state();
            }
            UiAction::SetBalance(db) => self.set_music_control(|app| {
                app.state.balance_db = db.clamp(-20.0, 20.0);
                app.settings.balance = app.state.balance_db;
                app.settings_dirty = true;
            }),
            UiAction::SetVolumeLeveling(amount) => self.set_music_control(|app| {
                app.state.volume_leveling = amount.clamp(0.0, 4.0);
                app.settings.volume_leveling = app.state.volume_leveling;
                app.settings_dirty = true;
            }),

            // These are window-level concerns the shell deals with; the controller only records
            // them so a headless test can assert they were emitted.
            UiAction::OpenSettings
            | UiAction::OpenMenu
            | UiAction::Minimise
            | UiAction::Close
            | UiAction::DragWindow => {}
        }
    }

    /// Step to the next or previous preset, which is what the compositor keybinds do.
    pub fn cycle_preset(&mut self, forward: bool) {
        let next = if forward {
            self.state.next_preset()
        } else {
            self.state.previous_preset()
        };
        if let Some(index) = next {
            self.pick_preset(index);
        }
    }

    /// A preset the user picked — in the window's list, the tray, `--preset`, D-Bus `Select` or
    /// a step with `--next-preset` — as opposed to one the controller loads for its own reasons.
    ///
    /// Picking the preset that is already selected changes nothing, as the original's combo box,
    /// which fires nothing for the item already picked. It used to load the preset again from
    /// its store (0.4.0 review FA): the stash that keeps unsaved edits runs only when the name
    /// changes, so every edit since the last stash was dropped without a word, and with no
    /// autosave yet the `*` went with them. What a pick means besides the load still holds: the
    /// device playing now remembers the preset, and a device still waiting for the list keeps it.
    fn pick_preset(&mut self, index: usize) {
        if self.apps.glide.is_some() {
            self.finish_glide();
        }
        let Some(name) = self
            .state
            .presets
            .get(index)
            .map(|entry| entry.name.clone())
        else {
            return;
        };
        // On Windows a rule in force owns the output lane: a hand pick plays as an override
        // until the application gives way, and records nothing; picking the rule's own preset
        // ends the override (item 3.6, design S §4).
        if self.state.direction == DeviceDirection::Output && self.apps.rule_in_force.is_some() {
            let rule_name = self.app_rule_preset().map(str::to_owned);
            let same_heard = self
                .state
                .preset()
                .is_some_and(|preset| preset.name == name);
            if Some(name.as_str()) == rule_name.as_deref() {
                if same_heard {
                    self.clear_rule_failures();
                    if self.apps.rule_override.is_some() {
                        self.apps.rule_override = None;
                        self.refresh_rule_ui();
                    }
                } else {
                    match self.load_preset(index) {
                        Ok(_) => {
                            self.clear_rule_failures();
                            self.apps.rule_override = None;
                            self.notify(Message::preset_selected(&name));
                            self.refresh_rule_ui();
                            self.note_presets();
                        }
                        Err(per_app::PresetLoadError::SaveFailed(preset)) => {
                            self.raise_notice(tr_args("Could not save %s", &[preset.as_str()]));
                        }
                        Err(per_app::PresetLoadError::Load(name, err)) => {
                            log::warn!("could not load preset {name}: {err}");
                            self.raise_notice(tr_args("Could not load %s", &[name.as_str()]));
                        }
                    }
                }
            } else if self.apps.rule_override.as_deref() == Some(name.as_str()) && same_heard {
                // Already playing this hand pick.
            } else {
                match self.load_preset(index) {
                    Ok(_) => {
                        self.clear_rule_failures();
                        self.apps.rule_override = Some(name.clone());
                        self.notify(Message::preset_selected(&name));
                        self.refresh_rule_ui();
                        if let Some(notice) = self.rule_override_notice() {
                            self.raise_notice(notice);
                        }
                        self.note_presets();
                    }
                    Err(per_app::PresetLoadError::SaveFailed(preset)) => {
                        self.raise_notice(tr_args("Could not save %s", &[preset.as_str()]));
                    }
                    Err(per_app::PresetLoadError::Load(name, err)) => {
                        log::warn!("could not load preset {name}: {err}");
                        self.raise_notice(tr_args("Could not load %s", &[name.as_str()]));
                    }
                }
            }
            self.hold_picked_preset();
            return;
        }
        if self.state.selected_preset == Some(index) {
            if let Some(name) = self.state.preset().map(|p| p.name.clone()) {
                self.remember_preset_for_selected_device(&name);
            }
        } else {
            self.select_preset(index);
        }
        self.hold_picked_preset();
    }

    /// Rebuild the list the picker shows, from the edit direction's store.
    ///
    /// The two sets are never merged. A music preset on a microphone is wrong by construction, and
    /// a list mixing both would make picking the wrong one a normal thing to do. Both lists come
    /// from a store the same way, so a voice preset is factory or the user's, and carries the
    /// unsaved-changes marker of an autosave, exactly as a `.fac` does.
    fn refresh_preset_list(&mut self) {
        self.state.presets = self
            .store(self.state.direction)
            .entries()
            .iter()
            .map(|entry| PresetEntry {
                name: entry.name.clone(),
                factory: entry.source == crossfx_preset::PresetSource::Factory,
                modified: entry.modified,
            })
            .collect();
        // The tray lists them. A list that grew under the same selection — an import — is not
        // an event, and the selection is noted by whoever moves it.
        self.tray_stale = true;
    }

    /// `lane`'s preset store: the `.fac` set for the speakers, the voice set for the microphone.
    fn store(&self, lane: DeviceDirection) -> &dyn LaneStore {
        match lane {
            DeviceDirection::Output => &self.presets,
            DeviceDirection::Input => &self.voice_presets,
        }
    }

    fn store_mut(&mut self, lane: DeviceDirection) -> &mut dyn LaneStore {
        match lane {
            DeviceDirection::Output => &mut self.presets,
            DeviceDirection::Input => &mut self.voice_presets,
        }
    }

    /// Put a voice preset's settings into the interface and publish them.
    ///
    /// The four stage switches live in [`UiState`] rather than in the mapping precisely so that
    /// this can move them: without it a preset's gate is a number nothing reads.
    ///
    /// Read through [`voice_params`], which moves a twenty-band curve off the original's ladder
    /// (0.4.0 audit R4).
    fn apply_input_preset(&mut self, preset: &InputPreset) {
        let params = voice_params(preset);
        let (centres, boosts) = params.bands();
        self.state.eq_on = params.eq_on;
        self.state.eq_bands = bands_of(centres, boosts);
        self.new_curve_in_the_window();
        self.state.filter_q = params.filter_q;
        self.state.master_gain_db = params.makeup_db;
        self.state.denoise_on = params.rnnoise;
        self.state.gate_on = params.gate_on;
        self.state.compressor_on = params.compressor_on;
        self.state.deesser_on = params.deesser_on;

        // The stages the interface has no control for come straight from the preset, which is the
        // whole reason the voice set is navigated by preset rather than by knobs.
        self.input_voicing = PresetVoicing::of(&params);
        self.input_params = params;
        self.sync_params_from_state();

        // The chain goes with the settings, and separately from them: it is the one thing in a
        // voice preset the snapshot cannot carry (see `input_chain`). Sent even when the name has
        // not changed — the audio thread treats a repeat as a no-op, and the alternative is a
        // second copy of its knowledge here that could drift from it.
        self.input_chain.clone_from(&preset.chain);
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::SetInputChain(preset.chain.clone()));
        }
    }

    /// Select the edit direction's preset `index`: load it from that lane's store — its autosave
    /// when it has unsaved edits — and put it in the window and the lane's snapshot.
    ///
    /// The same steps on both lanes, as the original's `setPreset` (`FxController.cpp:1048-1104`):
    /// switching away from unsaved edits stashes them first, so nothing the user did is silently
    /// lost; and the device in use remembers the preset.
    ///
    /// The lane's filter history is cleared only when the preset brings another band count, since
    /// a new band layout makes the old one meaningless. Otherwise the engine glides from the old
    /// preset to the new one over 20 ms — the curves crossfading, the effects fading, the gains
    /// gliding (audit report #11) — where clearing it on every pick switched in one step, and
    /// dropped Dynamic Boost's reading of the programme so a full boost played for a second and a
    /// half after each change. The music lane fits every preset onto the user's band count, so
    /// there it is a voice preset of another ladder that clears it.
    fn select_preset(&mut self, index: usize) -> bool {
        let Some(name) = self
            .state
            .presets
            .get(index)
            .map(|entry| entry.name.clone())
        else {
            return false;
        };
        if self.apps.glide.is_some() {
            self.finish_glide();
        }
        let lane = self.state.direction;
        let loaded = match self.load_preset_at(index, true) {
            Ok(_) => {
                self.clear_rule_failures();
                // `"Preset: "` + name on every change (`FxController.cpp:1101`).
                self.notify(Message::preset_selected(&name));
                self.adopt_preset(lane, &name);
                true
            }
            Err(per_app::PresetLoadError::SaveFailed(preset)) => {
                self.raise_notice(tr_args("Could not save %s", &[preset.as_str()]));
                false
            }
            Err(per_app::PresetLoadError::Load(name, err)) => {
                log::warn!("could not load preset {name}: {err}");
                self.raise_notice(tr_args("Could not load %s", &[name.as_str()]));
                false
            }
        };
        self.note_presets();
        loaded
    }

    /// Load the edit direction's preset `index` from its store and record it as the user's own:
    /// what every hand pick, a device's remembered preset and the start-up do (item 3.6, design
    /// S §4; the core uses [`App::load_preset_at`] alone and adopts only where the table says so).
    fn adopt_preset(&mut self, lane: DeviceDirection, name: &str) {
        // A rule never changes the user's own preset: only named user actions adopt, and for the
        // output lane not while a rule is in force.
        if lane == DeviceDirection::Output && self.apps.rule_in_force.is_some() {
            return;
        }
        if self.state.direction == lane {
            self.remember_preset_for_selected_device(name);
        }
        // Recorded against the lane rather than through the edit direction: start-up loads the
        // lane off screen through here too, and the two are the same by now.
        self.settings.set_preset_for_direction(lane, name);
        self.settings_dirty = true;
    }

    /// Load the edit direction's preset `index` from its store — its autosave when it has
    /// unsaved edits — and put it in the window and the lane's snapshot, recording nothing.
    ///
    /// Switching away from unsaved edits stashes them first, so nothing the user did is silently
    /// lost; a stash that cannot be written refuses the switch with [`PresetLoadError::SaveFailed`].
    /// The lane's filter history is cleared only when the preset brings another band count. With
    /// `publish` false the snapshot is rebuilt but not sent (the rule's 1 s glide builds its target
    /// this way and sends the steps itself).
    fn load_preset_at(
        &mut self,
        index: usize,
        publish: bool,
    ) -> Result<bool, per_app::PresetLoadError> {
        let Some(name) = self
            .state
            .presets
            .get(index)
            .map(|entry| entry.name.clone())
        else {
            return Err(per_app::PresetLoadError::Load(
                String::new(),
                "no preset selected".to_owned(),
            ));
        };
        // Edits whose stash cannot be written would exist nowhere once the new preset loads, while
        // the list kept the `*` that promises them: the switch is refused, and the edits stay on
        // screen for the user to save under another name or to drop with Undo.
        if let Some(current) = self.state.preset()
            && current.modified
            && current.name != name
            && let Some(preset) = self.current_preset_snapshot()
            && !self.autosave_lane_preset(&preset)
        {
            return Err(per_app::PresetLoadError::SaveFailed(
                preset.name().to_owned(),
            ));
        }
        // A solo was walking the old curve's bands; the new curve plays as it is.
        let solo_dropped = self.drop_solo_on(self.state.direction);
        let lane = self.state.direction;
        let bands_before = self.state.eq_bands.len();
        let loaded = match lane {
            DeviceDirection::Output => match self.presets.load(&name) {
                Ok((preset, from_autosave)) => {
                    if publish {
                        self.apply_preset(&preset);
                    } else {
                        self.apply_preset_controls(&preset);
                    }
                    self.loaded_preset = Some(preset);
                    Ok(from_autosave)
                }
                Err(err) => Err(err.to_string()),
            },
            DeviceDirection::Input => match self.voice_presets.load(&name) {
                Ok((preset, from_autosave)) => {
                    self.apply_input_preset(&preset);
                    self.loaded_voice = Some(preset);
                    Ok(from_autosave)
                }
                Err(err) => Err(err.to_string()),
            },
        };
        match loaded {
            Ok(from_autosave) => {
                self.state.selected_preset = Some(index);
                if let Some(entry) = self.state.presets.get_mut(index) {
                    entry.modified = from_autosave;
                }
                if publish
                    && self.state.eq_bands.len() != bands_before
                    && let Some(engine) = &self.engine
                {
                    engine.send_event(lane, DspEvent::ResetFilterState);
                }
                if lane == DeviceDirection::Output {
                    self.note_user_ceilings_all();
                }
                self.note_presets();
                Ok(from_autosave)
            }
            Err(err) => {
                // The curve stays as it was, but the solo that was laid over it is over, and the
                // engine still plays it: nothing else publishes on this path.
                if solo_dropped && publish {
                    self.sync_params_from_state();
                }
                Err(per_app::PresetLoadError::Load(name, err))
            }
        }
    }

    /// [`App::load_preset_at`], publishing the lane's snapshot at once.
    fn load_preset(&mut self, index: usize) -> Result<bool, per_app::PresetLoadError> {
        self.load_preset_at(index, true)
    }

    /// Record `preset` against whatever is playing, so plugging the headphones back in brings this
    /// preset with them. `DeviceConfig` and its two accessors were written and tested for exactly
    /// this and then never called by anything.
    fn remember_preset_for_selected_device(&mut self, preset: &str) {
        if let Some((node, description, form_factor, direction)) =
            self.state.selected_device().and_then(|at| {
                self.state.devices.get(at).map(|d| {
                    (
                        d.name.clone(),
                        d.description.clone(),
                        d.form_factor.clone(),
                        d.direction,
                    )
                })
            })
        {
            self.settings.remember_device_preset(
                &node,
                &description,
                preset,
                &form_factor,
                direction,
            );
            self.settings_dirty = true;
        }
    }

    /// Load the preset `node_name` remembers into `lane`, whichever lane the window edits — for a
    /// device the lane has moved to without a pick in the window, and for the Output Device
    /// Preference row of the device playing now. Nothing happens when the device remembers
    /// nothing, when what it remembers is no longer a preset, or when that preset is already the
    /// lane's.
    fn bring_back_device_preset(&mut self, lane: DeviceDirection, node_name: &str) {
        if let Some(preset) = self
            .settings
            .preset_for_device(node_name, lane)
            .map(ToOwned::to_owned)
        {
            self.bring_back_preset(lane, &preset);
        }
    }

    /// Take what the engine says the output is attached to as its answer to the picks waiting for
    /// one. Returns whether `node_name` is a pick it took, and the pick it refused, if that was
    /// the last one: an earlier one is the past already, and only passes on what it replaced.
    ///
    /// In APO mode the engine answers in the order of the picks: a refused one with the device the
    /// lane stays on, one it takes with that device, and one of the device the lane is on by then
    /// not at all. In the other modes no pick is refused.
    fn answer_output_picks(&mut self, node_name: Option<&str>) -> (bool, Option<OutputPick>) {
        let apo = self.audio_mode.as_ref().and_then(|mode| mode.effective)
            == Some(crossfx_core::audio_mode::Entry::Apo);
        let Some(node_name) = node_name.filter(|_| apo) else {
            self.output_picks.clear();
            return (false, None);
        };
        let picks = &mut self.output_picks;
        if let Some(at) = picks.iter().position(|pick| pick.picked == node_name) {
            picks.drain(..=at);
            while picks
                .pop_front_if(|pick| pick.picked == node_name)
                .is_some()
            {}
            return (true, None);
        }
        let Some(refused) = picks.pop_front() else {
            return (false, None);
        };
        let Some(next) = picks.front_mut() else {
            return (false, Some(refused));
        };
        next.saved = refused.saved;
        next.announced = refused.announced;
        // A preset picked along with either device is the user's word and stays.
        if next.preset.is_some() && refused.preset.is_some() {
            next.preset = refused.preset;
        }
        (false, None)
    }

    /// The engine left the output on `stays` instead of the device picked, on which the APO effect
    /// is not set up: say so, and give back what the pick replaced — the saved device, and the
    /// preset, since what plays is still the device it was for.
    fn output_pick_refused(&mut self, pick: OutputPick, stays: &str) {
        let lane = DeviceDirection::Output;
        if self.settings.device_name(lane) == pick.picked {
            // Saved, a device that never took the lane would be announced each time it is plugged
            // in, and be the lane's at a start in another mode. What was saved before may be
            // unplugged now, so it is not `stays` that takes its place.
            self.settings.set_device_name(lane, &pick.saved);
            self.settings_dirty = true;
            self.announced_device[lane_index(lane)] = pick.announced;
        }
        if let Some(before) = pick
            .preset
            .filter(|before| before != self.settings.preset_for_direction(lane))
        {
            self.quietly(|app| app.bring_back_preset(lane, &before));
        }
        let shown = |name: &str| {
            self.state
                .devices
                .iter()
                .find(|device| device.name == name && device.direction == DeviceDirection::Output)
                .map_or_else(|| name.to_owned(), |device| device.description.clone())
        };
        let (picked, stays) = (shown(&pick.picked), shown(stays));
        self.raise_notice(Words::new(move || {
            tr_args(
                "The APO effect is not set up on %s, so the sound stays on %s. To use that device, choose another audio mode.",
                &[&picked, &stays],
            )
        }));
    }

    /// [`App::bring_back_device_preset`] with the preset named.
    fn bring_back_preset(&mut self, lane: DeviceDirection, preset: &str) {
        self.in_lane(lane, |app| {
            // While a rule is in force on Windows the device's preset still becomes the user's
            // own if it is a preset there, but is not heard until the rule ends (design S §4).
            if lane == DeviceDirection::Output && app.apps.rule_in_force.is_some() {
                if app.state.presets.iter().any(|p| p.name == preset) {
                    app.settings
                        .set_preset_for_direction(DeviceDirection::Output, preset);
                    app.settings_dirty = true;
                    app.remember_preset_for_selected_device(preset);
                }
                return;
            }
            if app.state.preset().is_some_and(|p| p.name == preset) {
                return;
            }
            if let Some(at) = app.state.presets.iter().position(|p| p.name == preset) {
                app.select_preset(at);
            }
        });
    }

    /// Where the preset the device of the lane on screen remembers sits in the window's list;
    /// `None` when the lane has no device, the device remembers nothing, or what it remembers is
    /// no longer a preset. What Delete Preset and Reset Presets fall back to (the original's
    /// 7f160b6).
    fn device_preset_index(&self) -> Option<usize> {
        let lane = self.state.direction;
        let device = self.state.device_for(lane)?;
        let preset = self.settings.preset_for_device(&device.name, lane)?;
        self.state.presets.iter().position(|p| p.name == preset)
    }

    /// Put a music preset in the window and publish it — its curve on the user's band count, not
    /// its own (the original's `DfxDspEq.cpp:127-247`).
    ///
    /// A user on thirty-one bands who picks a ten-band factory preset stays on thirty-one bands:
    /// the live ladder is kept and the preset's gains are fitted onto it by frequency
    /// ([`crossfx_dsp::eq::fit_preset_gains`], audit #13). Only a preset of the live count brings
    /// its own centre frequencies. A preset with no equalizer at all is the original's "old preset": the
    /// equalizer on and flat. See [`music_controls`], which an application's route reads its
    /// preset with too.
    fn apply_preset(&mut self, preset: &Preset) {
        self.apply_preset_controls(preset);
        self.sync_params_from_state();
    }

    /// Put a music preset's controls in the window without publishing a snapshot yet.
    fn apply_preset_controls(&mut self, preset: &Preset) {
        let MusicControls {
            effects,
            eq_on,
            eq_bands,
        } = music_controls(preset, &self.music_ladder(), self.music_compat());
        self.state.effects = effects;
        self.state.eq_on = eq_on;
        self.state.eq_bands = eq_bands;
        self.new_curve_in_the_window();
    }

    /// Tell the window the curve it shows is a preset's, read now: a band it still holds under
    /// the old one lets go ([`UiState::eq_curve_generation`]), also when the preset is the same.
    fn new_curve_in_the_window(&mut self) {
        self.state.eq_curve_generation = self.state.eq_curve_generation.wrapping_add(1);
    }

    /// The music lane's live band ladder: the user's band count (`settings.num_bands`), at the
    /// centres the window holds when it holds that many bands, else at the engine's own ladder
    /// for the count in the DSP the level plays ([`ladder_in`]). Asked while the window shows the
    /// music lane.
    fn music_ladder(&self) -> Vec<f32> {
        let count = (self.settings.num_bands as usize).clamp(1, crossfx_core::eq::MAX_BANDS);
        if self.state.eq_bands.len() == count {
            self.state.eq_bands.iter().map(|b| b.center_hz).collect()
        } else {
            ladder_in(count, self.music_compat())
        }
    }

    /// Whose DSP the music chains play and whose reading of a preset the window takes: the
    /// original's from «Like the original FxSound LLC» = Interface and sound on
    /// ([`DspCompat::for_level`]).
    fn music_compat(&self) -> DspCompat {
        DspCompat::for_level(self.windows_parity())
    }

    /// The edit direction's controls as that lane's kind of preset, under the selected preset's
    /// name, ready to save: a `.fac` on the speakers, a TOML voice preset on the microphone.
    /// `None` with no preset selected.
    fn current_preset_snapshot(&self) -> Option<LanePreset> {
        self.lane_snapshot(self.state.direction)
            .map(|(preset, _)| preset)
    }

    /// `lane`'s controls as that lane's kind of preset, and whether they carry unsaved changes —
    /// read wherever the controls are: in [`UiState`] while the window edits the lane, in the
    /// lane's slot of [`App::lane_controls`] while it edits the other one.
    ///
    /// Each lane's controls become only its own kind of file. A microphone's equalizer filed as a
    /// `.fac` under the voice preset's name — 0.3.0's save and autosave on a microphone — is the
    /// voice lane leaking into the music store, and can overwrite the autosave of a music preset
    /// that shares the name.
    fn lane_snapshot(&self, lane: DeviceDirection) -> Option<(LanePreset, bool)> {
        let (entry, effects, eq_bands, eq_on, gain_db, filter_q) = if lane == self.state.direction {
            let state = &self.state;
            (
                state.preset()?,
                &state.effects,
                state.eq_bands.as_slice(),
                state.eq_on,
                state.master_gain_db,
                state.filter_q,
            )
        } else {
            let controls = self.lane_controls[lane_index(lane)].as_ref()?;
            let entry = controls
                .selected_preset
                .and_then(|i| controls.presets.get(i))?;
            (
                entry,
                &controls.effects,
                controls.eq_bands.as_slice(),
                controls.eq_on,
                controls.master_gain_db,
                controls.filter_q,
            )
        };
        let name = entry.name.clone();
        let preset = match lane {
            DeviceDirection::Output => {
                LanePreset::Music(self.music_preset_from(name, effects, eq_bands, eq_on))
            }
            DeviceDirection::Input => {
                LanePreset::Voice(self.voice_preset_from(name, eq_bands, eq_on, gain_db, filter_q)?)
            }
        };
        Some((preset, entry.modified))
    }

    /// A music lane's controls written over the `.fac` they were loaded from, under `name`.
    fn music_preset_from(
        &self,
        name: String,
        effects: &[f32; Effect::COUNT],
        eq_bands: &[EqBand],
        eq_on: bool,
    ) -> Preset {
        let mut preset = self.loaded_preset.clone().unwrap_or_default();
        preset.name = name;
        let compat = self.music_compat();
        for effect in Effect::ALL {
            preset.set_effect(
                effect,
                scale::slider_to_value_in(compat, effect, effects[effect as usize]),
            );
        }
        preset.eq_bands = eq_bands.to_vec();
        preset.eq_on = eq_on;
        preset
    }

    /// A voice lane's controls written over the voice preset they were loaded from, under `name`.
    ///
    /// Only what the window can move on a voice is written: the equalizer — its switch, its
    /// ladder, its curve and its filter width — and the output gain, which is the chain's makeup.
    /// Everything else
    /// is the preset's and is kept as loaded: the high-pass, the gate, compressor and de-esser
    /// tables, the denoiser, the de-reverb and the chain. In particular a noise-suppression level
    /// pinned in Settings is a setting over every preset, not part of this one, so it is never
    /// written into the file (the window's denoiser switch shows the level in force, which is why
    /// it is not read here). `None` when no voice preset was loaded to write over: a preset is
    /// never made up from defaults.
    fn voice_preset_from(
        &self,
        name: String,
        eq_bands: &[EqBand],
        eq_on: bool,
        makeup_db: f32,
        filter_q: f32,
    ) -> Option<InputPreset> {
        let mut preset = self.loaded_voice.clone()?;
        preset.name = name;
        preset.eq.centers_hz = eq_bands.iter().map(|band| band.center_hz).collect();
        preset.eq.gains_db = eq_bands.iter().map(|band| band.boost_db).collect();
        preset.eq.enabled = eq_on;
        preset.eq.q = filter_q;
        preset.makeup_db = makeup_db;
        Some(preset)
    }

    /// `lane`'s unsaved edits as that lane's kind of preset, for the autosave on the way out.
    /// `None` when its selected preset carries no unsaved changes.
    fn unsaved_lane_preset(&self, lane: DeviceDirection) -> Option<LanePreset> {
        self.lane_snapshot(lane)
            .and_then(|(preset, modified)| modified.then_some(preset))
    }

    /// Stash unsaved edits in their own lane's store, so they survive a preset switch or a
    /// restart. A failure is logged, and reported as `false`: only the disk can make one, and
    /// nothing else here can hold the edits then, so a preset switch must not go on past it.
    fn autosave_lane_preset(&self, preset: &LanePreset) -> bool {
        let result = match preset {
            LanePreset::Music(preset) => self.presets.autosave(preset).map_err(|e| e.to_string()),
            LanePreset::Voice(preset) => self
                .voice_presets
                .autosave(preset)
                .map_err(|e| e.to_string()),
        };
        if let Err(err) = &result {
            log::warn!("could not autosave {}: {err}", preset.name());
        }
        result.is_ok()
    }

    /// Save `preset` as a user preset called `name` in its own lane's store — the overwrite when
    /// the name is taken — and make it what that lane's undo goes back to.
    fn save_lane_preset(&mut self, preset: LanePreset, name: &str) -> Result<(), String> {
        match preset {
            LanePreset::Music(mut preset) => {
                self.presets
                    .save_as(&preset, name)
                    .map_err(|e| e.to_string())?;
                name.clone_into(&mut preset.name);
                self.loaded_preset = Some(preset);
            }
            LanePreset::Voice(mut preset) => {
                self.voice_presets
                    .save_as(&preset, name)
                    .map_err(|e| e.to_string())?;
                name.clone_into(&mut preset.name);
                self.loaded_voice = Some(preset);
            }
        }
        Ok(())
    }

    fn mark_preset_modified(&mut self) {
        if let Some(index) = self.state.selected_preset
            && let Some(entry) = self.state.presets.get_mut(index)
        {
            entry.modified = true;
            // The first edit since the last stash starts the clock; later ones ride on it.
            if self.autosave_due.is_none() {
                self.autosave_due = Some(Instant::now() + AUTOSAVE_INTERVAL);
            }
        }
        self.note_rule_edit(Instant::now());
        self.note_presets();
    }

    /// Stash every lane's unsaved edits in its autosave: the periodic save (0.4.0 audit #47). A
    /// lane whose preset has none writes nothing, so a clock left running by an edit that was
    /// saved or undone since costs nothing when it runs out.
    ///
    /// A stash that cannot be written is said, while the window is still there to say it: the
    /// stash on the way out fails the same way and can only log, so a user who quits next would
    /// otherwise lose the edits without a word. Only the next edit starts the clock again, so it
    /// is said once per burst of edits — except while the user's own preset waits for the stash
    /// ([`App::own_preset_due_here`]): then it is tried, and said, every [`AUTOSAVE_INTERVAL`]
    /// until it succeeds or the edits are undone.
    fn autosave_unsaved_presets(&mut self) {
        for lane in DeviceDirection::ALL {
            if let Some(preset) = self.unsaved_lane_preset(lane) {
                if self.autosave_lane_preset(&preset) {
                    // The edits of the output lane are safe now: a rule switch that refused
                    // because it could not stash them may try again.
                    if lane == DeviceDirection::Output {
                        self.clear_rule_failures();
                    }
                } else {
                    self.raise_notice(tr_args("Could not save %s", &[preset.name()]));
                }
            }
        }
    }

    /// Save the edit direction's controls: over the selected preset (`None`), or as a new user
    /// preset called `new_name` — into that lane's store, as that lane's kind of file.
    ///
    /// A new name is cut to what every CrossFX reads ([`crossfx_preset::new_preset_name`], 0.4.0
    /// audit #15), and a preset with no unsaved changes is saved as a copy of itself (audit #17).
    fn save_preset(&mut self, new_name: Option<String>) {
        if new_name.is_none() && self.refused_while_own_preset_due() {
            return;
        }
        let Some(preset) = self.current_preset_snapshot() else {
            return;
        };
        let lane = preset.direction();
        let is_new = new_name.is_some();
        let name = new_name.map_or_else(
            || preset.name().to_owned(),
            |name| crossfx_preset::new_preset_name(&name),
        );
        if name.is_empty() {
            return;
        }
        let under_rule = lane == DeviceDirection::Output && self.apps.rule_in_force.is_some();

        match self.save_lane_preset(preset, &name) {
            Ok(()) => {
                self.refresh_preset_list();
                self.state.selected_preset = self.state.presets.iter().position(|p| p.name == name);
                if under_rule {
                    // A rule in force owns the lane: overwriting the preset heard keeps it; a
                    // new preset plays as a hand pick (an override) and records nothing (design
                    // S §4).
                    if is_new {
                        self.apps.rule_override = Some(name.clone());
                        self.refresh_rule_ui();
                    } else if self.apps.rule_override.as_deref() == Some(name.as_str()) {
                        self.apps.rule_override = Some(name.clone());
                    } else {
                        self.apps.rule_override = None;
                    }
                } else {
                    self.adopt_preset(lane, &name);
                }
                // An application whose rule names the preset runs what was just saved, and one
                // whose rule named it before it existed runs it from now on.
                self.app_presets_changed();
                // `FxController.cpp:1221` / `:1234`, the same text on the desktop and in the strip.
                let message = if is_new {
                    Message::preset_saved(&name)
                } else {
                    Message::preset_overwritten(&name)
                };
                self.note_presets();
                self.raise_notice(message.body.clone());
                self.notify(message);
                if under_rule
                    && is_new
                    && let Some(notice) = self.rule_override_notice()
                {
                    self.raise_notice(notice);
                }
            }
            Err(err) => {
                log::warn!("could not save preset {name}: {err}");
                self.raise_notice(tr_args("Could not save %s", &[name.as_str()]));
            }
        }
    }

    /// The menu's Overwrite, bound to the lane and preset it was offered for: a switch between
    /// opening the menu and the click refuses it (item 3.6, design S §4.1). Returns whether the
    /// overwrite went ahead.
    pub fn overwrite_preset_opened_for(&mut self, lane: DeviceDirection, name: &str) -> bool {
        if self.refused_while_own_preset_due() {
            return false;
        }
        let still_offered = self.state.direction == lane
            && self.state.preset().is_some_and(|p| p.name == name)
            && self
                .preset_command_allowed(&PresetCommand::Overwrite)
                .is_ok();
        if !still_offered {
            log::info!("not overwriting {name}: it is no longer the selected preset");
            return false;
        }
        self.save_preset(None);
        true
    }

    /// Drop the selected preset's unsaved edits and load it as saved, on either lane
    /// (`FxController.cpp:1317-1332`).
    fn undo_preset_changes(&mut self) {
        let Some(index) = self.state.selected_preset else {
            return;
        };
        let Some(name) = self.state.presets.get(index).map(|p| p.name.clone()) else {
            return;
        };
        let lane = self.state.direction;
        if lane == DeviceDirection::Output
            && (self.apps.rule_in_force.is_some() || self.own_preset_due_here())
        {
            // Under a rule the preset heard is acted on and adopted by nobody. Nor is it once the
            // rule has ended on edits that could not be stashed: with them given up the user's own
            // preset comes back, the one way out while the preset folder cannot be written (V-B-3).
            self.store_mut(lane).clear_autosave(&name);
            match self.load_preset(index) {
                Ok(_) => {
                    // The edits that could not be stashed are gone, so a refused automatic
                    // switch may go ahead now.
                    self.clear_rule_failures();
                    self.refresh_rule_ui();
                    self.note_presets();
                    self.tend_app_rule(Instant::now());
                }
                Err(per_app::PresetLoadError::SaveFailed(preset)) => {
                    self.raise_notice(tr_args("Could not save %s", &[preset.as_str()]));
                }
                Err(per_app::PresetLoadError::Load(name, err)) => {
                    log::warn!("could not load preset {name}: {err}");
                    self.raise_notice(tr_args("Could not load %s", &[name.as_str()]));
                }
            }
            return;
        }
        self.store_mut(self.state.direction).clear_autosave(&name);
        self.select_preset(index);
    }

    /// The menu's or preset box's Undo Preset Changes, bound to the lane and preset it was
    /// offered for: a switch between the offer and the click refuses it (design S §4.1).
    pub fn undo_preset_changes_opened_for(&mut self, lane: DeviceDirection, name: &str) -> bool {
        let still_offered = self.state.direction == lane
            && self.state.preset().is_some_and(|p| p.name == name)
            && self.preset_command_allowed(&PresetCommand::Undo).is_ok();
        if !still_offered {
            log::info!("not undoing {name}: it is no longer the selected preset");
            return false;
        }
        self.undo_preset_changes();
        true
    }

    /// Delete the selected user preset from the edit direction's store; a factory preset refuses.
    fn delete_preset(&mut self) {
        let Some(index) = self.state.selected_preset else {
            return;
        };
        let Some(entry) = self.state.presets.get(index) else {
            return;
        };
        if entry.factory {
            self.raise_notice(tr("Factory presets cannot be deleted"));
            return;
        }
        let name = entry.name.clone();
        let lane = self.state.direction;
        let under_rule = lane == DeviceDirection::Output && self.apps.rule_in_force.is_some();
        let rule_was = self.app_rule_preset().map(str::to_owned);
        let was_override = self.apps.rule_override.clone();
        let was_own = self.settings.preset_for_direction(lane) == name;
        match self.store_mut(lane).delete(&name) {
            Ok(()) => {
                // First, so that nothing below publishes a route still running the preset.
                let followed = self.app_preset_deleted(lane, &name);
                self.refresh_preset_list();
                // The old index is the neighbour that slid into the deleted slot now. Left
                // selected, the pick below would take it for the current preset and, were it
                // modified, stash the deleted preset's controls under the neighbour's name.
                self.state.selected_preset = None;
                // The device's own preset, as the original does (the original's 7f160b6); else the
                // neighbour, so the list does not jump back to its top.
                let next = self
                    .device_preset_index()
                    .unwrap_or_else(|| index.min(self.state.presets.len().saturating_sub(1)));
                if under_rule {
                    // Under a rule the preset deleted is the rule's own (its rules now follow)
                    // or the hand pick: the rule's rules go back to following and the user's own
                    // preset loads; a deleted pick resumes the rule's preset (design S §4).
                    if was_override.as_deref() == Some(name.as_str())
                        && rule_was.as_deref() != Some(name.as_str())
                    {
                        self.apps.rule_override = None;
                        // Deleting the hand pick is the user's explicit action: the rule's preset
                        // resumes at once, bypassing the waits and with no glide or automatic-
                        // switch record, and the selection follows it.
                        self.tend_app_rule_explicit(Instant::now());
                        if was_own {
                            self.adopt_next_own_after_delete(lane, index);
                        }
                        let rule_at = self.app_rule_preset().and_then(|rule_name| {
                            self.state
                                .presets
                                .iter()
                                .position(|preset| preset.name == rule_name)
                        });
                        if let Some(at) = rule_at {
                            self.state.selected_preset = Some(at);
                        } else if self.app_rule_in_force().is_none()
                            && self.state.selected_preset.is_none()
                            && !self.state.presets.is_empty()
                        {
                            let at = self
                                .device_preset_index()
                                .unwrap_or_else(|| index.min(self.state.presets.len() - 1));
                            self.state.selected_preset = Some(at);
                        }
                    } else {
                        // The rule's own preset was deleted: its rules now follow, so the rule
                        // ends and the user's own preset loads.
                        self.apps.rule_in_force = None;
                        self.apps.rule_override = None;
                        self.apps.rule_stash_failed = false;
                        self.apps.rule_load_failed = None;
                        self.refresh_rule_ui();
                        if self.state.presets.is_empty() {
                            self.state.selected_preset = None;
                        } else if was_own {
                            // It was also the user's own: today's neighbour rule applies.
                            let next = self
                                .device_preset_index()
                                .unwrap_or_else(|| index.min(self.state.presets.len() - 1));
                            self.select_preset(next);
                        } else if let Some(own) = self
                            .user_own_output_preset()
                            .and_then(|own| self.state.presets.iter().position(|p| p.name == own))
                        {
                            // The user's own preset loads (no adoption: it is already the own).
                            if let Err(err) = self.load_preset(own) {
                                match err {
                                    per_app::PresetLoadError::SaveFailed(preset) => {
                                        self.raise_notice(tr_args(
                                            "Could not save %s",
                                            &[preset.as_str()],
                                        ));
                                    }
                                    per_app::PresetLoadError::Load(name, err) => {
                                        log::warn!("could not load preset {name}: {err}");
                                        self.raise_notice(tr_args(
                                            "Could not load %s",
                                            &[name.as_str()],
                                        ));
                                    }
                                }
                            } else if let Some(name) = self.state.preset().map(|p| p.name.clone()) {
                                self.apps.last_auto_switch = Some((Instant::now(), name));
                            }
                        } else {
                            self.select_preset(next);
                        }
                    }
                } else if self.state.presets.is_empty() {
                    self.state.selected_preset = None;
                } else {
                    self.select_preset(next);
                }
                self.refresh_rule_ui();
                self.note_presets();
                let message = Message::preset_deleted(&name);
                self.raise_notice(message.body.clone());
                self.notify(message);
                // Once, however many applications it was, and after the deletion's own notice so
                // that this is the one the window shows: it is the news the deletion does not say.
                if followed {
                    self.raise_notice(per_app::followed_notice(&name));
                }
            }
            Err(err) => {
                log::warn!("could not delete preset {name}: {err}");
                self.raise_notice(tr_args("Could not delete %s", &[name.as_str()]));
            }
        }
    }

    /// Change the edit direction's band count, carrying the curve over rather than wiping it
    /// flat (the original's 182a329, `GraphicEqSet.cpp:200-245`) — by frequency, from the centres
    /// the curve sits on, where the original goes by position (0.4.0 audit #13,
    /// [`crossfx_dsp::eq::fit_preset_gains`]): the window and `--num_bands` come through here.
    ///
    /// The new ladder is the engine's own for the count. On the speakers the count is the user's
    /// setting, which every music preset is fitted onto ([`App::apply_preset`]), so changing it is
    /// no edit to the preset (audit #45; the original does not mark it either,
    /// `FxController.cpp:1778-1782`): a preset with no unsaved changes is read again from its own
    /// file onto the new ladder, as picking it would read it, rather than carrying the curve the
    /// last count fitted it to — which, marked modified as it used to be, the autosave then kept
    /// in place of the preset's own. A preset with unsaved changes carries those over and stays as
    /// modified as it was, and so does a curve with no preset selected, or one whose selected
    /// preset is not the one last read. On a microphone the count is the voice preset's own, as its ladder is:
    /// an edit to it, and the setting is left alone, as the four level settings are.
    fn set_band_count(&mut self, count: usize) {
        let count = count.clamp(1, crossfx_core::eq::MAX_BANDS);
        if count == self.state.eq_bands.len() {
            return;
        }
        self.drop_solo_on(self.state.direction);
        let lane = self.state.direction;
        // The music lane reads a curve as the level's DSP does (at Interface and sound by
        // position, onto the original's twenty-band ladder); the voice chain has one reading.
        let compat = match lane {
            DeviceDirection::Output => self.music_compat(),
            DeviceDirection::Input => DspCompat::Linux,
        };
        let new_ladder = ladder_in(count, compat);
        // Only the preset the list shows, unedited, and the one last read are the same curve: with
        // nothing selected — the last preset deleted from a list with no factory presets — the
        // last one read may be gone, and the curve on screen is the user's alone.
        let unedited = self
            .state
            .preset()
            .filter(|p| !p.modified)
            .zip(self.loaded_preset.as_ref())
            .filter(|(shown, read)| shown.name == read.name)
            .map(|(_, read)| read);
        self.state.eq_bands = match (unedited, lane) {
            (Some(preset), DeviceDirection::Output) => {
                music_controls(preset, &new_ladder, compat).eq_bands
            }
            _ => {
                let centres: Vec<f32> = self.state.eq_bands.iter().map(|b| b.center_hz).collect();
                let gains: Vec<f32> = self.state.eq_bands.iter().map(|b| b.boost_db).collect();
                bands_of(
                    &new_ladder,
                    &crossfx_dsp::eq::fit_preset_gains_in(&centres, &gains, &new_ladder, compat),
                )
            }
        };
        match lane {
            DeviceDirection::Output => {
                self.settings.num_bands = count as u32;
                self.settings_dirty = true;
                // The list's marker and `--watch` say nothing new: nothing was edited.
                self.note_presets();
            }
            DeviceDirection::Input => self.mark_preset_modified(),
        }
        self.sync_params_from_state();
        // The new ladder is the edited chain's; the other lane keeps its own curve until it is
        // edited, so only this lane's filter history is stale.
        if let Some(engine) = &self.engine {
            engine.send_event(self.state.direction, DspEvent::ResetFilterState);
        }
    }

    /// Restore Defaults under the equalizer (`FxEqualizerControl::restoreDefaults`,
    /// `FxAudioControls.cpp:529-544`): no volume leveling, centred balance, the widest filter
    /// (Q ×1) and no master gain. The curve is the preset's, not a default, and stays as it is.
    ///
    /// **The band count stays as well (0.4.0 audit R5, option A).** The original also sets ten
    /// bands, so asking for the balance back carried a thirty-one-band curve onto ten bands and
    /// back never came: the fine detail was gone, with no question asked and no undo. The band
    /// count has its own control right beside this button.
    ///
    /// Each value goes where its own control sends it: on the speakers the levels are settings
    /// over every preset; on a microphone the gain is the voice preset's makeup and the width its
    /// equalizer's, so moving either is an edit to the preset. The microphone's face has no
    /// balance or leveller — those are the speakers' — so it leaves them alone.
    fn restore_defaults(&mut self) {
        let voice_moved = self.state.master_gain_db != 0.0 || self.state.filter_q != 1.0;
        self.state.filter_q = 1.0;
        self.state.master_gain_db = 0.0;
        match self.state.direction {
            DeviceDirection::Output => {
                self.state.balance_db = 0.0;
                self.state.volume_leveling = 0.0;
                self.settings.filter_q = 1.0;
                self.settings.master_gain = 0.0;
                self.settings.balance = 0.0;
                self.settings.volume_leveling = 0.0;
                self.settings_dirty = true;
            }
            DeviceDirection::Input if voice_moved => self.mark_preset_modified(),
            DeviceDirection::Input => {}
        }
        self.sync_params_from_state();
        if self.state.direction == DeviceDirection::Output {
            self.note_user_ceilings_all();
        }
    }

    /// Start, step or end the equalizer's solo (Ctrl+Alt+drag in the window, 0.4.0 audit R10).
    ///
    /// The solo is played and nothing else: the curve in [`UiState::eq_bands`], the preset's
    /// modified mark, its autosave, `--status` and the settings file never see it. A solo that
    /// does not fit the curve on screen — another band count — is refused, and the window's ends
    /// with it.
    fn set_solo(&mut self, solo: Option<EqSolo>) {
        let asked = solo.is_some();
        let solo = solo.filter(|solo| {
            solo.band < self.state.eq_bands.len()
                && solo.gains_db.len() == self.state.eq_bands.len()
        });
        if asked && solo.is_none() {
            self.end_the_windows_solo();
        }
        let solo = solo.map(|solo| (self.state.direction, solo));
        if solo != self.solo {
            self.solo = solo;
            self.sync_params_from_state();
        }
    }

    /// Tell the window that the solo is over, whoever ended it: a solo it is still drawing ends
    /// on its next frame ([`UiState::eq_solo_generation`]). The window's own `SoloBand(None)`
    /// needs no telling.
    fn end_the_windows_solo(&mut self) {
        self.state.eq_solo_generation = self.state.eq_solo_generation.wrapping_add(1);
    }

    /// Forget the solo, for a reason of the application's own — the power, a new curve, another
    /// lane, the window gone — and tell the window, which may still hold the button down on the
    /// band. Whether there was one; the caller publishes.
    fn drop_solo(&mut self) -> bool {
        let dropped = self.solo.take().is_some();
        if dropped {
            self.end_the_windows_solo();
        }
        dropped
    }

    /// Forget a solo on `lane`, whose curve is being replaced; whether there was one. The caller
    /// publishes.
    fn drop_solo_on(&mut self, lane: DeviceDirection) -> bool {
        self.solo.as_ref().is_some_and(|(on, _)| *on == lane) && self.drop_solo()
    }

    /// End a solo the window cannot end itself: the window went away with the button still down,
    /// or moved to the Lite view or to the other lane.
    pub fn end_solo(&mut self) {
        if self.drop_solo() {
            self.sync_params_from_state();
        }
    }

    /// The equalizer gains a lane plays: its snapshot's, with every band but the soloed one at
    /// the solo's gain while one is soloed on that lane.
    fn solo_gains(&self, lane: DeviceDirection, boosts: &mut [f32], live: usize) {
        if let Some((on, solo)) = &self.solo
            && *on == lane
            && solo.gains_db.len() == live
        {
            for (band, (slot, &db)) in boosts.iter_mut().zip(&solo.gains_db).enumerate() {
                if band != solo.band {
                    *slot = db;
                }
            }
        }
    }

    /// The speakers' snapshot as the audio thread gets it: [`App::params`] with a solo laid over.
    #[must_use]
    pub fn played_params(&self) -> DspParams {
        let mut params = self.params;
        // The speed modes' Hall, while the gate holds it (design §4.5); never on a route.
        params.mode_reverb = self.mode_reverb();
        let live = usize::from(params.num_bands).min(crossfx_core::eq::MAX_BANDS);
        self.solo_gains(
            DeviceDirection::Output,
            &mut params.band_boost_db[..live],
            live,
        );
        params
    }

    /// The microphone's snapshot as the audio thread gets it, a solo laid over.
    #[must_use]
    pub fn played_input_params(&self) -> InputDspParams {
        let mut params = self.input_params;
        let live = usize::from(params.num_bands).min(crossfx_core::eq::MAX_BANDS);
        self.solo_gains(
            DeviceDirection::Input,
            &mut params.band_boost_db[..live],
            live,
        );
        params
    }

    /// Rebuild the DSP snapshot from the UI state and publish it.
    ///
    /// Called after every change rather than on a timer: publishing is wait-free, so there is no
    /// reason to batch it, and a slider drag should be audible immediately.
    ///
    /// Only the **edit direction's** snapshot is written from the window; the other lane's keeps
    /// what it was last given, because the window is not showing it. The power switch is the one
    /// control both share, and it reaches both.
    fn sync_params_from_state(&mut self) {
        // Any full publish from the state ends a rule's glide at the target (an edit, a pick,
        // another control moved while it ran, a switch to the microphone: item 3.6, design S
        // §3.4): land the output snapshot on the target before rebuilding and publishing so no
        // intermediate value stays behind.
        if let Some(glide) = self.apps.glide.take() {
            self.params = glide.target;
        }
        self.rebuild_params_from_state();
        self.publish_params();
    }

    /// Rebuild both snapshots from the window's state without publishing them. The rule's slow
    /// glide builds its target this way and then sends intermediate snapshots itself.
    fn rebuild_params_from_state(&mut self) {
        self.params.power = self.state.power;
        self.input_params.power = self.state.power;
        // Whose DSP the music chain plays is the level's, whichever lane the window edits: the
        // original's from «Like the original FxSound LLC» = Interface and sound on. The voice
        // chain has no counterpart in the original.
        self.params.compat = DspCompat::for_level(self.windows_parity());
        // No `mute` for a system asleep: the engine silences both lanes and every route itself
        // (U13, [`App::system_sleeping`]), and gives up on a sleep whose end never came.
        match self.state.direction {
            DeviceDirection::Output => self.sync_output_params_from_state(),
            DeviceDirection::Input => self.sync_input_params_from_state(),
        }
        // Whichever lane the window shows: the Settings pane's microphone settings are global, and
        // changing one while the speakers are being edited must still reach the voice chain.
        apply_microphone_settings(&mut self.input_params, &self.input_voicing, &self.settings);
        self.reflect_input_params();

        // The speed modes follow the power, the parity level and their own settings: the server
        // first, whose gate decides the Hall in the snapshot below.
        self.refresh_speed();
    }

    /// Publish the rebuilt snapshots and the routes that follow them.
    fn publish_params(&mut self) {
        let (params, input_params) = (self.played_params(), self.played_input_params());
        self.params_sent_reverb = params.mode_reverb;
        if let Some(engine) = self.engine.as_mut() {
            engine.set_params(params);
            engine.set_input_params(input_params);
        }
        // An application's route shares what every chain of its lane shares — the power, the
        // speakers' levels and band count, the microphone settings — so it follows the lane's
        // snapshot wherever that goes. Sent only when a route's parameters changed; the power
        // going off switches the routes off and then takes them all away, and none is sent after.
        self.refresh_app_routes();
    }

    /// The window's controls, mapped onto the music chain ([`write_music_params`]).
    fn sync_output_params_from_state(&mut self) {
        let compat = DspCompat::for_level(self.windows_parity());
        let state = &self.state;
        write_music_params(
            &mut self.params,
            &state.effects,
            state.eq_on,
            &state.eq_bands,
            MusicLevels {
                filter_q: state.filter_q,
                master_gain_db: state.master_gain_db,
                balance_db: state.balance_db,
                volume_leveling: state.volume_leveling,
                compat,
            },
        );
    }

    /// What the readout strip reports about the voice chain that the meters do not: the level in
    /// force, whether the de-reverb and the echo canceller are asked for, and the de-esser corner
    /// the preset asked for (so the strip can tell when the adaptive mode moved it).
    fn reflect_input_params(&mut self) {
        // The switch in force, not only the preset's: a pinned noise-suppression level runs the
        // denoiser on a preset that has none, and the strip has to say so.
        self.state.denoise_on = self.input_params.rnnoise;
        self.state.denoise_level = self.input_params.denoise_level;
        self.state.dereverb_on = self.input_params.dereverb != crossfx_core::DereverbLevel::Off;
        self.state.deesser_requested_hz = self.input_params.deesser_hz;
        self.state.echo_cancel_on = self.settings.echo_cancel;
        self.state.pc_sound_on = self.settings.pc_sound_in_mic;
        self.note_echo_cancel();
        self.note_pc_sound();
    }

    /// Attach `lane` to device `index` — the one path the window, the tray and the command line
    /// all take.
    ///
    /// The other lane is left exactly as it is: picking a microphone no longer means the speakers
    /// went away. Picking a device also makes its lane the edit direction, since that is the chain
    /// the user has just shown an interest in.
    fn select_device(&mut self, index: usize, lane: DeviceDirection) {
        self.select_device_keeping(index, lane, None);
    }

    /// [`App::select_device`], with `picked` — a preset chosen for `lane` while the device was
    /// waiting for the list (see [`PendingDevice`]) — in place of the one the device remembers.
    fn select_device_keeping(
        &mut self,
        index: usize,
        lane: DeviceDirection,
        picked: Option<String>,
    ) {
        // A hidden microphone is not there to pick, from any path.
        if lane == DeviceDirection::Input && self.microphone_hidden() {
            log::info!("the microphone is hidden; no microphone selected");
            return;
        }
        if lane == DeviceDirection::Input
            && self.microphone_needs_cable_now()
            && !self.capture_microphone_pickable()
        {
            self.say_microphone_needs_cable();
            return;
        }
        // Everything needed from the device is taken before anything borrows `self` mutably,
        // because restoring the remembered preset calls back into `select_preset`.
        let Some((name, description, direction)) = self
            .state
            .devices
            .get(index)
            .map(|d| (d.name.clone(), d.description.clone(), d.direction))
        else {
            return;
        };
        if direction != lane {
            log::warn!("{name} is not an {lane:?} device; not selected");
            return;
        }
        // Read before anything below records a preset against this device.
        let remembered = self
            .settings
            .preset_for_device(&name, direction)
            .map(ToOwned::to_owned);

        // A preset picked along with the device is the user's word on what is heard, and is not
        // given back with a refused device.
        let replaced = (lane == DeviceDirection::Output && picked.is_none())
            .then(|| self.settings.preset_for_direction(lane).to_owned());
        let saved = self.settings.device_name(lane).to_owned();
        let announced = self.announced_device[lane_index(lane)].clone();

        // The pick, shown at once — and the device a preset picked below is remembered against,
        // whatever the combo ends up showing (see the end of this function).
        self.state.set_selection(direction, Some(index));
        self.state.set_unlisted(direction, None);
        if self.state.power {
            self.note_lane_devices();
        }
        self.settings.set_device_name(direction, &name);
        if direction == DeviceDirection::Input {
            self.users_microphone = Some(name.clone());
        }
        // Picking a device switches its lane on, and says nothing about the other lane: the
        // engine runs both, and choosing speakers leaves the microphone as it was. Recorded so
        // the next start attaches it again.
        self.settings.set_lane_enabled(direction, true);
        self.settings_dirty = true;
        // The interface follows the device immediately rather than waiting for the next device
        // list: picking a microphone is exactly the moment the five effect sliders stop meaning
        // anything, and a frame of them still looking live is a frame of lying. An assistant's
        // device pick runs inside `in_lane(Output)` and leaves the user's edit direction alone.
        if !self.mcp_internal {
            self.set_edit_direction(direction);
        }
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::SelectDevice {
                node_name: name.clone(),
                direction,
            });
            self.announced_device[lane_index(direction)] = Some(name.clone());
        }
        // Shown from now on, whatever the lane is attached to, and kept across a device list or
        // news about the other lane that arrives before the engine has answered; the lane's own
        // `Attached` (or error) is what the combo shows after that.
        self.note_request(direction, &name);

        // A device the user has used before brings its preset back with it. Only a *remembered*
        // one does: the first time something is plugged in, whatever is selected stays selected,
        // because guessing then would be changing the sound on no evidence at all. (Moving to the
        // other lane already brought back what that lane last had, in `set_edit_direction`.)
        //
        // A preset picked while the device waited for the list is the later word and wins. It
        // was selected when it was picked, before this device was, so what is left to do is what
        // picking it now would add: the device remembers the preset it is used with — a
        // microphone its voice preset, as a speaker its `.fac`.
        let picked = picked.and_then(|preset| {
            let at = self.state.presets.iter().position(|e| e.name == preset)?;
            Some((at, preset))
        });
        let rule_output = direction == DeviceDirection::Output && self.apps.rule_in_force.is_some();
        if let Some((at, preset)) = picked {
            if rule_output {
                self.pick_preset(at);
            } else if self.state.selected_preset != Some(at) {
                self.select_preset(at);
            } else {
                self.remember_preset_for_selected_device(&preset);
            }
        } else if rule_output {
            // A device that comes with its own preset changes the user's own silently; the rule
            // stays in force and it is not heard until the rule ends (design S §5).
            if let Some(preset) = remembered
                && self.state.presets.iter().any(|e| e.name == preset)
            {
                self.settings.set_preset_for_direction(direction, &preset);
                self.settings_dirty = true;
                self.remember_preset_for_selected_device(&preset);
            }
        } else if let Some(preset) = remembered
            && self
                .state
                .preset()
                .is_none_or(|current| current.name != preset)
            && let Some(at) = self.state.presets.iter().position(|e| e.name == preset)
        {
            self.select_preset(at);
        }

        // With the power off, a pick of the device the lane is already on has nothing to wait
        // for, and the combo goes back to showing where the sound goes: the system's default (see
        // [`lane_selection`]). Only now, so that the preset above was remembered against the pick.
        if !self.state.power {
            self.show_lane_selections();
        }

        if lane == DeviceDirection::Output {
            self.note_user_ceilings_all();
            // Nothing answers a pick of the device the lane is on and is not leaving.
            let answered = !self.output_picks.is_empty()
                || self.attached[lane_index(lane)].as_ref() != Some(&name);
            if self.engine.is_some() && answered {
                self.output_picks.push_back(OutputPick {
                    picked: name.clone(),
                    preset: replaced,
                    saved,
                    announced,
                });
            }
        }
        // `"Output: "` + name, and the preset in use with it (`FxController.cpp:1150`).
        let preset = self.state.preset().map(|p| p.name.clone());
        self.notify(Message::output_selected(&description, preset.as_deref()));
    }

    /// Detach a lane: hand its default back, stop processing it, remember that it is off.
    ///
    /// The engine tears the lane's nodes down and answers with `Attached { None }`; the other lane
    /// is not touched, whichever of the two the window is editing. With both lanes off CrossFX
    /// processes nothing, which is what the two `Off` rows say.
    fn detach_lane(&mut self, direction: DeviceDirection) {
        self.settings.set_lane_enabled(direction, false);
        self.settings_dirty = true;
        self.stop_lane(direction);
    }

    /// [`App::detach_lane`] with the settings left as they are: the lane's default handed back
    /// and its processing stopped. What hiding the microphone does to a lane that runs
    /// ([`App::set_windows_parity`]: «Like the original FxSound LLC» = Everything), which keeps
    /// `input_enabled` in memory and in the file for when it is shown again.
    fn stop_lane(&mut self, direction: DeviceDirection) {
        if direction == DeviceDirection::Output {
            // A detached output lane is "nobody" at once (design S §3.3): the rule and override
            // end without waiting and without a glide, and the user's own preset comes back.
            self.end_rule_now(Instant::now(), true);
        }
        // `Off` is the later word on the lane, wherever it was chosen — the window's list as the
        // tray's and the command line's: a device the lane was still waiting for the list with
        // must not switch it back on when the list comes.
        self.cancel_pending_device(direction);
        self.state.set_selection(direction, None);
        self.state.set_unlisted(direction, None);
        self.requested_device[lane_index(direction)] = None;
        if direction == DeviceDirection::Output {
            self.output_picks.clear();
        }
        set_lane_active(&mut self.state, direction, false);
        self.note_lane_devices();
        self.note_audio(direction);
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::DetachLane(direction));
        }
        // Picking the same device again, or the saved one reappearing once the lane is back on,
        // has to reach the engine again.
        self.announced_device[lane_index(direction)] = None;
    }

    /// Make `direction` the lane the window edits. Returns whether it changed.
    ///
    /// Nothing the engine runs changes: this swaps what the window *shows*. The lane being left
    /// goes to its slot of [`App::lane_controls`] as it is, unsaved edits and all; the lane being
    /// entered comes back from its slot as it was left, or — the first time this session — with the
    /// preset the settings file remembers for it, loaded the way start-up loads one, without a
    /// toast.
    fn set_edit_direction(&mut self, direction: DeviceDirection) -> bool {
        // A hidden microphone has no chain to show.
        // While it is hidden the speakers are the only lane, not a choice: the saved key is kept,
        // so turning the microphone back on finds the window where it was
        // ([`Settings::edit_direction`]).
        let hidden = self.microphone_hidden();
        if direction == DeviceDirection::Input && hidden {
            return false;
        }
        let record = !hidden && self.settings.device_direction != direction;
        if record {
            self.settings.set_edit_direction(direction);
            self.settings_dirty = true;
        }
        if direction == self.state.direction {
            return false;
        }
        // The window's solo was on the lane it no longer shows.
        self.end_solo();
        self.show_lane(direction);
        self.refresh_rule_ui();
        self.note_direction();
        true
    }

    /// Put `direction`'s controls in the window and park the other lane's — the part of switching
    /// the edit direction the window sees, without recording the switch. [`App::in_lane`] uses it
    /// alone to act on the lane off screen and come back.
    fn show_lane(&mut self, direction: DeviceDirection) {
        if direction == self.state.direction {
            return;
        }
        // Stored before the other lane is entered, so that whatever entering it asks about the lane
        // being left finds that lane's own controls.
        self.lane_controls[lane_index(self.state.direction)] =
            Some(LaneControls::take(&self.state));
        self.state.direction = direction;

        match self.lane_controls[lane_index(direction)].take() {
            Some(controls) => {
                let selected = controls
                    .selected_preset
                    .and_then(|i| controls.presets.get(i))
                    .map(|p| (p.name.clone(), p.modified));
                controls.put(&mut self.state);
                // The list may have changed while the lane was off screen — an import, a rename —
                // so it is rebuilt, and the selection found again by name with its unsaved-changes
                // marker.
                self.refresh_preset_list();
                self.state.selected_preset = None;
                if let Some((name, modified)) = selected
                    && let Some(at) = self.state.presets.iter().position(|p| p.name == name)
                {
                    self.state.selected_preset = Some(at);
                    self.state.presets[at].modified |= modified;
                }
                self.sync_params_from_state();
                self.note_presets();
            }
            None => self.enter_lane_for_the_first_time(direction),
        }
        self.mirror_music_controls();
    }

    /// Do `act` with `lane`'s controls in the window, whichever lane the window is editing, and
    /// leave the window as it was: for what acts on both lanes' presets at once, such as Reset
    /// Presets in Settings, where the lane off screen must change in the engine now rather than
    /// the next time it is looked at. The edit direction is not touched, and nothing `act` says
    /// about the lane off screen reaches the desktop.
    ///
    /// Nor does a preset `act` reads into the lane off screen reach the window's curve: the lane
    /// on screen comes back as it was parked, so [`UiState::eq_curve_generation`] comes back too,
    /// and a band held on it goes on following the pointer.
    fn in_lane(&mut self, lane: DeviceDirection, act: impl FnOnce(&mut Self)) {
        let edit = self.state.direction;
        if lane == edit {
            act(self);
            return;
        }
        let armed = std::mem::replace(&mut self.notifications_armed, false);
        let generation = self.state.eq_curve_generation;
        self.in_lane_depth += 1;
        self.show_lane(lane);
        act(self);
        self.show_lane(edit);
        self.in_lane_depth -= 1;
        self.state.eq_curve_generation = generation;
        self.notifications_armed = armed;
        self.hold_microphone_as_needed();
        self.refresh_rule_ui();
    }

    /// Move one of the controls only the music chain has — the five effects, the balance, the
    /// volume leveller — and publish it: `act` sets it on the speakers' lane, whichever lane the
    /// window is editing.
    ///
    /// A voice chain has none of them, so on a microphone they are inert, and a value set while
    /// the microphone is edited — from the command line or D-Bus; the window greys them there —
    /// belongs to the speakers. Written into the microphone's controls it would change nothing
    /// that runs, read back from `--status` as though it had, mark the voice preset modified
    /// over an identical file, and be gone the next time the speakers are shown. The window's
    /// greyed copies follow ([`App::show_lane`]).
    fn set_music_control(&mut self, act: impl FnOnce(&mut Self)) {
        self.in_lane(DeviceDirection::Output, |app| {
            act(app);
            app.sync_params_from_state();
        });
    }

    /// While the microphone is edited, show the speakers' effects, balance and volume leveller in
    /// the window's greyed copies of them, so that what the window and `--status` show for the
    /// music-only controls is what the speakers run, not a stale copy the voice chain never reads.
    fn mirror_music_controls(&mut self) {
        if self.state.direction != DeviceDirection::Input {
            return;
        }
        if let Some(music) = &self.lane_controls[lane_index(DeviceDirection::Output)] {
            self.state.effects = music.effects;
            self.state.balance_db = music.balance_db;
            self.state.volume_leveling = music.volume_leveling;
        }
    }

    /// Show a lane the window has not edited yet this session.
    fn enter_lane_for_the_first_time(&mut self, direction: DeviceDirection) {
        // Start from what that lane's chain is running, so that a lane with no preset to load
        // shows its own numbers rather than the other lane's.
        match direction {
            DeviceDirection::Output => {
                let compat = self.music_compat();
                self.state.filter_q = self.settings.filter_q;
                self.state.master_gain_db = self.settings.master_gain;
                self.state.balance_db = self.settings.balance;
                self.state.volume_leveling = self.settings.volume_leveling;
                for effect in Effect::ALL {
                    self.state.effects[effect as usize] =
                        scale::value_to_slider_in(compat, effect, self.params.effect(effect));
                }
                self.state.eq_on = self.params.eq_on;
                let (centres, boosts) = self.params.bands();
                self.state.eq_bands = bands_of(centres, boosts);
                // On the user's band count even with no preset to load (U1): the snapshot starts
                // on ten bands whatever the settings file says.
                let ladder = self.music_ladder();
                if ladder.len() != self.state.eq_bands.len() {
                    // By frequency, from the centres the snapshot holds (audit #13); by position
                    // at Interface and sound, as the original reads it.
                    let gains =
                        crossfx_dsp::eq::fit_preset_gains_in(centres, boosts, &ladder, compat);
                    self.state.eq_bands = bands_of(&ladder, &gains);
                }
            }
            DeviceDirection::Input => {
                let params = self.input_params;
                self.state.eq_on = params.eq_on;
                let (centres, boosts) = params.bands();
                self.state.eq_bands = bands_of(centres, boosts);
                self.state.filter_q = params.filter_q;
                self.state.master_gain_db = params.makeup_db;
                self.state.denoise_on = params.rnnoise;
                self.state.gate_on = params.gate_on;
                self.state.compressor_on = params.compressor_on;
                self.state.deesser_on = params.deesser_on;
            }
        }
        self.refresh_preset_list();
        self.state.selected_preset = None;
        // By lane rather than through the edit direction: start-up loads the lane off screen
        // through here too, before the edit direction has been entered.
        let saved = self.settings.preset_for_direction(direction).to_owned();
        let index = self
            .state
            .presets
            .iter()
            .position(|p| p.name == saved)
            .or_else(|| (!self.state.presets.is_empty()).then_some(0));
        if let Some(index) = index {
            // Not something to announce: the user asked to look at a lane, not for a preset.
            let armed = std::mem::replace(&mut self.notifications_armed, false);
            self.select_preset(index);
            self.notifications_armed = armed;
        }
        // Published whether or not a preset was loaded: with none to load, or one that failed to,
        // the lane runs what it was seeded with above rather than what its snapshot last held.
        self.sync_params_from_state();
        self.note_presets();
    }

    /// The same controls, mapped onto the microphone chain.
    ///
    /// Both snapshots are published every time, whichever lanes the engine is running: they are
    /// state, so the audio thread always reads a current one and attaching a lane needs no
    /// handshake.
    ///
    /// **Who owns what.** Three controls mean the same thing on a voice as on music and are
    /// carried straight across: the power switch, the ten-band equalizer — the one thing the two
    /// chains genuinely share — and the output gain, which becomes the chain's makeup. The four
    /// stage switches come from [`UiState`] too, and a voice preset is what moves them.
    ///
    /// Everything else — the high-pass corner and order, and the gate, compressor and de-esser
    /// numbers — belongs to the **preset** and is deliberately not touched here. There is no
    /// control for any of it, which is the point: the voice set is navigated by preset, so a
    /// mapping that overwrote a preset's high-pass with a constant would undo the thing the preset
    /// was for. It did, until a test caught it.
    ///
    /// With no preset selected the chain runs on `InputDspParams::default()` — an 80 Hz
    /// second-order high-pass and every dynamics stage off. The high-pass is the only stage right
    /// for every microphone regardless of voicing; nothing else should start working on someone's
    /// voice before they have chosen it.
    ///
    /// What this mapping does *not* carry: the five effect sliders, the balance and the volume
    /// leveller, none of which has a counterpart in a voice chain. They are inert while a
    /// microphone is selected, and the interface says so.
    fn sync_input_params_from_state(&mut self) {
        self.input_params.eq_on = self.state.eq_on;
        self.input_params.set_bands(&self.state.eq_bands);
        self.input_params.filter_q = self.state.filter_q;
        self.input_params.makeup_db = self.state.master_gain_db;

        self.input_params.rnnoise = self.state.denoise_on;
        self.input_params.gate_on = self.state.gate_on;
        self.input_params.compressor_on = self.state.compressor_on;
        self.input_params.deesser_on = self.state.deesser_on;
    }

    /// Act on the `--output` and `--input` that arrived before the device list did.
    ///
    /// Taken rather than retried: a name that is not in the list *now that there is one* is a name
    /// that is not a device, and holding it for the next list would mean a typo at login quietly
    /// changing the device half a minute later when something unrelated is plugged in. A name is
    /// resolved exactly as it would have been had the list been there when it arrived
    /// ([`crate::commands::resolve_device`]), a device of the other lane refused as it would have
    /// been — and a preset picked for the lane in the meantime is kept rather than replaced by the
    /// one the device remembers, since with the list there it would have been picked after the
    /// device.
    /// The same goes for the edit direction: holding a name made its lane the edit direction, and
    /// if the window is on the other lane by now, something later — `--edit`, the window, a device
    /// that was listed — chose that, and it stays chosen.
    pub(crate) fn apply_pending_device(&mut self) {
        use crate::commands::{Resolved, resolve_device};
        let pending = std::mem::take(&mut self.pending_devices);
        let settled_edit = pending
            .last()
            .is_some_and(|last| last.lane != self.state.direction)
            .then_some(self.state.direction);
        for PendingDevice {
            lane,
            name: wanted,
            preset,
        } in pending
        {
            // The invoking process has long since exited, so there is nobody left to return a
            // status to. The log is the only place anything here can be said.
            match resolve_device(&self.state.devices, &wanted, lane) {
                Resolved::Found(index) => self.select_device_keeping(index, lane, preset),
                Resolved::OtherDirection(_) => {
                    let what = match lane {
                        DeviceDirection::Output => "a microphone, not a playback device",
                        DeviceDirection::Input => "a playback device, not a microphone",
                    };
                    log::warn!("{wanted:?} is {what}; --{} did nothing", lane.key());
                }
                Resolved::NotFound => log::warn!(
                    "no audio device is called {wanted:?}; --{} did nothing",
                    lane.key()
                ),
            }
        }
        if let Some(edit) = settled_edit {
            self.set_edit_direction(edit);
        }
        self.save_settings_if_dirty();
    }

    /// What the audio thread last said about the lane the window is editing — the negotiated
    /// format, and how the ring between that lane's two nodes is coping.
    #[must_use]
    pub const fn audio_status(&self) -> &crossfx_core::AudioStatus {
        self.audio_status_for(self.state.direction)
    }

    /// What the audio thread last said about one lane.
    #[must_use]
    pub const fn audio_status_for(&self, direction: DeviceDirection) -> &crossfx_core::AudioStatus {
        &self.audio_status[lane_index(direction)]
    }

    /// The `node.name` a lane is attached to, as the engine last reported it; `None` while the
    /// lane has no nodes — detached, reconnecting, or not attached yet.
    #[must_use]
    pub fn attached(&self, direction: DeviceDirection) -> Option<&str> {
        self.attached[lane_index(direction)].as_deref()
    }

    /// Whether a device list has ever arrived.
    #[must_use]
    pub const fn has_seen_devices(&self) -> bool {
        self.devices_seen
    }

    /// Select this device for `lane` as soon as a device list exists.
    ///
    /// Used by `--output` and `--input` when they run before enumeration has finished, which is
    /// what anything started at login does. One pending name per lane, not a queue: a second
    /// `--output` supersedes the first exactly as a second one would if both had arrived after the
    /// list, and leaves a pending `--input` alone. So does anything else that settles the lane's
    /// device in the meantime — `off`, a device that is in the list — through
    /// [`App::cancel_pending_device`].
    ///
    /// A preset picked for `lane` while the name waits — the `--preset` on the same line, a later
    /// one, the window's picker — is held with it, and the device keeps that preset when it is
    /// selected instead of bringing back the one it remembers.
    pub fn select_device_when_listed(&mut self, name: &str, lane: DeviceDirection) {
        self.cancel_pending_device(lane);
        self.pending_devices.push(PendingDevice {
            lane,
            name: name.to_owned(),
            preset: None,
        });
    }

    /// Forget the device `lane` was waiting for, so the list's arrival does not select it after
    /// something later on the command line — `off`, `--next-*`, a device already listed — has
    /// settled what the lane should be.
    pub fn cancel_pending_device(&mut self, lane: DeviceDirection) {
        self.pending_devices.retain(|pending| pending.lane != lane);
    }

    /// Whether `lane` is waiting for the device list to select a device, and which name.
    #[must_use]
    pub fn pending_device(&self, lane: DeviceDirection) -> Option<&str> {
        self.pending_devices
            .iter()
            .find(|pending| pending.lane == lane)
            .map(|pending| pending.name.as_str())
    }

    /// After an explicit preset pick: if the edit direction's device is still waiting for the
    /// list, the pick goes with it (see [`PendingDevice::preset`]).
    fn hold_picked_preset(&mut self) {
        let lane = self.state.direction;
        let picked = self.state.preset().map(|p| p.name.clone());
        if let Some(pending) = self
            .pending_devices
            .iter_mut()
            .find(|pending| pending.lane == lane)
        {
            pending.preset = picked;
        }
    }

    /// The preset a lane has selected — its name and whether it carries unsaved changes —
    /// whichever lane the window is editing. For `--status`, which reports both.
    ///
    /// The edit direction's is what the window shows; the other lane's is in that lane's own
    /// stored controls, as the window last left it. Only an app that has never shown the lane —
    /// one built by [`App::headless_for_tests`], since start-up enters both — has none to read,
    /// and answers with the name the settings file remembers for it.
    #[must_use]
    pub fn lane_preset(&self, lane: DeviceDirection) -> Option<(&str, bool)> {
        if lane == self.state.direction {
            return self.state.preset().map(|p| (p.name.as_str(), p.modified));
        }
        if let Some(controls) = &self.lane_controls[lane_index(lane)] {
            return controls
                .selected_preset
                .and_then(|i| controls.presets.get(i))
                .map(|p| (p.name.as_str(), p.modified));
        }
        let saved = self.settings.preset_for_direction(lane);
        (!saved.is_empty()).then_some((saved, false))
    }

    /// `lane`'s preset list as its picker lists it — factory presets first, each with its
    /// unsaved-changes marker — whichever lane the window is editing. For `--status`, which lists
    /// both (the original's `printStatus` lists the one it has, `FxController.cpp:616-636`).
    ///
    /// The edit direction's is the window's own list. The other lane's is read from its store, as
    /// the window would list it on switching over, with the unsaved changes of the selected
    /// preset that the lane's stored controls still hold.
    #[must_use]
    pub fn lane_preset_list(&self, lane: DeviceDirection) -> Vec<PresetEntry> {
        if lane == self.state.direction {
            return self.state.presets.clone();
        }
        let selected = self.lane_preset(lane);
        self.store(lane)
            .entries()
            .iter()
            .map(|entry| PresetEntry {
                name: entry.name.clone(),
                factory: entry.source == crossfx_preset::PresetSource::Factory,
                modified: entry.modified
                    || selected.is_some_and(|(name, modified)| modified && name == entry.name),
            })
            .collect()
    }

    /// Whether `lane`'s preset list has one called `name` — the `.fac` store for the speakers,
    /// the voice store, the user's own voice presets included, for the microphone — whichever
    /// lane the window is showing.
    #[must_use]
    pub fn lane_has_preset(&self, lane: DeviceDirection, name: &str) -> bool {
        self.store(lane).entries().iter().any(|e| e.name == name)
    }

    /// Pin the microphone's noise suppression, or hand it back to the voice preset — the Settings
    /// pane's choice, from the command line. Saved and published at once, whichever lane the
    /// window is editing; an open pane picks it up in [`App::refresh_settings_state`].
    pub fn set_noise_suppression(&mut self, choice: crossfx_core::NoiseSuppressionOverride) {
        if self.settings.noise_suppression == choice {
            return;
        }
        self.settings.noise_suppression = choice;
        self.microphone_setting_changed();
    }

    /// Pretend a device list has arrived, so a name that is not in `state.devices` is refused
    /// rather than held — the command-line tests' way past the login race.
    #[doc(hidden)]
    pub fn mark_devices_seen_for_tests(&mut self) {
        self.devices_seen = true;
    }

    /// Point a headless app at these preset directories and these voice presets, and show the
    /// edit direction's list — the command-line tests' way to a preset list without the user's.
    ///
    /// The voices are written as the factory set into `VoiceFactory/` under `user_dir`, and the
    /// user's voice presets go to `Input/` under it, the layout the real stores use.
    #[doc(hidden)]
    pub fn use_presets_for_tests(
        &mut self,
        factory_dirs: Vec<PathBuf>,
        user_dir: PathBuf,
        voices: Vec<InputPreset>,
    ) {
        self.presets = PresetStore::with_dirs(factory_dirs, user_dir.clone());
        self.presets.rescan();
        self.voice_presets = voice_store_for_tests(
            &voices,
            &user_dir.join("VoiceFactory"),
            user_dir.join("Input"),
        );
        self.refresh_preset_list();
        self.state.selected_preset = None;
        self.note_presets();
        self.app_presets_changed();
    }

    /// The microphone snapshot currently published, for tests and for `--status`.
    #[must_use]
    pub const fn input_params(&self) -> &InputDspParams {
        &self.input_params
    }

    /// The voice chain the audio thread was last told to run, by the name the preset gave it.
    #[must_use]
    pub fn input_chain(&self) -> &str {
        &self.input_chain
    }

    /// The snapshot currently published, for tests and for the CLI's `--status`.
    #[must_use]
    pub const fn params(&self) -> &DspParams {
        &self.params
    }

    /// An app with no audio engine and no preset directory — the shape the controller tests and
    /// the command-line tests both need — with 1.0's "Microphone processing" ticked
    /// ([`Settings::windows_microphone`]), as a 1.0 user who used the microphone has it; it
    /// decides nothing since 1.1.0, and the tests of the default turn it off.
    ///
    /// Kept out of `cfg(test)` so sibling modules can use it; it is harmless in a release build
    /// and costs one unused function.
    #[doc(hidden)]
    #[must_use]
    pub fn headless_for_tests() -> Self {
        let mut app = Self {
            state: UiState::default(),
            params: DspParams::default(),
            input_params: unvoiced_input_params(),
            input_voicing: PresetVoicing::of(&unvoiced_input_params()),
            echo_cancel_detail: String::new(),
            pc_sound_detail: String::new(),
            echo_cancel_stats: None,
            real_output: None,
            microphone_facts: None,
            input_device_facts: Vec::new(),
            device_effects: crossfx_core::enhancers::DeviceEffects::default(),
            cable_naming: cable_names::CableNaming::for_tests(),
            device_notices: device_notices::DeviceNotices::for_tests(),
            input_chain: crossfx_preset::input::DEFAULT_CHAIN.to_owned(),
            voice_presets: InputPresetStore::with_dirs(
                Vec::new(),
                std::env::temp_dir().join("crossfx-test").join("Input"),
            ),
            devices_seen: false,
            audio_status: [crossfx_core::AudioStatus::default(); 2],
            attached: [None, None],
            attachment_heard: [false, false],
            requested_device: [None, None],
            output_picks: VecDeque::new(),
            preset_device: [None, None],
            volume_save_due: None,
            autosave_due: None,
            solo: None,
            pending_devices: Vec::new(),
            settings: Settings {
                windows_microphone: true,
                ..Settings::default()
            },
            presets: PresetStore::with_dirs(Vec::new(), std::env::temp_dir().join("crossfx-test")),
            loaded_preset: None,
            loaded_voice: None,
            engine: None,
            assets: AssetCache::new(),
            settings_dirty: false,
            persist: false,
            #[cfg(test)]
            settings_file: None,
            refused_saves: Vec::new(),
            alerts: alerts::Alerts::default(),
            notice_up: None,
            export_dir: std::env::temp_dir().join("crossfx-test-export"),
            announced_device: [None, None],
            notifier: Notifier::new(true),
            notifications_armed: true,
            tray_tip_shown: false,
            lane_controls: [None, None],
            events: Vec::new(),
            published: Published::default(),
            tray_stale: false,
            calibration: None,
            output_calibration: None,
            headphone_list: None,
            calibration_place: None,
            calibration_sound_state: (false, false, false, None),
            priority_sent: [None, None],
            sleeping: false,
            apps: per_app::AppPresets::default(),
            window_shown: false,
            window_minimised: false,
            window_focused: false,
            wizard_holds_microphone: false,
            microphone_held: false,
            input_meters_watched: false,
            input_meters_asked: false,
            in_lane_depth: 0,
            mcp_internal: false,
            wireplumber: wireplumber::WirePlumberHost::none(),
            cable_missing: false,
            read_cable_missing: || false,
            browser: speed::BrowserLink::default(),
            governor: crate::mcp::governor::McpGovernor::default(),
            hotkeys: hotkeys::HotkeyLink::default(),
            help_tools: updates::HelpTools::default(),
            params_sent_reverb: crossfx_core::ModeReverb::Off,
            audio_mode: None,
            audio_input: None,
            apo_input_setup: false,
            apo_input_completion: false,
            no_mode_due: None,
            driver: driver::DriverSurface::default(),
            driver_setup: driver_setup::DriverTools::new(false),
            apo_status: None,
            apo_microphone: None,
            wake_capture_task: apo::wake_capture_for(false),
            apo_record: apo::ApoRecordInfo::default(),
            read_apo_record: apo::no_apo_record,
            run_apo_helper: apo::run_helper_for(false),
            apo_helper: None,
            apo_spawn: apo::spawn_apo_helper,
            apo_run: None,
            apo_busy: false,
            apo_completion_pending: false,
            users_microphone: None,
            microphone_on_cable: false,
            microphone_run: None,
            effect_setup: effect_setup::EffectSetups::new(false),
            apo_calls_notified: false,
            mode_record: mode_record::ModeRecordWriter::new(false),
        };
        // The guard's log of N11 (restarted_after_a_crash) in a folder of the tests, never the
        // user's %LOCALAPPDATA%\CrossFX (wave 5 fix round 1, pb13).
        #[cfg(windows)]
        {
            app.driver.local_dir_for_tests = Some(std::env::temp_dir().join("crossfx-test-local"));
        }
        app.start_the_stream_here();
        app
    }

    /// logind's `PrepareForSleep` (U13, [`crate::sleep`]): `true` as the system goes to sleep,
    /// `false` once it has resumed.
    ///
    /// The engine is told ([`UiToAudio::SystemSleeping`]), and does the rest: going to sleep it
    /// silences both lanes and every application's route after their chains, so that the last
    /// buffers before the suspend never reach the speakers as a burst, and waits out the devices
    /// coming back rather than choose among them as they do; resumed, it clears every chain's
    /// filters and hears each lane again once its device is back, so the first sound after the
    /// resume is the chain starting clean, not the tail of what was playing before. The app clears
    /// both lanes' filters on the resume as well, which changes nothing that the engine's own
    /// clearing does not. The original mutes and unmutes the same way
    /// (`FxController.cpp:2145-2159`) and, as here, never holds the suspend up with an inhibitor
    /// (its PR #533).
    ///
    /// The silence is the engine's alone, never the snapshots' `mute`: the engine gives up on a
    /// sleep that no `false` follows once the system has been awake for a minute, and a mute of
    /// the app's own would outlast that and keep CrossFX silent for the rest of the session — a
    /// logind restarted between its two signals, with the watcher's connection still up.
    ///
    /// The same word twice is said once: logind repeats nothing, but a watcher whose connection
    /// drops while the system sleeps says `false` for it ([`crate::sleep::SleepWatch`]).
    pub fn system_sleeping(&mut self, sleeping: bool) {
        if sleeping == self.sleeping {
            return;
        }
        if sleeping {
            // A test sound or measurement in flight stops before the engine sleeps.
            self.interrupt_output_calibration();
        }
        self.sleeping = sleeping;
        log::info!(
            "{}",
            if sleeping {
                "the system is going to sleep: the engine silences both lanes"
            } else {
                "the system has resumed: clearing both lanes' filters"
            }
        );
        self.send(UiToAudio::SystemSleeping(sleeping));
        if !sleeping {
            // The time asleep is no time the engine had to find the APO in.
            self.wait_for_the_mode_anew(Instant::now());
            if let Some(engine) = &self.engine {
                for direction in DeviceDirection::ALL {
                    engine.send_event(direction, DspEvent::ResetFilterState);
                }
            }
        }
    }

    /// Whether the system is asleep as far as the controller knows ([`App::system_sleeping`]).
    #[must_use]
    pub const fn is_system_sleeping(&self) -> bool {
        self.sleeping
    }

    /// Persist settings and stash unsaved preset edits. Called on the way out.
    ///
    /// Each lane's unsaved edits are stashed whichever lane the window is editing, read from that
    /// lane's own controls and filed in that lane's own store — the speakers' as a `.fac` autosave,
    /// the microphone's as a voice one under `Input/AutoSave/` — so a restart brings them back as a
    /// preset switch would.
    pub fn shutdown(&mut self) {
        // A wizard left open lets go of the microphone before the engine goes.
        self.cancel_calibration();
        for lane in DeviceDirection::ALL {
            if let Some(preset) = self.unsaved_lane_preset(lane) {
                self.autosave_lane_preset(&preset);
            }
        }
        if self.persist
            && let Err(err) = self.settings.save()
        {
            log::warn!("could not save settings on exit: {err}");
        }
        // The paper record once more, with the mode effective until the stop (rev 3 §4.3).
        self.note_mode_record();
        self.mode_record.flush();
        self.save_app_rules_on_exit();
        if let Some(engine) = self.engine.take() {
            engine.shutdown();
        }
    }
}

// =============================================================================================
// Events: what changed, said where it changed (0.4.0 design §10)
// =============================================================================================

impl App {
    /// Everything that changed since the last call, in the order it changed. The runtime drains
    /// this once a tick and hands the same events to the `--watch` streams, the D-Bus service and
    /// the tray ([`crate::events::fan_out`]).
    pub fn drain_events(&mut self) -> Vec<AppEvent> {
        std::mem::take(&mut self.events)
    }

    /// Whether the tray has to be redrawn for something no event names — the theme, Always On
    /// Top, the language, a preset list that changed under its selection, sound starting or
    /// stopping on the shown lane — and forget it. An event that touches the tray
    /// ([`AppEvent::touches_tray`]) is the other reason.
    pub fn take_tray_refresh(&mut self) -> bool {
        // Both, always: the trouble line's own record is brought up to date either way (pb7).
        let trouble = self.tray_trouble_changed();
        std::mem::take(&mut self.tray_stale) || trouble
    }

    /// Open `url` in the user's browser; a notice says so when there is none to open it in.
    fn open_link(&mut self, url: &str) -> bool {
        let opened = crate::platform::open_url(url);
        if let Err(err) = &opened {
            log::warn!("could not open {url}: {err}");
            self.raise_notice(tr("Could not open the link"));
        }
        opened.is_ok()
    }

    /// Settings > Help > Third-party notices: show the folder that holds the licences of what
    /// CrossFX is made of, and of the FxSound driver where the installer carried it. A folder that
    /// cannot be shown is told, with where it is; a copy that was not installed with them — a
    /// build in a source tree — says so.
    fn show_third_party_notices(&mut self) {
        let Some(dir) = crate::platform::notices_dir() else {
            log::warn!("no third-party notices are installed beside this copy of CrossFX");
            self.raise_notice(tr(
                "No third-party notices are installed with this copy of CrossFX",
            ));
            return;
        };
        if let Err(err) = crate::platform::open_folder(&dir) {
            log::warn!("could not open {}: {err}", dir.display());
            self.raise_notice(tr_args(
                "The third-party notices are in %s",
                &[&dir.display().to_string()],
            ));
        }
    }

    /// A save of the file at `path` failed with `err`. One refused because the file, held through
    /// the load, is not one CrossFX can write its changes into
    /// ([`crossfx_core::held::merge_if_unread`]) is told to the user, once a run: no save of it
    /// goes through before a load reads it again, so the session's changes are not kept. A
    /// save refused while the file is still held is not: the start-up notice said so already.
    pub(crate) fn save_failed(&mut self, path: &Path, err: &std::io::Error) {
        if err.kind() == std::io::ErrorKind::InvalidData
            && crossfx_core::held::is_left_unread(path)
            && !self.refused_saves.iter().any(|known| known == path)
        {
            self.refused_saves.push(path.to_path_buf());
            let name = shown_name(path);
            self.raise_about_a_file(Words::new(move || {
                tr_args(
                    "Your changes are not saved: CrossFX cannot read %s",
                    &[&name],
                )
            }));
        }
    }

    /// Put up a notice in the window and tell the stream: the one way the application raises
    /// one. The same text raised twice is two notices, each with its own four seconds.
    ///
    /// A finished text goes when the language changes; [`Words::new`] follows it.
    pub fn raise_notice(&mut self, words: impl Into<Words>) {
        let message = self.put_up(words);
        self.events.push(AppEvent::Notice { message });
    }

    /// Keep what the calibration wizard applied — the voice preset it wrote, the microphone and
    /// what it measured there — in the settings file, and say so (0.4.0 design §8). A record
    /// with a measurement that is not a number is not one, and changes nothing.
    pub fn record_calibration(&mut self, record: CalibrationRecord) {
        let measured = [
            record.noise_floor_db,
            record.speech_rms_db,
            record.speech_peak_db,
            record.clipped_ratio,
        ];
        if !measured.iter().all(|value| value.is_finite()) {
            log::warn!("a calibration that measured something other than a number was dropped");
            return;
        }
        let record = CalibrationRecord {
            clipped_ratio: record.clipped_ratio.clamp(0.0, 1.0),
            ..record
        };
        self.settings.calibration = Some(record.clone());
        self.persist_settings();
        self.events.push(AppEvent::Calibrated(record));
    }

    /// What a lane's audio is doing, as `audio_state` reports it: nothing at all without an
    /// engine, processing while its last status said so, idle otherwise.
    #[must_use]
    pub const fn lane_state(&self, direction: DeviceDirection) -> LaneState {
        if !self.has_audio() {
            return LaneState::Unavailable;
        }
        let active = match direction {
            DeviceDirection::Output => self.state.output_active,
            DeviceDirection::Input => self.state.input_active,
        };
        if active {
            LaneState::Processing
        } else {
            LaneState::Idle
        }
    }

    /// The audio thread's reason the echo canceller is not running, or empty.
    #[must_use]
    pub fn echo_cancel_detail(&self) -> &str {
        &self.echo_cancel_detail
    }

    /// Why the PC's sound is not mixed into the microphone while asked for, or empty.
    #[must_use]
    pub fn pc_sound_detail(&self) -> &str {
        &self.pc_sound_detail
    }

    /// What the running echo canceller last reported finding, while it runs.
    #[must_use]
    pub fn echo_cancel_stats(&self) -> Option<&crossfx_core::messages::EchoCancelStats> {
        self.echo_cancel_stats.as_ref()
    }

    /// Changes the stream has not been told about — empty whenever every mutation said what it
    /// changed. For the tests, which run it after every step as their oracle.
    #[doc(hidden)]
    #[must_use]
    pub fn unsaid_changes(&self) -> Vec<AppEvent> {
        self.published.unsaid(self)
    }

    /// Make the controller as it is now what the stream starts from, with nothing queued.
    fn start_the_stream_here(&mut self) {
        self.published = Published::of(self);
        self.events.clear();
        self.speed_stream_starts_here();
        self.tray_stale = false;
    }

    /// Hold the thing `check` reads against what the stream last said about it, and queue the
    /// event that says it changed, if it did.
    fn note(&mut self, check: impl FnOnce(&mut Published, &Self) -> Option<AppEvent>) {
        // Out of `self` for the call, so that the check can read the whole controller.
        let mut published = std::mem::take(&mut self.published);
        let event = check(&mut published, self);
        self.published = published;
        self.events.extend(event);
    }

    fn note_power(&mut self) {
        self.note(|published, app| published.power(app.state.power));
    }

    fn note_direction(&mut self) {
        self.note(|published, app| published.direction(app.state.direction));
    }

    /// Both lanes' presets: wherever a list, a selection or an unsaved-changes marker moves.
    /// Both, because acting on the lane off screen (Reset Presets) goes through the same paths.
    fn note_presets(&mut self) {
        for direction in DeviceDirection::ALL {
            self.note(|published, app| published.preset(direction, app.lane_preset(direction)));
        }
    }

    /// Both lanes' devices: wherever a selection is set or the list under it changes.
    fn note_lane_devices(&mut self) {
        for direction in DeviceDirection::ALL {
            self.note(|published, app| {
                published.device(direction, app.state.device_for(direction))
            });
        }
    }

    fn note_device_list(&mut self) {
        self.note(|published, app| published.devices(&app.state.devices));
    }

    fn note_audio(&mut self, direction: DeviceDirection) {
        self.note(|published, app| {
            published.audio(
                direction,
                app.lane_state(direction),
                app.audio_status_for(direction),
            )
        });
    }

    fn note_windows_parity(&mut self) {
        self.note(|published, app| published.windows_parity(app.windows_parity()));
    }

    fn note_echo_cancel(&mut self) {
        self.note(|published, app| {
            published.echo_cancel(
                app.state.echo_cancel_on,
                app.state.echo_cancel_running,
                &app.echo_cancel_detail,
            )
        });
    }

    fn note_pc_sound(&mut self) {
        self.note(|published, app| {
            published.pc_sound_in_mic(
                app.state.pc_sound_on,
                app.state.pc_sound_running,
                &app.pc_sound_detail,
            )
        });
    }
}

/// Whether a window exists right now.
///
/// On Wayland a client cannot unmap and later remap its toplevel through winit
/// (`winit-0.30.13/src/platform_impl/linux/wayland/window/mod.rs:253`, `set_visible` is a no-op),
/// so "hidden to the tray" means *no window at all*: the shell destroys it and keeps the engine,
/// the tray and the control socket running headless until something asks for the window back.
/// This is the shell's record of which of the two states it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowVisibility {
    Shown,
    Hidden,
}

/// Why `--forget-device` (and D-Bus `ForgetDevice`) forgot nothing ([`App::forget_device`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgetRefusal {
    /// PipeWire has not listed the devices yet, so whether the device is connected is not known.
    NotListedYet { name: String },
    /// Neither priority list has a device of that `node.name` or description.
    Unknown { name: String },
    /// Every device of that name is connected, and CrossFX would learn it again at once.
    Connected { name: String },
}

impl std::fmt::Display for ForgetRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotListedYet { name } => write!(
                f,
                "CrossFX has not listed the audio devices yet, so it cannot tell whether {name:?} \
                 is connected; try again in a moment"
            ),
            Self::Unknown { name } => write!(
                f,
                "neither device priority list has a device called {name:?} (--status lists them \
                 under output_device_list and input_device_list)"
            ),
            Self::Connected { name } => write!(
                f,
                "{name:?} is connected, and CrossFX would learn it again at once; unplug it first"
            ),
        }
    }
}

impl std::error::Error for ForgetRefusal {}

/// The name a notice gives the file at `path`: its own, such as `settings.toml`.
fn shown_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The forgetting half of [`App::forget_device`], on `settings` alone: the entries of either lane
/// whose `node.name` is `name`, or, when none has it, whose description is, less those `connected`
/// says are plugged in now. Returns the descriptions forgotten (the `node.name` of an entry that
/// has none), in the lists' order.
///
/// Also what a `--forget-device` does with no CrossFX running
/// ([`crate::commands::forget_in_the_settings_file`]): nothing is attached to any device then, so
/// `connected` is never true there.
///
/// # Errors
///
/// [`ForgetRefusal::Unknown`] or [`ForgetRefusal::Connected`], and `settings` is not changed.
pub fn forget_device_in(
    settings: &mut Settings,
    name: &str,
    connected: impl Fn(&crossfx_core::settings::DeviceConfig) -> bool,
) -> Result<Vec<String>, ForgetRefusal> {
    let named = |by_id: bool| -> Vec<usize> {
        settings
            .device_configs
            .iter()
            .enumerate()
            .filter(|(_, config)| {
                if by_id {
                    config.device_id == name
                } else {
                    config.device_name == name
                }
            })
            .map(|(index, _)| index)
            .collect()
    };
    let mut matches = named(true);
    if matches.is_empty() {
        matches = named(false);
    }
    if matches.is_empty() {
        return Err(ForgetRefusal::Unknown {
            name: name.to_owned(),
        });
    }
    matches.retain(|&index| !connected(&settings.device_configs[index]));
    if matches.is_empty() {
        return Err(ForgetRefusal::Connected {
            name: name.to_owned(),
        });
    }
    let mut forgotten = Vec::with_capacity(matches.len());
    for index in matches.into_iter().rev() {
        let config = settings.device_configs.remove(index);
        forgotten.push(if config.device_name.is_empty() {
            config.device_id
        } else {
            config.device_name
        });
    }
    forgotten.reverse();
    Ok(forgotten)
}

impl App {
    /// The saved "start minimised" preference.
    #[must_use]
    pub const fn settings_run_minimized(&self) -> bool {
        self.settings.run_minimized
    }

    /// Remember whether the window was hidden to the tray, for the next start
    /// (`settings.run_minimized`): `hideMainWindow` writes `true` and `showMainWindow` writes
    /// `false` (`FxController.cpp:911-934`), so CrossFX quit with its window in the tray starts in
    /// the tray (`docs/spec/07-startup-tray.md` §7.1). 0.3.0 read the key and never wrote it
    /// (0.4.0 audit #35).
    ///
    /// The shell says `true` only for a hide into a tray icon that is there. The setting promises
    /// a start with "no window, tray only", and a session with no tray to start in — GNOME without
    /// its AppIndicator extension — would start CrossFX with nothing on screen at all.
    pub fn remember_window_hidden(&mut self, hidden: bool) {
        if self.settings.run_minimized != hidden {
            self.settings.run_minimized = hidden;
            self.persist_settings();
        }
    }

    /// A fresh mirror of the model for the tray to draw its menu and tooltip from: both lanes,
    /// each with its presets and its device (0.4.0 design §1.4).
    #[must_use]
    pub fn tray_state(&self) -> crate::tray::TrayState {
        // A hidden microphone reaches the tray as nothing at all: no microphone in the list, no
        // voice presets, no lane — so no submenu of it and no line of it in the tooltip.
        let hidden = self.microphone_hidden();
        let shown: Vec<usize> = (0..self.state.devices.len())
            .filter(|&at| !hidden || self.state.devices[at].direction == DeviceDirection::Output)
            .collect();
        let mut output = self.tray_lane(DeviceDirection::Output);
        output.device = output
            .device
            .and_then(|at| shown.iter().position(|&kept| kept == at));
        let input = if hidden {
            crate::tray::TrayLane::default()
        } else {
            self.tray_lane(DeviceDirection::Input)
        };
        crate::tray::TrayState {
            power: self.state.power,
            // As `--status`'s `audio`: the shown lane's non-silent buffers, which the window's
            // logo and the visualizer read too: the original's one `audio_process_on_` drives all
            // of them (`docs/spec/05-controller-model.md`). Not the lane's `audio_state`, which
            // stays `processing` while a paused stream keeps the device running on silence.
            processing: self.sound_is_processed(),
            theme: self.state.theme,
            theme_preset: self.state.theme_preset,
            output,
            input,
            devices: shown
                .into_iter()
                .map(|at| {
                    let d = &self.state.devices[at];
                    crate::tray::TrayDevice {
                        name: d.description.clone(),
                        node_name: d.name.clone(),
                        direction: d.direction,
                    }
                })
                .collect(),
            language: i18n::current(),
            windows_parity: self.windows_parity(),
            microphone_hidden: hidden,
            microphone_needs_cable: self.cable_missing && !self.capture_microphone_pickable(),
            speed: self.tray_speed(),
            trouble: self.tray_trouble(),
            // Whichever lane the window edits: the rule's preset heard with its application
            // (item 3.6, design S §6); a hand pick over it is a plain label.
            rule_app: match (self.app_rule_in_force(), self.app_rule_override()) {
                (Some(key), None) => {
                    let rule = self.app_rule_preset();
                    let heard = self
                        .lane_preset(DeviceDirection::Output)
                        .map(|(name, _)| name);
                    (rule.is_some() && rule == heard).then(|| key.display().to_owned())
                }
                _ => None,
            },
        }
    }

    /// One lane as the tray draws it: the lane's presets as its picker lists them, whichever lane
    /// the window is editing, and its device — an index into the same list the tray's devices are.
    fn tray_lane(&self, lane: DeviceDirection) -> crate::tray::TrayLane {
        let presets = self.lane_preset_list(lane);
        let selected_preset = if lane == self.state.direction {
            self.state.selected_preset
        } else {
            self.lane_preset(lane)
                .and_then(|(name, _)| presets.iter().position(|p| p.name == name))
        };
        crate::tray::TrayLane {
            presets: presets
                .into_iter()
                .map(|p| crate::tray::TrayPreset {
                    name: p.name,
                    factory: p.factory,
                    modified: p.modified,
                })
                .collect(),
            selected_preset,
            device: self.state.selection(lane),
            unlisted: self.state.unlisted(lane).map(str::to_owned),
        }
    }

    /// Act on a tray menu choice.
    ///
    /// The window-level items (`Open`, `ToggleWindow`, `Exit`) never reach here — the shell deals
    /// with those, because only it owns a viewport.
    pub fn handle_tray(&mut self, command: crate::tray::TrayCommand) {
        use crate::tray::TrayCommand;
        // A menu drawn before the microphone was hidden still has its rows.
        if self.state.microphone_hidden
            && let TrayCommand::SelectPreset { direction, .. }
            | TrayCommand::SelectDevice { direction, .. }
            | TrayCommand::Detach(direction) = &command
            && *direction == DeviceDirection::Input
        {
            log::info!("the microphone is hidden; the tray's pick for it did nothing");
            return;
        }
        match command {
            TrayCommand::SetPower(on) => {
                if on != self.state.power {
                    self.handle(&[UiAction::TogglePower]);
                }
            }
            TrayCommand::SelectPreset { direction, name } => {
                self.select_lane_preset(direction, &name);
            }
            // A pick in the tray is the later word on its lane, as a later command line's is: a
            // `--output` still waiting for the device list must not take the lane back when the
            // list comes.
            //
            // The device is found again by name in the list as it is now, not by the row the
            // menu was drawn with: a list that changed in between would have the row point at
            // another device, perhaps of the other lane. One that has gone does nothing.
            TrayCommand::SelectDevice {
                direction,
                node_name,
            } => {
                let Some(index) = self
                    .state
                    .devices
                    .iter()
                    .position(|d| d.direction == direction && d.name == node_name)
                else {
                    log::info!("{node_name} is no longer listed; the tray's pick did nothing");
                    return;
                };
                self.cancel_pending_device(direction);
                self.handle(&[UiAction::select(direction, index)]);
            }
            TrayCommand::Detach(direction) => {
                self.cancel_pending_device(direction);
                self.handle(&[UiAction::detach(direction)]);
            }
            TrayCommand::SetTheme(theme) => {
                // Rows are hidden while a custom preset colours the window, but a stale row (or
                // a client holding one) can still arrive: make the pick visible by returning to
                // the Default preset, then apply the mode if it differs.
                if !self.palette().preset().is_default() {
                    self.settings.theme_preset = ThemePreset::Default;
                    self.state.theme_preset = ThemePreset::Default;
                    self.state.snow_animation = self.settings.snow_active();
                    self.state.garland_animation = self.settings.garland_active();
                    self.assets.clear();
                    self.tray_stale = true;
                    self.persist_settings();
                }
                if theme != self.state.theme {
                    self.handle(&[UiAction::ToggleTheme]);
                }
            }
            TrayCommand::OpenSettings => self.handle(&[UiAction::OpenSettings]),
            TrayCommand::SetSpeedMode(mode) => self.handle(&[UiAction::SetSpeedMode(mode)]),
            TrayCommand::SetSpeedRate(mode, hundredths) => self.handle(&[UiAction::SetSpeedRate(
                mode,
                crossfx_ui::speed::from_hundredths(hundredths),
            )]),
            // The shell asks for this itself, to show the window when it fails.
            TrayCommand::InstallBrowserScript => {
                self.install_browser_script_or_say();
            }
            // The same.
            TrayCommand::GetVbCable => {
                self.open_vb_cable_page();
            }
            // Handled by the shell.
            TrayCommand::ToggleWindow | TrayCommand::Open | TrayCommand::Exit => {}
        }
    }

    /// Select `lane`'s preset called `name`, whichever lane the window is editing, and leave the
    /// window on the lane it was showing — the tray's two preset submenus. Picked as the window's
    /// list picks one, toast and all; a name the lane does not have (the list changed after the
    /// menu was drawn) does nothing.
    fn select_lane_preset(&mut self, lane: DeviceDirection, name: &str) {
        let edit = self.state.direction;
        self.show_lane(lane);
        if let Some(at) = self.state.presets.iter().position(|p| p.name == name) {
            self.handle(&[UiAction::SelectPreset(at)]);
        }
        self.show_lane(edit);
    }
}

impl App {
    /// `FxController::getMaxUserPresets()`: the setting, clamped to 10..=1000
    /// ([`crossfx_core::settings::USER_PRESET_LIMITS`]). The original reads anything outside
    /// 10..=120 as 120 (`FxController.cpp:194-198`), so asking for 500 got 120 (0.4.0 audit #20).
    #[must_use]
    pub fn max_user_presets(&self) -> usize {
        let limits = crossfx_core::settings::USER_PRESET_LIMITS;
        self.settings
            .max_user_presets
            .clamp(*limits.start(), *limits.end()) as usize
    }

    /// Whether `command` may run on the edit direction's presets now, and if not, why: the one
    /// rule behind the hamburger menu's items ([`App::preset_menu`]) and the preset options of the
    /// command line, the control socket and D-Bus (`commands::run`).
    ///
    /// The menu's own predicates (`FxMainWindow.cpp:536-543`) and the original's command line
    /// (`FxController.cpp:377-448`) agree on all of it but the power switch: the menu greys every
    /// preset item out while the power is off and the original's command line ignores them. Here
    /// the power stands in the way of neither, the menu, the window's preset list and the tray
    /// included (0.4.0 audit R7). A new or renamed preset's name is checked last, so a refusal
    /// about the name ([`Refusal::is_about_the_name`]) means everything else would allow it.
    ///
    /// # Errors
    ///
    /// The [`Refusal`] that stands in the way.
    pub fn preset_command_allowed(&self, command: &PresetCommand) -> Result<(), Refusal> {
        let selected = || self.state.preset().ok_or(Refusal::NoPresetSelected);
        match command {
            PresetCommand::Select(name) => {
                if self.state.presets.iter().any(|p| p.name == *name) {
                    return Ok(());
                }
                let lane = self.state.direction;
                Err(Refusal::UnknownPreset {
                    lane,
                    name: name.clone(),
                    other_lane_has_it: self.lane_has_preset(lane.other(), name),
                })
            }
            // A clean preset is saved as a copy (0.4.0 audit #17): the original offers Save New
            // Preset only with unsaved changes (`FxMainWindow.cpp:535`,
            // `FxController.cpp:405-411`), so copying a factory preset meant moving a slider and
            // moving it back first. At «Как в оригинальном FxSound LLC» = Interface and above it is
            // the original's again.
            PresetCommand::SaveAs(name) => {
                let preset = selected()?;
                if !preset.modified && self.windows_parity().interface() {
                    return Err(Refusal::NothingToSaveAsNew {
                        preset: preset.name.clone(),
                    });
                }
                let max = self.max_user_presets();
                if self.user_preset_count() >= max {
                    return Err(Refusal::LimitReached { max });
                }
                self.new_name_allowed(name)
            }
            PresetCommand::Overwrite => {
                let preset = selected()?;
                if preset.factory {
                    return Err(Refusal::FactoryOverwrite {
                        preset: preset.name.clone(),
                    });
                }
                if !preset.modified {
                    return Err(Refusal::NothingToSave {
                        preset: preset.name.clone(),
                    });
                }
                self.own_preset_not_due(&preset.name)
            }
            PresetCommand::Undo => {
                let preset = selected()?;
                if preset.modified {
                    Ok(())
                } else {
                    Err(Refusal::NothingToUndo {
                        preset: preset.name.clone(),
                    })
                }
            }
            PresetCommand::Rename(name) => {
                let preset = selected()?;
                if preset.factory {
                    return Err(Refusal::FactoryRename {
                        preset: preset.name.clone(),
                    });
                }
                if preset.modified {
                    return Err(Refusal::UnsavedChanges {
                        preset: preset.name.clone(),
                    });
                }
                self.rename_allowed(&preset.name, name)
            }
            PresetCommand::Delete => {
                let preset = selected()?;
                if preset.factory {
                    Err(Refusal::FactoryDelete {
                        preset: preset.name.clone(),
                    })
                } else {
                    Ok(())
                }
            }
            PresetCommand::Next | PresetCommand::Previous => Ok(()),
        }
    }

    /// Whether a new preset may be called `name` ([`preset_name_available`]), as the name it
    /// would be saved under ([`crossfx_preset::new_preset_name`]).
    fn new_name_allowed(&self, name: &str) -> Result<(), Refusal> {
        let name = crossfx_preset::new_preset_name(name);
        if name.is_empty() {
            Err(Refusal::EmptyName)
        } else if self.is_preset_name_available(&name) {
            Ok(())
        } else {
            Err(Refusal::NameTaken { name })
        }
    }

    /// Whether the preset `old` may be renamed `name`: as [`App::new_name_allowed`], except that
    /// the preset itself does not take the name, so `rock` can become `Rock` (0.4.0 audit #19).
    fn rename_allowed(&self, old: &str, name: &str) -> Result<(), Refusal> {
        let name = crossfx_preset::new_preset_name(name);
        if name.is_empty() {
            Err(Refusal::EmptyName)
        } else if rename_name_available(&self.state.presets, old, &name) {
            Ok(())
        } else {
            Err(Refusal::NameTaken { name })
        }
    }

    /// The hamburger menu's preset items: each offered when [`App::preset_command_allowed`]
    /// allows its command — Save New Preset and Rename Preset whatever the name, which their
    /// editor asks for.
    ///
    /// The original greys every one of them out while the power is off (`FxMainWindow.cpp:536-543`),
    /// though its command line and this one's D-Bus run them; CrossFX offers them either way, so
    /// a preset can be picked, saved or tidied before switching on (0.4.0 audit R7).
    ///
    /// Export Presets and Import Presets are offered either way. The original greys both out while
    /// the preset has unsaved changes (`FxMainWindow.cpp:540-541`), which protects nothing here:
    /// the export writes the presets as saved, and the import skips a name already taken, the
    /// modified preset's included (0.4.0 audit #18). At «Как в оригинальном FxSound LLC» =
    /// Interface and above they are greyed out as there, and so is every preset item while the
    /// power is off ([`crossfx_core::WindowsLook::PresetsNeedPower`], R7 set back).
    #[must_use]
    pub fn preset_menu(&self) -> PresetMenu {
        let powered = self.state.power
            || !self
                .windows_parity()
                .windows_look(crossfx_core::WindowsLook::PresetsNeedPower);
        let offered = |command: PresetCommand| {
            powered
                && self
                    .preset_command_allowed(&command)
                    .or_else(|refusal| {
                        if refusal.is_about_the_name() {
                            Ok(())
                        } else {
                            Err(refusal)
                        }
                    })
                    .is_ok()
        };
        let transfer = powered
            && !(self.windows_parity().interface()
                && self.state.preset().is_some_and(|p| p.modified));
        PresetMenu {
            save_new: offered(PresetCommand::SaveAs(String::new())),
            overwrite: offered(PresetCommand::Overwrite),
            undo: self.state.undo_offered(),
            rename: offered(PresetCommand::Rename(String::new())),
            delete: offered(PresetCommand::Delete),
            export: transfer,
            import: transfer,
        }
    }

    /// `FxModel::getUserPresetCount()`.
    #[must_use]
    pub fn user_preset_count(&self) -> usize {
        self.state.presets.iter().filter(|p| !p.factory).count()
    }

    /// Whether `name` can be given to a new or renamed preset ([`preset_name_available`]).
    #[must_use]
    pub fn is_preset_name_available(&self, name: &str) -> bool {
        preset_name_available(&self.state.presets, name)
    }

    /// `FxController::renamePreset` — the menu's Rename Preset item, on the edit direction's
    /// store.
    ///
    /// User presets only; a factory preset refuses with a notification, as deleting one does.
    /// The file and its autosave are moved, not copied and deleted as the original does through
    /// its preset list (0.4.0 audit #19, [`Store::rename`]), so a rename that changes only letter
    /// case — which the preset's own name no longer stands in the way of — cannot lose the preset
    /// on a filesystem that folds case. The new name is cut to what every CrossFX reads
    /// ([`crossfx_preset::new_preset_name`], audit #15). The menu only offers Rename while the
    /// preset is unmodified (`docs/spec/03-controls.md` §8.5).
    ///
    /// Everything that named the preset follows it: the lane's saved preset and every device that
    /// remembers it, so plugging one back in does not look for a name that no longer exists.
    ///
    /// A preset with unsaved changes is not renamed, whoever asks (0.4.0 review FA): the edits
    /// that are only in the window have no autosave for the rename to move, and the list read
    /// back from the store afterwards would drop their `*`, so the next switch would neither
    /// stash them nor ask. The menu and the command line never offer it; this is for a preset
    /// edited from elsewhere between the offer and the answer.
    pub fn rename_preset(&mut self, new_name: &str) {
        let new_name = crossfx_preset::new_preset_name(new_name);
        let new_name = new_name.as_str();
        let Some(entry) = self.state.preset() else {
            return;
        };
        if entry.factory {
            self.raise_notice(tr("Factory presets cannot be renamed"));
            return;
        }
        let old = entry.name.clone();
        if entry.modified {
            log::info!("not renaming {old}: it has unsaved changes");
            self.raise_notice(tr_args("Could not rename %s", &[old.as_str()]));
            return;
        }
        if new_name.is_empty() || new_name == old {
            return;
        }
        if !rename_name_available(&self.state.presets, &old, new_name) {
            self.raise_notice(tr_args("A preset named %s already exists", &[new_name]));
            return;
        }

        let lane = self.state.direction;
        if let Err(err) = self.store_mut(lane).rename(&old, new_name) {
            log::warn!("could not rename preset {old} to {new_name}: {err}");
            self.raise_notice(tr_args("Could not rename %s", &[old.as_str()]));
            return;
        }
        // Every application that ran the preset follows it to its new name.
        self.app_preset_renamed(lane, &old, new_name);

        if lane == DeviceDirection::Output
            && self.apps.rule_override.as_deref() == Some(old.as_str())
        {
            self.apps.rule_override = Some(new_name.to_owned());
        }
        match lane {
            DeviceDirection::Output => {
                if let Some(preset) = &mut self.loaded_preset {
                    new_name.clone_into(&mut preset.name);
                }
            }
            DeviceDirection::Input => {
                if let Some(preset) = &mut self.loaded_voice {
                    new_name.clone_into(&mut preset.name);
                }
            }
        }
        self.refresh_preset_list();
        self.state.selected_preset = self.state.presets.iter().position(|p| p.name == new_name);
        // The user's own preset and device entries follow the rename only where they held the
        // old name (design S §4): a rule's preset or a hand pick never becomes the user's own.
        if self.settings.preset_for_direction(lane) == old {
            self.settings.set_preset_for_direction(lane, new_name);
        }
        for config in &mut self.settings.device_configs {
            if config.direction == lane && config.preset == old {
                new_name.clone_into(&mut config.preset);
            }
        }
        self.settings_dirty = true;
        self.refresh_rule_ui();
        self.note_presets();
        self.raise_notice(tr_args("Renamed %s to %s", &[old.as_str(), new_name]));
        // Direct callers (the menu) do not go through `handle`, so flush here.
        self.handle(&[]);
    }

    /// The Rename editor's Enter: rename the preset `old` on `lane`, which is the one the editor
    /// was opened for, to `new_name` — if it is still the preset the window has selected on that
    /// lane and the menu would still offer Rename for it ([`App::preset_command_allowed`]), as
    /// the Delete question checks when it is answered (0.4.0 review FA). A headphone plugged in
    /// meanwhile brings back its own preset, and a keybind steps to the next one: renamed as
    /// whatever was selected when Enter came, that one would have taken the name, its
    /// application rules and its devices with it. Returns whether the rename went ahead;
    /// otherwise the window says it could not rename `old`.
    pub fn rename_preset_opened_for(
        &mut self,
        lane: DeviceDirection,
        old: &str,
        new_name: &str,
    ) -> bool {
        let refused =
            if self.state.direction != lane || self.state.preset().is_none_or(|p| p.name != old) {
                Some(format!("{old} is no longer the selected preset"))
            } else {
                self.preset_command_allowed(&PresetCommand::Rename(new_name.to_owned()))
                    .err()
                    .map(|refusal| refusal.to_string())
            };
        if let Some(why) = refused {
            log::info!("not renaming {old}: {why}");
            self.raise_notice(tr_args("Could not rename %s", &[old]));
            self.handle(&[]);
            return false;
        }
        self.rename_preset(new_name);
        true
    }

    /// `FxController::importPresets()` (`FxController.cpp:1419-1458`) over the non-recursive
    /// glob of `FxPresetImportDialog.cpp:255-278`, into the edit direction's store: `*.fac` into
    /// the speakers' presets, `*.toml` voice presets into the microphone's.
    ///
    /// Returns `None` when the folder holds no preset files of that kind at all — the caller shows
    /// `"Preset files not found in the selected folder."` and leaves the window open. Otherwise
    /// every file whose name is already taken (case-insensitively) is skipped and the rest are
    /// copied into the lane's user preset directory.
    pub fn import_presets(&mut self, folder: &Path) -> Option<ImportSummary> {
        self.import_presets_into(self.state.direction, folder)
    }

    /// [`App::import_presets`] into `lane`'s store, whichever lane the window is editing: the
    /// Import window's, for the lane it was opened on ([`ImportState::lane`]).
    pub fn import_presets_into(
        &mut self,
        lane: DeviceDirection,
        folder: &Path,
    ) -> Option<ImportSummary> {
        let mut summary = None;
        self.in_lane(lane, |app| {
            summary = app.import_into_the_edited_lane(folder)
        });
        summary
    }

    fn import_into_the_edited_lane(&mut self, folder: &Path) -> Option<ImportSummary> {
        let lane = self.state.direction;
        let extension = self.store(lane).extension();
        let mut files: Vec<PathBuf> = match std::fs::read_dir(folder) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
                })
                .collect(),
            Err(err) => {
                log::warn!("could not read {}: {err}", folder.display());
                return None;
            }
        };
        if files.is_empty() {
            return None;
        }
        files.sort();

        let mut summary = ImportSummary::default();
        for path in files {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map_or_else(|| path.display().to_string(), str::to_owned);
            // `Store::import` names the preset after the file, as a new name, so that is the name
            // to check — against the store as it is now, not the list the picker last showed,
            // which is only rebuilt after the loop: two files that come out as one name (long
            // names cut to the same 64 characters, `Rock.fac` beside `rock.fac`) would otherwise
            // both pass, and the second would be saved over the first.
            let name = crossfx_preset::new_preset_name(&stem);
            let taken = self.store(lane).entries().iter().map(|e| e.name.as_str());
            if !name_available_among(taken, &name) {
                summary.skipped.push(stem);
                continue;
            }
            match self.store_mut(lane).import(&path) {
                Ok(name) => summary.imported.push(name),
                Err(err) => {
                    // Not a duplicate, but the summary has no third column; the log has the reason.
                    log::warn!("could not import {}: {err}", path.display());
                    summary.skipped.push(stem);
                }
            }
        }

        if !summary.imported.is_empty() {
            self.refresh_preset_list_keeping_selection();
            // A rule may name a preset that was missing until now.
            self.app_presets_changed();
        }
        Some(summary)
    }

    /// Act on one Import-window action. Returns `true` when the window should close.
    ///
    /// [`PresetsAction::ChooseImportFolder`] is not handled here: it starts a native folder
    /// picker, which is the shell's business, and the shell puts the answer in
    /// [`ImportState::folder`].
    pub fn handle_import(&mut self, action: &PresetsAction, state: &mut ImportState) -> bool {
        match action {
            PresetsAction::Import => {
                let Some(folder) = state.folder.clone() else {
                    return false;
                };
                match self.import_presets_into(state.lane, &folder) {
                    Some(summary) => state.summary = Some(summary),
                    None => {
                        state.notice =
                            Some(crossfx_ui::dialogs::presets::NO_PRESETS_FOUND.to_owned());
                    }
                }
                false
            }
            PresetsAction::DismissNotice => {
                state.notice = None;
                false
            }
            PresetsAction::CloseImport => true,
            PresetsAction::ChooseImportFolder
            | PresetsAction::ToggleExport(_)
            | PresetsAction::Export
            | PresetsAction::Overwrite(_)
            | PresetsAction::RevealExportFolder
            | PresetsAction::ToggleEndBands
            | PresetsAction::CloseExport => false,
        }
    }

    /// Where Export Presets writes: `CrossFX/Presets/Export` in the documents folder, where the
    /// original writes under its own name (`FxController.cpp:1384-1417`); the XDG documents
    /// directory on Linux.
    #[must_use]
    pub fn export_dir(&self) -> &Path {
        &self.export_dir
    }

    /// Act on one Export-window action. Returns `true` when the window should close.
    ///
    /// `FxController::exportPresets()` asks about each colliding file from inside its loop; here
    /// the collisions are computed first and the dialog asks once, which is what
    /// [`ExportState::collisions`] is for (`docs/spec/06-dialogs.md` §3.1, open question 3).
    pub fn handle_export(&mut self, action: &PresetsAction, state: &mut ExportState) -> bool {
        match action {
            PresetsAction::ToggleExport(index) => {
                if !state.exporting && *index < state.presets.len() && !state.selected.remove(index)
                {
                    state.selected.insert(*index);
                }
                false
            }
            PresetsAction::Export => {
                if !state.can_export() {
                    return false;
                }
                state.exporting = true;
                let names: Vec<String> = state
                    .selected_names()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                let collisions = self.export_collisions(state.lane, &names);
                if collisions.is_empty() {
                    let written =
                        self.export_presets(state.lane, &names, Self::export_end_bands(state));
                    state.finished = Some(written > 0);
                } else {
                    state.collisions = collisions;
                }
                false
            }
            PresetsAction::Overwrite(choice) => {
                let collisions = std::mem::take(&mut state.collisions);
                let names: Vec<String> = state
                    .selected_names()
                    .into_iter()
                    .map(str::to_owned)
                    .filter(|name| match choice {
                        OverwriteChoice::OverwriteAll => true,
                        OverwriteChoice::SkipAll => !collisions.contains(name),
                        OverwriteChoice::Cancel => false,
                    })
                    .collect();
                let written = if names.is_empty() {
                    0
                } else {
                    self.export_presets(state.lane, &names, Self::export_end_bands(state))
                };
                state.finished = Some(written > 0);
                false
            }
            PresetsAction::RevealExportFolder => {
                if let Err(err) = crate::platform::open_folder(&self.export_dir) {
                    log::warn!("could not open {}: {err}", self.export_dir.display());
                    self.raise_notice(tr_args(
                        "Presets exported to %s",
                        &[&self.export_dir.display().to_string()],
                    ));
                }
                false
            }
            PresetsAction::ToggleEndBands => {
                if state.end_bands_offered && !state.exporting {
                    self.set_export_unshifted(!state.end_bands_as_they_are);
                    state.end_bands_as_they_are = self.settings.export_unshifted;
                }
                false
            }
            PresetsAction::CloseExport => true,
            PresetsAction::ChooseImportFolder
            | PresetsAction::Import
            | PresetsAction::DismissNotice
            | PresetsAction::CloseImport => false,
        }
    }

    /// The Export window for `lane`'s presets, `presets` listed: with the choice of where the end
    /// bands go on the speakers' presets from «Like the original FxSound LLC» = Interface and sound
    /// on (`App::export_end_bands`), ticked as the setting says.
    #[must_use]
    pub fn export_window(&self, lane: DeviceDirection, presets: Vec<String>) -> ExportState {
        let mut state = ExportState {
            lane,
            presets,
            ..ExportState::default()
        };
        self.refresh_export_state(&mut state);
        state
    }

    /// Bring an open Export window up to date with what may have moved since it opened: whether
    /// «Like the original FxSound LLC» still offers the end-band choice (`--windows-parity`, D-Bus
    /// `SetWindowsParity`), and the choice itself (`--export-unshifted`). The host calls it
    /// every frame the window is drawn, so what the window shows is what an export does
    /// ([`App::handle_export`] exports as the window says, not as the level says).
    pub fn refresh_export_state(&self, state: &mut ExportState) {
        state.end_bands_offered = self.end_bands_offered(state.lane);
        state.end_bands_as_they_are = self.settings.export_unshifted;
    }

    /// Whether `lane`'s export offers to keep the end bands where they are: the speakers' `.fac`,
    /// from «Like the original FxSound LLC» = Interface and sound on (roadmap 0.5.0 §14 #56). A
    /// voice preset has no reader in the original to shift them for.
    fn end_bands_offered(&self, lane: DeviceDirection) -> bool {
        lane == DeviceDirection::Output && self.windows_parity().sound()
    }

    /// Where an export from the Export window `state` puts the end bands: where they are when the
    /// window offers that and shows it chosen (`export_unshifted`, the tick box,
    /// `--export-unshifted`), back inside the original's range otherwise, as 0.4.0 does
    /// (0.4.0 audit R6). The window's own record, kept current by
    /// [`App::refresh_export_state`], so the export never does what the window does not show.
    fn export_end_bands(state: &ExportState) -> EndBands {
        if state.end_bands_offered && state.end_bands_as_they_are {
            EndBands::AsTheyAre
        } else {
            EndBands::Shifted
        }
    }

    /// Choose whether an export keeps the end bands where they are (the Export window's tick box,
    /// `--export-unshifted`), and save it. It is followed from «Like the original FxSound LLC» =
    /// Interface and sound on; below it the choice is kept for then.
    pub fn set_export_unshifted(&mut self, as_they_are: bool) {
        if self.settings.export_unshifted == as_they_are {
            return;
        }
        self.settings.export_unshifted = as_they_are;
        self.persist_settings();
    }

    /// The presets among `names` whose file already exists in the export directory — asked of
    /// `lane`'s store ([`Store::export_replaces`]), so the question comes up for exactly the files
    /// an export would replace, and not for one it refuses to (preset-export-alias-prompt). The lane is the Export window's ([`ExportState::lane`]),
    /// not the edit direction, which may have moved while the window was open.
    fn export_collisions(&self, lane: DeviceDirection, names: &[String]) -> Vec<String> {
        let store = self.store(lane);
        names
            .iter()
            .filter(|name| store.export_replaces(name, &self.export_dir))
            .cloned()
            .collect()
    }

    /// Write `names`, from `lane`'s store, into the export directory — each as last saved, with
    /// the end bands put as `end_bands` says. Returns how many files were written, which is what
    /// `FxController::exportPresets()` reduces to a `bool`.
    fn export_presets(
        &mut self,
        lane: DeviceDirection,
        names: &[String],
        end_bands: EndBands,
    ) -> usize {
        if let Err(err) = std::fs::create_dir_all(&self.export_dir) {
            log::warn!("could not create {}: {err}", self.export_dir.display());
            self.raise_notice(tr("Could not create the export folder"));
            return 0;
        }
        let mut written = 0;
        for name in names {
            match self.store(lane).export(name, &self.export_dir, end_bands) {
                Ok(_) => written += 1,
                Err(err) => {
                    log::warn!("could not export {name}: {err}");
                    self.raise_notice(tr_args("Could not export %s", &[name.as_str()]));
                }
            }
        }
        written
    }

    /// Rebuild the preset list after the store changed underneath it, keeping the same preset
    /// selected (its index may have moved) and its unsaved-changes marker, which lives only in
    /// the UI state until the next autosave.
    fn refresh_preset_list_keeping_selection(&mut self) {
        let selected = self.state.preset().map(|p| (p.name.clone(), p.modified));
        self.refresh_preset_list();
        let Some((name, modified)) = selected else {
            return;
        };
        self.state.selected_preset = self.state.presets.iter().position(|p| p.name == name);
        if modified
            && let Some(index) = self.state.selected_preset
            && let Some(entry) = self.state.presets.get_mut(index)
        {
            entry.modified = true;
        }
        self.note_presets();
    }
}

/// A voice store whose factory set is `voices`, written into `factory` as the shipped files are,
/// with the user's voice presets in `user_dir` — for the tests of this crate, which need voice
/// presets on disk now that selecting one loads it from its store.
#[doc(hidden)]
#[must_use]
pub fn voice_store_for_tests(
    voices: &[InputPreset],
    factory: &Path,
    user_dir: PathBuf,
) -> InputPresetStore {
    if let Err(err) = std::fs::create_dir_all(factory) {
        log::warn!("{}: {err}", factory.display());
    }
    for voice in voices {
        match InputPresetStore::file_name(&voice.name) {
            Ok(file) => {
                if let Err(err) = voice.save(&factory.join(file)) {
                    log::warn!("{}: {err}", voice.name);
                }
            }
            Err(err) => log::warn!("{}: {err}", voice.name),
        }
    }
    let mut store = InputPresetStore::with_dirs(vec![factory.to_path_buf()], user_dir);
    store.rescan();
    store
}

/// The microphone snapshot before any voice preset is chosen: an 80 Hz second-order high-pass, a
/// flat equalizer, no makeup, and every dynamics stage off.
///
/// Not `InputDspParams::default()`, which is Clean Voice with its gate, compressor, de-esser and
/// 6 dB of makeup: nothing should start working on someone's voice before they have chosen it. The
/// window used to get the same effect by overwriting the snapshot from its own controls on every
/// change — whichever lane it was showing, which is how a music preset's equalizer and gain once
/// reached a microphone.
fn unvoiced_input_params() -> InputDspParams {
    InputDspParams {
        rnnoise: false,
        gate_on: false,
        compressor_on: false,
        deesser_on: false,
        makeup_db: 0.0,
        ..InputDspParams::default()
    }
}

/// The control-plane requests a freshly started engine is sent from the settings file, in order.
///
/// The engine is created once per process and remembers nothing of the last run, so anything the
/// settings file asks of it that is not carried by a parameter snapshot has to be said here:
///
/// - What a previous run displaced, first: if that run was killed while holding the default, the
///   metadata still names a node that is gone and only this can point it back at a real device.
/// - The speakers' lane, when it was left off. The engine's own start is enabled — CrossFX in
///   front of the speakers is the original's behaviour — so `output_enabled = false` has to be
///   said, or the speakers would be processed after every restart while the combo said `Off`. It is
///   said first with the engine ([`engine_start_options`]), before the device rules can attach the
///   lane; the message repeats it and changes nothing. The input lane starts detached and needs no
///   word: an enabled one is attached by its saved device the first time the list names it,
///   however late that is
///   ([`saved_device_to_announce`]).
/// - The per-device volumes of CrossFX's own nodes (U10), so the first pair the engine builds
///   for a device starts at the level the user left it at rather than at whatever WirePlumber
///   restores. Sent even when there are none: it is the engine's whole memory of them, and "none"
///   is an answer too.
/// - Each lane's device ranking (U4, [`crate::priority::ranking`]), before the engine's first
///   choice of device, which would otherwise be made by the original's rules alone. Empty while the
///   user has CrossFX follow the system's default device.
/// - With the power left off, both lanes' hand-back of the session default (U12): CrossFX off is
///   CrossFX out of the path, and the engine, which starts wanting the default, would otherwise
///   take it with the first pair it builds. Said first with the engine as well
///   ([`engine_start_options`]); the messages repeat it.
/// - The echo reference, when the user picked one (Windows, Settings ▸ Microphone): the engine's
///   own rules choose the far end otherwise, which is what "Automatic" means.
/// - Echo cancellation, when it was left on — on Windows also when the user never chose, since it
///   is on there by default (`Settings::settle_for`). It is otherwise sent only when the checkbox is
///   toggled, so a saved `echo_cancel = true` came back as a pane and a strip saying it had been
///   asked for, while the engine was never told and `module-echo-cancel` never loaded. Off is the
///   engine's own starting state and is not repeated.
fn startup_messages(settings: &Settings) -> Vec<UiToAudio> {
    let mut messages = vec![
        UiToAudio::SeedRememberedDefaults {
            output: settings.remembered_default_output.clone(),
            input: settings.remembered_default_input.clone(),
        },
        UiToAudio::SeedTargetVolumes(settings.device_volumes.clone()),
    ];
    messages.extend(DeviceDirection::ALL.map(|direction| device_priority(settings, direction)));
    if !settings.power {
        messages.extend(default_claims(false));
    }
    if !settings.lane_enabled(DeviceDirection::Output) {
        messages.push(UiToAudio::DetachLane(DeviceDirection::Output));
    }
    // The pick first, so that the canceller asked for next starts on the device the user chose.
    if settings.echo_reference.is_some() {
        messages.push(UiToAudio::SetEchoReference(settings.echo_reference.clone()));
    }
    if !settings.echo_listening.is_automatic() {
        messages.push(UiToAudio::SetEchoListening(settings.echo_listening));
    }
    if settings.echo_cancel {
        messages.push(UiToAudio::SetEchoCancel(true));
    }
    if settings.pc_sound_in_mic {
        messages.push(UiToAudio::SetPcSoundInMic(true));
    }
    if crossfx_core::PLATFORM == crossfx_core::Platform::WINDOWS {
        messages.push(UiToAudio::SetCableNames(settings.cable_names_wish()));
    }
    messages
}

/// `direction`'s ranking as the engine takes it ([`priority::ranking`]), with where a device the
/// ranking does not name yet goes: first with *Prioritize new output devices* ticked, last
/// without — the engine decides on an arrival before the list that ranks the newcomer reaches it.
fn device_priority(settings: &Settings, direction: DeviceDirection) -> UiToAudio {
    UiToAudio::SetDevicePriority {
        direction,
        names: priority::ranking(settings, direction),
        new_devices_first: settings.prioritize_new_output,
    }
}

/// What the engine is started with from the settings file ([`crossfx_audio::StartOptions`]): the
/// language of its nodes' descriptions, the per-device volumes of CrossFX's own nodes (U10), each
/// lane's device ranking (U4), with where a device the ranking does not name yet goes, whether the
/// speakers' lane is on, and whether the lanes take the session defaults — not with the power
/// left off (U12).
///
/// The engine builds the output lane's first pair a round trip after it connects, before a message
/// sent once it has started is sure to have been read: a ranking sent only as
/// [`UiToAudio::SetDevicePriority`] could arrive after the original's rules had put the lane on the
/// session default, which the ranking then had to take it away from, and the first pair on a
/// remembered device would start at a level chosen without its volume. A power left off or a
/// speakers' lane left `Off` said only as messages could arrive after that pair had claimed the
/// default sink and moved every playing stream onto CrossFX, to move them all back a moment later.
/// `startup_messages` still says all of it, with the same values.
#[must_use]
pub fn engine_start_options(settings: &Settings, language: &str) -> crossfx_audio::StartOptions {
    let ranking = |direction| crossfx_audio::DevicePriority {
        names: priority::ranking(settings, direction),
        new_devices_first: settings.prioritize_new_output,
    };
    let saved = |direction| {
        if settings.lane_enabled(direction) {
            settings.device_name(direction).to_owned()
        } else {
            String::new()
        }
    };
    crossfx_audio::StartOptions {
        language: Some(language.to_owned()),
        target_volumes: settings.device_volumes.clone(),
        // Every device's output calibration, so the first pair plays its own (AGENTS.md 3.13).
        output_calibrations: settings.output_calibrations.clone(),
        output_priority: ranking(DeviceDirection::Output),
        input_priority: ranking(DeviceDirection::Input),
        want_default: settings.power,
        output_enabled: settings.lane_enabled(DeviceDirection::Output),
        audio_mode: settings.audio_mode.clone(),
        audio_input_mode: settings.audio_input_mode.clone(),
        pc_sound_in_mic: settings.pc_sound_in_mic,
        // The programs notice N10's answers named: asked about at once (never stood aside for
        // without the user's word, 1.1.5).
        known_processors: settings.known_processors.clone(),
        output_device: saved(DeviceDirection::Output),
        input_device: saved(DeviceDirection::Input),
        input_device_is_cable: saves_a_cable(settings),
    }
}

/// Whether the microphone the settings save is a virtual cable, by the name they have for it.
fn saves_a_cable(settings: &Settings) -> bool {
    let saved = settings.device_name(DeviceDirection::Input);
    settings.device_configs.iter().any(|config| {
        config.direction == DeviceDirection::Input
            && config.device_id == saved
            && crate::platform::is_cable_name(&config.device_name)
    })
}

/// Both lanes' claim on the session default, taken (`want`) or handed back — what the power switch
/// does to the path the system's sound takes (U12).
///
/// Both lanes, not only the enabled ones: a lane switched off has nothing to hand back, and the
/// engine keeps the wish for when it is switched on again, so a microphone picked while the power
/// is off does not take the default source from the system either.
fn default_claims(want: bool) -> [UiToAudio; 2] {
    DeviceDirection::ALL.map(|direction| UiToAudio::SetAsDefault { direction, want })
}

/// The action that attaches `lane` to device `index`.
pub(crate) const fn select_on(lane: DeviceDirection, index: usize) -> UiAction {
    match lane {
        DeviceDirection::Output => UiAction::SelectOutput(index),
        DeviceDirection::Input => UiAction::SelectInput(index),
    }
}

/// The action that detaches `lane`.
pub(crate) const fn detach(lane: DeviceDirection) -> UiAction {
    match lane {
        DeviceDirection::Output => UiAction::DetachOutput,
        DeviceDirection::Input => UiAction::DetachInput,
    }
}

/// A voice preset's own parameters — the one reading of a voice preset there is: the lane's own
/// ([`App::apply_input_preset`]) and a recording route's ([`per_app`]) both go through it.
///
/// A twenty-band curve on the original's ladder, which a voice preset saved by 0.3.0 can carry, is
/// read on the half-octave ladder that replaced it (0.4.0 audit R4), as [`music_controls`] reads a
/// `.fac`.
fn voice_params(preset: &InputPreset) -> InputDspParams {
    let mut params = preset.to_params();
    let (centres, boosts) = params.bands();
    let mut bands = bands_of(centres, boosts);
    if crossfx_core::eq::move_off_the_windows_twenty_band_ladder(&mut bands) {
        params.set_bands(&bands);
    }
    params
}

/// Copy what the engine's lanes measured into what the window draws.
///
/// The picture — the spectrum, whether anything is playing, and the rate that decides which
/// equalizer bands can be built — is `shown`'s, the meters of the lane the window edits. The
/// microphone's telemetry is always `microphone`'s, the input lane's: the readout strip reads it
/// whichever lane the window shows (0.4.0 design §1.4), and one engine's meters used to hand the
/// music chain's zeros to the strip the moment the speakers were edited.
fn show_meters(state: &mut UiState, shown: &Meters, microphone: &Meters) {
    state.spectrum = shown.spectrum;
    state.audio_active = shown.active;
    // The rate is the device's, and the interface needs it for one thing: an equalizer band
    // centred at or above Nyquist cannot be built, and a fader that does nothing has to say so. A
    // 16 kHz Bluetooth capture takes the top two bands of the standard ladder with it.
    state.sample_rate = shown.sample_rate;

    state.gate_reduction_db = microphone.gate_reduction_db;
    state.deesser_running = microphone.deesser_running;
    state.denoise_running = microphone.denoiser_running;
    state.voice_probability = microphone.voice_probability;
    state.compressor_reduction_db = microphone.compressor_reduction_db;
    state.deesser_reduction_db = microphone.deesser_reduction_db;
    // Copied as it is: `0.0` is what no measurement looks like (`Meters::default()`, and the
    // running minimum before it has come down), and the strip reads it as a dash rather than as a
    // room at full scale.
    state.noise_floor_db = microphone.noise_floor_db;
    state.denoise_reduction_db = microphone.denoise_reduction_db;
    state.dereverb_reduction_db = microphone.dereverb_reduction_db;
    state.deesser_hz = microphone.deesser_hz;
}

/// Whether a lane's last status said it was processing (see [`set_lane_active`]).
const fn lane_running(state: &UiState, direction: DeviceDirection) -> bool {
    match direction {
        DeviceDirection::Output => state.output_active,
        DeviceDirection::Input => state.input_active,
    }
}

/// Record whether a lane is processing, for the strip's Floor slot, `--status` and `--watch`.
fn set_lane_active(state: &mut UiState, direction: DeviceDirection, processing: bool) {
    match direction {
        DeviceDirection::Output => state.output_active = processing,
        DeviceDirection::Input => state.input_active = processing,
    }
}

/// What the window says for an engine error: a sentence in the user's language for each
/// [`crossfx_audio::AudioError`], recognised by the text the engine sends, which is that error's
/// English `Display` — a log line, lower-case, and in English whatever the language.
///
/// A text this version does not recognise gets a general sentence rather than itself: it is
/// logged, and never shown as it came.
fn engine_error_notice(message: &str) -> String {
    use crossfx_audio::AudioError;
    let is = |error: AudioError| message == error.to_string();
    let unavailable = AudioError::PipewireUnavailable(String::new()).to_string();
    let windows_unavailable = AudioError::WindowsAudioUnavailable(String::new()).to_string();
    tr(if is(AudioError::NoOutputDevices) {
        "No playback devices are present"
    } else if is(AudioError::NoInputDevices) {
        "No microphones are present"
    } else if is(AudioError::DeviceNotPresent) {
        "The selected device is not present"
    } else if is(AudioError::DeviceUnavailable)
        // The Windows engine's exclusive-mode back-off (the driver design §4.6): the notices N1–N3
        // of their own are raised before this (`driver::LaneTrouble`); 1.0's sentence is the fallback.
        || is(AudioError::VirtualDeviceInExclusiveUse)
        || is(AudioError::DeviceInExclusiveUse)
        // Its coexistence rules (§4.7): another session's CrossFX, or another program processing
        // the FxSound device, has the device — N8 and N9, raised before this; the same fallback.
        || is(AudioError::SteppedAsideForAnotherSession)
        || is(AudioError::SteppedAsideForAnotherProgram)
        || is(AudioError::SteppedAsideForProcessor)
    {
        "The audio device is unavailable"
    } else if message.starts_with(unavailable.trim_end()) {
        "PipeWire is not available"
    } else if is(AudioError::PipewireDisconnected) {
        "The connection to PipeWire was lost"
    } else if is(AudioError::FormatNegotiation) {
        "The audio format could not be agreed with PipeWire"
    } else if is(AudioError::NoVirtualDevice) {
        // The Windows engine's: what is missing, and the one remedy — VB-CABLE, whose page the
        // notice links to ([`needs_a_virtual_cable`]). The FxSound driver serves as well: where
        // CrossFX's setup can add it, E3's driver variant says so instead (above). Short, so that the cause, the remedy and the link fit
        // the Lite window's one-line strip in every language.
        "No virtual playback device: install VB-CABLE"
    } else if is(AudioError::NoVirtualInputDevice) {
        // The Windows engine's: the microphone plays into a cable of its own, and none is left
        // for it — none is installed, or the only one is the one CrossFX's output lane stands on
        // (a machine without FxSound's driver), where installing VB-CABLE again adds nothing.
        "No virtual cable left for the microphone: install one"
    } else if is(AudioError::VirtualInputDeviceInUse) {
        // The Windows engine's: a cable is there, but in the user's use — they picked it as
        // CrossFX's output, which plays into it, or a default device of theirs is on one of its
        // sides — and the microphone is not mixed into what they send through it. Installing
        // one would not help them; another output or default device, or a second cable, does.
        "The virtual cable is in use: choose another device or add a cable"
    } else if message.starts_with(windows_unavailable.trim_end()) {
        // The Windows engine's, whatever the detail the log has: the service every WASAPI client
        // talks to (`Audiosrv`, "Windows Audio" in the list of services).
        "The Windows audio service is not available"
    } else {
        "The audio engine reported an error"
    })
}

/// Whether the engine's error `message` says that CrossFX has no virtual device to work through on
/// Windows — none to play through, none left for the microphone, or the one there in the user's
/// own use — for which VB-CABLE is a remedy, and the notice links to its page while no VB-Audio
/// cable is installed.
fn needs_a_virtual_cable(message: &str) -> bool {
    use crossfx_audio::AudioError;
    [
        AudioError::NoVirtualDevice,
        AudioError::NoVirtualInputDevice,
        AudioError::VirtualInputDeviceInUse,
    ]
    .iter()
    .any(|error| message == error.to_string())
}

/// Why the engine says echo cancellation is not running, from the detail it sends: `None` for
/// none, which is also the canceller not being needed yet. Recognised by the texts the engine's
/// canceller supervisors write (`crossfx-audio`: `aec.rs` on Linux, `wasapi/echo.rs` on Windows);
/// anything else is a reason the window cannot name and does not print.
/// The Settings pane's short reason for the PC sound not being mixed, from the engine's stable
/// reason key; no complaint for off/microphone-off/starting.
fn pc_sound_trouble(detail: &str) -> Option<crossfx_ui::state::PcSoundTrouble> {
    use crossfx_ui::state::PcSoundTrouble;
    match detail.trim() {
        "" | "microphone_off" | "starting" | "idle" => None,
        "old_windows" => Some(PcSoundTrouble::OldWindows),
        "capture_unknown" | "process_unknown" | "render_unknown" => Some(PcSoundTrouble::Unknown),
        "no_output" => Some(PcSoundTrouble::NoOutput),
        "unavailable" => Some(PcSoundTrouble::Unavailable),
        _ => Some(PcSoundTrouble::Other),
    }
}

fn echo_cancel_trouble(detail: &str) -> Option<crossfx_ui::state::EchoCancelTrouble> {
    use crossfx_ui::state::EchoCancelTrouble;
    let detail = detail.trim();
    if detail.is_empty() {
        return None;
    }
    Some(if detail.starts_with("could not load") {
        EchoCancelTrouble::NotLoaded
    } else if detail.contains("stopped unexpectedly") {
        EchoCancelTrouble::Stopped
    } else if detail == "waiting for the speakers" {
        EchoCancelTrouble::WaitingForSpeakers
    } else if detail == "the speakers are in use by another application" {
        EchoCancelTrouble::SpeakersInUse
    } else if detail == "no device to take the echo from" {
        EchoCancelTrouble::NoReference
    } else {
        EchoCancelTrouble::Other
    })
}

/// Which device a lane's combo shows.
///
/// The engine's word, never a guess from the device list. Nothing at all for a lane the user
/// switched off: that is what `Off` means. Otherwise the device the lane has been asked to attach
/// to and the engine has not answered about yet (`requested`: a pick, or the saved device
/// announced at start-up), since that is where the lane is going — whatever it is attached to
/// now, and whatever device list or news about the other lane arrives before the answer. The
/// lane's next [`AudioToUi::Attached`] or error ends the request, so it never outlives the
/// engine's answer. Without one, the device the engine says the lane is attached to (`attached`)
/// — the engine's device rules can move a lane on their own, when its device is unplugged or a
/// better one is plugged in, and the combo says where the sound really goes. With neither,
/// nothing: an enabled lane that is attached to nothing processes nothing, and 0.3.0's fallback
/// to the server's default device showed a device CrossFX was not in front of. Either name counts
/// only when the list carries it in the lane's direction, so a request for a device that has
/// gone shows where the lane still is.
///
/// With the power off, CrossFX is out of the path (U12): once a request has been answered, the
/// lane shows the system's default device of its direction, which is where the sound goes, as
/// the original's `syncOutputWithSystemDefault` does (`FxController.cpp:1666-1712`). A device
/// picked while the power is off is the one the lane takes the default for when it comes back on;
/// it shows until the engine has attached the lane to it. When the default is CrossFX's own node
/// and no real device is marked, the device the lane is attached to is where the sound goes.
fn lane_selection(
    settings: &Settings,
    devices: &[AudioDevice],
    direction: DeviceDirection,
    attached: Option<&str>,
    requested: Option<&str>,
) -> Option<usize> {
    if !settings.lane_enabled(direction) {
        return None;
    }
    let listed = |name: &str| {
        devices
            .iter()
            .position(|d| d.name == name && d.direction == direction)
    };
    let system_default = || {
        devices
            .iter()
            .position(|d| d.is_default && d.direction == direction)
    };
    let requested = requested.and_then(listed);
    if !settings.power {
        return requested
            .or_else(system_default)
            .or_else(|| attached.and_then(listed));
    }
    requested.or_else(|| attached.and_then(listed))
}

/// A lane's saved device selection, when it is time to send it to the engine.
///
/// The port of `FxController::init` step 5 (`docs/spec/05-controller-model.md` §9.2): once the
/// device list is known, a device named by the saved `output_device_name` is adopted and
/// `setOutput` forces it. Here the engine starts with the output lane enabled and runs the device
/// rules on its own, so each lane's saved choice — `settings.device_name(direction)` — is handed
/// to it the first time that device is listed; rule 2 of `choose_device` yields to it
/// (`docs/spec/12-audio-io.md` §28.5). A lane the settings say is off
/// ([`Settings::lane_enabled`]) is not announced at all: a saved microphone switches the input
/// lane on beside the speakers only when it was on when CrossFX last ran, and a speakers' lane
/// left off was detached at start-up ([`startup_messages`]) and stays so.
///
/// `announced` is what was last sent for this lane — or, while the priority list chooses the
/// device, the saved device whose one announcement is spent. A device list that merely changed
/// *around* the saved device sends nothing again. An empty saved name never matches a node, so
/// nothing is sent on a first run.
///
/// A saved device that is not there — unplugged, or not plugged in when CrossFX started — is
/// where the two ways of choosing part. While the system's default decides (no ranking), it is
/// announced afresh when it appears, which the engine's own rules make a no-op when the lane is
/// already attached to it. While the priority list decides (U4), it is not: every `SelectDevice`
/// is a fresh pick that beats the ranking once, so announcing a device that comes back would let
/// one ranked below the lane's device take the lane from it, whatever had happened since. The
/// engine decides instead: a device the lane was on when it went gets the lane back, unless the
/// user picked another or a better-ranked one arrived meanwhile (`crossfx_audio::devices::Away`);
/// one the lane was not on competes by its rank, as a device plugged in does in the original's
/// `updateOutputs` (`FxController.cpp:1540-1612`). The lane's `AudioToUi::Attached` says where it
/// went. So
/// with a ranking the saved device is announced at start-up and when the lane is switched back
/// on, and otherwise only by the user's own picks.
///
/// All of that needs a lane that is on, and the engine starts the microphone's off: the first
/// announcement is what switches it on. So a saved microphone that is not there yet keeps its
/// announcement until it is, ranking or not — a USB microphone Windows brings up two seconds after
/// it has started CrossFX used to stay unprocessed until it was picked by hand. It takes the lane
/// from nothing: a lane that is `attached` to any device, or has been sent its own, is on, and is the
/// list's. Meanwhile the lane stays off, another microphone there or not: which one CrossFX
/// listens to is the user's choice, and this one is still it.
fn saved_device_to_announce(
    settings: &Settings,
    devices: &[AudioDevice],
    direction: DeviceDirection,
    attached: bool,
    announced: &mut Option<String>,
) -> Option<UiToAudio> {
    let wanted = settings.device_name(direction);
    // A cable saved as the microphone may never be listed again — uninstalled, or CrossFX's own
    // now — and the lane is still the user's to have: the engine finds the microphone.
    let listed = devices
        .iter()
        .any(|d| d.name == wanted && d.direction == direction)
        || (direction == DeviceDirection::Input
            && saves_a_cable(settings)
            && devices.iter().any(|d| d.direction == direction));
    if !settings.lane_enabled(direction) {
        *announced = None;
        return None;
    }
    if !listed {
        let ranked = !priority::ranking(settings, direction).is_empty();
        let lane_is_on = direction == DeviceDirection::Output || attached || announced.is_some();
        *announced = (ranked && lane_is_on && !wanted.is_empty()).then(|| wanted.to_owned());
        return None;
    }
    if announced.as_deref() == Some(wanted) {
        return None;
    }
    *announced = Some(wanted.to_owned());
    Some(UiToAudio::SelectDevice {
        node_name: wanted.to_owned(),
        direction,
    })
}

/// Where a lane's entry sits in the `[_; 2]` tables the controller keeps per direction: outputs
/// first, the order of [`DeviceDirection::ALL`].
const fn lane_index(direction: DeviceDirection) -> usize {
    match direction {
        DeviceDirection::Output => 0,
        DeviceDirection::Input => 1,
    }
}

/// `~/Documents/CrossFX/Presets/Export` ([`crossfx_core::identity::PRODUCT`]), falling back to the
/// home directory when the XDG user directories are not configured. CrossFX's own folder: the
/// original FxSound exports to the same place under its own name, and an export of CrossFX's must
/// never land among its files.
fn default_export_dir() -> PathBuf {
    dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(crossfx_core::identity::PRODUCT)
        .join("Presets")
        .join("Export")
}

impl App {
    /// The persisted settings, for the Settings window to edit a copy of.
    #[must_use]
    pub const fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The Settings pane's working copy, filled in with everything it shows: the version, the
    /// autostart state read live from the entry (as the original reads the registry,
    /// `FxController.cpp:2789-2812`), the preset names and the remembered devices.
    #[must_use]
    pub fn settings_state(&self) -> SettingsState {
        let mut state = SettingsState::new(self.settings.clone());
        state.version = crate::crash_test::display_version();
        state.launch_on_startup = crate::platform::autostart_enabled();
        state.wireplumber_hook = self.wireplumber.state();
        state.devices = self.device_rows(DeviceDirection::Output);
        state.microphones = self.device_rows(DeviceDirection::Input);
        self.refresh_settings_state(&mut state);
        state
    }

    /// The names `direction`'s priority list rows' preset combos offer: the speakers' presets on
    /// Settings ▸ Audio, the voice presets on Settings ▸ Microphone, whichever lane the window
    /// edits, in the store's order — the order a row's preset index ([`App::device_rows`])
    /// counts in. The Applications pane's combos offer the same two lists.
    fn device_preset_names(&self, direction: DeviceDirection) -> Vec<String> {
        self.store(direction)
            .entries()
            .iter()
            .map(|p| p.name.clone())
            .collect()
    }

    /// Whether Settings ▸ Reset Presets has something to do: a preset with unsaved changes, on
    /// either lane, since the reset covers both.
    ///
    /// The original also offers it with any user preset saved (`FxSettingsDialog.cpp:210-220`),
    /// because its reset deletes them (`FxController.cpp:1334-1382`). This one drops unsaved
    /// changes and nothing else, so with only saved presets it did nothing and said the presets
    /// were restored to factory defaults (0.4.0 audit #21).
    fn can_reset_presets(&self) -> bool {
        DeviceDirection::ALL.into_iter().any(|lane| {
            self.lane_preset(lane).is_some_and(|(_, modified)| modified)
                || self.store(lane).entries().iter().any(|p| p.modified)
        })
    }

    /// One direction's priority list as the Settings pane draws it, most preferred first: the
    /// Audio pane's Output Device Preference (`FxOutputPreference.cpp:104-181`), each row with its
    /// `.fac` preset, or the Microphone pane's Input Device Preference (U4), each row with its
    /// voice preset.
    ///
    /// Each row's preset is looked up in its own lane's store, the one its combo lists: a
    /// microphone offered the speakers' list would remember a `.fac` it can never load. A name the
    /// store no longer has — a preset deleted since — is no row's preset, and the combo shows its
    /// placeholder. Rows count one direction's devices only; the actions that name a row find its
    /// entry through [`App::config_index`].
    fn device_rows(&self, direction: DeviceDirection) -> Vec<DevicePriority> {
        let playing = self.state.device_for(direction).map(|d| d.name.as_str());
        priority::ranked(&self.settings, direction)
            .map(|config| DevicePriority {
                id: config.device_id.clone(),
                name: config.device_name.clone(),
                preset: match direction {
                    DeviceDirection::Output => self.presets.index_of(&config.preset),
                    DeviceDirection::Input => self.voice_presets.index_of(&config.preset),
                },
                connected: playing == Some(config.device_id.as_str()),
                present: self
                    .state
                    .devices
                    .iter()
                    .any(|d| d.direction == direction && d.name == config.device_id),
            })
            .collect()
    }

    /// The `device_configs` entry that `direction`'s list shows at `row`.
    fn config_index(&self, direction: DeviceDirection, row: usize) -> Option<usize> {
        self.settings
            .device_configs
            .iter()
            .enumerate()
            .filter(|(_, config)| config.direction == direction)
            .nth(row)
            .map(|(index, _)| index)
    }

    /// The priority list changed in the open pane: copy it over, rows and all, save it, and put
    /// it in force — the window's and the tray's lists in its order, the engine told
    /// ([`App::device_priority_changed`]).
    fn device_configs_changed(&mut self, state: &mut crossfx_ui::dialogs::settings::SettingsState) {
        self.persist_settings();
        self.device_priority_changed();
        self.refresh_device_rows(state);
    }

    /// Bring the open pane's copy of the priority list, and both lists' rows, up to date — after
    /// an action, and every frame, since a device list arriving while the pane is open adds to
    /// the list and changes which rows are present.
    fn refresh_device_rows(&self, state: &mut SettingsState) {
        if state.settings.device_configs != self.settings.device_configs {
            state
                .settings
                .device_configs
                .clone_from(&self.settings.device_configs);
        }
        let outputs = self.device_rows(DeviceDirection::Output);
        if state.devices != outputs {
            // The selected row is a place in the list, so it follows its device: a newcomer
            // learned above it, or a row above it forgotten, moves the place, and Shift+Up or
            // Shift+Down must go on carrying the device that was clicked, not whichever one
            // stands there now. A device that is gone leaves no selection.
            let selected = state
                .selected_device
                .and_then(|row| state.devices.get(row))
                .map(|row| row.id.clone());
            state.devices = outputs;
            state.selected_device =
                selected.and_then(|id| state.devices.iter().position(|row| row.id == id));
        }
        let microphones = self.device_rows(DeviceDirection::Input);
        if state.microphones != microphones {
            state.microphones = microphones;
        }
        if state
            .selected_device
            .is_some_and(|row| row >= state.devices.len())
        {
            state.selected_device = None;
        }
    }

    /// Settings ▸ Reset Presets: every preset of **both** lanes back to what shipped or was last
    /// saved, by dropping every autosave in both stores. The window asks first (0.4.0 audit #21);
    /// saved presets are never touched, as the original's reset deletes them.
    ///
    /// Each lane then loads the preset its device remembers (the original's 7f160b6), or else its
    /// selected one again as saved — the lane in the window and the one off screen alike, so the
    /// engine stops running edits that no longer exist anywhere, rather than the lane off screen
    /// keeping them until it is next looked at.
    fn reset_presets(&mut self) {
        for lane in DeviceDirection::ALL {
            let names: Vec<String> = self
                .store(lane)
                .entries()
                .iter()
                .map(|entry| entry.name.clone())
                .collect();
            let store = self.store_mut(lane);
            for name in &names {
                store.clear_autosave(name);
            }
            store.rescan();
        }
        // The stores were read again from disk; what the routes run is read again with them.
        self.app_presets_changed();
        for lane in DeviceDirection::ALL {
            self.in_lane(lane, |app| {
                let rule_lane = lane == DeviceDirection::Output && app.apps.rule_in_force.is_some();
                // Rebuilt without the unsaved-changes marker the selection carried: every stash
                // is gone, so nothing is unsaved any more, and a selection still marked would make
                // the pick below stash the dropped edits all over again - under the preset they
                // were dropped from, or under the one the device brings back.
                let selected = if rule_lane {
                    app.app_rule_heard_preset()
                } else {
                    app.state.preset().map(|p| p.name.clone())
                };
                app.refresh_preset_list();
                app.state.selected_preset =
                    selected.and_then(|name| app.state.presets.iter().position(|p| p.name == name));
                if rule_lane {
                    // Under a rule the preset heard is reloaded, wherever the device preference
                    // points; the user's own is read from its file when the rule ends (its
                    // autosave is gone). (design S §4)
                    if let Some(index) = app
                        .state
                        .selected_preset
                        .or_else(|| app.device_preset_index())
                    {
                        let _ = app.load_preset_at(index, true);
                    }
                    app.refresh_rule_ui();
                } else if let Some(index) = app.device_preset_index().or(app.state.selected_preset)
                {
                    app.select_preset(index);
                }
            });
        }
        self.note_user_ceilings_all();
    }

    /// `--language <code>` from the command line: an explicit pick, or `system`/`default` to
    /// follow the desktop again (`FxController.cpp:269-278` only knew codes).
    pub fn set_language(&mut self, code: &str) {
        // `--language` hands over a table's own code already (`crate::cli`); the ISO spelling or
        // a locale is read into one here too, so no route saves a code nothing can show.
        let choice = match code.trim().to_ascii_lowercase().as_str() {
            "system" | "default" | "" => None,
            _ => Some(i18n::canonical_code(code).unwrap_or_else(|| code.trim())),
        };
        self.settings.choose_language(choice);
        i18n::set_language(self.settings.effective_language());
        self.language_changed();
        self.persist_settings();
    }

    /// Set «Как в оригинальном FxSound LLC» / "Like the original FxSound LLC" (`--windows-parity`,
    /// D-Bus `SetWindowsParity`, the slider in Settings ▸ Experimental), save it and say so on the
    /// stream.
    ///
    /// Everything is refused with [`crossfx_core::parity::FULL_NOT_YET`] on every path: 0.5.0 does
    /// not offer it ([`WindowsParity::offered`]), and 0.6.0 (W4) brings it.
    ///
    /// Once it is offered, a move to Everything that would switch off something in use now
    /// ([`App::parity_would_take_away`]) is refused unless `force` says to go ahead: the window
    /// asks first, and the command line and D-Bus cannot ask, so they refuse with the words the
    /// question would have used ([`crossfx_core::parity::FULL_REFUSAL`]).
    ///
    /// The level is recorded, reported and saved, and from Interface and sound on the output lane
    /// and the applications' output routes play the original's DSP ([`DspCompat`]); what else
    /// each level changes arrives with the phases that build it (`docs/0.5.0-windows-parity.md`).
    ///
    /// # Errors
    ///
    /// The refusal's text, with nothing changed.
    pub fn set_windows_parity(&mut self, level: WindowsParity, force: bool) -> Result<(), String> {
        if !level.offered() {
            return Err(crossfx_core::parity::FULL_NOT_YET.to_owned());
        }
        // The level in force, not the one stored: a file a later version wrote may say `full`,
        // which runs as Interface and sound, so choosing Interface and sound then changes nothing
        // and the file keeps its Everything for when that version is back.
        let current = self.windows_parity();
        if level == current {
            return Ok(());
        }
        if level.full() && !current.full() && !force && self.parity_would_take_away() {
            return Err(crossfx_core::parity::FULL_REFUSAL.to_owned());
        }
        self.settings.windows_parity = level;
        // What the window draws from Interface on (W2) follows at the next frame.
        self.state.windows_parity = self.windows_parity();
        self.state.microphone_hidden = self.microphone_hidden();
        // The preset box shows the plain name at Interface and above (design S §5).
        self.refresh_rule_ui();
        self.persist_settings();
        // Interface and sound brings the original's DSP to the output lane and the
        // applications' output routes, and its reading of a preset to the window; the other
        // levels play CrossFX's.
        let (from, to) = (DspCompat::for_level(current), DspCompat::for_level(level));
        if to != from {
            self.read_music_controls_in(from, to);
            self.sync_params_from_state();
            self.note_user_ceilings_all();
        }
        self.note_windows_parity();
        // The tray's device rows are cut as the original cuts them from Interface on (0.4.0 audit
        // #31).
        self.tray_stale = true;
        Ok(())
    }

    /// Read the music lane's controls again in the other DSP's reading of a preset, when the level
    /// of «Like the original FxSound LLC» moves across Interface and sound: nothing is edited,
    /// marked or saved.
    ///
    /// A preset with no unsaved changes is read again from its own file, as picking it would read
    /// it at the new level ([`music_controls`]), as a band count change reads it (audit #45): a
    /// curve of another band count by position at Interface and sound and by frequency below it,
    /// Ambience's slider on the level's line. Controls with unsaved changes, or with no preset
    /// read, are carried over instead: every effect keeps the value it plays and moves to the
    /// position that value shows at in the new reading (audit #39), and a twenty-band curve on
    /// one DSP's ladder moves to the other's band for band, its gains where they were (R4). Either
    /// way a twenty-band preset taken to Interface and sound and back is the preset it was, bit
    /// for bit (A12), and what is saved at either level reads back at the other as it was saved.
    ///
    /// The window's controls when it edits the speakers; otherwise the speakers' controls it keeps
    /// aside ([`App::lane_controls`]), and the music chain's snapshot, which only the window's
    /// controls rebuild, is written from them.
    fn read_music_controls_in(&mut self, from: DspCompat, to: DspCompat) {
        fn carry(
            controls: (&mut [f32; Effect::COUNT], &mut bool, &mut Vec<EqBand>),
            fresh: Option<&MusicControls>,
            from: DspCompat,
            to: DspCompat,
        ) {
            let (effects, eq_on, bands) = controls;
            if let Some(fresh) = fresh {
                effects.clone_from(&fresh.effects);
                *eq_on = fresh.eq_on;
                bands.clone_from(&fresh.eq_bands);
                return;
            }
            for effect in Effect::ALL {
                let slider = &mut effects[effect as usize];
                *slider = scale::value_to_slider_in(
                    to,
                    effect,
                    scale::slider_to_value_in(from, effect, *slider),
                );
            }
            crossfx_core::eq::move_to_the_twenty_band_ladder_of(bands, to);
        }
        let count = (self.settings.num_bands as usize).clamp(1, crossfx_core::eq::MAX_BANDS);
        let fresh = self
            .unedited_music_preset()
            .map(|preset| music_controls(preset, &ladder_in(count, to), to));
        match self.state.direction {
            DeviceDirection::Output => {
                let state = &mut self.state;
                carry(
                    (&mut state.effects, &mut state.eq_on, &mut state.eq_bands),
                    fresh.as_ref(),
                    from,
                    to,
                );
            }
            DeviceDirection::Input => {
                if let Some(music) = &mut self.lane_controls[lane_index(DeviceDirection::Output)] {
                    carry(
                        (&mut music.effects, &mut music.eq_on, &mut music.eq_bands),
                        fresh.as_ref(),
                        from,
                        to,
                    );
                    write_music_params(
                        &mut self.params,
                        &music.effects,
                        music.eq_on,
                        &music.eq_bands,
                        MusicLevels {
                            filter_q: music.filter_q,
                            master_gain_db: music.master_gain_db,
                            balance_db: music.balance_db,
                            volume_leveling: music.volume_leveling,
                            compat: to,
                        },
                    );
                }
                self.mirror_music_controls();
            }
        }
    }

    /// The speakers' preset as it was read, while the speakers' controls are still that preset
    /// unedited: the one their list shows, with no unsaved changes, and the one last read. The
    /// same test a band count change makes ([`App::set_band_count`]).
    fn unedited_music_preset(&self) -> Option<&Preset> {
        let shown = match self.state.direction {
            DeviceDirection::Output => self.state.preset(),
            DeviceDirection::Input => {
                let music = self.lane_controls[lane_index(DeviceDirection::Output)].as_ref()?;
                music.selected_preset.and_then(|i| music.presets.get(i))
            }
        }?;
        self.loaded_preset
            .as_ref()
            .filter(|read| !shown.modified && shown.name == read.name)
    }

    /// Whether a move to Everything would switch off something in use now: the microphone lane
    /// attached to a device, an application on a route of a preset of its own, or a calibration
    /// in progress. What the confirmation in the window and the refusal on the command line and
    /// D-Bus are about.
    #[must_use]
    pub fn parity_would_take_away(&self) -> bool {
        self.state.device_for(DeviceDirection::Input).is_some()
            || self
                .app_streams()
                .iter()
                .any(|stream| stream.route.is_some())
            || self.calibration.is_some()
    }

    /// The level of «Как в оригинальном FxSound LLC» in force: the one in the settings, except that
    /// Everything, which a later version's `settings.toml` may hold and this one does not offer,
    /// runs as Interface and sound ([`WindowsParity::offered_or_below`]). The settings keep what
    /// the file said, so the next save writes it back unchanged. What `--status`, `--watch`, D-Bus
    /// and every behaviour of a level go by.
    #[must_use]
    pub const fn windows_parity(&self) -> WindowsParity {
        self.settings.windows_parity.offered_or_below()
    }

    /// Whether the microphone is hidden here, and its lane kept down
    /// ([`Settings::microphone_hidden`] on this build's platform): what the window, the tray,
    /// the status document and the command line all go by.
    #[must_use]
    pub fn microphone_hidden(&self) -> bool {
        self.settings.microphone_hidden(crossfx_core::PLATFORM)
    }

    /// Settings ▸ Experimental ▸ "Microphone processing", 1.0's switch, kept as an action.
    ///
    /// Since 1.1.0 the switch is drawn nowhere (`Platform::microphone_by_default`) and the key
    /// decides nothing on either platform: whether the microphone's lane comes up is
    /// `input_enabled`'s alone (the owner's answer of 2026-11-23). It is still stored, so the
    /// action changes only what a downgrade to 1.0 shows
    /// (`Platform::microphone_switch_in_1_0`): with `microphone_by_default` true on both
    /// platforms, neither `hidden` nor `running` below changes, and the function returns once
    /// the key is saved.
    ///
    /// The rest is 1.0's live behaviour, which only a platform with `microphone_by_default`
    /// false would still get (none since 1.1.0): turned on, the microphone's lane came up as
    /// `input_enabled` and its saved device said, as at a start; turned off, a lane that ran
    /// stopped and handed the recording default back, as `Off` does, while the settings kept the
    /// lane's key, and a window on the microphone went to the speakers, back to the microphone
    /// once turned on again.
    pub fn set_windows_microphone(&mut self, on: bool) {
        let was_hidden = self.microphone_hidden();
        let was_running = self.settings.lane_enabled(DeviceDirection::Input);
        self.settings.windows_microphone = on;
        let hidden = self.microphone_hidden();
        let running = self.settings.lane_enabled(DeviceDirection::Input);
        self.state.microphone_hidden = hidden;
        self.persist_settings();
        if hidden == was_hidden && running == was_running {
            return;
        }
        if hidden && !was_hidden && self.state.direction == DeviceDirection::Input {
            self.set_edit_direction(DeviceDirection::Output);
        }
        // A lane that never came up has no default to hand back.
        if was_running && !running {
            self.stop_lane(DeviceDirection::Input);
        }
        if (running && !was_running) || (!hidden && was_hidden) {
            for message in self.saved_devices_for_engine() {
                self.send(message);
            }
        }
        if !hidden && was_hidden {
            // The window goes back to the lane the file keeps, as it was before it was hidden.
            self.set_edit_direction(self.settings.edit_direction());
        }
        self.show_lane_selections();
        self.tray_stale = true;
    }

    /// Hand a toast to the desktop, unless notifications are hidden or start-up is still going.
    /// With no window up — none there, or one minimised — an echo of a change is all the answer a
    /// tray pick or a keybind gets, so it goes out as an alert ([`Message::raised`]).
    fn notify(&self, message: Message) {
        if self.notifications_armed {
            let message = if self.window_shown && !self.window_minimised {
                message
            } else {
                message.raised()
            };
            let _ = self.notifier.notify(message);
        }
    }

    /// A toast for what the window shows by itself while it is on screen: only with none up.
    pub(crate) fn notify_out_of_sight(&self, message: Message) {
        if !self.window_shown || self.window_minimised {
            self.notify(message);
        }
    }

    /// `"CrossFX is on."` / `"CrossFX is off."` — the command-line and keybind path's toast
    /// (`FxController.cpp:1933`); the window's own power button says nothing.
    pub fn notify_power(&self) {
        self.notify(Message::power_toggled(self.state.power));
    }

    /// Whether the window has hidden once in this process, and [`App::notify_hidden_to_tray`] has
    /// had its one say — for the shell's tests.
    #[doc(hidden)]
    #[must_use]
    pub const fn tray_tip_shown(&self) -> bool {
        self.tray_tip_shown
    }

    /// The "CrossFX in system tray" tip, once per process, the first time the window hides
    /// (`FxController.cpp:920-926`).
    pub fn notify_hidden_to_tray(&mut self, tray_visible: bool) {
        if self.tray_tip_shown {
            return;
        }
        self.tray_tip_shown = true;
        if tray_visible {
            self.notify(Message::minimised_to_tray());
        } else {
            // "Click CrossFX icon to reopen" is not advice on a session with no icon. This is the
            // GNOME-without-AppIndicator case, and the honest version names the way back.
            log::warn!(
                "hiding with no tray icon in this session; the window can be brought back with \
                 `crossfx --show`"
            );
            self.notify(Message::hidden_with_no_tray());
        }
    }

    /// The window was asked for and could not be opened, and CrossFX stays in the tray: say so, as
    /// a desktop notification — there is no window to put a notice up in — and on the event
    /// stream, where a status bar hears it.
    pub fn window_unavailable(&mut self) {
        let message = Message::window_unavailable();
        self.events.push(AppEvent::Notice {
            message: message.body.clone(),
        });
        self.notify(message);
    }

    /// Act on one Settings-window action.
    ///
    /// `state` is the dialog's own working copy; anything that has to outlive the window is
    /// written back into the real settings here and saved immediately, which is what the original
    /// does — the Settings dialog has no OK/Cancel (`FxSettingsDialog.cpp`).
    pub fn handle_settings(
        &mut self,
        action: &crossfx_ui::dialogs::settings::SettingsAction,
        state: &mut crossfx_ui::dialogs::settings::SettingsState,
    ) {
        use crossfx_ui::dialogs::settings::SettingsAction as A;
        match action {
            A::SelectTab(tab) => state.tab = *tab,

            A::SetThemePreset(preset) => {
                self.settings.theme_preset = *preset;
                self.state.theme_preset = *preset;
                self.state.snow_animation = self.settings.snow_active();
                self.state.garland_animation = self.settings.garland_active();
                state.settings.theme_preset = *preset;
                // Artwork is tinted per preset, so the old textures will never be used again.
                self.assets.clear();
                self.tray_stale = true;
                self.persist_settings();
            }
            A::SetThemeMode(mode) => {
                self.settings.theme_mode = *mode;
                self.state.theme = *mode;
                state.settings.theme_mode = *mode;
                self.assets.clear();
                self.tray_stale = true;
                self.persist_settings();
            }
            A::SetVisualizerStyle(style) => {
                self.settings.visualizer_style = *style;
                self.state.visualizer_style = *style;
                state.settings.visualizer_style = *style;
                self.persist_settings();
            }
            A::SetVisualizerIntensity(percent) => {
                self.settings.visualizer_intensity = *percent;
                self.state.visualizer_intensity = *percent;
                state.settings.visualizer_intensity = *percent;
                // A drag reports every step: one write once it has gone on for a while.
                self.volume_save_due
                    .get_or_insert_with(|| Instant::now() + VOLUME_SAVE_DELAY);
            }
            A::SetSnowAnimation(on) => {
                self.settings.snow_animation = Some(*on);
                self.state.snow_animation = self.settings.snow_active();
                state.settings.snow_animation = self.settings.snow_animation;
                self.persist_settings();
            }
            A::SetGarlandAnimation(on) => {
                self.settings.garland_animation = Some(*on);
                self.state.garland_animation = self.settings.garland_active();
                state.settings.garland_animation = self.settings.garland_animation;
                self.persist_settings();
            }
            A::SetRainbowWordmark(on) => {
                self.settings.rainbow_wordmark = *on;
                self.state.rainbow_wordmark = *on;
                state.settings.rainbow_wordmark = *on;
                self.persist_settings();
            }
            A::SetAnimateWithoutSound(on) => {
                self.settings.animate_without_sound = *on;
                self.state.animate_without_sound = *on;
                state.settings.animate_without_sound = *on;
                self.persist_settings();
            }

            A::SetPrioritizeNewOutput(on) => {
                self.settings.prioritize_new_output = *on;
                state.settings.prioritize_new_output = *on;
                self.persist_settings();
                // The engine places a newcomer by it before the app's list can: told at once.
                for message in self.device_priority_messages() {
                    self.send(message);
                }
            }
            // The original's issue #629: the priority list stops choosing the device, and the
            // system's default does, as the original's rules have it. The list itself is kept.
            A::SetFollowSystemDefault(on) => {
                self.settings.follow_system_default = *on;
                state.settings.follow_system_default = *on;
                self.persist_settings();
                self.device_priority_changed();
            }
            A::SetLanguage(choice) => {
                // Live: every view asks `i18n::tr` on every frame, so the swap is visible on the
                // next one. The PipeWire node descriptions keep the language they were created
                // in — rebuilding both nodes for a caption would drop the audio for a moment.
                self.settings.choose_language(choice.as_deref());
                i18n::set_language(self.settings.effective_language());
                self.language_changed();
                // A line of a few seconds, made in the language before.
                state.set_browser_message(None, Instant::now());
                state.settings.language.clone_from(&self.settings.language);
                state.settings.language_follows_system = self.settings.language_follows_system;
                self.persist_settings();
            }
            // From the window, which asks before a move to Everything that takes something
            // away, so the move is refused here only while Everything is not offered; the
            // slider does not offer it then either.
            A::SetWindowsParity(level) => {
                let _ = self.set_windows_parity(*level, true);
                state.settings.windows_parity = self.settings.windows_parity;
            }
            A::SetWindowsMicrophone(on) => {
                self.set_windows_microphone(*on);
                state.settings.windows_microphone = *on;
            }
            A::SetHideHelpTips(on) => {
                self.settings.hide_help_tooltips = *on;
                state.settings.hide_help_tooltips = *on;
                self.state.hide_tooltips = *on;
                self.persist_settings();
            }
            A::SetHideNotifications(on) => {
                self.settings.hide_notifications = *on;
                state.settings.hide_notifications = *on;
                self.notifier.set_hidden(*on);
                self.persist_settings();
            }
            A::SetWirePlumberHook(on) => {
                if let Err(error) = self.wireplumber.set(*on) {
                    log::warn!("CrossFX's hook in WirePlumber could not be changed: {error}");
                    self.raise_notice(tr(WIREPLUMBER_NOT_CHANGED));
                }
                state.wireplumber_hook = self.wireplumber.state();
            }
            // On a thread of its own: systemd may take up to its stop timeout to restart a
            // WirePlumber stuck on a device, and the window is not to hang meanwhile. The pane
            // learns how it went in [`App::refresh_settings_state`].
            A::RestartWirePlumber => {
                self.wireplumber.restart();
                state.wireplumber_hook = self.wireplumber.state();
            }
            A::SetLaunchOnStartup(on) => {
                // The original writes an HKCU\...\Run value; the XDG equivalent is a
                // .desktop file in ~/.config/autostart (`docs/spec/07-startup-tray.md`).
                match crate::platform::set_autostart(*on) {
                    Ok(()) => state.launch_on_startup = *on,
                    Err(err) => {
                        log::warn!("could not change the autostart entry: {err}");
                        self.raise_notice(tr("Could not change the startup setting"));
                    }
                }
            }

            // The rows are one direction's devices only (see `device_rows`), so a row is found
            // among them, never by its place in the whole list.
            A::SelectDeviceRow(row) => {
                state.selected_device = (*row < state.devices.len()).then_some(*row);
            }
            A::RemoveDevice(row) => self.remove_device_config(state, DeviceDirection::Output, *row),
            // The moved row stays the selected one, so Shift+Up can carry it on up
            // (`FxOutputPreference.cpp:238-260`, `onRowMoved`).
            A::MoveDeviceUp(row) => {
                if let Some(above) = row.checked_sub(1)
                    && self.swap_device_config(state, DeviceDirection::Output, *row, above)
                {
                    state.selected_device = Some(above);
                }
            }
            A::MoveDeviceDown(row) => {
                if self.swap_device_config(state, DeviceDirection::Output, *row, row + 1) {
                    state.selected_device = Some(row + 1);
                }
            }
            A::RemoveMicrophone(row) => {
                self.remove_device_config(state, DeviceDirection::Input, *row);
            }
            A::MoveMicrophoneUp(row) => {
                if let Some(above) = row.checked_sub(1) {
                    self.swap_device_config(state, DeviceDirection::Input, *row, above);
                }
            }
            A::MoveMicrophoneDown(row) => {
                self.swap_device_config(state, DeviceDirection::Input, *row, row + 1);
            }

            // Settings ▸ Applications (`docs/0.4.0-apps.md`): the rule is written and the routes
            // sent at once, as from the command line. The pane only offers a preset its lane's
            // store has; one deleted under the open pane is refused and the row shows the truth
            // next frame.
            A::SetAppPreset {
                app,
                direction,
                preset,
            } => {
                if let Err(err) = self.set_app_preset(app, *direction, preset.as_deref()) {
                    log::warn!("could not choose a preset for {}: {err}", app.display());
                }
                state.apps = self.app_rows();
            }
            A::ForgetApp(app) => {
                self.forget_app(app);
                state.apps = self.app_rows();
            }
            // A row of Settings ▸ Audio's list and a `.fac`, or of Settings ▸ Microphone's and a
            // voice preset: the same steps on both lanes.
            A::SetDevicePreset {
                direction,
                device,
                preset,
            } => {
                // By the name the row showed, and only one the lane's own store still has: an
                // index would be counted in the list as it was drawn, not as it is now, and a name
                // from the other lane's store is one the device could never load.
                let known = self
                    .store(*direction)
                    .entries()
                    .iter()
                    .any(|p| p.name == *preset);
                if known && let Some(index) = self.config_index(*direction, *device) {
                    self.settings.device_configs[index]
                        .preset
                        .clone_from(preset);
                    // The row of the device the lane is on now takes effect at once, rather than
                    // the next time the device comes back (the original's 83ccf5e,
                    // `FxOutputPreference.cpp:57-61`) — on the microphone lane as on the
                    // speakers', whichever of the two the window edits.
                    let node_name = self.settings.device_configs[index].device_id.clone();
                    if self
                        .state
                        .device_for(*direction)
                        .is_some_and(|in_use| in_use.name == node_name)
                    {
                        self.bring_back_device_preset(*direction, &node_name);
                    }
                    self.device_configs_changed(state);
                }
            }

            A::ResetPresets => {
                self.reset_presets();
                let message = Message::presets_restored();
                self.raise_notice(message.body.clone());
                self.notify(message);
            }

            A::OpenUrl(url) => {
                self.open_link(url);
            }
            A::GetVbCable => {
                self.open_vb_cable_page();
            }
            A::PickMicrophone(id) => {
                self.pick_microphone(id);
                state.settings.audio_input_mode = self.settings.audio_input_mode.clone();
            }
            A::MicrophoneNeedsCable => {
                state.tab = crossfx_ui::dialogs::settings::SettingsTab::Experimental;
                state.experimental_audio_tab = crossfx_ui::dialogs::settings::AudioTab::Input;
                if self.microphone_needs_cable_now() {
                    self.say_microphone_needs_cable();
                }
            }
            A::ShowThirdPartyNotices => self.show_third_party_notices(),
            A::SetUpdateCheck(on) => {
                self.set_update_check(*on);
                state.settings.update_check = Some(*on);
            }
            A::CheckForUpdates => self.check_for_updates(),
            A::OpenNewRelease => self.open_new_release(),
            A::SaveDiagnostics => self.save_diagnostics(),
            A::Font(action) => {
                if crate::fonts::act(action, &mut self.settings, state) {
                    self.persist_settings();
                }
            }

            // The microphone pane (0.4.0 design §1.4). Each is written, saved, and published to
            // the voice chain at once, whichever lane the window is editing.
            A::SetNoiseSuppression(choice) => {
                self.settings.noise_suppression = *choice;
                state.settings.noise_suppression = *choice;
                self.microphone_setting_changed();
            }
            A::SetDenoiseChannels(choice) => {
                self.settings.denoise_channels = *choice;
                state.settings.denoise_channels = *choice;
                self.microphone_setting_changed();
            }
            A::SetDeEsserMode(mode) => {
                self.settings.deesser_mode = *mode;
                state.settings.deesser_mode = *mode;
                self.microphone_setting_changed();
            }
            A::SetDereverb(level) => {
                self.settings.dereverb = *level;
                state.settings.dereverb = *level;
                self.microphone_setting_changed();
            }
            A::SetEchoCancel(on) => {
                // The user's own choice from now on, also where it is on by default (Windows).
                self.settings.choose_echo_cancel(*on);
                state.settings.echo_cancel = *on;
                state.settings.echo_cancel_chosen = self.settings.echo_cancel_chosen;
                // A module (Linux) or a canceller (Windows) the audio thread runs, not a stage in
                // the snapshot; it answers with `AudioToUi::EchoCancel`, which is how
                // "unavailable" reaches the pane.
                if let Some(engine) = &self.engine {
                    engine.send(UiToAudio::SetEchoCancel(*on));
                }
                self.microphone_setting_changed();
            }
            A::SetEchoReference(pick) => {
                self.settings.echo_reference.clone_from(pick);
                state.settings.echo_reference.clone_from(pick);
                // The engine re-chooses the far end and restarts the microphone if it moved.
                if let Some(engine) = &self.engine {
                    engine.send(UiToAudio::SetEchoReference(pick.clone()));
                }
                self.persist_settings();
            }
            A::SetEchoListening(choice) => {
                self.settings.echo_listening = *choice;
                state.settings.echo_listening = *choice;
                if let Some(engine) = &self.engine {
                    engine.send(UiToAudio::SetEchoListening(*choice));
                }
                self.persist_settings();
            }
            A::SetPcSoundInMic(on) => {
                self.settings.pc_sound_in_mic = *on;
                state.settings.pc_sound_in_mic = *on;
                self.state.pc_sound_on = *on;
                if !*on {
                    self.state.pc_sound_running = false;
                    self.state.pc_sound_trouble = None;
                    self.pc_sound_detail.clear();
                }
                if let Some(engine) = &self.engine {
                    engine.send(UiToAudio::SetPcSoundInMic(*on));
                }
                self.note_pc_sound();
                self.persist_settings();
            }

            // Settings ▸ Browser (item 3.10, design §5.2): the speed settings go the way the
            // selector's and the menus' go, saved once per batch; the pane's copy follows at once.
            A::SetSpeedModesShown(shown) => {
                self.handle(&[UiAction::SetSpeedModesShown(*shown)]);
                self.copy_speed_settings(state);
            }
            A::SetSpeedRate { mode, hundredths } => {
                self.handle(&[UiAction::SetSpeedRate(
                    *mode,
                    crossfx_ui::speed::from_hundredths(*hundredths),
                )]);
                self.copy_speed_settings(state);
            }
            A::SetReverbStrength(percent) => {
                self.handle(&[UiAction::SetReverbStrength(*percent)]);
                self.copy_speed_settings(state);
            }
            A::SetReverbConfig(config) => {
                self.set_reverb_config(*config);
                self.copy_speed_settings(state);
            }
            A::SetSpeedRemember(on) => {
                self.handle(&[UiAction::SetSpeedRemember(*on)]);
                self.copy_speed_settings(state);
            }
            A::SetSpeedKeepPitch(..)
            | A::SetSpeedWideRange(..)
            | A::SetModeReverb { .. }
            | A::AddSiteRule { .. }
            | A::SetSiteRuleMode(..)
            | A::SetSiteRuleRate(..)
            | A::RemoveSiteRule(..)
            | A::SetPageBadge(..)
            | A::SetPageHoldRate(..)
            | A::SetPageKey(..)
            | A::UseSuggestedPageKeys
            | A::ClearPageKeys => {
                self.change_speed_extras(action);
                self.copy_speed_settings(state);
            }
            A::PickSpeedMode(mode) => state.speed_pick = Some(*mode),
            // The line under the buttons speaks of the connection as the button met it: the pane
            // takes that in now, so that only a later change takes the line down (review ua6).
            A::InstallBrowserScript => {
                let message = self
                    .install_browser_script()
                    .err()
                    .map(|err| self.browser_button_failed(&err));
                state.set_browser_message(message, Instant::now());
                state.browser.clone_from(&self.state.browser);
            }
            A::CheckBrowserScript => {
                let message = self
                    .check_browser_script()
                    .err()
                    .map(|err| self.browser_button_failed(&err));
                state.set_browser_message(message, Instant::now());
                state.browser.clone_from(&self.state.browser);
            }
            A::CopyBrowserLink => {
                let message = match self.browser_link(crate::browser::NonceKind::Link) {
                    Ok(url) => {
                        state.browser_clipboard = Some(url);
                        tr(LINK_COPIED)
                    }
                    Err(err) => self.browser_button_failed(&err),
                };
                state.set_browser_message(Some(message), Instant::now());
                state.browser.clone_from(&self.state.browser);
            }

            // Settings ▸ Assistant (MCP): the consent switch takes effect at once; the copy
            // button hands the snippet to the window layer and shows "Configuration copied".
            A::SetMcpEnabled(on) => {
                self.settings.mcp_enabled = *on;
                state.settings.mcp_enabled = *on;
                self.persist_settings();
            }
            A::CopyMcpConfig => {
                let snippet = self.mcp_config_snippet();
                state.mcp_snippet.clone_from(&snippet);
                state.mcp_clipboard = Some(snippet);
                state.set_mcp_copied(Instant::now());
            }

            // Settings ▸ Experimental ▸ «Режим звука» (item 3.5): the choice is saved and sent to
            // the engine, which resolves it and answers; the pane's copy follows at once. The
            // Details dialog is a state of the pane alone.
            A::SetAudioMode(mode) => {
                self.set_audio_mode(mode.clone());
                state.settings.audio_mode = mode.clone();
            }
            A::ShowModeDetails(entry) => state.mode_details = Some(*entry),
            A::CloseModeDetails => state.mode_details = None,
            A::SetAudioTab(tab) => {
                state.experimental_audio_tab = *tab;
                state.mode_details = None;
                state.input_mode_details = None;
            }
            A::SetAudioInputMode(mode) => {
                self.set_audio_input_mode(mode.clone());
                state.settings.audio_input_mode = mode.clone();
            }
            A::InputApoSetUp => {
                self.start_input_apo_set_up();
                state.modes = self.modes_pane();
            }
            A::InputApoRepair => {
                self.start_input_apo_repair();
                state.modes = self.modes_pane();
            }
            A::InputApoRemove => {
                self.start_input_apo_remove();
                state.modes = self.modes_pane();
            }
            // The options of the effect on one device. A tick is only kept; the dialog's own
            // button is the user's Yes, and the administrator prompt follows it.
            A::OpenEffectSetup(side) => {
                state.mode_details = None;
                state.input_mode_details = None;
                self.open_effect_setup(*side);
                self.copy_effect_setup(state);
            }
            A::EffectSetup(action) => {
                use crossfx_ui::dialogs::effect_setup::EffectSetupAction as E;
                match action {
                    E::Close => self.close_effect_setup(),
                    E::Tick(consent) => self.tick_effect_setup(*consent),
                    E::Apply => self.apply_effect_setup(),
                    E::Reread => self.reread_effect_setup(),
                    // The pane asks for the removal by its own action, with its question.
                    E::Remove => {}
                }
                self.copy_effect_setup(state);
                state.modes = self.modes_pane();
            }
            A::ShowInputDetails(entry) => state.input_mode_details = Some(*entry),
            A::CloseInputModeDetails => state.input_mode_details = None,
            // The window asks its confirmation before these reach here (rev 4 R4-D42); the
            // action itself starts the elevated helper on its own thread.
            A::ApoSetUp => {
                self.start_apo_set_up();
                state.modes = self.modes_pane();
            }
            A::ApoRepair => {
                self.start_apo_repair();
                state.modes = self.modes_pane();
            }
            A::ApoRemove => {
                self.start_apo_remove();
                state.modes = self.modes_pane();
            }
            A::RemoveDriver => {
                self.start_driver_remove();
                state.modes = self.modes_pane();
            }
            A::InstallDriver => {
                // An explicit click on the driver install action settles the once-only offer,
                // even if the administrator prompt is then cancelled or the helper fails.
                self.note_driver_offer_clicked();
                self.start_driver_install();
                state.modes = self.modes_pane();
            }

            // The dialog "Device effects": a state of the pane, and nothing of Windows is changed.
            A::ShowDeviceEffects => state.device_effects_open = true,
            A::CloseDeviceEffects => state.device_effects_open = false,
            // The dialog "Cable names".
            A::ShowCableNames => state.cable_names_open = true,
            A::CloseCableNames => state.cable_names_open = false,
            A::SetCableNames(wish) => {
                self.set_cable_names(*wish);
                state.settings.cable_names = wish.names;
                state.settings.cable_names_bare = wish.bare;
                state.cable_names = self.cable_names_pane();
            }
            A::ChangeCableNamesAsAdministrator => {
                self.change_cable_names_as_administrator();
                state.cable_names = self.cable_names_pane();
            }
            A::KeepDeviceEffect(finding) => {
                self.keep_device_effect(finding);
                state.device_effects = self.device_effects_pane();
            }
            A::LevelOutput(device) => self.level_output(device.clone()),
            A::StopLevelling(device) => self.stop_levelling(device.clone()),
            A::OpenWindowsSettings(device, direction) => {
                self.open_windows_settings(device, *direction);
            }

            // The window layer owns these: it has the viewport, the hotkey example is a
            // dialog-local hint, and the changelog and the calibration wizard are panes of their
            // own.
            A::RecordHotkey(command) => self.record_hotkey(*command),
            A::SetUpHotkeys => self.set_up_hotkeys(),
            A::ShowHotkeyExample
            | A::ShowChangelog
            | A::OpenCalibration
            | A::OpenOutputCalibration
            | A::Close => {}
        }
    }

    /// Swap two rows of `direction`'s priority list — two devices' places in `device_configs`,
    /// whatever entries of the other direction sit between them. Returns whether both rows exist.
    fn swap_device_config(
        &mut self,
        state: &mut crossfx_ui::dialogs::settings::SettingsState,
        direction: DeviceDirection,
        a: usize,
        b: usize,
    ) -> bool {
        let (Some(a), Some(b)) = (
            self.config_index(direction, a),
            self.config_index(direction, b),
        ) else {
            return false;
        };
        self.settings.device_configs.swap(a, b);
        self.device_configs_changed(state);
        true
    }

    /// Forget a device the list shows at `row` (`FxOutputPreference.cpp:262-272`). The pane
    /// offers the ✕ only for a device that is not there; one that is comes back at the bottom of
    /// the list, or the top, with the next device list, as the original's would.
    fn remove_device_config(
        &mut self,
        state: &mut crossfx_ui::dialogs::settings::SettingsState,
        direction: DeviceDirection,
        row: usize,
    ) {
        if let Some(index) = self.config_index(direction, row) {
            self.settings.device_configs.remove(index);
            self.device_configs_changed(state);
        }
    }

    /// `--forget-device` and D-Bus `ForgetDevice` (0.4.0 audit #34): what the ✕ beside a row of
    /// Settings ▸ Audio's and Settings ▸ Microphone's priority lists does, by name — the entries of
    /// either lane with that `node.name`, or, when none has it, that description, whose devices
    /// PipeWire does not have now. Their rank and the preset remembered for them go with them.
    /// Returns the descriptions forgotten.
    ///
    /// A connected device is refused rather than forgotten, as the ✕ is not drawn for one: the
    /// next device list would add it back at the bottom, having lost its preset for nothing. So is
    /// every name before the first device list, when nothing is known to be connected — which a
    /// caller rarely meets: the pump holds a forwarded line with a `--forget-device` in it until
    /// that list is in (`main`'s `Runtime`, [`crate::commands::waits_for_the_device_list`]), and
    /// with no CrossFX running `main` forgets the name from the settings file instead
    /// ([`crate::commands::forget_in_the_settings_file`]). An open
    /// Settings pane shows the list as it is now on its next frame
    /// ([`App::refresh_settings_state`]).
    ///
    /// # Errors
    ///
    /// [`ForgetRefusal`], and nothing is changed.
    pub fn forget_device(&mut self, name: &str) -> Result<Vec<String>, ForgetRefusal> {
        if !self.has_seen_devices() {
            return Err(ForgetRefusal::NotListedYet {
                name: name.to_owned(),
            });
        }
        let devices = &self.state.devices;
        let forgotten = forget_device_in(&mut self.settings, name, |config| {
            devices
                .iter()
                .any(|d| d.direction == config.direction && d.name == config.device_id)
        })?;
        self.persist_settings();
        self.device_priority_changed();
        Ok(forgotten)
    }

    fn persist_settings(&mut self) {
        // The saved choice is mirrored in the paper record at every settings save (rev 3 §4.3).
        self.note_mode_record();
        // A10 also follows a settings save that switches the microphone processing off while
        // APO mode is effective (once per run, never a modal).
        self.maybe_apo_calls_notice();
        #[cfg(test)]
        if let Some(path) = self.settings_file.clone() {
            if let Err(err) = self.settings.save_to(&path) {
                self.save_failed(&path, &err);
            }
            return;
        }
        if self.persist
            && let Err(err) = self.settings.save()
        {
            log::warn!("could not save settings: {err}");
            self.save_failed(&Settings::config_path(), &err);
        }
    }

    /// A microphone setting moved: save it, and publish the voice chain with it applied.
    fn microphone_setting_changed(&mut self) {
        self.persist_settings();
        self.sync_params_from_state();
    }

    /// Bring the Settings pane's live fields up to date — what the audio thread has said about the
    /// echo canceller since the pane opened, whether there is still a microphone to calibrate, and
    /// a noise-suppression level `--noise-suppression` set while it was open. The host calls this
    /// every frame the pane is open; everything else in the pane's working copy changes only
    /// through [`App::handle_settings`].
    pub fn refresh_settings_state(&self, state: &mut SettingsState) {
        state.cable_missing = self.cable_missing;
        state.capture_microphone = self.apo_microphone_snapshot().cloned();
        state.capture_apo_supported = self.capture_apo_supported();
        state.audio_input.clone_from(&self.audio_input);
        state.hotkeys = self.hotkey_pane();
        state.updates = self.updates_pane();
        state.diagnostics = self.diagnostics_pane();
        // Before the rows: a row's preset is an index into this list, counted in the live
        // store's order, and a save, rename or delete from the command line or D-Bus while the
        // pane is open moves the names under it. A stale list would show a row one name and bind
        // another to it.
        let names = self.device_preset_names(DeviceDirection::Output);
        if state.presets != names {
            state.presets = names;
        }
        // The same for the microphones' rows and the Applications pane's input combos, and for
        // its rows: a preset saved, renamed or deleted anywhere, an application starting or
        // stopping, show while it is open.
        let voices = self.device_preset_names(DeviceDirection::Input);
        if state.input_presets != voices {
            state.input_presets = voices;
        }
        let apps = self.app_rows();
        if state.apps != apps {
            state.apps = apps;
        }
        state.can_reset_presets = self.can_reset_presets();
        crate::fonts::refresh(state);
        // A restart of WirePlumber asked for from the pane, over.
        if let Some(hook) = self.wireplumber.restart_settled() {
            state.wireplumber_hook = hook;
        }
        self.refresh_device_rows(state);
        state.quiet_output = Some(self.quiet_output_row(Instant::now()));
        state.output_calibration = self.output_calibration_tip();
        state.echo_cancel_running = self.state.echo_cancel_running;
        state.pc_sound_running = self.state.pc_sound_running;
        state.settings.pc_sound_in_mic = self.settings.pc_sound_in_mic;
        state.pc_sound_trouble = self.state.pc_sound_trouble;
        // The one microphone setting the command line and D-Bus can change under an open pane.
        state.settings.noise_suppression = self.settings.noise_suppression;
        // And the Experimental pane's slider, which `--windows-parity` and D-Bus move too.
        state.settings.windows_parity = self.settings.windows_parity;
        // Settings ▸ Browser says so while it is off, whoever turned it off.
        state.settings.power = self.state.power;
        state.echo_cancel_trouble = self.state.echo_cancel_trouble;
        // The playback devices "Echo reference" offers, as the device list has them now.
        let references = self.echo_references();
        if state.echo_references != references {
            state.echo_references = references;
        }
        // Picking a microphone also records 1.0's switch on Windows (`Settings::windows_microphone`),
        // so the pane's copy follows; it decides nothing in 1.1.
        state.settings.windows_microphone = self.settings.windows_microphone;
        state.input_processing = self.state.input_active;
        state.has_microphone = self.microphone_description().is_some()
            || self
                .apo_microphone_snapshot()
                .is_some_and(|snapshot| snapshot.path == "apo" && snapshot.endpoint.is_some());
        state.calibrated_another_microphone = self.calibrated_another_microphone();
        state.capture_changed = self.capture_changed();
        state.own_calibrated_preset = self.own_calibrated_preset();
        // Settings ▸ Browser: the speed settings, which the selector, the menus, the trays, the
        // command line and D-Bus change under an open pane too, and what the browser script does.
        self.copy_speed_settings(state);
        // The line under the Browser tab's buttons goes after a while, or with the connection it
        // spoke of (review ua6); the window wakes for it through `browser_message_at`.
        state.refresh_browser(&self.state.browser, Instant::now());
        // Settings ▸ Assistant (MCP): the snippet for this executable and the consent switch's
        // current value; "Configuration copied" goes after its two seconds.
        if state.mcp_snippet.is_empty() {
            state.mcp_snippet = self.mcp_config_snippet();
        }
        state.settings.mcp_enabled = self.settings.mcp_enabled;
        state.refresh_mcp_copied(Instant::now());
        // Settings ▸ Experimental ▸ «Режим звука»: the choice and what the engine made of it.
        self.copy_audio_mode(state);
        self.copy_effect_setup(state);
        if state.device_effects_open {
            state.device_effects = self.device_effects_pane();
        }
        state.cable_names = self.cable_names_pane();
        // A calibration applied while the pane is open is the pane's last-calibration line.
        if state.settings.calibration != self.settings.calibration {
            state
                .settings
                .calibration
                .clone_from(&self.settings.calibration);
        }
    }

    /// What Settings ▸ Microphone ▸ "Echo reference" offers after "Automatic": the real playback
    /// devices the engine lists (a cable is no device anybody hears), by their IDs, and the saved
    /// pick when the list does not carry it now — named as the device memory names it, or by its
    /// ID — so that the closed box can show it and the list can give it back. Empty where the
    /// platform has no such choice ([`crossfx_core::Platform::echo_reference`]).
    #[must_use]
    pub fn echo_references(&self) -> Vec<crossfx_ui::dialogs::settings::EchoReferenceChoice> {
        use crossfx_ui::dialogs::settings::EchoReferenceChoice;
        if !crossfx_core::PLATFORM.echo_reference {
            return Vec::new();
        }
        let mut choices: Vec<EchoReferenceChoice> = self
            .state
            .devices
            .iter()
            .filter(|device| device.direction == DeviceDirection::Output && !device.is_virtual)
            .map(|device| EchoReferenceChoice {
                id: device.name.clone(),
                label: device.description.clone(),
            })
            .collect();
        if let Some(pick) = self.settings.echo_reference.as_deref()
            && !choices.iter().any(|choice| choice.id == pick)
        {
            let label = self
                .settings
                .device_configs
                .iter()
                .find(|config| {
                    config.direction == DeviceDirection::Output
                        && config.device_id == pick
                        && !config.device_name.is_empty()
                })
                .map_or(pick, |config| config.device_name.as_str());
            choices.push(EchoReferenceChoice {
                id: pick.to_owned(),
                label: label.to_owned(),
            });
        }
        choices
    }

    /// The description of the microphone the input lane is attached to, which the calibration
    /// wizard shows under its title, or `None` while the lane has no microphone.
    ///
    /// What the engine says the lane is on ([`App::attached`]), not the combo: the wizard measures
    /// the lane's own meters, and a microphone that has been picked but not attached yet has none.
    #[must_use]
    pub fn microphone_description(&self) -> Option<&str> {
        let attached = self.attached(DeviceDirection::Input)?;
        if self.cable_missing && !self.capture_microphone_pickable() {
            return None;
        }
        self.state
            .devices
            .iter()
            .find(|device| device.direction == DeviceDirection::Input && device.name == attached)
            .map(|device| device.description.as_str())
    }
}

// =============================================================================================
// The calibration wizard (0.4.0 design §8)
// =============================================================================================

impl App {
    /// The input lane as the wizard sees it: the microphone the engine says it is attached to, as
    /// the device list describes it, whether it is processing, its channels, and `meters`.
    fn calibration_lane<'a>(&'a self, meters: &'a Meters, playing: bool) -> Lane<'a> {
        use calibration::{Capture, MicrophoneKind};
        let device = self.attached(DeviceDirection::Input).and_then(|attached| {
            self.state.devices.iter().find(|device| {
                device.direction == DeviceDirection::Input && device.name == attached
            })
        });
        let facts = device.and_then(|device| self.facts_of(&device.name));
        let capture_apo = self
            .apo_microphone_snapshot()
            .filter(|snapshot| snapshot.path == "apo")
            .map(|snapshot| calibration::CaptureApo {
                active: true,
                raw_supported: snapshot.raw_supported,
            });
        Lane {
            microphone: device.map(|device| (device.name.as_str(), device.description.as_str())),
            bluetooth: facts.is_some_and(|facts| facts.bluetooth),
            kind: if device.is_some_and(|device| device.form_factor == "headset") {
                MicrophoneKind::Headset
            } else if facts.is_some_and(|facts| facts.built_in) {
                MicrophoneKind::BuiltIn
            } else {
                MicrophoneKind::Unknown
            },
            capture: Capture {
                raw: facts.and_then(|facts| facts.raw),
                level_db: facts.and_then(|facts| facts.level_db),
            },
            // In the capture APO path the lane also counts as processing while the effect does:
            // only a stream of CrossFX's own says how it opened the microphone, and only that one
            // is measured.
            processing: self.state.input_active
                && (capture_apo.is_none()
                    || self
                        .audio_status_for(DeviceDirection::Input)
                        .capture_raw
                        .is_some()),
            channels: self.audio_status_for(DeviceDirection::Input).channels,
            meters,
            playing,
            pinned_denoise: self.settings.noise_suppression.level(),
            capture_apo,
        }
    }

    /// What the engine knows of the microphone `name`, if the input lane is on it.
    fn facts_of(&self, name: &str) -> Option<&crossfx_core::messages::MicrophoneFacts> {
        self.microphone_facts
            .as_ref()
            .filter(|facts| facts.node_name == name)
    }

    /// Whether the computer plays something now that a microphone in the room may hear, as the
    /// output lane's meters or the echo canceller's far end have it: not through headphones, and
    /// not to a device that is muted or at 0 %.
    fn computer_is_heard(&self, output: &Meters, input: &Meters) -> bool {
        /// -50 dBFS.
        const HEARD: f32 = 0.003;
        // A lane that does not run leaves its last meters standing.
        let lane = lane_running(&self.state, DeviceDirection::Output)
            && output.peak_left.max(output.peak_right) > HEARD;
        let far_end =
            lane_running(&self.state, DeviceDirection::Input) && input.far_end_peak > HEARD;
        if !lane && !far_end {
            return false;
        }
        let silent = self
            .real_output
            .as_ref()
            .and_then(|output| output.levels)
            .is_some_and(|levels| levels.silent().is_some());
        let attached = self.attached(DeviceDirection::Output);
        let on_the_ears = self
            .state
            .devices
            .iter()
            .find(|device| {
                device.direction == DeviceDirection::Output
                    && attached.map_or(device.is_default, |attached| device.name == attached)
            })
            .is_some_and(|device| matches!(device.form_factor.as_str(), "headphone" | "headset"));
        !silent && !on_the_ears
    }

    /// Settings ▸ Microphone ▸ "Calibrate microphone…": open the wizard on its introduction, for
    /// the microphone the input lane is attached to. Returns whether the wizard is open — not
    /// without a microphone, which is when the pane's button is disabled.
    pub fn open_calibration(&mut self) -> bool {
        if self.calibration.is_none() {
            let meters = Meters::default();
            let lane = self.calibration_lane(&meters, false);
            if lane.microphone.is_none() {
                return false;
            }
            let wizard = CalibrationState::open(&lane, Instant::now());
            self.calibration = Some(wizard);
        }
        true
    }

    /// Whether the calibration wizard is open.
    #[must_use]
    pub const fn calibration_open(&self) -> bool {
        self.calibration.is_some()
    }

    /// Whether the wizard is waking the microphone, measuring or analysing: the window should
    /// redraw at the meters' pace, for the countdown and the live level.
    #[must_use]
    pub fn calibration_is_live(&self) -> bool {
        self.calibration
            .as_ref()
            .is_some_and(CalibrationState::is_live)
    }

    /// What the wizard draws now, while it is open.
    #[must_use]
    pub fn calibration_view(&self) -> Option<CalibrationView> {
        self.calibration_view_at(Instant::now())
    }

    pub(crate) fn calibration_view_at(&self, now: Instant) -> Option<CalibrationView> {
        self.calibration.as_ref().map(|wizard| CalibrationView {
            // Windows has a page for the microphone; on Linux the advice stands alone.
            device_settings: cfg!(windows)
                && wizard
                    .advice()
                    .is_none_or(calibration::Advice::is_about_the_level),
            ..wizard.view(now)
        })
    }

    /// What the user pressed in the wizard: Start and Retry begin a run, Apply writes the result
    /// and closes, Cancel and Close let the microphone go and close, and the button under the
    /// advice opens the microphone's page in Windows' settings, where the user changes its level:
    /// CrossFX never does.
    pub fn handle_calibration(&mut self, action: CalibrationAction) {
        self.calibration_action_at(action, Instant::now());
    }

    pub(crate) fn calibration_action_at(&mut self, action: CalibrationAction, now: Instant) {
        match action {
            CalibrationAction::Start | CalibrationAction::Retry => {
                if let Some(wizard) = self.calibration.as_mut() {
                    let commands = wizard.start(now);
                    self.carry_out_calibration(commands);
                }
            }
            CalibrationAction::Cancel | CalibrationAction::Close => self.cancel_calibration(),
            CalibrationAction::OpenDeviceSettings => {
                let node = self
                    .calibration
                    .as_ref()
                    .map(|wizard| wizard.microphone().node_name.clone());
                if let Some(node) = node {
                    self.open_windows_settings(&node, DeviceDirection::Input);
                }
            }
            CalibrationAction::Apply => {
                let Some(result) = self
                    .calibration
                    .as_ref()
                    .and_then(CalibrationState::result)
                    .cloned()
                else {
                    return;
                };
                // A result that could not be written leaves the wizard on it, with the notice
                // that says why, so Close is still the user's to press.
                if self.apply_calibration(&result) {
                    self.cancel_calibration();
                }
            }
        }
    }

    /// Close the wizard, letting go of the microphone if it was being held: Cancel at any phase,
    /// the window going away, the application quitting.
    pub fn cancel_calibration(&mut self) {
        if let Some(mut wizard) = self.calibration.take() {
            let commands = wizard.cancel();
            self.carry_out_calibration(commands);
        }
    }

    /// One look at the input lane for an open wizard, from [`App::poll_audio`].
    fn drive_calibration(&mut self, now: Instant, meters: &Meters, playing: bool) {
        let Some(mut wizard) = self.calibration.take() else {
            return;
        };
        let commands = wizard.tick(now, &self.calibration_lane(meters, playing));
        self.calibration = Some(wizard);
        self.carry_out_calibration(commands);
    }

    /// Tell the engine what the wizard asked for. Its hold on the microphone is one of two, and
    /// goes to the engine with the other ([`App::hold_microphone_as_needed`]).
    fn carry_out_calibration(&mut self, commands: Vec<CalibrationCommand>) {
        for command in commands {
            match command {
                CalibrationCommand::KeepInputAwake(awake) => {
                    self.wizard_holds_microphone = awake;
                    self.hold_microphone_as_needed();
                }
                CalibrationCommand::CaptureMeasurement(on) => {
                    self.send(UiToAudio::CaptureMeasurement(on));
                }
                CalibrationCommand::ResetCaptureStats => {
                    if let Some(engine) = &self.engine {
                        engine.send_event(DeviceDirection::Input, DspEvent::ResetCaptureStats);
                    }
                }
                CalibrationCommand::HoldCaptureApo { token, hold } => {
                    self.send(UiToAudio::HoldCaptureApo { token, hold });
                }
            }
        }
    }

    /// The window came up (`true`) or went away (`false`): `main.rs` says so around each run of
    /// one. While it is up, the Pro view's microphone meters may be in sight, and they hold the
    /// microphone awake (`App::hold_microphone_as_needed`).
    pub fn set_window_shown(&mut self, shown: bool) {
        self.window_shown = shown;
        // Each window comes up out of the minimised state, and one gone is not minimised.
        self.window_minimised = false;
        self.set_window_focused(false);
        // A window that comes or goes has no row recording.
        self.poll_hotkeys(false);
        self.hold_microphone_as_needed();
        if shown {
            // A notice raised out of sight (N11, R11's N4, A9) comes up with the window, and a
            // standing one (N1-N3, N8, N10) stands again.
            self.driver_window_in_sight();
        }
    }

    /// The window went into the minimised state (`true`) or came back out of it (`false`). A
    /// change made while it is minimised is not on screen, so its notice is an alert
    /// (`App::notify`), and the microphone is not held for meters nobody sees.
    pub fn set_window_minimised(&mut self, minimised: bool) {
        self.window_minimised = minimised;
        if minimised {
            // A test sound of the calibration window stops with the window out of sight.
            self.interrupt_output_calibration();
            self.poll_hotkeys(false);
            self.forget_the_notices_read();
        }
        self.hold_microphone_as_needed();
        if !minimised && self.window_shown {
            // Back in sight: what was kept for it comes up (pb8).
            self.driver_window_in_sight();
        }
    }

    /// The window has the focus, or lost it: said with every frame.
    pub fn set_window_focused(&mut self, focused: bool) {
        let was = self.window_focused;
        self.window_focused = focused;
        if was && !focused {
            self.apps.last_focus_lost = Some(Instant::now());
            self.forget_the_notices_read();
        }
    }

    /// Whether the microphone meters are in sight: the window is up in the Pro view, editing a
    /// microphone lane that is on, with the power on — the readout strip under the equalizer,
    /// which reads the input lane's meters (0.4.0 design §1.4).
    fn meters_watch_the_microphone(&self) -> bool {
        self.in_sight()
            && self.state.view == ViewMode::Pro
            && self.state.direction == DeviceDirection::Input
            && self.state.power
            && self.settings.lane_enabled(DeviceDirection::Input)
    }

    /// Hold the microphone awake while the calibration wizard or the microphone meters need its
    /// signal, and let it sleep once neither does (U9, U19).
    ///
    /// The input lane's capture stream is passive, so the microphone runs only while something
    /// records from CrossFX (Input): with nobody recording, the wizard would measure nothing and
    /// the strip would stand still on the last buffer. The engine's one switch for it,
    /// [`UiToAudio::KeepInputAwake`], has the engine record its own source, which also switches a
    /// Bluetooth headset to its call profile; the two needs share it, so it is said once when the
    /// first of them starts and once when the last of them ends.
    fn hold_microphone_as_needed(&mut self) {
        // An `in_lane` detour and any `handle` inside it temporarily show another lane; the hold
        // is recomputed once the edit lane is back, so the microphone is never dropped and taken
        // again just because an action on the other lane passed through.
        if self.in_lane_depth > 0 {
            return;
        }
        // Not while the elevated helper runs: it does not restart the audio service, which would
        // load the effect anew, while anybody records.
        let hold =
            !self.apo_busy && (self.wizard_holds_microphone || self.meters_watch_the_microphone());
        if hold != self.microphone_held {
            self.microphone_held = hold;
            self.send(UiToAudio::KeepInputAwake(hold));
        }
        let asked = !self.apo_busy && self.input_meters_watched;
        if asked != self.input_meters_asked {
            self.input_meters_asked = asked;
            self.send(UiToAudio::WatchInputMeters(asked));
        }
    }

    /// Whether anybody outside the window reads the microphone's meters now: a `--watch --meters`
    /// stream, said with every tick ([`crate::events::fan_out`]).
    ///
    /// Not the hold of `App::hold_microphone_as_needed`: a status bar is no reason to switch the
    /// microphone on. In the APO mode the effect is asked to measure what some program records
    /// anyway; it does not measure unasked, and only the window used to ask.
    pub fn watch_input_meters(&mut self, watched: bool) {
        self.input_meters_watched = watched;
        self.hold_microphone_as_needed();
    }

    /// The microphone the input lane is about: the one the engine says it is on, or the one picked
    /// while it is on none.
    fn lane_microphone(&self) -> Option<&AudioDevice> {
        self.attached(DeviceDirection::Input)
            .and_then(|attached| {
                self.state.devices.iter().find(|device| {
                    device.direction == DeviceDirection::Input && device.name == attached
                })
            })
            .or_else(|| self.state.device_for(DeviceDirection::Input))
    }

    /// Whether the last calibration was of another microphone than the lane's, so that its numbers
    /// say nothing about this one. Not while there is no microphone they could be taken for.
    ///
    /// By the record's ID or the name of its preset: Windows may give a microphone plugged in again
    /// another ID.
    fn calibrated_another_microphone(&self) -> bool {
        self.settings
            .calibration
            .as_ref()
            .zip(self.lane_microphone())
            .is_some_and(|(record, microphone)| {
                record.device != microphone.name
                    && record.preset != calibration::calibrated_preset_name(&microphone.description)
            })
    }

    /// Whether the lane's microphone is captured otherwise than when it was calibrated.
    fn capture_changed(&self) -> bool {
        let facts = self
            .lane_microphone()
            .and_then(|microphone| self.facts_of(&microphone.name));
        self.settings
            .calibration
            .as_ref()
            .zip(facts)
            .is_some_and(|(record, facts)| record.capture_changed(facts.raw, facts.level_db))
    }

    /// The calibrated preset of the lane's microphone, if it has been made: only the last
    /// calibration's numbers are kept, but every microphone's preset is.
    fn own_calibrated_preset(&self) -> Option<String> {
        let name = calibration::calibrated_preset_name(&self.lane_microphone()?.description);
        self.voice_presets
            .find(&name)
            .is_some_and(|entry| entry.source == crossfx_preset::PresetSource::User)
            .then_some(name)
    }

    /// Whether the input lane is still on `measured`, and so is the pick a preset would be
    /// remembered for. A microphone plugged in again may have another ID: one with the same name
    /// is taken for it once the measured one is gone from the list.
    fn input_lane_is_on(&self, measured: &calibration::Microphone) -> bool {
        let listed = self.state.devices.iter().any(|device| {
            device.direction == DeviceDirection::Input && device.name == measured.node_name
        });
        let is_it = |device: &AudioDevice| {
            device.name == measured.node_name
                || (!listed && device.description == measured.description)
        };
        self.attached(DeviceDirection::Input).is_some()
            && self.lane_microphone().is_some_and(is_it)
            && self
                .state
                .device_for(DeviceDirection::Input)
                .is_none_or(is_it)
    }

    /// Apply: write `calibration` as the user voice preset `Calibrated — <device>` over the
    /// shipped preset it recommends, select it on the microphone's lane whichever lane the window
    /// is editing, and keep the record in the settings file. Returns whether the preset was
    /// written.
    ///
    /// A lane that has moved to another microphone since the measurement keeps its preset, and
    /// nothing is remembered for that microphone: the calibrated preset is only saved.
    ///
    /// A second calibration of the same microphone overwrites the first, keeping a `.bak`, as a
    /// save over a user preset does. A new one is refused at the user-preset cap, as Save New
    /// Preset is.
    fn apply_calibration(&mut self, calibration: &Calibration) -> bool {
        use crossfx_preset::PresetSource;

        let name = calibration::calibrated_preset_name(&calibration.microphone.description);
        let overwrite = self
            .voice_presets
            .find(&name)
            .is_some_and(|entry| entry.source == PresetSource::User);
        let user_presets = self
            .voice_presets
            .entries()
            .iter()
            .filter(|entry| entry.source == PresetSource::User)
            .count();
        if !overwrite && user_presets >= self.max_user_presets() {
            let message = Message::preset_limit_reached();
            self.raise_notice(message.body.clone());
            self.notify(message);
            return false;
        }

        let shipped = calibration.recommendation.preset;
        let base = self
            .voice_presets
            .load_saved(shipped)
            .unwrap_or_else(|err| {
                // Clean Voice's numbers under the recommended name: the calibrated preset is still
                // a whole one, and the numbers the wizard measured are the point of it.
                log::warn!("calibration: {err}; starting from the built-in voice");
                InputPreset {
                    name: shipped.to_owned(),
                    ..InputPreset::default()
                }
            });
        let preset = calibration
            .recommendation
            .preset(base, &name, calibration.description());
        if let Err(err) = self.voice_presets.save_as(&preset, &name) {
            log::warn!("could not save the calibrated preset {name}: {err}");
            self.raise_notice(tr_args("Could not save %s", &[name.as_str()]));
            return false;
        }
        // A recording application whose rule names the calibrated preset runs the new numbers.
        self.app_presets_changed();

        // A lane already on this preset, whatever its microphone, has to run what the file now
        // says.
        let select = self.input_lane_is_on(&calibration.microphone)
            || self
                .lane_preset(DeviceDirection::Input)
                .is_some_and(|(running, _)| running == name);
        self.in_lane(DeviceDirection::Input, |app| {
            app.refresh_preset_list_keeping_selection();
            if select && let Some(index) = app.state.presets.iter().position(|p| p.name == name) {
                app.select_preset(index);
            }
        });

        let measured = &calibration.measurement;
        self.record_calibration(CalibrationRecord {
            noise_floor_db: measured.floor_db,
            speech_rms_db: measured.speech_rms_db,
            speech_peak_db: measured.speech_peak_db,
            clipped_ratio: measured.clipped_ratio,
            unix_time: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
            preset: name.clone(),
            device: calibration.microphone.node_name.clone(),
            capture_raw: calibration.capture.raw,
            device_level_db: calibration.capture.level_db,
            extra: toml::Table::new(),
        });
        let message = if overwrite {
            Message::preset_overwritten(&name)
        } else {
            Message::preset_saved(&name)
        };
        self.raise_notice(message.body.clone());
        self.notify(message);
        self.save_settings_if_dirty();
        true
    }
}

/// The notice when "Smooth moves in WirePlumber" could not install the hook or take it away.
pub(crate) const WIREPLUMBER_NOT_CHANGED: &str = "Could not change WirePlumber's settings";

/// Whether CrossFX starts with the session ([`crate::platform::autostart_enabled`]).
pub use crate::platform::autostart_enabled;

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::test_support::ScratchDir;
    use crossfx_dsp::preset::ladder;

    fn headless() -> App {
        App::headless_for_tests()
    }

    fn with_presets(names: &[&str]) -> App {
        let mut app = headless();
        app.state.presets = names
            .iter()
            .map(|n| PresetEntry {
                name: (*n).to_owned(),
                factory: true,
                modified: false,
            })
            .collect();
        app.state.selected_preset = Some(0);
        app
    }

    #[test]
    fn toggling_power_reaches_the_dsp_snapshot() {
        let mut app = headless();
        assert!(app.params().power);
        app.handle(&[UiAction::TogglePower]);
        assert!(!app.state.power);
        assert!(!app.params().power);
        app.handle(&[UiAction::TogglePower]);
        assert!(app.params().power);
    }

    #[test]
    fn an_effect_slider_is_converted_from_the_gui_scale_to_the_engine_scale() {
        let mut app = headless();
        app.handle(&[UiAction::SetEffect(Effect::Bass, 10.0)]);
        assert_eq!(app.state.effect(Effect::Bass), 10.0);
        assert!((app.params().effect(Effect::Bass) - 1.0).abs() < 1e-6);

        app.handle(&[UiAction::SetEffect(Effect::Bass, 5.0)]);
        assert!((app.params().effect(Effect::Bass) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn effect_values_are_clamped_to_the_slider_range() {
        let mut app = headless();
        app.handle(&[UiAction::SetEffect(Effect::Fidelity, 99.0)]);
        assert_eq!(app.state.effect(Effect::Fidelity), 10.0);
        app.handle(&[UiAction::SetEffect(Effect::Fidelity, -5.0)]);
        assert_eq!(app.state.effect(Effect::Fidelity), 0.0);
    }

    #[test]
    fn a_band_gain_is_clamped_to_twelve_decibels_either_way() {
        let mut app = headless();
        app.handle(&[UiAction::SetBandGain(0, 99.0)]);
        assert_eq!(app.state.eq_bands[0].boost_db, 12.0);
        app.handle(&[UiAction::SetBandGain(0, -99.0)]);
        assert_eq!(app.state.eq_bands[0].boost_db, -12.0);
    }

    #[test]
    fn a_band_gain_out_of_range_is_ignored_rather_than_panicking() {
        let mut app = headless();
        app.handle(&[UiAction::SetBandGain(999, 6.0)]);
        assert!(app.state.eq_bands.iter().all(|b| b.boost_db == 0.0));
    }

    #[test]
    fn changing_a_control_marks_the_preset_modified() {
        let mut app = with_presets(&["Jazz", "Rock"]);
        assert!(!app.state.presets[0].modified);
        app.handle(&[UiAction::SetEffect(Effect::Ambience, 4.0)]);
        assert!(app.state.presets[0].modified);
    }

    #[test]
    fn the_master_gain_and_balance_are_clamped_to_twenty_decibels() {
        let mut app = headless();
        app.handle(&[UiAction::SetMasterGain(99.0), UiAction::SetBalance(-99.0)]);
        assert_eq!(app.state.master_gain_db, 20.0);
        assert_eq!(app.state.balance_db, -20.0);
        assert_eq!(app.params().master_gain_db, 20.0);
        assert_eq!(app.params().balance, -20.0);
    }

    #[test]
    fn the_filter_width_knob_is_clamped_to_its_documented_range() {
        let mut app = headless();
        app.handle(&[UiAction::SetFilterQ(9.0)]);
        assert_eq!(app.state.filter_q, 3.0);
        app.handle(&[UiAction::SetFilterQ(0.0)]);
        assert_eq!(app.state.filter_q, 1.0);
    }

    fn gains(app: &App) -> Vec<f32> {
        app.state.eq_bands.iter().map(|b| b.boost_db).collect()
    }

    fn centres(app: &App) -> Vec<f32> {
        app.state.eq_bands.iter().map(|b| b.center_hz).collect()
    }

    #[test]
    fn restoring_defaults_keeps_the_band_count_and_the_curve_and_resets_the_levels() {
        // `FxEqualizerControl::restoreDefaults` (`FxAudioControls.cpp:529-544`): leveling,
        // balance, width and gain back to their defaults. The original also goes back to ten
        // bands, and a thirty-one-band curve carried onto ten lost its detail for good, when all
        // that was asked for was the balance (0.4.0 audit R5, option A): the band count and the
        // curve stay as they are.
        let mut app = with_presets(&["Jazz"]);
        app.handle(&[
            UiAction::SetBandCount(31),
            UiAction::SetBandGain(5, 9.0),
            UiAction::SetBandGain(29, -5.0),
            UiAction::SetMasterGain(-6.0),
            UiAction::SetVolumeLeveling(3.0),
            UiAction::SetBalance(4.0),
            UiAction::SetFilterQ(2.5),
        ]);
        let curve = gains(&app);
        let ladder_before = centres(&app);
        app.handle(&[UiAction::RestoreDefaults]);

        assert_eq!(gains(&app), curve, "every band where it was");
        assert_eq!(centres(&app), ladder_before);
        assert_eq!(app.settings.num_bands, 31);
        assert_eq!(app.params().num_bands, 31);
        assert_eq!(app.state.master_gain_db, 0.0);
        assert_eq!(app.state.volume_leveling, 0.0);
        assert_eq!(app.state.balance_db, 0.0);
        assert_eq!(app.state.filter_q, 1.0);
        assert_eq!(
            (
                app.settings.master_gain,
                app.settings.volume_leveling,
                app.settings.balance,
                app.settings.filter_q
            ),
            (0.0, 0.0, 0.0, 1.0),
            "the speakers' levels are settings over every preset"
        );
    }

    #[test]
    fn restoring_defaults_on_ten_bands_is_no_edit_to_the_speakers_preset() {
        // The levels are settings, not the preset's, and ten bands stay the curve they are.
        let mut app = with_presets(&["Jazz"]);
        app.handle(&[UiAction::SetVolumeLeveling(3.0)]);
        assert!(!app.state.presets[0].modified);
        app.handle(&[UiAction::RestoreDefaults]);
        assert!(!app.state.presets[0].modified);
        assert_eq!(app.state.volume_leveling, 0.0);
    }

    #[test]
    fn changing_the_band_count_carries_the_curve_over_by_frequency() {
        // The original's 182a329 (`GraphicEqSet.cpp:200-245`): 10 → 31 used to wipe the curve flat.
        // The original carries it by position, which slid a 62.5 Hz boost down to 20 Hz; CrossFX
        // reads it by frequency (audit report #13).
        let mut app = with_presets(&["Jazz"]);
        app.handle(&[
            UiAction::SetBandGain(0, 8.0),
            UiAction::SetBandGain(4, 6.0),
            UiAction::SetBandGain(9, -4.0),
        ]);
        let ten = gains(&app);
        app.handle(&[UiAction::SetBandCount(31)]);

        assert_eq!(app.state.eq_bands.len(), 31);
        assert_eq!(gains(&app), crossfx_dsp::eq::remap_band_gains(&ten, 31));
        assert!(
            (gains(&app)[5] - 8.0).abs() < 0.2,
            "the 62.5 Hz boost stays at 63 Hz: {:?}",
            gains(&app)
        );
        assert_eq!(gains(&app)[0], 0.0, "and does not slide down to 20 Hz");
        assert_eq!(gains(&app)[29], -4.0, "the 16 kHz cut stays at 16 kHz");
        // The 31-band ISO ladder starts at 20 Hz and ends at 20 kHz.
        assert_eq!(app.state.eq_bands[0].center_hz, 20.0);
        assert_eq!(app.state.eq_bands[30].center_hz, 20000.0);
        assert_eq!(app.params().num_bands, 31);
        assert_eq!(app.params().bands().1, gains(&app).as_slice());
        assert_eq!(app.settings.num_bands, 31);
        assert!(app.state.presets[0].modified);

        // And back: read by frequency, the whole curve comes home, not only its ends (by
        // position the inner bands came back up to 2.4 dB away).
        app.handle(&[UiAction::SetBandCount(10)]);
        for (band, (back, before)) in gains(&app).iter().zip(&ten).enumerate() {
            assert!(
                (back - before).abs() < 1e-4,
                "band {band}: {back} after 10 -> 31 -> 10, {before} before"
            );
        }
        assert_eq!(centres(&app), ladder(10));
    }

    #[test]
    fn fewer_bands_keep_a_narrow_boost_at_its_height_rather_than_averaging_it() {
        // Shrinking reads the curve at the new centres (audit report #13): a boost on the 1 kHz
        // band of thirty-one, which five bands also have, survives whole, and its neighbours'
        // 0 dB does not dilute it.
        let mut app = headless();
        app.handle(&[UiAction::SetBandCount(31), UiAction::SetBandGain(17, 9.0)]);
        app.handle(&[UiAction::SetBandCount(5)]);
        assert_eq!(gains(&app), [0.0, 0.0, 9.0, 0.0, 0.0]);
    }

    #[test]
    fn a_microphone_changes_its_own_band_count_and_leaves_the_speakers_setting_alone() {
        // The band count Settings keeps is the music chain's, like the four level settings; a
        // voice preset carries its own ladder.
        let mut app = headless();
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        app.handle(&[UiAction::SetBandCount(5)]);
        assert_eq!(app.input_params().num_bands, 5);
        assert_eq!(app.settings.num_bands, 10);
        assert_eq!(
            app.params().num_bands,
            10,
            "the speakers' chain is untouched"
        );
    }

    /// A start from [`saved_settings`] with the speakers on 31 bands and their four levels off
    /// their defaults, the window then moved to the microphone and its voice preset `voice`.
    fn restoring_on_the_microphone(voice: &str) -> (App, FakeEngine, tempfile::TempDir) {
        let mut settings = saved_settings(OUT);
        settings.input_preset = voice.to_owned();
        settings.num_bands = 31;
        settings.filter_q = 2.0;
        settings.balance = 3.0;
        settings.volume_leveling = 2.0;
        let (mut app, engine, dir) = started_with(settings);
        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert_eq!(app.lane_preset(IN), Some((voice, false)));
        (app, engine, dir)
    }

    /// The speakers' side of the settings file: their band count and their four levels.
    fn speakers_settings(app: &App) -> (u32, f32, f32, f32, f32) {
        let s = &app.settings;
        (
            s.num_bands,
            s.master_gain,
            s.filter_q,
            s.balance,
            s.volume_leveling,
        )
    }

    #[test]
    fn restoring_defaults_on_a_microphone_keeps_its_band_count_and_curve_and_edits_its_gain() {
        // On a voice the gain and the width are the preset's own (`SetMasterGain`, `SetFilterQ`),
        // so Restore Defaults edits the voice preset; its band count and curve stay (0.4.0 audit
        // R5); and the speakers' band count and levels are settings over the music presets, which
        // it does not reach.
        let (mut app, _engine, _dir) = restoring_on_the_microphone("Loud");
        let speakers = (speakers_settings(&app), *app.params());
        app.handle(&[
            UiAction::SetBandCount(5),
            UiAction::SetBandGain(0, 6.0),
            UiAction::SetBandGain(4, -4.0),
            UiAction::SetMasterGain(12.0),
            UiAction::SetFilterQ(2.5),
        ]);
        let curve = gains(&app);
        app.handle(&[UiAction::RestoreDefaults]);

        assert_eq!(app.input_params().num_bands, 5);
        assert_eq!(gains(&app), curve);
        assert_eq!(centres(&app), ladder(5));
        assert_eq!(app.input_params().makeup_db, 0.0);
        assert_eq!(app.input_params().filter_q, 1.0);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));
        assert_eq!(
            (speakers_settings(&app), *app.params()),
            speakers,
            "the speakers' band count, levels and chain are as they were"
        );
    }

    #[test]
    fn restoring_defaults_takes_a_voice_presets_makeup_to_zero_as_an_edit_to_it() {
        // `Loud` carries 9 dB of makeup and ten bands: the gain is the only thing that moves, and
        // it is the preset's.
        let (mut app, _engine, _dir) = restoring_on_the_microphone("Loud");
        let before = speakers_settings(&app);
        app.handle(&[UiAction::RestoreDefaults]);
        assert_eq!(app.input_params().makeup_db, 0.0);
        assert_eq!(app.input_params().num_bands, 10);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));
        assert_eq!(speakers_settings(&app), before);
    }

    #[test]
    fn a_voices_makeup_gain_keeps_the_odd_decibel_the_window_sets() {
        // On a microphone the column's second face steps the gain in whole decibels (U18), since
        // voice presets are voiced at 3, 5, 7 and 9: the controller keeps 7 as 7 rather than
        // putting it on the speakers' two-decibel grid, and it is an edit to the voice preset.
        let (mut app, _engine, _dir) = restoring_on_the_microphone("Loud");
        let before = speakers_settings(&app);
        app.handle(&[UiAction::SetMasterGain(7.0)]);
        assert_eq!(app.state.master_gain_db, 7.0);
        assert_eq!(app.input_params().makeup_db, 7.0);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));
        assert_eq!(speakers_settings(&app), before);
    }

    #[test]
    fn restoring_defaults_on_a_voice_at_its_defaults_is_no_edit_to_it() {
        // `Quiet` has no makeup, ten bands and the default width: nothing to put back.
        let (mut app, _engine, _dir) = restoring_on_the_microphone("Quiet");
        let before = speakers_settings(&app);
        app.handle(&[UiAction::RestoreDefaults]);
        assert_eq!(app.input_params().filter_q, 1.0);
        assert_eq!(app.input_params().makeup_db, 0.0);
        assert_eq!(app.input_params().num_bands, 10);
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
        assert_eq!(speakers_settings(&app), before);
    }

    #[test]
    fn a_voices_width_is_an_edit_to_its_preset_that_restoring_defaults_puts_back() {
        let (mut app, _engine, _dir) = restoring_on_the_microphone("Quiet");
        let before = speakers_settings(&app);
        app.handle(&[UiAction::SetFilterQ(2.5)]);
        assert_eq!(app.input_params().filter_q, 2.5, "the voice chain runs it");
        assert_eq!(
            app.lane_preset(IN),
            Some(("Quiet", true)),
            "and the preset says it is modified, so Save is offered"
        );
        app.handle(&[UiAction::RestoreDefaults]);
        assert_eq!(app.input_params().filter_q, 1.0);
        assert_eq!(app.lane_preset(IN), Some(("Quiet", true)));
        assert_eq!(speakers_settings(&app), before);
    }

    #[test]
    fn toggling_the_view_and_theme_records_the_choice_in_the_settings() {
        let mut app = headless();
        assert_eq!(app.state.view, ViewMode::Pro);
        app.handle(&[UiAction::ToggleView]);
        assert_eq!(app.state.view, ViewMode::Lite);
        assert_eq!(app.settings.view, ViewMode::Lite);

        assert_eq!(app.state.theme, ThemeMode::Dark);
        app.handle(&[UiAction::ToggleTheme]);
        assert_eq!(app.state.theme, ThemeMode::Light);
        assert_eq!(app.settings.theme_mode, ThemeMode::Light);
        assert!(app.palette().mode() == ThemeMode::Light);
    }

    #[test]
    fn appearance_settings_update_state_palette_and_survive_the_pane() {
        use crossfx_ui::dialogs::settings::SettingsAction;
        let mut app = headless();
        let mut pane = app.settings_state();

        app.handle_settings(
            &SettingsAction::SetThemePreset(crossfx_core::ThemePreset::Nord),
            &mut pane,
        );
        assert_eq!(app.state.theme_preset, crossfx_core::ThemePreset::Nord);
        assert_eq!(app.settings.theme_preset, crossfx_core::ThemePreset::Nord);
        assert_eq!(pane.settings.theme_preset, crossfx_core::ThemePreset::Nord);
        assert_eq!(app.palette().preset(), crossfx_core::ThemePreset::Nord);
        assert!(!app.state.snow_active());

        app.handle_settings(
            &SettingsAction::SetThemePreset(crossfx_core::ThemePreset::Christmas),
            &mut pane,
        );
        assert_eq!(app.palette().preset(), crossfx_core::ThemePreset::Christmas);
        assert!(app.state.snow_active() && app.state.garland_active());

        app.handle_settings(&SettingsAction::SetSnowAnimation(false), &mut pane);
        assert!(!app.state.snow_active());
        assert_eq!(app.settings.snow_animation, Some(false));
        assert_eq!(pane.settings.snow_animation, Some(false));
        assert!(app.state.garland_active());
        app.handle_settings(&SettingsAction::SetGarlandAnimation(false), &mut pane);
        assert!(!app.state.garland_active());

        app.handle_settings(
            &SettingsAction::SetVisualizerStyle(crossfx_core::VisualizerStyle::Aurora),
            &mut pane,
        );
        assert_eq!(
            app.state.visualizer_style,
            crossfx_core::VisualizerStyle::Aurora
        );
        assert_eq!(
            app.state.effective_visualizer_style(),
            crossfx_core::VisualizerStyle::Aurora
        );

        app.handle_settings(&SettingsAction::SetVisualizerIntensity(300), &mut pane);
        assert_eq!(app.settings.visualizer_intensity, 300);
        assert_eq!(pane.settings.visualizer_intensity, 300);
        assert_eq!(app.state.effective_visualizer_intensity(), 3.0);
        assert!(app.volume_save_due.is_some(), "written in a while");

        app.handle_settings(&SettingsAction::SetRainbowWordmark(true), &mut pane);
        assert!(app.settings.rainbow_wordmark);
        assert!(pane.settings.rainbow_wordmark);

        // The decorations then move in silence.
        assert!(!app.state.ambient_motion_active(false));
        app.handle_settings(&SettingsAction::SetAnimateWithoutSound(true), &mut pane);
        assert!(app.settings.animate_without_sound && pane.settings.animate_without_sound);
        assert!(app.state.ambient_motion_active(false));

        app.handle_settings(&SettingsAction::SetThemeMode(ThemeMode::Light), &mut pane);
        assert_eq!(app.state.theme, ThemeMode::Light);
        assert_eq!(app.settings.theme_mode, ThemeMode::Light);
        assert_eq!(pane.settings.theme_mode, ThemeMode::Light);

        app.set_windows_parity(WindowsParity::Interface, false)
            .expect("interface is offered");
        assert_eq!(
            app.palette().preset(),
            crossfx_core::ThemePreset::Default,
            "the original's look gives the preset way"
        );
        assert_eq!(
            app.palette().raw_preset(),
            crossfx_core::ThemePreset::Christmas,
            "the chosen preset is kept for returning to Off"
        );
    }

    #[test]
    fn a_preset_colours_the_tray_and_status_and_parity_brings_the_mode_rows_back() {
        use crossfx_ui::dialogs::settings::SettingsAction;
        let mut app = headless();
        let mut pane = app.settings_state();
        app.handle_settings(
            &SettingsAction::SetThemePreset(ThemePreset::Nord),
            &mut pane,
        );
        app.handle_settings(&SettingsAction::SetThemeMode(ThemeMode::Light), &mut pane);
        assert_eq!(app.palette().preset(), ThemePreset::Nord);
        assert!(app.palette().is_dark(), "custom presets are dark-only");
        // The tray reads the preset and hides its Dark/Light rows; its effective mode is dark,
        // not the hidden stored Light.
        let tray = app.tray_state();
        assert_eq!(tray.theme_preset, ThemePreset::Nord);
        assert!(!tray.shows_theme_modes());
        assert_eq!(tray.effective_theme_mode(), ThemeMode::Dark);
        // `--status` reports what is drawn, not the hidden stored mode.
        let doc = crate::commands::status_document(&app);
        assert_eq!(doc.theme, "dark");
        assert_eq!(doc.theme_preset, "nord");

        // At Interface the palette gives the preset way to Default, so the stored Light is in
        // force again and the Dark/Light rows come back.
        app.set_windows_parity(WindowsParity::Interface, false)
            .expect("interface is offered");
        let tray = app.tray_state();
        assert!(tray.shows_theme_modes());
        assert_eq!(tray.effective_theme_preset(), ThemePreset::Default);
        assert_eq!(tray.effective_theme_mode(), ThemeMode::Light);
        let doc = crate::commands::status_document(&app);
        assert_eq!(doc.theme, "light");
        assert_eq!(doc.theme_preset, "default");

        // Back at Off, a stale tray pick while the preset is in force returns to Default so the
        // pick has a visible effect.
        app.set_windows_parity(WindowsParity::Off, false)
            .expect("off is offered");
        app.handle_tray(crate::tray::TrayCommand::SetTheme(ThemeMode::Dark));
        assert_eq!(app.state.theme_preset, ThemePreset::Default);
        assert_eq!(app.state.theme, ThemeMode::Dark);
        assert_eq!(app.palette().preset(), ThemePreset::Default);
        assert!(app.palette().is_dark());
        assert_eq!(app.tray_state().theme_preset, ThemePreset::Default);
    }

    #[test]
    fn the_interface_and_the_equalizer_agree_on_which_bands_the_device_can_carry() {
        // `UiState::band_is_live` decides whether to strike a frequency label through;
        // `GraphicEq::set_band_boost` decides whether the filter is built at all. They live in
        // different crates and the interface cannot see the equalizer, so the rule is written
        // twice — and this is what stops the two copies drifting into a label that says a band is
        // live while the engine is quietly bypassing it.
        //
        // The equalizer is asked the only question that matters: does a boost change the curve.
        use crossfx_dsp::GraphicEq;

        for rate in [8_000_u32, 16_000, 22_050, 32_000, 44_100, 48_000, 96_000] {
            let mut state = UiState {
                sample_rate: rate,
                ..UiState::default()
            };
            let mut eq = GraphicEq::new();
            eq.set_sample_rate(rate as f32);

            for band in 0..state.eq_bands.len() {
                let centre = state.eq_bands[band].center_hz;
                state.eq_bands[band].boost_db = 6.0;
                eq.set_band_boost(band, 6.0);
                let engine_built_it = eq.response_db(centre).abs() > 0.01;
                assert_eq!(
                    state.band_is_live(band),
                    engine_built_it,
                    "{rate} Hz, band {band} at {centre} Hz: the interface says {} and the \
                     equalizer says {engine_built_it}",
                    state.band_is_live(band),
                );
                state.eq_bands[band].boost_db = 0.0;
                eq.set_band_boost(band, 0.0);
            }
        }
    }

    /// Give `app` these voice presets, as the factory set of a voice store in a scratch directory
    /// the returned guard keeps alive: selecting one loads it from its file.
    fn use_voices(
        app: &mut App,
        voices: &[crossfx_preset::input::InputPreset],
    ) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("scratch directory");
        app.voice_presets = voice_store_for_tests(
            voices,
            &dir.path().join("voice-factory"),
            dir.path().join("user").join("Input"),
        );
        dir
    }

    /// Two voice presets, so a crossing has somewhere to land.
    #[must_use]
    fn with_voice_presets(app: &mut App) -> tempfile::TempDir {
        use crossfx_preset::input::{Equalizer, InputPreset};
        let voice = |name: &str, hz: f32| InputPreset {
            name: name.to_owned(),
            description: String::new(),
            rnnoise: false,
            highpass_hz: hz,
            highpass_order: 2,
            gate: None,
            compressor: None,
            deesser: None,
            eq: Equalizer {
                centers_hz: crossfx_core::eq::DEFAULT_CENTERS_HZ.to_vec(),
                gains_db: vec![0.0; 10],
                enabled: true,
                q: 1.0,
            },
            makeup_db: 0.0,
            ceiling_db: -3.0,
            ..InputPreset::default()
        };
        use_voices(app, &[voice("Clean Voice", 80.0), voice("Flat", 75.0)])
    }

    #[test]
    fn crossing_to_a_microphone_swaps_the_whole_preset_list() {
        // The two sets are never merged: a music preset on a voice is wrong by construction, and a
        // list holding both would make picking the wrong one a normal thing to do.
        let mut app = app_with_two_presets("directions");
        let _voices = with_voice_presets(&mut app);
        app.state.devices = vec![
            device("alsa_output.speakers", DeviceDirection::Output, true),
            device("alsa_input.mic", DeviceDirection::Input, false),
        ];
        app.settings.input_preset = "Flat".to_owned();

        app.handle(&[UiAction::SelectDevice(0), UiAction::SelectPreset(1)]);
        assert_eq!(app.settings.output_preset, "Beta");
        let names: Vec<&str> = app.state.presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Beta"], "the speakers show the .fac set");

        app.handle(&[UiAction::SelectDevice(1)]);
        let names: Vec<&str> = app.state.presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["Clean Voice", "Flat"],
            "the microphone shows the voice set"
        );
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Flat"));
        assert_eq!(
            app.settings.output_preset, "Beta",
            "the other direction is untouched"
        );

        // And back again, to the music set and what the speakers had.
        app.handle(&[UiAction::SelectDevice(0)]);
        let names: Vec<&str> = app.state.presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Beta"]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Beta"));
    }

    /// §4 of the 0.4.0 design: `chain = "podcast"` is the one thing in a voice preset the
    /// parameter snapshot cannot carry, so it travels as a control message. What the app keeps is
    /// the name it last sent; the engine builds it ([`crossfx_dsp::ChainSpec::by_name`]), which
    /// is asserted here on the same chain the audio thread would build from that name.
    #[test]
    fn a_voice_preset_naming_a_chain_tells_the_audio_thread_which_one() {
        use crossfx_preset::input::{DEFAULT_CHAIN, InputPreset};
        let mut app = App::headless_for_tests();
        app.state.direction = DeviceDirection::Input;
        let _voices = use_voices(
            &mut app,
            &[
                InputPreset {
                    name: "Voice".to_owned(),
                    ..InputPreset::default()
                },
                InputPreset {
                    name: "Podcast".to_owned(),
                    chain: "podcast".to_owned(),
                    ..InputPreset::default()
                },
            ],
        );
        app.refresh_preset_list();
        assert_eq!(app.input_chain(), DEFAULT_CHAIN);
        // The store lists by name, so the list is Podcast, Voice.
        let at = |app: &App, name: &str| {
            app.state
                .presets
                .iter()
                .position(|p| p.name == name)
                .expect("listed")
        };

        app.handle(&[UiAction::SelectPreset(at(&app, "Podcast"))]);
        assert_eq!(app.input_chain(), "podcast");
        let spec =
            crossfx_dsp::ChainSpec::by_name(app.input_chain()).expect("a chain the engine builds");
        assert_eq!(spec, crossfx_dsp::ChainSpec::podcast());
        let engine = crossfx_dsp::InputEngine::new_with_spec(48_000.0, 512, 1, spec);
        assert_eq!(engine.spec(), crossfx_dsp::ChainSpec::podcast());
        assert!(
            engine.chain().gate().is_none(),
            "the podcast ordering has no gate"
        );

        // Back to a preset that names none: the default chain, said again.
        app.handle(&[UiAction::SelectPreset(at(&app, "Voice"))]);
        assert_eq!(app.input_chain(), DEFAULT_CHAIN);
    }

    #[test]
    fn a_voice_preset_moves_the_stages_the_interface_has_no_control_for() {
        // The whole reason the voice set is navigated by preset: the gate, the compressor and the
        // de-esser have no knobs anywhere, so if a preset does not move them nothing does.
        use crossfx_preset::input::{Compressor, Equalizer, Gate, InputPreset};
        let mut app = App::headless_for_tests();
        app.state.direction = DeviceDirection::Input;
        let _voices = use_voices(
            &mut app,
            &[InputPreset {
                name: "Voiced".to_owned(),
                description: String::new(),
                rnnoise: true,
                highpass_hz: 90.0,
                highpass_order: 4,
                gate: Some(Gate {
                    threshold_db: -40.0,
                    ratio: 2.0,
                    range_db: -12.0,
                    attack_ms: 5.0,
                    release_ms: 150.0,
                    hold_ms: 200.0,
                    detection: crossfx_core::Detection::Rms,
                }),
                compressor: Some(Compressor {
                    threshold_db: -20.0,
                    ratio: 4.0,
                    knee_db: 6.0,
                    attack_ms: 20.0,
                    release_ms: 150.0,
                    detection: crossfx_core::Detection::Rms,
                }),
                deesser: None,
                eq: Equalizer {
                    centers_hz: crossfx_core::eq::DEFAULT_CENTERS_HZ.to_vec(),
                    gains_db: vec![0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 0.0, 0.0, 0.0],
                    enabled: true,
                    q: 1.0,
                },
                makeup_db: 4.0,
                ceiling_db: -3.0,
                ..InputPreset::default()
            }],
        );
        app.refresh_preset_list();
        app.handle(&[UiAction::SelectPreset(0)]);

        assert!(app.state.denoise_on);
        assert!(app.state.gate_on);
        assert!(app.state.compressor_on);
        assert!(!app.state.deesser_on, "an absent table is an absent stage");

        let published = app.input_params();
        assert_eq!(published.highpass_hz, 90.0);
        assert_eq!(published.highpass_order, 4);
        assert_eq!(published.gate_threshold_db, -40.0);
        assert_eq!(published.compressor_ratio, 4.0);
        assert_eq!(published.makeup_db, 4.0);
        assert!(published.rnnoise);
        assert_eq!(published.band_boost_db[6], 1.5);
    }

    #[test]
    fn switching_between_two_speakers_never_moves_the_preset() {
        // The `crossed` guard exists for this, and the mutation run showed why it needs a test of
        // its own: without the guard, every device switch would reapply whatever the settings file
        // records for the direction. That is a no-op only for as long as the file and the
        // selection agree, and they are two pieces of state kept in step by hand. Here they are
        // deliberately out of step — which is the shape of any future bug that separates them —
        // and a same-direction switch must still leave the user's preset alone.
        let mut app = app_with_two_presets("same-direction");
        app.handle(&[UiAction::SelectDevice(0), UiAction::SelectPreset(1)]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Beta"));

        app.settings.output_preset = "Alpha".to_owned();
        app.handle(&[UiAction::SelectDevice(1)]);
        assert_eq!(
            app.state.preset().map(|p| p.name.as_str()),
            Some("Beta"),
            "picking another speaker changed the preset"
        );
    }

    #[test]
    fn hiding_with_no_tray_says_so_instead_of_pointing_at_an_icon() {
        // The GNOME-without-AppIndicator case: no window, no icon, and until this existed nothing
        // said about either — a running process the user can neither see nor reach. "Click
        // CrossFX icon to reopen" is not advice on a session with no icon.
        let with_tray = Message::minimised_to_tray().body;
        let without = Message::hidden_with_no_tray().body;
        assert!(with_tray.contains("Click CrossFX icon"), "{with_tray}");
        assert!(without.contains("--show"), "{without}");
        assert!(!without.contains("Click CrossFX icon"), "{without}");

        // And the tip is shown once per process either way, as the original does.
        let mut app = App::headless_for_tests();
        assert!(!app.tray_tip_shown);
        app.notify_hidden_to_tray(false);
        assert!(app.tray_tip_shown);
        app.notify_hidden_to_tray(true);
        assert!(app.tray_tip_shown, "the second call must be a no-op");
    }

    /// A sink that hands each delivered message to the test instead of a daemon.
    struct Delivered(crossbeam_channel::Sender<Message>);

    impl crate::notify::Sink for Delivered {
        fn deliver(&mut self, message: &Message, _replaces: Option<u32>) -> Option<u32> {
            let _ = self.0.send(message.clone());
            Some(1)
        }
    }

    #[test]
    fn a_change_the_window_shows_is_echoed_quietly_and_one_made_without_a_window_is_an_alert() {
        // GNOME files a low-urgency notification without a banner. A preset picked in the window
        // is on screen already; one picked from the tray or a keybind with the window hidden has
        // nothing else to say so.
        use crate::notify::Weight;
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut app = app_with_two_presets("notice-weight");
        app.notifier = Notifier::with_sink(false, Delivered(tx));
        let next = || {
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .expect("a notification was sent")
        };

        app.set_window_shown(true);
        app.handle(&[UiAction::SelectPreset(1)]);
        let echoed = next();
        assert_eq!(echoed.body, "Preset: Beta");
        assert_eq!(echoed.weight, Weight::Echo);

        app.set_window_shown(false);
        app.handle(&[UiAction::SelectPreset(0)]);
        let alerted = next();
        assert_eq!(alerted.body, "Preset: Alpha");
        assert_eq!(alerted.weight, Weight::Alert);

        // Where the window went is never an echo, with a tray or without.
        app.notify_hidden_to_tray(false);
        assert_eq!(next().weight, Weight::Alert);
    }

    #[test]
    fn a_change_made_with_the_window_minimised_is_an_alert() {
        // GNOME without AppIndicator: the minimise button minimises, the window stays up, and a
        // preset a keybind or `crossfx --next-preset` picks then is on no screen either.
        use crate::notify::Weight;
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut app = app_with_two_presets("notice-weight-minimised");
        app.notifier = Notifier::with_sink(false, Delivered(tx));
        let next = || {
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .expect("a notification was sent")
        };

        app.set_window_shown(true);
        app.set_window_minimised(true);
        app.handle(&[UiAction::SelectPreset(1)]);
        let alerted = next();
        assert_eq!(alerted.body, "Preset: Beta");
        assert_eq!(alerted.weight, Weight::Alert);

        // Back out of the minimised state, the window shows the change again.
        app.set_window_minimised(false);
        app.handle(&[UiAction::SelectPreset(0)]);
        assert_eq!(next().weight, Weight::Echo);

        // A fresh window is never minimised, whatever the last one was.
        app.set_window_minimised(true);
        app.set_window_shown(false);
        app.set_window_shown(true);
        app.handle(&[UiAction::SelectPreset(1)]);
        assert_eq!(next().weight, Weight::Echo);
    }

    #[test]
    fn an_output_command_before_the_device_list_waits_for_it() {
        // The bug this closes: the control socket answers as soon as the GUI thread is up, which
        // is before PipeWire has finished enumerating, so `crossfx --output "..."` at login
        // returned 0, printed nothing and did nothing. Anything scripted hits it.
        let mut app = App::headless_for_tests();
        assert!(!app.has_seen_devices());

        let outcome = crate::commands::run(
            &mut app,
            &[crate::cli::Command::Output(
                crate::cli::OutputCommand::Select("alsa_output.headphones".to_owned()),
            )],
        );
        assert!(
            !outcome.failed,
            "a command that is about to become valid must not fail"
        );
        assert!(outcome.stderr.is_empty());
        assert_eq!(app.state.selected_device(), None, "nothing to select yet");

        // The list arrives, and the command it was waiting for happens.
        app.devices_seen = true;
        app.state.devices = vec![
            device("alsa_output.speakers", DeviceDirection::Output, true),
            device("alsa_output.headphones", DeviceDirection::Output, false),
        ];
        app.apply_pending_device();
        assert_eq!(app.state.selected_device(), Some(1));
        assert_eq!(app.state.direction, DeviceDirection::Output);
    }

    #[test]
    fn an_output_held_for_a_microphone_selects_nothing_when_the_list_arrives() {
        // Resolved as it would have been with the list there: a microphone is no device for
        // `--output`, so the input lane is neither switched on nor pointed at it.
        let mut app = App::headless_for_tests();
        let outcome = crate::commands::run(
            &mut app,
            &[crate::cli::Command::Output(
                crate::cli::OutputCommand::Select("alsa_input.mic".to_owned()),
            )],
        );
        assert!(!outcome.failed && outcome.stderr.is_empty(), "{outcome:?}");

        app.devices_seen = true;
        app.state.devices = vec![
            device("alsa_output.speakers", DeviceDirection::Output, true),
            device("alsa_input.mic", DeviceDirection::Input, false),
        ];
        app.apply_pending_device();
        assert_eq!(app.state.selected_input, None);
        assert!(!app.settings().lane_enabled(DeviceDirection::Input));
        assert_eq!(app.state.direction, DeviceDirection::Output);
    }

    #[test]
    fn an_output_command_for_a_device_that_does_not_exist_says_so_and_fails() {
        // The other half. Once the list exists, a name that matches nothing in it is a name that
        // is not a device, and a script has to be able to find that out.
        let mut app = App::headless_for_tests();
        app.devices_seen = true;
        app.state.devices = vec![device(
            "alsa_output.speakers",
            DeviceDirection::Output,
            true,
        )];

        let outcome = crate::commands::run(
            &mut app,
            &[crate::cli::Command::Output(
                crate::cli::OutputCommand::Select("nothing like this".to_owned()),
            )],
        );
        assert!(outcome.failed, "it exited zero while doing nothing");
        assert!(
            outcome.stderr.contains("nothing like this"),
            "the message should name what was asked for: {:?}",
            outcome.stderr
        );
        assert_eq!(app.state.selected_device(), None);
    }

    #[test]
    fn a_name_that_is_not_a_device_does_not_wait_for_the_next_list() {
        // A typo held for the next device list would change the device half a minute later, when
        // something unrelated is plugged in. Once a list has been seen, the pending name is spent.
        let mut app = App::headless_for_tests();
        app.select_device_when_listed("typo", DeviceDirection::Output);
        app.devices_seen = true;
        app.state.devices = vec![device(
            "alsa_output.speakers",
            DeviceDirection::Output,
            true,
        )];
        app.apply_pending_device();
        assert_eq!(app.state.selected_device(), None);

        app.state
            .devices
            .push(device("typo", DeviceDirection::Output, false));
        app.apply_pending_device();
        assert_eq!(
            app.state.selected_device(),
            None,
            "a spent name came back to life"
        );
    }

    #[test]
    fn a_microphone_with_no_voice_presets_installed_still_runs() {
        // A build without `assets/presets/Input` is a build whose microphone chain runs on its
        // defaults, which is a working chain: an 80 Hz high-pass and every dynamics stage off.
        // The picker is empty, nothing is selected, and nothing pretends otherwise.
        let mut app = app_with_two_presets("no-voice");
        app.state.devices = vec![
            device("alsa_output.speakers", DeviceDirection::Output, true),
            device("alsa_input.mic", DeviceDirection::Input, false),
        ];
        app.handle(&[UiAction::SelectDevice(0), UiAction::SelectPreset(1)]);
        app.handle(&[UiAction::SelectDevice(1)]);

        assert!(
            app.state.presets.is_empty(),
            "there are no voice presets to show"
        );
        assert_eq!(app.state.preset(), None);
        let published = app.input_params();
        assert_eq!(published.highpass_hz, 80.0);
        assert_eq!(published.highpass_order, 2);
        assert!(!published.gate_on && !published.compressor_on && !published.deesser_on);
        assert!(!published.rnnoise);
    }

    #[test]
    fn picking_a_microphone_switches_the_interface_in_the_same_frame() {
        // Not on the next device list: picking a microphone is the moment the five effect sliders
        // stop meaning anything, and a frame of them still looking live is a frame of lying.
        let mut app = App::headless_for_tests();
        app.state.devices = vec![
            device("speakers", DeviceDirection::Output, true),
            device("mic", DeviceDirection::Input, false),
        ];
        assert_eq!(app.state.direction, DeviceDirection::Output);
        app.handle(&[UiAction::SelectDevice(1)]);
        assert_eq!(app.state.direction, DeviceDirection::Input);
        assert!(!app.state.music_effects_apply());

        app.handle(&[UiAction::SelectDevice(0)]);
        assert_eq!(app.state.direction, DeviceDirection::Output);
        assert!(app.state.music_effects_apply());
    }

    #[test]
    fn the_controls_a_voice_shares_with_music_reach_the_microphone_chain() {
        // While the microphone is the lane being edited; the next test is the other half.
        let mut app = App::headless_for_tests();
        app.state.direction = DeviceDirection::Input;
        app.state.power = true;
        app.state.eq_on = true;
        app.state.master_gain_db = -4.0;
        app.state.eq_bands[2].boost_db = 3.5;
        app.sync_params_from_state();

        let input = app.input_params();
        assert!(input.power);
        assert!(input.eq_on);
        assert_eq!(
            input.makeup_db, -4.0,
            "the gain slider is the chain's makeup"
        );
        let (_, boosts) = input.bands();
        assert_eq!(boosts[2], 3.5, "the equalizer is what the two chains share");
    }

    #[test]
    fn editing_the_output_never_reaches_the_microphone_snapshot() {
        // The other half of the test above: a music preset's equalizer and gain on a voice is the
        // cross-direction leak the 0.3.0 audit found.
        let mut app = App::headless_for_tests();
        let before = *app.input_params();
        app.handle(&[
            UiAction::SetMasterGain(8.0),
            UiAction::SetBandGain(2, 6.0),
            UiAction::SetFilterQ(2.5),
        ]);
        assert_eq!(app.params().master_gain_db, 8.0);
        assert_eq!(*app.input_params(), before, "the microphone chain moved");
    }

    #[test]
    fn the_microphone_starts_unvoiced_whatever_the_speakers_are_doing() {
        let app = App::headless_for_tests();
        let input = app.input_params();
        assert_eq!(input.makeup_db, 0.0);
        assert!(input.bands().1.iter().all(|&gain| gain == 0.0));
        assert!(!input.rnnoise);
    }

    /// Speakers, headphones and a microphone.
    fn lanes() -> App {
        let mut app = headless();
        app.state.devices = vec![
            device("alsa_output.speakers", DeviceDirection::Output, true),
            device("alsa_output.headphones", DeviceDirection::Output, false),
            device("alsa_input.mic", DeviceDirection::Input, false),
        ];
        app
    }

    #[test]
    fn picking_a_microphone_leaves_the_speakers_selected() {
        let mut app = lanes();
        app.handle(&[UiAction::SelectOutput(1), UiAction::SelectInput(2)]);
        assert_eq!(
            app.state.selected_output,
            Some(1),
            "the output lane is still there"
        );
        assert_eq!(app.state.selected_input, Some(2));
        assert_eq!(app.state.direction, DeviceDirection::Input);
        assert!(app.settings.lane_enabled(DeviceDirection::Output));
        assert!(app.settings.lane_enabled(DeviceDirection::Input));
        assert_eq!(
            app.settings.device_name(DeviceDirection::Output),
            "alsa_output.headphones"
        );
        assert_eq!(
            app.settings.device_name(DeviceDirection::Input),
            "alsa_input.mic"
        );
    }

    #[test]
    fn select_device_resolves_to_the_lane_of_the_device_it_names() {
        let mut app = lanes();
        app.handle(&[UiAction::SelectDevice(0)]);
        assert_eq!(app.state.selected_output, Some(0));
        app.handle(&[UiAction::SelectDevice(2)]);
        assert_eq!(app.state.selected_input, Some(2));
        assert_eq!(
            app.state.selected_output,
            Some(0),
            "a microphone is not a speaker"
        );
        assert_eq!(
            app.state.selected_device(),
            Some(2),
            "and it is now being edited"
        );
    }

    #[test]
    fn a_device_offered_to_the_wrong_lane_is_refused() {
        let mut app = lanes();
        app.handle(&[UiAction::SelectOutput(2), UiAction::SelectInput(0)]);
        assert_eq!(app.state.selected_output, None);
        assert_eq!(app.state.selected_input, None);
        assert!(app.settings.device_name(DeviceDirection::Output).is_empty());
        assert!(app.settings.device_name(DeviceDirection::Input).is_empty());
        assert_eq!(app.state.direction, DeviceDirection::Output);
    }

    #[test]
    fn detaching_the_microphone_leaves_the_speakers_alone_and_is_remembered() {
        let mut app = lanes();
        app.handle(&[UiAction::SelectOutput(0), UiAction::SelectInput(2)]);
        app.state.input_active = true;
        app.handle(&[UiAction::DetachInput]);
        assert_eq!(app.state.selected_input, None);
        assert!(!app.state.input_active);
        assert_eq!(app.state.selected_output, Some(0));
        assert!(!app.settings.lane_enabled(DeviceDirection::Input));
        assert!(app.settings.lane_enabled(DeviceDirection::Output));
        // The device is remembered for the next time the lane is turned on.
        assert_eq!(
            app.settings.device_name(DeviceDirection::Input),
            "alsa_input.mic"
        );
    }

    #[test]
    fn detaching_the_speakers_leaves_the_microphone_alone() {
        let mut app = lanes();
        app.handle(&[UiAction::SelectInput(2), UiAction::SelectOutput(1)]);
        app.handle(&[UiAction::DetachOutput]);
        assert_eq!(app.state.selected_output, None);
        assert_eq!(app.state.selected_input, Some(2));
        assert!(!app.settings.lane_enabled(DeviceDirection::Output));
    }

    #[test]
    fn a_lane_shows_what_the_engine_attached_it_to_and_never_a_guess_from_the_list() {
        let devices = vec![
            device("alsa_output.speakers", DeviceDirection::Output, true),
            device("alsa_input.mic", DeviceDirection::Input, true),
            device("alsa_input.webcam", DeviceDirection::Input, false),
        ];
        let mut settings = Settings {
            windows_microphone: true,
            ..Settings::default()
        };
        settings.set_device_name(DeviceDirection::Input, "alsa_input.webcam");
        settings.set_lane_enabled(DeviceDirection::Input, true);
        let input = DeviceDirection::Input;
        assert_eq!(
            lane_selection(&settings, &devices, DeviceDirection::Output, None, None),
            None,
            "attached to nothing: not the server's default, which CrossFX is not in front of"
        );
        assert_eq!(
            lane_selection(&settings, &devices, input, None, None),
            None,
            "nor the saved microphone, which nothing has attached"
        );
        assert_eq!(
            lane_selection(&settings, &devices, input, Some("alsa_input.webcam"), None),
            Some(2)
        );
        settings.set_lane_enabled(DeviceDirection::Input, false);
        assert_eq!(
            lane_selection(&settings, &devices, input, Some("alsa_input.webcam"), None),
            None,
            "a lane switched off shows Off whatever the engine last said"
        );
    }

    #[test]
    fn a_request_is_shown_until_the_engine_answers_it_whatever_the_lane_is_attached_to() {
        let devices = vec![
            device("alsa_output.speakers", DeviceDirection::Output, true),
            device("bluez_output.headphones", DeviceDirection::Output, false),
            device("alsa_input.mic", DeviceDirection::Input, true),
        ];
        let settings = Settings::default();
        let output = DeviceDirection::Output;
        assert_eq!(
            lane_selection(
                &settings,
                &devices,
                output,
                None,
                Some("bluez_output.headphones")
            ),
            Some(1),
            "asked for and not answered yet"
        );
        // Still on the speakers while the engine has not got to it: the pick is where the lane is
        // going, and the lane's answer — an `Attached` or an error — is what ends the request.
        assert_eq!(
            lane_selection(
                &settings,
                &devices,
                output,
                Some("alsa_output.speakers"),
                Some("bluez_output.headphones")
            ),
            Some(1),
            "asked for while attached elsewhere"
        );
        // Answered: the attachment is all there is.
        assert_eq!(
            lane_selection(
                &settings,
                &devices,
                output,
                Some("alsa_output.speakers"),
                None
            ),
            Some(0)
        );
        // A request for a device that has gone shows where the lane still is.
        assert_eq!(
            lane_selection(
                &settings,
                &devices,
                output,
                Some("alsa_output.speakers"),
                Some("gone")
            ),
            Some(0)
        );
        // A name the list does not carry in the lane's direction is not shown, whichever it is.
        for stale in ["gone", "alsa_input.mic"] {
            assert_eq!(
                lane_selection(&settings, &devices, output, Some(stale), None),
                None,
                "attached {stale}"
            );
            assert_eq!(
                lane_selection(&settings, &devices, output, None, Some(stale)),
                None,
                "asked for {stale}"
            );
        }
    }

    #[test]
    fn an_attachment_moves_the_combo_and_a_rescan_keeps_it_there() {
        let mut app = lanes();
        app.settings
            .set_device_name(DeviceDirection::Input, "alsa_input.mic");
        app.settings.set_lane_enabled(DeviceDirection::Input, true);
        app.receive(AudioToUi::Attached {
            direction: DeviceDirection::Output,
            node_name: Some("alsa_output.speakers".to_owned()),
        });
        app.receive(AudioToUi::Devices(app.state.devices.clone()));
        assert_eq!(app.state.selected_output, Some(0));
        assert_eq!(
            app.state.selected_input,
            Some(2),
            "the saved microphone, announced and not answered yet"
        );

        app.receive(AudioToUi::Attached {
            direction: DeviceDirection::Output,
            node_name: Some("alsa_output.headphones".to_owned()),
        });
        assert_eq!(app.state.selected_output, Some(1));
        assert_eq!(
            app.attached(DeviceDirection::Output),
            Some("alsa_output.headphones")
        );

        // A rescan keeps showing where the lane is, not the saved choice it moved away from.
        app.adopt_device_list(app.state.devices.clone());
        assert_eq!(app.state.selected_output, Some(1));
        assert_eq!(
            app.state.selected_input,
            Some(2),
            "the other lane is its own"
        );
    }

    #[test]
    fn switching_the_edit_direction_swaps_the_preset_list_and_back() {
        let mut app = app_with_two_presets("edit-direction");
        let _voices = with_voice_presets(&mut app);
        app.settings.input_preset = "Flat".to_owned();
        app.handle(&[UiAction::SelectPreset(1)]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Beta"));

        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        assert_eq!(app.state.direction, DeviceDirection::Input);
        assert_eq!(app.settings.device_direction, DeviceDirection::Input);
        let names: Vec<&str> = app.state.presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Clean Voice", "Flat"]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Flat"));

        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
        let names: Vec<&str> = app.state.presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Beta"]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Beta"));
        assert_eq!(app.settings.output_preset, "Beta");
        assert_eq!(app.settings.input_preset, "Flat");
    }

    #[test]
    fn switching_the_edit_direction_keeps_unsaved_edits_on_both_lanes() {
        let mut app = app_with_two_presets("edit-direction-edits");
        let _voices = with_voice_presets(&mut app);
        app.handle(&[UiAction::SelectPreset(0)]);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);

        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        app.handle(&[UiAction::SetBandGain(4, 5.0)]);
        assert_eq!(app.input_params().bands().1[4], 5.0);

        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
        assert_eq!(
            app.state.effect(Effect::Bass),
            7.0,
            "the music edit came back"
        );
        assert!(
            app.state.preset().is_some_and(|p| p.modified),
            "still marked unsaved"
        );
        assert_eq!(
            app.input_params().bands().1[4],
            5.0,
            "the voice edit kept running"
        );

        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        assert_eq!(app.state.eq_bands[4].boost_db, 5.0, "and it is shown again");
        assert!(!app.state.music_effects_apply());
    }

    #[test]
    fn switching_the_edit_direction_changes_nothing_the_engine_runs() {
        let mut app = app_with_two_presets("edit-direction-engine");
        let _voices = with_voice_presets(&mut app);
        app.state
            .devices
            .push(device("alsa_input.mic", DeviceDirection::Input, false));
        app.handle(&[UiAction::SelectOutput(0), UiAction::SelectInput(2)]);
        app.handle(&[UiAction::SetBandGain(1, 3.0)]);
        let (output, input) = (*app.params(), *app.input_params());
        let devices = (app.state.selected_output, app.state.selected_input);

        for direction in [
            DeviceDirection::Output,
            DeviceDirection::Input,
            DeviceDirection::Output,
            DeviceDirection::Input,
        ] {
            app.handle(&[UiAction::SetEditDirection(direction)]);
            assert_eq!(
                *app.params(),
                output,
                "{direction:?}: the music chain moved"
            );
            assert_eq!(
                *app.input_params(),
                input,
                "{direction:?}: the voice chain moved"
            );
            assert_eq!(
                (app.state.selected_output, app.state.selected_input),
                devices,
                "{direction:?}: a device moved"
            );
        }
    }

    #[test]
    fn a_first_look_at_a_microphone_with_no_presets_shows_its_own_chain() {
        let mut app = lanes();
        app.handle(&[UiAction::SetBandGain(3, 6.0), UiAction::SetMasterGain(10.0)]);
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        assert!(app.state.presets.is_empty());
        assert_eq!(
            app.state.eq_bands[3].boost_db, 0.0,
            "not the music's equalizer"
        );
        assert_eq!(app.state.master_gain_db, 0.0, "not the music's gain");
    }

    #[test]
    fn on_a_microphone_the_gain_and_width_are_the_voices_and_balance_and_leveller_the_speakers() {
        let mut app = lanes();
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        app.handle(&[
            UiAction::SetMasterGain(9.0),
            UiAction::SetFilterQ(3.0),
            UiAction::SetBalance(4.0),
            UiAction::SetVolumeLeveling(2.0),
        ]);
        assert_eq!(app.settings.master_gain, 0.0);
        assert_eq!(app.settings.filter_q, 1.0);
        assert_eq!(
            app.input_params().makeup_db,
            9.0,
            "it is the voice's makeup"
        );
        assert_eq!(app.input_params().filter_q, 3.0, "and the voice's width");
        // The voice chain has no balance and no leveller: they are the speakers', whichever lane
        // the window shows.
        assert_eq!(app.settings.balance, 4.0);
        assert_eq!(app.settings.volume_leveling, 2.0);
        assert_eq!(app.params().balance, 4.0);
        assert_eq!(app.params().volume_leveling_db, 2.0);
        assert_eq!(app.state.direction, DeviceDirection::Input);
    }

    #[test]
    fn setting_the_same_edit_direction_again_is_a_no_op() {
        let mut app = app_with_two_presets("edit-direction-same");
        app.handle(&[UiAction::SelectPreset(1)]);
        let before = app.state.clone();
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
        assert_eq!(app.state.selected_preset, before.selected_preset);
        assert_eq!(app.state.presets, before.presets);
        assert!(
            app.lane_controls.iter().all(Option::is_none),
            "no lane was stored away"
        );
    }

    #[test]
    fn a_notice_can_be_dismissed_and_otherwise_expires_after_four_seconds() {
        let mut app = headless();
        app.state.notification = Some("Preset: Rock".to_owned());
        app.handle(&[UiAction::DismissNotice]);
        assert!(app.state.notification.is_none());

        app.state.notification = Some("Preset: Jazz".to_owned());
        app.poll_audio();
        assert!(app.state.notification.is_some(), "just stamped");
        let long_ago = Instant::now()
            .checked_sub(std::time::Duration::from_secs(5))
            .expect("the clock has run for five seconds");
        app.state.notice_clock = Some(("Preset: Jazz".to_owned(), long_ago));
        app.poll_audio();
        assert!(app.state.notification.is_none(), "four seconds are up");
    }

    #[test]
    fn the_strip_learns_what_the_voice_snapshot_asks_for() {
        // The level and the de-reverb are what the *preset* asked for, underneath the Settings
        // pane's overrides (which here all follow the preset), so that is where they are set.
        let mut app = headless();
        app.input_voicing.dereverb = crossfx_core::DereverbLevel::Medium;
        app.input_voicing.denoise_level = crossfx_core::DenoiseLevel::Strong;
        app.input_params.deesser_hz = 6_000.0;
        app.settings.echo_cancel = true;
        app.sync_params_from_state();
        assert!(app.state.dereverb_on);
        assert_eq!(app.state.denoise_level, crossfx_core::DenoiseLevel::Strong);
        assert_eq!(app.state.deesser_requested_hz, 6_000.0);
        assert!(app.state.echo_cancel_on);
    }

    #[test]
    fn the_voice_chains_dynamics_stay_off_until_a_preset_turns_them_on() {
        // Upgrading must not silently start gating someone's quiet talker, or compressing a voice
        // to numbers nobody has listened to. The high-pass is the exception and the comment on
        // `sync_input_params_from_state` says why.
        let mut app = App::headless_for_tests();
        app.sync_params_from_state();
        let input = app.input_params();
        assert!(!input.gate_on);
        assert!(!input.compressor_on);
        assert!(!input.deesser_on);
        assert_eq!(input.highpass_order, 2);
        assert_eq!(input.highpass_hz, 80.0);
    }

    #[test]
    fn cycling_presets_wraps_in_both_directions() {
        let mut app = with_presets(&["A", "B", "C"]);
        // Without a store on disk the load fails, but the index arithmetic is what matters here.
        assert_eq!(app.state.next_preset(), Some(1));
        app.state.selected_preset = Some(2);
        assert_eq!(app.state.next_preset(), Some(0));
        assert_eq!(app.state.previous_preset(), Some(1));
    }

    #[test]
    fn a_factory_preset_refuses_to_be_deleted() {
        let mut app = with_presets(&["Jazz"]);
        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(app.state.presets.len(), 1);
        assert!(app.state.notification.is_some());
    }

    #[test]
    fn the_same_refusal_clicked_again_stays_up_four_seconds_from_the_second_click() {
        let mut app = with_presets(&["Jazz"]);
        app.handle(&[UiAction::DeletePreset]);
        let text = app.state.notification.clone().expect("the first refusal");
        // The first click was three and a half seconds ago.
        let first = Instant::now()
            .checked_sub(std::time::Duration::from_millis(3_500))
            .expect("the clock has run for a few seconds");
        app.state.notice_clock = Some((text.clone(), first));

        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(app.state.notification.as_deref(), Some(text.as_str()));
        // Where the first click's four seconds run out, half a second after the second click.
        assert!(
            !app.state
                .expire_notification(first + std::time::Duration::from_millis(4_000)),
            "the second click kept the first click's clock"
        );
        assert!(app.state.notification.is_some());
    }

    #[test]
    fn a_rename_refusal_raised_again_restarts_its_clock_too() {
        let mut app = with_presets(&["Jazz"]);
        app.rename_preset("Blues");
        let long_ago = Instant::now()
            .checked_sub(std::time::Duration::from_secs(3))
            .expect("the clock has run for a few seconds");
        let text = app.state.notification.clone().expect("the refusal");
        app.state.notice_clock = Some((text, long_ago));
        app.rename_preset("Blues");
        let (_, since) = app.state.notice_clock.clone().expect("a clock");
        assert!(since > long_ago, "the clock was not restarted");
    }

    #[test]
    fn every_notice_the_application_raises_goes_through_its_clock() {
        // `UiState::notify` restarts the clock; a bare assignment of a text that is already up
        // keeps the old one, and the notice vanishes early. Tests may still write the field.
        let bare = concat!(".state.notification", " = ");
        for (file, source) in [
            ("app.rs", include_str!("app.rs")),
            ("app/per_app.rs", include_str!("app/per_app.rs")),
            ("main.rs", include_str!("main.rs")),
        ] {
            for (number, line) in source.lines().enumerate() {
                assert!(
                    !(line.trim_start().starts_with("self") && line.contains(bare)),
                    "{file}:{}: a notice written around UiState::notify",
                    number + 1
                );
            }
        }
    }

    #[test]
    fn every_notice_the_application_raises_reaches_the_event_stream() {
        // `App::put_up`, behind `App::raise_notice`, is the one caller of `UiState::notify` outside
        // the tests: a notice raised around it is drawn but never reaches `--watch` or the D-Bus `Notice` signal.
        let direct = concat!(".state", ".notify(");
        let mut callers = Vec::new();
        for (file, source) in [
            ("app.rs", include_str!("app.rs")),
            ("app/per_app.rs", include_str!("app/per_app.rs")),
            ("app/driver.rs", include_str!("app/driver.rs")),
            (
                "app/device_notices.rs",
                include_str!("app/device_notices.rs"),
            ),
            ("app/speed.rs", include_str!("app/speed.rs")),
            ("app/words.rs", include_str!("app/words.rs")),
            ("main.rs", include_str!("main.rs")),
            ("commands.rs", include_str!("commands.rs")),
            ("dbus.rs", include_str!("dbus.rs")),
            ("ipc.rs", include_str!("ipc.rs")),
            ("tray.rs", include_str!("tray.rs")),
        ] {
            // rustfmt breaks a long call over lines; the guard reads it whole.
            let joined: String = source.split_whitespace().collect();
            callers.extend(std::iter::repeat_n(file, joined.matches(direct).count()));
        }
        assert_eq!(
            callers,
            ["app/words.rs"],
            "only App::put_up calls UiState::notify; raise a notice through it"
        );
    }

    /// A restart: a music store holding a flat `Alpha` and a bass-heavy `Beta`, the two voice
    /// presets, `Beta` and `Flat` saved as the two lanes' presets, and the window last on `edit`.
    fn restarted(tag: &str, edit: DeviceDirection) -> OnDisk {
        restarted_with(tag, edit, ("Beta", "Flat"))
    }

    /// [`restarted`] with the two saved names, music first.
    fn restarted_with(tag: &str, edit: DeviceDirection, saved: (&str, &str)) -> OnDisk {
        use crossfx_core::Preset;

        let root = ScratchDir::new(&format!("restart-{tag}"));
        let dir = root.join("factory");
        std::fs::create_dir_all(&dir).expect("create the preset directory");
        for (name, bass) in [("Alpha", 0.0), ("Beta", 0.6)] {
            let mut preset = Preset {
                name: name.to_owned(),
                ..Preset::default()
            };
            preset.set_effect(Effect::Bass, bass);
            crossfx_preset::save(&preset, &dir.join(format!("{name}.fac"))).expect("write");
        }

        let mut app = App::headless_for_tests();
        app.presets = crossfx_preset::PresetStore::with_dirs(vec![dir], root.join("user"));
        app.presets.rescan();
        let _voices = with_voice_presets(&mut app);
        app.settings.device_direction = edit;
        saved.0.clone_into(&mut app.settings.output_preset);
        saved.1.clone_into(&mut app.settings.input_preset);
        app.adopt_saved_presets();
        OnDisk { app, _root: root }
    }

    fn bass_of(app: &App) -> f32 {
        app.params().effect(Effect::Bass)
    }

    #[test]
    fn a_restart_editing_the_microphone_still_loads_the_speakers_saved_preset() {
        // The engine runs the speakers whenever their lane is on, whatever the window last edited:
        // loading only the edit direction's preset left them flat after this restart.
        let app = restarted("edit-input", DeviceDirection::Input);
        assert!(
            (bass_of(&app) - 0.6).abs() < 0.02,
            "the speakers run {} of bass, not Beta's",
            bass_of(&app)
        );
        assert_eq!(app.state.direction, DeviceDirection::Input);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Flat"));
        assert_eq!(
            app.input_params().highpass_hz,
            75.0,
            "the microphone runs Flat"
        );
    }

    #[test]
    fn a_restart_editing_the_speakers_still_loads_the_microphones_saved_preset() {
        // The engine runs the microphone beside the speakers whenever its lane is on, so it has to
        // be running its own preset from the start, not the unvoiced chain.
        let app = restarted("edit-output", DeviceDirection::Output);
        assert_eq!(
            app.input_params().highpass_hz,
            75.0,
            "the microphone runs Flat"
        );
        assert_eq!(app.state.direction, DeviceDirection::Output);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Beta"));
        assert!((bass_of(&app) - 0.6).abs() < 0.02);
    }

    #[test]
    fn the_lane_loaded_off_screen_at_start_comes_back_with_its_preset_selected() {
        let mut app = restarted("edit-input-then-output", DeviceDirection::Input);
        let (output, input) = (*app.params(), *app.input_params());
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Beta"));
        assert!(
            app.state.effect(Effect::Bass) > 0.0,
            "the sliders show Beta"
        );
        assert_eq!(*app.params(), output, "looking at the speakers moved them");
        assert_eq!(
            *app.input_params(),
            input,
            "looking away moved the microphone"
        );
    }

    #[test]
    fn a_restart_records_each_lanes_preset_under_its_own_key() {
        let app = restarted_with("keys", DeviceDirection::Input, ("Gone", "Flat"));
        // A saved music preset that no longer exists falls back to the first, under the music's
        // key; loading the speakers first wrote nothing into the microphone's, and the window
        // still edits the microphone.
        let first = app.presets.entries()[0].name.clone();
        assert_eq!(app.settings.output_preset, first);
        assert_eq!(app.settings.input_preset, "Flat");
        assert_eq!(app.settings.device_direction, DeviceDirection::Input);
    }

    #[test]
    fn a_restart_on_a_microphone_without_voice_presets_leaks_no_music_level_into_it() {
        let mut app = App::headless_for_tests();
        app.settings.device_direction = DeviceDirection::Input;
        app.settings.filter_q = 3.0;
        app.settings.master_gain = 9.0;
        app.adopt_saved_presets();
        assert_eq!(app.state.direction, DeviceDirection::Input);
        let unvoiced = unvoiced_input_params();
        assert_eq!(app.input_params().makeup_db, unvoiced.makeup_db);
        assert_eq!(app.input_params().filter_q, unvoiced.filter_q);
        assert_eq!(
            app.state.master_gain_db, unvoiced.makeup_db,
            "the window shows the voice"
        );
        assert_eq!(
            app.params().master_gain_db,
            9.0,
            "the music keeps its own gain"
        );
        assert_eq!(app.params().filter_q, 3.0);
    }

    #[test]
    fn a_restart_on_the_speakers_leaves_a_microphone_without_voice_presets_unvoiced() {
        let mut app = App::headless_for_tests();
        app.settings.master_gain = 9.0;
        app.settings.filter_q = 3.0;
        app.adopt_saved_presets();
        assert_eq!(app.state.direction, DeviceDirection::Output);
        let unvoiced = unvoiced_input_params();
        assert_eq!(app.input_params().makeup_db, unvoiced.makeup_db);
        assert_eq!(app.input_params().filter_q, unvoiced.filter_q);
        assert!(app.input_params().bands().1.iter().all(|&gain| gain == 0.0));
        assert_eq!(app.state.master_gain_db, 9.0);
        assert_eq!(app.params().master_gain_db, 9.0);
    }

    #[test]
    fn window_level_actions_are_accepted_without_touching_the_dsp() {
        let mut app = headless();
        let before = *app.params();
        app.handle(&[
            UiAction::OpenSettings,
            UiAction::OpenMenu,
            UiAction::Minimise,
            UiAction::DragWindow,
        ]);
        assert_eq!(*app.params(), before);
    }

    #[test]
    fn the_eq_toggle_reaches_the_snapshot() {
        let mut app = headless();
        assert!(app.params().eq_on);
        app.handle(&[UiAction::SetEqEnabled(false)]);
        assert!(!app.params().eq_on);
    }

    #[test]
    fn selecting_a_device_that_does_not_exist_is_ignored() {
        let mut app = headless();
        app.handle(&[UiAction::SelectDevice(7)]);
        assert!(app.state.selected_device().is_none());
        assert!(app.settings.output_device_name.is_empty());
    }

    fn device(name: &str, direction: DeviceDirection, is_default: bool) -> AudioDevice {
        AudioDevice {
            id: 0,
            name: name.to_owned(),
            description: name.to_owned(),
            is_default,
            direction,
            form_factor: "speaker".into(),
            is_virtual: false,
        }
    }

    /// An app whose presets are in a scratch directory of the test's own, which goes with it —
    /// also when the test panics. It stands in for the app everywhere.
    struct OnDisk {
        app: App,
        _root: ScratchDir,
    }

    impl std::ops::Deref for OnDisk {
        type Target = App;

        fn deref(&self) -> &App {
            &self.app
        }
    }

    impl std::ops::DerefMut for OnDisk {
        fn deref_mut(&mut self) -> &mut App {
            &mut self.app
        }
    }

    /// Builds a store with two real presets on disk, so `select_preset` has something to load.
    ///
    /// The directory is the caller's alone, and new — `tag` names it: these tests run on threads
    /// of one process, and a path shared between them meant each one wiped the presets another
    /// was in the middle of listing — a failure that only showed up under load.
    fn app_with_two_presets(tag: &str) -> OnDisk {
        use crossfx_core::Preset;

        let root = ScratchDir::new(&format!("device-memory-{tag}"));
        let dir = root.join("factory");
        std::fs::create_dir_all(&dir).expect("create the preset directory");
        for name in ["Alpha", "Beta"] {
            let preset = Preset {
                name: name.to_owned(),
                ..Preset::default()
            };
            crossfx_preset::save(&preset, &dir.join(format!("{name}.fac"))).expect("write");
        }

        let mut app = App::headless_for_tests();
        app.presets = crossfx_preset::PresetStore::with_dirs(vec![dir], root.join("user"));
        app.presets.rescan();
        app.state.presets = app
            .presets
            .entries()
            .iter()
            .map(|e| crossfx_ui::state::PresetEntry {
                name: e.name.clone(),
                modified: e.modified,
                factory: true,
            })
            .collect();
        app.state.devices = vec![
            device("alsa_output.headphones", DeviceDirection::Output, false),
            device("alsa_output.speakers", DeviceDirection::Output, true),
        ];
        OnDisk { app, _root: root }
    }

    #[test]
    fn a_device_brings_back_the_preset_it_was_last_used_with() {
        let mut app = app_with_two_presets("restores");
        let index_of = |app: &App, name: &str| {
            app.state
                .presets
                .iter()
                .position(|e| e.name == name)
                .expect("the preset is listed")
        };

        let alpha = index_of(&app, "Alpha");
        let beta = index_of(&app, "Beta");

        app.handle(&[UiAction::SelectDevice(0), UiAction::SelectPreset(alpha)]);
        app.handle(&[UiAction::SelectDevice(1), UiAction::SelectPreset(beta)]);

        // Back to the first device: its own preset should come with it.
        app.handle(&[UiAction::SelectDevice(0)]);
        assert_eq!(
            app.state.preset().map(|p| p.name.as_str()),
            Some("Alpha"),
            "the headphones should have brought Alpha back"
        );

        app.handle(&[UiAction::SelectDevice(1)]);
        assert_eq!(
            app.state.preset().map(|p| p.name.as_str()),
            Some("Beta"),
            "and the speakers should have brought Beta back"
        );
    }

    #[test]
    fn a_device_seen_for_the_first_time_leaves_the_preset_alone() {
        // Guessing here would change the sound on no evidence. Only a remembered device restores.
        let mut app = app_with_two_presets("first-seen");
        let beta = app
            .state
            .presets
            .iter()
            .position(|e| e.name == "Beta")
            .expect("listed");

        app.handle(&[UiAction::SelectPreset(beta)]);
        app.handle(&[UiAction::SelectDevice(0)]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Beta"));
    }

    #[test]
    fn the_device_memory_records_what_kind_of_device_it_was() {
        let mut app = app_with_two_presets("form-factor");
        let alpha = app
            .state
            .presets
            .iter()
            .position(|e| e.name == "Alpha")
            .expect("listed");
        app.handle(&[UiAction::SelectDevice(0), UiAction::SelectPreset(alpha)]);

        let config = app
            .settings
            .device_configs
            .iter()
            .find(|c| c.device_id == "alsa_output.headphones")
            .expect("the device was remembered");
        assert_eq!(config.preset, "Alpha");
        assert_eq!(
            config.device_form_factor, "speaker",
            "the form factor was dead data before this"
        );
    }

    #[test]
    fn the_saved_device_is_announced_once_each_time_it_appears() {
        let mut settings = Settings {
            windows_microphone: true,
            ..Settings::default()
        };
        settings.set_device_name(DeviceDirection::Input, "alsa_input.usb-fifine");
        settings.set_lane_enabled(DeviceDirection::Input, true);
        let without = vec![device("alsa_output.pci", DeviceDirection::Output, true)];
        let with = vec![
            device("alsa_output.pci", DeviceDirection::Output, true),
            device("alsa_input.usb-fifine", DeviceDirection::Input, false),
        ];
        let mut announced = None;
        let input = DeviceDirection::Input;

        // Not listed yet: nothing to say.
        assert_eq!(
            saved_device_to_announce(&settings, &without, input, false, &mut announced),
            None
        );
        // Listed: announced exactly once…
        assert_eq!(
            saved_device_to_announce(&settings, &with, input, false, &mut announced),
            Some(UiToAudio::SelectDevice {
                node_name: "alsa_input.usb-fifine".to_owned(),
                direction: DeviceDirection::Input,
            })
        );
        assert_eq!(
            saved_device_to_announce(&settings, &with, input, false, &mut announced),
            None
        );
        // …and once more after it was unplugged and came back.
        assert_eq!(
            saved_device_to_announce(&settings, &without, input, false, &mut announced),
            None
        );
        assert!(saved_device_to_announce(&settings, &with, input, false, &mut announced).is_some());
    }

    #[test]
    fn a_saved_name_is_only_announced_in_its_own_direction() {
        let mut settings = Settings::default();
        settings.set_device_name(DeviceDirection::Input, "fifine");
        settings.set_lane_enabled(DeviceDirection::Input, true);
        let devices = vec![device("fifine", DeviceDirection::Output, true)];
        let mut announced = None;
        assert_eq!(
            saved_device_to_announce(
                &settings,
                &devices,
                DeviceDirection::Input,
                false,
                &mut announced
            ),
            None
        );
        assert!(announced.is_none());
    }

    #[test]
    fn with_no_saved_device_nothing_is_announced() {
        let settings = Settings::default();
        let devices = vec![device("alsa_output.pci", DeviceDirection::Output, true)];
        for direction in DeviceDirection::ALL {
            let mut announced = None;
            assert_eq!(
                saved_device_to_announce(&settings, &devices, direction, false, &mut announced),
                None
            );
        }
    }

    /// The engine runs both lanes, so a start-up with both lanes on in the settings file brings
    /// both saved devices back — the speakers and the microphone, not one or the other.
    #[test]
    fn both_lanes_saved_devices_are_announced_when_both_lanes_were_on() {
        let mut settings = Settings {
            windows_microphone: true,
            ..Settings::default()
        };
        settings.set_device_name(DeviceDirection::Output, "alsa_output.pci");
        settings.set_device_name(DeviceDirection::Input, "alsa_input.usb-fifine");
        settings.set_lane_enabled(DeviceDirection::Input, true);
        // The window was last editing the speakers; that says nothing about the microphone's lane.
        settings.set_edit_direction(DeviceDirection::Output);
        let devices = vec![
            device("alsa_output.pci", DeviceDirection::Output, true),
            device("alsa_input.usb-fifine", DeviceDirection::Input, false),
        ];

        let mut announced = [None, None];
        let sent: Vec<UiToAudio> = DeviceDirection::ALL
            .into_iter()
            .filter_map(|direction| {
                saved_device_to_announce(
                    &settings,
                    &devices,
                    direction,
                    false,
                    &mut announced[lane_index(direction)],
                )
            })
            .collect();
        assert_eq!(
            sent,
            [
                UiToAudio::SelectDevice {
                    node_name: "alsa_output.pci".to_owned(),
                    direction: DeviceDirection::Output,
                },
                UiToAudio::SelectDevice {
                    node_name: "alsa_input.usb-fifine".to_owned(),
                    direction: DeviceDirection::Input,
                },
            ]
        );
    }

    #[test]
    fn a_saved_microphone_is_not_announced_while_its_lane_is_off() {
        let mut settings = Settings::default();
        settings.set_device_name(DeviceDirection::Input, "alsa_input.usb-fifine");
        settings.set_lane_enabled(DeviceDirection::Input, false);
        let devices = vec![device(
            "alsa_input.usb-fifine",
            DeviceDirection::Input,
            true,
        )];
        let mut announced = None;
        assert_eq!(
            saved_device_to_announce(
                &settings,
                &devices,
                DeviceDirection::Input,
                false,
                &mut announced
            ),
            None,
            "a detached lane stays detached across a restart"
        );
        assert!(announced.is_none());
    }

    // ---- what the engine is told about each lane ------------------------------------------

    const OUT: DeviceDirection = DeviceDirection::Output;
    const IN: DeviceDirection = DeviceDirection::Input;

    fn select(name: &str, direction: DeviceDirection) -> UiToAudio {
        UiToAudio::SelectDevice {
            node_name: name.to_owned(),
            direction,
        }
    }

    fn both_devices() -> Vec<AudioDevice> {
        vec![
            device("alsa_output.pci", OUT, true),
            device("alsa_input.usb-fifine", IN, false),
        ]
    }

    /// What a device list has the engine told about attaching lanes: its `SelectDevice`s, without
    /// the rankings (U4) the same list sends when it teaches the priority list something.
    fn announcements(app: &mut App, devices: Vec<AudioDevice>) -> Vec<UiToAudio> {
        app.adopt_device_list(devices)
            .into_iter()
            .filter(|message| matches!(message, UiToAudio::SelectDevice { .. }))
            .collect()
    }

    /// An app whose settings name a speaker and a microphone, the microphone lane switched `on` or
    /// off, and the window editing `edit` — the shape a restart comes back to.
    fn app_remembering(input_on: bool, edit: DeviceDirection) -> App {
        let mut app = headless();
        app.settings.set_device_name(OUT, "alsa_output.pci");
        app.settings.set_device_name(IN, "alsa_input.usb-fifine");
        app.settings.set_lane_enabled(IN, input_on);
        app.settings.set_edit_direction(edit);
        app.state.direction = edit;
        app
    }

    #[test]
    fn looking_at_the_microphone_list_then_a_device_list_sends_no_select_device() {
        let mut app = app_remembering(false, OUT);
        // Start-up: the speakers the settings name go to the engine, once.
        assert_eq!(
            announcements(&mut app, both_devices()),
            [select("alsa_output.pci", OUT)]
        );
        // Opening the other lane's list to look at it is a SetEditDirection and nothing more…
        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert_eq!(app.settings.device_direction, IN);
        // …so the rescan that follows has nothing to tell the engine.
        assert_eq!(announcements(&mut app, both_devices()), []);
        assert_eq!(announcements(&mut app, both_devices()), []);
        assert_eq!(
            app.state.selected_input, None,
            "the microphone still shows Off"
        );
    }

    #[test]
    fn a_detached_microphone_is_not_attached_by_a_restart_that_was_editing_it() {
        // The settings file a restart reads after the user looked at the microphone list: the
        // edit direction says Input, the microphone lane says off.
        let mut app = app_remembering(false, IN);
        assert_eq!(
            announcements(&mut app, both_devices()),
            [select("alsa_output.pci", OUT)]
        );
        // With no speaker remembered either, the engine is left to its own device rules.
        let mut app = app_remembering(false, IN);
        app.settings.set_device_name(OUT, "");
        assert_eq!(announcements(&mut app, both_devices()), []);
    }

    #[test]
    fn a_restart_with_both_lanes_on_announces_both_saved_devices_whatever_the_window_edited() {
        for edit in [OUT, IN] {
            let mut app = app_remembering(true, edit);
            assert_eq!(
                announcements(&mut app, both_devices()),
                [
                    select("alsa_output.pci", OUT),
                    select("alsa_input.usb-fifine", IN)
                ],
                "editing {edit:?}"
            );
        }
    }

    #[test]
    fn with_the_speakers_switched_off_only_the_microphone_is_announced() {
        let mut app = app_remembering(true, OUT);
        app.settings.set_lane_enabled(OUT, false);
        assert_eq!(
            announcements(&mut app, both_devices()),
            [select("alsa_input.usb-fifine", IN)]
        );
    }

    #[test]
    fn with_both_lanes_off_nothing_is_announced() {
        let mut app = app_remembering(false, IN);
        app.settings.set_lane_enabled(OUT, false);
        assert_eq!(announcements(&mut app, both_devices()), []);
    }

    #[test]
    fn a_start_with_the_speakers_switched_off_detaches_their_lane_before_anything_else() {
        let mut settings = Settings::default();
        assert!(
            !startup_messages(&settings).contains(&UiToAudio::DetachLane(OUT)),
            "the engine starts with the speakers' lane on, and a fresh install keeps it"
        );
        settings.set_lane_enabled(OUT, false);
        let messages = startup_messages(&settings);
        assert!(messages.contains(&UiToAudio::DetachLane(OUT)));
        assert!(
            !messages.contains(&UiToAudio::DetachLane(IN)),
            "the input lane starts detached and needs no word"
        );
        assert!(
            matches!(messages[0], UiToAudio::SeedRememberedDefaults { .. }),
            "what a killed run displaced still goes first"
        );
    }

    #[test]
    fn each_lane_is_announced_once_wherever_the_window_looks() {
        let mut app = app_remembering(true, OUT);
        app.state.devices = both_devices();
        app.handle(&[UiAction::SelectDevice(1)]);
        app.handle(&[UiAction::SetEditDirection(OUT)]);
        assert_eq!(app.settings.device_direction, OUT);
        // Headless, so the pick itself sent nothing; the list after it names each enabled lane's
        // device once, the lane the window moved away from included.
        assert_eq!(
            announcements(&mut app, both_devices()),
            [
                select("alsa_output.pci", OUT),
                select("alsa_input.usb-fifine", IN)
            ]
        );
        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert_eq!(announcements(&mut app, both_devices()), []);
    }

    #[test]
    fn a_device_list_that_changes_around_the_saved_devices_sends_nothing_again() {
        let mut app = app_remembering(true, IN);
        assert_eq!(announcements(&mut app, both_devices()).len(), 2);
        let mut more = both_devices();
        more.push(device("bluez_output.headset", OUT, false));
        assert_eq!(announcements(&mut app, more), []);
    }

    #[test]
    fn switching_off_the_microphone_hands_nothing_to_the_speakers() {
        let mut app = app_remembering(true, OUT);
        app.state.devices = both_devices();
        app.handle(&[UiAction::SelectDevice(1)]);
        // What a send would have recorded, since a headless app has no engine to send to.
        app.announced_device = [
            Some("alsa_output.pci".to_owned()),
            Some("alsa_input.usb-fifine".to_owned()),
        ];

        app.handle(&[UiAction::DetachInput]);

        assert!(!app.settings.lane_enabled(IN));
        assert_eq!(
            app.announced_device,
            [Some("alsa_output.pci".to_owned()), None],
            "the speakers' record is untouched"
        );
        // The engine runs the speakers' lane already; there is nothing to move it to.
        assert_eq!(app.saved_devices_for_engine(), []);
    }

    #[cfg(windows)]
    #[test]
    fn a_saved_cable_that_is_gone_gives_way_to_the_microphone_in_use() {
        const CABLE: &str = "{0.0.1.00000000}.{cable-out}";
        const REAL: &str = "alsa_input.usb-fifine";
        let cable = AudioDevice {
            description: "CABLE Output (VB-Audio Virtual Cable)".to_owned(),
            is_virtual: true,
            ..device(CABLE, IN, false)
        };
        let attached = |name: &str| AudioToUi::Attached {
            direction: IN,
            node_name: Some(name.to_owned()),
        };
        // What 1.2.x left: the cable picked while it was listed, and learnt by its name.
        let mut app = app_remembering(true, OUT);
        let mut with_cable = both_devices();
        with_cable.push(cable);
        app.adopt_device_list(with_cable.clone());
        app.settings.set_device_name(IN, CABLE);
        app.users_microphone = None;
        assert!(engine_start_options(&app.settings, "en").input_device_is_cable);

        // Listed, it is the user's to keep, wherever the engine puts the lane.
        assert_eq!(announcements(&mut app, with_cable), [select(CABLE, IN)]);
        app.receive(attached(REAL));
        assert_eq!(app.settings.device_name(IN), CABLE);

        // Gone at the next start: the lane is asked for all the same, once…
        app.announced_device = [None, None];
        app.attached = [None, None];
        let said = announcements(&mut app, both_devices());
        assert!(said.contains(&select(CABLE, IN)), "{said:?}");
        assert_eq!(announcements(&mut app, both_devices()), []);
        // …and the microphone the engine finds is saved, with no word of the user's on it.
        app.receive(attached(REAL));
        assert_eq!(app.settings.device_name(IN), REAL);
        assert_eq!(app.users_microphone, None);
        assert_eq!(announcements(&mut app, both_devices()), []);
        assert!(!engine_start_options(&app.settings, "en").input_device_is_cable);
    }

    #[test]
    fn a_saved_microphone_that_is_unplugged_stays_saved() {
        let mut app = app_remembering(true, OUT);
        let mut devices = both_devices();
        devices.push(device("alsa_input.webcam", IN, false));
        app.adopt_device_list(devices.clone());
        devices.remove(1);
        app.adopt_device_list(devices);
        app.receive(AudioToUi::Attached {
            direction: IN,
            node_name: Some("alsa_input.webcam".to_owned()),
        });
        assert_eq!(app.settings.device_name(IN), "alsa_input.usb-fifine");
    }

    #[test]
    fn a_lane_switched_back_on_is_announced_again() {
        let mut app = app_remembering(true, OUT);
        app.state.devices = both_devices();
        app.announced_device = [
            Some("alsa_output.pci".to_owned()),
            Some("alsa_input.usb-fifine".to_owned()),
        ];
        app.handle(&[UiAction::DetachInput]);
        app.settings.set_lane_enabled(IN, true);
        assert_eq!(
            app.saved_devices_for_engine(),
            [select("alsa_input.usb-fifine", IN)]
        );
    }

    #[test]
    fn a_detached_lane_is_forgotten_by_the_announcement_bookkeeping() {
        let mut settings = Settings::default();
        settings.set_device_name(IN, "alsa_input.usb-fifine");
        settings.set_lane_enabled(IN, false);
        let mut announced = Some("alsa_input.usb-fifine".to_owned());
        assert_eq!(
            saved_device_to_announce(&settings, &both_devices(), IN, false, &mut announced),
            None
        );
        assert_eq!(announced, None);
    }

    #[test]
    fn picking_a_device_records_it_as_announced() {
        let mut app = headless();
        app.state.devices = vec![
            device("alsa_output.pci", DeviceDirection::Output, true),
            device("alsa_input.usb-fifine", DeviceDirection::Input, false),
        ];
        app.handle(&[UiAction::SelectDevice(1)]);
        assert_eq!(
            app.settings.device_name(DeviceDirection::Input),
            "alsa_input.usb-fifine"
        );
        assert_eq!(app.settings.device_direction, DeviceDirection::Input);
        // No engine in a headless app, so nothing was sent and nothing is on record; the
        // announcement bookkeeping only follows an actual send.
        assert_eq!(app.announced_device, [None, None]);
    }

    #[test]
    fn picking_a_microphone_switches_its_lane_on_and_leaves_the_speakers_lane_alone() {
        let mut app = headless();
        app.settings.set_lane_enabled(DeviceDirection::Input, false);
        app.state.devices = vec![
            device("alsa_output.pci", DeviceDirection::Output, true),
            device("alsa_input.usb-fifine", DeviceDirection::Input, false),
        ];

        app.handle(&[UiAction::SelectDevice(1)]);
        assert!(
            app.settings.lane_enabled(DeviceDirection::Input),
            "the next start brings the microphone back"
        );
        assert!(app.settings.lane_enabled(DeviceDirection::Output));

        // And picking speakers afterwards says nothing about the microphone.
        app.handle(&[UiAction::SelectDevice(0)]);
        assert!(app.settings.lane_enabled(DeviceDirection::Input));
        assert_eq!(
            app.settings.device_name(DeviceDirection::Input),
            "alsa_input.usb-fifine"
        );
    }

    #[test]
    fn a_status_says_whether_its_own_lane_is_active_and_nothing_about_the_other() {
        let mut app = headless();
        app.settings.set_lane_enabled(DeviceDirection::Input, true);
        app.state.output_active = true;
        let status = crossfx_core::AudioStatus {
            processing: true,
            sample_rate: 16_000,
            channels: 1,
            ..crossfx_core::AudioStatus::default()
        };
        app.receive(AudioToUi::Status {
            direction: DeviceDirection::Input,
            status,
        });
        assert!(app.state.input_active);
        assert!(app.state.output_active, "the speakers said nothing");
        assert_eq!(app.audio_status_for(DeviceDirection::Input), &status);
        assert_eq!(
            app.audio_status_for(DeviceDirection::Output),
            &crossfx_core::AudioStatus::default()
        );

        app.receive(AudioToUi::Status {
            direction: DeviceDirection::Output,
            status: crossfx_core::AudioStatus {
                processing: false,
                ..status
            },
        });
        assert!(!app.state.output_active);
        assert!(app.state.input_active);
    }

    #[test]
    fn a_lane_that_loses_its_nodes_stops_being_active_at_once() {
        let mut app = lanes();
        app.state.output_active = true;
        app.state.input_active = true;
        app.receive(AudioToUi::Attached {
            direction: DeviceDirection::Input,
            node_name: None,
        });
        assert!(!app.state.input_active);
        assert!(app.state.output_active, "the other lane is its own");
        assert_eq!(app.attached(DeviceDirection::Input), None);
    }

    #[test]
    fn the_picture_is_the_edited_lanes_and_the_microphone_telemetry_the_input_lanes() {
        let music = Meters {
            active: true,
            sample_rate: 48_000,
            gate_reduction_db: 0.0,
            noise_floor_db: 0.0,
            ..Meters::default()
        };
        let mut voice = Meters {
            active: false,
            sample_rate: 16_000,
            gate_reduction_db: 7.5,
            noise_floor_db: -52.0,
            voice_probability: 0.9,
            denoise_reduction_db: 11.0,
            ..Meters::default()
        };
        voice.spectrum[0] = 0.5;

        // Editing the speakers: the analyser and the band limit are the music chain's, and the
        // strip still reads the microphone.
        let mut state = UiState::default();
        show_meters(&mut state, &music, &voice);
        assert!(state.audio_active);
        assert_eq!(state.sample_rate, 48_000);
        assert_eq!(state.spectrum, music.spectrum);
        assert_eq!(state.gate_reduction_db, 7.5);
        assert_eq!(state.noise_floor_db, -52.0);
        assert_eq!(state.voice_probability, 0.9);
        assert_eq!(state.denoise_reduction_db, 11.0);

        // Editing the microphone: both are the voice chain's.
        show_meters(&mut state, &voice, &voice);
        assert!(!state.audio_active);
        assert_eq!(state.sample_rate, 16_000);
        assert_eq!(state.spectrum, voice.spectrum);
        assert_eq!(state.gate_reduction_db, 7.5);
    }

    #[test]
    fn an_engine_error_and_a_disconnect_are_shown_as_notices() {
        let mut app = headless();
        app.receive(AudioToUi::Disconnected {
            reason: "gone".to_owned(),
        });
        assert_eq!(
            app.state.notification.as_deref(),
            Some("Audio disconnected")
        );
        app.receive(AudioToUi::Error {
            direction: Some(DeviceDirection::Input),
            message: crossfx_audio::AudioError::NoInputDevices.to_string(),
        });
        assert_eq!(
            app.state.notification.as_deref(),
            Some("No microphones are present")
        );
    }

    #[test]
    fn a_disconnect_is_shown_in_the_interfaces_words_never_with_the_engines_reason() {
        // The reasons the engine gives (`disconnect` in `crossfx-audio`'s engine): log lines in
        // English, which the window would otherwise show in every language.
        for reason in ["restart requested", "the server went away", ""] {
            let mut app = headless();
            app.receive(AudioToUi::Disconnected {
                reason: reason.to_owned(),
            });
            assert_eq!(
                app.state.notification.as_deref(),
                Some(tr("Audio disconnected").as_str()),
                "{reason:?}"
            );
        }
    }

    #[test]
    fn the_disconnect_notice_is_translated_in_every_language() {
        for language in i18n::LANGUAGES
            .iter()
            .filter(|language| language.code != "en")
        {
            let table = i18n::Catalogue::for_language(language);
            let shown = table
                .get("Audio disconnected")
                .unwrap_or_else(|| panic!("{} has no translation", language.code));
            assert_ne!(shown, "Audio disconnected", "{}", language.code);
            assert!(
                !shown.trim_end().ends_with([':', '：']),
                "{}: {shown:?} is a whole notice, not a label for a reason",
                language.code
            );
        }
    }

    #[test]
    fn a_missing_virtual_device_links_to_vb_cables_page_only_while_no_cable_is_there() {
        use crossfx_audio::AudioError;
        use crossfx_ui::state::NoticeLink;
        let errors = [
            AudioError::NoVirtualDevice,
            AudioError::NoVirtualInputDevice,
            AudioError::VirtualInputDeviceInUse,
        ];
        for error in &errors {
            let mut app = headless();
            app.read_cable_missing = || true;
            app.receive(AudioToUi::Error {
                direction: None,
                message: error.to_string(),
            });
            assert_eq!(
                app.state.notice_link,
                Some(NoticeLink::VbCable),
                "{error:?}"
            );
            // Settings ▸ Audio offers it too, from what was read.
            let mut settings = app.settings_state();
            app.refresh_settings_state(&mut settings);
            assert!(settings.cable_missing);
            // A later notice never carries the link.
            app.receive(AudioToUi::Error {
                direction: None,
                message: AudioError::NoInputDevices.to_string(),
            });
            assert_eq!(app.state.notice_link, None);

            // A cable is there, whoever made it: the notice says what to do, with no link.
            let mut app = headless();
            app.read_cable_missing = || false;
            app.receive(AudioToUi::Error {
                direction: None,
                message: error.to_string(),
            });
            assert!(app.state.notification.is_some());
            assert_eq!(app.state.notice_link, None, "{error:?}");
        }
        // Another error never links, whatever is installed.
        let mut app = headless();
        app.read_cable_missing = || true;
        app.receive(AudioToUi::Error {
            direction: None,
            message: AudioError::NoOutputDevices.to_string(),
        });
        assert_eq!(app.state.notice_link, None);
        assert!(!needs_a_virtual_cable("something a later engine says"));
    }

    #[test]
    fn a_notice_the_pointer_is_on_stays_up() {
        let mut app = headless();
        app.raise_notice("Preset: Rock");
        let raised = app
            .state
            .notice_clock
            .as_ref()
            .map(|(_, since)| *since)
            .expect("stamped");
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.handle(&[UiAction::HoldNotice]);
        let held = app
            .state
            .notice_clock
            .as_ref()
            .map(|(_, since)| *since)
            .expect("still stamped");
        assert!(held > raised, "the clock starts again");
        assert!(
            !app.state
                .expire_notification(raised + crossfx_ui::state::NOTICE_LIFETIME)
        );
        assert!(app.state.notification.is_some());
    }

    #[test]
    fn the_cable_notices_and_their_link_fit_the_lite_strip_in_every_language() {
        // The Lite window's strip is one line (`crossfx_ui::views::lite`): the cause, the remedy
        // and the "Get VB-CABLE…" button have to fit it, at no less than the smallest size the
        // strip sets its line in, so that nothing of them is cut.
        use crossfx_audio::AudioError;
        use crossfx_core::i18n::{Catalogue, LANGUAGES};
        use crossfx_ui::views::lite::{NOTICE_LINK_GAP, notice_strip_font};
        let english: Vec<String> = [
            AudioError::NoVirtualDevice,
            AudioError::NoVirtualInputDevice,
            AudioError::VirtualInputDeviceInUse,
        ]
        .iter()
        .map(|error| engine_error_notice(&error.to_string()))
        .collect();
        // As the strip measures it: a point short of its width.
        let room = crossfx_ui::layout::lite::notification().width() - 1.0;
        let smallest =
            crossfx_ui::views::pro::caption_font(crossfx_ui::views::lite::NOTICE_FONT_PX).size
                * crossfx_ui::dialogs::MIN_FIT_SCALE;
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(crossfx_ui::theme::font_definitions());
        let mut problems = Vec::new();
        ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
            for language in &LANGUAGES {
                let table = Catalogue::for_language(language);
                let label = table
                    .get(crossfx_ui::state::GET_VB_CABLE)
                    .unwrap_or(crossfx_ui::state::GET_VB_CABLE)
                    .to_owned();
                for (key, linked) in english.iter().flat_map(|key| [(key, true), (key, false)]) {
                    let line = table.get(key).unwrap_or(key).to_owned();
                    let label = if linked { label.clone() } else { String::new() };
                    let font = notice_strip_font(
                        ui.ctx(),
                        &line,
                        linked.then_some(label.clone()).as_slice(),
                        room,
                    );
                    let width = |text: &str| {
                        ui.painter()
                            .layout_no_wrap(
                                text.to_owned(),
                                font.clone(),
                                eframe::egui::Color32::PLACEHOLDER,
                            )
                            .size()
                            .x
                    };
                    let total = if linked {
                        width(&line) + NOTICE_LINK_GAP + width(&label)
                    } else {
                        width(&line)
                    };
                    if total > room || font.size < smallest - 0.01 {
                        problems.push(format!(
                            "{}: {line:?} and {label:?} are {total:.0} of {room} at {}",
                            language.code, font.size
                        ));
                    }
                }
            }
        })
        .drop_without_applying_deltas();
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn every_engine_error_is_shown_as_a_sentence_of_the_interface_never_as_the_engines_log_line() {
        use crossfx_audio::AudioError;
        let cases = [
            (
                AudioError::NoOutputDevices,
                "No playback devices are present",
            ),
            (AudioError::NoInputDevices, "No microphones are present"),
            (
                AudioError::DeviceNotPresent,
                "The selected device is not present",
            ),
            (
                AudioError::DeviceUnavailable,
                "The audio device is unavailable",
            ),
            (
                AudioError::PipewireUnavailable("connection refused (os error 111)".to_owned()),
                "PipeWire is not available",
            ),
            (
                AudioError::PipewireDisconnected,
                "The connection to PipeWire was lost",
            ),
            (
                AudioError::FormatNegotiation,
                "The audio format could not be agreed with PipeWire",
            ),
            (
                AudioError::NoVirtualDevice,
                "No virtual playback device: install VB-CABLE",
            ),
            (
                AudioError::NoVirtualInputDevice,
                "No virtual cable left for the microphone: install one",
            ),
            (
                AudioError::VirtualInputDeviceInUse,
                "The virtual cable is in use: choose another device or add a cable",
            ),
            (
                AudioError::VirtualDeviceInExclusiveUse,
                "The audio device is unavailable",
            ),
            (
                AudioError::DeviceInExclusiveUse,
                "The audio device is unavailable",
            ),
            (
                AudioError::SteppedAsideForAnotherSession,
                "The audio device is unavailable",
            ),
            (
                AudioError::SteppedAsideForAnotherProgram,
                "The audio device is unavailable",
            ),
            (
                AudioError::SteppedAsideForProcessor,
                "The audio device is unavailable",
            ),
            (
                AudioError::WindowsAudioUnavailable("IMMDeviceEnumerator: 0x80070422".to_owned()),
                "The Windows audio service is not available",
            ),
        ];
        for (error, shown) in cases {
            assert_eq!(engine_error_notice(&error.to_string()), shown, "{error:?}");
        }
        assert_eq!(
            engine_error_notice("something a later engine says"),
            "The audio engine reported an error",
            "an unknown text is not shown as it came"
        );
    }

    #[test]
    fn the_status_shown_is_the_edited_lanes_and_each_lane_keeps_its_own() {
        let mut app = headless();
        app.audio_status[lane_index(DeviceDirection::Output)].channels = 8;
        app.audio_status[lane_index(DeviceDirection::Input)].sample_rate = 16_000;
        app.attached[lane_index(DeviceDirection::Input)] = Some("alsa_input.usb-fifine".to_owned());

        app.state.direction = DeviceDirection::Output;
        assert_eq!(app.audio_status().channels, 8);
        app.state.direction = DeviceDirection::Input;
        assert_eq!(app.audio_status().sample_rate, 16_000);
        assert_eq!(app.audio_status().channels, 2, "not the output lane's");

        assert_eq!(app.audio_status_for(DeviceDirection::Output).channels, 8);
        assert_eq!(
            app.attached(DeviceDirection::Input),
            Some("alsa_input.usb-fifine")
        );
        assert_eq!(app.attached(DeviceDirection::Output), None);
    }

    // ---- presets on disk: rename, import, export -------------------------------------------

    /// An app whose preset store and export directory live in a scratch directory of their own,
    /// so these tests can run in parallel and never touch the user's files.
    fn with_store() -> (App, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("scratch directory");
        let mut app = headless();
        app.presets = PresetStore::with_dirs(Vec::new(), dir.path().join("user"));
        app.export_dir = dir.path().join("export");
        (app, dir)
    }

    fn add_user_preset(app: &mut App, name: &str) {
        let preset = Preset {
            name: name.to_owned(),
            ..Preset::default()
        };
        app.presets.save_as(&preset, name).expect("preset saved");
        app.refresh_preset_list();
    }

    fn names(app: &App) -> Vec<&str> {
        app.state.presets.iter().map(|p| p.name.as_str()).collect()
    }

    /// Export `name` through the Export window as `app` opens it for the speakers, and read the
    /// file back.
    fn export_through_the_window(app: &mut App, dir: &tempfile::TempDir, name: &str) -> Preset {
        let names: Vec<String> = app.state.presets.iter().map(|p| p.name.clone()).collect();
        let state = app.export_window(DeviceDirection::Output, names);
        export_from_the_open_window(app, dir, &state, name)
    }

    /// Export `name` through the Export window `state`, already open, and read the file back.
    fn export_from_the_open_window(
        app: &mut App,
        dir: &tempfile::TempDir,
        state: &ExportState,
        name: &str,
    ) -> Preset {
        let mut state = state.clone();
        let at = state
            .presets
            .iter()
            .position(|n| n == name)
            .expect("listed");
        app.handle_export(&PresetsAction::ToggleExport(at), &mut state);
        app.handle_export(&PresetsAction::Export, &mut state);
        if !state.collisions.is_empty() {
            app.handle_export(
                &PresetsAction::Overwrite(OverwriteChoice::OverwriteAll),
                &mut state,
            );
        }
        crossfx_preset::load(&dir.path().join("export").join(format!("{name}.fac")))
            .expect("the export")
    }

    #[test]
    fn at_interface_and_sound_the_export_window_keeps_the_end_bands_where_they_are_when_asked() {
        // Roadmap 0.5.0 §14 #56: from Interface and sound on, the Export window offers to leave
        // the end bands where they are; unticked it shifts them as 0.4.0 does, and below that
        // level it never offers and always shifts, whatever the setting says.
        let (mut app, dir) = with_store();
        let mut wide = Preset {
            name: "Wide".into(),
            ..Preset::default()
        };
        wide.eq_bands[0].center_hz = 46.0;
        wide.eq_bands[9].center_hz = 20_000.0;
        app.presets.save_as(&wide, "Wide").expect("saved");
        app.refresh_preset_list();

        let state = app.export_window(DeviceDirection::Output, vec!["Wide".into()]);
        assert!(!state.end_bands_offered, "not offered at Off");
        assert_eq!(
            export_through_the_window(&mut app, &dir, "Wide").eq_bands[0].center_hz,
            62.5
        );

        app.set_windows_parity(WindowsParity::Sound, false)
            .expect("offered");
        let mut state = app.export_window(DeviceDirection::Output, vec!["Wide".into()]);
        assert!(state.end_bands_offered && !state.end_bands_as_they_are);
        assert!(
            !app.export_window(DeviceDirection::Input, Vec::new())
                .end_bands_offered,
            "a voice preset has no reader in the original"
        );
        assert_eq!(
            export_through_the_window(&mut app, &dir, "Wide").eq_bands[0].center_hz,
            62.5
        );

        app.handle_export(&PresetsAction::ToggleEndBands, &mut state);
        assert!(state.end_bands_as_they_are);
        assert!(app.settings.export_unshifted, "the choice is kept");
        let exported = export_through_the_window(&mut app, &dir, "Wide");
        assert_eq!(
            exported.eq_bands, wide.eq_bands,
            "the end bands where they were tuned"
        );

        // Back at Off the choice waits, and 0.4.0's export comes back.
        app.set_windows_parity(WindowsParity::Off, false)
            .expect("offered");
        assert!(app.settings.export_unshifted);
        assert_eq!(
            export_through_the_window(&mut app, &dir, "Wide").eq_bands[0].center_hz,
            62.5
        );
        let state = app.export_window(DeviceDirection::Output, vec!["Wide".into()]);
        assert!(!state.end_bands_offered);
    }

    #[test]
    fn an_open_export_window_follows_the_level_and_exports_as_it_shows() {
        let (mut app, dir) = with_store();
        let mut wide = Preset {
            name: "Wide".into(),
            ..Preset::default()
        };
        wide.eq_bands[0].center_hz = 46.0;
        app.presets.save_as(&wide, "Wide").expect("saved");
        app.refresh_preset_list();
        app.set_export_unshifted(true);

        // (a) Opened at Interface and sound, ticked; a keybind takes the level to Off.
        app.set_windows_parity(WindowsParity::Sound, false)
            .expect("offered");
        let mut state = app.export_window(DeviceDirection::Output, vec!["Wide".into()]);
        assert!(state.end_bands_offered && state.end_bands_as_they_are);
        app.set_windows_parity(WindowsParity::Off, false)
            .expect("offered");
        // Not drawn since: the export does what the window still shows.
        assert_eq!(
            export_from_the_open_window(&mut app, &dir, &state, "Wide").eq_bands[0].center_hz,
            46.0
        );
        // Drawn again: the choice is gone from it, and from the export.
        app.refresh_export_state(&mut state);
        assert!(!state.end_bands_offered);
        assert_eq!(
            export_from_the_open_window(&mut app, &dir, &state, "Wide").eq_bands[0].center_hz,
            62.5
        );

        // (b) Opened at Off with the choice saved earlier; the level goes to Interface and sound.
        let mut state = app.export_window(DeviceDirection::Output, vec!["Wide".into()]);
        assert!(!state.end_bands_offered);
        app.set_windows_parity(WindowsParity::Sound, false)
            .expect("offered");
        // The window never offered the choice, so the export shifts as 0.4.0 does.
        assert_eq!(
            export_from_the_open_window(&mut app, &dir, &state, "Wide").eq_bands[0].center_hz,
            62.5
        );
        // Drawn again it offers it, ticked as saved, and exports as it shows.
        app.refresh_export_state(&mut state);
        assert!(state.end_bands_offered && state.end_bands_as_they_are);
        assert_eq!(
            export_from_the_open_window(&mut app, &dir, &state, "Wide").eq_bands[0].center_hz,
            46.0
        );
    }

    #[test]
    fn renaming_a_user_preset_moves_the_file_and_keeps_it_selected() {
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mine");
        app.select_preset(0);
        assert!(app.loaded_preset.is_some());

        app.rename_preset("Yours");

        assert_eq!(names(&app), ["Yours"]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Yours"));
        assert!(!app.state.preset().is_some_and(|p| p.modified));
        assert_eq!(app.settings.selected_preset(), "Yours");
        assert_eq!(
            app.loaded_preset.as_ref().map(|p| p.name.as_str()),
            Some("Yours")
        );
        assert!(dir.path().join("user/Yours.fac").is_file());
        assert!(!dir.path().join("user/Mine.fac").exists());
    }

    #[test]
    fn a_factory_preset_refuses_to_be_renamed() {
        let mut app = with_presets(&["Jazz"]);
        app.rename_preset("Blues");
        assert_eq!(names(&app), ["Jazz"]);
        assert!(app.state.notification.is_some());
    }

    #[test]
    fn renaming_onto_an_existing_name_is_refused_case_insensitively() {
        let (mut app, _dir) = with_store();
        add_user_preset(&mut app, "Alpha");
        add_user_preset(&mut app, "Beta");
        app.select_preset(0);

        app.rename_preset("beta");

        assert_eq!(names(&app), ["Alpha", "Beta"]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Alpha"));
        assert!(app.state.notification.is_some());
        assert!(!app.is_preset_name_available("BETA"));
        assert!(app.is_preset_name_available("Gamma"));
        assert!(!app.is_preset_name_available("   "));
    }

    #[test]
    fn renaming_to_the_same_or_an_empty_name_changes_nothing() {
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mine");
        app.select_preset(0);

        app.rename_preset("Mine");
        app.rename_preset("   ");

        assert_eq!(names(&app), ["Mine"]);
        assert!(dir.path().join("user/Mine.fac").is_file());
        assert!(app.state.notification.is_none());
    }

    #[test]
    fn the_rename_editor_renames_the_preset_it_was_opened_for_and_nothing_else() {
        // FA: Enter renamed whatever was selected by then — a headphone's preset brought back,
        // the next one a keybind stepped to.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "A");
        add_user_preset(&mut app, "B");
        app.handle(&[UiAction::SelectPreset(at(&app, "A"))]);
        app.handle(&[UiAction::SelectPreset(at(&app, "B"))]);

        assert!(!app.rename_preset_opened_for(DeviceDirection::Output, "A", "Renamed"));
        assert_eq!(names(&app), ["A", "B"], "B is not renamed in A's place");
        assert!(app.state.notification.is_some(), "the window says so");
        assert!(!app.rename_preset_opened_for(DeviceDirection::Input, "B", "Renamed"));
        assert_eq!(names(&app), ["A", "B"], "nor on another lane");

        assert!(app.rename_preset_opened_for(DeviceDirection::Output, "B", "Renamed"));
        assert_eq!(names(&app), ["A", "Renamed"]);
        assert!(dir.path().join("user/Renamed.fac").is_file());
    }

    #[test]
    fn a_preset_edited_while_its_new_name_was_typed_is_not_renamed_and_keeps_its_mark() {
        // FA: a `--set-band-gain` from a script between the offer and Enter; the rename found no
        // autosave to move, the list read back dropped the `*`, and the edit was lost.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "A");
        app.handle(&[UiAction::SelectPreset(at(&app, "A"))]);
        app.handle(&[UiAction::SetBandGain(2, 5.0)]);
        let edited = gains(&app);

        assert!(!app.rename_preset_opened_for(DeviceDirection::Output, "A", "Renamed"));
        assert_eq!(names(&app), ["A"]);
        assert!(app.state.presets[0].modified, "the edit keeps its mark");
        assert_eq!(gains(&app), edited);

        // Straight through `rename_preset` too, which the command line reaches after its check.
        app.rename_preset("Renamed");
        assert_eq!(names(&app), ["A"]);
        assert!(app.state.presets[0].modified);
        assert!(!dir.path().join("user/Renamed.fac").exists());
    }

    #[test]
    fn picking_the_selected_preset_again_keeps_its_unsaved_edits_and_its_mark() {
        // FA: the combo, the tray, `--preset` and D-Bus all pick the ticked row again; that
        // reloaded it from its file, and with no autosave yet the edits and the `*` were gone.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mine");
        let mine = at(&app, "Mine");
        app.handle(&[UiAction::SelectPreset(mine)]);
        app.handle(&[
            UiAction::SetBandGain(1, 4.0),
            UiAction::SetBandGain(3, -5.0),
            UiAction::SetBandGain(6, 7.0),
        ]);
        assert!(app.state.presets[mine].modified);
        assert!(
            music_autosaves(&dir).is_empty(),
            "the scenario: no stash yet"
        );
        let edited = gains(&app);

        app.handle(&[UiAction::SelectPreset(mine)]);
        assert_eq!(gains(&app), edited, "the window's pick");
        assert!(app.state.presets[mine].modified, "still marked");

        app.handle_tray(crate::tray::TrayCommand::SelectPreset {
            direction: DeviceDirection::Output,
            name: "Mine".to_owned(),
        });
        app.cycle_preset(true);
        let outcome = crate::commands::run(
            &mut app,
            &[crate::cli::Command::Preset(PresetCommand::Select(
                "Mine".to_owned(),
            ))],
        );
        assert!(!outcome.failed, "{outcome:?}");
        assert_eq!(
            gains(&app),
            edited,
            "the tray, a lone --next-preset and --preset"
        );
        assert!(app.state.presets[mine].modified);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Mine"));
    }

    #[test]
    fn picking_another_preset_after_editing_one_still_stashes_the_edits() {
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mine");
        add_user_preset(&mut app, "Other");
        app.handle(&[UiAction::SelectPreset(at(&app, "Mine"))]);
        app.handle(&[UiAction::SetBandGain(2, 6.0)]);
        let edited = gains(&app);

        app.handle(&[UiAction::SelectPreset(at(&app, "Other"))]);
        assert_eq!(music_autosaves(&dir), ["Mine.fac"]);
        app.handle(&[UiAction::SelectPreset(at(&app, "Mine"))]);
        assert_eq!(gains(&app), edited);
        assert!(app.state.presets[at(&app, "Mine")].modified);
    }

    #[test]
    fn importing_a_folder_copies_new_presets_and_skips_taken_names() {
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mine");
        app.select_preset(0);

        let incoming = dir.path().join("incoming");
        std::fs::create_dir_all(&incoming).unwrap();
        for name in ["mine", "Fresh"] {
            let preset = Preset {
                name: name.to_owned(),
                ..Preset::default()
            };
            crossfx_preset::save(&preset, &incoming.join(format!("{name}.fac"))).unwrap();
        }
        std::fs::write(incoming.join("notes.txt"), "not a preset").unwrap();

        let mut state = ImportState {
            folder: Some(incoming),
            ..ImportState::default()
        };
        assert!(!app.handle_import(&PresetsAction::Import, &mut state));

        let summary = state.summary.clone().expect("import ran");
        assert_eq!(summary.imported, ["Fresh"]);
        assert_eq!(summary.skipped, ["mine"]);
        assert_eq!(names(&app), ["Fresh", "Mine"]);
        // The selection followed the preset, not the index.
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Mine"));
        assert!(dir.path().join("user/Fresh.fac").is_file());
        assert!(app.handle_import(&PresetsAction::CloseImport, &mut state));
    }

    #[test]
    fn two_files_in_one_import_that_come_out_as_one_name_import_the_first_and_skip_the_second() {
        // FA: the names were checked against the list the picker showed before the import, so
        // the second file passed and was saved over the first.
        let (mut app, dir) = with_store();
        let incoming = dir.path().join("incoming");
        std::fs::create_dir_all(&incoming).unwrap();
        let long = "Rock Ballad Extended Night Mix For The Living Room Speakers 2026";
        let mut stems = vec![
            format!("{long} v1"),
            format!("{long} v2"),
            "Rock".to_owned(),
        ];
        // Two files whose names differ in case alone are one file where file names do not see
        // case, as on Windows: there the long names are the pair.
        let case_pair = cfg!(not(windows));
        if case_pair {
            stems.push("rock".to_owned());
        }
        for (gain, stem) in stems.iter().enumerate() {
            let preset = Preset {
                name: stem.clone(),
                main_midi: [u8::try_from(gain + 1).unwrap(), 0, 0, 0, 0, 0],
                ..Preset::default()
            };
            crossfx_preset::save(&preset, &incoming.join(format!("{stem}.fac"))).unwrap();
        }
        let cut = crossfx_preset::new_preset_name(&stems[0]);
        assert_eq!(cut, crossfx_preset::new_preset_name(&stems[1]), "one name");

        let mut summary = app.import_presets(&incoming).expect("import ran");
        summary.imported.sort();
        summary.skipped.sort();

        assert_eq!(summary.imported, ["Rock", cut.as_str()]);
        if case_pair {
            assert_eq!(summary.skipped, [stems[1].as_str(), "rock"]);
        } else {
            assert_eq!(summary.skipped, [stems[1].as_str()]);
        }
        assert_eq!(names(&app), ["Rock", cut.as_str()]);
        let (kept, _) = app.presets.load(&cut).expect("load");
        assert_eq!(
            kept.main_midi[0], 1,
            "the first file's preset, not the second's"
        );
        let backups = std::fs::read_dir(dir.path().join("user"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.path().to_string_lossy().ends_with(".bak"))
            .count();
        assert_eq!(backups, 0, "nothing was overwritten");
    }

    #[test]
    fn importing_a_folder_without_presets_leaves_a_notice_and_the_window_open() {
        let (mut app, dir) = with_store();
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();

        let mut state = ImportState {
            folder: Some(empty),
            ..ImportState::default()
        };
        assert!(!app.handle_import(&PresetsAction::Import, &mut state));
        assert!(state.summary.is_none());
        assert_eq!(
            state.notice.as_deref(),
            Some(crossfx_ui::dialogs::presets::NO_PRESETS_FOUND)
        );
        assert!(!app.handle_import(&PresetsAction::DismissNotice, &mut state));
        assert!(state.notice.is_none());
    }

    #[test]
    fn exporting_writes_files_then_asks_once_about_collisions() {
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mine");
        add_user_preset(&mut app, "Other");

        let mut state = ExportState {
            presets: vec!["Mine".into(), "Other".into()],
            ..ExportState::default()
        };
        app.handle_export(&PresetsAction::ToggleExport(0), &mut state);
        app.handle_export(&PresetsAction::ToggleExport(1), &mut state);
        app.handle_export(&PresetsAction::ToggleExport(1), &mut state);
        assert_eq!(state.selected_names(), ["Mine"]);

        assert!(!app.handle_export(&PresetsAction::Export, &mut state));
        assert!(state.exporting);
        assert!(state.collisions.is_empty());
        assert_eq!(state.finished, Some(true));
        assert!(dir.path().join("export/Mine.fac").is_file());
        assert!(app.handle_export(&PresetsAction::CloseExport, &mut state));

        // Second time round the file is there, so the prompt comes up instead of a write.
        let mut state = ExportState {
            presets: vec!["Mine".into(), "Other".into()],
            selected: [0, 1].into_iter().collect(),
            ..ExportState::default()
        };
        app.handle_export(&PresetsAction::Export, &mut state);
        assert_eq!(state.collisions, ["Mine"]);
        assert_eq!(state.finished, None);

        // "No" exports only what does not collide.
        app.handle_export(
            &PresetsAction::Overwrite(OverwriteChoice::SkipAll),
            &mut state,
        );
        assert!(state.collisions.is_empty());
        assert_eq!(state.finished, Some(true));
        assert!(dir.path().join("export/Other.fac").is_file());

        // Cancel writes nothing.
        let mut state = ExportState {
            presets: vec!["Mine".into()],
            selected: [0].into_iter().collect(),
            ..ExportState::default()
        };
        app.handle_export(&PresetsAction::Export, &mut state);
        app.handle_export(
            &PresetsAction::Overwrite(OverwriteChoice::Cancel),
            &mut state,
        );
        assert_eq!(state.finished, Some(false));
    }

    #[test]
    fn the_user_preset_cap_is_clamped_to_ten_and_a_thousand_rather_than_reset_to_120() {
        // 0.4.0 audit #20: the original reads anything outside 10..=120 as 120.
        let mut app = headless();
        assert_eq!(app.max_user_presets(), 120);
        app.settings.max_user_presets = 50;
        assert_eq!(app.max_user_presets(), 50);
        app.settings.max_user_presets = 3;
        assert_eq!(app.max_user_presets(), 10);
        app.settings.max_user_presets = 500;
        assert_eq!(app.max_user_presets(), 500);
        app.settings.max_user_presets = 50_000;
        assert_eq!(app.max_user_presets(), 1000);
    }

    #[test]
    fn the_export_asks_about_exactly_the_file_the_store_writes() {
        // The collision check used to keep its own copy of the naming rule, which the store had
        // since replaced: `a/b` was looked for as `a_b.fac` while `ab.fac` was the file written,
        // so an export replaced it without asking. It now asks the store.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mu:sic?");
        std::fs::create_dir_all(dir.path().join("export")).unwrap();
        std::fs::write(dir.path().join("export/Music.fac"), "an earlier export").unwrap();

        let mut state = ExportState {
            presets: vec!["Mu:sic?".into()],
            selected: [0].into_iter().collect(),
            ..ExportState::default()
        };
        app.handle_export(&PresetsAction::Export, &mut state);
        assert_eq!(state.collisions, ["Mu:sic?"], "asked before replacing it");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("export/Music.fac")).unwrap(),
            "an earlier export"
        );
    }

    // ---- the Settings pane's microphone settings (0.4.0 design §1.4, §2 & 3, §7) -------------

    use crossfx_core::{
        DeEsserMode, DenoiseChannelMode, DenoiseChannelsOverride, DenoiseLevel, DereverbLevel,
        NoiseSuppressionOverride,
    };
    use crossfx_ui::dialogs::settings::SettingsAction;

    /// A preset's voicing: a Linked, Light denoiser with a tuned row, the adaptive de-esser and a
    /// Light de-reverb.
    fn tuned_voicing() -> PresetVoicing {
        PresetVoicing {
            rnnoise: true,
            denoise_level: DenoiseLevel::Light,
            denoise_channels: DenoiseChannelMode::Linked,
            denoise_control: crossfx_core::DenoiseControl {
                max_suppression_db: 9.0,
                ..DenoiseLevel::Light.control()
            },
            deesser_mode: DeEsserMode::Adaptive,
            dereverb: DereverbLevel::Light,
        }
    }

    /// Default settings with one change; `Settings` has a private field, so no struct update.
    fn settings_with(change: impl FnOnce(&mut Settings)) -> Settings {
        let mut settings = Settings::default();
        change(&mut settings);
        settings
    }

    fn applied(voicing: &PresetVoicing, settings: &Settings) -> InputDspParams {
        let mut params = unvoiced_input_params();
        apply_microphone_settings(&mut params, voicing, settings);
        params
    }

    #[test]
    fn with_every_setting_at_its_default_the_voice_chain_runs_what_the_preset_says() {
        let voicing = tuned_voicing();
        let params = applied(&voicing, &Settings::default());
        assert_eq!(PresetVoicing::of(&params), voicing);
        // And an unvoiced chain stays unvoiced: the defaults switch nothing on.
        let unvoiced = PresetVoicing::of(&unvoiced_input_params());
        let params = applied(&unvoiced, &Settings::default());
        assert!(!params.rnnoise);
        assert_eq!(params.dereverb, DereverbLevel::Off);
        assert_eq!(params.deesser_mode, DeEsserMode::Classic);
    }

    #[test]
    fn a_pinned_noise_suppression_level_wins_and_brings_its_own_row() {
        let voicing = tuned_voicing();
        let settings = settings_with(|s| s.noise_suppression = NoiseSuppressionOverride::Strong);
        let params = applied(&voicing, &settings);
        assert_eq!(params.denoise_level, DenoiseLevel::Strong);
        assert_eq!(params.denoise_control, DenoiseLevel::Strong.control());
        assert!(params.rnnoise);
        // The channel mode is a separate override and still follows the preset.
        assert_eq!(params.denoise_channels, DenoiseChannelMode::Linked);
    }

    #[test]
    fn pinning_the_level_the_preset_already_names_keeps_the_presets_tuned_row() {
        let voicing = tuned_voicing();
        let settings = settings_with(|s| s.noise_suppression = NoiseSuppressionOverride::Light);
        let params = applied(&voicing, &settings);
        assert_eq!(params.denoise_level, DenoiseLevel::Light);
        assert_eq!(params.denoise_control.max_suppression_db, 9.0);
    }

    #[test]
    fn a_pinned_level_runs_the_denoiser_on_a_preset_without_one_and_off_stops_it_on_one_with() {
        let bare = PresetVoicing {
            rnnoise: false,
            denoise_level: DenoiseLevel::Off,
            ..tuned_voicing()
        };
        let medium = settings_with(|s| s.noise_suppression = NoiseSuppressionOverride::Medium);
        let params = applied(&bare, &medium);
        assert!(params.rnnoise, "the override switched the stage on");
        assert_eq!(params.denoise_level, DenoiseLevel::Medium);
        assert_eq!(params.denoise_control, DenoiseLevel::Medium.control());

        let off = settings_with(|s| s.noise_suppression = NoiseSuppressionOverride::Off);
        let params = applied(&tuned_voicing(), &off);
        assert!(!params.rnnoise, "Off is off, whatever the preset says");
        assert_eq!(params.denoise_level, DenoiseLevel::Off);
        assert!(!params.denoise_control.is_active());
    }

    #[test]
    fn the_channel_override_wins_over_the_presets_mode() {
        for (choice, mode) in [
            (DenoiseChannelsOverride::Mono, DenoiseChannelMode::Mono),
            (DenoiseChannelsOverride::Linked, DenoiseChannelMode::Linked),
            (
                DenoiseChannelsOverride::Independent,
                DenoiseChannelMode::Independent,
            ),
            (DenoiseChannelsOverride::Preset, DenoiseChannelMode::Linked),
        ] {
            let settings = settings_with(|s| s.denoise_channels = choice);
            assert_eq!(
                applied(&tuned_voicing(), &settings).denoise_channels,
                mode,
                "{choice:?}"
            );
        }
    }

    #[test]
    fn the_adaptive_de_esser_is_asked_for_by_either_the_setting_or_the_preset() {
        let classic_preset = PresetVoicing {
            deesser_mode: DeEsserMode::Classic,
            ..tuned_voicing()
        };
        let adaptive_setting = settings_with(|s| s.deesser_mode = DeEsserMode::Adaptive);
        assert_eq!(
            applied(&classic_preset, &adaptive_setting).deesser_mode,
            DeEsserMode::Adaptive
        );
        assert_eq!(
            applied(&classic_preset, &Settings::default()).deesser_mode,
            DeEsserMode::Classic
        );
        // A preset that asks for it (Gaming Headset does) keeps it under the default setting.
        assert_eq!(
            applied(&tuned_voicing(), &Settings::default()).deesser_mode,
            DeEsserMode::Adaptive
        );
    }

    #[test]
    fn the_de_reverb_runs_at_the_stronger_of_the_setting_and_the_preset() {
        let light_preset = tuned_voicing();
        for (setting, expected) in [
            (DereverbLevel::Off, DereverbLevel::Light),
            (DereverbLevel::Light, DereverbLevel::Light),
            (DereverbLevel::Medium, DereverbLevel::Medium),
            (DereverbLevel::Strong, DereverbLevel::Strong),
        ] {
            let settings = settings_with(|s| s.dereverb = setting);
            assert_eq!(
                applied(&light_preset, &settings).dereverb,
                expected,
                "{setting:?}"
            );
        }
    }

    #[test]
    fn a_microphone_setting_reaches_the_voice_chain_while_the_speakers_are_being_edited() {
        let mut app = headless();
        assert_eq!(app.state.direction, DeviceDirection::Output);
        let mut pane = app.settings_state();
        for action in [
            SettingsAction::SetNoiseSuppression(NoiseSuppressionOverride::Strong),
            SettingsAction::SetDenoiseChannels(DenoiseChannelsOverride::Mono),
            SettingsAction::SetDeEsserMode(DeEsserMode::Adaptive),
            SettingsAction::SetDereverb(DereverbLevel::Medium),
        ] {
            app.handle_settings(&action, &mut pane);
        }

        // Written to the settings, to the pane's working copy, and published.
        assert_eq!(
            app.settings().noise_suppression,
            NoiseSuppressionOverride::Strong
        );
        assert_eq!(
            app.settings().denoise_channels,
            DenoiseChannelsOverride::Mono
        );
        assert_eq!(app.settings().deesser_mode, DeEsserMode::Adaptive);
        assert_eq!(app.settings().dereverb, DereverbLevel::Medium);
        assert_eq!(
            pane.settings.noise_suppression,
            NoiseSuppressionOverride::Strong
        );
        assert_eq!(
            pane.settings.denoise_channels,
            DenoiseChannelsOverride::Mono
        );
        assert_eq!(pane.settings.deesser_mode, DeEsserMode::Adaptive);
        assert_eq!(pane.settings.dereverb, DereverbLevel::Medium);

        let input = app.input_params();
        assert!(input.rnnoise);
        assert_eq!(input.denoise_level, DenoiseLevel::Strong);
        assert_eq!(input.denoise_channels, DenoiseChannelMode::Mono);
        assert_eq!(input.deesser_mode, DeEsserMode::Adaptive);
        assert_eq!(input.dereverb, DereverbLevel::Medium);
        // The readout strip hears about it too.
        assert!(app.state.denoise_on);
        assert_eq!(app.state.denoise_level, DenoiseLevel::Strong);
        assert!(app.state.dereverb_on);
    }

    #[test]
    fn setting_an_override_back_to_preset_restores_what_the_preset_said() {
        use crossfx_preset::input::{Denoise, InputPreset};
        let mut app = headless();
        app.state.direction = DeviceDirection::Input;
        let _voices = use_voices(
            &mut app,
            &[InputPreset {
                name: "Tuned".to_owned(),
                rnnoise: true,
                denoise: Some(Denoise {
                    level: DenoiseLevel::Light,
                    channels: DenoiseChannelMode::Linked,
                    max_suppression_db: Some(9.0),
                    ..Denoise::default()
                }),
                ..InputPreset::default()
            }],
        );
        app.refresh_preset_list();
        app.handle(&[UiAction::SelectPreset(0)]);
        let voiced = *app.input_params();
        assert_eq!(voiced.denoise_control.max_suppression_db, 9.0);

        let mut pane = app.settings_state();
        app.handle_settings(
            &SettingsAction::SetNoiseSuppression(NoiseSuppressionOverride::Off),
            &mut pane,
        );
        app.handle_settings(
            &SettingsAction::SetDenoiseChannels(DenoiseChannelsOverride::Independent),
            &mut pane,
        );
        assert!(!app.input_params().rnnoise);
        assert!(!app.state.denoise_on, "the strip says the denoiser is off");
        assert_eq!(
            app.input_params().denoise_channels,
            DenoiseChannelMode::Independent
        );

        app.handle_settings(
            &SettingsAction::SetNoiseSuppression(NoiseSuppressionOverride::Preset),
            &mut pane,
        );
        app.handle_settings(
            &SettingsAction::SetDenoiseChannels(DenoiseChannelsOverride::Preset),
            &mut pane,
        );
        assert_eq!(
            *app.input_params(),
            voiced,
            "the preset's own voicing is back"
        );
        assert!(app.state.denoise_on);
    }

    #[test]
    fn an_override_survives_picking_another_voice_preset() {
        let mut app = headless();
        let _voices = with_voice_presets(&mut app);
        app.state.direction = DeviceDirection::Input;
        app.refresh_preset_list();
        app.settings.noise_suppression = NoiseSuppressionOverride::Medium;
        for index in [0, 1, 0] {
            app.handle(&[UiAction::SelectPreset(index)]);
            // Neither test preset has a denoiser of its own.
            assert!(app.input_params().rnnoise, "preset {index}");
            assert_eq!(app.input_params().denoise_level, DenoiseLevel::Medium);
        }
    }

    #[test]
    fn echo_cancellation_is_saved_shown_and_left_to_the_audio_thread_to_confirm() {
        let mut app = headless();
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::SetEchoCancel(true), &mut pane);
        assert!(app.settings().echo_cancel);
        assert!(pane.settings.echo_cancel);
        assert!(app.state.echo_cancel_on, "the strip knows it was asked for");
        // Nothing has confirmed it: with no audio thread there is nobody to load the module. With
        // no microphone delivering, the canceller is not needed yet, and that is no fault.
        assert!(!app.state.echo_cancel_running);
        assert_eq!(pane.echo_cancel_status(), None);
        app.state.input_active = true;
        app.refresh_settings_state(&mut pane);
        assert_eq!(
            pane.echo_cancel_status().as_deref(),
            Some("unavailable"),
            "a microphone delivers and the canceller is not there"
        );
        app.state.input_active = false;

        app.handle_settings(&SettingsAction::SetEchoCancel(false), &mut pane);
        assert!(!app.settings().echo_cancel);
        assert!(!app.state.echo_cancel_on);
        assert_eq!(pane.echo_cancel_status(), None);
    }

    #[test]
    fn a_saved_echo_cancellation_is_asked_of_the_engine_as_soon_as_it_exists() {
        // The restart the verifier described: `echo_cancel = true` in settings.toml, and an engine
        // that starts knowing nothing of it.
        let dir = ScratchDir::new("startup-echo");
        let path = dir.join("settings.toml");
        let saved = Settings {
            echo_cancel: true,
            ..Settings::default()
        };
        saved.save_to(&path).expect("save");
        let loaded = Settings::load_from(&path);

        let messages = startup_messages(&loaded);
        let asked = messages
            .iter()
            .filter(|m| **m == UiToAudio::SetEchoCancel(true))
            .count();
        assert_eq!(
            asked, 1,
            "sent once, not zero times and not twice: {messages:?}"
        );
    }

    #[test]
    fn echo_cancellation_left_off_is_not_mentioned_to_a_new_engine() {
        let messages = startup_messages(&Settings::default());
        assert!(
            !messages
                .iter()
                .any(|m| matches!(m, UiToAudio::SetEchoCancel(_))),
            "off is where the engine starts: {messages:?}"
        );
    }

    #[test]
    fn the_remembered_defaults_are_still_the_first_thing_a_new_engine_hears() {
        let settings = Settings {
            echo_cancel: true,
            remembered_default_output: "alsa_output.speakers".to_owned(),
            remembered_default_input: "alsa_input.headset".to_owned(),
            ..Settings::default()
        };
        assert_eq!(
            startup_messages(&settings),
            [
                UiToAudio::SeedRememberedDefaults {
                    output: "alsa_output.speakers".to_owned(),
                    input: "alsa_input.headset".to_owned(),
                },
                UiToAudio::SeedTargetVolumes(Vec::new()),
                UiToAudio::SetDevicePriority {
                    direction: DeviceDirection::Output,
                    names: Vec::new(),
                    new_devices_first: false,
                },
                UiToAudio::SetDevicePriority {
                    direction: DeviceDirection::Input,
                    names: Vec::new(),
                    new_devices_first: false,
                },
                UiToAudio::SetEchoCancel(true),
            ]
            .into_iter()
            .chain(
                (crossfx_core::PLATFORM == crossfx_core::Platform::WINDOWS)
                    .then(|| UiToAudio::SetCableNames(settings.cable_names_wish())),
            )
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn echo_cancellation_ticked_in_the_pane_is_asked_for_again_by_the_next_run() {
        let mut app = headless();
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::SetEchoCancel(true), &mut pane);
        assert!(startup_messages(app.settings()).contains(&UiToAudio::SetEchoCancel(true)));

        app.handle_settings(&SettingsAction::SetEchoCancel(false), &mut pane);
        assert!(!startup_messages(app.settings()).contains(&UiToAudio::SetEchoCancel(true)));
    }

    #[test]
    fn the_pane_is_refreshed_with_what_the_audio_thread_said_about_echo_cancellation() {
        let mut app = headless();
        let mut pane = app.settings_state();
        pane.settings.echo_cancel = true;
        app.state.echo_cancel_running = false;
        app.state.echo_cancel_trouble = echo_cancel_trouble(
            "could not load libpipewire-module-echo-cancel with aec/libspa-aec-webrtc: \
             No such file or directory",
        );
        app.refresh_settings_state(&mut pane);
        assert_eq!(
            pane.echo_cancel_status().as_deref(),
            Some("unavailable · the echo canceller could not be loaded"),
            "a short reason, never the module path or the OS error"
        );
        app.state.echo_cancel_running = true;
        app.refresh_settings_state(&mut pane);
        assert_eq!(pane.echo_cancel_status(), None);
    }

    #[test]
    fn pc_sound_in_the_microphone_is_saved_asked_for_at_start_and_shown_in_the_pane() {
        let mut app = headless();
        let mut pane = app.settings_state();
        assert!(!app.settings().pc_sound_in_mic);
        assert!(!startup_messages(app.settings()).contains(&UiToAudio::SetPcSoundInMic(true)));
        app.handle_settings(&SettingsAction::SetPcSoundInMic(true), &mut pane);
        assert!(app.settings().pc_sound_in_mic);
        assert!(pane.settings.pc_sound_in_mic);
        assert!(app.state.pc_sound_on);
        assert!(startup_messages(app.settings()).contains(&UiToAudio::SetPcSoundInMic(true)));
        assert!(engine_start_options(app.settings(), "en").pc_sound_in_mic);
        // Nothing confirmed it yet: the pane says nothing (microphone off/starting).
        assert_eq!(pane.pc_sound_status(), None);
        app.receive(AudioToUi::PcSoundInMic {
            running: false,
            detail: "old_windows".into(),
        });
        assert_eq!(app.pc_sound_detail(), "old_windows");
        assert_eq!(
            app.state.pc_sound_trouble,
            Some(crossfx_ui::state::PcSoundTrouble::OldWindows)
        );
        app.refresh_settings_state(&mut pane);
        assert_eq!(
            pane.pc_sound_status().as_deref(),
            Some("Not added: this Windows cannot exclude recording programs")
        );
        app.receive(AudioToUi::PcSoundInMic {
            running: true,
            detail: String::new(),
        });
        app.refresh_settings_state(&mut pane);
        assert_eq!(pane.pc_sound_status(), None);
        // Turning it off clears the state and is saved.
        app.handle_settings(&SettingsAction::SetPcSoundInMic(false), &mut pane);
        assert!(!app.settings().pc_sound_in_mic);
        assert!(!app.state.pc_sound_on);
        assert!(!app.state.pc_sound_running);
        assert_eq!(app.state.pc_sound_trouble, None);
        assert!(!startup_messages(app.settings()).contains(&UiToAudio::SetPcSoundInMic(true)));
    }

    #[test]
    fn a_saved_pc_sound_setting_is_asked_of_the_engine_and_shown_at_start() {
        // The restart: `pc_sound_in_mic = true` saved, engine fresh.
        let saved = Settings {
            pc_sound_in_mic: true,
            ..Settings::default()
        };
        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let app = App::start_for_tests(saved, store, voices(&dir), &engine);
        assert!(app.settings().pc_sound_in_mic);
        assert!(app.state.pc_sound_on, "the status reads it from the start");
        assert!(
            engine
                .take_sent()
                .contains(&UiToAudio::SetPcSoundInMic(true)),
            "the engine was told at start-up"
        );
        let doc = crate::commands::status_document(&app);
        assert!(doc.pc_sound_in_mic.on);
        assert!(!doc.pc_sound_in_mic.running);
        assert_eq!(doc.pc_sound_in_mic.detail, "");
        let report = crate::commands::status_report(&app);
        assert!(
            report
                .lines()
                .any(|line| line == "pc_sound_in_mic: on, stopped"),
            "{report}"
        );
    }

    #[test]
    fn pc_sound_trouble_keys_map_to_short_reasons() {
        use crossfx_ui::state::PcSoundTrouble as T;
        assert_eq!(pc_sound_trouble(""), None);
        assert_eq!(pc_sound_trouble("microphone_off"), None);
        assert_eq!(pc_sound_trouble("starting"), None);
        assert_eq!(pc_sound_trouble("idle"), None);
        assert_eq!(pc_sound_trouble("old_windows"), Some(T::OldWindows));
        assert_eq!(pc_sound_trouble("capture_unknown"), Some(T::Unknown));
        assert_eq!(pc_sound_trouble("process_unknown"), Some(T::Unknown));
        assert_eq!(pc_sound_trouble("render_unknown"), Some(T::Unknown));
        assert_eq!(pc_sound_trouble("no_output"), Some(T::NoOutput));
        assert_eq!(pc_sound_trouble("unavailable"), Some(T::Unavailable));
        assert_eq!(pc_sound_trouble("something new"), Some(T::Other));
    }

    #[test]
    fn calibration_is_offered_only_with_a_microphone_attached() {
        let mut app = headless();
        app.state.devices = vec![
            device("alsa_output.speakers", DeviceDirection::Output, true),
            device("alsa_input.mic", DeviceDirection::Input, false),
        ];
        app.state.selected_output = Some(0);
        assert!(!app.settings_state().has_microphone);
        assert_eq!(app.microphone_description(), None);

        // Picked is not attached: the wizard measures the lane's meters, and there are none yet.
        app.handle(&[UiAction::SelectInput(1)]);
        assert!(!app.settings_state().has_microphone);

        app.receive(AudioToUi::Attached {
            direction: DeviceDirection::Input,
            node_name: Some("alsa_input.mic".to_owned()),
        });
        assert!(app.settings_state().has_microphone);
        assert_eq!(app.microphone_description(), Some("alsa_input.mic"));

        // A name that the list carries only as a speaker is not a microphone.
        app.receive(AudioToUi::Attached {
            direction: DeviceDirection::Input,
            node_name: Some("alsa_output.speakers".to_owned()),
        });
        assert!(!app.settings_state().has_microphone);

        app.receive(AudioToUi::Attached {
            direction: DeviceDirection::Input,
            node_name: None,
        });
        assert!(!app.settings_state().has_microphone);
    }

    #[test]
    fn opening_the_wizard_changes_no_setting() {
        let mut app = headless();
        let mut pane = app.settings_state();
        let before = (app.settings().clone(), pane.clone());
        app.handle_settings(&SettingsAction::OpenCalibration, &mut pane);
        assert_eq!((app.settings().clone(), pane), before);
    }

    // ---- the controller on the two-lane engine (0.4.0 design §1.4), through a fake feed --------

    use crate::audio_link::FakeEngine;
    use crossfx_core::messages::TargetVolume;

    const SPEAKERS: &str = "alsa_output.speakers";
    const HEADPHONES: &str = "alsa_output.headphones";
    const MIC: &str = "alsa_input.mic";

    /// Speakers, headphones and a microphone, as the engine lists them.
    fn two_lane_devices() -> Vec<AudioDevice> {
        vec![
            device(SPEAKERS, OUT, true),
            device(HEADPHONES, OUT, false),
            device(MIC, IN, true),
        ]
    }

    /// A music store on disk holding a flat `Alpha` and a bass-heavy `Beta`, kept alive by the
    /// returned directory.
    fn music_store() -> (PresetStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("scratch directory");
        let factory = dir.path().join("factory");
        std::fs::create_dir_all(&factory).expect("factory directory");
        for (name, bass) in [("Alpha", 0.0), ("Beta", 0.6)] {
            let mut preset = Preset {
                name: name.to_owned(),
                ..Preset::default()
            };
            preset.set_effect(Effect::Bass, bass);
            crossfx_preset::save(&preset, &factory.join(format!("{name}.fac"))).expect("write");
        }
        let mut store = PresetStore::with_dirs(vec![factory], dir.path().join("user"));
        store.rescan();
        (store, dir)
    }

    /// A voice store in `dir` holding [`voice_list`] as its factory set, with the user's voice
    /// presets in `user/Input`, the layout the real stores use beside [`music_store`]'s.
    fn voices(dir: &tempfile::TempDir) -> InputPresetStore {
        voice_store_for_tests(
            &voice_list(),
            &dir.path().join("voice-factory"),
            dir.path().join("user").join("Input"),
        )
    }

    /// Two voice presets: `Loud`, with 9 dB of makeup and the podcast chain, and `Quiet`, with
    /// none and a 75 Hz high-pass.
    fn voice_list() -> Vec<crossfx_preset::input::InputPreset> {
        use crossfx_preset::input::InputPreset;
        vec![
            InputPreset {
                name: "Loud".to_owned(),
                makeup_db: 9.0,
                chain: "podcast".to_owned(),
                ..InputPreset::default()
            },
            InputPreset {
                name: "Quiet".to_owned(),
                makeup_db: 0.0,
                highpass_hz: 75.0,
                gate: None,
                compressor: None,
                deesser: None,
                ..InputPreset::default()
            },
        ]
    }

    /// A settings file from a run that used the headphones with `Beta` at a 4 dB master gain, and
    /// the microphone — switched on — with `Loud`, last editing `edit`.
    fn saved_settings(edit: DeviceDirection) -> Settings {
        let mut settings = Settings {
            output_preset: "Beta".to_owned(),
            input_preset: "Loud".to_owned(),
            master_gain: 4.0,
            ..Settings::default()
        };
        settings.set_device_name(OUT, HEADPHONES);
        settings.set_device_name(IN, MIC);
        settings.set_lane_enabled(IN, true);
        settings.set_edit_direction(edit);
        settings
    }

    /// A start from `settings` against a fake engine, what the start-up said to it already taken.
    fn started_with(settings: Settings) -> (App, FakeEngine, tempfile::TempDir) {
        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let app = App::start_for_tests(settings, store, voices(&dir), &engine);
        let _ = engine.take_sent();
        let _ = engine.take_events();
        (app, engine, dir)
    }

    /// Whether `sent` asks the engine to bring the microphone's lane up on a device.
    fn asks_for_the_microphone(sent: &[UiToAudio]) -> bool {
        sent.iter()
            .any(|message| matches!(message, UiToAudio::SelectDevice { direction: IN, .. }))
    }

    #[test]
    fn a_release_candidate_file_on_the_microphone_brings_its_lane_up_on_both() {
        // A tester's 1.0.0-rc.1 file: the window last on the microphone, its lane on, and no
        // word of microphone processing, which that version did not have. Since 1.1.0 the
        // microphone is shown on both platforms, and on Windows as on Linux `input_enabled` alone
        // brings its lane up, at the first start, without a new yes (the owner's answer of
        // 2026-11-23, «Включать сразу»).
        let mut settings = saved_settings(IN);
        settings.windows_microphone = false;
        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let mut app = App::start_as_given_for_tests(settings.clone(), store, voices(&dir), &engine);
        assert!(!app.microphone_hidden());
        assert!(!app.state.microphone_hidden);
        assert!(!app.tray_state().microphone_hidden);
        assert_eq!(app.settings().device_direction, IN);
        app.receive(AudioToUi::Devices(vec![
            device(HEADPHONES, OUT, true),
            device(MIC, IN, true),
        ]));
        let sent = engine.take_sent();
        assert!(asks_for_the_microphone(&sent), "{sent:?}");
        assert!(
            sent.iter()
                .any(|message| matches!(message, UiToAudio::SelectDevice { direction: OUT, .. }))
        );
        // The window is where the file left it, on the microphone, its lane on.
        assert_eq!(app.state.direction, IN);
        let status = crate::commands::status_document(&app);
        assert!(!status.input.hidden);
        assert!(status.input.lane.enabled);
        // The tray offers the microphone on both.
        let tray = app.tray_state();
        assert!(tray.devices.iter().any(|device| device.direction == IN));

        // 1.0's switch, which nothing draws any more, changes no lane either way: it is stored
        // for a downgrade only.
        app.set_windows_microphone(true);
        app.set_windows_microphone(false);
        let sent = engine.take_sent();
        assert!(!sent.contains(&UiToAudio::DetachLane(IN)), "{sent:?}");
        assert!(!asks_for_the_microphone(&sent), "{sent:?}");
        assert!(app.settings().lane_enabled(IN));
        // What the file says and the next start reads back: the lane on, as written (review b5's
        // write-back of `false` is gone).
        let mut saved = app.settings().clone();
        saved.sanitise();
        assert!(saved.input_enabled, "what the file says");
        let mut loaded = settings;
        loaded.sanitise();
        assert!(loaded.input_enabled);
        assert!(loaded.lane_enabled(IN));
        assert_eq!(
            loaded.device_name(IN),
            MIC,
            "the microphone stays remembered"
        );
    }

    #[test]
    fn a_fresh_install_captures_nothing_until_a_microphone_is_picked_and_the_pick_is_kept() {
        // A fresh install: the microphone is shown, its lane Off, and nothing captured; a pick
        // brings the lane up and is kept for the next start. On Windows it also records 1.0's
        // switch, so a downgrade shows the microphone (`Platform::microphone_switch_in_1_0`);
        // started exactly as given, so that the test fails if the pick stops recording it.
        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let mut app = App::start_as_given_for_tests(
            Settings {
                windows_microphone: false,
                ..Settings::default()
            },
            store,
            voices(&dir),
            &engine,
        );
        assert!(!app.settings().windows_microphone);
        app.receive(AudioToUi::Devices(vec![
            device(HEADPHONES, OUT, true),
            device(MIC, IN, true),
        ]));
        assert!(!asks_for_the_microphone(&engine.take_sent()));
        assert!(!app.settings().lane_enabled(IN));
        assert!(!app.microphone_hidden());
        app.handle(&[UiAction::SelectInput(1)]);
        assert!(asks_for_the_microphone(&engine.take_sent()));
        assert!(app.settings().lane_enabled(IN));
        assert_eq!(
            app.settings().windows_microphone,
            crossfx_core::PLATFORM.microphone_switch_in_1_0
        );
        // Saved and read back as the next start reads it (`Settings::save_to`, `load_from`: both
        // sanitise): the lane is still on.
        let mut saved = app.settings().clone();
        saved.sanitise();
        let text = toml::to_string_pretty(&saved).expect("the settings serialise");
        let mut loaded: Settings = toml::from_str(&text).expect("and read back");
        loaded.sanitise();
        assert!(loaded.lane_enabled(IN), "{text}");
        assert_eq!(
            loaded.windows_microphone,
            crossfx_core::PLATFORM.microphone_switch_in_1_0
        );
    }

    #[test]
    fn a_saved_echo_reference_is_said_before_echo_cancellation_and_a_pick_reaches_the_engine() {
        let settings = Settings {
            echo_cancel: true,
            echo_cancel_chosen: true,
            echo_reference: Some("{0.0.0.00000000}.{headphones}".into()),
            ..Settings::default()
        };
        let sent = startup_messages(&settings);
        let reference = sent
            .iter()
            .position(|m| matches!(m, UiToAudio::SetEchoReference(Some(_))))
            .expect("the pick is said");
        let cancel = sent
            .iter()
            .position(|m| *m == UiToAudio::SetEchoCancel(true))
            .expect("echo cancellation is asked for");
        assert!(reference < cancel, "{sent:?}");
        // "Automatic" is the engine's own starting state and is not said.
        assert!(
            !startup_messages(&Settings::default())
                .iter()
                .any(|m| matches!(m, UiToAudio::SetEchoReference(_)))
        );

        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let mut app = App::start_for_tests(Settings::default(), store, voices(&dir), &engine);
        let _ = engine.take_sent();
        let mut pane = SettingsState::new(app.settings().clone());
        app.handle_settings(
            &SettingsAction::SetEchoReference(Some("{speakers}".into())),
            &mut pane,
        );
        assert_eq!(
            engine.take_sent(),
            [UiToAudio::SetEchoReference(Some("{speakers}".into()))]
        );
        assert_eq!(app.settings().echo_reference.as_deref(), Some("{speakers}"));
        // What the user listens on: the engine's own start is not said either, a choice is.
        let worn = UiToAudio::SetEchoListening(crossfx_core::EchoListening::Headphones);
        app.handle_settings(
            &SettingsAction::SetEchoListening(crossfx_core::EchoListening::Headphones),
            &mut pane,
        );
        assert_eq!(engine.take_sent(), std::slice::from_ref(&worn));
        assert!(startup_messages(app.settings()).contains(&worn));
        assert!(!startup_messages(&Settings::default()).contains(&worn));
        assert_eq!(pane.settings.echo_reference.as_deref(), Some("{speakers}"));
        app.handle_settings(&SettingsAction::SetEchoReference(None), &mut pane);
        assert_eq!(engine.take_sent(), [UiToAudio::SetEchoReference(None)]);
        assert_eq!(app.settings().echo_reference, None);
    }

    #[test]
    fn echo_cancellation_is_asked_for_at_a_fresh_windows_start_and_unticking_is_the_users_choice() {
        let mut fresh = Settings::default();
        fresh.sanitise();
        assert_eq!(
            startup_messages(&fresh).contains(&UiToAudio::SetEchoCancel(true)),
            crossfx_core::PLATFORM.echo_cancel_by_default
        );
        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let mut app = App::start_for_tests(fresh, store, voices(&dir), &engine);
        let mut pane = SettingsState::new(app.settings().clone());
        app.handle_settings(&SettingsAction::SetEchoCancel(false), &mut pane);
        assert!(!app.settings().echo_cancel);
        assert_eq!(
            app.settings().echo_cancel_chosen,
            crossfx_core::PLATFORM.echo_cancel_by_default
        );
        // The next start keeps it off.
        let mut next = app.settings().clone();
        next.sanitise();
        assert!(!next.echo_cancel);
        assert!(!startup_messages(&next).contains(&UiToAudio::SetEchoCancel(true)));
    }

    #[test]
    fn the_echo_reference_offers_the_real_playback_devices_and_a_pick_not_listed_now() {
        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let mut app = App::start_for_tests(Settings::default(), store, voices(&dir), &engine);
        let mut cable = device("{cable}", OUT, false);
        cable.is_virtual = true;
        app.receive(AudioToUi::Devices(vec![
            device(HEADPHONES, OUT, true),
            cable,
            device(MIC, IN, true),
        ]));
        let ids = |app: &App| -> Vec<String> {
            app.echo_references().into_iter().map(|c| c.id).collect()
        };
        if !crossfx_core::PLATFORM.echo_reference {
            assert!(ids(&app).is_empty());
            return;
        }
        assert_eq!(ids(&app), [HEADPHONES]);
        // A pick that is not plugged in now is still offered, so that the box can show it.
        app.settings.echo_reference = Some("{gone}".into());
        assert_eq!(ids(&app), [HEADPHONES, "{gone}"]);
        let mut pane = SettingsState::new(app.settings().clone());
        app.refresh_settings_state(&mut pane);
        assert_eq!(pane.echo_references, app.echo_references());
    }

    /// A solo of `band` with every other band at `db`, on a curve of `count` bands.
    fn solo_of(band: usize, count: usize, db: f32) -> Option<EqSolo> {
        Some(EqSolo {
            band,
            gains_db: vec![db; count],
        })
    }

    fn played_gains(params: &DspParams) -> Vec<f32> {
        params.bands().1.to_vec()
    }

    #[test]
    fn a_solo_is_played_and_never_reaches_the_curve_or_the_preset() {
        // 0.4.0 audit R10: `FxEqualizer.cpp:123-210` walks the other bands through the
        // controller, which marks the preset modified; here the walk is only played.
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        let curve = app.state.eq_bands.clone();
        let snapshot = *app.params();
        let preset = app.state.preset().cloned().expect("Beta is selected");
        assert!(!preset.modified);

        app.handle(&[UiAction::SoloBand(solo_of(3, 10, -7.0))]);
        let played = played_gains(&engine.params().expect("published"));
        for (band, &db) in played.iter().enumerate() {
            let wanted = if band == 3 { curve[3].boost_db } else { -7.0 };
            assert_eq!(db, wanted, "band {band}");
        }
        assert_eq!(app.state.eq_bands, curve, "the curve on screen");
        assert_eq!(
            *app.params(),
            snapshot,
            "the snapshot the rest of the app reads"
        );
        assert_eq!(app.state.preset(), Some(&preset), "not marked modified");
        assert!(app.autosave_due.is_none(), "nothing to stash");
        assert!(!app.settings_dirty, "nothing to save");

        // Letting go plays the curve again.
        app.handle(&[UiAction::SoloBand(None)]);
        assert_eq!(engine.params(), Some(snapshot));
        assert_eq!(app.state.preset(), Some(&preset));
    }

    #[test]
    fn moving_the_soloed_band_is_an_edit_and_is_heard_at_once() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        app.handle(&[
            UiAction::SoloBand(solo_of(2, 10, -10.0)),
            UiAction::SetBandGain(2, 6.0),
        ]);
        let played = played_gains(&engine.params().expect("published"));
        assert_eq!(played[2], 6.0);
        assert!(
            played
                .iter()
                .enumerate()
                .all(|(band, &db)| band == 2 || db == -10.0)
        );
        assert!(
            app.state.preset().expect("selected").modified,
            "a drag is an edit"
        );
        assert_eq!(app.state.eq_bands[2].boost_db, 6.0);
        assert_eq!(app.state.eq_bands[0].boost_db, 0.0, "the walk is not");

        app.handle(&[UiAction::SoloBand(None)]);
        let played = played_gains(&engine.params().expect("published"));
        assert_eq!(played[2], 6.0);
        assert_eq!(played[0], 0.0);
    }

    #[test]
    fn a_solo_ends_with_its_curve_its_lane_the_power_the_view_or_the_window() {
        /// What ends it, and how.
        type End = (&'static str, fn(&mut App));
        let ends: [End; 7] = [
            ("the edit direction", |app| {
                app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
            }),
            ("a preset", |app| {
                let at = app
                    .state
                    .presets
                    .iter()
                    .position(|p| p.name == "Alpha")
                    .expect("listed");
                app.handle(&[UiAction::SelectPreset(at)]);
            }),
            ("a band count", |app| {
                app.handle(&[UiAction::SetBandCount(15)])
            }),
            ("the power", |app| app.handle(&[UiAction::TogglePower])),
            ("the view", |app| app.handle(&[UiAction::ToggleView])),
            ("the window", App::end_solo),
            ("the window's word", |app| {
                app.handle(&[UiAction::SoloBand(None)])
            }),
        ];
        for (what, end) in ends {
            let (mut app, engine, _dir) = started_with(saved_settings(OUT));
            app.handle(&[UiAction::SoloBand(solo_of(4, 10, -10.0))]);
            let generation = app.state.eq_solo_generation;
            end(&mut app);
            // And the window hears of each but its own, so it lets go of a button still held.
            assert_eq!(
                app.state.eq_solo_generation != generation,
                what != "the window's word",
                "{what}"
            );
            // The speakers play their curve again: the snapshot's, which is the window's unless
            // the window has moved to the microphone.
            let played = played_gains(&engine.params().expect("published"));
            assert_eq!(played, played_gains(app.params()), "{what}");
            assert!(played.iter().all(|&db| db != -10.0), "{what}: {played:?}");
            assert_eq!(engine.params(), Some(app.played_params()), "{what}");
            assert!(app.solo.is_none(), "{what}");
        }
    }

    #[test]
    fn a_solo_that_does_not_fit_the_curve_is_not_played() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        let before = engine.publications();
        app.handle(&[
            UiAction::SoloBand(solo_of(3, 15, -10.0)),
            UiAction::SoloBand(solo_of(10, 10, -10.0)),
        ]);
        assert_eq!(engine.publications(), before, "nothing new to play");
        assert!(app.solo.is_none());
    }

    #[test]
    fn a_solo_on_the_microphone_is_played_on_the_microphone() {
        let (mut app, engine, _dir) = started_with(saved_settings(IN));
        let speakers = engine.params();
        let count = app.state.eq_bands.len();
        app.handle(&[UiAction::SoloBand(solo_of(0, count, -9.0))]);
        let voice = engine.input_params().expect("published");
        let (_, gains) = voice.bands();
        assert!(gains.iter().skip(1).all(|&db| db == -9.0), "{gains:?}");
        assert_eq!(engine.params(), speakers, "the speakers play their curve");
        assert!(!app.state.preset().expect("Loud").modified);
    }

    /// The Pro window `main` opens, on an application, with frames driven by hand: each frame
    /// draws the view from the application's state and hands what the user did back to it, as
    /// `Shell::ui` does.
    struct Window {
        ctx: eframe::egui::Context,
        scratch: crossfx_ui::views::ViewScratch,
    }

    impl Window {
        const CTRL_ALT: eframe::egui::Modifiers = eframe::egui::Modifiers {
            alt: true,
            ctrl: true,
            shift: false,
            mac_cmd: false,
            command: true,
        };

        fn new(app: &mut App) -> Self {
            let ctx = eframe::egui::Context::default();
            ctx.set_fonts(crossfx_ui::theme::font_definitions());
            let mut window = Self {
                ctx,
                scratch: crossfx_ui::views::ViewScratch::new(),
            };
            window.frame(app, Vec::new());
            window.frame(app, Vec::new());
            window
        }

        fn frame(&mut self, app: &mut App, events: Vec<eframe::egui::Event>) {
            use eframe::egui::{Pos2, RawInput, Rect};
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    crossfx_ui::views::window_size(app.state.view),
                )),
                events,
                ..RawInput::default()
            };
            let palette = app.palette();
            let mut actions = Vec::new();
            self.ctx
                .run_ui(input, |ui| {
                    actions = crossfx_ui::views::pro::show(
                        ui,
                        &app.state,
                        &mut self.scratch,
                        palette,
                        &mut app.assets,
                    )
                    .actions;
                })
                .drop_without_applying_deltas();
            app.handle(&actions);
        }

        /// Ctrl+Alt and the button down on `band`'s thumb, and held there from then on.
        fn solo(&mut self, app: &mut App, band: usize) {
            use crossfx_ui::widgets::equalizer::EqLayout;
            use eframe::egui::{Event, PointerButton, pos2};
            let layout = EqLayout::new(app.state.eq_bands.len());
            let at = crossfx_ui::layout::pro::equalizer().min
                + pos2(
                    layout.center_x(band),
                    layout.gain_to_y(app.state.eq_bands[band].boost_db),
                )
                .to_vec2();
            self.frame(app, vec![Event::PointerMoved(at)]);
            self.frame(
                app,
                vec![
                    Event::ModifiersChanged(Self::CTRL_ALT),
                    Event::PointerMoved(at),
                    Event::PointerButton {
                        pos: at,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Self::CTRL_ALT,
                    },
                ],
            );
        }

        /// What the window draws every band at.
        fn drawn(&self) -> Vec<f32> {
            self.scratch.eq.drawn_gains().to_vec()
        }
    }

    /// The curve on screen, band by band.
    fn curve_gains(app: &App) -> Vec<f32> {
        app.state
            .eq_bands
            .iter()
            .map(|band| band.boost_db)
            .collect()
    }

    #[test]
    fn a_preset_a_band_count_or_a_lane_from_outside_ends_a_held_solo_in_the_window_and_the_sound_alike()
     {
        // The verifier's finding on R10: with the button still down, a preset picked in the tray
        // ended the solo in the application but not in the window. Once the walk had reached the
        // floor the new curve walked to the same -10 dB everywhere, so the window sent nothing
        // new and went on drawing a solo while the speakers played the whole new curve; before
        // it had, the window carried the solo on over the new curve, onto the other lane even.
        /// What comes from outside the window, and which lane the window shows after it.
        type Outside = (&'static str, fn(&mut App), DeviceDirection);
        let outside: [Outside; 3] = [
            (
                "a preset from the tray",
                |app| {
                    let at = app
                        .state
                        .presets
                        .iter()
                        .position(|p| p.name == "Alpha")
                        .expect("listed");
                    app.handle(&[UiAction::SelectPreset(at)]);
                },
                OUT,
            ),
            (
                "a band count from the command line",
                |app| app.handle(&[UiAction::SetBandCount(15)]),
                OUT,
            ),
            (
                "the microphone from D-Bus",
                |app| app.handle(&[UiAction::SetEditDirection(IN)]),
                IN,
            ),
        ];
        // A few steps into the walk, and past the 22 a band at +12 dB takes to the floor.
        for frames in [6, 50] {
            for (what, from_outside, lane) in outside {
                let (mut app, engine, _dir) = started_with(saved_settings(OUT));
                app.handle(&[
                    UiAction::SetBandGain(0, 12.0),
                    UiAction::SetBandGain(4, 5.0),
                    UiAction::SetBandGain(7, -4.0),
                ]);
                let mut window = Window::new(&mut app);
                window.solo(&mut app, 4);
                for _ in 0..frames {
                    window.frame(&mut app, Vec::new());
                }
                assert_eq!(window.scratch.eq.soloed_band(), Some(4), "{what}");
                let played = played_gains(&engine.params().expect("published"));
                assert_eq!(window.drawn(), played, "{what}: the solo as it is heard");
                if frames == 50 {
                    assert!(
                        played
                            .iter()
                            .enumerate()
                            .all(|(band, &db)| band == 4 || db == -10.0),
                        "{what}: on the floor: {played:?}"
                    );
                }

                from_outside(&mut app);
                let loaded = curve_gains(&app);
                for _ in 0..3 {
                    window.frame(&mut app, Vec::new());
                }
                assert_eq!(
                    curve_gains(&app),
                    loaded,
                    "{what} after {frames}: holding the band still is no edit to the new curve"
                );
                assert_eq!(
                    window.scratch.eq.soloed_band(),
                    None,
                    "{what} after {frames}"
                );
                assert!(app.solo.is_none(), "{what} after {frames}");
                let played = match lane {
                    DeviceDirection::Output => played_gains(&engine.params().expect("published")),
                    DeviceDirection::Input => {
                        engine.input_params().expect("published").bands().1.to_vec()
                    }
                };
                assert_eq!(app.state.direction, lane, "{what}");
                assert_eq!(
                    window.drawn(),
                    played,
                    "{what} after {frames}: the window draws what is heard"
                );
                assert_eq!(
                    played,
                    curve_gains(&app),
                    "{what} after {frames}: the whole curve"
                );
                assert_eq!(
                    engine.params(),
                    Some(app.played_params()),
                    "{what} after {frames}"
                );
                assert_eq!(
                    played_gains(&engine.params().expect("published")),
                    played_gains(app.params()),
                    "{what} after {frames}: no solo left on the speakers"
                );
                if !what.starts_with("a band count") {
                    assert!(
                        !app.state.preset().expect("selected").modified,
                        "{what} after {frames}: nor to its preset"
                    );
                }
            }
        }
    }

    #[test]
    fn a_band_dragged_during_a_solo_edits_nothing_of_the_curve_that_came_from_outside() {
        // FA: the test above holds the pointer still. Dragged a little first — an edit, as a
        // drag during a solo is — the press went on writing the pointer's gain into the same
        // band of the preset, the ladder or the lane that came from outside meanwhile.
        use crossfx_ui::widgets::equalizer::EqLayout;
        use eframe::egui::{Event, pos2};
        type Outside = (&'static str, fn(&mut App));
        let outside: [Outside; 3] = [
            ("a preset from the tray", |app| {
                let at = app
                    .state
                    .presets
                    .iter()
                    .position(|p| p.name == "Alpha")
                    .expect("listed");
                app.handle(&[UiAction::SelectPreset(at)]);
            }),
            ("a band count from the command line", |app| {
                app.handle(&[UiAction::SetBandCount(15)]);
            }),
            ("the microphone from D-Bus", |app| {
                app.handle(&[UiAction::SetEditDirection(IN)]);
            }),
        ];
        for (what, from_outside) in outside {
            let (mut app, _engine, _dir) = started_with(saved_settings(OUT));
            app.handle(&[UiAction::SetBandGain(4, 5.0)]);
            let mut window = Window::new(&mut app);
            window.solo(&mut app, 4);
            let layout = EqLayout::new(app.state.eq_bands.len());
            let thumb = crossfx_ui::layout::pro::equalizer().min
                + pos2(layout.center_x(4), layout.gain_to_y(5.0)).to_vec2();
            let up = thumb - eframe::egui::vec2(0.0, 13.0);
            window.frame(&mut app, vec![Event::PointerMoved(up)]);
            assert_ne!(
                app.state.eq_bands[4].boost_db, 5.0,
                "{what}: the drag is an edit"
            );

            from_outside(&mut app);
            let loaded = curve_gains(&app);
            let modified = app.state.preset().is_some_and(|p| p.modified);
            window.frame(&mut app, Vec::new());
            for dy in [20.0, 40.0] {
                let moved = up - eframe::egui::vec2(0.0, dy);
                window.frame(&mut app, vec![Event::PointerMoved(moved)]);
            }
            assert_eq!(curve_gains(&app), loaded, "{what}: no band of it was set");
            assert_eq!(
                app.state.preset().is_some_and(|p| p.modified),
                modified,
                "{what}: nor was its preset marked"
            );
        }
    }

    #[test]
    fn every_preset_read_into_the_window_moves_the_curve_generation_and_an_edit_does_not() {
        // 0.4.0 left it: an undo from outside reads the preset shown again, same name, count and
        // lane, and a band dragged in the window went on over the curve read back.
        let (mut app, _engine, _dir) = started_with(saved_settings(OUT));
        app.handle(&[UiAction::SelectPreset(0)]);
        let at_start = app.state.eq_curve_generation;
        app.handle(&[UiAction::SetBandGain(3, 6.0), UiAction::SetBandGain(3, 7.0)]);
        assert_eq!(
            app.state.eq_curve_generation, at_start,
            "the window's own drag is the same curve"
        );
        assert!(app.state.preset().is_some_and(|p| p.modified));
        let name = app.state.preset().map(|p| p.name.clone());
        app.handle(&[UiAction::UndoPresetChanges]);
        assert_eq!(
            app.state.preset().map(|p| p.name.clone()),
            name,
            "the same preset"
        );
        assert_ne!(
            app.state.eq_curve_generation, at_start,
            "read again, it is a new curve"
        );
        let after_undo = app.state.eq_curve_generation;
        app.handle(&[UiAction::SelectPreset(1)]);
        assert_ne!(app.state.eq_curve_generation, after_undo, "another preset");
    }

    #[test]
    fn a_voice_preset_read_into_the_lane_off_screen_leaves_the_curve_generation_alone() {
        // A microphone that brings back its own voice preset while the music lane is on screen
        // changes nothing the window shows: a band held there goes on following the pointer.
        let (mut app, _engine, _dir) = started_with(saved_settings(OUT));
        app.settings
            .remember_device_preset(MIC, "Microphone", "Quiet", "", IN);
        let curve = app.state.eq_bands.clone();
        let at_start = app.state.eq_curve_generation;

        app.bring_back_device_preset(IN, MIC);

        assert_eq!(
            app.settings.input_preset, "Quiet",
            "the voice preset was read"
        );
        assert_eq!(
            app.state.direction, OUT,
            "the music lane is still on screen"
        );
        assert_eq!(app.state.eq_bands, curve, "with its own curve");
        assert_eq!(
            app.state.eq_curve_generation, at_start,
            "the curve on screen is the same curve"
        );
    }

    #[test]
    fn the_application_tells_the_window_each_time_it_ends_a_solo_and_only_then() {
        let (mut app, _engine, _dir) = started_with(saved_settings(OUT));
        let at_start = app.state.eq_solo_generation;
        app.handle(&[
            UiAction::SoloBand(solo_of(4, 10, -10.0)),
            UiAction::SoloBand(solo_of(4, 10, -9.0)),
            UiAction::SoloBand(None),
        ]);
        assert_eq!(
            app.state.eq_solo_generation, at_start,
            "the window's own steps and its own letting go need no telling"
        );
        app.handle(&[UiAction::SelectPreset(0), UiAction::TogglePower]);
        assert_eq!(
            app.state.eq_solo_generation, at_start,
            "nor does anything with no solo on"
        );

        app.handle(&[
            UiAction::TogglePower,
            UiAction::SoloBand(solo_of(4, 10, -10.0)),
            UiAction::SelectPreset(1),
        ]);
        assert_eq!(app.state.eq_solo_generation, at_start + 1, "a preset");
        app.handle(&[UiAction::SoloBand(solo_of(4, 15, -10.0))]);
        assert_eq!(
            app.state.eq_solo_generation,
            at_start + 2,
            "a solo the curve cannot take is refused, and the window hears so"
        );
        assert!(app.solo.is_none());
    }

    #[test]
    fn a_preset_that_cannot_be_loaded_still_ends_the_solo_in_the_sound() {
        // The pick ends the solo in the application and in the window before it reads the file;
        // when the file is gone — since the last rescan — the curve stays as it was, and so must
        // what is played: the engine held the last snapshot with the solo laid over it.
        for (lane, gone) in [(OUT, "Alpha"), (IN, "Quiet")] {
            let (mut app, engine, dir) = started_with(saved_settings(lane));
            let count = app.state.eq_bands.len();
            let curve = app.state.eq_bands.clone();
            let at_rest = *app.params();
            app.handle(&[UiAction::SoloBand(solo_of(0, count, -9.0))]);
            let soloed = match lane {
                OUT => played_gains(&engine.params().expect("published")),
                IN => engine.input_params().expect("published").bands().1.to_vec(),
            };
            assert!(soloed.iter().skip(1).all(|&db| db == -9.0), "{soloed:?}");
            let generation = app.state.eq_solo_generation;

            let file = match lane {
                OUT => dir.path().join("factory").join(format!("{gone}.fac")),
                IN => dir
                    .path()
                    .join("voice-factory")
                    .join(InputPresetStore::file_name(gone).expect("a file name")),
            };
            std::fs::remove_file(&file).expect("the preset's file is gone");
            let at = app
                .state
                .presets
                .iter()
                .position(|entry| entry.name == gone)
                .expect("still listed");
            let selected = app.state.selected_preset;
            let _ = app.drain_events();
            app.handle(&[UiAction::SelectPreset(at)]);

            assert!(app.solo.is_none(), "{lane:?}");
            assert_eq!(app.state.eq_solo_generation, generation + 1, "{lane:?}");
            assert_eq!(
                app.state.selected_preset, selected,
                "{lane:?}: not switched"
            );
            assert_eq!(app.state.eq_bands, curve, "{lane:?}: the curve on screen");
            let played = match lane {
                OUT => played_gains(&engine.params().expect("published")),
                IN => engine.input_params().expect("published").bands().1.to_vec(),
            };
            assert_ne!(
                played, soloed,
                "{lane:?}: the solo is not played any longer"
            );
            assert!(
                played.iter().skip(1).any(|&db| db != -9.0),
                "{lane:?}: {played:?}"
            );
            if lane == OUT {
                assert_eq!(engine.params(), Some(at_rest), "the curve as it was");
            }
            assert!(
                app.drain_events().into_iter().any(|event| event
                    == AppEvent::Notice {
                        message: tr_args("Could not load %s", &[gone])
                    }),
                "{lane:?}: the user is told"
            );

            // With no solo to end, a failed load has nothing new to play.
            let before = engine.publications();
            app.handle(&[UiAction::SelectPreset(at)]);
            assert_eq!(
                engine.publications(),
                before,
                "{lane:?}: nothing to publish"
            );
        }
    }

    /// The engine's own words for a lane attached to `node_name`, or to nothing.
    fn attached(direction: DeviceDirection, node_name: Option<&str>) -> AudioToUi {
        AudioToUi::Attached {
            direction,
            node_name: node_name.map(str::to_owned),
        }
    }

    fn status(processing: bool) -> crossfx_core::AudioStatus {
        crossfx_core::AudioStatus {
            processing,
            ..crossfx_core::AudioStatus::default()
        }
    }

    fn selected(app: &App, direction: DeviceDirection) -> Option<&str> {
        app.state.device_for(direction).map(|d| d.name.as_str())
    }

    /// Where the device called `name` is in the list the window shows — in its priority list's
    /// order, not the order the engine sent.
    fn device_at(app: &App, name: &str) -> usize {
        app.state
            .devices
            .iter()
            .position(|d| d.name == name)
            .unwrap_or_else(|| panic!("{name} is listed"))
    }

    /// What the engine was sent, without the parameter snapshots and events.
    fn select_devices(sent: &[UiToAudio]) -> Vec<&UiToAudio> {
        sent.iter()
            .filter(|m| matches!(m, UiToAudio::SelectDevice { .. }))
            .collect()
    }

    #[test]
    fn a_start_tells_the_engine_what_the_settings_file_asks_before_anything_else() {
        let mut settings = saved_settings(OUT);
        settings.set_lane_enabled(OUT, false);
        settings.echo_cancel = true;
        let volume = TargetVolume {
            direction: OUT,
            target: HEADPHONES.to_owned(),
            port: String::new(),
            channel_volumes: vec![0.5, 0.5],
            mute: false,
            extra: toml::Table::new(),
        };
        settings.device_volumes = vec![volume.clone()];

        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let _app = App::start_for_tests(settings, store, voices(&dir), &engine);
        let sent = engine.take_sent();
        assert!(
            matches!(sent[0], UiToAudio::SeedRememberedDefaults { .. }),
            "{sent:?}"
        );
        assert_eq!(sent[1], UiToAudio::SeedTargetVolumes(vec![volume]));
        assert_eq!(
            sent[2..4],
            [
                UiToAudio::SetDevicePriority {
                    direction: OUT,
                    names: Vec::new(),
                    new_devices_first: false,
                },
                UiToAudio::SetDevicePriority {
                    direction: IN,
                    names: Vec::new(),
                    new_devices_first: false,
                },
            ]
        );
        assert_eq!(sent[4], UiToAudio::DetachLane(OUT));
        assert_eq!(sent[5], UiToAudio::SetEchoCancel(true));
        // The microphone's saved preset names its chain, which only a message can carry.
        assert!(
            sent.contains(&UiToAudio::SetInputChain("podcast".to_owned())),
            "{sent:?}"
        );
        // No device yet: that waits for the list.
        assert!(select_devices(&sent).is_empty(), "{sent:?}");
    }

    #[test]
    fn a_start_publishes_each_lanes_snapshot_from_its_own_saved_preset() {
        for edit in [OUT, IN] {
            let engine = FakeEngine::new();
            let (store, dir) = music_store();
            let app = App::start_for_tests(saved_settings(edit), store, voices(&dir), &engine);
            let output = engine
                .params()
                .expect("the speakers' snapshot was published");
            let input = engine
                .input_params()
                .expect("the microphone's snapshot was published");
            assert!(
                (output.effect(Effect::Bass) - 0.6).abs() < 0.02,
                "editing {edit:?}: the speakers run Beta"
            );
            assert_eq!(output.master_gain_db, 4.0, "editing {edit:?}");
            assert_eq!(
                input.makeup_db, 9.0,
                "editing {edit:?}: the microphone runs Loud"
            );
            assert_eq!(app.state.direction, edit);
            // Nothing is cleared: neither preset changes its lane's band count, and an engine
            // that has not processed a block takes its first snapshot at once.
            let events = engine.take_events();
            assert!(
                !events.contains(&(OUT, DspEvent::ResetFilterState))
                    && !events.contains(&(IN, DspEvent::ResetFilterState)),
                "editing {edit:?}: {events:?}"
            );
        }
    }

    #[test]
    fn after_start_up_each_lane_answers_for_its_preset_from_its_own_controls() {
        for edit in [OUT, IN] {
            let (mut app, _engine, _dir) = started_with(saved_settings(edit));
            let other = edit.other();
            assert!(
                app.lane_controls[lane_index(edit)].is_none(),
                "editing {edit:?}: the edit direction's controls are the window's"
            );
            assert!(
                app.lane_controls[lane_index(other)].is_some(),
                "editing {edit:?}: start-up entered the other lane too"
            );
            assert_eq!(
                app.lane_preset(OUT),
                Some(("Beta", false)),
                "editing {edit:?}"
            );
            assert_eq!(
                app.lane_preset(IN),
                Some(("Loud", false)),
                "editing {edit:?}"
            );
            // The lane's own controls answer, not the settings file's copy of its name.
            let answer = app.lane_preset(other).map(|(name, _)| name.to_owned());
            app.settings
                .set_preset_for_direction(other, "Somewhere else");
            assert_eq!(
                app.lane_preset(other).map(|(name, _)| name.to_owned()),
                answer,
                "editing {edit:?}"
            );
        }
    }

    #[test]
    fn an_unsaved_edit_goes_off_screen_with_its_lane_and_comes_back_with_it() {
        let (mut app, _engine, _dir) = started_with(saved_settings(IN));
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));

        app.handle(&[UiAction::SetEditDirection(OUT)]);
        assert_eq!(
            app.lane_preset(IN),
            Some(("Loud", true)),
            "reported from the microphone's own slot"
        );
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert!(app.lane_controls[lane_index(OUT)].is_none());

        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert_eq!(app.state.eq_bands[0].boost_db, 6.0);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));
        assert!(app.lane_controls[lane_index(IN)].is_none());
        assert!(app.lane_controls[lane_index(OUT)].is_some());
    }

    #[test]
    fn the_list_at_start_up_announces_every_enabled_lanes_saved_device() {
        for edit in [OUT, IN] {
            let (mut app, engine, _dir) = started_with(saved_settings(edit));
            // The engine starts the speakers' lane on its own, by its device rules.
            engine.feed(attached(OUT, Some(SPEAKERS)));
            engine.feed(AudioToUi::Devices(two_lane_devices()));
            app.poll_audio();
            assert_eq!(
                select_devices(&engine.take_sent()),
                [&select(HEADPHONES, OUT), &select(MIC, IN)],
                "editing {edit:?}"
            );
            // Each lane shows the device it has been asked for, which is where it is going: the
            // speakers' lane is still on the speakers, and the microphone's on nothing, until the
            // engine answers.
            assert_eq!(selected(&app, OUT), Some(HEADPHONES));
            assert_eq!(app.attached(OUT), Some(SPEAKERS));
            assert_eq!(selected(&app, IN), Some(MIC));

            engine.feed(attached(OUT, Some(HEADPHONES)));
            engine.feed(attached(IN, Some(MIC)));
            engine.feed(AudioToUi::Devices(two_lane_devices()));
            app.poll_audio();
            assert_eq!(selected(&app, OUT), Some(HEADPHONES));
            assert_eq!(selected(&app, IN), Some(MIC));
            assert!(
                select_devices(&engine.take_sent()).is_empty(),
                "each saved device is announced once"
            );
        }
    }

    #[test]
    fn a_microphone_left_off_is_neither_announced_nor_shown_at_start_up() {
        let mut settings = saved_settings(IN);
        settings.set_lane_enabled(IN, false);
        let (mut app, engine, _dir) = started_with(settings);
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(
            select_devices(&engine.take_sent()),
            [&select(HEADPHONES, OUT)]
        );
        assert_eq!(app.state.selected_input, None);
    }

    #[test]
    fn a_start_with_the_speakers_off_shows_off_even_if_the_engine_attached_them_first() {
        let mut settings = saved_settings(OUT);
        settings.set_lane_enabled(OUT, false);
        let (mut app, engine, _dir) = started_with(settings);
        // Attached by the device rules before the start-up's DetachLane reached the engine.
        engine.feed(attached(OUT, Some(SPEAKERS)));
        engine.feed(AudioToUi::Status {
            direction: OUT,
            status: status(true),
        });
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(app.state.selected_output, None);
        assert!(!app.state.output_active);
        assert!(
            !select_devices(&engine.take_sent())
                .iter()
                .any(|m| matches!(m, UiToAudio::SelectDevice { direction: OUT, .. })),
            "the speakers stay off"
        );
    }

    #[test]
    fn the_combo_follows_the_engine_when_its_rules_move_a_lane() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        let _ = engine.take_sent();

        // The headphones are unplugged and the engine moves the lane to the speakers.
        engine.feed(attached(OUT, Some(SPEAKERS)));
        engine.feed(AudioToUi::Devices(vec![
            device(SPEAKERS, OUT, true),
            device(MIC, IN, true),
        ]));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        assert_eq!(
            app.settings.device_name(OUT),
            HEADPHONES,
            "the user's choice is kept for when they come back"
        );

        // They come back. The priority list chooses now, so the engine is asked nothing: the
        // headphones compete by their rank, and where the lane went is the engine's answer.
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(select_devices(&engine.take_sent()), [] as [&UiToAudio; 0]);
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
    }

    #[test]
    fn a_saved_device_that_comes_back_is_left_to_the_priority_list() {
        // The headphones are the user's pick, ranked below the speakers. Unplugged, the engine
        // takes the speakers; plugged back in, a `SelectDevice` would be a fresh pick that beats
        // the ranking and takes the lane from the better-ranked speakers, so none is sent (U4).
        let mut settings = saved_settings(OUT);
        settings.device_configs = [SPEAKERS, HEADPHONES]
            .map(|name| crossfx_core::settings::DeviceConfig {
                device_id: name.to_owned(),
                direction: OUT,
                ..Default::default()
            })
            .to_vec();
        let (mut app, engine, _dir) = started_with(settings);
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(
            select_devices(&engine.take_sent()),
            [&select(HEADPHONES, OUT), &select(MIC, IN)],
            "at start-up the saved picks are announced, as the original's init sets its saved \
             output"
        );
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();

        engine.feed(AudioToUi::Devices(without_the_headphones()));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(select_devices(&engine.take_sent()), [] as [&UiToAudio; 0]);
        assert_eq!(
            selected(&app, OUT),
            Some(SPEAKERS),
            "the engine said nothing new"
        );
        assert_eq!(
            app.settings.device_name(OUT),
            HEADPHONES,
            "the pick is still the one the next start announces"
        );

        // A pick is the user's word, and goes to the engine whatever the ranking says.
        app.handle(&[UiAction::SelectOutput(device_at(&app, HEADPHONES))]);
        assert_eq!(
            select_devices(&engine.take_sent()),
            [&select(HEADPHONES, OUT)]
        );
    }

    #[test]
    fn a_saved_device_absent_at_start_up_is_left_to_the_priority_list_when_it_arrives() {
        let mut settings = saved_settings(OUT);
        settings.device_configs = vec![crossfx_core::settings::DeviceConfig {
            device_id: SPEAKERS.to_owned(),
            direction: OUT,
            ..Default::default()
        }];
        let (mut app, engine, _dir) = started_with(settings);
        engine.feed(AudioToUi::Devices(without_the_headphones()));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(
            select_devices(&engine.take_sent()),
            [&select(MIC, IN)],
            "only the microphone is there to announce"
        );
        // Plugged in later: a newcomer, which goes where the list puts newcomers and takes the
        // lane only if the engine ranks it above the speakers.
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(select_devices(&engine.take_sent()), [] as [&UiToAudio; 0]);
    }

    /// The saved run of [`saved_settings`] whose list of microphones is in force, as after any run
    /// that saw them ([`crate::priority::learn`]).
    fn with_ranked_microphones(names: &[&str]) -> Settings {
        let mut settings = saved_settings(IN);
        settings.device_configs = names
            .iter()
            .map(|name| crossfx_core::settings::DeviceConfig {
                device_id: (*name).to_owned(),
                direction: IN,
                ..Default::default()
            })
            .collect();
        settings
    }

    /// The device list of [`two_lane_devices`] before the USB microphone came up.
    fn without_the_microphone() -> Vec<AudioDevice> {
        two_lane_devices()
            .into_iter()
            .filter(|d| d.name != MIC)
            .collect()
    }

    #[test]
    fn a_saved_microphone_that_comes_up_after_crossfx_has_its_lane_switched_on() {
        // The owner's PC, 2026-12-26: CrossFX started with Windows at 02:42:31 and the USB
        // microphone was there at 02:42:33. The engine starts the microphone's lane off, and only
        // this message switches it on: the priority list cannot choose for a lane that is off.
        let (mut app, engine, _dir) = started_with(with_ranked_microphones(&[MIC]));
        engine.feed(AudioToUi::Devices(without_the_microphone()));
        app.poll_audio();
        assert!(!asks_for_the_microphone(&engine.take_sent()));

        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        let sent = engine.take_sent();
        assert!(
            select_devices(&sent).contains(&&select(MIC, IN)),
            "{sent:?}"
        );

        // Once: from now on the lane is on, and the list chooses, as it does for the speakers.
        engine.feed(attached(IN, Some(MIC)));
        for devices in [
            two_lane_devices(),
            without_the_microphone(),
            two_lane_devices(),
        ] {
            engine.feed(AudioToUi::Devices(devices));
            app.poll_audio();
        }
        assert!(!asks_for_the_microphone(&engine.take_sent()));
    }

    #[test]
    fn a_saved_microphone_that_comes_up_late_is_asked_for_beside_another() {
        // A laptop's own microphone is there from the start and ranks above the user's: the user's
        // is still the one their lane was on, as it would be had it been there in time.
        const BUILT_IN: &str = "alsa_input.pci-0000_00_1f.3.analog-stereo";
        let (mut app, engine, _dir) = started_with(with_ranked_microphones(&[BUILT_IN, MIC]));
        let mut early = without_the_microphone();
        early.push(device(BUILT_IN, IN, true));
        let mut late = early.clone();
        late.push(device(MIC, IN, false));

        engine.feed(AudioToUi::Devices(early.clone()));
        engine.feed(AudioToUi::Devices(early));
        app.poll_audio();
        assert!(!asks_for_the_microphone(&engine.take_sent()));
        engine.feed(AudioToUi::Devices(late));
        app.poll_audio();
        assert_eq!(select_devices(&engine.take_sent()), [&select(MIC, IN)]);
    }

    #[test]
    fn a_running_microphone_lane_is_not_taken_by_the_saved_microphone_coming_back() {
        // The saved microphone goes while the system decides, which forgets its announcement, and
        // the user turns to their own list with the lane on another microphone.
        let mut settings = with_ranked_microphones(&["alsa_input.other", MIC]);
        settings.follow_system_default = false;
        let other = vec![device("alsa_input.other", IN, true)];
        let mut announced = None;
        assert_eq!(
            saved_device_to_announce(&settings, &other, IN, true, &mut announced),
            None
        );
        let both = [other, vec![device(MIC, IN, false)]].concat();
        assert_eq!(
            saved_device_to_announce(&settings, &both, IN, true, &mut announced),
            None,
            "the lane is on: the list decides"
        );
    }

    #[test]
    fn a_microphone_switched_off_meanwhile_is_not_asked_for_when_it_comes_up() {
        let (mut app, engine, _dir) = started_with(with_ranked_microphones(&[MIC]));
        engine.feed(AudioToUi::Devices(without_the_microphone()));
        app.poll_audio();
        app.handle(&[UiAction::DetachInput]);
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert!(!asks_for_the_microphone(&engine.take_sent()));
    }

    #[test]
    fn while_the_system_decides_a_saved_device_that_comes_back_is_asked_for_again() {
        // No ranking: the engine's rules from the original keep the user's pick, and announcing it
        // again is what brings the lane back to it.
        let mut settings = saved_settings(OUT);
        settings.follow_system_default = true;
        let (mut app, engine, _dir) = started_with(settings);
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        let _ = engine.take_sent();

        engine.feed(AudioToUi::Devices(without_the_headphones()));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(
            select_devices(&engine.take_sent()),
            [&select(HEADPHONES, OUT)]
        );
    }

    #[test]
    fn while_the_system_decides_the_device_the_desktop_picked_last_is_where_the_next_start_begins()
    {
        // roadmap 0.5.0 §3.2 (deferred from 0.4.0): a start in this mode began on the device last
        // picked in CrossFX, not on the one the desktop picked last before the quit.
        let mut settings = saved_settings(OUT);
        settings.follow_system_default = true;
        let (mut app, engine, _dir) = started_with(settings);
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        let _ = engine.take_sent();

        engine.feed(AudioToUi::DesktopPick {
            direction: OUT,
            node_name: SPEAKERS.to_owned(),
            in_apo_mode: false,
        });
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(app.settings.device_name(OUT), SPEAKERS);
        assert_eq!(
            select_devices(&engine.take_sent()),
            [] as [&UiToAudio; 0],
            "the engine moved the lane already, and is asked for nothing"
        );

        // The next start announces the desktop's pick as the lane's device.
        let (mut next, engine, _dir) = started_with(app.settings.clone());
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        next.poll_audio();
        assert_eq!(
            select_devices(&engine.take_sent()),
            [&select(SPEAKERS, OUT), &select(MIC, IN)]
        );
    }

    #[test]
    fn a_device_the_desktop_picks_is_not_kept_while_the_priority_list_decides() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        engine.feed(AudioToUi::DesktopPick {
            direction: OUT,
            node_name: SPEAKERS.to_owned(),
            in_apo_mode: false,
        });
        app.poll_audio();
        assert_eq!(app.settings.device_name(OUT), HEADPHONES);
    }

    /// In APO mode the list decides nothing: not kept, the pick was undone at the next start, where
    /// the saved device is announced and takes the sound.
    #[test]
    fn an_output_the_desktop_picks_in_apo_mode_is_kept_with_a_priority_list_too() {
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(false);
        engine.feed(AudioToUi::DesktopPick {
            direction: OUT,
            node_name: SPEAKERS.to_owned(),
            in_apo_mode: true,
        });
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(app.settings.device_name(OUT), SPEAKERS);

        // It is there already: announced with the next list, it would be a fresh pick, and take
        // the lane from whatever the list has chosen since.
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(select_devices(&engine.take_sent()), [] as [&UiToAudio; 0]);

        let (mut next, engine, _dir) = started_with(app.settings.clone());
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        next.poll_audio();
        assert!(select_devices(&engine.take_sent()).contains(&&select(SPEAKERS, OUT)));

        // Nothing is heard on a cable.
        for device in &mut next.state.devices {
            device.is_virtual = device.name == HEADPHONES;
        }
        engine.feed(AudioToUi::DesktopPick {
            direction: OUT,
            node_name: HEADPHONES.to_owned(),
            in_apo_mode: true,
        });
        next.poll_audio();
        assert_eq!(next.settings.device_name(OUT), SPEAKERS);
    }

    #[test]
    fn a_pick_is_shown_at_once_and_kept_until_the_engine_answers_it() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(attached(IN, Some(MIC)));
        app.poll_audio();
        let _ = engine.take_sent();

        app.handle(&[UiAction::DetachInput]);
        engine.feed(attached(IN, None));
        app.poll_audio();
        assert_eq!(app.state.selected_input, None);
        assert_eq!(engine.take_sent(), [UiToAudio::DetachLane(IN)]);

        app.handle(&[UiAction::SelectInput(2)]);
        assert_eq!(selected(&app, IN), Some(MIC), "shown in the same frame");
        assert_eq!(engine.take_sent(), [select(MIC, IN)]);
        // A list the engine sent before it got to the pick does not take it back.
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(selected(&app, IN), Some(MIC));
        assert_eq!(app.attached(IN), None);

        engine.feed(attached(IN, Some(MIC)));
        app.poll_audio();
        assert_eq!(selected(&app, IN), Some(MIC));
        assert_eq!(app.attached(IN), Some(MIC));
    }

    #[test]
    fn a_pick_on_a_lane_that_is_attached_elsewhere_is_kept_until_that_lane_answers() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(
            selected(&app, IN),
            Some(MIC),
            "the saved microphone, announced and not answered yet"
        );
        let _ = engine.take_sent();

        app.handle(&[UiAction::SelectOutput(device_at(&app, SPEAKERS))]);
        assert_eq!(
            selected(&app, OUT),
            Some(SPEAKERS),
            "shown in the same frame"
        );
        assert_eq!(engine.take_sent(), [select(SPEAKERS, OUT)]);

        // Everything that redraws both combos before the engine gets to the pick leaves it shown:
        // a device list (CrossFX's own sink becoming the default clears the speakers' flag), an
        // error about the other lane, and the other lane's attachment.
        let mut list = two_lane_devices();
        for device in list.iter_mut().filter(|device| device.direction == OUT) {
            device.is_default = false;
        }
        engine.feed(AudioToUi::Devices(list));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(SPEAKERS), "after a device list");

        engine.feed(AudioToUi::Error {
            direction: Some(IN),
            message: "audio device is unavailable".to_owned(),
        });
        app.poll_audio();
        assert_eq!(
            selected(&app, OUT),
            Some(SPEAKERS),
            "after the microphone's error"
        );
        assert_eq!(
            app.state.selected_input, None,
            "the microphone's own request ended with its error"
        );

        engine.feed(attached(IN, Some(MIC)));
        app.poll_audio();
        assert_eq!(
            selected(&app, OUT),
            Some(SPEAKERS),
            "after the microphone's attachment"
        );
        assert_eq!(selected(&app, IN), Some(MIC));
        assert_eq!(
            app.attached(OUT),
            Some(HEADPHONES),
            "the sound is still on the headphones until the engine says otherwise"
        );

        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        assert_eq!(app.attached(OUT), Some(SPEAKERS));
        assert!(
            select_devices(&engine.take_sent()).is_empty(),
            "nothing was asked twice"
        );
    }

    #[test]
    fn a_pick_the_engine_could_not_attach_is_not_shown_as_attached() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();

        app.handle(&[UiAction::SelectOutput(device_at(&app, SPEAKERS))]);
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        engine.feed(AudioToUi::Error {
            direction: Some(OUT),
            message: "audio device is unavailable".to_owned(),
        });
        app.poll_audio();
        assert_eq!(
            selected(&app, OUT),
            Some(HEADPHONES),
            "the sound is still going to the headphones"
        );
        assert_eq!(
            app.state.notification.as_deref(),
            Some("The audio device is unavailable")
        );
    }

    #[test]
    fn switching_a_lane_off_keeps_the_settings_the_engine_and_the_window_in_step() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        engine.feed(attached(IN, Some(MIC)));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(AudioToUi::Status {
            direction: IN,
            status: status(true),
        });
        app.poll_audio();
        assert!(app.state.input_active);
        let _ = engine.take_sent();

        app.handle(&[UiAction::DetachInput]);
        assert_eq!(engine.take_sent(), [UiToAudio::DetachLane(IN)]);
        assert!(!app.settings.lane_enabled(IN));
        assert_eq!(app.state.selected_input, None);
        assert!(!app.state.input_active);

        // A status that was already on its way when the lane was switched off…
        engine.feed(AudioToUi::Status {
            direction: IN,
            status: status(true),
        });
        app.poll_audio();
        assert!(!app.state.input_active, "a lane switched off is not active");
        // …then the engine's answer.
        engine.feed(attached(IN, None));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert!(!app.state.input_active);
        assert_eq!(app.state.selected_input, None);
        assert_eq!(app.attached(IN), None);
        assert!(
            engine.take_sent().is_empty(),
            "nothing attaches the microphone again"
        );
        // The speakers were never touched.
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert!(app.settings.lane_enabled(OUT));

        // Picking it again switches the lane back on, and is said to the engine again.
        app.handle(&[UiAction::SelectInput(2)]);
        assert_eq!(engine.take_sent(), [select(MIC, IN)]);
        assert!(app.settings.lane_enabled(IN));
    }

    #[test]
    fn switching_the_speakers_off_leaves_the_microphone_running() {
        let (mut app, engine, _dir) = started_with(saved_settings(IN));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        engine.feed(attached(IN, Some(MIC)));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        let _ = engine.take_sent();

        app.handle(&[UiAction::DetachOutput]);
        engine.feed(attached(OUT, None));
        app.poll_audio();
        assert_eq!(engine.take_sent(), [UiToAudio::DetachLane(OUT)]);
        assert_eq!(app.state.selected_output, None);
        assert_eq!(selected(&app, IN), Some(MIC));
        assert_eq!(app.state.direction, IN);
    }

    #[test]
    fn each_lanes_status_sets_its_own_activity_and_a_lane_that_stops_is_cleared() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        engine.feed(attached(IN, Some(MIC)));
        for lane in [OUT, IN] {
            engine.feed(AudioToUi::Status {
                direction: lane,
                status: status(true),
            });
        }
        app.poll_audio();
        assert!(app.state.output_active && app.state.input_active);

        engine.feed(AudioToUi::Status {
            direction: OUT,
            status: status(false),
        });
        app.poll_audio();
        assert!(!app.state.output_active);
        assert!(app.state.input_active, "the microphone said nothing");

        engine.feed(attached(IN, None));
        app.poll_audio();
        assert!(!app.state.input_active, "a lane with no nodes stopped");
    }

    #[test]
    fn a_lost_connection_leaves_no_lane_active() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        for lane in [OUT, IN] {
            engine.feed(attached(
                lane,
                Some(if lane == OUT { SPEAKERS } else { MIC }),
            ));
            engine.feed(AudioToUi::Status {
                direction: lane,
                status: status(true),
            });
        }
        engine.feed(AudioToUi::Disconnected {
            reason: "the server went away".to_owned(),
        });
        app.poll_audio();
        assert!(!app.state.output_active);
        assert!(!app.state.input_active);
    }

    #[test]
    fn a_warning_from_the_engine_is_shown_as_a_notice() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        let message = "Using this headset's microphone switches it to call quality";
        engine.feed(AudioToUi::Warning {
            direction: None,
            message: message.to_owned(),
        });
        app.poll_audio();
        assert_eq!(app.state.notification.as_deref(), Some(message));
        assert!(
            app.state.notice_clock.is_some(),
            "raised through its clock, so it expires"
        );
    }

    #[test]
    fn a_warning_about_a_lane_is_no_answer_to_its_pick_where_an_error_is() {
        // The two are different things even when their texts are the same: an error about a lane
        // is the engine's answer to what the lane was asked for, and is said in the interface's
        // own words; a warning is news beside it, shown as the engine translated it.
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        app.handle(&[UiAction::SelectOutput(device_at(&app, SPEAKERS))]);
        let text = "Heads up".to_owned();

        engine.feed(AudioToUi::Warning {
            direction: Some(OUT),
            message: text.clone(),
        });
        app.poll_audio();
        assert_eq!(
            selected(&app, OUT),
            Some(SPEAKERS),
            "the pick is still on its way"
        );
        assert_eq!(app.state.notification.as_deref(), Some("Heads up"));

        engine.feed(AudioToUi::Error {
            direction: Some(OUT),
            message: text,
        });
        app.poll_audio();
        assert_eq!(
            selected(&app, OUT),
            Some(HEADPHONES),
            "the error answered it"
        );
        assert_eq!(
            app.state.notification.as_deref(),
            Some("The audio engine reported an error")
        );
    }

    #[test]
    fn a_warning_repeated_by_a_re_attach_is_shown_and_streamed_again() {
        // The engine warns once per attachment, so a second warning is a second attachment, and
        // is news again rather than a duplicate to drop.
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        let _ = app.drain_events();
        let message = "Using this headset's microphone switches it to call quality";
        for _ in 0..2 {
            engine.feed(AudioToUi::Warning {
                direction: None,
                message: message.to_owned(),
            });
            app.poll_audio();
            assert_eq!(app.state.notification.as_deref(), Some(message));
        }
        let notices: Vec<AppEvent> = app
            .drain_events()
            .into_iter()
            .filter(|event| matches!(event, AppEvent::Notice { .. }))
            .collect();
        assert_eq!(
            notices,
            vec![
                AppEvent::Notice {
                    message: message.to_owned()
                };
                2
            ],
            "`--watch` and D-Bus hear both"
        );
    }

    #[test]
    fn a_save_refused_into_a_held_file_is_told_once_and_names_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("apps.toml");
        std::fs::write(&path, "not = = toml").expect("write");
        crossfx_core::held::left_unread(&path, "");
        let mut app = App::headless_for_tests();
        let _ = app.drain_events();
        let refused = crossfx_core::AppRules::default()
            .save_to(&path)
            .expect_err("a file that is not TOML is not merged into");
        let busy = std::io::Error::from(std::io::ErrorKind::ResourceBusy);
        for err in [&busy, &refused, &refused] {
            app.save_failed(&path, err);
        }
        // A file that was never held is not this case.
        app.save_failed(&dir.path().join("settings.toml"), &refused);
        crossfx_core::held::read_after_all(&path);
        let notices: Vec<AppEvent> = app
            .drain_events()
            .into_iter()
            .filter(|event| matches!(event, AppEvent::Notice { .. }))
            .collect();
        assert_eq!(
            notices,
            [AppEvent::Notice {
                message: tr_args(
                    "Your changes are not saved: CrossFX cannot read %s",
                    &["apps.toml"]
                )
            }]
        );
    }

    #[test]
    fn a_volume_the_engine_reports_is_remembered_and_saved_a_moment_later() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        app.handle(&[]);
        let volume = |level: f32| TargetVolume {
            direction: OUT,
            target: HEADPHONES.to_owned(),
            port: String::new(),
            channel_volumes: vec![level, level],
            mute: false,
            extra: toml::Table::new(),
        };

        engine.feed(AudioToUi::TargetVolume(volume(0.4)));
        app.poll_audio();
        assert_eq!(
            app.settings.target_volume(OUT, HEADPHONES, ""),
            Some(&volume(0.4))
        );
        assert!(
            !app.settings_dirty,
            "not written on the first step of a drag"
        );
        let due = app.volume_save_due.expect("a write is due");

        // More steps of the same drag: remembered, and still one write, counted from the first.
        engine.feed(AudioToUi::TargetVolume(volume(0.3)));
        engine.feed(AudioToUi::TargetVolume(volume(0.2)));
        app.poll_audio();
        assert_eq!(
            app.settings.target_volume(OUT, HEADPHONES, ""),
            Some(&volume(0.2))
        );
        assert_eq!(app.volume_save_due, Some(due));

        app.volume_save_due = Instant::now().checked_sub(std::time::Duration::from_millis(1));
        app.poll_audio();
        assert!(app.settings_dirty, "due: the next flush writes it");
        assert_eq!(app.volume_save_due, None);
        app.handle(&[]);

        // The same volume reported again is nothing new.
        engine.feed(AudioToUi::TargetVolume(volume(0.2)));
        app.poll_audio();
        assert_eq!(app.volume_save_due, None);

        // And the next start hands it to the engine.
        assert!(
            startup_messages(app.settings())
                .contains(&UiToAudio::SeedTargetVolumes(vec![volume(0.2)]))
        );
    }

    #[test]
    fn a_volume_reported_while_the_settings_pane_is_open_outlives_what_the_pane_does() {
        // The pane edits a copy of the settings; what it changes is written back field by field,
        // so a volume the engine reported meanwhile is merged, not overwritten by the copy.
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        let mut pane = app.settings_state();
        let volume = TargetVolume {
            direction: OUT,
            target: HEADPHONES.to_owned(),
            port: String::new(),
            channel_volumes: vec![0.3, 0.3],
            mute: false,
            extra: toml::Table::new(),
        };
        engine.feed(AudioToUi::TargetVolume(volume.clone()));
        app.poll_audio();
        app.handle_settings(&SettingsAction::SetHideHelpTips(true), &mut pane);
        app.handle_settings(&SettingsAction::MoveDeviceDown(0), &mut pane);
        app.handle_settings(&SettingsAction::SetFollowSystemDefault(true), &mut pane);
        app.refresh_settings_state(&mut pane);
        assert_eq!(
            app.settings.target_volume(OUT, HEADPHONES, ""),
            Some(&volume)
        );
        assert!(
            startup_messages(&app.settings).contains(&UiToAudio::SeedTargetVolumes(vec![volume]))
        );
    }

    #[test]
    fn the_strip_reads_the_microphone_lane_and_the_picture_the_edited_lane() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        let mut music = Meters {
            active: true,
            sample_rate: 48_000,
            ..Meters::default()
        };
        music.spectrum[3] = 0.7;
        let mut voice = Meters {
            active: true,
            sample_rate: 16_000,
            noise_floor_db: -48.0,
            voice_probability: 0.8,
            gate_reduction_db: 6.0,
            denoise_reduction_db: 12.0,
            ..Meters::default()
        };
        voice.spectrum[3] = 0.2;
        engine.set_meters(OUT, music);
        engine.set_meters(IN, voice);

        app.poll_audio();
        assert_eq!(app.state.spectrum, music.spectrum);
        assert_eq!(app.state.sample_rate, 48_000);
        assert_eq!(app.state.noise_floor_db, -48.0);
        assert_eq!(app.state.voice_probability, 0.8);
        assert_eq!(app.state.gate_reduction_db, 6.0);
        assert_eq!(app.state.denoise_reduction_db, 12.0);

        app.handle(&[UiAction::SetEditDirection(IN)]);
        app.poll_audio();
        assert_eq!(app.state.spectrum, voice.spectrum);
        assert_eq!(app.state.sample_rate, 16_000);
        assert_eq!(app.state.noise_floor_db, -48.0);
    }

    /// The tonal balance judges by the output lane's bars, whichever lane is in the picture, and a
    /// lane that fell asleep is silence, whatever its last bars were. Minimised, what is saved
    /// plays, and the page goes on once it is back.
    #[test]
    fn the_tonal_balance_hears_the_output_lane_whatever_is_drawn() {
        use crossfx_ui::dialogs::output_calibration::{Listener, OcAction, ToneAction};
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        app.calibration_place = Some(("dev".to_owned(), String::new()));
        app.audio_status[lane_index(OUT)].calibration.layout =
            crossfx_core::calibration::Layout::new(&[
                Some(crossfx_core::calibration::Position::FrontLeft),
                Some(crossfx_core::calibration::Position::FrontRight),
            ]);
        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert!(app.open_output_calibration());
        assert!(!app.output_calibration_listens());
        let tone = |app: &mut App, action| app.handle_output_calibration(OcAction::Tone(action));
        tone(&mut app, ToneAction::Open);
        tone(&mut app, ToneAction::Listen(Listener::Headphones));
        assert!(app.output_calibration_listens());
        let music = Meters {
            active: true,
            spectrum: [0.4; crossfx_core::NUM_SPECTRUM_BARS],
            ..Meters::default()
        };
        engine.set_meters(OUT, music);
        let mut now = Instant::now();
        let mut hears = |app: &mut App, tenths: u32| {
            for _ in 0..tenths {
                now += std::time::Duration::from_millis(100);
                app.poll_audio_at(now);
            }
            let view = app.output_calibration_view().expect("open");
            view.tone_page.expect("its page").music
        };
        app.state.output_active = true;
        assert!(hears(&mut app, 40));
        assert_eq!(app.state.spectrum, Meters::default().spectrum, "not drawn");
        app.state.output_active = false;
        assert!(!hears(&mut app, 25), "its last bars still stand");
        app.state.output_active = true;
        assert!(hears(&mut app, 1));

        let previews = |engine: &FakeEngine| -> Vec<Option<f32>> {
            (engine.take_sent().into_iter())
                .filter_map(|sent| match sent {
                    UiToAudio::PreviewOutputCalibration { entry, .. } => {
                        Some(entry.map(|entry| entry.tuning_preamp_db))
                    }
                    _ => None,
                })
                .collect()
        };
        let _ = engine.take_sent();
        tone(&mut app, ToneAction::Start);
        let started = previews(&engine);
        assert!(matches!(started[..], [Some(preamp)] if preamp < 0.0));
        app.set_window_minimised(true);
        hears(&mut app, 3);
        assert_eq!(previews(&engine), [None]);
        app.set_window_minimised(false);
        hears(&mut app, 3);
        assert_eq!(previews(&engine), started);
    }

    /// The microphone lane on screen with `Loud` (9 dB of makeup), the speakers at their saved
    /// 4 dB master gain.
    fn editing_the_microphone() -> (App, FakeEngine, tempfile::TempDir) {
        let (mut app, engine, dir) = started_with(saved_settings(OUT));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        app.handle(&[UiAction::SelectInput(2)]);
        assert_eq!(app.state.direction, IN);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Loud"));
        (app, engine, dir)
    }

    #[test]
    fn a_voice_presets_makeup_never_reaches_the_speakers_master_gain() {
        let (mut app, engine, _dir) = editing_the_microphone();
        assert_eq!(app.state.master_gain_db, 9.0, "the window shows the voice");
        let published = |engine: &FakeEngine| engine.params().expect("published").master_gain_db;
        assert_eq!(published(&engine), 4.0);

        // Undone rather than picked again: picking the selected preset changes nothing (review
        // FA), where it used to read the preset again and drop the edit.
        app.handle(&[UiAction::SetMasterGain(12.0), UiAction::UndoPresetChanges]);
        assert_eq!(
            engine.input_params().expect("published").makeup_db,
            9.0,
            "Loud read again"
        );
        app.handle(&[UiAction::SetMasterGain(12.0)]);
        assert_eq!(engine.input_params().expect("published").makeup_db, 12.0);
        assert_eq!(published(&engine), 4.0, "the speakers kept their gain");
        assert_eq!(
            app.settings.master_gain, 4.0,
            "and so did the settings file"
        );

        app.handle(&[UiAction::SetEditDirection(OUT)]);
        assert_eq!(app.state.master_gain_db, 4.0, "the window shows the music");
        assert_eq!(published(&engine), 4.0);
        assert_eq!(engine.input_params().expect("published").makeup_db, 12.0);
    }

    #[test]
    fn the_speakers_master_gain_never_reaches_the_voices_makeup() {
        let (mut app, engine, _dir) = editing_the_microphone();
        let loud = engine.input_params().expect("published");
        app.handle(&[UiAction::SetEditDirection(OUT)]);
        app.handle(&[UiAction::SetMasterGain(-6.0), UiAction::SetBandGain(2, 5.0)]);
        assert_eq!(engine.params().expect("published").master_gain_db, -6.0);
        let voice = engine.input_params().expect("published");
        assert_eq!(voice.makeup_db, 9.0, "the voice kept Loud's makeup");
        assert_eq!(voice, loud, "and everything else of Loud's");

        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert_eq!(app.state.master_gain_db, 9.0);
        assert_eq!(app.state.eq_bands[2].boost_db, loud.bands().1[2]);
        assert_eq!(engine.params().expect("published").master_gain_db, -6.0);
    }

    #[test]
    fn the_power_switch_reaches_both_snapshots_and_clears_both_chains_coming_back() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        app.handle(&[UiAction::TogglePower]);
        assert!(!engine.params().expect("published").power);
        assert!(!engine.input_params().expect("published").power);
        assert!(
            engine.take_events().is_empty(),
            "nothing to clear going off"
        );

        app.handle(&[UiAction::TogglePower]);
        assert!(engine.params().expect("published").power);
        assert!(engine.input_params().expect("published").power);
        assert_eq!(
            engine.take_events(),
            [
                (OUT, DspEvent::ResetFilterState),
                (IN, DspEvent::ResetFilterState)
            ]
        );
    }

    #[test]
    fn a_preset_of_the_same_band_count_glides_in_and_one_of_another_clears_its_own_lane() {
        // The DSP track's note on audit #11: a reset on every pick ended every glide at once, so
        // a preset change still switched in one step, and dropped Dynamic Boost's reading of the
        // programme. Only a new band layout makes the old history meaningless.
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        let _ = engine.take_events();
        app.handle(&[UiAction::SelectPreset(0)]);
        assert_eq!(
            engine.take_events(),
            [],
            "Alpha on the speakers' ten bands glides in"
        );

        app.handle(&[UiAction::SetEditDirection(IN), UiAction::SelectPreset(1)]);
        assert_eq!(
            engine.take_events(),
            [],
            "Quiet on the microphone's ten bands glides in"
        );
        assert!(
            engine.take_sent().contains(&UiToAudio::SetInputChain(
                crossfx_preset::input::DEFAULT_CHAIN.to_owned()
            )),
            "Quiet runs the default chain, and the engine is told"
        );

        // Quiet taken to five bands, then Loud on its own ten: the microphone's ladder changes.
        app.handle(&[UiAction::SetBandCount(5)]);
        let _ = engine.take_events();
        app.handle(&[UiAction::SelectPreset(0)]);
        assert_eq!(engine.take_events(), [(IN, DspEvent::ResetFilterState)]);
    }

    #[test]
    fn a_new_band_count_clears_the_history_of_the_edited_lane_only() {
        let (mut app, engine, _dir) = started_with(saved_settings(IN));
        app.handle(&[UiAction::SetBandCount(5)]);
        assert_eq!(engine.take_events(), [(IN, DspEvent::ResetFilterState)]);
        assert_eq!(engine.params().expect("published").bands().0.len(), 10);
    }

    #[test]
    fn echo_cancellation_ticked_in_the_pane_is_asked_of_the_engine_at_once() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::SetEchoCancel(true), &mut pane);
        assert_eq!(engine.take_sent(), [UiToAudio::SetEchoCancel(true)]);
        engine.feed(AudioToUi::EchoCancel {
            running: false,
            detail: "the echo canceller stopped unexpectedly".to_owned(),
        });
        app.poll_audio();
        app.refresh_settings_state(&mut pane);
        assert_eq!(
            pane.echo_cancel_status().as_deref(),
            Some("unavailable · the echo canceller stopped")
        );
        assert_eq!(
            app.echo_cancel_detail(),
            "the echo canceller stopped unexpectedly",
            "the engine's own words stay for the event stream"
        );
        app.handle_settings(&SettingsAction::SetEchoCancel(false), &mut pane);
        assert_eq!(engine.take_sent(), [UiToAudio::SetEchoCancel(false)]);
    }

    #[test]
    fn shutting_down_stops_the_engine() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        app.shutdown();
        assert!(engine.is_shut_down());
        assert!(!app.has_audio());
    }

    /// The music autosaves on disk in `dir`'s store (see [`music_store`]), by file name.
    fn music_autosaves(dir: &tempfile::TempDir) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir.path().join("user").join("AutoSave"))
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// The next run on `dir`'s preset directories, last editing `edit`.
    fn started_again(dir: &tempfile::TempDir, edit: DeviceDirection) -> App {
        let mut store =
            PresetStore::with_dirs(vec![dir.path().join("factory")], dir.path().join("user"));
        store.rescan();
        App::start_for_tests(saved_settings(edit), store, voices(dir), &FakeEngine::new())
    }

    #[test]
    fn a_quit_while_editing_the_microphone_stashes_the_speakers_unsaved_edits() {
        let (mut app, _engine, dir) = started_with(saved_settings(OUT));
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        app.handle(&[UiAction::SetEditDirection(IN)]);
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        assert_eq!(app.lane_preset(OUT), Some(("Beta", true)));
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));

        app.shutdown();
        assert_eq!(
            music_autosaves(&dir),
            ["Beta.fac"],
            "the speakers' edits, and nothing filed under the voice preset's name"
        );
        let stashed = crossfx_preset::load(&dir.path().join("user/AutoSave/Beta.fac"))
            .expect("the autosave reads back");
        assert_eq!(
            stashed.eq_bands[0].boost_db, 0.0,
            "the speakers' own equalizer, not the microphone's"
        );

        let next = started_again(&dir, OUT);
        assert_eq!(next.lane_preset(OUT), Some(("Beta", true)));
        assert!(
            (next.state.effect(Effect::Bass) - 7.0).abs() < 0.1,
            "the edit came back: bass at {}",
            next.state.effect(Effect::Bass)
        );
        assert_eq!(
            started_again(&dir, IN).lane_preset(OUT),
            Some(("Beta", true)),
            "and comes back with the lane off screen too"
        );
    }

    #[test]
    fn a_quit_while_editing_the_speakers_stashes_their_edits_and_not_the_microphones() {
        let (mut app, _engine, dir) = started_with(saved_settings(IN));
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SetEditDirection(OUT)]);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        app.shutdown();
        assert_eq!(music_autosaves(&dir), ["Beta.fac"]);
    }

    #[test]
    fn a_voice_presets_unsaved_edits_never_reach_the_music_autosave() {
        let (mut app, _engine, dir) = started_with(saved_settings(IN));
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        app.shutdown();
        assert_eq!(music_autosaves(&dir), Vec::<String>::new());
    }

    // ---- writable voice presets (0.4.0 design §1.4, §11) ----------------------------------------

    /// Every `.fac` under the speakers' user directory, its AutoSave included, by path relative
    /// to it.
    fn music_files(dir: &tempfile::TempDir) -> Vec<String> {
        let root = dir.path().join("user");
        let mut found = Vec::new();
        let mut pending = vec![root.clone()];
        while let Some(at) = pending.pop() {
            for entry in std::fs::read_dir(&at).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|e| e == "fac") {
                    let relative = path.strip_prefix(&root).expect("under the root");
                    found.push(relative.display().to_string());
                }
            }
        }
        found.sort();
        found
    }

    /// The voice presets in `sub` of the user's voice directory (`user/Input`), by file name.
    fn voice_files(dir: &tempfile::TempDir, sub: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir.path().join("user/Input").join(sub))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "toml"))
            .filter_map(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        names.sort();
        names
    }

    /// A user voice preset as it is on disk.
    fn saved_voice(dir: &tempfile::TempDir, file: &str) -> InputPreset {
        InputPreset::load(&dir.path().join("user/Input").join(file)).expect("a voice preset")
    }

    /// Where `name` is in the list the window shows.
    fn at(app: &App, name: &str) -> usize {
        app.state
            .presets
            .iter()
            .position(|p| p.name == name)
            .unwrap_or_else(|| panic!("{name} is listed"))
    }

    /// The entry the window shows for `name`.
    fn entry<'a>(app: &'a App, name: &str) -> &'a PresetEntry {
        &app.state.presets[at(app, name)]
    }

    /// Loud as shipped, for comparing what a save kept.
    fn loud() -> InputPreset {
        voice_list().remove(0)
    }

    #[test]
    fn a_voice_preset_is_never_filed_as_a_fac_by_a_save_or_an_autosave() {
        // 0.3.0 built a `.fac` from the window whichever lane it showed: Save on a microphone
        // filed the voice preset's equalizer as a music preset named after it, and the autosaves
        // on switching away and on the way out did the same in the music AutoSave — where a voice
        // preset named like a `.fac` overwrote that music preset's unsaved edits.
        let (mut app, _engine, dir) = editing_the_microphone();
        assert!(music_files(&dir).is_empty());

        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        // The speakers' preset's own name, free in the voice list.
        app.handle(&[UiAction::SavePresetAs("Beta".into())]);
        app.handle(&[UiAction::SetBandGain(1, 4.0), UiAction::SavePreset]);
        app.handle(&[UiAction::SetBandGain(2, 3.0)]);
        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);
        app.handle(&[UiAction::SetBandGain(3, 2.0)]);
        app.shutdown();

        assert_eq!(
            music_files(&dir),
            Vec::<String>::new(),
            "no .fac anywhere, saved or stashed"
        );
        assert_eq!(voice_files(&dir, ""), ["Beta.toml"]);
        assert_eq!(voice_files(&dir, "AutoSave"), ["Beta.toml", "Quiet.toml"]);
        let beta = saved_voice(&dir, "Beta.toml");
        assert_eq!(&beta.eq.gains_db[..2], [6.0, 4.0]);

        // The speakers' Beta is still the factory one, with nothing waiting to be saved.
        let next = started_again(&dir, OUT);
        assert_eq!(next.lane_preset(OUT), Some(("Beta", false)));
        assert!((next.params().effect(Effect::Bass) - 0.6).abs() < 0.02);
    }

    #[test]
    fn save_new_preset_on_the_microphone_files_a_user_voice_preset_and_selects_it() {
        let (mut app, _engine, dir) = editing_the_microphone();
        app.handle(&[UiAction::SetBandGain(0, 6.0), UiAction::SetMasterGain(3.0)]);
        assert!(entry(&app, "Loud").modified);

        app.handle(&[UiAction::SavePresetAs("Mine".into())]);

        let mine = app.state.preset().expect("the new preset is selected");
        assert_eq!(mine.name, "Mine");
        assert!(!mine.factory, "the user's own");
        assert!(!mine.modified, "and saved");
        assert!(!entry(&app, "Loud").modified, "the edits went to Mine");
        assert!(entry(&app, "Loud").factory);
        assert_eq!(app.settings.input_preset, "Mine");
        assert_eq!(
            app.settings.output_preset, "Beta",
            "the speakers' is their own"
        );
        assert_eq!(app.settings.preset_for_device(MIC, IN), Some("Mine"));
        assert_eq!(app.settings.preset_for_device(MIC, OUT), None);
        assert_eq!(
            app.state.notification.as_deref(),
            Some("New preset Mine is saved.")
        );

        let saved = saved_voice(&dir, "Mine.toml");
        assert_eq!(saved.name, "Mine");
        assert_eq!(saved.eq.gains_db[0], 6.0);
        assert_eq!(
            saved.makeup_db, 3.0,
            "the makeup is the voice's output gain"
        );
        // Everything the window has no control for is Loud's, as Loud had it.
        let loud = loud();
        assert_eq!(saved.chain, "podcast");
        assert_eq!(saved.gate, loud.gate);
        assert_eq!(saved.compressor, loud.compressor);
        assert_eq!(saved.deesser, loud.deesser);
        assert_eq!(saved.highpass_hz, loud.highpass_hz);
        assert_eq!(saved.ceiling_db, loud.ceiling_db);
        assert_eq!(voice_files(&dir, "AutoSave"), Vec::<String>::new());
    }

    #[test]
    fn a_user_voice_preset_is_listed_as_the_users_at_the_next_start() {
        let (mut app, _engine, dir) = editing_the_microphone();
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".into())]);
        app.shutdown();

        let mut settings = saved_settings(IN);
        settings.input_preset = "Mine".to_owned();
        let mut store =
            PresetStore::with_dirs(vec![dir.path().join("factory")], dir.path().join("user"));
        store.rescan();
        let next = App::start_for_tests(settings, store, voices(&dir), &FakeEngine::new());
        assert_eq!(next.lane_preset(IN), Some(("Mine", false)));
        assert!(!entry(&next, "Mine").factory);
        assert!(entry(&next, "Loud").factory);
        assert!(next.lane_has_preset(IN, "Mine"));
        assert!(!next.lane_has_preset(OUT, "Mine"));
        assert_eq!(next.input_params().bands().1[0], 6.0);
        assert_eq!(next.input_chain(), "podcast");
    }

    #[test]
    fn overwriting_a_user_voice_preset_saves_the_edits_over_it_and_keeps_the_last_version() {
        let (mut app, _engine, dir) = editing_the_microphone();
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".into())]);
        let listed = app.state.presets.len();
        app.handle(&[UiAction::SetBandGain(0, -4.0)]);
        assert!(entry(&app, "Mine").modified);

        app.handle(&[UiAction::SavePreset]);

        assert!(!entry(&app, "Mine").modified);
        assert_eq!(
            app.state.presets.len(),
            listed,
            "the same preset, not a new one"
        );
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Mine"));
        assert_eq!(saved_voice(&dir, "Mine.toml").eq.gains_db[0], -4.0);
        let backup = InputPreset::load(&dir.path().join("user/Input/Mine.toml.bak"))
            .expect("the version it replaced");
        assert_eq!(backup.eq.gains_db[0], 6.0);
    }

    #[test]
    fn a_voice_preset_saved_with_the_equalizer_off_comes_back_off() {
        let (mut app, engine, dir) = editing_the_microphone();
        app.handle(&[UiAction::SetEqEnabled(false)]);
        assert!(entry(&app, "Loud").modified, "the switch is an edit");
        app.handle(&[UiAction::SavePresetAs("Dry".into())]);
        assert!(!saved_voice(&dir, "Dry.toml").eq.enabled);

        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);
        assert!(app.state.eq_on);
        assert!(engine.input_params().expect("published").eq_on);
        app.handle(&[UiAction::SelectPreset(at(&app, "Dry"))]);
        assert!(!app.state.eq_on);
        assert!(!engine.input_params().expect("published").eq_on);
    }

    #[test]
    fn switching_voice_presets_stashes_the_edits_and_brings_them_back_marked() {
        let (mut app, engine, dir) = editing_the_microphone();
        app.handle(&[UiAction::SetBandGain(4, 5.0)]);
        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);

        assert_eq!(voice_files(&dir, "AutoSave"), ["Loud.toml"]);
        assert!(entry(&app, "Loud").modified, "the list still says so");
        assert!(!entry(&app, "Quiet").modified);
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));

        app.handle(&[UiAction::SelectPreset(at(&app, "Loud"))]);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));
        assert_eq!(app.state.eq_bands[4].boost_db, 5.0);
        assert_eq!(engine.input_params().expect("published").bands().1[4], 5.0);
        assert_eq!(
            voice_files(&dir, ""),
            Vec::<String>::new(),
            "a stash is not a save"
        );
    }

    #[test]
    fn undo_on_the_microphone_drops_the_stash_and_loads_the_voice_as_saved() {
        let (mut app, engine, dir) = editing_the_microphone();
        let saved_band = app.state.eq_bands[4].boost_db;
        app.handle(&[UiAction::SetBandGain(4, 5.0), UiAction::SetMasterGain(12.0)]);
        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);
        app.handle(&[UiAction::SelectPreset(at(&app, "Loud"))]);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));

        app.handle(&[UiAction::UndoPresetChanges]);

        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));
        assert_eq!(voice_files(&dir, "AutoSave"), Vec::<String>::new());
        assert_eq!(app.state.eq_bands[4].boost_db, saved_band);
        assert_eq!(app.state.master_gain_db, 9.0);
        let published = engine.input_params().expect("published");
        assert_eq!(published.makeup_db, 9.0);
        assert_eq!(published.bands().1[4], saved_band);
    }

    #[test]
    fn deleting_a_user_voice_preset_removes_its_file_and_a_shipped_voice_refuses() {
        let (mut app, _engine, dir) = editing_the_microphone();
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".into())]);
        assert_eq!(voice_files(&dir, ""), ["Mine.toml"]);

        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(voice_files(&dir, ""), Vec::<String>::new());
        assert_eq!(names(&app), ["Loud", "Quiet"]);
        assert!(
            app.state.preset().is_some(),
            "the selection moved to a listed voice"
        );
        assert_eq!(
            app.state.notification.as_deref(),
            Some("Preset Mine is deleted.")
        );

        app.handle(&[UiAction::SelectPreset(at(&app, "Loud"))]);
        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(names(&app), ["Loud", "Quiet"]);
        assert!(dir.path().join("voice-factory/Loud.toml").is_file());
        assert_eq!(
            app.state.notification.as_deref(),
            Some("Factory presets cannot be deleted")
        );
    }

    #[test]
    fn renaming_a_user_voice_preset_moves_its_file_and_what_named_it() {
        let (mut app, _engine, dir) = editing_the_microphone();
        // A speaker that remembers a `.fac` of the same name: another lane's name, left alone.
        app.settings
            .remember_device_preset(SPEAKERS, "Speakers", "Mine", "", OUT);
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".into())]);
        assert_eq!(app.settings.preset_for_device(MIC, IN), Some("Mine"));

        app.rename_preset("Yours");

        assert_eq!(voice_files(&dir, ""), ["Yours.toml"]);
        assert_eq!(saved_voice(&dir, "Yours.toml").name, "Yours");
        assert_eq!(saved_voice(&dir, "Yours.toml").eq.gains_db[0], 6.0);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Yours"));
        assert!(!app.state.preset().is_some_and(|p| p.modified));
        assert_eq!(app.settings.input_preset, "Yours");
        assert_eq!(app.settings.output_preset, "Beta");
        assert_eq!(app.settings.preset_for_device(MIC, IN), Some("Yours"));
        assert_eq!(app.settings.preset_for_device(SPEAKERS, OUT), Some("Mine"));
        assert_eq!(
            app.loaded_voice.as_ref().map(|p| p.name.as_str()),
            Some("Yours")
        );
        assert!(music_files(&dir).is_empty());

        // A shipped voice refuses, as a shipped `.fac` does.
        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);
        app.rename_preset("Hushed");
        assert_eq!(names(&app), ["Loud", "Quiet", "Yours"]);
        assert_eq!(
            app.state.notification.as_deref(),
            Some("Factory presets cannot be renamed")
        );
    }

    #[test]
    fn importing_takes_the_edit_directions_kind_of_file_and_leaves_the_other() {
        let (mut app, _engine, dir) = editing_the_microphone();
        let incoming = dir.path().join("incoming");
        std::fs::create_dir_all(&incoming).unwrap();
        let podcast = InputPreset {
            name: "Podcast Mic".to_owned(),
            ..InputPreset::default()
        };
        podcast.save(&incoming.join("Podcast Mic.toml")).unwrap();
        // Taken, case-insensitively, by the shipped Quiet.
        podcast.save(&incoming.join("quiet.toml")).unwrap();
        let rock = Preset {
            name: "Rock".to_owned(),
            ..Preset::default()
        };
        crossfx_preset::save(&rock, &incoming.join("Rock.fac")).unwrap();

        let mut state = ImportState {
            lane: IN,
            folder: Some(incoming.clone()),
            ..ImportState::default()
        };
        app.handle_import(&PresetsAction::Import, &mut state);
        let summary = state.summary.clone().expect("import ran");
        assert_eq!(summary.imported, ["Podcast Mic"]);
        assert_eq!(summary.skipped, ["quiet"]);
        assert_eq!(voice_files(&dir, ""), ["Podcast Mic.toml"]);
        assert!(music_files(&dir).is_empty(), "the .fac is the speakers'");
        assert!(!entry(&app, "Podcast Mic").factory);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Loud"));

        // On the speakers the same folder gives the `.fac` and leaves the voices alone.
        app.handle(&[UiAction::SetEditDirection(OUT)]);
        let mut state = ImportState {
            folder: Some(incoming),
            ..ImportState::default()
        };
        app.handle_import(&PresetsAction::Import, &mut state);
        assert_eq!(state.summary.expect("import ran").imported, ["Rock"]);
        assert_eq!(music_files(&dir), ["Rock.fac"]);
        assert_eq!(voice_files(&dir, ""), ["Podcast Mic.toml"]);
    }

    #[test]
    fn exporting_on_the_microphone_writes_voice_files_as_last_saved() {
        let (mut app, _engine, dir) = editing_the_microphone();
        app.export_dir = dir.path().join("export");
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".into())]);
        // An edit, stashed by the switch away: not what "Mine" says until it is saved.
        app.handle(&[UiAction::SetBandGain(0, 2.0)]);
        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);
        assert!(entry(&app, "Mine").modified);

        let mut state = ExportState {
            lane: IN,
            presets: app.state.presets.iter().map(|p| p.name.clone()).collect(),
            selected: [at(&app, "Loud"), at(&app, "Mine")].into_iter().collect(),
            ..ExportState::default()
        };
        app.handle_export(&PresetsAction::Export, &mut state);
        assert_eq!(state.finished, Some(true));

        let exported = |file: &str| {
            InputPreset::load(&dir.path().join("export").join(file)).expect("a voice preset")
        };
        assert_eq!(exported("Mine.toml").eq.gains_db[0], 6.0, "as saved");
        assert_eq!(exported("Loud.toml").makeup_db, 9.0);
        assert!(!dir.path().join("export/Mine.fac").exists());

        // A second export asks about exactly the voice files that are there.
        let mut again = ExportState {
            lane: IN,
            presets: state.presets.clone(),
            selected: state.selected.clone(),
            ..ExportState::default()
        };
        app.handle_export(&PresetsAction::Export, &mut again);
        assert_eq!(again.collisions, ["Loud", "Mine"]);
    }

    #[test]
    fn a_quit_files_each_lanes_edits_in_its_own_store_and_a_restart_brings_both_back() {
        let (mut app, _engine, dir) = started_with(saved_settings(OUT));
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        app.handle(&[UiAction::SetEditDirection(IN)]);
        app.handle(&[UiAction::SetBandGain(0, 6.0), UiAction::SetMasterGain(2.0)]);
        app.handle(&[UiAction::SetEditDirection(OUT)]);

        app.shutdown();

        assert_eq!(music_autosaves(&dir), ["Beta.fac"]);
        assert_eq!(voice_files(&dir, "AutoSave"), ["Loud.toml"]);
        let stashed = saved_voice(&dir, "AutoSave/Loud.toml");
        assert_eq!(stashed.eq.gains_db[0], 6.0);
        assert_eq!(stashed.makeup_db, 2.0);
        assert_eq!(stashed.chain, "podcast", "the rest is Loud's");

        for edit in [OUT, IN] {
            let next = started_again(&dir, edit);
            assert_eq!(
                next.lane_preset(OUT),
                Some(("Beta", true)),
                "editing {edit:?}"
            );
            assert_eq!(
                next.lane_preset(IN),
                Some(("Loud", true)),
                "editing {edit:?}"
            );
            assert_eq!(next.input_params().makeup_db, 2.0);
            assert_eq!(next.input_params().bands().1[0], 6.0);
            assert!((next.params().effect(Effect::Bass) - 0.7).abs() < 0.01);
        }
    }

    #[test]
    fn a_microphone_brings_back_the_voice_preset_it_was_last_used_with() {
        const HEADSET: &str = "alsa_input.headset";
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        let mut devices = two_lane_devices();
        devices.push(device(HEADSET, IN, false));
        engine.feed(AudioToUi::Devices(devices));
        app.poll_audio();
        let index = |app: &App, name: &str| {
            app.state
                .devices
                .iter()
                .position(|d| d.name == name)
                .expect("listed")
        };

        app.handle(&[UiAction::SelectInput(index(&app, MIC))]);
        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);
        // The first time, the headset leaves the preset alone; then it is given its own.
        app.handle(&[UiAction::SelectInput(index(&app, HEADSET))]);
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
        app.handle(&[UiAction::SelectPreset(at(&app, "Loud"))]);

        app.handle(&[UiAction::SelectInput(index(&app, MIC))]);
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
        app.handle(&[UiAction::SelectInput(index(&app, HEADSET))]);
        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));

        assert_eq!(app.settings.preset_for_device(MIC, IN), Some("Quiet"));
        assert_eq!(app.settings.preset_for_device(HEADSET, IN), Some("Loud"));
        assert_eq!(app.settings.preset_for_device(MIC, OUT), None);
        assert_eq!(
            app.lane_preset(OUT),
            Some(("Beta", false)),
            "the speakers kept theirs"
        );
    }

    #[test]
    fn the_makeup_is_part_of_a_voice_preset_and_the_speakers_master_gain_is_not_part_of_a_fac() {
        let (mut app, _engine, _dir) = editing_the_microphone();
        app.handle(&[UiAction::SetMasterGain(3.0)]);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));

        app.handle(&[
            UiAction::SetEditDirection(OUT),
            UiAction::SetMasterGain(1.0),
        ]);
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(app.settings.master_gain, 1.0, "a setting over every .fac");
    }

    #[test]
    fn a_pinned_noise_suppression_level_is_never_written_into_a_saved_voice_preset() {
        let (mut app, engine, dir) = editing_the_microphone();
        app.set_noise_suppression(NoiseSuppressionOverride::Strong);
        assert!(engine.input_params().expect("published").rnnoise);
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".into())]);

        let saved = saved_voice(&dir, "Mine.toml");
        assert!(saved.denoise.is_none(), "Loud has no denoiser of its own");
        assert!(!saved.rnnoise);
    }

    #[test]
    fn the_output_device_preference_lists_the_speakers_devices_with_the_speakers_presets() {
        // A microphone remembers its voice preset in the same list, but it is neither an output
        // device nor something a `.fac` can be given.
        let (mut app, _engine, _dir) = started_with(saved_settings(IN));
        let remember = |app: &mut App, node: &str, preset: &str, direction| {
            app.settings
                .remember_device_preset(node, node, preset, "", direction);
        };
        remember(&mut app, MIC, "Quiet", IN);
        remember(&mut app, SPEAKERS, "Alpha", OUT);
        remember(&mut app, HEADPHONES, "Beta", OUT);

        let mut pane = app.settings_state();
        let ids = |pane: &SettingsState| -> Vec<String> {
            pane.devices.iter().map(|d| d.id.clone()).collect()
        };
        assert_eq!(ids(&pane), [SPEAKERS, HEADPHONES]);
        assert_eq!(
            pane.presets,
            ["Alpha", "Beta"],
            "the .fac list, on the microphone too"
        );
        assert_eq!(pane.devices[1].preset, Some(1));

        app.handle_settings(
            &SettingsAction::SetDevicePreset {
                direction: OUT,
                device: 0,
                preset: "Beta".to_owned(),
            },
            &mut pane,
        );
        assert_eq!(app.settings.preset_for_device(SPEAKERS, OUT), Some("Beta"));
        assert_eq!(app.settings.preset_for_device(MIC, IN), Some("Quiet"));
        assert_eq!(pane.devices[0].preset, Some(1), "the row follows");

        app.handle_settings(&SettingsAction::MoveDeviceUp(0), &mut pane);
        assert_eq!(
            ids(&pane),
            [SPEAKERS, HEADPHONES],
            "nothing above the first row"
        );
        app.handle_settings(&SettingsAction::MoveDeviceDown(0), &mut pane);
        assert_eq!(ids(&pane), [HEADPHONES, SPEAKERS]);
        let order: Vec<&str> = app
            .settings
            .device_configs
            .iter()
            .map(|c| c.device_id.as_str())
            .collect();
        assert_eq!(
            order,
            [MIC, HEADPHONES, SPEAKERS],
            "the microphone stays put"
        );
        assert_eq!(pane.settings.device_configs, app.settings.device_configs);

        app.handle_settings(&SettingsAction::RemoveDevice(1), &mut pane);
        assert_eq!(ids(&pane), [HEADPHONES]);
        assert_eq!(app.settings.preset_for_device(SPEAKERS, OUT), None);
        assert_eq!(app.settings.preset_for_device(MIC, IN), Some("Quiet"));
    }

    #[test]
    fn forget_device_drops_a_device_that_is_gone_and_refuses_one_that_is_there() {
        // 0.4.0 audit #34: `--forget-device` and D-Bus `ForgetDevice` do what the ✕ beside a row
        // of the priority list does, for a device that is not connected.
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        assert!(matches!(
            app.forget_device(SPEAKERS),
            Err(ForgetRefusal::NotListedYet { .. })
        ));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        // A dock that was plugged in once, with a sink and a source under one description.
        let dock = |app: &mut App| {
            app.settings
                .remember_device_preset("alsa_output.dock", "USB Dock", "Alpha", "", OUT);
            app.settings
                .remember_device_preset("alsa_input.dock", "USB Dock", "Loud", "", IN);
        };
        dock(&mut app);
        let known = app.settings.device_configs.len();

        let refused = app.forget_device(SPEAKERS).expect_err("connected");
        assert!(matches!(refused, ForgetRefusal::Connected { .. }));
        assert!(refused.to_string().contains("unplug it first"), "{refused}");
        assert!(matches!(
            app.forget_device("Nothing Like It"),
            Err(ForgetRefusal::Unknown { .. })
        ));
        assert_eq!(
            app.settings.device_configs.len(),
            known,
            "a refusal forgets nothing"
        );

        // By `node.name`: that entry alone.
        assert_eq!(
            app.forget_device("alsa_output.dock"),
            Ok(vec!["USB Dock".to_owned()])
        );
        assert_eq!(
            app.settings.preset_for_device("alsa_output.dock", OUT),
            None
        );
        assert_eq!(
            app.settings.preset_for_device("alsa_input.dock", IN),
            Some("Loud")
        );
        // By description: every entry of either lane with it.
        dock(&mut app);
        assert_eq!(
            app.forget_device("USB Dock"),
            Ok(vec!["USB Dock".to_owned(), "USB Dock".to_owned()])
        );
        assert!(
            app.settings
                .device_configs
                .iter()
                .all(|config| !config.device_id.ends_with(".dock"))
        );
        for connected in [SPEAKERS, HEADPHONES, MIC] {
            assert!(
                app.settings
                    .device_configs
                    .iter()
                    .any(|config| config.device_id == connected),
                "{connected} is still ranked"
            );
        }
        // And an open Settings pane shows the list as it is now.
        let pane = app.settings_state();
        assert!(pane.devices.iter().all(|row| row.present));
    }

    #[test]
    fn the_window_hidden_to_the_tray_is_remembered_for_the_next_start() {
        // 0.4.0 audit #35: `run_minimized` was read at start and never written, so "quit with the
        // window in the tray, start in the tray" (`FxController.cpp:911-934`) never happened.
        let (mut app, _engine, _dir) = started_with(saved_settings(OUT));
        assert!(!app.settings_run_minimized());
        app.remember_window_hidden(true);
        assert!(app.settings_run_minimized());
        app.remember_window_hidden(false);
        assert!(!app.settings_run_minimized());
    }

    #[test]
    fn reset_presets_drops_both_lanes_edits_and_the_engine_runs_what_was_saved() {
        let (mut app, engine, dir) = started_with(saved_settings(OUT));
        assert!(
            !app.settings_state().can_reset_presets,
            "nothing to lose yet"
        );
        app.handle(&[UiAction::SetEffect(Effect::Bass, 9.0)]);
        app.handle(&[UiAction::SetEditDirection(IN)]);
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);
        app.handle(&[UiAction::SetMasterGain(5.0)]);
        app.handle(&[UiAction::SetEditDirection(OUT)]);
        assert_eq!(voice_files(&dir, "AutoSave"), ["Loud.toml"]);
        assert_eq!(engine.input_params().expect("published").makeup_db, 5.0);

        let mut pane = app.settings_state();
        assert!(pane.can_reset_presets);
        app.handle_settings(&SettingsAction::ResetPresets, &mut pane);

        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
        assert_eq!(music_autosaves(&dir), Vec::<String>::new());
        assert_eq!(voice_files(&dir, "AutoSave"), Vec::<String>::new());
        assert!((engine.params().expect("published").effect(Effect::Bass) - 0.6).abs() < 0.02);
        assert_eq!(
            engine.input_params().expect("published").makeup_db,
            0.0,
            "the lane off screen runs Quiet as saved at once"
        );
        assert_eq!(app.state.direction, OUT, "the window stayed where it was");
        assert_eq!(app.settings.device_direction, OUT);
        // What it did, where the original's words promised factory presets (0.4.0 audit #21).
        assert_eq!(
            app.state.notification.as_deref(),
            Some("Unsaved preset changes discarded")
        );
        assert!(!app.settings_state().can_reset_presets);

        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert!(!entry(&app, "Loud").modified);
        assert_eq!(app.state.master_gain_db, 0.0);
    }

    #[test]
    fn reset_presets_is_offered_only_while_some_preset_has_unsaved_changes() {
        // 0.4.0 audit #21: the original offers it with any user preset saved, because its reset
        // deletes them; this one keeps them, so with only saved presets it had nothing to do and
        // still said the presets were restored to factory defaults.
        let (mut app, _engine, dir) = started_with(saved_settings(OUT));
        app.handle(&[
            UiAction::SetEffect(Effect::Bass, 9.0),
            UiAction::SavePresetAs("Mine".into()),
        ]);
        assert!(
            dir.path().join("user/Mine.fac").is_file(),
            "a user preset is saved"
        );
        assert!(
            !app.settings_state().can_reset_presets,
            "a saved user preset alone is nothing to reset"
        );
        app.handle(&[UiAction::SetEffect(Effect::Bass, 2.0)]);
        assert!(
            app.settings_state().can_reset_presets,
            "an unsaved change is"
        );

        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::ResetPresets, &mut pane);
        assert!(
            dir.path().join("user/Mine.fac").is_file(),
            "the saved preset is kept"
        );
        assert_eq!(app.lane_preset(OUT), Some(("Mine", false)));
    }

    // ---- the calibration wizard (0.4.0 design §8), through a fake feed -------------------------

    use crate::calibration::{CLEAN_VOICE, Failure};
    use crossfx_ui::dialogs::{CalibrationAction, CalibrationPhase};

    const FIFINE: &str = "fifine Microphone Analogue Stereo";
    const CALIBRATED: &str = "Calibrated — fifine Microphone Analogue Stereo";

    /// A voice store in `dir` holding the voice presets the package ships, as the real one does.
    fn shipped_voices(dir: &tempfile::TempDir) -> InputPresetStore {
        let shipped = InputPreset::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/presets/Input"),
        )
        .expect("the shipped voice presets");
        voice_store_for_tests(
            &shipped,
            &dir.path().join("voice-factory"),
            dir.path().join("user").join("Input"),
        )
    }

    /// A start on the shipped voice presets with the window on `edit`, the speakers on the
    /// headphones, and the microphone lane attached to the fifine and processing — `processing`
    /// says whether it is. Everything the start-up said is already taken.
    fn calibrating_with(
        edit: DeviceDirection,
        processing: bool,
    ) -> (App, FakeEngine, tempfile::TempDir, Instant) {
        let engine = FakeEngine::new();
        let (store, dir) = music_store();
        let mut settings = saved_settings(edit);
        settings.input_preset = CLEAN_VOICE.to_owned();
        let mut app = App::start_for_tests(settings, store, shipped_voices(&dir), &engine);
        engine.feed(AudioToUi::Devices(vec![
            device(SPEAKERS, OUT, true),
            device(HEADPHONES, OUT, false),
            AudioDevice {
                description: FIFINE.to_owned(),
                form_factor: "microphone".to_owned(),
                ..device(MIC, IN, true)
            },
        ]));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        engine.feed(attached(IN, Some(MIC)));
        engine.feed(AudioToUi::Status {
            direction: IN,
            status: status(processing),
        });
        let t0 = Instant::now();
        app.poll_audio_at(t0);
        let _ = engine.take_sent();
        let _ = engine.take_events();
        let _ = app.drain_events();
        (app, engine, dir, t0)
    }

    fn calibrating(edit: DeviceDirection) -> (App, FakeEngine, tempfile::TempDir, Instant) {
        calibrating_with(edit, true)
    }

    /// The input lane's accumulators after `seconds` at `rms_db` RMS with peaks at `peak_db`, at
    /// 48 kHz, their quietest block and the lane's running floor estimator at `floor_db`.
    fn capture(seconds: f32, rms_db: f32, peak_db: f32, floor_db: f32) -> Meters {
        let frames = (seconds * 48_000.0) as u64;
        Meters {
            capture_frames: frames,
            capture_sum_squares: 10_f64.powf(f64::from(rms_db) / 10.0) * frames as f64,
            capture_peak: 10_f32.powf(peak_db / 20.0),
            capture_floor_db: floor_db,
            noise_floor_db: floor_db,
            input_rms_db: rms_db,
            ..Meters::default()
        }
    }

    fn later(t0: Instant, seconds: f32) -> Instant {
        t0 + std::time::Duration::from_secs_f32(seconds)
    }

    /// The meter feed of one run, a reading per phase with the time it is handed over: a −55 dBFS
    /// room (its quietest block at −57), speech at −28 RMS peaking at −8, loud speech that never
    /// clips.
    fn script() -> [(f32, Meters); 4] {
        [
            (3.0, capture(3.0, -55.0, -40.0, -57.0)),
            (8.0, capture(5.0, -28.0, -8.0, -56.0)),
            (10.0, capture(2.0, -16.0, -2.0, -56.0)),
            (10.5, capture(2.0, -16.0, -2.0, -56.0)),
        ]
    }

    /// A second sitting that measures differently at every number the recommendation turns on,
    /// and still lands on Clean Voice: a −50 dBFS room (its quietest block at −52), speech at −22
    /// RMS peaking at −2. The gate comes to −44, the compressor to −28 and the makeup to +8, where
    /// [`script`] gives −49, −34 and +14.
    fn nearer_script() -> [(f32, Meters); 4] {
        [
            (3.0, capture(3.0, -50.0, -38.0, -52.0)),
            (8.0, capture(5.0, -22.0, -2.0, -51.0)),
            (10.0, capture(2.0, -12.0, -1.0, -51.0)),
            (10.5, capture(2.0, -12.0, -1.0, -51.0)),
        ]
    }

    /// Press Start at `t0` and feed the script's first `steps` readings.
    fn run_wizard(app: &mut App, engine: &FakeEngine, t0: Instant, steps: usize) {
        run_wizard_on(app, engine, t0, script(), steps);
    }

    /// Press Start at `t0` and feed the first `steps` readings of `feed`.
    fn run_wizard_on(
        app: &mut App,
        engine: &FakeEngine,
        t0: Instant,
        feed: [(f32, Meters); 4],
        steps: usize,
    ) {
        app.calibration_action_at(CalibrationAction::Start, t0);
        // The lane is processing already: the silence starts at the next look.
        app.poll_audio_at(t0);
        for (seconds, meters) in feed.into_iter().take(steps) {
            engine.set_meters(IN, meters);
            app.poll_audio_at(later(t0, seconds));
        }
    }

    /// The numbers of the input chain that a calibration sets: high-pass, gate, compressor
    /// threshold and ratio, makeup and ceiling.
    fn calibrated_numbers(params: &InputDspParams) -> (f32, f32, f32, f32, f32, f32) {
        (
            params.highpass_hz,
            params.gate_threshold_db,
            params.compressor_threshold_db,
            params.compressor_ratio,
            params.makeup_db,
            params.ceiling_db,
        )
    }

    /// The `KeepInputAwake` requests among `sent`, in order.
    fn awake_requests(sent: &[UiToAudio]) -> Vec<bool> {
        sent.iter()
            .filter_map(|message| match message {
                UiToAudio::KeepInputAwake(awake) => Some(*awake),
                _ => None,
            })
            .collect()
    }

    fn phase(app: &App, now: Instant) -> Option<CalibrationPhase> {
        app.calibration_view_at(now).map(|view| view.phase)
    }

    /// A start with the microphone's lane on, the window up in the Pro view on the speakers.
    fn with_the_window_up() -> (App, FakeEngine, tempfile::TempDir) {
        let mut settings = saved_settings(OUT);
        settings.view = ViewMode::Pro;
        let (mut app, engine, dir) = started_with(settings);
        app.set_window_shown(true);
        (app, engine, dir)
    }

    const NONE: [bool; 0] = [];

    #[test]
    fn the_microphone_meters_hold_the_microphone_while_they_are_in_sight() {
        let (mut app, engine, _dir) = with_the_window_up();
        assert_eq!(
            awake_requests(&engine.take_sent()),
            NONE,
            "the speakers' face shows no microphone meters"
        );

        app.handle(&[UiAction::SetEditDirection(IN)]);
        assert_eq!(awake_requests(&engine.take_sent()), [true]);
        app.poll_audio();
        app.handle(&[]);
        assert_eq!(awake_requests(&engine.take_sent()), NONE, "said once");

        app.handle(&[UiAction::SetEditDirection(OUT)]);
        assert_eq!(awake_requests(&engine.take_sent()), [false]);

        // Back on the microphone, and the window goes to the tray: nothing is in sight.
        app.handle(&[UiAction::SetEditDirection(IN)]);
        app.set_window_shown(false);
        assert_eq!(awake_requests(&engine.take_sent()), [true, false]);
        app.set_window_shown(true);
        assert_eq!(awake_requests(&engine.take_sent()), [true]);
        // Nor behind a minimised one.
        app.set_window_minimised(true);
        assert_eq!(awake_requests(&engine.take_sent()), [false]);
        app.set_window_minimised(false);
        assert_eq!(awake_requests(&engine.take_sent()), [true]);
        assert!(
            !app.settings_run_minimized(),
            "the next start has its window"
        );
    }

    #[test]
    fn the_lite_view_the_power_off_and_a_microphone_switched_off_hold_nothing() {
        let (mut app, engine, _dir) = with_the_window_up();
        app.handle(&[UiAction::SetEditDirection(IN)]);
        let _ = engine.take_sent();

        // The Lite view has no readout strip.
        app.handle(&[UiAction::ToggleView]);
        assert_eq!(awake_requests(&engine.take_sent()), [false]);
        app.handle(&[UiAction::ToggleView]);
        assert_eq!(awake_requests(&engine.take_sent()), [true]);

        // CrossFX off is CrossFX out of the path, microphone and all.
        app.handle(&[UiAction::TogglePower]);
        assert_eq!(awake_requests(&engine.take_sent()), [false]);
        app.handle(&[UiAction::TogglePower]);
        assert_eq!(awake_requests(&engine.take_sent()), [true]);

        // A lane that is off has no microphone to hold.
        app.handle(&[UiAction::DetachInput]);
        assert_eq!(awake_requests(&engine.take_sent()), [false]);
    }

    #[test]
    fn the_wizard_and_the_meters_share_one_hold_on_the_microphone() {
        let (mut app, engine, _dir, t0) = calibrating(IN);
        if app.state.view != ViewMode::Pro {
            app.handle(&[UiAction::ToggleView]);
        }
        app.set_window_shown(true);
        assert_eq!(
            awake_requests(&engine.take_sent()),
            [true],
            "the meters took it"
        );

        // The wizard's run starts and ends inside the meters' hold: nothing more is said.
        assert!(app.open_calibration());
        app.calibration_action_at(CalibrationAction::Start, t0);
        app.calibration_action_at(CalibrationAction::Cancel, t0);
        assert_eq!(awake_requests(&engine.take_sent()), NONE);

        // Inside the wizard's hold, the meters leaving says nothing either; the wizard's end does.
        assert!(app.open_calibration());
        app.calibration_action_at(CalibrationAction::Start, t0);
        app.set_window_shown(false);
        assert_eq!(awake_requests(&engine.take_sent()), NONE);
        app.cancel_calibration();
        assert_eq!(awake_requests(&engine.take_sent()), [false]);
    }

    #[test]
    fn capture_wizard_requests_its_own_measurement_signal_not_meter_keep_awake() {
        let (mut app, engine, _dir, t0) = calibrating(IN);
        app.apo_microphone = Some(crossfx_core::apo::ApoMicrophoneSnapshot {
            path: "apo".to_owned(),
            state: "engaged".to_owned(),
            raw_supported: Some(true),
            ..crossfx_core::apo::ApoMicrophoneSnapshot::default()
        });
        if app.state.view != ViewMode::Pro {
            app.handle(&[UiAction::ToggleView]);
        }
        app.set_window_shown(true);
        let sent = engine.take_sent();
        assert_eq!(awake_requests(&sent), [true], "the meters hold the input");
        assert!(
            !sent
                .iter()
                .any(|message| matches!(message, UiToAudio::CaptureMeasurement(_))),
            "viewing the meters never asks for the capture measurement stream"
        );

        assert!(app.open_calibration());
        app.calibration_action_at(CalibrationAction::Start, t0);
        let sent = engine.take_sent();
        assert!(
            sent.contains(&UiToAudio::CaptureMeasurement(true)),
            "the wizard asks for the capture-only stream separately: {sent:?}"
        );
        assert_eq!(
            awake_requests(&sent),
            NONE,
            "the meters already hold KeepInputAwake"
        );
        app.calibration_action_at(CalibrationAction::Cancel, t0);
        let sent = engine.take_sent();
        assert!(
            sent.contains(&UiToAudio::CaptureMeasurement(false)),
            "cancelling closes the capture-only stream: {sent:?}"
        );
        assert_eq!(
            awake_requests(&sent),
            NONE,
            "the meters are still in sight, so KeepInputAwake stays held"
        );
    }

    /// The live meters of the effect inside Windows show the processed microphone: the wizard
    /// begins only on a stream of CrossFX's own.
    #[test]
    fn the_wizard_does_not_measure_the_live_meters_of_the_capture_effect() {
        let (mut app, _engine, _dir, _) = calibrating(IN);
        let heard = Meters::default();
        assert!(app.state.input_active);
        assert!(app.calibration_lane(&heard, false).processing);
        app.apo_microphone = Some(crossfx_core::apo::ApoMicrophoneSnapshot {
            path: "apo".to_owned(),
            state: "engaged".to_owned(),
            ..crossfx_core::apo::ApoMicrophoneSnapshot::default()
        });
        assert!(!app.calibration_lane(&heard, false).processing);
        for raw in [true, false] {
            app.receive(AudioToUi::Status {
                direction: IN,
                status: crossfx_core::AudioStatus {
                    capture_raw: Some(raw),
                    ..status(true)
                },
            });
            assert!(app.calibration_lane(&heard, false).processing);
        }
    }

    #[test]
    fn a_run_holds_the_microphone_resets_the_input_lane_on_each_phase_and_lets_go_after_the_last() {
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        assert!(app.open_calibration());
        let intro = app.calibration_view_at(t0).expect("open");
        assert_eq!(intro.phase, CalibrationPhase::Intro);
        assert_eq!(intro.device, FIFINE);
        assert!(
            intro.can_start(),
            "a microphone is attached, so Start is live"
        );
        assert!(
            engine.take_sent().is_empty(),
            "opening asks nothing of the engine"
        );

        app.calibration_action_at(CalibrationAction::Start, t0);
        assert_eq!(engine.take_sent(), [UiToAudio::KeepInputAwake(true)]);
        assert!(app.calibration_is_live());

        let mut steps = script().into_iter();
        app.poll_audio_at(t0);
        assert_eq!(phase(&app, t0), Some(CalibrationPhase::Silence));
        for expected in [
            CalibrationPhase::Speech,
            CalibrationPhase::Loud,
            CalibrationPhase::Analysing,
            CalibrationPhase::Result,
        ] {
            let (seconds, meters) = steps.next().expect("a step");
            engine.set_meters(IN, meters);
            app.poll_audio_at(later(t0, seconds));
            assert_eq!(phase(&app, later(t0, seconds)), Some(expected));
        }
        assert_eq!(
            engine.take_events(),
            [(IN, DspEvent::ResetCaptureStats); 3],
            "one reset on entry to each timed phase, all on the microphone's lane"
        );
        assert_eq!(awake_requests(&engine.take_sent()), [false]);
        assert!(!app.calibration_is_live());

        let view = app.calibration_view_at(later(t0, 11.0)).expect("open");
        let result = view.result.as_ref().expect("the result");
        assert_eq!(result.preset, CLEAN_VOICE);
        assert!((result.floor_db + 57.0).abs() < 0.01, "{result:?}");
        assert!((result.speech_rms_db + 28.0).abs() < 0.01, "{result:?}");
        assert_eq!(
            result.lines,
            [
                "High-pass 80 Hz",
                "Gate −49 dB",
                "Compressor −34 dB, ratio 3:1",
                "Makeup gain +14 dB",
                "Ceiling −3 dB",
                "Noise suppression: Mild",
            ]
        );
        assert!(view.can_apply());
        assert!(
            app.settings().calibration.is_none(),
            "nothing is kept until Apply"
        );
    }

    #[test]
    fn apply_writes_the_calibrated_voice_preset_and_selects_it_on_the_microphone_lane() {
        let (mut app, engine, dir, t0) = calibrating(OUT);
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 4);
        let _ = engine.take_sent();
        let _ = app.drain_events();

        app.calibration_action_at(CalibrationAction::Apply, later(t0, 12.0));
        assert!(!app.calibration_open(), "Apply closes the wizard");
        assert_eq!(voice_files(&dir, ""), [format!("{CALIBRATED}.toml")]);

        // Selected on the microphone, with the window left on the speakers and their preset.
        assert_eq!(app.lane_preset(IN), Some((CALIBRATED, false)));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(app.state.direction, OUT);
        assert_eq!(app.settings.input_preset, CALIBRATED);

        // The microphone chain runs it now.
        let params = engine.input_params().expect("published");
        assert_eq!(
            calibrated_numbers(&params),
            (80.0, -49.0, -34.0, 3.0, 14.0, -3.0)
        );
        assert_eq!(params.denoise_level, DenoiseLevel::Light);
        assert!(params.gate_on && params.compressor_on);

        // The file is Clean Voice with the numbers written over it.
        let written = app.voice_presets.load_saved(CALIBRATED).expect("on disk");
        let clean = app.voice_presets.load_saved(CLEAN_VOICE).expect("shipped");
        assert_eq!(written.eq, clean.eq);
        assert!(written.vad_gate, "the suppression is on");
        // Eight under Clean Voice's, as the makeup is eight over its +6.
        assert_eq!(
            written.deesser.as_ref().map(|deesser| deesser.threshold_db),
            Some(-30.0)
        );
        assert!(
            written.description.contains(FIFINE),
            "{}",
            written.description
        );

        // The record, the microphone's memory, the stream and the notice.
        let record = app.settings().calibration.clone().expect("recorded");
        assert_eq!(
            (record.preset.as_str(), record.device.as_str()),
            (CALIBRATED, MIC)
        );
        assert!((record.noise_floor_db + 57.0).abs() < 0.01, "{record:?}");
        assert!((record.speech_peak_db + 8.0).abs() < 0.01, "{record:?}");
        assert_eq!(record.clipped_ratio, 0.0);
        assert!(record.unix_time > 1_700_000_000);
        assert!(
            app.settings()
                .device_configs
                .iter()
                .any(|config| config.device_id == MIC
                    && config.direction == IN
                    && config.preset == CALIBRATED),
            "the fifine brings its calibrated preset back"
        );
        let events = app.drain_events();
        assert!(
            events.contains(&AppEvent::PresetChanged {
                direction: IN,
                name: Some(CALIBRATED.to_owned()),
                modified: false,
            }),
            "{events:?}"
        );
        assert!(events.contains(&AppEvent::Calibrated(record)), "{events:?}");
        assert!(app.unsaid_changes().is_empty());
        assert_eq!(
            app.state.notification.as_deref(),
            Some(format!("New preset {CALIBRATED} is saved.").as_str())
        );
        assert!(
            awake_requests(&engine.take_sent()).is_empty(),
            "the microphone was already let go"
        );
    }

    #[test]
    fn calibrating_the_same_microphone_again_overwrites_its_preset_and_keeps_a_backup() {
        let (mut app, engine, dir, t0) = calibrating(IN);
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 4);
        app.calibration_action_at(CalibrationAction::Apply, later(t0, 12.0));
        assert_eq!(app.state.master_gain_db, 14.0, "the first sitting's makeup");

        // Nearer the microphone in a noisier room: every number the wizard sets moves.
        let t1 = later(t0, 20.0);
        assert!(app.open_calibration());
        run_wizard_on(&mut app, &engine, t1, nearer_script(), 4);
        let view = app.calibration_view_at(later(t1, 11.0)).expect("open");
        assert_eq!(
            view.result.as_ref().map(|result| result.preset.as_str()),
            Some(CLEAN_VOICE),
            "the same shipped preset under it, so only the measured numbers differ"
        );
        app.calibration_action_at(CalibrationAction::Apply, later(t1, 12.0));

        // One preset, listed once, still selected, and said to be overwritten.
        assert_eq!(voice_files(&dir, ""), [format!("{CALIBRATED}.toml")]);
        assert_eq!(
            app.state
                .presets
                .iter()
                .filter(|p| p.name == CALIBRATED)
                .count(),
            1
        );
        assert_eq!(
            app.state.preset().map(|p| p.name.as_str()),
            Some(CALIBRATED)
        );
        assert_eq!(
            app.state.notification.as_deref(),
            Some(format!("Changes to preset {CALIBRATED} are saved.").as_str())
        );

        // The microphone chain runs the second sitting's numbers, and the window, which is on
        // the microphone, shows its makeup as the output gain.
        let params = engine.input_params().expect("published");
        assert_eq!(
            calibrated_numbers(&params),
            (80.0, -44.0, -28.0, 3.0, 8.0, -3.0)
        );
        assert_eq!(params.denoise_level, DenoiseLevel::Light);
        assert_eq!(app.state.master_gain_db, 8.0);
        // Gate, compressor threshold and makeup as a preset file has them.
        let on_disk = |preset: &InputPreset| {
            (
                preset.gate.as_ref().map(|gate| gate.threshold_db),
                preset.compressor.as_ref().map(|comp| comp.threshold_db),
                preset.makeup_db,
            )
        };
        let written = saved_voice(&dir, &format!("{CALIBRATED}.toml"));
        assert_eq!(on_disk(&written), (Some(-44.0), Some(-28.0), 8.0));
        let record = app.settings().calibration.clone().expect("recorded");
        assert!((record.noise_floor_db + 52.0).abs() < 0.01, "{record:?}");
        assert!((record.speech_rms_db + 22.0).abs() < 0.01, "{record:?}");

        // The first sitting's preset is kept beside it, as any overwrite of a user preset is
        // (design §8).
        let backup = saved_voice(&dir, &format!("{CALIBRATED}.toml.bak"));
        assert_eq!(backup.name, CALIBRATED);
        assert_eq!(on_disk(&backup), (Some(-49.0), Some(-34.0), 14.0));
    }

    #[test]
    fn apply_keeps_unsaved_edits_to_the_voice_preset_it_replaces() {
        let (mut app, engine, dir, t0) = calibrating(IN);
        app.handle(&[UiAction::SetMasterGain(3.0)]);
        assert!(app.state.preset().is_some_and(|p| p.modified));
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 4);
        app.calibration_action_at(CalibrationAction::Apply, later(t0, 12.0));
        assert_eq!(
            voice_files(&dir, "AutoSave"),
            [format!("{CLEAN_VOICE}.toml")],
            "stashed on the way out, as any preset switch does"
        );
    }

    #[test]
    fn cancel_or_close_at_every_phase_leaves_the_microphone_released() {
        for steps in 0..=5 {
            let (mut app, engine, _dir, t0) = calibrating(OUT);
            app.open_calibration();
            if steps > 0 {
                run_wizard(&mut app, &engine, t0, steps - 1);
            }
            let shown = phase(&app, later(t0, 11.0)).expect("open");
            let action = if shown == CalibrationPhase::Result {
                CalibrationAction::Close
            } else {
                CalibrationAction::Cancel
            };
            app.calibration_action_at(action, later(t0, 11.0));
            assert!(!app.calibration_open(), "{shown:?}");
            let requests = awake_requests(&engine.take_sent());
            let held = requests.iter().filter(|awake| **awake).count();
            let released = requests.iter().filter(|awake| !**awake).count();
            assert_eq!(held, usize::from(steps > 0), "{shown:?}: {requests:?}");
            assert_eq!(held, released, "{shown:?}: {requests:?}");
            assert_eq!(
                requests.last(),
                (steps > 0).then_some(&false).as_ref().copied()
            );
            assert!(app.settings().calibration.is_none());
        }
    }

    #[test]
    fn a_microphone_that_goes_in_the_middle_of_a_run_fails_it_and_lets_it_go() {
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 1);
        assert_eq!(phase(&app, later(t0, 3.0)), Some(CalibrationPhase::Speech));
        engine.feed(attached(IN, None));
        app.poll_audio_at(later(t0, 4.0));

        let view = app.calibration_view_at(later(t0, 4.0)).expect("open");
        assert_eq!(view.phase, CalibrationPhase::Failed);
        assert_eq!(view.failure, Failure::MicrophoneChanged.text());
        assert!(!view.can_start(), "no microphone to retry on");
        assert_eq!(awake_requests(&engine.take_sent()), [true, false]);

        // It comes back: Retry measures it again.
        engine.feed(attached(IN, Some(MIC)));
        app.poll_audio_at(later(t0, 5.0));
        assert!(
            app.calibration_view_at(later(t0, 5.0))
                .expect("open")
                .can_start()
        );
        app.calibration_action_at(CalibrationAction::Retry, later(t0, 5.0));
        assert_eq!(awake_requests(&engine.take_sent()), [true]);
    }

    #[test]
    fn a_lane_that_never_starts_fails_after_five_seconds_and_lets_the_microphone_go() {
        let (mut app, engine, _dir, t0) = calibrating_with(OUT, false);
        app.open_calibration();
        app.calibration_action_at(CalibrationAction::Start, t0);
        app.poll_audio_at(later(t0, 4.9));
        assert_eq!(
            phase(&app, later(t0, 4.9)),
            Some(CalibrationPhase::Silence),
            "the silence page, waiting for the lane"
        );
        assert!(engine.take_events().is_empty(), "nothing is measured yet");
        app.poll_audio_at(later(t0, 5.0));
        let view = app.calibration_view_at(later(t0, 5.0)).expect("open");
        assert_eq!(view.phase, CalibrationPhase::Failed);
        assert_eq!(
            view.failure,
            "The microphone sent no sound within 5 seconds."
        );
        assert_eq!(awake_requests(&engine.take_sent()), [true, false]);
    }

    #[test]
    fn the_window_going_or_the_application_quitting_mid_run_lets_the_microphone_go() {
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 1);
        app.cancel_calibration();
        assert_eq!(awake_requests(&engine.take_sent()), [true, false]);
        assert!(!app.calibration_open());

        let (mut app, engine, _dir, t0) = calibrating(OUT);
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 2);
        app.shutdown();
        assert_eq!(awake_requests(&engine.take_sent()), [true, false]);
        assert!(engine.is_shut_down());
    }

    #[test]
    fn without_a_microphone_on_the_input_lane_the_wizard_does_not_open() {
        let (mut app, engine, _dir, _t0) = calibrating(OUT);
        engine.feed(attached(IN, None));
        app.poll_audio();
        assert!(!app.open_calibration());
        assert_eq!(app.calibration_view(), None);
        app.handle_calibration(CalibrationAction::Start);
        assert!(engine.take_sent().is_empty());
    }

    #[test]
    fn the_pane_shows_a_calibration_applied_while_it_is_open() {
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        let mut pane = app.settings_state();
        assert_eq!(pane.calibration_text(), "Not calibrated yet");
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 4);
        app.calibration_action_at(CalibrationAction::Apply, later(t0, 12.0));
        app.refresh_settings_state(&mut pane);
        assert_eq!(pane.settings.calibration, app.settings().calibration);
        assert!(
            pane.calibration_text().starts_with("Floor −57 dB"),
            "{}",
            pane.calibration_text()
        );
    }

    const BUILT_IN: &str = "alsa_input.pci-0000_00_1f.3.analog-stereo";

    /// The engine's list with these microphones in it, the lane on the first.
    fn microphones(engine: &FakeEngine, microphones: &[(&str, &str)]) {
        let mut devices = vec![device(SPEAKERS, OUT, true), device(HEADPHONES, OUT, false)];
        devices.extend(
            microphones
                .iter()
                .enumerate()
                .map(|(at, (node, description))| AudioDevice {
                    description: (*description).to_owned(),
                    form_factor: "microphone".to_owned(),
                    ..device(node, IN, at == 0)
                }),
        );
        engine.feed(AudioToUi::Devices(devices));
        engine.feed(attached(IN, microphones.first().map(|(node, _)| *node)));
    }

    /// The voice presets remembered for microphones, by ID.
    fn remembered_voices(app: &App) -> Vec<(&str, &str)> {
        app.settings()
            .device_configs
            .iter()
            .filter(|config| config.direction == IN && config.preset == CALIBRATED)
            .map(|config| (config.device_id.as_str(), config.preset.as_str()))
            .collect()
    }

    #[test]
    fn apply_after_the_lane_moved_to_another_microphone_only_saves_the_preset() {
        // Unplugged while the result is up, with another microphone to move to; and still plugged
        // in, with the other one picked.
        for listed in [
            &[(BUILT_IN, "Built-in Audio")][..],
            &[(BUILT_IN, "Built-in Audio"), (MIC, FIFINE)],
            &[],
        ] {
            let (mut app, engine, dir, t0) = calibrating(OUT);
            app.open_calibration();
            run_wizard(&mut app, &engine, t0, 4);
            microphones(&engine, listed);
            app.poll_audio_at(later(t0, 11.0));
            if !listed.is_empty() {
                let at = app.state.devices.iter().position(|d| d.name == BUILT_IN);
                app.handle(&[UiAction::SelectInput(at.expect("listed"))]);
            }
            assert_eq!(
                phase(&app, later(t0, 11.0)),
                Some(CalibrationPhase::Result),
                "the result is still about the fifine"
            );
            let before = app.lane_preset(IN).map(|(name, _)| name.to_owned());

            app.calibration_action_at(CalibrationAction::Apply, later(t0, 12.0));
            assert!(!app.calibration_open());
            assert_eq!(voice_files(&dir, ""), [format!("{CALIBRATED}.toml")]);
            assert_eq!(
                app.lane_preset(IN).map(|(name, _)| name.to_owned()),
                before,
                "{listed:?}"
            );
            assert_ne!(before.as_deref(), Some(CALIBRATED));
            assert!(remembered_voices(&app).is_empty(), "{listed:?}");
            assert_eq!(
                app.settings()
                    .calibration
                    .as_ref()
                    .map(|r| r.device.as_str()),
                Some(MIC)
            );
            assert_eq!(
                app.state.notification.as_deref(),
                Some(format!("New preset {CALIBRATED} is saved.").as_str())
            );
            assert!(app.unsaid_changes().is_empty());
        }
    }

    #[test]
    fn apply_knows_the_microphone_plugged_in_again_under_another_id() {
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 4);
        microphones(&engine, &[("alsa_input.usb-fifine-2", FIFINE)]);
        app.poll_audio_at(later(t0, 11.0));
        app.calibration_action_at(CalibrationAction::Apply, later(t0, 12.0));
        assert_eq!(app.lane_preset(IN), Some((CALIBRATED, false)));
    }

    #[test]
    fn the_pane_shows_the_numbers_only_for_the_calibrated_microphone() {
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 4);
        app.calibration_action_at(CalibrationAction::Apply, later(t0, 12.0));
        let mut pane = app.settings_state();
        for (listed, shown) in [
            (&[(MIC, FIFINE)][..], true),
            (&[(BUILT_IN, "Built-in Audio"), (MIC, FIFINE)], false),
            // Plugged in again under another ID: its preset's name says whose numbers they are.
            (&[("alsa_input.usb-fifine-2", FIFINE)], true),
            // Renamed by the system, with its ID kept.
            (&[(MIC, "fifine")], true),
            // No microphone: nothing the numbers could be taken for.
            (&[], true),
        ] {
            microphones(&engine, listed);
            app.poll_audio_at(later(t0, 13.0));
            app.refresh_settings_state(&mut pane);
            assert_eq!(
                pane.calibration_text().starts_with("Floor −57 dB"),
                shown,
                "{listed:?}: {}",
                pane.calibration_text()
            );
            assert_eq!(
                pane.settings.calibration,
                app.settings().calibration,
                "the record itself is kept"
            );
        }
        // Another microphone that has a calibrated preset of its own was calibrated.
        microphones(&engine, &[(BUILT_IN, "Built-in Audio"), (MIC, FIFINE)]);
        app.poll_audio_at(later(t0, 14.0));
        app.refresh_settings_state(&mut pane);
        assert_eq!(pane.calibration_text(), "Not calibrated yet");
        let own = calibration::calibrated_preset_name("Built-in Audio");
        app.voice_presets
            .save_as(&InputPreset::default(), &own)
            .expect("saved");
        app.refresh_settings_state(&mut pane);
        assert_eq!(pane.calibration_text(), own);
    }

    #[test]
    fn sound_counts_as_playing_only_where_a_microphone_in_the_room_could_hear_it() {
        use crossfx_core::silent_output::{Levels, RealOutput};

        let (mut app, engine, _dir, t0) = calibrating(OUT);
        let silent = Meters::default();
        let playing = Meters {
            peak_right: 0.1,
            ..Meters::default()
        };
        let far_end = Meters {
            far_end_peak: 0.1,
            ..Meters::default()
        };
        assert!(
            !app.computer_is_heard(&playing, &silent),
            "a lane that does not run leaves its last meters standing"
        );
        assert!(app.computer_is_heard(&silent, &far_end));
        engine.feed(AudioToUi::Status {
            direction: OUT,
            status: status(true),
        });
        app.poll_audio_at(t0);
        assert!(app.computer_is_heard(&playing, &silent));
        assert!(!app.computer_is_heard(&silent, &silent));

        let real = |muted| {
            AudioToUi::RealOutput(Some(RealOutput {
                device: HEADPHONES.to_owned(),
                label: String::new(),
                levels: Levels::new(muted, 0.5),
                silence: None,
                audible: !muted,
                quiet: crossfx_core::quiet_output::Quiet::default(),
            }))
        };
        app.receive(real(true));
        assert!(!app.computer_is_heard(&playing, &far_end), "muted");
        app.receive(real(false));
        assert!(app.computer_is_heard(&playing, &far_end));

        engine.feed(AudioToUi::Devices(vec![
            AudioDevice {
                form_factor: "headphone".to_owned(),
                ..device(HEADPHONES, OUT, true)
            },
            device(MIC, IN, true),
        ]));
        app.poll_audio_at(t0);
        assert!(!app.computer_is_heard(&playing, &far_end), "on the ears");
    }

    #[test]
    fn the_wizard_mentions_sound_that_played_without_a_button_for_the_microphone() {
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        app.open_calibration();
        app.calibration_action_at(CalibrationAction::Start, t0);
        app.poll_audio_at(t0);
        let [(_, room), rest @ ..] = script();
        engine.set_meters(
            IN,
            Meters {
                far_end_peak: 0.1,
                ..room
            },
        );
        for look in 1..=30_u8 {
            app.poll_audio_at(later(t0, f32::from(look) * 0.1));
        }
        for (seconds, meters) in rest {
            engine.set_meters(IN, meters);
            app.poll_audio_at(later(t0, seconds + 0.1));
        }
        app.poll_audio_at(later(t0, 11.5));
        let view = app.calibration_view_at(later(t0, 11.5)).expect("open");
        assert_eq!(view.phase, CalibrationPhase::Result);
        assert!(
            view.shown_advice()
                .is_some_and(|text| text.contains("playing"))
        );
        assert!(!view.device_settings);
        assert!(view.can_apply() && view.can_start());
    }

    #[test]
    fn the_record_keeps_how_the_microphone_was_captured_and_settings_says_when_it_changed() {
        let facts = |raw, level_db| {
            AudioToUi::Microphone(Some(crossfx_core::messages::MicrophoneFacts {
                node_name: MIC.to_owned(),
                built_in: true,
                raw: Some(raw),
                level_db: Some(level_db),
                ..Default::default()
            }))
        };
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        app.receive(facts(true, -6.0));
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 4);
        let result = app.calibration.as_ref().and_then(CalibrationState::result);
        assert_eq!(
            result.map(|result| result.recommendation.preset),
            Some(calibration::LAPTOP_MIC)
        );
        app.calibration_action_at(CalibrationAction::Apply, later(t0, 11.0));
        let record = app.settings().calibration.clone().expect("a record");
        assert_eq!(record.capture_raw, Some(true));
        assert_eq!(record.device_level_db, Some(-6.0));

        let mut pane = app.settings_state();
        let mut changed = |app: &App| {
            app.refresh_settings_state(&mut pane);
            (pane.capture_changed, pane.calibration_text())
        };
        assert!(!changed(&app).0);
        app.receive(facts(true, -20.0));
        let (moved, text) = changed(&app);
        assert!(moved && text.contains("calibrate again"), "{text}");
        app.receive(facts(true, -7.0));
        assert!(!changed(&app).0);
        app.receive(facts(false, -6.0));
        assert!(changed(&app).0);
        app.receive(AudioToUi::Microphone(None));
        assert!(!changed(&app).0, "nothing is known");
    }

    #[test]
    fn the_button_under_the_advice_opens_the_microphones_page_and_the_wizard_stays() {
        let (mut app, engine, _dir, t0) = calibrating(OUT);
        app.open_calibration();
        let quiet = [
            (3.0, capture(3.0, -70.0, -60.0, -71.0)),
            (8.0, capture(5.0, -45.0, -25.0, -70.0)),
            (10.0, capture(2.0, -35.0, -18.0, -70.0)),
            (10.5, capture(2.0, -35.0, -18.0, -70.0)),
        ];
        run_wizard_on(&mut app, &engine, t0, quiet, 4);
        let view = app.calibration_view_at(later(t0, 11.0)).expect("open");
        assert!(view.shown_advice().is_some());
        assert_eq!(view.device_settings, cfg!(windows));
        let _ = engine.take_sent();

        app.calibration_action_at(CalibrationAction::OpenDeviceSettings, later(t0, 11.0));
        assert_eq!(
            app.device_notices.pages_asked_for(),
            [(MIC.to_owned(), IN)],
            "the measured microphone's"
        );
        assert_eq!(phase(&app, later(t0, 11.0)), Some(CalibrationPhase::Result));
        assert!(engine.take_sent().is_empty(), "nothing is changed");
    }

    #[test]
    fn at_the_user_preset_cap_apply_is_refused_and_the_result_stays_up() {
        let (mut app, engine, dir, t0) = calibrating(OUT);
        app.settings.max_user_presets = 10;
        for n in 0..10 {
            app.voice_presets
                .save_as(&InputPreset::default(), &format!("Mine {n}"))
                .expect("saved");
        }
        app.open_calibration();
        run_wizard(&mut app, &engine, t0, 4);
        app.calibration_action_at(CalibrationAction::Apply, later(t0, 12.0));
        assert_eq!(
            phase(&app, later(t0, 12.0)),
            Some(CalibrationPhase::Result),
            "Close is still the user's to press"
        );
        assert_eq!(
            app.state.notification.as_deref(),
            Some("Reached the limit on new presets.")
        );
        assert!(!voice_files(&dir, "").contains(&format!("{CALIBRATED}.toml")));
        assert!(app.settings().calibration.is_none());
    }

    // ---- the controller items of the review of the original's changes: U2, U6, U15, U16 ------

    use crate::cli::PresetCommand as P;

    fn preset_with(name: &str, bands: &[(f32, f32)]) -> Preset {
        Preset {
            name: name.to_owned(),
            eq_bands: bands.iter().map(|&(hz, db)| EqBand::new(hz, db)).collect(),
            ..Preset::default()
        }
    }

    /// A start on `num_bands` bands against a fake engine, with `presets` as the speakers' factory
    /// set and the first of them the output lane's saved preset.
    fn started_on(num_bands: u32, presets: &[Preset]) -> (App, FakeEngine, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("scratch directory");
        let factory = dir.path().join("factory");
        std::fs::create_dir_all(&factory).expect("factory directory");
        for preset in presets {
            let file = factory.join(format!("{}.fac", preset.name));
            crossfx_preset::save(preset, &file).expect("write");
        }
        let mut music = PresetStore::with_dirs(vec![factory], dir.path().join("user"));
        music.rescan();
        let mut settings = Settings {
            num_bands,
            ..Settings::default()
        };
        presets[0].name.clone_into(&mut settings.output_preset);
        let engine = FakeEngine::new();
        let app = App::start_for_tests(settings, music, voices(&dir), &engine);
        (app, engine, dir)
    }

    fn pick(app: &mut App, name: &str) {
        let at = app
            .state
            .presets
            .iter()
            .position(|p| p.name == name)
            .unwrap_or_else(|| panic!("no preset {name}"));
        app.handle(&[UiAction::SelectPreset(at)]);
    }

    #[test]
    fn a_preset_of_another_band_count_lands_on_the_users_band_count() {
        // The original's `DfxDspEq.cpp:127-247`: a user on thirty-one bands who picks a ten-band
        // preset stays on thirty-one bands, the preset's curve fitted onto them (U2) — by
        // frequency, where the original goes by position (audit report #13).
        let ten: Vec<(f32, f32)> = crossfx_core::eq::DEFAULT_CENTERS_HZ
            .iter()
            .zip([6.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, -3.0])
            .map(|(&hz, db)| (hz, db))
            .collect();
        let (app, engine, _dir) = started_on(31, &[preset_with("Ten", &ten)]);

        let preset_centres: Vec<f32> = ten.iter().map(|b| b.0).collect();
        let preset_gains: Vec<f32> = ten.iter().map(|b| b.1).collect();
        assert_eq!(app.state.eq_bands.len(), 31);
        assert_eq!(
            centres(&app),
            ladder(31),
            "the live ladder, not the preset's"
        );
        assert_eq!(
            gains(&app),
            crossfx_dsp::eq::fit_preset_gains(&preset_centres, &preset_gains, &ladder(31))
        );
        assert!(
            (gains(&app)[5] - 6.0).abs() < 0.2,
            "the 62.5 Hz boost lands on the 63 Hz band: {:?}",
            gains(&app)
        );
        assert_eq!(gains(&app)[0], 0.0, "not on the 20 Hz one");
        assert_eq!(gains(&app)[29], -3.0, "the 16 kHz cut on the 16 kHz band");
        assert_eq!(
            app.settings.num_bands, 31,
            "the preset does not move the setting"
        );
        assert_eq!(engine.params().expect("published").num_bands, 31);
        assert_eq!(
            app.lane_preset(OUT),
            Some(("Ten", false)),
            "loading is no edit"
        );
    }

    #[test]
    fn a_preset_of_the_users_band_count_brings_its_own_frequencies_and_another_keeps_them() {
        // Equal counts copy the centres too (`DfxDspEq.cpp:229-241`); a different count keeps the
        // live ladder, whatever moved it.
        let moved: Vec<(f32, f32)> = (0..10)
            .map(|band| (40.0 * 2f32.powi(band), if band == 3 { 5.0 } else { 0.0 }))
            .collect();
        let five = [
            (62.5, 3.0),
            (250.0, 0.0),
            (1000.0, 0.0),
            (4000.0, 0.0),
            (16000.0, -2.0),
        ];
        let (mut app, _engine, _dir) = started_on(
            10,
            &[preset_with("Moved", &moved), preset_with("Five", &five)],
        );
        let moved_centres: Vec<f32> = moved.iter().map(|b| b.0).collect();
        assert_eq!(centres(&app), moved_centres);
        assert_eq!(gains(&app)[3], 5.0);

        pick(&mut app, "Five");
        assert_eq!(centres(&app), moved_centres, "the ladder the user is on");
        let (five_centres, five_gains): (Vec<f32>, Vec<f32>) = five.iter().copied().unzip();
        assert_eq!(
            gains(&app),
            crossfx_dsp::eq::fit_preset_gains(&five_centres, &five_gains, &moved_centres),
            "the preset's curve read at the centres the user is on (audit report #13)"
        );
        assert_eq!(app.params().num_bands, 10);
    }

    #[test]
    fn interface_and_sound_sends_the_windows_dsp_to_the_output_lane_and_the_other_levels_do_not() {
        // «Like the original FxSound LLC» = Interface and sound plays the original's DSP on the
        // output lane (and on the applications' output routes, which read the settings' levels,
        // `MusicLevels::of`): the snapshot says so the moment the level moves, and says so again
        // the moment it moves back. The other levels leave the sound alone.
        use WindowsParity::{Interface, Off, Sound};
        let (mut app, engine, _dir) = started_on(10, &[preset_with("Alpha", &[])]);
        assert_eq!(engine.params().map(|p| p.compat), Some(DspCompat::Linux));
        for (level, compat) in [
            (Interface, DspCompat::Linux),
            (Sound, DspCompat::Windows),
            (Off, DspCompat::Linux),
            (Sound, DspCompat::Windows),
            (Interface, DspCompat::Linux),
        ] {
            assert_eq!(app.set_windows_parity(level, false), Ok(()));
            assert_eq!(engine.params().map(|p| p.compat), Some(compat), "{level:?}");
            assert_eq!(app.played_params().compat, compat, "{level:?}");
            assert_eq!(MusicLevels::of(&app.settings).compat, compat, "{level:?}");
            assert_eq!(
                app.played_params(),
                DspParams {
                    compat,
                    ..crossfx_dsp::preset::preset_params(
                        &preset_with("Alpha", &[]),
                        &ladder(10),
                        MusicLevels::of(&app.settings),
                    )
                },
                "{level:?}: the rest of the snapshot is the preset's"
            );
        }

        // A start with the level saved plays it from the first snapshot on.
        let dir = tempfile::tempdir().expect("scratch directory");
        let settings = Settings {
            windows_parity: Sound,
            ..Settings::default()
        };
        let engine = FakeEngine::new();
        let music = PresetStore::with_dirs(vec![], dir.path().join("user"));
        let app = App::start_for_tests(settings, music, voices(&dir), &engine);
        assert_eq!(engine.params().map(|p| p.compat), Some(DspCompat::Windows));
        assert_eq!(app.played_params().compat, DspCompat::Windows);
    }

    /// A twenty-band curve on the half-octave ladder, every band a different gain.
    fn half_octave_twenty() -> Vec<(f32, f32)> {
        crossfx_core::eq::TWENTY_BAND_CENTRES_HZ
            .iter()
            .enumerate()
            .map(|(i, &hz)| (hz, (i as f32 * 0.6).sin() * 8.0))
            .collect()
    }

    #[test]
    fn a_twenty_band_preset_taken_to_interface_and_sound_and_back_is_the_preset_it_was() {
        // A12 of «Like the original FxSound LLC»: at Interface and sound twenty bands are the
        // original's ladder, and the curve moves there band for band (audit report R4 taken back);
        // back at Off it is the curve it was, bit for bit, and nothing was edited on the way.
        use WindowsParity::{Off, Sound};
        let (mut app, engine, dir) =
            started_on(20, &[preset_with("Twenty", &half_octave_twenty())]);
        let twenty = crossfx_preset::load(&dir.path().join("factory").join("Twenty.fac"))
            .expect("the preset as written");
        let (at_off, gains_at_off) = (centres(&app), gains(&app));
        assert_eq!(at_off, crossfx_core::eq::TWENTY_BAND_CENTRES_HZ);
        let played_at_off = app.played_params();

        app.set_windows_parity(Sound, false).expect("offered");
        assert_eq!(
            centres(&app),
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );
        assert_eq!(gains(&app), gains_at_off, "every gain on its band");
        let sent = engine.params().expect("published");
        assert_eq!(
            sent.bands().0,
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );
        assert_eq!(
            app.lane_preset(DeviceDirection::Output),
            Some(("Twenty", false))
        );
        // As a fresh read of the preset at that level would have it.
        assert_eq!(
            app.played_params(),
            crossfx_dsp::preset::preset_params(
                &twenty,
                &MusicLevels::of(&app.settings).ladder(20),
                MusicLevels::of(&app.settings),
            )
        );

        app.set_windows_parity(Off, false).expect("offered");
        assert_eq!(centres(&app), at_off);
        assert_eq!(gains(&app), gains_at_off);
        assert_eq!(app.played_params(), played_at_off, "bit for bit");
        assert_eq!(
            app.lane_preset(DeviceDirection::Output),
            Some(("Twenty", false))
        );
    }

    #[test]
    fn a_level_change_reads_an_unedited_preset_again_as_a_pick_at_that_level_would() {
        // A ten-band preset on twenty bands: fitted by frequency at Off, by position onto the
        // original's ladder at Interface and sound, and back — each time what a pick would play.
        use WindowsParity::{Off, Sound};
        let ten: Vec<(f32, f32)> = crossfx_core::eq::DEFAULT_CENTERS_HZ
            .iter()
            .enumerate()
            .map(|(i, &hz)| (hz, i as f32 - 4.5))
            .collect();
        let (mut app, _engine, dir) = started_on(20, &[preset_with("Ten", &ten)]);
        let file = crossfx_preset::load(&dir.path().join("factory").join("Ten.fac"))
            .expect("the preset as written");
        let at_off = app.played_params();
        for (level, then) in [(Sound, None), (Off, Some(at_off))] {
            app.set_windows_parity(level, false).expect("offered");
            let levels = MusicLevels::of(&app.settings);
            let picked = crossfx_dsp::preset::preset_params(&file, &levels.ladder(20), levels);
            assert_eq!(app.played_params(), picked, "{level:?}");
            if let Some(then) = then {
                assert_eq!(app.played_params(), then, "back at {level:?}");
            }
            assert_eq!(
                app.lane_preset(DeviceDirection::Output),
                Some(("Ten", false))
            );
        }
    }

    #[test]
    fn a_level_change_reaches_the_speakers_while_the_window_edits_the_microphone() {
        // The speakers' controls are kept aside while the microphone is edited; the music chain
        // plays the new reading all the same, and the window finds it on coming back.
        use WindowsParity::{Off, Sound};
        let (mut app, engine, _dir) =
            started_on(20, &[preset_with("Twenty", &half_octave_twenty())]);
        let at_off = app.played_params();
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        app.set_windows_parity(Sound, false).expect("offered");
        let sent = engine.params().expect("published");
        assert_eq!(sent.compat, DspCompat::Windows);
        assert_eq!(
            sent.bands().0,
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
        assert_eq!(
            centres(&app),
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Input)]);
        app.set_windows_parity(Off, false).expect("offered");
        app.handle(&[UiAction::SetEditDirection(DeviceDirection::Output)]);
        assert_eq!(app.played_params(), at_off);
    }

    #[test]
    fn a_level_change_carries_unsaved_changes_over_band_for_band() {
        // An edited curve is the user's, not the file's: it moves between the twenty-band ladders
        // band for band and stays edited.
        use WindowsParity::{Off, Sound};
        let (mut app, _engine, _dir) =
            started_on(20, &[preset_with("Twenty", &half_octave_twenty())]);
        app.handle(&[UiAction::SetBandGain(3, 7.5)]);
        let edited = gains(&app);
        app.set_windows_parity(Sound, false).expect("offered");
        assert_eq!(
            centres(&app),
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );
        assert_eq!(gains(&app), edited);
        assert_eq!(
            app.lane_preset(DeviceDirection::Output),
            Some(("Twenty", true))
        );
        app.set_windows_parity(Off, false).expect("offered");
        assert_eq!(centres(&app), crossfx_core::eq::TWENTY_BAND_CENTRES_HZ);
        assert_eq!(gains(&app), edited);
    }

    #[test]
    fn a_twenty_band_preset_saved_at_interface_and_sound_reads_back_at_off_as_it_was_saved() {
        // A12, the other half: saved at Interface and sound the file is on the original's ladder,
        // as the original writes twenty bands, and read at Off it is on the half-octave ladder with
        // every gain where it was saved.
        use WindowsParity::{Off, Sound};
        let (mut app, _engine, dir) =
            started_on(20, &[preset_with("Twenty", &half_octave_twenty())]);
        app.set_windows_parity(Sound, false).expect("offered");
        app.handle(&[
            UiAction::SetBandGain(4, 5.5),
            UiAction::SavePresetAs("Mine".into()),
        ]);
        let saved_gains = gains(&app);
        let file = crossfx_preset::load(&dir.path().join("user").join("Mine.fac"))
            .expect("the saved preset");
        let file_centres: Vec<f32> = file.eq_bands.iter().map(|b| b.center_hz).collect();
        assert_eq!(
            file_centres,
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );

        app.set_windows_parity(Off, false).expect("offered");
        pick(&mut app, "Twenty");
        pick(&mut app, "Mine");
        assert_eq!(centres(&app), crossfx_core::eq::TWENTY_BAND_CENTRES_HZ);
        assert_eq!(gains(&app), saved_gains);
        app.set_windows_parity(Sound, false).expect("offered");
        assert_eq!(
            centres(&app),
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );
        assert_eq!(gains(&app), saved_gains);
    }

    #[test]
    fn at_interface_and_sound_the_band_count_changes_and_a_preset_of_another_count_go_by_position()
    {
        // Audit report #13 taken back: the original reads a curve onto another band count by
        // position, on the window's band count change and on a pick alike.
        let ten: Vec<(f32, f32)> = crossfx_core::eq::DEFAULT_CENTERS_HZ
            .iter()
            .enumerate()
            .map(|(i, &hz)| (hz, if i == 0 { 6.0 } else { 0.0 }))
            .collect();
        let (mut app, _engine, _dir) = started_on(10, &[preset_with("Bass", &ten)]);
        app.set_windows_parity(WindowsParity::Sound, false)
            .expect("offered");
        app.handle(&[UiAction::SetBandCount(31)]);
        let ten_gains: Vec<f32> = ten.iter().map(|&(_, gain)| gain).collect();
        assert_eq!(
            gains(&app),
            crossfx_dsp::eq::remap_band_gains_by_position(&ten_gains, 31)
        );
        assert_eq!(
            gains(&app)[0],
            6.0,
            "the 20 Hz band takes the 62.5 Hz boost"
        );
        app.handle(&[UiAction::SetBandCount(20)]);
        assert_eq!(
            centres(&app),
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );
        assert_eq!(
            gains(&app),
            crossfx_dsp::eq::remap_band_gains_by_position(&ten_gains, 20)
        );
    }

    #[test]
    fn at_interface_and_sound_ambiences_slider_stores_the_windows_builds_values() {
        // Audit report #39 taken back with the stage: position 1 saves 13, as the original's
        // slider does; a value the preset stores keeps playing across the level change.
        let mut stored = preset_with("Room", &[]);
        stored.set_effect(Effect::Ambience, scale::midi_to_value(64));
        let (mut app, _engine, _dir) = started_on(10, &[stored]);
        let played = app.played_params().effect(Effect::Ambience);
        app.set_windows_parity(WindowsParity::Sound, false)
            .expect("offered");
        assert_eq!(
            scale::value_to_midi(app.played_params().effect(Effect::Ambience)),
            scale::value_to_midi(played),
            "the stored value plays on"
        );
        let shown = app.state.effects[Effect::Ambience as usize];
        assert!(
            (shown - 5.039).abs() < 0.001,
            "64 shows at {shown} in the original"
        );
        app.handle(&[UiAction::SetEffect(Effect::Ambience, 1.0)]);
        assert_eq!(
            scale::value_to_midi(app.played_params().effect(Effect::Ambience)),
            13
        );
        app.set_windows_parity(WindowsParity::Off, false)
            .expect("offered");
        assert_eq!(
            scale::value_to_midi(app.played_params().effect(Effect::Ambience)),
            13,
            "the value set at Interface and sound plays at Off too"
        );
    }

    #[test]
    fn a_preset_with_no_equalizer_turns_it_on_and_flat_on_the_users_ladder() {
        // The original's "old preset" (`DfxDspEq.cpp:144-158`).
        let (mut app, _engine, _dir) = started_on(15, &[preset_with("Alpha", &[])]);
        app.handle(&[UiAction::SetEqEnabled(false), UiAction::SetBandGain(2, 7.0)]);
        let mut old = preset_with("Old", &[]);
        old.eq_on = false;
        app.apply_preset(&old);
        assert!(app.state.eq_on);
        assert!(app.params().eq_on);
        assert_eq!(app.state.eq_bands.len(), 15);
        assert!(gains(&app).iter().all(|&g| g == 0.0), "{:?}", gains(&app));
        assert_eq!(centres(&app), ladder(15));
    }

    #[test]
    fn the_music_lane_plays_every_shipped_preset_as_the_shared_reading_does() {
        // `crossfx_dsp::preset::preset_params` is what the bit-exactness harness of «Like the
        // original FxSound LLC», `preset_drift` and `process_wav` render a `.fac` with. They
        // measure what the application plays only while the lane plays exactly that, on each band
        // count the harness renders at, with the speakers' levels wherever they are.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/presets");
        let mut files: Vec<PathBuf> = ["Factsoft", "BonusPresets"]
            .iter()
            .flat_map(|dir| std::fs::read_dir(root.join(dir)).expect("shipped presets"))
            .map(|entry| entry.expect("directory entry").path())
            .filter(|file| file.extension().is_some_and(|e| e == "fac"))
            .collect();
        files.sort();
        assert!(files.len() >= 30, "only {} shipped presets", files.len());
        for (level, compat) in [
            (WindowsParity::Off, DspCompat::Linux),
            (WindowsParity::Sound, DspCompat::Windows),
        ] {
            let levels = MusicLevels {
                filter_q: 1.5,
                master_gain_db: -3.0,
                balance_db: 2.0,
                volume_leveling: 1.0,
                compat,
            };
            for count in [10, 20, 31] {
                for file in &files {
                    let preset = crossfx_preset::load(file).expect("a shipped preset loads");
                    let (mut app, _engine, _dir) = started_on(count, &[preset_with("Alpha", &[])]);
                    app.set_windows_parity(level, false).expect("offered");
                    app.handle(&[
                        UiAction::SetFilterQ(levels.filter_q),
                        UiAction::SetMasterGain(levels.master_gain_db),
                        UiAction::SetBalance(levels.balance_db),
                        UiAction::SetVolumeLeveling(levels.volume_leveling),
                    ]);
                    assert_eq!(MusicLevels::of(&app.settings), levels);
                    app.apply_preset(&preset);
                    let expected = crossfx_dsp::preset::preset_params(
                        &preset,
                        &levels.ladder(count as usize),
                        levels,
                    );
                    assert_eq!(
                        app.played_params(),
                        expected,
                        "{} on {count} bands at {level:?}",
                        file.display()
                    );
                }
            }
        }
    }

    #[test]
    fn a_start_with_no_preset_to_load_still_shows_the_saved_band_count() {
        let engine = FakeEngine::new();
        let dir = tempfile::tempdir().expect("scratch directory");
        let music = PresetStore::with_dirs(Vec::new(), dir.path().join("user"));
        let settings = Settings {
            num_bands: 20,
            ..Settings::default()
        };
        let app = App::start_for_tests(settings, music, voices(&dir), &engine);
        assert_eq!(app.state.eq_bands.len(), 20);
        assert_eq!(centres(&app), ladder(20));
        assert_eq!(engine.params().expect("published").num_bands, 20);
    }

    /// The speakers playing `Alpha` and the headphones last used with `Beta`, both remembered in
    /// `device_configs` the way a pick remembers them.
    fn speakers_on_alpha(tag: &str) -> OnDisk {
        let mut app = app_with_two_presets(tag);
        app.handle(&[UiAction::SelectOutput(0), UiAction::SelectPreset(1)]);
        app.handle(&[UiAction::SelectOutput(1), UiAction::SelectPreset(0)]);
        assert_eq!(selected(&app, OUT), Some("alsa_output.speakers"));
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        assert_eq!(
            app.settings
                .preset_for_device("alsa_output.headphones", OUT),
            Some("Beta")
        );
        app
    }

    fn row_of(pane: &SettingsState, node_name: &str) -> usize {
        pane.devices
            .iter()
            .position(|row| row.id == node_name)
            .unwrap_or_else(|| panic!("no row for {node_name}"))
    }

    #[test]
    fn a_device_preset_set_in_settings_for_the_device_playing_applies_at_once() {
        // The original's 83ccf5e (`FxOutputPreference.cpp:57-61`); the row of a device that is not
        // playing only remembers.
        let mut app = speakers_on_alpha("settings-row");
        let mut pane = app.settings_state();
        let beta = app.presets.index_of("Beta").expect("Beta");

        let headphones = row_of(&pane, "alsa_output.headphones");
        app.handle_settings(
            &SettingsAction::SetDevicePreset {
                direction: OUT,
                device: headphones,
                preset: "Alpha".to_owned(),
            },
            &mut pane,
        );
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        assert_eq!(
            app.settings
                .preset_for_device("alsa_output.headphones", OUT),
            Some("Alpha")
        );

        let speakers = row_of(&pane, "alsa_output.speakers");
        app.handle_settings(
            &SettingsAction::SetDevicePreset {
                direction: OUT,
                device: speakers,
                preset: "Beta".to_owned(),
            },
            &mut pane,
        );
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(app.settings.output_preset, "Beta");
        assert_eq!(
            pane.devices[row_of(&pane, "alsa_output.speakers")].preset,
            Some(beta)
        );
        assert_eq!(pane.settings.device_configs, app.settings.device_configs);
    }

    #[test]
    fn a_device_preset_set_in_settings_while_the_microphone_is_edited_reaches_the_speakers() {
        let mut app = speakers_on_alpha("settings-row-off-screen");
        let _voices = with_voice_presets(&mut app);
        app.handle(&[UiAction::SetEditDirection(IN)]);
        let mut pane = app.settings_state();
        app.handle_settings(
            &SettingsAction::SetDevicePreset {
                direction: OUT,
                device: row_of(&pane, "alsa_output.speakers"),
                preset: "Beta".to_owned(),
            },
            &mut pane,
        );
        assert_eq!(app.state.direction, IN, "the window stays where it was");
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(app.settings.output_preset, "Beta");
    }

    #[test]
    fn deleting_a_preset_selects_the_one_the_device_remembers() {
        // The original's 7f160b6 (`FxController::deletePreset`): the device's preset, not the
        // neighbour, which here would be Beta.
        let mut app = speakers_on_alpha("delete-to-device");
        app.presets
            .save_as(&Preset::default(), "Mine")
            .expect("saved");
        app.refresh_preset_list();
        pick(&mut app, "Mine");
        app.settings.remember_device_preset(
            "alsa_output.speakers",
            "alsa_output.speakers",
            "Alpha",
            "speaker",
            OUT,
        );
        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
    }

    #[test]
    fn deleting_the_devices_own_preset_falls_back_to_the_neighbour() {
        let mut app = speakers_on_alpha("delete-to-neighbour");
        app.presets
            .save_as(&Preset::default(), "Mine")
            .expect("saved");
        app.refresh_preset_list();
        pick(&mut app, "Mine");
        assert_eq!(
            app.settings.preset_for_device("alsa_output.speakers", OUT),
            Some("Mine")
        );
        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
    }

    #[test]
    fn resetting_presets_selects_the_one_the_device_remembers() {
        // The original's 7f160b6 (`FxController::resetPresets`).
        let mut app = speakers_on_alpha("reset-to-device");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 6.0)]);
        app.settings.remember_device_preset(
            "alsa_output.speakers",
            "alsa_output.speakers",
            "Beta",
            "speaker",
            OUT,
        );
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::ResetPresets, &mut pane);
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
    }

    #[test]
    fn resetting_presets_with_no_device_memory_reloads_the_selected_one_as_saved() {
        let mut app = with_presets(&[]);
        let (store, _dir) = music_store();
        app.presets = store;
        app.refresh_preset_list();
        pick(&mut app, "Beta");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 2.0)]);
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::ResetPresets, &mut pane);
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert!((app.params().effect(Effect::Bass) - 0.6).abs() < 0.01);
    }

    /// The saved run of [`saved_settings`] — the headphones on `Beta` — brought up to the moment the
    /// engine has attached them as asked, with the speakers remembering `Alpha`.
    fn on_the_headphones() -> (App, FakeEngine, tempfile::TempDir) {
        let mut settings = saved_settings(OUT);
        settings.remember_device_preset(SPEAKERS, "Speakers", "Alpha", "speaker", OUT);
        let (mut app, engine, dir) = started_with(settings);
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        let _ = app.drain_events();
        (app, engine, dir)
    }

    #[test]
    fn a_device_the_engine_moves_to_on_its_own_brings_back_the_preset_it_remembers() {
        // The headphones are unplugged and the engine's rules take the speakers: they come with
        // the preset they were last used with, as a pick in the window would bring it (U6).
        let (mut app, engine, _dir) = on_the_headphones();
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        assert_eq!(app.params().effect(Effect::Bass), 0.0, "Alpha's flat bass");
        assert!(
            app.drain_events().contains(&AppEvent::PresetChanged {
                direction: OUT,
                name: Some("Alpha".to_owned()),
                modified: false,
            }),
            "the stream hears it"
        );
    }

    #[test]
    fn a_device_the_window_asked_for_or_the_lane_already_had_moves_no_preset() {
        let (mut app, engine, _dir) = on_the_headphones();
        // The lane attached again to what it already had: no move.
        app.settings
            .remember_device_preset(HEADPHONES, "Headphones", "Alpha", "headphones", OUT);
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));

        // Asked for from the window, which brought the preset with the pick; the engine's answer
        // brings nothing more.
        let speakers = app
            .state
            .devices
            .iter()
            .position(|d| d.name == SPEAKERS)
            .expect("listed");
        app.handle(&[UiAction::SelectOutput(speakers)]);
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        app.settings
            .remember_device_preset(SPEAKERS, "Speakers", "Beta", "speaker", OUT);
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
    }

    /// APO mode in force, for [`App::audio_mode`].
    fn apo_in_force() -> Option<crossfx_core::audio_mode::Resolution> {
        let mut apo = crossfx_core::audio_mode::resolve(
            &crossfx_core::AudioMode::Cable,
            &crossfx_core::audio_mode::ModeFacts::default(),
        );
        apo.effective = Some(crossfx_core::audio_mode::Entry::Apo);
        Some(apo)
    }

    const MONITOR: &str = "alsa_output.monitor";

    /// [`two_lane_devices`] and one more output, which remembers no preset.
    fn devices_with_a_monitor() -> Vec<AudioDevice> {
        let mut devices = two_lane_devices();
        let mut monitor = devices
            .iter()
            .find(|d| d.name == SPEAKERS)
            .expect("listed")
            .clone();
        monitor.name = MONITOR.to_owned();
        monitor.description = "Monitor".to_owned();
        devices.push(monitor);
        devices
    }

    /// [`on_the_headphones`] in APO mode, with the monitor listed too.
    fn on_the_headphones_in_apo_mode(
        follow_system_default: bool,
    ) -> (App, FakeEngine, tempfile::TempDir) {
        let (mut app, engine, dir) = on_the_headphones();
        app.settings.follow_system_default = follow_system_default;
        app.audio_mode = apo_in_force();
        engine.feed(AudioToUi::Devices(devices_with_a_monitor()));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        let _ = app.drain_events();
        let _ = engine.take_sent();
        (app, engine, dir)
    }

    fn pick_output(app: &mut App, name: &str) {
        let at = app.state.devices.iter().position(|d| d.name == name);
        app.handle(&[UiAction::SelectOutput(at.expect("listed"))]);
        assert_eq!(selected(app, OUT), Some(name), "shown at once");
    }

    /// The engine's answer about the output, and the number of notices it raised.
    fn answered(app: &mut App, engine: &FakeEngine, stays: &str) -> usize {
        let _ = app.drain_events();
        engine.feed(attached(OUT, Some(stays)));
        app.poll_audio();
        app.drain_events()
            .into_iter()
            .filter(|event| matches!(event, AppEvent::Notice { .. }))
            .count()
    }

    /// The outputs the engine was asked for since the last look.
    fn outputs_asked_for(engine: &FakeEngine) -> Vec<String> {
        engine
            .take_sent()
            .into_iter()
            .filter_map(|message| match message {
                UiToAudio::SelectDevice {
                    node_name,
                    direction: OUT,
                } => Some(node_name),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_output_apo_mode_cannot_take_is_not_the_saved_one() {
        for follow in [false, true] {
            let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(follow);
            pick_output(&mut app, SPEAKERS);
            assert_eq!(outputs_asked_for(&engine), [SPEAKERS]);
            assert_eq!(answered(&mut app, &engine, HEADPHONES), 1);
            assert_eq!(app.settings.device_name(OUT), HEADPHONES);

            // Unplugged and plugged in again, it takes neither the lane nor the preset.
            let without: Vec<_> = devices_with_a_monitor()
                .into_iter()
                .filter(|d| d.name != SPEAKERS)
                .collect();
            for devices in [without, devices_with_a_monitor()] {
                engine.feed(AudioToUi::Devices(devices));
                app.poll_audio();
            }
            assert_eq!(outputs_asked_for(&engine), [""; 0], "follow: {follow}");
            assert_eq!(selected(&app, OUT), Some(HEADPHONES));
            assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));

            // Nor is it asked for at the next start, whatever the mode is then.
            let (mut app, engine, _dir) = started_with(app.settings.clone());
            engine.feed(AudioToUi::Devices(two_lane_devices()));
            app.poll_audio();
            assert_eq!(outputs_asked_for(&engine), [HEADPHONES]);
        }
    }

    #[test]
    fn a_refused_output_gives_back_a_saved_one_that_is_unplugged() {
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        // The monitor is the user's device; unplugged, it left the lane to the headphones.
        app.settings.set_device_name(OUT, MONITOR);
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(outputs_asked_for(&engine), [""; 0]);

        pick_output(&mut app, SPEAKERS);
        assert_eq!(answered(&mut app, &engine, HEADPHONES), 1);
        assert_eq!(app.settings.device_name(OUT), MONITOR);
        let _ = engine.take_sent();
        engine.feed(AudioToUi::Devices(devices_with_a_monitor()));
        app.poll_audio();
        assert_eq!(
            outputs_asked_for(&engine),
            [MONITOR],
            "back once plugged in"
        );

        // The headphones picked outright, which nothing answers, are the user's device from then on.
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        app.settings.set_device_name(OUT, MONITOR);
        pick_output(&mut app, HEADPHONES);
        pick_output(&mut app, SPEAKERS);
        assert_eq!(answered(&mut app, &engine, HEADPHONES), 1);
        assert_eq!(app.settings.device_name(OUT), HEADPHONES);
    }

    #[test]
    fn outputs_picked_faster_than_the_engine_answers_get_an_answer_each() {
        // Both refused: one notice, and everything as before the first.
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        pick_output(&mut app, SPEAKERS);
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        pick_output(&mut app, MONITOR);
        assert_eq!(answered(&mut app, &engine, HEADPHONES), 0);
        assert_eq!(selected(&app, OUT), Some(MONITOR), "not answered yet");
        assert_eq!(answered(&mut app, &engine, HEADPHONES), 1);
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(app.settings.device_name(OUT), HEADPHONES);
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));

        // The first refused, the second taken.
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        pick_output(&mut app, MONITOR);
        pick_output(&mut app, SPEAKERS);
        assert_eq!(answered(&mut app, &engine, HEADPHONES), 0);
        assert_eq!(app.settings.device_name(OUT), SPEAKERS);
        assert_eq!(answered(&mut app, &engine, SPEAKERS), 0);
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        assert_eq!(app.settings.device_name(OUT), SPEAKERS);
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));

        // The first taken, the second refused: the first is what the lane goes back to.
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        pick_output(&mut app, SPEAKERS);
        pick_output(&mut app, MONITOR);
        assert_eq!(answered(&mut app, &engine, SPEAKERS), 0);
        assert_eq!(answered(&mut app, &engine, SPEAKERS), 1);
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        assert_eq!(app.settings.device_name(OUT), SPEAKERS);
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));

        // Both taken: the first's answer does not bring its preset over the second's.
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        app.settings
            .remember_device_preset(MONITOR, "Monitor", "Beta", "speaker", OUT);
        pick_output(&mut app, MONITOR);
        pick_output(&mut app, SPEAKERS);
        assert_eq!(answered(&mut app, &engine, MONITOR), 0);
        assert_eq!(answered(&mut app, &engine, SPEAKERS), 0);
        assert_eq!(app.settings.device_name(OUT), SPEAKERS);
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));

        // The first refused, then back to the device the lane never left: one answer for both.
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        app.settings
            .remember_device_preset(HEADPHONES, "Headphones", "Beta", "headphones", OUT);
        pick_output(&mut app, SPEAKERS);
        pick_output(&mut app, HEADPHONES);
        assert_eq!(answered(&mut app, &engine, HEADPHONES), 0);
        assert!(app.output_picks.is_empty());
        assert_eq!(app.settings.device_name(OUT), HEADPHONES);
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));

        // Switched off before the answer: the refusal is about nothing the user still wants.
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        pick_output(&mut app, SPEAKERS);
        app.detach_lane(OUT);
        assert_eq!(answered(&mut app, &engine, HEADPHONES), 0);
    }

    #[test]
    fn a_saved_output_apo_mode_cannot_take_leaves_the_preset_of_the_one_that_plays() {
        // Saved in another mode, and plugged in again in APO mode: asked for without a pick.
        let (mut app, engine, _dir) = on_the_headphones_in_apo_mode(true);
        app.settings
            .remember_device_preset(HEADPHONES, "Headphones", "Beta", "headphones", OUT);
        let without: Vec<_> = two_lane_devices()
            .into_iter()
            .filter(|d| d.name != SPEAKERS)
            .collect();
        app.settings.set_device_name(OUT, SPEAKERS);
        engine.feed(AudioToUi::Devices(without));
        app.poll_audio();
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(outputs_asked_for(&engine), [SPEAKERS]);
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        assert_eq!(answered(&mut app, &engine, HEADPHONES), 0);
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
    }

    #[test]
    fn an_output_apo_mode_cannot_take_is_told_of_and_gives_the_preset_back() {
        let pick_speakers = |app: &mut App| {
            let at = app.state.devices.iter().position(|d| d.name == SPEAKERS);
            app.handle(&[UiAction::SelectOutput(at.expect("listed"))]);
            assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
            assert_eq!(selected(app, OUT), Some(SPEAKERS));
        };
        let notices = |app: &mut App| {
            app.drain_events()
                .into_iter()
                .filter(|event| matches!(event, AppEvent::Notice { .. }))
                .count()
        };

        let (mut app, engine, _dir) = on_the_headphones();
        app.audio_mode = apo_in_force();
        pick_speakers(&mut app);
        let _ = app.drain_events();
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(notices(&mut app), 1);
        assert_eq!(
            app.settings.preset_for_device(SPEAKERS, OUT),
            Some("Alpha"),
            "the speakers' own is left alone"
        );
        // Said once, and for a pick only.
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(notices(&mut app), 0);

        // A pick the engine takes says nothing and keeps the preset it brought.
        pick_speakers(&mut app);
        let _ = app.drain_events();
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        assert_eq!(notices(&mut app), 0);

        // Saved, and announced at the start: answered elsewhere without a word.
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        app.audio_mode = apo_in_force();
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(notices(&mut app), 0);
    }

    #[test]
    fn a_start_the_engine_attached_elsewhere_first_ends_on_the_saved_devices_preset() {
        // The engine attaches the output by its own rules before the list arrives: the speakers,
        // which bring Alpha. The saved headphones, announced once they are listed, bring back
        // their own Beta rather than playing on with the speakers' preset.
        let mut settings = saved_settings(OUT);
        settings.remember_device_preset(SPEAKERS, "Speakers", "Alpha", "speaker", OUT);
        settings.remember_device_preset(HEADPHONES, "Headphones", "Beta", "headphones", OUT);
        let (mut app, engine, _dir) = started_with(settings);
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));

        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert!(
            engine.take_sent().contains(&UiToAudio::SelectDevice {
                node_name: HEADPHONES.to_owned(),
                direction: OUT,
            }),
            "the saved headphones are asked for"
        );
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(app.settings.output_preset, "Beta");
    }

    #[test]
    fn the_saved_device_plugged_back_in_brings_back_its_preset() {
        let (mut app, engine, _dir) = on_the_headphones();
        app.settings
            .remember_device_preset(HEADPHONES, "Headphones", "Beta", "headphones", OUT);
        // Unplugged: the engine takes the speakers, and their Alpha.
        engine.feed(AudioToUi::Devices(without_the_headphones()));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        // Plugged back in: the priority list takes the lane back to them, and they bring Beta.
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
    }

    /// [`two_lane_devices`] with the headphones unplugged.
    fn without_the_headphones() -> Vec<AudioDevice> {
        two_lane_devices()
            .into_iter()
            .filter(|d| d.name != HEADPHONES)
            .collect()
    }

    /// The saved run of [`saved_settings`] — the headphones on `Beta`, which they remember — just
    /// started, with `Alpha` picked before the engine has said anything: from the command line,
    /// where `crossfx --preset Alpha` at a cold start runs before the device list, or from the
    /// window.
    fn alpha_picked_at_a_cold_start(from_the_window: bool) -> (App, FakeEngine, tempfile::TempDir) {
        let mut settings = saved_settings(OUT);
        settings.remember_device_preset(HEADPHONES, "Headphones", "Beta", "headphones", OUT);
        let (mut app, engine, dir) = started_with(settings);
        if from_the_window {
            pick(&mut app, "Alpha");
        } else {
            let outcome = crate::commands::run(
                &mut app,
                &[crate::cli::Command::Preset(PresetCommand::Select(
                    "Alpha".to_owned(),
                ))],
            );
            assert!(!outcome.failed, "{}", outcome.stderr);
        }
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        let _ = engine.take_sent();
        (app, engine, dir)
    }

    #[test]
    fn a_preset_picked_at_a_cold_start_survives_the_saved_device_being_listed() {
        // The saved headphones are announced and then attached. The preset they remember is the
        // one the pick replaced: bringing it back would undo the pick, and the original moves the
        // preset only for a device other than the one it shows (`FxController.cpp:1645-1658`).
        for from_the_window in [false, true] {
            let (mut app, engine, _dir) = alpha_picked_at_a_cold_start(from_the_window);
            engine.feed(AudioToUi::Devices(two_lane_devices()));
            app.poll_audio();
            assert!(
                engine.take_sent().contains(&UiToAudio::SelectDevice {
                    node_name: HEADPHONES.to_owned(),
                    direction: OUT,
                }),
                "the saved headphones are still asked for"
            );
            assert_eq!(
                app.lane_preset(OUT),
                Some(("Alpha", false)),
                "listed, picked from the window: {from_the_window}"
            );
            engine.feed(attached(OUT, Some(HEADPHONES)));
            app.poll_audio();
            assert_eq!(selected(&app, OUT), Some(HEADPHONES));
            assert_eq!(
                app.lane_preset(OUT),
                Some(("Alpha", false)),
                "attached, picked from the window: {from_the_window}"
            );
            assert_eq!(app.settings.output_preset, "Alpha");
        }
    }

    #[test]
    fn a_preset_picked_at_a_cold_start_survives_the_saved_device_attaching_before_the_list() {
        for from_the_window in [false, true] {
            let (mut app, engine, _dir) = alpha_picked_at_a_cold_start(from_the_window);
            engine.feed(attached(OUT, Some(HEADPHONES)));
            app.poll_audio();
            assert_eq!(
                app.lane_preset(OUT),
                Some(("Alpha", false)),
                "attached, picked from the window: {from_the_window}"
            );
            engine.feed(AudioToUi::Devices(two_lane_devices()));
            app.poll_audio();
            assert_eq!(selected(&app, OUT), Some(HEADPHONES));
            assert_eq!(
                app.lane_preset(OUT),
                Some(("Alpha", false)),
                "listed, picked from the window: {from_the_window}"
            );
            assert_eq!(app.settings.output_preset, "Alpha");
        }
    }

    #[test]
    fn a_lane_back_on_the_device_it_was_on_after_a_reconnect_has_not_moved() {
        // The headphones went and the engine took the speakers, with their Alpha. Then the
        // connection dropped, and Beta was picked while the lane had no nodes: the speakers
        // coming back are the device the lane was on, not a move, and the pick stays.
        let (mut app, engine, _dir) = on_the_headphones();
        engine.feed(AudioToUi::Devices(without_the_headphones()));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));

        engine.feed(AudioToUi::Disconnected {
            reason: "the server went away".to_owned(),
        });
        engine.feed(attached(OUT, None));
        app.poll_audio();
        pick(&mut app, "Beta");
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
    }

    #[test]
    fn the_saved_device_listed_again_while_the_lane_has_no_nodes_still_brings_its_preset() {
        // The lane was last on the speakers, with their Alpha, when the connection dropped; the
        // headphones are back in the first list after it. That is a move, nodes or no nodes.
        // With the system's default deciding the engine is asked for them again (with a ranking
        // they compete by rank: `a_saved_device_that_comes_back_is_left_to_the_priority_list`).
        let mut settings = saved_settings(OUT);
        settings.follow_system_default = true;
        settings.remember_device_preset(SPEAKERS, "Speakers", "Alpha", "speaker", OUT);
        let (mut app, engine, _dir) = started_with(settings);
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        app.settings
            .remember_device_preset(HEADPHONES, "Headphones", "Beta", "headphones", OUT);
        engine.feed(AudioToUi::Devices(without_the_headphones()));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        let _ = engine.take_sent();

        engine.feed(AudioToUi::Disconnected {
            reason: "the server went away".to_owned(),
        });
        engine.feed(attached(OUT, None));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert!(
            engine.take_sent().contains(&UiToAudio::SelectDevice {
                node_name: HEADPHONES.to_owned(),
                direction: OUT,
            }),
            "the saved headphones are asked for again"
        );
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
    }

    #[test]
    fn a_microphone_the_engine_moves_to_brings_its_voice_preset_without_moving_the_window() {
        const USB: &str = "alsa_input.usb";
        let mut settings = saved_settings(OUT);
        settings.remember_device_preset(USB, "USB microphone", "Quiet", "microphone", IN);
        let (mut app, engine, _dir) = started_with(settings);
        let mut devices = two_lane_devices();
        devices.push(device(USB, IN, false));
        engine.feed(AudioToUi::Devices(devices));
        engine.feed(attached(OUT, Some(HEADPHONES)));
        engine.feed(attached(IN, Some(MIC)));
        app.poll_audio();
        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));
        assert_eq!(app.input_params().makeup_db, 9.0);

        engine.feed(attached(IN, Some(USB)));
        app.poll_audio();
        assert_eq!(app.state.direction, OUT, "the window stays on the speakers");
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
        assert_eq!(app.input_params().makeup_db, 0.0);
        assert_eq!(app.settings.input_preset, "Quiet");
    }

    fn listed_entry(name: &str, factory: bool, modified: bool) -> PresetEntry {
        PresetEntry {
            name: name.to_owned(),
            factory,
            modified,
        }
    }

    /// A headless app listing the factory `Jazz` and the user's `Mine`, with one of them selected.
    fn choosing(factory: bool, modified: bool) -> App {
        let mut app = headless();
        app.state.presets = vec![
            listed_entry("Jazz", true, false),
            listed_entry("Mine", false, false),
        ];
        let at = usize::from(!factory);
        app.state.presets[at].modified = modified;
        app.state.selected_preset = Some(at);
        app
    }

    #[test]
    fn the_menu_offers_a_preset_item_exactly_when_its_command_would_run() {
        // One rule for the hamburger and the command path (U15), and it is still the original's
        // enablement (`FxMainWindow.cpp:536-543`) but for Save New Preset, which a preset with no
        // unsaved changes offers too, to save a copy (0.4.0 audit #17), Export and Import,
        // which a preset with unsaved changes no longer greys out (#18), and the power, which
        // greys out none of them (R7).
        for factory in [true, false] {
            for modified in [false, true] {
                for power in [true, false] {
                    let mut app = choosing(factory, modified);
                    app.state.power = power;
                    let menu = app.preset_menu();
                    let runs = |command: P| match app.preset_command_allowed(&command) {
                        Ok(()) => true,
                        Err(refusal) => refusal.is_about_the_name(),
                    };
                    let case = format!("factory {factory}, modified {modified}, power {power}");
                    assert_eq!(menu.save_new, runs(P::SaveAs(String::new())), "{case}");
                    assert_eq!(menu.overwrite, runs(P::Overwrite), "{case}");
                    assert_eq!(menu.undo, runs(P::Undo), "{case}");
                    assert_eq!(menu.rename, runs(P::Rename(String::new())), "{case}");
                    assert_eq!(menu.delete, runs(P::Delete), "{case}");

                    assert!(menu.save_new, "{case}");
                    assert_eq!(menu.overwrite, modified && !factory, "{case}");
                    assert_eq!(menu.undo, modified, "{case}");
                    assert_eq!(menu.rename, !modified && !factory, "{case}");
                    assert_eq!(menu.delete, !factory, "{case}");
                    // Unsaved changes stand in the way of neither (0.4.0 audit #18), and nor
                    // does the power (R7).
                    assert!(menu.export, "{case}");
                    assert!(menu.import, "{case}");
                }
            }
        }
    }

    #[test]
    fn at_interface_save_new_export_and_import_are_offered_as_on_windows() {
        // 0.4.0 audit #17 and #18 at «Как в оригинальном FxSound LLC» = Interface: Save New Preset
        // only with unsaved changes (`FxMainWindow.cpp:535`, `FxController.cpp:405-411`), Export
        // Presets and Import Presets only without (`FxMainWindow.cpp:540-541`). At Off (above) a
        // clean preset is copied and both are always offered; the other items are the same at both.
        for level in [WindowsParity::Interface, WindowsParity::Sound] {
            for factory in [true, false] {
                for modified in [false, true] {
                    let mut app = choosing(factory, modified);
                    app.settings.windows_parity = level;
                    let menu = app.preset_menu();
                    let case = format!("{level:?}, factory {factory}, modified {modified}");
                    assert_eq!(menu.save_new, modified, "{case}");
                    assert_eq!(menu.export, !modified, "{case}");
                    assert_eq!(menu.import, !modified, "{case}");
                    assert_eq!(menu.overwrite, modified && !factory, "{case}");
                    assert_eq!(menu.undo, modified, "{case}");
                    assert_eq!(menu.rename, !modified && !factory, "{case}");
                    assert_eq!(menu.delete, !factory, "{case}");

                    let copy = app.preset_command_allowed(&P::SaveAs("Copy".into()));
                    if modified {
                        assert_eq!(copy, Ok(()), "{case}");
                    } else {
                        let preset = if factory { "Jazz" } else { "Mine" }.to_owned();
                        let refusal = copy.unwrap_err();
                        assert_eq!(refusal, Refusal::NothingToSaveAsNew { preset }, "{case}");
                        assert!(
                            refusal.to_string().contains("--windows-parity=off"),
                            "the refusal says how to copy: {refusal}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn at_interface_every_preset_item_goes_grey_with_the_power_as_on_windows() {
        // `FxMainWindow.cpp:535-541` ands every preset item with the power (0.4.0 audit R7 set
        // back at «Как в оригинальном FxSound LLC» = Interface). Off offers them either way
        // (above).
        for factory in [true, false] {
            for modified in [false, true] {
                let mut app = choosing(factory, modified);
                app.set_windows_parity(WindowsParity::Interface, false)
                    .expect("offered");
                app.state.power = false;
                let menu = app.preset_menu();
                let case = format!("factory {factory}, modified {modified}");
                assert_eq!(
                    menu,
                    PresetMenu {
                        save_new: false,
                        overwrite: false,
                        undo: false,
                        rename: false,
                        delete: false,
                        export: false,
                        import: false,
                    },
                    "{case}"
                );
                // The command line and D-Bus still pick and manage presets with the power off.
                assert!(
                    app.preset_command_allowed(&P::Delete).is_ok() || factory,
                    "{case}"
                );
            }
        }
    }

    #[test]
    fn a_new_level_reaches_the_window_and_its_palette_at_once() {
        // W2: what the window draws from Interface on follows the level set from anywhere.
        let mut app = headless();
        app.state.theme = ThemeMode::Light;
        assert_eq!(app.state.windows_parity, WindowsParity::Off);
        assert!(!app.palette().is_windows());
        app.set_windows_parity(WindowsParity::Interface, false)
            .expect("offered");
        assert_eq!(app.state.windows_parity, WindowsParity::Interface);
        assert!(app.palette().is_windows());
        assert_eq!(app.palette().mode(), ThemeMode::Light);
        app.set_windows_parity(WindowsParity::Off, false)
            .expect("offered");
        assert_eq!(app.state.windows_parity, WindowsParity::Off);
        assert!(!app.palette().is_windows());
    }

    #[test]
    fn a_new_level_redraws_the_tray_with_it() {
        // The tray cuts its playback devices as the original does from Interface on (0.4.0 audit
        // #31), so a level set from the command line, D-Bus or the slider reaches it at once.
        let mut app = headless();
        let _ = app.take_tray_refresh();
        assert_eq!(app.tray_state().windows_parity, WindowsParity::Off);
        app.set_windows_parity(WindowsParity::Interface, false)
            .expect("offered");
        assert!(app.take_tray_refresh());
        assert_eq!(app.tray_state().windows_parity, WindowsParity::Interface);
        app.set_windows_parity(WindowsParity::Interface, false)
            .expect("offered");
        assert!(!app.take_tray_refresh(), "the same level again is no news");
    }

    #[test]
    fn moving_a_slider_leaves_export_and_import_presets_offered() {
        // The report's scenario (0.4.0 audit #18): a slider moved, and Export Presets and Import
        // Presets went grey without a word, although neither touches the unsaved changes.
        let (mut app, _engine, _dir) = started_with(saved_settings(OUT));
        let menu = app.preset_menu();
        assert!(menu.export && menu.import, "{menu:?}");

        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        assert_eq!(
            app.lane_preset(OUT),
            Some(("Beta", true)),
            "the preset has changes"
        );
        let menu = app.preset_menu();
        assert!(menu.export && menu.import, "with unsaved changes: {menu:?}");
        assert!(menu.undo, "and the changes are the menu's to undo");

        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        let menu = app.preset_menu();
        assert!(
            menu.export && menu.import,
            "after an equalizer band: {menu:?}"
        );

        // Nor does the power (0.4.0 audit R7).
        app.handle(&[UiAction::TogglePower]);
        assert!(!app.state.power);
        let menu = app.preset_menu();
        assert!(menu.export && menu.import && menu.undo, "{menu:?}");
    }

    #[test]
    fn each_refusal_says_what_stands_in_the_way() {
        let refused = |app: &App, command: P| app.preset_command_allowed(&command).unwrap_err();
        let jazz = || "Jazz".to_owned();
        let mine = || "Mine".to_owned();

        let app = choosing(true, true);
        assert_eq!(
            refused(&app, P::Overwrite),
            Refusal::FactoryOverwrite { preset: jazz() }
        );
        assert_eq!(
            refused(&app, P::Rename("New".into())),
            Refusal::FactoryRename { preset: jazz() }
        );
        assert_eq!(
            refused(&app, P::Delete),
            Refusal::FactoryDelete { preset: jazz() }
        );
        assert_eq!(
            refused(&app, P::SaveAs("mine".into())),
            Refusal::NameTaken {
                name: "mine".into()
            },
            "names are compared ignoring case"
        );
        assert_eq!(refused(&app, P::SaveAs("  ".into())), Refusal::EmptyName);
        assert_eq!(app.preset_command_allowed(&P::SaveAs("New".into())), Ok(()));
        assert_eq!(app.preset_command_allowed(&P::Undo), Ok(()));

        let app = choosing(false, false);
        assert_eq!(
            refused(&app, P::Overwrite),
            Refusal::NothingToSave { preset: mine() }
        );
        // A clean preset is saved as a copy (0.4.0 audit #17).
        assert_eq!(app.preset_command_allowed(&P::SaveAs("New".into())), Ok(()));
        assert_eq!(
            refused(&app, P::Undo),
            Refusal::NothingToUndo { preset: mine() }
        );
        assert_eq!(
            refused(&app, P::Rename("Mine".into())),
            Refusal::NameTaken { name: mine() },
            "its own name, exactly, is no rename"
        );
        assert_eq!(
            app.preset_command_allowed(&P::Rename("Yours".into())),
            Ok(())
        );
        // Its own name in other letter case is (0.4.0 audit #19).
        assert_eq!(
            app.preset_command_allowed(&P::Rename("MINE".into())),
            Ok(())
        );
        assert_eq!(app.preset_command_allowed(&P::Delete), Ok(()));

        let app = choosing(false, true);
        assert_eq!(
            refused(&app, P::Rename("Yours".into())),
            Refusal::UnsavedChanges { preset: mine() }
        );
        assert_eq!(app.preset_command_allowed(&P::Overwrite), Ok(()));

        let mut app = choosing(false, true);
        app.state.selected_preset = None;
        for command in [
            P::SaveAs("New".into()),
            P::Overwrite,
            P::Undo,
            P::Rename("New".into()),
            P::Delete,
        ] {
            assert_eq!(refused(&app, command), Refusal::NoPresetSelected);
        }
        assert_eq!(
            refused(&app, P::Select("Nope".into())),
            Refusal::UnknownPreset {
                lane: OUT,
                name: "Nope".into(),
                other_lane_has_it: false,
            }
        );
        assert_eq!(
            app.preset_command_allowed(&P::Select("Jazz".into())),
            Ok(())
        );
        assert_eq!(app.preset_command_allowed(&P::Next), Ok(()));
        assert_eq!(app.preset_command_allowed(&P::Previous), Ok(()));
    }

    #[test]
    fn a_refusal_reads_as_the_reason_and_the_way_round_it() {
        let text = |refusal: Refusal| refusal.to_string();
        assert_eq!(
            text(Refusal::FactoryOverwrite {
                preset: "Jazz".into()
            }),
            "\"Jazz\" is a factory preset and cannot be overwritten; save the changes as a new \
             preset with --save_preset"
        );
        assert!(
            text(Refusal::UnsavedChanges {
                preset: "Mine".into()
            })
            .contains("--undo_preset")
        );
        assert_eq!(
            text(Refusal::NameTaken {
                name: "Rock".into()
            }),
            "a preset called \"Rock\" already exists"
        );
        assert_eq!(
            text(Refusal::LimitReached { max: 10 }),
            "the limit of 10 user presets is reached; delete one before saving another"
        );
        assert_eq!(
            text(Refusal::UnknownPreset {
                lane: OUT,
                name: "Loud".into(),
                other_lane_has_it: true,
            }),
            "no output preset is called \"Loud\"; it is an input preset, so add --edit=input to \
             select it"
        );
        assert!(!Refusal::NoPresetSelected.is_about_the_name());
        assert!(Refusal::EmptyName.is_about_the_name());
    }

    #[test]
    fn save_new_is_refused_at_the_user_preset_cap_and_the_menu_greys_it_out() {
        let mut app = choosing(true, true);
        app.settings.max_user_presets = 10;
        for n in 1..9 {
            app.state
                .presets
                .push(listed_entry(&format!("Mine {n}"), false, false));
        }
        assert_eq!(app.user_preset_count(), 9);
        assert_eq!(app.preset_command_allowed(&P::SaveAs("New".into())), Ok(()));
        assert!(app.preset_menu().save_new);

        app.state.presets.push(listed_entry("Mine 9", false, false));
        assert_eq!(
            app.preset_command_allowed(&P::SaveAs("New".into())),
            Err(Refusal::LimitReached { max: 10 })
        );
        assert!(!app.preset_menu().save_new);
    }

    #[test]
    fn a_switch_whose_stash_cannot_be_written_is_refused_and_keeps_the_edits() {
        // Review C ap1-1: the switch used to go on past a failed stash, the edits existed nowhere
        // and the list kept the `*` that promised them.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Music");
        add_user_preset(&mut app, "Other");
        pick(&mut app, "Music");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 8.0)]);
        // A file where the autosave folder goes: nothing can be stashed.
        let blocker = dir.path().join("user/AutoSave");
        std::fs::write(&blocker, "").expect("block the autosave folder");
        let _ = app.drain_events();

        pick(&mut app, "Other");
        let selected = app.state.preset().expect("a selection");
        assert_eq!(selected.name, "Music", "the switch is refused");
        assert!(selected.modified, "the edits are still unsaved");
        let notices: Vec<AppEvent> = app
            .drain_events()
            .into_iter()
            .filter(|event| matches!(event, AppEvent::Notice { .. }))
            .collect();
        assert_eq!(
            notices,
            [AppEvent::Notice {
                message: tr_args("Could not save %s", &["Music"])
            }]
        );

        // Once the folder can be written, the same pick stashes the edits that were kept.
        std::fs::remove_file(&blocker).expect("unblock");
        pick(&mut app, "Other");
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Other"));
        let (stashed, from_autosave) = app.presets.load("Music").expect("load");
        assert!(from_autosave);
        assert!(stashed.effect(Effect::Bass) > 0.5, "the edits survived");
    }

    #[test]
    fn a_periodic_stash_that_cannot_be_written_is_said_once_per_burst_of_edits() {
        // Review C ap1-1, round 2: the minute's stash failed into the log, and so did the one on
        // the way out, so a user who edited and then quit lost the edits without a word.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Music");
        pick(&mut app, "Music");
        let blocker = dir.path().join("user/AutoSave");
        std::fs::write(&blocker, "").expect("block the autosave folder");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 8.0)]);
        let _ = app.drain_events();
        let notices = |app: &mut App| -> Vec<AppEvent> {
            app.drain_events()
                .into_iter()
                .filter(|event| matches!(event, AppEvent::Notice { .. }))
                .collect()
        };

        let due = app.autosave_due.expect("the edit starts the clock");
        app.poll_audio_at(due);
        assert_eq!(
            notices(&mut app),
            [AppEvent::Notice {
                message: tr_args("Could not save %s", &["Music"])
            }]
        );
        assert!(app.state.preset().expect("a selection").modified);
        app.poll_audio_at(due + AUTOSAVE_INTERVAL);
        assert_eq!(
            notices(&mut app),
            Vec::<AppEvent>::new(),
            "once, until the next edit"
        );

        // The next edit tries again, and a stash that is written says nothing.
        std::fs::remove_file(&blocker).expect("unblock");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        let _ = app.drain_events();
        let due = app.autosave_due.expect("the edit starts the clock again");
        app.poll_audio_at(due);
        assert_eq!(notices(&mut app), Vec::<AppEvent>::new());
        let (stashed, from_autosave) = app.presets.load("Music").expect("load");
        assert!(from_autosave, "the edits reached their autosave");
        assert!(stashed.effect(Effect::Bass) > 0.5);
    }

    #[test]
    fn exporting_from_the_window_writes_the_saved_preset_not_its_unsaved_edits() {
        // The original's PR #155 (U16): the edits live in the autosave until they are saved.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Music");
        add_user_preset(&mut app, "Other");
        pick(&mut app, "Music");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 8.0)]);
        // Switching away stashes the edits in the autosave, which the store prefers on load.
        pick(&mut app, "Other");
        let (stashed, from_autosave) = app.presets.load("Music").expect("load");
        assert!(from_autosave);
        assert!(
            stashed.effect(Effect::Bass) > 0.5,
            "the edits are in the autosave"
        );

        let mut state = ExportState {
            presets: vec!["Music".into()],
            selected: [0].into_iter().collect(),
            ..ExportState::default()
        };
        app.handle_export(&PresetsAction::Export, &mut state);
        assert_eq!(state.finished, Some(true));
        let exported =
            crossfx_preset::load(&dir.path().join("export/Music.fac")).expect("the export");
        assert_eq!(
            exported.effect(Effect::Bass),
            0.0,
            "as saved, not as edited"
        );
    }

    #[test]
    fn exporting_a_voice_preset_writes_it_as_saved_too() {
        let (mut app, dir) = with_store();
        let voices_dir = use_voices(
            &mut app,
            &[crossfx_preset::input::InputPreset {
                name: "Loud".to_owned(),
                makeup_db: 9.0,
                ..crossfx_preset::input::InputPreset::default()
            }],
        );
        app.handle(&[UiAction::SetEditDirection(IN)]);
        pick(&mut app, "Loud");
        app.handle(&[UiAction::SetMasterGain(-4.0)]);
        let edited = app.lane_snapshot(IN).expect("a voice preset").0;
        app.autosave_lane_preset(&edited);

        let mut state = ExportState {
            lane: IN,
            presets: vec!["Loud".into()],
            selected: [0].into_iter().collect(),
            ..ExportState::default()
        };
        app.handle_export(&PresetsAction::Export, &mut state);
        assert_eq!(state.finished, Some(true));
        let exported = InputPreset::load(&dir.path().join("export/Loud.toml")).expect("the export");
        assert_eq!(exported.makeup_db, 9.0, "as saved, not as edited");
        drop(voices_dir);
    }

    // ---- the device priority list (U4) ----------------------------------------------------------

    const DOCK: &str = "alsa_output.dock";

    fn rankings(sent: &[UiToAudio]) -> Vec<(DeviceDirection, Vec<String>)> {
        sent.iter()
            .filter_map(|message| match message {
                UiToAudio::SetDevicePriority {
                    direction, names, ..
                } => Some((*direction, names.clone())),
                _ => None,
            })
            .collect()
    }

    fn owned(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn listed(app: &App) -> Vec<&str> {
        app.state.devices.iter().map(|d| d.name.as_str()).collect()
    }

    /// A start from `settings` that has had the two-lane device list, and the engine's answer
    /// that the speakers' lane is on `output`.
    fn listed_with(settings: Settings, output: &str) -> (App, FakeEngine, tempfile::TempDir) {
        let (mut app, engine, dir) = started_with(settings);
        engine.feed(attached(OUT, Some(output)));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        (app, engine, dir)
    }

    #[test]
    fn the_ranking_the_settings_file_holds_goes_to_the_engine_at_start() {
        let mut settings = saved_settings(OUT);
        settings.remember_device_preset(SPEAKERS, "Speakers", "", "", OUT);
        settings.remember_device_preset(MIC, "Mic", "", "", IN);
        settings.remember_device_preset(HEADPHONES, "Headphones", "", "", OUT);
        let messages = startup_messages(&settings);
        assert_eq!(
            rankings(&messages),
            [(OUT, owned(&[SPEAKERS, HEADPHONES])), (IN, owned(&[MIC]))]
        );
    }

    #[test]
    fn the_engine_is_started_with_the_rankings_and_the_volumes_before_its_first_pair() {
        // BU8: a ranking that only follows the start as a message may reach the engine after the
        // output lane's first pair was built by the original's rules.
        let mut settings = saved_settings(OUT);
        settings.remember_device_preset(SPEAKERS, "Speakers", "", "", OUT);
        settings.remember_device_preset(MIC, "Mic", "", "", IN);
        settings.remember_device_preset(HEADPHONES, "Headphones", "", "", OUT);
        settings.prioritize_new_output = true;
        let volume = TargetVolume {
            direction: OUT,
            target: HEADPHONES.to_owned(),
            port: "analog-output-headphones".to_owned(),
            channel_volumes: vec![0.3, 0.3],
            mute: false,
            extra: toml::Table::new(),
        };
        settings.device_volumes = vec![volume.clone()];

        let options = engine_start_options(&settings, "ru");
        assert_eq!(options.language.as_deref(), Some("ru"));
        assert_eq!(options.target_volumes, [volume]);
        assert_eq!(
            options.output_priority,
            crossfx_audio::DevicePriority {
                names: owned(&[SPEAKERS, HEADPHONES]),
                new_devices_first: true,
            }
        );
        assert_eq!(options.input_priority.names, owned(&[MIC]));
        assert!(options.input_priority.new_devices_first);
        // A saved device says from the start whose it is; a lane left off has none.
        let mut saved = settings.clone();
        saved.set_device_name(OUT, HEADPHONES);
        saved.set_device_name(IN, MIC);
        for enabled in [true, false] {
            saved.output_enabled = enabled;
            saved.input_enabled = enabled;
            let options = engine_start_options(&saved, "ru");
            let expected = if enabled { [HEADPHONES, MIC] } else { ["", ""] };
            assert_eq!(
                [
                    options.output_device.as_str(),
                    options.input_device.as_str()
                ],
                expected
            );
        }
        assert_eq!(
            rankings(&startup_messages(&settings)),
            [
                (OUT, options.output_priority.names.clone()),
                (IN, options.input_priority.names.clone())
            ],
            "the messages that follow say the same"
        );

        // Following the system's default, neither lane is ranked.
        settings.follow_system_default = true;
        let options = engine_start_options(&settings, "en");
        assert!(options.output_priority.names.is_empty());
        assert!(options.input_priority.names.is_empty());
    }

    #[test]
    fn the_engine_is_started_with_the_power_and_the_speakers_lane_as_they_were_left() {
        // A power left off or a speakers' lane left `Off`, said only as messages after the start,
        // could reach the engine after its first pair had claimed the default sink and moved every
        // playing stream onto CrossFX, to be moved back a moment later.
        let settings = saved_settings(OUT);
        let options = engine_start_options(&settings, "en");
        assert!(options.want_default && options.output_enabled);

        let mut settings = saved_settings(OUT);
        settings.power = false;
        let options = engine_start_options(&settings, "en");
        assert!(!options.want_default);
        assert!(options.output_enabled);
        assert_eq!(
            default_wishes(&startup_messages(&settings)),
            [(OUT, false), (IN, false)],
            "the messages that follow say the same"
        );

        let mut settings = saved_settings(OUT);
        settings.set_lane_enabled(OUT, false);
        let options = engine_start_options(&settings, "en");
        assert!(options.want_default);
        assert!(!options.output_enabled);
        assert!(
            startup_messages(&settings).contains(&UiToAudio::DetachLane(OUT)),
            "and the message that follows says the same"
        );
    }

    #[test]
    fn the_engine_is_started_with_the_sound_mode_the_settings_hold() {
        // Built on `auto`, an explicit cable would first claim the FxSound device and move every
        // stream there (the selector design §7.5, "When it runs": at start).
        let settings = saved_settings(OUT);
        assert_eq!(
            engine_start_options(&settings, "en").audio_mode,
            crossfx_core::AudioMode::Auto
        );
        for mode in [
            crossfx_core::AudioMode::Cable,
            crossfx_core::AudioMode::Apo,
            crossfx_core::AudioMode::Other("later".to_owned()),
        ] {
            let mut settings = saved_settings(OUT);
            settings.audio_mode = mode.clone();
            assert_eq!(engine_start_options(&settings, "en").audio_mode, mode);
        }
    }

    #[test]
    fn a_device_list_puts_every_device_on_the_priority_list_and_the_engine_is_told_first() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        let sent = engine.take_sent();
        // The saved device first, then the rest as listed; the microphone on its own list.
        assert_eq!(
            rankings(&sent),
            [(OUT, owned(&[HEADPHONES, SPEAKERS])), (IN, owned(&[MIC]))]
        );
        let first_select = sent
            .iter()
            .position(|m| matches!(m, UiToAudio::SelectDevice { .. }))
            .expect("the saved devices are announced");
        let last_ranking = sent
            .iter()
            .rposition(|m| matches!(m, UiToAudio::SetDevicePriority { .. }))
            .expect("rankings");
        assert!(
            last_ranking < first_select,
            "ranked before any lane is attached: {sent:?}"
        );
        assert_eq!(app.settings.device_configs.len(), 3);
        assert!(
            app.settings_dirty,
            "the list is written to the settings file"
        );
        assert_eq!(app.settings.preset_for_device(SPEAKERS, OUT), None);

        // The same list again teaches nothing and says nothing.
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert!(rankings(&engine.take_sent()).is_empty());
    }

    #[test]
    fn the_combos_and_the_tray_list_devices_in_their_rank_order() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        assert_eq!(listed(&app), [HEADPHONES, SPEAKERS, MIC]);
        let tray: Vec<String> = app
            .tray_state()
            .devices
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(tray, [HEADPHONES, SPEAKERS, MIC]);
        let _ = engine.take_sent();
        let _ = app.drain_events();
        let _ = app.take_tray_refresh();

        // The speakers moved to the top in Settings: the lists follow, the engine is told, and the
        // lane stays where it is, as dragging a row of the original's list moves nothing.
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::MoveDeviceUp(1), &mut pane);
        assert_eq!(listed(&app), [SPEAKERS, HEADPHONES, MIC]);
        // No device came or went, so the stream hears nothing; the tray is redrawn in the new order.
        assert_eq!(app.drain_events(), []);
        assert!(app.take_tray_refresh());
        assert_eq!(
            engine.take_sent(),
            [UiToAudio::SetDevicePriority {
                direction: OUT,
                names: owned(&[SPEAKERS, HEADPHONES]),
                new_devices_first: false,
            }]
        );
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(
            pane.devices
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            [SPEAKERS, HEADPHONES]
        );
        assert_eq!(
            pane.selected_device,
            Some(0),
            "the moved row stays selected"
        );
        let tray: Vec<String> = app
            .tray_state()
            .devices
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(tray, [SPEAKERS, HEADPHONES, MIC]);
    }

    #[test]
    fn a_new_device_goes_to_the_bottom_and_takes_nothing() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let _ = engine.take_sent();
        let mut more = two_lane_devices();
        more.push(device(DOCK, OUT, false));
        engine.feed(AudioToUi::Devices(more));
        app.poll_audio();
        let sent = engine.take_sent();
        assert_eq!(
            rankings(&sent),
            [(OUT, owned(&[HEADPHONES, SPEAKERS, DOCK]))]
        );
        assert!(select_devices(&sent).is_empty(), "{sent:?}");
        assert_eq!(listed(&app), [HEADPHONES, SPEAKERS, DOCK, MIC]);
    }

    #[test]
    fn ticking_prioritize_new_devices_tells_the_engine_where_a_newcomer_goes_at_once() {
        // The engine places a device it has not been told about before the app's list can rank
        // it, so where a newcomer goes travels with every ranking and again when it changes.
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let _ = engine.take_sent();
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::SetPrioritizeNewOutput(true), &mut pane);
        let sent = engine.take_sent();
        let firsts: Vec<_> = sent
            .iter()
            .filter_map(|message| match message {
                UiToAudio::SetDevicePriority {
                    direction,
                    new_devices_first,
                    ..
                } => Some((*direction, *new_devices_first)),
                _ => None,
            })
            .collect();
        assert_eq!(firsts, [(OUT, true), (IN, true)]);
        app.handle_settings(&SettingsAction::SetPrioritizeNewOutput(true), &mut pane);
        assert!(
            engine.take_sent().is_empty(),
            "the same setting again changes nothing"
        );
        let mut settings = saved_settings(OUT);
        settings.prioritize_new_output = true;
        assert!(startup_messages(&settings).iter().any(|message| matches!(
            message,
            UiToAudio::SetDevicePriority {
                new_devices_first: true,
                ..
            }
        )));
    }

    #[test]
    fn with_new_devices_prioritised_a_newcomer_goes_to_the_top_and_takes_its_lane() {
        let mut settings = saved_settings(OUT);
        settings.prioritize_new_output = true;
        let (mut app, engine, _dir) = listed_with(settings, HEADPHONES);
        let _ = engine.take_sent();
        let mut more = two_lane_devices();
        more.push(device(DOCK, OUT, false));
        engine.feed(AudioToUi::Devices(more));
        app.poll_audio();
        let sent = engine.take_sent();
        // Ranked first, then asked for: the engine ran its rules before the ranking named it.
        assert_eq!(
            sent,
            [
                UiToAudio::SetDevicePriority {
                    direction: OUT,
                    names: owned(&[DOCK, HEADPHONES, SPEAKERS]),
                    new_devices_first: true,
                },
                select(DOCK, OUT),
            ]
        );
        assert_eq!(
            selected(&app, OUT),
            Some(DOCK),
            "shown while it is asked for"
        );
        assert_eq!(
            app.settings.device_name(OUT),
            DOCK,
            "as the original's setOutput saves it"
        );
        assert_eq!(app.state.direction, OUT);
        // The engine's answer is the move the lane asked for: no preset comes with it.
        engine.feed(attached(OUT, Some(DOCK)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(DOCK));
        // And the next list does not ask again.
        let mut again = two_lane_devices();
        again.push(device(DOCK, OUT, false));
        engine.feed(AudioToUi::Devices(again));
        app.poll_audio();
        assert!(select_devices(&engine.take_sent()).is_empty());
    }

    #[test]
    fn with_new_devices_prioritised_a_cable_just_installed_takes_no_lane_and_is_saved_for_none() {
        // VB-Cable installed while CrossFX runs, both lanes on: the engine's next list carries both
        // of its sides, before any lane's rules have stood on it. Promoted, the speakers' lane
        // would play into it and the microphone's record from it — and both be saved so.
        const CABLE_IN: &str = "{0.0.0.00000000}.{cable-in}";
        const CABLE_OUT: &str = "{0.0.1.00000000}.{cable-out}";
        let mut settings = saved_settings(OUT);
        settings.prioritize_new_output = true;
        let (mut app, engine, _dir) = listed_with(settings, HEADPHONES);
        let _ = engine.take_sent();
        let saved = [
            app.settings.device_name(OUT).to_owned(),
            app.settings.device_name(IN).to_owned(),
        ];
        let mut more = two_lane_devices();
        for (name, direction) in [(CABLE_IN, OUT), (CABLE_OUT, IN)] {
            more.push(AudioDevice {
                description: "CABLE (VB-Audio Virtual Cable)".into(),
                is_virtual: true,
                ..device(name, direction, true)
            });
        }
        engine.feed(AudioToUi::Devices(more));
        app.poll_audio();
        let sent = engine.take_sent();
        assert!(select_devices(&sent).is_empty(), "{sent:?}");
        assert_eq!(
            [app.settings.device_name(OUT), app.settings.device_name(IN)],
            [saved[0].as_str(), saved[1].as_str()]
        );
        // Ranked, below every real device: offered all the same.
        assert_eq!(
            rankings(&sent),
            [
                (OUT, owned(&[HEADPHONES, SPEAKERS, CABLE_IN])),
                (IN, owned(&[MIC, CABLE_OUT]))
            ]
        );
    }

    #[test]
    fn a_first_ranking_puts_a_cable_windows_made_the_default_below_the_real_devices() {
        // The first run on a machine where Windows gave VB-Cable, just installed, every role.
        const CABLE_IN: &str = "{0.0.0.00000000}.{cable-in}";
        const CABLE_OUT: &str = "{0.0.1.00000000}.{cable-out}";
        let (mut app, engine, _dir) = started_with(Settings::default());
        let cable = |name: &str, direction| AudioDevice {
            description: "CABLE (VB-Audio Virtual Cable)".into(),
            is_virtual: true,
            ..device(name, direction, true)
        };
        engine.feed(AudioToUi::Devices(vec![
            cable(CABLE_IN, OUT),
            device(SPEAKERS, OUT, false),
            cable(CABLE_OUT, IN),
            device(MIC, IN, false),
        ]));
        app.poll_audio();
        assert_eq!(
            rankings(&engine.take_sent()),
            [
                (OUT, owned(&[SPEAKERS, CABLE_IN])),
                (IN, owned(&[MIC, CABLE_OUT]))
            ]
        );
    }

    #[test]
    fn a_prioritised_newcomer_moves_no_lane_that_is_off_or_follows_the_system() {
        for (lane_off, following) in [(true, false), (false, true)] {
            let mut settings = saved_settings(OUT);
            settings.prioritize_new_output = true;
            settings.follow_system_default = following;
            settings.set_lane_enabled(IN, !lane_off);
            let (mut app, engine, _dir) = listed_with(settings, HEADPHONES);
            let _ = engine.take_sent();
            let mut more = two_lane_devices();
            more.push(device("alsa_input.webcam", IN, false));
            engine.feed(AudioToUi::Devices(more));
            app.poll_audio();
            let sent = engine.take_sent();
            assert!(
                select_devices(&sent).is_empty(),
                "lane off {lane_off}, following {following}: {sent:?}"
            );
            // Still at the top of the microphones' list, for when the lane or the list is back.
            assert_eq!(
                priority::ranked(&app.settings, IN)
                    .map(|config| config.device_id.as_str())
                    .collect::<Vec<_>>(),
                ["alsa_input.webcam", MIC]
            );
        }
    }

    /// In APO mode the engine takes no output the effect is not set up on: a newcomer saved as the
    /// lane's would be its device in the next mode, though it never played.
    #[test]
    fn a_prioritised_newcomer_takes_no_output_in_apo_mode() {
        let mut settings = saved_settings(OUT);
        settings.prioritize_new_output = true;
        let (mut app, engine, _dir) = listed_with(settings, HEADPHONES);
        app.audio_mode = apo_in_force();
        let saved = app.settings.device_name(OUT).to_owned();
        let _ = engine.take_sent();
        let mut more = two_lane_devices();
        more.push(device("alsa_output.usb-dac", OUT, false));
        more.push(device("alsa_input.webcam", IN, false));
        engine.feed(AudioToUi::Devices(more));
        app.poll_audio();
        assert_eq!(app.settings.device_name(OUT), saved);
        let sent = engine.take_sent();
        assert_eq!(
            select_devices(&sent),
            [&UiToAudio::SelectDevice {
                node_name: "alsa_input.webcam".to_owned(),
                direction: IN,
            }],
            "a microphone is prioritised all the same: {sent:?}"
        );
    }

    #[test]
    fn following_the_systems_default_gives_the_engine_no_ranking_until_it_is_switched_back() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let _ = engine.take_sent();
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::SetFollowSystemDefault(true), &mut pane);
        assert!(app.settings.follow_system_default);
        assert!(pane.settings.follow_system_default);
        assert_eq!(
            rankings(&engine.take_sent()),
            [(OUT, Vec::new()), (IN, Vec::new())]
        );
        // The list itself is kept, and still orders the combos.
        assert_eq!(app.settings.device_configs.len(), 3);
        assert_eq!(listed(&app), [HEADPHONES, SPEAKERS, MIC]);
        assert!(startup_messages(&app.settings).iter().all(
            |m| !matches!(m, UiToAudio::SetDevicePriority { names, .. } if !names.is_empty())
        ));

        app.handle_settings(&SettingsAction::SetFollowSystemDefault(false), &mut pane);
        assert_eq!(
            rankings(&engine.take_sent()),
            [(OUT, owned(&[HEADPHONES, SPEAKERS])), (IN, owned(&[MIC]))]
        );
    }

    #[test]
    fn the_microphone_pane_ranks_the_microphones() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let mut more = two_lane_devices();
        more.push(device("alsa_input.webcam", IN, false));
        engine.feed(AudioToUi::Devices(more));
        app.poll_audio();
        let _ = engine.take_sent();

        let mut pane = app.settings_state();
        let rows = |pane: &SettingsState| -> Vec<String> {
            pane.microphones.iter().map(|row| row.id.clone()).collect()
        };
        assert_eq!(rows(&pane), [MIC, "alsa_input.webcam"]);
        // Neither remembers a voice preset yet: both combos show the placeholder.
        assert!(pane.microphones.iter().all(|row| row.preset.is_none()));
        assert!(pane.microphones.iter().all(|row| row.present));

        app.handle_settings(&SettingsAction::MoveMicrophoneDown(0), &mut pane);
        assert_eq!(rows(&pane), ["alsa_input.webcam", MIC]);
        assert_eq!(
            engine.take_sent(),
            [UiToAudio::SetDevicePriority {
                direction: IN,
                names: owned(&["alsa_input.webcam", MIC]),
                new_devices_first: false,
            }]
        );
        assert_eq!(
            listed(&app),
            [HEADPHONES, SPEAKERS, "alsa_input.webcam", MIC]
        );
        // The speakers' list is not touched by it.
        assert_eq!(
            pane.devices
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            [HEADPHONES, SPEAKERS]
        );

        app.handle_settings(&SettingsAction::MoveMicrophoneUp(1), &mut pane);
        assert_eq!(rows(&pane), [MIC, "alsa_input.webcam"]);

        // A microphone that is gone can be forgotten; the speakers' rows keep their numbers.
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        app.refresh_settings_state(&mut pane);
        assert!(!pane.microphones[1].present);
        app.handle_settings(&SettingsAction::RemoveMicrophone(1), &mut pane);
        assert_eq!(rows(&pane), [MIC]);
        assert_eq!(pane.devices.len(), 2);
    }

    // ---- a voice preset per microphone, from Settings ▸ Microphone ------------------------------

    const HEADSET_MIC: &str = "alsa_input.headset";

    /// [`two_lane_devices`] and a headset's microphone, which is not the default.
    fn two_microphones() -> Vec<AudioDevice> {
        let mut devices = two_lane_devices();
        devices.push(device(HEADSET_MIC, IN, false));
        devices
    }

    /// A start from [`saved_settings`] editing the speakers, with [`two_microphones`] listed: the
    /// headphones on `Beta`, the microphone lane on [`MIC`] with `Loud`.
    fn two_microphones_listed() -> (App, FakeEngine, tempfile::TempDir) {
        let (mut app, engine, dir) = started_with(saved_settings(OUT));
        engine.feed(AudioToUi::Devices(two_microphones()));
        app.poll_audio();
        assert_eq!(selected(&app, IN), Some(MIC));
        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));
        assert_eq!(app.state.direction, OUT);
        (app, engine, dir)
    }

    /// The row of `lane`'s priority list that shows `node_name`.
    fn lane_row(pane: &SettingsState, lane: DeviceDirection, node_name: &str) -> usize {
        let rows = match lane {
            OUT => &pane.devices,
            IN => &pane.microphones,
        };
        rows.iter()
            .position(|row| row.id == node_name)
            .unwrap_or_else(|| panic!("no row for {node_name}"))
    }

    /// What the combo of `node_name`'s row shows: its preset's name, or `None` for the
    /// placeholder.
    fn row_preset<'a>(
        pane: &'a SettingsState,
        lane: DeviceDirection,
        node_name: &str,
    ) -> Option<&'a str> {
        let (rows, presets) = match lane {
            OUT => (&pane.devices, &pane.presets),
            IN => (&pane.microphones, &pane.input_presets),
        };
        rows[lane_row(pane, lane, node_name)]
            .preset
            .map(|at| presets[at].as_str())
    }

    /// Pick `preset` in the combo of `node_name`'s row of `lane`'s list.
    fn set_row_preset(
        app: &mut App,
        pane: &mut SettingsState,
        lane: DeviceDirection,
        node_name: &str,
        preset: &str,
    ) {
        let device = lane_row(pane, lane, node_name);
        app.handle_settings(
            &SettingsAction::SetDevicePreset {
                direction: lane,
                device,
                preset: preset.to_owned(),
            },
            pane,
        );
    }

    #[test]
    fn a_microphones_row_offers_the_voice_presets_and_remembers_the_one_picked_for_it_alone() {
        let (mut app, _engine, _dir) = two_microphones_listed();
        let mut pane = app.settings_state();
        assert_eq!(pane.input_presets, ["Loud", "Quiet"], "the voice set");
        assert_eq!(
            pane.presets,
            ["Alpha", "Beta"],
            "and the speakers' beside it"
        );
        assert_eq!(row_preset(&pane, IN, HEADSET_MIC), None, "nothing yet");
        let speakers_rows = pane.devices.clone();

        set_row_preset(&mut app, &mut pane, IN, HEADSET_MIC, "Quiet");
        assert_eq!(
            app.settings.preset_for_device(HEADSET_MIC, IN),
            Some("Quiet")
        );
        assert_eq!(
            row_preset(&pane, IN, HEADSET_MIC),
            Some("Quiet"),
            "the row follows"
        );
        assert_eq!(pane.settings.device_configs, app.settings.device_configs);
        // The headset is not the microphone in use: its preset waits for it.
        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));
        assert_eq!(row_preset(&pane, IN, MIC), None);
        assert_eq!(
            pane.devices, speakers_rows,
            "the speakers' rows are not touched"
        );
        assert_eq!(app.settings.preset_for_device(HEADSET_MIC, OUT), None);
        // A pane opened afresh shows it again.
        assert_eq!(
            row_preset(&app.settings_state(), IN, HEADSET_MIC),
            Some("Quiet")
        );

        // A speakers' preset is no microphone's, and a name the store no longer has — deleted
        // under the open pane — binds nothing.
        for stranger in ["Beta", "Gone"] {
            set_row_preset(&mut app, &mut pane, IN, HEADSET_MIC, stranger);
            assert_eq!(
                app.settings.preset_for_device(HEADSET_MIC, IN),
                Some("Quiet"),
                "{stranger}"
            );
        }
    }

    #[test]
    fn a_voice_preset_given_to_the_microphone_in_use_applies_at_once_whichever_lane_is_edited() {
        // As on the speakers (the original's 83ccf5e): the row of the device a lane is on is the
        // lane's preset from then on, not only the next time the device comes back.
        let (mut app, engine, _dir) = two_microphones_listed();
        let mut pane = app.settings_state();
        set_row_preset(&mut app, &mut pane, IN, MIC, "Quiet");
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
        assert_eq!(app.settings.input_preset, "Quiet");
        assert_eq!(
            engine.input_params().expect("published").makeup_db,
            0.0,
            "Quiet's makeup, where Loud's is 9 dB"
        );
        assert_eq!(app.state.direction, OUT, "the window stays on the speakers");
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(row_preset(&pane, IN, MIC), Some("Quiet"));

        let (mut app, _engine, _dir) = editing_the_microphone();
        let mut pane = app.settings_state();
        set_row_preset(&mut app, &mut pane, IN, MIC, "Quiet");
        assert_eq!(
            app.state.preset().map(|p| p.name.as_str()),
            Some("Quiet"),
            "the window shows it"
        );
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
    }

    #[test]
    fn switching_microphones_brings_back_the_voice_preset_each_row_gave_it() {
        let (mut app, _engine, _dir) = two_microphones_listed();
        let mut pane = app.settings_state();
        set_row_preset(&mut app, &mut pane, IN, MIC, "Quiet");
        set_row_preset(&mut app, &mut pane, IN, HEADSET_MIC, "Loud");
        for (microphone, preset) in [
            (HEADSET_MIC, "Loud"),
            (MIC, "Quiet"),
            (HEADSET_MIC, "Loud"),
            (MIC, "Quiet"),
        ] {
            app.handle(&[UiAction::SelectInput(device_at(&app, microphone))]);
            assert_eq!(
                app.lane_preset(IN),
                Some((preset, false)),
                "on {microphone}"
            );
        }
        assert_eq!(
            app.lane_preset(OUT),
            Some(("Beta", false)),
            "the speakers kept theirs"
        );
    }

    #[test]
    fn the_voice_presets_the_microphones_rows_gave_them_survive_a_restart() {
        let (mut app, _engine, dir) = two_microphones_listed();
        let mut pane = app.settings_state();
        set_row_preset(&mut app, &mut pane, IN, MIC, "Quiet");
        set_row_preset(&mut app, &mut pane, IN, HEADSET_MIC, "Loud");
        let file = dir.path().join("settings.toml");
        app.settings()
            .save_to(&file)
            .expect("the settings are written");

        let engine = FakeEngine::new();
        let mut store =
            PresetStore::with_dirs(vec![dir.path().join("factory")], dir.path().join("user"));
        store.rescan();
        let mut app =
            App::start_for_tests(Settings::load_from(&file), store, voices(&dir), &engine);
        engine.feed(AudioToUi::Devices(two_microphones()));
        app.poll_audio();

        let pane = app.settings_state();
        assert_eq!(row_preset(&pane, IN, MIC), Some("Quiet"));
        assert_eq!(row_preset(&pane, IN, HEADSET_MIC), Some("Loud"));
        assert_eq!(
            app.lane_preset(IN),
            Some(("Quiet", false)),
            "the microphone in use came back with its own"
        );
        app.handle(&[UiAction::SelectInput(device_at(&app, HEADSET_MIC))]);
        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));
        app.handle(&[UiAction::SelectInput(device_at(&app, MIC))]);
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
    }

    /// What renaming and then deleting a device's preset does on `lane`: the user preset `Mine`
    /// saved on the device the lane is on, `in_use`, and given to `other` in its row of the
    /// lane's Settings list, is renamed `Yours` and then deleted, and the lane then moves to
    /// `other`. Returns, after each step, what the two rows show and the lane's preset.
    fn rename_then_delete_a_device_preset(
        mut app: App,
        lane: DeviceDirection,
        in_use: &str,
        other: &str,
    ) -> Vec<(Option<String>, Option<String>, Option<String>)> {
        let select = |at| match lane {
            OUT => UiAction::SelectOutput(at),
            IN => UiAction::SelectInput(at),
        };
        app.handle(&[select(device_at(&app, in_use))]);
        app.handle(&[UiAction::SetBandGain(0, 6.0)]);
        app.handle(&[UiAction::SavePresetAs("Mine".into())]);
        let mut pane = app.settings_state();
        set_row_preset(&mut app, &mut pane, lane, other, "Mine");

        let mut steps = Vec::new();
        let mut note = |app: &App, pane: &mut SettingsState| {
            app.refresh_settings_state(pane);
            steps.push((
                row_preset(pane, lane, in_use).map(ToOwned::to_owned),
                row_preset(pane, lane, other).map(ToOwned::to_owned),
                app.lane_preset(lane).map(|(name, _)| name.to_owned()),
            ));
        };
        note(&app, &mut pane);
        app.rename_preset("Yours");
        note(&app, &mut pane);
        app.handle(&[UiAction::DeletePreset]);
        note(&app, &mut pane);
        app.handle(&[select(device_at(&app, other))]);
        note(&app, &mut pane);
        steps
    }

    #[test]
    fn a_renamed_or_deleted_voice_preset_leaves_the_microphones_rows_as_a_fac_leaves_the_speakers()
    {
        let some = |name: &str| Some(name.to_owned());
        // The speakers' lane, on the headphones, with the speakers as the other device: the
        // rename follows on both rows; the deletion moves the lane to the neighbour, which the
        // headphones then remember, leaves the speakers' row on its placeholder, and moving to
        // the speakers keeps the lane where it is rather than guessing.
        let (app, _engine, _music) = listed_with(saved_settings(OUT), HEADPHONES);
        assert_eq!(
            rename_then_delete_a_device_preset(app, OUT, HEADPHONES, SPEAKERS),
            [
                (some("Mine"), some("Mine"), some("Mine")),
                (some("Yours"), some("Yours"), some("Yours")),
                (some("Beta"), None, some("Beta")),
                (some("Beta"), None, some("Beta")),
            ]
        );
        // The microphone lane does the same with its voice presets.
        let (app, _engine, _voices) = two_microphones_listed();
        assert_eq!(
            rename_then_delete_a_device_preset(app, IN, MIC, HEADSET_MIC),
            [
                (some("Mine"), some("Mine"), some("Mine")),
                (some("Yours"), some("Yours"), some("Yours")),
                (some("Quiet"), None, some("Quiet")),
                (some("Quiet"), None, some("Quiet")),
            ]
        );
    }

    #[test]
    fn a_device_arriving_while_the_pane_is_open_joins_its_list_there() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let mut pane = app.settings_state();
        assert_eq!(pane.devices.len(), 2);
        let mut more = two_lane_devices();
        more.push(device(DOCK, OUT, false));
        engine.feed(AudioToUi::Devices(more));
        app.poll_audio();
        app.refresh_settings_state(&mut pane);
        assert_eq!(
            pane.devices
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            [HEADPHONES, SPEAKERS, DOCK]
        );
        assert_eq!(pane.settings.device_configs, app.settings.device_configs);
    }

    #[test]
    fn a_clicked_row_is_the_one_shift_arrows_move() {
        let (mut app, _engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::SelectDeviceRow(1), &mut pane);
        assert_eq!(pane.selected_device, Some(1));
        app.handle_settings(&SettingsAction::MoveDeviceUp(1), &mut pane);
        assert_eq!(pane.selected_device, Some(0));
        app.handle_settings(&SettingsAction::MoveDeviceDown(0), &mut pane);
        assert_eq!(pane.selected_device, Some(1));
        // Past the end moves nothing and keeps the selection.
        app.handle_settings(&SettingsAction::MoveDeviceDown(1), &mut pane);
        assert_eq!(pane.selected_device, Some(1));
        app.handle_settings(&SettingsAction::SelectDeviceRow(7), &mut pane);
        assert_eq!(pane.selected_device, None);
    }

    #[test]
    fn the_selected_row_stays_with_its_device_when_the_list_changes_above_it() {
        // Review C, ui-1: the selection was a bare index, so a newcomer learned at the top, or a
        // row above it forgotten, left the highlight and Shift+Up/Down on another device.
        let mut settings = saved_settings(OUT);
        settings.prioritize_new_output = true;
        let (mut app, engine, _dir) = listed_with(settings, HEADPHONES);
        let mut pane = app.settings_state();
        let ids = |pane: &SettingsState| -> Vec<String> {
            pane.devices.iter().map(|row| row.id.clone()).collect()
        };
        assert_eq!(ids(&pane), owned(&[HEADPHONES, SPEAKERS]));
        app.handle_settings(&SettingsAction::SelectDeviceRow(1), &mut pane);
        assert_eq!(pane.selected_device, Some(1), "the speakers");

        // A dock is plugged in and, prioritised, learned at the top.
        let mut more = two_lane_devices();
        more.push(device(DOCK, OUT, false));
        engine.feed(AudioToUi::Devices(more));
        app.poll_audio();
        app.refresh_settings_state(&mut pane);
        assert_eq!(ids(&pane), owned(&[DOCK, HEADPHONES, SPEAKERS]));
        assert_eq!(pane.selected_device, Some(2), "still the speakers");

        // Shift+Up carries the speakers, not the headphones that now stand at the old place.
        app.handle_settings(&SettingsAction::MoveDeviceUp(2), &mut pane);
        assert_eq!(ids(&pane), owned(&[DOCK, SPEAKERS, HEADPHONES]));
        assert_eq!(pane.selected_device, Some(1));

        // A row above it forgotten: the speakers move up a place and stay selected.
        app.handle_settings(&SettingsAction::RemoveDevice(0), &mut pane);
        assert_eq!(ids(&pane), owned(&[SPEAKERS, HEADPHONES]));
        assert_eq!(pane.selected_device, Some(0));

        // The selected row itself forgotten: nothing is selected, rather than its neighbour.
        app.handle_settings(&SettingsAction::RemoveDevice(0), &mut pane);
        assert_eq!(ids(&pane), owned(&[HEADPHONES]));
        assert_eq!(pane.selected_device, None);
    }

    // ---- power off hands the default back (U12) ----------------------------------------------

    fn default_wishes(sent: &[UiToAudio]) -> Vec<(DeviceDirection, bool)> {
        sent.iter()
            .filter_map(|message| match message {
                UiToAudio::SetAsDefault { direction, want } => Some((*direction, *want)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn power_off_hands_both_defaults_back_and_power_on_takes_them_again() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let _ = engine.take_sent();
        app.handle(&[UiAction::TogglePower]);
        assert!(!app.state.power);
        assert_eq!(
            default_wishes(&engine.take_sent()),
            [(OUT, false), (IN, false)]
        );
        assert!(!engine.params().expect("published").power, "and bypassed");
        app.handle(&[UiAction::TogglePower]);
        assert_eq!(
            default_wishes(&engine.take_sent()),
            [(OUT, true), (IN, true)]
        );
    }

    #[test]
    fn while_off_each_combo_shows_the_systems_default_device() {
        // The speakers are the default sink, the microphone the default source; CrossFX's output
        // lane is on the headphones.
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        engine.feed(attached(IN, Some(MIC)));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));

        app.handle(&[UiAction::TogglePower]);
        assert_eq!(
            selected(&app, OUT),
            Some(SPEAKERS),
            "where the sound goes now"
        );
        assert_eq!(selected(&app, IN), Some(MIC));

        // The desktop's own settings pick the headphones: the combo follows.
        let mut list = two_lane_devices();
        for device in &mut list {
            if device.direction == OUT {
                device.is_default = device.name == HEADPHONES;
            }
        }
        engine.feed(AudioToUi::Devices(list));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));

        app.handle(&[UiAction::TogglePower]);
        assert_eq!(selected(&app, OUT), Some(HEADPHONES), "CrossFX's own again");
    }

    #[test]
    fn a_device_picked_while_off_shows_until_the_engine_attaches_it() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        app.handle(&[UiAction::TogglePower]);
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        let _ = engine.take_sent();

        app.handle(&[UiAction::SelectOutput(device_at(&app, HEADPHONES))]);
        // Already attached there, so nothing is waited for: the system's default is shown.
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        engine.feed(attached(OUT, Some(SPEAKERS)));
        app.poll_audio();
        app.handle(&[UiAction::SelectOutput(device_at(&app, HEADPHONES))]);
        assert_eq!(
            selected(&app, OUT),
            Some(HEADPHONES),
            "asked for, not answered"
        );
        assert_eq!(select_devices(&engine.take_sent()).len(), 2);
        engine.feed(attached(OUT, Some(HEADPHONES)));
        app.poll_audio();
        assert_eq!(
            selected(&app, OUT),
            Some(SPEAKERS),
            "answered: the sound goes to the system's default until the power is on"
        );
        // And it is the device the lane is on when the power comes back.
        app.handle(&[UiAction::TogglePower]);
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
    }

    #[test]
    fn a_pick_while_off_brings_its_preset_to_the_pick_and_not_to_the_default() {
        let (mut app, _engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        app.settings
            .remember_device_preset(HEADPHONES, "Headphones", "Alpha", "", OUT);
        app.handle(&[UiAction::TogglePower]);
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        let _ = app.drain_events();

        app.handle(&[UiAction::SelectOutput(device_at(&app, HEADPHONES))]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Alpha"));
        assert_eq!(
            app.settings.preset_for_device(HEADPHONES, OUT),
            Some("Alpha")
        );
        assert_eq!(
            app.settings.preset_for_device(SPEAKERS, OUT),
            None,
            "the default device shown is not what was picked"
        );
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        assert!(
            !app.drain_events()
                .iter()
                .any(|event| matches!(event, AppEvent::DeviceChanged { .. })),
            "the combo never left the default, so there is nothing to say"
        );
    }

    #[test]
    fn a_start_with_the_power_off_hands_the_defaults_back_before_any_device_is_attached() {
        let mut settings = saved_settings(OUT);
        settings.power = false;
        let messages = startup_messages(&settings);
        assert_eq!(default_wishes(&messages), [(OUT, false), (IN, false)]);
        assert!(select_devices(&messages).is_empty());
        // A start with the power on says nothing about the default: the engine wants it anyway.
        assert!(default_wishes(&startup_messages(&saved_settings(OUT))).is_empty());
    }

    // ---- sleep (U13) ----------------------------------------------------------------------------

    #[test]
    fn going_to_sleep_tells_the_engine_which_silences_both_lanes_itself() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let _ = engine.take_sent();
        app.system_sleeping(true);
        assert!(app.is_system_sleeping());
        assert_eq!(engine.take_sent(), [UiToAudio::SystemSleeping(true)]);
        assert!(
            engine.take_events().is_empty(),
            "nothing is reset on the way down"
        );
    }

    #[test]
    fn a_sleep_whose_end_is_never_heard_leaves_no_mute_of_the_app_s_own_behind() {
        // logind restarted between `PrepareForSleep(true)` and `(false)`: the engine gives the
        // sleep up after a minute awake and hears both lanes again. A mute in the snapshots, which
        // only logind's `false` would lift, kept them silent for the rest of the session.
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        app.system_sleeping(true);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        app.handle(&[UiAction::SetEditDirection(IN)]);
        app.handle(&[UiAction::SetMasterGain(3.0)]);
        app.poll_audio_at(Instant::now() + std::time::Duration::from_secs(120));
        assert!(!engine.params().expect("published").mute);
        assert!(!engine.input_params().expect("published").mute);
        assert!(
            !engine
                .take_sent()
                .contains(&UiToAudio::SystemSleeping(false)),
            "and the engine is not told the system woke: it gives up on its own"
        );
    }

    #[test]
    fn resuming_tells_the_engine_and_clears_both_lanes_filters() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        app.system_sleeping(true);
        let _ = engine.take_sent();
        let _ = engine.take_events();
        app.system_sleeping(false);
        assert!(!app.is_system_sleeping());
        assert_eq!(engine.take_sent(), [UiToAudio::SystemSleeping(false)]);
        assert_eq!(
            engine.take_events(),
            [
                (OUT, DspEvent::ResetFilterState),
                (IN, DspEvent::ResetFilterState)
            ]
        );
    }

    #[test]
    fn nothing_the_user_moves_while_the_system_sleeps_tells_the_engine_it_woke() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        app.system_sleeping(true);
        let _ = engine.take_sent();
        app.handle(&[UiAction::SetEffect(Effect::Bass, 7.0)]);
        app.handle(&[UiAction::TogglePower]);
        app.handle(&[UiAction::TogglePower]);
        app.handle(&[UiAction::SetEditDirection(IN)]);
        app.handle(&[UiAction::SetMasterGain(3.0)]);
        assert!(app.is_system_sleeping());
        assert!(
            !engine
                .take_sent()
                .iter()
                .any(|message| matches!(message, UiToAudio::SystemSleeping(_)))
        );
    }

    #[test]
    fn the_same_word_twice_is_said_once() {
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let _ = engine.take_sent();
        app.system_sleeping(false);
        assert!(engine.take_sent().is_empty(), "awake is where it starts");
        app.system_sleeping(true);
        app.system_sleeping(true);
        assert_eq!(engine.take_sent(), [UiToAudio::SystemSleeping(true)]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn loginds_signal_reaches_the_engine_as_the_system_sleeping() {
        // The whole mapping, without a bus: the signal as logind sends it, read by the watcher,
        // handed to the controller, and what the engine is told.
        let (mut app, engine, _dir) = listed_with(saved_settings(OUT), HEADPHONES);
        let _ = engine.take_sent();
        for sleeping in [true, false] {
            let signal = zbus::Message::signal(
                crate::sleep::LOGIND_PATH,
                crate::sleep::LOGIND_MANAGER,
                crate::sleep::PREPARE_FOR_SLEEP,
            )
            .build(&sleeping)
            .expect("a signal");
            let word = crate::sleep::prepare_for_sleep(&signal).expect("logind's signal");
            app.system_sleeping(word);
            assert_eq!(engine.take_sent(), [UiToAudio::SystemSleeping(sleeping)]);
            assert_eq!(app.is_system_sleeping(), sleeping);
        }
    }

    // ---- the tray's two lanes and the pump's pacing (0.4.0 design §1.4, §12) ------------------

    /// [`listed_with`] on the headphones, the microphone attached as well.
    fn both_lanes_attached() -> (App, FakeEngine, tempfile::TempDir) {
        let (mut app, engine, dir) = listed_with(saved_settings(OUT), HEADPHONES);
        engine.feed(attached(IN, Some(MIC)));
        app.poll_audio();
        let _ = engine.take_sent();
        let _ = engine.take_events();
        let _ = app.drain_events();
        let _ = app.take_tray_refresh();
        (app, engine, dir)
    }

    fn tray_names(lane: &crate::tray::TrayLane) -> Vec<&str> {
        lane.presets.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn without_a_cable_no_microphone_can_be_picked_and_the_saved_one_comes_back_with_it() {
        use crate::cli::{Command, DeviceCommand, PresetCommand};
        let (mut app, engine, _dir) = both_lanes_attached();
        let chosen = app.state.selection(IN).expect("on a microphone");
        let voice = app.state.devices[chosen].name.clone();
        assert_eq!((voice.as_str(), app.settings.input_enabled), (MIC, true));
        assert!(app.microphone_description().is_some());
        let devices = app.state.devices.clone();
        let saved = app.settings.clone();

        // The cable goes, or was never there.
        app.read_cable_missing = || true;
        engine.feed(AudioToUi::Devices(devices.clone()));
        engine.feed(attached(IN, None));
        app.poll_audio();
        assert!(app.take_tray_refresh() && app.tray_state().microphone_needs_cable);
        assert!(app.state.microphone_needs_cable);
        assert_eq!(app.state.selection(IN), None, "the list says Off");
        assert_eq!(app.state.unlisted(IN), None);
        assert!(app.tray_state().input.device.is_none());
        assert_eq!(app.microphone_description(), None, "nothing to calibrate");
        assert!(app.state.selection(OUT).is_some());

        // Without a resolution and capture snapshot the APO is not known to be usable here, so
        // the notice keeps the VB-CABLE wording and link; the APO wording is checked with the
        // supported facts in app::modes::tests.
        let sentence = crossfx_ui::dialogs::settings::microphone_needs_cable_notice(false);
        assert_eq!(sentence, crossfx_ui::state::MICROPHONE_NEEDS_CABLE);
        assert_eq!(
            crossfx_ui::dialogs::settings::microphone_needs_cable_notice(true),
            crossfx_ui::dialogs::settings::MICROPHONE_NEEDS_CABLE_APO
        );
        let _ = engine.take_sent();
        let pick = crate::tray::TrayCommand::SelectDevice {
            direction: IN,
            node_name: MIC.to_owned(),
        };
        for way in 0..4 {
            app.state.dismiss_notification();
            match way {
                0 => app.handle(&[UiAction::SelectInput(chosen)]),
                1 => app.handle(&[UiAction::SelectDevice(chosen)]),
                2 => app.handle_tray(pick.clone()),
                _ => {
                    let mut pane = app.settings_state();
                    app.handle_settings(&SettingsAction::MicrophoneNeedsCable, &mut pane);
                }
            }
            assert_eq!(
                app.state.notification.as_deref(),
                Some(sentence.as_str()),
                "{way}"
            );
            assert_eq!(app.state.notice_link, Some(NoticeLink::VbCable), "{way}");
        }
        // The command line answers, and runs nothing else of its line.
        app.state.dismiss_notification();
        let preset = app.state.preset().map(|preset| preset.name.clone());
        for command in [
            DeviceCommand::Select(MIC.to_owned()),
            DeviceCommand::Select("nothing of this name".to_owned()),
            DeviceCommand::Next,
        ] {
            let line = [
                Command::Input(command),
                Command::Preset(PresetCommand::Select("Beta".to_owned())),
            ];
            let outcome = crate::commands::run(&mut app, &line);
            assert!(outcome.failed);
            assert_eq!(outcome.stderr, sentence);
        }
        assert_eq!(app.state.preset().map(|preset| preset.name.clone()), preset);
        assert_eq!(app.state.direction, OUT);
        assert!(engine.take_sent().is_empty(), "nothing was asked for");
        assert_eq!(app.settings, saved, "the saved choice stands");

        // A cable is installed: the notice goes, and the microphone is on again without a click.
        app.handle(&[UiAction::SelectInput(chosen)]);
        assert!(app.state.notification.is_some());
        app.read_cable_missing = || false;
        engine.feed(AudioToUi::Devices(devices));
        engine.feed(attached(IN, Some(MIC)));
        app.poll_audio();
        assert_eq!(app.state.notification, None);
        assert!(!app.state.microphone_needs_cable && !app.tray_state().microphone_needs_cable);
        assert_eq!(app.state.selection(IN), Some(chosen));
        assert!(app.microphone_description().is_some());

        // "Off" is the user's to choose without one, too.
        app.read_cable_missing = || true;
        let off = [Command::Input(DeviceCommand::Detach)];
        assert!(!crate::commands::run(&mut app, &off).failed);
        assert!(!app.settings.input_enabled);
    }

    #[test]
    fn the_trays_picks_for_a_hidden_microphone_do_nothing() {
        use crate::tray::TrayCommand;
        let (mut app, engine, _dir) = both_lanes_attached();
        let voice = app
            .lane_preset(IN)
            .map(|(name, _)| name.to_owned())
            .expect("a voice preset");
        let name = "Quiet".to_owned();
        assert_ne!(voice, name);
        let pick = TrayCommand::SelectPreset {
            direction: IN,
            name: name.clone(),
        };
        app.state.microphone_hidden = true;
        let _ = engine.take_sent();
        app.handle_tray(pick.clone());
        app.handle_tray(TrayCommand::Detach(IN));
        assert_eq!(app.lane_preset(IN).map(|(name, _)| name), Some(&*voice));
        assert!(engine.take_sent().is_empty());
        app.state.microphone_hidden = false;
        app.handle_tray(pick);
        assert_eq!(app.lane_preset(IN).map(|(name, _)| name), Some(&*name));
    }

    #[test]
    fn the_tray_draws_both_lanes_each_with_its_presets_its_tick_and_its_device() {
        let (app, _engine, _dir) = both_lanes_attached();
        let tray = app.tray_state();
        assert_eq!(tray_names(&tray.output), ["Alpha", "Beta"]);
        assert_eq!(tray.output.selected_preset, Some(1), "Beta");
        assert_eq!(tray_names(&tray.input), ["Loud", "Quiet"]);
        assert_eq!(tray.input.selected_preset, Some(0), "Loud, off screen");
        assert_eq!(tray.output.device, Some(device_at(&app, HEADPHONES)));
        assert_eq!(tray.input.device, Some(device_at(&app, MIC)));
        assert_eq!(
            tray.device(IN).map(|d| d.name.as_str()),
            Some(MIC),
            "the index is into the tray's own list, the window's"
        );
    }

    #[test]
    fn a_voice_preset_picked_in_the_tray_changes_the_microphone_and_leaves_the_window_where_it_was()
    {
        let (mut app, engine, _dir) = both_lanes_attached();
        assert_eq!(app.state.direction, OUT);
        app.handle_tray(crate::tray::TrayCommand::SelectPreset {
            direction: IN,
            name: "Quiet".to_owned(),
        });
        assert_eq!(app.lane_preset(IN), Some(("Quiet", false)));
        assert_eq!(
            app.lane_preset(OUT),
            Some(("Beta", false)),
            "the speakers keep theirs"
        );
        assert_eq!(
            app.state.direction, OUT,
            "the window still shows the speakers"
        );
        assert_eq!(app.settings().device_direction, OUT);
        assert_eq!(
            engine.input_params().expect("published").highpass_hz,
            75.0,
            "the microphone's chain runs the new voice at once"
        );
        let events = app.drain_events();
        assert!(
            events.contains(&AppEvent::PresetChanged {
                direction: IN,
                name: Some("Quiet".to_owned()),
                modified: false,
            }),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AppEvent::Direction { .. })),
            "{events:?}"
        );
        assert_eq!(app.tray_state().input.selected_preset, Some(1));
    }

    #[test]
    fn a_music_preset_picked_in_the_tray_is_the_window_s_own_pick() {
        let (mut app, _engine, _dir) = both_lanes_attached();
        app.handle_tray(crate::tray::TrayCommand::SelectPreset {
            direction: OUT,
            name: "Alpha".to_owned(),
        });
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Alpha"));
        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));
    }

    #[test]
    fn a_preset_picked_in_the_tray_or_the_window_with_the_power_off_is_selected_and_stays_off() {
        // 0.4.0 audit R7: the window, the tray and the menu pick presets with the power off, as
        // the command line and D-Bus always did; the power stays off and the preset is what
        // switching on will play.
        let (mut app, engine, _dir) = both_lanes_attached();
        app.handle(&[UiAction::TogglePower]);
        assert!(!app.state.power);
        app.handle_tray(crate::tray::TrayCommand::SelectPreset {
            direction: OUT,
            name: "Alpha".to_owned(),
        });
        assert_eq!(app.lane_preset(OUT), Some(("Alpha", false)));
        let at = app
            .state
            .presets
            .iter()
            .position(|p| p.name == "Beta")
            .expect("Beta");
        app.handle(&[UiAction::SelectPreset(at)]);
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert!(
            !app.state.power,
            "picking a preset does not switch CrossFX on"
        );
        assert!(!engine.params().expect("published").power);
        assert!(app.tray_state().output.presets.len() > 1);
    }

    #[test]
    fn a_preset_the_lane_no_longer_has_changes_nothing() {
        let (mut app, engine, _dir) = both_lanes_attached();
        let params = engine.input_params();
        app.handle_tray(crate::tray::TrayCommand::SelectPreset {
            direction: IN,
            name: "Beta".to_owned(),
        });
        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
        assert_eq!(engine.input_params(), params);
        assert_eq!(app.state.direction, OUT);
    }

    #[test]
    fn off_in_the_tray_detaches_that_lane_and_leaves_the_other_alone() {
        let (mut app, engine, _dir) = both_lanes_attached();
        app.handle_tray(crate::tray::TrayCommand::Detach(IN));
        assert_eq!(app.state.selected_input, None);
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert!(engine.take_sent().contains(&UiToAudio::DetachLane(IN)));
        let tray = app.tray_state();
        assert_eq!(tray.input.device, None);
        assert_eq!(
            tray.device_line(IN),
            format!("{}{}", tr("Input: "), tr("Off"))
        );
    }

    #[test]
    fn a_tray_pick_is_the_later_word_on_a_lane_a_command_line_left_waiting() {
        let (mut app, _engine, _dir) = both_lanes_attached();
        app.select_device_when_listed("usb-headset-not-yet-listed", OUT);
        app.select_device_when_listed("usb-mic-not-yet-listed", IN);
        app.handle_tray(crate::tray::TrayCommand::SelectDevice {
            direction: OUT,
            node_name: SPEAKERS.to_owned(),
        });
        assert_eq!(app.pending_device(OUT), None, "the tray's pick stands");
        assert_eq!(
            app.pending_device(IN),
            Some("usb-mic-not-yet-listed"),
            "the other lane still waits"
        );
        app.handle_tray(crate::tray::TrayCommand::Detach(IN));
        assert_eq!(app.pending_device(IN), None, "and Off is a word too");
    }

    #[test]
    fn a_notice_is_the_next_deadline_until_it_is_taken_down() {
        let mut app = headless();
        assert_eq!(app.next_deadline(), None, "nothing is due");
        let before = Instant::now();
        app.raise_notice("Saved");
        let due = app.next_deadline().expect("the notice's end");
        assert!(due >= before + crossfx_ui::state::NOTICE_LIFETIME);
        assert!(due <= Instant::now() + crossfx_ui::state::NOTICE_LIFETIME);
        app.handle(&[UiAction::DismissNotice]);
        assert_eq!(app.next_deadline(), None);

        // A notice written straight into the state has no clock yet: the next poll is due now.
        app.state.notification = Some("Unstamped".to_owned());
        assert!(app.next_deadline().expect("due") <= Instant::now());
        app.poll_audio();
        assert!(app.next_deadline().expect("due") > Instant::now());
    }

    #[test]
    fn the_volumes_delayed_save_is_a_deadline_too() {
        let mut app = headless();
        let due = Instant::now() + std::time::Duration::from_millis(700);
        app.volume_save_due = Some(due);
        assert_eq!(app.next_deadline(), Some(due));
    }

    #[test]
    fn a_controller_with_no_engine_has_no_notifications_to_wait_on() {
        let mut app = headless();
        assert!(app.audio_notifications().is_none());
        app.poll_audio();
        assert!(!app.state.audio_active);
    }

    // ---- what the review of the window and the controller found (C15) -----------------------

    #[test]
    fn the_music_only_controls_set_on_the_microphone_reach_the_speakers_and_nothing_else() {
        let (mut app, engine, _dir) = started_with(saved_settings(IN));
        assert_eq!(app.state.direction, IN);
        let voice = engine.input_params().expect("published");
        let outcome = crate::commands::run(
            &mut app,
            &[
                crate::cli::Command::Effects(vec![(Effect::Bass, 10.0)]),
                crate::cli::Command::Balance(6.0),
                crate::cli::Command::VolumeLeveling(2.0),
            ],
        );
        assert!(!outcome.failed);
        assert_eq!(
            app.state.direction, IN,
            "the window stays on the microphone"
        );
        assert_eq!(
            app.lane_preset(IN),
            Some(("Loud", false)),
            "nothing of the voice preset moved"
        );
        assert_eq!(
            app.lane_preset(OUT),
            Some(("Beta", true)),
            "the music's did"
        );
        let music = engine.params().expect("published");
        assert_eq!(
            music.effect(Effect::Bass),
            scale::slider_to_value_for(Effect::Bass, 10.0),
            "the speakers run it"
        );
        assert_eq!(music.balance, 6.0);
        assert_eq!(music.volume_leveling_db, 2.0);
        assert_eq!(app.settings.balance, 6.0);
        assert_eq!(app.settings.volume_leveling, 2.0);
        assert_eq!(engine.input_params().expect("published"), voice);

        // What `--status` reads back is what runs.
        let status: serde_json::Value =
            serde_json::from_str(&crate::commands::status_json(&app)).expect("json");
        assert_eq!(status["effects"]["bass"].as_f64(), Some(10.0));
        assert_eq!(status["balance_db"].as_i64(), Some(6));

        // And the speakers show it when they are looked at: nothing was lost.
        app.handle(&[UiAction::SetEditDirection(OUT)]);
        assert_eq!(app.state.effect(Effect::Bass), 10.0);
        assert_eq!(app.state.balance_db, 6.0);
        assert_eq!(app.state.volume_leveling, 2.0);
    }

    #[test]
    fn restoring_defaults_on_the_microphone_leaves_the_speakers_balance_and_leveller_alone() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        app.handle(&[UiAction::SetBalance(4.0), UiAction::SetVolumeLeveling(1.5)]);
        app.handle(&[UiAction::SetEditDirection(IN), UiAction::RestoreDefaults]);
        assert_eq!(app.settings.balance, 4.0);
        assert_eq!(app.settings.volume_leveling, 1.5);
        assert_eq!(engine.params().expect("published").balance, 4.0);
        assert_eq!(
            app.state.balance_db, 4.0,
            "the greyed copy shows the speakers'"
        );
    }

    #[test]
    fn reset_presets_does_not_stash_the_edits_it_has_just_dropped() {
        let (mut app, _dir) = with_store();
        add_user_preset(&mut app, "A");
        add_user_preset(&mut app, "B");
        pick(&mut app, "B");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 8.0)]);
        pick(&mut app, "A");
        pick(&mut app, "B");
        assert!(
            app.state.preset().is_some_and(|p| p.modified),
            "B from its stash"
        );
        // The device in use remembers A, as after a cold start's `--preset B`.
        app.state.devices = vec![device("alsa_output.speakers", OUT, true)];
        app.state.selected_output = Some(0);
        app.settings
            .remember_device_preset("alsa_output.speakers", "Speakers", "A", "", OUT);

        let mut pane = app.settings_state();
        app.handle_settings(&SettingsAction::ResetPresets, &mut pane);

        let (_, from_autosave) = app.presets.load("B").expect("B");
        assert!(!from_autosave, "B's stash was dropped and stays dropped");
        assert!(app.state.presets.iter().all(|p| !p.modified));
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("A"));
    }

    #[test]
    fn deleting_a_preset_never_stashes_its_controls_under_the_neighbours_name() {
        let (mut app, _dir) = with_store();
        for name in ["D", "N", "P"] {
            add_user_preset(&mut app, name);
        }
        pick(&mut app, "N");
        app.handle(&[UiAction::SetEffect(Effect::Bass, 8.0)]);
        pick(&mut app, "D");
        let stashed = |app: &App| {
            let (preset, from_autosave) = app.presets.load("N").expect("N");
            assert!(from_autosave, "N keeps its stash");
            preset.effect(Effect::Bass)
        };
        let before = stashed(&app);
        assert!(before > 0.5);
        // The device in use remembers P.
        app.state.devices = vec![device("alsa_output.speakers", OUT, true)];
        app.state.selected_output = Some(0);
        app.settings
            .remember_device_preset("alsa_output.speakers", "Speakers", "P", "", OUT);

        app.handle(&[UiAction::DeletePreset]);

        assert_eq!(names(&app), ["N", "P"]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("P"));
        assert_eq!(stashed(&app), before, "N's own edits, not D's controls");
    }

    #[test]
    fn a_voices_filter_width_is_saved_with_it_and_comes_back_with_it() {
        let (mut app, engine, dir) = editing_the_microphone();
        app.handle(&[UiAction::SetFilterQ(2.5)]);
        assert!(entry(&app, "Loud").modified, "an edit, so Save is offered");
        assert_eq!(engine.input_params().expect("published").filter_q, 2.5);
        app.handle(&[UiAction::SavePresetAs("Wide".into())]);
        assert_eq!(saved_voice(&dir, "Wide.toml").eq.q, 2.5);

        app.handle(&[UiAction::SelectPreset(at(&app, "Quiet"))]);
        assert_eq!(app.state.filter_q, 1.0, "Quiet's own width");
        app.handle(&[UiAction::SelectPreset(at(&app, "Wide"))]);
        assert_eq!(app.state.filter_q, 2.5);
        assert_eq!(engine.input_params().expect("published").filter_q, 2.5);
        assert_eq!(app.settings.filter_q, 1.0, "never the speakers' setting");
    }

    #[test]
    fn a_tray_pick_is_found_again_by_name_in_the_list_as_it_is_now() {
        let (mut app, engine, _dir) = both_lanes_attached();
        // The list the menu was drawn from has changed: the speakers moved up a row.
        let mut devices = two_lane_devices();
        devices.swap(0, 1);
        engine.feed(AudioToUi::Devices(devices));
        app.poll_audio();
        let _ = engine.take_sent();
        app.handle_tray(crate::tray::TrayCommand::SelectDevice {
            direction: OUT,
            node_name: SPEAKERS.to_owned(),
        });
        assert_eq!(selected(&app, OUT), Some(SPEAKERS));
        assert_eq!(selected(&app, IN), Some(MIC), "the microphone untouched");
        assert_eq!(app.state.direction, OUT);
    }

    #[test]
    fn a_tray_pick_of_a_device_that_has_gone_does_nothing() {
        let (mut app, engine, _dir) = both_lanes_attached();
        app.select_device_when_listed("alsa_input.usb-mic-not-yet-listed", IN);
        for (direction, node_name) in [(OUT, "alsa_output.hdmi"), (OUT, MIC)] {
            app.handle_tray(crate::tray::TrayCommand::SelectDevice {
                direction,
                node_name: node_name.to_owned(),
            });
        }
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(selected(&app, IN), Some(MIC));
        assert_eq!(app.state.direction, OUT, "the edit direction did not flip");
        assert!(select_devices(&engine.take_sent()).is_empty());
        assert!(
            app.pending_device(IN).is_some(),
            "nothing cancelled what the microphone waits for"
        );
    }

    #[test]
    fn export_writes_the_lane_the_window_was_opened_for_after_the_window_moved() {
        let (mut app, _engine, dir) = editing_the_microphone();
        app.export_dir = dir.path().join("export");
        app.handle(&[UiAction::SetEditDirection(OUT)]);
        let mut state = ExportState {
            lane: OUT,
            presets: app.state.presets.iter().map(|p| p.name.clone()).collect(),
            selected: [at(&app, "Alpha"), at(&app, "Beta")].into_iter().collect(),
            ..ExportState::default()
        };
        // The tray, a keybind or D-Bus moves the window to the microphone meanwhile.
        app.handle(&[UiAction::SetEditDirection(IN)]);
        app.handle_export(&PresetsAction::Export, &mut state);
        assert_eq!(state.finished, Some(true));
        let export = dir.path().join("export");
        assert!(export.join("Alpha.fac").is_file());
        assert!(export.join("Beta.fac").is_file());
        assert!(!export.join("Alpha.toml").exists());
        assert!(
            app.state.notification.is_none(),
            "{:?}",
            app.state.notification
        );
    }

    #[test]
    fn import_goes_into_the_lane_the_window_was_opened_for_after_the_window_moved() {
        let (mut app, _engine, dir) = editing_the_microphone();
        let incoming = dir.path().join("incoming");
        std::fs::create_dir_all(&incoming).unwrap();
        let rock = Preset {
            name: "Rock".to_owned(),
            ..Preset::default()
        };
        crossfx_preset::save(&rock, &incoming.join("Rock.fac")).unwrap();
        InputPreset {
            name: "Podcast Mic".to_owned(),
            ..InputPreset::default()
        }
        .save(&incoming.join("Podcast Mic.toml"))
        .unwrap();

        // Opened on the speakers; the window is on the microphone when Import is pressed.
        let mut state = ImportState {
            lane: OUT,
            folder: Some(incoming),
            ..ImportState::default()
        };
        app.handle_import(&PresetsAction::Import, &mut state);
        assert_eq!(state.summary.expect("import ran").imported, ["Rock"]);
        assert!(app.lane_has_preset(OUT, "Rock"));
        assert!(!app.lane_has_preset(IN, "Podcast Mic"));
        assert_eq!(app.state.direction, IN, "and the window stays where it is");
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Loud"));
    }

    #[test]
    fn the_settings_pane_follows_a_store_changed_under_it_and_binds_a_row_by_name() {
        let (mut app, _dir) = with_store();
        for name in ["Mine", "Pop", "Rock"] {
            add_user_preset(&mut app, name);
        }
        app.settings
            .remember_device_preset("alsa_output.headphones", "Headphones", "Pop", "", OUT);
        let mut pane = app.settings_state();
        assert_eq!(pane.presets, ["Mine", "Pop", "Rock"]);

        // A script saves a preset that sorts first while the pane is open.
        pick(&mut app, "Mine");
        app.handle(&[UiAction::SavePresetAs("Aaa".into())]);
        app.refresh_settings_state(&mut pane);
        assert_eq!(pane.presets, ["Aaa", "Mine", "Pop", "Rock"]);
        let headphones = row_of(&pane, "alsa_output.headphones");
        assert_eq!(
            pane.devices[headphones].preset,
            Some(2),
            "Pop, where the pane's list has it now"
        );

        app.handle_settings(
            &SettingsAction::SetDevicePreset {
                direction: OUT,
                device: headphones,
                preset: "Rock".to_owned(),
            },
            &mut pane,
        );
        assert_eq!(
            app.settings
                .preset_for_device("alsa_output.headphones", OUT),
            Some("Rock")
        );
        // A name the store no longer has binds nothing.
        app.handle_settings(
            &SettingsAction::SetDevicePreset {
                direction: OUT,
                device: headphones,
                preset: "Gone".to_owned(),
            },
            &mut pane,
        );
        assert_eq!(
            app.settings
                .preset_for_device("alsa_output.headphones", OUT),
            Some("Rock")
        );
    }

    #[test]
    fn off_in_the_window_drops_the_device_the_lane_was_waiting_for() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        app.select_device_when_listed(MIC, IN);
        app.handle(&[UiAction::DetachInput]);
        assert_eq!(app.pending_device(IN), None);

        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert!(!app.settings().lane_enabled(IN), "the lane stays off");
        assert_eq!(selected(&app, IN), None);
        assert_eq!(app.state.direction, OUT);
        assert!(
            select_devices(&engine.take_sent())
                .iter()
                .all(|m| !matches!(m, UiToAudio::SelectDevice { direction: IN, .. })),
            "the microphone was not attached"
        );
    }

    #[test]
    fn an_enabled_lane_whose_device_is_missing_from_the_list_for_a_moment_is_not_shown_off() {
        let (mut app, engine, _dir) = both_lanes_attached();
        // A Bluetooth profile switch: the engine rides it out on the same device, and the list
        // meanwhile does not carry it.
        engine.feed(AudioToUi::Devices(
            two_lane_devices()
                .into_iter()
                .filter(|d| d.name != HEADPHONES)
                .collect(),
        ));
        app.poll_audio();
        assert_eq!(app.state.selected_output, None);
        assert_eq!(app.state.unlisted(OUT), Some(HEADPHONES));
        assert!(app.state.output_enabled(), "not Off");
        let tray = app.tray_state();
        assert_eq!(
            tray.device_line(OUT),
            format!("{}{HEADPHONES}", tr("Output: "))
        );
        let status: serde_json::Value =
            serde_json::from_str(&crate::commands::status_json(&app)).expect("json");
        assert_eq!(status["output"]["enabled"], true);

        // Back in the list: back as ever.
        engine.feed(AudioToUi::Devices(two_lane_devices()));
        app.poll_audio();
        assert_eq!(selected(&app, OUT), Some(HEADPHONES));
        assert_eq!(app.state.unlisted(OUT), None);

        // A lane switched off is Off, whatever it was on.
        app.handle(&[UiAction::DetachOutput]);
        assert_eq!(app.state.unlisted(OUT), None);
        assert!(!app.state.output_enabled());
    }

    #[test]
    fn before_the_first_list_an_enabled_lane_shows_the_device_the_settings_name() {
        let mut settings = saved_settings(OUT);
        settings.remember_device_preset(HEADPHONES, "Headphones", "Beta", "", OUT);
        let (app, _engine, _dir) = started_with(settings);
        assert_eq!(app.state.unlisted(OUT), Some("Headphones"));
        assert_eq!(
            app.state.unlisted(IN),
            Some(MIC),
            "no name learnt: the node's"
        );
    }

    #[test]
    fn a_lane_the_engine_attached_to_nothing_is_off_until_it_attaches_again() {
        let (mut app, engine, _dir) = started_with(saved_settings(OUT));
        engine.feed(attached(OUT, None));
        app.poll_audio();
        assert_eq!(app.state.unlisted(OUT), None, "the engine's word is Off");
        assert!(!app.state.output_enabled());
    }

    #[test]
    fn the_echo_cancellers_reasons_are_named_short_and_its_log_line_never_shown() {
        use crossfx_ui::state::EchoCancelTrouble as T;
        assert_eq!(echo_cancel_trouble(""), None, "no complaint");
        assert_eq!(
            echo_cancel_trouble(
                "could not load libpipewire-module-echo-cancel with aec/libspa-aec-webrtc: \
                 No such file or directory"
            ),
            Some(T::NotLoaded)
        );
        assert_eq!(
            echo_cancel_trouble("the echo canceller stopped unexpectedly"),
            Some(T::Stopped)
        );
        assert_eq!(
            echo_cancel_trouble("waiting for the speakers"),
            Some(T::WaitingForSpeakers)
        );
        // Windows' own canceller's (`crossfx-audio`, `wasapi/echo.rs`).
        assert_eq!(
            echo_cancel_trouble("the speakers are in use by another application"),
            Some(T::SpeakersInUse)
        );
        assert_eq!(
            echo_cancel_trouble("no device to take the echo from"),
            Some(T::NoReference)
        );
        assert_eq!(
            echo_cancel_trouble("the echo canceller does not take these devices' formats"),
            Some(T::Other)
        );
        assert_eq!(echo_cancel_trouble("something new"), Some(T::Other));
        assert_eq!(T::Other.reason(), None, "never printed as it came");
        // The remedy is named, by the name the combo has.
        let remedy = T::NoReference.reason().expect("a reason");
        assert!(
            remedy.contains(crossfx_ui::state::ECHO_REFERENCE),
            "{remedy}"
        );
        assert!(
            T::SpeakersInUse
                .reason()
                .is_some_and(|reason| reason.contains("in use"))
        );

        let mut app = headless();
        app.receive(AudioToUi::EchoCancel {
            running: false,
            detail: "the echo canceller stopped unexpectedly".to_owned(),
        });
        assert_eq!(app.state.echo_cancel_trouble, Some(T::Stopped));
        app.receive(AudioToUi::EchoCancel {
            running: true,
            detail: String::new(),
        });
        assert_eq!(app.state.echo_cancel_trouble, None);
    }

    // ---- presets and data safety (0.4.0 audit, Phase F5) ----------------------------------------

    /// A store with the user preset `Twenty`, a twenty-band curve on the original's ladder,
    /// selected.
    fn with_windows_twenty_band_preset() -> (App, tempfile::TempDir) {
        let (mut app, dir) = with_store();
        let preset = Preset {
            name: "Twenty".to_owned(),
            eq_bands: crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
                .iter()
                .enumerate()
                .map(|(i, &hz)| EqBand::new(hz, if i == 16 { 6.0 } else { 0.0 }))
                .collect(),
            ..Preset::default()
        };
        app.presets.save_as(&preset, "Twenty").expect("saved");
        app.refresh_preset_list();
        (app, dir)
    }

    #[test]
    fn a_band_count_change_on_a_preset_with_no_unsaved_changes_is_no_edit_to_it() {
        // 0.4.0 audit #45: the band count is the user's setting over every preset; marking the
        // preset modified autosaved the fitted curve in place of the preset's own on the next
        // switch or at exit.
        let (mut app, dir) = with_store();
        let mut preset = Preset {
            name: "Mine".to_owned(),
            ..Preset::default()
        };
        for (band, gain) in [(0, 6.0), (3, -3.0), (7, 4.5)] {
            preset.eq_bands[band].boost_db = gain;
        }
        app.presets.save_as(&preset, "Mine").expect("saved");
        add_user_preset(&mut app, "Other");
        app.select_preset(at(&app, "Mine"));
        let ten = gains(&app);

        app.handle(&[UiAction::SetBandCount(15)]);
        assert!(!entry(&app, "Mine").modified, "no edit");
        assert_eq!(app.settings.num_bands, 15);
        let fitted = crossfx_dsp::eq::fit_preset_gains(
            &preset
                .eq_bands
                .iter()
                .map(|b| b.center_hz)
                .collect::<Vec<_>>(),
            &ten,
            &ladder(15),
        );
        assert_eq!(
            gains(&app),
            fitted,
            "read from the preset itself onto fifteen bands"
        );

        // Switching away stashes nothing, and back on ten bands the curve is the file's, exactly.
        app.select_preset(at(&app, "Other"));
        assert_eq!(music_autosaves(&dir), Vec::<String>::new());
        app.select_preset(at(&app, "Mine"));
        app.handle(&[UiAction::SetBandCount(10)]);
        assert_eq!(gains(&app), ten);
        assert!(!entry(&app, "Mine").modified);
        app.autosave_unsaved_presets();
        assert_eq!(music_autosaves(&dir), Vec::<String>::new());
    }

    #[test]
    fn a_band_count_change_with_no_preset_selected_carries_the_curve_on_screen() {
        // The last preset deleted from a list with no factory presets (a broken install) leaves
        // nothing selected, while the preset read last is still remembered. A band-count change
        // read that deleted preset's file again in place of the curve the user had since edited.
        let (mut app, _dir) = with_store();
        let mut gone = Preset {
            name: "Gone".to_owned(),
            ..Preset::default()
        };
        gone.eq_bands[2].boost_db = -8.0;
        app.presets.save_as(&gone, "Gone").expect("saved");
        app.refresh_preset_list();
        app.select_preset(at(&app, "Gone"));
        app.handle(&[UiAction::DeletePreset]);
        assert!(app.state.presets.is_empty());
        assert_eq!(app.state.preset(), None, "nothing is selected");
        assert!(
            app.loaded_preset.is_some(),
            "the scenario: the deleted preset is remembered"
        );

        app.handle(&[UiAction::SetBandGain(6, 7.0)]);
        let centres_before = centres(&app);
        let gains_before = gains(&app);
        assert_eq!(gains_before[6], 7.0, "the edit reached the curve on screen");
        app.handle(&[UiAction::SetBandCount(15)]);
        assert_eq!(
            gains(&app),
            crossfx_dsp::eq::fit_preset_gains(&centres_before, &gains_before, &ladder(15)),
            "the curve on screen, 7 dB edit included, carried onto fifteen bands"
        );
        assert_eq!(app.settings.num_bands, 15);
    }

    #[test]
    fn a_band_count_change_carries_unsaved_edits_from_where_the_bands_really_are() {
        // Audit #13: the curve is read from its own centres, so a band dragged in the window is
        // carried from where it was dragged to, not from where the standard ladder would put it.
        let mut app = with_presets(&["Jazz"]);
        app.handle(&[
            UiAction::SetBandFrequency(4, 1000.0),
            UiAction::SetBandGain(4, 9.0),
        ]);
        assert!(app.state.presets[0].modified);
        let centres_before = centres(&app);
        let gains_before = gains(&app);
        app.handle(&[UiAction::SetBandCount(31)]);
        assert_eq!(
            gains(&app),
            crossfx_dsp::eq::fit_preset_gains(&centres_before, &gains_before, &ladder(31))
        );
        let at_1k = ladder(31)
            .iter()
            .position(|hz| *hz == 1000.0)
            .expect("1 kHz band");
        assert!((gains(&app)[at_1k] - 9.0).abs() < 1e-4, "{:?}", gains(&app));
        assert!(app.state.presets[0].modified, "the edits are still unsaved");
    }

    #[test]
    fn a_microphones_band_count_is_still_an_edit_to_its_voice_preset() {
        let (mut app, _engine, _dir) = started_with(saved_settings(IN));
        assert_eq!(app.lane_preset(IN), Some(("Loud", false)));
        app.handle(&[UiAction::SetBandCount(5)]);
        assert_eq!(app.lane_preset(IN), Some(("Loud", true)));
    }

    #[test]
    fn unsaved_edits_reach_their_autosave_a_minute_after_the_first_one() {
        // 0.4.0 audit #47: the edits were stashed only on a switch and on the way out, so a crash
        // or a SIGKILL lost them all.
        let (mut app, _engine, dir) = started_with(saved_settings(OUT));
        assert_eq!(
            app.next_deadline(),
            None,
            "nothing to do while nothing is edited"
        );
        let before = Instant::now();
        app.handle(&[UiAction::SetEffect(Effect::Bass, 9.0)]);
        let due = app.next_deadline().expect("a deadline for the autosave");
        assert!(due >= before + AUTOSAVE_INTERVAL && due <= Instant::now() + AUTOSAVE_INTERVAL);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 8.0)]);
        assert_eq!(
            app.next_deadline(),
            Some(due),
            "a later edit rides on the same minute"
        );

        app.poll_audio_at(due - std::time::Duration::from_secs(1));
        assert_eq!(music_autosaves(&dir), Vec::<String>::new(), "not yet");
        app.poll_audio_at(due);
        assert_eq!(music_autosaves(&dir), ["Beta.fac"]);
        let stashed = crossfx_preset::load(&dir.path().join("user/AutoSave/Beta.fac"))
            .expect("the autosave is a preset");
        assert!(
            (stashed.effect(Effect::Bass) - scale::slider_to_value_for(Effect::Bass, 8.0)).abs()
                < 0.01
        );
        assert_eq!(
            app.next_deadline(),
            None,
            "and the clock stops until the next edit"
        );
    }

    #[test]
    fn the_periodic_autosave_writes_nothing_once_the_edits_are_saved_or_undone() {
        let (mut app, _engine, dir) = started_with(saved_settings(OUT));
        app.handle(&[
            UiAction::SetEffect(Effect::Bass, 9.0),
            UiAction::UndoPresetChanges,
        ]);
        let due = app.next_deadline().expect("the clock the edit started");
        app.poll_audio_at(due);
        assert_eq!(music_autosaves(&dir), Vec::<String>::new());
        assert_eq!(app.lane_preset(OUT), Some(("Beta", false)));
    }

    #[test]
    fn a_windows_twenty_band_preset_is_read_on_the_half_octave_ladder_and_exported_on_its_own() {
        // 0.4.0 audit R4, the user's decision: the twenty bands sit every half octave now; a
        // curve on the original's ladder is moved band for band when it reaches the application,
        // and an export for the original FxSound for Windows carries the original's ladder again.
        let (mut app, dir) = with_windows_twenty_band_preset();
        app.settings.num_bands = 20;
        app.select_preset(at(&app, "Twenty"));
        assert_eq!(centres(&app), crossfx_core::eq::TWENTY_BAND_CENTRES_HZ);
        assert_eq!(gains(&app)[16], 6.0, "the 5 kHz boost stays on its band");
        assert_eq!(
            app.params().bands().0,
            crossfx_core::eq::TWENTY_BAND_CENTRES_HZ
        );
        assert!(!entry(&app, "Twenty").modified, "reading it is not an edit");

        // Saved again, it is saved on the new ladder…
        app.handle(&[UiAction::SetBandGain(0, 1.0), UiAction::SavePreset]);
        let saved = crossfx_preset::load(&dir.path().join("user/Twenty.fac")).expect("load");
        let saved_centres: Vec<f32> = saved.eq_bands.iter().map(|b| b.center_hz).collect();
        assert_eq!(saved_centres, crossfx_core::eq::TWENTY_BAND_CENTRES_HZ);
        // …and exported on the original's one.
        let exported = app
            .presets
            .export("Twenty", &dir.path().join("export"))
            .expect("export");
        let exported = crossfx_preset::load(&exported).expect("load the export");
        let exported_centres: Vec<f32> = exported.eq_bands.iter().map(|b| b.center_hz).collect();
        assert_eq!(
            exported_centres,
            crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ
        );
        assert_eq!(exported.eq_bands[16].boost_db, 6.0);
    }

    #[test]
    fn a_windows_twenty_band_preset_on_another_band_count_is_fitted_from_the_new_ladder() {
        let (mut app, _dir) = with_windows_twenty_band_preset();
        app.select_preset(at(&app, "Twenty"));
        let mut moved: Vec<EqBand> = crossfx_core::eq::TWENTY_BAND_CENTRES_HZ
            .iter()
            .map(|&hz| EqBand::new(hz, 0.0))
            .collect();
        moved[16].boost_db = 6.0;
        let expected = crossfx_dsp::eq::fit_preset_gains(
            &crossfx_core::eq::TWENTY_BAND_CENTRES_HZ,
            &moved.iter().map(|b| b.boost_db).collect::<Vec<_>>(),
            &ladder(10),
        );
        assert_eq!(gains(&app), expected);
        assert_eq!(centres(&app), ladder(10));
    }

    #[test]
    fn a_voice_preset_on_the_windows_twenty_band_ladder_is_read_on_the_new_one() {
        let (mut app, _engine, dir) = started_with(saved_settings(IN));
        let voice = crossfx_preset::input::InputPreset {
            name: "Twenty Voice".to_owned(),
            eq: crossfx_preset::input::Equalizer {
                centers_hz: crossfx_core::eq::WINDOWS_TWENTY_BAND_CENTRES_HZ.to_vec(),
                gains_db: vec![1.0; 20],
                enabled: true,
                q: 1.0,
            },
            ..loud()
        };
        voice
            .save(&dir.path().join("user/Input/Twenty Voice.toml"))
            .expect("saved");
        app.voice_presets.rescan();
        app.refresh_preset_list();
        app.select_preset(at(&app, "Twenty Voice"));
        assert_eq!(centres(&app), crossfx_core::eq::TWENTY_BAND_CENTRES_HZ);
        assert_eq!(
            app.input_params().bands().0,
            crossfx_core::eq::TWENTY_BAND_CENTRES_HZ
        );
        assert_eq!(app.input_params().bands().1, [1.0; 20]);
    }

    #[test]
    fn deleting_a_user_preset_moves_it_to_the_trash_instead_of_removing_it() {
        // 0.4.0 audit #16 (the window asks first; that is the shell's).
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mine");
        add_user_preset(&mut app, "Other");
        app.select_preset(at(&app, "Mine"));
        app.handle(&[UiAction::DeletePreset]);
        assert_eq!(names(&app), ["Other"]);
        assert!(!dir.path().join("user/Mine.fac").exists());
        assert!(
            dir.path().join("user/.Trash/files/Mine.fac").is_file(),
            "the store's trash holds it"
        );
        assert_eq!(
            app.state.notification.as_deref(),
            Some("Preset Mine is deleted.")
        );
    }

    #[test]
    fn renaming_a_preset_to_its_own_name_in_other_letter_case_moves_it() {
        // 0.4.0 audit #19: "A preset named Rock already exists" — about itself.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "rock");
        app.select_preset(0);
        app.rename_preset("Rock");
        assert_eq!(names(&app), ["Rock"]);
        assert_eq!(app.state.preset().map(|p| p.name.as_str()), Some("Rock"));
        assert_eq!(
            app.state.notification.as_deref(),
            Some("Renamed rock to Rock")
        );
        let file = dir.path().join("user/Rock.fac");
        assert_eq!(crossfx_preset::load(&file).expect("load").name, "Rock");
        let fac_files = std::fs::read_dir(dir.path().join("user"))
            .expect("read")
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "fac"))
            .count();
        assert_eq!(fac_files, 1);
    }

    #[test]
    fn a_new_preset_name_is_cut_to_what_the_original_fxsound_reads() {
        // 0.4.0 audit #15: sixty-four Cyrillic letters are 128 bytes; the original reads 126.
        let (mut app, dir) = with_store();
        add_user_preset(&mut app, "Mine");
        app.select_preset(0);
        app.handle(&[UiAction::SavePresetAs("я".repeat(64))]);
        let cut = "я".repeat(63);
        assert_eq!(
            app.state.preset().map(|p| p.name.as_str()),
            Some(cut.as_str())
        );
        let file = dir.path().join(format!("user/{cut}.fac"));
        assert_eq!(crossfx_preset::load(&file).expect("load").name, cut);

        app.rename_preset(&"ж".repeat(70));
        assert_eq!(app.state.preset().map(|p| p.name.len()), Some(126));
    }

    #[test]
    fn a_preset_already_named_past_the_new_limit_keeps_its_name_and_its_files() {
        // The cut is for new names only: a preset with a longer name, put there by hand, is found
        // under the files it always had, its autosave included.
        let (mut app, dir) = with_store();
        let long = "ю".repeat(64);
        let preset = Preset {
            name: long.clone(),
            ..Preset::default()
        };
        crossfx_preset::save(&preset, &dir.path().join(format!("user/{long}.fac"))).expect("save");
        app.presets.rescan();
        app.refresh_preset_list();
        app.select_preset(0);
        app.handle(&[UiAction::SetEffect(Effect::Bass, 5.0), UiAction::SavePreset]);
        assert_eq!(names(&app), [long.as_str()]);
        assert!(dir.path().join(format!("user/{long}.fac")).is_file());
    }

    #[test]
    fn the_windows_slider_is_refused_everything_in_this_version_and_the_pane_keeps_the_level() {
        let mut app = App::headless_for_tests();
        let mut pane = app.settings_state();
        app.handle_settings(
            &SettingsAction::SetWindowsParity(WindowsParity::Sound),
            &mut pane,
        );
        assert_eq!(app.windows_parity(), WindowsParity::Sound);
        assert_eq!(pane.settings.windows_parity, WindowsParity::Sound);
        app.handle_settings(
            &SettingsAction::SetWindowsParity(WindowsParity::Full),
            &mut pane,
        );
        assert_eq!(app.windows_parity(), WindowsParity::Sound);
        assert_eq!(pane.settings.windows_parity, WindowsParity::Sound);
        assert_eq!(
            app.set_windows_parity(WindowsParity::Full, true),
            Err(crossfx_core::parity::FULL_NOT_YET.to_owned())
        );
    }

    #[test]
    fn a_later_versions_everything_runs_as_sound_everywhere_and_stays_everything_in_the_settings() {
        // A settings.toml 0.6.0 wrote says `full`; this version runs Interface and sound and
        // keeps `full` for the next save, so going back up finds Everything again.
        let mut app = App::headless_for_tests();
        app.settings.windows_parity = WindowsParity::Full;
        let _ = app.drain_events();

        assert_eq!(app.windows_parity(), WindowsParity::Sound);
        assert_eq!(
            crate::commands::status_document(&app).windows_parity,
            "sound"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            crate::dbus::Properties::of(&app).windows_parity,
            WindowsParity::Sound
        );
        let mut pane = app.settings_state();
        assert_eq!(
            pane.settings.windows_parity.offered_or_below(),
            WindowsParity::Sound,
            "the slider shows it at Interface and sound"
        );

        // Choosing the level in force changes nothing and says nothing.
        assert_eq!(app.set_windows_parity(WindowsParity::Sound, false), Ok(()));
        app.handle_settings(
            &SettingsAction::SetWindowsParity(WindowsParity::Sound),
            &mut pane,
        );
        assert_eq!(app.settings().windows_parity, WindowsParity::Full);
        assert_eq!(app.drain_events(), []);

        // Choosing another one is the user's new level, and replaces it.
        assert_eq!(
            app.set_windows_parity(WindowsParity::Interface, false),
            Ok(())
        );
        assert_eq!(app.settings().windows_parity, WindowsParity::Interface);
        assert_eq!(app.windows_parity(), WindowsParity::Interface);
    }

    /// Settings ▸ Experimental ▸ "Smooth moves in WirePlumber" (roadmap 0.5.0 §7, D5): the tick
    /// installs the hook where the host says, the pane then offers the restart WirePlumber needs,
    /// and a run that may not touch the user's files refuses with a notice.
    #[test]
    fn smooth_moves_in_wireplumber_installs_the_hook_from_the_pane_and_says_a_restart_is_due() {
        use crossfx_audio::wireplumber_hook::{Installed, Place};
        use crossfx_ui::dialogs::settings::{SettingsAction, WirePlumberHook, WirePlumberRestart};

        let mut app = App::headless_for_tests();
        let mut state = app.settings_state();
        assert_eq!(state.wireplumber_hook, WirePlumberHook::default());
        app.drain_events();
        app.handle_settings(&SettingsAction::SetWirePlumberHook(true), &mut state);
        assert_eq!(
            app.state.notification.as_deref(),
            Some(WIREPLUMBER_NOT_CHANGED)
        );
        assert!(!state.wireplumber_hook.on);

        let dir = tempfile::TempDir::new().expect("a scratch directory");
        let place = Place::under(&dir.path().join("config"), &dir.path().join("data"));
        app.wireplumber = wireplumber::WirePlumberHost::for_tests(
            place.clone(),
            || Some((0, 5, 17)),
            |_| Some(true),
            || Ok(()),
        );
        let mut state = app.settings_state();
        assert_eq!(
            state.wireplumber_hook,
            WirePlumberHook {
                available: true,
                on: false,
                restart: WirePlumberRestart::NotNeeded
            }
        );
        app.handle_settings(&SettingsAction::SetWirePlumberHook(true), &mut state);
        assert_eq!(place.installed(), Installed::Current);
        assert!(state.wireplumber_hook.on);
        assert_eq!(state.wireplumber_hook.restart, WirePlumberRestart::Due);
        // The stand-in's WirePlumber is still the one from before the change.
        app.handle_settings(&SettingsAction::RestartWirePlumber, &mut state);
        // Made on a thread of its own; the pane, drawn again, learns how it went.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.wireplumber_hook.restart == WirePlumberRestart::Due
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.refresh_settings_state(&mut state);
        }
        assert_eq!(state.wireplumber_hook.restart, WirePlumberRestart::Failed);

        // Unticked again: the files are back to what the WirePlumber from before read, and there
        // is nothing to restart it for.
        app.handle_settings(&SettingsAction::SetWirePlumberHook(false), &mut state);
        assert_eq!(place.installed(), Installed::No);
        assert!(!state.wireplumber_hook.on);
        assert_eq!(
            state.wireplumber_hook.restart,
            WirePlumberRestart::NotNeeded
        );
    }
}

#[cfg(test)]
mod export_folder_tests {
    use super::default_export_dir;

    /// CrossFX exports into a folder of its own name, never into the original FxSound's, which
    /// Windows does not tell from `fxsound`. The path is only built: nothing is created or read.
    #[test]
    fn the_default_export_folder_is_crossfx_own_and_never_the_original_s() {
        let dir = default_export_dir();
        let own = std::path::Path::new("CrossFX")
            .join("Presets")
            .join("Export");
        assert!(dir.ends_with(&own), "{}", dir.display());
        for component in dir.components() {
            let component = component.as_os_str().to_string_lossy();
            assert!(
                !component.eq_ignore_ascii_case("fxsound"),
                "{}",
                dir.display()
            );
        }
    }
}
