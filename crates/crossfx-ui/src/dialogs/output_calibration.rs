//! The calibration of speakers and headphones (AGENTS.md 3.13, design §5): the channel check.
//!
//! A pane over Settings, as the microphone's wizard is: a titled [`DialogChrome`] over a dimmed
//! backdrop. Its pages are the design's (§5.2): what is saved for the device, who listens, which
//! side each channel is heard from, the phase of a pair of separate speakers, the middle, and the
//! end with Save and Cancel. Until Save, everything is a preview; Cancel puts back what was there.
//!
//! ## Pure view
//!
//! [`OutputCalibrationDialog`] borrows an [`OutputCalibrationView`] and returns what the user
//! pressed ([`OcAction`]). The test sound, its cap and its steps, the answers and what they mean,
//! the preview and the saving are the application's state machine (`crossfx-app`'s
//! `output_calibration`); nothing here sees a meter, a clock or the settings. Messages arrive
//! translated.
//!
//! ## Keyboard
//!
//! Tab goes from control to control, Space and Enter press the one in focus — a play button plays
//! — and the arrows move a slider in focus by half a decibel. Escape is [`OcAction::Escape`]: the
//! application stops a sound that plays with it, and closes the window with a second one. Every
//! control carries its name for a screen reader.

mod by_ear;
pub mod catalogue;
pub mod hearing;
pub mod mic_file;
pub mod subwoofer;
pub mod sweep;
#[cfg(test)]
mod testing;
pub mod tone;

pub use catalogue::{CatalogueAction, CatalogueView, Query};
pub use hearing::{HearingAction, HearingEar, HearingHint, HearingStage, HearingView};
pub use mic_file::{FullRangeResult, FullRangeView, MicFileAction, MicFileInfo, MicFileView};
use subwoofer::{SUB_BLUETOOTH, SUB_NO_CHANNEL, SUB_WEAK_BASS};
pub use subwoofer::{SubwooferAction, SubwooferResult, SubwooferView};
pub use sweep::{SweepAction, SweepHeard, SweepMark, SweepStage, SweepView};
pub use tone::{ToneAction, ToneRegion, ToneStage, ToneView};

use super::{
    DialogChrome, DialogResponse, TextButton, draw_truncated, draw_wrapped, normal_font, small_font,
};
use crate::assets::AssetCache;
use crate::theme::{FxColor, Palette};
use crossfx_core::i18n::{tr, tr_args};
use egui::{
    Align2, CornerRadius, Id, Key, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};

// =============================================================================================
// The words
// =============================================================================================

/// Settings ▸ Audio's button, and the window's title.
pub const CALIBRATE: &str = "Calibrate…";
pub const TITLE: &str = "Speaker and headphone calibration";
pub const NOTHING_SAVED: &str = "Nothing is saved for this device.";
/// The start page and Settings > Audio's tooltip, for an entry whose two switches are off.
pub const SAVED_OFF: &str = "The calibration saved for this device is switched off.";
pub const CHANNEL_CHECK: &str = "Channel check";
pub const HEADPHONE_PROFILE: &str = "Headphone profile";
pub const REMOVE_CALIBRATION: &str = "Remove calibration";
pub const OTHER_DEVICES: &str = "Other devices";
pub const LISTENING_WITH: &str = "What are you listening with?";
pub const LISTEN_HEADPHONES: &str = "Headphones";
pub const SEPARATE_SPEAKERS: &str = "Separate speakers";
pub const BUILT_IN_SPEAKERS: &str = "Speakers in a laptop or monitor";
pub const PAUSE_OTHER: &str = "Pause other sound. The test starts quietly.";
pub const PLAY: &str = "Play the sound";
pub const STOP: &str = "Stop the sound";
pub const LOUDER: &str = "Louder";
pub const WHERE_HEARD: &str = "Where did you hear it?";
pub const ON_THE_LEFT: &str = "On the left";
pub const ON_THE_RIGHT: &str = "On the right";
pub const IN_THE_MIDDLE: &str = "In the middle";
pub const HEAR_NOTHING: &str = "I hear nothing";
pub const TURN_UP: &str = "Turn the volume up and try again.";
pub const SEEMS_SILENT: &str = "This channel seems to be silent. Check the cable.";
pub const NO_SUBWOOFER: &str = "Without a subwoofer this is normal.";
pub const SWAPPED: &str = "Left and right are swapped. CrossFX can swap them back.";
pub const SWAP_SIDES: &str = "Swap sides";
pub const DO_NOT_MATCH: &str = "The answers do not match. Try again.";
pub const ONE_SPEAKER: &str =
    "This device plays both sides through one speaker, so there is nothing to balance.";
pub const WHICH_FULLER: &str = "Which sound is fuller and comes from the middle?";
pub const FIRST: &str = "First";
pub const SECOND: &str = "Second";
pub const NO_DIFFERENCE: &str = "No difference";
pub const WRONG_WAY_ROUND: &str = "One speaker seems to be connected the wrong way round (plus and \
                                   minus swapped). CrossFX can correct it.";
pub const WITHOUT_CORRECTION: &str = "Without the correction";
pub const WITH_CORRECTION: &str = "With the correction";
pub const USE_CORRECTION: &str = "Use the correction";
/// The last page's list of what will be saved: the sides swapped back, a polarity turned (%s is
/// the speaker's name).
pub const SIDES_SWAPPED: &str = "Left and right swapped back";
pub const POLARITY_CORRECTED: &str = "Polarity corrected: %s";
/// The middle page of a device whose channels are not named left and right.
pub const NO_SIDES: &str = "CrossFX cannot tell which channel is left and which is right.";
pub const PLACE_EQUALLY: &str = "Place both speakers equally far from you.";
pub const MOVE_SLIDER: &str = "Move the slider until the sound is in the middle.";
pub const LARGE_DIFFERENCE: &str = "The difference is large. Check where the speakers stand.";
pub const BALANCE_OFF_CENTRE: &str =
    "Balance in CrossFX is not in the middle. The test sound follows it.";
pub const PROCESSED_BY: &str = "%s is processing the sound of this device. Switch it off to \
                                calibrate or measure.";
pub const NO_HEADPHONES_HERE: &str = "I do not plug headphones into this device.";
pub const SAME_FOR_HEADPHONES: &str =
    "Headphones plugged into this device may get the same calibration.";
pub const SOUND_MUTED: &str = "The sound is muted. Turn it on and try again.";
pub const ABOVE_FULL: &str = "Set the device's volume to 100 % or less and try again.";
pub const COULD_NOT_PLAY: &str = "CrossFX could not play the test sound.";
pub const TOO_MANY: &str = "Too many saved devices. Remove one first.";
pub const ORIGINAL_SOUND: &str =
    "The calibration is off while \"Like the original FxSound LLC\" includes the sound.";
pub const CHECK_DONE: &str = "The check is done. Save it for this device?";
pub const NOTHING_CHANGED: &str = "The check found nothing to change.";
pub const NEXT: &str = "Next";
pub const BACK: &str = "Back";
/// A channel at a position the calibration does not name.
pub const CHANNEL_N: &str = "Channel %s";

// The headphone profile (K2, design §2 and §5.2).
/// The start page's way to the profile's page.
pub const OPEN_PROFILE: &str = "Headphone profile…";
pub const PROFILE_INTRO: &str =
    "Evens out the sound of your headphones. Presets work on top of it.";
pub const PROFILE_STEP_1: &str = "1. Open autoeq.app and find your headphones. If there are \
                                  several entries, take the first one with exactly your model's name.";
pub const PROFILE_STEP_2: &str = "2. In \"Select equalizer app\" choose \"EqualizerAPO \
                                  ParametricEq\" and press the download arrow. You do not need to \
                                  install Equalizer APO.";
pub const PROFILE_STEP_3: &str = "3. Choose the downloaded file here.";
pub const OPEN_AUTOEQ: &str = "Open autoeq.app";
pub const CHOOSE_FILE: &str = "Choose the file…";
pub const DROP_OR_PASTE: &str = "You can also drop the file on this window or paste its text.";
pub const NOT_EVERY_MODEL: &str =
    "Not every model is listed. A profile for another model will not fit.";
pub const PROFILE_QUIETER: &str = "The sound is quieter with the profile: this headroom keeps \
                                   loud passages clean. Turn the volume up if you need to.";
pub const LOUDER_WITHOUT: &str = "Without the profile the sound will be louder by about %s dB.";
pub const HOLD_TO_COMPARE: &str = "Hold to compare";
pub const REMOVE_PROFILE: &str = "Remove the profile";
pub const SPEAKERS_TOO: &str =
    "If speakers play through this device too, they get the profile as well.";
pub const LINE_NOT_SUPPORTED: &str = "CrossFX cannot use this file: line %s is not supported.";
pub const GRAPHIC_EQ: &str =
    "This is a graphic equalizer file. Choose \"EqualizerAPO ParametricEq\" on the site.";
pub const LOWERS_TOO_MUCH: &str = "This profile lowers the sound too much.";
pub const TOO_MANY_FILTERS: &str = "This profile has more than %s filters.";
pub const NOT_A_PROFILE: &str = "This file is not a headphone profile.";
pub const COULD_NOT_READ: &str = "CrossFX could not read this file.";

// The speaker timing, room bass and microphone measurement pages (K3 and K5, design §2).
pub const TIMING_ROOM: &str = "Speaker timing and room";
pub const OPEN_DELAYS: &str = "Speaker delay…";
pub const MEASURE_MIC: &str = "Measure with a microphone…";
pub const SWITCH_DELAY: &str = "Speaker delay";
pub const SWITCH_ROOM: &str = "Room correction";
/// The ways to the pages of 1.3.0, each shown once the application offers its page ([`Offers`]).
pub const OPEN_HEARING: &str = "Hearing check…";
pub const OPEN_SWEEP: &str = "Sweep…";
pub const OPEN_TONE: &str = "Tonal balance…";
pub const OPEN_MIC_FILE: &str = "Microphone file…";
pub const OPEN_CATALOGUE: &str = "Find your headphones…";
pub const OPEN_SUBWOOFER: &str = "Subwoofer…";
/// The switches of what those pages save.
pub const HEARING_CHECK: &str = "Hearing check";
pub const SWEEP: &str = "Sweep";
pub const TONAL_BALANCE: &str = "Tonal balance";
pub const FULL_RANGE: &str = "Full-range correction";
pub const NO_DELAYS_HEADPHONES: &str = "Speaker timing does not apply to headphones.";
pub const DELAY_HINT: &str = "The farthest speaker needs no delay. Delay the nearer ones.";
pub const DELAY_MS_LABEL: &str = "Delay, ms";
pub const DELAY_NOTE: &str = "Delays add up to %s ms to what you hear.";
pub const RESET: &str = "Reset";
pub const MICROPHONE: &str = "Microphone";
pub const MEASURE: &str = "Measure";
pub const REPEAT: &str = "Repeat";
pub const MEASURE_AGAIN: &str = "Measure again";
pub const MEASURING: &str = "Measuring…";
pub const MEASURE_INTRO: &str =
    "Place the microphone where you listen, at ear height, point it at the centre speaker.";
pub const BASS_HEADING: &str = "Room bass";
pub const BASS_INTRO: &str = "Place the microphone at the place you listen from. You will move \
                               it to 5 places around it, at least half a metre apart.";
pub const PLACE_N: &str = "Place %s";
pub const NO_BOOM: &str = "No strong boom in the bass was found.";
pub const ONLY_PEAKS: &str = "Only peaks are lowered; dips are left alone. This works around \
                              the places measured.";
pub const CUT_ROW: &str = "%s Hz: cut %s dB, Q %s";
pub const CAPPED_TRIM: &str = "A trim reached its limit. Check where the speakers stand.";
pub const REFUSAL_SEPARATE: &str = "Microphone measurement is only for separate speakers.";
pub const REFUSAL_NO_CAPTURE: &str = "The microphone cannot be opened for measurement.";
pub const REFUSAL_BLUETOOTH: &str = "A Bluetooth microphone cannot be used for measurement.";
pub const REFUSAL_BUILT_IN: &str =
    "The computer's own microphone cannot be used to measure its built-in speakers.";
pub const REFUSAL_NOT_RAW: &str =
    "The microphone does not provide RAW capture without sound processing.";
pub const REFUSAL_EFFECT: &str =
    "Sound processing is active on this device. Switch it off for the measurement.";
/// APO mode with an effect that knows no calibration: Windows keeps the one it loaded until its
/// audio service restarts.
pub const EFFECT_OUTDATED: &str = "Windows is still running an older CrossFX effect. Restart \
                                   Windows to use the calibration.";
/// The power is off, which hands the sound back to Windows: no test sound can play.
pub const POWER_OFF: &str = "CrossFX is switched off. Switch it on to use the calibration.";
pub const REFUSAL_OUTPUT_BUSY: &str =
    "The output is not playing through CrossFX on this device now.";
pub const FAULT_TOO_NOISY: &str = "The recording is too noisy. Move closer or press Louder.";
pub const FAULT_CLIPPED: &str = "The recording was too loud and clipped. Turn the microphone down.";
pub const FAULT_DRIFT: &str = "The timing of the recording drifted. Try again.";
pub const FAULT_MARKER: &str =
    "The test sound was not recorded. Check the microphone and try again.";
pub const FAULT_TWO_ARRIVALS: &str =
    "The sound arrived twice with similar loudness. Move the microphone.";
pub const FAULT_GAIN: &str =
    "The microphone volume changed during the measurement. Do not touch it and try again.";
pub const FAULT_REPEAT: &str = "The two measurements did not agree. Measure again.";
pub const FAULT_INTERRUPTED: &str = "The measurement was interrupted.";

/// The translated reason a measurement is unavailable ([`crossfx_core::calibration::
/// MeasureRefusal`]).
#[must_use]
pub fn measure_refusal_text(reason: &crossfx_core::calibration::MeasureRefusal) -> String {
    use crossfx_core::calibration::MeasureRefusal as R;
    match reason {
        R::NotSeparateSpeakers => tr(REFUSAL_SEPARATE),
        R::NoCapture => tr(REFUSAL_NO_CAPTURE),
        R::BluetoothMic => tr(REFUSAL_BLUETOOTH),
        R::BuiltInMicForBuiltInSpeakers => tr(REFUSAL_BUILT_IN),
        R::MicNotRaw => tr(REFUSAL_NOT_RAW),
        R::DeviceEffectActive(product) if product.is_empty() => tr(REFUSAL_EFFECT),
        R::DeviceEffectActive(product) => tr_args(PROCESSED_BY, &[product]),
        R::EffectOutdated => tr(EFFECT_OUTDATED),
        // The window says «Like the original FxSound LLC» itself; what is left is the original
        // FxSound in charge of the sound.
        R::SoundModeUnsupported | R::OutputBusy => tr(REFUSAL_OUTPUT_BUSY),
        R::OutputMuted => tr(SOUND_MUTED),
        R::AboveFull => tr(ABOVE_FULL),
        R::NoSubwooferChannel => tr(SUB_NO_CHANNEL),
        R::BluetoothOutput => tr(SUB_BLUETOOTH),
    }
}

/// The translated reason a measurement attempt gave no result ([`crossfx_core::calibration::
/// MeasureFault`]).
#[must_use]
pub fn measure_fault_text(fault: &crossfx_core::calibration::MeasureFault) -> String {
    use crossfx_core::calibration::MeasureFault as F;
    match fault {
        F::TooNoisy { .. } => tr(FAULT_TOO_NOISY),
        F::Clipped => tr(FAULT_CLIPPED),
        F::Drift => tr(FAULT_DRIFT),
        F::MarkerMissing => tr(FAULT_MARKER),
        F::TwoArrivals => tr(FAULT_TWO_ARRIVALS),
        F::GainMoved => tr(FAULT_GAIN),
        F::RepeatMismatch => tr(FAULT_REPEAT),
        F::Interrupted => tr(FAULT_INTERRUPTED),
        F::WeakBass => tr(SUB_WEAK_BASS),
    }
}

/// What each channel is called, by its position's settings key (`crossfx_core::calibration::
/// Position::name`); `None` for a position without a name of its own.
#[must_use]
pub fn position_label(key: &str) -> Option<String> {
    match key {
        "MONO" => Some(tr("Mono")),
        "FL" => Some(tr("Front left")),
        "FR" => Some(tr("Front right")),
        "FC" => Some(tr("Centre")),
        "LFE" => Some(tr("Subwoofer")),
        "SL" => Some(tr("Side left")),
        "SR" => Some(tr("Side right")),
        "RL" => Some(tr("Rear left")),
        "RR" => Some(tr("Rear right")),
        "RC" => Some(tr("Rear centre")),
        "FLC" => Some(tr("Front left of centre")),
        "FRC" => Some(tr("Front right of centre")),
        "TC" => Some(tr("Top centre")),
        _ => None,
    }
}

// =============================================================================================
// The view model
// =============================================================================================

/// The window's pages (design §5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OcPage {
    Start,
    Listening,
    Sides,
    Phase,
    Middle,
    Done,
    /// The headphone profile (K2), opened from the start page.
    Profile,
    /// The manual speaker delays (K3), opened from the start page.
    Delays,
    /// The microphone measurement (K5): setup, timing results and room bass.
    Measure,
    /// The hearing check ([`hearing`]), opened from the start page.
    Hearing,
    /// The measured microphone's file ([`mic_file`]), opened from the measurement page.
    MicFile,
    /// The headphone profiles' catalogue ([`catalogue`]), opened from the profile page.
    Catalogue,
    /// The subwoofer's alignment ([`subwoofer`]), opened from the measurement page.
    Subwoofer,
    /// The sweep ([`sweep`]), opened from the start page.
    Sweep,
    /// The tonal balance ([`tone`]), opened from the start page.
    Tone,
}

/// Which of the pages with a file of their own the window leads to. A way to a page that is not
/// offered is not drawn at all: no button that does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Offers {
    pub hearing: bool,
    pub mic_file: bool,
    pub catalogue: bool,
    pub subwoofer: bool,
    /// The tuning by ear: the sweep and the tonal balance.
    pub tuning: bool,
}

/// The stage of the microphone measurement page (K5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MeasureStage {
    /// Microphone choice and the start button.
    #[default]
    Setup,
    /// The levels and arrival delays table.
    Timing,
    /// The five room bass places and, once all are measured, the cuts.
    Bass,
}

/// Who listens, by the user's answer on the second page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Listener {
    Headphones,
    SeparateSpeakers,
    BuiltIn,
}

/// Where the user heard a channel's sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Heard {
    Left,
    Right,
    Middle,
    Nothing,
}

/// The phase page's answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pick {
    First,
    Second,
    NoDifference,
}

/// One channel of the lane, as the pages list it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelRow {
    pub label: String,
    /// What the user answered for it on the sides page.
    pub heard: Option<Heard>,
    /// Its level on the middle page, dB: 0 or a cut.
    pub level_db: f32,
    /// How far it may be cut, dB (negative).
    pub lowest_db: f32,
    /// One of the front pair: the middle page's centre slider sets it, not a slider of its own.
    pub front: bool,
    /// Its position is known, so it can have a level ("Channel 3" cannot).
    pub adjustable: bool,
}

/// What the window shows (module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct OutputCalibrationView {
    /// The device's name, under the title.
    pub device: String,
    pub page: OcPage,
    /// What is saved for the device, in words; `None` for nothing.
    pub saved: Option<String>,
    /// An entry is saved for the device, but both its switches are off: the start page says so and
    /// still offers to remove it.
    pub saved_off: bool,
    /// The switches of the start page, for what is saved.
    pub channel_check: Option<bool>,
    pub profile: Option<bool>,
    /// The other devices with a calibration, by name.
    pub others: Vec<String>,
    /// The start page's warnings, translated.
    pub notes: Vec<String>,
    /// The listener the device suggests, outlined; nothing is chosen for the user.
    pub suggested: Option<Listener>,
    pub channels: Vec<ChannelRow>,
    /// The channel the answers are for: the last one played.
    pub current: Option<usize>,
    /// A test sound is asked for or plays.
    pub playing: bool,
    /// "Louder" can do something.
    pub can_louder: bool,
    /// The channel played last has been heard playing: its answers can be given.
    pub answerable: bool,
    /// What the page says over its buttons, translated.
    pub message: Option<String>,
    /// The sides page offers "Swap sides".
    pub offer_swap: bool,
    /// The phase page: a pair of sounds has been played, so it can be answered; the correction
    /// is offered.
    pub phase_answerable: bool,
    pub phase_offer: bool,
    /// The middle page's centre, dB, where the knob and the sound are: below 0 the right side is
    /// lowered, so the sound moves left; above 0 the left side.
    pub centre_db: f32,
    /// The front pair's sound is one speaker's: nothing to balance.
    pub mono: bool,
    /// The layout names a front pair: there is a middle to find between left and right.
    pub sides_known: bool,
    /// On Windows, a card whose speakers and headphone socket may be one endpoint: the middle page
    /// says that headphones may get the same levels.
    pub socket_shared: bool,
    /// The middle page asks for the speakers' placement first.
    pub speakers: bool,
    /// The tick "I do not plug headphones into this device", when it is asked for, and whether it
    /// is ticked.
    pub socket_tick: Option<bool>,
    /// "Next" (or "Save" on the last page) can be pressed.
    pub can_next: bool,
    /// The start page's "Measure with a microphone…" can be pressed.
    pub measure_open: bool,
    /// The headphone profile's page; `None` on the other pages.
    pub profile_page: Option<ProfileView>,
    /// The start page shows the "Speaker timing and room" block.
    pub timing_room: bool,
    /// The start page hides the block with the line that timing does not apply to headphones.
    pub timing_only_headphones: bool,
    /// Manual delays and the timing switches can be edited (not in the original
    /// sound mode or with an outdated effect, where no calibration plays).
    pub timing_editable: bool,
    /// Why timing/room editing is disabled: an outdated effect or the original sound; shown on the delay
    /// page so a mode change never leaves it pretending to be active.
    pub timing_blocked_note: Option<String>,
    /// The switch of a saved delay part, when one is saved; and of a saved room part.
    pub delay_switch: Option<bool>,
    pub room_switch: Option<bool>,
    /// The manual delay page; `None` on the other pages.
    pub delays_page: Option<DelayView>,
    /// The microphone measurement page; `None` on the other pages.
    pub measure_page: Option<MeasureView>,
    /// The ways to the pages below that are shown.
    pub offers: Offers,
    /// The switches of a saved hearing check and of a saved full-range response.
    pub hearing_switch: Option<bool>,
    pub response_switch: Option<bool>,
    /// The switches of a saved sweep and of a saved tonal balance.
    pub sweep_switch: Option<bool>,
    pub tone_switch: Option<bool>,
    /// Each of them on its own page, `None` on the others.
    pub hearing_page: Option<HearingView>,
    pub mic_file_page: Option<MicFileView>,
    pub catalogue_page: Option<CatalogueView>,
    pub subwoofer_page: Option<SubwooferView>,
    pub sweep_page: Option<SweepView>,
    pub tone_page: Option<ToneView>,
}

/// One channel's row on the manual delay page.
#[derive(Debug, Clone, PartialEq)]
pub struct DelayRow {
    pub label: String,
    /// Delay, ms, 0.00–20.00.
    pub ms: f32,
}

/// The manual delay page (K3).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DelayView {
    pub rows: Vec<DelayRow>,
    /// What the delays add to the heard sound after normalisation, ms (max − min).
    pub added_ms: f32,
}

/// A microphone the user can pick for measuring.
#[derive(Debug, Clone, PartialEq)]
pub struct MicRow {
    pub label: String,
    pub selected: bool,
}

/// One position's line in the timing results table; values are already formatted.
#[derive(Debug, Clone, PartialEq)]
pub struct TimingRow {
    pub label: String,
    /// Relative level, e.g. "−2.5 dB".
    pub level: String,
    /// Arrival delay, e.g. "1.20 ms ≈ 41.2 cm".
    pub delay: String,
    /// Signal-to-noise ratio, e.g. "SNR 35 dB".
    pub quality: String,
}

/// One of the five room bass places.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaceRow {
    pub label: String,
    pub done: bool,
    /// Measuring now.
    pub active: bool,
}

/// The microphone measurement page (K5).
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureView {
    pub stage: MeasureStage,
    /// The microphones the user can choose from.
    pub mics: Vec<MicRow>,
    /// A measurement is running (Stop and Louder are shown).
    pub playing: bool,
    /// "Louder" can do something.
    pub can_louder: bool,
    /// The setup page's "Measure" can be pressed.
    pub can_measure: bool,
    /// The setup page's "Measure again" can start timing over.
    pub can_again: bool,
    /// Setup stage: the microphone placeholder when none is picked.
    pub no_mic: bool,
    /// Timing results table.
    pub timing_rows: Vec<TimingRow>,
    /// A capped trim notice, translated.
    pub timing_note: Option<String>,
    /// The timing result is complete enough for "Next".
    pub timing_can_next: bool,
    /// The five room bass places.
    pub places: Vec<PlaceRow>,
    /// All five places are measured: the cuts and curves are shown.
    pub bass_done: bool,
    /// Notes under the bass result (no boom found; only peaks are lowered).
    pub bass_notes: Vec<String>,
    /// The cuts as formatted rows.
    pub bass_cuts: Vec<String>,
    /// Response before and after the cuts, `(Hz, dB)` from low to high.
    pub curve_before: Vec<(f32, f32)>,
    pub curve_after: Vec<(f32, f32)>,
    /// Bass result is complete for "Next".
    pub bass_can_next: bool,
}

/// The headphone profile's page (K2).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProfileView {
    /// The profile shown: its name (empty for one without) and its curve, `(Hz, dB)` from low to
    /// high. An empty curve: no profile yet, the page shows the three steps.
    pub name: String,
    /// "By …", translated, for a profile whose author is known.
    pub by: Option<String>,
    /// It is from OPRA's list, which is named and linked beside its author.
    pub from_opra: bool,
    pub curve: Vec<(f32, f32)>,
    /// How much louder the sound gets without it, dB (positive).
    pub louder_db: f32,
    /// "Hold to compare" is held.
    pub comparing: bool,
    /// A profile is saved for the device: it can be removed.
    pub saved: bool,
    /// The profile shown is not the saved one: Save can be pressed.
    pub changed: bool,
    /// The device may also play through speakers (design §5.2).
    pub speakers_too: bool,
    /// A warning, translated: the calibration is off in «Like the original FxSound LLC».
    pub note: Option<String>,
}

impl OutputCalibrationView {
    /// The window's outer size.
    #[must_use]
    pub fn window_size(&self) -> Vec2 {
        layout::WINDOW_SIZE
    }
}

/// What the user did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OcAction {
    /// The ✕, or Cancel: nothing is saved, what was there plays again.
    Close,
    /// Escape: a sound playing stops; with none, the window closes.
    Escape,
    ChannelCheck(bool),
    Profile(bool),
    Remove,
    RemoveOther(usize),
    /// The start page's Start.
    Begin,
    Listen(Listener),
    /// Play one channel.
    Play(usize),
    /// Play both front speakers.
    PlayFront,
    Stop,
    Louder,
    Answer(Heard),
    Swap,
    /// The phase page's pair of sounds.
    PlayPhase,
    Pick(Pick),
    PlayWithout,
    PlayWith,
    UseCorrection,
    /// The middle page's centre slider, dB.
    Centre(f32),
    /// Another channel's level, dB.
    Level(usize, f32),
    SocketTick(bool),
    Next,
    Back,
    Save,
    /// The start page's way to the headphone profile.
    OpenProfile,
    /// Open autoeq.app in the user's browser.
    OpenAutoEq,
    /// The file picker (the shell runs it and hands the file to the application).
    ChooseFile,
    /// "Hold to compare" pressed (`true`) or let go.
    Compare(bool),
    /// Keep the profile shown for the device.
    SaveProfile,
    /// Drop the device's profile.
    RemoveProfile,
    /// The start page's way to the manual delays.
    OpenDelays,
    /// The start page's way to the microphone measurement.
    OpenMeasure,
    /// The saved delay switch on the start page.
    TimingOn(bool),
    /// The saved room correction switch on the start page.
    RoomOn(bool),
    /// A channel's delay on the delay page, ms, by row.
    Delay(usize, f32),
    /// A channel's delay back to 0 ms, by row.
    ResetDelay(usize),
    /// Pick the microphone with this row index.
    PickMic(usize),
    /// Start the timing measurement (or restart it from setup).
    MeasureStart,
    /// Measure timing again from the results page.
    MeasureAgain,
    /// Measure (or repeat) the room bass place at this index (0..5).
    MeasurePlace(usize),
    /// What belongs to the pages with a file of their own.
    Hearing(HearingAction),
    MicFile(MicFileAction),
    Catalogue(CatalogueAction),
    Subwoofer(SubwooferAction),
    Sweep(SweepAction),
    Tone(ToneAction),
}

/// What lets go of the buttons that are held, "Hold to compare" and the sweep's two, on whichever
/// page there is one, for a window that will not hear of the pointer or the key coming up. Nothing
/// where none is held.
pub const LET_GO: [OcAction; 5] = [
    OcAction::Compare(false),
    OcAction::Hearing(HearingAction::Compare(false)),
    OcAction::Sweep(SweepAction::Release),
    OcAction::Sweep(SweepAction::Compare(false)),
    OcAction::Tone(ToneAction::Compare(false)),
];

/// Where things are, in points.
pub mod layout {
    use egui::{Vec2, vec2};

    pub const CONTENT_SIZE: Vec2 = vec2(560.0, 480.0);
    /// Outer size: the content and the chrome around it.
    pub const WINDOW_SIZE: Vec2 = vec2(570.0, 567.0);
    pub const MARGIN: f32 = 20.0;
    pub const DEVICE_HEIGHT: f32 = 20.0;
    pub const HEADING_HEIGHT: f32 = 26.0;
    pub const ROW: f32 = 30.0;
    pub const GAP: f32 = 6.0;
    pub const BUTTON_HEIGHT: f32 = 30.0;
    pub const MESSAGE_HEIGHT: f32 = 40.0;
    /// The narrowest a button is, and the room around its label.
    pub const BUTTON_MIN: f32 = 80.0;
    pub const BUTTON_PADDING: f32 = 12.0;
    /// The slider's track and knob.
    pub const TRACK_HEIGHT: f32 = 4.0;
    pub const KNOB: f32 = 14.0;
    /// What an arrow key moves a slider by, dB.
    pub const SLIDER_STEP_DB: f32 = 0.5;
}

// =============================================================================================
// Drawing
// =============================================================================================

/// The window. See the module docs.
pub struct OutputCalibrationDialog<'a> {
    view: &'a OutputCalibrationView,
}

impl<'a> OutputCalibrationDialog<'a> {
    #[must_use]
    pub fn new(view: &'a OutputCalibrationView) -> Self {
        Self { view }
    }

    /// Draw it into `outer`, which should be [`OutputCalibrationView::window_size`].
    pub fn show(
        self,
        ui: &mut Ui,
        outer: Rect,
        palette: Palette,
        assets: &mut AssetCache,
        id_salt: impl std::hash::Hash + std::fmt::Debug,
    ) -> DialogResponse<OcAction> {
        let view = self.view;
        let id = Id::unique("fx_output_calibration").with(id_salt);
        let mut response = DialogResponse::default();
        let chrome =
            DialogChrome::titled(&tr(TITLE)).show(ui, outer, palette, assets, id.with("chrome"));
        response.drag_started = chrome.drag_started;
        response.push_if(chrome.close_clicked, OcAction::Close);
        // Escape in a delay being typed or in the open microphone list is that control's: it
        // gives the value or the list up, and the window with its unsaved work stays. The list is
        // still open here, before it is drawn; a text field has lost the focus already when the
        // frame begins, so the frame before says whether one had it.
        let typing_id = id.with("typing");
        let taken = ui.data(|data| data.get_temp::<bool>(typing_id)) == Some(true)
            || egui::Popup::is_any_open(ui.ctx());
        response.push_if(
            !taken && ui.input(|i| i.key_pressed(Key::Escape)),
            OcAction::Escape,
        );
        let content = chrome.content;
        let mut page = Page {
            ui,
            content,
            palette,
            id: id.with(view.page),
            response: &mut response,
            y: content.top(),
            next_button: 0,
        };
        page.small_line(&view.device, FxColor::DefaultText, layout::DEVICE_HEIGHT);
        match view.page {
            OcPage::Start => start(&mut page, view),
            OcPage::Listening => listening(&mut page, view),
            OcPage::Sides => sides(&mut page, view),
            OcPage::Phase => phase(&mut page, view),
            OcPage::Middle => middle(&mut page, view),
            OcPage::Done => done(&mut page, view),
            OcPage::Profile => profile(&mut page, view),
            OcPage::Delays => delays(&mut page, view),
            OcPage::Measure => measure(&mut page, view),
            OcPage::Hearing => {
                hearing::draw(&mut page, &view.hearing_page.clone().unwrap_or_default());
            }
            OcPage::MicFile => {
                mic_file::draw(&mut page, &view.mic_file_page.clone().unwrap_or_default());
            }
            OcPage::Catalogue => {
                catalogue::draw(&mut page, &view.catalogue_page.clone().unwrap_or_default());
            }
            OcPage::Subwoofer => {
                subwoofer::draw(&mut page, &view.subwoofer_page.clone().unwrap_or_default());
            }
            OcPage::Sweep => {
                sweep::draw(&mut page, &view.sweep_page.clone().unwrap_or_default());
            }
            OcPage::Tone => {
                tone::draw(&mut page, &view.tone_page.clone().unwrap_or_default());
            }
        }
        // What a page draws keeps above its message and buttons, eight channels and all.
        #[cfg(test)]
        assert!(
            page.y <= page.buttons_top() - layout::MESSAGE_HEIGHT + 0.5,
            "{:?} runs into its message: {} > {}",
            view.page,
            page.y,
            page.buttons_top() - layout::MESSAGE_HEIGHT
        );
        // The middle page's levels reach headphones on a socket that shares the endpoint: said
        // where its messages go, which a page of eight channels has room for, until one comes.
        let socket = (view.page == OcPage::Middle && view.socket_shared && !view.mono)
            .then(|| tr(SAME_FOR_HEADPHONES));
        if let Some(message) = view.message.as_ref().or(socket.as_ref()) {
            page.message(message);
        }
        // The page went while one of the sweep's buttons was held: the release is still owed.
        if view.page != OcPage::Sweep
            && let Some(release) = sweep::left(ui, id.with(OcPage::Sweep))
        {
            response.push(release);
        }
        let typing = ui.ctx().text_edit_focused();
        ui.data_mut(|data| data.insert_temp(typing_id, typing));
        response
    }
}

/// A page being drawn, top to bottom.
struct Page<'u, 'r> {
    ui: &'u mut Ui,
    content: Rect,
    palette: Palette,
    id: Id,
    response: &'r mut DialogResponse<OcAction>,
    /// Where the next row starts.
    y: f32,
    /// Distinguishes repeated buttons with the same label (e.g. eight Reset buttons or several
    /// "Remove calibration" buttons) so their egui/AccessKit ids never collide.
    next_button: u32,
}

impl Page<'_, '_> {
    fn row(&mut self, height: f32) -> Rect {
        let rect = Rect::from_min_max(
            pos2(self.content.left() + layout::MARGIN, self.y),
            pos2(self.content.right() - layout::MARGIN, self.y + height),
        );
        self.y += height + layout::GAP;
        rect
    }

    fn small_line(&mut self, text: &str, colour: FxColor, height: f32) {
        let rect = self.row(height);
        draw_truncated(
            self.ui.painter(),
            text,
            small_font(),
            self.palette.color(colour),
            rect,
            Align2::LEFT_CENTER,
        );
    }

    fn heading(&mut self, text: &str) {
        let rect = self.row(layout::HEADING_HEIGHT);
        draw_truncated(
            self.ui.painter(),
            text,
            normal_font(),
            self.palette.color(FxColor::HighlightedText),
            rect,
            Align2::LEFT_CENTER,
        );
    }

    /// Words in the small font over `lines` lines.
    fn words(&mut self, text: &str, lines: f32) {
        let rect = self.row(lines * 18.0);
        draw_wrapped(
            self.ui.painter(),
            text,
            small_font(),
            self.palette.color(FxColor::DefaultText),
            rect,
        );
    }

    /// The message over the buttons, in the highlighted colour.
    fn message(&mut self, text: &str) {
        let rect = Rect::from_min_max(
            pos2(
                self.content.left() + layout::MARGIN,
                self.buttons_top() - layout::GAP - layout::MESSAGE_HEIGHT,
            ),
            pos2(
                self.content.right() - layout::MARGIN,
                self.buttons_top() - layout::GAP,
            ),
        );
        draw_wrapped(
            self.ui.painter(),
            text,
            small_font(),
            self.palette.color(FxColor::HighlightedText),
            rect,
        );
    }

    fn buttons_top(&self) -> f32 {
        self.content.bottom() - layout::MARGIN / 2.0 - layout::BUTTON_HEIGHT
    }

    fn label_width(&self, label: &str) -> f32 {
        let font = super::text_button_font(layout::BUTTON_HEIGHT);
        let text = self
            .ui
            .painter()
            .layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER)
            .size()
            .x;
        (text + 2.0 * layout::BUTTON_PADDING).max(layout::BUTTON_MIN)
    }

    /// A button at `rect`, named for a screen reader, that emits `action`.
    fn button(&mut self, rect: Rect, label: &str, action: OcAction, enabled: bool) -> bool {
        self.button_named(rect, label, label, action, enabled)
    }

    /// A button whose visible label may differ from its screen-reader name.
    fn button_named(
        &mut self,
        rect: Rect,
        label: &str,
        name: &str,
        action: OcAction,
        enabled: bool,
    ) -> bool {
        let salt = self.next_button;
        self.next_button = self.next_button.wrapping_add(1);
        let response = TextButton::new(label).enabled(enabled).show(
            self.ui,
            rect,
            self.palette,
            self.id.with(("button", salt, name)),
        );
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
        let clicked = response.clicked();
        self.response.push_if(clicked, action);
        clicked
    }

    /// Buttons in a row from the left of the next row, each as wide as its label.
    fn button_row(&mut self, buttons: &[(&str, OcAction, bool)]) {
        self.button_row_of(layout::BUTTON_HEIGHT, buttons);
    }

    /// [`Self::button_row`] in a row `height` high.
    fn button_row_of(&mut self, height: f32, buttons: &[(&str, OcAction, bool)]) {
        let row = self.row(height);
        let mut x = row.left();
        for (label, action, enabled) in buttons {
            let width = self
                .label_width(label)
                .min(row.right() - x)
                .max(layout::BUTTON_MIN / 2.0);
            let rect = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
            self.button(rect, label, *action, *enabled);
            x += width + layout::GAP;
        }
    }

    /// The page's own buttons at the bottom: `left` from the left edge, `right` from the right
    /// edge, the last of them rightmost.
    fn footer(&mut self, left: &[(&str, OcAction, bool)], right: &[(&str, OcAction, bool)]) {
        let top = self.buttons_top();
        let mut x = self.content.left() + layout::MARGIN;
        for (label, action, enabled) in left {
            let width = self.label_width(label);
            let rect = Rect::from_min_size(pos2(x, top), vec2(width, layout::BUTTON_HEIGHT));
            self.button(rect, label, *action, *enabled);
            x += width + layout::GAP;
        }
        let mut x = self.content.right() - layout::MARGIN;
        for (label, action, enabled) in right.iter().rev() {
            let width = self.label_width(label);
            x -= width;
            let rect = Rect::from_min_size(pos2(x, top), vec2(width, layout::BUTTON_HEIGHT));
            self.button(rect, label, *action, *enabled);
            x -= layout::GAP;
        }
    }

    /// A tick box with its words; emits `action(!checked)` when pressed.
    fn tick(&mut self, label: &str, checked: bool, action: fn(bool) -> OcAction) {
        let rect = self.row(layout::ROW - 6.0);
        self.tick_at(rect, label, checked, action, true);
    }

    /// A tick box at `rect`, for two switches sharing one row; `enabled` greys and disables it.
    fn tick_at(
        &mut self,
        rect: Rect,
        label: &str,
        checked: bool,
        action: fn(bool) -> OcAction,
        enabled: bool,
    ) {
        let id = self.id.with(("tick", label));
        let response = self.ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, checked, label));
        let colour = self
            .palette
            .color(FxColor::HighlightedText)
            .gamma_multiply(if enabled { 1.0 } else { 0.35 });
        let side = 16.0;
        let tick = Align2::LEFT_CENTER.align_size_within_rect(Vec2::splat(side), rect);
        self.ui.painter().rect_stroke(
            tick,
            CornerRadius::same(4),
            Stroke::new(1.5, colour),
            StrokeKind::Inside,
        );
        if checked {
            self.ui
                .painter()
                .rect_filled(tick.shrink(4.0), CornerRadius::same(2), colour);
        }
        if response.has_focus() {
            self.ui.painter().rect_stroke(
                rect.expand(1.0),
                CornerRadius::same(4),
                Stroke::new(1.0, colour.gamma_multiply(0.5)),
                StrokeKind::Outside,
            );
        }
        let words = Rect::from_min_max(pos2(tick.right() + 10.0, rect.top()), rect.max);
        draw_truncated(
            self.ui.painter(),
            label,
            normal_font(),
            colour,
            words,
            Align2::LEFT_CENTER,
        );
        self.response
            .push_if(enabled && response.clicked(), action(!checked));
    }

    /// A horizontal slider over `range` dB at `value`, named `label`; emits `action(new)` when
    /// moved by the pointer or by the arrows in focus, in steps of half a decibel.
    fn slider(
        &mut self,
        rect: Rect,
        label: &str,
        value: f32,
        range: (f32, f32),
        action: &dyn Fn(f32) -> OcAction,
    ) {
        let id = self.id.with(("slider", label));
        let response = self.ui.interact(rect, id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::slider(true, f64::from(value), label));
        let (low, high) = range;
        let track = Rect::from_center_size(
            rect.center(),
            vec2(rect.width() - layout::KNOB, layout::TRACK_HEIGHT),
        );
        let to_x = |db: f32| track.left() + (db - low) / (high - low) * track.width();
        let colour = self.palette.color(FxColor::HighlightedText);
        self.ui
            .painter()
            .rect_filled(track, CornerRadius::same(2), colour.gamma_multiply(0.3));
        let knob = Rect::from_center_size(
            pos2(to_x(value.clamp(low, high)), rect.center().y),
            Vec2::splat(layout::KNOB),
        );
        self.ui
            .painter()
            .rect_filled(knob, CornerRadius::same(7), colour);
        if response.has_focus() {
            self.ui.painter().rect_stroke(
                rect,
                CornerRadius::same(4),
                Stroke::new(1.0, colour.gamma_multiply(0.5)),
                StrokeKind::Outside,
            );
        }
        let step = layout::SLIDER_STEP_DB;
        let snap = |db: f32| ((db / step).round() * step).clamp(low, high);
        let mut moved = None;
        if let Some(at) = response
            .interact_pointer_pos()
            .filter(|_| response.dragged() || response.clicked())
        {
            let db = low + (at.x - track.left()) / track.width() * (high - low);
            moved = Some(snap(db));
        }
        if response.has_focus() {
            let (left, right) = self.ui.input(|i| {
                (
                    i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown),
                    i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp),
                )
            });
            if left {
                moved = Some(snap(value - step));
            } else if right {
                moved = Some(snap(value + step));
            }
        }
        if let Some(db) = moved.filter(|db| (db - value).abs() > f32::EPSILON) {
            self.response.push(action(db));
        }
    }
}

fn start(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(TITLE));
    let count = |switches: &[Option<bool>]| switches.iter().flatten().count();
    // The two of the tuning by ear share a row.
    let tuned = view.sweep_switch.or(view.tone_switch);
    let above = [view.channel_check, view.profile, view.hearing_switch, tuned];
    let timed = [view.delay_switch, view.room_switch, view.response_switch];
    let rows = start_rows(page, view, count(&above), count(&timed));
    let closer = rows.closer;
    match &view.saved {
        Some(saved) => page.words(saved, 1.0),
        None if view.saved_off => page.words(&tr(SAVED_OFF), 2.0),
        None => page.words(&tr(NOTHING_SAVED), 1.0),
    }
    if let Some(on) = view.channel_check {
        let rect = page.row(rows.tick);
        page.tick_at(rect, &tr(CHANNEL_CHECK), on, OcAction::ChannelCheck, true);
        page.y -= closer;
    }
    if let Some(on) = view.profile {
        let rect = page.row(rows.tick);
        page.tick_at(rect, &tr(HEADPHONE_PROFILE), on, OcAction::Profile, true);
        page.y -= closer;
    }
    if let Some(on) = view.hearing_switch {
        let rect = page.row(rows.tick);
        let action = |on| OcAction::Hearing(HearingAction::On(on));
        page.tick_at(rect, &tr(HEARING_CHECK), on, action, true);
        page.y -= closer;
    }
    if view.sweep_switch.is_some() || view.tone_switch.is_some() {
        // Side by side: both names are short.
        let row = page.row(rows.tick);
        let half = (row.width() - layout::GAP) / 2.0;
        if let Some(on) = view.sweep_switch {
            let rect = Rect::from_min_size(row.min, vec2(half, row.height()));
            let action = |on| OcAction::Sweep(SweepAction::On(on));
            page.tick_at(rect, &tr(SWEEP), on, action, true);
        }
        if let Some(on) = view.tone_switch {
            let left = if view.sweep_switch.is_some() {
                row.right() - half
            } else {
                row.left()
            };
            let rect = Rect::from_min_size(pos2(left, row.top()), vec2(half, row.height()));
            let action = |on| OcAction::Tone(ToneAction::On(on));
            page.tick_at(rect, &tr(TONAL_BALANCE), on, action, true);
        }
        page.y -= closer;
    }
    let (open_profile, open_hearing) = (tr(OPEN_PROFILE), tr(OPEN_HEARING));
    let mut opens = vec![(open_profile.as_str(), OcAction::OpenProfile, true)];
    if view.offers.hearing {
        opens.push((
            open_hearing.as_str(),
            OcAction::Hearing(HearingAction::Open),
            true,
        ));
    }
    page.button_row_of(rows.button, &opens);
    page.y -= rows.buttons_closer;
    if view.offers.tuning {
        let (open_sweep, open_tone) = (tr(OPEN_SWEEP), tr(OPEN_TONE));
        page.button_row_of(
            rows.button,
            &[
                (
                    open_sweep.as_str(),
                    OcAction::Sweep(SweepAction::Open),
                    true,
                ),
                (open_tone.as_str(), OcAction::Tone(ToneAction::Open), true),
            ],
        );
        page.y -= rows.buttons_closer;
    }
    if view.timing_only_headphones {
        page.words(&tr(NO_DELAYS_HEADPHONES), 1.0);
    } else if view.timing_room {
        if rows.timing_line {
            page.small_line(&tr(TIMING_ROOM), FxColor::HighlightedText, 18.0);
        }
        let (delay_label, measure_label) = (tr(OPEN_DELAYS), tr(MEASURE_MIC));
        page.button_row_of(
            rows.button,
            &[
                (
                    delay_label.as_str(),
                    OcAction::OpenDelays,
                    view.timing_editable,
                ),
                (
                    measure_label.as_str(),
                    OcAction::OpenMeasure,
                    view.measure_open && view.timing_editable,
                ),
            ],
        );
        page.y -= rows.buttons_closer;
        if view.delay_switch.is_some()
            || view.room_switch.is_some()
            || view.response_switch.is_some()
        {
            // Full-width rows: translated switch captions in the longer languages do not fit a
            // half-width tick beside another one.
            if let Some(on) = view.delay_switch {
                let rect = page.row(rows.timing_tick);
                page.tick_at(
                    rect,
                    &tr(SWITCH_DELAY),
                    on,
                    OcAction::TimingOn,
                    view.timing_editable,
                );
                page.y -= closer;
            }
            if let Some(on) = view.room_switch {
                let rect = page.row(rows.timing_tick);
                page.tick_at(
                    rect,
                    &tr(SWITCH_ROOM),
                    on,
                    OcAction::RoomOn,
                    view.timing_editable,
                );
                page.y -= closer;
            }
            if let Some(on) = view.response_switch {
                let rect = page.row(rows.timing_tick);
                page.tick_at(
                    rect,
                    &tr(FULL_RANGE),
                    on,
                    |on| OcAction::MicFile(MicFileAction::ResponseOn(on)),
                    view.timing_editable,
                );
                page.y -= closer;
            }
        }
    }
    for note in &view.notes {
        page.words(note, 2.0);
    }
    // As many of the other devices as there is room for above the message, at most four.
    let room = page.buttons_top() - layout::MESSAGE_HEIGHT - page.y - 18.0 - layout::GAP;
    let fit = ((room / (26.0 + layout::GAP)).floor().max(0.0) as usize).min(4);
    if !view.others.is_empty() && fit > 0 {
        page.small_line(&tr(OTHER_DEVICES), FxColor::HighlightedText, 18.0);
        let remove = tr(REMOVE_CALIBRATION);
        for (index, name) in view.others.iter().enumerate().take(fit) {
            let row = page.row(26.0);
            let width = page.label_width(&remove);
            let button = Rect::from_min_max(pos2(row.right() - width, row.top()), row.max);
            draw_truncated(
                page.ui.painter(),
                name,
                small_font(),
                page.palette.color(FxColor::DefaultText),
                Rect::from_min_max(row.min, pos2(button.left() - layout::GAP, row.bottom())),
                Align2::LEFT_CENTER,
            );
            page.button(button, &remove, OcAction::RemoveOther(index), true);
        }
    }
    let (remove, close, begin) = (tr(REMOVE_CALIBRATION), tr("Close"), tr("Start"));
    let left: &[(&str, OcAction, bool)] = if view.saved.is_some() || view.saved_off {
        &[(remove.as_str(), OcAction::Remove, true)]
    } else {
        &[]
    };
    page.footer(
        left,
        &[
            (close.as_str(), OcAction::Close, true),
            (begin.as_str(), OcAction::Begin, view.can_next),
        ],
    );
}

/// How tightly the rows of the start page stand.
struct StartRows {
    /// How much closer than usual a row stands to the one before.
    closer: f32,
    /// The same for the rows of buttons, which keep their distance on a page without the tuning by
    /// ear.
    buttons_closer: f32,
    tick: f32,
    timing_tick: f32,
    button: f32,
    /// The timing block has its line over it.
    timing_line: bool,
}

/// The rows of the start page, which has `ticks` rows of switches above its buttons and `timed` in
/// the timing block.
///
/// With every part saved they are more than the page was made for. They then close up and get
/// lower by as much as keeps the notes under them above the message, and the timing block, whose
/// switches and buttons name themselves, does without its line if that is not enough.
fn start_rows(
    page: &Page<'_, '_>,
    view: &OutputCalibrationView,
    ticks: usize,
    timed: usize,
) -> StartRows {
    let mut rows = StartRows {
        closer: if ticks + timed > 4 {
            layout::GAP / 2.0
        } else {
            0.0
        },
        buttons_closer: 0.0,
        tick: layout::ROW - 6.0,
        timing_tick: 22.0,
        button: layout::BUTTON_HEIGHT,
        timing_line: true,
    };
    if !view.offers.tuning && view.sweep_switch.is_none() && view.tone_switch.is_none() {
        return rows;
    }
    let pitch = |height: f32, count: usize| (height + layout::GAP) * count as f32;
    let saved = if view.saved.is_none() && view.saved_off {
        36.0
    } else {
        18.0
    };
    let timing = view.timing_room && !view.timing_only_headphones;
    let timed = if timing { timed } else { 0 };
    let buttons = 1 + usize::from(view.offers.tuning) + usize::from(timing);
    let needed = pitch(saved, 1)
        + pitch(rows.tick, ticks)
        + pitch(rows.timing_tick, timed)
        + pitch(rows.button, buttons)
        + pitch(18.0, usize::from(timing || view.timing_only_headphones))
        + pitch(36.0, view.notes.len());
    // The most there is to give: gaps down to a point, and what the words can do without.
    let (gap, tick, timing_tick, button) = (layout::GAP - 1.0, 4.0, 2.0, 4.0);
    let most = gap * (ticks + timed + buttons) as f32
        + tick * ticks as f32
        + timing_tick * timed as f32
        + button * buttons as f32;
    let room = page.buttons_top() - layout::MESSAGE_HEIGHT - page.y;
    let share = (needed - room) / most;
    rows.timing_line = share <= 1.0;
    let share = share.clamp(0.0, 1.0);
    rows.closer = gap * share;
    rows.buttons_closer = rows.closer;
    rows.tick -= tick * share;
    rows.timing_tick -= timing_tick * share;
    rows.button -= button * share;
    rows
}

fn listening(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(LISTENING_WITH));
    page.words(&tr(PAUSE_OTHER), 1.0);
    for (listener, label) in [
        (Listener::Headphones, tr(LISTEN_HEADPHONES)),
        (Listener::SeparateSpeakers, tr(SEPARATE_SPEAKERS)),
        (Listener::BuiltIn, tr(BUILT_IN_SPEAKERS)),
    ] {
        let row = page.row(layout::BUTTON_HEIGHT);
        let rect = Rect::from_min_size(row.min, vec2(row.width().min(320.0), row.height()));
        page.button(rect, &label, OcAction::Listen(listener), true);
        if view.suggested == Some(listener) {
            page.ui.painter().rect_stroke(
                rect.expand(2.0),
                CornerRadius::same(6),
                Stroke::new(1.0, page.palette.color(FxColor::HighlightedText)),
                StrokeKind::Outside,
            );
        }
    }
    let back = tr(BACK);
    page.footer(&[(back.as_str(), OcAction::Back, true)], &[]);
}

/// Play and stop, and Louder, for the sides and the middle.
fn sound_buttons(page: &mut Page<'_, '_>, view: &OutputCalibrationView, play: Option<OcAction>) {
    let (stop, louder, play_label) = (tr(STOP), tr(LOUDER), tr(PLAY));
    let mut buttons = Vec::new();
    if let Some(play) = play {
        buttons.push((play_label.as_str(), play, !view.playing));
    }
    buttons.push((stop.as_str(), OcAction::Stop, view.playing));
    buttons.push((louder.as_str(), OcAction::Louder, view.can_louder));
    page.button_row(&buttons);
}

fn heard_text(heard: Heard) -> String {
    match heard {
        Heard::Left => tr(ON_THE_LEFT),
        Heard::Right => tr(ON_THE_RIGHT),
        Heard::Middle => tr(IN_THE_MIDDLE),
        Heard::Nothing => tr(HEAR_NOTHING),
    }
}

fn sides(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(WHERE_HEARD));
    // A button for each channel, with the answer beside it.
    let columns = if view.channels.len() > 4 { 2 } else { 1 };
    let rows = view.channels.len().div_ceil(columns);
    let area = page.row(rows as f32 * (layout::BUTTON_HEIGHT + layout::GAP));
    let width = area.width() / columns as f32;
    for (index, channel) in view.channels.iter().enumerate() {
        let (column, line) = (index / rows, index % rows);
        let cell = Rect::from_min_size(
            pos2(
                area.left() + column as f32 * width,
                area.top() + line as f32 * (layout::BUTTON_HEIGHT + layout::GAP),
            ),
            vec2(width - layout::GAP, layout::BUTTON_HEIGHT),
        );
        let button = Rect::from_min_size(cell.min, vec2(cell.width() * 0.55, cell.height()));
        page.button(button, &channel.label, OcAction::Play(index), !view.playing);
        if view.current == Some(index) {
            page.ui.painter().rect_stroke(
                button.expand(2.0),
                CornerRadius::same(6),
                Stroke::new(1.0, page.palette.color(FxColor::HighlightedText)),
                StrokeKind::Outside,
            );
        }
        if let Some(heard) = channel.heard {
            draw_truncated(
                page.ui.painter(),
                &heard_text(heard),
                small_font(),
                page.palette.color(FxColor::DefaultText),
                Rect::from_min_max(pos2(button.right() + layout::GAP, cell.top()), cell.max),
                Align2::LEFT_CENTER,
            );
        }
    }
    sound_buttons(page, view, None);
    if view.current.is_some() {
        let answers = [
            (tr(ON_THE_LEFT), Heard::Left),
            (tr(ON_THE_RIGHT), Heard::Right),
            (tr(IN_THE_MIDDLE), Heard::Middle),
            (tr(HEAR_NOTHING), Heard::Nothing),
        ];
        let buttons: Vec<(&str, OcAction, bool)> = answers
            .iter()
            .map(|(label, heard)| (label.as_str(), OcAction::Answer(*heard), view.answerable))
            .collect();
        page.button_row(&buttons);
    }
    let swap = tr(SWAP_SIDES);
    if view.offer_swap {
        page.button_row(&[(swap.as_str(), OcAction::Swap, true)]);
    }
    let (back, next) = (tr(BACK), tr(NEXT));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[(next.as_str(), OcAction::Next, view.can_next)],
    );
}

fn phase(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(WHICH_FULLER));
    if view.phase_offer {
        let (without, with, using) = (
            tr(WITHOUT_CORRECTION),
            tr(WITH_CORRECTION),
            tr(USE_CORRECTION),
        );
        page.words(&tr(WRONG_WAY_ROUND), 2.0);
        page.button_row(&[
            (without.as_str(), OcAction::PlayWithout, !view.playing),
            (with.as_str(), OcAction::PlayWith, !view.playing),
        ]);
        page.button_row(&[(using.as_str(), OcAction::UseCorrection, true)]);
    } else {
        sound_buttons(page, view, Some(OcAction::PlayPhase));
        let (first, second, none) = (tr(FIRST), tr(SECOND), tr(NO_DIFFERENCE));
        let answerable = view.phase_answerable && !view.playing;
        page.button_row(&[
            (first.as_str(), OcAction::Pick(Pick::First), answerable),
            (second.as_str(), OcAction::Pick(Pick::Second), answerable),
            (
                none.as_str(),
                OcAction::Pick(Pick::NoDifference),
                answerable,
            ),
        ]);
    }
    let (back, next) = (tr(BACK), tr(NEXT));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[(next.as_str(), OcAction::Next, view.can_next)],
    );
}

fn middle(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    if view.mono {
        page.heading(&tr(MOVE_SLIDER));
        page.words(&tr(ONE_SPEAKER), 2.0);
    } else if !view.sides_known {
        // Channels without names: no middle to find, levels only for those with a position.
        page.words(&tr(NO_SIDES), 2.0);
        sound_buttons(page, view, None);
        level_rows(page, view);
    } else {
        page.heading(&tr(MOVE_SLIDER));
        if view.speakers {
            page.words(&tr(PLACE_EQUALLY), 1.0);
        }
        sound_buttons(page, view, Some(OcAction::PlayFront));
        // The centre: the front pair's names at either end, the value under it.
        let row = page.row(layout::ROW);
        let front: Vec<&ChannelRow> = view.channels.iter().filter(|row| row.front).collect();
        let (left, right) = match front.as_slice() {
            [left, right, ..] => (left.label.as_str(), right.label.as_str()),
            _ => ("", ""),
        };
        let side = row.width() * 0.25;
        let painter = page.ui.painter();
        let colour = page.palette.color(FxColor::DefaultText);
        draw_truncated(
            painter,
            left,
            small_font(),
            colour,
            Rect::from_min_size(row.min, vec2(side, row.height())),
            Align2::LEFT_CENTER,
        );
        draw_truncated(
            painter,
            right,
            small_font(),
            colour,
            Rect::from_min_max(pos2(row.right() - side, row.top()), row.max),
            Align2::RIGHT_CENTER,
        );
        let track = Rect::from_min_max(
            pos2(row.left() + side, row.top()),
            pos2(row.right() - side, row.bottom()),
        );
        let centre = tr(MOVE_SLIDER);
        page.slider(
            track,
            &centre,
            view.centre_db,
            (-6.0, 6.0),
            &OcAction::Centre,
        );
        page.small_line(&centre_text(view.centre_db), FxColor::DefaultText, 16.0);
        level_rows(page, view);
    }
    let (back, next) = (tr(BACK), tr(NEXT));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[(next.as_str(), OcAction::Next, view.can_next)],
    );
}

/// Every channel but the front pair that has a position: a sound of its own and a level, cuts only.
fn level_rows(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    for (index, channel) in view.channels.iter().enumerate() {
        if channel.front || !channel.adjustable {
            continue;
        }
        let row = page.row(layout::BUTTON_HEIGHT);
        let button = Rect::from_min_size(row.min, vec2(row.width() * 0.35, row.height()));
        page.button(button, &channel.label, OcAction::Play(index), !view.playing);
        let track = Rect::from_min_max(
            pos2(button.right() + layout::GAP, row.top()),
            pos2(row.right() - 60.0, row.bottom()),
        );
        let level = move |db: f32| OcAction::Level(index, db);
        page.slider(
            track,
            &channel.label,
            channel.level_db,
            (channel.lowest_db, 0.0),
            &level,
        );
        draw_truncated(
            page.ui.painter(),
            &decibels(channel.level_db),
            small_font(),
            page.palette.color(FxColor::DefaultText),
            Rect::from_min_max(pos2(row.right() - 56.0, row.top()), row.max),
            Align2::RIGHT_CENTER,
        );
    }
}

fn done(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    let changed = view.saved.is_some();
    let heading = if changed {
        tr(CHECK_DONE)
    } else {
        tr(NOTHING_CHANGED)
    };
    page.heading(&heading);
    if let Some(saved) = &view.saved {
        page.words(saved, 2.0);
    }
    if let Some(ticked) = view.socket_tick {
        page.tick(&tr(NO_HEADPHONES_HERE), ticked, OcAction::SocketTick);
        page.words(&tr(SAME_FOR_HEADPHONES), 2.0);
    }
    let (back, cancel, save) = (tr(BACK), tr("Cancel"), tr("Save"));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[
            (cancel.as_str(), OcAction::Close, true),
            (save.as_str(), OcAction::Save, view.can_next),
        ],
    );
}

/// The headphone profile's page (K2): the three steps to a file while there is no profile; the
/// profile's name, its curve and "Hold to compare" once there is one.
fn profile(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    let shown = view.profile_page.clone().unwrap_or_default();
    page.heading(&tr(HEADPHONE_PROFILE));
    let (open, choose) = (tr(OPEN_AUTOEQ), tr(CHOOSE_FILE));
    let find = tr(OPEN_CATALOGUE);
    let to_catalogue = OcAction::Catalogue(CatalogueAction::Open);
    if shown.curve.is_empty() {
        page.words(&tr(PROFILE_INTRO), 2.0);
        // The short way first, on a row of its own; the steps to a file are the other one.
        if view.offers.catalogue {
            page.button_row(&[(find.as_str(), to_catalogue, true)]);
        }
        page.words(&tr(PROFILE_STEP_1), 3.0);
        page.words(&tr(PROFILE_STEP_2), 3.0);
        page.words(&tr(PROFILE_STEP_3), 1.0);
        page.button_row(&[
            (open.as_str(), OcAction::OpenAutoEq, true),
            (choose.as_str(), OcAction::ChooseFile, true),
        ]);
        page.words(&tr(DROP_OR_PASTE), 2.0);
        page.words(&tr(NOT_EVERY_MODEL), 2.0);
        let back = tr(BACK);
        page.footer(&[(back.as_str(), OcAction::Back, true)], &[]);
        return;
    }
    let name = if shown.name.is_empty() {
        tr(HEADPHONE_PROFILE)
    } else {
        shown.name.clone()
    };
    page.small_line(&name, FxColor::HighlightedText, 20.0);
    if shown.by.is_some() || shown.from_opra {
        made_by(page, &shown);
    }
    // The curve has what the rows around it leave, up to its usual height.
    let louder = shown.louder_db >= 0.5;
    let below = [
        (true, 36.0),
        (louder, 18.0),
        (shown.speakers_too, 36.0),
        (shown.note.is_some(), 36.0),
        (view.offers.catalogue, layout::BUTTON_HEIGHT),
        (true, layout::BUTTON_HEIGHT),
    ];
    let below: f32 = (below.iter().filter(|(drawn, _)| *drawn))
        .map(|(_, height)| height + layout::GAP)
        .sum();
    let room = page.buttons_top() - layout::MESSAGE_HEIGHT - page.y - below - layout::GAP;
    let rect = page.row(room.clamp(40.0, 120.0));
    curve(page, rect, &shown.curve);
    page.words(&tr(PROFILE_QUIETER), 2.0);
    // "About" a whole decibel: no decimal sign to get wrong in any language.
    if louder {
        let louder = format!("{:.0}", shown.louder_db.round());
        page.words(&tr_args(LOUDER_WITHOUT, &[&louder]), 1.0);
    }
    if shown.speakers_too {
        page.words(&tr(SPEAKERS_TOO), 2.0);
    }
    if let Some(note) = &shown.note {
        page.words(note, 2.0);
    }
    if view.offers.catalogue {
        page.button_row(&[
            (find.as_str(), to_catalogue, true),
            (choose.as_str(), OcAction::ChooseFile, true),
        ]);
    }
    // "Hold to compare": the profile rests, level-matched, for as long as it is held — by the
    // pointer, or by Space or Enter while it has the focus.
    let row = page.row(layout::BUTTON_HEIGHT);
    let hold = tr(HOLD_TO_COMPARE);
    let width = page.label_width(&hold).min(row.width());
    let rect = Rect::from_min_size(row.min, vec2(width, row.height()));
    let response = TextButton::new(&hold).show(page.ui, rect, page.palette, page.id.with("hold"));
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, shown.comparing, &hold));
    let held = is_held(page.ui, &response);
    if held != shown.comparing {
        page.response.push(OcAction::Compare(held));
    }
    let mut x = rect.right() + layout::GAP;
    let beside: &[(&String, OcAction)] = if view.offers.catalogue {
        &[(&open, OcAction::OpenAutoEq)]
    } else {
        &[
            (&choose, OcAction::ChooseFile),
            (&open, OcAction::OpenAutoEq),
        ]
    };
    for (label, action) in beside.iter().copied() {
        let width = page.label_width(label).min(row.right() - x);
        if width < layout::BUTTON_MIN / 2.0 {
            break;
        }
        let rect = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
        page.button(rect, label, action, true);
        x += width + layout::GAP;
    }
    let (remove, cancel, save) = (tr(REMOVE_PROFILE), tr("Cancel"), tr("Save"));
    let left: &[(&str, OcAction, bool)] = if shown.saved {
        &[(remove.as_str(), OcAction::RemoveProfile, true)]
    } else {
        &[]
    };
    page.footer(
        left,
        &[
            (cancel.as_str(), OcAction::Back, true),
            (save.as_str(), OcAction::SaveProfile, shown.changed),
        ],
    );
}

/// Who made the profile, in the larger font, and at the row's end the collection it is from: OPRA's
/// terms ask for both, the author the more prominent.
fn made_by(page: &mut Page<'_, '_>, shown: &ProfileView) {
    let row = page.row(22.0);
    let mut words = row;
    if shown.from_opra {
        let link = Rect::from_min_max(pos2(row.right() - 48.0, row.top()), row.max);
        catalogue::project_link(page, link, catalogue::OPRA, Align2::RIGHT_CENTER);
        words.max.x = link.left() - layout::GAP;
    }
    draw_truncated(
        page.ui.painter(),
        shown.by.as_deref().unwrap_or(""),
        normal_font(),
        page.palette.color(FxColor::HighlightedText),
        words,
        Align2::LEFT_CENTER,
    );
}

/// The profile's curve in `rect`: 20 Hz to 20 kHz on a logarithmic scale, ±12 dB, a line at 0 dB
/// and faint ones at 100 Hz, 1 kHz and 10 kHz.
/// The manual speaker delays page (K3, design §2.1).
fn delays(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    page.heading(&tr(TIMING_ROOM));
    page.words(&tr(DELAY_HINT), 2.0);
    if let Some(note) = &view.timing_blocked_note {
        page.words(note, 2.0);
    }
    let delay_label = tr(DELAY_MS_LABEL);
    if let Some(delays) = &view.delays_page {
        page.small_line(&delay_label, FxColor::DefaultText, 16.0);
        let reset = tr(RESET);
        let reset_width = page.label_width(&reset);
        for (index, row) in delays.rows.iter().enumerate() {
            let line = page.row(23.0);
            let label_rect = Rect::from_min_max(line.min, pos2(line.left() + 150.0, line.bottom()));
            draw_truncated(
                page.ui.painter(),
                &row.label,
                small_font(),
                page.palette.color(FxColor::DefaultText),
                label_rect,
                Align2::LEFT_CENTER,
            );
            let reset_rect = Rect::from_min_max(
                pos2(line.right() - reset_width, line.top()),
                pos2(line.right(), line.bottom()),
            );
            let cm_width = 84.0;
            let cm_rect = Rect::from_min_max(
                pos2(reset_rect.left() - layout::GAP - cm_width, line.top()),
                pos2(reset_rect.left() - layout::GAP, line.bottom()),
            );
            draw_truncated(
                page.ui.painter(),
                &format!("≈ {:.1} cm", row.ms * 34.3),
                small_font(),
                page.palette.color(FxColor::DefaultText),
                cm_rect,
                Align2::RIGHT_CENTER,
            );
            let field_rect = Rect::from_min_max(
                pos2(label_rect.right() + 4.0, line.top()),
                pos2(cm_rect.left() - layout::GAP, line.bottom()),
            );
            let mut ms = row.ms;
            let accessible = format!("{}: {}", row.label, delay_label);
            let response = if view.timing_editable {
                // No `.range` clamp here: an out-of-range typed value is emitted as typed and
                // the state machine rejects it, keeping the last valid delay instead of
                // clamping to 0 or 20 ms. `.update_while_editing(false)` commits on Enter or
                // focus loss, when parsing has produced the value. A per-row id keeps all eight
                // fields distinct in egui and AccessKit.
                page.ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .id_salt(("delay_ms", index))
                            .max_rect(field_rect)
                            .layout(egui::Layout::centered_and_justified(
                                egui::Direction::TopDown,
                            )),
                        |ui| {
                            ui.add(
                                egui::DragValue::new(&mut ms)
                                    .speed(0.01)
                                    .fixed_decimals(2)
                                    .update_while_editing(false)
                                    .suffix(" ms"),
                            )
                        },
                    )
                    .inner
            } else {
                page.ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .id_salt(("delay_ms", index))
                            .max_rect(field_rect)
                            .layout(egui::Layout::centered_and_justified(
                                egui::Direction::TopDown,
                            )),
                        |ui| {
                            ui.add_enabled(
                                false,
                                egui::DragValue::new(&mut ms)
                                    .range(0.0..=20.0)
                                    .speed(0.01)
                                    .fixed_decimals(2)
                                    .suffix(" ms"),
                            )
                        },
                    )
                    .inner
            };
            response.widget_info(|| {
                WidgetInfo::labeled(Role::TextInput, view.timing_editable, &accessible)
            });
            if view.timing_editable && response.changed() {
                page.response.push(OcAction::Delay(index, ms));
            }
            page.button(
                reset_rect,
                &reset,
                OcAction::ResetDelay(index),
                view.timing_editable,
            );
        }
        let note = tr_args(DELAY_NOTE, &[&format!("{:.2}", delays.added_ms)]);
        page.words(&note, 2.0);
    }
    let (back, next) = (tr(BACK), tr(NEXT));
    page.footer(
        &[(back.as_str(), OcAction::Back, true)],
        &[(next.as_str(), OcAction::Next, view.timing_editable)],
    );
}

/// The microphone measurement page (K5, design §2.2).
fn measure(page: &mut Page<'_, '_>, view: &OutputCalibrationView) {
    let Some(measure) = &view.measure_page else {
        return;
    };
    match measure.stage {
        MeasureStage::Setup => {
            page.heading(&tr(MEASURE_MIC));
            page.words(&tr(PAUSE_OTHER), 1.0);
            if measure.mics.is_empty() || measure.no_mic {
                page.words(&tr(REFUSAL_NO_CAPTURE), 2.0);
            } else {
                page.small_line(&tr(MICROPHONE), FxColor::HighlightedText, 16.0);
                let selected_index = measure.mics.iter().position(|row| row.selected);
                let selected_label = selected_index
                    .map(|index| measure.mics[index].label.as_str())
                    .unwrap_or("");
                let row = page.row(24.0);
                let combo_id = page.id.with("measure_mic");
                let mut picked = selected_index;
                let response = page
                    .ui
                    .scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
                        ui.add_enabled_ui(!measure.playing, |ui| {
                            egui::ComboBox::from_id_salt(combo_id)
                                .width(row.width())
                                .selected_text(selected_label)
                                .show_ui(ui, |ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(220.0)
                                        .show(ui, |ui| {
                                            for (index, mic) in measure.mics.iter().enumerate() {
                                                if ui
                                                    .selectable_value(
                                                        &mut picked,
                                                        Some(index),
                                                        &mic.label,
                                                    )
                                                    .clicked()
                                                {
                                                    picked = Some(index);
                                                }
                                            }
                                        });
                                });
                        });
                    });
                let mic_name = format!("{}: {}", tr(MICROPHONE), selected_label);
                response.response.widget_info(|| {
                    WidgetInfo::labeled(Role::ComboBox, !measure.playing, &mic_name)
                });
                if let Some(index) = picked.filter(|index| Some(*index) != selected_index) {
                    page.response.push(OcAction::PickMic(index));
                }
            }
            page.words(&tr(MEASURE_INTRO), 2.0);
            let (mic_file, subwoofer) = (tr(OPEN_MIC_FILE), tr(OPEN_SUBWOOFER));
            let mut opens = Vec::new();
            if view.offers.mic_file {
                let action = OcAction::MicFile(MicFileAction::Open);
                opens.push((mic_file.as_str(), action, !measure.playing));
            }
            if view.offers.subwoofer {
                let action = OcAction::Subwoofer(SubwooferAction::Open);
                opens.push((subwoofer.as_str(), action, !measure.playing));
            }
            if !opens.is_empty() {
                page.button_row(&opens);
            }
            let (back, measure_label) = (tr(BACK), tr(MEASURE));
            page.footer(
                &[(back.as_str(), OcAction::Back, true)],
                &[(
                    measure_label.as_str(),
                    OcAction::MeasureStart,
                    measure.can_measure && !measure.playing,
                )],
            );
        }
        MeasureStage::Timing => {
            page.heading(&tr(TIMING_ROOM));
            for row in &measure.timing_rows {
                page.small_line(
                    &format!(
                        "{}  {}  {}  {}",
                        row.label, row.level, row.delay, row.quality
                    ),
                    FxColor::DefaultText,
                    18.0,
                );
            }
            if let Some(note) = &measure.timing_note {
                page.words(note, 2.0);
            }
            if measure.playing || measure.can_louder {
                let (stop, louder) = (tr(STOP), tr(LOUDER));
                page.button_row(&[
                    (stop.as_str(), OcAction::Stop, measure.playing),
                    (
                        louder.as_str(),
                        OcAction::Louder,
                        measure.can_louder && !measure.playing,
                    ),
                ]);
            }
            let (back, again, next) = (tr(BACK), tr(MEASURE_AGAIN), tr(NEXT));
            page.footer(
                &[
                    (back.as_str(), OcAction::Back, true),
                    (
                        again.as_str(),
                        OcAction::MeasureAgain,
                        measure.can_again && !measure.playing,
                    ),
                ],
                &[(
                    next.as_str(),
                    OcAction::Next,
                    measure.timing_can_next && !measure.playing,
                )],
            );
        }
        MeasureStage::Bass => {
            page.heading(&tr(BASS_HEADING));
            if !measure.bass_done {
                page.words(&tr(BASS_INTRO), 2.0);
                let measure_label = tr(MEASURE);
                let repeat_label = tr(REPEAT);
                for (index, place) in measure.places.iter().enumerate() {
                    let row = page.row(24.0);
                    draw_truncated(
                        page.ui.painter(),
                        &place.label,
                        small_font(),
                        page.palette.color(FxColor::DefaultText),
                        row,
                        Align2::LEFT_CENTER,
                    );
                    let label = if place.done {
                        repeat_label.as_str()
                    } else {
                        measure_label.as_str()
                    };
                    let width = page.label_width(label);
                    let rect = Rect::from_min_max(
                        pos2(row.right() - width, row.top()),
                        pos2(row.right(), row.bottom()),
                    );
                    page.button(
                        rect,
                        label,
                        OcAction::MeasurePlace(index),
                        !measure.playing && !place.active,
                    );
                }
                if measure.playing || measure.can_louder {
                    let (stop, louder) = (tr(STOP), tr(LOUDER));
                    page.button_row(&[
                        (stop.as_str(), OcAction::Stop, measure.playing),
                        (
                            louder.as_str(),
                            OcAction::Louder,
                            measure.can_louder && !measure.playing,
                        ),
                    ]);
                }
            } else {
                // After all five places, any single place can still be measured again on the
                // result screen (design §2.2: Repeat for one place); the cuts are recomputed
                // once the new result arrives.
                let repeat = tr(REPEAT);
                let row = page.row(24.0);
                let label_width = page.label_width(&repeat).min(row.width() / 3.0);
                let label_rect =
                    Rect::from_min_max(row.min, pos2(row.left() + label_width, row.bottom()));
                draw_truncated(
                    page.ui.painter(),
                    &repeat,
                    small_font(),
                    page.palette.color(FxColor::DefaultText),
                    label_rect,
                    Align2::LEFT_CENTER,
                );
                let start = row.left() + label_width + layout::GAP;
                let room = (row.right() - start).max(0.0);
                let gap = 4.0;
                let width = ((room - gap * 4.0) / 5.0).max(1.0);
                for (index, place) in measure.places.iter().enumerate() {
                    let rect = Rect::from_min_max(
                        pos2(start + index as f32 * (width + gap), row.top()),
                        pos2(start + index as f32 * (width + gap) + width, row.bottom()),
                    );
                    let visible = format!("{}", index + 1);
                    let name = format!("{} {}", repeat, place.label);
                    page.button_named(
                        rect,
                        &visible,
                        &name,
                        OcAction::MeasurePlace(index),
                        !measure.playing,
                    );
                }
                if measure.playing || measure.can_louder {
                    let (stop, louder) = (tr(STOP), tr(LOUDER));
                    page.button_row(&[
                        (stop.as_str(), OcAction::Stop, measure.playing),
                        (
                            louder.as_str(),
                            OcAction::Louder,
                            measure.can_louder && !measure.playing,
                        ),
                    ]);
                }
                for note in &measure.bass_notes {
                    page.words(note, 2.0);
                }
                for cut in &measure.bass_cuts {
                    page.small_line(cut, FxColor::DefaultText, 16.0);
                }
                let top = page.y;
                let bottom = page.buttons_top() - layout::MESSAGE_HEIGHT - layout::GAP;
                if bottom - top > 20.0 && !measure.curve_before.is_empty() {
                    let rect = Rect::from_min_max(
                        pos2(page.content.left() + layout::MARGIN, top),
                        pos2(page.content.right() - layout::MARGIN, bottom),
                    );
                    curve_pair(
                        page.ui,
                        rect,
                        page.palette,
                        &measure.curve_before,
                        &measure.curve_after,
                    );
                    page.y = bottom;
                }
            }
            let (back, next) = (tr(BACK), tr(NEXT));
            page.footer(
                &[(back.as_str(), OcAction::Back, true)],
                &[(
                    next.as_str(),
                    OcAction::Next,
                    measure.bass_can_next && !measure.playing,
                )],
            );
        }
    }
}

/// Two curves in one box (before: dim, after: highlighted), Hz on a logarithmic x from 20 to 300.
/// Whether the button of `response` is held down: by the pointer, for as long as that lasts, or by
/// Space or Enter while it has the focus. Drags are sensed as well as clicks: egui lets go of a press
/// that can no longer become a click, after 0.8 s or a few points of movement.
fn is_held(ui: &Ui, response: &Response) -> bool {
    response.interact(Sense::drag()).is_pointer_button_down_on()
        || response.has_focus() && ui.input(|i| i.key_down(Key::Space) || i.key_down(Key::Enter))
}

fn curve_pair(
    ui: &mut Ui,
    rect: Rect,
    palette: Palette,
    before: &[(f32, f32)],
    after: &[(f32, f32)],
) {
    let mut low = f32::INFINITY;
    let mut high = f32::NEG_INFINITY;
    for &(hz, db) in before.iter().chain(after) {
        if hz > 0.0 && hz.is_finite() && db.is_finite() {
            low = low.min(db);
            high = high.max(db);
        }
    }
    if !low.is_finite() {
        return;
    }
    if high - low < 12.0 {
        let middle = 0.5 * (high + low);
        low = middle - 6.0;
        high = middle + 6.0;
    }
    let map = |points: &[(f32, f32)]| -> Vec<egui::Pos2> {
        points
            .iter()
            .filter(|(hz, db)| *hz > 0.0 && hz.is_finite() && db.is_finite())
            .map(|&(hz, db)| {
                let x = (hz.clamp(20.0, 300.0) / 20.0).log10() / (300.0_f32 / 20.0).log10();
                let y = (db - low) / (high - low);
                pos2(
                    rect.left() + x.clamp(0.0, 1.0) * rect.width(),
                    rect.bottom() - y.clamp(0.0, 1.0) * rect.height(),
                )
            })
            .collect()
    };
    let before_points = map(before);
    let after_points = map(after);
    let painter = ui.painter();
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, palette.color(FxColor::DefaultText).gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    if before_points.len() >= 2 {
        painter.add(egui::Shape::line(
            before_points,
            Stroke::new(1.0, palette.color(FxColor::DefaultText).gamma_multiply(0.7)),
        ));
    }
    if after_points.len() >= 2 {
        painter.add(egui::Shape::line(
            after_points,
            Stroke::new(2.0, palette.color(FxColor::HighlightedText)),
        ));
    }
}

fn curve(page: &mut Page<'_, '_>, rect: Rect, points: &[(f32, f32)]) {
    const LOWEST_HZ: f32 = 20.0;
    const HIGHEST_HZ: f32 = 20_000.0;
    const RANGE_DB: f32 = 12.0;
    let colour = page.palette.color(FxColor::HighlightedText);
    let painter = page.ui.painter();
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, colour.gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    let span = (HIGHEST_HZ / LOWEST_HZ).log10();
    let to_x = |hz: f32| {
        let share = ((hz.max(LOWEST_HZ) / LOWEST_HZ).log10() / span).clamp(0.0, 1.0);
        rect.left() + share * rect.width()
    };
    let to_y = |db: f32| {
        let share = 0.5 - db.clamp(-RANGE_DB, RANGE_DB) / (2.0 * RANGE_DB);
        rect.top() + 4.0 + share * (rect.height() - 8.0)
    };
    for hz in [100.0, 1_000.0, 10_000.0] {
        let x = to_x(hz);
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.0, colour.gamma_multiply(0.15)),
        );
    }
    painter.line_segment(
        [pos2(rect.left(), to_y(0.0)), pos2(rect.right(), to_y(0.0))],
        Stroke::new(1.0, colour.gamma_multiply(0.4)),
    );
    let line: Vec<_> = points
        .iter()
        .filter(|(hz, db)| hz.is_finite() && db.is_finite())
        .map(|&(hz, db)| pos2(to_x(hz), to_y(db)))
        .collect();
    if line.len() > 1 {
        painter.line(line, Stroke::new(2.0, colour));
    }
}

/// "−1.5 dB", with a true minus sign; 0 without one.
#[must_use]
pub fn decibels(db: f32) -> String {
    let db = (db * 2.0).round() / 2.0;
    if db == 0.0 {
        "0 dB".to_owned()
    } else if db < 0.0 {
        format!("\u{2212}{} dB", trim(-db))
    } else {
        format!("+{} dB", trim(db))
    }
}

fn trim(db: f32) -> String {
    if db.fract() == 0.0 {
        format!("{db:.0}")
    } else {
        format!("{db:.1}")
    }
}

/// What the centre slider says: which side is lowered, the arrow towards it, and by how much. The
/// knob moves the other way, towards where the sound goes.
fn centre_text(centre_db: f32) -> String {
    match centre_db {
        db if db < 0.0 => format!("{} \u{2192}", decibels(db)),
        db if db > 0.0 => format!("\u{2190} {}", decibels(-db)),
        _ => decibels(0.0),
    }
}

/// A channel's label: its position's name, or "Channel n" (1-based) for one without.
#[must_use]
pub fn channel_label(key: Option<&str>, index: usize) -> String {
    key.and_then(position_label)
        .unwrap_or_else(|| tr_args(CHANNEL_N, &[&(index + 1).to_string()]))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn levels_read_in_half_decibels_with_a_true_minus() {
        assert_eq!(decibels(0.0), "0 dB");
        assert_eq!(decibels(-1.5), "\u{2212}1.5 dB");
        assert_eq!(decibels(-6.0), "\u{2212}6 dB");
        assert_eq!(decibels(-0.26), "\u{2212}0.5 dB");
        // The knob left of the middle: the right side is lowered.
        assert_eq!(centre_text(-2.0), "\u{2212}2 dB \u{2192}");
        assert_eq!(centre_text(1.0), "\u{2190} \u{2212}1 dB");
    }

    #[test]
    fn every_position_has_a_name_and_others_are_numbered() {
        for key in [
            "MONO", "FL", "FR", "FC", "LFE", "SL", "SR", "RL", "RR", "RC", "FLC", "FRC", "TC",
        ] {
            assert!(position_label(key).is_some(), "{key}");
        }
        assert_eq!(channel_label(None, 2), "Channel 3");
        assert_eq!(channel_label(Some("FL"), 0), "Front left");
    }

    pub(in crate::dialogs) fn sample(page: OcPage) -> OutputCalibrationView {
        let names = ["FL", "FR", "FC", "LFE", "SL", "SR", "RL", "RR"];
        OutputCalibrationView {
            device: "Speakers (Realtek(R) Audio)".to_owned(),
            page,
            saved: Some("Channel check".to_owned()),
            saved_off: false,
            channel_check: Some(true),
            profile: Some(false),
            others: vec!["Headphones (USB)".to_owned(), "HDMI".to_owned()],
            notes: vec![ORIGINAL_SOUND.to_owned()],
            suggested: Some(Listener::Headphones),
            channels: names
                .iter()
                .enumerate()
                .map(|(index, key)| ChannelRow {
                    label: channel_label(Some(key), index),
                    heard: (index < 2).then_some(Heard::Left),
                    level_db: -1.5,
                    lowest_db: if index < 2 { -6.0 } else { -12.0 },
                    front: index < 2,
                    adjustable: true,
                })
                .collect(),
            current: Some(1),
            playing: false,
            can_louder: true,
            answerable: true,
            message: Some(DO_NOT_MATCH.to_owned()),
            offer_swap: true,
            phase_answerable: true,
            phase_offer: page == OcPage::Phase,
            centre_db: -2.0,
            mono: false,
            sides_known: true,
            socket_shared: true,
            speakers: true,
            socket_tick: Some(false),
            can_next: true,
            measure_open: true,
            timing_room: true,
            timing_only_headphones: false,
            timing_editable: true,
            timing_blocked_note: None,
            delay_switch: Some(true),
            room_switch: Some(true),
            delays_page: (page == OcPage::Delays).then(|| DelayView {
                rows: vec![
                    DelayRow {
                        label: "Front left".to_owned(),
                        ms: 1.25,
                    },
                    DelayRow {
                        label: "Front right".to_owned(),
                        ms: 0.0,
                    },
                ],
                added_ms: 1.25,
            }),
            measure_page: (page == OcPage::Measure).then(|| MeasureView {
                stage: MeasureStage::Setup,
                mics: vec![
                    MicRow {
                        label: "Microphone (USB)".to_owned(),
                        selected: true,
                    },
                    MicRow {
                        label: "Microphone Array".to_owned(),
                        selected: false,
                    },
                ],
                playing: false,
                can_louder: true,
                can_measure: true,
                can_again: true,
                no_mic: false,
                timing_rows: vec![TimingRow {
                    label: "Front left".to_owned(),
                    level: "0.0 dB".to_owned(),
                    delay: "0.00 ms".to_owned(),
                    quality: "SNR 40 dB".to_owned(),
                }],
                timing_note: None,
                timing_can_next: true,
                places: (1..=5)
                    .map(|index| PlaceRow {
                        label: format!("Place {index}"),
                        done: false,
                        active: false,
                    })
                    .collect(),
                bass_done: false,
                bass_notes: Vec::new(),
                bass_cuts: Vec::new(),
                curve_before: Vec::new(),
                curve_after: Vec::new(),
                bass_can_next: false,
            }),
            profile_page: (page == OcPage::Profile).then(|| ProfileView {
                name: "Made-up Headphones".to_owned(),
                by: Some("By Somebody".to_owned()),
                from_opra: true,
                curve: (0..200)
                    .map(|point| {
                        let hz = 20.0 * 1000.0_f32.powf(point as f32 / 199.0);
                        (hz, -6.0 + 4.0 * (hz / 100.0).ln().sin())
                    })
                    .collect(),
                louder_db: 5.4,
                comparing: false,
                saved: true,
                changed: true,
                speakers_too: true,
                note: Some(ORIGINAL_SOUND.to_owned()),
            }),
            offers: Offers {
                hearing: true,
                mic_file: true,
                catalogue: true,
                subwoofer: true,
                tuning: true,
            },
            hearing_switch: Some(true),
            response_switch: Some(true),
            sweep_switch: Some(true),
            tone_switch: Some(false),
            hearing_page: None,
            mic_file_page: None,
            catalogue_page: None,
            subwoofer_page: None,
            sweep_page: None,
            tone_page: None,
        }
    }

    const PAGES: [OcPage; 15] = [
        OcPage::Start,
        OcPage::Listening,
        OcPage::Sides,
        OcPage::Phase,
        OcPage::Middle,
        OcPage::Done,
        OcPage::Profile,
        OcPage::Delays,
        OcPage::Measure,
        OcPage::Hearing,
        OcPage::MicFile,
        OcPage::Catalogue,
        OcPage::Subwoofer,
        OcPage::Sweep,
        OcPage::Tone,
    ];

    #[test]
    fn the_profile_page_draws_its_steps_without_a_profile_and_reports_compare() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        let ctx = super::super::tests::test_context();
        let mut assets = AssetCache::new();
        let mut view = sample(OcPage::Profile);
        view.profile_page = Some(ProfileView::default());
        view.message = Some(LINE_NOT_SUPPORTED.to_owned());
        super::super::tests::frame(&ctx, |ui| {
            let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
            let response = OutputCalibrationDialog::new(&view).show(
                ui,
                outer,
                Palette::new(ThemeMode::Dark),
                &mut assets,
                "test",
            );
            assert!(response.actions.is_empty());
        });
        // "Hold to compare" shown as held while nothing holds it: it is let go.
        let mut view = sample(OcPage::Profile);
        if let Some(profile) = view.profile_page.as_mut() {
            profile.comparing = true;
        }
        let mut actions = Vec::new();
        super::super::tests::frame(&ctx, |ui| {
            let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
            actions = OutputCalibrationDialog::new(&view)
                .show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Light),
                    &mut assets,
                    "test",
                )
                .actions;
        });
        assert_eq!(actions, [OcAction::Compare(false)]);
    }

    #[test]
    fn every_page_draws_with_eight_channels_in_both_palettes_and_escape_is_reported() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        let ctx = super::super::tests::test_context();
        let mut assets = AssetCache::new();
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            for page in PAGES {
                let view = sample(page);
                super::super::tests::frame(&ctx, |ui| {
                    let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
                    let response = OutputCalibrationDialog::new(&view).show(
                        ui,
                        outer,
                        Palette::new(mode),
                        &mut assets,
                        "test",
                    );
                    assert!(response.actions.is_empty(), "{page:?}");
                });
            }
        }
        let view = sample(OcPage::Sides);
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut actions = Vec::new();
        ctx.run_ui(input, |ui| {
            let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
            actions = OutputCalibrationDialog::new(&view)
                .show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Dark),
                    &mut assets,
                    "test",
                )
                .actions;
        })
        .drop_without_applying_deltas();
        assert_eq!(actions, [OcAction::Escape]);
    }

    #[test]
    fn escape_in_a_field_or_an_open_list_leaves_the_window_open() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        use egui::{Event, Modifiers, PointerButton};
        let escape = || Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for page in [OcPage::Delays, OcPage::Measure] {
            let view = sample(page);
            let ctx = super::super::tests::test_context();
            let mut assets = AssetCache::new();
            let mut frame = |events: Vec<Event>| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, view.window_size())),
                    events,
                    ..Default::default()
                };
                let mut actions = Vec::new();
                let mut output = ctx.run_ui(input, |ui| {
                    let outer = Rect::from_min_size(egui::Pos2::ZERO, view.window_size());
                    actions = OutputCalibrationDialog::new(&view)
                        .show(
                            ui,
                            outer,
                            Palette::new(ThemeMode::Dark),
                            &mut assets,
                            "test",
                        )
                        .actions;
                });
                let texts: Vec<(String, Rect)> = std::mem::take(&mut output.shapes)
                    .into_iter()
                    .filter_map(|clipped| match clipped.shape {
                        egui::Shape::Text(text) => Some((
                            text.galley.text().to_owned(),
                            text.galley.rect.translate(text.pos.to_vec2()),
                        )),
                        _ => None,
                    })
                    .collect();
                output.drop_without_applying_deltas();
                (actions, texts)
            };
            frame(vec![]);
            let (_, texts) = frame(vec![]);
            let wanted = if page == OcPage::Delays {
                "1.25"
            } else {
                "Microphone (USB)"
            };
            let pos = texts
                .iter()
                .find(|(text, _)| text == wanted)
                .unwrap_or_else(|| panic!("{wanted} in {texts:?}"))
                .1
                .center();
            let press = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos)]);
            frame(vec![press(true)]);
            frame(vec![press(false)]);
            frame(vec![]);
            assert!(
                ctx.text_edit_focused() || egui::Popup::is_any_open(&ctx),
                "{page:?}: the control took the click"
            );
            let (actions, _) = frame(vec![escape()]);
            assert!(
                !actions.contains(&OcAction::Escape),
                "{page:?}: {actions:?}"
            );
            frame(vec![]);
            assert!(!ctx.text_edit_focused() && !egui::Popup::is_any_open(&ctx));
            // With the control let go of, Escape is the window's again.
            let (actions, _) = frame(vec![escape()]);
            assert_eq!(actions, [OcAction::Escape], "{page:?}");
        }
    }

    /// The delay page with eight channels, and the measurement page in its timing, bass and
    /// bass-result stages with the most rows they can have (including the result screen's Stop
    /// and Louder row), fit the window in both palettes without running into the message area.
    #[test]
    fn delay_and_measurement_stages_fit_eight_channels_and_six_cuts() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        let ctx = super::super::tests::test_context();
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let mut assets = AssetCache::new();
            let draw = |view: &OutputCalibrationView, assets: &mut AssetCache| {
                super::super::tests::frame(&ctx, |ui| {
                    let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
                    let response = OutputCalibrationDialog::new(view).show(
                        ui,
                        outer,
                        Palette::new(mode),
                        assets,
                        "test",
                    );
                    assert!(response.actions.is_empty());
                });
            };
            let mut delays = sample(OcPage::Delays);
            delays.delays_page = Some(DelayView {
                rows: (0..8)
                    .map(|index| DelayRow {
                        label: format!("Speaker {index}"),
                        ms: index as f32,
                    })
                    .collect(),
                added_ms: 7.0,
            });
            draw(&delays, &mut assets);
            let mut timing = sample(OcPage::Measure);
            timing.measure_page = Some(MeasureView {
                stage: MeasureStage::Timing,
                mics: Vec::new(),
                playing: false,
                can_louder: true,
                can_measure: false,
                can_again: true,
                no_mic: false,
                timing_rows: (0..8)
                    .map(|index| TimingRow {
                        label: format!("Speaker {index}"),
                        level: "\u{2212}3.0 dB".to_owned(),
                        delay: "1.20 ms ≈ 41.2 cm".to_owned(),
                        quality: "SNR 40 dB".to_owned(),
                    })
                    .collect(),
                timing_note: Some(CAPPED_TRIM.to_owned()),
                timing_can_next: true,
                places: Vec::new(),
                bass_done: false,
                bass_notes: Vec::new(),
                bass_cuts: Vec::new(),
                curve_before: Vec::new(),
                curve_after: Vec::new(),
                bass_can_next: false,
            });
            draw(&timing, &mut assets);
            let mut bass = sample(OcPage::Measure);
            bass.measure_page = Some(MeasureView {
                stage: MeasureStage::Bass,
                mics: Vec::new(),
                playing: false,
                can_louder: true,
                can_measure: false,
                can_again: false,
                no_mic: false,
                timing_rows: Vec::new(),
                timing_note: None,
                timing_can_next: false,
                places: (1..=5)
                    .map(|index| PlaceRow {
                        label: format!("Place {index}"),
                        done: index % 2 == 0,
                        active: false,
                    })
                    .collect(),
                bass_done: false,
                bass_notes: Vec::new(),
                bass_cuts: Vec::new(),
                curve_before: Vec::new(),
                curve_after: Vec::new(),
                bass_can_next: false,
            });
            draw(&bass, &mut assets);
            let mut result = bass.clone();
            if let Some(measure) = result.measure_page.as_mut() {
                measure.bass_done = true;
                measure.bass_notes = vec![ONLY_PEAKS.to_owned()];
                measure.bass_cuts = (0..6)
                    .map(|index| format!("{} Hz: cut 4.5 dB, Q 4.0", 40 + index * 20))
                    .collect();
                measure.curve_before = vec![(20.0, -6.0), (60.0, 0.0), (300.0, -8.0)];
                measure.curve_after = vec![(20.0, -6.0), (60.0, -4.5), (300.0, -9.0)];
                measure.bass_can_next = true;
                measure.can_louder = true;
            }
            draw(&result, &mut assets);
            let mut busy = result.clone();
            if let Some(measure) = busy.measure_page.as_mut() {
                measure.playing = true;
                measure.can_louder = false;
                measure.bass_can_next = false;
            }
            draw(&busy, &mut assets);
        }
    }

    /// The start page of an entry whose switches are both off offers to remove it, and the middle
    /// page of channels without names draws without a centre slider and with no slider for a
    /// channel without a position.
    #[test]
    fn an_entry_switched_off_can_be_removed_and_unnamed_channels_get_no_centre() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        let ctx = super::super::tests::test_context();
        let mut assets = AssetCache::new();
        let draw = |view: &OutputCalibrationView, assets: &mut AssetCache| {
            super::super::tests::frame(&ctx, |ui| {
                let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
                let response = OutputCalibrationDialog::new(view).show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Dark),
                    assets,
                    "test",
                );
                assert!(response.actions.is_empty());
            });
        };
        let mut start = sample(OcPage::Start);
        start.saved = None;
        start.saved_off = true;
        draw(&start, &mut assets);
        let mut middle = sample(OcPage::Middle);
        middle.sides_known = false;
        for row in &mut middle.channels {
            row.front = false;
            row.adjustable = false;
        }
        draw(&middle, &mut assets);
    }

    /// The start page with every part saved, two notes and either way of saying that they are off
    /// keeps above its message (drawing it checks that), with the timing block's line or without;
    /// and its switches and buttons of the tuning by ear say what they are.
    #[test]
    fn the_start_page_has_room_for_every_part_and_leads_to_the_tuning_by_ear() {
        use super::testing::click;
        let full = sample(OcPage::Start);
        for (label, action) in [
            (OPEN_SWEEP, OcAction::Sweep(SweepAction::Open)),
            (OPEN_TONE, OcAction::Tone(ToneAction::Open)),
            (SWEEP, OcAction::Sweep(SweepAction::On(false))),
            (TONAL_BALANCE, OcAction::Tone(ToneAction::On(true))),
            (OPEN_HEARING, OcAction::Hearing(HearingAction::Open)),
            (SWITCH_ROOM, OcAction::RoomOn(false)),
        ] {
            assert_eq!(click(&full, label), [action], "{label}");
        }
        let mut crowded = full.clone();
        crowded.notes.push(ORIGINAL_SOUND.to_owned());
        click(&crowded, OPEN_TONE);
        crowded.notes.pop();
        crowded.saved = None;
        crowded.saved_off = true;
        click(&crowded, OPEN_TONE);
        // One of the two alone, and neither offered.
        let mut one = full.clone();
        one.sweep_switch = None;
        assert_eq!(
            click(&one, TONAL_BALANCE),
            [OcAction::Tone(ToneAction::On(true))]
        );
        one.offers.tuning = false;
        click(&one, OPEN_PROFILE);
        one.tone_switch = None;
        one.offers.tuning = false;
        let ctx = super::super::tests::test_context();
        let (_, texts) = by_ear::testing::frame(&ctx, &one, Vec::new());
        let named = |label: &str| texts.iter().any(|(text, _)| text == label);
        assert!(!named(OPEN_SWEEP) && !named(OPEN_TONE) && !named(SWEEP));
    }

    /// Every language's words of the window stay in the room the pages give them: a heading or a
    /// tick on one line, a note over the lines it is given (a longer one is clipped, never
    /// painted over what is below), a message over two, each row of buttons in the row, and a
    /// channel's name on its button without being squeezed below the smallest size a label is
    /// set at.
    #[test]
    fn every_language_fits_the_words_of_the_window_in_the_room_the_pages_give_them() {
        use crossfx_core::i18n::{Catalogue, LANGUAGES};
        let ctx = super::super::tests::test_context();
        let across = layout::CONTENT_SIZE.x - 2.0 * layout::MARGIN;
        let mut problems = Vec::new();
        super::super::tests::frame(&ctx, |ui| {
            let painter = ui.painter();
            let rows = |text: &str, font: egui::FontId, width: f32| {
                painter
                    .layout(text.to_owned(), font, egui::Color32::PLACEHOLDER, width)
                    .rows
                    .len()
            };
            let one_line = |text: &str, font: egui::FontId| {
                painter
                    .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
                    .size()
                    .x
            };
            for language in &LANGUAGES {
                let table = Catalogue::for_language(language);
                let say = |key: &str| table.get(key).unwrap_or(key).to_owned();
                let code = language.code;
                // A heading and a tick: one line.
                for key in [
                    TITLE,
                    LISTENING_WITH,
                    WHERE_HEARD,
                    WHICH_FULLER,
                    MOVE_SLIDER,
                    CHECK_DONE,
                    NOTHING_CHANGED,
                    HEADPHONE_PROFILE,
                    CHANNEL_CHECK,
                    NO_HEADPHONES_HERE,
                    TIMING_ROOM,
                    BASS_HEADING,
                    SWITCH_DELAY,
                    SWITCH_ROOM,
                    MEASURE_MIC,
                    SWEEP,
                    TONAL_BALANCE,
                    sweep::SWEEP_NOISE,
                    sweep::SWEEP_LOOP,
                ] {
                    let text = say(key);
                    if one_line(&text, normal_font()) > across - 30.0 {
                        problems.push(format!("{code}: {key:?} is wider than its line"));
                    }
                }
                // A note over the lines the page gives it.
                let polarity = say(POLARITY_CORRECTED).replace("%s", &say("Front right"));
                let summary = format!(
                    "{}; {polarity}; {}: \u{2212}1.5 dB",
                    say(SIDES_SWAPPED),
                    say("Front left")
                );
                let notes: [(&str, String, usize); 33] = [
                    (NOTHING_SAVED, say(NOTHING_SAVED), 1),
                    (SAVED_OFF, say(SAVED_OFF), 2),
                    (NO_SIDES, say(NO_SIDES), 2),
                    (POLARITY_CORRECTED, summary, 2),
                    (PAUSE_OTHER, say(PAUSE_OTHER), 1),
                    (PLACE_EQUALLY, say(PLACE_EQUALLY), 1),
                    (PROFILE_STEP_3, say(PROFILE_STEP_3), 1),
                    (LOUDER_WITHOUT, say(LOUDER_WITHOUT).replace("%s", "12"), 1),
                    (BALANCE_OFF_CENTRE, say(BALANCE_OFF_CENTRE), 2),
                    (
                        PROCESSED_BY,
                        say(PROCESSED_BY).replace("%s", "Realtek Audio Console"),
                        2,
                    ),
                    (ORIGINAL_SOUND, say(ORIGINAL_SOUND), 2),
                    (POWER_OFF, say(POWER_OFF), 2),
                    (REFUSAL_OUTPUT_BUSY, say(REFUSAL_OUTPUT_BUSY), 2),
                    (WRONG_WAY_ROUND, say(WRONG_WAY_ROUND), 2),
                    (ONE_SPEAKER, say(ONE_SPEAKER), 2),
                    (SAME_FOR_HEADPHONES, say(SAME_FOR_HEADPHONES), 2),
                    (PROFILE_INTRO, say(PROFILE_INTRO), 2),
                    (DROP_OR_PASTE, say(DROP_OR_PASTE), 2),
                    (NOT_EVERY_MODEL, say(NOT_EVERY_MODEL), 2),
                    (PROFILE_QUIETER, say(PROFILE_QUIETER), 2),
                    (SPEAKERS_TOO, say(SPEAKERS_TOO), 2),
                    (PROFILE_STEP_1, say(PROFILE_STEP_1), 3),
                    (PROFILE_STEP_2, say(PROFILE_STEP_2), 3),
                    (NO_DELAYS_HEADPHONES, say(NO_DELAYS_HEADPHONES), 1),
                    (DELAY_HINT, say(DELAY_HINT), 2),
                    (DELAY_NOTE, say(DELAY_NOTE).replace("%s", "1.25"), 2),
                    (MEASURE_INTRO, say(MEASURE_INTRO), 2),
                    (BASS_INTRO, say(BASS_INTRO), 2),
                    (NO_BOOM, say(NO_BOOM), 2),
                    (ONLY_PEAKS, say(ONLY_PEAKS), 2),
                    (PLACE_N, say(PLACE_N).replace("%s", "5"), 1),
                    (
                        CUT_ROW,
                        say(CUT_ROW)
                            .replace("%s", "63.0")
                            .replacen("%s", "4.5", 1)
                            .replace("%s", "5.2"),
                        1,
                    ),
                    (CAPPED_TRIM, say(CAPPED_TRIM), 2),
                ];
                for (key, lines) in (hearing::WORDS.into_iter())
                    .chain(by_ear::WORDS)
                    .chain(sweep::WORDS)
                    .chain(tone::WORDS)
                {
                    if rows(&say(key), small_font(), across) > lines {
                        problems.push(format!("{code}: {key:?} needs more than {lines} lines"));
                    }
                }
                for (key, text, lines) in &notes {
                    if rows(text, small_font(), across) > *lines {
                        problems.push(format!("{code}: {key:?} needs more than {lines} lines"));
                    }
                }
                // A message: two lines; the silent channel's two sentences share them.
                let silent = format!("{} {}", say(SEEMS_SILENT), say(NO_SUBWOOFER));
                let mut messages = vec![
                    ("the silent channel and the subwoofer".to_owned(), silent),
                    (TURN_UP.to_owned(), say(TURN_UP)),
                    (SWAPPED.to_owned(), say(SWAPPED)),
                    (DO_NOT_MATCH.to_owned(), say(DO_NOT_MATCH)),
                    (LARGE_DIFFERENCE.to_owned(), say(LARGE_DIFFERENCE)),
                    (SOUND_MUTED.to_owned(), say(SOUND_MUTED)),
                    (ABOVE_FULL.to_owned(), say(ABOVE_FULL)),
                    (COULD_NOT_PLAY.to_owned(), say(COULD_NOT_PLAY)),
                    (TOO_MANY.to_owned(), say(TOO_MANY)),
                    (GRAPHIC_EQ.to_owned(), say(GRAPHIC_EQ)),
                    (LOWERS_TOO_MUCH.to_owned(), say(LOWERS_TOO_MUCH)),
                    (NOT_A_PROFILE.to_owned(), say(NOT_A_PROFILE)),
                    (COULD_NOT_READ.to_owned(), say(COULD_NOT_READ)),
                ];
                messages.push((
                    LINE_NOT_SUPPORTED.to_owned(),
                    say(LINE_NOT_SUPPORTED).replace("%s", "128"),
                ));
                messages.push((
                    TOO_MANY_FILTERS.to_owned(),
                    say(TOO_MANY_FILTERS).replace("%s", "20"),
                ));
                for key in hearing::MESSAGES {
                    messages.push((key.to_owned(), say(key)));
                }
                for key in [
                    REFUSAL_SEPARATE,
                    REFUSAL_NO_CAPTURE,
                    REFUSAL_BLUETOOTH,
                    REFUSAL_BUILT_IN,
                    REFUSAL_NOT_RAW,
                    REFUSAL_EFFECT,
                    EFFECT_OUTDATED,
                    POWER_OFF,
                    REFUSAL_OUTPUT_BUSY,
                    FAULT_TOO_NOISY,
                    FAULT_CLIPPED,
                    FAULT_DRIFT,
                    FAULT_MARKER,
                    FAULT_TWO_ARRIVALS,
                    FAULT_GAIN,
                    FAULT_REPEAT,
                    FAULT_INTERRUPTED,
                ] {
                    messages.push((key.to_owned(), say(key)));
                }
                for (key, text) in &messages {
                    if rows(text, small_font(), across) > 2 {
                        problems.push(format!("{code}: the message {key:?} needs three lines"));
                    }
                }
                // A row of buttons, each as wide as its label.
                let font = super::super::text_button_font(layout::BUTTON_HEIGHT);
                let button = |key: &str| {
                    (one_line(&say(key), font.clone()) + 2.0 * layout::BUTTON_PADDING)
                        .max(layout::BUTTON_MIN)
                };
                let button_rows: [(&str, Vec<&str>); 22] = [
                    ("the start page's tuning", vec![OPEN_SWEEP, OPEN_TONE]),
                    (
                        "a tuning page's first footer",
                        vec![BACK, super::super::browser_extras::REMOVE, "Start"],
                    ),
                    ("the sweep's footer", vec![LOUDER, STOP]),
                    ("a place's buttons", vec![sweep::SWEEP_DROP, LOUDER]),
                    (
                        "the questions' footer",
                        vec![BACK, tone::TONE_UNDO, tone::TONE_FINISH],
                    ),
                    (
                        "the hearing check's first footer",
                        vec![BACK, hearing::REMOVE_HEARING, NEXT],
                    ),
                    (
                        "the hearing check's last footer",
                        vec![hearing::REMOVE_HEARING, "Cancel", "Save"],
                    ),
                    (
                        "the paused check's footer",
                        vec![BACK, hearing::START_AGAIN, hearing::GO_ON],
                    ),
                    (
                        "the unheard ear's footer",
                        vec![BACK, hearing::SKIP_EAR, hearing::START_AGAIN],
                    ),
                    (
                        "the hearing check's answers",
                        vec![hearing::I_HEARD, hearing::I_DID_NOT],
                    ),
                    (
                        "the sides' answers",
                        vec![ON_THE_LEFT, ON_THE_RIGHT, IN_THE_MIDDLE, HEAR_NOTHING],
                    ),
                    ("the sound's buttons", vec![PLAY, STOP, LOUDER]),
                    ("the phase answers", vec![FIRST, SECOND, NO_DIFFERENCE]),
                    (
                        "the polarity buttons",
                        vec![WITHOUT_CORRECTION, WITH_CORRECTION],
                    ),
                    ("the profile's buttons", vec![OPEN_AUTOEQ, CHOOSE_FILE]),
                    (
                        "the first page's footer",
                        vec![REMOVE_CALIBRATION, "Close", "Start"],
                    ),
                    ("the middle page's footer", vec![BACK, "Cancel", "Save"]),
                    (
                        "the profile page's footer",
                        vec![REMOVE_PROFILE, "Cancel", "Save"],
                    ),
                    ("the footer's pair", vec![BACK, NEXT]),
                    ("the timing block's buttons", vec![OPEN_DELAYS, MEASURE_MIC]),
                    ("the measurement footer", vec![BACK, MEASURE_AGAIN, NEXT]),
                    (
                        "the measurement's buttons",
                        vec![MEASURE, REPEAT, RESET, MEASURE_AGAIN],
                    ),
                ];
                for (what, keys) in &button_rows {
                    let used: f32 = keys.iter().map(|key| button(key)).sum::<f32>()
                        + layout::GAP * (keys.len() as f32 - 1.0);
                    if used > across {
                        problems.push(format!("{code}: {what} need {used:.0} in {across:.0}"));
                    }
                }
                // The profile page's row: Hold to compare, then Choose the file in full, then
                // Open autoeq.app in what is left, squeezed no further than a label may be.
                let (hold, choose, open) = (
                    button(HOLD_TO_COMPARE),
                    button(CHOOSE_FILE),
                    button(OPEN_AUTOEQ),
                );
                let left = across - hold - choose - 2.0 * layout::GAP;
                if left < 0.0 || left < open * super::super::MIN_BUTTON_FIT_SCALE {
                    problems.push(format!(
                        "{code}: the compare row leaves {left:.0} for {open:.0}"
                    ));
                }
                // The listening choices are 320 wide each.
                for key in [LISTEN_HEADPHONES, SEPARATE_SPEAKERS, BUILT_IN_SPEAKERS] {
                    if button(key) * super::super::MIN_BUTTON_FIT_SCALE > 320.0 {
                        problems.push(format!("{code}: {key:?} is squeezed too far in 320"));
                    }
                }
                // A channel's name on its button: 55 % of half the row's width.
                let cell = (across / 2.0 - layout::GAP) * 0.55;
                let mut names = vec![
                    "Front left",
                    "Front right",
                    "Centre",
                    "Subwoofer",
                    "Side left",
                    "Side right",
                    "Rear left",
                    "Rear right",
                    "Rear centre",
                    "Front left of centre",
                    "Front right of centre",
                    "Top centre",
                ]
                .into_iter()
                .map(say)
                .collect::<Vec<_>>();
                names.push(say(CHANNEL_N).replace("%s", "12"));
                for name in &names {
                    let wanted = one_line(name, font.clone()) + 2.0 * layout::BUTTON_PADDING;
                    if wanted * super::super::MIN_BUTTON_FIT_SCALE > cell {
                        problems.push(format!("{code}: {name:?} is squeezed too far in {cell:.0}"));
                    }
                }
            }
        });
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_window_fits_its_content_and_chrome() {
        assert_eq!(
            super::super::outer_size(layout::CONTENT_SIZE),
            layout::WINDOW_SIZE
        );
    }
    /// Many microphones are offered through a scrollable combo (never truncated to four), and
    /// the bass result screen offers a Repeat control for each of the five places.
    #[test]
    fn many_microphones_and_the_bass_repeat_row_fit_the_measure_page() {
        use crate::assets::AssetCache;
        use crossfx_core::ThemeMode;
        let ctx = super::super::tests::test_context();
        let mut assets = AssetCache::new();
        let draw = |view: &OutputCalibrationView, assets: &mut AssetCache| {
            super::super::tests::frame(&ctx, |ui| {
                let outer = Rect::from_min_size(pos2(0.0, 0.0), view.window_size());
                let response = OutputCalibrationDialog::new(view).show(
                    ui,
                    outer,
                    Palette::new(ThemeMode::Dark),
                    assets,
                    "test",
                );
                assert!(response.actions.is_empty());
            });
        };
        let mut setup = sample(OcPage::Measure);
        if let Some(measure) = setup.measure_page.as_mut() {
            measure.mics = (0..12)
                .map(|index| MicRow {
                    label: format!("Microphone {index} (USB Audio Device)"),
                    selected: index == 3,
                })
                .collect();
        }
        draw(&setup, &mut assets);
        let mut result = sample(OcPage::Measure);
        if let Some(measure) = result.measure_page.as_mut() {
            measure.stage = MeasureStage::Bass;
            measure.bass_done = true;
            measure.bass_notes = vec![ONLY_PEAKS.to_owned()];
            measure.bass_cuts = (0..6)
                .map(|index| format!("{} Hz: cut 4.5 dB, Q 4.0", 40 + index * 20))
                .collect();
            measure.curve_before = vec![(20.0, -6.0), (60.0, 0.0), (300.0, -8.0)];
            measure.curve_after = vec![(20.0, -6.0), (60.0, -4.5), (300.0, -9.0)];
            measure.bass_can_next = true;
            measure.places = (1..=5)
                .map(|index| PlaceRow {
                    label: format!("Place {index}"),
                    done: true,
                    active: false,
                })
                .collect();
        }
        draw(&result, &mut assets);
    }
}
