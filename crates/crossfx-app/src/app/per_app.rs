//! Per-application presets, the controller's half (`docs/0.4.0-apps.md`, "The local store" and
//! "Core API").
//!
//! Three things meet here:
//!
//! - the **store**, `apps.toml` ([`AppRules`]): what the user chose for each application, and
//!   every application CrossFX has seen play or record, so the Applications list can offer a
//!   preset for a game that is not running;
//! - the **streams** the engine reports, whole, whenever they change
//!   ([`AudioToUi::AppStreams`](crossfx_core::AudioToUi::AppStreams)):
//!   which applications play and record now, and which of them it has moved onto a route;
//! - the **routes** that follow from the store ([`UiToAudio::SetAppRoutes`]): one for every rule
//!   that names a preset of its own its lane's preset store has, whether its application runs or
//!   not, under the rule's own key; and beside them, as entries with no preset, the rules that
//!   follow the lane where one could outrank those ([`AppKey::may_outrank`]). The engine picks each
//!   stream's rule among them the way the store picks among all of its own
//!   ([`AppKey::best_match`]), so a Flatpak Firefox whose own rule follows the lane stays there
//!   although the native Firefox's rule, which names a preset, matches it by its program. The set
//!   is the engine's whatever plays: a route outlives its streams by the engine's idle time, so a
//!   player that closes its stream between two tracks comes back to the same pair, and a new stream
//!   finds its rule without waiting for the app to hear of it.
//!
//! The app resolves a rule to parameters because it owns the preset stores; the engine only runs
//! them. A route is built the way its lane's own snapshot is — the same reading of the preset into
//! controls ([`crossfx_dsp::preset::music_controls`]), the same mapping onto the chain
//! ([`crossfx_dsp::preset::write_music_params`], [`super::apply_microphone_settings`]), and the
//! same things the lane shares with every chain of its kind — so a preset sounds the same on a
//! route as on the lane:
//!
//! - a playback route runs the `.fac`'s five effects and equalizer on the user's band count, with
//!   the speakers' filter width, master gain, balance and volume leveller;
//! - a recording route runs the voice preset with the Settings pane's microphone settings written
//!   over it, and the voice chain it names;
//! - there are none while the power is off: power off takes CrossFX out of the path (U12), and
//!   the engine moves every routed stream back when it is given no routes. They are switched off
//!   first, for the one it keeps under a stream it cannot move ([`App::refresh_app_routes`]);
//! - a system going to sleep silences them with their lane, which is the engine's to do
//!   (`crossfx_audio`'s "Sleep"): a route reads its lane's own mute.
//!
//! A route runs its preset as last **saved** ([`crossfx_preset::Store::load_saved`]): unsaved
//! edits in the window are the lane's, not what the name another application asked for says.
//!
//! The whole set goes to the engine whenever it changes, and only then: a rule changed, a preset a
//! rule names was saved, renamed or deleted, or something every chain shares moved — never because
//! a stream came or went. A preset renamed in the window carries every rule to its new name; one
//! deleted there returns every rule that named it to following the lane, and the window says so
//! once. A rule naming a preset the store does not have — a hand edit, a file removed behind
//! CrossFX's back — follows the lane without being rewritten, so the preset coming back brings the
//! route back; the window says so once a session, when the application plays or records.
//!
//! `app_routed` on the event stream is the engine's word, not the rules': it says where the engine
//! has actually moved an application ([`AppStream::route`]), so a route that could not be made —
//! more presets than a lane runs at once — is never announced as though it had been.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossfx_core::apps::{AppRule, unix_now};
use crossfx_core::messages::{
    AppRoute, AppStream, DspEvent, DspParams, InputDspParams, RouteParams,
};
use crossfx_core::{AppKey, AppPreset, AppRules, DeviceDirection, Effect, Preset, UiToAudio};
use crossfx_preset::input::InputPreset;
use crossfx_ui::dialogs::settings::{AppLane, AppRow};
use crossfx_ui::state::RoutedApp;
use crossfx_ui::state::{
    RULE_BY_APP_JUST_CHANGED, RULE_BY_APP_OVERRIDE_NOTICE, RULE_BY_APP_TOOLTIP,
};

use crossfx_dsp::preset::{MusicLevels, preset_params};

use super::{
    App, LaneControls, PresetVoicing, Refusal, apply_microphone_settings, lane_index, voice_params,
};
use crate::events::AppEvent;
use crossfx_core::i18n::tr_args;

/// How long after a remembered application is seen playing again the store is written.
///
/// Seeing it again changes only its `last_seen`, which decides which of five hundred remembered
/// applications is forgotten first and the order the Applications list shows them in: nothing a
/// few minutes' lag can get wrong. Written on each report, it would be a file replaced every time
/// a browser opens and closes a tab's audio. A new application, a rule chosen and a rule forgotten
/// are written at once, and whatever is still unwritten at exit is written then.
pub(super) const SEEN_SAVE_DELAY: Duration = Duration::from_secs(5 * 60);

/// How long after a write of the store failed it is tried again: a full disk, a quota, a
/// configuration directory remounted read-only for a moment. Until a write succeeds the store stays
/// due, so the timer keeps trying and the way out tries once more.
pub(super) const SAVE_RETRY_DELAY: Duration = Duration::from_secs(30);

/// How long a cold start waits to hear which applications play and record before it keeps a
/// preset named for an application CrossFX does not remember ([`App::hold_app_presets`]). The
/// engine reports every stream within a supervisor tick of meeting it, but reports nothing at all
/// while nothing plays, so the wait cannot be for the report alone.
pub(super) const STREAMS_PATIENCE: Duration = Duration::from_secs(3);

/// The controller's per-application state.
#[derive(Debug, Default)]
pub(super) struct AppPresets {
    /// What the user chose, and every application seen.
    rules: AppRules,
    /// Where the store is written; `None` keeps it in memory — a test, or a run that must not
    /// touch the user's files, as `App::persist` keeps the settings.
    path: Option<PathBuf>,
    /// When the store is due to be written: at once for a change the user made or a new
    /// application, [`SEEN_SAVE_DELAY`] after one seen again, [`SAVE_RETRY_DELAY`] after a write
    /// that failed. `None` while nothing is unwritten.
    save_due: Option<Instant>,
    /// Whether the last write failed, so that the next failure is not logged as loudly and a
    /// success is.
    save_failing: bool,
    /// Every application stream the engine last reported, both lanes, in its order.
    streams: Vec<AppStream>,
    /// What the engine is to know of the rules, lane by lane, each lane in the store's order: every
    /// rule that names a preset its lane's store has and that loads, with that preset as loaded,
    /// and every rule that follows the lane where it could outrank one of those. Rebuilt when the
    /// rules or the preset stores change, and made into routes with the levels of the moment
    /// whenever those move ([`App::refresh_app_routes`]).
    resolved: Vec<Resolved>,
    /// The presets, per lane, a rule named that are there but did not load.
    unloadable: Vec<(DeviceDirection, String)>,
    /// The routes the engine was last given.
    sent: Vec<AppRoute>,
    /// The presets, per lane, a rule named that could not be run — not there, or not readable —
    /// that the window has already said so about this session.
    said: HashSet<(DeviceDirection, String)>,
    /// While a cold start waits to hear which applications play and record: until when
    /// ([`STREAMS_PATIENCE`]).
    holding: Option<Instant>,
    /// The presets named in the meantime for applications CrossFX does not remember, in the order
    /// they were named: `(text, lane, preset)`. An empty preset is a choice to follow the lane,
    /// kept so that it comes after the choices named before it.
    held: Vec<(String, DeviceDirection, String)>,
    /// Per lane and application, the route the engine last reported its streams on, in the order
    /// the engine listed them: what `app_routed` has said.
    routed: Vec<(DeviceDirection, AppKey, String)>,
    /// Every application and lane the engine has reported a stream for since start-up: which
    /// combos the Applications pane gives a row. The store does not say which lanes an
    /// application uses, so one not heard this session gets both.
    used: HashSet<(AppKey, DeviceDirection)>,

    // ---- presets by application on Windows (item 3.6, design S) -----------------------------
    /// The application the engine last said is in force ([`crossfx_core::AudioToUi::AppInForce`]).
    pub(super) rule_wanted: Option<AppKey>,
    /// The application whose own preset is in force in the output lane now (it has a preset that
    /// exists and loaded).
    pub(super) rule_in_force: Option<AppKey>,
    /// A preset picked by hand while a rule is in force: plays until the application gives way
    /// or another takes over; `None` otherwise.
    pub(super) rule_override: Option<String>,
    /// The last automatic switch, and the preset it changed to, for the 3 s refusal of
    /// `--undo_preset` and `--overwrite_preset`.
    pub(super) last_auto_switch: Option<(Instant, String)>,
    /// An automatic switch was refused because stashing the unsaved edits failed; kept until a
    /// rule, the store, the word from the engine or the power changes, or until the edits are
    /// gone or a successful explicit operation/autosave clears the way.
    pub(super) rule_stash_failed: bool,
    /// The rule ended, but the user's own preset could not come back because the unsaved edits of
    /// the one heard could not be stashed: no rule is claimed any more, and the own preset is
    /// loaded as soon as the way is clear. Ends when that happens, when another rule takes the
    /// lane, or when what is heard becomes the user's own by their own hand.
    pub(super) own_preset_due: bool,
    /// The target preset whose load failed automatically, to avoid retrying it every frame.
    pub(super) rule_load_failed: Option<String>,
    /// The 1 s parameter glide in progress after an automatic switch while sound is playing.
    pub(super) glide: Option<ParamGlide>,
    /// Whether the shell says a control is held down (a slider or the equalizer).
    pub(super) ui_held: bool,
    /// Whether the shell says a preset menu, save, rename or delete dialog is open.
    pub(super) ui_dialog: bool,
    /// When a held control, solo or open preset dialog was last active, for the 2 s wait after.
    pub(super) last_ui_block: Option<Instant>,
    /// After an edit, automatic switches wait while the window stays in front and for 2 s after,
    /// ending after 60 s without any input to the window.
    pub(super) tuning_wait: bool,
    /// When the window last received an input event, and when it last lost the focus.
    pub(super) last_window_input: Option<Instant>,
    pub(super) last_focus_lost: Option<Instant>,
}

/// A parameter glide in progress: an automatic switch while sound is playing takes about 1 s in
/// 20 intermediate parameter sets (item 3.6, design S §3.4).
#[derive(Debug, Clone)]
pub(super) struct ParamGlide {
    pub(super) start: DspParams,
    pub(super) target: DspParams,
    pub(super) started: Instant,
    pub(super) last_step: u32,
}

/// How long an automatic switch while sound is playing takes, and in how many steps.
pub(super) const GLIDE_DURATION: Duration = Duration::from_millis(1000);
pub(super) const GLIDE_STEPS: u32 = 20;
/// The time between two parameter sets of the glide.
const GLIDE_STEP: Duration = Duration::from_millis(50);

/// Why an automatic or hand preset load did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PresetLoadError {
    /// Stashing the unsaved edits failed; the preset named is the one whose edits they were.
    SaveFailed(String),
    /// Loading the preset failed.
    Load(String, String),
}

/// Whether two snapshots have different equalizer layouts: another band count or other centre
/// frequencies (the live bands).
pub(super) fn layout_changed(start: &DspParams, target: &DspParams) -> bool {
    start.num_bands != target.num_bands || start.bands().0 != target.bands().0
}

/// Why Overwrite and Undo are refused while the user's own preset is due back: what the command
/// line says just after an automatic switch, naming the application's `preset` still heard.
pub(super) fn own_preset_due_text(preset: &str) -> String {
    tr_args(RULE_BY_APP_JUST_CHANGED, &[preset])
}

/// One step of the glide at `t` in `0.0..=1.0`: effects move straight over the whole second;
/// the equalizer's gains move straight when the layout is the same, or go flat over the first
/// half, change layout at the midpoint and rise over the second half (design S §3.4).
pub(super) fn glide_params(start: &DspParams, target: &DspParams, t: f32) -> DspParams {
    let t = t.clamp(0.0, 1.0);
    let layout_changed = layout_changed(start, target);
    let mut out = *target;
    for effect in Effect::ALL {
        out.set_effect(
            effect,
            start.effect(effect) + (target.effect(effect) - start.effect(effect)) * t,
        );
    }
    if !layout_changed {
        if t >= 1.0 {
            return out;
        }
        // An equalizer that is off keeps its gains in the snapshot, but nobody hears them: such
        // a side is flat for the move, and the equalizer runs until the other side has faded.
        out.eq_on = start.eq_on || target.eq_on;
        let heard = |side: &DspParams, band: usize| {
            if side.eq_on {
                side.band_boost_db[band]
            } else {
                0.0
            }
        };
        let bands = usize::from(target.num_bands);
        for (i, slot) in out.band_boost_db.iter_mut().enumerate().take(bands) {
            let from = heard(start, i);
            *slot = from + (heard(target, i) - from) * t;
        }
        return out;
    }
    out.eq_on = if t < 0.5 { start.eq_on } else { target.eq_on };
    if t < 0.5 {
        let f = t / 0.5;
        out.num_bands = start.num_bands;
        out.band_center_hz = start.band_center_hz;
        out.band_boost_db = start.band_boost_db;
        for slot in out
            .band_boost_db
            .iter_mut()
            .take(usize::from(start.num_bands))
        {
            *slot *= 1.0 - f;
        }
    } else {
        let f = (t - 0.5) / 0.5;
        for slot in out
            .band_boost_db
            .iter_mut()
            .take(usize::from(target.num_bands))
        {
            *slot *= f;
        }
    }
    out
}

impl AppPresets {
    /// The store at `~/.config/crossfx/apps.toml`, written back there.
    pub(super) fn load() -> Self {
        Self::load_from(AppRules::config_path())
    }

    /// The store at `path`, written back there. A file that does not load is moved aside and the
    /// store starts empty ([`AppRules::load_from`]).
    fn load_from(path: PathBuf) -> Self {
        Self {
            rules: AppRules::load_from(&path),
            path: Some(path),
            ..Self::default()
        }
    }
}

/// One rule as the engine is to know it: its lane, its key, and the preset it runs there as its
/// lane's store has it — or `None`, with an empty name, for a rule that follows the lane.
#[derive(Debug, Clone)]
struct Resolved {
    direction: DeviceDirection,
    app: AppKey,
    preset: String,
    source: Option<Source>,
}

/// A preset as its file says, before the levels of the moment are applied.
#[derive(Debug, Clone)]
enum Source {
    Music(Preset),
    Voice(InputPreset),
}

/// Why [`App::set_app_preset`] or [`App::set_named_app_preset`] changed nothing. The text is what
/// the command line prints and a D-Bus caller is answered with: English, as every refusal of the
/// command path is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppRuleRefusal {
    /// The application was named by nothing: no binary, no name, no Flatpak id. No stream could
    /// ever match such a rule.
    NoApplication,
    /// No preset of `direction`'s store is called `name`.
    UnknownPreset {
        direction: DeviceDirection,
        name: String,
    },
}

impl std::fmt::Display for AppRuleRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoApplication => f.write_str("no application was named"),
            Self::UnknownPreset { direction, name } => {
                write!(f, "no {} preset is called {name:?}", direction.key())
            }
        }
    }
}

impl std::error::Error for AppRuleRefusal {}

/// The notice that the applications whose rule named `preset` follow the lane's preset now: the
/// preset was deleted, or is not there to run.
pub(super) fn followed_notice(preset: &str) -> String {
    tr_args(
        "Applications that used %s now follow CrossFX's preset",
        &[preset],
    )
}

/// What [`App::set_named_app_preset`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedAppRule {
    /// The applications the name reached ([`apps_named`]); the one [`unseen_key`] makes of it when
    /// it reached none. Empty when it reached none and there was nothing to choose, or the choice
    /// is held.
    pub apps: Vec<AppKey>,
    /// Whether the name reached no application CrossFX has seen, so that the preset was kept
    /// under [`unseen_key`], or is held until CrossFX has heard which applications run.
    pub unseen: bool,
    /// Whether the choice is held until CrossFX has heard which applications play and record
    /// ([`App::hold_app_presets`]): the name reached no application CrossFX remembers, and one
    /// that runs now may still answer to it.
    pub held: bool,
    /// Whether the store changed.
    pub changed: bool,
}

/// The key a preset named for `text` is kept under when no application CrossFX has seen answers
/// to it: `text` in the identifier it looks like. Each identifier of a rule is compared with the
/// same one of a stream only ([`AppKey::matches`]), so a Flatpak id kept as a program would never
/// reach the Flatpak.
///
/// - A path or a Windows program (`/usr/bin/mpv`, `bf6.exe`) is a program.
/// - A Flatpak id (`com.discordapp.Discord`: three or more parts between dots, each of letters,
///   digits, `_` and `-`, and starting with a letter or `_`) is a Flatpak id.
/// - Text with a space in it (`Battlefield 6`) is the name the application gives itself.
/// - One word (`firefox`, `Discord`) is a program, which is compared without regard to case, as
///   a name is not.
#[must_use]
pub fn unseen_key(text: &str) -> AppKey {
    let text = text.trim();
    let program = text.contains(['/', '\\'])
        || text
            .rsplit_once('.')
            .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("exe"));
    let parts: Vec<&str> = text.split('.').collect();
    let flatpak = parts.len() >= 3
        && parts.iter().all(|part| {
            part.chars()
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        });
    let mut key = AppKey::default();
    let field = if program {
        &mut key.binary
    } else if flatpak {
        &mut key.flatpak
    } else if text.contains(char::is_whitespace) {
        &mut key.name
    } else {
        &mut key.binary
    };
    text.clone_into(field);
    key
}

/// What a key [`unseen_key`] made names, in words for the command line's note and the log: `the
/// program "bf6.exe"`, `the Flatpak "com.discordapp.Discord"`, `the application called
/// "Battlefield 6"`.
#[must_use]
pub fn unseen_description(key: &AppKey) -> String {
    if !key.flatpak.trim().is_empty() {
        format!("the Flatpak {:?}", key.flatpak.trim())
    } else if !key.binary.trim().is_empty() {
        format!("the program {:?}", key.binary.trim())
    } else {
        format!("the application called {:?}", key.name.trim())
    }
}

/// One remembered application as the lists show it: its rule, and what its streams are doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListedApp<'a> {
    /// The rule's place in the store.
    pub index: usize,
    pub rule: &'a AppRule,
    /// Per lane, output first: whether a stream the rule answers for plays or records now.
    pub running: [bool; 2],
    /// Per lane: the preset of the route the engine has moved those streams onto, `None` while
    /// they are on the lane's own chain.
    pub routed: [Option<&'a str>; 2],
}

impl ListedApp<'_> {
    /// Whether it plays or records now.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.contains(&true)
    }
}

/// Every rule of `rules`, in the order Settings ▸ Applications and `--list-apps` show them: the
/// ones some stream of `streams` answers to ([`AppRules::rule`]) first, by name, then the rest,
/// the most recently seen first, then by name.
#[must_use]
pub fn list_apps<'a>(rules: &'a AppRules, streams: &'a [AppStream]) -> Vec<ListedApp<'a>> {
    let mut listed: Vec<ListedApp<'a>> = rules
        .apps
        .iter()
        .enumerate()
        .map(|(index, rule)| ListedApp {
            index,
            rule,
            running: [false; 2],
            routed: [None; 2],
        })
        .collect();
    for stream in streams {
        if let Some(index) = stream
            .app
            .best_match(rules.apps.iter().map(|rule| &rule.key))
        {
            let lane = lane_index(stream.direction);
            let entry = &mut listed[index];
            entry.running[lane] = true;
            if entry.routed[lane].is_none() {
                entry.routed[lane] = stream.route.as_deref();
            }
        }
    }
    listed.sort_by(|a, b| {
        let by_name = || {
            let name = |listed: &ListedApp<'_>| listed.rule.key.display().to_lowercase();
            name(a).cmp(&name(b))
        };
        b.is_running().cmp(&a.is_running()).then_with(|| {
            if a.is_running() {
                by_name()
            } else {
                b.rule.last_seen.cmp(&a.rule.last_seen).then_with(by_name)
            }
        })
    });
    listed
}

/// The applications `text` names, the way `--app-preset` and D-Bus's `SetAppPreset` take one: by
/// its Flatpak id, else by its program, else by its name, each without regard to case or
/// surrounding whitespace, and the first of the three that answers decides. A program is compared
/// by its last path component on both sides, as the store compares it.
///
/// The store is asked first, and every rule that answers is named, in the store's order, not only
/// the first: `firefox` names both a native and a Flatpak Firefox when both have a rule, and the
/// Flatpak id tells them apart. Only when no rule answers are the streams playing and recording
/// now asked, in the engine's order: an application a rule covers under other identifiers — a
/// Flatpak Firefox the rule written for the native one covers — is still reached by its own.
/// Empty when nothing answers.
#[must_use]
pub fn apps_named(rules: &AppRules, streams: &[AppStream], text: &str) -> Vec<AppKey> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let fields: [fn(&AppKey) -> &str; 3] = [
        |key| key.flatpak.trim(),
        |key| basename(&key.binary),
        |key| key.name.trim(),
    ];
    let wanted = [text, basename(text), text];
    let answering = |keys: &[&AppKey]| {
        for (field, wanted) in fields.into_iter().zip(wanted) {
            let mut named: Vec<AppKey> = Vec::new();
            for &key in keys {
                let value = field(key);
                if !value.is_empty() && same_ignoring_case(value, wanted) && !named.contains(key) {
                    named.push(key.clone());
                }
            }
            if !named.is_empty() {
                return named;
            }
        }
        Vec::new()
    };
    let from_rules = answering(&rules.apps.iter().map(|rule| &rule.key).collect::<Vec<_>>());
    if !from_rules.is_empty() {
        return from_rules;
    }
    answering(&streams.iter().map(|stream| &stream.app).collect::<Vec<_>>())
}

/// A program's last path component, trimmed: `/usr/lib/firefox/firefox` and `C:\Games\bf6.exe`
/// are `firefox` and `bf6.exe`, as the store reads them.
fn basename(program: &str) -> &str {
    program
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim()
}

/// Whether the two are the same text in any case, character by character — which also gets a
/// localised Windows game's non-ASCII program right.
fn same_ignoring_case(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

/// Whether two texts given to [`apps_named`] name the same application there: the same text, or
/// the same program by its last path component, each without regard to case or surrounding
/// whitespace. A text with no last component (`/`) names no program, so it is the same only as
/// itself.
fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if same_ignoring_case(a, b) {
        return true;
    }
    let (program_a, program_b) = (basename(a), basename(b));
    !program_a.is_empty() && same_ignoring_case(program_a, program_b)
}

/// Whether two keys name the same application: identical, or matching as [`AppKey::matches`]
/// does (the same binary when a later `FileDescription` changed the name, for instance).
fn same_app(a: &AppKey, b: &AppKey) -> bool {
    a == b || a.matches(b)
}

/// `route` as it was, with the power off in its parameters: what a route the engine keeps once no
/// rule names it goes on running ([`App::refresh_app_routes`]).
fn switched_off(mut route: AppRoute) -> AppRoute {
    match &mut route.params {
        RouteParams::Output(params) => params.power = false,
        RouteParams::Input(params) => params.power = false,
    }
    route
}

// =============================================================================================
// What the window, the command line and D-Bus read and change
// =============================================================================================

impl App {
    /// The store: every remembered application and what was chosen for it.
    #[must_use]
    pub fn app_rules(&self) -> &AppRules {
        &self.apps.rules
    }

    /// Replace the remembered application rules for a test that builds them directly.
    #[cfg(test)]
    pub(super) fn replace_app_rules_for_tests(&mut self, rules: AppRules) {
        self.apps.rules = rules;
    }

    /// Every application stream the engine last reported, both lanes, each with the route it is
    /// on.
    #[must_use]
    pub fn app_streams(&self) -> &[AppStream] {
        &self.apps.streams
    }

    /// The applications playing (`Output`) or recording (`Input`) now, each once, in the order
    /// the engine listed them.
    #[must_use]
    pub fn running_apps(&self, direction: DeviceDirection) -> Vec<&AppKey> {
        let mut running: Vec<&AppKey> = Vec::new();
        for stream in &self.apps.streams {
            if stream.direction == direction && !running.contains(&&stream.app) {
                running.push(&stream.app);
            }
        }
        running
    }

    /// Whether the application `app` names plays or records now: a stream whose rule is the one
    /// `app`'s is, or — for an application no rule covers — a stream `app` matches.
    #[must_use]
    pub fn app_is_running(&self, app: &AppKey) -> bool {
        let rules = &self.apps.rules;
        match rules.rule(app) {
            Some(rule) => self.apps.streams.iter().any(|stream| {
                rules
                    .rule(&stream.app)
                    .is_some_and(|own| std::ptr::eq(own, rule))
            }),
            None => self
                .apps
                .streams
                .iter()
                .any(|stream| stream.app.matches(app)),
        }
    }

    /// What the rule for `app` says for `direction`, measured against the presets that lane's
    /// store has now.
    #[must_use]
    pub fn app_preset(&self, app: &AppKey, direction: DeviceDirection) -> AppPreset<'_> {
        self.apps
            .rules
            .resolve(app, direction, |name| self.lane_has_preset(direction, name))
    }

    /// The routes the engine was last given ([`UiToAudio::SetAppRoutes`]).
    #[must_use]
    pub fn app_routes(&self) -> &[AppRoute] {
        &self.apps.sent
    }

    /// Settings ▸ Applications: a row per remembered application, in [`list_apps`]' order — the
    /// ones playing or recording now first, by name, then the rest, the most recently seen first.
    ///
    /// A row is a rule of the store, and a running one is a rule some stream answers to
    /// ([`AppRules::rule`]), so a general rule — one for every program called `Discord` — is one
    /// row however many programs it covers, as it is one choice. A row whose application has
    /// played or recorded this session has a combo for every lane it was heard on and every lane
    /// it has a preset of its own on. One not heard this session — remembered from an earlier one,
    /// or named from the command line — has both: the store does not say which lanes it uses, and
    /// a preset chosen for one lane says nothing about the other, so choosing one neither takes
    /// the other combo away nor moves the rows below under the pointer.
    #[must_use]
    pub fn app_rows(&self) -> Vec<AppRow> {
        let rules = &self.apps.rules;
        // Which lanes each rule's applications were heard on this session.
        let mut used = vec![[false; 2]; rules.apps.len()];
        for (app, direction) in &self.apps.used {
            if let Some(index) = app.best_match(rules.apps.iter().map(|rule| &rule.key)) {
                used[index][lane_index(*direction)] = true;
            }
        }

        list_apps(rules, &self.apps.streams)
            .into_iter()
            .map(|listed| {
                let rule = listed.rule;
                let heard = |direction: DeviceDirection| {
                    listed.running[lane_index(direction)]
                        || used[listed.index][lane_index(direction)]
                };
                let known = DeviceDirection::ALL.into_iter().any(heard);
                // On Windows there is one output combo per application (design S §6); the
                // microphone lane has no rules there, and an input rule in the store stays unused.
                let lanes: Vec<DeviceDirection> = if !crossfx_core::PLATFORM.app_presets_at_once {
                    vec![DeviceDirection::Output]
                } else {
                    DeviceDirection::ALL
                        .into_iter()
                        .filter(|&direction| {
                            !known || heard(direction) || rule.has_preset(direction)
                        })
                        .collect()
                };
                let in_force =
                    self.apps.rule_in_force.as_ref().is_some_and(|key| {
                        rules.rule(key).is_some_and(|own| std::ptr::eq(own, rule))
                    });
                // On Windows an input rule stays in the store unused and has no combo; it is
                // still a rule the ✕ can forget, even when the application is running.
                let hidden_input_rule = !crossfx_core::PLATFORM.app_presets_at_once
                    && rule.has_preset(DeviceDirection::Input);
                AppRow {
                    app: rule.key.clone(),
                    name: rule.key.display().to_owned(),
                    running: listed.is_running(),
                    in_force,
                    hidden_input_rule,
                    lanes: lanes
                        .into_iter()
                        .map(|direction| AppLane {
                            direction,
                            // As written: a name the lane's store does not carry exactly is one
                            // the application does not run, and the pane shows it dimmed.
                            preset: rule
                                .has_preset(direction)
                                .then(|| rule.preset(direction).to_owned()),
                        })
                        .collect(),
                }
            })
            .collect()
    }

    /// The applications `text` names, the way the command line and D-Bus name one:
    /// [`apps_named`] over the store and the streams playing and recording now.
    #[must_use]
    pub fn apps_named(&self, text: &str) -> Vec<AppKey> {
        apps_named(&self.apps.rules, &self.apps.streams, text)
    }

    /// `--app-preset TEXT=PRESET` and D-Bus's `SetAppPreset`: choose the preset the applications
    /// `text` names run through in `direction` — `None` or a blank name to follow the lane's
    /// preset — and say so to the engine at once for the ones running.
    ///
    /// Each application [`App::apps_named`] finds for `text` gets it as the Settings pane gives it
    /// ([`AppRules::upsert`]): a rule's own key changes that rule, and a running application's
    /// key found only among the streams gets a rule of its own beside the one that covered it.
    /// When `text` names nothing, a rule is added for `text` as the identifier it looks like
    /// ([`unseen_key`]) — except to follow the lane, which an application with no rule does
    /// already. While a cold start waits to hear which applications play and record
    /// ([`App::hold_app_presets`]), such a choice is held instead, and made once it has — and so
    /// is a choice to follow the lane that comes after a held one, which the held one must not
    /// outlive. A held choice is dropped when a later one names the same application in the same
    /// lane, however its text differs in case, surrounding whitespace or path.
    /// The store is written at once when it changed.
    ///
    /// # Errors
    ///
    /// A blank `text` (or one that is only a path's separators), and a preset `direction`'s store
    /// does not have, are refused and change nothing — not even a rule added for an application
    /// CrossFX has not seen.
    pub fn set_named_app_preset(
        &mut self,
        text: &str,
        direction: DeviceDirection,
        preset: Option<&str>,
    ) -> Result<NamedAppRule, AppRuleRefusal> {
        let text = text.trim();
        if text.is_empty() {
            return Err(AppRuleRefusal::NoApplication);
        }
        let preset = preset.map_or("", str::trim);
        if !preset.is_empty() && !self.lane_has_preset(direction, preset) {
            return Err(AppRuleRefusal::UnknownPreset {
                direction,
                name: preset.to_owned(),
            });
        }
        let mut apps = self.apps_named(text);
        let unseen = apps.is_empty();
        if unseen {
            let kept = unseen_key(text);
            // `/` names no program: its last component is empty, and no stream could match it.
            if kept.is_empty() {
                return Err(AppRuleRefusal::NoApplication);
            }
            self.drop_held_for(text, direction);
            let holding = self.apps.holding.is_some();
            let held = !preset.is_empty() && holding;
            // To follow the lane takes back what is held in its lane before it, so it is held too
            // and made after those; with nothing held there is nothing to take back.
            if held
                || (holding
                    && self
                        .apps
                        .held
                        .iter()
                        .any(|(_, held_direction, _)| *held_direction == direction))
            {
                self.apps
                    .held
                    .push((text.to_owned(), direction, preset.to_owned()));
            }
            if preset.is_empty() || held {
                return Ok(NamedAppRule {
                    apps,
                    unseen,
                    held,
                    changed: false,
                });
            }
            apps.push(kept);
        } else {
            self.drop_held_for(text, direction);
        }
        // A rule's key is that rule's own best match, so its upsert changes it in place; the
        // others each add the one rule of their own.
        let now = unix_now();
        let mut changed = false;
        for app in &apps {
            changed |= self.apps.rules.upsert(app, direction, preset, now);
        }
        if changed {
            self.save_app_rules();
            self.rule_choices_changed(direction, &apps, now);
            self.app_presets_changed();
            self.tend_app_rule_explicit(Instant::now());
        }
        Ok(NamedAppRule {
            apps,
            unseen,
            held: false,
            changed,
        })
    }

    /// A rule changed for `apps` in `direction`: on Windows a rule in force for one of them ends
    /// its hand pick at once (design S §4).
    fn rule_choices_changed(&mut self, direction: DeviceDirection, apps: &[AppKey], _now: u64) {
        if direction != DeviceDirection::Output {
            return;
        }
        if let Some(active) = self.apps.rule_in_force.as_ref()
            && apps.iter().any(|app| same_app(app, active))
        {
            self.apps.rule_override = None;
        }
    }

    /// A choice for `text` in `direction` that is accepted takes the place of the ones held for
    /// the same name in the same lane before it: they are dropped, not made and then taken back.
    /// The same name is the one [`apps_named`] reads: `BF6.EXE`, `bf6.exe` and `C:\Games\bf6.exe`
    /// are one program, so a later choice for any of them replaces a held one for another.
    fn drop_held_for(&mut self, text: &str, direction: DeviceDirection) {
        self.apps.held.retain(|(held_text, held_direction, _)| {
            *held_direction != direction || !same_name(held_text, text)
        });
    }

    /// Hold every preset [`App::set_named_app_preset`] is given for an application CrossFX does
    /// not remember until the engine has said which applications play and record: what a cold
    /// start does before it runs the command line's `--app-preset` and `--app-input-preset`,
    /// since those run before any stream is known. An application that plays now under a name the
    /// store does not know — a Firefox started before CrossFX, whose program is `firefox-bin`,
    /// named `Firefox` — is then reached through its streams, as a running CrossFX reaches it,
    /// rather than given a rule that guesses at its identifiers ([`unseen_key`]).
    ///
    /// The wait ends with the engine's first report of the streams, or `STREAMS_PATIENCE` after
    /// this call, since nothing is reported while nothing plays, or on the way out; what was held
    /// is chosen then, and the log says what became of it. Nothing is held without an engine,
    /// which reports nothing.
    pub fn hold_app_presets(&mut self) {
        if self.engine.is_some() {
            self.apps.holding = Some(Instant::now() + STREAMS_PATIENCE);
        }
    }

    /// The wait [`App::hold_app_presets`] began is over: choose what was held, in the order it was
    /// named.
    fn release_held_app_presets(&mut self) {
        if self.apps.holding.take().is_none() {
            return;
        }
        for (text, direction, preset) in std::mem::take(&mut self.apps.held) {
            match self.set_named_app_preset(&text, direction, Some(&preset)) {
                Ok(_) if preset.is_empty() => {
                    log::info!("{text:?} follows the lane's preset, as named last");
                }
                Ok(done) if done.unseen => log::info!(
                    "no application CrossFX knows or hears is called {text:?}: {preset} is kept \
                     for {}",
                    done.apps
                        .first()
                        .map_or_else(|| format!("{text:?}"), unseen_description)
                ),
                Ok(done) => log::info!(
                    "{preset} chosen for {}",
                    done.apps
                        .iter()
                        .map(|app| app.display().to_owned())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Err(refusal) => log::warn!("{text}={preset} is not chosen: {refusal}"),
            }
        }
    }

    /// Choose the preset the application `app` names runs through in `direction` — `None` or a
    /// blank name to follow the lane's preset — and say so to the engine at once when the
    /// application is running. Returns whether the store changed; it is written at once.
    ///
    /// The rule changed is the application's own ([`AppRules::upsert`]): a rule written for every
    /// program of that name stays as it is, and one of the application's own is added beside it.
    ///
    /// # Errors
    ///
    /// A key with no identifier, and a preset `direction`'s store does not have, are refused and
    /// change nothing.
    pub fn set_app_preset(
        &mut self,
        app: &AppKey,
        direction: DeviceDirection,
        preset: Option<&str>,
    ) -> Result<bool, AppRuleRefusal> {
        if app.is_empty() {
            return Err(AppRuleRefusal::NoApplication);
        }
        let preset = preset.map_or("", str::trim);
        if !preset.is_empty() && !self.lane_has_preset(direction, preset) {
            return Err(AppRuleRefusal::UnknownPreset {
                direction,
                name: preset.to_owned(),
            });
        }
        let changed = self.apps.rules.upsert(app, direction, preset, unix_now());
        if changed {
            self.save_app_rules();
            self.rule_choices_changed(direction, std::slice::from_ref(app), 0);
            self.app_presets_changed();
            self.tend_app_rule_explicit(Instant::now());
        }
        Ok(changed)
    }

    /// Forget the rule for the application `app` names — the ✕ on its row. Returns whether one
    /// was forgotten; the store is written at once.
    ///
    /// An application that is playing or recording now is still one CrossFX has seen, so it is
    /// remembered again at once, following both lanes: forgetting a running application takes its
    /// presets away, and it stays in the list as it came in.
    pub fn forget_app(&mut self, app: &AppKey) -> bool {
        if !self.apps.rules.forget(app) {
            return false;
        }
        let now = unix_now();
        for stream in &self.apps.streams {
            self.apps.rules.seen(&stream.app, now);
        }
        if let Some(active) = self.apps.rule_in_force.as_ref()
            && same_app(app, active)
        {
            self.apps.rule_override = None;
        }
        self.save_app_rules();
        self.app_presets_changed();
        self.tend_app_rule_explicit(Instant::now());
        true
    }

    /// Read the store from `path` and write it back there, instead of keeping it in memory — the
    /// tests' way to a store on disk that is not the user's.
    #[doc(hidden)]
    pub fn use_app_rules_file_for_tests(&mut self, path: PathBuf) {
        self.apps = AppPresets::load_from(path);
        self.app_presets_changed();
    }
}

// =============================================================================================
// The controller's side: streams in, routes out
// =============================================================================================

impl App {
    /// The engine's list of every application stream, in full ([`AudioToUi::AppStreams`]).
    ///
    /// Every application in it that the store does not know is remembered, following both lanes;
    /// one it knows is marked seen now, and written a while later ([`SEEN_SAVE_DELAY`]). What the
    /// engine says it moved is said on the event stream, and a rule of a running application that
    /// names a preset that cannot run is said once a session. The routes are worked out again only
    /// when the rules changed — a new application's rule may outrank one that names a preset — and
    /// never because a stream came or went: the engine has every rule already. The first report
    /// ends a cold start's wait for the streams ([`App::hold_app_presets`]).
    ///
    /// [`AudioToUi::AppStreams`]: crossfx_core::AudioToUi::AppStreams
    pub(super) fn adopt_app_streams(&mut self, streams: Vec<AppStream>) {
        let now = unix_now();
        let mut new_application = false;
        let mut seen_again = false;
        let mut identity_changed = false;
        for stream in &streams {
            self.apps
                .used
                .insert((stream.app.clone(), stream.direction));
            let known = self.apps.rules.rule(&stream.app).is_some();
            let outcome = if crossfx_core::PLATFORM.app_presets_at_once {
                crossfx_core::apps::SeenWithDescription {
                    changed: self.apps.rules.seen(&stream.app, now),
                    identity_changed: false,
                }
            } else {
                self.apps.rules.seen_with_description(&stream.app, now)
            };
            if outcome.changed {
                if outcome.identity_changed {
                    identity_changed = true;
                } else if known {
                    seen_again = true;
                } else {
                    new_application = true;
                }
            }
        }
        self.apps.streams = streams;
        if identity_changed {
            // A provisionally named rule adopted its executable's description (or a provisional
            // fallback rule was dropped for a general one): the stored keys and routes change at
            // once, not after the five-minute "seen again" delay.
            self.sync_rule_keys();
            self.note_app_routes();
            self.save_app_rules();
            self.resolve_app_routes();
            self.refresh_app_routes();
            self.refresh_rule_ui();
        } else {
            self.note_app_routes();
        }
        if new_application {
            self.save_app_rules();
            self.resolve_app_routes();
            self.refresh_app_routes();
        } else if seen_again {
            self.apps
                .save_due
                .get_or_insert_with(|| Instant::now() + SEEN_SAVE_DELAY);
        }
        self.release_held_app_presets();
        self.say_app_route_trouble();
    }

    /// A preset store changed — a preset saved, imported, reset or written by the calibration —
    /// or the rules did: every rule's preset is read again and the routes that follow sent if they
    /// changed.
    pub(super) fn app_presets_changed(&mut self) {
        self.apps.rule_stash_failed = false;
        self.apps.rule_load_failed = None;
        self.resolve_app_routes();
        self.refresh_app_routes();
        self.say_app_route_trouble();
    }

    /// `lane`'s preset `old` is called `new` now: every rule that named it follows it there.
    pub(super) fn app_preset_renamed(&mut self, lane: DeviceDirection, old: &str, new: &str) {
        if self.apps.rules.rename_preset(lane, old, new) > 0 {
            self.save_app_rules();
        }
        self.app_presets_changed();
    }

    /// `lane`'s preset `name` was deleted: every rule that named it follows the lane's preset from
    /// now on. Returns whether any did, for the caller's one notice ([`followed_notice`]).
    ///
    /// A user preset that shadowed a factory one of the same name leaves that one in its place:
    /// the rules still name a preset, and run it.
    pub(super) fn app_preset_deleted(&mut self, lane: DeviceDirection, name: &str) -> bool {
        let followed =
            !self.lane_has_preset(lane, name) && self.apps.rules.rename_preset(lane, name, "") > 0;
        if followed {
            self.save_app_rules();
        }
        self.app_presets_changed();
        followed
    }

    /// Make the routes from what is resolved and the levels of the moment, and send them when
    /// they differ from what the engine was last given. Cheap when nothing changed, since it runs
    /// after every snapshot the window publishes ([`App::sync_params_from_state`]): what was sent
    /// is compared entry by entry, and a new set is built only when one differs.
    ///
    /// They go in the order they were resolved in — lane by lane, each lane in the store's order —
    /// since that order breaks a tie between two rules that match a stream as strongly, for the
    /// engine as for the store. A rule that follows the lane carries an empty preset and a snapshot
    /// of its lane's kind that nothing runs.
    ///
    /// While the power is off the engine is given no routes at all, whatever is resolved: power
    /// off takes CrossFX out of the path (U12), and a route is a path through CrossFX too. The
    /// engine moves every routed stream back — it deletes the `target.object` keys it wrote — so
    /// a game with a preset of its own follows the system's default device like everything else,
    /// and a stream that starts meanwhile is moved nowhere. The rules and what they resolve to
    /// are kept, and the power coming back on sends them again.
    ///
    /// Not every route goes with its rules: the engine keeps one that a stream it cannot move
    /// still plays or records through — pinned to the route's node, or anchored there by
    /// WirePlumber — until that stream has left, running the parameters it was last sent. So the
    /// routes as they were go first with the power off in them, and only then none: what stays
    /// runs the way the lane does, not the preset's effects under a switch that says `Off`. The
    /// power coming back on names the preset again, which gives such a route the preset as it is
    /// then.
    pub(super) fn refresh_app_routes(&mut self) {
        let wanted: &[Resolved] = if self.state.power {
            &self.apps.resolved
        } else {
            &[]
        };
        let unchanged = wanted.len() == self.apps.sent.len()
            && wanted.iter().zip(&self.apps.sent).all(|(resolved, sent)| {
                let (params, chain) = self.route_payload(resolved);
                sent.direction == resolved.direction
                    && sent.app == resolved.app
                    && sent.preset == resolved.preset
                    && sent.params == params
                    && sent.chain == chain
            });
        if unchanged {
            return;
        }
        if !self.state.power && !self.apps.sent.is_empty() {
            let bypassed = self.apps.sent.iter().cloned().map(switched_off).collect();
            self.send(UiToAudio::SetAppRoutes(bypassed));
        }
        let routes: Vec<AppRoute> = wanted
            .iter()
            .map(|resolved| {
                let (params, chain) = self.route_payload(resolved);
                AppRoute {
                    direction: resolved.direction,
                    app: resolved.app.clone(),
                    preset: resolved.preset.clone(),
                    params,
                    chain: chain.to_owned(),
                }
            })
            .collect();
        self.apps.sent.clone_from(&routes);
        self.send(UiToAudio::SetAppRoutes(routes));
    }

    /// The parameters and the voice chain of one resolved rule, with the levels of the moment.
    fn route_payload<'a>(&self, resolved: &'a Resolved) -> (RouteParams, &'a str) {
        match &resolved.source {
            Some(Source::Music(preset)) => {
                (RouteParams::Output(self.music_route_params(preset)), "")
            }
            Some(Source::Voice(preset)) => (
                RouteParams::Input(self.voice_route_params(preset)),
                preset.chain.as_str(),
            ),
            None => (
                match resolved.direction {
                    DeviceDirection::Output => RouteParams::Output(DspParams::default()),
                    DeviceDirection::Input => RouteParams::Input(InputDspParams::default()),
                },
                "",
            ),
        }
    }

    /// When the store next has something to do: be written, or stop waiting for the streams
    /// ([`App::hold_app_presets`]).
    pub(super) fn app_rules_due(&self) -> Option<Instant> {
        self.apps
            .save_due
            .into_iter()
            .chain(self.apps.holding)
            .min()
    }

    /// Do what is due by `now`: stop waiting for the streams, and write the store.
    pub(super) fn app_rules_tick(&mut self, now: Instant) {
        if self.apps.holding.is_some_and(|until| until <= now) {
            self.release_held_app_presets();
        }
        if self.apps.save_due.is_some_and(|due| due <= now) {
            self.save_app_rules();
        }
    }

    /// On the way out: what was held is chosen, what is running now was seen now, and whatever is
    /// unwritten is written — a write that failed earlier included.
    pub(super) fn save_app_rules_on_exit(&mut self) {
        self.release_held_app_presets();
        let now = unix_now();
        let mut unwritten = self.apps.save_due.is_some();
        for stream in &self.apps.streams {
            unwritten |= self.apps.rules.seen(&stream.app, now);
        }
        if unwritten {
            self.save_app_rules();
        }
    }

    /// Write the store now. The choices are in force for this run whether or not it is written; a
    /// write that fails leaves the store due [`SAVE_RETRY_DELAY`] later, so the timer tries again
    /// and the way out does too, and a choice made while the disk was full is not lost to a
    /// restart that nothing else wrote before. The first failure is a warning, the ones after it
    /// are not, and the write that succeeds again says so.
    fn save_app_rules(&mut self) {
        self.apps.save_due = None;
        let Some(path) = self.apps.path.clone() else {
            return;
        };
        let path = path.as_path();
        match self.apps.rules.save_to(path) {
            Ok(()) => {
                if std::mem::take(&mut self.apps.save_failing) {
                    log::info!("saved {} after all", path.display());
                }
            }
            Err(err) => {
                if std::mem::replace(&mut self.apps.save_failing, true) {
                    log::debug!("still could not save {}: {err}", path.display());
                } else {
                    log::warn!(
                        "could not save {}: {err}; trying again every {} s",
                        path.display(),
                        SAVE_RETRY_DELAY.as_secs()
                    );
                }
                self.save_failed(path, &err);
                self.apps.save_due = Some(Instant::now() + SAVE_RETRY_DELAY);
            }
        }
    }

    /// Work out what the engine is to know of the rules ([`AppPresets::resolved`]), reading each
    /// preset a rule names once.
    ///
    /// Every rule that names a preset its lane's store has and that loads goes, whether its
    /// application runs or not. A rule that follows the lane — by choice, or because the preset it
    /// names is not there or does not load — goes too, with no preset, where it could outrank one
    /// of those ([`AppKey::may_outrank`]): left out, a stream it answers for would be matched by
    /// the more general rule instead. The rest are left out, so the set stays as small as the
    /// presets chosen, however many applications the store remembers.
    fn resolve_app_routes(&mut self) {
        let mut loaded: Vec<(DeviceDirection, &str, Option<Source>)> = Vec::new();
        let mut unloadable: Vec<(DeviceDirection, String)> = Vec::new();
        let mut resolved = Vec::new();
        for lane in DeviceDirection::ALL {
            // Per rule, in the store's order: the preset it runs on this lane, `None` to follow.
            let mut runs: Vec<(&AppRule, Option<(&str, Source)>)> = Vec::new();
            for rule in &self.apps.rules.apps {
                let name = rule.preset(lane);
                let source = if !rule.has_preset(lane) || !self.lane_has_preset(lane, name) {
                    None
                } else if let Some((.., source)) = loaded
                    .iter()
                    .find(|(direction, preset, _)| *direction == lane && *preset == name)
                {
                    source.clone()
                } else {
                    let source = match self.load_route_preset(lane, name) {
                        Ok(source) => Some(source),
                        Err(err) => {
                            log::warn!("{name} could not be loaded for an application: {err}");
                            unloadable.push((lane, name.to_owned()));
                            None
                        }
                    };
                    loaded.push((lane, name, source.clone()));
                    source
                };
                runs.push((rule, source.map(|source| (name, source))));
            }
            let needed: Vec<bool> = runs
                .iter()
                .map(|(rule, preset)| {
                    preset.is_some()
                        || runs.iter().any(|(other, preset)| {
                            preset.is_some() && rule.key.may_outrank(&other.key)
                        })
                })
                .collect();
            for ((rule, preset), needed) in runs.into_iter().zip(needed) {
                if !needed {
                    continue;
                }
                let (preset, source) = match preset {
                    Some((name, source)) => (name.to_owned(), Some(source)),
                    None => (String::new(), None),
                };
                resolved.push(Resolved {
                    direction: lane,
                    app: rule.key.clone(),
                    preset,
                    source,
                });
            }
        }
        self.apps.resolved = resolved;
        self.apps.unloadable = unloadable;
    }

    /// Say, once a session per lane and preset, that an application playing or recording now has
    /// a rule naming a preset it cannot run — one that is not there, or that does not load — and
    /// follows the lane instead.
    fn say_app_route_trouble(&mut self) {
        let mut trouble: Vec<(DeviceDirection, String, String)> = Vec::new();
        for stream in &self.apps.streams {
            let lane = stream.direction;
            let notice = match self.app_preset(&stream.app, lane) {
                AppPreset::Missing(name) => (name, followed_notice(name)),
                AppPreset::Preset(name)
                    if self
                        .apps
                        .unloadable
                        .iter()
                        .any(|(direction, preset)| *direction == lane && preset == name) =>
                {
                    (name, tr_args("Could not load %s", &[name]))
                }
                AppPreset::Preset(_) | AppPreset::Follow => continue,
            };
            trouble.push((lane, notice.0.to_owned(), notice.1));
        }
        for (lane, preset, notice) in trouble {
            if self.apps.said.insert((lane, preset)) {
                self.raise_notice(notice);
            }
        }
    }

    /// `lane`'s preset `name` as last saved.
    fn load_route_preset(&self, lane: DeviceDirection, name: &str) -> Result<Source, String> {
        match lane {
            DeviceDirection::Output => self
                .presets
                .load_saved(name)
                .map(Source::Music)
                .map_err(|err| err.to_string()),
            DeviceDirection::Input => self
                .voice_presets
                .load_saved(name)
                .map(Source::Voice)
                .map_err(|err| err.to_string()),
        }
    }

    /// A music preset as a playback route runs it: read into controls on the ladder of the user's
    /// band count, with the speakers' levels, as the output lane's own snapshot is built — the
    /// shared [`preset_params`], which the bit-exactness harness and the offline renderers use too.
    ///
    /// The ladder is the engine's own for the band count, in the DSP the level of «Like the
    /// original FxSound LLC» plays ([`MusicLevels::ladder`]). The lane fits a preset of another
    /// count onto the centres its window holds at that moment, which are the same ones unless the
    /// preset showing moved a band's frequency; a route does not hang on what the window happens to
    /// show.
    fn music_route_params(&self, preset: &Preset) -> DspParams {
        let count = (self.settings.num_bands as usize).clamp(1, crossfx_core::eq::MAX_BANDS);
        let levels = MusicLevels::of(&self.settings);
        let mut params = preset_params(preset, &levels.ladder(count), levels);
        // On, since routes are sent only while it is ([`App::refresh_app_routes`]); said all the
        // same, so a route never runs a power the lane does not.
        params.power = self.state.power;
        // A route never plays the Slowed + Reverb Hall (item 3.10, design §4.5): `preset_params`
        // starts from the default `Off` already, and this keeps it so whatever it does later. The
        // engine builds a route's chain without the Hall too (`lane_dsp::route`).
        params.mode_reverb = crossfx_core::ModeReverb::Off;
        params
    }

    /// A voice preset as a recording route runs it: its own parameters with the Settings pane's
    /// microphone settings written over them, as the input lane's own snapshot is built.
    fn voice_route_params(&self, preset: &InputPreset) -> InputDspParams {
        let mut params = voice_params(preset);
        let voicing = PresetVoicing::of(&params);
        apply_microphone_settings(&mut params, &voicing, &self.settings);
        params.power = self.state.power;
        params
    }

    /// Say, for every application whose streams the engine has moved onto a route or off one
    /// since its last report, where they are now ([`AppEvent::AppRouted`]). An application that
    /// has gone while routed is back on nothing, and says so the same way. On Windows, where
    /// there are no routes, `app_routed` means "this application's preset is in force".
    fn note_app_routes(&mut self) {
        let mut now: Vec<(DeviceDirection, AppKey, String)> = Vec::new();
        if !crossfx_core::PLATFORM.app_presets_at_once {
            if let Some(app) = self.apps.rule_in_force.as_ref()
                && let Some(preset) = self.apps.rules.preset_for(app, DeviceDirection::Output)
            {
                now.push((DeviceDirection::Output, app.clone(), preset.to_owned()));
            }
        } else {
            for stream in &self.apps.streams {
                if let Some(preset) = &stream.route
                    && !now.iter().any(|(direction, app, _)| {
                        *direction == stream.direction && *app == stream.app
                    })
                {
                    now.push((stream.direction, stream.app.clone(), preset.clone()));
                }
            }
        }
        // On Windows `routed_apps` would be a Linux-style list of routes; the one rule in force
        // shows in the preset box and its W3 tooltip instead.
        self.state.routed_apps = if crossfx_core::PLATFORM.app_presets_at_once {
            now.iter()
                .map(|(direction, app, preset)| RoutedApp {
                    direction: *direction,
                    name: app.display().to_owned(),
                    preset: preset.clone(),
                })
                .collect()
        } else {
            Vec::new()
        };
        let before = std::mem::replace(&mut self.apps.routed, now);
        let mut told = false;
        for (direction, app, preset) in &self.apps.routed {
            let unchanged = before.iter().any(|(was_direction, was_app, was)| {
                was_direction == direction && same_app(was_app, app) && was == preset
            });
            if !unchanged {
                told = true;
                self.events.push(AppEvent::AppRouted {
                    app: app.clone(),
                    direction: *direction,
                    preset: Some(preset.clone()),
                });
            }
        }
        for (direction, app, _) in before {
            let still = self.apps.routed.iter().any(|(now_direction, now_app, _)| {
                *now_direction == direction && same_app(now_app, &app)
            });
            if !still {
                told = true;
                self.events.push(AppEvent::AppRouted {
                    app,
                    direction,
                    preset: None,
                });
            }
        }
        // The tray's tick is on the preset heard and its tooltip may carry the rule's application;
        // an AppRouted event names neither of the two patterns that already redraw it.
        if told {
            self.tray_stale = true;
        }
    }
}

#[cfg(test)]
mod tests;

// =============================================================================================
// Presets by application on Windows: the rule in force, its override, waiting and the glide
// (item 3.6, design S)
// =============================================================================================

impl App {
    /// The application whose own preset is in force on Windows, if any.
    #[must_use]
    pub fn app_rule_in_force(&self) -> Option<&AppKey> {
        self.apps.rule_in_force.as_ref()
    }

    /// The application the engine last said is in force (the chooser's last word), if any.
    #[must_use]
    pub fn app_rule_wanted(&self) -> Option<&AppKey> {
        self.apps.rule_wanted.as_ref()
    }

    /// The preset the rule in force names, if any (its own preset, not a hand pick).
    #[must_use]
    pub fn app_rule_preset(&self) -> Option<&str> {
        let app = self.apps.rule_in_force.as_ref()?;
        self.apps.rules.preset_for(app, DeviceDirection::Output)
    }

    /// The preset picked by hand while a rule is in force, if any.
    #[must_use]
    pub fn app_rule_override(&self) -> Option<&str> {
        self.apps.rule_override.as_deref()
    }

    /// The preset actually heard under the output lane's rule over user's own: the hand pick
    /// when one overrides, else the rule's own. `None` when no rule is in force.
    #[must_use]
    pub fn app_rule_heard_preset(&self) -> Option<String> {
        self.app_rule_override()
            .map(str::to_owned)
            .or_else(|| self.app_rule_preset().map(str::to_owned))
    }

    /// The notice W4 a hand pick under a rule raises, with the application's name; `None` when
    /// no rule is in force.
    #[must_use]
    pub fn rule_override_notice(&self) -> Option<String> {
        let app = self.apps.rule_in_force.as_ref()?;
        Some(tr_args(RULE_BY_APP_OVERRIDE_NOTICE, &[app.display()]))
    }

    /// The tooltip W3 for the preset box while a rule is in force without an override.
    #[must_use]
    pub fn rule_tooltip(&self) -> Option<String> {
        let app = self.state.rule_app.as_ref()?;
        Some(tr_args(RULE_BY_APP_TOOLTIP, &[app.as_str()]))
    }

    /// W6 refusal text for `--undo_preset` and `--overwrite_preset` within 3 s of an automatic
    /// switch.
    #[must_use]
    pub fn auto_switch_refusal(&self, now: Instant) -> Option<String> {
        let (at, name) = self.apps.last_auto_switch.as_ref()?;
        (now.saturating_duration_since(*at) < Duration::from_secs(3))
            .then(|| tr_args(RULE_BY_APP_JUST_CHANGED, &[name.as_str()]))
    }

    /// Whether the lane being edited still plays an application's preset whose rule has ended,
    /// with the user's own due back: what is heard is then not the user's to save or undo.
    pub(super) fn own_preset_due_here(&self) -> bool {
        self.apps.own_preset_due && self.state.direction == DeviceDirection::Output
    }

    /// [`Self::own_preset_due_here`] as the refusal of a command that would act on `preset`.
    pub(super) fn own_preset_not_due(&self, preset: &str) -> Result<(), Refusal> {
        if self.own_preset_due_here() {
            Err(Refusal::OwnPresetDue {
                preset: preset.to_owned(),
            })
        } else {
            Ok(())
        }
    }

    /// Refuse Overwrite and Undo, with the words for it, while the user's own preset is due back.
    pub(super) fn refused_while_own_preset_due(&mut self) -> bool {
        if !self.own_preset_due_here() {
            return false;
        }
        let preset = self.output_heard_name().unwrap_or_default();
        self.raise_notice(own_preset_due_text(&preset));
        true
    }

    /// Tell the controller whether a control is held down in the window: automatic switches wait
    /// while one is, and for 2 s after.
    pub fn set_rule_control_held(&mut self, held: bool, now: Instant) {
        let was = self.apps.ui_held;
        self.apps.ui_held = held;
        if held || was {
            self.apps.last_ui_block = Some(now);
        }
    }

    /// Tell the controller whether a preset menu, save, rename or delete dialog is open:
    /// automatic switches wait while one is, and for 2 s after.
    pub fn set_preset_dialog_open(&mut self, open: bool, now: Instant) {
        let was = self.apps.ui_dialog;
        self.apps.ui_dialog = open;
        if open || was {
            self.apps.last_ui_block = Some(now);
        }
    }

    /// The window received an input event: a tuning wait ends 60 s after the last one.
    pub fn note_window_input(&mut self, now: Instant) {
        self.apps.last_window_input = Some(now);
    }

    /// An edit was made while the output lane's preset is shown: automatic switches now wait
    /// while the window stays in front, and for 2 s after it loses the focus or the user stops
    /// touching it for 60 s (design S §4.1).
    pub(super) fn note_rule_edit(&mut self, now: Instant) {
        if self.state.direction == DeviceDirection::Output {
            self.apps.tuning_wait = true;
            self.apps.last_window_input = Some(now);
        }
    }

    /// Whether an automatic switch may happen now: no control held, no band solo, no preset
    /// dialog, 2 s after any of them, and no tuning wait.
    pub(super) fn rule_wait_allowed(&mut self, now: Instant) -> bool {
        let blocked = self.apps.ui_held || self.apps.ui_dialog || self.solo.is_some();
        if blocked {
            self.apps.last_ui_block = Some(now);
            return false;
        }
        if let Some(at) = self.apps.last_ui_block {
            if now.saturating_duration_since(at) < Duration::from_secs(2) {
                return false;
            }
            self.apps.last_ui_block = None;
        }
        if self.apps.tuning_wait {
            if self.window_focused {
                let quiet = self
                    .apps
                    .last_window_input
                    .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(60));
                if !quiet {
                    return false;
                }
            } else if self
                .apps
                .last_focus_lost
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(2))
            {
                return false;
            }
            self.apps.tuning_wait = false;
        }
        true
    }

    /// The user's own output preset: what `output_preset` holds if the store still has it, else
    /// the current output device's remembered preset, else the first output preset.
    pub(crate) fn user_own_output_preset(&self) -> Option<String> {
        let own = self
            .settings
            .preset_for_direction(DeviceDirection::Output)
            .trim()
            .to_owned();
        if !own.is_empty() && self.lane_has_preset(DeviceDirection::Output, &own) {
            return Some(own);
        }
        if let Some(remembered) = self
            .state
            .device_for(DeviceDirection::Output)
            .and_then(|device| {
                self.settings
                    .preset_for_device(&device.name, DeviceDirection::Output)
            })
            .filter(|name| self.lane_has_preset(DeviceDirection::Output, name))
        {
            return Some(remembered.to_owned());
        }
        self.presets
            .entries()
            .first()
            .map(|entry| entry.name.clone())
    }

    /// The preset heard on the output lane now (the window's edit direction's, or the parked
    /// controls' when the microphone is being edited).
    fn output_heard_name(&self) -> Option<String> {
        self.lane_preset(DeviceDirection::Output)
            .map(|(name, _)| name.to_owned())
    }

    /// Update the window's rule fields (`UiState::rule_app`), the tray and the `app_routed` events
    /// from the rule state in force.
    pub(super) fn refresh_rule_ui(&mut self) {
        let rule_app = if self.state.direction == DeviceDirection::Output
            && !self.windows_parity().interface()
        {
            match (&self.apps.rule_in_force, &self.apps.rule_override) {
                (Some(app), None) => {
                    let rule_name = self.apps.rules.preset_for(app, DeviceDirection::Output);
                    (rule_name.is_some() && rule_name == self.output_heard_name().as_deref())
                        .then(|| app.display().to_owned())
                }
                _ => None,
            }
        } else {
            None
        };
        if self.state.rule_app != rule_app {
            self.state.rule_app = rule_app;
            self.tray_stale = true;
        }
        self.note_app_routes();
    }

    /// The engine's last word on who is in force ([`AudioToUi::AppInForce`], Windows only).
    pub(super) fn adopt_app_in_force(&mut self, wanted: Option<AppKey>, now: Instant) {
        // An answer sent before the engine heard of a power-off or an output detach can still
        // be in the queue: while the lane is off or detached it means nobody.
        let wanted = if wanted.is_some()
            && (!self.state.power || !self.settings.lane_enabled(DeviceDirection::Output))
        {
            None
        } else {
            wanted
        };
        let same = match (&self.apps.rule_wanted, &wanted) {
            (Some(old), Some(new)) => same_app(old, new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.apps.rule_wanted = wanted;
            self.apps.rule_stash_failed = false;
            self.apps.rule_load_failed = None;
        } else {
            // The same application, possibly with its executable's description in place of the
            // program's fallback name: keep the newer key metadata, but do not drop a pending
            // override or reset a failed stash or load just because the name arrived.
            self.apps.rule_wanted = wanted;
        }
        self.tend_app_rule(now);
    }

    /// Bring the stored rule keys (`rule_wanted`, `rule_in_force`) up to the richer metadata the
    /// rules or streams now carry for the same application (e.g. a `FileDescription` replacing the
    /// program's fallback name). Identity is [`same_app`], not exact equality.
    fn sync_rule_keys(&mut self) {
        fn refreshed(key: &AppKey, rules: &AppRules, streams: &[AppStream]) -> AppKey {
            if let Some(stream) = streams
                .iter()
                .find(|stream| same_app(&stream.app, key) && !stream.app.has_placeholder_name())
            {
                return stream.app.clone();
            }
            if let Some(rule) = rules.rule(key)
                && !rule.key.has_placeholder_name()
            {
                return rule.key.clone();
            }
            if let Some(stream) = streams.iter().find(|stream| same_app(&stream.app, key)) {
                return stream.app.clone();
            }
            if let Some(rule) = rules.rule(key) {
                return rule.key.clone();
            }
            key.clone()
        }
        if let Some(key) = self.apps.rule_wanted.clone() {
            let updated = refreshed(&key, &self.apps.rules, &self.apps.streams);
            if updated != key {
                self.apps.rule_wanted = Some(updated);
            }
        }
        if let Some(key) = self.apps.rule_in_force.clone() {
            let updated = refreshed(&key, &self.apps.rules, &self.apps.streams);
            if updated != key {
                self.apps.rule_in_force = Some(updated);
            }
        }
    }

    /// End the rule and override when the power goes off: the user's own preset is back in the
    /// window at once, with no waiting and no glide.
    pub(super) fn end_rule_on_power_off(&mut self, now: Instant) {
        self.end_rule_now(now, true);
    }

    /// End the rule and override immediately, without waiting and with no 1 s glide: the user's
    /// own preset comes back. Used when the power goes off and when the output lane is detached
    /// (design S §5; power off and a detached lane are "nobody").
    pub(super) fn end_rule_now(&mut self, now: Instant, clear_wanted: bool) {
        if clear_wanted {
            self.apps.rule_wanted = None;
        }
        self.apps.rule_stash_failed = false;
        self.apps.rule_load_failed = None;
        if self.apps.rule_in_force.is_none()
            && self.apps.rule_override.is_none()
            && !self.apps.own_preset_due
        {
            if self.apps.glide.is_some() {
                self.finish_glide();
            }
            self.refresh_rule_ui();
            return;
        }
        let own = self.user_own_output_preset();
        let heard_own = own
            .as_deref()
            .is_some_and(|own| self.output_heard_name().as_deref() == Some(own));
        if heard_own || own.is_none() {
            // The preset heard is the user's own already (or there is none to return to): land a
            // glide still running at its target so no intermediate snapshot is left behind.
            self.finish_glide();
        }
        self.apps.rule_in_force = None;
        self.apps.rule_override = None;
        self.apps.own_preset_due = false;
        if !heard_own && let Some(own) = own {
            // A glide in progress is kept until this switch succeeds: a failed stash or a load
            // that fails must still land the old target instead of stranding an intermediate
            // snapshot. On success the switch clears the glide and publishes the own preset.
            let _ = self.switch_output_preset_auto(&own, None, None, now, false, false);
        }
        self.apps.last_auto_switch = None;
        self.refresh_rule_ui();
    }

    /// Apply the engine's latest word and any rule change (Windows, design S §4): load the
    /// rule's preset, an override's preset, or the user's own when the rule gives way. Automatic
    /// switches wait while the user's hand is busy and glide for 1 s while sound is playing.
    pub(super) fn tend_app_rule(&mut self, now: Instant) {
        self.tend_app_rule_with(now, false);
    }

    /// An explicit rule change or forget by the user acts at once, bypassing the waits for a
    /// held control, an open dialog and a tuning wait, and ends any override. It uses the usual
    /// 20 ms path rather than the automatic 1 s glide.
    pub(super) fn tend_app_rule_explicit(&mut self, now: Instant) {
        self.tend_app_rule_with(now, true);
        self.refresh_rule_ui();
    }

    /// Clear the rule-switch failure latches so a pending automatic switch can try again.
    pub(super) fn clear_rule_failures(&mut self) {
        self.apps.rule_stash_failed = false;
        self.apps.rule_load_failed = None;
    }

    /// Whether the output lane's selected preset still has unsaved edits (on screen or parked
    /// while the microphone is shown).
    fn output_preset_is_modified(&self) -> bool {
        if self.state.direction == DeviceDirection::Output {
            self.state.preset().is_some_and(|preset| preset.modified)
        } else {
            self.lane_controls[lane_index(DeviceDirection::Output)]
                .as_ref()
                .and_then(|controls| {
                    controls
                        .selected_preset
                        .and_then(|at| controls.presets.get(at))
                })
                .is_some_and(|preset| preset.modified)
        }
    }

    fn tend_app_rule_with(&mut self, now: Instant, explicit: bool) {
        if !crossfx_core::PLATFORM.app_presets || crossfx_core::PLATFORM.app_presets_at_once {
            return;
        }
        if self.apps.rule_stash_failed && !self.output_preset_is_modified() {
            self.apps.rule_stash_failed = false;
        }
        if self.apps.own_preset_due && self.apps.rule_stash_failed && self.autosave_due.is_none() {
            // Saving and undoing are refused until the own preset is back, so the stash that
            // holds it up is tried again without waiting for another edit.
            self.autosave_due = Some(now + super::AUTOSAVE_INTERVAL);
        }
        if self.apps.rule_stash_failed || self.apps.rule_load_failed.is_some() {
            return;
        }
        if !self.state.power {
            if self.apps.rule_in_force.take().is_some() || self.apps.rule_override.take().is_some()
            {
                self.refresh_rule_ui();
            }
            if !self.apps.own_preset_due {
                return;
            }
        }
        // With the power off nobody is wanted, and only the user's own preset may be due.
        let wanted = self.apps.rule_wanted.clone().filter(|_| self.state.power);
        let wanted_rule =
            wanted
                .as_ref()
                .and_then(|app| match self.app_preset(app, DeviceDirection::Output) {
                    AppPreset::Preset(name)
                        if !self.apps.unloadable.iter().any(|(direction, preset)| {
                            *direction == DeviceDirection::Output && preset == name
                        }) =>
                    {
                        Some((app.clone(), name.to_owned()))
                    }
                    _ => None,
                });
        let Some((rule_app, rule_name)) = wanted_rule else {
            // Nobody with a valid rule is wanted: if a rule or an override was in force, give
            // way to the user's own preset, and so does one that ended without giving it back.
            if self.apps.rule_in_force.is_none()
                && self.apps.rule_override.is_none()
                && !self.apps.own_preset_due
            {
                self.refresh_rule_ui();
                return;
            }
            if let Some(own) = self.user_own_output_preset() {
                if self.output_heard_name().as_deref() == Some(own.as_str()) {
                    self.apps.own_preset_due = false;
                    self.apps.rule_in_force = None;
                    self.apps.rule_override = None;
                    self.refresh_rule_ui();
                    return;
                }
                if !explicit && !self.rule_wait_allowed(now) {
                    return;
                }
                let _ = self.switch_output_preset_auto(&own, None, None, now, !explicit, !explicit);
            } else {
                self.apps.rule_in_force = None;
                self.apps.rule_override = None;
                self.apps.own_preset_due = false;
                self.refresh_rule_ui();
            }
            return;
        };
        let same_rule = self
            .apps
            .rule_in_force
            .as_ref()
            .is_some_and(|active| same_app(active, &rule_app));
        if same_rule {
            // The same application, possibly with its description replacing the program's
            // fallback name: update the stored key metadata without losing an override.
            if self.apps.rule_in_force.as_ref() != Some(&rule_app) {
                self.apps.rule_in_force = Some(rule_app.clone());
            }
            let override_still = self
                .apps
                .rule_override
                .clone()
                .filter(|name| self.lane_has_preset(DeviceDirection::Output, name));
            if let Some(over) = override_still {
                if self.output_heard_name().as_deref() == Some(over.as_str()) {
                    self.refresh_rule_ui();
                    return;
                }
                if !explicit && !self.rule_wait_allowed(now) {
                    return;
                }
                let _ = self.switch_output_preset_auto(
                    &over,
                    Some(rule_app),
                    Some(over.clone()),
                    now,
                    !explicit,
                    !explicit,
                );
                return;
            }
            // Override gone (or never set): the rule's own preset is heard.
            if self.output_heard_name().as_deref() == Some(rule_name.as_str()) {
                self.apps.rule_override = None;
                self.refresh_rule_ui();
                return;
            }
            if !explicit && !self.rule_wait_allowed(now) {
                return;
            }
            let _ = self.switch_output_preset_auto(
                &rule_name,
                Some(rule_app),
                None,
                now,
                !explicit,
                !explicit,
            );
            return;
        }
        // A new rule (or the first word for this application): its preset is heard.
        if self.output_heard_name().as_deref() == Some(rule_name.as_str()) {
            self.apps.rule_in_force = Some(rule_app);
            self.apps.rule_override = None;
            self.apps.own_preset_due = false;
            self.apps.rule_stash_failed = false;
            self.apps.rule_load_failed = None;
            self.refresh_rule_ui();
            return;
        }
        if !explicit && !self.rule_wait_allowed(now) {
            return;
        }
        let _ = self.switch_output_preset_auto(
            &rule_name,
            Some(rule_app),
            None,
            now,
            !explicit,
            !explicit,
        );
    }

    /// Load `target_name` into the output lane's controls without publishing and without
    /// touching the input lane, returning its played snapshot and whether the equalizer band
    /// count changed from what the lane showed. While the microphone is the edit direction the
    /// parked output controls are swapped in and the microphone's controls back out afterwards
    /// (both stay in `lane_controls` for the duration, so `note_presets` sees both lanes), with
    /// no glide ended and no input parameter or control changed.
    fn load_output_rule_target(
        &mut self,
        target_name: &str,
    ) -> Result<(DspParams, bool), PresetLoadError> {
        let quiet_swap = self.state.direction != DeviceDirection::Output;
        if quiet_swap {
            let input_controls = LaneControls::take(&self.state);
            let Some(output_controls) =
                self.lane_controls[lane_index(DeviceDirection::Output)].take()
            else {
                return Err(PresetLoadError::Load(
                    target_name.to_owned(),
                    "the output lane's controls are unavailable".to_owned(),
                ));
            };
            self.lane_controls[lane_index(DeviceDirection::Input)] = Some(input_controls);
            output_controls.put(&mut self.state);
            self.state.direction = DeviceDirection::Output;
        }
        let result = (|| -> Result<(DspParams, bool), PresetLoadError> {
            let Some(at) = self
                .state
                .presets
                .iter()
                .position(|preset| preset.name == target_name)
            else {
                return Err(PresetLoadError::Load(
                    target_name.to_owned(),
                    "no such preset".to_owned(),
                ));
            };
            let bands_before = self.state.eq_bands.len();
            self.load_preset_at(at, false)?;
            let reset_filter = self.state.eq_bands.len() != bands_before;
            self.rebuild_params_from_state();
            let target = self.played_params();
            Ok((target, reset_filter))
        })();
        if quiet_swap {
            self.lane_controls[lane_index(DeviceDirection::Output)] =
                Some(LaneControls::take(&self.state));
            self.state.direction = DeviceDirection::Input;
            if let Some(input_controls) =
                self.lane_controls[lane_index(DeviceDirection::Input)].take()
            {
                input_controls.put(&mut self.state);
            }
        }
        result
    }

    /// Change the output lane to `target_name`, recording the rule state that goes with it.
    /// With `allow_glide` and sound playing on the output lane, the parameter change glides over
    /// 1 s while the microphone (whichever lane the window edits) stays untouched; otherwise the
    /// usual 20 ms path publishes it at once. `record_auto_switch` says whether this is an
    /// automatic switch that arms the 3 s refusal of `--undo_preset` and `--overwrite_preset`.
    // The rule switch's pieces are all needed at the call sites; bundling them would hide which
    // path is automatic and which is explicit.
    #[allow(clippy::too_many_arguments)]
    fn switch_output_preset_auto(
        &mut self,
        target_name: &str,
        new_rule: Option<AppKey>,
        new_override: Option<String>,
        now: Instant,
        allow_glide: bool,
        record_auto_switch: bool,
    ) -> bool {
        let start = self.played_params();
        let editing_output = self.state.direction == DeviceDirection::Output;
        let sounding = self.state.output_active || (editing_output && self.state.audio_active);
        let use_glide = allow_glide && sounding && self.state.power;
        // The old glide (if any) is left in place until the stash and load succeed: a failed
        // stash or load must not strand the output at an intermediate snapshot.
        let outcome = self.load_output_rule_target(target_name);
        match outcome {
            Ok((target, reset_filter)) => {
                self.apps.glide = None;
                self.apps.rule_in_force = new_rule;
                self.apps.rule_override = new_override;
                self.apps.own_preset_due = false;
                self.apps.rule_stash_failed = false;
                self.apps.rule_load_failed = None;
                if record_auto_switch {
                    self.apps.last_auto_switch = Some((now, target_name.to_owned()));
                }
                if use_glide {
                    let changed_layout = layout_changed(&start, &target);
                    if changed_layout && let Some(engine) = &self.engine {
                        engine.send_event(DeviceDirection::Output, DspEvent::ResetFilterState);
                    }
                    self.params = start;
                    self.apps.glide = Some(ParamGlide {
                        start,
                        target,
                        started: now,
                        last_step: 0,
                    });
                } else {
                    self.params = target;
                    self.params_sent_reverb = self.played_params().mode_reverb;
                    if reset_filter && let Some(engine) = &self.engine {
                        engine.send_event(DeviceDirection::Output, DspEvent::ResetFilterState);
                    }
                    self.publish_params();
                }
                self.refresh_rule_ui();
                true
            }
            Err(PresetLoadError::SaveFailed(preset)) => {
                log::warn!(
                    "not switching to {target_name}: could not save the unsaved edits of {preset}"
                );
                self.apps.rule_stash_failed = true;
                if new_rule.is_none() && new_override.is_none() {
                    // Giving way to the user's own was refused because the heard preset could
                    // not be stashed: the sound stays as it is, but the rule state ends so the
                    // window and status do not claim a rule that is no longer wanted. The own
                    // preset is still owed, once the edits are safe.
                    self.apps.rule_in_force = None;
                    self.apps.rule_override = None;
                    self.apps.own_preset_due = true;
                }
                self.refresh_rule_ui();
                false
            }
            Err(PresetLoadError::Load(name, err)) => {
                log::warn!("could not load preset {name} for an application: {err}");
                // A glide of the rule that was in force has to land at its target before the
                // user's own takes over; otherwise an intermediate snapshot would be left behind.
                self.finish_glide();
                self.apps.glide = None;
                self.apps.rule_load_failed = Some(target_name.to_owned());
                self.apps.rule_in_force = None;
                self.apps.rule_override = None;
                self.apps.own_preset_due = false;
                // The user's own preset stays (design S §7): when a rule that was already in
                // force fails to give way to another, its own comes back rather than the old
                // rule's preset lingering under no rule.
                if let Some(own) = self.user_own_output_preset()
                    && own != target_name
                    && self.lane_has_preset(DeviceDirection::Output, &own)
                {
                    let play = |app: &mut Self| {
                        if let Some(at) = app.state.presets.iter().position(|p| p.name == own) {
                            let _ = app.load_preset_at(at, true);
                        }
                    };
                    self.in_lane(DeviceDirection::Output, play);
                }
                self.refresh_rule_ui();
                self.raise_notice(tr_args("Could not load %s", &[name.as_str()]));
                false
            }
        }
    }

    /// End a glide at its target now (a pick, or an explicit finish): source and engine agree
    /// on the target snapshot. Called before a pick so the glide never leaves old values behind.
    pub(super) fn finish_glide(&mut self) {
        let Some(glide) = self.apps.glide.take() else {
            return;
        };
        self.params = glide.target;
        let params = self.played_params();
        self.params_sent_reverb = params.mode_reverb;
        if let Some(engine) = self.engine.as_mut() {
            engine.set_params(params);
        }
    }

    /// Advance the 1 s glide to `now`: send the intermediate snapshot for the step due (at most
    /// 20 over 1 s), and finish on the target at the end. Called once per UI poll.
    pub(super) fn advance_glide(&mut self, now: Instant) {
        let Some(mut glide) = self.apps.glide.take() else {
            return;
        };
        let elapsed = now.saturating_duration_since(glide.started);
        let step = (elapsed.as_millis() / GLIDE_STEP.as_millis().max(1)) as u32;
        if elapsed >= GLIDE_DURATION || step >= GLIDE_STEPS {
            self.params = glide.target;
            self.apps.glide = None;
            let params = self.played_params();
            self.params_sent_reverb = params.mode_reverb;
            if let Some(engine) = self.engine.as_mut() {
                engine.set_params(params);
            }
            return;
        }
        if step > glide.last_step {
            let fraction = step as f32 / GLIDE_STEPS as f32;
            let snapshot = glide_params(&glide.start, &glide.target, fraction);
            glide.last_step = step;
            self.params = snapshot;
            let params = self.played_params();
            self.params_sent_reverb = params.mode_reverb;
            if let Some(engine) = self.engine.as_mut() {
                engine.set_params(params);
            }
        }
        self.apps.glide = Some(glide);
    }

    /// After deleting a preset that was also the user's own while a rule stays in force: the
    /// today's neighbour (or the device's preset) becomes the user's own silently, not heard
    /// until the rule ends (design S §4).
    pub(super) fn adopt_next_own_after_delete(
        &mut self,
        lane: DeviceDirection,
        fallback_index: usize,
    ) {
        if self.state.presets.is_empty() {
            return;
        }
        let at = self
            .device_preset_index()
            .unwrap_or_else(|| fallback_index.min(self.state.presets.len() - 1));
        let name = self.state.presets[at].name.clone();
        self.settings.set_preset_for_direction(lane, &name);
        self.settings_dirty = true;
        if self.state.direction == lane {
            self.remember_preset_for_selected_device(&name);
        }
    }

    /// When the controller next needs a wake-up for the rule's glide or a waiting automatic
    /// switch; `None` while the rule state is settled.
    pub(super) fn rule_deadline(&self, now: Instant) -> Option<Instant> {
        if self.apps.glide.is_some() {
            return Some(now + Duration::from_millis(16));
        }
        if !crossfx_core::PLATFORM.app_presets || crossfx_core::PLATFORM.app_presets_at_once {
            return None;
        }
        if (self.apps.rule_stash_failed && self.output_preset_is_modified())
            || self.apps.rule_load_failed.is_some()
        {
            return None;
        }
        let heard = self.output_heard_name_pub();
        let pending = match (&self.apps.rule_wanted, &self.apps.rule_in_force) {
            (Some(wanted), Some(active)) if same_app(wanted, active) => {
                let rule_name = self.apps.rules.preset_for(active, DeviceDirection::Output);
                let over = self
                    .apps
                    .rule_override
                    .as_deref()
                    .filter(|name| self.lane_has_preset(DeviceDirection::Output, name));
                let desired = over.or(rule_name);
                desired.is_some_and(|desired| heard.as_deref() != Some(desired))
            }
            (Some(wanted), None) => matches!(
                self.app_preset(wanted, DeviceDirection::Output),
                AppPreset::Preset(_)
            ),
            (None, Some(_)) => true,
            (None, None) => self.apps.rule_override.is_some(),
            (Some(_), Some(_)) => true,
        };
        if (pending && self.state.power) || self.apps.own_preset_due {
            Some(now + Duration::from_millis(100))
        } else {
            None
        }
    }

    /// [`App::output_heard_name`] for the deadline, readable without borrowing the store.
    fn output_heard_name_pub(&self) -> Option<String> {
        self.lane_preset(DeviceDirection::Output)
            .map(|(name, _)| name.to_owned())
    }
}
