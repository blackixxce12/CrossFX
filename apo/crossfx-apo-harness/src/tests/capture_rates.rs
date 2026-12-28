//! Microphones at rates other than 48 kHz: the canceller and the voice chain run at 48 kHz
//! whatever the microphone's stream has.

use super::*;

/// A noise-like far end that can be computed at any rate: many tones of no common pitch, on and
/// off in turns, as speech is.
struct Far {
    tones: Vec<(f64, f64)>,
}

impl Far {
    fn new() -> Self {
        let mut state = 0x1234_5678_9abc_def0_u64;
        let mut next = || f64::from(synth_noise(&mut state)) * 0.5 + 0.5;
        Self {
            tones: (0..120)
                .map(|_| (150.0 + 3_000.0 * next(), std::f64::consts::TAU * next()))
                .collect(),
        }
    }

    fn at(&self, seconds: f64) -> f32 {
        if seconds < 0.0 || seconds % 0.5 >= 0.35 {
            return 0.0;
        }
        let sum: f64 = self
            .tones
            .iter()
            .map(|(hz, phase)| (std::f64::consts::TAU * hz * seconds + phase).sin())
            .sum();
        (sum * 0.03) as f32
    }
}

struct Run {
    state: ApoAckState,
    ref_rate: u32,
    /// Loudness (mean square) of the input's and the output's last second.
    sent: f64,
    got: f64,
    allocations: u64,
}

/// Lock a one-channel microphone at `rate` with the reference format the object asks for, and
/// run `seconds` of `microphone(time)` through it in packets of 10 ms.
#[allow(clippy::too_many_arguments)]
fn run(
    ep: &'static str,
    rate: u32,
    seconds: usize,
    echo_cancel: bool,
    rnnoise: bool,
    stamped: bool,
    far: &Far,
    mut microphone: impl FnMut(f64) -> f32,
) -> Run {
    let blob = encode_capture_blob(&ApoCaptureBlob {
        engaged: true,
        generation: 11,
        renewed_at: now_ft(),
        lease_ms: 30_000,
        echo_cancel,
        params: InputDspParams {
            power: true,
            highpass_order: 0,
            rnnoise,
            gate_on: false,
            eq_on: false,
            deesser_on: false,
            compressor_on: false,
            makeup_db: 0.0,
            ..InputDspParams::default()
        },
        minor: 0,
        meters: false,
        headphones: false,
        budget_frames: 0,
    });
    let f = make_capture_fixture(ep, MODE_DEFAULT, Some(blob));
    let aux: IApoAuxiliaryInputConfiguration = qi_from_outer(f.outer);
    let auxrt: IApoAuxiliaryInputRT = qi_from_outer(f.outer);
    // As Windows does it: ask, take the suggestion, add it, and only then lock.
    let mut suggested = null_mut();
    let hr = unsafe {
        (aux.vtable().IsInputFormatSupported)(
            aux.as_raw(),
            FakeMediaType::float32(2, 44_100).as_raw(),
            &raw mut suggested,
        )
    };
    assert_eq!(hr, S_FALSE);
    let reference = unsafe { IAudioMediaType::from_raw(suggested) };
    let mut format = UNCOMPRESSEDAUDIOFORMAT::default();
    unsafe { reference.GetUncompressedAudioFormat(&raw mut format) }.expect("suggestion");
    let ref_rate = format.fFramesPerSecond as usize;
    let ref_block = ref_rate / 100;
    let desc = APO_CONNECTION_DESCRIPTOR {
        Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
        pBuffer: 0,
        u32MaxFrameCount: ref_block as u32,
        pFormat: ManuallyDrop::new(Some(reference)),
        u32Signature: 0,
    };
    unsafe { aux.AddAuxiliaryInput(1, &[], &desc) }.expect("reference");
    lock(&f, &FakeMediaType::float32(1, rate));
    let hb = wait_capture_heartbeat(&f.store_state, |_| true);

    let mut qpc_freq = 0_i64;
    unsafe { windows::Win32::System::Performance::QueryPerformanceFrequency(&raw mut qpc_freq) }
        .expect("QPC frequency");
    let block = rate as usize / 100;
    let mut packet = vec![0.0_f32; ref_block];
    let mut input = vec![0.0_f32; block];
    let mut output = vec![0.0_f32; block];
    let (mut sent, mut got) = (0.0_f64, 0.0_f64);
    let mut allocations = 0;
    for index in 0..seconds * 100 {
        let start = index as f64 * 0.01;
        crossfx_apo_set_fake_qpc_seconds(1_000.0 + start + 0.01);
        for (n, slot) in packet.iter_mut().enumerate() {
            *slot = far.at(start + n as f64 / ref_rate as f64);
        }
        for (n, slot) in input.iter_mut().enumerate() {
            *slot = microphone(start + n as f64 / f64::from(rate));
        }
        // The first frames' times: recorded somewhat before the packets come.
        let now = 1_000.0 + start + 0.01;
        let property = |buffer: *const f32, frames: usize, age: f64| APO_CONNECTION_PROPERTY_V2 {
            property: APO_CONNECTION_PROPERTY {
                pBuffer: buffer as usize,
                u32ValidFrameCount: frames as u32,
                u32BufferFlags: BUFFER_VALID,
                u32Signature: if stamped { SIGNATURE_ACP2 } else { 0 },
            },
            u64QPCTime: ((now - age) * qpc_freq as f64) as u64,
        };
        let reference = property(packet.as_ptr(), ref_block, 0.012);
        let capture = property(input.as_ptr(), block, 0.018);
        let mut made = property(output.as_mut_ptr(), 0, 0.0);
        // A stamped reference delivers nothing while nothing plays, as a loopback may.
        let quiet = stamped && packet.iter().all(|sample| *sample == 0.0);
        let before = crossfx_apo_thread_allocs();
        unsafe {
            if !quiet {
                auxrt.AcceptInput(1, (&raw const reference).cast());
            }
            let inputs = [(&raw const capture).cast::<APO_CONNECTION_PROPERTY>()];
            let mut outputs = [(&raw mut made).cast::<APO_CONNECTION_PROPERTY>()];
            f.rt.APOProcess(1, inputs.as_ptr(), 1, outputs.as_mut_ptr());
        }
        allocations += crossfx_apo_thread_allocs() - before;
        if index >= (seconds - 1) * 100 {
            sent += input.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
            got += output.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
        }
    }
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    unsafe { aux.RemoveAuxiliaryInput(1) }.expect("remove reference");
    drop((aux, auxrt, ManuallyDrop::into_inner(desc.pFormat)));
    let outer = f.outer;
    drop((f.apo, f.cfg, f.rt, f.notif, f.fmt, f.in_desc, f.out_desc));
    unsafe { outer_release(outer.cast::<c_void>()) };
    Run {
        state: hb.state,
        ref_rate: hb.ref_rate,
        sent,
        got,
        allocations,
    }
}

/// R1-1: the reference stream Windows brings in the format the object asked for is a usable one,
/// and the echo goes, at every rate of the microphone.
#[test]
fn the_echo_is_cancelled_at_other_rates_than_48_khz() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled().with_fake_clock(1_000.0);
    const EP: &str = "{0.0.1.00000000}.{f3000000-0001-4111-8111-111111111111}";
    let far = Far::new();
    for rate in [16_000, 44_100, 96_000] {
        let done = run(EP, rate, 6, true, false, false, &far, |t| {
            0.3 * far.at(t - 0.03)
        });
        assert_eq!(done.state, ApoAckState::Processing, "{rate} Hz");
        assert_eq!(done.ref_rate, 48_000, "{rate} Hz");
        assert_eq!(done.allocations, 0, "{rate} Hz: APOProcess allocated");
        let kept = 10.0 * (done.got / done.sent).log10();
        assert!(kept < -20.0, "{rate} Hz: {kept:.1} dB of the echo is left");
    }
}

/// R1-4: the noise suppression exists at 48 kHz only, and used to stand aside without a word
/// everywhere else.
#[test]
fn the_noise_suppression_runs_at_every_rate() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled().with_fake_clock(1_000.0);
    const EP: &str = "{0.0.1.00000000}.{f3000000-0002-4111-8111-111111111111}";
    let far = Far::new();
    for rate in [8_000, 11_025, 16_000, 44_100, 48_000, 192_000, 384_000] {
        let mut state = 0x0f0f_0f0f_1234_5678_u64;
        let done = run(EP, rate, 3, false, true, false, &far, |_| {
            0.02 * synth_noise(&mut state)
        });
        assert_eq!(done.state, ApoAckState::Processing, "{rate} Hz");
        assert_eq!(done.allocations, 0, "{rate} Hz: APOProcess allocated");
        let kept = 10.0 * (done.got / done.sent).log10();
        assert!(kept < -12.0, "{rate} Hz: {kept:.1} dB of the noise is left");
    }
}

/// R1-3: with both streams stamped the echo goes as well, though the reference stops between the
/// sounds and comes back.
#[test]
fn the_echo_is_cancelled_with_stamped_streams() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled().with_fake_clock(1_000.0);
    const EP: &str = "{0.0.1.00000000}.{f3000000-0003-4111-8111-111111111111}";
    let far = Far::new();
    for rate in [48_000, 44_100] {
        let echo = |t: f64| 0.3 * far.at(t - 0.03);
        let plain = run(EP, rate, 6, true, false, false, &far, echo);
        let stamped = run(EP, rate, 6, true, false, true, &far, echo);
        assert_eq!(stamped.allocations, 0);
        let kept = |run: &Run| 10.0 * (run.got / run.sent).log10();
        println!(
            "{rate}: {:.1} dB plain, {:.1} dB stamped",
            kept(&plain),
            kept(&stamped)
        );
        assert!(
            kept(&stamped) < -20.0,
            "{rate} Hz: {:.1} dB",
            kept(&stamped)
        );
    }
}
