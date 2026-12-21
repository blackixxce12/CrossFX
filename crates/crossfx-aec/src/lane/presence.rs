//! What the microphone lane's echo canceller left in, measured by the lane itself (integration
//! design §6): `removed_db` beside a presence test that says whether there was an echo to remove
//! and whether it is gone.
//!
//! None of the canceller's own statistics measures its output: `erle_db`, `converged` and
//! `echo_found` follow AEC3's linear filter, which is slow, dips at times and sinks under a little
//! clock drift while the echo stays out (`crossfx_aec`, "What its statistics mean"). A level against
//! the noise floor cannot say it per second either: with headphones that do not leak the
//! microphone carries only the room, and a faint leak removed to under the floor reads a few dB.
//! So the lane looks at what only an echo does — follow the far end's syllables at the echo's
//! delay — and decides only on seconds where an echo would show.
//!
//! # Blocks
//!
//! Per 20 ms block on the microphone's time line it keeps three levels (mean squares over the
//! channels): the far end as the canceller was given it, lagged by the echo's delay — AEC3's
//! `delay_ms`, or the stream's delay hint while AEC3 reports none or 0 ([`Presence::set_lag`]);
//! the microphone into [`crossfx_aec::EchoCanceller::process_capture`]; and what came out of it,
//! taken [`crossfx_aec::EchoCanceller::latency_frames`] later, so that each output block is the
//! input block it was made of. The far end is kept in 1 ms slots, enough to lag it by any delay up
//! to [`MAX_LAG_MS`]. Rings of [`WINDOW_SECONDS`] of block levels.
//!
//! # The floor
//!
//! `floor_db` is the 10th percentile of the microphone's levels over the last 30 s's floor blocks,
//! those whose lagged far end is silent (under [`SILENT_DBFS`]) for the block and the
//! [`GUARD_BLOCKS`] before it, an echo's tail died away. A histogram of 0.5 dB bins kept beside the
//! ring gives it in a pass over the bins. Known once [`FLOOR_MIN_BLOCKS`] are in; it says only
//! whether anyone talks in the far end's gaps.
//!
//! # Judged seconds
//!
//! Every 50 blocks are a second. One whose lagged far end played (over [`SILENT_DBFS`]) has its
//! blocks ranked by the lagged far end, the loudest [`RANK`] its loud blocks and the quietest
//! [`RANK`] its gaps. It is **judged** when the floor is known, its loud blocks' far end is within
//! [`LOUD_WITHIN_DB`] of the loudest second's of the last 30 s (a quiet far end's echo may lie
//! under the noise and says nothing), and the output over its gaps is at most
//! [`GAPS_OVER_FLOOR_DB`] over the floor (nobody talks there). On a judged second:
//!
//! - **heard**: the microphone at least [`HEARD_DB`] louder over the loud blocks than over the gaps
//!   — a noise whose level moves over seconds is about as loud in both, an echo is louder where
//!   the far end is;
//! - **removed** (when heard): the output at most [`REMOVED_DB`] louder there;
//! - `removed_db`, the microphone's energy over the output's across the whole second, when heard.
//!
//! # Latched verdicts
//!
//! One second decides nothing. `echo_left` is set by [`AGREE`] judged seconds in a row that heard
//! an echo and found it not removed, and cleared by [`AGREE`] that did not. The makeup gain's cap
//! (`crossfx_core::messages::ECHO_GAIN_POLICY`) is released by [`AGREE`] judged seconds in a row
//! that each heard nothing or found the echo removed, and held again whenever `echo_left` is set —
//! and, for a release made only of seconds that heard nothing (the far end quiet at the start,
//! the echo under the noise; review item V1), at the first judged second that hears an echo left
//! in. Unjudged seconds neither count nor break a run. What the status shows of `echo_heard` and
//! `echo_removed` is most of the last [`SHOWN`] judged seconds, not the last alone: a noise that
//! jumps every few hundred milliseconds can make a single second without echo read "heard"
//! (review item V2), never three in a row on the bench.
//!
//! # Limits
//!
//! In double talk a level test cannot tell the near end talking over the far end's syllables
//! from an echo left in: such seconds read "heard, not removed" — they never release the cap, but
//! three in a row set `echo_left`. A report is therefore read from a stretch where the near end is
//! silent. The echo's lag must be within a syllable's length, hence AEC3's delay and the hint.
//!
//! # Real time
//!
//! Everything is allocated in [`Presence::new`]; feeding it and judging a second allocate nothing,
//! take no lock and make no call out (`wasapi::far_end::tests::allocations`'s counting allocator
//! holds the lane's DSP to it).

/// Blocks per second: 20 ms blocks.
pub const BLOCKS_PER_SECOND: usize = 50;
/// How much history the floor and the loudest second are taken over.
pub const WINDOW_SECONDS: usize = 30;
const WINDOW_BLOCKS: usize = WINDOW_SECONDS * BLOCKS_PER_SECOND;
/// A far end under this level, in dBFS, is silent.
pub const SILENT_DBFS: f32 = -50.0;
/// A floor block needs the lagged far end silent for itself and this many blocks before (200 ms:
/// an echo's tail has died).
pub const GUARD_BLOCKS: usize = 10;
/// The floor: this percentile of the floor blocks' microphone levels.
pub const FLOOR_PERCENTILE: usize = 10;
/// Known once this many floor blocks are in (half a second).
pub const FLOOR_MIN_BLOCKS: usize = 25;
/// A second's loudest and quietest blocks by the lagged far end: this many of each.
pub const RANK: usize = 15;
/// A second is judged when its loud blocks' far end is within this many dB of the loudest of the
/// last 30 s ...
pub const LOUD_WITHIN_DB: f32 = 10.0;
/// ... and the output over its gaps at most this many dB over the floor.
pub const GAPS_OVER_FLOOR_DB: f32 = 6.0;
/// Heard: the microphone this many dB louder over the loud blocks than over the gaps.
pub const HEARD_DB: f32 = 6.0;
/// Removed: the output at most this many dB louder there.
pub const REMOVED_DB: f32 = 3.0;
/// The latched verdicts need this many judged seconds in a row that agree.
pub const AGREE: u32 = 3;
/// The status shows most of this many last judged seconds.
pub const SHOWN: usize = 5;
/// The longest echo delay the far end is lagged by, in milliseconds: AEC3's own range.
pub const MAX_LAG_MS: u32 = 500;

/// The far end's 1 ms slots kept: the longest lag and a block, rounded up.
const FAR_SLOTS: usize = 1024;
/// The floor's histogram: 0.5 dB bins from -150 dBFS up.
const HISTOGRAM_LOW_DB: f32 = -150.0;
const HISTOGRAM_BIN_DB: f32 = 0.5;
const HISTOGRAM_BINS: usize = 320;
/// Input blocks waiting for the output blocks made of them: the canceller's latency is under a
/// block (910 frames of 960 at 48 kHz), so one or two at most.
const PENDING: usize = 8;
/// No bin: the block is no floor block.
const NO_BIN: u16 = u16::MAX;

/// A mean square as dBFS, with silence at -300 dB.
fn db(power: f64) -> f32 {
    if power > 1e-30 {
        (10.0 * power.log10()) as f32
    } else {
        -300.0
    }
}

/// One judged second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Judged {
    /// Which second of the canceller's run, from 0.
    pub second: u64,
    /// The microphone's level over the loud blocks minus over the gaps, in dB.
    pub in_contrast: f32,
    /// The output's, the same way.
    pub out_contrast: f32,
    pub heard: bool,
    /// `None` when not heard.
    pub removed: Option<bool>,
    /// The microphone's energy over the output's across the second, in dB, when heard.
    pub removed_db: Option<f32>,
}

/// What the status is told ([`crossfx_core::messages::EchoCancelStats`]).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Verdict {
    pub floor_db: Option<f32>,
    /// Most of the last [`SHOWN`] judged seconds.
    pub echo_heard: Option<bool>,
    /// Most of those of them that heard an echo, while most did.
    pub echo_removed: Option<bool>,
    /// The last judged second's, when it heard an echo; `None` again after a second without far
    /// end.
    pub removed_db: Option<f32>,
    pub echo_left: bool,
    /// The makeup gain's cap holds: no release yet, or taken back.
    pub cap_held: bool,
    /// Seconds judged so far.
    pub judged: u64,
}

/// The lane's presence test, fed what the canceller is fed and what it gives back.
pub struct Presence {
    mic_rate: u64,
    mic_channels: usize,
    far_rate: u64,
    far_channels: usize,
    /// The stream's delay hint, the lag while AEC3 reports no delay.
    hint_ms: u32,
    lag_ms: u32,

    /// The far end's 1 ms slots (mean squares), a ring; how many have been closed, and the one
    /// being filled.
    far_slots: Vec<f32>,
    far_closed: u64,
    far_frames: u64,
    far_acc: f64,

    /// The microphone into the canceller: frames taken, the block being filled.
    in_frames: u64,
    in_blocks: u64,
    in_acc: f64,
    /// What came out: the canceller's latency still to skip, frames taken after it, the block.
    out_skip: usize,
    out_frames: u64,
    out_blocks: u64,
    out_acc: f64,
    /// Input blocks closed whose output has not been: (far lagged, microphone), mean squares.
    pending: [(f32, f32); PENDING],
    pending_head: usize,
    pending_len: usize,

    /// The blocks of the last 30 s: far lagged, microphone, output (mean squares), and each one's
    /// floor bin.
    far: Vec<f32>,
    mic: Vec<f32>,
    out: Vec<f32>,
    bins: Vec<u16>,
    committed: u64,
    /// The lagged far end has been silent for this many blocks in a row.
    silent_run: usize,
    histogram: Vec<u32>,
    floor_blocks: u32,

    /// Each of the last 30 s's loud blocks' far end, in dBFS (`-inf` for a second without far end).
    loudest: [f32; WINDOW_SECONDS],

    /// The latches.
    run_ok: u32,
    run_bad: u32,
    run_removed: bool,
    echo_left: bool,
    released: bool,
    released_by_removed: bool,
    /// The last [`SHOWN`] judged seconds' (heard, removed), a ring.
    shown: [(bool, Option<bool>); SHOWN],
    shown_len: usize,
    shown_head: usize,
    last: Option<Judged>,
    /// The last judged second's `removed_db`, until a second without far end.
    removed_db: Option<f32>,
    judged: u64,
}

impl Presence {
    /// A test for a canceller of these formats, which delays what it gives back by
    /// `latency_frames`, started with the delay hint `hint_ms`. Allocates: before the loop.
    pub fn new(
        mic_rate: u32,
        mic_channels: usize,
        far_rate: u32,
        far_channels: usize,
        latency_frames: usize,
        hint_ms: u32,
    ) -> Self {
        Self::try_new(
            mic_rate,
            mic_channels,
            far_rate,
            far_channels,
            latency_frames,
            hint_ms,
        )
        .expect("presence test allocation")
    }

    /// The fallible constructor: every ring is reserved with `try_reserve_exact`.
    #[allow(clippy::result_unit_err)]
    pub fn try_new(
        mic_rate: u32,
        mic_channels: usize,
        far_rate: u32,
        far_channels: usize,
        latency_frames: usize,
        hint_ms: u32,
    ) -> Result<Self, ()> {
        let hint_ms = hint_ms.min(MAX_LAG_MS);
        Ok(Self {
            mic_rate: u64::from(mic_rate.max(BLOCKS_PER_SECOND as u32)),
            mic_channels: mic_channels.max(1),
            far_rate: u64::from(far_rate.max(1000)),
            far_channels: far_channels.max(1),
            hint_ms,
            lag_ms: hint_ms,
            far_slots: crate::lane::try_filled(FAR_SLOTS, 0.0_f32)?,
            far_closed: 0,
            far_frames: 0,
            far_acc: 0.0,
            in_frames: 0,
            in_blocks: 0,
            in_acc: 0.0,
            out_skip: latency_frames,
            out_frames: 0,
            out_blocks: 0,
            out_acc: 0.0,
            pending: [(0.0, 0.0); PENDING],
            pending_head: 0,
            pending_len: 0,
            far: crate::lane::try_filled(WINDOW_BLOCKS, 0.0_f32)?,
            mic: crate::lane::try_filled(WINDOW_BLOCKS, 0.0_f32)?,
            out: crate::lane::try_filled(WINDOW_BLOCKS, 0.0_f32)?,
            bins: crate::lane::try_zeroed(WINDOW_BLOCKS)?,
            committed: 0,
            silent_run: 0,
            histogram: crate::lane::try_filled(HISTOGRAM_BINS, 0_u32)?,
            floor_blocks: 0,
            loudest: [f32::NEG_INFINITY; WINDOW_SECONDS],
            run_ok: 0,
            run_bad: 0,
            run_removed: false,
            echo_left: false,
            released: false,
            released_by_removed: false,
            shown: [(false, None); SHOWN],
            shown_len: 0,
            shown_head: 0,
            last: None,
            removed_db: None,
            judged: 0,
        })
    }

    /// The echo's delay as AEC3 reports it: the far end is lagged by it, or by the hint while
    /// AEC3 reports none or 0 (it reports 0 before it has aligned at all).
    pub fn set_lag(&mut self, delay_ms: Option<u32>) {
        self.lag_ms = delay_ms
            .filter(|&delay| delay > 0)
            .unwrap_or(self.hint_ms)
            .min(MAX_LAG_MS);
    }

    /// The far end as the canceller is given it, interleaved at its channels.
    pub fn far(&mut self, samples: &[f32]) {
        let channels = self.far_channels;
        let scale = 1.0 / channels as f64;
        for frame in samples.chunks_exact(channels) {
            self.far_acc += frame
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum::<f64>()
                * scale;
            self.far_frames += 1;
            let end = (self.far_closed + 1) * self.far_rate / 1000;
            if self.far_frames >= end {
                let start = self.far_closed * self.far_rate / 1000;
                let frames = (end - start).max(1) as f64;
                let slot = (self.far_closed % FAR_SLOTS as u64) as usize;
                if let Some(cell) = self.far_slots.get_mut(slot) {
                    *cell = (self.far_acc / frames) as f32;
                }
                self.far_acc = 0.0;
                self.far_closed += 1;
            }
        }
    }

    /// The far end's mean square over the 20 ms block `block` of the microphone's time line,
    /// lagged by the echo's delay: silence where the far end had not begun or is no longer kept.
    fn far_lagged(&self, block: u64) -> f32 {
        let from = (block * 1000 / BLOCKS_PER_SECOND as u64) as i64 - i64::from(self.lag_ms);
        let to = from + (1000 / BLOCKS_PER_SECOND) as i64;
        let oldest = self.far_closed as i64 - FAR_SLOTS as i64;
        let mut sum = 0.0;
        for ms in from..to {
            if ms >= 0
                && ms >= oldest
                && ms < self.far_closed as i64
                && let Some(&value) = self.far_slots.get((ms as u64 % FAR_SLOTS as u64) as usize)
            {
                sum += f64::from(value);
            }
        }
        (sum / (to - from) as f64) as f32
    }

    /// Where block `block` of the microphone's time line ends, in frames.
    const fn block_end(&self, block: u64) -> u64 {
        (block + 1) * self.mic_rate / BLOCKS_PER_SECOND as u64
    }

    /// The microphone as the canceller is about to take it, interleaved at its channels.
    pub fn capture_in(&mut self, samples: &[f32]) {
        let scale = 1.0 / self.mic_channels as f64;
        for frame in samples.chunks_exact(self.mic_channels) {
            self.in_acc += frame
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum::<f64>()
                * scale;
            self.in_frames += 1;
            if self.in_frames >= self.block_end(self.in_blocks) {
                let start = if self.in_blocks == 0 {
                    0
                } else {
                    self.block_end(self.in_blocks - 1)
                };
                let frames = (self.in_frames - start).max(1) as f64;
                let far = self.far_lagged(self.in_blocks);
                let mic = (self.in_acc / frames) as f32;
                self.in_acc = 0.0;
                self.in_blocks += 1;
                if self.pending_len == PENDING {
                    // Never with a canceller's latency; kept bounded all the same.
                    self.pending_head = (self.pending_head + 1) % PENDING;
                    self.pending_len -= 1;
                }
                let at = (self.pending_head + self.pending_len) % PENDING;
                if let Some(cell) = self.pending.get_mut(at) {
                    *cell = (far, mic);
                }
                self.pending_len += 1;
            }
        }
    }

    /// What the canceller gave back for it, interleaved at the microphone's channels.
    pub fn capture_out(&mut self, samples: &[f32]) {
        let scale = 1.0 / self.mic_channels as f64;
        for frame in samples.chunks_exact(self.mic_channels) {
            if self.out_skip > 0 {
                self.out_skip -= 1;
                continue;
            }
            self.out_acc += frame
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum::<f64>()
                * scale;
            self.out_frames += 1;
            if self.out_frames >= self.block_end(self.out_blocks) {
                let start = if self.out_blocks == 0 {
                    0
                } else {
                    self.block_end(self.out_blocks - 1)
                };
                let frames = (self.out_frames - start).max(1) as f64;
                let out = (self.out_acc / frames) as f32;
                self.out_acc = 0.0;
                self.out_blocks += 1;
                if self.pending_len > 0 {
                    let (far, mic) = self
                        .pending
                        .get(self.pending_head)
                        .copied()
                        .unwrap_or_default();
                    self.pending_head = (self.pending_head + 1) % PENDING;
                    self.pending_len -= 1;
                    self.commit(far, mic, out);
                }
            }
        }
    }

    /// One block with all three levels: into the rings, the floor's histogram, and, every 50, a
    /// second judged.
    fn commit(&mut self, far: f32, mic: f32, out: f32) {
        let at = (self.committed % WINDOW_BLOCKS as u64) as usize;
        if self.committed >= WINDOW_BLOCKS as u64
            && let Some(&old) = self.bins.get(at)
            && old != NO_BIN
            && let Some(count) = self.histogram.get_mut(usize::from(old))
        {
            *count = count.saturating_sub(1);
            self.floor_blocks = self.floor_blocks.saturating_sub(1);
        }
        if db(f64::from(far)) < SILENT_DBFS {
            self.silent_run += 1;
        } else {
            self.silent_run = 0;
        }
        let bin = if self.silent_run > GUARD_BLOCKS {
            let position = ((db(f64::from(mic)) - HISTOGRAM_LOW_DB) / HISTOGRAM_BIN_DB).floor();
            let bin = position.clamp(0.0, (HISTOGRAM_BINS - 1) as f32) as u16;
            if let Some(count) = self.histogram.get_mut(usize::from(bin)) {
                *count += 1;
                self.floor_blocks += 1;
            }
            bin
        } else {
            NO_BIN
        };
        for (ring, value) in [
            (&mut self.far, far),
            (&mut self.mic, mic),
            (&mut self.out, out),
        ] {
            if let Some(cell) = ring.get_mut(at) {
                *cell = value;
            }
        }
        if let Some(cell) = self.bins.get_mut(at) {
            *cell = bin;
        }
        self.committed += 1;
        if self.committed.is_multiple_of(BLOCKS_PER_SECOND as u64) {
            self.judge();
        }
    }

    /// The floor: the 10th percentile of the floor blocks' microphone levels, or `None`.
    fn floor_db(&self) -> Option<f32> {
        if (self.floor_blocks as usize) < FLOOR_MIN_BLOCKS {
            return None;
        }
        let rank = self.floor_blocks as usize * FLOOR_PERCENTILE / 100;
        let mut seen = 0;
        for (bin, &count) in self.histogram.iter().enumerate() {
            seen += count as usize;
            if seen > rank {
                return Some(HISTOGRAM_LOW_DB + (bin as f32 + 0.5) * HISTOGRAM_BIN_DB);
            }
        }
        None
    }

    /// The second the last 50 blocks make.
    fn judge(&mut self) {
        let second = self.committed / BLOCKS_PER_SECOND as u64 - 1;
        let base = self.committed - BLOCKS_PER_SECOND as u64;
        let index = |k: usize| ((base + k as u64) % WINDOW_BLOCKS as u64) as usize;
        let level = |ring: &[f32], k: usize| f64::from(ring.get(index(k)).copied().unwrap_or(0.0));
        let slot = (second % WINDOW_SECONDS as u64) as usize;
        let far_mean = (0..BLOCKS_PER_SECOND)
            .map(|k| level(&self.far, k))
            .sum::<f64>()
            / BLOCKS_PER_SECOND as f64;
        if db(far_mean) <= SILENT_DBFS {
            self.removed_db = None;
            if let Some(cell) = self.loudest.get_mut(slot) {
                *cell = f32::NEG_INFINITY;
            }
            return;
        }
        let mut order = [0_u8; BLOCKS_PER_SECOND];
        for (k, cell) in order.iter_mut().enumerate() {
            *cell = k as u8;
        }
        order.sort_unstable_by(|&a, &b| {
            level(&self.far, usize::from(b)).total_cmp(&level(&self.far, usize::from(a)))
        });
        let (loud, quiet) = (
            order.get(..RANK).unwrap_or_default(),
            order.get(BLOCKS_PER_SECOND - RANK..).unwrap_or_default(),
        );
        let mean = |ring: &[f32], set: &[u8]| {
            set.iter()
                .map(|&k| level(ring, usize::from(k)))
                .sum::<f64>()
                / set.len().max(1) as f64
        };
        let loud_far = db(mean(&self.far, loud));
        if let Some(cell) = self.loudest.get_mut(slot) {
            *cell = loud_far;
        }
        let peak = self
            .loudest
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        let Some(floor) = self.floor_db() else {
            return;
        };
        if loud_far < peak - LOUD_WITHIN_DB
            || db(mean(&self.out, quiet)) - floor > GAPS_OVER_FLOOR_DB
        {
            return;
        }
        let in_contrast = db(mean(&self.mic, loud)) - db(mean(&self.mic, quiet));
        let out_contrast = db(mean(&self.out, loud)) - db(mean(&self.out, quiet));
        let heard = in_contrast >= HEARD_DB;
        let removed = heard.then_some(out_contrast <= REMOVED_DB);
        let removed_db = heard.then(|| {
            let all: [u8; BLOCKS_PER_SECOND] = std::array::from_fn(|k| k as u8);
            db(mean(&self.mic, &all) / mean(&self.out, &all).max(1e-30))
        });
        self.record(Judged {
            second,
            in_contrast,
            out_contrast,
            heard,
            removed,
            removed_db,
        });
    }

    /// A judged second's verdict into the latches and the ring the status is shown from.
    fn record(&mut self, judged: Judged) {
        self.judged += 1;
        self.last = Some(judged);
        self.removed_db = judged.removed_db;
        let at = (self.shown_head + self.shown_len) % SHOWN;
        if let Some(cell) = self.shown.get_mut(at) {
            *cell = (judged.heard, judged.removed);
        }
        if self.shown_len < SHOWN {
            self.shown_len += 1;
        } else {
            self.shown_head = (self.shown_head + 1) % SHOWN;
        }
        if judged.removed == Some(false) {
            self.run_bad += 1;
            self.run_ok = 0;
            self.run_removed = false;
            // A release earned only by seconds that heard nothing is taken back by the first
            // that hears an echo left in (V1): the far end was quiet, or the echo under the noise.
            if self.released && !self.released_by_removed {
                self.released = false;
            }
            if self.run_bad >= AGREE {
                self.echo_left = true;
                self.released = false;
            }
        } else {
            self.run_ok += 1;
            self.run_bad = 0;
            if judged.removed == Some(true) {
                self.run_removed = true;
                if self.released {
                    self.released_by_removed = true;
                }
            }
            if self.run_ok >= AGREE {
                self.echo_left = false;
                if !self.released {
                    self.released = true;
                    self.released_by_removed = self.run_removed;
                }
            }
        }
    }

    /// The last [`SHOWN`] judged seconds' `(heard, removed)`, oldest first.
    fn shown(&self) -> impl Iterator<Item = (bool, Option<bool>)> + '_ {
        (0..self.shown_len).filter_map(|k| self.shown.get((self.shown_head + k) % SHOWN).copied())
    }

    /// What the status is told now.
    pub fn verdict(&self) -> Verdict {
        // Most of the last judged seconds; a tie goes to the latest.
        let majority = |values: &mut dyn Iterator<Item = bool>| {
            let (mut yes, mut count, mut latest) = (0, 0, None);
            for value in values {
                count += 1;
                yes += usize::from(value);
                latest = Some(value);
            }
            latest.map(|latest| {
                if yes * 2 == count {
                    latest
                } else {
                    yes * 2 > count
                }
            })
        };
        let echo_heard = majority(&mut self.shown().map(|(heard, _)| heard));
        let echo_removed = if echo_heard == Some(true) {
            majority(&mut self.shown().filter_map(|(_, removed)| removed))
        } else {
            None
        };
        Verdict {
            floor_db: self.floor_db(),
            echo_heard,
            echo_removed,
            removed_db: self.removed_db,
            echo_left: self.echo_left,
            cap_held: !self.released,
            judged: self.judged,
        }
    }

    /// Whether the makeup gain's cap holds.
    pub const fn cap_held(&self) -> bool {
        !self.released
    }

    /// The last judged second.
    #[cfg(test)]
    pub const fn last_judged(&self) -> Option<Judged> {
        self.last
    }

    /// The lag the far end is taken at now, in milliseconds.
    pub const fn lag_ms(&self) -> u32 {
        self.lag_ms
    }
}

#[cfg(test)]
mod tests;
