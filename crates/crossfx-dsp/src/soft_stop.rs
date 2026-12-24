//! Soft stops: the output lane, and the render APO in its place, let a sound that its program cut off end, and the next one begin,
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
//! The past does not tell how a sound that swells, glides or is clipped goes on, and the filter may
//! make more of it, or ring. What is played is never over [`MOST_SWELL`] times as loud as the sound,
//! nor rougher than it, in the steps between its samples and in their bends: the prediction is faded
//! over the longest time that keeps it so, and if none does, down to [`LEAST_FALL_SECONDS`], the last
//! sample alone dies away. Nothing is limited inside the filter: fed back, that is an oscillator.
//!
//! Sound that comes back before that is over is cross-faded from it over [`BACK_SECONDS`]. A new
//! sound that comes from zero meanwhile, and is not the old one going on ([`ALIKE`]), is not faded
//! in: it is added as it is while the old one falls away. The two never add up to more than the
//! louder of them is (the loudest sample the old one has, or the new one has in its first
//! [`BACK_SECONDS`]): where they would, in any channel, the old one is turned down, in all channels
//! at once and for good, as far as that takes. Whatever comes once the old one is [`ALMOST_GONE`] is
//! added as it is too, its step taken out as below; so little is left of the old one then that it
//! is not turned down (it is no more than [`ALMOST_GONE`] of its peak).
//!
//! # A start
//!
//! The next sound after such a stop begins in the middle of a wave too. Its first three samples say
//! where the wave was one sample earlier; if that was not zero, that much is the step, and it alone
//! is taken out: subtracted, dying away over [`START_SECONDS`], or sooner where the wave swings to
//! its other side before that and would go further than it does by itself. Nothing is turned down, so
//! an attack is as hard as it was, and a wave that comes from zero, or whose first sample is no
//! larger than the steps after it, goes through bit for bit. So does a sound that is over before its
//! step would be.
//!
//! At the end of a block the samples after the first are not there yet. Two of them have to show a
//! plain step. One alone shows nothing: it is left out, and the next block decides.
//!
//! A lane that stood still starts its next sound with a fade of its own
//! (`crossfx-audio`'s `lane_dsp::FADE_IN_SECONDS`); [`SoftStop::forget`] goes with it, and that start is not
//! touched here.
//!
//! # What is left alone, bit for bit
//!
//! * A sound that has died away: nothing over [`QUIET`] in its last [`END_SECONDS`].
//! * Up to `natural` zeros in a row (an eighth of a millisecond; six frames at 48 kHz): a 16-bit wave
//!   crosses zero like that. At the end of a block, where nobody knows yet whether the silence goes
//!   on, as long as the wave was near enough to zero for that: the last sample no more than
//!   [`STEEPER`] times the largest step of the last [`LOOK_SECONDS`], or of the steps into such zeros
//!   in the last [`MEMORY_SECONDS`] (a square wave that holds a zero between its sides), or under
//!   [`QUIET`].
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
//!   (`crossfx-audio`'s `engine`, "A sound cut off"), and never comes here.
//! * A sound cut off less than [`SOUND_SECONDS`] after it began still clicks: someone who drags the
//!   position back and forth hears those.
//! * A cut within the last `natural` frames of a block, near a crossing of zero, is taken for one:
//!   its step is hardly larger than the wave's own, and it stays. The start after it is still softened.
//! * The first side of a square wave below 50 Hz that ends in a single zero on a block's last frame is
//!   taken for a cut, once.
//! * A new sound on the last frame of a block, after a cut, loses that one sample; a tick that short is
//!   gone. One that begins at the end of a block and is over within 5 ms in the next gets weaker.
//! * An attack that begins with a step, or is like the old sound, within about 6 ms of a cut is faded in
//!   over 4 ms; so is one with less than a millisecond of its block left.
//! * A hit that comes from zero while the old sound is still loud (not yet [`ALMOST_GONE`], about 5 ms
//!   after the cut) rides on it only up to the louder of the two: where they would add up to more,
//!   as a tone of 0.9 and a hit of 0.75 do (1.6, which the chain's limiter ducks, the hit with it),
//!   the old one is turned down at that sample, and the hit's first wave is as flat on top as that
//!   leaves it. That is no rougher than the hit is, but what it has above 4 kHz is up to 10 dB
//!   weaker where the hit is not the louder, and up to 3 dB where it is. Later it is as it was, and
//!   4 ms after it nothing is left of the old sound. Once the old sound is almost gone a hit goes as
//!   high as the louder of the two plus that much of the old one (a fifth of it).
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

use crossfx_core::calibration::LANE_CHANNELS;

/// The highest rate a stream runs at, in hertz: what the buffers are made for.
const MAX_SAMPLE_RATE: u32 = crate::effects::MAX_SAMPLE_RATE as u32;
/// The rate a new stage stands at until it is told one.
const DEFAULT_SAMPLE_RATE: f32 = 48_000.0;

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

/// A run of up to `natural` zeros at the end of a block is a stop only if the step into it is this much
/// larger than the sound's own, and over [`QUIET`].
const STEEPER: f32 = 1.1;

/// How long a step into zeros that were no stop is remembered, in seconds.
const MEMORY_SECONDS: f32 = 1.0;

/// How far over the loudest sample it was made from a prediction may go: it is stable, but may swell
/// before it dies. Not over full scale, unless the sound was. (The sum with a new sound that comes
/// meanwhile is kept to the louder of the two in `SoftStop::mix`.)
const MOST_SWELL: f64 = 1.5;

/// How much rougher than the sound the prediction may be, in its steps and in its bends.
const ROUGHER: f64 = 1.1;

/// The shortest time a prediction is faded over, in seconds, and how much of the last one tried each
/// next one is. One that is no good even for that long is not played: the last sample alone dies away
/// over that time.
const LEAST_FALL_SECONDS: f32 = 0.001;
const SHORTER: f32 = 0.75;

/// How much of a start's first sample its step has to be to be taken out, by three samples and by two:
/// less, and the sound came from zero as far as anyone can tell.
const STEP_SHARE: f32 = 0.1;
const STEP_SHARE_OF_TWO: f32 = 0.5;

/// How far over the sound's own peak, and its own largest step, a start without its step may go, and
/// how much of the last time tried the next one is.
const MOST_OVER: f32 = 1.1;
const FASTER: f32 = 0.85;

/// Sound that sets in while the last one is being carried on is a new one, not that one going on, if
/// it comes from zero and is less like it than this (1 is the same wave), by at least so many seconds.
const ALIKE: f64 = 0.5;
const ALIKE_SECONDS: f32 = 0.001;

/// The level the sound carried on has fallen to when a new one no longer needs a cross-fade from it.
const ALMOST_GONE: f32 = 0.2;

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
    least_fall: usize,
    alike: usize,
    memory: usize,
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
            least_fall: frames(LEAST_FALL_SECONDS),
            alike: frames(ALIKE_SECONDS),
            memory: frames(MEMORY_SECONDS),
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

/// A step being taken out of one channel's start: `from`, dying away over `over` frames, `done` of
/// them played.
#[derive(Debug, Clone, Copy, Default)]
struct Offset {
    from: f32,
    done: usize,
    over: usize,
    /// The sound's loudest sample and its largest step, as far as they are known.
    peak: f32,
    steepest: f32,
}

impl Offset {
    const fn is_over(&self) -> bool {
        self.done >= self.over
    }

    fn now(&self) -> f32 {
        if self.is_over() {
            0.0
        } else {
            self.from * half_cosine(self.done as f32 / self.over as f32)
        }
    }
}

/// The largest step of a channel into a few zeros that were no stop, and for how many frames it
/// still counts.
#[derive(Debug, Clone, Copy, Default)]
struct Crossing {
    step: f32,
    left: usize,
}

/// The output lane's soft stops. See the module docs.
pub struct SoftStop {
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
    /// The last sample of each channel before the zeros under way.
    last: [f32; LANE_CHANNELS],
    crossings: [Crossing; LANE_CHANNELS],
    /// The sound carried on past a stop, interleaved, and how much of it has been played:
    /// `lengths.fall` when none is left.
    fall: Vec<f32>,
    fallen: usize,
    /// The frames still to go in which the sound that came back replaces it; `whole`: that sound is
    /// not faded in meanwhile.
    back: usize,
    whole: bool,
    /// The loudest sample of the sound carried on, of all channels.
    carried_peak: f32,
    /// What a new sound that is added to it whole, while it is still loud, may add up to with it: the
    /// louder of the two, `carried_peak` and the new sound's own, 0 when there is no such sound. And
    /// how much of the sound carried on has been left of it so far.
    ceiling: f32,
    kept: f32,
    /// What is being taken out of a start.
    offsets: [Offset; LANE_CHANNELS],
    /// That is the whole first frame, the last one of its block: what its step is, the next block says.
    held: bool,
    /// The falling half cosine, a frame each.
    curve: Vec<f32>,
    /// One channel before the stop and after it, and the prediction's errors forwards and backwards.
    line: Vec<f64>,
    ahead: Vec<f64>,
    behind: Vec<f64>,
}

impl Default for SoftStop {
    fn default() -> Self {
        Self::new()
    }
}

impl SoftStop {
    /// Room for every format a lane takes. Main loop.
    pub fn new() -> Self {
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
            last: [0.0; LANE_CHANNELS],
            crossings: [Crossing::default(); LANE_CHANNELS],
            fall: vec![0.0; most.fall * LANE_CHANNELS],
            fallen: 0,
            back: 0,
            whole: false,
            carried_peak: 0.0,
            ceiling: 0.0,
            kept: 1.0,
            offsets: [Offset::default(); LANE_CHANNELS],
            held: false,
            curve: vec![0.0; most.fall],
            line: vec![0.0; MOST_LOOK + most.fall],
            ahead: vec![0.0; MOST_LOOK],
            behind: vec![0.0; MOST_LOOK],
        };
        soft.set_format(DEFAULT_SAMPLE_RATE, 2);
        soft
    }

    /// The lane runs at `rate` with `channels` channels from here on.
    pub fn set_format(&mut self, rate: f32, channels: usize) {
        let most = MAX_SAMPLE_RATE as f32;
        let rate = if rate.is_finite() { rate } else { most };
        self.lengths = Lengths::at(rate.clamp(1.0, most));
        self.channels = channels;
        let length = (self.lengths.fall + 1) as f32;
        for (done, level) in self.curve.iter_mut().enumerate() {
            let along = ((done + 1) as f32 / length).min(1.0);
            *level = half_cosine(along);
        }
        self.forget();
    }

    /// Start afresh, as after a long silence: the lane fades its next sound in itself, or this stage
    /// is not to play.
    pub fn forget(&mut self) {
        self.sounding = 0;
        self.zeros = Zeros::Silence;
        self.run = 0;
        self.cut = false;
        self.fallen = self.lengths.fall;
        self.back = 0;
        self.offsets = [Offset::default(); LANE_CHANNELS];
        self.held = false;
        self.crossings = [Crossing::default(); LANE_CHANNELS];
    }

    /// One block of interleaved frames on its way into the chain.
    pub fn process(&mut self, block: &mut [f32], channels: usize) {
        if channels == 0 || channels > LANE_CHANNELS {
            return;
        }
        if channels != self.channels {
            self.channels = channels;
            self.forget();
        }
        let frames = block.len() / channels;
        // A held first frame is for the block that follows it and for no later one: if nothing of that
        // start is being taken out, it must not pass for the first frame of another start's step.
        let held = frames > 0 && std::mem::take(&mut self.held);
        if frames > 0 && self.is_starting() {
            if held {
                let first = self.offsets.map(|offset| offset.from);
                self.start(first, block, 0);
            } else {
                self.plan(block, 0);
            }
        }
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
                    self.mix(frame);
                }
            }
            at = to;
        }
        self.remember(block);
        for crossing in &mut self.crossings {
            crossing.left = crossing.left.saturating_sub(frames);
        }
    }

    /// Whether there is anything to add to the next frame.
    fn is_busy(&self) -> bool {
        self.fallen < self.lengths.fall || self.back > 0 || self.is_starting()
    }

    /// Whether a start's step is being taken out.
    fn is_starting(&self) -> bool {
        self.offsets.iter().any(|offset| !offset.is_over())
    }

    /// Frames `at` to `to` of the block are zero, and `open` if the block ends there.
    fn silence(&mut self, block: &[f32], at: usize, to: usize, open: bool) {
        if self.run == 0 {
            self.end_start(block, at);
            for channel in 0..self.channels {
                let last = self.before(block, at, 1, channel);
                if let Some(slot) = self.last.get_mut(channel) {
                    *slot = last;
                }
            }
        }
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
        if (1..=self.lengths.natural).contains(&self.run) {
            self.remember_crossing();
        }
        self.run = 0;
        if std::mem::replace(&mut self.zeros, Zeros::None) != Zeros::Silence {
            return;
        }
        let cut = std::mem::take(&mut self.cut);
        let carried = self.fallen < self.lengths.fall;
        if !carried && !cut {
            return;
        }
        let mut first = [0.0; LANE_CHANNELS];
        for (first, &sample) in first
            .iter_mut()
            .zip(block.iter().skip(at * self.channels).take(self.channels))
        {
            *first = sample;
        }
        let is_last = (at + 1) * self.channels >= block.len();
        if carried {
            let almost_gone = self.curve.get(self.fallen).is_none_or(|&l| l < ALMOST_GONE);
            let is_new = || {
                let steps = self.steps(first, block, at + 1);
                steps.iter().all(|&step| step == 0.0) && self.is_another(block, at)
            };
            let is_new = !almost_gone && !is_last && is_new();
            self.whole = almost_gone || is_new;
            self.back = self.lengths.back;
            self.ceiling = if is_new {
                self.carried_peak.max(self.loudest_ahead(block, at))
            } else {
                0.0
            };
            self.kept = 1.0;
            if !self.whole {
                return;
            }
        }
        if is_last {
            self.held = true;
            self.take_out(first.map(|s| if s.abs() > QUIET { s } else { 0.0 }), 0);
        } else {
            self.start(first, block, at + 1);
        }
    }

    /// Take the step out of a start: its `first` frame, and the block from its second on, at `second`.
    fn start(&mut self, first: [f32; LANE_CHANNELS], block: &[f32], second: usize) {
        // A first frame that was held back has been played already.
        let played = usize::from(second == 0);
        let steps = if self.lasts(block, second) {
            self.steps(first, block, second)
        } else {
            [0.0; LANE_CHANNELS]
        };
        self.take_out(steps, played);
        self.plan(block, second + played - 1);
    }

    /// The step of each channel of a start, by its `first` frame and the block from its second on.
    fn steps(
        &self,
        mut first: [f32; LANE_CHANNELS],
        block: &[f32],
        second: usize,
    ) -> [f32; LANE_CHANNELS] {
        let sample = |frame: usize, channel| block.get(frame * self.channels + channel).copied();
        for (channel, first) in first.iter_mut().enumerate().take(self.channels) {
            *first = start_step(*first, sample(second, channel), sample(second + 1, channel));
        }
        first
    }

    /// Have `steps` die away, `done` frames of which have been played.
    fn take_out(&mut self, steps: [f32; LANE_CHANNELS], done: usize) {
        let start = self.lengths.start;
        for (offset, from) in self.offsets.iter_mut().zip(steps) {
            let worth_it = from.is_finite() && from != 0.0;
            *offset = Offset {
                from,
                done,
                over: if worth_it { start } else { 0 },
                ..Offset::default()
            };
        }
    }

    /// The zeros that have just ended were no stop: the wave steps into zero like that.
    fn remember_crossing(&mut self) {
        let memory = self.lengths.memory;
        for (crossing, last) in self.crossings.iter_mut().zip(&self.last) {
            let step = last.abs();
            if crossing.left == 0 || step * STEEPER >= crossing.step {
                *crossing = Crossing { step, left: memory };
            }
        }
    }

    /// Whether the sound that comes from zero at frame `at` is another one than the sound being
    /// carried on there, as far as the block tells.
    fn is_another(&self, block: &[f32], at: usize) -> bool {
        let old = self
            .fall
            .chunks_exact(self.channels)
            .take(self.lengths.fall);
        let pairs = block
            .chunks_exact(self.channels)
            .skip(at)
            .zip(old.skip(self.fallen))
            .take(self.lengths.back);
        if pairs.len() < self.lengths.alike {
            return false;
        }
        let (mut both, mut new_power, mut old_power) = (0.0_f64, 0.0_f64, 0.0_f64);
        for (new, old) in pairs {
            for (&new, &old) in new.iter().zip(old) {
                let (new, old) = (f64::from(new), f64::from(old));
                both += new * old;
                new_power += new * new;
                old_power += old * old;
            }
        }
        both < ALIKE * (new_power * old_power).sqrt()
    }

    /// The loudest sample of the sound that comes from zero at frame `at`, in all channels, for as long
    /// as it is added to the sound carried on, as far as the block tells.
    fn loudest_ahead(&self, block: &[f32], at: usize) -> f32 {
        block
            .chunks_exact(self.channels)
            .skip(at)
            .take(self.lengths.back)
            .flatten()
            .fold(0.0, |most, sample| most.max(sample.abs()))
    }

    /// Whether the sound goes on from frame `at` for as long as its step would be taken out, as far as
    /// the block tells.
    fn lasts(&self, block: &[f32], at: usize) -> bool {
        let mut run = 0;
        for frame in block
            .chunks_exact(self.channels)
            .skip(at)
            .take(self.lengths.start)
        {
            run = if frame.iter().all(|&sample| sample == 0.0) {
                run + 1
            } else {
                0
            };
            if run > self.lengths.natural {
                return false;
            }
        }
        true
    }

    /// Let every step being taken out die away as slowly as the sound from frame `at` on allows: a wave
    /// that swings to its other side meanwhile would go further than it does by itself. Faster makes
    /// it steeper, so it is the best of both; under a step of the sound's own the rest can go at once.
    fn plan(&mut self, block: &[f32], at: usize) {
        let channels = self.channels;
        let mut played = [0.0; LANE_CHANNELS];
        for (channel, played) in played.iter_mut().enumerate().take(channels) {
            *played = self.before(block, at, 1, channel);
        }
        let start = self.lengths.start as f32;
        for (channel, offset) in self.offsets.iter_mut().enumerate().take(channels) {
            if offset.is_over() {
                continue;
            }
            let ahead = block
                .iter()
                .skip(at * channels + channel)
                .step_by(channels)
                .take(offset.over - offset.done);
            // The frame before, as it was played and as it came: a start has none.
            let last = (offset.done > 0).then(|| {
                let before = Offset {
                    done: offset.done - 1,
                    ..*offset
                };
                let played = played.get(channel).copied().unwrap_or(0.0);
                (played, played + before.now())
            });
            let shape = |fade: Offset, mut last: Option<f32>| {
                let scale = self.lengths.fall as f32 / fade.over as f32;
                let (mut peak, mut step) = (0.0_f32, 0.0_f32);
                for (frame, sample) in ahead.clone().enumerate() {
                    let along = ((fade.done + frame) as f32 * scale) as usize;
                    let level = self.curve.get(along.min(self.lengths.fall - 1));
                    let left = if fade.done + frame < fade.over {
                        fade.from * level.copied().unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    let sample = sample - left;
                    peak = peak.max(sample.abs());
                    step = step.max((sample - last.unwrap_or(sample)).abs());
                    last = Some(sample);
                }
                (peak, step)
            };
            let nothing = Offset { over: 0, ..*offset };
            let own = shape(nothing, last.map(|(_, came)| came));
            let shape = |fade| shape(fade, last.map(|(played, _)| played));
            offset.peak = offset.peak.max(own.0);
            offset.steepest = offset.steepest.max(own.1);
            let most = (
                offset.peak * MOST_OVER,
                offset.steepest * MOST_OVER + 2.0 * offset.from.abs() / start,
            );
            let worse = |(peak, step): (f32, f32)| (peak / most.0).max(step / most.1);
            let mut best = *offset;
            let mut least = worse(shape(best));
            let mut fade = Offset {
                from: offset.now(),
                done: 0,
                over: offset.over - offset.done,
                ..*offset
            };
            while least > 1.0 && fade.over > 2 {
                fade.over = (fade.over as f32 * FASTER) as usize;
                let now = worse(shape(fade));
                if now < least {
                    (best, least) = (fade, now);
                }
            }
            if least > 1.0 && last.is_some() && worse(shape(nothing)) < least {
                best = nothing;
            }
            *offset = best;
        }
    }

    /// The sound ended before frame `at`: where that is the smaller step, what is still being taken
    /// out of its start ends with it.
    fn end_start(&mut self, block: &[f32], at: usize) {
        for channel in 0..self.channels {
            let played = self.before(block, at, 1, channel);
            if let Some(offset) = self.offsets.get_mut(channel)
                && played.abs() < (played + offset.now()).abs()
            {
                *offset = Offset::default();
            }
        }
    }

    /// Add what there is to add to one frame: the sound carried on past a stop, cross-faded with the
    /// sound that came back if it did, and what is left of a start's step.
    fn mix(&mut self, frame: &mut [f32]) {
        if self.fallen < self.lengths.fall || self.back > 0 {
            let from = self.fallen * frame.len();
            let carried = if self.fallen < self.lengths.fall {
                self.fall.get(from..from + frame.len())
            } else {
                None
            };
            let (new, old) = if self.back > 0 {
                let done = (self.lengths.back + 1 - self.back) as f32;
                let old = half_cosine(done / (self.lengths.back + 1) as f32);
                if self.whole {
                    if self.ceiling > 0.0 {
                        for (&new, &carried) in frame.iter().zip(carried.unwrap_or_default()) {
                            self.kept = self.kept.min(room(new, carried * old, self.ceiling));
                        }
                    }
                    (1.0, old * self.kept)
                } else {
                    (1.0 - old, old)
                }
            } else {
                (1.0, 1.0)
            };
            for (channel, sample) in frame.iter_mut().enumerate() {
                let carried = carried
                    .and_then(|carried| carried.get(channel))
                    .copied()
                    .unwrap_or(0.0);
                *sample = *sample * new + carried * old;
            }
            self.fallen = (self.fallen + 1).min(self.lengths.fall);
            if self.back > 0 {
                self.back -= 1;
                if self.back == 0 {
                    self.fallen = self.lengths.fall;
                }
            }
        }
        for (sample, offset) in frame.iter_mut().zip(&mut self.offsets) {
            if !offset.is_over() {
                *sample -= offset.now();
                offset.done += 1;
            }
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

    /// Whether the step to zero at frame `at` is larger than the sound's own right before it, and than
    /// the ones into zeros that were no stop.
    fn ends_in_a_step(&self, block: &[f32], at: usize) -> bool {
        (0..self.channels).any(|channel| {
            let last = self.before(block, at, 1, channel);
            let mut largest = self
                .crossings
                .get(channel)
                .filter(|crossing| crossing.left > 0)
                .map_or(0.0, |crossing| crossing.step);
            let mut next = last;
            for back in 2..=self.lengths.look {
                let sample = self.before(block, at, back, channel);
                largest = largest.max((next - sample).abs());
                next = sample;
            }
            last.abs() > QUIET && last.abs() > STEEPER * largest
        })
    }

    /// Carry the sound before frame `at` of the block on into [`Self::fall`].
    fn carry_on(&mut self, block: &[f32], at: usize) {
        let Lengths {
            look,
            fall,
            least_fall,
            ..
        } = self.lengths;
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
            fade(line, look, least_fall);
            let slots = self.fall.iter_mut().skip(channel).step_by(channels);
            for (slot, &sample) in slots.zip(line.iter().skip(look)) {
                let sample = sample as f32;
                // Nothing worth a denormal, and no number that is none.
                *slot = if sample.abs() > 1e-15 { sample } else { 0.0 };
            }
        }
        self.carried_peak = self
            .fall
            .iter()
            .take(fall * channels)
            .fold(0.0, |most, sample| most.max(sample.abs()));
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

/// How much of `carried` can be added to `new` for the sum to stay within `ceiling`, 0 to 1. Where the two
/// have opposite signs, or one is zero, the sum is no louder than the louder of them: all of it.
fn room(new: f32, carried: f32, ceiling: f32) -> f32 {
    if new * carried > 0.0 {
        ((ceiling - new.abs()) / carried.abs()).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Whether frame `at` is digital silence.
#[inline]
fn is_zero(block: &[f32], at: usize, channels: usize) -> bool {
    block
        .get(at * channels..(at + 1) * channels)
        .is_some_and(|frame| frame.iter().all(|&sample| sample == 0.0))
}

/// A half cosine that falls from 1 at 0 to 0 at 1.
fn half_cosine(along: f32) -> f32 {
    0.5 + 0.5 * (along * std::f32::consts::PI).cos()
}

/// What of a start's `first` sample is a step, by the two after it (module docs, "A start"). At the end
/// of a block, where they are not there yet, it has to be a plain one; by one sample nobody can tell.
fn start_step(first: f32, second: Option<f32>, third: Option<f32>) -> f32 {
    let Some(second) = second else {
        return 0.0;
    };
    if first.abs() <= QUIET || !first.is_finite() {
        return 0.0;
    }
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
    let share = if third.is_some() {
        STEP_SHARE
    } else {
        STEP_SHARE_OF_TWO
    };
    if step > share * first.abs() {
        step * side
    } else {
        0.0
    }
}

/// How rough a wave is: its largest sample, the largest step between two and the largest bend (how
/// much one step differs from the one before it).
#[derive(Debug, Clone, Copy, Default)]
struct Shape {
    peak: f64,
    step: f64,
    bend: f64,
}

/// Let the prediction in `line` after its first `look` samples die away: as slowly as it can without
/// getting louder or rougher than the sound it goes on from. A sound that swells or glides is not told
/// by its past, and what the filter makes of it may ring.
fn fade(line: &mut [f64], look: usize, least: usize) {
    let Some((known, rest)) = line.split_at_mut_checked(look) else {
        return;
    };
    let &mut [.., before, last] = known else {
        return;
    };
    if !known.iter().all(|sample| sample.is_finite()) {
        rest.fill(0.0);
        return;
    }
    let mut own = Shape::default();
    for at in known.windows(3) {
        if let &[a, b, c] = at {
            own.step = own.step.max((b - a).abs()).max((c - b).abs());
            own.bend = own.bend.max((c - 2.0 * b + a).abs());
        }
    }
    own.peak = known.iter().fold(0.0, |most, at| most.max(at.abs()));
    let mut fall = rest.len();
    let level = |done: usize, fall: usize| {
        let along = ((done + 1) as f64 / (fall + 1) as f64).min(1.0);
        0.5 + 0.5 * (along * std::f64::consts::PI).cos()
    };
    while fall >= least {
        // What the fade itself does to a wave like that is no roughness.
        let over = fall as f64;
        let most = Shape {
            peak: (own.peak * MOST_SWELL).min(own.peak.max(1.0)),
            step: ROUGHER * own.step + 2.0 * own.peak / over,
            bend: ROUGHER * own.bend + 4.0 * own.step / over + 8.0 * own.peak / (over * over),
        };
        let (mut a, mut b) = (before, last);
        let good = rest.iter().take(fall).enumerate().all(|(done, &sample)| {
            let c = sample * level(done, fall);
            let good = c.abs() <= most.peak
                && (c - b).abs() <= most.step
                && (c - 2.0 * b + a).abs() <= most.bend;
            (a, b) = (b, c);
            good
        });
        if good {
            break;
        }
        fall = (fall as f64 * f64::from(SHORTER)) as usize;
    }
    let only_last = fall < least;
    if only_last {
        fall = least;
    }
    for (done, sample) in rest.iter_mut().enumerate() {
        let wave = if only_last { last } else { *sample };
        *sample = if done < fall {
            wave * level(done, fall)
        } else {
            0.0
        };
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
    for at in look..line.len() {
        let next = line.get(..at).map_or(0.0, |known| {
            let taps = known.iter().rev().zip(&filter);
            taps.map(|(sample, tap)| sample * tap).sum()
        });
        if let Some(slot) = line.get_mut(at) {
            *slot = next;
        }
    }
}

#[cfg(test)]
mod tests;
