//! The live meters of the microphone in the capture APO path: the spectrum, the levels and the
//! voice chain's readings, which the effect measures inside Windows' audio engine and writes next
//! to its heartbeat while the control blob asks for them
//! ([`crossfx_core::apo::ApoCaptureMeters`]).
//!
//! They are asked for only while somebody looks at them — the app's
//! [`UiToAudio::KeepInputAwake`], which is the microphone's page in sight, or its
//! [`UiToAudio::WatchInputMeters`], a `crossfx --watch --meters` stream — and go to the input
//! lane's own meters, so that the window draws them as it draws a lane's.
//!
//! # The microphone nobody records
//!
//! Windows runs the effect only while some program records from the microphone. With nobody
//! recording there is nothing to show, so after [`LISTEN_AFTER`] without meters CrossFX opens the
//! microphone itself: an ordinary shared stream that is started and never read ([`Listener`]). No
//! sound comes out of it, none is kept, and Windows shows its microphone icon meanwhile, which the
//! page says. It is open only while the page is in sight, the session is the console's and not
//! locked, and the computer is awake, and it is closed before anything that needs the microphone's
//! graph to itself: the calibration's hold and its measurement. A stream that only reads the
//! meters never opens it: with nobody recording, that stream is told of silence.
//!
//! A refusal (Windows' microphone privacy setting, another program's exclusive hold) is said as it
//! is and tried again every [`LISTEN_RETRY`]. A microphone that is open and brings no meters is
//! closed after [`ANSWER_WITHIN`] until the page is opened again; one on which Windows still runs
//! the effect of CrossFX 1.2, which has no meters to give, is closed as soon as its heartbeat says
//! so.
//!
//! # The microphone held from before
//!
//! The effect passes a recording that began before the processing was switched on through as it is,
//! to its end. After [`HELD_FOR`] of that the page says so, and CrossFX does not open the microphone
//! itself, which would only keep that recording's graph alive. RAW streams are not judged: with the
//! meters of a RAW stream, or a RAW stream alone held from before, nothing is said.
//!
//! [`UiToAudio::KeepInputAwake`]: crossfx_core::messages::UiToAudio::KeepInputAwake
//! [`UiToAudio::WatchInputMeters`]: crossfx_core::messages::UiToAudio::WatchInputMeters

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crossfx_core::AudioStatus;
use crossfx_core::apo::{
    APO_CAPTURE_BLOB_MINOR_METERS, APO_CAPTURE_MODE_RAW, ApoAckState, ApoCaptureHeartbeat,
    ApoCaptureMeters, CaptureMetersState,
};
use crossfx_core::messages::Meters;

use super::{Engine, System, com};

/// How often the meters are read: every beat of the control loop's 33 ms, whose wakes may come a
/// little early.
const METERS_POLL: Duration = Duration::from_millis(30);
/// How often they are read for a `--watch --meters` stream alone, which is told of them four times
/// a second and may stay open for days. Well within the age at which a reading is no longer true
/// (`ApoCaptureMeters::fresh_at`, 0.5 s): the effect has written them anew by each read.
const METERS_POLL_WATCHED: Duration = Duration::from_millis(200);
/// How long the page stays without meters before CrossFX opens the microphone itself: longer than
/// an effect that runs already needs to hear the request and answer.
const LISTEN_AFTER: Duration = Duration::from_millis(700);
/// How long after a refusal the microphone is tried again.
const LISTEN_RETRY: Duration = Duration::from_secs(5);
/// How long an open microphone may bring no meters before it is closed.
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
/// For how long the effect is to pass sound on unprocessed, though told to process it, before that
/// is said: one that has just been told answers within a second.
const HELD_FOR: Duration = Duration::from_secs(3);
/// How long the word of an effect without meters is taken for true while nobody records: Windows
/// may load the new one before it is restarted, when its audio engine has nothing to do.
const OLD_EFFECT_FOR: Duration = Duration::from_secs(300);
/// How often the open microphone is looked at for having been taken away.
const LISTENER_LOOK: Duration = Duration::from_millis(500);
/// How long closing it is waited for: a Bluetooth headset may be switching its profile, and the
/// thread that opens it closes it by itself afterwards.
const LISTENER_CLOSES_WITHIN: Duration = Duration::from_millis(500);

/// Why the microphone could not be opened, or did not stay open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListenRefusal {
    /// Windows' privacy setting keeps programs from the microphone.
    Denied,
    /// Another program holds it in exclusive mode.
    InUse,
    /// Anything else: unplugged, the audio service away.
    Failed,
}

impl ListenRefusal {
    fn of(error: &windows_core::Error) -> Self {
        if error.code() == windows::Win32::Foundation::E_ACCESSDENIED {
            Self::Denied
        } else if com::is_device_in_use(error) {
            Self::InUse
        } else {
            Self::Failed
        }
    }

    const fn state(self) -> CaptureMetersState {
        match self {
            Self::Denied => CaptureMetersState::Denied,
            Self::InUse => CaptureMetersState::InUse,
            Self::Failed => CaptureMetersState::NoMicrophone,
        }
    }
}

/// Where a microphone opened for the meters stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Listening {
    Opening,
    Open,
    Refused(ListenRefusal),
}

/// A microphone kept open for the meters ([`System::listen_to_capture`]); dropping it closes it.
pub(crate) trait CaptureListener {
    fn listening(&self) -> Listening;
}

/// The microphone kept open by a thread of its own: opening one may take seconds (a Bluetooth
/// headset), which the control thread does not have.
pub(crate) struct Listener {
    /// Dropped to have the thread end.
    stop: Option<Sender<()>>,
    /// Disconnected once the stream is closed.
    closed: Receiver<()>,
    opened: Arc<OnceLock<()>>,
    refused: Arc<OnceLock<ListenRefusal>>,
}

impl Listener {
    /// Open the microphone `id` on a thread of its own; `None` when there is no thread to be had.
    pub(crate) fn start(id: &str) -> Option<Self> {
        let (stop, stopped) = channel();
        let (closing, closed) = channel::<()>();
        let opened = Arc::new(OnceLock::new());
        let refused = Arc::new(OnceLock::new());
        let id = id.to_owned();
        let (is_open, is_refused) = (Arc::clone(&opened), Arc::clone(&refused));
        std::thread::Builder::new()
            .name("crossfx-mic-meters".to_owned())
            .spawn(move || {
                // Gone when the thread ends, after the stream.
                let _closing = closing;
                if let Err(error) = listen(&id, &stopped, &is_open) {
                    log::info!("capture APO: the microphone for the live meters: {error}");
                    let _ = is_refused.set(ListenRefusal::of(&error));
                }
            })
            .map_err(|error| log::warn!("capture APO: no thread for the live meters: {error}"))
            .ok()?;
        Some(Self {
            stop: Some(stop),
            closed,
            opened,
            refused,
        })
    }
}

impl CaptureListener for Listener {
    fn listening(&self) -> Listening {
        match (self.refused.get(), self.opened.get()) {
            (Some(&refusal), _) => Listening::Refused(refusal),
            (None, Some(())) => Listening::Open,
            (None, None) => Listening::Opening,
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop = None;
        if self.closed.recv_timeout(LISTENER_CLOSES_WITHIN) == Err(RecvTimeoutError::Timeout) {
            log::info!(
                "capture APO: the microphone for the live meters is still opening; it closes when it has"
            );
        }
    }
}

/// The thread of a [`Listener`]: the stream, open until `stop` goes or Windows takes it away.
fn listen(id: &str, stop: &Receiver<()>, opened: &OnceLock<()>) -> windows_core::Result<()> {
    let _apartment = com::Apartment::join()?;
    let device = com::Enumerator::new()?.device(id)?;
    let stopped = |wait| stop.recv_timeout(wait) != Err(RecvTimeoutError::Timeout);
    let stream = device.open_unread_capture()?;
    // Let go of while it was opening: never started.
    if stopped(Duration::ZERO) {
        return Ok(());
    }
    stream.start()?;
    let _ = opened.set(());
    while !stopped(LISTENER_LOOK) {
        stream.check()?;
    }
    Ok(())
}

/// The live meters as the engine has them ([`Engine::tend_capture_meters`]).
#[derive(Default)]
pub(crate) struct CaptureMetersView {
    pub(crate) state: CaptureMetersState,
    /// The newest reading that is still true.
    latest: Option<ApoCaptureMeters>,
    last_read: Option<Instant>,
    /// Since when the page has been without meters.
    quiet_since: Option<Instant>,
    listener: Option<Box<dyn CaptureListener>>,
    /// When the listener was first seen open.
    open_since: Option<Instant>,
    /// The microphone the meters were last wanted of.
    target: Option<String>,
    /// Its last refusal, and when: kept when the page goes, so that opening it again and again
    /// does not try any sooner.
    refused: Option<(ListenRefusal, Instant)>,
    /// The microphone was open and brought no meters.
    no_answer: bool,
    /// When an effect without meters last spoke.
    old_effect: Option<Instant>,
    /// The lock in which the effect passes sound on unprocessed, the frames it had seen when that
    /// was first noticed, and when that was.
    held: Option<(u32, u64, Instant)>,
}

impl CaptureMetersView {
    /// Whether the readings are the microphone's now.
    pub(crate) const fn live(&self) -> Option<&ApoCaptureMeters> {
        self.latest.as_ref()
    }

    /// Close the microphone, if CrossFX has it open for the meters.
    fn close_listener(&mut self, why: &str) {
        self.open_since = None;
        if let Some(listener) = self.listener.take() {
            drop(listener);
            log::info!("capture APO: the microphone for the live meters is closed ({why})");
        }
    }

    /// Whether the effect that Windows has loaded is still taken for one without meters.
    fn believes_the_effect_old(&self, now: Instant) -> bool {
        self.old_effect
            .is_some_and(|since| now.saturating_duration_since(since) < OLD_EFFECT_FOR)
    }

    /// Whether a program has recorded for [`HELD_FOR`] through a lock from before the processing was
    /// switched on: `beat` is the effect's word of now, `None` unless it says that it passes the
    /// sound on as it is and has processed none in this lock.
    fn note_held(&mut self, beat: Option<&ApoCaptureHeartbeat>, now: Instant) -> bool {
        let Some(beat) = beat else {
            self.held = None;
            return false;
        };
        let first = (beat.lock_serial, beat.frames_total, now);
        let (_, frames, since) = *self.held.insert(
            self.held
                .filter(|(lock, ..)| *lock == beat.lock_serial)
                .unwrap_or(first),
        );
        beat.frames_total > frames && now.saturating_duration_since(since) >= HELD_FOR
    }

    /// What is to be done with no meters to show, at `now`: the state to report, and whether the
    /// microphone is to be opened.
    fn without_meters(&mut self, now: Instant) -> (CaptureMetersState, bool) {
        let quiet_since = *self.quiet_since.get_or_insert(now);
        let passed = |since: Instant, time| now.saturating_duration_since(since) >= time;
        if self.believes_the_effect_old(now) {
            self.close_listener("Windows still runs the effect of an earlier version");
            return (CaptureMetersState::OldEffect, false);
        }
        self.old_effect = None;
        if self.no_answer {
            return (CaptureMetersState::NoAnswer, false);
        }
        let before = self.refused.map(|(refusal, _)| refusal.state());
        let waiting = before.unwrap_or(CaptureMetersState::Waiting);
        match self.listener.as_ref().map(|listener| listener.listening()) {
            Some(Listening::Refused(refusal)) => {
                self.close_listener("it was refused or taken away");
                self.refused = Some((refusal, now));
                (refusal.state(), false)
            }
            Some(Listening::Opening) => (waiting, false),
            Some(Listening::Open) => {
                self.refused = None;
                let since = (*self.open_since.get_or_insert(now)).max(quiet_since);
                if passed(since, ANSWER_WITHIN) {
                    self.close_listener("no meters came");
                    self.no_answer = true;
                    return (CaptureMetersState::NoAnswer, false);
                }
                (CaptureMetersState::Waiting, false)
            }
            None => {
                let retry = self.refused.is_none_or(|(_, at)| passed(at, LISTEN_RETRY));
                (waiting, retry && passed(quiet_since, LISTEN_AFTER))
            }
        }
    }
}

impl<S: System> Engine<S> {
    /// Whether the effect is asked for its live meters: somebody looks at them, in the window or
    /// on a `--watch --meters` stream, and the effect is what processes the microphone. CrossFX may
    /// open the microphone for them only for the window ([`Self::tend_capture_meters`]).
    pub(super) fn capture_meters_wanted(&self) -> bool {
        (self.recorders.awake || self.capture_meters_watched)
            && !self.locked
            && !self.capture_measurement
            && self.lanes.input.stream.is_none()
            && self.should_engage_capture()
    }

    /// The control loop's beat for the meters: read them, show them, and open or close the
    /// microphone for them (module docs). After the blob was written, so that a request is out.
    pub(super) fn tend_capture_meters(&mut self, now: Instant) {
        let target = self
            .capture_session
            .active_endpoint
            .clone()
            .filter(|_| self.capture_session.engaged && self.capture_meters_wanted());
        let Some(target) = target else {
            self.leave_capture_meters("nobody looks at them, or the effect does not process");
            return;
        };
        let page = self.recorders.awake;
        let poll = if page {
            METERS_POLL
        } else {
            METERS_POLL_WATCHED
        };
        let view = &self.capture_meters;
        if view
            .last_read
            .is_some_and(|at| now.saturating_duration_since(at) < poll)
        {
            return;
        }
        self.capture_meters.last_read = Some(now);
        if self.capture_meters.target.as_deref() != Some(target.as_str()) {
            self.capture_meters.target = Some(target.clone());
            self.capture_meters.refused = None;
        }
        let now_ft = self.system.now_filetime();
        // An effect at work writes its heartbeat before any meters, and the heartbeats are read
        // anyway: with none fresh nobody records, and a stream spares the audio service the
        // question. The page asks all the same, so as not to be a heartbeat's poll late.
        let asks = page || self.capture_heartbeats.fresh(now_ft).next().is_some();
        // The ordinary object's first: what a RAW stream gets is another program's own choice.
        let meters = [false, true].into_iter().filter(|_| asks).find_map(|raw| {
            self.system
                .read_capture_meters(&target, raw)
                .filter(|meters| meters.fresh_at(now_ft))
        });
        if let Some(meters) = meters {
            let view = &mut self.capture_meters;
            view.latest = Some(meters);
            view.quiet_since = None;
            view.held = None;
            view.refused = None;
            view.old_effect = None;
            view.no_answer = false;
            // Said of CrossFX's own stream only while there is one: Windows may have refused it, or
            // taken it away, while another program's brought the meters.
            let listening = view.listener.as_ref().map(|listener| listener.listening());
            if matches!(listening, Some(Listening::Refused(_))) {
                view.close_listener("it was refused or taken away");
            }
            view.state = if listening == Some(Listening::Open) {
                CaptureMetersState::Listening
            } else {
                CaptureMetersState::Live
            };
            if let Some(dsp) = self.lanes.input.dsp.as_mut() {
                dsp.write_synthetic_meters(meters.meters);
            }
            return;
        }
        self.silence_capture_meters();
        // An effect that has read a blob says which version of it it knows.
        let mut fresh = self
            .capture_heartbeats
            .fresh(now_ft)
            .filter(|heartbeat| heartbeat.applied_generation != 0)
            .peekable();
        if fresh.peek().is_some() {
            let old = fresh.all(|beat| beat.applied_minor < APO_CAPTURE_BLOB_MINOR_METERS);
            self.capture_meters.old_effect = old.then_some(now);
        }
        let ordinary: Vec<_> = self
            .capture_heartbeats
            .fresh(now_ft)
            .filter(|beat| beat.mode != APO_CAPTURE_MODE_RAW)
            .collect();
        let passed_on = ordinary
            .iter()
            .all(|beat| beat.state == ApoAckState::Disengaged && beat.processed_frames == 0);
        let beat = ordinary
            .first()
            .filter(|_| passed_on && self.capture_meters.old_effect.is_none());
        let held = self.capture_meters.note_held(beat, now);
        if beat.is_some() {
            // Opening the microphone here would only join the same lock, and hold it longer.
            let view = &mut self.capture_meters;
            view.close_listener("a program holds it from before the processing was switched on");
            view.quiet_since = None;
            view.state = if held {
                CaptureMetersState::HeldBefore
            } else {
                CaptureMetersState::Waiting
            };
            return;
        }
        // Only the page in sight is a reason to open the microphone, and its moment without
        // meters starts when it comes. Of the reasons there are none, a stream is told the one
        // that is learnt from another program's recording.
        if !page {
            let view = &mut self.capture_meters;
            view.quiet_since = None;
            view.state = if view.believes_the_effect_old(now) {
                CaptureMetersState::OldEffect
            } else {
                CaptureMetersState::Waiting
            };
            return;
        }
        let (state, open) = self.capture_meters.without_meters(now);
        self.capture_meters.state = state;
        if open {
            log::info!(
                "capture APO: nobody records from {}; it is opened, unread, for the live meters",
                self.friendly_name(&target)
            );
            self.capture_meters.listener = self.system.listen_to_capture(&target);
            if self.capture_meters.listener.is_none() {
                self.capture_meters.refused = Some((ListenRefusal::Failed, now));
            }
        }
    }

    /// The microphone is let go of and the meters fall silent. What was learnt of an effect
    /// without meters, and the last refusal, are kept.
    pub(super) fn leave_capture_meters(&mut self, why: &str) {
        self.capture_meters.close_listener(why);
        self.silence_capture_meters();
        self.capture_meters = CaptureMetersView {
            old_effect: self.capture_meters.old_effect,
            target: self.capture_meters.target.take(),
            refused: self.capture_meters.refused,
            ..CaptureMetersView::default()
        };
    }

    /// A `--watch --meters` stream came, or the last one went
    /// (`UiToAudio::WatchInputMeters`). The blob that asks the effect, or no longer does, is
    /// written by the control loop as for the page.
    pub(super) fn watch_capture_meters(&mut self, watched: bool) {
        self.capture_meters_watched = watched;
        if !self.recorders.awake && !watched {
            self.leave_capture_meters("nobody reads them any more");
        }
    }

    /// Forget what was learnt of the effect that Windows has loaded: it may be another now.
    pub(super) fn forget_old_capture_effect(&mut self) {
        self.capture_meters.old_effect = None;
    }

    /// The last reading is no longer true: silence, once.
    fn silence_capture_meters(&mut self) {
        if self.capture_meters.latest.take().is_some()
            && let Some(dsp) = self.lanes.input.dsp.as_mut()
        {
            dsp.write_synthetic_meters(Meters {
                sample_rate: crate::DEFAULT_SAMPLE_RATE,
                ..Meters::default()
            });
        }
    }

    /// The heartbeat of the effect while it processes the microphone; `None` while the lane has a
    /// stream of its own, or nobody records. It is read whether or not the microphone's page is
    /// in sight, unlike the meters: what the lane is said to do must not depend on who looks.
    pub(super) fn capture_effect_at_work(&self) -> Option<&ApoCaptureHeartbeat> {
        self.capture_last_heartbeat.as_ref().filter(|_| {
            self.capture_session.engaged
                && self.capture_hb_view.processing
                && self.lanes.input.stream.is_none()
        })
    }

    /// The input lane's status while the effect stands in for a stream of its own; `None` when it
    /// does not. `capture_raw` stays `None`: CrossFX has captured nothing. As with the output's
    /// effect, the seconds count from the effect's last lock.
    pub(super) fn capture_lane_status(&self) -> Option<AudioStatus> {
        let heartbeat = self.capture_effect_at_work()?;
        let rate = match heartbeat.sample_rate {
            0 => crate::DEFAULT_SAMPLE_RATE,
            rate => rate,
        };
        Some(AudioStatus {
            processing: true,
            sample_rate: rate,
            channels: u16::try_from(heartbeat.channels).unwrap_or(1).max(1),
            processed_secs: heartbeat.processed_frames / u64::from(rate),
            ..AudioStatus::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Listening);

    impl CaptureListener for Fake {
        fn listening(&self) -> Listening {
            self.0
        }
    }

    fn view(listening: Option<Listening>) -> CaptureMetersView {
        CaptureMetersView {
            listener: listening.map(|at| Box::new(Fake(at)) as Box<dyn CaptureListener>),
            ..CaptureMetersView::default()
        }
    }

    #[test]
    fn the_microphone_is_opened_after_a_moment_without_meters() {
        let start = Instant::now();
        let mut view = view(None);
        let waiting = CaptureMetersState::Waiting;
        assert_eq!(view.without_meters(start), (waiting, false));
        let almost = LISTEN_AFTER.saturating_sub(Duration::from_millis(1));
        assert_eq!(view.without_meters(start + almost), (waiting, false));
        assert_eq!(view.without_meters(start + LISTEN_AFTER), (waiting, true));
    }

    #[test]
    fn a_refusal_says_why_and_is_not_repeated_before_its_time() {
        for (refusal, state) in [
            (ListenRefusal::Denied, CaptureMetersState::Denied),
            (ListenRefusal::InUse, CaptureMetersState::InUse),
            (ListenRefusal::Failed, CaptureMetersState::NoMicrophone),
        ] {
            let start = Instant::now();
            let mut view = view(Some(Listening::Refused(refusal)));
            assert_eq!(view.without_meters(start), (state, false));
            assert!(view.listener.is_none());
            let almost = LISTEN_RETRY.saturating_sub(Duration::from_millis(1));
            assert_eq!(view.without_meters(start + almost), (state, false));
            assert_eq!(view.without_meters(start + LISTEN_RETRY), (state, true));
            // Still said while it is tried again.
            view.listener = Some(Box::new(Fake(Listening::Opening)));
            assert_eq!(view.without_meters(start + LISTEN_RETRY), (state, false));
        }
    }

    #[test]
    fn a_microphone_that_brings_no_meters_is_closed_for_good() {
        let start = Instant::now();
        let mut view = view(Some(Listening::Open));
        let waiting = CaptureMetersState::Waiting;
        assert_eq!(view.without_meters(start), (waiting, false));
        let later = start + ANSWER_WITHIN;
        let no_answer = (CaptureMetersState::NoAnswer, false);
        assert_eq!(view.without_meters(later), no_answer);
        assert!(view.listener.is_none());
        assert_eq!(view.without_meters(later + LISTEN_RETRY * 9), no_answer);
    }

    #[test]
    fn an_effect_without_meters_closes_it_and_is_believed_for_a_while() {
        let start = Instant::now();
        let mut view = view(Some(Listening::Open));
        view.old_effect = Some(start);
        let old = (CaptureMetersState::OldEffect, false);
        assert_eq!(view.without_meters(start), old);
        assert!(view.listener.is_none());
        let almost = OLD_EFFECT_FOR.saturating_sub(Duration::from_millis(1));
        assert_eq!(view.without_meters(start + almost), old);
        assert!(view.without_meters(start + OLD_EFFECT_FOR).1);
    }
}
