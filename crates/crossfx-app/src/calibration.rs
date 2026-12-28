//! The microphone calibration wizard's state machine (0.4.0 design §8, U9 of the review of the
//! original's changes).
//!
//! The wizard in `crossfx_ui::dialogs::calibration` only draws; this is what times it and turns
//! what the input lane measured into a voice preset:
//!
//! ```text
//! Intro ─Start─► Waking ─delivering─► Silence 3 s ─► Speech 5 s ─► Loud 2 s ─► Analysing ─► Result
//!                  │ 5 s                 │               │             │                      │
//!                  └───────────────────► Failed ◄────────┴─────────────┘      Retry ◄─────────┘
//! ```
//!
//! **Waking.** Start asks the engine to hold the microphone open ([`Command::KeepInputAwake`]):
//! the input lane's capture is passive while nobody records from CrossFX (Input), and a Bluetooth
//! headset only switches to its microphone profile when something does. Nothing is measured until
//! the lane is attached to a microphone and processing, and delivers something other than digital
//! zeros: a headset carries them until its profile switch has finished. Five seconds without a microphone or
//! without buffers is a failure that says what was missing. Five seconds of zeros are one for a
//! microphone known to be a Bluetooth one; any other may have a hardware gate, and is measured after
//! two and a half ([`ZEROS_WAIT`]).
//!
//! **Measuring.** Each timed phase zeroes the input lane's capture accumulators on entry
//! ([`Command::ResetCaptureStats`]) and reads them on exit — frames, sum of squares, peak, the
//! share of rumble and clipped samples, all taken *before* the voice chain, so the preset running
//! now does not colour the measurement. The silence phase's floor is its quietest ten-millisecond
//! block, digital zeros left out, which the lane also restarts on each reset.
//!
//! **Playback.** Sound from the speakers during the silence or the speech is measured as the room or
//! the voice. The wizard says so when it noticed some ([`Advice::Playing`]), and never stops for it:
//! the host only knows what the computer plays, not what the microphone hears of it.
//!
//! **Release.** The microphone is let go as soon as nothing more is to be measured: on the way to
//! Analysing, on every failure, and on Cancel, whatever the phase. [`CalibrationState`] keeps the
//! request paired itself — at most one hold outstanding, released exactly once — so a host that
//! carries out every [`Command`] it is handed cannot leave a microphone held.
//!
//! **Advice.** A microphone too quiet for the makeup to reach the target, or distorted in the loud
//! phase, has a sentence of its own under the result ([`Advice`]): no preset puts that right, and
//! CrossFX never writes a real device's level.
//!
//! **Result.** [`Recommendation`] holds the formulas of design §8. Applying it — writing the user
//! voice preset `Calibrated — <device>` and selecting it — is the controller's
//! ([`crate::App::handle_calibration`]), since that is where the preset store is.
//!
//! Pure: no clock, no engine, no store. The host passes the time and a snapshot of the input lane
//! ([`Lane`]) to every call, which is what lets the tests script a whole run from a table of
//! meter readings.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::messages::Meters;
use crossfx_core::{DenoiseLevel, Detection, limits};
use crossfx_preset::input::{Compressor, DeEsser, Denoise, Gate, InputPreset};
use crossfx_ui::dialogs::{CalibrationPhase, CalibrationResultView, CalibrationView};

use crate::app::FORBIDDEN_PRESET_NAME_CHARS;

/// How long the input lane has, after Start, to be attached to a microphone and processing. A
/// Bluetooth headset switching to its hands-free profile takes one to two seconds.
pub const WAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long after Start a microphone not known to be a Bluetooth one is waited for while it sends
/// digital zeros. Less than the three seconds the page asks the user to be quiet for: from one with
/// a gate the first sound is the user's own, and is not to be taken for the room.
pub const ZEROS_WAIT: Duration = Duration::from_millis(2500);

/// How long "Analysing…" stays up. The arithmetic takes microseconds; a page that flashed past
/// in one frame would read as a glitch between the last measurement and the result.
pub const ANALYSIS_TIME: Duration = Duration::from_millis(500);

/// What a level with nothing in it reads as, in dBFS: the bottom of every conversion here, so a
/// silent phase is a number the formulas and the settings file can carry rather than `-inf`.
pub const SILENT_DB: f32 = -120.0;

/// A level at or under this is digital zeros, not a room: the input lane's levels stop at
/// −100 dBFS, so only a capture of exact zeros gets there.
pub const DIGITAL_SILENCE_DB: f32 = -100.0;

/// How far under the silence phase's RMS the floor may be put. The floor is the phase's quietest
/// ten-millisecond block, and in a steady room every block is within a decibel or two of the RMS:
/// one further down than this is a quiet moment in a room that is not steady — a fan between
/// cycles — rather than the room a gate has to stay closed on.
pub const FLOOR_SPREAD_DB: f32 = 6.0;

/// How far over the floor the speech phase has to be for there to have been speech in it. Its
/// RMS averages the pauses in, so real speech is 15 to 30 dB over a quiet room.
pub const SPEECH_MARGIN_DB: f32 = 6.0;

/// The share of the loud phase's samples that may clip before the ceiling comes down (0.1 %).
pub const CLIPPING_LIMIT: f32 = 0.001;

/// The share of the silence's energy that may lie between 42 and 133 Hz before the high-pass goes
/// up to 120 Hz: more than this is rumble — a desk, a fan, traffic — that an 80 Hz corner lets
/// through. A room's own noise (pink) has a fifth of its energy there; a hum 8 dB under it brings
/// it here. Where Windows' echo canceller stands in front, [`LOW_BAND_LIMIT_BEHIND_CANCELLER`]
/// holds instead. The reference cases are `crossfx_dsp`'s (`input::capture`).
pub const LOW_BAND_LIMIT: f32 = 0.25;

/// [`LOW_BAND_LIMIT`] for a silence heard behind the echo canceller of the Windows microphone
/// lane, the default there: its high-pass (AEC3's) has taken most of 42 to 80 Hz out first, so a
/// room reads half its share (0.09) and a fan's 100 Hz hum 6 dB over it 0.27 instead of 0.33. A
/// 50 Hz hum is gone by then, and needs no higher corner.
pub const LOW_BAND_LIMIT_BEHIND_CANCELLER: f32 = 0.18;

/// The high-pass in a room without rumble, and in one with it where the voice leaves room for it.
const OPEN_HIGHPASS_HZ: f32 = 80.0;
const RUMBLE_HIGHPASS_HZ: f32 = 120.0;

/// How far under the voice's pitch, its median over the speech, the high-pass stays: a sentence
/// goes about a fifth under its median, and a corner at 0.75 of the pitch is still under that.
pub const HIGHPASS_UNDER_PITCH: f32 = 0.75;

/// Rumble this far under the voice in the same band is masked while there is speech, and gated
/// while there is none: nothing of a low voice is given up for it.
pub const RUMBLE_MASKED_DB: f32 = 20.0;

/// A hum nearer than this under the speech is loud enough to be taken for the voice, and one nearer
/// than the second to spoil its pitch.
const HUM_AS_VOICE_DB: f32 = 10.0;
const HUM_IN_VOICE_DB: f32 = 16.0;

/// How long something has to play in the silence or in the speech before the wizard mentions it.
/// A notification's sound is shorter, and the quietest block is deaf to it.
pub const PLAYING_LIMIT: Duration = Duration::from_millis(700);

/// The most one look at the lane counts for of [`PLAYING_LIMIT`]: the window may have stood still.
const PLAYING_STEP: Duration = Duration::from_millis(100);

/// The speech level a calibrated preset aims for after its compressor, dBFS RMS.
pub const TARGET_RMS_DB: f32 = -18.0;

/// What the compressor is expected to take off speech that sits 6 dB over its threshold at 3:1.
pub const EXPECTED_COMPRESSION_DB: f32 = 4.0;

/// The makeup is held to this either way: a microphone that needs more is misconfigured in the
/// mixer, and the wizard should not hide it (the original's #505 asked for ±18).
pub const MAKEUP_LIMIT_DB: f32 = 18.0;

/// How much makeup may be missing at that limit before the wizard calls the microphone too quiet:
/// from −38 dBFS of speech down. Nearer the limit the voice is only a little under the target, and
/// many good microphones captured without Windows' processing are there.
pub const MISSING_MAKEUP_DB: f32 = 6.0;

/// The speaking level the limits for the room are written for, dBFS RMS: a desk microphone at a
/// normal level. The floor is judged as it would stand under speech at this level, so a room
/// gets the same answer whatever the microphone's gain.
pub const REFERENCE_SPEECH_DB: f32 = -28.0;

/// The compressor's ratio in every calibrated preset.
pub const COMPRESSOR_RATIO: f32 = 3.0;

/// The shipped voice presets a calibration starts from.
pub const HEADSET: &str = "Headset";
pub const LAPTOP_MIC: &str = "Laptop Mic";
pub const CLEAN_VOICE: &str = "Clean Voice";

/// The high-pass the shipped preset `name` has: the calibrated one is never under it. Headset's is
/// the point of that preset, against the proximity effect and plosives.
fn shipped_highpass_hz(name: &str) -> f32 {
    match name {
        HEADSET => 120.0,
        LAPTOP_MIC => 85.0,
        _ => 80.0,
    }
}

// =============================================================================================
// What the host tells the machine, and what the machine asks of the host
// =============================================================================================

/// What the device says it is, where that decides which shipped preset fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MicrophoneKind {
    /// A microphone, and no more is known: the measurement decides.
    #[default]
    Unknown,
    /// On a headset, near the mouth.
    Headset,
    /// In the computer's own case, an arm's length away.
    BuiltIn,
}

/// A microphone as the input lane is attached to it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Microphone {
    /// `node.name`: what a change of microphone is noticed by, and what the settings record keeps.
    pub node_name: String,
    /// `node.description`: what the wizard shows and the preset is named after.
    pub description: String,
    /// Windows' endpoint is on a Bluetooth link. Read [`Self::is_bluetooth`].
    pub bluetooth: bool,
    pub kind: MicrophoneKind,
}

impl Microphone {
    /// Whether this is a Bluetooth microphone: on Windows by its endpoint's bus, on Linux by its
    /// name, a node the bluez5 plugin or WirePlumber's loopback in front of it made
    /// (`bluez_input.<address>…`, and PulseAudio's `bluez_source.…`). Both generations of
    /// WirePlumber name the node this way, and the name is the one property every Bluetooth
    /// microphone has.
    #[must_use]
    pub fn is_bluetooth(&self) -> bool {
        self.bluetooth || self.node_name.starts_with("bluez_")
    }
}

/// How the microphone is captured, for the record: a preset calibrated on one capture does not fit
/// another (`CalibrationRecord::capture_changed`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Capture {
    /// Without Windows' own processing; `None` on Linux.
    pub raw: Option<bool>,
    /// The device's level in the system, dB; `None` where it is not known.
    pub level_db: Option<f32>,
}

/// The input lane as the host sees it at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Lane<'a> {
    /// What the lane is attached to — `node.name` and description — or `None` while it has no
    /// microphone.
    pub microphone: Option<(&'a str, &'a str)>,
    /// What else is known of that microphone.
    pub bluetooth: bool,
    pub kind: MicrophoneKind,
    pub capture: Capture,
    /// Whether the engine says buffers are flowing through the lane.
    pub processing: bool,
    /// The lane's channel count, for the share of *samples* that clipped.
    pub channels: u16,
    /// The lane's latest meters.
    pub meters: &'a Meters,
    /// The computer plays something the microphone can hear.
    pub playing: bool,
    /// The noise suppression the settings pin, whatever the preset says.
    pub pinned_denoise: Option<DenoiseLevel>,
    /// The capture APO path facts (`None` outside that path).
    pub capture_apo: Option<CaptureApo>,
}

impl Lane<'_> {
    fn is_on(&self, microphone: &Microphone) -> bool {
        self.microphone
            .is_some_and(|(node, _)| node == microphone.node_name)
    }

    fn microphone(&self) -> Option<Microphone> {
        self.microphone.map(|(node, description)| Microphone {
            node_name: node.to_owned(),
            description: description.to_owned(),
            bluetooth: self.bluetooth,
            kind: self.kind,
        })
    }
}

/// The capture APO ("CrossFX microphone") path facts the wizard needs (plan 3.2): whether the
/// resolved microphone path is the capture APO, and whether the selected microphone supports RAW
/// processing (`None` when unknown -> treated as not RAW, so the blob is disengaged first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureApo {
    /// The microphone path is the capture APO (no cable installed).
    pub active: bool,
    /// `RawProcessingSupported` of the selected microphone.
    pub raw_supported: Option<bool>,
}

/// What the host has to do for the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Send `UiToAudio::KeepInputAwake`.
    KeepInputAwake(bool),
    /// Send `UiToAudio::CaptureMeasurement(bool)` (capture APO path only): `true` while this
    /// wizard run wants the capture-only measurement stream, `false` when the run ends
    /// (analysing, failure, Cancel). Deliberately separate from `KeepInputAwake`, for
    /// which that path shows the live meters of the processed microphone: this one is measured.
    CaptureMeasurement(bool),
    /// Send `DspEvent::ResetCaptureStats` to the input lane.
    ResetCaptureStats,
    /// Send `UiToAudio::HoldCaptureApo { token, hold }` (capture APO path only): `hold = true`
    /// disengages the capture blob and waits for a fresh non-processing acknowledgement with a
    /// new lock counter; `hold = false` releases the hold so the blob engages again once.
    HoldCaptureApo {
        /// The wizard's run token.
        token: u64,
        /// `true` to disengage and hold; `false` to release.
        hold: bool,
    },
}

/// Why a run failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The input lane was attached to nothing for the whole wake-up.
    NoMicrophone,
    /// Attached, but nothing flowed through the lane in the wake-up's five seconds.
    NotStarted,
    /// A phase captured nothing, or the lane stopped, or a Bluetooth microphone handed over
    /// nothing but digital zeros — a headset still in its music profile — through the wake-up
    /// or the silence.
    NoSignal,
    /// The speech phase was no louder than the silence.
    NoSpeech,
    /// The lane moved to another microphone, or lost its microphone, in the middle of a run.
    MicrophoneChanged,
    /// The capture APO's disengage acknowledgement stayed `Processing` with the old lock
    /// counter: another program holds the microphone graph (plan 3.2).
    MicrophoneInUse,
    /// No fresh acknowledgement with a new lock counter arrived within the bound: the wizard
    /// never measures in doubt.
    CouldNotConfirmUnprocessed,
}

impl Failure {
    /// The reason, in the interface's language.
    #[must_use]
    pub fn text(self) -> String {
        tr(match self {
            Self::NoMicrophone => "No microphone is selected.",
            Self::NotStarted => "The microphone sent no sound within 5 seconds.",
            Self::NoSignal => "The microphone delivered no signal.",
            Self::NoSpeech => "No speech was heard. Speak closer to the microphone.",
            Self::MicrophoneChanged => "The microphone changed during the measurement.",
            Self::MicrophoneInUse => {
                "Another program is using the microphone. Close it and try again."
            }
            Self::CouldNotConfirmUnprocessed => {
                "CrossFX could not confirm that the microphone's sound is unprocessed. Try again."
            }
        })
    }
}

// =============================================================================================
// Measurements and the recommendation
// =============================================================================================

/// One phase's capture accumulators, as read on its way out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub frames: u64,
    /// RMS over the phase, dBFS, never under [`SILENT_DB`].
    pub rms_db: f32,
    /// Largest sample, dBFS, never under [`SILENT_DB`].
    pub peak_db: f32,
    /// Clipped samples (not frames).
    pub clipped: u64,
    /// The share of the energy that is rumble, `0.0..=1.0`.
    pub low_share: f32,
    /// Whether that share was heard behind the echo canceller's high-pass.
    pub low_cancelled: bool,
    /// The pitch of the voice heard, hertz; `None` where there was too little of one.
    pub pitch_hz: Option<f32>,
    /// Whether that may be a half or a third of the voice's pitch.
    pub pitch_doubtful: bool,
    /// The phase's quietest ten-millisecond block with anything in it, RMS in dBFS; −100 when
    /// every block was digital zeros.
    pub quietest_db: f32,
}

impl Reading {
    /// The accumulators in `meters`, which have counted since the phase's reset.
    #[must_use]
    pub fn of(meters: &Meters) -> Self {
        let rms_db = if meters.capture_frames == 0 {
            SILENT_DB
        } else {
            power_db(meters.capture_sum_squares / meters.capture_frames as f64)
        };
        Self {
            frames: meters.capture_frames,
            rms_db,
            peak_db: amplitude_db(meters.capture_peak),
            clipped: meters.capture_clipped,
            low_share: meters.capture_low_share,
            low_cancelled: meters.capture_low_cancelled,
            pitch_hz: (meters.capture_pitch_hz > 0.0).then_some(meters.capture_pitch_hz),
            pitch_doubtful: meters.capture_pitch_doubtful,
            quietest_db: meters.capture_floor_db,
        }
    }
}

/// `10·log10` of a mean square, held to `SILENT_DB..=+20` dB so nothing downstream sees `-inf`.
fn power_db(mean_square: f64) -> f32 {
    if mean_square.is_finite() && mean_square > 0.0 {
        ((10.0 * mean_square.log10()) as f32).clamp(SILENT_DB, 20.0)
    } else {
        SILENT_DB
    }
}

/// `20·log10` of an amplitude, held the same way.
fn amplitude_db(amplitude: f32) -> f32 {
    power_db(f64::from(amplitude) * f64::from(amplitude))
}

/// The room's floor from the silence phase: its quietest block, held between the phase's RMS and
/// [`FLOOR_SPREAD_DB`] under it.
///
/// The RMS alone would take a cough in the silence for the room, and the quietest block — deaf
/// to a cough — alone would take one quiet moment of an unsteady room for all of it. Each covers
/// the other's blind spot. The block is the phase's own: the lane's running floor estimator,
/// which this used to read, is still climbing out of whatever silence came before the phase at
/// half a decibel a second — a Bluetooth headset's zeros before its profile switch, a hardware
/// mute lifted just before Start — and put the floor the whole six decibels under the room.
#[must_use]
pub fn floor_db(silence: &Reading) -> f32 {
    let quietest = if silence.quietest_db.is_finite() {
        silence.quietest_db
    } else {
        silence.rms_db
    };
    quietest
        .max(silence.rms_db - FLOOR_SPREAD_DB)
        .min(silence.rms_db)
}

/// How far the voice in `speech` stands over the rumble in `silence`, both in the rumble's band.
/// The speech phase heard the rumble too, so that comes off first.
fn voice_over_rumble_db(silence: &Reading, speech: &Reading) -> Option<f32> {
    if silence.low_cancelled != speech.low_cancelled {
        return None;
    }
    let low = |reading: &Reading| {
        10.0_f64.powf(f64::from(reading.rms_db) / 10.0) * f64::from(reading.low_share)
    };
    let rumble = low(silence);
    let voice = (low(speech) - rumble).max(0.0);
    Some(power_db(voice) - power_db(rumble))
}

/// The voice's pitch in `speech`, unless the room may have made it: rumble that is loud enough gives
/// a high voice a hum's own pitch, or a half or a third of the voice's.
fn voice_pitch_hz(silence: &Reading, speech: &Reading) -> Option<f32> {
    let pitch = speech.pitch_hz?;
    let under_speech_db = speech.rms_db - (silence.rms_db + power_db(f64::from(silence.low_share)));
    let is_the_hums = under_speech_db < HUM_AS_VOICE_DB
        && silence
            .pitch_hz
            .is_some_and(|hum| (pitch / hum).log2().abs() < 0.1);
    let is_a_part = speech.pitch_doubtful && under_speech_db < HUM_IN_VOICE_DB;
    (!is_the_hums && !is_a_part).then_some(pitch)
}

/// The high-pass for this room and this voice, before the shipped preset's own.
///
/// The voice is asked only where the room rumbles, and can only lower the corner: without a pitch
/// it is the room's alone, as it was before 1.3.3.
fn measured_highpass_hz(m: &Measurement) -> f32 {
    let limit = if m.low_band_cancelled {
        LOW_BAND_LIMIT_BEHIND_CANCELLER
    } else {
        LOW_BAND_LIMIT
    };
    if m.low_band_share <= limit {
        return OPEN_HIGHPASS_HZ;
    }
    let Some(pitch) = m.pitch_hz else {
        return RUMBLE_HIGHPASS_HZ;
    };
    // Whole steps of five: a person reads the preset file.
    let under_voice = (pitch * HIGHPASS_UNDER_PITCH / 5.0).floor() * 5.0;
    if under_voice >= RUMBLE_HIGHPASS_HZ {
        // The corner costs this voice nothing.
        RUMBLE_HIGHPASS_HZ
    } else if m
        .voice_over_rumble_db
        .is_some_and(|db| db >= RUMBLE_MASKED_DB)
    {
        OPEN_HIGHPASS_HZ
    } else {
        under_voice.max(OPEN_HIGHPASS_HZ)
    }
}

/// Everything a calibration measured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measurement {
    /// The room's floor ([`floor_db`]), dBFS.
    pub floor_db: f32,
    /// The silence phase's RMS, dBFS.
    pub silence_rms_db: f32,
    /// The share of the silence that is rumble ([`LOW_BAND_LIMIT`]).
    pub low_band_share: f32,
    /// Whether the silence was heard behind the echo canceller's high-pass
    /// ([`LOW_BAND_LIMIT_BEHIND_CANCELLER`]).
    pub low_band_cancelled: bool,
    /// How far the voice stands over that rumble in the rumble's own band, dB; `None` where the
    /// two were not heard alike, one of them behind the canceller.
    pub voice_over_rumble_db: Option<f32>,
    /// The pitch of the speech, hertz, where it has one.
    pub pitch_hz: Option<f32>,
    /// The speech phase's RMS, pauses and all, dBFS.
    pub speech_rms_db: f32,
    /// The speech phase's peak, dBFS.
    pub speech_peak_db: f32,
    /// The loud phase's clipped samples over all its samples, `0.0..=1.0`.
    pub clipped_ratio: f32,
}

/// What only the user can put right, at the microphone or in the system's sound settings. The
/// wizard shows one such sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advice {
    /// At least [`MISSING_MAKEUP_DB`] of makeup are missing at its limit.
    TooQuiet,
    /// More of the loud phase clipped than [`CLIPPING_LIMIT`]: the distortion is in the signal
    /// before the voice chain, which cannot take it out.
    Distorted,
    /// No speech was heard, at a level so low that it may have been there.
    NothingHeard,
    /// The computer played something during the silence or the speech.
    Playing,
}

impl Advice {
    /// The sentence, in the interface's language.
    #[must_use]
    pub fn text(self) -> String {
        tr(match self {
            Self::TooQuiet => {
                "The microphone is too quiet. Raise its level in the sound settings or speak \
                 closer to it, then measure again."
            }
            Self::Distorted => {
                "Loud speech is distorted. Turn down the gain on the microphone or its level in \
                 the sound settings, then measure again."
            }
            Self::NothingHeard => {
                "If you did speak, raise the microphone's level in the sound settings and try again."
            }
            Self::Playing => {
                "Sound was playing on the computer during the measurement. Pause it and measure \
                 again."
            }
        })
    }

    /// Whether the microphone's page in the system's settings is where it is put right.
    #[must_use]
    pub const fn is_about_the_level(self) -> bool {
        !matches!(self, Self::Playing)
    }

    /// What a finished run calls for. Playback goes first: the other numbers may be its own. Then
    /// distortion: a microphone that clips must not be turned up, however quiet the normal speech
    /// was.
    fn on_result(m: &Measurement, played: bool) -> Option<Self> {
        if played {
            Some(Self::Playing)
        } else if m.clipped_ratio > CLIPPING_LIMIT {
            Some(Self::Distorted)
        } else {
            is_too_quiet(m.speech_rms_db).then_some(Self::TooQuiet)
        }
    }
}

/// The makeup that brings speech at `speech_db` to [`TARGET_RMS_DB`] after the compressor, before
/// it is held to [`MAKEUP_LIMIT_DB`].
fn wanted_makeup_db(speech_db: f32) -> f32 {
    TARGET_RMS_DB - (speech_db - EXPECTED_COMPRESSION_DB)
}

/// Whether speech at `speech_db` needs at least [`MISSING_MAKEUP_DB`] more than the makeup gives.
fn is_too_quiet(speech_db: f32) -> bool {
    wanted_makeup_db(speech_db) - MAKEUP_LIMIT_DB >= MISSING_MAKEUP_DB
}

/// What a noise suppression level surely takes off a steady room before the gate hears it, dB. The
/// least measured on the voice chain with white, pink and fan noise at −30 to −60 dBFS, its worst
/// tenth of a second; on most noise it is far more.
const fn sure_suppression_db(level: DenoiseLevel) -> f32 {
    match level {
        DenoiseLevel::Off => 0.0,
        DenoiseLevel::Light => 3.0,
        DenoiseLevel::Medium => 5.0,
        DenoiseLevel::Strong => 8.0,
    }
}

/// What the wizard suggests, with the formulas of design §8.
#[derive(Debug, Clone, PartialEq)]
pub struct Recommendation {
    /// The shipped voice preset the calibrated one is written over.
    pub preset: &'static str,
    pub highpass_hz: f32,
    pub gate_threshold_db: f32,
    pub compressor_threshold_db: f32,
    pub compressor_ratio: f32,
    pub makeup_db: f32,
    /// The makeup before its limit, which the de-esser's threshold moves by: the limit is about
    /// the output, and the de-esser works on what the microphone delivers.
    pub wanted_makeup_db: f32,
    pub ceiling_db: f32,
    pub denoise: DenoiseLevel,
    /// The level the settings pin: what runs, and what the result shows, in place of
    /// [`Self::denoise`], which the preset keeps for the day the pin goes.
    pub pinned_denoise: Option<DenoiseLevel>,
}

impl Recommendation {
    /// Work out the recommendation from what was measured on a microphone of `kind`, with the
    /// noise suppression `pinned_denoise` pins in the settings.
    ///
    /// Whole decibels, since a person reads the preset file: the gate rounded *up*, so it never
    /// comes nearer the floor than the four decibels the formula promises, the rest to the
    /// nearest. Each number is then held to the range the voice chain accepts.
    #[must_use]
    pub fn from_measurement(
        m: &Measurement,
        kind: MicrophoneKind,
        pinned_denoise: Option<DenoiseLevel>,
    ) -> Self {
        let floor = m.floor_db;
        let speech = m.speech_rms_db;
        // The room under the voice, not under full scale: the makeup lifts the two together.
        let room = floor + (REFERENCE_SPEECH_DB - speech);

        let preset = match kind {
            MicrophoneKind::Headset => HEADSET,
            MicrophoneKind::BuiltIn => LAPTOP_MIC,
            // A boom a few centimetres from the mouth has a low crest: the proximity effect fills
            // the pauses and the peaks never get far over the average.
            MicrophoneKind::Unknown if m.speech_peak_db - speech < 10.0 => HEADSET,
            MicrophoneKind::Unknown if room > -45.0 => LAPTOP_MIC,
            MicrophoneKind::Unknown => CLEAN_VOICE,
        };

        let denoise = if room < -60.0 {
            DenoiseLevel::Off
        } else if room < -50.0 {
            DenoiseLevel::Light
        } else if room < -40.0 {
            DenoiseLevel::Medium
        } else {
            DenoiseLevel::Strong
        };

        // Never under the preset's own.
        let highpass_hz = measured_highpass_hz(m).max(shipped_highpass_hz(preset));

        // Eight over the floor, backed off to twelve under speech for a quiet talker, but never
        // within four of the room as the gate hears it, which is behind the noise suppression: a
        // gate that opens on the room is worse than one that clips a soft syllable. With a pinned
        // level the weaker of the two counts, so that the gate still fits when the pin goes.
        let pinned = pinned_denoise.unwrap_or(denoise);
        let suppressed = sure_suppression_db(denoise).min(sure_suppression_db(pinned));
        let gate = (floor + 8.0)
            .min(speech - 12.0)
            .max(floor - suppressed + 4.0);
        let gate_threshold_db = clamp_to(gate.ceil(), &limits::GATE_THRESHOLD_DB);

        let compressor_threshold_db =
            clamp_to((speech - 6.0).round(), &limits::COMPRESSOR_THRESHOLD_DB);

        // Speech lands at −18 dBFS RMS after ~4 dB of compression.
        let wanted_makeup_db = wanted_makeup_db(speech).round();
        let makeup_db = wanted_makeup_db.clamp(-MAKEUP_LIMIT_DB, MAKEUP_LIMIT_DB);

        let ceiling_db = if m.clipped_ratio > CLIPPING_LIMIT {
            -6.0
        } else {
            -3.0
        };

        Self {
            preset,
            highpass_hz,
            gate_threshold_db,
            compressor_threshold_db,
            compressor_ratio: COMPRESSOR_RATIO,
            makeup_db,
            wanted_makeup_db,
            ceiling_db,
            denoise,
            pinned_denoise,
        }
    }

    /// `base` — the shipped preset named by [`Self::preset`] — with the recommended numbers
    /// written over it, as `name`.
    ///
    /// What the wizard does not measure stays the preset's: the high-pass order, the equalizer,
    /// the chain, the gate's and the compressor's timing. The gate and the compressor are switched
    /// on whatever the base said, with RMS detection, since that is what the thresholds were
    /// measured as. The high-pass is never under the base's. The de-esser's threshold is an
    /// absolute level before the makeup, so it moves with the voice: the base's was chosen for the
    /// level its own makeup suits, and is kept there. A denoiser at the level the base already had
    /// keeps the base's tuning of it, and while one runs its voice probability holds the gate open.
    #[must_use]
    pub fn preset(&self, base: InputPreset, name: &str, description: String) -> InputPreset {
        let defaults = InputPreset::default();
        let mut preset = base;
        preset.name = name.to_owned();
        preset.description = description;

        if preset.highpass_order == 0 {
            preset.highpass_order = defaults.highpass_order;
            preset.highpass_hz = self.highpass_hz;
        } else {
            preset.highpass_hz = preset.highpass_hz.max(self.highpass_hz);
        }

        let gate = preset.gate.take().or(defaults.gate);
        preset.gate = gate.map(|gate| Gate {
            threshold_db: self.gate_threshold_db,
            detection: Detection::Rms,
            ..gate
        });
        let compressor = preset.compressor.take().or(defaults.compressor);
        preset.compressor = compressor.map(|compressor| Compressor {
            threshold_db: self.compressor_threshold_db,
            ratio: self.compressor_ratio,
            detection: Detection::Rms,
            ..compressor
        });

        let shift_db = preset.makeup_db - self.wanted_makeup_db;
        preset.deesser = preset.deesser.take().map(|deesser| DeEsser {
            threshold_db: clamp_to(
                deesser.threshold_db + shift_db,
                &limits::DEESSER_THRESHOLD_DB,
            ),
            ..deesser
        });

        preset.makeup_db = self.makeup_db;
        preset.ceiling_db = self.ceiling_db;

        if preset.denoise_level() != self.denoise {
            let channels = preset.denoise_channels();
            preset.denoise = (self.denoise != DenoiseLevel::Off).then(|| Denoise {
                level: self.denoise,
                channels,
                ..Denoise::default()
            });
        }
        preset.rnnoise = self.denoise != DenoiseLevel::Off;
        preset.vad_gate |= preset.rnnoise
            || self
                .pinned_denoise
                .is_some_and(|level| level != DenoiseLevel::Off);
        preset
    }

    /// The recommendation as the wizard lists it, one translated line per setting.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let denoise = match self.pinned_denoise {
            Some(level) => tr_args(
                "Noise suppression: %s (set in Settings)",
                &[&tr(level.label())],
            ),
            None => tr_args("Noise suppression: %s", &[&tr(self.denoise.label())]),
        };
        vec![
            tr_args("High-pass %s", &[&format!("{:.0} Hz", self.highpass_hz)]),
            tr_args("Gate %s", &[&signed_db(self.gate_threshold_db)]),
            tr_args(
                "Compressor %s, ratio %s",
                &[
                    &signed_db(self.compressor_threshold_db),
                    &format!("{:.0}:1", self.compressor_ratio),
                ],
            ),
            tr_args("Makeup gain %s", &[&signed_db(self.makeup_db)]),
            tr_args("Ceiling %s", &[&signed_db(self.ceiling_db)]),
            denoise,
        ]
    }
}

/// `value` held to `range`.
fn clamp_to(value: f32, range: &std::ops::RangeInclusive<f32>) -> f32 {
    value.clamp(*range.start(), *range.end())
}

/// `+6 dB`, `−42 dB`, `0 dB`: whole decibels with a sign and a real minus, as a gain reads.
#[must_use]
pub fn signed_db(db: f32) -> String {
    let rounded = db.round();
    if rounded > 0.0 {
        format!("+{rounded:.0} dB")
    } else if rounded < 0.0 {
        format!("−{:.0} dB", -rounded)
    } else {
        "0 dB".to_owned()
    }
}

/// Process-wide unique capture-hold token: never repeats across wizard opens or retries (the
/// previous wizard's hold may still be winding down when a new one opens).
fn unique_hold_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    loop {
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        if token != 0 {
            return token;
        }
    }
}

/// The name of the voice preset a calibration of `description` writes: `Calibrated - <device>`.
///
/// Held to what a typed name may be — no character the name editor filters out, no control
/// characters, at most [`crate::app::MAX_PRESET_NAME_CHARS`] characters and
/// [`crossfx_preset::MAX_NAME_BYTES`] bytes — so the preset can be renamed, exported and copied to
/// the original FxSound for Windows like one the user named.
/// Not translated: a preset's name is written as it is in every language, like the shipped ones.
#[must_use]
pub fn calibrated_preset_name(description: &str) -> String {
    let cleaned: String = description
        .chars()
        .filter(|c| !FORBIDDEN_PRESET_NAME_CHARS.contains(*c) && !c.is_control())
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = if cleaned.is_empty() {
        "Calibrated".to_owned()
    } else {
        format!("Calibrated — {cleaned}")
    };
    // At most sixty-four characters and the 126 bytes the original FxSound for Windows reads a name
    // in (0.4.0 audit #15): "Calibrated — " and a Cyrillic device name reach the bytes first.
    crossfx_preset::new_preset_name(&name)
}

/// A finished calibration: the microphone, what was measured on it and what that suggests.
#[derive(Debug, Clone, PartialEq)]
pub struct Calibration {
    pub microphone: Microphone,
    pub measurement: Measurement,
    pub recommendation: Recommendation,
    /// How the microphone was captured.
    pub capture: Capture,
    /// The computer played something meanwhile.
    pub played: bool,
}

impl Calibration {
    /// What only the user can put right, if anything.
    #[must_use]
    pub fn advice(&self) -> Option<Advice> {
        Advice::on_result(&self.measurement, self.played)
    }

    /// The result table and the recommendation's lines, for the wizard.
    #[must_use]
    pub fn view(&self) -> CalibrationResultView {
        let m = &self.measurement;
        CalibrationResultView {
            floor_db: m.floor_db,
            speech_rms_db: m.speech_rms_db,
            speech_peak_db: m.speech_peak_db,
            clipped_percent: m.clipped_ratio * 100.0,
            preset: self.recommendation.preset.to_owned(),
            lines: self.recommendation.lines(),
        }
    }

    /// The preset file's description: where its numbers came from, in English like the shipped
    /// set's descriptions.
    #[must_use]
    pub fn description(&self) -> String {
        let m = &self.measurement;
        format!(
            "Written by the calibration wizard over {} for {}: floor {:.0} dBFS, speech {:.0} dBFS \
             RMS with peaks at {:.0} dBFS.",
            self.recommendation.preset,
            self.microphone.description,
            m.floor_db,
            m.speech_rms_db,
            m.speech_peak_db,
        )
    }
}

// =============================================================================================
// The state machine
// =============================================================================================

/// Where the machine is. [`CalibrationPhase`] is the wizard's page; this adds the wake-up, which
/// the wizard shows as the silence page before its countdown starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Intro,
    Waking,
    Silence,
    Speech,
    Loud,
    Analysing,
    Result,
    Failed,
}

/// The calibration wizard's state (0.4.0 design §8), owned by the controller while the wizard is
/// open.
#[derive(Debug, Clone)]
pub struct CalibrationState {
    stage: Stage,
    /// When the current stage began.
    since: Instant,
    /// The microphone being calibrated: the lane's at Start, and followed while nothing is being
    /// measured.
    microphone: Microphone,
    /// Whether there is a microphone attached to measure, as of the last look at the lane.
    can_measure: bool,
    /// The lane's short-window level, for the wizard's live bar; `-inf` while nothing flows.
    level_db: f32,
    /// A `KeepInputAwake(true)` is outstanding.
    awake: bool,
    /// A `CaptureMeasurement(true)` is outstanding for this run.
    capture_measuring: bool,
    silence: Option<Reading>,
    speech: Option<Reading>,
    loud: Option<Reading>,
    /// How long something has played in this phase, as of the last look at the lane, and whether
    /// it was long enough to say so in this one or an earlier one.
    playing_for: Duration,
    looked_at: Instant,
    played: bool,
    /// The lane at the end of the loud phase: its channel count, how it captures, and the noise
    /// suppression the settings pin.
    channels: u16,
    capture: Capture,
    pinned_denoise: Option<DenoiseLevel>,
    result: Option<Calibration>,
    failure: Option<Failure>,
    /// The capture APO hold: the token of the outstanding hold (`None` outside the capture path
    /// or after release) and whether its confirmation arrived.
    hold_token: Option<u64>,
    hold_confirmed: bool,
    /// The capture path is active for this run and captures RAW (no disengage hold).
    capture_raw: bool,
    /// This run is in the capture APO path (for the failure/release decisions).
    capture_active: bool,
    /// The live capture APO path facts as of the last look at the lane.
    capture_apo: Option<CaptureApo>,
}

impl CalibrationState {
    /// The introduction, for whatever microphone `lane` is attached to.
    #[must_use]
    pub fn open(lane: &Lane<'_>, now: Instant) -> Self {
        Self {
            stage: Stage::Intro,
            since: now,
            microphone: lane.microphone().unwrap_or_default(),
            can_measure: lane.microphone.is_some(),
            level_db: f32::NEG_INFINITY,
            awake: false,
            capture_measuring: false,
            silence: None,
            speech: None,
            loud: None,
            playing_for: Duration::ZERO,
            looked_at: now,
            played: false,
            channels: 1,
            capture: Capture::default(),
            pinned_denoise: None,
            result: None,
            failure: None,
            hold_token: None,
            hold_confirmed: false,
            capture_raw: false,
            capture_active: false,
            capture_apo: lane.capture_apo,
        }
    }

    /// The wizard's page.
    #[must_use]
    pub const fn phase(&self) -> CalibrationPhase {
        match self.stage {
            Stage::Intro => CalibrationPhase::Intro,
            Stage::Waking | Stage::Silence => CalibrationPhase::Silence,
            Stage::Speech => CalibrationPhase::Speech,
            Stage::Loud => CalibrationPhase::Loud,
            Stage::Analysing => CalibrationPhase::Analysing,
            Stage::Result => CalibrationPhase::Result,
            Stage::Failed => CalibrationPhase::Failed,
        }
    }

    /// Whether the machine is doing something over time — waking the lane, measuring, analysing
    /// — so the host has to keep calling [`Self::tick`] and redrawing at the meters' pace.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        matches!(
            self.stage,
            Stage::Waking | Stage::Silence | Stage::Speech | Stage::Loud | Stage::Analysing
        )
    }

    /// Whether the microphone is being held open.
    #[must_use]
    pub const fn is_awake(&self) -> bool {
        self.awake
    }

    /// Why the run failed, in the Failed phase.
    #[must_use]
    pub const fn failure(&self) -> Option<Failure> {
        self.failure
    }

    /// What to tell the user to do about the microphone itself, on the result or with the failure.
    ///
    /// A run that heard no speech says so only where the speech phase was as low as a microphone
    /// too quiet to calibrate: speech that a loud room drowned is not helped by more level, and one
    /// that the computer's own sound drowned, by silence.
    #[must_use]
    pub fn advice(&self) -> Option<Advice> {
        match self.stage {
            Stage::Result => self.result.as_ref().and_then(Calibration::advice),
            Stage::Failed if self.failure == Some(Failure::NoSpeech) && self.played => {
                Some(Advice::Playing)
            }
            Stage::Failed if self.failure == Some(Failure::NoSpeech) => self
                .speech
                .is_some_and(|speech| is_too_quiet(speech.rms_db))
                .then_some(Advice::NothingHeard),
            _ => None,
        }
    }

    /// The microphone the wizard is about: the measured one, once there is a result.
    #[must_use]
    pub const fn microphone(&self) -> &Microphone {
        &self.microphone
    }

    /// The finished calibration, in the Result phase.
    #[must_use]
    pub const fn result(&self) -> Option<&Calibration> {
        self.result.as_ref()
    }

    /// Start — or Retry, which is the same from the top: hold the microphone open and wait for
    /// the lane. Does nothing while a run is going, or without a microphone to measure.
    pub fn start(&mut self, now: Instant) -> Vec<Command> {
        let startable = matches!(self.stage, Stage::Intro | Stage::Result | Stage::Failed);
        if !startable || !self.can_measure {
            return Vec::new();
        }
        self.silence = None;
        self.speech = None;
        self.loud = None;
        self.played = false;
        self.result = None;
        self.failure = None;
        self.hold_token = None;
        self.hold_confirmed = false;
        self.enter(Stage::Waking, now);
        let mut commands = Vec::new();
        if !self.awake {
            self.awake = true;
            commands.push(Command::KeepInputAwake(true));
        }
        // Capture APO path: a RAW stream needs no hold. It passes the effect by, or, where the
        // microphone's mode list gives the effect RAW too, the engine itself has the effect off
        // for as long as the measurement is asked for, before it opens the stream. Otherwise the
        // blob is disengaged first and the wizard waits for the acknowledgement with a new lock
        // counter before measuring (plan 3.2, the P6-style bound).
        self.capture_active = false;
        self.capture_raw = false;
        self.capture_measuring = false;
        if let Some(capture) = self.capture_apo
            && capture.active
        {
            self.capture_active = true;
            self.capture_measuring = true;
            commands.push(Command::CaptureMeasurement(true));
            if capture.raw_supported == Some(true) {
                self.capture_raw = true;
            } else {
                let token = unique_hold_token();
                self.hold_token = Some(token);
                self.hold_confirmed = false;
                commands.push(Command::HoldCaptureApo { token, hold: true });
            }
        }
        commands
    }

    /// The engine answered the calibration hold of `token` with `outcome` (plan 3.2). Returns
    /// the commands to carry out: a failure releases the hold once; a confirmation lets the
    /// waking continue; `Pending` waits; an external `Released` fails the wizard promptly so a
    /// vanished hold never measures a processed microphone.
    pub fn hold_outcome(
        &mut self,
        token: u64,
        outcome: crossfx_core::apo::CaptureApoHoldOutcome,
        now: Instant,
    ) -> Vec<Command> {
        use crossfx_core::apo::CaptureApoHoldOutcome as Outcome;
        if self.hold_token != Some(token) || matches!(self.stage, Stage::Intro | Stage::Result) {
            return Vec::new();
        }
        match outcome {
            Outcome::Pending => Vec::new(),
            Outcome::Released => {
                // The engine released the hold early (microphone path change, power off, sleep,
                // the measurement failed to open while waking, ...): fail promptly instead of
                // waiting the full timeout, whether the hold was confirmed yet or not. Leaving
                // the wizard running after its hold vanished would measure a re-engaged (processed)
                // signal.
                if !matches!(self.stage, Stage::Intro | Stage::Result | Stage::Failed) {
                    return self.fail(Failure::CouldNotConfirmUnprocessed);
                }
                Vec::new()
            }
            Outcome::Confirmed => {
                if self.hold_confirmed || !matches!(self.stage, Stage::Waking) {
                    return Vec::new();
                }
                self.hold_confirmed = true;
                self.since = now;
                Vec::new()
            }
            Outcome::MicrophoneInUse => {
                if matches!(self.stage, Stage::Waking) {
                    let failure = if self.hold_confirmed {
                        Failure::MicrophoneChanged
                    } else {
                        Failure::MicrophoneInUse
                    };
                    return self.fail(failure);
                }
                Vec::new()
            }
            Outcome::CouldNotConfirm => {
                if matches!(self.stage, Stage::Waking) && !self.hold_confirmed {
                    return self.fail(Failure::CouldNotConfirmUnprocessed);
                }
                Vec::new()
            }
        }
    }

    /// Leave the wizard, whatever it was doing: let go of the microphone if it is held.
    pub fn cancel(&mut self) -> Vec<Command> {
        self.release()
    }

    /// Look at the lane again at `now`: follow the microphone, take the level, and move on when a
    /// phase is over or something went wrong.
    pub fn tick(&mut self, now: Instant, lane: &Lane<'_>) -> Vec<Command> {
        self.can_measure = lane.microphone.is_some();
        self.capture_apo = lane.capture_apo;
        self.level_db = if lane.processing && lane.microphone.is_some() {
            lane.meters.input_rms_db
        } else {
            f32::NEG_INFINITY
        };
        let elapsed = now.saturating_duration_since(self.since);

        match self.stage {
            // Between runs the wizard is about whatever the lane is on now; a result stays about
            // the microphone it measured.
            Stage::Intro | Stage::Failed => {
                if let Some((node, description)) = lane.microphone
                    && (node != self.microphone.node_name
                        || description != self.microphone.description)
                {
                    if node != self.microphone.node_name {
                        // What was heard, and the advice about it, were the other one's.
                        self.speech = None;
                        self.played = false;
                    }
                    self.microphone = lane.microphone().unwrap_or_default();
                }
                Vec::new()
            }
            Stage::Result => Vec::new(),
            Stage::Waking => {
                if self.hold_token.is_some() && !self.hold_confirmed {
                    if elapsed >= WAKE_TIMEOUT {
                        return self.fail(Failure::CouldNotConfirmUnprocessed);
                    }
                    return Vec::new();
                }
                if lane.processing
                    && let Some(microphone) = lane.microphone()
                {
                    // A Bluetooth headset's loopback runs before the headset has switched to its
                    // hands-free profile, and carries digital zeros until it has: a silence phase
                    // begun then averaged a second or two of them into the room and read the
                    // floor up to eleven decibels low. It begins with the first sound instead,
                    // on every microphone. One that is not a Bluetooth one may have a hardware
                    // gate, whose zeros are a silent room: it is measured all the same once its
                    // shorter wait is over.
                    let sounding = lane.meters.input_rms_db > DIGITAL_SILENCE_DB;
                    if !sounding {
                        let bluetooth = microphone.is_bluetooth();
                        let wait = if bluetooth { WAKE_TIMEOUT } else { ZEROS_WAIT };
                        if elapsed < wait {
                            return Vec::new();
                        }
                        if bluetooth {
                            return self.fail(Failure::NoSignal);
                        }
                    }
                    self.microphone = microphone;
                    self.enter(Stage::Silence, now);
                    vec![Command::ResetCaptureStats]
                } else if elapsed >= WAKE_TIMEOUT {
                    self.fail(if lane.microphone.is_some() {
                        Failure::NotStarted
                    } else {
                        Failure::NoMicrophone
                    })
                } else {
                    Vec::new()
                }
            }
            Stage::Silence | Stage::Speech | Stage::Loud => self.measure(now, elapsed, lane),
            Stage::Analysing => {
                if elapsed >= ANALYSIS_TIME {
                    self.analyse(now);
                }
                Vec::new()
            }
        }
    }

    /// One tick of a timed phase.
    fn measure(&mut self, now: Instant, elapsed: Duration, lane: &Lane<'_>) -> Vec<Command> {
        if !lane.is_on(&self.microphone) {
            return self.fail(Failure::MicrophoneChanged);
        }
        let since_last = now.saturating_duration_since(self.looked_at);
        self.looked_at = now;
        if self.stage != Stage::Loud && lane.playing {
            self.playing_for += since_last.min(PLAYING_STEP);
            self.played |= self.playing_for >= PLAYING_LIMIT;
        }
        let length = Duration::from_secs_f32(self.phase().seconds());
        if elapsed < length {
            return Vec::new();
        }

        // The phase is over: its accumulators have counted since its reset.
        let reading = Reading::of(lane.meters);
        if !lane.processing || reading.frames == 0 {
            return self.fail(Failure::NoSignal);
        }
        match self.stage {
            Stage::Silence => {
                // A headset still in its music profile hands the loopback digital zeros: nothing
                // measured on it means anything (U9).
                if self.microphone.is_bluetooth() && floor_db(&reading) < DIGITAL_SILENCE_DB {
                    return self.fail(Failure::NoSignal);
                }
                self.silence = Some(reading);
                self.enter(Stage::Speech, now);
                vec![Command::ResetCaptureStats]
            }
            Stage::Speech => {
                let floor = self.silence.as_ref().map_or(SILENT_DB, floor_db);
                if reading.rms_db < DIGITAL_SILENCE_DB {
                    return self.fail(Failure::NoSignal);
                }
                self.speech = Some(reading);
                if reading.rms_db < floor + SPEECH_MARGIN_DB {
                    return self.fail(Failure::NoSpeech);
                }
                self.enter(Stage::Loud, now);
                vec![Command::ResetCaptureStats]
            }
            _ => {
                self.loud = Some(reading);
                self.channels = lane.channels.max(1);
                self.capture = lane.capture;
                if self.capture_active {
                    self.capture.raw = Some(self.capture_raw);
                }
                self.pinned_denoise = lane.pinned_denoise;
                self.enter(Stage::Analysing, now);
                // Nothing more to listen to.
                self.release()
            }
        }
    }

    /// Turn the three readings into the result.
    fn analyse(&mut self, now: Instant) {
        let (Some(silence), Some(speech), Some(loud)) = (self.silence, self.speech, self.loud)
        else {
            self.fail(Failure::NoSignal);
            return;
        };
        let samples = loud.frames.saturating_mul(u64::from(self.channels)).max(1);
        let measurement = Measurement {
            floor_db: floor_db(&silence),
            silence_rms_db: silence.rms_db,
            low_band_share: silence.low_share,
            low_band_cancelled: silence.low_cancelled,
            voice_over_rumble_db: voice_over_rumble_db(&silence, &speech),
            pitch_hz: voice_pitch_hz(&silence, &speech),
            speech_rms_db: speech.rms_db,
            speech_peak_db: speech.peak_db,
            clipped_ratio: (loud.clipped as f64 / samples as f64).clamp(0.0, 1.0) as f32,
        };
        self.result = Some(Calibration {
            microphone: self.microphone.clone(),
            recommendation: Recommendation::from_measurement(
                &measurement,
                self.microphone.kind,
                self.pinned_denoise,
            ),
            measurement,
            capture: self.capture,
            played: self.played,
        });
        self.enter(Stage::Result, now);
    }

    fn enter(&mut self, stage: Stage, now: Instant) {
        self.stage = stage;
        self.since = now;
        self.playing_for = Duration::ZERO;
        self.looked_at = now;
    }

    /// Stop with `failure`, letting go of the microphone.
    fn fail(&mut self, failure: Failure) -> Vec<Command> {
        self.stage = Stage::Failed;
        self.failure = Some(failure);
        self.release()
    }

    /// The `KeepInputAwake(false)` that pairs an outstanding `true`, once, the
    /// `CaptureMeasurement(false)` that closes the wizard's capture-only stream, and the capture
    /// hold's release (`HoldCaptureApo { token, hold: false }`) that re-engages the blob once -
    /// on the end of the measurement, on every failure and on Cancel.
    fn release(&mut self) -> Vec<Command> {
        let mut commands = Vec::new();
        if std::mem::take(&mut self.awake) {
            commands.push(Command::KeepInputAwake(false));
        }
        if std::mem::take(&mut self.capture_measuring) {
            commands.push(Command::CaptureMeasurement(false));
        }
        if let Some(token) = self.hold_token.take() {
            commands.push(Command::HoldCaptureApo { token, hold: false });
        }
        commands
    }

    /// What the wizard draws at `now`.
    #[must_use]
    pub fn view(&self, now: Instant) -> CalibrationView {
        let elapsed = now.saturating_duration_since(self.since).as_secs_f32();
        let phase = self.phase();
        let (seconds_left, phase_fraction) = match self.stage {
            // The countdown waits for the lane.
            Stage::Waking => (phase.seconds(), 0.0),
            Stage::Silence | Stage::Speech | Stage::Loud => {
                let length = phase.seconds();
                let gone = elapsed.min(length);
                (length - gone, gone / length)
            }
            Stage::Analysing => (0.0, (elapsed / ANALYSIS_TIME.as_secs_f32()).min(1.0)),
            Stage::Result => (0.0, 1.0),
            Stage::Intro | Stage::Failed => (0.0, 0.0),
        };
        CalibrationView {
            phase,
            seconds_left,
            phase_fraction,
            level_db: self.level_db,
            result: self.result.as_ref().map(Calibration::view),
            device: self.microphone.description.clone(),
            failure: self.failure.map(Failure::text).unwrap_or_default(),
            advice: self.advice().map(Advice::text).unwrap_or_default(),
            // The host's to say: the machine does not know the platform.
            device_settings: false,
            can_measure: self.can_measure,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIC: (&str, &str) = ("alsa_input.usb-fifine", "fifine Microphone Analogue Stereo");
    const OTHER: (&str, &str) = (
        "alsa_input.pci-0000_00_1f.3",
        "Built-in Audio Analogue Stereo",
    );
    const HEADPHONES: (&str, &str) = ("bluez_input.00:11:22:33:44:55", "WH-1000XM4");

    /// What the input lane's accumulators hold after `seconds` of a signal at `rms_db` RMS
    /// peaking at `peak_db`, with `clipped` samples at full scale, at 48 kHz — its quietest block
    /// at `floor_db`, and the lane's running floor estimator settled there too.
    fn counted(seconds: f32, rms_db: f32, peak_db: f32, clipped: u64, floor_db: f32) -> Meters {
        let frames = (seconds * 48_000.0) as u64;
        Meters {
            capture_frames: frames,
            capture_sum_squares: 10_f64.powf(f64::from(rms_db) / 10.0) * frames as f64,
            capture_peak: 10_f32.powf(peak_db / 20.0),
            capture_clipped: clipped,
            capture_floor_db: floor_db,
            noise_floor_db: floor_db,
            input_rms_db: rms_db,
            ..Meters::default()
        }
    }

    /// A quiet home office: a −55 dBFS room, its quietest block a couple of decibels under it.
    fn quiet_room() -> Meters {
        counted(3.0, -55.0, -40.0, 0, -57.0)
    }

    /// Normal speech from a desk microphone: −28 dBFS RMS with the pauses, peaks at −8.
    fn talking() -> Meters {
        counted(5.0, -28.0, -8.0, 0, -56.0)
    }

    /// Loud speech that never reaches full scale.
    fn shouting() -> Meters {
        counted(2.0, -16.0, -2.0, 0, -56.0)
    }

    fn lane<'a>(microphone: Option<(&'a str, &'a str)>, meters: &'a Meters) -> Lane<'a> {
        Lane {
            microphone,
            bluetooth: false,
            kind: MicrophoneKind::Unknown,
            capture: Capture::default(),
            processing: true,
            channels: 1,
            meters,
            playing: false,
            pinned_denoise: None,
            capture_apo: None,
        }
    }

    fn at(t0: Instant, seconds: f32) -> Instant {
        t0 + Duration::from_secs_f32(seconds)
    }

    /// The wizard opened on `microphone` at `t0`, Start pressed and the lane found processing at
    /// once: the silence phase has just begun. The commands so far are returned with it.
    fn measuring(microphone: (&str, &str), t0: Instant) -> (CalibrationState, Vec<Command>) {
        let idle = Meters::default();
        let mut wizard = CalibrationState::open(&lane(Some(microphone), &idle), t0);
        let mut commands = wizard.start(t0);
        commands.extend(wizard.tick(t0, &lane(Some(microphone), &idle)));
        assert_eq!(wizard.phase(), CalibrationPhase::Silence);
        (wizard, commands)
    }

    /// A whole run on `microphone` with these three readings, each handed over at the end of its
    /// phase, and the analysis let finish. Returns the wizard and every command it gave.
    fn run(
        microphone: (&str, &str),
        silence: &Meters,
        speech: &Meters,
        loud: &Meters,
    ) -> (CalibrationState, Vec<Command>) {
        let t0 = Instant::now();
        let (mut wizard, mut commands) = measuring(microphone, t0);
        commands.extend(wizard.tick(at(t0, 3.0), &lane(Some(microphone), silence)));
        commands.extend(wizard.tick(at(t0, 8.0), &lane(Some(microphone), speech)));
        commands.extend(wizard.tick(at(t0, 10.0), &lane(Some(microphone), loud)));
        commands.extend(wizard.tick(at(t0, 10.5), &lane(Some(microphone), loud)));
        (wizard, commands)
    }

    fn measured(floor_db: f32, speech_rms_db: f32, speech_peak_db: f32) -> Measurement {
        Measurement {
            floor_db,
            silence_rms_db: floor_db + 2.0,
            low_band_share: 0.1,
            low_band_cancelled: false,
            voice_over_rumble_db: None,
            pitch_hz: None,
            speech_rms_db,
            speech_peak_db,
            clipped_ratio: 0.0,
        }
    }

    fn recommend(m: &Measurement) -> Recommendation {
        Recommendation::from_measurement(m, MicrophoneKind::Unknown, None)
    }

    // ---- the run ----------------------------------------------------------------------------

    #[test]
    fn a_whole_run_holds_the_microphone_resets_each_phase_on_entry_and_lets_go_after_the_last() {
        let (wizard, commands) = run(MIC, &quiet_room(), &talking(), &shouting());
        assert_eq!(
            commands,
            [
                Command::KeepInputAwake(true),
                Command::ResetCaptureStats,
                Command::ResetCaptureStats,
                Command::ResetCaptureStats,
                Command::KeepInputAwake(false),
            ]
        );
        assert_eq!(wizard.phase(), CalibrationPhase::Result);
        assert!(!wizard.is_awake());
        assert!(!wizard.is_live());

        let result = wizard.result().expect("a result");
        assert_eq!(result.microphone.node_name, MIC.0);
        let m = result.measurement;
        assert!((m.silence_rms_db + 55.0).abs() < 0.01, "{m:?}");
        assert!(
            (m.floor_db + 57.0).abs() < 0.01,
            "the quietest block, two under the RMS: {m:?}"
        );
        assert!((m.speech_rms_db + 28.0).abs() < 0.01, "{m:?}");
        assert!((m.speech_peak_db + 8.0).abs() < 0.01, "{m:?}");
        assert_eq!(m.clipped_ratio, 0.0);

        let view = wizard.view(Instant::now());
        assert_eq!(view.phase, CalibrationPhase::Result);
        let shown = view.result.as_ref().expect("the table");
        assert_eq!(shown.preset, CLEAN_VOICE);
        assert_eq!(shown.lines.len(), 6);
        assert_eq!(view.advice, "", "nothing is wrong with this microphone");
        assert!(view.can_start(), "Retry is live");
        assert!(view.can_apply());
    }

    #[test]
    fn the_countdown_waits_for_the_lane_then_runs_down_each_phase() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let mut wizard = CalibrationState::open(&lane(Some(MIC), &idle), t0);
        wizard.start(t0);
        let asleep = Lane {
            processing: false,
            ..lane(Some(MIC), &idle)
        };
        wizard.tick(at(t0, 1.5), &asleep);
        let view = wizard.view(at(t0, 1.5));
        assert_eq!(
            view.phase,
            CalibrationPhase::Silence,
            "the silence page, waiting"
        );
        assert_eq!((view.seconds_left, view.phase_fraction), (3.0, 0.0));
        assert_eq!(
            view.level_db,
            f32::NEG_INFINITY,
            "no level while nothing flows"
        );
        assert_eq!(view.seconds_text(), "3");

        // The lane wakes at 1.5 s: the three seconds start from there.
        let room = quiet_room();
        wizard.tick(at(t0, 1.5), &lane(Some(MIC), &room));
        let view = wizard.view(at(t0, 2.25));
        assert!((view.seconds_left - 2.25).abs() < 1e-3, "{view:?}");
        assert!((view.phase_fraction - 0.25).abs() < 1e-3, "{view:?}");
        assert_eq!(
            view.level_db, -55.0,
            "the live level is the lane's short-window RMS"
        );

        wizard.tick(at(t0, 4.5), &lane(Some(MIC), &room));
        let view = wizard.view(at(t0, 5.75));
        assert_eq!(view.phase, CalibrationPhase::Speech);
        assert!((view.seconds_left - 3.75).abs() < 1e-3, "{view:?}");
        assert_eq!(
            view.seconds_text(),
            "4",
            "rounded up, never 0 while it runs"
        );

        let speech = talking();
        wizard.tick(at(t0, 9.5), &lane(Some(MIC), &speech));
        assert_eq!(wizard.view(at(t0, 9.5)).phase, CalibrationPhase::Loud);
        let loud = shouting();
        wizard.tick(at(t0, 11.5), &lane(Some(MIC), &loud));
        let view = wizard.view(at(t0, 11.75));
        assert_eq!(view.phase, CalibrationPhase::Analysing);
        assert!((view.phase_fraction - 0.5).abs() < 1e-3, "{view:?}");
        wizard.tick(at(t0, 11.75), &lane(Some(MIC), &loud));
        assert_eq!(
            wizard.phase(),
            CalibrationPhase::Analysing,
            "half a second on the page"
        );
        wizard.tick(at(t0, 12.0), &lane(Some(MIC), &loud));
        assert_eq!(wizard.phase(), CalibrationPhase::Result);
    }

    #[test]
    fn a_lane_that_does_not_wake_in_five_seconds_fails_saying_which_part_was_missing() {
        let idle = Meters::default();
        for (microphone, failure) in [
            (None, Failure::NoMicrophone),
            (Some(MIC), Failure::NotStarted),
        ] {
            let t0 = Instant::now();
            let mut wizard = CalibrationState::open(&lane(Some(MIC), &idle), t0);
            assert_eq!(wizard.start(t0), [Command::KeepInputAwake(true)]);
            let asleep = Lane {
                processing: false,
                ..lane(microphone, &idle)
            };
            assert!(
                wizard.tick(at(t0, 4.9), &asleep).is_empty(),
                "still waiting"
            );
            assert_eq!(
                wizard.tick(at(t0, 5.0), &asleep),
                [Command::KeepInputAwake(false)],
                "{failure:?} lets the microphone go"
            );
            assert_eq!(wizard.phase(), CalibrationPhase::Failed);
            assert_eq!(wizard.failure(), Some(failure));
            assert_eq!(wizard.view(at(t0, 5.0)).failure, failure.text());
        }
        assert_eq!(Failure::NoMicrophone.text(), "No microphone is selected.");
    }

    #[test]
    fn a_bluetooth_microphone_that_hands_over_digital_zeros_fails_after_the_silence() {
        let zeros = counted(3.0, -300.0, -300.0, 0, -100.0);
        let t0 = Instant::now();
        let (mut wizard, _) = measuring(HEADPHONES, t0);
        assert_eq!(
            wizard.tick(at(t0, 3.0), &lane(Some(HEADPHONES), &zeros)),
            [Command::KeepInputAwake(false)]
        );
        assert_eq!(wizard.failure(), Some(Failure::NoSignal));
        assert_eq!(
            Failure::NoSignal.text(),
            "The microphone delivered no signal."
        );

        // The same zeros from a wired interface with a hardware gate are a silent room: the run
        // goes on to the speech.
        let (mut wired, _) = measuring(MIC, t0);
        assert_eq!(
            wired.tick(at(t0, 3.0), &lane(Some(MIC), &zeros)),
            [Command::ResetCaptureStats]
        );
        assert_eq!(wired.phase(), CalibrationPhase::Speech);
    }

    #[test]
    fn a_bluetooth_microphone_whose_floor_estimator_is_still_climbing_is_not_taken_for_silence() {
        // The headset delivered zeros until it switched profile, so the lane's running estimator
        // is still near its bottom; the phase's own blocks say there was a room.
        let climbing = Meters {
            noise_floor_db: -99.0,
            ..counted(3.0, -62.0, -50.0, 0, -63.0)
        };
        let t0 = Instant::now();
        let (mut wizard, _) = measuring(HEADPHONES, t0);
        wizard.tick(at(t0, 3.0), &lane(Some(HEADPHONES), &climbing));
        assert_eq!(wizard.phase(), CalibrationPhase::Speech);
    }

    #[test]
    fn a_bluetooth_headset_is_measured_from_its_first_sound_and_not_through_its_profile_switch() {
        // Start holds the microphone open, WirePlumber switches the headset to its hands-free
        // profile, and the loopback carries digital zeros until the switch is done — processing,
        // as far as the lane is concerned. The silence phase used to begin at once and average
        // a second and a half of those zeros into a −58 dBFS room, with the running estimator
        // pulled to its bottom by them: a floor of −67 where the room is −59, denoising Off
        // instead of Light and a gate under the room's own level. It waits for the first sound.
        let t0 = Instant::now();
        let idle = Meters::default();
        let mut wizard = CalibrationState::open(&lane(Some(HEADPHONES), &idle), t0);
        assert_eq!(wizard.start(t0), [Command::KeepInputAwake(true)]);
        let switching = Meters {
            input_rms_db: DIGITAL_SILENCE_DB,
            noise_floor_db: DIGITAL_SILENCE_DB,
            ..Meters::default()
        };
        for seconds in [0.1, 0.8, 1.5] {
            assert!(
                wizard
                    .tick(at(t0, seconds), &lane(Some(HEADPHONES), &switching))
                    .is_empty(),
                "at {seconds} s the headset is still switching"
            );
            let view = wizard.view(at(t0, seconds));
            assert_eq!(view.phase, CalibrationPhase::Silence);
            assert_eq!(view.seconds_left, 3.0, "the countdown waits");
        }
        let arriving = Meters {
            input_rms_db: -58.0,
            noise_floor_db: -99.5,
            ..Meters::default()
        };
        assert_eq!(
            wizard.tick(at(t0, 1.5), &lane(Some(HEADPHONES), &arriving)),
            [Command::ResetCaptureStats],
            "the phase starts with the first sound"
        );

        // Three seconds of the room itself, the estimator still climbing out of the zeros.
        let room = Meters {
            noise_floor_db: -98.0,
            ..counted(3.0, -58.0, -46.0, 0, -59.0)
        };
        wizard.tick(at(t0, 4.5), &lane(Some(HEADPHONES), &room));
        wizard.tick(at(t0, 9.5), &lane(Some(HEADPHONES), &talking()));
        wizard.tick(at(t0, 11.5), &lane(Some(HEADPHONES), &shouting()));
        wizard.tick(at(t0, 12.0), &lane(Some(HEADPHONES), &shouting()));
        let result = wizard.result().expect("a result");
        assert_eq!(result.measurement.floor_db, -59.0, "{result:?}");
        assert_eq!(result.recommendation.denoise, DenoiseLevel::Light);
        assert_eq!(result.recommendation.gate_threshold_db, -51.0);
    }

    #[test]
    fn a_bluetooth_headset_that_sends_only_zeros_through_the_wake_up_delivered_no_signal() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let mut wizard = CalibrationState::open(&lane(Some(HEADPHONES), &idle), t0);
        wizard.start(t0);
        let zeros = Meters {
            input_rms_db: DIGITAL_SILENCE_DB,
            ..Meters::default()
        };
        assert!(
            wizard
                .tick(at(t0, 4.9), &lane(Some(HEADPHONES), &zeros))
                .is_empty()
        );
        assert_eq!(
            wizard.tick(at(t0, 5.0), &lane(Some(HEADPHONES), &zeros)),
            [Command::KeepInputAwake(false)]
        );
        assert_eq!(wizard.failure(), Some(Failure::NoSignal));

        // Any other microphone waits half as long for its first sound, and its zeros are then a
        // silent room: the phase begins with them.
        let mut wired = CalibrationState::open(&lane(Some(MIC), &idle), t0);
        wired.start(t0);
        assert!(wired.tick(at(t0, 2.4), &lane(Some(MIC), &zeros)).is_empty());
        assert_eq!(wired.view(at(t0, 2.4)).seconds_left, 3.0);
        assert_eq!(
            wired.tick(at(t0, 2.5), &lane(Some(MIC), &zeros)),
            [Command::ResetCaptureStats]
        );
        assert_eq!(wired.phase(), CalibrationPhase::Silence);
        assert!(wired.is_awake());
    }

    #[test]
    fn the_first_words_into_a_microphone_with_a_gate_are_not_the_room() {
        // Exact zeros while nobody speaks, and the user quiet for a little more than the three
        // seconds the page asks for.
        let t0 = Instant::now();
        let idle = Meters::default();
        let zeros = Meters {
            input_rms_db: DIGITAL_SILENCE_DB,
            ..counted(3.0, -300.0, -300.0, 0, -100.0)
        };
        let mut wizard = CalibrationState::open(&lane(Some(MIC), &idle), t0);
        wizard.start(t0);
        for tenths in 1..=40_u8 {
            let seconds = f32::from(tenths) / 10.0;
            wizard.tick(at(t0, seconds), &lane(Some(MIC), &zeros));
        }
        assert!(
            wizard.view(at(t0, 4.0)).seconds_left < 2.0,
            "the countdown runs, and says how long to be quiet"
        );
        wizard.tick(at(t0, 5.6), &lane(Some(MIC), &zeros));
        assert_eq!(wizard.phase(), CalibrationPhase::Speech);
        for (seconds, meters) in [(10.7, talking()), (12.8, shouting()), (13.4, shouting())] {
            wizard.tick(at(t0, seconds), &lane(Some(MIC), &meters));
        }
        let result = wizard.result().expect("a result");
        assert_eq!(result.recommendation.denoise, DenoiseLevel::Off);
        assert_eq!(result.recommendation.preset, "Clean Voice");
    }

    #[test]
    fn a_windows_headset_is_measured_from_its_first_sound_too() {
        // An endpoint ID does not say Bluetooth.
        let headset = (
            "{0.0.1.00000000}.{11111111-2222-3333-4444-555555555555}",
            "Headset",
        );
        let t0 = Instant::now();
        let idle = Meters::default();
        let mut wizard = CalibrationState::open(&lane(Some(headset), &idle), t0);
        wizard.start(t0);
        let zeros = Meters {
            input_rms_db: DIGITAL_SILENCE_DB,
            ..Meters::default()
        };
        for seconds in [0.1, 1.0, 1.9] {
            let commands = wizard.tick(at(t0, seconds), &lane(Some(headset), &zeros));
            assert!(commands.is_empty(), "at {seconds} s");
        }
        assert_eq!(
            wizard.tick(at(t0, 2.0), &lane(Some(headset), &quiet_room())),
            [Command::ResetCaptureStats]
        );
        assert_eq!(
            wizard.view(at(t0, 2.0)).seconds_left,
            3.0,
            "the three seconds start here"
        );
    }

    #[test]
    fn a_hardware_mute_lifted_just_before_start_does_not_pull_the_floor_down() {
        // A wired microphone muted on its own switch until a moment before Start: the lane's
        // running estimator followed the mute to −100 dBFS and climbs back at half a decibel a
        // second, so at the end of the silence it still reads −95 against a −55 dBFS room. The
        // floor used to come out six under the room's RMS on that account; the phase's own
        // quietest block is the room.
        let unmuted = Meters {
            noise_floor_db: -95.0,
            ..counted(3.0, -55.0, -40.0, 0, -56.0)
        };
        let (wizard, _) = run(MIC, &unmuted, &talking(), &shouting());
        let result = wizard.result().expect("a result");
        assert_eq!(result.measurement.floor_db, -56.0, "{result:?}");
    }

    #[test]
    fn speech_no_louder_than_the_room_fails_and_silent_speech_is_no_signal() {
        let t0 = Instant::now();
        for (speech, failure) in [
            (counted(5.0, -52.0, -40.0, 0, -56.0), Failure::NoSpeech),
            (counted(5.0, -300.0, -300.0, 0, -100.0), Failure::NoSignal),
        ] {
            let (mut wizard, _) = measuring(MIC, t0);
            wizard.tick(at(t0, 3.0), &lane(Some(MIC), &quiet_room()));
            assert_eq!(
                wizard.tick(at(t0, 8.0), &lane(Some(MIC), &speech)),
                [Command::KeepInputAwake(false)]
            );
            assert_eq!(wizard.failure(), Some(failure));
        }
        // Six decibels over the floor is enough to go on.
        let (mut wizard, _) = measuring(MIC, t0);
        wizard.tick(at(t0, 3.0), &lane(Some(MIC), &quiet_room()));
        wizard.tick(
            at(t0, 8.0),
            &lane(Some(MIC), &counted(5.0, -51.0, -30.0, 0, -57.0)),
        );
        assert_eq!(wizard.phase(), CalibrationPhase::Loud);
    }

    #[test]
    fn no_speech_at_a_very_low_level_says_to_raise_it_and_in_a_loud_room_does_not() {
        let t0 = Instant::now();
        let after = |room: Meters, speech: Meters| {
            let (mut wizard, _) = measuring(MIC, t0);
            wizard.tick(at(t0, 3.0), &lane(Some(MIC), &room));
            wizard.tick(at(t0, 8.0), &lane(Some(MIC), &speech));
            assert_eq!(wizard.failure(), Some(Failure::NoSpeech));
            wizard
        };
        let mut low = after(quiet_room(), counted(5.0, -52.0, -40.0, 0, -56.0));
        assert_eq!(low.advice(), Some(Advice::NothingHeard));
        let view = low.view(t0);
        assert_eq!(view.failure, Failure::NoSpeech.text());
        assert_eq!(view.advice, Advice::NothingHeard.text());

        // The page follows the lane to another microphone, about which nothing is known.
        low.tick(at(t0, 9.0), &lane(Some(MIC), &talking()));
        assert_eq!(low.advice(), Some(Advice::NothingHeard));
        low.tick(at(t0, 9.5), &lane(Some(OTHER), &talking()));
        assert_eq!(low.advice(), None);

        let loud = after(
            counted(3.0, -20.0, -8.0, 0, -22.0),
            counted(5.0, -18.0, -6.0, 0, -22.0),
        );
        assert_eq!((loud.advice(), loud.view(t0).advice.as_str()), (None, ""));
    }

    #[test]
    fn the_advice_is_about_six_missing_decibels_or_a_clipped_loud_phase() {
        let with = |speech: f32, clipped_ratio: f32| {
            let m = Measurement {
                clipped_ratio,
                ..measured(-70.0, speech, speech + 20.0)
            };
            Advice::on_result(&m, false)
        };
        // −32 needs the whole +18, −37.9 almost six more.
        for speech in [-10.0, -28.0, -32.0, -37.9] {
            assert_eq!(with(speech, 0.0), None, "{speech}");
        }
        for speech in [-38.0, -45.0, -60.0] {
            assert_eq!(with(speech, 0.0), Some(Advice::TooQuiet), "{speech}");
        }
        assert_eq!(with(-20.0, CLIPPING_LIMIT), None);
        assert_eq!(with(-20.0, 0.0011), Some(Advice::Distorted));
        // A microphone that clips is never to be turned up.
        assert_eq!(with(-45.0, 0.0011), Some(Advice::Distorted));
    }

    #[test]
    fn a_microphone_too_low_in_the_system_gets_its_advice_with_the_result() {
        let (wizard, _) = run(
            MIC,
            &counted(3.0, -70.0, -60.0, 0, -71.0),
            &counted(5.0, -45.0, -25.0, 0, -70.0),
            &counted(2.0, -35.0, -18.0, 0, -70.0),
        );
        assert_eq!(wizard.phase(), CalibrationPhase::Result);
        assert_eq!(wizard.advice(), Some(Advice::TooQuiet));
        let view = wizard.view(Instant::now());
        assert_eq!(view.advice, Advice::TooQuiet.text());
        assert!(view.can_apply(), "the result is still the user's to take");
    }

    #[test]
    fn a_phase_that_counted_nothing_or_ended_on_a_stopped_lane_fails_as_no_signal() {
        let t0 = Instant::now();
        let (mut wizard, _) = measuring(MIC, t0);
        wizard.tick(at(t0, 3.0), &lane(Some(MIC), &Meters::default()));
        assert_eq!(wizard.failure(), Some(Failure::NoSignal));

        let (mut wizard, _) = measuring(MIC, t0);
        wizard.tick(at(t0, 3.0), &lane(Some(MIC), &quiet_room()));
        let speech = talking();
        let stopped = Lane {
            processing: false,
            ..lane(Some(MIC), &speech)
        };
        assert_eq!(
            wizard.tick(at(t0, 8.0), &stopped),
            [Command::KeepInputAwake(false)]
        );
        assert_eq!(wizard.failure(), Some(Failure::NoSignal));
    }

    #[test]
    fn a_microphone_that_changes_or_goes_in_the_middle_of_a_run_fails_it() {
        let t0 = Instant::now();
        for moved in [Some(OTHER), None] {
            let (mut wizard, _) = measuring(MIC, t0);
            wizard.tick(at(t0, 3.0), &lane(Some(MIC), &quiet_room()));
            assert_eq!(
                wizard.tick(at(t0, 4.0), &lane(moved, &talking())),
                [Command::KeepInputAwake(false)]
            );
            assert_eq!(wizard.failure(), Some(Failure::MicrophoneChanged));
        }
    }

    /// Drive a fresh wizard on [`MIC`] to `stage`, returning it and every command so far.
    fn at_stage(stage: Stage, t0: Instant) -> (CalibrationState, Vec<Command>) {
        let idle = Meters::default();
        let mut wizard = CalibrationState::open(&lane(Some(MIC), &idle), t0);
        let mut commands = Vec::new();
        let script: [(f32, Meters); 5] = [
            (0.0, idle),
            (3.0, quiet_room()),
            (8.0, talking()),
            (10.0, shouting()),
            (10.5, shouting()),
        ];
        let steps = match stage {
            Stage::Intro => return (wizard, commands),
            Stage::Waking => 0,
            Stage::Silence => 1,
            Stage::Speech => 2,
            Stage::Loud => 3,
            Stage::Analysing => 4,
            Stage::Result => 5,
            Stage::Failed => {
                commands.extend(wizard.start(t0));
                let asleep = Lane {
                    processing: false,
                    ..lane(None, &idle)
                };
                commands.extend(wizard.tick(at(t0, 5.0), &asleep));
                return (wizard, commands);
            }
        };
        commands.extend(wizard.start(t0));
        for (seconds, meters) in script.iter().take(steps) {
            commands.extend(wizard.tick(at(t0, *seconds), &lane(Some(MIC), meters)));
        }
        assert_eq!(wizard.stage, stage);
        (wizard, commands)
    }

    fn held(commands: &[Command]) -> i32 {
        commands
            .iter()
            .map(|command| match command {
                Command::KeepInputAwake(true) => 1,
                Command::KeepInputAwake(false) => -1,
                Command::CaptureMeasurement(_) => 0,
                Command::ResetCaptureStats => 0,
                Command::HoldCaptureApo { .. } => 0,
            })
            .sum()
    }

    #[test]
    fn cancel_at_every_phase_leaves_the_microphone_released_exactly_once() {
        let t0 = Instant::now();
        for stage in [
            Stage::Intro,
            Stage::Waking,
            Stage::Silence,
            Stage::Speech,
            Stage::Loud,
            Stage::Analysing,
            Stage::Result,
            Stage::Failed,
        ] {
            let (mut wizard, mut commands) = at_stage(stage, t0);
            let was_held = wizard.is_awake();
            assert_eq!(
                held(&commands),
                i32::from(was_held),
                "{stage:?}: the hold is outstanding exactly while the machine says so"
            );
            let cancel = wizard.cancel();
            assert_eq!(
                cancel,
                if was_held {
                    vec![Command::KeepInputAwake(false)]
                } else {
                    Vec::new()
                },
                "{stage:?}"
            );
            commands.extend(cancel);
            commands.extend(wizard.cancel());
            assert_eq!(held(&commands), 0, "{stage:?}: released, and only once");
            assert!(
                commands
                    .iter()
                    .filter(|c| **c == Command::KeepInputAwake(false))
                    .count()
                    <= 1,
                "{stage:?}"
            );
        }
    }

    #[test]
    fn the_microphone_is_held_only_while_it_is_being_listened_to() {
        let t0 = Instant::now();
        for stage in [Stage::Waking, Stage::Silence, Stage::Speech, Stage::Loud] {
            assert!(at_stage(stage, t0).0.is_awake(), "{stage:?}");
        }
        for stage in [Stage::Intro, Stage::Analysing, Stage::Result, Stage::Failed] {
            assert!(!at_stage(stage, t0).0.is_awake(), "{stage:?}");
        }
    }

    #[test]
    fn retry_holds_the_microphone_again_and_measures_from_the_top() {
        let t0 = Instant::now();
        for stage in [Stage::Result, Stage::Failed] {
            let (mut wizard, mut commands) = at_stage(stage, t0);
            let again = at(t0, 20.0);
            // The failure here was the microphone going; Retry waits for one to be back.
            let idle = Meters::default();
            wizard.tick(again, &lane(Some(MIC), &idle));
            let retry = wizard.start(again);
            assert_eq!(retry, [Command::KeepInputAwake(true)], "{stage:?}");
            commands.extend(retry);
            assert_eq!(held(&commands), 1);
            assert!(wizard.result().is_none() && wizard.failure().is_none());
            let view = wizard.view(again);
            assert_eq!(view.phase, CalibrationPhase::Silence);
            assert!(view.result.is_none() && view.failure.is_empty());
        }
    }

    #[test]
    fn start_does_nothing_without_a_microphone_or_in_the_middle_of_a_run() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let mut alone = CalibrationState::open(&lane(None, &idle), t0);
        assert!(alone.start(t0).is_empty());
        assert_eq!(alone.phase(), CalibrationPhase::Intro);
        assert!(!alone.view(t0).can_start());

        for stage in [Stage::Waking, Stage::Silence, Stage::Loud, Stage::Analysing] {
            let (mut wizard, _) = at_stage(stage, t0);
            assert!(wizard.start(at(t0, 1.0)).is_empty(), "{stage:?}");
            assert_eq!(wizard.stage, stage);
        }
    }

    #[test]
    fn between_runs_the_wizard_follows_the_lane_and_a_result_keeps_the_microphone_it_measured() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let mut wizard = CalibrationState::open(&lane(Some(MIC), &idle), t0);
        wizard.tick(t0, &lane(Some(OTHER), &idle));
        assert_eq!(wizard.view(t0).device, OTHER.1);
        wizard.tick(t0, &lane(None, &idle));
        assert_eq!(wizard.view(t0).device, OTHER.1, "the last one stays named");
        assert!(!wizard.view(t0).can_start(), "but Start waits for one");

        let (mut done, _) = at_stage(Stage::Result, t0);
        done.tick(at(t0, 11.0), &lane(Some(OTHER), &idle));
        assert_eq!(done.view(t0).device, MIC.1);
        assert_eq!(done.result().expect("result").microphone.node_name, MIC.0);
    }

    #[test]
    fn rumble_in_the_silence_moves_the_high_pass_to_120_hz() {
        let mut room = quiet_room();
        room.capture_low_share = 0.35;
        let (wizard, _) = run(MIC, &room, &talking(), &shouting());
        let result = wizard.result().expect("a result");
        assert!(result.measurement.low_band_share > LOW_BAND_LIMIT);
        assert_eq!(result.recommendation.highpass_hz, 120.0);

        let (flat, _) = run(MIC, &quiet_room(), &talking(), &shouting());
        assert_eq!(
            flat.result().expect("result").recommendation.highpass_hz,
            80.0
        );
    }

    #[test]
    fn the_clipped_share_counts_samples_on_every_channel() {
        let t0 = Instant::now();
        let (mut wizard, _) = measuring(MIC, t0);
        wizard.tick(at(t0, 3.0), &lane(Some(MIC), &quiet_room()));
        wizard.tick(at(t0, 8.0), &lane(Some(MIC), &talking()));
        // 2 s at 48 kHz in stereo is 192 000 samples; 192 of them clipped is 0.1 %.
        let loud = counted(2.0, -12.0, 0.0, 192, -56.0);
        let stereo = Lane {
            channels: 2,
            ..lane(Some(MIC), &loud)
        };
        wizard.tick(at(t0, 10.0), &stereo);
        wizard.tick(at(t0, 10.5), &stereo);
        let m = wizard.result().expect("result").measurement;
        assert!((m.clipped_ratio - 0.001).abs() < 1e-6, "{m:?}");
        assert!((wizard.view(t0).result.expect("table").clipped_percent - 0.1).abs() < 1e-4);
    }

    // ---- the formulas (design §8) --------------------------------------------------------------

    #[test]
    fn the_gate_is_eight_over_the_floor_backed_off_to_twelve_under_speech_but_never_within_four() {
        // Room to spare: eight over the floor.
        assert_eq!(
            recommend(&measured(-60.0, -25.0, -5.0)).gate_threshold_db,
            -52.0
        );
        // A quiet talker: twelve under the speech, which is less than eight over the floor.
        assert_eq!(
            recommend(&measured(-60.0, -43.0, -30.0)).gate_threshold_db,
            -55.0
        );
        // Speech close to the floor: never nearer the floor than four, even where the two bounds
        // cross. Strong suppression takes eight off the floor first.
        let close = |floor| {
            let m = measured(floor, -52.0, -40.0);
            let pinned = |level| {
                Recommendation::from_measurement(&m, MicrophoneKind::Unknown, level)
                    .gate_threshold_db
            };
            (pinned(Some(DenoiseLevel::Off)), pinned(None))
        };
        assert_eq!(close(-60.0), (-56.0, -64.0));
        // Rounded up to a whole decibel, so the four are kept.
        assert_eq!(close(-60.4), (-56.0, -64.0));
        assert_eq!(close(-57.4), (-53.0, -61.0));
        // And held to what the gate accepts.
        assert_eq!(
            recommend(&measured(-120.0, -30.0, -10.0)).gate_threshold_db,
            -90.0
        );
    }

    #[test]
    fn the_compressor_starts_six_under_the_speaking_level_at_three_to_one() {
        let r = recommend(&measured(-60.0, -25.0, -5.0));
        assert_eq!(
            (r.compressor_threshold_db, r.compressor_ratio),
            (-31.0, 3.0)
        );
        assert_eq!(
            recommend(&measured(-90.0, -70.0, -50.0)).compressor_threshold_db,
            -60.0
        );
    }

    #[test]
    fn the_makeup_brings_compressed_speech_to_minus_eighteen_and_stops_at_eighteen_either_way() {
        // −25 RMS, −4 of compression: −29, so +11 to reach −18.
        assert_eq!(recommend(&measured(-60.0, -25.0, -5.0)).makeup_db, 11.0);
        assert_eq!(recommend(&measured(-60.0, -14.0, -2.0)).makeup_db, 0.0);
        assert_eq!(recommend(&measured(-80.0, -50.0, -30.0)).makeup_db, 18.0);
        assert_eq!(recommend(&measured(-40.0, 10.0, 12.0)).makeup_db, -18.0);
    }

    #[test]
    fn the_ceiling_comes_down_to_minus_six_only_past_a_thousandth_of_the_samples_clipping() {
        let mut m = measured(-60.0, -25.0, -5.0);
        m.clipped_ratio = 0.001;
        assert_eq!(recommend(&m).ceiling_db, -3.0);
        m.clipped_ratio = 0.0011;
        assert_eq!(recommend(&m).ceiling_db, -6.0);
    }

    #[test]
    fn the_denoiser_follows_the_room_under_the_voice_in_ten_decibel_steps() {
        // Speech at the reference level, where the room under the voice is the floor itself.
        for (floor, level) in [
            (-75.0, DenoiseLevel::Off),
            (-60.5, DenoiseLevel::Off),
            (-60.0, DenoiseLevel::Light),
            (-50.5, DenoiseLevel::Light),
            (-50.0, DenoiseLevel::Medium),
            (-40.5, DenoiseLevel::Medium),
            (-40.0, DenoiseLevel::Strong),
            (-30.0, DenoiseLevel::Strong),
        ] {
            assert_eq!(
                recommend(&measured(floor, REFERENCE_SPEECH_DB, -8.0)).denoise,
                level,
                "{floor}"
            );
        }
    }

    #[test]
    fn the_same_room_gets_the_same_answer_at_three_input_gains() {
        for (floor, speech, crest, denoise, preset) in [
            // The reference: a quiet home office and a desk microphone.
            (-57.0, -28.0, 20.0, DenoiseLevel::Light, CLEAN_VOICE),
            (-65.0, -28.0, 20.0, DenoiseLevel::Off, CLEAN_VOICE),
            // A fan 20 dB under the voice.
            (-48.0, -28.0, 20.0, DenoiseLevel::Medium, CLEAN_VOICE),
            (-43.0, -28.0, 20.0, DenoiseLevel::Medium, LAPTOP_MIC),
            (-38.0, -28.0, 20.0, DenoiseLevel::Strong, LAPTOP_MIC),
            (-48.0, -28.0, 8.0, DenoiseLevel::Medium, HEADSET),
        ] {
            let mut wanted = Vec::new();
            for gain in [-20.0, 0.0, 20.0] {
                let r = recommend(&measured(
                    floor + gain,
                    speech + gain,
                    speech + gain + crest,
                ));
                assert_eq!(
                    (r.denoise, r.preset),
                    (denoise, preset),
                    "{floor} under {speech} at {gain:+} dB"
                );
                let heard = floor + gain - sure_suppression_db(denoise);
                assert!(r.gate_threshold_db >= heard + 4.0);
                assert!(r.makeup_db.abs() <= MAKEUP_LIMIT_DB);
                wanted.push(r.wanted_makeup_db);
            }
            assert_eq!(wanted, [34.0, 14.0, -6.0]);
        }
        // The audit's two: a quiet microphone by a fan used to get no suppression at all, and a
        // hot one in a quiet room Medium over Laptop Mic.
        let quiet = recommend(&measured(-62.0, -42.0, -22.0));
        assert_eq!(
            (quiet.denoise, quiet.preset),
            (DenoiseLevel::Medium, CLEAN_VOICE)
        );
        let hot = recommend(&measured(-42.0, -10.0, 0.0));
        assert_eq!(
            (hot.denoise, hot.preset),
            (DenoiseLevel::Light, CLEAN_VOICE)
        );
    }

    #[test]
    fn the_de_esser_keeps_its_place_under_the_voice_at_every_input_gain() {
        let threshold = |base: &str, speech: f32| {
            recommend(&measured(speech - 30.0, speech, speech + 20.0))
                .preset(shipped(base), "a", String::new())
                .deesser
                .expect("a de-esser")
                .threshold_db
        };
        // Where the recommended makeup is the preset's own, its threshold is too.
        for (base, speech, at) in [
            (CLEAN_VOICE, -20.0, -22.0),
            (HEADSET, -17.0, -26.0),
            (LAPTOP_MIC, -22.0, -18.0),
        ] {
            assert_eq!(threshold(base, speech), at, "{base}");
            // From there, decibel for decibel: past the makeup's limit as well.
            for gain in [-20.0, -8.0, 10.0] {
                assert_eq!(
                    threshold(base, speech + gain),
                    at + gain,
                    "{base} at {gain:+}"
                );
            }
        }
        // Held to what the de-esser takes.
        assert_eq!(threshold(CLEAN_VOICE, -70.0), -60.0);
        assert_eq!(threshold(CLEAN_VOICE, 10.0), 0.0);
    }

    #[test]
    fn the_high_pass_is_never_under_the_shipped_presets_own() {
        for name in [HEADSET, LAPTOP_MIC, CLEAN_VOICE] {
            let base = shipped(name);
            assert_eq!(
                shipped_highpass_hz(name),
                base.highpass_hz,
                "{name}: the page shows what Apply writes"
            );
            // Rumble can raise it, and no room lowers it.
            let mut r = recommend(&measured(-57.0, -28.0, -8.0));
            assert_eq!(r.highpass_hz, 80.0);
            let quiet = r.preset(base.clone(), "a", String::new());
            assert_eq!(quiet.highpass_hz, base.highpass_hz, "{name}");
            r.highpass_hz = 120.0;
            let rumble = r.preset(base, "a", String::new());
            assert_eq!(rumble.highpass_hz, 120.0, "{name}");
        }
        assert_eq!(recommend(&measured(-57.0, -28.0, -20.0)).highpass_hz, 120.0);
        assert_eq!(recommend(&measured(-40.0, -28.0, -8.0)).highpass_hz, 85.0);
    }

    #[test]
    fn the_denoisers_voice_probability_holds_the_gate_open_while_it_runs() {
        for name in [HEADSET, LAPTOP_MIC, CLEAN_VOICE] {
            for (floor, on) in [(-65.0, false), (-57.0, true), (-45.0, true), (-35.0, true)] {
                let r = recommend(&measured(floor, -28.0, -8.0));
                assert_eq!(r.denoise != DenoiseLevel::Off, on);
                let preset = r.preset(shipped(name), "a", String::new());
                assert_eq!(preset.vad_gate, on, "{name} over {floor}");
            }
        }
    }

    #[test]
    fn the_high_pass_goes_to_120_hz_only_past_a_quarter_of_rumble_in_the_silence() {
        let mut m = measured(-60.0, -25.0, -5.0);
        m.low_band_share = 0.25;
        assert_eq!(recommend(&m).highpass_hz, 80.0);
        m.low_band_share = 0.26;
        assert_eq!(recommend(&m).highpass_hz, 120.0);
    }

    #[test]
    fn behind_the_echo_canceller_a_lower_share_of_rumble_moves_the_high_pass() {
        // pa1: a fan's hum on Windows, whose canceller's high-pass has taken part of it first.
        let mut m = measured(-60.0, -25.0, -5.0);
        m.low_band_cancelled = true;
        m.low_band_share = 0.18;
        assert_eq!(recommend(&m).highpass_hz, 80.0);
        m.low_band_share = 0.27;
        assert_eq!(recommend(&m).highpass_hz, 120.0, "the reference fan");
        m.low_band_cancelled = false;
        assert_eq!(recommend(&m).highpass_hz, 120.0);
        m.low_band_share = 0.2;
        assert_eq!(recommend(&m).highpass_hz, 80.0);

        // The flag travels from the meters to the measurement.
        let mut room = quiet_room();
        room.capture_low_share = 0.2;
        room.capture_low_cancelled = true;
        let (wizard, _) = run(MIC, &room, &talking(), &shouting());
        let result = wizard.result().expect("a result");
        assert!(result.measurement.low_band_cancelled);
        assert_eq!(result.recommendation.highpass_hz, 120.0);
    }

    /// The meters of a run in a room with `share` of rumble at `room_db`, and of a voice of
    /// `pitch_hz` with `voice_share` of its energy down there; and the high-pass that comes of it.
    fn highpass_for(
        room_db: f32,
        share: f32,
        pitch_hz: f32,
        voice_share: f32,
        canceller: bool,
    ) -> f32 {
        let silence = Meters {
            capture_low_share: share,
            capture_low_cancelled: canceller,
            ..counted(3.0, room_db, room_db + 12.0, 0, room_db - 2.0)
        };
        let speech = Meters {
            capture_low_share: voice_share,
            capture_low_cancelled: canceller,
            capture_pitch_hz: pitch_hz,
            ..talking()
        };
        let (wizard, _) = run(MIC, &silence, &speech, &shouting());
        let result = wizard.result().expect("a result");
        assert_eq!(result.recommendation.preset, CLEAN_VOICE);
        result.recommendation.highpass_hz
    }

    #[test]
    fn a_low_voice_far_over_the_rumble_keeps_its_fundamental() {
        // A quiet room whose noise is mostly low: once 120 Hz, over the voice's own pitch.
        for canceller in [false, true] {
            for pitch in [85.0, 107.0, 125.0, 150.0] {
                assert_eq!(
                    highpass_for(-65.0, 0.4, pitch, 0.3, canceller),
                    80.0,
                    "{pitch} Hz, canceller {canceller}"
                );
            }
        }
    }

    #[test]
    fn a_low_voice_over_a_real_hum_gets_the_corner_that_stays_under_it() {
        for canceller in [false, true] {
            for (pitch, hz) in [(85.0, 80.0), (107.0, 80.0), (125.0, 90.0), (150.0, 110.0)] {
                let got = highpass_for(-46.0, 0.6, pitch, 0.3, canceller);
                assert_eq!(got, hz, "{pitch} Hz, canceller {canceller}");
                assert!(got < pitch);
            }
        }
    }

    #[test]
    fn a_high_voice_loses_the_rumble_as_before() {
        for canceller in [false, true] {
            for (room, share) in [(-65.0, 0.4), (-46.0, 0.6)] {
                assert_eq!(highpass_for(room, share, 210.0, 0.02, canceller), 120.0);
                // And nothing else than before where there is none.
                assert_eq!(highpass_for(room, 0.1, 210.0, 0.02, canceller), 80.0);
            }
        }
    }

    #[test]
    fn speech_without_a_pitch_is_judged_by_the_room_alone() {
        for (room, share, hz) in [(-65.0, 0.4, 120.0), (-46.0, 0.6, 120.0), (-65.0, 0.1, 80.0)] {
            assert_eq!(highpass_for(room, share, 0.0, 0.3, false), hz);
        }
    }

    #[test]
    fn a_loud_hum_is_not_taken_for_the_voice() {
        let pitch = |room_db: f32, hum_hz: f32, doubtful: bool| {
            let silence = Reading::of(&Meters {
                capture_low_share: 0.9,
                capture_pitch_hz: hum_hz,
                ..counted(3.0, room_db, room_db + 3.0, 0, room_db)
            });
            let speech = Reading::of(&Meters {
                capture_pitch_hz: 101.0,
                capture_pitch_doubtful: doubtful,
                ..talking()
            });
            voice_pitch_hz(&silence, &speech)
        };
        assert_eq!(pitch(-35.0, 100.0, false), None, "the hum's own");
        assert_eq!(pitch(-45.0, 100.0, false), Some(101.0), "too quiet for it");
        assert_eq!(pitch(-35.0, 120.0, false), Some(101.0), "not the hum's");
        assert_eq!(pitch(-40.0, 120.0, true), None, "perhaps a voice of 202 Hz");
        assert_eq!(
            pitch(-50.0, 120.0, true),
            Some(101.0),
            "too quiet to spoil it"
        );
        // A 50 Hz hum with its harmonics, or a broad rumble, has no pitch the meter can tell.
        assert_eq!(pitch(-35.0, 0.0, true), None);
        assert_eq!(pitch(-35.0, 0.0, false), Some(101.0));
    }

    /// Words of 300 ms with 150 ms between them: a voice's harmonics through three formants, its
    /// pitch gliding and shaking a little, at one part in twenty-five of full scale.
    fn voice(fs: f32, hz: f32, formants: [f32; 3], frames: usize) -> Vec<f32> {
        use std::f32::consts::{PI, TAU};
        let count = (3_500.0 / hz) as usize;
        let gains: Vec<f32> = (1..=count)
            .map(|k| {
                let at = hz * k as f32;
                let through: f32 = formants
                    .iter()
                    .zip([80.0, 100.0, 130.0])
                    .map(|(f, width)| f * f / (f * f - at * at).hypot(at * width))
                    .product();
                through / k as f32
            })
            .collect();
        let mut phase = 0.0_f32;
        let wave: Vec<f32> = (0..frames)
            .map(|n| {
                let t = n as f32 / fs;
                let word = t % 0.45;
                let shake = 1.0 + 0.01 * (t * 37.0 * TAU).sin();
                phase = (phase + hz * shake * ((word / 0.3 - 0.5) * 0.17).exp2() / fs) % 1.0;
                if word > 0.3 {
                    return 0.0;
                }
                let sum: f32 = (1..)
                    .zip(&gains)
                    .map(|(k, gain)| {
                        let k = k as f32;
                        gain * ((phase * k + k * k * 0.37) % 1.0 * TAU).sin()
                    })
                    .sum();
                (word / 0.3 * PI).sin() * sum
            })
            .collect();
        at_rms(wave, 0.04)
    }

    fn at_rms(signal: Vec<f32>, rms: f32) -> Vec<f32> {
        let is = (signal.iter().map(|x| x * x).sum::<f32>() / signal.len() as f32).sqrt();
        signal.into_iter().map(|x| x / is * rms).collect()
    }

    #[test]
    fn a_hum_under_a_voice_costs_neither_the_high_nor_the_low_one_its_corner() {
        // From the signal to the corner, through the engine that listens in the real lane.
        const FS: f32 = 16_000.0;
        let heard = |mut signal: Vec<f32>| {
            let mut engine = crossfx_dsp::input::InputEngine::new(FS, 160, 1);
            engine.reset_capture_stats();
            for block in signal.chunks_mut(160) {
                engine.process(block, 1);
            }
            Reading::of(&engine.meters())
        };
        for (hum_hz, under_db) in [(100.0, 8.0), (100.0, 12.0), (120.0, 10.0), (120.0, 15.0)] {
            let level = 0.04 * 10.0_f32.powf(-under_db / 20.0);
            let hum = |frames: usize| {
                let wave = (0..frames).map(|n| {
                    let turn = n as f32 / FS * hum_hz % 1.0 * std::f32::consts::TAU;
                    turn.sin() + 0.3 * (2.0 * turn).sin()
                });
                at_rms(wave.collect(), level)
            };
            let silence = heard(hum(48_000));
            for hz in [90.0, 110.0, 183.0, 201.0, 219.0, 246.0, 273.0] {
                for formants in [
                    [750.0, 1200.0, 2600.0],
                    [900.0, 1400.0, 2800.0],
                    [500.0, 1900.0, 2600.0],
                ] {
                    let speech = voice(FS, hz, formants, 80_000);
                    let mixed = speech.iter().zip(hum(80_000)).map(|(x, y)| x + y);
                    let speech = heard(mixed.collect());
                    let mut m = measured(-57.0, -28.0, -8.0);
                    m.low_band_share = silence.low_share;
                    m.pitch_hz = voice_pitch_hz(&silence, &speech);
                    m.voice_over_rumble_db = voice_over_rumble_db(&silence, &speech);
                    let got = measured_highpass_hz(&m);
                    let what = format!("{hz} Hz, {formants:?}, {hum_hz} Hz {under_db} dB under");
                    if hz > 160.0 {
                        assert_eq!(got, 120.0, "{what}: heard {:?}", speech.pitch_hz);
                    } else if under_db >= 10.0 {
                        assert_eq!(got, 80.0, "{what}: heard {:?}", speech.pitch_hz);
                    }
                }
            }
        }
    }

    #[test]
    fn rumble_and_voice_are_compared_only_where_both_were_heard_alike() {
        let silence = Reading::of(&Meters {
            capture_low_share: 0.5,
            ..quiet_room()
        });
        let speech = Reading::of(&Meters {
            capture_low_share: 0.25,
            ..talking()
        });
        let over = voice_over_rumble_db(&silence, &speech).expect("heard alike");
        assert!((over - 24.0).abs() < 0.1, "{over}");
        let cancelled = Reading {
            low_cancelled: true,
            ..speech
        };
        assert_eq!(voice_over_rumble_db(&silence, &cancelled), None);
    }

    #[test]
    fn a_low_crest_is_a_headset_a_room_near_the_voice_a_laptop_and_anything_else_clean_voice() {
        // Peaks 9 dB over the RMS: a boom close to the mouth, whatever the room.
        assert_eq!(recommend(&measured(-40.0, -20.0, -11.0)).preset, HEADSET);
        // A crest of 10 is not low. Sixteen decibels between the room and the voice are a laptop,
        // seventeen are not.
        assert_eq!(recommend(&measured(-36.0, -20.0, -10.0)).preset, LAPTOP_MIC);
        assert_eq!(recommend(&measured(-37.0, -20.0, -2.0)).preset, CLEAN_VOICE);
        assert_eq!(recommend(&measured(-65.0, -25.0, -5.0)).preset, CLEAN_VOICE);
    }

    #[test]
    fn the_floor_is_the_quietest_block_held_between_the_silences_rms_and_six_under_it() {
        let reading = |rms_db: f32, quietest_db: f32| Reading {
            frames: 1,
            rms_db,
            peak_db: rms_db,
            clipped: 0,
            low_share: 0.0,
            low_cancelled: false,
            pitch_hz: None,
            pitch_doubtful: false,
            quietest_db,
        };
        assert_eq!(floor_db(&reading(-50.0, -53.0)), -53.0);
        // A cough in the silence: the RMS rose, the quietest block did not.
        assert_eq!(floor_db(&reading(-40.0, -53.0)), -46.0);
        // One quiet moment in a room that is not steady.
        assert_eq!(floor_db(&reading(-60.0, -100.0)), -66.0);
        // A block over the RMS — the phase's zeros left out of one and not the other — is not
        // believed either.
        assert_eq!(floor_db(&reading(-60.0, -58.0)), -60.0);
        assert_eq!(floor_db(&reading(-60.0, f32::NAN)), -60.0);
    }

    // ---- 1.1.3: playback, what the device is, a pinned suppression ---------------------------

    #[test]
    fn sound_played_in_the_silence_or_the_speech_is_said_and_stops_nothing() {
        // The phases' looks every 50 ms, with something playing between `from` and `to`.
        let played = |from: f32, to: f32, speech: &Meters| {
            let t0 = Instant::now();
            let (mut wizard, _) = measuring(MIC, t0);
            let phases = [(3.0, quiet_room()), (8.0, *speech), (10.6, shouting())];
            for look in 1..=212_u16 {
                let seconds = f32::from(look) * 0.05;
                let meters = phases
                    .iter()
                    .find(|(end, _)| seconds <= end + 0.01)
                    .map_or_else(shouting, |(_, meters)| *meters);
                let lane = Lane {
                    playing: seconds > from && seconds <= to,
                    ..lane(Some(MIC), &meters)
                };
                wizard.tick(at(t0, seconds), &lane);
            }
            wizard
        };
        for (from, to, said) in [
            (0.0, 0.0, false),
            (1.0, 1.4, false), // A notification.
            (1.0, 2.0, true),
            (5.0, 6.0, true),
            (2.7, 3.4, false),  // Short in each of the two phases.
            (8.5, 10.0, false), // The loud phase: only its clipping counts.
        ] {
            let wizard = played(from, to, &talking());
            assert_eq!(wizard.phase(), CalibrationPhase::Result, "{from}..{to}");
            let advice = said.then_some(Advice::Playing);
            assert_eq!(wizard.advice(), advice, "{from}..{to}");
            assert!(wizard.view(Instant::now()).can_apply(), "{from}..{to}");
        }

        // Music drowned the speech: more level would not help.
        let drowned = counted(5.0, -54.0, -40.0, 0, -57.0);
        let mut wizard = played(0.0, 8.0, &drowned);
        assert_eq!(wizard.failure(), Some(Failure::NoSpeech));
        assert_eq!(wizard.advice(), Some(Advice::Playing));
        // The next run starts with a clean slate.
        wizard.start(Instant::now());
        assert!(!wizard.played);
    }

    #[test]
    fn playback_is_said_before_anything_measured_under_it() {
        let m = Measurement {
            clipped_ratio: 0.5,
            ..measured(-70.0, -50.0, -30.0)
        };
        assert_eq!(Advice::on_result(&m, true), Some(Advice::Playing));
        assert_eq!(Advice::on_result(&m, false), Some(Advice::Distorted));
        assert!(!Advice::Playing.is_about_the_level());
        assert!(Advice::Distorted.is_about_the_level());
    }

    #[test]
    fn a_microphone_windows_says_is_bluetooth_is_waited_for_like_one() {
        let t0 = Instant::now();
        let zeros = counted(0.0, -120.0, -120.0, 0, -100.0);
        let bluetooth = Lane {
            bluetooth: true,
            ..lane(Some(MIC), &zeros)
        };
        let mut wizard = CalibrationState::open(&bluetooth, t0);
        wizard.start(t0);
        wizard.tick(at(t0, 4.9), &bluetooth);
        assert_eq!(wizard.stage, Stage::Waking);
        let commands = wizard.tick(at(t0, 5.0), &bluetooth);
        assert_eq!(wizard.failure(), Some(Failure::NoSignal));
        assert_eq!(commands, [Command::KeepInputAwake(false)]);
    }

    #[test]
    fn what_the_device_says_it_is_chooses_the_preset_before_the_crest_and_the_room_do() {
        use MicrophoneKind::{BuiltIn, Headset, Unknown};
        let quiet = measured(-57.0, -28.0, -8.0);
        let noisy = measured(-40.0, -28.0, -8.0);
        let boom = measured(-57.0, -28.0, -20.0);
        for (m, kind, preset) in [
            (&quiet, Unknown, CLEAN_VOICE),
            (&quiet, Headset, HEADSET),
            (&quiet, BuiltIn, LAPTOP_MIC),
            (&noisy, Unknown, LAPTOP_MIC),
            (&noisy, Headset, HEADSET),
            (&boom, Unknown, HEADSET),
            (&boom, BuiltIn, LAPTOP_MIC),
        ] {
            let r = Recommendation::from_measurement(m, kind, None);
            assert_eq!(r.preset, preset, "{kind:?} {m:?}");
            // The room still decides the suppression.
            assert_eq!(r.denoise, recommend(m).denoise);
        }
    }

    #[test]
    fn the_gate_is_set_for_the_room_the_suppression_leaves() {
        let gate = |m: &Measurement, pinned| {
            let r = Recommendation::from_measurement(m, MicrophoneKind::Unknown, pinned);
            (r.denoise, r.gate_threshold_db)
        };
        // A fan eight decibels under the voice: four under it, the gate took word endings.
        let fan = measured(-38.0, -30.0, -10.0);
        assert_eq!(gate(&fan, None), (DenoiseLevel::Strong, -42.0));
        let louder = measured(-45.0, -30.0, -10.0);
        assert_eq!(gate(&louder, None), (DenoiseLevel::Medium, -42.0));
        // A room with space under the voice keeps its eight decibels.
        assert_eq!(
            gate(&measured(-57.0, -28.0, -8.0), None),
            (DenoiseLevel::Light, -49.0)
        );
        // Pinned off, the gate hears the whole room; pinned higher, the preset's own level counts.
        for pinned in DenoiseLevel::ALL {
            let expected = match pinned {
                DenoiseLevel::Off => -34.0,
                DenoiseLevel::Light => -37.0,
                DenoiseLevel::Medium => -39.0,
                DenoiseLevel::Strong => -42.0,
            };
            assert_eq!(
                gate(&fan, Some(pinned)),
                (DenoiseLevel::Strong, expected),
                "{pinned:?}"
            );
        }
        assert_eq!(gate(&louder, Some(DenoiseLevel::Strong)).1, -42.0);
        // Never within four decibels of what the suppression surely leaves.
        for floor in -80_i16..-30 {
            for over in 6_i16..40 {
                let (floor, speech) = (f32::from(floor), f32::from(floor + over));
                let (denoise, gate) = gate(&measured(floor, speech, speech + 20.0), None);
                assert!(gate >= floor - sure_suppression_db(denoise) + 4.0);
            }
        }
    }

    #[test]
    fn a_suppression_pinned_in_the_settings_is_the_one_the_result_shows() {
        let t0 = Instant::now();
        let (mut wizard, _) = measuring(MIC, t0);
        for (seconds, meters) in [
            (3.0, quiet_room()),
            (8.0, talking()),
            (10.0, shouting()),
            (10.5, shouting()),
        ] {
            let lane = Lane {
                pinned_denoise: Some(DenoiseLevel::Strong),
                ..lane(Some(MIC), &meters)
            };
            wizard.tick(at(t0, seconds), &lane);
        }
        let r = &wizard.result().expect("a result").recommendation;
        assert_eq!(r.denoise, DenoiseLevel::Light);
        let lines = r.lines();
        let line = lines.last().expect("six lines");
        assert_eq!(line, "Noise suppression: Strong (set in Settings)");

        // The preset keeps its own level for the day the pin goes, and the voice probability of
        // whichever runs holds its gate open.
        let preset = r.preset(shipped(CLEAN_VOICE), "x", String::new());
        assert_eq!(preset.denoise_level(), DenoiseLevel::Light);
        let off = Recommendation::from_measurement(
            &measured(-75.0, -28.0, -8.0),
            MicrophoneKind::Unknown,
            Some(DenoiseLevel::Medium),
        );
        let preset = off.preset(shipped(CLEAN_VOICE), "x", String::new());
        assert_eq!((preset.rnnoise, preset.vad_gate), (false, true));
    }

    fn shipped(name: &str) -> InputPreset {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/presets/Input")
            .join(format!("{name}.toml"));
        InputPreset::load(&path).expect("a shipped voice preset")
    }

    #[test]
    fn the_numbers_go_over_the_shipped_preset_and_everything_else_is_kept() {
        let base = shipped(HEADSET);
        let mut m = measured(-44.0, -24.0, -16.0);
        m.clipped_ratio = 0.01;
        let r = recommend(&m);
        assert_eq!(r.preset, HEADSET);
        let preset = r.preset(base.clone(), "Calibrated — Boom", "measured".to_owned());

        assert_eq!(preset.name, "Calibrated — Boom");
        assert_eq!(preset.description, "measured");
        assert_eq!(preset.highpass_hz, 120.0);
        assert_eq!(
            preset.highpass_order, base.highpass_order,
            "the order is the preset's"
        );
        let gate = preset.gate.clone().expect("a gate");
        assert_eq!(gate.threshold_db, -36.0);
        assert_eq!(gate.detection, Detection::Rms);
        assert_eq!(
            gate.range_db,
            base.gate.as_ref().expect("base gate").range_db
        );
        let compressor = preset.compressor.clone().expect("a compressor");
        assert_eq!((compressor.threshold_db, compressor.ratio), (-30.0, 3.0));
        assert_eq!(
            compressor.attack_ms,
            base.compressor.as_ref().expect("base compressor").attack_ms
        );
        assert_eq!((preset.makeup_db, preset.ceiling_db), (10.0, -6.0));
        assert_eq!(preset.denoise_level(), DenoiseLevel::Medium);
        assert!(preset.rnnoise && preset.vad_gate);
        assert_eq!(preset.eq, base.eq);
        // Seven under the preset's −26, as the makeup is seven over its +3.
        let deesser = preset.deesser.clone().expect("a de-esser");
        assert_eq!(
            Some(DeEsser {
                threshold_db: -26.0,
                ..deesser.clone()
            }),
            base.deesser
        );
        assert_eq!(deesser.threshold_db, -33.0);
        assert_eq!(preset.chain, base.chain);

        // What the chain would run, and nothing the engine would have to clamp.
        let params = preset.to_params();
        let mut sanitised = params;
        sanitised.sanitise();
        assert_eq!(params, sanitised);
        assert_eq!(params.gate_threshold_db, -36.0);
        assert!(params.gate_on && params.compressor_on);
    }

    #[test]
    fn the_denoiser_table_follows_the_recommendation_and_off_removes_it() {
        let laptop = shipped(LAPTOP_MIC);
        assert_eq!(laptop.denoise_level(), DenoiseLevel::Medium);
        let mut same = recommend(&measured(-37.0, -20.0, -2.0));
        assert_eq!(same.denoise, DenoiseLevel::Medium);
        let kept = same.preset(laptop.clone(), "a", String::new());
        assert_eq!(
            kept.denoise, laptop.denoise,
            "the base's own tuning of the level"
        );

        same.denoise = DenoiseLevel::Off;
        let off = same.preset(laptop.clone(), "a", String::new());
        assert_eq!((off.denoise.clone(), off.rnnoise), (None, false));

        let clean = shipped(CLEAN_VOICE);
        let strong = recommend(&measured(-30.0, -20.0, -2.0));
        assert_eq!(strong.denoise, DenoiseLevel::Strong);
        let on = strong.preset(clean, "a", String::new());
        assert_eq!(on.denoise_level(), DenoiseLevel::Strong);
        assert!(on.rnnoise);
    }

    #[test]
    fn a_base_with_stages_switched_off_gets_them_from_the_reference_voice() {
        let bare = InputPreset {
            gate: None,
            compressor: None,
            highpass_order: 0,
            ..InputPreset::default()
        };
        let preset = recommend(&measured(-60.0, -25.0, -5.0)).preset(bare, "a", String::new());
        assert!(preset.gate.is_some() && preset.compressor.is_some());
        assert_eq!(preset.highpass_order, InputPreset::default().highpass_order);
    }

    #[test]
    fn the_calibrated_name_is_one_the_preset_name_editor_would_have_accepted() {
        assert_eq!(
            calibrated_preset_name("fifine Microphone Analogue Stereo"),
            "Calibrated — fifine Microphone Analogue Stereo"
        );
        assert_eq!(
            calibrated_preset_name("USB Audio: \"Pro\"  <Mic> / 2\t"),
            "Calibrated — USB Audio Pro Mic 2"
        );
        assert_eq!(calibrated_preset_name(" ?* "), "Calibrated");
        let long = calibrated_preset_name(&"Very Long Microphone Name ".repeat(5));
        assert!(
            long.chars().count() <= crate::app::MAX_PRESET_NAME_CHARS,
            "{long}"
        );
        assert!(!long.ends_with(' '));
        // 0.4.0 audit #15: a Cyrillic device name reaches the bytes the original FxSound for
        // Windows reads a name in before it reaches sixty-four characters.
        let cyrillic = calibrated_preset_name(&"Микрофон ".repeat(8));
        assert!(
            cyrillic.len() <= crossfx_preset::MAX_NAME_BYTES,
            "{cyrillic}"
        );
        assert!(cyrillic.starts_with("Calibrated — Микрофон"));
        assert!(!cyrillic.ends_with(' '));
    }

    #[test]
    fn every_line_names_its_setting_and_carries_its_number() {
        let mut m = measured(-55.0, -25.0, -5.0);
        m.low_band_share = 0.5;
        assert_eq!(
            recommend(&m).lines(),
            [
                "High-pass 120 Hz",
                "Gate −47 dB",
                "Compressor −31 dB, ratio 3:1",
                "Makeup gain +11 dB",
                "Ceiling −3 dB",
                "Noise suppression: Mild",
            ]
        );
    }

    #[test]
    fn a_gain_reads_with_its_sign_and_a_real_minus() {
        assert_eq!(signed_db(6.2), "+6 dB");
        assert_eq!(signed_db(-41.6), "−42 dB");
        assert_eq!(signed_db(-0.3), "0 dB");
        assert_eq!(signed_db(0.0), "0 dB");
    }

    #[test]
    fn only_a_bluez_node_is_a_bluetooth_microphone() {
        let named = |node_name: &str| Microphone {
            node_name: node_name.to_owned(),
            ..Microphone::default()
        };
        assert!(named("bluez_input.00:11:22:33:44:55").is_bluetooth());
        assert!(named("bluez_input.00_11_22_33_44_55.0").is_bluetooth());
        assert!(named("bluez_source.00_11_22_33_44_55.headset_head_unit").is_bluetooth());
        assert!(!named("alsa_input.usb-Blue_Yeti").is_bluetooth());
    }

    #[test]
    fn every_language_fits_each_reason_in_its_two_lines_and_each_setting_on_its_line() {
        use crossfx_core::i18n::{Catalogue, LANGUAGES};
        use crossfx_ui::dialogs::calibration::{advice_rect, failure_rect, line_rect, wizard};
        use crossfx_ui::dialogs::{content_rect, small_font};
        use eframe::egui;

        // The English keys, as `Failure::text` passes them to `tr`; each numeric line at its
        // widest value, and the noise-suppression line at every level below.
        let failure_keys = [
            "No microphone is selected.",
            "The microphone sent no sound within 5 seconds.",
            "The microphone delivered no signal.",
            "No speech was heard. Speak closer to the microphone.",
            "The microphone changed during the measurement.",
        ];
        let advice_keys =
            [Advice::TooQuiet, Advice::Distorted, Advice::NothingHeard].map(Advice::text);
        let lines: [(&str, &[&str]); 5] = [
            ("High-pass %s", &["120 Hz"]),
            ("Gate %s", &["−90 dB"]),
            ("Compressor %s, ratio %s", &["−60 dB", "3:1"]),
            ("Makeup gain %s", &["+18 dB"]),
            ("Ceiling %s", &["−6 dB"]),
        ];

        let ctx = egui::Context::default();
        ctx.set_fonts(crossfx_ui::theme::font_definitions());
        let result = content_rect(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            wizard::RESULT_WINDOW_SIZE,
        ));
        let page = content_rect(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            wizard::WINDOW_SIZE,
        ));
        // The advice's own rect, on the page it is the only thing to make taller.
        let advised = CalibrationView {
            phase: CalibrationPhase::Result,
            advice: Advice::TooQuiet.text(),
            ..CalibrationView::default()
        };
        let advice = advice_rect(
            content_rect(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                advised.window_size(),
            )),
            false,
        );
        let mut problems = Vec::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.painter();
            // The measure is real: three lines of text do not fit in two.
            let three = painter
                .layout(
                    "word ".repeat(40),
                    small_font(),
                    egui::Color32::PLACEHOLDER,
                    failure_rect(page).width(),
                )
                .size()
                .y;
            assert!(three > failure_rect(page).height(), "{three}");
            for language in &LANGUAGES {
                let table = (language.code != "en").then(|| Catalogue::for_language(language));
                let say = |key: &str| {
                    table
                        .as_ref()
                        .and_then(|t| t.get(key))
                        .unwrap_or(key)
                        .to_owned()
                };
                let sentences = failure_keys
                    .iter()
                    .map(|key| (*key, failure_rect(page)))
                    .chain(advice_keys.iter().map(|key| (key.as_str(), advice)));
                for (key, room) in sentences {
                    let text = say(key);
                    let height = painter
                        .layout(
                            text.clone(),
                            small_font(),
                            egui::Color32::PLACEHOLDER,
                            room.width(),
                        )
                        .size()
                        .y;
                    if height > room.height() {
                        problems.push(format!("{}: {text:?} is {height:.0} tall", language.code));
                    }
                }
                let numbers = lines.iter().map(|(key, values)| {
                    values
                        .iter()
                        .fold(say(key), |text, value| text.replacen("%s", value, 1))
                });
                // Each level, translated as `Recommendation::lines` translates it: which is the
                // widest depends on the language — "Off" is, in French and Polish.
                let levels = DenoiseLevel::ALL.iter().map(|level| {
                    say("Noise suppression: %s").replacen("%s", &say(level.label()), 1)
                });
                for text in numbers.chain(levels) {
                    let width = painter
                        .layout_no_wrap(text.clone(), small_font(), egui::Color32::PLACEHOLDER)
                        .size()
                        .x;
                    if width > line_rect(result, 0).width() {
                        problems.push(format!("{}: {text:?} is {width:.0} wide", language.code));
                    }
                }
            }
        })
        .drop_without_applying_deltas();
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}

#[cfg(test)]
mod capture_hold_tests {
    use super::*;
    use crossfx_core::apo::CaptureApoHoldOutcome as Outcome;

    fn at(t0: Instant, seconds: f32) -> Instant {
        t0 + Duration::from_secs_f32(seconds)
    }

    fn counted(seconds: f32, rms_db: f32, peak_db: f32, clipped: u64, floor_db: f32) -> Meters {
        let frames = (seconds * 48_000.0) as u64;
        Meters {
            capture_frames: frames,
            capture_sum_squares: 10_f64.powf(f64::from(rms_db) / 10.0) * frames as f64,
            capture_peak: 10_f32.powf(peak_db / 20.0),
            capture_clipped: clipped,
            capture_floor_db: floor_db,
            noise_floor_db: floor_db,
            input_rms_db: rms_db,
            ..Meters::default()
        }
    }

    fn quiet_room() -> Meters {
        counted(3.0, -55.0, -40.0, 0, -57.0)
    }

    fn talking() -> Meters {
        counted(5.0, -28.0, -8.0, 0, -56.0)
    }

    fn shouting() -> Meters {
        counted(2.0, -16.0, -2.0, 0, -56.0)
    }

    fn capture_lane<'a>(
        microphone: Option<(&'a str, &'a str)>,
        meters: &'a Meters,
        raw_supported: Option<bool>,
    ) -> Lane<'a> {
        Lane {
            microphone,
            bluetooth: false,
            kind: MicrophoneKind::Unknown,
            capture: Capture::default(),
            processing: true,
            channels: 1,
            meters,
            playing: false,
            pinned_denoise: None,
            capture_apo: Some(CaptureApo {
                active: true,
                raw_supported,
            }),
        }
    }

    fn hold_commands(commands: &[Command]) -> Vec<(u64, bool)> {
        commands
            .iter()
            .filter_map(|command| match command {
                Command::HoldCaptureApo { token, hold } => Some((*token, *hold)),
                _ => None,
            })
            .collect()
    }

    fn start_token(commands: &[Command]) -> u64 {
        hold_commands(commands)
            .into_iter()
            .find_map(|(token, hold)| hold.then_some(token))
            .expect("a hold command")
    }

    #[test]
    fn raw_capture_asks_for_no_hold() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let lane = capture_lane(Some(("mic", "Mic")), &idle, Some(true));
        let mut wizard = CalibrationState::open(&lane, t0);
        let started = wizard.start(t0);
        assert_eq!(
            started,
            vec![
                Command::KeepInputAwake(true),
                Command::CaptureMeasurement(true)
            ]
        );
        assert_eq!(
            wizard.cancel(),
            vec![
                Command::KeepInputAwake(false),
                Command::CaptureMeasurement(false)
            ]
        );
    }

    #[test]
    fn non_raw_capture_waits_for_the_new_lock_ack_and_releases_once() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let lane = capture_lane(Some(("mic", "Mic")), &idle, Some(false));
        let mut wizard = CalibrationState::open(&lane, t0);
        let started = wizard.start(t0);
        let token = start_token(&started);
        assert_eq!(
            started,
            vec![
                Command::KeepInputAwake(true),
                Command::CaptureMeasurement(true),
                Command::HoldCaptureApo { token, hold: true }
            ]
        );
        // Nothing is measured before the acknowledgement, even if the lane would process.
        let sounding = counted(0.5, -40.0, -20.0, 0, -50.0);
        let lane_sounding = capture_lane(Some(("mic", "Mic")), &sounding, Some(false));
        assert!(wizard.tick(t0, &lane_sounding).is_empty());
        assert_eq!(wizard.hold_outcome(token, Outcome::Pending, t0), []);
        assert_eq!(
            wizard.hold_outcome(token.wrapping_add(1000), Outcome::Confirmed, t0),
            []
        );
        assert_eq!(wizard.hold_outcome(token, Outcome::Confirmed, t0), []);
        // Now the wake completes and each phase resets its counters.
        let entered = wizard.tick(t0, &lane_sounding);
        assert_eq!(entered, vec![Command::ResetCaptureStats]);
        let mut commands = Vec::new();
        commands.extend(wizard.tick(
            at(t0, 3.0),
            &capture_lane(Some(("mic", "Mic")), &quiet_room(), Some(false)),
        ));
        commands.extend(wizard.tick(
            at(t0, 8.0),
            &capture_lane(Some(("mic", "Mic")), &talking(), Some(false)),
        ));
        commands.extend(wizard.tick(
            at(t0, 10.0),
            &capture_lane(Some(("mic", "Mic")), &shouting(), Some(false)),
        ));
        assert_eq!(
            hold_commands(&commands),
            vec![(token, false)],
            "the hold is released exactly once at the end"
        );
        assert_eq!(
            commands
                .iter()
                .filter(|command| **command == Command::CaptureMeasurement(false))
                .count(),
            1,
            "the capture measurement stream is released exactly once at the end"
        );
        assert_eq!(wizard.phase(), CalibrationPhase::Analysing);
        wizard.tick(
            at(t0, 10.5),
            &capture_lane(Some(("mic", "Mic")), &shouting(), Some(false)),
        );
        assert_eq!(wizard.phase(), CalibrationPhase::Result);
        let result = wizard.result().expect("result");
        assert_eq!(result.capture.raw, Some(false));
        assert!(wizard.cancel().is_empty(), "nothing more is released");
    }

    #[test]
    fn capture_hold_failures_stop_with_their_texts_and_release_the_hold_once() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let lane = capture_lane(Some(("mic", "Mic")), &idle, Some(false));
        for (outcome, failure, text) in [
            (
                Outcome::MicrophoneInUse,
                Failure::MicrophoneInUse,
                "Another program is using the microphone. Close it and try again.",
            ),
            (
                Outcome::CouldNotConfirm,
                Failure::CouldNotConfirmUnprocessed,
                "CrossFX could not confirm that the microphone's sound is unprocessed. Try again.",
            ),
            (
                Outcome::Released,
                Failure::CouldNotConfirmUnprocessed,
                "CrossFX could not confirm that the microphone's sound is unprocessed. Try again.",
            ),
        ] {
            let mut wizard = CalibrationState::open(&lane, t0);
            let started = wizard.start(t0);
            let token = start_token(&started);
            let commands = wizard.hold_outcome(token, outcome, at(t0, 1.0));
            assert_eq!(
                hold_commands(&commands),
                vec![(token, false)],
                "the hold is released once on the failure"
            );
            assert_eq!(
                commands,
                vec![
                    Command::KeepInputAwake(false),
                    Command::CaptureMeasurement(false),
                    Command::HoldCaptureApo { token, hold: false }
                ]
            );
            assert_eq!(wizard.phase(), CalibrationPhase::Failed);
            assert_eq!(wizard.failure(), Some(failure));
            assert_eq!(failure.text(), text);
            // A late outcome after the failure does nothing more.
            assert!(wizard.hold_outcome(token, outcome, at(t0, 1.5)).is_empty());
            assert!(wizard.cancel().is_empty());
            // Retry gets a fresh token.
            let restarted = wizard.start(at(t0, 2.0));
            let retry_token = start_token(&restarted);
            assert_ne!(retry_token, token, "a retry starts a new hold token");
            assert_eq!(
                hold_commands(&restarted),
                vec![(retry_token, true)],
                "a retry starts a new hold token"
            );
        }
    }

    #[test]
    fn cancelling_during_the_hold_releases_keep_awake_and_the_hold_once() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let lane = capture_lane(Some(("mic", "Mic")), &idle, None);
        let mut wizard = CalibrationState::open(&lane, t0);
        let started = wizard.start(t0);
        let token = start_token(&started);
        let commands = wizard.cancel();
        assert_eq!(
            commands,
            vec![
                Command::KeepInputAwake(false),
                Command::CaptureMeasurement(false),
                Command::HoldCaptureApo { token, hold: false }
            ]
        );
        assert!(wizard.cancel().is_empty(), "released exactly once");
        assert!(
            wizard
                .hold_outcome(token, Outcome::Confirmed, at(t0, 1.0))
                .is_empty()
        );
    }

    #[test]
    fn a_missing_ack_within_the_wake_timeout_fails_could_not_confirm() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let lane = capture_lane(Some(("mic", "Mic")), &idle, Some(false));
        let mut wizard = CalibrationState::open(&lane, t0);
        let started = wizard.start(t0);
        let token = start_token(&started);
        let commands = wizard.tick(at(t0, 5.0), &lane);
        assert_eq!(hold_commands(&commands), vec![(token, false)]);
        assert_eq!(wizard.failure(), Some(Failure::CouldNotConfirmUnprocessed));
    }

    #[test]
    fn a_released_hold_after_confirmation_fails_instead_of_measuring_processed_audio() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let lane = capture_lane(Some(("mic", "Mic")), &idle, Some(false));
        let mut wizard = CalibrationState::open(&lane, t0);
        let started = wizard.start(t0);
        let token = start_token(&started);
        assert!(
            wizard
                .hold_outcome(token, Outcome::Confirmed, at(t0, 0.5))
                .is_empty()
        );
        // Once confirmed, the engine can still release the hold early (path change, power off,
        // refresh): the wizard must stop instead of measuring a re-engaged signal.
        let commands = wizard.hold_outcome(token, Outcome::Released, at(t0, 1.0));
        assert_eq!(hold_commands(&commands), vec![(token, false)]);
        assert_eq!(wizard.phase(), CalibrationPhase::Failed);
        assert_eq!(wizard.failure(), Some(Failure::CouldNotConfirmUnprocessed));
        assert!(wizard.cancel().is_empty(), "released exactly once");
    }

    #[test]
    fn two_wizard_sessions_never_reuse_a_hold_token() {
        let t0 = Instant::now();
        let idle = Meters::default();
        let lane = capture_lane(Some(("mic", "Mic")), &idle, Some(false));
        let mut first = CalibrationState::open(&lane, t0);
        let first_started = first.start(t0);
        let first_token = start_token(&first_started);
        drop(first);
        let mut second = CalibrationState::open(&lane, t0);
        let second_started = second.start(t0);
        let second_token = start_token(&second_started);
        assert_ne!(first_token, second_token);
    }
}
