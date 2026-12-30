//! The calibration window's test sound inside the render APO (blob v1.2, 1.3.0): the output lane's
//! own stage (`crossfx_dsp::probe`), played by the rules of the lane that has it elsewhere
//! (`crossfx-audio`, `lane_dsp`), with what an effect in `audiodg` needs besides.
//!
//! * **Once.** The arm stays in the blob until the sound is over, the blob is renewed every two
//!   seconds, and the old and the new graph may both be locked while Windows changes over. A sound
//!   belongs to the object that takes its id first ([`CLAIMED`], one for the process); an id taken,
//!   or one older, is never taken again. Only that object reports on it.
//! * **Not stale.** The control thread opens an id (`Shared::probe_open`) while it may start
//!   (`ApoProbeArm::may_start`), and only an id open now is taken up, and started.
//! * **Not loud.** The gain is worked out here from who listens, the step and the device's volume
//!   (`crossfx_dsp::probe::effect_gain_db`), so no blob asks for more than the lane's own limits.
//!
//! Everything here but [`ProbeSeat::try_new`] and [`ProbeSeat::set_format`] is for the audio thread:
//! no allocation, no lock, no clock.

use core::sync::atomic::{AtomicU64, Ordering};

use crossfx_core::apo::ApoProbeArm;
use crossfx_core::calibration::{Layout, Listening, Position, ProbePhase};
use crossfx_dsp::calibrated::StageDesign;
use crossfx_dsp::correction::Designed;
use crossfx_dsp::probe::{self, Probe, ProbeKind};
use crossfx_dsp::room::RoomEq;
use crossfx_dsp::side_eq::SideEq;
use crossfx_dsp::speakers::Speakers;
use crossfx_dsp::{ChannelSide, Engine};

use crate::dsp_shell::{MAX_DSP_CHANNELS, MAX_QUANTUM_FRAMES};

/// The newest test sound any object of this process has taken up ([`ApoProbeArm::id`]).
pub(crate) static CLAIMED: AtomicU64 = AtomicU64::new(0);

/// How long audio has to have flowed before the sound starts, as in the lane: a device that slept
/// swallows the first moments.
const FLOWING_SECONDS: f64 = crossfx_core::calibration::PROBE_FLOWING.as_millis() as f64 / 1000.0;

/// Forget a claim from the future, which a clock set back leaves behind: every id asked for from now
/// on would be older. The arm that had it cannot start either while it lies in the future.
pub(crate) fn forget_future_claim(now: u64) {
    let claimed = CLAIMED.load(Ordering::Acquire);
    if claimed > now {
        let _ = CLAIMED.compare_exchange(claimed, 0, Ordering::AcqRel, Ordering::Relaxed);
    }
}

/// Where the test sound stands, for the control thread. `id` 0: none was taken up in this lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ProbeSnapshot {
    pub(crate) id: u64,
    pub(crate) generation: u32,
    pub(crate) phase: ProbePhase,
    pub(crate) slider_limits: bool,
}

impl ProbeSnapshot {
    /// Whether it is still to sound, or sounds.
    pub(crate) fn is_live(&self) -> bool {
        matches!(self.phase, ProbePhase::Waiting | ProbePhase::Playing)
    }
}

/// The stages behind the test sound, in their order: what a test sound passes through, and a
/// measurement's signal goes past.
pub(crate) struct Behind<'a> {
    pub(crate) speakers: &'a mut Speakers,
    pub(crate) response: &'a mut SideEq,
    pub(crate) room: &'a mut RoomEq,
}

impl Behind<'_> {
    fn process(&mut self, block: &mut [f32], channels: usize) {
        self.speakers.process(block, channels);
        self.response.process(block, channels);
        self.room.process(block, channels);
    }
}

/// The stage, the request it plays and the report about it.
pub(crate) struct ProbeSeat {
    probe: Box<Probe>,
    /// A measurement's raw signal, added after the speakers and the room so that a calibration in
    /// place never feeds back into the measurement; the music around it stays calibrated.
    signal: Vec<f32>,
    claimed: &'static AtomicU64,
    /// The arm taken up and the frames that have still to flow before it starts.
    waiting: Option<(ApoProbeArm, usize)>,
    /// The arm that plays, with the device's volume as the blob last gave it, and what it is on this
    /// layout.
    playing: Option<(ApoProbeArm, ProbeKind)>,
    /// The sound playing is a measurement's.
    raw: bool,
    /// The newest request is a measurement's: a mute in the moments after its sound still spoils
    /// the recording, and is reported.
    raw_report: bool,
    snapshot: ProbeSnapshot,
    rate: f64,
    layout: Layout,
}

impl ProbeSeat {
    pub(crate) fn try_new(rate: f64) -> Result<Self, ()> {
        let mut signal = Vec::new();
        signal
            .try_reserve_exact(MAX_QUANTUM_FRAMES * MAX_DSP_CHANNELS)
            .map_err(|_| ())?;
        signal.resize(MAX_QUANTUM_FRAMES * MAX_DSP_CHANNELS, 0.0);
        Ok(Self {
            probe: Box::new(Probe::new(rate)),
            signal,
            claimed: &CLAIMED,
            waiting: None,
            playing: None,
            raw: false,
            raw_report: false,
            snapshot: ProbeSnapshot::default(),
            rate,
            layout: Layout::default(),
        })
    }

    /// Claim from `claimed` instead of the process: the tests run side by side.
    #[cfg(test)]
    pub(crate) fn claim_from(&mut self, claimed: &'static AtomicU64) {
        self.claimed = claimed;
    }

    /// A new lock: its rate and channels, and nothing taken up yet.
    pub(crate) fn set_format(&mut self, rate: f64, layout: Layout) {
        let index =
            |wanted: Position| (layout.positions().iter()).position(|&at| at == Some(wanted));
        self.probe.set_rate(rate);
        self.probe.set_layout(
            index(Position::Lfe),
            index(Position::FrontLeft).zip(index(Position::FrontRight)),
        );
        self.probe.set_positions(layout.positions());
        self.rate = rate;
        self.layout = layout;
        self.lose();
        self.snapshot = ProbeSnapshot::default();
    }

    /// What the sweep is heard through: the calibration in front of the test sounds, as it plays now.
    pub(crate) fn set_path(&mut self, design: &StageDesign) {
        let made = |designed: &Option<Designed>| designed.as_ref().and_then(|made| made.design);
        self.probe.set_path(
            made(&design.designed).as_ref(),
            made(&design.tuning)
                .filter(|_| !design.spec.compare_tuning)
                .as_ref(),
        );
    }

    pub(crate) const fn snapshot(&self) -> ProbeSnapshot {
        self.snapshot
    }

    /// The chain stops (the lease ran out, the effect was switched off, the graph goes): what waits
    /// or plays is dropped, and never taken up again.
    pub(crate) fn lose(&mut self) {
        self.probe.drop_unheard();
        self.waiting = None;
        self.playing = None;
        self.raw = false;
        self.raw_report = false;
        if self.snapshot.is_live() {
            self.snapshot.phase = ProbePhase::Dropped;
        }
    }

    /// Before a block of `frames` frames: take up the arm the blob carries, start it once audio has
    /// flowed, stop it when the blob no longer has it, follow a mute and the volume, and say when it
    /// has ended. `open` is the id that may start now; `engine` has the block's parameters.
    pub(crate) fn tend(
        &mut self,
        frames: usize,
        arm: Option<&ApoProbeArm>,
        open: u64,
        engine: &Engine,
        muted: bool,
    ) {
        match arm {
            Some(arm) if arm.id == self.snapshot.id => {
                if let Some((playing, _)) = self.playing.as_mut() {
                    playing.volume_db = arm.volume_db;
                }
            }
            Some(arm)
                if arm.id != 0
                    && arm.id == open
                    && self.claimed.fetch_max(arm.id, Ordering::AcqRel) < arm.id =>
            {
                // One playing is replaced when this one starts, under the music's fade.
                let flow = (FLOWING_SECONDS * self.rate).round() as usize;
                self.waiting = Some((*arm, flow));
                self.raw_report = false;
                self.snapshot = ProbeSnapshot {
                    id: arm.id,
                    generation: arm.generation,
                    phase: ProbePhase::Waiting,
                    slider_limits: false,
                };
            }
            _ => self.stop(),
        }

        if let Some((arm, flow)) = self.waiting.as_mut() {
            *flow = flow.saturating_sub(frames);
            if *flow == 0 {
                let arm = *arm;
                self.waiting = None;
                self.start(arm, open, engine, muted);
            }
        } else if self.snapshot.phase == ProbePhase::Playing && !self.probe.is_playing() {
            self.playing = None;
            self.snapshot.phase = ProbePhase::Ended;
        }

        if muted {
            self.probe.stop();
            if self.raw_report
                && !matches!(
                    self.snapshot.phase,
                    ProbePhase::Muted | ProbePhase::Dropped | ProbePhase::Idle
                )
            {
                self.snapshot.phase = ProbePhase::Muted;
            }
        } else if self.probe.is_playing()
            && let Some((arm, kind)) = self.playing
        {
            let (gains, _) = gains(&arm, kind, engine);
            self.probe.limit(&gains);
        }
    }

    fn stop(&mut self) {
        self.probe.stop();
        self.raw_report = false;
        if self.waiting.take().is_some() {
            self.snapshot.phase = ProbePhase::Dropped;
        }
    }

    fn start(&mut self, arm: ApoProbeArm, open: u64, engine: &Engine, muted: bool) {
        let kind = ProbeKind::of(arm.sound, self.layout.positions());
        let Some(kind) = kind.filter(|kind| arm.id == open && kind.fits(self.rate)) else {
            self.snapshot.phase = ProbePhase::Dropped;
            return;
        };
        self.raw = kind.is_measure();
        self.raw_report = self.raw;
        let (gains, slider_limits) = gains(&arm, kind, engine);
        self.snapshot.slider_limits = slider_limits;
        self.snapshot.phase = if muted {
            ProbePhase::Muted
        } else {
            self.probe.arm(kind, &gains);
            self.playing = Some((arm, kind));
            ProbePhase::Playing
        };
    }

    /// The end of the chain: the test sound over the music, then the stages `behind` it — which a
    /// measurement's signal bypasses.
    pub(crate) fn process(&mut self, block: &mut [f32], channels: usize, mut behind: Behind<'_>) {
        if self.raw
            && let Some(signal) = self.signal.get_mut(..block.len())
        {
            signal.fill(0.0);
            self.probe.process_split(block, signal, channels);
            behind.process(block, channels);
            for (sample, raw) in block.iter_mut().zip(signal.iter()) {
                *sample += *raw;
            }
            if self.probe.is_idle() {
                self.raw = false;
            }
        } else {
            self.probe.process(block, channels);
            behind.process(block, channels);
        }
    }
}

/// The sound's gain on each channel, and whether only the device's volume makes it louder. The
/// effect stands in front of that volume, so the lane's sliders are at the top here.
fn gains(arm: &ApoProbeArm, kind: ProbeKind, engine: &Engine) -> ([f32; MAX_DSP_CHANNELS], bool) {
    let listening = match arm.listening {
        Listening::Headphones => probe::Listening::Headphones,
        Listening::Speakers => probe::Listening::Speakers,
    };
    let (gain_db, slider_limits) = kind.effect_gain_db(listening, arm.step, arm.volume_db);
    let sliders = [1.0_f32; MAX_DSP_CHANNELS];
    let sliders = &sliders[..engine.channels().min(MAX_DSP_CHANNELS)];
    let gains = if kind.is_level() {
        probe::measure_channel_gains(sliders, gain_db, false)
    } else {
        let (left, right) = crossfx_dsp::engine::balance_gains(engine.params().balance);
        let mut balance = [1.0_f32; MAX_DSP_CHANNELS];
        for (gain, side) in balance.iter_mut().zip(engine.channel_sides()) {
            *gain = match side {
                ChannelSide::Left => left,
                ChannelSide::Right => right,
                ChannelSide::Centre => 1.0,
            };
        }
        probe::channel_gains(sliders, &balance[..sliders.len()], gain_db, false)
    };
    (gains, slider_limits)
}
