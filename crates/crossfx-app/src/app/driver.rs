//! The FxSound driver's app surface (item 3.4; the driver design §4.6–§4.10, W7): the notices the
//! driver design owns — N1–N6 and N8–N11 —, what of them persists past the window's four-second
//! notice (the status keys `exclusive_hold`, `original_fxsound_running`, `fxsound_driver` and
//! `edition`, and the tray's tooltip), and the restart after a crash.
//!
//! - **N1–N3** (another application's exclusive use, §4.6) and **N8**, **N9** (§4.7, another
//!   program or another session's CrossFX has the FxSound device) come from the engine's errors,
//!   matched by their English text as every engine error is; each is kept per lane until that lane
//!   processes again, and N1–N3 and the fight guard's N8 offer "Try again" (`UiToAudio::Restart`,
//!   which clears the latch and the fight guard's stand-aside). N8 of a program the user let
//!   process the sound names it and the FxSound device, and offers "Process in CrossFX again"
//!   (`UiToAudio::ProcessAgain`, 1.1.5). They **stand** while latched (§4.9, "persistent:
//!   yes, while latched"; fix round 1 of wave 4, pb2): whenever the window is in sight and no
//!   other notice is up, the latched lane's notice and its button come back, until the lane
//!   processes again, "Try again" is clicked, or the user dismisses it — then until the window is
//!   next shown.
//! - **N4, N5** (and N9 for a lane that went to another session) are decided on the engine's
//!   resolutions by [`loss_notice`]: the driver the effective entry ran on is no longer usable. In
//!   1.1.0 the APO is never offered (`apo_offer` never holds, D31), so N4 is shown on every loss —
//!   its "is gone" variant where CrossFX's record had the driver (the `.msi` edition's own words
//!   there, pb5), and its exit-30 variant for R11's loss, never joined by N5. R11's loss is judged
//!   on "no working FxSound driver at any time since the boot" (pb4): a first resolution without
//!   one waits [`R11_GRACE`] for a driver that is still arriving, and any resolution that finds
//!   one in the meantime marks the restart judged and says nothing.
//! - **N6** is the engine's own warning while the original FxSound runs (already translated), and
//!   the hint about the original's own start with Windows after it, as one text (pb1); its toast
//!   is shown once ever (`original_fxsound_toasted`, pb16), and never in a run whose N11 toast
//!   came first: the toast has one slot, and N11's is the one a crash depends on.
//! - **N10** is the engine's question about a probable other processor, with "Step aside", which
//!   sends `UiToAudio::StepAsideFor` and keeps the name in the settings (`known_processors`, which
//!   only has it asked about at once next time: CrossFX never stands aside by itself, 1.1.5). It
//!   stands like N1–N3 until answered — "Step aside", or dismissed (pb8; the engine may ask once
//!   more in the run, after the program had gone) — or until the program no longer plays to both
//!   devices (o1). While the window is out of sight it is a desktop notification as well, once per
//!   program in a run, whose click opens the window with the question (the owner's answer of
//!   2026-12-16) — but, like N6's, never in a run whose N11 toast went out (pb16). The end of a
//!   stand-aside the engine decides — the program closed, or it processes nothing (rule 5) — is
//!   said in the window ([`App::step_aside_ended`]).
//! - **N11** is the restarted instance's (`--after-crash`): a toast, and in the window the first
//!   time it is in sight, since the restart is hidden; and a line in the guard's log for T-C15.
//!
//! A notice that must be read once — N11, R11's N4 and A9 (`super::modes`) — is **kept** while the
//! window is out of sight (hidden in the tray, or minimised) and raised the first time it is in
//! sight; what it records (R11's mark, A9's `shown`) is written only then (pb3, pb8). One that is
//! never seen in a run records nothing, and is decided again at the next start.
//!
//! Kept and standing notices are kept as what they are about, and put into words when they are
//! shown ([`super::words`], o2).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossfx_audio::APO_ORIGINAL_FXSOUND_RUNNING;
use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::{DriverState, Entry, Reason, Resolution, UpgradeNotice};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::messages::AsideEnd;
use crossfx_core::messages::UiToAudio;
use crossfx_ui::modes::{
    self, DriverNotice, N1, N1_NAMED, N2, N2_NAMED, N3, N3_NAMED, N8, N8_PROCESSOR, N9, N9_NAMED,
    N11, PROCESSOR_CLOSED, PROCESSOR_IDLE, STOPPED_EXCLUSIVE, STOPPED_OTHER_SESSION,
    STOPPED_PROCESSOR, WAITING_FOR_THE_ORIGINAL,
};
use crossfx_ui::state::NoticeLink;

use super::App;
use super::alerts::Cause;
use super::words::Words;
use crate::events::AppEvent;
use crate::notify::Message;

/// How long a negative R11 judgement waits for a driver still arriving at the start after the
/// restart (pb4): CrossFX autostarts at logon, often before Windows has started the FxSound
/// device and given it its endpoint. A resolution within it that finds a working FxSound driver
/// ends the wait with nothing said.
pub const R11_GRACE: Duration = Duration::from_secs(60);

/// What holds a lane in exclusive mode (§4.6): its virtual device or its real one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// The lane's virtual device: the FxSound device or cable the output lane captures, or the
    /// cable the microphone lane plays into.
    VirtualDevice,
    /// The lane's real device: the speakers, or the microphone.
    Device,
}

impl Hold {
    /// `--status`'s word for it.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::VirtualDevice => "virtual_device",
            Self::Device => "device",
        }
    }
}

/// Why the output lane stands aside for somebody else's processing (§4.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aside {
    /// Another program processes the FxSound device's sound: the fight guard (N8).
    AnotherProgram,
    /// The program the user let process the FxSound device's sound, for as long as it runs (N8 of
    /// a processor, which names it: `TroubleNames::program`).
    Processor,
    /// CrossFX in another user's session has the device, or this session is not the console's
    /// (N9).
    AnotherSession,
}

/// One engine error the driver design gives a notice of its own (N1–N3, N8, N9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneTrouble {
    /// `direction`'s lane is held in exclusive mode.
    Exclusive {
        direction: DeviceDirection,
        hold: Hold,
    },
    /// The output lane stands aside.
    Aside(Aside),
}

impl LaneTrouble {
    /// The trouble the engine's error `message` about `direction` (the output lane where it names
    /// none) says, or `None` for every other error.
    #[must_use]
    pub fn of(direction: Option<DeviceDirection>, message: &str) -> Option<Self> {
        use crossfx_audio::AudioError;
        let is = |error: AudioError| message == error.to_string();
        let direction = direction.unwrap_or(DeviceDirection::Output);
        if is(AudioError::VirtualDeviceInExclusiveUse) {
            Some(Self::Exclusive {
                direction,
                hold: Hold::VirtualDevice,
            })
        } else if is(AudioError::DeviceInExclusiveUse) {
            Some(Self::Exclusive {
                direction,
                hold: Hold::Device,
            })
        } else if is(AudioError::SteppedAsideForAnotherProgram) {
            Some(Self::Aside(Aside::AnotherProgram))
        } else if is(AudioError::SteppedAsideForProcessor) {
            Some(Self::Aside(Aside::Processor))
        } else if is(AudioError::SteppedAsideForAnotherSession) {
            Some(Self::Aside(Aside::AnotherSession))
        } else {
            None
        }
    }

    /// The notice: its text, translated, with the devices' names where the engine gave them
    /// (N1–N3, N9; the driver design rev 2 §4.9, the owner's decision of 2026-12-06), and its
    /// button. Without a name, the wording without one.
    #[must_use]
    pub fn notice(self, names: Option<&TroubleNames>) -> (String, Option<NoticeLink>) {
        let device = names.and_then(|names| names.device.as_deref());
        // Each key spelled out at its call, so that the translations' scan reads it.
        match self {
            Self::Exclusive {
                direction: DeviceDirection::Output,
                hold: Hold::VirtualDevice,
            } => {
                let given_back_to = names.and_then(|names| names.given_back_to.as_deref());
                let text = match (device, given_back_to) {
                    (Some(device), Some(real)) => tr_args(N1_NAMED, &[device, real]),
                    _ => tr(N1),
                };
                (text, Some(NoticeLink::TryAgain))
            }
            Self::Exclusive {
                direction: DeviceDirection::Output,
                hold: Hold::Device,
            } => (
                device.map_or_else(|| tr(N2), |device| tr_args(N2_NAMED, &[device])),
                Some(NoticeLink::TryAgain),
            ),
            Self::Exclusive {
                direction: DeviceDirection::Input,
                ..
            } => (
                device.map_or_else(|| tr(N3), |device| tr_args(N3_NAMED, &[device])),
                Some(NoticeLink::TryAgain),
            ),
            Self::Aside(Aside::AnotherProgram) => (tr(N8), Some(NoticeLink::TryAgain)),
            Self::Aside(Aside::Processor) => {
                let program = names.and_then(|names| names.program.as_deref());
                let text = match (program, device) {
                    (Some(program), Some(device)) => tr_args(N8_PROCESSOR, &[program, device]),
                    _ => tr(N8),
                };
                (text, Some(NoticeLink::ProcessAgain))
            }
            // Nothing to try: it frees when that user signs out or switches away.
            Self::Aside(Aside::AnotherSession) => (
                device.map_or_else(|| tr(N9), |device| tr_args(N9_NAMED, &[device])),
                None,
            ),
        }
    }
}

/// The devices a lane trouble's notice names ([`AudioToUi::TroubleDevices`]), kept with the
/// trouble while it stands.
///
/// [`AudioToUi::TroubleDevices`]: crossfx_core::messages::AudioToUi::TroubleDevices
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TroubleNames {
    /// The device held, or the one another session's CrossFX uses.
    pub device: Option<String>,
    /// N1's real device, which the sound went back to.
    pub given_back_to: Option<String>,
    /// The program N8 of a processor stands aside for.
    pub program: Option<String>,
}

/// What a lane trouble's notice says, and its button.
fn trouble_words(trouble: LaneTrouble, names: Option<TroubleNames>) -> (Words, Option<NoticeLink>) {
    let (_, link) = trouble.notice(names.as_ref());
    (Words::new(move || trouble.notice(names.as_ref()).0), link)
}

/// A program notice N10 names, unanswered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Processor {
    /// Its executable.
    name: String,
    /// The FxSound device whose sound it may be processing.
    device: String,
}

impl Processor {
    fn words(&self) -> Words {
        let Self { name, device } = self.clone();
        Words::new(move || modes::n10(&name, &device))
    }
}

/// What a kept notice records once it has been in sight (pb3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OnShown {
    /// R11's mark (`Settings::fxvad_restart_seen`): the exit-30 notice of that install was seen.
    RestartSeen(String),
    /// A9's record (`Settings::audio_mode_notice = "shown"`).
    UpgradeShown,
    /// The driver offer reached the window (`Settings::driver_offer_done = true`): a hidden start
    /// that exits before the window ever shows it leaves the offer pending for the next run.
    DriverOffer,
    /// The notice of the virtual cable's new names (`Settings::cable_names_told = true`).
    CableNamed,
}

/// A notice raised while the window was out of sight, for the first time it is in sight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Kept {
    pub(super) words: Words,
    pub(super) link: Option<NoticeLink>,
    pub(super) on_shown: Option<OnShown>,
    /// The stream was told when it was raised.
    pub(super) told: bool,
}

/// N11's line in the guard's log, for the instance `pid`, written whole in one write
/// ([`crate::guard::append_line`]): the tests' headless applications share one log and append to
/// it from parallel threads, the guard from its own process.
#[cfg(any(windows, test))]
pub(super) fn log_n11(log: &mut impl std::io::Write, pid: u32) -> std::io::Result<()> {
    crate::guard::append_line(
        log,
        &format!("crossfx {pid} --after-crash: notice N11: {N11}"),
    )
}

/// R11's judgement in this run (pb4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum R11 {
    /// No working FxSound driver yet after the restart of the install `mark`, since `since`: the
    /// notice waits [`R11_GRACE`] for one still arriving.
    Waiting { mark: String, since: Instant },
    /// The exit-30 notice of `mark` was raised (kept for the window, or shown): not judged again
    /// in this run, and later losses are ordinary ones.
    Raised { mark: String },
}

/// What the driver's surface keeps between the engine's messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct DriverSurface {
    /// Per lane (output, input), what holds it in exclusive mode, until it processes again.
    pub(super) exclusive: [Option<Hold>; 2],
    /// Why the output lane stands aside, until it processes again.
    pub(super) aside: Option<Aside>,
    /// Per lane, the devices the engine named for the next trouble ([`TroubleNames`]), until
    /// that trouble is heard.
    pub(super) heard_names: [Option<TroubleNames>; 2],
    /// Per lane, the devices [`Self::exclusive`]'s notice names.
    pub(super) exclusive_names: [Option<TroubleNames>; 2],
    /// The devices [`Self::aside`]'s notice names.
    pub(super) aside_names: Option<TroubleNames>,
    /// The programs notice N10 named, the newest last, each until it is answered or has gone: what
    /// "Step aside" stands aside for.
    pub(super) processors: Vec<Processor>,
    /// The programs N10's desktop notification went out for in this run, by name: once each.
    pub(super) processors_toasted: Vec<String>,
    /// Notices raised while the window was out of sight, oldest first (N11, R11's N4, A9).
    pub(super) for_the_window: VecDeque<Kept>,
    /// The standing notice (N1–N3, N8, N10) the user dismissed: not brought back until the window
    /// is next shown, or a new trouble is heard.
    pub(super) standing_dismissed: bool,
    /// The standing notice last told to the stream, so that bringing it back is not a new event.
    pub(super) standing_said: Option<Words>,
    /// R11's judgement in this run.
    pub(super) r11: Option<R11>,
    /// N11's toast went out in this run: N6's never replaces it (pb16).
    pub(super) crash_toasted: bool,
    /// The tray's trouble line as the tray last drew it (pb7).
    pub(super) tray_trouble_drawn: Option<String>,
    /// Where N11's line in the guard's log goes instead of `Settings::local_dir()`: the tests'
    /// own folder ([`App::headless_for_tests`]), so that a test never writes the user's profile;
    /// `None` in a real run.
    #[cfg(windows)]
    pub(super) local_dir_for_tests: Option<std::path::PathBuf>,
}

/// The index of `direction` in [`DriverSurface::exclusive`].
const fn slot(direction: DeviceDirection) -> usize {
    match direction {
        DeviceDirection::Output => 0,
        DeviceDirection::Input => 1,
    }
}

/// Whether some FxSound driver works on `resolution`'s facts — CrossFX's or another program's, free
/// or held by another session's CrossFX: what tells R11's loss from a driver that started.
fn a_driver_works(resolution: &Resolution) -> bool {
    let works = |state: Option<DriverState>| {
        matches!(
            state,
            Some(DriverState::Working | DriverState::HeldElsewhere)
        )
    };
    works(resolution.facts.crossfx_driver.devnode) || works(resolution.facts.other_driver)
}

/// The decision [`loss_notice`] makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LossDecision {
    /// The notice to raise now, if any.
    pub notice: Option<DriverNotice>,
    /// R11's mark to keep (`Settings::fxvad_restart_seen`) now: an FxSound driver works after the
    /// restart of the install that wrote it, which is then never judged again.
    pub seen: Option<String>,
    /// R11's mark of an install whose restart finds no working FxSound driver on this resolution:
    /// the exit-30 notice once `R11_GRACE` has passed with none (pb4), its mark written once
    /// the notice has been in sight (pb3).
    pub not_started: Option<String>,
}

/// The driver's loss notice for the engine's new resolution `now` after `before` (the driver
/// design §4.2, §4.9; T-U28's 1.1.0 rows). `seen` is R11's mark from the settings, or of a notice
/// already raised in this run.
///
/// - **R11's loss first:** the driver CrossFX's setup installed with "restart pending", Windows
///   booted since, and that install's restart not judged yet (`seen`): with an FxSound driver
///   working the mark is written and nothing is said (a later loss is an ordinary one); with none
///   — the devnode with a problem code, disabled, without an endpoint, or absent — the mark is
///   handed back as `not_started`, for N4's exit-30 variant once no driver has worked for
///   `R11_GRACE`, and never N5.
/// - **An ordinary loss** is a driver entry that was effective in `before` and now cannot run: N9
///   where another session's CrossFX has it, N5 for a devnode that is there but disabled, broken
///   or without a device (entry 4's own variant), else N4 — "is gone" where CrossFX's record had
///   it (`removed`). A move off a driver entry that can still run is the user's choice and says
///   nothing. The first resolution of a run has no `before`: nothing was lost in this run.
#[must_use]
pub fn loss_notice(
    before: Option<&Resolution>,
    now: &Resolution,
    seen: Option<&str>,
) -> LossDecision {
    if let Some(time) = now.facts.crossfx_driver.restarted_after {
        let mark = crossfx_core::fxvad::filetime_to_iso(time);
        if seen != Some(mark.as_str()) {
            return if a_driver_works(now) {
                LossDecision {
                    notice: None,
                    seen: Some(mark),
                    not_started: None,
                }
            } else {
                LossDecision {
                    notice: None,
                    seen: None,
                    not_started: Some(mark),
                }
            };
        }
    }
    let notice = before
        .and_then(|before| before.effective)
        .filter(|lost| lost.is_driver() && now.effective != Some(*lost))
        .and_then(|lost| Some((lost, now.status(lost).reason?)))
        .map(|(lost, reason)| match reason {
            Reason::OtherSession => DriverNotice::OtherSession,
            Reason::DisabledDevice
            | Reason::DisabledEndpoint
            | Reason::ProblemCode(_)
            | Reason::NoEndpoint
                if lost == Entry::FxsoundOther =>
            {
                DriverNotice::OtherBroken
            }
            Reason::DisabledDevice
            | Reason::DisabledEndpoint
            | Reason::ProblemCode(_)
            | Reason::NoEndpoint => DriverNotice::Broken(reason),
            Reason::Removed => DriverNotice::Gone,
            _ => DriverNotice::NotInstalled,
        });
    LossDecision {
        notice,
        seen: None,
        not_started: None,
    }
}

impl App {
    /// Whether the window is in sight: shown, and not minimised. A notice raised out of sight
    /// lives its four seconds unseen.
    pub(super) const fn in_sight(&self) -> bool {
        self.window_shown && !self.window_minimised
    }

    /// An engine error the driver design gives a notice of its own (N1–N3, N8, N9): raised with
    /// its button and kept until the lane processes again. `false` for every other error.
    pub(super) fn lane_trouble_heard(
        &mut self,
        direction: Option<DeviceDirection>,
        message: &str,
    ) -> bool {
        let Some(trouble) = LaneTrouble::of(direction, message) else {
            return false;
        };
        let names =
            self.driver.heard_names[slot(direction.unwrap_or(DeviceDirection::Output))].take();
        match trouble {
            LaneTrouble::Exclusive { direction, hold } => {
                self.driver.exclusive[slot(direction)] = Some(hold);
                self.driver.exclusive_names[slot(direction)].clone_from(&names);
            }
            LaneTrouble::Aside(aside) => {
                self.driver.aside = Some(aside);
                self.driver.aside_names.clone_from(&names);
            }
        }
        let (words, link) = trouble_words(trouble, names);
        // A new trouble stands again, whatever was dismissed before.
        self.driver.standing_dismissed = false;
        self.driver.standing_said = Some(words.clone());
        // "Try again" is the user's to click; N9 asks nothing of them.
        if link.is_some() {
            self.alert(
                &words,
                Cause::Stopped(direction.unwrap_or(DeviceDirection::Output)),
            );
        }
        self.raise_notice(words);
        self.state.notice_link = link;
        self.tray_stale = true;
        self.note_audio_mode();
        true
    }

    /// The devices the engine names for `direction`'s next trouble ([`TroubleNames`]): kept until
    /// that error is heard ([`Self::lane_trouble_heard`]).
    pub(super) fn trouble_devices(
        &mut self,
        direction: DeviceDirection,
        device: Option<String>,
        given_back_to: Option<String>,
        program: Option<String>,
    ) {
        self.driver.heard_names[slot(direction)] = Some(TroubleNames {
            device,
            given_back_to,
            program,
        });
    }

    /// `direction`'s lane processes again: whatever held it, or made it stand aside, is over.
    pub(super) fn lane_processes(&mut self, direction: DeviceDirection) {
        let held = self.driver.exclusive[slot(direction)].take().is_some();
        self.driver.exclusive_names[slot(direction)] = None;
        let aside = direction == DeviceDirection::Output && self.driver.aside.take().is_some();
        if direction == DeviceDirection::Output {
            self.driver.aside_names = None;
        }
        if held || aside {
            self.tray_stale = true;
            self.take_down_the_stale_standing_notice();
        }
    }

    /// The power went off (pb7): the lanes stop by the user's own hand, so whatever held them is
    /// no longer what stops them, and a stale latch would keep the tray and `--status` saying so
    /// after the game or the other session has gone. Power on makes the lanes try again, and a
    /// device still held is reported afresh.
    pub(super) fn driver_power_off(&mut self) {
        let latched =
            self.driver.exclusive.iter().any(Option::is_some) || self.driver.aside.is_some();
        self.driver.exclusive = [None, None];
        self.driver.aside = None;
        self.driver.exclusive_names = [None, None];
        self.driver.aside_names = None;
        self.driver.heard_names = [None, None];
        if latched {
            self.tray_stale = true;
            self.take_down_the_stale_standing_notice();
        }
    }

    /// A standing notice that is up while nothing stands any more goes down with its button.
    fn take_down_the_stale_standing_notice(&mut self) {
        let Some(said) = self.driver.standing_said.clone() else {
            return;
        };
        if self.standing_notice().map(|(words, _)| words).as_ref() != Some(&said) {
            self.driver.standing_said = None;
            if self.is_up(&said) {
                self.state.dismiss_notification();
            }
        }
    }

    /// "Try again" (N1–N3, N8): every latched lane makes one attempt, and the fight guard's
    /// stand-aside ends (§4.6, §4.7).
    pub(super) fn try_the_device_again(&mut self) {
        self.state.dismiss_notification();
        // The attempt is the answer: the notice stands again only if the engine says so anew.
        self.driver.standing_dismissed = true;
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::Restart);
        }
    }

    /// "Process in CrossFX again" (N8 of a processor, 1.1.5): the engine ends the stand-aside and
    /// does not ask about that program while it runs.
    pub(super) fn process_in_crossfx_again(&mut self) {
        self.state.dismiss_notification();
        // The answer is the lane processing again, which takes the notice down for good.
        self.driver.standing_dismissed = true;
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::ProcessAgain);
        }
    }

    /// The user took the notice up down (✕ or a click on it). A standing notice (pb2, pb8) then
    /// stays down: N10 is answered "no" (its program is not stood aside for; the engine asks once
    /// more at most in this run, after the program had gone), and a latched lane's notice stays
    /// down until the window is next shown or a new trouble is heard — the tray and the selector
    /// still say what stops the lane.
    pub(super) fn dismiss_notice(&mut self) {
        let up = self.state.notification.clone();
        self.state.dismiss_notification();
        let Some(up) = up else {
            return;
        };
        if self.silent_notice_dismissed(&up) {
            return;
        }
        let asked = self.driver.processors.iter();
        if let Some(at) = asked
            .enumerate()
            .find_map(|(at, processor)| (processor.words().text() == up).then_some(at))
        {
            self.driver.processors.remove(at);
        } else if self
            .standing_notice()
            .is_some_and(|(words, _)| words.text() == up)
        {
            self.driver.standing_dismissed = true;
        }
    }

    /// The notice that stands while the window is in sight (pb2, pb8): a latched lane's (N1–N3,
    /// N8, with "Try again"), else N10 until answered.
    fn standing_notice(&self) -> Option<(Words, Option<NoticeLink>)> {
        let output = self.driver.exclusive[slot(DeviceDirection::Output)].map(|hold| {
            LaneTrouble::Exclusive {
                direction: DeviceDirection::Output,
                hold,
            }
        });
        let aside = self
            .driver
            .aside
            .filter(|aside| *aside != Aside::AnotherSession)
            .map(LaneTrouble::Aside);
        let input = self.driver.exclusive[slot(DeviceDirection::Input)].map(|hold| {
            LaneTrouble::Exclusive {
                direction: DeviceDirection::Input,
                hold,
            }
        });
        let names = |trouble: &LaneTrouble| match trouble {
            LaneTrouble::Exclusive { direction, .. } => {
                self.driver.exclusive_names[slot(*direction)].as_ref()
            }
            LaneTrouble::Aside(_) => self.driver.aside_names.as_ref(),
        };
        output
            .or(aside)
            .or(input)
            .map(|trouble| trouble_words(trouble, names(&trouble).cloned()))
            .or_else(|| {
                let processor = self.driver.processors.last()?;
                Some((
                    processor.words(),
                    Some(NoticeLink::StepAside(processor.name.clone())),
                ))
            })
    }

    /// Whether a notice of the driver's or a silent device's stands, or waits for the window.
    pub(super) fn driver_notice_stands(&self) -> bool {
        !self.driver.for_the_window.is_empty()
            || self.silence_stands()
            || (!self.driver.standing_dismissed && self.standing_notice().is_some())
    }

    /// Keep the driver's notices up while the window is in sight and no other notice is: a kept
    /// one first (N11, R11's N4, A9), recording what it records; else a silent device's
    /// ([`super::device_notices`]), else the standing one (pb2, pb3, pb8). Every poll, and when the
    /// window comes into sight.
    pub(super) fn keep_driver_notices_up(&mut self) {
        if !self.in_sight() || self.state.notification.is_some() {
            return;
        }
        if let Some(kept) = self.driver.for_the_window.pop_front() {
            if kept.told {
                self.put_up(kept.words);
            } else {
                self.raise_notice(kept.words);
            }
            self.state.notice_link = kept.link;
            if let Some(on_shown) = kept.on_shown {
                self.record_shown(on_shown);
            }
            return;
        }
        if self.put_up_the_silent_notice() || self.driver.standing_dismissed {
            return;
        }
        if let Some((words, link)) = self.standing_notice() {
            if self.driver.standing_said.as_ref() == Some(&words) {
                // Brought back: the stream was told when it was first raised.
                self.put_up(words);
            } else {
                self.driver.standing_said = Some(words.clone());
                self.raise_notice(words);
            }
            self.state.notice_link = link;
        }
    }

    /// When the driver's notices next need the controller with nothing else to wake it: R11's
    /// wait ending, or now, while the window is in sight with a notice to bring up and none up.
    pub(super) fn driver_deadline(&self) -> Option<Instant> {
        let r11 = match &self.driver.r11 {
            Some(R11::Waiting { since, .. }) => Some(*since + R11_GRACE),
            _ => None,
        };
        let due_now =
            self.in_sight() && self.state.notification.is_none() && self.driver_notice_stands();
        r11.into_iter().chain(due_now.then(Instant::now)).min()
    }

    /// The driver's work of a poll at `now`: R11's wait judged, and the notices kept up.
    pub(super) fn tend_driver_notices(&mut self, now: Instant) {
        if let Some(R11::Waiting { mark, since }) = &self.driver.r11
            && now.saturating_duration_since(*since) >= R11_GRACE
        {
            let mark = mark.clone();
            self.restart_not_started(mark);
        }
        self.keep_driver_notices_up();
    }

    /// R11's loss, after its wait (pb4): N4's exit-30 variant as a toast — the start is hidden —
    /// and in the window the first time it is in sight, when its mark is written (pb3).
    fn restart_not_started(&mut self, mark: String) {
        self.driver.r11 = Some(R11::Raised { mark: mark.clone() });
        let edition = self
            .audio_mode
            .as_ref()
            .map(|resolution| resolution.facts.crossfx_driver.edition)
            .unwrap_or_default();
        let link = self
            .audio_mode
            .as_ref()
            .filter(|resolution| !resolution.facts.crossfx_driver.arm64)
            .map(|_| self.driver_install_link(edition));
        let local_install = link == Some(NoticeLink::InstallDriver);
        let words = Words::new(move || {
            DriverNotice::NotStartedAfterRestart.text_with(edition, local_install)
        });
        log::info!("the FxSound driver did not start after the restart: notice N4 (exit 30)");
        self.notify(Message::alert(words.text()));
        self.raise_for_the_window(words, link, Some(OnShown::RestartSeen(mark)));
        self.tray_stale = true;
    }

    /// The engine's question about a probable other processor of the FxSound device `device`
    /// (N10): the notice with "Step aside", nothing done on the question alone. It stands until it
    /// is answered or the program has gone; the engine decides how often it is asked. While the
    /// window is out of sight it goes to the desktop too, once per program in a run — never in a
    /// run whose N11 toast went out first, which it would replace (pb16) —, and a click on it opens
    /// the window, where the question stands (the owner's answer of 2026-12-16).
    pub(super) fn probable_processor(&mut self, name: String, device: String) {
        log::info!("{name} may also process the sound of {device}: notice N10");
        // Never in a run whose N11 toast went out: the toast has one slot, and N11's is the one a
        // crash depends on (pb16, as N6's). The question stands in the window all the same.
        if !self.in_sight()
            && !self.driver.crash_toasted
            && !self
                .driver
                .processors_toasted
                .iter()
                .any(|toasted| toasted.eq_ignore_ascii_case(&name))
        {
            self.driver.processors_toasted.push(name.clone());
            // Not through `App::notify`, which keeps quiet while a preset is being adopted.
            let _ = self
                .notifier
                .notify(Message::alert(modes::n10_toast(&name)).opening_the_window());
        }
        self.driver
            .processors
            .retain(|processor| !processor.name.eq_ignore_ascii_case(&name));
        let processor = Processor { name, device };
        let (words, link) = (
            processor.words(),
            NoticeLink::StepAside(processor.name.clone()),
        );
        self.driver.processors.push(processor);
        self.driver.standing_dismissed = false;
        if self.in_sight() {
            self.driver.standing_said = Some(words.clone());
            self.raise_notice(words);
            self.state.notice_link = Some(link);
        }
    }

    /// The program `name` ended, or no longer plays to both devices: its notice goes by itself, and
    /// one that was not shown yet is forgotten.
    pub(super) fn processor_gone(&mut self, name: &str) {
        let Some(at) = self
            .driver
            .processors
            .iter()
            .position(|processor| processor.name.eq_ignore_ascii_case(name))
        else {
            return;
        };
        log::info!("{name} no longer plays to both devices: notice N10 goes");
        let words = self.driver.processors.remove(at).words();
        if self.driver.standing_said.as_ref() == Some(&words) {
            // Named again, it is news again.
            self.driver.standing_said = None;
        }
        if self.is_up(&words) {
            self.state.dismiss_notification();
        }
    }

    /// "Step aside for `<name>`" (N10): the engine stands aside for `name`, the program of the notice
    /// the button sat on (its payload), for as long as it runs, and the next starts know it from
    /// the settings — to ask about it at once, never to stand aside by themselves. Only while that
    /// notice is unanswered: a button of a notice answered already does nothing.
    pub(super) fn step_aside_for_the_processor(&mut self, name: String) {
        self.state.dismiss_notification();
        let before = self.driver.processors.len();
        self.driver
            .processors
            .retain(|processor| !processor.name.eq_ignore_ascii_case(&name));
        if self.driver.processors.len() == before {
            return;
        }
        if !self
            .settings
            .known_processors
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&name))
        {
            self.settings.known_processors.push(name.clone());
            self.persist_settings();
        }
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::StepAsideFor(name));
        }
    }

    /// The engine's stand-aside for the program `name` ended by itself (`why`), and CrossFX
    /// processes the sound of `device` again: said in the window — now, or the first time it is in
    /// sight. The lane processing again takes N8 down.
    pub(super) fn step_aside_ended(&mut self, name: String, device: String, why: AsideEnd) {
        log::info!("the stand-aside for {name} ended ({why:?}): CrossFX processes again");
        let words = match why {
            AsideEnd::Closed => Words::new(move || tr_args(PROCESSOR_CLOSED, &[&name])),
            AsideEnd::NotProcessing => {
                Words::new(move || tr_args(PROCESSOR_IDLE, &[&name, &device]))
            }
        };
        self.raise_for_the_window(words, None, None);
    }

    /// The engine's warning that the original FxSound runs (N6): its sentence and the hint about
    /// the original's start with Windows as one text (pb1), and a toast the first time ever —
    /// never in a run whose N11 toast went out first, which it would replace (pb16).
    pub(super) fn original_fxsound_notice(&mut self) {
        let words = Words::new(|| modes::n6(&tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING)));
        if !self.settings.original_fxsound_toasted && !self.driver.crash_toasted {
            self.settings.original_fxsound_toasted = true;
            self.persist_settings();
            self.notify(Message::alert(words.text()));
        }
        self.raise_notice(words);
        self.tray_stale = true;
    }

    /// The engine's notice A1 in APO mode: the original FxSound is running and already processes
    /// the sound, so CrossFX paused its effect (no virtual device, no double processing). The
    /// text is shown as it stands — never wrapped in N6's lane hint — and the waiting status and
    /// the speed modes' original-running flag were set when the message arrived.
    pub(super) fn original_fxsound_notice_apo(&mut self) {
        let words = Words::new(|| tr(APO_ORIGINAL_FXSOUND_RUNNING));
        self.raise_notice(words);
        self.tray_stale = true;
    }

    /// The driver's loss notice for the resolution just taken, after `before` (N4, N5, N9;
    /// [`loss_notice`]), with R11's judgement kept. Whether one was raised.
    pub(super) fn driver_loss(&mut self, before: Option<&Resolution>) -> bool {
        let Some(now) = self.audio_mode.as_ref() else {
            return false;
        };
        // A raised R11 notice not judged again — unless it is still kept, unseen, for the window:
        // a driver that works after all then takes it back (pb4).
        let raised = match &self.driver.r11 {
            Some(R11::Raised { mark })
                if !self.driver.for_the_window.iter().any(|kept| {
                    matches!(&kept.on_shown, Some(OnShown::RestartSeen(kept)) if kept == mark)
                }) =>
            {
                Some(mark.clone())
            }
            _ => None,
        };
        let seen = raised
            .as_deref()
            .or(self.settings.fxvad_restart_seen.as_deref());
        let decision = loss_notice(before, now, seen);
        let edition = now.facts.crossfx_driver.edition;
        let link = (!now.facts.crossfx_driver.arm64).then(|| self.driver_install_link(edition));
        if let Some(mark) = decision.seen {
            // A driver works after the restart: the wait ends, and a notice not yet in sight
            // would say something no longer true (pb4).
            self.driver.r11 = None;
            self.driver.for_the_window.retain(
                |kept| !matches!(&kept.on_shown, Some(OnShown::RestartSeen(kept)) if *kept == mark),
            );
            self.settings.fxvad_restart_seen = Some(mark);
            self.persist_settings();
        }
        if let Some(mark) = decision.not_started {
            // Waiting already, or raised and kept, for this install: the wait is not started again.
            let judged = matches!(
                &self.driver.r11,
                Some(R11::Waiting { mark: m, .. } | R11::Raised { mark: m }) if *m == mark
            );
            if !judged {
                self.driver.r11 = Some(R11::Waiting {
                    mark,
                    since: Instant::now(),
                });
            }
        }
        let Some(notice) = decision.notice else {
            return false;
        };
        log::info!("the FxSound driver is lost for this lane: {notice:?}");
        let offers_the_setup = notice.offers_the_setup();
        let local_install = self.local_driver_install_available();
        let words = Words::new(move || notice.text_with(edition, local_install));
        if notice != DriverNotice::OtherSession {
            self.alert(&words, Cause::NoMode);
        }
        self.raise_notice(words);
        if offers_the_setup {
            self.state.notice_link = link;
        }
        self.tray_stale = true;
        true
    }

    /// This instance is the one the crash guard started after a crash (`--after-crash`, D30): N11
    /// as a toast now, in the window the first time it is in sight (the start is hidden), and a
    /// line in the guard's log, beside the guard's own decision (T-C15, T-M8a).
    pub fn restarted_after_a_crash(&mut self) {
        let words = Words::new(|| tr(N11));
        log::info!("notice N11: {}", N11);
        #[cfg(windows)]
        if let Some(dir) = self
            .driver
            .local_dir_for_tests
            .clone()
            .or_else(crossfx_core::Settings::local_dir)
            && let Ok(mut log) = crate::guard::open_log(&dir)
        {
            let _ = log_n11(&mut log, std::process::id());
        }
        self.driver.crash_toasted = true;
        self.notify(Message::alert(words.text()));
        self.raise_for_the_window(words, None, None);
    }

    /// Raise `words` with `link` now if the window is in sight, else the first time it is: a
    /// notice lives four seconds, and one raised in the tray alone, or behind a minimised window,
    /// would be gone unseen. `on_shown` is recorded once it has been in sight (pb3).
    pub(super) fn raise_for_the_window(
        &mut self,
        words: Words,
        link: Option<NoticeLink>,
        on_shown: Option<OnShown>,
    ) {
        if self.in_sight() {
            self.raise_notice(words);
            self.state.notice_link = link;
            if let Some(on_shown) = on_shown {
                self.record_shown(on_shown);
            }
        } else {
            self.driver.for_the_window.push_back(Kept {
                words,
                link,
                on_shown,
                told: false,
            });
        }
    }

    /// Keep `words` for the first time the window is in sight, the stream being told now
    /// ([`super::alerts`]).
    pub(super) fn keep_for_the_window_told(&mut self, words: Words) {
        self.events.push(AppEvent::Notice {
            message: words.text(),
        });
        if !self
            .driver
            .for_the_window
            .iter()
            .any(|kept| kept.words == words)
        {
            self.driver.for_the_window.push_back(Kept {
                words,
                link: None,
                on_shown: None,
                told: true,
            });
        }
    }

    /// Whether another program holds `direction`'s lane (N1–N3) or processes its device (N8).
    pub(super) fn lane_is_stopped(&self, direction: DeviceDirection) -> bool {
        self.driver.exclusive[slot(direction)].is_some()
            || (direction == DeviceDirection::Output
                && matches!(
                    self.driver.aside,
                    Some(Aside::AnotherProgram | Aside::Processor)
                ))
    }

    /// The program the output lane stands aside for at the user's word, if it does (N8 of a
    /// processor): the selector's status line and the tray's tooltip name it.
    #[must_use]
    pub fn stands_aside_for(&self) -> Option<&str> {
        (self.driver.aside == Some(Aside::Processor))
            .then(|| self.driver.aside_names.as_ref()?.program.as_deref())
            .flatten()
    }

    /// What a kept notice records once it has been in sight.
    fn record_shown(&mut self, on_shown: OnShown) {
        match on_shown {
            OnShown::RestartSeen(mark) => self.settings.fxvad_restart_seen = Some(mark),
            OnShown::UpgradeShown => self.settings.audio_mode_notice = Some(UpgradeNotice::Shown),
            OnShown::DriverOffer => self.settings.driver_offer_done = true,
            OnShown::CableNamed => self.settings.cable_names_told = true,
        }
        self.persist_settings();
    }

    /// The window came into sight: a notice dismissed while it stood comes back, and a kept one
    /// comes up now.
    pub(super) fn driver_window_in_sight(&mut self) {
        self.driver.standing_dismissed = false;
        // Which puts up what stands.
        self.tell_of_a_silence();
    }

    /// What `--status` says of exclusive use: per lane, what holds it.
    #[must_use]
    pub fn exclusive_hold(&self) -> [Option<Hold>; 2] {
        self.driver.exclusive
    }

    /// Whether the original FxSound runs, so that the lanes stand aside for it (the driver design
    /// §4.7, K8): the output lane's own warning, until it processes again. `--status`'s
    /// `original_fxsound_running`. `false` while the power is off (pb7): nothing stands aside
    /// then, and nothing would ever clear a detection made before.
    #[must_use]
    pub const fn original_fxsound_running(&self) -> bool {
        self.state.power && self.browser.original_running()
    }

    /// Why the output lane stands aside for somebody else's processing, if it does.
    #[must_use]
    pub const fn stands_aside(&self) -> Option<Aside> {
        self.driver.aside
    }

    /// The tooltip's line under "CrossFX is on.": the lane stopped for exclusive use, standing aside
    /// for another user's CrossFX or for a program the user chose, or waiting for the original
    /// FxSound — the selector's own status words (the selector design §7.2) — or `None`, as always
    /// while the power is off, when the tooltip says "CrossFX is off." alone (pb7).
    #[must_use]
    pub fn tray_trouble(&self) -> Option<String> {
        if !self.state.power {
            None
        } else if self.driver.exclusive.iter().any(Option::is_some) {
            Some(tr(STOPPED_EXCLUSIVE))
        } else if self.driver.aside == Some(Aside::AnotherSession) {
            Some(tr(STOPPED_OTHER_SESSION))
        } else if let Some(program) = self.stands_aside_for() {
            Some(tr_args(STOPPED_PROCESSOR, &[program]))
        } else if self.browser.original_running() {
            Some(tr(WAITING_FOR_THE_ORIGINAL))
        } else {
            None
        }
    }

    /// Whether the tray's trouble line changed since the tray last drew it (pb7): the original
    /// quitting, a latch cleared, the power — whatever changed it, no event has to name it.
    pub(super) fn tray_trouble_changed(&mut self) -> bool {
        let now = self.tray_trouble();
        if now == self.driver.tray_trouble_drawn {
            return false;
        }
        self.driver.tray_trouble_drawn = now;
        true
    }
}

#[cfg(test)]
mod tests;
