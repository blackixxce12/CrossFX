//! The virtual USB microphone on its own, playing a test tone into Windows: does usbip-win2 take
//! it, what does `usbaudio.sys` ask of it, and how well is the pace kept. Not part of the product:
//! it has a USB id that must never be released (`common/mod.rs`).
//!
//! ```text
//! cargo run --release -p crossfx-usbmic --example usbmic-probe -- --seconds 90 --log probe.log
//! ```
//!
//! It needs usbip-win2 0.9.8.1 and says so when it is not there. Ctrl+C detaches the microphone and
//! prints what was measured. `usbmic-check` records from it meanwhile.

#[cfg(windows)]
mod common;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    probe::main()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("usbmic-probe: usbip-win2 is Windows' alone");
}

#[cfg(windows)]
mod probe {
    use std::collections::BTreeMap;
    use std::fmt::Write as _;
    use std::fs::File;
    use std::io::{BufWriter, Write as _};
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
    use std::time::{Duration, Instant};

    use crossfx_usbmic::check::Spread;
    use crossfx_usbmic::clock::{MILLISECOND, bus_offset};
    use crossfx_usbmic::device::{Answered, Queued};
    use crossfx_usbmic::server::{Config, Event, Observer, PeerPolicy};
    use crossfx_usbmic::session::{OpenError, Session, clean_up};
    use crossfx_usbmic::source::Tone;
    use crossfx_usbmic::{Clock, Hns, RATE, StartFrame, SystemClock, vhci};
    use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};
    use windows_core::BOOL;

    use crate::common;

    const HELP: &str = "\
usbmic-probe: a virtual USB microphone that plays a test tone (left 1000 Hz, right 1007 Hz, -20 dB)

  --seconds N          detach after N seconds; without it, on Ctrl+C
  --start-frame NAME   what the answers' start_frame says; the default is bus:
                         bus       interrupt time in ms at the transfer's first packet
                         bus-end   the same at its last
                         bus-live  the driver's own clock when answering, less the transfer
                         stream    ms since the stream began
                         echo      what the request said
                         zero      always 0
  --log FILE           write every USB/IP transfer to FILE
  --any-peer           let any program on this machine import the microphone, not the kernel alone
  --driver             say whether usbip-win2 is there, and end; changes nothing
  --cleanup            take away what a probe that crashed left behind, and end
  --service PORT       with --cleanup: also cancel the attempts to reattach from this server port,
                       which the crashed probe printed; may be repeated
  --help

Exit code: 0 all well, 1 the microphone was lost or an answer was late or short, 2 not started.
It needs usbip-win2 0.9.8.1. Never detach with `usbip.exe detach --all`: that is every device of
every program.";

    /// Set to end the run.
    static STOP: AtomicBool = AtomicBool::new(false);
    /// Set when the microphone is detached.
    static DONE: AtomicBool = AtomicBool::new(false);

    /// Windows calls this on a thread of its own.
    unsafe extern "system" fn on_console_event(event: u32) -> BOOL {
        STOP.store(true, Ordering::Release);
        if event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT {
            // The window is closing or the session ends: the process is over when this returns.
            let deadline = Instant::now() + Duration::from_millis(4_500);
            while !DONE.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        true.into()
    }

    #[derive(Default)]
    struct Options {
        seconds: Option<u64>,
        start_frame: StartFrame,
        log: Option<PathBuf>,
        any_peer: bool,
        driver: bool,
        cleanup: bool,
        services: Vec<u16>,
        help: bool,
    }

    fn options(mut arguments: impl Iterator<Item = String>) -> Result<Options, String> {
        let mut options = Options::default();
        while let Some(option) = arguments.next() {
            match option.as_str() {
                "--seconds" => options.seconds = Some(common::value(&option, &mut arguments)?),
                "--start-frame" => options.start_frame = common::value(&option, &mut arguments)?,
                "--log" => options.log = Some(common::value(&option, &mut arguments)?),
                "--any-peer" => options.any_peer = true,
                "--driver" => options.driver = true,
                "--cleanup" => options.cleanup = true,
                "--service" => options
                    .services
                    .push(common::value(&option, &mut arguments)?),
                "--help" | "-h" => options.help = true,
                _ => return Err(format!("unknown option {option}; see --help")),
            }
        }
        if !options.services.is_empty() && !options.cleanup {
            return Err("--service goes with --cleanup".into());
        }
        Ok(options)
    }

    pub fn main() -> ExitCode {
        let result = options(std::env::args().skip(1)).and_then(|options| {
            if options.help {
                println!("{HELP}");
                Ok(true)
            } else if options.driver {
                let driver = vhci::driver().map_err(|error| error.to_string())?;
                println!("{driver}");
                Ok(driver == vhci::Driver::Ready)
            } else if options.cleanup {
                let cleaned = clean_up(common::VENDOR, common::PRODUCT, &options.services)
                    .map_err(|error| error.to_string())?;
                println!(
                    "unplugged ports: {:?}; cancelled attempts: {}",
                    cleaned.unplugged, cleaned.cancelled
                );
                Ok(true)
            } else {
                run(&options)
            }
        });
        match result {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(error) => {
                eprintln!("usbmic-probe: {error}");
                ExitCode::from(2)
            }
        }
    }

    /// Passes the events on to the journal's thread; one that finds no room is counted and lost.
    struct Tap {
        events: SyncSender<Event>,
        lost: Arc<AtomicU64>,
    }

    impl Observer for Tap {
        fn event(&self, event: Event) {
            if self.events.try_send(event).is_err() {
                self.lost.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn run(options: &Options) -> Result<bool, String> {
        // Before anything is started or a file is made.
        let driver = vhci::driver().map_err(|error| error.to_string())?;
        if driver != vhci::Driver::Ready {
            return Err(driver.to_string());
        }
        let log = options
            .log
            .as_ref()
            .map(|path| File::create(path).map_err(|error| format!("{}: {error}", path.display())))
            .transpose()?;
        // SAFETY: the handler is a function that lives as long as the program and touches only
        // atomics.
        unsafe { SetConsoleCtrlHandler(Some(on_console_event), true) }
            .map_err(|error| format!("Ctrl+C: {error}"))?;
        common::start_com().map_err(|error| format!("COM: {error}"))?;

        let clock = SystemClock;
        let zero = clock.now();
        let first_offset = bus_offset(&clock);
        // Minutes of a stream's events, should the disk ever be that slow.
        let (events, journal) = sync_channel(64 * 1024);
        let lost = Arc::new(AtomicU64::new(0));
        let tap = Tap {
            events,
            lost: Arc::clone(&lost),
        };
        let writing = std::thread::spawn(move || keep_journal(&journal, log, zero));
        println!(
            "start_frame: {}; integrity level: {}",
            options.start_frame.name(),
            common::integrity()
        );
        let config = Config {
            identity: common::identity(),
            start_frame: options.start_frame,
            peer: if options.any_peer {
                PeerPolicy::Loopback
            } else {
                PeerPolicy::Kernel
            },
        };
        let began = Instant::now();
        let session = Session::open(
            &config,
            Box::new(Tone::default()),
            Arc::new(clock),
            Arc::new(tap),
        );
        let session = match session {
            Ok(session) => session,
            Err(error) => {
                DONE.store(true, Ordering::Release);
                // The journal says who knocked, if anyone did.
                let _ = writing.join();
                let hint = if matches!(error, OpenError::Refused { .. } | OpenError::Timeout) {
                    "\nif the journal above shows a peer let go as \"not the kernel\", try \
                     --any-peer and report it"
                } else {
                    ""
                };
                return Err(format!("{error}{hint}"));
            }
        };
        let attached = Instant::now();
        println!(
            "attached in {:.2} s: port {}, server port {} (for --cleanup --service)",
            (attached - began).as_secs_f64(),
            session.port().number(),
            session.service()
        );

        let mut endpoint_sought = true;
        let mut lost_device = false;
        while !STOP.load(Ordering::Acquire) {
            if options
                .seconds
                .is_some_and(|seconds| attached.elapsed() >= Duration::from_secs(seconds))
            {
                break;
            }
            if session.lost() {
                eprintln!("the driver has let go of the microphone");
                lost_device = true;
                break;
            }
            if endpoint_sought {
                endpoint_sought = seek_endpoint(attached);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let closed = session.close();
        DONE.store(true, Ordering::Release);
        match &closed {
            Ok(()) => println!("detached"),
            Err(error) => eprintln!("detaching: {error}"),
        }
        let stats = writing
            .join()
            .map_err(|_| "the journal's thread panicked")?;
        let ran = clock.now() - zero;
        let drift = bus_offset(&clock) - first_offset;
        print!("{}", stats.summary());
        println!(
            "interrupt time against the performance counter: {:+.3} ms in {:.0} s",
            in_ms(drift),
            in_ms(ran) / 1000.0
        );
        let lost = lost.load(Ordering::Relaxed);
        if lost > 0 {
            println!("events the journal had no room for: {lost}");
        }
        Ok(closed.is_ok() && !lost_device && stats.sound())
    }

    /// Look for the microphone's endpoint, and answer whether to go on looking.
    fn seek_endpoint(attached: Instant) -> bool {
        let found = match common::endpoints() {
            Ok(endpoints) => endpoints.into_iter().find(|endpoint| endpoint.is_probes()),
            Err(error) => {
                eprintln!("the endpoints: {error}");
                return false;
            }
        };
        let passed = attached.elapsed();
        if let Some(endpoint) = found {
            println!(
                "endpoint after {:.2} s: \"{}\"\n  id   {}\n  path {}",
                passed.as_secs_f64(),
                endpoint.name,
                endpoint.id,
                endpoint.path
            );
            return false;
        }
        if passed > Duration::from_secs(30) {
            eprintln!("no recording endpoint has appeared in 30 s");
            return false;
        }
        true
    }

    #[allow(clippy::cast_precision_loss)] // Hours at the most.
    fn in_ms(time: Hns) -> f64 {
        time as f64 / MILLISECOND as f64
    }

    /// What the events add up to.
    #[derive(Default)]
    struct Stats {
        controls: u64,
        queued: u64,
        stalled: u64,
        anchored: u64,
        packets: BTreeMap<usize, u64>,
        lengths: BTreeMap<usize, u64>,
        depths: BTreeMap<usize, u64>,
        left: BTreeMap<usize, u64>,
        queue_intervals: Vec<f64>,
        last_queued: Option<Hns>,
        answered: u64,
        lateness: Vec<f64>,
        answer_intervals: Vec<f64>,
        last_sent: Option<Hns>,
        frames: u64,
        frames_missing: u64,
        last_frame: Option<(i32, usize)>,
        frame_jumps: u64,
        unlinked: u64,
        unlinked_late: u64,
        /// The streams' answered frames, and the time between their first and last answers.
        streams: Vec<Stream>,
    }

    struct Stream {
        began: Hns,
        first_sent: Hns,
        last_sent: Hns,
        frames_after_first: u64,
    }

    impl Stats {
        fn queued(&mut self, at: Hns, packets: usize, length: usize, outcome: Queued) {
            let Queued::Waiting {
                timing,
                depth,
                anchored,
            } = outcome
            else {
                self.stalled += 1;
                return;
            };
            self.queued += 1;
            *self.packets.entry(packets).or_default() += 1;
            *self.lengths.entry(length).or_default() += 1;
            *self.depths.entry(depth).or_default() += 1;
            if anchored {
                self.anchored += 1;
                self.last_queued = None;
                self.last_sent = None;
                self.last_frame = None;
            }
            if self
                .streams
                .last()
                .is_none_or(|stream| stream.began != timing.stream_start)
            {
                self.streams.push(Stream {
                    began: timing.stream_start,
                    first_sent: 0,
                    last_sent: 0,
                    frames_after_first: 0,
                });
            }
            if let Some(last) = self.last_queued.replace(at) {
                self.queue_intervals.push(in_ms(at - last));
            }
        }

        fn answered(&mut self, answered: &Answered, sent: Hns) {
            self.answered += 1;
            *self.left.entry(answered.depth).or_default() += 1;
            self.lateness.push(in_ms(sent - answered.timing.due));
            if let Some(last) = self.last_sent.replace(sent) {
                self.answer_intervals.push(in_ms(sent - last));
            }
            self.frames += answered.frames as u64;
            self.frames_missing += (answered.frames - answered.frames_there) as u64;
            let last = self
                .last_frame
                .replace((answered.start_frame, answered.packets));
            if last.is_some_and(|(frame, packets)| {
                i64::from(answered.start_frame.wrapping_sub(frame)) != packets as i64
            }) {
                self.frame_jumps += 1;
            }
            if let Some(stream) = self
                .streams
                .last_mut()
                .filter(|stream| stream.began == answered.timing.stream_start)
            {
                if stream.first_sent == 0 {
                    stream.first_sent = sent;
                } else {
                    stream.frames_after_first += answered.frames as u64;
                }
                stream.last_sent = sent;
            }
        }

        /// Nothing late enough to be heard, nothing missing.
        fn sound(&self) -> bool {
            let late = Spread::of(self.lateness.clone()).is_some_and(|late| late.max > 10.0);
            self.frames_missing == 0 && !late
        }

        fn summary(&self) -> String {
            let mut text = String::new();
            let spread = |name: &str, values: &[f64]| match Spread::of(values.to_vec()) {
                Some(of) => format!(
                    "{name}: min {:.3}, 1 % {:.3}, median {:.3}, 99 % {:.3}, max {:.3} ms\n",
                    of.min, of.p1, of.median, of.p99, of.max
                ),
                None => format!("{name}: none\n"),
            };
            let _ = writeln!(text, "--- transfers");
            let _ = writeln!(
                text,
                "control requests {}, isochronous transfers {} (refused {}), answered {}, \
                 cancelled {} (too late {}), streams begun {}, timings begun anew {}",
                self.controls,
                self.queued,
                self.stalled,
                self.answered,
                self.unlinked,
                self.unlinked_late,
                self.streams.len(),
                self.anchored,
            );
            let _ = writeln!(text, "packets per transfer: {:?}", self.packets);
            let _ = writeln!(text, "buffer lengths: {:?}", self.lengths);
            let _ = writeln!(text, "waiting, with the new one: {:?}", self.depths);
            let _ = writeln!(text, "waiting after an answer: {:?}", self.left);
            text += &spread("between transfers coming in", &self.queue_intervals);
            let _ = writeln!(text, "--- clock");
            text += &spread("between answers", &self.answer_intervals);
            text += &spread("answers after their time", &self.lateness);
            for (number, stream) in (1..).zip(&self.streams) {
                let time = in_ms(stream.last_sent - stream.first_sent) / 1000.0;
                #[allow(clippy::cast_precision_loss)] // Hours at the most.
                let sound = stream.frames_after_first as f64 / f64::from(RATE);
                if time > 0.0 {
                    let _ = writeln!(
                        text,
                        "stream {number}: {sound:.3} s of sound in {time:.3} s, rate {:.6}",
                        sound / time
                    );
                }
            }
            let _ = writeln!(
                text,
                "frames {}, missing {}; start_frame not following on {} times",
                self.frames, self.frames_missing, self.frame_jumps
            );
            text
        }
    }

    /// The journal's thread: write the events down and count them, until the server is gone.
    fn keep_journal(events: &Receiver<Event>, log: Option<File>, zero: Hns) -> Stats {
        let mut stats = Stats::default();
        let mut log = log.map(BufWriter::new);
        for event in events {
            let line = describe(&event, zero);
            // The rare ones are shown as they come.
            if !matches!(
                event,
                Event::Queued { .. } | Event::Answered { .. } | Event::Unlinked { .. }
            ) {
                println!("{line}");
            }
            if let Some(file) = &mut log
                && let Err(error) = writeln!(file, "{line}")
            {
                eprintln!("the log: {error}");
                log = None;
            }
            match event {
                Event::Control { .. } => stats.controls += 1,
                Event::Queued {
                    at,
                    packets,
                    length,
                    outcome,
                    ..
                } => stats.queued(at, packets, length, outcome),
                Event::Answered { answered, sent } => stats.answered(&answered, sent),
                Event::Unlinked { waiting, .. } => {
                    stats.unlinked += 1;
                    stats.unlinked_late += u64::from(!waiting);
                }
                Event::Refused { .. } | Event::Imported { .. } | Event::Closed { .. } => {}
            }
        }
        if let Some(mut file) = log
            && let Err(error) = write!(file, "{}", stats.summary()).and_then(|()| file.flush())
        {
            eprintln!("the log: {error}");
        }
        stats
    }

    /// One line of the journal: milliseconds since the start, the event, `name=value` pairs.
    fn describe(event: &Event, zero: Hns) -> String {
        let at = |time: Hns| in_ms(time - zero);
        match event {
            Event::Refused { peer, reason } => format!("refused peer={peer} reason=\"{reason}\""),
            Event::Imported { process } => match process {
                Some(process) => format!("imported process={process}"),
                None => "imported process=unknown".into(),
            },
            Event::Closed { reason } => format!("closed reason=\"{reason}\""),
            Event::Control {
                at: time,
                setup,
                outcome,
                setting,
            } => format!(
                "{:.3} control type={:02x} request={:02x} value={:04x} index={:04x} length={} \
                 outcome={outcome:?} setting={setting}",
                at(*time),
                setup.request_type,
                setup.request,
                setup.value,
                setup.index,
                setup.length
            ),
            Event::Queued {
                at: time,
                seqnum,
                packets,
                length,
                requested,
                outcome,
            } => {
                let mut line = format!(
                    "{:.3} submit seq={seqnum} packets={packets} length={length} \
                     start_frame={requested}",
                    at(*time)
                );
                let _ = match outcome {
                    Queued::Waiting {
                        timing,
                        depth,
                        anchored,
                    } => write!(
                        line,
                        " depth={depth} start={:.3} due={:.3} anchored={anchored}",
                        at(timing.start),
                        at(timing.due)
                    ),
                    Queued::Stalled => write!(line, " refused"),
                };
                line
            }
            Event::Answered { answered, sent } => format!(
                "{:.3} answer seq={} packets={} frames={} missing={} start_frame={} late={:.3} \
                 left={}",
                at(*sent),
                answered.seqnum,
                answered.packets,
                answered.frames,
                answered.frames - answered.frames_there,
                answered.start_frame,
                in_ms(sent - answered.timing.due),
                answered.depth
            ),
            Event::Unlinked {
                at: time,
                victim,
                waiting,
            } => format!("{:.3} unlink seq={victim} waiting={waiting}", at(*time)),
        }
    }
}
