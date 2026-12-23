//! What a recording of the test tone ([`crate::source::Tone`]) says about the way it came: whether
//! it is as long as it took, whether its time stamps run at the right rate and are the right age,
//! and whether a single sample is missing from it. For `examples/usbmic-check.rs`; no input or
//! output here, so the tests can feed it recordings with known faults.

use std::f64::consts::TAU;

use crate::clock::{Hns, MILLISECOND, SECOND};
use crate::source::{TONE_AMPLITUDE, TONE_LEFT, TONE_RIGHT};
use crate::{FRAMES_PER_PACKET, RATE};

/// How far a recording's length may be from the time it took, in seconds.
pub const LENGTH_TOLERANCE: f64 = 0.1;
/// How far the stamps' rate may be from 1.
pub const RATE_TOLERANCE: f64 = 0.001;
/// The oldest a packet may be when it is read, in milliseconds; none may come from the future.
pub const OLDEST: f64 = 50.0;
/// The loudest anything besides the tone may be, in dB of full scale: 16 bits' rounding is at -98.
pub const NOISE_LIMIT: f64 = -60.0;

/// A packet as `IAudioCaptureClient::GetBuffer` described it, and when it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet {
    pub frames: u32,
    /// The device position: the stream's frames before this packet, lost ones included.
    pub position: u64,
    /// The time stamp of its first frame.
    pub stamp: Hns,
    pub read: Hns,
    /// `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`
    pub gap: bool,
    /// `AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR`
    pub stamp_wrong: bool,
}

/// How a set of numbers is spread.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Spread {
    pub min: f64,
    pub p1: f64,
    pub median: f64,
    pub p99: f64,
    pub max: f64,
}

impl Spread {
    /// `None` of nothing.
    #[must_use]
    pub fn of(mut values: Vec<f64>) -> Option<Self> {
        values.sort_by(f64::total_cmp);
        let last = values.len().checked_sub(1)?;
        let at = |percent: usize| values[last * percent / 100];
        Some(Self {
            min: at(0),
            p1: at(1),
            median: at(50),
            p99: at(99),
            max: at(100),
        })
    }
}

/// What the packets say.
#[derive(Debug, Clone, PartialEq)]
pub struct Times {
    pub packets: usize,
    /// The sound's length by its frames, in seconds.
    pub sound: f64,
    /// The time it took to arrive, in seconds.
    pub elapsed: f64,
    /// Seconds of sound per second between the stamps, by the straight line through all of them.
    pub rate: f64,
    /// The farthest a stamp is from that line, in milliseconds.
    pub worst_jitter: f64,
    /// Time from a packet's stamp to its reading, in milliseconds.
    pub age: Spread,
    /// Stamps not after the one before.
    pub backwards: usize,
    /// Stamps WASAPI itself called wrong.
    pub stamps_wrong: usize,
    /// Discontinuities WASAPI reported, the one a stream begins with aside.
    pub gaps: usize,
    /// Frames the device position counts and the recording does not have.
    pub skipped: i64,
}

// Counts of frames and hours of time, far below what a double holds exactly.
#[allow(clippy::cast_precision_loss)]
fn seconds(time: Hns) -> f64 {
    time as f64 / SECOND as f64
}

/// Read the packets of a recording at `rate` hertz. `None` with fewer than two.
#[must_use]
#[allow(clippy::cast_precision_loss)] // As above.
pub fn times(packets: &[Packet], rate: u32) -> Option<Times> {
    let [first, .., last] = packets else {
        return None;
    };
    let frames: u64 = packets.iter().map(|packet| u64::from(packet.frames)).sum();
    let in_seconds = |frames: u64| frames as f64 / f64::from(rate);
    // The stamps against the sound before them, both from the first packet on.
    let mut before = 0;
    let points: Vec<(f64, f64)> = packets
        .iter()
        .map(|packet| {
            let point = (seconds(packet.stamp - first.stamp), in_seconds(before));
            before += u64::from(packet.frames);
            (point, packet.stamp_wrong)
        })
        .filter_map(|(point, wrong)| (!wrong).then_some(point))
        .collect();
    let (slope, offset) = line(&points);
    let worst = points
        .iter()
        .map(|(stamp, sound)| (sound - slope * stamp - offset).abs())
        .fold(0.0, f64::max);
    let ages = packets
        .iter()
        .filter(|packet| !packet.stamp_wrong)
        .map(|packet| (packet.read - packet.stamp) as f64 / MILLISECOND as f64)
        .collect();
    let counted = (last.position + u64::from(last.frames)).cast_signed();
    Some(Times {
        packets: packets.len(),
        sound: in_seconds(frames),
        elapsed: seconds(last.read - first.read) + in_seconds(u64::from(first.frames)),
        rate: slope,
        worst_jitter: worst * 1000.0,
        age: Spread::of(ages).unwrap_or_default(),
        backwards: packets
            .windows(2)
            .filter(|pair| pair[1].stamp <= pair[0].stamp)
            .count(),
        stamps_wrong: packets.iter().filter(|packet| packet.stamp_wrong).count(),
        gaps: packets[1..].iter().filter(|packet| packet.gap).count(),
        skipped: counted - first.position.cast_signed() - frames.cast_signed(),
    })
}

/// The slope and the offset of the least-squares line; a slope of 0 where there is none, as for
/// stamps that are all the same.
#[allow(clippy::cast_precision_loss)]
fn line(points: &[(f64, f64)]) -> (f64, f64) {
    let count = points.len().max(1) as f64;
    let mean_x = points.iter().map(|(x, _)| x).sum::<f64>() / count;
    let mean_y = points.iter().map(|(_, y)| y).sum::<f64>() / count;
    let (mut xx, mut xy) = (0.0, 0.0);
    for (x, y) in points {
        xx += (x - mean_x) * (x - mean_x);
        xy += (x - mean_x) * (y - mean_y);
    }
    let slope = if xx > 0.0 { xy / xx } else { 0.0 };
    (slope, mean_y - slope * mean_x)
}

impl Times {
    /// U-4's half of the packets: as long as it took, and as long as it was to be.
    #[must_use]
    pub fn length_right(&self, wanted: f64) -> bool {
        (self.sound - self.elapsed).abs() <= LENGTH_TOLERANCE
            && (self.sound - wanted).abs() <= LENGTH_TOLERANCE
    }

    /// Nothing went missing by WASAPI's own account.
    #[must_use]
    pub const fn whole(&self) -> bool {
        self.gaps == 0 && self.skipped == 0
    }

    /// U-5: stamps at the right rate and of the right age. The ages are taken from the first to
    /// the ninety-ninth percentile, since the reader is an ordinary program that is late at times.
    #[must_use]
    pub fn stamps_right(&self) -> bool {
        (self.rate - 1.0).abs() <= RATE_TOLERANCE
            && self.age.p1 >= 0.0
            && self.age.p99 <= OLDEST
            && self.backwards == 0
            && self.stamps_wrong == 0
    }
}

/// The analysis' window: 20 ms, twenty turns of the tone. Half of it from one window to the next.
const WINDOW: usize = 960;
const HOP: usize = WINDOW / 2;
/// The least turn that is a break, in turns: a quarter of what a lost packet turns the right
/// channel by, and many times what the rounding to 16 bits does.
const BREAK: f64 = 0.6 / 360.0;
/// How far a window's level may be from the usual one, as a ratio.
const DIP: f64 = 0.06;

/// A place where the tone does not go on as it should.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Break {
    /// The frame of the recording it is near.
    pub frame: usize,
    /// How many frames are missing there, or less than nothing for some that came twice. 0 when the
    /// tone goes on where it would have been: a hole or a click, with nothing lost. `None` when no
    /// number of frames explains the turn.
    pub missing: Option<i64>,
}

/// What the tone says.
#[derive(Debug, Clone, PartialEq)]
pub struct ToneReport {
    /// The level of each channel's own frequency, in dB of full scale; -20 is right.
    pub level: [f64; 2],
    pub breaks: Vec<Break>,
    /// Windows, breaks aside, in which the tone was louder or softer than it is.
    pub uneven: usize,
    /// Everything that is not the tone, in dB of full scale: the usual, and the worst window.
    pub noise: f64,
    pub worst_noise: f64,
}

impl ToneReport {
    /// The tone is there on both channels, and there is nothing wrong with it.
    #[must_use]
    pub fn clean(&self) -> bool {
        let there = decibels(TONE_AMPLITUDE);
        self.level.iter().all(|level| (level - there).abs() < 1.0)
            && self.breaks.is_empty()
            && self.uneven == 0
            && self.worst_noise < NOISE_LIMIT
    }
}

fn decibels(amplitude: f64) -> f64 {
    20.0 * amplitude.max(1e-9).log10()
}

/// One window of one channel: the tone's amplitude and its phase in turns, against a tone that
/// began with the recording, and the level of what is left without it.
#[derive(Debug, Clone, Copy)]
struct Seen {
    amplitude: f64,
    phase: f64,
    rest: f64,
}

#[allow(clippy::cast_precision_loss)] // Indices within a second and within a window.
fn turn(frame: usize, frequency: u32) -> f64 {
    let rate = RATE as usize;
    (frame % rate * frequency as usize % rate) as f64 / rate as f64
}

#[allow(clippy::cast_precision_loss)]
fn look(samples: &[[f32; 2]], start: usize, channel: usize, frequency: u32, hann: &[f64]) -> Seen {
    let window = &samples[start..start + WINDOW];
    let (mut sine, mut cosine) = (0.0, 0.0);
    for (index, (frame, weight)) in window.iter().zip(hann).enumerate() {
        let (sin, cos) = (turn(start + index, frequency) * TAU).sin_cos();
        sine += f64::from(frame[channel]) * weight * sin;
        cosine += f64::from(frame[channel]) * weight * cos;
    }
    // The weights add up to half of the window; the product of two sines is half of a sine.
    let scale = 4.0 / WINDOW as f64;
    let (sine, cosine) = (sine * scale, cosine * scale);
    let mut rest = 0.0;
    for (index, (frame, weight)) in window.iter().zip(hann).enumerate() {
        let (sin, cos) = (turn(start + index, frequency) * TAU).sin_cos();
        let left = f64::from(frame[channel]) - sine * sin - cosine * cos;
        rest += left * left * weight;
    }
    Seen {
        amplitude: sine.hypot(cosine),
        phase: cosine.atan2(sine) / TAU,
        rest: (rest * 2.0 / WINDOW as f64).sqrt(),
    }
}

/// A turn as the shortest way round: from -1/2 to 1/2.
fn shortest(turn: f64) -> f64 {
    turn - turn.round()
}

/// Read a recording of the test tone at 48 kHz. `None` when it is shorter than a tenth of a
/// second.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn tone(samples: &[[f32; 2]]) -> Option<ToneReport> {
    if samples.len() < RATE as usize / 10 {
        return None;
    }
    let hann: Vec<f64> = (0..WINDOW)
        .map(|index| 0.5 - 0.5 * (TAU * index as f64 / WINDOW as f64).cos())
        .collect();
    let seen: Vec<[Seen; 2]> = (0..=(samples.len() - WINDOW) / HOP)
        .map(|index| {
            [(0, TONE_LEFT), (1, TONE_RIGHT)]
                .map(|(channel, frequency)| look(samples, index * HOP, channel, frequency, &hann))
        })
        .collect();
    let median = |value: &dyn Fn(&[Seen; 2]) -> f64| {
        Spread::of(seen.iter().map(value).collect()).map_or(0.0, |spread| spread.median)
    };
    let usual = [
        median(&|seen| seen[0].amplitude),
        median(&|seen| seen[1].amplitude),
    ];
    let turned = |from: usize, to: usize| {
        [0, 1].map(|channel| shortest(seen[to][channel].phase - seen[from][channel].phase))
    };
    let mut breaks = Vec::new();
    // Windows a break lies in: they are uneven because of it.
    let mut broken = vec![false; seen.len()];
    let mut index = 0;
    while index + 2 < seen.len() {
        // Two windows that share no frame.
        if turned(index, index + 2)
            .iter()
            .all(|turn| turn.abs() <= BREAK)
        {
            index += 1;
            continue;
        }
        // The break is in the later of the two, or right before it: the window two further on is
        // past it, and the one before the first is before it.
        let after = (index + 4).min(seen.len() - 1);
        breaks.push(Break {
            frame: (index + 2) * HOP + HOP,
            missing: missing(turned(index.saturating_sub(1), after)),
        });
        broken[index..=after].fill(true);
        index = after;
    }
    let uneven = seen
        .iter()
        .zip(&broken)
        .filter(|(seen, broken)| {
            let off = |channel: usize| {
                (seen[channel].amplitude - usual[channel]).abs() > usual[channel] * DIP
            };
            !**broken && (off(0) || off(1))
        })
        .count();
    let worst = seen
        .iter()
        .flatten()
        .map(|seen| seen.rest)
        .fold(0.0, f64::max);
    Some(ToneReport {
        level: usual.map(decibels),
        breaks,
        uneven,
        noise: decibels(median(&|seen| seen[0].rest.max(seen[1].rest))),
        worst_noise: decibels(worst),
    })
}

/// The number of missing frames that turns the two channels like this, the smallest there is, up
/// to half a second either way.
fn missing([left, right]: [f64; 2]) -> Option<i64> {
    // The left channel tells the number up to whole packets, to a hundredth of a frame.
    let period = i64::from(RATE / TONE_LEFT);
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)] // Below 48.
    let within = (left * period as f64).round() as i64;
    let packets = i64::from(RATE) / 2 / period;
    let mut candidates: Vec<i64> = (-packets..=packets)
        .map(|packets| within + packets * period)
        .collect();
    candidates.sort_by_key(|frames| frames.abs());
    candidates.into_iter().find(|frames| {
        #[allow(clippy::cast_precision_loss)] // Below 48 000.
        let expected = *frames as f64 * f64::from(TONE_RIGHT) / f64::from(RATE);
        // Two candidates are a thousandth of a turn apart at the least.
        shortest(right - expected).abs() < 0.0004
    })
}

const _: () = assert!(
    RATE as usize / TONE_LEFT as usize == FRAMES_PER_PACKET,
    "a lost packet leaves the left channel's phase as it is; see `TONE_RIGHT`"
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{FrameSource, Tone};

    fn recording(frames: usize) -> Vec<[f32; 2]> {
        let mut samples = vec![[0; 2]; frames];
        Tone::default().pull(&mut samples);
        samples
            .into_iter()
            .map(|frame| frame.map(|sample| f32::from(sample) / 32_768.0))
            .collect()
    }

    /// Ten milliseconds to a packet, stamped `rate` times too fast, read `age` after the stamp.
    fn packets(count: u32, rate: f64, age: Hns) -> Vec<Packet> {
        (0..count)
            .map(|index| {
                #[allow(clippy::cast_possible_truncation)]
                let stamp = SECOND + (f64::from(index) * 100_000.0 / rate) as Hns;
                Packet {
                    frames: 480,
                    position: u64::from(index) * 480,
                    stamp,
                    read: SECOND + Hns::from(index) * 100_000 + age,
                    gap: index == 0,
                    stamp_wrong: false,
                }
            })
            .collect()
    }

    #[test]
    fn a_perfect_recording_is_clean() {
        let report = tone(&recording(96_000)).expect("long enough");
        assert!(report.clean(), "{report:?}");
        assert!((report.level[0] + 20.0).abs() < 0.01);
        assert!((report.level[1] + 20.0).abs() < 0.01);
        assert!(report.worst_noise < -90.0, "{report:?}");
        // From any place in the tone.
        assert!(tone(&recording(60_000)[12_345..]).expect("long").clean());
        assert_eq!(tone(&recording(4_000)), None);
    }

    #[test]
    fn a_missing_stretch_is_found_and_measured() {
        // Among them a lost packet, the one a lone 1 kHz would not show.
        for lost in [1, 7, 48, 480, 481, 960, 4_800, 23_990] {
            let mut samples = recording(144_000);
            samples.drain(50_000..50_000 + lost);
            let report = tone(&samples).expect("long");
            let expected = i64::try_from(lost).expect("small");
            assert_eq!(report.breaks.len(), 1, "{lost}: {report:?}");
            assert_eq!(report.breaks[0].missing, Some(expected), "{report:?}");
            assert!(report.breaks[0].frame.abs_diff(50_000) <= WINDOW);
            assert!(!report.clean());
        }
    }

    #[test]
    fn a_repeated_packet_is_less_than_nothing_missing() {
        let mut samples = recording(96_000);
        let packet = samples[50_000..50_048].to_vec();
        samples.splice(50_048..50_048, packet);
        let report = tone(&samples).expect("long");
        assert_eq!(report.breaks.len(), 1);
        assert_eq!(report.breaks[0].missing, Some(-48));
    }

    #[test]
    fn several_breaks_are_counted() {
        let mut samples = recording(192_000);
        for at in [150_000, 100_000, 50_000] {
            samples.drain(at..at + 480);
        }
        let report = tone(&samples).expect("long");
        assert_eq!(report.breaks.len(), 3, "{report:?}");
        assert!(report.breaks.iter().all(|at| at.missing == Some(480)));
    }

    #[test]
    fn a_hole_and_a_click_do_not_pass() {
        let mut hole = recording(96_000);
        hole[50_000..50_480].fill([0.0; 2]);
        let report = tone(&hole).expect("long");
        assert_eq!(report.breaks.len(), 1, "{report:?}");
        assert_eq!(report.breaks[0].missing, Some(0));
        assert!(!report.clean());
        let mut click = recording(96_000);
        click[50_000][1] = 0.5;
        assert!(!tone(&click).expect("long").clean());
        // Nothing at all, and the same tone on both channels.
        assert!(!tone(&vec![[0.0; 2]; 96_000]).expect("long").clean());
        let mono: Vec<_> = recording(96_000)
            .iter()
            .map(|frame| [frame[0]; 2])
            .collect();
        assert!(!tone(&mono).expect("long").clean());
    }

    #[test]
    fn right_stamps_pass() {
        let times = times(&packets(6_000, 1.0, 120_000), RATE).expect("packets");
        assert!((times.sound - 60.0).abs() < 1e-9);
        assert!((times.elapsed - 60.0).abs() < 1e-9);
        assert!((times.rate - 1.0).abs() < 1e-6);
        assert!((times.age.median - 12.0).abs() < 1e-6);
        assert_eq!(times.gaps, 0);
        assert!(times.length_right(60.0) && times.whole() && times.stamps_right());
        assert!(!times.length_right(61.0));
    }

    /// What issue 193 of usbip-win2 describes: the right number of frames, stamps at 0.4 of the
    /// rate.
    #[test]
    fn stamps_at_another_rate_do_not_pass() {
        let slow = times(&packets(1_000, 0.4, 120_000), RATE).expect("packets");
        assert!((slow.rate - 0.4).abs() < 1e-3, "{}", slow.rate);
        assert!(slow.length_right(10.0) && !slow.stamps_right());
        for rate in [0.998, 1.002] {
            assert!(
                !times(&packets(6_000, rate, 120_000), RATE)
                    .expect("packets")
                    .stamps_right()
            );
        }
    }

    #[test]
    fn old_future_frozen_and_wrong_stamps_do_not_pass() {
        let of = |packets: &[Packet]| times(packets, RATE).expect("packets");
        assert!(!of(&packets(1_000, 1.0, 510_000)).stamps_right());
        assert!(!of(&packets(1_000, 1.0, -20_000)).stamps_right());
        let mut frozen = packets(1_000, 1.0, 120_000);
        for packet in &mut frozen {
            packet.stamp = SECOND;
        }
        let frozen = of(&frozen);
        assert_eq!((frozen.rate, frozen.backwards), (0.0, 999));
        assert!(!frozen.stamps_right());
        let mut wrong = packets(1_000, 1.0, 120_000);
        wrong[500].stamp_wrong = true;
        wrong[500].stamp = 0;
        let wrong = of(&wrong);
        assert_eq!(wrong.stamps_wrong, 1);
        assert!((wrong.rate - 1.0).abs() < 1e-6);
        assert!(!wrong.stamps_right());
    }

    #[test]
    fn what_wasapi_lost_is_counted() {
        let mut packets = packets(100, 1.0, 0);
        packets[50].gap = true;
        for packet in &mut packets[50..] {
            packet.position += 480;
        }
        let times = times(&packets, RATE).expect("packets");
        assert_eq!((times.gaps, times.skipped), (1, 480));
        assert!(!times.whole());
        assert_eq!(super::times(&packets[..1], RATE), None);
    }
}
