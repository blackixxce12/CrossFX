//! A lane's ring and what the stream thread does with it at every wake, apart from the devices:
//! the packets taken into the ring ([`LaneRing::arrived`], [`LaneRing::push`]) and the render step
//! ([`LaneRing::render`]) — the overflow settled, the device's starvation counted, the silence for
//! a loopback source that stopped, the priming, the jumps, the write and the drift control's
//! observation of the fill; and, when the device starts late, the way back to the source.
//!
//! The stream thread (`super::stream`) runs this between the capture stream and the render stream;
//! the render stream is reached through [`RenderSide`], so that the simulations in this module's
//! tests drive the very same render step against simulated clocks, and the lane's chain through
//! the closure [`LaneRing::render`] is given for the silence it makes up. Everything here runs on
//! the stream thread under MMCSS, and nothing allocates, locks or panics.
//!
//! # A device that starts late
//!
//! A device that has slept — a laptop's codec after hours of silence, a Bluetooth headset — may
//! take nothing for a while after its stream was started, and then several periods in quick
//! succession. The sound recorded meanwhile is the beginning of what the user started, and it is
//! played, not jumped over:
//!
//! * From [`LATE_PERIODS`] without a pass on, and until [`START_SECONDS`] after the first, the
//!   device's buffer is given all the ring holds beyond its target, up to the buffer's room, so
//!   that the quick passes find enough. A buffer found empty in that time is no reason to jump.
//! * The latency this leaves is worked off afterwards ([`CatchUp`]) by cuts of [`SHORTEST_CUT`] to
//!   [`LONGEST_CUT`], each where the sound goes on as it did (`FrameRing::shorten`), no faster than
//!   one part in [`CUT_EVERY`]: 300 ms are gone in about two seconds, without a change of pitch and
//!   without a hole. A hit that stands out of the sound is not cut out: the cut waits until it has
//!   passed, for up to [`HIT_PUT_OFF`]. The drift control waits meanwhile. The cuts are counted as
//!   dropped frames, and all of them as one jump.
//! * A source that has stopped, or delivers silence, plays to its end first, and the silence after
//!   it takes the rest: none is made up before the ring is down to its fill, and silent packets
//!   ([`SILENT_SECONDS`] after the last sound) are left out until then. The lane does not go idle on
//!   a sound nobody has heard yet, for up to [`LATEST_START`].
//! * What the ring and the buffer cannot hold is dropped, the oldest first, as ever.
//!
//! The lane's time line is in seconds from the stream's start (`f64`): the stream thread reads its
//! clock once a wake and hands the time in.

use super::com::RenderStream;
use super::ring::{
    DriftControl, FrameRing, HALF_TAPS, Lead, PacketClock, Targets, device_starved, quiet_after,
    silence_lacking,
};
use super::stream::{IDLE_AFTER, StreamShared};
use crossfx_core::DeviceDirection;
use std::sync::atomic::Ordering;

/// What the render step needs of the render stream: [`RenderStream`]'s own calls, and a fake's in
/// the simulations.
pub(crate) trait RenderSide {
    /// Frames written and not yet played (`GetCurrentPadding`).
    ///
    /// # Errors
    /// The `HRESULT` of a stream that has failed.
    fn padding(&self) -> windows_core::Result<usize>;

    /// The buffer's size, in frames.
    fn buffer(&self) -> usize;

    /// Write `frames` frames read from `ring` at `ratio` ([`FrameRing::pop_into`]), and say how
    /// many of them had to be silence because the ring ran dry.
    ///
    /// # Errors
    /// The `HRESULT` of a stream that has failed, or of a write past the free space.
    fn write_from(
        &self,
        ring: &mut FrameRing,
        frames: usize,
        ratio: f64,
    ) -> windows_core::Result<usize>;

    /// Start the stream.
    ///
    /// # Errors
    /// The `HRESULT` of a stream that has failed.
    fn start(&self) -> windows_core::Result<()>;

    /// Stop the stream; a stream already stopped is no matter.
    fn stop(&self);
}

impl RenderSide for RenderStream {
    fn padding(&self) -> windows_core::Result<usize> {
        Self::padding(self)
    }

    fn buffer(&self) -> usize {
        Self::buffer(self)
    }

    fn write_from(
        &self,
        ring: &mut FrameRing,
        frames: usize,
        ratio: f64,
    ) -> windows_core::Result<usize> {
        let mut short = 0;
        self.write(frames, |bytes| short = ring.pop_into(bytes, frames, ratio))?;
        Ok(short)
    }

    fn start(&self) -> windows_core::Result<()> {
        Self::start(self)
    }

    fn stop(&self) {
        Self::stop(self);
    }
}

/// A lane's ring, its drift control and everything the render step keeps between two wakes.
pub(crate) struct LaneRing {
    pub(crate) ring: FrameRing,
    pub(crate) drift: DriftControl,
    pub(crate) targets: Targets,
    rate: u32,
    /// The ring has reached its target since it last ran dry.
    primed: bool,
    /// The ring is being primed with the start of a sound, which the chain fades in from silence:
    /// none of it is dropped to reach the target.
    fading_in: bool,
    /// The render stream has been started.
    playing: bool,
    /// Nothing has been heard for [`IDLE_AFTER`] (`super::stream`, "Idle").
    idle: bool,
    /// When the capture side last delivered a packet that held a sound.
    last_sound: f64,
    /// When the capture side last delivered a packet at all, sound or silence — or when that
    /// packet was due, if it came early.
    last_packet: f64,
    /// When the drift control last observed the fill.
    last_observed: f64,
    /// When the capture side's packets were due ([`PacketClock`]).
    packets: PacketClock,
    /// How far the capture side's stamps run ahead of its packets ([`Lead`]).
    lead: Lead,
    /// The last packet's stamp, as it was given.
    stamped: f64,
    /// How far the last packet's stamp, read against the lead, lies after what the packet clock was
    /// given for it ([`Self::due_by`]): 0 for one it was given as it is.
    skew: f64,
    /// The packets in a row whose stamps stood off the packet clock's line.
    off_line: usize,
    /// When the render device's passes were, from the wakes that found it had taken a period:
    /// the lower envelope of those wakes, as [`PacketClock`] makes it of the packets
    /// (`super::ring`, "What the fill is read as").
    passes: PacketClock,
    /// What the render buffer held right after the last write: what a pass since has taken is
    /// what it holds less.
    left: usize,
    /// How long without a packet the source is taken to have stopped (`super::stream`, "Idle"):
    /// never, on the input lane, whose microphone's gaps are late data
    /// (`super::ring::pads_silence`).
    quiet_after: Option<f64>,
    /// Frames an overflow dropped in this wake, for [`Self::settle_overflow`].
    overflow: usize,
    /// Packets taken in this wake, for the drift control's lift (`DriftControl::delivered`).
    drained: usize,
    /// One of them came after a gap: late data, not a burst.
    gapped: bool,
    /// The ring was kept with silence while its source was quiet, and the source has not come
    /// back since: the first wake after it does cuts what of that silence lies above the fill the
    /// loop holds ([`FrameRing::cut`]).
    paused: bool,
    /// The source has been taken to have stopped, and no packet has come since: once it is, the
    /// lane stays quiet until one does, whatever the ring holds.
    quiet_spell: bool,
    /// The silence made up for the source in its last quiet spell, in frames, of which what the
    /// ring still holds lies right before the [`Self::newest`] frames: what a cut may take.
    silence: usize,
    /// The frames the chain has pushed into the ring since that silence: the source's own, after
    /// it came back.
    newest: usize,
    /// This many packets are still to come before the drift control observes the fill again,
    /// after the device starved or the source was quiet: what the ring and the frames in flight
    /// add up to is not known until the packet clock has seen a burst after the stall — a capture
    /// side that delivers in bursts may hold its next one back past the wake after — and one
    /// packet more, nor while the packet clock, started again by the stall or the pause, has not
    /// settled (`PacketClock::settled`) — for at most [`PacketClock::WINDOW_SECONDS`] from
    /// [`Self::awaiting_since`]: a capture side that delivers its packets in bursts longer than
    /// the clock's gap starts the clock again at every burst, and it never settles.
    awaiting: usize,
    /// When the lane started awaiting packets.
    awaiting_since: f64,
    /// Frames of silence to go into the ring before the packet that just came: the length of the
    /// loopback packets its stamp says were lost right before it ([`Self::take_lost`]).
    lost: usize,
    /// The render stream has just been started.
    start: Option<Start>,
    /// The lane is catching up.
    behind: Option<CatchUp>,
    /// When a device that started late did: the second without a sound runs from then.
    began: f64,
}

/// The oldest a capture packet's time stamp is believed to be, in seconds: older than the capture
/// stream's buffer holds, it is not the packet's.
const OLDEST_STAMP: f64 = 1.0;

/// The most device passes one wake counts: a thread that was away for longer finds the pass
/// clock's gap rule starting it again anyway (`PacketClock`).
const MOST_PASSES: usize = 8;

/// How many of its periods after the stream's start a device that has taken none is late: one that
/// starts at once takes its first within one.
const LATE_PERIODS: f64 = 2.0;

/// How long after its first pass a device is taken to have started, in seconds.
const START_SECONDS: f64 = 0.1;

/// The longest the lane keeps a sound that has ended for a device that has not started, in seconds.
const LATEST_START: f64 = 3.0;

/// The shortest and the longest cut of a catch-up, in seconds.
const SHORTEST_CUT: f64 = 0.01;
const LONGEST_CUT: f64 = 0.03;

/// The sound played from one cut on before the next, in lengths of that cut.
const CUT_EVERY: f64 = 6.0;

/// How alike a cut's two sides are to be (`FrameRing::shorten`), and how long one that is not is put
/// off at most, in seconds: noise is never alike.
const ALIKE: f32 = 0.7;
const PUT_OFF: f64 = 0.03;

/// How long one that would leave out a hit is put off at most, in seconds: hits a rhythm apart leave
/// room between them, and in a crackle without any nobody counts.
const HIT_PUT_OFF: f64 = 0.5;

/// How long after the last sound the source's silent packets are its pause, not its rhythm, in
/// seconds.
const SILENT_SECONDS: f64 = 0.1;

/// A render stream's start, until its device has settled into its pace (module docs, "A device that
/// starts late").
#[derive(Debug, Clone, Copy)]
struct Start {
    at: f64,
    /// When the device was first seen to have taken something.
    first: Option<f64>,
    /// It took nothing for [`LATE_PERIODS`].
    late: bool,
}

/// The lane plays behind its source, by what a device that started late left (module docs, "A
/// device that starts late").
#[derive(Debug, Clone, Copy, Default)]
struct CatchUp {
    /// When the next cut may be made.
    next: f64,
    /// One has been: the catch-up is counted as a jump.
    counted: bool,
}

/// How far off a loopback's time stamp must lie to be an odd one, for packets of `length` seconds:
/// half of one, and more than the stamps of a virtual device wander.
const fn off_by(length: f64) -> f64 {
    (length / 2.0).max(0.003)
}

impl LaneRing {
    /// The ring of a `direction` lane whose streams run at `rate` with `channels` channels, held
    /// at `targets`, with room for `capacity` frames.
    pub(crate) fn new(
        direction: DeviceDirection,
        targets: Targets,
        channels: usize,
        rate: u32,
        capacity: usize,
    ) -> Self {
        Self {
            ring: FrameRing::new(channels, capacity).landing_at(targets.prime()),
            drift: match direction {
                DeviceDirection::Output => DriftControl::calm(&targets, rate),
                DeviceDirection::Input => DriftControl::new(&targets, rate),
            },
            targets,
            rate,
            primed: false,
            fading_in: false,
            playing: false,
            idle: true,
            last_sound: 0.0,
            last_packet: 0.0,
            last_observed: 0.0,
            packets: PacketClock::default(),
            lead: Lead::default(),
            stamped: 0.0,
            skew: 0.0,
            off_line: 0,
            passes: PacketClock::default(),
            left: 0,
            quiet_after: quiet_after(direction, targets.packet, rate)
                .map(|quiet| quiet.as_secs_f64()),
            overflow: 0,
            drained: 0,
            gapped: false,
            paused: false,
            quiet_spell: false,
            silence: 0,
            newest: 0,
            awaiting: 0,
            awaiting_since: 0.0,
            lost: 0,
            start: None,
            behind: None,
            began: 0.0,
        }
    }

    /// Whether nothing has been heard for [`IDLE_AFTER`].
    pub(crate) const fn is_idle(&self) -> bool {
        self.idle
    }

    /// Whether the render stream has been started.
    pub(crate) const fn is_playing(&self) -> bool {
        self.playing
    }

    /// Whether its capture side is a loopback, which may stop delivering and whose time stamps
    /// may run ahead of its packets: the output lane's.
    pub(crate) const fn is_loopback(&self) -> bool {
        self.quiet_after.is_some()
    }

    /// The lane's rate.
    pub(crate) const fn rate(&self) -> u32 {
        self.rate
    }

    /// A packet of `frames` frames came at `now`, holding a sound or not, its last frame recorded
    /// at `recorded` as far as the capture stream's time stamp says (`None` without one). Returns
    /// whether it is to be run through the chain into the ring ([`Self::push`]) — not while the
    /// lane is idle and the packet holds nothing — and, if so, whether the chain is to fade in
    /// first: the first sound after the lane stood still comes in from silence, as a new pair's
    /// does, and the ring is primed with the start of that fade in it.
    ///
    /// The packet clock is given the time stamp when there is a believable one — after the
    /// stream's start and within [`OLDEST_STAMP`] of now — and the arrival otherwise: a capture side
    /// read by polling delivers its packets at the render side's wakes, whatever their phase, and
    /// only the stamp says when they were recorded. A microphone's stamp is never later than now. A
    /// loopback's may be, and is read against the lead its packets come with ([`Lead`]); one that
    /// stands alone off the line of the others is left out ([`Self::due_by`]).
    ///
    /// Lost packets: a loopback's packet whose stamp says it was recorded packets later than due
    /// came after packets that never will — the source stopped for less than the quiet wait, or
    /// the capture side lost them (`PacketClock::fill_in`). Their length is made up with silence
    /// right before it ([`Self::take_lost`]), where the source's own gap was, rather than left
    /// to the packet clock to read as in flight until its window forgets them, and then to the
    /// ring to run dry at the next late packet or to the loop to fill in at up to
    /// [`super::ring::MAX_PPM`] off (verify round 4: 25 ms pauses every half second ran the ring
    /// dry at almost every late packet). A microphone's packets are never lost, only late
    /// (`quiet_after`), and a packet without a stamp does not say.
    pub(crate) fn arrived(
        &mut self,
        now: f64,
        recorded: Option<f64>,
        frames: usize,
        sound: bool,
    ) -> Option<bool> {
        let since = now - std::mem::replace(&mut self.last_packet, now);
        self.quiet_spell = false;
        self.lost = 0;
        let stamp =
            recorded.filter(|&at| at.is_finite() && at >= 0.0 && (now - at).abs() <= OLDEST_STAMP);
        // A loopback's stamps may run ahead of its packets: they are read against the lead most
        // packets have. A microphone's never do.
        if let Some(stamp) = stamp.filter(|_| self.is_loopback()) {
            // Nothing came because there was nothing. Where the stamps run on, the thread was away.
            let between = stamp - std::mem::replace(&mut self.stamped, stamp);
            if since.min(between) > PacketClock::BURST_SECONDS {
                self.lead.forget();
            }
            let later = self.lead.came(stamp - now, now);
            if later != 0.0 {
                // The stamps' line moves by that against the clock's; where the clock was not
                // given the stamps, it stood off the clock's already.
                let later = later + std::mem::take(&mut self.skew);
                self.packets.shift(later);
                self.drift.stepped(-later * f64::from(self.rate));
            }
        }
        let length = frames as f64 / f64::from(self.rate.max(1));
        let stamp = stamp.map(|stamp| stamp - self.lead.of());
        let at = self.due_by(stamp, now, length);
        // One that came early, with the one before, is no reason to miss the next any sooner.
        self.last_packet = at.clamp(now, now + length);
        // After lost packets one comes as late as its stamp says. One that came sooner came early,
        // and the next tells of the loss.
        if stamp == Some(at) && self.is_loopback() && at <= now + off_by(length) {
            let lost = self
                .packets
                .fill_in(at, frames, self.rate, self.drift.ratio());
            if self.primed && !self.paused {
                self.lost = lost.saturating_mul(frames);
            }
        }
        if self
            .packets
            .arrived(at, frames, self.rate, self.drift.ratio())
        {
            self.gapped = true;
        }
        self.skew = match (stamp, self.packets.due()) {
            (Some(stamp), Some(due)) if stamp != at => stamp - due,
            _ => 0.0,
        };
        if self.awaiting > 0 {
            // Counted down, and held at the last until the packet clock has settled, or for as
            // long as it takes one that is going to.
            self.awaiting -= 1;
            if self.awaiting == 0
                && !self.packets.settled()
                && now - self.awaiting_since < PacketClock::WINDOW_SECONDS
            {
                self.awaiting = 1;
            }
        }
        // One that came before it was due makes no burst: the ring need not last on it.
        self.drained += usize::from(at <= now + Lead::OFF);
        let mut fade_in = false;
        if sound {
            if self.idle {
                self.idle = false;
                self.fading_in = true;
                fade_in = true;
            }
            self.last_sound = now;
        }
        // A pause of the source's while the lane is behind it: what it lasts is caught up.
        let left_out = self.behind.is_some()
            && now - self.last_sound > SILENT_SECONDS
            && self.drift.backlog((self.ring.len() + frames) as f64) > 0.0;
        if self.idle || left_out {
            self.lost = 0;
            return None;
        }
        Some(fade_in)
    }

    /// When the packet of `length` seconds that came at `now` was due, for the packet clock: at
    /// `stamp`, its time stamp read against the lead, unless there is none or it cannot be.
    ///
    /// A loopback's stamps lie on a straight line. One off the clock's line by [`off_by`], and not
    /// because packets before it were lost — it would have come as much later then — is an odd one:
    /// taken for what it says, it would have the lane make up silence for packets that came. The
    /// packet is taken to have been due where the line has it, or when it came if that is later.
    /// Stamps that stay off are another lead, which [`Lead`] tells of within its window; those that
    /// are not by then are taken for what they say.
    ///
    /// Without a lead, a stamp ahead of now by up to about a packet is one of a packet that came early,
    /// with the one before, and is taken for what it says: taken to be due now, the packet would pull
    /// the line ahead, and the next would look like one after a lost packet.
    fn due_by(&mut self, stamp: Option<f64>, now: f64, length: f64) -> f64 {
        let Some(at) = stamp else {
            return now;
        };
        if self.lead.of() <= 0.0 && at > now {
            let early = off_by(length)..=length + 2.0 * Lead::OFF;
            let came_early = self.is_loopback() && early.contains(&(at - now));
            return if came_early { at } else { now };
        }
        if !self.is_loopback() {
            return at;
        }
        let line = self
            .packets
            .settled_line()
            .map(|due| due + length / self.drift.ratio())
            .filter(|line| {
                let off = at - line;
                off < -off_by(length) || (off > off_by(length) && at > now + off_by(length))
            });
        let Some(line) = line.filter(|_| self.off_line < Lead::WINDOW) else {
            if line.is_none() {
                self.off_line = 0;
            }
            return at;
        };
        self.off_line += 1;
        now.max(line)
    }

    /// The frames of silence to run through the chain into the ring ([`Self::push`]) before the
    /// packet that just came, if it is to go in: the length of the packets lost right before it
    /// ([`Self::arrived`], "Lost packets"). Not counted as an underrun: it plays where the source
    /// itself had none, as a quiet source's made-up silence does.
    pub(crate) const fn take_lost(&mut self) -> usize {
        std::mem::replace(&mut self.lost, 0)
    }

    /// Append what the chain made of a packet. A push the ring had no room for jumps
    /// (`FrameRing::push`); what it dropped waits for [`Self::settle_overflow`], once every packet
    /// there was has been taken.
    pub(crate) fn push(&mut self, samples: &[f32]) {
        self.overflow += self.ring.push(samples);
        self.newest = self
            .newest
            .saturating_add(samples.len() / self.ring.channels());
    }

    /// Go idle a second without a sound, whether silent packets came meanwhile or none did
    /// (`super::stream`, "Idle"), and say whether the lane is idle.
    pub(crate) fn settle_idle(&mut self, now: f64) -> bool {
        let unheard = self.start.is_some_and(|start| {
            start.late && start.first.is_none() && now - start.at < LATEST_START
        });
        let since = now - self.last_sound.max(self.began);
        if !self.idle && !unheard && since >= IDLE_AFTER.as_secs_f64() {
            self.idle = true;
        }
        self.idle
    }

    /// After an overflow: the packets that came after it, in the same wake, are the same backlog —
    /// a stalled thread finds a stall's worth waiting — so the ring drops them too, back to
    /// `keep`, in the same jump (nothing has been played since: `FrameRing::jump`). Counted once,
    /// and the drift control starts afresh from the fill the ring landed at.
    fn settle_overflow(&mut self, shared: &StreamShared, keep: usize) -> bool {
        if self.overflow == 0 {
            return false;
        }
        let dropped = self.overflow + self.ring.jump_to(keep);
        self.overflow = 0;
        self.jumped(shared, dropped);
        true
    }

    /// The packets the lane awaits after a stall before it reads the fill again: the most that
    /// came at once lately and one more — a capture side that delivers in bursts may hold its
    /// next one back past the wake after.
    fn resume_after(&self) -> usize {
        self.drift.at_once().max(1) + 1
    }

    /// The packets after a pause that tell the packet clock whether packets were lost in it
    /// (`PacketClock::resume`): twice the most that came at once lately — a burst that came late
    /// and the whole of the next, the last of which is as late as the packets ever were; the
    /// first of a burst is the rest of it late.
    fn told_after(&self) -> usize {
        2 * self.drift.at_once().max(1)
    }

    /// The packet clock has told what came of the last pause (`PacketClock::resume`): if no
    /// packet was lost in it, they came late, and the silence made up that was not cut out
    /// played — or is to play — where the source's frames belonged. That is what a ring run dry
    /// plays: counted so, one gap, and no more silence is the pause's. Whether it is told when
    /// the packets after the pause have come, or sooner, when the source goes quiet again or the
    /// device starves (verify round 4: those two left such a gap uncounted).
    fn told(&mut self, shared: &StreamShared, told: Option<bool>) {
        if told == Some(false) && self.silence > 0 {
            shared
                .underruns
                .fetch_add(self.silence as u64, Ordering::Relaxed);
            shared.resyncs.fetch_add(1, Ordering::Relaxed);
            (self.silence, self.newest) = (0, 0);
        }
    }

    /// Count a jump that dropped `dropped` frames, and start the drift control afresh from the
    /// fill the ring landed at.
    fn jumped(&mut self, shared: &StreamShared, dropped: usize) {
        if dropped > 0 {
            shared.dropped.fetch_add(dropped as u64, Ordering::Relaxed);
            shared.jumps.fetch_add(1, Ordering::Relaxed);
        }
        self.drift.reset_where_put();
    }

    /// The render device's passes since the last write, from what its buffer holds now, `padding`
    /// frames, against what the write left in it: a period taken at each, the wake that sees them
    /// late by its own lateness at most — which the lower envelope of the wakes takes out. A
    /// buffer found empty says only that the device took all it had, not how many passes of
    /// silence it made after, nor when: the device's clock ran on meanwhile, and the passes
    /// are where it would have put them, a period apart from the last one known.
    fn count_passes(&mut self, padding: usize, now: f64) {
        let taken = self.left.saturating_sub(padding);
        self.left = padding;
        if !self.playing {
            return;
        }
        let period = self.targets.period;
        // Found empty — whether this wake's write is the first since it was, or the lane wrote
        // nothing meanwhile, priming again with the stream still running: the device's clock ran
        // on all the same.
        if padding == 0 && self.passes.due().is_some() {
            let length = period as f64 / f64::from(self.rate.max(1));
            self.passes.run_on(now, length);
            return;
        }
        if taken == 0 {
            return;
        }
        let passes = taken.saturating_add(period / 2) / period;
        for _ in 0..passes.clamp(1, MOST_PASSES) {
            self.passes.arrived(now, period, self.rate, 1.0);
        }
    }

    /// Follow the render stream's start, with the device seen to have `taken` something since the last
    /// write or not, and say whether it is still starting (module docs, "A device that starts
    /// late").
    fn starting(&mut self, taken: bool, now: f64) -> bool {
        let late = LATE_PERIODS * self.targets.period as f64 / f64::from(self.rate.max(1));
        let Some(start) = self.start.as_mut() else {
            return false;
        };
        if start.first.is_none() {
            // Whether it took nothing, or the thread was kept in the stream's start meanwhile.
            start.late |= now - start.at >= late;
            if taken {
                start.first = Some(now);
                if start.late {
                    self.began = now;
                }
            }
        }
        if start.late {
            self.behind.get_or_insert_default();
        }
        if start
            .first
            .is_some_and(|first| now - first >= START_SECONDS)
        {
            self.start = None;
        }
        self.start.is_some()
    }

    /// Catch up with the source, after a write that left `held` frames in the device's buffer (module
    /// docs, "A device that starts late").
    fn catch_up(&mut self, shared: &StreamShared, now: f64, held: usize, quiet: bool) {
        if self.start.is_some() || !self.primed {
            return;
        }
        let Some(behind) = self.behind.as_mut() else {
            return;
        };
        let rate = f64::from(self.rate.max(1));
        let in_flight = self.packets.in_flight(
            self.passes.due().map_or(now, |pass| pass.min(now)),
            self.targets.packet,
            self.rate,
        );
        let over = held.saturating_sub(self.targets.padding);
        let backlog = self
            .drift
            .backlog((self.ring.len() + over) as f64 + in_flight);
        if backlog <= 0.0 {
            self.behind = None;
            if !quiet && !self.paused {
                self.drift.reset_where_put();
                (self.awaiting, self.awaiting_since) = (self.resume_after(), now);
            }
            return;
        }
        // A source that has stopped, or delivers silence, plays to its end.
        let silent = now - self.last_sound > 1.5 * self.targets.packet as f64 / rate;
        if quiet || self.paused || silent || now < behind.next {
            return;
        }
        let longest = (LONGEST_CUT * rate).min(backlog) as usize;
        let shortest = ((SHORTEST_CUT * rate) as usize).min(longest);
        let least = if now < behind.next + PUT_OFF {
            ALIKE
        } else {
            -1.0
        };
        let hits = now >= behind.next + HIT_PUT_OFF;
        let cut = self.ring.shorten(shortest, longest, least, hits);
        if cut > 0 {
            behind.next = now + CUT_EVERY * cut as f64 / rate;
            shared.dropped.fetch_add(cut as u64, Ordering::Relaxed);
            if !std::mem::replace(&mut behind.counted, true) {
                shared.jumps.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// When the render device last took a period, as far as the wakes say; `now` before it has
    /// taken one.
    fn last_pass(&self, now: f64) -> f64 {
        self.passes.due().map_or(now, |pass| pass.min(now))
    }

    /// Top the render buffer up from the ring, priming first — and, with the source stopped, the
    /// ring up with silence first (`super::stream`, "Idle"), which `pad` runs through the chain
    /// into the ring it is given, returning what that push dropped; or, idle, let the render
    /// stream stop once it has played what it had. Publishes where the ring stands
    /// ([`StreamShared::publish_ring`]) at every step.
    ///
    /// # Errors
    /// The `HRESULT` of a render stream that has failed.
    pub(crate) fn render(
        &mut self,
        render: &impl RenderSide,
        shared: &StreamShared,
        now: f64,
        mut pad: impl FnMut(&mut FrameRing, usize) -> usize,
    ) -> windows_core::Result<()> {
        if self.idle {
            self.overflow = 0;
            if self.playing && render.padding()? == 0 {
                render.stop();
                self.playing = false;
                self.passes.forget();
                self.left = 0;
                self.start = None;
            }
            self.behind = None;
            self.ring.clear();
            self.primed = false;
            self.packets.forget();
            (self.drained, self.gapped) = (0, false);
            (self.paused, self.quiet_spell, self.awaiting) = (false, false, 0);
            (self.silence, self.newest) = (0, 0);
            // Nothing is played, nothing is read: no offset and an empty ring.
            shared.publish_ring(0.0, 0.0, self.drift.set_point());
            return Ok(());
        }
        let padding = render.padding()?;
        let taken = self.left > padding;
        self.count_passes(padding, now);
        let starting = self.starting(taken, now);
        // The device played all it was given before the thread came back to it
        // (`super::ring::device_starved`): counted apart from the ring's own underruns.
        let starved = device_starved(self.playing, self.primed, padding);
        if starved {
            shared.starved.fetch_add(1, Ordering::Relaxed);
            if starting {
                // What it left in the ring is the beginning of the sound.
                self.behind.get_or_insert_default();
            }
        }
        let starved = starved && !starting;
        let late = self.start.is_some_and(|start| start.late);
        let free = render.buffer().saturating_sub(padding);
        let want = self.targets.padding.saturating_sub(padding).min(free);
        // The packets this wake brought at once, towards the lift (`DriftControl::delivered`).
        let drained = if self.gapped { 0 } else { self.drained };
        if drained > 0 && !starved && !late {
            self.drift.delivered(drained);
        }
        (self.drained, self.gapped) = (0, false);
        if !self.primed {
            self.drift.adopt_lately();
            if self.fading_in {
                self.drift.start_anew();
            }
        }
        // What the ring holds before this write for the fill to be at the drift control's target
        // after it, with the frames in flight (`DriftControl::target_fill`): what a priming, a jump
        // and a backlog the device's starvation left are set to.
        let in_flight = self
            .packets
            .in_flight(self.last_pass(now), self.targets.packet, self.rate);
        let mut ahead = (self.drift.target_fill() - in_flight).max(HALF_TAPS as f64 + 1.0);
        let keep = ahead as usize + want;
        self.ring.set_landing(ahead as usize + self.targets.padding);
        let overflowed = self.settle_overflow(shared, keep);
        // The output lane's loopback only: a microphone's gap is late data (`quiet_after`). A
        // capture side that delivers its packets a few at a time is quiet only once it has
        // delivered nothing for longer than its bursts take — or sooner, once it has delivered
        // nothing for its quiet wait and the ring would run dry at this write: the device would
        // play silence either way, and made up it is the chain's ring-out rather than a cut, with
        // no underrun counted and nothing to prime again. Once quiet, it stays so until a packet
        // comes.
        let quiet = self.quiet_after.is_some_and(|quiet| {
            let since = now - self.last_packet;
            let bursts = self.drift.at_once().saturating_sub(1) as f64 * self.targets.packet as f64;
            let reads = (want as f64 * self.drift.ratio()).ceil() as usize + HALF_TAPS + 1;
            self.quiet_spell
                || since >= quiet + bursts / f64::from(self.rate.max(1))
                || (since >= quiet && self.primed && self.ring.len() < reads)
        });
        if quiet {
            // Quiet again before the packets since the last pause had told the packet clock what
            // came of it: what they have told so far stands (`PacketClock::pause`), and a late
            // packet's gap is counted as once told (`Self::told`).
            let told = self.packets.pause();
            self.told(shared, told);
            // Not counted as a block of the source's: what the chain makes of the silence after
            // it, not a packet it delivered.
            let raised = self.drift.raised();
            let lacking =
                silence_lacking(self.ring.len(), want, &self.targets, raised, self.primed);
            if lacking > 0 {
                if self.newest > 0 {
                    // The source came back and stopped again before the first silence was cut:
                    // that silence is no longer next to what comes, and stays.
                    (self.silence, self.newest) = (0, 0);
                }
                self.silence = self.silence.saturating_add(lacking);
                self.overflow += pad(&mut self.ring, lacking);
            }
            // A ring kept at its fill with silence says nothing of the clocks: the drift control
            // starts afresh from the fill the source comes back to (`Targets::quiet`). Nor does
            // the packet clock know when the source's next packet is due: a loopback's packets
            // in a pause are lost, and the chain of their lengths would lag by them — the frames
            // in flight would read packets too many until its window had forgotten the packets
            // before the pause — or they were only late, and come with the next: a source with
            // no stamps whose packet comes a period late looks quiet for as long. So the clock
            // waits to be told which by the packets after the pause (`PacketClock::pause`), and
            // the drift control for those packets, and then for the clock to settle if it starts
            // again (`Self::awaiting`).
            self.drift.reset();
            self.paused = true;
            self.quiet_spell = true;
            (self.awaiting, self.awaiting_since) = (self.told_after(), now);
        } else if self.paused && !starved {
            // The source is back. Once its packets have told the packet clock whether packets
            // were lost in the pause — twice the most that come at once: a late burst and the
            // whole of the next (`Self::told_after`, `PacketClock::resume`) — what the ring holds
            // above the fill the loop holds after this write is, as far as it goes, the silence
            // made up for the pause, right before the source's first frames: cut out, so that
            // nothing of the
            // source is dropped and nothing is counted ([`FrameRing::cut`]). The silence before
            // the source's first frames plays meanwhile, as it would have. The ring is then where
            // it was put, and the set point is held where the drift control finds it, once the
            // packet clock has settled (`DriftControl::reset_resumed`): a capture side without
            // stamps may have brought its first packet late, and the frames in flight are a
            // jitter more than they were read as — no reason for a jump. What lies above even
            // so, with the silence all cut, the drift control's first observation jumps back
            // over, counted (`DriftControl::reset`).
            let told = self.packets.resume(self.told_after());
            if told == Some(true) && !self.packets.settled() {
                // The clock starts again from the first packet after the pause.
                self.awaiting = self.awaiting.max(1);
            }
            // Until the clock has told, it reads the frames in flight as if the packets since were
            // only late, unless they are later than a packet and a half would make them: then as
            // if packets had been lost (`PacketClock::pause`). The silence is cut at once by what
            // that reading says lies above, so that as little of it plays as may, and again once
            // the clock has told.
            let in_flight =
                self.packets
                    .in_flight(self.last_pass(now), self.targets.packet, self.rate);
            let present = self
                .silence
                .min(self.ring.len().saturating_sub(self.newest));
            let resume = (self.drift.resume_fill() - in_flight).max(HALF_TAPS as f64 + 1.0);
            let excess = self.ring.len().saturating_sub(resume as usize + want);
            let cut = self.ring.cut(self.newest, excess.min(present));
            self.silence -= cut.min(self.silence);
            if told.is_some() {
                self.told(shared, told);
                self.paused = false;
                (self.silence, self.newest) = (0, 0);
                if excess <= present + self.targets.packet / 8 && self.behind.is_none() {
                    self.drift.reset_resumed();
                }
                // A jump at this write lands by the frames in flight as the clock now reads them.
                ahead = (self.drift.target_fill() - in_flight).max(HALF_TAPS as f64 + 1.0);
            }
        } else if starved {
            // The device played silence for as long as the thread was away, and the capture side
            // recorded on meanwhile: what the ring holds beyond its target now is that silence's
            // worth of latency. The gap is heard already; one jump back hides in it, where a drain
            // would take a minute — and an overflow's jump in this wake takes it with its own,
            // counted once (`FrameRing::jump`).
            if self.ring.len() > keep + self.targets.packet / 8 {
                let dropped = self.ring.jump_to(keep);
                if overflowed {
                    shared.dropped.fetch_add(dropped as u64, Ordering::Relaxed);
                } else {
                    self.jumped(shared, dropped);
                }
            }
            // Jumped or not, the fill has moved by what the device played meanwhile, and the
            // passes it made unseen leave the clock of them uncertain for a wake: the drift control
            // starts afresh, from the first wake after a packet has come — a capture side that
            // delivers in bursts may bring the backlog only a wake later, and what it then finds
            // above its region it jumps back over (`DriftControl::reset`).
            self.drift.reset();
            self.awaiting = self.resume_after();
            self.awaiting_since = now;
            if std::mem::take(&mut self.paused) {
                // What the packets since a pause have told so far stands.
                let told = self.packets.resume(0);
                self.told(shared, told);
            }
            (self.silence, self.newest) = (0, 0);
        }
        if !self.primed {
            // The start of a sound keeps what the ring holds, up to the slack, so that the device
            // starts at the first frame of the chain's fade in rather than part-way up it; a ring
            // primed again after it ran dry is set to its target (`FrameRing::prime`).
            let slack = match (self.fading_in, self.is_loopback()) {
                (true, true) => self.targets.whole_start(),
                (true, false) => self.targets.band,
                (false, _) => 0,
            };
            if !self.ring.prime(keep, slack) {
                shared.publish_ring(
                    self.drift.ppm(),
                    self.ring.len() as f64,
                    self.drift.set_point(),
                );
                return Ok(());
            }
            self.primed = true;
            if std::mem::take(&mut self.fading_in) {
                self.drift.reset_where_put();
            } else {
                self.drift.reset();
            }
        }
        let mut landed = None;
        let want = if late {
            want.max(self.ring.len().saturating_sub(ahead as usize).min(free))
        } else {
            want
        };
        if want > 0 {
            let short = render.write_from(&mut self.ring, want, self.drift.ratio())?;
            self.left += want;
            if short > 0 {
                shared.underruns.fetch_add(short as u64, Ordering::Relaxed);
                shared.resyncs.fetch_add(1, Ordering::Relaxed);
                self.primed = false;
            } else if !quiet
                && !starved
                && !self.paused
                && self.awaiting == 0
                && self.behind.is_none()
            {
                // The fill with the frames in flight (`super::ring`, "What the fill is read as"),
                // read at the device's last pass: the wake's own lateness is no fill. A ring kept
                // at its target with silence says nothing of the clocks: the offset is held while
                // the source is quiet.
                let in_flight =
                    self.packets
                        .in_flight(self.last_pass(now), self.targets.packet, self.rate);
                self.drift
                    .observe(self.ring.len() as f64, in_flight, now - self.last_observed);
                self.last_observed = now;
                if self.drift.jump_due() {
                    // A backlog that has not drained, or what a starvation — or a pause, beyond
                    // the silence cut out when the source came back — left above the region: one
                    // jump back, to where the loop holds the fill after a write, not minutes at
                    // the clamp nor seconds of a walk. It drops the source's own frames, and is
                    // counted.
                    let dropped = self.ring.jump_to(ahead as usize);
                    self.jumped(shared, dropped);
                    landed = Some(self.ring.len() as f64 + in_flight);
                }
            }
        }
        self.catch_up(shared, now, padding + want, quiet);
        let fill = if quiet || !self.primed || self.behind.is_some() {
            self.ring.len() as f64
        } else {
            landed.unwrap_or_else(|| self.drift.fill())
        };
        shared.publish_ring(self.drift.ppm(), fill, self.drift.set_point());
        if !self.playing {
            render.start()?;
            self.playing = true;
            // A microphone's words are not kept for a cable that starts late.
            self.start = self.is_loopback().then_some(Start {
                at: now,
                first: None,
                late: false,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::f64::consts::PI;

    use super::super::ring::{HALF_TAPS, HISTORY_FRAMES, MAX_PPM, STROLL_PPM, quantum_frames};
    use super::*;
    use crate::lane_dsp::FADE_IN_SECONDS;
    use crossfx_dsp::soft_stop::SoftStop;

    /// A deterministic number in `0.0..1.0` for `n` and `salt`: the simulations' jitter.
    fn noise(n: u64, salt: u64) -> f64 {
        let mut x =
            n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        x ^= x >> 33;
        x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        x ^= x >> 33;
        (x >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// A render device as the simulations run it: a buffer the lane writes into and the device's
    /// engine takes a period out of at every pass of its own clock.
    struct Device {
        padding: Cell<usize>,
        buffer: usize,
        playing: Cell<bool>,
        /// Interpolate real samples, rather than only count them ([`FrameRing::discard`]).
        audio: bool,
        out: RefCell<Vec<u8>>,
        last: Cell<Option<f32>>,
        /// The steepest step between two samples played.
        steepest: Cell<f32>,
        /// Every sample written, in its order.
        played: RefCell<Vec<f32>>,
        /// Before every write, the frames written so far and how far into the source the lane
        /// had read for them, by the ratios alone.
        line: RefCell<Vec<(f64, f64)>>,
    }

    impl RenderSide for Device {
        fn padding(&self) -> windows_core::Result<usize> {
            Ok(self.padding.get())
        }

        fn buffer(&self) -> usize {
            self.buffer
        }

        fn write_from(
            &self,
            ring: &mut FrameRing,
            frames: usize,
            ratio: f64,
        ) -> windows_core::Result<usize> {
            assert!(
                frames <= self.buffer - self.padding.get(),
                "a write past the free space"
            );
            let short = if self.audio {
                let mut out = self.out.borrow_mut();
                let bytes = &mut out[..frames * 4];
                let short = ring.pop_into(bytes, frames, ratio);
                for word in bytes.as_chunks::<4>().0 {
                    let sample = f32::from_le_bytes(*word);
                    self.played.borrow_mut().push(sample);
                    if let Some(previous) = self.last.get() {
                        self.steepest
                            .set(self.steepest.get().max((sample - previous).abs()));
                    }
                    self.last.set(Some(sample));
                }
                if short > 0 {
                    self.last.set(None);
                }
                short
            } else {
                ring.discard(frames, ratio)
            };
            self.padding.set(self.padding.get() + frames);
            let mut line = self.line.borrow_mut();
            let (written, read) = line.last().copied().unwrap_or_default();
            line.push((written + frames as f64, read + frames as f64 * ratio));
            Ok(short)
        }

        fn start(&self) -> windows_core::Result<()> {
            self.playing.set(true);
            Ok(())
        }

        fn stop(&self) {
            self.playing.set(false);
        }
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
        /// The packets come so many at a time, all once the last of them has been recorded.
        burst_size: u64,
        /// The most the thread wakes late for an event, in seconds.
        wake_jitter: f64,
        /// The capture side signals no event: its packets are read when the render side's wake
        /// the thread.
        polled: bool,
        /// The capture stream stamps its packets with when they were recorded, give or take
        /// this many seconds; `None`: it gives no stamps.
        stamps: Option<f64>,
        /// The thread stalls from the first time for the second's length.
        stall: Option<(f64, f64)>,
        /// The capture side delivers nothing in this span: the loopback's application stopped, or
        /// the microphone's packets came late — all at once at its end.
        gap: Option<(f64, f64)>,
        /// (from, every, length): from then on, a loopback's packets are lost for `length` seconds
        /// out of every `every` — its application stops its sound now and then, for less than the
        /// quiet wait.
        pauses: Option<(f64, f64, f64)>,
        /// The stamps run this far ahead of when their packets were recorded, in seconds: a
        /// virtual device's engine hands a packet over before the device plays it.
        lead: f64,
        /// Every so many packets, one comes with the one before, a packet early — for 12 seconds
        /// out of every 20.
        early_every: u64,
        /// (from, by): from then on the packets come `by` seconds later, their stamps unmoved.
        shifts: Vec<(f64, f64)>,
        /// (at, by): the device's passes from then on come `by` seconds later.
        slips: Vec<(f64, f64)>,
        /// The device makes its first pass so many seconds after its stream was started, and
        /// then so many more half a millisecond apart.
        late: (f64, usize),
        /// (packet, by): that packet's stamp is off by so many seconds.
        odd: Option<(u64, f64)>,
        /// How long the capture stream holds a packet nobody reads, in seconds.
        holds: f64,
        /// The render buffer, in periods.
        buffer: usize,
        /// Run real samples (`source`) through the interpolator, rather than only count.
        audio: bool,
        /// The source's sound at a time, in seconds.
        source: fn(f64) -> f64,
        /// Run what goes into the ring through the lane's soft stops first, and through its fade
        /// in when the lane wakes: what `crate::lane_dsp` does before and after the chain.
        softens: bool,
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
                burst_size: 1,
                wake_jitter: (period as f64 / 48_000.0 / 4.0).min(0.001),
                polled: false,
                stamps: Some(0.000_2),
                stall: None,
                gap: None,
                pauses: None,
                lead: 0.0,
                early_every: 0,
                shifts: Vec::new(),
                slips: Vec::new(),
                late: (0.0, 0),
                odd: None,
                holds: f64::INFINITY,
                buffer: 4,
                audio: false,
                source: |t| (2.0 * PI * 1000.0 * t).sin(),
                softens: false,
            }
        }

        fn on(mut self, direction: DeviceDirection) -> Self {
            self.direction = direction;
            self
        }
    }

    /// One observation of the drift control's.
    #[derive(Debug, Clone, Copy)]
    struct Seen {
        t: f64,
        /// The low-passed fill less the set point: the loop's own error, in frames.
        error: f64,
        ppm: f64,
        /// The ring's own fill.
        len: usize,
        /// The set point less the goal ([`Targets::goal`]).
        set_point: f64,
    }

    /// What one simulated run of a lane saw.
    #[derive(Debug, Default)]
    struct Run {
        underruns: u64,
        resyncs: u64,
        /// Writes that found the device empty ([`device_starved`]).
        starved: u64,
        /// Device passes that found less than a period: what the device really played short.
        glitches: usize,
        jumps: u64,
        /// When each jump was made, and the frames it dropped.
        jumped_at: Vec<(f64, u64)>,
        /// When each underrun was played.
        dry_at: Vec<f64>,
        dropped: u64,
        /// Frames of silence made up for a source that had stopped.
        synthesized: usize,
        seen: Vec<Seen>,
        /// What every step published: its time, the offset, the fill and the target.
        published: Vec<(f64, f32, u32, u32)>,
        steepest: f32,
        /// [`Device::line`].
        line: Vec<(f64, f64)>,
        played: Vec<f32>,
        /// What each step found: its time, and the source's frames recorded by then and not yet
        /// played, in the ring, the device's buffer and in flight.
        behind: Vec<(f64, f64)>,
    }

    impl Run {
        /// The lane's latency from `from` until `to`, in frames, on average.
        fn latency(&self, from: f64, to: f64) -> f64 {
            let seen = self
                .behind
                .iter()
                .filter(|seen| (from..to).contains(&seen.0));
            let (count, sum) = seen.fold((0.0, 0.0), |(n, sum), seen| (n + 1.0, sum + seen.1));
            sum / count
        }

        /// The changes of speed the benchmark's skip detector would count (a tone of 3137 Hz, 8
        /// degrees), from `from` seconds of sound on, and the largest change, in frames: the line
        /// through 50 ms of the sound, carried 75 ms on, misses where the sound then is by more
        /// than 0.34 frames. Changes within half a second of one another are one.
        fn speed_changes(&self, from: f64) -> (usize, f64) {
            let at = |out: f64| {
                let next = self.line.partition_point(|&(written, _)| written < out);
                let (a, b) = (self.line[next.max(1) - 1], self.line[next.max(1)]);
                a.1 + (b.1 - a.1) * (out - a.0) / (b.0 - a.0)
            };
            let end = self.line.last().map_or(0.0, |last| last.0);
            let (mut count, mut worst, mut last) = (0, 0.0_f64, f64::MIN);
            let mut out = from * 48_000.0 + 2400.0;
            while out + 3600.0 < end {
                let slope = (at(out) - at(out - 2400.0)) / 2400.0;
                let off = (at(out + 3600.0) - at(out) - slope * 3600.0).abs();
                worst = worst.max(off);
                if off > 0.34 {
                    count += usize::from(out - last > 24_000.0);
                    last = out;
                }
                out += 240.0;
            }
            (count, worst)
        }

        /// How far the fill moved from where it was first held, from `from` on, in frames.
        fn moved(&self, from: f64) -> f64 {
            let found = self.seen.first().map_or(0.0, |seen| seen.set_point);
            self.after(from)
                .map(|seen| (seen.error + seen.set_point - found).abs())
                .fold(0.0, f64::max)
        }

        /// The observations from `from` on.
        fn after(&self, from: f64) -> impl Iterator<Item = &Seen> {
            self.seen.iter().filter(move |seen| seen.t >= from)
        }

        /// The observations from `from` until `to`.
        fn between(&self, from: f64, to: f64) -> impl Iterator<Item = &Seen> {
            self.seen
                .iter()
                .filter(move |seen| (from..to).contains(&seen.t))
        }

        /// The first time from which the fill stays within `fill` frames of its set point and
        /// the offset within `ppm` of `true_ppm`.
        fn converged(&self, fill: f64, true_ppm: f64, ppm: f64) -> Option<f64> {
            let mut since = None;
            for seen in &self.seen {
                if seen.error.abs() <= fill && (seen.ppm - true_ppm).abs() <= ppm {
                    since.get_or_insert(seen.t);
                } else {
                    since = None;
                }
            }
            since
        }

        /// The mean and the standard deviation of the offset from `from` on.
        fn ppm_spread(&self, from: f64) -> (f64, f64) {
            let values: Vec<f64> = self.after(from).map(|seen| seen.ppm).collect();
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            let variance =
                values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64;
            (mean, variance.sqrt())
        }

        /// The largest offset off `true_ppm` from `from` on.
        fn worst_ppm(&self, from: f64, true_ppm: f64) -> f64 {
            self.after(from)
                .map(|seen| (seen.ppm - true_ppm).abs())
                .fold(0.0, f64::max)
        }

        /// The ring's own lowest fill from `from` on.
        fn lowest(&self, from: f64) -> usize {
            self.after(from).map(|seen| seen.len).min().unwrap_or(0)
        }

        /// The ring's own mean fill from `from` until `to`.
        fn mean_len(&self, from: f64, to: f64) -> f64 {
            let lens: Vec<f64> = self.between(from, to).map(|seen| seen.len as f64).collect();
            lens.iter().sum::<f64>() / lens.len() as f64
        }
    }

    /// A lane's capture side delivering packets on a clock `ppm` fast, late by up to `jitter`, now
    /// and then two at once or always several at a time, stamped or not, against a render device
    /// that takes a period at every pass of its own clock and wakes the thread for it, late by up
    /// to `wake_jitter`; and at every wake of the thread the lane's own steps — every packet there
    /// is through [`LaneRing::arrived`] and [`LaneRing::push`] (the chain is left out: what it
    /// makes of a packet is the packet), [`LaneRing::settle_idle`] and [`LaneRing::render`].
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
            burst_size,
            wake_jitter,
            polled,
            stamps,
            stall,
            gap,
            pauses,
            lead,
            early_every,
            shifts,
            slips,
            late,
            odd,
            holds,
            buffer,
            audio,
            source,
            softens,
        } = scenario.clone();
        let mut soft = SoftStop::new();
        soft.set_format(RATE as f32, 1);
        let mut fade = 1.0_f32;
        let mut chain = |block: &mut [f32], wakes: bool| {
            if !softens {
                return;
            }
            let mut wait = 0;
            if wakes {
                soft.forget();
                fade = 0.0;
                wait = block.iter().take_while(|&&sample| sample == 0.0).count();
            }
            soft.process(block, 1);
            for sample in block.iter_mut().skip(wait) {
                *sample *= fade;
                fade = (fade + 1.0 / (FADE_IN_SECONDS * RATE as f32)).min(1.0);
            }
        };
        let targets = Targets::new(quantum_frames(RATE), packet, period);
        let mut lane = LaneRing::new(
            direction,
            targets,
            1,
            RATE,
            crate::RING_CAPACITY_FRAMES - HISTORY_FRAMES,
        );
        let shared = StreamShared::new(false, 1.0);
        let device = Device {
            padding: Cell::new(0),
            buffer: buffer * period,
            playing: Cell::new(false),
            audio,
            out: RefCell::new(vec![0; 4 * buffer * period]),
            played: RefCell::default(),
            last: Cell::new(None),
            steepest: Cell::new(0.0),
            line: RefCell::new(vec![(0.0, 0.0)]),
        };
        let mut quick = late.1;
        let mut slips = slips.into_iter().peekable();
        let capture_every = packet as f64 / (fs * (1.0 + ppm * 1e-6));
        let render_every = period as f64 / fs;
        let burst_size = burst_size.max(1);
        // When packet `n` would be read: once the last packet of its burst has been recorded,
        // late by its jitter, and now and then held back to come with the next one.
        let nominal = |n: u64| {
            let last = (n / burst_size + 1) * burst_size;
            let mut at = last as f64 * capture_every + jitter * noise(n / burst_size, 1);
            if burst_every > 0 && n.is_multiple_of(burst_every) {
                at += capture_every;
            }
            if early_every > 0 && n % early_every == early_every / 2 && at % 20.0 < 12.0 {
                at -= capture_every;
            }
            let shift = |&&(from, _): &&(f64, f64)| last as f64 * capture_every >= from;
            at + shifts.iter().filter(shift).map(|&(_, by)| by).sum::<f64>()
        };
        // A loopback's packets in the gap never come; a microphone's come at its end.
        let lost = |at: f64| {
            direction == DeviceDirection::Output
                && gap.is_some_and(|(from, to)| (from..to).contains(&at))
                || direction == DeviceDirection::Output
                    && pauses.is_some_and(|(from, every, length)| {
                        at >= from && (at - from) % every < length
                    })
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
        let mut silence = vec![0.0_f32; crate::RING_CAPACITY_FRAMES];
        let mut block = vec![0.0_f32; packet];
        let mut produced = 0_usize;
        // The next packet to be drained, and the next whose event wakes the thread.
        let (mut next_ready, mut next_wake) = (0_u64, 0_u64);
        let mut render_wakes = std::collections::VecDeque::new();
        let mut next_pass: Option<f64> = None;
        // A capture side read by polling is read at the thread's poll until the render side wakes
        // it (`super::super::stream::wait_for`).
        let mut next_poll = 0.01_f64;
        let (mut jumps, mut dropped, mut underruns) = (0, 0, 0);
        loop {
            let capture_wake = if polled {
                if device.playing.get() {
                    f64::MAX
                } else {
                    next_poll
                }
            } else {
                ready(next_wake) + wake_jitter * noise(next_wake, 2)
            };
            let render_wake = render_wakes.front().copied().unwrap_or(f64::MAX);
            let pass = next_pass.unwrap_or(f64::MAX);
            let t = capture_wake.min(render_wake).min(pass);
            if t >= seconds {
                break;
            }
            if t == pass {
                // The device's engine takes a period, or plays silence for what it lacks.
                let padding = device.padding.get();
                if padding >= period {
                    device.padding.set(padding - period);
                } else {
                    device.padding.set(0);
                    run.glitches += 1;
                }
                let wake = t + wake_jitter * noise(t.to_bits(), 3);
                let at = render_wakes.partition_point(|&queued| queued <= wake);
                render_wakes.insert(at, wake);
                let slip = slips.next_if(|&(at, _)| at <= t).map_or(0.0, |(_, by)| by);
                let every = if quick > 0 { 0.000_5 } else { render_every };
                quick = quick.saturating_sub(1);
                next_pass = Some(t + every + slip);
                continue;
            }
            if t == render_wake {
                render_wakes.pop_front();
            } else if polled {
                next_poll += 0.01;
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
                let n = next_ready;
                next_ready += 1;
                if lost(nominal(n)) || now - ready(n) > holds {
                    continue;
                }
                for (offset, sample) in block.iter_mut().enumerate() {
                    *sample = if audio {
                        source((produced + offset) as f64 / fs) as f32
                    } else {
                        // Anything but silence: a sound.
                        1e-3
                    };
                }
                produced += packet;
                // Its last frame was recorded a packet after its first, whenever it came.
                let recorded = stamps
                    .map(|jitter| (n + 1) as f64 * capture_every + jitter * noise(n, 4) + lead)
                    .map(|at| at + odd.filter(|odd| odd.0 == n).map_or(0.0, |odd| odd.1))
                    // As `super::super::stream::recorded_at` has it.
                    .map(|at| if lane.is_loopback() { at } else { at.min(now) });
                let sound = block.iter().any(|&sample| sample != 0.0);
                if let Some(wakes) = lane.arrived(now, recorded, packet, sound) {
                    // What the chain makes of the silence for packets lost before it, as
                    // `super::super::stream` runs it (`LaneRing::take_lost`).
                    let lost = lane.take_lost();
                    if lost > 0 {
                        run.synthesized += lost;
                        silence.fill(0.0);
                        chain(&mut silence[..lost], wakes);
                        lane.push(&silence[..lost]);
                    }
                    chain(&mut block, wakes && lost == 0);
                    lane.push(&block);
                }
            }
            lane.settle_idle(now);
            let synthesized = &mut run.synthesized;
            lane.render(&device, &shared, now, |ring, frames| {
                *synthesized += frames;
                silence.fill(0.0);
                chain(&mut silence[..frames], false);
                ring.push(&silence[..frames])
            })
            .expect("the device takes every write");
            if device.playing.get() {
                next_pass.get_or_insert(now + late.0.max(render_every));
            } else {
                next_pass = None;
            }
            let held = (lane.ring.len() + device.padding.get()) as f64;
            run.behind
                .push((now, held + lane.packets.in_flight(now, packet, RATE)));
            let (jumps_now, dropped_now, underruns_now) = (
                shared.jumps.load(Ordering::Relaxed),
                shared.dropped.load(Ordering::Relaxed),
                shared.underruns.load(Ordering::Relaxed),
            );
            if jumps_now > jumps {
                run.jumped_at.push((now, dropped_now - dropped));
                (jumps, dropped) = (jumps_now, dropped_now);
            }
            if underruns_now > underruns {
                run.dry_at.push(now);
                underruns = underruns_now;
            }
            if lane.last_observed == now {
                run.seen.push(Seen {
                    t: now,
                    error: lane.drift.fill() - lane.drift.set_point(),
                    ppm: lane.drift.ppm(),
                    len: lane.ring.len(),
                    set_point: lane.drift.set_point() - targets.goal() as f64,
                });
            }
            run.published.push((
                now,
                f32::from_bits(shared.ppm.load(Ordering::Relaxed)),
                shared.fill.load(Ordering::Relaxed),
                shared.target.load(Ordering::Relaxed),
            ));
        }
        run.underruns = shared.underruns.load(Ordering::Relaxed);
        run.resyncs = shared.resyncs.load(Ordering::Relaxed);
        run.starved = shared.starved.load(Ordering::Relaxed);
        run.jumps = shared.jumps.load(Ordering::Relaxed);
        run.dropped = shared.dropped.load(Ordering::Relaxed);
        run.steepest = device.steepest.get();
        run.line = device.line.take();
        run.played = device.played.take();
        run
    }

    /// What every run should show once its loop has locked: the fill within a sixth of a packet
    /// of its set point and the offset within 30 ppm of the clocks' difference before `limit` —
    /// or, on the output lane with bursts, within a stroll of that: its set point goes down to
    /// the lift at no more than [`STROLL_PPM`], which takes a minute — and from then on the ring well clear of empty, the offset nearly constant. Returns when it
    /// locked and the offset's spread from 110 s on.
    fn assert_locks(run: &Run, scenario: &Scenario, limit: f64, case: &str) -> (f64, f64) {
        let (ppm, packet) = (scenario.ppm, scenario.packet);
        let targets = Targets::new(512, packet, scenario.period);
        let strolls = scenario.direction == DeviceDirection::Output && scenario.burst_size > 1;
        let off = if strolls { 30.0 + STROLL_PPM } else { 30.0 };
        let converged = run
            .converged(packet as f64 / 6.0 + 16.0, ppm, off)
            .unwrap_or(f64::MAX);
        let worst = run
            .after(limit)
            .fold((0.0_f64, 0.0_f64), |(error, off), seen| {
                (error.max(seen.error.abs()), off.max((seen.ppm - ppm).abs()))
            });
        assert!(
            converged < limit,
            "{case}: locked only at {converged:.1} s; after that up to {:.0} frames and {:.1} \
             ppm off",
            worst.0,
            worst.1
        );
        let lowest = run.lowest(converged);
        let highest = run.after(converged).map(|seen| seen.len).max().unwrap_or(0);
        assert!(lowest > HALF_TAPS, "{case}: the ring fell to {lowest}");
        // The rest of a burst, beyond its first packet, is held on top (`Targets::lift`).
        let bursts = (scenario.burst_size.max(1) as usize - 1) * packet;
        assert!(
            highest < targets.ring * 4 + bursts,
            "{case}: the ring rose to {highest}"
        );
        let from = scenario.seconds - 40.0;
        let (mean, spread) = run.ppm_spread(from);
        assert!(
            (mean - ppm).abs() < 15.0,
            "{case}: {mean:.1} ppm on average"
        );
        assert!(
            spread < 10.0,
            "{case}: the offset wanders by {spread:.1} ppm"
        );
        let error = run
            .after(from)
            .map(|seen| seen.error.abs())
            .fold(0.0, f64::max);
        assert!(
            error < packet as f64 / 8.0 + 16.0,
            "{case}: the fill {error:.0} frames off its set point"
        );
        // The set point stays within half a packet of the goal, or where the lift put it.
        let lift = targets.lift(PacketClock::most_packets(packet, 48_000)) as f64;
        for seen in run.after(converged) {
            assert!(
                (-(targets.tolerance() as f64) - 1e-6..=lift).contains(&seen.set_point),
                "{case}: the set point {:.0} off the goal at {:.1} s",
                seen.set_point,
                seen.t
            );
        }
        println!(
            "{case}: locked at {converged:.1} s; from {from:.0} s {:+.1} ppm off, spread \
             {spread:.2} ppm, fill within {error:.1} frames of the set point, ring \
             {lowest}..{highest}",
            mean - ppm
        );
        (converged, spread)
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
                let mut scenario = Scenario::new(ppm, packet, period, 150.0).on(direction);
                if direction == DeviceDirection::Input {
                    // A microphone's packets now and then two at once, and without the stamps:
                    // the arrivals alone.
                    (scenario.jitter, scenario.burst_every) = (0.002, 37);
                    scenario.stamps = None;
                }
                let run = simulate(&scenario);
                let case = format!(
                    "{} lane, {ppm} ppm, packets of {packet}, periods of {period}",
                    direction.key()
                );
                assert_eq!(run.underruns, 0, "{case}: the ring ran dry");
                assert_eq!(run.glitches, 0, "{case}: the device ran dry");
                assert_eq!(run.starved, 0, "{case}: counted a starved device");
                assert_eq!(run.jumps, 0, "{case}: the ring overflowed or jumped");
                // Near the clamp only its last 100 ppm are left to pull the start's error back in,
                // five frames a second: a minute or so to lock.
                let limit = if ppm.abs() > 2000.0 { 90.0 } else { 30.0 };
                let (converged, spread) = assert_locks(&run, &scenario, limit, &case);
                slowest = slowest.max(converged);
                noisiest = noisiest.max(spread);
            }
        }
        println!("locked within {slowest:.1} s, offset spread at most {noisiest:.2} ppm");
    }

    #[test]
    fn packets_that_come_three_or_four_at_a_time_never_run_the_ring_dry() {
        for (burst, packet, ppm, direction, stamped) in [
            (2, 480, 100.0, DeviceDirection::Input, false),
            (3, 480, 100.0, DeviceDirection::Input, false),
            (3, 480, -100.0, DeviceDirection::Input, true),
            (3, 441, 1000.0, DeviceDirection::Output, true),
            (3, 480, -4900.0, DeviceDirection::Output, false),
            (4, 480, 100.0, DeviceDirection::Input, false),
            (4, 480, -300.0, DeviceDirection::Output, true),
            (4, 480, 4900.0, DeviceDirection::Input, true),
        ] {
            // Near the clamp a start primed above its lift has only the clamp's last 100 ppm to
            // come down with: two minutes.
            let (seconds, limit) = if f64::abs(ppm) > 2000.0 {
                (200.0, 120.0)
            } else {
                (150.0, 30.0)
            };
            let mut scenario = Scenario::new(ppm, packet, 480, seconds).on(direction);
            scenario.burst_size = burst;
            if !stamped {
                scenario.stamps = None;
            }
            let run = simulate(&scenario);
            let case = format!(
                "{} lane, {ppm} ppm, packets of {packet} {burst} at a time, {}",
                direction.key(),
                if stamped { "stamped" } else { "not stamped" }
            );
            // The first sound may run dry while the lift learns the bursts — once at most, in its
            // first second and a half — and never after.
            assert!(
                run.resyncs <= 1,
                "{case}: {} resyncs at {:?}",
                run.resyncs,
                run.dry_at
            );
            assert!(
                run.dry_at.iter().all(|&at| at < 2.0),
                "{case}: dry at {:?}",
                run.dry_at
            );
            assert_eq!(run.jumps, 0, "{case}: {:?}", run.jumped_at);
            assert_locks(&run, &scenario, limit, &case);
        }
    }

    #[test]
    fn a_loopback_pause_at_equal_clocks_moves_the_pitch_by_no_more_than_50_ppm() {
        // Render periods as long as a packet and longer (22 ms, as on Bluetooth), pauses of
        // 50 ms to half a second, the source coming back at three phases of the render side's
        // wakes.
        let mut worst = 0.0_f64;
        for (packet, period, pause) in [
            (480, 480, 0.5),
            (441, 480, 0.08),
            (960, 480, 0.5),
            (480, 1056, 0.5),
            (480, 1056, 0.05),
            (144, 960, 0.5),
            (144, 960, 0.08),
            (480, 960, 0.3),
            (480, 960, 0.1),
            (144, 144, 0.5),
            (441, 1056, 0.5),
        ] {
            for from in [40.0, 40.003, 40.007] {
                let case = format!("packets of {packet}, periods of {period}, {pause} s at {from}");
                let mut scenario = Scenario::new(0.0, packet, period, 60.0);
                scenario.gap = Some((from, from + pause));
                let run = simulate(&scenario);
                assert_eq!(run.underruns, 0, "{case}");
                // The silence made up for the pause is cut out, not jumped over: nothing counted.
                assert_eq!(run.jumps, 0, "{case}: {:?}", run.jumped_at);
                let after = run.worst_ppm(from + pause, 0.0);
                assert!(after < 50.0, "{case}: {after:.0} ppm after the pause");
                // The set point found where the ring came back to, inside the region about the
                // goal: no walk.
                let targets = Targets::new(512, packet, period);
                let found = run.after(from + pause).next().expect("observed").set_point;
                assert!(
                    found.abs() <= targets.tolerance() as f64 + 1.0,
                    "{case}: found {found:+.0} off the goal"
                );
                worst = worst.max(after);
            }
        }
        println!("at most {worst:.1} ppm after a pause");
    }

    #[test]
    fn a_loopback_pause_of_two_to_four_packets_neither_runs_the_ring_dry_nor_moves_the_pitch() {
        // Long enough to be taken as a pause (two packets, 20 ms at least, seen at a wake), short
        // enough that the packet clock's gap rule (four packets) would not have started it again
        // by itself: the packets lost in it lagged its chain, and the frames in flight read too
        // many (`LaneRing::render`, the quiet rule).
        let mut worst = 0.0_f64;
        for (packet, period) in [(480, 480), (441, 480), (960, 480), (480, 1056), (441, 1056)] {
            for pause_packets in [2.5, 3.0, 3.5, 4.0] {
                if period > 2 * packet && pause_packets < 3.0 {
                    // A wake every 22 ms may come only after the source is back: no pause.
                    continue;
                }
                for (ppm, stamped) in [(0.0, true), (100.0, true), (-1000.0, true), (100.0, false)]
                {
                    let pause = pause_packets * packet as f64 / 48_000.0;
                    let case = format!(
                        "packets of {packet}, periods of {period}, {ppm} ppm, {}, a pause of \
                         {pause_packets} packets",
                        if stamped { "stamped" } else { "not stamped" }
                    );
                    let mut scenario = Scenario::new(ppm, packet, period, 60.0);
                    scenario.gap = Some((40.0, 40.0 + pause));
                    if !stamped {
                        scenario.stamps = None;
                    }
                    let run = simulate(&scenario);
                    assert!(run.synthesized > 0, "{case}: not taken for a pause");
                    assert_eq!(run.underruns, 0, "{case}: dry at {:?}", run.dry_at);
                    // The silence is cut out, not jumped over: nothing dropped, nothing counted.
                    assert_eq!(
                        (run.jumps, run.dropped),
                        (0, 0),
                        "{case}: {:?}",
                        run.jumped_at
                    );
                    let after = run.worst_ppm(40.0 + pause, ppm);
                    assert!(after < 30.0, "{case}: {after:.0} ppm after the pause");
                    worst = worst.max(after);
                }
            }
        }
        println!("at most {worst:.1} ppm after a short pause");
    }

    #[test]
    fn a_pause_in_a_loopback_that_delivers_in_bursts_never_runs_the_ring_dry() {
        // The quiet rule waits for longer than the bursts take — unless the ring would run dry at
        // a write first, once nothing has come for the quiet wait (`LaneRing::render`).
        for (burst, packet, pause, stamped, polled) in [
            (2, 480, 0.5, true, false),
            (3, 480, 0.5, true, false),
            (3, 480, 0.1, true, false),
            (3, 480, 0.5, false, false),
            (3, 480, 0.5, true, true),
            (6, 480, 0.3, false, false),
            (10, 144, 0.5, false, false),
        ] {
            let case = format!(
                "{burst} packets of {packet} at a time, {}{}, a pause of {pause} s",
                if stamped { "stamped" } else { "not stamped" },
                if polled { ", polled" } else { "" }
            );
            let mut scenario = Scenario::new(100.0, packet, 480, 60.0);
            scenario.burst_size = burst;
            scenario.polled = polled;
            if !stamped {
                scenario.stamps = None;
            }
            scenario.gap = Some((40.0, 40.0 + pause));
            let run = simulate(&scenario);
            assert!(run.synthesized > 0, "{case}: not taken for a pause");
            assert!(
                run.dry_at.iter().all(|&at| at < 2.0),
                "{case}: dry at {:?}",
                run.dry_at
            );
            assert_eq!(run.jumps, 0, "{case}: {:?}", run.jumped_at);
            let after = run.worst_ppm(40.0 + pause, 100.0);
            println!("{case}: at most {after:.1} ppm off after it");
            assert!(after < 100.0, "{case}: {after:.0} ppm after the pause");
        }
    }

    #[test]
    fn a_loopback_whose_packets_now_and_then_come_a_period_late_holds_its_pitch() {
        // A packet a period late, with the next, looks like a pause to the quiet rule; the packets
        // after it tell the packet clock that none was lost (`PacketClock::resume`), and it goes
        // on as before. Verify round 3 found the clock started again at each: a standard deviation
        // 10 to 30 times the base's, and with bursts of three the offset near the clamp. The
        // output lane's loop learns a difference of 1000 ppm within a quarter of a minute, not
        // within seconds, and every such packet starts it afresh: the packets of 20 ms, whose one
        // in 37 comes every 0.74 s, leave it a fiftieth of that to learn for longer. And with
        // bursts of three the silence made up now and then leaves it above its region, from where
        // it strolls back ([`STROLL_PPM`]): up to 100 ppm off, where it was pulled back before.
        for (burst, packet, period, jitter, ppm, mean_off, spread, worst) in [
            (1, 480, 480, 0.002, 100.0, 15.0, 15.0, 50.0),
            (1, 480, 480, 0.002, -1000.0, 15.0, 15.0, 50.0),
            (1, 960, 144, 0.002, -1000.0, 30.0, 25.0, 100.0),
            (2, 480, 480, 0.003, -1000.0, 15.0, 15.0, 75.0),
            (3, 480, 480, 0.003, 100.0, 100.0, 45.0, 200.0),
            (3, 480, 480, 0.003, -1000.0, 100.0, 45.0, 200.0),
        ] {
            let case = format!("{burst} x {packet}/{period} at {ppm} ppm, not stamped");
            let mut scenario = Scenario::new(ppm, packet, period, 150.0);
            (scenario.burst_size, scenario.jitter, scenario.burst_every) = (burst, jitter, 37);
            scenario.stamps = None;
            let run = simulate(&scenario);
            assert!(
                run.synthesized > 0,
                "{case}: no late packet taken for a pause"
            );
            let (mean, sd) = run.ppm_spread(30.0);
            let off = run.worst_ppm(30.0, ppm);
            println!("{case}: mean {mean:.1}, sd {sd:.1}, worst {off:.1} ppm off");
            assert!((mean - ppm).abs() < mean_off, "{case}: mean {mean:.1}");
            assert!(sd < spread, "{case}: sd {sd:.1}");
            assert!(off < worst, "{case}: {off:.1} ppm off");
        }
    }

    #[test]
    fn the_silence_played_for_a_late_loopback_packet_is_counted_as_an_underrun() {
        // Nothing lost: the made-up silence that played where the source's frames belonged is a
        // gap a ring run dry would have played, and counted so — not only as the jump that takes
        // the latency it added back. Verify round 3 found such gaps reported as jumps alone.
        for stamped in [true, false] {
            let case = if stamped { "stamped" } else { "not stamped" };
            let mut scenario = Scenario::new(100.0, 480, 480, 100.0);
            (scenario.burst_size, scenario.burst_every) = (3, 37);
            if !stamped {
                scenario.stamps = None;
            }
            let run = simulate(&scenario);
            println!(
                "{case}: underruns {} resyncs {} jumps {} dropped {}",
                run.underruns, run.resyncs, run.jumps, run.dropped
            );
            assert!(
                run.underruns > 0 && run.resyncs > 0,
                "{case}: no gap counted"
            );
            assert!(run.resyncs >= run.jumps, "{case}: a jump without its gap");
        }
    }

    #[test]
    fn short_stamped_loopback_pauses_amid_late_packets_neither_run_dry_nor_move_the_pitch() {
        // Verify round 4: pauses shorter than the quiet wait, every half second or so, with a
        // packet a period late every 37th. The packets lost in them were read as in flight until
        // the packet clock's window forgot them, and the next late packet ran the ring dry —
        // almost every one: 173-226 times in 150 s, the pitch 40-60 ppm about. A stamp says
        // they were lost, and their length is made up with silence where they were
        // (`LaneRing::arrived`, "Lost packets").
        for ppm in [100.0, -1000.0] {
            for (every, length) in [(0.5, 0.025), (0.25, 0.015)] {
                let case = format!("{ppm} ppm, {length} s every {every} s");
                let mut scenario = Scenario::new(ppm, 480, 480, 70.0);
                (scenario.burst_every, scenario.jitter) = (37, 0.002);
                scenario.pauses = Some((30.0, every, length));
                let run = simulate(&scenario);
                let (mean, sd) = run.ppm_spread(35.0);
                let off = run.worst_ppm(35.0, ppm);
                println!(
                    "{case}: underruns {} resyncs {} jumps {} | mean {mean:.1} sd {sd:.1} \
                     worst {off:.1} ppm off",
                    run.underruns, run.resyncs, run.jumps
                );
                assert!(run.underruns < 480, "{case}: dry at {:?}", run.dry_at);
                assert_eq!(run.jumps, 0, "{case}: {:?}", run.jumped_at);
                assert!(sd < 5.0, "{case}: sd {sd:.1}");
                assert!(off < 30.0, "{case}: {off:.1} ppm off");
            }
        }
    }

    #[test]
    fn a_pause_that_ends_as_the_lane_goes_idle_neither_jumps_nor_waits_dry() {
        // The lane goes idle a second after the last sound and clears its ring; a source back
        // within the render stream's last periods finds it still running, and primes it again
        // without writing. The device's passes meanwhile are counted on its own clock
        // (`LaneRing::count_passes`): verify round 3 found the pass clock standing still, the
        // frames in flight read 4800 too few, 14 dry passes and a jump of 4750 frames.
        for (pause, stamped) in [(1.0, true), (1.0, false), (1.005, true), (1.005, false)] {
            let case = format!(
                "{pause} s, {}",
                if stamped { "stamped" } else { "not stamped" }
            );
            let mut scenario = Scenario::new(100.0, 480, 480, 45.0);
            scenario.gap = Some((40.0, 40.0 + pause));
            if !stamped {
                scenario.stamps = None;
            }
            let run = simulate(&scenario);
            assert_eq!(run.jumps, 0, "{case}: {:?}", run.jumped_at);
            assert!(run.glitches <= 6, "{case}: {} dry passes", run.glitches);
            assert!(run.dry_at.is_empty(), "{case}: dry at {:?}", run.dry_at);
        }
    }

    #[test]
    fn a_short_stall_costs_one_jump_at_once_and_no_minute_of_drain() {
        for (stall, direction) in [
            (0.018, DeviceDirection::Output),
            (0.022, DeviceDirection::Input),
            (0.030, DeviceDirection::Output),
            (0.060, DeviceDirection::Input),
        ] {
            let case = format!("{} lane, a stall of {stall} s", direction.key());
            let mut scenario = Scenario::new(100.0, 480, 480, 110.0).on(direction);
            scenario.stall = Some((80.0, stall));
            let run = simulate(&scenario);
            assert_eq!(run.underruns, 0, "{case}");
            assert_eq!(run.starved, 1, "{case}");
            assert!(run.jumps <= 1, "{case}: {:?}", run.jumped_at);
            let targets = Targets::new(512, 480, 480);
            // Within a second the ring is back where it was before the stall, give or take the
            // packets' phase, and the pitch never moves for it.
            let before = run.mean_len(70.0, 80.0);
            let after = run.mean_len(81.0, 90.0);
            let worst = run.worst_ppm(80.0, 100.0);
            println!(
                "{case}: {} jumps dropping {} frames; the ring {before:.0} before, {after:.0} \
                 after; at most {worst:.0} ppm off",
                run.jumps, run.dropped
            );
            assert!(
                (after - before).abs() < targets.tolerance() as f64 + 48.0,
                "{case}: the ring at {after:.0} after, {before:.0} before"
            );
            assert!(worst < 50.0, "{case}: {worst:.0} ppm off");
        }
    }

    #[test]
    fn a_stall_amid_bursts_without_stamps_costs_a_jump_or_two_and_no_minute_of_drain() {
        // Three packets at a time and no stamps: the burst after the stall may come a wake after
        // the starved one, so the backlog is seen only then, once the packet clock the stall
        // started again has settled (`LaneRing::awaiting`): a second jump within a quarter of a
        // second, if the first, in the stall's own gap, did not take it all.
        let targets = Targets::new(512, 480, 480);
        for (stall, direction) in [
            (0.018, DeviceDirection::Output),
            (0.025, DeviceDirection::Input),
            (0.030, DeviceDirection::Output),
            (0.045, DeviceDirection::Input),
            (0.060, DeviceDirection::Output),
        ] {
            let case = format!("{} lane, a stall of {stall} s", direction.key());
            let mut scenario = Scenario::new(100.0, 480, 480, 110.0).on(direction);
            (scenario.burst_size, scenario.stamps) = (3, None);
            scenario.stall = Some((80.0, stall));
            let run = simulate(&scenario);
            assert_eq!(run.underruns, 0, "{case}");
            assert_eq!(run.starved, 1, "{case}");
            assert!(
                (1..=2).contains(&run.jumps)
                    && run
                        .jumped_at
                        .iter()
                        .all(|&(at, _)| (80.0..80.25).contains(&at)),
                "{case}: {:?}",
                run.jumped_at
            );
            let before = run.mean_len(70.0, 80.0);
            let after = run.mean_len(81.0, 90.0);
            let worst = run.worst_ppm(80.0, 100.0);
            println!(
                "{case}: jumps {:?}; the ring {before:.0} before, {after:.0} after; at most \
                 {worst:.0} ppm off",
                run.jumped_at
            );
            assert!(
                (after - before).abs() < targets.tolerance() as f64,
                "{case}: the ring at {after:.0} after, {before:.0} before"
            );
            assert!(worst < 100.0, "{case}: {worst:.0} ppm off");
        }
    }

    #[test]
    fn a_stall_amid_long_bursts_without_stamps_does_not_stop_the_drift_control() {
        // Bursts longer than the packet clock's gap start it again at every burst, and it never
        // settles: the wait for it after the starvation ends after a window's time
        // (`LaneRing::awaiting`), and the loop goes on holding the fill against the clocks.
        for (burst, packet, ppm, direction) in [
            (6, 480, 100.0, DeviceDirection::Output),
            (6, 480, 300.0, DeviceDirection::Input),
            (8, 480, 100.0, DeviceDirection::Input),
            (10, 480, 100.0, DeviceDirection::Output),
            (10, 144, 100.0, DeviceDirection::Output),
        ] {
            let case = format!(
                "{} lane, {burst} packets of {packet} at a time, {ppm} ppm",
                direction.key()
            );
            let mut scenario = Scenario::new(ppm, packet, 480, 140.0).on(direction);
            (scenario.burst_size, scenario.stamps) = (burst, None);
            scenario.stall = Some((80.0, 0.030));
            let run = simulate(&scenario);
            assert_eq!(run.underruns, 0, "{case}: dry at {:?}", run.dry_at);
            assert_eq!(run.starved, 1, "{case}");
            assert!(
                (1..=2).contains(&run.jumps)
                    && run
                        .jumped_at
                        .iter()
                        .all(|&(at, _)| (80.0..81.0).contains(&at)),
                "{case}: {:?}",
                run.jumped_at
            );
            for from in (81..140).step_by(5) {
                let from = f64::from(from);
                assert!(
                    run.between(from, from + 5.0).count() > 0,
                    "{case}: no observation from {from} s"
                );
            }
            let (mean, _) = run.ppm_spread(110.0);
            assert!(
                (mean - ppm).abs() < 15.0,
                "{case}: {mean:.1} ppm read for {ppm}"
            );
        }
    }

    #[test]
    fn bursts_of_up_to_a_tenth_of_a_second_never_run_the_ring_dry() {
        // However many packets make the burst (`PacketClock::BURST_SECONDS`).
        for (burst, packet, direction, stamped) in [
            (6, 480, DeviceDirection::Output, true),
            (8, 480, DeviceDirection::Input, true),
            (10, 480, DeviceDirection::Output, false),
            (10, 144, DeviceDirection::Input, false),
        ] {
            let mut scenario = Scenario::new(100.0, packet, 480, 150.0).on(direction);
            scenario.burst_size = burst;
            if !stamped {
                scenario.stamps = None;
            }
            let run = simulate(&scenario);
            let case = format!(
                "{} lane, {burst} packets of {packet} at a time, {}",
                direction.key(),
                if stamped { "stamped" } else { "not stamped" }
            );
            assert!(
                run.resyncs <= 1 && run.dry_at.iter().all(|&at| at < 2.0),
                "{case}: dry at {:?}",
                run.dry_at
            );
            assert_eq!(
                (run.jumps, run.synthesized),
                (0, 0),
                "{case}: {:?}",
                run.jumped_at
            );
            assert_locks(&run, &scenario, 30.0, &case);
        }
    }

    #[test]
    fn a_polled_capture_side_with_stamps_holds_as_still_as_an_evented_one() {
        for (ppm, packet, direction) in [
            (100.0, 480, DeviceDirection::Output),
            (-100.0, 441, DeviceDirection::Output),
            (300.0, 480, DeviceDirection::Input),
        ] {
            let mut scenario = Scenario::new(ppm, packet, 480, 150.0).on(direction);
            scenario.polled = true;
            let run = simulate(&scenario);
            let case = format!(
                "{} lane polled, {ppm} ppm, packets of {packet}",
                direction.key()
            );
            assert_eq!(
                (run.underruns, run.glitches, run.jumps),
                (0, 0, 0),
                "{case}"
            );
            assert_locks(&run, &scenario, 30.0, &case);
            // Without stamps the packets' phase comes back, but nothing runs dry.
            scenario.stamps = None;
            let run = simulate(&scenario);
            assert_eq!(
                (run.underruns, run.glitches, run.jumps),
                (0, 0, 0),
                "{case}"
            );
        }
        // A polled capture side that bunches its packets: the packets each read brings lift the
        // set point as an evented one's do, and the loopback's quiet rule waits for the bursts.
        for (burst, direction) in [
            (2, DeviceDirection::Output),
            (3, DeviceDirection::Output),
            (3, DeviceDirection::Input),
        ] {
            let mut scenario = Scenario::new(100.0, 480, 480, 150.0).on(direction);
            (scenario.polled, scenario.burst_size) = (true, burst);
            let run = simulate(&scenario);
            let case = format!("{} lane polled, {burst} at a time", direction.key());
            assert!(
                run.resyncs <= 1 && run.dry_at.iter().all(|&at| at < 2.0),
                "{case}: dry at {:?}",
                run.dry_at
            );
            assert_eq!((run.jumps, run.synthesized), (0, 0), "{case}");
            assert_locks(&run, &scenario, 30.0, &case);
            // Without stamps the bursts' phase moves the offset, but nothing runs dry and no
            // silence is made up between them.
            scenario.stamps = None;
            let run = simulate(&scenario);
            assert_eq!(
                (run.underruns, run.jumps, run.synthesized),
                (0, 0, 0),
                "{case}"
            );
        }
    }

    #[test]
    fn wakes_late_by_up_to_4_ms_do_not_move_the_fill() {
        // Stamped; and a microphone without stamps, its packets one, two or three at a time,
        // whose arrivals alone say when they were due (`PacketClock`, the least lateness).
        for (wake_jitter, direction, burst, stamped, limit) in [
            (0.003, DeviceDirection::Output, 1, true, 30.0),
            (0.004, DeviceDirection::Output, 1, true, 30.0),
            (0.004, DeviceDirection::Input, 1, true, 30.0),
            (0.004, DeviceDirection::Input, 1, false, 40.0),
            (0.004, DeviceDirection::Input, 2, false, 30.0),
            (0.003, DeviceDirection::Input, 3, false, 30.0),
            (0.004, DeviceDirection::Input, 3, false, 30.0),
        ] {
            let mut scenario = Scenario::new(100.0, 480, 480, 150.0).on(direction);
            (scenario.wake_jitter, scenario.burst_size) = (wake_jitter, burst);
            if !stamped {
                scenario.stamps = None;
            }
            let run = simulate(&scenario);
            let case = format!(
                "{} lane, wakes up to {wake_jitter} s late, {burst} at a time, {}",
                direction.key(),
                if stamped { "stamped" } else { "not stamped" }
            );
            assert_eq!(
                (run.underruns, run.glitches, run.jumps),
                (0, 0, 0),
                "{case}"
            );
            assert_locks(&run, &scenario, limit, &case);
        }
    }

    /// The output lane as the owner's virtual device feeds it: every tenth packet or so comes with
    /// the one before, in spells, and the stamps run 20 ms ahead — or there are none.
    fn paired(ppm: f64, stamped: bool, seconds: f64) -> Scenario {
        let mut scenario = Scenario::new(ppm, 480, 480, seconds);
        (scenario.early_every, scenario.lead, scenario.jitter) = (10, 0.02, 0.001);
        scenario.stamps = stamped.then_some(0.000_6);
        scenario
    }

    #[test]
    fn packets_that_come_early_by_spells_do_not_move_the_pitch() {
        for ppm in [0.0, 30.0, -30.0] {
            let run = simulate(&paired(ppm, true, 120.0));
            let (changes, worst) = run.speed_changes(1.0);
            let off = run.worst_ppm(10.0, ppm);
            println!("{ppm} ppm, stamped: {changes} changes, {worst:.3} frames, {off:.1} ppm off");
            assert_eq!((run.underruns, run.glitches, run.jumps), (0, 0, 0));
            assert_eq!(changes, 0, "{ppm} ppm: up to {worst:.2} frames");
            assert!(off < 15.0, "{ppm} ppm: {off:.1} ppm off");

            let run = simulate(&paired(ppm, false, 120.0));
            let (changes, worst) = run.speed_changes(1.0);
            let off = run.worst_ppm(10.0, ppm);
            println!("{ppm} ppm, not stamped: {changes} changes, {worst:.3} frames, {off:.1} off");
            assert_eq!((run.underruns, run.glitches, run.jumps), (0, 0, 0));
            assert_eq!(changes, 0, "{ppm} ppm: up to {worst:.2} frames");
            // The arrivals alone: a spell of pairs moves the fill the loop reads by a packet, which
            // it takes for a step once it has lasted; what it follows until then, and the jitter of
            // the arrivals, stays below the least change of speed the detector counts at once.
            assert!(off < 100.0, "{ppm} ppm: {off:.1} ppm off");
        }
    }

    #[test]
    fn packets_that_come_early_without_a_lead_have_no_silence_made_up() {
        for lead in [0.0, 0.000_5, 0.001, 0.001_4] {
            for ppm in [0.0, 30.0, -30.0] {
                let mut scenario = paired(ppm, true, 60.0);
                scenario.lead = lead;
                let run = simulate(&scenario);
                let (changes, worst) = run.speed_changes(1.0);
                let off = run.worst_ppm(10.0, ppm);
                let case = format!("a lead of {lead} s, {ppm} ppm");
                println!("{case}: {} made up, {off:.1} ppm off", run.synthesized);
                assert_eq!(
                    (run.synthesized, run.underruns, run.glitches, run.jumps),
                    (0, 0, 0, 0),
                    "{case}"
                );
                assert_eq!(changes, 0, "{case}: up to {worst:.2} frames");
                // Stamps a little ahead of now are read as the arrival, with its jitter: as above.
                assert!(off < 100.0, "{case}: {off:.1} ppm off");
            }
        }
    }

    #[test]
    fn a_lead_or_a_device_that_steps_does_not_move_the_pitch() {
        for stamped in [true, false] {
            for (case, gap, shifts, slips) in [
                (
                    "a packet's lead lost 50 ms after a pause, and won back",
                    Some((40.0, 40.42)),
                    vec![(40.47, 0.01), (60.0, -0.01)],
                    vec![],
                ),
                (
                    "the device 5 ms early, then 4 ms late",
                    None,
                    vec![],
                    vec![(40.0, -0.005), (60.0, 0.004)],
                ),
            ] {
                let mut scenario = paired(0.0, stamped, 90.0);
                scenario.early_every = 0;
                (scenario.gap, scenario.shifts, scenario.slips) = (gap, shifts, slips);
                let run = simulate(&scenario);
                let (changes, worst) = run.speed_changes(1.0);
                let off = run.worst_ppm(10.0, 0.0);
                let case = format!("{case}, stamped: {stamped}");
                println!("{case}: {changes} changes, {worst:.3} frames, {off:.1} ppm off");
                assert_eq!(
                    (run.underruns, run.glitches, run.jumps),
                    (0, 0, 0),
                    "{case}: dry at {:?}",
                    run.dry_at
                );
                assert_eq!(changes, 0, "{case}: up to {worst:.2} frames");
                assert!(off < 30.0 + STROLL_PPM, "{case}: {off:.1} ppm off");
            }
        }
    }

    #[test]
    fn a_thread_that_was_away_costs_no_second_hole_whatever_the_lead() {
        for lead in [0.0, 0.004, 0.012, 0.021, 0.03, 0.036] {
            // Away at the stream's start, before the first packet is read, or in the middle.
            for (from, length) in [
                (0.0, 0.04),
                (0.0, 0.08),
                (0.0, 0.127),
                (5.0, 0.05),
                (5.0, 0.09),
                (5.0, 0.12),
                (5.0, 0.15),
                (5.0, 0.3),
                (5.0, 0.45),
            ] {
                let mut scenario = paired(0.0, true, 15.0);
                (scenario.early_every, scenario.lead) = (0, lead);
                (scenario.stall, scenario.holds) = (Some((from, length)), 0.2);
                let run = simulate(&scenario);
                scenario.stall = None;
                let usual = simulate(&scenario).latency(10.0, 15.0);
                let off = run.latency(10.0, 15.0) - usual;
                let case = format!("a lead of {lead} s, away for {length} s at {from} s");
                println!(
                    "{case}: {} made up, {off:.0} frames later, jumps {:?}",
                    run.synthesized, run.jumped_at
                );
                assert_eq!((run.synthesized, run.underruns), (0, 0), "{case}");
                assert!(run.jumps <= 1, "{case}: {:?}", run.jumped_at);
                assert!(off < 500.0, "{case}: {off:.0} frames later than usual");
            }
        }
    }

    #[test]
    fn one_odd_stamp_puts_no_hole_into_the_sound() {
        for lead in [0.0, 0.02] {
            for by in [
                0.004, 0.006, 0.008, 0.02, 0.045, 0.09, 0.2, -0.004, -0.006, -0.008, -0.02, -0.045,
                -0.2,
            ] {
                let mut scenario = paired(0.0, true, 15.0);
                (scenario.lead, scenario.odd) = (lead, Some((500, by)));
                let run = simulate(&scenario);
                let (changes, worst) = run.speed_changes(1.0);
                let case = format!("a lead of {lead} s, one stamp {by} s off");
                println!("{case}: {} made up, {worst:.3} frames", run.synthesized);
                assert_eq!(
                    (run.synthesized, run.jumps, run.underruns),
                    (0, 0, 0),
                    "{case}"
                );
                assert_eq!(changes, 0, "{case}: up to {worst:.2} frames");
            }
        }
    }

    #[test]
    fn sounds_that_follow_one_another_are_all_played_as_soon_as_the_first() {
        for late in [0.01, 0.013, 0.016, 0.019] {
            let mut scenario = paired(0.0, true, 40.0);
            // Two seconds of sound in every four: the lane goes idle in between.
            (scenario.pauses, scenario.late) = (Some((2.0, 4.0, 2.0)), (late, 0));
            let run = simulate(&scenario);
            let each: Vec<f64> = (0..10)
                .map(|n| run.latency(f64::from(n) * 4.0 + 0.5, f64::from(n) * 4.0 + 1.9))
                .collect();
            println!("the first pass after {late} s: {each:.0?}");
            let most = each.iter().copied().fold(0.0, f64::max);
            assert!(most < each[0] + 300.0, "{late} s: {each:.0?}");
            assert_eq!((run.underruns, run.jumps), (0, 0), "{late}");
        }
    }

    #[test]
    fn a_slow_start_of_the_loop_catches_clocks_far_apart_before_the_ring_runs_dry() {
        for stamped in [true, false] {
            for (ppm, furthest) in [
                (0.0, 24.0),
                (30.0, 24.0),
                (300.0, 96.0),
                (1000.0, 200.0),
                (4900.0, 400.0),
            ] {
                for ppm in [ppm, -ppm] {
                    let run = simulate(&paired(ppm, stamped, 60.0));
                    let (moved, lowest) = (run.moved(0.0), run.lowest(0.0));
                    // Without stamps a spell of pairs is read as a packet more.
                    let furthest = furthest + if stamped { 0.0 } else { 480.0 };
                    let case = format!("{ppm} ppm, stamped: {stamped}");
                    println!("{case}: the fill moved by {moved:.0}, the ring at least {lowest}");
                    assert_eq!(
                        (run.underruns, run.glitches, run.jumps),
                        (0, 0, 0),
                        "{case}"
                    );
                    assert!(moved < furthest, "{case}: the fill moved by {moved:.0}");
                    assert!(lowest > 240, "{case}: the ring fell to {lowest}");
                }
            }
        }
    }

    /// The output lane, its device's first pass `late` seconds after the stream's start and six more
    /// right after it, as a codec that has slept wakes.
    fn slept(late: f64, buffer: usize, source: fn(f64) -> f64, seconds: f64) -> Scenario {
        let mut scenario = paired(0.0, true, seconds);
        scenario.late = (late, if late > 0.0 { 6 } else { 0 });
        (scenario.buffer, scenario.audio, scenario.source) = (buffer, true, source);
        scenario
    }

    /// Noise of the same power everywhere, the louder the lower, as music is.
    fn music(t: f64) -> f64 {
        (0..40_u64)
            .map(|n| {
                let hz = 60.0 * 1.15_f64.powi(n as i32) * (1.0 + 0.1 * noise(n, 5));
                let beat = 2.0 * PI * (1.0 + 4.0 * noise(n, 6)) * t;
                (2.0 * PI * (hz * t + noise(n, 7)) + 3.0 * beat.sin()).sin() / hz.powf(0.3)
            })
            .sum::<f64>()
            * 0.2
    }

    #[test]
    fn a_device_that_starts_late_plays_the_beginning_of_the_sound() {
        // A chirp, each moment of it like no other; its first 100 ms against what is played.
        let chirp = |t: f64| (2.0 * PI * (300.0 * t + 2000.0 * t * t)).sin() * 0.5;
        for buffer in [4, 10] {
            for late in [0.0, 0.05, 0.29, 0.7, 2.0] {
                let case = format!("{late} s late, a buffer of {buffer} periods");
                let run = simulate(&slept(late, buffer, chirp, 6.0));
                // What neither the buffer nor the ring could hold is gone: the buffer has the
                // first of it.
                let kept = if late < 0.3 { 4800 } else { 480 * buffer };
                let off = (0..kept)
                    .map(|n| (f64::from(run.played[n]) - chirp(n as f64 / 48_000.0)).abs())
                    .fold(0.0, f64::max);
                println!(
                    "{case}: {off:.4} off; starved {}, dropped {}, jumps {:?}, dry {:?}",
                    run.starved, run.dropped, run.jumped_at, run.dry_at
                );
                assert!(off < 0.01, "{case}: {off:.3} off the beginning");
                assert_eq!(run.underruns, 0, "{case}: dry at {:?}", run.dry_at);
                if late == 0.0 {
                    assert_eq!((run.starved, run.jumps, run.dropped), (0, 0, 0), "{case}");
                }
                if late < 0.3 {
                    assert!(run.jumps <= 1, "{case}: {:?}", run.jumped_at);
                }
            }
        }
    }

    #[test]
    fn a_short_sound_is_played_whole_by_a_device_that_starts_late() {
        // 200 ms; then the source stops, or goes on delivering silence.
        let sound = |t: f64| {
            if t < 0.2 {
                (2.0 * PI * (300.0 * t + 2000.0 * t * t)).sin() * 0.5
            } else {
                0.0
            }
        };
        for stops in [true, false] {
            for late in [0.0, 0.05, 0.29, 0.7, 2.0] {
                let case = format!("{late} s late, the source stops: {stops}");
                let mut scenario = slept(late, 10, sound, 6.0);
                if stops {
                    scenario.gap = Some((0.201, 9.0));
                }
                let run = simulate(&scenario);
                let off = (0..9600)
                    .map(|n| (f64::from(run.played[n]) - sound(n as f64 / 48_000.0)).abs())
                    .fold(0.0, f64::max);
                println!(
                    "{case}: {off:.4} off; dropped {}, starved {}",
                    run.dropped, run.starved
                );
                assert!(off < 0.01, "{case}: {off:.3} off");
                assert_eq!(run.underruns, 0, "{case}");
            }
        }
    }

    #[test]
    fn a_source_that_pauses_while_the_lane_catches_up_loses_nothing_at_once() {
        // Back before the ring has played out, and after.
        for (from, to) in [(0.6, 0.7), (0.6, 1.3)] {
            let mut scenario = slept(0.29, 10, music, 6.0);
            scenario.gap = Some((from, to));
            let usual = simulate(&slept(0.0, 10, music, 6.0));
            let run = simulate(&scenario);
            let case = format!("quiet from {from} to {to} s");
            println!("{case}: jumps {:?}, dropped {}", run.jumped_at, run.dropped);
            assert_eq!((run.underruns, run.starved), (0, 0), "{case}");
            // The catch-up's cuts alone, counted as one.
            assert_eq!(run.jumps, 1, "{case}: {:?}", run.jumped_at);
            let off = run.latency(5.0, 6.0) - usual.latency(5.0, 6.0);
            assert!(off.abs() < 600.0, "{case}: {off:.0} frames behind");
        }
    }

    #[test]
    fn a_microphone_is_not_kept_for_a_cable_that_starts_late() {
        let mut scenario = slept(0.29, 10, music, 3.0).on(DeviceDirection::Input);
        (scenario.lead, scenario.early_every) = (0.0, 0);
        let run = simulate(&scenario);
        // One jump back, at the first writes after the cable has started.
        assert!((1..=2).contains(&run.jumps), "{:?}", run.jumped_at);
        assert!(run.dropped > 9600, "{} frames dropped", run.dropped);
    }

    #[test]
    fn a_catch_up_is_heard_neither_as_a_step_nor_as_a_hole_and_is_soon_over() {
        let tone: fn(f64) -> f64 = |t| (2.0 * PI * 440.0 * t).sin() * 0.5;
        let high: fn(f64) -> f64 = |t| (2.0 * PI * 3137.0 * t).sin() * 0.5;
        for (name, source) in [("440 Hz", tone), ("3137 Hz", high), ("music", music)] {
            let usual = simulate(&slept(0.0, 10, source, 8.0));
            let run = simulate(&slept(0.29, 10, source, 8.0));
            let power = |played: &[f32]| {
                let sum: f32 = played.iter().map(|sample| sample * sample).sum();
                10.0 * (sum / played.len() as f32).log10()
            };
            // Over 10 ms, the cross-fade's own length: no quieter or louder than the sound is.
            let levels = |run: &Run| {
                run.played[4800..4 * 48_000]
                    .chunks(480)
                    .map(power)
                    .fold((f32::MAX, f32::MIN), |(low, high), level| {
                        (low.min(level), high.max(level))
                    })
            };
            let ((low, high), (lowest, highest)) = (levels(&usual), levels(&run));
            let (over, _) = run
                .behind
                .iter()
                .rfind(|seen| seen.1 > usual.latency(6.0, 8.0) + 480.0)
                .expect("behind at first");
            println!(
                "{name}: steepest {:.4} against {:.4}; {lowest:.1}..{highest:.1} dB against \
                 {low:.1}..{high:.1}; dropped {}; over at {over:.2} s; latency {:.0} against {:.0}",
                run.steepest,
                usual.steepest,
                run.dropped,
                run.latency(6.0, 8.0),
                usual.latency(6.0, 8.0)
            );
            assert!(run.steepest <= usual.steepest * 1.02, "{name}: a step");
            assert!(
                lowest > low - 3.0 && highest < high + 3.0,
                "{name}: the level"
            );
            assert_eq!((run.underruns, run.starved, run.jumps), (0, 0, 1), "{name}");
            assert!((1.5..3.4).contains(over), "{name}: over at {over:.2} s");
            assert!(
                (run.latency(6.0, 8.0) - usual.latency(6.0, 8.0)).abs() < 480.0,
                "{name}: {:.0} frames behind",
                run.latency(6.0, 8.0)
            );
        }
    }

    #[test]
    fn a_catch_up_leaves_out_no_hit_of_a_rhythm() {
        fn every(t: f64) -> f64 {
            (t + 0.065) % 0.125
        }
        fn hiss(t: f64) -> f64 {
            2.0 * noise((t * 48_000.0).round() as u64, 8) - 1.0
        }
        fn click(t: f64) -> f64 {
            0.002 * hiss(t) + f64::from(every(t) < 0.002) * 0.5 * (2.0 * PI * 2000.0 * t).sin()
        }
        fn hum(t: f64) -> f64 {
            0.05 * (2.0 * PI * 100.0 * t).sin() + click(t)
        }
        fn drum<const MS: u64>(t: f64) -> f64 {
            (0.002 + 0.5 * (-every(t) * 1000.0 / MS as f64).exp()) * hiss(t)
        }
        type Source = fn(f64) -> f64;
        let sources: [(&str, Source); 6] = [
            ("clicks", click),
            ("clicks over a hum", hum),
            ("2 ms", drum::<2>),
            ("4 ms", drum::<4>),
            ("8 ms", drum::<8>),
            ("15 ms", drum::<15>),
        ];
        // Where a hit starts: 2 ms much louder than the 10 ms before them.
        let hits = |run: &Run| {
            let peaks: Vec<f32> = run
                .played
                .chunks(96)
                .map(|chunk| chunk.iter().fold(0.0, |peak, frame| frame.abs().max(peak)))
                .collect();
            let mut at: Vec<usize> = Vec::new();
            for n in 5..peaks.len() {
                let before = peaks[n - 5..n].iter().copied().fold(0.0, f32::max);
                if peaks[n] > 0.2 && peaks[n] > before && at.last().is_none_or(|last| n - last > 25)
                {
                    at.push(n);
                }
            }
            at
        };
        for (name, source) in sources {
            for late in [0.2, 0.25, 0.29, 0.33, 0.36] {
                let run = simulate(&slept(late, 10, source, 8.0));
                let at = hits(&run);
                let gaps: Vec<usize> = at.windows(2).map(|two| 2 * (two[1] - two[0])).collect();
                let (over, _) = run
                    .behind
                    .iter()
                    .rfind(|seen| seen.1 > run.latency(7.0, 8.0) + 480.0)
                    .expect("behind at first");
                println!(
                    "{name}, {late} s late: {:?}; over at {over:.2} s",
                    &gaps[..24]
                );
                assert!(
                    gaps.iter().all(|gap| (60..=140).contains(gap)),
                    "{name}, {late} s late: {gaps:?}"
                );
                assert!(*over < 4.5, "{name}, {late} s late: over at {over:.2} s");
            }
        }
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
                run.steepest <= slope * (1.0 + (MAX_PPM * 1e-6) as f32) * 1.0001,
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
            assert!(run.lowest(1.0) > 0, "{case}: the ring emptied");
            assert_eq!(run.jumps, 0, "{case}");
            let error = run
                .after(30.0)
                .map(|seen| seen.error.abs())
                .fold(0.0, f64::max);
            assert!(
                error < targets.packet as f64 / 6.0 + 16.0,
                "{case}: {error:.0} frames off the set point once the source came back"
            );
            // While the source is quiet the status shows the ring as it is: what the silence
            // keeps it at (`Targets::quiet`), not the fill from before.
            let quiet = run
                .published
                .iter()
                .filter(|seen| (10.1..10.45).contains(&seen.0))
                .map(|seen| seen.2)
                .collect::<Vec<_>>();
            assert!(!quiet.is_empty(), "{case}");
            assert!(
                quiet
                    .iter()
                    .all(|&fill| fill.abs_diff(targets.quiet() as u32) <= targets.packet as u32),
                "{case}: {quiet:?}"
            );
        }
    }

    /// The sound the soft stops are tried on: a bass and a tone, at no round number of cycles a packet.
    fn played(t: f64) -> f64 {
        0.3 * (2.0 * PI * 97.0 * t).sin() + 0.15 * (2.0 * PI * 443.0 * t).cos()
    }

    /// [`played`], with digital silence for `MS` milliseconds from 2.0037 s on.
    fn halts<const MS: u64>(t: f64) -> f64 {
        let since = t - 2.0037;
        if (0.0..MS as f64 / 1000.0).contains(&since) {
            0.0
        } else {
            played(t)
        }
    }

    /// [`played`] from 1 s on as a browser seeks in it: 300 ms of sound, then 30 to 300 ms of nothing.
    fn seeks(t: f64) -> f64 {
        let spell = ((t - 1.0) / 0.61).floor().max(0.0);
        let at = t - 1.0 - spell * 0.61;
        let nothing = 0.03 + 0.27 * (spell * 0.37).fract();
        if t < 1.0 || at >= nothing {
            played(t + spell * 0.0013)
        } else {
            0.0
        }
    }

    #[test]
    fn a_source_that_stops_and_comes_back_makes_no_step() {
        type Halt = (f64, fn(f64) -> f64);
        const HALTS: [Halt; 5] = [
            (0.005, halts::<5>),
            (0.012, halts::<12>),
            (0.05, halts::<50>),
            (0.3, halts::<300>),
            (2.0, halts::<2000>),
        ];
        let usual = (0.3 * 97.0 + 0.15 * 443.0) * 2.0 * PI / 48_000.0;
        for (packet, period) in [(441, 480), (480, 480), (1024, 480), (1056, 1056)] {
            let mut cases = vec![("seeks".to_owned(), None, seeks as fn(f64) -> f64)];
            for (length, halts) in HALTS {
                cases.push((format!("{length} s of silence"), None, halts));
                // The loopback delivers nothing meanwhile.
                let gap = Some((2.0, 2.0 + length.max(0.01)));
                cases.push((format!("{length} s without packets"), gap, played));
            }
            for (case, gap, source) in cases {
                let case = format!("{case}, packets of {packet}, periods of {period}");
                let mut scenario = Scenario::new(40.0, packet, period, 6.0);
                (scenario.audio, scenario.gap, scenario.source) = (true, gap, source);
                let hard = simulate(&scenario);
                scenario.softens = true;
                let soft = simulate(&scenario);
                assert_eq!(soft.underruns, hard.underruns, "{case}");
                assert_eq!(soft.jumps, hard.jumps, "{case}");
                let (hard, soft) = (f64::from(hard.steepest), f64::from(soft.steepest));
                assert!(
                    hard > 4.0 * usual,
                    "{case}: {:.2} as it comes",
                    hard / usual
                );
                assert!(soft < 1.2 * usual, "{case}: {:.2}", soft / usual);
            }
        }
    }

    #[test]
    fn a_test_sound_over_silent_packets_wakes_an_idle_lane_which_idles_again_after_it() {
        // The engine's stream of silence into the virtual device: silent packets every 10 ms.
        // While the calibration's test sound is asked for or plays, the stream thread counts them
        // as sound (`LaneDsp::wants_to_run`); before and after, they are silence as ever.
        let targets = Targets::new(512, 480, 480);
        let mut lane = LaneRing::new(DeviceDirection::Output, targets, 2, 48_000, 16_384);
        let packet = 480;
        let mut now = 0.0;
        let mut step = |lane: &mut LaneRing, sound: bool| {
            now += 0.01;
            let taken = lane.arrived(now, None, packet, sound);
            lane.settle_idle(now);
            (now, taken)
        };
        for _ in 0..50 {
            let (_, taken) = step(&mut lane, false);
            assert_eq!(taken, None, "silence alone leaves an idle lane idle");
        }
        assert!(lane.is_idle());
        // The request: the first packet starts the lane with a fade in, every one after is run.
        let (_, first) = step(&mut lane, true);
        assert_eq!(first, Some(true));
        for _ in 0..250 {
            let (_, taken) = step(&mut lane, true);
            assert_eq!(
                taken,
                Some(false),
                "the whole test sound is run through the chain"
            );
            assert!(!lane.is_idle());
        }
        // Over: the silence plays on for a second, the lane with it, and then it is idle again.
        let mut idle_at = None;
        for _ in 0..150 {
            let (at, _) = step(&mut lane, false);
            if lane.is_idle() && idle_at.is_none() {
                idle_at = Some(at);
            }
        }
        let idle_at = idle_at.expect("idle again");
        // The last packet counted as sound came at 3.01 s.
        let over = 0.01 * 301.0;
        assert!(
            (idle_at - over - IDLE_AFTER.as_secs_f64()).abs() < 0.05,
            "idle {idle_at} s, a second after the sound"
        );
    }

    #[test]
    fn a_lane_gone_idle_reports_an_empty_ring_read_at_no_offset() {
        // The application stops for two and a half seconds: the lane goes idle after one.
        let mut scenario = Scenario::new(200.0, 480, 480, 30.0);
        scenario.gap = Some((10.0, 12.5));
        let run = simulate(&scenario);
        assert_eq!(run.underruns, 0);
        let idle = run
            .published
            .iter()
            .filter(|seen| (11.2..12.4).contains(&seen.0))
            .collect::<Vec<_>>();
        assert!(!idle.is_empty());
        assert!(
            idle.iter().all(|seen| seen.1 == 0.0 && seen.2 == 0),
            "{idle:?}"
        );
        // What is published while playing is the loop's own.
        let (t, ppm, fill, target) = *run.published.last().expect("a step");
        assert!(t > 29.0);
        assert!((f64::from(ppm) - 200.0).abs() < 30.0, "{ppm}");
        assert!(fill.abs_diff(target) < 100, "{fill} against {target}");
    }

    #[test]
    fn a_microphone_that_comes_late_is_never_made_up_with_silence() {
        // The microphone's packets stop for a fifth of a second and then come all at once: late
        // data, not a quiet source. The ring runs dry and says so; nothing is invented.
        let mut scenario = Scenario::new(80.0, 480, 480, 40.0).on(DeviceDirection::Input);
        scenario.gap = Some((10.0, 10.2));
        let run = simulate(&scenario);
        assert_eq!(run.synthesized, 0, "a microphone is never padded");
        assert!(
            run.underruns > 0,
            "a ring a late microphone ran dry is an underrun"
        );
        assert_eq!(run.resyncs, 1);
        // And once the packets come, the lane is back at its set point, which a late packet
        // does not lift.
        let error = run
            .after(30.0)
            .map(|seen| seen.error.abs())
            .fold(0.0, f64::max);
        assert!(error < 100.0, "{error:.0} frames off the set point");
        let targets = Targets::new(512, 480, 480);
        let high = run
            .after(30.0)
            .map(|seen| seen.set_point)
            .fold(f64::MIN, f64::max);
        assert!(
            high <= targets.tolerance() as f64 + 1.0,
            "the set point {high:.1} over the goal"
        );
        // The same lane on time pads nothing either, and never runs dry.
        let scenario = Scenario::new(80.0, 480, 480, 20.0).on(DeviceDirection::Input);
        let run = simulate(&scenario);
        assert_eq!((run.synthesized, run.underruns), (0, 0));
    }

    #[test]
    fn a_late_thread_is_counted_as_a_starved_device_not_as_an_underrun() {
        // The thread wakes 25 ms late once: the device's period and a half of cushion is gone,
        // and it played silence for the rest — which the ring jumps back over, once.
        let mut scenario = Scenario::new(50.0, 480, 480, 20.0);
        scenario.stall = Some((8.0, 0.025));
        let run = simulate(&scenario);
        assert!(run.glitches >= 1, "the device ran dry");
        assert_eq!(run.starved, 1, "counted, once");
        assert_eq!(run.underruns, 0, "the ring had the frames all along");
        assert!(run.jumps <= 1, "{:?}", run.jumped_at);
        assert!(
            run.jumped_at
                .iter()
                .all(|&(at, _)| (8.0..8.1).contains(&at)),
            "at once: {:?}",
            run.jumped_at
        );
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
        // At once the ring is back within reach of its goal, for good.
        let back = run
            .after(10.15)
            .find(|seen| seen.len.abs_diff(targets.ring) < targets.band)
            .map_or(f64::MAX, |seen| seen.t);
        assert!(back < 10.2, "back at {back:.2} s");
        let highest = run.after(10.2).map(|seen| seen.len).max().unwrap_or(0);
        assert!(highest < targets.goal() + targets.far, "{highest}");

        // A stall long enough to overflow the ring: the oldest frames go at once, in one jump.
        let mut scenario = Scenario::new(50.0, 480, 480, 30.0);
        scenario.stall = Some((10.0, 0.5));
        let run = simulate(&scenario);
        assert_eq!(run.jumps, 1, "one jump: {:?}", run.jumped_at);
        assert!(run.dropped > 16_000, "{} frames dropped", run.dropped);
        assert_eq!(run.underruns, 0);
        let highest = run.after(10.6).map(|seen| seen.len).max().unwrap_or(0);
        assert!(highest < targets.goal() + targets.far, "{highest}");
    }
}
