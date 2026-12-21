//! Real-time DSP shell around `crossfx_dsp::Engine` for `crossfx_apo.dll` (design rev 4,
//! R4-D36/D37/D40).
//!
//! One persistent shell per COM object, allocated once in `try_new` (non-RT). `set_format` and
//! `process_block` never allocate: all buffers (the engine, the dry scratch, the delay line) are
//! fixed-size `Vec`s reserved upfront. The shell also owns the small state machine that makes
//! switching between bit-exact delayed pass-through and processing click-free:
//!
//! - every block is produced by the *current* source ([`Phase::Bypass`] = input delayed by the
//!   engine's latency, [`Phase::Processed`] = `Engine::process`), so the output always has the
//!   same latency as `GetLatency` says;
//! - when the desired source changes, the shell fades the current output to zero over about
//!   10 ms, switches, and fades back in over about 20 ms (a short dip to silence — never a
//!   crossfade, which would comb-filter);
//! - leaving processing resets nothing until the next engagement, and entering processing resets
//!   the engine and syncs the event counters so a pre-existing reset counter does not fire on a
//!   fresh lock.

use crossfx_core::NUM_SPECTRUM_BARS;
use crossfx_core::apo::{ApoControlBlob, ApoMeters};
use crossfx_core::messages::{DspEvent, TailEnd};
use crossfx_dsp::{ChannelSide, Engine};

/// Mutable snapshot of one RT block's post-processing meters, transferred to the watcher thread
/// through a triple buffer (RT writer never blocks).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct MetersSnapshot {
    pub(crate) frames_processed: u64,
    pub(crate) sample_rate: u32,
    pub(crate) active: bool,
    pub(crate) peak_left: f32,
    pub(crate) peak_right: f32,
    pub(crate) spectrum: [f32; NUM_SPECTRUM_BARS],
}

impl MetersSnapshot {
    pub(crate) fn to_apo(self, written_at: u64) -> ApoMeters {
        ApoMeters {
            frames_processed: self.frames_processed,
            written_at,
            sample_rate: self.sample_rate,
            active: self.active,
            peak_left: self.peak_left,
            peak_right: self.peak_right,
            spectrum: self.spectrum,
        }
    }
}

/// Speaker bitmask order of `WAVEFORMATEXTENSIBLE` (`ksmedia.h`), lowest bit first.
const SPEAKER_BITS: [(u32, SpeakerKind); 18] = [
    (0x0000_0001, SpeakerKind::FrontLeft),   // SPEAKER_FRONT_LEFT
    (0x0000_0002, SpeakerKind::FrontRight),  // SPEAKER_FRONT_RIGHT
    (0x0000_0004, SpeakerKind::FrontCentre), // SPEAKER_FRONT_CENTER
    (0x0000_0008, SpeakerKind::Lfe),         // SPEAKER_LOW_FREQUENCY
    (0x0000_0010, SpeakerKind::Left),        // SPEAKER_BACK_LEFT
    (0x0000_0020, SpeakerKind::Right),       // SPEAKER_BACK_RIGHT
    (0x0000_0040, SpeakerKind::Left),        // SPEAKER_FRONT_LEFT_OF_CENTER
    (0x0000_0080, SpeakerKind::Right),       // SPEAKER_FRONT_RIGHT_OF_CENTER
    (0x0000_0100, SpeakerKind::Centre),      // SPEAKER_BACK_CENTER
    (0x0000_0200, SpeakerKind::Left),        // SPEAKER_SIDE_LEFT
    (0x0000_0400, SpeakerKind::Right),       // SPEAKER_SIDE_RIGHT
    (0x0000_0800, SpeakerKind::Centre),      // SPEAKER_TOP_CENTER
    (0x0000_1000, SpeakerKind::Left),        // SPEAKER_TOP_FRONT_LEFT
    (0x0000_2000, SpeakerKind::Centre),      // SPEAKER_TOP_FRONT_CENTER
    (0x0000_4000, SpeakerKind::Right),       // SPEAKER_TOP_FRONT_RIGHT
    (0x0000_8000, SpeakerKind::Left),        // SPEAKER_TOP_BACK_LEFT
    (0x0001_0000, SpeakerKind::Centre),      // SPEAKER_TOP_BACK_CENTER
    (0x0002_0000, SpeakerKind::Right),       // SPEAKER_TOP_BACK_RIGHT
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpeakerKind {
    FrontLeft,
    FrontRight,
    FrontCentre,
    Lfe,
    Left,
    Right,
    Centre,
}

fn apply_channel_mask(engine: &mut Engine, dsp_channels: usize, mask: u32) {
    let ch = dsp_channels.clamp(1, MAX_DSP_CHANNELS);
    if mask == 0 {
        engine.set_lfe_channel(None);
        engine.set_front_pair(None);
        engine.set_centre_channel(None);
        engine.set_channel_sides(None);
        return;
    }
    let mut fl: Option<usize> = None;
    let mut fr: Option<usize> = None;
    let mut fc: Option<usize> = None;
    let mut lfe: Option<usize> = None;
    let mut sides = [ChannelSide::Centre; MAX_DSP_CHANNELS];
    let mut slot = 0_usize;
    for &(bit, kind) in &SPEAKER_BITS {
        if mask & bit == 0 {
            continue;
        }
        if slot >= ch {
            break;
        }
        match kind {
            SpeakerKind::FrontLeft => {
                fl = Some(slot);
                sides[slot] = ChannelSide::Left;
            }
            SpeakerKind::FrontRight => {
                fr = Some(slot);
                sides[slot] = ChannelSide::Right;
            }
            SpeakerKind::FrontCentre => {
                fc = Some(slot);
                sides[slot] = ChannelSide::Centre;
            }
            SpeakerKind::Lfe => {
                lfe = Some(slot);
                sides[slot] = ChannelSide::Centre;
            }
            SpeakerKind::Left => sides[slot] = ChannelSide::Left,
            SpeakerKind::Right => sides[slot] = ChannelSide::Right,
            SpeakerKind::Centre => sides[slot] = ChannelSide::Centre,
        }
        slot += 1;
    }
    let centre = if ch > 1 { fc } else { None };
    let front_pair = fl.zip(fr);
    engine.set_lfe_channel(lfe);
    engine.set_front_pair(front_pair);
    engine.set_centre_channel(centre);
    engine.set_channel_sides(Some(&sides[..ch]));
}

/// Maximum channel count processed by `crossfx_dsp::Engine` (rev 4 scope: 2–8).
pub(crate) const MAX_DSP_CHANNELS: usize = 8;
/// Maximum frames per internal chunk (`Engine::new` caps `max_block_frames` here).
pub(crate) const MAX_QUANTUM_FRAMES: usize = 2048;
/// Largest delay line the lock accepts; the engine's look-ahead latency must fit (it is tens of
/// frames at every supported rate).
pub(crate) const MAX_DELAY_FRAMES: usize = 2048;

const FADE_OUT_SECONDS: f32 = 0.010;
const FADE_IN_SECONDS: f32 = 0.020;

/// Which sound source the shell is currently producing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Input delayed by the engine's latency: bit-exact pass-through.
    Bypass,
    /// `Engine::process` on the input.
    Processed,
}

/// Why the shell is passing audio through unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FormatState {
    /// Locked format is in scope (16–192 kHz, 2–8 channels) and the engine fits.
    #[default]
    InScope,
    /// Outside the supported scope: `unsupported_format` in the heartbeat, latency 0.
    Unsupported,
}

/// Persistent real-time DSP state owned by one APO object.
pub(crate) struct DspShell {
    engine: Engine,
    sample_rate: f32,
    channels: usize,
    format_state: FormatState,
    latency_frames: usize,
    /// Current source and the source the last published blob asks for.
    current: Phase,
    target: Phase,
    /// Fade gain 0..=1 applied to the output.
    gain: f32,
    fade_out_step: f32,
    fade_in_step: f32,
    mute_gain: f32,
    mute_step: f32,
    /// Event counters the engine last saw (synced on entering Processed).
    last_reset_seq: u64,
    last_events: [u32; crossfx_core::apo::APO_EVENT_SLOTS],
    /// Delay line for the locked latency (`MAX_DELAY_FRAMES * MAX_DSP_CHANNELS` interleaved
    /// channel slots, only the first `latency_frames * channels` used).
    delay: Vec<f32>,
    delay_read_frame: usize,
}

impl DspShell {
    /// Allocate the persistent engine and every buffer upfront (non-RT). Returns `Err(())` when a
    /// reservation fails; the caller then accepts the lock as pass-through and reports
    /// `out_of_memory`.
    pub(crate) fn try_new() -> Result<Self, ()> {
        let mut delay = Vec::new();
        delay
            .try_reserve_exact(MAX_DELAY_FRAMES * MAX_DSP_CHANNELS)
            .map_err(|_| ())?;
        delay.resize(MAX_DELAY_FRAMES * MAX_DSP_CHANNELS, 0.0);

        let sample_rate = 48_000.0_f32;
        let engine = Engine::new(sample_rate, MAX_QUANTUM_FRAMES, 2);
        let fade_out_frames = fade_frames(sample_rate, FADE_OUT_SECONDS);
        let fade_in_frames = fade_frames(sample_rate, FADE_IN_SECONDS);
        Ok(Self {
            engine,
            sample_rate,
            channels: 2,
            format_state: FormatState::InScope,
            latency_frames: 0,
            current: Phase::Bypass,
            target: Phase::Bypass,
            gain: 1.0,
            fade_out_step: 1.0 / (fade_out_frames as f32),
            fade_in_step: 1.0 / (fade_in_frames as f32),
            mute_gain: 1.0,
            mute_step: 1.0 / (fade_out_frames as f32),
            last_reset_seq: 0,
            last_events: [0; crossfx_core::apo::APO_EVENT_SLOTS],
            delay,
            delay_read_frame: 0,
        })
    }

    /// Reconfigure for a lock without allocating. Out-of-scope formats (rate outside
    /// 16–192 kHz, channel count outside 2–8, or latency beyond the delay line) accept the lock
    /// as bit-exact pass-through with latency 0 and report [`FormatState::Unsupported`].
    pub(crate) fn lock_format(&mut self, sample_rate: f32, channels: usize, channel_mask: u32) {
        let rate_ok = sample_rate.is_finite() && (16_000.0..=192_000.0).contains(&sample_rate);
        let channels_ok = (2..=MAX_DSP_CHANNELS).contains(&channels);
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        self.sample_rate = sample_rate;
        self.channels = channels.clamp(1, MAX_DSP_CHANNELS);
        self.current = Phase::Bypass;
        self.target = Phase::Bypass;
        self.gain = 1.0;
        let fade_out_frames = fade_frames(sample_rate, FADE_OUT_SECONDS);
        let fade_in_frames = fade_frames(sample_rate, FADE_IN_SECONDS);
        self.fade_out_step = 1.0 / (fade_out_frames as f32);
        self.fade_in_step = 1.0 / (fade_in_frames as f32);
        let mute_frames = fade_frames(sample_rate, 0.020);
        self.mute_gain = 1.0;
        self.mute_step = 1.0 / (mute_frames as f32);
        self.last_reset_seq = 0;
        self.last_events = [0; crossfx_core::apo::APO_EVENT_SLOTS];
        if let Some(slice) = self.delay.get_mut(..MAX_DELAY_FRAMES * MAX_DSP_CHANNELS) {
            slice.fill(0.0);
        }
        self.delay_read_frame = 0;

        if !rate_ok || !channels_ok {
            self.format_state = FormatState::Unsupported;
            self.latency_frames = 0;
            return;
        }
        let dsp_channels = channels.min(MAX_DSP_CHANNELS);
        self.engine.set_format(sample_rate, dsp_channels);
        apply_channel_mask(&mut self.engine, dsp_channels, channel_mask);
        let latency = self.engine.latency_frames();
        if latency > MAX_DELAY_FRAMES {
            self.format_state = FormatState::Unsupported;
            self.latency_frames = 0;
            return;
        }
        self.format_state = FormatState::InScope;
        self.latency_frames = latency;
    }

    /// The locked format's state.
    pub(crate) fn format_state(&self) -> FormatState {
        self.format_state
    }

    /// Latency reported by `GetLatency`, in 100 ns units: the engine's look-ahead latency when
    /// the lock is in scope and processing, and 0 for an out-of-scope lock (pass-through).
    pub(crate) fn latency_100ns(&self) -> i64 {
        if self.format_state != FormatState::InScope {
            return 0;
        }
        let frames = self.latency_frames as f64;
        let rate = f64::from(self.sample_rate.max(1.0));
        ((frames / rate) * 10_000_000.0).round() as i64
    }

    /// Whether the shell is currently producing processed audio (tests only).
    #[cfg(test)]
    pub(crate) fn is_processing(&self) -> bool {
        self.current == Phase::Processed && self.target == Phase::Processed
    }

    /// Snapshot the post-DSP meters for the watcher thread (RT-safe, no allocation).
    /// `frames_processed` is the engine's processed-audio accumulator (`ResetProcessedTime`
    /// zeroes it), not the pass-through frame total of the heartbeat.
    pub(crate) fn meters(&self) -> MetersSnapshot {
        let m = self.engine.meters();
        if self.current != Phase::Processed {
            return MetersSnapshot {
                frames_processed: m.processed_samples,
                sample_rate: self.sample_rate.round().max(0.0) as u32,
                ..MetersSnapshot::default()
            };
        }
        MetersSnapshot {
            frames_processed: m.processed_samples,
            sample_rate: m.sample_rate,
            active: m.active,
            peak_left: m.peak_left,
            peak_right: m.peak_right,
            spectrum: m.spectrum,
        }
    }

    /// Reset every filter's state (`IAudioProcessingObject::Reset`), non-RT.
    pub(crate) fn reset(&mut self) {
        self.engine.reset();
        self.current = Phase::Bypass;
        self.target = Phase::Bypass;
        self.gain = 1.0;
        self.mute_gain = 1.0;
        self.last_reset_seq = 0;
        self.last_events = [0; crossfx_core::apo::APO_EVENT_SLOTS];
        if let Some(slice) = self.delay.get_mut(..MAX_DELAY_FRAMES * MAX_DSP_CHANNELS) {
            slice.fill(0.0);
        }
        self.delay_read_frame = 0;
    }

    /// Process one block in place (RT: no allocation, no locks, no syscalls). `dst` already holds
    /// the input (zero-filled for a `BUFFER_SILENT` source). Returns `true` when this block came
    /// from the processed source with the processed phase active, for the heartbeat/meters.
    pub(crate) fn process_block(
        &mut self,
        dst: &mut [f32],
        frames: usize,
        desired_processing: bool,
        blob: &ApoControlBlob,
    ) -> bool {
        let channels = self.channels.max(1);
        if frames == 0 || self.format_state != FormatState::InScope {
            return false;
        }
        let sample = frames.saturating_mul(channels);
        if sample == 0 || sample > dst.len() {
            return false;
        }
        let frames = sample / channels;

        self.target = if desired_processing {
            Phase::Processed
        } else {
            Phase::Bypass
        };

        // The block is produced by the source that was current at its start. A change of target
        // fades that source out to zero first; the switch happens at the block boundary, then
        // the next block fades the new source in. No crossfade, no allocation.
        let block_phase = self.current;
        let (gain_from, gain_to) = if self.current != self.target {
            let drop = frames as f32 * self.fade_out_step;
            let to = (self.gain - drop).max(0.0);
            (self.gain, to)
        } else {
            let rise = frames as f32 * self.fade_in_step;
            let to = (self.gain + rise).min(1.0);
            (self.gain, to)
        };

        match block_phase {
            Phase::Bypass => self.run_bypass(dst, frames, channels),
            Phase::Processed => self.run_processed(dst, frames, channels, blob),
        }
        // Mute belongs to the processing path only: a disengaged/power-off pass-through stays
        // raw at device level, never muted by leftover DspParams.
        self.apply_gains(
            dst,
            frames,
            channels,
            gain_from,
            gain_to,
            blob.params.mute && desired_processing,
        );

        if self.current != self.target {
            if gain_to <= 1.0e-6 {
                self.current = self.target;
                self.gain = 0.0;
                if self.current == Phase::Processed {
                    self.begin_processed(blob);
                }
            } else {
                self.gain = gain_to;
            }
        } else {
            self.gain = gain_to;
        }
        block_phase == Phase::Processed && self.current == Phase::Processed
    }

    /// Entering the processed source: reset the engine and take the current event counters as
    /// already seen, so a pre-existing counter does not fire on a fresh engagement.
    fn begin_processed(&mut self, blob: &ApoControlBlob) {
        self.engine.reset();
        self.mute_gain = if blob.params.mute { 0.0 } else { 1.0 };
        self.last_reset_seq = blob.reset_filter_seq;
        self.last_events = blob.events;
    }

    /// Bit-exact pass-through delayed by the engine's latency. In place: each frame's input is
    /// written into the ring and the oldest ring frame becomes the output.
    fn run_bypass(&mut self, dst: &mut [f32], frames: usize, channels: usize) {
        let latency = self.latency_frames;
        if latency == 0 {
            return;
        }
        let ch = channels.min(MAX_DSP_CHANNELS);
        for f in 0..frames {
            let base = f * channels;
            let read_base = self.delay_read_frame * ch;
            for c in 0..ch {
                let slot = read_base + c;
                let input = dst[base + c];
                if let Some(cell) = self.delay.get_mut(slot) {
                    let old = *cell;
                    *cell = input;
                    dst[base + c] = old;
                }
            }
            self.delay_read_frame += 1;
            if self.delay_read_frame >= latency {
                self.delay_read_frame = 0;
            }
        }
    }

    /// Keeps the delay line tracking the input while processing (so a later switch back to
    /// pass-through continues the same delayed stream), applies events/params, then processes
    /// each chunk through the engine.
    fn run_processed(
        &mut self,
        dst: &mut [f32],
        frames: usize,
        channels: usize,
        blob: &ApoControlBlob,
    ) {
        if blob.reset_filter_seq != self.last_reset_seq {
            // Event slot 0 is authoritative; the legacy reset_filter_seq fires only when slot 0 did
            // not change in the same blob, so one reset event never runs twice.
            if blob.reset_filter_seq != 0 && blob.events[0] == self.last_events[0] {
                self.engine.handle_event(DspEvent::ResetFilterState);
            }
            self.last_reset_seq = blob.reset_filter_seq;
        }
        for (slot, &value) in blob.events.iter().enumerate() {
            if value != self.last_events[slot] {
                if (self.last_events[slot] != 0 || value != 0)
                    && let Some(event) = event_for_slot(slot)
                {
                    self.engine.handle_event(event);
                }
                self.last_events[slot] = value;
            }
        }
        self.engine.apply(&blob.params);

        // Track the dry input in the delay line.
        if self.latency_frames > 0 {
            for chunk_start in (0..frames).step_by(MAX_QUANTUM_FRAMES) {
                let chunk = (frames - chunk_start).min(MAX_QUANTUM_FRAMES);
                self.push_delay_from(dst, chunk_start, chunk, channels);
            }
        }

        let mut offset = 0;
        while offset < frames {
            let chunk = (frames - offset).min(MAX_QUANTUM_FRAMES);
            let start = offset * channels;
            let end = start + chunk * channels;
            if let Some(slice) = dst.get_mut(start..end) {
                self.engine.process(slice, channels);
            }
            offset += chunk;
        }
    }

    fn push_delay_from(&mut self, src: &[f32], start_frame: usize, frames: usize, channels: usize) {
        let latency = self.latency_frames;
        if latency == 0 {
            return;
        }
        let ch = channels.min(MAX_DSP_CHANNELS);
        for f in 0..frames {
            let base = (start_frame + f) * channels;
            let read_base = self.delay_read_frame * ch;
            for c in 0..ch {
                if let Some(dst_cell) = self.delay.get_mut(read_base + c) {
                    *dst_cell = src[base + c];
                }
            }
            self.delay_read_frame += 1;
            if self.delay_read_frame >= latency {
                self.delay_read_frame = 0;
            }
        }
    }

    /// Linear fade across the block from `from` to `to` combined with the 20 ms mute ramp
    /// (`DspParams::mute`; the chain keeps running while the output is ramped to silence).
    fn apply_gains(
        &mut self,
        dst: &mut [f32],
        frames: usize,
        channels: usize,
        from: f32,
        to: f32,
        mute: bool,
    ) {
        let target_mute = if mute { 0.0_f32 } else { 1.0_f32 };
        let fade_active = (from - 1.0).abs() > f32::EPSILON || (to - 1.0).abs() > f32::EPSILON;
        let step = if frames == 0 {
            0.0
        } else {
            (to - from) / (frames as f32)
        };
        let mut g = from;
        for f in 0..frames {
            g += step;
            if (self.mute_gain - target_mute).abs() > f32::EPSILON {
                if self.mute_gain < target_mute {
                    self.mute_gain = (self.mute_gain + self.mute_step).min(1.0);
                } else {
                    self.mute_gain = (self.mute_gain - self.mute_step).max(0.0);
                }
            }
            let gain = if fade_active { g } else { 1.0 } * self.mute_gain;
            if (gain - 1.0).abs() > f32::EPSILON {
                let base = f * channels;
                for c in 0..channels {
                    if let Some(sample) = dst.get_mut(base + c) {
                        *sample *= gain;
                    }
                }
            }
        }
    }
}

fn event_for_slot(slot: usize) -> Option<DspEvent> {
    use crossfx_core::apo::{
        APO_EVENT_RESET_FILTER_STATE, APO_EVENT_RESET_PROCESSED_TIME, APO_EVENT_RESET_SPECTRUM,
        APO_EVENT_REVERB_TAIL_MOVED, APO_EVENT_REVERB_TAIL_STOPPED,
    };
    match slot {
        APO_EVENT_RESET_FILTER_STATE => Some(DspEvent::ResetFilterState),
        APO_EVENT_RESET_SPECTRUM => Some(DspEvent::ResetSpectrum),
        APO_EVENT_RESET_PROCESSED_TIME => Some(DspEvent::ResetProcessedTime),
        APO_EVENT_REVERB_TAIL_STOPPED => Some(DspEvent::ReverbTail(TailEnd::Stopped)),
        APO_EVENT_REVERB_TAIL_MOVED => Some(DspEvent::ReverbTail(TailEnd::Moved)),
        _ => None,
    }
}

fn fade_frames(sample_rate: f32, seconds: f32) -> usize {
    (sample_rate.max(1.0) * seconds).round().max(1.0) as usize
}

/// The `DspParams` a test blob carries by default.
#[cfg(test)]
fn test_blob(engaged: bool, params: crossfx_core::messages::DspParams) -> ApoControlBlob {
    ApoControlBlob {
        engaged,
        generation: 1,
        renewed_at: 1,
        lease_ms: crossfx_core::apo::APO_LEASE_MS,
        params,
        ..ApoControlBlob::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::messages::{DspParams, ModeReverb};

    #[test]
    fn channel_mask_maps_lfe_front_pair_centre_and_sides_for_surround() {
        let mut shell = DspShell::try_new().expect("shell");
        shell.lock_format(48_000.0, 6, 0x3F);
        let blob = test_blob(
            true,
            DspParams {
                power: false,
                balance: 10.0,
                ..DspParams::default()
            },
        );
        let frames = 2048;
        let mut buf = vec![0.5_f32; frames * 6];
        // Fade in and let the steady state settle (the dip delays the start of processing).
        for _ in 0..5 {
            buf.fill(0.5);
            shell.process_block(&mut buf, frames, true, &blob);
        }
        assert!(shell.is_processing());
        let last = &buf[(frames - 1) * 6..frames * 6];
        assert!(last[0].abs() < 0.2, "FL should be attenuated: {}", last[0]);
        assert!((last[1] - 0.5).abs() < 0.05, "FR: {}", last[1]);
        assert!((last[2] - 0.5).abs() < 0.05, "FC: {}", last[2]);
        assert!((last[3] - 0.5).abs() < 0.05, "LFE: {}", last[3]);
        assert!(last[4].abs() < 0.2, "RL should be attenuated: {}", last[4]);
        assert!((last[5] - 0.5).abs() < 0.05, "RR: {}", last[5]);
    }

    #[test]
    fn supported_format_boundaries_16k_192k_and_2_to_8_channels_are_in_scope() {
        let mut shell = DspShell::try_new().expect("shell");
        for (rate, channels) in [
            (16_000.0_f32, 2_usize),
            (16_000.0, 8),
            (192_000.0, 2),
            (192_000.0, 8),
        ] {
            shell.lock_format(rate, channels, 0);
            assert_eq!(
                shell.format_state(),
                FormatState::InScope,
                "{rate} {channels}"
            );
            assert!(shell.latency_100ns() > 0);
            let blob = test_blob(
                true,
                DspParams {
                    master_gain_db: -6.0,
                    ..DspParams::default()
                },
            );
            let frames = 64;
            let mut buf = vec![0.25_f32; frames * channels];
            for _ in 0..6 {
                buf.fill(0.25);
                let _ = shell.process_block(&mut buf, frames, true, &blob);
            }
            assert!(buf.iter().all(|sample| sample.is_finite()));
        }
        // Just outside either boundary is still unsupported pass-through with latency 0.
        for (rate, channels) in [
            (15_999.5_f32, 2_usize),
            (192_000.5, 2),
            (48_000.0, 1),
            (48_000.0, 9),
        ] {
            shell.lock_format(rate, channels, 0);
            assert_eq!(
                shell.format_state(),
                FormatState::Unsupported,
                "{rate} {channels}"
            );
            assert_eq!(shell.latency_100ns(), 0);
        }
    }

    #[test]
    fn processed_output_matches_direct_engine_including_parameter_changes_and_dip_return() {
        let mut shell = DspShell::try_new().expect("shell");
        shell.lock_format(48_000.0, 2, 0x3);
        let mut reference = Engine::new(48_000.0, MAX_QUANTUM_FRAMES, 2);
        reference.set_format(48_000.0, 2);
        apply_channel_mask(&mut reference, 2, 0x3);
        let frames = 512_usize;
        let render_input = |block: usize| -> Vec<f32> {
            (0..frames * 2)
                .map(|i| {
                    let n = (block * frames * 2 + i) as f32;
                    (n * 0.031).sin() * 0.3 + (n * 0.007).cos() * 0.1
                })
                .collect()
        };
        let mut blob = test_blob(
            true,
            DspParams {
                master_gain_db: -6.0,
                effects: [0.4, 0.3, 0.2, 0.1, 0.8],
                mode_reverb: ModeReverb::Hall { strength: 55 },
                ..DspParams::default()
            },
        );
        // Warm both into the processed phase: the shell fades out bypass, switches, resets the
        // engine at the switch; the reference is reset at that same point and fed the same
        // fade-in blocks so both engines' state stays identical once the fade-in reaches unity.
        let mut block = 0;
        while !shell.is_processing() {
            let input = render_input(block);
            let mut out = input.clone();
            shell.process_block(&mut out, frames, true, &blob);
            block += 1;
            assert!(block < 64, "the shell must enter processing");
        }
        reference.reset();
        while shell.gain < 1.0 {
            let input = render_input(block);
            let mut shell_out = input.clone();
            let mut ref_out = input.clone();
            shell.process_block(&mut shell_out, frames, true, &blob);
            reference.apply(&blob.params);
            reference.process(&mut ref_out, 2);
            block += 1;
            assert!(block < 64, "the fade-in must reach unity");
        }
        for _ in 0..8 {
            let input = render_input(block);
            let mut shell_out = input.clone();
            let mut ref_out = input.clone();
            shell.process_block(&mut shell_out, frames, true, &blob);
            reference.apply(&blob.params);
            reference.process(&mut ref_out, 2);
            assert_eq!(
                shell_out, ref_out,
                "steady processed parity at block {block}"
            );
            block += 1;
        }
        // A parameter change mid-stream stays bit-identical to the direct engine.
        blob.generation += 1;
        blob.params.master_gain_db = 3.0;
        blob.params.balance = -2.0;
        blob.params.mode_reverb = ModeReverb::Hall { strength: 80 };
        for _ in 0..8 {
            let input = render_input(block);
            let mut shell_out = input.clone();
            let mut ref_out = input.clone();
            shell.process_block(&mut shell_out, frames, true, &blob);
            reference.apply(&blob.params);
            reference.process(&mut ref_out, 2);
            assert_eq!(
                shell_out, ref_out,
                "parameter change parity at block {block}"
            );
            block += 1;
        }
        // Switch off: the dip passes through silence and returns to delayed bit-exact bypass.
        let mut saw_dip = false;
        let bypass_blob = test_blob(false, blob.params);
        for _ in 0..16 {
            let input = render_input(block);
            let mut out = input.clone();
            shell.process_block(&mut out, frames, false, &bypass_blob);
            if shell.gain < 0.05 {
                saw_dip = true;
            }
            block += 1;
        }
        assert!(saw_dip, "switching to pass-through dips to silence");
        assert!(!shell.is_processing());
        // Back to processing: after the fade-in the output again matches the direct engine.
        while !shell.is_processing() {
            let input = render_input(block);
            let mut out = input.clone();
            shell.process_block(&mut out, frames, true, &blob);
            block += 1;
            assert!(block < 128, "the shell must re-enter processing");
        }
        reference.reset();
        while shell.gain < 1.0 {
            let input = render_input(block);
            let mut shell_out = input.clone();
            let mut ref_out = input.clone();
            shell.process_block(&mut shell_out, frames, true, &blob);
            reference.apply(&blob.params);
            reference.process(&mut ref_out, 2);
            block += 1;
            assert!(block < 160, "the return fade-in must reach unity");
        }
        for _ in 0..6 {
            let input = render_input(block);
            let mut shell_out = input.clone();
            let mut ref_out = input.clone();
            shell.process_block(&mut shell_out, frames, true, &blob);
            reference.apply(&blob.params);
            reference.process(&mut ref_out, 2);
            assert_eq!(shell_out, ref_out, "parity after return at block {block}");
            block += 1;
        }
    }

    #[test]
    fn out_of_scope_formats_are_pass_through_with_zero_latency() {
        let mut shell = DspShell::try_new().expect("shell");
        for (rate, channels) in [(8_000.0, 2), (44_100.0, 1), (48_000.0, 9), (384_000.0, 2)] {
            shell.lock_format(rate, channels, 0);
            assert_eq!(shell.format_state(), FormatState::Unsupported);
            assert_eq!(shell.latency_100ns(), 0);
            let blob = test_blob(true, DspParams::default());
            let frames = 32;
            let ch = channels.min(MAX_DSP_CHANNELS);
            let mut buf = vec![0.25_f32; frames * ch];
            assert!(!shell.process_block(&mut buf, frames, true, &blob));
            assert!(buf.iter().all(|&s| (s - 0.25).abs() < 1e-6));
        }
    }

    #[test]
    fn pass_through_is_delayed_by_latency_and_bit_exact() {
        let mut shell = DspShell::try_new().expect("shell");
        shell.lock_format(48_000.0, 2, 0x3);
        let latency = shell.latency_frames;
        assert!(latency > 0, "the default engine has a look-ahead");
        let blob = test_blob(false, DspParams::default());
        let frames = 256;
        let input: Vec<f32> = (0..frames * 2).map(|i| ((i as f32) * 0.01).sin()).collect();
        let mut buf = input.clone();
        shell.process_block(&mut buf, frames, false, &blob);
        // First `latency` frames are the primed zeros; from then on the output is the input
        // shifted by exactly `latency` frames, sample for sample.
        for (i, &s) in buf.iter().take(latency * 2).enumerate() {
            assert_eq!(s, 0.0, "sample {i} in the latency priming");
        }
        for i in latency * 2..input.len() {
            assert_eq!(buf[i], input[i - latency * 2], "sample {i}");
        }
        assert_eq!(
            shell.latency_100ns(),
            (latency as f64 / 48_000.0 * 1e7).round() as i64
        );
    }

    #[test]
    fn switching_dips_to_silence_and_never_clicks() {
        let mut shell = DspShell::try_new().expect("shell");
        shell.lock_format(48_000.0, 2, 0x3);
        let params = DspParams {
            master_gain_db: -6.0,
            ..DspParams::default()
        };
        let blob = test_blob(true, params);
        let frames = 128; // small blocks so the fade spans several
        let mut buf = vec![0.5_f32; frames * 2];
        // Pre-roll in pass-through so the delay line holds real audio before click tracking.
        let mut previous_last = 0.0_f32;
        for _ in 0..8 {
            buf.fill(0.5);
            shell.process_block(&mut buf, frames, false, &blob);
            previous_last = *buf.last().unwrap_or(&0.0);
        }
        assert!(
            (previous_last - 0.5).abs() < 1e-6,
            "pass-through fills the delay line"
        );
        let mut saw_zero = false;
        let mut saw_processed = false;
        for block in 0..64 {
            let desired = block >= 8;
            buf.fill(0.5);
            shell.process_block(&mut buf, frames, desired, &blob);
            // No step between consecutive samples bigger than the input's own step.
            let first = buf[0];
            assert!(
                (first - previous_last).abs() < 0.08,
                "block {block}: click {previous_last} -> {first}"
            );
            for pair in buf.windows(2) {
                assert!((pair[0] - pair[1]).abs() < 0.08, "block {block} click");
            }
            let peak = buf.iter().fold(0.0_f32, |p, &s| p.max(s.abs()));
            if desired && shell.gain < 0.05 {
                saw_zero = true;
            }
            if desired && shell.is_processing() && peak > 0.2 {
                saw_processed = true;
            }
            previous_last = *buf.last().unwrap_or(&0.0);
            if block > 24 && shell.is_processing() {
                // The processed source applies -6 dB (≈0.2506 for a 0.5 input).
                assert!(
                    (peak - 0.2506).abs() < 0.02,
                    "block {block}: peak {peak} not attenuated to -6 dB"
                );
            }
        }
        assert!(saw_zero, "the switch passes through silence (dip)");
        assert!(saw_processed, "the processed source comes in after the dip");
    }

    #[test]
    fn events_advance_through_the_wire_counters_and_ignore_the_initial_value() {
        let mut shell = DspShell::try_new().expect("shell");
        shell.lock_format(48_000.0, 2, 0x3);
        let mut blob = test_blob(
            true,
            DspParams {
                mode_reverb: ModeReverb::Hall { strength: 100 },
                ..DspParams::default()
            },
        );
        blob.reset_filter_seq = 5;
        blob.events[crossfx_core::apo::APO_EVENT_RESET_FILTER_STATE] = 9;
        let frames = 256;
        let mut buf = vec![0.0_f32; frames * 2];
        for block in 0..8 {
            for f in 0..frames {
                let s = ((block * frames + f) as f32 * 0.045).sin() * 0.3;
                buf[f * 2] = s;
                buf[f * 2 + 1] = s;
            }
            shell.process_block(&mut buf, frames, true, &blob);
        }
        assert!(shell.is_processing());

        // A fresh later reset counter must not leave the hall ringing forever: simply exercising
        // the path with a changed counter must not panic and must keep processing.
        blob.reset_filter_seq = 6;
        blob.events[crossfx_core::apo::APO_EVENT_RESET_FILTER_STATE] = 10;
        buf.fill(0.25);
        assert!(shell.process_block(&mut buf, frames, true, &blob));
        assert_eq!(shell.last_reset_seq, 6);
        assert_eq!(
            shell.last_events[crossfx_core::apo::APO_EVENT_RESET_FILTER_STATE],
            10
        );

        // A tail-stop event through slot 3 is accepted.
        blob.events[crossfx_core::apo::APO_EVENT_REVERB_TAIL_STOPPED] = 2;
        buf.fill(0.25);
        assert!(shell.process_block(&mut buf, frames, true, &blob));
        assert_eq!(
            shell.last_events[crossfx_core::apo::APO_EVENT_REVERB_TAIL_STOPPED],
            2
        );
    }

    #[test]
    fn disengaging_fades_out_to_delayed_pass_through() {
        let mut shell = DspShell::try_new().expect("shell");
        shell.lock_format(48_000.0, 2, 0x3);
        let engaged = test_blob(
            true,
            DspParams {
                master_gain_db: -12.0,
                ..DspParams::default()
            },
        );
        let disengaged = test_blob(false, DspParams::default());
        let frames = 256;
        let mut buf = vec![0.5_f32; frames * 2];
        for _ in 0..10 {
            buf.fill(0.5);
            shell.process_block(&mut buf, frames, true, &engaged);
        }
        assert!(shell.is_processing());
        let mut previous = *buf.last().unwrap();
        for _ in 0..20 {
            buf.fill(0.5);
            shell.process_block(&mut buf, frames, false, &disengaged);
            let first = buf[0];
            assert!(
                (first - previous).abs() < 0.05,
                "click {previous} -> {first}"
            );
            previous = *buf.last().unwrap();
        }
        // Back to pass-through at unity: 0.5 in, 0.5 out after the fade.
        assert!(
            (previous - 0.5).abs() < 0.01,
            "pass-through unity: {previous}"
        );
        assert!(!shell.is_processing());
        assert!(!shell.process_block(&mut buf, frames, false, &disengaged));
    }

    #[test]
    fn mute_ramps_to_silence_while_the_chain_keeps_running() {
        let mut shell = DspShell::try_new().expect("shell");
        shell.lock_format(48_000.0, 2, 0x3);
        let mut blob = test_blob(true, DspParams::default());
        let frames = 480_usize; // 10 ms blocks; the mute ramp is about 20 ms
        let mut buf = vec![0.5_f32; frames * 2];
        for _ in 0..8 {
            buf.fill(0.5);
            shell.process_block(&mut buf, frames, true, &blob);
        }
        assert!(shell.is_processing());
        let before = shell.meters().frames_processed;
        assert!(before > 0, "the engine counts processed frames");

        blob.generation = 2;
        blob.params.mute = true;
        for _ in 0..4 {
            buf.fill(0.5);
            shell.process_block(&mut buf, frames, true, &blob);
        }
        let peak = buf.iter().fold(0.0_f32, |p, &s| p.max(s.abs()));
        assert!(
            peak < 0.01,
            "muted output must fall to silence: peak {peak}"
        );
        assert!(
            shell.meters().frames_processed > before,
            "the chain keeps running while muted"
        );

        blob.generation = 3;
        blob.params.mute = false;
        for _ in 0..4 {
            buf.fill(0.5);
            shell.process_block(&mut buf, frames, true, &blob);
        }
        let peak = buf.iter().fold(0.0_f32, |p, &s| p.max(s.abs()));
        assert!(
            peak > 0.1,
            "unmute must restore processed audio: peak {peak}"
        );
    }

    #[test]
    fn custom_reverb_types_process_and_turn_off_within_four_tenths() {
        use crossfx_core::{ReverbAlgorithm, ReverbConfig};
        let mut shell = DspShell::try_new().expect("shell");
        shell.lock_format(48_000.0, 2, 0x3);
        let frames = 480_usize; // 10 ms blocks
        let mut blob = test_blob(
            true,
            DspParams {
                mode_reverb: ModeReverb::Off,
                ..DspParams::default()
            },
        );
        let mut buf = vec![0.0_f32; frames * 2];
        let mut generation = 1_u32;
        for algorithm in ReverbAlgorithm::ALL {
            let config = ReverbConfig::for_algorithm(algorithm);
            blob.params.mode_reverb = config.to_mode_reverb(70);
            blob.generation = generation;
            generation += 1;
            for block in 0..12 {
                for f in 0..frames {
                    let s = ((block * frames + f) as f32 * 0.05).sin() * 0.25;
                    buf[f * 2] = s;
                    buf[f * 2 + 1] = s;
                }
                shell.process_block(&mut buf, frames, true, &blob);
                assert!(
                    buf.iter().all(|s| s.is_finite()),
                    "{algorithm:?} block {block}: non-finite output"
                );
            }
            assert!(shell.is_processing(), "{algorithm:?}");
            assert!(
                shell.engine.hall().is_engaged(),
                "{algorithm:?}: the custom reverb is engaged"
            );
        }
        // Slider drag on one type and a type switch while it sounds.
        let mut custom = ReverbConfig::for_algorithm(ReverbAlgorithm::Plate);
        custom.rt60_s = 2.1;
        custom.pre_delay_ms = 140.3;
        custom.damping_hz = 4_000.0;
        custom.hp_hz = 500.0;
        custom.lp_hz = 4_000.0;
        custom.stereo_width = 1.8;
        blob.params.mode_reverb = custom.to_mode_reverb(85);
        blob.generation = generation;
        generation += 1;
        for block in 0..12 {
            for f in 0..frames {
                let s = ((block * frames + f) as f32 * 0.05).sin() * 0.25;
                buf[f * 2] = s;
                buf[f * 2 + 1] = s;
            }
            shell.process_block(&mut buf, frames, true, &blob);
            assert!(buf.iter().all(|s| s.is_finite()));
        }
        // Turning the custom reverb off fades its tail and stops the stage within 0.32 s; the
        // output past 0.4 s is dry only and finite.
        blob.params.mode_reverb = ModeReverb::Off;
        blob.generation = generation;
        for block in 0..40 {
            for f in 0..frames {
                let s = ((block * frames + f) as f32 * 0.05).sin() * 0.25;
                buf[f * 2] = s;
                buf[f * 2 + 1] = s;
            }
            shell.process_block(&mut buf, frames, true, &blob);
            assert!(buf.iter().all(|s| s.is_finite()), "off block {block}");
        }
        assert!(
            !shell.engine.hall().is_active(),
            "the custom reverb's tail must be gone within 0.4 s"
        );
        // A tail-stop event through slot 3 while a custom type plays is accepted too.
        let cathedral = ReverbConfig::for_algorithm(ReverbAlgorithm::Cathedral);
        blob.params.mode_reverb = cathedral.to_mode_reverb(50);
        blob.generation += 1;
        for _ in 0..4 {
            buf.fill(0.1);
            assert!(shell.process_block(&mut buf, frames, true, &blob));
        }
        blob.events[crossfx_core::apo::APO_EVENT_REVERB_TAIL_STOPPED] = 7;
        let mut stopped = vec![0.0_f32; frames * 2];
        for _ in 0..40 {
            shell.process_block(&mut stopped, frames, true, &blob);
            assert!(
                stopped.iter().all(|s| s.is_finite()),
                "tail-stop blocks stay finite"
            );
        }
        assert_eq!(
            shell.last_events[crossfx_core::apo::APO_EVENT_REVERB_TAIL_STOPPED],
            7
        );
    }
}
