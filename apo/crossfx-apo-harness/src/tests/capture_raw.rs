//! Microphone objects of several modes: RAW is processed like DEFAULT where Windows makes an
//! object for it, and each of the two has a heartbeat of its own.

use super::capture_core::{Aux, finish};
use super::*;
use crossfx_core::apo::{APO_CAPTURE_MODE_RAW, APO_CAPTURE_RAW_HEARTBEAT_PID, ApoCaptureHeartbeat};

type Store = Arc<Mutex<StoreState>>;

fn store_with(blob: Vec<u8>) -> Store {
    Arc::new(Mutex::new(StoreState {
        user_blob: Some(blob),
        ..StoreState::default()
    }))
}

fn raw_heartbeat(store: &Store) -> Option<ApoCaptureHeartbeat> {
    let state = store.lock().unwrap();
    let bytes = state.volatile_capture.get(&APO_CAPTURE_RAW_HEARTBEAT_PID)?;
    decode_capture_heartbeat(bytes)
}

fn default_heartbeat(store: &Store) -> Option<ApoCaptureHeartbeat> {
    decode_capture_heartbeat(store.lock().unwrap().volatile_heartbeat.as_deref()?)
}

/// What `blocks` of noise become in an object of `mode`.
fn heard(f: &Fixture, blocks: usize) -> Vec<f32> {
    let mut noise = 0x1357_9bdf_0246_8ace_u64;
    let mut heard = Vec::new();
    for _ in 0..blocks {
        let input: Vec<f32> = (0..480).map(|_| 0.1 * synth_noise(&mut noise)).collect();
        let mut output = [0.0_f32; 480];
        run_block(f, &input, &mut output, 480, BUFFER_VALID);
        heard.extend_from_slice(&output);
    }
    heard
}

#[test]
fn a_raw_stream_is_processed_like_an_ordinary_one() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled();
    const EP: &str = "{0.0.1.00000000}.{f5000000-0001-4111-8111-111111111111}";
    // With echo cancelling asked for, which RAW streams get no reference for: no fault.
    for echo_cancel in [false, true] {
        let mut sounds = Vec::new();
        for mode in [MODE_DEFAULT, MODE_RAW] {
            // The sounds are compared without the canceller, which runs without a reference in
            // the ordinary mode, as one may come yet.
            let asked = echo_cancel && mode == MODE_RAW;
            let f = make_capture_fixture(EP, mode, Some(capture_blob_bytes(asked)));
            lock(&f, &f.fmt);
            assert!(unsafe { f.apo.GetLatency() }.expect("latency") > 0);
            let store = Arc::clone(&f.store_state);
            let hb = if mode == MODE_RAW {
                assert_eq!(default_heartbeat(&store), None);
                raw_heartbeat(&store).expect("the RAW object's heartbeat")
            } else {
                assert_eq!(raw_heartbeat(&store), None);
                default_heartbeat(&store).expect("heartbeat")
            };
            let code = if mode == MODE_RAW {
                APO_CAPTURE_MODE_RAW
            } else {
                0
            };
            assert_eq!((hb.state, hb.mode), (ApoAckState::Processing, code));
            if mode == MODE_RAW {
                assert!(!hb.echo_cancel && !hb.cap_held);
            }
            sounds.push(heard(&f, 40));
            unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
            finish(f);
        }
        assert!(sounds[0].iter().any(|sample| *sample != 0.0));
        assert!(sounds[0] == sounds[1], "the same voice chain");
    }
}

#[test]
fn a_raw_stream_with_a_reference_cancels_echo() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled();
    const EP: &str = "{0.0.1.00000000}.{f5000000-0002-4111-8111-111111111111}";
    let f = make_capture_fixture(EP, MODE_RAW, Some(capture_blob_bytes(true)));
    let aux = Aux::of(&f);
    aux.add(1, &[], &FakeMediaType::float32(1, 48_000))
        .expect("reference");
    lock(&f, &f.fmt);
    let hb = raw_heartbeat(&f.store_state).expect("heartbeat");
    assert_eq!(hb.state, ApoAckState::Processing);
    assert!(hb.echo_cancel && hb.cap_held);
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    aux.remove(1);
    drop(aux);
    finish(f);
}

/// Three streams of one microphone at once. The object that only passes sound through used to
/// write its heartbeat over the processing one's when Windows told it of a settings change.
#[test]
fn objects_of_several_modes_do_not_hide_each_other() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled();
    const EP: &str = "{0.0.1.00000000}.{f5000000-0003-4111-8111-111111111111}";
    let store = store_with(capture_blob_bytes(false));
    let on = |mode| {
        let f = make_capture_fixture_on(EP, Arc::clone(&store), Vec::new(), mode);
        lock(&f, &f.fmt);
        f
    };
    let ordinary = on(MODE_DEFAULT);
    let raw = on(MODE_RAW);
    let call = on(MODE_COMMUNICATIONS);
    for f in [&raw, &ordinary, &call] {
        notify_refresh(f);
    }
    let of_ordinary = default_heartbeat(&store).expect("heartbeat");
    let of_raw = raw_heartbeat(&store).expect("heartbeat");
    assert_eq!((of_ordinary.mode, of_raw.mode), (0, APO_CAPTURE_MODE_RAW));
    for hb in [of_ordinary, of_raw] {
        assert_eq!(hb.state, ApoAckState::Processing);
    }
    assert_ne!(of_ordinary.lock_serial, of_raw.lock_serial);

    // The end of one is not the end of the other.
    unsafe { raw.cfg.UnlockForProcess() }.expect("unlock");
    assert_ne!(
        raw_heartbeat(&store).expect("last heartbeat").state,
        ApoAckState::Processing
    );
    assert_eq!(default_heartbeat(&store), Some(of_ordinary));
    for f in [ordinary, call] {
        unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
        drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
        unsafe { outer_release(f.outer.cast::<c_void>()) };
    }
    finish(raw);
}
