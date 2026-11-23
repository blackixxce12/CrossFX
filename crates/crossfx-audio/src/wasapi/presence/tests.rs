//! The lane's presence test through its own accounting — its 1 ms far-end slots, its block rings,
//! its histogram and its lag — on `crossfx-aec`'s bench (`crates/crossfx-aec/tests/common`), fed
//! in the lane's order: the far end of a 10 ms packet, then the packet into the canceller, then
//! what came out. The cases and verdicts are those of the crate's reference model
//! (`tests/measurements.rs::presence_test_per_far_end_second`), with the three items the review
//! deferred to the lane: a release made of seconds that heard nothing taken back (V1), noise that
//! jumps every few hundred milliseconds (V2), and the hint as the lag while AEC3 reports none, the
//! loudest second over the last 30 s, and `echo_left` cleared (V3).

#[allow(dead_code, clippy::all, clippy::pedantic, clippy::nursery)]
#[path = "../../../../crossfx-aec/tests/common/mod.rs"]
mod common;

use crossfx_aec::{AecConfig, EchoCanceller};

use super::*;

const RATE: u32 = 48_000;
const PACKET: usize = 480;

/// What one run said, second by second.
struct Run {
    /// Every judged second, in order.
    judged: Vec<Judged>,
    /// The verdict after each second.
    verdicts: Vec<Verdict>,
    /// Seconds in which the far end played (as the bench's reference counts them: unlagged).
    far_seconds: usize,
    /// Per second, the echo's energy over the output's (the output aligned): the second's ERLE.
    erle: Vec<f64>,
}

impl Run {
    /// The first second after which the cap was released, if ever.
    fn released(&self) -> Option<usize> {
        self.verdicts.iter().position(|v| !v.cap_held)
    }

    /// The first second after which `echo_left` was set, if ever.
    fn failed(&self) -> Option<usize> {
        self.verdicts.iter().position(|v| v.echo_left)
    }

    /// The judged seconds from `from` on: the canceller's first seconds are its to converge in.
    fn judged_from(&self, from: u64) -> Vec<Judged> {
        self.judged
            .iter()
            .copied()
            .filter(|j| j.second >= from)
            .collect()
    }
}

/// How a case's signals are changed before the run.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Plain,
    /// The room noise's level swings by this many dB either way, as a sine of this period (s).
    Swing(f64, f64),
    /// The room noise jumps to a new level, within this many dB either way, every this many ms.
    Jumps(f64, usize),
    /// The far end, and so its echo, 20 dB quieter until this second.
    QuietStart(f64),
    /// Only the echo 20 dB quieter until this second: the speakers' volume raised then.
    LouderLater(f64),
    /// The far end stops at this second.
    StopsAt(f64),
    /// The far end never pauses: a steady noise, as music would be.
    NoPauses,
}

struct Case {
    label: &'static str,
    path: common::Path,
    coupling_db: f64,
    noise_dbfs: f64,
    shape: Shape,
    seconds: f64,
    near_from: Option<f64>,
    /// The output is the microphone, delayed as a canceller's would be: one that removes nothing.
    bypass: bool,
}

fn case(label: &'static str, path: common::Path, coupling_db: f64) -> Case {
    Case {
        label,
        path,
        coupling_db,
        noise_dbfs: -70.0,
        shape: Shape::Plain,
        seconds: 30.0,
        near_from: None,
        bypass: false,
    }
}

/// Run `case` through a canceller and the presence test, as the lane runs them.
fn run(case: &Case) -> Run {
    let mut s = common::Scenario::base(120.0, case.path, case.coupling_db);
    s.noise_dbfs = case.noise_dbfs;
    s.seconds = case.seconds;
    s.near_from = case.near_from;
    let mut signals = common::signals(&s);
    let rate = RATE as usize;
    let n = signals.capture.len();
    let delay = (s.delay_ms * f64::from(RATE) / 1000.0) as usize;
    match case.shape {
        Shape::Plain => {}
        Shape::Swing(swing, period) => {
            for (i, noise) in signals.noise.iter_mut().enumerate() {
                let phase = std::f64::consts::TAU * i as f64 / (period * rate as f64);
                *noise *= 10f64.powf(swing * phase.sin() / 20.0);
            }
        }
        Shape::Jumps(swing, every_ms) => {
            let mut rng = common::Rng::new(77);
            let step = every_ms * rate / 1000;
            let mut gain = 1.0;
            for (i, noise) in signals.noise.iter_mut().enumerate() {
                if i % step == 0 {
                    gain = 10f64.powf(rng.range(-swing, swing) / 20.0);
                }
                *noise *= gain;
            }
        }
        Shape::QuietStart(until) => {
            let cut = (until * rate as f64) as usize;
            for v in signals.render.iter_mut().take(cut) {
                *v *= 0.1;
            }
            for v in signals.echo.iter_mut().take(cut + delay) {
                *v *= 0.1;
            }
        }
        Shape::LouderLater(until) => {
            let cut = (until * rate as f64) as usize + delay;
            for v in signals.echo.iter_mut().take(cut) {
                *v *= 0.1;
            }
        }
        Shape::StopsAt(at) => {
            let cut = (at * rate as f64) as usize;
            signals.render[cut..].fill(0.0);
            signals.echo[cut + delay..].fill(0.0);
        }
        Shape::NoPauses => {
            let far = common::noise(signals.render.len(), 9, -20.0);
            let gain = 10f64.powf(case.coupling_db / 20.0);
            signals.render.copy_from_slice(&far);
            for i in 0..n {
                signals.echo[i] = if i >= delay {
                    f64::from(far[i - delay]) * gain
                } else {
                    0.0
                };
            }
        }
    }
    for i in 0..n {
        signals.capture[i] = (signals.echo[i] + signals.near[i] + signals.noise[i]) as f32;
    }

    let mut aec = EchoCanceller::new(AecConfig::new(RATE, 1, 1)).expect("a canceller");
    // The hint the lane's formula gives errs early: 20 ms early here.
    let hint = (s.delay_ms as u32).saturating_sub(20);
    aec.set_stream_delay_ms(hint);
    let latency = aec.latency_frames();
    let mut presence = Presence::new(RATE, 1, RATE, 1, latency, hint);
    assert_eq!(
        presence.lag_ms(),
        hint,
        "the hint until AEC3 reports a delay"
    );
    let mut delayed = std::collections::VecDeque::from(vec![0.0_f32; latency]);
    let mut out = vec![0.0_f32; n];
    let (mut judged, mut verdicts) = (Vec::new(), Vec::new());
    let mut seen = 0;
    let mut chunk = vec![0.0_f32; PACKET];
    for (index, start) in (0..n).step_by(PACKET).enumerate() {
        let end = (start + PACKET).min(n);
        let far = &signals.render[start..end];
        presence.far(far);
        aec.analyze_render(far);
        let chunk = &mut chunk[..end - start];
        chunk.copy_from_slice(&signals.capture[start..end]);
        presence.capture_in(chunk);
        if case.bypass {
            // A canceller that removes nothing: the microphone, its latency later.
            let mut passed = chunk.to_vec();
            aec.process_capture(&mut passed);
            for sample in chunk.iter_mut() {
                delayed.push_back(*sample);
                *sample = delayed.pop_front().unwrap_or(0.0);
            }
        } else {
            aec.process_capture(chunk);
        }
        presence.capture_out(chunk);
        out[start..end].copy_from_slice(chunk);
        let verdict = presence.verdict();
        if verdict.judged > seen {
            seen = verdict.judged;
            judged.extend(presence.last_judged());
        }
        if (index + 1) % (rate / PACKET) == 0 {
            // Once a second, as the stream thread does: AEC3's delay, or the hint.
            presence.set_lag(aec.stats().delay_ms);
            verdicts.push(presence.verdict());
        }
    }
    let far_seconds = (0..n / rate)
        .filter(|&second| {
            let r = &signals.render[second * rate..(second + 1) * rate];
            let mean = r.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>() / rate as f64;
            10.0 * mean.max(1e-30).log10() > f64::from(SILENT_DBFS)
        })
        .count();
    let erle = (0..n / rate)
        .map(|second| {
            let (mut e, mut o) = (0.0, 0.0);
            for k in second * rate..((second + 1) * rate).min(n - latency) {
                e += signals.echo[k] * signals.echo[k];
                o += f64::from(out[k + latency]) * f64::from(out[k + latency]);
            }
            10.0 * (e / o.max(1e-30)).log10()
        })
        .collect();
    Run {
        judged,
        verdicts,
        far_seconds,
        erle,
    }
}

fn print(case: &Case, run: &Run) {
    let judged = run.judged_from(4);
    let range = |f: fn(&Judged) -> f32| {
        judged
            .iter()
            .map(f)
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| {
                (a.min(x), b.max(x))
            })
    };
    let (ci, co) = (range(|j| j.in_contrast), range(|j| j.out_contrast));
    let count = |f: fn(&Judged) -> bool| judged.iter().filter(|j| f(j)).count();
    let last = run.verdicts.last().copied().unwrap_or_default();
    println!(
        "measure: lane presence, {}: {} of {} far-end seconds judged from 4 s; heard {}, removed \
         {}, not removed {}; mic contrast {:.1}..{:.1} dB, output {:.1}..{:.1} dB; cap released \
         after {:?} s, echo_left after {:?} s; at the end {last:?}",
        case.label,
        judged.len(),
        run.far_seconds,
        count(|j| j.heard),
        count(|j| j.removed == Some(true)),
        count(|j| j.removed == Some(false)),
        ci.0,
        ci.1,
        co.0,
        co.1,
        run.released().map(|s| s + 1),
        run.failed().map(|s| s + 1),
    );
}

/// No echo, under a steady and a slowly varying room noise: never heard, the cap released, no
/// echo left, no `removed_db` — never `Some(0)`.
#[test]
fn without_an_echo_nothing_is_heard_and_the_cap_is_released() {
    let x = common::Path::Crosstalk;
    for (label, shape) in [
        ("no echo", Shape::Plain),
        ("no echo, noise +-3 dB / 7 s", Shape::Swing(3.0, 7.0)),
        ("no echo, noise +-5 dB / 7 s", Shape::Swing(5.0, 7.0)),
        ("no echo, noise +-5 dB / 2 s", Shape::Swing(5.0, 2.0)),
        ("no echo, noise +-8 dB / 4 s", Shape::Swing(8.0, 4.0)),
    ] {
        let case = Case {
            shape,
            ..case(label, x, -300.0)
        };
        let run = run(&case);
        print(&case, &run);
        let judged = run.judged_from(4);
        assert!(judged.len() >= 5, "{label}: {} judged", judged.len());
        assert!(judged.iter().all(|j| !j.heard), "{label}: {judged:?}");
        assert!(
            run.released().is_some_and(|s| s < 20),
            "{label}: {:?}",
            run.released()
        );
        assert_eq!(run.failed(), None, "{label}");
        assert!(
            run.verdicts.iter().all(|v| v.removed_db.is_none()),
            "{label}: no removed_db where nothing was heard"
        );
    }
}

/// A noise that jumps to a new level every 100-250 ms (V2): a single second without echo may read
/// "heard" — the limit the design now states — but never three in a row: no `echo_left`, and the
/// cap is released.
#[test]
fn a_noise_that_jumps_never_reads_as_an_echo_left_in() {
    let x = common::Path::Crosstalk;
    for (label, shape) in [
        ("no echo, noise +-8 dB / 250 ms", Shape::Jumps(8.0, 250)),
        ("no echo, noise +-10 dB / 250 ms", Shape::Jumps(10.0, 250)),
        ("no echo, noise +-8 dB / 100 ms", Shape::Jumps(8.0, 100)),
    ] {
        let case = Case {
            shape,
            ..case(label, x, -300.0)
        };
        let run = run(&case);
        print(&case, &run);
        assert_eq!(run.failed(), None, "{label}");
        assert!(run.released().is_some(), "{label}");
        assert!(
            run.verdicts
                .iter()
                .skip(6)
                .all(|v| v.echo_removed != Some(false) || v.echo_heard != Some(true)),
            "{label}: the status, most of five seconds, never says an echo is left: {:?}",
            run.verdicts
        );
    }
}

/// A faint and a moderate headset leak and laptop speakers: heard and removed on every judged
/// second, the cap released, no echo left.
#[test]
fn an_echo_the_canceller_removes_is_heard_removed_and_releases_the_cap() {
    let x = common::Path::Crosstalk;
    for case in [
        case("-40 dB leak", x, -40.0),
        Case {
            shape: Shape::Swing(5.0, 7.0),
            ..case("-40 dB leak, noise +-5 dB / 7 s", x, -40.0)
        },
        case("-25 dB leak", x, -25.0),
        case("-10 dB room", common::Path::Room, -10.0),
        // The far end quiet at first: released early by seconds that hear nothing, and kept
        // released as the echo, heard, is removed.
        Case {
            shape: Shape::QuietStart(15.0),
            ..case("-40 dB leak, far end -20 dB until 15 s", x, -40.0)
        },
    ] {
        let run = run(&case);
        print(&case, &run);
        let judged = run.judged_from(4);
        assert!(
            judged.len() >= 10,
            "{}: {} judged",
            case.label,
            judged.len()
        );
        assert!(
            judged
                .iter()
                .all(|j| j.removed.is_none_or(|removed| removed)),
            "{}: {judged:?}",
            case.label
        );
        assert!(
            judged.iter().filter(|j| j.removed == Some(true)).count() >= 5,
            "{}: {judged:?}",
            case.label
        );
        assert!(
            run.released().is_some_and(|s| s < 15),
            "{}: {:?}",
            case.label,
            run.released()
        );
        assert!(
            run.verdicts.iter().skip(15).all(|v| !v.cap_held),
            "{}: once released, kept",
            case.label
        );
        assert_eq!(run.failed(), None, "{}", case.label);
    }
}

/// `removed_db` within 3 dB of the second's own ERLE where the echo stands 30 dB or more over the
/// near end's noise, and gone once a second passes without a far end.
#[test]
fn removed_db_follows_the_erle_where_the_echo_stands_over_the_noise() {
    for case in [
        Case {
            noise_dbfs: -90.0,
            ..case(
                "-25 dB leak, floor -90 dBFS",
                common::Path::Crosstalk,
                -25.0,
            )
        },
        case("-10 dB room", common::Path::Room, -10.0),
    ] {
        let run = run(&case);
        print(&case, &run);
        let heard: Vec<Judged> = run.judged_from(4).into_iter().filter(|j| j.heard).collect();
        assert!(heard.len() >= 8, "{}: {heard:?}", case.label);
        for j in &heard {
            let removed = f64::from(j.removed_db.expect("a removed_db where heard"));
            let erle = run.erle[j.second as usize];
            println!(
                "measure: lane removed_db, {}: second {} removed_db {removed:.1} dB, ERLE of the \
                 second {erle:.1} dB",
                case.label, j.second
            );
            assert!(
                (removed - erle).abs() <= 3.0,
                "{}: second {}: {removed:.1} against {erle:.1}",
                case.label,
                j.second
            );
        }
    }
    let stops = Case {
        shape: Shape::StopsAt(22.0),
        ..case(
            "-25 dB leak, far end stops at 22 s",
            common::Path::Crosstalk,
            -25.0,
        )
    };
    let run = run(&stops);
    print(&stops, &run);
    assert!(
        run.verdicts.get(20).is_some_and(|v| v.removed_db.is_some()),
        "{:?}",
        run.verdicts.get(20)
    );
    let last = run.verdicts.last().copied().unwrap_or_default();
    assert_eq!(last.removed_db, None, "none for a second without far end");
}

/// A canceller that removes nothing: heard and not removed on every judged second, `echo_left`
/// set, the cap never released — and, where the release came early from seconds that heard
/// nothing (the far end quiet at first, the volume raised later: V1), taken back at the first
/// judged second that hears the echo left in.
#[test]
fn an_echo_left_in_is_found_and_keeps_the_cap() {
    let x = common::Path::Crosstalk;
    let bypassed = |case: Case| Case {
        bypass: true,
        ..case
    };
    for case in [
        bypassed(case("-40 dB leak, bypassed", x, -40.0)),
        bypassed(Case {
            shape: Shape::Swing(5.0, 7.0),
            ..case("-40 dB leak, noise +-5 dB / 7 s, bypassed", x, -40.0)
        }),
        bypassed(case("-25 dB leak, bypassed", x, -25.0)),
        bypassed(case("-10 dB room, bypassed", common::Path::Room, -10.0)),
    ] {
        let run = run(&case);
        print(&case, &run);
        let judged = run.judged_from(4);
        assert!(judged.len() >= 5, "{}: {} judged", case.label, judged.len());
        assert!(
            judged.iter().all(|j| j.removed == Some(false)),
            "{}: {judged:?}",
            case.label
        );
        assert!(run.failed().is_some(), "{}", case.label);
        assert_eq!(run.released(), None, "{}", case.label);
    }
    for case in [
        bypassed(Case {
            shape: Shape::QuietStart(15.0),
            ..case("-40 dB leak, far end -20 dB until 15 s, bypassed", x, -40.0)
        }),
        bypassed(Case {
            shape: Shape::LouderLater(15.0),
            ..case("-40 dB leak, echo -20 dB until 15 s, bypassed", x, -40.0)
        }),
    ] {
        let run = run(&case);
        print(&case, &run);
        let first_left_in = run
            .judged
            .iter()
            .find(|j| j.removed == Some(false))
            .map(|j| j.second as usize)
            .expect("the echo heard, left in");
        assert!(
            // A second is judged as its last output block comes, the canceller's latency after it:
            // in the verdict after the next second.
            run.verdicts
                .iter()
                .skip(first_left_in + 1)
                .all(|v| v.cap_held),
            "{}: the cap held again after second {first_left_in}: {:?}",
            case.label,
            run.verdicts
        );
        assert!(run.failed().is_some(), "{}", case.label);
        assert!(
            run.verdicts.last().is_some_and(|v| v.echo_left),
            "{}",
            case.label
        );
    }
}

/// Long double talk: a few seconds are judged, with the near end silent in the far end's gaps;
/// they read "heard, not removed", so they never release the cap. (The near end is in both of
/// `removed_db`'s sums then, so it can only understate what came off of the echo.)
#[test]
fn double_talk_never_releases_the_cap() {
    let case = Case {
        seconds: 90.0,
        near_from: Some(4.0),
        ..case(
            "-25 dB leak, double talk from 4 s",
            common::Path::Crosstalk,
            -25.0,
        )
    };
    let run = run(&case);
    print(&case, &run);
    let judged = run.judged_from(4);
    assert!(
        judged.len() * 100 <= run.far_seconds * 15,
        "{} judged of {}",
        judged.len(),
        run.far_seconds
    );
    assert!(
        run.verdicts.iter().skip(4).all(|v| v.cap_held),
        "never released after the near end starts"
    );
    assert!(
        judged.iter().all(|j| j.removed != Some(true)),
        "a level test cannot tell the near end from an echo left in: {judged:?}"
    );
    // `removed_db` is a lower bound then (design §9.5): it never says more came off than the
    // same canceller takes off the same echo with the near end silent — the bench's ERLE of that
    // second in the run without double talk.
    let alone = Case {
        near_from: None,
        ..case
    };
    let single = self::run(&alone);
    let mut bounded = 0;
    for j in judged.iter().filter(|j| j.heard) {
        let removed = f64::from(j.removed_db.expect("a removed_db where heard"));
        let erle = single.erle[j.second as usize];
        println!(
            "measure: lane removed_db in double talk: second {} removed_db {removed:.1} dB, ERLE \
             of the second without double talk {erle:.1} dB",
            j.second
        );
        assert!(
            removed <= erle,
            "second {}: {removed:.1} dB over the {erle:.1} dB the canceller removes",
            j.second
        );
        bounded += 1;
    }
    assert!(bounded > 0, "some judged second heard the echo: {judged:?}");
}

/// A far end that never pauses, as music: no floor block, so no floor, and nothing judged.
#[test]
fn a_far_end_without_pauses_has_no_floor_and_nothing_is_judged() {
    let case = Case {
        shape: Shape::NoPauses,
        seconds: 15.0,
        ..case(
            "-25 dB leak, far end without pauses",
            common::Path::Crosstalk,
            -25.0,
        )
    };
    let run = run(&case);
    print(&case, &run);
    assert!(run.verdicts.iter().all(|v| v.floor_db.is_none()));
    assert!(run.judged.is_empty(), "{:?}", run.judged);
}

/// `echo_left` is cleared by three judged seconds that do not find an echo left in, and the
/// status shows most of the last five judged seconds (V2, V3) — on the latches alone.
#[test]
fn echo_left_is_cleared_by_three_seconds_and_the_status_shows_most_of_five() {
    let mut presence = Presence::new(RATE, 1, RATE, 1, 0, 100);
    let second = |heard: bool, removed: Option<bool>| Judged {
        second: 0,
        in_contrast: 0.0,
        out_contrast: 0.0,
        heard,
        removed,
        removed_db: heard.then_some(20.0),
    };
    let left = second(true, Some(false));
    let gone = second(true, Some(true));
    let nothing = second(false, None);
    for _ in 0..3 {
        presence.record(left);
    }
    assert!(presence.verdict().echo_left);
    assert!(presence.cap_held());
    presence.record(gone);
    presence.record(nothing);
    assert!(presence.verdict().echo_left, "two do not clear it");
    presence.record(gone);
    let verdict = presence.verdict();
    assert!(!verdict.echo_left, "three do");
    assert!(!verdict.cap_held, "and release the cap");
    // The last five: left, gone, nothing, gone and this one.
    presence.record(left);
    let verdict = presence.verdict();
    assert_eq!(verdict.echo_heard, Some(true), "four of five heard");
    assert_eq!(
        verdict.echo_removed,
        Some(false),
        "of the heard — left, gone, gone, left — a tie, which goes to the latest"
    );
    assert!(
        !verdict.cap_held,
        "released by removed seconds: one left in is not enough"
    );
    // The lag is AEC3's delay, or the hint while it reports none or 0.
    presence.set_lag(Some(0));
    assert_eq!(presence.lag_ms(), 100);
    presence.set_lag(None);
    assert_eq!(presence.lag_ms(), 100);
    presence.set_lag(Some(132));
    assert_eq!(presence.lag_ms(), 132);
    presence.set_lag(Some(4_000));
    assert_eq!(presence.lag_ms(), MAX_LAG_MS);
}
