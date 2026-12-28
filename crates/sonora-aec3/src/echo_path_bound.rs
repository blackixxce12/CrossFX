//! crossfx: not in WebRTC. An upper bound of the echo path's gain, going by the microphone.
//!
//! Until the linear filter is of use, the residual echo is taken to be as loud as the far end
//! (`ep_strength.default_gain`), and whatever is quieter is suppressed: with headphones, a voice
//! over music that has just started, for a second or more. But an echo can be no louder than what
//! the microphone hears. So, by frequency band, the microphone's level over the least the far end
//! had at any lag of the last [`WINDOW`] blocks bounds the gain of whatever path there is. In a
//! pause between two words that comes out near the noise, and it holds from then on.
//!
//! A voice without pauses, or a far end with a gap in the window, only leaves the bound high: the
//! canceller then does what it did without one. An echo that comes later than the window (0.36 s)
//! would be bounded too low; the matched filters look for lags up to about 0.5 s.

use crate::common::FFT_LENGTH_BY_2_PLUS_1;

/// The bands' edges, in bins of 125 Hz.
const EDGES: [usize; 11] = [0, 2, 4, 6, 8, 12, 16, 24, 32, 48, FFT_LENGTH_BY_2_PLUS_1];
const BANDS: usize = EDGES.len() - 1;
/// The lags looked at, in blocks of 4 ms.
const WINDOW: usize = 90;
/// The bound is lowered to the highest of this many ratios in a row, so that no single dip of
/// the microphone's level does it.
const HOLD: usize = 4;
/// The smoothing of the two levels.
const SMOOTHING: f32 = 0.2;
/// What the bound leaves above the ratio: 3 dB.
const MARGIN: f32 = 2.0;
/// The lowest bound: transparent mode's own gain, -40 dB.
const FLOOR: f32 = 1e-4;

type Levels = [f32; BANDS];
type Spectrum = [f32; FFT_LENGTH_BY_2_PLUS_1];

#[derive(Debug)]
pub(crate) struct EchoPathBound {
    render: Levels,
    capture: Levels,
    /// The smoothed far end of the last [`WINDOW`] blocks, a ring; zeros until it is full.
    lags: Box<[Levels; WINDOW]>,
    ratios: [Levels; HOLD],
    at: usize,
    gain: Levels,
}

impl EchoPathBound {
    pub(crate) fn new() -> Self {
        Self {
            render: [0.0; BANDS],
            capture: [0.0; BANDS],
            lags: Box::new([[0.0; BANDS]; WINDOW]),
            ratios: [[f32::MAX; BANDS]; HOLD],
            at: 0,
            gain: [1.0; BANDS],
        }
    }

    pub(crate) fn reset(&mut self) {
        self.render = [0.0; BANDS];
        self.capture = [0.0; BANDS];
        self.lags.fill([0.0; BANDS]);
        self.ratios = [[f32::MAX; BANDS]; HOLD];
        self.at = 0;
        self.gain = [1.0; BANDS];
    }

    /// Takes a block's power spectra, by channel.
    pub(crate) fn update(&mut self, render: &[Spectrum], capture: &[Spectrum]) {
        for band in 0..BANDS {
            // The far end's channels add up; of the microphones the loudest counts.
            let x: f32 = render.iter().map(|x2| level(x2, band)).sum();
            let y = capture.iter().map(|y2| level(y2, band)).fold(0.0, f32::max);
            self.render[band] += SMOOTHING * (x - self.render[band]);
            self.capture[band] += SMOOTHING * (y - self.capture[band]);
        }
        self.lags[self.at % WINDOW] = self.render;
        for band in 0..BANDS {
            let least = self.lags.iter().fold(f32::MAX, |m, lag| m.min(lag[band]));
            self.ratios[self.at % HOLD][band] = if least > 0.0 {
                self.capture[band] / least
            } else {
                f32::MAX
            };
            let ratio = self.ratios.iter().fold(0.0f32, |m, r| m.max(r[band]));
            self.gain[band] = self.gain[band].min(MARGIN * ratio).max(FLOOR);
        }
        self.at = (self.at + 1) % (WINDOW * HOLD);
    }

    /// Holds the power of the echo to be expected down to what the bound allows.
    pub(crate) fn apply(&self, x2: &mut Spectrum) {
        for band in 0..BANDS {
            for x in &mut x2[EDGES[band]..EDGES[band + 1]] {
                *x *= self.gain[band];
            }
        }
    }
}

fn level(spectrum: &Spectrum, band: usize) -> f32 {
    let bins = &spectrum[EDGES[band]..EDGES[band + 1]];
    bins.iter().sum::<f32>() / bins.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOUD: [Spectrum; 1] = [[1e8; FFT_LENGTH_BY_2_PLUS_1]];
    const QUIET: [Spectrum; 1] = [[1e2; FFT_LENGTH_BY_2_PLUS_1]];
    const SILENT: [Spectrum; 1] = [[0.0; FFT_LENGTH_BY_2_PLUS_1]];

    fn expected(bound: &EchoPathBound) -> f32 {
        let mut x2 = [1.0; FFT_LENGTH_BY_2_PLUS_1];
        bound.apply(&mut x2);
        assert!(x2.iter().all(|&x| x == x2[0]));
        x2[0]
    }

    #[test]
    fn a_quiet_microphone_bounds_the_gain_once_every_lag_of_the_window_was_loud() {
        let mut bound = EchoPathBound::new();
        for _ in 0..WINDOW - 1 {
            bound.update(&LOUD, &QUIET);
        }
        assert_eq!(expected(&bound), 1.0, "an echo might still be on its way");
        for _ in 0..WINDOW {
            bound.update(&LOUD, &QUIET);
        }
        assert_eq!(expected(&bound), FLOOR);
        // A voice does not lift it again; another delay does.
        for _ in 0..WINDOW {
            bound.update(&LOUD, &LOUD);
        }
        assert_eq!(expected(&bound), FLOOR);
        bound.reset();
        assert_eq!(expected(&bound), 1.0);
    }

    #[test]
    fn an_echo_or_a_voice_without_pauses_or_a_silent_far_end_leaves_the_gain() {
        for (render, capture) in [(&LOUD, &LOUD), (&SILENT, &QUIET), (&QUIET, &LOUD)] {
            let mut bound = EchoPathBound::new();
            for _ in 0..4 * WINDOW {
                bound.update(render, capture);
            }
            assert_eq!(expected(&bound), 1.0);
        }
    }
}
