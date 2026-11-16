//! The ring between a lane's two streams, and what keeps it where it should be although the two
//! run on different clocks.
//!
//! # Two clocks
//!
//! On Linux both of a lane's nodes run in one graph cycle, on one clock, and the ring between them
//! holds a constant fill (`docs/spec/12-audio-io.md` §23). Here they do not: the output lane
//! captures the virtual device on that device's clock and plays to the speakers on theirs, and the
//! input lane records the microphone on its clock and plays into a cable on the cable's. Two
//! crystals a hundred parts per million apart move the fill by five frames a second at 48 kHz —
//! an underrun every few minutes, or a latency that grows without end. The original had the same
//! two clocks and answered with the drain-at-quarter rule and a silent truncation that dropped
//! audio (`sndDevicesDoCapture.cpp:262`, `sndDevicesDoPlayback.cpp:99-100`).
//!
//! # Drift control
//!
//! The render side does not take the ring a frame at a time: it reads it at a fractional
//! position that moves `1 + offset` input frames for every frame it plays, through a polyphase
//! windowed-sinc interpolator ([`FrameRing::pop_into`]). [`DriftControl`] sets the offset: a PI
//! controller on the ring's fill, low-passed, against [`Targets::goal`]. In steady state the
//! offset is the two clocks' difference itself — nearly constant, a few ppm of jitter — so the
//! fill stands still and nothing is ever skipped or repeated. The offset is held to
//! ±[`MAX_PPM`]; integration stops while it is held there in the direction of the error (no
//! wind-up).
//!
//! 1.0 did this with one frame skipped or stretched per write when the smoothed fill left a band:
//! at most about a hundred slips a second, which is about 2000 ppm at 48 kHz — clocks further
//! apart than that drifted on until the ring ran dry or overflowed, and every slip was a small
//! seam in the wave.
//!
//! The loop is critically damped (ζ = 1) and its natural frequency starts at
//! [`OMEGA_FAST`] — a clock mismatch of 5000 ppm moves the fill by under two milliseconds before
//! the integrator has caught it — and settles towards [`OMEGA_SLOW`] over [`ACQUIRE_SECONDS`], so
//! that once the mismatch is known, wake-up jitter barely moves the offset. The low-pass ahead of
//! it has a time constant of [`FILTER_SPAN`] over the natural frequency: far enough above the
//! loop not to cost it its margin, slow enough to average a period's jitter away. Where the ring
//! starts away from its goal — the start of a sound primed with a band to spare — the set point
//! starts at the fill it found and walks to the goal at no more than [`SLEW_PPM`], with the walk
//! fed forward: the pitch never moves by more than that for it.
//!
//! # What the fill is read as
//!
//! The fill read right after a write moves with the phase between the two streams' packets as
//! well as with the clocks: the capture side arrives a packet at a time, and the phase between
//! the two drifts slowly — at 100 ppm it takes a minute and a half to go round once — so no
//! smoothing short enough to follow the clocks averages it away. What the controller is given is
//! the ring's fill plus the frames the capture side has recorded since its last packet and not yet
//! delivered (the time since that packet, at the stream's rate) —
//! the fill a capture side that delivered frame by frame would show. The time is counted from when
//! the last packet was due rather than when it came ([`PacketClock`]: the lower envelope of the
//! arrivals), so that a packet's lateness is not taken for a fill. Its goal is the ring's target
//! and half a packet, so that the ring itself still swings about its target.
//!
//! # Jumps
//!
//! A ring that overflows — the render side stalled, a device that stopped taking frames — drops
//! its *oldest* frames, not the newest: what is played next is the newest audio, at the latency the
//! ring is meant to have, not the audio of a third of a second ago for minutes afterwards. It
//! drops them in one go, down to its landing fill ([`Targets::prime`]), and cross-fades from where
//! it was to where it lands over [`JUMP_FADE_FRAMES`] (equal power: the two are unrelated audio).
//! A fill that sits far above its goal ([`Targets::far`]) for [`FAR_HOLD_SECONDS`] — a stall that
//! recovered without overflowing, a burst of late packets that did not drain — is the same
//! backlog, and gets the same one jump rather than minutes of a drain at the clamp. While the
//! fill is that far up the controller holds still, so that it does not wind up on a backlog the
//! jump takes away.
//!
//! # A source that stops
//!
//! A loopback stream delivers no packets at all while nothing plays into the virtual device: not
//! silent ones — none. So the capture side of the output lane does not end a sound with silence,
//! as a PipeWire sink's graph does; it simply stops. Once it has delivered nothing for a while
//! ([`quiet_after`]: two packets, longer than a packet comes late, shorter than the ring's cushion)
//! the stream thread takes it that the source has stopped, and runs what the ring lacks through
//! the chain as silence ([`silence_lacking`]), so that the ring stands at its target after every
//! write, the chain rings out rather than being cut off, and nothing is counted as an underrun.
//! A source that comes back finds the ring at its fill, with nothing to prime again.
//!
//! That is the loopback's rule alone. A microphone never goes quiet that way: it delivers a packet
//! every period, silent or not, for as long as it runs, and a gap between two of them is late
//! data. Silence made up for it would be played ahead of the packets once they come — and they do
//! come — pushing the latency up by the gap each time; so the input lane never pads
//! ([`pads_silence`]), and a ring that a late microphone lets run dry is an underrun, counted.
//!
//! # Real-time rules
//!
//! Everything here runs on the lane's stream thread under MMCSS: the ring, the interpolator's
//! scratch and the cross-fade's tail are allocated once, when the stream is built, the
//! interpolator's table once per process, and nothing after that allocates, locks or panics.

use std::f64::consts::PI;
use std::sync::OnceLock;
use std::time::Duration;

use crossfx_core::DeviceDirection;

/// Half the interpolator's taps: it reads this many frames ahead of its position, and one fewer
/// behind.
pub(crate) const HALF_TAPS: usize = 16;

/// The interpolator's taps.
const TAPS: usize = 2 * HALF_TAPS;

/// Frames behind the read position the ring keeps out of the capture side's reach, for the
/// interpolator to read.
pub(crate) const HISTORY_FRAMES: usize = HALF_TAPS;

/// The phases the interpolator's table holds between two frames; it interpolates linearly between
/// two neighbouring phases, so the position is continuous.
const PHASES: usize = 512;

/// The Kaiser window's β: about 100 dB of stop band, a pass band flat to a part in 10⁵ up to
/// about 0.4 of the rate (19 kHz at 48 kHz), the transition centred on half the rate.
const KAISER_BETA: f64 = 10.0;

/// The largest correction, in parts per million, either way.
pub(crate) const MAX_PPM: f64 = 5_000.0;

/// [`MAX_PPM`] as a fraction.
const MAX_OFFSET: f64 = MAX_PPM * 1e-6;

/// How many frames a jump cross-fades over: 5.3 ms at 48 kHz.
pub(crate) const JUMP_FADE_FRAMES: usize = 256;

/// The loop's natural frequency at the stream's start, in radians a second.
pub(crate) const OMEGA_FAST: f64 = 1.0;

/// The loop's natural frequency once the clocks' difference is known, in radians a second.
pub(crate) const OMEGA_SLOW: f64 = 0.03;

/// How long the natural frequency takes to fall from [`OMEGA_FAST`] most of the way to
/// [`OMEGA_SLOW`]: the time constant of that fall, in seconds of playing with the fill held within
/// [`LOCKED_SECONDS`] of its set point and the offset short of the clamp.
pub(crate) const ACQUIRE_SECONDS: f64 = 8.0;

/// How near its set point the low-passed fill must be, in seconds of audio, for the loop to count as
/// holding it and narrow ([`ACQUIRE_SECONDS`]).
pub(crate) const LOCKED_SECONDS: f64 = 0.001;

/// The low-pass's time constant times the loop's natural frequency.
pub(crate) const FILTER_SPAN: f64 = 0.2;

/// The fastest the set point walks to the goal, as a rate offset in ppm.
pub(crate) const SLEW_PPM: f64 = 1_000.0;

/// How long the fill must sit above [`Targets::far`] before the ring jumps back.
pub(crate) const FAR_HOLD_SECONDS: f64 = 0.5;

/// The longest gap between two observations the controller integrates over: a thread that
/// stalled longer than this is not a measurement of the clocks.
const MAX_STEP_SECONDS: f64 = 0.25;

/// How many packets' worth of time the capture side may deliver nothing before its source is
/// taken to have stopped rather than to be late (module docs, "A source that stops").
pub(crate) const QUIET_PACKETS: u32 = 2;

/// The shortest such wait, whatever the packets.
pub(crate) const QUIET_FLOOR: Duration = Duration::from_millis(20);

/// Whether a lane's capture side can stop delivering because its source went quiet, and silence
/// is to be made up for it: the output lane's loopback only (module docs, "A source that stops").
pub(crate) const fn pads_silence(direction: DeviceDirection) -> bool {
    matches!(direction, DeviceDirection::Output)
}

/// How long the capture side of a lane whose packets are `packet` frames long at `rate` may
/// deliver nothing before its source is taken to have stopped: [`QUIET_PACKETS`] packets, and
/// never less than [`QUIET_FLOOR`] — or never, for a lane that does not pad ([`pads_silence`]).
pub(crate) fn quiet_after(
    direction: DeviceDirection,
    packet: usize,
    rate: u32,
) -> Option<Duration> {
    if !pads_silence(direction) {
        return None;
    }
    let packet_nanos = (packet as u64).saturating_mul(1_000_000_000) / u64::from(rate.max(1));
    Some(
        Duration::from_nanos(packet_nanos.saturating_mul(u64::from(QUIET_PACKETS)))
            .max(QUIET_FLOOR),
    )
}

/// How much silence the ring lacks, once its source has stopped, for the render side's next write
/// of `want` frames to leave it at its target ([`Targets::ring`]) — or, before it has been primed
/// (a sound shorter than the cushion), to reach the fill it is primed at ([`Targets::prime`]).
/// Nothing when what it holds is enough already.
pub(crate) fn silence_lacking(fill: usize, want: usize, targets: &Targets, primed: bool) -> usize {
    let goal = if primed {
        want + targets.ring
    } else {
        targets.prime()
    };
    goal.saturating_sub(fill)
}

/// When the capture side's packets were due, from when they came: the lower envelope of their
/// arrivals (module docs, "What the fill is read as").
///
/// A packet can come late — the thread woke late, the endpoint held it back to deliver it with
/// the next — but never early: it is not there before it has been recorded. So each packet is
/// expected a packet's length after the last one was due, at the capture side's rate as the drift
/// control knows it; one that comes no later than that is taken as due when it came, and one that
/// comes later moves the expectation only [`Self::CREEP`] of the way to it. What comes out is when
/// the packets were due, give or take the least lateness among them, whatever their jitter: the
/// frames in flight are then the time since, at the stream's rate.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PacketClock {
    /// When the latest packet was due, in seconds on the lane's own time line.
    due: Option<f64>,
}

impl PacketClock {
    /// How far towards a late packet's arrival the expectation moves.
    const CREEP: f64 = 0.05;

    /// Packets later than this many lengths: a gap, after which the expectation starts again.
    const GAP_PACKETS: f64 = 4.0;

    /// The most frames counted in flight, in packets: a packet held back and the one it comes
    /// with, and room to spare.
    const MOST_PACKETS: f64 = 4.0;

    /// A packet of `frames` came at `at`, from a capture side whose clock runs `ratio` times the
    /// render side's.
    pub(crate) fn arrived(&mut self, at: f64, frames: usize, rate: u32, ratio: f64) {
        let length = frames as f64 / (f64::from(rate.max(1)) * step_of(ratio));
        self.due = Some(match self.due {
            Some(due) => {
                let expected = due + length;
                if at <= expected || at - expected > Self::GAP_PACKETS * length {
                    at
                } else {
                    expected + Self::CREEP * (at - expected)
                }
            }
            None => at,
        });
    }

    /// The frames the capture side has recorded and not yet delivered at `now`, packets of
    /// `packet` frames at `rate`: none before the first packet, and never more than
    /// [`Self::MOST_PACKETS`].
    pub(crate) fn in_flight(&self, now: f64, packet: usize, rate: u32) -> f64 {
        self.due.map_or(0.0, |due| {
            ((now - due).max(0.0) * f64::from(rate)).min(Self::MOST_PACKETS * packet as f64)
        })
    }

    /// Forget the packets: the lane went idle, and its next sound starts a new count.
    pub(crate) const fn forget(&mut self) {
        self.due = None;
    }
}

/// Whether the render device ran out of what it was given before the lane came back to it: its
/// buffer found empty (`GetCurrentPadding` 0) at a write, while the lane is playing and primed.
///
/// WASAPI's shared mode tells a render client nothing of a glitch — no flag, no counter; the
/// audio engine plays silence for what it does not find. What it does tell is the padding, which
/// is what was written and not yet played: the stream's clock position caught up with the frames
/// written is the same fact. The lane keeps the buffer a period and a half full and the engine
/// takes a period on each pass, so a buffer seen empty is one a pass found short of a period —
/// the device played silence there — and a thread that came that late, never a ring that ran dry:
/// that is an underrun of its own, with the silence written into the buffer. A lane not primed
/// writes nothing (it is resyncing after an underrun) and one not playing has not started its
/// stream: neither is counted.
pub(crate) const fn device_starved(playing: bool, primed: bool, padding: usize) -> bool {
    playing && primed && padding == 0
}

/// The fills a lane's ring and its render buffer are held at, from the buffer setting's quantum
/// and the two streams' own packet sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Targets {
    /// The fill the ring is primed to before anything is played, and swings about afterwards.
    pub(crate) ring: usize,
    /// How far beyond [`Self::ring`] the start of a sound may be primed, rather than lose the
    /// start of the chain's fade in ([`FrameRing::prime`]).
    pub(crate) band: usize,
    /// How much the render stream's own buffer is kept holding: a period and a half, so a write
    /// that comes late by most of a period still finds the device something to play.
    pub(crate) padding: usize,
    /// The capture stream's packet, in frames.
    pub(crate) packet: usize,
    /// How far above [`Self::goal`] the fill counts as a backlog, for a jump rather than the
    /// drift control (module docs, "Jumps").
    pub(crate) far: usize,
}

impl Targets {
    /// The targets for a lane whose buffer setting asks for blocks of `quantum` frames, whose
    /// capture stream delivers packets of `packet` frames and whose render stream wakes every
    /// `period` frames.
    ///
    /// The block is the largest of the three, and the ring is primed to two of them: a block and a
    /// half, the Linux ring's cushion (`crate::engine`, `TARGET_FILL_HALF_QUANTA`), and half a block
    /// more for the packets' phase, which swings the fill by up to a packet either side of its
    /// target. A start keeps up to three quarters of a block beyond it; a backlog is a block more
    /// than that again — more than any start or any packet's phase leaves.
    pub(crate) fn new(quantum: usize, packet: usize, period: usize) -> Self {
        let block = quantum.max(packet).max(period).max(1);
        let band = block * 3 / 4;
        Self {
            ring: block * 2,
            band,
            padding: period.max(1) * 3 / 2,
            packet: packet.max(1),
            far: block + band,
        }
    }

    /// What the ring is filled to before the render stream plays anything: the ring's own target
    /// and the render buffer's, which the first write fills from it — so that once that write is
    /// made the ring stands at its target. A jump lands here too.
    pub(crate) const fn prime(&self) -> usize {
        self.ring + self.padding
    }

    /// What the drift control holds the fill and the frames in flight at ([`in_flight`]): the
    /// ring's target and half a packet, so that the ring itself swings about its target.
    pub(crate) const fn goal(&self) -> usize {
        self.ring + self.packet / 2
    }
}

/// The buffer setting's quantum at `rate`: [`crate::DEFAULT_QUANTUM_FRAMES`] at 48 kHz — the
/// `Normal` row of `docs/spec/12-audio-io.md` §24, ≈10.7 ms — and the same length of time at any
/// other rate.
pub(crate) fn quantum_frames(rate: u32) -> usize {
    let frames = u64::from(crate::DEFAULT_QUANTUM_FRAMES) * u64::from(rate)
        / u64::from(crate::DEFAULT_SAMPLE_RATE);
    usize::try_from(frames).map_or(crate::MAX_QUANTUM_FRAMES, |frames| {
        frames.clamp(1, crate::MAX_QUANTUM_FRAMES)
    })
}

/// The modified Bessel function of the first kind, order zero, by its series.
fn bessel_i0(x: f64) -> f64 {
    let quarter = x * x / 4.0;
    let (mut term, mut sum, mut k) = (1.0_f64, 1.0_f64, 1.0_f64);
    while term > sum * 1e-17 {
        term *= quarter / (k * k);
        sum += term;
        k += 1.0;
    }
    sum
}

/// The interpolator's impulse response `t` frames from its centre: a sinc cut at half the rate,
/// under a Kaiser window [`HALF_TAPS`] frames either side.
fn windowed_sinc(t: f64, window_norm: f64) -> f64 {
    let x = t / HALF_TAPS as f64;
    if x.abs() >= 1.0 {
        return 0.0;
    }
    let sinc = if t == 0.0 {
        1.0
    } else {
        (PI * t).sin() / (PI * t)
    };
    sinc * bessel_i0(KAISER_BETA * (1.0 - x * x).sqrt()) / window_norm
}

/// The interpolator's table: [`PHASES`] + 1 rows of [`TAPS`] coefficients, row `p` for a position
/// `p / PHASES` of a frame past the frame at tap `HALF_TAPS - 1`. The first and the last rows are
/// that frame and the next one exactly, and every row sums to one: a position on the sample grid
/// plays the frame there unchanged, and a constant stays the same constant.
///
/// Built once per process, the first time a ring is made, before any stream thread's loop.
fn table() -> &'static [f32] {
    static TABLE: OnceLock<Box<[f32]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let window_norm = bessel_i0(KAISER_BETA);
        let mut table = vec![0.0_f32; (PHASES + 1) * TAPS];
        let mut row = [0.0_f64; TAPS];
        for (phase, out) in table.as_chunks_mut::<TAPS>().0.iter_mut().enumerate() {
            if phase == 0 || phase == PHASES {
                row.fill(0.0);
                row[HALF_TAPS - 1 + phase / PHASES] = 1.0;
            } else {
                let fraction = phase as f64 / PHASES as f64;
                for (k, tap) in row.iter_mut().enumerate() {
                    *tap = windowed_sinc(k as f64 - (HALF_TAPS - 1) as f64 - fraction, window_norm);
                }
                let sum: f64 = row.iter().sum();
                for tap in &mut row {
                    *tap /= sum;
                }
            }
            for (slot, tap) in out.iter_mut().zip(row) {
                *slot = tap as f32;
            }
        }
        table.into_boxed_slice()
    })
}

/// The frames a position needs past its frame before it can be played: none beyond the frame
/// itself on the sample grid, where every other tap is zero, and the interpolator's look-ahead
/// anywhere between.
const fn needs(phase: f64) -> usize {
    if phase == 0.0 { 1 } else { HALF_TAPS + 1 }
}

/// Move a read position `step` input frames on.
fn advance(read: &mut usize, phase: &mut f64, step: f64) {
    let next = *phase + step;
    let whole = next.floor();
    *phase = next - whole;
    *read = read.wrapping_add(whole as usize);
}

/// The input frames taken for every frame played at `ratio`: one, give or take the correction,
/// held to ±[`MAX_PPM`]. Anything that is not a number plays unchanged.
fn step_of(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio.clamp(1.0 - MAX_OFFSET, 1.0 + MAX_OFFSET)
    } else {
        1.0
    }
}

/// A ring of interleaved `f32` frames between a lane's capture side and its render side, read at
/// a fractional position through an interpolator (module docs, "Drift control").
///
/// Both ends are on the lane's stream thread, so unlike the Linux ring (`crate::engine`'s
/// `SampleRing`, whose two ends are two nodes' callbacks) it needs no atomics: a plain buffer and
/// two free-running frame counters. Allocated once, never resized.
pub(crate) struct FrameRing {
    samples: Box<[f32]>,
    channels: usize,
    /// The frames `samples` has room for: a power of two.
    slots: usize,
    /// The most frames the ring holds: [`HISTORY_FRAMES`] fewer than its slots.
    capacity: usize,
    /// The frame the read position is in.
    read: usize,
    write: usize,
    /// How far past `read` the read position is, `0.0..1.0`.
    phase: f64,
    /// The input frames taken per frame played by the last read: what a jump's tail is read at.
    step: f64,
    /// The fill a jump lands at.
    landing: usize,
    /// One frame of the interpolator's output.
    frame: Box<[f32]>,
    coefficients: [f32; TAPS],
    /// A jump's tail: what would have been played next from where the ring stood.
    tail: Box<[f32]>,
    /// Frames of the tail still to cross-fade from.
    fade: usize,
    /// Frames of the tail the jump made.
    fade_len: usize,
    table: &'static [f32],
}

impl FrameRing {
    /// A ring of at least `capacity` frames of `channels` channels: its slots, with
    /// [`HISTORY_FRAMES`] more, rounded up to a power of two. A jump lands at half of it until
    /// [`Self::landing_at`] says otherwise.
    pub(crate) fn new(channels: usize, capacity: usize) -> Self {
        let channels = channels.max(1);
        let slots = (capacity.max(1) + HISTORY_FRAMES).next_power_of_two();
        let capacity = slots - HISTORY_FRAMES;
        Self {
            samples: vec![0.0; slots * channels].into_boxed_slice(),
            channels,
            slots,
            capacity,
            read: 0,
            write: 0,
            phase: 0.0,
            step: 1.0,
            landing: capacity / 2,
            frame: vec![0.0; channels].into_boxed_slice(),
            coefficients: [0.0; TAPS],
            tail: vec![0.0; JUMP_FADE_FRAMES * channels].into_boxed_slice(),
            fade: 0,
            fade_len: 0,
            table: table(),
        }
    }

    /// The fill a jump lands at: [`Targets::prime`] for a lane's ring.
    pub(crate) fn landing_at(mut self, landing: usize) -> Self {
        self.landing = landing.clamp(1, self.capacity);
        self
    }

    /// Frames waiting to be played.
    pub(crate) const fn len(&self) -> usize {
        self.write.wrapping_sub(self.read)
    }

    /// Whether nothing waits to be played.
    #[cfg(test)]
    pub(crate) const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The most frames the ring holds.
    #[cfg(test)]
    pub(crate) const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Forget everything waiting: a lane that went idle starts its next sound from an empty ring,
    /// on the sample grid, with silence behind it for the interpolator to read.
    pub(crate) fn clear(&mut self) {
        self.read = self.write;
        self.phase = 0.0;
        self.fade = 0;
        let mask = self.slots - 1;
        for back in 1..=HISTORY_FRAMES {
            let at = (self.read.wrapping_sub(back) & mask) * self.channels;
            if let Some(frame) = self.samples.get_mut(at..at + self.channels) {
                frame.fill(0.0);
            }
        }
    }

    /// Prime: with at least `target` frames waiting, drop the oldest of them until no more than
    /// `slack` frames beyond `target` are left, and say so.
    ///
    /// The fill a ring is primed at is the fill it keeps for as long as the two clocks agree, so
    /// a ring primed again after it ran dry (`slack` 0) is set to its target here, before anything
    /// is played, rather than left at whatever the last packet happened to bring — up to a packet
    /// more, which the drift control would then have to take back. Nothing is fading there: the
    /// sound stopped short, and starts again where it is.
    ///
    /// The start of a sound is another matter. The chain fades it in from silence, from the first
    /// frame of its first packet on, and the oldest frames are that fade's beginning: dropped, the
    /// device's first sample after the silence would come from part-way up it — a step of about
    /// −18 dB at 48 kHz with 10 ms periods, on every stream start and every sound after an idle
    /// second. So it keeps what it has up to the band (`slack` = [`Targets::band`]): a packet's
    /// worth over the target, at most, with the thread woken on time, which the drift control's
    /// set point walks back at no more than [`SLEW_PPM`].
    pub(crate) fn prime(&mut self, target: usize, slack: usize) -> bool {
        let Some(excess) = self.len().checked_sub(target) else {
            return false;
        };
        self.read = self.read.wrapping_add(excess.saturating_sub(slack));
        self.fade = 0;
        true
    }

    /// Append whole frames of interleaved samples. Returns how many frames were dropped to make
    /// room — the oldest, in one jump to the landing fill (module docs, "Jumps"): a render side
    /// that has stalled must not stall the capture side too, nor leave it a third of a second
    /// behind once it comes back.
    pub(crate) fn push(&mut self, samples: &[f32]) -> usize {
        let frames = samples.len() / self.channels;
        let mut skip = 0;
        let mut dropped = 0;
        if frames > self.capacity - self.len() {
            let excess = self.len() + frames - self.landing.min(self.capacity);
            let from_ring = excess.min(self.len());
            self.jump(from_ring);
            // A packet longer than the whole ring: its own oldest frames go too.
            skip = excess - from_ring;
            dropped = excess;
        }
        let mask = self.slots - 1;
        for (offset, frame) in samples
            .chunks_exact(self.channels)
            .skip(skip)
            .take(self.capacity)
            .enumerate()
        {
            let at = (self.write.wrapping_add(offset) & mask) * self.channels;
            if let Some(slot) = self.samples.get_mut(at..at + self.channels) {
                slot.copy_from_slice(frame);
            }
        }
        self.write = self
            .write
            .wrapping_add(frames.saturating_sub(skip).min(self.capacity));
        dropped
    }

    /// Jump back to the landing fill from a fill above it, dropping the oldest frames, and say how
    /// many: the drift control's "far above for long" (module docs, "Jumps").
    pub(crate) fn jump_to_landing(&mut self) -> usize {
        let excess = self.len().saturating_sub(self.landing);
        self.jump(excess);
        excess
    }

    /// Drop the oldest `frames` frames, after keeping what would have been played next from where
    /// the ring stood, at the speed it was read, for the next read to cross-fade from. A jump
    /// made before anything was played since the last one only drops more: the tail kept then is
    /// still what was playing, and the two are one jump to the ear.
    fn jump(&mut self, frames: usize) {
        if frames == 0 {
            return;
        }
        if self.fade > 0 && self.fade == self.fade_len {
            self.read = self.read.wrapping_add(frames.min(self.len()));
            return;
        }
        let (mut read, mut phase) = (self.read, self.phase);
        let mut made = 0;
        while made < JUMP_FADE_FRAMES && self.write.wrapping_sub(read) >= needs(phase) {
            self.render_frame(read, phase);
            let at = made * self.channels;
            if let Some(slot) = self.tail.get_mut(at..at + self.channels) {
                slot.copy_from_slice(&self.frame);
            }
            advance(&mut read, &mut phase, self.step);
            made += 1;
        }
        self.fade = made;
        self.fade_len = made;
        self.read = self.read.wrapping_add(frames.min(self.len()));
    }

    /// The interpolator's output at the position `phase` past frame `read`, into `self.frame`.
    fn render_frame(&mut self, read: usize, phase: f64) {
        let channels = self.channels;
        let mask = self.slots - 1;
        if phase == 0.0 {
            let at = (read & mask) * channels;
            if let Some(frame) = self.samples.get(at..at + channels) {
                self.frame.copy_from_slice(frame);
            }
            return;
        }
        let position = phase * PHASES as f64;
        let row = (position as usize).min(PHASES - 1);
        let along = (position - row as f64) as f32;
        let table = self.table;
        let (here, next) = (row * TAPS, (row + 1) * TAPS);
        if let (Some(here), Some(next)) =
            (table.get(here..here + TAPS), table.get(next..next + TAPS))
        {
            for ((coefficient, &a), &b) in self.coefficients.iter_mut().zip(here).zip(next) {
                *coefficient = a + (b - a) * along;
            }
        }
        self.frame.fill(0.0);
        let first = read.wrapping_sub(HALF_TAPS - 1);
        for (tap, &coefficient) in self.coefficients.iter().enumerate() {
            let at = (first.wrapping_add(tap) & mask) * channels;
            if let Some(input) = self.samples.get(at..at + channels) {
                for (sum, &sample) in self.frame.iter_mut().zip(input) {
                    *sum += coefficient * sample;
                }
            }
        }
    }

    /// Write `frames` frames into `out` — little-endian `f32`, interleaved, as the render buffer
    /// takes them — read from the ring `ratio` input frames to a frame played ([`step_of`]: within
    /// ±[`MAX_PPM`] of one). Returns how many frames had to be silence because the ring ran dry.
    ///
    /// The position carries on from one read to the next, its fraction too, so the wave is
    /// continuous whatever the ratio does between them. On the sample grid at a ratio of exactly
    /// one the frames come out exactly as they went in. A jump's tail, while there is one, is
    /// cross-faded out as the new position fades in.
    pub(crate) fn pop_into(&mut self, out: &mut [u8], frames: usize, ratio: f64) -> usize {
        let channels = self.channels;
        let (words, _) = out.as_chunks_mut::<{ size_of::<f32>() }>();
        let frames = frames.min(words.len() / channels);
        let step = step_of(ratio);
        self.step = step;
        let mut played = 0;
        for out in words.chunks_exact_mut(channels).take(frames) {
            if self.len() < needs(self.phase) {
                break;
            }
            self.render_frame(self.read, self.phase);
            if self.fade > 0 {
                let done = self.fade_len - self.fade;
                let along = (done + 1) as f32 / (self.fade_len + 1) as f32;
                let (fade_in, fade_out) = (along * std::f32::consts::FRAC_PI_2).sin_cos();
                let at = done * channels;
                if let Some(tail) = self.tail.get(at..at + channels) {
                    for (sample, &old) in self.frame.iter_mut().zip(tail) {
                        *sample = *sample * fade_in + old * fade_out;
                    }
                }
                self.fade -= 1;
            }
            for (word, &sample) in out.iter_mut().zip(self.frame.iter()) {
                *word = sample.to_le_bytes();
            }
            advance(&mut self.read, &mut self.phase, step);
            played += 1;
        }
        if played < frames {
            self.fade = 0;
            for word in words
                .iter_mut()
                .take(frames * channels)
                .skip(played * channels)
            {
                *word = 0.0_f32.to_le_bytes();
            }
        }
        frames - played
    }

    /// Take `frames` frames as [`Self::pop_into`] does, without computing them: for the
    /// simulations, whose minutes of clocks would take long to interpolate unoptimised.
    #[cfg(test)]
    pub(crate) fn discard(&mut self, frames: usize, ratio: f64) -> usize {
        let step = step_of(ratio);
        self.step = step;
        let mut played = 0;
        while played < frames && self.len() >= needs(self.phase) {
            advance(&mut self.read, &mut self.phase, step);
            played += 1;
        }
        if played < frames {
            self.fade = 0;
        }
        self.fade = self.fade.saturating_sub(played);
        frames - played
    }
}

/// Holds a ring's fill at its goal against the drift between two clocks (module docs, "Drift
/// control"): a PI controller on the low-passed fill, whose output is the rate offset the ring is
/// read at.
#[derive(Debug, Clone)]
pub(crate) struct DriftControl {
    rate: f64,
    goal: f64,
    far: f64,
    /// The fill, low-passed; `None` until the first observation since the ring was primed.
    filtered: Option<f64>,
    /// What the fill is held at: the goal, or on the way there from where the ring was primed.
    set_point: f64,
    /// The integral term: the clocks' difference, as far as it is known.
    integral: f64,
    /// The offset the ring is read at, a fraction: `ratio() - 1`.
    offset: f64,
    /// Seconds of observing since the stream began, for the natural frequency's fall.
    age: f64,
    /// How long the fill has been above `goal + far`.
    far_for: f64,
    jump: bool,
}

impl DriftControl {
    pub(crate) fn new(targets: &Targets, rate: u32) -> Self {
        Self {
            rate: f64::from(rate.max(1)),
            goal: targets.goal() as f64,
            far: targets.far as f64,
            filtered: None,
            set_point: targets.goal() as f64,
            integral: 0.0,
            offset: 0.0,
            age: 0.0,
            far_for: 0.0,
            jump: false,
        }
    }

    /// Start afresh from the next observation: the ring has just been primed again, or has
    /// jumped. What is known of the clocks — the integral — is kept, and the ring is read at it
    /// until then.
    pub(crate) fn reset(&mut self) {
        self.filtered = None;
        self.far_for = 0.0;
        self.jump = false;
        self.offset = self.integral;
    }

    /// The loop's natural frequency now.
    fn omega(&self) -> f64 {
        OMEGA_SLOW + (OMEGA_FAST - OMEGA_SLOW) * (-self.age / ACQUIRE_SECONDS).exp()
    }

    /// The fill — the ring's own and the frames in flight ([`PacketClock`]) — right after a write
    /// to the render stream, `elapsed` seconds after the last observation.
    pub(crate) fn observe(&mut self, fill: f64, elapsed: f64) {
        let dt = if elapsed.is_finite() {
            elapsed.clamp(0.0, MAX_STEP_SECONDS)
        } else {
            0.0
        };
        if fill > self.goal + self.far {
            // A backlog: for a jump, not for the loop to wind up on.
            self.far_for += dt;
            self.jump = self.far_for >= FAR_HOLD_SECONDS;
            return;
        }
        self.far_for = 0.0;
        let Some(filtered) = self.filtered else {
            self.filtered = Some(fill);
            self.set_point = fill;
            return;
        };
        let omega = self.omega();
        let filtered = filtered + (1.0 - (-dt * omega / FILTER_SPAN).exp()) * (fill - filtered);
        self.filtered = Some(filtered);
        // The set point walks to the goal, and the walk is fed forward.
        let before = self.set_point;
        let most = SLEW_PPM * 1e-6 * self.rate * dt;
        self.set_point += (self.goal - self.set_point).clamp(-most, most);
        let fed = if dt > 0.0 {
            (before - self.set_point) / dt / self.rate
        } else {
            0.0
        };
        // In seconds of audio: the loop's gains are then the same at every rate.
        let error = (filtered - self.set_point) / self.rate;
        let (proportional, integral) = (2.0 * omega, omega * omega);
        let wanted = proportional * error + self.integral + fed;
        let held = wanted.abs() >= MAX_OFFSET && wanted.signum() == error.signum();
        if !held {
            self.integral = (self.integral + integral * error * dt).clamp(-MAX_OFFSET, MAX_OFFSET);
        }
        // The loop narrows only while it holds the fill: one still pulling a start or a
        // mismatch in keeps the speed to finish.
        if !held && error.abs() < LOCKED_SECONDS {
            self.age += dt;
        }
        self.offset = (proportional * error + self.integral + fed).clamp(-MAX_OFFSET, MAX_OFFSET);
    }

    /// The input frames the ring is to be read at per frame played.
    pub(crate) fn ratio(&self) -> f64 {
        1.0 + self.offset
    }

    /// The rate offset, in ppm: positive when the capture side's clock runs fast.
    pub(crate) fn ppm(&self) -> f64 {
        self.offset * 1e6
    }

    /// The low-passed fill, as the loop sees it; the goal before the first observation.
    pub(crate) fn fill(&self) -> f64 {
        self.filtered.unwrap_or(self.goal)
    }

    /// Whether the fill has sat far above its goal long enough for the ring to jump back
    /// ([`FrameRing::jump_to_landing`], then [`Self::reset`]).
    pub(crate) const fn jump_due(&self) -> bool {
        self.jump
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples_of(bytes: &[u8]) -> Vec<f32> {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| f32::from_le_bytes(*word))
            .collect()
    }

    fn pop(ring: &mut FrameRing, frames: usize, ratio: f64) -> (Vec<f32>, usize) {
        let mut out = vec![0xAA_u8; frames * ring.channels * 4];
        let short = ring.pop_into(&mut out, frames, ratio);
        (samples_of(&out), short)
    }

    /// A deterministic number in `0.0..1.0` for `n` and `salt`: the simulations' jitter.
    fn noise(n: u64, salt: u64) -> f64 {
        let mut x =
            n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        x ^= x >> 33;
        x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        x ^= x >> 33;
        (x >> 11) as f64 / (1_u64 << 53) as f64
    }

    #[test]
    fn frames_come_out_in_the_order_they_went_in_across_the_wrap() {
        let mut ring = FrameRing::new(2, 8);
        assert_eq!(ring.capacity(), 16, "the slots less the history");
        for round in 0..40 {
            let block: Vec<f32> = (0..6).map(|i| (round * 10 + i) as f32).collect();
            assert_eq!(ring.push(&block), 0);
            assert_eq!(ring.len(), 3);
            let (out, short) = pop(&mut ring, 3, 1.0);
            assert_eq!(short, 0);
            assert_eq!(out, block, "round {round}: exactly, at a ratio of one");
            assert!(ring.is_empty());
        }
    }

    #[test]
    fn what_is_missing_is_silence_and_a_partial_frame_is_not_half_of_one() {
        let mut ring = FrameRing::new(1, 64);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0, 4.0]), 0);
        let (out, short) = pop(&mut ring, 6, 1.0);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 0.0, 0.0]);
        assert_eq!(short, 2);
        let mut stereo = FrameRing::new(2, 4);
        assert_eq!(stereo.push(&[1.0, 2.0, 3.0]), 0);
        assert_eq!(stereo.len(), 1);
        stereo.clear();
        assert!(stereo.is_empty());
        // Off the sample grid the interpolator needs its look-ahead: what lacks it is silence.
        let mut ring = FrameRing::new(1, 256);
        ring.push(&[0.5; 40]);
        let (_, short) = pop(&mut ring, 40, 1.0 + 1e-3);
        assert!(short >= HALF_TAPS - 1, "{short} frames short");
    }

    #[test]
    fn an_overflow_drops_the_oldest_frames_in_one_cross_faded_jump_to_the_landing() {
        let landing = 1000;
        let mut ring = FrameRing::new(1, 2048).landing_at(landing);
        let capacity = ring.capacity();
        let ramp = |from: usize, frames: usize| -> Vec<f32> {
            (from..from + frames).map(|i| i as f32).collect()
        };
        assert_eq!(ring.push(&ramp(0, capacity - 100)), 0);
        // A packet that does not fit: the ring jumps once, to the landing, and keeps the newest.
        let dropped = ring.push(&ramp(capacity - 100, 480));
        assert_eq!(dropped, capacity - 100 + 480 - landing);
        assert_eq!(ring.len(), landing);
        let (out, short) = pop(&mut ring, 600, 1.0);
        assert_eq!(short, 0);
        // The first frame is still nearly where the ring stood — the old position fading out —
        // and once the fade is over the newest audio plays exactly.
        assert!(out[0] < 50.0 + dropped as f32 * 0.01, "{}", out[0]);
        for (j, &sample) in out.iter().enumerate().skip(JUMP_FADE_FRAMES) {
            assert_eq!(sample, (dropped + j) as f32, "frame {j} after the jump");
        }
        // Every step through the fade is a small part of the jump: no click beyond the jump's
        // own cross-fade.
        let span = dropped as f32;
        for pair in out[..=JUMP_FADE_FRAMES].windows(2) {
            assert!((pair[1] - pair[0]).abs() <= span / 64.0, "{pair:?}");
        }
        // A packet longer than the whole ring keeps only its newest frames.
        let mut small = FrameRing::new(1, 48).landing_at(20);
        let dropped = small.push(&ramp(0, 100));
        assert_eq!((dropped, small.len()), (80, 20));
        let (out, _) = pop(&mut small, 20, 1.0);
        assert_eq!(
            out,
            ramp(80, 20),
            "no fade: nothing of the ring was left to fade from"
        );
    }

    #[test]
    fn a_ring_far_above_its_landing_jumps_back_once() {
        let mut ring = FrameRing::new(1, 16_384).landing_at(1744);
        ring.push(&vec![0.25; 9000]);
        assert_eq!(ring.jump_to_landing(), 9000 - 1744);
        assert_eq!(ring.len(), 1744);
        assert_eq!(ring.jump_to_landing(), 0, "at the landing: nothing to drop");
    }

    /// The interpolator's output against the sine it should reproduce, at the ratio `ratios`
    /// gives block by block: the RMS of the difference against a full-scale sine's, in dB.
    fn error_db(frequency: f64, rate: f64, ratios: &dyn Fn(usize) -> f64) -> f64 {
        let mut ring = FrameRing::new(1, 1 << 17);
        let input: Vec<f32> = (0..120_000)
            .map(|n| (2.0 * PI * frequency * n as f64 / rate).sin() as f32)
            .collect();
        ring.push(&input);
        let (block, blocks) = (480, 200);
        let mut position = 0.0_f64;
        let (mut error, mut counted) = (0.0_f64, 0_usize);
        for index in 0..blocks {
            let ratio = ratios(index);
            let (out, short) = pop(&mut ring, block, ratio);
            assert_eq!(short, 0);
            for &sample in &out {
                let ideal = (2.0 * PI * frequency * position / rate).sin();
                // The start reads silence behind the sine for the first taps.
                if position > 64.0 {
                    error += (f64::from(sample) - ideal).powi(2);
                    counted += 1;
                }
                position += ratio;
            }
        }
        let rms = (error / counted as f64).sqrt();
        20.0 * (rms / std::f64::consts::FRAC_1_SQRT_2).log10()
    }

    #[test]
    fn the_interpolator_keeps_its_errors_90_db_below_full_scale_up_to_16_khz_at_5000_ppm() {
        let mut worst = f64::MIN;
        for rate in [48_000.0, 44_100.0] {
            for frequency in [100.0, 1_000.0, 5_000.0, 10_000.0, 16_000.0] {
                for ppm in [5_000.0, -5_000.0, 1_000.0, 37.0] {
                    let ratio = 1.0 + ppm * 1e-6;
                    let db = error_db(frequency, rate, &|_| ratio);
                    worst = worst.max(db);
                    assert!(
                        db <= -90.0,
                        "{frequency} Hz at {rate} Hz, {ppm} ppm: THD+N {db:.1} dBFS"
                    );
                }
            }
        }
        println!("worst THD+N of the interpolator: {worst:.1} dBFS");
    }

    #[test]
    fn the_wave_stays_continuous_while_the_ratio_changes() {
        // A new ratio every block, all over the clamp: the error stays where a constant one's does.
        for frequency in [1_000.0, 16_000.0] {
            let db = error_db(frequency, 48_000.0, &|block| {
                1.0 + (noise(block as u64, 7) * 2.0 - 1.0) * MAX_OFFSET
            });
            assert!(db <= -90.0, "{frequency} Hz: {db:.1} dBFS");
        }
        // And a ratio past the clamp, or not a number, is held to it.
        assert_eq!(step_of(1.5), 1.0 + MAX_OFFSET);
        assert_eq!(step_of(0.5), 1.0 - MAX_OFFSET);
        assert_eq!(step_of(f64::NAN), 1.0);
    }

    #[test]
    fn at_a_ratio_of_one_on_the_grid_every_frame_comes_out_as_it_went_in() {
        let mut ring = FrameRing::new(6, 4096);
        let input: Vec<f32> = (0..6 * 3000)
            .map(|n| (noise(n as u64, 3) * 2.0 - 1.0) as f32)
            .collect();
        ring.push(&input);
        let mut out = Vec::new();
        for _ in 0..6 {
            let (block, short) = pop(&mut ring, 480, 1.0);
            assert_eq!(short, 0);
            out.extend(block);
        }
        assert_eq!(out, input[..out.len()], "bit for bit, six channels");
        // The table's first and last rows are the frame and the next one exactly; every row sums
        // to one.
        let table = table();
        for row in table.as_chunks::<TAPS>().0 {
            let sum: f64 = row.iter().map(|&c| f64::from(c)).sum();
            assert!((sum - 1.0).abs() < 1e-6, "{sum}");
        }
        assert_eq!(table[HALF_TAPS - 1], 1.0);
        assert_eq!(table[PHASES * TAPS + HALF_TAPS], 1.0);
    }

    #[test]
    fn the_start_of_a_sound_is_primed_whole_and_a_ring_that_ran_dry_is_set_to_its_target() {
        // FxSound Speakers to the Realtek speakers on this machine: 48 kHz, 10 ms packets and
        // periods. Primed at 1744 frames; four packets bring 1920.
        let targets = Targets::new(512, 480, 480);
        let prime = targets.prime();
        assert_eq!(prime, 1744);
        // A sound the chain fades in over 30 ms, from its first frame on.
        let fade: Vec<f32> = (0..4 * 480).map(|i| (i as f32 / 1440.0).min(1.0)).collect();
        assert!(
            !FrameRing::new(1, 4096).prime(prime, targets.band),
            "nothing to play yet"
        );
        let mut start = FrameRing::new(1, 4096);
        start.push(&fade);
        assert!(start.prime(prime, targets.band));
        assert_eq!(start.len(), fade.len(), "the start of the fade is kept");
        let (first, short) = pop(&mut start, targets.padding, 1.0);
        assert_eq!(short, 0);
        assert_eq!(
            first[0], 0.0,
            "the device's first sample is the fade's first"
        );
        // What the start of a sound keeps is inside the band, and short of a backlog.
        assert_eq!(start.len(), targets.ring + 176);
        assert!(start.len() + targets.packet < targets.goal() + targets.far);

        // A ring primed again after it ran dry is set to its target: nothing fades there.
        let mut dry = FrameRing::new(1, 4096);
        dry.push(&fade);
        assert!(dry.prime(prime, 0));
        assert_eq!(dry.len(), prime);
        let (first, _) = pop(&mut dry, 1, 1.0);
        assert_eq!(first[0], fade[176]);

        // A start that finds far more than the band — a thread woken late — keeps the band's
        // worth beyond the target, and no more.
        let mut late = FrameRing::new(1, 4096);
        late.push(&(0..3000).map(|i| i as f32).collect::<Vec<_>>());
        assert!(late.prime(prime, targets.band));
        assert_eq!(late.len(), prime + targets.band);
    }

    #[test]
    fn the_targets_hold_two_blocks_with_a_band_and_a_backlog_beyond_them() {
        let targets = Targets::new(512, 480, 480);
        assert_eq!(targets.ring, 1024);
        assert_eq!(targets.band, 384);
        assert_eq!(targets.padding, 720);
        assert_eq!(targets.packet, 480);
        assert_eq!(targets.far, 896);
        assert_eq!(targets.goal(), 1264);
        // A device with long periods sets the block.
        let bluetooth = Targets::new(512, 480, 1920);
        assert_eq!(bluetooth.ring, 3840);
        // The buffer setting's quantum is the same length of time at any rate.
        assert_eq!(quantum_frames(48_000), 512);
        assert_eq!(quantum_frames(96_000), 1024);
        assert_eq!(quantum_frames(44_100), 470);
        assert_eq!(quantum_frames(1_000_000), crate::MAX_QUANTUM_FRAMES);
    }

    #[test]
    fn a_quiet_source_is_made_up_to_the_ring_s_target_and_no_further_on_the_output_lane_only() {
        let targets = Targets::new(512, 480, 480);
        // Primed: enough for the write, and the ring at its target after it.
        assert_eq!(silence_lacking(544, 480, &targets, true), 480 + 1024 - 544);
        assert_eq!(silence_lacking(0, 480, &targets, true), 480 + 1024);
        assert_eq!(
            silence_lacking(4000, 480, &targets, true),
            0,
            "enough already"
        );
        // A sound shorter than the cushion, not yet primed: up to the fill the ring is primed at.
        assert_eq!(
            silence_lacking(300, 480, &targets, false),
            targets.prime() - 300
        );
        assert_eq!(silence_lacking(targets.prime(), 480, &targets, false), 0);
        // Two packets of silence before the source counts as stopped, and never less than 20 ms.
        let output = DeviceDirection::Output;
        assert_eq!(
            quiet_after(output, 480, 48_000),
            Some(Duration::from_millis(20))
        );
        assert_eq!(
            quiet_after(output, 960, 48_000),
            Some(Duration::from_millis(40))
        );
        assert_eq!(quiet_after(output, 128, 48_000), Some(QUIET_FLOOR));
        // A microphone is never quiet that way: a gap is late data.
        assert!(pads_silence(output));
        assert!(!pads_silence(DeviceDirection::Input));
        assert_eq!(quiet_after(DeviceDirection::Input, 480, 48_000), None);
    }

    #[test]
    fn the_device_is_starved_only_when_found_empty_while_playing_primed() {
        assert!(device_starved(true, true, 0));
        assert!(!device_starved(true, true, 1));
        assert!(!device_starved(false, true, 0), "not started yet");
        assert!(!device_starved(true, false, 0), "resyncing: an underrun's");
        // The frames in flight: the time since the last packet was due.
        let mut clock = PacketClock::default();
        assert_eq!(clock.in_flight(1.0, 480, 48_000), 0.0, "no packet yet");
        clock.arrived(1.0, 480, 48_000, 1.0);
        assert!((clock.in_flight(1.005, 480, 48_000) - 240.0).abs() < 1e-6);
        assert_eq!(
            clock.in_flight(9.0, 480, 48_000),
            4.0 * 480.0,
            "four packets at most"
        );
        // A packet 3 ms late is taken as due a little after its time, not when it came; one on
        // time after it is due when it came.
        clock.arrived(1.013, 480, 48_000, 1.0);
        let late = clock.in_flight(1.013, 480, 48_000);
        assert!((late - 0.95 * 144.0).abs() < 1e-6, "{late}");
        clock.arrived(1.020, 480, 48_000, 1.0);
        assert!(clock.in_flight(1.020, 480, 48_000).abs() < 1e-6);
        // After a gap it starts again from the packet that ends it.
        clock.arrived(2.0, 480, 48_000, 1.0);
        assert_eq!(clock.in_flight(2.0, 480, 48_000), 0.0);
        clock.forget();
        assert_eq!(clock.in_flight(3.0, 480, 48_000), 0.0);
    }

    #[test]
    fn the_control_holds_still_on_a_backlog_and_asks_for_one_jump() {
        let targets = Targets::new(512, 480, 480);
        let mut drift = DriftControl::new(&targets, 48_000);
        assert_eq!(drift.ratio(), 1.0, "nothing seen yet");
        let goal = targets.goal() as f64;
        // A ring filling a little faster than it is read: the control learns the difference.
        let mut fill = goal;
        for _ in 0..3000 {
            drift.observe(fill, 0.01);
            fill += 480.0 * (300e-6 - drift.ppm() * 1e-6);
        }
        let learned = drift.ppm();
        assert!((learned - 300.0).abs() < 15.0, "{learned} ppm");
        // A backlog: the control holds still rather than wind up, and asks for a jump after
        // half a second.
        for step in 0..60 {
            drift.observe(goal + targets.far as f64 + 5000.0, 0.01);
            assert_eq!(drift.jump_due(), step >= 49, "step {step}");
            assert_eq!(drift.ppm(), learned, "held");
        }
        drift.reset();
        assert!(!drift.jump_due());
        assert!(
            (drift.ppm() - learned).abs() < 15.0,
            "what is known of the clocks is kept: {} ppm",
            drift.ppm()
        );
    }

    /// A lane as the simulations run it.
    #[derive(Debug, Clone)]
    struct Scenario {
        /// How much faster the capture side's clock runs than the render side's.
        ppm: f64,
        packet: usize,
        period: usize,
        seconds: f64,
        direction: DeviceDirection,
        /// The most a packet is delivered late, in seconds.
        jitter: f64,
        /// Every so many packets, one is held back and comes with the next.
        burst_every: u64,
        /// The most the thread wakes late for an event, in seconds.
        wake_jitter: f64,
        /// The thread stalls from the first time for the second's length.
        stall: Option<(f64, f64)>,
        /// The capture side delivers nothing in this span: the loopback's application stopped, or
        /// the microphone's packets came late — all at once at its end.
        gap: Option<(f64, f64)>,
        /// Run real samples (a 1 kHz sine) through the interpolator, rather than only count.
        audio: bool,
    }

    impl Scenario {
        fn new(ppm: f64, packet: usize, period: usize, seconds: f64) -> Self {
            Self {
                ppm,
                packet,
                period,
                seconds,
                direction: DeviceDirection::Output,
                jitter: 0.003,
                burst_every: 0,
                wake_jitter: (period as f64 / 48_000.0 / 4.0).min(0.001),
                stall: None,
                gap: None,
                audio: false,
            }
        }
    }

    /// What one simulated run of a lane saw.
    #[derive(Debug, Default)]
    struct Run {
        underruns: usize,
        resyncs: usize,
        /// Writes that found the device empty ([`device_starved`]).
        starved: usize,
        /// Device passes that found less than a period: what the device really played short.
        glitches: usize,
        jumps: usize,
        /// When each jump was made, and the ring's fill before it.
        jumped_at: Vec<(f64, usize)>,
        dropped: usize,
        /// Frames of silence made up for a source that had stopped.
        synthesized: usize,
        /// Every observation: its time, the low-passed fill less the goal, the offset in ppm, the
        /// ring's own fill.
        seen: Vec<(f64, f64, f64, usize)>,
        steepest: f32,
    }

    impl Run {
        /// The observations from `from` on.
        fn after(&self, from: f64) -> impl Iterator<Item = &(f64, f64, f64, usize)> {
            self.seen.iter().filter(move |seen| seen.0 >= from)
        }

        /// The first time from which the fill stays within `fill` frames of its goal and the
        /// offset within `ppm` of `true_ppm`.
        fn converged(&self, fill: f64, true_ppm: f64, ppm: f64) -> Option<f64> {
            let mut since = None;
            for &(t, error, offset, _) in &self.seen {
                if error.abs() <= fill && (offset - true_ppm).abs() <= ppm {
                    since.get_or_insert(t);
                } else {
                    since = None;
                }
            }
            since
        }

        /// The mean and the standard deviation of the offset from `from` on.
        fn ppm_spread(&self, from: f64) -> (f64, f64) {
            let values: Vec<f64> = self.after(from).map(|seen| seen.2).collect();
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            let variance =
                values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64;
            (mean, variance.sqrt())
        }
    }

    /// A lane's capture side delivering packets on a clock `ppm` fast, late by up to `jitter` and
    /// now and then two at once, against a render device that takes a period at every pass of its
    /// own clock and wakes the thread for it, late by up to `wake_jitter`; and the stream thread's
    /// render step at every wake, as `super::super::stream`'s `Pump::render` makes it — the
    /// starvation check, the silence for a quiet loopback, the priming, the jump, the write and the
    /// observation of the fill with the frames in flight.
    fn simulate(scenario: &Scenario) -> Run {
        const RATE: u32 = 48_000;
        let fs = f64::from(RATE);
        let Scenario {
            ppm,
            packet,
            period,
            seconds,
            direction,
            jitter,
            burst_every,
            wake_jitter,
            stall,
            gap,
            audio,
        } = scenario.clone();
        let targets = Targets::new(quantum_frames(RATE), packet, period);
        let mut ring = FrameRing::new(1, crate::RING_CAPACITY_FRAMES - HISTORY_FRAMES)
            .landing_at(targets.prime());
        let mut drift = DriftControl::new(&targets, RATE);
        let quiet = quiet_after(direction, packet, RATE).map(|quiet| quiet.as_secs_f64());
        let capture_every = packet as f64 / (fs * (1.0 + ppm * 1e-6));
        let render_every = period as f64 / fs;
        let buffer = 4 * period;
        // When packet `n` would be read: the end of its recording, late by its jitter, and now
        // and then held back to come with the next one.
        let nominal = |n: u64| {
            let mut at = (n + 1) as f64 * capture_every + jitter * noise(n, 1);
            if burst_every > 0 && n.is_multiple_of(burst_every) {
                at += capture_every;
            }
            at
        };
        // A loopback's packets in the gap never come; a microphone's come at its end.
        let lost = |at: f64| {
            direction == DeviceDirection::Output
                && gap.is_some_and(|(from, to)| (from..to).contains(&at))
        };
        let ready = |n: u64| {
            let at = nominal(n).max(if n > 0 { nominal(n - 1) } else { 0.0 });
            match gap {
                Some((from, to))
                    if direction == DeviceDirection::Input && (from..to).contains(&at) =>
                {
                    to
                }
                _ => at,
            }
        };
        let stalled = |t: f64| match stall {
            Some((from, length)) if (from..from + length).contains(&t) => from + length,
            _ => t,
        };
        let mut run = Run::default();
        let silence = vec![0.0_f32; crate::RING_CAPACITY_FRAMES];
        let mut block = vec![0.0_f32; packet];
        let mut out = vec![0_u8; 4 * buffer];
        let mut produced = 0_usize;
        // The next packet to be drained, and the next whose event wakes the thread.
        let (mut next_ready, mut next_wake) = (0_u64, 0_u64);
        let mut render_wakes = std::collections::VecDeque::new();
        let mut next_pass: Option<f64> = None;
        let mut padding = 0_usize;
        let (mut playing, mut primed, mut sounding) = (false, false, false);
        let mut last_packet = 0.0_f64;
        let mut last_observe = 0.0_f64;
        let mut clock = PacketClock::default();
        let mut overflow = 0_usize;
        let mut last: Option<f32> = None;
        loop {
            let capture_wake = ready(next_wake) + wake_jitter * noise(next_wake, 2);
            let render_wake = render_wakes.front().copied().unwrap_or(f64::MAX);
            let pass = next_pass.unwrap_or(f64::MAX);
            let t = capture_wake.min(render_wake).min(pass);
            if t >= seconds {
                break;
            }
            if t == pass {
                // The device's engine takes a period, or plays silence for what it lacks.
                if padding >= period {
                    padding -= period;
                } else {
                    padding = 0;
                    run.glitches += 1;
                }
                let wake = t + wake_jitter * noise(t.to_bits(), 3);
                let at = render_wakes.partition_point(|&queued| queued <= wake);
                render_wakes.insert(at, wake);
                next_pass = Some(t + render_every);
                continue;
            }
            if t == render_wake {
                render_wakes.pop_front();
            } else {
                next_wake += 1;
            }
            let now = stalled(t);
            if now > t {
                // The thread is stalled: it takes this wake once the stall is over, in its turn
                // with the device's passes meanwhile.
                let at = render_wakes.partition_point(|&wake| wake <= now);
                render_wakes.insert(at, now);
                continue;
            }
            // Every packet there is, through the chain (here: as it is) into the ring.
            while ready(next_ready) <= now {
                let at = nominal(next_ready);
                next_ready += 1;
                if lost(at) {
                    continue;
                }
                for (offset, sample) in block.iter_mut().enumerate() {
                    *sample = if audio {
                        (2.0 * PI * 1000.0 * (produced + offset) as f64 / fs).sin() as f32
                    } else {
                        0.0
                    };
                }
                produced += packet;
                overflow += ring.push(&block);
                last_packet = now;
                clock.arrived(now, packet, RATE, drift.ratio());
            }
            // The render step.
            if overflow > 0 {
                // The rest of the backlog goes in the same jump (`Pump::settle_overflow`).
                let dropped = overflow + ring.jump_to_landing();
                run.jumps += 1;
                run.jumped_at.push((now, ring.len() + dropped));
                run.dropped += dropped;
                drift.reset();
                overflow = 0;
            }
            if device_starved(playing, primed, padding) {
                run.starved += 1;
            }
            let want = targets
                .padding
                .saturating_sub(padding)
                .min(buffer - padding);
            let is_quiet = quiet.is_some_and(|quiet| now - last_packet >= quiet);
            if is_quiet {
                let lacking = silence_lacking(ring.len(), want, &targets, primed);
                ring.push(&silence[..lacking]);
                run.synthesized += lacking;
                // A ring kept at its target with silence says nothing of the clocks.
                drift.reset();
            }
            if !primed {
                let slack = if sounding { 0 } else { targets.band };
                if !ring.prime(targets.prime(), slack) {
                    continue;
                }
                primed = true;
                sounding = true;
                drift.reset();
            }
            if drift.jump_due() {
                let dropped = ring.jump_to_landing();
                if dropped > 0 {
                    run.jumps += 1;
                    run.jumped_at.push((now, ring.len() + dropped));
                    run.dropped += dropped;
                }
                drift.reset();
            }
            if want == 0 {
                continue;
            }
            let short = if audio {
                let short = ring.pop_into(&mut out[..want * 4], want, drift.ratio());
                for word in out[..want * 4].as_chunks::<4>().0 {
                    let sample = f32::from_le_bytes(*word);
                    if let Some(previous) = last {
                        run.steepest = run.steepest.max((sample - previous).abs());
                    }
                    last = Some(sample);
                }
                short
            } else {
                ring.discard(want, drift.ratio())
            };
            padding += want;
            if !playing {
                playing = true;
                next_pass = Some(now + render_every);
            }
            if short > 0 {
                run.underruns += short;
                run.resyncs += 1;
                primed = false;
                last = None;
                continue;
            }
            if !is_quiet {
                let fill = ring.len() as f64 + clock.in_flight(now, packet, RATE);
                drift.observe(fill, now - last_observe);
                last_observe = now;
                run.seen.push((
                    now,
                    drift.fill() - targets.goal() as f64,
                    drift.ppm(),
                    ring.len(),
                ));
            }
        }
        run
    }

    #[test]
    fn the_drift_control_locks_onto_clocks_up_to_4900_ppm_apart_and_then_holds_still() {
        let mut slowest = 0.0_f64;
        let mut noisiest = 0.0_f64;
        for (packet, period) in [(480, 480), (441, 480), (144, 960), (960, 144)] {
            for (ppm, direction) in [0.0, 100.0, -100.0, 1000.0, -1000.0, 4900.0, -4900.0]
                .into_iter()
                .flat_map(|ppm| DeviceDirection::ALL.map(|direction| (ppm, direction)))
            {
                let mut scenario = Scenario::new(ppm, packet, period, 150.0);
                scenario.direction = direction;
                if direction == DeviceDirection::Input {
                    // A microphone's packets now and then two at once.
                    (scenario.jitter, scenario.burst_every) = (0.002, 37);
                }
                let run = simulate(&scenario);
                let case = format!(
                    "{} lane, {ppm} ppm, packets of {packet}, periods of {period}",
                    direction.key()
                );
                let targets = Targets::new(512, packet, period);
                assert_eq!(run.underruns, 0, "{case}: the ring ran dry");
                assert_eq!(run.glitches, 0, "{case}: the device ran dry");
                assert_eq!(run.starved, 0, "{case}: counted a starved device");
                assert_eq!(run.jumps, 0, "{case}: the ring overflowed or jumped");
                // Locked: the fill within a sixth of a packet of its goal and the offset within
                // 30 ppm of the clocks' difference, from then on.
                let converged = run
                    .converged(packet as f64 / 6.0 + 16.0, ppm, 30.0)
                    .unwrap_or(f64::MAX);
                // Near the clamp only its last 100 ppm are left to pull the start's error back in,
                // five frames a second: a minute or so to lock.
                let limit = if ppm.abs() > 2000.0 { 90.0 } else { 30.0 };
                let worst = run.after(limit).fold((0.0_f64, 0.0_f64), |(e, p), seen| {
                    (e.max(seen.1.abs()), p.max((seen.2 - ppm).abs()))
                });
                assert!(
                    converged < limit,
                    "{case}: locked only at {converged:.1} s; after that up to {:.0} frames \
                     and {:.1} ppm off",
                    worst.0,
                    worst.1
                );
                slowest = slowest.max(converged);
                // Once locked: the ring well clear of empty and of a backlog.
                let lowest = run.after(converged).map(|seen| seen.3).min().unwrap_or(0);
                let highest = run.after(converged).map(|seen| seen.3).max().unwrap_or(0);
                assert!(lowest > HALF_TAPS, "{case}: the ring fell to {lowest}");
                assert!(
                    highest < targets.goal() + targets.far,
                    "{case}: the ring rose to {highest}"
                );
                // In steady state the offset is the clocks' difference, nearly constant.
                let (mean, spread) = run.ppm_spread(110.0);
                assert!(
                    (mean - ppm).abs() < 15.0,
                    "{case}: {mean:.1} ppm on average"
                );
                assert!(
                    spread < 10.0,
                    "{case}: the offset wanders by {spread:.1} ppm"
                );
                noisiest = noisiest.max(spread);
                let error = run
                    .after(110.0)
                    .map(|seen| seen.1.abs())
                    .fold(0.0, f64::max);
                println!(
                    "{case}: locked at {converged:.1} s; from 110 s {:+.1} ppm off, spread \
                     {spread:.2} ppm, fill within {error:.1} frames, ring {lowest}..{highest}",
                    mean - ppm
                );
                assert!(
                    error < packet as f64 / 8.0 + 16.0,
                    "{case}: the fill {error:.0} frames off its goal"
                );
            }
        }
        println!("locked within {slowest:.1} s, offset spread at most {noisiest:.2} ppm");
    }

    #[test]
    fn clocks_hundreds_of_ppm_apart_play_without_a_gap_or_a_click() {
        for (ppm, packet, period) in [(300.0, 480, 480), (-300.0, 441, 480), (-200.0, 480, 1056)] {
            let mut scenario = Scenario::new(ppm, packet, period, 20.0);
            scenario.audio = true;
            let run = simulate(&scenario);
            let case = format!("{ppm} ppm, packets of {packet}, periods of {period}");
            assert_eq!(run.underruns, 0, "{case}: the ring ran dry");
            assert_eq!(run.glitches, 0, "{case}: the device ran dry");
            // A 1 kHz sine's steepest step between two samples — played up to the clamp's 0.5 %
            // faster — and no step beyond it: nothing was skipped or repeated.
            let slope = (2.0 * PI * 1000.0 / 48_000.0) as f32;
            assert!(
                run.steepest <= slope * (1.0 + MAX_OFFSET as f32) * 1.0001,
                "{case}: a step of {} against the sine's {slope}",
                run.steepest
            );
        }
    }

    #[test]
    fn a_loopback_source_that_stops_is_made_up_with_silence_and_one_that_comes_back_plays_on() {
        // The application stops its stream at 10 s, and the loopback delivers nothing until it
        // starts another half a second later.
        for (ppm, packet, period) in [(0.0, 480, 480), (150.0, 441, 480), (-150.0, 480, 1056)] {
            let case = format!("{ppm} ppm, packets of {packet}, periods of {period}");
            let mut scenario = Scenario::new(ppm, packet, period, 40.0);
            scenario.gap = Some((10.0, 10.5));
            let run = simulate(&scenario);
            assert_eq!(
                run.underruns, 0,
                "{case}: the end of a sound is no underrun"
            );
            assert_eq!(run.glitches, 0, "{case}: the device ran dry");
            // Half a second of it, give or take the cushion: what the device played meanwhile.
            let gap = 48_000 / 2;
            assert!(
                run.synthesized.abs_diff(gap) <= 2 * 1056,
                "{case}: {} frames of silence for a gap of {gap}",
                run.synthesized
            );
            let targets = Targets::new(512, packet, period);
            let lowest = run.after(1.0).map(|seen| seen.3).min().unwrap_or(0);
            assert!(lowest > 0, "{case}: the ring emptied");
            assert_eq!(run.jumps, 0, "{case}");
            let error = run.after(30.0).map(|seen| seen.1.abs()).fold(0.0, f64::max);
            assert!(
                error < targets.packet as f64 / 6.0 + 16.0,
                "{case}: {error:.0} frames off the goal once the source came back"
            );
        }
    }

    #[test]
    fn a_microphone_that_comes_late_is_never_made_up_with_silence() {
        // The microphone's packets stop for a fifth of a second and then come all at once: late
        // data, not a quiet source. The ring runs dry and says so; nothing is invented.
        let mut scenario = Scenario::new(80.0, 480, 480, 40.0);
        scenario.direction = DeviceDirection::Input;
        scenario.gap = Some((10.0, 10.2));
        let run = simulate(&scenario);
        assert_eq!(run.synthesized, 0, "a microphone is never padded");
        assert!(
            run.underruns > 0,
            "a ring a late microphone ran dry is an underrun"
        );
        assert_eq!(run.resyncs, 1);
        // And once the packets come, the lane is back at its goal.
        let error = run.after(30.0).map(|seen| seen.1.abs()).fold(0.0, f64::max);
        assert!(error < 100.0, "{error:.0} frames off the goal");
        // The same lane on time pads nothing either, and never runs dry.
        let mut scenario = Scenario::new(80.0, 480, 480, 20.0);
        scenario.direction = DeviceDirection::Input;
        let run = simulate(&scenario);
        assert_eq!((run.synthesized, run.underruns), (0, 0));
    }

    #[test]
    fn a_late_thread_is_counted_as_a_starved_device_not_as_an_underrun() {
        // The thread wakes 25 ms late once: the device's period and a half of cushion is gone.
        let mut scenario = Scenario::new(50.0, 480, 480, 20.0);
        scenario.stall = Some((8.0, 0.025));
        let run = simulate(&scenario);
        assert!(run.glitches >= 1, "the device ran dry");
        assert_eq!(run.starved, 1, "counted, once");
        assert_eq!(run.underruns, 0, "the ring had the frames all along");
        assert_eq!(run.jumps, 0, "25 ms is no backlog");
    }

    #[test]
    fn a_stall_that_recovers_jumps_back_to_the_goal_at_once_rather_than_draining_for_minutes() {
        // The thread stalls for 150 ms and comes back to 7200 frames more than it left.
        let mut scenario = Scenario::new(50.0, 480, 480, 30.0);
        scenario.stall = Some((10.0, 0.15));
        let run = simulate(&scenario);
        let targets = Targets::new(512, 480, 480);
        assert_eq!(run.jumps, 1, "one jump: {:?}", run.jumped_at);
        assert!(run.dropped > 5000, "{} frames dropped", run.dropped);
        assert_eq!(run.underruns, 0);
        assert_eq!(
            run.starved, 1,
            "the device ran dry while the thread stalled"
        );
        // Within a second of the stall the ring is back within reach of its goal, for good.
        let back = run
            .after(10.15)
            .find(|seen| seen.3.abs_diff(targets.ring) < targets.band)
            .map_or(f64::MAX, |seen| seen.0);
        assert!(back < 11.2, "back at {back:.2} s");
        let highest = run.after(11.2).map(|seen| seen.3).max().unwrap_or(0);
        assert!(highest < targets.goal() + targets.far, "{highest}");

        // A stall long enough to overflow the ring: the oldest frames go at once, in one jump.
        let mut scenario = Scenario::new(50.0, 480, 480, 30.0);
        scenario.stall = Some((10.0, 0.5));
        let run = simulate(&scenario);
        assert_eq!(run.jumps, 1, "one jump: {:?}", run.jumped_at);
        assert!(run.dropped > 16_000, "{} frames dropped", run.dropped);
        assert_eq!(run.underruns, 0);
        let highest = run.after(10.6).map(|seen| seen.3).max().unwrap_or(0);
        assert!(highest < targets.goal() + targets.far, "{highest}");
    }
}
