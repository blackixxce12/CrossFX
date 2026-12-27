//! AEC3's delay through held tones and through sound that repeats itself
//! (`crates/sonora-aec3/README.md`).
//!
//! Every matched filter of the delay estimator predicts a tone, whatever the echo's delay, so the
//! published `sonora-aec3` 0.3.0 moves its delay to a lag of chance while a chord decays, keeps it
//! through the silence after it, and lets the next beats through. The first two tests fail on that
//! crate. The last two hold the price of the change: a loop matches at several lags as well, and
//! one of them has to be taken, or its echo stays for as long as the loop plays.

use crossfx_aec::{AecConfig, EchoCanceller};

const RATE: usize = 48_000;

struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1_u64 << 23) as f32 - 1.0
    }
}

/// Beats of noise for 2 s, a chord on `root` Hz for `held` s, 2 s of silence, beats again for 2 s.
/// The chord decays with the time constant `decay`, in s.
fn beats_and_a_chord(root: f32, decay: f32, held: usize, noise: &mut Noise) -> Vec<f32> {
    (0..(held + 6) * RATE)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let end = (2 + held) as f32;
            if (2.0..end).contains(&t) {
                let t = t - 2.0;
                let tone = |f: f32| (std::f32::consts::TAU * f * t).sin();
                0.1 * (tone(root) + tone(root * 1.5) + tone(root * 2.52)) * (-t / decay).exp()
            } else if (end..end + 2.0).contains(&t) {
                0.0
            } else {
                0.3 * noise.next() * (-(t % 0.25) / 0.05).exp()
            }
        })
        .collect()
}

/// The same burst of noise every `period_ms`, for 16 s.
fn a_loop(period_ms: usize, noise: &mut Noise) -> Vec<f32> {
    let burst: Vec<f32> = (0..period_ms * RATE / 1000)
        .map(|i| 0.3 * noise.next() * (-(i as f32 / RATE as f32) / 0.03).exp())
        .collect();
    (0..16 * RATE).map(|i| burst[i % burst.len()]).collect()
}

/// The delay AEC3 aligns to at `from`, in s, and how far the half second after it is taken down,
/// in dB, for an echo 20 dB down that is `delay_ms(t)` late. `hint_ms` is where AEC3 starts.
fn cancel(
    far: &[f32],
    delay_ms: impl Fn(f32) -> usize,
    hint_ms: Option<u32>,
    from: usize,
    noise: &mut Noise,
) -> (u32, f32) {
    let mut aec = EchoCanceller::new(AecConfig::new(RATE as u32, 1, 1)).expect("a canceller");
    if let Some(ms) = hint_ms {
        aec.set_stream_delay_ms(ms);
    }
    let power = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>();
    let (mut found, mut before, mut after) = (0, 0.0, 0.0);
    let mut block = vec![0.0; RATE / 100];
    for start in (0..far.len()).step_by(block.len()) {
        let late = delay_ms(start as f32 / RATE as f32) * RATE / 1000;
        for (i, sample) in (start..).zip(block.iter_mut()) {
            let echo = i.checked_sub(late).map_or(0.0, |at| 0.1 * far[at]);
            *sample = echo + 1e-4 * noise.next();
        }
        aec.analyze_render(&far[start..start + block.len()]);
        let judged = (from * RATE..from * RATE + RATE / 2).contains(&start);
        if judged {
            before += power(&block);
        }
        aec.process_capture(&mut block);
        if judged {
            after += power(&block);
        } else if start < from * RATE {
            found = aec.stats().delay_ms.expect("a delay");
        }
    }
    (found, 10.0 * (before / after.max(1e-12)).log10())
}

/// Asks that the delay is right after the silence that follows each chord, and the beats are gone.
fn holds_the_delay(chords: &[(f32, f32, usize)], delays_ms: &[usize]) {
    let mut wrong = Vec::new();
    for &delay_ms in delays_ms {
        for &(root, decay, held) in chords {
            let mut noise = Noise(1);
            let far = beats_and_a_chord(root, decay, held, &mut noise);
            let (found, removed) = cancel(&far, |_| delay_ms, Some(0), held + 4, &mut noise);
            // AEC3 aligns a little ahead of the echo, in steps of 4 ms.
            let late = delay_ms as u32;
            if !(late.saturating_sub(12)..=late + 4).contains(&found) || removed < 20.0 {
                wrong.push(format!(
                    "chord {root} Hz over {held} s, echo at {delay_ms} ms: aligned to {found} ms, \
                     beats {removed:.1} dB down"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// An echo of 2 ms is the one of speakers beside the microphone, as the effect has it: the filter
/// it is in may not win there, its peak being at the filter's edge.
#[test]
fn a_chord_that_dies_away_leaves_the_delay_where_it_was() {
    let chords = [(220.0, 0.7, 3), (330.0, 0.7, 3), (440.0, 0.4, 3)];
    holds_the_delay(&chords, &[2, 30, 215]);
}

/// However long it lasts: no time limit lets the delay go while a tone sounds.
#[test]
fn a_chord_held_for_long_leaves_the_delay_where_it_was() {
    let chords = [(220.0, 1e6, 12), (330.0, 6.0, 12)];
    holds_the_delay(&chords, &[2, 30, 215]);
}

/// Asks that the echo of a loop is gone in the half second from `from` s on.
fn cancels_a_loop(delay_ms: impl Fn(f32) -> usize, hint_ms: Option<u32>, from: usize) {
    let mut wrong = Vec::new();
    for period_ms in [100, 125] {
        for seed in 1..=3 {
            let mut noise = Noise(seed);
            let far = a_loop(period_ms, &mut noise);
            let (found, removed) = cancel(&far, &delay_ms, hint_ms, from, &mut noise);
            if removed < 20.0 {
                wrong.push(format!(
                    "every {period_ms} ms, {seed}: aligned to {found} ms, {removed:.1} dB down"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn the_echo_of_a_loop_is_found() {
    cancels_a_loop(|_| 215, None, 10);
}

#[test]
fn the_echo_of_a_loop_is_found_again_after_its_delay_has_changed() {
    cancels_a_loop(|t| if t < 4.0 { 45 } else { 150 }, Some(45), 14);
}
