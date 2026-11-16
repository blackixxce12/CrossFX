//! The contract the microphone lane relies on: the latency [`EchoCanceller::latency_frames`]
//! reports is the one the output has, chunk sizes change nothing, the stats say what happened,
//! and a reset starts over.

mod common;

use common::{Path, Rng, Scenario, noise, run};
use crossfx_aec::{AecConfig, CONVERGED_ERLE_DB, EchoCanceller};

/// The lag, within `-span..=span` frames, at which `out` correlates best with `input` (both
/// mono), over the samples from `from` on.
fn best_lag(input: &[f32], out: &[f32], from: usize, span: isize) -> isize {
    let mut best = (0isize, 0.0f64);
    for lag in -span..=span {
        let mut xy = 0.0f64;
        let end = input.len() - span as usize - 1;
        for (i, &x) in input.iter().enumerate().take(end).skip(from) {
            let j = (i as isize + lag) as usize;
            xy += out[j] as f64 * x as f64;
        }
        if xy.abs() > best.1.abs() {
            best = (lag, xy);
        }
    }
    best.0
}

/// Noise through a canceller that hears no far end, in uneven chunks: what comes out, its
/// latency taken out, is the noise at lag zero, at every rate.
#[test]
fn the_output_is_the_input_delayed_by_exactly_the_reported_latency() {
    for rate in [16_000u32, 32_000, 44_100, 48_000, 96_000] {
        let mut aec = EchoCanceller::new(AecConfig::new(rate, 1, 1)).unwrap();
        let latency = aec.latency_frames();
        let len = rate as usize * 2;
        let input = noise(len, 5, -30.0);
        let mut out = input.clone();
        let silence = vec![0.0f32; len];
        let mut rng = Rng::new(9);
        let mut at = 0;
        while at < len {
            let n = (1 + (rng.next_u64() % 700) as usize).min(len - at);
            aec.analyze_render(&silence[at..at + n]);
            aec.process_capture(&mut out[at..at + n]);
            at += n;
        }
        let framer = rate as usize / 100;
        assert!(
            out[..framer].iter().all(|&v| v == 0.0),
            "{rate} Hz: the output starts with 10 ms of silence"
        );
        let aligned: Vec<f32> = out[latency..].to_vec();
        let lag = best_lag(&input[..len - latency], &aligned, rate as usize / 2, 40);
        assert_eq!(
            lag, 0,
            "{rate} Hz: the output lags its latency by {lag} frames"
        );
    }
}

/// Capture chunks of any size, the far end fed in whole frames between them, give the same
/// output bit for bit: the framer is invisible.
#[test]
fn the_chunk_sizes_change_nothing() {
    let rate = 48_000u32;
    let frame = 480;
    let (far, _) = common::speech(rate, 4.0, 3, -20.0);
    let echo = common::convolve(
        &far,
        &common::impulse_response(Path::Crosstalk, rate, 4),
        2_400,
    );
    let mic: Vec<f32> = echo
        .iter()
        .zip(noise(far.len(), 6, -60.0))
        .map(|(e, n)| (*e * 0.05) as f32 + n)
        .flat_map(|v| [v, v * 0.5])
        .collect();
    let mut outputs = Vec::new();
    for seed in [1u64, 2, 3] {
        let mut aec = EchoCanceller::new(AecConfig::new(rate, 2, 1)).unwrap();
        let mut out = mic.clone();
        let mut rng = Rng::new(seed);
        for (k, far_frame) in far.chunks(frame).enumerate() {
            aec.analyze_render(far_frame);
            let block = &mut out[k * frame * 2..((k + 1) * frame * 2).min(mic.len())];
            let mut at = 0;
            while at < block.len() / 2 {
                let n = match seed {
                    1 => frame,
                    2 => 1,
                    _ => 1 + (rng.next_u64() % 97) as usize,
                }
                .min(block.len() / 2 - at);
                aec.process_capture(&mut block[at * 2..(at + n) * 2]);
                at += n;
            }
        }
        // An empty chunk on either side is nothing.
        aec.analyze_render(&[]);
        aec.process_capture(&mut []);
        outputs.push(out);
    }
    assert!(outputs[0] == outputs[1], "one-frame chunks differ");
    assert!(outputs[0] == outputs[2], "random chunks differ");
}

/// With an echo the stats find its delay and say converged; without one, not; and the frames
/// are counted.
#[test]
fn the_stats_say_what_the_canceller_found() {
    let s = Scenario::base(120.0, Path::Crosstalk, -25.0);
    let o = run(&s);
    let last = *o.stats.last().unwrap();
    assert!(last.converged, "{last:?}");
    assert!(last.erle_db.unwrap() >= CONVERGED_ERLE_DB, "{last:?}");
    // AEC3 aligns to 4 ms blocks, a little ahead of the echo (its headroom and the framer).
    let delay = last.delay_ms.unwrap();
    assert!((92..=120).contains(&delay), "delay {delay} ms for 120 ms");
    assert!(last.erl_db.is_some());
    assert!(!last.render_stalled);
    assert_eq!(last.capture_frames, 2_000);
    assert!((1_999..=2_001).contains(&last.render_frames));

    let mut quiet = Scenario::base(120.0, Path::Crosstalk, -120.0);
    quiet.noise_dbfs = -70.0;
    let last = *run(&quiet).stats.last().unwrap();
    assert!(!last.converged, "no echo, yet {last:?}");
}

/// A microphone with no far end at all passes through, its level kept.
#[test]
fn without_a_far_end_the_microphone_passes() {
    let rate = 48_000;
    let mut aec = EchoCanceller::new(AecConfig::new(rate, 1, 1)).unwrap();
    let (voice, _) = common::speech(rate, 6.0, 11, -20.0);
    let mut out = voice.clone();
    for chunk in out.chunks_mut(331) {
        aec.process_capture(chunk);
    }
    let latency = aec.latency_frames();
    let from = rate as usize;
    let energy = |x: &[f32]| x.iter().map(|&v| v as f64 * v as f64).sum::<f64>();
    let ratio = energy(&out[from + latency..]) / energy(&voice[from..voice.len() - latency]);
    let db = 10.0 * ratio.log10();
    assert!(
        db.abs() < 1.0,
        "the microphone through no far end: {db:.2} dB"
    );
    assert!(aec.stats().render_stalled);
    assert!(!aec.stats().converged);
}

/// A reset starts the output with silence again and counts from zero, and the canceller then
/// finds the echo again.
#[test]
fn a_reset_starts_over() {
    let mut s = Scenario::base(120.0, Path::Crosstalk, -25.0);
    s.reset_at = Some(10.0);
    let o = run(&s);
    let after = o.stats[10];
    assert!(after.capture_frames <= 100, "{after:?}");
    let (erle, _) = o.erle(12.0, 20.0);
    assert!(erle >= 25.0, "ERLE after the reset {erle:.1} dB");

    let mut aec = EchoCanceller::new(AecConfig::new(48_000, 1, 1)).unwrap();
    let mut loud = vec![0.25f32; 48_000];
    aec.process_capture(&mut loud);
    aec.reset();
    let mut next = vec![0.25f32; 480];
    aec.process_capture(&mut next);
    assert!(next.iter().all(|&v| v == 0.0), "the reset kept old samples");
}
