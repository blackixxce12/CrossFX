//! The Hall, the default, is held bit for bit: the calibrated one and the one with touched sliders.
//! The table was taken when 1.3.0 let it begin with its pre-delay and ring less; a change of the
//! Hall's sound that is meant takes a new one, which a failing run prints, and nothing else may
//! need one.
//!
//! The input is integer noise, so it is the same everywhere. The coefficients go through the
//! platform's `exp` and `powf`, whose last bit a C library may round its own way: the bits are
//! compared where the table was taken, and every other platform compares a projection of the
//! output, which any audible change moves.

use crossfx_core::messages::{ModeReverb, TailEnd};
use crossfx_core::{ReverbAlgorithm, ReverbConfig};
use crossfx_dsp::effects::Hall;

const RATES: [f32; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];
const BLOCK_SECONDS: f32 = 0.01;

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        // Sixteen bits: exact in an f32, a power of two away from ±0.25.
        ((self.0 >> 16) as f32 - 32_768.0) / 131_072.0
    }
}

/// What the output is folded into: its bits, and a sum against a fixed pattern of signs.
struct Print {
    bits: u64,
    projection: f64,
    signs: Noise,
}

impl Print {
    fn new() -> Self {
        Self {
            bits: 0xcbf2_9ce4_8422_2325,
            projection: 0.0,
            signs: Noise(0x1234_5678),
        }
    }

    fn add(&mut self, samples: &[f32]) {
        for sample in samples {
            for byte in sample.to_bits().to_le_bytes() {
                self.bits = (self.bits ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
            self.projection += f64::from(*sample) * f64::from(self.signs.next().signum());
        }
    }
}

struct Player {
    hall: Hall,
    channels: usize,
    frames: usize,
    noise: Noise,
    print: Print,
}

impl Player {
    fn new(rate: f32, channels: usize) -> Self {
        let mut hall = Hall::new(rate);
        if channels == 6 {
            hall.set_front_pair(Some((0, 1)));
            hall.set_centre_channel(Some(2));
        }
        Self {
            hall,
            channels,
            frames: (rate * BLOCK_SECONDS) as usize,
            noise: Noise(0x2545_f491),
            print: Print::new(),
        }
    }

    /// `blocks` blocks of noise, or of silence, heard and folded into the print when `kept`.
    fn play(&mut self, blocks: usize, loud: bool, kept: bool) {
        for _ in 0..blocks {
            let mut block: Vec<f32> = (0..self.frames * self.channels)
                .map(|_| if loud { self.noise.next() } else { 0.0 })
                .collect();
            self.hall.process(&mut block, self.channels);
            if kept {
                self.print.add(&block);
            }
        }
    }
}

fn touched() -> ReverbConfig {
    ReverbConfig {
        rt60_s: 1.9,
        pre_delay_ms: 31.37,
        damping_hz: 6_500.0,
        hp_hz: 230.0,
        lp_hz: 9_000.0,
        stereo_width: 1.3,
        ..ReverbConfig::for_algorithm(ReverbAlgorithm::Hall)
    }
}

/// The calibrated Hall: from rest, a new strength, a seek, a pause, off and on again.
fn legacy(player: &mut Player) {
    player.hall.set_mode(ModeReverb::Hall { strength: 50 });
    player.play(40, true, true);
    player.hall.set_mode(ModeReverb::Hall { strength: 85 });
    player.play(30, true, true);
    player.hall.end_tail(TailEnd::Moved);
    player.play(20, true, true);
    player.hall.end_tail(TailEnd::Stopped);
    player.play(35, false, true);
    player.play(20, true, true);
    player.hall.set_mode(ModeReverb::Off);
    player.play(10, true, true);
    player.hall.set_mode(ModeReverb::Hall { strength: 30 });
    player.play(20, true, true);
}

/// The Hall with touched sliders: from rest, every slider dragged, the calibrated one and back.
fn custom(player: &mut Player) {
    player.hall.set_mode(touched().to_mode_reverb(50));
    player.play(40, true, true);
    for step in 1..=8_u8 {
        let t = f32::from(step);
        let config = ReverbConfig {
            rt60_s: 1.9 + 0.2 * t,
            pre_delay_ms: 31.37 + 5.0 * t,
            damping_hz: 6_500.0 - 400.0 * t,
            hp_hz: 230.0 - 15.0 * t,
            lp_hz: 9_000.0 - 500.0 * t,
            stereo_width: 1.3 - 0.1 * t,
            ..touched()
        };
        player.hall.set_mode(config.to_mode_reverb(50 + step));
        player.play(3, true, true);
    }
    player.play(20, true, true);
    player.hall.set_mode(ModeReverb::Hall { strength: 50 });
    player.play(20, true, true);
    player.hall.set_mode(touched().to_mode_reverb(70));
    player.play(30, true, true);
}

/// Either Hall after each of the other four types: nothing of the type before it is left. The
/// type's own sound is not part of the print; the Hall's is, once the change's fade is over.
fn after_the_others(player: &mut Player) {
    for algorithm in ReverbAlgorithm::ALL {
        if algorithm == ReverbAlgorithm::Hall {
            continue;
        }
        for hall in [
            ModeReverb::Hall { strength: 50 },
            touched().to_mode_reverb(50),
        ] {
            let other = ReverbConfig::for_algorithm(algorithm).to_mode_reverb(80);
            player.hall.set_mode(other);
            player.play(25, true, false);
            player.hall.set_mode(hall);
            player.play(7, true, false);
            player.play(30, true, true);
        }
    }
}

type Scenario = (&'static str, fn(&mut Player));
const SCENARIOS: [Scenario; 3] = [
    ("legacy", legacy),
    ("custom", custom),
    ("after the others", after_the_others),
];

/// `(bits, projection)` by scenario, rate and layout (1, 2 and 6 channels).
const PRINTS: [(u64, f64); 36] = [
    (0xd4ef_ee26_1bb8_845e, 20.6384),
    (0x8f82_0ace_4da4_3f96, 16.1238),
    (0x2885_528c_16a9_8d3d, -82.2733),
    (0xcf1f_db86_4f35_75a1, -17.9995),
    (0x0ffe_0eee_ce25_0fbe, -57.5767),
    (0x57dd_7bd2_e568_29df, -115.8966),
    (0xc51b_f35b_9b7b_7f63, -62.5048),
    (0x1a41_38b1_1d75_3d2f, -42.6255),
    (0x10b1_2eeb_c271_02a3, -145.5628),
    (0x612e_8995_cbad_9cff, -24.7367),
    (0x91e8_a12f_f6a3_0476, 20.4714),
    (0xa357_4e86_cad3_9e5d, 119.4727),
    (0x1e1c_5215_2483_c369, -10.0648),
    (0x9bf5_531b_dc27_1f97, -72.9226),
    (0x3575_02f9_6ed9_2db0, -139.4866),
    (0x6b57_f10d_a2e6_3113, -27.2658),
    (0xc607_42d1_2143_5497, -74.1204),
    (0x5aba_8acd_0a23_e93c, -114.2139),
    (0x662e_086c_7e6e_f955, -74.3736),
    (0x3645_d17e_e0f3_700c, -145.2966),
    (0x2567_590a_b9e2_4e54, -75.4820),
    (0x2985_7290_04d6_a823, -136.2573),
    (0xf5ab_a764_ce8c_67ad, -127.3732),
    (0x9d29_2a77_2a95_5001, 97.3667),
    (0x3614_6757_0b62_24d7, -70.4208),
    (0x5444_e58c_9219_191d, -18.5319),
    (0xb9da_5697_127c_f294, -106.9892),
    (0x6faa_a3d9_c3ee_bd53, 73.9163),
    (0x41aa_bc66_8f44_798f, -114.5344),
    (0xbc73_5b6c_09f8_95ae, 76.4801),
    (0x66df_a43c_e6c0_c50a, -99.7196),
    (0x9517_2ac9_3dcf_cb82, -51.4496),
    (0x11f1_1302_d9cc_0384, -247.8956),
    (0x796f_8847_4f08_7a2f, -89.6554),
    (0x5c01_7d25_a88a_ee94, -65.8994),
    (0x7382_52f4_e595_3a7b, -246.2532),
];

#[test]
fn the_hall_plays_bit_for_bit_what_it_was_made_to_play() {
    let mut prints = Vec::new();
    for (name, scenario) in SCENARIOS {
        for rate in RATES {
            for channels in [1, 2, 6] {
                let mut player = Player::new(rate, channels);
                scenario(&mut player);
                prints.push((
                    format!("{name}, {rate} Hz, {channels} ch"),
                    player.print.bits,
                    player.print.projection,
                ));
            }
        }
    }
    let same = |have: &(String, u64, f64), want: &(u64, f64)| {
        let bits = !cfg!(all(windows, target_arch = "x86_64")) || have.1 == want.0;
        bits && (have.2 - want.1).abs() < 1e-3
    };
    let wrong: Vec<&str> = prints
        .iter()
        .zip(&PRINTS)
        .filter(|(have, want)| !same(have, want))
        .map(|(have, _)| have.0.as_str())
        .collect();
    if !wrong.is_empty() {
        for (_, bits, projection) in &prints {
            println!("    (0x{bits:016x}, {projection:.4}),");
        }
    }
    assert!(wrong.is_empty(), "the Hall sounds different: {wrong:?}");
}
