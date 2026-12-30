//! The DSP of each lane: what NODE 1's `process()` runs, together with the audio thread's ends of
//! the paths whose other ends the GUI's [`EngineHandle`](crate::EngineHandle) holds.
//!
//! # One holder per lane
//!
//! A lane is one direction's worth of engine state (`docs/0.4.0-design.md` §1.1), and its DSP
//! is the part that crosses into the data thread. So each lane gets its own holder —
//! [`OutputDsp`] runs the music chain, [`InputDsp`] the voice chain — and each owns *everything*
//! the chain is addressed through: its parameter snapshot, its meters buffer, its event queue and
//! its scratch. Nothing the GUI sends to one lane can reach the other lane's chain, and nothing
//! one chain measures can overwrite what the other published. That is a property of the types,
//! not of a switch that has to be set right: there is no `direction` field to consult and no
//! branch in the audio path that could pick the wrong chain.
//!
//! [`LaneDsp`] is the enum NODE 1's user data carries, because the callback is the same code in
//! both directions (`crate::engine`, "One engine, two directions"). Its methods forward to the
//! variant; the only branch left is the one the enum itself is.
//!
//! # Mute
//!
//! Both snapshots carry a `mute`, and the engine has one of its own for each lane, which it sets
//! while the system sleeps and until each lane is attached again after the wake (U13,
//! `crate::engine` "Sleep") — the GUI's snapshot is the GUI's, and the engine does not write it.
//! The lane is silent while either says so ([`LaneDsp::set_system_mute`]). Both are honoured here,
//! after the chain, rather than inside the DSP crate's engines: the chain still runs on every block —
//! its filters, leveller and denoiser keep following what comes in — and only what leaves for the
//! ring is replaced by silence. So unmuting joins a chain already in step with the programme, and
//! the engines stay what they were, a pure function of their input and their snapshot. The
//! meters still describe the chain's output, not the silence; nobody reads them while the system
//! sleeps. The original does the same thing one step later — its mute keeps capturing and
//! processing and only skips the playback call (`AudioPassthruPrivate.cpp:568`) — and its cut is a
//! hard one. Here the lane fades out over [`MUTE_FADE_SECONDS`] and back in over the same when the
//! mute lifts, in the stage that fades a new pair in ([`Tail::fade_mute`]), so neither the mute nor
//! the unmute clicks: a hard cut in the middle of a bass note is a step of up to full scale between
//! two samples. What the lane holds while muted is silence, exactly. Only a mute or an unmute that
//! comes while the lane plays fades: a lane's first block, and the first block of each new pair (or
//! of a fade in again), take the mute as they find it, because nothing was playing that a cut could
//! click in. A lane or a route muted from the start — a microphone muted before the recorder opens
//! — gives silence from its first sample, and one that is not rises with the pair's own fade in
//! from silence.
//!
//! # After the chain
//!
//! Two gains follow the chain and the mute, in both lanes, and are one stage ([`Tail`]):
//!
//! * **The virtual node's volume** (U11), up to unity. The adapter in front of a sink applies the
//!   node's volume before `process()`, where the volume leveller undoes up to eight of the twenty
//!   decibels a slider asks for (`crate::volume`). So the adapter's range is clamped to unity and
//!   the node's `channelVolumes` are applied here, after the chain, per channel. A change is
//!   ramped linearly across one block, from the gain the last block ended on, so a slider being
//!   dragged moves the level smoothly rather than in steps a block long.
//! * **A fade in from silence on a new pair** (U10): the first [`FADE_IN_SECONDS`] of whatever a
//!   new pair processes rise linearly from zero. A pair is new when the device changed, and
//!   whatever the new device's volume turns out to be, the first sound on it does not arrive as a
//!   step — nor does the tail of a limiter that last saw another device. The engine starts the
//!   fade again, without a new pair, when the device's port changes under the pair and the volume
//!   with it (`crate::volume`, "Per target").
//!
//! The fade has a second form for one case, the Slowed + Reverb Hall ringing through a silence
//! inside a track ([`LaneDsp::fade_in_keeping_room`]). The whole of what leaves the chain fading
//! in from silence would drop the Hall's tail to nothing in a step and bring it back under the
//! sound, so there the sound alone fades in, on the chain's input ([`DryFade`]), and the Hall,
//! the chain and this stage go on as they were. PipeWire's NODE 1 picks it
//! (`crate::engine`, "Idle"); nothing on Windows ever does, where the lane goes idle and the
//! Hall's tail is dropped with it ([`OutputDsp::tend_the_room`]).
//!
//! # Above unity, in front of the chain
//!
//! A desktop lets the volume go past 100 % — GNOME's and KDE's over-amplification, `wpctl
//! set-volume 1.5` — and the app remembers up to +12 dB for a device. Multiplied in after the chain
//! that is a gain with nothing behind it: the chain's last stage is its limiter — Dynamic Boost's
//! −0.3 dBFS ceiling in the music chain, the voice limiter in the microphone's — and a loud
//! programme leaves it at the ceiling, so 150 % would put every loud transient half again past
//! full scale, and the real device's converter would clip it hard. The original never meets this:
//! its endpoint volume, which also acts after the DSP, stops at 100 %.
//!
//! So the part of each channel's volume above unity is applied in front of the chain instead
//! ([`Boost`]), where the adapter applied all of it before 0.4.0, and the chain's limiter catches
//! what it does to the peaks. Only the part at or below unity — the part the leveller would undo —
//! stays after the chain. The two multiply to the node's volume. Power off is the one path with no
//! limiter in it: the chain is bypassed, as it was when the adapter applied the boost, and a boost
//! there is as loud, and can clip, as it always could. In the microphone's lane the voice engine's
//! own statistics — the calibration's, measured at the chain's input — see the boost too, as they
//! did when the adapter applied it.
//!
//! # A sound its program cut off
//!
//! In front of the boost and the chain, the music lanes soften the end of a sound that stops in the
//! middle of its wave, and the start of the next one ([`crossfx_dsp::soft_stop`]): while the power is on,
//! and not while «Like the original FxSound LLC» asks for the original's sound
//! ([`DspCompat::Windows`]). Otherwise the block goes on as it came. A pair that fades in from
//! silence starts that stage afresh, so a start is softened once; and where its first block begins
//! with digital silence, the fade waits for the sound in it, which would otherwise start part-way up.
//!
//! # The output calibration
//!
//! The output lane plays the calibration of the device it is on (AGENTS.md 3.13): the headphone
//! profile as the music chain's first stage (`crossfx_dsp::correction`), and behind the volume the
//! hearing check's gains (`crossfx_dsp::side_eq`), the channel check's test sound
//! (`crossfx_dsp::probe`), the speakers stage (`crossfx_dsp::speakers`), the full-range response
//! (`crossfx_dsp::side_eq` again), the room cuts (`crossfx_dsp::room`) and a measurement's raw
//! signal, in that order: a swap, a polarity and a level apply to the test sound as they will to
//! music, a tone of the hearing check does not pass through the answer to it, and a measurement
//! passes through nothing. The render APO has the same order (`dsp_shell.rs`). What it plays comes from the engine's control side through a
//! triple buffer of its own ([`CalibrationFeed`]), written before a pair is handed its DSP, so a
//! pair plays the right calibration from its first sample. The profile comes designed for the
//! lane's rate ([`LaneCalibration`]): the audio thread only swaps banks. With nothing calibrated
//! none of these stages touches a sample. A per-application route plays none of it.
//!
//! # Real-time rules
//!
//! Everything reached from [`LaneDsp::refresh`], [`LaneDsp::process_bytes`] and
//! [`LaneDsp::publish_meters`] runs under `SCHED_FIFO`: no allocation, no lock, no logging, no
//! panic. The paths are triple buffers and bounded array channels, whose ends are wait-free; the
//! scratch is sized once for the worst case and never resized. The methods that build or drop
//! heap — [`InputDsp::set_spec`] above all — are main-loop only and say so.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use crossfx_core::DeviceDirection;
use crossfx_core::calibration::{
    CalibrationSpec, Compare, Listening, MeasureKind, MeasureRefusal, OutputCalibration,
    PROBE_FLOWING, PROBE_START_LIMIT, Position, ProbeArm, ProbePhase, ProbeReport, ProbeSound,
    tone_is_known,
};
use crossfx_core::messages::{DspCompat, DspEvent, DspParams, InputDspParams, Meters, RouteParams};
use crossfx_dsp::Engine as DspEngine;
use crossfx_dsp::calibrated::StageDesign as LaneCalibration;
use crossfx_dsp::probe::{Probe, ProbeKind};
use crossfx_dsp::room::RoomEq;
use crossfx_dsp::side_eq::{SideEq, Sides};
use crossfx_dsp::soft_stop::SoftStop;
use crossfx_dsp::speakers::Speakers;
use crossfx_dsp::{ChainSpec, ChannelSide, InputEngine};
use triple_buffer::{Input, Output, TripleBuffer};

use crate::LANE_CHANNELS as CHANNELS;
use crate::per_direction::PerDirection;
use crate::{DEFAULT_SAMPLE_RATE, MAX_CHANNELS, MAX_QUANTUM_FRAMES, MIN_CHANNELS};

/// How long a new pair takes to rise from silence to its volume: inside the 20–50 ms the review
/// of the original's changes asked for, long enough that a first sound is not a click and short
/// enough to be over before a listener could call it a fade.
pub(crate) const FADE_IN_SECONDS: f32 = 0.03;

/// How long a mute takes to fade the lane out, and an unmute to fade it back in: the 20 ms every
/// other gain the user can move glides over in the chain (`crossfx_dsp::smooth::GLIDE_SECONDS`).
pub(crate) const MUTE_FADE_SECONDS: f32 = 0.02;

/// The DSP state of one lane, kept across reconnects and pairs of nodes.
///
/// When PipeWire restarts — or the lane is re-attached to another device — the streams and
/// their user data are destroyed and rebuilt; the `triple_buffer` endpoints and the event queue
/// must not be, because their other halves live in the GUI's
/// [`EngineHandle`](crate::EngineHandle) and cannot be re-paired. So this is handed back to the
/// main loop by NODE 1's user data on `Drop`, through the lane's own recycle channel, and moved
/// into the next pair's user data. Keeping the engine with them is a bonus: its filter state and
/// its scratch survive a server restart too.
pub(crate) enum LaneDsp {
    Output(OutputDsp),
    Input(InputDsp),
}

impl LaneDsp {
    /// The lane this DSP belongs to — fixed at construction, never switched.
    pub(crate) const fn direction(&self) -> DeviceDirection {
        match self {
            Self::Output(_) => DeviceDirection::Output,
            Self::Input(_) => DeviceDirection::Input,
        }
    }

    /// The voice-chain holder, when this is the input lane's.
    pub(crate) const fn as_input_mut(&mut self) -> Option<&mut InputDsp> {
        match self {
            Self::Output(_) => None,
            Self::Input(dsp) => Some(dsp),
        }
    }

    pub(crate) fn set_format(&mut self, sample_rate: f32, channels: usize) {
        match self {
            Self::Output(dsp) => dsp.set_format(sample_rate, channels),
            Self::Input(dsp) => dsp.set_format(sample_rate, channels),
        }
        self.tail_mut().set_rate(sample_rate);
    }

    /// Read the output calibration from `reader`, whose writing half is the engine's
    /// [`CalibrationFeed`] (the output lane only; the input lane has none). Main loop or control
    /// thread, once, when the engine takes the lane: until then the lane reads nothing and plays no
    /// calibration.
    pub(crate) fn listen_to_calibration(&mut self, reader: Output<LaneCalibration>) {
        if let Self::Output(dsp) = self {
            dsp.calibration = reader;
        }
    }

    // Reached by the calibration window's test sound, whose messages come with the window.
    #[cfg_attr(not(test), allow(dead_code))]
    /// The output lane's holder, when this is it.
    pub(crate) const fn as_output_mut(&mut self) -> Option<&mut OutputDsp> {
        match self {
            Self::Output(dsp) => Some(dsp),
            Self::Input(_) => None,
        }
    }

    /// The output lane's shared probe-report link, for the engine's measurement workflow; the
    /// input lane has none and returns a default (always `Idle`).
    pub(crate) fn probe_status_link(&self) -> ProbeReportLink {
        match self {
            Self::Output(dsp) => dsp.probe_status.clone(),
            Self::Input(_) => ProbeReportLink::default(),
        }
    }

    /// This lane's post-chain stage.
    const fn tail_mut(&mut self) -> &mut Tail {
        match self {
            Self::Output(dsp) => &mut dsp.tail,
            Self::Input(dsp) => &mut dsp.tail,
        }
    }

    /// This lane's pre-chain stage.
    const fn boost_mut(&mut self) -> &mut Boost {
        match self {
            Self::Output(dsp) => &mut dsp.boost,
            Self::Input(dsp) => &mut dsp.boost,
        }
    }

    /// The gains the node's volume asks of each channel, read from the lane's
    /// `crate::volume::LaneVolume` once a block: the part above unity for the front of the chain,
    /// the rest for behind it (module docs, "Above unity"). The block after this is ramped to them.
    #[inline]
    pub(crate) fn set_volume(&mut self, gains: &[f32; CHANNELS]) {
        self.boost_mut().set_targets(gains);
        self.tail_mut().set_targets(gains);
    }

    /// Whether the engine holds the lane silent, whatever the snapshot's own `mute` says: read by
    /// NODE 1 from the lane once a block, after [`Self::refresh`] (see the module's "Mute").
    #[inline]
    pub(crate) fn set_system_mute(&mut self, muted: bool) {
        match self {
            Self::Output(dsp) => dsp.system_muted = muted,
            Self::Input(dsp) => dsp.system_muted = muted,
        }
    }

    /// A new pair of nodes: start it from silence, and at its volume rather than ramping there from
    /// the gains the last pair ended on. Main loop, before the DSP is handed to the pair — and on
    /// the audio thread, when the engine asks for the fade again on a pair it keeps
    /// ([`Self::fade_in`]).
    pub(crate) fn begin_pair(&mut self) {
        self.begin(true);
    }

    /// [`Self::begin_pair`] for a `new` pair, or [`Self::fade_in`] for the one kept: the
    /// speakers start where they are set on a new pair, and on the one kept a level on its way up
    /// keeps its pace of 3 dB a second (`crossfx_dsp::speakers::Speakers::restart`).
    fn begin(&mut self, new: bool) {
        self.boost_mut().begin_pair();
        self.tail_mut().begin_pair();
        if let Self::Output(dsp) = self {
            // This start fades the whole lane in: a dry fade begun before it is over.
            dsp.dry_fade = DryFade::default();
            dsp.soft_stop.forget();
            // A new pair, or the port changed under one: a test sound asked for on the device
            // before is dropped unheard (design §4.4), and the speakers start where they are set.
            dsp.probe.drop_unheard();
            if new {
                dsp.speakers.reset();
                dsp.hearing.reset();
                dsp.response.reset();
            } else {
                dsp.speakers.restart();
                dsp.hearing.restart();
                dsp.response.restart();
            }
            dsp.forget_probe();
        }
    }

    /// Fade the running pair in again from silence, at its volume as it now stands: the device's
    /// port changed under the pair, and the volume changed with it (`crate::volume`, "Per
    /// target"). What the chain made of the moment before is not ramped from — the new level
    /// arrives from silence, as a new pair's does. Real-time safe: array copies and two counters.
    ///
    /// A test sound still waiting for packets to flow is kept: on Windows the lane fades in this way
    /// when it leaves idle, and a request is what wakes it (design §4.3). One that plays is dropped
    /// unheard, as on a new pair; a port that changes under the pair ends a waiting one through the
    /// engine's `DspEvent::StopProbe`.
    #[inline]
    pub(crate) fn fade_in(&mut self) {
        let waiting = match self {
            Self::Output(dsp) => dsp.waiting.take(),
            Self::Input(_) => None,
        };
        self.begin(false);
        if let Self::Output(dsp) = self
            && let Some(arm) = waiting
        {
            dsp.waiting = Some(arm);
            dsp.set_report(ProbeReport {
                generation: arm.generation,
                phase: ProbePhase::Waiting,
                slider_limits: false,
            });
        }
    }

    /// Whether the Slowed + Reverb Hall is ringing in the output lane's chain right now: the lane
    /// has run the Hall in the last [`ROOM_KEEPS`], and its tank has not been stopped or emptied.
    /// Always `false` for the input lane, and while the Hall is off.
    ///
    /// Read by PipeWire's NODE 1 when the first sound after a stretch of digital silence arrives
    /// ([`Self::fade_in_keeping_room`]); a clock read, so not for every block.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn room_keeps_tail(&self) -> bool {
        match self {
            Self::Output(dsp) => dsp.room_keeps_tail(),
            Self::Input(_) => false,
        }
    }

    /// [`Self::fade_in`] for a pair that kept running through a silence while the Hall rang
    /// ([`Self::room_keeps_tail`]): the first sound after it rises from silence over
    /// [`FADE_IN_SECONDS`] *in front of the chain*, and everything behind it goes on as it was, so
    /// the Hall's tail neither drops to silence in a step nor restarts from nothing under the
    /// sound's own fade. [`Self::fade_in`] fades the whole of what leaves the chain, the tail with
    /// it, and zeroes it up to the sound's first sample.
    ///
    /// Only the fade of the sound. What [`Self::fade_in`] does besides — the volume and the mute
    /// taken as they stand, a test sound dropped, the speakers restarted — is not done: the pair
    /// never stopped, and nothing the listener hears is hidden under a fade from silence to cover
    /// for it. The input lane has no Hall, and fades in as [`Self::fade_in`] does. Real-time safe.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn fade_in_keeping_room(&mut self) {
        if let Self::Output(dsp) = self {
            dsp.fade_dry_in();
            return;
        }
        self.fade_in();
    }

    /// Whether the output lane has a test sound to play or playing: the Windows pump counts it as
    /// sound, so that a lane that stood still runs for it (design §4.3), and PipeWire's NODE 1 does
    /// not hold the lane silent for a sound cut off while it does (`engine`'s "A sound cut off").
    /// Always `false` for the input lane.
    #[inline]
    pub(crate) fn wants_to_run(&self) -> bool {
        match self {
            Self::Output(dsp) => dsp.waiting.is_some() || dsp.probe.is_playing(),
            Self::Input(_) => false,
        }
    }

    /// Where the subwoofer and the front pair sit in the negotiated layout, and which side each
    /// channel is on. The output lane's business only — see [`OutputDsp::set_layout`]; the input
    /// lane has nothing to place.
    pub(crate) fn set_layout(&mut self, positions: &crate::devices::ChannelMap) {
        if let Self::Output(dsp) = self {
            dsp.set_layout(positions);
        }
    }

    /// What the source really runs at. The input lane's business only — see
    /// [`InputDsp::set_source_rate`]; a sink's rate is the one NODE 1 runs at anyway.
    pub(crate) fn set_source_rate(&mut self, rate: Option<f32>) {
        if let Self::Input(dsp) = self {
            dsp.set_source_rate(rate);
        }
    }

    pub(crate) fn latency_frames(&self) -> usize {
        match self {
            Self::Output(dsp) => dsp.engine.latency_frames(),
            Self::Input(dsp) => dsp.engine.latency_frames() + dsp.echo_latency_frames(),
        }
    }

    /// Clear this lane's chain history. The other lane's is not reachable from here, which is the
    /// point.
    pub(crate) fn reset(&mut self) {
        match self {
            Self::Output(dsp) => dsp.engine.reset(),
            Self::Input(dsp) => dsp.reset(),
        }
    }

    /// Take the newest parameter snapshot and drain the event queue. Once per block, on the
    /// audio thread.
    #[inline]
    pub(crate) fn refresh(&mut self) {
        match self {
            Self::Output(dsp) => dsp.refresh(),
            Self::Input(dsp) => dsp.refresh(),
        }
    }

    /// Apply whatever events are waiting, without touching the parameters.
    ///
    /// For a lane whose DSP is on the main loop — no nodes — so that an event the GUI sent it is
    /// applied rather than left to pile up against [`crate::EVENT_QUEUE_LEN`] until the lane has a
    /// pair again. On the audio thread [`Self::refresh`] does the same as part of every block.
    pub(crate) fn drain_events(&mut self) {
        match self {
            Self::Output(dsp) => dsp.drain_events(),
            Self::Input(dsp) => dsp.drain_events(),
        }
    }

    /// The largest block [`Self::process_bytes`] takes in one call, in bytes.
    #[inline]
    pub(crate) const fn block_bytes(&self) -> usize {
        let samples = match self {
            Self::Output(dsp) => dsp.scratch.len(),
            Self::Input(dsp) => dsp.scratch.len(),
        };
        samples * size_of::<f32>()
    }

    /// De-serialise one block of little-endian `f32` into the scratch buffer, run this lane's
    /// chain over it and hand it back for the ring. `None` when the block is larger than the
    /// scratch or the channel count is zero, which is the caller's signal to stop.
    #[inline]
    pub(crate) fn process_bytes(&mut self, block: &[u8], channels: usize) -> Option<&[f32]> {
        match self {
            Self::Output(dsp) => dsp.process_bytes(block, channels),
            Self::Input(dsp) => dsp.process_bytes(block, channels),
        }
    }

    #[inline]
    pub(crate) fn meters(&self) -> Meters {
        match self {
            Self::Output(dsp) => Meters {
                probe: dsp.report,
                ..dsp.engine.meters()
            },
            Self::Input(dsp) => dsp.current_meters(),
        }
    }

    /// Hand this lane's current meters to the GUI, through this lane's own buffer. One atomic
    /// swap.
    #[inline]
    pub(crate) fn publish_meters(&mut self) {
        let meters = self.meters();
        match self {
            Self::Output(dsp) => dsp.meters.write(meters),
            Self::Input(dsp) => dsp.meters.write(meters),
        }
    }

    /// Hand `meters` to the GUI through this lane's own buffer, without running the chain (the
    /// APO mode's synthetic meters, read from the effect's CAPX `Volatile` store). A lane whose
    /// stream runs has its DSP with it, so whoever holds this one here writes for a lane without.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn write_synthetic_meters(&mut self, meters: Meters) {
        match self {
            Self::Output(dsp) => dsp.meters.write(meters),
            Self::Input(dsp) => dsp.meters.write(meters),
        }
    }

    /// Read the input lane's newest parameter snapshot without applying it, for the capture APO
    /// blob writer while the input lane has no stream (capture APO path). Drains the idle event
    /// queue so it cannot fill. `None` for the output lane.
    #[cfg(windows)]
    pub(crate) fn read_input_snapshot(&mut self) -> Option<InputDspParams> {
        let Self::Input(dsp) = self else {
            return None;
        };
        let params = *dsp.params.read();
        while dsp.events.try_recv().is_ok() {}
        Some(params)
    }

    /// Read the output lane's newest parameter snapshot and drain its event queue into `on_event`,
    /// without applying either to the chain. Main loop / control thread only, and only while no
    /// stream holds this DSP (in APO mode the output lane has no stream): the APO blob writer
    /// takes its parameters and event counters from here. `None` for the input lane.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn read_output_snapshot(
        &mut self,
        on_event: &mut impl FnMut(DspEvent),
    ) -> Option<DspParams> {
        let Self::Output(dsp) = self else {
            return None;
        };
        let params = *dsp.params.read();
        while let Ok(event) = dsp.events.try_recv() {
            on_event(event);
        }
        Some(params)
    }
}

impl std::fmt::Debug for LaneDsp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Output(dsp) => f
                .debug_struct("OutputDsp")
                .field("scratch", &dsp.scratch.len())
                .finish_non_exhaustive(),
            Self::Input(dsp) => f
                .debug_struct("InputDsp")
                .field("spec", &dsp.engine.spec())
                .field("parked", &dsp.parked.is_some())
                .field("scratch", &dsp.scratch.len())
                .finish_non_exhaustive(),
        }
    }
}

/// Both lanes' DSP, built from the audio thread's ends of the paths, together with the main
/// loop's ends of the voice chain's hand-over.
///
/// The one place a lane's paths are matched to its chain: from here on each travels only with
/// its own holder.
pub(crate) fn build(
    params: Output<DspParams>,
    input_params: Output<InputDspParams>,
    meters: PerDirection<Input<Meters>>,
    events: PerDirection<Receiver<DspEvent>>,
) -> (PerDirection<LaneDsp>, ChainHandover) {
    let (handover, replacement, retired) = ChainHandover::new();
    let dsp = PerDirection {
        output: LaneDsp::Output(OutputDsp::new(
            params,
            meters.output,
            events.output,
            Hall::Lane,
        )),
        input: LaneDsp::Input(InputDsp::new(
            input_params,
            meters.input,
            events.input,
            replacement,
            retired,
        )),
    };
    (dsp, handover)
}

/// The main loop's end of a per-application route's parameters (`docs/0.4.0-apps.md`): the
/// writing half of the route's own triple buffer, whose reading half is in the route's
/// [`LaneDsp`]. The engine keeps it for as long as the route lives, and writes a preset's new
/// parameters through it when a later [`UiToAudio::SetAppRoutes`] brings them — on the main loop,
/// wait-free, never on the audio thread.
///
/// Per-application routes are PipeWire's (`crate::app_routes`): on Windows only this module's own
/// tests build one, which keep the route's DSP tested on both.
///
/// [`UiToAudio::SetAppRoutes`]: crossfx_core::messages::UiToAudio::SetAppRoutes
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) enum RouteParamsWriter {
    Output(Input<DspParams>),
    Input(Input<InputDspParams>),
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl RouteParamsWriter {
    /// Publish `params` to the route's chain. Refused, and `false`, when they are for the other
    /// lane's chain: a route built for one direction never runs the other's snapshot.
    pub(crate) fn write(&mut self, params: RouteParams) -> bool {
        match (self, params) {
            (Self::Output(input), RouteParams::Output(params)) => {
                input.write(params);
                true
            }
            (Self::Input(input), RouteParams::Input(params)) => {
                input.write(params);
                true
            }
            _ => false,
        }
    }
}

/// How many events a route's queue holds ([`route`]). A route is only ever sent the wake's
/// [`DspEvent::ResetFilterState`], which is the same event however many of it wait: one slot, and
/// a full one means a reset is already waiting for the route's next block.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const ROUTE_EVENT_QUEUE_LEN: usize = 1;

/// The DSP of a per-application route (`docs/0.4.0-apps.md`), built on the main loop from the
/// route's preset: the lane's chain for `params`' direction, reading its parameters from a triple
/// buffer of its own whose writing half comes back with it, and — for an input route — running the
/// voice chain `spec`, with the main loop's ends of its own hand-over for a later change of chain.
/// The sending end of its event queue comes back with it too.
///
/// A route is not a lane the GUI addresses: nothing reads its meters, so they go into a buffer
/// nobody reads, and the GUI sends it no events. The engine does: the wake's reset
/// ([`ROUTE_EVENT_QUEUE_LEN`]), so a routed application's filters, leveller and denoiser forget
/// the world from before a suspend with its lane's (`crate::engine`, "Sleep"). Every end is real,
/// so the holder is the lanes' own and the process callback cannot tell a route from a lane. The
/// parameters are sanitised by the caller (`crate::app_routes::Rules`, Linux's), as the GUI's are
/// by [`crate::EngineHandle`].
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn route(
    params: RouteParams,
    spec: ChainSpec,
) -> (
    LaneDsp,
    RouteParamsWriter,
    Option<ChainHandover>,
    Sender<DspEvent>,
) {
    let (meters, _) = TripleBuffer::new(&Meters::default()).split();
    let (sender, events) = crossbeam_channel::bounded(ROUTE_EVENT_QUEUE_LEN);
    match params {
        RouteParams::Output(params) => {
            let (writer, reader) = TripleBuffer::new(&params).split();
            // A route never plays the Slowed + Reverb Hall (design 3.10, 4.5): built without it.
            // Nor any calibration: nothing is ever connected to its reading half
            // ([`LaneDsp::listen_to_calibration`]).
            let dsp = LaneDsp::Output(OutputDsp::new(reader, meters, events, Hall::Absent));
            (dsp, RouteParamsWriter::Output(writer), None, sender)
        }
        RouteParams::Input(params) => {
            let (writer, reader) = TripleBuffer::new(&params).split();
            let (handover, replacement, retired) = ChainHandover::new();
            let mut dsp = InputDsp::new(reader, meters, events, replacement, retired);
            dsp.set_spec(spec);
            (
                LaneDsp::Input(dsp),
                RouteParamsWriter::Input(writer),
                Some(handover),
                sender,
            )
        }
    }
}

/// Whether a music chain carries the Slowed + Reverb Hall (item 3.10, design §4.5).
///
/// The output lane's does ([`build`]): CrossFX's reverb plays wherever that lane plays. A
/// per-application route's does not ([`route`]): its parameters come from the route's own preset
/// with [`crossfx_core::ModeReverb::Off`], and its engine is built without the Hall's arena
/// (about 600 kB), so even a snapshot that carried a `Hall` value would change no sample there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hall {
    Lane,
    Absent,
}

/// The output lane's DSP: the music chain and the paths that address it.
pub(crate) struct OutputDsp {
    /// Boxed like the voice engine, so the two holders are of a size and moving a [`LaneDsp`]
    /// through its recycle channel is a handful of words rather than a filter bank.
    engine: Box<DspEngine>,
    params: Output<DspParams>,
    meters: Input<Meters>,
    events: Receiver<DspEvent>,
    /// Interleaved de-serialisation buffer, sized for the worst case and never resized.
    scratch: Vec<f32>,
    /// The raw microphone measurement signal split out of the probe, added after the speakers
    /// and room stages so saved calibration never feeds back into a measurement while the music's
    /// fades stay calibrated. Preallocated like `scratch`, never resized.
    measure_signal: Vec<f32>,
    /// The newest snapshot's `mute`, as of the last [`Self::refresh`]. See the module's "Mute".
    muted: bool,
    /// The engine's own mute for the lane, as of the last [`LaneDsp::set_system_mute`].
    system_muted: bool,
    /// The node's volume above unity. See the module's "Above unity, in front of the chain".
    boost: Boost,
    /// The node's volume up to unity and a new pair's fade in. See the module's "After the chain".
    tail: Tail,
    /// When the Slowed + Reverb Hall last played a block; `None` while it is off.
    room_played: Option<Instant>,
    /// The fade in of the first sound after a silence the Hall rang through, in front of the chain
    /// ([`LaneDsp::fade_in_keeping_room`]).
    dry_fade: DryFade,
    /// Softens a sound that was cut off and the start after it. See the module's "A sound its
    /// program cut off". Boxed as the engine is.
    soft_stop: Box<SoftStop>,
    /// Whether the newest snapshot lets it: the power on, and CrossFX's sound.
    softens: bool,
    /// The calibration of the device the lane is on, from the engine's control side
    /// ([`CalibrationFeed`]), and what of it the stages were last given.
    calibration: Output<LaneCalibration>,
    /// The generation of what the stages were last given ([`LaneCalibration::generation`]).
    calibrated: u64,
    /// The channel check's test sound, after the volume. Boxed as the engine is.
    probe: Box<Probe>,
    /// What the test sound playing was armed with: its cap, and the volume and gains then.
    probe_armed: Box<ProbeArmed>,
    /// A test sound asked for and waiting for packets to have flowed ([`PROBE_FLOWING`]).
    waiting: Option<ProbeArm>,
    /// What the window is told of the newest request, through the meters.
    report: ProbeReport,
    /// Frames run since the lane last stood still, and when the last block ran.
    flowing: u64,
    last_block: Option<Instant>,
    /// The rate, for [`PROBE_FLOWING`] in frames.
    rate: f32,
    /// The front pair of the layout, which "In the middle" and the phase page play on.
    front: Option<(usize, usize)>,
    /// The hearing check's gains, behind the volume and in front of the test sound.
    hearing: Box<SideEq>,
    /// The speakers: swap, polarity, level and delays.
    speakers: Box<Speakers>,
    /// The full-range response, between the speakers and the room.
    response: Box<SideEq>,
    /// The room bass cuts (K5), directly after the speakers stage.
    room: Box<RoomEq>,
    /// The lane's channels as positions, for the measurement signals keyed by position.
    positions: [Option<Position>; CHANNELS],
    /// The probe sounding now is a microphone measurement's: its raw signal is added after the
    /// speakers and room stages so saved calibration never feeds back into a measurement, while
    /// the music's fade around it remains calibrated.
    measure_probe: bool,
    /// The newest probe request is a microphone measurement's; kept through its post-roll tail so
    /// a mute there still marks the report `Muted` instead of leaving a truncated capture to
    /// decode as if it had ended normally. Cleared when another request is asked for, the probe
    /// is stopped or dropped, or a new pair begins.
    measure_report: bool,
    /// A wait-free copy of [`Self::report`] the engine control thread can poll while a
    /// microphone measurement follows the lane's actual probe phase.
    probe_status: ProbeReportLink,
}

impl OutputDsp {
    fn new(
        params: Output<DspParams>,
        meters: Input<Meters>,
        events: Receiver<DspEvent>,
        hall: Hall,
    ) -> Self {
        Self {
            engine: Box::new(match hall {
                Hall::Lane => DspEngine::new(
                    DEFAULT_SAMPLE_RATE as f32,
                    MAX_QUANTUM_FRAMES,
                    MIN_CHANNELS as usize,
                ),
                Hall::Absent => DspEngine::without_hall(
                    DEFAULT_SAMPLE_RATE as f32,
                    MAX_QUANTUM_FRAMES,
                    MIN_CHANNELS as usize,
                ),
            }),
            params,
            meters,
            events,
            scratch: worst_case_scratch(),
            measure_signal: worst_case_scratch(),
            muted: false,
            system_muted: false,
            boost: Boost::new(),
            tail: Tail::new(),
            room_played: None,
            dry_fade: DryFade::default(),
            soft_stop: Box::new(SoftStop::new()),
            softens: false,
            calibration: TripleBuffer::new(&LaneCalibration::default()).split().1,
            calibrated: 0,
            probe: Box::new(Probe::new(f64::from(DEFAULT_SAMPLE_RATE))),
            probe_armed: Box::default(),
            waiting: None,
            report: ProbeReport::default(),
            flowing: 0,
            last_block: None,
            rate: DEFAULT_SAMPLE_RATE as f32,
            front: Some((0, 1)),
            hearing: Box::new(SideEq::new(f64::from(DEFAULT_SAMPLE_RATE), Sides::Listener)),
            speakers: Box::new(Speakers::new(
                f64::from(DEFAULT_SAMPLE_RATE),
                MIN_CHANNELS as usize,
            )),
            response: Box::new(SideEq::new(
                f64::from(DEFAULT_SAMPLE_RATE),
                Sides::FrontPair,
            )),
            room: Box::new(RoomEq::new(
                f64::from(DEFAULT_SAMPLE_RATE),
                MIN_CHANNELS as usize,
            )),
            positions: [None; CHANNELS],
            measure_probe: false,
            measure_report: false,
            probe_status: ProbeReportLink::default(),
        }
    }

    fn set_format(&mut self, sample_rate: f32, channels: usize) {
        self.engine.set_format(sample_rate, channels);
        self.soft_stop.set_format(sample_rate, channels);
        self.probe.set_rate(f64::from(sample_rate));
        self.hearing.set_rate(f64::from(sample_rate));
        self.speakers.set_format(f64::from(sample_rate), channels);
        self.response.set_rate(f64::from(sample_rate));
        self.room.set_format(f64::from(sample_rate), channels);
        self.rate = sample_rate;
    }

    /// Where the subwoofer and the front pair sit in the negotiated layout, and the side of every
    /// channel, which the balance turns down by and Dynamic Boost's limiter links by (0.4.0 audit
    /// #44, R2). After [`Self::set_format`], so the list has one entry per channel.
    ///
    /// Output only, and not because the input side was forgotten: the voice chain has no stage
    /// that mixes one channel into another, so there is no layout for it to get wrong.
    fn set_layout(&mut self, positions: &crate::devices::ChannelMap) {
        self.engine.set_lfe_channel(positions.lfe_index());
        self.engine.set_front_pair(positions.front_pair());
        self.engine.set_centre_channel(positions.centre_index());
        let (sides, len) = positions.sides();
        self.engine.set_channel_sides(Some(&sides[..len]));
        // The calibration's stages find a channel by its position, never by its index.
        let (named, len) = positions.calibration_positions();
        self.hearing.set_positions(&named[..len]);
        self.speakers.set_positions(&named[..len]);
        self.response.set_positions(&named[..len]);
        self.probe
            .set_layout(positions.lfe_index(), positions.front_pair());
        self.probe.set_positions(&named[..len]);
        self.positions = [None; CHANNELS];
        for (slot, position) in self.positions.iter_mut().zip(named.iter().take(len)) {
            *slot = *position;
        }
        self.front = positions.front_pair();
    }

    /// Play the channel check's test sound `kind` under the cap `cap_db`
    /// (`crossfx_dsp::probe::cap_db`): its gain on each channel is worked out here, from the lane's
    /// own volume and CrossFX's Balance (`crossfx_dsp::probe::channel_gains`), so it is never
    /// louder than music at the same slider and centred where music is. Muted, it is not played.
    /// No device's volume is read or written. Real-time safe.
    ///
    /// Returns whether it plays, and whether the volume rather than the cap set its level.
    pub(crate) fn arm_probe(&mut self, kind: ProbeKind, cap_db: f32) -> (bool, bool) {
        let measure = kind.is_measure();
        self.measure_probe = measure;
        self.measure_report = measure;
        let level = kind.is_level();
        let (gains, muted) = if level {
            self.measure_probe_gains(cap_db)
        } else {
            self.probe_gains(cap_db)
        };
        let channels = self.engine.channels();
        let sliders = &self.tail.target[..channels];
        let loudest = sliders
            .iter()
            .filter(|slider| slider.is_finite())
            .fold(0.0_f32, |loudest, slider| {
                loudest.max(slider.clamp(0.0, 1.0))
            });
        let slider_limits = loudest <= 10_f32.powf(cap_db.min(0.0) / 20.0);
        if !muted {
            self.probe.arm(kind, &gains);
            *self.probe_armed = ProbeArmed {
                cap_db,
                sliders: self.tail.target,
                gains,
                level,
            };
        }
        (!muted, slider_limits)
    }

    /// The equal gains of a measurement and of the hearing check's tone
    /// ([`crossfx_dsp::probe::measure_channel_gains`]): no Balance and no per-channel ratio, only the
    /// common safe slider/cap level.
    fn measure_probe_gains(&self, cap_db: f32) -> ([f32; CHANNELS], bool) {
        let muted = self.muted || self.system_muted;
        let channels = self.engine.channels();
        let sliders = &self.tail.target[..channels];
        let gains = crossfx_dsp::probe::measure_channel_gains(sliders, cap_db, muted);
        (gains, muted)
    }

    fn set_report(&mut self, report: ProbeReport) {
        self.report = report;
        self.probe_status.store(report);
    }

    /// The test sound's gain on each channel under `cap_db` at the volume and Balance as they
    /// stand ([`crossfx_dsp::probe::channel_gains`]), and whether the lane is muted.
    fn probe_gains(&self, cap_db: f32) -> ([f32; CHANNELS], bool) {
        let params = *self.engine.params();
        let (left, right) = crossfx_dsp::engine::balance_gains(params.balance);
        let mut balance = [1.0; CHANNELS];
        for (gain, side) in balance.iter_mut().zip(self.engine.channel_sides()) {
            *gain = match side {
                ChannelSide::Left => left,
                ChannelSide::Right => right,
                ChannelSide::Centre => 1.0,
            };
        }
        let muted = self.muted || self.system_muted;
        let channels = self.engine.channels();
        let sliders = &self.tail.target[..channels];
        let gains = crossfx_dsp::probe::channel_gains(sliders, &balance[..channels], cap_db, muted);
        (gains, muted)
    }

    /// A test sound playing follows the volume down (design §4.1): on each channel, what the
    /// volume and Balance now allow under its cap, and its armed gain scaled by how far the slider
    /// came down since — whichever is lower. Never above what it was armed with.
    fn limit_probe(&mut self) {
        let armed = &self.probe_armed;
        let cap_db = armed.cap_db;
        if armed.level {
            // A measurement, and a tone, keeps one equal gain across all channels: a slider change
            // lowers or keeps the common level, never skewing one channel against another (Balance
            // and per-channel ratios stay out). Never above what the probe was armed with.
            let (now, _) = self.measure_probe_gains(cap_db);
            let mut gains = [0.0_f32; CHANNELS];
            for (channel, gain) in gains.iter_mut().enumerate() {
                *gain = now[channel].min(armed.gains[channel]);
            }
            self.probe.limit(&gains);
            return;
        }
        let (mut gains, _) = self.probe_gains(cap_db);
        let armed = &self.probe_armed;
        for (channel, gain) in gains.iter_mut().enumerate() {
            let (now, then) = (
                self.tail.target.get(channel).copied().unwrap_or(0.0),
                armed.sliders.get(channel).copied().unwrap_or(0.0),
            );
            let ratio = if then > 0.0 && now.is_finite() {
                (now.max(0.0) / then).min(1.0)
            } else {
                0.0
            };
            *gain = gain.min(armed.gains[channel] * ratio);
        }
        self.probe.limit(&gains);
    }

    /// Stop the test sound, with a 20 ms fade, and drop one still waiting. Real-time safe.
    pub(crate) fn stop_probe(&mut self) {
        self.probe.stop();
        self.measure_report = false;
        if self.waiting.take().is_some() {
            let mut report = self.report;
            report.phase = ProbePhase::Dropped;
            self.set_report(report);
        }
    }

    #[cfg(test)]
    /// Whether a test sound is playing, the music's fade around it included.
    pub(crate) fn probe_playing(&self) -> bool {
        self.probe.is_playing()
    }

    #[inline]
    fn refresh(&mut self) {
        let params = self.params.read();
        self.engine.apply(params);
        self.muted = params.mute;
        self.softens = params.power && params.compat != DspCompat::Windows;
        // The hearing check's gains are the person's, as the profile is the headphones': the power
        // rests them. The response describes the room, like the speakers and the cuts, and stays.
        self.hearing.set_power(params.power);
        self.hearing
            .set_original(params.compat == DspCompat::Windows);
        self.response
            .set_original(params.compat == DspCompat::Windows);
        // «Like the original FxSound LLC» with sound plays no calibration (design §3.5).
        self.speakers
            .set_original(params.compat == DspCompat::Windows);
        self.room.set_original(params.compat == DspCompat::Windows);
        // The profile, the delay frames and the room coefficients come designed for the lane's
        // rate (`CalibrationFeed`): no design runs here.
        let calibration = self.calibration.read();
        if calibration.generation != self.calibrated {
            let spec = &calibration.spec;
            self.engine.set_profile_designed(
                spec.profile.as_ref(),
                calibration.designed.as_ref(),
                spec.compare,
            );
            self.engine.set_tuning_designed(
                spec.tuning.as_ref(),
                calibration.tuning.as_ref(),
                spec.compare_tuning,
                spec.tuning_loudness_db,
            );
            let design = |made: &Option<crossfx_dsp::correction::Designed>| {
                made.as_ref().and_then(|made| made.design)
            };
            self.probe.set_path(
                design(&calibration.designed).as_ref(),
                design(&calibration.tuning)
                    .filter(|_| !spec.compare_tuning)
                    .as_ref(),
            );
            self.hearing
                .set_designed(calibration.hearing.as_ref(), spec.compare_hearing);
            self.response
                .set_designed(calibration.response.as_ref(), false);
            self.speakers.set_spec(spec.speakers.as_ref(), spec.preview);
            self.speakers.set_delays(calibration.delays.as_ref());
            self.room.set_designed(calibration.room.as_ref());
            self.calibrated = calibration.generation;
        }
        self.drain_events();
    }

    #[inline]
    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                DspEvent::Probe(arm) => self.ask_probe(arm),
                DspEvent::StopProbe => self.stop_probe(),
                event => self.engine.handle_event(event),
            }
        }
    }

    /// A request for a test sound: it waits for packets to have flowed ([`Self::tend_probe`]).
    /// One playing or waiting is replaced: its sound is cut under the music's fade, which is out.
    pub(crate) fn ask_probe(&mut self, arm: ProbeArm) {
        if self.report.phase == ProbePhase::Waiting && self.report.generation != arm.generation {
            let mut report = self.report;
            report.phase = ProbePhase::Dropped;
            self.set_report(report);
        }
        self.waiting = Some(arm);
        self.measure_report = false;
        self.set_report(ProbeReport {
            generation: arm.generation,
            phase: ProbePhase::Waiting,
            slider_limits: false,
        });
    }

    /// A new pair, or the lane's DSP handed to another: a test sound waiting is dropped unheard
    /// (design §4.4), and the lane has not been running.
    fn forget_probe(&mut self) {
        self.measure_report = false;
        if self.waiting.take().is_some() || self.report.phase == ProbePhase::Playing {
            let mut report = self.report;
            report.phase = ProbePhase::Dropped;
            self.set_report(report);
        }
        self.flowing = 0;
        self.last_block = None;
    }

    /// Before a block of `frames` frames: count how long packets have flowed, start a waiting test
    /// sound once they have for [`PROBE_FLOWING`] — or drop it, unheard, once it is older than
    /// [`PROBE_START_LIMIT`] — and say when one has ended. Real-time safe: a clock read, and
    /// the probe's bounded arming.
    fn tend_probe(&mut self, frames: usize) {
        if self.waiting.is_none() && self.report.phase != ProbePhase::Playing {
            return;
        }
        let now = Instant::now();
        // A lane that stood still has not been flowing: a device behind it may have slept.
        if self
            .last_block
            .is_none_or(|last| now.saturating_duration_since(last) > ROOM_KEEPS)
        {
            self.flowing = 0;
        }
        self.last_block = Some(now);
        self.flowing = self.flowing.saturating_add(frames as u64);
        if let Some(arm) = self.waiting {
            let flowed = (PROBE_FLOWING.as_secs_f64() * f64::from(self.rate)).round() as u64;
            if now.saturating_duration_since(arm.asked) > PROBE_START_LIMIT {
                self.waiting = None;
                let mut report = self.report;
                report.phase = ProbePhase::Dropped;
                self.set_report(report);
            } else if self.flowing >= flowed {
                self.waiting = None;
                let kind = self.probe_kind(arm.sound);
                let Some(kind) = kind.filter(|kind| kind.fits(f64::from(self.rate))) else {
                    let mut report = self.report;
                    report.phase = ProbePhase::Dropped;
                    self.set_report(report);
                    return;
                };
                // The arm's explicit measurement flag must agree with the sound kind: a
                // mismatched arm is dropped rather than letting a measurement bypass calibration
                // or a channel check be treated as raw.
                if arm.measure != kind.is_measure() {
                    let mut report = self.report;
                    report.phase = ProbePhase::Dropped;
                    self.set_report(report);
                    return;
                }
                let listening = match arm.listening {
                    Listening::Headphones => crossfx_dsp::probe::Listening::Headphones,
                    Listening::Speakers => crossfx_dsp::probe::Listening::Speakers,
                };
                let cap = kind.cap_db(listening, arm.step);
                let (armed, slider_limits) = self.arm_probe(kind, cap);
                let mut report = self.report;
                report.slider_limits = slider_limits;
                report.phase = if armed {
                    ProbePhase::Playing
                } else {
                    ProbePhase::Muted
                };
                self.set_report(report);
            }
        } else if !self.probe.is_playing() {
            let mut report = self.report;
            report.phase = ProbePhase::Ended;
            self.set_report(report);
        }
    }

    /// What `sound` plays on the lane's channels; `None` for a channel or a front pair the lane
    /// does not have.
    fn probe_kind(&self, sound: ProbeSound) -> Option<ProbeKind> {
        let channels = self.engine.channels();
        let front = self.front;
        match sound {
            ProbeSound::Channel(channel) => {
                let channel = usize::from(channel);
                (channel < channels).then_some(ProbeKind::Channel(channel))
            }
            ProbeSound::Front => front.map(|_| ProbeKind::Front),
            ProbeSound::Phase {
                invert,
                inverted_first,
            } => {
                let invert = usize::from(invert);
                front
                    .filter(|&(left, right)| invert == left || invert == right)
                    .map(|_| ProbeKind::Phase {
                        invert,
                        inverted_first,
                    })
            }
            ProbeSound::Tone { ear, hz, down } => front
                .filter(|_| tone_is_known(hz, down))
                .map(|_| ProbeKind::Tone { ear, hz, down }),
            ProbeSound::Sweep(sweep) => front
                .filter(|_| sweep.is_known())
                .map(|_| ProbeKind::Sweep(sweep)),
            ProbeSound::Measure(kind) => self.measure_probe_kind(kind),
        }
    }

    /// A measurement signal the lane can play (`None` when a named position or every bass
    /// position is missing from the layout).
    fn measure_probe_kind(&self, kind: MeasureKind) -> Option<ProbeKind> {
        let channels = self.engine.channels();
        let has = |position: Position| self.positions[..channels].contains(&Some(position));
        match kind {
            MeasureKind::Timing { channels: plan } => {
                // On the audio thread: no list of the plan's positions is built.
                if plan.iter().all(Option::is_none)
                    || plan.iter().flatten().any(|position| !has(*position))
                {
                    return None;
                }
                Some(ProbeKind::Measure(kind))
            }
            MeasureKind::Bass => self.positions[..channels]
                .iter()
                .flatten()
                .any(|position| crossfx_dsp::measure::is_bass_position(*position))
                .then_some(ProbeKind::Measure(kind)),
            // Of what these need the shared rule knows as much as the lane.
            MeasureKind::Full { .. } | MeasureKind::Sub => {
                ProbeKind::of(ProbeSound::Measure(kind), &self.positions[..channels])
            }
        }
    }

    /// The Slowed + Reverb Hall's room, about to play a block: if nothing ran the chain for
    /// [`ROOM_KEEPS`], the lane stood still in between (it goes idle after a second without a
    /// sound on Windows, and at once on PipeWire), and the tail that stopped with it is dropped
    /// rather than played on under the next sound. Silent blocks count as running, so a silence
    /// inside a playing track keeps its tail. With the Hall off this reads no clock.
    #[inline]
    fn tend_the_room(&mut self) {
        if !self.engine.hall().is_active() {
            self.room_played = None;
            return;
        }
        let now = Instant::now();
        if room_is_stale(self.room_played, now) {
            self.engine.drop_reverb_tail();
        }
        self.room_played = Some(now);
    }

    /// Whether the Hall rings in the chain now: it is engaged or ringing out, its tank is running,
    /// and a block of it ran within [`ROOM_KEEPS`] — so [`Self::tend_the_room`] will not drop its
    /// tail before the next block. See [`LaneDsp::room_keeps_tail`]. A clock read.
    fn room_keeps_tail(&self) -> bool {
        let hall = self.engine.hall();
        hall.is_active()
            && !hall.is_parked()
            && self
                .room_played
                .is_some_and(|at| Instant::now().saturating_duration_since(at) <= ROOM_KEEPS)
    }

    /// See [`LaneDsp::fade_in_keeping_room`]: the first sound from here rises from silence in
    /// front of the chain. The soft stop forgets, as it does when the lane fades in as a whole: the
    /// start is faded here and not touched there.
    fn fade_dry_in(&mut self) {
        self.dry_fade = DryFade::over(self.rate);
        self.soft_stop.forget();
    }

    /// See [`LaneDsp::process_bytes`]. The conversion lives in the holder rather than in the
    /// callback because it writes into `self.scratch`: a caller holding that slice and calling a
    /// `&mut self` method would be borrowing the whole struct twice. Inside one method the
    /// compiler sees the fields for what they are — disjoint.
    #[inline]
    fn process_bytes(&mut self, block: &[u8], channels: usize) -> Option<&[f32]> {
        self.tend_the_room();
        self.tend_probe(block.len() / (size_of::<f32>() * channels.max(1)));
        // A mute ends a test sound (design §4.4); a slider turned down turns it down. A
        // microphone measurement's mute is a refusal: say `Muted` at once, mid-signal or in the
        // post-roll tail, rather than letting `tend_probe` report a normal `Ended` over a
        // truncated capture.
        if self.muted || self.system_muted {
            self.probe.stop();
            if self.measure_report
                && !matches!(
                    self.report.phase,
                    ProbePhase::Muted | ProbePhase::Dropped | ProbePhase::Idle
                )
            {
                let mut report = self.report;
                report.phase = ProbePhase::Muted;
                self.set_report(report);
            }
        } else if self.probe.is_playing() {
            self.limit_probe();
        }
        let scratch = decode(&mut self.scratch, block, channels)?;
        let mut wait = 0;
        if self.softens {
            if self.tail.fading() && self.tail.fade_done == 0 {
                let sound = scratch.iter().position(|&sample| sample != 0.0);
                wait = sound.unwrap_or(0) / channels * channels;
            }
            self.soft_stop.process(scratch, channels);
        } else {
            self.soft_stop.forget();
        }
        self.dry_fade.apply(scratch, channels);
        self.boost.apply(scratch, channels);
        self.engine.process(scratch, channels);
        self.tail
            .fade_mute(self.muted || self.system_muted, scratch, channels);
        // A test sound armed on an idle lane arrives whole: nothing waits for a first sample.
        if self.probe.is_playing() {
            wait = 0;
        }
        if let Some((before, faded)) = scratch.split_at_mut_checked(wait) {
            before.fill(0.0);
            self.tail.apply(faded, channels);
        }
        self.hearing.process(scratch, channels);
        if self.measure_probe {
            // The measurement probe's raw signal is added after the room stage, while the music
            // (faded out around the burst and back afterwards) keeps passing through the
            // calibrated speakers and room stages: no whole-block bypass and no restart step.
            let len = scratch.len();
            self.measure_signal[..len].fill(0.0);
            self.probe
                .process_split(scratch, &mut self.measure_signal[..len], channels);
            self.speakers.process(scratch, channels);
            self.response.process(scratch, channels);
            self.room.process(scratch, channels);
            for (sample, raw) in scratch.iter_mut().zip(&self.measure_signal[..len]) {
                *sample += *raw;
            }
            if self.probe.is_idle() {
                self.measure_probe = false;
            }
        } else {
            self.probe.process(scratch, channels);
            self.speakers.process(scratch, channels);
            self.response.process(scratch, channels);
            self.room.process(scratch, channels);
        }
        Some(scratch)
    }
}

/// What a test sound was armed with ([`OutputDsp::arm_probe`]): its cap, the lane's volume on
/// each channel, and the gains worked out from them.
#[derive(Clone, Copy, Debug, Default)]
struct ProbeArmed {
    cap_db: f32,
    sliders: [f32; CHANNELS],
    gains: [f32; CHANNELS],
    /// A microphone measurement's probe, or a tone's: equal gains, no Balance.
    level: bool,
}

/// A thread-safe, wait-free copy of the output lane's newest [`ProbeReport`], for the engine's
/// control thread while a microphone measurement follows the actual probe phase. The lane stores
/// it on every report change; the control thread loads it without blocking.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProbeReportLink(Arc<AtomicU64>);

impl ProbeReportLink {
    const PHASE_SHIFT: u32 = 32;
    const SLIDER_BIT: u32 = 36;

    pub(crate) fn store(&self, report: ProbeReport) {
        let phase = match report.phase {
            ProbePhase::Idle => 0_u64,
            ProbePhase::Waiting => 1,
            ProbePhase::Playing => 2,
            ProbePhase::Ended => 3,
            ProbePhase::Dropped => 4,
            ProbePhase::Muted => 5,
        };
        let packed = u64::from(report.generation)
            | (phase << Self::PHASE_SHIFT)
            | (u64::from(report.slider_limits) << Self::SLIDER_BIT);
        self.0.store(packed, Ordering::Release);
    }

    pub(crate) fn load(&self) -> ProbeReport {
        let packed = self.0.load(Ordering::Acquire);
        let phase = match (packed >> Self::PHASE_SHIFT) & 0x7 {
            1 => ProbePhase::Waiting,
            2 => ProbePhase::Playing,
            3 => ProbePhase::Ended,
            4 => ProbePhase::Dropped,
            5 => ProbePhase::Muted,
            _ => ProbePhase::Idle,
        };
        ProbeReport {
            generation: (packed & 0xffff_ffff) as u32,
            phase,
            slider_limits: (packed >> Self::SLIDER_BIT) & 1 != 0,
        }
    }
}

/// How long the output lane may stand still with a tail in the Slowed + Reverb Hall before that
/// tail is old: well past the longest block a server runs at (171 ms), as the engine's
/// `STOOD_STILL`.
const ROOM_KEEPS: Duration = Duration::from_millis(250);

/// Whether the Hall last ran too long ago for its tail to go on now.
fn room_is_stale(played: Option<Instant>, now: Instant) -> bool {
    played.is_some_and(|at| now.saturating_duration_since(at) > ROOM_KEEPS)
}

/// A fade in from silence on the chain's input, for the first sound after a silence that the
/// Slowed + Reverb Hall rang through ([`LaneDsp::fade_in_keeping_room`]): the sound rises linearly
/// over [`FADE_IN_SECONDS`], the way a new pair's does behind the chain ([`Tail`]), and what the
/// Hall still holds is not touched. The fade begins at the first frame with sound in it, not at
/// the block's start: a block that opens with digital silence waits, as the soft stop's does.
///
/// Real-time safe: two counters, and a multiply per sample for the length of the fade only.
#[derive(Clone, Copy, Debug, Default)]
struct DryFade {
    /// Frames faded so far; zero until the sound begins.
    done: u32,
    /// The fade's length in frames. Zero while there is no fade, which a `done` of zero already
    /// counts as over.
    len: u32,
}

impl DryFade {
    /// A fade over [`FADE_IN_SECONDS`] at `rate`, not begun.
    fn over(rate: f32) -> Self {
        Self {
            done: 0,
            len: ((rate * FADE_IN_SECONDS) as u32).max(1),
        }
    }

    /// Whether the fade has frames to go.
    const fn pending(&self) -> bool {
        self.done < self.len
    }

    /// Fade one block of interleaved frames in, from the first frame that is not digital silence.
    #[inline]
    fn apply(&mut self, block: &mut [f32], channels: usize) {
        if !self.pending() {
            return;
        }
        for frame in block.chunks_exact_mut(channels.max(1)) {
            if !self.pending() {
                break;
            }
            if self.done == 0 && frame.iter().all(|&sample| sample == 0.0) {
                continue;
            }
            let gain = self.done as f32 / self.len as f32;
            self.done += 1;
            for sample in frame {
                *sample *= gain;
            }
        }
    }
}

/// The input lane's DSP: the voice chain, the paths that address it, and the audio thread's ends
/// of the hand-over that swaps the chain for another one.
pub(crate) struct InputDsp {
    /// Boxed so that swapping it for a replacement is one pointer move on the audio thread — see
    /// [`Self::adopt_replacement`] — rather than a copy of nine stages and a spectrum analyser.
    ///
    /// The engine is also where the source rate lives ([`Self::set_source_rate`]): one copy, so a
    /// replacement inherits exactly what the running engine was told.
    engine: Box<InputEngine>,
    params: Output<InputDspParams>,
    meters: Input<Meters>,
    events: Receiver<DspEvent>,
    /// A voice engine built on the main loop for a chain the preset named, waiting for the audio
    /// thread to take it. Bounded, so `try_recv` is one atomic load per block and never allocates.
    replacement: Receiver<Box<InputEngine>>,
    /// The engine a replacement displaced, on its way back to the main loop to be dropped there:
    /// its stages own heap — eight network states in the denoiser alone — and freeing them is as
    /// much a real-time violation as allocating them was.
    retired: Sender<Box<InputEngine>>,
    /// A retired engine `retired` had no room for. Held rather than dropped, for the reason above,
    /// and handed back on a later block; while it is here no further replacement is taken, so the
    /// audio thread never owns more than two engines at once.
    parked: Option<Box<InputEngine>>,
    /// Interleaved de-serialisation buffer, sized for the worst case and never resized.
    scratch: Vec<f32>,
    /// The newest snapshot's `mute`, as of the last [`Self::refresh`]. See the module's "Mute".
    muted: bool,
    /// The engine's own mute for the lane, as of the last [`LaneDsp::set_system_mute`].
    system_muted: bool,
    /// The node's volume above unity. See the module's "Above unity, in front of the chain".
    boost: Boost,
    /// The node's volume up to unity and a new pair's fade in. See the module's "After the chain".
    tail: Tail,
    /// The echo canceller in front of the voice chain, while the Windows microphone lane runs one
    /// (`crate::wasapi`'s far end feeds it). See [`Echo`].
    #[cfg(windows)]
    echo: Option<Box<Echo>>,
    /// What the canceller heard the computer play ([`Meters::far_end_peak`]).
    #[cfg(windows)]
    far_peak: FarPeak,
}

/// The far end's peak, held and decaying by the microphone's blocks: it falls too while no far end
/// arrives.
#[cfg(windows)]
#[derive(Debug, Default)]
struct FarPeak {
    /// Since the microphone's last block.
    new: f32,
    held: f32,
}

#[cfg(windows)]
impl FarPeak {
    /// By one block of the microphone, usually ten milliseconds.
    const DECAY: f32 = 0.85;
    /// 180 dB under full scale, and out of the subnormals' way.
    const NOTHING: f32 = 1.0e-9;

    #[inline]
    fn hear(&mut self, far: &[f32]) {
        self.new = far.iter().fold(self.new, |peak, x| peak.max(x.abs()));
    }

    #[inline]
    fn step(&mut self) {
        let held = std::mem::take(&mut self.new).max(self.held * Self::DECAY);
        self.held = if held < Self::NOTHING { 0.0 } else { held };
    }
}

/// The Windows microphone lane's echo canceller, with the two endpoints it was built for.
///
/// It sees the microphone first, before anything time-varying or nonlinear — the volume boost,
/// the gate, the compressor, the gains, the limiter, `RNNoise` (`crossfx_aec`, "Bad samples and full
/// scale") — so it runs right after the block is decoded ([`InputDsp::process_bytes`]), and the
/// far end it is given for each microphone packet ([`InputDsp::analyze_far_end`]) reaches it
/// before that packet does. Built, and dropped, on the stream thread before and after its loop
/// (`crate::wasapi::stream`): building it allocates. It travels with the lane's DSP, so a new
/// stream for the same two endpoints at the same two formats starts the next canceller at the
/// delay this one learnt ([`crossfx_aec::EchoCanceller::delay_hint_ms`]).
///
/// Beside it, the lane's own measure of what it leaves in (`crate::wasapi::presence`), fed what
/// the canceller is fed and what it gives back; while that has not yet found the echo gone or
/// absent, the voice chain's makeup gain is held down as
/// [`crossfx_core::messages::ECHO_GAIN_POLICY`] says ([`InputDsp::refresh`]).
#[cfg(windows)]
pub(crate) struct Echo {
    pub(crate) canceller: crossfx_aec::EchoCanceller,
    /// The microphone's endpoint ID.
    pub(crate) microphone: String,
    /// The far end's: the playback endpoint looped back.
    pub(crate) far: String,
    /// The two streams' formats it was built for, `(rate, channels)`: the microphone's, the far
    /// end's. A format that changed on the same device changed its latency too.
    pub(crate) formats: [(u32, u16); 2],
    pub(crate) presence: crate::wasapi::presence::Presence,
}

#[cfg(windows)]
impl Echo {
    /// Whether the makeup gain is held down now.
    pub(crate) const fn caps_gain(&self) -> bool {
        matches!(
            crossfx_core::messages::ECHO_GAIN_POLICY,
            crossfx_core::messages::EchoGainPolicy::CapMakeup { .. }
        ) && self.presence.cap_held()
    }
}

impl InputDsp {
    fn new(
        params: Output<InputDspParams>,
        meters: Input<Meters>,
        events: Receiver<DspEvent>,
        replacement: Receiver<Box<InputEngine>>,
        retired: Sender<Box<InputEngine>>,
    ) -> Self {
        Self {
            engine: Box::new(InputEngine::new(
                DEFAULT_SAMPLE_RATE as f32,
                MAX_QUANTUM_FRAMES,
                MIN_CHANNELS as usize,
            )),
            params,
            meters,
            events,
            replacement,
            retired,
            parked: None,
            scratch: worst_case_scratch(),
            muted: false,
            system_muted: false,
            boost: Boost::new(),
            tail: Tail::new(),
            #[cfg(windows)]
            echo: None,
            #[cfg(windows)]
            far_peak: FarPeak::default(),
        }
    }

    /// Put `echo` in front of the voice chain, or none, and hand back the one it replaces, for
    /// the caller to drop where dropping is allowed: the stream thread before or after its loop.
    #[cfg(windows)]
    pub(crate) fn install_echo(&mut self, echo: Option<Box<Echo>>) -> Option<Box<Echo>> {
        self.far_peak = FarPeak::default();
        std::mem::replace(&mut self.echo, echo)
    }

    /// The echo canceller in front of the voice chain, if any.
    #[cfg(windows)]
    pub(crate) fn echo(&self) -> Option<&Echo> {
        self.echo.as_deref()
    }

    /// The far end for the next microphone packet, interleaved at the canceller's far-end
    /// channels, on the microphone's clock (`crate::wasapi`'s far end): before the packet is
    /// processed. Real-time safe (`crossfx_aec`, "Threads and real time").
    #[cfg(windows)]
    #[inline]
    pub(crate) fn analyze_far_end(&mut self, far: &[f32]) {
        if let Some(echo) = self.echo.as_mut() {
            self.far_peak.hear(far);
            echo.presence.far(far);
            echo.canceller.analyze_render(far);
        }
    }

    /// What the echo canceller and the lane's presence test found, and whether the makeup gain
    /// is held down: read once a second by the stream thread, which hands AEC3's delay on to the
    /// presence test as the echo's lag. Real-time safe (`crossfx_aec`, "Threads and real time").
    #[cfg(windows)]
    pub(crate) fn echo_findings(
        &mut self,
    ) -> Option<(
        crossfx_aec::AecStats,
        crate::wasapi::presence::Verdict,
        bool,
    )> {
        let echo = self.echo.as_mut()?;
        let stats = echo.canceller.stats();
        echo.presence.set_lag(stats.delay_ms);
        Some((stats, echo.presence.verdict(), echo.caps_gain()))
    }

    /// The engine's meters, and what only the lane knows.
    #[inline]
    fn current_meters(&self) -> Meters {
        let meters = self.engine.meters();
        #[cfg(windows)]
        let meters = Meters {
            far_end_peak: self.far_peak.held,
            ..meters
        };
        meters
    }

    /// What the echo canceller adds to the lane's latency, in frames: none without one.
    fn echo_latency_frames(&self) -> usize {
        #[cfg(windows)]
        if let Some(echo) = self.echo.as_ref() {
            return echo.canceller.latency_frames();
        }
        0
    }

    /// The voice engine this lane runs, for tests that follow a chain through the main loop.
    #[cfg(test)]
    pub(crate) fn engine(&self) -> &InputEngine {
        &self.engine
    }

    /// Rebuild the voice chain for a spec, in place. **Main loop only**, and only while this
    /// struct is on the main loop — between pairs of nodes — because it allocates the new stages
    /// and drops the old ones; with a pair up the same change goes through [`ChainHandover`].
    ///
    /// Anything still waiting in `replacement` was built for a spec the main loop has since moved
    /// on from, and would otherwise be adopted by the next pair as if it were current; it is
    /// drained and dropped here, where dropping is allowed. So is a parked engine.
    pub(crate) fn set_spec(&mut self, spec: ChainSpec) {
        while self.replacement.try_recv().is_ok() {}
        self.parked = None;
        self.engine.set_spec(spec);
    }

    /// Take over a voice engine the main loop built for a chain the preset named, and send the
    /// one it displaces back to be dropped there.
    ///
    /// Real-time safe: `try_recv` and `try_send` on bounded channels, two pointer moves, and a
    /// `set_format` that is a no-op when the main loop built the replacement at the negotiated
    /// format (it reads the same counters `on_sink_format` writes) and a redesign — never an
    /// allocation — when it did not. The replacement's parameters catch up on the `apply` that
    /// follows in [`Self::refresh`], because it starts from the defaults and the snapshot is
    /// state. Nothing is dropped: a displaced engine that cannot be sent is parked, and while one
    /// is parked no further replacement is taken.
    #[inline]
    fn adopt_replacement(&mut self) {
        self.hand_back_retired();
        if self.parked.is_some() {
            return;
        }
        let Ok(mut fresh) = self.replacement.try_recv() else {
            return;
        };
        fresh.set_format(self.engine.sample_rate(), self.engine.channels());
        fresh.set_source_rate(self.engine.source_rate());
        self.parked = Some(std::mem::replace(&mut self.engine, fresh));
        self.hand_back_retired();
    }

    #[inline]
    fn hand_back_retired(&mut self) {
        if let Some(old) = self.parked.take()
            && let Err(err) = self.retired.try_send(old)
        {
            self.parked = Some(err.into_inner());
        }
    }

    fn set_format(&mut self, sample_rate: f32, channels: usize) {
        self.engine.set_format(sample_rate, channels);
    }

    /// What the target's properties say it really runs at — [`crate::DeviceInfo::native_rate`] —
    /// as opposed to the 48 kHz NODE 1 negotiates for every microphone. Set when the nodes are
    /// built, like the format; a replacement engine inherits it in [`Self::adopt_replacement`].
    fn set_source_rate(&mut self, rate: Option<f32>) {
        self.engine.set_source_rate(rate);
    }

    fn reset(&mut self) {
        self.engine.reset();
    }

    /// The newest snapshot, the chain replaced if one waits, and the events — with the makeup
    /// gain held down while an echo canceller in front has not yet found the echo gone or absent
    /// ([`Echo::caps_gain`]): a copy of the snapshot, on the stack.
    #[inline]
    fn refresh(&mut self) {
        self.adopt_replacement();
        let params = self.params.read();
        #[cfg(windows)]
        if self.echo.as_ref().is_some_and(|echo| echo.caps_gain()) {
            let capped = InputDspParams {
                makeup_db: crossfx_core::messages::ECHO_GAIN_POLICY
                    .capped_makeup_db(params.makeup_db),
                ..*params
            };
            self.engine.apply(&capped);
            self.muted = params.mute;
            self.drain_events();
            return;
        }
        self.engine.apply(params);
        self.muted = params.mute;
        self.drain_events();
    }

    #[inline]
    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.engine.handle_event(event);
        }
    }

    /// See [`OutputDsp::process_bytes`]. Clipping is counted and the echo canceller, when there is
    /// one, takes the block first, as the microphone gave it ([`Echo`]).
    #[inline]
    fn process_bytes(&mut self, block: &[u8], channels: usize) -> Option<&[f32]> {
        let scratch = decode(&mut self.scratch, block, channels)?;
        self.engine.watch_capture(scratch, channels);
        #[cfg(windows)]
        self.far_peak.step();
        #[cfg(windows)]
        if let Some(echo) = self.echo.as_mut() {
            echo.presence.capture_in(scratch);
            echo.canceller.process_capture(scratch);
            echo.presence.capture_out(scratch);
        }
        #[cfg(windows)]
        self.engine.set_behind_canceller(self.echo.is_some());
        self.boost.apply(scratch, channels);
        self.engine.process(scratch, channels);
        self.tail
            .fade_mute(self.muted || self.system_muted, scratch, channels);
        self.tail.apply(scratch, channels);
        Some(scratch)
    }
}

/// The main loop's ends of the voice-chain hand-over, the one thing a voice preset can change
/// that is not a parameter: the *set* of stages, which has to be allocated.
///
/// The pattern is the recycle channel's, in the other direction. The [`InputDsp`] lives in NODE
/// 1's user data while the input pair is up, out of the main loop's reach, so a chain it should
/// now be running is built there and sent over; the audio thread swaps it in and sends the old one
/// back through `retired` to be dropped on the main loop. Both channels are bounded — array
/// channels, whose `try_send` and `try_recv` never allocate — and small: one replacement in
/// flight is all a preset change ever needs, and a second one only means the user clicked twice
/// within a block.
pub(crate) struct ChainHandover {
    pub(crate) replacement: Sender<Box<InputEngine>>,
    pub(crate) retired: Receiver<Box<InputEngine>>,
}

impl ChainHandover {
    /// One replacement may wait for the audio thread at a time; the supervisor tries again on the
    /// next tick when the slot is still full.
    const REPLACEMENTS_IN_FLIGHT: usize = 1;
    /// Room for a retired engine and a parked one, so the audio thread's `try_send` cannot find
    /// the channel full as long as the main loop drains it before sending a replacement — which
    /// `reconcile_input_chain` does. `parked` covers the case anyway.
    pub(crate) const RETIRED_IN_FLIGHT: usize = 2;

    /// The main loop's ends, with the audio thread's `(replacement receiver, retired sender)` to
    /// hand to [`InputDsp::new`].
    pub(crate) fn new() -> (Self, Receiver<Box<InputEngine>>, Sender<Box<InputEngine>>) {
        let (replacement_tx, replacement_rx) =
            crossbeam_channel::bounded(Self::REPLACEMENTS_IN_FLIGHT);
        let (retired_tx, retired_rx) = crossbeam_channel::bounded(Self::RETIRED_IN_FLIGHT);
        (
            Self {
                replacement: replacement_tx,
                retired: retired_rx,
            },
            replacement_rx,
            retired_tx,
        )
    }
}

/// The engine's control side of the output calibration (AGENTS.md 3.13, design §3.7): the whole
/// table, as the settings keep it, and the writing half of the output lane's
/// [`CalibrationSpec`]. The control side says where the lane plays ([`Self::set_place`]) before
/// it hands a pair its DSP, and the entry for that device and port is written for the lane's next
/// block — so a pair plays the right calibration from its first sample, and a port that changes
/// under a pair (Linux) changes the calibration with the volume.
///
/// Main loop or control thread only: it allocates.
pub(crate) struct CalibrationFeed {
    writer: Input<LaneCalibration>,
    table: Vec<OutputCalibration>,
    /// The device and port the output lane plays on; `None` while it plays on none.
    place: Option<(String, String)>,
    /// The calibration window's preview of one entry, in place of the table's, and whether
    /// "Hold to compare" is held, and on what ([`Self::set_preview`]).
    preview: Option<(OutputCalibration, Compare)>,
    written: LaneCalibration,
    /// The rate the output lane runs at, from the pair's format: what the profile is designed for.
    rate: Option<f64>,
    /// The lane's channels as the calibration names them, for the status: what the channel
    /// check lists.
    layout: crossfx_core::calibration::Layout,
    /// The place changed since the engine last told the window ([`Self::take_place_news`]).
    place_news: bool,
}

impl CalibrationFeed {
    /// The control side's half with `table`, and the lane's reading half for [`build`].
    pub(crate) fn new(table: Vec<OutputCalibration>) -> (Self, Output<LaneCalibration>) {
        let (writer, reader) = TripleBuffer::new(&LaneCalibration::default()).split();
        let feed = Self {
            writer,
            table,
            place: None,
            preview: None,
            written: LaneCalibration::default(),
            rate: None,
            layout: crossfx_core::calibration::Layout::default(),
            place_news: false,
        };
        (feed, reader)
    }

    /// A new table (the settings changed, or the calibration window previews an entry): the
    /// lane's entry is written again.
    pub(crate) fn set_table(&mut self, table: Vec<OutputCalibration>) {
        self.table = table;
        self.publish();
    }

    /// Where the output lane plays: `(device, port)`, the port empty where there is none.
    pub(crate) fn set_place(&mut self, place: Option<(&str, &str)>) {
        let place = place.map(|(device, port)| (device.to_owned(), port.to_owned()));
        self.place_news |= place != self.place;
        self.place = place;
        self.publish();
    }

    /// The rate the output lane's pair runs at: the profile is designed for it here, on the control
    /// side, before the pair plays (design §3.2).
    pub(crate) fn set_rate(&mut self, rate: f64) {
        if self.rate != Some(rate) {
            self.rate = Some(rate);
            self.publish();
        }
    }

    /// The lane's channels, from the layout a pair was built at (`ChannelMap`), for the status.
    pub(crate) fn set_layout(&mut self, positions: &crate::devices::ChannelMap) {
        let (named, len) = positions.calibration_positions();
        self.layout = crossfx_core::calibration::Layout::new(&named[..len]);
        // The delays are normalised over the layout's positions; a new layout may change them.
        self.publish();
    }

    /// The place the output lane plays on, once after it changed: what the engine tells the
    /// calibration window (`AudioToUi::CalibrationPlace`).
    pub(crate) fn take_place_news(&mut self) -> Option<Option<(String, String)>> {
        std::mem::take(&mut self.place_news).then(|| self.place.clone())
    }

    /// Whether the output lane plays on `device` and `port`: a test sound asked for another is
    /// refused (design §4.4).
    pub(crate) fn is_at(&self, device: &str, port: &str) -> bool {
        self.place
            .as_ref()
            .is_some_and(|(at, on)| at == device && on == port)
    }

    /// Why the output the lane plays on cannot be measured for `kind`, whatever the microphone:
    /// the subwoofer's alignment needs a channel for it beside a front pair, and a delay that stays
    /// (`bluetooth`: the output's does not). A layout nobody has told yet refuses nothing: the lane
    /// drops what it cannot play.
    pub(crate) fn measure_refusal(
        &self,
        kind: MeasureKind,
        bluetooth: bool,
    ) -> Option<MeasureRefusal> {
        if kind != MeasureKind::Sub {
            None
        } else if bluetooth {
            Some(MeasureRefusal::BluetoothOutput)
        } else {
            let layout = &self.layout;
            let both = layout.index_of(Position::Lfe).is_some() && layout.front_pair().is_some();
            (!layout.is_empty() && !both).then_some(MeasureRefusal::NoSubwooferChannel)
        }
    }

    /// The calibration window's preview: `entry` plays in place of the table's entry for its
    /// device and port, with a speaker's level rising in a 20 ms glide, and with the profile
    /// or the hearing check's gains resting while `compare` says so ("Hold to compare"). `None` ends
    /// it, and the table plays again.
    pub(crate) fn set_preview(&mut self, preview: Option<(OutputCalibration, Compare)>) {
        self.preview = preview;
        self.publish();
    }

    /// The entry of the device and port the lane plays on, if it has one: the window's preview
    /// first.
    pub(crate) fn entry(&self) -> Option<&OutputCalibration> {
        let (device, port) = self.place.as_ref()?;
        self.previewed()
            .map(|(entry, _)| entry)
            .or_else(|| crossfx_core::calibration::find(&self.table, device, port))
    }

    /// The preview, when it is for the place the lane plays on.
    fn previewed(&self) -> Option<&(OutputCalibration, Compare)> {
        let (device, port) = self.place.as_ref()?;
        self.preview
            .as_ref()
            .filter(|(entry, _)| entry.is_for(device, port))
    }

    /// What the lane was last given. APO mode hands it to the effect.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) const fn spec(&self) -> &CalibrationSpec {
        &self.written.spec
    }

    #[cfg(test)]
    /// What the lane was last handed, the design included.
    pub(crate) const fn handed(&self) -> &LaneCalibration {
        &self.written
    }

    /// What the lane plays, for the engine's status.
    pub(crate) fn playing(&self) -> crossfx_core::calibration::Playing {
        let preview = self.previewed().is_some();
        let entry = if preview {
            None
        } else {
            self.place.as_ref().and_then(|(device, port)| {
                self.table
                    .iter()
                    .position(|entry| entry.is_for(device, port))
                    .and_then(|index| u16::try_from(index).ok())
            })
        };
        let in_layout: Vec<Position> = self.layout.positions().iter().flatten().copied().collect();
        let positions: Vec<Position> = if in_layout.is_empty() {
            Position::ALL.to_vec()
        } else {
            in_layout
        };
        let timing = self.written.delays.is_some_and(|delays| {
            positions
                .iter()
                .any(|position| delays[position.index()] > 0)
        });
        let added_latency_ms = self.written.delays.map_or(0.0, |delays| {
            let longest = positions
                .iter()
                .map(|position| delays[position.index()])
                .max()
                .unwrap_or(0);
            let rate = self.rate.unwrap_or(48_000.0).max(1.0);
            (f64::from(longest) * 1000.0 / rate) as f32
        });
        crossfx_core::calibration::Playing {
            entry,
            profile: self.written.spec.profile.is_some(),
            speakers: self.written.spec.speakers.is_some(),
            timing,
            room: self.written.room.is_some_and(|room| !room.is_neutral()),
            // By what was designed: neither plays on a layout without sides, and a response whose
            // filters pile up is refused.
            hearing: self.written.hearing.is_some(),
            response: self.written.response.is_some(),
            tuning: (self.written.tuning).is_some_and(|tuning| tuning.design.is_some()),
            added_latency_ms,
            preview,
            compare: self.written.spec.compare,
            layout: self.layout,
        }
    }

    fn publish(&mut self) {
        let mut spec = self
            .entry()
            .map_or_else(CalibrationSpec::default, OutputCalibration::spec);
        if let Some((_, compare)) = self.previewed() {
            spec.preview = true;
            spec.compare = compare.profile;
            spec.compare_hearing = compare.hearing;
            spec.compare_tuning = compare.tuning;
        } else {
            // It holds for the music of the moment it was found in.
            spec.tuning_loudness_db = None;
        }
        if let Some(next) = self.written.next(spec, self.rate, self.layout) {
            self.written = next;
            self.writer.write(self.written);
        }
    }
}

impl Default for CalibrationFeed {
    /// A feed whose lane is not listening: for an engine built without a lane, and the tests.
    fn default() -> Self {
        Self::new(Vec::new()).0
    }
}

/// The calibration's position of a channel position (`crossfx_core::calibration::Position`).
pub(crate) fn calibration_position(id: u32) -> Option<Position> {
    use crate::spa_channels as spa;
    Some(match id {
        spa::SPA_AUDIO_CHANNEL_MONO => Position::Mono,
        spa::SPA_AUDIO_CHANNEL_FL => Position::FrontLeft,
        spa::SPA_AUDIO_CHANNEL_FR => Position::FrontRight,
        spa::SPA_AUDIO_CHANNEL_FC => Position::FrontCentre,
        spa::SPA_AUDIO_CHANNEL_LFE => Position::Lfe,
        spa::SPA_AUDIO_CHANNEL_SL => Position::SideLeft,
        spa::SPA_AUDIO_CHANNEL_SR => Position::SideRight,
        spa::SPA_AUDIO_CHANNEL_RL => Position::RearLeft,
        spa::SPA_AUDIO_CHANNEL_RR => Position::RearRight,
        spa::SPA_AUDIO_CHANNEL_RC => Position::RearCentre,
        spa::SPA_AUDIO_CHANNEL_FLC => Position::FrontLeftCentre,
        spa::SPA_AUDIO_CHANNEL_FRC => Position::FrontRightCentre,
        spa::SPA_AUDIO_CHANNEL_TC => Position::TopCentre,
        _ => return None,
    })
}

/// The stage after the chain and the mute: the virtual node's volume up to unity, per channel, and
/// the fade in from silence that starts a new pair. See the module's "After the chain".
///
/// Real-time safe: fixed-size arrays and counters, a multiply per sample, no branch that can
/// panic. A channel past [`CHANNELS`] — which the pair's clamp to eight never produces — is left
/// as it is rather than indexed.
#[derive(Debug)]
pub(crate) struct Tail {
    /// The gain each channel ended the last block on.
    current: [f32; CHANNELS],
    /// The gain each channel is ramped to across the next block.
    target: [f32; CHANNELS],
    /// Frames of the fade in done so far; the fade is over once this reaches `fade_len`.
    fade_done: u32,
    /// The fade's length in frames, at the rate the pair runs.
    fade_len: u32,
    /// How much of the lane the mute lets through: 1 unmuted, 0 muted, and a straight line between
    /// the two while a mute or an unmute fades ([`Self::fade_mute`]).
    mute_level: f32,
    /// The next block takes the mute as it finds it instead of fading to it: a new lane's first
    /// block and a new pair's (see the module's "Mute").
    mute_unsettled: bool,
    sample_rate: f32,
}

impl Tail {
    const fn new() -> Self {
        Self {
            current: [1.0; CHANNELS],
            target: [1.0; CHANNELS],
            fade_done: 0,
            fade_len: 0,
            mute_level: 1.0,
            mute_unsettled: true,
            sample_rate: DEFAULT_SAMPLE_RATE as f32,
        }
    }

    fn set_rate(&mut self, sample_rate: f32) {
        if sample_rate.is_finite() && sample_rate > 0.0 {
            self.sample_rate = sample_rate;
        }
    }

    /// Fade the lane out while `muted`, and back in once it is not, over [`MUTE_FADE_SECONDS`]
    /// (see the module's "Mute"): each frame one step of the fade, and a lane that has faded out
    /// silence, exactly. After the chain, so the chain has already seen the block.
    ///
    /// The first block of a lane, and of each new pair, starts at the mute it finds: silence from
    /// its first sample when muted, the whole signal — under the pair's fade in from silence —
    /// when not. Nothing played before it that a cut could click in.
    #[inline]
    fn fade_mute(&mut self, muted: bool, block: &mut [f32], channels: usize) {
        let target = if muted { 0.0 } else { 1.0 };
        if self.mute_unsettled {
            self.mute_unsettled = false;
            self.mute_level = target;
        }
        if self.mute_level == target {
            if muted {
                block.fill(0.0);
            }
            return;
        }
        let step = 1.0 / (self.sample_rate * MUTE_FADE_SECONDS).max(1.0);
        for frame in block.chunks_exact_mut(channels.max(1)) {
            self.mute_level = if muted {
                (self.mute_level - step).max(0.0)
            } else {
                (self.mute_level + step).min(1.0)
            };
            for sample in frame {
                *sample *= self.mute_level;
            }
        }
    }

    /// Start a new pair: from silence, at the gains it was told last rather than ramping there,
    /// and at the mute its first block finds ([`Self::fade_mute`]).
    fn begin_pair(&mut self) {
        self.current = self.target;
        self.fade_len = ((self.sample_rate * FADE_IN_SECONDS) as u32).max(1);
        self.fade_done = 0;
        self.mute_unsettled = true;
    }

    /// Take each channel's volume, of which this stage applies the part up to unity: nothing after
    /// the chain may take a sample past what the chain's limiter let through ([`Boost`] has the
    /// rest).
    #[inline]
    fn set_targets(&mut self, gains: &[f32; CHANNELS]) {
        for (target, &gain) in self.target.iter_mut().zip(gains) {
            // The lane's volume is sanitised where it is written; a gain that is not a number
            // could only come from a bug there, and silence is its only safe reading.
            *target = if gain.is_finite() {
                gain.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
    }

    /// Whether the fade in still has frames to go.
    const fn fading(&self) -> bool {
        self.fade_done < self.fade_len
    }

    /// Apply the ramp to the target gains and whatever is left of the fade in to one block of
    /// interleaved frames.
    #[inline]
    fn apply(&mut self, block: &mut [f32], channels: usize) {
        let Some(frames) = block.len().checked_div(channels) else {
            return;
        };
        if frames == 0 {
            return;
        }
        let ramping = self.current != self.target;
        if !ramping && !self.fading() && self.current.iter().all(|&gain| gain == 1.0) {
            return;
        }
        let step = 1.0 / frames as f32;
        for (index, frame) in block.chunks_exact_mut(channels).enumerate() {
            let fade = if self.fading() {
                let fade = self.fade_done as f32 / self.fade_len as f32;
                self.fade_done += 1;
                fade
            } else {
                1.0
            };
            // Reaches the target on the block's last frame.
            let along = (index + 1) as f32 * step;
            for ((sample, &from), &to) in frame.iter_mut().zip(&self.current).zip(&self.target) {
                *sample *= fade * (from + (to - from) * along);
            }
        }
        self.current = self.target;
    }
}

/// The stage in front of the chain: the part of the virtual node's volume above unity, per channel.
/// See the module's "Above unity, in front of the chain".
///
/// Ramped like [`Tail`]'s gains, linearly across the block after a change, and started at its
/// target by a new pair. It has no fade of its own: the one after the chain covers the pair. At
/// unity — every volume at or below 100 %, which is nearly always — it leaves the block untouched.
///
/// Real-time safe for the same reasons as [`Tail`].
#[derive(Debug)]
pub(crate) struct Boost {
    /// The gain each channel ended the last block on.
    current: [f32; CHANNELS],
    /// The gain each channel is ramped to across the next block.
    target: [f32; CHANNELS],
}

impl Boost {
    const fn new() -> Self {
        Self {
            current: [1.0; CHANNELS],
            target: [1.0; CHANNELS],
        }
    }

    /// Take each channel's volume, of which this stage applies the part above unity. A gain that
    /// is not a number is silence to [`Tail`], and no boost here.
    #[inline]
    fn set_targets(&mut self, gains: &[f32; CHANNELS]) {
        for (target, &gain) in self.target.iter_mut().zip(gains) {
            *target = if gain.is_finite() { gain.max(1.0) } else { 1.0 };
        }
    }

    /// Start a new pair at the gains it was told last, rather than ramping there.
    const fn begin_pair(&mut self) {
        self.current = self.target;
    }

    /// Apply the ramp to the target gains to one block of interleaved frames.
    #[inline]
    fn apply(&mut self, block: &mut [f32], channels: usize) {
        let Some(frames) = block.len().checked_div(channels) else {
            return;
        };
        if frames == 0 {
            return;
        }
        if self.current == self.target && self.current.iter().all(|&gain| gain == 1.0) {
            return;
        }
        let step = 1.0 / frames as f32;
        for (index, frame) in block.chunks_exact_mut(channels).enumerate() {
            // Reaches the target on the block's last frame.
            let along = (index + 1) as f32 * step;
            for ((sample, &from), &to) in frame.iter_mut().zip(&self.current).zip(&self.target) {
                *sample *= from + (to - from) * along;
            }
        }
        self.current = self.target;
    }
}

/// A de-serialisation buffer for the largest block either chain is ever handed: 2048 frames of
/// eight channels (`docs/spec/12-audio-io.md` §24). Allocated once, on the main loop.
fn worst_case_scratch() -> Vec<f32> {
    vec![0.0; MAX_QUANTUM_FRAMES * MAX_CHANNELS as usize]
}

/// Read as many whole frames of little-endian `f32` out of `block` as fit, into the front of
/// `scratch`, and return that part of it. `None` when they do not fit or `channels` is zero.
#[inline]
fn decode<'a>(scratch: &'a mut [f32], block: &[u8], channels: usize) -> Option<&'a mut [f32]> {
    // `checked_div` rather than `/`: a zero channel count is the one input here that could panic,
    // and a panic on this thread takes the user's audio with it.
    let samples = (block.len() / size_of::<f32>()).checked_div(channels)? * channels;
    let scratch = scratch.get_mut(..samples)?;
    // `as_chunks` hands over fixed-size arrays, so the four-byte guarantee is in the type rather
    // than in a `try_from` the audio path has to check every sample.
    let (words, _) = block.as_chunks::<{ size_of::<f32>() }>();
    for (slot, raw) in scratch.iter_mut().zip(words) {
        *slot = f32::from_le_bytes(*raw);
    }
    Some(scratch)
}

#[cfg(test)]
pub(crate) mod tests {
    use crossfx_core::DeEsserMode;
    use triple_buffer::TripleBuffer;

    use super::*;
    use crate::DeviceInfo;

    /// Both lanes' DSP with nobody on the other end of their buffers, and the main loop's ends of
    /// the chain hand-over they were built with.
    pub(crate) fn lanes_for_tests() -> (PerDirection<LaneDsp>, ChainHandover) {
        let (lanes, handover, _) = lanes_with_params_for_tests();
        (lanes, handover)
    }

    /// [`lanes_for_tests`], with the writing end of the output lane's parameters, for a test that
    /// plays something other than the defaults.
    pub(crate) fn lanes_with_params_for_tests()
    -> (PerDirection<LaneDsp>, ChainHandover, Input<DspParams>) {
        let (lanes, handover, params_in, _events) = lanes_with_all_for_tests();
        (lanes, handover, params_in)
    }

    /// [`lanes_with_params_for_tests`], with the sending ends of both lanes' DSP event queues, for
    /// the APO tests that deliver `DspEvent`s to the output lane's blob writer.
    pub(crate) fn lanes_with_all_for_tests() -> (
        PerDirection<LaneDsp>,
        ChainHandover,
        Input<DspParams>,
        PerDirection<Sender<DspEvent>>,
    ) {
        let (lanes, handover, params_in, events_tx, _meters_out) =
            lanes_with_everything_for_tests();
        (lanes, handover, params_in, events_tx)
    }

    /// The lanes, their handover, the output parameters' writing end, the event queues' sending
    /// ends and the meters buffers' reading ends (for the APO tests).
    pub(crate) type LanesForTests = (
        PerDirection<LaneDsp>,
        ChainHandover,
        Input<DspParams>,
        PerDirection<Sender<DspEvent>>,
        PerDirection<Output<Meters>>,
    );

    /// [`lanes_with_all_for_tests`], with the reading ends of both lanes' meters buffers, for the
    /// APO tests that check the synthetic meters.
    pub(crate) fn lanes_with_everything_for_tests() -> LanesForTests {
        let (params_in, params) = TripleBuffer::new(&DspParams::default()).split();
        let (_, input_params) = TripleBuffer::new(&InputDspParams::default()).split();
        let (meters_in, meters_out) =
            PerDirection::from_fn(|_| TripleBuffer::new(&Meters::default()).split()).unzip();
        let (events_tx, events_rx) =
            PerDirection::from_fn(|_| crossbeam_channel::bounded(crate::EVENT_QUEUE_LEN)).unzip();
        let (lanes, handover) = build(params, input_params, meters_in, events_rx);
        (lanes, handover, params_in, events_tx, meters_out)
    }

    /// The input lane's holder on its own, with its hand-over.
    fn input_dsp_for_tests() -> (InputDsp, ChainHandover) {
        let (lanes, handover) = lanes_for_tests();
        let LaneDsp::Input(dsp) = lanes.input else {
            unreachable!("the input slot holds the input lane's DSP");
        };
        (dsp, handover)
    }

    fn voice_engine(spec: ChainSpec) -> Box<InputEngine> {
        Box::new(InputEngine::new_with_spec(
            48_000.0,
            MAX_QUANTUM_FRAMES,
            1,
            spec,
        ))
    }

    /// The per-lane half of the crate's wait-free guarantee, asserted against the types: every
    /// path a holder reads or writes on the audio thread is a triple-buffer end or a bounded
    /// channel of its own, in both lanes. A lock or a shared queue here could only be added by
    /// changing a field's type, which this stops compiling.
    #[test]
    fn each_lanes_audio_thread_paths_are_wait_free_by_construction() {
        fn output_paths(dsp: &mut OutputDsp) {
            let _: &mut Output<DspParams> = &mut dsp.params;
            let _: &mut Input<Meters> = &mut dsp.meters;
            let _: &Receiver<DspEvent> = &dsp.events;
        }
        fn input_paths(dsp: &mut InputDsp) {
            let _: &mut Output<InputDspParams> = &mut dsp.params;
            let _: &mut Input<Meters> = &mut dsp.meters;
            let _: &Receiver<DspEvent> = &dsp.events;
            let _: &Receiver<Box<InputEngine>> = &dsp.replacement;
            let _: &Sender<Box<InputEngine>> = &dsp.retired;
        }
        let _ = (output_paths, input_paths);

        let (lanes, _handover) = lanes_for_tests();
        let LaneDsp::Input(input) = &lanes.input else {
            panic!("the input slot must hold the voice chain");
        };
        // Bounded, so `try_send` and `try_recv` never allocate a block and never park.
        assert_eq!(
            input.replacement.capacity(),
            Some(ChainHandover::REPLACEMENTS_IN_FLIGHT)
        );
        assert_eq!(
            input.retired.capacity(),
            Some(ChainHandover::RETIRED_IN_FLIGHT)
        );
        for (direction, dsp) in lanes.iter() {
            assert_eq!(dsp.direction(), direction, "each slot holds its own lane");
            assert_eq!(
                dsp.block_bytes(),
                MAX_QUANTUM_FRAMES * MAX_CHANNELS as usize * size_of::<f32>(),
                "sized for the worst case, once"
            );
        }
    }

    #[test]
    fn a_block_is_decoded_in_whole_frames_and_a_zero_channel_count_is_refused_not_divided_by() {
        let samples = [0.5_f32, -0.25, 1.0];
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut scratch = [0.0_f32; 8];
        assert_eq!(
            decode(&mut scratch, &bytes, 2).map(|s| s.to_vec()),
            Some(vec![0.5, -0.25]),
            "the odd sample is not half a frame of audio"
        );
        assert!(decode(&mut scratch, &bytes, 0).is_none());
        let mut small = [0.0_f32; 1];
        assert!(
            decode(&mut small, &bytes, 1).is_none(),
            "more than fits is the caller's signal to stop"
        );
    }

    // ---- §4 of the 0.4.0 design: the voice chain's hand-over, on the audio thread's side

    /// With a pair up the engine is out of the main loop's reach, so the replacement travels:
    /// built on the main loop, adopted by the audio thread on its next block at the format the
    /// outgoing engine was running, and the displaced one sent back to be dropped here.
    #[test]
    fn a_replacement_engine_is_adopted_on_the_next_block_and_the_old_one_comes_back() {
        let (mut dsp, handover) = input_dsp_for_tests();
        dsp.set_format(48_000.0, 2);
        dsp.set_source_rate(Some(16_000.0));

        // Built at a different format on purpose: the audio thread, not the builder, knows what
        // NODE 1 negotiated.
        let fresh = Box::new(InputEngine::new_with_spec(
            44_100.0,
            MAX_QUANTUM_FRAMES,
            1,
            ChainSpec::podcast(),
        ));
        handover
            .replacement
            .try_send(fresh)
            .expect("one slot, and it is empty");
        dsp.refresh();

        assert_eq!(dsp.engine.spec(), ChainSpec::podcast());
        assert!(dsp.engine.chain().gate().is_none());
        assert_eq!(dsp.engine.sample_rate(), 48_000.0);
        assert_eq!(dsp.engine.channels(), 2);
        assert_eq!(dsp.engine.source_rate(), Some(16_000.0));
        let old = handover
            .retired
            .try_recv()
            .expect("the displaced engine came back");
        assert_eq!(old.spec(), ChainSpec::voice());
        assert!(dsp.parked.is_none());
        assert!(
            handover.retired.try_recv().is_err(),
            "exactly one engine came back"
        );
    }

    /// The capture stream is at 48 kHz whatever the microphone is, so a resampled headset looks
    /// like any other source to `set_format`; the properties know better, and what they say has
    /// to reach the de-esser for the adaptive mode to have anything to adapt to.
    #[test]
    fn a_bluetooth_headsets_native_rate_reaches_the_voice_engines_de_esser() {
        let props = [
            ("media.class", "Audio/Source"),
            ("node.name", "bluez_input.00_11_22_33_44_55.0"),
            ("device.bus", "bluetooth"),
            ("api.bluez5.profile", "headset-head-unit"),
        ];
        let headset = DeviceInfo::from_props(7, &|key: &str| {
            props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
        })
        .expect("a headset is a device");
        assert_eq!(headset.native_rate(), Some(16_000.0));

        let (lanes, _handover) = lanes_for_tests();
        let mut dsp = lanes.input;
        dsp.set_format(DEFAULT_SAMPLE_RATE as f32, 2);
        let mut params = InputDspParams {
            deesser_mode: DeEsserMode::Adaptive,
            ..InputDspParams::default()
        };
        params.sanitise();
        dsp.as_input_mut()
            .expect("the input lane")
            .engine
            .apply(&params);
        assert_eq!(
            dsp.meters().deesser_hz,
            5_500.0,
            "at 48 kHz the preset's corner stands"
        );

        dsp.set_source_rate(headset.native_rate());
        assert_eq!(
            dsp.as_input_mut()
                .expect("the input lane")
                .engine
                .source_rate(),
            Some(16_000.0)
        );
        assert_eq!(
            dsp.meters().deesser_hz,
            4_000.0,
            "a quarter of the headset's 16 kHz, not the 5500 Hz the preset asked for"
        );

        // Back on a microphone that says nothing, the stream rate is all there is to know.
        dsp.set_source_rate(None);
        assert_eq!(dsp.meters().deesser_hz, 5_500.0);
    }

    /// The same, for the microphone WirePlumber 0.5 actually offers: the loopback in front of the
    /// SCO source, with `bluez5.loopback` and no `api.bluez5.*` key to read a profile or a codec
    /// from (`create-loopback-node.lua:44-55`). And for WirePlumber 0.4's SCO source on a headset
    /// that negotiated CVSD, whose 8 kHz leave no sibilance band for the adaptive de-esser to
    /// split off.
    #[test]
    fn wireplumber_05s_loopback_and_a_cvsd_headset_reach_the_de_esser_at_their_own_bandwidth() {
        let parse = |props: &[(&str, &str)]| {
            DeviceInfo::from_props(7, &|key: &str| {
                props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
            })
            .expect("a microphone is a device")
        };
        let loopback = parse(&[
            ("media.class", "Audio/Source"),
            ("node.name", "bluez_input.00:11:22:33:44:55"),
            ("bluez5.loopback", "true"),
            ("device.id", "60"),
        ]);
        let cvsd = parse(&[
            ("media.class", "Audio/Source"),
            ("node.name", "bluez_input.00_11_22_33_44_55.0"),
            ("api.bluez5.profile", "headset-head-unit"),
            ("api.bluez5.codec", "cvsd"),
        ]);
        let swb = parse(&[
            ("media.class", "Audio/Source"),
            ("node.name", "bluez_input.00_11_22_33_44_55.0"),
            ("api.bluez5.profile", "headset-head-unit"),
            ("api.bluez5.codec", "lc3_swb"),
        ]);

        let (lanes, _handover) = lanes_for_tests();
        let mut dsp = lanes.input;
        dsp.set_format(DEFAULT_SAMPLE_RATE as f32, 2);
        let mut params = InputDspParams {
            deesser_mode: DeEsserMode::Adaptive,
            ..InputDspParams::default()
        };
        params.sanitise();
        dsp.as_input_mut()
            .expect("the input lane")
            .engine
            .apply(&params);

        dsp.set_source_rate(loopback.native_rate());
        assert_eq!(
            dsp.meters().deesser_hz,
            4_000.0,
            "the loopback is a headset's, at the wide band"
        );
        dsp.set_source_rate(cvsd.native_rate());
        assert_eq!(
            dsp.meters().deesser_hz,
            0.0,
            "at 8 kHz there is no sibilance band, and the stage stands aside"
        );
        dsp.set_source_rate(swb.native_rate());
        assert_eq!(
            dsp.meters().deesser_hz,
            5_500.0,
            "32 kHz leaves room for the corner the preset asked for"
        );
    }

    /// The source rate is the voice chain's business; handed to the music chain's lane it goes
    /// nowhere, and the subwoofer layout handed to the voice chain's lane likewise.
    #[test]
    fn each_lane_ignores_the_setting_that_belongs_to_the_other() {
        let (mut lanes, _handover) = lanes_for_tests();
        let before = lanes.output.meters();
        lanes.output.set_source_rate(Some(16_000.0));
        assert_eq!(lanes.output.meters(), before);

        let spec = |dsp: &mut LaneDsp| dsp.as_input_mut().map(|d| d.engine.spec());
        lanes
            .input
            .set_layout(&crate::devices::ChannelMap::default_for(6));
        assert_eq!(spec(&mut lanes.input), Some(ChainSpec::voice()));
        assert_eq!(
            spec(&mut lanes.output),
            None,
            "the music lane has no voice chain"
        );
    }

    #[test]
    fn the_music_lane_balances_the_sides_its_device_names_whatever_their_order() {
        // 0.4.0 audit #44: the engine was never told the sides, so a device that orders its
        // channels its own way had only its front pair balanced, and `FL,FR,FC,RC` had its centre
        // and rear centre taken for the rears and turned down.
        use crossfx_dsp::ChannelSide::{Centre as C, Left as L, Right as R};
        let (mut lanes, _handover) = lanes_for_tests();
        for (layout, expected) in [
            ("RL,RR,FL,FR,FC,LFE", vec![L, R, L, R, C, C]),
            ("FL,FR,FC,RC", vec![L, R, C, C]),
        ] {
            let positions = crate::devices::ChannelMap::parse(layout).expect("a layout");
            lanes.output.set_format(48_000.0, positions.len());
            lanes.output.set_layout(&positions);
            let LaneDsp::Output(dsp) = &lanes.output else {
                unreachable!("the output slot holds the output lane's DSP");
            };
            assert_eq!(dsp.engine.channel_sides(), expected.as_slice(), "{layout}");
        }
    }

    /// An entry with the front left speaker 6 dB down, and the front pair swapped when `swap`.
    fn calibrated(device: &str, port: &str, swap: bool) -> OutputCalibration {
        let mut entry = OutputCalibration::new(device, port);
        entry.speakers_on = true;
        entry.swap_front = swap;
        entry.levels_db.insert("FL".to_owned(), -6.0);
        entry
    }

    /// Left over right at the end of a block.
    fn left_over_right(block: &[f32]) -> f32 {
        let last = block.len() - 2;
        block[last] / block[last + 1]
    }

    #[test]
    fn the_output_lane_plays_its_devices_calibration_from_the_first_block_and_follows_the_port() {
        let mut wired = wired();
        wired
            .calibration
            .set_table(vec![calibrated("card", "headphones", false)]);
        wired.calibration.set_place(Some(("card", "speakers")));
        let first = run_block(&mut wired.lanes.output, 0);
        assert!(
            (left_over_right(&first) - 1.0).abs() < 1e-6,
            "not on this port"
        );

        wired.calibration.set_place(Some(("card", "headphones")));
        wired.lanes.output.begin_pair();
        let first = run_block(&mut wired.lanes.output, 1);
        assert!(
            (left_over_right(&first) - 0.501).abs() < 0.001,
            "from the first block: {}",
            left_over_right(&first)
        );
        assert!(wired.calibration.spec().speakers.is_some());

        // Taken away while it plays: the left speaker rises at most 3 dB a second.
        wired.calibration.set_table(Vec::new());
        let mut block = Vec::new();
        for index in 2..102 {
            block = run_block(&mut wired.lanes.output, index);
        }
        let after_a_second = 20.0 * left_over_right(&block).log10();
        assert!((after_a_second + 3.0).abs() < 0.1, "{after_a_second}");

        // A pause on the same pair: the lane fades in again, and the left speaker goes on rising
        // from where it was rather than coming back at full level.
        wired.lanes.output.fade_in();
        for index in 102..152 {
            block = run_block(&mut wired.lanes.output, index);
        }
        let after_the_pause = 20.0 * left_over_right(&block).log10();
        assert!(
            (after_the_pause + 1.5).abs() < 0.1,
            "half a second later, 1.5 dB more: {after_the_pause}"
        );
    }

    /// An entry with a headphone profile of one made-up filter.
    fn with_profile(device: &str) -> OutputCalibration {
        let mut entry = OutputCalibration::new(device, "");
        entry.profile_on = true;
        entry.preamp_db = -2.0;
        entry.filters = vec!["PK 1000 3 1.5".to_owned()];
        entry
    }

    #[test]
    fn the_profile_is_designed_on_the_control_side_for_the_lanes_rate_and_handed_over_designed() {
        let mut wired = wired();
        wired.calibration.set_table(vec![with_profile("card")]);
        wired.calibration.set_place(Some(("card", "")));
        assert!(wired.calibration.spec().profile.is_some());
        assert!(
            wired.calibration.handed().designed.is_none(),
            "no rate yet: nothing designed"
        );
        wired.calibration.set_rate(48_000.0);
        let handed = *wired.calibration.handed();
        let designed = handed.designed.expect("designed for the lane's rate");
        assert_eq!(designed.rate, 48_000.0);
        assert!(designed.design.is_some());
        // A publish that changes nothing of the profile designs nothing again.
        wired.calibration.set_place(Some(("card", "")));
        wired.calibration.set_preview(None);
        assert_eq!(wired.calibration.handed().generation, handed.generation);

        // The lane takes the design as it is handed: marked, it plays the mark.
        let mut marked = handed;
        if let Some(design) = marked.designed.as_mut().and_then(|d| d.design.as_mut()) {
            design.preamp_db = -7.25;
        }
        marked.generation += 1;
        wired.calibration.writer.write(marked);
        run_block(&mut wired.lanes.output, 0);
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!();
        };
        assert_eq!(
            dsp.engine.correction().design().map(|d| d.preamp_db),
            Some(-7.25),
            "not designed again on the audio thread"
        );
    }

    #[test]
    fn the_windows_preview_plays_in_place_of_the_saved_entry_until_it_ends() {
        let mut wired = wired();
        wired.calibration.set_place(Some(("card", "")));
        wired
            .calibration
            .set_table(vec![calibrated("card", "", false)]);
        let mut preview = calibrated("card", "", false);
        preview.levels_db.clear();
        wired
            .calibration
            .set_preview(Some((preview.clone(), Compare::default())));
        assert!(wired.calibration.spec().preview);
        assert_eq!(wired.calibration.spec().speakers, None);
        // A preview for another device changes nothing here.
        preview.device = "other".to_owned();
        wired
            .calibration
            .set_preview(Some((preview, Compare::default())));
        assert!(wired.calibration.spec().speakers.is_some());
        wired.calibration.set_preview(None);
        assert!(!wired.calibration.spec().preview);
    }

    /// A request of the window's (design §4.3): the lane's phases as the meters tell them.
    fn ask(wired: &mut Wired, generation: u32, sound: ProbeSound, asked: Instant) {
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!("the output slot holds the output lane's DSP");
        };
        dsp.ask_probe(ProbeArm {
            generation,
            sound,
            listening: Listening::Headphones,
            step: 0,
            asked,
            measure: false,
        });
    }

    fn probe_report(wired: &Wired) -> ProbeReport {
        wired.lanes.output.meters().probe
    }

    #[test]
    fn a_test_sound_waits_for_packets_to_have_flowed_then_plays_and_ends_by_itself() {
        let mut wired = wired();
        wired.lanes.output.set_volume(&[0.5; CHANNELS]);
        assert_eq!(probe_report(&wired), ProbeReport::default());
        assert!(!wired.lanes.output.wants_to_run());
        ask(&mut wired, 7, ProbeSound::Channel(1), Instant::now());
        assert!(wired.lanes.output.wants_to_run(), "a request runs the lane");
        assert_eq!(probe_report(&wired).phase, ProbePhase::Waiting);
        // 300 ms at 48 kHz is 30 blocks of 480 frames: nothing plays before that.
        for index in 0..29 {
            run_block(&mut wired.lanes.output, index);
            assert_eq!(probe_report(&wired).phase, ProbePhase::Waiting, "{index}");
        }
        run_block(&mut wired.lanes.output, 29);
        let report = probe_report(&wired);
        assert_eq!((report.generation, report.phase), (7, ProbePhase::Playing));
        assert!(
            !report.slider_limits,
            "the headphones' cap is below half volume"
        );
        let mut index = 30;
        while probe_report(&wired).phase == ProbePhase::Playing {
            run_block(&mut wired.lanes.output, index);
            index += 1;
            assert!(index < 30 + 400, "a test sound ends by itself");
        }
        assert_eq!(probe_report(&wired).phase, ProbePhase::Ended);
        assert!(!wired.lanes.output.wants_to_run());
        // From its arming to its end: never longer than the longest a request may last.
        let seconds = (index - 30) as f64 * 480.0 / 48_000.0;
        assert!(seconds <= crossfx_dsp::probe::LONGEST_SECONDS, "{seconds}");
    }

    #[test]
    fn a_test_sound_follows_the_volume_down_while_it_plays() {
        let mut wired = wired();
        wired.lanes.output.set_volume(&[1.0; CHANNELS]);
        ask(&mut wired, 2, ProbeSound::Channel(0), Instant::now());
        let mut index = 0;
        while probe_report(&wired).phase == ProbePhase::Waiting {
            run_block(&mut wired.lanes.output, index);
            index += 1;
        }
        // Past the lead and the rise; the tone of the music is faded out under it.
        for _ in 0..30 {
            run_block(&mut wired.lanes.output, index);
            index += 1;
        }
        let loud = run_block(&mut wired.lanes.output, index);
        let level = |block: &[f32]| block.iter().step_by(2).fold(0.0_f32, |p, s| p.max(s.abs()));
        let before = level(&loud);
        assert!(before > 0.0);
        wired.lanes.output.set_volume(&[0.1; CHANNELS]);
        run_block(&mut wired.lanes.output, index + 1);
        run_block(&mut wired.lanes.output, index + 2);
        let quiet = run_block(&mut wired.lanes.output, index + 3);
        assert!(
            level(&quiet) < 0.2 * before,
            "turned down with the slider: {} of {before}",
            level(&quiet)
        );
        assert_eq!(probe_report(&wired).phase, ProbePhase::Playing);
    }

    #[test]
    fn a_test_sound_asked_too_long_ago_is_dropped_unheard_never_played_late() {
        let mut wired = wired();
        wired.lanes.output.set_volume(&[1.0; CHANNELS]);
        let Some(long_ago) = Instant::now().checked_sub(PROBE_START_LIMIT + Duration::from_secs(1))
        else {
            return;
        };
        ask(&mut wired, 3, ProbeSound::Front, long_ago);
        run_block(&mut wired.lanes.output, 0);
        assert_eq!(probe_report(&wired).phase, ProbePhase::Dropped);
        for index in 1..200 {
            run_block(&mut wired.lanes.output, index);
            let Some(dsp) = wired.lanes.output.as_output_mut() else {
                unreachable!();
            };
            assert!(!dsp.probe_playing(), "{index}");
        }
        assert!(!wired.lanes.output.wants_to_run());
        assert_eq!(probe_report(&wired).phase, ProbePhase::Dropped);
    }

    #[test]
    fn stop_a_new_pair_and_the_mute_end_a_test_sound_and_leaving_idle_keeps_a_waiting_one() {
        let mut wired = wired();
        wired.lanes.output.set_volume(&[0.5; CHANNELS]);
        // Stop, while it waits: dropped.
        ask(&mut wired, 1, ProbeSound::Channel(0), Instant::now());
        wired
            .lanes
            .output
            .as_output_mut()
            .expect("output")
            .stop_probe();
        assert_eq!(probe_report(&wired).phase, ProbePhase::Dropped);
        assert!(!wired.lanes.output.wants_to_run());

        // The lane leaves idle (Windows' fade in): a waiting request is kept.
        ask(&mut wired, 2, ProbeSound::Channel(0), Instant::now());
        wired.lanes.output.fade_in();
        assert!(wired.lanes.output.wants_to_run());
        assert_eq!(
            (probe_report(&wired).generation, probe_report(&wired).phase),
            (2, ProbePhase::Waiting)
        );
        // A new pair: dropped unheard.
        wired.lanes.output.begin_pair();
        assert_eq!(probe_report(&wired).phase, ProbePhase::Dropped);
        assert!(!wired.lanes.output.wants_to_run());

        // Playing, then stopped: over within the 20 ms fade (two blocks).
        ask(&mut wired, 4, ProbeSound::Channel(0), Instant::now());
        for index in 0..31 {
            run_block(&mut wired.lanes.output, index);
        }
        assert_eq!(probe_report(&wired).phase, ProbePhase::Playing);
        wired
            .lanes
            .output
            .as_output_mut()
            .expect("output")
            .stop_probe();
        for index in 31..34 {
            run_block(&mut wired.lanes.output, index);
        }
        assert_eq!(probe_report(&wired).phase, ProbePhase::Ended);

        // Muted: not played, and said so.
        let mut params = busy_output_params(true);
        params.power = true;
        wired.params.write(params);
        run_block(&mut wired.lanes.output, 40);
        ask(&mut wired, 5, ProbeSound::Channel(0), Instant::now());
        for index in 41..72 {
            run_block(&mut wired.lanes.output, index);
        }
        assert_eq!(probe_report(&wired).phase, ProbePhase::Muted);
    }

    #[test]
    fn a_test_sound_for_a_channel_or_a_front_pair_the_lane_lacks_is_dropped() {
        let mut wired = wired();
        wired.lanes.output.set_volume(&[0.5; CHANNELS]);
        ask(&mut wired, 9, ProbeSound::Channel(5), Instant::now());
        for index in 0..31 {
            run_block(&mut wired.lanes.output, index);
        }
        assert_eq!(probe_report(&wired).phase, ProbePhase::Dropped);
        // The phase page inverts one of the front pair, never another channel.
        ask(
            &mut wired,
            10,
            ProbeSound::Phase {
                invert: 3,
                inverted_first: true,
            },
            Instant::now(),
        );
        for index in 31..62 {
            run_block(&mut wired.lanes.output, index);
        }
        assert_eq!(probe_report(&wired).phase, ProbePhase::Dropped);
    }

    #[test]
    fn the_volume_not_the_cap_is_said_to_limit_a_quiet_slider() {
        let mut wired = wired();
        // −60 dB: below the headphones' first cap of −46 dB.
        wired.lanes.output.set_volume(&[0.001; CHANNELS]);
        ask(&mut wired, 1, ProbeSound::Channel(0), Instant::now());
        for index in 0..31 {
            run_block(&mut wired.lanes.output, index);
        }
        let report = probe_report(&wired);
        assert_eq!(report.phase, ProbePhase::Playing);
        assert!(report.slider_limits, "{report:?}");
    }

    #[test]
    fn the_test_sound_follows_the_lanes_volume_ends_by_itself_and_obeys_the_mute() {
        let mut wired = wired();
        wired.lanes.output.set_volume(&[0.5; CHANNELS]);
        run_block(&mut wired.lanes.output, 0);
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!("the output slot holds the output lane's DSP");
        };
        dsp.arm_probe(ProbeKind::Channel(0), 0.0);
        assert!(dsp.probe_playing());
        let peak = 10_f32.powf(crossfx_dsp::probe::PEAK_DBFS as f32 / 20.0);
        let mut loudest = [0.0_f32; 2];
        for index in 1..220 {
            let block = run_block(&mut wired.lanes.output, index);
            for frame in block.chunks(2).skip(1) {
                loudest[0] = loudest[0].max(frame[0].abs());
                loudest[1] = loudest[1].max(frame[1].abs());
            }
        }
        // The left channel's sound is under the slider (0.5) times its peak; the right one carries
        // the music returning only, never above its own level.
        assert!(
            loudest[0] > 0.01 && loudest[0] <= peak * 0.5 + 1e-6,
            "{loudest:?}"
        );
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!();
        };
        assert!(!dsp.probe_playing(), "ended by itself");

        // Muted, nothing is armed.
        let mut params = busy_output_params(true);
        params.power = true;
        wired.params.write(params);
        run_block(&mut wired.lanes.output, 300);
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!();
        };
        dsp.arm_probe(ProbeKind::Front, 0.0);
        assert!(!dsp.probe_playing());
        dsp.stop_probe();
    }

    /// The audio thread never drops an engine. When the return channel is full — the main loop
    /// has not drained it yet — the displaced engine is parked, and no further replacement is
    /// taken until the parked one has gone back.
    #[test]
    fn a_displaced_engine_is_parked_rather_than_dropped_while_the_return_channel_is_full() {
        let (mut dsp, handover) = input_dsp_for_tests();
        for _ in 0..ChainHandover::RETIRED_IN_FLIGHT {
            dsp.retired
                .try_send(voice_engine(ChainSpec::voice()))
                .expect("room for this many");
        }

        handover
            .replacement
            .try_send(voice_engine(ChainSpec::podcast()))
            .expect("empty slot");
        dsp.refresh();
        assert_eq!(dsp.engine.spec(), ChainSpec::podcast(), "taken");
        assert!(
            dsp.parked
                .as_ref()
                .is_some_and(|e| e.spec() == ChainSpec::voice()),
            "…and the displaced engine parked, because nothing could take it"
        );

        // A second replacement waits while one is parked.
        handover
            .replacement
            .try_send(voice_engine(ChainSpec::broadcast()))
            .expect("the slot was emptied by the adoption");
        dsp.refresh();
        assert_eq!(dsp.engine.spec(), ChainSpec::podcast(), "not yet");
        assert!(dsp.parked.is_some());

        // The main loop drains; the parked engine goes back and the second replacement is taken.
        while handover.retired.try_recv().is_ok() {}
        dsp.refresh();
        assert_eq!(dsp.engine.spec(), ChainSpec::broadcast());
        assert!(dsp.parked.is_none());
        let back: Vec<ChainSpec> = std::iter::from_fn(|| handover.retired.try_recv().ok())
            .map(|engine| engine.spec())
            .collect();
        assert_eq!(back, [ChainSpec::voice(), ChainSpec::podcast()]);
    }

    /// A replacement still in flight when its pair comes down was built for a spec the main loop
    /// may since have moved on from. `set_spec` — the in-place path the next `build_nodes` takes
    /// — drains it here rather than letting the next pair adopt it as if it were current.
    #[test]
    fn a_replacement_left_in_flight_is_dropped_on_the_main_loop_not_adopted_by_the_next_pair() {
        let (mut dsp, handover) = input_dsp_for_tests();
        handover
            .replacement
            .try_send(voice_engine(ChainSpec::podcast()))
            .expect("empty slot");

        dsp.set_spec(ChainSpec::broadcast());
        assert_eq!(dsp.engine.spec(), ChainSpec::broadcast());

        dsp.refresh();
        assert_eq!(
            dsp.engine.spec(),
            ChainSpec::broadcast(),
            "the stale podcast engine was drained, not adopted"
        );
    }

    // ---- the `mute` both snapshots carry (U13): silence after the chain ----

    /// Both lanes with the GUI's ends of their parameter buffers kept, so a test can publish a
    /// snapshot the way `EngineHandle::set_params` does.
    struct Wired {
        lanes: PerDirection<LaneDsp>,
        params: Input<DspParams>,
        input_params: Input<InputDspParams>,
        _handover: ChainHandover,
        /// The control side of the output lane's calibration.
        calibration: CalibrationFeed,
    }

    fn wired() -> Wired {
        let (params_in, params) = TripleBuffer::new(&DspParams::default()).split();
        let (input_params_in, input_params) = TripleBuffer::new(&InputDspParams::default()).split();
        let meters = PerDirection::from_fn(|_| TripleBuffer::new(&Meters::default()).split().0);
        let events =
            PerDirection::from_fn(|_| crossbeam_channel::bounded(crate::EVENT_QUEUE_LEN).1);
        let (calibration, reader) = CalibrationFeed::new(Vec::new());
        let (mut lanes, handover) = build(params, input_params, meters, events);
        lanes.output.listen_to_calibration(reader);
        for (_, dsp) in lanes.iter_mut() {
            dsp.set_format(48_000.0, 2);
        }
        Wired {
            lanes,
            params: params_in,
            input_params: input_params_in,
            _handover: handover,
            calibration,
        }
    }

    /// A 1 kHz tone at −6 dBFS on both channels, one 480-frame block starting at `block_index`,
    /// as the little-endian bytes NODE 1 is handed.
    fn tone_block(block_index: usize) -> Vec<u8> {
        const FRAMES: usize = 480;
        (0..FRAMES)
            .flat_map(|frame| {
                let n = (block_index * FRAMES + frame) as f32;
                let sample = 0.5 * (std::f32::consts::TAU * 1_000.0 * n / 48_000.0).sin();
                [sample, sample]
            })
            .flat_map(f32::to_le_bytes)
            .collect()
    }

    /// One block through a lane, as the callback runs it: refresh, then process.
    pub(crate) fn run_block(dsp: &mut LaneDsp, block_index: usize) -> Vec<f32> {
        dsp.refresh();
        dsp.process_bytes(&tone_block(block_index), 2)
            .expect("a block that fits")
            .to_vec()
    }

    fn is_silent(block: &[f32]) -> bool {
        block.iter().all(|sample| *sample == 0.0)
    }

    /// How many of [`tone_block`]'s 480-frame blocks a mute or an unmute takes to fade: 20 ms at
    /// 48 kHz is 960 frames.
    const FADE_BLOCKS: usize = 2;

    fn peak(block: &[f32]) -> f32 {
        block
            .iter()
            .fold(0.0_f32, |acc, sample| acc.max(sample.abs()))
    }

    /// A snapshot of the music chain with state that remembers: a boosted band, the leveller, and
    /// every effect up — so a chain that stopped while muted would come back different.
    pub(crate) fn busy_output_params(mute: bool) -> DspParams {
        let mut params = DspParams {
            mute,
            effects: [0.6; crossfx_core::Effect::COUNT],
            volume_leveling_db: 2.0,
            ..DspParams::default()
        };
        params.band_boost_db[3] = 6.0;
        params.sanitise();
        params
    }

    #[test]
    fn a_muted_output_lane_fades_to_silence_and_hands_the_ring_silence() {
        let mut w = wired();
        let playing = run_block(&mut w.lanes.output, 0);
        assert!(!is_silent(&playing), "the tone gets through unmuted");

        w.params.write(busy_output_params(true));
        for index in 1..=FADE_BLOCKS {
            let fading = run_block(&mut w.lanes.output, index);
            assert!(!is_silent(&fading), "block {index} is the fade, not a cut");
        }
        for index in FADE_BLOCKS + 1..FADE_BLOCKS + 5 {
            assert!(
                is_silent(&run_block(&mut w.lanes.output, index)),
                "block {index}"
            );
        }

        w.params.write(busy_output_params(false));
        assert!(
            !is_silent(&run_block(&mut w.lanes.output, 10)),
            "and comes back on the first block after the unmute"
        );
    }

    #[test]
    fn a_mute_and_an_unmute_ramp_the_level_rather_than_stepping_it() {
        // The DSP track's note on audit #11: the mute was a hard cut, a step of up to full scale
        // between two samples under a bass note, and so was the unmute. Measured against a lane
        // that is never muted, fed the same: neither edge of the mute may add a step to what the
        // programme does on its own.
        let mut muted = wired();
        let mut reference = wired();
        muted.params.write(busy_output_params(false));
        reference.params.write(busy_output_params(false));
        let mut out = Vec::new();
        let mut plain = Vec::new();
        for index in 0..2 + 2 * FADE_BLOCKS + 2 {
            if index == 2 {
                muted.params.write(busy_output_params(true));
            }
            if index == 2 + FADE_BLOCKS + 1 {
                muted.params.write(busy_output_params(false));
            }
            out.extend(run_block(&mut muted.lanes.output, index));
            plain.extend(run_block(&mut reference.lanes.output, index));
        }
        let steps = |samples: &[f32]| -> Vec<f32> {
            samples
                .iter()
                .step_by(2)
                .collect::<Vec<_>>()
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .collect()
        };
        // From the second block on, past the chain's own start.
        let (plain, out) = (&plain[960..], &out[960..]);
        let natural = steps(plain).into_iter().fold(0.0_f32, f32::max);
        let loudest = out.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
        assert!(
            natural > 0.0 && natural < loudest / 2.0,
            "the fixture must tell a cut from the programme: {natural} against {loudest}"
        );
        for (at, step) in steps(out).into_iter().enumerate() {
            assert!(
                step <= natural * 1.05,
                "a step of {step} at frame {at}, the programme's own at most {natural}"
            );
        }
        // And the fade really reaches silence in between.
        let silent = &out[(1 + FADE_BLOCKS) * 960..(2 + FADE_BLOCKS) * 960];
        assert!(is_silent(silent), "peak {}", peak(silent));
    }

    #[test]
    fn a_muted_input_lane_hands_the_recorder_silence() {
        let mut w = wired();
        assert!(!is_silent(&run_block(&mut w.lanes.input, 0)));

        w.input_params.write(InputDspParams {
            mute: true,
            ..InputDspParams::default()
        });
        for index in 1..=FADE_BLOCKS {
            run_block(&mut w.lanes.input, index);
        }
        for index in FADE_BLOCKS + 1..FADE_BLOCKS + 5 {
            assert!(
                is_silent(&run_block(&mut w.lanes.input, index)),
                "block {index}"
            );
        }

        w.input_params.write(InputDspParams::default());
        assert!(!is_silent(&run_block(&mut w.lanes.input, 10)));
    }

    #[test]
    fn the_mute_silences_a_bypassed_lane_too() {
        // Power off still passes audio — the master gain survives a bypass — so a mute that lived
        // inside the chain's power branch would leak exactly the blocks a sleeping system sends.
        let mut w = wired();
        w.params.write(DspParams {
            power: false,
            mute: true,
            ..DspParams::default()
        });
        assert!(is_silent(&run_block(&mut w.lanes.output, 0)));
        w.input_params.write(InputDspParams {
            power: false,
            mute: true,
            ..InputDspParams::default()
        });
        assert!(is_silent(&run_block(&mut w.lanes.input, 0)));
    }

    #[test]
    fn a_lane_muted_from_its_first_block_is_silent_from_its_first_sample() {
        // A microphone muted before the recorder opens it gets exact silence, not the 20 ms of
        // fade out a mute while it plays takes: nothing played before its first block.
        let mut w = wired();
        w.params.write(busy_output_params(true));
        w.input_params.write(InputDspParams {
            mute: true,
            ..InputDspParams::default()
        });
        for index in 0..=FADE_BLOCKS {
            assert!(
                is_silent(&run_block(&mut w.lanes.output, index)),
                "the music lane, block {index}"
            );
            assert!(
                is_silent(&run_block(&mut w.lanes.input, index)),
                "the microphone, block {index}"
            );
        }
    }

    #[test]
    fn a_new_pair_starts_at_the_mute_it_finds_and_only_a_mute_while_it_plays_fades() {
        // One period of the 1 kHz tone at 48 kHz, both channels: where a fade shows.
        const PERIOD: usize = 2 * 48;
        let rises =
            |block: &[f32]| peak(&block[..PERIOD]) < 0.2 * peak(&block[block.len() - PERIOD..]);
        let mut w = wired();
        for (direction, dsp) in w.lanes.iter_mut() {
            let lane = direction.key();
            // Playing, unmuted; then muted while it has no pair — a device change, a reconnect.
            assert!(!is_silent(&run_block_held(dsp, 0, false)), "{lane}");
            dsp.begin_pair();
            for index in 1..=FADE_BLOCKS {
                assert!(
                    is_silent(&run_block_held(dsp, index, true)),
                    "the {lane} lane's new pair, muted, block {index}"
                );
            }
            // Unmuted while it plays: the 20 ms fade in, from silence.
            let back = run_block_held(dsp, FADE_BLOCKS + 1, false);
            assert!(
                !is_silent(&back) && rises(&back),
                "the {lane} lane fades in"
            );
            // Muted again, and the next pair unmuted: whole at once under the pair's own fade in
            // from silence, with no mute fade left to finish behind it.
            for index in FADE_BLOCKS + 2..=3 * FADE_BLOCKS + 2 {
                run_block_held(dsp, index, true);
            }
            dsp.begin_pair();
            let pair = run_block_held(dsp, 20, false);
            assert!(
                !is_silent(&pair) && rises(&pair),
                "the {lane} lane's pair fades in"
            );
            assert!(
                (dsp.tail_mut().mute_level - 1.0).abs() < f32::EPSILON,
                "the {lane} lane's new pair plays unmuted from its first block"
            );
        }
    }

    #[test]
    fn a_route_muted_from_its_first_block_is_silent_from_its_first_sample() {
        let (mut dsp, _writer, _, _) = route(
            RouteParams::Output(busy_output_params(true)),
            ChainSpec::voice(),
        );
        dsp.set_format(48_000.0, 2);
        dsp.begin_pair();
        assert!(is_silent(&run_block(&mut dsp, 0)));
        let (mut dsp, _writer, _, _) = route(
            RouteParams::Input(InputDspParams {
                mute: true,
                ..InputDspParams::default()
            }),
            ChainSpec::voice(),
        );
        dsp.set_format(48_000.0, 2);
        dsp.begin_pair();
        assert!(is_silent(&run_block(&mut dsp, 0)));
    }

    #[test]
    fn the_output_chain_keeps_running_under_the_mute_so_the_unmute_joins_it_in_step() {
        // Two lanes fed the same programme, one muted for a while. If the mute had stopped the
        // chain, the filters, the leveller and the effects would resume from the state they held
        // when it began; running under it, they are exactly where the never-muted lane's are, and
        // the first block after the unmute is bit for bit the same.
        let mut muted = wired();
        let mut reference = wired();
        muted.params.write(busy_output_params(false));
        reference.params.write(busy_output_params(false));
        for index in 0..3 {
            run_block(&mut muted.lanes.output, index);
            run_block(&mut reference.lanes.output, index);
        }

        muted.params.write(busy_output_params(true));
        for index in 3..40 {
            let block = run_block(&mut muted.lanes.output, index);
            assert!(
                index < 3 + FADE_BLOCKS || is_silent(&block),
                "block {index}"
            );
            run_block(&mut reference.lanes.output, index);
        }

        // Once the unmute has faded in, bit for bit the never-muted lane's.
        muted.params.write(busy_output_params(false));
        for index in 40..40 + FADE_BLOCKS {
            run_block(&mut muted.lanes.output, index);
            run_block(&mut reference.lanes.output, index);
        }
        for index in 40 + FADE_BLOCKS..43 + FADE_BLOCKS {
            assert_eq!(
                run_block(&mut muted.lanes.output, index),
                run_block(&mut reference.lanes.output, index),
                "block {index}"
            );
        }
        // And the meters followed the chain, not the silence: the processed-time counter is the
        // same on both.
        assert_eq!(
            muted.lanes.output.meters().processed_samples,
            reference.lanes.output.meters().processed_samples
        );
    }

    #[test]
    fn the_voice_chain_and_the_calibration_counters_keep_running_under_the_mute() {
        let mut muted = wired();
        let mut reference = wired();
        let mute = InputDspParams {
            mute: true,
            ..InputDspParams::default()
        };
        for index in 0..3 {
            run_block(&mut muted.lanes.input, index);
            run_block(&mut reference.lanes.input, index);
        }
        muted.input_params.write(mute);
        for index in 3..40 {
            let block = run_block(&mut muted.lanes.input, index);
            assert!(
                index < 3 + FADE_BLOCKS || is_silent(&block),
                "block {index}"
            );
            run_block(&mut reference.lanes.input, index);
        }
        let (during, expected) = (muted.lanes.input.meters(), reference.lanes.input.meters());
        assert_eq!(
            during.capture_frames, expected.capture_frames,
            "the wizard's counters follow the microphone, not the mute"
        );
        assert!(during.input_peak > 0.4, "{}", during.input_peak);

        muted.input_params.write(InputDspParams::default());
        for index in 40..40 + FADE_BLOCKS {
            run_block(&mut muted.lanes.input, index);
            run_block(&mut reference.lanes.input, index);
        }
        for index in 40 + FADE_BLOCKS..43 + FADE_BLOCKS {
            assert_eq!(
                run_block(&mut muted.lanes.input, index),
                run_block(&mut reference.lanes.input, index),
                "block {index}"
            );
        }
    }

    #[test]
    fn one_lanes_mute_leaves_the_other_lane_playing() {
        // The two snapshots are separate paths; sleeping is both lanes muting, each through its
        // own, and a mute of one is never the other's.
        let mut w = wired();
        w.params.write(DspParams {
            mute: true,
            ..DspParams::default()
        });
        assert!(is_silent(&run_block(&mut w.lanes.output, 0)));
        assert!(!is_silent(&run_block(&mut w.lanes.input, 0)));

        let mut w = wired();
        w.input_params.write(InputDspParams {
            mute: true,
            ..InputDspParams::default()
        });
        assert!(is_silent(&run_block(&mut w.lanes.input, 0)));
        assert!(!is_silent(&run_block(&mut w.lanes.output, 0)));
    }

    #[test]
    fn a_lane_starts_unmuted_before_its_first_snapshot() {
        // The holder is built before any snapshot is read; its first block must not be silence
        // the user never asked for.
        let (lanes, _handover) = lanes_for_tests();
        let LaneDsp::Output(output) = &lanes.output else {
            unreachable!("the output slot holds the output lane's DSP");
        };
        assert!(!output.muted);
        let LaneDsp::Input(input) = &lanes.input else {
            unreachable!("the input slot holds the input lane's DSP");
        };
        assert!(!input.muted);
    }

    /// One block through a lane as NODE 1 runs it while the engine holds the lane `silent` or not:
    /// refresh, the engine's mute, then process.
    fn run_block_held(dsp: &mut LaneDsp, block_index: usize, silent: bool) -> Vec<f32> {
        dsp.refresh();
        dsp.set_system_mute(silent);
        dsp.process_bytes(&tone_block(block_index), 2)
            .expect("a block that fits")
            .to_vec()
    }

    #[test]
    fn the_engines_own_mute_silences_both_lanes_whatever_their_snapshots_say() {
        // The system is going to sleep: the engine silences both lanes itself, and the GUI's
        // snapshots — unmuted, and never written by the engine — have no say in it.
        let mut w = wired();
        for (direction, dsp) in w.lanes.iter_mut() {
            assert!(
                !is_silent(&run_block_held(dsp, 0, false)),
                "the {} lane plays before the sleep",
                direction.key()
            );
            for index in 1..=FADE_BLOCKS {
                run_block_held(dsp, index, true);
            }
            for index in FADE_BLOCKS + 1..FADE_BLOCKS + 5 {
                assert!(
                    is_silent(&run_block_held(dsp, index, true)),
                    "the {} lane, block {index}",
                    direction.key()
                );
            }
            assert!(
                !is_silent(&run_block_held(dsp, 10, false)),
                "the {} lane plays on the first block after the engine lets it",
                direction.key()
            );
        }
    }

    #[test]
    fn either_mute_is_enough_and_neither_lifts_the_other() {
        let mut w = wired();
        // The engine holds the lane silent; the app's own mute coming and going changes nothing.
        w.params.write(busy_output_params(true));
        assert!(is_silent(&run_block_held(&mut w.lanes.output, 0, true)));
        w.params.write(busy_output_params(false));
        assert!(
            is_silent(&run_block_held(&mut w.lanes.output, 1, true)),
            "the app unmuting does not wake a sleeping system's lane"
        );
        // And the other way: the engine letting go leaves a lane the app muted muted.
        w.input_params.write(InputDspParams {
            mute: true,
            ..InputDspParams::default()
        });
        assert!(is_silent(&run_block_held(&mut w.lanes.input, 0, true)));
        assert!(
            is_silent(&run_block_held(&mut w.lanes.input, 1, false)),
            "the wake does not unmute what the app muted"
        );
        w.input_params.write(InputDspParams::default());
        assert!(!is_silent(&run_block_held(&mut w.lanes.input, 2, false)));
    }

    #[test]
    fn the_chain_keeps_running_under_the_engines_mute_so_the_wake_joins_it_in_step() {
        let mut held = wired();
        let mut reference = wired();
        held.params.write(busy_output_params(false));
        reference.params.write(busy_output_params(false));
        for index in 0..3 {
            run_block_held(&mut held.lanes.output, index, false);
            run_block(&mut reference.lanes.output, index);
        }
        for index in 3..40 {
            let block = run_block_held(&mut held.lanes.output, index, true);
            assert!(
                index < 3 + FADE_BLOCKS || is_silent(&block),
                "block {index}"
            );
            run_block(&mut reference.lanes.output, index);
        }
        for index in 40..40 + FADE_BLOCKS {
            run_block_held(&mut held.lanes.output, index, false);
            run_block(&mut reference.lanes.output, index);
        }
        for index in 40 + FADE_BLOCKS..43 + FADE_BLOCKS {
            assert_eq!(
                run_block_held(&mut held.lanes.output, index, false),
                run_block(&mut reference.lanes.output, index),
                "block {index}"
            );
        }
    }

    #[test]
    fn a_lane_starts_without_the_engines_mute() {
        let (lanes, _handover) = lanes_for_tests();
        let LaneDsp::Output(output) = &lanes.output else {
            unreachable!("the output slot holds the output lane's DSP");
        };
        assert!(!output.system_muted);
        let LaneDsp::Input(input) = &lanes.input else {
            unreachable!("the input slot holds the input lane's DSP");
        };
        assert!(!input.system_muted);
    }

    #[test]
    fn the_mute_touches_only_the_processed_block() {
        let mut tail = Tail::new();
        let mut scratch = [0.25_f32; 8];
        let (block, rest) = scratch.split_at_mut(4);
        tail.fade_mute(true, block, 2);
        assert_eq!(block, [0.0; 4]);
        assert_eq!(
            rest, [0.25; 4],
            "the scratch past the block is not the ring's"
        );
        let mut tail = Tail::new();
        tail.fade_mute(false, rest, 2);
        assert_eq!(rest, [0.25; 4], "unmuted is a straight wire");
    }

    /// A [`Tail`] past its first block, playing unmuted: the one a mute fades.
    fn playing_tail() -> Tail {
        let mut tail = Tail::new();
        tail.fade_mute(false, &mut [0.5; 2], 2);
        tail
    }

    #[test]
    fn a_mute_fades_out_in_twenty_milliseconds_at_any_rate() {
        for rate in [44_100.0_f32, 48_000.0, 96_000.0] {
            let mut tail = playing_tail();
            tail.set_rate(rate);
            let frames = (rate * MUTE_FADE_SECONDS).round() as usize;
            let mut block = vec![1.0_f32; frames * 2];
            tail.fade_mute(true, &mut block, 2);
            assert!(block[0] > 0.99, "{rate}: the first frame is nearly whole");
            assert!(
                block[frames * 2 - 1] < 1e-3,
                "{rate}: {}",
                block[frames * 2 - 1]
            );
            for pair in block.as_chunks::<2>().0.windows(2) {
                assert!(pair[1][0] <= pair[0][0], "{rate}: the level only falls");
            }
        }
    }

    /// The music lane never takes a voice engine, however many are waiting: the hand-over's
    /// receiver is the voice lane's alone.
    #[test]
    fn a_replacement_voice_engine_is_never_taken_by_the_music_lane() {
        let (mut lanes, handover) = lanes_for_tests();
        handover
            .replacement
            .try_send(voice_engine(ChainSpec::podcast()))
            .expect("empty slot");
        lanes.output.refresh();
        assert!(
            handover.replacement.is_full(),
            "still waiting for the voice lane"
        );
        lanes.input.refresh();
        assert!(handover.replacement.is_empty(), "the voice lane took it");
        assert_eq!(
            lanes.input.as_input_mut().map(|d| d.engine.spec()),
            Some(ChainSpec::podcast())
        );
    }

    // ---- after the chain: the node's volume and a new pair's fade in (U10, U11)

    /// `frames` stereo frames of full-scale DC, so what comes out is the gain itself.
    fn ones(frames: usize) -> Vec<f32> {
        vec![1.0; frames * 2]
    }

    fn tail_at(rate: f32) -> Tail {
        let mut tail = Tail::new();
        tail.set_rate(rate);
        tail
    }

    fn left(block: &[f32]) -> Vec<f32> {
        block.iter().step_by(2).copied().collect()
    }

    #[test]
    fn a_new_pair_rises_linearly_from_silence_to_its_volume_in_thirty_milliseconds() {
        let mut tail = tail_at(48_000.0);
        tail.begin_pair();
        let mut heard = Vec::new();
        for _ in 0..4 {
            let mut block = ones(480);
            tail.apply(&mut block, 2);
            heard.extend(left(&block));
        }
        let len = 1_440;
        assert_eq!(heard[0], 0.0, "from silence");
        for (frame, &gain) in heard.iter().enumerate().take(len) {
            let expected = frame as f32 / len as f32;
            assert!((gain - expected).abs() < 1e-6, "frame {frame}: {gain}");
        }
        assert!(
            heard[len..].iter().all(|&gain| gain == 1.0),
            "and at its volume from 30 ms on, across the block boundaries"
        );
    }

    #[test]
    fn the_fade_in_lasts_thirty_milliseconds_at_the_rate_the_pair_runs() {
        let mut tail = tail_at(44_100.0);
        tail.begin_pair();
        let mut block = ones(2_048);
        tail.apply(&mut block, 2);
        let heard = left(&block);
        assert!(heard[1_322] < 1.0);
        assert_eq!(heard[1_323], 1.0, "1323 frames at 44.1 kHz");
    }

    #[test]
    fn a_volume_change_is_ramped_across_one_block_and_held_from_the_next() {
        let mut tail = tail_at(48_000.0);
        tail.set_targets(&[0.5; CHANNELS]);
        let mut block = ones(4);
        tail.apply(&mut block, 2);
        assert_eq!(left(&block), [0.875, 0.75, 0.625, 0.5]);
        let mut block = ones(4);
        tail.apply(&mut block, 2);
        assert_eq!(left(&block), [0.5; 4]);
    }

    #[test]
    fn each_channel_follows_its_own_volume() {
        let mut tail = tail_at(48_000.0);
        let mut gains = [1.0; CHANNELS];
        gains[1] = 0.25;
        tail.set_targets(&gains);
        tail.begin_pair();
        tail.fade_len = 0;
        let mut block = ones(3);
        tail.apply(&mut block, 2);
        assert_eq!(block, [1.0, 0.25, 1.0, 0.25, 1.0, 0.25]);
    }

    #[test]
    fn a_new_pair_starts_at_its_volume_rather_than_ramping_there_from_the_last_pairs() {
        let mut tail = tail_at(48_000.0);
        let mut block = ones(4);
        tail.apply(&mut block, 2);
        assert_eq!(block, ones(4), "the last pair at unity");

        tail.set_targets(&[0.25; CHANNELS]);
        tail.begin_pair();
        let mut block = ones(2_000);
        tail.apply(&mut block, 2);
        let heard = left(&block);
        assert!(
            (heard[720] - 0.125).abs() < 1e-6,
            "half way up the fade, at 0.25"
        );
        assert_eq!(heard[1_999], 0.25);
    }

    #[test]
    fn a_tail_at_unity_with_its_fade_over_leaves_the_block_bit_for_bit_alone() {
        let mut tail = tail_at(48_000.0);
        let mut block: Vec<f32> = (0..64).map(|i| (i as f32 * 0.37).sin()).collect();
        let before = block.clone();
        tail.apply(&mut block, 2);
        assert_eq!(block, before);
    }

    #[test]
    fn a_gain_that_is_not_a_number_or_below_zero_is_heard_as_silence() {
        let mut tail = tail_at(48_000.0);
        let mut gains = [f32::NAN; CHANNELS];
        gains[1] = -3.0;
        tail.set_targets(&gains);
        tail.begin_pair();
        tail.fade_len = 0;
        let mut block = ones(2);
        tail.apply(&mut block, 2);
        assert_eq!(block, [0.0; 4]);
    }

    #[test]
    fn an_empty_block_or_no_channels_is_left_alone_rather_than_divided_by() {
        let mut tail = tail_at(48_000.0);
        tail.set_targets(&[0.5; CHANNELS]);
        tail.begin_pair();
        let mut empty: [f32; 0] = [];
        tail.apply(&mut empty, 2);
        let mut block = ones(4);
        tail.apply(&mut block, 0);
        assert_eq!(block, ones(4));
        assert_eq!(
            tail.fade_done, 0,
            "nothing was played, so the fade has not begun"
        );
    }

    #[test]
    fn both_lanes_apply_the_node_volume_after_the_chain_and_fade_a_new_pair_in() {
        let mut w = wired();
        w.params.write(DspParams {
            power: false,
            ..DspParams::default()
        });
        w.input_params.write(InputDspParams {
            power: false,
            ..InputDspParams::default()
        });
        for (direction, dsp) in w.lanes.iter_mut() {
            dsp.set_volume(&[0.5; CHANNELS]);
            dsp.begin_pair();
            let first = run_block(dsp, 0);
            assert_eq!(
                first[..2],
                [0.0, 0.0],
                "the {} lane's first frame",
                direction.key()
            );
            // 1440 frames of fade: blocks 0, 1 and 2 of 480.
            for index in 1..3 {
                run_block(dsp, index);
            }
            let settled = run_block(dsp, 3);
            let dry: Vec<f32> = tone_block(3)
                .as_chunks::<4>()
                .0
                .iter()
                .map(|raw| f32::from_le_bytes(*raw))
                .collect();
            for (wet, dry) in settled.iter().zip(&dry) {
                assert!(
                    (wet - 0.5 * dry).abs() < 1e-6,
                    "the {} lane at half volume: {wet} for {dry}",
                    direction.key()
                );
            }
        }
    }

    // ---- above unity: the part of the volume past 100 % goes in front of the chain

    /// A full-scale block — a 1 kHz square wave at ±1.0 on both channels, the loudest a client can
    /// hand the sink — `block_index` blocks in, as the little-endian bytes NODE 1 is handed.
    fn full_scale_block(block_index: usize) -> Vec<u8> {
        const FRAMES: usize = 480;
        (0..FRAMES)
            .flat_map(|frame| {
                let n = block_index * FRAMES + frame;
                let sample = if (n / 24).is_multiple_of(2) {
                    1.0_f32
                } else {
                    -1.0
                };
                [sample, sample]
            })
            .flat_map(f32::to_le_bytes)
            .collect()
    }

    /// The loudest sample of `blocks` full-scale blocks through a lane at `gain`, a new pair's fade
    /// in included.
    fn loudest_at(dsp: &mut LaneDsp, gain: f32, blocks: usize) -> f32 {
        dsp.set_volume(&[gain; CHANNELS]);
        dsp.begin_pair();
        let mut loudest = 0.0_f32;
        for index in 0..blocks {
            dsp.refresh();
            let out = dsp
                .process_bytes(&full_scale_block(index), 2)
                .expect("a block that fits");
            loudest = out
                .iter()
                .fold(loudest, |peak, sample| peak.max(sample.abs()));
        }
        loudest
    }

    #[test]
    fn a_volume_above_unity_never_takes_the_music_past_dynamic_boosts_ceiling() {
        let ceiling = crossfx_dsp::effects::dynamic_boost::MAX_OUTPUT;
        for gain in [1.5, LOUDEST_APPLIED] {
            let mut w = wired();
            let loudest = loudest_at(&mut w.lanes.output, gain, 40);
            assert!(
                loudest <= ceiling + 1e-6,
                "a full-scale programme at {gain}: {loudest} past the ceiling {ceiling}"
            );
            assert!(
                loudest > 0.9 * ceiling,
                "and it is still loud, limited rather than turned down: {loudest}"
            );
        }
    }

    #[test]
    fn a_volume_above_unity_never_takes_the_microphone_past_the_voice_limiters_ceiling() {
        let ceiling = crossfx_dsp::engine::db_to_linear(InputDspParams::default().ceiling_db);
        for gain in [1.5, LOUDEST_APPLIED] {
            let mut w = wired();
            let loudest = loudest_at(&mut w.lanes.input, gain, 40);
            assert!(
                loudest <= ceiling + 1e-6,
                "a full-scale microphone at {gain}: {loudest} past the limiter's {ceiling}"
            );
            assert!(
                loudest > 0.5 * ceiling,
                "and the microphone is still heard, limited rather than gated: {loudest}"
            );
        }
    }

    /// The top of the range the lane applies (`crate::volume`): +12 dB.
    const LOUDEST_APPLIED: f32 = 4.0;

    #[test]
    fn a_boost_is_still_heard_as_one_on_material_the_limiter_leaves_alone() {
        // Power off: the chain is bypassed, so what comes out is exactly what the two stages did.
        let mut w = wired();
        w.params.write(DspParams {
            power: false,
            ..DspParams::default()
        });
        let lane = &mut w.lanes.output;
        lane.set_volume(&[2.0; CHANNELS]);
        lane.begin_pair();
        // 1440 frames of fade: blocks 0, 1 and 2 of 480.
        for index in 0..3 {
            run_block(lane, index);
        }
        let settled = run_block(lane, 3);
        let dry: Vec<f32> = tone_block(3)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|raw| f32::from_le_bytes(*raw))
            .collect();
        for (wet, dry) in settled.iter().zip(&dry) {
            assert!(
                (wet - 2.0 * dry).abs() < 1e-6,
                "twice as loud at 200 %: {wet} for {dry}"
            );
        }
    }

    #[test]
    fn the_volume_is_split_at_unity_between_the_front_of_the_chain_and_behind_it() {
        let (mut lanes, _handover) = lanes_for_tests();
        let mut gains = [1.0; CHANNELS];
        gains[0] = 1.5;
        gains[1] = 0.25;
        gains[2] = 4.0;
        lanes.output.set_volume(&gains);
        let LaneDsp::Output(dsp) = &lanes.output else {
            unreachable!("the output slot holds the output lane's DSP");
        };
        assert_eq!(dsp.boost.target[..3], [1.5, 1.0, 4.0]);
        assert_eq!(dsp.tail.target[..3], [1.0, 0.25, 1.0]);
        for (boost, tail) in dsp.boost.target.iter().zip(&dsp.tail.target) {
            assert!(boost * tail <= 4.0, "the two multiply back to the volume");
        }
    }

    #[test]
    fn a_boost_is_ramped_across_one_block_and_a_new_pair_starts_at_it() {
        let mut boost = Boost::new();
        boost.set_targets(&[2.0; CHANNELS]);
        let mut block = ones(4);
        boost.apply(&mut block, 2);
        assert_eq!(left(&block), [1.25, 1.5, 1.75, 2.0]);
        let mut block = ones(2);
        boost.apply(&mut block, 2);
        assert_eq!(left(&block), [2.0, 2.0]);

        boost.set_targets(&[3.0; CHANNELS]);
        boost.begin_pair();
        let mut block = ones(2);
        boost.apply(&mut block, 2);
        assert_eq!(left(&block), [3.0, 3.0], "a new pair is not ramped into");
    }

    #[test]
    fn a_boost_at_unity_leaves_the_block_bit_for_bit_alone_and_a_gain_that_is_no_number_adds_none()
    {
        let mut boost = Boost::new();
        let mut gains = [0.3; CHANNELS];
        gains[1] = f32::NAN;
        boost.set_targets(&gains);
        let mut block: Vec<f32> = (0..64).map(|i| (i as f32 * 0.37).sin()).collect();
        let before = block.clone();
        boost.apply(&mut block, 2);
        assert_eq!(block, before);
        let mut empty: [f32; 0] = [];
        boost.set_targets(&[2.0; CHANNELS]);
        boost.apply(&mut empty, 2);
        boost.apply(&mut block, 0);
        assert_eq!(block, before, "no frames, nothing divided by");
    }

    #[test]
    fn fading_in_again_starts_the_running_pair_from_silence_at_its_new_volume() {
        let mut w = wired();
        w.params.write(DspParams {
            power: false,
            ..DspParams::default()
        });
        let lane = &mut w.lanes.output;
        for index in 0..4 {
            run_block(lane, index);
        }
        // The port changed under the pair: a quieter volume, from silence.
        lane.set_volume(&[0.5; CHANNELS]);
        lane.fade_in();
        let first = run_block(lane, 4);
        assert_eq!(first[..2], [0.0, 0.0], "from silence");
        for index in 5..7 {
            run_block(lane, index);
        }
        let settled = run_block(lane, 7);
        let dry: Vec<f32> = tone_block(7)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|raw| f32::from_le_bytes(*raw))
            .collect();
        for (wet, dry) in settled.iter().zip(&dry) {
            assert!(
                (wet - 0.5 * dry).abs() < 1e-6,
                "at the new volume once the fade is over, not ramped from the old"
            );
        }
    }

    // ---- per-application routes -----------------------------------------------------------

    #[test]
    fn a_route_runs_its_own_parameters_through_the_lanes_chain() {
        let (mut dsp, mut writer, handover, _) = route(
            RouteParams::Output(busy_output_params(false)),
            ChainSpec::voice(),
        );
        assert_eq!(dsp.direction(), DeviceDirection::Output);
        assert!(
            handover.is_none(),
            "an output route has no voice chain to hand over"
        );
        dsp.set_format(48_000.0, 2);
        assert!(!is_silent(&run_block(&mut dsp, 0)));

        // The engine writes a later preset's parameters on the main loop; the next block runs them
        // — a mute, faded out over the next two blocks.
        assert!(writer.write(RouteParams::Output(busy_output_params(true))));
        let first = run_block(&mut dsp, 1);
        assert!(
            peak(&first[first.len() - 2..]) < peak(&first[..2]).max(1e-3),
            "fading"
        );
        run_block(&mut dsp, 2);
        assert!(is_silent(&run_block(&mut dsp, 3)));
        assert!(
            !writer.write(RouteParams::Input(InputDspParams::default())),
            "the other lane's snapshot is refused"
        );
        assert!(is_silent(&run_block(&mut dsp, 4)), "and changed nothing");
        assert!(writer.write(RouteParams::Output(busy_output_params(false))));
        assert!(!is_silent(&run_block(&mut dsp, 5)));
    }

    /// The music engine inside an output lane or route.
    fn music_engine(dsp: &LaneDsp) -> &DspEngine {
        match dsp {
            LaneDsp::Output(output) => &output.engine,
            LaneDsp::Input(_) => panic!("not an output chain"),
        }
    }

    #[test]
    fn a_lane_that_stood_still_starts_with_an_empty_room() {
        // The lane stops in the middle of a tail (idle on Windows, the graph paused on PipeWire)
        // and starts again later: the rest of that tail must not play under the next sound.
        let now = Instant::now() + Duration::from_secs(10);
        assert!(!room_is_stale(None, now), "nothing played yet");
        assert!(!room_is_stale(Some(now), now));
        assert!(!room_is_stale(Some(now - Duration::from_millis(171)), now));
        assert!(room_is_stale(Some(now - Duration::from_millis(251)), now));

        let after = |stood_still: bool| {
            let mut w = wired();
            w.params.write(DspParams {
                mode_reverb: crossfx_core::ModeReverb::Hall { strength: 100 },
                ..DspParams::default()
            });
            let lane = &mut w.lanes.output;
            lane.refresh();
            lane.set_format(48_000.0, 2);
            for index in 0..100 {
                run_block(lane, index);
            }
            if stood_still && let LaneDsp::Output(dsp) = lane {
                dsp.room_played = Instant::now().checked_sub(Duration::from_secs(1));
                assert!(
                    dsp.room_played.is_some(),
                    "this machine runs for over a second"
                );
                // As the engines wake such a lane.
                lane.fade_in();
            }
            assert!(music_engine(lane).hall().is_engaged());
            let silence = vec![0_u8; 480 * 2 * 4];
            let mut peak = 0.0_f32;
            for block in 0..20 {
                let out = lane.process_bytes(&silence, 2).unwrap();
                // The limiter's look-ahead still hands out the last block's end.
                if block >= 5 {
                    peak = out.iter().fold(peak, |peak, x| peak.max(x.abs()));
                }
            }
            peak
        };
        let kept = after(false);
        assert!(
            kept > 1e-2,
            "a silence while the lane runs keeps the tail: {kept}"
        );
        let dropped = after(true);
        assert!(dropped < 1e-6, "{dropped} of the old tail is left");
    }

    /// A sound cut off after 0.3 s, 50 ms of nothing, and the sound again, as the lane is handed it.
    fn cut_off(frames: usize) -> Vec<u8> {
        (0..frames)
            .map(|n| match n {
                14_403..=16_802 => 0.0,
                _ => 0.3 * (n as f32 * 0.041).cos(),
            })
            .flat_map(|sample: f32| [sample, sample])
            .flat_map(f32::to_le_bytes)
            .collect()
    }

    #[test]
    fn a_cut_off_sound_is_softened_by_crossfxs_sound_with_the_power_on_alone() {
        let sound = cut_off(24_000);
        // Whether the lane plays something else than the chain makes of the sound as it is.
        let softened = |params: DspParams| {
            let mut w = wired();
            w.params.write(params);
            let mut chain = DspEngine::new(48_000.0, MAX_QUANTUM_FRAMES, 2);
            let mut other = false;
            for block in sound.chunks(480 * 8) {
                w.lanes.output.refresh();
                let out = w.lanes.output.process_bytes(block, 2).expect("it fits");
                let mut hard: Vec<f32> = block
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|word| f32::from_le_bytes(*word))
                    .collect();
                chain.apply(&params);
                chain.process(&mut hard, 2);
                other |= out
                    .iter()
                    .zip(&hard)
                    .any(|(a, b)| a.to_bits() != b.to_bits());
            }
            other
        };
        let on = DspParams {
            power: true,
            ..busy_output_params(false)
        };
        assert!(softened(on));
        assert!(!softened(DspParams { power: false, ..on }), "power off");
        assert!(
            !softened(DspParams {
                compat: DspCompat::Windows,
                ..on
            }),
            "the original's sound"
        );
    }

    #[test]
    fn a_fade_in_waits_for_the_sound_in_its_first_block() {
        let play = |silent: usize, power: bool| {
            let mut w = wired();
            w.params.write(DspParams {
                power,
                ..DspParams::default()
            });
            let lane = &mut w.lanes.output;
            lane.refresh();
            lane.begin_pair();
            let block: Vec<u8> = (0..480 * 2)
                .map(|at| if at / 2 < silent { 0.0 } else { 0.5_f32 })
                .flat_map(f32::to_le_bytes)
                .collect();
            let out = lane.process_bytes(&block, 2).expect("it fits");
            out.iter().position(|&sample| sample != 0.0).map(|at| {
                let first = out.get(at..at + 2).map_or(0.0, peak);
                (at / 2 >= silent, first)
            })
        };
        // The limiter's look-ahead holds the sound back by a millisecond of the fade.
        for silent in [0, 1, 400] {
            let (after, first) = play(silent, true).expect("a sound");
            assert!(after && first < 0.02, "{silent}: starts at {first}");
        }
        let (_, first) = play(400, false).expect("a sound");
        assert!(first > 0.1, "as ever with the power off: {first}");
    }

    #[test]
    fn a_lane_that_fades_in_again_softens_no_start() {
        let sound = cut_off(24_000);
        let (cut, next) = sound.split_at(16_803 * 8);
        let play = |before: &[u8]| {
            let mut w = wired();
            w.params.write(DspParams {
                power: true,
                ..DspParams::default()
            });
            let lane = &mut w.lanes.output;
            lane.refresh();
            for block in before.chunks(480 * 8) {
                lane.process_bytes(block, 2).expect("it fits");
            }
            lane.reset();
            lane.fade_in();
            lane.process_bytes(&next[..480 * 8], 2)
                .expect("it fits")
                .to_vec()
        };
        assert_eq!(play(cut), play(&vec![0; cut.len()]));
    }

    /// An output lane with the Slowed + Reverb Hall engaged, a second of tone through it, and then
    /// `silent` blocks (10 ms each) of digital silence, as a track's break hands it over: the Hall
    /// rings through the break. With the last block the lane made of the silence.
    fn lane_ringing_through_a_break(silent: usize) -> (Wired, Vec<f32>) {
        let mut w = wired();
        w.params.write(DspParams {
            mode_reverb: crossfx_core::ModeReverb::Hall { strength: 100 },
            ..DspParams::default()
        });
        let lane = &mut w.lanes.output;
        lane.refresh();
        for index in 0..100 {
            run_block(lane, index);
        }
        let silence = vec![0_u8; 480 * 2 * 4];
        let mut last = Vec::new();
        for _ in 0..silent {
            last = lane.process_bytes(&silence, 2).expect("it fits").to_vec();
        }
        assert!(music_engine(lane).hall().is_engaged());
        (w, last)
    }

    /// The block the sound comes back in: `lead` frames of digital silence, then the tone.
    fn sound_after(lead: usize) -> Vec<u8> {
        (0..480)
            .flat_map(|frame| {
                let sample = if frame < lead {
                    0.0
                } else {
                    0.5 * (std::f32::consts::TAU * 1_000.0 * frame as f32 / 48_000.0).sin()
                };
                [sample, sample]
            })
            .flat_map(f32::to_le_bytes)
            .collect()
    }

    #[test]
    fn the_hall_rings_while_it_has_run_lately_and_not_otherwise() {
        let w = wired();
        assert!(!w.lanes.output.room_keeps_tail(), "the Hall is off");
        assert!(!w.lanes.input.room_keeps_tail(), "the input lane has none");

        let (mut w, _) = lane_ringing_through_a_break(30);
        assert!(w.lanes.output.room_keeps_tail(), "ringing");
        assert!(!w.lanes.input.room_keeps_tail());
        // The lane stood still for over ROOM_KEEPS: the tail is the old one's, and dropped.
        let LaneDsp::Output(dsp) = &mut w.lanes.output else {
            panic!("the output lane's");
        };
        dsp.room_played = Instant::now().checked_sub(Duration::from_secs(1));
        assert!(
            dsp.room_played.is_some(),
            "this machine runs for over a second"
        );
        assert!(!w.lanes.output.room_keeps_tail(), "stood still");

        // The Hall switched off still rings out.
        let (mut w, _) = lane_ringing_through_a_break(30);
        w.params.write(DspParams::default());
        w.lanes.output.refresh();
        assert!(
            w.lanes.output.room_keeps_tail(),
            "a tail ringing out is a tail"
        );
    }

    #[test]
    fn a_fade_in_that_keeps_the_room_leaves_the_halls_tail_as_it_rings_and_fades_the_sound_in() {
        const LEAD: usize = 200;
        // The block after a break of 300 ms, three ways: its sound faded in alone, the whole lane
        // faded in, and no sound at all.
        let after = |way: u8| {
            let (mut w, last) = lane_ringing_through_a_break(30);
            let lane = &mut w.lanes.output;
            match way {
                0 => lane.fade_in_keeping_room(),
                1 => lane.fade_in(),
                _ => {}
            }
            let block = if way == 2 {
                vec![0_u8; 480 * 2 * 4]
            } else {
                sound_after(LEAD)
            };
            let out = lane.process_bytes(&block, 2).expect("it fits").to_vec();
            (out, last)
        };
        let ((kept, last), (whole, _), (ringing, _)) = (after(0), after(1), after(2));
        let tail = peak(&ringing[..2 * LEAD]);
        assert!(tail > 1e-3, "the Hall rings through the break: {tail}");
        assert_eq!(
            kept[..2 * LEAD],
            ringing[..2 * LEAD],
            "the tail goes on as it was until the sound comes"
        );
        assert_eq!(
            peak(&whole[..2 * LEAD]),
            0.0,
            "a fade in of the whole lane zeroes the tail up to the sound"
        );
        // The step from the break's last block into this one is a step of the tail's own: no more
        // than its steepest in the block before.
        let left: Vec<f32> = last.iter().step_by(2).copied().collect();
        let steepest = left.windows(2).fold(0.0_f32, |steepest, pair| {
            steepest.max((pair[1] - pair[0]).abs())
        });
        let joined = (kept[0] - last[last.len() - 2]).abs();
        assert!(
            joined <= 1.5 * steepest,
            "a step of {joined} where the tail's own are {steepest}"
        );
        // The sound rises from nothing: nothing of it in its first frames, all of it at the end.
        let head = &kept[2 * LEAD..2 * LEAD + 8];
        let head_before = &ringing[2 * LEAD..2 * LEAD + 8];
        for (heard, silent) in head.iter().zip(head_before) {
            assert!(
                (heard - silent).abs() < 1e-3,
                "{head:?} against {head_before:?}"
            );
        }
        assert!(
            peak(&kept[kept.len() - 96..]) > 0.5 * peak(&whole[whole.len() - 96..]),
            "and is heard"
        );
    }

    #[test]
    fn the_sound_fades_in_over_thirty_milliseconds_from_its_first_sample_and_not_from_the_blocks() {
        let mut w = wired();
        w.params.write(DspParams {
            power: false,
            ..DspParams::default()
        });
        let lane = &mut w.lanes.output;
        for index in 0..4 {
            run_block(lane, index);
        }
        lane.fade_in_keeping_room();
        let level = |from: usize| -> Vec<u8> {
            (0..480)
                .flat_map(|frame| {
                    let sample = if frame < from { 0.0 } else { 0.5_f32 };
                    [sample, sample]
                })
                .flat_map(f32::to_le_bytes)
                .collect()
        };
        let first = lane
            .process_bytes(&level(100), 2)
            .expect("it fits")
            .to_vec();
        assert!(first[..200].iter().all(|&sample| sample == 0.0));
        // 30 ms at 48 kHz are 1440 frames: the fade starts at the sound, in frame 100.
        for frame in 100..480 {
            let wanted = 0.5 * ((frame - 100) as f32 / 1_440.0);
            for channel in 0..2 {
                let got = first[2 * frame + channel];
                assert!(
                    (got - wanted).abs() < 1e-6,
                    "frame {frame}: {got} for {wanted}"
                );
            }
        }
        let mut last = Vec::new();
        for _ in 0..4 {
            last = lane.process_bytes(&level(0), 2).expect("it fits").to_vec();
        }
        assert!(
            last.iter().all(|&sample| (sample - 0.5).abs() < 1e-6),
            "at its level once the fade is over"
        );
    }

    #[test]
    fn a_fade_in_of_the_whole_lane_ends_a_fade_of_the_sound_alone() {
        let (mut w, _) = lane_ringing_through_a_break(30);
        let lane = &mut w.lanes.output;
        lane.fade_in_keeping_room();
        let LaneDsp::Output(dsp) = &mut *lane else {
            panic!("the output lane's");
        };
        assert!(dsp.dry_fade.pending());
        lane.fade_in();
        let LaneDsp::Output(dsp) = &mut *lane else {
            panic!("the output lane's");
        };
        assert!(!dsp.dry_fade.pending(), "the whole lane fades in instead");
        lane.fade_in_keeping_room();
        lane.begin_pair();
        let LaneDsp::Output(dsp) = &mut *lane else {
            panic!("the output lane's");
        };
        assert!(!dsp.dry_fade.pending(), "and a new pair starts without it");
    }

    #[test]
    fn the_input_lane_fades_in_whole_as_it_always_did() {
        let mut w = wired();
        w.lanes.input.fade_in_keeping_room();
        let LaneDsp::Input(input) = &mut w.lanes.input else {
            panic!("the input lane's");
        };
        assert!(input.tail.fading(), "from silence, the whole of it");
    }

    #[test]
    fn the_tails_end_reaches_the_lanes_hall() {
        let mut w = wired();
        w.params.write(DspParams {
            mode_reverb: crossfx_core::ModeReverb::Hall { strength: 100 },
            ..DspParams::default()
        });
        let lane = &mut w.lanes.output;
        lane.refresh();
        for index in 0..100 {
            run_block(lane, index);
        }
        let LaneDsp::Output(dsp) = lane else {
            panic!("the output lane's");
        };
        dsp.engine
            .handle_event(DspEvent::ReverbTail(crossfx_core::TailEnd::Stopped));
        let silence = vec![0_u8; 480 * 2 * 4];
        let mut last = 0.0_f32;
        for _ in 0..40 {
            let out = lane.process_bytes(&silence, 2).unwrap();
            last = out.iter().fold(0.0, |peak: f32, x| peak.max(x.abs()));
        }
        assert!(last < 1e-6, "{last} is left 0.4 s after the end");
    }

    #[test]
    fn a_route_never_plays_the_hall_and_holds_no_memory_for_it() {
        // Item 3.10, design §4.5 (fix V-4): the Hall sounds only on the output lane. A route built
        // here has no arena, and a snapshot that carried a `Hall` anyway plays bit for bit what
        // `Off` plays.
        let hall = DspParams {
            mode_reverb: crossfx_core::ModeReverb::Hall { strength: 100 },
            ..busy_output_params(false)
        };
        let (mut with_hall, _, _, _) = route(RouteParams::Output(hall), ChainSpec::voice());
        let (mut off, _, _, _) = route(
            RouteParams::Output(busy_output_params(false)),
            ChainSpec::voice(),
        );
        assert!(!music_engine(&with_hall).hall().has_arena());
        with_hall.set_format(48_000.0, 2);
        off.set_format(48_000.0, 2);
        for block in 0..100 {
            let a = run_block(&mut with_hall, block);
            let b = run_block(&mut off, block);
            assert!(
                a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()),
                "block {block} differs"
            );
            assert!(!music_engine(&with_hall).hall().is_active());
        }

        // The lane's own chain has the arena, and engages.
        let mut w = wired();
        assert!(music_engine(&w.lanes.output).hall().has_arena());
        w.params.write(hall);
        run_block(&mut w.lanes.output, 0);
        assert!(music_engine(&w.lanes.output).hall().is_engaged());
    }

    #[test]
    fn an_input_route_runs_the_chain_its_preset_names_and_takes_a_new_one_over_its_own_handover() {
        let (mut dsp, mut writer, handover, _) = route(
            RouteParams::Input(InputDspParams::default()),
            ChainSpec::podcast(),
        );
        assert_eq!(dsp.direction(), DeviceDirection::Input);
        let handover = handover.expect("an input route hands its chain over");
        assert_eq!(
            dsp.as_input_mut().expect("the voice chain").engine().spec(),
            ChainSpec::podcast()
        );
        assert!(!writer.write(RouteParams::Output(DspParams::default())));
        assert!(writer.write(RouteParams::Input(InputDspParams::default())));

        // Running on the audio thread, the route adopts a chain built on the main loop, and sends
        // the one it displaces back to be dropped there.
        dsp.set_format(48_000.0, 2);
        handover
            .replacement
            .try_send(voice_engine(ChainSpec::broadcast()))
            .expect("room for one replacement");
        run_block(&mut dsp, 0);
        assert_eq!(
            dsp.as_input_mut().expect("the voice chain").engine().spec(),
            ChainSpec::broadcast()
        );
        assert!(
            handover.retired.try_recv().is_ok(),
            "the podcast chain came back"
        );
    }

    /// The largest difference between two blocks, sample by sample.
    pub(crate) fn largest_difference(a: &[f32], b: &[f32]) -> f32 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_route_forgets_its_history_through_the_queue_it_hands_back() {
        // Two routes of one preset fed the same programme for a while, and a third built only
        // now. The reset reaches the chain of the route it was sent to, on its next block, and
        // leaves it where the new one starts; the other route remembers.
        let build = || {
            route(
                RouteParams::Output(busy_output_params(false)),
                ChainSpec::voice(),
            )
        };
        let (mut reset, _, _, events) = build();
        let (mut kept, _, _, _kept_events) = build();
        let (mut fresh, _, _, _fresh_events) = build();
        for dsp in [&mut reset, &mut kept, &mut fresh] {
            dsp.set_format(48_000.0, 2);
        }
        for index in 0..40 {
            run_block(&mut reset, index);
            run_block(&mut kept, index);
        }

        events
            .try_send(DspEvent::ResetFilterState)
            .expect("room for the reset");
        let after_reset = run_block(&mut reset, 40);
        assert!(events.is_empty(), "taken on the block");
        let remembered = run_block(&mut kept, 40);
        let from_fresh = run_block(&mut fresh, 40);
        assert!(
            largest_difference(&remembered, &from_fresh) > 1e-3,
            "the history is there to be cleared: {}",
            largest_difference(&remembered, &from_fresh)
        );
        assert!(
            largest_difference(&after_reset, &from_fresh) < 1e-6,
            "{}",
            largest_difference(&after_reset, &from_fresh)
        );
    }

    #[test]
    fn an_input_routes_voice_chain_forgets_its_history_through_its_queue_too() {
        let build = || {
            route(
                RouteParams::Input(InputDspParams::default()),
                ChainSpec::voice(),
            )
        };
        let (mut reset, _, _, events) = build();
        let (mut kept, _, _, _kept_events) = build();
        let (mut fresh, _, _, _fresh_events) = build();
        for dsp in [&mut reset, &mut kept, &mut fresh] {
            dsp.set_format(48_000.0, 2);
        }
        for index in 0..40 {
            run_block(&mut reset, index);
            run_block(&mut kept, index);
        }
        events
            .try_send(DspEvent::ResetFilterState)
            .expect("room for the reset");
        let after_reset = run_block(&mut reset, 40);
        assert!(events.is_empty(), "taken on the block");
        let remembered = run_block(&mut kept, 40);
        let from_fresh = run_block(&mut fresh, 40);
        assert!(
            largest_difference(&remembered, &from_fresh) > 1e-3,
            "the history is there to be cleared: {}",
            largest_difference(&remembered, &from_fresh)
        );
        assert!(
            largest_difference(&after_reset, &from_fresh) < 1e-6,
            "{}",
            largest_difference(&after_reset, &from_fresh)
        );
    }

    #[test]
    fn a_routes_queue_holds_one_reset_and_a_second_changes_nothing() {
        let (mut dsp, _, _, events) = route(
            RouteParams::Output(DspParams::default()),
            ChainSpec::voice(),
        );
        assert_eq!(events.capacity(), Some(ROUTE_EVENT_QUEUE_LEN));
        events
            .try_send(DspEvent::ResetFilterState)
            .expect("room for one");
        assert!(
            events.try_send(DspEvent::ResetFilterState).is_err(),
            "full: the one waiting does the same"
        );
        dsp.drain_events();
        assert!(events.is_empty());
    }

    #[test]
    fn a_routes_paths_are_its_own_and_touch_no_lanes() {
        // Two routes of one lane, and the lane itself: a snapshot written to one route reaches
        // that route alone.
        let mut w = wired();
        let (mut first, mut first_writer, _, _) = route(
            RouteParams::Output(busy_output_params(false)),
            ChainSpec::voice(),
        );
        let (mut second, _, _, _) = route(
            RouteParams::Output(busy_output_params(false)),
            ChainSpec::voice(),
        );
        first.set_format(48_000.0, 2);
        second.set_format(48_000.0, 2);
        first_writer.write(RouteParams::Output(busy_output_params(true)));
        assert!(is_silent(&run_block(&mut first, 0)));
        assert!(!is_silent(&run_block(&mut second, 0)));
        assert!(!is_silent(&run_block(&mut w.lanes.output, 0)));
    }

    /// The Windows microphone lane's echo canceller stands in front of the voice chain: given the
    /// far end before each block, it takes the far end's echo out of the microphone before the
    /// boost and the chain see it (switched off here, so that the output is what it left), adds its latency to the lane's while it is installed, and goes
    /// with [`InputDsp::install_echo`]`(None)`.
    #[cfg(windows)]
    #[test]
    fn the_echo_canceller_takes_the_far_end_out_in_front_of_the_voice_chain() {
        use crossfx_aec::{AecConfig, EchoCanceller};

        const FRAMES: usize = 480;
        const BLOCKS: usize = 600;
        // A deterministic noise under a voice's band, low-passed twice at about 3 kHz.
        let mut state = (0.0_f32, 0.0_f32);
        let far: Vec<f32> = (0..BLOCKS * FRAMES)
            .map(|n| {
                let mut n = (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                n ^= n >> 31;
                n = n.wrapping_mul(0xBF58_476D_1CE4_E5B9);
                n ^= n >> 29;
                let x = (n >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
                state.0 += 0.33 * (x - state.0);
                state.1 += 0.33 * (state.0 - state.1);
                state.1
            })
            .collect();
        let far_block = |index: usize| -> Vec<f32> {
            far.get(index * FRAMES..(index + 1) * FRAMES)
                .map(<[f32]>::to_vec)
                .unwrap_or_default()
        };
        // The echo: the far end one block late, 20 dB down, in both microphone channels.
        let mic_block = |index: usize| -> Vec<u8> {
            let far = index.checked_sub(1).map(far_block);
            (0..FRAMES)
                .flat_map(|frame| {
                    let echo = far.as_ref().map_or(0.0, |far| far[frame] * 0.1);
                    [echo, echo]
                })
                .flat_map(f32::to_le_bytes)
                .collect()
        };
        let run = |canceller: bool| -> (f64, usize) {
            // The chain switched off, so that what comes out is what the canceller left: the gate
            // and the compressor would otherwise move the residual's level themselves.
            let mut w = wired();
            w.input_params.write(InputDspParams {
                power: false,
                ..InputDspParams::default()
            });
            let dsp = &mut w.lanes.input;
            let before = dsp.latency_frames();
            let input = dsp.as_input_mut().expect("the input lane");
            if canceller {
                let aec = EchoCanceller::new(AecConfig::new(48_000, 2, 1)).expect("a canceller");
                let presence =
                    crate::wasapi::presence::Presence::new(48_000, 2, 48_000, 1, 910, 10);
                assert!(
                    input
                        .install_echo(Some(Box::new(Echo {
                            canceller: aec,
                            microphone: "mic".to_owned(),
                            far: "speakers".to_owned(),
                            formats: [(48_000, 2), (48_000, 1)],
                            presence,
                        })))
                        .is_none()
                );
            }
            let added = dsp.latency_frames() - before;
            let mut energy = 0.0;
            for index in 0..BLOCKS {
                dsp.refresh();
                if let Some(input) = dsp.as_input_mut() {
                    input.analyze_far_end(&far_block(index));
                }
                let out = dsp
                    .process_bytes(&mic_block(index), 2)
                    .expect("a block that fits");
                if index >= BLOCKS - 200 {
                    energy += out
                        .iter()
                        .map(|&x| f64::from(x) * f64::from(x))
                        .sum::<f64>();
                }
            }
            if canceller {
                let input = dsp.as_input_mut().expect("the input lane");
                assert!(input.echo().is_some());
                assert!(
                    input.install_echo(None).is_some(),
                    "the canceller comes back out"
                );
                assert_eq!(dsp.latency_frames(), before, "and its latency with it");
            }
            (energy, added)
        };
        let (without, none) = run(false);
        let (with, added) = run(true);
        assert_eq!(none, 0);
        assert_eq!(added, 910, "AEC3's 19 ms at 48 kHz");
        let removed = 10.0 * (without / with.max(1e-30)).log10();
        println!("the lane with the canceller: {removed:.1} dB less after the chain");
        assert!(removed >= 20.0, "{removed:.1} dB");
    }

    /// Q2 (b): from a canceller's start, until its presence test has found the echo gone or
    /// absent, the voice chain runs the preset's makeup gain held down by the policy's size; with
    /// no canceller the preset's own gain, at once.
    #[cfg(windows)]
    #[test]
    fn a_canceller_not_yet_sure_of_the_echo_holds_the_makeup_gain_down() {
        use crossfx_aec::{AecConfig, EchoCanceller};
        use crossfx_core::messages::ECHO_GAIN_POLICY;

        let mut w = wired();
        w.input_params.write(InputDspParams {
            makeup_db: 12.0,
            ..InputDspParams::default()
        });
        let dsp = &mut w.lanes.input;
        let makeup = |dsp: &mut LaneDsp| {
            dsp.refresh();
            dsp.as_input_mut()
                .map(|input| input.engine().params().makeup_db)
        };
        assert_eq!(makeup(dsp), Some(12.0));
        let input = dsp.as_input_mut().expect("the input lane");
        let aec = EchoCanceller::new(AecConfig::new(48_000, 2, 1)).expect("a canceller");
        drop(input.install_echo(Some(Box::new(Echo {
            canceller: aec,
            microphone: "mic".to_owned(),
            far: "speakers".to_owned(),
            formats: [(48_000, 2), (48_000, 1)],
            presence: crate::wasapi::presence::Presence::new(48_000, 2, 48_000, 1, 910, 10),
        }))));
        assert_eq!(
            makeup(dsp),
            Some(ECHO_GAIN_POLICY.capped_makeup_db(12.0)),
            "held down"
        );
        let findings = dsp
            .as_input_mut()
            .and_then(InputDsp::echo_findings)
            .expect("the canceller's findings");
        assert!(findings.2, "and said so");
        assert_eq!(findings.1.judged, 0);
        drop(
            dsp.as_input_mut()
                .and_then(|input| input.install_echo(None)),
        );
        assert_eq!(makeup(dsp), Some(12.0), "the preset's own without it");
    }

    #[test]
    fn clipping_is_counted_on_what_the_microphone_gave_and_not_on_what_the_volume_made_of_it() {
        let mut w = wired();
        let dsp = &mut w.lanes.input;
        dsp.set_volume(&[4.0; CHANNELS]);
        for index in 0..20 {
            run_block(dsp, index);
        }
        let meters = dsp.meters();
        assert!(meters.capture_peak > 1.0, "{}", meters.capture_peak);
        assert_eq!(meters.capture_clipped, 0);

        dsp.set_volume(&[0.25; CHANNELS]);
        dsp.refresh();
        dsp.process_bytes(&full_scale_block(0), 2);
        assert!(dsp.meters().capture_clipped > 0);
    }

    /// cal-3, cal-8: with a canceller in front, the clipped samples are still the microphone's, and
    /// the meters carry what the computer plays, until it stops or the canceller goes.
    #[cfg(windows)]
    #[test]
    fn the_meters_carry_the_far_end_and_the_clipping_in_front_of_the_canceller() {
        use crossfx_aec::{AecConfig, EchoCanceller};

        let mut w = wired();
        let dsp = &mut w.lanes.input;
        let input = dsp.as_input_mut().expect("the input lane");
        let aec = EchoCanceller::new(AecConfig::new(48_000, 2, 1)).expect("a canceller");
        drop(input.install_echo(Some(Box::new(Echo {
            canceller: aec,
            microphone: "mic".to_owned(),
            far: "speakers".to_owned(),
            formats: [(48_000, 2), (48_000, 1)],
            presence: crate::wasapi::presence::Presence::new(48_000, 2, 48_000, 1, 910, 10),
        }))));
        let block: Vec<u8> = [1.0_f32; 960]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let mut far_end = |far: Option<f32>, blocks: usize| {
            for _ in 0..blocks {
                if let (Some(level), Some(input)) = (far, dsp.as_input_mut()) {
                    input.analyze_far_end(&[-level; 480]);
                }
                dsp.refresh();
                dsp.process_bytes(&block, 2);
            }
            dsp.meters()
        };
        let first = far_end(Some(0.2), 1);
        assert_eq!(first.far_end_peak, 0.2);
        assert_eq!(first.capture_clipped, 960);
        assert!(far_end(Some(0.0), 10).far_end_peak < 0.05, "it stopped");
        assert_eq!(far_end(Some(0.2), 1).far_end_peak, 0.2);
        assert_eq!(far_end(None, 200).far_end_peak, 0.0, "nothing arrives");
        far_end(Some(0.2), 1);
        drop(
            dsp.as_input_mut()
                .and_then(|input| input.install_echo(None)),
        );
        assert_eq!(dsp.meters().far_end_peak, 0.0);
    }

    /// The rumble the wizard reads behind the canceller has lost most of its lower half to AEC3's
    /// high-pass, and the meters say so, for the lower limit: from the next phase, once the
    /// canceller has stood in front of most of it.
    #[cfg(windows)]
    #[test]
    fn the_meters_say_when_the_rumble_was_heard_behind_the_canceller() {
        use crossfx_aec::{AecConfig, EchoCanceller};

        let mut w = wired();
        let dsp = &mut w.lanes.input;
        let block: Vec<u8> = [0.01_f32; 960]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let phase = |dsp: &mut LaneDsp, blocks: usize| {
            dsp.as_input_mut()
                .expect("the input lane")
                .engine
                .reset_capture_stats();
            for _ in 0..blocks {
                dsp.refresh();
                dsp.process_bytes(&block, 2);
            }
            dsp.meters().capture_low_cancelled
        };
        assert!(!phase(dsp, 10), "no canceller");
        let aec = EchoCanceller::new(AecConfig::new(48_000, 2, 1)).expect("a canceller");
        drop(
            dsp.as_input_mut()
                .expect("the input lane")
                .install_echo(Some(Box::new(Echo {
                    canceller: aec,
                    microphone: "mic".to_owned(),
                    far: "speakers".to_owned(),
                    formats: [(48_000, 2), (48_000, 1)],
                    presence: crate::wasapi::presence::Presence::new(48_000, 2, 48_000, 1, 910, 10),
                }))),
        );
        assert!(phase(dsp, 10), "behind the canceller");
        drop(
            dsp.as_input_mut()
                .and_then(|input| input.install_echo(None)),
        );
        assert!(!phase(dsp, 10), "the canceller gone");
    }

    /// A zero-filled block of 480 stereo frames, little-endian f32, for tests that only listen to
    /// the probe.
    fn silence_block() -> Vec<u8> {
        vec![0_u8; 480 * 2 * size_of::<f32>()]
    }

    #[test]
    fn the_delays_are_normalised_reported_with_their_latency_and_designed_for_the_rate() {
        let mut wired = wired();
        let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
        wired.calibration.set_layout(&layout);
        let mut entry = OutputCalibration::new("card", "");
        entry.timing_on = true;
        entry.delays_ms.insert("FL".to_owned(), 3.0);
        entry.delays_ms.insert("FR".to_owned(), 1.0);
        entry.room_on = true;
        entry.room_cuts.push("PK 63 -6.0 4.0".to_owned());
        wired.calibration.set_table(vec![entry]);
        wired.calibration.set_place(Some(("card", "")));
        wired.calibration.set_rate(48_000.0);
        let handed = *wired.calibration.handed();
        let delays = handed.delays.expect("normalised frames by position");
        // 3 ms = 144 frames, 1 ms = 48: the earliest channel's 48 frames are subtracted.
        assert_eq!(delays[Position::FrontLeft.index()], 96);
        assert_eq!(delays[Position::FrontRight.index()], 0);
        assert!(
            handed.room.is_some(),
            "the room cuts come designed for the lane's rate"
        );
        let playing = wired.calibration.playing();
        assert!(playing.timing, "the delay lines delay a channel");
        assert!(playing.room, "the room stage lowers a cut");
        assert!(!playing.speakers);
        assert!(
            (playing.added_latency_ms - 2.0).abs() < 1e-4,
            "{}",
            playing.added_latency_ms
        );

        // The lane takes them: a new pair lands the delay and the room cuts at once.
        wired.lanes.output.set_layout(&layout);
        wired.lanes.output.begin_pair();
        let _ = run_block(&mut wired.lanes.output, 0);
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!();
        };
        assert_eq!(dsp.speakers.delays(), &[96, 0]);
        assert!(dsp.room.is_active());
        // A rate change designs again on the control side.
        wired.calibration.set_rate(96_000.0);
        let handed = *wired.calibration.handed();
        assert_eq!(
            handed.delays.expect("still designed")[Position::FrontLeft.index()],
            192
        );
    }

    /// An entry with the hearing check's gains, most of them for the left ear, and a full-range
    /// response.
    fn with_sides(device: &str) -> OutputCalibration {
        let mut entry = OutputCalibration::new(device, "");
        entry.hearing_on = true;
        entry.hearing_left_db = vec![0.0, 0.0, 1.0, 2.0, 4.0, 6.0, 5.0];
        entry.response_on = true;
        entry.response_right = vec!["PK 1000 -4 1".to_owned()];
        entry
    }

    #[test]
    fn the_hearing_check_and_the_response_come_designed_and_play_on_their_sides() {
        let mut wired = wired();
        let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
        wired.calibration.set_layout(&layout);
        wired.lanes.output.set_layout(&layout);
        wired.calibration.set_table(vec![with_sides("card")]);
        wired.calibration.set_place(Some(("card", "")));
        let playing = wired.calibration.playing();
        assert!(!playing.hearing && !playing.response, "no rate yet");
        wired.calibration.set_rate(48_000.0);
        let playing = wired.calibration.playing();
        assert!(playing.hearing && playing.response);
        assert!(!playing.profile && !playing.speakers && !playing.room);

        wired.lanes.output.begin_pair();
        run_block(&mut wired.lanes.output, 0);
        fn stages(wired: &mut Wired) -> (&mut SideEq, &mut SideEq) {
            let Some(dsp) = wired.lanes.output.as_output_mut() else {
                unreachable!();
            };
            (&mut dsp.hearing, &mut dsp.response)
        }
        let (hearing, response) = stages(&mut wired);
        assert!(hearing.runs() && response.runs());
        // "Hold to compare" on the hearing check's page rests its gains and nothing else.
        let compare = Compare {
            hearing: true,
            ..Compare::default()
        };
        wired
            .calibration
            .set_preview(Some((with_sides("card"), compare)));
        run_block(&mut wired.lanes.output, 1);
        let (hearing, response) = stages(&mut wired);
        assert!(!hearing.runs() && response.runs());
        wired.calibration.set_preview(None);
        run_block(&mut wired.lanes.output, 2);
        assert!(stages(&mut wired).0.runs());

        // The power rests what is the person's; what is the room's stays.
        wired.params.write(DspParams {
            power: false,
            ..DspParams::default()
        });
        run_block(&mut wired.lanes.output, 3);
        let (hearing, response) = stages(&mut wired);
        assert!(!hearing.runs() && response.runs());
        // The original's sound plays neither.
        wired.params.write(DspParams {
            compat: DspCompat::Windows,
            ..DspParams::default()
        });
        run_block(&mut wired.lanes.output, 4);
        let (hearing, response) = stages(&mut wired);
        assert!(!hearing.runs() && !response.runs());

        // A mono device has no sides.
        let mono = crate::devices::ChannelMap::parse("MONO").expect("a layout");
        wired.calibration.set_layout(&mono);
        let playing = wired.calibration.playing();
        assert!(!playing.hearing && !playing.response);
    }

    /// An entry tuned by ear: the tonal balance cuts 1 kHz by 9 dB, on top of a profile.
    fn tuned(device: &str) -> OutputCalibration {
        let mut entry = with_profile(device);
        entry.tone_on = true;
        entry.tone_filters = vec!["PK 1000 -9 1".to_owned()];
        entry
    }

    #[test]
    fn the_lane_plays_an_entrys_tuning_and_compare_the_power_and_the_original_rest_it() {
        let (mut with, mut without) = (wired(), wired());
        for (wired, entry) in [
            (&mut with, tuned("card")),
            (&mut without, with_profile("card")),
        ] {
            wired.calibration.set_table(vec![entry]);
            wired.calibration.set_place(Some(("card", "")));
            wired.calibration.set_rate(48_000.0);
        }
        assert!(with.calibration.playing().tuning);
        assert!(!without.calibration.playing().tuning);
        fn runs(wired: &mut Wired) -> (bool, bool) {
            let Some(dsp) = wired.lanes.output.as_output_mut() else {
                unreachable!();
            };
            (dsp.engine.correction().runs(), dsp.engine.tuning().runs())
        }
        // What the tuning does to the tone, once every crossfade is over.
        let mut index = 0;
        let mut apart = |with: &mut Wired, without: &mut Wired| {
            let mut peaks = [0.0_f32; 2];
            for _ in 0..100 {
                peaks = [&mut *with, &mut *without]
                    .map(|wired| peak(&run_block(&mut wired.lanes.output, index)));
                index += 1;
            }
            20.0 * (peaks[0] / peaks[1]).log10()
        };
        let db = apart(&mut with, &mut without);
        assert!((db + 9.0).abs() < 0.3, "{db}");
        assert_eq!(runs(&mut with), (true, true));
        assert_eq!(runs(&mut without), (true, false));

        // "Hold to compare" of the tuning rests it and nothing else.
        let compare = Compare {
            tuning: true,
            ..Compare::default()
        };
        with.calibration.set_preview(Some((tuned("card"), compare)));
        apart(&mut with, &mut without);
        assert_eq!(runs(&mut with), (true, false));
        // A preview's preamp is what the tuning plays at.
        let mut previewed = tuned("card");
        previewed.tuning_preamp_db = -6.0;
        with.calibration
            .set_preview(Some((previewed, Compare::default())));
        let db = apart(&mut with, &mut without);
        assert!((db + 15.0).abs() < 0.3, "{db}");
        with.calibration.set_preview(None);

        for wired in [&mut with, &mut without] {
            wired.params.write(DspParams {
                power: false,
                ..DspParams::default()
            });
        }
        apart(&mut with, &mut without);
        assert_eq!(runs(&mut with), (false, false));
        for wired in [&mut with, &mut without] {
            wired.params.write(DspParams {
                compat: DspCompat::Windows,
                ..DspParams::default()
            });
        }
        // The level each had gives way at 3 dB a second.
        for _ in 0..4 {
            apart(&mut with, &mut without);
        }
        let db = apart(&mut with, &mut without);
        assert!(db.abs() < 1e-3, "the original's sound plays none: {db}");
        assert_eq!(runs(&mut with), (false, false));
    }

    /// How loud a preview says its tuning is reaches the stage, which rests at it, and goes with the
    /// preview: an entry of the table states nothing, whatever stands in it.
    #[test]
    fn a_previews_loudness_reaches_the_stage_and_goes_with_it() {
        let (mut with, mut without) = (wired(), wired());
        let mut stating = tuned("card");
        stating.tuning_loudness_db = Some(-12.0);
        for (wired, entry) in [
            (&mut with, stating.clone()),
            (&mut without, with_profile("card")),
        ] {
            wired.calibration.set_table(vec![entry]);
            wired.calibration.set_place(Some(("card", "")));
            wired.calibration.set_rate(48_000.0);
        }
        let stated = |wired: &Wired| wired.calibration.handed().spec.tuning_loudness_db;
        assert_eq!(stated(&with), None);
        let compare = Compare {
            tuning: true,
            ..Compare::default()
        };
        with.calibration.set_preview(Some((stating, compare)));
        assert_eq!(stated(&with), Some(-12.0));
        let mut peaks = [0.0_f32; 2];
        for index in 0..100 {
            peaks = [&mut with, &mut without]
                .map(|wired| peak(&run_block(&mut wired.lanes.output, index)));
        }
        let db = 20.0 * (peaks[0] / peaks[1]).log10();
        assert!((db + 12.0).abs() < 0.3, "{db}");
        with.calibration.set_preview(None);
        assert_eq!(stated(&with), None);
        assert!(with.calibration.playing().tuning);
    }

    #[test]
    fn without_a_tuning_the_lane_plays_to_the_bit_what_it_played() {
        let mut off = tuned("card");
        off.tone_on = false;
        off.sweep_filters = vec!["PK 1000 -9 1".to_owned()];
        let mut flat = with_profile("card");
        flat.tone_on = true;
        flat.tone_filters = vec!["PK 1000 0 1".to_owned()];
        let compare = Compare {
            tuning: true,
            ..Compare::default()
        };
        for entry in [off, flat] {
            let (mut ours, mut theirs) = (wired(), wired());
            for (wired, entry) in [
                (&mut ours, entry.clone()),
                (&mut theirs, with_profile("card")),
            ] {
                wired.calibration.set_table(vec![entry]);
                wired.calibration.set_place(Some(("card", "")));
                wired.calibration.set_rate(48_000.0);
            }
            assert!(!ours.calibration.playing().tuning);
            for index in 0..100 {
                // Held to compare for a while, both of them.
                if index == 30 || index == 60 {
                    for (wired, entry) in
                        [(&mut ours, &entry), (&mut theirs, &with_profile("card"))]
                    {
                        let preview = (index == 30).then(|| (entry.clone(), compare));
                        wired.calibration.set_preview(preview);
                    }
                }
                assert_eq!(
                    run_block(&mut ours.lanes.output, index),
                    run_block(&mut theirs.lanes.output, index),
                    "block {index}"
                );
            }
        }
    }

    #[test]
    fn a_sweep_is_quiet_whatever_is_asked_and_heard_through_the_tuning() {
        use crossfx_core::calibration::SweepSound;
        let step = SweepSound::step(1_000.0);
        let narrow = SweepSound {
            low: step - 2,
            high: step + 2,
            falls: false,
            noise: false,
            round: true,
        };
        // The loudest of each side over three seconds of silence, and the phase it ends in.
        let loudest = |entry: Option<OutputCalibration>, compare, sweep, rate: f32| {
            let mut wired = wired();
            wired.lanes.output.set_format(rate, 2);
            let preview = entry.clone().map(|entry| (entry, compare));
            wired.calibration.set_table(entry.into_iter().collect());
            wired.calibration.set_place(Some(("card", "")));
            wired.calibration.set_rate(f64::from(rate));
            wired.calibration.set_preview(preview);
            wired.params.write(DspParams {
                balance: 0.6,
                ..DspParams::default()
            });
            let Some(dsp) = wired.lanes.output.as_output_mut() else {
                unreachable!();
            };
            dsp.ask_probe(ProbeArm {
                generation: 1,
                sound: ProbeSound::Sweep(sweep),
                listening: Listening::Speakers,
                step: 255,
                asked: Instant::now(),
                measure: false,
            });
            let mut peak = [0.0_f32; 2];
            for _ in 0..300 {
                wired.lanes.output.refresh();
                let block = wired
                    .lanes
                    .output
                    .process_bytes(&silence_block(), 2)
                    .expect("a block");
                for frame in block.as_chunks::<2>().0 {
                    for (peak, sample) in peak.iter_mut().zip(frame) {
                        *peak = peak.max(sample.abs());
                    }
                }
            }
            (peak, probe_report(&wired).phase)
        };
        let ceiling = 10_f32.powf(-42.0 / 20.0) * std::f32::consts::SQRT_2;
        let mut entry = OutputCalibration::new("card", "");
        entry.tone_on = true;
        for (filter, compared, there) in [
            (None, false, -6.0),
            (Some("PK 1000 -9 1"), false, -15.0),
            (Some("PK 1000 -9 1"), true, -6.0),
            (Some("PK 1000 3 1"), false, -3.0),
            (Some("PK 1000 12 1"), false, 0.0),
        ] {
            entry.tone_filters = filter.into_iter().map(str::to_owned).collect();
            let compare = Compare {
                tuning: compared,
                ..Compare::default()
            };
            let ([left, right], phase) = loudest(Some(entry.clone()), compare, narrow, 48_000.0);
            assert_eq!(phase, ProbePhase::Playing);
            assert_eq!(left, right, "without Balance");
            assert!(left <= ceiling * 1.0001, "{left}");
            let db = 20.0 * (left / ceiling).log10();
            assert!((db - there).abs() < 0.3, "{filter:?} {compared}: {db}");
        }
        // Up to 16 kHz: more than a 32 kHz stream carries.
        let wide = SweepSound {
            high: SweepSound::step(16_000.0),
            ..narrow
        };
        let got = loudest(None, Compare::default(), wide, 32_000.0);
        assert_eq!(got, ([0.0; 2], ProbePhase::Dropped));
    }

    #[test]
    fn an_empty_calibration_changes_no_sample() {
        let mut plain = wired();
        let mut empty = wired();
        let mut entry = OutputCalibration::new("card", "");
        entry.hearing_on = true;
        entry.hearing_left_db = vec![0.0; 7];
        entry.response_on = true;
        empty.calibration.set_table(vec![entry]);
        empty.calibration.set_place(Some(("card", "")));
        empty.calibration.set_rate(48_000.0);
        for index in 0..50 {
            let (ours, theirs) = (
                run_block(&mut empty.lanes.output, index),
                run_block(&mut plain.lanes.output, index),
            );
            assert_eq!(ours, theirs, "block {index}");
        }
    }

    #[test]
    fn a_tone_is_quiet_whatever_is_asked_and_does_not_pass_through_the_hearing_check() {
        use crossfx_core::calibration::Ear;
        let loudest = |entry: Option<OutputCalibration>, sound, listening, step| {
            let mut wired = wired();
            let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
            wired.calibration.set_layout(&layout);
            wired.lanes.output.set_layout(&layout);
            wired.calibration.set_table(entry.into_iter().collect());
            wired.calibration.set_place(Some(("card", "")));
            wired.calibration.set_rate(48_000.0);
            wired.params.write(DspParams {
                balance: 0.6,
                ..DspParams::default()
            });
            let Some(dsp) = wired.lanes.output.as_output_mut() else {
                unreachable!();
            };
            dsp.ask_probe(ProbeArm {
                generation: 1,
                sound,
                listening,
                step,
                asked: Instant::now(),
                measure: false,
            });
            let mut peak = [0.0_f32; 2];
            for _ in 0..300 {
                wired.lanes.output.refresh();
                let block = wired
                    .lanes
                    .output
                    .process_bytes(&silence_block(), 2)
                    .expect("a block");
                for frame in block.as_chunks::<2>().0 {
                    for (peak, sample) in peak.iter_mut().zip(frame) {
                        *peak = peak.max(sample.abs());
                    }
                }
            }
            (peak, probe_report(&wired).phase)
        };
        let tone = |ear, down| ProbeSound::Tone { ear, hz: 4, down };
        let ceiling = 10_f32.powf(-42.0 / 20.0) * std::f32::consts::SQRT_2;
        let ([left, right], phase) = loudest(None, tone(Ear::Both, 0), Listening::Speakers, 255);
        assert_eq!(phase, ProbePhase::Ended);
        assert!(left <= ceiling * 1.0001 && left > ceiling * 0.99, "{left}");
        assert_eq!(left, right, "without Balance");
        // The check's own gains are not heard in the check.
        let mut entry = with_sides("card");
        entry.response_on = false;
        let (heard, _) = loudest(Some(entry), tone(Ear::Left, 10), Listening::Headphones, 0);
        assert!(
            (heard[0] / left - 10_f32.powf(-0.5)).abs() < 1e-4,
            "{heard:?}"
        );
        assert_eq!(heard[1], 0.0);
        // A swap of the sides is heard, as it is in music.
        let (heard, _) = loudest(
            Some(calibrated("card", "", true)),
            tone(Ear::Left, 10),
            Listening::Headphones,
            0,
        );
        assert!(heard[0] < 1e-9 && heard[1] > 0.0, "{heard:?}");
        // Silence is played like any other; what there is none of is dropped.
        let (heard, phase) = loudest(None, tone(Ear::Both, 255), Listening::Headphones, 0);
        assert_eq!((heard, phase), ([0.0; 2], ProbePhase::Ended));
        for sound in [
            tone(Ear::Both, 100),
            ProbeSound::Measure(MeasureKind::Sub),
            ProbeSound::Measure(MeasureKind::Full {
                channels: [Some(Position::FrontLeft), None],
            }),
        ] {
            let (heard, phase) = loudest(None, sound, Listening::Speakers, 0);
            assert_eq!((heard, phase), ([0.0; 2], ProbePhase::Dropped), "{sound:?}");
        }
    }

    #[test]
    fn the_new_measurements_play_in_5_1_past_what_is_saved_and_stop_at_once() {
        let full = MeasureKind::Full {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight)],
        };
        let play = |kind: MeasureKind, calibrated: bool, stop_after: usize| {
            let mut wired = wired();
            let layout = crate::devices::ChannelMap::parse("FL,FR,FC,LFE,RL,RR").expect("5.1");
            wired.calibration.set_layout(&layout);
            wired.lanes.output.set_format(48_000.0, 6);
            wired.lanes.output.set_layout(&layout);
            if calibrated {
                let mut entry = OutputCalibration::new("card", "");
                entry.speakers_on = true;
                entry.invert.push("LFE".to_owned());
                entry.levels_db.insert("LFE".to_owned(), -9.0);
                entry.timing_on = true;
                entry.delays_ms.insert("FL".to_owned(), 7.0);
                entry.response_on = true;
                entry.response_left = vec!["PK 2000 -6 1".to_owned()];
                wired.calibration.set_table(vec![entry]);
            }
            wired.calibration.set_place(Some(("card", "")));
            wired.calibration.set_rate(48_000.0);
            wired.lanes.output.begin_pair();
            wired.lanes.output.set_volume(&[1.0; CHANNELS]);
            let silence = vec![0_u8; 480 * 6 * 4];
            let mut heard = Vec::new();
            for block in 0..1_000 {
                let Some(dsp) = wired.lanes.output.as_output_mut() else {
                    unreachable!();
                };
                if block == 5 {
                    dsp.ask_probe(ProbeArm {
                        generation: 1,
                        sound: ProbeSound::Measure(kind),
                        listening: Listening::Speakers,
                        step: 0,
                        asked: Instant::now(),
                        measure: true,
                    });
                }
                if block == stop_after {
                    dsp.stop_probe();
                }
                wired.lanes.output.refresh();
                let played = wired.lanes.output.process_bytes(&silence, 6);
                heard.extend_from_slice(played.expect("a block"));
            }
            (heard, probe_report(&wired).phase)
        };
        for (kind, channels) in [(MeasureKind::Sub, &[0, 1, 3][..]), (full, &[0, 1])] {
            let (plain, phase) = play(kind, false, usize::MAX);
            assert_eq!(phase, ProbePhase::Ended);
            for channel in 0..6 {
                let plays = (plain.as_chunks::<6>().0.iter()).any(|frame| frame[channel] != 0.0);
                assert_eq!(plays, channels.contains(&channel), "{kind:?} {channel}");
            }
            assert_eq!(play(kind, true, usize::MAX).0, plain, "{kind:?}");
            // In the first sweep and in the second: gone within 20 ms.
            for block in [200, 600] {
                let (stopped, _) = play(kind, false, block);
                let end = (block + 3) * 480 * 6;
                let last = &stopped[(block - 2) * 480 * 6..end];
                assert!(last.iter().any(|&at| at != 0.0), "{kind:?} {block}");
                assert!(
                    stopped[end..].iter().all(|&at| at == 0.0),
                    "{kind:?} {block}"
                );
            }
        }
    }

    #[test]
    fn a_subwoofer_is_aligned_only_where_it_has_a_channel_and_a_delay_that_stays() {
        let (mut feed, _reader) = CalibrationFeed::new(Vec::new());
        let sub = MeasureKind::Sub;
        assert_eq!(feed.measure_refusal(sub, false), None, "not known yet");
        for (layout, refused) in [
            ("FL,FR", true),
            ("FL,FR,LFE", false),
            ("FL,FR,FC,LFE,RL,RR", false),
            ("MONO", true),
            ("FC,LFE", true),
        ] {
            feed.set_layout(&crate::devices::ChannelMap::parse(layout).expect("a layout"));
            assert_eq!(
                feed.measure_refusal(sub, false),
                refused.then_some(MeasureRefusal::NoSubwooferChannel),
                "{layout}"
            );
            assert_eq!(
                feed.measure_refusal(sub, true),
                Some(MeasureRefusal::BluetoothOutput)
            );
            assert_eq!(feed.measure_refusal(MeasureKind::Bass, true), None);
        }
    }

    #[test]
    fn a_measurement_probe_bypasses_saved_calibration_while_it_plays_and_calibration_resumes_after()
    {
        let mut wired = wired();
        let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
        wired.calibration.set_layout(&layout);
        wired.lanes.output.set_layout(&layout);
        let mut entry = OutputCalibration::new("card", "");
        entry.speakers_on = true;
        entry.levels_db.insert("FL".to_owned(), -6.0);
        entry.timing_on = true;
        entry.delays_ms.insert("FL".to_owned(), 2.0);
        entry.room_on = true;
        entry.room_cuts.push("PK 63 -12.0 4.0".to_owned());
        wired.calibration.set_table(vec![entry]);
        wired.calibration.set_place(Some(("card", "")));
        wired.calibration.set_rate(48_000.0);
        wired.lanes.output.begin_pair();
        wired.lanes.output.set_volume(&[1.0; CHANNELS]);

        let plan = [Some(Position::FrontLeft), Some(Position::FrontRight), None];
        let sound = ProbeSound::Measure(MeasureKind::Timing { channels: plan });
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!();
        };
        dsp.ask_probe(ProbeArm {
            generation: 11,
            sound,
            listening: Listening::Speakers,
            step: 0,
            asked: Instant::now(),
            measure: true,
        });
        // Let packets flow (300 ms) so the request can start; the next block is its first.
        let zeros = silence_block();
        for _ in 0..29 {
            wired.lanes.output.refresh();
            wired.lanes.output.process_bytes(&zeros, 2).expect("fits");
        }
        let mut playing_frames = 0_u64;
        let mut factors: Vec<f32> = Vec::new();
        let mut non_zero = 0usize;
        let mut ended = false;
        let burst = crossfx_dsp::measure::timing_burst_frames(2, 48_000.0);
        // Probe lead: 20 ms music fade + 40 ms silence.
        let lead = 2_880_u64;
        for _ in 0..900 {
            wired.lanes.output.refresh();
            let block = wired
                .lanes
                .output
                .process_bytes(&zeros, 2)
                .expect("fits")
                .to_vec();
            let phase = probe_report(&wired).phase;
            if phase == ProbePhase::Playing {
                for frame in 0..480_usize {
                    let total = playing_frames + frame as u64;
                    if total < lead {
                        continue;
                    }
                    let sound_frame = total - lead;
                    if sound_frame >= 2 * burst {
                        continue;
                    }
                    let burst_frame = sound_frame % burst;
                    let left = crossfx_dsp::measure::timing_sample_for_position(
                        Position::FrontLeft,
                        &plan,
                        burst_frame,
                        48_000.0,
                    );
                    let right = crossfx_dsp::measure::timing_sample_for_position(
                        Position::FrontRight,
                        &plan,
                        burst_frame,
                        48_000.0,
                    );
                    let (actual_left, actual_right) = (block[frame * 2], block[frame * 2 + 1]);
                    if left.abs() > 0.02 {
                        factors.push(actual_left / left);
                        non_zero += 1;
                    }
                    if right.abs() > 0.02 {
                        factors.push(actual_right / right);
                        non_zero += 1;
                    }
                }
                playing_frames += 480;
            } else if phase == ProbePhase::Ended {
                ended = true;
                break;
            }
        }
        assert!(ended, "the measurement probe ends by itself");
        assert!(
            non_zero > 500,
            "the raw measurement signal was heard: {non_zero}"
        );
        // Every sample of both channels matches the raw signal at a single gain: no −6 dB cut on
        // FL and no 2 ms delay (either would make FL miss the signal at these frames).
        let first = factors[0];
        for &factor in &factors {
            assert!(
                (factor - first).abs() < 2e-3 * first.abs().max(1e-3),
                "calibration leaked into the probe: {factor} vs {first}"
            );
        }
        assert!(first > 0.0, "the probe is heard");

        // After the measurement, the saved calibration plays again: FL 6 dB down (and delayed by
        // two cycles of the 1 kHz tone, so its level is the same as without the delay).
        for index in 0..12 {
            let block = run_block(&mut wired.lanes.output, 100 + index);
            if index == 11 {
                let ratio = left_over_right(&block);
                assert!(
                    (ratio - 0.501).abs() < 0.02,
                    "calibration did not resume: {ratio}"
                );
            }
        }
    }

    #[test]
    fn measurement_probes_need_their_positions_in_the_layout() {
        let (mut lanes, _) = lanes_for_tests();
        lanes.output.set_format(48_000.0, 2);
        let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
        lanes.output.set_layout(&layout);
        let Some(dsp) = lanes.output.as_output_mut() else {
            unreachable!();
        };
        let timing = ProbeSound::Measure(MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
        });
        assert!(dsp.probe_kind(timing).is_some());
        let missing = ProbeSound::Measure(MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontCentre), None],
        });
        assert!(
            dsp.probe_kind(missing).is_none(),
            "no centre channel in the layout"
        );
        let empty = ProbeSound::Measure(MeasureKind::Timing {
            channels: [None; crossfx_core::calibration::TIMING_GROUP],
        });
        assert!(dsp.probe_kind(empty).is_none(), "nothing to play");
        assert!(
            dsp.probe_kind(ProbeSound::Measure(MeasureKind::Bass))
                .is_some()
        );
        let mono = crate::devices::ChannelMap::parse("MONO").expect("a layout");
        lanes.output.set_format(48_000.0, 1);
        lanes.output.set_layout(&mono);
        let Some(dsp) = lanes.output.as_output_mut() else {
            unreachable!();
        };
        assert!(
            dsp.probe_kind(ProbeSound::Measure(MeasureKind::Bass))
                .is_none(),
            "a mono layout has no bass-capable position"
        );
    }

    #[test]
    fn a_probe_arm_whose_measure_flag_disagrees_with_the_sound_is_dropped() {
        let mut wired = wired();
        let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
        wired.lanes.output.set_layout(&layout);
        wired.lanes.output.set_volume(&[0.5; CHANNELS]);
        for (generation, sound, measure) in [
            (
                51,
                ProbeSound::Measure(MeasureKind::Timing {
                    channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
                }),
                false,
            ),
            (52, ProbeSound::Channel(0), true),
        ] {
            wired
                .lanes
                .output
                .as_output_mut()
                .expect("output")
                .ask_probe(ProbeArm {
                    generation,
                    sound,
                    listening: Listening::Speakers,
                    step: 0,
                    asked: Instant::now(),
                    measure,
                });
            for index in 0..32 {
                let _ = run_block(&mut wired.lanes.output, index);
            }
            assert_eq!(
                probe_report(&wired).phase,
                ProbePhase::Dropped,
                "{sound:?} measure={measure}"
            );
        }
    }
    #[test]
    fn measurement_music_fade_is_calibrated_and_resumes_without_a_step() {
        let mut wired = wired();
        let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
        wired.calibration.set_layout(&layout);
        wired.lanes.output.set_layout(&layout);
        let mut entry = OutputCalibration::new("card", "");
        entry.speakers_on = true;
        entry.levels_db.insert("FL".to_owned(), -6.0);
        wired.calibration.set_table(vec![entry]);
        wired.calibration.set_place(Some(("card", "")));
        wired.calibration.set_rate(48_000.0);
        wired.lanes.output.begin_pair();
        wired.lanes.output.set_volume(&[1.0; CHANNELS]);
        let sound = ProbeSound::Measure(MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
        });
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!();
        };
        dsp.ask_probe(ProbeArm {
            generation: 41,
            sound,
            listening: Listening::Speakers,
            step: 0,
            asked: Instant::now(),
            measure: true,
        });
        let ratio = |block: &[f32]| left_over_right(block);
        // While the probe waits for flowing packets, music plays calibrated.
        let mut index = 0;
        while probe_report(&wired).phase != ProbePhase::Playing {
            let block = run_block(&mut wired.lanes.output, index);
            index += 1;
            if probe_report(&wired).phase == ProbePhase::Playing {
                // This block is the first Playing block: the 20 ms music fade runs in it,
                // through the calibrated speakers stage, with the measurement signal still in
                // its lead (not started until 60 ms).
                assert!(peak(&block) > 0.01);
                assert!(
                    (ratio(&block) - 0.501).abs() < 0.02,
                    "music fade bypassed calibration: {}",
                    ratio(&block)
                );
            }
            assert!(index < 100);
        }
        // Try to outlast the measurement, checking the music's return stays calibrated and
        // never restarts the stages with a discontinuity.
        let mut previous = None;
        for _ in 0..900 {
            let _ = run_block(&mut wired.lanes.output, index);
            index += 1;
            if probe_report(&wired).phase == ProbePhase::Ended {
                // Once ended, the returning music is calibrated too.
                for _ in 0..4 {
                    let block = run_block(&mut wired.lanes.output, index);
                    index += 1;
                    let end = ratio(&block);
                    assert!((end - 0.501).abs() < 0.02, "return retargeted: {end}");
                    previous = Some(block);
                }
                break;
            }
        }
        assert!(previous.is_some(), "the probe ended");
    }

    #[test]
    fn measurement_probe_gains_are_equal_despite_balance_and_uneven_lane_volume() {
        let mut wired = wired();
        let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
        wired.calibration.set_layout(&layout);
        wired.lanes.output.set_layout(&layout);
        wired.calibration.set_place(Some(("card", "")));
        wired.calibration.set_rate(48_000.0);
        wired.lanes.output.begin_pair();
        let mut volumes = [1.0_f32; CHANNELS];
        volumes[0] = 1.0;
        volumes[1] = 0.25;
        wired.lanes.output.set_volume(&volumes);
        wired.params.write(DspParams {
            balance: -9.0,
            ..DspParams::default()
        });
        let plan = [Some(Position::FrontLeft), Some(Position::FrontRight), None];
        let sound = ProbeSound::Measure(MeasureKind::Timing { channels: plan });
        let Some(dsp) = wired.lanes.output.as_output_mut() else {
            unreachable!();
        };
        dsp.ask_probe(ProbeArm {
            generation: 42,
            sound,
            listening: Listening::Speakers,
            step: 0,
            asked: Instant::now(),
            measure: true,
        });
        let zeros = silence_block();
        for _ in 0..29 {
            wired.lanes.output.refresh();
            wired.lanes.output.process_bytes(&zeros, 2).expect("fits");
        }
        let mut playing_frames = 0_u64;
        let mut factors = Vec::new();
        let lead = 2_880_u64;
        let burst = crossfx_dsp::measure::timing_burst_frames(2, 48_000.0);
        for _ in 0..900 {
            wired.lanes.output.refresh();
            let block = wired
                .lanes
                .output
                .process_bytes(&zeros, 2)
                .expect("fits")
                .to_vec();
            if probe_report(&wired).phase == ProbePhase::Playing {
                for frame in 0..480_usize {
                    let total = playing_frames + frame as u64;
                    if total < lead {
                        continue;
                    }
                    let sound_frame = total - lead;
                    if sound_frame >= 2 * burst {
                        continue;
                    }
                    let burst_frame = sound_frame % burst;
                    let left = crossfx_dsp::measure::timing_sample_for_position(
                        Position::FrontLeft,
                        &plan,
                        burst_frame,
                        48_000.0,
                    );
                    let right = crossfx_dsp::measure::timing_sample_for_position(
                        Position::FrontRight,
                        &plan,
                        burst_frame,
                        48_000.0,
                    );
                    let (actual_left, actual_right) = (block[frame * 2], block[frame * 2 + 1]);
                    if left.abs() > 0.02 {
                        factors.push(actual_left / left);
                    }
                    if right.abs() > 0.02 {
                        factors.push(actual_right / right);
                    }
                }
                playing_frames += 480;
            } else if probe_report(&wired).phase == ProbePhase::Ended {
                break;
            }
        }
        assert!(factors.len() > 500, "heard both channels");
        let first = factors[0];
        for &factor in &factors {
            assert!(
                (factor - first).abs() < 2e-3 * first.abs().max(1e-3),
                "Balance or channel volume leaked into the probe: {factor} vs {first}"
            );
        }
        assert!(first > 0.0);
    }

    #[test]
    fn a_measurement_probe_reports_muted_when_muted_mid_signal_or_in_its_tail() {
        let layout = crate::devices::ChannelMap::parse("FL,FR").expect("a layout");
        let arm = |wired: &mut Wired, generation: u32| {
            wired.lanes.output.set_layout(&layout);
            wired.lanes.output.set_volume(&[1.0; CHANNELS]);
            wired
                .lanes
                .output
                .as_output_mut()
                .expect("output")
                .ask_probe(ProbeArm {
                    generation,
                    sound: ProbeSound::Measure(MeasureKind::Bass),
                    listening: Listening::Speakers,
                    step: 0,
                    asked: Instant::now(),
                    measure: true,
                });
        };

        // Mid-signal: the lane reports Muted at once instead of waiting out the planned end and
        // handing a truncated capture to the decoder.
        let mut signal = wired();
        arm(&mut signal, 71);
        let mut index = 0;
        while probe_report(&signal).phase != ProbePhase::Playing {
            run_block(&mut signal.lanes.output, index);
            index += 1;
            assert!(index < 100, "the measurement starts");
        }
        for _ in 0..5 {
            run_block(&mut signal.lanes.output, index);
            index += 1;
        }
        assert_eq!(probe_report(&signal).phase, ProbePhase::Playing);
        signal.params.write(busy_output_params(true));
        run_block(&mut signal.lanes.output, index);
        let report = probe_report(&signal);
        assert_eq!((report.generation, report.phase), (71, ProbePhase::Muted));
        run_block(&mut signal.lanes.output, index + 1);
        assert_eq!(probe_report(&signal).phase, ProbePhase::Muted);

        // In the post-roll tail, after the probe has gone idle: a mute there still invalidates the
        // capture (`Muted`, not `Ended`).
        let mut tail = wired();
        arm(&mut tail, 72);
        let mut index = 0;
        while probe_report(&tail).phase != ProbePhase::Ended {
            run_block(&mut tail.lanes.output, index);
            index += 1;
            assert!(index < 700, "the measurement probe ends by itself");
        }
        for _ in 0..60 {
            run_block(&mut tail.lanes.output, index);
            index += 1;
        }
        assert_eq!(probe_report(&tail).phase, ProbePhase::Ended);
        tail.params.write(busy_output_params(true));
        run_block(&mut tail.lanes.output, index);
        let report = probe_report(&tail);
        assert_eq!((report.generation, report.phase), (72, ProbePhase::Muted));
        run_block(&mut tail.lanes.output, index + 1);
        assert_eq!(probe_report(&tail).phase, ProbePhase::Muted);
    }
}
