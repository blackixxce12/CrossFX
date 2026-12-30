//! What the output calibration's stages cost a block (AGENTS.md 3.13, design §3.6): measured, the
//! median of 300 blocks of 10 ms, printed with `--nocapture`. The assertions leave room for a
//! loaded machine and, in a debug build, for the missing optimiser. Designing a profile, which the
//! control side does, is measured too.

use crossfx_core::calibration::{
    FilterKind, HearingSpec, Position, ProfileFilter, ProfileSpec, SpeakerSpec,
};
use crossfx_dsp::correction::{Correction, Designed};
use crossfx_dsp::side_eq::{SideDesigned, SideEq, Sides};
use crossfx_dsp::speakers::Speakers;

fn profile(filters: usize) -> ProfileSpec {
    let filters: Vec<ProfileFilter> = (0..filters)
        .map(|index| ProfileFilter {
            kind: [
                FilterKind::Peak,
                FilterKind::LowShelf,
                FilterKind::HighShelf,
            ][index % 3],
            fc: 30.0 * 1.38_f32.powi(index as i32),
            gain_db: if index % 2 == 0 { 2.5 } else { -3.0 },
            q: 1.1,
        })
        .collect();
    ProfileSpec::new(&filters, -3.0).expect("a valid profile")
}

/// Median nanoseconds one block of `frames` takes, and its share of the block's own duration.
fn measure(rate: f64, channels: usize, mut process: impl FnMut(&mut [f32])) -> (f64, f64) {
    let frames = (rate / 100.0) as usize;
    let input: Vec<f32> = (0..frames * channels)
        .map(|n| ((n as f32) * 0.013).sin() * 0.3)
        .collect();
    let mut block = input.clone();
    let mut times = Vec::new();
    for _ in 0..300 {
        block.copy_from_slice(&input);
        let start = std::time::Instant::now();
        process(&mut block);
        times.push(start.elapsed().as_nanos() as f64);
    }
    times.sort_by(f64::total_cmp);
    let median = times[times.len() / 2];
    (median, median / 10_000_000.0 * 100.0)
}

#[test]
fn the_profile_and_the_speakers_cost_a_small_share_of_a_block() {
    let budget = |release: f64| {
        if cfg!(debug_assertions) {
            release * 40.0
        } else {
            release
        }
    };
    for (filters, channels, rate, release_budget) in [
        (10, 2, 48_000.0, 1.0),
        (10, 2, 192_000.0, 3.0),
        (20, 8, 192_000.0, 20.0),
    ] {
        let mut stage = Correction::new(rate);
        stage.set_profile(Some(&profile(filters)), false);
        let (ns, share) = measure(rate, channels, |block| stage.process(block, channels));
        println!(
            "profile, {filters} filters, {channels} channels, {rate} Hz: {:.0} ns a 10 ms block, \
             {share:.3} % of it",
            ns
        );
        assert!(share < budget(release_budget), "{share:.3} %");
    }
    let mut spec = SpeakerSpec::NEUTRAL;
    spec.swap_front = true;
    spec.invert[Position::FrontRight.index()] = true;
    spec.levels_db[Position::FrontLeft.index()] = -2.0;
    let mut speakers = Speakers::new(48_000.0, 2);
    speakers.set_spec(Some(&spec), false);
    let (ns, share) = measure(48_000.0, 2, |block| speakers.process(block, 2));
    println!("speakers, 2 channels, 48 kHz: {ns:.0} ns a 10 ms block, {share:.3} % of it");
    assert!(share < budget(0.5), "{share:.3} %");
}

/// The hearing check's stage (the full-range response's is the same with a filter fewer): seven
/// filters on every left and right channel, and its design with the fit of the gains.
#[test]
fn a_side_stage_costs_as_little_and_is_designed_as_fast() {
    use Position as P;
    let spec = HearingSpec::new([1.0, 0.5, 2.0, 1.5, 4.0, 6.0, 5.0], [6.0; 7]).expect("valid");
    let surround = [
        P::FrontLeft,
        P::FrontRight,
        P::FrontCentre,
        P::Lfe,
        P::RearLeft,
        P::RearRight,
        P::SideLeft,
        P::SideRight,
    ]
    .map(Some);
    for (channels, rate, release_budget) in [(2, 48_000.0, 1.0), (8, 192_000.0, 12.0)] {
        let start = std::time::Instant::now();
        let designed = SideDesigned::hearing(&spec, rate).expect("plays");
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let mut stage = SideEq::new(rate, Sides::Listener);
        stage.set_positions(&surround[..channels]);
        stage.set_designed(Some(&designed), false);
        let (ns, share) = measure(rate, channels, |block| stage.process(block, channels));
        println!(
            "hearing check, {channels} channels, {rate} Hz: {ns:.0} ns a 10 ms block, {share:.3} % \
             of it; designed in {ms:.3} ms"
        );
        let slower = if cfg!(debug_assertions) { 40.0 } else { 1.0 };
        assert!(share < release_budget * slower, "{share:.3} %");
        assert!(ms < 25.0 * slower, "{ms:.3} ms");
    }
}

/// The tuning by ear: the engine's second profile, at its most filters, and the sweep heard through
/// both, whose gain is worked out from every one of them as it glides.
#[test]
fn the_tuning_and_the_sweep_cost_as_little() {
    use crossfx_core::calibration::{MOST_SWEEP_FILTERS, MOST_TONE_FILTERS, SweepSound};
    use crossfx_dsp::probe::{Probe, ProbeKind};
    let slower = if cfg!(debug_assertions) { 40.0 } else { 1.0 };
    let tuning = profile(MOST_SWEEP_FILTERS + MOST_TONE_FILTERS);
    for (channels, rate, release_budget) in [(2, 48_000.0, 1.0), (8, 192_000.0, 20.0)] {
        let designed = Designed::for_rate(&tuning, rate);
        let mut stage = Correction::new(rate);
        stage.set_profile_designed(Some(&tuning), Some(&designed), false);
        let (ns, share) = measure(rate, channels, |block| stage.process(block, channels));
        println!(
            "tuning, {channels} channels, {rate} Hz: {ns:.0} ns a 10 ms block, {share:.3} % of it"
        );
        assert!(share < release_budget * slower, "{share:.3} %");

        for noise in [false, true] {
            let mut probe = Probe::new(rate);
            let path = designed.design.expect("plays");
            probe.set_path(Some(&path), Some(&path));
            let sweep = SweepSound {
                low: 100,
                high: 200,
                falls: false,
                noise,
                round: true,
            };
            probe.arm(ProbeKind::Sweep(sweep), &[1.0; 8]);
            let (ns, share) = measure(rate, channels, |block| probe.process(block, channels));
            assert!(probe.is_playing(), "measured while it sounds");
            println!(
                "sweep (noise: {noise}), {channels} channels, {rate} Hz: {ns:.0} ns a 10 ms \
                 block, {share:.3} % of it"
            );
            assert!(share < release_budget * slower, "{share:.3} %");
        }
    }
}

/// Designing a profile (`Designed::for_rate`): what the control side does when a profile, its
/// device or the lane's rate changes, so that the audio thread never does it (design §3.2).
/// Printed with `--nocapture`; the assertion only keeps it well under a frame of the window.
#[test]
fn designing_a_profile_takes_about_a_millisecond_and_runs_on_the_control_side() {
    let limit_ms = if cfg!(debug_assertions) { 400.0 } else { 16.0 };
    for (filters, rate) in [(10, 48_000.0), (20, 48_000.0), (20, 192_000.0)] {
        let spec = profile(filters);
        let mut times = Vec::new();
        for _ in 0..21 {
            let start = std::time::Instant::now();
            let designed = Designed::for_rate(&spec, rate);
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            assert!(designed.design.is_some());
        }
        times.sort_by(f64::total_cmp);
        let median = times[times.len() / 2];
        println!("designing {filters} filters at {rate} Hz: {median:.3} ms");
        assert!(median < limit_ms, "{median:.3} ms");
    }
}
