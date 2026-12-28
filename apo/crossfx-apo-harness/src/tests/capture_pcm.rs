//! The microphone object's sound at 48 kHz, 1 and 2 channels, against the bytes `crossfx_apo.dll`
//! 1.2.2 made of the same input and the same settings.
//!
//! The hashes were taken by this very test from the sources of 1.2.2 (`origin/main` at
//! 5d4ae55e), debug and release alike. A change that moves one of them changes how existing users sound: it needs a reason,
//! written down here, not just a new number.
//!
//! What 1.3.0 changes on purpose is outside these cases, all of which 1.2.2 handled as meant:
//!
//! * R1-2: with a reference stream it cannot use, the voice chain runs without the canceller.
//!   1.2.2 passed the raw microphone through.
//! * R1-3: a reference packet *with a time stamp* is placed by the stamp. 1.2.2 looked for the
//!   stamp's signature in the wrong byte order and never saw one, so the packets here have none.
//! * R1-8: after the denoiser or the dereverberation is switched *during* a stream, the
//!   unprocessed sound is delayed by the chain's new latency. Nothing is switched here.
//! * R1-4: at rates other than 48 kHz the denoiser runs now.

use super::*;

const RATE: usize = 48_000;
const BLOCK: usize = 480;
const BLOCKS: usize = 300;
/// The echo reaches the microphone this many frames after the reference stream has it.
const ECHO_FRAMES: usize = 1_440;

/// One set of settings: what it is called, the parameters and whether the echo is cancelled.
type Case = (&'static str, fn() -> InputDspParams, bool);

const CASES: [Case; 4] = [
    ("all off", all_off, false),
    ("denoise", denoise, false),
    ("eq + compressor", eq_and_compressor, false),
    ("echo cancelling", all_off, true),
];

/// Per case, for 1 and 2 channels: what 1.2.2 made. But for the last one, two channels with echo
/// cancelling, which is what came out with the bound on the echo by what the microphone hears
/// (`crates/sonora-aec3/src/echo_path_bound.rs`): a voice over the reference's start is held down
/// less. With the bound taken out it was 1.2.2's 0x01de_c037_da6b_5056 again.
const GOLDEN: [[u64; 2]; 4] = [
    [0x7a0e_abf3_ae4f_dc70, 0xcc80_e2a0_92b5_c756],
    [0x7376_420f_8283_2397, 0x8c69_6f7d_cbac_3544],
    [0xbc69_4ae8_8b0e_c8c7, 0x7582_7947_20aa_9ba8],
    [0xb530_c1b3_4a14_a5ad, 0x7e8b_2f31_fbe0_3ce4],
];

/// The maths the hashes were taken with ([`platform_maths`]). Elsewhere the test says "NOT
/// COMPARED" and passes; where they are known to match, `CROSSFX_REQUIRE_GOLDEN=1` makes that a
/// failure.
const GOLDEN_MATHS: u64 = 0xe7d5_ae8d_914f_b113;

fn all_off() -> InputDspParams {
    InputDspParams {
        power: true,
        highpass_order: 0,
        rnnoise: false,
        dereverb: crossfx_core::DereverbLevel::Off,
        gate_on: false,
        eq_on: false,
        deesser_on: false,
        compressor_on: false,
        makeup_db: 0.0,
        ..InputDspParams::default()
    }
}

fn denoise() -> InputDspParams {
    InputDspParams {
        rnnoise: true,
        ..all_off()
    }
}

fn eq_and_compressor() -> InputDspParams {
    let mut params = InputDspParams {
        eq_on: true,
        compressor_on: true,
        compressor_threshold_db: -30.0,
        compressor_ratio: 4.0,
        makeup_db: 6.0,
        ..all_off()
    };
    for (index, boost) in params.band_boost_db.iter_mut().take(10).enumerate() {
        *boost = if index % 2 == 0 { 5.0 } else { -4.0 };
    }
    params
}

/// FNV-1a: the standard library has no hash that is promised to stay the same.
fn fnv(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash = (*hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

/// What the bits of the sound depend on besides our code: the C runtime's functions, which the
/// filters are designed with, and the instruction set the canceller chooses at run time. Another
/// processor or runtime may round the last bit another way, and there a hash says nothing.
fn platform_maths() -> u64 {
    let mut hash = FNV_START;
    #[cfg(target_arch = "x86_64")]
    fnv(
        &mut hash,
        &[
            1,
            u8::from(std::is_x86_feature_detected!("avx2")),
            u8::from(std::is_x86_feature_detected!("fma")),
        ],
    );
    for step in 1..2_000_u32 {
        // Hidden from the compiler, which would work the values out with its own functions.
        let x = std::hint::black_box(step as f32 * 0.013);
        let wide = std::hint::black_box(f64::from(step) * 0.013);
        for value in [
            x.sin(),
            x.cos(),
            x.tan(),
            x.exp(),
            x.ln(),
            x.log10(),
            x.log2(),
            x.powf(1.7),
            x.tanh(),
        ] {
            fnv(&mut hash, &value.to_bits().to_le_bytes());
        }
        for value in [
            wide.sin(),
            wide.cos(),
            wide.tan(),
            wide.exp(),
            wide.ln(),
            wide.log10(),
            wide.powf(1.7),
        ] {
            fnv(&mut hash, &value.to_bits().to_le_bytes());
        }
    }
    hash
}

/// The input is made with nothing but multiplications and additions, the same bits everywhere.
fn hash_of(ep: &'static str, channels: usize, params: InputDspParams, echo_cancel: bool) -> u64 {
    let blob = encode_capture_blob(&ApoCaptureBlob {
        engaged: true,
        generation: 11,
        renewed_at: now_ft(),
        lease_ms: APO_LEASE_MS,
        echo_cancel,
        params,
        minor: 0,
        meters: false,
        headphones: false,
        budget_frames: 0,
    });
    let f = make_capture_fixture(ep, MODE_DEFAULT, Some(blob));
    let aux: IApoAuxiliaryInputConfiguration = qi_from_outer(f.outer);
    let auxrt: IApoAuxiliaryInputRT = qi_from_outer(f.outer);
    let reference = APO_CONNECTION_DESCRIPTOR {
        Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
        pBuffer: 0,
        u32MaxFrameCount: BLOCK as u32,
        pFormat: ManuallyDrop::new(Some(FakeMediaType::float32(1, RATE as u32))),
        u32Signature: 0,
    };
    unsafe { aux.AddAuxiliaryInput(1, &[], &reference) }.expect("reference");
    lock(&f, &FakeMediaType::float32(channels as u32, RATE as u32));
    let hb = wait_capture_heartbeat(&f.store_state, |_| true);
    assert_eq!(hb.state, ApoAckState::Processing);

    let mut hash = FNV_START;
    let latency = unsafe { f.apo.GetLatency() }.expect("latency");
    fnv(&mut hash, &latency.to_le_bytes());

    let mut noise = 0x1234_5678_9abc_def0_u64;
    let mut far = vec![0.0_f32; ECHO_FRAMES];
    let mut tone = 0.0_f32;
    let mut input = vec![0.0_f32; BLOCK * channels];
    let mut output = vec![0.0_f32; BLOCK * channels];
    for block in 0..BLOCKS {
        crossfx_apo_set_fake_qpc_seconds(1_000.0 + (block + 1) as f64 * 0.01);
        let start = far.len();
        // The far end pauses now and then, and the voice is there in two thirds of the blocks.
        let far_gain = if block % 40 < 25 { 0.3 } else { 0.0 };
        let voice_gain = if block % 60 < 40 { 0.25 } else { 0.0 };
        far.extend((0..BLOCK).map(|_| far_gain * synth_noise(&mut noise)));
        let packet = APO_CONNECTION_PROPERTY {
            pBuffer: far[start..].as_ptr() as usize,
            u32ValidFrameCount: BLOCK as u32,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: 0,
        };
        unsafe { auxrt.AcceptInput(1, &raw const packet) };
        for frame in 0..BLOCK {
            // A 200 Hz sawtooth: harmonics up to where every band of the equalizer is.
            tone += 200.0 / RATE as f32;
            if tone >= 1.0 {
                tone -= 2.0;
            }
            let echo = 0.2 * far[start + frame - ECHO_FRAMES];
            let sample = voice_gain * tone + 0.01 * synth_noise(&mut noise) + echo;
            for (channel, slot) in input[frame * channels..][..channels].iter_mut().enumerate() {
                *slot = if channel == 0 { sample } else { 0.625 * sample };
            }
        }
        let flags = run_block(&f, &input, &mut output, BLOCK as u32, BUFFER_VALID);
        assert_eq!(flags, BUFFER_VALID);
        for sample in &output {
            fnv(&mut hash, &sample.to_bits().to_le_bytes());
        }
    }
    assert!(
        output.iter().any(|&sample| sample != 0.0),
        "the case processed something"
    );
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    unsafe { aux.RemoveAuxiliaryInput(1) }.expect("remove reference");
    drop((aux, auxrt, ManuallyDrop::into_inner(reference.pFormat)));
    let outer = f.outer;
    drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
    unsafe { outer_release(outer.cast::<c_void>()) };
    hash
}

#[test]
fn the_sound_at_48_khz_is_that_of_1_2_2_to_the_bit() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled().with_fake_clock(1_000.0);
    const EP: &str = "{0.0.1.00000000}.{f2000000-0001-4111-8111-111111111111}";
    let mut now = [[0_u64; 2]; 4];
    for (hashes, (_, params, echo_cancel)) in now.iter_mut().zip(CASES) {
        for (slot, channels) in hashes.iter_mut().zip([1, 2]) {
            *slot = hash_of(EP, channels, params(), echo_cancel);
        }
    }
    // Every setting is heard: a case that did nothing would pass whatever the chain did.
    for (index, hashes) in now.iter().enumerate() {
        assert!(
            now[..index].iter().all(|other| other != hashes),
            "{} sounds like a case before it",
            CASES[index].0
        );
    }
    let maths = platform_maths();
    if maths != GOLDEN_MATHS {
        assert!(
            std::env::var_os("CROSSFX_REQUIRE_GOLDEN").is_none(),
            "CROSSFX_REQUIRE_GOLDEN is set, and the hashes of 1.2.2 cannot be compared here: \
             maths {maths:#018x}, taken with {GOLDEN_MATHS:#018x}"
        );
        println!(
            "NOT COMPARED with 1.2.2: this processor or C runtime rounds differently \
             (maths {maths:#018x}, taken with {GOLDEN_MATHS:#018x}); hashes here: {now:#018x?}"
        );
        return;
    }
    for ((hashes, golden), (name, _, _)) in now.iter().zip(&GOLDEN).zip(CASES) {
        assert_eq!(hashes, golden, "{name}: 1 and 2 channels, against 1.2.2");
    }
    println!("COMPARED with 1.2.2: {} cases, the same bits", CASES.len());
}
