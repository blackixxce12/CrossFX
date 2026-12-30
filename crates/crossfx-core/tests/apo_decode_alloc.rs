//! The APO decoders must allocate nothing (rev 4 T-A1: counting allocator): the DLL decodes
//! every blob, heartbeat and meters value inside `audiodg.exe`. This test binary installs a
//! thread-local counting global allocator and asserts zero allocations across valid and invalid
//! inputs.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use crossfx_core::apo::*;
use crossfx_core::calibration::{
    CalibrationSpec, HEARING_BANDS, HearingSpec, Listening, MOST_FILTERS, MOST_ROOM_CUTS,
    ProbeSound, ProfileFilter, ProfileSpec, ResponseSpec, RoomCut, RoomSpec, SpeakerSpec,
    TimingSpec,
};
use crossfx_core::messages::{DspParams, InputDspParams};

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.with(|count| count.set(count.get().wrapping_add(1)));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.with(|count| count.set(count.get().wrapping_add(1)));
        unsafe { System.realloc(ptr, layout, new_size) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCS.with(|count| count.set(count.get().wrapping_add(1)));
        unsafe { System.alloc_zeroed(layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocations<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let before = ALLOCS.with(Cell::get);
    let value = f();
    let after = ALLOCS.with(Cell::get);
    (value, after.saturating_sub(before))
}

#[test]
fn decoding_any_wire_value_allocates_nothing() {
    // Prepare every input before the counting section.
    let blob = encode_apo_blob(&ApoControlBlob {
        engaged: true,
        generation: 7,
        renewed_at: 134_000_000_000_000_000,
        lease_ms: APO_LEASE_MS,
        params: DspParams::default(),
        stages: ApoStages {
            soft_stop: true,
            calibration: CalibrationSpec {
                profile: ProfileSpec::new(&[ProfileFilter::NONE; MOST_FILTERS], -3.0),
                speakers: Some(SpeakerSpec::NEUTRAL),
                timing: Some(TimingSpec::NEUTRAL),
                room: RoomSpec::new(&[RoomCut::NONE; MOST_ROOM_CUTS]),
                hearing: HearingSpec::new([1.0; HEARING_BANDS], [2.0; HEARING_BANDS]),
                response: Some(ResponseSpec::NONE),
                tuning: ProfileSpec::new(&[ProfileFilter::NONE; MOST_FILTERS], -3.0),
                tuning_loudness_db: Some(-6.0),
                compare: true,
                compare_hearing: true,
                compare_tuning: true,
                preview: true,
            },
            probe: Some(ApoProbeArm {
                id: 1,
                generation: 1,
                sound: ProbeSound::Front,
                listening: Listening::Speakers,
                step: 0,
                volume_db: 0.0,
            }),
        },
        ..ApoControlBlob::default()
    });
    let newer = {
        let mut bytes = blob.clone();
        bytes[6..8].copy_from_slice(&9_u16.to_le_bytes());
        bytes[8..12].copy_from_slice(&((APO_BLOB_BODY_LEN_V1_3 + 8) as u32).to_le_bytes());
        bytes.extend_from_slice(&[0xAA; 8]);
        bytes
    };
    let heartbeat = encode_apo_heartbeat(&ApoHeartbeat {
        pid: 1,
        applied_generation: 3,
        state: ApoAckState::Processing,
        sample_rate: 48_000,
        channels: 2,
        written_at: 123,
        budget_left_frames: 480_000,
        ..ApoHeartbeat::default()
    });
    let meters = encode_apo_meters(&ApoMeters {
        frames_processed: 123,
        written_at: 456,
        sample_rate: 48_000,
        active: true,
        peak_left: 0.5,
        peak_right: 0.25,
        spectrum: [0.1; 10],
    });
    let capture_blob = encode_capture_blob(&ApoCaptureBlob {
        engaged: true,
        generation: 7,
        renewed_at: 134_000_000_000_000_000,
        lease_ms: APO_LEASE_MS,
        echo_cancel: true,
        params: InputDspParams::default(),
        ..ApoCaptureBlob::default()
    });
    let capture_hb = encode_capture_heartbeat(&ApoCaptureHeartbeat {
        pid: 1,
        applied_generation: 3,
        state: ApoAckState::Processing,
        sample_rate: 48_000,
        channels: 1,
        written_at: 123,
        budget_left_frames: 480_000,
        ..ApoCaptureHeartbeat::default()
    });
    let bad = vec![0xAA_u8; 4096];

    let ((blob_ok, newer_ok, hb_ok, meters_ok, none_ok, cap_ok), allocs) = allocations(|| {
        let mut blob_ok = 0_u64;
        let mut newer_ok = 0_u64;
        let mut hb_ok = 0_u64;
        let mut meters_ok = 0_u64;
        let mut none_ok = 0_u64;
        let mut cap_ok = 0_u64;
        for _ in 0..64 {
            cap_ok += u64::from(decode_capture_blob(&capture_blob).is_some());
            cap_ok += u64::from(decode_capture_heartbeat(&capture_hb).is_some());
            cap_ok += u64::from(decode_capture_blob(&bad[..200]).is_none());
            cap_ok += u64::from(decode_capture_heartbeat(&bad[..620]).is_none());
            blob_ok += u64::from(decode_apo_blob(&blob).is_some());
            newer_ok += u64::from(decode_apo_blob(&newer).is_some());
            hb_ok += u64::from(decode_apo_heartbeat(&heartbeat).is_some());
            meters_ok += u64::from(decode_apo_meters(&meters).is_some());
            none_ok += u64::from(
                decode_apo_blob(&bad[..512]).is_none()
                    && decode_apo_blob(&bad[..16]).is_none()
                    && decode_apo_blob(&bad[..3]).is_none()
                    && decode_apo_heartbeat(&bad[..79]).is_none()
                    && decode_apo_heartbeat(&bad[..80]).is_none()
                    && decode_apo_meters(&bad[..80]).is_none()
                    && decode_apo_meters(&bad).is_none(),
            );
        }
        (blob_ok, newer_ok, hb_ok, meters_ok, none_ok, cap_ok)
    });
    assert_eq!(allocs, 0, "decode must not allocate inside audiodg");
    assert_eq!(
        (blob_ok, newer_ok, hb_ok, meters_ok, none_ok, cap_ok),
        (64, 64, 64, 64, 64, 256)
    );
}
