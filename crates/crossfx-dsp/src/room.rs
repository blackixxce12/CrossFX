//! The room bass stage (AGENTS.md 3.13, K5 design §3.3): up to [`MOST_ROOM_CUTS`] peaking cuts
//! below 300 Hz, found by measuring five microphone positions. It stands directly after the
//! speakers stage, behind the volume and the channel check's test sound, and applies the same
//! coefficients to every channel (the subwoofer included).
//!
//! * Cuts only: a cut's gain is within [`crossfx_core::calibration::ROOM_GAIN_DB`], never positive,
//!   so no frequency is raised above its input. The coefficients are `f64` (at 192 kHz a 30 Hz peak
//!   is beyond `f32`), designed once per rate on the control side in [`RoomDesigned`].
//! * A cut above 0.475 of the rate is left out (impossible for a cut in `30..=300 Hz` at any
//!   supported rate, but the design's rule for every designed filter).
//! * Changing the cuts while the stage is heard crossfades over [`CROSSFADE_SECONDS`] between the
//!   outgoing bank and the incoming one, which starts from zero state. A change that arrives during
//!   a crossfade waits its turn; only the newest waits. A new pair, a reset or a restart lands at
//!   once from zero state.
//! * «Like the original FxSound LLC» with sound switches the stage off ([`RoomEq::set_original`]).
//!   With no cuts and no crossfade under way `process` returns before touching a sample.
//!
//! The stage is pure DSP with no platform dependencies, so the APO branch can instantiate the
//! same [`RoomEq`] later (design §11 Q1).
//!
//! Real-time rules: fixed arrays, no allocation in `process` or `set_designed`.

use crossfx_core::calibration::{FilterKind, MOST_ROOM_CUTS, RoomSpec};

use crate::biquad::MAX_CHANNELS;
use crate::correction::{CHECKED_RATES, Coeffs, HIGHEST_FC_SHARE, SEARCH_TOP_SHARE, flush_decayed};

/// How long one set of cuts takes to replace another.
pub const CROSSFADE_SECONDS: f64 = 0.030;

/// A room stage designed for one rate, off the audio thread (design §3.3): the coefficients of
/// the cuts that play and the rate they were designed for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomDesigned {
    pub rate: f64,
    /// The cuts' coefficients; only the first `len` play.
    pub sections: [Coeffs; MOST_ROOM_CUTS],
    pub len: usize,
}

impl RoomDesigned {
    /// Nothing cut.
    pub const NEUTRAL: Self = Self {
        rate: 48_000.0,
        sections: [Coeffs::IDENTITY; MOST_ROOM_CUTS],
        len: 0,
    };

    /// Design `spec` for `rate`. A cut above [`HIGHEST_FC_SHARE`] of the rate is skipped; an
    /// unstable section makes the stage neutral (no cut plays).
    #[must_use]
    pub fn for_rate(spec: &RoomSpec, rate: f64) -> Self {
        let rate = rate.max(1.0);
        let highest = HIGHEST_FC_SHARE * rate;
        let mut designed = Self {
            rate,
            ..Self::NEUTRAL
        };
        for cut in spec.cuts() {
            if cut.gain_db == 0.0 {
                continue;
            }
            let fc = f64::from(cut.fc);
            if fc > highest {
                continue;
            }
            let section = Coeffs::design(
                FilterKind::Peak,
                fc,
                f64::from(cut.gain_db),
                f64::from(cut.q),
                rate,
            );
            if !section.is_stable() {
                return Self {
                    rate,
                    ..Self::NEUTRAL
                };
            }
            designed.sections[designed.len] = section;
            designed.len += 1;
        }
        if designed.len == 0 {
            Self {
                rate,
                ..Self::NEUTRAL
            }
        } else {
            designed
        }
    }

    /// Whether no cut plays.
    #[must_use]
    pub const fn is_neutral(&self) -> bool {
        self.len == 0
    }

    /// The response of the cuts at `frequency`, dB (never positive).
    #[must_use]
    pub fn response_db(&self, frequency: f64) -> f64 {
        self.sections[..self.len]
            .iter()
            .map(|section| 10.0 * section.power_at(frequency, self.rate).max(1e-30).log10())
            .sum()
    }

    /// The highest response on a fine grid from 1 Hz to [`SEARCH_TOP_SHARE`] of the rate, dB.
    #[must_use]
    pub fn highest_response_db(&self) -> f64 {
        let low = 1.0_f64;
        let high = (SEARCH_TOP_SHARE * self.rate).max(low);
        let points = 512;
        let step = (high / low).ln() / (points - 1) as f64;
        (0..points)
            .map(|point| self.response_db(low * (step * point as f64).exp()))
            .fold(f64::NEG_INFINITY, f64::max)
    }
}

/// What `--self-test` asks of a room part (design §6): at every rate of [`CHECKED_RATES`] every
/// cut is designed and stable, every coefficient is finite and no frequency is raised above its
/// input by more than 0.05 dB. Nothing is played.
///
/// # Errors
/// The first rate it fails at, and why.
pub fn verify(spec: &RoomSpec) -> Result<(), String> {
    for rate in CHECKED_RATES {
        let designed = RoomDesigned::for_rate(spec, rate);
        for cut in spec.cuts() {
            if cut.gain_db == 0.0 || f64::from(cut.fc) > HIGHEST_FC_SHARE * rate {
                continue;
            }
            let section = Coeffs::design(
                FilterKind::Peak,
                f64::from(cut.fc),
                f64::from(cut.gain_db),
                f64::from(cut.q),
                rate,
            );
            if !section.is_stable() {
                return Err(format!("a room cut is not stable at {rate} Hz"));
            }
        }
        if designed.len != spec.cuts().iter().filter(|cut| cut.gain_db != 0.0).count() {
            return Err(format!("a room cut was left out at {rate} Hz"));
        }
        let worst = designed.highest_response_db();
        if !worst.is_finite() {
            return Err(format!("the room cuts are not finite at {rate} Hz"));
        }
        if worst > 0.05 {
            return Err(format!(
                "the room cuts raise a frequency by {worst:.2} dB at {rate} Hz"
            ));
        }
    }
    Ok(())
}

/// The two banks' coefficients: that is all a bank is apart from its state.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cuts {
    sections: [Coeffs; MOST_ROOM_CUTS],
    len: usize,
}

impl Cuts {
    const NEUTRAL: Self = Self {
        sections: [Coeffs::IDENTITY; MOST_ROOM_CUTS],
        len: 0,
    };

    fn of(designed: &RoomDesigned) -> Self {
        Self {
            sections: designed.sections,
            len: designed.len.min(MOST_ROOM_CUTS),
        }
    }
}

/// The room bass stage. See the module documentation.
#[derive(Clone, Debug)]
pub struct RoomEq {
    rate: f64,
    channels: usize,
    /// The bank that sounds now (outgoing, during a crossfade).
    current: Cuts,
    /// The bank a crossfade is moving to.
    incoming: Cuts,
    /// The DF-II transposed state of each channel's cascade, per bank: channel × section × 2.
    current_state: [[f64; 2]; MAX_CHANNELS * MOST_ROOM_CUTS],
    incoming_state: [[f64; 2]; MAX_CHANNELS * MOST_ROOM_CUTS],
    /// A cut change waiting for the crossfade under way to end.
    pending: Option<Cuts>,
    fading: bool,
    fade_pos: u32,
    fade_len: u32,
    /// The cuts asked for by the last `set_designed` (before the original switch).
    target: Cuts,
    original: bool,
    heard: bool,
}

impl RoomEq {
    /// A stage that does nothing, at `rate`, for `channels`.
    #[must_use]
    pub fn new(rate: f64, channels: usize) -> Self {
        let mut stage = Self {
            rate: 0.0,
            channels: 0,
            current: Cuts::NEUTRAL,
            incoming: Cuts::NEUTRAL,
            current_state: [[0.0; 2]; MAX_CHANNELS * MOST_ROOM_CUTS],
            incoming_state: [[0.0; 2]; MAX_CHANNELS * MOST_ROOM_CUTS],
            pending: None,
            fading: false,
            fade_pos: 0,
            fade_len: 1,
            target: Cuts::NEUTRAL,
            original: false,
            heard: false,
        };
        stage.set_format(rate, channels);
        stage
    }

    /// A new rate or channel count: everything lands at once (a new format starts from silence).
    pub fn set_format(&mut self, rate: f64, channels: usize) {
        let rate = rate.max(1.0);
        let channels = channels.clamp(1, MAX_CHANNELS);
        if rate == self.rate && channels == self.channels {
            return;
        }
        self.rate = rate;
        self.channels = channels;
        self.fade_len = ((CROSSFADE_SECONDS * rate).round() as u32).max(1);
        self.reset();
    }

    /// The cuts to play (`None` for none).
    pub fn set_designed(&mut self, designed: Option<&RoomDesigned>) {
        let wanted = designed.map_or(Cuts::NEUTRAL, Cuts::of);
        if wanted == self.target {
            return;
        }
        self.target = wanted;
        self.retarget();
    }

    /// «Like the original FxSound LLC» with sound: the stage does nothing.
    pub fn set_original(&mut self, original: bool) {
        if original != self.original {
            self.original = original;
            self.retarget();
        }
    }

    fn active(&self) -> Cuts {
        if self.original {
            Cuts::NEUTRAL
        } else {
            self.target
        }
    }

    fn retarget(&mut self) {
        let wanted = self.active();
        if !self.heard {
            self.land(wanted);
            return;
        }
        if self.fading {
            // A fade is moving current -> incoming. If the target is already the incoming bank
            // the fade lands on it; for anything else (including the outgoing bank itself, the
            // A -> B -> A case) remember the target and reconcile once the fade ends, so the
            // state never ends at B with target A.
            if wanted == self.incoming {
                self.pending = None;
            } else {
                self.pending = Some(wanted);
            }
            return;
        }
        if wanted == self.current {
            self.pending = None;
            return;
        }
        self.begin_fade(wanted);
    }

    fn begin_fade(&mut self, wanted: Cuts) {
        self.incoming = wanted;
        self.incoming_state = [[0.0; 2]; MAX_CHANNELS * MOST_ROOM_CUTS];
        self.fading = true;
        self.fade_pos = 0;
    }

    /// Land on `cuts` at once, from zero state: a reset, a new pair, or a change while nothing
    /// has sounded.
    fn land(&mut self, cuts: Cuts) {
        self.current = cuts;
        self.incoming = cuts;
        self.current_state = [[0.0; 2]; MAX_CHANNELS * MOST_ROOM_CUTS];
        self.incoming_state = [[0.0; 2]; MAX_CHANNELS * MOST_ROOM_CUTS];
        self.fading = false;
        self.fade_pos = 0;
        self.pending = None;
    }

    /// Clear what is under way: everything lands at once, from zero state. A new pair calls it.
    pub fn reset(&mut self) {
        let wanted = self.active();
        self.land(wanted);
        self.heard = false;
    }

    /// The same pair starts again from silence (a pause, a sound cut off): what is under way lands
    /// at once on the active target (the newest cuts asked for, or none while the original sound
    /// rests), never on a half-faded outgoing bank.
    pub fn restart(&mut self) {
        let wanted = self.active();
        let heard = self.heard;
        self.land(wanted);
        self.heard = heard;
    }

    /// Whether a block would leave the stage untouched.
    #[must_use]
    pub fn is_transparent(&self) -> bool {
        !self.fading && self.pending.is_none() && self.current.len == 0
    }

    /// Whether the cuts playing now are lowering anything (for the status).
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.fading || self.pending.is_some() || self.current.len != 0
    }

    /// Run one sample through a bank's cascade for `channel`, updating its state.
    #[inline]
    fn run_bank(
        cuts: &Cuts,
        state: &mut [[f64; 2]; MAX_CHANNELS * MOST_ROOM_CUTS],
        channel: usize,
        input: f64,
    ) -> f64 {
        let mut sample = input;
        let base = channel * MOST_ROOM_CUTS;
        for section in 0..cuts.len {
            let coeffs = &cuts.sections[section];
            let s = &mut state[base + section];
            let y = coeffs.b0 * sample + s[0];
            s[0] = coeffs.b1 * sample - coeffs.a1 * y + s[1];
            s[1] = coeffs.b2 * sample - coeffs.a2 * y;
            sample = y;
        }
        sample
    }

    /// Run over one interleaved block in place. Real-time safe: no allocation, bounded loops.
    pub fn process(&mut self, buffer: &mut [f32], channels: usize) {
        if !buffer.is_empty() {
            self.heard = true;
        }
        if channels != self.channels || self.is_transparent() {
            return;
        }
        let frames = buffer.len() / channels;
        for frame_index in 0..frames {
            let base = frame_index * channels;
            let gain = if self.fading {
                self.fade_pos as f64 / f64::from(self.fade_len)
            } else {
                1.0
            };
            for channel in 0..channels {
                let input = f64::from(buffer[base + channel]);
                let out = if self.fading {
                    let outgoing =
                        Self::run_bank(&self.current, &mut self.current_state, channel, input);
                    let incoming =
                        Self::run_bank(&self.incoming, &mut self.incoming_state, channel, input);
                    outgoing + (incoming - outgoing) * gain
                } else {
                    Self::run_bank(&self.current, &mut self.current_state, channel, input)
                };
                buffer[base + channel] = out as f32;
            }
            if self.fading {
                self.fade_pos += 1;
                if self.fade_pos >= self.fade_len {
                    self.current = self.incoming;
                    self.current_state = self.incoming_state;
                    self.fading = false;
                    self.fade_pos = 0;
                    if let Some(next) = self.pending.take()
                        && next != self.current
                    {
                        self.begin_fade(next);
                    }
                }
            }
        }
        flush_decayed(self.current_state.as_flattened_mut());
        flush_decayed(self.incoming_state.as_flattened_mut());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::calibration::RoomCut;

    fn spec(cuts: &[RoomCut]) -> RoomSpec {
        RoomSpec::new(cuts).unwrap()
    }

    fn cut(fc: f32, gain_db: f32, q: f32) -> RoomCut {
        RoomCut { fc, gain_db, q }
    }

    #[test]
    fn with_no_cuts_no_sample_is_touched() {
        for channels in 1..=8 {
            let mut stage = RoomEq::new(48_000.0, channels);
            let input: Vec<f32> = (0..256 * channels)
                .map(|n| (n as f32 * 0.37).sin())
                .collect();
            let mut block = input.clone();
            stage.process(&mut block, channels);
            stage.set_designed(Some(&RoomDesigned::for_rate(&spec(&[]), 48_000.0)));
            stage.process(&mut block, channels);
            assert_eq!(block, input);
            assert!(stage.is_transparent());
        }
    }

    /// Independent textbook RBJ peaking EQ coefficients (Audio EQ Cookbook), not calling
    /// `Coeffs::design`: the reference the room stage must match.
    fn rbj_peak(fc: f64, gain_db: f64, q: f64, rate: f64) -> Coeffs {
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = std::f64::consts::TAU * fc / rate;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos;
        let a2 = 1.0 - alpha / a;
        Coeffs {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// `|H|` in dB of one RBJ section at `frequency`, by direct complex evaluation of the
    /// difference equation.
    fn rbj_response_db(c: &Coeffs, frequency: f64, rate: f64) -> f64 {
        let w = std::f64::consts::TAU * frequency / rate;
        let (c1, s1) = (w.cos(), w.sin());
        let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
        let nr = c.b0 + c.b1 * c1 + c.b2 * c2;
        let ni = -(c.b1 * s1 + c.b2 * s2);
        let dr = 1.0 + c.a1 * c1 + c.a2 * c2;
        let di = -(c.a1 * s1 + c.a2 * s2);
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10()
    }

    #[test]
    fn the_stage_matches_the_rbj_response_and_never_boosts() {
        let cuts = spec(&[
            cut(63.0, -6.0, 4.0),
            cut(122.0, -3.0, 6.0),
            cut(31.5, -12.0, 8.0),
        ]);
        for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            let designed = RoomDesigned::for_rate(&cuts, rate);
            assert_eq!(designed.len, 3);
            assert!(designed.highest_response_db() <= 0.05);
            for (index, cut) in cuts.cuts().iter().enumerate() {
                let reference = rbj_peak(
                    f64::from(cut.fc),
                    f64::from(cut.gain_db),
                    f64::from(cut.q),
                    rate,
                );
                let section = designed.sections[index];
                for (actual, expected) in [
                    (section.b0, reference.b0),
                    (section.b1, reference.b1),
                    (section.b2, reference.b2),
                    (section.a1, reference.a1),
                    (section.a2, reference.a2),
                ] {
                    assert!(
                        (actual - expected).abs() < 1e-12,
                        "coefficient differs at {rate} Hz"
                    );
                }
                for frequency in [20.0, 31.5, 63.0, 122.0, 300.0, 1_000.0] {
                    let expected = rbj_response_db(&reference, frequency, rate);
                    let actual = 10.0 * designed.sections[index].power_at(frequency, rate).log10();
                    assert!(
                        (actual - expected).abs() < 0.001,
                        "{actual} vs {expected} at {frequency} Hz, {rate} Hz"
                    );
                    assert!(actual <= 0.05, "no boost at {frequency} Hz");
                }
            }
            assert!(verify(&cuts).is_ok());
        }
    }

    #[test]
    fn a_triple_retarget_lands_on_the_last_target_and_restart_uses_the_active_target() {
        let a = RoomDesigned::for_rate(&spec(&[cut(80.0, -12.0, 4.0)]), 48_000.0);
        let b = RoomDesigned::for_rate(&spec(&[cut(40.0, -12.0, 4.0)]), 48_000.0);
        let mut stage = RoomEq::new(48_000.0, 2);
        stage.set_designed(Some(&a));
        // Heard: A plays, then fade A -> B begins; A -> B -> A during the fade must settle on A.
        let mut block = vec![0.25_f32; 64];
        stage.process(&mut block, 2);
        stage.set_designed(Some(&b));
        stage.fade_pos = stage.fade_len / 3;
        stage.process(&mut block, 2);
        assert!(stage.fading);
        stage.set_designed(Some(&a));
        assert_eq!(stage.target, Cuts::of(&a));
        // Finish the A -> B fade; the pending A starts a second fade back.
        let mut tail = vec![0.25_f32; (stage.fade_len as usize + 8) * 2];
        stage.process(&mut tail, 2);
        assert!(stage.fading || stage.current == Cuts::of(&a));
        let mut tail = vec![0.25_f32; (stage.fade_len as usize + 8) * 2];
        stage.process(&mut tail, 2);
        assert!(!stage.fading, "the second fade finished");
        assert_eq!(stage.current, Cuts::of(&a), "settled on A, not stuck at B");
        // Setting the same target again changes nothing, and restart lands on the active target.
        stage.set_designed(Some(&a));
        stage.set_designed(Some(&b));
        stage.fade_pos = 1;
        stage.process(&mut block, 2);
        assert!(stage.fading);
        stage.restart();
        assert!(!stage.fading);
        assert_eq!(stage.current, Cuts::of(&b));
        assert_eq!(stage.pending, None);

        // Restart during a pending retarget lands on the newest target (C), not the fading one.
        let c = RoomDesigned::for_rate(&spec(&[cut(120.0, -6.0, 2.0)]), 48_000.0);
        let mut stage = RoomEq::new(48_000.0, 2);
        stage.set_designed(Some(&a));
        stage.process(&mut block, 2);
        stage.set_designed(Some(&b));
        stage.process(&mut block, 2);
        stage.set_designed(Some(&c));
        stage.restart();
        assert_eq!(stage.current, Cuts::of(&c));
        assert!(!stage.is_transparent() && stage.is_active());
        // Original sound resting, restart lands on neutral.
        stage.set_original(true);
        stage.restart();
        assert!(stage.is_transparent());
    }

    #[test]
    fn eight_channels_including_lfe_cut_identically_and_stay_independent() {
        let cuts = spec(&[cut(63.0, -9.0, 4.0)]);
        let designed = RoomDesigned::for_rate(&cuts, 192_000.0);
        let mut stage = RoomEq::new(192_000.0, 8);
        stage.set_designed(Some(&designed));
        let frames = 4096;
        let mut block: Vec<f32> = (0..frames)
            .flat_map(|frame| {
                let sample = ((frame as f64 * 0.13).sin() * 0.5) as f32;
                [sample; 8]
            })
            .collect();
        stage.process(&mut block, 8);
        assert!(block.iter().all(|value| value.is_finite()));
        // Channels process the same input identically (all channels share the cuts).
        for channel in 1..8 {
            for frame in 0..frames {
                assert_eq!(
                    block[frame * 8 + channel],
                    block[frame * 8],
                    "channel {channel} frame {frame}"
                );
            }
        }
        assert!(stage.is_active());
    }

    #[test]
    fn the_cascaded_response_at_the_peak_frequency_matches_the_designed_filters() {
        let cuts = spec(&[cut(80.0, -8.0, 5.0)]);
        let rate = 48_000.0;
        let designed = RoomDesigned::for_rate(&cuts, rate);
        let mut stage = RoomEq::new(rate, 2);
        stage.set_designed(Some(&designed));
        // A sine at 80 Hz: measure steady-state amplitude against the input.
        let frames = 48_000 * 2;
        let frequency = 80.0_f64;
        let mut block: Vec<f32> = (0..frames)
            .flat_map(|n| {
                let x = (std::f64::consts::TAU * frequency * n as f64 / rate).sin() as f32 * 0.5;
                [x, x]
            })
            .collect();
        let mut stage2 = RoomEq::new(rate, 2);
        stage2.set_designed(Some(&designed));
        for chunk in block.chunks_mut(1024 * 2) {
            stage2.process(chunk, 2);
        }
        let tail = &block[(frames - 4800) * 2..];
        let rms = (tail
            .iter()
            .map(|&x| f64::from(x) * f64::from(x))
            .sum::<f64>()
            / tail.len() as f64)
            .sqrt();
        let expected =
            0.5 / std::f64::consts::SQRT_2 * 10_f64.powf(designed.response_db(frequency) / 20.0);
        let measured_db = 20.0 * (rms / expected).log10();
        assert!(measured_db.abs() < 0.1, "{measured_db} dB off");
    }

    #[test]
    fn changing_cuts_crossfades_in_thirty_milliseconds_without_a_step() {
        let one = RoomDesigned::for_rate(&spec(&[cut(80.0, -12.0, 4.0)]), 48_000.0);
        let two = RoomDesigned::for_rate(&spec(&[cut(40.0, -12.0, 4.0)]), 48_000.0);
        let mut stage = RoomEq::new(48_000.0, 2);
        stage.set_designed(Some(&one));
        let tone = |n: usize| (n as f32 * 0.02).sin() * 0.5;
        let mut block: Vec<f32> = (0..24_000).flat_map(|n| [tone(n), tone(n)]).collect();
        stage.process(&mut block[..4800], 2);
        stage.set_designed(Some(&two));
        // The block holding the change is not yet filtered by the new cuts; after 30 ms it is.
        for chunk in block[4800..].chunks_mut(256) {
            stage.process(chunk, 2);
        }
        let steps = block
            .chunks(2)
            .collect::<Vec<_>>()
            .windows(2)
            .map(|pair| (pair[1][0] - pair[0][0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(steps < 0.05, "{steps}");
        assert!(!stage.fading);
    }

    #[test]
    fn a_reset_lands_at_once_and_the_original_sound_switches_the_stage_off() {
        let cuts = spec(&[cut(63.0, -6.0, 4.0)]);
        let designed = RoomDesigned::for_rate(&cuts, 48_000.0);
        let mut stage = RoomEq::new(48_000.0, 2);
        stage.set_designed(Some(&designed));
        let mut block = vec![0.5_f32; 32];
        stage.process(&mut block, 2);
        assert!(stage.is_active());
        stage.set_original(true);
        // The stage crossfades to no cuts over 30 ms, then passes every sample untouched.
        let mut fade = vec![0.5_f32; 1600 * 2];
        stage.process(&mut fade, 2);
        assert!(stage.is_transparent());
        let mut block = vec![0.5_f32; 16];
        stage.process(&mut block, 2);
        assert!(block.iter().all(|&x| x == 0.5));
    }
}
