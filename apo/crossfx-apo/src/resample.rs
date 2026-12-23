//! The microphone's own sample-rate conversion: the echo canceller and the voice chain always
//! run at 48 kHz, where the noise suppression exists and where every threshold of the chain was
//! voiced, whatever rate the microphone's stream has.
//!
//! A polyphase windowed-sinc filter with its place kept in whole numbers, so that a stream of any
//! length never drifts, and the number of frames out depends only on the number of frames in.
//! Linear phase: frame `n` of the output is the input at exactly `n * in_rate / out_rate`, and
//! what the filter needs to see ahead of that is [`Resampler::ahead`]. The ring inside
//! `crossfx_aec::lane` interpolates too, but only for the drift between two clocks of nearly the
//! same rate: its filter does not keep out what a real rate reduction would fold back.
//!
//! Everything is allocated by [`Resampler::try_new`]; `process` is real-time safe.

/// Half the filter's length, in periods of the lower of the two rates: with [`KAISER_BETA`] the
/// stop band is 90 dB down and the transition runs from 0.45 to 0.55 of that rate. What folds
/// back from it stays above 0.45 of the rate: over 19.8 kHz at 44.1 kHz. A transition wholly
/// below the half would take that much of the voice instead at 8 and 16 kHz.
const HALF_PERIODS: usize = 29;
const KAISER_BETA: f64 = 8.95;
/// The most phases kept exactly. Rates with a smaller common divisor (11 025 Hz takes 640) read
/// between the entries of a table this fine, whose error is below the stop band.
const MAX_PHASES: usize = 1024;

pub(crate) struct Resampler {
    channels: usize,
    /// The rates over their greatest common divisor: the read position moves `step_in / phases`
    /// input frames for every output frame.
    step_in: usize,
    step_out: usize,
    half: usize,
    /// `table_phases + 1` rows of `2 * half` coefficients; the last row is the first one moved by
    /// a frame, for the reads between two rows.
    table: Vec<f32>,
    table_phases: usize,
    /// One lane of input per channel, `lane` frames each: what is left of the calls before, then
    /// this call's.
    history: Vec<f32>,
    lane: usize,
    filled: usize,
    /// Whole and fractional (in `1 / step_out` frames) start of the next window in the history.
    at: usize,
    phase: usize,
    max_input: usize,
}

const fn gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The modified Bessel function of order zero, by its power series.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    for k in 1..64 {
        let factor = x / 2.0 / f64::from(k);
        term *= factor * factor;
        sum += term;
        if term < sum * 1e-16 {
            break;
        }
    }
    sum
}

impl Resampler {
    /// `max_input` is the most frames one [`Self::process`] is given.
    pub(crate) fn try_new(
        in_rate: u32,
        out_rate: u32,
        channels: usize,
        max_input: usize,
    ) -> Result<Self, ()> {
        let (in_rate, out_rate) = (in_rate.max(1) as usize, out_rate.max(1) as usize);
        let channels = channels.max(1);
        let divisor = gcd(in_rate, out_rate);
        let (step_in, step_out) = (in_rate / divisor, out_rate / divisor);
        let lower = in_rate.min(out_rate);
        let half = (HALF_PERIODS * in_rate).div_ceil(lower);
        let taps = 2 * half;
        let table_phases = step_out.min(MAX_PHASES);
        let mut table = crossfx_aec::lane::try_filled((table_phases + 1) * taps, 0.0_f32)?;
        // Twice the cut-off, in cycles per input frame.
        let band = lower as f64 / in_rate as f64;
        let window_at_zero = bessel_i0(KAISER_BETA);
        for (row, coefficients) in table.chunks_exact_mut(taps).enumerate() {
            let offset = row as f64 / table_phases as f64;
            let value = |index: usize| {
                let x = index as f64 - (half - 1) as f64 - offset;
                let inside = 1.0 - (x / half as f64).powi(2);
                if inside <= 0.0 {
                    return 0.0;
                }
                let turn = std::f64::consts::PI * band * x;
                let sinc = if turn.abs() < 1e-9 {
                    1.0
                } else {
                    turn.sin() / turn
                };
                band * sinc * bessel_i0(KAISER_BETA * inside.sqrt()) / window_at_zero
            };
            // Every phase passes a constant unchanged: otherwise it would hum at the phases' rate.
            let sum: f64 = (0..taps).map(value).sum();
            for (index, coefficient) in coefficients.iter_mut().enumerate() {
                *coefficient = (value(index) / sum) as f32;
            }
        }
        let max_input = max_input.max(1);
        let lane = taps + step_in.div_ceil(step_out) + max_input;
        let history = crossfx_aec::lane::try_filled(lane * channels, 0.0_f32)?;
        let mut made = Self {
            channels,
            step_in,
            step_out,
            half,
            table,
            table_phases,
            history,
            lane,
            filled: 0,
            at: 0,
            phase: 0,
            max_input,
        };
        made.reset();
        Ok(made)
    }

    /// Back to the start of a stream.
    pub(crate) fn reset(&mut self) {
        self.history.fill(0.0);
        // Silence before the first frame, so that the first output frame is the input at zero.
        self.filled = self.half - 1;
        self.at = 0;
        self.phase = 0;
    }

    /// How many input frames after an output frame's own time the filter has to see.
    pub(crate) const fn ahead(&self) -> usize {
        self.half
    }

    /// The most frames [`Self::process`] can give for `input` frames.
    pub(crate) const fn most_output(&self, input: usize) -> usize {
        (input * self.step_out).div_ceil(self.step_in) + 1
    }

    /// Take `frames` interleaved frames and write what they complete; returns how many frames
    /// that is. `output` must hold [`Self::most_output`] frames; what does not fit is lost.
    pub(crate) fn process(&mut self, input: &[f32], frames: usize, output: &mut [f32]) -> usize {
        let channels = self.channels;
        let frames = frames.min(self.max_input).min(input.len() / channels);
        for (channel, lane) in self.history.chunks_exact_mut(self.lane).enumerate() {
            let new = &mut lane[self.filled..self.filled + frames];
            for (slot, frame) in new.iter_mut().zip(input.chunks_exact(channels)) {
                *slot = frame[channel];
            }
        }
        self.filled += frames;
        let taps = 2 * self.half;
        let mut made = 0;
        while self.at + taps <= self.filled {
            // In the table's rows; between two of them only when the ratio has more phases.
            let place = self.phase * self.table_phases;
            let (row, rest) = (place / self.step_out, place % self.step_out);
            let first = &self.table[row * taps..][..taps];
            let second = &self.table[(row + 1) * taps..][..taps];
            let blend = rest as f32 / self.step_out as f32;
            if let Some(frame) = output.get_mut(made * channels..(made + 1) * channels) {
                for (slot, lane) in frame.iter_mut().zip(self.history.chunks_exact(self.lane)) {
                    let window = &lane[self.at..][..taps];
                    let mut value = dot(window, first);
                    if rest != 0 {
                        value += (dot(window, second) - value) * blend;
                    }
                    *slot = value;
                }
                made += 1;
            }
            self.phase += self.step_in;
            self.at += self.phase / self.step_out;
            self.phase %= self.step_out;
        }
        let used = self.at.min(self.filled);
        for lane in self.history.chunks_exact_mut(self.lane) {
            lane.copy_within(used..self.filled, 0);
        }
        self.filled -= used;
        self.at -= used;
        made
    }
}

/// Eight sums side by side, which the compiler turns into vector instructions.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0.0_f32; 8];
    let (a_blocks, a_rest) = a.as_chunks::<8>();
    let (b_blocks, b_rest) = b.as_chunks::<8>();
    for (x, y) in a_blocks.iter().zip(b_blocks) {
        for ((sum, x), y) in sums.iter_mut().zip(x).zip(y) {
            *sum += x * y;
        }
    }
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(x, y)| x * y).sum();
    sums.iter().sum::<f32>() + rest
}

/// The core at 48 kHz between two conversions, with a latency that never changes: as many device
/// frames come out of every call as went in, whatever the call's size.
///
/// The conversions give a varying number of frames per call. [`Self::latency`] frames of silence
/// put in front at the start are exactly what covers the worst case: after `i` device frames the
/// way in has given more than `(i - 1 - a) * 48000 / rate` core frames (`a` its look-ahead), and
/// the way out more than `i - 1 - a - (1 + b) * rate / 48000` device frames (`b` its own).
/// Both filters have linear phase, so those frames of silence are the whole latency.
pub(crate) struct RateBridge {
    channels: usize,
    device_rate: u32,
    core_rate: u32,
    to_core: Resampler,
    to_device: Resampler,
    /// Device frames finished and not yet given out, interleaved.
    ready: Vec<f32>,
    ready_frames: usize,
    latency: usize,
    /// The most device frames one call takes, so that the core's buffers are enough.
    max_device: usize,
}

impl RateBridge {
    /// A bridge whose core calls never exceed `max_core` frames; `max_device` is the most device
    /// frames the caller has at once.
    pub(crate) fn try_new(
        device_rate: u32,
        core_rate: u32,
        channels: usize,
        max_device: usize,
        max_core: usize,
    ) -> Result<Self, ()> {
        let (device, core) = (device_rate.max(1) as usize, core_rate.max(1) as usize);
        // `most_output` of the way in is at most two frames over the ratio.
        let fits = (max_core.saturating_sub(2) * device / core).max(1);
        let max_device = max_device.min(fits).max(1);
        let to_core = Resampler::try_new(device_rate, core_rate, channels, max_device)?;
        let to_device = Resampler::try_new(core_rate, device_rate, channels, max_core)?;
        let latency = 1 + to_core.ahead() + ((1 + to_device.ahead()) * device).div_ceil(core);
        let room = latency + max_device + to_device.most_output(max_core);
        let ready = crossfx_aec::lane::try_filled(room * channels.max(1), 0.0_f32)?;
        let mut made = Self {
            channels: channels.max(1),
            device_rate: device_rate.max(1),
            core_rate: core_rate.max(1),
            to_core,
            to_device,
            ready,
            ready_frames: 0,
            latency,
            max_device,
        };
        made.reset();
        Ok(made)
    }

    /// Back to the start of a stream.
    pub(crate) fn reset(&mut self) {
        self.to_core.reset();
        self.to_device.reset();
        self.ready.fill(0.0);
        self.ready_frames = self.latency;
    }

    /// The latency of both conversions, in device frames.
    pub(crate) const fn latency(&self) -> usize {
        self.latency
    }

    /// How many device frames last as long as `core` core frames, to the nearest.
    pub(crate) const fn device_frames(&self, core: usize) -> usize {
        let core_rate = self.core_rate as usize;
        (core * self.device_rate as usize + core_rate / 2) / core_rate
    }

    /// The most device frames [`Self::enter`] takes at once.
    pub(crate) const fn max_device(&self) -> usize {
        self.max_device
    }

    /// How long before the newest device frame the newest core frame lies, in seconds.
    pub(crate) fn core_behind(&self) -> f64 {
        self.to_core.ahead() as f64 / f64::from(self.device_rate)
    }

    /// Device frames in, core frames out: how many there are.
    pub(crate) fn enter(&mut self, device: &[f32], frames: usize, core: &mut [f32]) -> usize {
        self.to_core.process(device, frames, core)
    }

    /// The processed core frames in, exactly `frames` device frames out.
    pub(crate) fn leave(&mut self, core: &[f32], core_frames: usize, device: &mut [f32]) {
        let channels = self.channels;
        let made = self.to_device.process(
            core,
            core_frames,
            &mut self.ready[self.ready_frames * channels..],
        );
        self.ready_frames += made;
        let frames = (device.len() / channels).min(self.ready_frames);
        device[..frames * channels].copy_from_slice(&self.ready[..frames * channels]);
        // Never the case (see the type's docs); silence rather than what the buffer had.
        device[frames * channels..].fill(0.0);
        self.ready
            .copy_within(frames * channels..self.ready_frames * channels, 0);
        self.ready_frames -= frames;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATES: [u32; 12] = [
        8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000,
        384_000,
    ];

    /// A tone through the bridge and back, in calls of ever other sizes: the same tone, exactly
    /// `latency` frames later, whatever the rate.
    #[test]
    fn the_bridge_gives_as_many_frames_as_it_takes_and_delays_by_its_latency() {
        for rate in RATES {
            let mut bridge = RateBridge::try_new(rate, 48_000, 2, 2_048, 2_048).expect("bridge");
            let frames = (rate as usize / 4).max(6_000);
            let tone = |n: usize, channel: usize| {
                let turn = 1_000.0 * n as f64 / f64::from(rate) + 0.25 * channel as f64;
                0.5 * (turn * std::f64::consts::TAU).sin() as f32
            };
            let input: Vec<f32> = (0..frames * 2).map(|i| tone(i / 2, i % 2)).collect();
            let mut core = vec![0.0; 2_048 * 2];
            let mut output = Vec::new();
            let mut sizes = [1, 480, 7, 160, 2_048, 3, 441, 33].iter().cycle();
            let mut at = 0;
            while at < frames {
                let size = *sizes.next().expect("cycle");
                let size = size.min(bridge.max_device()).min(frames - at);
                let mut device = vec![f32::NAN; size * 2];
                let made = bridge.enter(&input[at * 2..], size, &mut core);
                assert!(made <= 2_048, "{rate}: {made} core frames");
                bridge.leave(&core[..made * 2], made, &mut device);
                output.extend_from_slice(&device);
                at += size;
            }
            let latency = bridge.latency();
            // Under 10 ms at 8 kHz and about one from 44.1 kHz on.
            assert!(
                latency as f64 / f64::from(rate) < 0.010,
                "{rate}: {latency} frames"
            );
            // Past the filters' run-in.
            for n in latency * 3..frames {
                for channel in 0..2 {
                    let (got, sent) = (output[n * 2 + channel], tone(n - latency, channel));
                    assert!(
                        (got - sent).abs() < 2e-4,
                        "{rate} Hz, {n}: {got} for {sent}"
                    );
                }
            }
        }
    }

    /// What lies above the lower rate's half must not come back as another tone.
    #[test]
    fn a_rate_reduction_keeps_out_what_it_cannot_hold() {
        for (from, to, hz) in [
            (96_000, 48_000, 30_000.0),
            (192_000, 48_000, 47_500.0),
            (48_000, 16_000, 9_000.0),
            (48_000, 8_000, 4_500.0),
        ] {
            let mut resampler = Resampler::try_new(from, to, 1, 2_048).expect("resampler");
            let input: Vec<f32> = (0..2_048)
                .map(|n| (n as f64 * hz / f64::from(from) * std::f64::consts::TAU).sin() as f32)
                .collect();
            let mut output = vec![0.0; resampler.most_output(2_048)];
            let made = resampler.process(&input, 2_048, &mut output);
            let loudest = output[made / 2..made]
                .iter()
                .fold(0.0_f32, |most, sample| most.max(sample.abs()));
            assert!(loudest < 1e-3, "{hz} Hz from {from} to {to}: {loudest}");
        }
    }

    /// A stream of an hour ends on the frame: the place is kept in whole numbers.
    #[test]
    fn the_number_of_frames_never_drifts() {
        let mut resampler = Resampler::try_new(44_100, 48_000, 1, 441).expect("resampler");
        let input = [0.0; 441];
        let mut output = vec![0.0; resampler.most_output(441)];
        let mut made = 0;
        for _ in 0..2_000 {
            made += resampler.process(&input, 441, &mut output);
        }
        // 20 s, less the look-ahead of the filter.
        let missing = 960_000 - made;
        assert_eq!(missing, resampler.ahead() * 48_000 / 44_100);
    }
}
