//! Every line of text the windows draw fits the box it is drawn in: in Manrope, in every language.
//!
//! The window's boxes were measured in Gilroy (`docs/spec/01-window-layout.md` §2.3), and the
//! font that fills them now is Manrope at its type scale (`crossfx_ui::typeface`). The scale makes
//! Manrope's text narrower than Gilroy's on the whole — 0.95 of it in the Latin and Cyrillic
//! tables — but not word by word: a short word full of `t`s and `f`s, French "Effets" or Czech
//! "Zrušit", comes out up to 8 % wider. So no box is taken on trust. Each window is drawn
//! headless, as the application draws it, in each of the thirty languages, and every text it
//! paints is held to four rules:
//!
//! - **not cut**: a line elided with `…` ([`egui::Galley::elided`]) is a label its box could not
//!   hold;
//! - **not clipped**: a wrapped text whose lines run past the rectangle it is clipped to is a
//!   note its box could not hold;
//! - **not over another text**: a label that spills into its neighbour's room;
//! - **inside the window**.
//!
//! What the design cuts on purpose is in [`designed_cut`], each with its reason. The library's
//! own tests measure many of these boxes one by one, key by key; this one draws the windows whole,
//! so a box nobody thought to measure is measured too.
//!
//! The language is the process's (`crossfx_core::i18n::set_language`), which is why this is a
//! test binary of its own, its tests taking turns at [`LANGUAGE`].

use crossfx_core::audio_mode::{
    ApoFacts, CrossfxDriverFacts, DriverState, Edition, Entry, ModeFacts, Reason, Unavailable,
    resolve,
};
use crossfx_core::enhancers::{
    DeviceEffects, EffectFacts, EffectLanes, Kind, MicrophoneFacts, OutputFacts, Processing,
    Spatial, VoiceClarity, findings,
};
use crossfx_core::i18n::{self, LANGUAGES};
use crossfx_core::microphone_fit::{MicrophoneFit, MicrophoneObstacle};
use crossfx_core::quiet_output::Levelled;
use crossfx_core::silent_output::Why;
use crossfx_core::site_rules::normalise_site;
use crossfx_core::{
    AppKey, AudioDevice, AudioMode, DeviceDirection, InterfaceFont, PageAction, PageKey, Platform,
    Settings, SiteRule, SpeedMode, ThemeMode, ViewMode, WindowsParity,
};
use crossfx_ui::dialogs::browser_extras::{self, Editing, KeyRefusal, Recording, SiteDraft};
use crossfx_ui::dialogs::cable_names::{self, CableNamesPane, HelperTrouble};
use crossfx_ui::dialogs::device_effects::{self, DeviceEffectsPane, ShownFinding, finding_text};
use crossfx_ui::dialogs::mode_pane;
use crossfx_ui::dialogs::settings::{
    self, AppLane, AppRow, DevicePriority, FontMessage, FontPane, GilroyFound, NavIcons,
    SettingsDialog, SettingsState, SettingsTab, WINDOW_SIZE,
};
use crossfx_ui::modes::{self, Halt, Line, ModesPane};
use crossfx_ui::state::{
    ADDITIONS_SCRIPT_REV, BrowserSummary, CABLE_NAMED, CABLE_NAMES_BUTTON, NoticeLink, PresetEntry,
    SpeedReverbTrouble, levelled_notice, quiet_notice, silent_notice,
};
use crossfx_ui::{AssetCache, Palette, UiState, ViewScratch, layout, speed, typeface, views};
use egui::epaint::ClippedShape;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, Shape, Vec2, pos2};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The process's language, one test at a time.
static LANGUAGE: Mutex<()> = Mutex::new(());

fn hold_the_language() -> MutexGuard<'static, ()> {
    LANGUAGE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One text a frame painted.
#[derive(Debug, Clone)]
struct Painted {
    text: String,
    rect: Rect,
    clip: Rect,
    elided: bool,
    rows: usize,
}

/// What a window drawn on a `size` screen painted, after it settled: `frames` are the events of
/// each frame — empty ones settle it — and `draw` is the window.
fn paint(size: Vec2, frames: &[Vec<Event>], mut draw: impl FnMut(&mut egui::Ui)) -> Vec<Painted> {
    let ctx = egui::Context::default();
    ctx.set_fonts(typeface::definitions(None));
    // Popups fade in over `animation_time`; at zero a painted list is all there.
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let mut shapes: Vec<ClippedShape> = Vec::new();
    let settle = [Vec::new(), Vec::new()];
    for events in frames.iter().chain(&settle) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events: events.clone(),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| draw(ui));
        shapes = std::mem::take(&mut output.shapes);
        output.drop_without_applying_deltas();
    }
    shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) if !text.galley.is_empty() => Some(Painted {
                text: text.galley.text().to_owned(),
                // The lines' own box, not their ink: a Thai tone mark or an Arabic swash may
                // reach a point past the line it is set on, as it does in any text.
                rect: text.galley.rect.translate(text.pos.to_vec2()),
                clip: clipped.clip_rect,
                elided: text.galley.elided,
                rows: text.galley.rows.len(),
            }),
            _ => None,
        })
        .collect()
}

/// The frames of a click at `pos`: hover, press, release — egui hit-tests against the previous
/// frame's rectangles.
fn click(pos: Pos2) -> Vec<Vec<Event>> {
    let press = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    vec![
        vec![Event::PointerMoved(pos)],
        vec![Event::PointerMoved(pos), press(true)],
        vec![press(false)],
        // Away again, so that no hover state is painted over what is measured.
        vec![Event::PointerGone],
    ]
}

/// Room a line's box may be overrun by before it counts: egui sets text on the half-pixel grid.
const SLACK: f32 = 0.5;

/// What is wrong with what `window` painted on a `size` screen, a line each. `allowed` says
/// which cuts the design makes on purpose ([`designed_cut`]).
fn problems(
    window: &str,
    size: Vec2,
    painted: &[Painted],
    allowed: impl Fn(&Painted) -> bool,
) -> Vec<String> {
    let screen = Rect::from_min_size(Pos2::ZERO, size).expand(SLACK);
    let mut found = Vec::new();
    // Only what can be seen: a row scrolled out of its list is not on screen at all.
    let shown: Vec<&Painted> = painted
        .iter()
        .filter(|p| p.rect.intersects(p.clip) && p.clip.is_positive())
        .collect();
    for p in &shown {
        if p.elided && !allowed(p) {
            found.push(format!(
                "{window}: {:?} is cut to fit {:.1} points",
                p.text,
                p.rect.width()
            ));
        }
        // Sideways, any text: nothing scrolls sideways. Downwards, a wrapped one: a single line
        // half under a list's edge is a row scrolled out of sight, but a note's last lines cut
        // off by its own box are lines nobody can read.
        let sideways =
            p.rect.left() < p.clip.left() - SLACK || p.rect.right() > p.clip.right() + SLACK;
        let downwards = p.rows > 1 && p.rect.bottom() > p.clip.bottom() + SLACK;
        if (sideways || downwards) && !allowed(p) {
            found.push(format!(
                "{window}: {:?} runs past its box: {:?} in {:?}",
                p.text, p.rect, p.clip
            ));
        }
        if !screen.contains_rect(p.rect.intersect(p.clip)) {
            found.push(format!(
                "{window}: {:?} is outside the window: {:?}",
                p.text, p.rect
            ));
        }
    }
    // Two texts on top of each other in the same region — a list that opens over the window is a
    // region of its own, and covers what it opens over — by more than a sliver: the lines' boxes
    // include the leading above and below the letters, which may touch.
    for (i, a) in shown.iter().enumerate() {
        for b in shown[i + 1..].iter().filter(|b| b.clip == a.clip) {
            let overlap = a.rect.intersect(a.clip).intersect(b.rect.intersect(b.clip));
            if overlap.is_positive() && overlap.width() > 1.0 && overlap.height() > 3.0 {
                found.push(format!(
                    "{window}: {:?} and {:?} overlap by {:.1} × {:.1}",
                    a.text,
                    b.text,
                    overlap.width(),
                    overlap.height()
                ));
            }
        }
    }
    found
}

/// A text of Settings ▸ Browser that begins above its scroll area's edge and runs under it, because
/// the column scrolls. The pane draws every item whole, and
/// `every_language_fits_the_browser_pane_in_each_of_its_states` reads it scrolled to its end too.
/// Sideways it is held to the rule like any text.
fn scrolled_under(window: &str, painted: &Painted) -> bool {
    (window.contains("settings-browser")
        || window.contains("settings-appearance")
        || window.contains("settings-assistant"))
        && !painted.elided
        && painted.rect.left() >= painted.clip.left() - SLACK
        && painted.rect.right() <= painted.clip.right() + SLACK
        && painted.rect.top() < painted.clip.bottom()
        && painted.rect.bottom() > painted.clip.bottom()
}

/// The cuts the design makes on purpose.
///
/// - The Applications pane's "CrossFX's preset" in the narrow combo of a row: the languages
///   `FOLLOW_PRESET_ELIDED` lists are cut there, each held exactly by the pane's own test
///   (`dialogs::settings::tests::FOLLOW_PRESET_ELIDED`).
/// - "Select preset", the placeholder of a device row's 150-point preset combo
///   (`FxOutputPreference.cpp`): the original's combos cut a label too long for them
///   (`FxTheme.cpp:130`), and twenty-one languages are — the same twenty-one in Gilroy as in
///   Manrope, each a little shorter in Manrope.
/// - From «Like the original FxSound LLC» = Interface on, the Settings tabs the original has are
///   captioned on one line in the original's box and cut there, as in the original (#29).
/// - Polish "Duplicate presets not imported" over the import summary's second list: the
///   original's own table makes it too long even for JUCE's squeeze, and it is cut at seven
///   tenths as it is there (the summary's own test says so too).
fn designed_cut(window: &str, painted: &Painted) -> bool {
    use crossfx_ui::dialogs::presets::SKIPPED_LABEL;
    let follow = i18n::tr(settings::FOLLOW_PRESET);
    (window.contains("applications") && painted.text == follow)
        || (window.contains("settings") && painted.text == i18n::tr("Select preset"))
        || (window.starts_with("pl import") && painted.text == i18n::tr(SKIPPED_LABEL))
        || (window.contains("interface")
            && ["Audio", "General", "Help"]
                .into_iter()
                .any(|tab| painted.text == i18n::tr(tab)))
}

// ---------------------------------------------------------------------------------------------
// The windows, over a made-up state whose own names fit: a cut here is a label's
// ---------------------------------------------------------------------------------------------

fn device(id: u32, description: &str, direction: DeviceDirection) -> AudioDevice {
    AudioDevice {
        id,
        name: format!("fits.{id}"),
        description: description.to_owned(),
        is_default: id == 1,
        direction,
        form_factor: String::new(),
        is_virtual: false,
    }
}

fn main_state(view: ViewMode, direction: DeviceDirection, parity: WindowsParity) -> UiState {
    let presets = ["General", "Music", "Movies", "Gaming", "Mix"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| PresetEntry {
            name: name.to_owned(),
            factory: index < 4,
            modified: false,
        })
        .collect();
    UiState {
        view,
        direction,
        windows_parity: parity,
        presets,
        selected_preset: Some(1),
        devices: vec![
            device(1, "Speakers", DeviceDirection::Output),
            device(2, "Headset", DeviceDirection::Output),
            device(3, "USB Mic", DeviceDirection::Input),
        ],
        selected_output: Some(0),
        selected_input: Some(2),
        effects: [3.0, 5.0, 7.0, 4.0, 8.0],
        master_gain_db: -4.0,
        volume_leveling: 1.5,
        balance_db: 6.0,
        audio_active: true,
        output_active: true,
        input_active: true,
        gate_on: true,
        compressor_on: true,
        deesser_on: true,
        denoise_on: true,
        denoise_running: true,
        deesser_running: true,
        ..UiState::default()
    }
}

fn priority(id: &str, name: &str, preset: Option<usize>) -> DevicePriority {
    DevicePriority {
        id: id.to_owned(),
        name: name.to_owned(),
        preset,
        connected: true,
        present: true,
    }
}

fn settings_state(platform: Platform, tab: SettingsTab, parity: WindowsParity) -> SettingsState {
    let app = |name: &str, lanes: &[(DeviceDirection, Option<&str>)]| AppRow {
        app: AppKey {
            binary: name.to_lowercase(),
            name: name.to_owned(),
            flatpak: String::new(),
        },
        name: name.to_owned(),
        running: true,
        in_force: false,
        hidden_input_rule: false,
        lanes: lanes
            .iter()
            .map(|&(direction, preset)| AppLane {
                direction,
                preset: preset.map(str::to_owned),
            })
            .collect(),
    };
    let mut state = SettingsState {
        tab,
        platform,
        version: "1.0.0".to_owned(),
        presets: ["General", "Music", "Movies", "Gaming"]
            .map(str::to_owned)
            .to_vec(),
        input_presets: ["Voice", "Headset"].map(str::to_owned).to_vec(),
        apps: vec![
            app("Firefox", &[(DeviceDirection::Output, None)]),
            app(
                "Discord",
                &[
                    (DeviceDirection::Output, None),
                    (DeviceDirection::Input, Some("Headset")),
                ],
            ),
        ],
        devices: vec![
            priority("out.a", "Speakers", Some(1)),
            priority("out.b", "Headset", None),
        ],
        microphones: vec![priority("in.a", "USB Mic", Some(0))],
        has_microphone: true,
        ..SettingsState::new(Settings::default())
    };
    state.settings.windows_parity = parity;
    state.mcp_snippet =
        r#"{"mcpServers":{"crossfx":{"command":"C:\\Program Files\\CrossFX\\crossfx.exe","args":["--mcp"]}}}"#
            .to_owned();
    state
}

/// Every text of the main window in `view`, editing `direction`, with `open` clicked first.
fn main_window(state: &UiState, open: Option<Pos2>) -> Vec<Painted> {
    let palette = Palette::new(ThemeMode::Dark).windows(state.windows_parity.interface());
    let mut scratch = ViewScratch::new();
    let mut assets = AssetCache::new();
    let frames = open.map(click).unwrap_or_default();
    paint(views::window_size(state.view), &frames, |ui| {
        let _ = views::show(ui, state, &mut scratch, palette, &mut assets);
    })
}

/// Every text of the Settings window over `state`.
fn settings_window(state: &SettingsState) -> Vec<Painted> {
    let palette = Palette::new(ThemeMode::Dark)
        .windows(state.settings.windows_parity.offered_or_below().interface());
    let mut icons = NavIcons::new();
    let mut assets = AssetCache::new();
    paint(WINDOW_SIZE, &[], |ui| {
        let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
        let _ = SettingsDialog::new(state).show(ui, outer, palette, &mut assets, &mut icons);
    })
}

fn parity_name(parity: WindowsParity) -> &'static str {
    match parity {
        WindowsParity::Off => "off",
        WindowsParity::Interface => "interface",
        WindowsParity::Sound => "sound",
        WindowsParity::Full => "full",
    }
}

fn tab_name(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::Audio => "audio",
        SettingsTab::General => "general",
        SettingsTab::Help => "help",
        SettingsTab::Microphone => "microphone",
        SettingsTab::Applications => "applications",
        SettingsTab::Browser => "browser",
        SettingsTab::Appearance => "appearance",
        SettingsTab::Assistant => "assistant",
        SettingsTab::Experimental => "experimental",
    }
}

/// Run `audit` in every language, and fail with everything any of them found.
fn in_every_language(audit: impl Fn(&str) -> Vec<String>) {
    let _language = hold_the_language();
    let mut found = Vec::new();
    for language in &LANGUAGES {
        assert!(i18n::set_language(language.code), "{}", language.code);
        found.extend(audit(language.code));
    }
    i18n::set_language("en");
    assert!(
        found.is_empty(),
        "{} lines do not fit:\n  {}",
        found.len(),
        found.join("\n  ")
    );
}

// ---------------------------------------------------------------------------------------------
// The audit
// ---------------------------------------------------------------------------------------------

#[test]
fn every_language_fits_the_main_windows_and_their_open_lists() {
    in_every_language(|code| {
        let mut found = Vec::new();
        for parity in [WindowsParity::Off, WindowsParity::Interface] {
            for view in [ViewMode::Pro, ViewMode::Lite] {
                for direction in [DeviceDirection::Output, DeviceDirection::Input] {
                    let state = main_state(view, direction, parity);
                    let (preset_combo, device_combo) = match view {
                        ViewMode::Pro => (
                            layout::pro::preset_combo(),
                            layout::pro::device_combo(direction),
                        ),
                        ViewMode::Lite => {
                            (layout::lite::preset_combo(), layout::lite::output_combo())
                        }
                    };
                    for (open, what) in [
                        (None, "closed"),
                        (Some(preset_combo.center()), "presets open"),
                        (Some(device_combo.center()), "devices open"),
                    ] {
                        let window = format!(
                            "{code} {view:?} {direction:?} {} {what}",
                            parity_name(parity)
                        );
                        let size = views::window_size(view);
                        let painted = main_window(&state, open);
                        found.extend(problems(&window, size, &painted, |p| {
                            designed_cut(&window, p)
                        }));
                    }
                }
            }
        }
        found
    });
}

#[test]
fn every_language_fits_every_settings_pane_on_both_platforms() {
    in_every_language(|code| {
        let mut found = Vec::new();
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let system = if platform == Platform::LINUX {
                "linux"
            } else {
                "windows"
            };
            for parity in [
                WindowsParity::Off,
                WindowsParity::Interface,
                WindowsParity::Sound,
            ] {
                for tab in SettingsTab::ALL {
                    if !tab.offered_on(platform) {
                        continue;
                    }
                    let state = settings_state(platform, tab, parity);
                    let window = format!(
                        "{code} {system} settings-{} {}",
                        tab_name(tab),
                        parity_name(parity)
                    );
                    found.extend(problems(
                        &window,
                        WINDOW_SIZE,
                        &settings_window(&state),
                        |p| designed_cut(&window, p) || scrolled_under(&window, p),
                    ));
                }
            }
        }
        found
    });
}

/// Settings ▸ Browser over each thing it can have to say (item 3.10): never seen, silent for
/// days, connected with every warning at once and a message under the buttons, an older script
/// polling, a lost key, the ports busy, and the speed modes hidden.
fn browser_states(platform: Platform) -> Vec<(&'static str, SettingsState)> {
    let base = || settings_state(platform, SettingsTab::Browser, WindowsParity::Off);
    let with = |what, browser: BrowserSummary, edit: &dyn Fn(&mut SettingsState)| {
        let mut state = base();
        state.browser = browser;
        // The longer list, which the app gives while ScriptCat is official.
        state.browser.managers = i18n::tr("Tampermonkey, Violentmonkey or ScriptCat");
        edit(&mut state);
        (what, state)
    };
    let none = |_: &mut SettingsState| {};
    let connected = BrowserSummary {
        listening: true,
        frames: 3,
        playing: 2,
        duplicates: 1,
        unsupported_handlers: 1,
        stale_install_fetches: 2,
        scriptcat_unofficial: true,
        script: 1,
        oldest_script: Some(1),
        script_seen: 1,
        reverb_trouble: Some(SpeedReverbTrouble::OriginalFxSound),
        port_line: Some(i18n::tr_args(
            "Port %s is in use by another program. CrossFX is running on port %s.",
            &["27463", "21463"],
        )),
        ..BrowserSummary::default()
    };
    vec![
        with("never seen", BrowserSummary::default(), &none),
        with(
            "silent",
            BrowserSummary {
                listening: true,
                script: 1,
                script_seen: 1,
                last_seen_days: Some(12),
                ..BrowserSummary::default()
            },
            &|state| state.speed_pick = Some(SpeedMode::Speed),
        ),
        with("connected, every warning", connected.clone(), &|state| {
            state.settings.speed_mode = SpeedMode::SlowedReverb;
            state.speed_pick = Some(SpeedMode::SlowedReverb);
            state.browser_message = Some(i18n::tr("Link copied"));
        }),
        with(
            "an older script",
            BrowserSummary {
                script: 2,
                oldest_script: Some(1),
                ..connected.clone()
            },
            &none,
        ),
        with(
            "key lost",
            BrowserSummary {
                key_lost: true,
                script: 1,
                script_seen: 1,
                last_seen_days: Some(0),
                ..BrowserSummary::default()
            },
            &|state| state.browser_message = Some(i18n::tr("Could not open the link")),
        ),
        with(
            "ports busy",
            BrowserSummary {
                ports_busy: true,
                ..BrowserSummary::default()
            },
            &none,
        ),
        with(
            "APO cannot apply the reverb type",
            BrowserSummary {
                script: 1,
                script_seen: 1,
                reverb_trouble: Some(SpeedReverbTrouble::ApoCannotApplyReverb),
                ..BrowserSummary::default()
            },
            &|state| {
                state.settings.speed_mode = SpeedMode::SlowedReverb;
                state.speed_pick = Some(SpeedMode::SlowedReverb);
            },
        ),
        with("hidden", BrowserSummary::default(), &|state| {
            state.settings.speed_modes_off = true;
        }),
    ]
}

/// Every text of the Settings window over `state`, its scrolling column turned to its end.
fn settings_window_scrolled(state: &SettingsState) -> Vec<Painted> {
    let palette = Palette::new(ThemeMode::Dark);
    let mut icons = NavIcons::new();
    let mut assets = AssetCache::new();
    let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
    let pane = settings::pane_rect(crossfx_ui::dialogs::content_rect(outer));
    let over = settings::browser_body_rect(pane).center();
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -10_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::default(),
    };
    let mut frames = vec![
        vec![Event::PointerMoved(over)],
        vec![Event::PointerMoved(over), wheel],
    ];
    frames.extend(std::iter::repeat_with(Vec::new).take(30));
    // Away again: whatever came to stand under the pointer would say its tip over the window.
    frames.push(vec![Event::PointerGone]);
    paint(WINDOW_SIZE, &frames, |ui| {
        let _ = SettingsDialog::new(state).show(ui, outer, palette, &mut assets, &mut icons);
    })
}

#[test]
fn every_language_fits_the_browser_pane_in_each_of_its_states() {
    in_every_language(|code| {
        let mut found = Vec::new();
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let system = if platform == Platform::LINUX {
                "linux"
            } else {
                "windows"
            };
            for (what, state) in browser_states(platform) {
                for (scrolled, painted) in [
                    ("top", settings_window(&state)),
                    ("end", settings_window_scrolled(&state)),
                ] {
                    let window = format!("{code} {system} settings-browser {what} {scrolled}");
                    // Turned to its end, a text that begins above the column's top is one
                    // scrolled out of sight there.
                    found.extend(problems(&window, WINDOW_SIZE, &painted, |p| {
                        designed_cut(&window, p)
                            || scrolled_under(&window, p)
                            || (scrolled == "end"
                                && !p.elided
                                && p.rect.top() < p.clip.top()
                                && p.rect.left() >= p.clip.left() - SLACK
                                && p.rect.right() <= p.clip.right() + SLACK)
                    }));
                }
            }
        }
        found
    });
}

/// Settings ▸ Browser's additions of 1.3.0 with everything they can have to say, and what the user
/// has begun in them: an older script polling, the power off, a rule of every kind, the form with
/// each of its answers, a key box that records and one that refused.
fn browser_additions() -> Vec<(&'static str, SettingsState, Editing)> {
    let mut state = settings_state(Platform::WINDOWS, SettingsTab::Browser, WindowsParity::Off);
    state.browser = BrowserSummary {
        listening: true,
        frames: 1,
        script: ADDITIONS_SCRIPT_REV,
        oldest_script: Some(ADDITIONS_SCRIPT_REV - 1),
        script_seen: ADDITIONS_SCRIPT_REV - 1,
        ..BrowserSummary::default()
    };
    let settings = &mut state.settings;
    settings.power = false;
    settings.set_speed_wide_range(true);
    settings.speed_reverb_in_normal = true;
    settings.speed_reverb_in_speed = true;
    settings.page_tools.set_badge(true);
    for (site, mode, rate) in [
        ("youtube.com", SpeedMode::Original, None),
        ("music.youtube.com", SpeedMode::SlowedReverb, Some(0.7)),
        ("discord.com", SpeedMode::Speed, None),
        ("vimeo.com", SpeedMode::Slowed, None),
    ] {
        let site = normalise_site(site).expect("a site");
        let rule = SiteRule::new(&site, mode, rate);
        settings.speed_site_rules.add(rule).expect("added");
    }
    let strange = settings.speed_site_rules.get_mut(3).expect("the last");
    strange.mode = "a later version's".to_owned();
    let draft = |text: &str, mode, hundredths| {
        Some(SiteDraft {
            text: text.to_owned(),
            mode,
            hundredths,
            tried: true,
            focused: true,
        })
    };
    let recording = |action, refused| Some(Recording { action, refused });
    let shift_v = PageKey::parse("Shift+KeyV").expect("a key");
    let mut keys = state.clone();
    keys.settings.power = true;
    keys.settings.page_tools.use_suggested_keys();
    vec![
        (
            "no keys",
            state,
            Editing {
                draft: draft("not a site", SpeedMode::SlowedReverb, Some(90)),
                recording: recording(PageAction::Hold, None),
            },
        ),
        (
            "keys",
            keys.clone(),
            Editing {
                draft: draft("youtube.com", SpeedMode::Speed, None),
                recording: recording(
                    PageAction::Loop,
                    Some(KeyRefusal::Used(shift_v, PageAction::Hold)),
                ),
            },
        ),
        (
            "keys, refused",
            keys,
            Editing {
                draft: draft("zoom.us", SpeedMode::Original, None),
                recording: recording(PageAction::Faster, Some(KeyRefusal::Unusable)),
            },
        ),
    ]
}

/// Every language, all the way down the column: what stands in its middle is in sight neither at
/// its top nor at its end, where the test above looks.
#[test]
fn every_language_fits_the_browser_additions_all_the_way_down() {
    let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
    let pane = settings::pane_rect(crossfx_ui::dialogs::content_rect(outer));
    let body = settings::browser_body_rect(pane);
    in_every_language(|code| {
        let mut found = Vec::new();
        for (what, state, editing) in browser_additions() {
            let mut seen = Vec::new();
            for page in 0_u8..12 {
                let wheel = Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -f32::from(page) * (body.height() - 120.0)),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::default(),
                };
                // On the room beside the scroll bar, where no control is pointed at.
                let over = Pos2::new(body.left() + 1.0, body.center().y);
                let mut frames = vec![
                    vec![Event::PointerMoved(over)],
                    vec![Event::PointerMoved(over), wheel],
                ];
                frames.extend(std::iter::repeat_with(Vec::new).take(30));
                frames.push(vec![Event::PointerGone]);
                let palette = Palette::new(ThemeMode::Dark);
                let mut icons = NavIcons::new();
                let mut assets = AssetCache::new();
                let painted = paint(WINDOW_SIZE, &frames, |ui| {
                    // The recording box keeps listening only while it has the keyboard.
                    ui.ctx().memory_mut(|memory| {
                        let action = editing.recording.expect("one records").action;
                        let dialog = egui::Id::unique("fx_settings_dialog");
                        memory.request_focus(dialog.with(("page-key", action)));
                    });
                    editing.clone().store(ui.ctx());
                    let _ = SettingsDialog::new(&state).show(
                        ui,
                        outer,
                        palette,
                        &mut assets,
                        &mut icons,
                    );
                });
                let window = format!("{code} settings-browser additions {what} page {page}");
                found.extend(problems(&window, WINDOW_SIZE, &painted, |p| {
                    designed_cut(&window, p)
                        || scrolled_under(&window, p)
                        || (!p.elided
                            && p.rect.top() < p.clip.top()
                            && p.rect.left() >= p.clip.left() - SLACK
                            && p.rect.right() <= p.clip.right() + SLACK)
                }));
                seen.extend(painted.into_iter().map(|p| p.text));
            }
            // Down to the last of them, so that nothing was passed over.
            for text in [
                browser_extras::WIDE_RANGE,
                browser_extras::ADD,
                browser_extras::PRESS_A_KEY,
                browser_extras::HOLD_SPEED,
                browser_extras::PAGE_BADGE,
                settings::REMOVE_SCRIPT,
            ] {
                if !seen.contains(&i18n::tr(text)) {
                    found.push(format!("{code} {what}: {text:?} never came into sight"));
                }
            }
        }
        found
    });
}

/// Settings ▸ Appearance over each thing it can show: the full pane with the default theme and
/// its Dark/Light pills, a custom theme, Christmas moving without sound, and the one-line parity
/// pane at Interface and Interface and sound.
fn appearance_states(platform: Platform) -> Vec<(&'static str, SettingsState)> {
    let base = || settings_state(platform, SettingsTab::Appearance, WindowsParity::Off);
    vec![
        ("default", base()),
        ("nord", {
            let mut state = base();
            state.settings.theme_preset = crossfx_core::ThemePreset::Nord;
            state
        }),
        ("christmas-without-sound", {
            let mut state = base();
            state.settings.theme_preset = crossfx_core::ThemePreset::Christmas;
            state.settings.rainbow_wordmark = true;
            state.settings.animate_without_sound = true;
            state
        }),
        (
            "interface",
            settings_state(platform, SettingsTab::Appearance, WindowsParity::Interface),
        ),
        (
            "sound",
            settings_state(platform, SettingsTab::Appearance, WindowsParity::Sound),
        ),
    ]
}

#[test]
fn every_language_fits_the_appearance_pane_in_each_of_its_states() {
    in_every_language(|code| {
        let mut found = Vec::new();
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let system = if platform == Platform::LINUX {
                "linux"
            } else {
                "windows"
            };
            for (what, state) in appearance_states(platform) {
                for (scrolled, painted) in [
                    ("top", settings_window(&state)),
                    ("end", settings_window_scrolled(&state)),
                ] {
                    let window = format!("{code} {system} settings-appearance {what} {scrolled}");
                    found.extend(problems(&window, WINDOW_SIZE, &painted, |p| {
                        designed_cut(&window, p)
                            || scrolled_under(&window, p)
                            || (scrolled == "end"
                                && !p.elided
                                && p.rect.top() < p.clip.top()
                                && p.rect.left() >= p.clip.left() - SLACK
                                && p.rect.right() <= p.clip.right() + SLACK)
                    }));
                }
            }
        }
        found
    });
}

/// One thing the General pane can have to say under "Interface font".
struct FontCase {
    what: &'static str,
    font: InterfaceFont,
    pane: FontPane,
    parity: WindowsParity,
}

#[test]
fn every_language_fits_what_the_general_pane_says_about_gilroy() {
    // Gilroy chosen and none found: the explanation, the two buttons and the note, the pane
    // scrolling under them. And the other things the lines under the option can say.
    let pane = |gilroy, lacks_letters, message| FontPane {
        gilroy,
        lacks_letters,
        message,
    };
    let cases = [
        FontCase {
            what: "missing",
            font: InterfaceFont::Gilroy,
            pane: pane(GilroyFound::None, false, None),
            parity: WindowsParity::Off,
        },
        FontCase {
            what: "incomplete, a file left out",
            font: InterfaceFont::Gilroy,
            pane: pane(
                GilroyFound::Incomplete,
                false,
                Some(FontMessage::LeftOut(vec!["Gilroy-Light.ttf".to_owned()])),
            ),
            parity: WindowsParity::Off,
        },
        FontCase {
            what: "found",
            font: InterfaceFont::Gilroy,
            pane: pane(GilroyFound::Whole, false, None),
            parity: WindowsParity::Off,
        },
        FontCase {
            what: "found without the letters",
            font: InterfaceFont::Gilroy,
            pane: pane(GilroyFound::Whole, true, Some(FontMessage::NotCopied)),
            parity: WindowsParity::Off,
        },
        FontCase {
            what: "manrope, original look",
            font: InterfaceFont::Manrope,
            pane: pane(GilroyFound::Whole, false, Some(FontMessage::NoBrowser)),
            parity: WindowsParity::Interface,
        },
    ];
    in_every_language(|code| {
        let mut found = Vec::new();
        for platform in [Platform::LINUX, Platform::WINDOWS] {
            let system = if platform == Platform::LINUX {
                "linux"
            } else {
                "windows"
            };
            for case in &cases {
                let mut state = settings_state(platform, SettingsTab::General, case.parity);
                state.settings.interface_font = case.font;
                state.font = case.pane.clone();
                let window = format!(
                    "{code} {system} settings-general {} {}",
                    case.what,
                    parity_name(case.parity)
                );
                found.extend(problems(
                    &window,
                    WINDOW_SIZE,
                    &settings_window(&state),
                    |p| designed_cut(&window, p),
                ));
            }
        }
        found
    });
}

#[test]
fn every_language_fits_the_preset_windows_the_calibration_and_the_message_boxes() {
    use crossfx_ui::dialogs::calibration::{
        CalibrationDialog, CalibrationPhase, CalibrationResultView, CalibrationView,
    };
    use crossfx_ui::dialogs::message::{self, ConfirmStyle, MessageBox};
    use crossfx_ui::dialogs::presets::{
        ExportDialog, ExportState, ImportDialog, ImportState, ImportSummary, export,
    };
    let palette = Palette::new(ThemeMode::Dark);
    // One window drawn into `size`, with what it painted audited as `window`.
    let audit =
        |window: String, size: Vec2, draw: &mut dyn FnMut(&mut egui::Ui, Rect, &mut AssetCache)| {
            let mut assets = AssetCache::new();
            let outer = Rect::from_min_size(Pos2::ZERO, size);
            let painted = paint(size, &[], |ui| draw(ui, outer, &mut assets));
            problems(&window, size, &painted, |p| designed_cut(&window, p))
        };
    in_every_language(|code| {
        let mut found = Vec::new();
        for import in [
            ImportState::default(),
            ImportState {
                folder: Some("/home/me/Presets".into()),
                ..ImportState::default()
            },
            ImportState {
                summary: Some(ImportSummary {
                    imported: vec!["Club".to_owned(), "Lounge".to_owned()],
                    skipped: vec!["Music".to_owned()],
                }),
                ..ImportState::default()
            },
        ] {
            let dialog = ImportDialog::new(&import);
            let size = dialog.window_size();
            found.extend(audit(
                format!("{code} import"),
                size,
                &mut |ui, outer, assets| {
                    let _ = ImportDialog::new(&import).show(ui, outer, palette, assets, "fits");
                },
            ));
        }
        for offered in [false, true] {
            let state = ExportState {
                presets: ["Club", "Lounge", "Music"].map(str::to_owned).to_vec(),
                selected: [0].into_iter().collect(),
                end_bands_offered: offered,
                ..ExportState::default()
            };
            found.extend(audit(
                format!("{code} export"),
                export::WINDOW_SIZE,
                &mut |ui, outer, assets| {
                    let _ = ExportDialog::new(&state).show(ui, outer, palette, assets, "fits");
                },
            ));
        }
        let phases = CalibrationPhase::ALL.map(|phase| (phase, false));
        for (phase, played) in phases.into_iter().chain([(CalibrationPhase::Result, true)]) {
            let view = CalibrationView {
                phase,
                seconds_left: 3.0,
                phase_fraction: 0.4,
                level_db: -30.0,
                device: "USB Mic".to_owned(),
                failure: i18n::tr("No speech was heard. Speak closer to the microphone."),
                advice: i18n::tr(if played {
                    "Sound was playing on the computer during the measurement. Pause it and \n                     measure again."
                } else if phase == CalibrationPhase::Failed {
                    "If you did speak, raise the microphone's level in the sound settings and try \
                     again."
                } else {
                    "Loud speech is distorted. Turn down the gain on the microphone or its level \
                     in the sound settings, then measure again."
                }),
                device_settings: !played,
                can_measure: true,
                result: (phase == CalibrationPhase::Result).then(|| CalibrationResultView {
                    floor_db: -62.0,
                    speech_rms_db: -24.0,
                    speech_peak_db: -6.0,
                    clipped_percent: 0.0,
                    preset: "Voice".to_owned(),
                    lines: vec![
                        i18n::tr_args("High-pass %s", &["80 Hz"]),
                        i18n::tr_args("Gate %s", &["−54 dB"]),
                        i18n::tr_args("Compressor %s, ratio %s", &["−20 dB", "3:1"]),
                        i18n::tr_args("Makeup gain %s", &["4 dB"]),
                        i18n::tr_args("Ceiling %s", &["−1 dB"]),
                        i18n::tr_args(
                            "Noise suppression: %s (set in Settings)",
                            &[&i18n::tr("Medium")],
                        ),
                    ],
                }),
            };
            found.extend(audit(
                format!("{code} calibration {phase:?}"),
                view.window_size(),
                &mut |ui, outer, assets| {
                    let _ = CalibrationDialog::new(&view).show(ui, outer, palette, assets, "fits");
                },
            ));
        }
        let question = i18n::tr_args("Move the preset %s to the trash?", &["Lounge"]);
        let notice = i18n::tr("Preset files not found in the selected folder.");
        for (text, style) in [(question, ConfirmStyle::YesNo), (notice, ConfirmStyle::Ok)] {
            found.extend(audit(
                format!("{code} message"),
                message::WINDOW_SIZE,
                &mut |ui, outer, assets| {
                    let _ = MessageBox::new(&text)
                        .style(style)
                        .show(ui, outer, palette, assets, "fits");
                },
            ));
        }
        found
    });
}

#[test]
fn the_audit_sees_a_cut_a_clipped_note_an_overlap_and_text_off_the_window() {
    // An audit that had gone blind would pass, which is the one way it must not fail.
    let size = Vec2::new(100.0, 100.0);
    let line = |text: &str, rect: Rect, clip: Rect, elided: bool, rows: usize| Painted {
        text: text.to_owned(),
        rect,
        clip,
        elided,
        rows,
    };
    let screen = Rect::from_min_size(Pos2::ZERO, size);
    let box_ = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), Vec2::new(w, h));
    let none = |_: &Painted| false;
    // Each alone, then each found.
    assert!(
        problems(
            "w",
            size,
            &[line("ok", box_(0.0, 0.0, 20.0, 10.0), screen, false, 1)],
            none
        )
        .is_empty()
    );
    let cut = problems(
        "w",
        size,
        &[line(
            "Lautstärke",
            box_(0.0, 0.0, 20.0, 10.0),
            screen,
            true,
            1,
        )],
        none,
    );
    assert!(cut.len() == 1 && cut[0].contains("cut"), "{cut:?}");
    let clipped = problems(
        "w",
        size,
        &[line(
            "two lines",
            box_(0.0, 0.0, 20.0, 30.0),
            box_(0.0, 0.0, 20.0, 15.0),
            false,
            2,
        )],
        none,
    );
    assert!(
        clipped.len() == 1 && clipped[0].contains("runs past"),
        "{clipped:?}"
    );
    let over = problems(
        "w",
        size,
        &[
            line("left", box_(0.0, 0.0, 30.0, 10.0), screen, false, 1),
            line("right", box_(20.0, 0.0, 30.0, 10.0), screen, false, 1),
        ],
        none,
    );
    assert!(over.len() == 1 && over[0].contains("overlap"), "{over:?}");
    let outside = problems(
        "w",
        size,
        &[line(
            "far",
            box_(90.0, 0.0, 30.0, 10.0),
            Rect::EVERYTHING,
            false,
            1,
        )],
        none,
    );
    assert!(
        outside.len() == 1 && outside[0].contains("outside"),
        "{outside:?}"
    );
    // And a designed cut is let through.
    assert!(
        problems(
            "w",
            size,
            &[line("x", box_(0.0, 0.0, 20.0, 10.0), screen, true, 1)],
            |_| true
        )
        .is_empty()
    );
}

// ---------------------------------------------------------------------------------------------
// The sound mode's selector (item 3.5; the selector design §7.1 and §7.0, the driver design
// §4.1: the shared worst case of K24)
// ---------------------------------------------------------------------------------------------

/// Run `measure` with a context that has the interface's fonts, inside a frame.
fn with_fonts<R>(measure: impl FnOnce(&egui::Context) -> R) -> R {
    let ctx = egui::Context::default();
    ctx.set_fonts(typeface::definitions(None));
    let mut measure = Some(measure);
    let mut result = None;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0))),
        ..Default::default()
    };
    let output = ctx.run_ui(input, |ui| {
        if let Some(measure) = measure.take() {
            result = Some(measure(ui.ctx()));
        }
    });
    output.drop_without_applying_deltas();
    result.expect("the frame ran")
}

/// The width of `text` on one line in `font`.
fn line_width(ctx: &egui::Context, text: &str, font: egui::FontId) -> f32 {
    ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
            .size()
            .x
    })
}

/// The facts of a sound mode's resolution: the driver CrossFX installed (a devnode and the helper's
/// failed outcome), another program's driver, and whether a cable is there.
fn mode_facts(
    crossfx: Option<DriverState>,
    install_failed: Option<u32>,
    other: Option<DriverState>,
    cable: bool,
) -> ModeFacts {
    ModeFacts {
        crossfx_driver: CrossfxDriverFacts {
            devnode: crossfx,
            edition: Edition::Setup,
            bundled: true,
            install_failed,
            ..CrossfxDriverFacts::default()
        },
        other_driver: other,
        cable,
        ..ModeFacts::default()
    }
}

/// The facts of a PC where CrossFX's driver is not there, in `edition`: the installer carried the
/// driver or not (`bundled`), CrossFX's record had it or not (`recorded`), and a cable is there or
/// not. What the driver design's entry 3 says with an action button beside "Details…".
fn driver_absent(edition: Edition, bundled: bool, recorded: bool, cable: bool) -> ModeFacts {
    ModeFacts {
        crossfx_driver: CrossfxDriverFacts {
            edition,
            bundled,
            recorded,
            ..CrossfxDriverFacts::default()
        },
        cable,
        ..ModeFacts::default()
    }
}

/// Windows' Experimental pane with the selector in the state `chosen`, resolved on `facts`.
fn mode_state(chosen: AudioMode, facts: Option<ModeFacts>, halt: Option<Halt>) -> SettingsState {
    let mut state = settings_state(
        Platform::WINDOWS,
        SettingsTab::Experimental,
        WindowsParity::Off,
    );
    state.modes = ModesPane {
        resolution: facts.map(|facts| resolve(&chosen, &facts)),
        halt,
        ..ModesPane::default()
    };
    state.settings.audio_mode = chosen;
    state
}

/// The APO's shipped facts with `registered`, `restart_pending` and `load_failed`, as given.
fn apo_facts(registered: bool, restart_pending: bool, load_failed: bool) -> ApoFacts {
    ApoFacts {
        shipped: true,
        windows_11: true,
        installed: true,
        eligible_endpoints: 1,
        registered,
        registration_present: registered,
        restart_pending,
        load_failed,
        default_on: true,
        ..ApoFacts::default()
    }
}

/// What the selector can say: nothing known yet, each of the things the status line can be, the
/// longest reasons (a three-digit code in two labels) and a choice that cannot run.
fn mode_states() -> Vec<(&'static str, SettingsState)> {
    let runs = Some(mode_facts(Some(DriverState::Working), None, None, true));
    let waiting = Some(mode_facts(None, None, Some(DriverState::Working), true));
    vec![
        ("no engine yet", mode_state(AudioMode::Auto, None, None)),
        (
            "the driver, automatically",
            mode_state(AudioMode::Auto, runs, None),
        ),
        (
            "the cable, chosen",
            mode_state(
                AudioMode::Cable,
                Some(mode_facts(None, None, None, true)),
                None,
            ),
        ),
        (
            "nothing runs, the APO chosen",
            mode_state(
                AudioMode::Apo,
                Some(mode_facts(None, None, None, false)),
                None,
            ),
        ),
        (
            "the longest reasons",
            mode_state(
                AudioMode::Auto,
                Some(mode_facts(
                    Some(DriverState::DisabledDevice),
                    Some(999),
                    Some(DriverState::Problem(999)),
                    false,
                )),
                None,
            ),
        ),
        (
            "waiting for the original",
            mode_state(AudioMode::Auto, waiting, Some(Halt::WaitingForTheOriginal)),
        ),
        (
            "exclusive use",
            mode_state(AudioMode::Auto, waiting, Some(Halt::ExclusiveUse)),
        ),
        (
            "another user's CrossFX",
            mode_state(AudioMode::Auto, waiting, Some(Halt::OtherSession)),
        ),
        // K24's worst case (the driver design §4.1): entry 3 is the entry shown, with its seven
        // short values, a reason on the status line and "Details…" beside the longest action
        // button — "Download CrossFX setup…" in the setup edition and the `.zip`, "CrossFX
        // releases…" in the `.msi` edition. Looked at by choosing it with nothing to run, and, in
        // the whole-window audit below, by the pointer on its row.
        (
            "entry 3 chosen, not installed, setup",
            mode_state(
                AudioMode::FxsoundCrossfx,
                Some(driver_absent(Edition::Setup, true, false, false)),
                None,
            ),
        ),
        (
            "entry 3 removed, msi",
            mode_state(
                AudioMode::Auto,
                Some(driver_absent(Edition::Msi, true, true, true)),
                None,
            ),
        ),
        (
            "entry 3 in the zip, nothing runs",
            mode_state(
                AudioMode::FxsoundCrossfx,
                Some(driver_absent(Edition::Zip, false, false, false)),
                None,
            ),
        ),
        (
            "entry 3 chosen, the original installed",
            mode_state(
                AudioMode::FxsoundCrossfx,
                Some(ModeFacts {
                    crossfx_driver: CrossfxDriverFacts {
                        original_installed: true,
                        ..driver_absent(Edition::Setup, true, false, true).crossfx_driver
                    },
                    other_driver: Some(DriverState::Working),
                    ..driver_absent(Edition::Setup, true, false, true)
                }),
                None,
            ),
        ),
        // Entry 3's driver actions (1.2.0): "Install driver" when the local helper and package
        // can install it, and the secondary "Remove driver" while CrossFX's device is there.
        ("entry 3 install driver locally", {
            let mut state = mode_state(
                AudioMode::FxsoundCrossfx,
                Some(driver_absent(Edition::Setup, true, false, false)),
                None,
            );
            state.modes.driver_install_available = true;
            state
        }),
        ("entry 3 remove driver", {
            let mut state = mode_state(
                AudioMode::Auto,
                Some(mode_facts(Some(DriverState::Working), None, None, true)),
                None,
            );
            state.modes.driver_remove_available = true;
            state
        }),
        // Entry 1's 1.2.0 states (rev 4 R4-D42): "Set up…", "Restore", "Start now…" disabled
        // while the original FxSound runs, and the secondary "Remove APO…".
        (
            "APO not set up",
            mode_state(
                AudioMode::Auto,
                Some(ModeFacts {
                    apo: apo_facts(false, false, false),
                    cable: true,
                    ..ModeFacts::default()
                }),
                None,
            ),
        ),
        (
            "APO usable with remove",
            mode_state(
                AudioMode::Auto,
                Some(ModeFacts {
                    apo: apo_facts(true, false, false),
                    cable: true,
                    ..ModeFacts::default()
                }),
                None,
            ),
        ),
        (
            "APO not loaded",
            mode_state(
                AudioMode::Auto,
                Some(ModeFacts {
                    apo: apo_facts(true, false, true),
                    cable: true,
                    ..ModeFacts::default()
                }),
                None,
            ),
        ),
        ("APO restart pending, original running", {
            let mut state = mode_state(
                AudioMode::Auto,
                Some(ModeFacts {
                    apo: apo_facts(true, true, false),
                    cable: true,
                    ..ModeFacts::default()
                }),
                None,
            );
            state.modes.original_running = true;
            state
        }),
        (
            "APO enhancements off with remove",
            mode_state(
                AudioMode::Auto,
                Some(ModeFacts {
                    apo: ApoFacts {
                        enhancements_off: true,
                        ..apo_facts(true, false, false)
                    },
                    cable: true,
                    ..ModeFacts::default()
                }),
                None,
            ),
        ),
        (
            "APO effect pack with remove",
            mode_state(
                AudioMode::Auto,
                Some(ModeFacts {
                    apo: ApoFacts {
                        effect_pack: true,
                        ..apo_facts(true, false, false)
                    },
                    cable: true,
                    ..ModeFacts::default()
                }),
                None,
            ),
        ),
    ]
}

/// Every text of the Settings window over `state`, with the pointer resting on `pointer`.
fn settings_window_pointing(state: &SettingsState, pointer: Pos2) -> Vec<Painted> {
    let palette = Palette::new(ThemeMode::Dark);
    let mut icons = NavIcons::new();
    let mut assets = AssetCache::new();
    let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
    paint(WINDOW_SIZE, &[vec![Event::PointerMoved(pointer)]], |ui| {
        let _ = SettingsDialog::new(state).show(ui, outer, palette, &mut assets, &mut icons);
    })
}

/// The Experimental pane of the Settings window, in the window's own coordinates.
fn experimental_pane_rect() -> Rect {
    settings::pane_rect(crossfx_ui::dialogs::content_rect(Rect::from_min_size(
        Pos2::ZERO,
        WINDOW_SIZE,
    )))
}

#[test]
fn every_language_fits_the_sound_mode_selector_in_each_of_its_states() {
    let rects = mode_pane::rects(experimental_pane_rect());
    in_every_language(|code| {
        let mut found = Vec::new();
        for (what, state) in mode_states() {
            let window = format!("{code} windows settings-experimental {what}");
            found.extend(problems(
                &window,
                WINDOW_SIZE,
                &settings_window(&state),
                |p| designed_cut(&window, p),
            ));
            // The pointer on each row: its reason on the status line, its panel under it.
            if [
                "the driver, automatically",
                "nothing runs, the APO chosen",
                "the longest reasons",
                "entry 3 chosen, not installed, setup",
                "entry 3 removed, msi",
                "entry 3 in the zip, nothing runs",
                "entry 3 chosen, the original installed",
                "entry 3 install driver locally",
                "entry 3 remove driver",
                "APO not set up",
                "APO usable with remove",
                "APO not loaded",
                "APO restart pending, original running",
                "APO enhancements off with remove",
                "APO effect pack with remove",
            ]
            .contains(&what)
            {
                for (index, row) in rects.rows.iter().enumerate() {
                    let window = format!("{window} pointing at row {}", index + 1);
                    found.extend(problems(
                        &window,
                        WINDOW_SIZE,
                        &settings_window_pointing(&state, row.center()),
                        |p| designed_cut(&window, p),
                    ));
                }
            }
        }
        found
    });
}

#[test]
fn every_language_fits_every_string_of_the_selector_at_its_own_size() {
    // The design's rule (§7.1): every value, every reason and status string, every row label and
    // every button is one line at its own size, in every language — a translation that would need
    // the squeeze is shortened. The pane squeezes a line that does not fit as a safety net, so the
    // whole-window audit above cannot see it: this reads the widths themselves.
    use crossfx_ui::dialogs::{normal_font, small_font};
    use crossfx_ui::state::NoticeLink;
    let rects = mode_pane::rects(experimental_pane_rect());
    in_every_language(|code| {
        let mut found = Vec::new();
        with_fonts(|ctx| {
            let mut check = |what: &str, text: &str, font: &egui::FontId, room: f32| {
                let width = line_width(ctx, text, font.clone());
                if width > room + SLACK {
                    found.push(format!(
                        "{code}: {what} {text:?} is {width:.1} points, its room {room:.1}"
                    ));
                }
            };
            let (small, normal) = (small_font(), normal_font());
            check(
                "the output tab",
                &i18n::tr(modes::AUDIO_OUTPUT_HEADING),
                &normal,
                rects.output_tab.width(),
            );
            check(
                "the input tab",
                &i18n::tr(modes::AUDIO_INPUT_HEADING),
                &normal,
                rects.input_tab.width(),
            );
            check(
                "the link",
                &i18n::tr(modes::CHOOSE_AUTOMATICALLY),
                &small,
                rects.auto.width(),
            );
            // The five status strings, and every reason's label with the longest code.
            for text in [
                i18n::tr(modes::IN_USE),
                i18n::tr(modes::CHOSEN_AUTOMATICALLY),
                Halt::ExclusiveUse.label(),
                Halt::OtherSession.label(),
                Halt::WaitingForTheOriginal.label(),
            ] {
                check("the status line", &text, &small, rects.status.width());
            }
            for reason in Reason::ALL {
                let reason = match reason {
                    Reason::InstallFailed(_) => Reason::InstallFailed(999),
                    Reason::ProblemCode(_) => Reason::ProblemCode(999),
                    other => other,
                };
                check(
                    "a reason's label",
                    &modes::reason_label(reason),
                    &small,
                    rects.status.width(),
                );
            }
            for (entry, row) in Entry::ALL.into_iter().zip(rects.rows) {
                check(
                    "a row's label",
                    &modes::entry_label(entry),
                    &normal,
                    mode_pane::row_label_rect(row).width(),
                );
            }
            // The captions fit the column, which is as wide as the longest of them — and the
            // longest is no wider than the column may be.
            let column = mode_pane::caption_column(ctx);
            for line in Line::ALL {
                check("a caption", &line.caption(), &small, column);
            }
            // Each entry's seven values beside that column.
            for entry in Entry::ALL {
                for (line, rect) in Line::ALL.into_iter().zip(rects.details) {
                    // With no cable for the microphone, and with the two either mode can need.
                    for cables in [0, 2] {
                        check(
                            &format!("a value of {entry} {line:?}"),
                            &modes::value(entry, line, cables),
                            &small,
                            mode_pane::value_rect(rect, column).width(),
                        );
                    }
                }
            }
            // "Details…" beside the longest action button, and entry 1's Remove APO button too.
            let details = line_width(ctx, &i18n::tr(modes::DETAILS), normal.clone());
            let pad = mode_pane::geometry::BUTTON_PAD;
            let gap = mode_pane::geometry::BUTTON_GAP;
            for link in [
                NoticeLink::VbCable,
                NoticeLink::CrossfxSetup,
                NoticeLink::CrossfxReleases,
                NoticeLink::InstallDriver,
            ] {
                let action = line_width(ctx, &link.label(), normal.clone());
                let needed = details + action + 2.0 * pad + gap;
                if needed > rects.buttons.width() + SLACK {
                    found.push(format!(
                        "{code}: \"Details…\" and {:?} need {needed:.1} points, the row {:.1}",
                        link.label(),
                        rects.buttons.width()
                    ));
                }
            }
            let remove = line_width(ctx, &i18n::tr(modes::APO_REMOVE), normal.clone());
            if details + remove + pad + gap > rects.buttons.width() + SLACK {
                found.push(format!(
                    "{code}: \"Details…\" and Remove APO need too much room"
                ));
            }
            // Entry 3's buttons: "Install driver" beside "Details…", and "Remove driver" on the
            // right (one at a time: entry 3 has no primary action beside its remove button).
            for label in [
                i18n::tr(crossfx_ui::state::INSTALL_DRIVER_BUTTON),
                i18n::tr(modes::REMOVE_DRIVER_BUTTON),
            ] {
                let width = line_width(ctx, &label, normal.clone());
                if details + width + pad + gap > rects.buttons.width() + SLACK {
                    found.push(format!(
                        "{code}: \"Details…\" and {label:?} need too much room"
                    ));
                }
            }
            for label in [
                i18n::tr(modes::APO_SET_UP),
                i18n::tr(modes::APO_RESTORE),
                i18n::tr(modes::APO_START_NOW),
            ] {
                let action = line_width(ctx, &label, normal.clone());
                if details + action + remove + pad + gap > rects.buttons.width() + SLACK {
                    found.push(format!(
                        "{code}: \"Details…\", {label:?} and Remove APO do not fit the row"
                    ));
                }
            }
        });
        found
    });
}

#[test]
fn every_language_fits_every_string_of_the_audio_input_tab_at_its_own_size() {
    use crossfx_core::apo::MicApo as ApoKind;
    use crossfx_core::audio_mode::{
        InputEntry, InputFacts, InputReason, SelectedMicrophone, resolve_input,
    };
    use crossfx_ui::dialogs::{normal_font, small_font};
    use crossfx_ui::modes::InputLine;
    use crossfx_ui::state::NoticeLink;
    let rects = mode_pane::rects(experimental_pane_rect());
    in_every_language(|code| {
        let mut found = Vec::new();
        with_fonts(|ctx| {
            let mut check = |what: &str, text: &str, font: &egui::FontId, room: f32| {
                let width = line_width(ctx, text, font.clone());
                if width > room + SLACK {
                    found.push(format!(
                        "{code}: {what} {text:?} is {width:.1} points, its room {room:.1}"
                    ));
                }
            };
            let (small, normal) = (small_font(), normal_font());
            for (entry, row) in InputEntry::ALL.into_iter().zip(rects.input_rows) {
                check(
                    "an input row label",
                    &modes::input_entry_label(entry),
                    &normal,
                    mode_pane::row_label_rect(row).width(),
                );
            }
            for reason in InputReason::ALL {
                check(
                    "an input reason label",
                    &modes::input_reason_label(reason),
                    &small,
                    rects.status.width(),
                );
            }
            let column = mode_pane::caption_column(ctx);
            for line in InputLine::ALL {
                check("an input caption", &line.caption(), &small, column);
                for entry in InputEntry::ALL {
                    check(
                        &format!("an input value of {entry} {line:?}"),
                        &modes::input_value(entry, line),
                        &small,
                        mode_pane::value_rect(rects.details[0], column).width(),
                    );
                }
            }
            let details = line_width(ctx, &i18n::tr(modes::DETAILS), normal.clone());
            let pad = mode_pane::geometry::BUTTON_PAD;
            let gap = mode_pane::geometry::BUTTON_GAP;
            let link = NoticeLink::VbCable;
            let action = line_width(ctx, &link.label(), normal.clone());
            if details + action + 2.0 * pad + gap > rects.buttons.width() + SLACK {
                found.push(format!(
                    "{code}: input Details and VB-CABLE need too much room"
                ));
            }
            for label in [
                i18n::tr(modes::APO_SET_UP),
                i18n::tr(modes::APO_RESTORE),
                i18n::tr(modes::APO_START_NOW),
            ] {
                let action = line_width(ctx, &label, normal.clone());
                let remove = line_width(ctx, &i18n::tr(modes::APO_REMOVE), normal.clone());
                if details + action + remove + pad + gap > rects.buttons.width() + SLACK {
                    found.push(format!(
                        "{code}: input Details, {label:?} and Remove APO do not fit the row"
                    ));
                }
            }
        });
        // The painted input tab in its states: nothing cut, overlapped or off the window.
        let base = || {
            let mut state = settings_state(
                Platform::WINDOWS,
                SettingsTab::Experimental,
                WindowsParity::Off,
            );
            state.experimental_audio_tab = crossfx_ui::dialogs::settings::AudioTab::Input;
            state
        };
        let facts = InputFacts {
            windows_11: true,
            installed: true,
            mic_apo: ApoKind::Default,
            input_enabled: true,
            selected: SelectedMicrophone::Eligible { registered: true },
            output_apo: true,
            ..InputFacts::default()
        };
        let cases: [(&str, crossfx_core::AudioInputMode, InputFacts); 5] = [
            ("apo", crossfx_core::AudioInputMode::Auto, facts),
            (
                "not set up",
                crossfx_core::AudioInputMode::Apo,
                InputFacts {
                    selected: SelectedMicrophone::Eligible { registered: false },
                    ..facts
                },
            ),
            (
                "cable missing",
                crossfx_core::AudioInputMode::Cable,
                InputFacts {
                    output_apo: true,
                    ..facts
                },
            ),
            (
                "input off",
                crossfx_core::AudioInputMode::Apo,
                InputFacts {
                    input_enabled: false,
                    selected: SelectedMicrophone::Eligible { registered: false },
                    ..facts
                },
            ),
            (
                "capture registered",
                crossfx_core::AudioInputMode::Auto,
                InputFacts {
                    capture_registered: true,
                    ..facts
                },
            ),
        ];
        // The word on the selected microphone, for everything that can stand in the way.
        for obstacle in microphone_obstacles() {
            for others in [true, false] {
                let mut state = base();
                state.cable_missing = true;
                state.settings.audio_input_mode = crossfx_core::AudioInputMode::Apo;
                state.settings.input_enabled = true;
                state.modes = unfit_microphone(obstacle.clone(), others);
                let window = format!("{code} audio-input {obstacle:?} {others}");
                found.extend(problems(
                    &window,
                    WINDOW_SIZE,
                    &settings_window(&state),
                    |p| designed_cut(&window, p),
                ));
            }
        }
        for (what, mode, input_facts) in cases {
            let mut state = base();
            state.settings.audio_input_mode = mode.clone();
            state.settings.input_enabled = input_facts.input_enabled;
            state.modes.input = Some(resolve_input(&mode, &input_facts));
            let window = format!("{code} windows settings-experimental audio-input {what}");
            found.extend(problems(
                &window,
                WINDOW_SIZE,
                &settings_window(&state),
                |p| designed_cut(&window, p),
            ));
        }
        found
    });
}

/// The Details dialog of `entry` over `state`, painted in the language in force: what Settings
/// painted under the dialog is covered by its opaque window, so only what follows the dialog's
/// title is seen. The dialog scrolls: what runs under its bottom edge is a paragraph further down.
fn details_dialog_problems(
    code: &str,
    what: &str,
    mut state: SettingsState,
    entry: Entry,
    title: &str,
) -> Vec<String> {
    state.mode_details = Some(entry);
    let window = format!("{code} windows settings-experimental details {what}");
    let mut painted = settings_window(&state);
    let at = painted
        .iter()
        .rposition(|p| p.text == title)
        .expect("the dialog is drawn");
    let painted = painted.split_off(at);
    problems(&window, WINDOW_SIZE, &painted, |p| {
        designed_cut(&window, p)
            || (!p.elided
                && p.rect.left() >= p.clip.left() - SLACK
                && p.rect.right() <= p.clip.right() + SLACK
                && p.rect.top() < p.clip.bottom())
    })
}

#[test]
fn every_language_fits_the_details_dialogs_of_entries_one_and_two() {
    in_every_language(|code| {
        let mut found = Vec::new();
        for (what, entry, facts) in [
            (
                "APO not set up",
                Entry::Apo,
                ModeFacts {
                    apo: apo_facts(false, false, false),
                    cable: true,
                    ..mode_facts(None, None, None, true)
                },
            ),
            (
                "APO registered",
                Entry::Apo,
                ModeFacts {
                    apo: apo_facts(true, false, false),
                    cable: true,
                    ..mode_facts(None, None, None, true)
                },
            ),
            ("cable", Entry::Cable, mode_facts(None, None, None, true)),
            (
                "cable, none installed",
                Entry::Cable,
                mode_facts(None, None, None, false),
            ),
        ] {
            let state = mode_state(AudioMode::Auto, Some(facts), None);
            found.extend(details_dialog_problems(
                code,
                what,
                state,
                entry,
                &i18n::tr(modes::DETAILS_TITLE),
            ));
        }
        found
    });
}

#[test]
fn every_language_fits_the_driver_dialog_of_entries_three_and_four_in_each_of_its_states() {
    // «Драйвер FxSound» (the driver design §4.1): the affiliation line, the source and its
    // address, the licences, five long forms and the reason's remedy — the longest dialog there
    // is. It wraps and scrolls, so nothing is clipped on the right and nothing is cut with "…".
    let installed = ModeFacts {
        other_driver: Some(DriverState::Working),
        ..driver_absent(Edition::Setup, true, false, true)
    };
    let states: Vec<(&str, Entry, ModeFacts)> = vec![
        (
            "entry 3, not installed",
            Entry::FxsoundCrossfx,
            driver_absent(Edition::Setup, true, false, true),
        ),
        (
            "entry 3, removed, msi",
            Entry::FxsoundCrossfx,
            driver_absent(Edition::Msi, true, true, true),
        ),
        (
            "entry 3, the .msi feature off",
            Entry::FxsoundCrossfx,
            driver_absent(Edition::Msi, true, false, true),
        ),
        (
            "entry 3, no driver in this installer, the .zip",
            Entry::FxsoundCrossfx,
            driver_absent(Edition::Zip, false, false, false),
        ),
        (
            "entry 3, the original installed",
            Entry::FxsoundCrossfx,
            ModeFacts {
                crossfx_driver: CrossfxDriverFacts {
                    original_installed: true,
                    ..installed.crossfx_driver
                },
                ..installed
            },
        ),
        (
            "entry 3, install failed",
            Entry::FxsoundCrossfx,
            mode_facts(Some(DriverState::DisabledDevice), Some(999), None, true),
        ),
        (
            "entry 3, working",
            Entry::FxsoundCrossfx,
            mode_facts(Some(DriverState::Working), None, None, true),
        ),
        (
            "entry 4, a problem code",
            Entry::FxsoundOther,
            mode_facts(None, None, Some(DriverState::Problem(999)), true),
        ),
        (
            "entry 4, none present",
            Entry::FxsoundOther,
            mode_facts(None, None, None, true),
        ),
        (
            "entry 4, none present, msi",
            Entry::FxsoundOther,
            driver_absent(Edition::Msi, true, false, true),
        ),
        (
            "entry 4, working",
            Entry::FxsoundOther,
            mode_facts(None, None, Some(DriverState::Working), true),
        ),
    ];
    let local_states: Vec<(&str, Entry, ModeFacts)> = vec![
        (
            "entry 3, not installed, local install",
            Entry::FxsoundCrossfx,
            driver_absent(Edition::Setup, true, false, true),
        ),
        (
            "entry 3, removed, msi, local install",
            Entry::FxsoundCrossfx,
            driver_absent(Edition::Msi, true, true, true),
        ),
        (
            "entry 3, the .msi feature off, local install",
            Entry::FxsoundCrossfx,
            driver_absent(Edition::Msi, true, false, true),
        ),
        (
            "entry 3, install failed, local install",
            Entry::FxsoundCrossfx,
            mode_facts(Some(DriverState::DisabledDevice), Some(999), None, true),
        ),
        (
            "entry 4, none present, local install",
            Entry::FxsoundOther,
            mode_facts(None, None, None, true),
        ),
    ];
    in_every_language(|code| {
        let mut found = Vec::new();
        for (what, entry, facts) in &states {
            let state = mode_state(AudioMode::Auto, Some(*facts), None);
            found.extend(details_dialog_problems(
                code,
                what,
                state,
                *entry,
                &i18n::tr(modes::DRIVER_DETAILS_TITLE),
            ));
        }
        for (what, entry, facts) in &local_states {
            let mut state = mode_state(AudioMode::Auto, Some(*facts), None);
            state.modes.driver_install_available = true;
            found.extend(details_dialog_problems(
                code,
                what,
                state,
                *entry,
                &i18n::tr(modes::DRIVER_DETAILS_TITLE),
            ));
        }
        found
    });
}

#[test]
fn every_language_fits_every_driver_action_notice() {
    in_every_language(|code| {
        let mut found = Vec::new();
        let link = Some(NoticeLink::InstallDriver);
        let notices: Vec<(String, Option<NoticeLink>)> = vec![
            (i18n::tr(modes::DRIVER_OFFER_NOTICE), link.clone()),
            (i18n::tr(modes::N4_INSTALL), link.clone()),
            (i18n::tr(modes::N4_GONE_INSTALL), link.clone()),
            (i18n::tr(modes::N4_AFTER_RESTART_INSTALL), link.clone()),
            (i18n::tr(modes::DRIVER_INSTALLED_NOTICE), None),
            (i18n::tr(modes::DRIVER_REMOVED_NOTICE), None),
            (i18n::tr(modes::DRIVER_RESTART_REMOVE_NOTICE), None),
            (i18n::tr(modes::DRIVER_NOTHING_TO_REMOVE_NOTICE), None),
            (i18n::tr(modes::DRIVER_ORIGINAL_PROTECTED_NOTICE), None),
            (i18n::tr(modes::DRIVER_SHARED_LEFT_NOTICE), None),
            (i18n::tr(modes::DRIVER_UNATTENDED_LEFT_NOTICE), None),
            (i18n::tr(modes::DRIVER_DISABLED_NOTICE), None),
            (i18n::tr(modes::DRIVER_REFUSED_NOTICE), None),
            (i18n::tr(modes::DRIVER_WRONG_ARCH_NOTICE), None),
            (i18n::tr(modes::DRIVER_PACKAGE_DAMAGED_NOTICE), None),
            (i18n::tr(modes::DRIVER_TIME_LIMIT_NOTICE), None),
            (i18n::tr(modes::DRIVER_FAILED_INSTALL_NOTICE), None),
            (i18n::tr(modes::DRIVER_FAILED_REMOVE_NOTICE), None),
            (i18n::tr(modes::DRIVER_ROLLBACK_INCOMPLETE_NOTICE), None),
            (i18n::tr(modes::DRIVER_NO_HANDBACK_NOTICE), None),
            (i18n::tr(modes::DRIVER_OTHER_PRESENT_NOTICE), None),
            (i18n::tr(modes::DRIVER_CANCELLED_NOTICE), None),
            (modes::driver_failed_code_notice(-1), None),
            (i18n::tr(modes::DRIVER_FAILED_GENERIC_NOTICE), None),
            (i18n::tr(modes::DRIVER_TIMEOUT_NOTICE), None),
            (i18n::tr(modes::DRIVER_HELPER_MISSING_NOTICE), None),
            (i18n::tr(modes::APO_REMEDY_RESTART_PENDING), None),
            (i18n::tr(modes::APO_REMEDY_NOT_LOADED), None),
            (i18n::tr(modes::APO_REMEDY_NOT_SET_UP), None),
            (
                modes::n7_with(
                    Unavailable {
                        entry: Entry::FxsoundCrossfx,
                        reason: Reason::NotInstalled,
                    },
                    Entry::Cable,
                    true,
                ),
                None,
            ),
            (
                modes::n7_with(
                    Unavailable {
                        entry: Entry::FxsoundCrossfx,
                        reason: Reason::MsiFeatureOff,
                    },
                    Entry::Cable,
                    true,
                ),
                None,
            ),
        ];
        for (text, link) in notices {
            for view in [ViewMode::Pro, ViewMode::Lite] {
                let state = UiState {
                    view,
                    notification: Some(text.clone()),
                    notice_link: link.clone(),
                    ..UiState::default()
                };
                let painted = main_window(&state, None);
                let screen = Rect::from_min_size(Pos2::ZERO, views::window_size(view));
                let whole = |text: &str| {
                    painted
                        .iter()
                        .any(|p| p.text == text && !p.elided && screen.contains_rect(p.rect))
                };
                if let Some(link) = &link
                    && !whole(&link.label())
                {
                    found.push(format!("{code} {view:?}: {:?} is cut", link.label()));
                }
                if view == ViewMode::Pro && !whole(&text) {
                    found.push(format!("{code}: {text:?} is cut in the Pro window"));
                }
            }
        }
        found
    });
}

#[test]
fn every_language_fits_the_driver_button_tooltips() {
    let rects = mode_pane::rects(experimental_pane_rect());
    in_every_language(|code| {
        let mut found = Vec::new();
        let mut install = mode_state(
            AudioMode::FxsoundCrossfx,
            Some(driver_absent(Edition::Setup, true, false, false)),
            None,
        );
        install.modes.driver_install_available = true;
        let remove_state = {
            let mut state = mode_state(
                AudioMode::Auto,
                Some(mode_facts(Some(DriverState::Working), None, None, true)),
                None,
            );
            state.modes.driver_remove_available = true;
            state
        };
        let install_label = i18n::tr(crossfx_ui::state::INSTALL_DRIVER_BUTTON);
        let remove_label = i18n::tr(modes::REMOVE_DRIVER_BUTTON);
        let cases = [
            (
                &install,
                Some(install_label.as_str()),
                None,
                i18n::tr(crossfx_ui::state::INSTALL_DRIVER_NOTE),
            ),
            (
                &remove_state,
                None,
                Some(remove_label.as_str()),
                i18n::tr(modes::REMOVE_DRIVER_NOTE),
            ),
        ];
        for (state, action, remove, tip) in cases {
            let rect = with_fonts(|ctx| {
                let (_, action_rect, remove_rect) =
                    mode_pane::button_rects_with(ctx, rects.buttons, action, remove);
                action_rect.or(remove_rect).expect("the button")
            });
            let palette = Palette::new(ThemeMode::Dark);
            let mut icons = NavIcons::new();
            let mut assets = AssetCache::new();
            let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
            let painted = paint(
                WINDOW_SIZE,
                &[vec![Event::PointerMoved(rect.center())]],
                |ui| {
                    ui.ctx().all_styles_mut(|style| {
                        style.interaction.tooltip_delay = 0.0;
                        style.interaction.show_tooltips_only_when_still = false;
                    });
                    let _ = SettingsDialog::new(state).show(
                        ui,
                        outer,
                        palette,
                        &mut assets,
                        &mut icons,
                    );
                },
            );
            let screen = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
            match painted.iter().find(|p| p.text == tip) {
                Some(p) if !p.elided && screen.contains_rect(p.rect) => {}
                Some(p) => found.push(format!(
                    "{code}: the driver tooltip {tip:?} leaves the window: {:?}",
                    p.rect
                )),
                None => found.push(format!("{code}: no driver tooltip {tip:?}")),
            }
        }
        found
    });
}

#[test]
fn the_worst_case_of_k24_paints_entry_threes_seven_values_a_reason_and_both_buttons() {
    // K24 (the driver design §4.1, the APO design §7.1): entry 3 in every language, its seven
    // short values, the status line with a reason, and "Details…" beside the action button. The
    // whole-window audit above holds the boxes; this holds that the pieces are there to be held.
    let cases = [
        (
            "setup",
            mode_state(
                AudioMode::FxsoundCrossfx,
                Some(driver_absent(Edition::Setup, true, false, false)),
                None,
            ),
            Reason::NotInstalled,
            "Download CrossFX setup…",
        ),
        (
            "msi",
            mode_state(
                AudioMode::FxsoundCrossfx,
                Some(driver_absent(Edition::Msi, true, true, false)),
                None,
            ),
            Reason::Removed,
            "CrossFX releases…",
        ),
        (
            "zip",
            mode_state(
                AudioMode::FxsoundCrossfx,
                Some(driver_absent(Edition::Zip, false, false, false)),
                None,
            ),
            Reason::ZipEdition,
            "Download CrossFX setup…",
        ),
    ];
    in_every_language(|code| {
        let mut found = Vec::new();
        for (what, state, reason, button) in &cases {
            let painted: Vec<String> = settings_window(state).into_iter().map(|p| p.text).collect();
            let mut wanted = vec![
                modes::reason_label(*reason),
                i18n::tr(modes::DETAILS),
                i18n::tr(button),
            ];
            wanted.extend(Line::ALL.map(|line| modes::value(Entry::FxsoundCrossfx, line, 0)));
            wanted.extend(Line::ALL.map(Line::caption));
            for text in wanted {
                if !painted.contains(&text) {
                    found.push(format!("{code} {what}: {text:?} is not painted"));
                }
            }
        }
        found
    });
}

#[test]
fn every_language_drops_the_in_development_wording_of_entry_one() {
    // Rev 4 R4-D42: entry 1's visible strings no longer promise CrossFX 1.2 or "in development".
    in_every_language(|code| {
        let mut found = Vec::new();
        let visible = [
            modes::value(Entry::Apo, Line::Needs, 0),
            modes::value(Entry::Apo, Line::Unprocessed, 0),
            modes::value(Entry::Apo, Line::Microphone, 0),
            i18n::tr(modes::APO_DETAILS),
        ];
        for text in visible {
            if text.contains("CrossFX 1.2") || text.to_lowercase().contains("in development") {
                found.push(format!("{code}: old wording in {text:?}"));
            }
        }
        found
    });
}

const REAL_SPEAKERS: &str = "Speakers (Realtek(R) Audio)";

/// The dialog "Device effects" with everything it can say at once.
fn device_effects_pane() -> DeviceEffectsPane {
    let spatial = Some(Spatial::On(Some("Dolby Atmos for Headphones")));
    let microphone = |id: &str, label: &str| MicrophoneFacts {
        id: id.to_owned(),
        label: label.to_owned(),
        voice_clarity: Some(VoiceClarity::Enabled),
        program: None,
    };
    let effects = DeviceEffects {
        answers: 0,
        facts: Some(EffectFacts {
            outputs: vec![
                OutputFacts {
                    id: "real".to_owned(),
                    label: REAL_SPEAKERS.to_owned(),
                    spatial,
                    kinds: Some([6, 7, 8, 9].map(Kind::of).to_vec()),
                    products: vec!["Dolby".to_owned(), "Realtek".to_owned()],
                    ..OutputFacts::default()
                },
                OutputFacts {
                    id: "virtual".to_owned(),
                    label: "Speakers (FxSound Audio Enhancer)".to_owned(),
                    spatial,
                    ..OutputFacts::default()
                },
            ],
            microphones: vec![
                microphone("microphone", "Microphone (2- fifine Microphone)"),
                microphone("cable", "CABLE Output (VB-Audio Virtual Cable)"),
            ],
        }),
        lanes: EffectLanes {
            output_runs: true,
            real: Some("real".to_owned()),
            virtual_output: Some("virtual".to_owned()),
            virtual_channels: Some(2),
            input_runs: true,
            microphone: Some("microphone".to_owned()),
            raw: Some(false),
            cable: Some("cable".to_owned()),
        },
    };
    let processing = Processing {
        power: true,
        noise_reduction: true,
    };
    DeviceEffectsPane {
        findings: findings(&effects, processing)
            .into_iter()
            .map(|finding| ShownFinding {
                finding,
                kept: false,
            })
            .collect(),
        effects,
        own_page: false,
    }
}

/// The dialog "Cable names" with everything it can say at once.
fn cable_names_pane() -> CableNamesPane {
    use crossfx_core::cable_names::{CableNames, INPUT, Named, OUTPUT, Refusal, Wish};
    let side = |direction, now: &str, before: &str, users| Named {
        id: String::new(),
        name: now.to_owned(),
        adapter: String::new(),
        direction,
        now: format!("{now} (VB-Audio Virtual Cable)"),
        before: format!("{before} (VB-Audio Virtual Cable)"),
        users,
    };
    CableNamesPane {
        wish: Wish {
            names: true,
            bare: true,
        },
        names: CableNames {
            sides: vec![
                side(DeviceDirection::Output, OUTPUT, "CABLE In 16ch", false),
                side(DeviceDirection::Output, "Games", "CABLE Input", true),
                side(DeviceDirection::Input, INPUT, "CABLE Output", false),
            ],
            refused: Some(Refusal::AccessDenied),
            microphone: Some(format!("{INPUT} (VB-Audio Virtual Cable)")),
            ..CableNames::default()
        },
        busy: false,
        trouble: Some(HelperTrouble::Failed),
    }
}

#[test]
fn every_language_fits_the_cable_names_dialog_its_button_and_its_notice() {
    let pane = cable_names_pane();
    in_every_language(|code| {
        let mut state = SettingsState::new(Settings::default());
        state.platform = Platform::WINDOWS;
        state.cable_names = pane.clone();
        let mut found = Vec::new();
        // The button in the pane's title row, beside "Device effects…".
        let label = i18n::tr(CABLE_NAMES_BUTTON);
        let button = settings_window(&state)
            .into_iter()
            .filter(|p| p.text == label)
            .collect::<Vec<_>>();
        assert_eq!(button.len(), 1, "{code}: the button is there, whole");
        found.extend(problems(
            &format!("{code} cable names button"),
            WINDOW_SIZE,
            &button,
            |p| !p.elided,
        ));
        state.cable_names_open = true;
        let mut painted = settings_window(&state);
        let title = i18n::tr(cable_names::CABLE_NAMES_TITLE);
        let at = painted
            .iter()
            .rposition(|p| p.text == title)
            .expect("the dialog is drawn");
        found.extend(problems(
            &format!("{code} cable names"),
            WINDOW_SIZE,
            &painted.split_off(at),
            |p| {
                !p.elided
                    && p.rect.left() >= p.clip.left() - SLACK
                    && p.rect.right() <= p.clip.right() + SLACK
                    && p.rect.top() < p.clip.bottom()
            },
        ));
        found
    });
}

#[test]
fn every_language_fits_the_device_effects_dialog_and_the_notices_about_the_devices() {
    let pane = device_effects_pane();
    in_every_language(|code| {
        let mut found = Vec::new();
        // It wraps and scrolls: nothing is cut on the right or with "…".
        let mut state = SettingsState::new(Settings::default());
        state.platform = Platform::WINDOWS;
        state.device_effects = pane.clone();
        state.device_effects_open = true;
        let mut painted = settings_window(&state);
        let title = i18n::tr(device_effects::DEVICE_EFFECTS_TITLE);
        let at = painted
            .iter()
            .rposition(|p| p.text == title)
            .expect("the dialog is drawn");
        let window = format!("{code} device effects");
        found.extend(problems(
            &window,
            WINDOW_SIZE,
            &painted.split_off(at),
            |p| {
                !p.elided
                    && p.rect.left() >= p.clip.left() - SLACK
                    && p.rect.right() <= p.clip.right() + SLACK
                    && p.rect.top() < p.clip.bottom()
            },
        ));

        // The Pro bubble holds each notice whole. The Lite strip may cut the text, which its
        // tooltip has whole, and never the button.
        let mut notices: Vec<(String, NoticeLink)> = pane
            .findings
            .iter()
            .filter(|shown| shown.finding.id.is_notice())
            .filter_map(|shown| finding_text(&pane.effects, &shown.finding))
            .map(|text| (text, NoticeLink::DeviceEffects))
            .collect();
        assert_eq!(notices.len(), 2);
        let side = cable_names_pane().names.sides.swap_remove(2);
        notices.push((
            i18n::tr_args(CABLE_NAMED, &[&side.before, &side.now]),
            NoticeLink::CableNames,
        ));
        for why in [Why::Muted, Why::Zero] {
            notices.push((
                silent_notice(why, REAL_SPEAKERS),
                NoticeLink::WindowsSettings(String::new()),
            ));
        }
        notices.push((
            quiet_notice(REAL_SPEAKERS, 20),
            NoticeLink::Level(String::new()),
        ));
        notices.push((
            quiet_notice(REAL_SPEAKERS, 20),
            NoticeLink::LevelByHand(String::new()),
        ));
        for outcome in [
            Levelled::Done,
            Levelled::TooQuiet,
            Levelled::InUse,
            Levelled::Failed,
        ] {
            // Drawn without a button: the widest case is the one with two.
            notices.push((
                levelled_notice(outcome, REAL_SPEAKERS),
                NoticeLink::LeaveQuiet(String::new()),
            ));
        }
        notices.push((
            i18n::tr(modes::DRIVER_OFFER_NOTICE),
            NoticeLink::InstallDriver,
        ));
        for (text, link) in notices {
            for view in [ViewMode::Pro, ViewMode::Lite] {
                let state = UiState {
                    view,
                    notification: Some(text.clone()),
                    notice_link: Some(link.clone()),
                    ..UiState::default()
                };
                let painted = main_window(&state, None);
                let screen = Rect::from_min_size(Pos2::ZERO, views::window_size(view));
                let whole = |text: &str| {
                    painted
                        .iter()
                        .any(|p| p.text == text && !p.elided && screen.contains_rect(p.rect))
                };
                for link in [Some(link.clone()), link.second()].into_iter().flatten() {
                    if !whole(&link.label()) {
                        found.push(format!("{code} {view:?}: {:?} is cut", link.label()));
                    }
                }
                if view == ViewMode::Pro && !whole(&text) {
                    found.push(format!("{code}: {text:?} is cut in the Pro window"));
                }
            }
        }
        found
    });
}

/// With no virtual cable: the notice of a click on a grey microphone, and the Microphone pane's button
/// beside its title.
#[test]
fn every_language_fits_what_a_grey_microphone_says() {
    in_every_language(|code| {
        let mut found = Vec::new();
        let text = i18n::tr(crossfx_ui::state::MICROPHONE_NEEDS_CABLE);
        let link = NoticeLink::VbCable;
        for view in [ViewMode::Pro, ViewMode::Lite] {
            let state = UiState {
                view,
                notification: Some(text.clone()),
                notice_link: Some(link.clone()),
                ..UiState::default()
            };
            let painted = main_window(&state, None);
            let screen = Rect::from_min_size(Pos2::ZERO, views::window_size(view));
            let whole = |text: &str| {
                painted
                    .iter()
                    .any(|p| p.text == text && !p.elided && screen.contains_rect(p.rect))
            };
            // The Lite strip may cut the text, which its tooltip has whole.
            if !whole(&link.label()) || (view == ViewMode::Pro && !whole(&text)) {
                found.push(format!("{code} {view:?}: {text:?} is cut"));
            }
        }
        // The capture APO's no-cable notice (no VB-CABLE link) must fit whole in the Pro notice
        // and in the Lite strip's one line in every language.
        let apo = i18n::tr(settings::MICROPHONE_NEEDS_CABLE_APO);
        for view in [ViewMode::Pro, ViewMode::Lite] {
            let state = UiState {
                view,
                notification: Some(apo.clone()),
                notice_link: None,
                ..UiState::default()
            };
            let painted = main_window(&state, None);
            let screen = Rect::from_min_size(Pos2::ZERO, views::window_size(view));
            let whole = painted
                .iter()
                .any(|p| p.text == apo && !p.elided && screen.contains_rect(p.rect));
            // The Pro notice wraps and must fit whole; the Lite strip may elide a long notice,
            // whose tooltip carries the whole sentence.
            if view == ViewMode::Pro && !whole {
                found.push(format!(
                    "{code} {view:?}: capture APO notice {apo:?} is cut"
                ));
            }
        }
        let painted = settings_window(&SettingsState {
            tab: SettingsTab::Microphone,
            platform: Platform::WINDOWS,
            cable_missing: true,
            ..SettingsState::default()
        });
        let at = |text: &str| painted.iter().find(|p| p.text == text && !p.elided);
        let title = at(&i18n::tr(SettingsTab::Microphone.pane_title()));
        match (title, at(&link.label())) {
            (Some(title), Some(button)) if title.rect.right() < button.rect.left() - 10.0 => {}
            _ => found.push(format!(
                "{code}: the button and the pane's title do not fit"
            )),
        }
        found
    });
}

/// What is wrong with the tooltip of the speed selector in the Pro window's `state`, if anything.
fn speed_tip_problem(code: &str, state: &UiState) -> Option<String> {
    // Slowed + Reverb has the longest first line, and the segment farthest to the right.
    let mode = SpeedMode::SlowedReverb;
    let tip = speed::segment_tip(state, mode);
    let at = views::speed::segments(views::speed::SELECTOR)
        .into_iter()
        .find(|(other, _)| *other == mode)
        .map(|(_, rect)| rect.center())
        .expect("its segment");
    let mut scratch = ViewScratch::new();
    let mut assets = AssetCache::new();
    let size = views::window_size(ViewMode::Pro);
    let hover = [vec![Event::PointerMoved(at)], Vec::new()];
    let painted = paint(size, &hover, |ui| {
        ui.ctx().all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let palette = Palette::new(ThemeMode::Dark);
        let _ = views::show(ui, state, &mut scratch, palette, &mut assets);
    });
    let screen = Rect::from_min_size(Pos2::ZERO, size);
    match painted.iter().find(|p| p.text == tip) {
        Some(p) if !p.elided && screen.contains_rect(p.rect) => None,
        Some(p) => Some(format!(
            "{code}: the tip {tip:?} leaves the window: {:?}",
            p.rect
        )),
        None => Some(format!("{code}: no tip {tip:?}")),
    }
}

/// Where a script does answer: the status line says how many players CrossFX changes, or none.
#[test]
fn every_language_fits_the_speed_selectors_tip_while_the_script_answers() {
    in_every_language(|code| {
        let tip = |playing| {
            let state = UiState {
                view: ViewMode::Pro,
                browser: BrowserSummary {
                    listening: true,
                    frames: 2,
                    playing,
                    // The longest it can be: one more line.
                    duplicates: 1,
                    script_seen: 1,
                    ..BrowserSummary::default()
                },
                ..UiState::default()
            };
            speed_tip_problem(code, &state)
        };
        [0, 12].into_iter().filter_map(tip).collect()
    });
}

/// Finding o3 of 1.1.1: where no script ever connected, and where one does not answer.
#[test]
fn every_language_fits_what_a_greyed_speed_mode_says_in_its_tip_and_in_the_notice() {
    in_every_language(|code| {
        let mut found = Vec::new();
        for silent in [false, true] {
            let state = UiState {
                browser: BrowserSummary {
                    script_seen: u32::from(silent),
                    script_silent: silent,
                    ..BrowserSummary::default()
                },
                ..UiState::default()
            };
            let text = speed::script_needed_text_in(&i18n::tr, &state.browser);
            let link = NoticeLink::BrowserScript;
            for view in [ViewMode::Pro, ViewMode::Lite] {
                let state = UiState {
                    view,
                    notification: Some(text.clone()),
                    notice_link: Some(link.clone()),
                    ..state.clone()
                };
                let painted = main_window(&state, None);
                let screen = Rect::from_min_size(Pos2::ZERO, views::window_size(view));
                let whole = |text: &str| {
                    painted
                        .iter()
                        .any(|p| p.text == text && !p.elided && screen.contains_rect(p.rect))
                };
                // The Lite strip may cut the text, which its tooltip has whole.
                if !whole(&link.label()) {
                    found.push(format!("{code} {view:?}: {:?} is cut", link.label()));
                }
                if view == ViewMode::Pro && !whole(&text) {
                    found.push(format!("{code}: {text:?} is cut in the Pro window"));
                }
            }

            let state = UiState {
                view: ViewMode::Pro,
                ..state
            };
            found.extend(speed_tip_problem(code, &state));
        }
        found
    });
}

/// The boxes are measured by the line, and a Noto face behind Manrope draws out of it: egui sets
/// the two on one baseline, and Manrope's line has less room above it than a Chinese character
/// needs (`crossfx_ui::typeface`'s `NOTO`). So the ink is measured too, as a share of the size.
#[test]
fn the_noto_faces_draw_inside_the_line_or_no_higher_than_they_did() {
    const SIZE: f32 = 100.0;
    // A pixel of the glyph's own margin in the atlas, and one of rounding.
    const MARGIN: f32 = 2.0 / SIZE;
    for (code, above) in [
        // Inside the line, but for the brackets of Manrope itself, which stand a little out of it.
        ("ja", 0.03),
        ("ko", 0.03),
        ("zh-CN", 0.03),
        ("zh-TW", 0.03),
        // Letters with their marks stacked, at the place CrossFX 1.1.0 had them.
        ("th", 0.12),
        ("ar", 0.32),
        ("fa", 0.18),
    ] {
        let language = i18n::language(code).expect("a language of CrossFX's");
        let table = i18n::Catalogue::for_language(language);
        let high: Vec<String> = with_fonts(|ctx| {
            table
                .keys()
                .filter_map(|key| table.get(key))
                .flat_map(str::lines)
                .filter_map(|line| {
                    let font = egui::FontId::proportional(SIZE);
                    let galley = ctx.fonts_mut(|fonts| {
                        fonts.layout_no_wrap(line.to_owned(), font, egui::Color32::WHITE)
                    });
                    let over = -galley.mesh_bounds.top() / SIZE;
                    (over > above + MARGIN).then(|| format!("{over:.2}: {line}"))
                })
                .collect()
        });
        assert!(
            high.is_empty(),
            "{code}: {} texts above their line, {:?}",
            high.len(),
            &high[..high.len().min(5)]
        );
    }
}

/// The pages of the calibration window with a file of their own, at their fullest.
fn own_pages(
    base: &dyn Fn(
        crossfx_ui::dialogs::output_calibration::OcPage,
    ) -> crossfx_ui::dialogs::output_calibration::OutputCalibrationView,
) -> Vec<(
    String,
    crossfx_ui::dialogs::output_calibration::OutputCalibrationView,
)> {
    use crossfx_ui::dialogs::output_calibration::{OcPage, mic_file, subwoofer, sweep, tone};
    let mic = format!("{} (USB)", i18n::tr("Microphone"));
    let mut pages = Vec::new();
    for (index, page) in subwoofer::fullest(&mic).into_iter().enumerate() {
        let mut view = base(OcPage::Subwoofer);
        view.message = Some(i18n::tr(subwoofer::SUB_TOO_FAR));
        view.subwoofer_page = Some(page);
        pages.push((format!("subwoofer {index}"), view));
    }
    for (index, page) in mic_file::fullest(&mic).into_iter().enumerate() {
        let mut view = base(OcPage::MicFile);
        view.message = Some(i18n::tr(mic_file::FULL_NEEDS_FILE));
        view.mic_file_page = Some(page);
        pages.push((format!("microphone file {index}"), view));
    }
    for (stage, page) in sweep::every_stage() {
        let mut view = base(OcPage::Sweep);
        view.message = Some(i18n::tr(mic_file::FULL_NEEDS_FILE));
        view.sweep_page = Some(page);
        pages.push((format!("sweep {stage}"), view));
    }
    for (stage, page) in tone::every_stage() {
        let mut view = base(OcPage::Tone);
        view.message = Some(i18n::tr(mic_file::FULL_NEEDS_FILE));
        view.tone_page = Some(page);
        pages.push((format!("tonal balance {stage}"), view));
    }
    pages
}

#[test]
fn every_language_fits_the_output_calibration_window_pages_including_delays_and_measurement() {
    use crossfx_ui::dialogs::output_calibration::catalogue::{
        BY, DOWNLOADING_LIST, FIRST_ONLY, LIST_OF, MEASURED_BY, ModelView, NO_MATCH,
        NOT_DOWNLOADED_SAVED_WORKS, ProfileRow,
    };
    use crossfx_ui::dialogs::output_calibration::{
        CAPPED_TRIM, CatalogueView, ChannelRow, DelayRow, DelayView, GRAPHIC_EQ, Listener,
        MeasureStage, MeasureView, MicRow, ONLY_PEAKS, ORIGINAL_SOUND, OcPage, Offers,
        OutputCalibrationDialog, OutputCalibrationView, PlaceRow, ProfileView, SWITCH_DELAY,
        SWITCH_ROOM, TimingRow,
    };
    let palette = Palette::new(ThemeMode::Dark);
    let audit =
        |window: String, size: Vec2, draw: &mut dyn FnMut(&mut egui::Ui, Rect, &mut AssetCache)| {
            let mut assets = AssetCache::new();
            let outer = Rect::from_min_size(Pos2::ZERO, size);
            let painted = paint(size, &[], |ui| draw(ui, outer, &mut assets));
            problems(&window, size, &painted, |p| designed_cut(&window, p))
        };
    let base = |page: OcPage| -> OutputCalibrationView {
        OutputCalibrationView {
            device: i18n::tr("Speakers (Realtek(R) Audio)"),
            page,
            saved: Some(format!(
                "{}; {}",
                i18n::tr("Channel check"),
                i18n::tr(SWITCH_DELAY)
            )),
            saved_off: false,
            channel_check: Some(true),
            profile: Some(true),
            others: vec![i18n::tr("Headphones (USB)"), i18n::tr("HDMI")],
            notes: Vec::new(),
            suggested: Some(Listener::SeparateSpeakers),
            channels: vec![
                ChannelRow {
                    label: i18n::tr("Front left"),
                    heard: None,
                    level_db: -1.5,
                    lowest_db: -6.0,
                    front: true,
                    adjustable: true,
                },
                ChannelRow {
                    label: i18n::tr("Front right"),
                    heard: None,
                    level_db: 0.0,
                    lowest_db: -6.0,
                    front: true,
                    adjustable: true,
                },
            ],
            current: None,
            playing: false,
            can_louder: true,
            answerable: true,
            message: None,
            offer_swap: false,
            phase_answerable: false,
            phase_offer: false,
            centre_db: 0.0,
            mono: false,
            sides_known: true,
            socket_shared: true,
            speakers: true,
            socket_tick: None,
            can_next: true,
            measure_open: true,
            profile_page: None,
            timing_room: true,
            timing_only_headphones: false,
            timing_editable: true,
            timing_blocked_note: None,
            delay_switch: Some(true),
            room_switch: Some(true),
            delays_page: None,
            measure_page: None,
            // Every way there may be: a row with all of them has to fit too.
            offers: Offers {
                hearing: true,
                mic_file: true,
                catalogue: true,
                subwoofer: true,
                tuning: true,
            },
            hearing_switch: None,
            response_switch: None,
            sweep_switch: None,
            tone_switch: None,
            hearing_page: None,
            mic_file_page: None,
            catalogue_page: None,
            subwoofer_page: None,
            sweep_page: None,
            tone_page: None,
        }
    };
    let measure_base = || -> OutputCalibrationView {
        let mut view = base(OcPage::Measure);
        view.measure_page = Some(MeasureView {
            stage: MeasureStage::Setup,
            mics: (0..8)
                .map(|index| MicRow {
                    label: format!("{} {index} (USB)", i18n::tr("Microphone")),
                    selected: index == 0,
                })
                .collect(),
            playing: false,
            can_louder: false,
            can_measure: true,
            can_again: false,
            no_mic: false,
            timing_rows: Vec::new(),
            timing_note: None,
            timing_can_next: false,
            places: Vec::new(),
            bass_done: false,
            bass_notes: Vec::new(),
            bass_cuts: Vec::new(),
            curve_before: Vec::new(),
            curve_after: Vec::new(),
            bass_can_next: false,
        });
        view
    };
    let views = || -> Vec<(String, OutputCalibrationView)> {
        let mut start = base(OcPage::Start);
        start.notes = vec![i18n::tr(SWITCH_ROOM)];
        // Every part saved, each with its switch.
        let mut switches = start.clone();
        switches.hearing_switch = Some(true);
        switches.response_switch = Some(true);
        switches.sweep_switch = Some(true);
        switches.tone_switch = Some(true);
        let mut delays = base(OcPage::Delays);
        delays.delays_page = Some(DelayView {
            rows: (0..8)
                .map(|index| DelayRow {
                    label: format!("{} {index}", i18n::tr("Speaker")),
                    ms: index as f32 * 1.25,
                })
                .collect(),
            added_ms: 8.75,
        });
        let setup = measure_base();
        let mut timing = measure_base();
        if let Some(measure) = timing.measure_page.as_mut() {
            measure.stage = MeasureStage::Timing;
            measure.can_measure = false;
            measure.can_again = true;
            measure.can_louder = true;
            measure.timing_rows = (0..7)
                .map(|index| TimingRow {
                    label: format!("{} {index}", i18n::tr("Speaker")),
                    level: "\u{2212}3.0 dB".to_owned(),
                    delay: "1.20 ms \u{2248} 41.2 cm".to_owned(),
                    quality: "SNR 40 dB".to_owned(),
                })
                .collect();
            measure.timing_note = Some(i18n::tr(CAPPED_TRIM));
            measure.timing_can_next = true;
        }
        let mut bass = measure_base();
        if let Some(measure) = bass.measure_page.as_mut() {
            measure.stage = MeasureStage::Bass;
            measure.can_measure = false;
            measure.can_louder = true;
            measure.places = (1..=5)
                .map(|index| PlaceRow {
                    label: i18n::tr_args("Place %s", &[&index.to_string()]),
                    done: index % 2 == 0,
                    active: index == 4,
                })
                .collect();
        }
        let mut result = measure_base();
        if let Some(measure) = result.measure_page.as_mut() {
            measure.stage = MeasureStage::Bass;
            measure.can_measure = false;
            measure.can_louder = true;
            measure.places = (1..=5)
                .map(|index| PlaceRow {
                    label: i18n::tr_args("Place %s", &[&index.to_string()]),
                    done: true,
                    active: false,
                })
                .collect();
            measure.bass_done = true;
            measure.bass_notes = vec![i18n::tr(ONLY_PEAKS)];
            measure.bass_cuts = (0..6)
                .map(|index| {
                    i18n::tr_args(
                        "%s Hz: cut %s dB, Q %s",
                        &[&format!("{}", 40 + index * 20), "4", "4.0"],
                    )
                })
                .collect();
            measure.curve_before = vec![(20.0, -6.0), (60.0, 0.0), (300.0, -8.0)];
            measure.curve_after = vec![(20.0, -6.0), (60.0, -4.5), (300.0, -9.0)];
            measure.bass_can_next = true;
        }
        let hearing = crossfx_ui::dialogs::output_calibration::hearing::every_stage();
        let hearing = hearing.into_iter().map(|(stage, page)| {
            let mut view = base(OcPage::Hearing);
            view.hearing_page = Some(page);
            (format!("hearing {stage}"), view)
        });
        // Everything the profile's page can say at once, with a message of its longest kind.
        let mut steps = base(OcPage::Profile);
        steps.profile_page = Some(ProfileView::default());
        steps.message = Some(i18n::tr(GRAPHIC_EQ));
        let mut profile = base(OcPage::Profile);
        profile.profile_page = Some(ProfileView {
            name: "Acme One".to_owned(),
            by: Some(i18n::tr_args(BY, &["Somebody"])),
            from_opra: true,
            curve: vec![(20.0, -6.0), (1000.0, 2.0), (20_000.0, -4.0)],
            louder_db: 5.4,
            comparing: false,
            saved: true,
            changed: true,
            speakers_too: true,
            note: Some(i18n::tr(ORIGINAL_SOUND)),
        });
        let listed = |view: CatalogueView| {
            let mut window = base(OcPage::Catalogue);
            window.message = view
                .busy
                .is_none()
                .then(|| i18n::tr(NOT_DOWNLOADED_SAVED_WORKS));
            window.catalogue_page = Some(view);
            window
        };
        let waiting = CatalogueView {
            busy: Some(i18n::tr(DOWNLOADING_LIST)),
            ..CatalogueView::default()
        };
        let found = CatalogueView {
            list: true,
            dated: Some(i18n::tr_args(LIST_OF, &["2026-12-24"])),
            query: "acme".to_owned(),
            found: (0..50).map(|index| format!("Acme {index}")).collect(),
            note: Some(i18n::tr_args(FIRST_ONLY, &["50"])),
            ..CatalogueView::default()
        };
        let nothing = CatalogueView {
            list: true,
            note: Some(i18n::tr(NO_MATCH)),
            ..CatalogueView::default()
        };
        let model = CatalogueView {
            list: true,
            model: Some(ModelView {
                name: "Acme One".to_owned(),
                profiles: vec![
                    ProfileRow {
                        by: i18n::tr_args(BY, &["Somebody"]),
                        details: i18n::tr_args(MEASURED_BY, &["Someone Else"]),
                    };
                    8
                ],
            }),
            ..CatalogueView::default()
        };
        let mut all = vec![
            ("start".to_owned(), start),
            ("start with every switch".to_owned(), switches),
            ("delays".to_owned(), delays),
            ("measure setup".to_owned(), setup),
            ("measure timing".to_owned(), timing),
            ("measure bass".to_owned(), bass),
            ("measure bass result".to_owned(), result),
            ("profile steps".to_owned(), steps),
            ("profile".to_owned(), profile),
            (
                "list to download".to_owned(),
                listed(CatalogueView::default()),
            ),
            ("list on its way".to_owned(), listed(waiting)),
            ("list found".to_owned(), listed(found)),
            ("list no match".to_owned(), listed(nothing)),
            ("list model".to_owned(), listed(model)),
        ];
        all.extend(hearing);
        all.extend(own_pages(&base));
        all
    };
    in_every_language(|code| {
        let mut found = Vec::new();
        for (name, view) in views() {
            let size = view.window_size();
            found.extend(audit(
                format!("{code} output calibration {name}"),
                size,
                &mut |ui, outer, assets| {
                    let _ = OutputCalibrationDialog::new(&view)
                        .show(ui, outer, palette, assets, "fits");
                },
            ));
        }
        found
    });
}

/// The Microphone pane's capture APO states (plan 3.2): the path line, the read-only
/// "Chosen by Windows" echo row, the wrapped RAW hint (Voice Clarity note in Details), the setup
/// button and the not-processed lines, in every language.
#[test]
fn every_language_fits_the_capture_microphone_pane_in_its_states() {
    use crossfx_core::apo::{ApoMicrophoneSnapshot, EchoVerdict};
    let snapshot = |path: &str,
                    state: &str,
                    reason: Option<&str>,
                    raw_supported: Option<bool>,
                    reference: Option<&str>| ApoMicrophoneSnapshot {
        path: path.to_owned(),
        endpoint: Some("{0.0.1.00000000}.{mic}".to_owned()),
        state: state.to_owned(),
        reference: reference.map(str::to_owned),
        echo: Some("removed".to_owned()),
        cap_held: Some(true),
        reference_packets: Some(600),
        raw_supported,
        heartbeat: None,
        fresh: false,
        engaged: path == "apo",
        processing: false,
        load_failed: false,
        reason: reason.map(str::to_owned),
        pc_sound_in_mic_blocked: false,
        ..ApoMicrophoneSnapshot::default()
    };
    let _ = EchoVerdict::Unknown;
    let facts = ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        },
        ..ModeFacts::default()
    };
    let states: Vec<(&str, ApoMicrophoneSnapshot)> = vec![
        (
            "apo raw",
            snapshot(
                "apo",
                "engaged",
                None,
                Some(true),
                Some("Speakers (Realtek(R) Audio)"),
            ),
        ),
        (
            "apo no raw",
            snapshot("apo", "engaged", None, Some(false), Some("Automatic")),
        ),
        (
            "apo unknown reference",
            snapshot("apo", "disengaged", None, None, None),
        ),
        (
            "not set up",
            snapshot("none", "not_set_up", Some("not_set_up"), Some(true), None),
        ),
        (
            "not registered",
            snapshot("none", "not_registered", Some("not_set_up"), None, None),
        ),
        (
            "vendor effects",
            snapshot("none", "vendor_effects", Some("vendor_effects"), None, None),
        ),
    ];
    in_every_language(|code| {
        let mut found = Vec::new();
        for (what, mic) in &states {
            let mut state = settings_state(
                Platform::WINDOWS,
                SettingsTab::Microphone,
                WindowsParity::Off,
            );
            state.cable_missing = true;
            state.capture_apo_supported = true;
            state.has_microphone = true;
            state.settings.audio_mode = AudioMode::Apo;
            state.settings.input_enabled = true;
            state.capture_microphone = Some(mic.clone());
            state.modes = ModesPane {
                resolution: Some(resolve(&AudioMode::Apo, &facts)),
                halt: None,
                ..ModesPane::default()
            };
            let window = format!("{code} settings-microphone capture {what}");
            found.extend(problems(
                &window,
                WINDOW_SIZE,
                &settings_window(&state),
                |p| designed_cut(&window, p),
            ));
            if *what != "vendor effects" {
                continue;
            }
            state.settings.audio_input_mode = crossfx_core::AudioInputMode::Apo;
            for obstacle in microphone_obstacles() {
                for others in [true, false] {
                    state.modes = ModesPane {
                        resolution: state.modes.resolution.clone(),
                        ..unfit_microphone(obstacle.clone(), others)
                    };
                    state.audio_input = state.modes.input.clone();
                    state.microphones = vec![priority("a", "Laptop", None)];
                    let window = format!("{code} settings-microphone {obstacle:?} {others}");
                    found.extend(problems(
                        &window,
                        WINDOW_SIZE,
                        &settings_window(&state),
                        |p| designed_cut(&window, p),
                    ));
                }
            }
        }
        found
    });
}

/// Everything that can stand in the APO's way on a microphone.
fn microphone_obstacles() -> Vec<MicrophoneObstacle> {
    vec![
        MicrophoneObstacle::EnhancementsOff,
        MicrophoneObstacle::VendorEffects,
        MicrophoneObstacle::EffectPack,
        MicrophoneObstacle::DeviceFormat,
        MicrophoneObstacle::Virtual,
        MicrophoneObstacle::CombinedBluetooth,
        MicrophoneObstacle::DriverNotWorking,
        MicrophoneObstacle::NoEffectSettings,
        MicrophoneObstacle::Unreadable,
        MicrophoneObstacle::Bus("SOUNDWIRE".to_owned()),
        MicrophoneObstacle::Bus(String::new()),
    ]
}

/// The APO chosen for a microphone `obstacle` stands in the way on, beside two that would do or
/// none.
fn unfit_microphone(obstacle: MicrophoneObstacle, others: bool) -> ModesPane {
    use crossfx_core::audio_mode::{InputFacts, SelectedMicrophone, resolve_input};
    let reason = match obstacle {
        MicrophoneObstacle::EnhancementsOff => "enhancements_off",
        MicrophoneObstacle::VendorEffects => "vendor_effects",
        _ => "ineligible",
    };
    let facts = InputFacts {
        windows_11: true,
        installed: true,
        mic_apo: crossfx_core::apo::MicApo::Default,
        input_enabled: true,
        output_apo: true,
        selected: SelectedMicrophone::Ineligible { reason },
        ..InputFacts::default()
    };
    let fit = |id: &str, name: &str, obstacle| MicrophoneFit {
        endpoint: id.to_owned(),
        name: name.to_owned(),
        obstacle,
    };
    let mut microphones = vec![fit("a", "Microphone Array (Laptop)", Some(obstacle))];
    if others {
        microphones.push(fit("b", "Microphone (Fifine)", None));
        microphones.push(fit("c", "Webcam", None));
    }
    ModesPane {
        input: Some(resolve_input(&crossfx_core::AudioInputMode::Apo, &facts)),
        microphone_id: Some("a".to_owned()),
        microphones,
        ..ModesPane::default()
    }
}

#[test]
fn capture_microphone_pane_rules_pick_the_right_strings_and_action() {
    use crossfx_core::apo::{ApoMicrophoneSnapshot, BROWSER_RAW, MIC_APO, MicApo, REF_ROLE};
    let supported_facts = ModeFacts {
        apo: ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        },
        ..ModeFacts::default()
    };
    let state = |path: &str, state: &str, reason: Option<&str>, raw: Option<bool>| {
        let mut s = SettingsState::new(Settings::default());
        s.platform = Platform::WINDOWS;
        s.cable_missing = true;
        s.capture_apo_supported = true;
        s.modes = ModesPane {
            resolution: Some(resolve(&AudioMode::Apo, &supported_facts)),
            ..ModesPane::default()
        };
        s.settings.audio_mode = AudioMode::Apo;
        s.settings.audio_input_mode = crossfx_core::AudioInputMode::Apo;
        s.settings.input_enabled = true;
        s.capture_microphone = Some(ApoMicrophoneSnapshot {
            path: path.to_owned(),
            endpoint: Some("{0.0.1.0}.{mic}".to_owned()),
            state: state.to_owned(),
            reference: Some("Speakers".to_owned()),
            raw_supported: raw,
            reason: reason.map(str::to_owned),
            ..ApoMicrophoneSnapshot::default()
        });
        s
    };
    let apo = state("apo", "engaged", None, Some(true));
    assert!(apo.capture_pane_active());
    assert_eq!(
        apo.capture_path_line().as_deref(),
        Some(if MIC_APO == MicApo::CommunicationsOnly {
            settings::MIC_CAPTURE_PATH_COMMS
        } else {
            settings::MIC_CAPTURE_PATH
        })
    );
    assert_eq!(
        apo.capture_echo_value().as_deref(),
        Some(i18n::tr_args(settings::MIC_CAPTURE_ECHO_READONLY, &["Speakers"]).as_str())
    );
    assert_eq!(
        apo.capture_echo_hover(),
        if REF_ROLE.names_communications() {
            settings::MIC_CAPTURE_ECHO_HOVER_COMMS.to_owned()
        } else {
            settings::MIC_CAPTURE_ECHO_HOVER_CONSOLE.to_owned()
        }
    );
    assert_eq!(
        apo.capture_raw_hint().as_deref(),
        Some(if BROWSER_RAW.names_browsers() {
            settings::MIC_CAPTURE_RAW_HINT
        } else {
            settings::MIC_CAPTURE_RAW_HINT_NO_BROWSER
        })
    );
    let no_raw = state("apo", "engaged", None, Some(false));
    assert!(
        no_raw.capture_raw_hint().is_none(),
        "RAW hint only when supported"
    );
    assert_eq!(
        no_raw.capture_echo_value().as_deref(),
        Some(i18n::tr_args(settings::MIC_CAPTURE_ECHO_READONLY, &["Speakers"]).as_str())
    );
    let not_set_up = state("none", "not_set_up", Some("not_set_up"), Some(true));
    assert_eq!(
        not_set_up.capture_setup_action(),
        Some(crossfx_ui::dialogs::settings::SettingsAction::InputApoSetUp)
    );
    assert_eq!(
        not_set_up.capture_path_line().as_deref(),
        Some(i18n::tr("Not set up yet").as_str())
    );
    assert_eq!(
        not_set_up.capture_setup_label().as_deref(),
        Some(i18n::tr(crossfx_ui::modes::APO_SET_UP).as_str())
    );
    assert!(not_set_up.capture_can_pick_microphone());
    let not_registered = state("none", "not_registered", Some("not_set_up"), Some(true));
    assert_eq!(
        not_registered.capture_setup_action(),
        Some(crossfx_ui::dialogs::settings::SettingsAction::InputApoRepair)
    );
    assert_eq!(
        not_registered.capture_path_line().as_deref(),
        Some(i18n::tr(settings::MIC_CAPTURE_NOT_REGISTERED).as_str())
    );
    assert_eq!(
        not_registered.capture_setup_label().as_deref(),
        Some(i18n::tr(crossfx_ui::modes::APO_RESTORE).as_str())
    );
    let not_loaded = state("none", "not_loaded", Some("not_loaded"), None);
    assert_eq!(
        not_loaded.capture_setup_action(),
        Some(crossfx_ui::dialogs::settings::SettingsAction::InputApoRepair)
    );
    assert_eq!(
        not_loaded.capture_path_line().as_deref(),
        Some(i18n::tr("Windows did not load CrossFX's effect").as_str())
    );
    assert_eq!(
        not_loaded.capture_setup_label().as_deref(),
        Some(i18n::tr(crossfx_ui::modes::APO_RESTORE).as_str())
    );
    let restart_pending = state("none", "restart_pending", Some("restart_pending"), None);
    assert_eq!(
        restart_pending.capture_setup_action(),
        Some(crossfx_ui::dialogs::settings::SettingsAction::InputApoRepair)
    );
    assert_eq!(
        restart_pending.capture_path_line().as_deref(),
        Some(i18n::tr("Starts after Windows restarts").as_str())
    );
    assert_eq!(
        restart_pending.capture_setup_label().as_deref(),
        Some(i18n::tr(crossfx_ui::modes::APO_START_NOW).as_str())
    );
    let vendor = state("none", "vendor_effects", Some("vendor_effects"), None);
    let options = Some(settings::SettingsAction::OpenEffectSetup(
        crossfx_core::apo_offers::Side::Microphone,
    ));
    assert_eq!(vendor.capture_setup_action(), options);
    assert_eq!(
        vendor.capture_path_line().as_deref(),
        Some(i18n::tr(settings::MIC_CAPTURE_VENDOR_EFFECTS).as_str())
    );
    let enhancements = state("none", "enhancements_off", Some("enhancements_off"), None);
    assert_eq!(
        enhancements.capture_path_line().as_deref(),
        Some(i18n::tr(settings::MIC_CAPTURE_ENHANCEMENTS_OFF).as_str())
    );
    let format = state("none", "device_format", Some("device_format"), None);
    assert_eq!(
        format.capture_path_line().as_deref(),
        Some(i18n::tr(settings::MIC_CAPTURE_FORMAT).as_str())
    );
    let oom = state("none", "out_of_memory", Some("out_of_memory"), None);
    assert_eq!(
        oom.capture_path_line().as_deref(),
        Some(i18n::tr(settings::MIC_CAPTURE_OUT_OF_MEMORY).as_str())
    );
    let cable = state("cable", "disengaged", None, Some(true));
    assert!(!cable.capture_pane_active());
    assert_eq!(
        cable.microphone_needs_cable_hint(),
        settings::microphone_needs_cable_notice(true)
    );
    let mut outside_apo = SettingsState::new(Settings::default());
    outside_apo.platform = Platform::WINDOWS;
    outside_apo.cable_missing = true;
    assert!(!outside_apo.capture_can_pick_microphone());
    assert_eq!(
        outside_apo.microphone_needs_cable_hint(),
        i18n::tr(crossfx_ui::state::MICROPHONE_NEEDS_CABLE)
    );
}

/// The dialog of the effect's options: every choice there is at once, a device that is set up,
/// and each reason there is nothing to show.
#[test]
fn every_language_fits_the_dialog_of_the_effects_options() {
    use crossfx_core::apo_offers::{
        Consent, DevicePlan, EnhancementsOffer, ExclusiveOffer, Offers, PlanFailure, PlanReading,
        PreviousPort, RawOffer, Side, VendorOffer,
    };
    use crossfx_ui::dialogs::effect_setup::{self, EffectSetupView, SetupNote};

    let device = |listed: bool| DevicePlan {
        guid: "{11111111-1111-4111-8111-111111111111}".to_owned(),
        name: String::new(),
        eligible: listed,
        reason: None,
        listed,
        restart_pending: listed,
        offers: Offers {
            connected: Some(true),
            vendor_effects: Some(VendorOffer {
                present: true,
                mode: listed.then(|| "instead".to_owned()),
                beside: true,
                instead: true,
            }),
            raw: Some(RawOffer {
                on: listed,
                available: true,
                reason: None,
            }),
            enhancements: EnhancementsOffer {
                off: !listed,
                can_turn_on: !listed,
                changed_by_crossfx: listed,
            },
            exclusive: ExclusiveOffer {
                allowed: Some(true),
                blocked_by_crossfx: false,
                available: true,
            },
            previous_port: (!listed).then(|| PreviousPort {
                guid: String::new(),
                name: REAL_SPEAKERS.to_owned(),
            }),
        },
    };
    in_every_language(|code| {
        let mut found = Vec::new();
        for (what, side, reading) in [
            (
                "everything",
                Side::Microphone,
                PlanReading::Device(Box::new(Some(device(false)))),
            ),
            (
                "set up",
                Side::Output,
                PlanReading::Device(Box::new(Some(device(true)))),
            ),
            ("reading", Side::Microphone, PlanReading::Reading),
            (
                "unplugged",
                Side::Microphone,
                PlanReading::Device(Box::new(None)),
            ),
            (
                "old helper",
                Side::Microphone,
                PlanReading::Failed(PlanFailure::OldHelper("1.2.2".to_owned())),
            ),
            (
                "no helper",
                Side::Output,
                PlanReading::Failed(PlanFailure::Missing),
            ),
        ] {
            let mut state = SettingsState::new(Settings::default());
            state.platform = Platform::WINDOWS;
            state.effect_setup = Some(EffectSetupView {
                side,
                name: REAL_SPEAKERS.to_owned(),
                reading,
                ticked: Consent::default(),
                note: Some(SetupNote::Said(i18n::tr(effect_setup::REFUSED_NOTICE))),
            });
            let mut painted = settings_window(&state);
            let title = effect_setup::title(side);
            let at = painted
                .iter()
                .rposition(|p| p.text == title)
                .expect("the dialog is drawn");
            found.extend(problems(
                &format!("{code} effect options {what}"),
                WINDOW_SIZE,
                &painted.split_off(at),
                |p| {
                    !p.elided
                        && p.rect.left() >= p.clip.left() - SLACK
                        && p.rect.right() <= p.clip.right() + SLACK
                        && p.rect.top() < p.clip.bottom()
                },
            ));
        }
        found
    });
}
