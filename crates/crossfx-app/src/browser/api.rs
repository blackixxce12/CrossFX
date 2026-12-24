//! The routes and the state behind them (design §2.2, §2.3, §7.2): everything the server answers,
//! with no thread and no socket, so that the tests drive it with a fake clock.
//!
//! [`Core`] holds the served snapshot (`version`, `mode_since`, the effective mode and rate, the
//! reverb parameters, `crossfx_available`, `crossfx_engaged`), the clients table the scripts'
//! heartbeats fill, the install nonces and the counters of the status. The server
//! ([`super::Server`]) keeps one behind a mutex; workers call [`Core::handle`] per request and
//! [`Core::housekeep`] at most every 250 ms.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::Serialize;

use crossfx_core::{PageTools, ResolvedRule, SpeedMode, TailEnd};

use super::NonceKind;
use super::http::{Request, Response};
use super::managers::{self, ManagerStatus};
use super::page::{self, EXPIRED_CSP, LANDING_CSP, Landing, PAGE_JS};
use super::script::{self, SiteLists};
use super::secrets::{Secrets, constant_time_eq};
use super::site_print::{self, PrintKey};

/// How long a nonce lives (design §2.2: 10 minutes, any number of fetches).
pub const NONCE_LIFE_MS: u64 = 10 * 60 * 1000;
/// The fallback for opening the install tab when the landing page never loads (design §5.2).
pub const OPEN_FALLBACK_MS: u64 = 10_000;
/// How long a client entry lives after its last poll (Chrome's once-a-minute timers included).
pub const CLIENT_LIFE_MS: u64 = 90_000;
/// How long a frame's last report counts its players (`playing`, `reverb_in_page`,
/// `pending_in_page` and `uncontrolled` of the status): a frame that plays polls about twice a
/// second, a throttled one every second, so a longer silence is a closed or reloaded page (live
/// check, b5). What says which scripts are about keeps [`CLIENT_LIFE_MS`].
pub const PLAYERS_LIFE_MS: u64 = 5000;
/// The most client entries kept; the least recently seen goes first.
pub const MAX_CLIENTS: usize = 256;
/// The most live nonces kept; the oldest goes first.
pub const MAX_NONCES: usize = 32;
/// How long a report keeps the reverb gate up (design §2.3: the falling edge 1.5 s after the
/// last report that needed it).
pub const GATE_HOLD_MS: u64 = 1500;
/// How old a frame's last request for the reverb may be, beyond the hold, when the gate falls and
/// the frame is asked whether it still plays ([`Client::plays_on`]): housekeeping's slack.
const FALL_SLACK_MS: u64 = 1000;
/// A reverb engaged again this soon after its sound stopped may find the last tail still fading.
const REPLAY_MS: u64 = 1000;
/// The shortest spacing of version bumps for a rate, strength or reverb-state change (a slider
/// drag): at most four a second, and the last value once the drag stops (design §2.2).
pub const COALESCE_MS: u64 = 250;
/// The spacing of housekeeping rounds.
pub const HOUSEKEEPING_MS: u64 = 250;
/// The shortest spacing of the "clients changed" event to the app.
pub const COUNTS_EVENT_MS: u64 = 1000;
/// The slowest and fastest rate the server ever serves.
pub const RATE_LIMITS: (f64, f64) = crossfx_core::speed::WIDE_RATE_LIMITS;
/// The slowest and fastest rate served to a script before [`FIRST_WIDE_REV`]: it takes anything
/// outside them for no rate at all and would switch the mode off.
pub const OLD_RATE_LIMITS: (f64, f64) = (0.5, 2.0);
/// The first script revision that takes [`RATE_LIMITS`], the reverb outside Slowed + Reverb, the
/// rules for sites and the page tools (CrossFX 1.3.0).
pub const FIRST_WIDE_REV: u16 = 8;
/// The longest line of [`ServedPage::text`], in characters; the script refuses a longer one.
pub const PAGE_TEXT_MAX: usize = 60;
/// The poll interval the scripts are told while playing.
pub const POLL_MS: u32 = 500;
/// The largest count a report may carry; larger values are clamped (versions are not).
pub const COUNT_MAX: u16 = 999;

/// The reverb parameters served in Slowed + Reverb: the type and all seven controls, so that
/// the in-page reverb follows the settings sliders and the tuning override with no script change
/// (design §2.3). The default Hall keeps the same values and rounding as 1.1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ReverbParams {
    /// The acoustic type's canonical key: `room`, `hall`, `plate`, `ambient` or `cathedral`.
    pub algorithm: &'static str,
    /// The strength / wet-dry mix, 10–100 % (informational for the script).
    pub strength: u8,
    /// Pre-delay, ms.
    pub pre_ms: f32,
    /// High-pass corner, Hz.
    pub hp_hz: f32,
    /// Wet low-pass corner, Hz; at or above 19500 it is bypassed.
    pub lp_hz: f32,
    /// Damping corner, Hz.
    pub damp_hz: f32,
    /// The tail length of the effective decay, s.
    pub rt60_s: f32,
    /// The effective wet level, dB (−12–0; the page caps its own at −1).
    pub wet_db: f32,
    /// Stereo width multiplier (1 is natural).
    pub stereo_width: f32,
}

impl ReverbParams {
    fn round(value: f32, places: i32) -> f32 {
        let scale = 10_f32.powi(places);
        (value * scale).round() / scale
    }

    /// The parameters at `strength` under `tuning` (the legacy default Hall), rounded for the
    /// wire.
    #[must_use]
    pub fn new(strength: u8, tuning: &crossfx_core::reverb::HallTuning) -> Self {
        let settings = tuning.settings(strength);
        Self {
            algorithm: crossfx_core::ReverbAlgorithm::Hall.key(),
            strength: crossfx_core::reverb::clamp_strength(strength),
            pre_ms: Self::round(settings.pre_ms, 1),
            hp_hz: Self::round(settings.hp_hz, 1),
            lp_hz: 20_000.0,
            damp_hz: Self::round(settings.damp_hz, 0),
            rt60_s: Self::round(settings.rt60_s, 2),
            wet_db: Self::round(settings.wet_db, 2),
            stereo_width: 1.0,
        }
    }

    /// The parameters of a resolved snapshot ([`crossfx_core::ReverbConfig::resolve`]).
    #[must_use]
    pub fn from_resolved(params: &crossfx_core::ReverbDspParams) -> Self {
        Self {
            algorithm: params.algorithm.key(),
            strength: crossfx_core::reverb::clamp_strength(params.strength),
            pre_ms: Self::round(params.pre_delay_ms, 1),
            hp_hz: Self::round(params.hp_hz, 1),
            lp_hz: Self::round(params.lp_hz, 1),
            damp_hz: Self::round(params.damping_hz, 0),
            rt60_s: Self::round(params.rt60_s, 2),
            wet_db: Self::round(params.wet_db, 2),
            stereo_width: Self::round(params.stereo_width, 2),
        }
    }
}

/// The words of the panel the CFX badge opens: the name each has in `page.text`, and its English,
/// the key of the translation tables.
pub const PAGE_TEXT: [(&str, &str); 11] = [
    ("mode", "Speed mode of CrossFX"),
    ("rule", "Rule for this site"),
    ("tab", "This tab only"),
    ("slower", "Slower"),
    ("faster", "Faster"),
    ("reset", "Normal speed"),
    ("set_a", "Set A"),
    ("set_b", "Set B"),
    ("stop", "Stop repeat"),
    ("hide", "Hide until reload"),
    ("live", "Live stream: the speed stays normal"),
];

/// One key of [`ServedPage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ServedKey {
    /// What it does ([`crossfx_core::PageAction::key`]).
    pub a: &'static str,
    /// Its `KeyboardEvent.code`.
    pub c: &'static str,
    /// Whether Shift is held with it.
    pub s: bool,
}

/// The page tools as served, `page` of `/v1/state`: the settings' own, and the badge's words in
/// the interface language, so that another language in the window is another snapshot.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServedPage {
    /// Whether pages with a player show the CFX badge.
    pub badge: bool,
    /// The speed while the Hold key is down.
    pub hold_rate: f64,
    /// «Keep the original pitch», for a speed the user sets on the page: in Normal the frame's
    /// own `preserves_pitch` says nothing of it.
    pub keep_pitch: bool,
    /// The keys.
    pub keys: Vec<ServedKey>,
    /// [`PAGE_TEXT`], translated; empty without the badge, which alone shows words.
    pub text: BTreeMap<&'static str, String>,
}

impl ServedPage {
    /// `tools` as served; `None` when nothing in them is on.
    #[must_use]
    pub fn new(tools: &PageTools, keep_pitch: bool, tr: &dyn Fn(&str) -> String) -> Option<Self> {
        let words = if tools.badge() { &PAGE_TEXT[..] } else { &[] };
        tools.is_active().then(|| Self {
            badge: tools.badge(),
            hold_rate: tools.hold_rate(),
            keep_pitch,
            keys: tools
                .keys()
                .map(|(action, key)| ServedKey {
                    a: action.key(),
                    c: key.code(),
                    s: key.shift(),
                })
                .collect(),
            text: words
                .iter()
                .map(|&(name, page_word)| {
                    (name, tr(page_word).chars().take(PAGE_TEXT_MAX).collect())
                })
                .collect(),
        })
    }
}

/// What the app hands the server: the effective state (design §2.3). `mode` and `rate` are the
/// effective ones: Normal (no rate) with the power off, at «Like the original» = Everything, or
/// with Normal selected. With the power off or the speed modes hidden there is no rule, no page
/// tool and no reverb either.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The effective mode.
    pub mode: SpeedMode,
    /// The selected mode's rate; ignored in Normal.
    pub rate: Option<f64>,
    /// The reverb parameters; served only to a frame whose players get the reverb.
    pub reverb: Option<ReverbParams>,
    /// Whether CrossFX's own reverb can sound: false with `reverb_reason` `original_fxsound`,
    /// `no_output_lane` or `browser_not_on_lane` (design §2.3, §5.4).
    pub crossfx_available: bool,
    /// «Keep the original pitch»: a rate leaves the pitch where it is.
    pub keep_pitch: bool,
    /// Whether the players get the reverb in `mode` ([`crossfx_core::Settings::mode_has_reverb`]);
    /// in Slowed + Reverb they do whatever this says.
    pub reverb_on: bool,
    /// The rules for sites that act. They never leave CrossFX: a frame is told its own state.
    pub rules: Arc<[ResolvedRule]>,
    /// The page tools, when any is on.
    pub page: Option<Arc<ServedPage>>,
}

impl Snapshot {
    /// Normal speed, nothing else: what the server serves before the app's first snapshot and
    /// while it stops.
    #[must_use]
    pub fn normal() -> Self {
        Self {
            mode: SpeedMode::Original,
            rate: None,
            reverb: None,
            crossfx_available: true,
            keep_pitch: false,
            reverb_on: false,
            rules: Arc::default(),
            page: None,
        }
    }

    /// The snapshot as served: no rate in Normal, the rates clamped to [`RATE_LIMITS`] and rounded
    /// to the setting's step, the reverb only when some frame may get it.
    #[must_use]
    pub fn normalised(self) -> Self {
        let clean = |mode: SpeedMode, rate: Option<f64>| {
            let default = mode.default_rate()?;
            let rate = rate.filter(|rate| rate.is_finite()).unwrap_or(default);
            Some((rate.clamp(RATE_LIMITS.0, RATE_LIMITS.1) * 100.0).round() / 100.0)
        };
        let reverb_on = (self.reverb_on || self.mode.has_reverb()) && self.reverb.is_some();
        let reverb = self
            .reverb
            .filter(|_| reverb_on || self.rules.iter().any(|rule| rule.reverb_on));
        let rules = self
            .rules
            .iter()
            .map(|rule| ResolvedRule {
                host: rule.host.clone(),
                mode: rule.mode,
                rate: clean(rule.mode, rule.rate),
                reverb_on: rule.reverb_on && reverb.is_some(),
            })
            .collect();
        Self {
            rate: clean(self.mode, self.rate),
            reverb,
            reverb_on,
            rules,
            ..self
        }
    }

    /// Whether what some frame does — not how fast or how loud — differs from `old`: the frames
    /// begin anew then (`mode_since`), and a report from before it asks for no reverb. A rule's
    /// speed is left out, as a mode's own is: a slider drag moves it.
    fn begins_anew(&self, old: &Self) -> bool {
        self.mode != old.mode
            || self.reverb_on != old.reverb_on
            || self.rules.len() != old.rules.len()
            || self.rules.iter().zip(old.rules.iter()).any(|(new, old)| {
                new.host != old.host || new.mode != old.mode || new.reverb_on != old.reverb_on
            })
    }

    /// What the frame that `rule` stands for, or none does, is served.
    fn frame(&self, rule: Option<&ResolvedRule>) -> Frame {
        rule.map_or(
            Frame {
                mode: self.mode,
                rate: self.rate,
                reverb_on: self.reverb_on,
                rule: false,
            },
            |rule| Frame {
                mode: rule.mode,
                rate: rule.rate,
                reverb_on: rule.reverb_on,
                rule: true,
            },
        )
    }
}

/// One frame's own state: its site's rule, or what every other frame has.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    mode: SpeedMode,
    rate: Option<f64>,
    reverb_on: bool,
    /// Whether it is a rule's.
    rule: bool,
}

impl Frame {
    /// All of it but the rate.
    const fn state(&self) -> FrameState {
        FrameState {
            mode: self.mode,
            reverb_on: self.reverb_on,
            rule: self.rule,
        }
    }

    /// The rate as a script of `revision` takes it.
    fn rate_for(&self, revision: u16) -> Option<f64> {
        let (min, max) = if revision < FIRST_WIDE_REV {
            OLD_RATE_LIMITS
        } else {
            RATE_LIMITS
        };
        self.rate.map(|rate| rate.clamp(min, max))
    }
}

/// What the server tells the app, through the existing waking channel (design §2.2: edges at
/// once, counts at most once a second).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserEvent {
    /// The sound that fed CrossFX's Hall ended: its tail fades away. Never while another frame's
    /// track still needs the Hall, whose one room both share.
    Tail(TailEnd),
    /// Open the install script in a second tab, once per `install` nonce: the landing page has
    /// loaded (its `page.js` or `seen` was asked for), or 10 s passed without it (design §5.2).
    OpenScript {
        /// `http://127.0.0.1:<port>/install/<N>/crossfx.user.js`.
        url: String,
    },
    /// The reverb gate's edge: CrossFX's Hall should engage (true) or disengage (false).
    Engaged(bool),
    /// The clients or the status counts changed.
    Clients,
    /// A manager fetched the script through an install link, the first time for that link;
    /// [`Heard::current`] as it was then.
    ScriptFetched {
        /// The questions of scripts of the revision served, up to then.
        current: u64,
    },
    /// A script asked something: the first time since [`Core::tell_when_heard`].
    ScriptHeard,
}

/// What the server has heard of the scripts since it started (`hello` and `state`, with the key).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Heard {
    /// Their questions.
    pub questions: u64,
    /// How long ago the last one came; zero before the first.
    pub last_ms: u64,
    /// The questions of scripts of the revision served, or a newer one.
    pub current: u64,
}

/// What a frame does, but for its speed: one that goes on with it goes on holding the reverb gate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FrameState {
    mode: SpeedMode,
    reverb_on: bool,
    /// Whether it is the state a rule gives.
    rule: bool,
}

/// One frame's last report (design §2.3, the clients table).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Client {
    seen_ms: u64,
    d: bool,
    m: u16,
    p: u16,
    r: u16,
    q: u16,
    x: u16,
    t: bool,
    h: String,
    e: String,
    j: bool,
    w: String,
    o: bool,
    s: u16,
    k: u64,
    v: u64,
    /// What this frame was to do when it reported: its mode, and whether its players get the
    /// reverb, by a rule for its site or as every other frame.
    state: FrameState,
    /// The version at which that began, as far as this frame's reports tell: a report from before
    /// it asks for no reverb.
    since: u64,
    /// The time and version of this frame's last report that asked for CrossFX's reverb: the gate
    /// holds 1.5 s past it, whatever the frame reports since (design §2.3, §4.6).
    need: Option<(u64, u64)>,
    /// How many times the sound CrossFX's reverb plays for has ended or moved in this frame, as a
    /// counter modulo 1000 (`z`; a script before revision 5 sends none).
    z: Option<u16>,
    /// The speeds the script did not hear although `playbackRate` had them (`f`; only once there is
    /// one, and never from a script before 1.3.0): written again, cured by that, given up.
    f: [u16; 3],
    /// Its players went out of the status's counts when the frame fell silent
    /// ([`PLAYERS_LIFE_MS`]), and the app was told: told again if it comes back.
    lapsed: bool,
}

impl Client {
    /// Whether the status counts this frame's players at `now_ms`.
    fn counts_players(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.seen_ms) < PLAYERS_LIFE_MS
    }

    /// Whether it has any to count.
    fn has_players(&self) -> bool {
        // `r` and `q` are among `p`.
        self.p > 0 || self.x > 0
    }

    /// Whether this report asks for CrossFX's reverb: this frame is to have it, and an audible
    /// element the script controls is neither reverbed in the page nor pending.
    fn asks_reverb(&self) -> bool {
        self.state.reverb_on && u32::from(self.p) > u32::from(self.r) + u32::from(self.q)
    }

    /// Whether this frame holds the gate at `now_ms`: a report asked for the reverb within the
    /// last 1.5 s, at the version its state began at or a later one. `gate_since` is when the
    /// common state last began ([`Core::gate_since`]), which ends what every frame without a rule
    /// asked for at once; a frame with one goes by its own reports.
    fn holds_gate(&self, now_ms: u64, gate_since: u64) -> bool {
        let since = if self.state.rule {
            self.since
        } else {
            self.since.max(gate_since)
        };
        self.need.is_some_and(|(at, version)| {
            now_ms.saturating_sub(at) < GATE_HOLD_MS && version >= since
        })
    }

    /// Whether this frame, which held the gate until it fell, still plays: the page took the
    /// reverb over or plays the track at its own speed, and the Hall's tail rings out under it. A
    /// frame that fell silent (a closed tab) does not.
    fn plays_on(&self, now_ms: u64) -> bool {
        self.need.is_some_and(|(at, _)| {
            now_ms.saturating_sub(at) < GATE_HOLD_MS + FALL_SLACK_MS
                && now_ms.saturating_sub(self.seen_ms) < GATE_HOLD_MS
                && self.has_players()
        })
    }

    /// The same report without its time, to tell a change from a repeat.
    fn same_counts(&self, other: &Self) -> bool {
        Self {
            seen_ms: 0,
            need: None,
            z: None,
            ..self.clone()
        } == Self {
            seen_ms: 0,
            need: None,
            z: None,
            ..other.clone()
        }
    }
}

/// What a landing page's `hello` said.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    script: u16,
    handler: String,
}

/// One install link.
#[derive(Debug, Clone)]
struct Nonce {
    id: String,
    kind: NonceKind,
    created_ms: u64,
    fetched: bool,
    seen: Option<Seen>,
    opened: bool,
}

/// The status's `origins`: the `Origin` values seen since start, by kind (design §7.2, for L4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Origins {
    /// No `Origin`.
    pub absent: u64,
    /// An extension scheme (`chrome-extension:`, `moz-extension:`, …).
    pub extension: u64,
    /// `http:` or `https:`.
    pub web: u64,
    /// `null`.
    pub null: u64,
}

/// The status's `fetch_site`: the `Sec-Fetch-Site` values seen on the API paths since start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct FetchSites {
    /// No `Sec-Fetch-Site`.
    pub absent: u64,
    /// `none`.
    pub none: u64,
    /// `same-origin`.
    #[serde(rename = "same-origin")]
    pub same_origin: u64,
    /// `same-site`.
    #[serde(rename = "same-site")]
    pub same_site: u64,
    /// `cross-site`.
    #[serde(rename = "cross-site")]
    pub cross_site: u64,
}

/// Frames by the world they run in (design §2.1.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Worlds {
    /// The page world.
    pub page: u32,
    /// Firefox's content world.
    pub gecko: u32,
    /// An isolated world.
    pub isolated: u32,
}

/// The `speed_mode.browser` object of `--status --json` (design §5.4), the part the server
/// knows: everything but the reverb's own lines. Additive under schema 1. Never a secret or a
/// nonce: `key` only says that the secrets exist.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BrowserStatus {
    /// `"127.0.0.1:<port>"` while listening.
    pub listening: Option<String>,
    /// Why not listening: `ports_busy`, `secrets_unreadable`, `start_failed`, or null.
    pub error: Option<String>,
    /// Whether the preferred port (the first of the search order) was held by another program.
    pub preferred_port_taken: bool,
    /// Whether the script's secrets exist.
    pub key: bool,
    /// Frames that polled within the last 90 s.
    pub frames: u32,
    /// Audible elements playing at our rate, over the frames that polled within the last 5 s
    /// (as the three counts below).
    pub playing: u32,
    /// Of those, reverbed in the page.
    pub reverb_in_page: u32,
    /// Of those, still pending in the page.
    pub pending_in_page: u32,
    /// Playing elements the script does not control, or whose speed it could not get.
    pub uncontrolled: u32,
    /// Frames whose script started late.
    pub late: u32,
    /// The revision of the site lists served.
    pub sites_rev: u64,
    /// Frames of a manager that is not supported.
    pub unsupported_handlers: u32,
    /// Frames whose script answered a second copy's probe.
    pub duplicates: u32,
    /// Frames by manager.
    pub handlers: BTreeMap<String, u32>,
    /// Frames by engine.
    pub engines: BTreeMap<String, u32>,
    /// Frames by world.
    pub worlds: Worlds,
    /// Frames whose hooks failed their self-check.
    pub hook_misses: u32,
    /// How often the script wrote the mode's speed again because an element was heard at another
    /// one although its `playbackRate` was right, over the frames above and since each was loaded.
    pub rate_retries: u32,
    /// How many times that helped.
    pub rate_cured: u32,
    /// How many times it did not, after three tries: that element is among the `uncontrolled` for
    /// as long as it plays so.
    pub rate_failed: u32,
    /// The revision served.
    pub script: u32,
    /// The oldest revision among the frames, if any polls.
    pub oldest_script: Option<u32>,
    /// The newest revision ever seen polling (`browser.toml`), 0 for never.
    pub script_seen: u32,
    /// A script was seen before and does not answer: a browser plays sound, and nothing polls
    /// (the app's to fill).
    pub script_silent: bool,
    /// Days since a script last polled, if one ever did.
    pub last_seen_days: Option<u32>,
    /// Requests for the script under a dead install link (a Greasemonkey 4 update check, or an
    /// old link).
    pub stale_install_fetches: u64,
    /// `Origin` values seen.
    pub origins: Origins,
    /// `Sec-Fetch-Site` values seen on the API paths.
    pub fetch_site: FetchSites,
    /// Connections proven to come from another OS user, dropped unanswered (Linux and Windows;
    /// review findings pa1, pa2; `browser::peer`).
    pub other_users: u64,
    /// Windows: connections dropped unanswered because their client process could not be proven
    /// this user's — usually another account's program, which a standard user cannot inspect,
    /// but possibly also this user's own program run elevated beside a CrossFX that is not (for
    /// example Firefox run as administrator) or a security product proxying local connections.
    /// Its reasons are logged, once each. Always 0 on Linux.
    pub unidentified_clients: u64,
}

/// The routes, parsed from a path that passed the parser.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Hello,
    State,
    Landing(String),
    PageJs(String),
    Seen(String),
    Script(String),
    Other,
}

impl Route {
    fn of(path: &str) -> Self {
        match path {
            "/v1/hello" => return Self::Hello,
            "/v1/state" => return Self::State,
            _ => {}
        }
        let Some(rest) = path.strip_prefix("/install/") else {
            return Self::Other;
        };
        let Some((nonce, file)) = rest.split_once('/') else {
            return Self::Other;
        };
        if !is_nonce(nonce) {
            return Self::Other;
        }
        let nonce = nonce.to_owned();
        match file {
            "" => Self::Landing(nonce),
            "page.js" => Self::PageJs(nonce),
            "seen" => Self::Seen(nonce),
            "crossfx.user.js" => Self::Script(nonce),
            _ => Self::Other,
        }
    }
}

/// Whether `text` is a nonce: 32 lower-case hex digits.
fn is_nonce(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The destinations an install page or script may never be loaded as (design §7.2).
fn forbidden_dest(dest: &str) -> bool {
    matches!(
        dest,
        "script"
            | "style"
            | "worker"
            | "sharedworker"
            | "serviceworker"
            | "iframe"
            | "frame"
            | "object"
            | "embed"
            | "image"
    )
}

/// A count from the query: an integer clamped to 0–999, 0 when absent or not a number.
fn count(request: &Request, name: &str) -> u16 {
    request
        .param(name)
        .and_then(|value| value.parse::<u64>().ok())
        .map_or(0, |value| {
            u16::try_from(value.min(u64::from(COUNT_MAX))).unwrap_or(COUNT_MAX)
        })
}

/// Counts run together by dots, as `f`'s; what is absent or no number is 0.
fn counts<const N: usize>(request: &Request, name: &str) -> [u16; N] {
    let mut counts = [0; N];
    let parts = request.param(name).unwrap_or_default().split('.');
    for (count, part) in counts.iter_mut().zip(parts) {
        *count = part.parse().unwrap_or(0).min(COUNT_MAX);
    }
    counts
}

/// A flag from the query: `1` is true.
fn flag(request: &Request, name: &str) -> bool {
    request.param(name) == Some("1")
}

/// A version-like number from the query, unclamped (design §2.3; WP3's report: a version
/// clamped at 999 would break the gate after minutes of slider drags).
fn number(request: &Request, name: &str) -> Option<u64> {
    request.param(name).and_then(|value| value.parse().ok())
}

/// A word from the query (already checked against `[A-Za-z0-9._-]{0,32}` by the parser).
fn word(request: &Request, name: &str) -> String {
    request.param(name).unwrap_or_default().to_owned()
}

/// What one request is handled with besides the request itself.
pub struct Context<'a> {
    /// Milliseconds on the server's clock.
    pub now_ms: u64,
    /// Today, in Unix days, for `last_seen_day`.
    pub day: u32,
    /// The interface language's table code.
    pub language: &'a str,
    /// The interface language's translation.
    pub tr: &'a dyn Fn(&str) -> String,
}

/// The server's state (see the module's notes).
pub struct Core {
    instance: String,
    secrets: Secrets,
    port: u16,
    ports: Vec<u16>,
    scriptcat: ManagerStatus,
    sites: SiteLists,
    version: u64,
    mode_since: u64,
    /// The version at which the common mode, or whether it has the reverb, last changed. A change
    /// of the rules begins the frames anew (`mode_since`), but the reverb of a frame it does not
    /// concern goes on (review finding N9-3).
    gate_since: u64,
    served: Snapshot,
    /// The fingerprints of the served rules' sites, in the rules' order ([`site_print`]), worked
    /// out once for each snapshot; and what they are made with.
    rule_prints: Vec<u64>,
    print_key: Option<PrintKey>,
    pending: Option<Snapshot>,
    last_bump_ms: Option<u64>,
    engaged: bool,
    /// When a stopped sound last ended the Hall's tail ([`REPLAY_MS`]).
    tail_stopped_ms: Option<u64>,
    clients: HashMap<String, Client>,
    nonces: Vec<Nonce>,
    stale_install_fetches: u64,
    origins: Origins,
    fetch_site: FetchSites,
    script_seen: u32,
    last_seen_day: Option<u32>,
    file_dirty: bool,
    counts_dirty: bool,
    last_counts_event_ms: Option<u64>,
    /// The questions heard, and when the last came.
    questions: u64,
    current_questions: u64,
    last_question_ms: u64,
    /// The next question is to be told at once.
    tell_heard: bool,
    events: Vec<BrowserEvent>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the secrets, a nonce or a site: the snapshot says how many rules there are, and
        // [`ResolvedRule`] keeps its site to itself.
        f.debug_struct("Core")
            .field("port", &self.port)
            .field("version", &self.version)
            .field("mode_since", &self.mode_since)
            .field("served", &self.served)
            .field("engaged", &self.engaged)
            .field("clients", &self.clients.len())
            .field("nonces", &self.nonces.len())
            .finish_non_exhaustive()
    }
}

/// Where the core starts from.
#[derive(Debug, Clone)]
pub struct CoreSetup {
    /// The instance id: 16 random hex digits, new with every start.
    pub instance: String,
    /// `K`, `S`, `E`.
    pub secrets: Secrets,
    /// The port bound (the `Host` check, and the URLs it hands out).
    pub port: u16,
    /// The candidate ports in the scripts' search order, `last_port` first.
    pub ports: Vec<u16>,
    /// ScriptCat's status.
    pub scriptcat: ManagerStatus,
    /// The site lists served.
    pub sites: SiteLists,
    /// `script_seen` from `browser.toml`.
    pub script_seen: u32,
    /// `last_seen_day` from `browser.toml`.
    pub last_seen_day: Option<u32>,
}

impl Core {
    /// A core serving Normal at version 1.
    #[must_use]
    pub fn new(setup: CoreSetup) -> Self {
        Self {
            instance: setup.instance,
            print_key: PrintKey::new(setup.secrets.proof()),
            rule_prints: Vec::new(),
            secrets: setup.secrets,
            port: setup.port,
            ports: setup.ports,
            scriptcat: setup.scriptcat,
            sites: setup.sites,
            version: 1,
            mode_since: 1,
            gate_since: 1,
            served: Snapshot::normal(),
            pending: None,
            last_bump_ms: None,
            engaged: false,
            tail_stopped_ms: None,
            clients: HashMap::new(),
            nonces: Vec::new(),
            stale_install_fetches: 0,
            origins: Origins::default(),
            fetch_site: FetchSites::default(),
            script_seen: setup.script_seen,
            last_seen_day: setup.last_seen_day,
            file_dirty: false,
            counts_dirty: false,
            last_counts_event_ms: None,
            questions: 0,
            current_questions: 0,
            last_question_ms: 0,
            tell_heard: false,
            events: Vec::new(),
        }
    }

    // ----------------------------------------------------------------------- the snapshot

    /// The served version.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// The version at which the current effective mode began.
    #[must_use]
    pub const fn mode_since(&self) -> u64 {
        self.mode_since
    }

    /// Whether CrossFX's Hall is engaged by the gate (`crossfx_engaged`).
    #[must_use]
    pub const fn engaged(&self) -> bool {
        self.engaged
    }

    /// The snapshot served now (a coalesced change not yet applied is not in it).
    #[must_use]
    pub const fn served(&self) -> &Snapshot {
        &self.served
    }

    /// The instance id.
    #[must_use]
    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// Take a new snapshot from the app. A change of the effective mode, of whether it has the
    /// reverb or of the rules for sites is served at once, with a new `mode_since`, and so is a
    /// change of `crossfx_available` (without one); any other change (a rate, the strength, the
    /// reverb parameters: a slider drag; the pitch, the page tools) bumps `version` at most every
    /// 250 ms, the last value served once the changes stop ([`Core::housekeep`]).
    pub fn publish(&mut self, snapshot: Snapshot, now_ms: u64) {
        let snapshot = snapshot.normalised();
        if snapshot.begins_anew(&self.served) {
            self.apply(snapshot, true, now_ms);
        } else if snapshot.crossfx_available != self.served.crossfx_available {
            // Not a slider drag: the frames learn at their next poll whether CrossFX's reverb can
            // sound (§2.3, V2-4), as the speakers already do (review finding pb4).
            self.apply(snapshot, false, now_ms);
        } else if snapshot == self.served {
            self.pending = None;
        } else if self
            .last_bump_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= COALESCE_MS)
        {
            self.apply(snapshot, false, now_ms);
        } else {
            self.pending = Some(snapshot);
        }
    }

    fn apply(&mut self, snapshot: Snapshot, new_mode: bool, now_ms: u64) {
        let common_anew =
            snapshot.mode != self.served.mode || snapshot.reverb_on != self.served.reverb_on;
        self.served = snapshot;
        self.rule_prints = self.print_key.map_or_else(Vec::new, |key| {
            let rules = self.served.rules.iter();
            rules.map(|rule| key.print(&rule.host)).collect()
        });
        self.pending = None;
        self.version += 1;
        if new_mode {
            self.mode_since = self.version;
        }
        if common_anew {
            self.gate_since = self.version;
        }
        self.last_bump_ms = Some(now_ms);
        // Within the same version: the gate's state follows the new snapshot.
        let engaged = self.wants_engaged(now_ms);
        if engaged != self.engaged {
            self.engaged = engaged;
            self.events.push(BrowserEvent::Engaged(engaged));
        }
    }

    /// Whether some live report asks for CrossFX's reverb now (the raw gate).
    fn gate(&self, now_ms: u64) -> bool {
        self.clients
            .values()
            .any(|client| client.holds_gate(now_ms, self.gate_since))
    }

    /// Whether some frame asks for CrossFX's own reverb now (the mode or a site's rule has the
    /// reverb and the raw gate is up), whatever `crossfx_available` says. The app's APO capability
    /// handshake still sends the selected Custom blob while availability is unproved, so a new
    /// DLL can apply it and report `applied_minor >= 1`; without this the gate would deadlock.
    #[must_use]
    pub fn wants_reverb(&self, now_ms: u64) -> bool {
        self.served.reverb.is_some() && self.gate(now_ms)
    }

    /// Whether the Hall should be engaged: some frame asks for it ([`Core::wants_reverb`]) and
    /// CrossFX's reverb can sound (with it unavailable, `crossfx_engaged` stays false, §4.6).
    fn wants_engaged(&self, now_ms: u64) -> bool {
        self.wants_reverb(now_ms) && self.served.crossfx_available
    }

    /// Follow the gate: an edge changes `crossfx_engaged`, bumps `version` (never `mode_since`)
    /// and tells the app.
    fn follow_gate(&mut self, now_ms: u64) {
        let engaged = self.wants_engaged(now_ms);
        if engaged != self.engaged {
            self.engaged = engaged;
            self.version += 1;
            if engaged {
                // Played on at once: the app may read both edges together, and the Hall none.
                if self
                    .tail_stopped_ms
                    .take()
                    .is_some_and(|at| now_ms.saturating_sub(at) < REPLAY_MS)
                {
                    self.events.push(BrowserEvent::Tail(TailEnd::Moved));
                }
            } else if self.served.reverb.is_some()
                && self.served.crossfx_available
                && !self.clients.values().any(|client| client.plays_on(now_ms))
            {
                self.tail_stopped_ms = Some(now_ms);
                self.events.push(BrowserEvent::Tail(TailEnd::Stopped));
            }
            self.events.push(BrowserEvent::Engaged(engaged));
        }
    }

    // ----------------------------------------------------------------------- housekeeping

    /// One housekeeping round: a coalesced change whose time has come, the gate's falling edge,
    /// clients and nonces that expired, the install tab's 10 s fallback, and the counts event.
    pub fn housekeep(&mut self, now_ms: u64) {
        if self
            .last_bump_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= COALESCE_MS)
            && let Some(pending) = self.pending.take()
        {
            self.apply(pending, false, now_ms);
        }
        self.follow_gate(now_ms);
        let before = self.clients.len();
        self.clients
            .retain(|_, client| now_ms.saturating_sub(client.seen_ms) < CLIENT_LIFE_MS);
        if self.clients.len() != before {
            self.counts_dirty = true;
        }
        for client in self.clients.values_mut() {
            if !client.lapsed && client.has_players() && !client.counts_players(now_ms) {
                client.lapsed = true;
                self.counts_dirty = true;
            }
        }
        let port = self.port;
        for nonce in &mut self.nonces {
            if nonce.kind == NonceKind::Install
                && !nonce.opened
                && now_ms.saturating_sub(nonce.created_ms) >= OPEN_FALLBACK_MS
                && now_ms.saturating_sub(nonce.created_ms) < NONCE_LIFE_MS
            {
                nonce.opened = true;
                self.events.push(BrowserEvent::OpenScript {
                    url: script_url(port, &nonce.id),
                });
            }
        }
        self.nonces
            .retain(|nonce| now_ms.saturating_sub(nonce.created_ms) < NONCE_LIFE_MS);
        if self.counts_dirty
            && self
                .last_counts_event_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= COUNTS_EVENT_MS)
        {
            self.counts_dirty = false;
            self.last_counts_event_ms = Some(now_ms);
            self.events.push(BrowserEvent::Clients);
        }
    }

    /// The events gathered since the last call, oldest first.
    pub fn take_events(&mut self) -> Vec<BrowserEvent> {
        std::mem::take(&mut self.events)
    }

    /// `script_seen` and `last_seen_day` when they changed since the last call, to be written to
    /// `browser.toml`.
    pub fn take_file_update(&mut self) -> Option<(u32, Option<u32>)> {
        std::mem::take(&mut self.file_dirty).then_some((self.script_seen, self.last_seen_day))
    }

    // ----------------------------------------------------------------------- nonces

    /// A new install link of `kind`, made from 16 random bytes; returns its landing URL.
    ///
    /// # Errors
    /// The system's random source failed.
    pub fn new_nonce(&mut self, kind: NonceKind, now_ms: u64) -> std::io::Result<String> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).map_err(|err| {
            std::io::Error::other(format!("the system's random source failed: {err}"))
        })?;
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(self.add_nonce(id, kind, now_ms))
    }

    /// [`Core::new_nonce`] with a given id (the tests').
    pub fn add_nonce(&mut self, id: String, kind: NonceKind, now_ms: u64) -> String {
        if self.nonces.len() >= MAX_NONCES {
            self.nonces.remove(0);
        }
        let url = landing_url(self.port, &id);
        self.nonces.push(Nonce {
            id,
            kind,
            created_ms: now_ms,
            fetched: false,
            seen: None,
            opened: false,
        });
        url
    }

    /// Whether an install link is alive (the server keeps listening for one).
    #[must_use]
    pub fn has_live_nonce(&self, now_ms: u64) -> bool {
        self.nonces
            .iter()
            .any(|nonce| now_ms.saturating_sub(nonce.created_ms) < NONCE_LIFE_MS)
    }

    fn live_nonce(&mut self, id: &str, now_ms: u64) -> Option<&mut Nonce> {
        self.nonces.iter_mut().find(|nonce| {
            // The nonce is the install paths' secret: compared in constant time (§7.1).
            constant_time_eq(nonce.id.as_bytes(), id.as_bytes())
                && now_ms.saturating_sub(nonce.created_ms) < NONCE_LIFE_MS
        })
    }

    /// The landing page has loaded (its `page.js` or `seen` was asked for): an `install` nonce
    /// opens its script tab now, once.
    fn landing_loaded(&mut self, id: &str, now_ms: u64) {
        let port = self.port;
        let mut url = None;
        if let Some(nonce) = self.live_nonce(id, now_ms)
            && nonce.kind == NonceKind::Install
            && !nonce.opened
        {
            nonce.opened = true;
            url = Some(script_url(port, &nonce.id));
        }
        if let Some(url) = url {
            self.events.push(BrowserEvent::OpenScript { url });
        }
    }

    // ----------------------------------------------------------------------- requests

    /// Answer one parsed request, the checks of design §7.2 in order: `Host`, Fetch Metadata,
    /// `Origin` (counted only), the secret.
    pub fn handle(&mut self, request: &Request, cx: &Context<'_>) -> Response {
        // 1. Host: exactly the address bound, which defeats DNS rebinding.
        if request.host != format!("127.0.0.1:{}", self.port) {
            return Response::empty(421);
        }
        let route = Route::of(&request.path);

        // 2. Fetch Metadata, refused only when present.
        let site = request.fetch_site.as_deref();
        let dest = request.fetch_dest.as_deref();
        match &route {
            Route::Landing(_) | Route::PageJs(_) | Route::Seen(_)
                if matches!(site, Some("cross-site" | "same-site")) =>
            {
                return Response::empty(403);
            }
            Route::Landing(_) | Route::Script(_) if dest.is_some_and(forbidden_dest) => {
                return Response::empty(403);
            }
            Route::Hello | Route::State => {
                let slot = match site {
                    None => &mut self.fetch_site.absent,
                    Some("none") => &mut self.fetch_site.none,
                    Some("same-origin") => &mut self.fetch_site.same_origin,
                    Some("same-site") => &mut self.fetch_site.same_site,
                    Some("cross-site") => &mut self.fetch_site.cross_site,
                    Some(_) => &mut self.fetch_site.absent,
                };
                *slot += 1;
            }
            _ => {}
        }

        // 3. Origin: informational only, on every path.
        let origin = match request.origin.as_deref() {
            None => &mut self.origins.absent,
            Some("null") => &mut self.origins.null,
            Some(value) if value.starts_with("http://") || value.starts_with("https://") => {
                &mut self.origins.web
            }
            Some(_) => &mut self.origins.extension,
        };
        *origin += 1;

        // 4. The secret: the key for the API, a live nonce for the install paths.
        match route {
            Route::Hello | Route::State => {
                let key_ok = request
                    .key
                    .as_deref()
                    .is_some_and(|key| self.secrets.key_matches(key));
                if !key_ok {
                    return Response::empty(404);
                }
                if route == Route::Hello {
                    self.hello(request, cx)
                } else {
                    self.state(request, cx)
                }
            }
            Route::Landing(id) => self.landing(&id, cx),
            Route::PageJs(id) => {
                if self.live_nonce(&id, cx.now_ms).is_none() {
                    return Response::empty(404);
                }
                self.landing_loaded(&id, cx.now_ms);
                Response::with_body(200, "text/javascript; charset=utf-8", PAGE_JS)
            }
            Route::Seen(id) => self.seen(&id, cx),
            Route::Script(id) => self.script(&id, cx),
            Route::Other => Response::empty(404),
        }
    }

    /// `S` on an answer to a request with the right `K`. Whoever learned `K` — a program that
    /// held a candidate port before CrossFX's while a script asked it — can therefore read `S`
    /// here too and then answer the scripts itself (design §7.3 and the "Port squatted" row of
    /// §2.4): another OS user is kept from it, on Linux and on Windows, because `peer` drops its
    /// connections before this is reached (review finding pa1, the owner's answer (б)). A program
    /// of this same user in a sandbox (Flatpak, Snap) or behind a WSL or Docker forward passes
    /// the peer check and can: the residual risk the design states. API 1 and `S` are unchanged.
    fn proof(&self, response: Response) -> Response {
        response.header("X-CrossFX-Proof", self.secrets.proof())
    }

    /// What was heard of the scripts up to `now_ms`.
    #[must_use]
    pub fn heard(&self, now_ms: u64) -> Heard {
        Heard {
            questions: self.questions,
            last_ms: if self.questions == 0 {
                0
            } else {
                now_ms.saturating_sub(self.last_question_ms)
            },
            current: self.current_questions,
        }
    }

    /// Have the next question told at once ([`BrowserEvent::ScriptHeard`]).
    pub const fn tell_when_heard(&mut self) {
        self.tell_heard = true;
    }

    /// A script was seen polling: its revision and today, for `browser.toml`.
    fn note_script(&mut self, revision: u16, cx: &Context<'_>) {
        let revision = u32::from(revision);
        let day = cx.day;
        self.questions += 1;
        self.current_questions += u64::from(revision >= script::served_rev());
        self.last_question_ms = cx.now_ms;
        if std::mem::take(&mut self.tell_heard) {
            self.events.push(BrowserEvent::ScriptHeard);
        }
        if revision > self.script_seen {
            self.script_seen = revision;
            self.file_dirty = true;
            // The app keeps the server listening for a script seen: it learns this one with the
            // next counts event, whatever the frames report (review finding pa7).
            self.counts_dirty = true;
        }
        if self.last_seen_day != Some(day) {
            self.last_seen_day = Some(day);
            self.file_dirty = true;
        }
    }

    fn hello(&mut self, request: &Request, cx: &Context<'_>) -> Response {
        let revision = count(request, "s");
        self.note_script(revision, cx);
        // An older revision answering an update's page is not the update installed: the page
        // keeps waiting, and reloads itself once the new one is (review finding pc3).
        if flag(request, "l")
            && u32::from(revision) >= script::served_rev()
            && let Some(id) = request.param("n").map(str::to_owned)
            && let Some(nonce) = self.live_nonce(&id, cx.now_ms)
        {
            nonce.seen = Some(Seen {
                script: revision,
                handler: word(request, "h"),
            });
        }
        let body = serde_json::json!({
            "app": "CrossFX",
            "version": env!("CARGO_PKG_VERSION"),
            "api": 1,
            "script": script::served_rev(),
            "instance": self.instance,
        });
        self.proof(Response::with_body(
            200,
            "application/json",
            body.to_string(),
        ))
    }

    /// The rule for the site of the frame that asks, if there is one: the first of the
    /// fingerprints it sends (`u`, then `y`: the most exact name first,
    /// [`crossfx_core::site_rules::site_tails`]) that is one of a rule's. The fingerprints live no
    /// longer than this call: no log, status or client entry has them.
    fn rule_for(&self, request: &Request) -> Option<&ResolvedRule> {
        if self.rule_prints.is_empty() {
            return None;
        }
        let at = site_print::matching(&site_print::sent(request), &self.rule_prints)?;
        self.served.rules.get(at)
    }

    fn state(&mut self, request: &Request, cx: &Context<'_>) -> Response {
        let now = cx.now_ms;
        let revision = count(request, "s");
        let frame = self.served.frame(self.rule_for(request));
        if let Some(id) = request.param("c").filter(|id| !id.is_empty()) {
            let state = frame.state();
            let since = self
                .clients
                .get(id)
                .filter(|old| old.state == state)
                .map_or(self.mode_since, |old| old.since);
            let mut report = Client {
                seen_ms: now,
                d: flag(request, "d"),
                m: count(request, "m"),
                p: count(request, "p"),
                r: count(request, "r"),
                q: count(request, "q"),
                x: count(request, "x"),
                t: flag(request, "t"),
                h: word(request, "h"),
                e: word(request, "e"),
                j: flag(request, "j"),
                w: word(request, "w"),
                o: flag(request, "o"),
                s: revision,
                k: number(request, "k").unwrap_or(0),
                v: number(request, "v").unwrap_or(0),
                state,
                since,
                need: None,
                z: request.param("z").map(|_| count(request, "z")),
                f: counts(request, "f"),
                lapsed: false,
            };
            // A version means something only from this instance: a frame still on the last
            // instance's answer has applied nothing of this one (review finding pa6).
            let this_instance = request.param("i") == Some(self.instance.as_str());
            report.need = if this_instance && report.asks_reverb() {
                Some((now, report.v))
            } else {
                self.clients.get(id).and_then(|old| old.need)
            };
            // The sound this frame's track fed the Hall with: over (nothing plays here any more,
            // or the script counted an end and asks for no reverb since), or moved to another
            // place (it counted one and asks on). The hold is for reports that stay away, so a
            // sound that is over gives the gate up at once.
            let ended = report.z.is_some()
                && self
                    .clients
                    .get(id)
                    .is_some_and(|old| old.z.is_some() && old.z != report.z);
            let over = !report.has_players() || (ended && !report.asks_reverb());
            if over {
                report.need = None;
            }
            let moved = ended
                && !over
                && self.engaged
                && !self
                    .clients
                    .iter()
                    .any(|(other, client)| other != id && client.holds_gate(now, self.gate_since));
            self.note_script(report.s, cx);
            match self.clients.get(id) {
                Some(old) if old.same_counts(&report) => {}
                _ => self.counts_dirty = true,
            }
            if !self.clients.contains_key(id) && self.clients.len() >= MAX_CLIENTS {
                let oldest = self
                    .clients
                    .iter()
                    .min_by_key(|(_, client)| client.seen_ms)
                    .map(|(id, _)| id.clone());
                if let Some(oldest) = oldest {
                    self.clients.remove(&oldest);
                }
            }
            self.clients.insert(id.to_owned(), report);
            if moved {
                self.events.push(BrowserEvent::Tail(TailEnd::Moved));
            }
            // A rising edge reaches this very answer.
            self.follow_gate(now);
        }

        let same_instance = request.param("i") == Some(self.instance.as_str());
        let same_version = number(request, "v") == Some(self.version);
        let same_sites = number(request, "k") == Some(self.sites.rev);
        if same_instance && same_version && same_sites {
            return self.proof(Response::empty(204));
        }
        let served = &self.served;
        let rate = frame.rate_for(revision);
        let mut body = serde_json::json!({
            "app": "CrossFX",
            "api": 1,
            "instance": self.instance,
            "version": self.version,
            "mode": frame.mode.key(),
            "mode_since": self.mode_since,
            "rate": rate,
            "preserves_pitch": rate.is_none() || served.keep_pitch,
            "poll_ms": POLL_MS,
        });
        // What 1.3.0 added goes out only when it says something: with everything at its default
        // the answer is the one 1.2 gave, and a script reads a field that is absent as that.
        if frame.reverb_on != frame.mode.has_reverb() {
            body["reverb_on"] = frame.reverb_on.into();
        }
        if !served.rules.is_empty() {
            body["rules"] = true.into();
        }
        if frame.rule {
            body["rule"] = true.into();
        }
        if let Some(page) = &served.page
            && revision >= FIRST_WIDE_REV
        {
            body["page"] = serde_json::to_value(&**page).unwrap_or_default();
        }
        if frame.reverb_on
            && let Some(reverb) = served.reverb
        {
            let mut value = serde_json::to_value(reverb).unwrap_or_default();
            value["crossfx_available"] = served.crossfx_available.into();
            value["crossfx_engaged"] = self.engaged.into();
            body["reverb"] = value;
        }
        if !same_sites {
            body["sites"] = serde_json::to_value(&self.sites).unwrap_or_default();
        }
        self.proof(Response::with_body(
            200,
            "application/json",
            body.to_string(),
        ))
    }

    fn landing(&mut self, id: &str, cx: &Context<'_>) -> Response {
        let port = self.port;
        let scriptcat = self.scriptcat;
        let Some(nonce) = self.live_nonce(id, cx.now_ms) else {
            // A well-formed dead link: the static, secret-free "Link expired" page.
            return Response::with_body(
                410,
                "text/html; charset=utf-8",
                page::render_expired(cx.language, cx.tr),
            )
            .header("Content-Security-Policy", EXPIRED_CSP);
        };
        let url = script_url(port, &nonce.id);
        let html = page::render_landing(
            &Landing {
                kind: nonce.kind,
                script_url: &url,
                scriptcat,
                language: cx.language,
            },
            cx.tr,
        );
        Response::with_body(200, "text/html; charset=utf-8", html)
            .header("Content-Security-Policy", LANDING_CSP)
    }

    fn seen(&mut self, id: &str, cx: &Context<'_>) -> Response {
        let now = cx.now_ms;
        let Some(nonce) = self.live_nonce(id, now) else {
            return Response::empty(404);
        };
        let left_ms = NONCE_LIFE_MS.saturating_sub(now.saturating_sub(nonce.created_ms));
        let body = serde_json::json!({
            "fetched": nonce.fetched,
            "seen": nonce.seen.is_some(),
            "script": nonce.seen.as_ref().map(|seen| seen.script),
            "handler": nonce.seen.as_ref().map(|seen| seen.handler.clone()),
            "expires_in_s": left_ms / 1000,
        });
        self.landing_loaded(id, now);
        Response::with_body(200, "application/json", body.to_string())
    }

    fn script(&mut self, id: &str, cx: &Context<'_>) -> Response {
        let Some(nonce) = self.live_nonce(id, cx.now_ms) else {
            self.stale_install_fetches += 1;
            self.counts_dirty = true;
            return Response::empty(404);
        };
        let first = !std::mem::replace(&mut nonce.fetched, true);
        if first {
            let current = self.current_questions;
            self.events.push(BrowserEvent::ScriptFetched { current });
        }
        let note = script::fallback_note(self.scriptcat, cx.tr);
        let text = script::fill(&script::Fill {
            secrets: &self.secrets,
            ports: &self.ports,
            sites: &self.sites,
            note: &note,
        });
        Response::with_body(200, "text/plain; charset=utf-8", text)
    }

    // ----------------------------------------------------------------------- status

    /// The server's part of the status at `now_ms`, with `today` in Unix days (`listening`,
    /// `error` and `preferred_port_taken` are the server's to fill).
    #[must_use]
    pub fn status(&self, now_ms: u64, today: u32) -> BrowserStatus {
        let mut status = BrowserStatus {
            key: true,
            sites_rev: self.sites.rev,
            script: script::served_rev(),
            script_seen: self.script_seen,
            last_seen_days: self.last_seen_day.map(|day| today.saturating_sub(day)),
            stale_install_fetches: self.stale_install_fetches,
            origins: self.origins,
            fetch_site: self.fetch_site,
            ..BrowserStatus::default()
        };
        for client in self
            .clients
            .values()
            .filter(|client| now_ms.saturating_sub(client.seen_ms) < CLIENT_LIFE_MS)
        {
            status.frames += 1;
            if client.counts_players(now_ms) {
                status.playing += u32::from(client.p);
                status.reverb_in_page += u32::from(client.r);
                status.pending_in_page += u32::from(client.q);
                status.uncontrolled += u32::from(client.x);
            }
            status.late += u32::from(client.j);
            status.duplicates += u32::from(client.d);
            status.hook_misses += u32::from(client.o);
            let [retries, cured, failed] = client.f.map(u32::from);
            status.rate_retries += retries;
            status.rate_cured += cured;
            status.rate_failed += failed;
            if managers::is_unsupported(&client.h, self.scriptcat) {
                status.unsupported_handlers += 1;
            }
            let handler = if client.h.is_empty() {
                "other"
            } else {
                &client.h
            };
            *status.handlers.entry(handler.to_owned()).or_default() += 1;
            if !client.e.is_empty() {
                *status.engines.entry(client.e.clone()).or_default() += 1;
            }
            match client.w.as_str() {
                "page" => status.worlds.page += 1,
                "gecko" => status.worlds.gecko += 1,
                "isolated" => status.worlds.isolated += 1,
                _ => {}
            }
            let revision = u32::from(client.s);
            status.oldest_script = Some(status.oldest_script.map_or(revision, |r| r.min(revision)));
        }
        status
    }
}

/// The landing page of nonce `id` on `port`.
#[must_use]
pub fn landing_url(port: u16, id: &str) -> String {
    format!("http://127.0.0.1:{port}/install/{id}/")
}

/// The install script of nonce `id` on `port`.
#[must_use]
pub fn script_url(port: u16, id: &str) -> String {
    format!("http://127.0.0.1:{port}/install/{id}/crossfx.user.js")
}

#[cfg(test)]
mod tests;
