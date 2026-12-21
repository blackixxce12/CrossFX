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
    put_u32(&mut heartbeat, 0); // reserved
    put_u64(&mut heartbeat, 960_000); // frames_total
    put_u64(&mut heartbeat, 480_000); // processed_frames
    put_u64(&mut heartbeat, 134_000_000_000_000_000); // written_at
    put_u64(&mut heartbeat, 432_000); // budget_left_frames
    put_u32(&mut heartbeat, 0); // reserved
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
    assert_eq!(encode_apo_heartbeat(&hb).as_slice(), heartbeat.as_slice());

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
