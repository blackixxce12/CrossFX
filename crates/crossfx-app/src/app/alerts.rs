//! Notices that ask the user to do something, while there is no window to read them in (1.0's R5).
//!
//! A notice lives four seconds in the window, so one raised while CrossFX sits in the tray was
//! never seen. Those without which CrossFX keeps the user's changes or their sound from them are
//! desktop notifications too, once a run each:
//!
//! - a settings file another program held at the start, and changes that are not saved because
//!   such a file cannot be read: at once, and in the window too the first time it is in sight;
//! - no sound mode at all, which a lost FxSound driver (N4, N5) can come to as well; no virtual
//!   cable for the microphone; a lane stopped by another program (N1–N3, N8): when it is still so
//!   after [`GRACE`], since CrossFX starts with Windows, often before the devices are there, and a
//!   program holds a device for a moment without harm;
//! - a real device the lane found muted, at 0 % or low ([`super::device_notices`]): at once, since the
//!   engine has waited already, and once a silence rather than once a run.
//!
//! The desktop shows one notification of CrossFX's at a time ([`crate::notify`]), so what is due
//! together goes out as one, and N11's sentence goes with the first of a run started after a crash.

use super::App;
use super::driver::R11_GRACE;
use super::words::Words;
use crate::notify::Message;
use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::Entry;
use crossfx_core::i18n::tr;
use crossfx_ui::modes::N11;
use std::time::{Duration, Instant};

/// How long a trouble with the devices has to last before the desktop hears of it.
pub(super) const GRACE: Duration = R11_GRACE;

/// What an alert is about: what is asked again before it goes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cause {
    /// A file of CrossFX's that another program held, or that cannot be read.
    File,
    /// Nothing for the output lane to work through.
    NoMode,
    /// No virtual cable for the microphone.
    NoMicrophoneCable,
    /// Another program holds the lane (N1–N3), or processes its device (N8).
    Stopped(DeviceDirection),
    /// The real device is muted, at 0 % or low.
    Silent,
}

#[derive(Debug)]
struct Alert {
    words: Words,
    cause: Cause,
    due: Instant,
}

/// The alerts of one run.
#[derive(Debug, Default)]
pub(super) struct Alerts {
    /// The start is over: the window came up, or CrossFX went to the tray. Until then a window may
    /// be about to say it all.
    settled: bool,
    waiting: Vec<Alert>,
    said: Vec<Words>,
}

impl App {
    /// CrossFX runs with no window from here on: what waited for the start to choose may go out.
    pub fn runs_in_the_tray(&mut self) {
        self.alerts.settled = true;
        self.tend_alerts(Instant::now());
    }

    /// Raise a notice about one of CrossFX's files: now with the window in sight, else on the
    /// desktop, and in the window the first time it is in sight. The stream is told now.
    pub(super) fn raise_about_a_file(&mut self, words: Words) {
        if self.in_sight() {
            self.raise_notice(words);
            return;
        }
        self.alert(&words, Cause::File);
        self.keep_for_the_window_told(words);
    }

    /// `words`, a notice just raised, asks the user to act: the desktop hears it too if the window
    /// is out of sight, in the language in force when it goes out.
    pub(super) fn alert(&mut self, words: &Words, cause: Cause) {
        let alerts = &mut self.alerts;
        if (cause != Cause::Silent && alerts.said.contains(words))
            || alerts.waiting.iter().any(|alert| alert.words == *words)
            || (self.window_shown && !self.window_minimised)
        {
            return;
        }
        // One per trouble, the newest; but a lost driver's own notice, which comes before the
        // general one about no mode at all, says more than it.
        match cause {
            Cause::File => {}
            Cause::NoMode if alerts.waiting.iter().any(|alert| alert.cause == cause) => return,
            _ => alerts.waiting.retain(|alert| alert.cause != cause),
        }
        let now = Instant::now();
        alerts.waiting.push(Alert {
            words: words.clone(),
            cause,
            due: match cause {
                Cause::File | Cause::Silent => now,
                Cause::NoMode | Cause::NoMicrophoneCable | Cause::Stopped(_) => now + GRACE,
            },
        });
    }

    /// When an alert is next due.
    pub(super) fn alert_deadline(&self) -> Option<Instant> {
        self.alerts
            .waiting
            .iter()
            .map(|alert| alert.due)
            .min()
            .filter(|_| self.alerts.settled)
    }

    /// The alerts' work of a poll at `now`.
    pub(super) fn tend_alerts(&mut self, now: Instant) {
        if self.in_sight() {
            // The window is where it is said.
            self.alerts.settled = true;
            self.alerts.waiting.clear();
            return;
        }
        if !self.alerts.settled {
            return;
        }
        let (due, waiting): (Vec<Alert>, Vec<Alert>) = std::mem::take(&mut self.alerts.waiting)
            .into_iter()
            .partition(|alert| alert.due <= now);
        self.alerts.waiting = waiting;
        let due: Vec<Words> = due
            .into_iter()
            .filter(|alert| self.still_so(alert.cause))
            .map(|alert| alert.words)
            .collect();
        if due.is_empty() {
            return;
        }
        let crash = (self.driver.crash_toasted && self.alerts.said.is_empty()).then(|| tr(N11));
        let lines: Vec<String> = crash
            .into_iter()
            .chain(due.iter().map(Words::text))
            .collect();
        self.alerts.said.extend(due);
        // Not through `App::notify`, which keeps quiet while a preset is being adopted.
        let _ = self.notifier.notify(Message::alert(lines.join("\n")));
    }

    fn still_so(&self, cause: Cause) -> bool {
        let lane = match cause {
            Cause::File => return true,
            // Whatever the power says: the lane plays with it off, too.
            Cause::Silent => return self.silence_stands(),
            Cause::NoMode => DeviceDirection::Output,
            Cause::NoMicrophoneCable => DeviceDirection::Input,
            Cause::Stopped(direction) => direction,
        };
        if !self.state.power || !self.settings.lane_enabled(lane) {
            return false;
        }
        let mode = self.audio_mode.as_ref();
        match cause {
            Cause::File | Cause::Silent => true,
            Cause::NoMode => mode.is_none_or(|mode| mode.effective.is_none()),
            Cause::NoMicrophoneCable => mode.is_none_or(|mode| {
                // In the cable mode the speakers take the first one.
                let taken = mode.effective == Some(Entry::Cable)
                    && self.settings.lane_enabled(DeviceDirection::Output);
                mode.facts.microphone_cables <= u8::from(taken)
            }),
            Cause::Stopped(direction) => self.lane_is_stopped(direction),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{Notifier, Sink};
    use crossfx_audio::AudioError;
    use crossfx_core::audio_mode::{ModeFacts, resolve};
    use crossfx_core::messages::AudioToUi;
    use crossfx_core::{AudioMode, PLATFORM};

    struct Delivered(crossbeam_channel::Sender<String>);

    impl Sink for Delivered {
        fn deliver(&mut self, message: &Message, _: Option<u32>) -> Option<u32> {
            let _ = self.0.send(message.body.clone());
            Some(1)
        }
    }

    /// An application as it starts, and a look at what the desktop was sent: everything up to a
    /// marker of the test's own, since a thread of the notifier's delivers.
    fn starting() -> (App, impl Fn(&App) -> Vec<String>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut app = App::headless_for_tests();
        app.notifier = Notifier::with_sink(false, Delivered(tx));
        let sent = move |app: &App| {
            assert!(app.notifier.notify(Message::new("marker")));
            std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(5)).ok())
                .take_while(|body| body != "marker")
                .collect()
        };
        (app, sent)
    }

    fn error(app: &mut App, direction: DeviceDirection, error: &AudioError) -> String {
        app.receive(AudioToUi::Error {
            direction: Some(direction),
            message: error.to_string(),
        });
        app.state.notification.clone().expect("a notice")
    }

    #[test]
    fn a_notice_about_a_file_waits_for_the_start_and_goes_out_once_from_the_tray() {
        let (mut app, sent) = starting();
        app.raise_about_a_file("held".into());
        app.raise_about_a_file("not saved".into());
        app.poll_audio();
        assert!(sent(&app).is_empty(), "a window may be coming up");
        app.runs_in_the_tray();
        assert_eq!(sent(&app), ["held\nnot saved"]);
        app.raise_about_a_file("held".into());
        app.poll_audio();
        assert!(sent(&app).is_empty(), "once");
        // The window says it too, the first time it is in sight.
        app.set_window_shown(true);
        assert_eq!(app.state.notification.as_deref(), Some("held"));
    }

    #[test]
    fn a_start_with_its_window_says_it_there_alone() {
        let (mut app, sent) = starting();
        app.raise_about_a_file("held".into());
        app.set_window_shown(true);
        assert_eq!(app.state.notification.as_deref(), Some("held"));
        app.poll_audio();
        app.set_window_shown(false);
        app.runs_in_the_tray();
        assert!(sent(&app).is_empty());
        // In sight, a notice of any kind is the window's alone.
        app.set_window_shown(true);
        app.raise_about_a_file("not saved".into());
        error(
            &mut app,
            DeviceDirection::Output,
            &AudioError::NoVirtualDevice,
        );
        app.poll_audio_at(Instant::now() + GRACE * 2);
        assert!(sent(&app).is_empty());
    }

    #[test]
    fn after_a_crash_the_first_alert_carries_its_sentence() {
        let (mut app, sent) = starting();
        app.restarted_after_a_crash();
        app.raise_about_a_file("held".into());
        app.runs_in_the_tray();
        let n11 = tr(N11);
        assert_eq!(sent(&app), [n11.clone(), format!("{n11}\nheld")]);
    }

    #[test]
    fn no_sound_mode_is_told_after_the_wait_and_only_if_it_is_still_so() {
        if !PLATFORM.audio_modes {
            return;
        }
        let resolved = |cable: bool| {
            let facts = ModeFacts {
                cable,
                ..ModeFacts::default()
            };
            AudioToUi::AudioMode(resolve(&AudioMode::Auto, &facts))
        };
        let later = || Instant::now() + GRACE * 2;

        let (mut app, sent) = starting();
        app.runs_in_the_tray();
        app.receive(resolved(false));
        let text = error(
            &mut app,
            DeviceDirection::Output,
            &AudioError::NoVirtualDevice,
        );
        assert!(app.alert_deadline().is_some());
        app.poll_audio();
        assert!(sent(&app).is_empty(), "the devices may still be arriving");
        app.poll_audio_at(later());
        assert_eq!(sent(&app), [text]);

        let (mut app, sent) = starting();
        app.runs_in_the_tray();
        app.receive(resolved(false));
        error(
            &mut app,
            DeviceDirection::Output,
            &AudioError::NoVirtualDevice,
        );
        app.receive(resolved(true));
        app.poll_audio_at(later());
        assert!(sent(&app).is_empty(), "a cable arrived");
        assert_eq!(app.alert_deadline(), None);
    }

    #[test]
    fn a_held_lane_is_told_while_it_is_held_and_not_with_the_power_off() {
        for (power, told) in [(true, true), (false, false)] {
            let (mut app, sent) = starting();
            app.runs_in_the_tray();
            let text = error(
                &mut app,
                DeviceDirection::Output,
                &AudioError::DeviceInExclusiveUse,
            );
            app.state.power = power;
            app.poll_audio_at(Instant::now() + GRACE * 2);
            let sent = sent(&app);
            assert_eq!(sent.contains(&text), told, "{sent:?}");
        }
    }

    #[test]
    fn the_microphones_cable_is_counted_behind_the_speakers() {
        let (mut app, _sent) = starting();
        app.settings.input_enabled = true;
        app.settings.windows_microphone = true;
        for (driver, cables, missing) in [
            (false, 1, true),
            (false, 2, false),
            (true, 0, true),
            (true, 1, false),
        ] {
            let facts = ModeFacts {
                cable: cables > 0,
                microphone_cables: cables,
                other_driver: driver.then_some(crossfx_core::audio_mode::DriverState::Working),
                ..ModeFacts::default()
            };
            app.audio_mode = Some(resolve(&AudioMode::Auto, &facts));
            assert_eq!(
                app.still_so(Cause::NoMicrophoneCable),
                missing,
                "driver {driver}, {cables}"
            );
        }
        app.settings.input_enabled = false;
        assert!(!app.still_so(Cause::NoMicrophoneCable));
    }
}
