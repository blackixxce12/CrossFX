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
//! controller on the ring's fill, low-passed, against a set point near [`Targets::goal`]. In
//! steady state the offset is the two clocks' difference itself — nearly constant, a few ppm of jitter — so the
//! fill stands still and nothing is ever skipped or repeated. The offset is held to
//! ±[`MAX_PPM`]; integration stops while it is held there in the direction of the error (no
//! wind-up).
//!
//! 1.0 did this with one frame skipped or stretched per write when the smoothed fill left a band:
//! at most about a hundred slips a second, which is about 2000 ppm at 48 kHz — clocks further
//! apart than that drifted on until the ring ran dry or overflowed, and every slip was a small
//! seam in the wave.
//!
//! The loop is critically damped (ζ = 1). On the microphone's lane and the echo canceller's far end
//! ([`DriftControl::new`]) its natural frequency starts at [`OMEGA_FAST`] — a clock mismatch of 5000 ppm moves the fill by under two milliseconds before
//! the integrator has caught it — and settles towards [`OMEGA_SLOW`] over [`ACQUIRE_SECONDS`], so
//! that once the mismatch is known, wake-up jitter barely moves the offset. The low-pass ahead of
//! it has a time constant of [`FILTER_SPAN`] over the natural frequency: far enough above the
//! loop not to cost it its margin, slow enough to average a period's jitter away.
//!
//! The set point is not held to the goal. A ring primed, landed from a jump or come back from a
//! quiet spell is held where it is found when that is within [`Targets::tolerance`] of the goal:
//! the packets' phase alone moves the fill by half a packet either way, and is no reason to move
//! the pitch. Found further off — the start of a sound primed with a band to spare — the set point
//! walks into that region over [`WALK_SECONDS`], never faster than [`SLEW_PPM`], with the walk
//! fed forward: the pitch never moves by more than that for it.
//!
//! # Holding the pitch
//!
//! People listen to the output lane, and a change of speed of 100 ppm within a tenth of a second
//! can be measured in what it plays. So its loop is a calm one ([`DriftControl::calm`]): the
//! pitch counts, not how soon the fill is back where it was.
//!
//! * Its natural frequency starts at [`OMEGA_START`]. Clocks tens of ppm apart move the fill by a
//!   few frames until the loop has learned them; only when the fill runs away from its set point
//!   ([`HURRY_FROM`]) does the loop hurry, up to [`OMEGA_FAST`], before the ring runs dry.
//! * As it narrows, and when it starts afresh, the integral takes over what the error's share of
//!   the offset was: the offset stays, and what is known of the clocks is not learned twice.
//! * The region its set point may stay in reaches as high as the start of a sound is primed
//!   ([`Targets::whole_start`]), and from outside it the set point strolls in, at no more than
//!   [`STROLL_PPM`] — except from below the lift, where the ring could run dry.
//! * A step of the fill is no drift: next section.
//!
//! # Steps
//!
//! Clocks drift; a fill that moves by milliseconds at once was moved by something else: the
//! capture side's engine hands its packets over a packet earlier or later from now on, or the
//! device's passes shifted at a hiccup of the engine's. The sound's latency is as it was before, or
//! changed for good, and pulling the fill back would only bend the pitch for a minute. So a calm
//! loop holds still while the fill stands off where it stood by [`STEP_SECONDS`] or more — and by
//! [`STEP_JITTERS`] times its usual jitter — and once it has for [`STEP_HOLD_SECONDS`], the set point
//! and the low-pass move along ([`DriftControl::stepped`]).
//!
//! # What the fill is read as
//!
//! The fill read right after a write moves with the phase between the two streams' packets as
//! well as with the clocks: the capture side arrives a packet at a time, and the phase between
//! the two drifts slowly — at 100 ppm it takes a minute and a half to go round once — so no
//! smoothing short enough to follow the clocks averages it away. What the controller is given is
//! the ring's fill plus the frames the capture side has recorded since its last packet and not yet
//! delivered (the time since that packet, at the stream's rate) — the fill a capture side that
//! delivered frame by frame would show. The time is counted from when the last packet was due
//! rather than when it came ([`PacketClock`]: the lower envelope of the arrivals, or of the
//! capture stream's time stamps where it gives them), so that a packet's lateness is not taken for
//! a fill; and it is counted to the render device's last pass rather than to the wake that writes
//! (the lower envelope of the wakes that found a period taken), so that the wake's lateness is not
//! either — the frames in flight are fewer than none when a packet came between the two. The
//! goal is the ring's target and half a packet, so that the ring itself still swings about its
//! target.
//!
//! # Stamps ahead of their packets
//!
//! A packet cannot come before it has been recorded, unless the device is a virtual one: its
//! engine hands a loopback's packets over before the device plays them, 20 to 36 ms before on the
//! FxSound device, and now and then two at once, the second a packet early. Their stamps say when
//! the device plays them, on a straight line within half a millisecond, while the arrivals' lower
//! envelope jumps by a packet whenever an early one enters or leaves its window. So the output
//! lane reads a stamp ahead of now against the lead most packets come with ([`Lead`]): a packet is
//! due at its stamp less the lead. A single packet that comes early or late does not change that.
//! When the engine moves all of them, which 12 of 16 packets tell, the packets are due that much
//! earlier or later from then on ([`PacketClock::shift`]) and the set point moves with them: the
//! offset does not. After a tenth of a second without a packet, by the arrivals and the stamps both,
//! the engine may have started again, and the next packet alone gives the lead — the newest, if
//! several waited. A single stamp off the line of the others is left out
//! (`super::pump`, `LaneRing::due_by`).
//!
//! The microphone's lane and the far end are given no stamp ahead of now (`super::stream`).
//!
//! # Packets that come in bursts
//!
//! Some capture sides deliver several packets at once. The fill with the frames in flight stays
//! smooth, but the ring itself falls by a burst before the next comes, and from three packets at a
//! time on a set point near the goal lets it run dry. So the stream thread counts the packets the
//! capture side brings at each wake ([`DriftControl::delivered`]), and once every one of
//! the last [`LIFT_WINDOWS`] windows of [`LIFT_WINDOW_SECONDS`] saw `K` at once, the set point is
//! never below [`Targets::lift`] of `K`: at the worst phase, so that the lift does not follow the
//! phase. A ring about to be primed takes the latest `K` at once
//! ([`DriftControl::adopt_lately`]). A capture side read by polling is counted the same way: its
//! packets come at the render side's wakes, and what one read brings is what the ring has to last
//! on until the next. The lane makes room for bursts of up to [`PacketClock::BURST_SECONDS`],
//! however many packets they hold.
//!
//! # Jumps
//!
//! A ring that overflows — the render side stalled, a device that stopped taking frames — drops
//! its *oldest* frames, not the newest: what is played next is the newest audio, at the latency the
//! ring is meant to have, not the audio of a third of a second ago for minutes afterwards. It
//! drops them in one go, down to where the drift control holds the fill
//! ([`DriftControl::target_fill`], with the frames in flight), and cross-fades from where it was
//! to where it lands over [`JUMP_FADE_FRAMES`] (equal power: the two are unrelated audio). A fill
//! that sits far above the set point's region ([`Targets::far`]) for [`FAR_HOLD_SECONDS`] — a
//! backlog that did not drain — gets the same one jump rather than minutes of a drain at the
//! clamp, and so does the latency a starved render device's silence left (`super::pump`). While
//! the fill is that far up the controller holds still, so that it does not wind up on a backlog
//! the jump takes away. A ring found above that region when the controller starts afresh after a
//! starvation — or after a pause, above what the silence cut out took ("A source that stops") —
//! jumps at once ([`DriftControl::reset`]); a calm loop's, only from [`Targets::tolerance`] above it.
//! Every jump is counted.
//!
//! What a device that started late left in the ring is the beginning of a sound, and is not jumped
//! over: short cuts where the sound goes on as it does ([`FrameRing::shorten`]) take it back
//! (`super::pump`, "A device that starts late").
//!
//! # A source that stops
//!
//! A loopback stream delivers no packets at all while nothing plays into the virtual device: not
//! silent ones — none. So the capture side of the output lane does not end a sound with silence,
//! as a PipeWire sink's graph does; it simply stops. Once it has delivered nothing for a while
//! ([`quiet_after`]: two packets, longer than a packet comes late, shorter than the ring's cushion)
//! the stream thread takes it that the source has stopped, and runs what the ring lacks through
//! the chain as silence ([`silence_lacking`]), so that the ring stands where it is kept meanwhile
//! ([`Targets::quiet`]) after every write, the chain rings out rather than being cut off, and
//! nothing is counted as an underrun. A capture side that delivers in bursts is given longer than
//! its bursts take — unless the ring would run dry at a write first, once nothing has come for the
//! quiet wait: then the silence is made up at once, the chain's ring-out rather than an underrun.
//!
//! A source that comes back finds the ring at its fill, with nothing to prime again. What the ring
//! then holds above the middle of the region its set point stays in
//! ([`DriftControl::resume_fill`]) is, as far as it goes, the silence made up for the pause, right
//! before the source's first frames: the first wake after them cuts it out there
//! ([`FrameRing::cut`], the seam cross-faded) — nothing of the source is dropped and nothing is
//! counted — and the drift control starts from there ([`DriftControl::reset_resumed`]). The
//! packet clock is told by the packets after the pause whether packets were lost in it
//! ([`PacketClock::pause`], [`PacketClock::resume`]): a loopback's packets in a real pause are,
//! and a chain of their lengths would lag by them, the frames in flight reading packets too many,
//! so the clock then starts again from the source's first packet; but a packet that comes a period
//! late, with the next, looks like a pause too, and then nothing was lost and the clock goes on.
//! The silence made up for such a late packet that played is what a ring run dry would have
//! played, and is counted as an underrun. A gap too short to be taken for a pause — shorter than
//! the quiet wait, or over before a wake sees it — has no silence made up: the frames it lost are
//! lost from the ring unless the stamps tell ([`PacketClock::fill_in`]); the calm loop takes that for
//! a step, and strolls back if it left the region.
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

/// How many frames a cut that catches up cross-fades over ([`FrameRing::shorten`]), and is matched
/// over: 10.7 ms at 48 kHz.
pub(crate) const CUT_FADE_FRAMES: usize = 2 * JUMP_FADE_FRAMES;

/// The most frames such a cut is looked for in, its cross-fade included: 85 ms at 48 kHz.
const MATCH_FRAMES: usize = 4096;

/// How many frames are summed into one for the first look at where a cut fits.
const COARSE: usize = 4;

/// How much more alike a shorter cut must be than a longer one to be taken for it.
const ALIKE_MORE: f32 = 0.01;

/// The blocks whose peaks tell a hit from the sound around it, in frames, and how many times that
/// sound a hit is.
const HIT_FRAMES: usize = 64;
const HIT: f32 = 2.0;

/// The loop's natural frequency while the fill runs away from its set point ([`HURRY_FROM`]), in
/// radians a second.
pub(crate) const OMEGA_FAST: f64 = 1.0;

/// The loop's natural frequency at the stream's start, in radians a second.
pub(crate) const OMEGA_START: f64 = 0.2;

/// The loop's natural frequency once the clocks' difference is known, in radians a second.
pub(crate) const OMEGA_SLOW: f64 = 0.03;

/// The low-passed fill's distance from its set point, in seconds of audio, from which on the loop
/// hurries, and the span over which it reaches [`OMEGA_FAST`]: clocks hundreds of ppm apart
/// never get that far, and those that do must be caught before the ring runs dry.
pub(crate) const HURRY_FROM: f64 = 0.001_5;
pub(crate) const HURRY_SPAN: f64 = 0.004;

/// How long the natural frequency takes to fall from [`OMEGA_START`] most of the way to
/// [`OMEGA_SLOW`]: the time constant of that fall, in seconds of playing with the fill held within
/// [`LOCKED_SECONDS`] of its set point and the offset short of the clamp.
pub(crate) const ACQUIRE_SECONDS: f64 = 8.0;

/// How near its set point the low-passed fill must be, in seconds of audio, for the loop to count as
/// holding it and narrow ([`ACQUIRE_SECONDS`]).
pub(crate) const LOCKED_SECONDS: f64 = 0.001;

/// The low-pass's time constant times the loop's natural frequency.
pub(crate) const FILTER_SPAN: f64 = 0.2;

/// The fastest the set point walks up to the lift, as a rate offset in ppm: short of it the ring
/// runs dry.
pub(crate) const SLEW_PPM: f64 = 1_000.0;

/// The fastest the set point walks otherwise, as a rate offset in ppm: a little latency too much
/// or too little is no hurry, and the pitch is not to move for it.
pub(crate) const STROLL_PPM: f64 = 100.0;

/// The time constant the walk's share of the offset comes and goes with, in seconds.
pub(crate) const FEED_SECONDS: f64 = 0.5;

/// How far the fill must stand off where it stood, in seconds of audio, to have stepped rather
/// than drifted, and for how long (module docs, "Steps"). Clocks [`MAX_PPM`] apart move it by a
/// quarter of that in that time.
pub(crate) const STEP_SECONDS: f64 = 0.002;
pub(crate) const STEP_HOLD_SECONDS: f64 = 0.1;

/// How many times the fill's usual distance from where it stood, over the last
/// [`JITTER_SECONDS`] or so, a step must be too: a fill read with a jitter of milliseconds — long
/// bursts without stamps — now and then stands off by chance, and the loop averages it instead.
pub(crate) const STEP_JITTERS: f64 = 5.0;
pub(crate) const JITTER_SECONDS: f64 = 2.0;

/// How near where it was held a calm loop must find the fill after a pause to hold it there again,
/// in seconds of audio.
pub(crate) const RESUME_SECONDS: f64 = 0.000_5;

/// The time constant of the low-pass that says where the fill stood, in seconds.
pub(crate) const NEAR_SECONDS: f64 = 0.1;

/// The time constant the set point walks into its region with, in seconds: what a start primed
/// with a band to spare or a lift has to make up is spread over seconds, at no more than
/// [`SLEW_PPM`].
pub(crate) const WALK_SECONDS: f64 = 4.0;

/// How long the fill must sit far above the region the set point stays in ([`Targets::far`])
/// before the ring jumps back.
pub(crate) const FAR_HOLD_SECONDS: f64 = 0.5;

/// How long each window the lift counts the packets that come at once over runs, in seconds of
/// observing (module docs, "Packets that come in bursts").
pub(crate) const LIFT_WINDOW_SECONDS: f64 = 0.5;

/// How many windows in a row must each have seen so many packets come at once for the lift to
/// rise to them: one window's alone is a thread that woke late, not a pattern.
pub(crate) const LIFT_WINDOWS: usize = 3;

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
/// of `want` frames to leave it at what it is kept at meanwhile ([`Targets::quiet`]) — or, before
/// it has been primed
/// (a sound shorter than the cushion), to reach the fill it is primed at ([`Targets::prime`]) —
/// each `raised` by the drift control's lift ([`DriftControl::raised`]). Nothing when what it
/// holds is enough already.
pub(crate) fn silence_lacking(
    fill: usize,
    want: usize,
    targets: &Targets,
    raised: usize,
    primed: bool,
) -> usize {
    let goal = if primed {
        want + targets.quiet()
    } else {
        targets.prime()
    } + raised;
    goal.saturating_sub(fill)
}

/// When the capture side's packets were due, from when they came: the lower envelope of their
/// arrivals (module docs, "What the fill is read as").
///
/// A packet can come late — the thread woke late, the endpoint held it back to deliver it with
/// the next — but never early: it is not there before it has been recorded (a virtual device's may
/// be, and its stamps say so: [`Lead`]). So the packets are
/// laid on a chain of their lengths, at the capture side's rate as the drift control knows it,
/// from the first one on, and each is taken to be as late against it as the least late of the
/// last [`Self::WINDOW`]: what comes out is when the packets were due, give or take the least
/// lateness among them, whatever their jitter — the frames in flight are then the time since, at
/// the stream's rate. A minimum over a window, rather than an envelope that creeps towards late
/// packets and snaps to early ones, does not wander with the jitter: a creeping envelope sits as
/// far above the least lateness as the last early packet left it, which a jitter of a few
/// milliseconds, or packets that come in bursts and so are mostly late, moves by tens of frames
/// for seconds at a time.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PacketClock {
    /// When the latest packet was due, in seconds on the lane's own time line.
    due: Option<f64>,
    /// When the latest packet would have come had none been late: the chain of lengths.
    chain: f64,
    /// Where on the chain each of the last [`Self::WINDOW`] packets lay, and how late it came
    /// against it, the oldest overwritten first.
    late: [(f64, f64); Self::WINDOW],
    /// Where on the chain it last started again.
    started: f64,
    /// How many of `late` hold a packet's.
    count: usize,
    /// Where the next packet's lateness goes.
    next: usize,
    /// The source went quiet ([`Self::pause`]), and whether its packets were lost meanwhile or
    /// only late is not yet told ([`Self::resume`]).
    pause: Option<Pause>,
}

/// What a [`PacketClock`] knew of its packets when their source went quiet, and what the packets
/// since show: lost packets leave every packet after them as late against the chain as they
/// were long; late ones come after all, and the packets after them are as late as ever.
#[derive(Debug, Clone, Copy)]
struct Pause {
    /// The least lateness before the pause: what the packets were due at, less the chain.
    floor: f64,
    /// The least lateness of the packets since, on the same chain.
    since: f64,
    /// Where on the chain the first packet since lay.
    first: f64,
    /// The packets since.
    packets: usize,
    /// The latest packet's length, in seconds.
    length: f64,
}

impl Default for PacketClock {
    fn default() -> Self {
        Self {
            due: None,
            chain: 0.0,
            late: [(0.0, 0.0); Self::WINDOW],
            started: 0.0,
            count: 0,
            next: 0,
            pause: None,
        }
    }
}

impl PacketClock {
    /// The most packets the least lateness is taken over.
    pub(crate) const WINDOW: usize = 64;

    /// How far back the least lateness is taken, in seconds of the chain: long enough to hold a
    /// few packets on time whatever the jitter or the bursts — 32 of 10 ms — and short enough to
    /// follow the clocks' difference while the drift control is still learning it: a chain
    /// laid at a rate 5000 ppm off moves 1.6 ms against the packets in that time.
    pub(crate) const WINDOW_SECONDS: f64 = 0.32;

    /// Packets later than this many lengths: the expectation starts again from them.
    const GAP_PACKETS: f64 = 4.0;

    /// Packets after a pause later than the packets before it by this many lengths are read as
    /// coming after lost ones until the clock is told ([`Self::resume`]).
    const LOST_LIKELY: f64 = 1.5;

    /// A stamped packet recorded later than due by this many lengths came after a lost one
    /// ([`Self::fill_in`]).
    const LOST_STAMPED: f64 = 0.75;

    /// The most frames counted in flight either way, in packets, and the most packets counted as
    /// coming at once (`DriftControl::delivered`) — or [`Self::BURST_SECONDS`]' worth, if that is
    /// more.
    pub(crate) const MOST_PACKETS: f64 = 6.0;

    /// The longest burst the lane makes room for, in seconds: 100 ms, five times the longest
    /// period a shared-mode stream asks for, and more than any capture side seen to bunch its
    /// packets. A capture side that holds them back longer than that runs the ring dry at every
    /// burst, as it would run any ring of a sensible latency dry.
    pub(crate) const BURST_SECONDS: f64 = 0.1;

    /// The most packets of `packet` frames at `rate` counted in flight, or as coming at once:
    /// [`Self::MOST_PACKETS`], or [`Self::BURST_SECONDS`]' worth if that is more.
    pub(crate) fn most_packets(packet: usize, rate: u32) -> usize {
        let burst = Self::BURST_SECONDS * f64::from(rate) / packet.max(1) as f64;
        (burst.floor() as usize).max(Self::MOST_PACKETS as usize)
    }

    /// A packet of `frames` came at `at`, from a capture side whose clock runs `ratio` times the
    /// render side's. Later than [`Self::GAP_PACKETS`] packets, the expectation starts again
    /// from it. Returns whether it came after a gap — later than that and than
    /// [`Self::BURST_SECONDS`] too: late data, not the first packet of a burst, which comes the
    /// rest of its burst late (`DriftControl::delivered`).
    pub(crate) fn arrived(&mut self, at: f64, frames: usize, rate: u32, ratio: f64) -> bool {
        let length = frames as f64 / (f64::from(rate.max(1)) * step_of(ratio));
        let Some(due) = self.due else {
            self.start(at);
            return false;
        };
        let late = at - (due + length);
        if late > Self::GAP_PACKETS * length {
            self.start(at);
            return late > Self::BURST_SECONDS;
        }
        self.chain += length;
        let late = at - self.chain;
        self.late[self.next] = (self.chain, late);
        self.next = (self.next + 1) % Self::WINDOW;
        self.count = (self.count + 1).min(Self::WINDOW);
        if let Some(pause) = self.pause.as_mut() {
            // After a pause, until it is told whether packets were lost in it (`Self::resume`):
            // packets later than before by a packet and a half are due as the least late of
            // those since say, as if the clock had started again from the first of them — that
            // many lost, at least one, and likely more; packets less late than that are due as
            // before — a packet that came a period late, or one lost: which, the packets after
            // it tell.
            if pause.packets == 0 {
                pause.first = self.chain;
            }
            pause.packets += 1;
            pause.since = pause.since.min(late);
            pause.length = length;
            let least = if pause.since - pause.floor > Self::LOST_LIKELY * length {
                pause.since
            } else {
                pause.since.min(pause.floor)
            };
            self.due = Some(self.chain + least);
            return false;
        }
        self.due = Some(self.chain + self.least());
        false
    }

    /// The least lateness of the packets in the window: over the last [`Self::WINDOW_SECONDS`]
    /// of the chain.
    fn least(&self) -> f64 {
        let since = self.chain - Self::WINDOW_SECONDS;
        self.late[..self.count]
            .iter()
            .filter(|(on, _)| *on >= since)
            .map(|&(_, late)| late)
            .fold(f64::INFINITY, f64::min)
    }

    /// Start the chain again from a packet that came at `at`, on time by definition.
    const fn start(&mut self, at: f64) {
        self.due = Some(at);
        (self.chain, self.started) = (at, at);
        self.late[0] = (at, 0.0);
        (self.count, self.next) = (1, 1);
        self.pause = None;
    }

    /// The source went quiet (a loopback's application stopped its sound, or seemed to): its
    /// packets from here on may have been lost, and if they were, the chain lags by them — the
    /// least lateness of the packets before would read every packet after as due that much too
    /// early, and the frames in flight that many too many, until the window had forgotten them.
    /// Or they were only late, and come after all: then the window is as right as before. So the
    /// clock goes on, and the packets after the pause tell which it was ([`Self::resume`]); until
    /// then, nothing is in flight, and the packets after are due as they alone say. A pause again
    /// before that was told settles what the packets since have told, and returns it as
    /// [`Self::resume`] would — the lane counts a late packet's gap by it — and `None` when there
    /// was nothing to settle.
    pub(crate) fn pause(&mut self) -> Option<bool> {
        if self.pause.is_some_and(|pause| pause.packets == 0) {
            return None;
        }
        let told = if self.pause.is_some() {
            self.resume(0)
        } else {
            None
        };
        if let Some(due) = self.due {
            self.pause = Some(Pause {
                floor: due - self.chain,
                since: f64::INFINITY,
                first: self.chain,
                packets: 0,
                length: 0.0,
            });
        }
        told
    }

    /// Packets lost right before one of `frames` at `rate` recorded at `at` — its time stamp: when
    /// it was really recorded, however late it came — by a capture side whose clock runs `ratio`
    /// times the render side's: how many lengths later than due it was recorded, from three
    /// quarters of a length on (a stamp's jitter is a small part of one, and the clock's own
    /// drift over its window less than that), and up to [`Self::GAP_PACKETS`] or
    /// [`Self::BURST_SECONDS`], whichever is longer: a source quiet for longer than that has gone
    /// quiet for the lane too, and the pause tells what came of it. The chain is moved on by
    /// them, as if they had come: the lane makes their length up with silence before the packet
    /// (`LaneRing::arrived`, "Lost packets"), and the frames in flight are then the packet's
    /// alone. Without a stamp, a packet a period late looks the same as one after a lost packet
    /// until the packets after it tell, and this is not asked; nor while the clock is paused
    /// ([`Self::pause`]): the pause tells.
    pub(crate) fn fill_in(&mut self, at: f64, frames: usize, rate: u32, ratio: f64) -> usize {
        let length = frames as f64 / (f64::from(rate.max(1)) * step_of(ratio));
        let Some(due) = self.due else {
            return 0;
        };
        if self.pause.is_some() || !length.is_finite() || length <= 0.0 {
            return 0;
        }
        let late = at - (due + length);
        if !late.is_finite() || late > (Self::GAP_PACKETS * length).max(Self::BURST_SECONDS) {
            return 0;
        }
        let lost = (late / length + 1.0 - Self::LOST_STAMPED).floor();
        if lost < 1.0 {
            return 0;
        }
        self.chain += lost * length;
        self.due = Some(due + lost * length);
        lost as usize
    }

    /// Tell whether packets were lost in the pause ([`Self::pause`]) once `need` packets have come
    /// since — enough for a backlog of late packets to have come in full, and the packets after
    /// it — or at once with `need` 0: `None` while they have not, and otherwise
    /// whether they were lost (as they were for a clock that has started again meanwhile, after a
    /// gap, or that had no packets to go on; and are for one that is not paused).
    ///
    /// Lost: the packets since are later against the chain than the packets before were, by
    /// half a packet's length or more — a lost packet makes them a whole length later, a jitter
    /// does not. The clock then keeps only the packets since, from the first of them on, as if it
    /// had started again there — it has not settled ([`Self::settled`]). Not lost: the packets
    /// came late, and the clock goes on as if there had been no pause.
    pub(crate) fn resume(&mut self, need: usize) -> Option<bool> {
        let Some(pause) = self.pause else {
            return Some(true);
        };
        if need > 0 && pause.packets < need {
            return None;
        }
        self.pause = None;
        if pause.packets == 0 {
            self.forget();
            return Some(true);
        }
        let lost = pause.since - pause.floor > pause.length / 2.0;
        if lost {
            // The packets since are the newest of the window: they alone are kept, in order.
            let kept = pause.packets.min(self.count);
            self.late
                .rotate_left((self.next + Self::WINDOW - kept) % Self::WINDOW);
            (self.count, self.next) = (kept, kept % Self::WINDOW);
            self.started = pause.first;
        }
        self.due = Some(self.chain + self.least());
        Some(lost)
    }

    /// The frames the capture side has recorded by `at` and not yet delivered, packets of
    /// `packet` frames at `rate`: none before the first packet, and never more than
    /// [`Self::most_packets`] either way. Fewer than none when `at` is before the latest packet
    /// was due: read at a time the ring already holds frames recorded after it (module docs,
    /// "What the fill is read as").
    pub(crate) fn in_flight(&self, at: f64, packet: usize, rate: u32) -> f64 {
        if self.pause.is_some_and(|pause| pause.packets == 0) {
            // The source has gone quiet: what it records meanwhile, if anything, is not known.
            return 0.0;
        }
        let most = (Self::most_packets(packet, rate) * packet) as f64;
        self.due
            .map_or(0.0, |due| ((at - due) * f64::from(rate)).clamp(-most, most))
    }

    /// The packets are taken to be due `by` seconds later than so far, the ones before too: the
    /// capture side's stamps are read against another lead ([`Lead`]).
    pub(crate) fn shift(&mut self, by: f64) {
        self.due = self.due.map(|due| due + by);
        self.chain += by;
        self.started += by;
        for (on, _) in &mut self.late {
            *on += by;
        }
        if let Some(pause) = self.pause.as_mut() {
            pause.first += by;
        }
    }

    /// When the latest packet was due, once one has come.
    pub(crate) const fn due(&self) -> Option<f64> {
        self.due
    }

    /// When the latest packet was due, once the clock has settled ([`Self::settled`]) and unless its
    /// source has gone quiet: what the next packet's stamp is to be in line with.
    pub(crate) fn settled_line(&self) -> Option<f64> {
        self.due.filter(|_| self.pause.is_none() && self.settled())
    }

    /// Whether the packets since the clock last started again span half its window: before
    /// that, the least lateness is taken over a few of them only, and may lie a jitter late.
    pub(crate) fn settled(&self) -> bool {
        self.due.is_some() && self.chain - self.started >= Self::WINDOW_SECONDS / 2.0
    }

    /// The clock went on unseen until `at`, a packet every `length` seconds: the latest is the
    /// last of them due by then. For the render device's passes over a starvation, which it made
    /// on its own clock while the thread was away (`super::pump`).
    pub(crate) fn run_on(&mut self, at: f64, length: f64) {
        if let Some(due) = self.due.as_mut() {
            let passes = ((at - *due) / length).floor();
            if passes.is_finite() && passes >= 1.0 {
                *due += passes * length;
                self.chain += passes * length;
            }
        }
    }

    /// Forget the packets: the lane went idle, and its next sound starts a new count.
    pub(crate) const fn forget(&mut self) {
        self.due = None;
        self.count = 0;
        self.pause = None;
    }
}

/// How far ahead of its packets a loopback's time stamps run (module docs, "Stamps ahead of their
/// packets"): the lead most of them come with.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Lead {
    /// The lead the packets are read against, in seconds: 0 for stamps that are not ahead.
    of: f64,
    /// A stamp has come since the lead was last forgotten.
    known: bool,
    /// When the last packet came.
    last_at: f64,
    /// Packets still to come that may show at once that those before them waited.
    doubted: usize,
    /// The last packets' leads.
    last: [f64; Self::WINDOW],
    /// How many of `last` are since the lead was last set, and where the next goes.
    count: usize,
    next: usize,
}

impl Lead {
    /// The packets the lead is told by.
    pub(crate) const WINDOW: usize = 16;

    /// How many of them must have come with another lead, all on one side, for it to have moved:
    /// fewer are packets that came early with the one before, or late.
    const MOVED: usize = 12;

    /// How far another lead is off, in seconds, and how far ahead a stamp is for there to be a
    /// lead at all: a lead moves in milliseconds.
    pub(crate) const OFF: f64 = 0.001_5;

    /// The lead the packets are read against; 0 for a capture side whose stamps are not ahead of
    /// its packets.
    pub(crate) const fn of(&self) -> f64 {
        self.of
    }

    /// Nothing has come for a while, and what delivers the packets may have started again with
    /// another lead: the next packet alone says which.
    pub(crate) const fn forget(&mut self) {
        self.known = false;
    }

    /// A packet came at `now`, `lead` seconds before its stamp's time. Returns by how much later than
    /// so far the packets are due from now on, in seconds: 0 unless the lead has moved.
    ///
    /// Of the packets found together when the lead is not known, the newest tells it: the ones
    /// before it waited for the thread, and their leads are shorter by as much. So may its own be,
    /// by less than a packet: of the packets after, the first at a wake to show a longer one is
    /// believed too. One that came early came with the one before.
    pub(crate) fn came(&mut self, lead: f64, now: f64) -> f64 {
        // One that came after its stamp's time is late, or the stamps have no lead.
        let lead = lead.max(0.0);
        if !std::mem::replace(&mut self.known, true) {
            (self.last_at, self.doubted) = (now, Self::WINDOW);
            return self.set(lead);
        }
        let together = std::mem::replace(&mut self.last_at, now) == now;
        if self.doubted == Self::WINDOW && together {
            return self.set(lead.max(self.of));
        }
        self.doubted = self.doubted.saturating_sub(1);
        if self.doubted > 0 && !together && lead > self.of + Self::OFF {
            return self.set(lead);
        }
        self.last[self.next] = lead;
        self.next = (self.next + 1) % Self::WINDOW;
        self.count = (self.count + 1).min(Self::WINDOW);
        let last = &mut self.last[..self.count];
        let (mut longer, mut shorter) = (0, 0);
        for lead in last.iter() {
            longer += usize::from(lead - self.of > Self::OFF);
            shorter += usize::from(self.of - lead > Self::OFF);
        }
        if longer.max(shorter) < Self::MOVED {
            return 0.0;
        }
        last.sort_unstable_by(f64::total_cmp);
        let median = last[last.len() / 2];
        self.set(median)
    }

    /// Read the packets against `lead` from now on.
    fn set(&mut self, lead: f64) -> f64 {
        let before = self.of;
        self.of = if lead > Self::OFF { lead } else { 0.0 };
        (self.count, self.next) = (0, 0);
        before - self.of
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
    /// The render stream's period, in frames: what the device takes at each pass.
    pub(crate) period: usize,
    /// How far above the region the set point stays in ([`Self::tolerance`]) the fill counts as a
    /// backlog, for a jump rather than the drift control (module docs, "Jumps").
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
            period: period.max(1),
            far: block + band,
        }
    }

    /// What the ring is filled to before the render stream plays anything: the ring's own target
    /// and the render buffer's, which the first write fills from it — so that once that write is
    /// made the ring stands at its target. A jump lands here too.
    pub(crate) const fn prime(&self) -> usize {
        self.ring + self.padding
    }

    /// How far beyond the target the output lane primes the start of a sound: [`Self::band`], or the
    /// packet that brought it there, so that none of the start is dropped.
    pub(crate) fn whole_start(&self) -> usize {
        self.band.max(self.packet)
    }

    /// What the drift control holds the fill and the frames in flight at
    /// ([`PacketClock::in_flight`]) when nothing says otherwise: the ring's target and half a
    /// packet, so that the ring itself swings about its target.
    pub(crate) const fn goal(&self) -> usize {
        self.ring + self.packet / 2
    }

    /// How far from [`Self::goal`] the set point may stay where the ring was found (module docs,
    /// "Drift control"): half a packet, the phase between the two streams' packets either way,
    /// and an eighth more for the wakes that read them late or a pass early.
    pub(crate) const fn tolerance(&self) -> usize {
        self.packet * 5 / 8
    }

    /// What a ring whose source has stopped is kept at after every write ([`silence_lacking`]):
    /// its target, and what makes up for the wakes that write it coming a period apart.
    ///
    /// The silence is made up at the render side's wakes only, so the source's first frame after
    /// a pause comes anywhere within a period of the last of it: the fill the drift control then
    /// finds is the ring's target and that much less a packet, give or take. Kept a period less
    /// half a packet higher, it is never found below the region the set point may stay in
    /// ([`Self::tolerance`]), which would walk the pitch up for seconds; found above it, what is
    /// beyond is made-up silence, which the first wake after the source's return cuts out
    /// ([`FrameRing::cut`]; module docs, "A source that stops").
    pub(crate) const fn quiet(&self) -> usize {
        self.ring + self.period.saturating_sub(self.packet / 2)
    }

    /// The lowest set point that keeps the ring itself above the interpolator's look-ahead after
    /// every write while the capture side delivers its packets `at_once` at a time (module docs,
    /// "Packets that come in bursts"): the look-ahead, the packets of a burst — the most counted
    /// in flight just before it comes, at the worst phase, so that the lift does not follow the
    /// phase — and half a block, 5 ms at the buffer setting's quantum, for a burst due just
    /// before a write and come after it. Below the region about the goal ([`Self::tolerance`])
    /// for packets that come one at a time.
    pub(crate) const fn lift(&self, at_once: usize) -> usize {
        HALF_TAPS + at_once * self.packet + self.ring / 4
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

/// The table's row that starts at `at`.
fn row_at(table: &[f32], at: usize) -> Option<&[f32; TAPS]> {
    table.get(at..)?.first_chunk()
}

/// Two interleaved channels' taps under the coefficients, summed four frames abreast: the compiler
/// makes vectors of it.
fn stereo(taps: &[f32; 2 * TAPS], coefficients: &[f32; TAPS]) -> [f32; 2] {
    let mut sums = [0.0_f32; 8];
    let (taps, coefficients) = (taps.as_chunks::<8>().0, coefficients.as_chunks::<4>().0);
    for (taps, &[a, b, c, d]) in taps.iter().zip(coefficients) {
        let both = [a, a, b, b, c, c, d, d];
        for ((sum, tap), coefficient) in sums.iter_mut().zip(taps).zip(both) {
            *sum += tap * coefficient;
        }
    }
    let [a, b, c, d, e, f, g, h] = sums;
    [(a + c) + (e + g), (b + d) + (f + h)]
}

/// The sum of two signals' products, eight frames abreast, the rest beyond them left out.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0.0_f32; 8];
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
            *sum += a * b;
        }
    }
    sums.iter().sum()
}

/// How alike the first `over` frames of `signal` and the `over` frames `lag` later are: 1 for the same
/// frames, or silence both; 0 for unrelated ones, and for a sound against silence. Their
/// correlation, over their mean power rather than each its own: a step of the level is not alike.
fn alike(signal: &[f32], lag: usize, over: usize) -> f32 {
    let (Some(here), Some(there)) = (signal.get(..over), signal.get(lag..lag + over)) else {
        return 0.0;
    };
    let power = dot(here, here) + dot(there, there);
    if power > 1e-9 {
        2.0 * dot(here, there) / power
    } else {
        1.0
    }
}

/// Whether a cut of `lag` frames, cross-faded over `over`, would leave out a hit: a drum, a click, a
/// key. `peaks` are the blocks' ([`HIT_FRAMES`]). What lies between the two sides is not played at
/// all, the second half of the first side and the first half of the second hardly: none of it may
/// stand out by [`HIT`] from what is played there instead.
fn drops_a_hit(peaks: &[f32], lag: usize, over: usize) -> bool {
    let (over, lag) = (over / HIT_FRAMES, lag / HIT_FRAMES);
    let (Some(here), Some(there)) = (peaks.get(..over), peaks.get(lag..lag + over)) else {
        return false;
    };
    let mean = |side: &[f32]| side.iter().sum::<f32>() / over.max(1) as f32;
    let (around_here, around_there) = (mean(here), mean(there));
    let between = peaks.get(over..lag).unwrap_or_default();
    let around = around_here.max(around_there);
    between.iter().any(|&peak| peak > HIT * around)
        || here
            .iter()
            .zip(there)
            .enumerate()
            .any(|(block, (&here, &there))| {
                if block < over / 2 {
                    there > HIT * here.max(around_here)
                } else {
                    here > HIT * there.max(around_there)
                }
            })
}

/// Where `signal` goes on as it does now, `shortest` frames on or more, and how [`alike`] the two are
/// over `over` frames: the longest such cut among those as good, looked for on a coarse signal first
/// and then frame by frame around what that found. `hits`: one that leaves out a hit
/// ([`drops_a_hit`]) will do too; without, there may be none, which is less alike than anything.
fn best_cut(signal: &[f32], shortest: usize, over: usize, hits: bool) -> (usize, f32) {
    let mut peaks = [0.0_f32; MATCH_FRAMES / HIT_FRAMES];
    for (peak, frames) in peaks.iter_mut().zip(signal.chunks(HIT_FRAMES)) {
        *peak = frames.iter().fold(0.0, |peak, frame| frame.abs().max(peak));
    }
    let longest = signal.len().saturating_sub(over);
    let mut coarse = [0.0_f32; MATCH_FRAMES / COARSE];
    for (sum, frames) in coarse.iter_mut().zip(signal.as_chunks::<COARSE>().0) {
        *sum = frames.iter().sum();
    }
    let coarse = coarse.get(..signal.len() / COARSE).unwrap_or_default();
    let mut best = (longest, f32::NEG_INFINITY);
    for lag in (shortest.div_ceil(COARSE)..=longest / COARSE).rev() {
        if !hits && drops_a_hit(&peaks, lag * COARSE, over) {
            continue;
        }
        let found = alike(coarse, lag, over / COARSE);
        if found > best.1 + ALIKE_MORE {
            best = (lag * COARSE, found);
        }
    }
    if best.1 == f32::NEG_INFINITY {
        return best;
    }
    let around = best.0;
    best.1 = alike(signal, around, over);
    for lag in around.saturating_sub(COARSE).max(shortest)..=(around + COARSE).min(longest) {
        let found = alike(signal, lag, over);
        if found > best.1 {
            best = (lag, found);
        }
    }
    best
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
    /// How [`alike`] the tail and what it fades into are: 0 for a jump's, which are unrelated.
    alike: f32,
    /// The channels' sum, where a cut is looked for ([`Self::shorten`]).
    mono: Box<[f32]>,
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
            tail: vec![0.0; CUT_FADE_FRAMES * channels].into_boxed_slice(),
            fade: 0,
            fade_len: 0,
            alike: 0.0,
            mono: vec![0.0; MATCH_FRAMES].into_boxed_slice(),
            table: table(),
        }
    }

    /// The fill a jump lands at: [`Targets::prime`] for a lane's ring.
    pub(crate) fn landing_at(mut self, landing: usize) -> Self {
        self.set_landing(landing);
        self
    }

    /// Land the next jumps at `landing`: [`Targets::prime`] raised by the drift control's lift
    /// ([`DriftControl::raised`]).
    pub(crate) fn set_landing(&mut self, landing: usize) {
        self.landing = landing.clamp(1, self.capacity);
    }

    /// Jump back to `fill` from a fill above it, dropping the oldest frames, and say how many: a
    /// backlog the device's starvation left (`super::pump`).
    pub(crate) fn jump_to(&mut self, fill: usize) -> usize {
        let excess = self.len().saturating_sub(fill);
        self.jump(excess);
        excess
    }

    /// Drop `shortest` to `longest` of the oldest frames where the sound after them goes on as it does
    /// now, at least as [`alike`] as `least` and without leaving out a hit ([`drops_a_hit`]) unless
    /// `hits`, and say how many: none if it nowhere does, or the ring does not hold the frames to
    /// look at, or a jump is still fading. Cross-faded over [`CUT_FADE_FRAMES`], which what is alike
    /// crosses at its own level: a listener hears the sound go on, a few periods short
    /// (`super::pump`, "A device that starts late").
    pub(crate) fn shorten(
        &mut self,
        shortest: usize,
        longest: usize,
        least: f32,
        hits: bool,
    ) -> usize {
        let over = CUT_FADE_FRAMES;
        let longest = longest.min(MATCH_FRAMES - over);
        if self.fade > 0
            || shortest == 0
            || shortest > longest
            || self.len() < longest + over + HALF_TAPS + 1
        {
            return 0;
        }
        let (mask, channels) = (self.slots - 1, self.channels);
        let Some(mono) = self.mono.get_mut(..longest + over) else {
            return 0;
        };
        for (offset, sum) in mono.iter_mut().enumerate() {
            let at = (self.read.wrapping_add(offset) & mask) * channels;
            *sum = self
                .samples
                .get(at..at + channels)
                .map_or(0.0, |frame| frame.iter().sum());
        }
        let (frames, found) = best_cut(mono, shortest, over, hits);
        if found < least {
            return 0;
        }
        self.skip(frames, over, found.clamp(0.0, 1.0));
        frames
    }

    /// Take out up to `frames` frames from right before the `newest` frames, and say how many: the
    /// silence made up for a loopback source that stopped, once the source is back
    /// (`super::pump`). What was before them moves up to where they were, the interpolator's
    /// history behind it with it, and the read position follows: what is played next is what was
    /// to be played next, and the frames played after the frames before the cut are the frames
    /// after it.
    ///
    /// The silence is what the chain made of it — its ring-out, a reverb's tail — so the first of
    /// the frames after the cut are cross-faded from the frames cut, the ones that followed the
    /// seam's left side, over up to [`JUMP_FADE_FRAMES`] (equal power, as a jump's): the seam
    /// makes no step.
    ///
    /// It copies the frames before the cut, at most the ring's fill: once or twice per pause
    /// (`super::pump`), on the stream thread, without allocating.
    pub(crate) fn cut(&mut self, newest: usize, frames: usize) -> usize {
        let frames = frames.min(self.len().saturating_sub(newest));
        if frames == 0 {
            return 0;
        }
        let before = self.len() - newest - frames;
        let (mask, channels) = (self.slots - 1, self.channels);
        let end = self.read.wrapping_add(before);
        let fade = JUMP_FADE_FRAMES.min(frames).min(newest);
        for done in 0..fade {
            let along = (done + 1) as f32 / (fade + 1) as f32;
            let (fade_in, fade_out) = (along * std::f32::consts::FRAC_PI_2).sin_cos();
            let left = (end.wrapping_add(done) & mask) * channels;
            let right = (end.wrapping_add(frames + done) & mask) * channels;
            for channel in 0..channels {
                let old = self.samples.get(left + channel).copied().unwrap_or(0.0);
                if let Some(sample) = self.samples.get_mut(right + channel) {
                    *sample = *sample * fade_in + old * fade_out;
                }
            }
        }
        // From the last of them back, so that none is overwritten before it has moved.
        for back in 1..=before + HISTORY_FRAMES {
            let from = (end.wrapping_sub(back) & mask) * channels;
            let to = (end.wrapping_sub(back).wrapping_add(frames) & mask) * channels;
            self.samples.copy_within(from..from + channels, to);
        }
        self.read = self.read.wrapping_add(frames);
        frames
    }

    /// The channels of every frame.
    pub(crate) const fn channels(&self) -> usize {
        self.channels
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
    /// second. So the microphone's lane keeps what it has up to the band (`slack` = [`Targets::band`]): a packet's
    /// worth over the target, at most, with the thread woken on time, which the drift control's
    /// set point walks back at no more than [`SLEW_PPM`]. The output lane keeps all of the packet
    /// that reached the target ([`Targets::whole_start`]), and its calm loop holds the fill there:
    /// only what lies above its region is walked back, at no more than [`STROLL_PPM`].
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

    /// Drop the oldest `frames` frames, after keeping what would have been played next from where
    /// the ring stood, at the speed it was read, for the next read to cross-fade from. A jump
    /// made before anything was played since the last one only drops more: the tail kept then is
    /// still what was playing, and the two are one jump to the ear.
    fn jump(&mut self, frames: usize) {
        self.skip(frames, JUMP_FADE_FRAMES, 0.0);
    }

    /// [`Self::jump`], cross-fading over `over` frames into what is as [`alike`] as `alike`.
    fn skip(&mut self, frames: usize, over: usize, alike: f32) {
        if frames == 0 {
            return;
        }
        self.alike = alike;
        if self.fade > 0 && self.fade == self.fade_len {
            self.read = self.read.wrapping_add(frames.min(self.len()));
            return;
        }
        let (mut read, mut phase) = (self.read, self.phase);
        let mut made = 0;
        while made < over && self.write.wrapping_sub(read) >= needs(phase) {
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
        if let (Some(here), Some(next)) = (row_at(table, here), row_at(table, next)) {
            for ((coefficient, &a), &b) in self.coefficients.iter_mut().zip(here).zip(next) {
                *coefficient = a + (b - a) * along;
            }
        }
        let first = read.wrapping_sub(HALF_TAPS - 1);
        if channels == 2 {
            self.render_stereo(first & mask);
        } else {
            self.render_any(first);
        }
    }

    /// The taps from slot `first` on under the coefficients, into `self.frame`, for two channels: what
    /// [`Self::render_any`] makes of them but for the rounding. A lane renders every frame it
    /// plays this way.
    fn render_stereo(&mut self, first: usize) {
        let from = self.samples.get(first * 2..).unwrap_or_default();
        let frame = if let Some(taps) = from.first_chunk() {
            stereo(taps, &self.coefficients)
        } else {
            // The taps go round the end of the ring.
            let mut taps = [0.0; 2 * TAPS];
            for (tap, &sample) in taps.iter_mut().zip(from.iter().chain(&self.samples)) {
                *tap = sample;
            }
            stereo(&taps, &self.coefficients)
        };
        self.frame.copy_from_slice(&frame);
    }

    /// The taps from frame `first` on under the coefficients, into `self.frame`.
    fn render_any(&mut self, first: usize) {
        let (mask, channels) = (self.slots - 1, self.channels);
        self.frame.fill(0.0);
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
        let (words, _) = out.as_chunks_mut::<{ size_of::<f32>() }>();
        let frames = frames.min(words.len() / self.channels);
        self.pop_with(frames, ratio, |at, sample| {
            if let Some(word) = words.get_mut(at) {
                *word = sample.to_le_bytes();
            }
        })
    }

    /// [`Self::pop_into`], into interleaved `f32`: the echo canceller's far end
    /// (`super::far_end`), which hands the samples to the canceller rather than to a device.
    pub(crate) fn pop_samples(&mut self, out: &mut [f32], frames: usize, ratio: f64) -> usize {
        let frames = frames.min(out.len() / self.channels);
        self.pop_with(frames, ratio, |at, sample| {
            if let Some(slot) = out.get_mut(at) {
                *slot = sample;
            }
        })
    }

    /// The read of [`Self::pop_into`] and [`Self::pop_samples`]: `frames` frames, each sample
    /// handed to `put` with its index in the interleaved output, silence once the ring runs dry.
    fn pop_with(&mut self, frames: usize, ratio: f64, mut put: impl FnMut(usize, f32)) -> usize {
        let channels = self.channels;
        let step = step_of(ratio);
        self.step = step;
        let mut played = 0;
        while played < frames {
            if self.len() < needs(self.phase) {
                break;
            }
            self.render_frame(self.read, self.phase);
            if self.fade > 0 {
                let done = self.fade_len - self.fade;
                let along = (done + 1) as f32 / (self.fade_len + 1) as f32;
                let (mut fade_in, mut fade_out) = (along * std::f32::consts::FRAC_PI_2).sin_cos();
                if self.alike > 0.0 {
                    // Equal power is for unrelated sounds: alike ones add up by their amplitudes.
                    let sum = (1.0 + 2.0 * self.alike * fade_in * fade_out).sqrt();
                    (fade_in, fade_out) = (fade_in / sum, fade_out / sum);
                }
                let at = done * channels;
                if let Some(tail) = self.tail.get(at..at + channels) {
                    for (sample, &old) in self.frame.iter_mut().zip(tail) {
                        *sample = *sample * fade_in + old * fade_out;
                    }
                }
                self.fade -= 1;
            }
            for (channel, &sample) in self.frame.iter().enumerate() {
                put(played * channels + channel, sample);
            }
            advance(&mut self.read, &mut self.phase, step);
            played += 1;
        }
        if played < frames {
            self.fade = 0;
            for at in played * channels..frames * channels {
                put(at, 0.0);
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

/// Holds a ring's fill at its set point against the drift between two clocks (module docs, "Drift
/// control"): a PI controller on the low-passed fill, whose output is the rate offset the ring is
/// read at.
#[derive(Debug, Clone)]
pub(crate) struct DriftControl {
    rate: f64,
    /// The pitch is what counts ([`Self::calm`]), not how soon the fill is back where it was.
    calm: bool,
    /// [`Targets::goal`].
    goal: f64,
    /// [`Targets::tolerance`]: how far from the goal a set point may stay.
    tolerance: f64,
    /// The lane's targets, for [`Targets::lift`].
    targets: Targets,
    /// The most packets counted as coming at once ([`PacketClock::most_packets`]).
    most: usize,
    far: f64,
    /// The fill, low-passed; `None` until the first observation since the ring was primed.
    filtered: Option<f64>,
    /// Where the fill stands, by a quicker low-pass ([`NEAR_SECONDS`]).
    near: f64,
    /// The observations in a row that stood off it by [`STEP_SECONDS`] on one side: how long they
    /// last, their sum and their number.
    away: (f64, f64, f64),
    /// The fill's usual distance from `near`, either way ([`STEP_JITTERS`]).
    jitter: f64,
    /// The walk's share of the offset.
    fed: f64,
    /// What the fill is held at: where it was found, inside the region about the goal it may
    /// stay in ([`Self::region`]), or on the way there.
    set_point: f64,
    /// The lowest set point that keeps the ring itself above the look-ahead after every write
    /// ([`Targets::lift`]) for the most packets that came at once in every one of the last
    /// [`LIFT_WINDOWS`] windows of [`LIFT_WINDOW_SECONDS`] (module docs, "Packets that come in
    /// bursts").
    lift: f64,
    /// The window under way.
    /// The most packets that came at once in it, and how long it has run.
    window: (usize, f64),
    /// The most in each of the last windows, the oldest first.
    maxima: [usize; LIFT_WINDOWS],
    /// The fill last observed, as it was: what is reported while the loop holds still.
    last: f64,
    /// The integral term: the clocks' difference, as far as it is known.
    integral: f64,
    /// The offset the ring is read at, a fraction: `ratio() - 1`.
    offset: f64,
    /// Seconds of observing since the stream began, for the natural frequency's fall.
    age: f64,
    /// How long the fill has been above the region by [`Targets::far`].
    far_for: f64,
    jump: bool,
    /// The next first observation is of a ring that was neither primed nor landed where the
    /// loop holds it — kept with silence through a pause, or left by a starved device — and one
    /// found above the region the set point may stay in asks for a jump back at once rather than
    /// a walk ([`Self::reset`]).
    land: bool,
    /// The next first observation is of a ring cut back to the middle of its region after a
    /// pause ([`Self::reset_resumed`]).
    resumed: bool,
}

impl DriftControl {
    pub(crate) fn new(targets: &Targets, rate: u32) -> Self {
        Self {
            rate: f64::from(rate.max(1)),
            calm: false,
            goal: targets.goal() as f64,
            tolerance: targets.tolerance() as f64,
            targets: *targets,
            most: PacketClock::most_packets(targets.packet, rate),
            far: targets.far as f64,
            filtered: None,
            near: 0.0,
            away: (0.0, 0.0, 0.0),
            // Twice as much as a step must be at least, until the fill has shown its own.
            jitter: 2.0 * STEP_SECONDS * f64::from(rate.max(1)) / STEP_JITTERS,
            fed: 0.0,
            set_point: targets.goal() as f64,
            lift: 0.0,
            window: (0, 0.0),
            maxima: [0; LIFT_WINDOWS],
            last: targets.goal() as f64,
            integral: 0.0,
            offset: 0.0,
            age: 0.0,
            far_for: 0.0,
            jump: false,
            land: false,
            resumed: false,
        }
    }

    /// The control of a lane people listen to (module docs, "Holding the pitch").
    pub(crate) fn calm(targets: &Targets, rate: u32) -> Self {
        Self {
            calm: true,
            ..Self::new(targets, rate)
        }
    }

    /// Start afresh from the next observation: the ring has been kept at its fill with silence
    /// while its source was quiet, or a starved device has left it with what the capture side
    /// recorded meanwhile, or it has been primed again after it ran dry. What is known of the
    /// clocks — the integral — and of the packets' bursts — the lift — is kept, and the ring is
    /// read at the integral until then.
    ///
    /// The fill the next observation finds is where the loop then holds it when that is inside
    /// the region about the goal; one above that region is what the starvation's backlog left
    /// beyond it — or a pause, beyond the silence cut out when its source came back — and asks
    /// for one jump back ([`Self::jump_due`]), counted — a walk down would move the pitch by up to
    /// [`SLEW_PPM`] for seconds (module docs, "Jumps").
    pub(crate) fn reset(&mut self) {
        if let Some(filtered) = self.filtered.take()
            && self.calm
            && (filtered - self.set_point).abs() < LOCKED_SECONDS * self.rate
        {
            // A loop still learning the clocks' difference holds the fill by the error's share of
            // the offset: it is what is known of the clocks too, and pauses that follow one
            // another would otherwise have it learned again after each.
            self.integral = (self.offset - self.fed).clamp(-MAX_OFFSET, MAX_OFFSET);
        }
        self.away = (0.0, 0.0, 0.0);
        self.fed = 0.0;
        self.far_for = 0.0;
        self.jump = false;
        self.offset = self.integral;
        self.land = true;
        self.resumed = false;
    }

    /// [`Self::reset`] for a ring that has just been primed with the start of a sound, or has just
    /// jumped: it is where it was put, and a start primed with a band to spare walks down into the
    /// region rather than lose the start of its fade in; nor does a jump ask for another.
    pub(crate) fn reset_where_put(&mut self) {
        self.reset();
        self.land = false;
    }

    /// [`Self::reset_where_put`] for a ring cut back to the middle of its region when its source
    /// came back from a pause ([`Self::resume_fill`], `FrameRing::cut`): the fill is where it was
    /// put, give or take what the packet clock, started again from the source's first packet, read
    /// of the frames in flight then — a jitter, or a burst's, which one observation alone does not
    /// tell from an offset. So the next observation sets the set point where it finds the fill,
    /// held to the region, and starts the low-pass there too rather than at that one fill: what
    /// the fill really is, the low-pass learns over the observations after, and only that is
    /// pulled back — never the walk of a set point found off by one jittered reading, at up to
    /// [`SLEW_PPM`] for seconds.
    pub(crate) fn reset_resumed(&mut self) {
        self.reset_where_put();
        self.resumed = true;
    }

    /// The loop's natural frequency at its age, with the fill near its set point.
    fn settled_omega(&self) -> f64 {
        let start = if self.calm { OMEGA_START } else { OMEGA_FAST };
        OMEGA_SLOW + (start - OMEGA_SLOW) * (-self.age / ACQUIRE_SECONDS).exp()
    }

    /// The loop's natural frequency with the low-passed fill `error` seconds off its set point.
    fn omega(&self, error: f64) -> f64 {
        let omega = self.settled_omega();
        if !self.calm {
            return omega;
        }
        let hurry = ((error.abs() - HURRY_FROM) / HURRY_SPAN).clamp(0.0, 1.0);
        omega + (OMEGA_FAST - omega) * hurry
    }

    /// Whether `fill`, `dt` seconds after the last, stands off where the fill stood, for the loop
    /// to hold still on. Once it has for [`STEP_HOLD_SECONDS`] on one side the fill has stepped:
    /// the low-pass and the set point move with it (module docs, "Steps").
    fn stands_off(&mut self, fill: f64, dt: f64) -> bool {
        let off = fill - self.near;
        let least = (STEP_SECONDS * self.rate).max(STEP_JITTERS * self.jitter);
        self.jitter += (off.abs() - self.jitter) * (1.0 - (-dt / JITTER_SECONDS).exp());
        if off.abs() <= least {
            self.away = (0.0, 0.0, 0.0);
            self.near += (1.0 - (-dt / NEAR_SECONDS).exp()) * off;
            return false;
        }
        let (mut lasted, mut sum, mut seen) = self.away;
        if sum * off < 0.0 {
            (lasted, sum, seen) = (0.0, 0.0, 0.0);
        }
        // Three observations at least, however far apart.
        let dt = dt.min(STEP_HOLD_SECONDS / 2.5);
        self.away = (lasted + dt, sum + off, seen + 1.0);
        if self.away.0 < STEP_HOLD_SECONDS {
            return true;
        }
        self.stepped(self.away.1 / self.away.2);
        false
    }

    /// The fill stepped by `by` frames, or is read that much higher from now on: where the loop
    /// holds it moves with it (module docs, "Steps").
    pub(crate) fn stepped(&mut self, by: f64) {
        self.away = (0.0, 0.0, 0.0);
        if let Some(filtered) = self.filtered.as_mut() {
            *filtered += by;
            self.near += by;
            self.set_point += by;
        }
    }

    /// Where the set point may stay: within [`Targets::tolerance`] of the goal, and never below
    /// the lift.
    fn region(&self) -> (f64, f64) {
        let above = if self.calm {
            // As high as the start of a sound is primed, and a wake's lateness more.
            (self.targets.whole_start() + self.targets.packet / 8) as f64
        } else {
            self.tolerance
        };
        (
            (self.goal - self.tolerance).max(self.lift),
            (self.goal + above).max(self.lift),
        )
    }

    /// A wake of the thread brought `packets`: towards the window under way (module docs,
    /// "Packets that come in bursts"). A wake that ended a gap (`PacketClock::arrived`) is late
    /// data, not a burst, and is not counted. A capture side read by polling is: what one read
    /// brings — a burst, or the packets since the last read — is what the ring has to last on.
    pub(crate) fn delivered(&mut self, packets: usize) {
        self.window.0 = self.window.0.max(packets.min(self.most));
    }

    /// Close the window under way once it has run `dt` seconds more: the lift is what every one
    /// of the last windows saw — one window's alone is a thread that woke late, not a pattern.
    fn lift_by(&mut self, dt: f64) {
        self.window.1 += dt;
        if self.window.1 < LIFT_WINDOW_SECONDS {
            return;
        }
        self.maxima.rotate_left(1);
        if let Some(newest) = self.maxima.last_mut() {
            *newest = self.window.0;
        }
        self.window = (0, 0.0);
        let at_once = self.maxima.iter().copied().min().unwrap_or(0);
        self.lift = self.targets.lift(at_once) as f64;
    }

    /// The ring's own fill, `len`, right after a write to the render stream, with the frames the
    /// capture side has recorded and not yet delivered, `in_flight` ([`PacketClock`]), `elapsed`
    /// seconds after the last observation.
    pub(crate) fn observe(&mut self, len: f64, in_flight: f64, elapsed: f64) {
        let dt = if elapsed.is_finite() {
            elapsed.clamp(0.0, MAX_STEP_SECONDS)
        } else {
            0.0
        };
        let fill = len + in_flight;
        self.last = fill;
        self.lift_by(dt);
        let (low, high) = self.region();
        let small = if self.calm { self.tolerance } else { 0.0 };
        if self.filtered.is_none() && std::mem::take(&mut self.land) && fill > high + small {
            // What a pause's silence or a starvation's backlog left above the region (see
            // [`Self::reset`]): one jump back to where the loop holds the fill, at once, and the
            // loop starts from there.
            self.jump = true;
            return;
        }
        if fill > high + self.far {
            // A backlog: for a jump, not for the loop to wind up on.
            self.far_for += dt;
            self.jump = self.far_for >= FAR_HOLD_SECONDS;
            return;
        }
        self.far_for = 0.0;
        if self.filtered.is_none() {
            // A ring primed, landed or come back from a quiet spell is held where it is found
            // when that is inside the region: half a packet's phase either way is no reason to
            // move the pitch. A ring cut back after a pause is held where it is found too, but
            // inside the region, and so is its low-pass at first ([`Self::reset_resumed`]). A calm
            // loop strolls there instead, from above the lift, and holds the fill where it did
            // before when it is found near that: pauses that follow one another would otherwise
            // hide a drift from it.
            self.set_point = match (std::mem::take(&mut self.resumed), self.calm) {
                (true, false) => fill.clamp(low, high),
                (true, true) if (fill - self.set_point).abs() < RESUME_SECONDS * self.rate => {
                    self.set_point
                }
                (true, true) => fill.max(self.lift),
                (false, _) => fill,
            };
            self.filtered = Some(self.set_point);
            self.near = self.set_point;
            return;
        }
        if self.calm && self.stands_off(fill, dt) {
            return;
        }
        // The set point walks into the region — a quarter of the way a second — and the walk is fed
        // forward. A calm one walks no faster than a stroll, except up to the lift, comes and goes
        // smoothly, and takes the low-pass along, which need not learn what is known.
        let wanted = self.set_point.clamp(low, high);
        let urgent = !self.calm || self.set_point < self.lift;
        let pace = if urgent { SLEW_PPM } else { STROLL_PPM };
        let most = pace * 1e-6 * self.rate * dt;
        let step = (wanted - self.set_point) * (1.0 - (-dt / WALK_SECONDS).exp());
        let step = step.clamp(-most, most);
        let walk = if dt > 0.0 {
            -step / dt / self.rate
        } else {
            0.0
        };
        let (mut filtered, mut step) = (self.filtered.unwrap_or(fill), step);
        if self.calm {
            self.fed += (walk - self.fed) * (1.0 - (-dt / FEED_SECONDS).exp());
            step = -self.fed * self.rate * dt;
            filtered += step;
        } else {
            self.fed = walk;
        }
        let omega = self.omega((filtered - self.set_point - step) / self.rate);
        filtered += (1.0 - (-dt * omega / FILTER_SPAN).exp()) * (fill - filtered);
        self.filtered = Some(filtered);
        self.set_point += step;
        // In seconds of audio: the loop's gains are then the same at every rate.
        let error = (filtered - self.set_point) / self.rate;
        let (proportional, integral) = (2.0 * omega, omega * omega);
        let wanted = proportional * error + self.integral + self.fed;
        let held = wanted.abs() >= MAX_OFFSET && wanted.signum() == error.signum();
        if !held {
            self.integral = (self.integral + integral * error * dt).clamp(-MAX_OFFSET, MAX_OFFSET);
        }
        // The loop narrows only while it holds the fill: one still pulling a mismatch in keeps
        // the speed to finish.
        if !held && error.abs() < LOCKED_SECONDS {
            let before = self.settled_omega();
            self.age += dt;
            if self.calm {
                // What the error's share of the offset loses as the loop narrows, the integral
                // takes over: the offset stays what it is, rather than being learned again at
                // the narrow loop's pace.
                let lost = 2.0 * (before - self.settled_omega()) * error;
                self.integral = (self.integral + lost).clamp(-MAX_OFFSET, MAX_OFFSET);
            }
        }
        self.offset =
            (proportional * error + self.integral + self.fed).clamp(-MAX_OFFSET, MAX_OFFSET);
    }

    /// The input frames the ring is to be read at per frame played.
    pub(crate) fn ratio(&self) -> f64 {
        1.0 + self.offset
    }

    /// The rate offset, in ppm: positive when the capture side's clock runs fast.
    pub(crate) fn ppm(&self) -> f64 {
        self.offset * 1e6
    }

    /// The fill as the loop sees it, low-passed; as it was last observed while the loop holds
    /// still on a backlog or has just started afresh; the goal before the first observation.
    pub(crate) fn fill(&self) -> f64 {
        match self.filtered {
            Some(filtered) if self.far_for == 0.0 => filtered,
            _ => self.last,
        }
    }

    /// What the loop holds the fill at.
    pub(crate) const fn set_point(&self) -> f64 {
        self.set_point
    }

    /// How far the lift has raised the bottom of the region the set point stays in, in frames:
    /// what a ring primed, landing from a jump or kept at its fill with silence is raised by too,
    /// so that it starts where the loop will hold it.
    pub(crate) fn raised(&self) -> usize {
        self.above_region(self.lift)
    }

    /// The most packets that came at once lately: in the window under way or the last one.
    pub(crate) fn at_once(&self) -> usize {
        self.window.0.max(self.maxima.last().copied().unwrap_or(0))
    }

    /// A ring about to be primed — at the start of a sound, or again after it ran dry — takes the
    /// packets that came at once lately ([`Self::at_once`]) as if every window had seen them, the
    /// lift with them: it should not run dry again for want of the windows the lift waits for,
    /// the first sound of a capture side that delivers in bursts above all. Windows that see
    /// fewer take it back.
    pub(crate) fn adopt_lately(&mut self) {
        let lately = self.at_once();
        if lately == 0 {
            return;
        }
        for seen in &mut self.maxima {
            *seen = (*seen).max(lately);
        }
        let at_once = self.maxima.iter().copied().min().unwrap_or(0);
        self.lift = self.lift.max(self.targets.lift(at_once) as f64);
    }

    /// The start of a sound is about to be primed. A calm loop aims at the goal, or the lift above it,
    /// and not at where the last sound was held: a start keeps up to a packet more than it aims at,
    /// and one aimed at what the last start kept would add its own to that.
    pub(crate) fn start_anew(&mut self) {
        if self.calm {
            // What the last sound told of the clocks is kept first.
            self.reset();
            self.set_point = self.goal.max(self.lift);
        }
    }

    /// The fill a ring primed or landing from a jump now is set to, with the frames in flight:
    /// the set point, inside its region.
    pub(crate) fn target_fill(&self) -> f64 {
        let (low, high) = self.region();
        self.set_point.clamp(low, high)
    }

    /// The fill a ring whose source has come back from a pause is cut to, with the frames in
    /// flight (`FrameRing::cut`): the middle of the region the set point may stay in, rather than
    /// the set point, which may be at its edge — the frames in flight read then are as late as
    /// the source's first packet after the pause, a jitter fewer than the packets after it show,
    /// and the set point is held where the next observation finds the fill only inside the region.
    pub(crate) fn resume_fill(&self) -> f64 {
        let (low, high) = self.region();
        if self.calm {
            // A loopback's engine may lose a packet's lead right after its start: with half a
            // packet above the goal the fill is inside the region even then.
            return (self.goal + (self.targets.packet / 2) as f64).clamp(low, high);
        }
        f64::midpoint(low, high)
    }

    /// How far `set_point` is above the bottom of the region about the goal, in whole frames.
    fn above_region(&self, set_point: f64) -> usize {
        (set_point - (self.goal - self.tolerance)).max(0.0).ceil() as usize
    }

    /// How far `fill`, the frames in flight included, is above the goal or the lift, once it is above
    /// the region the set point may stay in; 0 inside it.
    pub(crate) fn backlog(&self, fill: f64) -> f64 {
        if fill > self.region().1 {
            fill - self.goal.max(self.lift)
        } else {
            0.0
        }
    }

    /// Whether the fill has sat far above its region long enough for the ring to jump back
    /// ([`FrameRing::jump_to`], then [`Self::reset`]).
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
    fn two_channels_are_rendered_as_any_number_is_round_the_end_of_the_ring_too() {
        let mut ring = FrameRing::new(2, 100);
        let noise: Vec<f32> = (0..256_u32)
            .map(|n| (n.wrapping_mul(2_654_435_761) >> 8) as f32 / 8_388_608.0 - 1.0)
            .collect();
        ring.samples.copy_from_slice(&noise);
        for read in 0..2 * ring.slots {
            for phase in [0.001, 0.25, 0.5, 0.937] {
                ring.render_frame(read, phase);
                let fast = [ring.frame[0], ring.frame[1]];
                ring.render_any(read.wrapping_sub(HALF_TAPS - 1));
                for (fast, any) in fast.iter().zip(&ring.frame) {
                    assert!((fast - any).abs() < 1e-6, "{read} + {phase}: {fast}, {any}");
                }
            }
        }
    }

    #[test]
    fn a_lead_is_what_most_packets_come_with() {
        // Each packet in a wake of its own.
        let mut wake = 0.0;
        let mut came = |lead: &mut Lead, by: f64| {
            wake += 0.01;
            lead.came(by, wake)
        };
        // The first packet says it at once; stamps not ahead have none.
        let mut lead = Lead::default();
        assert_eq!((came(&mut lead, -0.003), lead.of()), (0.0, 0.0));
        let mut lead = Lead::default();
        assert_eq!((came(&mut lead, 0.02), lead.of()), (-0.02, 0.02));
        // No packet before it waited, as the next ones show.
        assert!((0..16).all(|_| came(&mut lead, 0.02) == 0.0));
        // A jitter, every other packet early by a packet, or one now and then late: the same lead.
        for n in 0..500_usize {
            let jitter = (n * 7 % 11) as f64 * 1e-4 - 5e-4;
            let off = [0.0, 0.01][n % 2] * f64::from(n < 250) - f64::from(n % 50 == 49) * 0.01;
            assert_eq!(came(&mut lead, 0.02 + jitter + off), 0.0, "packet {n}");
        }
        // A packet's lead lost: told within 16 packets, the packets due that much later; and won.
        for (to, later) in [(0.01, 0.01), (0.02, -0.01)] {
            let told = (0..16).map(|_| came(&mut lead, to)).find(|&by| by != 0.0);
            assert!(told.is_some_and(|by| (by - later).abs() < 1e-9), "{told:?}");
            assert!((lead.of() - to).abs() < 1e-9);
        }
        // Leads that come and go around nothing end as none, and one stamp ahead stays alone.
        let told: f64 = (0..40)
            .map(|n| came(&mut lead, if n % 2 == 0 { 0.001 } else { -0.001 }))
            .sum();
        assert!((told - 0.02).abs() < 1e-9 && lead.of() == 0.0, "{told}");
        assert_eq!((came(&mut lead, 0.03), lead.of()), (0.0, 0.0));
        // Forgotten, the next packet says it alone, and by how much the packets moved.
        lead.forget();
        assert_eq!((came(&mut lead, 0.03), lead.of()), (-0.03, 0.03));
        // Found with others that waited for the thread, the newest says it.
        lead.forget();
        for waited in [-0.015, -0.005, 0.005, 0.015] {
            lead.came(waited, 9.0);
        }
        assert!((lead.of() - 0.015).abs() < 1e-9);
        // It had waited too, as the next shows; the one that came with that one is early.
        assert!((lead.came(0.02, 9.01) + 0.005).abs() < 1e-9);
        assert_eq!((lead.came(0.03, 9.01), lead.of()), (0.0, 0.02));
    }

    /// A calm loop at 48 kHz that has held a fill of `at` for ten seconds.
    fn held(at: f64) -> DriftControl {
        let mut drift = DriftControl::calm(&Targets::new(512, 480, 480), 48_000);
        for n in 0..1000 {
            drift.observe(at + f64::from(n % 3) - 1.0, 0.0, 0.01);
        }
        drift
    }

    #[test]
    fn a_step_of_the_fill_takes_its_set_point_along_and_moves_no_pitch() {
        for step in [-280.0, -200.0, 200.0, 440.0] {
            let mut drift = held(1264.0);
            let (found, ppm) = (drift.set_point(), drift.ppm());
            for n in 0..100 {
                drift.observe(1264.0 + step, 0.0, 0.01);
                assert!(
                    (drift.ppm() - ppm).abs() < 20.0,
                    "{step} at {n}: {}",
                    drift.ppm()
                );
            }
            let moved = drift.set_point() - found;
            assert!((moved - step).abs() < 8.0, "{step}: {moved:.0}");
        }
        // Shorter than its hold, or to and fro: no step.
        let mut drift = held(1264.0);
        for n in 0..400 {
            let off = [0.0, 0.0, 0.0, 480.0, -480.0, 480.0][n % 6];
            drift.observe(1264.0 + off, 0.0, 0.01);
        }
        assert!(
            (drift.set_point() - 1264.0).abs() < 8.0,
            "{}",
            drift.set_point()
        );
        // One observation is none, however long it waited, nor is one with no time between.
        for dt in [0.0, 0.25, 5.0, f64::NAN] {
            let mut drift = held(1264.0);
            drift.observe(1744.0, 0.0, dt);
            assert!((drift.set_point() - 1264.0).abs() < 4.0, "{dt}");
            assert!(drift.ppm().abs() < 12.0, "{dt}");
        }
        // After a fresh start the first observation is where the fill stands.
        let mut drift = held(1264.0);
        drift.reset_where_put();
        for _ in 0..20 {
            drift.observe(1500.0, 0.0, 0.01);
        }
        assert!(
            (drift.set_point() - 1500.0).abs() < 1.0,
            "{}",
            drift.set_point()
        );
        // Clocks as far apart as they are followed are a drift, never a step: the set point stays.
        let mut drift = held(1264.0);
        let mut fill = 1264.0;
        for _ in 0..200 {
            fill += 480.0 * (4900e-6 - drift.ppm() * 1e-6);
            drift.observe(fill, 0.0, 0.01);
            assert!(
                (drift.set_point() - 1264.0).abs() < 4.0,
                "{}",
                drift.set_point()
            );
        }
    }

    #[test]
    fn a_cut_is_made_where_the_sound_goes_on_as_it_does() {
        let mut ring = FrameRing::new(2, 16_000);
        // 220.5 Hz and its third: periods of 217.7 frames, of which six fit into 30 ms.
        let sound = |n: usize| {
            let t = 2.0 * PI * 220.5 * n as f64 / 48_000.0;
            (t.sin() * 0.4 + (3.0 * t).sin() * 0.2) as f32
        };
        ring.push(
            &(0..8000)
                .flat_map(|n| [sound(n), sound(n)])
                .collect::<Vec<_>>(),
        );
        let cut = ring.shorten(480, 1440, 0.9, false);
        assert!((1305..=1307).contains(&cut), "{cut}");
        assert_eq!(ring.len(), 8000 - cut);
        // Not again while that one fades.
        assert_eq!(ring.shorten(480, 1440, -1.0, true), 0);
        let mut out = vec![0.0; 2 * 1000];
        assert_eq!(ring.pop_samples(&mut out, 1000, 1.0), 0);
        for (n, frame) in out.chunks(2).enumerate() {
            assert!((frame[0] - sound(n)).abs() < 0.01, "{n}: {}", frame[0]);
        }
        // Too little left to look at, and nothing alike.
        assert_eq!(FrameRing::new(2, 16_000).shorten(480, 1440, -1.0, true), 0);
        let mut ring = FrameRing::new(1, 16_000);
        let noise =
            |n: u32| (n.wrapping_mul(2_654_435_761).rotate_left(11) >> 8) as f32 / 8_388_608.0;
        ring.push(
            &(0..8000)
                .map(|n| noise(n * n + 7) - 1.0)
                .collect::<Vec<_>>(),
        );
        assert_eq!(ring.shorten(480, 1440, 0.95, false), 0);
        assert!((480..=1440).contains(&ring.shorten(480, 1440, -1.0, false)));
        // Silence is alike anywhere: the longest.
        let mut ring = FrameRing::new(2, 16_000);
        ring.push(&[0.0; 8000]);
        assert_eq!(ring.shorten(480, 1440, 0.95, false), 1440);
        // A click in it is not cut out: the cut ends before it, or there is none.
        for (at, cuts) in [(1000, 480..=700), (700, 0..=0), (300, 0..=0)] {
            let mut ring = FrameRing::new(1, 16_000);
            let mut click = [0.0; 4000];
            click[at..at + 96].fill(0.5);
            ring.push(&click);
            let cut = ring.shorten(480, 1440, 0.95, false);
            assert!(cuts.contains(&cut), "a click at {at}: {cut}");
        }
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
    fn a_cut_takes_out_only_the_frames_before_the_newest_and_cross_fades_the_seam() {
        // Stereo, across the wrap: what was playing, the silence made up for a pause (a ramp of
        // its own here, to be told apart), and the source's frames since it came back.
        let frames = |from: f32, count: usize| -> Vec<f32> {
            (0..count)
                .flat_map(|i| [from + i as f32, -(from + i as f32)])
                .collect()
        };
        let fill = |ring: &mut FrameRing| {
            for _ in 0..3 {
                assert_eq!(ring.push(&[0.0; 2 * 40]), 0);
                pop(ring, 40, 1.0);
            }
            for (from, count) in [(1000.0, 20), (2000.0, 30), (3000.0, 30)] {
                assert_eq!(ring.push(&frames(from, count)), 0);
            }
            // Part of what was playing has been played: the read position has history behind it.
            pop(ring, 5, 1.0);
        };
        let mut ring = FrameRing::new(2, 100);
        fill(&mut ring);
        assert_eq!(ring.cut(30, 20), 20);
        assert_eq!(ring.len(), 15 + 10 + 30);
        let (out, short) = pop(&mut ring, 55, 1.0);
        assert_eq!(short, 0);
        // Everything before the seam as it was, on the grid exactly.
        assert_eq!(
            out[..2 * 25],
            [frames(1005.0, 15), frames(2000.0, 10)].concat()
        );
        // The source's first frames cross-faded from the frames cut, then exactly.
        let fade = 20;
        for done in 0..fade {
            let along = (done + 1) as f32 / (fade + 1) as f32;
            let (fade_in, fade_out) = (along * std::f32::consts::FRAC_PI_2).sin_cos();
            let want = (3000.0 + done as f32) * fade_in + (2010.0 + done as f32) * fade_out;
            let got = out[2 * (25 + done)];
            assert!(
                (got - want).abs() < 1e-2,
                "frame {done} of the fade: {got} for {want}"
            );
            assert_eq!(out[2 * (25 + done) + 1], -got, "the channels together");
        }
        assert_eq!(out[2 * 45..], frames(3020.0, 10));
        // Off the grid, the interpolator reads the history the cut moved with what was before
        // it: what is played before the seam comes near is what the ring without the cut plays.
        let (mut cut, mut whole) = (FrameRing::new(2, 100), FrameRing::new(2, 100));
        fill(&mut cut);
        fill(&mut whole);
        cut.cut(30, 20);
        let ratio = 1.0 + 3e-3;
        let (ahead, _) = pop(&mut cut, 8, ratio);
        let (uncut, _) = pop(&mut whole, 8, ratio);
        assert_eq!(ahead, uncut);
        // Never into the newest frames, never more than there is.
        let mut ring = FrameRing::new(1, 100);
        ring.push(&[1.0; 40]);
        assert_eq!(ring.cut(30, 25), 10);
        assert_eq!(ring.cut(30, 5), 0);
        assert_eq!(ring.len(), 30);
    }

    #[test]
    fn a_ring_far_above_its_target_jumps_back_once() {
        let mut ring = FrameRing::new(1, 16_384);
        ring.push(&vec![0.25; 9000]);
        assert_eq!(ring.jump_to(1744), 9000 - 1744);
        assert_eq!(ring.len(), 1744);
        assert_eq!(ring.jump_to(1744), 0, "at the target: nothing to drop");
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
        assert_eq!(targets.period, 480);
        assert_eq!(targets.tolerance(), 300);
        // Three packets at once: the look-ahead, the three and half a block.
        assert_eq!(targets.lift(3), 16 + 3 * 480 + 256);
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
        // Kept at its target and a period less half a packet: the wakes that make it up come a
        // period apart, and the source's first frame anywhere between two of them.
        assert_eq!(targets.quiet(), 1024 + 480 - 240);
        assert_eq!(Targets::new(512, 480, 1056).quiet(), 2112 + 1056 - 240);
        assert_eq!(
            Targets::new(512, 960, 480).quiet(),
            1920,
            "no less than the target"
        );
        // Primed: enough for the write, and the ring where it is kept after it.
        assert_eq!(
            silence_lacking(544, 480, &targets, 0, true),
            480 + 1264 - 544
        );
        assert_eq!(silence_lacking(0, 480, &targets, 0, true), 480 + 1264);
        assert_eq!(
            silence_lacking(4000, 480, &targets, 0, true),
            0,
            "enough already"
        );
        // A sound shorter than the cushion, not yet primed: up to the fill the ring is primed at.
        assert_eq!(
            silence_lacking(300, 480, &targets, 0, false),
            targets.prime() - 300
        );
        assert_eq!(silence_lacking(targets.prime(), 480, &targets, 0, false), 0);
        // Both raised by what the drift control's lift has learnt of the packets' bursts.
        assert_eq!(
            silence_lacking(544, 480, &targets, 300, true),
            480 + 1264 + 300 - 544
        );
        assert_eq!(
            silence_lacking(300, 480, &targets, 300, false),
            targets.prime() + 300 - 300
        );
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
        assert!(
            !clock.arrived(1.0, 480, 48_000, 1.0),
            "the first packet is no gap"
        );
        assert!((clock.in_flight(1.005, 480, 48_000) - 240.0).abs() < 1e-6);
        assert_eq!(
            clock.in_flight(9.0, 480, 48_000),
            4800.0,
            "a tenth of a second at most"
        );
        // A packet 3 ms late is taken as due at its time, not when it came; one on time after it
        // is due when it came.
        assert!(!clock.arrived(1.013, 480, 48_000, 1.0));
        let late = clock.in_flight(1.013, 480, 48_000);
        assert!((late - 144.0).abs() < 1e-6, "{late}");
        assert!(!clock.arrived(1.020, 480, 48_000, 1.0));
        assert!(clock.in_flight(1.020, 480, 48_000).abs() < 1e-6);
        // After a gap it starts again from the packet that ends it.
        assert!(clock.arrived(2.0, 480, 48_000, 1.0), "a gap");
        assert_eq!(clock.in_flight(2.0, 480, 48_000), 0.0);
        clock.forget();
        assert_eq!(clock.in_flight(3.0, 480, 48_000), 0.0);
    }

    /// Packets of 10 ms on time from 1.0 s to 1.2 s, then a pause.
    fn paused_clock() -> PacketClock {
        let mut clock = PacketClock::default();
        for n in 0..=20 {
            clock.arrived(1.0 + f64::from(n) * 0.01, 480, 48_000, 1.0);
        }
        assert!(clock.settled());
        clock.pause();
        assert_eq!(
            clock.in_flight(1.22, 480, 48_000),
            0.0,
            "quiet: nothing known"
        );
        clock
    }

    #[test]
    fn the_packets_after_a_pause_tell_a_late_packet_from_lost_ones() {
        // A packet a period late, with the next: none lost, and the clock goes on as before.
        let mut clock = paused_clock();
        clock.arrived(1.22, 480, 48_000, 1.0);
        let read = clock.in_flight(1.22, 480, 48_000);
        assert!(
            (read - 480.0).abs() < 1e-6,
            "read as late until told: {read}"
        );
        assert_eq!(clock.resume(2), None, "one packet tells nothing yet");
        clock.arrived(1.22, 480, 48_000, 1.0);
        assert_eq!(clock.resume(2), Some(false));
        assert!(clock.settled());
        assert!(clock.in_flight(1.22, 480, 48_000).abs() < 1e-6);
        assert!((clock.in_flight(1.225, 480, 48_000) - 240.0).abs() < 1e-6);

        // Three packets lost: the packets after are three lengths late against the chain, read
        // so at once, and the clock keeps only them, as if it had started again there.
        let mut clock = paused_clock();
        clock.arrived(1.24, 480, 48_000, 1.0);
        assert!(clock.in_flight(1.24, 480, 48_000).abs() < 1e-6);
        clock.arrived(1.25, 480, 48_000, 1.0);
        assert_eq!(clock.resume(2), Some(true));
        assert!(!clock.settled(), "started again after the pause");
        assert!(clock.in_flight(1.25, 480, 48_000).abs() < 1e-6);
        assert!((clock.in_flight(1.26, 480, 48_000) - 480.0).abs() < 1e-6);

        // One lost reads as late until the packet after it says otherwise.
        let mut clock = paused_clock();
        clock.arrived(1.22, 480, 48_000, 1.0);
        clock.arrived(1.23, 480, 48_000, 1.0);
        assert_eq!(clock.resume(2), Some(true));

        // A jitter is no lost packet.
        let mut clock = paused_clock();
        clock.arrived(1.222, 480, 48_000, 1.0);
        clock.arrived(1.222, 480, 48_000, 1.0);
        assert_eq!(clock.resume(2), Some(false));

        // Told at once with nothing since: forgotten, as before a first packet.
        let mut clock = paused_clock();
        assert_eq!(clock.resume(0), Some(true));
        assert_eq!(clock.due(), None);
        // A clock not paused has nothing to tell; a pause after a long gap's restart neither.
        assert_eq!(clock.resume(2), Some(true));
        let mut clock = paused_clock();
        assert!(
            clock.arrived(2.0, 480, 48_000, 1.0),
            "a gap: the clock starts again"
        );
        assert_eq!(clock.resume(2), Some(true));
        assert!(!clock.settled());
    }

    #[test]
    fn a_pause_before_the_last_was_told_returns_what_the_packets_since_told() {
        // The lane counts a late packet's gap by it (`LaneRing::told`): verify round 4 found the
        // outcome thrown away when the source went quiet again before the clock was told.
        let mut clock = paused_clock();
        assert_eq!(clock.pause(), None, "paused already, nothing since");
        clock.arrived(1.22, 480, 48_000, 1.0);
        clock.arrived(1.22, 480, 48_000, 1.0);
        assert_eq!(
            clock.pause(),
            Some(false),
            "a packet a period late: none lost"
        );
        clock.arrived(1.25, 480, 48_000, 1.0);
        assert_eq!(
            clock.pause(),
            Some(true),
            "packets lost in the second pause"
        );
        assert_eq!(clock.resume(0), Some(true));
        assert_eq!(clock.pause(), None, "not paused: nothing to settle");
    }

    #[test]
    fn a_stamped_packet_recorded_packets_late_came_after_lost_ones() {
        let clock = || {
            let mut clock = PacketClock::default();
            for n in 0..=20 {
                clock.arrived(1.0 + f64::from(n) * 0.01, 480, 48_000, 1.0);
            }
            clock
        };
        // On time, or a jitter of a stamp late: nothing lost, and the chain is where it was.
        for at in [1.21, 1.212, 1.217] {
            let mut on_time = clock();
            assert_eq!(on_time.fill_in(at, 480, 48_000, 1.0), 0, "{at}");
            assert_eq!(on_time.due(), Some(1.2));
        }
        // One, two, three lost: the chain moves on by them, and the packet is then on time.
        for (at, lost) in [(1.22, 1), (1.228, 2), (1.24, 3)] {
            let mut late = clock();
            assert_eq!(late.fill_in(at, 480, 48_000, 1.0), lost, "{at}");
            assert!(!late.arrived(at, 480, 48_000, 1.0));
            assert!(late.in_flight(at, 480, 48_000).abs() < 1e-6, "{at}");
        }
        // Beyond a burst's length the source has gone quiet for the lane; before a first packet,
        // and while paused (the pause tells), nothing is asked.
        assert_eq!(clock().fill_in(1.35, 480, 48_000, 1.0), 0);
        assert_eq!(PacketClock::default().fill_in(1.0, 480, 48_000, 1.0), 0);
        assert_eq!(paused_clock().fill_in(1.24, 480, 48_000, 1.0), 0);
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
            drift.observe(fill, 0.0, 0.01);
            fill += 480.0 * (300e-6 - drift.ppm() * 1e-6);
        }
        let learned = drift.ppm();
        assert!((learned - 300.0).abs() < 15.0, "{learned} ppm");
        // A backlog: the control holds still rather than wind up, and asks for a jump after
        // half a second.
        for step in 0..60 {
            drift.observe(goal + targets.far as f64 + 5000.0, 0.0, 0.01);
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

    #[test]
    fn a_fill_found_within_half_a_packet_of_the_goal_is_held_where_it_is() {
        let targets = Targets::new(512, 480, 480);
        let goal = targets.goal() as f64;
        let tolerance = targets.tolerance() as f64;
        for start in [goal - tolerance, goal - 100.0, goal + 200.0] {
            let mut drift = DriftControl::new(&targets, 48_000);
            for _ in 0..1000 {
                drift.observe(start, 0.0, 0.01);
            }
            assert_eq!(drift.set_point(), start, "started at {start}");
            assert!(drift.ppm().abs() < 1e-9, "{} ppm", drift.ppm());
        }
        // Further off, the set point walks to the edge of the region, and no further.
        let mut drift = DriftControl::new(&targets, 48_000);
        let mut fill = goal + 600.0;
        for _ in 0..6000 {
            drift.observe(fill, 0.0, 0.01);
            fill -= 480.0 * drift.ppm() * 1e-6;
        }
        assert!(
            (drift.set_point() - (goal + tolerance)).abs() < 2.0,
            "{}",
            drift.set_point()
        );
        assert!(drift.ppm().abs() < 50.0, "{} ppm", drift.ppm());
    }

    #[test]
    fn packets_that_come_in_bursts_lift_the_set_point_and_one_late_wake_does_not() {
        let targets = Targets::new(512, 480, 480);
        let goal = targets.goal() as f64;
        let bottom = (targets.goal() - targets.tolerance()) as f64;
        // Packets one at a time ask for no lift: the region about the goal is clear of it.
        assert!((targets.lift(1) as f64) < bottom);
        // Every 10 ms a write; the packets come three at a time every 30 ms.
        let mut drift = DriftControl::new(&targets, 48_000);
        let burst = |drift: &mut DriftControl, step: usize| {
            if step.is_multiple_of(3) {
                drift.delivered(3);
            }
            let in_flight = (step % 3) as f64 * 480.0 + 200.0;
            drift.observe(drift.set_point() - in_flight, in_flight, 0.01);
        };
        // Only once three windows saw them is the set point lifted.
        burst(&mut drift, 0);
        let lifted = targets.lift(3) as f64;
        let raised = (lifted - bottom) as usize;
        assert_eq!(drift.raised(), 0);
        let mut primed = drift.clone();
        for step in 1..300 {
            burst(&mut drift, step);
        }
        assert_eq!(drift.raised(), raised);
        assert!(drift.set_point() > goal, "{}", drift.set_point());
        // The set point walks up to the lift, at no more than the slew, and stays there.
        for step in 300..10_000 {
            burst(&mut drift, step);
        }
        assert!(
            (drift.set_point() - lifted).abs() < 0.1,
            "{}",
            drift.set_point()
        );
        // A ring primed after the first of them takes them at once.
        primed.adopt_lately();
        assert_eq!((primed.raised(), primed.target_fill()), (raised, lifted));
        // Without the bursts it falls back once three windows have seen them gone.
        for _ in 0..200 {
            drift.delivered(1);
            drift.observe(drift.set_point() - 200.0, 200.0, 0.01);
        }
        assert_eq!(drift.raised(), 0);

        // A thread that woke late once and found a fifth of a second of packets: no lift.
        let mut drift = DriftControl::new(&targets, 48_000);
        for step in 0..1000 {
            drift.delivered(if step == 300 { 20 } else { 1 });
            drift.observe(goal - 100.0, 100.0, 0.01);
        }
        assert_eq!(drift.raised(), 0);
    }
}
