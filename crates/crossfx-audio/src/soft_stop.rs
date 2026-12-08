//! Soft stops: the output lane lets a sound that its program cut off end, and the next one begin,
//! without a step.
//!
//! A browser whose page is paused, seeked or reloaded stops its sound in the middle of a wave. The
//! lane is handed the wave, and then digital silence; the step between them is a click, and the
//! chain makes it louder. [`SoftStop`] works on the chain's input, in front of everything that has a
//! memory, so it costs no latency and the chain's own tails ring out as they do after any sound.
//!
//! # A stop
//!
//! Where sound goes over into digital silence — every channel exactly zero, inside a block, at its
//! edge, or as silence the lane makes up — the first [`FALL_SECONDS`] of that silence carry the sound
//! on, dying away under a falling half cosine. What it goes on with is linear prediction: the
//! filter that best tells each sample of the last [`LOOK_SECONDS`] from the ones before it (Burg's
//! method, order [`ORDER`]) runs on from the last sample. A tone, and a chord, goes on as it was, in
//! value, slope and curve, whatever its phase at the cut; noise falls away at once, and needs no more.
//! (The last milliseconds played backwards, the other way to do it, keep the value and turn the
//! slope around: at a tone's crossing of zero that is a worse kink than the cut.) No sample before
//! the stop changes.
//!
//! Sound that comes back before that is over is cross-faded from it over [`BACK_SECONDS`].
//!
//! # A start
//!
//! The next sound after such a stop begins in the middle of a wave too. Its first three samples say
//! where the wave was one sample earlier; if that was not zero, that much is the step, and it alone is
//! taken out: subtracted, dying away over [`START_SECONDS`]. Nothing is delayed or turned down, so an
//! attack is as hard as it was, and a wave that comes from zero, or whose first sample is no larger
//! than the steps after it, goes through bit for bit.
//!
//! A lane that stood still starts its next sound with a fade of its own
//! (`crate::lane_dsp::FADE_IN_SECONDS`); [`SoftStop::forget`] goes with it, and that start is not
//! touched here.
//!
//! # What is left alone, bit for bit
//!
//! * A sound that has died away: nothing over [`QUIET`] in its last [`END_SECONDS`].
//! * Up to `natural` zeros in a row (an eighth of a millisecond; six frames at 48 kHz): a 16-bit wave
//!   crosses zero like that. At the end of a block, where nobody knows yet whether the silence goes
//!   on, as long as the wave was near enough to zero for that: the last sample no larger than a
//!   step of the wave's.
//! * Runs of zeros up to [`GAP_SECONDS`], whole within a block.
//! * A wave that holds zeros of its own: a stop counts only after [`SOUND_SECONDS`] of sound without a
//!   longer run than `natural`. The silence before a sound is such a run, so the first pulse of a train
//!   of 20 Hz or more, whose period is 50 ms, is as safe as every later one, whatever its width; so are
//!   a metronome's clicks, gated noise whose bursts are shorter than that, and 8-bit and chip
//!   music that rests at zero.
//! * Every start that does not follow a stop found here: each pulse of such a train is one.
//!
//! # What the rule gets wrong
//!
//! * A sound meant to end in a step after more than [`SOUND_SECONDS`] — a gate that closes on slow
//!   bursts, a chip tune's square wave at the end of its note — is carried on for those 8 ms, and the
//!   next one's first step taken out. An impulse train whose period is longer than that (under about
//!   16 Hz) is safe only as long as its pulses are shorter.
//! * On Linux, a cut between two blocks of a sound over −40 dBFS is faded in the ring instead
//!   (`crate::engine`, "A sound cut off"), and never comes here.
//! * A sound cut off less than [`SOUND_SECONDS`] after it began still clicks: someone who drags the
//!   position back and forth hears those.
//! * A cut within the last `natural` frames of a block, near a crossing of zero, is taken for one:
//!   its step is no larger than the wave's own, and it stays. The start after it is still softened.
//! * While another program plays, the mix the lane is given holds no digital silence, and the cut in
//!   it is not found. The same goes for a source that dithers its silence.
//! * A sound that starts from zero with a kink — a high tone at its crossing — keeps it: that is an
//!   attack.
//!
//! # Real time
//!
//! [`SoftStop::process`] runs on the lane's audio thread: no allocation (every buffer is made in
//! [`SoftStop::new`]), no lock, no panic. A block without a run of zeros costs a look at each of its
//! samples and the copy of its last frames. The prediction is made once per stop, in the block that
//! holds it; `tests::what_it_costs` prints both.

use crate::{LANE_CHANNELS, MAX_SAMPLE_RATE};

/// How long a sound that was cut off takes to die away, in seconds.
const FALL_SECONDS: f32 = 0.008;

/// How long a sound that comes back before that takes to replace it, in seconds.
const BACK_SECONDS: f32 = 0.004;

/// How long the step taken out of a start takes to die away, in seconds.
const START_SECONDS: f32 = 0.005;

/// How much of the sound before a stop the prediction is made from, in seconds, and at most how many
/// frames: at high rates less time will do, and the cost stays the same.
const LOOK_SECONDS: f32 = 0.01;
const MOST_LOOK: usize = 1024;

/// The order of the prediction: enough for a chord of sixteen tones, or the shape of a noise.
const ORDER: usize = 32;

/// How long the sound has to have gone on without a run of zeros for its end to be a stop, in seconds.
const SOUND_SECONDS: f32 = 0.06;

/// The shortest run of zeros inside a block that is a stop and a start, in seconds.
const GAP_SECONDS: f32 = 0.000_5;

/// The end of a sound that says whether it had died away, in seconds, and the level it had then:
/// −60 dBFS.
const END_SECONDS: f32 = 0.002;
const QUIET: f32 = 0.001;

/// How far over the loudest sample it was made from a prediction may go: it is stable, but may swell
/// before it dies. Not over full scale, unless the sound was.
const MOST_SWELL: f64 = 1.5;

/// How much of a start's first sample its step has to be to be taken out: less, and the sound came
/// from zero as far as anyone can tell.
const STEP_SHARE: f32 = 0.1;

/// The lengths above, in frames at the lane's rate.
#[derive(Debug, Clone, Copy, Default)]
struct Lengths {
    fall: usize,
    back: usize,
    start: usize,
    look: usize,
    sound: usize,
    gap: usize,
    end: usize,
    /// The longest run of zeros a wave's crossing of zero makes.
    natural: usize,
}

impl Lengths {
    fn at(rate: f32) -> Self {
        let frames = |seconds: f32| ((rate * seconds) as usize).max(1);
        Self {
            fall: frames(FALL_SECONDS),
            back: frames(BACK_SECONDS),
            start: frames(START_SECONDS),
            look: frames(LOOK_SECONDS).min(MOST_LOOK),
            sound: frames(SOUND_SECONDS),
            gap: frames(GAP_SECONDS),
            end: frames(END_SECONDS),
            natural: frames(1.0 / 8000.0),
        }
    }
}

/// What a run of zeros at the end of the last block, or under way, is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zeros {
    /// None: the last frame was sound.
    None,
    /// A few, at the end of a block, that may be a crossing of zero; `cut`: if they go on, the sound
    /// was cut off there.
    Open { cut: bool },
    /// Silence, or zeros the wave holds of its own.
    Silence,
}

/// The output lane's soft stops. See the module docs.
pub(crate) struct SoftStop {
    channels: usize,
    lengths: Lengths,
    /// The last `lengths.look` frames, as a ring of frames; `newest` is the slot after the newest.
    past: Vec<f32>,
    newest: usize,
    /// The frames of sound since the last silence.
    sounding: usize,
    zeros: Zeros,
    /// The length of the run of zeros under way.
    run: usize,
    /// The silence under way followed a stop: the next sound's start is looked at.
    cut: bool,
    /// The largest step of each channel right before the last stop.
    steps: [f32; LANE_CHANNELS],
    /// The sound carried on past a stop, interleaved, and how much of it has been played:
    /// `lengths.fall` when none is left.
    fall: Vec<f32>,
    fallen: usize,
    /// The frames of the cross-fade back to the sound still to go.
    back: usize,
    /// What is being taken out of a start, and for how many frames it has been.
    step: [f32; LANE_CHANNELS],
    started: usize,
    /// The falling half cosine, a frame each.
    curve: Vec<f32>,
    /// One channel before the stop and after it, and the prediction's errors forwards and backwards.
    line: Vec<f64>,
    ahead: Vec<f64>,
    behind: Vec<f64>,
}

impl SoftStop {
    /// Room for every format a lane takes. Main loop.
    pub(crate) fn new() -> Self {
        let most = Lengths::at(MAX_SAMPLE_RATE as f32);
        let mut soft = Self {
            channels: 0,
            lengths: Lengths::default(),
            past: vec![0.0; MOST_LOOK * LANE_CHANNELS],
            newest: 0,
            sounding: 0,
            zeros: Zeros::Silence,
            run: 0,
            cut: false,
            steps: [0.0; LANE_CHANNELS],
            fall: vec![0.0; most.fall * LANE_CHANNELS],
            fallen: 0,
            back: 0,
            step: [0.0; LANE_CHANNELS],
            started: 0,
            curve: vec![0.0; most.fall],
            line: vec![0.0; MOST_LOOK + most.fall],
            ahead: vec![0.0; MOST_LOOK],
            behind: vec![0.0; MOST_LOOK],
        };
        soft.set_format(crate::DEFAULT_SAMPLE_RATE as f32, 2);
        soft
    }

    /// The lane runs at `rate` with `channels` channels from here on.
    pub(crate) fn set_format(&mut self, rate: f32, channels: usize) {
        let most = MAX_SAMPLE_RATE as f32;
        let rate = if rate.is_finite() { rate } else { most };
        self.lengths = Lengths::at(rate.clamp(1.0, most));
        self.channels = channels;
        let length = (self.lengths.fall + 1) as f32;
        for (done, level) in self.curve.iter_mut().enumerate() {
            let along = ((done + 1) as f32 / length).min(1.0);
            *level = 0.5 + 0.5 * (along * std::f32::consts::PI).cos();
        }
        self.forget();
    }

    /// Start afresh, as after a long silence: the lane fades its next sound in itself, or this stage
    /// is not to play.
    pub(crate) fn forget(&mut self) {
        self.sounding = 0;
        self.zeros = Zeros::Silence;
        self.run = 0;
        self.cut = false;
        self.fallen = self.lengths.fall;
        self.back = 0;
        self.started = self.lengths.start;
    }

    /// One block of interleaved frames on its way into the chain.
    pub(crate) fn process(&mut self, block: &mut [f32], channels: usize) {
        if channels == 0 || channels > LANE_CHANNELS {
            return;
        }
        if channels != self.channels {
            self.channels = channels;
            self.forget();
        }
        let frames = block.len() / channels;
        let mut at = 0;
        while at < frames {
            let silent = is_zero(block, at, channels);
            let mut to = at + 1;
            while to < frames && is_zero(block, to, channels) == silent {
                to += 1;
            }
            if silent {
                self.silence(block, at, to, to == frames);
            } else {
                self.sound(block, at);
                self.sounding = self.sounding.saturating_add(to - at);
            }
            if self.is_busy() {
                for frame in block.chunks_exact_mut(channels).take(to).skip(at) {
                    self.mix(frame, silent);
                }
            }
            at = to;
        }
        self.remember(block);
    }

    /// Whether there is anything to add to the next frame.
    const fn is_busy(&self) -> bool {
        self.fallen < self.lengths.fall || self.back > 0 || self.started < self.lengths.start
    }

    /// Frames `at` to `to` of the block are zero, and `open` if the block ends there.
    fn silence(&mut self, block: &[f32], at: usize, to: usize, open: bool) {
        self.run = self.run.saturating_add(to - at);
        match self.zeros {
            Zeros::Silence => {}
            Zeros::None if self.run <= self.lengths.natural && !open => {
                // A crossing of zero, part of the sound.
                self.sounding = self.sounding.saturating_add(self.run);
            }
            Zeros::None if self.run < self.lengths.gap && !open => self.fall_silent(false),
            Zeros::None => {
                let cut = self.sounding >= self.lengths.sound && self.ended_loud(block, at);
                if self.run <= self.lengths.natural && !(cut && self.ends_in_a_step(block, at)) {
                    self.zeros = Zeros::Open { cut };
                } else {
                    if cut {
                        self.carry_on(block, at);
                    }
                    self.fall_silent(cut);
                }
            }
            Zeros::Open { .. } if self.run <= self.lengths.natural => {
                if !open {
                    self.sounding = self.sounding.saturating_add(self.run);
                }
            }
            Zeros::Open { cut } => {
                // Too late to carry the sound on.
                self.fall_silent(cut && (open || self.run >= self.lengths.gap));
            }
        }
    }

    /// The zeros under way are no crossing of zero; `cut`: a sound was cut off there.
    const fn fall_silent(&mut self, cut: bool) {
        self.zeros = Zeros::Silence;
        self.sounding = 0;
        self.cut = cut;
    }

    /// Sound begins at frame `at` of the block, or goes on there.
    fn sound(&mut self, block: &[f32], at: usize) {
        self.run = 0;
        if std::mem::replace(&mut self.zeros, Zeros::None) != Zeros::Silence {
            return;
        }
        let cut = std::mem::take(&mut self.cut);
        if self.fallen < self.lengths.fall {
            if self.back == 0 {
                self.back = self.lengths.back;
            }
        } else if cut {
            let channels = self.channels;
            let sample = |frame: usize, channel| block.get((at + frame) * channels + channel);
            for (channel, (step, &usual)) in self.step.iter_mut().zip(&self.steps).enumerate() {
                let first = if channel < channels {
                    sample(0, channel).copied().unwrap_or(0.0)
                } else {
                    0.0
                };
                *step = start_step(first, sample(1, channel), sample(2, channel), usual);
            }
            if self.step.iter().any(|&step| step != 0.0) {
                self.started = 0;
            }
        }
    }

    /// Add what there is to add to one frame: the sound carried on past a stop, alone in the
    /// silence and cross-faded with the sound that came back, and the rest of a start's step.
    fn mix(&mut self, frame: &mut [f32], silent: bool) {
        let half_cosine = |along: f32| 0.5 + 0.5 * (along * std::f32::consts::PI).cos();
        if self.fallen < self.lengths.fall || self.back > 0 {
            let from = self.fallen * frame.len();
            let carried = if self.fallen < self.lengths.fall {
                self.fall.get(from..from + frame.len())
            } else {
                None
            };
            let old = if self.back > 0 {
                let done = (self.lengths.back + 1 - self.back) as f32;
                half_cosine(done / (self.lengths.back + 1) as f32)
            } else if silent {
                1.0
            } else {
                0.0
            };
            for (channel, sample) in frame.iter_mut().enumerate() {
                let carried = carried
                    .and_then(|carried| carried.get(channel))
                    .copied()
                    .unwrap_or(0.0);
                *sample = *sample * (1.0 - old) + carried * old;
            }
            self.fallen = (self.fallen + 1).min(self.lengths.fall);
            if self.back > 0 {
                self.back -= 1;
                if self.back == 0 {
                    self.fallen = self.lengths.fall;
                }
            }
        }
        if self.started < self.lengths.start {
            let left = half_cosine(self.started as f32 / self.lengths.start as f32);
            for (sample, step) in frame.iter_mut().zip(&self.step) {
                *sample -= step * left;
            }
            self.started += 1;
        }
    }

    /// The sample of `channel`, `back` frames (1 and more) before frame `at` of the block.
    fn before(&self, block: &[f32], at: usize, back: usize, channel: usize) -> f32 {
        let look = self.lengths.look;
        let sample = if back <= at {
            block.get((at - back) * self.channels + channel)
        } else {
            let slot = (self.newest + 2 * look).saturating_sub(back - at) % look.max(1);
            self.past.get(slot * self.channels + channel)
        };
        sample.copied().unwrap_or(0.0)
    }

    /// Whether the sound before frame `at` had not died away.
    fn ended_loud(&self, block: &[f32], at: usize) -> bool {
        (1..=self.lengths.end.min(self.lengths.look)).any(|back| {
            (0..self.channels).any(|channel| self.before(block, at, back, channel).abs() > QUIET)
        })
    }

    /// Note the largest step of each channel right before frame `at`, and say whether the one to
    /// zero there is larger.
    fn ends_in_a_step(&mut self, block: &[f32], at: usize) -> bool {
        let mut steeper = false;
        for channel in 0..self.channels {
            let last = self.before(block, at, 1, channel);
            let (mut next, mut largest) = (last, 0.0_f32);
            for back in 2..=self.lengths.end.min(self.lengths.look) {
                let sample = self.before(block, at, back, channel);
                largest = largest.max((next - sample).abs());
                next = sample;
            }
            if let Some(step) = self.steps.get_mut(channel) {
                *step = largest;
            }
            steeper |= last.abs() > largest;
        }
        steeper
    }

    /// Carry the sound before frame `at` of the block on into [`Self::fall`].
    fn carry_on(&mut self, block: &[f32], at: usize) {
        self.ends_in_a_step(block, at);
        let Lengths { look, fall, .. } = self.lengths;
        let channels = self.channels;
        for channel in 0..channels {
            for done in 0..look {
                let sample = f64::from(self.before(block, at, look - done, channel));
                if let Some(slot) = self.line.get_mut(done) {
                    *slot = sample;
                }
            }
            let (Some(line), Some(ahead), Some(behind)) = (
                self.line.get_mut(..look + fall),
                self.ahead.get_mut(..look),
                self.behind.get_mut(..look),
            ) else {
                return;
            };
            predict(line, look, ahead, behind);
            let slots = self.fall.iter_mut().skip(channel).step_by(channels);
            let carried = line.iter().skip(look).zip(&self.curve);
            for (slot, (&sample, &level)) in slots.zip(carried) {
                let sample = sample as f32 * level;
                // Nothing worth a denormal, and no number that is none.
                *slot = if sample.abs() > 1e-15 { sample } else { 0.0 };
            }
        }
        self.fallen = 0;
        self.back = 0;
    }

    /// Keep the block's last frames for a stop in the next.
    fn remember(&mut self, block: &[f32]) {
        let look = self.lengths.look;
        let frames = block.len() / self.channels;
        for frame in block
            .chunks_exact(self.channels)
            .skip(frames.saturating_sub(look))
        {
            let from = self.newest * self.channels;
            if let Some(slot) = self.past.get_mut(from..from + self.channels) {
                slot.copy_from_slice(frame);
            }
            self.newest += 1;
            if self.newest >= look {
                self.newest = 0;
            }
        }
    }
}

/// Whether frame `at` is digital silence.
#[inline]
fn is_zero(block: &[f32], at: usize, channels: usize) -> bool {
    block
        .get(at * channels..(at + 1) * channels)
        .is_some_and(|frame| frame.iter().all(|&sample| sample == 0.0))
}

/// What of a start's `first` sample is a step, by the two after it (module docs, "A start"); at the
/// end of a block, where they are not there yet, by the `usual` step of the sound before the stop.
fn start_step(first: f32, second: Option<&f32>, third: Option<&f32>, usual: f32) -> f32 {
    if first.abs() <= QUIET || !first.is_finite() {
        return 0.0;
    }
    let Some(&second) = second else {
        return if first.abs() > usual { first } else { 0.0 };
    };
    let third = third.copied();
    let after = (second - first)
        .abs()
        .max(third.map_or(0.0, |third| (third - second).abs()));
    if first.abs() <= after {
        return 0.0;
    }
    // The wave one sample earlier, on a line and on a parabola through these: the one nearer to
    // zero, and no further from it than the first sample.
    let side = first.signum();
    let line = (2.0 * first - second) * side;
    let curve = third.map_or(line, |third| (3.0 * (first - second) + third) * side);
    let step = line.min(curve).min(first.abs());
    if step > STEP_SHARE * first.abs() {
        step * side
    } else {
        0.0
    }
}

/// Carry `line` on from its first `look` samples to its end: Burg's linear prediction over them.
/// `ahead` and `behind` are room for its errors, `look` long.
fn predict(line: &mut [f64], look: usize, ahead: &mut [f64], behind: &mut [f64]) {
    let Some((known, rest)) = line.split_at_mut_checked(look) else {
        return;
    };
    rest.fill(0.0);
    let loudest = known
        .iter()
        .fold(0.0_f64, |most, sample| most.max(sample.abs()));
    if loudest == 0.0 || !known.iter().all(|sample| sample.is_finite()) {
        return;
    }
    ahead.copy_from_slice(known);
    behind.copy_from_slice(known);
    let mut filter = [0.0_f64; ORDER];
    for order in 0..ORDER.min(look / 3) {
        // Each error forwards with the one backwards a sample earlier.
        let (Some(ahead), Some(behind)) = (
            ahead.get_mut(order + 1..),
            behind.get_mut(..look - order - 1),
        ) else {
            break;
        };
        let (mut both, mut power) = (0.0, 0.0);
        for (f, b) in ahead.iter().zip(behind.iter()) {
            both += f * b;
            power += f * f + b * b;
        }
        // Nothing left to predict but the samples' own rounding.
        if power <= loudest * loudest * 1e-18 {
            break;
        }
        let reflection = 2.0 * both / power;
        for (f, b) in ahead.iter_mut().zip(behind.iter_mut()) {
            (*f, *b) = (*f - reflection * *b, *b - reflection * *f);
        }
        let before = filter;
        for (tap, mirrored) in filter.iter_mut().zip(before.iter().take(order).rev()) {
            *tap -= reflection * mirrored;
        }
        if let Some(tap) = filter.get_mut(order) {
            *tap = reflection;
        }
    }
    let most = (loudest * MOST_SWELL).min(loudest.max(1.0));
    for at in look..line.len() {
        let next = line
            .get(..at)
            .map_or(0.0, |known| {
                let taps = known.iter().rev().zip(&filter);
                taps.map(|(sample, tap)| sample * tap).sum()
            })
            .clamp(-most, most);
        if let Some(slot) = line.get_mut(at) {
            *slot = next;
        }
    }
}

#[cfg(test)]
mod tests;
