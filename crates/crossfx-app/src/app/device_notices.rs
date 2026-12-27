//! What the user is told about their devices on Windows: that the real one is muted or at 0 %
//! ([`crossfx_core::silent_output`]), that its own level is low
//! ([`crossfx_core::quiet_output`]), and that an effect of Windows works twice
//! ([`crossfx_core::enhancers`]). Each is told once and kept in
//! [`crossfx_core::Settings::device_notices`].
//!
//! - **A silent device** has a notice with "Open Windows settings". It stands as N1–N3 do
//!   ([`super::driver`]): it comes back while the window is in sight and no other notice is up,
//!   until the device can be heard, the lane stops or moves, or the user closes it. With the window
//!   out of sight the desktop hears of it, at once, if the lane found the device so and
//!   notifications are not hidden; a mute made while the lane played there is somebody's own act
//!   and waits for the window.
//! - **A low device** has a notice with "Level" and "Leave it" that stands and reaches the desktop
//!   by the same rules; the two never stand together, since a device is silent or low. What came of
//!   "Level" is a notice of its own, and Settings > Audio says both under the device list,
//!   and of a levelled device that CrossFX keeps its volume, with "Stop", which counts as "Leave it". A
//!   Bluetooth headset that sets its volume itself has "Open Windows settings" in "Level"'s place.
//! - **An effect that works twice** has one notice with "Device effects…", told once for a device,
//!   and at most one in a run: with the window in front, nothing over it and no other notice up or
//!   standing, once the lane has run for [`LANE_RUN`]. Windows does not say when an effect is
//!   switched, so the effects are read again first, and the notice comes only if the finding still
//!   holds. Never on the desktop.

use super::App;
use super::alerts::Cause;
use super::words::Words;
use crate::events::AppEvent;
use crossfx_core::DeviceDirection;
use crossfx_core::enhancers::{DeviceEffects, Finding, FindingId, Processing, findings};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::messages::UiToAudio;
use crossfx_core::quiet_output::{self, Levelled};
use crossfx_core::silent_output::{RealOutput, Telling, Why};
use crossfx_ui::dialogs::device_effects::{DeviceEffectsPane, ShownFinding, finding_text};
use crossfx_ui::dialogs::settings::QuietOutputRow;
use crossfx_ui::state::{
    LEVEL_APO, LEVEL_FULL, LEVEL_NOT_THROUGH, LEVEL_OWN, LEVEL_UNKNOWN, LEVEL_VIRTUAL,
    NOTICE_LIFETIME, NoticeLink, kept_output, level_row_name, levelled_notice, quiet_notice,
    silent_notice,
};
use std::time::{Duration, Instant};

/// How long a lane has to run before something is said of its devices' effects.
pub(super) const LANE_RUN: Duration = Duration::from_secs(10);

/// How long that notice stays up: two devices' names take longer to read than the four seconds of
/// the others.
pub(super) const EFFECT_NOTICE: Duration = Duration::from_secs(12);

/// How long Settings > Audio says what came of "Level".
const LEVELLED_ROW: Duration = Duration::from_secs(20);

/// What came of a "Level" or "Stop", for Settings > Audio.
#[derive(Debug)]
struct Came {
    outcome: Levelled,
    label: String,
    at: Instant,
    /// What the row said without it then: once that is something else, it has the say.
    row: (String, LevelButton),
}

/// The button of Settings > Audio's row about the real output's volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LevelButton {
    Level,
    Stop,
    /// "Open Windows settings".
    Windows,
    /// "Level", which does nothing.
    Grey,
}

/// What the notices about the devices keep between the engine's messages.
#[derive(Debug, Default)]
pub(super) struct DeviceNotices {
    telling: Telling,
    quiet_telling: quiet_output::Telling,
    /// What the window's notice about the real device says.
    silent: Option<About>,
    /// The one the stream was last told of, so that bringing it back is not a new event.
    silent_said: Option<About>,
    /// What came of the last "Level" or "Stop".
    levelled: Option<Came>,
    /// The device "Stop" was clicked for.
    stopping: Option<String>,
    /// Its words as they were last put up.
    silent_up: Option<Words>,
    /// A notice about the devices' effects was shown in this run.
    effect_shown: bool,
    /// The number of the last read of the effects asked for ([`UiToAudio::ReadDeviceEffects`]).
    last_read: u64,
    /// The read the notice that is due waits for; forgotten as the window leaves the front, where
    /// the user goes to switch an effect.
    notice_read: Option<u64>,
    /// Per lane (output, input), the device it runs on and since when.
    running: [Option<(String, Instant)>; 2],
    /// A pane or a question covers the window's view, and with it the notices.
    covered: bool,
    /// The dialog "Device effects" is open in the window in front.
    dialog_in_front: bool,
    /// The pages of Windows' settings the tests' applications asked for, instead of opening them;
    /// `None` in a real run.
    pages_for_tests: Option<Vec<(String, DeviceDirection)>>,
}

impl DeviceNotices {
    /// A headless application's: no page of Windows' settings is ever opened.
    pub(super) fn for_tests() -> Self {
        Self {
            pages_for_tests: Some(Vec::new()),
            ..Self::default()
        }
    }

    /// From here on, remember the pages asked for and open none: a test's application.
    pub(super) fn open_no_pages(&mut self) {
        self.pages_for_tests = Some(Vec::new());
    }

    /// The pages a headless application asked for.
    #[cfg(test)]
    pub(super) fn pages_asked_for(&self) -> &[(String, DeviceDirection)] {
        self.pages_for_tests.as_deref().unwrap_or_default()
    }
}

/// What there is to say of the real device with this label.
#[derive(Debug, Clone, PartialEq, Eq)]
enum About {
    Silent(Why, String),
    /// Low, at so many per cent.
    Quiet(String, u8),
}

impl About {
    fn words(&self) -> Words {
        let about = self.clone();
        Words::new(move || match &about {
            Self::Silent(why, label) => silent_notice(*why, label),
            Self::Quiet(label, percent) => quiet_notice(label, *percent),
        })
    }
}

impl App {
    // ---- a silent or a low device ----------------------------------------------------------------

    /// The engine's word on the real device.
    pub(super) fn real_output_heard(&mut self, output: Option<RealOutput>) {
        self.real_output = output;
        self.tell_of_a_silence();
    }

    /// The real device the output lane plays to, for `--status`.
    #[must_use]
    pub fn real_output(&self) -> Option<&RealOutput> {
        self.real_output.as_ref()
    }

    /// Judge the silence, and the low level, again: the engine spoke, or the window came into sight.
    pub(super) fn tell_of_a_silence(&mut self) {
        let in_sight = self.in_sight();
        let desktop = self.notifier.reaches_the_desktop();
        let output = self.real_output.as_ref();
        let silent = self.device_notices.telling.next(
            output,
            in_sight,
            desktop,
            &mut self.settings.device_notices,
        );
        let quiet = self.device_notices.quiet_telling.next(
            output,
            in_sight,
            desktop,
            &mut self.settings.device_notices,
            &mut self.settings.quiet_devices,
        );
        if silent.save || quiet.save {
            self.persist_settings();
        }
        let notice = silent
            .notice
            .map(|(why, label)| About::Silent(why, label))
            .or_else(|| {
                quiet
                    .notice
                    .map(|(label, percent)| About::Quiet(label, percent))
            });
        // A low device's level moves as the user turns it: the same event still.
        let same = match (&notice, &self.device_notices.silent_said) {
            (Some(About::Quiet(label, _)), Some(About::Quiet(said, _))) => label == said,
            _ => false,
        };
        if same || notice.is_none() {
            // The next one after none is another silence, and an event of its own.
            self.device_notices.silent_said.clone_from(&notice);
        }
        if self.device_notices.silent != notice {
            self.device_notices.silent = notice;
            self.take_down_the_silent_notice();
        }
        if (silent.desktop || quiet.desktop)
            && let Some(about) = self.device_notices.silent.clone()
        {
            log::info!("told on the desktop: {about:?}");
            let words = about.words();
            self.device_notices.silent_said = Some(about);
            self.alert(&words, Cause::Silent);
            self.events.push(AppEvent::Notice {
                message: words.text(),
            });
        }
        self.keep_driver_notices_up();
    }

    /// Whether a silent or a low device's notice stands.
    pub(super) const fn silence_stands(&self) -> bool {
        self.device_notices.silent.is_some()
    }

    /// Put the silent or low device's notice up. Whether there is one.
    pub(super) fn put_up_the_silent_notice(&mut self) -> bool {
        let Some(about) = self.device_notices.silent.clone() else {
            return false;
        };
        let words = about.words();
        let low = matches!(about, About::Quiet(..));
        self.device_notices.silent_up = Some(words.clone());
        if self.device_notices.silent_said == self.device_notices.silent {
            self.put_up(words);
        } else {
            self.device_notices.silent_said = Some(about);
            self.raise_notice(words);
        }
        self.state.notice_link = self.real_output.as_ref().map(|output| {
            let device = output.device.clone();
            if low && output.quiet.by_hand {
                NoticeLink::LevelByHand(device)
            } else if low {
                NoticeLink::Level(device)
            } else {
                NoticeLink::WindowsSettings(device)
            }
        });
        true
    }

    /// "Level", in the notice or in Settings, for the real output `device`.
    pub(super) fn level_output(&mut self, device: String) {
        self.answer_the_low_device();
        self.device_notices.levelled = None;
        self.send(UiToAudio::LevelOutput(device));
    }

    /// "Stop", in Settings, for the levelled real output `device`.
    pub(super) fn stop_levelling(&mut self, device: String) {
        self.device_notices.levelled = None;
        self.device_notices.stopping = Some(device.clone());
        self.send(UiToAudio::StopLevelling(device));
    }

    /// "Leave it": the real output `device` is low on purpose, until its level is 50 % or more.
    pub(super) fn leave_quiet(&mut self, device: String) {
        self.answer_the_low_device();
        let left = &mut self.settings.quiet_devices;
        if !left.contains(&device) {
            left.push(device);
            crossfx_core::device_notices::tidy(left);
            self.persist_settings();
        }
    }

    /// The low device's notice has its answer, and goes.
    fn answer_the_low_device(&mut self) {
        self.device_notices.quiet_telling.dismissed();
        if matches!(self.device_notices.silent, Some(About::Quiet(..))) {
            self.device_notices.silent = None;
            self.take_down_the_silent_notice();
        }
    }

    /// What came of "Level" or "Stop": up for long enough to read two sentences.
    pub(super) fn levelled(&mut self, label: String, outcome: Levelled, now: Instant) {
        let stopping = self.device_notices.stopping.take();
        if let Some(device) = stopping.filter(|_| outcome == Levelled::Stopped) {
            // As low as the user wants it.
            self.leave_quiet(device);
        }
        self.device_notices.levelled = Some(Came {
            outcome,
            label: label.clone(),
            at: now,
            row: self.level_row(),
        });
        let words = Words::new(move || levelled_notice(outcome, &label));
        self.raise_notice(words);
        let text = self.state.notification.clone().unwrap_or_default();
        self.state.notice_clock = Some((text, now + (EFFECT_NOTICE - NOTICE_LIFETIME)));
    }

    /// What Settings > Audio says of the real output's level: what came of "Level" for
    /// [`LEVELLED_ROW`], else how the device stands, or why there is nothing to level.
    pub(super) fn quiet_output_row(&self, now: Instant) -> QuietOutputRow {
        let output = self.real_output.as_ref();
        let row = self.level_row();
        let came = self.device_notices.levelled.as_ref().filter(|came| {
            now.saturating_duration_since(came.at) < LEVELLED_ROW && came.row == row
        });
        let came = came.map(|came| levelled_notice(came.outcome, &level_row_name(&came.label)));
        let (text, button) = row;
        QuietOutputRow {
            text: came.unwrap_or(text),
            level: output
                .filter(|_| button != LevelButton::Grey)
                .map(|output| output.device.clone()),
            kept: button == LevelButton::Stop,
            by_hand: button == LevelButton::Windows,
            apo: self.output_runs_the_apo(),
        }
    }

    /// How the real output stands, and the button for that.
    fn level_row(&self) -> (String, LevelButton) {
        // First of all the reasons: the sound does go through CrossFX, and there is no second
        // level. So it stands with the power off too: turning it on brings nothing to level.
        if self.output_runs_the_apo() {
            return (tr(LEVEL_APO), LevelButton::Grey);
        }
        let Some(output) = self.real_output.as_ref() else {
            // A virtual device the lane plays to is not among the real ones.
            let on = self.attached(DeviceDirection::Output);
            let on = on.filter(|_| self.state.power);
            let on = self.state.devices.iter().find(|device| {
                device.direction == DeviceDirection::Output
                    && device.is_virtual
                    && Some(device.name.as_str()) == on
            });
            let text = on.map_or_else(
                || tr(LEVEL_NOT_THROUGH),
                |device| tr_args(LEVEL_VIRTUAL, &[&level_row_name(&device.description)]),
            );
            return (text, LevelButton::Grey);
        };
        let quiet = output.quiet;
        let label = level_row_name(&output.label);
        if quiet.kept && !quiet.low {
            return (kept_output(&label), LevelButton::Stop);
        }
        if quiet.bypassed {
            return (tr(LEVEL_NOT_THROUGH), LevelButton::Grey);
        }
        let grey = if quiet.by_hand {
            LevelButton::Windows
        } else {
            LevelButton::Grey
        };
        let Some(levels) = output.levels else {
            return (tr_args(LEVEL_UNKNOWN, &[&label]), grey);
        };
        if let Some(why) = levels.silent() {
            return (silent_notice(why, &label), grey);
        }
        if quiet.by_hand && !quiet.low {
            return (tr_args(LEVEL_OWN, &[&label]), grey);
        }
        match quiet.room {
            Some(true) => (
                quiet_notice(&label, levels.percent),
                if quiet.by_hand {
                    grey
                } else {
                    LevelButton::Level
                },
            ),
            Some(false) => (tr_args(LEVEL_FULL, &[&label]), grey),
            None => (tr_args(LEVEL_UNKNOWN, &[&label]), grey),
        }
    }

    /// The silence the notice up speaks of is over, or another: take it down with its button.
    fn take_down_the_silent_notice(&mut self) {
        if let Some(up) = self.device_notices.silent_up.take()
            && self.is_up(&up)
        {
            self.state.dismiss_notification();
        }
    }

    /// The user closed the notice `up`. Whether it was the silent device's, which then stays away
    /// for as long as this silence does.
    pub(super) fn silent_notice_dismissed(&mut self, up: &str) -> bool {
        let silent = self
            .device_notices
            .silent_up
            .as_ref()
            .is_some_and(|words| words.text() == up);
        if silent {
            self.device_notices.telling.dismissed();
            self.device_notices.quiet_telling.dismissed();
            self.device_notices.silent = None;
            self.device_notices.silent_up = None;
        }
        silent
    }

    // ---- the devices' effects ------------------------------------------------------------------

    /// The engine's word on the devices' effects and the lanes' devices.
    pub(super) fn device_effects_heard(&mut self, effects: DeviceEffects, now: Instant) {
        let lanes = &effects.lanes;
        for (running, device) in self.device_notices.running.iter_mut().zip([
            lanes.real.as_ref().filter(|_| lanes.output_runs),
            lanes.microphone.as_ref().filter(|_| lanes.input_runs),
        ]) {
            if running.as_ref().map(|(device, _)| device) != device {
                *running = device.map(|device| (device.clone(), now));
            }
        }
        self.device_effects = effects;
    }

    /// What is known of the devices' effects, for `--status`.
    #[must_use]
    pub const fn device_effects(&self) -> &DeviceEffects {
        &self.device_effects
    }

    /// What is worth telling about them now, the notices first.
    #[must_use]
    pub fn device_effect_findings(&self) -> Vec<Finding> {
        findings(
            &self.device_effects,
            Processing {
                power: self.state.power,
                noise_reduction: self.input_params.rnnoise,
            },
        )
    }

    /// The finding there is to show a notice of, and when its lane has run long enough; `None`
    /// while the window is not in front, or something else is up or stands.
    fn effect_notice(&self) -> Option<(Finding, Instant)> {
        let notices = &self.device_notices;
        if notices.effect_shown
            || notices.covered
            || !self.in_sight()
            || !self.window_focused
            || self.state.notification.is_some()
            || self.driver_notice_stands()
        {
            return None;
        }
        self.device_effect_findings()
            .into_iter()
            .filter(|finding| {
                finding.id.is_notice() && !finding.asked(&self.settings.device_notices)
            })
            .find_map(|finding| {
                let lane = usize::from(finding.id == FindingId::VoiceTwice);
                let (_, since) = notices.running[lane].as_ref()?;
                let due = *since + LANE_RUN;
                Some((finding, due))
            })
    }

    /// When a notice about the devices' effects is next due; `None` while one waits for a read,
    /// whose answer wakes the application.
    pub(super) fn effect_notice_deadline(&self) -> Option<Instant> {
        let (_, due) = self.effect_notice()?;
        self.device_notices
            .notice_read
            .is_none_or(|read| self.device_effects.answers >= read)
            .then_some(due)
    }

    /// The effects' work of a poll at `now`. Shown counts as asked, whatever the user does with it.
    pub(super) fn tend_effect_notice(&mut self, now: Instant) {
        let Some((finding, _)) = self.effect_notice().filter(|(_, due)| *due <= now) else {
            self.device_notices.notice_read = None;
            return;
        };
        let read = self.device_notices.notice_read.unwrap_or_else(|| {
            let read = self.read_device_effects();
            self.device_notices.notice_read = Some(read);
            read
        });
        if self.device_effects.answers < read {
            return;
        }
        if finding_text(&self.device_effects, &finding).is_none() {
            self.device_notices.effect_shown = true;
            return;
        }
        let before = self.settings.device_notices.clone();
        if finding.ask(&mut self.settings.device_notices) {
            self.persist_settings();
        }
        if self.state.notification.is_some() {
            // The save was refused, which has a notice of its own: this one comes after it.
            self.settings.device_notices = before;
            return;
        }
        self.device_notices.effect_shown = true;
        log::info!("{} at {}: told once", finding.id.key(), finding.label);
        let effects = self.device_effects.clone();
        self.raise_notice(Words::new(move || {
            finding_text(&effects, &finding).unwrap_or_default()
        }));
        self.state.notice_link = Some(NoticeLink::DeviceEffects);
        let text = self.state.notification.clone().unwrap_or_default();
        self.state.notice_clock = Some((text, now + (EFFECT_NOTICE - NOTICE_LIFETIME)));
    }

    /// Have the engine read the effects again; the read's number.
    fn read_device_effects(&mut self) -> u64 {
        self.device_notices.last_read += 1;
        let read = self.device_notices.last_read;
        self.send(UiToAudio::ReadDeviceEffects(read));
        read
    }

    /// The window left the front: what was read for a notice by then is old when it is back.
    pub(super) const fn forget_the_notices_read(&mut self) {
        self.device_notices.notice_read = None;
    }

    /// A pane or a question covers the window's view, or no longer does: said with every frame.
    pub const fn set_view_covered(&mut self, covered: bool) {
        self.device_notices.covered = covered;
    }

    /// What [`App::set_view_covered`] was last told: for the window's tests, which are in another
    /// crate.
    #[doc(hidden)]
    #[must_use]
    pub const fn is_view_covered(&self) -> bool {
        self.device_notices.covered
    }

    /// Whether the dialog "Device effects" is open in the window in front: said with every frame.
    /// The effects are read again whenever it comes to be.
    pub fn device_effects_in_front(&mut self, in_front: bool) {
        if in_front && !self.device_notices.dialog_in_front {
            self.read_device_effects();
        }
        self.device_notices.dialog_in_front = in_front;
    }

    /// What the dialog "Device effects" shows.
    pub(super) fn device_effects_pane(&self) -> DeviceEffectsPane {
        DeviceEffectsPane {
            effects: self.device_effects.clone(),
            findings: self
                .device_effect_findings()
                .into_iter()
                .map(|finding| ShownFinding {
                    kept: finding.kept(&self.settings.device_notices),
                    finding,
                })
                .collect(),
            own_page: crate::platform::device_has_its_own_page(),
        }
    }

    /// "Keep" under `finding`.
    pub(super) fn keep_device_effect(&mut self, finding: &Finding) {
        if finding.keep(&mut self.settings.device_notices) {
            self.persist_settings();
        }
    }

    /// "Open Windows settings": the page of the device `id`, or Windows' list of them.
    pub(super) fn open_windows_settings(&mut self, id: &str, direction: DeviceDirection) {
        if let Some(pages) = &mut self.device_notices.pages_for_tests {
            pages.push((id.to_owned(), direction));
            return;
        }
        if let Err(err) = crate::platform::open_device_page(id, direction) {
            log::warn!("could not open Windows' settings of {id}: {err}");
            self.raise_notice(tr("Could not open the link"));
        }
    }
}

#[cfg(test)]
mod tests;
