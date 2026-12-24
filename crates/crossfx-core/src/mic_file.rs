//! Reading a measurement microphone's own calibration file (AGENTS.md 3.13, design R-2): what that
//! one microphone shows too much or too little of at each frequency, as its maker measured it.
//!
//! The file is the user's, chosen in the calibration window; CrossFX has none and fetches none. It
//! is untrusted input: read whole or refused whole, never clamped into something usable.
//!
//! **What is read:** lines of `frequency dB` or `frequency dB phase`, the frequencies rising,
//! parted by spaces, tabs, semicolons or commas, in UTF-8 or UTF-16. The phase has to be a number
//! and is not used. Lines that begin with a letter, a quote or a comment's mark are passed over;
//! miniDSP's `"Sens Factor =-1.2dB, SERNO: 7000000"` gives the serial number, which the window
//! shows so that the user can compare it with the one on the microphone. The sensitivity is not
//! needed: every measurement here is relative.
//!
//! **A comma** is a separator or a decimal point, and one reading has to hold for the whole file.
//! Where both would, the file is refused: a guess would be a wrong curve.
//!
//! **The sign.** The values are what the microphone shows, so they are subtracted from what it
//! hears, as Room EQ Wizard does. Files that hold corrections instead, to be added, look the same;
//! the window has a tick for those ([`MicCalibration::inverted`]).

use serde::{Deserialize, Deserializer, Serialize};

/// The largest file read. A file of 20 000 points is well under it.
pub const MOST_BYTES: usize = 1024 * 1024;
/// The fewest points that make a curve, and the most a file has.
pub const FEWEST_POINTS: usize = 10;
pub const MOST_POINTS: usize = 50_000;
/// The most microphones whose files are kept.
pub const MOST_CALIBRATIONS: usize = 16;

/// A file has to reach at least this far down and up, Hz: with less of the range there is nothing
/// to correct by it.
const REACHES_HZ: (f32, f32) = (300.0, 3_000.0);
/// The lowest and the highest point kept, Hz: what the sweeps play lies well inside.
const KEPT_HZ: (f64, f64) = (10.0, 24_000.0);
/// Points per octave kept, counted from 1 kHz: at most 135 of them.
const STEPS: f64 = 12.0;
const MOST_KEPT: usize = 135;
/// How far a microphone may be from its value at 1 kHz between 20 Hz and 20 kHz, dB, and how much
/// it may change within a third of an octave. More is a loudspeaker's curve, or no curve at all.
const MOST_DEVIATION_DB: f32 = 20.0;
const MOST_JUMP_DB: f32 = 10.0;
/// The same for every point kept, those outside 20 Hz to 20 kHz too. More, or no number at all, and
/// the settings would drop the entry ([`MicCalibration::is_valid`]).
const MOST_KEPT_DB: f32 = 4.0 * MOST_DEVIATION_DB;
/// The longest name and serial number kept, in characters.
const MOST_NAME_CHARS: usize = 120;
const MOST_SERIAL_CHARS: usize = 32;

/// Why a file is not used. Each has its own sentence in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// This line (1-based) begins as a point and is not one.
    Line(usize),
    /// Its commas can be read as separators and as decimal points.
    Commas,
    /// No microphone's curve: too few points, frequencies that do not rise, values no microphone
    /// has, or a file far too large.
    NotAMicrophone,
    /// A curve that leaves out too much of the range.
    TooNarrow,
}

/// A file as it was read.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    /// The serial number the file names; empty without one.
    pub serial: String,
    /// The range of the file's points, Hz, within what is kept of it.
    pub low_hz: f32,
    pub high_hz: f32,
    /// The curve on [`grid`], dB, 0 at 1 kHz.
    pub points_db: Vec<f32>,
}

/// One microphone's file as the settings keep it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MicCalibration {
    /// The microphone it is for, by the system's identifier, and by its name, to offer the file
    /// again when another USB port has given it another identifier.
    pub device: String,
    pub name: String,
    /// The file's name, without its folder, and the serial number in it, both to be shown only.
    pub file: String,
    pub serial: String,
    /// The file holds corrections, to be added, and not the microphone's response.
    pub inverted: bool,
    pub low_hz: f32,
    pub high_hz: f32,
    /// On [`grid`] of `low_hz` and `high_hz`, dB.
    pub points_db: Vec<f32>,
    /// What a later version keeps here.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl MicCalibration {
    /// Whether it can be used: a device, and a point of a possible value for each frequency.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.device.is_empty()
            && self.low_hz.is_finite()
            && self.high_hz.is_finite()
            && self.low_hz <= REACHES_HZ.0
            && self.high_hz >= REACHES_HZ.1
            && (self.points_db.iter()).all(|db| db.abs() <= MOST_KEPT_DB)
            && self.points_db.len() == grid(self.low_hz, self.high_hz).len()
    }

    /// What the microphone shows too much, dB, at `hz`: to be subtracted. `None` outside the file's
    /// range, where nothing is known of the microphone.
    #[must_use]
    pub fn excess_db(&self, hz: f32) -> Option<f32> {
        let from = 1_000.0 * 2.0_f64.powf(first_step(self.low_hz) / STEPS);
        let at = (f64::from(hz) / from).log2() * STEPS;
        // The grid's own points stay inside in spite of rounding.
        let last = self.points_db.len().checked_sub(1)? as f64;
        if !(-1e-3..=last + 1e-3).contains(&at) {
            return None;
        }
        let at = at.clamp(0.0, last);
        let below = at.floor() as usize;
        let low = *self.points_db.get(below)?;
        let high = *self.points_db.get(below + 1).unwrap_or(&low);
        let db = low + (high - low) * at.fract() as f32;
        Some(if self.inverted { -db } else { db })
    }

    /// The lowest and the highest frequency with a value, Hz.
    #[must_use]
    pub fn range_hz(&self) -> (f32, f32) {
        let grid = grid(self.low_hz, self.high_hz);
        let end = |hz: Option<&f64>| hz.map_or(0.0, |&hz| hz as f32);
        (end(grid.first()), end(grid.last()))
    }
}

/// Put `entry` in place of the table's for its microphone, or add it; with too many the oldest goes.
pub fn keep(table: &mut Vec<MicCalibration>, entry: MicCalibration) {
    table.retain(|known| known.device != entry.device);
    table.push(entry);
    table.drain(..table.len().saturating_sub(MOST_CALIBRATIONS));
}

/// The settings' list: whatever stands there the file still loads, without what is no entry.
///
/// # Errors
/// Only the file's own: a broken TOML.
pub fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<MicCalibration>, D::Error> {
    let value = toml::Value::deserialize(deserializer)?;
    let items = value.as_array().map(Vec::as_slice).unwrap_or_default();
    let read: Vec<MicCalibration> = (items.iter())
        .filter_map(|item| item.clone().try_into().ok())
        .collect();
    if read.len() < items.len() || !value.is_array() {
        log::warn!("settings: `mic_calibrations` has parts that cannot be read; dropped");
    }
    Ok(read)
}

/// Drop what cannot be used, a second entry of one microphone, and what is too many.
pub fn sanitise(table: &mut Vec<MicCalibration>) {
    let mut known = std::collections::BTreeSet::new();
    table.retain(|entry| entry.is_valid() && known.insert(entry.device.clone()));
    table.truncate(MOST_CALIBRATIONS);
}

fn first_step(low_hz: f32) -> f64 {
    ((f64::from(low_hz).max(KEPT_HZ.0) / 1_000.0).log2() * STEPS - 1e-6).ceil()
}

/// The frequencies kept of a file from `low_hz` to `high_hz`: twelve an octave, 1 kHz one of them.
#[must_use]
pub fn grid(low_hz: f32, high_hz: f32) -> Vec<f64> {
    if !low_hz.is_finite() || !high_hz.is_finite() || low_hz <= 0.0 || high_hz <= low_hz {
        return Vec::new();
    }
    let high = f64::from(high_hz).min(KEPT_HZ.1);
    let last = ((high / 1_000.0).log2() * STEPS + 1e-6).floor();
    let first = first_step(low_hz);
    (0..MOST_KEPT)
        .map(|step| first + step as f64)
        .take_while(|&step| step <= last)
        .map(|step| 1_000.0 * 2.0_f64.powf(step / STEPS))
        .collect()
}

/// Read `bytes` as a microphone's calibration file (module docs).
///
/// # Errors
/// [`Refusal`]: the whole file is refused, nothing of it is used.
pub fn parse(bytes: &[u8]) -> Result<Parsed, Refusal> {
    if bytes.len() > MOST_BYTES {
        return Err(Refusal::NotAMicrophone);
    }
    let text = crate::profile_file::decode(bytes);
    let mut serial = String::new();
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim().trim_start_matches('\u{feff}').trim();
        if line.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | ',')) {
            if lines.len() == MOST_POINTS {
                return Err(Refusal::NotAMicrophone);
            }
            lines.push((index + 1, line));
        } else if serial.is_empty() {
            serial = serial_number(line).unwrap_or_default();
        }
    }
    let points = points(&lines)?;
    if points.len() < FEWEST_POINTS {
        return Err(Refusal::NotAMicrophone);
    }
    let rising = points.windows(2).all(|pair| pair[0].0 < pair[1].0);
    if !rising {
        return Err(Refusal::NotAMicrophone);
    }
    curve(&points).map(|(low_hz, high_hz, points_db)| Parsed {
        serial,
        low_hz,
        high_hz,
        points_db,
    })
}

/// `…SERNO: 7000000"`, `Serial No. 12-345`: the word after the mark, of letters, digits and dashes.
fn serial_number(line: &str) -> Option<String> {
    let upper = line.to_ascii_uppercase();
    let after = ["SERNO", "SERIAL NUMBER", "SERIAL NO", "SERIAL", "S/N"]
        .into_iter()
        .find_map(|mark| upper.find(mark).and_then(|at| line.get(at + mark.len()..)))?;
    let word: String = after
        .trim_start_matches([' ', ':', '=', '.', '#', '\t'])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(MOST_SERIAL_CHARS)
        .collect();
    word.contains(|c: char| c.is_ascii_digit()).then_some(word)
}

type Point = (f64, f64);

/// The points on `lines`, by the one reading of the commas that holds for all of them.
fn points(lines: &[(usize, &str)]) -> Result<Vec<Point>, Refusal> {
    let all = |read: fn(&str) -> Option<Point>| -> Result<Vec<Point>, usize> {
        (lines.iter())
            .map(|&(number, line)| read(line).ok_or(number))
            .collect()
    };
    if !lines.iter().any(|(_, line)| line.contains(',')) {
        return all(spaced).map_err(Refusal::Line);
    }
    // Numbers without one point among them, three or more to a line and parted by commas alone:
    // `20,0,5` is 20 Hz and 0.5 dB as well as 20 Hz, 0 dB and a phase of 5.
    let bare = |line: &str| {
        line.matches(',').count() >= 2 && !line.contains(|c: char| c == '.' || is_gap(c))
    };
    if !lines.is_empty() && lines.iter().all(|(_, line)| bare(line)) {
        return Err(Refusal::Commas);
    }
    let rises = |points: &Vec<Point>| points.windows(2).all(|pair| pair[0].0 < pair[1].0);
    match (all(parted_by_commas), all(with_decimal_commas)) {
        (Ok(parted), Ok(decimal)) => match (rises(&parted), rises(&decimal)) {
            (true, true) if parted != decimal => Err(Refusal::Commas),
            (false, true) => Ok(decimal),
            _ => Ok(parted),
        },
        (Ok(points), Err(_)) | (Err(_), Ok(points)) => Ok(points),
        // The reading that got further names the line that is wrong.
        (Err(parted), Err(decimal)) => Err(Refusal::Line(parted.max(decimal))),
    }
}

fn is_gap(c: char) -> bool {
    c.is_whitespace() || c == ';'
}

/// Numbers parted by spaces, tabs or semicolons.
fn spaced(line: &str) -> Option<Point> {
    point(line.split(is_gap).filter(|word| !word.is_empty()))
}

fn with_decimal_commas(line: &str) -> Option<Point> {
    if line.contains('.') && line.contains(',') {
        return None;
    }
    spaced(&line.replace(',', "."))
}

fn parted_by_commas(line: &str) -> Option<Point> {
    point(line.split(',').map(str::trim))
}

/// A frequency, a level, and a phase or none.
fn point<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<Point> {
    let hz = number(words.next()?)?;
    let db = number(words.next()?)?;
    if let Some(phase) = words.next() {
        number(phase)?;
    }
    (words.next().is_none() && hz > 0.0 && hz <= 1e6 && db.abs() <= 1e3).then_some((hz, db))
}

/// A finite decimal number, with an exponent or without; no `inf`, no `nan`.
fn number(word: &str) -> Option<f64> {
    let plain = |c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E');
    if !word.chars().all(plain) {
        return None;
    }
    word.parse::<f64>().ok().filter(|value| value.is_finite())
}

/// `points`, rising, as a curve on [`grid`], 0 dB at 1 kHz.
fn curve(points: &[Point]) -> Result<(f32, f32, Vec<f32>), Refusal> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Err(Refusal::NotAMicrophone);
    };
    let (low, high) = (first.0.max(KEPT_HZ.0), last.0.min(KEPT_HZ.1));
    if low > f64::from(REACHES_HZ.0) || high < f64::from(REACHES_HZ.1) {
        return Err(Refusal::TooNarrow);
    }
    // Straight in decibels over the logarithm of the frequency.
    let at = |hz: f64| -> f64 {
        let above = points.partition_point(|point| point.0 < hz);
        match (
            above.checked_sub(1).and_then(|at| points.get(at)),
            points.get(above),
        ) {
            (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (hz / a.0).ln() / (b.0 / a.0).ln(),
            (Some(end), None) | (None, Some(end)) => end.1,
            (None, None) => 0.0,
        }
    };
    let reference = at(1_000.0);
    let (low, high) = (low as f32, high as f32);
    let grid = grid(low, high);
    let kept: Vec<f32> = grid.iter().map(|&hz| (at(hz) - reference) as f32).collect();
    // Before the caller lets go of the file this one would replace. Not a number is refused too.
    if !kept.iter().all(|db| db.abs() <= MOST_KEPT_DB) {
        return Err(Refusal::NotAMicrophone);
    }
    // The file's own points and the kept ones between them: a spike between two kept points, and a
    // long way between two of the file's.
    let mut all: Vec<Point> = points
        .iter()
        .map(|&(hz, db)| (hz, db - reference))
        .collect();
    all.extend(grid.iter().zip(&kept).map(|(&hz, &db)| (hz, f64::from(db))));
    all.retain(|(hz, _)| (20.0..=20_000.0).contains(hz));
    // Highest and lowest by twelfths of an octave; four of them in a row are a third.
    let mut bands = vec![(f64::INFINITY, f64::NEG_INFINITY); MOST_KEPT];
    for (hz, db) in all {
        if db.abs() > f64::from(MOST_DEVIATION_DB) {
            return Err(Refusal::NotAMicrophone);
        }
        let band = ((hz / 20.0).log2() * STEPS).max(0.0) as usize;
        if let Some((least, most)) = bands.get_mut(band) {
            *least = least.min(db);
            *most = most.max(db);
        }
    }
    let jumps = bands.windows(4).any(|near| {
        let least = near
            .iter()
            .fold(f64::INFINITY, |least, band| least.min(band.0));
        let most = near
            .iter()
            .fold(f64::NEG_INFINITY, |most, band| most.max(band.1));
        most - least > f64::from(MOST_JUMP_DB)
    });
    if jumps {
        return Err(Refusal::NotAMicrophone);
    }
    Ok((low, high, kept))
}

/// A file's name as the settings keep it and the window shows it: no folder, no control characters,
/// and short.
#[must_use]
pub fn shown_name(file_name: &str) -> String {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    (name.chars().filter(|c| !c.is_control()))
        .take(MOST_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every curve here is made up for the tests: no maker's data is in the repository.
    /// `line` of each of 31 thirds of an octave from 20 Hz on, the microphone rising to 3 dB at the
    /// top.
    fn file(line: impl Fn(f64, f64) -> String) -> String {
        (0..=30)
            .map(|step| {
                let hz = 20.0 * 2.0_f64.powf(f64::from(step) / 3.0);
                let db = if hz > 2_000.0 {
                    (hz / 2_000.0).log2() * 0.9
                } else {
                    0.0
                };
                line(hz, db) + "\r\n"
            })
            .collect()
    }

    fn comma(text: String) -> String {
        text.replace('.', ",")
    }

    fn entry(parsed: Parsed) -> MicCalibration {
        MicCalibration {
            device: "mic".to_owned(),
            low_hz: parsed.low_hz,
            high_hz: parsed.high_hz,
            points_db: parsed.points_db,
            ..MicCalibration::default()
        }
    }

    #[test]
    fn the_makers_shapes_of_a_file_read_alike() {
        let plain = file(|hz, db| format!("{hz:.3} {db:.3}"));
        let expected = parse(plain.as_bytes()).expect("the plainest");
        assert_eq!(expected.serial, "");
        assert_eq!((expected.low_hz, expected.high_hz), (20.0, 20_480.0));
        let mut shapes = vec![
            // miniDSP, with and without quotes.
            format!("\"Sens Factor =-1.234dB, SERNO: 7000001\"\n{plain}"),
            format!("Sens Factor =-1.234dB, SERNO: 7000001\n{plain}"),
            // Dayton: a starred line, tabs.
            format!("*1000Hz\t-40.1\n{}", plain.replace(' ', "\t")),
            // A .frd with a phase, comments and a heading.
            format!(
                "# made up\n; note\n// note\nFreq SPL Phase\n{}",
                plain.replace("\r\n", " -12.5\r\n")
            ),
            // CSV, with and without a space, and with a heading.
            format!("Frequency,dB\n{}", plain.replace(' ', ",")),
            plain.replace(' ', ", "),
            // A decimal comma, by spaces, tabs and semicolons.
            comma(plain.clone()),
            comma(plain.replace(' ', "\t")),
            comma(plain.replace(' ', ";")),
            comma(plain.replace(' ', "; ")),
            // The level at 1 kHz is the sensitivity and tells nothing here.
            file(|hz, db| format!("{hz:.3} {:.3}", db - 38.5)),
        ];
        shapes.push(plain.replace("\r\n", "\n").trim_end().to_owned());
        for text in &shapes {
            let read = parse(text.as_bytes()).unwrap_or_else(|why| panic!("{why:?}: {text}"));
            assert_eq!(read.points_db.len(), expected.points_db.len());
            for (a, b) in read.points_db.iter().zip(&expected.points_db) {
                assert!((a - b).abs() < 1e-4, "{text}");
            }
        }
        assert_eq!(parse(shapes[0].as_bytes()).unwrap().serial, "7000001");
        assert_eq!(parse(shapes[1].as_bytes()).unwrap().serial, "7000001");
        // By a byte-order mark: UTF-8 and both UTF-16.
        let words: Vec<u16> = "\u{feff}"
            .encode_utf16()
            .chain(shapes[0].encode_utf16())
            .collect();
        let le: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let be: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
        for bytes in [format!("\u{feff}{}", shapes[0]).into_bytes(), le, be] {
            assert_eq!(parse(&bytes).unwrap(), parse(shapes[0].as_bytes()).unwrap());
        }
    }

    #[test]
    fn what_is_subtracted_is_what_the_microphone_shows_and_the_tick_turns_it_round() {
        let mut mic = entry(parse(file(|hz, db| format!("{hz} {db}")).as_bytes()).unwrap());
        assert!(mic.is_valid());
        assert_eq!(mic.excess_db(1_000.0), Some(0.0));
        assert!((mic.excess_db(8_000.0).unwrap() - 1.8).abs() < 0.02);
        // Between two kept points, and at both ends.
        assert!((mic.excess_db(11_000.0).unwrap() - 2.21).abs() < 0.05);
        let (low, high) = mic.range_hz();
        assert!((20.0..21.3).contains(&low) && (19_000.0..=20_480.0).contains(&high));
        assert!(mic.excess_db(low).is_some() && mic.excess_db(high).is_some());
        for hz in [low * 0.97, high * 1.03, 0.0, -5.0, f32::NAN, f32::INFINITY] {
            assert_eq!(mic.excess_db(hz), None, "{hz}: nothing is guessed");
        }
        mic.inverted = true;
        assert!((mic.excess_db(8_000.0).unwrap() + 1.8).abs() < 0.02);
    }

    #[test]
    fn commas_that_can_be_read_both_ways_are_refused() {
        let both = file(|hz, db| format!("{:.0},0,{:.0}", hz * 10.0, db));
        assert_eq!(parse(both.as_bytes()), Err(Refusal::Commas));
        let four = file(|hz, db| comma(format!("{hz:.1},{db:.1}")));
        assert_eq!(parse(four.as_bytes()), Err(Refusal::Commas));
    }

    #[test]
    fn a_line_that_begins_as_a_point_and_is_none_is_named() {
        let good = file(|hz, db| format!("{hz:.3} {db:.3}"));
        for bad in [
            "30000 inf",
            "30000 NaN",
            "30000 1e999",
            "30000",
            "30000 1 2 3",
            "30000 1,5 2.5",
            "30000 0x10",
            "0 1",
            "-5 1",
            "30000 1 deg",
            "1000Hz -40.1",
            "30000 --1",
            "30000 5000",
            "+ 1",
            "1e 2",
        ] {
            let text = format!("# made up\n{good}{bad}\n");
            assert_eq!(parse(text.as_bytes()), Err(Refusal::Line(33)), "{bad}");
        }
    }

    #[test]
    fn what_is_no_microphone_s_curve_is_refused() {
        let no =
            |text: String, why: Refusal| assert_eq!(parse(text.as_bytes()), Err(why), "{text}");
        for text in ["", "\n\n", "not a file\n", "20 0\n1000 0\n20000 0\n"] {
            no(text.to_owned(), Refusal::NotAMicrophone);
        }
        let good = file(|hz, db| format!("{hz:.3} {db:.3}"));
        // Falling, and the same frequency twice.
        let lines: Vec<&str> = good.lines().collect();
        let falling: Vec<&str> = lines.iter().rev().copied().collect();
        no(falling.join("\n"), Refusal::NotAMicrophone);
        no(format!("{good}{}", lines[30]), Refusal::NotAMicrophone);
        // A loudspeaker: 12 dB an octave under 100 Hz, and a hole of 11 dB at 4 kHz.
        let falls = file(|hz, _| format!("{hz} {}", (hz / 100.0).min(1.0).log2() * 12.0));
        no(falls, Refusal::NotAMicrophone);
        let hole =
            file(|hz, _| format!("{hz} {}", if (hz - 4_064.0).abs() < 50.0 { -11 } else { 0 }));
        no(hole, Refusal::NotAMicrophone);
        // Good from 20 Hz to 20 kHz, and past what the settings keep outside of it: a filter's end
        // at the top, and a first frequency so low that the line from it is no number.
        no(
            format!("{good}22000 -60\n24000 -100\n"),
            Refusal::NotAMicrophone,
        );
        no(format!("1e-310 0\n{good}"), Refusal::NotAMicrophone);
        let gentle = parse(format!("{good}22000 -10\n24000 -30\n").as_bytes());
        assert!(gentle.is_ok_and(|parsed| entry(parsed).is_valid()));
        // Not enough of the range: from 500 Hz up, and up to 2 kHz.
        let part = |low: f64, high: f64| {
            (0..=100)
                .map(|step| low * (high / low).powf(f64::from(step) / 100.0))
                .map(|hz| format!("{hz} 0\n"))
                .collect::<String>()
        };
        no(part(500.0, 20_000.0), Refusal::TooNarrow);
        no(part(20.0, 2_000.0), Refusal::TooNarrow);
        no(part(2_000.0, 20_000.0), Refusal::TooNarrow);
        assert!(parse(part(200.0, 8_000.0).as_bytes()).is_ok());
        // Too large, in bytes and in points.
        no(" ".repeat(MOST_BYTES + 1), Refusal::NotAMicrophone);
        let many: String = (1..=MOST_POINTS + 1)
            .map(|hz| format!("{hz} 0\n"))
            .collect();
        assert!(many.len() < MOST_BYTES);
        no(many, Refusal::NotAMicrophone);
    }

    #[test]
    fn no_bytes_make_it_panic() {
        // A small generator of its own: the same bytes on every run.
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let good = file(|hz, db| format!("{hz:.3},{db:.3};1"));
        let marks = b"0123456789.,;- \t\n\r+eE#*\"\0\xFF\xFE\xEF\xBB\xBF";
        for round in 0..3_000 {
            let mut bytes = if round % 2 == 0 {
                good.clone().into_bytes()
            } else {
                Vec::new()
            };
            for _ in 0..next() % 60 {
                let mark = marks[(next() % marks.len() as u64) as usize];
                let at = (next() % (bytes.len() as u64 + 1)) as usize;
                bytes.insert(at, mark);
            }
            if let Ok(parsed) = parse(&bytes) {
                assert!(entry(parsed).is_valid());
            }
        }
    }

    #[test]
    fn the_settings_keep_it_and_drop_what_cannot_be_used() {
        let parsed = parse(file(|hz, db| format!("{hz} {db}")).as_bytes()).unwrap();
        assert!(parsed.points_db.len() <= MOST_KEPT);
        let mut mic = entry(parsed);
        mic.name = "Made-up microphone".to_owned();
        mic.file = shown_name("C:\\Users\\Somebody\\made\u{7}up.txt");
        assert_eq!(mic.file, "madeup.txt");
        assert_eq!(shown_name("/home/somebody/mic.cal"), "mic.cal");
        let text = toml::to_string(&mic).expect("it is written");
        let read: MicCalibration = toml::from_str(&text).expect("and read");
        assert_eq!(read, mic);
        let bad = |change: fn(&mut MicCalibration)| {
            let mut bad = mic.clone();
            bad.device = "another".to_owned();
            change(&mut bad);
            bad
        };
        let mut table = vec![
            bad(|mic| mic.points_db.truncate(20)),
            bad(|mic| mic.points_db[3] = f32::NAN),
            bad(|mic| mic.points_db[3] = 1e9),
            bad(|mic| mic.low_hz = f32::NAN),
            bad(|mic| mic.high_hz = f32::INFINITY),
            bad(|mic| mic.low_hz = -1.0),
            bad(|mic| mic.device.clear()),
            MicCalibration::default(),
            mic.clone(),
            mic.clone(),
        ];
        sanitise(&mut table);
        assert_eq!(table, [mic.clone()]);
        let mut many: Vec<MicCalibration> = (0..40)
            .map(|index| MicCalibration {
                device: index.to_string(),
                ..mic.clone()
            })
            .collect();
        sanitise(&mut many);
        assert_eq!(many.len(), MOST_CALIBRATIONS);
        // A new one is kept whatever there was, and takes its own microphone's place.
        keep(&mut many, mic.clone());
        keep(&mut many, mic.clone());
        assert_eq!(many.len(), MOST_CALIBRATIONS);
        assert_eq!(many.last(), Some(&mic));
        assert_eq!(many[0].device, "1");
    }
}
