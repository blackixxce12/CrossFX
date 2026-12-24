//! The microphone's live meters: written only while the blob asks for them, and from the real
//! watcher thread.

use super::capture_core::finish;
use super::*;
use crossfx_core::apo::{APO_CAPTURE_RAW_METERS_PID, ApoCaptureMeters, decode_capture_meters};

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
