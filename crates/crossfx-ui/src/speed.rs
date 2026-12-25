//! What every view of the speed modes shows (item 3.10, `speed-modes/design.md` §3.3, §5.2): the
//! numbers as each language writes them, the status line, and the quick-value rows of the Lite
//! menu and the trays.
//!
//! The Pro window's title-bar selector and its popup ([`crate::views::speed`]), the Lite window's
//! menu and both trays (`crossfx-app`) and Settings ▸ Browser all read these, so that a rate reads
//! «0,85×» and a status reads the same wherever it is shown.
//!
//! Each text has a form that takes the translation to use (`*_in`), so that a test can read
//! every table without changing the process's language under the other tests; the plain form
//! uses the interface language.

use crossfx_core::i18n::tr;
use crossfx_core::{ReverbStrength, SpeedMode, SpeedRates};

use crate::state::{
    BrowserSummary, SCRIPT_INSTALL_PATH, SCRIPT_NEEDED_NOTICE, SCRIPT_SILENT_NOTICE,
    SpeedReverbTrouble, UiState,
};

/// A translation: [`tr`], or one table's lookup in a test.
pub type Translate<'a> = &'a dyn Fn(&str) -> String;

/// `text`, a translation, with its `%s` filled in order, as [`crossfx_core::i18n::tr_args`] fills
/// them.
fn fill(mut text: String, args: &[&str]) -> String {
    for arg in args {
        text = text.replacen("%s", arg, 1);
    }
    text
}

/// A rate as a whole number of hundredths, the form a tray command carries it in (a command is
/// compared for equality, which a float is not). A rate that is not a number is 1×, which is
/// what a player plays then.
#[must_use]
pub fn hundredths(rate: f64) -> u32 {
    if rate.is_finite() {
        // Clamped first: the cast is then exact.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let value = (rate * 100.0).round().clamp(0.0, 100_000.0) as u32;
        value
    } else {
        100
    }
}

/// A rate from its hundredths: [`hundredths`] backwards.
#[must_use]
pub fn from_hundredths(hundredths: u32) -> f64 {
    f64::from(hundredths) / 100.0
}

/// A rate as the language writes it: the whole part and the two decimals around the table's own
/// separator, then «×» (U+00D7): «0,85×», "0.85×".
#[must_use]
pub fn rate_text(rate: f64) -> String {
    rate_text_in(&tr, rate)
}

/// [`rate_text`] in the translation `tr`.
#[must_use]
pub fn rate_text_in(tr: Translate<'_>, rate: f64) -> String {
    let hundredths = hundredths(rate);
    let whole = (hundredths / 100).to_string();
    let fraction = format!("{:02}", hundredths % 100);
    fill(tr("%s.%s×"), &[&whole, &fraction])
}

/// A strength as the language writes a percentage: «50 %», "50%", Turkish "%50".
#[must_use]
pub fn percent_text(percent: u8) -> String {
    percent_text_in(&tr, percent)
}

/// [`percent_text`] in the translation `tr`.
#[must_use]
pub fn percent_text_in(tr: Translate<'_>, percent: u8) -> String {
    fill(tr("%s%"), &[&percent.to_string()])
}

/// A mode's label in the interface language.
#[must_use]
pub fn mode_label(mode: SpeedMode) -> String {
    tr(mode.label())
}

/// A mode and, for a rate mode, its rate: «Замедленный, 0,85×», «Обычный».
#[must_use]
pub fn mode_with_rate(mode: SpeedMode, rates: &SpeedRates) -> String {
    mode_with_rate_in(&tr, mode, rates)
}

/// [`mode_with_rate`] in the translation `tr`.
#[must_use]
pub fn mode_with_rate_in(tr: Translate<'_>, mode: SpeedMode, rates: &SpeedRates) -> String {
    match rates.rate(mode) {
        Some(rate) => format!("{}, {}", tr(mode.label()), rate_text_in(tr, rate)),
        None => tr(mode.label()),
    }
}

/// The rows a menu lists under the modes for `mode` at `rate`: the mode's quick values in order,
/// the one equal to `rate` checked, and a rate that is no quick value as one extra checked row in
/// its place among them (design §5.2: «0,83×»). Empty for Normal.
#[must_use]
pub fn quick_rows(mode: SpeedMode, rate: Option<f64>) -> Vec<(f64, bool)> {
    quick_rows_in(mode, rate, false)
}

/// [`quick_rows`], or those of the wide speed range.
#[must_use]
pub fn quick_rows_in(mode: SpeedMode, rate: Option<f64>, wide: bool) -> Vec<(f64, bool)> {
    let quick = mode.quick_values_in(wide);
    if quick.is_empty() {
        return Vec::new();
    }
    let current = rate
        .and_then(|rate| mode.snap_rate_in(rate, wide))
        .map(hundredths);
    let mut rows: Vec<(f64, bool)> = quick
        .iter()
        .map(|&value| (value, current == Some(hundredths(value))))
        .collect();
    if let Some(rate) = current
        && !quick.iter().any(|&value| hundredths(value) == rate)
    {
        let rate = from_hundredths(rate);
        let at = rows
            .iter()
            .position(|&(value, _)| value > rate)
            .unwrap_or(rows.len());
        rows.insert(at, (rate, true));
    }
    rows
}

/// The status line of the speed modes (design §3.3), the first line of Settings ▸ Browser's
/// status and of the selector's tooltip: whether the browser script is connected, and if it is,
/// how many players it changes now. Not how many play, nor in which mode: the script counts only
/// those it changes, and a site rule or a speed set on the page can differ from the mode, so that
/// a player may be changed in Normal and left alone in Slowed. Plural-free: the tables have no
/// plural forms.
#[must_use]
pub fn status_line(browser: &BrowserSummary) -> String {
    status_line_in(&tr, browser)
}

/// [`status_line`] in the translation `tr`.
#[must_use]
pub fn status_line_in(tr: Translate<'_>, browser: &BrowserSummary) -> String {
    if browser.ports_busy {
        return tr("The browser script cannot connect: all of CrossFX's ports are busy");
    }
    // Before the frames, which are kept for a while after their last question.
    if browser.script_silent {
        return tr(SCRIPT_SILENT_NOTICE);
    }
    if browser.frames > 0 {
        return if browser.playing > 0 {
            fill(
                tr("Players CrossFX is changing: %s"),
                &[&browser.playing.to_string()],
            )
        } else {
            tr("CrossFX is not changing any player in the browser")
        };
    }
    if browser.script_seen == 0 {
        return tr("The browser script has not connected yet");
    }
    match browser.last_seen_days {
        Some(days) if days >= 1 => fill(
            tr("The browser script has been silent for days: %s"),
            &[&days.to_string()],
        ),
        _ => tr("The browser script is not connected"),
    }
}

/// The slider of `mode`'s speed on `value`, in the ordinary range or the `wide` one; `None` for
/// Normal, which has no speed to set. Speed's wide range runs to four times its start, so there
/// the slider is logarithmic: the everyday speeds keep a good part of it.
#[must_use]
pub fn rate_slider(value: &mut f64, mode: SpeedMode, wide: bool) -> Option<egui::Slider<'_>> {
    let range = mode.rate_range_in(wide)?;
    Some(
        egui::Slider::new(value, range)
            .step_by(crossfx_core::speed::RATE_STEP)
            .logarithmic(wide && mode == SpeedMode::Speed)
            .show_value(false),
    )
}

/// Whether the reverb is asked for anywhere, so that its trouble matters: the selected mode has it
/// ([`UiState::mode_has_reverb`]), or a site's rule does. As Settings ▸ Browser and `--status`
/// count it.
fn reverb_asked(state: &UiState) -> bool {
    state.mode_has_reverb(state.speed_mode) || state.browser.reverb_asked
}

/// Why CrossFX cannot add the reverb, as one line (design §3.3), while that matters: the
/// selected mode or a site's rule has the reverb, the page plays none of its own, and CrossFX's
/// cannot sound.
#[must_use]
pub fn reverb_line(state: &UiState) -> Option<String> {
    reverb_line_in(&tr, state)
}

/// [`reverb_line`] in the translation `tr`.
#[must_use]
pub fn reverb_line_in(tr: Translate<'_>, state: &UiState) -> Option<String> {
    reverb_line_for(tr, reverb_asked(state), &state.browser)
}

/// [`reverb_line_in`] where the browser's players are to get the `reverb`, or not, from what is
/// known of the browser: what Settings ▸ Browser shows, which has no [`UiState`].
#[must_use]
pub fn reverb_line_for(
    tr: Translate<'_>,
    reverb: bool,
    browser: &BrowserSummary,
) -> Option<String> {
    if !reverb || browser.reverb_in_page > 0 {
        return None;
    }
    Some(match browser.reverb_trouble? {
        SpeedReverbTrouble::OriginalFxSound => {
            tr("Reverb unavailable: the original FxSound is running")
        }
        SpeedReverbTrouble::NoOutputLane => tr("Reverb unavailable: CrossFX has no output device"),
        SpeedReverbTrouble::BrowserNotOnLane => {
            tr("Reverb unavailable: the browser does not play through CrossFX")
        }
        SpeedReverbTrouble::ApoCannotApplyReverb => {
            tr("Reverb unavailable: the APO cannot apply this reverb type")
        }
    })
}

/// Every line of the speed modes' status (design §3.3), in order: [`status_line`], the reverb's
/// trouble ([`reverb_line`]), the script installed in more than one manager, and the preferred
/// port taken by another program (the app's own line, translated already).
#[must_use]
pub fn status_lines(state: &UiState) -> Vec<String> {
    status_lines_in(&tr, state)
}

/// [`status_lines`] in the translation `tr`.
#[must_use]
pub fn status_lines_in(tr: Translate<'_>, state: &UiState) -> Vec<String> {
    status_lines_for(tr, reverb_asked(state), &state.browser)
}

/// [`status_lines_in`] where the browser's players are to get the `reverb`, or not, from what is
/// known of the browser: what Settings ▸ Browser shows, which has no [`UiState`].
#[must_use]
pub fn status_lines_for(tr: Translate<'_>, reverb: bool, browser: &BrowserSummary) -> Vec<String> {
    let mut lines = vec![status_line_in(tr, browser)];
    lines.extend(reverb_line_for(tr, reverb, browser));
    if browser.duplicates > 0 {
        lines.push(tr(
            "The script is installed in more than one manager: keep it in one.",
        ));
    }
    lines.extend(browser.port_line.clone());
    lines
}

/// The selector's tooltip on `mode`'s segment (design §5.2): the mode and its rate (and, for
/// a mode with the reverb, the strength), the status lines, and on a rate segment the hint that a second
/// click chooses the speed. On a greyed segment, instead of both, what a click on it says
/// ([`script_needed_text_in`]), and for a script that does not answer the way to the install
/// button too, for which the notice has no room.
#[must_use]
pub fn segment_tip(state: &UiState, mode: SpeedMode) -> String {
    segment_tip_in(&tr, state, mode)
}

/// [`segment_tip`] in the translation `tr`.
#[must_use]
pub fn segment_tip_in(tr: Translate<'_>, state: &UiState, mode: SpeedMode) -> String {
    let mut first = mode_with_rate_in(tr, mode, &state.speed_rates);
    if state.mode_has_reverb(mode) {
        first = format!(
            "{first}, {}",
            fill(
                tr("Reverb strength: %s"),
                &[&percent_text_in(tr, state.reverb_strength.percent())]
            )
        );
    }
    if state.speed_mode_greyed(mode) {
        let browser = &state.browser;
        let mut tip = format!("{first}\n{}", script_needed_text_in(tr, browser));
        if browser.script_silent && !browser.ports_busy {
            tip = format!("{tip}\n{}", install_path_in(tr, browser));
        }
        return tip;
    }
    let mut lines = vec![first];
    lines.extend(status_lines_in(tr, state));
    if mode.is_rate_mode() {
        lines.push(tr("Click again to choose the speed"));
    } else if state.speed_popup_offered(mode) {
        lines.push(tr("Click again to choose the reverb"));
    }
    lines.join("\n")
}

/// Why a speed mode is greyed, as its tooltip and a click on it say it: the browser script is to
/// be installed, with the way to its button on a line of its own, or does not answer, or, while
/// every port is busy and none could connect, that.
///
/// The Lite window's strip shows the first line and has the rest in its tooltip.
#[must_use]
pub fn script_needed_text_in(tr: Translate<'_>, browser: &BrowserSummary) -> String {
    if browser.ports_busy || browser.script_silent {
        status_line_in(tr, browser)
    } else {
        format!(
            "{}\n{}",
            tr(SCRIPT_NEEDED_NOTICE),
            install_path_in(tr, browser)
        )
    }
}

/// The way to the button that installs the browser script, each step called what the window calls
/// it: «Меню (три полоски рядом с названием CrossFX) > Настройки > Браузер > Установить скрипт для
/// браузера…».
#[must_use]
pub fn install_path_in(tr: Translate<'_>, browser: &BrowserSummary) -> String {
    use crate::dialogs::settings::{SettingsTab, install_label};
    let tab = SettingsTab::Browser;
    fill(
        tr(SCRIPT_INSTALL_PATH),
        &[
            &tr("Menu"),
            &tr("Settings"),
            &tr(tab.nav_label()),
            &install_label(tr, browser),
        ],
    )
}

/// The tray tooltip's line for the mode in effect (design §3.3), while it is not Normal:
/// «Режим скорости: Замедленный, 0,85×».
#[must_use]
pub fn tray_line(mode: SpeedMode, rate: Option<f64>) -> Option<String> {
    tray_line_in(&tr, mode, rate)
}

/// [`tray_line`] in the translation `tr`.
#[must_use]
pub fn tray_line_in(tr: Translate<'_>, mode: SpeedMode, rate: Option<f64>) -> Option<String> {
    if !mode.is_rate_mode() {
        return None;
    }
    let shown = match rate {
        Some(rate) => format!("{}, {}", tr(mode.label()), rate_text_in(tr, rate)),
        None => tr(mode.label()),
    };
    Some(fill(tr("Speed mode: %s"), &[&shown]))
}

/// The mark the tray icon carries for the speed mode (design §5.2, the owner's answers 9.5 and
/// 9.N3 a): only while remembering is on and the mode in effect is not Normal; an arrow down for
/// the slowed modes, up for Speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpeedBadge {
    /// Slowed and Slowed + Reverb.
    Down,
    /// Speed.
    Up,
}

impl SpeedBadge {
    /// The badge for `effective` (the mode in effect: Normal with the power off, at Everything
    /// and with the speed modes hidden), with remembering `remember`. `None` at Normal, and
    /// always without remembering.
    #[must_use]
    pub const fn of(remember: bool, effective: SpeedMode) -> Option<Self> {
        if !remember {
            return None;
        }
        match effective {
            SpeedMode::Original => None,
            SpeedMode::Slowed | SpeedMode::SlowedReverb => Some(Self::Down),
            SpeedMode::Speed => Some(Self::Up),
        }
    }
}

/// The strength's slider range, per cent.
#[must_use]
pub const fn strength_range() -> std::ops::RangeInclusive<u8> {
    ReverbStrength::MIN.percent()..=ReverbStrength::MAX.percent()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crossfx_core::i18n::{Catalogue, LANGUAGES};

    /// English: the keys themselves.
    pub(crate) fn english(key: &str) -> String {
        key.to_owned()
    }

    /// The table of `code`, read without touching the process's language, which the other tests
    /// draw with.
    pub(crate) fn table(code: &str) -> impl Fn(&str) -> String {
        let language = crossfx_core::i18n::language(code).expect("a language");
        let catalogue = Catalogue::for_language(language);
        move |key: &str| {
            catalogue
                .get(key)
                .unwrap_or(key)
                .replace(crossfx_core::i18n::BREAK, "")
        }
    }

    #[test]
    fn a_rate_reads_with_the_tables_own_separator_and_two_decimals() {
        assert_eq!(rate_text_in(&english, 0.85), "0.85×");
        assert_eq!(rate_text_in(&english, 0.8), "0.80×");
        assert_eq!(rate_text_in(&english, 1.25), "1.25×");
        assert_eq!(percent_text_in(&english, 50), "50%");
        let ru = table("ru");
        assert_eq!(rate_text_in(&ru, 0.85), "0,85×");
        assert_eq!(rate_text_in(&ru, 1.3), "1,30×");
        assert_eq!(percent_text_in(&ru, 50), "50\u{a0}%");
        assert_eq!(percent_text_in(&table("tr"), 50), "%50");
        assert_eq!(rate_text_in(&table("de"), 0.85), "0,85×");
        assert_eq!(rate_text_in(&table("ja"), 0.85), "0.85×");
        // A rate that is not a number is what a player then plays.
        assert_eq!(rate_text_in(&english, f64::NAN), "1.00×");
    }

    #[test]
    fn every_table_writes_a_rate_and_a_percentage_with_its_number_in_it() {
        for language in &LANGUAGES[1..] {
            let t = table(language.code);
            let rate = rate_text_in(&t, 0.85);
            assert!(
                rate.starts_with('0') && rate.contains("85") && rate.ends_with('×'),
                "{}: {rate:?}",
                language.code
            );
            assert_eq!(rate.chars().count(), 5, "{}: {rate:?}", language.code);
            let percent = percent_text_in(&t, 50);
            assert!(
                percent.contains("50") && percent.contains(['%', '٪']),
                "{}: {percent:?}",
                language.code
            );
        }
    }

    /// Design §5.5 ("Glyphs"): «×» (U+00D7), each table's decimal separator and percent sign,
    /// and the no-break space before «%» must exist in the faces the window draws them in, or
    /// they would show as empty boxes. Checked in every table, in both looks (CrossFX's face and
    /// the original's) and every weight, through egui's own fallback chain.
    #[test]
    fn every_tables_speeds_and_mode_names_have_a_glyph_in_the_window_faces() {
        let mut missing = Vec::new();
        for original_look in [false, true] {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::typeface::shown_definitions(original_look));
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .drop_without_applying_deltas();
            assert!(
                ctx.fonts_mut(|fonts| !fonts.has_glyph(&crate::theme::regular(14.0), '▸')),
                "the check sees a glyph no face carries"
            );
            for language in &LANGUAGES {
                let t = table(language.code);
                let mut texts = vec![
                    rate_text_in(&t, 0.85),
                    rate_text_in(&t, 1.25),
                    percent_text_in(&t, 50),
                    t("Speed mode"),
                ];
                texts.extend(SpeedMode::ALL.iter().map(|mode| t(mode.label())));
                for font in [
                    crate::theme::regular(14.0),
                    crate::theme::semibold(14.0),
                    crate::theme::bold(14.0),
                ] {
                    ctx.fonts_mut(|fonts| {
                        for text in &texts {
                            for c in text.chars() {
                                if c != ' ' && !fonts.has_glyph(&font, c) {
                                    missing.push(format!(
                                        "{} ({}): {c:?} U+{:04X} in {text:?}",
                                        language.code,
                                        if original_look { "original" } else { "CrossFX" },
                                        u32::from(c)
                                    ));
                                }
                            }
                        }
                    });
                }
            }
        }
        assert!(missing.is_empty(), "no glyph for:\n{}", missing.join("\n"));
    }

    #[test]
    fn the_russian_mode_reads_with_its_rate_as_the_design_shows_it() {
        let ru = table("ru");
        let rates = SpeedRates::default();
        assert_eq!(
            mode_with_rate_in(&ru, SpeedMode::Slowed, &rates),
            "Замедленный, 0,85×"
        );
        assert_eq!(
            mode_with_rate_in(&ru, SpeedMode::Original, &rates),
            "Обычный"
        );
        assert_eq!(
            mode_with_rate_in(&ru, SpeedMode::Speed, &rates),
            "Ускоренный, 1,25×"
        );
    }

    #[test]
    fn the_quick_rows_check_the_rate_and_an_off_step_rate_is_one_extra_checked_row() {
        assert_eq!(
            quick_rows(SpeedMode::Slowed, Some(0.85)),
            vec![(0.75, false), (0.80, false), (0.85, true), (0.90, false)]
        );
        // 0.83 is no quick value: one extra row, checked, in its place.
        assert_eq!(
            quick_rows(SpeedMode::SlowedReverb, Some(0.83)),
            vec![
                (0.75, false),
                (0.80, false),
                (0.83, true),
                (0.85, false),
                (0.90, false)
            ]
        );
        // Below and above every quick value.
        assert_eq!(quick_rows(SpeedMode::Slowed, Some(0.5))[0], (0.5, true));
        assert_eq!(
            quick_rows(SpeedMode::Speed, Some(1.5)).last(),
            Some(&(1.5, true))
        );
        assert_eq!(quick_rows(SpeedMode::Speed, Some(1.25)).len(), 5);
        // Normal has none.
        assert!(quick_rows(SpeedMode::Original, None).is_empty());
        assert_eq!(
            quick_rows_in(SpeedMode::Speed, Some(2.5), true),
            [
                (1.25, false),
                (1.5, false),
                (2.0, false),
                (2.5, true),
                (3.0, false),
                (4.0, false)
            ]
        );
        // Exactly one row is checked whatever the rate, and the rows stay in order.
        for mode in [SpeedMode::Slowed, SpeedMode::Speed, SpeedMode::SlowedReverb] {
            let range = mode.rate_range().unwrap();
            for step in hundredths(*range.start())..=hundredths(*range.end()) {
                let rate = from_hundredths(step);
                let rows = quick_rows(mode, Some(rate));
                assert_eq!(
                    rows.iter().filter(|(_, checked)| *checked).count(),
                    1,
                    "{mode:?} at {rate}"
                );
                assert!(rows.windows(2).all(|w| w[0].0 < w[1].0), "{rows:?}");
            }
        }
    }

    #[test]
    fn hundredths_round_trip_every_slider_position() {
        for value in 50..=150 {
            assert_eq!(hundredths(from_hundredths(value)), value);
        }
        assert_eq!(hundredths(f64::NAN), 100);
        assert_eq!(hundredths(-1.0), 0);
    }

    #[test]
    fn the_status_line_says_what_the_browser_script_is_doing() {
        let never = BrowserSummary::default();
        assert_eq!(
            status_line_in(&english, &never),
            "The browser script has not connected yet"
        );
        let silent = BrowserSummary {
            script_seen: 1,
            last_seen_days: Some(3),
            ..BrowserSummary::default()
        };
        assert_eq!(
            status_line_in(&english, &silent),
            "The browser script has been silent for days: 3"
        );
        let today = BrowserSummary {
            script_seen: 1,
            last_seen_days: Some(0),
            ..BrowserSummary::default()
        };
        assert_eq!(
            status_line_in(&english, &today),
            "The browser script is not connected"
        );
        let idle = BrowserSummary {
            frames: 2,
            script_seen: 1,
            ..BrowserSummary::default()
        };
        assert_eq!(
            status_line_in(&english, &idle),
            "CrossFX is not changing any player in the browser"
        );
        let playing = BrowserSummary {
            playing: 2,
            ..idle.clone()
        };
        assert_eq!(
            status_line_in(&english, &playing),
            "Players CrossFX is changing: 2"
        );
        let busy = BrowserSummary {
            ports_busy: true,
            ..playing
        };
        assert_eq!(
            status_line_in(&english, &busy),
            "The browser script cannot connect: all of CrossFX's ports are busy"
        );
        assert_eq!(
            status_line_in(&table("ru"), &silent),
            "Скрипт для браузера молчит, дней: 3"
        );
    }

    #[test]
    fn the_reverbs_trouble_is_a_line_only_in_a_mode_with_the_reverb_without_the_pages_own() {
        let mut state = UiState {
            speed_mode: SpeedMode::SlowedReverb,
            ..UiState::default()
        };
        state.browser.reverb_trouble = Some(SpeedReverbTrouble::OriginalFxSound);
        assert_eq!(
            reverb_line_in(&english, &state).as_deref(),
            Some("Reverb unavailable: the original FxSound is running")
        );
        state.browser.reverb_trouble = Some(SpeedReverbTrouble::ApoCannotApplyReverb);
        assert_eq!(
            reverb_line_in(&english, &state).as_deref(),
            Some("Reverb unavailable: the APO cannot apply this reverb type")
        );
        state.browser.reverb_trouble = Some(SpeedReverbTrouble::OriginalFxSound);
        state.browser.reverb_in_page = 1;
        assert_eq!(
            reverb_line_in(&english, &state),
            None,
            "the page reverbs itself"
        );
        state.browser.reverb_in_page = 0;
        state.speed_mode = SpeedMode::Slowed;
        assert_eq!(
            reverb_line_in(&english, &state),
            None,
            "no reverb asked for"
        );
        // «Also add the reverb in: Normal, Speed»: each switch counts in its own mode alone.
        for mode in [SpeedMode::Original, SpeedMode::Speed] {
            state.speed_mode = mode;
            state.speed_reverb_in_normal = mode == SpeedMode::Speed;
            state.speed_reverb_in_speed = mode == SpeedMode::Original;
            assert_eq!(reverb_line_in(&english, &state), None, "{mode:?}");
            state.speed_reverb_in_normal = mode == SpeedMode::Original;
            state.speed_reverb_in_speed = mode == SpeedMode::Speed;
            assert!(reverb_line_in(&english, &state).is_some(), "{mode:?}");
        }
        // N16-1: a site's rule asks for it in a mode without any.
        state.speed_mode = SpeedMode::Original;
        state.speed_reverb_in_normal = false;
        let line = "Reverb unavailable: the original FxSound is running";
        for asked in [false, true] {
            state.browser.reverb_asked = asked;
            assert_eq!(reverb_line_in(&english, &state).is_some(), asked);
            let lines = status_lines_in(&english, &state);
            assert_eq!(lines.iter().any(|said| said == line), asked);
            let tip = segment_tip_in(&english, &state, SpeedMode::Original);
            assert_eq!(tip.lines().any(|said| said == line), asked, "{tip}");
        }
        state.browser.reverb_asked = false;
        state.speed_mode = SpeedMode::SlowedReverb;
        state.browser.reverb_trouble = None;
        assert_eq!(reverb_line_in(&english, &state), None);
        state.browser.duplicates = 1;
        state.browser.port_line = Some("port line".to_owned());
        assert_eq!(
            status_lines_in(&english, &state),
            [
                "The browser script has not connected yet",
                "The script is installed in more than one manager: keep it in one.",
                "port line"
            ]
        );
    }

    #[test]
    fn a_segments_tip_names_the_mode_the_rate_the_status_and_on_a_rate_mode_the_second_click() {
        let mut state = UiState::default();
        state.browser.script_seen = 1;
        assert_eq!(
            segment_tip_in(&english, &state, SpeedMode::Speed),
            "Speed, 1.25×\nThe browser script is not connected\nClick again to choose the speed"
        );
        assert_eq!(
            segment_tip_in(&english, &state, SpeedMode::Original),
            "Normal\nThe browser script is not connected"
        );
        let tip = segment_tip_in(&english, &state, SpeedMode::SlowedReverb);
        assert!(
            tip.starts_with("Slowed + Reverb, 0.85×, Reverb strength: 50%\n"),
            "{tip}"
        );
        state.speed_reverb_in_speed = true;
        let tip = segment_tip_in(&english, &state, SpeedMode::Speed);
        assert!(
            tip.starts_with("Speed, 1.25×, Reverb strength: 50%\n"),
            "{tip}"
        );
        let ru = segment_tip_in(&table("ru"), &state, SpeedMode::SlowedReverb);
        assert!(
            ru.starts_with("Замедленный + реверб, 0,85×, Сила реверберации: 50\u{a0}%\n"),
            "{ru}"
        );
    }

    #[test]
    fn a_mode_is_greyed_only_while_no_script_ever_connected_and_it_is_not_the_selected_one() {
        let mut state = UiState::default();
        let greyed = |state: &UiState| SpeedMode::ALL.map(|mode| state.speed_mode_greyed(mode));
        assert_eq!(greyed(&state), [false, true, true, true], "never Normal");
        // A remembered mode, or the command line's, is shown as chosen.
        state.speed_mode = SpeedMode::Slowed;
        assert_eq!(greyed(&state), [false, false, true, true]);
        state.speed_mode = SpeedMode::Original;
        // A script that connected once, one that polls now, and a file not read yet.
        for browser in [
            BrowserSummary {
                script_seen: 1,
                ..BrowserSummary::default()
            },
            BrowserSummary {
                frames: 1,
                ..BrowserSummary::default()
            },
            BrowserSummary {
                script_unknown: true,
                ..BrowserSummary::default()
            },
        ] {
            state.browser = browser;
            assert_eq!(greyed(&state), [false; 4], "{:?}", state.browser);
        }
    }

    #[test]
    fn a_greyed_segments_tip_says_what_a_click_on_it_says() {
        let mut state = UiState::default();
        assert_eq!(
            segment_tip_in(&english, &state, SpeedMode::Speed),
            "Speed, 1.25×\nTo change the speed of players in the browser, install the browser \
             script\nMenu (the three lines next to the CrossFX name) > Settings > Browser > \
             Install the browser script…"
        );
        assert_eq!(
            segment_tip_in(&table("ru"), &state, SpeedMode::Slowed),
            "Замедленный, 0,85×\nЧтобы менять скорость плееров в браузере, установите скрипт для \
             браузера\nМеню (три полоски рядом с названием CrossFX) > Настройки > Браузер > \
             Установить скрипт для браузера…"
        );
        // The key was lost: Settings ▸ Browser's button is called otherwise, and so is the path's.
        state.browser.key_lost = true;
        let tip = segment_tip_in(&english, &state, SpeedMode::Speed);
        assert!(
            tip.ends_with("> Settings > Browser > Install again…"),
            "{tip}"
        );
        state.browser.key_lost = false;
        // Normal is no greyed segment.
        assert_eq!(
            segment_tip_in(&english, &state, SpeedMode::Original),
            "Normal\nThe browser script has not connected yet"
        );
        state.browser.ports_busy = true;
        assert_eq!(
            segment_tip_in(&english, &state, SpeedMode::Speed),
            "Speed, 1.25×\nThe browser script cannot connect: all of CrossFX's ports are busy"
        );
        // A script that does not answer: its own sentence, and the way under it.
        state.browser = BrowserSummary {
            script_seen: 1,
            script_silent: true,
            ..BrowserSummary::default()
        };
        assert_eq!(
            segment_tip_in(&english, &state, SpeedMode::Speed),
            format!(
                "Speed, 1.25×\n{SCRIPT_SILENT_NOTICE}\n{}",
                install_path_in(&english, &state.browser)
            )
        );
        assert_eq!(
            script_needed_text_in(&english, &state.browser),
            SCRIPT_SILENT_NOTICE,
            "the notice has its button, and no room for the way"
        );
        // One that answers: no way to anywhere.
        state.browser = BrowserSummary {
            script_seen: 1,
            frames: 1,
            ..BrowserSummary::default()
        };
        assert_eq!(
            segment_tip_in(&english, &state, SpeedMode::Speed),
            "Speed, 1.25×\nCrossFX is not changing any player in the browser\nClick again to choose the \
             speed"
        );
    }

    /// The path is made of the window's own names: the menu button's tip, its first row and
    /// Settings' tab and button, in every table.
    #[test]
    fn the_way_to_the_script_names_every_step_as_the_window_does_in_every_language() {
        for language in &LANGUAGES[1..] {
            let t = table(language.code);
            let path = install_path_in(&t, &BrowserSummary::default());
            let mut rest = path.as_str();
            for step in ["Menu", "Settings", "Browser", "Install the browser script…"] {
                let step = t(step);
                let Some((_, after)) = rest.split_once(step.as_str()) else {
                    panic!("{}: no {step:?} in its place in {path:?}", language.code);
                };
                rest = after;
            }
            assert!(!path.contains("%s"), "{}: {path:?}", language.code);
            assert!(path.contains("CrossFX"), "{}: {path:?}", language.code);
        }
    }
}
