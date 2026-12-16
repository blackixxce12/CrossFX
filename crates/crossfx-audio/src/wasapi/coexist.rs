//! Coexistence with other users' CrossFX and with other programs on the FxSound device (the driver
//! design §4.7, D17, K7; rev 2 §4.7).
//!
//! # Several users: the console rule decides
//!
//! The FxSound endpoint and a cable are one device for the whole machine, and the default devices
//! may be too, but every user runs a CrossFX of their own. So a lane renders only while its session
//! is the active console session ([`System::console_session`], read again on every session change
//! the engine's one `WTSRegisterSessionNotification` handler hears, [`Event::Console`]). A lane
//! outside it stands aside — its defaults handed back, nothing processed — and says so (notice N9,
//! [`AudioError::SteppedAsideForAnotherSession`]), whatever any mutex says; the facts give every
//! FxSound devnode as held by another session meanwhile (`driver::facts`), so the selector's
//! entries 3 and 4 read `other_session`.
//!
//! The mutex `Global\CrossFX.Lane.<hash>` ([`lane_mutex_name`]), one per virtual endpoint, is only
//! a **hand-over aid**: the console session's lane takes it before it renders, and waits for it at
//! most [`HAND_OVER_WAIT`] — for the previous console session's lane to stand aside — and then, on
//! that timeout or when the mutex cannot be opened at all (a DACL that denies this user), logs
//! `lane_mutex_untrusted` and renders anyway. Any local account can create a `Global\` mutex first
//! and hold it for ever; a genuine previous lane has stood aside by the console rule within the
//! wait, so all the timeout can override is such a squatter. Holding the mutex never beats the
//! console rule: a lane outside the console session stands aside even with it free.
//!
//! # Other programs on the FxSound device
//!
//! - **The fight guard** (rev 2 Q7, OD21): in a driver mode, while the output lane runs, a desktop
//!   pick of the very device the lane already plays to — which changes nothing for the user and
//!   only undoes the lane's claim, so it is another program setting the default back each time
//!   CrossFX takes it — counted once per settle; [`FIGHT_MOVES`] of them within [`FIGHT_WINDOW`]
//!   and the lane stands aside, the default left where the other program put it (`Stop::Abandon`),
//!   with notice N8 ([`AudioError::SteppedAsideForAnotherProgram`]). The user's power, device pick,
//!   ranking, mode change or "Try again", or a wake, ends it (`Engine::clear_latch`).
//! - **The probable-processor hint** (N10): a process other than CrossFX that plays to the FxSound
//!   endpoint the lane captures and also to the lane's real device may be processing that
//!   endpoint's sound itself. CrossFX only says so ([`AudioToUi::ProbableProcessor`]), and only once
//!   the process has played to both through [`HINT_LOOKS`] looks over [`HINT_AFTER`]: an ordinary
//!   application with one stream on the default and another on the real device matches too, and a
//!   sound of a moment is no processor. When that process no longer plays to both, that is said as
//!   well ([`AudioToUi::ProcessorGone`]), and one that comes back after it may be named
//!   [`HINTS`] times in a run. CrossFX stands aside only on the user's word
//!   ([`UiToAudio::StepAsideFor`], the notice's "Step aside for `<name>`") or for a name on the
//!   **known-processors list** (`StartOptions::known_processors`, the user's earlier answers), and
//!   only for as long as that process is still there.

use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::messages::AudioToUi;

use super::endpoints::{self, VirtualKind};
use super::{Engine, Stop, System};
use crate::AudioError;
use crate::devices::Selection;

/// How long the console session's lane waits for the hand-over mutex before it renders anyway.
pub(crate) const HAND_OVER_WAIT: Duration = Duration::from_secs(2);

/// The fight guard's window, and how many moves within it are a fight.
pub(crate) const FIGHT_WINDOW: Duration = Duration::from_secs(10);
pub(crate) const FIGHT_MOVES: usize = 3;

/// How long, and through how many looks, a program plays to both devices before it is named as a
/// probable processor (N10).
pub(crate) const HINT_AFTER: Duration = Duration::from_secs(10);
pub(crate) const HINT_LOOKS: u32 = 3;

/// How often one program is named in a run: the second time only after it had gone.
pub(crate) const HINTS: usize = 2;

/// A program seen playing both to the FxSound endpoint and to the lane's real device.
#[derive(Debug)]
pub(crate) struct Suspect {
    name: String,
    /// Since when it has done so, through how many looks.
    since: Instant,
    looks: u32,
    /// The application was told ([`AudioToUi::ProbableProcessor`]).
    told: bool,
    /// The first look that no longer found it. One told is gone a beat later: a stream opened anew
    /// is missing for a moment.
    missed: Option<Instant>,
}

/// A hand-over mutex held: released when dropped.
pub(crate) trait LaneLock {}

/// What an attempt to take a hand-over mutex found.
pub(crate) enum LockAttempt {
    /// Taken: this lane's until dropped.
    Taken(Box<dyn LaneLock>),
    /// Another process holds it.
    Busy,
    /// It cannot be opened or waited on: a DACL that denies this user, or no such object at all.
    Denied,
}

/// What a lane holds of its virtual endpoint's hand-over mutex while it renders.
pub(crate) enum Hold {
    /// The mutex itself.
    Mutex(#[allow(dead_code)] Box<dyn LaneLock>),
    /// Nothing that can be trusted: the wait was up, or the mutex could not be opened, and the lane
    /// renders anyway (`lane_mutex_untrusted`).
    Untrusted,
}

/// Why the output lane stands aside for another program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Aside {
    /// The fight guard tripped.
    Fight,
    /// The process of this name, on the known-processors list or the user's word, processes the
    /// FxSound endpoint.
    Processor(String),
}

/// The hand-over mutex of the virtual endpoint `endpoint`: `Global\CrossFX.Lane.` and the 64-bit
/// FNV-1a hash of its id, lower-cased (endpoint ids are compared without regard to case), in hex.
pub(crate) fn lane_mutex_name(endpoint: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in endpoint.trim().to_lowercase().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!(r"Global\CrossFX.Lane.{hash:016x}")
}

impl<S: System> Engine<S> {
    /// A session change was heard ([`Event::Console`]), or the engine starts: read the console rule
    /// again, and when it changed have both lanes' rules run on it — a lane leaving the console
    /// session stands aside, one coming back takes over — and the facts resolved on it.
    pub(super) fn console_changed(&mut self, now: Instant) {
        let console = self.system.console_session();
        if console == self.console {
            return;
        }
        self.console = console;
        if console {
            log::info!("this session is the console session again: the lanes take over");
        } else {
            log::warn!(
                "this session is not the console session: the lanes stand aside for the console \
                 user's CrossFX"
            );
        }
        self.mark_enabled_lanes();
        if self.mode.is_some() {
            self.resolve_mode();
        }
        self.list_dirty = true;
        // The start-time one-shot without a `DefaultsUser` runs only in the console session.
        self.first_defaults(now);
    }

    /// Whether `direction`'s lane stands aside for the console rule — this session is not the
    /// console session — and if so, do it, before anything is planned: stop with the default handed
    /// back, and the reason (N9) reported once. The lane keeps its device for when it takes over.
    pub(super) fn stand_aside_for_the_console(&mut self, direction: DeviceDirection) -> bool {
        if self.console {
            return false;
        }
        self.stop_lane(direction, Stop::HandBack);
        let lane = self.lanes.get_mut(direction);
        lane.held = lane.target.is_some();
        lane.dormant = false;
        // N9 names the device the other session's CrossFX uses (the driver design rev 2 §4.9): the
        // lane's virtual device, or, before the lane has stood on one, the one its plan would take
        // (read only; nothing is claimed here).
        let render = match self.lanes.get(direction).virtual_device.as_ref() {
            Some(device) => Some(device.render.clone()),
            None => {
                let input_on = self
                    .lanes
                    .input
                    .virtual_device
                    .as_ref()
                    .map(|device| device.render.as_str());
                endpoints::plan(
                    &self.endpoints,
                    self.output_kinds(),
                    self.lanes.output.enabled,
                    input_on,
                    |id| self.in_users_use(id),
                )
                .get(direction)
                .map(|device| device.render.clone())
                // Outside the console session the FxSound entries do not run here, so the plan
                // takes none of them: the output lane's is then the FxSound device itself.
                .or_else(|| {
                    (direction == DeviceDirection::Output)
                        .then(|| {
                            self.endpoints.iter().find(|endpoint| {
                                endpoint.direction == DeviceDirection::Output
                                    && endpoint.virtual_kind() == Some(VirtualKind::FxSound)
                            })
                        })
                        .flatten()
                        .map(|endpoint| endpoint.id.clone())
                })
            }
        };
        let device = render.and_then(|render| self.known_name(&render));
        self.report_error_about(
            direction,
            AudioError::SteppedAsideForAnotherSession,
            Some((device, None)),
        );
        true
    }

    /// Whether the output lane stands aside for another program now ([`Aside`]) and if so, do it:
    /// stop with the default left where the other program put it, the lane on its device and
    /// playing nothing, and the reason (N8) reported once.
    pub(super) fn stand_aside(
        &mut self,
        direction: DeviceDirection,
        selection: &Selection,
    ) -> bool {
        if direction != DeviceDirection::Output || self.lanes.output.aside.is_none() {
            return false;
        }
        // Only another program on the FxSound device is stood aside for: on a cable, the lane runs
        // whatever was decided on an FxSound endpoint before (a stand-aside that outlived its
        // device, e.g. `auto` moving from the driver to the cable).
        let on_fxsound = self
            .lanes
            .output
            .virtual_device
            .as_ref()
            .is_some_and(|device| device.kind == VirtualKind::FxSound);
        if !on_fxsound {
            log::info!("output lane: not on the FxSound device; the stand-aside ends");
            self.lanes.output.aside = None;
            return false;
        }
        let error = AudioError::SteppedAsideForAnotherProgram;
        self.stop_lane(direction, Stop::Abandon);
        let lane = self.lanes.get_mut(direction);
        lane.held = true;
        lane.dormant = false;
        self.commit(direction, selection);
        self.report_error(direction, error);
        true
    }

    /// Whether `direction`'s lane may render on `endpoint` now, as far as the hand-over mutex goes
    /// (module docs): it holds it already or takes it; it cannot be opened, or the wait is up — the
    /// lane renders anyway; or another process holds it, and the lane's rules run again on the next
    /// beat, until the wait is up.
    pub(super) fn hand_over(
        &mut self,
        direction: DeviceDirection,
        endpoint: &str,
        now: Instant,
    ) -> bool {
        if self.lanes.get(direction).hold.is_some() {
            return true;
        }
        let attempt = self.system.lane_lock(endpoint);
        let lane = self.lanes.get_mut(direction);
        match attempt {
            LockAttempt::Taken(lock) => {
                lane.hold = Some(Hold::Mutex(lock));
                lane.hand_over_until = None;
                true
            }
            LockAttempt::Denied => {
                log::warn!(
                    "{} lane: lane_mutex_untrusted: the hand-over mutex of {endpoint} cannot be \
                     opened; the lane renders anyway",
                    direction.key()
                );
                lane.hold = Some(Hold::Untrusted);
                lane.hand_over_until = None;
                true
            }
            LockAttempt::Busy => {
                let first = lane.hand_over_until.is_none();
                let until = *lane.hand_over_until.get_or_insert(now + HAND_OVER_WAIT);
                if now >= until {
                    log::warn!(
                        "{} lane: lane_mutex_untrusted: the hand-over mutex of {endpoint} is still \
                         held after {HAND_OVER_WAIT:?}; the lane renders anyway",
                        direction.key()
                    );
                    lane.hold = Some(Hold::Untrusted);
                    lane.hand_over_until = None;
                    return true;
                }
                if first {
                    log::info!(
                        "{} lane: waiting for the previous console session's lane to let go of \
                         {endpoint}",
                        direction.key()
                    );
                }
                lane.needs_rules = true;
                lane.next_attempt = (now + super::SUPERVISOR_PERIOD).min(until);
                false
            }
        }
    }

    /// The desktop picked, for a playback role the output lane follows, the very device it already
    /// plays to ([`Self::decide_default`]): one move of a possible fight, counted once per settle,
    /// and only while the lane runs on an FxSound endpoint. The third within [`FIGHT_WINDOW`] has
    /// the lane stand aside.
    pub(super) fn count_fight(&mut self, now: Instant) {
        let lane = &mut self.lanes.output;
        let on_fxsound = lane
            .virtual_device
            .as_ref()
            .is_some_and(|device| device.kind == VirtualKind::FxSound);
        if lane.stream.is_none() || !on_fxsound || lane.aside.is_some() {
            return;
        }
        lane.fights
            .retain(|at| now.saturating_duration_since(*at) < FIGHT_WINDOW);
        if lane.fights.last() == Some(&now) {
            return;
        }
        lane.fights.push(now);
        if lane.fights.len() >= FIGHT_MOVES {
            log::warn!(
                "output lane: the default was moved off the FxSound device {} times within \
                 {FIGHT_WINDOW:?} by someone else: another program processes it, and CrossFX \
                 stands aside",
                lane.fights.len()
            );
            lane.fights.clear();
            lane.aside = Some(Aside::Fight);
            lane.needs_rules = lane.enabled;
        }
    }

    /// Look at who plays both to the FxSound endpoint the output lane captures and to its real
    /// device (module docs, the probable-processor hint): stand aside for one on the
    /// known-processors list, take back a stand-aside whose process is gone, and say of the rest
    /// that they may be processing the sound, or no longer do.
    pub(super) fn look_for_processors(&mut self, now: Instant) {
        let lane = &self.lanes.output;
        let (Some(device), Some(target)) = (
            lane.virtual_device
                .as_ref()
                .filter(|device| device.kind == VirtualKind::FxSound && lane.enabled),
            lane.target.clone(),
        ) else {
            // The lane is not on the FxSound device: nobody processes it in CrossFX's stead.
            self.aside_missed = None;
            for suspect in std::mem::take(&mut self.suspects) {
                self.processor_gone(suspect);
            }
            return;
        };
        let standing = matches!(lane.aside, Some(Aside::Processor(_)));
        let runs = lane.stream.is_some();
        if !runs && !standing && self.suspects.is_empty() {
            return;
        }
        let (render, device_name) = (device.render.clone(), device.name.clone());
        let on_device = self.system.playing(&target);
        let mut names: Vec<String> = self
            .system
            .playing(&render)
            .into_iter()
            .filter(|pid| on_device.contains(pid))
            .filter_map(|pid| self.system.process_name(pid))
            .collect();
        names.sort();
        names.dedup();
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        for mut suspect in std::mem::take(&mut self.suspects) {
            if names.iter().any(|name| same(name, &suspect.name)) {
                suspect.missed = None;
            } else {
                let missed = *suspect.missed.get_or_insert(now);
                if !suspect.told || now.saturating_duration_since(missed) >= super::ORIGINAL_EVERY {
                    self.processor_gone(suspect);
                    continue;
                }
            }
            self.suspects.push(suspect);
        }
        if let Some(Aside::Processor(name)) = self.lanes.output.aside.clone() {
            if names.iter().any(|seen| same(seen, &name)) {
                self.aside_missed = None;
                return;
            }
            // A stream it opens anew is missing for a moment (`Suspect::missed`): the lane takes
            // over only once it has been gone for a whole look, not to render beside it.
            let missed = *self.aside_missed.get_or_insert(now);
            if now.saturating_duration_since(missed) >= super::ORIGINAL_EVERY {
                self.aside_missed = None;
                log::info!(
                    "output lane: {name} no longer plays to both devices; CrossFX takes over"
                );
                let lane = &mut self.lanes.output;
                lane.aside = None;
                lane.needs_rules = lane.enabled;
            }
            return;
        }
        if !runs {
            return;
        }
        if let Some(known) = names
            .iter()
            .find(|name| self.known_processors.iter().any(|known| same(known, name)))
        {
            log::warn!(
                "output lane: {known}, a known processor, plays to {device_name} and to the real \
                 device: CrossFX stands aside for it"
            );
            self.suspects.retain(|suspect| !same(&suspect.name, known));
            self.aside_missed = None;
            let lane = &mut self.lanes.output;
            lane.aside = Some(Aside::Processor(known.clone()));
            lane.needs_rules = lane.enabled;
            return;
        }
        let mut named = Vec::new();
        for name in names {
            let Some(suspect) = self
                .suspects
                .iter_mut()
                .find(|suspect| same(&suspect.name, &name))
            else {
                self.suspects.push(Suspect {
                    name,
                    since: now,
                    looks: 1,
                    told: false,
                    missed: None,
                });
                continue;
            };
            suspect.looks = suspect.looks.saturating_add(1);
            if suspect.told
                || suspect.looks < HINT_LOOKS
                || now.saturating_duration_since(suspect.since) < HINT_AFTER
            {
                continue;
            }
            let hinted = self
                .hinted
                .iter()
                .filter(|hinted| same(hinted, &name))
                .count();
            if hinted >= HINTS {
                continue;
            }
            suspect.told = true;
            named.push(name);
        }
        for name in named {
            log::info!(
                "output lane: {name} plays to {device_name} and to the real device too, and may be \
                 processing its sound"
            );
            self.hinted.push(name.clone());
            self.notify(AudioToUi::ProbableProcessor {
                name,
                device: device_name.clone(),
            });
        }
    }

    /// `suspect` no longer plays to both devices: the application hears it if it was told of it.
    fn processor_gone(&mut self, suspect: Suspect) {
        if suspect.told {
            log::info!(
                "output lane: {} no longer plays to both devices",
                suspect.name
            );
            self.notify(AudioToUi::ProcessorGone { name: suspect.name });
        }
    }

    /// The user's word on a probable processor: step aside for `name` (the notice's button). It
    /// joins the known-processors list for this run — the app keeps it in the settings — and the
    /// lane stands aside for it while it is there.
    pub(super) fn step_aside_for(&mut self, name: String, now: Instant) {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        if !self
            .known_processors
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&name))
        {
            log::info!("{name} is a known processor now");
            self.known_processors.push(name);
        }
        self.look_for_processors(now);
    }
}
