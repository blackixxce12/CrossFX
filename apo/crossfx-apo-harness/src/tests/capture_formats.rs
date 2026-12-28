//! What the microphone object accepts: any rate from 8 to 384 kHz and up to eight channels.

use super::capture_core::finish;
use super::*;

/// What the object answers to `requested` against `opposite`: the result, and the format it
/// gives back as sample type, channels, rate and mask.
fn ask(
    apo: &IAudioProcessingObject,
    output: bool,
    opposite: Option<&IAudioMediaType>,
    requested: &IAudioMediaType,
) -> (HRESULT, (GUID, u32, f32, u32)) {
    let opposite = opposite.map_or(null_mut(), Interface::as_raw);
    let mut answer = null_mut();
    let table = apo.vtable();
    let question = if output {
        table.IsOutputFormatSupported
    } else {
        table.IsInputFormatSupported
    };
    let hr = unsafe { question(apo.as_raw(), opposite, requested.as_raw(), &raw mut answer) };
    assert!(!answer.is_null());
    let answer = unsafe { IAudioMediaType::from_raw(answer) };
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    unsafe { answer.GetUncompressedAudioFormat(&raw mut f) }.expect("format");
    let format = (
        f.guidFormatType,
        f.dwSamplesPerFrame,
        f.fFramesPerSecond,
        f.dwChannelMask,
    );
    (hr, format)
}

#[test]
fn every_float32_stream_is_accepted_and_the_rest_is_asked_for_as_float32() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    const EP: &str = "{0.0.1.00000000}.{f4000000-0001-4111-8111-111111111111}";
    let f = make_capture_fixture(EP, MODE_DEFAULT, None);
    for output in [false, true] {
        for (channels, rate) in [
            (1, 8_000),
            (2, 44_100),
            (4, 48_000),
            (8, 384_000),
            (12, 48_000),
        ] {
            let float = FakeMediaType::float32(channels, rate);
            let (hr, _) = ask(&f.apo, output, None, &float);
            assert_eq!(hr, S_OK, "{channels} channels at {rate} Hz");
            // The two sides agree: also accepted.
            assert_eq!(ask(&f.apo, output, Some(&float), &float).0, S_OK);
        }
        // 16-bit, as a driver may offer it: the same stream in float32.
        let (hr, format) = ask(&f.apo, output, None, &FakeMediaType::pcm16(2, 96_000));
        assert_eq!(hr, S_FALSE);
        assert_eq!(format, (SUBTYPE_IEEE_FLOAT, 2, 96_000.0, 0x3));
        let (hr, format) = ask(&f.apo, output, None, &FakeMediaType::pcm16(4, 16_000));
        assert_eq!(hr, S_FALSE);
        assert_eq!(format, (SUBTYPE_IEEE_FLOAT, 4, 16_000.0, 0));
        // The effect converts neither channels nor rates: what the other side has.
        for other in [
            FakeMediaType::float32(4, 48_000),
            FakeMediaType::float32(2, 16_000),
        ] {
            let mine = FakeMediaType::float32(2, 48_000);
            let (hr, format) = ask(&f.apo, output, Some(&other), &mine);
            let (_, wanted) = ask(&f.apo, output, None, &other);
            assert_eq!((hr, format), (S_FALSE, wanted));
        }
    }
    finish(f);
}

/// Lock `channels` at `rate` and run ten blocks in which only `loud` has a sound, muted or not.
/// Gives the state, the latency, and the loudest sample of every channel of the last block.
fn loudest(f: &Fixture, channels: usize, rate: u32, loud: usize) -> (ApoAckState, i64, Vec<f32>) {
    lock(f, &FakeMediaType::float32(channels as u32, rate));
    let hb = wait_capture_heartbeat(&f.store_state, |hb| hb.channels == channels as u32);
    let latency = unsafe { f.apo.GetLatency() }.expect("latency");
    let frames = 480_usize;
    let mut input = vec![0.0_f32; frames * channels];
    let mut output = vec![0.0_f32; frames * channels];
    let mut noise = 0x1357_9bdf_0246_8ace_u64;
    // Long enough for the latency, some 60 ms, at the highest rate.
    let blocks = (rate as usize / 10).div_ceil(frames).max(10);
    for _ in 0..blocks {
        for frame in input.chunks_exact_mut(channels) {
            frame[loud] = 0.25 * synth_noise(&mut noise);
        }
        let before = crossfx_apo_thread_allocs();
        run_block(f, &input, &mut output, frames as u32, BUFFER_VALID);
        assert_eq!(crossfx_apo_thread_allocs(), before, "APOProcess allocated");
    }
    unsafe { f.cfg.UnlockForProcess() }.expect("unlock");
    let of = |channel: usize| {
        let samples = output.iter().skip(channel).step_by(channels);
        samples.fold(0.0_f32, |most, sample| most.max(sample.abs()))
    };
    (hb.state, latency, (0..channels).map(of).collect())
}

fn chain_without_denoiser() -> Vec<u8> {
    encode_capture_blob(&ApoCaptureBlob {
        engaged: true,
        generation: 11,
        renewed_at: now_ft(),
        lease_ms: APO_LEASE_MS,
        echo_cancel: false,
        params: InputDspParams {
            power: true,
            rnnoise: false,
            gate_on: false,
            ..InputDspParams::default()
        },
        minor: 0,
        meters: false,
        headphones: false,
        budget_frames: 0,
    })
}

#[test]
fn up_to_eight_channels_are_processed_and_more_pass_through() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled();
    const EP: &str = "{0.0.1.00000000}.{f4000000-0002-4111-8111-111111111111}";
    let f = make_capture_fixture(EP, MODE_DEFAULT, Some(chain_without_denoiser()));
    for (channels, rate) in [(3, 48_000), (4, 16_000), (8, 48_000), (8, 384_000)] {
        // Without a mask the voice is in the first two channels, and goes to all.
        let (state, latency, all) = loudest(&f, channels, rate, 0);
        assert_eq!(state, ApoAckState::Processing, "{channels} at {rate}");
        assert!(latency > 0);
        assert!(all[2..].iter().all(|most| *most > 0.01), "{all:?}");
        let (_, _, none) = loudest(&f, channels, rate, 2);
        assert!(none.iter().all(|most| *most < 0.01), "{none:?}");
    }
    let (state, latency, all) = loudest(&f, 9, 48_000, 5);
    assert_eq!(state, ApoAckState::UnsupportedFormat);
    assert_eq!(latency, 0);
    assert!(all[5] > 0.2 && all[4] == 0.0 && all[6] == 0.0, "{all:?}");
    finish(f);
}

/// The microphones of an array are the same voice a few centimetres apart: one of them is taken,
/// not two of them for a left and a right.
#[test]
fn an_array_without_a_mask_gives_its_first_microphone() {
    let _serial = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = HooksGuard::watcher_disabled();
    const EP: &str = "{0.0.1.00000000}.{f4000000-0003-4111-8111-111111111111}";
    let f = make_capture_fixture(EP, MODE_DEFAULT, Some(chain_without_denoiser()));
    // The second channel, on its own.
    let second = |f: &Fixture| loudest(f, 4, 48_000, 1).2;
    assert!(second(&f).iter().skip(1).all(|most| *most > 0.01));
    f.store_state.lock().unwrap().jack_subtype = Some("{dff21be5-f70f-11d0-b917-00a0c9223196}");
    assert!(
        second(&f).iter().all(|most| *most < 0.01),
        "not listened to"
    );
    let (_, _, first) = loudest(&f, 4, 48_000, 0);
    assert!(first.iter().all(|most| *most == first[0] && *most > 0.01));
    finish(f);
}
