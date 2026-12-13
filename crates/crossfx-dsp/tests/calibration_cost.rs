//! What the output calibration's stages cost a block (AGENTS.md 3.13, design §3.6): measured, the
//! median of 300 blocks of 10 ms, printed with `--nocapture`. The assertions leave room for a
//! loaded machine and, in a debug build, for the missing optimiser.

use crossfx_core::calibration::{FilterKind, Position, ProfileFilter, ProfileSpec, SpeakerSpec};
use crossfx_dsp::correction::Correction;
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
