//! Record from the probe's microphone (`usbmic-probe`, running meanwhile) through WASAPI, and print
//! as JSON whether what arrived is what was sent: checks U-1, U-4 and U-5 of the design.
//!
//! ```text
//! cargo run --release -p crossfx-usbmic --example usbmic-check -- --seconds 60
//! cargo run --release -p crossfx-usbmic --example usbmic-check -- --seconds 60 --exclusive
//! ```
//!
//! It records from the endpoint with the probe's name and USB id and from no other, and changes no
//! default device and no setting. The sound is looked at in memory and written nowhere.

#[cfg(windows)]
mod common;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    check::main()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("usbmic-check: WASAPI is Windows' alone");
}

#[cfg(windows)]
mod check {
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    use crossfx_usbmic::check::{Packet, Spread, Times, ToneReport, times, tone};
    use crossfx_usbmic::{Clock, RATE, SystemClock, vhci};
    use serde_json::{Value, json};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED,
        AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        AUDCLNT_STREAMOPTIONS_RAW, AudioClientProperties, IAudioCaptureClient, IAudioClient,
        IAudioClient2, IMMDevice, WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
    use windows::Win32::System::Threading::{
        AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject,
    };
    use windows_core::{GUID, Interface as _, w};

    use crate::common::{self, Endpoint};

    const HELP: &str = "\
usbmic-check: record the probe's test tone and say, as JSON, what became of it

  --seconds N    how long to record; 10 by default, 60 for U-4
  --exclusive    in exclusive mode, 48 kHz 16 bit; shared mode without it
  --raw          in shared mode without Windows' own effects, such as Voice Clarity
  --wait N       how many seconds the endpoint has to appear; 5 by default
  --help

Exit code: 0 all verdicts good, 1 one is not, 2 there was nothing to record from.
Start usbmic-probe first; it needs usbip-win2 0.9.8.1.";

    /// What a stream begins with is left out of the tone's analysis: Windows may fade it in.
    const LEAD_IN: usize = RATE as usize / 4;

    struct Options {
        seconds: u32,
        wait: u64,
        exclusive: bool,
        raw: bool,
        help: bool,
    }

    fn options(mut arguments: impl Iterator<Item = String>) -> Result<Options, String> {
        let mut options = Options {
            seconds: 10,
            wait: 5,
            exclusive: false,
            raw: false,
            help: false,
        };
        while let Some(option) = arguments.next() {
            match option.as_str() {
                "--seconds" => options.seconds = common::value(&option, &mut arguments)?,
                "--wait" => options.wait = common::value(&option, &mut arguments)?,
                "--exclusive" => options.exclusive = true,
                "--raw" => options.raw = true,
                "--help" | "-h" => options.help = true,
                _ => return Err(format!("unknown option {option}; see --help")),
            }
        }
        if !(1..=3600).contains(&options.seconds) {
            return Err("--seconds: from 1 to 3600".into());
        }
        if options.raw && options.exclusive {
            return Err("--raw is of shared mode, and --exclusive is not".into());
        }
        Ok(options)
    }

    pub fn main() -> ExitCode {
        let result = options(std::env::args().skip(1)).and_then(|options| {
            if options.help {
                println!("{HELP}");
                return Ok(true);
            }
            run(&options)
        });
        match result {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(error) => {
                eprintln!("usbmic-check: {error}");
                ExitCode::from(2)
            }
        }
    }

    fn run(options: &Options) -> Result<bool, String> {
        common::start_com().map_err(|error| format!("COM: {error}"))?;
        let driver = vhci::driver().map_err(|error| error.to_string())?;
        if driver != vhci::Driver::Ready {
            return Err(driver.to_string());
        }
        let began = Instant::now();
        let endpoint = find(began + Duration::from_secs(options.wait))?;
        let waited = began.elapsed().as_secs_f64();
        let named = endpoint.name.ends_with(&format!("({})", common::NAME));
        let recording = record(&endpoint.device, options)
            .map_err(|error| format!("recording from \"{}\": {error}", endpoint.name))?;
        let times = times(&recording.packets, recording.rate);
        let tone = (recording.rate == RATE)
            .then(|| recording.samples.get(LEAD_IN..).and_then(tone))
            .flatten();

        let wanted = f64::from(options.seconds);
        let whole = times
            .as_ref()
            .is_some_and(|times| times.length_right(wanted) && times.whole());
        let clean = tone.as_ref().is_some_and(ToneReport::clean);
        let stamps = times.as_ref().is_some_and(Times::stamps_right);
        let report = json!({
            "endpoint": {
                "name": endpoint.name,
                "id": endpoint.id,
                "path": endpoint.path,
                "found_after_s": waited,
            },
            "mode": match (options.exclusive, options.raw) {
                (true, _) => "exclusive",
                (false, true) => "shared, raw",
                (false, false) => "shared",
            },
            "integrity": common::integrity(),
            "rate_hz": recording.rate,
            "channels": recording.channels,
            "first_packet_after_ms": recording.first_packet.map(|time| time.as_secs_f64() * 1e3),
            "times": times.as_ref().map(times_json),
            "tone": tone.as_ref().map(tone_json),
            "verdicts": {
                "U-1": { "pass": named, "endpoint_there": true, "name_right": named },
                "U-4": { "pass": whole && clean, "length_and_gaps": whole, "tone_clean": clean },
                "U-5": { "pass": stamps },
            },
        });
        println!("{report:#}");
        Ok(named && whole && clean && stamps)
    }

    fn spread_json(spread: &Spread) -> Value {
        json!({
            "min": spread.min,
            "p1": spread.p1,
            "median": spread.median,
            "p99": spread.p99,
            "max": spread.max,
        })
    }

    fn times_json(times: &Times) -> Value {
        json!({
            "packets": times.packets,
            "sound_s": times.sound,
            "elapsed_s": times.elapsed,
            "stamp_rate": times.rate,
            "stamp_worst_jitter_ms": times.worst_jitter,
            "stamp_age_ms": spread_json(&times.age),
            "stamps_backwards": times.backwards,
            "stamps_flagged_wrong": times.stamps_wrong,
            "discontinuities": times.gaps,
            "frames_skipped": times.skipped,
        })
    }

    fn tone_json(tone: &ToneReport) -> Value {
        /// Enough to see a pattern.
        const SHOWN: usize = 20;
        let breaks: Vec<Value> = tone
            .breaks
            .iter()
            .take(SHOWN)
            .map(|found| json!({ "frame": found.frame + LEAD_IN, "missing": found.missing }))
            .collect();
        json!({
            "level_db": tone.level,
            "break_count": tone.breaks.len(),
            "breaks": breaks,
            "uneven_windows": tone.uneven,
            "noise_db": tone.noise,
            "worst_noise_db": tone.worst_noise,
        })
    }

    /// The probe's endpoint, as soon as it is there.
    fn find(deadline: Instant) -> Result<Endpoint, String> {
        loop {
            let (mut probes, others): (Vec<_>, Vec<_>) = common::endpoints()
                .map_err(|error| format!("the endpoints: {error}"))?
                .into_iter()
                .partition(Endpoint::is_probes);
            match (probes.len(), probes.pop()) {
                (1, Some(endpoint)) => return Ok(endpoint),
                (0, _) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                (0, _) => {
                    let others: Vec<_> = others.into_iter().map(|other| other.name).collect();
                    return Err(format!(
                        "no active recording endpoint \"{}\" with the probe's USB id; is \
                         usbmic-probe running? There are: {others:?}",
                        common::NAME
                    ));
                }
                (count, _) => return Err(format!("{count} endpoints of the probe, not one")),
            }
        }
    }

    struct Recording {
        rate: u32,
        channels: u16,
        samples: Vec<[f32; 2]>,
        packets: Vec<Packet>,
        /// From the start of the stream.
        first_packet: Option<Duration>,
    }

    /// The samples of the two formats that are asked for.
    #[derive(Clone, Copy)]
    enum Samples {
        Float,
        Sixteen,
    }

    struct Stream {
        client: IAudioClient,
        samples: Samples,
        rate: u32,
        channels: u16,
    }

    fn activate(device: &IMMDevice) -> windows_core::Result<IAudioClient> {
        // SAFETY: the device is alive; no activation parameters.
        unsafe { device.Activate(CLSCTX_ALL, None) }
    }

    /// In the engine's own format, so that nothing converts what the device delivered.
    /// With `raw`, past the effects Windows puts on every microphone: its noise suppression takes a
    /// steady tone for noise and leaves silence.
    fn open_shared(device: &IMMDevice, raw: bool) -> Result<Stream, String> {
        /// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`
        const FLOAT: GUID = GUID::from_u128(0x0000_0003_0000_0010_8000_00AA_0038_9B71);
        const EXTENSIBLE: u16 = 0xFFFE;
        /// 200 ms.
        const BUFFER: i64 = 2_000_000;
        let client = activate(device).map_err(|error| error.to_string())?;
        if raw {
            let properties = AudioClientProperties {
                cbSize: size_of::<AudioClientProperties>() as u32,
                Options: AUDCLNT_STREAMOPTIONS_RAW,
                ..Default::default()
            };
            // SAFETY: the structure says its own size and outlives the call.
            unsafe {
                client
                    .cast::<IAudioClient2>()
                    .and_then(|client| client.SetClientProperties(&raw const properties))
                    .map_err(|error| format!("raw: {error}"))?;
            }
        }
        // SAFETY: the format is COM's allocation: read unaligned, as an extensible one only when it
        // says that it is, and freed once, after its last use.
        unsafe {
            let format = client.GetMixFormat().map_err(|error| error.to_string())?;
            let plain = format.read_unaligned();
            let float = plain.wFormatTag == EXTENSIBLE && {
                let whole = format.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned();
                let subformat = whole.SubFormat;
                subformat == FLOAT
            };
            let result = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                BUFFER,
                0,
                format,
                None,
            );
            CoTaskMemFree(Some(format.cast_const().cast()));
            result.map_err(|error| error.to_string())?;
            let bits = plain.wBitsPerSample;
            if !float || bits != 32 {
                return Err(format!(
                    "the engine's format is not 32-bit float ({bits} bits)"
                ));
            }
            Ok(Stream {
                client,
                samples: Samples::Float,
                rate: plain.nSamplesPerSec,
                channels: plain.nChannels,
            })
        }
    }

    /// In the device's own format, which there is one of.
    fn open_exclusive(device: &IMMDevice) -> Result<Stream, String> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let open = |period: Option<i64>| -> windows_core::Result<(IAudioClient, _)> {
            let client = activate(device)?;
            // SAFETY: a fresh client; the format and the period are locals.
            unsafe {
                let mut usual = 0;
                client.GetDevicePeriod(Some(&raw mut usual), None)?;
                let period = period.unwrap_or(usual);
                let result = client.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    period,
                    period,
                    &raw const format,
                    None,
                );
                Ok((client, result))
            }
        };
        let (mut client, mut result) = open(None).map_err(|error| error.to_string())?;
        if result
            .as_ref()
            .is_err_and(|error| error.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED)
        {
            // The client now knows the size it would take: ask a new one for that.
            // SAFETY: the one call allowed on a client that failed this way.
            let frames = unsafe { client.GetBufferSize() }.map_err(|error| error.to_string())?;
            let period = (i64::from(frames) * 10_000_000 + i64::from(RATE) / 2) / i64::from(RATE);
            (client, result) = open(Some(period)).map_err(|error| error.to_string())?;
        }
        result.map_err(|error| format!("exclusive mode: {error}"))?;
        Ok(Stream {
            client,
            samples: Samples::Sixteen,
            rate: RATE,
            channels: 2,
        })
    }

    struct Ready(HANDLE);

    impl Drop for Ready {
        fn drop(&mut self) {
            // SAFETY: made by `record`, closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// Record until the wanted time has passed since the first packet. A stream that delivers
    /// nothing for three seconds is over: what there is, nothing perhaps, is the result.
    fn record(device: &IMMDevice, options: &Options) -> Result<Recording, String> {
        const SILENCE_MS: u32 = 3_000;
        let text = |error: windows_core::Error| error.to_string();
        let stream = if options.exclusive {
            open_exclusive(device)?
        } else {
            open_shared(device, options.raw)?
        };
        let Stream {
            client,
            samples: kind,
            rate,
            channels,
        } = stream;
        // SAFETY: no attributes and no name; an auto-reset event, not signalled.
        let ready = Ready(unsafe { CreateEventW(None, false, false, None) }.map_err(text)?);
        // SAFETY: the client is initialised and event-driven.
        let capture: IAudioCaptureClient = unsafe {
            client.SetEventHandle(ready.0).map_err(text)?;
            client.GetService().map_err(text)?
        };
        let mut index = 0;
        // SAFETY: a static name and a local. The class is left with the end of the program.
        let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &raw mut index) };
        // Room for all of it, so that nothing is moved while recording.
        let room = (options.seconds as usize + 1) * rate as usize;
        let mut recording = Recording {
            rate,
            channels,
            samples: Vec::with_capacity(room),
            packets: Vec::with_capacity(options.seconds as usize * 1100),
            first_packet: None,
        };
        let clock = SystemClock;
        let mut until = None;
        let began = Instant::now();
        // SAFETY: the client is initialised.
        unsafe { client.Start() }.map_err(text)?;
        'recording: loop {
            // SAFETY: the event is alive.
            if unsafe { WaitForSingleObject(ready.0, SILENCE_MS) } != WAIT_OBJECT_0 {
                eprintln!("no sound for {SILENCE_MS} ms");
                break;
            }
            loop {
                let mut data = std::ptr::null_mut();
                let (mut frames, mut flags, mut position, mut stamp) = (0, 0, 0, 0);
                // SAFETY: the out-pointers are locals. The buffer is valid until its release below
                // and holds `frames` frames of the stream's format.
                unsafe {
                    capture.GetBuffer(
                        &raw mut data,
                        &raw mut frames,
                        &raw mut flags,
                        Some(&raw mut position),
                        Some(&raw mut stamp),
                    )
                }
                .map_err(text)?;
                let read = clock.now();
                if frames == 0 {
                    break;
                }
                let has = |flag: i32| flags & flag.cast_unsigned() != 0;
                let count = frames as usize;
                if has(AUDCLNT_BUFFERFLAGS_SILENT.0) || data.is_null() {
                    let length = recording.samples.len() + count;
                    recording.samples.resize(length, [0.0; 2]);
                } else {
                    let size = match kind {
                        Samples::Float => 4,
                        Samples::Sixteen => 2,
                    };
                    let block = size * usize::from(channels);
                    // SAFETY: see above; the slice ends before the release.
                    let bytes = unsafe { std::slice::from_raw_parts(data, count * block) };
                    recording
                        .samples
                        .extend(bytes.chunks_exact(block).map(|frame| {
                            let sample = |channel: usize| {
                                let at = &frame[channel * size..];
                                match kind {
                                    Samples::Float => {
                                        f32::from_le_bytes([at[0], at[1], at[2], at[3]])
                                    }
                                    Samples::Sixteen => {
                                        f32::from(i16::from_le_bytes([at[0], at[1]])) / 32_768.0
                                    }
                                }
                            };
                            [sample(0), sample(usize::from(channels > 1))]
                        }));
                }
                // SAFETY: releases exactly the packet taken above.
                unsafe { capture.ReleaseBuffer(frames) }.map_err(text)?;
                recording.packets.push(Packet {
                    frames,
                    position,
                    stamp: i64::try_from(stamp).unwrap_or(0),
                    read,
                    gap: has(AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0),
                    stamp_wrong: has(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0),
                });
                if recording.first_packet.is_none() {
                    recording.first_packet = Some(began.elapsed());
                    // Less the packet that is here already.
                    let first = i64::from(frames) * 10_000_000 / i64::from(rate);
                    until = Some(read - first + i64::from(options.seconds) * 10_000_000);
                }
                if until.is_some_and(|until| read >= until) {
                    break 'recording;
                }
            }
        }
        // SAFETY: the client is started.
        let _ = unsafe { client.Stop() };
        Ok(recording)
    }
}
