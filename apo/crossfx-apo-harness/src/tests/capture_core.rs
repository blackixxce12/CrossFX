//! The microphone object's core: review findings of 1.2.x and what 1.3.0 added.

use super::*;
use windows::Win32::Media::Audio::Apo::APOERR_FORMAT_NOT_SUPPORTED;

/// What the interfaces of one capture object need for a locked run with a reference stream.
pub(super) struct Aux {
    cfg: IApoAuxiliaryInputConfiguration,
}

impl Aux {
    pub(super) fn of(f: &Fixture) -> Self {
        Self {
            cfg: qi_from_outer(f.outer),
        }
    }

    pub(super) fn add(
        &self,
        id: u32,
        data: &[u8],
        fmt: &IAudioMediaType,
    ) -> windows_core::Result<()> {
        let desc = APO_CONNECTION_DESCRIPTOR {
            Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
            pBuffer: 0,
            u32MaxFrameCount: 480,
            pFormat: ManuallyDrop::new(Some(fmt.clone())),
            u32Signature: 0,
        };
        let result = unsafe { self.cfg.AddAuxiliaryInput(id, data, &desc) };
        drop(ManuallyDrop::into_inner(desc.pFormat));
        result
    }

    pub(super) fn remove(&self, id: u32) {
        unsafe { self.cfg.RemoveAuxiliaryInput(id) }.expect("remove aux");
    }
}

/// Release every interface of `f` and prove the object is gone.
pub(super) fn finish(f: Fixture) {
    let outer = f.outer;
    drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
    unsafe { outer_release(outer.cast::<c_void>()) };
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while DllCanUnloadNow() != S_OK && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(DllCanUnloadNow(), S_OK);
}

/// The bytes Windows passes to `AddAuxiliaryInput`: exactly one `APOInitSystemEffects3`.
fn aux_init_bytes(coll: &IMMDeviceCollection) -> Vec<u8> {
    let init = APOInitSystemEffects3 {
        APOInit: APOInitBaseStruct {
            cbSize: size_of::<APOInitSystemEffects3>() as u32,
            clsid: CAPTURE_CLSID,
        },
        pAPOEndpointProperties: ManuallyDrop::new(None),
        pServiceProvider: ManuallyDrop::new(None),
        pDeviceCollection: ManuallyDrop::new(None),
        nSoftwareIoDeviceInCollection: 0,
        nSoftwareIoConnectorIndex: 0,
        AudioProcessingMode: MODE_DEFAULT,
        InitializeForDiscoveryOnly: BOOL(0),
    };
    let mut bytes = vec![0_u8; size_of::<APOInitSystemEffects3>()];
    unsafe {
        core::ptr::copy_nonoverlapping(
            (&raw const init).cast::<u8>(),
            bytes.as_mut_ptr(),
            bytes.len(),
        );
        // Borrowed: the collection outlives the call, as Windows' does.
        core::ptr::write_unaligned(
            bytes
                .as_mut_ptr()
                .add(offset_of!(APOInitSystemEffects3, pDeviceCollection))
                .cast::<*mut c_void>(),
            coll.as_raw(),
        );
    }
    bytes
}

/// R1-7: a packet of a reference that is not float32 is shorter than the copy in `AcceptInput`
/// takes it for, so such a reference must never be accepted.
#[test]
fn a_reference_that_is_not_float32_is_refused() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled();
    const EP: &str = "{0.0.1.00000000}.{f1000000-0001-4111-8111-111111111111}";
    let f = make_capture_fixture(EP, MODE_DEFAULT, Some(capture_blob_bytes(true)));
    let aux = Aux::of(&f);
    let error = aux
        .add(1, &[], &FakeMediaType::pcm16(1, 48_000))
        .expect_err("a 16-bit reference");
    assert_eq!(error.code(), APOERR_FORMAT_NOT_SUPPORTED);
    // Nothing was kept of it: the same input can be added in a format that is.
    aux.add(1, &[], &FakeMediaType::float32(1, 48_000))
        .expect("a float32 reference after the refusal");
    aux.remove(1);
    drop(aux);
    finish(f);
}

/// R1-6: a lease renewed while the object is reading it is a live lease, not one "from the
/// future": taken for that, it left the microphone unprocessed for the whole lock.
#[test]
fn a_lease_renewed_during_the_read_engages_the_lock() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled();
    const EP: &str = "{0.0.1.00000000}.{f1000000-0002-4111-8111-111111111111}";
    let f = make_capture_fixture(EP, MODE_DEFAULT, Some(capture_blob_bytes(false)));
    f.store_state.lock().unwrap().before_user_read = Some(|blob| {
        // The clock's own step is far below this, so the stamp is later than any time the
        // object took before the read.
        std::thread::sleep(Duration::from_millis(2));
        *blob = capture_blob_bytes(false);
    });
    lock(&f, &f.fmt);
    let hb = wait_capture_heartbeat(&f.store_state, |_| true);
    assert_eq!(hb.state, ApoAckState::Processing);
    assert!(unsafe { f.apo.GetLatency() }.expect("latency") > 0);
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    finish(f);
}

/// R1-5: Windows passes `AddAuxiliaryInput` one `APOInitSystemEffects3` and nothing after it. The
/// heartbeat names the speakers of that collection, and none at all while there is no reference:
/// it used to name the last device of `Initialize`'s collection, a microphone.
#[test]
fn the_heartbeat_names_the_reference_windows_gave_and_no_other() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    const EP: &str = "{0.0.1.00000000}.{f1000000-0003-4111-8111-111111111111}";
    const OTHER_MIC: &str = "{0.0.1.00000000}.{f1000000-0003-4222-8111-111111111111}";
    const SPEAKERS: &str = "{0.0.0.00000000}.{f1000000-0003-4333-8111-111111111111}";
    let _hooks = HooksGuard::watcher_disabled();
    crossfx_apo_context_keys_reset();
    let _keys = HooksGuard::context_keys(&[EP]);
    let f = make_capture_fixture_with(
        EP,
        vec![(OTHER_MIC, Arc::new(Mutex::new(StoreState::default())))],
        MODE_DEFAULT,
        Some(capture_blob_bytes(true)),
    );
    let reference_now = |f: &Fixture| {
        lock(f, &f.fmt);
        let hb = wait_capture_heartbeat(&f.store_state, |hb| hb.state == ApoAckState::Processing);
        unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
        hb.reference_id_text()
    };
    assert_eq!(reference_now(&f), "", "no reference stream");

    let speakers: IMMDeviceCollection = FakeCollection {
        items: vec![
            (EP, Arc::new(Mutex::new(StoreState::default()))),
            (SPEAKERS, Arc::new(Mutex::new(StoreState::default()))),
        ],
    }
    .into();
    let aux = Aux::of(&f);
    let fmt = FakeMediaType::float32(1, 48_000);
    aux.add(1, &aux_init_bytes(&speakers), &fmt)
        .expect("reference with its device");
    assert_eq!(reference_now(&f), SPEAKERS);

    aux.remove(1);
    assert_eq!(reference_now(&f), "", "the reference stream is gone");

    // A reference Windows says nothing about is not the one before it.
    aux.add(1, &aux_init_bytes(&speakers), &fmt).expect("again");
    aux.remove(1);
    aux.add(2, &[], &fmt).expect("reference without a device");
    assert_eq!(reference_now(&f), "");
    aux.remove(2);
    drop(aux);
    finish(f);
}

/// Lock with a stereo reference, which the canceller does not take, and give the state and the
/// loudest sample of the last of 40 blocks.
fn with_an_unusable_reference(ep: &'static str, echo_cancel: bool) -> (ApoAckState, f32) {
    let blob = encode_capture_blob(&ApoCaptureBlob {
        engaged: true,
        generation: 11,
        renewed_at: now_ft(),
        lease_ms: APO_LEASE_MS,
        echo_cancel,
        params: InputDspParams {
            mute: true,
            ..InputDspParams::default()
        },
        minor: 0,
        meters: false,
        headphones: false,
        budget_frames: 0,
    });
    let f = make_capture_fixture(ep, MODE_DEFAULT, Some(blob));
    let aux = Aux::of(&f);
    aux.add(1, &[], &FakeMediaType::float32(2, 48_000))
        .expect("a stereo reference");
    lock(&f, &f.fmt);
    let state = wait_capture_heartbeat(&f.store_state, |_| true).state;
    let input = [0.25_f32; 480];
    let mut output = [0.0_f32; 480];
    for _ in 0..40 {
        run_block(&f, &input, &mut output, 480, BUFFER_VALID);
    }
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    aux.remove(1);
    drop(aux);
    finish(f);
    (state, output.iter().fold(0.0, |most, s| most.max(s.abs())))
}

/// R1-2: without a usable reference the echo stays, but the voice chain runs, and the
/// microphone's mute with it: 1.2.2 passed the raw microphone through, muted or not.
#[test]
fn an_unusable_reference_leaves_the_voice_chain_running() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled();
    const EP: &str = "{0.0.1.00000000}.{f1000000-0004-4111-8111-111111111111}";
    let (state, loudest) = with_an_unusable_reference(EP, true);
    assert_eq!(state, ApoAckState::ReferenceFormat);
    assert_eq!(loudest, 0.0, "a muted microphone is silent");
    // Nobody asked for the canceller, so nothing is missing.
    let (state, loudest) = with_an_unusable_reference(EP, false);
    assert_eq!(state, ApoAckState::Processing);
    assert_eq!(loudest, 0.0);
}
