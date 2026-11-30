//! The FxSound driver's app surface (item 3.4; the driver design §4.6–§4.10, W7): the notices the
//! driver design owns — N1–N6 and N8–N11 —, what of them persists past the window's four-second
//! notice (the status keys `exclusive_hold`, `original_fxsound_running`, `fxsound_driver` and
//! `edition`, and the tray's tooltip), and the restart after a crash.
//!
//! - **N1–N3** (another application's exclusive use, §4.6) and **N8**, **N9** (§4.7, another
//!   program or another session's CrossFX has the FxSound device) come from the engine's errors,
//!   matched by their English text as every engine error is; each is kept per lane until that lane
//!   processes again, and N1–N3 and N8 offer "Try again" (`UiToAudio::Restart`, which clears the
//!   latch and the fight guard's stand-aside).
//! - **N4, N5** (and N9 for a lane that went to another session) are decided on the engine's
//!   resolutions by [`loss_notice`]: the driver the effective entry ran on is no longer usable. In
//!   1.1.0 the APO is never offered (`apo_offer` never holds, D31), so N4 is shown on every loss —
//!   its "is gone" variant where CrossFX's record had the driver, and its exit-30 variant for R11's
//!   loss, never joined by N5.
//! - **N6** is the engine's own warning while the original FxSound runs (already translated), with
//!   the hint about the original's own start with Windows after it; a toast once per run.
//! - **N10** is the engine's hint of a probable other processor, with "Step aside", which sends
//!   `UiToAudio::StepAsideFor` and keeps the name in the settings (`known_processors`).
//! - **N11** is the restarted instance's (`--after-crash`): a toast, and in the window the first
//!   time it is shown, since the restart is hidden; and a line in the guard's log for T-C15.

use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::{DriverState, Entry, Reason, Resolution};
use crossfx_core::i18n::tr;
use crossfx_core::messages::UiToAudio;
use crossfx_ui::modes::{
    self, DriverNotice, N1, N2, N3, N6_HINT, N8, N9, N11, STOPPED_EXCLUSIVE, STOPPED_OTHER_SESSION,
    WAITING_FOR_THE_ORIGINAL,
};
use crossfx_ui::state::NoticeLink;

use super::App;
use crate::notify::Message;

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

/// What the driver's surface keeps between the engine's messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct DriverSurface {
    /// Per lane (output, input), what holds it in exclusive mode, until it processes again.
    pub(super) exclusive: [Option<Hold>; 2],
    /// Why the output lane stands aside, until it processes again.
    pub(super) aside: Option<Aside>,
    /// The program notice N10 last named, until it is answered: what "Step aside" stands aside for.
    pub(super) processor: Option<String>,
    /// A notice raised while the window was not shown, for the first time it is (N11, N10).
    pub(super) for_the_window: Option<(String, Option<NoticeLink>)>,
    /// Whether N6's toast has been shown this run.
    pub(super) original_toasted: bool,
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
    /// The notice to raise, if any.
    pub notice: Option<DriverNotice>,
    /// R11's mark to keep (`Settings::fxvad_restart_seen`): `Some` when this resolution judged
    /// the restart of the install that wrote it, which is then never judged again.
    pub seen: Option<String>,
}

/// The driver's loss notice for the engine's new resolution `now` after `before` (the driver
/// design §4.2, §4.9; T-U28's 1.1.0 rows). `seen` is R11's mark from the settings.
///
/// - **R11's loss first:** the driver CrossFX's setup installed with "restart pending", Windows
///   booted since, and that install's restart not judged yet (`seen`): with an FxSound driver
///   working the mark is written and nothing is said (a later loss is an ordinary one); with none
///   — the devnode with a problem code, disabled, without an endpoint, or absent — N4's exit-30
///   variant, once, and never N5.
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
            let notice = (!a_driver_works(now)).then_some(DriverNotice::NotStartedAfterRestart);
            return LossDecision {
                notice,
                seen: Some(mark),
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
    LossDecision { notice, seen: None }
}

impl App {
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
        }
    }

    /// "Try again" (N1–N3, N8): every latched lane makes one attempt, and the fight guard's
    /// stand-aside ends (§4.6, §4.7).
    pub(super) fn try_the_device_again(&mut self) {
        self.state.dismiss_notification();
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::Restart);
        }
    }

    /// The engine's hint of a probable other processor of the FxSound device `device` (N10):
    /// the notice with "Step aside", nothing done on the hint alone.
    pub(super) fn probable_processor(&mut self, name: String, device: &str) {
        log::info!("{name} may also process the sound of {device}: notice N10");
        let text = modes::n10(&name, device);
        self.driver.processor = Some(name);
        self.raise_for_the_window(text, Some(NoticeLink::StepAside));
    }

    /// "Step aside" (N10): the engine stands aside for the program now, and the next starts know
    /// it from the settings.
    pub(super) fn step_aside_for_the_processor(&mut self) {
        self.state.dismiss_notification();
        let Some(name) = self.driver.processor.take() else {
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

    /// The engine's warning that the original FxSound runs (N6): the hint about its start with
    /// Windows after the engine's sentence, and a toast the first time in a run.
    pub(super) fn original_fxsound_notice(&mut self, message: String) {
        let text = format!("{message} {}", tr(N6_HINT));
        if !self.driver.original_toasted {
            self.driver.original_toasted = true;
            self.notify(Message::alert(text.clone()));
        }
        self.raise_notice(text);
        self.tray_stale = true;
    }

    /// The driver's loss notice for the resolution just taken, after `before` (N4, N5, N9;
    /// [`loss_notice`]), with R11's mark kept. Whether one was raised.
    pub(super) fn driver_loss(&mut self, before: Option<&Resolution>) -> bool {
        let Some(now) = self.audio_mode.as_ref() else {
            return false;
        };
        let decision = loss_notice(before, now, self.settings.fxvad_restart_seen.as_deref());
        let link = (!now.facts.crossfx_driver.arm64)
            .then(|| modes::e3_driver_link(now.facts.crossfx_driver.edition));
        if decision.seen.is_some() {
            self.settings.fxvad_restart_seen = decision.seen;
            self.persist_settings();
        }
        let Some(notice) = decision.notice else {
            return false;
        };
        log::info!("the FxSound driver is lost for this lane: {notice:?}");
        self.raise_notice(notice.text());
        if notice.offers_the_setup() {
            self.state.notice_link = link;
        }
        self.tray_stale = true;
        true
    }

    /// This instance is the one the crash guard started after a crash (`--after-crash`, D30): N11
    /// as a toast now, in the window the first time it is shown (the start is hidden), and a line
    /// in the guard's log, beside the guard's own decision (T-C15, T-M8a).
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
        self.notify(Message::alert(text.clone()));
        self.raise_for_the_window(text, None);
    }

    /// Raise `text` with `link` now if the window is shown, else when it next is: a notice lives
    /// four seconds, and one raised in the tray alone would be gone unseen.
    fn raise_for_the_window(&mut self, text: String, link: Option<NoticeLink>) {
        if self.window_shown {
            self.raise_notice(text);
            self.state.notice_link = link;
        } else {
            self.driver.for_the_window = Some((text, link));
        }
    }

    /// The window is shown: a notice kept for it comes up now.
    pub(super) fn show_the_kept_notice(&mut self) {
        if let Some((text, link)) = self.driver.for_the_window.take() {
            self.raise_notice(text);
            self.state.notice_link = link;
        }
    }

    /// What `--status` says of exclusive use: per lane, what holds it.
    #[must_use]
    pub fn exclusive_hold(&self) -> [Option<Hold>; 2] {
        self.driver.exclusive
    }

    /// Whether the original FxSound runs, so that the lanes stand aside for it (the driver design
    /// §4.7, K8): the output lane's own warning, until it processes again. `--status`'s
    /// `original_fxsound_running`.
    #[must_use]
    pub const fn original_fxsound_running(&self) -> bool {
        self.browser.original_running()
    }

    /// Why the output lane stands aside for somebody else's processing, if it does.
    #[must_use]
    pub const fn stands_aside(&self) -> Option<Aside> {
        self.driver.aside
    }

    /// The tooltip's line under "CrossFX is on.": the lane stopped for exclusive use, standing aside
    /// for another user's CrossFX, or waiting for the original FxSound — the selector's own status
    /// words (the selector design §7.2) — or `None`.
    #[must_use]
    pub fn tray_trouble(&self) -> Option<String> {
        if self.driver.exclusive.iter().any(Option::is_some) {
            Some(tr(STOPPED_EXCLUSIVE))
        } else if self.driver.aside == Some(Aside::AnotherSession) {
            Some(tr(STOPPED_OTHER_SESSION))
        } else if self.browser.original_running() {
            Some(tr(WAITING_FOR_THE_ORIGINAL))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;
