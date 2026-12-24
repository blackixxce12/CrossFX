//! The names CrossFX gives the virtual cable (Windows; `crossfx_core::cable_names`): the user's two
//! switches passed on to the engine, one notice of the new names, and the elevated helper where
//! Windows lets nobody else change them — started by the user's click alone, never by itself.

use std::sync::Arc;

use crossbeam_channel::{Receiver, TryRecvError};
use crossfx_core::UiToAudio;
use crossfx_core::cable_names::{CableNames, Lanes, Wish};
use crossfx_core::i18n::tr_args;
use crossfx_ui::dialogs::cable_names::{CableNamesPane, HelperTrouble};
use crossfx_ui::state::{CABLE_NAMED, NoticeLink};

use super::App;
use super::driver::OnShown;
use super::driver_setup::DriverRunResult;
use super::words::Words;

/// How long the helper is waited for before the log says so; it has a limit of its own.
#[cfg(windows)]
const HELPER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);

/// Runs the helper with these arguments: the machine's own, or a test's.
type Runner = Arc<dyn Fn(&str) -> DriverRunResult + Send + Sync>;

/// What the application knows of the names.
pub(super) struct CableNaming {
    names: CableNames,
    running: Option<Receiver<DriverRunResult>>,
    trouble: Option<HelperTrouble>,
    /// The notice was raised in this run, seen or not.
    raised: bool,
    runner: Runner,
}

impl Default for CableNaming {
    fn default() -> Self {
        Self::with(run_helper)
    }
}

impl CableNaming {
    fn with(runner: impl Fn(&str) -> DriverRunResult + Send + Sync + 'static) -> Self {
        Self {
            names: CableNames::default(),
            running: None,
            trouble: None,
            raised: false,
            runner: Arc::new(runner),
        }
    }

    /// One that starts no program.
    pub(super) fn for_tests() -> Self {
        Self::with(|_| DriverRunResult::Missing)
    }
}

/// `crossfx-driver-setup.exe cable-names`' arguments for `wish`, `lanes` being what the engine says
/// is to have CrossFX's names ([`CableNames::lanes`]): the helper puts back what it is not given.
fn helper_arguments(lanes: &Lanes, wish: Wish) -> String {
    if !wish.names || *lanes == Lanes::UNUSED {
        return "cable-names --restore".to_owned();
    }
    let mut arguments = "cable-names --give".to_owned();
    for (switch, id) in [("--output", &lanes.output), ("--input", &lanes.input)] {
        if let Some(id) = id.on() {
            arguments.push_str(&format!(" {switch} {id}"));
        }
    }
    if wish.bare {
        arguments.push_str(" --bare");
    }
    arguments
}

#[cfg(windows)]
fn run_helper(arguments: &str) -> DriverRunResult {
    use crate::win::shell::{ProcessOutcome, run_elevated_hidden};
    let Some(helper) = crate::win::system::driver_setup_exe().filter(|helper| helper.is_file())
    else {
        log::warn!("the cable's names: there is no installed helper to change them with");
        return DriverRunResult::Missing;
    };
    match run_elevated_hidden(&helper, arguments, HELPER_TIMEOUT) {
        Ok(ProcessOutcome::Exited(code)) => DriverRunResult::Exited(code),
        Ok(ProcessOutcome::Cancelled) => DriverRunResult::Cancelled,
        Ok(ProcessOutcome::Timeout) => DriverRunResult::Timeout,
        Err(error) => DriverRunResult::Failed(error),
    }
}

#[cfg(not(windows))]
fn run_helper(_arguments: &str) -> DriverRunResult {
    DriverRunResult::Missing
}

impl App {
    /// How the names stand, from the engine.
    pub(super) fn cable_names_heard(&mut self, names: CableNames) {
        self.cable_naming.names = names;
        self.tell_of_the_cable_s_names();
    }

    /// The one notice of the new names, with the old one and the way back.
    fn tell_of_the_cable_s_names(&mut self) {
        if self.settings.cable_names_told || self.cable_naming.raised {
            return;
        }
        let Some(side) = self.cable_naming.names.given() else {
            return;
        };
        let (before, now) = (side.before.clone(), side.now.clone());
        self.cable_naming.raised = true;
        self.raise_for_the_window(
            Words::new(move || tr_args(CABLE_NAMED, &[&before, &now])),
            Some(NoticeLink::CableNames),
            Some(OnShown::CableNamed),
        );
    }

    /// The switches, moved in the dialog.
    pub(super) fn set_cable_names(&mut self, wish: Wish) {
        self.settings.cable_names = wish.names;
        self.settings.cable_names_bare = wish.bare;
        // Whoever moved them needs no telling.
        self.settings.cable_names_told = true;
        self.cable_naming.trouble = None;
        self.send(UiToAudio::SetCableNames(wish));
        self.persist_settings();
    }

    /// Have the elevated helper do what Windows refused the engine: Windows asks the user first.
    pub(super) fn change_cable_names_as_administrator(&mut self) {
        if self.cable_naming.running.is_some() {
            return;
        }
        self.cable_naming.trouble = None;
        let arguments = helper_arguments(
            &self.cable_naming.names.lanes,
            self.settings.cable_names_wish(),
        );
        let (tx, rx) = crossbeam_channel::bounded(1);
        let runner = Arc::clone(&self.cable_naming.runner);
        let waker = self.driver_setup.waker.clone().unwrap_or_default();
        let spawned = std::thread::Builder::new()
            .name("crossfx-cable-names".to_owned())
            .spawn(move || {
                let _ = tx.send(runner(&arguments));
                waker.wake();
            });
        match spawned {
            Ok(_) => self.cable_naming.running = Some(rx),
            Err(error) => {
                log::warn!("the cable's names: no thread for the helper: {error}");
                self.cable_naming.trouble = Some(HelperTrouble::Failed);
            }
        }
    }

    /// Take the helper's result once it has ended. The engine looks at the names again, whatever
    /// it was: what they are is what Windows says, not what the helper does.
    pub(super) fn poll_cable_helper(&mut self) {
        let Some(running) = &self.cable_naming.running else {
            return;
        };
        let result = match running.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                DriverRunResult::Failed("the thread ended without a result".to_owned())
            }
        };
        self.cable_naming.running = None;
        log::info!("the cable's names: the helper ended: {result:?}");
        self.cable_naming.trouble = match result {
            // Changed, nothing to change, or the user's no.
            DriverRunResult::Exited(0 | 2) | DriverRunResult::Cancelled => None,
            DriverRunResult::Missing => Some(HelperTrouble::Missing),
            _ => Some(HelperTrouble::Failed),
        };
        self.send(UiToAudio::RescanDevices);
        self.send(UiToAudio::SetCableNames(self.settings.cable_names_wish()));
    }

    /// What the dialog says.
    pub(super) fn cable_names_pane(&self) -> CableNamesPane {
        CableNamesPane {
            wish: self.settings.cable_names_wish(),
            names: self.cable_naming.names.clone(),
            busy: self.cable_naming.running.is_some(),
            trouble: self.cable_naming.trouble,
        }
    }
}

#[cfg(test)]
#[path = "cable_names/tests.rs"]
mod tests;
