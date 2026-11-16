//! A lane's ring and what the stream thread does with it at every wake, apart from the devices:
//! the packets taken into the ring ([`LaneRing::arrived`], [`LaneRing::push`]) and the render step
//! ([`LaneRing::render`]) — the overflow settled, the device's starvation counted, the silence for
//! a loopback source that stopped, the priming, the jumps, the write and the drift control's
//! observation of the fill.
//!
//! The stream thread (`super::stream`) runs this between the capture stream and the render stream;
//! the render stream is reached through [`RenderSide`], so that the simulations in this module's
//! tests drive the very same render step against simulated clocks, and the lane's chain through
//! the closure [`LaneRing::render`] is given for the silence it makes up. Everything here runs on
//! the stream thread under MMCSS, and nothing allocates, locks or panics.
//!
//! The lane's time line is in seconds from the stream's start (`f64`): the stream thread reads its
//! clock once a wake and hands the time in.

use super::com::RenderStream;
use super::ring::{
    DriftControl, FrameRing, PacketClock, Targets, device_starved, quiet_after, silence_lacking,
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
    /// When the capture side last delivered a packet at all, sound or silence.
    last_packet: f64,
    /// When the drift control last observed the fill.
    last_observed: f64,
    /// When the capture side's packets were due ([`PacketClock`]).
    packets: PacketClock,
    /// How long without a packet the source is taken to have stopped (`super::stream`, "Idle"):
    /// never, on the input lane, whose microphone's gaps are late data
    /// (`super::ring::pads_silence`).
    quiet_after: Option<f64>,
    /// Frames an overflow dropped in this wake, for [`Self::settle_overflow`].
    overflow: usize,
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
            drift: DriftControl::new(&targets, rate),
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
            quiet_after: quiet_after(direction, targets.packet, rate)
                .map(|quiet| quiet.as_secs_f64()),
            overflow: 0,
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

    /// The lane's rate.
    pub(crate) const fn rate(&self) -> u32 {
        self.rate
    }

    /// A packet of `frames` frames came at `now`, holding a sound or not. Returns whether it is to
    /// be run through the chain into the ring ([`Self::push`]) — not while the lane is idle and
    /// the packet holds nothing — and, if so, whether the chain is to fade in first: the first
    /// sound after the lane stood still comes in from silence, as a new pair's does, and the ring
    /// is primed with the start of that fade in it.
    pub(crate) fn arrived(&mut self, now: f64, frames: usize, sound: bool) -> Option<bool> {
        self.last_packet = now;
        self.packets
            .arrived(now, frames, self.rate, self.drift.ratio());
        let mut fade_in = false;
        if sound {
            if self.idle {
                self.idle = false;
                self.fading_in = true;
                fade_in = true;
            }
            self.last_sound = now;
        }
        (!self.idle).then_some(fade_in)
    }

    /// Append what the chain made of a packet. A push the ring had no room for jumps
    /// (`FrameRing::push`); what it dropped waits for [`Self::settle_overflow`], once every packet
    /// there was has been taken.
    pub(crate) fn push(&mut self, samples: &[f32]) {
        self.overflow += self.ring.push(samples);
    }

    /// Go idle a second without a sound, whether silent packets came meanwhile or none did
    /// (`super::stream`, "Idle"), and say whether the lane is idle.
    pub(crate) fn settle_idle(&mut self, now: f64) -> bool {
        if !self.idle && now - self.last_sound >= IDLE_AFTER.as_secs_f64() {
            self.idle = true;
        }
        self.idle
    }

    /// After an overflow: the packets that came after it, in the same wake, are the same backlog —
    /// a stalled thread finds a stall's worth waiting — so the ring drops them too, back to its
    /// landing, in the same jump (nothing has been played since: `FrameRing::jump`). Counted once,
    /// and the drift control starts afresh from the fill the ring landed at.
    fn settle_overflow(&mut self, shared: &StreamShared) {
        if self.overflow == 0 {
            return;
        }
        let dropped = self.overflow + self.ring.jump_to_landing();
        self.overflow = 0;
        shared.dropped.fetch_add(dropped as u64, Ordering::Relaxed);
        shared.jumps.fetch_add(1, Ordering::Relaxed);
        self.drift.reset();
    }

    /// Top the render buffer up from the ring, priming first — and, with the source stopped, the
    /// ring up with silence first (`super::stream`, "Idle"), which `pad` runs through the chain
    /// into the ring it is given, returning what that push dropped; or, idle, let the render
    /// stream stop once it has played what it had.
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
        self.settle_overflow(shared);
        if self.idle {
            if self.playing && render.padding()? == 0 {
                render.stop();
                self.playing = false;
            }
            self.ring.clear();
            self.primed = false;
            self.packets.forget();
            return Ok(());
        }
        let padding = render.padding()?;
        // The device played all it was given before the thread came back to it
        // (`super::ring::device_starved`): counted apart from the ring's own underruns.
        if device_starved(self.playing, self.primed, padding) {
            shared.starved.fetch_add(1, Ordering::Relaxed);
        }
        let free = render.buffer().saturating_sub(padding);
        let want = self.targets.padding.saturating_sub(padding).min(free);
        // The output lane's loopback only: a microphone's gap is late data (`quiet_after`).
        let quiet = self
            .quiet_after
            .is_some_and(|quiet| now - self.last_packet >= quiet);
        if quiet {
            // Not counted as a block of the source's: what the chain makes of the silence after
            // it, not a packet it delivered.
            let lacking = silence_lacking(self.ring.len(), want, &self.targets, self.primed);
            if lacking > 0 {
                self.overflow += pad(&mut self.ring, lacking);
            }
            // A ring kept at its target with silence says nothing of the clocks: the drift control
            // starts afresh from the fill the source comes back to.
            self.drift.reset();
        }
        if !self.primed {
            // The start of a sound keeps what the ring holds, up to the band, so that the device
            // starts at the first frame of the chain's fade in rather than part-way up it; a ring
            // primed again after it ran dry is set to its target (`FrameRing::prime`).
            let slack = if self.fading_in { self.targets.band } else { 0 };
            if !self.ring.prime(self.targets.prime(), slack) {
                return Ok(());
            }
            self.primed = true;
            self.fading_in = false;
            self.drift.reset();
        }
        if self.drift.jump_due() {
            // A backlog that has not drained: one jump back, not minutes at the clamp.
            let dropped = self.ring.jump_to_landing();
            if dropped > 0 {
                shared.dropped.fetch_add(dropped as u64, Ordering::Relaxed);
                shared.jumps.fetch_add(1, Ordering::Relaxed);
            }
            self.drift.reset();
        }
        if want > 0 {
            let short = render.write_from(&mut self.ring, want, self.drift.ratio())?;
            if short > 0 {
                shared.underruns.fetch_add(short as u64, Ordering::Relaxed);
                shared.resyncs.fetch_add(1, Ordering::Relaxed);
                self.primed = false;
            } else if !quiet {
                // The fill with the frames in flight (`super::ring`, "What the fill is read as").
                // A ring kept at its target with silence says nothing of the clocks: the offset
                // is held while the source is quiet.
                let fill = self.ring.len() as f64
                    + self.packets.in_flight(now, self.targets.packet, self.rate);
                self.drift.observe(fill, now - self.last_observed);
                self.last_observed = now;
                shared.publish_ring(&self.drift);
            }
        }
        if !self.playing {
            render.start()?;
            self.playing = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::f64::consts::PI;

    use super::super::ring::{HALF_TAPS, HISTORY_FRAMES, MAX_PPM, quantum_frames};
    use super::*;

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
        /// The packets come so many at a time, all when the last of them has been recorded.
        burst_size: u64,
        /// The most the thread wakes late for an event, in seconds.
        wake_jitter: f64,
        /// The capture side signals no event: its packets are read when the render side's wake
        /// the thread.
        polled: bool,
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
                burst_size: 1,
                wake_jitter: (period as f64 / 48_000.0 / 4.0).min(0.001),
                polled: false,
                stall: None,
                gap: None,
                audio: false,
            }
        }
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
        dropped: u64,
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

    /// A lane's capture side delivering packets on a clock `ppm` fast, late by up to `jitter`, now
    /// and then two at once or always several at a time, against a render device that takes a
    /// period at every pass of its own clock and wakes the thread for it, late by up to
    /// `wake_jitter`; and at every wake of the thread the lane's own steps — every packet there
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
            stall,
            gap,
            audio,
        } = scenario.clone();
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
            buffer: 4 * period,
            playing: Cell::new(false),
            audio,
            out: RefCell::new(vec![0; 4 * 4 * period]),
            last: Cell::new(None),
            steepest: Cell::new(0.0),
        };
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
        let mut produced = 0_usize;
        // The next packet to be drained, and the next whose event wakes the thread.
        let (mut next_ready, mut next_wake) = (0_u64, 0_u64);
        let mut render_wakes = std::collections::VecDeque::new();
        let mut next_pass: Option<f64> = None;
        // A capture side read by polling is read at the thread's poll until the render side wakes
        // it (`super::super::stream::wait_for`).
        let mut next_poll = 0.01_f64;
        let mut jumps = 0;
        let mut dropped = 0;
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
                next_pass = Some(t + render_every);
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
                let at = nominal(next_ready);
                next_ready += 1;
                if lost(at) {
                    continue;
                }
                for (offset, sample) in block.iter_mut().enumerate() {
                    *sample = if audio {
                        (2.0 * PI * 1000.0 * (produced + offset) as f64 / fs).sin() as f32
                    } else {
                        // Anything but silence: a sound.
                        1e-3
                    };
                }
                produced += packet;
                if lane.arrived(now, packet, true).is_some() {
                    lane.push(&block);
                }
            }
            lane.settle_idle(now);
            let synthesized = &mut run.synthesized;
            lane.render(&device, &shared, now, |ring, frames| {
                *synthesized += frames;
                ring.push(&silence[..frames])
            })
            .expect("the device takes every write");
            if device.playing.get() {
                next_pass.get_or_insert(now + render_every);
            } else {
                next_pass = None;
            }
            let (jumps_now, dropped_now) = (
                shared.jumps.load(Ordering::Relaxed),
                shared.dropped.load(Ordering::Relaxed),
            );
            if jumps_now > jumps {
                run.jumped_at.push((now, dropped_now - dropped));
                (jumps, dropped) = (jumps_now, dropped_now);
            }
            if lane.last_observed == now {
                run.seen.push((
                    now,
                    lane.drift.fill() - targets.goal() as f64,
                    lane.drift.ppm(),
                    lane.ring.len(),
                ));
            }
        }
        run.underruns = shared.underruns.load(Ordering::Relaxed);
        run.resyncs = shared.resyncs.load(Ordering::Relaxed);
        run.starved = shared.starved.load(Ordering::Relaxed);
        run.jumps = shared.jumps.load(Ordering::Relaxed);
        run.dropped = shared.dropped.load(Ordering::Relaxed);
        run.steepest = device.steepest.get();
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
