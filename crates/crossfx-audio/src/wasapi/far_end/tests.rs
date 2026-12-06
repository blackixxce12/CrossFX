//! The far end's FIFO against modelled devices: a loopback on a clock `ppm` fast against the
//! microphone's (whose clock the time line is), its packets stamped when they were recorded and
//! delivered late by up to a few milliseconds, lost, late, in bursts or not at all; and a
//! microphone read packet by packet. Pure: no device is opened.
//!
//! Every far frame carries its own index as a ramp (`1 + (n mod RAMP) / RAMP`), so that the frame
//! the FIFO hands over with a microphone frame says how far behind it is: the far end's delay
//! against the microphone, which must stand still.

use super::*;

// `crossfx-aec`'s measurement bench, for `with_the_canceller` below (its `use super::*` brings it
// in). Declared here, not inside that inline module: a `#[path]` there is resolved from
// `far_end/tests/with_the_canceller/`, a directory that does not exist. Windows walks `..` out of
// it by name; Linux does not, and rustfmt there could not find the file (the first CI run).
#[allow(dead_code, clippy::all, clippy::pedantic, clippy::nursery)]
#[path = "../../../../crossfx-aec/tests/common/mod.rs"]
mod common;

const RATE: u32 = 48_000;
const RAMP: usize = 16_384;

fn value(n: usize) -> f32 {
    1.0 + (n % RAMP) as f32 / RAMP as f32
}

/// A deterministic noise in `[0, 1)`.
fn noise(n: u64, salt: u64) -> f64 {
    let mut x = n
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(salt.wrapping_mul(0xD1B5_4A32_D192_ED03));
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 29;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

#[derive(Clone)]
struct Sim {
    /// How much faster the far device's clock runs than the microphone's.
    ppm: f64,
    /// Loopback packets, in far frames.
    packet: usize,
    /// Microphone packets.
    read: usize,
    seconds: f64,
    /// How long after its last frame a loopback packet is delivered, and up to how much later.
    delivery: f64,
    jitter: f64,
    /// The same for the microphone's packets.
    mic_delivery: f64,
    stamped: bool,
    /// Spans of the far end's time, in seconds, in which the loopback delivers nothing.
    quiet: Vec<(f64, f64)>,
    /// Loopback packets lost: never delivered.
    lost: Vec<usize>,
    /// Loopback packets delivered a period late, with the next.
    late: Vec<usize>,
    /// The first loopback packets after each quiet span come this many at once.
    burst_after_quiet: usize,
    /// The packets recorded in the first this many seconds are delivered all at once then: a
    /// backlog at the stream's start.
    backlog: f64,
    /// Packets marked as following a gap in the stream's data.
    flagged: Vec<usize>,
    /// The loopback is read by polling: each packet is taken at the first microphone wake after
    /// it came, with the packets before it that came since the last (fix round 2, R3).
    polled: bool,
}

impl Sim {
    fn new(ppm: f64, seconds: f64) -> Self {
        Self {
            ppm,
            packet: 480,
            read: 480,
            seconds,
            delivery: 0.0005,
            jitter: 0.002,
            mic_delivery: 0.0005,
            stamped: true,
            quiet: Vec::new(),
            lost: Vec::new(),
            late: Vec::new(),
            burst_after_quiet: 1,
            backlog: 0.0,
            flagged: Vec::new(),
            polled: false,
        }
    }

    fn far_rate(&self) -> f64 {
        f64::from(RATE) * (1.0 + self.ppm * 1e-6)
    }
}

/// What a run saw: per microphone packet, its end on the time line and the far end's delay
/// behind it read off the frames handed over (`None` for zeros), and the FIFO at the end.
struct Run {
    delays: Vec<(f64, Option<f64>)>,
    fifo: FarFifo,
    /// How many far frames were handed over in all, and how many microphone frames were read.
    handed: usize,
    read: usize,
    /// The far frames that were zeros, as runs: `(from s, to s)` of the microphone's time.
    zeros: Vec<(f64, f64)>,
    /// Per microphone packet, its end and the drift control's rate offset after the read, ppm.
    ppms: Vec<(f64, f64)>,
}

impl Run {
    /// The delays in `[from, to)`, in seconds.
    fn between(&self, from: f64, to: f64) -> Vec<f64> {
        self.delays
            .iter()
            .filter(|(at, _)| *at >= from && *at < to)
            .filter_map(|(_, delay)| *delay)
            .collect()
    }

    fn spread(&self, from: f64, to: f64) -> (f64, f64) {
        let delays = self.between(from, to);
        let low = delays.iter().copied().fold(f64::INFINITY, f64::min);
        let high = delays.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        (low, high)
    }

    fn mean(&self, from: f64, to: f64) -> f64 {
        let delays = self.between(from, to);
        delays.iter().sum::<f64>() / delays.len().max(1) as f64
    }
}

#[derive(Clone, Copy)]
enum Event {
    Far { index: usize },
    Mic { index: usize },
}

fn simulate(sim: &Sim) -> Run {
    let far_rate = sim.far_rate();
    let mut fifo = FarFifo::new(1, RATE, sim.packet, sim.read, sim.polled);
    let mut events: Vec<(f64, u8, Event)> = Vec::new();
    let far_packets = (sim.seconds * far_rate) as usize / sim.packet;
    let in_quiet = |t: f64| sim.quiet.iter().any(|&(a, b)| t >= a && t < b);
    let mut after_quiet = 0;
    let mut held: Vec<usize> = Vec::new();
    for index in 0..far_packets {
        let end = ((index + 1) * sim.packet) as f64 / far_rate;
        if in_quiet(end) {
            after_quiet = sim.burst_after_quiet;
            continue;
        }
        if sim.lost.contains(&index) {
            continue;
        }
        let mut at = end + sim.delivery + sim.jitter * noise(index as u64, 7);
        if sim.late.contains(&index) {
            // Delivered with the next one, in the same wake.
            at = ((index + 2) * sim.packet) as f64 / far_rate
                + sim.delivery
                + sim.jitter * noise(index as u64 + 1, 7);
        }
        if end < sim.backlog {
            at = sim.backlog + sim.delivery;
        }
        if sim.polled {
            // Taken at the first microphone wake at or after it came.
            let period = sim.read as f64 / f64::from(RATE);
            let wake = ((at - sim.mic_delivery) / period).ceil().max(1.0) as usize;
            at = (wake * sim.read) as f64 / f64::from(RATE) + sim.mic_delivery;
        }
        if after_quiet > 1 {
            held.push(index);
            after_quiet -= 1;
            continue;
        }
        if after_quiet == 1 {
            after_quiet = 0;
            for &early in &held {
                events.push((at, 0, Event::Far { index: early }));
            }
            held.clear();
        }
        events.push((at, 0, Event::Far { index }));
    }
    let mic_packets = (sim.seconds * f64::from(RATE)) as usize / sim.read;
    for index in 0..mic_packets {
        let end = ((index + 1) * sim.read) as f64 / f64::from(RATE);
        events.push((end + sim.mic_delivery, 1, Event::Mic { index }));
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

    let mut bytes = vec![0_u8; sim.packet * 4];
    let mut delays = Vec::new();
    let mut zeros: Vec<(f64, f64)> = Vec::new();
    let mut ppms = Vec::new();
    let mut expected: Option<f64> = None;
    let (mut handed, mut read) = (0, 0);
    for (now, _, event) in events {
        match event {
            Event::Far { index } => {
                for (frame, word) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    word.copy_from_slice(&value(index * sim.packet + frame).to_le_bytes());
                }
                let end = ((index + 1) * sim.packet) as f64 / far_rate;
                fifo.arrived(
                    now,
                    sim.stamped.then_some(end),
                    sim.packet,
                    Some(&bytes),
                    sim.flagged.contains(&index),
                );
            }
            Event::Mic { index } => {
                let end = ((index + 1) * sim.read) as f64 / f64::from(RATE);
                let out = fifo.read(now, Some(end), sim.read);
                handed += out.len();
                read += sim.read;
                // The last frame of the read: the far frame handed over with the microphone frame
                // recorded at `end`, less a frame.
                let last = out.last().copied().unwrap_or(0.0);
                let mic_time = end - 1.0 / f64::from(RATE);
                let step = sim.read as f64 * (1.0 + sim.ppm * 1e-6);
                let guess = expected.unwrap_or(mic_time * far_rate);
                expected = Some(guess + step);
                let delay = if last >= 1.0 {
                    let fraction = f64::from(last - 1.0) * RAMP as f64;
                    let wraps = ((guess - fraction) / RAMP as f64).round();
                    let n = fraction + wraps * RAMP as f64;
                    // Near the ramp's wrap the interpolator rings: the last three frames must
                    // climb as the ramp does.
                    let slope = (1.0 + sim.ppm * 1e-6) / RAMP as f64;
                    let climbs = out.len() >= 3
                        && out[out.len() - 3..].windows(2).all(|pair| {
                            (f64::from(pair[1] - pair[0]) - slope).abs() < slope * 0.05
                        });
                    let near_wrap = !climbs || !(32.0..RAMP as f64 - 32.0).contains(&fraction);
                    expected = Some(n + step);
                    (!near_wrap).then(|| mic_time - n / far_rate)
                } else {
                    None
                };
                if out.contains(&0.0) {
                    let from = end - sim.read as f64 / f64::from(RATE);
                    match zeros.last_mut() {
                        Some(span) if (span.1 - from).abs() < 1e-6 => span.1 = end,
                        _ => zeros.push((from, end)),
                    }
                }
                delays.push((end, delay));
                ppms.push((end, fifo.ppm()));
            }
        }
    }
    Run {
        delays,
        fifo,
        handed,
        read,
        zeros,
        ppms,
    }
}

const MS: f64 = 1e-3;

#[test]
fn the_far_end_is_held_at_one_small_delay_whatever_the_two_clocks_do() {
    let goal = far_targets(480, 480, RATE, false).goal() as f64 / f64::from(RATE);
    assert!(goal <= 20.0 * MS, "the fill is {goal} s: more than 20 ms");
    for ppm in [0.0, 300.0, -300.0, 1000.0, -4000.0] {
        let run = simulate(&Sim::new(ppm, 120.0));
        let (low, high) = run.spread(30.0, 120.0);
        let (early, late) = (run.mean(59.0, 61.0), run.mean(118.0, 120.0));
        println!(
            "{ppm:+} ppm: delay {:.2}..{:.2} ms after 30 s, {:.3} -> {:.3} ms over the last \
             minute, the loop at {:+.1} ppm, {:?}",
            low / MS,
            high / MS,
            early / MS,
            late / MS,
            run.fifo.ppm(),
            run.fifo.stats()
        );
        assert_eq!(
            run.handed, run.read,
            "one far frame for every microphone frame"
        );
        assert!(
            high - low <= 2.0 * MS,
            "{ppm} ppm: the delay moves {:.2} ms",
            (high - low) / MS
        );
        // 20 ppm over a minute is 1.2 ms: the residual drift the canceller takes.
        assert!(
            (late - early).abs() <= 20e-6 * 60.0,
            "{ppm} ppm: {:.3} ms of drift in the last minute",
            (late - early) / MS
        );
        assert!(
            (run.fifo.ppm() - ppm).abs() <= 20.0,
            "{ppm} ppm: {}",
            run.fifo.ppm()
        );
        assert!(high <= 20.0 * MS && low > 0.0, "{ppm} ppm: {low}..{high}");
        let stats = run.fifo.stats();
        assert_eq!(stats.jumps, 0, "{ppm} ppm: {stats:?}");
        assert_eq!(stats.gap_frames, 0, "{ppm} ppm: {stats:?}");
        assert_eq!(stats.quiet_spells, 0, "{ppm} ppm: {stats:?}");
        // The start's zeros and nothing after.
        assert!(
            run.zeros.iter().all(|&(_, to)| to < 0.5),
            "{ppm} ppm: zeros at {:?}",
            run.zeros
        );
    }
}

/// Fix round 2, R3: a loopback read by polling takes its packets at the microphone's wakes, and
/// whenever the two clocks' phase brings a packet past a wake — once in about 33 s at 300 ppm, for
/// seconds at a time with the stamps' jitter — one read finds none and the next two. That is the
/// polling's phase, which the polled packet in the FIFO's fill is there for (`far_targets`), not
/// a burst: counted as one, it raised the drift control's lift by a packet for the rest of the
/// stream, the loop swung to -690 ppm for -300 and the far end's delay walked 2 ms over 15 s
/// (AEC3 then had the echo only 16-26 dB down for about 10 s). The delay must stand still from
/// the loop's acquisition on, the loop must stay with the clocks, and no read may run short.
#[test]
fn a_polled_loopback_holds_its_delay_through_the_polls_phase() {
    for ppm in [0.0, 300.0, -300.0, 1000.0, -1000.0, -4000.0] {
        let mut sim = Sim::new(ppm, 120.0);
        sim.polled = true;
        let run = simulate(&sim);
        let (low, high) = run.spread(10.0, 120.0);
        let swing = run
            .ppms
            .iter()
            .filter(|(at, _)| *at >= 10.0)
            .map(|(_, loop_ppm)| (loop_ppm - ppm).abs())
            .fold(0.0, f64::max);
        let stats = run.fifo.stats();
        println!(
            "polled, {ppm:+} ppm: delay {:.2}..{:.2} ms after 10 s, the loop at most {swing:.1} \
             ppm off the clocks, {stats:?}",
            low / MS,
            high / MS
        );
        assert_eq!(run.handed, run.read);
        assert!(
            high - low <= 0.3 * MS,
            "{ppm} ppm: the delay moves {:.2} ms",
            (high - low) / MS
        );
        assert!(swing <= 30.0, "{ppm} ppm: the loop {swing:.1} ppm off");
        assert_eq!(stats.late_frames, 0, "{ppm} ppm: {stats:?}");
        assert_eq!(stats.jumps, 0, "{ppm} ppm: {stats:?}");
        assert_eq!(stats.gap_frames, 0, "{ppm} ppm: {stats:?}");
        // The start's zeros and nothing after.
        assert!(
            run.zeros.iter().all(|&(_, to)| to < 0.5),
            "{ppm} ppm: zeros at {:?}",
            run.zeros
        );
    }
    // Pauses, and bursts after them, polled: the same delay on either side of each.
    for (ppm, burst) in [(300.0, 1), (-300.0, 2), (-300.0, 4), (1000.0, 8)] {
        let mut sim = Sim::new(ppm, 60.0);
        sim.polled = true;
        sim.quiet = vec![(20.0, 21.0), (35.0, 35.5), (45.0, 47.0)];
        sim.burst_after_quiet = burst;
        let run = simulate(&sim);
        let (low, high) = run.spread(10.0, 60.0);
        let stats = run.fifo.stats();
        println!(
            "polled, {ppm:+} ppm, pauses and bursts of {burst}: delay {:.2}..{:.2} ms, {stats:?}",
            low / MS,
            high / MS
        );
        assert_eq!(run.handed, run.read);
        assert!(
            high - low <= 0.5 * MS,
            "{ppm} ppm, bursts of {burst}: the delay moves {:.2} ms",
            (high - low) / MS
        );
        assert_eq!(stats.jumps, 0, "{ppm} ppm: {stats:?}");
    }
}

#[test]
fn a_gap_in_the_loopback_is_filled_with_as_many_zeros_as_its_stamps_say() {
    for (ppm, lost) in [
        (0.0, vec![1000, 1001]),
        (300.0, vec![2000]),
        (-300.0, vec![3000, 3001, 3002, 3003]),
    ] {
        let mut sim = Sim::new(ppm, 60.0);
        sim.lost = lost.clone();
        let run = simulate(&sim);
        let at = (lost[0] * 480) as f64 / sim.far_rate();
        let (before, after) = (run.mean(at - 2.0, at - 0.5), run.mean(at + 0.5, at + 2.0));
        println!(
            "{ppm:+} ppm, {} lost: delay {:.3} -> {:.3} ms, {:?}",
            lost.len(),
            before / MS,
            after / MS,
            run.fifo.stats()
        );
        assert!(
            (after - before).abs() <= 0.1 * MS,
            "{ppm} ppm: the delay moved"
        );
        let stats = run.fifo.stats();
        // Zeros for the lost packets: by their stamps, made up at a read that found the FIFO
        // short, or as the quiet far end they look like after 20 ms.
        assert!(
            stats.gap_frames + stats.late_frames > 0 || stats.quiet_spells > 0,
            "{stats:?}"
        );
        assert_eq!(stats.jumps, 0, "{stats:?}");
        let gap = run
            .zeros
            .iter()
            .find(|&&(from, to)| to > at && from < at + 0.2)
            .expect("zeros where the packets were lost");
        assert!(gap.1 - gap.0 <= (lost.len() as f64 + 2.0) * 0.01, "{gap:?}");
        assert_eq!(run.handed, run.read);
    }
}

#[test]
fn a_quiet_far_end_is_made_up_with_zeros_and_comes_back_at_the_same_delay() {
    let spans = [
        (20.0, 2.0),
        (30.0, 0.1),
        (40.0, 0.03),
        (50.0, 10.0),
        (64.0, 0.5),
        (70.0, 5.0),
    ];
    for ppm in [0.0, 300.0, -1000.0] {
        let mut sim = Sim::new(ppm, 80.0);
        sim.quiet = spans
            .iter()
            .map(|&(from, length)| (from, from + length))
            .collect();
        let run = simulate(&sim);
        let stats = run.fifo.stats();
        assert_eq!(stats.quiet_spells, spans.len() as u64, "{stats:?}");
        for (from, length) in spans {
            // The far end's time line and the microphone's are one.
            let before = run.mean(from - 3.0, from - 0.1);
            let after = run.mean(from + length + 0.3, from + length + 3.0);
            println!(
                "{ppm:+} ppm, quiet for {length} s: delay {:.3} -> {:.3} ms, loop at {:+.1} ppm, \
                 {stats:?}",
                before / MS,
                after / MS,
                run.fifo.ppm()
            );
            assert!(
                (after - before).abs() <= 0.25 * MS,
                "{ppm} ppm, {length} s: {:.3} -> {:.3} ms",
                before / MS,
                after / MS
            );
            assert_eq!(stats.jumps, 0, "{stats:?}");
            assert!((run.fifo.ppm() - ppm).abs() <= 20.0, "{}", run.fifo.ppm());
            // Q1-F8 (review a8): the loop holds still through the pause, so that it is within
            // 20 ppm of the clocks at every read in the 0.3-3 s after it, not swinging back to
            // them as the output lane's quiet path did.
            let swing = run
                .ppms
                .iter()
                .filter(|(at, _)| *at >= from + length + 0.3 && *at < from + length + 3.0)
                .map(|(_, seen)| (seen - ppm).abs())
                .fold(0.0, f64::max);
            assert!(
                swing <= 20.0,
                "{ppm} ppm, {length} s: {swing:.1} ppm off after it"
            );
            assert_eq!(run.handed, run.read);
            // Zeros were handed over for the quiet spell.
            assert!(
                run.zeros
                    .iter()
                    .any(|&(a, b)| a <= from + length * 0.5 && b >= from + length * 0.5),
                "{:?}",
                run.zeros
            );
        }
    }
}

#[test]
fn a_burst_after_silence_lands_where_its_stamps_say() {
    for burst in [2, 4, 8] {
        let mut sim = Sim::new(300.0, 40.0);
        sim.quiet = vec![(15.0, 16.0), (25.0, 25.5)];
        sim.burst_after_quiet = burst;
        let run = simulate(&sim);
        let stats = run.fifo.stats();
        let (low, high) = run.spread(10.0, 40.0);
        println!(
            "bursts of {burst} after a pause: delay {:.2}..{:.2} ms, {stats:?}",
            low / MS,
            high / MS
        );
        assert!(
            high - low <= 2.0 * MS,
            "{burst}: {:.2} ms",
            (high - low) / MS
        );
        assert_eq!(stats.jumps, 0);
        assert_eq!(run.handed, run.read);
    }
}

#[test]
fn a_late_packet_moves_nothing() {
    let mut sim = Sim::new(-300.0, 40.0);
    sim.late = (100..4000).step_by(37).collect();
    let run = simulate(&sim);
    let (low, high) = run.spread(10.0, 40.0);
    let stats = run.fifo.stats();
    println!(
        "a packet a period late every 37th: delay {:.2}..{:.2} ms, {stats:?}",
        low / MS,
        high / MS
    );
    // Within the 2 ms either way the canceller is to be held to.
    assert!(high - low <= 4.0 * MS);
    assert_eq!(stats.jumps, 0);
    assert_eq!(stats.gap_frames, 0);
    assert_eq!(run.handed, run.read);
}

#[test]
fn a_backlog_at_the_start_is_dropped_down_to_the_fill() {
    let mut sim = Sim::new(0.0, 20.0);
    sim.backlog = 0.15;
    let run = simulate(&sim);
    let goal = far_targets(480, 480, RATE, false).goal() as f64 / f64::from(RATE);
    let (low, high) = run.spread(1.0, 20.0);
    println!(
        "a 150 ms backlog: delay {:.2}..{:.2} ms (goal {:.2}), {:?}",
        low / MS,
        high / MS,
        goal / MS,
        run.fifo.stats()
    );
    assert!(high <= goal + 6.0 * MS && low >= goal - 6.0 * MS);
    assert!(run.fifo.stats().dropped_frames > 0);
    assert_eq!(run.handed, run.read);
}

#[test]
fn a_loopback_without_stamps_still_holds_its_delay() {
    let mut sim = Sim::new(300.0, 60.0);
    sim.stamped = false;
    let run = simulate(&sim);
    let (low, high) = run.spread(30.0, 60.0);
    println!(
        "no stamps: delay {:.2}..{:.2} ms, {:?}",
        low / MS,
        high / MS,
        run.fifo.stats()
    );
    assert!(high - low <= 4.0 * MS);
    assert_eq!(run.handed, run.read);
}

#[test]
fn a_discontinuity_on_the_first_packet_after_the_start_is_not_counted() {
    let mut sim = Sim::new(0.0, 2.0);
    sim.flagged = vec![0];
    assert_eq!(simulate(&sim).fifo.stats().discontinuities, 0);
    sim.flagged = vec![0, 50];
    assert_eq!(simulate(&sim).fifo.stats().discontinuities, 1);
}

#[test]
fn the_delay_hint_errs_early_and_stays_in_range() {
    use std::time::Duration;
    // 30 ms of render, a 13.4 ms FIFO: 30 - 13.4 - 10. The microphone stream's latency is not
    // part of it (review a1): the FIFO pairs the two sides by their stamps.
    assert_eq!(delay_hint_ms(Duration::from_millis(30), 641.0, RATE), 7);
    // Twice a 10 ms period, the usual case, errs early to nothing.
    assert_eq!(delay_hint_ms(Duration::from_millis(20), 641.0, RATE), 0);
    assert_eq!(delay_hint_ms(Duration::ZERO, 641.0, RATE), 0);
    assert_eq!(
        delay_hint_ms(Duration::from_secs(2), 0.0, RATE),
        MAX_DELAY_HINT_MS
    );
    assert_eq!(delay_hint_ms(Duration::from_millis(30), f64::NAN, RATE), 20);
}

/// Review a5: what each microphone packet takes from the FIFO (`FarFeed`, the stream thread's
/// `FarSide::feed`). At equal rates exactly as many far frames as the packet has; at a far device
/// that refused 48 kHz (44.1 kHz) the nominal ratio, the fraction carried over so that the total
/// never drifts by a frame, whatever the packets' lengths; and a packet longer than
/// `MOST_READ_FRAMES` read in pieces whose ends step back from the packet's last frame.
#[test]
fn each_microphone_packet_takes_its_length_of_far_end_at_the_nominal_ratio() {
    let total = |feed: &mut FarFeed, lengths: &[usize]| {
        let mut taken = 0_usize;
        for &frames in lengths {
            feed.pieces(frames, |n, _| taken += n);
        }
        taken
    };
    let mut equal = FarFeed::new(RATE, RATE);
    assert_eq!(equal.nominal(), 1.0);
    for frames in [480, 1, 479, 4097] {
        assert_eq!(total(&mut equal, &[frames]), frames, "equal rates");
    }
    let mut slow = FarFeed::new(44_100, RATE);
    let mut per_packet = Vec::new();
    for _ in 0..100 {
        per_packet.push(total(&mut slow, &[480]));
    }
    assert!(per_packet.iter().all(|&n| n == 441), "{per_packet:?}");
    // Odd lengths: the total is the nominal ratio's, rounded down, after every packet — never a
    // frame short from rounding.
    let mut slow = FarFeed::new(44_100, RATE);
    let (mut mic, mut far) = (0_usize, 0_usize);
    for k in 0..5_000_u64 {
        let frames = 1 + (noise(k, 9) * 1_000.0) as usize;
        mic += frames;
        far += total(&mut slow, &[frames]);
        assert_eq!(
            far,
            mic * 44_100 / RATE as usize,
            "after {mic} microphone frames"
        );
    }
    // A long packet: pieces of at most MOST_READ_FRAMES, ending where the frames they stand for
    // end on the microphone's time line, the last at the packet's last frame.
    let mut equal = FarFeed::new(RATE, RATE);
    let mut pieces = Vec::new();
    equal.pieces(10_000, |n, behind| pieces.push((n, behind)));
    let expected = [
        (
            MOST_READ_FRAMES,
            (10_000 - MOST_READ_FRAMES) as f64 / f64::from(RATE),
        ),
        (
            MOST_READ_FRAMES,
            (10_000 - 2 * MOST_READ_FRAMES) as f64 / f64::from(RATE),
        ),
        (10_000 - 2 * MOST_READ_FRAMES, 0.0),
    ];
    assert_eq!(pieces.len(), expected.len(), "{pieces:?}");
    for ((n, behind), (want_n, want_behind)) in pieces.iter().zip(expected) {
        assert_eq!(*n, want_n);
        assert!((behind - want_behind).abs() < 1e-12, "{pieces:?}");
    }
    // At 44.1 kHz the far frames left stand for proportionally more microphone time.
    let mut slow = FarFeed::new(44_100, RATE);
    let mut pieces = Vec::new();
    slow.pieces(20_000, |n, behind| pieces.push((n, behind)));
    let far_total: usize = pieces.iter().map(|(n, _)| n).sum();
    assert_eq!(far_total, 18_375, "20 000 x 44 100 / 48 000");
    let first_left = (far_total - pieces[0].0) as f64;
    assert!(
        (pieces[0].1 - first_left / 44_100.0).abs() < 1e-12,
        "{pieces:?}"
    );
    assert_eq!(pieces.last().map(|(_, behind)| *behind), Some(0.0));
}

mod allocations {
    //! Nothing the stream thread calls on the FIFO allocates after [`FarFifo::new`]: through a
    //! start, a quiet spell, a gap, a burst, a backlog and a late packet.

    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use super::*;

    thread_local! {
        static COUNTING: Cell<bool> = const { Cell::new(false) };
        static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    }

    fn count() {
        let _ = COUNTING.try_with(|on| {
            if on.get() {
                let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
            }
        });
    }

    struct Counting;

    // SAFETY: every call goes unchanged to the system allocator; this only counts them.
    #[allow(unsafe_code)]
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count();
            // SAFETY: the caller's contract, passed on.
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            count();
            // SAFETY: the caller's contract, passed on.
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            // SAFETY: the caller's contract, passed on.
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            count();
            // SAFETY: the caller's contract, passed on.
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    /// Run `f` and say how many allocations this thread made in it.
    fn allocations_in(f: impl FnOnce()) -> usize {
        ALLOCATIONS.with(|n| n.set(0));
        COUNTING.with(|on| on.set(true));
        f();
        COUNTING.with(|on| on.set(false));
        ALLOCATIONS.with(Cell::get)
    }

    #[test]
    fn the_fifo_allocates_nothing_after_it_is_made() {
        let mut fifo = FarFifo::new(2, RATE, 480, 480, false);
        let packet = vec![0_u8; 480 * 2 * 4];
        let made = allocations_in(|| {
            let mut sum = 0.0_f32;
            let mut now = 0.0;
            for index in 0..6000_usize {
                now += 0.01;
                let quiet = (1500..1700).contains(&index);
                let lost = index % 997 == 0;
                if !quiet && !lost {
                    let backlog = index == 0 || index == 1700;
                    let recorded = if backlog { now - 0.15 } else { now - 0.001 };
                    fifo.arrived(now, Some(recorded), 480, Some(&packet), index == 3000);
                    if index % 401 == 0 {
                        // A burst: the next two at once.
                        fifo.arrived(now, Some(now), 480, None, false);
                    }
                }
                if index % 53 != 0 {
                    sum += fifo.read(now + 0.0005, Some(now), 480).iter().sum::<f32>();
                }
            }
            assert!(sum.is_finite());
        });
        assert_eq!(made, 0, "the FIFO allocated on the stream thread");
    }

    /// Nothing the stream thread calls on the microphone lane's DSP allocates once its canceller
    /// is installed: the far end handed over, the block through the canceller, the presence test
    /// and the voice chain, the snapshot read with the makeup gain capped, and the findings read
    /// once a second — over 30 s in which the presence test judges seconds.
    #[test]
    fn the_lane_with_its_canceller_and_presence_test_allocates_nothing_per_block() {
        use crate::lane_dsp::Echo;
        use crate::wasapi::presence::Presence;
        use crossfx_aec::{AecConfig, EchoCanceller};

        let (lanes, _handover) = crate::lane_dsp::tests::lanes_for_tests();
        let mut dsp = lanes.input;
        dsp.set_format(RATE as f32, 2);
        dsp.begin_pair();
        let canceller = EchoCanceller::new(AecConfig::new(RATE, 2, 1)).expect("a canceller");
        let latency = canceller.latency_frames();
        if let Some(input) = dsp.as_input_mut() {
            drop(input.install_echo(Some(Box::new(Echo {
                canceller,
                microphone: "mic".to_owned(),
                far: "speakers".to_owned(),
                formats: [(RATE, 2), (RATE, 1)],
                presence: Presence::new(RATE, 2, RATE, 1, latency, 20),
            }))));
        }
        // A far end of 300 ms bursts and 300 ms pauses; its echo 20 ms later, 25 dB down, over a
        // -70 dBFS floor, in both microphone channels.
        let far_at = |n: usize| -> f32 {
            if (n / 480) % 60 < 30 {
                0.1 * (noise(n as u64, 1) as f32 - 0.5)
            } else {
                0.0
            }
        };
        let blocks = 3000;
        let fars: Vec<Vec<f32>> = (0..blocks)
            .map(|b| (b * 480..(b + 1) * 480).map(far_at).collect())
            .collect();
        let mics: Vec<Vec<u8>> = (0..blocks)
            .map(|b| {
                (b * 480..(b + 1) * 480)
                    .flat_map(|n| {
                        let echo = n.checked_sub(960).map_or(0.0, far_at) * 0.056;
                        let floor = 0.000_3 * (noise(n as u64, 2) as f32 - 0.5);
                        [echo + floor; 2]
                    })
                    .flat_map(f32::to_le_bytes)
                    .collect()
            })
            .collect();
        let mut judged = 0;
        let made = allocations_in(|| {
            let mut sum = 0.0_f32;
            for (index, (far, mic)) in fars.iter().zip(&mics).enumerate() {
                dsp.refresh();
                if let Some(input) = dsp.as_input_mut() {
                    input.analyze_far_end(far);
                }
                if let Some(out) = dsp.process_bytes(mic, 2) {
                    sum += out.iter().sum::<f32>();
                }
                if index % 100 == 99
                    && let Some((_, verdict, _)) = dsp
                        .as_input_mut()
                        .and_then(crate::lane_dsp::InputDsp::echo_findings)
                {
                    judged = verdict.judged;
                }
            }
            assert!(sum.is_finite());
        });
        assert!(judged > 0, "the presence test judged seconds");
        assert_eq!(made, 0, "the lane allocated on the stream thread");
    }
}

mod with_the_canceller {
    //! The FIFO, its interpolator and its drift control in front of the canceller, against the
    //! bench of `crossfx-aec`'s measurements (`crates/crossfx-aec/tests/common`): the far end on a
    //! clock 300 ppm fast, its echo in the microphone on the microphone's clock, the far end
    //! through the FIFO onto the microphone's clock. The echo must be cancelled as with no drift
    //! (`tests/measurements.rs`, `STEADY_DB`), and the FIFO neither jump nor reset.

    use crossfx_aec::{AecConfig, EchoCanceller};

    use super::*;

    /// `crates/crossfx-aec/tests/measurements.rs`'s steady target.
    const STEADY_DB: f64 = 25.0;

    /// What the FIFO must keep of it: within a few dB of the 51-52 dB the bench gives with no
    /// drift at all, so that a far end whose delay walks — as a polled loopback's did at 300 ppm
    /// slow, 25.3 dB overall and 16 dB for seconds (fix round 2, R3) — fails here rather than
    /// passing just above the steady target.
    const THROUGH_FIFO_DB: f64 = 45.0;
    const _: () = assert!(THROUGH_FIFO_DB > STEADY_DB);

    /// One run of the bench: a far device at `far_nominal` Hz on a clock `ppm` fast, its loopback
    /// packets of 10 ms stamped and delivered up to 2.5 ms late, each in a wake of its own when
    /// evented and at the microphone's wake when `polled`; the far end read through the FIFO for
    /// each microphone packet as the stream thread reads it (`FarFeed`). The echo removed from
    /// 10 s on, in dB.
    fn through_the_fifo(far_nominal: u32, ppm: f64, polled: bool) -> f64 {
        let seconds = 40.0;
        let far_rate = f64::from(far_nominal) * (1.0 + ppm * 1e-6);
        // Far frames per microphone frame, as the clocks really run.
        let ratio = far_rate / f64::from(RATE);
        let far_len = (seconds * far_rate) as usize + 4800;
        let mic_len = (seconds * f64::from(RATE)) as usize;
        let (far, active) = common::speech(
            far_nominal,
            far_len as f64 / f64::from(far_nominal),
            11,
            -20.0,
        );
        // The far end as the microphone's clock hears it, delayed by the echo path.
        let far_f64: Vec<f64> = far.iter().map(|&x| f64::from(x)).collect();
        let heard = common::resample(&far_f64, ratio, mic_len);
        let heard: Vec<f32> = heard.iter().map(|&x| x as f32).collect();
        let h = common::impulse_response(common::Path::Crosstalk, RATE, 3);
        let gain = 10f64.powf(-25.0 / 20.0);
        let h: Vec<f64> = h.iter().map(|x| x * gain).collect();
        let delay = (0.060 * f64::from(RATE)) as usize;
        let echo = common::convolve(&heard, &h, delay);
        let floor = common::noise(mic_len, 5, -90.0);
        let mic: Vec<f32> = echo
            .iter()
            .zip(&floor)
            .map(|(e, n)| (*e + f64::from(*n)) as f32)
            .collect();

        let packet = far_nominal as usize / 100;
        let mut fifo = FarFifo::new(1, far_nominal, packet, 480, polled);
        let mut feed = FarFeed::new(far_nominal, RATE);
        let mut aec = EchoCanceller::new(AecConfig {
            sample_rate: RATE,
            capture_channels: 1,
            render_sample_rate: far_nominal,
            render_channels: 1,
        })
        .expect("a canceller");
        // As the stream thread hints it: the FIFO's fill brought to the microphone's rate.
        aec.set_stream_delay_ms(delay_hint_ms(
            std::time::Duration::from_millis(50),
            fifo.set_point() / feed.nominal(),
            RATE,
        ));
        let mut out = mic.clone();
        let (mut next_far, mut bytes) = (0_usize, vec![0_u8; packet * 4]);
        let (mut mic_frames, mut far_frames) = (0_usize, 0_usize);
        for (index, chunk) in out.chunks_mut(480).enumerate() {
            let end = ((index + 1) * 480) as f64 / f64::from(RATE);
            let now = end + 0.0005;
            loop {
                let far_end = ((next_far + 1) * packet) as f64 / far_rate;
                let came = far_end + 0.0005 + 0.002 * noise(next_far as u64, 3);
                if came > now {
                    break;
                }
                for (frame, word) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let sample = far.get(next_far * packet + frame).copied().unwrap_or(0.0);
                    word.copy_from_slice(&sample.to_le_bytes());
                }
                let at = if polled { now } else { came };
                fifo.arrived(at, Some(far_end), packet, Some(&bytes), false);
                next_far += 1;
            }
            feed.pieces(chunk.len(), |n, behind| {
                far_frames += n;
                aec.analyze_render(fifo.read(now, Some(end - behind), n));
            });
            mic_frames += chunk.len();
            aec.process_capture(chunk);
        }
        // The two sides at the nominal ratio, to the frame.
        let due = mic_frames as f64 * feed.nominal();
        assert!(
            (due - far_frames as f64).abs() < 1.0,
            "{far_frames} for {due}"
        );
        // Echo against what is left of it, over 250 ms windows where the far end sounds, from
        // 10 s on; the output lags the input by the canceller's latency.
        let lag = aec.latency_frames();
        let window = (0.25 * f64::from(RATE)) as usize;
        let far_delay = (delay as f64 * ratio) as usize;
        let (mut e, mut o) = (0.0, 0.0);
        let start = 10 * RATE as usize;
        for from in (start..mic_len - window - lag).step_by(window) {
            let far_at = (from as f64 * ratio) as usize;
            if !active
                .get(far_at.saturating_sub(far_delay)..far_at)
                .is_some_and(|a| a.iter().any(|&x| x))
            {
                continue;
            }
            e += echo[from..from + window].iter().map(|x| x * x).sum::<f64>();
            o += out[from + lag..from + lag + window]
                .iter()
                .map(|&x| f64::from(x) * f64::from(x))
                .sum::<f64>();
        }
        let erle = 10.0 * (e / o.max(1e-30)).log10();
        let mut track = Vec::new();
        for second in (0..mic_len / RATE as usize - 1).step_by(5) {
            let (mut e, mut o) = (0.0, 0.0);
            let a = second * RATE as usize;
            let b = (a + 5 * RATE as usize).min(mic_len - lag);
            for k in a..b {
                e += echo[k] * echo[k];
                o += f64::from(out[k + lag]) * f64::from(out[k + lag]);
            }
            track.push(format!("{:.1}", 10.0 * (e / o.max(1e-30)).log10()));
        }
        let stats = fifo.stats();
        println!(
            "{far_nominal} Hz far end, {ppm:+} ppm through the FIFO, polled {polled}: echo down \
             {erle:.1} dB from 10 s on, per 5 s {track:?} dB; the loop at {:+.1} ppm; AEC3 {:?}; \
             {stats:?}",
            fifo.ppm(),
            aec.stats()
        );
        assert_eq!(stats.jumps, 0, "{stats:?}");
        // AEC3 frames 10 ms on either side: as many of each (exactly, at equal rates).
        let frames = aec.stats();
        if far_nominal == RATE {
            assert_eq!(frames.capture_frames, frames.render_frames);
        }
        assert!(
            frames.capture_frames.abs_diff(frames.render_frames) <= 1,
            "{frames:?}"
        );
        erle
    }

    #[test]
    fn the_echo_is_cancelled_through_the_fifo_at_300_ppm() {
        for (ppm, polled) in [
            (0.0, false),
            (300.0, false),
            (-300.0, false),
            (300.0, true),
            (-300.0, true),
        ] {
            let erle = through_the_fifo(RATE, ppm, polled);
            assert!(erle >= THROUGH_FIFO_DB, "{ppm} ppm: {erle:.1} dB");
        }
    }

    /// Review a5: a far device that refuses the conversion to 48 kHz is looped back at its own
    /// 44.1 kHz — the FIFO at 44.1 kHz, AEC3 resampling the nominal rate inside, `FarFeed` taking
    /// 441 far frames for every 480 — and the echo is cancelled through the same FIFO at 300 ppm.
    #[test]
    fn a_44_1_khz_far_end_is_cancelled_through_the_fifo_at_300_ppm() {
        for (ppm, polled) in [
            (300.0, false),
            (-300.0, false),
            (300.0, true),
            (-300.0, true),
        ] {
            let erle = through_the_fifo(44_100, ppm, polled);
            assert!(erle >= THROUGH_FIFO_DB, "{ppm} ppm: {erle:.1} dB");
        }
    }
}
