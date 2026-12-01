//! The FxSound driver's app surface (item 3.4; the driver design §4.6–§4.10, W7): the notices the
//! driver design owns — N1–N6 and N8–N11 —, what of them persists past the window's four-second
//! notice (the status keys `exclusive_hold`, `original_fxsound_running`, `fxsound_driver` and
//! `edition`, and the tray's tooltip), and the restart after a crash.
//!
//! - **N1–N3** (another application's exclusive use, §4.6) and **N8**, **N9** (§4.7, another
//!   program or another session's CrossFX has the FxSound device) come from the engine's errors,
//!   matched by their English text as every engine error is; each is kept per lane until that lane
//!   processes again, and N1–N3 and N8 offer "Try again" (`UiToAudio::Restart`, which clears the
//!   latch and the fight guard's stand-aside). They **stand** while latched (§4.9, "persistent:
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
//! - **N10** is the engine's hint of a probable other processor, with "Step aside", which sends
//!   `UiToAudio::StepAsideFor` and keeps the name in the settings (`known_processors`). It stands
//!   like N1–N3 until answered: "Step aside", or dismissed (pb8).
//! - **N11** is the restarted instance's (`--after-crash`): a toast, and in the window the first
//!   time it is in sight, since the restart is hidden; and a line in the guard's log for T-C15.
//!
//! A notice that must be read once — N11, R11's N4 and A9 (`super::modes`) — is **kept** while the
//! window is out of sight (hidden in the tray, or minimised) and raised the first time it is in
//! sight; what it records (R11's mark, A9's `shown`) is written only then (pb3, pb8). One that is
//! never seen in a run records nothing, and is decided again at the next start.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::{DriverState, Entry, Reason, Resolution, UpgradeNotice};
use crossfx_core::i18n::tr;
use crossfx_core::messages::UiToAudio;
use crossfx_ui::modes::{
    self, DriverNotice, N1, N2, N3, N8, N9, N11, STOPPED_EXCLUSIVE, STOPPED_OTHER_SESSION,
    WAITING_FOR_THE_ORIGINAL,
};
use crossfx_ui::state::NoticeLink;

use super::App;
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
    /// Another program processes the FxSound device's sound (N8).
    AnotherProgram,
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
        } else if is(AudioError::SteppedAsideForAnotherSession) {
            Some(Self::Aside(Aside::AnotherSession))
        } else {
            None
        }
    }

    /// The notice: its text, translated, and its button.
    #[must_use]
    pub fn notice(self) -> (String, Option<NoticeLink>) {
        match self {
            Self::Exclusive {
                direction: DeviceDirection::Output,
                hold: Hold::VirtualDevice,
            } => (tr(N1), Some(NoticeLink::TryAgain)),
            Self::Exclusive {
                direction: DeviceDirection::Output,
                hold: Hold::Device,
            } => (tr(N2), Some(NoticeLink::TryAgain)),
            Self::Exclusive {
                direction: DeviceDirection::Input,
                ..
            } => (tr(N3), Some(NoticeLink::TryAgain)),
            Self::Aside(Aside::AnotherProgram) => (tr(N8), Some(NoticeLink::TryAgain)),
            // Nothing to try: it frees when that user signs out or switches away.
            Self::Aside(Aside::AnotherSession) => (tr(N9), None),
        }
    }
}

/// What a kept notice records once it has been in sight (pb3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OnShown {
    /// R11's mark (`Settings::fxvad_restart_seen`): the exit-30 notice of that install was seen.
    RestartSeen(String),
    /// A9's record (`Settings::audio_mode_notice = "shown"`).
    UpgradeShown,
}

/// A notice raised while the window was out of sight, for the first time it is in sight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Kept {
    pub(super) text: String,
    pub(super) link: Option<NoticeLink>,
    pub(super) on_shown: Option<OnShown>,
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
    /// The program notice N10 last named and the notice's text, until it is answered: what
    /// "Step aside" stands aside for.
    pub(super) processor: Option<(String, String)>,
    /// Notices raised while the window was out of sight, oldest first (N11, R11's N4, A9).
    pub(super) for_the_window: VecDeque<Kept>,
    /// The standing notice (N1–N3, N8, N10) the user dismissed: not brought back until the window
    /// is next shown, or a new trouble is heard.
    pub(super) standing_dismissed: bool,
    /// The standing notice last told to the stream, so that bringing it back is not a new event.
    pub(super) standing_said: Option<String>,
    /// R11's judgement in this run.
    pub(super) r11: Option<R11>,
    /// N11's toast went out in this run: N6's never replaces it (pb16).
    pub(super) crash_toasted: bool,
    /// The tray's trouble line as the tray last drew it (pb7).
    pub(super) tray_trouble_drawn: Option<String>,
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
    /// the exit-30 notice once [`R11_GRACE`] has passed with none (pb4), its mark written once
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
///   [`R11_GRACE`], and never N5.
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
        match trouble {
            LaneTrouble::Exclusive { direction, hold } => {
                self.driver.exclusive[slot(direction)] = Some(hold);
            }
            LaneTrouble::Aside(aside) => self.driver.aside = Some(aside),
        }
        let (text, link) = trouble.notice();
        // A new trouble stands again, whatever was dismissed before.
        self.driver.standing_dismissed = false;
        self.driver.standing_said = Some(text.clone());
        self.raise_notice(text);
        self.state.notice_link = link;
        self.tray_stale = true;
        self.note_audio_mode();
        true
    }

    /// `direction`'s lane processes again: whatever held it, or made it stand aside, is over.
    pub(super) fn lane_processes(&mut self, direction: DeviceDirection) {
        let held = self.driver.exclusive[slot(direction)].take().is_some();
        let aside = direction == DeviceDirection::Output && self.driver.aside.take().is_some();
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
        if self.standing_notice().map(|(text, _)| text) != Some(said.clone()) {
            self.driver.standing_said = None;
            if self.state.notification.as_deref() == Some(said.as_str()) {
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

    /// The user took the notice up down (✕ or a click on it). A standing notice (pb2, pb8) then
    /// stays down: N10 is answered "no" (its program is not stood aside for, and the engine hints
    /// it only once a run), and a latched lane's notice stays down until the window is next shown
    /// or a new trouble is heard — the tray and the selector still say what stops the lane.
    pub(super) fn dismiss_notice(&mut self) {
        let up = self.state.notification.clone();
        self.state.dismiss_notification();
        let Some(up) = up else {
            return;
        };
        if self
            .driver
            .processor
            .as_ref()
            .is_some_and(|(_, text)| *text == up)
        {
            self.driver.processor = None;
        } else if self.standing_notice().is_some_and(|(text, _)| text == up) {
            self.driver.standing_dismissed = true;
        }
    }

    /// The notice that stands while the window is in sight (pb2, pb8): a latched lane's (N1–N3,
    /// N8, with "Try again"), else N10 until answered.
    fn standing_notice(&self) -> Option<(String, Option<NoticeLink>)> {
        let output = self.driver.exclusive[slot(DeviceDirection::Output)].map(|hold| {
            LaneTrouble::Exclusive {
                direction: DeviceDirection::Output,
                hold,
            }
        });
        let aside = (self.driver.aside == Some(Aside::AnotherProgram))
            .then_some(LaneTrouble::Aside(Aside::AnotherProgram));
        let input = self.driver.exclusive[slot(DeviceDirection::Input)].map(|hold| {
            LaneTrouble::Exclusive {
                direction: DeviceDirection::Input,
                hold,
            }
        });
        output
            .or(aside)
            .or(input)
            .map(LaneTrouble::notice)
            .or_else(|| {
                self.driver
                    .processor
                    .as_ref()
                    .map(|(_, text)| (text.clone(), Some(NoticeLink::StepAside)))
            })
    }

    /// Keep the driver's notices up while the window is in sight and no other notice is: a kept
    /// one first (N11, R11's N4, A9), recording what it records; else the standing one (pb2, pb3,
    /// pb8). Every poll, and when the window comes into sight.
    pub(super) fn keep_driver_notices_up(&mut self) {
        if !self.in_sight() || self.state.notification.is_some() {
            return;
        }
        if let Some(kept) = self.driver.for_the_window.pop_front() {
            self.raise_notice(kept.text);
            self.state.notice_link = kept.link;
            if let Some(on_shown) = kept.on_shown {
                self.record_shown(on_shown);
            }
            return;
        }
        if self.driver.standing_dismissed {
            return;
        }
        if let Some((text, link)) = self.standing_notice() {
            if self.driver.standing_said.as_deref() == Some(text.as_str()) {
                // Brought back: the stream was told when it was first raised.
                self.state.notify(text);
            } else {
                self.driver.standing_said = Some(text.clone());
                self.raise_notice(text);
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
        let due_now = self.in_sight()
            && self.state.notification.is_none()
            && (!self.driver.for_the_window.is_empty()
                || (!self.driver.standing_dismissed && self.standing_notice().is_some()));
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
            .map(|_| modes::e3_driver_link(edition));
        let text = DriverNotice::NotStartedAfterRestart.text(edition);
        log::info!("the FxSound driver did not start after the restart: notice N4 (exit 30)");
        self.notify(Message::alert(text.clone()));
        self.raise_for_the_window(text, link, Some(OnShown::RestartSeen(mark)));
        self.tray_stale = true;
    }

    /// The engine's hint of a probable other processor of the FxSound device `device` (N10):
    /// the notice with "Step aside", nothing done on the hint alone. It stands until answered.
    pub(super) fn probable_processor(&mut self, name: String, device: &str) {
        log::info!("{name} may also process the sound of {device}: notice N10");
        let text = modes::n10(&name, device);
        self.driver.processor = Some((name, text.clone()));
        self.driver.standing_dismissed = false;
        if self.in_sight() {
            self.driver.standing_said = Some(text.clone());
            self.raise_notice(text);
            self.state.notice_link = Some(NoticeLink::StepAside);
        }
    }

    /// "Step aside" (N10): the engine stands aside for the program now, and the next starts know
    /// it from the settings.
    pub(super) fn step_aside_for_the_processor(&mut self) {
        self.state.dismiss_notification();
        let Some((name, _)) = self.driver.processor.take() else {
            return;
        };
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

    /// The engine's warning that the original FxSound runs (N6): its sentence and the hint about
    /// the original's start with Windows as one text (pb1), and a toast the first time ever —
    /// never in a run whose N11 toast went out first, which it would replace (pb16).
    pub(super) fn original_fxsound_notice(&mut self, message: String) {
        let text = modes::n6(&message);
        if !self.settings.original_fxsound_toasted && !self.driver.crash_toasted {
            self.settings.original_fxsound_toasted = true;
            self.persist_settings();
            self.notify(Message::alert(text.clone()));
        }
        self.raise_notice(text);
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
        let link = (!now.facts.crossfx_driver.arm64).then(|| modes::e3_driver_link(edition));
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
        self.raise_notice(notice.text(edition));
        if notice.offers_the_setup() {
            self.state.notice_link = link;
        }
        self.tray_stale = true;
        true
    }

    /// This instance is the one the crash guard started after a crash (`--after-crash`, D30): N11
    /// as a toast now, in the window the first time it is in sight (the start is hidden), and a
    /// line in the guard's log, beside the guard's own decision (T-C15, T-M8a).
    pub fn restarted_after_a_crash(&mut self) {
        let text = tr(N11);
        log::info!("notice N11: {}", N11);
        #[cfg(windows)]
        if let Some(dir) = crossfx_core::Settings::local_dir()
            && let Ok(mut log) = crate::guard::open_log(&dir)
        {
            use std::io::Write as _;
            let _ = writeln!(
                log,
                "crossfx {} --after-crash: notice N11: {}",
                std::process::id(),
                N11
            );
        }
        self.driver.crash_toasted = true;
        self.notify(Message::alert(text.clone()));
        self.raise_for_the_window(text, None, None);
    }

    /// Raise `text` with `link` now if the window is in sight, else the first time it is: a
    /// notice lives four seconds, and one raised in the tray alone, or behind a minimised window,
    /// would be gone unseen. `on_shown` is recorded once it has been in sight (pb3).
    pub(super) fn raise_for_the_window(
        &mut self,
        text: String,
        link: Option<NoticeLink>,
        on_shown: Option<OnShown>,
    ) {
        if self.in_sight() {
            self.raise_notice(text);
            self.state.notice_link = link;
            if let Some(on_shown) = on_shown {
                self.record_shown(on_shown);
            }
        } else {
            self.driver.for_the_window.push_back(Kept {
                text,
                link,
                on_shown,
            });
        }
    }

    /// What a kept notice records once it has been in sight.
    fn record_shown(&mut self, on_shown: OnShown) {
        match on_shown {
            OnShown::RestartSeen(mark) => self.settings.fxvad_restart_seen = Some(mark),
            OnShown::UpgradeShown => self.settings.audio_mode_notice = Some(UpgradeNotice::Shown),
        }
        self.persist_settings();
    }

    /// The window came into sight: a notice dismissed while it stood comes back, and a kept one
    /// comes up now.
    pub(super) fn driver_window_in_sight(&mut self) {
        self.driver.standing_dismissed = false;
        self.keep_driver_notices_up();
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
    /// for another user's CrossFX, or waiting for the original FxSound — the selector's own status
    /// words (the selector design §7.2) — or `None`, as always while the power is off, when the
    /// tooltip says "CrossFX is off." alone (pb7).
    #[must_use]
    pub fn tray_trouble(&self) -> Option<String> {
        if !self.state.power {
            None
        } else if self.driver.exclusive.iter().any(Option::is_some) {
            Some(tr(STOPPED_EXCLUSIVE))
        } else if self.driver.aside == Some(Aside::AnotherSession) {
            Some(tr(STOPPED_OTHER_SESSION))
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
