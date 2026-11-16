//! Offline measurements of the canceller on deterministic signals (`common`): a speech-like far
//! end, an echo path of a pure delay and a room's or a headset's impulse response at a given
//! coupling, near-end noise and near-end speech. Every test prints what it measured on lines that
//! start with `measure:` (`cargo test -p crossfx-aec --release --test measurements --
//! --nocapture --test-threads 1` shows them) and holds the canceller to its targets.
//!
//! ERLE here is what the far side of a call hears: the echo's energy over the energy of what
//! comes out, in the 250 ms windows where the echo sounds and the near end does not, so it
//! counts AEC3's suppressor as well as its linear filter. With the near-end noise at -90 dBFS
//! it is the canceller's; at a realistic -70 dBFS it is bounded by the noise floor, and the
//! measure is then that the echo goes under it.

mod common;

use common::{Change, Path, Scenario, run};

/// The ERLE every steady state must reach, and the least any 1 s block after convergence may
/// show, in dB.
const STEADY_DB: f64 = 25.0;
const MINIMUM_DB: f64 = 20.0;
/// How soon, in seconds, the echo must stay down.
const CONVERGENCE_S: f64 = 2.0;

/// ERLE after convergence and the time to converge, over three delays, three couplings and the
/// two kinds of path.
#[test]
fn erle_and_convergence_over_delays_couplings_and_paths() {
    for path in [Path::Crosstalk, Path::Room] {
        for delay in [20.0, 120.0, 300.0] {
            for coupling in [-10.0, -25.0, -40.0] {
                let s = Scenario::base(delay, path, coupling);
                let o = run(&s);
                let (erle, ceiling) = o.erle(8.0, s.seconds);
                let settles = o.settles(0.0, MINIMUM_DB);
                let last = o.stats.last().copied().unwrap_or_default();
                println!(
                    "measure: {path:?} {delay:>3} ms {coupling:>4} dB: ERLE {erle:5.1} dB (noise \
                     ceiling {ceiling:5.1}), stays >= {MINIMUM_DB} dB from {}; AEC3: ERLE \
                     estimate {:5.1} dB, delay {:?} ms, converged {}",
                    o.settle_line(0.0, MINIMUM_DB),
                    last.erle_db.unwrap_or(f32::NAN),
                    last.delay_ms,
                    last.converged
                );
                assert!(
                    erle >= STEADY_DB,
                    "{path:?} {delay} {coupling}: {erle:.1} dB"
                );
                assert!(
                    settles.is_some_and(|t| t <= CONVERGENCE_S),
                    "{path:?} {delay} {coupling}: settles {settles:?}"
                );
            }
        }
    }
}

/// With a realistic noise floor the echo of a quiet headset leak goes under it.
#[test]
fn the_echo_goes_under_a_realistic_noise_floor() {
    for (path, coupling) in [
        (Path::Crosstalk, -40.0),
        (Path::Crosstalk, -25.0),
        (Path::Room, -10.0),
    ] {
        let mut s = Scenario::base(120.0, path, coupling);
        s.noise_dbfs = -70.0;
        let o = run(&s);
        let (erle, ceiling) = o.erle(8.0, s.seconds);
        println!(
            "measure: noise -70 dBFS, {path:?} {coupling} dB: echo {ceiling:.1} dB over the noise, \
             output {:.1} dB under the echo",
            erle
        );
        // The output in the echo's windows is no louder than the noise floor alone.
        assert!(
            erle >= ceiling,
            "{path:?} {coupling}: {erle:.1} < {ceiling:.1}"
        );
    }
}

/// The echo delay jumps by 50 ms (a buffer slip) or the echo path changes (the headset moved)
/// ten seconds in: how deep the echo comes back and how soon it is gone again.
#[test]
fn reconvergence_after_a_delay_jump_and_an_echo_path_change() {
    for path in [Path::Crosstalk, Path::Room] {
        for change in [Change::Delay(50.0), Change::Path] {
            let mut s = Scenario::base(120.0, path, -25.0);
            s.change = Some((10.0, change));
            let o = run(&s);
            let worst = o
                .erle_track(10.0, 14.0)
                .iter()
                .map(|&(_, v)| v)
                .fold(f64::INFINITY, f64::min);
            let settles = o.settles(10.0, MINIMUM_DB);
            let (after, _) = o.erle(14.0, s.seconds);
            println!(
                "measure: {path:?} -25 dB, {change:?} at 10 s: worst 250 ms window {worst:.1} \
                 dB, stays >= {MINIMUM_DB} dB again after {}, then ERLE {after:.1} dB",
                o.settle_line(10.0, MINIMUM_DB)
            );
            assert!(after >= STEADY_DB, "{path:?} {change:?}: {after:.1} dB");
            assert!(
                settles.is_some_and(|t| t <= 4.0),
                "{path:?} {change:?}: {settles:?}"
            );
        }
    }
}

/// Both sides talk: the near end comes through within about 3 dB, the echo stays out in the
/// pauses. Once with the far end alone for the first six seconds; once with both from the first
/// second, where AEC3 needs the delay hint (and, for the record, without it).
#[test]
fn double_talk_keeps_the_near_end() {
    for path in [Path::Crosstalk, Path::Room] {
        for (name, from, hint) in [
            ("double talk from 6 s", 6.0, None),
            ("double talk from 0 s, hint 110 ms", 0.0, Some(110)),
            ("double talk from 0 s, no hint", 0.0, None),
        ] {
            let mut s = Scenario::base(120.0, path, -25.0);
            s.seconds = 30.0;
            s.near_from = Some(from);
            s.noise_dbfs = -70.0;
            s.delay_hint_ms = hint;
            let o = run(&s);
            let (both, alone) = o.near_level(10.0, s.seconds);
            let (erle, ceiling) = o.erle(10.0, s.seconds);
            println!(
                "measure: {path:?} -25 dB, {name}: near end {both:+.1} dB with the far end, \
                 {alone:+.1} dB alone; echo-alone ERLE {erle:.1} dB (noise ceiling {ceiling:.1})"
            );
            assert!(both.abs() <= 3.0 && alone.abs() <= 3.0, "{path:?} {name}");
            if hint.is_some() || from > 0.0 {
                assert!(erle >= STEADY_DB, "{path:?} {name}: {erle:.1} dB");
            }
        }
    }
}

/// After a reset AEC3 starts from the delay it had found, so that double talk from the very
/// first moment after it does not leave the echo in.
#[test]
fn a_reset_keeps_the_delay_it_had_found() {
    for delay in [20.0, 120.0, 300.0] {
        let mut s = Scenario::base(delay, Path::Crosstalk, -25.0);
        s.seconds = 40.0;
        s.reset_at = Some(10.0);
        s.near_from = Some(10.0);
        s.noise_dbfs = -70.0;
        let o = run(&s);
        // A second before the reset AEC3 had found the echo (its filter's estimate dips at times,
        // 0.9 dB at 9 s on the 20 ms path, so `converged` itself may be off at that instant); the
        // hint it learned is the one the reset carries over (the stats at 10 s are those just
        // after it).
        let before = o.stats[8];
        assert!(before.echo_found, "{delay} ms: {before:?}");
        let learned = before
            .delay_ms
            .map(|d| d + crossfx_aec::LEARNED_HINT_OFFSET_MS);
        assert_eq!(o.hints[8], learned, "{delay} ms");
        assert_eq!(o.hints[9], learned, "{delay} ms: the reset kept the hint");
        let (erle, _) = o.erle(20.0, s.seconds);
        let (both, alone) = o.near_level(20.0, s.seconds);
        println!(
            "measure: reset at 10 s into double talk, {delay} ms: hint {learned:?} ms (AEC3's \
             delay {:?} ms before it), echo-alone ERLE {erle:.1} dB, near end {both:+.1} / \
             {alone:+.1} dB",
            before.delay_ms
        );
        assert!(erle >= STEADY_DB, "{delay} ms: {erle:.1} dB");
    }
}

/// 44.1 kHz devices against 48 kHz ones: both sides at 44.1 kHz (a microphone at 44.1 kHz,
/// resampled to 48 kHz inside AEC3), and a 48 kHz microphone with a far end left at 44.1 kHz (a
/// device that refuses the conversion: AEC3 resamples the far end inside), the case the lane meets,
/// since it opens the microphone at 48 kHz. Both meet the steady ERLE and settle within the 2 s
/// target. On the room path both 44.1 kHz cases keep one 250 ms window at 1 s under 20 dB (12 dB),
/// which the 1 s blocks of the first measurement round stretched to 2.25 s.
#[test]
fn forty_four_one_and_forty_eight_khz() {
    for (name, rate, render_rate) in [
        ("44.1 kHz both sides", 44_100u32, 44_100u32),
        ("48 kHz mic, 44.1 kHz far end", 48_000, 44_100),
        ("48 kHz both sides", 48_000, 48_000),
    ] {
        for path in [Path::Crosstalk, Path::Room] {
            let mut s = Scenario::base(120.0, path, -25.0);
            s.rate = rate;
            s.render_rate = Some(render_rate);
            let o = run(&s);
            let (erle, _) = o.erle(8.0, s.seconds);
            let settles = o.settles(0.0, MINIMUM_DB);
            println!(
                "measure: {name}, {path:?} -25 dB: ERLE {erle:.1} dB, stays >= {MINIMUM_DB} dB \
                 from {}",
                o.settle_line(0.0, MINIMUM_DB)
            );
            assert!(erle >= STEADY_DB, "{name} {path:?}: {erle:.1} dB");
            assert!(
                settles.is_some_and(|t| t <= CONVERGENCE_S),
                "{name} {path:?}: {settles:?}"
            );
        }
    }
}

/// Stereo devices under the channel policy: a stereo far end with different content and paths
/// on each side (downmixed to a mono reference), a two-channel microphone cancelled per
/// channel, one whose second channel is silent, and a four-channel array (downmixed).
#[test]
fn stereo_devices() {
    let mut cases = Vec::new();
    let mut s = Scenario::base(120.0, Path::Room, -25.0);
    s.capture_channels = 2;
    s.render_channels = 2;
    s.stereo_content = true;
    cases.push(("2-ch far end, different sides; 2-ch mic", s.clone()));
    s.capture_channels = 1;
    cases.push(("2-ch far end, different sides; mono mic", s));
    let mut s = Scenario::base(120.0, Path::Crosstalk, -25.0);
    s.capture_channels = 2;
    s.render_channels = 2;
    s.capture_left_only = true;
    s.near_from = Some(8.0);
    cases.push(("2-ch mic, right channel silent, double talk", s));
    let mut s = Scenario::base(120.0, Path::Crosstalk, -25.0);
    s.capture_channels = 4;
    s.render_channels = 2;
    cases.push(("4-ch mic array", s));
    for (name, s) in cases {
        let o = run(&s);
        let (erle, _) = o.erle(8.0, s.seconds);
        let settles = o.settles(0.0, MINIMUM_DB);
        let near = if s.near_from.is_some() {
            let (both, alone) = o.near_level(10.0, s.seconds);
            assert!(
                both.abs() <= 3.0 && alone.abs() <= 3.0,
                "{name}: {both:.1} / {alone:.1}"
            );
            format!(", near end {both:+.1} / {alone:+.1} dB")
        } else {
            String::new()
        };
        println!(
            "measure: {name}: ERLE {erle:.1} dB, stays >= {MINIMUM_DB} dB from {}{near}",
            o.settle_line(0.0, MINIMUM_DB)
        );
        assert!(erle >= STEADY_DB, "{name}: {erle:.1} dB");
        assert!(settles.is_some_and(|t| t <= 4.0), "{name}: {settles:?}");
    }
}

/// What a 10 ms frame costs, both calls together, in uneven chunks. In a release build a frame
/// at 48 kHz must cost well under a millisecond; a debug build (where AEC3 is still optimised,
/// as every dependency is) is only held to the frame's own 10 ms.
#[test]
fn cost_per_frame() {
    let release = !cfg!(debug_assertions);
    for (name, rate, capture, render) in [
        ("48 kHz, mono mic, mono far end", 48_000u32, 1usize, 1usize),
        ("48 kHz, 2-ch mic, 2-ch far end", 48_000, 2, 2),
        ("44.1 kHz, 2-ch mic, 2-ch far end", 44_100, 2, 2),
        ("48 kHz, 4-ch mic, 8-ch far end", 48_000, 4, 8),
    ] {
        let mut s = Scenario::base(120.0, Path::Room, -25.0);
        s.rate = rate;
        s.capture_channels = capture;
        s.render_channels = render;
        let o = run(&s);
        let (us, rtf) = o.cost();
        println!(
            "measure: {name}: {us:.1} us per 10 ms frame, real-time factor {rtf:.4} ({} build)",
            if release { "release" } else { "debug" }
        );
        assert!(
            us < if release { 500.0 } else { 10_000.0 },
            "{name}: {us:.1} us"
        );
    }
}

/// The far end's clock against the microphone's, free-running, with double talk from six
/// seconds on: how much residual drift the canceller tolerates. The far end runs fast (positive)
/// or slow (negative): it delivers that much more or less than the microphone per second, to the
/// canceller and into the echo alike, so AEC3's far-end buffer creeps as with two real devices.
#[test]
fn clock_drift() {
    for (ppm, seconds, holds) in [
        (20.0, 120.0, true),
        (-20.0, 120.0, true),
        (50.0, 120.0, true),
        (-50.0, 120.0, true),
        (100.0, 90.0, false),
        (300.0, 60.0, false),
    ] {
        let mut s = Scenario::base(120.0, Path::Crosstalk, -25.0);
        s.seconds = seconds;
        s.drift_ppm = ppm;
        s.near_from = Some(6.0);
        s.noise_dbfs = -70.0;
        let o = run(&s);
        let blocks: Vec<f64> = (0..(seconds / 15.0) as usize)
            .map(|k| o.erle(15.0 * k as f64, 15.0 * (k + 1) as f64).0)
            .collect();
        let estimate = o.stats.last().and_then(|x| x.erle_db).unwrap_or(f32::NAN);
        let shown: Vec<String> = blocks.iter().map(|v| format!("{v:.0}")).collect();
        let delays: Vec<String> = o
            .stats
            .iter()
            .step_by(15)
            .map(|x| x.delay_ms.map_or("-".to_string(), |d| d.to_string()))
            .collect();
        let last = o.stats.last().copied().unwrap_or_default();
        println!(
            "measure: {ppm} ppm for {seconds} s ({:.1} ms of drift): echo-alone ERLE per 15 s \
             [{}] dB; AEC3's ERLE estimate at the end {estimate:.1} dB, converged {}, echo found \
             {}; AEC3's delay every 15 s [{}] ms; far-end frames {} for {} mic frames",
            ppm * 1e-3 * seconds,
            shown.join(", "),
            last.converged,
            last.echo_found,
            delays.join(", "),
            last.render_frames,
            last.capture_frames,
        );
        if holds {
            assert!(
                blocks.iter().all(|&v| v >= MINIMUM_DB),
                "{ppm} ppm: {blocks:?}"
            );
        }
    }
}
