//! The FxSound driver's in-app management (1.2.0, the owner's decision of 2026-12-15 on theme б):
//! the «Установить драйвер» / "Install driver" and «Удалить драйвер» / "Remove driver" actions,
//! the once-only offer after the original FxSound is gone, and their state for the selector.
//!
//! Everything that changes the driver is done by `crossfx-driver-setup.exe`, on a thread of its
//! own through an administrator prompt (`runas`), waited for at most [`DRIVER_HELPER_TIMEOUT`].
//! The removal first runs the helper's read-only `remove --dry-run` unelevated: exit 4 (another
//! program has installed a driver on CrossFX's device) asks the window for a second question
//! before any elevated removal, as the uninstallers ask; exit 15 (CrossFX runs in a session
//! nobody is at, R2d) is kept without a question, and is also what a real `remove` returns
//! there; exit 3 or 9 means the original FxSound is installed or a program named FxSound.exe
//! runs and leaves everything untouched. The helper's exit codes map to notices from
//! [`crossfx_ui::modes`].
//!
//! The offer is one notice with [`NoticeLink::InstallDriver`] — shown at once where the window is
//! in sight, and otherwise a desktop notification that opens the window (the N10 pattern) with the
//! notice waiting there. It is made at most once (`Settings::driver_offer_done`), never for a
//! user who declined the driver in the installer or removed it, and cleared when CrossFX's
//! driver is installed or its devnode is seen. `Settings::seen_external_fxsound` remembers that
//! another program's FxSound driver (the original's) was there, so its removal later triggers
//! the offer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use crossfx_core::audio_mode::{Edition, Entry, Reason, Resolution};
use crossfx_core::i18n::tr;
use crossfx_core::messages::UiToAudio;
use crossfx_core::{AudioMode, DeviceDirection, PLATFORM};
use crossfx_ui::modes::{
    self, DRIVER_CANCELLED_NOTICE, DRIVER_DISABLED_NOTICE, DRIVER_FAILED_GENERIC_NOTICE,
    DRIVER_FAILED_INSTALL_NOTICE, DRIVER_FAILED_REMOVE_NOTICE, DRIVER_HELPER_MISSING_NOTICE,
    DRIVER_INSTALLED_NOTICE, DRIVER_NO_HANDBACK_NOTICE, DRIVER_NOTHING_TO_REMOVE_NOTICE,
    DRIVER_OFFER_NOTICE, DRIVER_ORIGINAL_PROTECTED_NOTICE, DRIVER_OTHER_PRESENT_NOTICE,
    DRIVER_PACKAGE_DAMAGED_NOTICE, DRIVER_REFUSED_NOTICE, DRIVER_REMOVED_NOTICE,
    DRIVER_RESTART_REMOVE_NOTICE, DRIVER_ROLLBACK_INCOMPLETE_NOTICE, DRIVER_SHARED_LEFT_NOTICE,
    DRIVER_TIME_LIMIT_NOTICE, DRIVER_TIMEOUT_NOTICE, DRIVER_UNATTENDED_LEFT_NOTICE,
    DRIVER_WRONG_ARCH_NOTICE, REMEDY_RESTART_PENDING,
};
use crossfx_ui::state::NoticeLink;

use super::{App, Words};
use crate::notify::Message;
use crate::wake::Waker;

/// How long the window waits for the elevated helper before reporting a time-out. The helper's
/// own watchdog allows an install 180 s and a removal 120 s; this leaves both their margins.
pub const DRIVER_HELPER_TIMEOUT: Duration = Duration::from_secs(195);
/// How long the unelevated `remove --dry-run` may take before the window gives up on it: it only
/// reads facts and changes nothing.
pub const DRIVER_DRY_RUN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the window waits for the engine's acknowledgement that it handed the playback default
/// back before starting an elevated removal. The removal never starts without it (or a report
/// that nothing was held).
pub const DRIVER_HANDBACK_TIMEOUT: Duration = Duration::from_secs(5);

/// What is on disk of the driver helper and the bundled FxSound driver package.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DriverSetupAvailability {
    /// `<Program Files>\CrossFX\crossfx-driver-setup.exe` is present.
    pub helper_present: bool,
    /// `<Program Files>\CrossFX\drivers\fxvad\x64\fxvad.{inf,sys,cat}` are all present.
    pub package_present: bool,
}

impl DriverSetupAvailability {
    /// Whether the driver can be installed locally from the helper and package.
    #[must_use]
    pub const fn can_install(self) -> bool {
        self.helper_present && self.package_present
    }
}

/// Which helper operation to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverHelperVerb {
    /// `install`: install or repair the FxSound driver CrossFX's setup carries.
    Install,
    /// `remove`: remove CrossFX's devnode, packages and record.
    Remove,
    /// `remove --dry-run`: read-only; exit 4 asks whether to keep a device another program has
    /// put a driver on, as the uninstallers do.
    RemoveDryRun,
}

impl DriverHelperVerb {
    /// The arguments after the helper's path.
    #[must_use]
    pub const fn arguments(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Remove => "remove",
            Self::RemoveDryRun => "remove --dry-run",
        }
    }
}

/// Whether the helper runs elevated (`runas`) or as this user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverElevation {
    /// An administrator prompt (`ShellExecuteExW` with `runas`).
    Elevated,
    /// As the current user, hidden (`remove --dry-run`).
    Unelevated,
}

/// One helper invocation requested by the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverHelperRequest {
    /// The verb and switches.
    pub verb: DriverHelperVerb,
    /// Whether it is elevated.
    pub elevation: DriverElevation,
}

impl DriverHelperRequest {
    /// The arguments after the helper's path.
    #[must_use]
    pub const fn arguments(self) -> &'static str {
        self.verb.arguments()
    }
}

/// How a helper run ended, as the runner and the window see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverRunResult {
    /// The helper exited with this code (Windows exit codes may arrive negative for abnormal ends).
    Exited(i32),
    /// The administrator prompt was cancelled (`ERROR_CANCELLED`, 1223).
    Cancelled,
    /// The helper did not end within its time limit and is known to have ended: a killed
    /// `remove --dry-run`. An elevated helper still running stays in `running` (the window's
    /// timeout notice does not release it; its thread waits for the process and then reports the
    /// real exit code).
    Timeout,
    /// The helper is not beside an installed CrossFX or could not be started.
    Missing,
    /// Starting it failed for another reason.
    Failed(String),
}

/// A question the controller can only put up through the window's message box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverPrompt {
    /// The dry run exited 4: ask whether to remove the device anyway, default No (leave it).
    RemoveShared,
}

/// A runner for the helper, the machine's own or a test's seam.
pub type DriverRunner = Arc<dyn Fn(DriverHelperRequest) -> DriverRunResult + Send + Sync>;

/// The state of the driver's actions and offer.
pub struct DriverTools {
    /// Only the running program arms the offer; tests opt in through `serve_driver_setup_with`.
    pub(super) armed: bool,
    /// The helper and package found on disk at start-up.
    pub(super) availability: DriverSetupAvailability,
    /// The helper runner (never an elevated process in tests unless a test injects one).
    pub(super) runner: DriverRunner,
    /// The thread and what it runs, while one runs: one run at a time.
    pub(super) running: Option<RunningDriver>,
    /// A question waiting for the window's message box.
    pub(super) prompt: Option<DriverPrompt>,
    /// What the helper's thread wakes the controller with.
    pub(super) waker: Option<Waker>,
    /// The next resolution change after an explicit removal does not raise the loss notice N4:
    /// the removal notice already says what happened.
    pub(super) quiet_loss: bool,
    /// The offer was raised, queued or toasted in this process: no duplicate in-process while the
    /// persistent `Settings::driver_offer_done` is still waiting for its delivery.
    pub(super) offer_offered: bool,
    /// Waiting for the engine's [`AudioToUi::DefaultHandedBack`] before starting an elevated
    /// removal: when the request went out.
    pub(super) awaiting_handback: Option<Instant>,
    /// Whether a process named `FxSound.exe` runs, read independently of the power switch and
    /// of the output lane's warning (1.2.1): cached at most once a second.
    pub(super) original_process_running: bool,
    /// When `original_process_running` was last read.
    pub(super) original_process_checked: Option<Instant>,
    /// Tests' value for `original_process_running` (`None` in the program).
    pub(super) original_process_override: Option<bool>,
}

/// The one helper run in progress.
pub(super) struct RunningDriver {
    /// Which verb.
    pub(super) verb: DriverHelperVerb,
    /// Whether the output default was handed back for it and is put back when it ends.
    pub(super) released_output: bool,
    /// The thread's result.
    pub(super) rx: Receiver<DriverRunResult>,
    /// When the run started, for the window's timeout notice.
    pub(super) started: Instant,
    /// The timeout notice was already raised while the helper is still running.
    pub(super) timed_out: bool,
}

impl DriverTools {
    /// The tools of a fresh controller; `persist` selects the real Windows runner or the test
    /// stand-in.
    #[must_use]
    pub fn new(persist: bool) -> Self {
        Self {
            armed: false,
            availability: DriverSetupAvailability::default(),
            runner: Arc::new(run_driver_helper_for(persist)),
            running: None,
            prompt: None,
            waker: None,
            quiet_loss: false,
            offer_offered: false,
            awaiting_handback: None,
            original_process_running: false,
            original_process_checked: None,
            original_process_override: None,
        }
    }

    /// Whether the helper that removes CrossFX's driver runs now.
    pub(super) fn removing(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| running.verb == DriverHelperVerb::Remove)
    }
}

impl App {
    /// Probe the installed helper and package and arm the driver offer (Windows; the running
    /// program calls this once at start-up).
    pub fn serve_driver_setup(&mut self, waker: &Waker) {
        #[cfg(windows)]
        {
            self.serve_driver_setup_with(
                crate::win::system::driver_setup_availability(),
                waker.clone(),
            );
        }
        #[cfg(not(windows))]
        {
            let _ = waker;
        }
    }

    /// [`App::serve_driver_setup`] with injected availability, for tests.
    #[doc(hidden)]
    pub fn serve_driver_setup_with(&mut self, availability: DriverSetupAvailability, waker: Waker) {
        self.driver_setup.armed = true;
        self.driver_setup.availability = availability;
        self.driver_setup.waker = Some(waker);
        self.refresh_original_process(Instant::now());
        let _ = self.maybe_offer_driver_install();
    }

    /// Whether a process named `FxSound.exe` runs now, independent of the power switch and the
    /// output lane's warning: cached, refreshed by `poll_driver_setup` at most once a second.
    #[must_use]
    pub(crate) fn original_fxsound_process_running(&self) -> bool {
        self.driver_setup
            .original_process_override
            .unwrap_or(self.driver_setup.original_process_running)
    }

    /// Refresh the cached process check when it is older than a second.
    pub(super) fn refresh_original_process(&mut self, now: Instant) {
        if self.driver_setup.original_process_override.is_some() {
            return;
        }
        if self
            .driver_setup
            .original_process_checked
            .is_some_and(|checked| now.saturating_duration_since(checked) < Duration::from_secs(1))
        {
            return;
        }
        self.driver_setup.original_process_checked = Some(now);
        #[cfg(windows)]
        {
            self.driver_setup.original_process_running =
                crossfx_audio::wasapi_guard::original_fxsound_running();
        }
        #[cfg(not(windows))]
        {
            self.driver_setup.original_process_running = false;
        }
    }

    /// Tests only: set whether a process named `FxSound.exe` is taken to run.
    #[doc(hidden)]
    pub fn set_fxsound_process_running_for_tests(&mut self, running: bool) {
        self.driver_setup.original_process_override = Some(running);
        self.driver_setup.original_process_running = running;
        self.driver_setup.original_process_checked = Some(Instant::now());
    }

    /// Whether the original FxSound runs for the driver actions and the selector: the lane's own
    /// detection (power on) or the independent process check.
    #[must_use]
    pub(crate) fn driver_original_running(&self) -> bool {
        self.original_fxsound_running() || self.original_fxsound_process_running()
    }

    /// Replace the helper runner with `runner` (tests only: never an elevated process).
    #[doc(hidden)]
    pub fn set_driver_runner_for_tests(
        &mut self,
        runner: impl Fn(DriverHelperRequest) -> DriverRunResult + Send + Sync + 'static,
    ) {
        self.driver_setup.runner = Arc::new(runner);
    }

    /// Whether a driver action is in progress: a helper run, or the wait for the engine's
    /// acknowledgement that it handed the playback default back before a removal (the pane
    /// disables the driver buttons, and the window keeps polling for the hand-back timeout).
    #[must_use]
    pub const fn driver_busy(&self) -> bool {
        self.driver_setup.running.is_some() || self.driver_setup.awaiting_handback.is_some()
    }

    /// Take a question the dry run asked for the window's message box, if any.
    #[must_use]
    pub fn take_driver_prompt(&mut self) -> Option<DriverPrompt> {
        self.driver_setup.prompt.take()
    }

    /// Whether the local helper and package can install the FxSound driver here: x64, an
    /// installed `setup.exe` or `.msi` copy that carried the driver, no original FxSound or other
    /// FxSound driver, no CrossFX devnode and no restart pending.
    #[must_use]
    pub(super) fn local_driver_install_available(&self) -> bool {
        if !self.driver_setup.availability.can_install() {
            return false;
        }
        let Some(resolution) = &self.audio_mode else {
            return false;
        };
        let facts = &resolution.facts;
        let cf = facts.crossfx_driver;
        matches!(cf.edition, Edition::Setup | Edition::Msi)
            && cf.bundled
            && !cf.arm64
            && !cf.original_installed
            && !self.driver_original_running()
            && !cf.restart_pending
            && cf.devnode.is_none()
            && facts.other_driver.is_none()
    }

    /// The install link for notice E3 or N4: the local helper action when the files are here,
    /// else the setup/releases page the edition has always offered.
    #[must_use]
    pub(super) fn driver_install_link(&self, edition: Edition) -> NoticeLink {
        if self.local_driver_install_available() {
            NoticeLink::InstallDriver
        } else {
            modes::e3_driver_link(edition)
        }
    }

    /// Whether the once-only driver offer is due now: the original FxSound (or another
    /// program's FxSound driver) was seen and is gone, no FxSound driver is installed, the local
    /// helper and package are here, and the user neither declined nor removed it. Never while
    /// the original FxSound runs or a helper run is in progress.
    #[must_use]
    pub fn driver_offer_due(&self) -> bool {
        if !PLATFORM.audio_modes || !self.driver_setup.armed {
            return false;
        }
        if self.settings.driver_offer_done || self.driver_setup.offer_offered {
            return false;
        }
        let Some(resolution) = &self.audio_mode else {
            return false;
        };
        let facts = &resolution.facts;
        let cf = facts.crossfx_driver;
        if cf.declined || !self.settings.seen_external_fxsound {
            return false;
        }
        if cf.devnode.is_some()
            || facts.other_driver.is_some()
            || cf.original_installed
            || cf.arm64
            || cf.restart_pending
        {
            return false;
        }
        if !matches!(cf.edition, Edition::Setup | Edition::Msi) || !cf.bundled {
            return false;
        }
        if !self.driver_setup.availability.can_install() {
            return false;
        }
        if self.driver_original_running() || self.driver_setup.running.is_some() {
            return false;
        }
        true
    }

    /// Show the driver offer if it is due: in the window now, or queued for it with a desktop
    /// notification that opens the window (the N10 pattern), and the setting marked done only once
    /// the offer actually reached one of them: shown in the window (`OnShown::DriverOffer`), a
    /// toast the notifier accepted, or its button clicked. A hidden start that exits before any
    /// of these leaves the offer pending for the next run, and duplicates are suppressed
    /// in-process by `offer_offered`. Never toasts over N11's crash toast. Returns whether it was
    /// raised.
    pub(super) fn maybe_offer_driver_install(&mut self) -> bool {
        if !self.driver_offer_due() {
            return false;
        }
        self.driver_setup.offer_offered = true;
        log::info!(
            "no FxSound driver is installed after another program's was seen: offering to \
             install the driver from CrossFX's setup"
        );
        let words = Words::new(|| tr(DRIVER_OFFER_NOTICE));
        let visible = self.in_sight();
        let toasted = if visible || self.driver.crash_toasted {
            false
        } else {
            // Not through `App::notify`: the offer's button opens the window where it stands.
            self.notifier
                .notify(Message::alert(words.text()).opening_the_window())
        };
        if toasted {
            // The notifier took the toast: record the offer as delivered even if the window is
            // never opened; the window copy still waits for sight when it is.
            self.settings.driver_offer_done = true;
            self.persist_settings();
            log::info!("the driver offer was sent as a desktop notification");
        }
        self.raise_for_the_window(
            words,
            Some(NoticeLink::InstallDriver),
            Some(super::driver::OnShown::DriverOffer),
        );
        true
    }

    /// The user clicked the offer's (or a notice's) `Install driver`: that click settles the
    /// offer even if the helper is then cancelled or fails. A hidden offer still waiting for the
    /// window to show it is dropped, so a settled offer is never put up later.
    pub(super) fn note_driver_offer_clicked(&mut self) {
        self.clear_queued_driver_offer();
        if !self.settings.driver_offer_done {
            self.settings.driver_offer_done = true;
            self.persist_settings();
        }
    }

    /// Drop a hidden offer still queued for the window once the offer is settled or stale (the
    /// user clicked install, CrossFX's devnode appeared, or the helper installed/removed it).
    fn clear_queued_driver_offer(&mut self) {
        self.driver
            .for_the_window
            .retain(|kept| !matches!(kept.on_shown, Some(super::driver::OnShown::DriverOffer)));
    }

    /// Update the persistent state of the driver offer from the resolution just adopted:
    /// - another program's FxSound driver (the original's) seen → remember it until CrossFX's
    ///   own driver is installed;
    /// - CrossFX's own devnode seen → clear the memory and the settled offer;
    /// - the helper's `FxvadDeclined` marker → the offer is settled;
    /// - an installer that carried the driver and left it out without an earlier external driver
    ///   (setup's `not_installed` / the `.msi` feature off) → the installer's decline settles it.
    pub(super) fn note_driver_offer_state(&mut self, resolution: &Resolution, latch_before: bool) {
        if !PLATFORM.audio_modes {
            return;
        }
        let cf = resolution.facts.crossfx_driver;
        let own_devnode = cf.devnode.is_some();
        let external = cf.original_installed
            || resolution.facts.other_driver.is_some()
            || resolution.effective == Some(Entry::FxsoundOther);
        let mut dirty = false;
        if own_devnode {
            if self.settings.seen_external_fxsound {
                self.settings.seen_external_fxsound = false;
                dirty = true;
            }
            if self.settings.driver_offer_done {
                self.settings.driver_offer_done = false;
                dirty = true;
            }
            // A queued offer from an earlier resolution is stale once CrossFX's driver is here.
            self.clear_queued_driver_offer();
            self.driver_setup.offer_offered = false;
        } else if cf.declined {
            if !self.settings.driver_offer_done {
                self.settings.driver_offer_done = true;
                dirty = true;
            }
            self.clear_queued_driver_offer();
        } else if external {
            if !self.settings.seen_external_fxsound {
                self.settings.seen_external_fxsound = true;
                dirty = true;
            }
        } else {
            let installer_left_out = matches!(
                cf.reason(),
                Some(Reason::NotInstalled | Reason::MsiFeatureOff)
            );
            if installer_left_out && !latch_before && !self.settings.driver_offer_done {
                self.settings.driver_offer_done = true;
                self.clear_queued_driver_offer();
                dirty = true;
            }
        }
        if dirty {
            self.persist_settings();
        }
    }

    /// Start installing the FxSound driver CrossFX's setup carries (after the window's
    /// confirmation or from the offer's button). One run at a time; the current facts refuse it
    /// while the original FxSound is installed or running or another program's driver is there.
    pub fn start_driver_install(&mut self) {
        if self.driver_setup.running.is_some() || self.driver_setup.awaiting_handback.is_some() {
            log::info!(
                "a driver helper run or hand-back is already in progress; not starting another"
            );
            return;
        }
        if let Some(resolution) = self.audio_mode.as_ref() {
            let facts = &resolution.facts;
            let cf = facts.crossfx_driver;
            if cf.original_installed || self.driver_original_running() {
                self.raise_notice(Words::new(|| tr(DRIVER_ORIGINAL_PROTECTED_NOTICE)));
                return;
            }
            if facts.other_driver.is_some() {
                self.raise_notice(Words::new(|| tr(DRIVER_OTHER_PRESENT_NOTICE)));
                return;
            }
            if cf.arm64 {
                log::info!("the FxSound driver is not offered on ARM64; not installing");
                return;
            }
            if cf.devnode.is_some() {
                log::info!(
                    "the FxSound driver installed by CrossFX is present already; not installing"
                );
                return;
            }
            if cf.restart_pending {
                log::info!("the FxSound driver waits for a Windows restart; not installing");
                return;
            }
            if !matches!(cf.edition, Edition::Setup | Edition::Msi) || !cf.bundled {
                log::info!(
                    "this copy carries no FxSound driver package to install; not installing"
                );
                return;
            }
        }
        if !self.driver_setup.availability.helper_present {
            self.raise_notice(Words::new(|| tr(DRIVER_HELPER_MISSING_NOTICE)));
            return;
        }
        if !self.driver_setup.availability.package_present {
            self.raise_notice(Words::new(|| tr(DRIVER_PACKAGE_DAMAGED_NOTICE)));
            return;
        }
        self.spawn_driver_run(DriverHelperVerb::Install, DriverElevation::Elevated, false);
    }

    /// Start removing the FxSound driver CrossFX installed, after the window's confirmation.
    /// First the helper's unelevated `remove --dry-run` decides whether a second question about
    /// another program's driver is needed; the elevated `remove` follows only after it allows it
    /// (exit 0) or the user answers Yes to that question.
    pub fn start_driver_remove(&mut self) {
        if self.driver_setup.running.is_some() || self.driver_setup.awaiting_handback.is_some() {
            log::info!(
                "a driver helper run or hand-back is already in progress; not starting another"
            );
            return;
        }
        let Some(resolution) = self.audio_mode.as_ref() else {
            log::info!("no sound mode is known yet; not removing the driver");
            return;
        };
        let facts = &resolution.facts;
        let cf = facts.crossfx_driver;
        if facts.outside_console
            || resolution.status(Entry::FxsoundCrossfx).reason == Some(Reason::OtherSession)
        {
            // Another user's session (or no console session) holds the device: fail closed,
            // never ask for or start a removal there.
            log::info!("the driver removal was asked outside the console session; left in place");
            self.raise_notice(Words::new(|| tr(DRIVER_UNATTENDED_LEFT_NOTICE)));
            return;
        }
        if cf.original_installed || self.driver_original_running() {
            self.raise_notice(Words::new(|| tr(DRIVER_ORIGINAL_PROTECTED_NOTICE)));
            return;
        }
        if cf.devnode.is_none() {
            self.raise_notice(Words::new(|| tr(DRIVER_NOTHING_TO_REMOVE_NOTICE)));
            return;
        }
        if !self.driver_setup.availability.helper_present {
            self.raise_notice(Words::new(|| tr(DRIVER_HELPER_MISSING_NOTICE)));
            return;
        }
        self.spawn_driver_run(
            DriverHelperVerb::RemoveDryRun,
            DriverElevation::Unelevated,
            false,
        );
    }

    /// Answer Yes to the shared-device question: remove the device anyway (the uninstaller's
    /// explicit Yes after its dry run).
    pub fn confirm_shared_driver_removal(&mut self) {
        if self.driver_setup.running.is_some() {
            return;
        }
        self.start_driver_remove_elevated();
    }

    /// Answer No to the shared-device question (or close it): leave the device in place and say
    /// that nothing was removed.
    pub fn decline_shared_driver_removal(&mut self) {
        self.raise_notice(Words::new(|| tr(DRIVER_SHARED_LEFT_NOTICE)));
    }

    /// The elevated `remove`, after the dry run allowed it or the user asked to remove the
    /// shared device anyway. When CrossFX plays through the device, first hands the output
    /// default back and waits for the engine's acknowledgement that it did
    /// ([`App::default_handed_back`]); the helper starts only then, and the run's end puts the
    /// default back. Without an engine (tests) there is no lane holding a default to wait for.
    fn start_driver_remove_elevated(&mut self) {
        if self.driver_setup.running.is_some() || self.driver_setup.awaiting_handback.is_some() {
            log::info!(
                "a driver helper run or hand-back is already in progress; not starting another"
            );
            return;
        }
        let released_output = self.state.power
            && self
                .audio_mode
                .as_ref()
                .and_then(|resolution| resolution.effective)
                == Some(Entry::FxsoundCrossfx);
        if !released_output {
            self.spawn_driver_run(DriverHelperVerb::Remove, DriverElevation::Elevated, false);
            return;
        }
        self.send(UiToAudio::SetAsDefault {
            direction: DeviceDirection::Output,
            want: false,
        });
        if self.engine.is_none() {
            // No audio engine in this controller (tests, or an engine-less start): nothing here
            // holds the default.
            self.spawn_driver_run(DriverHelperVerb::Remove, DriverElevation::Elevated, true);
            return;
        }
        self.driver_setup.awaiting_handback = Some(Instant::now());
    }

    /// The engine's answer to the `SetAsDefault { want: false }` sent before an elevated removal:
    /// start the helper only when the default is off the device (or nothing was held); when the
    /// engine could not give it back, leave the driver and put the default back under CrossFX.
    pub(super) fn default_handed_back(&mut self, direction: DeviceDirection, released: bool) {
        if direction != DeviceDirection::Output
            || self.driver_setup.awaiting_handback.take().is_none()
        {
            return;
        }
        if self.driver_setup.running.is_some() {
            log::warn!("a driver helper run is already in progress; ignoring the hand-back");
            return;
        }
        if !released {
            log::warn!("the engine could not hand the playback default back; the driver stays");
            if self.state.power {
                self.send(UiToAudio::SetAsDefault {
                    direction: DeviceDirection::Output,
                    want: true,
                });
            }
            self.raise_notice(Words::new(|| tr(DRIVER_NO_HANDBACK_NOTICE)));
            return;
        }
        self.spawn_driver_run(DriverHelperVerb::Remove, DriverElevation::Elevated, true);
    }

    /// The hand-back acknowledgement did not come within [`DRIVER_HANDBACK_TIMEOUT`]: fail safe,
    /// leave the driver in place and restore CrossFX's hold on the default if the power is on.
    fn handback_timed_out(&mut self) {
        self.driver_setup.awaiting_handback = None;
        log::warn!(
            "no hand-back acknowledgement from the audio engine within {DRIVER_HANDBACK_TIMEOUT:?}; \
             the driver stays"
        );
        if self.state.power {
            self.send(UiToAudio::SetAsDefault {
                direction: DeviceDirection::Output,
                want: true,
            });
        }
        self.raise_notice(Words::new(|| tr(DRIVER_NO_HANDBACK_NOTICE)));
    }

    /// Spawn one helper run on a thread; the runner is the machine's own or a test's seam.
    fn spawn_driver_run(
        &mut self,
        verb: DriverHelperVerb,
        elevation: DriverElevation,
        released_output: bool,
    ) {
        if self.driver_setup.running.is_some() {
            log::info!("a driver helper run is already in progress; not starting another");
            return;
        }
        let request = DriverHelperRequest { verb, elevation };
        let (tx, rx) = crossbeam_channel::bounded(1);
        let runner = Arc::clone(&self.driver_setup.runner);
        let waker = self.driver_setup.waker.clone().unwrap_or_default();
        let spawned = std::thread::Builder::new()
            .name("crossfx-driver-setup".to_owned())
            .spawn(move || {
                let result = runner(request);
                let _ = tx.send(result);
                waker.wake();
            });
        match spawned {
            Ok(_) => {
                self.driver_setup.running = Some(RunningDriver {
                    verb,
                    released_output,
                    rx,
                    started: Instant::now(),
                    timed_out: false,
                });
            }
            Err(error) => {
                log::warn!("the driver helper could not be started on a thread: {error}");
                if released_output && self.state.power {
                    self.send(UiToAudio::SetAsDefault {
                        direction: DeviceDirection::Output,
                        want: true,
                    });
                }
                self.raise_notice(Words::new(|| tr(DRIVER_FAILED_GENERIC_NOTICE)));
            }
        }
    }

    /// Take a finished helper run's result, when its thread has finished, or raise the timeout
    /// notice while a helper is still running (called from [`App::poll_audio_at`]). Returns
    /// whether a run finished this tick. On timeout the run stays busy and the output default
    /// stays handed back until the process actually ends: never a second concurrent helper and
    /// never the default put back under a helper that may still be removing the device.
    pub(super) fn poll_driver_setup(&mut self, now: Instant) -> bool {
        self.refresh_original_process(now);
        if let Some(started) = self.driver_setup.awaiting_handback
            && now.saturating_duration_since(started) >= DRIVER_HANDBACK_TIMEOUT
        {
            self.handback_timed_out();
        }
        let Some(running) = self.driver_setup.running.as_ref() else {
            return false;
        };
        match running.rx.try_recv() {
            Ok(result) => {
                let running = self
                    .driver_setup
                    .running
                    .take()
                    .expect("checked just above");
                self.handle_driver_run_result(running, result);
                true
            }
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                let running = self
                    .driver_setup
                    .running
                    .take()
                    .expect("checked just above");
                self.handle_driver_run_result(
                    running,
                    DriverRunResult::Failed(
                        "the driver helper thread ended without a result".to_owned(),
                    ),
                );
                true
            }
            Err(crossbeam_channel::TryRecvError::Empty) => {
                let (verb, started, timed_out) = {
                    let running = self
                        .driver_setup
                        .running
                        .as_ref()
                        .expect("checked just above");
                    (running.verb, running.started, running.timed_out)
                };
                let limit = match verb {
                    DriverHelperVerb::RemoveDryRun => DRIVER_DRY_RUN_TIMEOUT,
                    DriverHelperVerb::Install | DriverHelperVerb::Remove => DRIVER_HELPER_TIMEOUT,
                };
                if !timed_out && now.saturating_duration_since(started) >= limit {
                    if let Some(running) = self.driver_setup.running.as_mut() {
                        running.timed_out = true;
                    }
                    log::warn!(
                        "the driver helper ({verb:?}) did not finish within {limit:?}; it is \
                         still running and stays busy"
                    );
                    self.raise_notice(Words::new(|| tr(DRIVER_TIMEOUT_NOTICE)));
                    if verb != DriverHelperVerb::RemoveDryRun {
                        self.send(UiToAudio::RescanDevices);
                    }
                }
                false
            }
        }
    }

    fn handle_driver_run_result(&mut self, running: RunningDriver, result: DriverRunResult) {
        let verb = running.verb;
        let released_output = running.released_output;
        log::info!("driver helper {verb:?} ended: {result:?}");
        if released_output && self.state.power {
            self.send(UiToAudio::SetAsDefault {
                direction: DeviceDirection::Output,
                want: true,
            });
        }
        match verb {
            DriverHelperVerb::RemoveDryRun => self.handle_driver_dry_run_result(result),
            DriverHelperVerb::Install => self.handle_driver_install_result(result),
            DriverHelperVerb::Remove => self.handle_driver_remove_result(result),
        }
    }

    fn handle_driver_dry_run_result(&mut self, result: DriverRunResult) {
        match result {
            DriverRunResult::Exited(0) => self.start_driver_remove_elevated(),
            DriverRunResult::Exited(4) => {
                // R2b only: another program's driver is on CrossFX's device.
                self.driver_setup.prompt = Some(DriverPrompt::RemoveShared);
            }
            DriverRunResult::Exited(15) => {
                // R2d: CrossFX runs in a session nobody is at; never asked about, never removed.
                self.raise_notice(Words::new(|| tr(DRIVER_UNATTENDED_LEFT_NOTICE)));
            }
            DriverRunResult::Exited(3 | 9) => {
                self.raise_notice(Words::new(|| tr(DRIVER_ORIGINAL_PROTECTED_NOTICE)));
            }
            DriverRunResult::Exited(2) => {
                self.raise_notice(Words::new(|| tr(DRIVER_NOTHING_TO_REMOVE_NOTICE)));
            }
            DriverRunResult::Exited(5 | 6) => {
                self.raise_notice(Words::new(|| tr(DRIVER_OTHER_PRESENT_NOTICE)));
            }
            DriverRunResult::Exited(1223) | DriverRunResult::Cancelled => {
                self.raise_notice(Words::new(|| tr(DRIVER_CANCELLED_NOTICE)));
            }
            DriverRunResult::Timeout => {
                self.raise_notice(Words::new(|| tr(DRIVER_TIMEOUT_NOTICE)));
            }
            DriverRunResult::Missing => {
                self.raise_notice(Words::new(|| tr(DRIVER_HELPER_MISSING_NOTICE)));
            }
            DriverRunResult::Failed(error) => {
                log::warn!("the driver helper's dry run failed: {error}");
                self.raise_notice(Words::new(|| tr(DRIVER_FAILED_GENERIC_NOTICE)));
            }
            DriverRunResult::Exited(code) => {
                log::warn!("the driver helper's dry run exited with code {code:?}");
                let text = driver_exit_failure_notice(DriverExitVerb::Remove, code);
                self.raise_notice(Words::new(move || text.clone()));
            }
        }
    }

    fn handle_driver_install_result(&mut self, result: DriverRunResult) {
        match result {
            DriverRunResult::Exited(0 | 2 | 30) => {
                let restart = matches!(result, DriverRunResult::Exited(30));
                self.settings.driver_offer_done = false;
                self.settings.seen_external_fxsound = false;
                self.clear_queued_driver_offer();
                self.driver_setup.offer_offered = false;
                self.persist_settings();
                if self.settings.audio_mode == AudioMode::FxsoundOther {
                    self.set_audio_mode(AudioMode::Auto);
                }
                self.raise_notice(Words::new(move || {
                    if restart {
                        tr(REMEDY_RESTART_PENDING)
                    } else {
                        tr(DRIVER_INSTALLED_NOTICE)
                    }
                }));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(3 | 9) => {
                self.raise_notice(Words::new(|| tr(DRIVER_ORIGINAL_PROTECTED_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(4..=6) => {
                self.raise_notice(Words::new(|| tr(DRIVER_OTHER_PRESENT_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(15) => {
                self.raise_notice(Words::new(|| tr(DRIVER_UNATTENDED_LEFT_NOTICE)));
            }
            DriverRunResult::Exited(1223) | DriverRunResult::Cancelled => {
                self.raise_notice(Words::new(|| tr(DRIVER_CANCELLED_NOTICE)));
            }
            DriverRunResult::Timeout => {
                self.raise_notice(Words::new(|| tr(DRIVER_TIMEOUT_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Missing => {
                self.raise_notice(Words::new(|| tr(DRIVER_HELPER_MISSING_NOTICE)));
            }
            DriverRunResult::Failed(error) => {
                log::warn!("the driver helper's install failed: {error}");
                self.raise_notice(Words::new(|| tr(DRIVER_FAILED_GENERIC_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(code) => {
                log::warn!("the driver helper's install exited with code {code:?}");
                let text = driver_exit_failure_notice(DriverExitVerb::Install, code);
                self.raise_notice(Words::new(move || text.clone()));
                self.send(UiToAudio::RescanDevices);
            }
        }
    }

    fn handle_driver_remove_result(&mut self, result: DriverRunResult) {
        match result {
            DriverRunResult::Exited(0 | 30) => {
                let restart = matches!(result, DriverRunResult::Exited(30));
                self.settings.driver_offer_done = true;
                self.settings.seen_external_fxsound = false;
                self.clear_queued_driver_offer();
                self.persist_settings();
                // Only while the loss is still to come: once a resolution has moved off the driver
                // there is nothing left to keep quiet, and an armed flag would swallow the next,
                // unrelated loss.
                self.driver_setup.quiet_loss = self
                    .audio_mode
                    .as_ref()
                    .and_then(|resolution| resolution.effective)
                    == Some(Entry::FxsoundCrossfx);
                if self.settings.audio_mode == AudioMode::FxsoundCrossfx {
                    self.set_audio_mode(AudioMode::Auto);
                }
                self.raise_notice(Words::new(move || {
                    if restart {
                        tr(DRIVER_RESTART_REMOVE_NOTICE)
                    } else {
                        tr(DRIVER_REMOVED_NOTICE)
                    }
                }));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(2) => {
                self.raise_notice(Words::new(|| tr(DRIVER_NOTHING_TO_REMOVE_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(3 | 9) => {
                self.raise_notice(Words::new(|| tr(DRIVER_ORIGINAL_PROTECTED_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(4) => {
                self.raise_notice(Words::new(|| tr(DRIVER_SHARED_LEFT_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(15) => {
                self.raise_notice(Words::new(|| tr(DRIVER_UNATTENDED_LEFT_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(5 | 6) => {
                self.raise_notice(Words::new(|| tr(DRIVER_OTHER_PRESENT_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(1223) | DriverRunResult::Cancelled => {
                self.raise_notice(Words::new(|| tr(DRIVER_CANCELLED_NOTICE)));
            }
            DriverRunResult::Timeout => {
                self.raise_notice(Words::new(|| tr(DRIVER_TIMEOUT_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Missing => {
                self.raise_notice(Words::new(|| tr(DRIVER_HELPER_MISSING_NOTICE)));
            }
            DriverRunResult::Failed(error) => {
                log::warn!("the driver helper's remove failed: {error}");
                self.raise_notice(Words::new(|| tr(DRIVER_FAILED_GENERIC_NOTICE)));
                self.send(UiToAudio::RescanDevices);
            }
            DriverRunResult::Exited(code) => {
                log::warn!("the driver helper's remove exited with code {code:?}");
                let text = driver_exit_failure_notice(DriverExitVerb::Remove, code);
                self.raise_notice(Words::new(move || text.clone()));
                self.send(UiToAudio::RescanDevices);
            }
        }
    }
}

/// Which verb's wording an exit code's notice uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriverExitVerb {
    Install,
    Remove,
}

/// The notice for a helper exit code that is a refusal or a failure of its own: verb-aware for
/// 12, 20 and 21, and a raw signed code (never a substituted 1) for anything unknown or negative.
fn driver_exit_failure_notice(verb: DriverExitVerb, code: i32) -> String {
    let specific = match (code, verb) {
        (7, _) => Some(tr(DRIVER_DISABLED_NOTICE)),
        (10, _) => Some(tr(DRIVER_REFUSED_NOTICE)),
        (11, _) => Some(tr(DRIVER_WRONG_ARCH_NOTICE)),
        (12, DriverExitVerb::Install) => Some(tr(DRIVER_PACKAGE_DAMAGED_NOTICE)),
        (13, _) => Some(tr(DRIVER_TIME_LIMIT_NOTICE)),
        (15, _) => Some(tr(DRIVER_UNATTENDED_LEFT_NOTICE)),
        (20, DriverExitVerb::Install) => Some(tr(DRIVER_FAILED_INSTALL_NOTICE)),
        (20, DriverExitVerb::Remove) => Some(tr(DRIVER_FAILED_REMOVE_NOTICE)),
        (21, _) => Some(tr(DRIVER_ROLLBACK_INCOMPLETE_NOTICE)),
        _ => None,
    };
    specific.unwrap_or_else(|| modes::driver_failed_code_notice(code))
}

/// The helper runner a real run uses; a test's controller never starts an elevated process
/// unless it installs a seam of its own.
#[must_use]
pub fn run_driver_helper_for(persist: bool) -> fn(DriverHelperRequest) -> DriverRunResult {
    if persist {
        run_driver_helper
    } else {
        fake_driver_helper
    }
}

fn fake_driver_helper(_request: DriverHelperRequest) -> DriverRunResult {
    DriverRunResult::Missing
}

/// Run `crossfx-driver-setup.exe` from `<Program Files>\CrossFX`: elevated and hidden for
/// `install` and `remove`, unelevated and hidden for `remove --dry-run`, each bounded by its time
/// limit. No test calls this: the app's test constructors replace it with a seam.
#[cfg(windows)]
pub fn run_driver_helper(request: DriverHelperRequest) -> DriverRunResult {
    use crate::win::shell::{run_elevated_hidden, run_hidden};
    let Some(helper) = crate::win::system::driver_setup_exe() else {
        log::warn!("the driver helper's folder cannot be resolved");
        return DriverRunResult::Missing;
    };
    if !helper.is_file() {
        log::warn!("the driver helper is not there: {}", helper.display());
        return DriverRunResult::Missing;
    }
    let outcome = match request.elevation {
        DriverElevation::Elevated => {
            run_elevated_hidden(&helper, request.arguments(), DRIVER_HELPER_TIMEOUT)
        }
        DriverElevation::Unelevated => run_hidden(
            &helper,
            request.arguments(),
            helper.parent(),
            DRIVER_DRY_RUN_TIMEOUT,
        ),
    };
    driver_run_result(outcome)
}

/// Map how the OS runner ended to the result the window's threads and notices read.
#[cfg(windows)]
fn driver_run_result(
    outcome: Result<crate::win::shell::ProcessOutcome, String>,
) -> DriverRunResult {
    use crate::win::shell::ProcessOutcome;
    match outcome {
        Ok(ProcessOutcome::Exited(code)) => DriverRunResult::Exited(code),
        Ok(ProcessOutcome::Cancelled) => DriverRunResult::Cancelled,
        Ok(ProcessOutcome::Timeout) => DriverRunResult::Timeout,
        Err(error) => {
            log::warn!("the driver helper could not be run: {error}");
            DriverRunResult::Failed(error)
        }
    }
}

/// Off Windows there is no helper; the action is never offered, and a test seam is used instead.
#[cfg(not(windows))]
pub fn run_driver_helper(_request: DriverHelperRequest) -> DriverRunResult {
    DriverRunResult::Missing
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_link::{AudioLink, FakeEngine};
    use crate::notify::{Message, Notifier, Sink};
    use crossfx_core::audio_mode::{
        CrossfxDriverFacts, DriverState, ModeFacts, UpgradeNotice, resolve,
    };
    use crossfx_core::messages::AudioToUi;
    use crossfx_ui::dialogs::settings::SettingsAction;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::Instant;

    fn both() -> DriverSetupAvailability {
        DriverSetupAvailability {
            helper_present: true,
            package_present: true,
        }
    }

    fn facts_with(
        devnode: Option<DriverState>,
        original: bool,
        other: Option<DriverState>,
    ) -> ModeFacts {
        ModeFacts {
            crossfx_driver: CrossfxDriverFacts {
                devnode,
                original_installed: original,
                edition: Edition::Setup,
                bundled: true,
                ..CrossfxDriverFacts::default()
            },
            other_driver: other,
            cable: true,
            ..ModeFacts::default()
        }
    }

    type Requests = Arc<Mutex<Vec<DriverHelperRequest>>>;

    fn fake_runner(
        results: Vec<DriverRunResult>,
    ) -> (
        impl Fn(DriverHelperRequest) -> DriverRunResult + Send + Sync + 'static,
        Requests,
    ) {
        let queue = Arc::new(Mutex::new(VecDeque::from(results)));
        let requests: Requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let runner = move |request: DriverHelperRequest| {
            seen.lock().expect("requests").push(request);
            queue
                .lock()
                .expect("results")
                .pop_front()
                .unwrap_or(DriverRunResult::Missing)
        };
        (runner, requests)
    }

    fn start_with(
        facts: ModeFacts,
        availability: DriverSetupAvailability,
        runner: impl Fn(DriverHelperRequest) -> DriverRunResult + Send + Sync + 'static,
    ) -> App {
        let mut app = App::headless_for_tests();
        app.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        app.set_window_shown(true);
        app.serve_driver_setup_with(availability, Waker::new());
        app.set_driver_runner_for_tests(runner);
        app.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &facts)));
        app
    }

    fn wait_idle(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.driver_busy() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
            app.poll_audio_at(Instant::now());
        }
        assert!(!app.driver_busy(), "the helper run did not finish");
    }

    #[cfg(windows)]
    #[test]
    fn the_runner_maps_exits_cancellations_timeouts_and_errors() {
        use crate::win::shell::ProcessOutcome;
        assert_eq!(
            driver_run_result(Ok(ProcessOutcome::Exited(0))),
            DriverRunResult::Exited(0)
        );
        assert_eq!(
            driver_run_result(Ok(ProcessOutcome::Exited(30))),
            DriverRunResult::Exited(30)
        );
        assert_eq!(
            driver_run_result(Ok(ProcessOutcome::Exited(-1))),
            DriverRunResult::Exited(-1)
        );
        assert_eq!(
            driver_run_result(Ok(ProcessOutcome::Cancelled)),
            DriverRunResult::Cancelled
        );
        assert_eq!(
            driver_run_result(Ok(ProcessOutcome::Timeout)),
            DriverRunResult::Timeout
        );
        assert_eq!(
            driver_run_result(Err("no".to_owned())),
            DriverRunResult::Failed("no".to_owned())
        );
        assert_eq!(DriverHelperVerb::Install.arguments(), "install");
        assert_eq!(DriverHelperVerb::Remove.arguments(), "remove");
        assert_eq!(
            DriverHelperVerb::RemoveDryRun.arguments(),
            "remove --dry-run"
        );
        assert_eq!(
            DriverHelperRequest {
                verb: DriverHelperVerb::RemoveDryRun,
                elevation: DriverElevation::Unelevated
            }
            .arguments(),
            "remove --dry-run"
        );
    }

    #[test]
    fn install_maps_every_outcome_to_its_notice_and_passes_the_right_request() {
        if !PLATFORM.audio_modes {
            return;
        }
        let cases = [
            (DriverRunResult::Exited(0), tr(DRIVER_INSTALLED_NOTICE)),
            (DriverRunResult::Exited(30), tr(REMEDY_RESTART_PENDING)),
            (DriverRunResult::Exited(2), tr(DRIVER_INSTALLED_NOTICE)),
            (
                DriverRunResult::Exited(3),
                tr(DRIVER_ORIGINAL_PROTECTED_NOTICE),
            ),
            (
                DriverRunResult::Exited(9),
                tr(DRIVER_ORIGINAL_PROTECTED_NOTICE),
            ),
            (DriverRunResult::Exited(5), tr(DRIVER_OTHER_PRESENT_NOTICE)),
            (DriverRunResult::Exited(6), tr(DRIVER_OTHER_PRESENT_NOTICE)),
            (DriverRunResult::Exited(7), tr(DRIVER_DISABLED_NOTICE)),
            (DriverRunResult::Exited(10), tr(DRIVER_REFUSED_NOTICE)),
            (DriverRunResult::Exited(11), tr(DRIVER_WRONG_ARCH_NOTICE)),
            (
                DriverRunResult::Exited(12),
                tr(DRIVER_PACKAGE_DAMAGED_NOTICE),
            ),
            (DriverRunResult::Exited(13), tr(DRIVER_TIME_LIMIT_NOTICE)),
            (
                DriverRunResult::Exited(15),
                tr(DRIVER_UNATTENDED_LEFT_NOTICE),
            ),
            (
                DriverRunResult::Exited(20),
                tr(DRIVER_FAILED_INSTALL_NOTICE),
            ),
            (
                DriverRunResult::Exited(21),
                tr(DRIVER_ROLLBACK_INCOMPLETE_NOTICE),
            ),
            (
                DriverRunResult::Exited(-1),
                modes::driver_failed_code_notice(-1),
            ),
            (
                DriverRunResult::Exited(411),
                modes::driver_failed_notice(411),
            ),
            (DriverRunResult::Exited(1223), tr(DRIVER_CANCELLED_NOTICE)),
            (DriverRunResult::Cancelled, tr(DRIVER_CANCELLED_NOTICE)),
            (DriverRunResult::Timeout, tr(DRIVER_TIMEOUT_NOTICE)),
            (DriverRunResult::Missing, tr(DRIVER_HELPER_MISSING_NOTICE)),
            (
                DriverRunResult::Failed("no".to_owned()),
                tr(DRIVER_FAILED_GENERIC_NOTICE),
            ),
        ];
        for (result, expected) in cases {
            let (runner, requests) = fake_runner(vec![result.clone()]);
            let mut app = start_with(facts_with(None, false, None), both(), runner);
            app.settings.driver_offer_done = true;
            app.state.dismiss_notification();
            app.start_driver_install();
            wait_idle(&mut app);
            assert_eq!(
                app.state.notification.as_deref(),
                Some(expected.as_str()),
                "{result:?}"
            );
            let seen = requests.lock().expect("requests");
            assert_eq!(seen.len(), 1, "{result:?}");
            assert_eq!(
                seen[0],
                DriverHelperRequest {
                    verb: DriverHelperVerb::Install,
                    elevation: DriverElevation::Elevated
                },
                "{result:?}"
            );
            assert_eq!(seen[0].arguments(), "install");
        }
    }

    #[test]
    fn remove_runs_the_dry_run_unelevated_then_removes_elevated_and_sets_the_declined_state() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (runner, requests) =
            fake_runner(vec![DriverRunResult::Exited(0), DriverRunResult::Exited(0)]);
        let mut app = start_with(
            facts_with(Some(DriverState::Working), false, None),
            both(),
            runner,
        );
        app.set_audio_mode(AudioMode::FxsoundCrossfx);
        app.state.dismiss_notification();
        app.start_driver_remove();
        wait_idle(&mut app);
        let seen = requests.lock().expect("requests");
        assert_eq!(
            *seen,
            vec![
                DriverHelperRequest {
                    verb: DriverHelperVerb::RemoveDryRun,
                    elevation: DriverElevation::Unelevated
                },
                DriverHelperRequest {
                    verb: DriverHelperVerb::Remove,
                    elevation: DriverElevation::Elevated
                }
            ]
        );
        assert_eq!(seen[0].arguments(), "remove --dry-run");
        assert_eq!(seen[1].arguments(), "remove");
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_REMOVED_NOTICE).as_str())
        );
        assert!(app.settings.driver_offer_done);
        assert_eq!(app.settings.audio_mode, AudioMode::Auto);
        // The next resolution after the explicit removal does not raise the loss notice N4.
        app.state.dismiss_notification();
        app.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::Auto,
            &facts_with(None, false, None),
        )));
        assert!(
            app.state.notification.is_none(),
            "the explicit removal must not raise N4: {:?}",
            app.state.notification
        );
        assert!(!app.modes_pane().driver_remove_available);
    }

    #[test]
    fn remove_dry_run_exit_four_asks_and_leaves_the_device_by_default() {
        if !PLATFORM.audio_modes {
            return;
        }
        // No: no elevated call; the device stays and the notice says nothing was removed.
        let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(4)]);
        let mut app = start_with(
            facts_with(Some(DriverState::Working), false, None),
            both(),
            runner,
        );
        app.state.dismiss_notification();
        app.start_driver_remove();
        wait_idle(&mut app);
        assert_eq!(requests.lock().expect("requests").len(), 1);
        assert_eq!(app.take_driver_prompt(), Some(DriverPrompt::RemoveShared));
        app.decline_shared_driver_removal();
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_SHARED_LEFT_NOTICE).as_str())
        );
        assert_eq!(
            app.audio_mode.as_ref().and_then(|r| r.effective),
            Some(Entry::FxsoundCrossfx)
        );

        // Yes: the elevated remove follows the user's answer.
        let (runner, requests) =
            fake_runner(vec![DriverRunResult::Exited(4), DriverRunResult::Exited(0)]);
        let mut app = start_with(
            facts_with(Some(DriverState::Working), false, None),
            both(),
            runner,
        );
        app.state.dismiss_notification();
        app.start_driver_remove();
        wait_idle(&mut app);
        assert_eq!(app.take_driver_prompt(), Some(DriverPrompt::RemoveShared));
        app.confirm_shared_driver_removal();
        wait_idle(&mut app);
        let seen = requests.lock().expect("requests");
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].verb, DriverHelperVerb::Remove);
        assert_eq!(seen[1].elevation, DriverElevation::Elevated);
    }

    #[test]
    fn original_protected_and_other_protected_refuse_before_any_helper_run() {
        if !PLATFORM.audio_modes {
            return;
        }
        for (facts, verb, expected) in [
            (
                facts_with(Some(DriverState::Working), true, None),
                DriverSetupVerbForTest::Remove,
                tr(DRIVER_ORIGINAL_PROTECTED_NOTICE),
            ),
            (
                facts_with(None, false, None),
                DriverSetupVerbForTest::Remove,
                tr(DRIVER_NOTHING_TO_REMOVE_NOTICE),
            ),
            (
                facts_with(None, true, None),
                DriverSetupVerbForTest::Install,
                tr(DRIVER_ORIGINAL_PROTECTED_NOTICE),
            ),
            (
                facts_with(None, false, Some(DriverState::Working)),
                DriverSetupVerbForTest::Install,
                tr(DRIVER_OTHER_PRESENT_NOTICE),
            ),
        ] {
            let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
            let mut app = start_with(facts, both(), runner);
            app.state.dismiss_notification();
            match verb {
                DriverSetupVerbForTest::Remove => app.start_driver_remove(),
                DriverSetupVerbForTest::Install => app.start_driver_install(),
            }
            wait_idle(&mut app);
            assert_eq!(app.state.notification.as_deref(), Some(expected.as_str()));
            assert!(requests.lock().expect("requests").is_empty());
        }
    }

    #[derive(Clone, Copy)]
    enum DriverSetupVerbForTest {
        Install,
        Remove,
    }

    #[test]
    fn a_running_original_fxsound_blocks_install_and_remove_even_without_its_product() {
        if !PLATFORM.audio_modes {
            return;
        }
        for (facts, verb) in [
            (
                facts_with(None, false, None),
                DriverSetupVerbForTest::Install,
            ),
            (
                facts_with(Some(DriverState::Working), false, None),
                DriverSetupVerbForTest::Remove,
            ),
        ] {
            let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
            let mut app = start_with(facts, both(), runner);
            app.engine = Some(AudioLink::Fake(FakeEngine::new()));
            app.state.power = true;
            assert!(!app.original_fxsound_running());
            app.receive(AudioToUi::Warning {
                direction: Some(DeviceDirection::Output),
                message: tr(crossfx_audio::ORIGINAL_FXSOUND_RUNNING),
            });
            assert!(
                app.original_fxsound_running(),
                "the engine's warning marks the original as running"
            );
            app.state.dismiss_notification();
            match verb {
                DriverSetupVerbForTest::Install => app.start_driver_install(),
                DriverSetupVerbForTest::Remove => app.start_driver_remove(),
            }
            wait_idle(&mut app);
            assert_eq!(
                app.state.notification.as_deref(),
                Some(tr(DRIVER_ORIGINAL_PROTECTED_NOTICE).as_str())
            );
            assert!(
                requests.lock().expect("requests").is_empty(),
                "the original running must block before any helper request"
            );
        }
    }

    #[test]
    fn a_running_original_process_blocks_actions_with_power_off_and_without_its_product() {
        if !PLATFORM.audio_modes {
            return;
        }
        // Power is off and the output lane has no warning: the process check alone must block
        // both install and removal, and hide the pane's Install driver action (1.2.1).
        for (facts, verb) in [
            (
                facts_with(None, false, None),
                DriverSetupVerbForTest::Install,
            ),
            (
                facts_with(Some(DriverState::Working), false, None),
                DriverSetupVerbForTest::Remove,
            ),
        ] {
            let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
            let mut app = start_with(facts, both(), runner);
            app.state.power = false;
            assert!(!app.original_fxsound_running());
            app.set_fxsound_process_running_for_tests(true);
            app.state.dismiss_notification();
            assert!(app.driver_original_running());
            let pane = app.modes_pane();
            assert!(pane.original_running);
            assert!(!pane.driver_install_available);
            assert!(!pane.driver_remove_available);
            assert_eq!(pane.action(Entry::FxsoundCrossfx, false), None);
            let expects_install = matches!(verb, DriverSetupVerbForTest::Install);
            match verb {
                DriverSetupVerbForTest::Install => app.start_driver_install(),
                DriverSetupVerbForTest::Remove => app.start_driver_remove(),
            }
            wait_idle(&mut app);
            assert_eq!(
                app.state.notification.as_deref(),
                Some(tr(DRIVER_ORIGINAL_PROTECTED_NOTICE).as_str())
            );
            assert!(requests.lock().expect("requests").is_empty());
            // Stopping the process clears the block.
            app.set_fxsound_process_running_for_tests(false);
            assert!(!app.driver_original_running());
            let pane = app.modes_pane();
            assert!(!pane.original_running);
            assert_eq!(pane.driver_install_available, expects_install);
        }
    }

    #[test]
    fn only_one_helper_run_at_a_time_and_busy_state() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (entered_tx, entered_rx) = crossbeam_channel::unbounded();
        let (release_tx, release_rx) = crossbeam_channel::bounded::<()>(1);
        let count = Arc::new(Mutex::new(0usize));
        let count2 = Arc::clone(&count);
        let runner = move |_request: DriverHelperRequest| {
            entered_tx.send(()).expect("entered");
            let _ = release_rx.recv();
            *count2.lock().expect("count") += 1;
            DriverRunResult::Exited(0)
        };
        let mut app = App::headless_for_tests();
        app.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        app.set_window_shown(true);
        app.serve_driver_setup_with(both(), Waker::new());
        app.set_driver_runner_for_tests(runner);
        app.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::Auto,
            &facts_with(None, false, None),
        )));
        app.start_driver_install();
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("started");
        assert!(app.driver_busy());
        assert!(app.modes_pane().driver_busy);
        app.start_driver_install();
        app.start_driver_remove();
        release_tx.send(()).expect("release");
        wait_idle(&mut app);
        assert!(!app.driver_busy());
        assert_eq!(*count.lock().expect("count"), 1);
    }

    #[test]
    fn a_removal_from_the_window_raises_no_loss_notice_while_its_helper_runs() {
        if !PLATFORM.audio_modes {
            return;
        }
        for choice in [AudioMode::Auto, AudioMode::FxsoundCrossfx] {
            let (entered_tx, entered_rx) = crossbeam_channel::unbounded();
            let (release_tx, release_rx) = crossbeam_channel::bounded::<()>(1);
            let runner = move |request: DriverHelperRequest| {
                if request.verb == DriverHelperVerb::Remove {
                    entered_tx.send(()).expect("entered");
                    let _ = release_rx.recv();
                }
                DriverRunResult::Exited(0)
            };
            let with_driver = facts_with(Some(DriverState::Working), false, None);
            let without_driver = facts_with(None, false, None);
            let mut app = start_with(with_driver, both(), runner);
            app.settings.audio_mode = choice.clone();
            app.receive(AudioToUi::AudioMode(resolve(&choice, &with_driver)));
            app.state.dismiss_notification();
            app.start_driver_remove();
            let deadline = Instant::now() + Duration::from_secs(5);
            while entered_rx.try_recv().is_err() {
                assert!(Instant::now() < deadline, "the removal did not start");
                std::thread::sleep(Duration::from_millis(2));
                app.poll_audio_at(Instant::now());
            }
            // The device is gone while the helper still works: neither N4 nor N7.
            app.receive(AudioToUi::AudioMode(resolve(&choice, &without_driver)));
            assert_eq!(app.state.notification, None, "{choice:?}");
            release_tx.send(()).expect("release");
            wait_idle(&mut app);
            assert_eq!(
                app.state.notification.as_deref(),
                Some(tr(DRIVER_REMOVED_NOTICE).as_str())
            );
            // The loss was seen already, so nothing is left armed: a driver installed later and
            // lost by itself is said.
            assert!(!app.driver_setup.quiet_loss, "{choice:?}");
            app.receive(AudioToUi::AudioMode(resolve(
                &AudioMode::Auto,
                &with_driver,
            )));
            app.state.dismiss_notification();
            app.receive(AudioToUi::AudioMode(resolve(
                &AudioMode::Auto,
                &without_driver,
            )));
            assert!(app.state.notification.is_some(), "{choice:?}");
        }
    }

    #[test]
    fn offer_appears_once_after_the_original_fxsound_is_removed_with_its_button() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (runner, _requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
        let mut app = App::headless_for_tests();
        app.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        app.set_window_shown(true);
        app.serve_driver_setup_with(both(), Waker::new());
        app.set_driver_runner_for_tests(runner);
        // The original FxSound is installed (entry 4 sees its driver): remembered, no offer.
        let mut facts = facts_with(None, true, None);
        facts.other_driver = Some(DriverState::Working);
        let with_original = resolve(&AudioMode::Auto, &facts);
        app.receive(AudioToUi::AudioMode(with_original));
        assert!(app.settings.seen_external_fxsound);
        assert!(!app.driver_offer_due());
        assert!(
            app.state.notification.is_none()
                || app.state.notice_link != Some(NoticeLink::InstallDriver)
        );

        // The original is removed and no FxSound driver is installed: the offer appears.
        let without_driver = resolve(&AudioMode::Auto, &facts_with(None, false, None));
        app.receive(AudioToUi::AudioMode(without_driver));
        assert!(app.settings.driver_offer_done);
        assert_eq!(app.state.notice_link, Some(NoticeLink::InstallDriver));
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_OFFER_NOTICE).as_str())
        );
        assert_eq!(NoticeLink::InstallDriver.label(), tr("Install driver"));
        // Once only: another resolution does not raise it again.
        app.state.dismiss_notification();
        app.driver_setup.quiet_loss = true;
        app.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::Auto,
            &facts_with(None, false, None),
        )));
        assert!(app.state.notification.is_none());

        // The offer's button installs the driver.
        app.handle(&[crossfx_ui::UiAction::OpenNoticeLink(
            NoticeLink::InstallDriver,
        )]);
        wait_idle(&mut app);
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_INSTALLED_NOTICE).as_str())
        );
        assert!(!app.settings.driver_offer_done);
        assert!(!app.settings.seen_external_fxsound);
    }

    #[test]
    fn the_offer_waits_for_the_window_when_the_start_is_hidden() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (runner, _requests) = fake_runner(vec![]);
        let mut app = App::headless_for_tests();
        app.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        app.serve_driver_setup_with(both(), Waker::new());
        app.set_driver_runner_for_tests(runner);
        // Hidden: the original is seen, then gone.
        let mut facts = facts_with(None, true, None);
        facts.other_driver = Some(DriverState::Working);
        app.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &facts)));
        app.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::Auto,
            &facts_with(None, false, None),
        )));
        // The toast was refused by the hidden notifier and the window has not shown it: the offer
        // is not persisted yet, so a run that exits before showing it offers again next time.
        assert!(!app.settings.driver_offer_done);
        assert!(
            app.state.notice_link != Some(NoticeLink::InstallDriver),
            "nothing is shown while the window is out of sight"
        );
        assert!(
            app.driver
                .for_the_window
                .iter()
                .any(|kept| kept.link == Some(NoticeLink::InstallDriver)),
            "the offer waits for the window"
        );
        // The window comes into sight: the offer stands with its button and counts as delivered.
        app.set_window_shown(true);
        app.poll_audio_at(Instant::now());
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_OFFER_NOTICE).as_str())
        );
        assert_eq!(app.state.notice_link, Some(NoticeLink::InstallDriver));
        assert!(app.settings.driver_offer_done);
    }

    #[test]
    fn dry_run_and_remove_map_their_refusals_and_failures_to_notices() {
        if !PLATFORM.audio_modes {
            return;
        }
        let dry_cases = [
            (
                DriverRunResult::Exited(3),
                tr(DRIVER_ORIGINAL_PROTECTED_NOTICE),
            ),
            (
                DriverRunResult::Exited(9),
                tr(DRIVER_ORIGINAL_PROTECTED_NOTICE),
            ),
            (
                DriverRunResult::Exited(2),
                tr(DRIVER_NOTHING_TO_REMOVE_NOTICE),
            ),
            (
                DriverRunResult::Exited(15),
                tr(DRIVER_UNATTENDED_LEFT_NOTICE),
            ),
            (DriverRunResult::Exited(7), tr(DRIVER_DISABLED_NOTICE)),
            (DriverRunResult::Exited(10), tr(DRIVER_REFUSED_NOTICE)),
            (DriverRunResult::Exited(11), tr(DRIVER_WRONG_ARCH_NOTICE)),
            (DriverRunResult::Exited(13), tr(DRIVER_TIME_LIMIT_NOTICE)),
            (DriverRunResult::Exited(20), tr(DRIVER_FAILED_REMOVE_NOTICE)),
            (
                DriverRunResult::Exited(21),
                tr(DRIVER_ROLLBACK_INCOMPLETE_NOTICE),
            ),
            (DriverRunResult::Exited(12), modes::driver_failed_notice(12)),
            (
                DriverRunResult::Exited(-1),
                modes::driver_failed_code_notice(-1),
            ),
            (DriverRunResult::Cancelled, tr(DRIVER_CANCELLED_NOTICE)),
            (DriverRunResult::Exited(1223), tr(DRIVER_CANCELLED_NOTICE)),
            (DriverRunResult::Timeout, tr(DRIVER_TIMEOUT_NOTICE)),
            (DriverRunResult::Missing, tr(DRIVER_HELPER_MISSING_NOTICE)),
            (
                DriverRunResult::Failed("no".to_owned()),
                tr(DRIVER_FAILED_GENERIC_NOTICE),
            ),
        ];
        for (result, expected) in dry_cases {
            let (runner, requests) = fake_runner(vec![result.clone()]);
            let mut app = start_with(
                facts_with(Some(DriverState::Working), false, None),
                both(),
                runner,
            );
            app.state.dismiss_notification();
            app.start_driver_remove();
            wait_idle(&mut app);
            assert_eq!(
                app.state.notification.as_deref(),
                Some(expected.as_str()),
                "{result:?}"
            );
            assert_eq!(requests.lock().expect("requests").len(), 1, "{result:?}");
            assert_eq!(app.take_driver_prompt(), None);
        }
        let remove_cases = [
            (
                DriverRunResult::Exited(30),
                tr(DRIVER_RESTART_REMOVE_NOTICE),
            ),
            (
                DriverRunResult::Exited(411),
                modes::driver_failed_notice(411),
            ),
            (
                DriverRunResult::Exited(2),
                tr(DRIVER_NOTHING_TO_REMOVE_NOTICE),
            ),
            (
                DriverRunResult::Exited(3),
                tr(DRIVER_ORIGINAL_PROTECTED_NOTICE),
            ),
            (
                DriverRunResult::Exited(9),
                tr(DRIVER_ORIGINAL_PROTECTED_NOTICE),
            ),
            (DriverRunResult::Exited(4), tr(DRIVER_SHARED_LEFT_NOTICE)),
            (
                DriverRunResult::Exited(15),
                tr(DRIVER_UNATTENDED_LEFT_NOTICE),
            ),
            (DriverRunResult::Exited(5), tr(DRIVER_OTHER_PRESENT_NOTICE)),
            (DriverRunResult::Exited(6), tr(DRIVER_OTHER_PRESENT_NOTICE)),
            (DriverRunResult::Exited(7), tr(DRIVER_DISABLED_NOTICE)),
            (DriverRunResult::Exited(10), tr(DRIVER_REFUSED_NOTICE)),
            (DriverRunResult::Exited(11), tr(DRIVER_WRONG_ARCH_NOTICE)),
            (DriverRunResult::Exited(13), tr(DRIVER_TIME_LIMIT_NOTICE)),
            (DriverRunResult::Exited(20), tr(DRIVER_FAILED_REMOVE_NOTICE)),
            (
                DriverRunResult::Exited(21),
                tr(DRIVER_ROLLBACK_INCOMPLETE_NOTICE),
            ),
            (
                DriverRunResult::Exited(-1),
                modes::driver_failed_code_notice(-1),
            ),
            (DriverRunResult::Exited(1223), tr(DRIVER_CANCELLED_NOTICE)),
            (DriverRunResult::Cancelled, tr(DRIVER_CANCELLED_NOTICE)),
            (DriverRunResult::Timeout, tr(DRIVER_TIMEOUT_NOTICE)),
            (DriverRunResult::Missing, tr(DRIVER_HELPER_MISSING_NOTICE)),
            (
                DriverRunResult::Failed("no".to_owned()),
                tr(DRIVER_FAILED_GENERIC_NOTICE),
            ),
        ];
        for (result, expected) in remove_cases {
            let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0), result.clone()]);
            let mut app = start_with(
                facts_with(Some(DriverState::Working), false, None),
                both(),
                runner,
            );
            app.state.dismiss_notification();
            app.start_driver_remove();
            wait_idle(&mut app);
            assert_eq!(
                app.state.notification.as_deref(),
                Some(expected.as_str()),
                "{result:?}"
            );
            let seen = requests.lock().expect("requests");
            assert_eq!(seen.len(), 2, "{result:?}");
            assert_eq!(seen[1].verb, DriverHelperVerb::Remove, "{result:?}");
        }
    }

    #[test]
    fn offer_is_not_due_where_a_driver_cannot_be_installed_or_is_unwanted() {
        if !PLATFORM.audio_modes {
            return;
        }
        let cases: Vec<(&str, ModeFacts, DriverSetupAvailability)> = vec![
            (
                "arm64",
                {
                    let mut facts = facts_with(None, false, None);
                    facts.crossfx_driver.arm64 = true;
                    facts
                },
                both(),
            ),
            ("original installed", facts_with(None, true, None), both()),
            (
                "another program's driver",
                facts_with(None, false, Some(DriverState::Working)),
                both(),
            ),
            (
                "a devnode is already there",
                facts_with(Some(DriverState::Working), false, None),
                both(),
            ),
            (
                "restart pending",
                {
                    let mut facts = facts_with(None, false, None);
                    facts.crossfx_driver.restart_pending = true;
                    facts
                },
                both(),
            ),
            (
                "the zip edition",
                {
                    let mut facts = facts_with(None, false, None);
                    facts.crossfx_driver.edition = Edition::Zip;
                    facts
                },
                both(),
            ),
            (
                "the installer carried no driver",
                {
                    let mut facts = facts_with(None, false, None);
                    facts.crossfx_driver.bundled = false;
                    facts
                },
                both(),
            ),
            (
                "the package files are missing",
                facts_with(None, false, None),
                DriverSetupAvailability {
                    helper_present: true,
                    package_present: false,
                },
            ),
            (
                "the helper is missing",
                facts_with(None, false, None),
                DriverSetupAvailability {
                    helper_present: false,
                    package_present: true,
                },
            ),
        ];
        for (what, facts, availability) in cases {
            let (runner, _requests) = fake_runner(vec![]);
            let mut app = App::headless_for_tests();
            app.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
            app.settings.seen_external_fxsound = true;
            app.settings.driver_offer_done = false;
            app.set_window_shown(true);
            app.serve_driver_setup_with(availability, Waker::new());
            app.set_driver_runner_for_tests(runner);
            app.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &facts)));
            assert!(!app.driver_offer_due(), "{what}");
            assert!(
                app.state.notice_link != Some(NoticeLink::InstallDriver),
                "{what}"
            );
            // No external driver observed: there is nothing to offer even when installable.
            let (runner, _requests) = fake_runner(vec![]);
            let mut never = App::headless_for_tests();
            never.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
            never.set_window_shown(true);
            never.serve_driver_setup_with(both(), Waker::new());
            never.set_driver_runner_for_tests(runner);
            never.receive(AudioToUi::AudioMode(resolve(
                &AudioMode::Auto,
                &facts_with(None, false, None),
            )));
            assert!(!never.settings.seen_external_fxsound);
            assert!(!never.driver_offer_due());
        }
    }

    #[test]
    fn no_offer_for_installer_declined_arm64_original_other_or_no_local_package() {
        if !PLATFORM.audio_modes {
            return;
        }
        // Installer declined: first resolution without a driver and without having seen another
        // driver settles the offer for good.
        let (runner, _requests) = fake_runner(vec![]);
        let mut declined = App::headless_for_tests();
        declined.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        declined.set_window_shown(true);
        declined.serve_driver_setup_with(both(), Waker::new());
        declined.set_driver_runner_for_tests(runner);
        declined.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::Auto,
            &facts_with(None, false, None),
        )));
        assert!(declined.settings.driver_offer_done);
        assert!(!declined.driver_offer_due());
        declined.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::Auto,
            &facts_with(None, true, Some(DriverState::Working)),
        )));
        declined.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::Auto,
            &facts_with(None, false, None),
        )));
        assert!(!declined.driver_offer_due());
        assert!(declined.settings.seen_external_fxsound);

        // The helper's FxvadDeclined marker also settles it.
        let mut marked = App::headless_for_tests();
        marked.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        marked.settings.seen_external_fxsound = true;
        marked.set_window_shown(true);
        marked.serve_driver_setup_with(both(), Waker::new());
        let mut facts = facts_with(None, false, None);
        facts.crossfx_driver.declined = true;
        marked.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &facts)));
        assert!(marked.settings.driver_offer_done);
        assert!(!marked.driver_offer_due());
    }

    #[test]
    fn local_install_availability_and_selector_flags_follow_the_facts() {
        if !PLATFORM.audio_modes {
            return;
        }
        // Upgrade from the original gone: not installed, files present -> install driver button.
        let (runner, _requests) = fake_runner(vec![]);
        let app = start_with(facts_with(None, false, None), both(), runner);
        let pane = app.modes_pane();
        assert!(pane.driver_install_available);
        assert_eq!(
            pane.action(Entry::FxsoundCrossfx, false),
            Some(NoticeLink::InstallDriver)
        );
        assert!(!pane.remove_driver_available(Entry::FxsoundCrossfx));

        // Driver working: remove driver button, no install button.
        let (runner, _requests) = fake_runner(vec![]);
        let app = start_with(
            facts_with(Some(DriverState::Working), false, None),
            both(),
            runner,
        );
        let pane = app.modes_pane();
        assert!(!pane.driver_install_available);
        assert_eq!(pane.action(Entry::FxsoundCrossfx, false), None);
        assert!(pane.remove_driver_available(Entry::FxsoundCrossfx));
        assert_eq!(
            app.driver_install_link(Edition::Setup),
            NoticeLink::CrossfxSetup
        );

        // Without the local package the old setup link behavior is kept.
        let (runner, _requests) = fake_runner(vec![]);
        let app = start_with(
            facts_with(None, false, None),
            DriverSetupAvailability {
                helper_present: true,
                package_present: false,
            },
            runner,
        );
        let pane = app.modes_pane();
        assert!(!pane.driver_install_available);
        assert_eq!(
            pane.action(Entry::FxsoundCrossfx, false),
            Some(NoticeLink::CrossfxSetup)
        );

        // The original installed or another program's driver: no install button and no local link.
        let (runner, _requests) = fake_runner(vec![]);
        let app = start_with(facts_with(None, true, None), both(), runner);
        assert!(!app.modes_pane().driver_install_available);
        assert_eq!(
            app.driver_install_link(Edition::Setup),
            NoticeLink::CrossfxSetup
        );

        // ARM64 keeps its reason and no install button.
        let (runner, _requests) = fake_runner(vec![]);
        let mut arm_facts = facts_with(None, false, None);
        arm_facts.crossfx_driver.arm64 = true;
        let app = start_with(arm_facts, both(), runner);
        assert!(!app.modes_pane().driver_install_available);
    }

    #[test]
    fn install_success_changes_a_saved_other_fxsound_mode_to_automatic() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (runner, _requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
        let mut app = start_with(facts_with(None, false, None), both(), runner);
        app.set_audio_mode(AudioMode::FxsoundOther);
        app.state.dismiss_notification();
        app.start_driver_install();
        wait_idle(&mut app);
        assert_eq!(app.settings.audio_mode, AudioMode::Auto);
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_INSTALLED_NOTICE).as_str())
        );
    }

    #[test]
    fn settings_action_install_driver_reaches_the_helper() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
        let mut app = start_with(facts_with(None, false, None), both(), runner);
        let mut state = app.settings_state();
        app.handle_settings(&SettingsAction::InstallDriver, &mut state);
        wait_idle(&mut app);
        assert_eq!(requests.lock().expect("requests").len(), 1);
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_INSTALLED_NOTICE).as_str())
        );
    }

    struct Accept(crossbeam_channel::Sender<Message>);

    impl Sink for Accept {
        fn deliver(&mut self, message: &Message, _replaces: Option<u32>) -> Option<u32> {
            let _ = self.0.send(message.clone());
            Some(1)
        }
    }

    fn offer_facts() -> (ModeFacts, ModeFacts) {
        let mut original = facts_with(None, true, None);
        original.other_driver = Some(DriverState::Working);
        (original, facts_with(None, false, None))
    }

    #[test]
    fn offer_is_settled_only_by_delivery_and_never_toasts_over_a_crash() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (original, gone) = offer_facts();

        // An accepted desktop toast counts as delivery, even before the window is shown.
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut toasted = App::headless_for_tests();
        toasted.notifier = Notifier::with_sink(false, Accept(tx));
        toasted.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        toasted.serve_driver_setup_with(both(), Waker::new());
        toasted.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &original)));
        toasted.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &gone)));
        assert!(toasted.settings.driver_offer_done);
        let message = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the accepted offer toast");
        assert_eq!(message.body, tr(DRIVER_OFFER_NOTICE));
        assert!(
            toasted.driver.for_the_window.iter().any(|kept| {
                kept.link == Some(NoticeLink::InstallDriver) && kept.on_shown.is_some()
            }),
            "the window copy still waits for sight"
        );

        // After the crash toast (N11) the offer never replaces it; nothing is delivered, so it
        // is not settled and waits for the window.
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut crashed = App::headless_for_tests();
        crashed.notifier = Notifier::with_sink(false, Accept(tx));
        crashed.driver.crash_toasted = true;
        crashed.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        crashed.serve_driver_setup_with(both(), Waker::new());
        crashed.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &original)));
        crashed.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &gone)));
        assert!(!crashed.settings.driver_offer_done);
        assert!(
            rx.try_recv().is_err(),
            "no toast may replace the crash toast"
        );
        assert!(
            crashed
                .driver
                .for_the_window
                .iter()
                .any(|kept| kept.link == Some(NoticeLink::InstallDriver)),
            "the offer waits for the window"
        );

        // Clicking its button settles it even when the administrator prompt is cancelled, and
        // drops a still-queued hidden copy so the settled offer never appears later.
        let (runner, requests) = fake_runner(vec![DriverRunResult::Cancelled]);
        let mut clicked = App::headless_for_tests();
        clicked.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        clicked.serve_driver_setup_with(both(), Waker::new());
        clicked.set_driver_runner_for_tests(runner);
        clicked.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &original)));
        clicked.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &gone)));
        assert!(!clicked.settings.driver_offer_done);
        clicked.handle(&[crossfx_ui::UiAction::OpenNoticeLink(
            NoticeLink::InstallDriver,
        )]);
        assert!(clicked.settings.driver_offer_done);
        assert!(
            clicked
                .driver
                .for_the_window
                .iter()
                .all(|kept| kept.on_shown != Some(super::super::driver::OnShown::DriverOffer)),
            "a clicked offer leaves no queued copy"
        );
        wait_idle(&mut clicked);
        assert_eq!(requests.lock().expect("requests").len(), 1);
        assert_eq!(
            clicked.state.notification.as_deref(),
            Some(tr(DRIVER_CANCELLED_NOTICE).as_str())
        );
    }

    #[test]
    fn a_queued_offer_is_dropped_when_the_driver_appears_or_an_install_outside_the_click_succeeds()
    {
        if !PLATFORM.audio_modes {
            return;
        }
        let (original, gone) = offer_facts();
        let queued = |app: &App| {
            app.driver
                .for_the_window
                .iter()
                .any(|kept| kept.on_shown == Some(super::super::driver::OnShown::DriverOffer))
        };

        // CrossFX's own devnode appears while the offer still waits for the hidden window.
        let (runner, _requests) = fake_runner(vec![]);
        let mut app = App::headless_for_tests();
        app.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        app.serve_driver_setup_with(both(), Waker::new());
        app.set_driver_runner_for_tests(runner);
        app.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &original)));
        app.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &gone)));
        assert!(!app.settings.driver_offer_done);
        assert!(queued(&app), "the hidden offer is queued for the window");
        app.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::Auto,
            &facts_with(Some(DriverState::Working), false, None),
        )));
        assert!(
            !queued(&app),
            "the stale offer is removed when the devnode appears"
        );
        app.set_window_shown(true);
        app.poll_audio_at(Instant::now());
        assert_ne!(app.state.notice_link, Some(NoticeLink::InstallDriver));

        // An install started outside the offer's button (the settings action) succeeds: the
        // queued offer must not come up afterwards.
        let (runner, _requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
        let mut app = App::headless_for_tests();
        app.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        app.serve_driver_setup_with(both(), Waker::new());
        app.set_driver_runner_for_tests(runner);
        app.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &original)));
        app.receive(AudioToUi::AudioMode(resolve(&AudioMode::Auto, &gone)));
        assert!(queued(&app), "the hidden offer is queued for the window");
        app.start_driver_install();
        wait_idle(&mut app);
        assert!(
            !queued(&app),
            "a successful install clears the queued offer without the click"
        );
        app.state.dismiss_notification();
        app.set_window_shown(true);
        app.poll_audio_at(Instant::now());
        assert_ne!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_OFFER_NOTICE).as_str())
        );
    }

    #[test]
    fn install_and_remove_prechecks_refuse_missing_files_and_unattended_sessions() {
        if !PLATFORM.audio_modes {
            return;
        }
        let cases = [
            (
                DriverSetupAvailability {
                    helper_present: false,
                    package_present: true,
                },
                tr(DRIVER_HELPER_MISSING_NOTICE),
            ),
            (
                DriverSetupAvailability {
                    helper_present: true,
                    package_present: false,
                },
                tr(DRIVER_PACKAGE_DAMAGED_NOTICE),
            ),
        ];
        for (availability, expected) in cases {
            let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
            let mut app = start_with(facts_with(None, false, None), availability, runner);
            app.state.dismiss_notification();
            app.start_driver_install();
            wait_idle(&mut app);
            assert_eq!(app.state.notification.as_deref(), Some(expected.as_str()));
            assert!(requests.lock().expect("requests").is_empty());
            assert!(!app.driver_busy());
        }

        // Remove needs only the helper.
        let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
        let mut app = start_with(
            facts_with(Some(DriverState::Working), false, None),
            DriverSetupAvailability {
                helper_present: false,
                package_present: true,
            },
            runner,
        );
        app.state.dismiss_notification();
        app.start_driver_remove();
        wait_idle(&mut app);
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_HELPER_MISSING_NOTICE).as_str())
        );
        assert!(requests.lock().expect("requests").is_empty());

        // Outside the console session or in another user's session the app refuses before any
        // helper: the unattended notice, no question, no run, and no Remove driver button.
        for facts in [
            {
                let mut facts = facts_with(Some(DriverState::Working), false, None);
                facts.outside_console = true;
                facts
            },
            facts_with(Some(DriverState::HeldElsewhere), false, None),
        ] {
            let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
            let mut app = start_with(facts, both(), runner);
            assert!(!app.modes_pane().driver_remove_available);
            app.state.dismiss_notification();
            app.start_driver_remove();
            wait_idle(&mut app);
            assert_eq!(
                app.state.notification.as_deref(),
                Some(tr(DRIVER_UNATTENDED_LEFT_NOTICE).as_str())
            );
            assert!(requests.lock().expect("requests").is_empty());
            assert_eq!(app.take_driver_prompt(), None);
        }
    }

    fn start_with_engine(
        facts: ModeFacts,
        runner: impl Fn(DriverHelperRequest) -> DriverRunResult + Send + Sync + 'static,
    ) -> (App, FakeEngine) {
        let engine = FakeEngine::new();
        let mut app = App::headless_for_tests();
        app.engine = Some(AudioLink::Fake(engine.clone()));
        app.settings.audio_mode_notice = Some(UpgradeNotice::Checked);
        app.state.power = true;
        app.set_window_shown(true);
        app.serve_driver_setup_with(both(), Waker::new());
        app.set_driver_runner_for_tests(runner);
        app.receive(AudioToUi::AudioMode(resolve(
            &AudioMode::FxsoundCrossfx,
            &facts,
        )));
        app.state.dismiss_notification();
        let _ = engine.take_sent();
        (app, engine)
    }

    fn poll_until(app: &mut App, mut condition: impl FnMut(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition(app) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
            app.poll_audio_at(Instant::now());
        }
        assert!(condition(app), "the condition was not reached");
    }

    #[test]
    fn removal_waits_for_the_hand_back_ack_before_starting_and_restores_the_default_after() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (runner, requests) =
            fake_runner(vec![DriverRunResult::Exited(0), DriverRunResult::Exited(0)]);
        let (mut app, engine) =
            start_with_engine(facts_with(Some(DriverState::Working), false, None), runner);
        app.start_driver_remove();
        poll_until(&mut app, |app| {
            app.driver_setup.running.is_none() && app.driver_setup.awaiting_handback.is_some()
        });
        // The dry run is done; the elevated removal must wait for the engine's acknowledgement.
        assert_eq!(requests.lock().expect("requests").len(), 1);
        assert!(
            app.driver_busy(),
            "the pane stays disabled during the hand-back wait"
        );
        assert_eq!(
            engine.take_sent(),
            [UiToAudio::SetAsDefault {
                direction: DeviceDirection::Output,
                want: false,
            }]
        );

        // The acknowledgement that the default is off the device starts the removal.
        engine.feed(AudioToUi::DefaultHandedBack {
            direction: DeviceDirection::Output,
            released: true,
        });
        app.poll_audio_at(Instant::now());
        wait_idle(&mut app);
        let seen = requests.lock().expect("requests");
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].verb, DriverHelperVerb::RemoveDryRun);
        assert_eq!(seen[1].verb, DriverHelperVerb::Remove);
        assert_eq!(seen[1].elevation, DriverElevation::Elevated);
        // The default went back only after the helper ended, together with the rescan.
        let sent = engine.take_sent();
        assert_eq!(
            sent[0],
            UiToAudio::SetAsDefault {
                direction: DeviceDirection::Output,
                want: true,
            },
            "{sent:?}"
        );
        assert!(
            sent.iter()
                .any(|message| matches!(message, UiToAudio::RescanDevices)),
            "{sent:?}"
        );
        assert!(!app.driver_busy());
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_REMOVED_NOTICE).as_str())
        );
    }

    #[test]
    fn a_refused_hand_back_or_its_timeout_leaves_the_driver_and_restores_crossfxs_hold() {
        if !PLATFORM.audio_modes {
            return;
        }
        // The engine says it could not give the default back: no elevated call, driver kept.
        let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
        let (mut app, engine) =
            start_with_engine(facts_with(Some(DriverState::Working), false, None), runner);
        app.start_driver_remove();
        poll_until(&mut app, |app| app.driver_setup.awaiting_handback.is_some());
        let _ = engine.take_sent();
        engine.feed(AudioToUi::DefaultHandedBack {
            direction: DeviceDirection::Output,
            released: false,
        });
        app.poll_audio_at(Instant::now());
        assert_eq!(requests.lock().expect("requests").len(), 1);
        assert!(!app.driver_busy());
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_NO_HANDBACK_NOTICE).as_str())
        );
        assert_eq!(
            engine.take_sent(),
            [UiToAudio::SetAsDefault {
                direction: DeviceDirection::Output,
                want: true,
            }]
        );

        // No acknowledgement within the time limit: fail safe exactly the same way; a late
        // acknowledgement is ignored and no second helper starts.
        let (runner, requests) = fake_runner(vec![DriverRunResult::Exited(0)]);
        let (mut app, engine) =
            start_with_engine(facts_with(Some(DriverState::Working), false, None), runner);
        app.start_driver_remove();
        poll_until(&mut app, |app| app.driver_setup.awaiting_handback.is_some());
        let _ = engine.take_sent();
        app.poll_audio_at(Instant::now() + DRIVER_HANDBACK_TIMEOUT + Duration::from_millis(10));
        assert_eq!(requests.lock().expect("requests").len(), 1);
        assert!(!app.driver_busy());
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_NO_HANDBACK_NOTICE).as_str())
        );
        assert_eq!(
            engine.take_sent(),
            [UiToAudio::SetAsDefault {
                direction: DeviceDirection::Output,
                want: true,
            }]
        );
        engine.feed(AudioToUi::DefaultHandedBack {
            direction: DeviceDirection::Output,
            released: true,
        });
        app.poll_audio_at(Instant::now());
        assert_eq!(requests.lock().expect("requests").len(), 1);
        assert!(!app.driver_busy());
    }

    #[test]
    fn a_helper_over_its_window_limit_stays_busy_and_keeps_the_default_released() {
        if !PLATFORM.audio_modes {
            return;
        }
        let (entered_tx, entered_rx) = crossbeam_channel::unbounded();
        let (release_tx, release_rx) = crossbeam_channel::bounded::<()>(1);
        let count = Arc::new(Mutex::new(0usize));
        let count2 = Arc::clone(&count);
        let runner = move |request: DriverHelperRequest| {
            if request.verb == DriverHelperVerb::RemoveDryRun {
                return DriverRunResult::Exited(0);
            }
            entered_tx.send(()).expect("entered");
            let _ = release_rx.recv();
            *count2.lock().expect("count") += 1;
            DriverRunResult::Exited(0)
        };
        let (mut app, engine) =
            start_with_engine(facts_with(Some(DriverState::Working), false, None), runner);
        app.start_driver_remove();
        poll_until(&mut app, |app| app.driver_setup.awaiting_handback.is_some());
        engine.feed(AudioToUi::DefaultHandedBack {
            direction: DeviceDirection::Output,
            released: true,
        });
        app.poll_audio_at(Instant::now());
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the elevated helper started");
        let _ = engine.take_sent();

        // The window's limit passes while the helper still runs: a timeout notice, still busy,
        // the default still handed back, and no second helper can start.
        app.poll_audio_at(Instant::now() + DRIVER_HELPER_TIMEOUT + Duration::from_millis(10));
        assert!(app.driver_busy());
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_TIMEOUT_NOTICE).as_str())
        );
        assert_eq!(*count.lock().expect("count"), 0);
        let sent = engine.take_sent();
        assert!(
            !sent
                .iter()
                .any(|message| matches!(message, UiToAudio::SetAsDefault { want: true, .. })),
            "the default must stay released while the helper may still remove the device: {sent:?}"
        );
        app.start_driver_install();
        app.start_driver_remove();
        app.confirm_shared_driver_removal();
        assert_eq!(*count.lock().expect("count"), 0);

        // The helper really ends later: its result is handled, the default comes back, and no
        // other run was ever started.
        release_tx.send(()).expect("release");
        wait_idle(&mut app);
        assert_eq!(*count.lock().expect("count"), 1);
        assert!(!app.driver_busy());
        assert_eq!(
            app.state.notification.as_deref(),
            Some(tr(DRIVER_REMOVED_NOTICE).as_str())
        );
        let sent = engine.take_sent();
        assert_eq!(
            sent[0],
            UiToAudio::SetAsDefault {
                direction: DeviceDirection::Output,
                want: true,
            },
            "{sent:?}"
        );
    }
}
