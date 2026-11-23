//! The control thread's side of the microphone lane's echo canceller: where its far end comes
//! from, when the microphone's stream is restarted for it, and what the GUI is told
//! ([`crossfx_core::messages::AudioToUi::EchoCancel`]).
//!
//! # The far device
//!
//! The far end is a loopback of the real playback endpoint the user hears, chosen by
//! [`super::endpoints::far_end`] from the user's pick, the devices a call application plays to,
//! the output lane's device, the defaults and the last device the output lane played to. The facts
//! it takes are read on the control thread: the processes that record from CrossFX's cable (the
//! cable's recorder watch, `super::com::SessionWatch::recorders`) and, on every real playback
//! endpoint, the processes that play to it (`super::com::Device::playing`) — asked again whenever
//! who records changes, the endpoints are read, and every [`CALLS_CHECK`] while the canceller is
//! wanted. A choice other than the one the microphone's stream runs with restarts that stream with
//! the new one (`super::stream::EchoPlan`): the far end's loopback is opened and the canceller
//! built before a stream's loop, never inside it.
//!
//! # A far device that cannot be had
//!
//! A far device held in exclusive mode, or whose loopback could not be opened, leaves the
//! microphone running without the canceller (`super::stream::EchoState`); one that went while the
//! stream ran leaves the canceller fed with silence. Either way the running stream is not touched:
//! on the supervisor's backoff the control thread has a loopback of the device opened and closed
//! (`super::System::probe_far_end`, on a thread of the probe's own, waited for at most a second),
//! and only when that succeeds restarts the microphone's stream.
//! A loopback that went on a device that is still there — a Bluetooth headset that changed its
//! format, the audio engine reset under it — starts the next canceller from the delay hint of the
//! new streams, never from the one the last canceller learnt (our check of Qwen's Q3 report, F3).
//!
//! # The report
//!
//! `(running, detail)` in the Linux engine's terms (`crate::aec`): running while the stream's
//! canceller is fed by its loopback; not running, with an empty detail, while echo cancellation is
//! off or the microphone is closed (nobody records), or the stream is still starting; otherwise
//! with one of the texts below, which the app recognises (`echo_cancel_trouble`). Sent at once in
//! answer to `SetEchoCancel`, and again whenever it changes.

use std::time::{Duration, Instant};

use super::endpoints::FarChoice;
use super::stream::EchoState;

/// How long a far device may be missing before the report says so: a rebuild's length, as on
/// Linux (`crate::aec`'s `SPEAKERS_GRACE`).
pub(crate) const SPEAKERS_GRACE: Duration = Duration::from_secs(1);

/// How often the devices a call application plays to are asked again while the canceller is
/// wanted: a call application opens its playback a moment after its recording, and its sessions'
/// starts and stops on the playback endpoints are not followed.
pub(crate) const CALLS_CHECK: Duration = Duration::from_secs(2);

/// How often the running canceller's findings are sent ([`crossfx_core::messages::EchoCancelStats`]).
pub(crate) const STATS_EVERY: Duration = Duration::from_secs(1);

/// How long a microphone stream restarted after a far-end probe must run its canceller before the
/// probes' backoff is forgiven. A loopback that opens and fails again a moment later (a
/// Bluetooth endpoint flipping profiles, a driver returning buffer errors) is retried on a
/// growing backoff rather than every 200 ms: each restart is a hole in the user's voice.
pub(crate) const FAR_STABLE: Duration = Duration::from_secs(30);

/// How long a new choice of the far device ("Echo reference", or what the rules choose: the call
/// application's device, the output lane's, the defaults) must hold before a running microphone
/// stream is restarted for it (the owner's answer of 2026-11-23, «Да, 0,5 с», to Q3-F10). A
/// choice that changes back within it restarts nothing, and another change starts the wait again:
/// a flickering device costs no holes in the user's voice. Waited on the control thread's own
/// beats (its 200 ms tick and every settle), never by blocking: the restart comes at the first
/// settle after the hold, so within a tick of it. A stream that starts takes the choice at once.
pub(crate) const FAR_CHANGE_HOLD: Duration = Duration::from_millis(500);

/// The far device is gone, or its loopback could not be opened, for longer than
/// [`SPEAKERS_GRACE`]: the Linux text, which the app knows.
pub(crate) const WAITING_FOR_SPEAKERS: &str = "waiting for the speakers";
/// Another application holds the far device in exclusive mode.
pub(crate) const SPEAKERS_IN_USE: &str = "the speakers are in use by another application";
/// No device to take the far end from (`super::endpoints::FarChoice::Nothing`): the pick under
/// "Echo reference" is the remedy.
pub(crate) const NO_REFERENCE: &str = "no device to take the echo from";
/// The far end's loopback failed while the stream ran, otherwise than by going: the Linux text.
pub(crate) const STOPPED: &str = "the echo canceller stopped unexpectedly";
/// The canceller could not be built for the two streams' formats (it takes every rate a device can
/// have once the microphone is opened at 48 kHz, so this is not expected).
pub(crate) const REFUSED: &str = "the echo canceller does not take these devices' formats";

/// What the microphone's stream is, as the report needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Microphone {
    /// Closed: nobody records, or the lane is off.
    Closed,
    /// Running without a canceller.
    Plain,
    /// Running with one, which the stream thread found so.
    Cancelling(EchoState),
}

/// The report: `(running, detail)`. `missing_overdue` says that the far device has been missing
/// (gone, or not opened) for longer than [`SPEAKERS_GRACE`].
pub(crate) fn report(
    on: bool,
    microphone: Microphone,
    choice: &FarChoice,
    missing_overdue: bool,
) -> (bool, String) {
    if !on {
        return (false, String::new());
    }
    let detail = match microphone {
        Microphone::Closed => "",
        Microphone::Plain => match choice {
            FarChoice::Nothing { .. } => NO_REFERENCE,
            // On its way to a restart with it.
            FarChoice::Device { .. } => "",
        },
        Microphone::Cancelling(state) => match state {
            EchoState::Running => return (true, String::new()),
            EchoState::Off | EchoState::Starting => "",
            EchoState::FarInUse => SPEAKERS_IN_USE,
            EchoState::FarUnavailable | EchoState::FarGone if missing_overdue => {
                WAITING_FOR_SPEAKERS
            }
            EchoState::FarUnavailable | EchoState::FarGone => "",
            EchoState::FarFailed => STOPPED,
            EchoState::Refused => REFUSED,
        },
    };
    (false, detail.to_owned())
}

/// Whether a stream in `state` waits for its far device: tried again on the backoff.
pub(crate) const fn waits_for_far(state: EchoState) -> bool {
    matches!(
        state,
        EchoState::FarInUse | EchoState::FarUnavailable | EchoState::FarGone | EchoState::FarFailed
    )
}

/// Whether a stream in `state` lost a loopback it had: the next canceller on the same device
/// starts from the new streams' hint, not from the delay this one learnt (Q3-F3).
pub(crate) const fn lost_its_loopback(state: EchoState) -> bool {
    matches!(state, EchoState::FarGone | EchoState::FarFailed)
}

/// What the control thread keeps of the canceller between its streams.
#[derive(Debug)]
pub(crate) struct FarEnd {
    /// The user's pick under "Echo reference" (`UiToAudio::SetEchoReference`).
    pub(crate) pick: Option<String>,
    /// The last real device the output lane targeted this run, kept when a detach cleared it.
    pub(crate) last_output: Option<String>,
    /// The real playback endpoints a process recording from CrossFX's cable plays to, as last
    /// asked; and when they are to be asked again.
    pub(crate) calls: Vec<String>,
    pub(crate) calls_due: bool,
    pub(crate) next_calls: Option<Instant>,
    /// The choice as last made.
    pub(crate) choice: FarChoice,
    /// Since when the running stream's far device has been missing or refused.
    pub(crate) waiting_since: Option<Instant>,
    /// The probes of a far device that could not be had: how many in a row, and when the next.
    pub(crate) attempts: u32,
    pub(crate) next_probe: Option<Instant>,
    /// Since when the running stream's canceller has been fed without a break ([`FAR_STABLE`]).
    pub(crate) running_since: Option<Instant>,
    /// The next stream's canceller starts from the hint (Q3-F3).
    pub(crate) forget_learnt: bool,
    /// What the GUI was last told.
    pub(crate) reported: Option<(bool, String)>,
    /// When the canceller's findings were last sent.
    pub(crate) stats_at: Option<Instant>,
    /// A far device chosen otherwise than the running microphone stream's (its ID, `None` for no
    /// far device), and since when: the change waits [`FAR_CHANGE_HOLD`] ([`FarEnd::holds`]).
    pub(crate) change: Option<(Option<String>, Instant)>,
}

impl Default for FarEnd {
    fn default() -> Self {
        Self {
            pick: None,
            last_output: None,
            calls: Vec::new(),
            calls_due: true,
            next_calls: None,
            choice: FarChoice::Nothing { ambiguous: false },
            waiting_since: None,
            attempts: 0,
            next_probe: None,
            running_since: None,
            forget_learnt: false,
            reported: None,
            stats_at: None,
            change: None,
        }
    }
}

impl FarEnd {
    /// The report, if it differs from what the GUI was last told — remembered as told.
    pub(crate) fn news(&mut self, report: (bool, String)) -> Option<(bool, String)> {
        if self.reported.as_ref() == Some(&report) {
            return None;
        }
        self.reported = Some(report.clone());
        Some(report)
    }

    /// The report whether or not it is news: the answer the sender of `SetEchoCancel` waits for.
    pub(crate) fn answer(&mut self, report: (bool, String)) -> (bool, String) {
        self.reported = Some(report.clone());
        report
    }

    /// Whether a running microphone stream whose canceller takes its far end from `running`
    /// keeps it, at `now`, while `wanted` is chosen (`None`: no far device): `false` when the two
    /// are the same, or when `wanted` has been chosen for [`FAR_CHANGE_HOLD`] — the stream is then
    /// restarted for it — and `true` meanwhile. A choice other than the one waited for starts the
    /// wait again; one back to `running` ends it.
    pub(crate) fn holds(
        &mut self,
        running: Option<&str>,
        wanted: Option<&str>,
        now: Instant,
    ) -> bool {
        if running == wanted {
            self.change = None;
            return false;
        }
        match &self.change {
            Some((to, since)) if to.as_deref() == wanted => {
                now.saturating_duration_since(*since) < FAR_CHANGE_HOLD
            }
            _ => {
                self.change = Some((wanted.map(str::to_owned), now));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasapi::endpoints::FarRule;

    fn device() -> FarChoice {
        FarChoice::Device {
            id: "speakers".to_owned(),
            rule: FarRule::OutputLane,
        }
    }

    /// Q3-F10, «Да, 0,5 с»: a new far device is waited for [`FAR_CHANGE_HOLD`]; a flip back
    /// within it ends the wait, another change starts it again, and the same device never waits.
    #[test]
    fn a_new_far_device_is_held_for_half_a_second_and_a_flip_back_ends_the_wait() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut far = FarEnd::default();
        assert!(
            !far.holds(Some("a"), Some("a"), at(0)),
            "nothing to wait for"
        );
        assert_eq!(far.change, None);
        // A to B: held until B has been chosen for the whole hold, then let go.
        assert!(far.holds(Some("a"), Some("b"), at(0)));
        assert!(far.holds(Some("a"), Some("b"), at(200)));
        assert!(far.holds(Some("a"), Some("b"), at(499)));
        assert!(!far.holds(Some("a"), Some("b"), at(500)));
        // B, back to A within the hold: nothing to restart, and the wait is over.
        let mut far = FarEnd::default();
        assert!(far.holds(Some("a"), Some("b"), at(0)));
        assert!(!far.holds(Some("a"), Some("a"), at(300)));
        assert_eq!(far.change, None);
        assert!(
            far.holds(Some("a"), Some("b"), at(400)),
            "B again: a new wait"
        );
        assert!(far.holds(Some("a"), Some("b"), at(800)));
        assert!(!far.holds(Some("a"), Some("b"), at(900)));
        // B then C: C waits its own hold from when it was chosen.
        let mut far = FarEnd::default();
        assert!(far.holds(Some("a"), Some("b"), at(0)));
        assert!(far.holds(Some("a"), Some("c"), at(300)));
        assert!(far.holds(Some("a"), Some("c"), at(600)));
        assert!(!far.holds(Some("a"), Some("c"), at(800)));
        // No far device chosen, or one chosen where there was none: a change like any other.
        let mut far = FarEnd::default();
        assert!(far.holds(Some("a"), None, at(0)));
        assert!(!far.holds(Some("a"), None, at(500)));
        let mut far = FarEnd::default();
        assert!(far.holds(None, Some("a"), at(0)));
        assert!(!far.holds(None, Some("a"), at(500)));
        assert_eq!(
            FAR_CHANGE_HOLD,
            Duration::from_millis(500),
            "the owner's 0.5 s"
        );
    }

    /// Design §5's table: running only while the canceller is fed; off, closed or starting is
    /// nothing to explain; each trouble with its own text, the speakers' wait only after the grace.
    #[test]
    fn the_report_runs_only_while_fed_and_names_each_trouble() {
        let none = FarChoice::Nothing { ambiguous: false };
        let ambiguous = FarChoice::Nothing { ambiguous: true };
        let quiet = (false, String::new());
        let says = |text: &str| (false, text.to_owned());
        let cancelling = Microphone::Cancelling;
        assert_eq!(
            report(false, cancelling(EchoState::Running), &device(), false),
            quiet
        );
        assert_eq!(
            report(true, Microphone::Closed, &none, true),
            quiet,
            "no stream"
        );
        assert_eq!(
            report(true, Microphone::Plain, &none, false),
            says(NO_REFERENCE)
        );
        assert_eq!(
            report(true, Microphone::Plain, &ambiguous, false),
            says(NO_REFERENCE)
        );
        assert_eq!(report(true, Microphone::Plain, &device(), false), quiet);
        assert_eq!(
            report(true, cancelling(EchoState::Running), &device(), true),
            (true, String::new())
        );
        assert_eq!(
            report(true, cancelling(EchoState::Starting), &device(), false),
            quiet
        );
        assert_eq!(
            report(true, cancelling(EchoState::FarInUse), &device(), false),
            says(SPEAKERS_IN_USE)
        );
        for state in [EchoState::FarGone, EchoState::FarUnavailable] {
            assert_eq!(report(true, cancelling(state), &device(), false), quiet);
            assert_eq!(
                report(true, cancelling(state), &device(), true),
                says(WAITING_FOR_SPEAKERS)
            );
        }
        assert_eq!(
            report(true, cancelling(EchoState::FarFailed), &device(), false),
            says(STOPPED)
        );
        assert_eq!(
            report(true, cancelling(EchoState::Refused), &device(), false),
            says(REFUSED)
        );
        // The Linux texts the app already knows, verbatim.
        assert_eq!(WAITING_FOR_SPEAKERS, "waiting for the speakers");
        assert!(STOPPED.contains("stopped unexpectedly"));
    }

    #[test]
    fn news_is_told_once_and_an_answer_always() {
        let mut far = FarEnd::default();
        let running = (true, String::new());
        assert_eq!(far.news(running.clone()), Some(running.clone()));
        assert_eq!(far.news(running.clone()), None);
        assert_eq!(far.answer(running.clone()), running);
        let busy = (false, SPEAKERS_IN_USE.to_owned());
        assert_eq!(far.news(busy.clone()), Some(busy));
        assert!(waits_for_far(EchoState::FarInUse));
        assert!(!waits_for_far(EchoState::Running));
        assert!(
            !waits_for_far(EchoState::Refused),
            "a format is not tried again"
        );
        assert!(lost_its_loopback(EchoState::FarGone));
        assert!(!lost_its_loopback(EchoState::FarInUse), "never had one");
    }
}
