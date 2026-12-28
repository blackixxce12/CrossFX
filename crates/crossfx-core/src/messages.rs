//! The boundary between the GUI thread and the real-time audio thread.
//!
//! Two rules shape everything here:
//!
//! 1. **Nothing crossing into the audio thread may allocate, free, lock or block.** That rules out
//!    `Vec`, `String`, `Arc` clones and anything with a non-trivial `Drop`. Every type in this
//!    module is therefore `Copy` with fixed-size arrays, so handing one to the audio thread is a
//!    memcpy into a pre-allocated slot.
//! 2. **Parameters are state, not events.** The GUI publishes a complete [`DspParams`] snapshot
//!    and the audio thread reads the most recent one; a dropped intermediate value is harmless
//!    because the next one supersedes it. Only things that must not be coalesced (a reset, a
//!    preset load that resets filter state) travel as [`DspEvent`]s in a bounded ring.
//!
//! Device switching, preset file IO and anything else that can block happens on the control
//! thread and uses [`UiToAudio`] / [`AudioToUi`], which may allocate freely.

use serde::{Deserialize, Serialize};

use crate::apps::AppKey;
use crate::{
    AudioDevice, AudioStatus, DeEsserMode, DenoiseChannelMode, DenoiseControl, DenoiseLevel,
    DereverbLevel, Detection, DeviceDirection, Effect, EqBand, NUM_SPECTRUM_BARS, SpectrumFrame,
    eq,
};

/// A complete, real-time-safe snapshot of everything the DSP engine needs.
///
/// Published by the GUI through a triple buffer and read by the audio thread once per process
/// callback. Deliberately `Copy` and free of heap-owning fields.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DspParams {
    /// Master bypass. When `false` the engine skips everything but the master gain and the
    /// balance, which it applies whatever `eq_on` says (0.4.0 audit R3), so the power button
    /// changes the level only by what the effects, the bands and the leveller add. The original
    /// kept the master gain alone on this path, and only while the equalizer was on
    /// (`dfxpProcessReal.cpp:158-169`, `SosProcess.cpp:500-516`). On 5.1 and 7.1 the balance turns
    /// down a whole side — front, side and rear — and leaves the centre and the subwoofer alone
    /// (audit #44). With [`DspCompat::Windows`] both come back as the original has them: the
    /// bypass plays the master gain alone while the equalizer is on, and the balance plays on
    /// stereo only.
    pub power: bool,
    /// Hand the device silence, whatever `power` says: the snapshot's mute, the app's to set.
    ///
    /// The engine silences a lane the same way on its own while the system sleeps (U13,
    /// [`UiToAudio::SystemSleeping`]), so the last buffers before suspend and the first after
    /// resume — stale filter state, a limiter that last saw a different world — never reach the
    /// speakers; this flag need not be set for that.
    ///
    /// Silence *after* the chain rather than a bypass: the filters, the leveller and the
    /// spectrum keep running on what comes in, so unmuting joins a chain that is already in step
    /// with the programme instead of one that starts from whatever it held when the mute began.
    pub mute: bool,
    /// The five effect knobs on the engine's `0.0..=1.0` scale, indexed by `Effect as usize`.
    pub effects: [f32; Effect::COUNT],
    /// Whether the equalizer's bands and the volume levelling run, while the power is on. The
    /// original switches the master gain and the balance with them as one block
    /// (`dfxpProcessReal.cpp:143-157`, the original's aad64c1); this engine applies those two
    /// whatever this says, powered or not (0.4.0 audit R3), so neither this switch nor the power
    /// button moves the level by the master gain — except with [`DspCompat::Windows`], where the
    /// switch takes them with the block again, as the original's does. The effects do not depend on
    /// it.
    pub eq_on: bool,
    /// How many entries of the band arrays are live.
    pub num_bands: u8,
    /// Per-band centre frequencies in Hz.
    pub band_center_hz: [f32; eq::MAX_BANDS],
    /// Per-band boost/cut in dB.
    pub band_boost_db: [f32; eq::MAX_BANDS],
    /// Multiplier applied to each band's derived Q.
    pub filter_q: f32,
    /// Output gain in dB.
    pub master_gain_db: f32,
    /// Left/right balance; negative is left, positive is right.
    pub balance: f32,
    /// Volume-levelling strength in dB.
    pub volume_leveling_db: f32,
    /// Which DSP the music chain plays: CrossFX's, or the original's that
    /// «Like the original FxSound LLC» brings back at Interface and sound ([`DspCompat`]).
    pub compat: DspCompat,
    /// The Hall reverb of the Slowed + Reverb speed mode ([`ModeReverb`]): engaged by the app only
    /// while a slowed track is really audible in a browser and CrossFX's own reverb is wanted for
    /// it, and only on the output lane's snapshot. Per-application routes always carry
    /// [`ModeReverb::Off`], and their engines are built without the stage.
    ///
    /// Deliberately not an [`Effect`] and not in [`DspParams::effects`]: the `.fac` presets, the
    /// slider column, the 29 translation tables and the bit-exactness harness's
    /// `snapshot_numbers` all hang off that array, and none of them changes. With
    /// [`ModeReverb::Off`] the chain never runs the stage, so a snapshot without it plays bit for
    /// bit what it played before the field existed.
    ///
    /// The APO of item 3.3 does not exist yet. When it lands and ships this snapshot to the audio
    /// engine as a versioned parameter blob, `mode_reverb` goes into a new blob version, and an
    /// older APO that reads a newer blob takes it as [`ModeReverb::Off`].
    pub mode_reverb: ModeReverb,
}

/// The reverb switch of the Slowed + Reverb speed mode, as the output lane's snapshot carries it
/// ([`DspParams::mode_reverb`]).
///
/// `Copy` and heap-free, as everything in [`DspParams`] is. The strength's meaning — wet level
/// and tank decay — is [`crate::reverb`]'s, shared with the setting and the browser script.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum ModeReverb {
    /// No reverb. A tail still ringing from before fades out smoothly within 0.3 s, and then the
    /// stage stops and is not run at all.
    #[default]
    Off,
    /// The calibrated Hall at `strength` per cent, [`crate::reverb::STRENGTH_MIN`] to
    /// [`crate::reverb::STRENGTH_MAX`] ([`DspParams::sanitise`] clamps it). Its own
    /// variant because its strength moves the tail's length with the level, as in 1.1.
    Hall {
        /// Per cent, 10–100.
        strength: u8,
    },
    /// One of the five reverb types with its resolved acoustic parameters
    /// ([`crate::reverb::ReverbDspParams`]). All five types and every slider change travel
    /// through this variant; only the untouched default Hall stays on [`ModeReverb::Hall`].
    Custom(crate::reverb::ReverbDspParams),
}

impl ModeReverb {
    /// The Hall at the default strength.
    pub const DEFAULT_HALL: Self = Self::Hall {
        strength: crate::reverb::STRENGTH_DEFAULT,
    };

    /// The strength / wet-dry mix while the reverb is engaged, clamped to 10–100; `None` while
    /// it is off.
    #[must_use]
    pub const fn strength(self) -> Option<u8> {
        match self {
            Self::Off => None,
            Self::Hall { strength } => Some(crate::reverb::clamp_strength(strength)),
            Self::Custom(params) => Some(crate::reverb::clamp_strength(params.strength)),
        }
    }

    /// The same switch with its strength and every custom parameter clamped to its safe range.
    #[must_use]
    pub fn sanitised(self) -> Self {
        match self {
            Self::Off => Self::Off,
            Self::Hall { strength } => Self::Hall {
                strength: crate::reverb::clamp_strength(strength),
            },
            Self::Custom(params) => Self::Custom(params.sanitised()),
        }
    }
}

/// Which build's DSP a music chain plays.
///
/// The 0.4.0 audit fixed stages CrossFX had copied from the original FxSound for Windows, and a
/// preset has sounded different since. At «Like the original FxSound LLC» = Interface and sound
/// ([`crate::WindowsParity::sound`]) the output lane and the applications' output routes play the
/// Windows arithmetic again, stage by stage — Volume Leveling, Dynamic Boost and its limiter,
/// Ambience, the equalizer's design below 20 Hz, the gain stage — inside CrossFX's click-free
/// transitions (`docs/0.5.0-windows-parity.md`, `docs/0.5.0-dsp-inventory.md`); the application
/// reads a preset for it as the original does (`crossfx_dsp::preset::music_controls`). The voice
/// chain has no Windows original, and [`InputDspParams`] has no such field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DspCompat {
    /// CrossFX: the audit's fixes in. The default, and what Off and Interface play.
    #[default]
    Linux,
    /// The original's arithmetic where the audit changed it; the transitions stay CrossFX's.
    Windows,
}

impl DspCompat {
    /// The DSP a level of «Like the original FxSound LLC» plays: the original's from Interface and
    /// sound on.
    #[must_use]
    pub const fn for_level(level: crate::WindowsParity) -> Self {
        if level.sound() {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    /// Whether this is the original's DSP.
    #[must_use]
    pub const fn windows(self) -> bool {
        matches!(self, Self::Windows)
    }
}

impl DspParams {
    /// Overwrite the band tables from a slice, clamping to [`eq::MAX_BANDS`].
    pub fn set_bands(&mut self, bands: &[EqBand]) {
        let n = bands.len().min(eq::MAX_BANDS);
        for (i, band) in bands.iter().take(n).enumerate() {
            self.band_center_hz[i] = band.center_hz;
            self.band_boost_db[i] = band.boost_db;
        }
        self.num_bands = n as u8;
    }

    /// The live bands as a pair of slices, without allocating.
    #[must_use]
    pub fn bands(&self) -> (&[f32], &[f32]) {
        let n = usize::from(self.num_bands).min(eq::MAX_BANDS);
        (&self.band_center_hz[..n], &self.band_boost_db[..n])
    }

    #[inline]
    #[must_use]
    pub fn effect(&self, effect: Effect) -> f32 {
        self.effects[effect as usize]
    }

    #[inline]
    pub fn set_effect(&mut self, effect: Effect, value: f32) {
        self.effects[effect as usize] = value.clamp(0.0, 1.0);
    }

    /// Force every field into a range the DSP can design a filter from.
    ///
    /// Called once on the way to the audio thread, so that no stage downstream has to defend
    /// itself against a value no control could produce. The case that matters is a non-finite
    /// one: `f32::clamp` returns NaN unchanged, and the equality guard in
    /// `GraphicEq::set_q_multiplier` then sees `NaN != NaN`, redesigns every band, and installs
    /// NaN coefficients — from a `filter_q = nan` that a hand-edited `settings.toml` can carry,
    /// since TOML spells that as a plain float.
    ///
    /// Band centres are clamped to the equalizer's own 10 Hz–21 kHz window rather than to the
    /// ladder, because a preset is allowed to carry its own frequencies.
    pub fn sanitise(&mut self) {
        use crate::limits::{self, finite};

        let default = Self::default();
        for (slot, fallback) in self.effects.iter_mut().zip(default.effects) {
            *slot = if slot.is_finite() {
                slot.clamp(0.0, 1.0)
            } else {
                fallback
            };
        }

        self.num_bands = self.num_bands.clamp(1, eq::MAX_BANDS as u8);
        // Only the first `num_bands` entries are live — `bands()` slices to exactly that — so the
        // tail is padding that a default snapshot leaves at zero. Clamping it into the equalizer's
        // frequency window would rewrite a perfectly valid snapshot, so the padding is only
        // checked for finiteness.
        let live = usize::from(self.num_bands).min(eq::MAX_BANDS);
        for (index, slot) in self.band_center_hz.iter_mut().enumerate() {
            *slot = if index < live {
                finite(*slot, 10.0..=21_000.0, 1_000.0)
            } else if slot.is_finite() {
                *slot
            } else {
                0.0
            };
        }
        for (index, slot) in self.band_boost_db.iter_mut().enumerate() {
            *slot = if index < live {
                finite(*slot, eq::MIN_GAIN_DB..=eq::MAX_GAIN_DB, 0.0)
            } else if slot.is_finite() {
                *slot
            } else {
                0.0
            };
        }

        self.filter_q = finite(self.filter_q, limits::FILTER_Q, default.filter_q);
        self.master_gain_db = finite(
            self.master_gain_db,
            limits::MASTER_GAIN_DB,
            default.master_gain_db,
        );
        self.balance = finite(self.balance, limits::BALANCE_DB, default.balance);
        self.volume_leveling_db = finite(
            self.volume_leveling_db,
            limits::VOLUME_LEVELING,
            default.volume_leveling_db,
        );
        self.mode_reverb = self.mode_reverb.sanitised();
        // `power`, `eq_on` and `mute` are left as they are: a `bool` has no value that means
        // nothing, and a sleeping system's mute must survive the trip to the audio thread.
    }
}

impl Default for DspParams {
    fn default() -> Self {
        let mut band_center_hz = [0.0; eq::MAX_BANDS];
        for (slot, &hz) in band_center_hz.iter_mut().zip(eq::DEFAULT_CENTERS_HZ.iter()) {
            *slot = hz;
        }
        Self {
            power: true,
            mute: false,
            effects: [0.0; Effect::COUNT],
            eq_on: true,
            num_bands: eq::DEFAULT_BANDS as u8,
            band_center_hz,
            band_boost_db: [0.0; eq::MAX_BANDS],
            filter_q: 1.0,
            master_gain_db: 0.0,
            balance: 0.0,
            volume_leveling_db: 0.0,
            compat: DspCompat::Linux,
            mode_reverb: ModeReverb::Off,
        }
    }
}

/// A complete, real-time-safe snapshot of the microphone chain.
///
/// The sibling of [`DspParams`], and separate from it for the same reason the chains are separate:
/// the two share the ten-band equalizer and nothing else. Folding both into one snapshot would
/// make every output preset carry a gate threshold it has no use for, and the audio thread would
/// have to know which half of its own parameters to ignore.
///
/// Like [`DspParams`] this is `Copy`, fixed-size and free of heap-owning fields, so the existing
/// triple buffer carries it unchanged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputDspParams {
    /// Master bypass. When `false` the chain passes audio through untouched.
    pub power: bool,
    /// Hand whoever records from CrossFX (Input) silence, whatever `power` says. The same flag
    /// as [`DspParams::mute`], beside the same silence the engine sets itself while the system
    /// sleeps, and applied the same way, after the chain, so the gate, the denoiser and the
    /// calibration counters keep following the microphone.
    pub mute: bool,

    /// High-pass corner in Hz, and its order — `0` for off, `2` or `4`.
    pub highpass_hz: f32,
    pub highpass_order: u8,

    /// Run RNNoise in front of everything else.
    ///
    /// A per-preset field rather than a global switch, because a preset that ignores the denoiser
    /// is describing half its own sound: every threshold below it is a threshold on a *denoised*
    /// level. Whether it then runs also depends on the capture rate — RNNoise exists at 48 kHz
    /// and nowhere else — so a preset asking for it on a device that cannot have it gets a
    /// working chain and an interface that says which stages are running.
    ///
    /// The master switch. The three fields below shape what the network does once it is on; their
    /// defaults are the row and mode a voice preset's bare switch runs.
    pub rnnoise: bool,
    /// How hard the denoiser may work. `Off` here and `rnnoise: true` is a stage that is on and
    /// asked to do nothing, which the stage treats as off.
    pub denoise_level: DenoiseLevel,
    /// One network per channel, or one network on a downmix.
    pub denoise_channels: DenoiseChannelMode,
    /// The level's table row, unless a preset carries a row of its own. Whoever builds the
    /// snapshot keeps this in step with `denoise_level`; the audio thread reads only this.
    pub denoise_control: DenoiseControl,
    /// Late-reverberation suppression, after the denoiser and before the high-pass.
    pub dereverb: DereverbLevel,

    pub gate_on: bool,
    pub gate_threshold_db: f32,
    pub gate_ratio: f32,
    /// The cap on the gate's attenuation, in dB. Negative.
    ///
    /// The field the design was missing: an expander with no cap pumps the room floor in and out
    /// at the rate of speech, which is more audible than the floor it was hiding.
    pub gate_range_db: f32,
    pub gate_attack_ms: f32,
    pub gate_release_ms: f32,
    pub gate_hold_ms: f32,
    pub gate_detection: Detection,
    /// Let the denoiser's voice probability hold the gate open: a probability above one half arms
    /// the hold timer as an above-threshold level would. A gate that closes on a quiet consonant
    /// the network was sure about is a gate that swallows the ends of words.
    pub vad_gate: bool,

    /// Whether the ten-band equalizer contributes. Its bands are the same ladder the output side
    /// uses — the same `GraphicEq`, with its own state.
    pub eq_on: bool,
    pub num_bands: u8,
    pub band_center_hz: [f32; eq::MAX_BANDS],
    pub band_boost_db: [f32; eq::MAX_BANDS],
    pub filter_q: f32,

    pub deesser_on: bool,
    pub deesser_hz: f32,
    /// Measured **in the split band**, not in the whole signal, which is why it can sit at −22 dB
    /// without touching a voice that peaks at −6.
    pub deesser_threshold_db: f32,
    /// Whether `deesser_hz` is a corner or a ceiling on one chosen from the source's bandwidth.
    pub deesser_mode: DeEsserMode,

    pub compressor_on: bool,
    pub compressor_threshold_db: f32,
    pub compressor_ratio: f32,
    pub compressor_knee_db: f32,
    pub compressor_attack_ms: f32,
    pub compressor_release_ms: f32,
    pub compressor_detection: Detection,

    /// Applied after every stage that measures and before the limiter, so that a preset's
    /// thresholds mean what they meant when it was voiced.
    pub makeup_db: f32,
    /// The limiter's ceiling. The limiter itself has no switch: makeup gain is the one control
    /// here that can manufacture a sample above full scale.
    pub ceiling_db: f32,
}

impl InputDspParams {
    /// Overwrite the band tables from a slice, clamping to [`eq::MAX_BANDS`].
    pub fn set_bands(&mut self, bands: &[EqBand]) {
        let n = bands.len().min(eq::MAX_BANDS);
        for (i, band) in bands.iter().take(n).enumerate() {
            self.band_center_hz[i] = band.center_hz;
            self.band_boost_db[i] = band.boost_db;
        }
        self.num_bands = n as u8;
    }

    /// The live bands as a pair of slices, without allocating.
    #[must_use]
    pub fn bands(&self) -> (&[f32], &[f32]) {
        let n = usize::from(self.num_bands).min(eq::MAX_BANDS);
        (&self.band_center_hz[..n], &self.band_boost_db[..n])
    }

    /// Force every field into a range the chain can design a filter from.
    ///
    /// The same contract as [`DspParams::sanitise`], including its deliberate asymmetry: a finite
    /// out-of-range value is clamped because someone meant it, and a non-finite one falls back to
    /// the default because it means nothing at all. Here the case that would hurt most is
    /// `ceiling_db = nan`: clamping it would leave NaN, and a limiter whose ceiling is NaN passes
    /// everything.
    pub fn sanitise(&mut self) {
        use crate::limits::{self, finite};

        let default = Self::default();

        self.highpass_hz = finite(self.highpass_hz, limits::HIGHPASS_HZ, default.highpass_hz);
        self.highpass_order = match self.highpass_order {
            0 => 0,
            1..=3 => 2,
            _ => 4,
        };

        self.gate_threshold_db = finite(
            self.gate_threshold_db,
            limits::GATE_THRESHOLD_DB,
            default.gate_threshold_db,
        );
        self.gate_ratio = finite(self.gate_ratio, limits::GATE_RATIO, default.gate_ratio);
        self.gate_range_db = finite(
            self.gate_range_db,
            limits::GATE_RANGE_DB,
            default.gate_range_db,
        );
        self.gate_attack_ms = finite(
            self.gate_attack_ms,
            limits::ATTACK_MS,
            default.gate_attack_ms,
        );
        self.gate_release_ms = finite(
            self.gate_release_ms,
            limits::RELEASE_MS,
            default.gate_release_ms,
        );
        self.gate_hold_ms = finite(self.gate_hold_ms, limits::RELEASE_MS, default.gate_hold_ms);

        // The band tables follow `DspParams` exactly: only the live entries are clamped into the
        // equalizer's window, because the padding is not a frequency and rewriting it would change
        // a snapshot that was already correct.
        self.num_bands = self.num_bands.clamp(1, eq::MAX_BANDS as u8);
        let live = usize::from(self.num_bands).min(eq::MAX_BANDS);
        for (index, slot) in self.band_center_hz.iter_mut().enumerate() {
            *slot = if index < live {
                finite(*slot, 10.0..=21_000.0, 1_000.0)
            } else if slot.is_finite() {
                *slot
            } else {
                0.0
            };
        }
        for (index, slot) in self.band_boost_db.iter_mut().enumerate() {
            *slot = if index < live {
                finite(*slot, eq::MIN_GAIN_DB..=eq::MAX_GAIN_DB, 0.0)
            } else if slot.is_finite() {
                *slot
            } else {
                0.0
            };
        }
        self.filter_q = finite(self.filter_q, limits::FILTER_Q, default.filter_q);

        self.deesser_hz = finite(self.deesser_hz, limits::DEESSER_HZ, default.deesser_hz);
        self.deesser_threshold_db = finite(
            self.deesser_threshold_db,
            limits::DEESSER_THRESHOLD_DB,
            default.deesser_threshold_db,
        );

        self.compressor_threshold_db = finite(
            self.compressor_threshold_db,
            limits::COMPRESSOR_THRESHOLD_DB,
            default.compressor_threshold_db,
        );
        self.compressor_ratio = finite(
            self.compressor_ratio,
            limits::COMPRESSOR_RATIO,
            default.compressor_ratio,
        );
        self.compressor_knee_db = finite(
            self.compressor_knee_db,
            limits::COMPRESSOR_KNEE_DB,
            default.compressor_knee_db,
        );
        self.compressor_attack_ms = finite(
            self.compressor_attack_ms,
            limits::ATTACK_MS,
            default.compressor_attack_ms,
        );
        self.compressor_release_ms = finite(
            self.compressor_release_ms,
            limits::RELEASE_MS,
            default.compressor_release_ms,
        );

        self.makeup_db = finite(self.makeup_db, limits::MAKEUP_DB, default.makeup_db);
        self.ceiling_db = finite(self.ceiling_db, limits::CEILING_DB, default.ceiling_db);

        // The control surface falls back to the *level's* row rather than to the default
        // snapshot's: a corrupt override on a Strong preset should leave a Strong preset, not a
        // Medium one. The enums cannot be corrupt — a `Copy` enum has no invalid value, and
        // neither can the switches, `mute` among them.
        self.denoise_control.sanitise(self.denoise_level.control());
    }
}

impl Default for InputDspParams {
    /// Clean Voice, which is the reference the rest of the input set was voiced against.
    fn default() -> Self {
        let mut band_center_hz = [0.0; eq::MAX_BANDS];
        for (slot, &hz) in band_center_hz.iter_mut().zip(eq::DEFAULT_CENTERS_HZ.iter()) {
            *slot = hz;
        }
        Self {
            power: true,
            mute: false,
            highpass_hz: 80.0,
            highpass_order: 2,
            rnnoise: false,
            // What a voice preset's bare switch, `rnnoise = true`, runs: the Medium row, one
            // network per channel, no de-reverb.
            denoise_level: DenoiseLevel::Medium,
            denoise_channels: DenoiseChannelMode::Independent,
            denoise_control: DenoiseLevel::Medium.control(),
            dereverb: DereverbLevel::Off,
            gate_on: true,
            gate_threshold_db: -45.0,
            gate_ratio: 2.0,
            gate_range_db: -14.0,
            gate_attack_ms: 5.0,
            gate_release_ms: 150.0,
            gate_hold_ms: 200.0,
            gate_detection: Detection::Rms,
            vad_gate: false,
            eq_on: true,
            num_bands: eq::DEFAULT_BANDS as u8,
            band_center_hz,
            band_boost_db: [0.0; eq::MAX_BANDS],
            filter_q: 1.0,
            deesser_on: true,
            deesser_hz: 5_500.0,
            deesser_threshold_db: -22.0,
            deesser_mode: DeEsserMode::Classic,
            compressor_on: true,
            compressor_threshold_db: -18.0,
            compressor_ratio: 3.0,
            compressor_knee_db: 6.0,
            compressor_attack_ms: 20.0,
            compressor_release_ms: 150.0,
            compressor_detection: Detection::Rms,
            makeup_db: 6.0,
            // −3 rather than −1: what leaves here is re-encoded downstream, Opus for a call and
            // AAC for the streaming platforms, and a lossy encoder overshoots the sample peak it
            // was handed.
            ceiling_db: -3.0,
        }
    }
}

/// Things the audio thread must act on exactly once, rather than by reading the latest state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspEvent {
    /// Clear every filter's history — used when a preset changes the band layout.
    ///
    /// The app sends it while music plays, so it leaves the Slowed + Reverb Hall's tank ringing:
    /// that holds valid audio rather than stale filter history, and cutting it would click.
    ResetFilterState,
    /// Everything [`DspEvent::ResetFilterState`] clears, and every tail with it, the Slowed +
    /// Reverb Hall's included.
    ///
    /// The audio engine sends it, never the GUI, when the system has woken from a sleep: the lane
    /// is still silenced then (`system_mute`), so dropping the tail cuts nothing anyone hears, and
    /// the first sound after the resume is not the reverb of what played before the suspend — a
    /// device that is back at once keeps its pair, so no format change resets the chain. In
    /// process only: no file, pipe or D-Bus message carries a `DspEvent`.
    ResetAfterWake,
    /// The sound that fed the Slowed + Reverb Hall ended: its tail fades away instead of ringing
    /// for seconds, and what plays next starts with an empty room. The app sends it to the output
    /// lane on what the browser script reports; no other stage is touched.
    ReverbTail(TailEnd),
    /// Zero the spectrum analyser so the visualizer restarts from silence.
    ResetSpectrum,
    /// Zero the processed-audio-time accumulator.
    ResetProcessedTime,
    /// Zero the calibration accumulators in [`Meters`] (`capture_frames` and the three beside
    /// it). The wizard sends one on entering each phase and reads the totals on leaving it; the
    /// output engine, which has no capture statistics, ignores it.
    ///
    /// Events are routed to one lane by the engine handle rather than tagged here, so the enum
    /// stays direction-free and an engine never has to check whether an event was meant for it.
    ResetCaptureStats,
    /// The channel check's test sound (AGENTS.md 3.13, design §4.3), for the output lane: the
    /// engine sends it for [`UiToAudio::PlayProbe`] once it has checked the request's device and
    /// port. The lane starts it after packets have flowed for
    /// [`crate::calibration::PROBE_FLOWING`], drops it unheard when it is older than
    /// [`crate::calibration::PROBE_START_LIMIT`] by then, and reports it in its meters
    /// ([`Meters::probe`]). The chains ignore it.
    Probe(crate::calibration::ProbeArm),
    /// End the test sound with a 20 ms fade, or drop one still waiting.
    StopProbe,
}

/// How the sound that fed the Slowed + Reverb Hall ended ([`DspEvent::ReverbTail`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailEnd {
    /// Paused, muted, at its end, or its tab closed: the tail fades away.
    Stopped,
    /// It goes on from another place (a seek, the next track): a short cross-fade.
    Moved,
}

/// What the audio thread publishes for the GUI, once per process callback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Meters {
    /// Smoothed per-band magnitudes for the visualizer, each `0.0..=1.0`.
    pub spectrum: SpectrumFrame,
    /// Post-processing peak level of the left channel, `0.0..=1.0`.
    pub peak_left: f32,
    /// Post-processing peak level of the right channel, `0.0..=1.0`.
    pub peak_right: f32,
    /// Samples processed since the last reset, per channel.
    pub processed_samples: u64,
    /// Sample rate the engine is currently running at.
    pub sample_rate: u32,
    /// `true` while the engine is receiving non-silent buffers.
    pub active: bool,
    /// Gain reduction of the three input stages, in dB, as positive numbers.
    ///
    /// Zero on the output lane, which has none of these stages. One structure serves both lanes
    /// — each lane has a transport of its own, and the engine that fills it — because the
    /// visualizer, the peaks and the sample rate are the same on both, and a second type for the
    /// microphone's extra fields would make every consumer switch on direction to read a peak.
    pub gate_reduction_db: f32,
    pub compressor_reduction_db: f32,
    pub deesser_reduction_db: f32,
    /// Whether the two stages that can be *asked for* and still not run are running.
    ///
    /// The de-esser needs a rate that can carry its crossover, and RNNoise exists at 48 kHz and
    /// nowhere else. A preset that asks for either on a device that cannot have it gets a working
    /// chain, and this is how the interface knows to say so rather than leaving the user to
    /// wonder why the sound did not change.
    pub deesser_running: bool,
    pub denoiser_running: bool,
    /// The denoiser's opinion of whether the last frame was voice, `0.0..=1.0`. Zero when it is
    /// not running.
    pub voice_probability: f32,

    // ---- microphone telemetry ------------------------------------------------------------
    //
    // Filled by the input engine and zero on the output engine. The peak holds and decays and
    // the clip counter is monotonic, because the transport coalesces: a window reading at 60 Hz
    // would otherwise miss a ten-millisecond buffer entirely.
    /// Pre-chain peak, held and decaying, linear `0.0..=1.0`.
    pub input_peak: f32,
    /// Pre-chain short-window RMS, dBFS.
    pub input_rms_db: f32,
    /// Running minimum-statistics floor of the pre-chain signal, dBFS: falls at once, rises at
    /// half a decibel a second. Published always; the readout strip draws it.
    pub noise_floor_db: f32,
    /// `RMS(in) − RMS(out)` across the denoiser, positive dB, smoothed.
    pub denoise_reduction_db: f32,
    /// The corner the de-esser actually built — the adaptive mode may have lowered it. Zero
    /// when the stage is not running.
    pub deesser_hz: f32,
    /// Gain reduction of the de-reverb stage, positive dB.
    pub dereverb_reduction_db: f32,
    /// What the chain reports for its own delay, in frames at `sample_rate`. RNNoise is 960
    /// (its bridge and the library's own synthesis delay), not the 480 a frame count suggests.
    pub latency_frames: u32,

    // ---- calibration accumulators ------------------------------------------------------------
    //
    // Cumulative since the last `DspEvent::ResetCaptureStats`, and read as deltas by the
    // calibration wizard, which owns the state machine; the audio thread only counts.
    /// Frames accumulated since the reset.
    pub capture_frames: u64,
    /// Sum of squared samples since the reset. `f64` so that five seconds at 48 kHz do not lose
    /// precision to the running total.
    pub capture_sum_squares: f64,
    /// Largest `|x|` since the reset.
    pub capture_peak: f32,
    /// Clipped samples since the reset, on the signal as the device delivered it: those with
    /// `|x| >= 0.999`, and those in the flat tops of a wave cut off below that.
    pub capture_clipped: u64,
    /// The share of the energy since the reset that is rumble, 42 to 133 Hz, `0.0..=1.0`.
    pub capture_low_share: f32,
    /// Whether most of what `capture_low_share` counted had come through an echo canceller's
    /// high-pass first (AEC3's, about 80 Hz, on the Windows microphone lane), which leaves less
    /// of a room's rumble to count: the wizard holds such a share to a lower limit.
    pub capture_low_cancelled: bool,
    /// The pitch of the voice since the reset, hertz; zero where too little of what was heard has
    /// one. The wizard keeps the high-pass under it.
    pub capture_pitch_hz: f32,
    /// Whether that may be a half or a third of the voice's pitch, as over a loud hum.
    pub capture_pitch_doubtful: bool,
    /// The peak of what the echo canceller hears the computer play, held and decaying, linear;
    /// zero where the lane has none of its own in front of the chain. Not since the reset.
    pub far_end_peak: f32,
    /// The quietest ten-millisecond block since the reset, RMS in dBFS, blocks of digital zeros
    /// left out; −100 until a block with anything in it has closed. The calibration wizard's
    /// floor: unlike `noise_floor_db` it starts afresh with the phase, so a room is not read
    /// through a microphone's earlier silence — a Bluetooth headset's zeros before its profile
    /// switch, a hardware mute lifted just before Start — that the running floor is still
    /// climbing out of at half a decibel a second.
    pub capture_floor_db: f32,

    /// The output lane's word on the newest test sound of the channel check (AGENTS.md 3.13): the
    /// calibration window follows it. Always the default on the input lane.
    pub probe: crate::calibration::ProbeReport,
}

impl Default for Meters {
    fn default() -> Self {
        Self {
            spectrum: [0.0; NUM_SPECTRUM_BARS],
            peak_left: 0.0,
            peak_right: 0.0,
            processed_samples: 0,
            sample_rate: 48_000,
            active: false,
            gate_reduction_db: 0.0,
            compressor_reduction_db: 0.0,
            deesser_reduction_db: 0.0,
            deesser_running: false,
            denoiser_running: false,
            voice_probability: 0.0,
            input_peak: 0.0,
            input_rms_db: 0.0,
            noise_floor_db: 0.0,
            denoise_reduction_db: 0.0,
            deesser_hz: 0.0,
            dereverb_reduction_db: 0.0,
            latency_frames: 0,
            capture_frames: 0,
            capture_sum_squares: 0.0,
            capture_peak: 0.0,
            capture_clipped: 0,
            capture_low_share: 0.0,
            capture_low_cancelled: false,
            capture_pitch_hz: 0.0,
            capture_pitch_doubtful: false,
            far_end_peak: 0.0,
            capture_floor_db: 0.0,
            probe: crate::calibration::ProbeReport::default(),
        }
    }
}

/// The volume of CrossFX's own virtual node while it was attached to one real device (U10).
///
/// CrossFX (Output) is one node whatever it renders to, so a mixer shows one slider for it, and
/// WirePlumber restores one volume for it: a level set for headphones was the level the laptop
/// speakers got after an unplug — the original's #615, and a hearing-safety bug rather than a
/// preference. Remembering the node's volume *per target* is what lets a new pair come up at the
/// level the user last chose for that device. The real device's own volume is never touched here
/// (Linux); on Windows only that of a device the user had levelled, [`UiToAudio::LevelOutput`].
///
/// Travels both ways — reported by the engine as [`AudioToUi::TargetVolume`] when the node's
/// `Props` change, handed back when the engine starts (`crossfx_audio::StartOptions`) — and is
/// kept in the settings file (`Settings::device_volumes`), which is why it is plain data with serde.
/// Every field defaults, so a hand edit that leaves an entry short costs that field and not the
/// whole file.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetVolume {
    /// Which lane's node: `crossfx_sink` for output, `crossfx_source` for input.
    pub direction: DeviceDirection,
    /// `node.name` of the real device the lane was attached to.
    pub target: String,
    /// The port the device was on: the name of its card's active route for the node
    /// (`SPA_PARAM_Route`), such as `analog-output-headphones`. Empty for a device whose card
    /// names none — a virtual sink, a card that has not said yet.
    ///
    /// One node can be two devices. On most desktops and many laptops (a plain HDA card, not a UCM
    /// one) the speakers and the headphones are two ports of one sink, and plugging headphones in
    /// only switches the port, so a volume kept per `node.name` alone was the speakers' level on
    /// the headphones — the original's #615 again, under another name. So the entry is one per
    /// target *and* port, and the settings keep one per port too. Left out of the file when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub port: String,
    /// `channelVolumes` of CrossFX's node, linear amplitude, one per channel in its own order.
    pub channel_volumes: Vec<f32>,
    /// The node's `mute`.
    pub mute: bool,
    /// Every key of the settings entry this version does not know, kept and written back with
    /// it, as `Settings::extra` keeps the file's. The engine neither reads nor reports any: an
    /// entry it reports starts with none, and takes the stored entry's when it replaces it
    /// (`Settings::remember_target_volume`).
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl TargetVolume {
    /// Whether this is the entry for the lane of `direction` on `target`'s port `port` (empty for
    /// a device with no port).
    #[must_use]
    pub fn is_for(&self, direction: DeviceDirection, target: &str, port: &str) -> bool {
        self.direction == direction && self.target == target && self.port == port
    }

    /// Whether this and `other` are entries for the same lane, target and port — of which the
    /// settings keep one.
    #[must_use]
    pub fn same_place(&self, other: &Self) -> bool {
        other.is_for(self.direction, &self.target, &self.port)
    }

    /// The entry as it may be replayed onto a node, or `None` when it cannot be.
    ///
    /// A volume that is not a number, or is below zero, carries no level anyone set, and replaying
    /// it — or a clamped reading of it — onto the node the user is listening through would be a
    /// guess about their hearing; the entry goes, and the target is treated as one never seen,
    /// which is the never-raise path. A finite volume above
    /// [`limits::TARGET_VOLUME`](crate::limits::TARGET_VOLUME) is a level someone meant, too
    /// loud, and is clamped. An entry with no target can match no node and goes too.
    #[must_use]
    pub fn sanitised(mut self) -> Option<Self> {
        use crate::limits::{TARGET_VOLUME, TARGET_VOLUME_CHANNELS};

        if self.target.is_empty()
            || self
                .channel_volumes
                .iter()
                .any(|volume| !volume.is_finite() || *volume < 0.0)
        {
            return None;
        }
        self.channel_volumes.truncate(TARGET_VOLUME_CHANNELS);
        for volume in &mut self.channel_volumes {
            *volume = volume.clamp(*TARGET_VOLUME.start(), *TARGET_VOLUME.end());
        }
        Some(self)
    }
}

/// One application's stream, as the engine sees it in the graph (`docs/0.4.0-apps.md`,
/// "Identifying an application").
///
/// A player's playback stream or a recorder's capture stream: a node whose media class is exactly
/// `Stream/Output/Audio` or `Stream/Input/Audio`, and that is not CrossFX's own — not a lane's,
/// not a route's, not the echo canceller's. Of those, three kinds are not reported:
///
/// - a stream the engine has not finished reading: its own info, or its client's, has not arrived.
///   Both follow within milliseconds, and the stream is reported then, once, under its whole key
///   rather than first under a key that is about to change.
/// - a stream that says nothing about who it is — no binary, no name, no Flatpak id, its own or its
///   client's. The list could not name it, and no rule could match it.
/// - a recorder of what a sink plays that does not record CrossFX: a visualiser on the speakers'
///   monitor records no microphone, and nothing of CrossFX's either. One that does record CrossFX
///   is reported, as a recorder: one with `stream.capture.sink` that names one of CrossFX's nodes
///   as its target, or names none while CrossFX's sink is the default sink; and one without the
///   flag whose target is a node of CrossFX's output lane the session manager links it to —
///   CrossFX's sink or a playback route's, named by `object.serial` or node id, whose monitor it
///   records, or CrossFX's playback stream or a route's, named any way.
///
/// A reported stream is not necessarily one the engine may move: one that says `node.dont-move`,
/// one whose own properties name a target that is not CrossFX's, and a recorder of CrossFX are
/// never moved onto a route, and stay on their lane with no [`route`](Self::route).
///
/// Reported in full ([`AudioToUi::AppStreams`]), which is what the Applications list shows as
/// running and what the app matches its rules against. Plain data with serde, so the command
/// line's `--list-apps --json` and D-Bus's `ListApps` can hand it on as it is.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppStream {
    /// PipeWire node id of the stream. Not stable across restarts of the application; the
    /// subject the engine writes the stream's `target.object` for.
    pub id: u32,
    /// Playback (`Output`) or recording (`Input`), which is also the lane whose device it uses.
    pub direction: DeviceDirection,
    /// Who the stream belongs to.
    pub app: AppKey,
    /// The preset of the route the stream was moved onto, or `None` while it plays or records
    /// through its lane's own chain — including when its rule asked for a route that could not
    /// be made.
    pub route: Option<String>,
}

/// The chain parameters a route runs: an output preset's for a playback route, an input
/// preset's for a recording route.
///
/// `Copy`, like the snapshots it carries: the engine publishes it into the route's own triple
/// buffer on the control thread, and the audio thread reads it from there, never from a message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RouteParams {
    /// For a route in front of the output lane's device.
    Output(DspParams),
    /// For a route behind the input lane's device.
    Input(InputDspParams),
}

impl RouteParams {
    /// The direction the parameters are for: the chain they can drive.
    #[must_use]
    pub const fn direction(&self) -> DeviceDirection {
        match self {
            Self::Output(_) => DeviceDirection::Output,
            Self::Input(_) => DeviceDirection::Input,
        }
    }

    /// Force the snapshot into the ranges its chain accepts: [`DspParams::sanitise`] or
    /// [`InputDspParams::sanitise`].
    pub fn sanitise(&mut self) {
        match self {
            Self::Output(params) => params.sanitise(),
            Self::Input(params) => params.sanitise(),
        }
    }
}

/// One rule of the store as the engine acts on it: which applications of a lane run through
/// which preset (`docs/0.4.0-apps.md`).
///
/// The app resolves every rule of the store (`crate::apps::AppRules`) that names a preset of its
/// lane's to one of these — it owns the preset stores, so it is the one that can turn a preset's
/// name into parameters — whether its application runs or not, and sends the whole set in
/// [`UiToAudio::SetAppRoutes`]. A rule that follows the lane is sent too, with an empty `preset`,
/// where it could outrank one that names a preset ([`crate::AppKey::may_outrank`]): the engine
/// picks each stream's rule with [`crate::AppKey::best_match`] among these, as the store picks
/// among all of its own. Routes are per preset, not per application: every entry of one lane
/// naming the same preset shares one pair of nodes, up to
/// [`MAX_ROUTES_PER_LANE`](crate::apps::MAX_ROUTES_PER_LANE) presets per lane.
#[derive(Debug, Clone, PartialEq)]
pub struct AppRoute {
    /// The lane the application's stream belongs to.
    pub direction: DeviceDirection,
    /// The rule's own key: the streams it is the most specific match for are moved onto the
    /// route.
    pub app: AppKey,
    /// The preset's name: what the route's node is called in a mixer, and how entries sharing a
    /// route are grouped. Empty for a rule that follows the lane: its streams stay there, whatever
    /// a more general rule says.
    pub preset: String,
    /// The preset resolved to chain parameters, for `direction`.
    pub params: RouteParams,
    /// The stage ordering an input route runs, by name, as in [`UiToAudio::SetInputChain`];
    /// unused for an output route.
    pub chain: String,
}

impl AppRoute {
    /// Whether the parameters are for the route's own direction. A route that is not would hand
    /// one chain the other's snapshot; the engine refuses it rather than guess which was meant.
    #[must_use]
    pub fn is_consistent(&self) -> bool {
        self.params.direction() == self.direction
    }
}

/// Control-thread requests. These may allocate and may block; they never reach the RT thread.
#[derive(Debug, Clone, PartialEq)]
pub enum UiToAudio {
    /// Read the devices' effects again ([`AudioToUi::DeviceEffects`]): the "Device effects" dialog
    /// opened, or the window came back to the front with it open, or a notice about them is due.
    /// Reads are at least 5 s apart, and one asked for sooner is made then. The request's number,
    /// each higher than the one before, comes back with the facts
    /// ([`crate::enhancers::DeviceEffects::answers`]). Windows only; ignored on Linux.
    ReadDeviceEffects(u64),
    /// "Level", for the real output device with this name: move its attenuation over to the
    /// virtual device, so that it is heard as loud as before and Windows' slider tells how loud
    /// that is ([`crate::quiet_output`]). From then on the engine keeps that device's volume in line
    /// with the slider, and no other's. Sent only for the user's click. Answered by
    /// [`AudioToUi::Levelled`]. Windows only; ignored on Linux.
    LevelOutput(String),
    /// End that for the real output device with this name: it gets what is heard, and the virtual
    /// device goes to 100 %. Answered by [`AudioToUi::Levelled`]. Windows only; ignored on Linux.
    StopLevelling(String),
    /// Attach the lane of `direction` to this device (`node.name`) and enable it: in front of an
    /// output as a virtual sink, or behind an input as a virtual source. Never touches the other
    /// lane — picking a microphone while the speakers are being processed leaves the speakers
    /// exactly as they were.
    SelectDevice {
        node_name: String,
        direction: DeviceDirection,
    },
    /// Hand the lane's session default back, destroy its nodes and disable it. The other lane is
    /// untouched. Answered with [`AudioToUi::Attached`] carrying `None`.
    DetachLane(DeviceDirection),
    /// Re-scan the PipeWire graph for devices.
    RescanDevices,
    /// Make CrossFX's virtual device the session default for this lane's direction, or hand it
    /// back. Each lane holds its own claim.
    SetAsDefault {
        direction: DeviceDirection,
        want: bool,
    },
    /// Tear down and rebuild the PipeWire nodes, e.g. after the server restarted.
    Restart,
    /// Stop the audio engine and let the process exit.
    Shutdown,
    /// Echo cancellation on or off for the input lane: on Linux PipeWire's `module-echo-cancel`,
    /// loaded into CrossFX's own context, with the capture stream retargeted to its cancelled
    /// source; on Windows WebRTC AEC3 in the microphone's own stream, in front of the voice chain,
    /// its far end a loopback of the device the user hears ([`Self::SetEchoReference`]).
    /// Answered with [`AudioToUi::EchoCancel`], which is also how a missing backend is reported,
    /// and followed by another whenever where it stands changes.
    SetEchoCancel(bool),
    /// The device the echo canceller takes its far end from, as the user picked it under
    /// Settings > Microphone > "Echo reference": a playback endpoint's ID (or its name), or
    /// `None` for "Automatic". Windows only: there the far end is a loopback of the device the
    /// user hears, chosen by rules this pick comes first in (`crossfx_audio`'s WASAPI engine). On
    /// Linux the echo canceller takes the monitor of the device the output lane plays to, and the
    /// message is taken and ignored. Never answered: the [`AudioToUi::EchoCancel`] and
    /// [`AudioToUi::EchoCancelStats`] that follow say where the far end comes from.
    SetEchoReference(Option<String>),
    /// What the user hears the far end on (Settings > Microphone, beside "Echo cancellation").
    /// Windows only; on Linux the canceller is PipeWire's, and the message is taken and ignored.
    SetEchoListening(crate::EchoListening),
    /// Settings > Microphone > "Your PC's sound along with the microphone" (Windows, 1.2): mix
    /// what the PC's programs play into the processed microphone after the voice chain, leaving
    /// out programs that record sound (a call application and its process tree). Answered with
    /// [`AudioToUi::PcSoundInMic`] at once and whenever the state changes. Linux takes it and
    /// ignores it.
    SetPcSoundInMic(bool),
    /// The two switches of the virtual cable's names ([`crate::cable_names`]; Windows only). Sent
    /// at the start and when either changes, and again to have a refusal tried anew; no name is
    /// touched before it. Answered with [`AudioToUi::CableNames`] when they stand otherwise than
    /// last said. Linux takes it and ignores it.
    SetCableNames(crate::cable_names::Wish),
    /// What the session default was before CrossFX last took it, one name per direction.
    ///
    /// Sent once at start-up, from the settings file. The audio thread keeps this memory on its
    /// own heap, which is exactly what a `SIGKILL`, an OOM kill or a power cut destroys — and what
    /// it leaves behind is a session default naming CrossFX's node, which no longer exists. No
    /// signal handler covers that case, because none of those three run one.
    SeedRememberedDefaults { output: String, input: String },
    /// The stage ordering the input lane runs, by the name a voice preset gives it: `"voice"`,
    /// `"podcast"`, `"broadcast"` or `"streaming"`.
    ///
    /// A name and not a chain: the specs live in the DSP crate, which this one does not depend
    /// on, and the chain is built on the audio thread's main loop in any case — it allocates,
    /// which is why it is a control message and not a field of [`InputDspParams`]. A name this
    /// build does not know falls back to `"voice"` on the audio side, and says so, rather than
    /// refusing a preset written for a later version.
    SetInputChain(String),
    /// The user's ranking of real devices for one lane, as `node.name`s, most preferred first
    /// (U4). The device rules let a newly present device take the lane only when it is ranked
    /// above the current one, and fall back down the list when the current one goes; unranked
    /// devices come after every ranked one.
    ///
    /// Empty means "follow the system": no ranking, the session default decides — the app's
    /// `follow_system_default` switch, and the original's issue #629.
    ///
    /// `new_devices_first` says where a device the ranking does not name yet goes: before every
    /// ranked device when `true`, after every one when `false` — the app's
    /// `prioritize_new_output`, which puts a newly seen device at the front of its list or at the
    /// back. The engine needs it because it decides on an arrival before the app's list that
    /// ranks the newcomer can reach it; send it with every ranking, and again when the setting
    /// changes.
    SetDevicePriority {
        direction: DeviceDirection,
        names: Vec<String>,
        new_devices_first: bool,
    },
    /// Every remembered per-target volume, from the settings file (U10), replacing the whole of
    /// the engine's memory. The engine replays the matching one onto its own node when it attaches
    /// a lane to that target.
    ///
    /// Not how the memory first reaches the engine: the output lane builds its first pair before a
    /// message sent after start-up is sure to have arrived, so the app hands it over with the
    /// engine (`crossfx_audio::StartOptions::target_volumes`). This is for a later replacement; a
    /// pair up already whose volume nothing has moved is then given its target's level.
    SeedTargetVolumes(Vec<TargetVolume>),
    /// Every device's output calibration (AGENTS.md 3.13, [`crate::calibration`]): the settings'
    /// `output_calibrations`. The output lane plays the entry for the device and port it is on, and
    /// nothing on any other.
    ///
    /// Like [`Self::SeedTargetVolumes`], not how the table first reaches the engine: it comes with
    /// it (`crossfx_audio::StartOptions::output_calibrations`), so the first pair plays the right
    /// calibration from its first sample.
    SetOutputCalibrations(Vec<crate::calibration::OutputCalibration>),
    /// The calibration window's preview (design §5.2): `entry` plays in place of the saved entry
    /// for its device and port until the window ends it with `entry: None`, a speaker's level
    /// rising in a 20 ms glide rather than at most 3 dB a second; `compare` rests what it names,
    /// level-matched ("Hold to compare"). Nothing is saved.
    PreviewOutputCalibration {
        entry: Option<Box<crate::calibration::OutputCalibration>>,
        compare: crate::calibration::Compare,
    },
    /// The channel check's test sound (design §4.3): played on the output lane if it is on the
    /// request's device and port, refused with [`AudioToUi::ProbeRefused`] otherwise. The engine
    /// keeps a stream of silence playing into the lane's own virtual device meanwhile, like any
    /// player, so that a lane that stood still runs; the lane reports the request in its meters.
    /// A request replaces the one before it. Never louder than its cap, and over by itself.
    PlayProbe(crate::calibration::ProbeRequest),
    /// End the test sound with a 20 ms fade: the window's stop button, Escape, another page, the
    /// window closed or hidden.
    StopProbe,
    /// A microphone measurement (K5, design §5.2): the output lane plays the measurement's signal
    /// while the engine captures the chosen microphone RAW. Unlike [`Self::PlayProbe`] the engine
    /// owns both the capture and the probe atomically. Answered with [`AudioToUi::Measurement`]
    /// when the analysis finishes, or with [`AudioToUi::MeasureRefused`] when it cannot start.
    Measure(crate::calibration::MeasureRequest),
    /// End a measurement in progress: the lane fades the signal out in 20 ms and the capture is
    /// dropped. `generation` names the request being stopped.
    StopMeasure { generation: u32 },
    /// logind's `PrepareForSleep`: `true` when the system is about to sleep, `false` when it has
    /// resumed (U13).
    ///
    /// The engine does the rest itself. On `true` both lanes fall silent after their chains and
    /// their device rules stop. On `false` both chains' filter history is cleared, both lanes'
    /// rules run again with a wait of up to 2.5 s for the devices they were on — Bluetooth
    /// devices reconnect a few seconds after the system does, under new ids — and each lane is
    /// heard again once it is attached, or after 2 s at the latest. The app need not touch the
    /// snapshots' `mute` for it. A `true` that is never followed by a `false` is given up on after
    /// a minute of the system being awake.
    SystemSleeping(bool),
    /// Hold the microphone open while `true`, even with nobody recording from CrossFX (Input):
    /// the calibration wizard and the microphone meters need a signal that the passive capture
    /// stream would otherwise not have (U9, U19).
    ///
    /// The engine records its own virtual source while it is held, as an application would, which
    /// runs the input lane and the microphone. That is also what switches a Bluetooth headset to
    /// its call profile under WirePlumber 0.5, so a headset's microphone delivers audio too —
    /// about a second after the message, once the profile has switched. Kept until `false`,
    /// across devices and reconnects.
    ///
    /// On Windows the input lane plays into a virtual cable, and its microphone is open only while
    /// an application records from the cable's recording side: the Windows face of the passive
    /// stream. While this holds it, and the lane stands on its cable with the power on — holding
    /// the recording default there, open or closed — the engine opens the microphone and runs the
    /// lane into the cable whether or not anything records there, which puts a Bluetooth headset
    /// in its call profile there too. With the power off the lane holds no default and opens
    /// nothing, held or not; nor does a lane without a cable. After `false` the microphone stays
    /// open three seconds more — or, while an application records from the cable, until three
    /// seconds after the last one stops — and is then let go.
    KeepInputAwake(bool),
    /// Somebody outside the window reads the microphone's meters while `true`: a `crossfx --watch
    /// --meters` stream.
    ///
    /// Only the capture APO path of Windows needs to be told: its effect writes its meters while
    /// it is asked to. Unlike [`UiToAudio::KeepInputAwake`] this never opens a microphone — no
    /// stream, no microphone icon, no Bluetooth headset in its call profile for a status bar's
    /// sake — so the meters move only while some program records. A lane with a stream of its own
    /// (a virtual cable, Linux) measures whatever runs through it and takes no notice.
    WatchInputMeters(bool),
    /// Every rule that gives an application a preset of its own, both lanes at once, running or
    /// not, and the rules that follow the lane where they outrank one of those
    /// (`docs/0.4.0-apps.md`, [`AppRoute`]). The full set each time, never a change: the engine
    /// compares it with what it runs, builds a route when a stream needs one, moves the streams,
    /// and tears down what is no longer asked for. Empty means no application has a preset of its
    /// own.
    ///
    /// On Windows the routes are not built: the output-lane entries whose `preset` is not empty
    /// are the rules that name a preset the store has and that loads, keys for the chooser
    /// ([`crate::app_choice::Chooser`]); `[]` with the power off means nobody is in force.
    /// Input-lane entries are ignored there.
    ///
    /// Resent whenever a rule changes, a preset a rule uses is saved, renamed or deleted, or the
    /// output levels every chain shares — master gain, balance, levelling, band count — change;
    /// never because a stream came or went, so a route outlives its application's streams by the
    /// engine's idle time, and a new stream finds its rule at once.
    SetAppRoutes(Vec<AppRoute>),
    /// The sound mode the user chose under Settings > Experimental > «Режим звука», or with
    /// `--audio-mode` (Windows only; the selector design §7.5, §7.6): `auto`, or one of the four
    /// entries, or a later version's value, which runs as `auto`. The engine resolves it on its
    /// facts ([`crate::audio_mode::resolve`]) and, when the **effective** entry changes, moves the
    /// output lane: lane to lane through its device rules, the virtual device it leaves handed back
    /// first. The microphone lane is untouched unless the output lane takes its cable. Answered
    /// with [`AudioToUi::AudioMode`] when the resolution changes. Linux has no sound modes and
    /// takes it and ignores it.
    ///
    /// Not how the choice first reaches the engine: the output lane builds its first pair before a
    /// message is sure to have arrived, so it comes with the engine
    /// (`crossfx_audio::StartOptions::audio_mode`).
    SetAudioMode(crate::AudioMode),
    /// The microphone's audio input choice under Settings > Experimental > Audio input, or with
    /// `--audio-input-mode` (Windows only; 1.2.1): `auto`, `apo` (APO for the microphone) or
    /// `cable` (virtual cable), independent of the output sound mode. The engine resolves it on
    /// its input facts ([`crate::audio_mode::resolve_input`]) and answers with
    /// [`AudioToUi::AudioInput`] when the resolution changes. Linux takes it and ignores it.
    SetAudioInputMode(crate::audio_mode::AudioInputMode),
    /// The user's answer to a probable other processor of the FxSound device (Windows only; the
    /// driver design §4.7, notice N10's "Step aside for `<name>`"): `name`, the executable
    /// [`AudioToUi::ProbableProcessor`] named, joins the engine's known-processors list — which only
    /// has it asked about at once next time — and the output lane stands aside for it for as long as
    /// a process of that name runs (1.1.5: CrossFX never stands aside for one by itself). The end
    /// of it is [`AudioToUi::StepAsideEnded`], or the user's [`UiToAudio::ProcessAgain`]. The app
    /// keeps the name with its settings, for the next start's list. Linux takes it and ignores it.
    StepAsideFor(String),
    /// "Process in CrossFX again" (Windows only; notice N8 of a program stood aside for at the
    /// user's word): the output lane's stand-aside for that program ends, and the program is not
    /// asked about again until it has closed. Nothing happens without such a stand-aside. Linux
    /// takes it and ignores it.
    ProcessAgain,
    /// Look once a second whether a known web browser can be heard through CrossFX
    /// ([`crate::browsers`]), or stop looking: asked while no browser script says anything.
    /// Answered with [`AudioToUi::BrowserAudible`], the first look's answer whatever it is.
    WatchBrowsers(bool),
    /// Read the APO facts again (Windows only; rev 4 R4-D42): sent after the helper
    /// `crossfx-apo-setup.exe` ran (set-up, repair, remove, "Start now…") or after a failed load
    /// was repaired. Clears the engine's own load-failure verdict, reads the endpoints and the
    /// APO's facts again and resolves the sound mode; answered with [`AudioToUi::AudioMode`]
    /// when the resolution changed and [`AudioToUi::ApoStatus`] when the status did. Linux takes
    /// it and ignores it.
    RefreshApo,
    /// Leave the APO for its removal (Windows only; rev 4 R4-D42): disengage every registered and
    /// listed endpoint now and keep the effect disengaged until the next [`UiToAudio::RefreshApo`]
    /// (or a fresh choice resolution), so the engine writes no engaged blob while the helper
    /// removes the registration and restarts Windows Audio. Linux takes it and ignores it.
    DisengageApo,
    /// Leave only the render APO for its removal (Windows only; 1.2.1): disengage every
    /// registered and listed playback endpoint and keep the render effect disengaged until the
    /// next [`UiToAudio::RefreshApo`], leaving the capture APO ("CrossFX microphone") engaged and
    /// untouched. Linux takes it and ignores it.
    DisengageApoOutput,
    /// Leave only the capture APO for its removal (Windows only; 1.2.1): disengage the capture
    /// blob on every registered and listed microphone and keep it disengaged until the next
    /// [`UiToAudio::RefreshApo`], leaving the render APO engaged and untouched. Linux takes it
    /// and ignores it.
    DisengageApoInput,
    /// The calibration wizard's hold on the capture APO blob (Windows only; plan §3.2):
    /// `hold = true` disengages the capture blob once and waits for a fresh non-processing
    /// acknowledgement with a new lock counter, answering [`AudioToUi::CaptureApoHold`];
    /// `hold = false` releases the hold so the engine engages the blob again exactly once.
    /// `token` is echoed in the outcomes. Linux takes it and ignores it.
    HoldCaptureApo {
        /// The wizard's run token.
        token: u64,
        /// `true` to disengage and hold; `false` to release and re-engage.
        hold: bool,
    },
    /// The calibration wizard's request for the capture-only measurement stream (Windows
    /// capture APO path only): `true` while the wizard is measuring (the capture-only stream
    /// opens on the selected microphone, RAW where supported, and after the engine disengaged the
    /// capture blob if the effect is given RAW streams too; otherwise after the hold
    /// disengaged it); `false` when the wizard stops measuring. Separate from
    /// [`UiToAudio::KeepInputAwake`], for which the engine in that path asks the effect for its
    /// live meters and, while nobody records, keeps the microphone open without reading it: what
    /// the meters show is processed, and the wizard measures the unprocessed sound. Linux takes it
    /// and ignores it.
    CaptureMeasurement(bool),
}

/// Control-thread notifications for the GUI.
///
/// The microphone status carries the whole snapshot inline (it is sent on changes only); boxing it
/// would allocate on every status message.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum AudioToUi {
    /// The set of selectable devices changed. Carries both directions; each entry says which.
    Devices(Vec<AudioDevice>),
    /// One lane's connection state or negotiated format changed. `status.processing` and the
    /// counters describe that lane only.
    Status {
        direction: DeviceDirection,
        status: AudioStatus,
    },
    /// What the lane is actually attached to, or `None` when it has no nodes. Sent whenever it
    /// changes. This is what the window shows as the selected device: the engine says what it
    /// did, and nothing on the GUI side has to infer it from a device list.
    Attached {
        direction: DeviceDirection,
        node_name: Option<String>,
    },
    /// A test sound of the channel check was not played ([`UiToAudio::PlayProbe`]): the window says
    /// why. `generation` is the request's.
    ProbeRefused {
        generation: u32,
        reason: crate::calibration::ProbeRefusal,
    },
    /// The volumes a tone of the hearing check is heard through: before every tone, and again when
    /// they change while it is asked for or plays, or shortly after.
    ToneVolume(crate::calibration::ProbeVolume),
    /// A measurement ([`UiToAudio::Measure`]) could not start: the window says why. `generation`
    /// is the request's.
    MeasureRefused {
        generation: u32,
        reason: crate::calibration::MeasureRefusal,
    },
    /// A measurement ([`UiToAudio::Measure`]) finished: its analysis, or why it gave no usable
    /// result (design §5.3). `generation` is the request's.
    Measurement {
        generation: u32,
        outcome: Result<crate::calibration::MeasureOutcome, crate::calibration::MeasureFault>,
    },
    /// Real input-endpoint facts for the calibration wizard's measurement refusals, one per input
    /// device the engine lists; sent when they change. The app never infers them from localized
    /// descriptions.
    InputDeviceFacts(Vec<InputDeviceFacts>),
    /// The real device and port the output lane plays on, which the calibration window keeps its
    /// entry under (`(device, port)`, the port empty where there is none); `None` while it plays
    /// on none. Sent when it changes.
    CalibrationPlace(Option<(String, String)>),
    /// The PipeWire connection dropped; the control thread is retrying.
    Disconnected { reason: String },
    /// Something the user needs to be told about, in already-translated text. `direction` names
    /// the lane it concerns, or `None` for the connection as a whole.
    Error {
        direction: Option<DeviceDirection>,
        message: String,
    },
    /// CrossFX has taken the session default for this direction, and this is what it was before.
    ///
    /// Written to the settings file so the next start can repair a default that a kill left
    /// pointing at a node that is gone.
    RememberedDefault {
        direction: DeviceDirection,
        node_name: String,
    },
    /// The desktop's sound settings picked `node_name` as the system's default device of
    /// `direction`, and the lane, which follows the system's default device (no ranking), takes it
    /// as the user's pick and moves there. The app keeps it as the lane's device, so the next start
    /// begins where the desktop left it. Never sent for a move the engine makes on its own — a
    /// device gone, and the lane falling back to another — which leaves the saved device as it is;
    /// nor, on Windows, for one Windows makes by itself, a virtual cable just installed given the
    /// default.
    DesktopPick {
        direction: DeviceDirection,
        node_name: String,
        /// Made in APO mode, or the mode began with it, and the effect is set up on `node_name` or
        /// the pick ends the mode, which it may have done by now. A ranking decides nothing there,
        /// so the pick is kept with one too. `false` for an output that the mode passes by
        /// unprocessed: Windows may have gone there by itself, and the next start would too. Always
        /// `false` on Linux.
        in_apo_mode: bool,
    },
    /// Whether echo cancellation is running — the module loaded and its source present — and,
    /// when it is not, why: the load error verbatim, so a missing `libspa-aec-webrtc` reads as
    /// `Echo  unavailable` in the strip rather than as a stage that silently did nothing.
    EchoCancel { running: bool, detail: String },
    /// What the running echo canceller found, at most once a second while it runs (Windows: the
    /// microphone lane's own canceller; never sent on Linux). Not sent while
    /// [`AudioToUi::EchoCancel`] says it does not run.
    EchoCancelStats(EchoCancelStats),
    /// The volume of CrossFX's own node changed while attached to this target (U10). The app
    /// persists it in `Settings::device_volumes`, replacing the entry for the same direction and
    /// target, so the next pair built for that device starts where the user left it.
    TargetVolume(TargetVolume),
    /// Something that works but that the user should know, in already-translated text: one
    /// Bluetooth headset as the target of both lanes, which drops its music to call quality (U9);
    /// on Windows, the original FxSound running and holding the virtual device, which the output
    /// lane leaves to it until it quits. Not an [`AudioToUi::Error`], because nothing failed.
    /// `direction` names the lane it concerns, or `None` for both.
    Warning {
        direction: Option<DeviceDirection>,
        message: String,
    },
    /// Every application stream in the graph, both directions, whenever the set or a stream's
    /// route changes (`docs/0.4.0-apps.md`; [`AppStream`] says which streams count). The full
    /// list each time, so the Applications list is always what the graph holds and never an
    /// accumulation of changes. On Windows, where there are no routes, it lists the applications
    /// playing into the output lane's virtual device or, in APO mode, to the real device the effect
    /// runs on (direction `Output`, `route: None`), sent
    /// when that set changes.
    AppStreams(Vec<AppStream>),
    /// The application whose own preset is in force on Windows, or `None` for the user's own
    /// preset (item 3.6, design S: one preset at a time). Sent when the choice changes; the
    /// first report sends it only when somebody is in force, not for an initial `None`. Never
    /// sent on Linux, where rules move streams onto routes and each stream's `route` says so.
    AppInForce(Option<AppKey>),
    /// How the sound mode resolves now (Windows only): the user's choice, the entry that runs, the
    /// choice's reason when it cannot run (notice N7), and each entry's availability and reason —
    /// what the selector, `--status` and `--self-test` show. Sent at the start and whenever it
    /// changes: the choice ([`UiToAudio::SetAudioMode`]) or the facts (a driver or a cable come or
    /// gone). Never sent on Linux.
    AudioMode(crate::audio_mode::Resolution),
    /// How the microphone's audio input resolves now (Windows only; 1.2.1): the choice, the
    /// effective path or honest reason, the set-up target, and both entries' availability.
    /// Sent at the start and whenever it changes. Never sent on Linux.
    AudioInput(crate::audio_mode::InputResolution),
    /// A process other than CrossFX plays both to the FxSound device the output lane captures and
    /// to the lane's real device, and may be processing that device's sound itself (Windows only;
    /// the driver design §4.7, notice N10): `name` is its executable, `device` the FxSound device's
    /// name. Sent once the process has done so for ten seconds — at once for one on the
    /// known-processors list, which the user let process the sound before —, at most twice per
    /// name in a run, the second time only after [`AudioToUi::ProcessorGone`] (a stand-aside for it
    /// that ended begins the count anew); nothing is done on it alone — the answer is
    /// [`UiToAudio::StepAsideFor`]. Never for a program the user took the processing back from
    /// ([`UiToAudio::ProcessAgain`]) while it still runs.
    ProbableProcessor { name: String, device: String },
    /// The process `name` of an [`AudioToUi::ProbableProcessor`] ended, or no longer plays to both
    /// devices, or the output lane has left the FxSound device: the hint is void.
    ProcessorGone { name: String },
    /// The output lane's stand-aside for the program `name`, which the user let process the sound
    /// of the FxSound device `device` ([`UiToAudio::StepAsideFor`]), ended by itself, and CrossFX
    /// processes it again (Windows only): `why` says how.
    StepAsideEnded {
        name: String,
        device: String,
        why: AsideEnd,
    },
    /// Whether a known web browser can be heard through CrossFX, sent when it changes while
    /// [`UiToAudio::WatchBrowsers`] asks. A browser that records from a microphone is in a call and
    /// does not count. On Linux a stream that runs counts, its level not being known.
    BrowserAudible(bool),
    /// The engine finished a [`UiToAudio::SetAsDefault`] with `want: false`: it has handed the
    /// direction's default back (or tried to; `released` is false when the claim could not be
    /// given back). Windows only; sent after the stream stopped and the writes are made.
    DefaultHandedBack {
        direction: DeviceDirection,
        released: bool,
    },
    /// The devices the lane `direction`'s next [`AudioToUi::Error`] is about, by the friendly
    /// names the Sound control panel shows (Windows only; the driver design rev 2 §4.9, notices
    /// N1–N3 and N9; the owner's decision of 2026-12-06): sent just before the error that a lane
    /// is held in exclusive mode or stands aside for another user's session, and only with it.
    /// `device` is the device held, or the one the other session uses; `given_back_to` the real
    /// device the sound went back to (N1). `None` where the engine knows no name (a device gone
    /// meanwhile): the notice then keeps its wording without one. Nothing of it is kept. Sent too
    /// before the error that the output lane stands aside for a program at the user's word (N8 of
    /// a processor): `device` is the FxSound device, `program` the program.
    TroubleDevices {
        direction: DeviceDirection,
        device: Option<String>,
        given_back_to: Option<String>,
        program: Option<String>,
    },
    /// The real device the output lane plays to from its virtual device: its mute and slider, the
    /// silence to tell of ([`crate::silent_output`]) and whether its level is low
    /// ([`crate::quiet_output`]). Windows only. Sent whenever it changes;
    /// `None` once the lane no longer plays there.
    RealOutput(Option<crate::silent_output::RealOutput>),
    /// What is known of the microphone the input lane is attached to, whenever it changes; `None`
    /// without one. Windows only.
    Microphone(Option<MicrophoneFacts>),
    /// How a [`UiToAudio::LevelOutput`] or [`UiToAudio::StopLevelling`] ended, and the real device's label (Windows only).
    Levelled {
        label: String,
        outcome: crate::quiet_output::Levelled,
    },
    /// What is known of the effects Windows and the devices' makers apply, and which devices the
    /// lanes stand on ([`crate::enhancers`]; Windows only). Sent whenever either changes, and when a
    /// read that was asked for is back.
    DeviceEffects(crate::enhancers::DeviceEffects),
    /// The Windows 11 APO mode's live status (rev 4 R4-D39/D42; Windows only): the effect's latest
    /// heartbeat, whether it is fresh and Processing (the load evidence), whether CrossFX has it
    /// engaged, the endpoint it targets and the engine's load verdict. Sent when it changes —
    /// at most about once a second while the heartbeat renews — and once when the APO is left.
    ApoStatus(crate::apo::ApoStatusSnapshot),
    /// Whether the PC's sound is being mixed into the processed microphone (Windows only;
    /// [`UiToAudio::SetPcSoundInMic`]), and when not, a short reason key: `""` while it runs,
    /// `"microphone_off"` while the microphone is not running, `"starting"` while it starts,
    /// `"idle"` while no program records sound, `"no_output"`, `"old_windows"`,
    /// `"capture_unknown"`, `"process_unknown"`, `"render_unknown"` or `"unavailable"`. Sent at
    /// once and whenever this changes.
    PcSoundInMic { running: bool, detail: String },
    /// How the virtual cable's names stand ([`UiToAudio::SetCableNames`]; Windows only): the
    /// devices as they are called now and were before, and why a name could not be changed. Sent
    /// when it changes; empty where no lane stands on a cable of VB-Audio's and none has a name of
    /// CrossFX's.
    CableNames(crate::cable_names::CableNames),
    /// The Windows 11 APO mode's microphone (capture APO) status (plan §3.2; Windows only). `None`
    /// when the build has no capture APO (`MIC_APO == None`) or the APO mode is left. Sent on
    /// changes; renewals and frames-only moves are coalesced by the engine.
    ApoMicrophone(Option<crate::apo::ApoMicrophoneSnapshot>),
    /// The calibration wizard's capture-hold acknowledgement (`token` echoes
    /// [`UiToAudio::HoldCaptureApo`]).
    CaptureApoHold {
        token: u64,
        outcome: crate::apo::CaptureApoHoldOutcome,
    },
}

/// How a stand-aside for a program the user let process the FxSound device's sound ended by
/// itself ([`AudioToUi::StepAsideEnded`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsideEnd {
    /// No process of that name runs any more.
    Closed,
    /// It runs, but other programs have played to the FxSound device for four seconds while it
    /// played nothing to the real device: it processes nothing, and without CrossFX nothing would
    /// be heard (the owner's answer of 2026-12-16).
    NotProcessing,
}

/// Real endpoint facts of one input device, propagated by the engine for the measurement
/// refusals (K5): never inferred by the app from localized device names.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputDeviceFacts {
    /// The device's [`crate::AudioDevice::name`].
    pub node_name: String,
    /// On a Bluetooth link (Linux bluez facts, Windows BTH enumerator).
    pub bluetooth: bool,
    /// The computer's own built-in microphone or array (Windows array on HDAUDIO/INTELAUDIO/ACPI,
    /// Linux internal PCI/platform capture node).
    pub built_in: bool,
    /// Whether the endpoint advertises RAW capture; `None` on Linux (RAW by construction) or
    /// when unknown.
    pub raw_supported: Option<bool>,
    /// A Linux echo-canceller's virtual source (monitor/echo-cancel nodes refused like virtual
    /// nodes).
    pub echo_cancel: bool,
    /// A virtual capture node (`Audio/Source/Virtual` on Linux; a virtual endpoint/cable on
    /// Windows), refused for measurement like any other virtual node.
    pub virtual_node: bool,
}

/// What the endpoint of the input lane's microphone says ([`AudioToUi::Microphone`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MicrophoneFacts {
    /// Its name among the devices ([`crate::AudioDevice::name`]).
    pub node_name: String,
    /// On a Bluetooth link.
    pub bluetooth: bool,
    /// The array in a laptop's lid or a tablet.
    pub built_in: bool,
    /// Whether its last stream was captured RAW; `None` before the first.
    pub raw: Option<bool>,
    /// Its level in Windows, in whole decibels; `None` when it cannot be read.
    pub level_db: Option<f32>,
}

/// What the Windows microphone lane's echo canceller found ([`AudioToUi::EchoCancelStats`]).
///
/// What the output holds is the lane's own measure, `removed_db` beside its presence test
/// (`echo_heard`, `echo_removed`, `echo_left`): the canceller's own `erle_db`, `converged` and
/// `echo_found` follow AEC3's slow linear-filter estimate and are here for the log and the
/// status only, never for a verdict (`crossfx_aec`, "What its statistics mean").
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EchoCancelStats {
    /// The device the far end comes from, by its name.
    pub far_end: String,
    /// Why that one, in a few English words: `"echo reference"` (the user's pick), `"call
    /// application"`, `"output lane"`, `"communications default"`, `"default device"`, or
    /// `"last output device"`.
    pub far_end_from: String,
    /// The microphone's level in the far end's pauses (its 10th percentile over the last 30 s),
    /// in dBFS: `None` until half a second of such pauses has been heard.
    pub floor_db: Option<f32>,
    /// Whether the microphone follows the far end at the echo's delay, over the last judged
    /// seconds (most of the last five): `None` until a second has been judged.
    pub echo_heard: Option<bool>,
    /// Energy into the canceller over energy out of it, in dB, over the last judged second with
    /// an echo heard: `None` otherwise. It cannot exceed what the echo stands over the noise
    /// floor, so a faint leak reads low however well it is removed.
    pub removed_db: Option<f32>,
    /// While an echo is heard: whether what is left of it is no louder than the noise around it,
    /// over the last judged seconds (most of the last five).
    pub echo_removed: Option<bool>,
    /// Three judged seconds in a row heard an echo and found it not removed, and three have not
    /// since cleared it: the failure a report is read for.
    pub echo_left: bool,
    /// The makeup gain is held down until the echo is known to be gone or absent
    /// ([`ECHO_GAIN_POLICY`]).
    pub gain_capped: bool,
    /// AEC3's estimate of its linear filter's echo return loss enhancement, in dB.
    pub erle_db: Option<f32>,
    /// The delay between the far end and its echo AEC3 found, in milliseconds.
    pub delay_ms: Option<u32>,
    /// AEC3's linear filter has converged (its own estimate).
    pub converged: bool,
    /// `converged` latched: AEC3 has found the echo at some point.
    pub echo_found: bool,
    /// Samples that were not numbers, taken as silence.
    pub non_finite_samples: u64,
    /// The delay hint the canceller started from, in milliseconds: the streams' estimate, or the
    /// delay the last canceller on the same two devices learnt. Read against `delay_ms` while the
    /// far end sounds alone: AEC3 finds the echo from a hint about 30 ms early to 10 ms late.
    pub delay_hint_ms: Option<u32>,
    /// The far end's FIFO, which brings the far device's loopback onto the microphone's clock.
    pub far_fifo: EchoFarFifo,
}

/// The Windows echo canceller's far-end FIFO, as its stream thread last published it (once a
/// second): counted since the stream started.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EchoFarFifo {
    /// Loopback packets taken.
    pub packets: u64,
    /// Zeros put where a packet's stamp showed frames the endpoint lost.
    pub gap_frames: u64,
    /// Zeros made up for a packet that came late.
    pub late_frames: u64,
    /// Far frames dropped: their time had passed, or the FIFO jumped back to its fill.
    pub dropped_frames: u64,
    /// Times the FIFO jumped back to its fill.
    pub jumps: u64,
    /// Packets marked as following a gap in the loopback's data (the first after the start not
    /// counted).
    pub discontinuities: u64,
    /// Times the far end went quiet after it had delivered.
    pub quiet_spells: u64,
    /// The drift control's rate offset, ppm: positive when the far device's clock runs fast
    /// against the microphone's.
    pub ppm: f32,
    /// The fill as the drift control sees it, with the frames in flight, ms.
    pub fill_ms: f32,
    /// The fill it holds: how far the far end is held behind the microphone, ms.
    pub set_point_ms: f32,
}

/// What the microphone lane does about a preset's gain while its echo canceller may still let an
/// echo through (integration design §10, Q2: "Noisy Room" and other presets with gain and a gate).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EchoGainPolicy {
    /// Nothing: the preset's gain applies from the canceller's first frame (Q2 (a)).
    Nothing,
    /// From each canceller's start, the voice chain's makeup gain is held at most `most_db` dB
    /// under what the preset asks — never under unity, never over the preset's — until the
    /// lane's presence test has three judged seconds in a row that heard no echo or found it
    /// removed; held again whenever three in a row find an echo left, or the release came from
    /// seconds that heard nothing and one then hears an echo left in (Q2 (b)).
    CapMakeup { most_db: f32 },
    /// Nothing in the lane; the presets with gain and a gate are to be marked "not for calls with
    /// speakers" where they are offered (Q2 (c)). Only the predicate exists ([`Self::marks`]): no
    /// preset list, Lite menu or tray draws the mark yet, and no translation table has its text,
    /// so this answer needs that UI work before the constant may name it (review b1; a test
    /// refuses it until then).
    MarkPresets,
}

impl EchoGainPolicy {
    /// The makeup gain the voice chain runs at while the cap holds, for a preset that asks for
    /// `asked` dB: `asked` itself unless [`Self::CapMakeup`].
    #[must_use]
    pub fn capped_makeup_db(self, asked: f32) -> f32 {
        match self {
            Self::CapMakeup { most_db } if asked > 0.0 => {
                (asked - most_db.max(0.0)).max(0.0).min(asked)
            }
            _ => asked,
        }
    }

    /// Whether a voice preset of `params` is one to mark "not for calls with speakers": gain
    /// after a gate, and only under [`Self::MarkPresets`].
    #[must_use]
    pub fn marks(self, params: &InputDspParams) -> bool {
        self == Self::MarkPresets && params.gate_on && params.makeup_db > 0.0
    }
}

/// The owner's answer to Q2: (b), a cap of at most 3 dB (2026-11-22, `AGENTS.md` §3.1: yes to all
/// of the integration design's recommendations, §10). Should it change, (a) is the one line
/// [`EchoGainPolicy::Nothing`] here; (c), [`EchoGainPolicy::MarkPresets`], is this line too but
/// only once the preset mark is drawn (its doc): flipped alone it would take the cap away and
/// mark nothing.
pub const ECHO_GAIN_POLICY: EchoGainPolicy = EchoGainPolicy::CapMakeup { most_db: 3.0 };

#[cfg(test)]
mod tests {
    use super::*;

    /// Review b1: Q2 (c) is not a one-line change yet. Nothing draws the preset mark, so
    /// `ECHO_GAIN_POLICY = MarkPresets` alone would take the makeup-gain cap away and mark nothing
    /// — option (a) under another name. Whoever draws the mark (preset list, Lite menu, tray, a
    /// string in all 29 tables) removes this test with it.
    #[test]
    fn the_preset_mark_is_not_chosen_while_nothing_draws_it() {
        assert_ne!(
            ECHO_GAIN_POLICY,
            EchoGainPolicy::MarkPresets,
            "Q2 (c) needs the preset mark drawn first"
        );
    }

    #[test]
    fn a_corrupt_input_snapshot_cannot_reach_a_filter_design() {
        // Every field non-finite at once, which is what a hand-edited settings file or a truncated
        // preset can produce. The contract is the one `DspParams` keeps: a non-finite value is not
        // clamped, it is replaced, because clamping carries an intent the value never had. The
        // case that would hurt most here is the ceiling — a limiter whose ceiling is NaN compares
        // false against everything and passes the lot.
        let mut params = InputDspParams {
            highpass_hz: f32::NAN,
            gate_threshold_db: f32::NEG_INFINITY,
            gate_ratio: f32::NAN,
            gate_range_db: f32::NAN,
            gate_attack_ms: f32::NAN,
            gate_release_ms: f32::NAN,
            gate_hold_ms: f32::NAN,
            filter_q: f32::NAN,
            deesser_hz: f32::NAN,
            deesser_threshold_db: f32::NAN,
            compressor_threshold_db: f32::NAN,
            compressor_ratio: f32::NAN,
            compressor_knee_db: f32::NAN,
            compressor_attack_ms: f32::NAN,
            compressor_release_ms: f32::NAN,
            makeup_db: f32::NAN,
            ceiling_db: f32::NAN,
            band_center_hz: [f32::NAN; eq::MAX_BANDS],
            band_boost_db: [f32::INFINITY; eq::MAX_BANDS],
            denoise_level: DenoiseLevel::Strong,
            denoise_control: DenoiseControl {
                max_suppression_db: f32::NAN,
                vad_threshold: f32::INFINITY,
                voice_preservation: f32::NEG_INFINITY,
                wet_dry: f32::NAN,
            },
            ..InputDspParams::default()
        };
        params.sanitise();

        let default = InputDspParams::default();
        assert_eq!(params.ceiling_db, default.ceiling_db);
        assert_eq!(params.gate_ratio, default.gate_ratio);
        assert_eq!(params.highpass_hz, default.highpass_hz);
        assert_eq!(params.makeup_db, default.makeup_db);
        let (centers, boosts) = params.bands();
        assert!(centers.iter().all(|hz| hz.is_finite() && *hz > 0.0));
        assert!(boosts.iter().all(|db| db.is_finite()));
        // The control surface falls back to the row of the level it was overriding — Strong —
        // and not to the default snapshot's Medium.
        assert_eq!(params.denoise_control, DenoiseLevel::Strong.control());
    }

    #[test]
    fn the_denoise_control_surface_is_clamped_rather_than_replaced() {
        let mut params = InputDspParams {
            denoise_control: DenoiseControl {
                max_suppression_db: 500.0,
                vad_threshold: 3.0,
                voice_preservation: -1.0,
                wet_dry: 2.0,
            },
            ..InputDspParams::default()
        };
        params.sanitise();
        assert_eq!(
            params.denoise_control,
            DenoiseControl {
                max_suppression_db: *crate::limits::DENOISE_MAX_SUPPRESSION_DB.end(),
                vad_threshold: 1.0,
                voice_preservation: 0.0,
                wet_dry: 1.0,
            }
        );
    }

    #[test]
    fn a_valid_control_surface_survives_sanitising_untouched() {
        // A preset's own row, inside every range, is a value someone meant and must come out
        // exactly as it went in — including one the level table would never produce.
        let row = DenoiseControl {
            max_suppression_db: 30.0,
            vad_threshold: 0.2,
            voice_preservation: 0.1,
            wet_dry: 0.75,
        };
        let mut params = InputDspParams {
            denoise_control: row,
            ..InputDspParams::default()
        };
        params.sanitise();
        assert_eq!(params.denoise_control, row);
    }

    #[test]
    fn the_default_input_snapshot_means_what_a_0_3_0_snapshot_meant() {
        // A snapshot from a version that had none of these fields must read as what that version
        // always did: no denoiser unless asked, and when asked, the network as it then was — the
        // Medium row — one network per channel, the corner the preset named, no de-reverb, and a
        // gate that listens to level alone.
        let default = InputDspParams::default();
        assert!(!default.rnnoise);
        assert_eq!(default.denoise_level, DenoiseLevel::Medium);
        assert_eq!(default.denoise_channels, DenoiseChannelMode::Independent);
        assert_eq!(default.denoise_control, DenoiseLevel::Medium.control());
        assert_eq!(default.deesser_mode, DeEsserMode::Classic);
        assert_eq!(default.dereverb, DereverbLevel::Off);
        assert!(!default.vad_gate);
        // And the default is already sane, so sanitising it changes nothing.
        let mut checked = default;
        checked.sanitise();
        assert_eq!(checked, default);
    }

    #[test]
    fn the_default_meters_are_all_zero_and_the_structure_stays_copy() {
        // The transport is a triple buffer of `Copy` values; a field that owned heap memory
        // would make the audio thread free an allocation. This is the same guard the audio crate
        // keeps, repeated at the source so the type cannot drift away from it unnoticed.
        const fn assert_copy<T: Copy>() {}
        assert_copy::<Meters>();
        assert_copy::<InputDspParams>();
        assert_copy::<DspParams>();
        assert_copy::<DspEvent>();

        let meters = Meters::default();
        assert_eq!(meters.input_peak, 0.0);
        assert_eq!(meters.input_rms_db, 0.0);
        assert_eq!(meters.noise_floor_db, 0.0);
        assert_eq!(meters.denoise_reduction_db, 0.0);
        assert_eq!(meters.deesser_hz, 0.0);
        assert_eq!(meters.dereverb_reduction_db, 0.0);
        assert_eq!(meters.latency_frames, 0);
        assert_eq!(meters.capture_frames, 0);
        assert_eq!(meters.capture_sum_squares, 0.0);
        assert_eq!(meters.capture_peak, 0.0);
        assert_eq!(meters.capture_clipped, 0);
        assert!(!meters.active);
        assert_eq!(meters.sample_rate, 48_000, "the rate the engine starts at");
    }

    #[test]
    fn the_capture_accumulator_does_not_lose_precision_over_a_calibration_phase() {
        // Five seconds at 48 kHz of a −20 dBFS tone summed in f32 drifts by parts in a thousand;
        // the field is f64 so that it does not. Pin the type by using it as one.
        let mut meters = Meters::default();
        let amplitude = 0.1_f32;
        let frames = 5 * 48_000_u64;
        for _ in 0..frames {
            meters.capture_frames += 1;
            meters.capture_sum_squares += f64::from(amplitude * amplitude);
        }
        let rms = (meters.capture_sum_squares / meters.capture_frames as f64).sqrt();
        assert!((rms - f64::from(amplitude)).abs() < 1e-6, "{rms}");
    }

    #[test]
    fn the_control_messages_carry_their_lane() {
        // Both lanes run at once, so every message that concerns one of them says which; a
        // status without a direction would be a status the window cannot place.
        let status = AudioToUi::Status {
            direction: DeviceDirection::Input,
            status: AudioStatus::default(),
        };
        assert!(matches!(
            status,
            AudioToUi::Status {
                direction: DeviceDirection::Input,
                ..
            }
        ));
        let detached = AudioToUi::Attached {
            direction: DeviceDirection::Output,
            node_name: None,
        };
        assert_eq!(detached.clone(), detached, "messages compare by value");
        let claim = UiToAudio::SetAsDefault {
            direction: DeviceDirection::Input,
            want: false,
        };
        assert_ne!(
            claim,
            UiToAudio::SetAsDefault {
                direction: DeviceDirection::Output,
                want: false,
            }
        );
        // A connection-wide error has no lane.
        let error = AudioToUi::Error {
            direction: None,
            message: "socket closed".to_owned(),
        };
        assert!(matches!(
            error,
            AudioToUi::Error {
                direction: None,
                ..
            }
        ));
        assert_eq!(
            UiToAudio::DetachLane(DeviceDirection::Input),
            UiToAudio::DetachLane(DeviceDirection::Input)
        );
        assert_ne!(
            UiToAudio::SetEchoCancel(true),
            UiToAudio::SetEchoCancel(false)
        );
        assert_eq!(
            UiToAudio::SetInputChain("podcast".to_owned()),
            UiToAudio::SetInputChain("podcast".to_owned())
        );
        let unavailable = AudioToUi::EchoCancel {
            running: false,
            detail: "libspa-aec-webrtc not found".to_owned(),
        };
        assert!(matches!(
            unavailable,
            AudioToUi::EchoCancel { running: false, .. }
        ));
    }

    #[test]
    fn an_out_of_range_input_value_is_clamped_rather_than_replaced() {
        // The other half of the asymmetry: +40 dB of makeup is a number someone meant, just too
        // large, so it becomes the largest allowed rather than the default.
        let mut params = InputDspParams {
            makeup_db: 40.0,
            gate_ratio: 500.0,
            ceiling_db: 6.0,
            ..InputDspParams::default()
        };
        params.sanitise();
        assert_eq!(params.makeup_db, *crate::limits::MAKEUP_DB.end());
        assert_eq!(params.gate_ratio, *crate::limits::GATE_RATIO.end());
        assert_eq!(
            params.ceiling_db, 0.0,
            "a ceiling may never permit clipping"
        );
    }

    #[test]
    fn the_high_pass_order_is_one_of_the_three_the_chain_can_build() {
        for (asked, built) in [(0, 0), (1, 2), (2, 2), (3, 2), (4, 4), (9, 4), (255, 4)] {
            let mut params = InputDspParams {
                highpass_order: asked,
                ..InputDspParams::default()
            };
            params.sanitise();
            assert_eq!(params.highpass_order, built, "order {asked}");
        }
    }

    #[test]
    fn neither_snapshot_starts_muted() {
        // A fresh start is never asleep, and a snapshot from before the field existed must not
        // silence anything.
        assert!(!DspParams::default().mute);
        assert!(!InputDspParams::default().mute);
    }

    #[test]
    fn the_hall_is_off_by_default_and_sanitising_clamps_its_strength() {
        assert_eq!(DspParams::default().mode_reverb, ModeReverb::Off);
        assert_eq!(ModeReverb::default(), ModeReverb::Off);
        for (asked, kept) in [(0, 10), (9, 10), (10, 10), (50, 50), (100, 100), (101, 100)] {
            let mut params = DspParams {
                mode_reverb: ModeReverb::Hall { strength: asked },
                ..DspParams::default()
            };
            params.sanitise();
            assert_eq!(params.mode_reverb, ModeReverb::Hall { strength: kept });
        }
        let mut params = DspParams::default();
        params.sanitise();
        assert_eq!(params.mode_reverb, ModeReverb::Off);
        assert_eq!(ModeReverb::Off.strength(), None);
        assert_eq!(ModeReverb::DEFAULT_HALL.strength(), Some(50));
        // Still a memcpy to hand to the audio thread.
        const fn assert_copy<T: Copy>() {}
        assert_copy::<DspParams>();
        assert!(!std::mem::needs_drop::<DspParams>());
    }

    #[test]
    fn sanitising_keeps_a_sleeping_systems_mute() {
        // The mute reaches the audio thread through `sanitise`, like every other field; a
        // sanitiser that rebuilt the snapshot from defaults would wake the speakers mid-suspend.
        let mut output = DspParams {
            mute: true,
            master_gain_db: f32::NAN,
            ..DspParams::default()
        };
        output.sanitise();
        assert!(output.mute);
        assert_eq!(output.master_gain_db, DspParams::default().master_gain_db);

        let mut input = InputDspParams {
            mute: true,
            ceiling_db: f32::NAN,
            ..InputDspParams::default()
        };
        input.sanitise();
        assert!(input.mute);
        assert_eq!(input.ceiling_db, InputDspParams::default().ceiling_db);

        // And the other way: sanitising never mutes.
        let mut awake = DspParams::default();
        awake.sanitise();
        assert!(!awake.mute);
        let mut awake = InputDspParams::default();
        awake.sanitise();
        assert!(!awake.mute);
    }

    #[test]
    fn a_mute_is_a_change_of_snapshot() {
        // The engines skip a snapshot equal to the one they applied; a mute that compared equal
        // would never reach the lane.
        let muted = DspParams {
            mute: true,
            ..DspParams::default()
        };
        assert_ne!(muted, DspParams::default());
        let muted = InputDspParams {
            mute: true,
            ..InputDspParams::default()
        };
        assert_ne!(muted, InputDspParams::default());
    }

    fn headphones(volumes: &[f32]) -> TargetVolume {
        TargetVolume {
            direction: DeviceDirection::Output,
            target: "alsa_output.usb-headphones".to_owned(),
            port: String::new(),
            channel_volumes: volumes.to_vec(),
            mute: false,
            extra: toml::Table::new(),
        }
    }

    #[test]
    fn a_remembered_volume_inside_the_range_survives_sanitising_untouched() {
        let entry = TargetVolume {
            mute: true,
            ..headphones(&[0.0, 0.25, 1.0, 4.0])
        };
        assert_eq!(entry.clone().sanitised(), Some(entry));
        // No channels at all is still a remembered mute.
        let bare = TargetVolume {
            mute: true,
            ..headphones(&[])
        };
        assert_eq!(bare.clone().sanitised(), Some(bare));
    }

    #[test]
    fn a_remembered_volume_that_is_not_a_number_drops_the_entry() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(headphones(&[0.5, bad]).sanitised(), None, "{bad}");
        }
    }

    #[test]
    fn a_negative_remembered_volume_drops_the_entry_rather_than_reading_as_silence() {
        // Clamping −0.5 to 0 would replay a mute nobody set; dropping it makes the device one
        // never seen, which is the never-raise path.
        assert_eq!(headphones(&[-0.5, 0.5]).sanitised(), None);
    }

    #[test]
    fn a_remembered_volume_above_twelve_decibels_is_clamped_not_dropped() {
        let loud = headphones(&[9.0, 4.5]).sanitised().expect("kept");
        assert_eq!(loud.channel_volumes, [4.0, 4.0]);
        assert_eq!(*crate::limits::TARGET_VOLUME.end(), 4.0);
    }

    #[test]
    fn a_remembered_volume_without_a_target_is_dropped() {
        let nameless = TargetVolume {
            target: String::new(),
            ..headphones(&[0.5, 0.5])
        };
        assert_eq!(nameless.sanitised(), None);
    }

    #[test]
    fn a_remembered_volume_keeps_no_more_channels_than_a_props_can_carry() {
        let wide = headphones(&[0.5; 200]).sanitised().expect("kept");
        assert_eq!(
            wide.channel_volumes.len(),
            crate::limits::TARGET_VOLUME_CHANNELS
        );
    }

    #[test]
    fn a_target_volume_round_trips_through_toml_under_the_designed_keys() {
        let entry = TargetVolume {
            direction: DeviceDirection::Input,
            target: "alsa_input.usb-fifine".to_owned(),
            port: String::new(),
            channel_volumes: vec![0.5, 0.75],
            mute: true,
            extra: toml::Table::new(),
        };
        let text = toml::to_string(&entry).expect("serialise");
        for line in [
            "direction = \"input\"",
            "target = \"alsa_input.usb-fifine\"",
            "channel_volumes = [0.5, 0.75]",
            "mute = true",
        ] {
            assert!(text.contains(line), "missing {line:?} in:\n{text}");
        }
        let back: TargetVolume = toml::from_str(&text).expect("parse");
        assert_eq!(back, entry);
    }

    #[test]
    fn a_short_target_volume_entry_fills_in_its_missing_fields() {
        // A hand edit that leaves out a key costs that key, not the settings file around it.
        let parsed: TargetVolume = toml::from_str("target = \"alsa_output.pci\"\n").expect("parse");
        assert_eq!(
            parsed,
            TargetVolume {
                direction: DeviceDirection::Output,
                target: "alsa_output.pci".to_owned(),
                port: String::new(),
                channel_volumes: Vec::new(),
                mute: false,
                extra: toml::Table::new(),
            }
        );
    }

    #[test]
    fn the_upstream_review_messages_carry_their_lane_and_compare_by_value() {
        let priority = UiToAudio::SetDevicePriority {
            direction: DeviceDirection::Output,
            names: vec!["alsa_output.usb".to_owned(), "alsa_output.pci".to_owned()],
            new_devices_first: false,
        };
        assert_eq!(priority.clone(), priority);
        assert_ne!(
            priority,
            UiToAudio::SetDevicePriority {
                direction: DeviceDirection::Input,
                names: vec!["alsa_output.usb".to_owned(), "alsa_output.pci".to_owned()],
                new_devices_first: false,
            },
            "one ranking per lane"
        );
        assert_ne!(
            priority,
            UiToAudio::SetDevicePriority {
                direction: DeviceDirection::Output,
                names: vec!["alsa_output.usb".to_owned(), "alsa_output.pci".to_owned()],
                new_devices_first: true,
            },
            "where a device not ranked yet goes is part of the ranking"
        );
        // An empty ranking is a message of its own: follow the system.
        let follow = UiToAudio::SetDevicePriority {
            direction: DeviceDirection::Output,
            names: Vec::new(),
            new_devices_first: false,
        };
        assert_ne!(follow, priority);

        let seed = UiToAudio::SeedTargetVolumes(vec![headphones(&[0.5, 0.5])]);
        assert_eq!(seed.clone(), seed);
        assert_ne!(
            UiToAudio::SystemSleeping(true),
            UiToAudio::SystemSleeping(false)
        );
        assert_ne!(
            UiToAudio::KeepInputAwake(true),
            UiToAudio::KeepInputAwake(false)
        );
        assert_ne!(
            UiToAudio::WatchInputMeters(true),
            UiToAudio::WatchInputMeters(false)
        );

        let report = AudioToUi::TargetVolume(headphones(&[0.3, 0.3]));
        assert!(matches!(
            &report,
            AudioToUi::TargetVolume(TargetVolume {
                direction: DeviceDirection::Output,
                ..
            })
        ));
        let warning = AudioToUi::Warning {
            direction: None,
            message: "call quality".to_owned(),
        };
        assert!(matches!(
            warning,
            AudioToUi::Warning {
                direction: None,
                ..
            }
        ));
        assert_ne!(report, warning, "a warning is not a volume report");
        // The same shape as an error, with the same text: still not one, so the window can show
        // a warning without the red of a failure.
        assert_ne!(
            warning,
            AudioToUi::Error {
                direction: None,
                message: "call quality".to_owned(),
            },
            "a warning is not an error, even with the same text"
        );
    }

    fn battlefield() -> AppKey {
        AppKey {
            binary: "bf6.exe".to_owned(),
            name: "Battlefield 6".to_owned(),
            flatpak: String::new(),
        }
    }

    #[test]
    fn route_parameters_know_which_chain_they_drive() {
        assert_eq!(
            RouteParams::Output(DspParams::default()).direction(),
            DeviceDirection::Output
        );
        assert_eq!(
            RouteParams::Input(InputDspParams::default()).direction(),
            DeviceDirection::Input
        );
    }

    #[test]
    fn route_parameters_are_sanitised_by_the_rules_of_their_own_chain() {
        let mut output = RouteParams::Output(DspParams {
            master_gain_db: f32::NAN,
            ..DspParams::default()
        });
        output.sanitise();
        let RouteParams::Output(params) = output else {
            panic!("still an output snapshot");
        };
        assert_eq!(params.master_gain_db, DspParams::default().master_gain_db);

        let mut input = RouteParams::Input(InputDspParams {
            ceiling_db: f32::NAN,
            ..InputDspParams::default()
        });
        input.sanitise();
        let RouteParams::Input(params) = input else {
            panic!("still an input snapshot");
        };
        assert_eq!(params.ceiling_db, InputDspParams::default().ceiling_db);
    }

    #[test]
    fn a_route_is_consistent_only_when_its_parameters_are_for_its_own_lane() {
        let mut route = AppRoute {
            direction: DeviceDirection::Output,
            app: battlefield(),
            preset: "Gaming".to_owned(),
            params: RouteParams::Output(DspParams::default()),
            chain: String::new(),
        };
        assert!(route.is_consistent());
        route.params = RouteParams::Input(InputDspParams::default());
        assert!(
            !route.is_consistent(),
            "an input snapshot for a playback route"
        );
        route.direction = DeviceDirection::Input;
        route.chain = "voice".to_owned();
        assert!(route.is_consistent());
    }

    #[test]
    fn the_route_set_compares_by_value_so_the_engine_can_diff_it() {
        let route = AppRoute {
            direction: DeviceDirection::Output,
            app: battlefield(),
            preset: "Gaming".to_owned(),
            params: RouteParams::Output(DspParams::default()),
            chain: String::new(),
        };
        let set = UiToAudio::SetAppRoutes(vec![route.clone()]);
        assert_eq!(set.clone(), set);
        let louder = AppRoute {
            params: RouteParams::Output(DspParams {
                master_gain_db: 3.0,
                ..DspParams::default()
            }),
            ..route.clone()
        };
        assert_ne!(
            set,
            UiToAudio::SetAppRoutes(vec![louder]),
            "a changed level is a changed set"
        );
        assert_ne!(set, UiToAudio::SetAppRoutes(Vec::new()));
        let other_preset = AppRoute {
            preset: "Movies".to_owned(),
            ..route
        };
        assert_ne!(set, UiToAudio::SetAppRoutes(vec![other_preset]));
    }

    #[test]
    fn an_app_stream_round_trips_through_toml_with_and_without_a_route() {
        let routed = AppStream {
            id: 87,
            direction: DeviceDirection::Output,
            app: battlefield(),
            route: Some("Gaming".to_owned()),
        };
        let text = toml::to_string(&routed).expect("serialise");
        for line in ["id = 87", "direction = \"output\"", "route = \"Gaming\""] {
            assert!(text.contains(line), "missing {line:?} in:\n{text}");
        }
        assert_eq!(toml::from_str::<AppStream>(&text).expect("parse"), routed);

        let on_its_lane = AppStream {
            id: 91,
            direction: DeviceDirection::Input,
            app: AppKey {
                binary: "discord".to_owned(),
                name: "Discord".to_owned(),
                flatpak: "com.discordapp.Discord".to_owned(),
            },
            route: None,
        };
        let text = toml::to_string(&on_its_lane).expect("serialise");
        assert!(!text.contains("route"), "no route, no key: {text}");
        assert_eq!(
            toml::from_str::<AppStream>(&text).expect("parse"),
            on_its_lane
        );
    }

    #[test]
    fn the_stream_report_is_its_own_message() {
        let streams = AudioToUi::AppStreams(vec![AppStream {
            id: 87,
            direction: DeviceDirection::Output,
            app: battlefield(),
            route: None,
        }]);
        assert_eq!(streams.clone(), streams);
        assert_ne!(streams, AudioToUi::AppStreams(Vec::new()));
        assert!(
            matches!(streams, AudioToUi::AppStreams(list) if list[0].app.display() == "Battlefield 6")
        );
    }

    #[test]
    fn the_padding_past_the_live_bands_is_left_where_it_is() {
        // The same rule `DspParams` follows: only the live entries are frequencies, so clamping
        // the tail into the equalizer's window would rewrite a snapshot that was already correct.
        let mut params = InputDspParams {
            num_bands: 3,
            ..InputDspParams::default()
        };
        params.band_center_hz[7] = 0.0;
        params.sanitise();
        assert_eq!(params.band_center_hz[7], 0.0);
    }

    /// Q2 (b) holds the makeup at most its size under the preset's, never under unity and never
    /// over the preset's; (a) and (c) leave it alone, and only (c) marks presets with a gate and
    /// gain.
    #[test]
    fn the_gain_policy_caps_the_makeup_by_at_most_its_size_and_only_c_marks_presets() {
        let cap = EchoGainPolicy::CapMakeup { most_db: 3.0 };
        assert_eq!(cap.capped_makeup_db(12.0), 9.0);
        assert_eq!(cap.capped_makeup_db(2.0), 0.0, "not under unity");
        assert_eq!(cap.capped_makeup_db(0.0), 0.0);
        assert_eq!(cap.capped_makeup_db(-4.0), -4.0, "a cut is no gain to cap");
        for other in [EchoGainPolicy::Nothing, EchoGainPolicy::MarkPresets] {
            assert_eq!(other.capped_makeup_db(12.0), 12.0);
        }
        let noisy = InputDspParams {
            gate_on: true,
            makeup_db: 12.0,
            ..InputDspParams::default()
        };
        assert!(EchoGainPolicy::MarkPresets.marks(&noisy));
        assert!(!cap.marks(&noisy));
        assert!(!EchoGainPolicy::Nothing.marks(&noisy));
        let plain = InputDspParams {
            gate_on: false,
            ..noisy
        };
        assert!(!EchoGainPolicy::MarkPresets.marks(&plain));
        assert!(
            matches!(ECHO_GAIN_POLICY, EchoGainPolicy::CapMakeup { most_db } if most_db > 0.0),
            "(b), the owner's answer to Q2"
        );
    }
}
