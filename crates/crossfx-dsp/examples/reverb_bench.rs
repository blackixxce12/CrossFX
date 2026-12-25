//! Render raw stereo material through the reverb of Slowed + Reverb, for measuring its five types.
//!
//! Only the rendering is here; the analysis (RT60 by octave, echo density, ringing, levels) is a
//! script's work. Reads one job per line from standard input, so that a run of many settings
//! starts the program once:
//!
//! ```text
//! cargo run --release -p crossfx-dsp --example reverb_bench < jobs.txt
//! <in.f32> <out.f32> <rate> <wet|mix> <type> [strength=50] [rt60=] [pre=] [damp=] [hp=] [lp=] [width=]
//! ```
//!
//! The files are interleaved stereo little-endian `f32` without a header. `<type>` is a key of
//! [`ReverbAlgorithm`]; a value left out is that type's default, so `hall` alone is the calibrated
//! Hall. `wet` writes the wet path alone (the output less the dry at its −1 dB), `mix` what is
//! heard. The stage starts settled: no fade-in is part of what is measured.

use crossfx_core::{ReverbAlgorithm, ReverbConfig};
use crossfx_dsp::effects::hall::{DRY_GAIN, Hall};
use std::io::BufRead;

const BLOCK: usize = 480;

fn job(line: &str) -> Result<(), String> {
    let mut words = line.split_whitespace();
    let mut next = |what: &str| words.next().ok_or(format!("{line}: no {what}"));
    let (input, output) = (next("input")?, next("output")?);
    let rate: f32 = next("rate")?.parse().map_err(|e| format!("{line}: {e}"))?;
    let wet_only = next("wet|mix")? == "wet";
    let kind = next("type")?;
    let algorithm = ReverbAlgorithm::parse(kind).ok_or(format!("{kind}: no such type"))?;
    let mut config = ReverbConfig::for_algorithm(algorithm);
    let mut strength = 50_u8;
    for word in words {
        let (key, value) = word.split_once('=').ok_or(format!("{word}: no ="))?;
        let value: f32 = value.parse().map_err(|e| format!("{word}: {e}"))?;
        match key {
            "strength" => strength = value as u8,
            "rt60" => config.rt60_s = value,
            "pre" => config.pre_delay_ms = value,
            "damp" => config.damping_hz = value,
            "hp" => config.hp_hz = value,
            "lp" => config.lp_hz = value,
            "width" => config.stereo_width = value,
            _ => return Err(format!("{key}: no such value")),
        }
    }
    let bytes = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let dry: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let mut sound = dry.clone();
    let mut hall = Hall::new(rate);
    hall.set_mode(config.to_mode_reverb(strength));
    hall.settle();
    for block in sound.chunks_mut(BLOCK * 2) {
        hall.process(block, 2);
    }
    if wet_only {
        for (y, x) in sound.iter_mut().zip(&dry) {
            *y -= x * DRY_GAIN;
        }
    }
    let bytes: Vec<u8> = sound.iter().flat_map(|y| y.to_le_bytes()).collect();
    std::fs::write(output, bytes).map_err(|e| format!("{output}: {e}"))
}

fn main() -> Result<(), String> {
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if !line.trim().is_empty() {
            job(&line)?;
        }
    }
    Ok(())
}
