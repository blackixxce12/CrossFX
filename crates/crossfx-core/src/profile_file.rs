//! Reading a headphone profile from a file the user chose (AGENTS.md 3.13, design §5.4): AutoEq's
//! "EqualizerAPO ParametricEq" text, which is a small part of Equalizer APO's configuration
//! language.
//!
//! CrossFX distributes no profile and opens no connection for such a file: the user downloads it
//! from autoeq.app in their own browser and chooses it, drops it on the window or pastes its text
//! (design §2). The headphone list the user can have CrossFX download instead is `crate::opra`.
//!
//! **What is read:** `Preamp:`, `Filter n: ON|OFF` with `PK`, `PEQ`, `LS`, `LSC`, `LSQ`, `HS`,
//! `HSC`, `HSQ`, each with `Fc`, `Gain` and `Q`; comments (`#`), blank lines, a byte-order mark,
//! UTF-16, a decimal comma. A filter that is `OFF`, or of the type `None`, is skipped.
//!
//! **All or nothing: half a profile is a wrong profile.** Every other line is refused with its
//! number: a shelf or peak without Q, `BW Oct`, `T60`, a slope, `Channel:`, `Include:`, `Device:`,
//! pass, notch and all-pass filters, `Convolution:`, any command this does not know. `GraphicEQ:`
//! is refused with a sentence of its own, as are a file over [`MOST_BYTES`], one with more than
//! [`MOST_FILTERS`] filters and one with none. A value out of its range is refused, not clamped.

use crate::calibration::{FC_HZ, FilterKind, MOST_FILTERS, PREAMP_DB, ProfileFilter};

/// The largest file read (design §5.4); AutoEq's are under 1 kB.
pub const MOST_BYTES: usize = 64 * 1024;

/// The longest name kept for a profile, in characters.
const MOST_NAME_CHARS: usize = 120;

/// A profile as the file holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    /// The file's preamp, dB (0 when it has none; several are added up, as Equalizer APO does).
    pub preamp_db: f32,
    /// The filters that are on, in the file's order.
    pub filters: Vec<ProfileFilter>,
}

/// Why a file is not used. Each has its own sentence in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// This line (1-based) is not supported, or a value on it is out of its range.
    Line(usize),
    /// A graphic equalizer: the user chose the wrong format on the site.
    GraphicEq,
    /// More than [`MOST_FILTERS`] filters are on.
    TooManyFilters,
    /// No filter is on, or the file is larger than [`MOST_BYTES`]: not a headphone profile.
    NotAProfile,
}

/// Read `bytes` as a profile (module docs).
///
/// # Errors
/// [`Refusal`]: the whole file is refused, nothing of it is used.
pub fn parse(bytes: &[u8]) -> Result<Parsed, Refusal> {
    if bytes.len() > MOST_BYTES {
        return Err(Refusal::NotAProfile);
    }
    let text = decode(bytes);
    let mut preamp_db = 0.0_f32;
    let mut filters = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        let line = raw.trim().trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((command, rest)) = line.split_once(':') else {
            return Err(Refusal::Line(number));
        };
        let command = command.trim();
        if command.eq_ignore_ascii_case("GraphicEQ") {
            return Err(Refusal::GraphicEq);
        }
        if command.eq_ignore_ascii_case("Preamp") {
            preamp_db += preamp(rest).ok_or(Refusal::Line(number))?;
            continue;
        }
        if !is_filter_command(command) {
            return Err(Refusal::Line(number));
        }
        match filter(rest).ok_or(Refusal::Line(number))? {
            None => {}
            Some(_) if filters.len() == MOST_FILTERS => return Err(Refusal::TooManyFilters),
            Some(found) => filters.push(found),
        }
    }
    if !PREAMP_DB.contains(&preamp_db) {
        return Err(Refusal::NotAProfile);
    }
    if filters.is_empty() {
        return Err(Refusal::NotAProfile);
    }
    Ok(Parsed { preamp_db, filters })
}

/// The profile's name from the file's: without `.txt` and without the `ParametricEq` ending, any
/// case — "Example Headphones ParametricEQ.txt" is "Example Headphones". Control characters are
/// dropped and the name is kept short.
#[must_use]
pub fn profile_name(file_name: &str) -> String {
    let mut name = file_name.trim();
    if let Some(stem) = strip_suffix_ignore_case(name, ".txt") {
        name = stem;
    }
    name = name.trim_end_matches([' ', '_', '-', '.']);
    if let Some(stem) = strip_suffix_ignore_case(name, "ParametricEq") {
        name = stem;
    }
    name.trim_matches([' ', '_', '-', '.'])
        .chars()
        .filter(|c| !c.is_control())
        .take(MOST_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn strip_suffix_ignore_case<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let cut = text.len().checked_sub(suffix.len())?;
    let (head, tail) = (text.get(..cut)?, text.get(cut..)?);
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

/// The text of the file: UTF-8 or UTF-16 by its byte-order mark, otherwise UTF-8, a broken
/// sequence replaced (a filter line with one is then refused, a comment with one does no harm).
pub(crate) fn decode(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let (pairs, _) = rest.as_chunks::<2>();
        let words = pairs.iter().map(|pair| word(*pair)).collect::<Vec<_>>();
        String::from_utf16_lossy(&words)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// `Filter`, `Filter 1`, `Filter1`: Equalizer APO's filter command, numbered or not.
fn is_filter_command(command: &str) -> bool {
    let Some(rest) = strip_prefix_ignore_case(command, "Filter") else {
        return false;
    };
    let number = rest.trim();
    number.chars().all(|c| c.is_ascii_digit())
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let (head, tail) = (text.get(..prefix.len())?, text.get(prefix.len()..)?);
    head.eq_ignore_ascii_case(prefix).then_some(tail)
}

/// `Preamp: -5.4 dB`.
fn preamp(rest: &str) -> Option<f32> {
    let mut words = rest.split_whitespace();
    let value = number(words.next()?)?;
    match words.next() {
        None => {}
        Some(unit) if unit.eq_ignore_ascii_case("dB") => {}
        Some(_) => return None,
    }
    words.next().is_none().then_some(value)
}

/// What follows `Filter n:`. `Some(None)` for a filter that is off or of the type `None`;
/// `None` for a line that is refused.
fn filter(rest: &str) -> Option<Option<ProfileFilter>> {
    let mut words = rest.split_whitespace().peekable();
    let state = words.next()?;
    if state.eq_ignore_ascii_case("OFF") {
        return Some(None);
    }
    if !state.eq_ignore_ascii_case("ON") {
        return None;
    }
    let kind = words.next()?;
    if kind.eq_ignore_ascii_case("None") {
        return words.next().is_none().then_some(None);
    }
    let kind = FilterKind::parse(kind)?;
    let (mut fc, mut gain, mut q) = (None, None, None);
    while let Some(key) = words.next() {
        let value = words.next()?;
        if key.eq_ignore_ascii_case("Fc") {
            let value = frequency(value)?;
            if words
                .peek()
                .is_some_and(|unit| unit.eq_ignore_ascii_case("Hz"))
            {
                words.next();
            }
            fc.replace(value).is_none().then_some(())?;
        } else if key.eq_ignore_ascii_case("Gain") {
            let value = number(value)?;
            if words
                .peek()
                .is_some_and(|unit| unit.eq_ignore_ascii_case("dB"))
            {
                words.next();
            }
            gain.replace(value).is_none().then_some(())?;
        } else if key.eq_ignore_ascii_case("Q") {
            q.replace(number(value)?).is_none().then_some(())?;
        } else {
            // BW Oct, T60, a slope, anything else: refused.
            return None;
        }
    }
    let found = ProfileFilter {
        kind,
        fc: fc?,
        gain_db: gain?,
        q: q?,
    };
    found.is_valid().then_some(Some(found))
}

/// A frequency: as [`number`], but `10,000` is refused — a thousands separator or a decimal
/// comma, nobody can tell, and either reading is in range.
fn frequency(word: &str) -> Option<f32> {
    if let Some((_, after)) = word.split_once(',')
        && after.len() == 3
        && after.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let value = number(word)?;
    FC_HZ.contains(&value).then_some(value)
}

/// A finite decimal number, with a point or a comma; nothing else (no expressions, no `inf`).
fn number(word: &str) -> Option<f32> {
    if word.contains('.') && word.contains(',') {
        return None;
    }
    let word = word.replace(',', ".");
    let digits = word.strip_prefix(['-', '+']).unwrap_or(&word);
    if digits.is_empty()
        || !digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        || !digits.chars().any(|c| c.is_ascii_digit())
    {
        return None;
    }
    word.parse::<f32>().ok().filter(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every curve here is made up for the tests: no measured data is in the repository (design §2).
    const MADE_UP: &str = "Preamp: -5.4 dB\r\n\
        Filter 1: ON LSC Fc 105 Hz Gain 4.0 dB Q 0.70\r\n\
        Filter 2: ON PK Fc 210 Hz Gain -2.5 dB Q 0.80\r\n\
        Filter 3: ON PK Fc 2400 Hz Gain 3.1 dB Q 1.90\r\n\
        Filter 4: ON HSC Fc 9000 Hz Gain -3.0 dB Q 0.70\r\n";

    fn peak(fc: f32, gain_db: f32, q: f32) -> ProfileFilter {
        ProfileFilter {
            kind: FilterKind::Peak,
            fc,
            gain_db,
            q,
        }
    }

    #[test]
    fn an_autoeq_style_file_is_read_whole() {
        let parsed = parse(MADE_UP.as_bytes()).unwrap();
        assert!((parsed.preamp_db + 5.4).abs() < 1e-6);
        assert_eq!(parsed.filters.len(), 4);
        assert_eq!(parsed.filters[0].kind, FilterKind::LowShelf);
        assert_eq!(parsed.filters[1], peak(210.0, -2.5, 0.8));
        assert_eq!(parsed.filters[3].kind, FilterKind::HighShelf);
    }

    #[test]
    fn comments_blank_lines_marks_utf16_and_a_decimal_comma_are_read() {
        let text = "# made up\n\n  Preamp: -3,5 dB  \nFilter: ON PEQ Fc 1000 Hz Gain -2,5 dB Q 1,41\n\
            Filter 2: OFF PK Fc 1 Hz Gain 99 dB\nFilter 3: ON None\nfilter3: on lsq fc 80 hz gain 2 db q 0.7\n";
        let expected = parse(text.as_bytes()).unwrap();
        assert!((expected.preamp_db + 3.5).abs() < 1e-6);
        assert_eq!(expected.filters.len(), 2);
        assert_eq!(expected.filters[0], peak(1000.0, -2.5, 1.41));
        assert_eq!(expected.filters[1].kind, FilterKind::LowShelf);
        let mut utf8 = vec![0xEF, 0xBB, 0xBF];
        utf8.extend_from_slice(text.as_bytes());
        assert_eq!(parse(&utf8).unwrap(), expected);
        let mut le = vec![0xFF, 0xFE];
        let mut be = vec![0xFE, 0xFF];
        for word in text.encode_utf16() {
            le.extend_from_slice(&word.to_le_bytes());
            be.extend_from_slice(&word.to_be_bytes());
        }
        assert_eq!(parse(&le).unwrap(), expected);
        assert_eq!(parse(&be).unwrap(), expected);
    }

    #[test]
    fn what_is_not_supported_is_refused_whole_with_its_line() {
        for (line, why) in [
            ("Filter 2: ON LSC Fc 105 Hz Gain 4 dB", "a shelf without Q"),
            ("Filter 2: ON PK Fc 105 Hz Gain 4 dB", "a peak without Q"),
            ("Filter 2: ON PK Fc 105 Hz Gain 4 dB BW Oct 1", "BW Oct"),
            ("Filter 2: ON LS Fc 105 Hz Gain 4 dB T60 2", "T60"),
            ("Filter 2: ON LSC 12 dB Fc 105 Hz Gain 4 dB", "a slope"),
            ("Filter 2: ON LP Fc 105 Hz Q 0.7", "a low pass"),
            ("Filter 2: ON HP Fc 105 Hz Q 0.7", "a high pass"),
            ("Filter 2: ON BP Fc 105 Hz Q 0.7", "a band pass"),
            ("Filter 2: ON NO Fc 105 Hz Q 0.7", "a notch"),
            ("Filter 2: ON AP Fc 105 Hz Q 0.7", "an all-pass"),
            ("Channel: L", "Channel"),
            ("Include: other.txt", "Include"),
            ("Device: Speakers", "Device"),
            ("Convolution: room.wav", "Convolution"),
            ("Stage: post-mix", "an unknown command"),
            (
                "Filter 2: ON PK Fc 105 Hz Gain 4 dB Q 0.7 Q 0.8",
                "a value twice",
            ),
            ("Filter 2: ON PK Fc 5 Hz Gain 4 dB Q 0.7", "Fc out of range"),
            (
                "Filter 2: ON PK Fc 105 Hz Gain 25 dB Q 0.7",
                "gain out of range",
            ),
            ("Filter 2: ON PK Fc 105 Hz Gain 4 dB Q 30", "Q out of range"),
            (
                "Filter 2: ON PK Fc 10,000 Hz Gain 4 dB Q 0.7",
                "a thousands separator",
            ),
            ("Filter 2: ON PK Fc 1e3 Hz Gain 4 dB Q 0.7", "an exponent"),
            ("Filter 2: ON PK Fc inf Hz Gain 4 dB Q 0.7", "infinity"),
            ("Filter 2: ON PK Fc 105 kHz Gain 4 dB Q 0.7", "another unit"),
            (
                "Filter 2: MAYBE PK Fc 105 Hz Gain 4 dB Q 0.7",
                "neither on nor off",
            ),
            ("Preamp: -6 dB 3", "a preamp with more"),
            ("Preamp: sqrt(2)", "an expression"),
            ("just words", "no command"),
        ] {
            let text = format!("Preamp: -6 dB\n{line}\nFilter 3: ON PK Fc 100 Hz Gain 1 dB Q 1\n");
            assert_eq!(parse(text.as_bytes()), Err(Refusal::Line(2)), "{why}");
        }
    }

    #[test]
    fn a_graphic_equalizer_too_many_filters_and_no_filters_have_their_own_reasons() {
        assert_eq!(
            parse(b"GraphicEQ: 20 -3.1; 21 -3.0; 22 -2.9"),
            Err(Refusal::GraphicEq)
        );
        let mut many = String::from("Preamp: -6 dB\n");
        for number in 1..=21 {
            many += &format!(
                "Filter {number}: ON PK Fc {} Hz Gain -1 dB Q 1\n",
                100 * number
            );
        }
        assert_eq!(parse(many.as_bytes()), Err(Refusal::TooManyFilters));
        let twenty = many.lines().take(21).collect::<Vec<_>>().join("\n");
        assert_eq!(parse(twenty.as_bytes()).unwrap().filters.len(), 20);
        assert_eq!(parse(b""), Err(Refusal::NotAProfile));
        assert_eq!(
            parse(b"# nothing\nPreamp: -3 dB\n"),
            Err(Refusal::NotAProfile)
        );
        assert_eq!(
            parse(b"Filter 1: OFF PK Fc 100 Hz Gain 1 dB Q 1"),
            Err(Refusal::NotAProfile)
        );
        let mut large = MADE_UP.as_bytes().to_vec();
        large.resize(MOST_BYTES + 1, b'\n');
        assert_eq!(parse(&large), Err(Refusal::NotAProfile));
        large.truncate(MOST_BYTES);
        assert!(parse(&large).is_ok());
        assert_eq!(
            parse(b"Preamp: -40 dB\nFilter 1: ON PK Fc 100 Hz Gain -1 dB Q 1"),
            Err(Refusal::NotAProfile)
        );
    }

    #[test]
    fn random_bytes_never_panic_and_never_give_a_filter_out_of_range() {
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let alphabet = b"Filter 1:ONPKLSCHSQFcGainHzdB0123456789.,-+ \n\r#\t:";
        for round in 0..20_000 {
            let len = (next() % 300) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    let byte = next();
                    if round % 2 == 0 {
                        byte as u8
                    } else {
                        alphabet[(byte % alphabet.len() as u64) as usize]
                    }
                })
                .collect();
            if let Ok(parsed) = parse(&bytes) {
                assert!(!parsed.filters.is_empty() && parsed.filters.len() <= MOST_FILTERS);
                assert!(parsed.filters.iter().all(ProfileFilter::is_valid));
                assert!(PREAMP_DB.contains(&parsed.preamp_db));
            }
        }
        // Mutations of a good file: each is read whole or refused whole.
        for round in 0..5_000 {
            let mut bytes = MADE_UP.as_bytes().to_vec();
            let at = (next() % bytes.len() as u64) as usize;
            bytes[at] = alphabet[(next() % alphabet.len() as u64) as usize];
            if round % 3 == 0 {
                bytes.truncate((next() % bytes.len() as u64) as usize);
            }
            if let Ok(parsed) = parse(&bytes) {
                assert!(parsed.filters.iter().all(ProfileFilter::is_valid));
            }
        }
    }

    #[test]
    fn the_profiles_name_is_the_files_without_its_ending() {
        assert_eq!(
            profile_name("Example Headphones ParametricEQ.txt"),
            "Example Headphones"
        );
        assert_eq!(profile_name("Made Up 2.0 parametriceq.TXT"), "Made Up 2.0");
        assert_eq!(profile_name("Made_Up_One_ParametricEq.txt"), "Made_Up_One");
        assert_eq!(profile_name("my curve.txt"), "my curve");
        assert_eq!(profile_name("no ending"), "no ending");
        assert_eq!(profile_name("ParametricEQ.txt"), "");
        assert_eq!(profile_name("tab\there.txt"), "tabhere");
        assert_eq!(profile_name(&"x".repeat(500)).chars().count(), 120);
        assert_eq!(profile_name("Модель Ё ParametricEQ.txt"), "Модель Ё");
    }
}
