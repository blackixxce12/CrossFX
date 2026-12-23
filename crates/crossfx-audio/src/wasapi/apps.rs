//! Presets by application on Windows (item 3.6, design S): engine side.
//!
//! The control thread watches the sessions of the output lane's virtual playback endpoint (the
//! cable or FxSound device) or, in APO mode, of the real endpoint the effect is engaged on (item
//! R2, 1.3), turns them into [`AppPlay`] facts, resolves the window in front and
//! asks the pure [`Chooser`] in `crossfx-core` which application's rule is in force. The app
//! loads that application's preset into the output lane; this module only reads Windows' sessions
//! and never writes a session's volume or mute.
//!
//! - Who plays is sent as [`AudioToUi::AppStreams`] (direction `Output`, `route: None`), always
//!   while the lane runs, event-driven and on the 200 ms tick.
//! - Who is in force is sent as [`AudioToUi::AppInForce`] when it changes.
//! - Meters and volumes are read only while at least one rule names an output preset.
//! - A failed listing holds the last choice for [`LISTING_FAILURE_HOLD`], then nobody.
//! - The output lane not processing (power off, detached, yielded, no virtual device outside APO
//!   mode, the APO suspended for its removal) means nobody and no watch.
//! - In APO mode there is no stream of ours between the applications and the device, so whether
//!   the effect hears them is told by its heartbeat: while it reports no fresh Processing (only
//!   exclusive-mode or RAW sound plays, an unsupported format), an application's sessions count
//!   as stopped and cannot put its rule in force. Windows does not say which session is RAW or
//!   exclusive, so one that plays beside ordinary, processed sound still counts.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crossfx_core::app_choice::{AppPlay, ChoiceInput, ChoiceRule, Chooser};
use crossfx_core::{AppKey, AppRoute, AppStream, AudioToUi, DeviceDirection};

use super::app_names::{NameReader, program_display_name};
use super::{Engine, SessionSound, System, session_heard};

/// How long a failed listing of the sessions keeps the last choice before it means nobody.
pub(super) const LISTING_FAILURE_HOLD: Duration = Duration::from_secs(3);

/// How long APO mode without an engaged effect (between two targets, after a wake, a failed
/// write) keeps the last choice before it means nobody.
pub(super) const APO_DISENGAGED_HOLD: Duration = Duration::from_secs(3);

/// Shell and desktop processes whose foreground window is not an application of the lane.
const SHELL_EXES: &[&str] = &[
    "explorer.exe",
    "shellexperiencehost.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "lockapp.exe",
    "applicationframehost.exe",
    "textinputhost.exe",
    "dwm.exe",
    "progman.exe",
    "workerw.exe",
];

/// What the Windows engine keeps for the chooser and the words it last told the GUI.
pub(super) struct AppPresets {
    /// The playback endpoint whose sessions are watched, the virtual one or the APO's real target;
    /// `None` while none is.
    pub(super) watched_endpoint: Option<String>,
    /// [`Self::watched_endpoint`] is the APO's target: a move to the next target keeps the choice.
    watched_apo: bool,
    /// Since when APO mode has had no engaged effect while awake.
    apo_disengaged_since: Option<Instant>,
    /// Every output-lane rule, in the store's order, as the app last sent it, with whether it
    /// names a loadable output preset (item 3.6, design S §3.3): a following rule takes part in
    /// matching so that it masks a more general one for its application.
    rules: Vec<ChoiceRule>,
    /// The pure chooser.
    chooser: Chooser,
    /// When the facts' clock starts: the first observation.
    origin: Option<Instant>,
    /// Executable path (or program name when no path was read) -> description answer; `None`
    /// stands for "asked, no description".
    descriptions: HashMap<String, Option<String>>,
    /// Paths asked of the names worker and not answered yet.
    pending: HashSet<String>,
    /// The names worker, when one started.
    reader: Option<Box<dyn NameReader>>,
    /// The application whose window was last in front: kept across CrossFX's own windows, the
    /// shell and unreadable windows.
    front_key: Option<AppKey>,
    /// The last [`AudioToUi::AppInForce`] word; `None` starts as "nobody told", so a first
    /// nobody sends nothing.
    sent_in_force: Option<AppKey>,
    /// The streams last sent to the GUI.
    sent_streams: Vec<AppStream>,
    /// When listing the sessions started failing.
    failed_since: Option<Instant>,
    /// The 3 s were up and nobody was already reported for this failure streak.
    gave_up: bool,
    /// The "no meter" line was logged once.
    no_meter_logged: bool,
}

impl AppPresets {
    /// Fresh state with the given names worker.
    pub(super) fn with_reader(reader: Option<Box<dyn NameReader>>) -> Self {
        Self {
            watched_endpoint: None,
            watched_apo: false,
            apo_disengaged_since: None,
            rules: Vec::new(),
            chooser: Chooser::new(),
            origin: None,
            descriptions: HashMap::new(),
            pending: HashSet::new(),
            reader,
            front_key: None,
            sent_in_force: None,
            sent_streams: Vec::new(),
            failed_since: None,
            gave_up: false,
            no_meter_logged: false,
        }
    }

    /// Poll answers from the names worker into the cache.
    fn poll_names(&mut self) {
        let answers = self
            .reader
            .as_mut()
            .map(|reader| reader.poll())
            .unwrap_or_default();
        for (path, description) in answers {
            self.pending.remove(&path);
            self.descriptions.insert(path, description);
        }
    }

    /// The monotonic clock the chooser sees, in milliseconds.
    fn clock_now(&mut self, now: Instant) -> u64 {
        let origin = *self.origin.get_or_insert(now);
        u64::try_from(now.saturating_duration_since(origin).as_millis()).unwrap_or(u64::MAX)
    }

    /// Forget the choice and the window in front: a sound-mode change, a listing given up on.
    fn reset_choice(&mut self) {
        self.chooser.reset();
        self.front_key = None;
    }
}

/// The lane's state for the chooser.
struct LaneState {
    endpoint: Option<String>,
    enabled: bool,
    frozen: bool,
    /// The endpoint is the real one the APO runs on.
    apo: bool,
}

impl<S: System> Engine<S> {
    /// The app's rules changed ([`crossfx_core::UiToAudio::SetAppRoutes`]): keep every
    /// output-lane entry in the store's order, saying whether it names a preset or follows the
    /// lane, and act on the change at once (design S §3.3). Only a change of those rules wakes
    /// the chooser; a resend with the same applications and presets (parameter changes every
    /// chain shares) does nothing.
    pub(crate) fn set_app_routes(&mut self, routes: Vec<AppRoute>, now: Instant) {
        let rules: Vec<ChoiceRule> = routes
            .into_iter()
            .filter(|route| route.direction == DeviceDirection::Output)
            .map(|route| ChoiceRule {
                app: route.app,
                has_preset: !route.preset.trim().is_empty(),
            })
            .collect();
        if rules == self.app_presets.rules {
            return;
        }
        self.app_presets.rules = rules;
        self.update_app_presets(now);
    }

    /// The lane's state for presets by application. Enabled only while the output lane processes
    /// with a virtual device (not power off, detached, yielded to the original FxSound or another
    /// user's console); frozen while it waits (asleep, `RETURN_WAIT`, a vanished device, held,
    /// reconnecting). APO mode has rules of its own ([`Self::apo_app_lane_state`]).
    fn app_lane_state(&mut self, now: Instant) -> LaneState {
        if self.apo_effective() {
            return self.apo_app_lane_state(now);
        }
        self.app_presets.apo_disengaged_since = None;
        let lane = &self.lanes.output;
        let endpoint = lane
            .virtual_device
            .as_ref()
            .map(|device| device.render.clone());
        let yielded = self.original.is_some() || lane.aside.is_some() || !self.console;
        let enabled = lane.enabled && lane.want_default && !yielded && endpoint.is_some();
        let reconnecting =
            lane.stream.is_none() && !self.disconnected && self.endpoint_retry.is_none();
        let frozen = enabled
            && (self.asleep_since.is_some()
                || lane.waiting
                || lane.wake.is_some()
                || lane.held
                || reconnecting);
        LaneState {
            endpoint,
            enabled,
            frozen,
            apo: false,
        }
    }

    /// The same in APO mode, where the effect's engagement stands for the stream. The sessions are
    /// those of the endpoint the effect is engaged on. Asleep, the choice is frozen; disengaged
    /// for any other reason (between two targets, a failed write), it is frozen for
    /// [`APO_DISENGAGED_HOLD`] and then nobody. Standing aside for another processor of the
    /// FxSound device does not count: the effect does not use that device.
    fn apo_app_lane_state(&mut self, now: Instant) -> LaneState {
        let lane = &self.lanes.output;
        let on = lane.enabled
            && lane.want_default
            && self.original.is_none()
            && self.console
            && !self.apo_suspended;
        let engaged = self.apo_session.engaged;
        let asleep = self.asleep_since.is_some();
        let held = if !on || engaged || asleep {
            self.app_presets.apo_disengaged_since = None;
            true
        } else {
            let since = *self.app_presets.apo_disengaged_since.get_or_insert(now);
            now.saturating_duration_since(since) < APO_DISENGAGED_HOLD
        };
        let endpoint = if engaged {
            self.apo_session.active_endpoint.clone()
        } else {
            // Nothing to move the watch to until the effect engages again.
            self.app_presets
                .watched_endpoint
                .clone()
                .filter(|_| self.app_presets.watched_apo)
                .or_else(|| self.lanes.output.target.clone())
        };
        let enabled = on && held;
        LaneState {
            endpoint,
            enabled,
            frozen: enabled && (asleep || !engaged),
            apo: true,
        }
    }

    /// Who an application is, from its process (design S §2.3): binary = the program's base name
    /// from `QueryFullProcessImageNameW` (else the process list), name = the executable's
    /// `FileDescription` (else the program name without `.exe`), flatpak empty. The description
    /// is requested from the names worker and cached by path; until it arrives the program name
    /// is used. `None` for this process, PID 0, or an unreadable process.
    fn app_key_for_pid(&mut self, pid: u32) -> Option<AppKey> {
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let path = self.system.process_path(pid);
        let mut binary = path.as_deref().map(base_name).unwrap_or_default();
        if binary.is_empty() {
            binary = base_name(&self.system.process_name(pid)?);
        }
        if binary.is_empty() {
            return None;
        }
        let cache_key = path.unwrap_or_else(|| binary.clone());
        if !self.app_presets.descriptions.contains_key(&cache_key)
            && self.app_presets.pending.insert(cache_key.clone())
        {
            if let Some(reader) = self.app_presets.reader.as_mut() {
                reader.request(&cache_key);
            } else {
                self.app_presets.pending.remove(&cache_key);
                self.app_presets
                    .descriptions
                    .insert(cache_key.clone(), None);
            }
        }
        let description = self
            .app_presets
            .descriptions
            .get(&cache_key)
            .cloned()
            .flatten();
        let name = description.unwrap_or_else(|| program_display_name(&binary));
        Some(AppKey {
            binary,
            name,
            flatpak: String::new(),
        })
    }

    /// Observe the sessions and the window in front, run the chooser, and tell the GUI who plays
    /// and who is in force. Called on every 200 ms tick, on session events of the watched
    /// endpoint, on new rules, and once at start.
    pub(crate) fn update_app_presets(&mut self, now: Instant) {
        self.app_presets.poll_names();
        let lane = self.app_lane_state(now);
        if !lane.enabled {
            self.silence_app_presets();
            return;
        }
        let Some(endpoint) = lane.endpoint else {
            return;
        };
        if self.app_presets.watched_endpoint.as_deref() != Some(endpoint.as_str()) {
            // The APO moved from one real device to another: applications follow the default there
            // within moments, so the choice is kept and gives way by its own timers if they do
            // not. In the lane modes a change of the real device never reaches the choice either.
            let moved = lane.apo
                && self.app_presets.watched_apo
                && self.app_presets.watched_endpoint.is_some();
            self.system.watch_app_sessions(Some(&endpoint));
            self.app_presets.watched_endpoint = Some(endpoint.clone());
            self.app_presets.watched_apo = lane.apo;
            self.app_presets.failed_since = None;
            self.app_presets.gave_up = false;
            if moved {
                self.freeze_app_choice(now);
            } else {
                // A change of sound mode: nobody, observed fresh.
                self.app_presets.reset_choice();
                self.report_app_presets(None, Vec::new());
            }
        }

        // Frozen, or a failed listing still within its 3 s: hold the choice and the streams; the
        // chooser is told it is frozen so no timer runs.
        if lane.frozen
            || self
                .app_presets
                .failed_since
                .is_some_and(|since| now.saturating_duration_since(since) < LISTING_FAILURE_HOLD)
        {
            self.freeze_app_choice(now);
            return;
        }
        // Whether what plays goes through CrossFX at all (module docs): in the lane modes
        // everything on the virtual device does.
        let processed = !lane.apo || self.apo_heartbeat_processing;
        let has_rules = processed && self.app_presets.rules.iter().any(|rule| rule.has_preset);
        let Some(sessions) = self.system.playback_sessions(&endpoint, has_rules) else {
            if self.app_presets.failed_since.is_none() {
                self.app_presets.failed_since = Some(now);
                self.freeze_app_choice(now);
            } else if !self.app_presets.gave_up {
                // The 3 s are up: nobody, and no streams, until the sessions can be listed again.
                self.app_presets.gave_up = true;
                self.app_presets.reset_choice();
                self.report_app_presets(None, Vec::new());
            }
            return;
        };
        self.app_presets.failed_since = None;
        self.app_presets.gave_up = false;

        let own_exe = std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "crossfx.exe".to_owned());

        // Group the sessions by application (programs sharing one executable are one).
        let mut plays: Vec<(AppKey, bool, bool)> = Vec::new();
        let mut streams: Vec<AppStream> = Vec::new();
        for session in &sessions {
            let Some(key) = self.app_key_for_pid(session.pid) else {
                continue;
            };
            // Another process of CrossFX (a command-line test sound, say) plays to the real device
            // the APO runs on; it is no more an application here than this process is.
            if key.binary.eq_ignore_ascii_case(&own_exe) {
                continue;
            }
            let active = session.active && processed;
            let heard = if has_rules {
                self.session_heard_logged(session)
            } else {
                false
            };
            if let Some(slot) = plays
                .iter_mut()
                .find(|(known, ..)| known == &key || known.matches(&key))
            {
                slot.1 |= active;
                slot.2 |= heard;
            } else {
                plays.push((key.clone(), active, heard));
            }
            // Who plays is an active session: an open but inactive stream (stopped, or paused by
            // the player) is not a running application in the Applications list, though it is
            // still enumerated above for the chooser's release timing and events.
            if session.active
                && !streams
                    .iter()
                    .any(|stream| stream.app == key || stream.app.matches(&key))
            {
                streams.push(AppStream {
                    id: session.pid,
                    direction: DeviceDirection::Output,
                    app: key,
                    route: None,
                });
            }
        }
        plays.sort_by(|a, b| key_order(&a.0, &b.0));
        streams.sort_by(|a, b| key_order(&a.app, &b.app).then(a.id.cmp(&b.id)));

        // The window in front: matched by program name; CrossFX's own, the shell and unreadable
        // windows leave the previous answer in place.
        if let Some(pid) = self.system.front()
            && let Some(key) = self.app_key_for_pid(pid)
            && !is_shell_exe(&key.binary)
            && !key.binary.eq_ignore_ascii_case(&own_exe)
        {
            self.app_presets.front_key = Some(key);
        }

        let rules = self.app_presets.rules.clone();
        let now_ms = self.app_presets.clock_now(now);
        let facts: Vec<AppPlay> = plays
            .iter()
            .map(|(app, active, heard)| AppPlay {
                app: app.clone(),
                active: *active,
                heard: *heard,
            })
            .collect();
        let input = ChoiceInput {
            rules: &rules,
            plays: &facts,
            front: self.app_presets.front_key.as_ref(),
            enabled: true,
            frozen: false,
        };
        let chosen = self.app_presets.chooser.observe(now_ms, &input);
        let in_force = chosen.map(|key| {
            plays
                .iter()
                .find(|(known, ..)| known == &key || known.matches(&key))
                .map_or(key, |(known, ..)| known.clone())
        });
        self.report_app_presets(in_force, streams);
    }

    /// Tell the chooser it is frozen: the choice stays and no timer runs.
    fn freeze_app_choice(&mut self, now: Instant) {
        let now_ms = self.app_presets.clock_now(now);
        let rules = self.app_presets.rules.clone();
        let input = ChoiceInput {
            rules: &rules,
            plays: &[],
            front: None,
            enabled: true,
            frozen: true,
        };
        let _ = self.app_presets.chooser.observe(now_ms, &input);
    }

    /// Stop watching the output lane's sessions for presets by application and tell the GUI nobody
    /// is in force and nobody plays (power off, a detached lane, yielded to the original FxSound,
    /// another user's console, no virtual device, or the APO suspended or not engaged).
    pub(super) fn silence_app_presets(&mut self) {
        if self.app_presets.watched_endpoint.take().is_some() {
            self.system.watch_app_sessions(None);
        }
        self.app_presets.watched_apo = false;
        self.app_presets.failed_since = None;
        self.app_presets.gave_up = false;
        self.app_presets.reset_choice();
        self.report_app_presets(None, Vec::new());
    }

    /// Whether a session is heard, logging once when the meter interface cannot be read (active
    /// then counts as heard).
    fn session_heard_logged(&mut self, session: &SessionSound) -> bool {
        if session.active && session.meter.is_none() && !self.app_presets.no_meter_logged {
            self.app_presets.no_meter_logged = true;
            log::warn!(
                "application presets: a session's meter cannot be read; its active state counts \
                 as heard"
            );
        }
        session_heard(session)
    }

    /// Send who is in force and who plays when either changed.
    fn report_app_presets(&mut self, in_force: Option<AppKey>, streams: Vec<AppStream>) {
        if self.app_presets.sent_in_force != in_force {
            self.app_presets.sent_in_force = in_force.clone();
            self.notify(AudioToUi::AppInForce(in_force));
        }
        if self.app_presets.sent_streams != streams {
            self.app_presets.sent_streams = streams.clone();
            self.notify(AudioToUi::AppStreams(streams));
        }
    }
}

/// The last path component of a program path, trimmed.
fn base_name(path: &str) -> String {
    path.trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Order two keys for stable session lists: program first without case, then name.
fn key_order(a: &AppKey, b: &AppKey) -> std::cmp::Ordering {
    a.binary
        .to_lowercase()
        .cmp(&b.binary.to_lowercase())
        .then(a.name.cmp(&b.name))
}

fn is_shell_exe(binary: &str) -> bool {
    SHELL_EXES
        .iter()
        .any(|shell| binary.eq_ignore_ascii_case(shell))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasapi::{HEARD_FLOOR, SessionMeter};

    #[test]
    fn pure_helpers_read_program_names_shells_and_key_order() {
        assert_eq!(base_name("C:\\Games\\bf6.exe"), "bf6.exe");
        assert_eq!(base_name("/usr/bin/ffplay"), "ffplay");
        assert_eq!(base_name("  "), "");
        assert!(is_shell_exe("Explorer.EXE"));
        assert!(is_shell_exe("ApplicationFrameHost.exe"));
        assert!(!is_shell_exe("crossfx.exe"));
        assert!(!is_shell_exe("game.exe"));
        let a = AppKey {
            binary: "brave.exe".to_owned(),
            name: "Brave".to_owned(),
            flatpak: String::new(),
        };
        let b = AppKey {
            binary: "Brave.exe".to_owned(),
            name: "Brave Nightly".to_owned(),
            flatpak: String::new(),
        };
        assert_eq!(key_order(&a, &b), std::cmp::Ordering::Less);
        assert_eq!(key_order(&b, &a), std::cmp::Ordering::Greater);
        assert_eq!(key_order(&a, &a), std::cmp::Ordering::Equal);
    }

    #[test]
    fn session_level_applies_volume_mute_and_loudest_channel() {
        let loud = SessionSound {
            pid: 10,
            active: true,
            meter: Some(SessionMeter {
                peak: 0.5,
                muted: false,
                master: 0.5,
                channel_max: 0.4,
            }),
        };
        // 0.5 * 0.5 * 0.4 = 0.1 > 0.001
        assert!(session_heard(&loud));
        // Muted counts as 0.
        let muted = SessionSound {
            meter: Some(SessionMeter {
                muted: true,
                ..loud.meter.unwrap()
            }),
            ..loud
        };
        assert!(!session_heard(&muted));
        // A session at 1 % over a quiet stream is below −60 dBFS.
        let quiet = SessionSound {
            meter: Some(SessionMeter {
                peak: 0.05,
                muted: false,
                master: 0.01,
                channel_max: 1.0,
            }),
            ..loud
        };
        let quiet_level = 0.05_f32 * 0.01;
        assert!(quiet_level <= HEARD_FLOOR);
        assert!(!session_heard(&quiet));
        // A channel at 0 silences it.
        let zero_channel = SessionSound {
            meter: Some(SessionMeter {
                peak: 1.0,
                muted: false,
                master: 1.0,
                channel_max: 0.0,
            }),
            ..loud
        };
        assert!(!session_heard(&zero_channel));
        // No meter: active counts as heard; inactive never.
        let no_meter = SessionSound {
            pid: 11,
            active: true,
            meter: None,
        };
        assert!(session_heard(&no_meter));
        let inactive = SessionSound {
            active: false,
            ..no_meter
        };
        assert!(!session_heard(&inactive));
    }
}
