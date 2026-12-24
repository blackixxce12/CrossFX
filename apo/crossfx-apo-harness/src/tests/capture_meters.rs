//! The microphone's live meters: written only while the blob asks for them, and from the real
//! watcher thread.

use super::capture_core::finish;
use super::*;
use crossfx_core::apo::{
    APO_CAPTURE_RAW_METERS_PID, ApoCaptureMeters, decode_capture_blob, decode_capture_meters,
};

fn blob(meters: bool, mute: bool) -> Vec<u8> {
    encode_capture_blob(&ApoCaptureBlob {
        engaged: true,
        generation: if meters { 12 } else { 11 },
        renewed_at: now_ft(),
        lease_ms: APO_LEASE_MS,
        meters,
        params: InputDspParams {
            power: true,
            mute,
            rnnoise: true,
            gate_on: false,
            ..InputDspParams::default()
        },
        ..ApoCaptureBlob::default()
    })
}

/// Ten milliseconds of noise at a time, about as fast as a microphone gives them.
fn talk(f: &Fixture, blocks: usize) {
    let mut noise = 0x1357_9bdf_0246_8ace_u64;
    for _ in 0..blocks {
        let input: Vec<f32> = (0..480).map(|_| 0.2 * synth_noise(&mut noise)).collect();
        let mut output = [0.0_f32; 480];
        let before = crossfx_apo_thread_allocs();
        run_block(f, &input, &mut output, 480, BUFFER_VALID);
        assert_eq!(crossfx_apo_thread_allocs(), before, "APOProcess allocated");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn read(f: &Fixture, raw: bool) -> Option<ApoCaptureMeters> {
    let state = f.store_state.lock().unwrap();
    let bytes = if raw {
        state.volatile_capture.get(&APO_CAPTURE_RAW_METERS_PID)?
    } else {
        state.volatile_meters.as_ref()?
    };
    Some(decode_capture_meters(bytes).expect("capture meters"))
}

#[test]
fn meters_are_written_only_while_they_are_asked_for() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for (mode, raw, ep) in [
        (
            MODE_DEFAULT,
            false,
            "{0.0.1.00000000}.{f6000000-0001-4111-8111-111111111111}",
        ),
        (
            MODE_RAW,
            true,
            "{0.0.1.00000000}.{f6000000-0002-4111-8111-111111111111}",
        ),
    ] {
        let f = make_capture_fixture(ep, mode, Some(blob(false, false)));
        lock(&f, &f.fmt);
        talk(&f, 30);
        assert_eq!(read(&f, raw), None, "nobody asked");

        f.store_state.lock().unwrap().user_blob = Some(blob(true, false));
        notify_refresh(&f);
        let written = f.store_state.lock().unwrap().heartbeats_written;
        talk(&f, 60);
        let meters = read(&f, raw).expect("meters");
        assert_eq!(read(&f, !raw), None, "in the place of the object's mode");
        assert!(meters.fresh_at(now_ft()));
        assert_eq!(meters.pid, std::process::id());
        let heard = &meters.meters;
        assert!(heard.active && heard.denoiser_running);
        assert!(
            heard.input_peak > 0.1 && heard.input_rms_db > -40.0,
            "{heard:?}"
        );
        assert!(heard.denoise_reduction_db > 1.0, "{heard:?}");
        assert!(
            heard.spectrum.iter().all(|band| (0.0..=1.0).contains(band))
                && heard.spectrum.iter().any(|&band| band > 0.01),
            "the spectrum of what is heard: {:?}",
            heard.spectrum
        );
        assert_eq!(heard.sample_rate, 48_000);
        let latency = unsafe { f.apo.GetLatency() }.expect("latency");
        assert_eq!(i64::from(heard.latency_frames) * 10_000 / 48, latency);
        // The fast looks do not write the heartbeat with them: once a second, and its news.
        let written = f.store_state.lock().unwrap().heartbeats_written - written;
        assert!(written <= 6, "{written} heartbeats in 0.6 s");

        // Nobody asks any more: the last one gets old.
        f.store_state.lock().unwrap().user_blob = Some(blob(false, false));
        notify_refresh(&f);
        talk(&f, 5);
        let last = read(&f, raw).map(|meters| meters.written_at);
        talk(&f, 30);
        assert_eq!(read(&f, raw).map(|meters| meters.written_at), last);
        unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
        finish(f);
    }
}

/// A new lock starts without the meters of the one before it.
#[test]
fn a_silent_lock_does_not_repeat_the_last_ones_meters() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    const EP: &str = "{0.0.1.00000000}.{f6000000-0003-4111-8111-111111111111}";
    let f = make_capture_fixture(EP, MODE_DEFAULT, Some(blob(true, false)));
    lock(&f, &f.fmt);
    talk(&f, 30);
    let first = read(&f, false).expect("meters");
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    f.store_state.lock().unwrap().volatile_meters = None;
    lock(&f, &f.fmt);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(read(&f, false), None);
    talk(&f, 30);
    let second = read(&f, false).expect("meters");
    assert_ne!(first.lock_serial, second.lock_serial);
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    finish(f);
}

/// One stamped packet of 10 ms, its first frame recorded `age` seconds before `now`.
fn stamped(buffer: *const f32, now: f64, age: f64) -> APO_CONNECTION_PROPERTY_V2 {
    let mut frequency = 0_i64;
    unsafe { windows::Win32::System::Performance::QueryPerformanceFrequency(&raw mut frequency) }
        .expect("QPC frequency");
    APO_CONNECTION_PROPERTY_V2 {
        property: APO_CONNECTION_PROPERTY {
            pBuffer: buffer as usize,
            u32ValidFrameCount: 480,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: SIGNATURE_ACP2,
        },
        u64QPCTime: ((now - age) * frequency as f64) as u64,
    }
}

/// N3-2: reference packets that waited for a microphone that was slow to start, or stood still,
/// are too old to use. They must not cost the stream its time stamps for the rest of the lock.
#[test]
fn a_backlog_of_reference_packets_does_not_cost_the_stamps() {
    backlog_keeps_the_stamps(480);
}

/// VB-2: the ring of a reference with large packets has fewer places than the backlog counts
/// (16 here), so that a full ring is a backlog too.
#[test]
fn a_full_ring_of_large_reference_packets_does_not_cost_the_stamps_either() {
    backlog_keeps_the_stamps(30_000);
}

fn backlog_keeps_the_stamps(most_frames: u32) {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    const EP: &str = "{0.0.1.00000000}.{f6000000-0004-4111-8111-111111111111}";
    let _hooks = HooksGuard::watcher_and_context_keys(&[EP]).with_fake_clock(1_000.0);
    let mut wanted = decode_capture_blob(&blob(true, false)).expect("blob");
    wanted.echo_cancel = true;
    let f = make_capture_fixture(EP, MODE_DEFAULT, Some(encode_capture_blob(&wanted)));
    let aux: IApoAuxiliaryInputConfiguration = qi_from_outer(f.outer);
    let auxrt: IApoAuxiliaryInputRT = qi_from_outer(f.outer);
    let reference = APO_CONNECTION_DESCRIPTOR {
        Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
        pBuffer: 0,
        u32MaxFrameCount: most_frames,
        pFormat: ManuallyDrop::new(Some(FakeMediaType::float32(1, 48_000))),
        u32Signature: 0,
    };
    unsafe { aux.AddAuxiliaryInput(1, &[], &reference) }.expect("reference");
    lock(&f, &f.fmt);

    let sound = [0.1_f32; 480];
    let mut output = [0.0_f32; 480];
    let mut now = 1_000.0;
    // Twice: before the microphone's first packet, and in a pause of it.
    for _ in 0..2 {
        for _ in 0..60 {
            now += 0.01;
            crossfx_apo_set_fake_qpc_seconds(now);
            let packet = stamped(sound.as_ptr(), now, 0.012);
            unsafe { auxrt.AcceptInput(1, (&raw const packet).cast()) };
        }
        for _ in 0..30 {
            now += 0.01;
            crossfx_apo_set_fake_qpc_seconds(now);
            let packet = stamped(sound.as_ptr(), now, 0.012);
            let capture = stamped(sound.as_ptr(), now, 0.018);
            let mut made = stamped(output.as_mut_ptr(), now, 0.0);
            let before = crossfx_apo_thread_allocs();
            unsafe {
                auxrt.AcceptInput(1, (&raw const packet).cast());
                let inputs = [(&raw const capture).cast::<APO_CONNECTION_PROPERTY>()];
                let mut outputs = [(&raw mut made).cast::<APO_CONNECTION_PROPERTY>()];
                f.rt.APOProcess(1, inputs.as_ptr(), 1, outputs.as_mut_ptr());
            }
            assert_eq!(crossfx_apo_thread_allocs(), before, "APOProcess allocated");
            std::thread::sleep(Duration::from_millis(10));
        }
        let told = read(&f, false).expect("meters").alignment;
        assert!(told.stamps_used, "{told:?}");
    }
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    unsafe { aux.RemoveAuxiliaryInput(1) }.expect("remove reference");
    drop((aux, auxrt, ManuallyDrop::into_inner(reference.pFormat)));
    finish(f);
}
