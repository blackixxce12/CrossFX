//! The calibration window's state machine (AGENTS.md 3.13, design §4 and §5): the channel check
//! of one output device — its sides, the phase of a pair of separate speakers, its middle — and
//! what of it is saved.
//!
//! [`Wizard`] runs the pages and answers; the app hands it what it needs to know
//! ([`Context`]) and carries out what it asks for ([`Command`]): a test sound
//! (`UiToAudio::PlayProbe`), a stop, a preview of the entry being made, the entry saved or removed.
//! Drawing is `crossfx_ui::dialogs::output_calibration`.
//!
//! **The rules of hearing** (design §4.1), which nothing here may loosen:
//!
//! * Every test sound is asked for under the headphones' low cap until the user says "speakers"
//!   on the second page: the device's own type never unlocks the speakers' row.
//! * "Louder" raises the cap by one step and plays the same channel again; nothing else does. The
//!   step and the answer are forgotten with each opening of the window and each change of device
//!   or port. With a volume leveller behind CrossFX, headphones stay at the first two steps.
//! * A sound ends by itself (the lane counts it); it also ends on Stop, Escape, another page, the
//!   window closed or hidden, the power or the sound mode changed. One that has not started three
//!   seconds after it was asked for is given up, and so is one that started and does not end
//!   ([`sound_longest`]); the page says that it could not be played.
//! * No device's volume is written: the levels set here are the lane's own cuts.

mod by_ear;
mod catalogue;
mod hearing;
mod mic_file;
mod subwoofer;
mod sweep;
mod tone;

pub(crate) use hearing::refit_hearing;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crossfx_core::calibration::{
    BassPosition, Compare, DELAY_MS, Layout, Listening, MEASURE_PENDING_LIMIT, MeasureAvailability,
    MeasureFault, MeasureKind, MeasureMicFacts, MeasureOutcome, MeasureRefusal, MeasureRequest,
    OutputCalibration, PROBE_START_LIMIT, Position, ProbePhase, ProbeRefusal, ProbeReport,
    ProbeRequest, ProbeSound, ProfileFilter, ProfileSpec, RoomCut, TimingReading, delay_trim,
    level_trim, measure_availability,
};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::mic_file::MicCalibration;
use crossfx_core::profile_file::{self, Refusal};
use crossfx_dsp::correction;
use crossfx_dsp::measure::{MAX_GAIN_MOVED_DB, MAX_POSITION_MARKER_DB, SNR_LOUDER_DB};
use crossfx_ui::dialogs::output_calibration::{
    ABOVE_FULL, BALANCE_OFF_CENTRE, CAPPED_TRIM, CHANNEL_CHECK, COULD_NOT_PLAY, COULD_NOT_READ,
    CUT_ROW, ChannelRow, DO_NOT_MATCH, DelayRow, DelayView, EFFECT_OUTDATED, GRAPHIC_EQ,
    HEADPHONE_PROFILE, Heard, LARGE_DIFFERENCE, LINE_NOT_SUPPORTED, LOWERS_TOO_MUCH, Listener,
    MEASURING, MeasureStage, MeasureView, MicRow, NO_BOOM, NO_SUBWOOFER, NOT_A_PROFILE,
    NOTHING_SAVED, ONLY_PEAKS, ORIGINAL_SOUND, OcAction, OcPage, Offers, OutputCalibrationView,
    PLACE_N, POLARITY_CORRECTED, POWER_OFF, PROCESSED_BY, Pick, PlaceRow, ProfileView,
    REFUSAL_OUTPUT_BUSY, SAVED_OFF, SEEMS_SILENT, SIDES_SWAPPED, SOUND_MUTED, SWAPPED,
    SWITCH_DELAY, SWITCH_ROOM, TOO_MANY, TOO_MANY_FILTERS, TURN_UP, TimingRow, channel_label,
    decibels, measure_fault_text, measure_refusal_text, position_label,
};

/// How many pairs of sounds the phase page plays before it offers the correction: all of them
/// picked as the fuller, which a guesser does once in 32 times (design §5.2).
pub(crate) const PHASE_ROUNDS: u8 = 5;

/// How far the middle page's centre slider goes either way, dB: the front pair's cut.
const CENTRE_RANGE_DB: f32 = 6.0;

/// The longest `sound` may take from its request to its end once it started: its wait to start, as
/// long as it lasts, and a second to hear of it. A net under the engine's own word: a lane that
/// stops in the middle of a sound says nothing more, and the page would say "Playing…" for ever.
fn sound_longest(sound: ProbeSound) -> Duration {
    PROBE_START_LIMIT
        + Duration::from_secs_f64(crossfx_dsp::probe::longest_seconds(sound))
        + Duration::from_secs(1)
}

/// What the window asks of the app.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Command {
    Play(ProbeRequest),
    Stop,
    /// Play this entry in place of the saved one (`UiToAudio::PreviewOutputCalibration`); `None`
    /// ends the preview.
    Preview(Option<OutputCalibration>),
    /// Keep this entry in the table, in place of the one for its device and port.
    Save(OutputCalibration),
    /// Drop the entry of this device and port.
    Remove(String, String),
    /// The window is done.
    Close,
    /// Play this entry in place of the saved one with its profile, or its hearing check, resting,
    /// level-matched ("Hold to compare").
    Compared(OutputCalibration, Compare),
    /// Open this address in the user's browser.
    OpenLink(&'static str),
    /// Read, fetch or delete the list of headphone profiles.
    Headphones(crate::catalogue::Ask),
    /// Start a microphone measurement (`UiToAudio::Measure`).
    Measure(MeasureRequest),
    /// Stop the measurement in flight (`UiToAudio::StopMeasure`): the engine fades the probe out
    /// over 20 ms and drops the capture.
    StopMeasure {
        generation: u32,
    },
    /// Keep this microphone's file, in place of the one it had.
    KeepMicFile(MicCalibration),
    /// Drop the file of the microphone with this identifier.
    RemoveMicFile(String),
}

/// Where a headphone profile's file is found (design §2): opened in the user's browser, never
/// fetched by CrossFX. The list it can fetch is another one ([`crate::catalogue`]).
pub(crate) const AUTOEQ: &str = "https://autoeq.app/";

/// Why a chosen, dropped or pasted file gives no profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProfileProblem {
    File(Refusal),
    /// It would need less preamp than −15 dB at some rate (design §3.2).
    LowersTooMuch,
    /// The file could not be read at all.
    Unreadable,
}

/// The profile the profile's page shows: the saved one, or one just read.
#[derive(Debug, Clone, PartialEq)]
struct ProfileDraft {
    name: String,
    /// Who made it and which collection it is from; empty for one from a file.
    by: String,
    source: String,
    preamp_db: f32,
    /// In the settings' form ([`ProfileFilter::text`]).
    filters: Vec<String>,
    /// The filters' curve at 48 kHz, `(Hz, dB)`.
    curve: Vec<(f32, f32)>,
    /// How much quieter the profile makes the sound, dB (positive).
    quieter_db: f32,
}

impl ProfileDraft {
    /// The draft of a profile, or why it cannot play: it is designed at every rate the self-test
    /// checks, so one that plays nowhere is refused here, not silently later.
    fn new(
        name: String,
        preamp_db: f32,
        filters: &[ProfileFilter],
    ) -> Result<Self, ProfileProblem> {
        let spec = ProfileSpec::new(filters, preamp_db)
            .ok_or(ProfileProblem::File(Refusal::NotAProfile))?;
        for rate in correction::CHECKED_RATES {
            match correction::design(&spec, rate) {
                Ok(_) => {}
                Err(correction::Refused::TooMuchBoost { .. }) => {
                    return Err(ProfileProblem::LowersTooMuch);
                }
                Err(correction::Refused::Unstable) => {
                    return Err(ProfileProblem::File(Refusal::NotAProfile));
                }
            }
        }
        correction::verify(&spec).map_err(|_| ProfileProblem::File(Refusal::NotAProfile))?;
        let rate = 48_000.0;
        let design = correction::design(&spec, rate)
            .map_err(|_| ProfileProblem::File(Refusal::NotAProfile))?;
        const POINTS: usize = 160;
        let curve = (0..POINTS)
            .map(|point| {
                let hz = 20.0 * 1000.0_f64.powf(point as f64 / (POINTS - 1) as f64);
                (
                    hz as f32,
                    (design.response_db(hz, rate) - design.preamp_db) as f32,
                )
            })
            .collect();
        Ok(Self {
            name,
            by: String::new(),
            source: String::new(),
            preamp_db,
            filters: filters.iter().map(ProfileFilter::text).collect(),
            curve,
            quieter_db: (-design.loudness_db).max(0.0) as f32,
        })
    }

    /// The saved entry's profile, if it has one that reads.
    fn of(entry: &OutputCalibration) -> Option<Self> {
        if entry.filters.is_empty() {
            return None;
        }
        let filters = entry
            .filters
            .iter()
            .map(|text| ProfileFilter::parse(text))
            .collect::<Option<Vec<_>>>()?;
        let draft = Self::new(entry.profile.clone(), entry.preamp_db, &filters).ok()?;
        Some(Self {
            by: entry.profile_by.clone(),
            source: entry.profile_source.clone(),
            ..draft
        })
    }

    /// `entry` with this profile, switched on.
    fn put_into(&self, entry: &mut OutputCalibration) {
        entry.profile.clone_from(&self.name);
        entry.profile_by.clone_from(&self.by);
        entry.profile_source.clone_from(&self.source);
        entry.preamp_db = self.preamp_db;
        entry.filters.clone_from(&self.filters);
        entry.profile_on = true;
    }

    fn is_in(&self, entry: &OutputCalibration) -> bool {
        entry.profile_on
            && entry.profile == self.name
            && entry.profile_by == self.by
            && entry.profile_source == self.source
            && entry.preamp_db.to_bits() == self.preamp_db.to_bits()
            && entry.filters == self.filters
    }
}

/// `entry` without its profile.
fn without_profile(entry: &mut OutputCalibration) {
    entry.profile.clear();
    entry.profile_by.clear();
    entry.profile_source.clear();
    entry.preamp_db = 0.0;
    entry.filters.clear();
    entry.profile_on = false;
}

/// A microphone the measurement page can offer, with the facts the refusals read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MicOption {
    pub name: String,
    pub label: String,
    pub bluetooth: bool,
    pub built_in: bool,
    pub virtual_node: bool,
    /// A Linux echo-canceller's virtual source, refused like a virtual node (design §5.1).
    pub echo_cancel: bool,
    /// Whether the endpoint advertises RAW capture; `None` when not known here (the engine
    /// refuses `MicNotRaw` when it cannot open the stream RAW).
    pub raw_supported: Option<bool>,
}

/// The measurements' K5 parts of the draft before the first timing or room edit: what a fresh
/// timing run, a retry, `Louder` or Back starts from, so an abandoned or failed attempt leaves
/// nothing behind (the levels of positions not measured and K2 profiles in the draft survive
/// untouched).
#[derive(Debug, Clone, PartialEq)]
struct MeasureBaseline {
    levels_db: BTreeMap<String, f32>,
    delays_ms: BTreeMap<String, f32>,
    timing_on: bool,
    room_cuts: Vec<String>,
    room_on: bool,
}

impl MeasureBaseline {
    fn of(entry: &OutputCalibration) -> Self {
        Self {
            levels_db: entry.levels_db.clone(),
            delays_ms: entry.delays_ms.clone(),
            timing_on: entry.timing_on,
            room_cuts: entry.room_cuts.clone(),
            room_on: entry.room_on,
        }
    }

    /// Put the timing-owned fields (levels and delays) back, leaving the room part alone.
    fn restore_timing(&self, draft: &mut OutputCalibration) {
        draft.levels_db.clone_from(&self.levels_db);
        draft.delays_ms.clone_from(&self.delays_ms);
        draft.timing_on = self.timing_on;
    }

    /// Put every K5-owned field back when measurement is abandoned.
    fn restore_all(&self, draft: &mut OutputCalibration) {
        self.restore_timing(draft);
        draft.room_cuts.clone_from(&self.room_cuts);
        draft.room_on = self.room_on;
    }
}

/// The complete bass result before a single place is repeated (or retried louder): kept while
/// the retry runs so Stop, a refusal, an interrupt or a failed attempt restores the old cuts,
/// notes and Next instead of leaving the stage without a result.
#[derive(Debug, Clone, PartialEq)]
struct BassRetry {
    positions: Vec<Option<BassPosition>>,
    analysis: crossfx_dsp::measure::RoomAnalysis,
    room_cuts: Vec<String>,
    room_on: bool,
}

/// What the window needs to know of the app at a moment.
#[derive(Debug, Clone, Default)]
pub(crate) struct Context {
    /// The table of calibrations, as saved.
    pub table: Vec<OutputCalibration>,
    /// The device's name, and what kind of device it says it is (`AudioDevice::form_factor`).
    pub name: String,
    pub form_factor: String,
    /// «Like the original FxSound LLC» plays its own sound: the calibration is off.
    pub original_sound: bool,
    /// CrossFX's Balance is off the middle.
    pub balance_off_centre: bool,
    /// The product whose effects process the device's sound, if one is known to.
    pub processed_by: Option<String>,
    /// A volume leveller works behind CrossFX on the device.
    pub leveller: bool,
    /// The swap and the polarity need the tick "I do not plug headphones into this device"
    /// (design §5.2: Windows, a card that may have its socket on the same endpoint).
    pub ask_socket: bool,
    /// The microphones the measurement page offers, and the default one.
    pub mics: Vec<MicOption>,
    pub default_mic: Option<String>,
    /// The calibration files of microphones, as saved.
    pub mic_files: Vec<MicCalibration>,
    /// The rate the output plays at, Hz, as the engine last said; 0 where it is not known.
    pub output_rate: u32,
    /// The output lane is muted: measurement is refused (`OutputMuted`).
    pub muted: bool,
    /// APO mode with an effect of an older CrossFX still loaded: calibration and measurement do not
    /// run until Windows loads the new one, shown and refused honestly.
    pub effect_outdated: bool,
    /// The same of the tuning by ear alone, which came later: the effect of 1.3.0 to 1.3.4 plays
    /// everything but that.
    pub tuning_outdated: bool,
    /// The power is off, whatever that does to the output lane: what is a person's rests.
    pub effects_off: bool,
    /// The window is out of sight.
    pub hidden: bool,
    /// The power is off and with it the output lane (Windows): no test sound plays. What is saved
    /// can still be edited.
    pub power_off: bool,
    /// The output is not playing through CrossFX now, for another reason than these: no test sound
    /// plays either.
    pub output_busy: bool,
    /// The output's sample rate, Hz; 0 while it is not known.
    pub rate: u32,
    /// What plays the sound on Windows; `None` on Linux.
    pub mode: Option<crossfx_core::audio_mode::Entry>,
}

/// The test sound asked for last, and how it went.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sent {
    generation: u32,
    sound: ProbeSound,
    at: Instant,
    /// The lane said it plays it, or played it.
    started: bool,
    over: bool,
}

/// What the page says over its buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Message {
    TurnUp,
    Silent { subwoofer: bool },
    Swapped,
    DoNotMatch,
    Muted,
    AboveFull,
    CouldNotPlay,
    EffectOutdated,
    TooMany,
    LargeDifference,
    Profile(ProfileProblem),
}

/// The phase page's rounds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct PhaseRounds {
    inverted_first: bool,
    /// A pair has been played since the last answer.
    played: bool,
    inverted_picks: u8,
    offer: bool,
    /// The polarity the page found, which the correction turns the right speaker of.
    before: Vec<String>,
    used: bool,
}

/// A measurement request sent to the engine and still waiting for its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MeasurePending {
    generation: u32,
    kind: MeasureKind,
    /// The room bass place (0..5) for a Bass request.
    place: Option<usize>,
    /// When the request was sent, for the UI's safety deadline.
    since: Instant,
    /// The lane's latest `slider_limits` for this measurement generation.
    slider_limits: bool,
}

/// The window (module docs).
#[derive(Debug, Clone)]
pub(crate) struct Wizard {
    device: String,
    port: String,
    layout: Layout,
    page: OcPage,
    /// The entry as it was when the window opened, or as the start page's switches left it.
    saved: Option<OutputCalibration>,
    /// What the check makes of the speakers: swap, polarity, levels.
    draft: OutputCalibration,
    listener: Option<Listener>,
    step: u8,
    heard: Vec<Option<Heard>>,
    current: Option<usize>,
    message: Option<Message>,
    offer_swap: bool,
    mono: bool,
    phase: PhaseRounds,
    socket_ticked: bool,
    sent: Option<Sent>,
    generation: u32,
    slider_limits: bool,
    random: u64,
    context: Context,
    /// The profile the profile's page shows and previews.
    profile: Option<ProfileDraft>,
    /// "Hold to compare" is held.
    comparing: bool,
    // ---- microphone measurement (K5) and manual delays (K3) --------------------------------
    measure_stage: MeasureStage,
    measure_mic: Option<String>,
    measure_pending: Option<MeasurePending>,
    measure_refusal: Option<MeasureRefusal>,
    measure_generation: u32,
    /// The newest measurement request's generation, and the lane's `slider_limits` report for
    /// that generation (`None` until the lane reported it): tracked per generation so a K1
    /// report never gates K5 and a stale one never gates a new attempt.
    last_measure_generation: u32,
    measure_slider_limits: Option<(u32, bool)>,
    /// Clicking "Measure with a microphone…" before the listening question was answered asks it
    /// first, then opens the measurement page when "Separate speakers" is chosen.
    pending_open_measure: bool,
    timing_groups: Vec<[Option<Position>; 3]>,
    timing_group: usize,
    timing_readings: Vec<TimingReading>,
    timing_snr_db: f32,
    timing_marker_db: Option<f32>,
    timing_fault: Option<MeasureFault>,
    timing_capped: bool,
    bass_positions: Vec<Option<BassPosition>>,
    bass_fault: Option<MeasureFault>,
    bass_last_snr_db: Option<f32>,
    bass_analysis: Option<crossfx_dsp::measure::RoomAnalysis>,
    /// The old result while a retry hides it; restored on Stop, refusal, interrupt or failure.
    bass_retry: Option<BassRetry>,
    last_bass_place: Option<usize>,
    /// The draft's K5 parts before this measurement visit's edits.
    measure_baseline: Option<MeasureBaseline>,
    /// Whether the last restore changed the draft (for a preview update).
    measure_restored: bool,
    // ---- the pages with a file of their own --------------------------------------------------
    hearing: hearing::State,
    mic_file: mic_file::State,
    catalogue: catalogue::State,
    subwoofer: subwoofer::State,
    sweep: sweep::State,
    tone: tone::State,
    /// What the open page of the tuning by ear previews gave way to what is saved ([`by_ear`]).
    tuning_rests: bool,
}

impl Wizard {
    /// The window for the output lane's `device` and `port`, its channels `layout`.
    pub(crate) fn open(
        device: &str,
        port: &str,
        layout: Layout,
        context: Context,
        now: Instant,
    ) -> Self {
        let saved = crossfx_core::calibration::find(&context.table, device, port).cloned();
        let draft = fresh_draft(device, port, saved.as_ref(), &context.name);
        let channels = layout.len();
        Self {
            device: device.to_owned(),
            port: port.to_owned(),
            layout,
            page: OcPage::Start,
            saved,
            draft,
            listener: None,
            step: 0,
            heard: vec![None; channels],
            current: None,
            message: None,
            offer_swap: false,
            mono: false,
            phase: PhaseRounds::default(),
            socket_ticked: false,
            sent: None,
            generation: 0,
            slider_limits: false,
            random: seed(now),
            context,
            profile: None,
            comparing: false,
            measure_stage: MeasureStage::Setup,
            measure_mic: None,
            measure_pending: None,
            measure_refusal: None,
            measure_generation: 0,
            last_measure_generation: 0,
            measure_slider_limits: None,
            pending_open_measure: false,
            timing_groups: Vec::new(),
            timing_group: 0,
            timing_readings: Vec::new(),
            timing_snr_db: 0.0,
            timing_marker_db: None,
            timing_fault: None,
            timing_capped: false,
            bass_positions: vec![None; 5],
            bass_fault: None,
            bass_last_snr_db: None,
            bass_analysis: None,
            bass_retry: None,
            last_bass_place: None,
            measure_baseline: None,
            measure_restored: false,
            hearing: hearing::State::default(),
            mic_file: mic_file::State::default(),
            catalogue: catalogue::State::default(),
            subwoofer: subwoofer::State::default(),
            sweep: sweep::State::default(),
            tone: tone::State::default(),
            tuning_rests: false,
        }
    }

    /// Whether the window is for this place.
    pub(crate) fn is_for(&self, device: &str, port: &str) -> bool {
        self.device == device && self.port == port
    }

    /// New facts from the app: its table, the warnings.
    pub(crate) fn set_context(&mut self, context: Context) {
        self.context = context;
    }

    /// Timing, room and measurement may be edited and played: not with an outdated effect and not
    /// with «Like the original FxSound LLC»'s sound, where no calibration plays.
    fn timing_editable(&self) -> bool {
        !self.context.effect_outdated && !self.context.original_sound
    }

    /// A test sound or a measurement is asked for or plays: the window redraws at the frame rate.
    pub(crate) fn is_live(&self) -> bool {
        self.sent.is_some_and(|sent| !sent.over)
            || self.measure_pending.is_some()
            || self.hearing_is_due()
    }

    // ---- K3 manual delays and K5 microphone measurement -------------------------------------

    /// The channel positions the delay page shows, in the layout's order: every named position
    /// except `Mono`.
    fn delay_positions(&self) -> Vec<Position> {
        self.layout
            .positions()
            .iter()
            .flatten()
            .copied()
            .filter(|position| *position != Position::Mono)
            .collect()
    }

    /// The microphone chosen or the default/only one, when it is in the context's list.
    fn effective_mic(&self) -> Option<String> {
        let exists = |name: &str| self.context.mics.iter().any(|mic| mic.name == name);
        if let Some(name) = &self.measure_mic
            && exists(name)
        {
            return Some(name.clone());
        }
        if let Some(name) = &self.context.default_mic
            && exists(name)
        {
            return Some(name.clone());
        }
        self.context.mics.first().map(|mic| mic.name.clone())
    }

    /// Why measurement cannot start now, from the window's own facts (design §2.3): the answer is
    /// not separate speakers, an outdated effect / the original's sound, a muted output, an active device
    /// effect, or a microphone the policy refuses (Bluetooth, virtual node, built-in for built-in
    /// speakers, non-RAW), or the output not playing through CrossFX as far as the app knows; the
    /// engine's own refusals (another device, RAW open failures) come later.
    fn measure_availability(&self) -> MeasureAvailability {
        let mic = self
            .effective_mic()
            .and_then(|name| self.context.mics.iter().find(|mic| mic.name == name));
        MeasureAvailability {
            separate_speakers: self.listener == Some(Listener::SeparateSpeakers),
            sound_mode_supported: !self.context.original_sound,
            effect_outdated: self.context.effect_outdated,
            output_busy: self.context.power_off || self.context.output_busy,
            muted: self.context.muted,
            processed_by: self.context.processed_by.clone(),
            leveller: self.context.leveller,
            built_in_speakers: self.listener == Some(Listener::BuiltIn),
            mic: mic.map(|mic| MeasureMicFacts {
                bluetooth: mic.bluetooth,
                built_in: mic.built_in,
                virtual_node: mic.virtual_node,
                echo_cancel: mic.echo_cancel,
                raw_supported: mic.raw_supported,
            }),
        }
    }

    fn measure_refusal_now(&self) -> Option<MeasureRefusal> {
        measure_availability(&self.measure_availability())
    }

    /// Stop the measurement in flight, if any: a `StopMeasure` command for the engine (which fades
    /// the probe out in 20 ms and closes the capture) and optionally the interrupted note.
    fn stop_measurement(&mut self, fault: bool) -> Vec<Command> {
        let mut commands = Vec::new();
        if let Some(pending) = self.measure_pending.take() {
            commands.push(Command::StopMeasure {
                generation: pending.generation,
            });
            match pending.kind {
                MeasureKind::Timing { .. } => {
                    if fault {
                        self.timing_fault = Some(MeasureFault::Interrupted);
                    }
                }
                MeasureKind::Bass if self.page == OcPage::MicFile => {
                    if fault {
                        commands.extend(self.full_measured(Err(MeasureFault::Interrupted)));
                    }
                }
                MeasureKind::Bass => {
                    if self.restore_bass_retry() {
                        commands.push(self.preview());
                    }
                    if fault {
                        self.bass_fault = Some(MeasureFault::Interrupted);
                    }
                }
                MeasureKind::Full { .. } => {
                    if fault {
                        commands.extend(self.full_measured(Err(MeasureFault::Interrupted)));
                    }
                }
                MeasureKind::Sub => {
                    if fault {
                        commands.extend(self.sub_measured(Err(MeasureFault::Interrupted)));
                    }
                }
            }
        }
        commands
    }

    /// Begin a bass retry of `place`: remember the complete old result, if any, and hide it
    /// while the retry runs (`bass_done` is false, so the page shows its Stop button).
    fn prepare_bass_retry(&mut self, place: usize) {
        if let Some(analysis) = self.bass_analysis.take() {
            self.bass_retry = Some(BassRetry {
                positions: self.bass_positions.clone(),
                analysis,
                room_cuts: self.draft.room_cuts.clone(),
                room_on: self.draft.room_on,
            });
        }
        self.bass_fault = None;
        self.last_bass_place = Some(place);
    }

    /// Put the old complete bass result back after a retry was stopped, refused, interrupted or
    /// failed; returns whether the draft's room part changed (for a preview update).
    fn restore_bass_retry(&mut self) -> bool {
        let Some(retry) = self.bass_retry.take() else {
            return false;
        };
        self.bass_positions = retry.positions;
        self.bass_analysis = Some(retry.analysis);
        let changed =
            self.draft.room_cuts != retry.room_cuts || self.draft.room_on != retry.room_on;
        self.draft.room_cuts = retry.room_cuts;
        self.draft.room_on = retry.room_on;
        changed
    }

    /// Onto the measurement page, fresh (design §2.2): the microphone list's default picked, no
    /// readings yet, the K1/K5 quiet-start step reset to the first cap, and the draft's K5 parts
    /// snapshotted so retries start from the pre-measurement baseline.
    fn open_measure(&mut self, commands: &mut Vec<Command>) {
        self.go(OcPage::Measure, commands);
        self.measure_baseline = Some(MeasureBaseline::of(&self.draft));
        self.measure_restored = false;
        self.step = 0;
        self.measure_stage = MeasureStage::Setup;
        self.measure_pending = None;
        self.measure_refusal = None;
        self.pending_open_measure = false;
        self.timing_groups.clear();
        self.timing_group = 0;
        self.timing_readings.clear();
        self.timing_snr_db = 0.0;
        self.timing_marker_db = None;
        self.timing_fault = None;
        self.timing_capped = false;
        self.bass_positions = vec![None; 5];
        self.bass_fault = None;
        self.bass_last_snr_db = None;
        self.bass_analysis = None;
        self.bass_retry = None;
        self.last_bass_place = None;
        self.measure_mic = self.effective_mic();
        self.measure_slider_limits = None;
        commands.push(Command::Preview(None));
    }

    fn ensure_measure_baseline(&mut self) {
        if self.measure_baseline.is_none() {
            self.measure_baseline = Some(MeasureBaseline::of(&self.draft));
        }
    }

    /// Restore the draft's timing-owned K5 fields from the pre-measurement baseline. Returns
    /// whether the draft changed (so the caller can refresh the preview).
    fn restore_timing_baseline(&mut self) -> bool {
        let Some(baseline) = self.measure_baseline.clone() else {
            return false;
        };
        let changed = self.draft.levels_db != baseline.levels_db
            || self.draft.delays_ms != baseline.delays_ms
            || self.draft.timing_on != baseline.timing_on;
        baseline.restore_timing(&mut self.draft);
        changed
    }

    /// Restore the room part from the baseline (a failed or repeated bass result must not leave
    /// stale cuts pretending to describe the new measurement).
    fn restore_room_baseline(&mut self) -> bool {
        let Some(baseline) = self.measure_baseline.clone() else {
            return false;
        };
        let changed =
            self.draft.room_cuts != baseline.room_cuts || self.draft.room_on != baseline.room_on;
        self.draft.room_cuts.clone_from(&baseline.room_cuts);
        self.draft.room_on = baseline.room_on;
        changed
    }

    /// Restore every K5-owned field, as leaving the measurement page does.
    fn restore_all_baseline(&mut self) -> bool {
        let Some(baseline) = self.measure_baseline.clone() else {
            return false;
        };
        let changed = self.draft.levels_db != baseline.levels_db
            || self.draft.delays_ms != baseline.delays_ms
            || self.draft.timing_on != baseline.timing_on
            || self.draft.room_cuts != baseline.room_cuts
            || self.draft.room_on != baseline.room_on;
        baseline.restore_all(&mut self.draft);
        changed
    }

    /// Send `kind` for measurement, owning the request's generation; `None` when no microphone is
    /// in the list. Measurement generations carry a high flag bit so they can never be mistaken
    /// for the channel check's K1 probe generations in a stale lane report.
    fn start_measure_request(
        &mut self,
        kind: MeasureKind,
        place: Option<usize>,
        now: Instant,
    ) -> Vec<Command> {
        let Some(mic) = self.effective_mic() else {
            return Vec::new();
        };
        self.measure_mic = Some(mic.clone());
        self.measure_generation = self.measure_generation.wrapping_add(1);
        let generation = 0x8000_0000 | (self.measure_generation & 0x7fff_ffff);
        self.last_measure_generation = generation;
        self.measure_slider_limits = None;
        self.measure_pending = Some(MeasurePending {
            generation,
            kind,
            place,
            since: now,
            slider_limits: false,
        });
        self.measure_refusal = None;
        vec![Command::Measure(MeasureRequest {
            generation,
            device: self.device.clone(),
            port: self.port.clone(),
            mic,
            kind,
            listening: Listening::Speakers,
            step: self.step.min(self.last_step()),
        })]
    }

    /// Send the current timing group's burst, if any group is left.
    fn send_timing_group(&mut self, now: Instant) -> Vec<Command> {
        if self.timing_group >= self.timing_groups.len() {
            return Vec::new();
        }
        let kind = MeasureKind::Timing {
            channels: self.timing_groups[self.timing_group],
        };
        self.start_measure_request(kind, None, now)
    }

    /// Begin (or restart) the timing measurement: the front pair first, then the remaining
    /// non-LFE positions in groups of up to three, every group anchored on the same reference
    /// channel. Restores the pre-measurement timing baseline first, so a retry, `Louder` or a
    /// fresh start never accumulates trims or leaves partial groups behind.
    fn start_timing(&mut self, now: Instant) -> Vec<Command> {
        if self.measure_refusal_now().is_some() {
            return Vec::new();
        }
        let groups = timing_groups(self.layout);
        if groups.is_empty() {
            self.measure_refusal = Some(MeasureRefusal::NoCapture);
            return Vec::new();
        }
        self.ensure_measure_baseline();
        let restored = self.restore_timing_baseline();
        self.measure_restored |= restored;
        self.timing_groups = groups;
        self.timing_group = 0;
        self.timing_readings.clear();
        self.timing_snr_db = 0.0;
        self.timing_marker_db = None;
        self.timing_fault = None;
        self.timing_capped = false;
        self.measure_stage = MeasureStage::Timing;
        let mut commands = self.send_timing_group(now);
        if restored {
            commands.push(self.preview());
        }
        commands
    }

    /// All timing groups failed or disagreed: drop partial readings and restore the timing
    /// baseline so no partial group's trims linger in the draft.
    fn fail_timing(&mut self, fault: MeasureFault) -> Vec<Command> {
        self.timing_fault = Some(fault);
        self.timing_readings.clear();
        self.timing_snr_db = 0.0;
        self.timing_marker_db = None;
        self.timing_capped = false;
        self.timing_group = 0;
        self.timing_groups.clear();
        if self.restore_timing_baseline() {
            vec![self.preview()]
        } else {
            Vec::new()
        }
    }

    /// Fold the complete timing measurement's readings into the draft, from the pre-measurement
    /// baseline: levels against the globally quietest measured channel (within the position's cap),
    /// delays for the nearer/earlier channels to meet the latest arrival (rounded to 0.01 ms, below
    /// 0.1 ms treated as none; capped at 20 ms). Both replace what a measured position had, K1's
    /// level by ear included: the probe goes past the lane's calibration, so the readings are of
    /// the speakers without it, and a new trim of 0 clears an old one. The baseline is restored
    /// first; a position not measured (the LFE) keeps its level.
    fn apply_timing_readings(&mut self, readings: &[TimingReading]) {
        self.restore_timing_baseline();
        self.timing_capped = false;
        for reading in readings {
            let position = reading.position;
            let key = position.name().to_owned();
            if let Some((trim, capped)) = level_trim(readings, position) {
                if capped {
                    self.timing_capped = true;
                }
                let range = position.level_range();
                let level = trim.clamp(*range.start(), *range.end());
                if level.abs() < 0.005 {
                    self.draft.levels_db.remove(&key);
                } else {
                    self.draft
                        .levels_db
                        .insert(key.clone(), (level * 100.0).round() / 100.0);
                }
            }
            if let Some((delay, capped)) = delay_trim(readings, position) {
                if capped {
                    self.timing_capped = true;
                }
                if delay < 0.1 {
                    self.draft.delays_ms.remove(&key);
                } else {
                    let rounded = (delay * 100.0).round() / 100.0;
                    if rounded > 0.0 {
                        self.draft
                            .delays_ms
                            .insert(key, rounded.clamp(*DELAY_MS.start(), *DELAY_MS.end()));
                    } else {
                        self.draft.delays_ms.remove(&key);
                    }
                }
            }
        }
        self.draft.timing_on = !self.draft.delays_ms.is_empty();
    }

    /// A measurement outcome from the engine (K5). Stale generations are ignored; fresh timing
    /// groups accumulate raw readings and only the completed set is applied, once, from the
    /// baseline.
    pub(crate) fn measured(
        &mut self,
        generation: u32,
        outcome: Result<MeasureOutcome, MeasureFault>,
    ) -> Vec<Command> {
        let Some(pending) = self
            .measure_pending
            .filter(|pending| pending.generation == generation)
        else {
            return Vec::new();
        };
        self.measure_pending = None;
        let mut commands = Vec::new();
        match (pending.kind, outcome) {
            (MeasureKind::Timing { channels }, Ok(MeasureOutcome::Timing(result))) => {
                let expected: Vec<Position> = channels.into_iter().flatten().collect();
                let matches_plan = result.readings.len() == expected.len()
                    && expected
                        .iter()
                        .all(|position| result.readings.iter().any(|r| r.position == *position));
                if !matches_plan {
                    return self.fail_timing(MeasureFault::Interrupted);
                }
                // Every group repeats the reference channel on the same microphone/output path:
                // a moved gain makes the groups' absolute levels incomparable.
                if let Some(known) = self.timing_marker_db {
                    if !result.marker_db.is_finite()
                        || (result.marker_db - known).abs() > MAX_GAIN_MOVED_DB as f32
                    {
                        return self.fail_timing(MeasureFault::GainMoved);
                    }
                } else {
                    self.timing_marker_db =
                        result.marker_db.is_finite().then_some(result.marker_db);
                }
                let mut disagreement = None;
                for reading in &result.readings {
                    if let Some(existing) = self
                        .timing_readings
                        .iter()
                        .find(|known| known.position == reading.position)
                    {
                        if (existing.level_db - reading.level_db).abs() > 1.0
                            || (existing.delay_ms - reading.delay_ms).abs() > 0.1
                        {
                            disagreement = Some(MeasureFault::RepeatMismatch);
                            break;
                        }
                    } else {
                        self.timing_readings.push(*reading);
                    }
                }
                if let Some(fault) = disagreement {
                    return self.fail_timing(fault);
                }
                self.timing_snr_db = if self.timing_snr_db == 0.0 {
                    result.snr_db
                } else {
                    self.timing_snr_db.min(result.snr_db)
                };
                self.timing_fault = None;
                self.timing_group += 1;
                if self.timing_group < self.timing_groups.len() {
                    commands.extend(self.send_timing_group(Instant::now()));
                } else {
                    let readings = self.timing_readings.clone();
                    self.apply_timing_readings(&readings);
                    self.timing_snr_db = readings
                        .iter()
                        .map(|reading| reading.snr_db)
                        .fold(f32::INFINITY, f32::min);
                    self.measure_stage = MeasureStage::Timing;
                    commands.push(self.preview());
                }
            }
            (MeasureKind::Timing { .. }, Ok(_)) => {
                return self.fail_timing(MeasureFault::Interrupted);
            }
            (MeasureKind::Timing { .. }, Err(fault)) => {
                return self.fail_timing(fault);
            }
            // A place of the whole range begins with its bass.
            (MeasureKind::Bass, outcome) if self.page == OcPage::MicFile => {
                commands.extend(self.full_measured(outcome));
            }
            (MeasureKind::Bass, Ok(MeasureOutcome::Bass(position))) => {
                let Some(place) = pending.place.filter(|place| *place < 5) else {
                    if self.restore_bass_retry() {
                        commands.push(self.preview());
                    }
                    self.bass_fault = Some(MeasureFault::Interrupted);
                    return commands;
                };
                // Compare the new position's marker level with the other accepted positions: a
                // gross mismatch means the microphone gain moved (or a bad placement) and that
                // one position is refused for a repeat rather than discarding the others.
                // Walking the microphone around the seat changes the 1 kHz marker by a few dB and
                // is normalised, not refused.
                if self.bass_marker_conflicts(place, position.marker_db) {
                    if self.restore_bass_retry() {
                        commands.push(self.preview());
                    }
                    self.bass_fault = Some(MeasureFault::GainMoved);
                    self.last_bass_place = Some(place);
                    self.bass_last_snr_db = Some(position.snr_db);
                    return commands;
                }
                let mut candidate = self.bass_positions.clone();
                candidate[place] = Some(position.clone());
                if candidate.iter().all(Option::is_some) {
                    let collected: Vec<BassPosition> =
                        candidate.iter().flatten().cloned().collect();
                    let collected = mic_file::without_the_microphone(collected, self.mic_file());
                    match crossfx_dsp::measure::analyse_room(&collected, 48_000.0) {
                        Ok(analysis) => {
                            self.bass_positions = candidate;
                            self.draft.room_cuts =
                                analysis.cuts.iter().map(RoomCut::text).collect();
                            self.draft.room_on = !analysis.cuts.is_empty();
                            self.bass_analysis = Some(analysis);
                            self.bass_retry = None;
                            self.bass_fault = None;
                            self.last_bass_place = Some(place);
                            self.bass_last_snr_db = Some(position.snr_db);
                            commands.push(self.preview());
                        }
                        Err(fault) => {
                            let restored = self.restore_bass_retry();
                            if restored
                                || (self.bass_analysis.is_none() && self.restore_room_baseline())
                            {
                                commands.push(self.preview());
                            }
                            self.bass_fault = Some(fault);
                            self.last_bass_place = Some(place);
                            self.bass_last_snr_db = Some(position.snr_db);
                        }
                    }
                } else {
                    self.bass_positions = candidate;
                    self.bass_fault = None;
                    self.last_bass_place = Some(place);
                    self.bass_last_snr_db = Some(position.snr_db);
                }
            }
            (MeasureKind::Bass, Ok(_)) => {
                if self.restore_bass_retry() {
                    commands.push(self.preview());
                }
                self.bass_fault = Some(MeasureFault::Interrupted);
            }
            (MeasureKind::Bass, Err(fault)) => {
                if self.restore_bass_retry() {
                    commands.push(self.preview());
                }
                if let MeasureFault::TooNoisy { snr_db } = &fault {
                    self.bass_last_snr_db = Some(*snr_db);
                }
                self.bass_fault = Some(fault);
            }
            (MeasureKind::Full { .. }, outcome) => commands.extend(self.full_measured(outcome)),
            (MeasureKind::Sub, outcome) => commands.extend(self.sub_measured(outcome)),
        }
        commands
    }

    /// Whether a new measurement of `place` conflicts with the marker levels of the other
    /// accepted places (more than [`MAX_POSITION_MARKER_DB`] from their median). The thresholds
    /// and normalisation live in `crossfx_dsp::measure`; this checks the positions one by one so
    /// a conflicting placement can simply be measured again without losing the others.
    fn bass_marker_conflicts(&self, place: usize, marker_db: f32) -> bool {
        marker_conflicts(&self.bass_positions, place, marker_db)
    }

    /// The engine refused a measurement request: show why and stop waiting.
    pub(crate) fn measure_refused(
        &mut self,
        generation: u32,
        reason: MeasureRefusal,
    ) -> Vec<Command> {
        let Some(pending) = self
            .measure_pending
            .filter(|pending| pending.generation == generation)
        else {
            return Vec::new();
        };
        self.measure_pending = None;
        let mut commands = Vec::new();
        if matches!(pending.kind, MeasureKind::Bass) && self.restore_bass_retry() {
            commands.push(self.preview());
        }
        self.measure_refusal = Some(reason);
        self.timing_fault = None;
        self.bass_fault = None;
        commands
    }

    /// What the measurement page says in its message area: measuring, a refusal, or a fault.
    fn measure_message(&self) -> Option<String> {
        if self.measure_pending.is_some() {
            return Some(tr(MEASURING));
        }
        if let Some(why) = self.measure_refusal_message() {
            return Some(why);
        }
        match self.measure_stage {
            MeasureStage::Setup => None,
            MeasureStage::Timing => self.timing_fault.as_ref().map(measure_fault_text),
            MeasureStage::Bass => self.bass_fault.as_ref().map(measure_fault_text),
        }
    }

    /// Why no measurement starts: by what the window knows, or by the engine's answer to the last.
    fn measure_refusal_message(&self) -> Option<String> {
        if let Some(reason) = self.measure_refusal_now() {
            if reason == MeasureRefusal::SoundModeUnsupported && self.context.original_sound {
                return Some(tr(ORIGINAL_SOUND));
            }
            if reason == MeasureRefusal::OutputBusy && self.context.power_off {
                return Some(tr(POWER_OFF));
            }
            return Some(measure_refusal_text(&reason));
        }
        self.measure_refusal.as_ref().map(measure_refusal_text)
    }

    /// The device's own volume, not the step, is what limits the last measurement's level: it would
    /// play no louder a step up.
    fn measure_volume_limited(&self) -> bool {
        self.measure_slider_limits
            .is_some_and(|(generation, limits)| {
                generation == self.last_measure_generation && limits
            })
    }

    /// The manual delay page's view (K3): one row per layout position except `Mono`, with what
    /// the delays add after normalisation (max − min over the layout's positions).
    fn delay_view(&self) -> DelayView {
        let positions = self.delay_positions();
        let rows = positions
            .iter()
            .map(|position| DelayRow {
                label: position_label(position.name())
                    .unwrap_or_else(|| position.name().to_owned()),
                ms: self
                    .draft
                    .delays_ms
                    .get(position.name())
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(*DELAY_MS.start(), *DELAY_MS.end()),
            })
            .collect();
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        for position in &positions {
            let ms = self
                .draft
                .delays_ms
                .get(position.name())
                .copied()
                .unwrap_or(0.0);
            low = low.min(ms);
            high = high.max(ms);
        }
        let added_ms = if low.is_finite() && high >= low {
            (high - low).max(0.0)
        } else {
            0.0
        };
        DelayView { rows, added_ms }
    }

    /// The measurement page's view (K5).
    fn measure_view(&self) -> MeasureView {
        let effective_mic = self.effective_mic();
        let local_refusal = self.measure_refusal_now();
        let playing = self.measure_pending.is_some();
        let mics = self
            .context
            .mics
            .iter()
            .map(|mic| MicRow {
                label: mic.label.clone(),
                selected: effective_mic.as_deref() == Some(mic.name.as_str()),
            })
            .collect();
        // "Louder" is offered only while the measurement is too noisy or its SNR is below
        // 30 dB, never after a successful result at 30 dB or more, and never when the lane's own
        // volume (not the cap) limits the level for this measurement generation.
        let noisy = match self.measure_stage {
            MeasureStage::Setup => false,
            MeasureStage::Timing => {
                self.timing_fault
                    .as_ref()
                    .is_some_and(|fault| matches!(fault, MeasureFault::TooNoisy { .. }))
                    || (self.timing_fault.is_none()
                        && !self.timing_readings.is_empty()
                        && self
                            .timing_readings
                            .iter()
                            .any(|reading| reading.snr_db < SNR_LOUDER_DB))
            }
            MeasureStage::Bass => {
                self.bass_fault
                    .as_ref()
                    .is_some_and(|fault| matches!(fault, MeasureFault::TooNoisy { .. }))
                    || (self.bass_fault.is_none()
                        && self.bass_last_snr_db.is_some_and(|snr| snr < SNR_LOUDER_DB))
            }
        };
        let can_louder = !playing
            && local_refusal.is_none()
            && self.step < self.last_step()
            && !self.measure_volume_limited()
            && noisy;
        let can_measure =
            !playing && self.measure_stage == MeasureStage::Setup && local_refusal.is_none();
        let can_again =
            !playing && self.measure_stage == MeasureStage::Timing && local_refusal.is_none();
        let timing_rows = self
            .timing_readings
            .iter()
            .map(|reading| {
                // Show the applied delay trim (latest arrival 0, nearer/earlier channels
                // delayed to meet it), not the raw arrival difference relative to the
                // reference, so the table agrees with the manual delay page and the draft.
                let delay_ms = delay_trim(&self.timing_readings, reading.position)
                    .map_or(reading.delay_ms, |(trim, _)| trim);
                TimingRow {
                    label: position_label(reading.position.name())
                        .unwrap_or_else(|| reading.position.name().to_owned()),
                    level: decibels(reading.level_db),
                    delay: format!("{delay_ms:.2} ms ≈ {:.1} cm", delay_ms * 34.3),
                    quality: format!("SNR {:.0} dB", reading.snr_db),
                }
            })
            .collect();
        let timing_can_next = !playing
            && self.timing_fault.is_none()
            && !self.timing_readings.is_empty()
            && self.timing_group >= self.timing_groups.len();
        let places = (0..5)
            .map(|index| PlaceRow {
                label: tr_args(PLACE_N, &[&(index + 1).to_string()]),
                done: self.bass_positions.get(index).is_some_and(Option::is_some),
                active: self.measure_pending.as_ref().is_some_and(|pending| {
                    pending.kind == MeasureKind::Bass && pending.place == Some(index)
                }),
            })
            .collect();
        let bass_done =
            self.bass_analysis.is_some() && self.bass_positions.iter().all(Option::is_some);
        let (bass_notes, bass_cuts, curve_before, curve_after) =
            if let Some(analysis) = self.bass_analysis.as_ref().filter(|_| bass_done) {
                let notes = if analysis.cuts.is_empty() {
                    vec![tr(NO_BOOM)]
                } else {
                    vec![tr(ONLY_PEAKS)]
                };
                let cuts = analysis
                    .cuts
                    .iter()
                    .map(|cut| {
                        tr_args(
                            CUT_ROW,
                            &[
                                &format!("{:.1}", cut.fc),
                                &format!("{:.1}", -cut.gain_db),
                                &format!("{:.1}", cut.q),
                            ],
                        )
                    })
                    .collect();
                let grid = crossfx_dsp::measure::bass_grid();
                let before = grid
                    .iter()
                    .zip(&analysis.before_db)
                    .map(|(&hz, &db)| (hz as f32, db))
                    .collect();
                let after = grid
                    .iter()
                    .zip(&analysis.after_db)
                    .map(|(&hz, &db)| (hz as f32, db))
                    .collect();
                (notes, cuts, before, after)
            } else {
                (Vec::new(), Vec::new(), Vec::new(), Vec::new())
            };
        MeasureView {
            stage: self.measure_stage,
            mics,
            playing,
            can_louder,
            can_measure,
            can_again,
            no_mic: effective_mic.is_none(),
            timing_rows,
            timing_note: self.timing_capped.then(|| tr(CAPPED_TRIM)),
            timing_can_next,
            places,
            bass_done,
            bass_notes,
            bass_cuts,
            curve_before,
            curve_after,
            bass_can_next: bass_done && !playing && local_refusal.is_none(),
        }
    }

    // ---- the engine's word ------------------------------------------------------------------

    /// The output lane's meters' report, on every poll; whether a sound not yet started has
    /// waited too long (design §4.4); and the measurement's own safety deadline and per-generation
    /// `slider_limits`.
    pub(crate) fn tick(&mut self, report: ProbeReport, now: Instant) -> Vec<Command> {
        let mut commands = self.follow_sounds(report, now);
        if self.page == OcPage::Hearing {
            commands.extend(self.hearing_tick(report, now));
        }
        commands.extend(self.tuning_tick(report, now));
        commands
    }

    /// The measurement and the sound asked for last, by the probe's `report`.
    fn follow_sounds(&mut self, report: ProbeReport, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        // A measurement pending past its safety deadline is stopped and reported as interrupted,
        // so a hung engine can never leave the page saying "Measuring…" forever.
        if let Some(pending) = self.measure_pending {
            if report.generation == pending.generation {
                if let Some(entry) = self.measure_pending.as_mut() {
                    entry.slider_limits = report.slider_limits;
                }
                self.measure_slider_limits = Some((pending.generation, report.slider_limits));
            }
            if now.saturating_duration_since(pending.since) > MEASURE_PENDING_LIMIT {
                self.measure_pending = None;
                commands.push(Command::StopMeasure {
                    generation: pending.generation,
                });
                match pending.kind {
                    MeasureKind::Timing { .. } => {
                        if self.timing_fault.is_none() {
                            self.timing_fault = Some(MeasureFault::Interrupted);
                        }
                        if self.restore_timing_baseline() {
                            commands.push(self.preview());
                        }
                    }
                    MeasureKind::Bass if self.page == OcPage::MicFile => {
                        commands.extend(self.full_measured(Err(MeasureFault::Interrupted)));
                    }
                    MeasureKind::Bass => {
                        if self.restore_bass_retry() {
                            commands.push(self.preview());
                        }
                        self.bass_fault = Some(MeasureFault::Interrupted);
                        if self.bass_analysis.is_none() && self.restore_room_baseline() {
                            commands.push(self.preview());
                        }
                    }
                    MeasureKind::Full { .. } => {
                        commands.extend(self.full_measured(Err(MeasureFault::Interrupted)));
                    }
                    MeasureKind::Sub => {
                        commands.extend(self.sub_measured(Err(MeasureFault::Interrupted)));
                    }
                }
            }
        }
        let Some(mut sent) = self.sent.filter(|sent| !sent.over) else {
            return commands;
        };
        if report.generation == sent.generation {
            match report.phase {
                ProbePhase::Playing => {
                    sent.started = true;
                    self.slider_limits = report.slider_limits;
                }
                ProbePhase::Ended => {
                    sent.started = true;
                    sent.over = true;
                    self.slider_limits = report.slider_limits;
                    if matches!(sent.sound, ProbeSound::Phase { .. }) {
                        self.phase.played = true;
                    }
                }
                ProbePhase::Muted => {
                    sent.over = true;
                    self.message = Some(Message::Muted);
                }
                ProbePhase::Dropped => {
                    sent.over = true;
                    self.message = Some(Message::CouldNotPlay);
                }
                ProbePhase::Idle | ProbePhase::Waiting => {}
            }
        }
        let longest = if sent.started {
            sound_longest(sent.sound)
        } else {
            PROBE_START_LIMIT
        };
        if !sent.over && now.saturating_duration_since(sent.at) > longest {
            sent.over = true;
            self.message = Some(Message::CouldNotPlay);
            commands.push(Command::Stop);
        }
        self.sent = Some(sent);
        commands
    }

    /// The engine would not play the request `generation`.
    pub(crate) fn refused(&mut self, generation: u32, reason: ProbeRefusal) {
        if let Some(sent) = self
            .sent
            .as_mut()
            .filter(|sent| sent.generation == generation)
        {
            sent.over = true;
            self.message = Some(match reason {
                ProbeRefusal::AboveFull => Message::AboveFull,
                ProbeRefusal::Elsewhere => Message::CouldNotPlay,
                ProbeRefusal::EffectOutdated => Message::EffectOutdated,
            });
        }
    }

    /// The power, the sound mode, the mute, the device, the system's sleep or the window's going:
    /// a sound or measurement stops (the probe fades in 20 ms and the capture closes), and "Hold
    /// to compare" is let go (its release may never arrive).
    pub(crate) fn interrupt(&mut self) -> Vec<Command> {
        let mut commands = self.stop_sound();
        commands.extend(self.stop_measurement(true));
        if self.comparing {
            self.comparing = false;
            commands.extend(self.profile_preview());
        }
        let stopped = self.page_stopped();
        commands.extend(if self.rest_tuning() {
            vec![Command::Preview(None)]
        } else {
            stopped
        });
        commands
    }

    /// The open page's sound was stopped, and the page stays: for a page that keeps count itself.
    fn page_stopped(&mut self) -> Vec<Command> {
        match self.page {
            OcPage::Hearing => self.hearing_stopped(),
            OcPage::Sweep => self.sweep_stopped(),
            OcPage::Tone => self.tone_stopped(),
            _ => Vec::new(),
        }
    }

    /// Whether a file dropped on the window, or text pasted into it, is one for it: the profile's
    /// page is open, or the microphone file's.
    pub(crate) fn takes_profile(&self) -> bool {
        matches!(self.page, OcPage::Profile | OcPage::MicFile)
    }

    /// A file chosen, dropped or pasted on the profile's page: `name` is the file's (`None` for
    /// pasted text), `bytes` what it holds. It is read whole or refused whole (design §5.4), and a
    /// profile read plays at once as a preview.
    pub(crate) fn import(&mut self, name: Option<&str>, bytes: Option<&[u8]>) -> Vec<Command> {
        if self.page == OcPage::MicFile {
            return self.mic_file_import(name, bytes);
        }
        if self.page != OcPage::Profile {
            return Vec::new();
        }
        let read = bytes
            .ok_or(ProfileProblem::Unreadable)
            .and_then(|bytes| profile_file::parse(bytes).map_err(ProfileProblem::File))
            .and_then(|parsed| {
                let name = name.map(profile_file::profile_name).unwrap_or_default();
                ProfileDraft::new(name, parsed.preamp_db, &parsed.filters)
            });
        match read {
            Ok(draft) => {
                self.profile = Some(draft);
                self.message = None;
                self.comparing = false;
                self.profile_preview()
            }
            Err(problem) => {
                // What played stays: a refused file changes nothing.
                self.message = Some(Message::Profile(problem));
                Vec::new()
            }
        }
    }

    /// The entry the profile's page previews: the saved one, or a new one, with the shown
    /// profile switched on.
    fn profile_entry(&self) -> Option<OutputCalibration> {
        let draft = self.profile.as_ref()?;
        let mut entry = self
            .saved
            .clone()
            .unwrap_or_else(|| fresh_draft(&self.device, &self.port, None, &self.context.name));
        draft.put_into(&mut entry);
        Some(entry)
    }

    fn profile_preview(&self) -> Vec<Command> {
        match self.profile_entry().map(|entry| self.as_saved(entry)) {
            Some(entry) if self.comparing => vec![Command::Compared(
                entry,
                Compare {
                    profile: true,
                    ..Compare::default()
                },
            )],
            Some(entry) => vec![Command::Preview(Some(entry))],
            None => Vec::new(),
        }
    }

    /// Onto the profile's page: the saved profile, if any, is shown and plays (also when it was
    /// switched off, so that comparing means the same thing either way).
    fn open_profile(&mut self, commands: &mut Vec<Command>) {
        self.go(OcPage::Profile, commands);
        self.comparing = false;
        self.profile = self.saved.as_ref().and_then(ProfileDraft::of);
        commands.extend(self.profile_preview());
    }

    /// Off the profile's page to the start, keeping what is saved and playing it again.
    fn leave_profile(&mut self, commands: &mut Vec<Command>) {
        self.comparing = false;
        self.profile = None;
        commands.push(Command::Preview(None));
        self.go(OcPage::Start, commands);
    }

    fn save_profile(&mut self, commands: &mut Vec<Command>) {
        let Some(mut entry) = self.profile_entry() else {
            return;
        };
        if self.saved.is_none() && self.others().len() >= crossfx_core::calibration::MOST_ENTRIES {
            self.message = Some(Message::TooMany);
            return;
        }
        if let Some(draft) = &self.profile {
            // The channel check's draft keeps the profile too, so its Save does not drop it.
            draft.put_into(&mut self.draft);
        }
        if entry.name.is_empty() {
            self.context.name.clone_into(&mut entry.name);
        }
        commands.extend(self.store(entry));
        self.leave_profile(commands);
    }

    fn remove_profile(&mut self, commands: &mut Vec<Command>) {
        if let Some(mut entry) = self.saved.clone() {
            without_profile(&mut entry);
            without_profile(&mut self.draft);
            if entry.is_empty() {
                self.saved = None;
                commands.push(Command::Remove(self.device.clone(), self.port.clone()));
            } else {
                commands.extend(self.store(entry));
            }
        }
        self.leave_profile(commands);
    }

    /// Leave: a sound or measurement stops, the preview ends, nothing more is saved.
    pub(crate) fn close(&mut self) -> Vec<Command> {
        let mut commands = self.stop_sound();
        commands.extend(self.stop_measurement(false));
        commands.push(Command::Preview(None));
        commands.push(Command::Close);
        commands
    }

    // ---- the user's word --------------------------------------------------------------------

    /// What the user pressed.
    pub(crate) fn act(&mut self, action: OcAction, now: Instant) -> Vec<Command> {
        let mut commands = Vec::new();
        match action {
            OcAction::Close => return self.close(),
            OcAction::Escape => {
                if self.is_live() || self.hearing_runs() {
                    let mut commands = self.stop_sound();
                    commands.extend(self.stop_measurement(true));
                    commands.extend(self.page_stopped());
                    return commands;
                }
                return self.close();
            }
            OcAction::Stop => {
                let mut commands = if self.measure_pending.is_some() {
                    self.stop_measurement(true)
                } else {
                    self.stop_sound()
                };
                commands.extend(self.page_stopped());
                return commands;
            }
            OcAction::ChannelCheck(on) => {
                if let Some(mut entry) = self.saved.clone() {
                    entry.speakers_on = on;
                    self.draft.speakers_on = on;
                    commands.extend(self.store(entry));
                }
            }
            OcAction::Profile(on) => {
                if let Some(mut entry) = self.saved.clone() {
                    entry.profile_on = on;
                    // The channel check saves its draft whole: it keeps the switch too.
                    self.draft.profile_on = on;
                    commands.extend(self.store(entry));
                }
            }
            OcAction::Remove => {
                commands.extend(self.stop_sound());
                commands.extend(self.stop_measurement(false));
                self.saved = None;
                self.hearing = hearing::State::default();
                self.sweep = sweep::State::default();
                self.tone = tone::State::default();
                self.draft = fresh_draft(&self.device, &self.port, None, &self.context.name);
                commands.push(Command::Preview(None));
                commands.push(Command::Remove(self.device.clone(), self.port.clone()));
            }
            OcAction::RemoveOther(index) => {
                if let Some(entry) = self.others().get(index) {
                    commands.push(Command::Remove(entry.device.clone(), entry.port.clone()));
                }
            }
            OcAction::Begin => {
                if self.can_begin() {
                    self.pending_open_measure = false;
                    self.go(OcPage::Listening, &mut commands);
                }
            }
            OcAction::Listen(listener) => {
                self.listener = Some(listener);
                // A new answer is a new start: the step is the first one's again.
                self.step = 0;
                if self.pending_open_measure {
                    self.pending_open_measure = false;
                    if listener == Listener::SeparateSpeakers {
                        self.open_measure(&mut commands);
                    } else {
                        self.go(OcPage::Start, &mut commands);
                    }
                    return commands;
                }
                self.go(OcPage::Sides, &mut commands);
                commands.push(self.preview());
            }
            OcAction::Play(channel) => {
                if channel < self.layout.len() {
                    self.current = Some(channel);
                    self.message = None;
                    commands.extend(self.play(ProbeSound::Channel(channel as u8), now));
                }
            }
            OcAction::PlayFront => commands.extend(self.play(ProbeSound::Front, now)),
            // Only "I did not hear it" makes a tone of the hearing check louder; the sweep has a
            // button of its own, and the tonal balance no sound.
            OcAction::Louder
                if matches!(self.page, OcPage::Hearing | OcPage::Sweep | OcPage::Tone) => {}
            OcAction::Louder => {
                if self.page == OcPage::Measure {
                    let view = self.measure_view();
                    if view.can_louder && self.measure_refusal_now().is_none() {
                        self.step += 1;
                        match self.measure_stage {
                            MeasureStage::Setup => {}
                            MeasureStage::Timing => {
                                commands.extend(self.start_timing(now));
                            }
                            MeasureStage::Bass => {
                                let place = self.last_bass_place.or_else(|| {
                                    self.bass_positions.iter().position(Option::is_none)
                                });
                                if let Some(place) = place.filter(|place| *place < 5) {
                                    self.prepare_bass_retry(place);
                                    commands.extend(self.start_measure_request(
                                        MeasureKind::Bass,
                                        Some(place),
                                        now,
                                    ));
                                }
                            }
                        }
                    }
                    return commands;
                }
                if self.can_louder() {
                    self.step += 1;
                    if let Some(sent) = self.sent {
                        commands.extend(self.play(sent.sound, now));
                    }
                }
            }
            OcAction::Answer(heard) => commands.extend(self.answer(heard, now)),
            OcAction::Swap => {
                self.draft.swap_front = !self.draft.swap_front;
                self.offer_swap = false;
                self.message = None;
                // The answers were the swapped sides': the user hears the sides again.
                self.heard.iter_mut().for_each(|heard| *heard = None);
                commands.push(self.preview());
            }
            OcAction::PlayPhase => {
                if let Some(invert) = self.right_front() {
                    self.phase.inverted_first = self.coin();
                    self.phase.played = false;
                    let sound = ProbeSound::Phase {
                        invert,
                        inverted_first: self.phase.inverted_first,
                    };
                    commands.extend(self.play(sound, now));
                }
            }
            OcAction::Pick(pick) => commands.extend(self.pick(pick)),
            OcAction::PlayWithout | OcAction::PlayWith => {
                let with = action == OcAction::PlayWith;
                self.set_correction(with);
                commands.push(self.preview());
                commands.extend(self.play(ProbeSound::Front, now));
            }
            OcAction::UseCorrection => {
                if self.phase.offer {
                    self.set_correction(true);
                    self.phase.used = true;
                    commands.push(self.preview());
                    self.go(OcPage::Middle, &mut commands);
                }
            }
            OcAction::Centre(db) => {
                // The knob is where the sound goes, as on every balance control: to the right, the
                // left speaker is lowered, and to the left the right one.
                let db = db.clamp(-CENTRE_RANGE_DB, CENTRE_RANGE_DB);
                self.set_level(Position::FrontLeft, (-db).min(0.0));
                self.set_level(Position::FrontRight, db.min(0.0));
                self.message = (db.abs() >= CENTRE_RANGE_DB).then_some(Message::LargeDifference);
                commands.push(self.preview());
            }
            OcAction::Level(channel, db) => {
                if let Some(Some(position)) = self.layout.positions().get(channel).copied() {
                    let range = position.level_range();
                    self.set_level(position, db.clamp(*range.start(), *range.end()));
                    commands.push(self.preview());
                }
            }
            OcAction::SocketTick(ticked) => self.socket_ticked = ticked,
            OcAction::Next => self.next(&mut commands),
            OcAction::Back if self.page == OcPage::Profile => self.leave_profile(&mut commands),
            OcAction::Back if self.page == OcPage::Delays => {
                // Leaving without saving puts the saved entry (or no entry) back in the draft
                // and ends any preview of the unsaved manual delays.
                self.draft = fresh_draft(
                    &self.device,
                    &self.port,
                    self.saved.as_ref(),
                    &self.context.name,
                );
                commands.push(Command::Preview(None));
                self.go(OcPage::Start, &mut commands);
                return commands;
            }
            OcAction::Back if self.page == OcPage::Measure => {
                commands.extend(self.stop_measurement(false));
                self.timing_fault = None;
                self.bass_fault = None;
                self.message = None;
                match self.measure_stage {
                    MeasureStage::Setup => {
                        // Back to the start page reverts every K5 edit from this visit and ends
                        // the unsaved preview: the saved entry plays again (or nothing).
                        let _ = self.restore_all_baseline();
                        commands.push(Command::Preview(None));
                        self.measure_baseline = None;
                        self.measure_restored = false;
                        self.step = 0;
                        self.measure_pending = None;
                        self.measure_refusal = None;
                        self.go(OcPage::Start, &mut commands);
                    }
                    MeasureStage::Timing => {
                        self.timing_readings.clear();
                        self.timing_snr_db = 0.0;
                        self.timing_marker_db = None;
                        self.timing_capped = false;
                        self.timing_group = 0;
                        self.timing_groups.clear();
                        self.step = 0;
                        if self.restore_timing_baseline() {
                            commands.push(self.preview());
                        }
                        self.measure_stage = MeasureStage::Setup;
                    }
                    MeasureStage::Bass => {
                        // Leaving the bass stage reverts its room edits and its measured places;
                        // the timing readings remain for the timing page.
                        if self.restore_room_baseline() {
                            commands.push(self.preview());
                        }
                        self.bass_positions = vec![None; 5];
                        self.bass_fault = None;
                        self.bass_last_snr_db = None;
                        self.bass_analysis = None;
                        self.bass_retry = None;
                        self.last_bass_place = None;
                        self.measure_stage = MeasureStage::Timing;
                    }
                }
                return commands;
            }
            OcAction::Back => self.back(&mut commands),
            OcAction::Save => commands.extend(self.save()),
            OcAction::OpenProfile => {
                if self.page == OcPage::Start {
                    self.open_profile(&mut commands);
                }
            }
            OcAction::OpenAutoEq => commands.push(Command::OpenLink(AUTOEQ)),
            // The shell runs the file picker and hands the file to [`Self::import`].
            OcAction::ChooseFile => {}
            OcAction::Compare(held) => {
                if self.page == OcPage::Profile && self.profile.is_some() && held != self.comparing
                {
                    self.comparing = held;
                    commands.extend(self.profile_preview());
                }
            }
            OcAction::SaveProfile => {
                if self.page == OcPage::Profile {
                    self.save_profile(&mut commands);
                }
            }
            OcAction::RemoveProfile => {
                if self.page == OcPage::Profile {
                    self.remove_profile(&mut commands);
                }
            }
            OcAction::OpenDelays => {
                if self.page == OcPage::Start && self.timing_editable() {
                    self.go(OcPage::Delays, &mut commands);
                    commands.push(self.preview());
                }
            }
            OcAction::OpenMeasure => {
                if self.page == OcPage::Start && self.timing_editable() {
                    match self.listener {
                        Some(Listener::SeparateSpeakers) => self.open_measure(&mut commands),
                        None => {
                            self.pending_open_measure = true;
                            self.go(OcPage::Listening, &mut commands);
                        }
                        Some(_) => {}
                    }
                }
            }
            OcAction::TimingOn(on) => {
                if self.timing_editable()
                    && let Some(mut entry) = self.saved.clone()
                {
                    entry.timing_on = on;
                    self.draft.timing_on = on;
                    commands.extend(self.store(entry));
                }
            }
            OcAction::RoomOn(on) => {
                if self.timing_editable()
                    && let Some(mut entry) = self.saved.clone()
                {
                    entry.room_on = on;
                    self.draft.room_on = on;
                    commands.extend(self.store(entry));
                }
            }
            OcAction::Delay(index, ms) => {
                if self.page == OcPage::Delays
                    && self.timing_editable()
                    && ms.is_finite()
                    && DELAY_MS.contains(&ms)
                    && let Some(position) = self.delay_positions().get(index).copied()
                {
                    let key = position.name().to_owned();
                    let rounded = (ms * 100.0).round() / 100.0;
                    if rounded.abs() < f32::EPSILON {
                        self.draft.delays_ms.remove(&key);
                    } else if DELAY_MS.contains(&rounded) {
                        self.draft.delays_ms.insert(key, rounded);
                    } else {
                        // Rounding pushed a value just inside the boundary out of range: keep the
                        // last valid value rather than clamping to the boundary.
                        return commands;
                    }
                    self.draft.timing_on = !self.draft.delays_ms.is_empty();
                    commands.push(self.preview());
                }
            }
            OcAction::ResetDelay(index) => {
                if self.page == OcPage::Delays
                    && self.timing_editable()
                    && let Some(position) = self.delay_positions().get(index).copied()
                {
                    self.draft.delays_ms.remove(position.name());
                    self.draft.timing_on = !self.draft.delays_ms.is_empty();
                    commands.push(self.preview());
                }
            }
            OcAction::PickMic(index) => {
                if self.page == OcPage::Measure
                    && self.measure_stage == MeasureStage::Setup
                    && self.measure_pending.is_none()
                    && self.timing_editable()
                    && let Some(mic) = self.context.mics.get(index)
                {
                    self.measure_mic = Some(mic.name.clone());
                    self.measure_refusal = None;
                    self.timing_fault = None;
                    self.bass_fault = None;
                }
            }
            OcAction::MeasureStart => {
                if self.page == OcPage::Measure
                    && self.measure_stage == MeasureStage::Setup
                    && self.measure_pending.is_none()
                    && self.timing_editable()
                {
                    // A fresh measurement always starts at the quietest cap, whatever K1 or an
                    // earlier K5 attempt did; `Louder` retries skip this and keep their step.
                    self.step = 0;
                    commands.extend(self.start_timing(now));
                }
            }
            OcAction::MeasureAgain => {
                if self.page == OcPage::Measure
                    && self.measure_stage == MeasureStage::Timing
                    && self.measure_pending.is_none()
                    && self.timing_editable()
                {
                    self.step = 0;
                    commands.extend(self.start_timing(now));
                }
            }
            OcAction::MeasurePlace(index) => {
                if self.page == OcPage::Measure
                    && self.measure_stage == MeasureStage::Bass
                    && self.measure_pending.is_none()
                    && index < 5
                    && self.timing_editable()
                    && self.measure_refusal_now().is_none()
                {
                    // A repeat is allowed both before and after all five positions were
                    // measured: the repeated place replaces its own result and the room cuts are
                    // recomputed from all five, without touching the others. While a repeat is
                    // running the old result is hidden and restored if the retry does not finish
                    // with a new analysis (Stop, refusal, interrupt or failure).
                    self.prepare_bass_retry(index);
                    commands.extend(self.start_measure_request(
                        MeasureKind::Bass,
                        Some(index),
                        now,
                    ));
                }
            }
            OcAction::Hearing(action) => commands.extend(self.hearing_act(action, now)),
            OcAction::MicFile(action) => commands.extend(self.mic_file_act(action, now)),
            OcAction::Catalogue(action) => commands.extend(self.catalogue_act(action, now)),
            OcAction::Subwoofer(action) => commands.extend(self.subwoofer_act(action, now)),
            OcAction::Sweep(action) => commands.extend(self.sweep_act(action, now)),
            OcAction::Tone(action) => commands.extend(self.tone_act(action)),
        }
        commands
    }

    fn go(&mut self, page: OcPage, commands: &mut Vec<Command>) {
        // Another page ends a sound or measurement (design §4.4, §2.2).
        commands.extend(self.stop_sound());
        commands.extend(self.stop_measurement(false));
        if page != OcPage::Listening {
            self.pending_open_measure = false;
        }
        self.page = page;
        self.message = None;
        self.current = None;
    }

    fn next(&mut self, commands: &mut Vec<Command>) {
        if !self.timing_editable() {
            return;
        }
        if self.page == OcPage::Measure {
            let view = self.measure_view();
            match self.measure_stage {
                MeasureStage::Setup => return,
                MeasureStage::Timing => {
                    if view.timing_can_next {
                        self.measure_stage = MeasureStage::Bass;
                        self.bass_fault = None;
                        self.bass_last_snr_db = None;
                        self.message = None;
                    }
                    return;
                }
                MeasureStage::Bass => {
                    if view.bass_can_next {
                        self.stop_sound();
                        self.measure_pending = None;
                        self.page = OcPage::Done;
                        self.message = None;
                        self.current = None;
                        commands.push(self.preview());
                    }
                    return;
                }
            }
        }
        if self.page == OcPage::Delays && !self.timing_editable() {
            return;
        }
        let page = match self.page {
            OcPage::Start => OcPage::Listening,
            OcPage::Listening => OcPage::Sides,
            OcPage::Sides if !self.sides_settled() => return,
            OcPage::Sides if self.mono => OcPage::Done,
            OcPage::Sides if self.phase_applies() => OcPage::Phase,
            OcPage::Sides | OcPage::Phase => OcPage::Middle,
            OcPage::Middle | OcPage::Done => OcPage::Done,
            // Pages with their own way on, if they have one.
            OcPage::Profile
            | OcPage::Measure
            | OcPage::Hearing
            | OcPage::MicFile
            | OcPage::Catalogue
            | OcPage::Subwoofer
            | OcPage::Sweep
            | OcPage::Tone => return,
            OcPage::Delays => OcPage::Done,
        };
        let from_delays = self.page == OcPage::Delays;
        if page == OcPage::Listening {
            self.pending_open_measure = false;
        }
        self.leave_phase(page);
        self.go(page, commands);
        if from_delays {
            commands.push(self.preview());
        }
    }

    fn back(&mut self, commands: &mut Vec<Command>) {
        let page = match self.page {
            OcPage::Start | OcPage::Listening | OcPage::Profile => OcPage::Start,
            OcPage::Sides => OcPage::Listening,
            OcPage::Phase => OcPage::Sides,
            OcPage::Middle if self.phase_applies() => OcPage::Phase,
            OcPage::Middle => OcPage::Sides,
            OcPage::Done if self.mono => OcPage::Sides,
            OcPage::Done => OcPage::Middle,
            OcPage::Delays | OcPage::Measure | OcPage::Hearing | OcPage::Sweep | OcPage::Tone => {
                OcPage::Start
            }
            OcPage::MicFile | OcPage::Subwoofer => OcPage::Measure,
            OcPage::Catalogue => OcPage::Profile,
        };
        self.leave_phase(page);
        self.go(page, commands);
        if page == OcPage::Start {
            // Its switches change what is saved, so that is what plays there: a preview left on
            // would go before it. The draft stays, and is heard again from the first question on.
            commands.push(Command::Preview(None));
        }
    }

    /// Onto the phase page: its rounds start afresh from the polarity there is. Off it without
    /// "Use the correction": that polarity again, whatever was played meanwhile.
    fn leave_phase(&mut self, page: OcPage) {
        if self.page == OcPage::Phase && !self.phase.used {
            self.draft.invert.clone_from(&self.phase.before);
        }
        if page == OcPage::Phase {
            self.phase = PhaseRounds {
                before: self.draft.invert.clone(),
                ..PhaseRounds::default()
            };
        }
    }

    /// The answer for the channel played last (design §4.2, §5.2). Only once its sound has started:
    /// an answer to a sound still waiting for a sleeping device, or one that could not be played,
    /// is no answer, and "I hear nothing" climbs no step on a sound nobody heard.
    fn answer(&mut self, heard: Heard, now: Instant) -> Vec<Command> {
        let Some(channel) = self.current.filter(|_| self.answerable()) else {
            return Vec::new();
        };
        if heard == Heard::Nothing {
            // One step louder, the same channel, until the last step.
            if self.slider_limits {
                self.message = Some(Message::TurnUp);
            } else if self.can_louder() {
                self.step += 1;
                return self.play(ProbeSound::Channel(channel as u8), now);
            } else {
                self.message = Some(Message::Silent {
                    subwoofer: self.position(channel) == Some(Position::Lfe),
                });
            }
            // Nothing is saved from it.
            if let Some(slot) = self.heard.get_mut(channel) {
                *slot = Some(Heard::Nothing);
            }
            return Vec::new();
        }
        if let Some(slot) = self.heard.get_mut(channel) {
            *slot = Some(heard);
        }
        self.message = None;
        self.offer_swap = false;
        self.mono = false;
        if let Some((left, right)) = self.layout.front_pair() {
            match (self.heard[left], self.heard[right]) {
                (Some(Heard::Left), Some(Heard::Right)) => {}
                (Some(Heard::Right), Some(Heard::Left)) => {
                    self.offer_swap = true;
                    self.message = Some(Message::Swapped);
                }
                (Some(Heard::Middle), Some(Heard::Middle)) => self.mono = true,
                (Some(a), Some(b)) if a != Heard::Nothing && b != Heard::Nothing => {
                    // Contradictory: try again, nothing changes.
                    self.message = Some(Message::DoNotMatch);
                    self.heard[left] = None;
                    self.heard[right] = None;
                }
                _ => {}
            }
        }
        Vec::new()
    }

    /// The phase page's answer (design §5.2): a first pick of the normal sound, or "No
    /// difference", ends the page without a change; only [`PHASE_ROUNDS`] picks of the inverted
    /// one out of as many lead on to the correction.
    fn pick(&mut self, pick: Pick) -> Vec<Command> {
        if !self.phase.played || self.phase.offer {
            return Vec::new();
        }
        self.phase.played = false;
        let inverted = match pick {
            Pick::First => self.phase.inverted_first,
            Pick::Second => !self.phase.inverted_first,
            Pick::NoDifference => false,
        };
        let mut commands = Vec::new();
        if inverted {
            self.phase.inverted_picks += 1;
            if self.phase.inverted_picks >= PHASE_ROUNDS {
                self.phase.offer = true;
            }
        } else {
            self.leave_phase(OcPage::Middle);
            self.go(OcPage::Middle, &mut commands);
        }
        commands
    }

    fn save(&mut self) -> Vec<Command> {
        let mut commands = self.stop_sound();
        commands.extend(self.stop_measurement(false));
        if !self.timing_editable() {
            // An outdated effect and the original's sound play no calibration: nothing is saved.
            return commands;
        }
        if self.context.ask_socket && self.changes_polarity_or_sides() && !self.socket_ticked {
            return commands;
        }
        let entry = self.output_entry();
        if self.saved.is_none()
            && !has_speakers(&entry)
            && entry.filters.is_empty()
            && entry.delays_ms.is_empty()
            && entry.room_cuts.is_empty()
        {
            // Nothing found and nothing there: no entry.
            commands.push(Command::Preview(None));
            commands.push(Command::Close);
            return commands;
        }
        let others = self
            .context
            .table
            .iter()
            .filter(|known| !known.is_for(&self.device, &self.port))
            .count();
        if others >= crossfx_core::calibration::MOST_ENTRIES {
            self.message = Some(Message::TooMany);
            return commands;
        }
        commands.extend(self.store(entry));
        commands.push(Command::Preview(None));
        commands.push(Command::Close);
        commands
    }

    /// Keep `entry` for the device: saved at once (the start page's switches, the end's Save). One
    /// with nothing left in it goes: what is saved would be said to be switched off.
    fn store(&mut self, mut entry: OutputCalibration) -> Vec<Command> {
        entry.forget_replaced();
        self.hearing_follows(&mut entry);
        // A preview's level is one question's, and its loudness the music's of the moment. The channel check's draft, which is saved whole,
        // keeps both parts of the tuning.
        entry.tuning_preamp_db = 0.0;
        entry.tuning_loudness_db = None;
        by_ear::copy_tuning(&entry, &mut self.draft);
        if entry.is_empty() {
            self.saved = None;
            return vec![Command::Remove(self.device.clone(), self.port.clone())];
        }
        self.saved = Some(entry.clone());
        vec![Command::Save(entry)]
    }

    fn play(&mut self, sound: ProbeSound, now: Instant) -> Vec<Command> {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.sent = Some(Sent {
            generation: self.generation,
            sound,
            at: now,
            started: false,
            over: false,
        });
        let listening = match self.listener {
            // The sweep is for headphones, whoever was named on the channel check's page.
            _ if self.page == OcPage::Sweep => Listening::Headphones,
            Some(Listener::SeparateSpeakers | Listener::BuiltIn) => Listening::Speakers,
            Some(Listener::Headphones) | None => Listening::Headphones,
        };
        vec![Command::Play(ProbeRequest {
            generation: self.generation,
            device: self.device.clone(),
            port: self.port.clone(),
            sound,
            listening,
            step: self.step.min(self.last_step()),
        })]
    }

    fn stop_sound(&mut self) -> Vec<Command> {
        match self.sent.as_mut() {
            Some(sent) if !sent.over => {
                sent.over = true;
                vec![Command::Stop]
            }
            _ => Vec::new(),
        }
    }

    /// The last step "Louder" may take (design §4.1): fewer for headphones with a leveller.
    fn last_step(&self) -> u8 {
        let listening = match self.listener {
            Some(Listener::SeparateSpeakers | Listener::BuiltIn) if self.page != OcPage::Sweep => {
                crossfx_dsp::probe::Listening::Speakers
            }
            _ => crossfx_dsp::probe::Listening::Headphones,
        };
        let last = listening.last_step();
        if listening == crossfx_dsp::probe::Listening::Headphones && self.context.leveller {
            last.min(1)
        } else {
            last
        }
    }

    /// "Louder" can do something: the last sound has started (not one still waiting, nor one that
    /// could not be played or was muted: that one is played again at its step), and neither the
    /// slider nor the last step is the limit.
    fn can_louder(&self) -> bool {
        self.sent.is_some_and(|sent| sent.started)
            && !self.slider_limits
            && self.step < self.last_step()
    }

    /// The channel played last can be answered: its sound has started.
    fn answerable(&self) -> bool {
        self.current.is_some_and(|channel| {
            self.sent.is_some_and(|sent| {
                sent.started && sent.sound == ProbeSound::Channel(channel as u8)
            })
        })
    }

    fn position(&self, channel: usize) -> Option<Position> {
        self.layout.positions().get(channel).copied().flatten()
    }

    fn right_front(&self) -> Option<u8> {
        self.layout
            .front_pair()
            .and_then(|(_, right)| u8::try_from(right).ok())
    }

    /// The front pair's answers agree, or there is none to answer.
    fn sides_settled(&self) -> bool {
        match self.layout.front_pair() {
            Some((left, right)) => {
                let pair = (self.heard[left], self.heard[right]);
                matches!(
                    pair,
                    (Some(Heard::Left), Some(Heard::Right))
                        | (Some(Heard::Middle), Some(Heard::Middle))
                )
            }
            None => true,
        }
    }

    /// The phase page is for separate stereo speakers only.
    fn phase_applies(&self) -> bool {
        self.listener == Some(Listener::SeparateSpeakers)
            && !self.mono
            && self.layout.front_pair().is_some()
    }

    /// The polarity the phase page found, with the right speaker turned when `on`.
    fn set_correction(&mut self, on: bool) {
        let name = Position::FrontRight.name();
        let mut invert = self.phase.before.clone();
        if on {
            if invert.iter().any(|known| known == name) {
                invert.retain(|known| known != name);
            } else {
                invert.push(name.to_owned());
            }
        }
        self.draft.invert = invert;
    }

    fn set_level(&mut self, position: Position, db: f32) {
        let key = position.name().to_owned();
        if db.abs() < f32::EPSILON {
            self.draft.levels_db.remove(&key);
        } else {
            self.draft.levels_db.insert(key, db);
        }
    }

    fn changes_polarity_or_sides(&self) -> bool {
        self.draft.swap_front || !self.draft.invert.is_empty()
    }

    /// The draft as an output entry: the channel check's switch is turned on when the speakers
    /// part was actually changed in this visit (a fresh check), but a profile-only, delay-only or
    /// room-only calibration never forces `speakers_on` on, and a carefully saved switch-off of
    /// the channel check stays off.
    fn output_entry(&self) -> OutputCalibration {
        let mut entry = self.draft.clone();
        let speakers_changed = self.saved.as_ref().is_none_or(|saved| {
            saved.swap_front != entry.swap_front
                || saved.invert != entry.invert
                || saved.levels_db != entry.levels_db
        });
        entry.speakers_on = entry.speakers_on || (has_speakers(&entry) && speakers_changed);
        entry
    }

    fn preview(&self) -> Command {
        Command::Preview(Some(self.as_saved(self.output_entry())))
    }

    fn others(&self) -> Vec<&OutputCalibration> {
        self.context
            .table
            .iter()
            .filter(|entry| !entry.is_for(&self.device, &self.port))
            .collect()
    }

    /// A fair coin for the phase page's order (xorshift; no crate needed, nothing secret).
    fn coin(&mut self) -> bool {
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.random = x;
        x & 1 == 1
    }

    #[cfg(test)]
    pub(crate) fn set_seed(&mut self, seed: u64) {
        self.random = seed.max(1);
    }

    #[cfg(test)]
    pub(crate) const fn page(&self) -> OcPage {
        self.page
    }

    #[cfg(test)]
    pub(crate) const fn draft(&self) -> &OutputCalibration {
        &self.draft
    }

    #[cfg(test)]
    pub(crate) const fn step(&self) -> u8 {
        self.step
    }

    #[cfg(test)]
    pub(crate) const fn phase_offered(&self) -> bool {
        self.phase.offer
    }

    /// The inverted sound of the pair played last came first.
    #[cfg(test)]
    pub(crate) const fn inverted_first(&self) -> bool {
        self.phase.inverted_first
    }

    // ---- the view ---------------------------------------------------------------------------

    /// What the window draws.
    pub(crate) fn view(&self) -> OutputCalibrationView {
        let channels = self
            .layout
            .positions()
            .iter()
            .enumerate()
            .map(|(index, position)| {
                let level = position
                    .and_then(|position| self.draft.levels_db.get(position.name()).copied())
                    .unwrap_or(0.0);
                ChannelRow {
                    label: channel_label(position.map(Position::name), index),
                    heard: self.heard.get(index).copied().flatten(),
                    level_db: level,
                    lowest_db: position.map_or(-12.0, |position| *position.level_range().start()),
                    front: matches!(position, Some(Position::FrontLeft | Position::FrontRight)),
                    adjustable: position.is_some(),
                }
            })
            .collect();
        let left = self.level(Position::FrontLeft);
        let right = self.level(Position::FrontRight);
        let measure_view = (self.page == OcPage::Measure).then(|| self.measure_view());
        let can_next = match self.page {
            OcPage::Start => self.can_begin(),
            OcPage::Sides => self.sides_settled(),
            OcPage::Done => {
                self.timing_editable()
                    && (!(self.context.ask_socket && self.changes_polarity_or_sides())
                        || self.socket_ticked)
            }
            OcPage::Measure => measure_view.as_ref().is_some_and(|view| match view.stage {
                MeasureStage::Setup => false,
                MeasureStage::Timing => view.timing_can_next,
                MeasureStage::Bass => view.bass_can_next,
            }),
            _ => true,
        };
        let headphones = matches!(self.listener, Some(Listener::Headphones))
            || (self.listener.is_none()
                && suggested(&self.context.form_factor) == Some(Listener::Headphones));
        let message = if self.page == OcPage::Measure {
            self.measure_message()
        } else if self.page == OcPage::Hearing {
            self.hearing_message()
        } else if self.page == OcPage::Subwoofer {
            self.sub_message()
        } else if self.page == OcPage::MicFile {
            self.mic_file_message()
        } else if matches!(self.page, OcPage::Sweep | OcPage::Tone) {
            self.tuning_message()
        } else {
            // The calibration may have become unavailable after the check began (an effect that was
            // silent then says it is an older one): the last page says why "Save" is grey.
            let message = self.message.map(message_text);
            message.or_else(|| self.catalogue_message()).or_else(|| {
                (self.page == OcPage::Done)
                    .then(|| self.blocked_note())
                    .flatten()
                    .or_else(|| self.hearing_rests())
            })
        };
        let mut notes = self.notes();
        if self.timing_editable()
            && matches!(
                self.listener,
                Some(Listener::Headphones | Listener::BuiltIn)
            )
        {
            // The start page's disabled "Measure with a microphone…" says why (measurement is
            // only for separate speakers); the listening page's other answers do not silently
            // hide the reason.
            let line = measure_refusal_text(&MeasureRefusal::NotSeparateSpeakers);
            if !notes.contains(&line) {
                notes.push(line);
            }
        }
        OutputCalibrationView {
            device: self.context.name.clone(),
            page: self.page,
            saved: match self.page {
                OcPage::Done => self.draft_summary(),
                _ => self.saved.as_ref().and_then(summary),
            },
            saved_off: self.page != OcPage::Done
                && self
                    .saved
                    .as_ref()
                    .is_some_and(|entry| summary(entry).is_none()),
            channel_check: self
                .saved
                .as_ref()
                .filter(|entry| has_speakers(entry))
                .map(|entry| entry.speakers_on),
            profile: self
                .saved
                .as_ref()
                .filter(|entry| !entry.filters.is_empty())
                .map(|entry| entry.profile_on),
            others: self
                .others()
                .iter()
                .map(|entry| entry.name.clone())
                .collect(),
            notes,
            suggested: suggested(&self.context.form_factor),
            channels,
            current: self.current,
            playing: self.is_live(),
            can_louder: self.can_louder(),
            answerable: self.answerable(),
            message,
            offer_swap: self.offer_swap,
            phase_answerable: self.phase.played,
            phase_offer: self.phase.offer,
            centre_db: if left < 0.0 { -left } else { right },
            // One speaker by the answers, or a device of one channel.
            mono: self.mono || self.layout.len() == 1,
            sides_known: self.layout.front_pair().is_some(),
            socket_shared: self.context.ask_socket,
            speakers: matches!(
                self.listener,
                Some(Listener::SeparateSpeakers | Listener::BuiltIn)
            ),
            socket_tick: (self.page == OcPage::Done
                && self.context.ask_socket
                && self.changes_polarity_or_sides())
            .then_some(self.socket_ticked),
            can_next,
            measure_open: self.timing_editable()
                && matches!(self.listener, None | Some(Listener::SeparateSpeakers)),
            timing_room: !headphones,
            timing_only_headphones: headphones,
            timing_editable: self.timing_editable(),
            timing_blocked_note: self.blocked_note(),
            delay_switch: self
                .saved
                .as_ref()
                .filter(|entry| !entry.delays_ms.is_empty())
                .map(|entry| entry.timing_on),
            room_switch: self
                .saved
                .as_ref()
                .filter(|entry| !entry.room_cuts.is_empty())
                .map(|entry| entry.room_on),
            delays_page: (self.page == OcPage::Delays).then(|| self.delay_view()),
            measure_page: measure_view,
            offers: Offers {
                hearing: self.hearing_offered(),
                mic_file: self.mic_file_offered(),
                catalogue: self.catalogue_offered(),
                subwoofer: self.subwoofer_offered(),
                tuning: self.tuning_offered(),
            },
            hearing_switch: self.hearing_switch(),
            sweep_switch: self.part_switch(by_ear::Part::Sweep),
            tone_switch: self.part_switch(by_ear::Part::Tone),
            response_switch: self.response_switch(),
            hearing_page: (self.page == OcPage::Hearing).then(|| self.hearing_view()),
            mic_file_page: (self.page == OcPage::MicFile).then(|| self.mic_file_view()),
            catalogue_page: (self.page == OcPage::Catalogue).then(|| self.catalogue_view()),
            subwoofer_page: (self.page == OcPage::Subwoofer).then(|| self.subwoofer_view()),
            profile_page: (self.page == OcPage::Profile).then(|| self.profile_view()),
            sweep_page: (self.page == OcPage::Sweep).then(|| self.sweep_view()),
            tone_page: (self.page == OcPage::Tone).then(|| self.tone_view()),
        }
    }

    fn profile_view(&self) -> ProfileView {
        let saved = self
            .saved
            .as_ref()
            .is_some_and(|entry| !entry.filters.is_empty());
        let mut view = ProfileView {
            comparing: self.comparing,
            saved,
            speakers_too: self.context.ask_socket,
            note: self.blocked_note(),
            ..ProfileView::default()
        };
        if let Some(draft) = &self.profile {
            view.name.clone_from(&draft.name);
            view.by = catalogue::by_line(&draft.by);
            view.from_opra =
                draft.source == crossfx_ui::dialogs::output_calibration::catalogue::OPRA;
            view.curve.clone_from(&draft.curve);
            view.louder_db = draft.quieter_db;
            view.changed = !self.saved.as_ref().is_some_and(|entry| draft.is_in(entry));
        }
        view
    }

    fn level(&self, position: Position) -> f32 {
        self.draft
            .levels_db
            .get(position.name())
            .copied()
            .unwrap_or(0.0)
    }

    /// Why no calibration plays now, whatever is saved.
    fn blocked_note(&self) -> Option<String> {
        if self.context.original_sound {
            Some(tr(ORIGINAL_SOUND))
        } else if self.context.effect_outdated {
            Some(tr(EFFECT_OUTDATED))
        } else {
            None
        }
    }

    /// Whether the channel check can start: its sounds would be heard.
    fn can_begin(&self) -> bool {
        !self.layout.is_empty() && self.silent_note().is_none()
    }

    /// Why no test sound plays now: no calibration does ([`Self::blocked_note`]), or the output is
    /// not CrossFX's for the moment, which leaves what is saved to be edited.
    fn silent_note(&self) -> Option<String> {
        self.blocked_note().or_else(|| {
            if self.context.power_off {
                Some(tr(POWER_OFF))
            } else if self.context.output_busy {
                Some(tr(REFUSAL_OUTPUT_BUSY))
            } else {
                None
            }
        })
    }

    fn notes(&self) -> Vec<String> {
        let mut notes: Vec<String> = self.silent_note().into_iter().collect();
        if let Some(product) = &self.context.processed_by
            && !product.is_empty()
        {
            notes.push(tr_args(PROCESSED_BY, &[product]));
        }
        if self.context.balance_off_centre {
            notes.push(tr(BALANCE_OFF_CENTRE));
        }
        notes
    }

    /// What the check will save, in words; `None` when it changes nothing.
    fn draft_summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.draft.swap_front {
            parts.push(tr(SIDES_SWAPPED));
        }
        for key in &self.draft.invert {
            let index = Position::parse(key).and_then(|position| self.layout.index_of(position));
            let label = channel_label(Some(key), index.unwrap_or(0));
            parts.push(tr_args(POLARITY_CORRECTED, &[&label]));
        }
        for (key, db) in &self.draft.levels_db {
            let index = Position::parse(key).and_then(|position| self.layout.index_of(position));
            let label = channel_label(Some(key), index.unwrap_or(0));
            parts.push(format!("{label}: {}", decibels(*db)));
        }
        if self.draft.timing_on && !self.draft.delays_ms.is_empty() {
            parts.push(tr(SWITCH_DELAY));
        }
        if self.draft.room_on && !self.draft.room_cuts.is_empty() {
            parts.push(tr(SWITCH_ROOM));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }
}

/// The timing burst groups of `layout`: the front pair first when both are there, then every
/// other named position except `Lfe` and `Mono`. Every group starts with one fixed reference
/// channel (Front left when the layout has it, else the first measured position); further
/// positions follow up to three slots per burst. Because the reference is measured in every
/// capture, levels and arrivals from all groups share one common anchor and timeline, and a
/// group is never a lone position with zero scale of its own.
fn timing_groups(layout: Layout) -> Vec<[Option<Position>; 3]> {
    let mut positions: Vec<Position> = Vec::new();
    let slots = layout.positions();
    if let Some((left, right)) = layout.front_pair()
        && let (Some(Some(left)), Some(Some(right))) = (slots.get(left), slots.get(right))
    {
        positions.push(*left);
        positions.push(*right);
    }
    for position in slots.iter().flatten().copied() {
        if matches!(position, Position::Lfe | Position::Mono) || positions.contains(&position) {
            continue;
        }
        positions.push(position);
    }
    let Some(&reference) = positions.first() else {
        return Vec::new();
    };
    let mut remaining = positions[1..].iter().copied();
    let mut groups = Vec::new();
    loop {
        let mut group = [None; 3];
        group[0] = Some(reference);
        let mut full = true;
        for slot in group.iter_mut().skip(1) {
            match remaining.next() {
                Some(position) => *slot = Some(position),
                None => {
                    full = false;
                    break;
                }
            }
        }
        groups.push(group);
        if !full || remaining.len() == 0 {
            break;
        }
    }
    groups
}

/// The entry for the device as the window starts it: the saved one's speakers part, or none.
fn fresh_draft(
    device: &str,
    port: &str,
    saved: Option<&OutputCalibration>,
    name: &str,
) -> OutputCalibration {
    let mut draft = saved
        .cloned()
        .unwrap_or_else(|| OutputCalibration::new(device, port));
    if draft.name.is_empty() {
        name.clone_into(&mut draft.name);
    }
    draft
}

/// What is saved for a device, in the window's words; `None` for nothing that plays.
fn summary(entry: &OutputCalibration) -> Option<String> {
    let mut parts = Vec::new();
    if entry.speakers_on && entry.speaker_spec().ok().flatten().is_some() && has_speakers(entry) {
        parts.push(tr(CHANNEL_CHECK));
    }
    if entry.profile_on && !entry.filters.is_empty() {
        let profile = if entry.profile.is_empty() {
            tr(HEADPHONE_PROFILE)
        } else {
            format!("{}: {}", tr(HEADPHONE_PROFILE), entry.profile)
        };
        parts.push(profile);
    }
    if entry.timing_on && !entry.delays_ms.is_empty() {
        parts.push(tr(SWITCH_DELAY));
    }
    if entry.room_on && !entry.room_cuts.is_empty() {
        parts.push(tr(SWITCH_ROOM));
    }
    parts.extend(hearing::summary(entry));
    parts.extend(mic_file::summary(entry));
    parts.extend(by_ear::summary(entry));
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// [`Wizard::bass_marker_conflicts`] for `positions`.
fn marker_conflicts(positions: &[Option<BassPosition>], place: usize, marker_db: f32) -> bool {
    if !marker_db.is_finite() || marker_db <= -119.0 {
        return true;
    }
    let mut markers: Vec<f32> = positions
        .iter()
        .enumerate()
        .filter(|(index, position)| *index != place && position.is_some())
        .filter_map(|(_, position)| position.as_ref().map(|position| position.marker_db))
        .filter(|marker| marker.is_finite())
        .collect();
    if markers.is_empty() {
        return false;
    }
    markers.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = markers[markers.len() / 2];
    (marker_db - median).abs() > MAX_POSITION_MARKER_DB as f32
}

/// Whether `entry` keeps anything of the speakers: a swap, a polarity, a level.
fn has_speakers(entry: &OutputCalibration) -> bool {
    entry.swap_front || !entry.invert.is_empty() || !entry.levels_db.is_empty()
}

/// What Settings ▸ Audio's button says of the device in its tooltip: what plays, that what is
/// saved is switched off, or that nothing is. Unlike [`OutputCalibration::summary`], which
/// `--status` uses, this is the window's simpler wording: it names the delay switch whenever
/// delays are stored and switched on, even when they are equal across the layout and the lane
/// normalises them to none.
pub(crate) fn tooltip(table: &[OutputCalibration], device: &str, port: &str) -> String {
    match crossfx_core::calibration::find(table, device, port) {
        Some(entry) => summary(entry).unwrap_or_else(|| tr(SAVED_OFF)),
        None => tr(NOTHING_SAVED),
    }
}

/// The listener a device's own type suggests: an outline, never a choice (design §5.2).
fn suggested(form_factor: &str) -> Option<Listener> {
    let kind = form_factor.to_ascii_lowercase();
    (kind.contains("headphone") || kind.contains("headset")).then_some(Listener::Headphones)
}

fn message_text(message: Message) -> String {
    match message {
        Message::TurnUp => tr(TURN_UP),
        Message::Silent { subwoofer: false } => tr(SEEMS_SILENT),
        Message::Silent { subwoofer: true } => {
            format!("{} {}", tr(SEEMS_SILENT), tr(NO_SUBWOOFER))
        }
        Message::Swapped => tr(SWAPPED),
        Message::DoNotMatch => tr(DO_NOT_MATCH),
        Message::Muted => tr(SOUND_MUTED),
        Message::AboveFull => tr(ABOVE_FULL),
        Message::CouldNotPlay => tr(COULD_NOT_PLAY),
        Message::EffectOutdated => tr(EFFECT_OUTDATED),
        Message::TooMany => tr(TOO_MANY),
        Message::LargeDifference => tr(LARGE_DIFFERENCE),
        Message::Profile(problem) => match problem {
            ProfileProblem::File(Refusal::Line(line)) => {
                tr_args(LINE_NOT_SUPPORTED, &[&line.to_string()])
            }
            ProfileProblem::File(Refusal::GraphicEq) => tr(GRAPHIC_EQ),
            ProfileProblem::File(Refusal::TooManyFilters) => tr_args(
                TOO_MANY_FILTERS,
                &[&crossfx_core::calibration::MOST_FILTERS.to_string()],
            ),
            ProfileProblem::File(Refusal::NotAProfile) => tr(NOT_A_PROFILE),
            ProfileProblem::LowersTooMuch => tr(LOWERS_TOO_MUCH),
            ProfileProblem::Unreadable => tr(COULD_NOT_READ),
        },
    }
}

/// A seed for the phase page's coin from the clock: different at each opening.
fn seed(now: Instant) -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    let elapsed = now.elapsed().subsec_nanos();
    (u64::from(nanos) ^ (u64::from(std::process::id()) << 32) ^ u64::from(elapsed)) | 1
}

#[cfg(test)]
mod tests;
