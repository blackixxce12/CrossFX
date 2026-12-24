//! The speed modes in the controller (item 3.10, `speed-modes/design.md` §2.2, §3, §4.5–§4.6,
//! §5.4; WP5): the mode, its rates and the reverb strength as the user sets them, the loopback
//! server the browser script polls, and the reverb gate that engages CrossFX's Hall.
//!
//! - **The mode** lives in [`crossfx_core::Settings::speed_mode`] in memory. A save writes it only while
//!   remembering is on ([`crossfx_core::Settings::sanitise`] on the saved copy), and a load restores it only
//!   then (the owner's answer 9.5); nothing here calls `sanitise` on the live settings, which
//!   would reset the selected mode.
//! - **The effective mode** is Normal with the power off (answer 9.4), at «Like the original
//!   FxSound LLC» = Everything and with the speed modes hidden by the user
//!   ([`crossfx_core::Settings::effective_speed_mode`]).
//! - **The server** ([`crate::browser::Server`]) runs only in the primary instance, which asks for
//!   it with [`App::serve_the_browser`]; it listens while the speed modes are shown and the
//!   selected mode is not Normal, a script was seen before, an install link is alive (§2.2), or
//!   the user asked for the script this run ([`App::set_speed_mode_from_the_window`],
//!   [`App::browser_link`]).
//!   Every change of what it serves is published at once; the server itself coalesces rate and
//!   strength changes to four a second (§2.2), so a slider drag may publish every frame.
//! - **The gate** (§2.3, §4.5): the server tells the app its edges ([`BrowserEvent::Engaged`]);
//!   while it is up, the speakers' snapshot carries [`ModeReverb::Hall`] at the strength, and
//!   [`ModeReverb::Off`] otherwise — always with the power off, never on a per-application route
//!   (those build their own parameters, `per_app::music_route_params`).
//! - **The stream** (`--watch`, D-Bus): [`AppEvent::SpeedMode`] on every change, a rate or
//!   strength change at most once a second (the last value always said), and
//!   [`AppEvent::Browser`] at most once a second while the server's counts or the reverb's state
//!   change (§5.4).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use crossfx_core::site_rules::normalise_site;
use crossfx_core::{DeviceDirection, ModeReverb, SiteRule, SpeedMode};

use super::App;
use super::words::Words;
use crate::browser::secrets::{BrowserFile, Origin};
use crate::browser::{
    self, BrowserEvent, BrowserStatus, NonceKind, ReverbParams, ServedPage, Server, ServerConfig,
    Snapshot, StartError, managers,
};
use crate::events::AppEvent;
use crossfx_core::messages::{DspEvent, UiToAudio};
use crossfx_ui::dialogs::settings::{SettingsAction, SettingsState};
use crossfx_ui::state::{
    BrowserSummary, NOTICE_LIFETIME, NoticeLink, SCRIPT_FETCHED_NOTICE, SCRIPT_SILENT_NOTICE,
    SCRIPT_UPDATE_NOTICE, SpeedReverbTrouble,
};
use watch::{Facts, ScriptWatch};

mod watch;

/// Why the command line and D-Bus refuse a mode while the speed modes are hidden (design §5.4).
/// Plain English, as every refusal of theirs.
pub const SPEED_MODES_HIDDEN: &str = "the speed modes are hidden: tick Settings > Browser > Show \
                                      speed modes (and keep Settings > Experimental > Like the \
                                      original FxSound LLC below Everything) first";

/// Why the command line, D-Bus and the assistant are refused a rate ([`App::check_speed_rate`]).
/// Plain English, as [`SPEED_MODES_HIDDEN`]. The window's slider cannot leave its range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RateRefusal {
    /// The speed modes are hidden.
    Hidden,
    /// Normal has no rate of its own.
    Normal,
    /// `rate` is outside what `mode` takes now, `range`; `wide` is what it takes with the wider
    /// range on, when that is off and would do.
    OutOfRange {
        mode: SpeedMode,
        rate: f64,
        range: (f64, f64),
        wide: Option<(f64, f64)>,
    },
}

impl std::fmt::Display for RateRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Hidden => f.write_str(SPEED_MODES_HIDDEN),
            Self::Normal => f.write_str(
                "the speed mode is Normal, which has no speed of its own: choose slowed, speed or \
                 slowed_reverb with it",
            ),
            Self::OutOfRange {
                mode,
                rate,
                range: (min, max),
                wide,
            } => {
                write!(
                    f,
                    "the speed of {} goes from {min} to {max}, not {rate}",
                    mode.key()
                )?;
                if let Some((min, max)) = wide {
                    write!(
                        f,
                        "; from {min} to {max} with Settings > Browser > Wider speed range on"
                    )?;
                }
                Ok(())
            }
        }
    }
}

/// At most one [`AppEvent::SpeedMode`] for a rate or strength change, and one
/// [`AppEvent::Browser`], per this long (design §5.4).
pub const WATCH_INTERVAL: Duration = Duration::from_secs(1);

/// How long a server that could not start (every port busy, `browser.toml` held by another
/// program) waits before it tries again.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// How long the server keeps listening once it is no longer wanted only because Normal was
/// chosen (no script seen, no live link): a quick pass through Normal neither closes the port
/// nor makes the next mode wait for the stop (review findings pb6, pa7). Hiding the speed modes
/// and the shutdown stop at once.
pub const SERVER_LINGER: Duration = Duration::from_secs(10);

/// How soon a start that found the last server still stopping looks again, rather than wait for
/// it on the GUI thread.
const STOPPING_POLL: Duration = Duration::from_millis(50);

/// How long after a mode other than Normal is chosen, with no browser script ever seen, the window
/// says that one is needed, unless one polls first (design §5.2).
pub const SCRIPT_NOTICE_WAIT: Duration = Duration::from_secs(10);

/// How long after a manager has fetched the script the window says what to do next, unless one
/// answers first.
pub const FETCHED_NOTICE_WAIT: Duration = Duration::from_secs(3);

/// How long that notice stays up, and the one that the script does not answer: they are read beside
/// the browser.
const LONG_NOTICE: Duration = Duration::from_secs(12);

/// The reinstall notice: `browser.toml` was unreadable or damaged, so new secrets were made and
/// every installed script now gets only `404`s (design §2.2, §2.4 "Key changed").
pub const REINSTALL_NOTICE: &str = "The browser script's key was lost: install the browser \
                                    script again (Settings > Browser)";

/// The reverb's state, as `--status` names it (design §5.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReverbState {
    /// Neither the mode nor a rule for a site has the reverb, or the speed modes are hidden.
    Off,
    /// Asked for, and nothing audible needs CrossFX's reverb yet.
    Waiting,
    /// CrossFX's Hall is engaged by the gate.
    On,
    /// Only the pages' own reverb plays.
    InPage,
    /// CrossFX's reverb cannot sound ([`ReverbReason`]).
    Unavailable,
}

impl ReverbState {
    /// The spelling in the status and the stream.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Waiting => "waiting",
            Self::On => "on",
            Self::InPage => "in_page",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Why CrossFX's reverb cannot sound (design §2.3, §4.5, §5.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReverbReason {
    /// Windows: the original FxSound runs, and the output lane stands aside for it.
    OriginalFxSound,
    /// No output lane: no engine, the lane switched off, or not attached to any device.
    NoOutputLane,
    /// Linux: every browser stream plays on a per-application route, off the lane the Hall runs
    /// on.
    BrowserNotOnLane,
    /// The power is off: no reverb without the limiter (answer 9.4).
    PowerOff,
    /// Windows APO mode: a Custom reverb type needs a v1.1 blob (minor 1), and no fresh
    /// Processing heartbeat with `applied_minor >= 1` proves the effect can apply it — an older
    /// APO (minor 0), or one that is stale or passing through, would play without the chosen
    /// type. The page's own reverb takes over meanwhile.
    ApoCannotApplyReverb,
}

impl ReverbReason {
    /// The spelling in the status and the stream.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::OriginalFxSound => "original_fxsound",
            Self::NoOutputLane => "no_output_lane",
            Self::BrowserNotOnLane => "browser_not_on_lane",
            Self::PowerOff => "power_off",
            Self::ApoCannotApplyReverb => "apo_cannot_apply_reverb",
        }
    }
}

/// How the server is hosted: given by [`App::serve_the_browser`] (the primary instance) or a
/// test's [`App::serve_the_browser_for_tests`]. Without one the server never starts.
struct Host {
    /// The ports to try; `None` for `browser.toml`'s order ([`browser::port_order`]).
    ports: Option<Vec<u16>>,
    /// `browser.toml`; `None` keeps the secrets in [`Host::memory`] only (tests).
    file_path: Option<PathBuf>,
    /// The secrets of a host without a file, reused at every start.
    memory: Option<BrowserFile>,
    /// What wakes the GUI thread for the server's events.
    waker: Option<crate::wake::Waker>,
    /// How long a stop serves Normal first.
    stop_grace: Duration,
    /// How long the server stays after Normal is chosen ([`SERVER_LINGER`]).
    linger: Duration,
    /// Stop on a thread of its own, so that the window does not wait out the grace (the
    /// shutdown always waits).
    stop_in_background: bool,
    /// Open the install script's second tab in the browser ([`BrowserEvent::OpenScript`]).
    open_urls: bool,
}

/// What `browser.toml` said while no server runs: for the status and for "a script was seen".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FileFacts {
    key: bool,
    script_seen: u32,
    last_seen_day: Option<u32>,
}

/// A manager has fetched the script through an install link, and none of the revision served has
/// answered since (finding o5).
#[derive(Debug, Clone, Copy)]
struct Fetched {
    /// The questions of such scripts up to then ([`browser::Heard::current`]).
    current: u64,
    /// When the window says what to do; `None` once it has.
    notice_at: Option<Instant>,
}

/// What [`AppEvent::SpeedMode`] last said.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SpeedSaid {
    mode: SpeedMode,
    effective: SpeedMode,
    rate: Option<f64>,
    strength: u8,
    hidden: bool,
    remember: bool,
}

/// What [`AppEvent::Browser`] last said.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct BrowserSaid {
    listening: Option<String>,
    error: Option<String>,
    frames: u32,
    playing: u32,
    reverb: &'static str,
    reverb_reason: Option<&'static str>,
    script_seen: u32,
    script_silent: bool,
    uncontrolled: u32,
    rate_retries: u32,
    rate_cured: u32,
    rate_failed: u32,
}

/// The controller's side of the speed modes.
pub(super) struct BrowserLink {
    host: Option<Host>,
    server: Option<Server>,
    /// A server stopping in the background.
    stopping: Option<std::thread::JoinHandle<()>>,
    tx: Sender<BrowserEvent>,
    rx: Receiver<BrowserEvent>,
    /// The raw browser gate: some frame asks for CrossFX's own reverb now. Refreshed from the
    /// server on every poll and deliberately independent of `crossfx_available`, so the APO
    /// Custom handshake still sends its blob while the heartbeat has not yet proved minor 1.
    engaged: bool,
    /// Why the server is not listening although it should: `ports_busy`, `secrets_unreadable`.
    error: Option<&'static str>,
    /// When a failed start is tried again.
    retry_at: Option<Instant>,
    facts: FileFacts,
    /// `browser.toml` was held by another program when its facts were to be read: a script may
    /// have been seen, so the server is wanted and its start reads the file again (pb3).
    facts_unread: bool,
    /// The user asked for the browser script: pressed a greyed mode, or had an install, check or
    /// copied link made, this run; or `browser.toml` was there when this run first read it, which
    /// the server writes at its first start, so the speed modes were in use in an earlier run. The
    /// server then listens for the rest of the run, since with the modes greyed nothing else would
    /// let a script connect that was installed, or whose first page came, after the link's ten
    /// minutes or a restart.
    script_awaited: bool,
    /// Since when the running server has not been wanted (it lingers, [`SERVER_LINGER`]).
    unwanted_since: Option<Instant>,
    /// The output lane stands aside for the original FxSound (Windows): its warning was heard and
    /// the lane has not processed since.
    original_running: bool,
    /// The reinstall notice was raised this run.
    reinstall_said: bool,
    /// The key was made anew this run and no script has polled with it since: Settings ▸ Browser's
    /// button says «Установить заново…» (design §5.2, §2.4 "Key changed").
    key_lost: bool,
    /// When the notice that the browser script is needed is due (design §5.2): 10 s after a mode
    /// other than Normal was chosen while no script had ever connected.
    script_notice_at: Option<Instant>,
    /// The notice that a script is to be installed, as last said: what takes it down.
    script_needed: Option<Words>,
    /// That notice was raised this run.
    script_notice_said: bool,
    /// The notice that a newer script is served was raised this run.
    update_notice_said: bool,
    /// Whether the script still answers.
    watch: ScriptWatch,
    /// The script was fetched for an install.
    fetched: Option<Fetched>,
    /// What the stream last said, and when each event may be said again.
    said: Option<SpeedSaid>,
    speed_due: Option<Instant>,
    speed_last: Option<Instant>,
    browser_said: BrowserSaid,
    browser_due: Option<Instant>,
    browser_last: Option<Instant>,
}

impl Default for BrowserLink {
    fn default() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            host: None,
            server: None,
            stopping: None,
            tx,
            rx,
            engaged: false,
            error: None,
            retry_at: None,
            facts: FileFacts::default(),
            facts_unread: false,
            script_awaited: false,
            unwanted_since: None,
            original_running: false,
            reinstall_said: false,
            key_lost: false,
            script_notice_at: None,
            script_needed: None,
            script_notice_said: false,
            update_notice_said: false,
            watch: ScriptWatch::default(),
            fetched: None,
            said: None,
            speed_due: None,
            speed_last: None,
            browser_said: BrowserSaid::default(),
            browser_due: None,
            browser_last: None,
        }
    }
}

impl BrowserLink {
    /// The output lane stands aside for the original FxSound (Windows): its warning was heard and
    /// the lane has not processed since. The sound mode's `waiting` reads it too (`super::modes`).
    pub(super) const fn original_running(&self) -> bool {
        self.original_running
    }
}

impl Drop for BrowserLink {
    fn drop(&mut self) {
        if let Some(stopping) = self.stopping.take() {
            let _ = stopping.join();
        }
    }
}

/// Whether `message` is the output lane's "the original FxSound is running" warning (lane modes:
/// `ORIGINAL_FXSOUND_RUNNING`; APO mode: `APO_ORIGINAL_FXSOUND_RUNNING`, notice A1), in English
/// or in any interface language. The current language is asked first; the other tables are read
/// once, the first time a warning matches neither, and kept (review finding N1).
pub(super) fn is_original_fxsound_warning(message: &str) -> bool {
    static TRANSLATED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let lane = crossfx_audio::ORIGINAL_FXSOUND_RUNNING;
    let apo = crossfx_audio::APO_ORIGINAL_FXSOUND_RUNNING;
    message == lane
        || message == apo
        || TRANSLATED
            .get_or_init(|| {
                let mut texts = Vec::new();
                for language in crossfx_core::i18n::LANGUAGES.iter() {
                    let catalogue = crossfx_core::i18n::Catalogue::for_language(language);
                    for key in [lane, apo] {
                        if let Some(text) = catalogue.get(key) {
                            texts.push(text.to_owned());
                        }
                    }
                }
                texts
            })
            .iter()
            .any(|translated| translated == message)
}

/// Whether `message` is specifically APO mode's notice A1 (the original FxSound already processes
/// the sound; never wrapped in the lane's N6 hint), in English or any interface language.
pub(super) fn is_apo_original_fxsound_warning(message: &str) -> bool {
    static TRANSLATED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let key = crossfx_audio::APO_ORIGINAL_FXSOUND_RUNNING;
    message == key
        || TRANSLATED
            .get_or_init(|| {
                crossfx_core::i18n::LANGUAGES
                    .iter()
                    .filter_map(|language| {
                        crossfx_core::i18n::Catalogue::for_language(language)
                            .get(key)
                            .map(str::to_owned)
                    })
                    .collect()
            })
            .iter()
            .any(|translated| translated == message)
}

impl App {
    // ------------------------------------------------------------------------------- hosting

    /// Run the browser server in this process, the primary instance (design §2.2), with
    /// `browser.toml` in [`crossfx_core::Settings::local_dir`]. It listens only while it is wanted
    /// ([`App::browser_server_wanted`]); `waker` wakes the GUI thread for its events.
    pub fn serve_the_browser(&mut self, waker: &crate::wake::Waker) {
        let file_path = BrowserFile::path();
        self.browser.host = Some(Host {
            ports: None,
            file_path,
            memory: None,
            waker: Some(waker.clone()),
            stop_grace: browser::STOP_GRACE,
            linger: SERVER_LINGER,
            stop_in_background: true,
            open_urls: true,
        });
        self.read_browser_facts();
        self.refresh_speed();
    }

    /// [`App::serve_the_browser`] for a test: `ports` only (port 0, or ports the test holds —
    /// never the real candidates), the secrets of `file` in memory, a stop that waits out
    /// `stop_grace` on the caller's thread, and no browser opened.
    #[doc(hidden)]
    pub fn serve_the_browser_for_tests(
        &mut self,
        ports: Vec<u16>,
        file: BrowserFile,
        stop_grace: Duration,
    ) {
        self.browser.facts = FileFacts {
            key: true,
            script_seen: file.script_seen,
            last_seen_day: file.last_seen_day,
        };
        self.browser.host = Some(Host {
            ports: Some(ports),
            file_path: None,
            memory: Some(file),
            waker: None,
            stop_grace,
            linger: Duration::ZERO,
            stop_in_background: false,
            open_urls: false,
        });
        self.refresh_speed();
    }

    /// Stop the server for good, serving Normal for its grace first: the shutdown, after D-Bus
    /// and the control socket (design §2.2).
    pub fn stop_the_browser_server(&mut self) {
        if let Some(host) = self.browser.host.as_mut() {
            host.stop_in_background = false;
        }
        self.stop_browser_server_now();
        self.browser.host = None;
        if let Some(stopping) = self.browser.stopping.take() {
            let _ = stopping.join();
        }
    }

    /// Read `browser.toml`'s facts (whether secrets exist, the script seen). A file held by
    /// another program leaves them unread: the server is then wanted as if a script had been
    /// seen, and its start reads the file again, every [`RETRY_INTERVAL`] while it is held (pb3).
    fn read_browser_facts(&mut self) {
        let Some(path) = self
            .browser
            .host
            .as_ref()
            .and_then(|host| host.file_path.clone())
        else {
            return;
        };
        match BrowserFile::load(&path) {
            Ok((file, origin)) => {
                self.browser.facts = FileFacts {
                    key: origin == Origin::Read,
                    script_seen: file.script_seen,
                    last_seen_day: file.last_seen_day,
                };
                self.browser.facts_unread = false;
                // An earlier run's file: a script installed then may not have connected yet.
                self.browser.script_awaited |= origin == Origin::Read;
            }
            Err(err) => {
                log::warn!("{}: {err}", path.display());
                self.browser.facts_unread = true;
            }
        }
    }

    // ------------------------------------------------------------------------------- reading

    /// The selected speed mode (design §3).
    #[must_use]
    pub const fn speed_mode(&self) -> SpeedMode {
        self.settings.speed_mode
    }

    /// The mode in effect: Normal with the power off, at Everything, or with the speed modes
    /// hidden.
    #[must_use]
    pub fn effective_speed_mode(&self) -> SpeedMode {
        if self.speed_modes_run() {
            self.settings.speed_mode
        } else {
            SpeedMode::Original
        }
    }

    /// Whether the speed modes act at all: the power is on and they are not hidden. Without that
    /// no mode, rule, page tool or reverb reaches the browser.
    #[must_use]
    fn speed_modes_run(&self) -> bool {
        self.state.power && !self.speed_modes_hidden()
    }

    /// Whether anything in effect does nothing without the browser script: a mode other than
    /// Normal, and in Normal the reverb or a rule for a site. The page tools are not counted: a
    /// key that does nothing is seen at once, where it is pressed.
    fn speed_needs_the_script(&self) -> bool {
        let settings = &self.settings;
        self.speed_modes_run()
            && (settings.speed_mode.is_rate_mode()
                || settings.mode_has_reverb(settings.speed_mode)
                || settings.speed_site_rules.active().next().is_some())
    }

    /// Whether the settings give the browser's players the reverb anywhere: in the selected mode,
    /// or by a rule for some site. The power and the hidden modes are not asked.
    fn reverb_asked(&self) -> bool {
        self.settings.mode_has_reverb(self.settings.speed_mode)
            || self
                .settings
                .resolved_site_rules()
                .iter()
                .any(|rule| rule.reverb_on)
    }

    /// Whether the speed modes are hidden: by the user's opt-out, or at Everything.
    #[must_use]
    pub fn speed_modes_hidden(&self) -> bool {
        self.settings.speed_modes_hidden()
    }

    /// Whether the browser server should listen now (design §2.2).
    #[must_use]
    pub fn browser_server_wanted(&self) -> bool {
        self.browser.host.is_some()
            && !self.speed_modes_hidden()
            && (self.settings.speed_mode != SpeedMode::Original
                || self.script_seen() > 0
                || self.browser.facts_unread
                || self.browser.script_awaited
                || self
                    .browser
                    .server
                    .as_ref()
                    .is_some_and(Server::has_live_nonce))
    }

    /// The newest script revision ever seen polling.
    fn script_seen(&self) -> u32 {
        self.browser.facts.script_seen
    }

    /// Why CrossFX's own reverb cannot sound, if it cannot (design §2.3, §4.5). The power is not
    /// among these: with it off the mode is Normal and nothing is served.
    #[must_use]
    pub fn crossfx_reverb_unavailable(&self) -> Option<ReverbReason> {
        // No lane at all first: without one, whether the original FxSound still runs is not
        // known, and closing it would change nothing (review finding pb9). A lane standing aside
        // for the original may be off its device meanwhile, which says nothing of the original.
        if self.output_lane_off() {
            return Some(ReverbReason::NoOutputLane);
        }
        if self.browser.original_running {
            return Some(ReverbReason::OriginalFxSound);
        }
        let slot = super::lane_index(DeviceDirection::Output);
        if self.attachment_heard[slot] && self.attached[slot].is_none() {
            return Some(ReverbReason::NoOutputLane);
        }
        if cfg!(target_os = "linux") && self.browser_off_the_lane() {
            return Some(ReverbReason::BrowserNotOnLane);
        }
        if self.apo_cannot_apply_the_reverb() {
            return Some(ReverbReason::ApoCannotApplyReverb);
        }
        None
    }

    /// Windows APO mode with a configured [`ModeReverb::Custom`] type: whether the effect has
    /// not proved (a fresh Processing heartbeat carrying `applied_minor >= 1`) that it can apply
    /// the v1.1 reverb extension. The default Hall (and Off) stay on the frozen v1.0 blob, which
    /// every APO build reads.
    fn apo_cannot_apply_the_reverb(&self) -> bool {
        let effective_apo = self
            .audio_mode
            .as_ref()
            .and_then(|resolution| resolution.effective)
            == Some(crossfx_core::audio_mode::Entry::Apo);
        if !effective_apo {
            return false;
        }
        if !matches!(self.settings.mode_reverb(), ModeReverb::Custom(_)) {
            return false;
        }
        !self.apo_status.as_ref().is_some_and(|snapshot| {
            snapshot.fresh
                && snapshot.processing
                && snapshot.heartbeat.as_ref().is_some_and(|heartbeat| {
                    heartbeat.applied_minor >= crossfx_core::apo::APO_BLOB_MINOR_V1_1
                })
        })
    }

    /// No engine, or the output lane switched off: nothing of the lane runs, and the reason is
    /// `no_output_lane` whatever the original FxSound's flag holds. The flag itself is kept
    /// while only the lane is off: a lane started again on the same engine does not warn again,
    /// so the flag is what still knows the original runs (review finding R1). Only with no
    /// engine is it forgotten (`refresh_speed_at`), since a new engine warns afresh.
    fn output_lane_off(&self) -> bool {
        !self.has_audio() || !self.settings.lane_enabled(DeviceDirection::Output)
    }

    /// Linux (fix r-14): browsers play, and every one of their streams is on a per-application
    /// route. `false` when no browser stream is known, or one plays through the lane.
    fn browser_off_the_lane(&self) -> bool {
        let mut browsers = self
            .app_streams()
            .iter()
            .filter(|stream| {
                stream.direction == DeviceDirection::Output
                    && crossfx_core::browsers::is_browser_app(&stream.app)
            })
            .peekable();
        browsers.peek().is_some()
            && browsers.all(|stream| {
                stream
                    .route
                    .as_deref()
                    .is_some_and(|preset| !preset.is_empty())
            })
    }

    /// The reverb's state and reason, as `--status` reports them (design §5.4).
    #[must_use]
    pub fn reverb_state(&self) -> (ReverbState, Option<ReverbReason>) {
        if self.speed_modes_hidden() || !self.reverb_asked() {
            return (ReverbState::Off, None);
        }
        if !self.state.power {
            return (ReverbState::Unavailable, Some(ReverbReason::PowerOff));
        }
        let reason = self.crossfx_reverb_unavailable();
        // Sending the selected Custom blob to an APO that has not yet proved minor 1 is
        // deliberate (the new DLL needs that blob to report it), so the availability reason —
        // not `mode_reverb()` alone — decides whether CrossFX's reverb is really On.
        if reason.is_none() && self.mode_reverb() != ModeReverb::Off {
            return (ReverbState::On, None);
        }
        let in_page = self
            .browser
            .server
            .as_ref()
            .is_some_and(|server| server.status().reverb_in_page > 0);
        match (in_page, reason) {
            (true, reason) => (ReverbState::InPage, reason),
            (false, Some(reason)) => (ReverbState::Unavailable, Some(reason)),
            (false, None) => (ReverbState::Waiting, None),
        }
    }

    /// What the speakers' chain runs for the speed modes: the configured reverb (the legacy
    /// Hall by default, or the chosen type and its sliders) at the current strength while the
    /// gate is up, the mode or a site's rule has the reverb, CrossFX's reverb can sound and the
    /// power is on; off otherwise (design §4.5, answer 9.4).
    ///
    /// `ApoCannotApplyReverb` does not withhold the snapshot: a Custom type needs a v1.1 blob
    /// (minor 1) on the wire before a new APO can decode it and report `applied_minor >= 1`, so
    /// suppressing it until that heartbeat would deadlock the capability gate. An old v1.0 APO
    /// reader safely takes the Custom tag as Off; the heartbeat gate only governs availability
    /// (in-page fallback, `--status`, the window's reason).
    #[must_use]
    pub fn mode_reverb(&self) -> ModeReverb {
        let unavailable = self.crossfx_reverb_unavailable();
        let send_ok = match unavailable {
            None | Some(ReverbReason::ApoCannotApplyReverb) => true,
            Some(_) => false,
        };
        if self.browser.engaged && self.speed_modes_run() && self.reverb_asked() && send_ok {
            self.settings.mode_reverb()
        } else {
            ModeReverb::Off
        }
    }

    /// The snapshot the server serves (design §2.3).
    fn browser_snapshot(&self) -> Snapshot {
        let crossfx_available = self.crossfx_reverb_unavailable().is_none();
        // The rules, the page tools and the reverb rest with the modes.
        if !self.speed_modes_run() {
            return Snapshot {
                crossfx_available,
                ..Snapshot::normal()
            };
        }
        let settings = &self.settings;
        let mode = settings.speed_mode;
        let strength = settings.reverb_strength().percent();
        let resolved = settings.reverb_config().resolve(strength);
        Snapshot {
            mode,
            rate: settings.speed_rates().rate(mode),
            reverb: Some(ReverbParams::from_resolved(&resolved)),
            crossfx_available,
            keep_pitch: settings.speed_keep_pitch,
            reverb_on: settings.mode_has_reverb(mode),
            rules: settings.resolved_site_rules().into(),
            page: ServedPage::new(
                &settings.page_tools,
                settings.speed_keep_pitch,
                &crossfx_core::i18n::tr,
            )
            .map(Arc::new),
        }
    }

    /// The `speed_mode.browser` object of the status (design §5.4): the server's own, or what
    /// `browser.toml` said while no server runs. Never a secret.
    #[must_use]
    pub fn browser_status(&self) -> BrowserStatus {
        if let Some(server) = &self.browser.server {
            return BrowserStatus {
                script_silent: self.script_silent(),
                ..server.status()
            };
        }
        let today = browser::secrets::unix_day(std::time::SystemTime::now());
        BrowserStatus {
            listening: None,
            error: self
                .browser_server_wanted()
                .then_some(self.browser.error)
                .flatten()
                .map(str::to_owned),
            key: self.browser.facts.key,
            script: browser::script::served_rev(),
            script_seen: self.browser.facts.script_seen,
            last_seen_days: self
                .browser
                .facts
                .last_seen_day
                .map(|day| today.saturating_sub(day)),
            sites_rev: browser::script::SiteLists::current().rev,
            ..BrowserStatus::default()
        }
    }

    /// Whether no browser script has ever connected, as far as is known: with the file that says so
    /// held by another program, one may have. What greys the modes in the window
    /// (`BrowserSummary::script_missing`), without a script that has stopped answering.
    #[must_use]
    pub fn script_never_connected(&self) -> bool {
        let status = self.browser_status();
        status.script_seen == 0 && status.frames == 0 && !self.browser.facts_unread
    }

    /// The newest script revision `browser.toml` says it has seen: for the tests of the other
    /// modules, which do not see [`FileFacts`].
    #[cfg(test)]
    pub(super) const fn script_seen_for_tests(&mut self, revision: u32) {
        self.browser.facts.script_seen = revision;
    }

    /// Whether the browser script does not answer: `--status`'s `browser.script_silent`.
    #[must_use]
    pub const fn script_silent(&self) -> bool {
        self.browser.watch.silent()
    }

    /// The server's `version` and `mode_since` while it runs: for the tests.
    #[doc(hidden)]
    #[must_use]
    pub fn browser_versions(&self) -> Option<(u64, u64)> {
        self.browser.server.as_ref().map(Server::versions)
    }

    /// The server's instance id while it runs: for the tests.
    #[doc(hidden)]
    #[must_use]
    pub fn browser_instance(&self) -> Option<String> {
        self.browser.server.as_ref().map(Server::instance)
    }

    /// The address the server listens on, while it does.
    #[must_use]
    pub fn browser_address(&self) -> Option<std::net::SocketAddr> {
        self.browser.server.as_ref().map(Server::addr)
    }

    /// The preferred-port line for Settings ▸ Browser (design §2.2), while the server listens on
    /// a later candidate.
    #[must_use]
    pub fn browser_port_notice(&self) -> Option<String> {
        self.browser
            .server
            .as_ref()
            .and_then(|server| server.port_notice(&crossfx_core::i18n::tr))
    }

    // ------------------------------------------------------------------------------ changing

    /// Choose the speed mode (design §3.2): served at once (`version` and `mode_since` move), and
    /// stored only while remembering is on.
    ///
    /// # Errors
    /// [`SPEED_MODES_HIDDEN`] while the speed modes are hidden.
    pub fn set_speed_mode(&mut self, mode: SpeedMode) -> Result<(), &'static str> {
        if self.speed_modes_hidden() {
            return Err(SPEED_MODES_HIDDEN);
        }
        if mode.is_rate_mode() {
            self.browser.watch.mode_chosen();
        }
        if self.settings.speed_mode != mode {
            self.settings.speed_mode = mode;
            // The saved copy keeps the mode only while remembering, and drops it at Normal.
            if self.settings.speed_mode_remember {
                self.settings_dirty = true;
            }
            // No script has ever connected: the notice that one is needed, unless one polls within
            // 10 s (design §5.2). Once a run.
            if mode.is_rate_mode()
                && self.script_seen() == 0
                && !self.browser.facts_unread
                && !self.browser.script_notice_said
                && self.browser.script_notice_at.is_none()
            {
                self.browser.script_notice_at = Some(Instant::now() + SCRIPT_NOTICE_WAIT);
            }
        }
        self.sync_params_from_state();
        Ok(())
    }

    /// Choose the speed mode from the window, the Lite menu or a tray (`--speed-mode` and D-Bus
    /// call [`App::set_speed_mode`]). While no browser script has ever connected, or the one that
    /// did does not answer, a mode that needs one is greyed there (the owner's decisions of
    /// 2026-12-07): it is not chosen, and the window says at once, every time, what to do, with
    /// «Установить скрипт…». The server starts listening for it, so that a script installed already connects,
    /// and busy ports are found: then their own line is said, with no link that could not work.
    ///
    /// # Errors
    /// As [`App::set_speed_mode`].
    pub fn set_speed_mode_from_the_window(&mut self, mode: SpeedMode) -> Result<(), &'static str> {
        if !self.speed_modes_hidden() {
            self.reflect_speed();
            if self.state.speed_mode_greyed(mode) {
                self.browser.script_awaited = true;
                // A start that failed is tried again for the click.
                self.browser.retry_at = None;
                self.refresh_speed();
                // Asked again: the start may have read that a script was seen.
                if self.state.speed_mode_greyed(mode) {
                    self.say_script_needed();
                    return Ok(());
                }
            }
        }
        self.set_speed_mode(mode)
    }

    /// Choose the speed mode after the one in use (`--next-speed-mode`, the keyboard shortcut),
    /// by the window's rules ([`App::set_speed_mode_from_the_window`]): while a mode is greyed the
    /// mode in use stays and the notice that says why is said. With no window to show
    /// either, the notification is all the answer there is, as for a preset's keybind.
    ///
    /// # Errors
    /// As [`App::set_speed_mode`].
    pub fn next_speed_mode(&mut self) -> Result<(), &'static str> {
        let was = self.settings.speed_mode;
        let all = SpeedMode::ALL;
        let at = all.iter().position(|mode| *mode == was).unwrap_or(0);
        self.set_speed_mode_from_the_window(all[(at + 1) % all.len()])?;
        let mode = self.settings.speed_mode;
        let line = if mode == was {
            crossfx_ui::speed::script_needed_text_in(&crossfx_core::i18n::tr, &self.state.browser)
        } else {
            crossfx_core::i18n::tr_args("Speed mode: %s", &[&crossfx_core::i18n::tr(mode.label())])
        };
        self.notify_out_of_sight(crate::notify::Message::new(line));
        Ok(())
    }

    /// The notice that the browser script is to be installed, with the way there and its link, up
    /// long enough to be read; with every port busy, the line that says so instead: no script could connect, and an install link could
    /// not be made (review ua5).
    fn say_script_needed(&mut self) {
        let browser = &self.state.browser;
        let busy = browser.ports_busy;
        let browser = browser.clone();
        let words = Words::new(move || {
            crossfx_ui::speed::script_needed_text_in(&crossfx_core::i18n::tr, &browser)
        });
        self.raise_notice(words.clone());
        if !busy {
            self.state.notice_link = Some(NoticeLink::BrowserScript);
            self.keep_the_notice_longer();
            self.browser.script_needed = Some(words);
        }
    }

    /// Set a rate mode's rate, snapped to its step and range (design §3.1). A change of the
    /// selected mode's rate is served (`version` moves, `mode_since` does not); any other only
    /// updates the setting.
    pub fn set_speed_rate(&mut self, mode: SpeedMode, rate: f64) {
        if self.settings.set_speed_rate(mode, rate) {
            self.settings_dirty = true;
            self.sync_params_from_state();
        }
    }

    /// Whether `mode` takes `rate` as it stands: in the range its slider has now, which is refused
    /// rather than moved to the nearest end — what is typed is meant, and a mode playing at
    /// another speed than the one asked for would say nothing of it.
    ///
    /// # Errors
    /// The [`RateRefusal`].
    pub fn check_speed_rate(&self, mode: SpeedMode, rate: f64) -> Result<(), RateRefusal> {
        if self.speed_modes_hidden() {
            return Err(RateRefusal::Hidden);
        }
        let ends = |wide| {
            mode.rate_range_in(wide)
                .map(|range| (*range.start(), *range.end()))
        };
        // Neither holds a number that is not finite.
        let holds = |(min, max): (f64, f64)| (min..=max).contains(&rate);
        let wide_on = self.settings.speed_wide_range;
        let Some(range) = ends(wide_on) else {
            return Err(RateRefusal::Normal);
        };
        if holds(range) {
            return Ok(());
        }
        Err(RateRefusal::OutOfRange {
            mode,
            rate,
            range,
            wide: ends(true).filter(|wide| !wide_on && holds(*wide)),
        })
    }

    /// [`App::set_speed_rate`] for what has no slider: the command line, D-Bus and the assistant.
    ///
    /// # Errors
    /// As [`App::check_speed_rate`], and then nothing is changed.
    pub fn set_speed_rate_or_refuse(
        &mut self,
        mode: SpeedMode,
        rate: f64,
    ) -> Result<(), RateRefusal> {
        self.check_speed_rate(mode, rate)?;
        self.set_speed_rate(mode, rate);
        Ok(())
    }

    /// «Keep the original pitch» from the command line and D-Bus, as its tick box sets it.
    ///
    /// # Errors
    /// [`SPEED_MODES_HIDDEN`] while the speed modes, and the box with them, are hidden.
    pub fn set_speed_keep_pitch(&mut self, on: bool) -> Result<(), &'static str> {
        if self.speed_modes_hidden() {
            return Err(SPEED_MODES_HIDDEN);
        }
        self.change_speed_extras(&SettingsAction::SetSpeedKeepPitch(on));
        Ok(())
    }

    /// Set the reverb strength, in per cent, snapped to its step and range.
    pub fn set_reverb_strength(&mut self, percent: u8) {
        if self.settings.set_reverb_strength(percent) {
            self.settings_dirty = true;
            self.sync_params_from_state();
        }
    }

    /// Set Slowed + Reverb's reverb type and acoustic sliders, clamped to their finite ranges.
    pub fn set_reverb_config(&mut self, config: crossfx_core::ReverbConfig) {
        if self.settings.set_reverb_config(config) {
            self.settings_dirty = true;
            self.sync_params_from_state();
        }
    }

    /// Remember the mode across restarts, or not (answer 9.5). Turning it off removes the stored
    /// mode at this save and never changes the current one.
    pub fn set_speed_mode_remember(&mut self, on: bool) {
        if self.settings.speed_mode_remember != on {
            self.settings.speed_mode_remember = on;
            self.settings_dirty = true;
            self.sync_params_from_state();
        }
    }

    /// What Settings ▸ Browser asks of the additions of 1.3.0: the pitch, the wide range, the
    /// reverb in Normal and Speed, the rules for sites and the page tools. Anything else changes
    /// nothing.
    pub(super) fn change_speed_extras(&mut self, action: &SettingsAction) {
        use SettingsAction as A;
        use crossfx_ui::speed::from_hundredths;
        let settings = &mut self.settings;
        let changed = match action {
            A::SetSpeedKeepPitch(on) => {
                std::mem::replace(&mut settings.speed_keep_pitch, *on) != *on
            }
            A::SetSpeedWideRange(on) => settings.set_speed_wide_range(*on),
            A::SetModeReverb { mode, on } => match mode {
                SpeedMode::Original => {
                    std::mem::replace(&mut settings.speed_reverb_in_normal, *on) != *on
                }
                SpeedMode::Speed => {
                    std::mem::replace(&mut settings.speed_reverb_in_speed, *on) != *on
                }
                SpeedMode::Slowed | SpeedMode::SlowedReverb => false,
            },
            A::AddSiteRule {
                site,
                mode,
                hundredths,
            } => normalise_site(site).is_some_and(|site| {
                settings
                    .speed_site_rules
                    .add(SiteRule::new(&site, *mode, hundredths.map(from_hundredths)))
                    // Never the site: the log goes into bug reports.
                    .inspect_err(|err| log::info!("the rule for a site not added: {err:?}"))
                    .is_ok()
            }),
            A::SetSiteRuleMode(index, mode) => settings
                .speed_site_rules
                .get_mut(*index)
                .is_some_and(|rule| {
                    let old = rule.clone();
                    rule.set_mode(*mode);
                    *rule != old
                }),
            A::SetSiteRuleRate(index, hundredths) => settings
                .speed_site_rules
                .get_mut(*index)
                .is_some_and(|rule| {
                    let old = rule.clone();
                    rule.set_rate(hundredths.map(from_hundredths));
                    *rule != old
                }),
            A::RemoveSiteRule(index) => settings.speed_site_rules.remove(*index),
            A::SetPageBadge(on) => settings.page_tools.set_badge(*on),
            A::SetPageHoldRate(hundredths) => settings
                .page_tools
                .set_hold_rate(from_hundredths(*hundredths)),
            A::SetPageKey(action, key) => settings.page_tools.set_key(*action, *key),
            A::UseSuggestedPageKeys => settings.page_tools.use_suggested_keys(),
            A::ClearPageKeys => settings.page_tools.clear_keys(),
            _ => false,
        };
        if changed {
            // As with a mode chosen: should the script not answer, that is to be said once more.
            if matches!(
                action,
                A::SetModeReverb { on: true, .. } | A::AddSiteRule { .. }
            ) {
                self.browser.watch.mode_chosen();
            }
            self.settings_dirty = true;
            self.sync_params_from_state();
        }
    }

    /// Hide the speed modes, or show them again (9.15 b): hidden stops the server, after it has
    /// served Normal for its grace.
    pub fn set_speed_modes_off(&mut self, off: bool) {
        if self.settings.speed_modes_off != off {
            self.settings.speed_modes_off = off;
            self.settings_dirty = true;
            self.sync_params_from_state();
        }
    }

    /// A fresh landing-page link of `kind` (design §5.2): the server starts for it if needed, and
    /// listens for the rest of the run.
    ///
    /// # Errors
    /// The speed modes are hidden, the server cannot listen, or the secrets cannot be saved.
    pub fn browser_link(&mut self, kind: NonceKind) -> Result<String, String> {
        if self.speed_modes_hidden() {
            return Err(SPEED_MODES_HIDDEN.to_owned());
        }
        if self.browser.host.is_none() {
            return Err("the browser server runs only in the running CrossFX".to_owned());
        }
        if self.browser.server.is_none() {
            self.browser.retry_at = None;
            self.start_browser_server(true);
        }
        let Some(server) = &self.browser.server else {
            return Err(match self.browser.error {
                Some("ports_busy") => {
                    "the browser server cannot listen: all four of its ports are busy".to_owned()
                }
                Some("start_failed") => {
                    "the browser server could not start (see the log)".to_owned()
                }
                _ => "the browser server cannot start: browser.toml cannot be read".to_owned(),
            });
        };
        let url = server
            .new_nonce(kind)
            .map_err(|err| format!("no link for the browser script: {err}"))?;
        self.browser.script_awaited = true;
        self.refresh_speed();
        Ok(url)
    }

    /// «Установить скрипт для браузера»: an `install` link opened in the browser; the script
    /// follows in a second tab by itself (design §5.2).
    ///
    /// # Errors
    /// As [`App::browser_link`], or the desktop could not open the link.
    pub fn install_browser_script(&mut self) -> Result<(), String> {
        let url = self.browser_link(NonceKind::Install)?;
        if self
            .browser
            .host
            .as_ref()
            .is_some_and(|host| host.open_urls)
        {
            crate::platform::open_url(&url)?;
        }
        Ok(())
    }

    /// «Проверить» in Settings ▸ Browser (design §5.2, item 6): a `check` link opened in the
    /// browser — the landing page only, which says whether the script answers there. Never opens
    /// the script's own tab.
    ///
    /// # Errors
    /// As [`App::browser_link`], or the desktop could not open the link.
    pub fn check_browser_script(&mut self) -> Result<(), String> {
        let url = self.browser_link(NonceKind::Check)?;
        if self
            .browser
            .host
            .as_ref()
            .is_some_and(|host| host.open_urls)
        {
            crate::platform::open_url(&url)?;
        }
        Ok(())
    }

    /// The notice link buttons «Установить скрипт…» and «Обновить…» (design §5.2), and the tray's
    /// install row: an `install` link opened in the browser. What went wrong is a translated
    /// notice; the details go to the log. Returns whether it went well: the tray's failure is a
    /// notice in a window that may be hidden, which the shell then shows.
    pub fn install_browser_script_or_say(&mut self) -> bool {
        match self.install_browser_script() {
            Ok(()) => true,
            Err(err) => {
                let notice = self.browser_button_failed(&err);
                self.raise_notice(notice);
                false
            }
        }
    }

    /// What the window says when a browser-script button could not do its work (`err`, in
    /// English, goes to the log): the ports-busy line, or "Could not open the link".
    pub(super) fn browser_button_failed(&mut self, err: &str) -> String {
        log::warn!("the browser script's page could not be opened: {err}");
        self.reflect_speed();
        if self.state.browser.ports_busy {
            crossfx_ui::speed::status_line(&self.state.browser)
        } else {
            crossfx_core::i18n::tr("Could not open the link")
        }
    }

    /// Bring the Settings pane's copy of the speed settings up to date with the live ones.
    pub(super) fn copy_speed_settings(&self, state: &mut SettingsState) {
        let live = &self.settings;
        let pane = &mut state.settings;
        pane.speed_modes_off = live.speed_modes_off;
        pane.speed_mode_remember = live.speed_mode_remember;
        pane.speed_mode = live.speed_mode;
        pane.speed_rate_slowed = live.speed_rate_slowed;
        pane.speed_rate_speed = live.speed_rate_speed;
        pane.speed_rate_slowed_reverb = live.speed_rate_slowed_reverb;
        pane.speed_reverb_strength = live.speed_reverb_strength;
        pane.speed_reverb_config = live.speed_reverb_config;
        pane.speed_keep_pitch = live.speed_keep_pitch;
        pane.speed_wide_range = live.speed_wide_range;
        pane.speed_reverb_in_normal = live.speed_reverb_in_normal;
        pane.speed_reverb_in_speed = live.speed_reverb_in_speed;
        pane.speed_site_rules.clone_from(&live.speed_site_rules);
        pane.page_tools.clone_from(&live.page_tools);
    }

    // ------------------------------------------------------------------------------ the window

    /// Bring what the window, the menus and the trays show of the speed modes up to date
    /// (design §3.3, §5.2): the selected and the effective mode, the rates, the strength, the two
    /// switches, and what the browser script is doing.
    pub(super) fn reflect_speed(&mut self) {
        let status = self.browser_status();
        let reverb_trouble = self
            .crossfx_reverb_unavailable()
            .and_then(|reason| match reason {
                ReverbReason::OriginalFxSound => Some(SpeedReverbTrouble::OriginalFxSound),
                ReverbReason::NoOutputLane => Some(SpeedReverbTrouble::NoOutputLane),
                ReverbReason::BrowserNotOnLane => Some(SpeedReverbTrouble::BrowserNotOnLane),
                ReverbReason::ApoCannotApplyReverb => {
                    Some(SpeedReverbTrouble::ApoCannotApplyReverb)
                }
                // Never said by `crossfx_reverb_unavailable`: with the power off the mode is
                // Normal.
                ReverbReason::PowerOff => None,
            });
        // A script polling with the new key: the copies that needed installing again have been.
        if status.frames > 0 {
            self.browser.key_lost = false;
        }
        let scriptcat_unofficial = matches!(
            managers::SCRIPTCAT_STATUS,
            managers::ManagerStatus::ShouldWork | managers::ManagerStatus::Unchecked
        ) && status
            .handlers
            .get(managers::SCRIPTCAT)
            .is_some_and(|&frames| frames > 0);
        let browser = BrowserSummary {
            listening: status.listening.is_some(),
            ports_busy: status.error.as_deref() == Some("ports_busy"),
            frames: status.frames,
            playing: status.playing,
            reverb_in_page: status.reverb_in_page,
            duplicates: status.duplicates,
            unsupported_handlers: status.unsupported_handlers,
            script: status.script,
            oldest_script: status.oldest_script,
            script_seen: status.script_seen,
            script_unknown: self.browser.facts_unread,
            script_silent: self.browser.watch.silent(),
            script_fetched: self.browser.fetched.is_some(),
            last_seen_days: status.last_seen_days,
            reverb_trouble,
            port_line: self.browser_port_notice(),
            stale_install_fetches: status.stale_install_fetches,
            scriptcat_unofficial,
            managers: managers::recommended(managers::SCRIPTCAT_STATUS, &crossfx_core::i18n::tr),
            key_lost: self.browser.key_lost,
        };
        // The trays grey the modes by the one and pick the quick values by the other, and no event
        // of theirs says either.
        if browser.script_missing() != self.state.browser.script_missing()
            || self.settings.speed_wide_range != self.state.speed_wide_range
        {
            self.tray_stale = true;
        }
        let effective = self.effective_speed_mode();
        let hidden = self.settings.speed_modes_hidden();
        let state = &mut self.state;
        state.speed_mode = self.settings.speed_mode;
        state.speed_rates = self.settings.speed_rates();
        state.reverb_strength = self.settings.reverb_strength();
        state.speed_mode_remember = self.settings.speed_mode_remember;
        state.speed_modes_hidden = hidden;
        state.speed_wide_range = self.settings.speed_wide_range;
        state.speed_reverb_in_normal = self.settings.speed_reverb_in_normal;
        state.speed_reverb_in_speed = self.settings.speed_reverb_in_speed;
        state.speed_effective = effective;
        state.browser = browser;
    }

    /// The two notices of the speed modes (design §5.2), each once a run: a mode other than Normal
    /// chosen and no script connected 10 s later, with «Установить скрипт…»; and a polling script
    /// older than the one served, with «Обновить…»; and, once for each install, what to do after
    /// the manager has fetched the script. Read off what [`App::reflect_speed`] set.
    fn speed_notices(&mut self, now: Instant) {
        // With no window in sight it waits for one, as long as it is so.
        if self.fetched_notice_at().is_some_and(|at| now >= at) {
            if let Some(fetched) = &mut self.browser.fetched {
                fetched.notice_at = None;
            }
            self.raise_notice(Words::new(|| crossfx_core::i18n::tr(SCRIPT_FETCHED_NOTICE)));
            self.keep_the_notice_longer();
        }
        if self.browser.script_notice_at.is_some_and(|at| now >= at) {
            self.browser.script_notice_at = None;
            let browser = &self.state.browser;
            if !self.browser.script_notice_said
                && browser.script_missing()
                && self.settings.speed_mode.is_rate_mode()
                && !self.speed_modes_hidden()
            {
                self.browser.script_notice_said = true;
                self.say_script_needed();
            }
        }
        let browser = &self.state.browser;
        if !self.browser.update_notice_said
            && browser
                .oldest_script
                .is_some_and(|oldest| oldest < browser.script)
        {
            self.browser.update_notice_said = true;
            self.raise_notice(Words::new(|| crossfx_core::i18n::tr(SCRIPT_UPDATE_NOTICE)));
            self.state.notice_link = Some(NoticeLink::BrowserScriptUpdate);
        }
    }

    /// The notice just raised stays up for [`LONG_NOTICE`].
    pub(super) fn keep_the_notice_longer(&mut self) {
        if let Some((_, since)) = &mut self.state.notice_clock {
            *since += LONG_NOTICE - NOTICE_LIFETIME;
        }
    }

    /// Take the notice down if it is the one of `key`: what it asks for is done.
    fn take_down_the_script_notice(&mut self, key: &'static str) {
        self.take_down_the_notice(&Words::new(move || crossfx_core::i18n::tr(key)));
    }

    pub(super) fn take_down_the_notice(&mut self, words: &Words) {
        if self.is_up(words) {
            self.state.dismiss_notification();
        }
    }

    /// What [`ScriptWatch`] judges on.
    fn script_facts(&self) -> Facts {
        let heard = self.browser.server.as_ref().map(Server::heard);
        let questions = heard.unwrap_or_default();
        Facts {
            listening: heard.is_some() && !self.speed_modes_hidden(),
            questions: questions.questions,
            last: Duration::from_millis(questions.last_ms),
            seen: questions.questions > 0 || self.script_seen() > 0,
            needs_script: self.speed_needs_the_script(),
        }
    }

    /// When the window says what to do after the manager has fetched the script.
    fn fetched_notice_at(&self) -> Option<Instant> {
        self.browser
            .fetched
            .and_then(|fetched| fetched.notice_at)
            .filter(|_| self.in_sight())
    }

    /// The engine's word on whether a browser can be heard through CrossFX.
    pub(super) fn browser_audible(&mut self, audible: bool) {
        self.browser.watch.audible(audible, Instant::now());
    }

    /// Whether the script still answers, at `now`, and whether one answers after an install; what
    /// is due is said in [`App::speed_notices`]. Whether the user is to be told that it does not.
    fn tend_the_script(&mut self, now: Instant) -> bool {
        let step = self.browser.watch.step(self.script_facts(), now);
        if let Some(watch) = step.watch {
            self.send(UiToAudio::WatchBrowsers(watch));
        }
        if step.over {
            self.take_down_the_script_notice(SCRIPT_SILENT_NOTICE);
            if let Some(needed) = self.browser.script_needed.take() {
                self.take_down_the_notice(&needed);
            }
        }
        if let Some(server) = &self.browser.server {
            let current = server.heard().current;
            let mut answered = false;
            if let Some(fetched) = &mut self.browser.fetched {
                answered = current > fetched.current;
                // A server started since the fetch counts from zero again (pa4).
                fetched.current = fetched.current.min(current);
            }
            if answered {
                self.browser.fetched = None;
            }
            if self.browser.watch.waits_for_a_question() || self.browser.fetched.is_some() {
                server.tell_when_heard();
            }
            if answered {
                self.take_down_the_script_notice(SCRIPT_FETCHED_NOTICE);
            }
        }
        step.tell
    }

    /// The notice that the script does not answer, or that one is needed where none ever did: in
    /// the window, and on the desktop unless the window has the focus. The user has just started
    /// something in the browser, which may well cover the window.
    fn tell_of_a_silent_script(&mut self) {
        if !self.script_facts().seen {
            if std::mem::replace(&mut self.browser.script_notice_said, true) {
                return;
            }
            self.browser.script_notice_at = None;
            self.say_script_needed();
        } else {
            self.raise_notice(Words::new(|| crossfx_core::i18n::tr(SCRIPT_SILENT_NOTICE)));
            self.state.notice_link = Some(NoticeLink::BrowserScript);
            self.keep_the_notice_longer();
        }
        if !self.in_sight() || !self.window_focused {
            let line = self.state.notification.clone().unwrap_or_default();
            self.notify(crate::notify::Message::alert(line));
        }
    }

    /// The speed modes as the trays show them ([`crate::tray::TraySpeed`]).
    #[must_use]
    pub fn tray_speed(&self) -> crate::tray::TraySpeed {
        let mode = self.settings.speed_mode;
        crate::tray::TraySpeed {
            hidden: self.speed_modes_hidden(),
            mode,
            rate: self
                .settings
                .speed_rates()
                .rate(mode)
                .map(crossfx_ui::speed::hundredths),
            wide: self.settings.speed_wide_range,
            effective: self.effective_speed_mode(),
            remember: self.settings.speed_mode_remember,
            script_missing: self.state.browser.script_missing(),
        }
    }

    // ------------------------------------------------------------------------------ internal

    /// The original FxSound's warning was heard (Windows): the output lane stands aside.
    /// The audio thread translates the warning in the language of its moment: it is recognised in
    /// any of the tables, so that a language changed in between does not hide it (pb9).
    pub(super) fn original_fxsound_heard(&mut self, message: &str) {
        if is_original_fxsound_warning(message) {
            self.browser.original_running = true;
        }
    }

    /// The output lane processes: the original FxSound, if it ran, has quit. Not its attaching:
    /// while the original runs the lane stays on its device, playing nothing (`wasapi`).
    pub(super) fn output_lane_processing(&mut self) {
        self.browser.original_running = false;
    }

    /// Act on what the server said, keep it listening as wanted, and say what is due. Every
    /// poll.
    pub(super) fn poll_browser(&mut self, now: Instant) {
        self.refresh_speed_at(now);
    }

    /// Act on what the server said: the gate's edges, the install tab, the counts. Right after
    /// every publish too, whose own gate edge it then hears at once.
    fn take_browser_events(&mut self, now: Instant) {
        let events: Vec<BrowserEvent> = self.browser.rx.try_iter().collect();
        let mut counts = false;
        for event in events {
            match event {
                BrowserEvent::Engaged(engaged) => self.browser.engaged = engaged,
                BrowserEvent::Tail(end) => {
                    if let Some(engine) = self.engine.as_ref() {
                        engine.send_event(DeviceDirection::Output, DspEvent::ReverbTail(end));
                    }
                }
                BrowserEvent::OpenScript { url } => {
                    if self
                        .browser
                        .host
                        .as_ref()
                        .is_some_and(|host| host.open_urls)
                        && let Err(err) = crate::platform::open_url(&url)
                    {
                        log::warn!("could not open the browser script's install tab: {err}");
                    }
                }
                BrowserEvent::Clients => counts = true,
                // Judged right after ([`App::tend_the_script`]); the script's revision is known.
                BrowserEvent::ScriptHeard => counts = true,
                BrowserEvent::ScriptFetched { current } => {
                    self.browser.fetched = Some(Fetched {
                        current,
                        notice_at: Some(now + FETCHED_NOTICE_WAIT),
                    });
                }
            }
        }
        if counts && let Some(server) = &self.browser.server {
            let status = server.status();
            self.browser.facts.script_seen = status.script_seen;
            self.browser.facts.key = true;
        }
    }

    /// When the stream has something to say that nothing will wake the controller for.
    pub(super) fn speed_deadline(&self) -> Option<Instant> {
        self.browser
            .speed_due
            .into_iter()
            .chain(self.browser.browser_due)
            .chain(
                self.browser
                    .retry_at
                    .filter(|_| self.browser_server_wanted()),
            )
            // The notice that the browser script is needed.
            .chain(self.browser.script_notice_at)
            .chain(self.fetched_notice_at())
            .chain(
                self.browser
                    .watch
                    .deadline(self.script_facts(), Instant::now()),
            )
            // The end of a linger, when the server is to stop.
            .chain(self.browser.unwanted_since.and_then(|since| {
                let linger = self.browser.host.as_ref()?.linger;
                self.browser.server.as_ref().map(|_| since + linger)
            }))
            .min()
    }

    /// Bring everything the speed modes drive up to date: the server running or not, what it
    /// serves, the speakers' Hall, and the stream.
    pub(super) fn refresh_speed(&mut self) {
        self.refresh_speed_at(Instant::now());
    }

    fn refresh_speed_at(&mut self, now: Instant) {
        // Forgotten only with no engine: a new engine looks for the original afresh and says it
        // again if it still runs. A lane switched off and on again keeps the engine's own memory
        // of the original, which says nothing new as the lane stands aside again, so the flag is
        // kept; while the lane is off, `no_output_lane` wins anyway (review finding R1).
        if !self.has_audio() {
            self.browser.original_running = false;
        }
        self.keep_the_server_as_wanted(now);
        if let Some(server) = &self.browser.server {
            server.publish(self.browser_snapshot());
        }
        self.take_browser_events(now);
        // Keep the raw gate, not the served `crossfx_engaged`: the latter falls while
        // `crossfx_available` is false, which would withhold the Custom APO blob that proves
        // the capability. A stopped server leaves no gate up.
        self.browser.engaged = self
            .browser
            .server
            .as_ref()
            .is_some_and(Server::wants_reverb);
        let silent = self.tend_the_script(now);
        self.reflect_speed();
        self.speed_notices(now);
        if silent {
            self.tell_of_a_silent_script();
        }
        // The gate's edges and the lane's availability reach the speakers here; every other
        // change of the snapshot goes through `sync_params_from_state`.
        let reverb = self.mode_reverb();
        if self.params_sent_reverb != reverb {
            self.params_sent_reverb = reverb;
            let params = self.played_params();
            if let Some(engine) = self.engine.as_mut() {
                engine.set_params(params);
            }
        }
        self.say_speed(now);
        self.say_browser(now);
    }

    /// Start or stop the server as [`App::browser_server_wanted`] says.
    fn keep_the_server_as_wanted(&mut self, now: Instant) {
        let wanted = self.browser_server_wanted();
        if self.browser.server.is_some() {
            if wanted {
                self.browser.unwanted_since = None;
            } else if self.browser_lingers(now) {
                // Normal chosen a moment ago: still listening, serving Normal.
            } else {
                self.browser.unwanted_since = None;
                self.stop_browser_server_now();
            }
            return;
        }
        self.browser.unwanted_since = None;
        if !wanted {
            self.browser.error = None;
            self.browser.retry_at = None;
            return;
        }
        if self.browser.retry_at.is_some_and(|at| now < at) {
            return;
        }
        self.start_browser_server(false);
    }

    /// Whether a server no longer wanted stays a little longer: only while the speed modes are
    /// shown (hiding them stops it at once) and for [`SERVER_LINGER`] since it stopped being
    /// wanted.
    fn browser_lingers(&mut self, now: Instant) -> bool {
        let Some(linger) = self.browser.host.as_ref().map(|host| host.linger) else {
            return false;
        };
        if self.speed_modes_hidden() || linger.is_zero() {
            return false;
        }
        let since = *self.browser.unwanted_since.get_or_insert(now);
        now.duration_since(since) < linger
    }

    /// Start the server now; on failure, say why in the status and try again later. A server
    /// still stopping on its thread is waited for only when `wait_for_stop` (an explicit request
    /// for a link); otherwise the start comes back for it shortly, and the GUI thread never waits
    /// out its grace (pb6).
    fn start_browser_server(&mut self, wait_for_stop: bool) {
        let Some(host) = self.browser.host.as_mut() else {
            return;
        };
        if let Some(stopping) = self.browser.stopping.take() {
            if !wait_for_stop && !stopping.is_finished() {
                self.browser.stopping = Some(stopping);
                self.browser.retry_at = Some(Instant::now() + STOPPING_POLL);
                return;
            }
            let _ = stopping.join();
        }
        // A retry after a held file does not wait for the holder on the GUI thread again.
        let retrying = self.browser.error.is_some();
        let loaded = match (&host.file_path, &host.memory) {
            (Some(path), _) if retrying => BrowserFile::load_now(path),
            (Some(path), _) => BrowserFile::load(path),
            (None, Some(file)) => Ok((file.clone(), Origin::Read)),
            (None, None) => BrowserFile::new().map(|file| (file, Origin::Created)),
        };
        let (file, origin) = match loaded {
            Ok(loaded) => loaded,
            Err(err) => {
                log::warn!("the browser server cannot read its secrets: {err}");
                self.browser.error = Some("secrets_unreadable");
                self.browser.retry_at = Some(Instant::now() + RETRY_INTERVAL);
                return;
            }
        };
        let tx = self.browser.tx.clone();
        let waker = host.waker.clone();
        let notify = Arc::new(move |event: BrowserEvent| {
            let _ = tx.send(event);
            if let Some(waker) = &waker {
                waker.wake();
            }
        });
        let config = ServerConfig {
            ports: host
                .ports
                .clone()
                .unwrap_or_else(|| browser::port_order(file.last_port)),
            file: file.clone(),
            file_path: host.file_path.clone(),
            file_origin: origin,
            scriptcat: managers::SCRIPTCAT_STATUS,
            stop_grace: host.stop_grace,
            rate_limit: browser::RATE_LIMIT,
            notify,
        };
        match Server::start(config) {
            Ok(server) => {
                log::info!("browser server: listening on {}", server.addr());
                self.browser.error = None;
                self.browser.retry_at = None;
                // As `read_browser_facts` has it, for the file held at that time.
                self.browser.script_awaited |= self.browser.facts_unread && origin == Origin::Read;
                self.browser.facts_unread = false;
                self.browser.facts = FileFacts {
                    key: true,
                    script_seen: file.script_seen,
                    last_seen_day: file.last_seen_day,
                };
                let port_notice = server.port_notice(&crossfx_core::i18n::tr);
                server.publish(self.browser_snapshot());
                self.browser.server = Some(server);
                if let Some(notice) = port_notice {
                    self.raise_notice(notice);
                }
                if origin == Origin::Regenerated && !self.browser.reinstall_said {
                    self.browser.reinstall_said = true;
                    self.browser.key_lost = true;
                    self.raise_notice(Words::new(|| crossfx_core::i18n::tr(REINSTALL_NOTICE)));
                }
            }
            Err(err) => self.browser_start_failed(&err),
        }
    }

    /// A start that failed: why, in the status, and a retry later. Busy ports are `ports_busy`;
    /// a thread or the random source is `start_failed`, never reported as busy ports (pa10, pb7).
    fn browser_start_failed(&mut self, err: &StartError) {
        log::warn!("browser server: {err}");
        self.browser.error = Some(match err {
            StartError::PortsBusy => "ports_busy",
            StartError::Io(_) => "start_failed",
        });
        self.browser.retry_at = Some(Instant::now() + RETRY_INTERVAL);
    }

    /// Stop the server: Normal served for its grace (on a thread of its own while the app runs),
    /// then the port closed. The gate is down from now on.
    fn stop_browser_server_now(&mut self) {
        let Some(server) = self.browser.server.take() else {
            return;
        };
        let status = server.status();
        self.browser.facts.script_seen = status.script_seen;
        self.browser.facts.last_seen_day = status.last_seen_days.map(|days| {
            browser::secrets::unix_day(std::time::SystemTime::now()).saturating_sub(days)
        });
        self.browser.engaged = false;
        let background = self
            .browser
            .host
            .as_ref()
            .is_some_and(|host| host.stop_in_background);
        if background {
            match std::thread::Builder::new()
                .name("crossfx-browser-stop".to_owned())
                .spawn(move || server.stop())
            {
                Ok(handle) => self.browser.stopping = Some(handle),
                Err(err) => log::warn!("browser server: no thread to stop it on: {err}"),
            }
        } else {
            server.stop();
        }
        log::info!("browser server: stopped");
    }

    /// What [`AppEvent::SpeedMode`] would say now.
    fn speed_said_now(&self) -> SpeedSaid {
        let mode = self.settings.speed_mode;
        SpeedSaid {
            mode,
            effective: self.effective_speed_mode(),
            rate: self.settings.speed_rates().rate(mode),
            strength: self.settings.reverb_strength().percent(),
            hidden: self.speed_modes_hidden(),
            remember: self.settings.speed_mode_remember,
        }
    }

    /// What [`AppEvent::Browser`] would say now.
    fn browser_said_now(&self) -> BrowserSaid {
        let status = self.browser_status();
        let (reverb, reason) = self.reverb_state();
        BrowserSaid {
            listening: status.listening,
            error: status.error,
            frames: status.frames,
            playing: status.playing,
            reverb: reverb.key(),
            reverb_reason: reason.map(ReverbReason::key),
            script_seen: status.script_seen,
            script_silent: self.script_silent(),
            uncontrolled: status.uncontrolled,
            rate_retries: status.rate_retries,
            rate_cured: status.rate_cured,
            rate_failed: status.rate_failed,
        }
    }

    /// Take the stream's record from the controller as it is: start-up is not news.
    pub(super) fn speed_stream_starts_here(&mut self) {
        self.browser.said = Some(self.speed_said_now());
        self.browser.browser_said = self.browser_said_now();
        self.browser.speed_due = None;
        self.browser.browser_due = None;
        self.browser.speed_last = None;
        self.browser.browser_last = None;
    }

    /// Say a speed-mode change: at once for the mode, the switches and the effective mode; a
    /// rate or strength change at most once per [`WATCH_INTERVAL`], the last value always.
    fn say_speed(&mut self, now: Instant) {
        let current = self.speed_said_now();
        let Some(said) = self.browser.said else {
            self.browser.said = Some(current);
            return;
        };
        if said == current {
            self.browser.speed_due = None;
            return;
        }
        let at_once = said.mode != current.mode
            || said.effective != current.effective
            || said.hidden != current.hidden
            || said.remember != current.remember;
        let free = self
            .browser
            .speed_last
            .is_none_or(|last| now.duration_since(last) >= WATCH_INTERVAL);
        if at_once || free || self.browser.speed_due.is_some_and(|due| due <= now) {
            self.browser.said = Some(current);
            self.browser.speed_last = Some(now);
            self.browser.speed_due = None;
            self.events.push(AppEvent::SpeedMode {
                mode: current.mode,
                effective: current.effective,
                rate: current.rate,
                strength: current.strength,
                hidden: current.hidden,
                remember: current.remember,
            });
        } else if self.browser.speed_due.is_none() {
            self.browser.speed_due = self.browser.speed_last.map(|last| last + WATCH_INTERVAL);
        }
    }

    /// Say the browser's state, at most once per [`WATCH_INTERVAL`].
    fn say_browser(&mut self, now: Instant) {
        let current = self.browser_said_now();
        if current == self.browser.browser_said {
            self.browser.browser_due = None;
            return;
        }
        let free = self
            .browser
            .browser_last
            .is_none_or(|last| now.duration_since(last) >= WATCH_INTERVAL);
        if free || self.browser.browser_due.is_some_and(|due| due <= now) {
            self.browser.browser_last = Some(now);
            self.browser.browser_due = None;
            self.events.push(AppEvent::Browser {
                listening: current.listening.clone(),
                error: current.error.clone(),
                frames: current.frames,
                playing: current.playing,
                reverb: current.reverb,
                reverb_reason: current.reverb_reason,
                script_seen: current.script_seen,
                script_silent: current.script_silent,
                uncontrolled: current.uncontrolled,
                rate_retries: current.rate_retries,
                rate_cured: current.rate_cured,
                rate_failed: current.rate_failed,
            });
            self.browser.browser_said = current;
        } else if self.browser.browser_due.is_none() {
            self.browser.browser_due = self.browser.browser_last.map(|last| last + WATCH_INTERVAL);
        }
    }
}

#[cfg(test)]
mod tests;
