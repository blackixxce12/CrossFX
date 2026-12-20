//! Whether a web browser can be heard through CrossFX, for the application, which asks while the
//! browser script says nothing ([`UiToAudio::WatchBrowsers`]).
//!
//! Once a second, and only while asked: the sessions on the virtual device the output lane
//! captures, whose process is a known browser ([`crossfx_core::browsers`]) and whose own meter is
//! above [`AUDIBLE`]. A browser that records from a microphone is in a call, which the script
//! leaves alone, and does not count. Who plays, and how loud, is all that is read, and nothing of
//! it is kept.
//!
//! [`UiToAudio::WatchBrowsers`]: crossfx_core::messages::UiToAudio::WatchBrowsers

use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::browsers::is_browser;
use crossfx_core::messages::AudioToUi;

use super::{Engine, System};

/// How often it is looked.
const EVERY: Duration = Duration::from_secs(1);

/// A session's peak that can be heard: -60 dBFS.
pub(super) const AUDIBLE: f32 = 0.001;

/// What the engine keeps of it while the application asks.
#[derive(Debug)]
pub(super) struct BrowserWatch {
    next: Instant,
    /// What the application was last told; it is told the first look's answer whatever it is.
    said: Option<bool>,
}

impl<S: System> Engine<S> {
    /// The application asks, or no longer does.
    pub(super) fn watch_browsers(&mut self, watch: bool, now: Instant) {
        self.browser_watch = watch.then_some(BrowserWatch {
            next: now,
            said: None,
        });
        self.look_for_browsers(now);
    }

    /// The look of a beat, while it is due.
    pub(super) fn look_for_browsers(&mut self, now: Instant) {
        if self
            .browser_watch
            .as_ref()
            .is_none_or(|watch| now < watch.next)
        {
            return;
        }
        let audible = self.a_browser_is_audible();
        if let Some(watch) = &mut self.browser_watch {
            watch.next = now + EVERY;
            if watch.said.replace(audible) != Some(audible) {
                self.notify(AudioToUi::BrowserAudible(audible));
            }
        }
    }

    fn a_browser_is_audible(&mut self) -> bool {
        let lane = &self.lanes.output;
        let Some(device) = lane
            .virtual_device
            .as_ref()
            .filter(|_| lane.stream.is_some())
        else {
            return false;
        };
        let render = device.render.clone();
        let browsers: Vec<String> = self
            .system
            .session_peaks(&render)
            .into_iter()
            .filter(|&(_, peak)| peak > AUDIBLE)
            .filter_map(|(pid, _)| self.system.process_path(pid))
            .filter(|path| is_browser(path))
            .collect();
        if browsers.is_empty() {
            return false;
        }
        let microphones: Vec<String> = self
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.direction == DeviceDirection::Input)
            .map(|endpoint| endpoint.id.clone())
            .collect();
        let mut in_a_call = Vec::new();
        for microphone in microphones {
            for (pid, active) in self.system.sessions(&microphone) {
                if active && let Some(path) = self.system.process_path(pid) {
                    in_a_call.push(path);
                }
            }
        }
        browsers.iter().any(|browser| {
            !in_a_call
                .iter()
                .any(|caller| caller.eq_ignore_ascii_case(browser))
        })
    }
}
