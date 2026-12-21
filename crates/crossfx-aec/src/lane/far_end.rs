//! The echo canceller's far end: what the user hears, looped back from the real playback endpoint
//! that plays it, and brought onto the microphone's clock before it reaches the canceller
//! (`docs/1.1.0-windows-aec.md`, "The far end").
//!
//! ```text
//! loopback packets (the far device's clock), stamped
//!    │ placed on one time line by their stamps: gaps filled with zeros, silence made up
//!    ▼
//! FarFifo ── the ring's interpolator, read at the drift control's ratio ──► per microphone packet,
//!                                                                          as many far frames
//! ```
//!
//! # One time line
//!
//! AEC3 follows a delay that wanders a little, but not a jump in it nor two clocks
//! (`crossfx_aec`, "The far end's clock and delay"). So every far frame the canceller is given
//! has its place on the performance counter's time line, which the microphone's packets are
//! stamped on too, and the FIFO between the two is held — by the output lane's own drift control
//! ([`DriftControl`], the PI loop on the fill with the frames in flight, and [`FrameRing`]'s
//! interpolator) — at a fill that stands for a constant delay between the far frame handed to the
//! canceller and the microphone frame processed with it. Every microphone packet takes exactly as
//! many far frames as it has frames, whatever the far end did: the two sides' counts stay equal.
//!
//! * **A gap** — a loopback packet stamped later than the end of the one before by more than
//!   [`GAP_PACKETS`] of a packet (packets the endpoint lost, a glitch) — is filled with exactly as
//!   many zeros as its stamp says were missing, so the delay does not move.
//! * **A quiet far end.** A loopback delivers no packets at all while nothing plays. Once none has
//!   come for the quiet wait (two packets, 20 ms at least: `super::ring::quiet_after`'s) and the
//!   FIFO holds too little for the next read, the FIFO is kept at the drift control's set point
//!   with zeros at every read — the rate the microphone takes them at, which the loop knows — and
//!   the loop holds still: a FIFO of zeros says nothing of the clocks (verified review Q1-F8: the
//!   output lane's quiet path, which starts its loop afresh, moved the pitch by up to a thousand
//!   ppm after a pause; the far FIFO does not take it). The newest of those zeros stands for the
//!   microphone's time of the read.
//! * **The sound comes back.** The first packet after a quiet spell is put where its stamp says:
//!   the made-up zeros that lie after its first frame are cut out, or, if the far end was away
//!   for longer than they cover, the zeros it lacks are added before it. A packet stamped
//!   earlier than the zeros the canceller has been given already — a loopback that delivers in
//!   bursts, a backlog at the stream's start — loses the frames whose time has passed: the
//!   canceller had silence for them, and the delay stays where it was.
//! * **A late packet.** A read that finds the FIFO short before the quiet wait is over gets zeros
//!   for what it lacks, counted ([`FarStats::late_frames`]); the packet, when it comes, is put by
//!   its stamp, as after a quiet spell.
//!
//! The stamps are what makes this work. A loopback packet without one (WASAPI marks its stamp
//! wrong, or gives none) is placed by when it came instead, which is a little late, and only
//! after made-up zeros; packets that follow each other are then taken as they come.
//!
//! # The fill: small
//!
//! Every frame the FIFO holds delays the far end against its echo, and AEC3 cannot cancel an echo
//! that reaches the microphone before its far end reaches the canceller. The echo comes some 30
//! to 60 ms after the loopback has the frame (the render device's buffer, the converters, the
//! microphone's buffer and period). The FIFO is held at a loopback packet, the interpolator's
//! look-ahead and [`JITTER_SECONDS`] ([`far_targets`]): 13.4 ms at 48 kHz with 10 ms packets.
//!
//! # Real time
//!
//! Everything here runs on the input lane's stream thread: the ring, the reads' output and the
//! block of zeros are allocated by [`FarFifo::new`], before the loop, and nothing after that
//! allocates, locks or panics.

use crate::MAX_DELAY_HINT_MS;

use super::ring::{DriftControl, FrameRing, HALF_TAPS, PacketClock, Targets};

/// How late a loopback packet may come against the packets before it, in seconds, before the
/// FIFO would run dry: the far end's share of the FIFO's fill (module docs, "The fill: small").
/// The lane's simulations model packets up to 3 ms late (`super::pump`'s tests).
pub const JITTER_SECONDS: f64 = 0.003;

/// A stamped loopback packet that starts later than the end of the one before by this many of
/// its lengths came after a gap, which is filled with zeros (module docs). The stamps' jitter is
/// a small part of a packet; `super::ring::PacketClock`'s `LOST_STAMPED` is the same three
/// quarters.
pub const GAP_PACKETS: f64 = 0.75;

/// The oldest a loopback packet's stamp is believed to be, in seconds: older than the capture
/// stream's buffer holds, it is not the packet's (`super::pump`'s `OLDEST_STAMP`).
const OLDEST_STAMP: f64 = 1.0;

/// The most far-end frames the FIFO holds, in seconds: far beyond its fill, which a backlog has
/// to exceed by this much before the oldest frames are dropped.
const CAPACITY_SECONDS: f64 = 0.25;

/// The most frames one [`FarFifo::read`] gives: the caller reads a longer microphone packet in
/// pieces.
pub const MOST_READ_FRAMES: usize = 4096;

/// What the delay hint leaves out on the early side, in milliseconds: AEC3 finds an echo from a
/// hint about 30 ms early to 10 ms late (`crossfx_aec`), so a hint that errs errs early.
pub const HINT_MARGIN_MS: f64 = 10.0;

/// The FIFO's targets for loopback packets of `packet` frames read `read` frames at a time at
/// `rate`, in the ring's terms ([`Targets`]): the fill the drift control holds with the frames in
/// flight ([`Targets::goal`]) is a packet, the interpolator's look-ahead and [`JITTER_SECONDS`].
/// Nothing is primed and nothing is rendered: no render buffer, and no band to prime with.
pub fn far_targets(packet: usize, read: usize, rate: u32, polled: bool) -> Targets {
    let packet = packet.max(1);
    let read = read.max(1);
    let jitter = (JITTER_SECONDS * f64::from(rate)).round() as usize;
    let block = packet.max(read);
    let band = block * 3 / 4;
    Targets {
        // The goal is this and half a packet.
        ring: packet / 2 + HALF_TAPS + 1 + jitter + if polled { packet } else { 0 },
        band,
        padding: 0,
        packet,
        period: read,
        far: block + band,
    }
}

/// The delay hint for a new canceller, in milliseconds (design §3): how much later the echo of a
/// far frame reaches the canceller with the microphone than the far frame reaches it.
///
/// The far frame is looped back about when the render device is given it, and its echo is heard
/// about `render_latency` later (twice the device's period, `super::com::Device::default_period`).
/// The FIFO pairs the two sides by when their frames were recorded — the loopback's and the
/// microphone's stamps on one time line (module docs) — so the microphone stream's buffering
/// (`IAudioClient::GetStreamLatency`, which the design's formula added) is already out of the
/// pairing and is not counted again: counted, it put the hint late by that latency, 10 to 30 ms
/// on a USB or Bluetooth microphone, past the 10 ms late AEC3 forgives (review a1). The FIFO
/// holds the far frame back by its fill, `fifo_frames` at `rate`, so the canceller sees the echo
/// that much less late. [`HINT_MARGIN_MS`] less again, so that a hint that errs errs early, and
/// held to `0..=`[`MAX_DELAY_HINT_MS`]. The status shows the hint beside the delay AEC3 finds
/// (`EchoCancelStats::delay_hint_ms`), for the owner's check to compare the two.
///
/// The design's formula adds the FIFO's fill; it is subtracted here: the FIFO delays the far end,
/// not the echo.
pub fn delay_hint_ms(render_latency: std::time::Duration, fifo_frames: f64, rate: u32) -> u32 {
    let rate = f64::from(rate.max(1));
    let ms = render_latency.as_secs_f64() * 1000.0
        - fifo_frames.max(0.0) * 1000.0 / rate
        - HINT_MARGIN_MS;
    if ms.is_finite() {
        ms.round().clamp(0.0, f64::from(MAX_DELAY_HINT_MS)) as u32
    } else {
        0
    }
}

/// How many far frames each microphone packet takes from the FIFO, and in what pieces: as many as
/// the packet lasts at the far end's nominal rate, the fraction left over owed to the next packet,
/// so that over a stream the canceller's two sides keep their nominal ratio exactly — equal counts
/// at equal rates — and in reads of at most [`MOST_READ_FRAMES`]. The count is kept in whole
/// numbers (far frames times the microphone's rate), so that no rounding ever makes a packet a
/// frame short. Pure: the stream thread reads the FIFO for each piece (`super::stream`'s
/// `FarSide::feed`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FarFeed {
    /// The far end's nominal rate over the microphone's: one, unless the far device refused the
    /// conversion to 48 kHz.
    nominal: f64,
    /// The two rates.
    far_rate: u64,
    mic_rate: u64,
    /// The fraction of a far frame owed from the last microphone packet, in far frames times the
    /// microphone's rate: under `mic_rate`.
    owed: u64,
}

impl FarFeed {
    pub fn new(far_rate: u32, mic_rate: u32) -> Self {
        let (far_rate, mic_rate) = (far_rate.max(1), mic_rate.max(1));
        Self {
            nominal: f64::from(far_rate) / f64::from(mic_rate),
            far_rate: u64::from(far_rate),
            mic_rate: u64::from(mic_rate),
            owed: 0,
        }
    }

    /// The far end's nominal rate over the microphone's.
    pub const fn nominal(&self) -> f64 {
        self.nominal
    }

    /// The pieces of far end for a microphone packet of `frames` frames: `piece(far_frames,
    /// behind)` for each, in order, where `behind` is how long before the packet's last frame the
    /// piece ends on the microphone's time line, in seconds (0 for the last piece). Allocates
    /// nothing.
    pub fn pieces(&mut self, frames: usize, mut piece: impl FnMut(usize, f64)) {
        let due = self.owed + frames as u64 * self.far_rate;
        self.owed = due % self.mic_rate;
        let mut left = usize::try_from(due / self.mic_rate).unwrap_or(usize::MAX);
        while left > 0 {
            let now = left.min(MOST_READ_FRAMES);
            left -= now;
            piece(now, left as f64 / self.far_rate as f64);
        }
    }
}

/// What the far end's FIFO counted since it was made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FarStats {
    /// Loopback packets taken.
    pub packets: u64,
    /// Zeros put where a packet's stamp showed a gap before it: frames the endpoint lost.
    pub gap_frames: u64,
    /// Zeros made up because a read found the FIFO short while the far end was not yet quiet: a
    /// packet that came late.
    pub late_frames: u64,
    /// Far frames dropped: the start of a packet whose time the canceller had been given zeros
    /// for, and what the FIFO's jumps took.
    pub dropped_frames: u64,
    /// Times the FIFO jumped back to its fill: an overflow, or a backlog that did not drain.
    pub jumps: u64,
    /// Packets the stream marked as following a gap in its data, its first after the start not
    /// counted (`super::com::CaptureStream::drain_flagged`).
    pub discontinuities: u64,
    /// Times the far end went quiet after it had delivered.
    pub quiet_spells: u64,
}

/// The far end's FIFO: loopback packets in, the far end on the microphone's clock out (module
/// docs).
pub struct FarFifo {
    ring: FrameRing,
    drift: DriftControl,
    /// When the loopback's packets were due ([`PacketClock`]): the frames in flight.
    clock: PacketClock,
    targets: Targets,
    rate: u32,
    channels: usize,
    /// Where on the time line the newest frame the FIFO holds ends, in seconds: a packet's stamp,
    /// or the made-up zeros' place. `None` before anything was put in.
    head: Option<f64>,
    /// Zeros made up since the last packet, the newest frames the FIFO holds: what the next
    /// packet may take the place of.
    made_up: usize,
    /// The newest frame the FIFO holds is older than [`Self::head`]: a packet lay wholly before
    /// the frames the canceller had had, and the next is put to the frame too.
    behind: bool,
    /// The far end is quiet: the FIFO is kept at its set point with zeros (module docs).
    quiet: bool,
    /// The drift control waits for the packet clock to settle before it observes again: after
    /// the start and after a quiet spell (`PacketClock::settled`).
    settling: bool,
    /// When the last packet came.
    last_packet: f64,
    /// When the drift control last observed the fill.
    last_observed: f64,
    /// How long without a packet the far end may be quiet, in seconds.
    quiet_after: f64,
    /// A packet has come since the stream started: the next one's discontinuity flag counts.
    started: bool,
    /// The most loopback packets that came at once — with one wake's drain, at the same time —
    /// since the last read, towards the drift control's lift (`DriftControl::delivered`); and
    /// how many came with the last one.
    drained: (usize, usize),
    /// The most packets at once the drift control's lift has taken this stream: kept.
    bursts: usize,
    /// The loopback is read by polling, at the microphone's wakes (`far_targets`).
    polled: bool,
    /// What a read gives: up to [`MOST_READ_FRAMES`] frames.
    out: Box<[f32]>,
    /// A block of samples: a packet's decoded on the way in, or zeros.
    block: Box<[f32]>,
    stats: FarStats,
}

impl FarFifo {
    /// A FIFO for a far end of `channels` channels at `rate` whose loopback delivers packets of
    /// `packet` frames, read by a microphone's packets of `read` frames. Allocates: before the
    /// stream thread's loop.
    pub fn new(channels: usize, rate: u32, packet: usize, read: usize, polled: bool) -> Self {
        Self::try_new(channels, rate, packet, read, polled).expect("far FIFO allocation")
    }

    /// The fallible constructor the capture APO calls at lock time (non-RT): every buffer is
    /// reserved with `try_reserve_exact`; `Err(())` lets the caller accept the lock as
    /// pass-through and report `out_of_memory`.
    #[allow(clippy::result_unit_err)]
    pub fn try_new(
        channels: usize,
        rate: u32,
        packet: usize,
        read: usize,
        polled: bool,
    ) -> Result<Self, ()> {
        let channels = channels.max(1);
        let rate = rate.max(1);
        let targets = far_targets(packet, read, rate, polled);
        let capacity = ((CAPACITY_SECONDS * f64::from(rate)) as usize)
            .max(targets.goal() * 4)
            .max(MOST_READ_FRAMES * 2);
        let mut drift = DriftControl::new(&targets, rate);
        // What the first observation finds above the region is a backlog: one jump back.
        drift.reset();
        let quiet_after =
            super::ring::quiet_after(crossfx_core::DeviceDirection::Output, targets.packet, rate)
                .map_or(0.02, |quiet| quiet.as_secs_f64());
        let out = crate::lane::try_filled(MOST_READ_FRAMES * channels, 0.0_f32)?;
        let block = crate::lane::try_filled(MOST_READ_FRAMES * channels, 0.0_f32)?;
        Ok(Self {
            ring: FrameRing::try_new(channels, capacity)?.landing_at(targets.goal()),
            drift,
            clock: PacketClock::default(),
            targets,
            rate,
            channels,
            head: None,
            made_up: 0,
            behind: false,
            quiet: true,
            settling: true,
            last_packet: f64::NEG_INFINITY,
            last_observed: 0.0,
            quiet_after,
            started: false,
            drained: (0, 0),
            bursts: 0,
            polled,
            out: out.into_boxed_slice(),
            block: block.into_boxed_slice(),
            stats: FarStats::default(),
        })
    }

    /// What the FIFO counted.
    pub const fn stats(&self) -> FarStats {
        self.stats
    }

    /// The drift control's rate offset, in ppm: positive when the far device's clock runs fast
    /// against the microphone's.
    pub fn ppm(&self) -> f64 {
        self.drift.ppm()
    }

    /// The fill the drift control holds, with the frames in flight: the far end's delay against
    /// the microphone in the FIFO, in frames.
    pub fn set_point(&self) -> f64 {
        self.drift.set_point()
    }

    /// The fill as the drift control sees it, low-passed, with the frames in flight.
    pub fn fill(&self) -> f64 {
        self.drift.fill()
    }

    /// A loopback packet of `frames` frames came at `now`: `samples`, little-endian `f32`
    /// interleaved at the FIFO's channels, or silence (`None`), its last frame recorded at
    /// `recorded` as far as the stream's stamp says, and marked or not as following a gap in the
    /// stream's data. Put where its stamp says (module docs).
    pub fn arrived(
        &mut self,
        now: f64,
        recorded: Option<f64>,
        frames: usize,
        samples: Option<&[u8]>,
        discontinuity: bool,
    ) {
        if frames == 0 {
            return;
        }
        self.stats.packets += 1;
        if discontinuity && self.started {
            self.stats.discontinuities += 1;
        }
        self.started = true;
        // Packets drained by one wake come at the same time: a burst, as far as the FIFO must
        // last on until the next (a loopback read by events wakes the thread for each packet).
        let together = if now == self.last_packet {
            self.drained.1 + 1
        } else {
            1
        };
        self.drained = (self.drained.0.max(together), together);
        self.last_packet = now;
        let stamp =
            recorded.filter(|&at| at.is_finite() && at <= now + 1e-3 && now - at <= OLDEST_STAMP);
        let end = stamp.unwrap_or(now);
        let rate = f64::from(self.rate);
        let start = end - frames as f64 / rate;
        let mut skip = 0;
        let mut newest = end;
        if let Some(head) = self.head {
            let offset = (start - head) * rate;
            // After made-up zeros a packet is put where it belongs, to the frame; otherwise only
            // a stamp off by more than its jitter moves it.
            let (late, early) = if self.made_up > 0 || self.behind {
                (1.0, -1.0)
            } else if stamp.is_some() {
                let tolerance = GAP_PACKETS * frames as f64;
                (tolerance, -tolerance)
            } else {
                (f64::INFINITY, f64::NEG_INFINITY)
            };
            if offset >= late {
                let gap = offset.round() as usize;
                self.push_zeros(gap);
                if self.made_up == 0 {
                    self.stats.gap_frames += gap as u64;
                }
            } else if offset <= early {
                // It starts before the newest frame: the made-up zeros after its start are cut
                // out, and what lies before the frames the canceller has had already is dropped.
                let overlap = (-offset).round() as usize;
                let cut = self
                    .ring
                    .cut(0, overlap.min(self.made_up).min(self.ring.len()));
                self.made_up -= cut.min(self.made_up);
                skip = (overlap - cut).min(frames);
                self.stats.dropped_frames += skip as u64;
                if skip == frames {
                    // All of it: the time line stays where it was.
                    newest = head - cut as f64 / rate;
                    self.behind = true;
                }
            }
        }
        self.push_packet(samples, frames, skip);
        if skip < frames {
            self.behind = false;
            self.made_up = 0;
        }
        self.head = Some(newest);
        if self.quiet {
            // Back from a quiet spell, or the first packet: the packet clock starts again from
            // it, and the drift control observes once it has settled, from the fill found then,
            // held to its region.
            self.quiet = false;
            self.settling = true;
            self.clock.forget();
            self.drift.reset_resumed();
        }
        if stamp.is_some() {
            // Packets lost right before it move the chain of their lengths on, as if they had
            // come (the zeros put in their place above): the frames in flight are then this
            // packet's alone, not the lost ones' too until the window forgets them.
            self.clock
                .fill_in(end, frames, self.rate, self.drift.ratio());
        }
        self.clock
            .arrived(end, frames, self.rate, self.drift.ratio());
    }

    /// The far end for a microphone packet of `frames` frames — at most [`MOST_READ_FRAMES`] —
    /// that came at `now`, its last frame recorded at `recorded` as far as its stamp says:
    /// exactly `frames` frames, interleaved at the FIFO's channels, on the microphone's clock
    /// (module docs).
    pub fn read(&mut self, now: f64, recorded: Option<f64>, frames: usize) -> &[f32] {
        let frames = frames.min(MOST_READ_FRAMES);
        let at = recorded
            .filter(|&at| at.is_finite() && at <= now + 1e-3 && now - at <= OLDEST_STAMP)
            .unwrap_or(now);
        let rate = f64::from(self.rate);
        let ratio = self.drift.ratio();
        let takes = (frames as f64 * ratio).ceil() as usize;
        let need = takes + HALF_TAPS + 1;
        if self.drained.0 > 0 {
            // Once the lift has taken a burst size every window saw, it keeps it for the
            // stream: a lift that came and went with the packets' phase would walk the far
            // end's delay up and down, which the canceller has to follow each time.
            //
            // A polled loopback's read takes what came since the last: two whenever the clocks'
            // phase has brought a packet past a microphone wake — a read that found none before
            // it — and that one packet more is what the polled fill holds already
            // (`far_targets`). Counted as a burst it raised the lift by a packet for the rest of
            // the stream, the loop swinging for seconds to walk the delay 2 ms up (fix round 2,
            // R3); so a polled read counts a packet less.
            let at_once = if self.polled {
                self.drained.0 - 1
            } else {
                self.drained.0
            };
            self.drift.delivered(at_once.max(self.bursts));
            self.bursts = self.bursts.max(self.lifted_for());
            self.drained.0 = 0;
        }
        if !self.quiet
            && (self.head.is_none()
                || (now - self.last_packet >= self.quiet_after && self.ring.len() < need))
        {
            self.quiet = true;
            self.stats.quiet_spells += u64::from(self.started);
        }
        let mut observe = false;
        if self.quiet {
            // Kept at the set point with zeros, at the rate the microphone takes them.
            let set = self.drift.target_fill().ceil().max(0.0) as usize;
            let lacking = (takes + set.max(HALF_TAPS + 1)).saturating_sub(self.ring.len());
            self.push_zeros(lacking);
            self.made_up += lacking;
        } else if self.ring.len() < need {
            // A late packet: zeros for what this read lacks, which its stamp places later.
            let lacking = need - self.ring.len();
            self.push_zeros(lacking);
            self.made_up += lacking;
            self.stats.late_frames += lacking as u64;
            if let Some(head) = self.head.as_mut() {
                *head += lacking as f64 / rate;
            }
        } else {
            observe = self.made_up == 0;
        }
        self.ring
            .set_landing((self.drift.target_fill() as usize).max(HALF_TAPS + 1) + takes);
        let out_len = frames * self.channels;
        let out = self.out.get_mut(..out_len).unwrap_or_default();
        self.ring.pop_samples(out, frames, ratio);
        self.made_up = self.made_up.min(self.ring.len());
        if self.quiet {
            // The newest zero stands for the microphone's time of this read.
            self.head = Some(at + (self.ring.len() as f64 - self.drift.target_fill()) / rate);
        } else if self.settling && self.clock.settled() {
            self.settling = false;
            self.last_observed = now;
        } else if observe && !self.settling {
            let in_flight = self.clock.in_flight(at, self.targets.packet, self.rate);
            self.drift
                .observe(self.ring.len() as f64, in_flight, now - self.last_observed);
            self.last_observed = now;
            if self.drift.jump_due() {
                let to = (self.drift.target_fill() - in_flight).max(HALF_TAPS as f64 + 1.0);
                let dropped = self.ring.jump_to(to as usize);
                self.jumped(dropped);
            }
        }
        self.out.get(..out_len).unwrap_or_default()
    }

    /// How many packets at once the drift control's lift is raised for now: 0 or 1 while it
    /// is not raised beyond what packets one at a time ask ([`Targets::lift`]).
    fn lifted_for(&self) -> usize {
        let low = self.targets.goal() as f64 - self.targets.tolerance() as f64;
        let lift = self.drift.raised() as f64 + low;
        let base = (HALF_TAPS + self.targets.ring / 4) as f64;
        let at_once = ((lift - base) / self.targets.packet as f64).floor();
        if at_once >= 2.0 { at_once as usize } else { 0 }
    }

    /// Count a jump that dropped `dropped` frames, and start the drift control afresh from where
    /// the FIFO landed.
    fn jumped(&mut self, dropped: usize) {
        if dropped > 0 {
            self.stats.jumps += 1;
            self.stats.dropped_frames += dropped as u64;
        }
        self.drift.reset_where_put();
    }

    /// Append `frames` zeros.
    fn push_zeros(&mut self, frames: usize) {
        let mut left = frames.min(self.ring_room());
        let step = self.block.len() / self.channels;
        self.block.fill(0.0);
        while left > 0 {
            let now = left.min(step);
            let dropped = self
                .ring
                .push(self.block.get(..now * self.channels).unwrap_or_default());
            if dropped > 0 {
                self.jumped(dropped);
            }
            left -= now;
        }
    }

    /// Append a packet's frames after its first `skip`: `samples` decoded, or zeros.
    fn push_packet(&mut self, samples: Option<&[u8]>, frames: usize, skip: usize) {
        let Some(bytes) = samples else {
            self.push_zeros(frames.saturating_sub(skip));
            return;
        };
        let align = self.channels * size_of::<f32>();
        let bytes = bytes.get(skip * align..).unwrap_or_default();
        let step = self.block.len() / self.channels;
        for chunk in bytes.chunks(step * align) {
            let whole = chunk.len() / align * self.channels;
            let words = chunk.as_chunks::<{ size_of::<f32>() }>().0;
            for (slot, word) in self.block.iter_mut().zip(words).take(whole) {
                *slot = f32::from_le_bytes(*word);
            }
            let dropped = self.ring.push(self.block.get(..whole).unwrap_or_default());
            if dropped > 0 {
                self.jumped(dropped);
            }
        }
    }

    /// The most frames one push of zeros takes: the FIFO's capacity, past which they would only
    /// be dropped again.
    fn ring_room(&self) -> usize {
        ((CAPACITY_SECONDS * f64::from(self.rate)) as usize).max(MOST_READ_FRAMES * 2)
    }
}

#[cfg(test)]
mod tests;
