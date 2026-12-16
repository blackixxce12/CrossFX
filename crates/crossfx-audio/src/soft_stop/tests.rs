use std::f64::consts::{PI, TAU};

use super::*;

const RATE: f64 = 48_000.0;

/// A deterministic number in `-1.0..1.0` for `n`.
fn noise(n: usize) -> f64 {
    let mut x = (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xC2B2_AE3D_27D4_EB4F;
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    (x >> 11) as f64 / (1_u64 << 52) as f64 - 1.0
}

fn tone(hz: f64, n: usize) -> f64 {
    0.25 * (TAU * hz * n as f64 / RATE).sin()
}

/// A bass, a chord, and a few overtones that are no multiples of it.
fn music(n: usize) -> f64 {
    const PARTS: [(f64, f64); 9] = [
        (55.0, 0.12),
        (110.3, 0.05),
        (220.0, 0.06),
        (277.2, 0.05),
        (329.6, 0.05),
        (659.9, 0.03),
        (1108.0, 0.02),
        (1760.4, 0.012),
        (2637.0, 0.008),
    ];
    let t = n as f64 / RATE;
    PARTS
        .iter()
        .map(|&(hz, level)| level * (TAU * hz * t + hz).sin())
        .sum()
}

/// Noise low-passed at about 1 kHz, five times.
fn rumble(length: usize) -> Vec<f64> {
    let mut state = [0.0; 5];
    (0..length)
        .map(|n| {
            let mut sample = 3.0 * noise(n);
            for pole in &mut state {
                *pole += 0.12 * (sample - *pole);
                sample = *pole;
            }
            sample
        })
        .collect()
}

fn stereo(mono: impl Iterator<Item = f64>) -> Vec<f32> {
    mono.flat_map(|sample| [sample as f32, sample as f32 * 0.8])
        .collect()
}

/// `sound` with the frames `from..to` silent.
fn silenced(sound: &[f32], from: usize, to: usize) -> Vec<f32> {
    let mut sound = sound.to_vec();
    let end = sound.len();
    sound[(from * 2).min(end)..(to * 2).min(end)].fill(0.0);
    sound
}

/// Stereo at 48 kHz through the stage, `packet` frames at a time.
fn softened(sound: &[f32], packet: usize) -> Vec<f32> {
    softened_at(RATE, sound, packet)
}

fn softened_at(rate: f64, sound: &[f32], packet: usize) -> Vec<f32> {
    let mut soft = SoftStop::new();
    soft.set_format(rate as f32, 2);
    let mut out = sound.to_vec();
    for block in out.chunks_mut(packet * 2) {
        soft.process(block, 2);
    }
    out
}

/// The chain with the shipped Volume Boost, `packet` frames at a time.
fn boosted(sound: &[f32], packet: usize) -> Vec<f32> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/presets/Factsoft/4.fac"
    );
    let preset = crossfx_preset::load(std::path::Path::new(path)).expect("a shipped preset");
    assert_eq!(preset.name, "Volume Boost");
    let levels = crossfx_dsp::preset::MusicLevels::default();
    let ladder = levels.ladder(crossfx_core::eq::DEFAULT_BANDS);
    let params = crossfx_dsp::preset::preset_params(&preset, &ladder, levels);
    let mut engine = crossfx_dsp::Engine::new(RATE as f32, crate::MAX_QUANTUM_FRAMES, 2);
    engine.apply(&params);
    let mut out = sound.to_vec();
    for block in out.chunks_mut(packet * 2) {
        engine.process(block, 2);
    }
    out
}

/// The loudest sample above 4 kHz (a Blackman-windowed sinc, −74 dB below 3.7 kHz) of the left
/// channel between two frames.
fn above_4k(out: &[f32], from: usize, to: usize) -> f64 {
    const HALF: i64 = 256;
    let taps: Vec<f64> = (-HALF..=HALF)
        .map(|n| {
            let x = n as f64;
            let along = PI * x / HALF as f64;
            let window = 0.42 + 0.5 * along.cos() + 0.08 * (2.0 * along).cos();
            let low = if n == 0 {
                8000.0 / RATE
            } else {
                (TAU * 4000.0 / RATE * x).sin() / (PI * x)
            };
            (f64::from(u8::from(n == 0)) - low) * window
        })
        .collect();
    (from..to)
        .map(|at| {
            let sum: f64 = taps
                .iter()
                .zip(-HALF..)
                .map(|(tap, n)| {
                    let frame = usize::try_from(at as i64 + n).ok();
                    let sample = frame.and_then(|frame| out.get(frame * 2));
                    tap * f64::from(sample.copied().unwrap_or(0.0))
                })
                .sum();
            sum.abs()
        })
        .fold(0.0, f64::max)
}

/// The largest step between two samples of a channel, between two frames.
fn steepest(out: &[f32], from: usize, to: usize) -> f32 {
    (from.max(1) * 2..(to * 2).min(out.len()))
        .map(|at| (out[at] - out[at - 2]).abs())
        .fold(0.0, f32::max)
}

/// The loudest sample between two frames.
fn loudest(out: &[f32], from: usize, to: usize) -> f32 {
    out[from * 2..to * 2]
        .iter()
        .fold(0.0, |most, sample| most.max(sample.abs()))
}

/// As a 16-bit file has it.
fn in_16_bits(sample: f64) -> f64 {
    (sample * 32768.0).round() / 32768.0
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.max(1e-12).log10()
}

type Sound = (&'static str, Vec<f32>);

/// The sounds that are stopped and started, `length` frames of each.
fn sounds(length: usize) -> Vec<Sound> {
    let of = |sound: &dyn Fn(usize) -> f64| stereo((0..length).map(sound));
    vec![
        ("60 Hz", of(&|n| tone(60.0, n))),
        ("440 Hz", of(&|n| tone(440.0, n))),
        ("3137 Hz", of(&|n| tone(3137.0, n))),
        ("music", of(&music)),
        // As a file has it: 16 bits, and some noise of its own.
        (
            "16-bit music",
            of(&|n| in_16_bits(music(n) + 1e-4 * noise(n))),
        ),
        ("rumble", stereo(rumble(length).into_iter())),
        ("noise", of(&|n| 0.2 * noise(n))),
    ]
}

const PACKETS: [usize; 4] = [441, 480, 1024, 1056];

/// Where the sounds are stopped for packets of `packet` frames: at a packet's edge and all over it,
/// and at as many phases.
fn stops(packet: usize) -> impl Iterator<Item = usize> {
    (0..10).map(move |k| {
        if k % 4 == 0 {
            packet * (5500 / packet + k / 4)
        } else {
            5000 + packet / 2 + 37 * k
        }
    })
}

#[test]
fn a_sound_cut_off_ends_without_a_click() {
    const LENGTH: usize = 9600;
    for (name, sound) in sounds(LENGTH) {
        for packet in PACKETS {
            for stop in stops(packet) {
                let case = format!("{name}, packets of {packet}, stopped at {stop}");
                let hard = silenced(&sound, stop, LENGTH);
                let soft = softened(&hard, packet);
                assert_eq!(
                    hard[..stop * 2],
                    soft[..stop * 2],
                    "{case}: nothing before it"
                );
                let over = stop + 8 * 48;
                assert!(
                    soft[over * 2..].iter().all(|&s| s == 0.0),
                    "{case}: then silence"
                );
                let played = [
                    ("as it comes", hard.clone(), soft.clone()),
                    ("boosted", boosted(&hard, packet), boosted(&soft, packet)),
                ];
                for (how, hard, soft) in played {
                    // What the sound itself has up there is no click.
                    let own = above_4k(&soft, stop - 1200, stop - 300);
                    let (from, to) = (stop - 48, stop + 600);
                    let (hard, left) = (above_4k(&hard, from, to), above_4k(&soft, from, to));
                    assert!(
                        left <= (hard / 10.0).max(1.2 * own),
                        "{case}, {how}: {:.1} dB, {hard:.1e} to {left:.1e}, the sound's own {own:.1e}",
                        db(left / hard)
                    );
                    let step = steepest(&soft, stop, to) / steepest(&soft, stop - 2400, stop);
                    assert!(
                        step < 1.2,
                        "{case}, {how}: a step {step:.2} times the sound's"
                    );
                }
            }
        }
    }
}

/// A sound whose past does not tell how it goes on, by the cut's number, the seconds since it began
/// and the seconds to the cut.
type Moving = (&'static str, fn(usize, f64, f64) -> f64);

#[test]
fn what_a_moving_or_a_clipped_sound_goes_on_with_never_rings() {
    // From 40 Hz to 4 kHz over the 100 cuts.
    fn hz(k: usize) -> f64 {
        40.0 * 1.047_f64.powf(k as f64)
    }
    fn music_at(t: f64) -> f64 {
        [
            (55.0, 0.12),
            (110.3, 0.05),
            (277.2, 0.11),
            (659.9, 0.05),
            (1760.4, 0.012),
        ]
        .iter()
        .map(|&(hz, level): &(f64, f64)| level * (TAU * hz * t + hz).sin())
        .sum()
    }
    let moving: [Moving; 7] = [
        ("a swell", |k, t, left| {
            0.5 * (-left / (0.003 * (1 + k % 10) as f64)).exp() * (TAU * hz(k) * t).sin()
        }),
        ("a bass swelling over music", |k, t, left| {
            0.8 * (-left / 0.005).exp() * (TAU * 50.0 * t + k as f64).sin() + 0.2 * music_at(t)
        }),
        ("a note in its attack over music", |k, t, left| {
            let since = 0.002 + 0.0005 * (k % 37) as f64 - left;
            let level = 0.5 * (since / 0.02).clamp(0.0, 1.0);
            in_16_bits(level * (TAU * 110.0 * since).sin() + 0.1 * music_at(t))
        }),
        ("clipped music", |_, t, _| {
            in_16_bits((4.5 * music_at(t)).clamp(-0.98, 0.98))
        }),
        ("a sweep up", |k, t, _| {
            0.4 * (TAU * (200.0 * t + 5.0 * hz(k) * t * t)).sin()
        }),
        ("a sweep down", |k, t, _| {
            let fall = (5.0 * hz(k)).min(18_000.0);
            0.4 * (TAU * (8000.0 * t - fall * t * t)).sin()
        }),
        ("a modulated tone", |k, t, _| {
            0.4 * (TAU * hz(k) * t + 4.0 * (TAU * 1.41 * hz(k) * t).sin()).sin()
        }),
    ];
    for (name, sound) in moving {
        for rate in [48_000.0, 96_000.0, 192_000.0] {
            let ms = |time: f64| (time * rate / 1000.0) as usize;
            for k in 0..100 {
                let case = format!("{name} at {rate} Hz, cut {k}");
                let stop = ms(100.0) + 29 * k;
                let hard = stereo((0..stop + ms(12.0)).map(|n| {
                    let left = stop as f64 - n as f64;
                    if left > 0.0 {
                        sound(k, n as f64 / rate, left / rate)
                    } else {
                        0.0
                    }
                }));
                let soft = softened_at(rate, &hard, ms(10.0));
                assert_eq!(
                    hard[..stop * 2],
                    soft[..stop * 2],
                    "{case}: nothing before it"
                );
                let own = steepest(&hard, stop - ms(5.0), stop);
                // Or than it takes to let go of the sound within 2 ms.
                let before = loudest(&hard, stop - ms(5.0), stop);
                let most =
                    1.25 * own.max(steepest(&hard, stop, stop + 1)) + 1.6 * before / ms(2.0) as f32;
                let step = steepest(&soft, stop, soft.len() / 2);
                assert!(step < most, "{case}: a step of {step:.4}, {own:.4} its own");
                let peak = loudest(&soft, stop, soft.len() / 2) / before.max(1e-3);
                assert!(peak < 1.51, "{case}: {peak:.2} times as loud");
                if rate == RATE && k % 10 == 0 {
                    let up = |out: &[f32], from, to| above_4k(out, from, to);
                    let own = up(&hard, stop - 900, stop - 300);
                    let cut = up(&hard, stop - 10, stop + 500).max(own);
                    let left = up(&soft, stop - 10, stop + 500);
                    assert!(left < 1.25 * cut + 1e-4, "{case}: {cut:.1e} to {left:.1e}");
                }
            }
        }
    }
}

#[test]
fn a_cut_taken_for_a_crossing_of_zero_steps_no_further_than_the_sound_does() {
    const LENGTH: usize = 8400;
    for (name, sound) in sounds(LENGTH) {
        for edge in (10..13).map(|packet| packet * 480) {
            for stop in edge - 6..edge {
                let soft = softened(&silenced(&sound, stop, LENGTH), 480);
                let step = steepest(&soft, stop, LENGTH) / steepest(&soft, stop - 2400, stop);
                assert!(step < 1.1, "{name} stopped at {stop}: {step:.2}");
            }
        }
    }
}

#[test]
fn the_sound_after_a_cut_starts_without_a_step() {
    // A browser's seek: sound, 30 to 300 ms of nothing, sound from the middle of its wave.
    const STOP: usize = 5003;
    const LENGTH: usize = STOP + 14_400 + 480 + 2400;
    for (name, sound) in sounds(LENGTH) {
        for packet in PACKETS {
            let (mut hardest, mut softest) = (0.0_f64, 0.0_f64);
            for (k, gap) in [1440, 2880, 4800, 9600, 14_400].into_iter().enumerate() {
                for phase in 0..3 {
                    let start = STOP + gap + 61 * phase + 7 * k + packet / 9;
                    let case = format!("{name}, packets of {packet}, {gap} on, phase {phase}");
                    let hard = silenced(&sound, STOP, start);
                    let soft = softened(&hard, packet);
                    let over = start + 5 * 48;
                    assert_eq!(hard[over * 2..], soft[over * 2..], "{case}: the rest of it");
                    let step =
                        steepest(&soft, start - 48, over) / steepest(&sound, over, over + 2000);
                    // On a block's last frame the first sample waits for the next two: two steps in one.
                    let most = if (start + 1).is_multiple_of(packet) {
                        2.1
                    } else {
                        1.2
                    };
                    assert!(step < most, "{case}: a step {step:.2} times the sound's");
                    let own = above_4k(&sound, over, over + 300);
                    let (from, to) = (start - 300, start + 300);
                    hardest = hardest.max(above_4k(&hard, from, to));
                    softest = softest.max(above_4k(&soft, from, to) - 1.2 * own);
                }
            }
            // A high tone that sets in at its crossing of zero is an attack: its kink stays.
            if name != "3137 Hz" {
                assert!(
                    softest <= hardest / 10.0,
                    "{name}, packets of {packet}: {hardest:.1e} to {softest:.1e}"
                );
            }
        }
    }
}

#[test]
fn a_quiet_start_on_a_blocks_last_frame_leaves_nothing_for_the_next_start_to_take() {
    // Seeks in a browser: a sound is cut; a sound begins on a block's last frame with a first sample
    // under QUIET, so nothing is taken out of it; it is cut; a loud sound begins 80 frames before the
    // end of a block, and its step is still being taken out when the next block begins. Where the
    // quiet start was is no matter to the loud one.
    let wave = |from: usize, phase: f64, n: usize| {
        0.5 * (phase + TAU * 220.0 * (n - from) as f64 / RATE).sin()
    };
    for packet in PACKETS {
        // The ends of the sounds are 3000 and 3200 frames on, more than the 60 ms a sound needs to be cut.
        let quiet = (4000 / packet + 1) * packet - 1;
        let loud = ((quiet + 3200 + 1500) / packet + 1) * packet - 80;
        let length = loud + 80 + 3 * packet;
        let sound = |with_quiet: bool| {
            stereo((0..length).map(|n| {
                if n < 3000 {
                    wave(0, 0.3, n)
                } else if with_quiet && (quiet..quiet + 3200).contains(&n) {
                    wave(quiet, 0.0012, n)
                } else if n >= loud {
                    wave(loud, 0.8_f64.asin(), n)
                } else {
                    0.0
                }
            }))
        };
        let input = sound(true);
        assert!(
            input[quiet * 2..quiet * 2 + 2]
                .iter()
                .all(|s| s.abs() <= QUIET),
            "packets of {packet}: the first sample is quiet"
        );
        let (with, without) = (softened(&input, packet), softened(&sound(false), packet));
        let (with, without) = (&with[loud * 2..], &without[loud * 2..]);
        let differs = with
            .iter()
            .zip(without)
            .position(|(with, without)| with != without);
        assert_eq!(
            differs.map(|at| loud + at / 2),
            None,
            "packets of {packet}: the first frame of the loud start after the quiet one that sounds otherwise"
        );
    }
}

#[test]
fn a_sound_that_is_back_at_once_is_cross_faded() {
    const STOP: usize = 5003;
    for (name, sound) in sounds(9600) {
        for packet in PACKETS {
            for gap in (30..380).step_by(19) {
                let soft = softened(&silenced(&sound, STOP, STOP + gap), packet);
                let over = STOP + gap + 5 * 48;
                assert_eq!(sound[over * 2..], soft[over * 2..], "{name}, {gap} frames");
                let step = steepest(&soft, STOP, over) / steepest(&sound, over, over + 2400);
                assert!(step < 1.25, "{name}, {gap} frames of nothing: {step:.2}");
            }
        }
    }
}

#[test]
fn what_is_no_cut_goes_through_bit_for_bit() {
    let second = 48_000;
    let silence_first = |n: usize| n.checked_sub(3000);
    let of = |length: usize, sound: &dyn Fn(usize) -> f64| stereo((0..length).map(sound));
    let mut cases: Vec<(String, Vec<f32>)> = Vec::new();
    for hz in [20.0, 31.0, 50.0, 110.0, 440.0, 1000.0] {
        for duty in [0.002, 0.125, 0.25, 0.5, 0.9] {
            let pulse = move |n: usize| {
                let on = (n as f64 * hz / RATE).fract() < duty;
                f64::from(u8::from(on)) * 0.4
            };
            cases.push((
                format!("pulses of {duty} at {hz} Hz"),
                of(second, &|n| silence_first(n).map_or(0.0, pulse)),
            ));
            cases.push((
                format!("pulses of {duty} at {hz} Hz, at once"),
                of(second, &pulse),
            ));
        }
    }
    let burst = |every: usize, on: usize| move |n: usize| f64::from(u8::from(n % every < on));
    let gate = burst(4800, 2400);
    cases.push((
        "gated noise".into(),
        of(second, &|n| gate(n) * 0.5 * noise(n)),
    ));
    // Its click starts and ends in a step.
    let click = burst(24_000, 1440);
    cases.push((
        "a metronome".into(),
        of(3 * second, &|n| {
            click(n) * 0.5 * (TAU * 1000.0 * (n % 24_000) as f64 / RATE + 1.0).cos()
        }),
    ));
    let bits = |sample: f64, bits: i32| {
        let steps = f64::from(1 << (bits - 1));
        (sample * steps).round() / steps
    };
    // One exact zero where they cross it, and never more; squares hold it between their two sides.
    // With the first phases one of them is among the last frames of a packet, again and again.
    for hz in [50.0, 60.0, 100.0, 125.0, 200.0, 250.0] {
        for phase in 0..12 {
            let sine =
                move |n: usize| in_16_bits(0.9 * (TAU * hz * (n + phase) as f64 / RATE).sin());
            let square = move |n: usize| match sine(n) {
                0.0 => 0.0,
                side => 0.4 * side.signum(),
            };
            cases.push((format!("{hz} Hz from {phase}"), of(second / 2, &sine)));
            cases.push((
                format!("a square of {hz} Hz from {phase}"),
                of(second / 2, &square),
            ));
        }
    }
    for steps in [1.0, 2.0] {
        cases.push((
            format!("16 bits, {steps} of them used"),
            of(second, &|n| {
                bits(4.0 * steps / 32768.0 * tone(300.0, n), 16)
            }),
        ));
    }
    cases.push((
        "8 bits".into(),
        of(second, &|n| bits(0.2 * tone(100.0, n), 8)),
    ));
    for level in [1.0, 0.1, 0.02] {
        // Seconds of it cross zero at a packet's end now and then.
        let music = of(10 * second, &|n| bits(level * music(n), 16));
        let zeros = music
            .chunks(2)
            .filter(|frame| frame[0] == 0.0 && frame[1] == 0.0);
        assert!(zeros.count() > 5);
        // Both channels cross together in a mono file alone.
        let mono = music.chunks(2).flat_map(|frame| [frame[0]; 2]).collect();
        cases.push((format!("16-bit music at {level}"), mono));
    }
    for (name, curve) in [("a straight", 1), ("a curved", 3)] {
        let left = |n: usize| (1.0 - n as f64 / 40_000.0).max(0.0).powi(curve);
        cases.push((
            format!("{name} fade, silence and the next song"),
            of(2 * second, &|n| {
                if n < 60_000 {
                    bits(left(n) * music(n), 16)
                } else {
                    music(n)
                }
            }),
        ));
    }
    for (name, sound) in &cases {
        for packet in PACKETS {
            let soft = softened(sound, packet);
            let at = sound
                .iter()
                .zip(&soft)
                .position(|(a, b)| a.to_bits() != b.to_bits());
            assert_eq!(at, None, "{name}, packets of {packet}");
        }
    }
}

#[test]
fn an_attack_after_a_cut_is_as_hard_as_it_was() {
    const STOP: usize = 5003;
    type Attack = (&'static str, fn(f64) -> f64);
    // By the frames since it began, the first of them 0.
    let attacks: [Attack; 5] = [
        ("a tone from zero", |n| 0.5 * (TAU * 440.0 * n / RATE).sin()),
        ("a high one", |n| 0.5 * (TAU * 3137.0 * n / RATE).sin()),
        ("a drum", |n| {
            0.8 * (-n / 2400.0).exp() * (TAU * 70.0 * n / RATE).sin()
                + 0.4 * (-n / 60.0).exp() * (TAU * 5000.0 * n / RATE).sin()
        }),
        ("a click", |n| {
            if n == 0.0 || n > 3.0 {
                0.0
            } else {
                0.9 * (2.0 - n)
            }
        }),
        ("a swell", |n| {
            (n / 4800.0).min(1.0).powi(2) * 0.3 * (n * 0.05).sin()
        }),
    ];
    for (name, attack) in attacks {
        let places = (2400..2880)
            .map(|gap| (gap, 480))
            .chain((2400..2464).map(|gap| (gap, 64)));
        for (gap, packet) in places {
            let sound = stereo((0..12_000).map(|n| match n {
                0..STOP => music(n),
                _ if n < STOP + gap => 0.0,
                _ => attack((n - STOP - gap) as f64),
            }));
            let soft = softened(&sound, packet);
            assert_ne!(sound, soft, "the cut is found");
            // Nobody can tell by a sample alone: the first one is left out if it is a block's last.
            let first = (STOP + gap..).find(|n| sound[n * 2] != 0.0).expect("sound");
            let from = first + usize::from((first + 1).is_multiple_of(packet));
            assert!(
                sound[from * 2..] == soft[from * 2..],
                "{name}, {gap} frames after the cut, packets of {packet}"
            );
            assert!(loudest(&soft, first, from) <= loudest(&sound, first, from));
        }
    }
}

#[test]
fn a_start_without_its_step_goes_hardly_further_than_the_sound_does() {
    const STOP: usize = 5003;
    for hz in [60.0, 100.0, 200.0, 500.0, 1000.0, 2000.0] {
        for is_square in [false, true] {
            for phase in 0..24 {
                let wave = |n: usize| {
                    let sine =
                        (TAU * (hz * n as f64 / RATE + f64::from(phase) / 24.0 + 0.01)).sin();
                    0.95 * if is_square { sine.signum() } else { sine }
                };
                for start in [STOP + 2400, STOP + 2640, 7630, 7678] {
                    let sound = stereo((0..9600).map(|n| match n {
                        0..STOP => music(n),
                        _ if n < start => 0.0,
                        _ => wave(n - start),
                    }));
                    let soft = softened(&sound, 480);
                    let peak = loudest(&soft, start, 9600) / loudest(&sound, start, 9600);
                    assert!(
                        peak < 1.2,
                        "{hz} Hz, square: {is_square}, phase {phase}, from {start}: {peak:.2}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_very_short_sound_after_a_cut_is_no_thump() {
    const STOP: usize = 5003;
    for length in [1, 2, 3, 5, 10, 24, 48, 96, 200] {
        for start in [STOP + 2400, STOP + 2640, 7675, 7678, 7679] {
            let sound = stereo((0..9600).map(|n| match n {
                0..STOP => music(n),
                _ if (start..start + length).contains(&n) => 0.5,
                _ => 0.0,
            }));
            let soft = softened(&sound, 480);
            let case = format!("{length} frames from {start}");
            if start + length + 7 < 7680 {
                assert!(sound[start * 2..] == soft[start * 2..], "{case}");
            }
            // Where the block ends before it does, it may get weaker, and leaves nothing behind.
            assert!(loudest(&soft, start, start + length) <= 0.5, "{case}");
            assert_eq!(loudest(&soft, start + length, 9600), 0.0, "{case}");
        }
    }
}

#[test]
fn a_hit_right_after_a_cut_keeps_its_attack() {
    const STOP: usize = 9600;
    for gap in [30, 40, 100, 200, 300, 380, 390] {
        let start = STOP + gap;
        let hit = |n: usize| {
            let n = n as f64;
            0.8 * (-n / 60.0).exp() * (TAU * 3000.0 * n / RATE).sin()
        };
        let sound = stereo((0..12_000).map(|n| match n {
            0..STOP => 0.4 * (TAU * 100.0 * n as f64 / RATE + 1.0).sin(),
            _ if n < start => 0.0,
            _ => hit(n - start),
        }));
        let soft = softened(&sound, 480);
        let kept = above_4k(&soft, start, start + 200) / above_4k(&sound, start, start + 200);
        // Where the old sound is still loud, the hit's first wave rides on it only up to the louder
        // of the two (0.8 here): what it has above 4 kHz is up to 3 dB weaker (0.73 measured).
        let least = if gap < 150 { 0.7 } else { 0.9 };
        assert!(
            (least..1.1).contains(&kept),
            "{gap} frames on: {kept:.2} of it"
        );
        // The old sound is gone 4 ms after it.
        let over = (start + 4 * 48 + 2) * 2;
        assert!(sound[over..] == soft[over..], "{gap} frames on");
    }
}

/// A tone of `old` that stops at frame `STOP`, and `gap` frames of silence later a hit of `new` that
/// comes from zero.
fn tone_then_hit(old: f64, new: f64, phase: f64, gap: usize) -> Vec<f32> {
    const STOP: usize = 9600;
    stereo((0..12_000).map(|n| match n {
        0..STOP => old * (TAU * 100.0 * n as f64 / RATE + phase).sin(),
        _ if n < STOP + gap => 0.0,
        _ => {
            let m = (n - STOP - gap) as f64;
            new * (-m / 200.0).exp() * (TAU * 3000.0 * m / RATE).sin()
        }
    }))
}

#[test]
fn a_hit_over_the_sound_carried_on_is_no_louder_than_the_louder_of_the_two() {
    const STOP: usize = 9600;
    // Added whole to a loud tone, a hit that was not much softer went to 1.8 times as loud as either,
    // and the limiter in the chain ducked it and what came after.
    for (old, new) in [(0.9, 0.75), (0.9, 0.3), (0.5, 0.9), (0.6, 0.6), (0.9, 0.05)] {
        for phase in [0.0, 1.0, 2.0, 3.5, 5.0] {
            for gap in [30, 40, 100, 200, 300] {
                let start = STOP + gap;
                let sound = tone_then_hit(old, new, phase, gap);
                for packet in [64, 480, 1024] {
                    let soft = softened(&sound, packet);
                    let case = format!(
                        "{old} then {new}, phase {phase}, {gap} frames on, {packet} a packet"
                    );
                    let peak = loudest(&soft, start, start + 400);
                    // Once the old sound is almost gone, what is left of it is not limited.
                    let left = if gap > 250 { 0.2 * old } else { 0.0 };
                    let most = old.max(new) * 1.01 + left;
                    assert!(peak <= most as f32, "{case}: {peak:.2}");
                    // The old sound is gone 4 ms after the hit comes, and the hit is as it was.
                    let over = (start + 5 * 48) * 2;
                    assert!(sound[over..] == soft[over..], "{case}");
                }
                // Making room for a hit that is not a whisper is no rougher than the hit is: turning the
                // old sound down once for each new peak of the hit, and not just where they add up,
                // doubled its steps.
                if new >= 0.3 {
                    let soft = softened(&sound, 480);
                    let rough =
                        steepest(&soft, start, start + 200) / steepest(&sound, start, start + 200);
                    assert!(
                        rough < 1.15,
                        "{old} then {new}, phase {phase}, {gap} frames on: x{rough:.2}"
                    );
                }
            }
        }
    }
}

#[test]
fn silence_the_lane_fades_out_of_itself_is_not_softened_twice() {
    let sound = stereo((0..9600).map(music));
    let mut soft = SoftStop::new();
    let mut cut = silenced(&sound, 5003, 9600);
    soft.process(&mut cut, 2);
    soft.forget();
    let mut next = sound[2222..].to_vec();
    soft.process(&mut next, 2);
    assert_eq!(next, sound[2222..]);
}

#[test]
fn every_format_and_every_number_is_taken() {
    for rate in [
        8000.0,
        11_025.0,
        44_100.0,
        96_000.0,
        192_000.0,
        384_000.0,
        f32::NAN,
        0.0,
    ] {
        for channels in 0..=9 {
            let mut soft = SoftStop::new();
            soft.set_format(rate, channels);
            for block in [1, 5, 64, 2048] {
                for round in 0..200 {
                    let mut samples: Vec<f32> = (0..block * channels.max(1))
                        .map(|at| {
                            let odd = [f32::NAN, f32::INFINITY, f32::MAX, 1e-42, -0.0];
                            match (round % 40, round / 40) {
                                (38.., _) => 0.0,
                                (37, kind) => odd[kind % 5],
                                _ => noise(at + round * 977) as f32,
                            }
                        })
                        .collect();
                    let strange = samples.iter().any(|s| !s.is_finite());
                    soft.process(&mut samples, channels);
                    if !strange {
                        assert!(
                            samples
                                .iter()
                                .all(|s| s.is_finite() && (*s == 0.0 || s.abs() > 1e-43)),
                            "{rate} Hz, {channels} channels, blocks of {block}, round {round}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn each_channel_goes_on_by_itself() {
    // 5.1 with the sound in three channels.
    let sound = |n: usize| [music(n), 0.0, tone(440.0, n), 0.0, 0.0, tone(60.0, n)];
    let mut block: Vec<f32> = (0..9600)
        .flat_map(|n| if n < 5003 { sound(n) } else { [0.0; 6] })
        .map(|sample| sample as f32)
        .collect();
    let mut soft = SoftStop::new();
    soft.set_format(48_000.0, 6);
    soft.process(&mut block, 6);
    for (channel, sample) in sound(5003).into_iter().enumerate() {
        let carried = f64::from(block[5003 * 6 + channel]);
        assert!(
            (carried - sample).abs() < 1e-4,
            "channel {channel}: {carried} for {sample}"
        );
        let loud = (5003..5387).any(|n| block[n * 6 + channel] != 0.0);
        assert_eq!(loud, sample != 0.0, "channel {channel}");
    }
}

/// Prints what a block costs: a figure for the notes, no limit.
#[test]
fn what_it_costs() {
    let sound = stereo((0..480).map(music));
    for (rate, channels) in [(48_000.0, 2), (48_000.0, 8), (192_000.0, 8)] {
        let frames = (rate / 100.0) as usize;
        let mut soft = SoftStop::new();
        soft.set_format(rate as f32, channels);
        let mut time = [0.0_f64; 2];
        let block: Vec<f32> = (0..frames * channels)
            .map(|at| sound[(at / channels % 480) * 2] + 1e-5)
            .collect();
        for _ in 0..50 {
            for step in 0..9 {
                let mut block = block.clone();
                if step == 8 {
                    block[channels..].fill(0.0);
                }
                let started = std::time::Instant::now();
                soft.process(&mut block, channels);
                time[usize::from(step == 8)] += started.elapsed().as_secs_f64();
            }
        }
        println!(
            "{channels} channels at {rate} Hz, 10 ms: {:.1} us as a rule, {:.0} us with a stop",
            time[0] * 1e6 / 400.0,
            time[1] * 1e6 / 50.0
        );
    }
}
