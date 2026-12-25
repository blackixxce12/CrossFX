//! The Hall is held bit for bit: the calibrated one and the one with touched sliders play what
//! they played before the other four types got a voice of their own (1.3.0). The table was taken
//! from the stage as it was before that change (212a7e75); a change of the Hall's sound that is
//! meant takes a new one, which a failing run prints.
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
    (0x1672_1534_49d0_887d, 3.6977),
    (0x5678_0342_642b_33e7, 22.9486),
    (0x3958_1504_a9d9_c341, -44.9177),
    (0xb4f3_81cd_705c_03e1, 11.5096),
    (0x9b12_dcdf_7fff_1cf0, -78.1079),
    (0xef41_d670_2640_3c64, -150.6240),
    (0x2dfa_d464_ab7b_88ba, -93.6361),
    (0xe705_cbe1_d412_0ae3, -31.7807),
    (0x6792_7957_688f_394d, -187.0387),
    (0x297c_d210_75d2_5449, -29.5027),
    (0x9a20_6cde_5906_3c4b, 36.1877),
    (0x9de9_a8d9_2ecd_49c4, 124.2817),
    (0xfe6a_da64_7316_9b77, -23.6750),
    (0xfd15_7d15_7e95_fff2, -92.8294),
    (0x96d2_030e_c0e6_6bed, -135.2663),
    (0x4df4_fd16_e116_78d9, -24.3559),
    (0x5c98_4252_a514_6523, -93.8165),
    (0xd34d_c425_dcd8_9e55, -128.3159),
    (0xe134_ea9a_e1ad_7579, -81.4639),
    (0x8c73_213d_e7f6_48aa, -140.2196),
    (0x69fc_8bc5_b86c_03cc, -88.1401),
    (0xb56f_076b_344c_3692, -124.1089),
    (0x0ee1_c18c_24eb_bbb2, -129.7582),
    (0x6995_424e_8b36_975c, 109.9986),
    (0x88fa_5cda_d50e_8624, -63.7807),
    (0x64a2_ad09_1c81_eab4, 27.1625),
    (0xf181_6a2d_70c8_6a6a, -109.8173),
    (0x0a91_e272_5622_e9bc, 64.6939),
    (0x9189_c911_df63_c4c7, -119.2995),
    (0x40e8_f6d9_32c8_43ca, 42.7030),
    (0xeee6_92d8_fe6d_33ad, -114.2255),
    (0x0c77_3180_b212_464a, -53.0782),
    (0xeb1e_933d_03ad_16c7, -221.4218),
    (0xac2b_8a27_93fd_d415, -77.3855),
    (0x17d7_3721_8cfd_f07c, -57.2155),
    (0x7179_b01c_1e9d_eb04, -237.8214),
];

#[test]
fn the_hall_plays_bit_for_bit_what_it_played_before_the_other_types_changed() {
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
