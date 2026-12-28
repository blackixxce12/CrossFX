//! Fixed independent wire vectors of the APO protocol (design rev 4 T-A1): the 372-byte control
//! blob, the 80-byte heartbeat and the 80-byte meters are built byte by byte from the frozen
//! table here (never through the encoder), decoded and re-encoded back to the same bytes.

use crossfx_core::Effect;
use crossfx_core::apo::*;
use crossfx_core::messages::{DspCompat, DspParams, ModeReverb};

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put_f32(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// The complete 372-byte v1.0 blob, written by hand in the frozen field order.
fn fixed_blob_bytes() -> Vec<u8> {
    let mut out = Vec::with_capacity(372);
    // Header: magic, major, minor, length, reserved.
    out.extend_from_slice(b"CFXA");
    put_u16(&mut out, 1);
    put_u16(&mut out, 0);
    put_u32(&mut out, 356);
    put_u32(&mut out, 0);
    // Body: engaged, generation, renewed_at, lease_ms, reset_filter_seq, events[8].
    out.push(1);
    put_u32(&mut out, 42);
    put_u64(&mut out, 0x01DB_B4A5_0000_0000);
    put_u32(&mut out, 10_000);
    put_u64(&mut out, 9);
    let mut events = [0_u32; 8];
    events[0] = 7;
    events[3] = 3;
    for slot in events {
        put_u32(&mut out, slot);
    }
    // Flags: power, mute, eq_on, num_bands, compat, reverb tag, strength.
    out.push(1);
    out.push(0);
    out.push(1);
    out.push(2);
    out.push(1);
    out.push(1);
    out.push(65);
    // effects[Effect::COUNT]: 10.0%, 25.0%, 50.0%, 75.0%, 100.0%.
    for value in [0.1_f32, 0.25, 0.5, 0.75, 1.0] {
        put_f32(&mut out, value);
    }
    assert_eq!(
        out.len(),
        16 + 1 + 4 + 8 + 4 + 8 + 32 + 7 + Effect::COUNT * 4
    );
    // band_center_hz[32]: first two live, the rest zero padding.
    for index in 0..32 {
        let hz = match index {
            0 => 62.5_f32,
            1 => 1_000.0,
            _ => 0.0,
        };
        put_f32(&mut out, hz);
    }
    // band_boost_db[32]: first two live, the rest zero padding.
    for index in 0..32 {
        let boost = match index {
            0 => -3.5_f32,
            1 => 5.0,
            _ => 0.0,
        };
        put_f32(&mut out, boost);
    }
    put_f32(&mut out, 1.5); // filter_q
    put_f32(&mut out, -3.5); // master_gain_db
    put_f32(&mut out, 2.0); // balance
    put_f32(&mut out, 3.5); // volume_leveling_db
    assert_eq!(out.len(), 372);
    out
}

#[test]
fn fixed_372_byte_blob_decodes_and_re_encodes_to_the_same_wire() {
    let bytes = fixed_blob_bytes();
    let decoded = decode_apo_blob(&bytes).expect("fixed vector decodes");
    assert!(decoded.engaged);
    assert_eq!(decoded.generation, 42);
    assert_eq!(decoded.renewed_at, 0x01DB_B4A5_0000_0000);
    assert_eq!(decoded.lease_ms, 10_000);
    assert_eq!(decoded.reset_filter_seq, 9);
    assert_eq!(decoded.events[0], 7);
    assert_eq!(decoded.events[3], 3);
    let mut params = DspParams {
        power: true,
        mute: false,
        eq_on: true,
        num_bands: 2,
        compat: DspCompat::Windows,
        mode_reverb: ModeReverb::Hall { strength: 65 },
        effects: [0.1, 0.25, 0.5, 0.75, 1.0],
        filter_q: 1.5,
        master_gain_db: -3.5,
        balance: 2.0,
        volume_leveling_db: 3.5,
        ..DspParams::default()
    };
    params.band_center_hz = [0.0; 32];
    params.band_center_hz[0] = 62.5;
    params.band_center_hz[1] = 1_000.0;
    params.band_boost_db = [0.0; 32];
    params.band_boost_db[0] = -3.5;
    params.band_boost_db[1] = 5.0;
    assert_eq!(decoded.params, params);
    let reencoded = encode_apo_blob(&decoded);
    assert_eq!(reencoded.len(), 372);
    assert_eq!(reencoded, bytes, "frozen field order must not change");
}

/// The complete 1160-byte v1.2 blob, written by hand in the frozen field order.
#[test]
fn fixed_1160_byte_blob_with_stages_decodes_and_re_encodes_to_the_same_wire() {
    use crossfx_core::calibration::{
        FilterKind, HearingSpec, Listening, MeasureKind, Position, ProbeSound, ProfileFilter,
        ProfileSpec, ResponseFilter, ResponseSpec, RoomCut, RoomSpec, SpeakerSpec, TimingSpec,
    };
    let mut out = fixed_blob_bytes();
    out[6..8].copy_from_slice(&2_u16.to_le_bytes());
    out[8..12].copy_from_slice(&1144_u32.to_le_bytes());
    out.extend_from_slice(&[0; 32]); // the reverb slot, unused by the Hall
    // Flags: soft stop, profile, speakers, timing, room, preview, swap, test sound, hearing,
    // response, the hearing check compared.
    put_u32(&mut out, 0b1111_1101_1111);
    out.extend_from_slice(&[2, 0, 0, 0]);
    put_f32(&mut out, -5.5);
    for index in 0..20 {
        let (kind, fc, gain, q) = match index {
            0 => (1, 90.0, 4.5, 0.7),
            1 => (2, 9_000.0, -2.0, 0.75),
            _ => (0, 1_000.0, 0.0, 1.0),
        };
        out.extend_from_slice(&[kind, 0, 0, 0]);
        put_f32(&mut out, fc);
        put_f32(&mut out, gain);
        put_f32(&mut out, q);
    }
    put_u32(&mut out, 1 << 2); // FR inverted
    for index in 0..13 {
        put_f32(&mut out, if index == 1 { -1.5 } else { 0.0 });
    }
    for index in 0..13 {
        put_f32(&mut out, if index == 4 { 2.5 } else { 0.0 });
    }
    out.extend_from_slice(&[1, 0, 0, 0]);
    for index in 0..6 {
        let cut = if index == 0 {
            [63.0, -4.5, 5.0]
        } else {
            [100.0, 0.0, 1.0]
        };
        for value in cut {
            put_f32(&mut out, value);
        }
    }
    put_u32(&mut out, 17); // the window's generation
    put_u64(&mut out, 0x01DC_0102_0304_0506); // id
    out.extend_from_slice(&[4, 0, 0, 1, 3, 2, 3, 0]);
    put_f32(&mut out, -18.5); // the device's volume
    out.extend_from_slice(&[0; 8]);
    for index in 0..14 {
        put_f32(&mut out, if index == 13 { 4.5 } else { 0.5 });
    }
    for side in 0..2_u8 {
        out.extend_from_slice(&[1 - side, 0, 0, 0]);
        for index in 0..6 {
            let filter = if side == 0 && index == 0 {
                [2_500.0, -3.5, 0.75]
            } else {
                [1_000.0, 0.0, 1.0]
            };
            for value in filter {
                put_f32(&mut out, value);
            }
        }
    }
    assert_eq!(out.len(), 1160);

    let decoded = decode_apo_blob(&out).expect("fixed vector decodes");
    let filter = |kind, fc, gain_db, q| ProfileFilter {
        kind,
        fc,
        gain_db,
        q,
    };
    let calibration = decoded.stages.calibration;
    assert!(decoded.stages.soft_stop && calibration.preview && !calibration.compare);
    assert_eq!(
        calibration.profile,
        ProfileSpec::new(
            &[
                filter(FilterKind::LowShelf, 90.0, 4.5, 0.7),
                filter(FilterKind::HighShelf, 9_000.0, -2.0, 0.75),
            ],
            -5.5
        )
    );
    let mut speakers = SpeakerSpec {
        swap_front: true,
        ..SpeakerSpec::NEUTRAL
    };
    speakers.invert[Position::FrontRight.index()] = true;
    speakers.levels_db[Position::FrontLeft.index()] = -1.5;
    assert_eq!(calibration.speakers, Some(speakers));
    let mut timing = TimingSpec::NEUTRAL;
    timing.delays_ms[Position::Lfe.index()] = 2.5;
    assert_eq!(calibration.timing, Some(timing));
    assert_eq!(
        calibration.room,
        RoomSpec::new(&[RoomCut {
            fc: 63.0,
            gain_db: -4.5,
            q: 5.0
        }])
    );
    assert!(calibration.compare_hearing);
    let mut right = [0.5; 7];
    right[6] = 4.5;
    assert_eq!(calibration.hearing, HearingSpec::new([0.5; 7], right));
    assert_eq!(
        calibration.response,
        ResponseSpec::new(
            &[ResponseFilter {
                fc: 2_500.0,
                gain_db: -3.5,
                q: 0.75
            }],
            &[]
        )
    );
    assert_eq!(
        decoded.stages.probe,
        Some(ApoProbeArm {
            id: 0x01DC_0102_0304_0506,
            generation: 17,
            sound: ProbeSound::Measure(MeasureKind::Timing {
                channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None]
            }),
            listening: Listening::Speakers,
            step: 3,
            volume_db: -18.5,
        })
    );
    assert_eq!(encode_apo_blob(&decoded), out);
}

#[test]
fn fixed_80_byte_heartbeat_and_meters_decode_at_their_documented_offsets() {
    let mut heartbeat = Vec::with_capacity(80);
    heartbeat.extend_from_slice(b"CFXK");
    put_u32(&mut heartbeat, 1); // schema
    put_u32(&mut heartbeat, 0x1234); // pid
    put_u32(&mut heartbeat, 9); // lock_serial
    put_u32(&mut heartbeat, 0); // mode
    put_u32(&mut heartbeat, 42); // applied_generation
    put_u16(&mut heartbeat, 1); // applied_major
    put_u16(&mut heartbeat, 0); // applied_minor
    put_u32(&mut heartbeat, 1); // state = Processing
    put_u32(&mut heartbeat, 48_000);
    put_u32(&mut heartbeat, 2);
    put_u16(&mut heartbeat, 0); // known_minor: zero before 1.3.0
    put_u16(&mut heartbeat, 0); // reserved
    put_u64(&mut heartbeat, 960_000); // frames_total
    put_u64(&mut heartbeat, 480_000); // processed_frames
    put_u64(&mut heartbeat, 134_000_000_000_000_000); // written_at
    put_u64(&mut heartbeat, 432_000); // budget_left_frames
    put_u32(&mut heartbeat, 0); // channel_mask: zero before 1.3.0
    assert_eq!(heartbeat.len(), 80);
    let hb = decode_apo_heartbeat(&heartbeat).expect("heartbeat decodes");
    assert_eq!(hb.pid, 0x1234);
    assert_eq!(hb.lock_serial, 9);
    assert_eq!(hb.mode, 0);
    assert_eq!(hb.applied_generation, 42);
    assert_eq!(hb.applied_major, 1);
    assert_eq!(hb.applied_minor, 0);
    assert_eq!(hb.state, ApoAckState::Processing);
    assert_eq!(hb.sample_rate, 48_000);
    assert_eq!(hb.channels, 2);
    assert_eq!(hb.frames_total, 960_000);
    assert_eq!(hb.processed_frames, 480_000);
    assert_eq!(hb.written_at, 134_000_000_000_000_000);
    assert_eq!(hb.budget_left_frames, 432_000);
    assert_eq!((hb.known_minor, hb.channel_mask), (0, 0));
    assert_eq!(encode_apo_heartbeat(&hb).as_slice(), heartbeat.as_slice());
    heartbeat[40] = 2;
    heartbeat[76..80].copy_from_slice(&0x3F_u32.to_le_bytes());
    let newer = decode_apo_heartbeat(&heartbeat).expect("heartbeat decodes");
    assert_eq!((newer.known_minor, newer.channel_mask), (2, 0x3F));
    assert_eq!(
        encode_apo_heartbeat(&newer).as_slice(),
        heartbeat.as_slice()
    );

    let mut meters = Vec::with_capacity(80);
    meters.extend_from_slice(b"CFXM");
    put_u32(&mut meters, 1); // schema
    put_u64(&mut meters, 480_000); // frames_processed
    put_u64(&mut meters, 134_000_000_000_000_000); // written_at
    put_u32(&mut meters, 48_000);
    meters.push(1); // active
    meters.extend_from_slice(&[0, 0, 0]); // padding
    put_f32(&mut meters, 0.75);
    put_f32(&mut meters, 0.5);
    for band in 0..10_u32 {
        put_f32(&mut meters, band as f32 / 10.0);
    }
    assert_eq!(meters.len(), 80);
    let decoded = decode_apo_meters(&meters).expect("meters decode");
    assert_eq!(decoded.frames_processed, 480_000);
    assert_eq!(decoded.written_at, 134_000_000_000_000_000);
    assert_eq!(decoded.sample_rate, 48_000);
    assert!(decoded.active);
    assert_eq!(decoded.peak_left, 0.75);
    assert_eq!(decoded.peak_right, 0.5);
    assert_eq!(decoded.spectrum[9], 0.9);
    assert_eq!(encode_apo_meters(&decoded).as_slice(), meters.as_slice());
}

// ---- capture APO protocol (design rev 4 §6.4, W12) ----

use crossfx_core::messages::InputDspParams;
use crossfx_core::{DeEsserMode, DenoiseChannelMode, DenoiseLevel, DereverbLevel, Detection};

fn capture_blob_sample() -> ApoCaptureBlob {
    let mut params = InputDspParams {
        power: true,
        mute: false,
        highpass_hz: 120.0,
        highpass_order: 4,
        rnnoise: true,
        denoise_level: DenoiseLevel::Strong,
        denoise_channels: DenoiseChannelMode::Linked,
        dereverb: DereverbLevel::Light,
        gate_on: true,
        gate_threshold_db: -40.0,
        gate_ratio: 3.0,
        gate_range_db: -20.0,
        gate_attack_ms: 4.0,
        gate_release_ms: 120.0,
        gate_hold_ms: 180.0,
        gate_detection: Detection::Peak,
        vad_gate: true,
        eq_on: true,
        num_bands: 5,
        filter_q: 1.25,
        deesser_on: true,
        deesser_hz: 6000.0,
        deesser_threshold_db: -20.0,
        deesser_mode: DeEsserMode::Adaptive,
        compressor_on: true,
        compressor_threshold_db: -16.0,
        compressor_ratio: 2.5,
        compressor_knee_db: 5.0,
        compressor_attack_ms: 3.0,
        compressor_release_ms: 100.0,
        compressor_detection: Detection::Rms,
        makeup_db: 4.0,
        ceiling_db: -3.0,
        ..InputDspParams::default()
    };
    params.band_center_hz[0] = 80.0;
    params.band_boost_db[0] = -2.0;
    params.denoise_control.max_suppression_db = 40.0;
    params.denoise_control.vad_threshold = 0.2;
    params.denoise_control.voice_preservation = 0.4;
    params.denoise_control.wet_dry = 0.9;
    ApoCaptureBlob {
        engaged: true,
        generation: 77,
        renewed_at: 0x01DB_B4A5_1234_5678,
        lease_ms: APO_LEASE_MS,
        echo_cancel: true,
        params,
        minor: 0,
        meters: false,
        headphones: false,
        budget_frames: 0,
    }
}

/// What an effect of 1.2 and one of 1.3 make of the request for meters, and the reverse.
#[test]
fn a_blob_that_asks_for_meters_is_the_old_one_with_a_tail() {
    let plain = capture_blob_sample();
    let asking = ApoCaptureBlob {
        meters: true,
        ..plain
    };
    let (old, new) = (encode_capture_blob(&plain), encode_capture_blob(&asking));
    // Not asked for: the bytes of 1.2, minor and all.
    assert_eq!((old.len(), &old[6..8]), (390, &[0_u8, 0][..]));
    assert_eq!((new.len(), &new[6..8]), (394, &[1_u8, 0][..]));
    assert_eq!(new[8..12], 378_u32.to_le_bytes());
    // An effect of 1.2 stops reading after the first 374 bytes of the body.
    assert_eq!(new[16..390], old[16..390]);
    let decoded = decode_capture_blob(&new).expect("decodes");
    assert_eq!(decoded, ApoCaptureBlob { minor: 1, ..asking });
    // A tail that is cut off, or that an older minor does not have, asks for nothing.
    let mut cut = new.clone();
    cut.truncate(392);
    cut[8..12].copy_from_slice(&376_u32.to_le_bytes());
    assert!(!decode_capture_blob(&cut).expect("decodes").meters);
    let mut older = new.clone();
    older[6] = 0;
    assert!(!decode_capture_blob(&older).expect("decodes").meters);
    // Bits of a later version do not count as ours.
    let mut later = new;
    later[390] = 0b10;
    assert!(!decode_capture_blob(&later).expect("decodes").meters);
}

/// The word on headphones shares the meters' tail, which an effect of 1.3 reads without it.
#[test]
fn a_blob_that_says_headphones_asks_for_no_meters() {
    let plain = capture_blob_sample();
    let said = ApoCaptureBlob {
        headphones: true,
        ..plain
    };
    let bytes = encode_capture_blob(&said);
    assert_eq!((bytes.len(), bytes[390]), (394, 0b10));
    let decoded = decode_capture_blob(&bytes).expect("decodes");
    assert_eq!(decoded, ApoCaptureBlob { minor: 1, ..said });
    let both = encode_capture_blob(&ApoCaptureBlob {
        meters: true,
        ..said
    });
    let decoded = decode_capture_blob(&both).expect("decodes");
    assert!(decoded.meters && decoded.headphones);
}

#[test]
fn capture_meters_round_trip_and_hold_foreign_values_in_range() {
    let sent = ApoCaptureMeters {
        pid: 7,
        lock_serial: 9,
        written_at: 1_000,
        echo_verdict: EchoVerdict::Removed,
        echo_cancel: true,
        meters: crossfx_core::messages::Meters {
            spectrum: [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9],
            peak_left: 0.5,
            peak_right: 0.25,
            processed_samples: 480_000,
            sample_rate: 48_000,
            active: true,
            gate_reduction_db: 1.0,
            compressor_reduction_db: 2.0,
            deesser_reduction_db: 3.0,
            deesser_running: true,
            denoiser_running: true,
            voice_probability: 0.75,
            input_peak: 0.625,
            input_rms_db: -30.0,
            noise_floor_db: -60.0,
            denoise_reduction_db: 12.0,
            deesser_hz: 5_500.0,
            dereverb_reduction_db: 4.0,
            latency_frames: 1_440,
            ..crossfx_core::messages::Meters::default()
        },
        alignment: CaptureAlignment {
            stamps_used: true,
            mic_age_us: 10_500,
            reference_age_us: -200,
            packets: 1,
            gap_frames: 2,
            late_frames: 3,
            dropped_frames: 4,
            jumps: 5,
            delay_ms: Some(0),
        },
    };
    let bytes = encode_capture_meters(&sent);
    assert_eq!(decode_capture_meters(&bytes), Some(sent));
    // An effect before 1.3.1 leaves the delay's bytes at zero.
    let mut before = bytes;
    before[144..148].fill(0);
    let read = decode_capture_meters(&before).expect("decodes");
    assert_eq!(read.alignment.delay_ms, None);

    assert!(decode_capture_meters(&bytes[..APO_CAPTURE_METERS_LEN - 1]).is_none());
    for at in [0, 4] {
        let mut foreign = bytes;
        foreign[at] ^= 0xFF;
        assert!(decode_capture_meters(&foreign).is_none());
    }
    // Whatever stands in the store, no reading is infinite or not a number.
    for fill in [0xFF_u8, 0x7F] {
        let mut wild = bytes;
        wild[8..].fill(fill);
        let read = decode_capture_meters(&wild).expect("decodes").meters;
        assert!((0.0..=1.0).contains(&read.peak_left) && read.noise_floor_db.is_finite());
        assert!(read.spectrum.iter().all(|band| (0.0..=1.0).contains(band)));
    }

    let age = APO_CAPTURE_METERS_MAX_AGE_TICKS;
    assert!(sent.fresh_at(1_000) && sent.fresh_at(1_000 + age));
    assert!(!sent.fresh_at(999) && !sent.fresh_at(1_001 + age));
    assert!(!ApoCaptureMeters::default().fresh_at(0));
}

#[test]
fn fixed_390_byte_capture_blob_round_trips_and_every_field_is_on_the_wire() {
    let blob = capture_blob_sample();
    let encoded = encode_capture_blob(&blob);
    assert_eq!(encoded.len(), 16 + APO_CAPTURE_BLOB_BODY_LEN_V1_0);
    assert_eq!(encoded.len(), 390);
    assert_eq!(&encoded[0..4], b"CFXC");
    assert_eq!(encoded[4..6], [1, 0]);
    assert_eq!(encoded[8..12], (374_u32).to_le_bytes());
    let decoded = decode_capture_blob(&encoded).expect("decodes");
    assert_eq!(decoded, blob);

    let base = encode_capture_blob(&blob);
    type Mutation = (&'static str, Box<dyn Fn(&mut InputDspParams)>);
    let mutations: Vec<Mutation> = vec![
        ("power", Box::new(|p| p.power = false)),
        ("mute", Box::new(|p| p.mute = true)),
        ("highpass_hz", Box::new(|p| p.highpass_hz = 90.0)),
        ("highpass_order", Box::new(|p| p.highpass_order = 2)),
        ("rnnoise", Box::new(|p| p.rnnoise = false)),
        (
            "denoise_level",
            Box::new(|p| p.denoise_level = DenoiseLevel::Medium),
        ),
        (
            "denoise_channels",
            Box::new(|p| p.denoise_channels = DenoiseChannelMode::Mono),
        ),
        (
            "denoise_control",
            Box::new(|p| p.denoise_control.wet_dry = 0.5),
        ),
        ("dereverb", Box::new(|p| p.dereverb = DereverbLevel::Off)),
        ("gate_on", Box::new(|p| p.gate_on = false)),
        ("gate_threshold", Box::new(|p| p.gate_threshold_db = -30.0)),
        ("gate_ratio", Box::new(|p| p.gate_ratio = 4.0)),
        ("gate_range", Box::new(|p| p.gate_range_db = -10.0)),
        ("gate_attack", Box::new(|p| p.gate_attack_ms = 7.0)),
        ("gate_release", Box::new(|p| p.gate_release_ms = 90.0)),
        ("gate_hold", Box::new(|p| p.gate_hold_ms = 220.0)),
        (
            "gate_detection",
            Box::new(|p| p.gate_detection = Detection::Rms),
        ),
        ("vad_gate", Box::new(|p| p.vad_gate = false)),
        ("eq_on", Box::new(|p| p.eq_on = false)),
        ("num_bands", Box::new(|p| p.num_bands = 10)),
        ("band_center", Box::new(|p| p.band_center_hz[1] = 200.0)),
        ("band_boost", Box::new(|p| p.band_boost_db[1] = 3.0)),
        ("filter_q", Box::new(|p| p.filter_q = 2.0)),
        ("deesser_on", Box::new(|p| p.deesser_on = false)),
        ("deesser_hz", Box::new(|p| p.deesser_hz = 5500.0)),
        (
            "deesser_threshold",
            Box::new(|p| p.deesser_threshold_db = -18.0),
        ),
        (
            "deesser_mode",
            Box::new(|p| p.deesser_mode = DeEsserMode::Classic),
        ),
        ("compressor_on", Box::new(|p| p.compressor_on = false)),
        (
            "compressor_threshold",
            Box::new(|p| p.compressor_threshold_db = -14.0),
        ),
        ("compressor_ratio", Box::new(|p| p.compressor_ratio = 3.0)),
        ("compressor_knee", Box::new(|p| p.compressor_knee_db = 8.0)),
        (
            "compressor_attack",
            Box::new(|p| p.compressor_attack_ms = 5.0),
        ),
        (
            "compressor_release",
            Box::new(|p| p.compressor_release_ms = 150.0),
        ),
        (
            "compressor_detection",
            Box::new(|p| p.compressor_detection = Detection::Peak),
        ),
        ("makeup", Box::new(|p| p.makeup_db = 6.0)),
        ("ceiling", Box::new(|p| p.ceiling_db = -1.0)),
    ];
    for (name, mutate) in mutations {
        let mut b = blob;
        mutate(&mut b.params);
        assert_ne!(encode_capture_blob(&b), base, "{name} must change the wire");
    }
    let mut b = blob;
    b.echo_cancel = false;
    assert_ne!(encode_capture_blob(&b), base);
    let mut b = blob;
    b.generation += 1;
    assert_ne!(encode_capture_blob(&b), base);
    let mut b = blob;
    b.renewed_at += 1;
    assert_ne!(encode_capture_blob(&b), base);
    let mut b = blob;
    b.lease_ms = 20_000;
    assert_ne!(encode_capture_blob(&b), base);
}

#[test]
fn capture_blob_fail_closed_rules_and_hostile_bytes() {
    let good = encode_capture_blob(&capture_blob_sample());
    // Wrong magic/major: CFXM (render meters), CFXA (render blob) and CFXC major 2 never decode.
    let mut wrong = good.clone();
    wrong[0..4].copy_from_slice(b"CFXM");
    assert!(decode_capture_blob(&wrong).is_none());
    let mut wrong = good.clone();
    wrong[0..4].copy_from_slice(b"CFXA");
    assert!(decode_capture_blob(&wrong).is_none());
    let mut other_major = good.clone();
    other_major[4..6].copy_from_slice(&2_u16.to_le_bytes());
    assert!(decode_capture_blob(&other_major).is_none());
    assert!(decode_capture_blob(&good[..390]).is_some());
    assert!(decode_capture_blob(&good[..389]).is_none());
    let mut shorter = good.clone();
    shorter[8..12].copy_from_slice(&10_u32.to_le_bytes());
    assert!(decode_capture_blob(&shorter).is_none());
    let mut longer = good.clone();
    longer.push(0);
    assert!(
        decode_capture_blob(&longer).is_some(),
        "length caps the body"
    );
    let mut newer = good.clone();
    newer[6..8].copy_from_slice(&3_u16.to_le_bytes());
    newer.extend_from_slice(&[0xAA; 8]);
    newer[8..12].copy_from_slice(&(374_u32 + 8).to_le_bytes());
    let d = decode_capture_blob(&newer).expect("known prefix");
    assert_eq!(d.minor, 3);
    assert_eq!(d.generation, 77);

    // Lease rules: zero/future/out-of-range stale; engaged with power=false disowns.
    let ft = 0x01DB_B4A5_1234_5678_u64;
    let mut blob = capture_blob_sample();
    assert!(blob.effective_engaged(ft));
    assert!(blob.effective_engaged(ft + 10_000 * 10_000));
    assert!(!blob.effective_engaged(ft + 10_000 * 10_000 + 1));
    assert!(!blob.effective_engaged(ft - 1), "future stamp stale");
    blob.renewed_at = 0;
    assert!(!blob.effective_engaged(ft));
    blob.renewed_at = ft;
    blob.lease_ms = 0;
    assert!(!blob.effective_engaged(ft));
    blob.lease_ms = 500;
    assert!(!blob.effective_engaged(ft));
    blob.lease_ms = APO_LEASE_MS;
    blob.params.power = false;
    assert!(
        !blob.effective_engaged(ft),
        "engaged with power=false is disengaged"
    );
    let published = blob.published_at(ft, 48_000);
    assert!(!published.engaged);
    assert_eq!(published.budget_frames, 0);

    // Hostile bytes: every byte flip and every truncated length never panics; unknown enum bytes
    // decode to defaults and non-finite floats sanitise.
    for index in 0..good.len() {
        let mut mutated = good.clone();
        mutated[index] ^= 0xFF;
        let _ = decode_capture_blob(&mutated);
    }
    for len in 0..=420_usize {
        let mut bytes = vec![0_u8; len];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37);
        }
        if len >= 16 {
            bytes[0..4].copy_from_slice(b"CFXC");
            bytes[4..6].copy_from_slice(&1_u16.to_le_bytes());
            let body = (len - 16).min(u32::MAX as usize) as u32;
            bytes[8..12].copy_from_slice(&body.to_le_bytes());
        }
        let _ = decode_capture_blob(&bytes);
    }
    let mut hostile = good.clone();
    // Unknown enum bytes -> default (Medium / Independent / Off / Classic / Rms).
    hostile[42] = 250; // denoise_level
    hostile[43] = 251; // denoise_channels
    hostile[60] = 252; // dereverb
    let decoded = decode_capture_blob(&hostile).expect("container valid");
    assert_eq!(decoded.params.denoise_level, DenoiseLevel::Medium);
    assert_eq!(
        decoded.params.denoise_channels,
        DenoiseChannelMode::Independent
    );
    assert_eq!(decoded.params.dereverb, DereverbLevel::Off);
}

#[test]
fn fixed_620_byte_capture_heartbeat_decodes_at_documented_offsets_and_rules() {
    let mut hb = ApoCaptureHeartbeat {
        pid: 0x1234,
        lock_serial: 9,
        mode: 0,
        applied_generation: 42,
        applied_major: 1,
        applied_minor: 0,
        state: ApoAckState::Processing,
        sample_rate: 48_000,
        channels: 1,
        echo_cancel: true,
        cap_held: true,
        echo_verdict: EchoVerdict::Removed,
        reference_len: 0,
        reference_id: [0; 260],
        ref_rate: 48_000,
        ref_channels: 1,
        ref_packets: 6000,
        frames_total: 960_000,
        processed_frames: 480_000,
        written_at: 134_000_000_000_000_000,
        budget_left_frames: 432_000,
    };
    hb.set_reference_id("{0.0.0.00000000}.{037f540c-dc06-42f2-a847-a3e6e11ddf5e}");
    let bytes = encode_capture_heartbeat(&hb);
    assert_eq!(bytes.len(), APO_CAPTURE_HEARTBEAT_LEN);
    assert_eq!(bytes.len(), 620);
    assert_eq!(&bytes[0..4], b"CFXJ");
    assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 1);
    assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 0x1234);
    let decoded = decode_capture_heartbeat(&bytes).expect("decodes");
    assert_eq!(decoded, hb);
    assert_eq!(decoded.reference_id_text(), hb.reference_id_text());
    assert!(decoded.fresh_at(hb.written_at));
    assert!(decoded.fresh_at(hb.written_at + 50_000_000));
    assert!(!decoded.fresh_at(hb.written_at + 50_000_001));
    assert!(!decoded.fresh_at(hb.written_at - 1));
    assert!(decoded.processing_at_mode(hb.written_at, 0));
    let mut not_done = hb;
    not_done.state = ApoAckState::PassThrough;
    assert!(!not_done.processing_at_mode(hb.written_at, 0));

    // Wrong length/magic/schema/state -> None or safe default; hostile bytes never panic.
    assert!(decode_capture_heartbeat(&bytes[..619]).is_none());
    let mut bad = bytes;
    bad[0] = 0;
    assert!(decode_capture_heartbeat(&bad).is_none());
    let mut bad = bytes;
    bad[4] = 9;
    assert!(decode_capture_heartbeat(&bad).is_none());
    let mut schema = bytes;
    schema[4..8].copy_from_slice(&2_u32.to_le_bytes());
    assert!(decode_capture_heartbeat(&schema).is_none());
    let mut state = bytes;
    state[28..32].copy_from_slice(&999_u32.to_le_bytes());
    assert_eq!(
        decode_capture_heartbeat(&state).map(|h| h.state),
        Some(ApoAckState::PassThrough)
    );
    let mut verdict = bytes;
    verdict[44..48].copy_from_slice(&77_u32.to_le_bytes());
    assert_eq!(
        decode_capture_heartbeat(&verdict).map(|h| h.echo_verdict),
        Some(EchoVerdict::Unknown)
    );
    for i in 0..bytes.len() {
        let mut mutated = bytes;
        mutated[i] ^= 0xFF;
        let _ = decode_capture_heartbeat(&mutated);
    }
    // Communication-only state 6 and mode list helper.
    let mut state = bytes;
    state[28..32].copy_from_slice(&6_u32.to_le_bytes());
    assert_eq!(
        decode_capture_heartbeat(&state).map(|h| h.state),
        Some(ApoAckState::ReferenceFormat)
    );
    assert_eq!(
        capture_mode_list(MicApo::Default),
        vec![MODE_DEFAULT.to_owned()]
    );
    assert_eq!(
        capture_mode_list(MicApo::CommunicationsOnly),
        vec![MODE_DEFAULT.to_owned(), MODE_COMMUNICATIONS.to_owned()]
    );
    assert!(capture_mode_list(MicApo::None).is_empty());
    assert!(mic_apo_processes(MODE_DEFAULT_U128, MicApo::Default));
    assert!(!mic_apo_processes(
        MODE_COMMUNICATIONS_U128,
        MicApo::Default
    ));
    assert!(mic_apo_processes(MODE_RAW_U128, MicApo::Default));
    assert!(!mic_apo_processes(
        MODE_RAW_U128,
        MicApo::CommunicationsOnly
    ));
    assert!(mic_apo_processes(
        MODE_COMMUNICATIONS_U128,
        MicApo::CommunicationsOnly
    ));
    assert!(!mic_apo_processes(
        MODE_DEFAULT_U128,
        MicApo::CommunicationsOnly
    ));
    let _ = hb.ref_rate;
}

#[test]
fn capture_pack_allowlist_and_endpoint_ids_are_exact_and_fail_closed() {
    // Exact allowlist only: vendor names that merely contain the words are rejected; the real
    // Windows 11 association value is accepted by its exact device-id prefix.
    for allowed in [
        "windows_default",
        "windows_default_mic",
        "VoiceClarity",
        "voice_clarity",
        "{96bedf2c-18cb-4a15-b821-5e95ed0fea61}",
        "96bedf2c-18cb-4a15-b821-5e95ed0fea61",
        r"SWD\DRIVERENUM\{96bedf2c-18cb-4a15-b821-5e95ed0fea61}#VocaEffectPack",
        r"swd\driverenum\{96bedf2c-18cb-4a15-b821-5e95ed0fea61}#vocaeffectpack&1&879E6FE&0",
    ] {
        assert!(is_windows_default_mic_pack(allowed), "{allowed:?}");
    }
    for rejected in [
        "",
        "   ",
        "Voice Clarity",
        "Vendor Voice Clarity",
        "Windows Voice Clarity pack",
        r"SWD\DRIVERENUM\{96bedf2c-18cb-4a15-b821-5e95ed0fea61}#VocaEffectPack&",
        r"SWD\DRIVERENUM\{96bedf2c-18cb-4a15-b821-5e95ed0fea61}#VocaEffectPack evil",
        r"OTHER\DRIVERENUM\{96bedf2c-18cb-4a15-b821-5e95ed0fea61}#VocaEffectPack&1",
    ] {
        assert!(!is_windows_default_mic_pack(rejected), "{rejected:?}");
    }

    let guid = "{12345678-1234-4123-8123-123456789abc}";
    let full = format!("{{0.0.1.00000000}}.{guid}");
    assert_eq!(canonical_endpoint_guid(guid).as_deref(), Some(guid));
    assert_eq!(canonical_endpoint_guid(&full).as_deref(), Some(guid));
    assert_eq!(
        canonical_endpoint_guid(&format!("  {full}  ")).as_deref(),
        Some(guid)
    );
    for bad in [
        "",
        guid.trim_matches(&['{', '}'][..]),
        "{not-a-guid}",
        &format!("{{0.0.1.00000000}}.{guid}.extra"),
    ] {
        assert_eq!(canonical_endpoint_guid(bad), None, "{bad:?}");
    }
}

#[test]
fn the_heartbeat_at_work_speaks_for_the_microphone() {
    let now = 1_000_000_000;
    let beat = |mode, state, written_at| {
        Some(ApoCaptureHeartbeat {
            pid: 7,
            mode,
            state,
            written_at,
            ..ApoCaptureHeartbeat::default()
        })
    };
    let (works, idle) = (ApoAckState::Processing, ApoAckState::Disengaged);
    let stale = now - APO_HEARTBEAT_MAX_AGE_TICKS - 1;
    let leading = |default, raw| {
        let both = CaptureHeartbeats { default, raw };
        both.leading(now).map(|heartbeat| heartbeat.mode)
    };
    assert_eq!(leading(None, None), None);
    assert_eq!(leading(beat(0, idle, now), None), Some(0));
    assert_eq!(leading(None, beat(3, idle, now)), Some(3));
    // Both there: the one at work, and the ordinary one where that is no difference.
    assert_eq!(leading(beat(0, idle, now), beat(3, works, now)), Some(3));
    assert_eq!(leading(beat(0, works, now), beat(3, works, now)), Some(0));
    assert_eq!(leading(beat(0, idle, now), beat(3, idle, now)), Some(0));
    // One of them long gone, or both.
    assert_eq!(leading(beat(0, works, stale), beat(3, idle, now)), Some(3));
    assert_eq!(leading(beat(0, idle, now), beat(3, works, stale)), Some(0));
    assert_eq!(
        leading(beat(0, idle, stale), beat(3, works, stale)),
        Some(0)
    );
    let both = CaptureHeartbeats {
        default: beat(0, works, stale),
        raw: beat(3, works, now),
    };
    assert_eq!(both.fresh(now).map(|hb| hb.mode).collect::<Vec<_>>(), [3]);
}

#[test]
fn capture_heartbeat_processing_at_mode_is_mode_aware() {
    let mut hb = ApoCaptureHeartbeat {
        pid: 1,
        written_at: 1_000_000,
        mode: 1,
        state: ApoAckState::Processing,
        ..Default::default()
    };
    assert!(hb.processing_at_mode(1_000_000 + 10, 1));
    assert!(!hb.processing_at_mode(1_000_000 + 10, 0));
    hb.state = ApoAckState::PassThrough;
    assert!(!hb.processing_at_mode(1_000_000 + 10, 1));
}
