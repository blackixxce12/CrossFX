//! Exploration: a recorded trace (ringtrace) through the lane's own code.
use super::*;

struct Pkt {
    at: f64,
    stamp: f64,
    silent: bool,
}

fn load(dir: &str) -> (Vec<Pkt>, Vec<f64>) {
    let read = |name: &str| std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
    let rows = |text: String, tag: &'static str| -> Vec<Vec<f64>> {
        text.lines()
            .filter(|line| line.starts_with(tag))
            .map(|line| {
                line.split(' ')
                    .skip(1)
                    .map(|v| v.parse().unwrap())
                    .collect()
            })
            .collect()
    };
    let packets = rows(read("in.txt"), "p ");
    let wakes = rows(read("out.txt"), "w ");
    let zero = packets[0][0].min(wakes[0][0]) - 1e5;
    (
        packets
            .iter()
            .map(|p| Pkt {
                at: (p[0] - zero) / 1e7,
                stamp: (p[4] - zero) / 1e7,
                silent: p[2] as u32 & 2 != 0,
            })
            .collect(),
        wakes
            .iter()
            .filter(|w| w[2] > 0.0)
            .map(|w| (w[0] - zero) / 1e7)
            .collect(),
    )
}

#[test]
fn replay_a_trace() {
    let Ok(dirs) = std::env::var("CROSSFX_RING_REPLAY") else {
        return;
    };
    let every: f64 = std::env::var("EVERY").map_or(10.0, |v| v.parse().unwrap());
    for dir in dirs.split(';') {
        for from in std::env::var("FROM").map_or(vec![0.0], |v| {
            v.split(',').map(|v| v.parse().unwrap()).collect()
        }) {
            one(dir, from, every);
        }
    }
}

fn one(dir: &str, from: f64, every: f64) {
    let (packets, wakes) = load(dir);
    let targets = Targets::new(quantum_frames(48_000), 480, 480);
    let mut lane = LaneRing::new(
        DeviceDirection::Output,
        targets,
        1,
        48_000,
        crate::RING_CAPACITY_FRAMES - HISTORY_FRAMES,
    );
    let shared = StreamShared::new(false, 1.0);
    let device = Device {
        padding: Cell::new(0),
        buffer: 4800,
        playing: Cell::new(false),
        audio: false,
        out: RefCell::new(Vec::new()),
        last: Cell::new(None),
        steepest: Cell::new(0.0),
        line: RefCell::new(vec![(0.0, 0.0)]),
    };
    let silence = vec![0.0_f32; crate::RING_CAPACITY_FRAMES];
    let block = vec![1e-3_f32; 480];
    let mut events: Vec<(f64, bool)> = wakes.iter().map(|&t| (t, true)).collect();
    events.extend(packets.iter().map(|p| (p.at, false)));
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut next = packets.partition_point(|p| p.at < from);
    let first = next;
    let (mut pushed, mut written, mut pos, mut glitches) = (0_usize, 0_usize, 0.0_f64, 0);
    // (time, output frames, source position) at every write; (time, delay, ppm, len, set point)
    let mut line: Vec<(f64, f64, f64)> = Vec::new();
    let mut seen: Vec<(f64, f64, f64, usize, f64)> = Vec::new();
    for &(t, pass) in events.iter().filter(|e| e.0 >= from) {
        if pass && device.playing.get() {
            let padding = device.padding.get();
            if padding < 480 {
                glitches += 1;
            }
            device.padding.set(padding.saturating_sub(480));
        }
        while next < packets.len() && packets[next].at <= t {
            let p = &packets[next];
            next += 1;
            let recorded = Some(p.stamp + 0.01);
            if lane.arrived(t, recorded, 480, !p.silent).is_some() {
                let lost = lane.take_lost();
                if lost > 0 {
                    lane.push(&silence[..lost]);
                }
                lane.push(&block);
            }
            pushed = (next - first) * 480;
        }
        lane.settle_idle(t);
        let (before, ratio) = (device.padding.get(), lane.drift.ratio());
        let at = pushed as f64 - lane.ring.len() as f64;
        lane.render(&device, &shared, t, |ring, frames| {
            ring.push(&silence[..frames])
        })
        .unwrap();
        let wrote = device.padding.get() - before;
        if wrote > 0 {
            line.push((t, written as f64, pos));
            written += wrote;
            pos += wrote as f64 * ratio;
            let k = first + ((at / 480.0).floor().max(0.0) as usize).min(packets.len() - 1 - first);
            let stamp = packets[k].stamp + (at - (k - first) as f64 * 480.0) / 48_000.0;
            let delay = (t + before as f64 / 48_000.0 - stamp) * 1e3;
            seen.push((
                t - from,
                delay,
                lane.drift.ppm(),
                lane.ring.len(),
                lane.drift.set_point(),
            ));
        }
    }
    // The benchmark's skip detector at its most sensitive: the line through 50 ms carried 75 ms on.
    let mut off: Vec<(f64, f64)> = Vec::new();
    for i in 5..line.len().saturating_sub(8) {
        let a = line[i - 5];
        let b = line[i];
        let slope = (b.2 - a.2) / (b.1 - a.1);
        let c = line[i + 7];
        off.push((b.0 - from, c.2 - (b.2 + slope * (c.1 - b.1))));
    }
    let skips = |lo: f64, hi: f64| {
        let (mut n, mut last) = (0, f64::MIN);
        for o in off
            .iter()
            .filter(|o| (lo..hi).contains(&o.0) && o.1.abs() > 0.34)
        {
            if o.0 - last > 0.5 {
                n += 1;
            }
            last = o.0;
        }
        n
    };
    let worst = |lo: f64, hi: f64| {
        off.iter()
            .filter(|o| (lo..hi).contains(&o.0))
            .map(|o| o.1.abs())
            .fold(0.0, f64::max)
    };
    let ppm = |lo: f64, hi: f64| {
        seen.iter()
            .filter(|s| (lo..hi).contains(&s.0))
            .map(|s| s.2.abs())
            .fold(0.0, f64::max)
    };
    let load = |v: &std::sync::atomic::AtomicU64| v.load(Ordering::Relaxed);
    println!(
        "== {} from {from}: underruns {} resyncs {} starved {} jumps {} dropped {} glitches {glitches}; skips 0-10 s {} / after {}; worst off {:.2} / {:.2} frames; ppm {:.0} / {:.0}",
        dir.rsplit('/').next().unwrap(),
        load(&shared.underruns),
        load(&shared.resyncs),
        load(&shared.starved),
        load(&shared.jumps),
        load(&shared.dropped),
        skips(0.0, 10.0),
        skips(10.0, 1e9),
        worst(0.0, 10.0),
        worst(10.0, 1e9),
        ppm(0.0, 10.0),
        ppm(10.0, 1e9)
    );
    let mut at = 0.0;
    while at < seen.last().map_or(0.0, |s| s.0) {
        let v: Vec<_> = seen
            .iter()
            .filter(|s| (at..at + every).contains(&s.0))
            .collect();
        if let (Some(a), Some(z)) = (v.first(), v.last()) {
            let lens = v.iter().map(|s| s.3);
            let (lo, hi) = v
                .iter()
                .fold((f64::MAX, f64::MIN), |m, s| (m.0.min(s.2), m.1.max(s.2)));
            println!(
                "{at:6.1} delay {:.2}..{:.2} ppm {lo:.0}..{hi:.0} ring {}..{} set {:.0}",
                a.1,
                z.1,
                lens.clone().min().unwrap(),
                lens.max().unwrap(),
                z.4
            );
        }
        at += every;
    }
}

#[test]
fn one_burst_case() {
    if std::env::var("BURST").is_err() {
        return;
    }
    let mut s = Scenario::new(100.0, 144, 480, 60.0);
    s.burst_size = 10;
    s.stamps = None;
    s.gap = Some((40.0, 40.5));
    let run = simulate(&s);
    println!(
        "underruns {} jumps {:?} dry {:?}",
        run.underruns, run.jumped_at, run.dry_at
    );
    let mut last = 0.0;
    for seen in &run.seen {
        if seen.t - last
            > if (39.8..42.5).contains(&seen.t) {
                0.05
            } else {
                2.0
            }
        {
            last = seen.t;
            println!(
                "{:.2} ppm {:.0} error {:.0} len {} set {:.0}",
                seen.t, seen.ppm, seen.error, seen.len, seen.set_point
            );
        }
    }
}
