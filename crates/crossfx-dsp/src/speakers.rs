//! The speakers (AGENTS.md 3.13, design §3.3): the front pair swapped, a channel's polarity
//! inverted, a channel turned down. The last stage of the output lane, behind the volume and the
//! test sound: surround and ambience mix the sides, so an inverted side in front of them would leak
//! into the other speaker.
//!
//! * Levels are cuts only, by position ([`Position::level_range`]). A level glides there over
//!   [`GLIDE_SECONDS`]; outside the calibration window one that rises does so at most
//!   [`RISE_DB_PER_SECOND`], so taking a cut away never makes a speaker suddenly louder.
//! * The swap and the polarity change in a dip ([`crate::smooth::Dip`]): the sound fades out over
//!   10 ms, the change is made in silence, and it fades back in.
//! * The delays (K3, design §3.2): one delay line per channel of [`MAX_DELAY_FRAMES`] frames,
//!   allocated once at construction. The lane hands frame counts keyed by position, already
//!   normalised to the earliest channel (max − min is what it adds to what is heard). A delayed
//!   sample is an exact copy, never interpolated; a channel at 0 frames is passed through bit for
//!   bit. Changing the delays while heard uses the same dip: the ring is cleared while the sound
//!   is out, the dip holds the silence for the longest delay before fading back in, and from then
//!   on what is heard is the delayed sound. A new pair or a restart lands the delays at once from
//!   zero state.
//! * Channels are found by position, never by index ([`Speakers::set_positions`]). A position
//!   the layout lacks is ignored; a channel whose position has no entry plays at 0 dB.
//!
//! The power switch does not touch this stage: it describes the speakers on the desk, not an
//! effect. «Like the original FxSound LLC» with sound switches it off. With nothing to do it
//! returns before touching a sample.
//!
//! Real-time rules: fixed arrays, no allocation in `process`, `set_spec`, `set_delays` or
//! `set_positions`.

use crossfx_core::calibration::{POSITIONS, Position, SpeakerSpec};

use crate::biquad::MAX_CHANNELS;
use crate::smooth::{Dip, dip_frames};

/// How long a level takes to reach a new value.
pub const GLIDE_SECONDS: f64 = 0.020;
/// How fast a level may rise outside the calibration window.
pub const RISE_DB_PER_SECOND: f64 = 3.0;
/// The most frames one channel's delay line holds (8 × 4096 × f32 = 128 KiB, allocated once).
pub const MAX_DELAY_FRAMES: usize = 4096;
/// The longest manual delay, ms (K3): 20 ms is 960 frames at 48 kHz, 3,840 at 192 kHz.
pub const MAX_DELAY_MS: f64 = 20.0;

/// The swap and the polarity of each channel: what changes in a dip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Wiring {
    /// The channels the front pair is at, swapped.
    swap: Option<(usize, usize)>,
    invert: [bool; MAX_CHANNELS],
}

impl Wiring {
    const STRAIGHT: Self = Self {
        swap: None,
        invert: [false; MAX_CHANNELS],
    };
}

/// What changes in the dip: the wiring. (The delays are handled with it, so both switch in the
/// same silence.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    wiring: Wiring,
    delays: [u32; MAX_CHANNELS],
}

/// The speakers stage. See the module documentation.
#[derive(Clone, Debug)]
pub struct Speakers {
    rate: f64,
    channels: usize,
    positions: [Option<Position>; MAX_CHANNELS],
    spec: Option<SpeakerSpec>,
    preview: bool,
    original: bool,
    /// Each channel's gain now, its target and how far it moves per frame while it falls (or
    /// rises in the window).
    gains: [f64; MAX_CHANNELS],
    targets: [f64; MAX_CHANNELS],
    steps: [f64; MAX_CHANNELS],
    rise: f64,
    glide_frames: f64,
    wiring: Wiring,
    /// A wiring waiting for the dip to close.
    pending: Option<Pending>,
    dip: Dip,
    heard: bool,
    /// The delay asked for each position, in frames, already normalised by the lane.
    delay_positions: [u32; POSITIONS],
    /// Each channel's delay now, in frames.
    delays: [u32; MAX_CHANNELS],
    /// One ring per channel: [`MAX_DELAY_FRAMES`] frames each, allocated once at construction.
    buffers: Vec<f32>,
    /// The ring cursor, shared by every channel (0..[`MAX_DELAY_FRAMES`]).
    write_pos: usize,
}

/// Whether a delay ring can be used: the allocation succeeded.
fn rings_ready(buffers: &[f32]) -> bool {
    buffers.len() >= MAX_DELAY_FRAMES * MAX_CHANNELS
}

impl Speakers {
    /// A stage that does nothing, at `rate`, for `channels` in PipeWire's default positions.
    #[must_use]
    pub fn new(rate: f64, channels: usize) -> Self {
        let mut buffers = Vec::new();
        if buffers
            .try_reserve_exact(MAX_DELAY_FRAMES * MAX_CHANNELS)
            .is_ok()
        {
            buffers.resize(MAX_DELAY_FRAMES * MAX_CHANNELS, 0.0);
        }
        let mut stage = Self {
            rate: 0.0,
            channels: 0,
            positions: [None; MAX_CHANNELS],
            spec: None,
            preview: false,
            original: false,
            gains: [1.0; MAX_CHANNELS],
            targets: [1.0; MAX_CHANNELS],
            steps: [0.0; MAX_CHANNELS],
            rise: 1.0,
            glide_frames: 1.0,
            wiring: Wiring::STRAIGHT,
            pending: None,
            dip: Dip::new(1),
            heard: false,
            delay_positions: [0; POSITIONS],
            delays: [0; MAX_CHANNELS],
            buffers,
            write_pos: 0,
        };
        stage.set_format(rate, channels);
        stage
    }

    /// A new rate or channel count: positions fall back to the default layout until named, and
    /// everything lands at once (a new format starts from silence).
    pub fn set_format(&mut self, rate: f64, channels: usize) {
        let rate = rate.max(1.0);
        let channels = channels.clamp(1, MAX_CHANNELS);
        if rate == self.rate && channels == self.channels {
            return;
        }
        self.rate = rate;
        self.channels = channels;
        self.rise = 10_f64.powf(RISE_DB_PER_SECOND / 20.0 / rate);
        self.glide_frames = (GLIDE_SECONDS * rate).round().max(1.0);
        self.dip = Dip::new(dip_frames(rate as f32));
        self.positions = default_positions(channels);
        self.reset();
    }

    /// The position of every channel, in the device's order. `None` for one that is not a
    /// [`Position`] ("Channel 3"): it gets no entry and plays at 0 dB.
    pub fn set_positions(&mut self, positions: &[Option<Position>]) {
        let mut named = [None; MAX_CHANNELS];
        for (slot, position) in named.iter_mut().zip(positions) {
            *slot = *position;
        }
        if named != self.positions {
            self.positions = named;
            self.retarget();
        }
    }

    /// What to play (`None` for nothing), and whether the calibration window previews it.
    pub fn set_spec(&mut self, spec: Option<&SpeakerSpec>, preview: bool) {
        if spec.copied() == self.spec && preview == self.preview {
            return;
        }
        self.spec = spec.copied();
        self.preview = preview;
        self.retarget();
    }

    /// The delays to play, in frames by position, already normalised by the lane (`None` for
    /// none). A position the layout lacks is ignored.
    pub fn set_delays(&mut self, delays: Option<&[u32; POSITIONS]>) {
        let wanted = delays.copied().unwrap_or([0; POSITIONS]);
        if wanted == self.delay_positions {
            return;
        }
        self.delay_positions = wanted;
        self.retarget();
    }

    /// The most frames a delay may hold at this stage's rate: `min(4096, round(20 ms × rate))`.
    #[must_use]
    pub fn max_delay_frames(&self) -> u32 {
        ((MAX_DELAY_MS / 1000.0 * self.rate).round() as usize)
            .min(MAX_DELAY_FRAMES)
            .min(u32::MAX as usize) as u32
    }

    /// The longest delay any channel is set to play now, frames.
    fn max_active_delay(&self) -> u32 {
        self.delays[..self.channels]
            .iter()
            .copied()
            .max()
            .unwrap_or(0)
    }

    /// Zero every delay ring and start it afresh.
    fn clear_delays(&mut self) {
        self.buffers.fill(0.0);
        self.write_pos = 0;
    }

    /// Each channel's delay now, in frames, for the tests and the status.
    #[must_use]
    pub fn delays(&self) -> &[u32] {
        &self.delays[..self.channels]
    }

    /// «Like the original FxSound LLC» with sound: the stage does nothing.
    pub fn set_original(&mut self, original: bool) {
        if original != self.original {
            self.original = original;
            self.retarget();
        }
    }

    /// Clear what is under way: every level and the wiring land at once. A new pair calls it.
    pub fn reset(&mut self) {
        self.retarget();
        self.gains = self.targets;
        self.steps = [0.0; MAX_CHANNELS];
        if let Some(pending) = self.pending.take() {
            self.wiring = pending.wiring;
            self.delays = pending.delays;
        }
        self.clear_delays();
        self.dip.settle();
        self.heard = false;
    }

    /// The same pair starts again from silence (a pause, a sound cut off, a port that changed under
    /// it): what is under way lands at once, as [`Self::reset`] does, but a level that rises keeps
    /// its pace of 3 dB a second. A cut taken away just before a pause does not come back at full
    /// level with the next sound; outside the calibration window it never rises faster than that.
    pub fn restart(&mut self) {
        let (gains, heard) = (self.gains, self.heard);
        self.reset();
        self.heard = heard;
        if self.preview {
            return;
        }
        for (gain, (&was, &target)) in self.gains[..self.channels]
            .iter_mut()
            .zip(gains.iter().zip(&self.targets))
        {
            if was < target {
                *gain = was;
            }
        }
    }

    /// Whether a block would leave the stage untouched.
    #[must_use]
    pub fn is_transparent(&self) -> bool {
        self.wiring == Wiring::STRAIGHT
            && self.pending.is_none()
            && self.dip.is_open()
            && self.delays[..self.channels].iter().all(|&delay| delay == 0)
            && self.gains[..self.channels].iter().all(|&gain| gain == 1.0)
            && self.targets[..self.channels]
                .iter()
                .all(|&gain| gain == 1.0)
    }

    /// The gain of each channel now, linear, for the tests and the status.
    #[must_use]
    pub fn gains(&self) -> &[f64] {
        &self.gains[..self.channels]
    }

    fn active(&self) -> Option<&SpeakerSpec> {
        self.spec.as_ref().filter(|_| !self.original)
    }

    fn retarget(&mut self) {
        let spec = self.active().copied().unwrap_or(SpeakerSpec::NEUTRAL);
        let mut wiring = Wiring::STRAIGHT;
        for channel in 0..self.channels {
            let (target, invert) = self.positions[channel].map_or((1.0, false), |position| {
                let range = position.level_range();
                let level = spec.levels_db[position.index()].clamp(*range.start(), *range.end());
                (
                    10_f64.powf(f64::from(level) / 20.0),
                    spec.invert[position.index()],
                )
            });
            self.targets[channel] = target;
            wiring.invert[channel] = invert;
            let distance = self.gains[channel] - target;
            self.steps[channel] = distance.abs() / self.glide_frames;
        }
        if spec.swap_front {
            wiring.swap = self.front_pair();
        }
        let mut delays = [0_u32; MAX_CHANNELS];
        let ready = rings_ready(&self.buffers);
        let limit = self.max_delay_frames();
        for (channel, slot) in delays.iter_mut().enumerate().take(self.channels) {
            // The original's sound has no delays either: they come apart from the spec.
            *slot = if ready && !self.original {
                self.positions[channel].map_or(0, |position| {
                    self.delay_positions[position.index()].min(limit)
                })
            } else {
                0
            };
        }
        if !self.heard {
            self.gains = self.targets;
            self.wiring = wiring;
            if delays != self.delays {
                self.delays = delays;
                self.clear_delays();
            }
            self.pending = None;
            return;
        }
        if wiring != self.wiring || delays != self.delays || self.pending.is_some() {
            if wiring == self.wiring && delays == self.delays {
                self.pending = None;
                self.dip.open(0);
            } else {
                self.pending = Some(Pending { wiring, delays });
                self.dip.close();
            }
        }
    }

    fn front_pair(&self) -> Option<(usize, usize)> {
        let at = |wanted: Position| {
            self.positions[..self.channels]
                .iter()
                .position(|position| *position == Some(wanted))
        };
        Some((at(Position::FrontLeft)?, at(Position::FrontRight)?))
    }

    /// Run over one interleaved block in place.
    pub fn process(&mut self, buffer: &mut [f32], channels: usize) {
        if !buffer.is_empty() {
            self.heard = true;
        }
        if channels != self.channels || self.is_transparent() {
            return;
        }
        for frame in buffer.chunks_exact_mut(channels) {
            if let Some((left, right)) = self.wiring.swap {
                frame.swap(left, right);
            }
            let delays_active = self.delays[..channels].iter().any(|&delay| delay > 0);
            for (channel, sample) in frame.iter_mut().enumerate() {
                let gain = self.advance(channel);
                let sign = if self.wiring.invert[channel] {
                    -1.0
                } else {
                    1.0
                };
                let value = (f64::from(*sample) * gain * sign) as f32;
                *sample = if delays_active {
                    let delay = (self.delays[channel] as usize).min(MAX_DELAY_FRAMES);
                    let delayed = if delay > 0 {
                        let read =
                            (self.write_pos + MAX_DELAY_FRAMES - delay) & (MAX_DELAY_FRAMES - 1);
                        self.buffers[channel * MAX_DELAY_FRAMES + read]
                    } else {
                        value
                    };
                    self.buffers[channel * MAX_DELAY_FRAMES + self.write_pos] = value;
                    delayed
                } else {
                    value
                };
            }
            if delays_active {
                self.write_pos = (self.write_pos + 1) & (MAX_DELAY_FRAMES - 1);
            }
            if self.pending.is_some() || !self.dip.is_open() {
                self.dip.process(frame, channels);
                if self.dip.is_closed()
                    && let Some(pending) = self.pending.take()
                {
                    let delays_changed = pending.delays != self.delays;
                    self.wiring = pending.wiring;
                    self.delays = pending.delays;
                    if delays_changed {
                        self.clear_delays();
                        let hold = self.max_active_delay();
                        self.dip.open(hold);
                    } else {
                        self.dip.open(0);
                    }
                }
            }
        }
    }

    #[inline]
    fn advance(&mut self, channel: usize) -> f64 {
        let (gain, target) = (self.gains[channel], self.targets[channel]);
        if gain != target {
            self.gains[channel] = if gain > target {
                (gain - self.steps[channel]).max(target)
            } else if self.preview {
                (gain + self.steps[channel]).min(target)
            } else {
                (gain * self.rise).min(target)
            };
        }
        self.gains[channel]
    }
}

/// PipeWire's default positions for a channel count, as `ChannelMap::default_for` lays them out.
#[must_use]
pub fn default_positions(channels: usize) -> [Option<Position>; MAX_CHANNELS] {
    use Position::{
        FrontCentre as FC, FrontLeft as FL, FrontRight as FR, Lfe as LFE, Mono, RearCentre as RC,
        RearLeft as RL, RearRight as RR, SideLeft as SL, SideRight as SR,
    };
    let layout: &[Position] = match channels {
        0 | 1 => &[Mono],
        2 => &[FL, FR],
        3 => &[FL, FR, LFE],
        4 => &[FL, FR, RL, RR],
        5 => &[FL, FR, FC, RL, RR],
        6 => &[FL, FR, FC, LFE, RL, RR],
        7 => &[FL, FR, FC, LFE, RC, SL, SR],
        _ => &[FL, FR, FC, LFE, RL, RR, SL, SR],
    };
    let mut positions = [None; MAX_CHANNELS];
    for (slot, position) in positions.iter_mut().zip(layout) {
        *slot = Some(*position);
    }
    positions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(edit: impl FnOnce(&mut SpeakerSpec)) -> SpeakerSpec {
        let mut spec = SpeakerSpec::NEUTRAL;
        edit(&mut spec);
        spec
    }

    fn run(stage: &mut Speakers, frames: usize, channels: usize, value: f32) -> Vec<f32> {
        let mut block = vec![value; frames * channels];
        for chunk in block.chunks_mut(128 * channels) {
            stage.process(chunk, channels);
        }
        block
    }

    #[test]
    fn with_nothing_to_do_no_sample_is_touched() {
        for channels in 1..=8 {
            let mut stage = Speakers::new(48_000.0, channels);
            let input: Vec<f32> = (0..256 * channels)
                .map(|n| (n as f32 * 0.37).sin())
                .collect();
            let mut block = input.clone();
            stage.process(&mut block, channels);
            stage.set_spec(Some(&SpeakerSpec::NEUTRAL), false);
            stage.set_spec(None, false);
            stage.process(&mut block, channels);
            assert_eq!(block, input);
        }
    }

    #[test]
    fn a_level_is_found_by_position_not_by_index() {
        let mut stage = Speakers::new(48_000.0, 4);
        // A device that orders its channels FR, FL, RR, RL.
        stage.set_positions(&[
            Some(Position::FrontRight),
            Some(Position::FrontLeft),
            Some(Position::RearRight),
            Some(Position::RearLeft),
        ]);
        stage.set_spec(
            Some(&spec(|spec| {
                spec.levels_db[Position::FrontLeft.index()] = -6.0
            })),
            false,
        );
        let block = run(&mut stage, 16, 4, 1.0);
        assert!((block[1] - 0.501).abs() < 0.001, "{}", block[1]);
        assert_eq!(block[0], 1.0);
        assert_eq!(block[2], 1.0);
    }

    #[test]
    fn a_cut_taken_away_rises_at_most_three_db_a_second_but_glides_in_the_window() {
        let mut stage = Speakers::new(48_000.0, 2);
        let cut = spec(|spec| spec.levels_db[Position::FrontLeft.index()] = -6.0);
        stage.set_spec(Some(&cut), false);
        run(&mut stage, 480, 2, 1.0);
        stage.set_spec(None, false);
        let block = run(&mut stage, 48_000, 2, 1.0);
        let after_one_second = 20.0 * f64::from(block[2 * 47_999]).log10();
        assert!((after_one_second + 3.0).abs() < 0.01, "{after_one_second}");
        for frame in block.chunks(2).collect::<Vec<_>>().windows(2) {
            assert!(frame[1][0] >= frame[0][0]);
        }
        // In the window it glides back in 20 ms.
        let mut stage = Speakers::new(48_000.0, 2);
        stage.set_spec(Some(&cut), true);
        run(&mut stage, 480, 2, 1.0);
        stage.set_spec(None, true);
        let block = run(&mut stage, 960, 2, 1.0);
        assert_eq!(block[2 * 959], 1.0);
        assert!(block[0] < 0.6);
    }

    #[test]
    fn a_restart_keeps_a_rising_level_on_its_way_and_lands_the_rest() {
        let mut stage = Speakers::new(48_000.0, 2);
        let cut = spec(|spec| {
            spec.levels_db[Position::FrontLeft.index()] = -6.0;
            spec.swap_front = true;
        });
        stage.set_spec(Some(&cut), false);
        run(&mut stage, 480, 2, 1.0);
        // Taken away, the left speaker on its way up; then a pause, and the pair starts again.
        stage.set_spec(None, false);
        run(&mut stage, 4_800, 2, 1.0);
        let before = stage.gains()[0];
        assert!(before < 0.6, "{before}");
        stage.restart();
        assert!(
            (stage.gains()[0] - before).abs() < 1e-12,
            "the rising level is where it was: {}",
            stage.gains()[0]
        );
        let block = run(&mut stage, 48_000, 2, 1.0);
        let gained = 20.0 * (f64::from(block[2 * 47_999]) / before).log10();
        assert!((gained - 3.0).abs() < 0.01, "3 dB in a second: {gained}");
        assert_eq!(stage.gains()[1], 1.0, "the right speaker was never cut");

        // A level that falls lands at once, and so does all of it in the calibration window.
        let mut stage = Speakers::new(48_000.0, 2);
        run(&mut stage, 480, 2, 1.0);
        stage.set_spec(Some(&cut), false);
        stage.restart();
        assert!((stage.gains()[0] - 0.501).abs() < 0.001);
        let mut stage = Speakers::new(48_000.0, 2);
        stage.set_spec(Some(&cut), true);
        run(&mut stage, 480, 2, 1.0);
        stage.set_spec(None, true);
        stage.restart();
        assert_eq!(stage.gains()[0], 1.0);
    }

    #[test]
    fn a_cut_glides_down_in_twenty_milliseconds() {
        let mut stage = Speakers::new(48_000.0, 2);
        run(&mut stage, 128, 2, 1.0);
        stage.set_spec(
            Some(&spec(|spec| {
                spec.levels_db[Position::FrontRight.index()] = -6.0
            })),
            false,
        );
        let block = run(&mut stage, 960, 2, 1.0);
        assert!(block[1] > 0.99);
        assert!((block[2 * 959 + 1] - 0.501).abs() < 0.001);
    }

    #[test]
    fn the_swap_and_the_polarity_change_in_silence_and_never_step() {
        let mut stage = Speakers::new(48_000.0, 2);
        let tone = |n: usize| (n as f32 * 0.01).sin() * 0.5;
        let mut block: Vec<f32> = (0..9600).flat_map(|n| [tone(n), -0.25 * tone(n)]).collect();
        stage.process(&mut block[..256], 2);
        stage.set_spec(
            Some(&spec(|spec| {
                spec.swap_front = true;
                spec.invert[Position::FrontRight.index()] = true;
            })),
            false,
        );
        for chunk in block[256..].chunks_mut(256) {
            stage.process(chunk, 2);
        }
        let steps = block
            .chunks(2)
            .collect::<Vec<_>>()
            .windows(2)
            .map(|pair| {
                (pair[1][0] - pair[0][0])
                    .abs()
                    .max((pair[1][1] - pair[0][1]).abs())
            })
            .fold(0.0_f32, f32::max);
        assert!(steps < 0.02, "{steps}");
        // At the end: the left speaker plays what came for the right one, the right one the left
        // one's inverted.
        let n = 9599;
        assert!((block[2 * n] + 0.25 * tone(n)).abs() < 1e-6);
        assert!((block[2 * n + 1] + tone(n)).abs() < 1e-6);
    }

    #[test]
    fn the_original_sound_switches_the_stage_off() {
        let mut stage = Speakers::new(48_000.0, 2);
        stage.set_spec(Some(&spec(|spec| spec.swap_front = true)), false);
        stage.set_original(true);
        let block = run(&mut stage, 16, 2, 0.5);
        assert!(block.iter().all(|&x| x == 0.5));
        assert!(stage.is_transparent());

        // The delays are given apart from the spec, and rest with it, whichever comes first.
        let mut delays = [0_u32; POSITIONS];
        delays[Position::FrontRight.index()] = 48;
        for original_first in [true, false] {
            let mut stage = Speakers::new(48_000.0, 2);
            if original_first {
                stage.set_original(true);
                stage.set_delays(Some(&delays));
            } else {
                stage.set_delays(Some(&delays));
                stage.set_original(true);
            }
            assert_eq!(stage.delays(), &[0, 0]);
            assert!(stage.is_transparent());
            stage.set_original(false);
            assert_eq!(
                stage.delays(),
                &[0, 48],
                "they come back with CrossFX's sound"
            );
        }
    }

    #[test]
    fn a_delay_passes_an_exact_copy_and_zero_frames_is_bit_exact() {
        for rate in [44_100.0_f64, 48_000.0, 96_000.0, 192_000.0] {
            let frames = (rate * 0.05) as usize;
            let delay = (rate * 0.001).round() as u32; // 1 ms
            let mut delays = [0_u32; POSITIONS];
            delays[Position::FrontRight.index()] = delay;
            let mut stage = Speakers::new(rate, 2);
            stage.set_positions(&[Some(Position::FrontLeft), Some(Position::FrontRight)]);
            stage.set_delays(Some(&delays));
            assert_eq!(stage.delays(), &[0, delay]);
            let input: Vec<f32> = (0..frames * 2)
                .map(|n| ((n as f64 * 0.21).sin() * 0.4) as f32)
                .collect();
            let mut block = input.clone();
            stage.process(&mut block, 2);
            let d = delay as usize;
            for frame in 0..frames {
                assert_eq!(block[frame * 2], input[frame * 2], "left at {frame}");
                let delayed = if frame >= d {
                    input[(frame - d) * 2 + 1]
                } else {
                    0.0
                };
                assert_eq!(block[frame * 2 + 1], delayed, "right at {frame}");
            }
            // Frames within the 20 ms limit fit the fixed 4096-frame rings.
            assert!(stage.max_delay_frames() <= MAX_DELAY_FRAMES as u32);
            let max = Speakers::new(rate, 2).max_delay_frames();
            assert_eq!(max, (0.020 * rate).round().min(4096.0) as u32);
        }
        assert_eq!(Speakers::new(48_000.0, 2).max_delay_frames(), 960);
        assert_eq!(Speakers::new(192_000.0, 2).max_delay_frames(), 3_840);
    }

    #[test]
    fn delays_are_clamped_to_the_ring_and_settled_instantly_with_no_sound() {
        let mut delays = [0_u32; POSITIONS];
        delays[Position::FrontLeft.index()] = 999_999;
        let mut stage = Speakers::new(48_000.0, 2);
        stage.set_delays(Some(&delays));
        assert_eq!(stage.delays(), &[960, 0]);
        // Before anything sounded, the delay lands at once and is not transparent.
        assert_eq!(stage.delays(), &[960, 0]);
        let first = run(&mut stage, 16, 2, 0.5);
        assert!(
            first
                .chunks(2)
                .all(|frame| frame[0] == 0.0 && frame[1] == 0.5)
        );
        let second = run(&mut stage, 976, 2, 0.25);
        // Left is 960 frames late: the 16 frames of 0.5 arrive at its frames 944..959, then 0.25.
        for (index, frame) in second.chunks(2).enumerate() {
            let expected = if index < 944 {
                0.0
            } else if index < 960 {
                0.5
            } else {
                0.25
            };
            assert_eq!(frame[0], expected, "left at {index}");
            assert_eq!(frame[1], 0.25);
        }
        // Removing the delays lands at once from silence on restart and is transparent again.
        stage.restart();
        stage.set_delays(None);
        stage.restart();
        assert!(stage.is_transparent());
        let block = run(&mut stage, 8, 2, 0.25);
        assert!(block.iter().all(|&x| x == 0.25));
    }

    #[test]
    fn changing_delays_while_heard_dips_without_a_step_and_lands_the_new_delay() {
        let rate = 48_000.0;
        let mut stage = Speakers::new(rate, 2);
        let tone = |n: usize| (n as f32 * 0.02).sin() * 0.5;
        let mut block: Vec<f32> = (0..48_000).flat_map(|n| [tone(n), tone(n)]).collect();
        stage.process(&mut block[..4800], 2);
        let mut delays = [0_u32; POSITIONS];
        delays[Position::FrontLeft.index()] = 96; // 2 ms
        stage.set_delays(Some(&delays));
        for chunk in block[4800..].chunks_mut(256) {
            stage.process(chunk, 2);
        }
        let steps = block
            .chunks(2)
            .collect::<Vec<_>>()
            .windows(2)
            .map(|pair| {
                (pair[1][0] - pair[0][0])
                    .abs()
                    .max((pair[1][1] - pair[0][1]).abs())
            })
            .fold(0.0_f32, f32::max);
        assert!(steps < 0.05, "{steps}");
        // By the end the left speaker plays the sound from 2 ms earlier; the right one is live.
        let last = 47_999;
        assert_eq!(block[last * 2 + 1], tone(last));
        assert_eq!(block[last * 2], tone(last - 96));
        assert_eq!(stage.delays(), &[96, 0]);
    }
}
