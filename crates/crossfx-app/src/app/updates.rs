//! The controller's side of the update check ([`crate::updates`]) and of "Save diagnostics…"
//! ([`crate::diagnostics`]): both in Settings ▸ Help, both with their slow work on a thread of its
//! own.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use crossbeam_channel::Receiver;
use crossfx_core::DeviceDirection;
use crossfx_core::i18n::{tr, tr_args};
use crossfx_ui::dialogs::settings::{DiagnosticsPane, SAVE_DIAGNOSTICS, UpdatesPane};
use crossfx_ui::state::{CROSSFX_RELEASES_LINK, NoticeLink};

use super::{App, Words, shown_name};
use crate::catalogue;
use crate::diagnostics::{Redaction, Sources};
use crate::notify::Message;
use crate::updates::{self, Due, Failure, Kept, Release, Transport};
use crate::wake::Waker;

/// The question the window asks once, on Windows.
pub const UPDATE_QUESTION: &str = "Check for updates once a day? CrossFX asks GitHub which version \
is the newest; nothing about you or your computer is sent.";
/// The notice and the line that a newer version is out; `%s` is its number.
const AVAILABLE: &str = "CrossFX %s is available";
const CHECKING: &str = "Checking…";
const CHECKED_TODAY: &str = "Up to date, checked today";
const CHECKED_YESTERDAY: &str = "Up to date, checked yesterday";
/// `%s` is a date, `2026-12-07`.
const CHECKED_ON: &str = "Up to date, checked on %s";
const CHECK_FAILED: &str = "Could not check for updates";
const CURL_NEEDED: &str = "Checking for updates needs the curl program, which is not installed";
const COLLECTING: &str = "Collecting the diagnostics…";
/// `%s` is the file's name.
const DIAGNOSTICS_SAVED: &str = "Diagnostics saved as %s";
const COULD_NOT_SAVE: &str = "Could not save %s";

/// What the controller keeps for the two. Nothing until [`App::serve_updates`], which only the
/// running program calls: no test asks GitHub, and none asks the question.
#[derive(Default)]
pub(super) struct HelpTools {
    updates: Option<Updates>,
    diagnostics: Diagnostics,
    /// What the two threads wake the GUI thread with.
    waker: Option<Waker>,
}

struct Updates {
    transport: Arc<dyn Transport>,
    /// Where `kept` is kept.
    file: Option<PathBuf>,
    kept: Kept,
    started: Instant,
    /// The version that runs.
    running: &'static str,
    /// The window asks for consent: Windows. On Linux the package manager updates CrossFX.
    asks: bool,
    check: Option<Check>,
    /// Why the last check came to nothing, where Settings says so.
    failure: Option<Failure>,
}

/// A check under way.
struct Check {
    /// "Check now", not the daily one.
    asked: bool,
    result: Receiver<Result<Kept, Failure>>,
}

#[derive(Default)]
struct Diagnostics {
    running: Option<Receiver<DiagnosticsNews>>,
    line: Option<Words>,
}

enum DiagnosticsNews {
    /// The file was chosen, and the report is being made.
    Collecting,
    /// Saved under this name, or not.
    Done(Result<String, String>),
}

impl Updates {
    /// Write `kept` down; whether that worked.
    fn save(&self) -> bool {
        let saved = self
            .file
            .as_deref()
            .ok_or_else(|| std::io::Error::other("no folder to keep it in"))
            .and_then(|file| self.kept.save(file));
        if let Err(err) = &saved {
            log::warn!("could not keep the time of the update check: {err}");
        }
        saved.is_ok()
    }

    /// Ask GitHub, on a thread of its own. The time is written down first, so that a crash or a
    /// restart brings no second request the same day; a daily check that cannot be written down
    /// is not made.
    fn start(&mut self, asked: bool, unix: i64, waker: &Waker) {
        if self.check.is_some() {
            return;
        }
        self.kept.tried = Some(unix);
        if !self.save() && !asked {
            return;
        }
        self.failure = None;
        let (tx, result) = crossbeam_channel::bounded(1);
        let transport = Arc::clone(&self.transport);
        let kept = self.kept.clone();
        let waker = waker.clone();
        let spawned = std::thread::Builder::new()
            .name("crossfx-updates".to_owned())
            .spawn(move || {
                let checked = updates::check(&*transport, &kept, unix);
                if tx.send(checked).is_ok() {
                    waker.wake();
                }
            });
        match spawned {
            Ok(_) => self.check = Some(Check { asked, result }),
            Err(err) => self.failed(asked, Failure::other(format!("no thread: {err}"))),
        }
    }

    fn failed(&mut self, asked: bool, failure: Failure) {
        log::info!("the update check came to nothing: {failure:?}");
        // A daily check that fails says nothing, except that it can never succeed.
        self.failure = (asked || failure == Failure::NoCurl).then_some(failure);
    }

    /// Take in the running check's result, if it is there.
    fn take_result(&mut self) {
        let Some(check) = &self.check else { return };
        let result = match check.result.try_recv() {
            Ok(result) => result,
            Err(crossbeam_channel::TryRecvError::Empty) => return,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                Err(Failure::other("its thread ended"))
            }
        };
        let asked = check.asked;
        self.check = None;
        match result {
            Ok(kept) => {
                self.kept = kept;
                // Whoever asked reads it in Settings.
                if asked && let Some(release) = self.kept.newer(self.running) {
                    self.kept.told = Some(release.tag().to_owned());
                }
                self.save();
            }
            Err(failure) => self.failed(asked, failure),
        }
    }

    fn pane(&self, unix: i64) -> UpdatesPane {
        let newer = self.kept.newer(self.running);
        let line = if self.check.is_some() {
            Some(tr(CHECKING))
        } else if let Some(failure) = &self.failure {
            Some(match failure {
                Failure::NoCurl => tr(CURL_NEEDED),
                Failure::Other(_) => tr(CHECK_FAILED),
            })
        } else if let Some(release) = &newer {
            Some(tr_args(AVAILABLE, &[&release.version()]))
        } else {
            self.kept
                .checked
                .and_then(|checked| up_to_date(checked, unix, &jiff::tz::TimeZone::system()))
        };
        UpdatesPane {
            checking: self.check.is_some(),
            newer: newer.is_some() && self.check.is_none() && self.failure.is_none(),
            line,
        }
    }
}

/// "Up to date", with the day of the last answer as `zone` counts days; `None` for a time that is
/// none.
fn up_to_date(checked: i64, now: i64, zone: &jiff::tz::TimeZone) -> Option<String> {
    let day = |unix: i64| {
        jiff::Timestamp::from_second(unix)
            .ok()
            .map(|time| time.to_zoned_datetime(zone.clone()).date())
    };
    let (checked, today) = (day(checked)?, day(now)?);
    Some(if checked == today {
        tr(CHECKED_TODAY)
    } else if checked.tomorrow().ok() == Some(today) {
        tr(CHECKED_YESTERDAY)
    } else {
        tr_args(CHECKED_ON, &[&checked.to_string()])
    })
}

impl App {
    /// Begin the update check, as far as the user lets it, and make "Save diagnostics…" and the list
    /// of headphone profiles work.
    pub fn serve_updates(&mut self, waker: &Waker) {
        #[cfg(windows)]
        let transport = crate::win::http::WinHttp;
        #[cfg(target_os = "linux")]
        let transport = updates::Curl::default();
        let transport: Arc<dyn Transport> = Arc::new(transport);
        // The calibration window's list of headphone profiles asks through the same client, and only
        // at the press of its own button.
        self.headphone_list = Some(catalogue::Shelf::new(
            Arc::clone(&transport),
            catalogue::folder(),
            waker,
        ));
        self.serve_updates_with(transport, updates::file(), cfg!(windows), waker);
    }

    /// [`App::serve_updates`] through `transport`, with what is kept in `file`; `asks`: the
    /// window asks for consent.
    #[doc(hidden)]
    pub fn serve_updates_with(
        &mut self,
        transport: Arc<dyn Transport>,
        file: Option<PathBuf>,
        asks: bool,
        waker: &Waker,
    ) {
        self.help_tools.waker = Some(waker.clone());
        self.help_tools.updates = Some(Updates {
            transport,
            kept: file.as_deref().map(Kept::load).unwrap_or_default(),
            file,
            started: Instant::now(),
            running: env!("CARGO_PKG_VERSION"),
            asks,
            check: None,
            failure: None,
        });
    }

    /// Whether the window is to ask [`UPDATE_QUESTION`]: on Windows, until it is answered. Not
    /// over a settings file that could not be read, which may hold the answer.
    #[must_use]
    pub fn update_question_due(&self) -> bool {
        self.settings.update_check.is_none()
            && self
                .help_tools
                .updates
                .as_ref()
                .is_some_and(|updates| updates.asks)
            && !(self.persist
                && crossfx_core::held::is_left_unread(&crossfx_core::Settings::config_path()))
    }

    /// The answer to [`UPDATE_QUESTION`], or the switch in Settings.
    pub fn set_update_check(&mut self, on: bool) {
        self.settings.update_check = Some(on);
        self.persist_settings();
    }

    /// "Check now".
    pub(super) fn check_for_updates(&mut self) {
        if let HelpTools {
            updates: Some(updates),
            waker: Some(waker),
            ..
        } = &mut self.help_tools
        {
            updates.start(true, updates::unix_now(), waker);
        }
    }

    /// The release the last check named, if it is newer than this CrossFX.
    fn new_release(&self) -> Option<Release> {
        let updates = self.help_tools.updates.as_ref()?;
        updates.kept.newer(updates.running)
    }

    /// Open the newer release's page.
    pub(super) fn open_new_release(&mut self) {
        if let Some(release) = self.new_release() {
            self.open_link(&release.page());
        }
    }

    /// The update check's and the diagnostics' work of a poll at `now`.
    pub(super) fn tend_help_tools(&mut self, now: Instant) {
        self.tend_diagnostics();
        self.tend_updates(now, updates::unix_now());
    }

    /// Take in a check that ended, start the daily one when it is due, and tell of a newer version.
    fn tend_updates(&mut self, now: Instant, unix: i64) {
        let consent = self.settings.update_check == Some(true);
        let HelpTools {
            updates: Some(updates),
            waker: Some(waker),
            ..
        } = &mut self.help_tools
        else {
            return;
        };
        updates.take_result();
        if !consent
            || updates.check.is_some()
            || now.saturating_duration_since(updates.started) < updates::AFTER_START
        {
            return;
        }
        match updates::due(updates.kept.tried, unix) {
            Due::Now if updates.file.is_some() => updates.start(false, unix, waker),
            Due::ClockWentBack => {
                updates.kept.tried = Some(unix);
                updates.save();
            }
            Due::Now | Due::Later => {}
        }
        if updates.check.is_some() {
            return;
        }
        if let Some(release) = updates.kept.untold(updates.running)
            && self.tell_of(&release)
            && let Some(updates) = &mut self.help_tools.updates
        {
            updates.kept.told = Some(release.tag().to_owned());
            updates.save();
        }
    }

    /// Say that `release` is out, the once: in the window while it has the focus and no other notice
    /// is up, or on the desktop while it is out of sight or behind others, where a notice of four
    /// seconds would go unread. Whether it was said; with notifications hidden it waits for the
    /// window's focus.
    fn tell_of(&mut self, release: &Release) -> bool {
        let version = release.version();
        let words = Words::new(move || tr_args(AVAILABLE, &[&version]));
        if self.in_sight() && self.window_focused {
            if self.state.notification.is_some() {
                return false;
            }
            self.raise_notice(words);
            self.state.notice_link = Some(NoticeLink::NewRelease);
            return true;
        }
        self.notifications_armed
            && self.notifier.notify(Message::with_link(
                words.text(),
                tr(CROSSFX_RELEASES_LINK),
                release.page(),
            ))
    }

    /// Settings ▸ Help's line under the update switch.
    pub(super) fn updates_pane(&self) -> UpdatesPane {
        self.help_tools
            .updates
            .as_ref()
            .map_or_else(UpdatesPane::default, |updates| {
                updates.pane(updates::unix_now())
            })
    }

    // ---- diagnostics -------------------------------------------------------------------------

    /// Settings ▸ Help's line at "Save diagnostics…".
    pub(super) fn diagnostics_pane(&self) -> DiagnosticsPane {
        let diagnostics = &self.help_tools.diagnostics;
        DiagnosticsPane {
            busy: diagnostics.running.is_some(),
            line: diagnostics.line.as_ref().map(Words::text),
        }
    }

    /// "Save diagnostics…": the save dialog, then the report, on a thread of its own. The status is
    /// the one at the click.
    pub(super) fn save_diagnostics(&mut self) {
        let sources = self.diagnostics_sources();
        self.save_diagnostics_with(move || {
            let time = jiff::ZonedDateTime::now();
            let mut dialog = rfd::FileDialog::new()
                .set_title(tr(SAVE_DIAGNOSTICS))
                .add_filter("*.txt", &["txt"])
                .set_file_name(format!("crossfx-diagnostics-{}.txt", time.date()));
            if let Some(start) = dirs::desktop_dir().or_else(dirs::document_dir) {
                dialog = dialog.set_directory(start);
            }
            Some((dialog.save_file()?, sources))
        });
    }

    fn diagnostics_sources(&self) -> Sources {
        let status = crate::commands::status_document(self);
        let mut self_test = crate::selftest::Environment::detect();
        // This instance's own server: its ports are not tried.
        let listening = serde_json::to_value(&status).ok().and_then(|status| {
            Some(
                status
                    .pointer("/speed_mode/browser/listening")?
                    .as_str()?
                    .to_owned(),
            )
        });
        self_test.browser = crate::selftest::BrowserProbe::Instance(listening);
        Sources {
            time: jiff::ZonedDateTime::now()
                .strftime("%Y-%m-%d %H:%M:%S %z")
                .to_string(),
            status: serde_json::to_string_pretty(&status).unwrap_or_default(),
            devices: self.device_lines(),
            self_test,
            local_dir: updates::file().and_then(|file| Some(file.parent()?.to_path_buf())),
            probe: true,
            redaction: Redaction::of_user(),
        }
    }

    /// The devices CrossFX sees, a line each.
    fn device_lines(&self) -> String {
        let lines: Vec<String> = self
            .state
            .devices
            .iter()
            .map(|device| {
                format!(
                    "{}: {} [{}] {}{}{}",
                    match device.direction {
                        DeviceDirection::Output => "output",
                        DeviceDirection::Input => "input",
                    },
                    device.description,
                    device.name,
                    device.form_factor,
                    if device.is_default { ", default" } else { "" },
                    if device.is_virtual { ", virtual" } else { "" },
                )
            })
            .collect();
        if lines.is_empty() {
            "(none)".to_owned()
        } else {
            lines.join("\n")
        }
    }

    /// Run `choose`, which asks for the file, and write the report into it; nothing follows a
    /// `None`, the dialog cancelled.
    fn save_diagnostics_with(
        &mut self,
        choose: impl FnOnce() -> Option<(PathBuf, Sources)> + Send + 'static,
    ) {
        let HelpTools {
            diagnostics,
            waker: Some(waker),
            ..
        } = &mut self.help_tools
        else {
            return;
        };
        if diagnostics.running.is_some() {
            return;
        }
        let waker = waker.clone();
        let (tx, rx) = crossbeam_channel::unbounded();
        let spawned = std::thread::Builder::new()
            .name("crossfx-diagnostics".to_owned())
            .spawn(move || {
                if let Some((path, sources)) = choose() {
                    let _ = tx.send(DiagnosticsNews::Collecting);
                    waker.wake();
                    let name = shown_name(&path);
                    let _ = tx.send(DiagnosticsNews::Done(match sources.save(&path) {
                        Ok(()) => Ok(name),
                        Err(err) => {
                            log::warn!("could not save the diagnostics: {err}");
                            Err(name)
                        }
                    }));
                }
                drop(tx);
                waker.wake();
            });
        diagnostics.line = None;
        match spawned {
            Ok(_) => diagnostics.running = Some(rx),
            Err(err) => log::warn!("could not start the diagnostics: {err}"),
        }
    }

    /// Take in what the diagnostics' thread said.
    fn tend_diagnostics(&mut self) {
        let diagnostics = &mut self.help_tools.diagnostics;
        while let Some(running) = &diagnostics.running {
            match running.try_recv() {
                Ok(DiagnosticsNews::Collecting) => {
                    diagnostics.line = Some(Words::new(|| tr(COLLECTING)));
                }
                Ok(DiagnosticsNews::Done(done)) => {
                    diagnostics.line = Some(Words::new(move || match &done {
                        Ok(name) => tr_args(DIAGNOSTICS_SAVED, &[name]),
                        Err(name) => tr_args(COULD_NOT_SAVE, &[name]),
                    }));
                }
                Err(crossbeam_channel::TryRecvError::Empty) => return,
                Err(crossbeam_channel::TryRecvError::Disconnected) => diagnostics.running = None,
            }
        }
    }
}

#[cfg(test)]
mod tests;
