//! A voice over music that has just started, with no echo in the microphone, and an echo all the
//! same (`crates/sonora-aec3/README.md`, "a bound on the echo" and "headphones").
//!
//! The published `sonora-aec3` 0.3.0 counts on an echo as loud as the far end until it has heard
//! some 2 s of it without one: the voice of the first two tests is 30 to 50 dB down there.

mod common;

use common::{Rng, speech};
use crossfx_aec::{AecConfig, EchoCanceller};

const RATE: usize = 48_000;

/// Sustained noise, as dense music is: no gap in which a voice could pass, for `seconds` after
/// one second of silence.
fn music(seconds: usize) -> Vec<f32> {
    let mut rng = Rng::new(5);
    let mut low = 0.0;
    (0..(seconds + 1) * RATE)
        .map(|i| {
            low += 0.2 * (rng.range(-1.0, 1.0) as f32 - low);
            if i < RATE { 0.0 } else { 0.4 * low }
        })
        .collect()
}

fn db(x: &[f32]) -> f32 {
    10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32 + 1e-12).log10()
}

/// What comes out for `mic`, in step with it.
fn run(far: &[f32], mic: &[f32], headphones: bool) -> Vec<f32> {
    let config = AecConfig {
        headphones,
        ..AecConfig::new(RATE as u32, 1, 1)
    };
    let mut aec = EchoCanceller::new(config).expect("a canceller");
    let latency = aec.latency_frames();
    let mut out = mic.to_vec();
    out.resize(mic.len() + latency.next_multiple_of(480), 0.0);
    for (at, block) in out.as_chunks_mut::<480>().0.iter_mut().enumerate() {
        match far.get(at * 480..(at + 1) * 480) {
            Some(far) => aec.analyze_render(far),
            None => aec.analyze_render(&[0.0; 480]),
        }
        aec.process_capture(block);
    }
    out.drain(..latency);
    out
}

/// How far the voice is down between `from` and `to` seconds after the music's start, where it
/// speaks.
fn loss(headphones: bool, from: f32, to: f32) -> f32 {
    let far = music(4);
    let (voice, speaks) = speech(RATE as u32, 5.0, 3, -28.0);
    let mut rng = Rng::new(9);
    let mic: Vec<f32> = voice
        .iter()
        .map(|v| v + 3e-4 * rng.range(-1.0, 1.0) as f32)
        .collect();
    let out = run(&far, &mic, headphones);
    let at = |s: f32| RATE + (s * RATE as f32) as usize;
    let spoken = |x: &[f32]| -> Vec<f32> {
        (at(from)..at(to))
            .filter(|&i| speaks[i])
            .map(|i| x[i])
            .collect()
    };
    db(&spoken(&mic)) - db(&spoken(&out))
}

#[test]
fn in_headphones_the_voice_is_whole_from_the_musics_start() {
    let loss = loss(true, 0.0, 1.5);
    assert!(loss < 3.0, "{loss:.1} dB down");
}

#[test]
fn on_speakers_the_voice_is_back_once_a_pause_has_shown_that_there_is_no_echo() {
    let loss = loss(false, 0.8, 2.0);
    assert!(loss < 3.0, "{loss:.1} dB down");
}

/// An echo 12 dB under the far end and 40 ms behind it, and nobody talks: on speakers it never
/// passes, in headphones only until AEC3 has found it.
#[test]
fn an_echo_is_taken_out_from_the_start_on_speakers_and_soon_in_headphones() {
    let far = music(4);
    let mut rng = Rng::new(11);
    let mic: Vec<f32> = (0..far.len())
        .map(|i| {
            let echo = i.checked_sub(RATE / 25).map_or(0.0, |i| 0.25 * far[i]);
            echo + 3e-4 * rng.range(-1.0, 1.0) as f32
        })
        .collect();
    let down = |headphones: bool, from: usize, to: usize| {
        let out = run(&far, &mic, headphones);
        db(&mic[from..to]) - db(&out[from..to])
    };
    let first = down(false, RATE + RATE / 10, 2 * RATE);
    assert!(first > 25.0, "speakers, the first second: {first:.1} dB");
    let later = down(true, 3 * RATE, 5 * RATE);
    assert!(later > 25.0, "headphones, after 2 s: {later:.1} dB");
}
