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
//!   endpoint's sound itself. CrossFX only asks ([`AudioToUi::ProbableProcessor`]), once the
//!   process has played to both through [`HINT_LOOKS`] looks over [`HINT_AFTER`] — an ordinary
//!   application with one stream on the default and another on the real device matches too, and a
//!   sound of a moment is no processor — or at the first look for a name on the
//!   **known-processors list** (`StartOptions::known_processors`: programs the user let process
//!   the sound before), so that the sound is heard twice for as short a time as can be. When that
//!   process no longer plays to both, that is said as well ([`AudioToUi::ProcessorGone`]), and one
//!   that comes back after it may be asked about [`HINTS`] times in a run.
//! - **The stand-aside for a processor** (1.1.5; the owner's decision of 2026-12-16): CrossFX
//!   **never** stands aside for a program by itself, the known-processors list included. Only the
//!   user's word does ([`UiToAudio::StepAsideFor`], the notice's "Step aside for `<name>`"), and
//!   it holds for as long as a process of that name runs ([`System::running`], the name compared
//!   without regard to case) — not for as long as it plays, so that its pauses change nothing and
//!   nothing is heard twice when its sound resumes. It ends, and CrossFX processes again and says
//!   so ([`AudioToUi::StepAsideEnded`]), when the program has closed, or when other programs could
//!   be heard on the FxSound device — a session's own meter above [`AUDIBLE`] — for
//!   [`NOT_PROCESSING_AFTER`] while it played nothing to the real device (rule 5: it processes
//!   nothing, and nothing would be heard). Silence on the FxSound device ends nothing, nor does a
//!   program that holds its stream open there and plays nothing (a game's menu, a voice chat). The
//!   user's "Process in CrossFX again" ([`UiToAudio::ProcessAgain`]) ends it too, and the program
//!   is then not asked about until it has closed. Only programs of this session count as running
//!   ([`System::running`]): the process list (`WTSEnumerateProcessesW`) gives each process's name
//!   and session without opening it, so another user's of the same name keeps nothing up for an
//!   ordinary user either. A process whose session cannot be read counts as running, as does every
//!   one when this process's own session cannot.
//! - **What ends it without a word**: the output lane switched off (the user's word), or the lane
//!   leaving the FxSound device it was for (another endpoint, the cable). CrossFX processes nothing
//!   there either, and once it processes on an FxSound device again the program may be asked about
//!   afresh, never stood aside for by itself. No real device to play to ends nothing: the program
//!   runs, and the device back, the lane stands aside again. Whether the program has closed is
//!   looked at whatever the lane does — off, or with no device —, so that a program closed and
//!   started again is asked about.
//! - **A word that cannot be acted on at once** — "Step aside" while the lane is off the FxSound
//!   device, or stands aside already (the fight guard's, or for another program) — is kept, and
//!   acted on at the first look that can, for as long as the program runs; the user's next word on
//!   the lane — switching it off, or "Process in CrossFX again" — drops it. ("Try again" ending the
//!   fight guard's stand-aside is what lets it be acted on.)

use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::messages::{AsideEnd, AudioToUi};

use super::browsers::AUDIBLE;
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

/// How often one program is named in a run: the second time only after it had gone. A stand-aside
/// for it that ended begins the count anew.
pub(crate) const HINTS: usize = 2;

/// How long other programs play to the FxSound device while the program stood aside for plays
/// nothing to the real device before CrossFX processes the sound again (rule 5).
pub(crate) const NOT_PROCESSING_AFTER: Duration = Duration::from_secs(4);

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
    /// The process of this name processes the FxSound endpoint, on the user's word: for as long as
    /// it runs.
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
            self.abort_capture_measurement_and_hold(now, "the console session changed");
        }
        self.mark_enabled_lanes();
        if self.mode.is_some() {
            self.resolve_mode();
            // The capture path's status follows the console rule too (outside the console
            // session the render resolver stops being effective, so the microphone path cannot
            // stay "apo").
            self.reprobe_capture_facts(now);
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
            Some((device, None, None)),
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
            self.drop_step_aside("the lane is not on the FxSound device");
            self.lanes.output.aside = None;
            return false;
        }
        // N8 of a processor names the program and the FxSound device; the fight guard's says no
        // name, as before.
        let names = match &self.lanes.output.aside {
            Some(Aside::Processor(name)) => Some((
                self.lanes
                    .output
                    .virtual_device
                    .as_ref()
                    .map(|device| device.name.clone()),
                None,
                Some(name.clone()),
            )),
            _ => None,
        };
        let error = if names.is_some() {
            AudioError::SteppedAsideForProcessor
        } else {
            AudioError::SteppedAsideForAnotherProgram
        };
        self.stop_lane(direction, Stop::Abandon);
        let lane = self.lanes.get_mut(direction);
        lane.held = true;
        lane.dormant = false;
        self.commit(direction, selection);
        self.report_error_about(direction, error, names);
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
    /// device (module docs, the probable-processor hint and the stand-aside for a processor): end a
    /// stand-aside whose program has closed or processes nothing, forget the programs the user
    /// took the processing back from once they have closed, and ask about those that may be
    /// processing the sound — at once for a known processor — or say they no longer do.
    pub(super) fn look_for_processors(&mut self, now: Instant) {
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let standing = match &self.lanes.output.aside {
            Some(Aside::Processor(name)) => Some(name.clone()),
            _ => None,
        };
        // One read of the process list for all of them, and only when one needs it.
        let wanted: Vec<String> = standing
            .iter()
            .chain(&self.aside_asked)
            .chain(&self.declined)
            .cloned()
            .collect();
        let running = (!wanted.is_empty())
            .then(|| self.system.running(&wanted))
            .flatten();
        let closed = |name: &str| {
            running
                .as_ref()
                .is_some_and(|running| !running.iter().any(|exe| same(exe, name)))
        };
        if let Some(running) = &running {
            self.forget_the_closed(running);
        }
        if let Some(name) = self.aside_asked.clone()
            && closed(&name)
        {
            log::info!("{name} has closed before CrossFX could stand aside for it");
            self.aside_asked = None;
        }
        // The program stood aside for has closed: whatever the lane does now, so that one closed
        // and started again while the lane was off or had no device is asked about, not stood
        // aside for (review y-2). Said only where CrossFX processes again on it.
        if let Some(name) = &standing
            && closed(name)
        {
            let lane = &self.lanes.output;
            match lane
                .virtual_device
                .as_ref()
                .filter(|device| device.kind == VirtualKind::FxSound && lane.enabled)
                .filter(|_| lane.target.is_some())
            {
                Some(device) => {
                    let device = device.name.clone();
                    self.end_step_aside(name.clone(), device, AsideEnd::Closed);
                }
                None => self.drop_step_aside("it has closed"),
            }
            return;
        }
        let lane = &self.lanes.output;
        let (Some(device), Some(target)) = (
            lane.virtual_device
                .as_ref()
                .filter(|device| device.kind == VirtualKind::FxSound && lane.enabled),
            lane.target.clone(),
        ) else {
            // The lane is not on the FxSound device: nobody processes it in CrossFX's stead.
            self.not_processing_since = None;
            for suspect in std::mem::take(&mut self.suspects) {
                self.processor_gone(suspect);
            }
            return;
        };
        // The user's word kept for when it could be acted on: now, as the lane is on the FxSound
        // device and stands aside for nobody (the fight guard's over, say, or switched on again).
        if lane.aside.is_none()
            && let Some(name) = self.aside_asked.take()
        {
            self.stand_aside_now(name);
            return;
        }
        let runs = lane.stream.is_some();
        if !runs && standing.is_none() && self.suspects.is_empty() {
            return;
        }
        let (render, device_name) = (device.render.clone(), device.name.clone());
        let on_device = self.system.playing(&target);
        let on_render = self.system.playing(&render);
        let mut names: Vec<String> = on_render
            .iter()
            .filter(|pid| on_device.contains(pid))
            .filter_map(|&pid| self.system.process_name(pid))
            .collect();
        names.sort();
        names.dedup();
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
        if let Some(name) = standing {
            // Rule 5: others can be heard on the FxSound device, and the program puts nothing on
            // the real device — for a while, not for a stream it opens anew. A session held open
            // in silence is nobody playing (review y-1).
            let others = self
                .system
                .session_peaks(&render)
                .into_iter()
                .filter(|&(_, peak)| peak > AUDIBLE)
                .any(|(pid, _)| {
                    self.system
                        .process_name(pid)
                        .is_none_or(|exe| !same(&exe, &name))
                });
            let it_plays = on_device.iter().any(|&pid| {
                self.system
                    .process_name(pid)
                    .is_some_and(|exe| same(&exe, &name))
            });
            if others && !it_plays {
                let since = *self.not_processing_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= NOT_PROCESSING_AFTER {
                    self.end_step_aside(name, device_name, AsideEnd::NotProcessing);
                }
            } else {
                self.not_processing_since = None;
            }
            return;
        }
        if !runs {
            return;
        }
        let mut named = Vec::new();
        for name in names {
            if self.declined.iter().any(|declined| same(declined, &name)) {
                continue;
            }
            let known = self.known_processors.iter().any(|known| same(known, &name));
            let suspect = match self
                .suspects
                .iter()
                .position(|suspect| same(&suspect.name, &name))
            {
                Some(at) => {
                    let suspect = &mut self.suspects[at];
                    suspect.looks = suspect.looks.saturating_add(1);
                    suspect
                }
                None => {
                    self.suspects.push(Suspect {
                        name: name.clone(),
                        since: now,
                        looks: 1,
                        told: false,
                        missed: None,
                    });
                    self.suspects.last_mut().expect("just pushed")
                }
            };
            let long_enough = suspect.looks >= HINT_LOOKS
                && now.saturating_duration_since(suspect.since) >= HINT_AFTER;
            if suspect.told || !(known || long_enough) {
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

    /// The programs the user took the processing back from that no longer run in this session,
    /// among `running`: asked about afresh when they come back, the count of the run begun anew.
    /// Another session's process of the same name is none of this session's, so it forgets them too.
    fn forget_the_closed(&mut self, running: &[String]) {
        let (gone, kept): (Vec<String>, Vec<String>) = std::mem::take(&mut self.declined)
            .into_iter()
            .partition(|name| !running.iter().any(|exe| exe.eq_ignore_ascii_case(name)));
        self.declined = kept;
        for name in gone {
            log::info!("{name} has closed: it may be asked about again");
            self.hinted
                .retain(|hinted| !hinted.eq_ignore_ascii_case(&name));
        }
    }

    /// The stand-aside for `name` ends by itself (`why`): CrossFX processes the sound of `device`
    /// again and says so, and the program may be asked about afresh — it is still known.
    fn end_step_aside(&mut self, name: String, device: String, why: AsideEnd) {
        match why {
            AsideEnd::Closed => log::info!("output lane: {name} has closed; CrossFX takes over"),
            AsideEnd::NotProcessing => log::info!(
                "output lane: {name} plays nothing to the real device while others play to \
                 {device}; CrossFX takes over"
            ),
        }
        self.not_processing_since = None;
        self.hinted
            .retain(|hinted| !hinted.eq_ignore_ascii_case(&name));
        let lane = &mut self.lanes.output;
        lane.aside = None;
        lane.needs_rules = lane.enabled;
        self.notify(AudioToUi::StepAsideEnded { name, device, why });
    }

    /// The stand-aside for a program, and a word for one kept for later, end without a word
    /// (`why`): the output lane is off, or left the FxSound device it was for, or (with no device to
    /// play to) the program has closed —
    /// CrossFX processes nothing there either. The programs may be asked about afresh once the lane
    /// processes on an FxSound device again (reviews y-2, y-3): never stood aside for by themselves.
    pub(super) fn drop_step_aside(&mut self, why: &str) {
        let standing = match &self.lanes.output.aside {
            Some(Aside::Processor(name)) => Some(name.clone()),
            _ => None,
        };
        let names: Vec<String> = standing
            .iter()
            .cloned()
            .chain(self.aside_asked.take())
            .collect();
        if names.is_empty() {
            return;
        }
        log::info!("output lane: {why}; CrossFX stands aside for none of {names:?} now");
        if standing.is_some() {
            self.lanes.output.aside = None;
            self.not_processing_since = None;
        }
        self.hinted
            .retain(|hinted| !names.iter().any(|name| hinted.eq_ignore_ascii_case(name)));
    }

    /// The user's word on a probable processor: step aside for `name` (the notice's button), for
    /// as long as a process of that name runs. It joins the known-processors list for this run —
    /// the app keeps it in the settings — so that it is asked about at once next time. Nothing is
    /// done for a program that has closed meanwhile. While the output lane is not on an FxSound
    /// device, or stands aside already — the fight guard's, or for another program —, the word is
    /// kept and acted on at the first look that can, for as long as the program runs (review y-5:
    /// the application has taken the notice down, and a word dropped here would be lost).
    pub(super) fn step_aside_for(&mut self, name: String) {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        if !self.known_processors.iter().any(|known| same(known, &name)) {
            log::info!("{name} is a known processor now");
            self.known_processors.push(name.clone());
        }
        // Its notice is answered: the application took it down.
        self.suspects.retain(|suspect| !same(&suspect.name, &name));
        let lane = &self.lanes.output;
        let on_fxsound = lane.enabled
            && lane
                .virtual_device
                .as_ref()
                .is_some_and(|device| device.kind == VirtualKind::FxSound);
        if matches!(&lane.aside, Some(Aside::Processor(standing)) if same(standing, &name)) {
            return;
        }
        if self
            .system
            .running(std::slice::from_ref(&name))
            .is_some_and(|running| running.is_empty())
        {
            log::info!("{name} has closed meanwhile: CrossFX goes on processing");
            return;
        }
        let lane = &self.lanes.output;
        if !on_fxsound || lane.aside.is_some() {
            log::info!(
                "output lane: not on the FxSound device, or aside already: CrossFX stands aside \
                 for {name} as soon as it can, while it runs"
            );
            self.aside_asked = Some(name);
            return;
        }
        self.stand_aside_now(name);
    }

    /// Stand the output lane aside for `name` now, on the user's word ([`Self::step_aside_for`]).
    fn stand_aside_now(&mut self, name: String) {
        log::warn!("output lane: CrossFX stands aside for {name} while it runs, as the user asked");
        self.declined
            .retain(|declined| !declined.eq_ignore_ascii_case(&name));
        self.not_processing_since = None;
        let lane = &mut self.lanes.output;
        lane.aside = Some(Aside::Processor(name));
        lane.needs_rules = lane.enabled;
    }

    /// "Process in CrossFX again": the stand-aside for a program at the user's word ends, and that
    /// program is not asked about until it has closed. The fight guard's stand-aside is not this
    /// button's (its notice has "Try again").
    pub(super) fn process_again(&mut self) {
        let lane = &mut self.lanes.output;
        let Some(Aside::Processor(name)) = lane.aside.clone() else {
            return;
        };
        log::info!("output lane: the user takes the processing back from {name}");
        // A word kept for another program is answered too: the user wants CrossFX to process.
        if let Some(asked) = self.aside_asked.take() {
            log::info!("output lane: the kept word to stand aside for {asked} is dropped");
        }
        let lane = &mut self.lanes.output;
        lane.aside = None;
        lane.needs_rules = lane.enabled;
        self.not_processing_since = None;
        if !self
            .declined
            .iter()
            .any(|declined| declined.eq_ignore_ascii_case(&name))
        {
            self.declined.push(name);
        }
    }
}
