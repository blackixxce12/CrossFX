//! The Windows backend: WASAPI, the way FxSound for Windows itself plays.
//!
//! ```text
//!  OUTPUT LANE
//!
//!  apps ──► virtual playback device, made the default for the two playback roles (IPolicyConfig)
//!                │  WASAPI loopback capture (AUDCLNT_STREAMFLAGS_LOOPBACK)
//!                ▼
//!           lane DSP: the music chain (crate::lane_dsp, the Linux lanes' own)
//!                │  ring, with the drift between the two clocks taken out (ring.rs)
//!                ▼  WASAPI shared-mode render, converted to the device's format
//!           the user's real speakers
//!
//!  INPUT LANE
//!
//!           the user's real microphone
//!                │  WASAPI shared-mode capture, at 48 kHz
//!                ▼
//!           lane DSP: the voice chain
//!                │  ring
//!                ▼  WASAPI shared-mode render
//!           a virtual cable's playback side ──► its recording side, made the default
//!                                               recording device ──► apps
//! ```
//!
//! This is `audiopassthru/` (`docs/spec/12-audio-io.md` §1–§16) on CrossFX's engine contract:
//! the same [`EngineHandle`], the same [`UiToAudio`] and [`AudioToUi`] with the meanings the
//! Linux engine gives them (`crate::engine`), and the same lane DSP, device rules and paths to the
//! GUI. Only what sits between the chain and the devices is Windows'.
//!
//! # The virtual devices
//!
//! CrossFX stands on a virtual device that is installed: FxSound LLC's driver
//! ("FxSound Speakers"), from CrossFX's setup (item 3.4) or the original FxSound, and otherwise a virtual
//! cable — VB-Audio's or Virtual Audio Cable ([`endpoints`], which says how each is found). The
//! input lane needs a cable of its own besides. With none for a lane the lane is not half-run: it
//! reports [`AudioError::NoVirtualDevice`] (the output lane) or
//! [`AudioError::NoVirtualInputDevice`] (the input lane) — or
//! [`AudioError::VirtualInputDeviceInUse`], when the input lane's cable is there but the user's —
//! and processes nothing. No endpoint of FxSound's driver, and neither side of a cable a lane
//! stands on, is ever offered as a device to pick; a cable no lane stands on is offered like any
//! other device, as every endpoint but its driver's is to the original: a user who picks one in
//! CrossFX has it played to, and the default given back there. The device rules come to such a
//! cable only where the user chose it, though — picked it, had the settings remember it, or made it
//! the system's default themselves ([`Engine::device_infos`], "Whose default it is"): a cable just
//! installed is never "a device just added", nor the "first device there is" of a lane or of a
//! hand-back, nor the session default Windows gave it, any of which would send the system's sound
//! into it. The microphone never takes a cable the user has in use, and a default the speakers'
//! lane finds on its cable already, put there by the user rather than by a run of CrossFX's or by
//! Windows, stays theirs.
//!
//! # The sound mode
//!
//! Which of the two the output lane stands on is the sound mode's (item 3.5; the selector design
//! §7.5, §7.6): the user's choice — `auto` or one of the four entries, from the settings
//! (`StartOptions::audio_mode`) and [`UiToAudio::SetAudioMode`] — resolved by
//! `crossfx_core::audio_mode::resolve` on the driver's facts (`driver::facts`, through
//! `Engine::driver_facts`): each FxSound devnode's provenance by CrossFX's record and tag, its
//! state and problem code, the install's and the edition's facts, and the console rule
//! (`other_session`). `endpoints::lane_facts` and `endpoints::plan_auto` know none of that — every
//! FxSound endpoint working and entry 4's unless listed — and serve only the read-only probe and
//! the tests; whatever else tells the mode (`--status`, `--self-test`: S3) builds on the engine's
//! resolution ([`AudioToUi::AudioMode`]) or on the same `driver::facts`. `auto` takes FxSound's
//! driver before a cable, as 1.0 did; an explicit entry that cannot run falls back to `auto`
//! without it, and the choice stays. The APO is CrossFX 1.2's: its facts are
//! `NotShipped`, so it never runs. Only a change of the effective entry moves the output lane, to
//! the endpoints `endpoints::plan` allows it ([`endpoints::OutputKinds`]), the virtual device it
//! leaves handed back first; the GUI is told every new resolution ([`AudioToUi::AudioMode`]). The
//! microphone lane takes cables in every mode, and only moves when the output lane takes its
//! cable — either of VB-CABLE's two playback endpoints into its one recording side.
//!
//! # Whose default it is
//!
//! Windows moves defaults by itself. A device just installed is given the first chance at every
//! role of its direction — an endpoint that has never been the default is compared first
//! (Microsoft's "Default Audio Endpoint Selection") — so a virtual cable installed for CrossFX's
//! microphone can take the speakers' default and the microphone's, and the machine falls silent;
//! and a device that goes has its roles fall back to another, a cable among them. Neither is the
//! user's choice, and on a cable neither is a device anyone hears. A cable's being the default is
//! therefore never taken for the user's choice of it by itself: a default on a cable is the user's
//! only on evidence that they chose it ([`Engine::windows_default`]), and Windows' otherwise.
//!
//! The evidence is that the user picked the cable in CrossFX — the saved device the app announces
//! at the start is such a pick — that the settings remember it as the default from before CrossFX
//! ([`Engine::remembers`]), or that a run of CrossFX saw the desktop move that role's default onto
//! it: from a device still there, onto a cable listed for longer than [`PICK_WAIT`] already and no
//! lane of CrossFX stands on, and not while the original FxSound ran ([`Engine::decide_default`]).
//! That last is the user's word on one role, which CrossFX's record keeps across runs for as long
//! as the role stays there ([`record`]). Following the system's default, the lane follows such a
//! pick of a playback role, and the app saves it as the lane's device; while a ranking decides the
//! lane's device, the pick is left with the user, on the cable, through the run and after it. A
//! later start takes the roles its lane takes for CrossFX, as it takes any default, and gives them
//! back to the lane's own device as it ends; what stays the user's is the cable — remembered as
//! the default from before CrossFX, and left alone by the microphone — and any role CrossFX does
//! not take, left on it. What the rules chose, played to or found the default on by themselves
//! says nothing: a cable they came to by mistake would otherwise be the user's for good.
//!
//! So a default found on a cable at the start with none of that, one moved onto a cable as the
//! cable arrived, as a fallback, onto a cable a lane stands on, or while the original runs, and one
//! moved to an endpoint that could not be read in time and turns out to be a cable, are Windows' —
//! where each role was before kept ([`defaults::Placements`]). A move of Windows' is no pick: no
//! lane follows it, nothing is saved ([`AudioToUi::DesktopPick`] is never sent for it), and the
//! cable is free for CrossFX's lanes, as any cable nobody uses is. Wherever CrossFX is in such a
//! default's path — the lane of its direction holds its claim, or the cable is one a lane stands
//! on, whatever plays into which is recorded with the voice, or whose recording side records the
//! desktop the speakers' lane sends into it — CrossFX puts it back, while the lane runs and as it
//! ends ([`Engine::put_placements_back`]): a role the claim holds is taken back, any other goes back
//! where it was, and, with nowhere known, where the defaults are given back to; never onto a cable
//! nobody chose. One found so at the start waits for the app's first word, which may be the
//! settings' word that the cable is the user's. A lane that stands on such a cable adopts the roles
//! it finds on its endpoint, as it adopts the default a killed run left, and gives them back to a
//! real device; neither the settings ([`AudioToUi::RememberedDefault`]) nor a hand-back ever names a
//! cable nobody chose, and where the role was before is the session default the device rules
//! read. A default Windows put on a cable no lane uses, in a direction whose lane holds nothing, is
//! left where Windows put it: CrossFX is not in that path.
//!
//! # The default devices
//!
//! A lane that is running — or, the input lane, waiting on its cable for a recorder ("The
//! microphone") — and wants the default ([`StartOptions::want_default`],
//! [`UiToAudio::SetAsDefault`]) makes its virtual endpoint the default of its direction — the
//! output lane for the two playback roles, leaving calls on the device the user set for them as
//! the original does, the input lane for every role ([`Role::claimed_by`]) — remembering each
//! role's default first, and saying what it was ([`AudioToUi::RememberedDefault`]) so that the
//! settings keep it, and gives each back when it stops: on [`UiToAudio::Shutdown`], on
//! [`UiToAudio::DetachLane`], on `SetAsDefault` with `want: false` (the power off: the sound goes
//! straight to the speakers, and the lane stops), and whenever it ends for good. The playback roles
//! go back to the lane's device, the input lane's communications role to where calls recorded
//! from before ([`defaults`]). The default goes back *before* the streams stop, so the
//! applications are on their way to the real device while the last of what they played is still
//! heard. A move to another real device keeps the default where it is: the applications never
//! notice.
//!
//! The release profile aborts on a panic, and a process can be killed, so no `Drop` can be counted
//! on: a run that dies holding the default leaves it on the virtual device, which swallows every
//! sound. The crash guard, `crossfx.exe --guard <pid>`, repairs it the moment the run ends
//! ([`guard`], [`Engine::repair_once`]); and the next start repairs it, as the Linux engine does
//! with the default a killed run left naming its node: once the app has had its moment to attach
//! the lanes ([`REPAIR_PATIENCE`]), a default left on a virtual endpoint that no lane stands behind
//! is given back — to the device the rules remember, the default the settings remembered
//! ([`UiToAudio::SeedRememberedDefaults`]) among them, by the `sndDevicesRestoreDefaultDevice`
//! order — and one a lane does stand behind is adopted. "Left" is what CrossFX's own record says
//! ([`record`]): every claim is written down before its first write and struck out after its
//! hand-back, so that a default on a cable CrossFX never held — the user's, or Windows' — is never
//! taken for one a killed run left. So it is on an FxSound endpoint too: other programs run on
//! FxSound LLC's driver, and the original's device and defaults are its own (the driver design
//! §4.8, K8), so a default found there is given back only where the record names it (or the same
//! device under a new id, §4.3), or where this run saw Windows' fallback put it there
//! (`Engine::left_behind`).
//!
//! The desktop picking another default while a lane holds it is the user picking a device, as the
//! original takes it (`sndDevicesDeviceCallbacks.cpp:95-156`): a lane that follows the system's
//! default device moves there ([`AudioToUi::DesktopPick`]) and takes the default back, as the Linux
//! engine does (`docs/spec/12-audio-io.md` §21, 4a) — and so with the power off, the lane holding
//! nothing: the pick is where it plays once it is on. A role moved that the lane does not follow —
//! calls sent to a headset, a cable's recording side made the default for the user's recorders, or
//! any pick while a ranking decides the lane's device — is left with the user until the claim ends.
//! CrossFX's own writes are told apart from the user's by their echoes ([`defaults::Echoes`]), and
//! the original FxSound's, while it runs, are its own. Every other change is decided against the
//! endpoints as read after it ([`Engine::decide_default`]): a device plugged in and made the
//! default arrives in one burst of notifications, and decided against the list from before it, the
//! user's pick of it would read as a pick of nothing the lane can follow. A change off an endpoint
//! that has gone — unplugged, disabled — is Windows' own fallback and no pick: the device the user
//! saved stays theirs. Nor is a cable just installed taking the default, nor a default moved onto
//! a cable a lane stands on ("Whose default it is").
//!
//! # A device that comes back
//!
//! A device the lane was on that went by itself — with the sleep, with its monitor, with a dock,
//! pulled — gets the lane back once it is listed again ([`crate::devices::Away`]), and for some of
//! them the lane waits, silent, rather than play elsewhere meanwhile ([`returns`]).
//!
//! # The original FxSound
//!
//! While the original FxSound runs ([`original`]) it holds the virtual device: the output lane
//! neither takes the default nor processes, a default it held is left to the original rather than
//! handed back into a fight, and the user is told ([`crate::ORIGINAL_FXSOUND_RUNNING`]). The lane
//! picks up once the original has quit. Its moves of the playback default — its claim, its
//! hand-back — are no picks of the user's, and nothing moved meanwhile is taken for one; but Windows
//! moves defaults while it runs as at any other time, and where Windows put one is decided on all
//! the same ("Whose default it is"): a cable installed meanwhile is the microphone's to take, and
//! the roles Windows gave it are put back once CrossFX is in their path. The input lane is not
//! affected: the original has no microphone path and never touches a cable.
//!
//! It is looked for only where it can run, with an endpoint of its driver listed, and without
//! reading the process list — a snapshot of every process and thread, milliseconds of CPU — on a
//! short beat for as long as the engine runs ([`Engine::check_original`]). Its start shows by
//! itself: the capture of its driver it opens is a session on the driver's endpoint, whose
//! sessions are watched ([`Event::Session`]), and its claim a default moved onto the driver by
//! someone else. Once found, it is watched through its process until it quits.
//!
//! # The microphone
//!
//! The input lane's microphone is open only while something records from the lane's cable — an
//! application holding a running capture session on its recording side — or while the app holds
//! it awake ([`UiToAudio::KeepInputAwake`]: the calibration, the meters), and for
//! [`RECORDER_LINGER`] after: the Linux lane's capture is passive in the same way. In the
//! capture APO path there is no lane stream: for the meters' `KeepInputAwake` the effect is asked
//! for its live meters, and while nobody records the microphone is kept open unread
//! ([`capture_meters`]; a `--watch --meters` stream asks for the meters alone), and the calibration wizard opens its capture-only measurement stream through
//! [`UiToAudio::CaptureMeasurement`] only while measuring
//! (`docs/spec/12-audio-io.md` §19.8), and the original stops its stream "to allow PC to sleep if
//! no audio is playing" (§10). Meanwhile the lane is attached and holds the recording default on
//! the cable, where a recorder that starts finds it, but opens nothing: no microphone light, no
//! Bluetooth headset kept in its call profile, no chain running on the microphone's noise floor,
//! no render stream into the cable for the audio engine to mix.
//!
//! Who records is heard, not polled for. The cable's recording side has its sessions watched
//! ([`System::watch_recorders`]): every session another process opens there, and every one's
//! starting, stopping and going, is an [`Event::Session`], and the sessions are asked then —
//! a fraction of a millisecond — and every [`RECORDERS_CHECK`] besides, for a change missed or a
//! watch gone with the audio service. A recorder that starts is heard at once, and a recording
//! starts with the moment the microphone takes to open, as on Linux. Where the changes cannot be
//! heard the sessions are asked on every tick, and an answer that cannot be had counts as a
//! recorder: a microphone open for nothing costs less than one missing from a call.
//!
//! # Threads
//!
//! One control thread, `crossfx-audio`, in the MTA: the device rules, the defaults, the
//! notifications, the reports — the Linux engine's main loop, woken by the control channel, by the
//! notifications and by its 200 ms supervisor tick. One stream thread per running lane,
//! registered with MMCSS ([`stream`]): the Linux engine's data thread. The control thread starts
//! and stops them, and the lane's DSP travels to the stream thread with its stream and comes back
//! when the stream ends, as it travels to a PipeWire node's user data and back.
//!
//! # The echo canceller
//!
//! With echo cancellation on ([`UiToAudio::SetEchoCancel`]) the microphone's stream runs WebRTC
//! AEC3 (`crossfx_aec`) in front of the voice chain, its far end a loopback of the real playback
//! device the user hears, brought onto the microphone's clock ([`far_end`]). Which device that is
//! — the user's pick ([`UiToAudio::SetEchoReference`]), the one a call application recording from
//! the cable plays to, the output lane's, the defaults, the last one the output lane played to —
//! when the microphone's stream is restarted for another, how a device held in exclusive mode or
//! gone is waited for, and what the GUI is told ([`AudioToUi::EchoCancel`],
//! [`AudioToUi::EchoCancelStats`]) is [`echo`]'s; what the canceller leaves in, measured by the
//! lane itself, is [`presence`]'s. The canceller and its far end are opened and built before a
//! stream's loop, never inside it ([`stream`]).
//!
//! # What has no Windows meaning
//!
//! Per-application routes are PipeWire's, and their messages are taken and ignored:
//! [`Engine::control`] says why.

#[allow(unsafe_code)]
mod apo;
mod apo_stages;
mod app_names;
mod apps;
mod browsers;
mod cable_names;
mod capture_apo;
mod capture_meters;
mod capture_mode;
mod coexist;
#[allow(unsafe_code)]
mod com;
mod deadline;
mod defaults;
mod driver;
mod echo;
mod endpoints;
mod enhancers;
mod far_end;
mod first_defaults;
mod format;
pub mod guard;
mod level;
mod levelling;
mod likely;
mod measure;
mod microphone;
mod original;
#[allow(unsafe_code)]
mod pc_sound;
pub(crate) mod presence;
mod probe;
mod pump;
mod raw;
mod record;
mod returns;
mod ring;
mod silent;
mod stream;
mod test_sound;

#[cfg(test)]
mod live;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError};
use crossfx_core::DeviceDirection;
use crossfx_core::apo::{ApoHeartbeat, ApoMeters, ApoStatusSnapshot};
use crossfx_core::audio_mode::{self, ApoFacts, Resolution};
use crossfx_core::enhancers::EffectFacts;
use crossfx_core::messages::{AudioToUi, DspEvent, DspParams, InputDspParams, Meters, UiToAudio};
use crossfx_core::silent_output::{Levels, RealOutput};
use crossfx_core::{AudioDevice, AudioMode, AudioStatus};
use crossfx_dsp::{ChainSpec, InputEngine};
use triple_buffer::TripleBuffer;

use crate::devices::{self, DeviceInfo, Preference, Selection, SelectionMemory};
use crate::lane_dsp::{self, ChainHandover, LaneDsp};
use crate::pc_mix::PcMixPlan;
use crate::per_direction::PerDirection;
use crate::{
    APO_ORIGINAL_FXSOUND_RUNNING, AudioEngine, AudioError, DevicePriority, EVENT_QUEUE_LEN,
    EngineHandle, MAX_QUANTUM_FRAMES, ONE_HEADSET_ON_BOTH_LANES, ORIGINAL_FXSOUND_RUNNING,
    START_TIMEOUT, StartOptions,
};

pub use apo::{disengage_apo_all_registered, disengage_capture_all_registered};
pub use cable_names::restore as restore_cable_names;
pub use endpoints::is_cable_name;
pub use probe::{
    MicrophoneProbe, ModeProbe, OutputLevels, device_effects, endpoint_list, output_levels, probe,
    session_meters,
};

use deadline::Waited;
use defaults::{Claim, Defaults, Echoes, Placed, Placements, Role};
use endpoints::{Endpoint, VirtualDevice, VirtualKind};
use stream::{
    EchoPlan, Ended, LeftBehind, Opened, Outcome, RingNow, StartFailure, StreamPlan, StreamShared,
    Totals,
};

/// How often the control thread looks at everything whether or not anything woke it: the Linux
/// engine's `SUPERVISOR_PERIOD`.
const SUPERVISOR_PERIOD: Duration = Duration::from_millis(200);

/// The most often a lane's status goes to the GUI when nothing but where its ring stands moved
/// (`Engine::publish_lane`): once a second, as 1.0's went with the seconds processed.
const LIVE_STATUS_EVERY: Duration = Duration::from_secs(1);

/// The "don't hammer" backoff of `docs/spec/12-audio-io.md` §22, the Linux engine's own.
const BACKOFF_MS: [u64; 6] = [200, 400, 800, 1600, 3200, 5000];

fn backoff(attempts: u32) -> Duration {
    let step = (attempts as usize).min(BACKOFF_MS.len() - 1);
    Duration::from_millis(BACKOFF_MS[step])
}

/// How often the original FxSound is looked at while it runs — its process, watched, which costs
/// a wait of no time ([`Engine::check_original`]) — and how often the process list is read for
/// it while the output lane captures FxSound's driver without a watch on the driver's sessions.
const ORIGINAL_EVERY: Duration = Duration::from_secs(2);

/// How often the process list is read for the original FxSound otherwise, while an endpoint of its
/// driver is listed: a fallback. Its start is seen at once without it — the loopback capture of
/// its driver it opens is a session there ([`Event::Session`]), and its claim a default moved to
/// the driver by someone else — and a snapshot of every process and thread costs milliseconds.
const ORIGINAL_FALLBACK: Duration = Duration::from_secs(30);

/// How long after the start a default left on a virtual device waits to be repaired (module docs,
/// "The default devices"): long enough for the app to have told the engine what it remembered
/// and to have attached the lanes it will attach.
const REPAIR_PATIENCE: Duration = Duration::from_secs(3);

/// How long a lane handing its default back plays on before it falls silent: the applications
/// are moving to the real device meanwhile, and what they played into the virtual device until
/// then is still heard rather than cut off.
const HAND_BACK_TAIL: Duration = Duration::from_millis(60);

/// How long a lane on a monitor's audio waits for it to come back ([`returns`]): the Linux engine's
/// `RETURN_WAIT`.
const RETURN_WAIT: Duration = Duration::from_millis(2500);

/// How long after the wake a lane stays silent at most while it waits: the Linux engine's
/// `WAKE_MUTE`.
const WAKE_MUTE: Duration = Duration::from_secs(2);

/// How long a sleep the app never ended is believed: the Linux engine's `SLEEP_LIMIT`.
const SLEEP_LIMIT: Duration = Duration::from_secs(60);

/// How long the input lane keeps its microphone open after the last application recording from
/// its cable, or the app holding it awake, has let go of it (module docs, "The microphone"): a
/// recorder that stops and starts again, as a call program between calls may, finds it running.
const RECORDER_LINGER: Duration = Duration::from_secs(3);

/// How often who records from the input lane's cable is asked while every change of it is heard
/// (module docs, "The microphone"): a change missed, or a watch gone with the audio service while
/// no stream runs to notice, costs no more than this. A few sessions read, a fraction of a
/// millisecond each time.
const RECORDERS_CHECK: Duration = Duration::from_secs(2);

/// Who records from a recording endpoint, as [`System::recorders`] tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Recording {
    /// Another process records from it now — holds a running capture session there; `None` when
    /// that cannot be told.
    pub(crate) active: Option<bool>,
    /// Every change of it is heard ([`Event::Session`]): nothing need ask again until one is.
    pub(crate) heard: bool,
    /// The processes that record there, by the ID that created each session: whose playback
    /// the echo canceller's far end looks for ([`endpoints::far_end`], rule 2).
    pub(crate) pids: Vec<u32>,
}

impl Recording {
    /// Nothing could be told.
    pub(crate) const UNKNOWN: Self = Self {
        active: None,
        heard: false,
        pids: Vec::new(),
    };
}

/// Who wants the input lane's microphone open, and since when nobody has (module docs, "The
/// microphone").
#[derive(Debug, Default)]
struct Recorders {
    /// The app holds it awake ([`UiToAudio::KeepInputAwake`]): the calibration, the meters.
    awake: bool,
    /// Another process records from the cable's recording side, as last asked — or it could not
    /// be told, which counts as one.
    recording: bool,
    /// The last answer could be had ([`Recording::active`]).
    known: bool,
    /// Every change of who records is heard ([`Recording::heard`]): not asked on every tick.
    heard: bool,
    /// When the last of the app and the recorders let go.
    since: Option<Instant>,
    /// When the cable is asked again whether or not anything said it changed ([`RECORDERS_CHECK`]).
    next_check: Option<Instant>,
    /// The processes that record from it, as last asked ([`Recording::pids`]).
    pids: Vec<u32>,
}

impl Recorders {
    /// Whether the microphone is wanted at `now`: asked for, or let go of less than
    /// [`RECORDER_LINGER`] ago.
    fn wanted(&self, now: Instant) -> bool {
        self.awake
            || self.recording
            || self
                .since
                .is_some_and(|since| now.saturating_duration_since(since) < RECORDER_LINGER)
    }

    /// The app's word and the sessions' as they stand at `now`.
    fn set(&mut self, awake: bool, recording: bool, now: Instant) {
        let asked = self.awake || self.recording;
        self.awake = awake;
        self.recording = recording;
        if self.awake || self.recording {
            self.since = None;
        } else if asked {
            self.since = Some(now);
        }
    }
}

/// How long a default that moved to an endpoint the engine cannot list yet waits to be decided on
/// ([`Engine::decide_default`]): a device that has just arrived may not have its property store
/// readable for a moment, and the endpoints are read again every [`SUPERVISOR_PERIOD`] meanwhile.
const PICK_WAIT: Duration = Duration::from_secs(2);

/// A change of a default heard from Windows and not decided on yet: the desktop's pick, Windows'
/// own fallback, or a role moved that the lane does not follow ([`Engine::default_changed`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingDefault {
    /// Where the role went; `None` for no default at all.
    id: Option<String>,
    /// Where it was before, as Windows last reported it — not as the engine last read it, which a
    /// read made between the endpoint going and the report arriving would already show moved.
    before: Option<String>,
    /// When it was heard.
    since: Instant,
    /// It was heard while the original FxSound ran — a playback role, which the original moves as
    /// it starts and as it quits: decided on for where Windows put it, never as a pick.
    original: bool,
    /// It was heard in APO mode, or before the lane that follows it had a claim: the mode may have
    /// ended because of this very change by the time it is decided on.
    in_apo: bool,
}

/// The GUI's end of the control channel.
///
/// `send` has the signature of `pipewire::channel::Sender::send`, which is what
/// [`AudioEngine`] is written against on Linux. The control thread waits on this channel and on
/// its own events at once (`crossbeam_channel::select!`), so a message wakes it with no event of
/// its own to set.
pub(crate) struct Control {
    tx: Sender<UiToAudio>,
}

impl Control {
    /// Hand `message` to the audio thread; the message back when the thread is gone.
    pub(crate) fn send(&self, message: UiToAudio) -> Result<(), UiToAudio> {
        self.tx.send(message).map_err(|error| error.into_inner())
    }
}

/// What reaches the control thread from anywhere but the GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// An endpoint was added, removed, or changed state.
    Devices,
    /// The default endpoint of a direction for a role changed — to `id`, or to none.
    DefaultChanged {
        direction: DeviceDirection,
        role: Role,
        id: Option<String>,
    },
    /// The virtual device's own volume or mute changed.
    Volume(DeviceDirection),
    /// The volume or mute of the real device the output lane plays to changed ([`silent`]).
    RealVolume,
    /// The level or mute of the input lane's microphone changed ([`microphone`]).
    MicrophoneVolume,
    /// Another process opened an audio session on the endpoint of this ID, one whose sessions the
    /// engine watches ([`System::watch_sessions`], [`System::watch_recorders`]) — or, on one
    /// whose recorders it follows, one of its sessions there started, stopped or went.
    Session(String),
    /// A lane's stream thread ended, asked to or not.
    StreamEnded {
        direction: DeviceDirection,
        generation: u64,
    },
    /// One of a lane's own sessions — stream `generation`'s, on `endpoint` — was disconnected
    /// because another application took the endpoint in exclusive mode
    /// (`DisconnectReasonExclusiveModeOverride`; the driver design §4.6, item 5).
    ExclusiveOverride {
        direction: DeviceDirection,
        generation: u64,
        endpoint: String,
    },
    /// A session change (`WM_WTSSESSION_CHANGE`, the engine's one session handler, K7): which
    /// session is the console's may have changed ([`coexist`], the console rule).
    Console,
    /// This session was locked, or unlocked: behind the lock screen no window is in sight.
    Locked(bool),
}

/// Start the WASAPI engine with `options` and hand back the GUI's handle to it.
///
/// Returns once the control thread has joined COM and reached the MMDevice API, which takes a few
/// milliseconds — or failed to, which is [`AudioError::WindowsAudioUnavailable`], the Windows twin
/// of a PipeWire session that is not there.
///
/// # Errors
/// [`AudioError::WindowsAudioUnavailable`] when the thread cannot be started or cannot reach the
/// Windows audio service.
pub(crate) fn start(options: StartOptions) -> Result<EngineHandle, AudioError> {
    let (params_in, params_out) = TripleBuffer::new(&DspParams::default()).split();
    let (input_params_in, input_params_out) = TripleBuffer::new(&InputDspParams::default()).split();
    let (meters_in, meters_out) =
        PerDirection::from_fn(|_| TripleBuffer::new(&Meters::default()).split()).unzip();
    let (events_tx, events_rx) =
        PerDirection::from_fn(|_| crossbeam_channel::bounded(EVENT_QUEUE_LEN)).unzip();
    let (ui_tx, ui_rx) = crossbeam_channel::unbounded();
    let (control_tx, control_rx) = crossbeam_channel::unbounded();
    let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);

    let (dsp, handover) = lane_dsp::build(params_out, input_params_out, meters_in, events_rx);
    // The engine's own way into each chain's event queue: the wake's reset.
    let lane_events = PerDirection {
        output: events_tx.output.clone(),
        input: events_tx.input.clone(),
    };
    let config = Config {
        options,
        control: control_rx,
        notify: ui_tx,
        dsp,
        handover,
        lane_events,
        ready: ready_tx,
    };
    let join = std::thread::Builder::new()
        .name("crossfx-audio".to_owned())
        .spawn(move || run(config))
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.to_string()))?;

    let mut handle = EngineHandle {
        engine: AudioEngine {
            control: Control { tx: control_tx },
            join: Some(join),
        },
        params: params_in,
        input_params: input_params_in,
        meters: meters_out,
        events: events_tx,
        notifications: ui_rx,
    };
    match ready_rx.recv_timeout(START_TIMEOUT) {
        Ok(Ok(())) | Err(crossbeam_channel::RecvTimeoutError::Timeout) => Ok(handle),
        Ok(Err(error)) => {
            handle.engine.stop();
            Err(error)
        }
        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
            handle.engine.stop();
            Err(AudioError::WindowsAudioUnavailable(
                "the audio thread exited before it started".to_owned(),
            ))
        }
    }
}

/// The crash guard's one repair of the defaults a run left (`guard`, the driver design §4.8): an
/// engine of its own on this thread, with no lane attached, that reads the endpoints, the defaults
/// and the record, takes the settings' remembered defaults, gives back every default left on a
/// virtual endpoint, and ends. No stream is started and no default claimed. What it came to
/// ([`RepairRun`]) is for the guard's log.
fn repair_once(
    mut options: StartOptions,
    remembered: PerDirection<String>,
) -> Result<RepairRun, AudioError> {
    // No lane is attached: the output lane is the only one that starts on by itself.
    options.output_enabled = false;
    options.want_default = false;
    let (_, params_out) = TripleBuffer::new(&DspParams::default()).split();
    let (_, input_params_out) = TripleBuffer::new(&InputDspParams::default()).split();
    let (meters_in, _) =
        PerDirection::from_fn(|_| TripleBuffer::new(&Meters::default()).split()).unzip();
    let (events_tx, events_rx) =
        PerDirection::from_fn(|_| crossbeam_channel::bounded(EVENT_QUEUE_LEN)).unzip();
    let (dsp, handover) = lane_dsp::build(params_out, input_params_out, meters_in, events_rx);
    // Declared before the engine, so left after it: every COM object is released first.
    let _apartment = com::Apartment::join()
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
    let (system_events, _events) = crossbeam_channel::unbounded();
    let system = Windows::new(system_events)?;
    let (notify, _ui) = crossbeam_channel::unbounded();
    let mut engine = Engine::new(system, notify, dsp, handover, events_tx, &options);
    Ok(engine.repair_once(Instant::now(), remembered))
}

/// How far the crash guard's one repair ([`Engine::repair_once`]) went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepairRun {
    /// The original FxSound runs: its defaults are its own, and nothing was read or written.
    OriginalRuns,
    /// The endpoints could not be read, so no default could be given back nor a device lowered.
    EndpointsUnreadable,
    /// The endpoints were read and the repair went through them: what it gave back or lowered is
    /// in the log lines it wrote, and in what the record holds afterwards.
    Went,
}

/// Everything the control thread is started with.
struct Config {
    options: StartOptions,
    control: Receiver<UiToAudio>,
    notify: Sender<AudioToUi>,
    dsp: PerDirection<LaneDsp>,
    handover: ChainHandover,
    lane_events: PerDirection<Sender<DspEvent>>,
    ready: Sender<Result<(), AudioError>>,
}

/// The control thread.
fn run(config: Config) {
    let Config {
        options,
        control,
        notify,
        dsp,
        handover,
        lane_events,
        ready,
    } = config;
    // Declared first, so left last: every COM object of the thread is released before it.
    let _apartment = match com::Apartment::join() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = ready.send(Err(AudioError::WindowsAudioUnavailable(error.message())));
            return;
        }
    };
    let (events_tx, events) = crossbeam_channel::unbounded();
    let system = match Windows::new(events_tx.clone()) {
        Ok(system) => system,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let mut engine = Engine::new(system, notify, dsp, handover, lane_events, &options);
    let started = Instant::now();
    engine.start(started);
    let mut next_tick = started + SUPERVISOR_PERIOD;
    // Only while a levelled device stands raised: a look between two beats, for a call that plays
    // straight to it (`Engine::looks_straight`). Otherwise the loop wakes as often as ever. The
    // cost is estimated, not measured: each look reads the device's sessions (com.rs calls that
    // read a fraction of a millisecond), so a few ms of CPU a second while the device stays raised.
    let mut next_look = started + levelling::STRAIGHT_LOOK;
    loop {
        let now_before = Instant::now();
        let mut due = next_tick;
        if engine.looks_straight() {
            due = due.min(next_look);
        }
        if engine.apo_wants_fast_sync() {
            // The APO control thread owns the lease renewal and parameter writes (R4-D40): it
            // wakes on its own 33 ms beat while the window may be hidden or stalled.
            due = due.min(now_before + apo::APO_SYNC_PERIOD);
        }
        let timeout = due.saturating_duration_since(Instant::now());
        let mut shutdown = false;
        crossbeam_channel::select! {
            recv(control) -> message => match message {
                Ok(UiToAudio::Shutdown) | Err(_) => shutdown = true,
                Ok(message) => engine.control(message, Instant::now()),
            },
            recv(events) -> event => {
                if let Ok(event) = event {
                    engine.event(event, Instant::now());
                }
            },
            default(timeout) => {},
        }
        if shutdown {
            break;
        }
        // A burst of endpoint changes is one: everything waiting is taken before acting on it.
        while let Ok(event) = events.try_recv() {
            engine.event(event, Instant::now());
        }
        let now = Instant::now();
        if now >= next_look {
            // The beat below asks the same itself.
            if now < next_tick && engine.looks_straight() {
                engine.look_straight(now);
            }
            next_look = now + levelling::STRAIGHT_LOOK;
        }
        engine.settle(now);
        if now >= next_tick {
            engine.tick(now);
            next_tick = now + SUPERVISOR_PERIOD;
        }
    }
    engine.shutdown();
    drop(engine);
    log::info!("CrossFX audio thread stopped");
}

// ---------------------------------------------------------------------------------------------
// What the engine asks of Windows
// ---------------------------------------------------------------------------------------------

/// The amplitude of −60 dBFS: a session whose level (after its own volume and mute) is at or
/// below this is not heard (item 3.6, design S §2.2).
pub(crate) const HEARD_FLOOR: f32 = 0.001;

/// One session's meter and volumes, read only while some rule names an output preset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SessionMeter {
    /// `IAudioMeterInformation::GetPeakValue`: the peak before the session's own volume.
    pub(crate) peak: f32,
    /// The session's own mute (`ISimpleAudioVolume::GetMute`); a muted session is not heard.
    pub(crate) muted: bool,
    /// The session's own master volume (`ISimpleAudioVolume::GetMasterVolume`).
    pub(crate) master: f32,
    /// The loudest of the session's channel volumes (`IChannelAudioVolume`), 1.0 when it has none.
    pub(crate) channel_max: f32,
}

/// One session of another process on the lane's virtual playback endpoint, at one observation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SessionSound {
    /// The process that created the session.
    pub(crate) pid: u32,
    /// Its audio session state is `Active` (streams playing, not stopped or paused).
    pub(crate) active: bool,
    /// Meter and volumes; `None` when inactive, or when meters were not asked for, or when the
    /// meter interface cannot be read (no meter: active counts as heard).
    pub(crate) meter: Option<SessionMeter>,
}

/// Whether a session is heard this tick (design S §2.2): active, not muted, and
/// `peak × master × loudest channel` above [`HEARD_FLOOR`]. Without a meter, active counts as
/// heard.
pub(crate) fn session_heard(session: &SessionSound) -> bool {
    if !session.active {
        return false;
    }
    match session.meter {
        None => true,
        Some(meter) => {
            if meter.muted {
                return false;
            }
            let level = meter.peak.max(0.0) * meter.master.max(0.0) * meter.channel_max.max(0.0);
            level > HEARD_FLOOR
        }
    }
}

/// What the control thread asks of Windows. A trait so that [`Engine`]'s rules are tested
/// against a system the tests describe (`tests`), and never against this machine's defaults.
pub(crate) trait System {
    /// Every active endpoint, both directions.
    ///
    /// # Errors
    /// When the endpoints cannot be listed at all.
    fn endpoints(&mut self) -> Result<Vec<Endpoint>, AudioError>;
    /// Whether the input endpoint `id` advertises RAW capture
    /// (`PKEY_Devices_AudioDevice_RawProcessingSupported`): `Some(true)` supported, `Some(false)`
    /// unsupported or the property absent (Windows 10), `None` when the endpoint cannot be read.
    fn endpoint_raw_support(&mut self, _id: &str) -> Option<bool> {
        None
    }
    /// Open the output calibration's RAW stream on the microphone `id`, on a thread of its own.
    fn start_measure_worker(&mut self, id: &str) -> crate::measure_session::Worker {
        measure::start_worker(id)
    }
    /// Every role's default endpoint of `direction`.
    fn defaults(&mut self, direction: DeviceDirection) -> Defaults;
    /// Give the virtual cable `lanes` stand on the names `wish` asks for, or put back what they
    /// were ([`cable_names`]): how they stand after it.
    fn name_cable(
        &mut self,
        _lanes: &crossfx_core::cable_names::Lanes,
        _wish: crossfx_core::cable_names::Wish,
    ) -> crossfx_core::cable_names::CableNames {
        crossfx_core::cable_names::CableNames::default()
    }
    /// The FxSound driver's devnodes and the install's facts, read at a device change after
    /// `endpoints` (the driver design §4.2, §4.3; [`driver`]): read only.
    fn driver_scan(&mut self, endpoints: &[Endpoint]) -> driver::Scan;
    /// Make `id` the default endpoint of `direction` for `role`.
    ///
    /// # Errors
    /// When the policy refuses, or there is none to ask.
    fn set_default(
        &mut self,
        direction: DeviceDirection,
        id: &str,
        role: Role,
    ) -> Result<(), AudioError>;
    /// The original FxSound, when it runs, as the log names it.
    fn original_fxsound(&mut self) -> Option<String>;
    /// The endpoint each lane held its direction's defaults on when the last run stopped writing
    /// its record ([`record`]): what a run that was killed leaves behind.
    fn claimed(&mut self) -> PerDirection<Option<String>>;
    /// Keep `claimed` as the record, replacing what it held.
    fn keep_claimed(&mut self, claimed: &PerDirection<Option<String>>);
    /// The defaults the user put on a virtual cable themselves while a run of CrossFX watched,
    /// role by role, as CrossFX's record keeps them ([`record`]): what a later start knows to be
    /// theirs.
    fn users_cables(&mut self) -> PerDirection<Defaults>;
    /// Keep `cables` as the record's word on the user's own cable defaults, replacing what it held.
    fn keep_users_cables(&mut self, cables: &PerDirection<Defaults>);
    /// Start a lane's stream.
    ///
    /// # Errors
    /// Why it could not be started, with what became of the lane's DSP: back in hand, or still on
    /// a thread left to end ([`Ended::left_behind`]).
    fn start_stream(
        &mut self,
        plan: StreamPlan,
        dsp: LaneDsp,
        system_mute: bool,
        gain: f32,
    ) -> Result<Box<dyn LaneStream>, StartFailure>;
    /// Watch the volume of the endpoint `id`, the output lane's virtual device: `None` when it
    /// has none, and the lane then plays at unity.
    fn watch_volume(
        &mut self,
        id: &str,
        direction: DeviceDirection,
    ) -> Option<Box<dyn VolumeWatch>>;
    /// Watch the mute and the slider of the real playback endpoint `id`, each change an
    /// [`Event::RealVolume`]: `None` when it has no volume control. Only read.
    fn watch_real_volume(&mut self, id: &str) -> Option<Box<dyn VolumeWatch>>;
    /// Watch the level and mute of the recording endpoint `id`, each change an
    /// [`Event::MicrophoneVolume`]: `None` when it has no volume control. Only read.
    fn watch_microphone_volume(&mut self, id: &str) -> Option<Box<dyn VolumeWatch>>;
    /// Watch the audio sessions of exactly the endpoints `ids` — each session another process
    /// opens on one an [`Event::Session`] — every watch made anew, the ones of other endpoints
    /// dropped; the IDs watched, which leaves out an endpoint that refused.
    fn watch_sessions(&mut self, ids: &[String]) -> Vec<String>;
    /// Watch who records from the recording endpoint `id`, made anew — every session another
    /// process holds there, and every one opened, started, stopped or gone, an [`Event::Session`]
    /// — dropping the watch of any other; `None` watches none.
    fn watch_recorders(&mut self, id: Option<&str>);
    /// Who records from the recording endpoint `id` now.
    fn recorders(&mut self, id: &str) -> Recording;
    /// The processes, other than CrossFX, that play to the playback endpoint `id` now: hold an
    /// active render session there (the echo canceller's far end, [`endpoints::far_end`], rule
    /// 2). None when that cannot be told.
    fn playing(&mut self, id: &str) -> Vec<u32>;
    /// Whether [`Self::playing`] finds any; `None` when it cannot be told.
    fn is_played_to(&mut self, id: &str) -> Option<bool>;
    /// The processes that hold a session on the playback endpoint `id`, and whether it plays.
    fn sessions(&mut self, id: &str) -> Vec<(u32, bool)>;
    /// The processes, other than CrossFX, that play to the playback endpoint `id` now, each with the
    /// peak of its session's own meter, `0.0..=1.0`.
    fn session_peaks(&mut self, id: &str) -> Vec<(u32, f32)>;
    /// Watch the playback endpoint `id` for who plays (item 3.6, design S §2.2): every session
    /// another process holds there, and every one opened, started, stopped or gone, is an
    /// [`Event::Session`] of `id`; `None` watches none.
    fn watch_app_sessions(&mut self, id: Option<&str>);
    /// The sessions of other processes on the playback endpoint `id` now: active or inactive
    /// (expired, this process's own, the system sounds' and processes of another Windows session
    /// left out). `None` when the sessions cannot be listed. With `meters`, each active session
    /// carries its meter and volumes; without it no meter is read.
    fn playback_sessions(&mut self, id: &str, meters: bool) -> Option<Vec<SessionSound>>;
    /// The process of the window in front, `None` when there is none or it cannot be read. An
    /// ApplicationFrameHost window answers the PID of its child window.
    fn front(&mut self) -> Option<u32>;
    /// Reader of executable descriptions on its own thread, `None` when none can be started.
    fn name_reader(&mut self) -> Option<Box<dyn app_names::NameReader>>;
    /// When Windows last used `endpoint` as a default, as a number that only orders ([`likely`]).
    fn last_default(&mut self, endpoint: &Endpoint) -> Option<u64>;
    /// How long ago the user last touched the keyboard or the mouse. None when that cannot be told.
    fn idle(&mut self) -> Option<Duration>;
    /// Whether a loopback of the playback endpoint `id` can be opened for the echo canceller's
    /// far end now: opened and closed at once, never touching a running stream ([`echo`], "A far
    /// device that cannot be had"). The control thread waits for it no longer than
    /// [`FAR_PROBE_TIMEOUT`]: an activation that does not come back is left on a thread of its own
    /// and answers [`FarRefused::Unavailable`], as does every probe while it is under way (fix
    /// round 2, R1; [`deadline`]).
    ///
    /// # Errors
    /// Why it cannot.
    fn probe_far_end(&mut self, id: &str) -> Result<(), FarRefused>;
    /// Whether this process's session is the active console session now: the console rule (the
    /// driver design §4.7, K7; [`coexist`]).
    fn console_session(&mut self) -> bool;
    /// Whether session changes are heard ([`Event::Console`]): the session watch's window and its
    /// `WTSRegisterSessionNotification` came up. When they did not, the engine reads the console
    /// rule again on its beat instead.
    fn console_watched(&self) -> bool;
    /// Try to take the hand-over mutex of the virtual endpoint `endpoint`
    /// (`Global\CrossFX.Lane.<hash>`, [`coexist::lane_mutex_name`]) without waiting.
    fn lane_lock(&mut self, endpoint: &str) -> coexist::LockAttempt;
    /// The SID of the account this process runs as: what the record's `DefaultsUser` is compared
    /// with ([`first_defaults`]).
    fn user_sid(&mut self) -> Option<String>;
    /// The `RecordId` the done-mark of the start-time one-shot names
    /// ([`first_defaults::DoneMark`]).
    fn defaults_done(&mut self) -> Option<String>;
    /// Have the done-mark name `record_id`.
    fn mark_defaults_done(&mut self, record_id: &str);
    /// The executable's file name of process `pid`, when it can be read (the probable-processor
    /// hint, [`coexist`]).
    fn process_name(&mut self, pid: u32) -> Option<String>;
    /// Those of `names` (executables' file names, compared without regard to case) that a process
    /// of this session runs as, `None` when the process list cannot be read: how long a stand-aside
    /// for a program the user chose lasts ([`coexist`]). The list comes from `WTSEnumerateProcessesW`,
    /// which reads each process's name and session without opening the process, so another user's
    /// process of that name (fast user switching) does not count for an ordinary user either. A
    /// process whose session is unknown counts, as does every one when this process's own session
    /// cannot be read ([`running_among`]): a stand-aside lasts rather than ends on what is not
    /// known.
    fn running(&mut self, names: &[String]) -> Option<Vec<String>>;
    /// The executable of `pid` with its path, or `None` as above.
    fn process_path(&mut self, pid: u32) -> Option<String>;
    /// The master volume scalar of the playback endpoint `id` (`IAudioEndpointVolume`), only read:
    /// `None` when it cannot be (18.3's rule, [`level`]).
    fn endpoint_scalar(&mut self, id: &str) -> Option<f32>;
    /// Set the master volume scalar of the FxSound endpoint `id`, with CrossFX's own event context:
    /// only by 18.3's rule ([`level`]).
    ///
    /// # Errors
    /// When the endpoint refuses.
    fn set_endpoint_scalar(&mut self, id: &str, scalar: f32) -> Result<(), AudioError>;
    /// The volume of the endpoint `id` in full, only read: `None` when it cannot be.
    fn endpoint_level(&mut self, id: &str) -> Option<levelling::EndpointLevel>;
    /// Set the volume of the playback endpoint `id`, never its mute: only by [`levelling`], and a real
    /// one's only where the user had it levelled.
    ///
    /// # Errors
    /// When the endpoint refuses; some of its channels may have been set.
    fn set_endpoint_level(
        &mut self,
        id: &str,
        write: &levelling::LevelWrite,
    ) -> Result<(), AudioError>;
    /// The levels CrossFX last left on the FxSound endpoints, per driver entry
    /// ([`level::LevelFile`]).
    fn fxsound_levels(&mut self) -> level::Levels;
    /// Keep `levels`, replacing what the file held. Whether they are kept.
    fn keep_fxsound_levels(&mut self, levels: &level::Levels) -> bool;
    /// Start reading the effects of `wanted` on a thread of its own ([`enhancers`]); whether it
    /// started. Never called while one is out.
    fn start_effects_read(&mut self, wanted: Vec<enhancers::Wanted>) -> bool;
    /// Where the read started last stands at `now`.
    fn effects_read(&mut self, now: Instant) -> Waited<EffectFacts>;
    /// Play silence into the endpoint `id` — the output lane's own virtual device — for `longest`
    /// at most, until the value returned is dropped: what runs the lane for the calibration
    /// window's test sound (`test_sound`). `None` when it could not be started.
    fn play_silence(&mut self, id: &str, longest: Duration) -> Option<Box<dyn std::any::Any>>;
    /// Read the APO facts, read only (rev 4 R4-D42; [`apo::probe_apo_facts`]).
    fn apo_facts(
        &mut self,
        endpoints: &[Endpoint],
        scan: &driver::Scan,
        console: bool,
    ) -> apo::ApoProbe;
    /// Write the encoded control blob into the endpoint's CAPX `User` store (PID 2).
    fn write_apo_blob(&mut self, endpoint_id: &str, bytes: &[u8]) -> Result<(), String>;
    /// Read the heartbeat from the endpoint's CAPX `Volatile` store (PID 3).
    fn read_apo_heartbeat(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoHeartbeat>;
    /// Read the post-DSP meters from the endpoint's CAPX `Volatile` store (PID 4).
    fn read_apo_meters(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoMeters>;
    /// Read the effect's word on a test sound from the endpoint's CAPX `Volatile` store (PID 5).
    fn read_apo_probe(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoProbeStatus>;
    /// The rate, channels and channel mask the endpoint's shared streams run at; nothing is opened.
    fn shared_format(&mut self, endpoint_id: &str) -> Option<(u32, u32, u32)>;
    /// Read the capture APO facts, read only (plan 3.1; [`apo::probe_capture_facts`]).
    fn probe_capture_apo(
        &mut self,
        endpoints: &[Endpoint],
        selected: Option<&str>,
        console: bool,
        install: &driver::InstallFacts,
    ) -> capture_apo::CaptureProbe;
    /// Non-elevated shared-mode Initialize-only capture probe for the load watchdog (§4.4):
    /// never starts a stream, never reads microphone sound.
    fn probe_capture_shared(&mut self, endpoint_id: &str) -> capture_apo::SharedCaptureProbe;
    /// The same Initialize-only question asked of a playback endpoint, for the render load
    /// watchdog: whether an ordinary shared stream can be opened there now. Never starts a stream,
    /// never plays anything.
    fn probe_render_shared(&mut self, endpoint_id: &str) -> capture_apo::SharedCaptureProbe;
    /// The process the Windows audio service runs in; `None` when it cannot be read.
    fn audio_service_pid(&mut self) -> Option<u32>;
    /// Write the encoded capture control blob into the endpoint's CAPX `User` store (capture
    /// FMTID, PID 2).
    fn write_capture_blob(&mut self, endpoint_id: &str, bytes: &[u8]) -> Result<(), String>;
    /// Read the capture heartbeats from the endpoint's CAPX `Volatile` store (capture FMTID,
    /// PID 3 and, of the RAW mode, 5).
    fn read_capture_heartbeats(
        &mut self,
        endpoint_id: &str,
    ) -> crossfx_core::apo::CaptureHeartbeats;
    /// Read the live meters of the ordinary or, with `raw`, the RAW capture object from the
    /// endpoint's CAPX `Volatile` store (capture FMTID, PID 4 and 6).
    fn read_capture_meters(
        &mut self,
        endpoint_id: &str,
        raw: bool,
    ) -> Option<crossfx_core::apo::ApoCaptureMeters>;
    /// Keep the microphone open, unread, until the value returned is dropped ([`capture_meters`]).
    /// `None` when that could not be begun.
    fn listen_to_capture(
        &mut self,
        endpoint_id: &str,
    ) -> Option<Box<dyn capture_meters::CaptureListener>>;
    /// Path U for capture: remove the capture CLSID from the endpoint's composite MFX list
    /// without elevation.
    fn remove_capture_clsid_from_endpoint(&mut self, endpoint_id: &str) -> bool;
    /// Path U (SEC-1): remove our CLSID from the endpoint's composite EFX list without elevation.
    fn remove_our_clsid_from_endpoint(&mut self, endpoint_id: &str) -> bool;
    /// Current UTC FILETIME (100 ns ticks since 1601).
    fn now_filetime(&mut self) -> u64;
}

/// Why a far device's loopback could not be opened ([`System::probe_far_end`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FarRefused {
    /// Another application holds it in exclusive mode (`AUDCLNT_E_DEVICE_IN_USE`).
    InUse,
    /// Anything else: gone, the audio service away.
    Unavailable,
}

/// A lane's running stream, as the control thread holds it.
pub(crate) trait LaneStream {
    fn plan(&self) -> &StreamPlan;
    fn opened(&self) -> Opened;
    fn shared(&self) -> &StreamShared;
    /// Whether its thread has ended without being asked.
    fn has_ended(&self) -> bool;
    /// Fade out after `tail`, end, and hand the DSP back.
    fn stop(self: Box<Self>, tail: Duration) -> Ended;
    /// Collect a stream that ended on its own.
    fn collect(self: Box<Self>) -> Ended;
}

/// A watched endpoint volume.
pub(crate) trait VolumeWatch {
    /// The gain it asks for, as an amplitude; `None` when it cannot be read.
    fn gain(&self) -> Option<f32>;
    /// Its mute and its slider, as Windows shows them; `None` when they cannot be read.
    fn levels(&self) -> Option<Levels>;
    /// By how many decibels it could be raised to its full level ([`levelling::full`]); `None` when
    /// that cannot be read.
    fn room(&self) -> Option<f32>;
    /// Whether the device applies its volume itself, rather than Windows, or will not say.
    fn own(&self) -> bool;
}

impl LaneStream for stream::Stream {
    fn plan(&self) -> &StreamPlan {
        &self.plan
    }

    fn opened(&self) -> Opened {
        self.opened
    }

    fn shared(&self) -> &StreamShared {
        &self.shared
    }

    fn has_ended(&self) -> bool {
        stream::Stream::has_ended(self)
    }

    fn stop(self: Box<Self>, tail: Duration) -> Ended {
        stream::Stream::stop(*self, tail)
    }

    fn collect(self: Box<Self>) -> Ended {
        stream::Stream::collect(*self)
    }
}

impl VolumeWatch for com::EndpointVolume {
    fn gain(&self) -> Option<f32> {
        com::EndpointVolume::gain(self)
            .map_err(|error| log::debug!("the virtual device's volume: {error}"))
            .ok()
    }

    fn levels(&self) -> Option<Levels> {
        com::EndpointVolume::levels(self)
            .map_err(|error| log::debug!("an output's mute and volume: {error}"))
            .ok()
            .flatten()
    }

    fn room(&self) -> Option<f32> {
        com::EndpointVolume::room(self)
            .map_err(|error| log::debug!("an output's volume range: {error}"))
            .ok()
    }

    fn own(&self) -> bool {
        com::EndpointVolume::own(self)
    }
}

/// Windows itself.
struct Windows {
    enumerator: com::Enumerator,
    /// The endpoint notifications, sent to the control thread for as long as this lives.
    _watch: Option<com::Watch>,
    /// `None` when the policy class is not there, which leaves every default where it is.
    policy: Option<com::PolicyConfig>,
    events: Sender<Event>,
    record: record::Record,
    /// What the record holds, as read at the start and kept since: every keeping writes it whole.
    kept: record::Kept,
    /// The original FxSound once found, watched through its process, and as the log names it:
    /// while it runs, it is looked at without the process list.
    original: Option<(com::ProcessWatch, String)>,
    /// The endpoints whose sessions are watched ([`System::watch_sessions`]).
    sessions: HashMap<String, com::SessionWatch>,
    /// The recording endpoint whose recorders are watched ([`System::watch_recorders`]).
    recorders: Option<(String, com::SessionWatch)>,
    /// The playback endpoint whose sessions are watched for who plays ([`System::watch_app_sessions`]).
    app_watch: Option<(String, com::SessionWatch)>,
    /// A probe of a far device's loopback that did not come back in time
    /// ([`System::probe_far_end`]): none other is started while it is under way.
    far_probe: Option<deadline::Deadlined<Result<(), FarRefused>>>,
    /// The read of the devices' effects that is out ([`enhancers`]).
    effects_read: Option<deadline::Deadlined<EffectFacts>>,
    /// The engine's one session handler (K7): every session change an [`Event::Console`].
    _console: Option<com::session::ConsoleWatch>,
    /// This process's user, read once.
    user_sid: Option<String>,
    /// The start-time one-shot's done-mark ([`first_defaults::DoneMark`]).
    done_mark: first_defaults::DoneMark,
    /// The levels CrossFX last left on the FxSound endpoints ([`level`]).
    level_file: level::LevelFile,
}

impl Windows {
    fn new(events: Sender<Event>) -> Result<Self, AudioError> {
        let (enumerator, watch) = Self::connect(&events)?;
        let policy = com::PolicyConfig::new()
            .map_err(|error| {
                log::error!(
                    "the default-device policy is not there ({error}): CrossFX cannot make its \
                     virtual device the default"
                );
            })
            .ok();
        let record = record::Record::of_user();
        let kept = record.read();
        let console = com::session::ConsoleWatch::start(events.clone());
        Ok(Self {
            enumerator,
            _watch: watch,
            policy,
            events,
            record,
            kept,
            original: None,
            sessions: HashMap::new(),
            recorders: None,
            app_watch: None,
            far_probe: None,
            effects_read: None,
            _console: console,
            user_sid: com::session::own_user_sid(),
            done_mark: first_defaults::DoneMark::of_user(),
            level_file: level::LevelFile::of_user(),
        })
    }

    /// A watch of who records from `id` ([`com::Device::watch_recorders`]), or why there is none.
    fn recorder_watch(&self, id: &str) -> windows_core::Result<com::SessionWatch> {
        self.enumerator
            .device(id)
            .and_then(|device| device.watch_recorders(self.events.clone(), id))
    }

    /// A new enumerator, and the endpoint notifications registered with it.
    fn connect(
        events: &Sender<Event>,
    ) -> Result<(com::Enumerator, Option<com::Watch>), AudioError> {
        let enumerator = com::Enumerator::new()
            .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
        let watch = enumerator
            .watch(events.clone())
            .map_err(|error| log::warn!("no endpoint notifications: {error}"))
            .ok();
        Ok((enumerator, watch))
    }

    /// Every active endpoint, both directions, as the enumerator lists them.
    fn list(&self) -> windows_core::Result<Vec<Endpoint>> {
        let mut all = Vec::new();
        for direction in DeviceDirection::ALL {
            all.extend(self.enumerator.endpoints(direction)?);
        }
        Ok(all)
    }
}

/// Those of `names` that one of `processes` (executable's file name, session ID) runs as, in the
/// session `own` ([`System::running`]); names compared without regard to case. Only a process whose
/// name matches is looked at. A process whose session is `None` counts, as does every one when
/// `own` cannot be read: a stand-aside lasts rather than ends on what is not known.
pub(crate) fn running_among<'a>(
    names: &[String],
    processes: impl Iterator<Item = (&'a str, Option<u32>)> + Clone,
    own: Option<u32>,
) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            processes.clone().any(|(exe, session)| {
                exe.eq_ignore_ascii_case(name)
                    && own.is_none_or(|own| session.is_none_or(|session| session == own))
            })
        })
        .cloned()
        .collect()
}

impl System for Windows {
    fn endpoint_raw_support(&mut self, id: &str) -> Option<bool> {
        let device = self.enumerator.device(id).ok()?;
        Some(device.raw_support() == raw::RawSupport::Supported)
    }

    /// The endpoints — through a new enumerator when the audio service went away under the old
    /// one, as the Linux engine connects again to a PipeWire that restarted
    /// (`docs/spec/12-audio-io.md` §22): the notifications registered with the old one went with
    /// it, and the policy object, which lives in the same service, is made again too. The streams
    /// see the same loss on their own and end with `Outcome::ServiceGone`, which has the
    /// endpoints read again — this — and the lanes retried with the backoff. The old enumerator
    /// is kept until a new one is there, so that a service still on its way back leaves the
    /// engine as it was, to try again on the next read.
    fn endpoints(&mut self) -> Result<Vec<Endpoint>, AudioError> {
        let error = match self.list() {
            Ok(all) => return Ok(all),
            Err(error) => error,
        };
        if !com::is_service_gone(&error) {
            return Err(AudioError::WindowsAudioUnavailable(error.message()));
        }
        log::warn!("the Windows audio service went away ({error}); connecting to it again");
        let (enumerator, watch) = Self::connect(&self.events)?;
        self._watch = watch;
        self.enumerator = enumerator;
        self.policy = com::PolicyConfig::new().ok();
        // The sessions watched were the old service's: watched again on the new one.
        self.sessions.clear();
        self.app_watch = None;
        self.recorders = None;
        self.list()
            .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))
    }

    fn defaults(&mut self, direction: DeviceDirection) -> Defaults {
        self.enumerator.defaults(direction)
    }

    fn name_cable(
        &mut self,
        lanes: &crossfx_core::cable_names::Lanes,
        wish: crossfx_core::cable_names::Wish,
    ) -> crossfx_core::cable_names::CableNames {
        crossfx_policy::cable::apply(lanes, wish)
    }

    /// The devnodes: every one the system enumerates and every FxSound endpoint's parent, each
    /// classified; a devnode with a disabled playback endpoint marked so — and the install's facts.
    fn driver_scan(&mut self, endpoints: &[Endpoint]) -> driver::Scan {
        read_driver_scan(&self.enumerator, endpoints)
    }

    fn set_default(
        &mut self,
        _direction: DeviceDirection,
        id: &str,
        role: Role,
    ) -> Result<(), AudioError> {
        let written = match self.policy.as_ref() {
            Some(policy) => policy.set_default(id, role),
            None => Err(windows::Win32::Foundation::E_NOINTERFACE.into()),
        };
        match written {
            Ok(()) => Ok(()),
            // The audio service restarted under the policy object, or the object was never made:
            // a new one, once, before giving up.
            Err(error) if self.policy.is_none() || com::is_service_gone(&error) => {
                self.policy = com::PolicyConfig::new().ok();
                self.policy
                    .as_ref()
                    .ok_or_else(|| {
                        AudioError::WindowsAudioUnavailable(
                            "the default-device policy is not available".to_owned(),
                        )
                    })?
                    .set_default(id, role)
                    .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))
            }
            Err(error) => Err(AudioError::WindowsAudioUnavailable(error.message())),
        }
    }

    /// The original FxSound, when it runs. Once found it is watched through its process, and the
    /// process list — a snapshot of every process and thread, milliseconds of CPU — is read again
    /// only once that process has ended.
    fn original_fxsound(&mut self) -> Option<String> {
        if let Some((watch, name)) = self.original.as_ref() {
            if !watch.has_exited() {
                return Some(name.clone());
            }
            self.original = None;
        }
        let processes = com::processes();
        let process = original::find(&processes)?;
        let name = format!(
            "{} (process {})",
            process.image.as_deref().unwrap_or(&process.exe),
            process.pid
        );
        if let Some(watch) = com::ProcessWatch::open(process.pid) {
            self.original = Some((watch, name.clone()));
        }
        Some(name)
    }

    fn claimed(&mut self) -> PerDirection<Option<String>> {
        self.kept.claimed.clone()
    }

    fn keep_claimed(&mut self, claimed: &PerDirection<Option<String>>) {
        self.kept.claimed = claimed.clone();
        self.record.write(&self.kept);
    }

    fn users_cables(&mut self) -> PerDirection<Defaults> {
        self.kept.users.clone()
    }

    fn keep_users_cables(&mut self, cables: &PerDirection<Defaults>) {
        self.kept.users = cables.clone();
        self.record.write(&self.kept);
    }

    fn start_stream(
        &mut self,
        plan: StreamPlan,
        dsp: LaneDsp,
        system_mute: bool,
        gain: f32,
    ) -> Result<Box<dyn LaneStream>, StartFailure> {
        stream::Stream::start(plan, dsp, self.events.clone(), system_mute, gain)
            .map(|stream| Box::new(stream) as Box<dyn LaneStream>)
    }

    fn watch_volume(
        &mut self,
        id: &str,
        direction: DeviceDirection,
    ) -> Option<Box<dyn VolumeWatch>> {
        let device = self.enumerator.device(id).ok()?;
        match device.volume(self.events.clone(), Event::Volume(direction)) {
            Ok(volume) => Some(Box::new(volume)),
            Err(error) => {
                log::info!("{id}: no volume to follow ({error}); the lane plays at unity");
                None
            }
        }
    }

    fn watch_real_volume(&mut self, id: &str) -> Option<Box<dyn VolumeWatch>> {
        self.enumerator
            .device(id)
            .and_then(|device| device.volume(self.events.clone(), Event::RealVolume))
            .map(|volume| Box::new(volume) as Box<dyn VolumeWatch>)
            .map_err(|error| log::debug!("{id}: its mute and volume are not known ({error})"))
            .ok()
    }

    fn watch_microphone_volume(&mut self, id: &str) -> Option<Box<dyn VolumeWatch>> {
        self.enumerator
            .device(id)
            .and_then(|device| device.volume(self.events.clone(), Event::MicrophoneVolume))
            .map(|volume| Box::new(volume) as Box<dyn VolumeWatch>)
            .map_err(|error| log::debug!("{id}: its level is not known ({error})"))
            .ok()
    }

    /// Made anew, each one: the engine asks after every read of the endpoints, and a watch made
    /// before the audio service restarted — which the endpoints' own enumerator may live through
    /// — tells of nothing.
    fn watch_sessions(&mut self, ids: &[String]) -> Vec<String> {
        // Dropped here, on the control thread: never from inside a callback.
        self.sessions.clear();
        for id in ids {
            let watched = self
                .enumerator
                .device(id)
                .and_then(|device| device.watch_sessions(self.events.clone(), id));
            match watched {
                Ok(watch) => {
                    self.sessions.insert(id.clone(), watch);
                }
                Err(error) => log::info!("{id}: its sessions cannot be watched ({error})"),
            }
        }
        ids.iter()
            .filter(|id| self.sessions.contains_key(*id))
            .cloned()
            .collect()
    }

    fn watch_recorders(&mut self, id: Option<&str>) {
        // Dropped here, on the control thread: never from inside a callback.
        self.recorders = None;
        let Some(id) = id else {
            return;
        };
        match self.recorder_watch(id) {
            Ok(watch) => self.recorders = Some((id.to_owned(), watch)),
            Err(error) => log::info!("{id}: who records from it cannot be watched ({error})"),
        }
    }

    /// Asked of the watch on `id` — made now, when there is none: one refused before is tried
    /// again on every asking, rather than left to the next read of the endpoints.
    fn recorders(&mut self, id: &str) -> Recording {
        if self
            .recorders
            .as_ref()
            .is_none_or(|(watched, _)| watched != id)
        {
            match self.recorder_watch(id) {
                Ok(watch) => self.recorders = Some((id.to_owned(), watch)),
                Err(error) => {
                    log::debug!("{id}: who records from it cannot be watched ({error})");
                    return Recording::UNKNOWN;
                }
            }
        }
        let Some((_, watch)) = self.recorders.as_mut() else {
            return Recording::UNKNOWN;
        };
        match watch.recorders() {
            Ok(heard) => Recording {
                active: Some(heard.recording),
                heard: heard.followed,
                pids: heard.pids,
            },
            Err(error) => {
                log::debug!("{id}: who records from it cannot be told ({error})");
                Recording::UNKNOWN
            }
        }
    }

    fn is_played_to(&mut self, id: &str) -> Option<bool> {
        self.enumerator
            .device(id)
            .and_then(|device| device.playing())
            // Debug, as `playing`: asked on every beat while a levelled device is up.
            .map_err(|error| log::debug!("{id}: who plays to it cannot be told ({error})"))
            .map(|playing| !playing.is_empty())
            .ok()
    }

    fn playing(&mut self, id: &str) -> Vec<u32> {
        self.enumerator
            .device(id)
            .and_then(|device| device.playing())
            .map_err(|error| log::debug!("{id}: who plays to it cannot be told ({error})"))
            .unwrap_or_default()
    }

    fn sessions(&mut self, id: &str) -> Vec<(u32, bool)> {
        self.enumerator
            .device(id)
            .and_then(|device| device.sessions())
            .map_err(|error| log::debug!("{id}: its sessions cannot be listed ({error})"))
            .unwrap_or_default()
    }

    fn session_peaks(&mut self, id: &str) -> Vec<(u32, f32)> {
        self.enumerator
            .device(id)
            .and_then(|device| device.session_peaks())
            .map_err(|error| log::debug!("{id}: its sessions' levels cannot be read ({error})"))
            .unwrap_or_default()
    }

    fn watch_app_sessions(&mut self, id: Option<&str>) {
        // Dropped here, on the control thread: never from inside a callback.
        self.app_watch = None;
        let Some(id) = id else {
            return;
        };
        match self
            .enumerator
            .device(id)
            .and_then(|device| device.watch_playback(self.events.clone(), id))
        {
            Ok(watch) => self.app_watch = Some((id.to_owned(), watch)),
            Err(error) => {
                log::info!("{id}: its sessions cannot be watched for who plays ({error})")
            }
        }
    }

    fn playback_sessions(&mut self, id: &str, meters: bool) -> Option<Vec<SessionSound>> {
        if self
            .app_watch
            .as_ref()
            .is_none_or(|(watched, _)| watched != id)
        {
            match self
                .enumerator
                .device(id)
                .and_then(|device| device.watch_playback(self.events.clone(), id))
            {
                Ok(watch) => self.app_watch = Some((id.to_owned(), watch)),
                Err(error) => {
                    log::debug!("{id}: its sessions cannot be watched for who plays ({error})");
                    return None;
                }
            }
        }
        let (_, watch) = self.app_watch.as_mut()?;
        match watch.playback(meters) {
            Ok(sessions) => Some(sessions),
            Err(error) => {
                log::debug!("{id}: its sessions cannot be listed ({error})");
                // Watches made before the audio service went are stale: made again next time.
                self.app_watch = None;
                None
            }
        }
    }

    fn front(&mut self) -> Option<u32> {
        com::foreground_pid()
    }

    fn name_reader(&mut self) -> Option<Box<dyn app_names::NameReader>> {
        app_names::Reader::spawn().map(|reader| Box::new(reader) as Box<dyn app_names::NameReader>)
    }

    fn last_default(&mut self, endpoint: &Endpoint) -> Option<u64> {
        com::install::last_default(&endpoint.id, endpoint.direction)
    }

    fn idle(&mut self) -> Option<Duration> {
        com::install::idle()
    }

    fn probe_far_end(&mut self, id: &str) -> Result<(), FarRefused> {
        // One that has not come back is still in its activation: none other beside it.
        if let Some(stuck) = self.far_probe.as_ref() {
            if matches!(
                stuck.poll(Instant::now()),
                deadline::Waited::Pending | deadline::Waited::Overdue
            ) {
                log::debug!("{id}: the last probe of a far end's loopback has not come back");
                return Err(FarRefused::Unavailable);
            }
            self.far_probe = None;
        }
        let device = id.to_owned();
        let probe = deadline::spawn("crossfx-far-probe", FAR_PROBE_TIMEOUT, move |sender| {
            let _ = sender.send(probe_loopback(&device));
        });
        let probe = match probe {
            Ok(probe) => probe,
            Err(error) => {
                log::debug!("{id}: no thread to probe its loopback on: {error}");
                return Err(FarRefused::Unavailable);
            }
        };
        match probe.wait(Instant::now() + FAR_PROBE_TIMEOUT) {
            deadline::Waited::Done(answer) => answer,
            deadline::Waited::Lost => Err(FarRefused::Unavailable),
            deadline::Waited::Pending | deadline::Waited::Overdue => {
                log::warn!(
                    "{id}: a probe of its loopback for the echo canceller did not come back \
                     within {FAR_PROBE_TIMEOUT:?}"
                );
                self.far_probe = Some(probe);
                Err(FarRefused::Unavailable)
            }
        }
    }

    fn console_session(&mut self) -> bool {
        com::session::is_console_session()
    }

    fn console_watched(&self) -> bool {
        self._console.is_some()
    }

    fn lane_lock(&mut self, endpoint: &str) -> coexist::LockAttempt {
        com::session::take_lane_mutex(
            &coexist::lane_mutex_name(endpoint),
            self.user_sid.as_deref(),
        )
    }

    fn user_sid(&mut self) -> Option<String> {
        self.user_sid.clone()
    }

    fn defaults_done(&mut self) -> Option<String> {
        self.done_mark.read()
    }

    fn mark_defaults_done(&mut self, record_id: &str) {
        self.done_mark.write(record_id);
    }

    fn process_name(&mut self, pid: u32) -> Option<String> {
        if let Some(image) = com::process_image(pid)
            && let Some(name) = std::path::Path::new(&image).file_name()
        {
            return Some(name.to_string_lossy().into_owned());
        }
        // A protected process or one that refuses the query: the process list still names it.
        com::processes()
            .into_iter()
            .find(|process| process.pid == pid)
            .map(|process| process.exe)
    }

    fn running(&mut self, names: &[String]) -> Option<Vec<String>> {
        let processes = com::session::processes()?;
        Some(running_among(
            names,
            processes
                .iter()
                .map(|process| (process.exe.as_str(), Some(process.session))),
            com::session::own_session(),
        ))
    }

    fn process_path(&mut self, pid: u32) -> Option<String> {
        com::process_image(pid).map(|image| image.to_string())
    }

    fn endpoint_scalar(&mut self, id: &str) -> Option<f32> {
        let device = self.enumerator.device(id).ok()?;
        match device.volume_levels() {
            Ok((scalar, ..)) => Some(scalar),
            Err(error) => {
                log::debug!("{id}: its volume cannot be read ({error})");
                None
            }
        }
    }

    fn set_endpoint_scalar(&mut self, id: &str, scalar: f32) -> Result<(), AudioError> {
        self.enumerator
            .device(id)
            .and_then(|device| device.set_volume_scalar(scalar))
            .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))
    }

    fn endpoint_level(&mut self, id: &str) -> Option<levelling::EndpointLevel> {
        self.enumerator
            .device(id)
            .and_then(|device| device.endpoint_level())
            .map_err(|error| log::debug!("{id}: its volume cannot be read ({error})"))
            .ok()
    }

    fn set_endpoint_level(
        &mut self,
        id: &str,
        write: &levelling::LevelWrite,
    ) -> Result<(), AudioError> {
        self.enumerator
            .device(id)
            .and_then(|device| device.set_endpoint_level(write))
            .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))
    }

    fn fxsound_levels(&mut self) -> level::Levels {
        self.level_file.read()
    }

    fn keep_fxsound_levels(&mut self, levels: &level::Levels) -> bool {
        self.level_file.write(levels)
    }

    fn start_effects_read(&mut self, wanted: Vec<enhancers::Wanted>) -> bool {
        self.effects_read =
            deadline::spawn("crossfx-effects", enhancers::READ_TIMEOUT, move |sender| {
                if let Some(facts) = enhancers::read_windows(&wanted) {
                    let _ = sender.send(facts);
                }
            })
            .map_err(|error| log::warn!("no thread to read the devices' effects on: {error}"))
            .ok();
        self.effects_read.is_some()
    }

    fn effects_read(&mut self, now: Instant) -> Waited<EffectFacts> {
        self.effects_read
            .as_ref()
            .map_or(Waited::Lost, |read| read.poll(now))
    }

    fn play_silence(&mut self, id: &str, longest: Duration) -> Option<Box<dyn std::any::Any>> {
        test_sound::Silence::start(id, longest)
            .map(|silence| Box::new(silence) as Box<dyn std::any::Any>)
    }

    fn apo_facts(
        &mut self,
        endpoints: &[Endpoint],
        scan: &driver::Scan,
        console: bool,
    ) -> apo::ApoProbe {
        apo::probe_apo_facts(endpoints, &scan.install, console)
    }

    fn write_apo_blob(&mut self, endpoint_id: &str, bytes: &[u8]) -> Result<(), String> {
        apo::write_apo_blob_with(&self.enumerator, endpoint_id, bytes)
    }

    fn read_apo_heartbeat(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoHeartbeat> {
        apo::read_apo_heartbeat_with(&self.enumerator, endpoint_id)
    }

    fn read_apo_meters(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoMeters> {
        apo::read_apo_meters_with(&self.enumerator, endpoint_id)
    }

    fn read_apo_probe(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoProbeStatus> {
        apo::read_apo_probe_with(&self.enumerator, endpoint_id)
    }

    fn shared_format(&mut self, endpoint_id: &str) -> Option<(u32, u32, u32)> {
        let mix = self
            .enumerator
            .device(endpoint_id)
            .ok()?
            .mix_format()
            .ok()?;
        Some((mix.rate, u32::from(mix.channels), mix.mask.unwrap_or(0)))
    }

    fn probe_capture_apo(
        &mut self,
        endpoints: &[Endpoint],
        selected: Option<&str>,
        console: bool,
        install: &driver::InstallFacts,
    ) -> capture_apo::CaptureProbe {
        apo::probe_capture_facts(&self.enumerator, endpoints, selected, console, install)
    }

    fn probe_capture_shared(&mut self, endpoint_id: &str) -> capture_apo::SharedCaptureProbe {
        self.enumerator
            .device(endpoint_id)
            .map(|device| device.probe_shared_capture())
            .unwrap_or(capture_apo::SharedCaptureProbe::Unavailable)
    }

    fn probe_render_shared(&mut self, endpoint_id: &str) -> capture_apo::SharedCaptureProbe {
        // The probe asks nothing about the direction: a client of the endpoint's own mix format,
        // shared, initialised and dropped.
        self.probe_capture_shared(endpoint_id)
    }

    fn audio_service_pid(&mut self) -> Option<u32> {
        apo::current_audiosrv_pid()
    }

    fn write_capture_blob(&mut self, endpoint_id: &str, bytes: &[u8]) -> Result<(), String> {
        apo::write_capture_blob_with(&self.enumerator, endpoint_id, bytes)
    }

    fn read_capture_heartbeats(
        &mut self,
        endpoint_id: &str,
    ) -> crossfx_core::apo::CaptureHeartbeats {
        apo::read_capture_heartbeats_with(&self.enumerator, endpoint_id)
    }

    fn read_capture_meters(
        &mut self,
        endpoint_id: &str,
        raw: bool,
    ) -> Option<crossfx_core::apo::ApoCaptureMeters> {
        apo::read_capture_meters_with(&self.enumerator, endpoint_id, raw)
    }

    fn listen_to_capture(
        &mut self,
        endpoint_id: &str,
    ) -> Option<Box<dyn capture_meters::CaptureListener>> {
        capture_meters::Listener::start(endpoint_id)
            .map(|listener| Box::new(listener) as Box<dyn capture_meters::CaptureListener>)
    }

    fn remove_capture_clsid_from_endpoint(&mut self, endpoint_id: &str) -> bool {
        apo::remove_capture_clsid_from_endpoint(endpoint_id)
    }

    fn remove_our_clsid_from_endpoint(&mut self, endpoint_id: &str) -> bool {
        apo::remove_our_clsid_from_endpoint(endpoint_id)
    }

    fn now_filetime(&mut self) -> u64 {
        apo::now_filetime()
    }
}

/// The devnodes: every one the system enumerates and every FxSound endpoint's parent, each
/// classified; a devnode with a disabled playback endpoint marked so — and the install's facts.
/// Read only (the configuration manager, the endpoints' parents, CrossFX's registry keys): the
/// engine's scan and `--self-test`'s ([`probe::ModeProbe`]).
pub(crate) fn read_driver_scan(
    enumerator: &com::Enumerator,
    endpoints: &[Endpoint],
) -> driver::Scan {
    let parents: Vec<String> = endpoints
        .iter()
        .filter(|endpoint| endpoint.virtual_kind() == Some(VirtualKind::FxSound))
        .filter_map(|endpoint| endpoint.devnode().map(str::to_owned))
        .collect();
    let disabled: Vec<String> = enumerator
        .disabled_ids(DeviceDirection::Output)
        .iter()
        .filter_map(|id| com::cfgmgr::parent_of(id))
        .map(|parent| parent.instance_id)
        .collect();
    let mut devnodes = com::cfgmgr::driver_devnodes(&parents);
    for devnode in &mut devnodes {
        devnode.disabled_endpoint = disabled
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&devnode.devnode.instance_id));
    }
    driver::Scan {
        devnodes,
        install: com::install::read(),
    }
}

/// How long the control thread waits for a probe of a far device's loopback
/// ([`System::probe_far_end`]): an activation normally takes milliseconds.
const FAR_PROBE_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether a loopback of the playback endpoint `id` can be opened now: on a probe's own thread,
/// in the apartment it joins first and leaves last.
fn probe_loopback(id: &str) -> Result<(), FarRefused> {
    let _apartment = com::Apartment::join().map_err(|error| {
        log::debug!("{id}: no apartment to probe its loopback in ({error})");
        FarRefused::Unavailable
    })?;
    match com::Enumerator::new()
        .and_then(|enumerator| enumerator.device(id))
        .and_then(|device| device.probe_loopback())
    {
        Ok(()) => Ok(()),
        Err(error) if com::is_device_in_use(&error) => Err(FarRefused::InUse),
        Err(error) => {
            log::debug!("{id}: no loopback for the echo canceller yet ({error})");
            Err(FarRefused::Unavailable)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The engine
// ---------------------------------------------------------------------------------------------

/// How a lane's stream is stopped, and what becomes of its claim on the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The default stays where it is: the lane moves to another device, or is rebuilt.
    Keep,
    /// The default goes back first: the lane is ending (detached, the power off, shutting down,
    /// no device left).
    HandBack,
    /// The default is left where it is and forgotten: the original FxSound holds it now.
    Abandon,
}

/// One direction's worth of engine state.
struct Lane {
    enabled: bool,
    want_default: bool,
    needs_rules: bool,
    attempts: u32,
    next_attempt: Instant,
    last_error: Option<AudioError>,
    /// The candidates' names at the last run of the rules (`devices::choose_device`, rule 5).
    previous_names: Vec<String>,
    /// The real device the rules chose last.
    target: Option<String>,
    /// The lane is on `target` but plays nothing: the power is off, or the original FxSound runs.
    held: bool,
    /// The input lane is on `target`, holds its default, and keeps the microphone closed: nobody
    /// records from its cable (module docs, "The microphone").
    dormant: bool,
    /// The virtual device the lane stands on.
    virtual_device: Option<VirtualDevice>,
    /// The DSP, while no stream has it.
    dsp: Option<LaneDsp>,
    stream: Option<Box<dyn LaneStream>>,
    /// A stream's thread that did not end when asked, with the DSP still on it
    /// ([`Ended::left_behind`]): the lane waits for it, and runs again once it has ended.
    left_behind: Option<LeftBehind>,
    /// The virtual device's own volume, for the output lane while it runs.
    volume: Option<Box<dyn VolumeWatch>>,
    /// The lane's claim on its direction's defaults.
    claim: Option<Claim>,
    /// The desktop picked a device the lane follows: the roles it moved are taken back at the
    /// next run of the rules, whether the lane moves or already plays there.
    reclaim: bool,
    /// Where the lane's default goes as APO mode takes its place, before what the rules remember
    /// ([`Engine::apply_apo_output_rules`]).
    give_back_to: Option<String>,
    /// The device the lane is on was the rules' last resort — nothing remembered, and the default
    /// on a virtual device, as a killed run leaves it, or on a cable Windows gave it by itself
    /// (module docs, "Whose default it is") — so the default the settings remember
    /// ([`UiToAudio::SeedRememberedDefaults`]) still outranks it when it arrives after the rules
    /// first ran, as it would have had it arrived before.
    blind: bool,
    /// What the GUI was last told the lane is attached to.
    attached: Option<String>,
    last_status: AudioStatus,
    /// When the GUI was last told it.
    last_status_at: Option<Instant>,
    last_cycles: u64,
    /// The format of the lane's last stream, reported while it has none.
    last_format: Option<(u32, u16)>,
    /// Counted by the lane's streams that have ended.
    totals: Totals,
    /// When the lane's current stream was started.
    built_at: Option<Instant>,
    /// The lane's devices that went and are not back ([`returns`]).
    missing: Vec<returns::Missing>,
    /// After a wake: until when the rules wait for the device the lane was on ([`returns`]).
    wake: Option<returns::Wake>,
    /// The lane's rules wait for a device that went, the lane silent on its target ([`returns`]).
    waiting: bool,
    /// After a wake: until when the lane stays silent at most.
    wake_mute_until: Option<Instant>,
    /// The engine holds the lane silent (the sleep).
    system_mute: bool,
    /// The exclusive-mode latch (the driver design §4.6): another application holds one of the
    /// lane's endpoints exclusively, and the lane waits, stopped and with its default given back,
    /// until something changes ([`Latch`]).
    exclusive: Option<Latch>,
    /// The generation of the lane's last stream started: an [`Event::ExclusiveOverride`] of an
    /// older one is stale.
    generation: u64,
    /// What the lane holds of its virtual endpoint's hand-over mutex while it renders
    /// ([`coexist`]).
    hold: Option<coexist::Hold>,
    /// Until when the lane waits for that mutex, another process holding it.
    hand_over_until: Option<Instant>,
    /// The output lane stands aside for another program ([`coexist::Aside`]).
    aside: Option<coexist::Aside>,
    /// The fight guard's moves within its window ([`Engine::count_fight`]).
    fights: Vec<Instant>,
}

/// What a lane's exclusive-mode latch holds: the endpoint another application holds in exclusive
/// mode, and the plan the lane was refused on — its virtual endpoint and its real device.
///
/// While the lane's rules give a plan with the held endpoint in it, they make no attempt: no
/// timer, no poll and no unrelated device event clears the latch — the rules moving the lane by
/// themselves, onto a device plugged in, included. Whatever clears it allows one attempt: the
/// user's power, device pick, mode change or "Try again" (`UiToAudio::Restart`), the held endpoint
/// or the real device changing in the endpoint list, a wake from sleep, a default change (neither
/// CrossFX's own nor the original FxSound's) that moves the lane's plan, and a plan without the
/// held endpoint. A hold met again latches again at once, with no backoff.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Latch {
    /// The endpoint held: the lane's virtual endpoint or its real device.
    held: String,
    /// The lane's virtual endpoint when it was refused (the playback side it stands on).
    virtual_endpoint: String,
    /// Its real device then.
    target: String,
    /// A default of the lane's direction moved since, neither by CrossFX nor by the original
    /// FxSound: a plan that differs from this one is then worth its attempt.
    default_moved: bool,
}

impl Lane {
    fn new(enabled: bool, want_default: bool, dsp: LaneDsp) -> Self {
        Self {
            enabled,
            want_default,
            needs_rules: enabled,
            attempts: 0,
            next_attempt: Instant::now(),
            last_error: None,
            previous_names: Vec::new(),
            target: None,
            held: false,
            dormant: false,
            virtual_device: None,
            dsp: Some(dsp),
            stream: None,
            left_behind: None,
            volume: None,
            claim: None,
            reclaim: false,
            give_back_to: None,
            blind: false,
            attached: None,
            last_status: AudioStatus::default(),
            last_status_at: None,
            last_cycles: 0,
            last_format: None,
            totals: Totals::default(),
            built_at: None,
            missing: Vec::new(),
            wake: None,
            waiting: false,
            wake_mute_until: None,
            system_mute: false,
            exclusive: None,
            generation: 0,
            hold: None,
            hand_over_until: None,
            aside: None,
            fights: Vec::new(),
        }
    }

    fn retry_later(&mut self, now: Instant) {
        self.next_attempt = now + backoff(self.attempts);
        self.attempts = self.attempts.saturating_add(1);
        self.needs_rules = true;
    }

    /// Forget the backoff, and the error it was serving, once the lane's stream has stayed up for
    /// as long as the wait before it (the Linux engine's `Lane::forgive_if_stable`).
    fn forgive_if_stable(&mut self, now: Instant) {
        let Some(built_at) = self.built_at else {
            return;
        };
        if self.stream.is_some() && now >= built_at + backoff(self.attempts.saturating_sub(1)) {
            self.attempts = 0;
            self.last_error = None;
        }
    }

    /// What the lane is attached to, as the GUI is told it: its device while it plays there, or
    /// is held there by the power or by the original FxSound, or waits there for a recorder or for
    /// a device that went ([`returns`]).
    fn attachment(&self) -> Option<&str> {
        if self.enabled && (self.stream.is_some() || self.held || self.dormant || self.waiting) {
            self.target.as_deref()
        } else {
            None
        }
    }
}

/// Leaving APO for a lane mode waits for the effect to acknowledge the disengaged blob before
/// the output lane starts its stream again (TECH-11): a fresh heartbeat with
/// `applied_generation >= generation` and a state other than Processing, or
/// [`apo::APO_DISENGAGE_WAIT`] at most — the rest of the engaged lease while the blob could not be
/// written, since the effect processes on until then.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ApoDisengage {
    until: Instant,
    generation: u32,
    endpoints: Vec<String>,
    /// The endpoint the effect ran on, while the disengaged blob is not written there.
    unwritten: Option<String>,
}

/// The endpoints a disengaged blob could not be written to, tried again until it is or the lease
/// of the engaged one before it is up: from then on the effect has disengaged by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ApoDisengageRetry {
    endpoints: Vec<String>,
    next: Instant,
    until: Instant,
}

/// What one run of a lane's rules chose, and what it spent choosing it.
struct Choice {
    selection: Result<Selection, AudioError>,
    fresh_pick: bool,
    start_over: bool,
}

/// The control thread's state, and every rule of the engine.
pub(crate) struct Engine<S: System> {
    system: S,
    notify: Sender<AudioToUi>,
    /// Every active endpoint, both directions, as last read.
    endpoints: Vec<Endpoint>,
    /// A runtime handle per endpoint ID, for [`AudioDevice::id`]: stable for the run.
    ids: HashMap<String, u32>,
    defaults: PerDirection<Defaults>,
    /// The defaults as Windows last reported them (`IMMNotificationClient::OnDefaultDeviceChanged`),
    /// from the first read on: what a role was before a change, for telling a pick from a
    /// fallback ([`PendingDefault::before`]). `None` until the first read.
    reported: Option<PerDirection<Defaults>>,
    /// Changes of a default not decided on yet, each role's last ([`Self::decide_defaults`]).
    pending: PerDirection<Vec<(Role, PendingDefault)>>,
    /// Where each role was before Windows moved it onto a virtual cable by itself (module docs,
    /// "Whose default it is") — as the cable arrived, as a fallback, onto a cable a lane stands on,
    /// while the original FxSound ran, or onto an endpoint that could not be read in time — for as
    /// long as the role stays there: where a default nobody chose goes back to
    /// ([`Self::put_placements_back`]).
    placed: PerDirection<Placements>,
    /// Per role, the virtual cable the user made its default themselves while CrossFX ran — the
    /// desktop moving it there, from a device still there, onto a cable listed for longer than
    /// [`PICK_WAIT`] that no lane stands on, the original FxSound not running
    /// ([`Self::decide_default`]) — in this run, or in one before it, as CrossFX's record keeps it
    /// ([`record`]): what says that default is theirs.
    users_cables: PerDirection<Defaults>,
    /// The default from before CrossFX as the settings file has it: the app's word
    /// ([`UiToAudio::SeedRememberedDefaults`]), or what this run has told it since
    /// ([`AudioToUi::RememberedDefault`]), which the app writes there. The settings' word on a
    /// cable is the user's ([`Self::remembers`]).
    settings_default: PerDirection<String>,
    /// The device the app is about to announce for each lane, from its settings
    /// ([`StartOptions::output_device`]): the user's pick until one is made ([`Self::remembers`]).
    saved: PerDirection<String>,
    /// Every endpoint of each direction, the likeliest device of the user's first
    /// ([`Self::weigh_devices`]).
    likely: PerDirection<Vec<String>>,
    /// Until when a default found on a cable at the start — of Windows' or the user's, with
    /// nothing yet to tell which — waits for the app's first word before CrossFX moves it as
    /// Windows' ([`Self::put_placements_back`]): the settings may remember the cable as the
    /// user's. `None` once the app has spoken, or the wait is up ([`REPAIR_PATIENCE`]).
    waiting_for_app: Option<Instant>,
    /// Something changed what Windows' defaults on the cables are, or whether CrossFX may move
    /// them — a placement decided on, an endpoint listed for the first time, the app's first word:
    /// they are looked at again once the rules have run ([`Self::settle`]).
    placements_due: bool,
    /// When each endpoint listed was first listed in this run — `None` for one listed by the first
    /// read, there before CrossFX, unless it is a cable, which may have been installed just then —
    /// for telling Windows giving a cable just installed the default
    /// from the user picking one that was there ([`Self::decide_default`]).
    arrived: HashMap<String, Option<Instant>>,
    echoes: PerDirection<Echoes>,
    lanes: PerDirection<Lane>,
    memory: PerDirection<SelectionMemory>,
    preference: PerDirection<Preference>,
    handover: ChainHandover,
    input_spec: ChainSpec,
    input_spec_pending: bool,
    /// The output calibration's table and the output lane's calibration (AGENTS.md 3.13): the
    /// entry for the real device the output stream renders to, written before the stream starts
    /// ([`Self::start_stream`]), so it plays from the stream's first block.
    calibration: lane_dsp::CalibrationFeed,
    /// The stream of silence that runs the output lane for the calibration window's test sound
    /// (`test_sound`), and when it goes at the latest.
    probe_silence: Option<(Box<dyn std::any::Any>, Instant)>,
    /// The volumes the hearing check's last tone is heard through, as the GUI was told, and when
    /// they were read (`test_sound`); `None` for any other sound.
    tone_volume: Option<(crossfx_core::calibration::ProbeVolume, Instant)>,
    /// What was last read of the devices a tone is heard through, for a reading that fails.
    tone_volumes: crossfx_core::calibration::LastVolumes,
    /// What the effect plays besides the presets, in APO mode.
    apo_stages: apo_stages::StagesLink,
    /// A microphone measurement is armed (K5, design §5.1): the integration hook future hooks
    /// that mix the computer's sound into the microphone or re-route either lane on their own
    /// must consult, staying quiet while it is `true`. Set only by the measurement request and
    /// cleared when it ends or is stopped; nothing else in this build reads it yet.
    measurement_hold: bool,
    /// The measurement in flight (K5): its RAW capture worker and workflow phase.
    measure: Option<crate::measure_session::Measurement>,
    /// The output lane's wait-free probe report, for the measurement workflow.
    probe_status: lane_dsp::ProbeReportLink,
    lane_events: PerDirection<Sender<DspEvent>>,
    /// The original FxSound, while it runs.
    original: Option<String>,
    next_original_check: Instant,
    /// When a session opened on FxSound's driver last had the original looked for
    /// ([`Event::Session`]): at once, or by the first read of the process list after it.
    session_look: Option<Instant>,
    /// A session opened on FxSound's driver within [`ORIGINAL_EVERY`] of [`Self::session_look`]
    /// waits for the next read of the process list, which is its look.
    session_waits: bool,
    /// An endpoint of FxSound's driver was listed at the last read: the one thing the original
    /// cannot run without, and so the condition for looking for it at all.
    driver_seen: bool,
    /// The endpoints whose sessions are watched ([`System::watch_sessions`]): the playback ones
    /// of FxSound's driver, where the original's capture shows.
    sessions_watched: Vec<String>,
    /// The recording side of the input lane's cable, whose recorders were last asked to be
    /// watched ([`System::watch_recorders`]).
    recorders_watched: Option<String>,
    /// Who wants the input lane's microphone open.
    recorders: Recorders,
    asleep_since: Option<Instant>,
    /// When the system last woke.
    woke: Option<Instant>,
    headset_warned: Option<(String, String)>,
    last_devices: Option<Vec<AudioDevice>>,
    /// The input endpoints' real facts last sent to the GUI (K5 refusals).
    last_input_facts: Vec<crossfx_core::messages::InputDeviceFacts>,
    /// The virtual cables' endpoints as that list was told.
    last_cables: Vec<String>,
    devices_dirty: bool,
    list_dirty: bool,
    /// When the repair of a default left on a virtual device is due — at the start, and once the
    /// original FxSound has quit; `None` once made.
    repair_due: Option<Instant>,
    /// CrossFX's record of the endpoint each lane holds its defaults on ([`record`]), as last
    /// kept: at the start, what the last run left.
    claimed: PerDirection<Option<String>>,
    connection_error: Option<AudioError>,
    /// The endpoints could not be read: how many reads have failed in a row, and when the next is
    /// due ([`Self::refresh_endpoints`]).
    endpoint_retry: Option<(u32, Instant)>,
    /// The audio service went away, and the GUI has been told.
    disconnected: bool,
    generation: u64,
    /// Echo cancellation is asked for (`UiToAudio::SetEchoCancel`): the microphone's stream runs
    /// the canceller when it knows a far device ([`Self::echo_plan`]).
    echo_cancel: bool,
    /// What the user hears the far end on (`UiToAudio::SetEchoListening`).
    echo_listening: crossfx_core::EchoListening,
    /// Where the canceller's far end comes from, its retries and its report ([`echo`]).
    far: echo::FarEnd,
    /// Settings ▸ Microphone ▸ "Your PC's sound along with the microphone" (Windows, 1.2):
    /// mix what the PC's programs play into the processed microphone.
    pc_sound_in_mic: bool,
    /// The last PC-sound report sent to the GUI, so a repeating tick says nothing new.
    pc_sound_told: Option<(bool, String)>,
    /// The sound mode the user chose ([`UiToAudio::SetAudioMode`], `StartOptions::audio_mode`):
    /// kept as chosen, whatever runs.
    audio_mode: AudioMode,
    /// How it resolves on the facts as last read ([`Self::resolve_mode`]); `None` before the first
    /// read of the endpoints.
    mode: Option<Resolution>,
    /// The microphone's audio input choice (`UiToAudio::SetAudioInputMode`,
    /// `StartOptions::audio_input_mode`, 1.2.1), kept as chosen.
    audio_input_mode: crossfx_core::AudioInputMode,
    /// The playback endpoints of the FxSound devnode CrossFX owns while it works (entry 3's lane
    /// stands on them). Found again at every read by provenance ([`driver::facts`]), never kept by
    /// id.
    crossfx_owned: Vec<String>,
    /// Every playback endpoint of a devnode CrossFX owns, whatever its state: entry 4's lane never
    /// stands on one ([`driver::DriverFacts::ours`]); the rest of the FxSound endpoints are
    /// entry 4's.
    crossfx_ours: Vec<String>,
    /// An FxSound playback endpoint this run saw a default left on by no program: Windows' fallback
    /// onto it after the device the role was on went ([`Self::decide_default`]), or an original
    /// FxSound that is not installed quitting while it held it. Beside the claimed-defaults record,
    /// the only FxSound endpoint [`Self::left_behind`] gives a default back from (the driver
    /// design §4.8, "the record or the lane says"). Forgotten once looked at
    /// ([`Self::repair_defaults`]) and whenever the original FxSound starts or an installed one
    /// quits ([`Self::check_original`]): what the original holds then is its own (K8), never a
    /// mark from before it ran (review N2).
    seen_left: Option<String>,
    /// Every FxSound endpoint id this run has listed, gone or not: whether a role Windows moved
    /// came off the original FxSound's own device ([`Self::decide_default`]), whose defaults are
    /// its own (K8).
    fxsound_listed: HashSet<String>,
    /// The recording endpoints known this run to be a virtual device's or a mixer's
    /// ([`Endpoint::may_have_the_effect`]), there or not any more: a cable uninstalled is still no
    /// microphone that will be plugged in again ([`Self::capture_selected_microphone_id`]).
    virtual_inputs: HashSet<String>,
    /// The FxSound driver's devnodes and the install's facts as last read
    /// ([`System::driver_scan`]).
    scan: driver::Scan,
    /// This session is the active console session (the console rule, [`coexist`]).
    console: bool,
    /// The account this process runs as ([`System::user_sid`]).
    user_sid: Option<String>,
    /// Where the start-time one-shot of the FxSound driver's defaults stands ([`first_defaults`]).
    one_shot: first_defaults::OneShot,
    /// The record's `DefaultsBefore` has had its one chance to seed the default from before CrossFX
    /// ([`Self::seed_from_record`]).
    record_seeded: bool,
    /// The known-processors list: programs the user let process the FxSound device's sound before,
    /// asked about at once ([`coexist`], `StartOptions::known_processors`,
    /// [`UiToAudio::StepAsideFor`]).
    known_processors: Vec<String>,
    /// Whether a browser can be heard, while the application asks ([`browsers`]).
    browser_watch: Option<browsers::BrowserWatch>,
    /// Who plays to both of the output lane's devices now ([`coexist`], N10).
    suspects: Vec<coexist::Suspect>,
    /// Since when the program the output lane stands aside for has played nothing to the real
    /// device while others could be heard on the FxSound device ([`coexist::Aside::Processor`],
    /// rule 5).
    not_processing_since: Option<Instant>,
    /// The program the user said to step aside for ([`UiToAudio::StepAsideFor`]) while that could
    /// not be done — the output lane off the FxSound device, or aside already —: stood aside for at
    /// the first look that can, for as long as it runs ([`coexist`]).
    aside_asked: Option<String>,
    /// The programs the user took the processing back from ([`UiToAudio::ProcessAgain`]): not
    /// asked about again until they have closed.
    declined: Vec<String>,
    /// The virtual cable's names ([`cable_names`]).
    naming: cable_names::Naming,
    /// The probable processors the GUI has been told of in this run, by name, each as often as it
    /// was.
    hinted: Vec<String>,
    /// When the probable processors are looked at next while the output lane is on an FxSound
    /// endpoint.
    next_processor_look: Instant,
    /// When the console rule is read again on the beat, where session changes are not heard
    /// ([`System::console_watched`]).
    next_console_look: Instant,
    /// The levels CrossFX last left on the FxSound endpoints, per driver entry (18.3, [`level`]):
    /// read at the start, kept as they change.
    levels: level::Levels,
    /// The driver entry and the FxSound endpoint the output lane's running stream captures, when
    /// 18.3's rule looked at it as the stream started: whose level is kept when the stream stops.
    level_lane: Option<(audio_mode::Entry, String)>,
    /// The real device the output lane's running stream plays to ([`silent`]).
    real_output: Option<silent::RealDevice>,
    /// The real device the output lane's last stream left, if somebody had silenced it by then.
    silenced_by_somebody: Option<String>,
    /// Whether that device's own level is low, over the lane's streams.
    quiet_output: crossfx_core::quiet_output::Watch,
    /// A "Level" between its two writes ([`levelling`]).
    levelling: Option<levelling::Pending>,
    /// What the output lane's gain is held to ([`levelling`], "Coming").
    lane_gain: levelling::LaneGain,
    /// What the GUI was last told of it ([`AudioToUi::RealOutput`]).
    real_output_told: Option<RealOutput>,
    /// The microphone the input lane is attached to ([`microphone`]).
    microphone: Option<microphone::Microphone>,
    microphone_level_stale: bool,
    /// The devices' effects ([`enhancers`]).
    effects: enhancers::Reads,
    /// The APO facts as last probed, overlaid with the engine's dynamic load verdict.
    apo_facts: ApoFacts,
    /// Eligible render endpoints registered for the effect (composite EFX lists our CLSID and the
    /// context key exists), sorted.
    apo_registered: Vec<String>,
    /// Eligible render endpoints listing our CLSID (whether or not the context key exists), sorted.
    apo_listed: Vec<String>,
    /// The outputs Windows did not load the effect on in this run (path U ran on them; cleared by
    /// `RefreshApo` alone): what fails on one says nothing of the others.
    apo_load_failed: std::collections::BTreeSet<String>,
    /// The outputs the effect has gone from ([`apo::ApoProbe::dropped`]), as last probed.
    apo_dropped: Vec<String>,
    /// Whether path U was already attempted on the current fault of the registration (or since
    /// `RefreshApo`): at most one removal attempt per fault, failed removal included, so the
    /// 1 s probe does not retry path U every second.
    apo_broken_removal_attempted: bool,
    /// The fault that every reading of the registration has found lately.
    apo_broken: Option<apo::BrokenRegistration>,
    /// Whether the COM class, the `AudioEngine` entry and the DLL were in order at the last reading.
    /// A fault that has taken the effect off every output is not in [`Self::apo_broken`], and still
    /// there for an output that comes later.
    apo_com_ok: bool,
    /// The APO control blob writer's session state.
    apo_session: apo::ApoSession,
    /// How many distinct CAPX write failures were logged for the current error episode (test
    /// seam for the log-once behaviour, reset only by the test itself).
    #[cfg(test)]
    apo_write_warn_count: u32,
    /// Generation of the latest non-renewal blob written (engage, parameter/event change or
    /// disengage), or 0 before any. Renewals do not change it.
    apo_last_change_generation: u32,
    /// Latest non-renewal generation the effect's heartbeat has acknowledged, reported in
    /// [`ApoStatusSnapshot::applied_change_generation`] so `--watch` can tell real applied
    /// changes from lease renewals.
    apo_applied_change_generation: u32,
    /// The APO status last told to the GUI.
    apo_status_told: Option<ApoStatusSnapshot>,
    /// When the APO status was last sent (frames/written_at changes coalesced to at most once a
    /// second).
    apo_status_at: Option<Instant>,
    /// When the heartbeat and meters were last read from CAPX.
    apo_last_heartbeat_read: Option<Instant>,
    apo_last_meter_read: Option<Instant>,
    /// The latest heartbeat read and its derived flags.
    apo_last_heartbeat: Option<ApoHeartbeat>,
    apo_heartbeat_fresh: bool,
    apo_heartbeat_processing: bool,
    /// The latest meters read.
    apo_last_meters: Option<ApoMeters>,
    /// Whether the synthetic meters currently hold non-silent APO meter data (so stale/missing
    /// meters or a stopped effect zero them once).
    apo_meters_active: bool,
    /// Since when the APO target has played audio without the effect ever showing itself: the
    /// negative load verdict's timer (rev 4 R4-D39; SEC-1).
    apo_playing_without_hb_since: Option<Instant>,
    /// The last "is anything playing to the target?" session check: throttled to
    /// [`apo::APO_HEARTBEAT_POLL`], reset on engage/target change.
    apo_watchdog_playing_at: Option<Instant>,
    apo_watchdog_playing: bool,
    /// When the shared probe before the negative load verdict succeeded: the verdict waits one
    /// more heartbeat poll and playing check after it.
    apo_load_probed_at: Option<Instant>,
    /// The endpoints the effect is known to have loaded on, by a fresh heartbeat of any state, each
    /// with the audio service's process then. What plays there without a heartbeat bypasses the
    /// effect (an exclusive stream) and says nothing about its registration. Forgotten with the
    /// registration, on `RefreshApo` and when the audio service restarts.
    apo_load_evidence: Vec<(String, Option<u32>)>,
    /// Heartbeats written before this FILETIME are of the effect that evidence was forgotten for.
    apo_load_evidence_from: u64,
    /// Retry gate after a failed CAPX write.
    apo_retry_at: Option<Instant>,
    /// When the APO facts are probed again periodically.
    apo_next_probe: Instant,
    /// The disengage acknowledgement waited for while leaving APO for a lane mode (TECH-11).
    apo_disengage_pending: Option<ApoDisengage>,
    /// The disengaged blob's failed writes ([`Self::retry_apo_disengage`]).
    apo_disengage_retry: Option<ApoDisengageRetry>,
    /// Set by [`UiToAudio::DisengageApo`] while the app runs the remove helper: disengage and do
    /// not re-engage until `RefreshApo` clears it, even though the resolution still says APO.
    apo_suspended: bool,
    /// The capture APO ("CrossFX microphone") facts as last probed.
    capture_probe: capture_apo::CaptureProbe,
    /// The resolved microphone path (D31) and its honest reason.
    capture_path: Option<capture_apo::CapturePathDecision>,
    /// The capture control blob writer's session state.
    capture_session: capture_apo::CaptureApoSession,
    /// The last capture heartbeat read, its derived view and when it was read.
    capture_heartbeats: crossfx_core::apo::CaptureHeartbeats,
    /// The one of [`Self::capture_heartbeats`] that speaks for the microphone.
    capture_last_heartbeat: Option<crossfx_core::apo::ApoCaptureHeartbeat>,
    capture_hb_view: capture_apo::CaptureHeartbeatView,
    capture_last_hb_read: Option<Instant>,
    /// The capture load watchdog, its retry delay, the negative verdict and the once-per-episode
    /// path U flag.
    capture_watchdog: capture_apo::CaptureWatchdog,
    capture_retry_at: Option<Instant>,
    /// By microphone: what fails on one of them says nothing of the others.
    capture_load_failed: std::collections::BTreeSet<String>,
    capture_broken_removal_attempted: bool,
    /// The fault that every reading of the capture registration has found lately.
    capture_broken: Option<apo::BrokenRegistration>,
    /// A fresh heartbeat of any state has been seen since this capture registration/target was
    /// armed: proves the capture effect loaded (§4.4), so the watchdog gives no negative verdict.
    capture_load_evidence: bool,
    /// A fresh heartbeat proved the capture registration listed as pending is already loaded
    /// (pickup or a completed restart before the helper state was rewritten): ignore the pending
    /// flag until the helper state drops it or the selected microphone/APO facts change.
    capture_restart_verified: bool,
    /// The calibration wizard asked for the capture-only measurement stream
    /// ([`UiToAudio::CaptureMeasurement`]): deliberately separate from
    /// [`UiToAudio::KeepInputAwake`], which is for [`Self::capture_meters`].
    capture_measurement: bool,
    /// The effect's live meters while the microphone's page is in sight.
    capture_meters: capture_meters::CaptureMetersView,
    /// A `--watch --meters` stream reads them ([`UiToAudio::WatchInputMeters`]).
    capture_meters_watched: bool,
    /// This Windows session is locked ([`Event::Locked`]).
    locked: bool,
    /// The capture-only calibration measurement stream failed to start (honest failure; reset
    /// when the measurement session ends or the wizard retries).
    capture_measurement_failed: bool,
    /// Endpoints whose disengaged capture blob write failed and is retried until it succeeds.
    capture_disengage_retry: Vec<String>,
    /// When the disengage retry was last attempted.
    capture_disengage_retry_at: Option<Instant>,
    /// Set by `DisengageApo` while the helper removes the APO, cleared by `RefreshApo`.
    capture_suspended: bool,
    /// The calibration wizard's hold on the capture blob (disengaged until released).
    capture_hold: Option<capture_mode::CaptureHold>,
    /// The capture status last told to the GUI, and when it was last sent.
    capture_status_told: Option<Option<crossfx_core::apo::ApoMicrophoneSnapshot>>,
    capture_status_at: Option<Instant>,
    /// Warnings logged for capture blob write errors (throttled by the session's last error).
    capture_write_warn_count: u32,
    /// The current clock, for helpers called without `now`.
    last_now: Instant,
    /// Presets by application on Windows (item 3.6, design S): the chooser, the rules the app
    /// sent, the names cache and the last words told to the GUI.
    app_presets: apps::AppPresets,
}

impl<S: System> Engine<S> {
    fn new(
        mut system: S,
        notify: Sender<AudioToUi>,
        dsp: PerDirection<LaneDsp>,
        handover: ChainHandover,
        lane_events: PerDirection<Sender<DspEvent>>,
        options: &StartOptions,
    ) -> Self {
        let PerDirection { mut output, input } = dsp;
        let probe_status = output.probe_status_link();
        let (calibration, reader) =
            lane_dsp::CalibrationFeed::new(options.output_calibrations.clone());
        output.listen_to_calibration(reader);
        if !options.output_enabled {
            log::info!("output lane: starts off");
        }
        if !options.want_default {
            log::info!("both lanes start leaving the default devices where they are");
        }
        // `language` names PipeWire nodes, which Windows has none of, and per-target volumes are
        // CrossFX's own nodes' (U10): the volume a Windows lane plays at is its virtual device's.
        let levels = system.fxsound_levels();
        let claimed = system.claimed();
        for (direction, endpoint) in claimed.iter() {
            if let Some(endpoint) = endpoint {
                log::info!(
                    "{} lane: the last run recorded holding the default on {endpoint}",
                    direction.key()
                );
            }
        }
        let users_cables = system.users_cables();
        let app_presets = apps::AppPresets::with_reader(system.name_reader());
        let mut engine = Self {
            system,
            notify,
            endpoints: Vec::new(),
            ids: HashMap::new(),
            defaults: PerDirection::default(),
            reported: None,
            pending: PerDirection::default(),
            placed: PerDirection::default(),
            users_cables,
            settings_default: PerDirection::default(),
            saved: PerDirection {
                output: options.output_device.clone(),
                input: options.input_device.clone(),
            },
            likely: PerDirection::default(),
            waiting_for_app: None,
            placements_due: false,
            arrived: HashMap::new(),
            echoes: PerDirection::default(),
            lanes: PerDirection {
                output: Lane::new(options.output_enabled, options.want_default, output),
                input: Lane::new(false, options.want_default, input),
            },
            memory: PerDirection::default(),
            preference: PerDirection::default(),
            handover,
            input_spec: ChainSpec::voice(),
            input_spec_pending: false,
            calibration,
            probe_silence: None,
            tone_volume: None,
            tone_volumes: crossfx_core::calibration::LastVolumes::default(),
            apo_stages: apo_stages::StagesLink::default(),
            measurement_hold: false,
            measure: None,
            probe_status,
            lane_events,
            original: None,
            next_original_check: Instant::now(),
            session_look: None,
            session_waits: false,
            driver_seen: false,
            sessions_watched: Vec::new(),
            recorders_watched: None,
            recorders: Recorders::default(),
            asleep_since: None,
            woke: None,
            headset_warned: None,
            last_devices: None,
            last_input_facts: Vec::new(),
            last_cables: Vec::new(),
            devices_dirty: true,
            list_dirty: true,
            repair_due: None,
            claimed,
            connection_error: None,
            endpoint_retry: None,
            disconnected: false,
            generation: 0,
            echo_cancel: false,
            echo_listening: crossfx_core::EchoListening::Automatic,
            far: echo::FarEnd::default(),
            pc_sound_in_mic: options.pc_sound_in_mic,
            pc_sound_told: None,
            audio_mode: options.audio_mode.clone(),
            mode: None,
            audio_input_mode: options.audio_input_mode.clone(),
            crossfx_owned: Vec::new(),
            crossfx_ours: Vec::new(),
            seen_left: None,
            fxsound_listed: HashSet::new(),
            virtual_inputs: options
                .input_device_is_cable
                .then(|| options.input_device.clone())
                .into_iter()
                .collect(),
            scan: driver::Scan::default(),
            // Read at the start ([`Self::start`]).
            console: true,
            user_sid: None,
            one_shot: first_defaults::OneShot::Open,
            record_seeded: false,
            known_processors: options.known_processors.clone(),
            browser_watch: None,
            suspects: Vec::new(),
            not_processing_since: None,
            aside_asked: None,
            declined: Vec::new(),
            naming: cable_names::Naming::default(),
            hinted: Vec::new(),
            next_processor_look: Instant::now(),
            next_console_look: Instant::now(),
            levels,
            level_lane: None,
            real_output: None,
            silenced_by_somebody: None,
            quiet_output: crossfx_core::quiet_output::Watch::default(),
            levelling: None,
            lane_gain: levelling::LaneGain::default(),
            real_output_told: None,
            microphone: None,
            microphone_level_stale: false,
            effects: enhancers::Reads::default(),
            apo_facts: ApoFacts::default(),
            apo_registered: Vec::new(),
            apo_listed: Vec::new(),
            apo_load_failed: std::collections::BTreeSet::new(),
            apo_dropped: Vec::new(),
            apo_broken_removal_attempted: false,
            apo_broken: None,
            apo_com_ok: true,
            apo_session: apo::ApoSession::default(),
            #[cfg(test)]
            apo_write_warn_count: 0,
            apo_last_change_generation: 0,
            apo_applied_change_generation: 0,
            apo_status_told: None,
            apo_status_at: None,
            apo_last_heartbeat_read: None,
            apo_last_meter_read: None,
            apo_last_heartbeat: None,
            apo_heartbeat_fresh: false,
            apo_heartbeat_processing: false,
            apo_last_meters: None,
            apo_meters_active: false,
            apo_playing_without_hb_since: None,
            apo_watchdog_playing_at: None,
            apo_watchdog_playing: false,
            apo_load_probed_at: None,
            apo_load_evidence: Vec::new(),
            apo_load_evidence_from: 0,
            apo_retry_at: None,
            apo_next_probe: Instant::now(),
            apo_disengage_pending: None,
            apo_disengage_retry: None,
            apo_suspended: false,
            capture_probe: capture_apo::CaptureProbe::default(),
            capture_path: None,
            capture_session: capture_apo::CaptureApoSession::default(),
            capture_heartbeats: crossfx_core::apo::CaptureHeartbeats::default(),
            capture_last_heartbeat: None,
            capture_hb_view: capture_apo::CaptureHeartbeatView::default(),
            capture_last_hb_read: None,
            capture_watchdog: capture_apo::CaptureWatchdog::default(),
            capture_retry_at: None,
            capture_load_failed: std::collections::BTreeSet::new(),
            capture_broken_removal_attempted: false,
            capture_broken: None,
            capture_load_evidence: false,
            capture_restart_verified: false,
            capture_measurement: false,
            capture_meters: capture_meters::CaptureMetersView::default(),
            capture_meters_watched: false,
            locked: false,
            capture_measurement_failed: false,
            capture_disengage_retry: Vec::new(),
            capture_disengage_retry_at: None,
            capture_suspended: false,
            capture_hold: None,
            capture_status_told: None,
            capture_status_at: None,
            capture_write_warn_count: 0,
            last_now: Instant::now(),
            app_presets,
        };
        for (direction, priority) in [
            (DeviceDirection::Output, &options.output_priority),
            (DeviceDirection::Input, &options.input_priority),
        ] {
            let DevicePriority {
                names,
                new_devices_first,
            } = priority;
            if rank_devices(
                engine.preference.get_mut(direction),
                names.clone(),
                *new_devices_first,
            ) && !engine.preference.get(direction).ranking.is_empty()
            {
                log::info!(
                    "{} lane: starts with {} devices ranked",
                    direction.key(),
                    engine.preference.get(direction).ranking.len()
                );
            }
        }
        engine
    }

    fn notify(&self, message: AudioToUi) {
        if self.notify.send(message).is_err() {
            log::debug!("no GUI is listening for audio notifications");
        }
    }

    /// Report a lane's error once, as the Linux engine does: not again until a stream has proved
    /// itself, whatever is retried meanwhile.
    fn report_error(&mut self, direction: DeviceDirection, error: AudioError) {
        self.report_error_about(direction, error, None);
    }

    /// [`Self::report_error`] for a trouble whose notice names its devices (N1–N3, N9; the
    /// driver design rev 2 §4.9) — the device, the one the sound went back to, and the program
    /// stood aside for (N8 of a processor): the names go just before the error, and only when it
    /// does.
    fn report_error_about(
        &mut self,
        direction: DeviceDirection,
        error: AudioError,
        names: Option<(Option<String>, Option<String>, Option<String>)>,
    ) {
        let lane = self.lanes.get_mut(direction);
        if lane
            .last_error
            .as_ref()
            .is_some_and(|last| std::mem::discriminant(last) == std::mem::discriminant(&error))
        {
            log::debug!("audio engine, {} lane, still: {error}", direction.key());
            return;
        }
        log::warn!("audio engine, {} lane: {error}", direction.key());
        lane.last_error = Some(error.clone());
        if let Some((device, given_back_to, program)) = names {
            self.notify(AudioToUi::TroubleDevices {
                direction,
                device,
                given_back_to,
                program,
            });
        }
        self.notify(AudioToUi::Error {
            direction: Some(direction),
            message: error.to_string(),
        });
    }

    /// Report an error about the engine as a whole, once.
    fn report_connection_error(&mut self, error: AudioError) {
        if self
            .connection_error
            .as_ref()
            .is_some_and(|last| std::mem::discriminant(last) == std::mem::discriminant(&error))
        {
            return;
        }
        log::warn!("audio engine: {error}");
        self.connection_error = Some(error.clone());
        self.notify(AudioToUi::Error {
            direction: None,
            message: error.to_string(),
        });
    }

    /// The first look at the system: the endpoints, the defaults, the original FxSound — looked
    /// for as soon as the first read lists its driver, before any lane's rules run ([`Self::settle`])
    /// — the first device list; the output lane's first stream, when it is on.
    fn start(&mut self, now: Instant) {
        self.last_now = now;
        // Who this engine is, and where (the driver design §4.5 rule 1, §4.7).
        self.user_sid = self.system.user_sid();
        self.console = self.system.console_session();
        if !self.console {
            log::warn!("this session is not the console session: the lanes stand aside");
        }
        self.repair_due = Some(now + REPAIR_PATIENCE);
        self.waiting_for_app = Some(now + REPAIR_PATIENCE);
        self.settle(now);
        self.tick(now);
    }

    // ---- reading the system ------------------------------------------------------------------

    /// Read the endpoints and the defaults again, and tell the GUI what changed; whether they
    /// could be read. A read that fails — the audio service gone — is tried again with the backoff
    /// ([`Self::tick`]), whether or not anything else asks for it: with no stream running nothing
    /// else would, and the engine would sit on the list from before the service went.
    fn refresh_endpoints(&mut self, now: Instant) -> bool {
        match self.system.endpoints() {
            Ok(endpoints) => {
                let before = std::mem::replace(&mut self.endpoints, endpoints);
                self.clear_latches_on_change(&before);
                self.note_missing(&before, now);
                if before != self.endpoints {
                    self.effects.devices_changed(now);
                }
                // The driver's devnodes and the install, read on every device change (§4.2).
                self.scan = self.system.driver_scan(&self.endpoints);
                self.fxsound_listed.extend(
                    self.endpoints
                        .iter()
                        .filter(|endpoint| {
                            endpoint.virtual_kind() == Some(endpoints::VirtualKind::FxSound)
                        })
                        .map(|endpoint| endpoint.id.clone()),
                );
                self.virtual_inputs.extend(
                    self.endpoints
                        .iter()
                        .filter(|endpoint| {
                            endpoint.direction == DeviceDirection::Input
                                && !endpoint.may_have_the_effect()
                        })
                        .map(|endpoint| endpoint.id.clone()),
                );
                self.connection_error = None;
                self.endpoint_retry = None;
                // One that is back, or that a run before this one left up: before anything plays
                // there ([`levelling`], "Leaving").
                let staying = self.lane_stays_on();
                self.leave_levelled(staying.as_deref());
            }
            Err(error) => {
                let attempts = self.endpoint_retry.map_or(0, |(attempts, _)| attempts);
                self.endpoint_retry = Some((attempts.saturating_add(1), now + backoff(attempts)));
                self.report_connection_error(error);
                return false;
            }
        }
        for direction in DeviceDirection::ALL {
            let defaults = self.system.defaults(direction);
            *self.defaults.get_mut(direction) = defaults;
        }
        // Windows' reports take over from the first read: what each role was before a change is
        // what the last report said, never a read made after the change (`PendingDefault`).
        let first = self.reported.is_none();
        if first {
            self.reported = Some(self.defaults.clone());
            self.forget_users_cables_moved_since();
        }
        let mut arrived = HashMap::with_capacity(self.endpoints.len());
        for endpoint in &self.endpoints {
            let at = match self.arrived.get(&endpoint.id) {
                Some(&at) => at,
                // A cable of the first read may have been installed a moment ago, Windows still
                // giving it its defaults: it counts as arriving now.
                None if first => self.is_cable(&endpoint.id).then_some(now),
                None => {
                    // Listed for the first time: a cable Windows put a default on before it could
                    // be read is looked at now (`decide_default`).
                    self.placements_due = true;
                    Some(now)
                }
            };
            arrived.insert(endpoint.id.clone(), at);
        }
        self.arrived = arrived;
        for direction in DeviceDirection::ALL {
            let defaults = self.defaults.get(direction).clone();
            let deciding = self.deciding(direction);
            // A placement made on an endpoint that could not be read yet is Windows' only if that
            // turns out to be a cable (`decide_default`).
            let readable: Vec<Role> = Role::ALL
                .into_iter()
                .filter(|&role| {
                    self.placed.get(direction).get(role).is_some_and(|placed| {
                        self.endpoints
                            .iter()
                            .any(|endpoint| endpoint.id == placed.endpoint)
                            && !self.is_cable(&placed.endpoint)
                            // Or an FxSound endpoint just arrived the arrival rule covers (§4.5).
                            && !self.fxsound_arrival(&placed.endpoint)
                    })
                })
                .collect();
            let placed = self.placed.get_mut(direction);
            placed.keep_current(&defaults, |role| deciding.contains(&role));
            for role in readable {
                placed.set(role, None);
            }
        }
        for endpoint in &self.endpoints {
            let next = u32::try_from(self.ids.len()).unwrap_or(u32::MAX);
            self.ids.entry(endpoint.id.clone()).or_insert(next);
        }
        self.list_dirty = true;
        // Where a call application plays may be another endpoint now.
        self.far.calls_due = true;
        true
    }

    /// The device list as the GUI wants it: every output, then every input, the Linux engine's
    /// sections, each with the likeliest device of the user's first ([`likely`]): the order the
    /// app's first priority list takes them in. The GUI shows them by that list.
    fn devices(&self) -> Vec<AudioDevice> {
        let ours = self.crossfx_endpoints();
        let mut published = Vec::new();
        for direction in DeviceDirection::ALL {
            let default = self.defaults.get(direction).main();
            let mut group: Vec<AudioDevice> = self
                .endpoints
                .iter()
                .filter(|endpoint| {
                    endpoint.direction == direction && endpoints::is_offered(endpoint, &ours)
                })
                .map(|endpoint| {
                    endpoint
                        .to_audio_device(self.ids.get(&endpoint.id).copied().unwrap_or(0), default)
                })
                .collect();
            let likely = self.likely.get(direction);
            group.sort_by_cached_key(|device| {
                let place = likely.iter().position(|id| *id == device.name);
                (place.unwrap_or(usize::MAX), device.description.clone())
            });
            published.extend(group);
        }
        published
    }

    /// Every device the rules may choose for a lane (`devices::choose_device`) and give a default
    /// back to ([`Self::give_back`]): every device offered ([`Self::devices`]) but a cable the user
    /// has not chosen for its direction ([`Self::chosen`]).
    ///
    /// A cable no lane stands on is offered like any other device, and the user who picks it, plays
    /// into it, or records from it has it played to and their default given back there. But the
    /// rules never come to it by themselves: installed, it would be "a device just added" (rule 5)
    /// — or, listed before the speakers, the "first device there is" (rule 7, and the hand-back's
    /// last resort), or the session default Windows gave it as it arrived (rules 2 and 6) — and the
    /// system's sound would go into it, where nobody hears it, with the default handed to it at the
    /// exit; and a cable installed for the microphone's lane would be the speakers' device, which
    /// the microphone never mixes into.
    fn device_infos(&self) -> Vec<DeviceInfo> {
        self.offered_infos(|endpoint| {
            endpoint.virtual_kind().is_none() || self.chosen(endpoint.direction, &endpoint.id)
        })
    }

    /// Every device offered ([`Self::devices`]) that `keep` keeps, as the device rules see devices.
    fn offered_infos(&self, keep: impl Fn(&Endpoint) -> bool) -> Vec<DeviceInfo> {
        let ours = self.crossfx_endpoints();
        self.endpoints
            .iter()
            .filter(|endpoint| endpoints::is_offered(endpoint, &ours) && keep(endpoint))
            .map(|endpoint| {
                endpoint.to_device_info(self.ids.get(&endpoint.id).copied().unwrap_or(0))
            })
            .collect()
    }

    /// Whether the user has chosen `id` as the device of the lane of `direction`, as far as the
    /// engine can tell: picked it, or has the settings remember it ([`Self::remembers`]), or has
    /// made it the system's default device themselves — never Windows by itself (module docs,
    /// "Whose default it is"), and not a run of CrossFX's that CrossFX's record says left the
    /// default there ([`record`]).
    fn chosen(&self, direction: DeviceDirection, id: &str) -> bool {
        let defaults = self.defaults.get(direction);
        let default = defaults.main_role().is_some_and(|role| {
            defaults.get(role) == Some(id) && !self.windows_default(direction, role, id)
        }) && self.claimed.get(direction).as_deref() != Some(id);
        default || self.remembers(direction, id)
    }

    /// Whether the user's own word names `id` as the device, or the default, of the lane of
    /// `direction`: they picked it — in CrossFX's list, the saved device the app announces among
    /// such picks, known from the start ([`Self::saved`]), or as the system's default the lane followed — or the settings remember it as
    /// the default from before CrossFX ([`Self::settings_default`]). What the rules chose, played
    /// to or found the default on by themselves is not among it ([`SelectionMemory`]'s other
    /// slots): a cable they came to by mistake would otherwise be the user's for good.
    fn remembers(&self, direction: DeviceDirection, id: &str) -> bool {
        let picked = match self.memory.get(direction).user_selected.as_str() {
            "" => self.saved.get(direction),
            picked => picked,
        };
        !id.is_empty() && (picked == id || self.settings_default.get(direction) == id)
    }

    /// Whether `role`'s default of `direction`, on `id`, is the user's own on a virtual cable: they
    /// made it the default themselves while CrossFX ran ([`Self::users_cables`]), or chose the
    /// cable ([`Self::remembers`]).
    fn users_cable(&self, direction: DeviceDirection, role: Role, id: &str) -> bool {
        self.users_cables.get(direction).get(role) == Some(id) || self.remembers(direction, id)
    }

    /// Whether `role`'s default of `direction`, on `id`, is Windows' rather than the user's (module
    /// docs, "Whose default it is"): `id` is a side of a virtual cable, and nothing says the user
    /// chose it ([`Self::users_cable`]). A default anywhere else is the user's, or CrossFX's own.
    fn windows_default(&self, direction: DeviceDirection, role: Role, id: &str) -> bool {
        (self.is_cable(id) && !self.users_cable(direction, role, id))
            // Or one Windows gave an FxSound endpoint as it arrived (the driver design §4.5 rule
            // 2): placed, for as long as it stays there.
            || (self.is_driver(id) && self.placed.get(direction).is(role, id))
    }

    /// Record what the user made `role`'s default of `direction`, as a decided change of it says
    /// ([`Self::decide_default`]): the cable, when they moved it onto one; nothing when they moved
    /// it anywhere else, or it lost its default. Never called for Windows' placements, which
    /// leave the user's cable theirs. Kept in CrossFX's record when it changed.
    fn users_chose(&mut self, direction: DeviceDirection, role: Role, cable: Option<String>) {
        let cables = self.users_cables.get_mut(direction);
        if cables.get(role) == cable.as_deref() {
            return;
        }
        cables.set(role, cable);
        let cables = self.users_cables.clone();
        self.system.keep_users_cables(&cables);
    }

    /// At the first read: forget each role's cable the record says the user chose, when the role
    /// is on some other endpoint now — moved while no CrossFX ran — unless that endpoint is
    /// CrossFX's own, where a run that was killed holding the role left it, or another cable
    /// nobody chose while the user's is still listed: Windows' placement, kept as one
    /// ([`Self::placed`]) for the role to go back to the user's cable.
    fn forget_users_cables_moved_since(&mut self) {
        let mut cables = self.users_cables.clone();
        for direction in DeviceDirection::ALL {
            let current = self.defaults.get(direction);
            for role in Role::ALL {
                let Some(cable) = cables.get(direction).get(role) else {
                    continue;
                };
                let moved = match current.get(role) {
                    None => true,
                    Some(now) if now == cable => false,
                    // On another cable nobody chose, the user's still listed: Windows' placement
                    // (module docs, "Whose default it is") — a cable installed while no CrossFX
                    // ran, or while nothing of CrossFX's was in the role's path — and the role
                    // goes back to the user's cable as any placement goes back.
                    Some(now)
                        if self.is_cable(now)
                            && self.is_cable(cable)
                            && !self.remembers(direction, now) =>
                    {
                        self.placed.get_mut(direction).set(
                            role,
                            Some(Placed {
                                endpoint: now.to_owned(),
                                before: Some(cable.to_owned()),
                            }),
                        );
                        self.placements_due = true;
                        false
                    }
                    Some(now) => {
                        !self.is_driver(now) && self.claimed.get(direction).as_deref() != Some(now)
                    }
                };
                if moved {
                    log::info!(
                        "{} lane: the {role:?} default the user had on {cable} has moved since",
                        direction.key()
                    );
                    cables.get_mut(direction).set(role, None);
                }
            }
        }
        if cables != self.users_cables {
            self.users_cables = cables;
            self.system.keep_users_cables(&self.users_cables);
        }
    }

    /// Whether `id` is a side of a virtual cable one of CrossFX's lanes stands on now — plays
    /// through, or holds its claim on — and so CrossFX's own, never a device of the user's: what
    /// plays into the input lane's cable is recorded with the voice, and the recording side of the
    /// output lane's records the desktop's sound.
    fn stands_on(&self, id: &str) -> bool {
        self.lanes.iter().any(|(_, lane)| {
            lane.enabled
                && (lane.stream.is_some() || lane.claim.is_some())
                && lane.virtual_device.as_ref().is_some_and(|device| {
                    device.kind.is_cable()
                        && (device.capture.as_deref() == Some(id)
                            || endpoints::device_of(&device.render, &self.endpoints)
                                .iter()
                                .any(|side| side == id))
                })
        })
    }

    /// Whether a default of `direction` may be given to `id`: a device the rules may choose
    /// ([`Self::device_infos`]) — a real one that is there, or a cable the user chose — and never
    /// CrossFX's own endpoint, nor a cable nobody chose.
    fn may_hold_default(&self, direction: DeviceDirection, id: &str) -> bool {
        self.device_infos()
            .iter()
            .any(|info| info.direction == direction && info.name == id)
    }

    /// Whether `id` is a side of a virtual cable: listed, and of a cable's kind — never the
    /// original FxSound's driver, whose defaults are CrossFX's or the original's.
    fn is_cable(&self, id: &str) -> bool {
        self.endpoints.iter().any(|endpoint| {
            endpoint.id == id && endpoint.virtual_kind().is_some_and(VirtualKind::is_cable)
        })
    }

    /// CrossFX's own endpoints, never a device (`endpoints::crossfx_endpoints`): the
    /// FxSound driver's, and both sides of the cable each lane stands on — the output lane's by its
    /// plan whether or not it is on, because a cable it would capture is never a device to play to,
    /// and the one it stands on now besides; the input lane's while it is on.
    fn crossfx_endpoints(&self) -> Vec<String> {
        let planned =
            endpoints::plan(&self.endpoints, self.output_kinds(), false, None, |_| false).output;
        let lanes: Vec<&VirtualDevice> = [
            planned.as_ref(),
            self.lanes
                .output
                .virtual_device
                .as_ref()
                .filter(|_| self.lanes.output.enabled),
            self.lanes
                .input
                .virtual_device
                .as_ref()
                .filter(|_| self.lanes.input.enabled),
        ]
        .into_iter()
        .flatten()
        .collect();
        endpoints::crossfx_endpoints(&self.endpoints, &lanes)
    }

    /// Whether `id` is CrossFX's, never the user's device nor the default they had before
    /// CrossFX: one of CrossFX's own endpoints, the endpoint a lane holds its defaults on — listed
    /// or not — or the one CrossFX's record says a run left them on ([`record`]).
    fn is_virtual(&self, id: &str) -> bool {
        self.crossfx_endpoints().iter().any(|ours| ours == id)
            || self.lanes.iter().any(|(direction, lane)| {
                lane.virtual_device
                    .as_ref()
                    .and_then(|device| device.default_endpoint(direction))
                    == Some(id)
            })
            || self
                .claimed
                .iter()
                .any(|(_, endpoint)| endpoint.as_deref() == Some(id))
    }

    /// Whether `id` is an endpoint of FxSound's own driver, which is never a device, whatever the
    /// lanes stand on.
    fn is_driver(&self, id: &str) -> bool {
        self.endpoints.iter().any(|endpoint| {
            endpoint.id == id && endpoint.virtual_kind() == Some(endpoints::VirtualKind::FxSound)
        })
    }

    /// Whether `id` is in the user's own use, so that the input lane takes no cable either side of
    /// which it is (`endpoints::plan`): the real device the output lane plays to — a cable the user
    /// picked for it — or a default of the user's there (module docs, "Whose default it is"),
    /// which no claim of a lane's and no record of CrossFX's put there. A cable Windows made the
    /// default by itself, as it was installed, is the microphone's to take.
    fn in_users_use(&self, id: &str) -> bool {
        let played_to =
            self.lanes.output.enabled && self.lanes.output.target.as_deref() == Some(id);
        played_to
            || DeviceDirection::ALL.into_iter().any(|direction| {
                Role::ALL.into_iter().any(|role| {
                    (self.defaults.get(direction).get(role) == Some(id)
                        && !self.windows_default(direction, role, id))
                        // Or the user's cable for a role Windows has just moved off it, which
                        // goes back there once the rules have run (`put_placements_back`).
                        || (self.users_cables.get(direction).get(role) == Some(id)
                            && self.placed.get(direction).get(role).is_some_and(|placed| {
                                placed.before.as_deref() == Some(id)
                            }))
                }) && self
                    .lanes
                    .get(direction)
                    .claim
                    .as_ref()
                    .is_none_or(|claim| claim.endpoint != id)
                    && self.claimed.get(direction).as_deref() != Some(id)
            })
    }

    /// Whether `id` is a real device of `direction` that is there now.
    fn is_listed(&self, direction: DeviceDirection, id: &str) -> bool {
        let ours = self.crossfx_endpoints();
        self.endpoints.iter().any(|endpoint| {
            endpoint.id == id
                && endpoint.direction == direction
                && endpoints::is_offered(endpoint, &ours)
        })
    }

    /// Whether the original FxSound runs, and what follows from its starting or quitting.
    ///
    /// Only while an endpoint of its driver is listed: the original shows an error and quits
    /// without its driver (`docs/spec/12-audio-io.md` §15), so a machine with only a cable never
    /// has its processes listed for it, and an original taken to run is taken to have gone with
    /// its driver. Looked at again in [`ORIGINAL_EVERY`] while it runs — its process watched, at
    /// no cost — or while the output lane captures the driver with no watch on its sessions, the
    /// way the original's own capture of it shows; otherwise in [`ORIGINAL_FALLBACK`], its start
    /// being seen at once ([`Event::Session`], a default moved onto its driver).
    fn check_original(&mut self, now: Instant) {
        // In APO mode the original's check is always armed (R4-D40): its device need not be listed
        // (the effect runs on the real endpoint), and starting FxSound.exe must disengage at once.
        let capture_apo = self.input_uses_capture_rules();
        let running = if self.driver_seen || self.apo_effective() || capture_apo {
            // Whatever has the list read — the beat a session waits for, the fallback's, a default
            // moved onto the driver — answers a session that waits: it is that session's look, and
            // the next one opened waits a beat from it (`Event::Session`).
            if std::mem::take(&mut self.session_waits) {
                self.session_look = Some(now);
            }
            self.system.original_fxsound()
        } else {
            None
        };
        let unwatched = self.lanes.output.stream.as_ref().is_some_and(|stream| {
            self.is_driver(&stream.plan().capture)
                && !self.sessions_watched.contains(&stream.plan().capture)
        });
        self.next_original_check = now
            + if running.is_some() || unwatched || self.apo_effective() || capture_apo {
                ORIGINAL_EVERY
            } else {
                ORIGINAL_FALLBACK
            };
        if running == self.original {
            return;
        }
        match (&self.original, &running) {
            (None, Some(original)) => {
                log::warn!(
                    "the original FxSound runs ({original}) and holds the virtual device: the \
                     output lane stands aside until it quits"
                );
                self.abort_capture_measurement_and_hold(now, "the original FxSound runs");
                // Whatever this run saw left on an FxSound endpoint before is the original's
                // now: a default it takes there is its own (K8, review N2).
                self.seen_left = None;
                let message = if self.apo_effective() || capture_apo {
                    crossfx_core::i18n::tr(APO_ORIGINAL_FXSOUND_RUNNING)
                } else {
                    crossfx_core::i18n::tr(ORIGINAL_FXSOUND_RUNNING)
                };
                self.notify(AudioToUi::Warning {
                    direction: Some(DeviceDirection::Output),
                    message,
                });
            }
            (Some(_), None) => {
                log::info!("the original FxSound has quit");
                // It gives its default back as it quits; one it was killed holding is left on its
                // driver, which nothing plays now. Looked at once the output lane has had its
                // moment to take over, as at the start — and only where it is not installed: an
                // installed original is started again, and its device and defaults are its own
                // (K8, §4.5).
                self.seen_left = if self.scan.install.original_installed {
                    // An installed original's defaults stay its own, a mark from before it ran
                    // included (review N2).
                    None
                } else {
                    let current = self.system.defaults(DeviceDirection::Output);
                    Role::ALL
                        .into_iter()
                        .filter_map(|role| current.get(role))
                        .find(|id| self.is_driver(id))
                        .map(str::to_owned)
                };
                let due = now + REPAIR_PATIENCE;
                self.repair_due = Some(self.repair_due.map_or(due, |pending| pending.min(due)));
            }
            _ => {}
        }
        self.original = running;
        if self.original.is_some() {
            // With the original's sound the calibration lane is off: end any measurement now
            // with a generation-matched Interrupted.
            self.interrupt_measure(now);
        }
        if self.original.is_some()
            && (self.apo_session.engaged || self.apo_effective() || self.capture_session.engaged)
        {
            self.disengage_apo(now, "the original FxSound runs");
            self.disengage_capture(now, "the original FxSound runs");
        }
        self.lanes.output.needs_rules = self.lanes.output.enabled;
    }

    // ---- the control channel -----------------------------------------------------------------

    /// Act on one control message. Everything but `Shutdown`, which ends the loop in [`run`].
    pub(crate) fn control(&mut self, message: UiToAudio, now: Instant) {
        self.last_now = now;
        // The app has spoken — the settings' word first (`startup_messages`): a default found on
        // a cable at the start is known by now to be the user's, or Windows'.
        if self.waiting_for_app.take().is_some() {
            self.placements_due = true;
        }
        match message {
            UiToAudio::SelectDevice {
                node_name,
                direction,
            } => self.select_device(direction, node_name, now),
            UiToAudio::DetachLane(direction) => self.detach_lane(direction),
            UiToAudio::RescanDevices => {
                self.devices_dirty = true;
                self.mark_enabled_lanes();
            }
            UiToAudio::SetAsDefault { direction, want } => {
                if self.lanes.get(direction).want_default != want {
                    // The power, off or on: a latch allows one attempt.
                    let why = if want {
                        "the power is on"
                    } else {
                        "the power is off"
                    };
                    self.clear_latch(direction, why);
                }
                let lane = self.lanes.get_mut(direction);
                if lane.want_default != want {
                    log::info!(
                        "{} lane: {} the default",
                        direction.key(),
                        if want { "takes" } else { "gives back" }
                    );
                }
                lane.want_default = want;
                lane.needs_rules = lane.enabled;
                if !want {
                    self.end_wait(direction);
                    if direction == DeviceDirection::Output {
                        // Power off disengages the APO at once (R4-D40; TECH-4).
                        self.disengage_apo(now, "the power is off");
                    }
                    if direction == DeviceDirection::Input {
                        // Power off disengages the capture APO at once too, and stops any
                        // calibration measurement stream and hold.
                        self.abort_capture_measurement_and_hold(now, "the power is off");
                        self.disengage_capture(now, "the power is off");
                    }
                    // Now, and on a lane that is off too: whatever it holds goes back.
                    let released = self.stop_lane(direction, Stop::HandBack);
                    let lane = self.lanes.get_mut(direction);
                    lane.held = lane.target.is_some();
                    lane.dormant = false;
                    // Answered only now, after the writes: a caller that removes the FxSound
                    // device waits for this, so the default is already off it.
                    self.notify(AudioToUi::DefaultHandedBack {
                        direction,
                        released,
                    });
                }
            }
            UiToAudio::Restart => {
                for direction in DeviceDirection::ALL {
                    // "Try again" (the notices N1–N3): each latch allows one attempt.
                    self.clear_latch(direction, "asked to try again");
                    self.end_wait(direction);
                    self.preference.get_mut(direction).try_refused();
                    self.stop_lane(direction, Stop::Keep);
                }
                self.devices_dirty = true;
                self.mark_enabled_lanes();
            }
            UiToAudio::Shutdown => self.shutdown(),
            // The microphone stream's own canceller (`stream::EchoPlan`): a stream running with
            // the other setting is restarted. Answered at once, as the message promises — with
            // where it stands now, which is not running while a stream that runs it has yet to
            // start — and again whenever that changes ([`Self::tell_echo`]).
            UiToAudio::SetEchoCancel(want) => {
                self.set_echo_cancel(want, now);
                let report = self.echo_report(now);
                let (running, detail) = self.far.answer(report);
                self.notify(AudioToUi::EchoCancel { running, detail });
            }
            // The user's pick of the far device ("Echo reference"): the far end's first rule
            // (`endpoints::far_end`). A stream running with another far device is restarted with
            // this one once the pick has held for `echo::FAR_CHANGE_HOLD` ([`Self::follow_far_end`],
            // `echo::FarEnd::holds`); a pick taken back within the hold restarts nothing.
            UiToAudio::SetEchoReference(pick) => {
                if pick != self.far.pick {
                    log::info!(
                        "input lane: the echo canceller's far end is {}",
                        pick.as_deref()
                            .map_or("chosen automatically".to_owned(), |pick| format!(
                                "the user's pick, {pick}"
                            ))
                    );
                }
                self.far.pick = pick.filter(|pick| !pick.is_empty());
            }
            // A running microphone stream is restarted with it at the next settle
            // ([`Self::held_echo_plan`]); the effect takes it at its next lock.
            UiToAudio::SetEchoListening(choice) => self.echo_listening = choice,
            UiToAudio::SetPcSoundInMic(want) => self.set_pc_sound_in_mic(want, now),
            UiToAudio::SetCableNames(wish) => self.naming.wish(wish),
            UiToAudio::SeedRememberedDefaults { output, input } => {
                for (direction, name) in [
                    (DeviceDirection::Output, output),
                    (DeviceDirection::Input, input),
                ] {
                    if name.is_empty() || self.is_virtual(&name) {
                        continue;
                    }
                    if self.is_cable(&name) {
                        // A cable the settings remember is the user's, whatever its default was
                        // taken for at the start (module docs, "Whose default it is"): what the
                        // lanes may do with it has changed.
                        self.mark_enabled_lanes();
                    }
                    self.settings_default.get_mut(direction).clone_from(&name);
                    self.seed_remembered_default(direction, name);
                }
            }
            UiToAudio::SetInputChain(name) => self.set_input_chain(&name),
            UiToAudio::SetDevicePriority {
                direction,
                names,
                new_devices_first,
            } => self.set_device_priority(direction, names, new_devices_first),
            // CrossFX's own nodes' volume per real device (U10) is the Linux engine's: a Windows
            // lane plays at its virtual device's own volume, which Windows keeps.
            UiToAudio::SeedTargetVolumes(_) => {}
            UiToAudio::SetOutputCalibrations(table) => self.calibration.set_table(table),
            UiToAudio::PreviewOutputCalibration { entry, compare } => {
                self.calibration
                    .set_preview(entry.map(|entry| (*entry, compare)));
            }
            UiToAudio::PlayProbe(request) => self.play_probe(&request, now),
            UiToAudio::StopProbe => self.stop_probe(now),
            UiToAudio::Measure(request) => self.start_measure(&request, now),
            UiToAudio::StopMeasure { generation } => {
                self.stop_measure(Some(generation), now);
            }
            UiToAudio::SystemSleeping(true) => self.go_to_sleep(now),
            UiToAudio::SystemSleeping(false) => self.wake_up(now),
            // The input lane's microphone is open only while something records from its cable, as
            // the Linux lane's is passive; the calibration and the meters hold it open meanwhile
            // (module docs, "The microphone").
            UiToAudio::KeepInputAwake(awake) => {
                if awake != self.recorders.awake {
                    log::info!(
                        "input lane: the microphone {} held open",
                        if awake { "is" } else { "is no longer" }
                    );
                }
                let recording = self.recorders.recording;
                self.recorders.set(awake, recording, now);
                self.follow_recorders(now);
                if !awake {
                    // The microphone opened for the page is let go of; for a stream that reads
                    // the meters the next beat goes on with whoever else records.
                    self.leave_capture_meters("nobody looks at them any more");
                }
            }
            UiToAudio::WatchInputMeters(watched) => self.watch_capture_meters(watched),
            // Windows does not move a stream onto a route of its own: the output-lane entries
            // naming a preset are the rules of the chooser (item 3.6, design S), applied at once.
            UiToAudio::SetAppRoutes(routes) => self.set_app_routes(routes, now),
            UiToAudio::SetAudioMode(mode) => {
                // A sound-mode change can replace the lane's probe/calibration path; end any
                // measurement in flight at once with a generation-matched Interrupted rather
                // than waiting for the next supervisor beat.
                self.interrupt_measure(now);
                self.set_audio_mode(mode);
            }
            UiToAudio::SetAudioInputMode(mode) => self.set_audio_input_mode(mode, now),
            UiToAudio::StepAsideFor(name) => self.step_aside_for(name),
            UiToAudio::ProcessAgain => self.process_again(),
            UiToAudio::WatchBrowsers(watch) => self.watch_browsers(watch, now),
            UiToAudio::ReadDeviceEffects(request) => self.effects.asked(request, now),
            UiToAudio::LevelOutput(device) => self.level_output(&device, now),
            UiToAudio::StopLevelling(device) => self.stop_levelling(&device, now),
            UiToAudio::RefreshApo => self.refresh_apo(now),
            UiToAudio::DisengageApo => self.suspend_apo(now),
            UiToAudio::DisengageApoOutput => self.suspend_apo_output(now),
            UiToAudio::DisengageApoInput => self.suspend_capture_apo(now),
            UiToAudio::HoldCaptureApo { token, hold } => {
                if hold {
                    self.start_capture_hold(token, now);
                } else {
                    self.release_capture_hold(token, now);
                }
            }
            UiToAudio::CaptureMeasurement(on) => self.set_capture_measurement(on, now),
        }
        // The settings' word is in: the record's `DefaultsBefore` fills the gap it may leave (§3.2
        // item 9, [`first_defaults`]).
        if self.waiting_for_app.is_none() {
            self.seed_from_record();
        }
        self.apply_idle_events();
    }

    fn mark_enabled_lanes(&mut self) {
        for (_, lane) in self.lanes.iter_mut() {
            lane.needs_rules = lane.enabled;
        }
    }

    // ---- the sound mode (the selector design §7.5, §7.6) -------------------------------------

    /// The user chose another sound mode: kept, and resolved again. Only a change of the effective
    /// entry moves anything ([`Self::resolve_mode`]).
    fn set_audio_mode(&mut self, mode: AudioMode) {
        if mode == self.audio_mode {
            return;
        }
        log::info!("sound mode: {mode} chosen");
        self.audio_mode = mode;
        for direction in DeviceDirection::ALL {
            self.clear_latch(direction, "another sound mode was chosen");
            self.end_wait(direction);
        }
        if self.mode.is_some() {
            // Resolved on the endpoints as last read; before the first read the read resolves it.
            self.resolve_mode();
        }
    }

    /// The user chose another audio input mode (1.2.1): kept, the input path resolved again and
    /// the input lane moved now; the output lane, its mode and the APO render effect are not
    /// touched.
    fn set_audio_input_mode(&mut self, mode: crossfx_core::AudioInputMode, now: Instant) {
        if mode == self.audio_input_mode {
            return;
        }
        log::info!("audio input: {mode} chosen");
        self.audio_input_mode = mode;
        if self.capture_path.is_some() {
            self.resolve_capture_path(now);
            if self.lanes.input.needs_rules && self.lanes.input.enabled {
                self.apply_rules(DeviceDirection::Input, now);
            }
            self.sync_capture(now);
            self.publish_attachment(DeviceDirection::Input);
        }
    }

    /// The facts the sound mode is resolved on, and entry 3's endpoints: the endpoint list and the
    /// driver's scan as last read ([`driver::facts`]: provenance by CrossFX's record and tag, each
    /// devnode's state, the install's facts) and the APO facts as last probed (rev 4 R4-D42).
    fn driver_facts(&self) -> driver::DriverFacts {
        // The console rule (§4.7, [`coexist`]): outside the console session every devnode's lane is
        // the console user's CrossFX's, and entries 3 and 4 read `other_session`. In the console
        // session none is held: the hand-over mutex never makes it yield.
        let console = self.console;
        let mut apo = self.apo_facts;
        apo.outside_console = !console;
        let mut facts = driver::facts(&self.endpoints, &self.scan, |_| !console, apo);
        // What is effective outside the console session decides nothing (A9, `audio_mode::a9`).
        facts.mode.outside_console = !console;
        facts
    }

    /// Read the read-only APO facts (rev 4 R4-D42) from the Windows backend.
    fn read_apo_probe(&mut self) -> apo::ApoProbe {
        self.system
            .apo_facts(&self.endpoints, &self.scan, self.console)
    }

    /// What is broken in the registration `probe` read, if anything: whether it is what every output
    /// shares — the COM class, the `AudioEngine` entry or the DLL is not as it should be (`com_ok`
    /// false, not merely "no runnable target"), or Smart App Control enforces — or only the context
    /// keys of some, and the outputs path U would take the effect off. Outputs with their
    /// enhancements off or an effect pack are not broken, and nor is a pending restart (D32).
    fn broken_registration(probe: &apo::ApoProbe) -> Option<(bool, Vec<String>)> {
        let everywhere = !probe.com_ok || probe.facts.smart_app_control;
        let ids = if everywhere {
            &probe.listed
        } else {
            &probe.missing_context
        };
        (!probe.facts.restart_pending && !ids.is_empty()).then(|| (everywhere, ids.clone()))
    }

    /// The output the user hears: the main default, or the device the output lane plays to while
    /// that default is the lane's own virtual one.
    fn heard_output(&self) -> Option<&str> {
        let defaults = self.defaults.get(DeviceDirection::Output);
        defaults
            .main_role()
            .and_then(|role| defaults.get(role))
            .filter(|id| !self.is_virtual(id))
            .or(self.lanes.output.target.as_deref())
    }

    /// Whether Windows did not load the effect where it is needed: on the output the user hears, or
    /// on every one it was set up on.
    fn apo_load_failed(&self) -> bool {
        !self.apo_load_failed.is_empty()
            && (self.apo_registered.is_empty()
                || self
                    .heard_output()
                    .is_some_and(|id| self.apo_load_failed.contains(id)))
    }

    /// Whether APO mode would run, were the output `id` the one the user hears: the effect is set up
    /// there and not on the default device, and there is no lane to follow the pick of `id`.
    fn apo_waits_for(&self, id: &str) -> bool {
        self.mode
            .as_ref()
            .is_some_and(|mode| mode.effective.is_none())
            && self.apo_broken.is_none()
            && self.apo_registered.iter().any(|set_up| set_up == id)
            && matches!(
                self.apo_facts.reason(),
                Some(audio_mode::Reason::ApoNotLoaded | audio_mode::Reason::ApoNotSetUp)
            )
    }

    /// Whether APO mode would end, were the output `id` the user's pick and the one they hear: the
    /// mode runs on another, and the effect failed on `id`, has gone from it, or was never set up
    /// there and has failed on some output or gone from one ([`Self::apply_apo_probe`]).
    fn apo_ends_on(&self, id: &str) -> bool {
        self.apo_effective()
            && !(self.apo_load_failed.is_empty() && self.apo_dropped.is_empty())
            && self.is_without_the_effect(id)
    }

    /// Whether the effect is set up on the output `id`, and has not failed there.
    fn is_set_up(&self, id: &str) -> bool {
        self.apo_registered.iter().any(|set_up| set_up == id)
    }

    /// Whether `id` is a real output, there to play to, that the effect does not work on.
    fn is_without_the_effect(&self, id: &str) -> bool {
        !self.is_set_up(id) && !self.is_cable(id) && self.is_listed(DeviceDirection::Output, id)
    }

    /// Whether a fault of the registration read in `probe`, which may be a moment's, is left without
    /// a word: APO mode goes on as before while the effect is heard to work or nothing plays that
    /// would go past it. Otherwise the mode is left at once, and comes back with the registration.
    /// `first`: the readings before found no fault, so there is nothing to come back from.
    fn outlasts_the_fault(&mut self, probe: &mut apo::ApoProbe, first: bool) -> bool {
        if !(first || self.apo_effective()) {
            return false;
        }
        let missing = &probe.missing_context;
        let before = self.apo_registered.iter();
        probe
            .registered
            .extend(before.filter(|id| missing.contains(id)).cloned());
        probe.registered.sort();
        let is_in = |ids: &[String], id: &str| ids.iter().any(|other| other == id);
        let lost = self
            .heard_output()
            .is_some_and(|id| is_in(missing, id) && !is_in(&probe.registered, id));
        if probe.registered.is_empty() || lost {
            return false;
        }
        let engaged = self.apo_session.engaged;
        match self.apo_session.active_endpoint.clone() {
            Some(target) if engaged && !self.apo_heartbeat_fresh => {
                if !self.system.sessions(&target).iter().any(|&(_, on)| on) {
                    return true;
                }
                // Read after the sessions: the effect says that it runs before its stream plays,
                // and the reading kept may be from before both.
                let heartbeat = self.system.read_apo_heartbeat(&target);
                let now = self.system.now_filetime();
                heartbeat.is_some_and(|heartbeat| apo::heartbeat_fresh(&heartbeat, now))
            }
            _ => true,
        }
    }

    /// Record a failed CAPX blob write and return whether this error string is new (so the caller
    /// logs it once, not on every retry beat). A successful write or a reset clears the record.
    fn note_apo_write_error(&mut self, error: &str) -> bool {
        if self.apo_session.last_write_error.as_deref() == Some(error) {
            return false;
        }
        self.apo_session.last_write_error = Some(error.to_owned());
        #[cfg(test)]
        {
            self.apo_write_warn_count += 1;
        }
        true
    }

    /// Apply one probe to the cached facts, overlaying the build constants, the console rule and
    /// the engine's own word on the load: `outlasted` is [`Self::outlasts_the_fault`]'s. Whether any
    /// input of the resolver changed.
    fn apply_apo_probe(&mut self, mut probe: apo::ApoProbe, outlasted: bool) -> bool {
        let fault = Self::broken_registration(&probe).filter(|_| !outlasted);
        // Where Windows did not load it, the effect may be set up still and is of no use.
        probe
            .registered
            .retain(|id| !self.apo_load_failed.contains(id));
        let lists_changed =
            probe.registered != self.apo_registered || probe.listed != self.apo_listed;
        self.apo_registered = probe.registered;
        self.apo_listed = probe.listed;

        let heard = |ids: &[String]| {
            self.heard_output()
                .is_some_and(|heard| ids.iter().any(|id| id == heard))
        };
        let mut facts = probe.facts;
        facts.shipped = crossfx_core::apo::APO_SHIPPED;
        facts.default_on = crossfx_core::apo::APO_DEFAULT_ON;
        facts.outside_console = !self.console;
        // An effect that has gone from the output the user hears is not made up for by another
        // output's: the sound would go past it, and nothing would say so.
        facts.registered = (facts.registered || outlasted)
            && !self.apo_registered.is_empty()
            && !heard(&probe.dropped);
        // Once the effect has failed on an output or gone from one, an output it was never set up
        // on is a lane's too: APO mode would leave its sound unprocessed, and nothing would say so.
        // Unless the user's pick has the effect: the mode takes the sound there.
        if !(self.apo_load_failed.is_empty() && probe.dropped.is_empty())
            && self
                .heard_output()
                .is_some_and(|heard| self.is_without_the_effect(heard))
            && !self.is_set_up(&self.memory.get(DeviceDirection::Output).user_selected)
        {
            facts.registered = false;
        }
        // A fault in the keys of an output that is not heard says nothing of the one that is.
        facts.load_failed = self.apo_load_failed()
            || fault.is_some_and(|(everywhere, ids)| {
                everywhere || self.apo_registered.is_empty() || heard(&ids)
            });
        let changed = lists_changed || facts != self.apo_facts;
        self.apo_facts = facts;
        self.apo_dropped = probe.dropped;
        let listed = &self.apo_listed;
        self.apo_load_evidence
            .retain(|(id, _)| listed.iter().any(|listed| listed == id));
        if !self.apo_load_evidence.is_empty()
            && let Some(service) = self.system.audio_service_pid()
            && self
                .apo_load_evidence
                .iter()
                .any(|(_, then)| then.is_some_and(|then| then != service))
        {
            // The restarted service builds every graph anew, with whatever is registered now.
            self.forget_apo_load_evidence();
        }
        changed
    }

    /// Forget where the effect was seen loaded, and the heartbeats written so far with it.
    fn forget_apo_load_evidence(&mut self) {
        self.apo_load_evidence.clear();
        self.apo_load_evidence_from = self.system.now_filetime();
        self.apo_playing_without_hb_since = None;
        self.apo_load_probed_at = None;
    }

    /// Remove our CLSID from `ids` (path U, SEC-1), logging each failure and the summary.
    /// Returns whether every removal succeeded.
    fn run_path_u(&mut self, ids: &[String], why: &str) -> bool {
        let mut removed_all = true;
        for id in ids {
            if !self.system.remove_our_clsid_from_endpoint(id) {
                removed_all = false;
                log::warn!(
                    "APO path U: could not remove {} from {id} ({why})",
                    crossfx_core::apo::CLSID_RENDER_APO
                );
            }
        }
        if removed_all {
            log::info!(
                "APO path U: removed the CLSID from all {} endpoint(s) ({why})",
                ids.len()
            );
        } else {
            log::warn!("APO path U: removed the CLSID from some endpoints only ({why})");
        }
        removed_all
    }

    /// Re-read the read-only APO facts (rev 4 R4-D42) and overlay the engine's dynamic verdicts:
    /// the load and the console rule. A registration that stays broken for
    /// [`apo::BROKEN_CONFIRM`] has path U run on it, without waiting for playback: one removal
    /// attempt per fault or `RefreshApo`, failed removal included (SEC-1), and only from the
    /// console session. Until then a fault may be a moment's ([`Self::outlasts_the_fault`]).
    /// Whether any input of the resolver changed.
    fn reprobe_apo_facts(&mut self, now: Instant) -> bool {
        let mut probe = self.read_apo_probe();
        let before = self.apo_broken.take();
        let com_was_ok = std::mem::replace(&mut self.apo_com_ok, probe.com_ok);
        let mut outlasted = false;
        if let Some((everywhere, mut ids)) = Self::broken_registration(&probe) {
            let (fault, another) =
                apo::BrokenRegistration::read(before.as_ref(), everywhere, ids.clone(), now);
            self.apo_broken_removal_attempted &= !another;
            let confirmed = fault.confirmed();
            self.apo_broken = Some(fault);
            if confirmed && !self.apo_broken_removal_attempted && self.console {
                self.apo_broken_removal_attempted = true;
                let active = self.apo_session.active_endpoint.clone();
                let active = active.filter(|id| everywhere && !ids.contains(id));
                ids.extend(active);
                self.apo_load_failed.extend(ids.iter().cloned());
                log::warn!(
                    "APO path U: the registration has read broken for {:?}: marking the APO not \
                     loaded and removing {CLSID} from {} endpoint(s)",
                    apo::BROKEN_CONFIRM,
                    ids.len(),
                    CLSID = crossfx_core::apo::CLSID_RENDER_APO
                );
                self.run_path_u(&ids, "broken registration");
                probe = self.read_apo_probe();
            } else if !confirmed {
                outlasted = self.outlasts_the_fault(&mut probe, before.is_none() && com_was_ok);
            }
        } else if !probe.facts.smart_app_control && probe.facts.registered {
            // The registration works: a later break is a new episode with its own attempt.
            self.apo_broken_removal_attempted = false;
        }
        self.apply_apo_probe(probe, outlasted)
    }

    /// `RefreshApo` (rev 4 R4-D42): clear the load verdict, read the APO facts again and resolve.
    fn refresh_apo(&mut self, now: Instant) {
        self.last_now = now;
        self.apo_suspended = false;
        self.apo_load_failed.clear();
        // What was just put in place has its own time to be read.
        self.apo_broken = None;
        self.apo_com_ok = true;
        self.apo_broken_removal_attempted = false;
        self.apo_playing_without_hb_since = None;
        self.apo_watchdog_playing_at = None;
        self.apo_watchdog_playing = false;
        self.apo_load_probed_at = None;
        self.forget_apo_load_evidence();
        self.devices_dirty = true;
        self.reprobe_apo_facts(now);
        self.apo_next_probe = now + apo::APO_PROBE_PERIOD;
        if self.mode.is_some() {
            self.resolve_mode();
        }
        self.refresh_capture_apo(now);
        self.publish_apo_status(now, true);
    }

    /// Resolve the sound mode on the facts as they are now, tell the GUI when the resolution
    /// changed, and when the **effective** entry changed have the output lane's rules move it: lane
    /// to lane through `endpoints::plan`'s allowed kinds, the virtual device it leaves handed back
    /// first (`Self::apply_rules`). The microphone lane is moved only when the output lane takes
    /// its cable, which the output lane's rules see to. Never on a timer: after every read of the
    /// endpoints, and on a new choice.
    fn resolve_mode(&mut self) {
        let facts = self.driver_facts();
        if facts.ours != self.crossfx_ours {
            // What entry 4's lane must never stand on changed (a devnode of CrossFX's arrived,
            // went, or its endpoint got a new id).
            self.crossfx_ours = facts.ours;
            self.list_dirty = true;
            let output = &mut self.lanes.output;
            output.needs_rules |= output.enabled;
        }
        if facts.owned != self.crossfx_owned {
            // Entry 3's endpoints changed — its devnode arrived, went, or got a new endpoint id:
            // what the output lane may stand on changed with them.
            log::info!(
                "the FxSound driver CrossFX installed: {}",
                if facts.owned.is_empty() {
                    "no endpoint".to_owned()
                } else {
                    facts.owned.join(", ")
                }
            );
            self.crossfx_owned = facts.owned;
            self.list_dirty = true;
            let output = &mut self.lanes.output;
            output.needs_rules |= output.enabled;
        }
        let resolution = audio_mode::resolve(&self.audio_mode, &facts.mode);
        if self.mode.as_ref() == Some(&resolution) {
            return;
        }
        let before = self.mode.as_ref().and_then(|mode| mode.effective);
        let after = resolution.effective;
        if before != after {
            match (resolution.effective, resolution.unavailable) {
                (Some(entry), None) => log::info!("sound mode: {entry} ({})", self.audio_mode),
                (None, None) => log::info!("sound mode: none: no FxSound driver and no cable"),
                (effective, Some(unavailable)) => log::info!(
                    "sound mode: {} is unavailable ({}), so {}",
                    unavailable.entry,
                    unavailable.reason,
                    effective.map_or("none", audio_mode::Entry::key)
                ),
            }
            // What the output lane stands on, and so what is CrossFX's and what a device.
            self.list_dirty = true;
            let output = &mut self.lanes.output;
            output.needs_rules |= output.enabled;
            if before == Some(audio_mode::Entry::Apo) && after != Some(audio_mode::Entry::Apo) {
                // Leaving APO for a lane waits until the output effect acknowledges the disengaged
                // blob (TECH-11), so the virtual output lane does not start beside a still-
                // processing effect. The microphone's capture path is independent (1.2.1): its
                // path resolution below decides whether it stays on the capture APO or moves to
                // the cable; leaving the output APO never disengages the capture effect by itself.
                self.leave_the_lane_where_the_effect_ran();
                self.leave_apo(after.is_some(), self.last_now);
            }
            if after == Some(audio_mode::Entry::Apo) {
                // The original FxSound's check is always armed in APO mode (R4-D40).
                self.next_original_check = self.next_original_check.min(self.last_now);
                // Entering APO: any handover wait from an earlier departure is moot.
                self.apo_disengage_pending = None;
            }
        }
        self.notify(AudioToUi::AudioMode(resolution.clone()));
        self.mode = Some(resolution);
        if before != after {
            self.publish_apo_status(self.last_now, true);
            // The output mode decides the cable the input lane may take and whether `auto`
            // chooses the capture APO: resolve the input path now, and let the input lane's
            // rules run after the output's (settle applies them).
            self.resolve_capture_path(self.last_now);
            let input = &mut self.lanes.input;
            input.needs_rules |= input.enabled;
        }
    }

    // ---- the APO mode (rev 4 R4-D37..R4-D42) -------------------------------------------------

    fn apo_effective(&self) -> bool {
        self.mode.as_ref().and_then(|mode| mode.effective) == Some(audio_mode::Entry::Apo)
    }

    /// Whether the output path counts as APO for the `auto` input rule (1.2.1, decisions 2.2):
    /// effective APO, or the explicit APO choice while it is being set up or waits for a restart.
    /// A chosen APO that fell back to a lane because the user removed it or because it is
    /// unavailable for another reason (not loaded, enhancements off, no eligible device, ...)
    /// is not an APO output.
    fn output_apo_for_capture(&self) -> bool {
        if self.apo_effective() {
            return true;
        }
        let Some(resolution) = self.mode.as_ref() else {
            return false;
        };
        if resolution.chosen.chosen() != AudioMode::Apo {
            return false;
        }
        match resolution.facts.apo.reason() {
            Some(audio_mode::Reason::RestartPending) => true,
            Some(audio_mode::Reason::ApoNotSetUp) => !resolution.facts.apo.removed_by_user,
            _ => false,
        }
    }

    /// Whether the control loop should wake on the 33 ms APO beat: the APO is effective or still
    /// engaged, the output lane is on and wants the default, awake, in the console session and
    /// not standing aside for the original FxSound.
    pub(crate) fn apo_wants_fast_sync(&self) -> bool {
        ((self.apo_effective() || self.apo_session.engaged)
            && self.lanes.output.enabled
            && self.lanes.output.want_default
            && self.asleep_since.is_none()
            && self.original.is_none()
            && self.console)
            || self.capture_wants_fast_sync()
    }

    /// [`UiToAudio::DisengageApo`]: leave the APO for the remove helper and stay disengaged until
    /// [`Engine::refresh_apo`] re-reads the facts after the helper finished.
    fn suspend_apo(&mut self, now: Instant) {
        self.last_now = now;
        self.apo_suspended = true;
        self.disengage_apo(now, "the APO is being removed");
        self.suspend_capture_apo(now);
        self.publish_apo_status(now, true);
    }

    /// [`UiToAudio::DisengageApoOutput`]: leave only the render effect for its removal, the
    /// capture effect stays engaged and is not disengaged or suspended.
    fn suspend_apo_output(&mut self, now: Instant) {
        self.last_now = now;
        self.apo_suspended = true;
        self.disengage_apo(now, "the render APO is being removed");
        self.publish_apo_status(now, true);
    }

    fn should_engage_apo(&self) -> bool {
        !self.apo_suspended
            && self.apo_effective()
            && self.lanes.output.enabled
            && self.lanes.output.want_default
            && self.asleep_since.is_none()
            && self.console
            && self.original.is_none()
    }

    /// Every endpoint a disengaged blob goes to: the active one, the registered and listed ones
    /// and `also` when given; sorted and deduplicated.
    fn apo_disengage_endpoints(&self, also: Option<&str>) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        if let Some(active) = self.apo_session.active_endpoint.as_ref() {
            ids.push(active.clone());
        }
        if let Some(extra) = also {
            ids.push(extra.to_owned());
        }
        ids.extend(self.apo_registered.iter().cloned());
        ids.extend(self.apo_listed.iter().cloned());
        ids.sort();
        ids.dedup();
        ids
    }

    /// The endpoint APO mode targets (TECH-9): the Windows default render endpoint for the main
    /// role when it is a registered eligible endpoint; else the user's picked output when it is
    /// one (setting Windows Console and Multimedia defaults to it); else the first registered
    /// eligible endpoint; `None` when none is registered. One target at a time (1.2.0 scope).
    fn apo_pick_target(&mut self) -> Option<String> {
        let registered = self.apo_registered.clone();
        if registered.is_empty() {
            return None;
        }
        let defaults = self.defaults.get(DeviceDirection::Output).clone();
        if let Some(main) = defaults.main_role().and_then(|role| defaults.get(role))
            && registered.iter().any(|id| id == main)
        {
            return Some(main.to_owned());
        }
        let user = self
            .memory
            .get(DeviceDirection::Output)
            .user_selected
            .clone();
        if !user.is_empty() && registered.iter().any(|id| id == &user) {
            // A default whose new endpoint is not listed yet may be the user's next pick: left
            // where it went until that is decided ([`Self::decide_default`]).
            let undecided = !self.pending.get(DeviceDirection::Output).is_empty();
            // The original FxSound claims the default for its own device while it runs: written
            // back here on every beat, the two would fight over it.
            if self.asleep_since.is_none() && !undecided && self.original.is_none() {
                for role in [Role::Console, Role::Multimedia] {
                    let current = self.defaults.get(DeviceDirection::Output).get(role);
                    if current != Some(user.as_str()) {
                        self.write_default(DeviceDirection::Output, &user, role);
                    }
                }
            }
            return Some(user);
        }
        registered.first().cloned()
    }

    /// The output lane's rules in APO mode: no virtual lane and no error. The lane stops and
    /// hands its default back; its target is the real endpoint the effect runs on, so the far
    /// end's rules (the input lane's echo canceller) see the device the user hears (TECH-10).
    ///
    /// The default goes to the output the lane was heard on, which the mode was judged by
    /// ([`Self::heard_output`]): on another, such as a pick from before on which the effect failed,
    /// the mode would end again at once, and begin again with the lane. Where the output heard has
    /// no effect and the pick has, [`Self::apo_pick_target`] moves the default on.
    fn apply_apo_output_rules(&mut self, now: Instant) {
        self.last_now = now;
        self.lanes.output.give_back_to = self.heard_output().map(str::to_owned);
        self.stop_lane(DeviceDirection::Output, Stop::HandBack);
        self.lanes.output.give_back_to = None;
        let asleep = self.asleep_since.is_some();
        {
            let lane = &mut self.lanes.output;
            lane.held = false;
            lane.dormant = false;
            lane.waiting = false;
            lane.exclusive = None;
            lane.wake = None;
            lane.wake_mute_until = None;
            if !asleep {
                // The wait after a wake ends here, with no stream to hear again: the lane that
                // follows APO mode must not start silent.
                lane.system_mute = false;
            }
            lane.missing.clear();
            lane.last_error = None;
            lane.attempts = 0;
            if lane.virtual_device.take().is_some() {
                self.list_dirty = true;
            }
        }
        let target = self.apo_pick_target();
        self.lanes.output.target = target.clone();
        if let Some(target) = target {
            self.far.last_output = Some(target);
        }
        self.publish_attachment(DeviceDirection::Output);
    }

    /// APO mode ends: to the lane's rules, the output the effect ran on, or the one the user has
    /// moved the sound to since, is the device the lane is on, and whatever was plugged in meanwhile
    /// has had its chance. Not where Windows has moved the sound, the effect's output having gone:
    /// that is no choice of the user's, and the rules decide.
    fn leave_the_lane_where_the_effect_ran(&mut self) {
        let direction = DeviceDirection::Output;
        let Some(heard) = self.heard_output().map(str::to_owned) else {
            return;
        };
        let memory = self.memory.get_mut(direction);
        let gone = self
            .lanes
            .output
            .target
            .as_ref()
            .is_none_or(|target| !self.endpoints.iter().any(|endpoint| endpoint.id == *target));
        if gone && memory.user_selected != heard {
            return;
        }
        memory.most_recent_playback = heard;
        self.lanes.output.previous_names.clear();
        let preference = self.preference.get_mut(direction);
        preference.start_over = false;
        let here = |id: &str| self.endpoints.iter().any(|endpoint| endpoint.id == id);
        preference.away.retain(|away| !here(&away.name));
    }

    /// Read the output lane's DSP snapshot without running it, draining its queued events into
    /// the APO session's counters (the output lane has no stream in APO mode). Main loop only.
    fn drain_apo_output_events(&mut self) -> DspParams {
        let session = &mut self.apo_session;
        let snapshot = self
            .lanes
            .output
            .dsp
            .as_mut()
            .and_then(|dsp| dsp.read_output_snapshot(&mut |event| session.note_event(event)));
        match snapshot {
            Some(mut params) => {
                params.sanitise();
                params
            }
            None => {
                let mut params = self.apo_session.last_params;
                params.sanitise();
                params
            }
        }
    }

    fn write_silent_apo_meters(&mut self) {
        self.write_apo_lane_meters(None);
    }

    fn reset_apo_runtime_status(&mut self) {
        self.apo_last_heartbeat = None;
        self.apo_heartbeat_fresh = false;
        self.apo_heartbeat_processing = false;
        self.apo_last_heartbeat_read = None;
        self.apo_last_meter_read = None;
        self.apo_last_meters = None;
        self.apo_meters_active = false;
        self.apo_playing_without_hb_since = None;
        self.apo_watchdog_playing_at = None;
        self.apo_watchdog_playing = false;
        self.apo_load_probed_at = None;
        self.apo_retry_at = None;
        self.apo_session.last_write_error = None;
        self.write_silent_apo_meters();
    }

    /// Write a disengaged blob to `endpoints` with the next generation, stamping the session as
    /// disengaged. A failed write is tried again ([`Self::retry_apo_disengage`]). Returns the
    /// generation written.
    fn write_disengage(&mut self, endpoints: &[String], params: &DspParams, now: Instant) -> u32 {
        let now_ft = self.system.now_filetime();
        let blob = self.apo_session.next_blob(false, *params, now_ft);
        let bytes = crossfx_core::apo::encode_apo_blob(&blob);
        let mut failed = Vec::new();
        for id in endpoints {
            if let Err(error) = self.system.write_apo_blob(id, &bytes) {
                log::warn!("APO mode: could not write the disengaged blob to {id}: {error}");
                failed.push(id.clone());
            }
        }
        let lease = Duration::from_millis(u64::from(crossfx_core::apo::APO_LEASE_MS));
        let engaged_until = self
            .apo_session
            .last_push
            .filter(|_| self.apo_session.engaged)
            .map(|at| at + lease);
        self.apo_disengage_retry =
            engaged_until
                .filter(|_| !failed.is_empty())
                .map(|until| ApoDisengageRetry {
                    endpoints: failed,
                    next: now + Duration::from_millis(200),
                    until,
                });
        let generation = blob.generation;
        self.apo_session.record_write(None, blob, now);
        self.reset_apo_runtime_status();
        self.apo_last_change_generation = generation;
        generation
    }

    /// Write the disengaged blob again where it could not be written, every 200 ms while the
    /// session stays disengaged and the engaged lease before it runs.
    fn retry_apo_disengage(&mut self, now: Instant) {
        let Some(mut retry) = self.apo_disengage_retry.take() else {
            return;
        };
        let Some(blob) = self.apo_session.last_blob.filter(|blob| !blob.engaged) else {
            return;
        };
        if now >= retry.until {
            return;
        }
        if now >= retry.next {
            retry.next = now + Duration::from_millis(200);
            let bytes = crossfx_core::apo::encode_apo_blob(&blob);
            let mut written = Vec::new();
            retry
                .endpoints
                .retain(|id| match self.system.write_apo_blob(id, &bytes) {
                    Ok(()) => {
                        written.push(id.clone());
                        false
                    }
                    Err(error) => {
                        log::debug!(
                            "APO mode: writing the disengaged blob to {id} again failed: {error}"
                        );
                        true
                    }
                });
            if let Some(pending) = self.apo_disengage_pending.as_mut()
                && pending
                    .unwritten
                    .as_ref()
                    .is_some_and(|id| written.contains(id))
            {
                // The effect has it now: the ordinary wait for its acknowledgement.
                pending.unwritten = None;
                pending.until = pending.until.min(now + apo::APO_DISENGAGE_WAIT);
            }
        }
        if !retry.endpoints.is_empty() {
            self.apo_disengage_retry = Some(retry);
        }
    }

    /// Disengage the APO at once (power off, detach, sleep, shutdown, the original FxSound,
    /// leaving APO): one disengaged blob to the active, registered and listed endpoints.
    fn disengage_apo(&mut self, now: Instant, why: &str) -> Option<u32> {
        self.last_now = now;
        if !self.apo_session.engaged && self.apo_session.active_endpoint.is_none() {
            return None;
        }
        let params = self.drain_apo_output_events();
        let endpoints = self.apo_disengage_endpoints(None);
        let generation = self.write_disengage(&endpoints, &params, now);
        log::info!(
            "APO mode: disengaged on {} endpoint(s) ({why})",
            endpoints.len()
        );
        self.publish_apo_status(now, true);
        Some(generation)
    }

    /// Leaving APO for a lane mode (TECH-11): write the disengaged blob and, if a lane will
    /// start, wait for the effect's acknowledgement (or at most the bounded wait) before the
    /// output lane's stream starts.
    fn leave_apo(&mut self, wait_for_lane: bool, now: Instant) {
        self.last_now = now;
        let was_engaged = self.apo_session.engaged || self.apo_session.active_endpoint.is_some();
        let active = self.apo_session.active_endpoint.clone();
        let endpoints = self.apo_disengage_endpoints(None);
        let generation = if was_engaged {
            let params = self.drain_apo_output_events();
            let generation = self.write_disengage(&endpoints, &params, now);
            log::info!(
                "APO mode: disengaged on {} endpoint(s) (leaving APO)",
                endpoints.len()
            );
            self.reset_apo_runtime_status();
            Some(generation)
        } else {
            self.reset_apo_runtime_status();
            None
        };
        if wait_for_lane && let Some(generation) = generation {
            // Only where the effect ran, and only while that device is there: one that went plays
            // nothing, and the write to it fails for good.
            let retry = self.apo_disengage_retry.as_ref();
            let unwritten = active.filter(|active| {
                retry.is_some_and(|retry| retry.endpoints.contains(active))
                    && self.endpoints.iter().any(|endpoint| endpoint.id == *active)
            });
            let bounded = now + apo::APO_DISENGAGE_WAIT;
            let until = retry
                .filter(|_| unwritten.is_some())
                .map_or(bounded, |retry| bounded.max(retry.until));
            self.apo_disengage_pending = Some(ApoDisengage {
                until,
                generation,
                endpoints,
                unwritten,
            });
            self.lanes.output.needs_rules = self.lanes.output.enabled;
        }
        self.publish_apo_status(now, true);
    }

    /// Check the disengage acknowledgement while leaving APO for a lane (TECH-11): a fresh
    /// heartbeat with `applied_generation >= generation` and a state other than Processing ends
    /// the wait; so does its end ([`ApoDisengage`]), with a warning. While the blob is not written
    /// where the effect ran, another endpoint's answer says nothing of the effect that still
    /// processes there. Once done the output lane's rules run again.
    fn check_apo_disengage_ack(&mut self, now: Instant) {
        let Some(pending) = self.apo_disengage_pending.clone() else {
            return;
        };
        let now_ft = self.system.now_filetime();
        let mut acknowledged = false;
        for id in pending
            .endpoints
            .iter()
            .filter(|_| pending.unwritten.is_none())
        {
            if let Some(hb) = self.system.read_apo_heartbeat(id)
                && apo::heartbeat_acknowledges_disengage(&hb, now_ft, pending.generation)
            {
                acknowledged = true;
                break;
            }
        }
        let timed_out = now >= pending.until;
        if acknowledged || timed_out {
            if timed_out && !acknowledged {
                log::warn!(
                    "APO mode: the effect did not acknowledge the disengage in time; starting the \
                     output lane anyway"
                );
            }
            self.apo_disengage_pending = None;
            let output = &mut self.lanes.output;
            output.needs_rules = output.enabled;
        }
    }

    /// The current APO status snapshot.
    fn apo_status_snapshot(&self) -> ApoStatusSnapshot {
        ApoStatusSnapshot {
            heartbeat: self.apo_last_heartbeat,
            fresh: self.apo_heartbeat_fresh,
            processing: self.apo_heartbeat_processing,
            engaged: self.apo_session.engaged,
            target: self.apo_session.active_endpoint.clone().or_else(|| {
                if self.apo_effective() {
                    self.lanes.output.target.clone()
                } else {
                    None
                }
            }),
            load_failed: self.apo_facts.load_failed,
            applied_change_generation: self.apo_applied_change_generation,
        }
    }

    /// Whether two heartbeats agree on every field that makes a snapshot change meaningful
    /// (identity, mode, applied major/minor, state, format, budget liveness), ignoring the moving
    /// frames, renewal timestamp and generation, and the exact lease budget.
    fn heartbeat_meaningful_eq(a: Option<&ApoHeartbeat>, b: Option<&ApoHeartbeat>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.pid == b.pid
                    && a.lock_serial == b.lock_serial
                    && a.mode == b.mode
                    && a.applied_major == b.applied_major
                    && a.applied_minor == b.applied_minor
                    && a.known_minor == b.known_minor
                    && a.state == b.state
                    && a.sample_rate == b.sample_rate
                    && a.channels == b.channels
                    && a.channel_mask == b.channel_mask
                    && (a.budget_left_frames != 0) == (b.budget_left_frames != 0)
            }
            _ => false,
        }
    }

    /// Whether two snapshots agree on every field whose change must be sent at once (state,
    /// engagement, target, load verdict, non-renewal applied change, heartbeat identity/state/
    /// format/budget liveness), ignoring frames-only and `written_at` (fresh or stale)/renewal
    /// moves: those are coalesced by the 1 s gate, which still updates the snapshot when due.
    fn apo_status_meaningful_eq(a: &ApoStatusSnapshot, b: &ApoStatusSnapshot) -> bool {
        a.fresh == b.fresh
            && a.processing == b.processing
            && a.engaged == b.engaged
            && a.target == b.target
            && a.load_failed == b.load_failed
            && a.applied_change_generation == b.applied_change_generation
            && Self::heartbeat_meaningful_eq(a.heartbeat.as_ref(), b.heartbeat.as_ref())
    }

    /// Tell the GUI the APO status when it changed (rev 4 R4-D42: on changes, at most once a
    /// second, frames-only changes coalesced). A meaningful snapshot change (state, engagement,
    /// target, load verdict, non-renewal applied generation, heartbeat identity/state/format or
    /// budget class) is sent at once; a frames/`written_at`/renewal change is coalesced to one
    /// emission a second; `force` bypasses the time gate (still only when the snapshot changed).
    fn publish_apo_status(&mut self, now: Instant, force: bool) {
        let snapshot = self.apo_status_snapshot();
        let Some(told) = self.apo_status_told.as_ref() else {
            self.apo_status_at = Some(now);
            self.apo_status_told = Some(snapshot.clone());
            self.notify(AudioToUi::ApoStatus(snapshot));
            return;
        };
        if *told == snapshot {
            return;
        }
        let meaningful = !Self::apo_status_meaningful_eq(told, &snapshot);
        let due = force
            || meaningful
            || self
                .apo_status_at
                .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(1));
        if due {
            self.apo_status_at = Some(now);
            self.apo_status_told = Some(snapshot.clone());
            self.notify(AudioToUi::ApoStatus(snapshot));
        }
    }

    /// Poll the heartbeat on the engaged target (throttled to [`apo::APO_HEARTBEAT_POLL`]).
    fn poll_apo_heartbeat(&mut self, target: &str, now: Instant) {
        let due = self
            .apo_last_heartbeat_read
            .is_none_or(|at| now.saturating_duration_since(at) >= apo::APO_HEARTBEAT_POLL);
        if due {
            self.apo_last_heartbeat = self.system.read_apo_heartbeat(target);
            self.apo_last_heartbeat_read = Some(now);
            self.note_apo_heartbeat(target, self.apo_last_heartbeat);
        }
        let now_ft = self.system.now_filetime();
        let heartbeat = self.apo_last_heartbeat;
        if let Some(hb) = heartbeat.as_ref()
            && self.apo_last_change_generation != 0
            && hb.applied_generation >= self.apo_last_change_generation
        {
            self.apo_applied_change_generation = self.apo_last_change_generation;
        }
        self.apo_heartbeat_fresh = heartbeat
            .as_ref()
            .is_some_and(|hb| apo::heartbeat_fresh(hb, now_ft));
        self.apo_heartbeat_processing = heartbeat
            .as_ref()
            .is_some_and(|hb| apo::heartbeat_processing(hb, now_ft));
        if self.apo_heartbeat_fresh
            && heartbeat.is_some_and(|hb| hb.written_at >= self.apo_load_evidence_from)
            && !self.apo_loaded_on(target)
        {
            let service = self.system.audio_service_pid();
            self.apo_load_evidence.push((target.to_owned(), service));
        }
        if self.apo_heartbeat_processing {
            self.apo_playing_without_hb_since = None;
            if self.apo_load_failed.remove(target) {
                self.apo_broken_removal_attempted = false;
                if self.reprobe_apo_facts(now) && self.mode.is_some() {
                    self.resolve_mode();
                }
            }
        }
    }

    /// Zero the synthetic meters once (inactive) when the APO stops processing or its meters go
    /// stale.
    fn silence_apo_meters(&mut self) {
        if self.apo_meters_active {
            self.apo_meters_active = false;
            self.write_silent_apo_meters();
        }
    }

    /// Poll the post-DSP meters on the engaged target and feed the GUI's output meters buffer.
    /// Only fresh meters (`written_at != 0`, not in the future, at most 5 s old) of a fresh
    /// Processing heartbeat are shown; stale, missing or non-processing meters zero the synthetic
    /// meters once so the visualizer falls silent.
    fn poll_apo_meters(&mut self, target: &str, now: Instant) {
        if !self.apo_heartbeat_processing {
            self.silence_apo_meters();
            return;
        }
        let due = self
            .apo_last_meter_read
            .is_none_or(|at| now.saturating_duration_since(at) >= apo::APO_METER_POLL);
        if !due {
            return;
        }
        self.apo_last_meter_read = Some(now);
        let Some(meters) = self.system.read_apo_meters(target) else {
            self.silence_apo_meters();
            return;
        };
        let now_ft = self.system.now_filetime();
        let fresh = meters.written_at != 0
            && now_ft >= meters.written_at
            && now_ft - meters.written_at <= apo::APO_HEARTBEAT_FRESH_TICKS;
        if !fresh {
            self.silence_apo_meters();
            return;
        }
        self.apo_last_meters = Some(meters);
        self.apo_meters_active = true;
        self.write_apo_lane_meters(Some(meters.to_meters()));
    }

    /// Whether the effect was seen loaded on `target` ([`Self::apo_load_evidence`]).
    fn apo_loaded_on(&self, target: &str) -> bool {
        self.apo_load_evidence.iter().any(|(id, _)| id == target)
    }

    /// The load watchdog (rev 4 R4-D39; SEC-1): while the target plays audio, the effect must have
    /// shown itself there within [`apo::APO_LOAD_TIMEOUT`]; otherwise the verdict is negative and
    /// path U removes our CLSID from it.
    ///
    /// A session plays the same whatever its stream's mode, and an exclusive stream goes past every
    /// effect: playback with no heartbeat proves nothing by itself. So the verdict needs an effect
    /// that never showed itself — any fresh heartbeat since its registration, `pass_through` and
    /// `disengaged` included, or a terminal state (`unsupported_format`, `out_of_memory`, the
    /// obsolete `fxsound_endpoint`), proves it loaded — and an endpoint that opens in shared mode
    /// ([`System::probe_render_shared`]): one held exclusively, or that does not open at all, is no
    /// evidence, and is asked again after another timeout. After a probe that opened, the verdict
    /// waits one [`apo::APO_HEARTBEAT_POLL`] more, for a heartbeat of the effect the probe itself
    /// loaded, and for an exclusive stream that ended just before it to stop counting as playing.
    ///
    /// With the effect known to be loaded there is nothing to watch: return before any COM call.
    /// The playing check is throttled to [`apo::APO_HEARTBEAT_POLL`] and uses one session
    /// enumeration.
    fn tend_apo_load_watchdog(&mut self, target: &str, now: Instant) {
        let loaded = self.apo_heartbeat_processing
            || self.apo_loaded_on(target)
            || self
                .apo_last_heartbeat
                .as_ref()
                .is_some_and(apo::heartbeat_terminal);
        if loaded {
            self.apo_playing_without_hb_since = None;
            self.apo_load_probed_at = None;
            return;
        }
        let due = self
            .apo_watchdog_playing_at
            .is_none_or(|at| now.saturating_duration_since(at) >= apo::APO_HEARTBEAT_POLL);
        if due {
            self.apo_watchdog_playing = self
                .system
                .sessions(target)
                .iter()
                .any(|(_, active)| *active);
            self.apo_watchdog_playing_at = Some(now);
        }
        if !self.apo_watchdog_playing {
            self.apo_playing_without_hb_since = None;
            self.apo_load_probed_at = None;
            return;
        }
        let since = *self.apo_playing_without_hb_since.get_or_insert(now);
        if now.saturating_duration_since(since) < apo::APO_LOAD_TIMEOUT {
            return;
        }
        let Some(probed) = self.apo_load_probed_at else {
            let answer = self.system.probe_render_shared(target);
            if answer == capture_apo::SharedCaptureProbe::Shared {
                self.apo_load_probed_at = Some(now);
            } else {
                log::debug!(
                    "APO mode: {target} plays without a heartbeat, but does not open in shared \
                     mode ({answer:?}): no load verdict"
                );
                self.apo_playing_without_hb_since = None;
            }
            return;
        };
        if now.saturating_duration_since(probed) < apo::APO_HEARTBEAT_POLL {
            return;
        }
        self.apo_playing_without_hb_since = None;
        self.apo_load_probed_at = None;
        self.apo_negative_load_verdict(target, now);
    }

    /// Negative load verdict (SEC-1) on `target` alone: remove our CLSID from it (path U), remember
    /// that it failed, read the facts again, resolve the mode (leaving APO and waiting for the
    /// disengage acknowledgement before a lane starts) and tell the GUI.
    fn apo_negative_load_verdict(&mut self, target: &str, now: Instant) {
        self.last_now = now;
        log::warn!(
            "APO mode: no heartbeat of the effect while {target} plays for {:?}: marking the \
             APO not loaded there and removing {CLSID} from it (path U)",
            apo::APO_LOAD_TIMEOUT,
            CLSID = crossfx_core::apo::CLSID_RENDER_APO
        );
        self.apo_load_failed.insert(target.to_owned());
        self.apo_broken_removal_attempted = true;
        // The effect has not failed on the other outputs.
        self.run_path_u(&[target.to_owned()], "playback without a heartbeat");
        self.reprobe_apo_facts(now);
        self.resolve_mode();
        self.publish_apo_status(now, true);
    }

    /// The APO writer, heartbeat/meters poll and watchdog (rev 4 R4-D37/D38/D39/D40; TECH-9/11).
    ///
    /// Pass-through is at the Windows device volume: the engine adds no gain to the effect's
    /// delayed pass-through. The mute bit travels in `params`; the output lane's calibration, soft
    /// stop and test sound with them ([`apo_stages`]).
    fn sync_apo(&mut self, now: Instant) {
        self.last_now = now;
        // Before the early return: a stale engaged blob must not outlive a transient failure, in
        // whatever mode the engine is by now.
        self.retry_apo_disengage(now);
        if !self.apo_effective() && !self.apo_session.engaged {
            self.apo_heartbeat_fresh = false;
            self.apo_heartbeat_processing = false;
            self.tend_apo_stages(None, false, &DspParams::default(), now);
            self.publish_apo_status(now, false);
            return;
        }
        let params = self.drain_apo_output_events();
        let active = self.apo_effective();
        let target = if active && self.lanes.output.enabled {
            let picked = self.apo_pick_target();
            if self.lanes.output.target != picked {
                self.lanes.output.target = picked.clone();
            }
            picked
        } else {
            if active && !self.lanes.output.enabled {
                self.lanes.output.target = None;
            }
            None
        };
        let desired_eligible = self.should_engage_apo();
        // TECH-4: power off disengages rather than sending engaged + power = false.
        let desired = self.tend_apo_stages(target.as_deref(), desired_eligible, &params, now);
        let mut disengaged_now: Vec<String> = Vec::new();

        // Leaving, or switching to another target: disengage the old target and every other
        // registered/listed endpoint first (R4-D40; TECH-9).
        if self.apo_session.engaged
            && (!desired || target.as_deref() != self.apo_session.active_endpoint.as_deref())
        {
            let mut ids = self.apo_disengage_endpoints(None);
            if desired && let Some(new_target) = target.as_deref() {
                ids.retain(|id| id != new_target);
            }
            let params = self.drain_apo_output_events();
            let old = self.apo_session.active_endpoint.clone();
            self.write_disengage(&ids, &params, now);
            disengaged_now.extend(ids);
            log::info!(
                "APO mode: disengaged{}",
                old.map_or_else(String::new, |id| format!(
                    " from {}",
                    self.friendly_name(&id)
                ))
            );
            self.publish_apo_status(now, true);
        }

        if desired && let Some(target) = target {
            let ready = self.apo_retry_at.is_none_or(|at| now >= at);
            if !self.apo_session.engaged && ready {
                let now_ft = self.system.now_filetime();
                // Every other registered/listed endpoint gets a disengaged blob before the target
                // engages (R4-D40), except the ones just disengaged in this same tick.
                let mut others = self.apo_disengage_endpoints(None);
                others.retain(|id| id != &target && !disengaged_now.contains(id));
                if !others.is_empty() {
                    let off = self.apo_session.next_blob(false, params, now_ft);
                    let bytes = crossfx_core::apo::encode_apo_blob(&off);
                    for id in &others {
                        if let Err(error) = self.system.write_apo_blob(id, &bytes) {
                            log::debug!("APO mode: disengaged blob to {id} failed: {error}");
                        }
                    }
                    self.apo_session.generation = off.generation;
                }
                let blob = self.apo_session.next_blob(true, params, now_ft);
                let bytes = crossfx_core::apo::encode_apo_blob(&blob);
                match self.system.write_apo_blob(&target, &bytes) {
                    Ok(()) => {
                        let generation = blob.generation;
                        self.apo_session
                            .record_write(Some(target.clone()), blob, now);
                        self.apo_last_change_generation = generation;
                        self.apo_session.last_write_error = None;
                        self.apo_retry_at = None;
                        self.apo_last_heartbeat = None;
                        self.apo_heartbeat_fresh = false;
                        self.apo_heartbeat_processing = false;
                        self.apo_last_heartbeat_read = None;
                        self.apo_last_meter_read = None;
                        self.apo_last_meters = None;
                        self.apo_meters_active = false;
                        self.apo_playing_without_hb_since = None;
                        self.apo_watchdog_playing_at = None;
                        self.apo_watchdog_playing = false;
                        self.apo_load_probed_at = None;
                        log::info!("APO mode: engaged on {}", self.friendly_name(&target));
                        self.effects.devices_changed(now);
                        self.publish_apo_status(now, true);
                    }
                    Err(error) => {
                        if self.note_apo_write_error(&error) {
                            log::warn!(
                                "APO mode: writing the engaged blob to {target} failed: {error}"
                            );
                        }
                        self.apo_retry_at = Some(now + Duration::from_millis(200));
                    }
                }
            } else if self.apo_session.engaged
                && self.apo_session.active_endpoint.as_deref() == Some(target.as_str())
            {
                self.poll_apo_heartbeat(&target, now);
                self.poll_apo_meters(&target, now);
                self.tend_apo_load_watchdog(&target, now);
                if self.apo_session.engaged
                    && self.apo_session.active_endpoint.as_deref() == Some(target.as_str())
                    && self.apo_retry_at.is_none_or(|at| now >= at)
                    && self.apo_session.write_due(&target, true, &params, now)
                {
                    let now_ft = self.system.now_filetime();
                    let blob = self.apo_session.next_blob(true, params, now_ft);
                    let bytes = crossfx_core::apo::encode_apo_blob(&blob);
                    let applied_change = self.apo_session.last_blob.is_none_or(|last| {
                        last.params != blob.params
                            || last.stages != blob.stages
                            || last.events != blob.events
                            || last.reset_filter_seq != blob.reset_filter_seq
                            || last.engaged != blob.engaged
                    });
                    match self.system.write_apo_blob(&target, &bytes) {
                        Ok(()) => {
                            let generation = blob.generation;
                            self.apo_session
                                .record_write(Some(target.clone()), blob, now);
                            if applied_change {
                                self.apo_last_change_generation = generation;
                            }
                            self.apo_session.last_write_error = None;
                            self.apo_retry_at = None;
                        }
                        Err(error) => {
                            if self.note_apo_write_error(&error) {
                                log::warn!(
                                    "APO mode: writing the blob to {target} failed: {error}"
                                );
                            }
                            self.apo_retry_at = Some(now + Duration::from_millis(200));
                        }
                    }
                }
            }
        }
        if !self.apo_session.engaged {
            self.apo_heartbeat_fresh = false;
            self.apo_heartbeat_processing = false;
        }
        self.publish_apo_status(now, false);
    }

    /// The output lane's status and meters in APO mode (rev 4 R4-D39/D42): synthesized from the
    /// heartbeat and the effect's CAPX `Volatile` meters; no virtual lane runs.
    fn publish_apo_lane_status(&mut self, now: Instant) {
        let heartbeat = self.apo_last_heartbeat;
        let rate = heartbeat
            .and_then(|hb| (hb.sample_rate > 0).then_some(hb.sample_rate))
            .unwrap_or(crate::DEFAULT_SAMPLE_RATE);
        let channels = heartbeat
            .and_then(|hb| u16::try_from(hb.channels).ok())
            .filter(|channels| *channels > 0)
            .unwrap_or(2);
        let frames = heartbeat.map_or(0, |hb| hb.processed_frames);
        let processing = self.apo_session.engaged && self.apo_heartbeat_processing;
        let mut calibration = self.calibration.playing();
        // By the last the effect said, however long ago: it says nothing while nothing plays.
        let passes_through = heartbeat.as_ref().is_some_and(apo::heartbeat_terminal);
        if self.apo_effect_was_outdated() || passes_through || self.original.is_some() {
            // An older effect plays the presets only, one that cannot process this format plays
            // nothing, and the original FxSound has the sound to itself: the device has its entry,
            // and nothing of it is heard. The power off is the app's to tell (`power_off`).
            calibration = crossfx_core::calibration::Playing {
                entry: calibration.entry,
                layout: calibration.layout,
                ..crossfx_core::calibration::Playing::default()
            };
        }
        calibration.tuning &= self.apo_effect_plays_tuning();
        let status = AudioStatus {
            calibration,
            processing,
            sample_rate: rate,
            channels,
            processed_secs: frames / u64::from(rate.max(1)),
            ..AudioStatus::default()
        };
        self.publish_effect_status(DeviceDirection::Output, status, now);
    }

    /// A lane's status as an effect inside Windows has it, when it changed: the seconds alone at
    /// most every [`LIVE_STATUS_EVERY`].
    fn publish_effect_status(
        &mut self,
        direction: DeviceDirection,
        status: AudioStatus,
        now: Instant,
    ) {
        let lane = self.lanes.get_mut(direction);
        let due = lane
            .last_status_at
            .is_none_or(|at| now.saturating_duration_since(at) >= LIVE_STATUS_EVERY);
        let live_only = AudioStatus {
            processed_secs: lane.last_status.processed_secs,
            ..status
        } == lane.last_status;
        if status != lane.last_status && (!live_only || due) || lane.last_status_at.is_none() {
            lane.last_status = status;
            lane.last_status_at = Some(now);
            self.notify(AudioToUi::Status { direction, status });
        }
    }

    /// What the output lane may stand on: the effective entry's endpoints. Before the endpoints
    /// were first read there are none to stand on anyway.
    fn output_kinds(&self) -> endpoints::OutputKinds<'_> {
        endpoints::OutputKinds::of(
            self.mode.as_ref().and_then(|mode| mode.effective),
            &self.crossfx_owned,
            &self.crossfx_ours,
        )
    }

    /// The settings file's word on what a lane's default was before CrossFX last took it.
    ///
    /// It only ever fills a gap, as on Linux: what this run displaced is fresher. With one
    /// exception the Linux engine never meets, because its first pair waits for a round trip to
    /// the server: the rules here run as soon as the endpoints are read, before the app has said
    /// anything, and on a default a killed run left on the virtual device, with nothing remembered,
    /// they can only take the first device there is — and the memory they fill with it is no
    /// knowledge at all ([`Lane::blind`]). The settings' word replaces it, and the rules run again
    /// on it, as though it had come first.
    fn seed_remembered_default(&mut self, direction: DeviceDirection, name: String) {
        let lane = self.lanes.get_mut(direction);
        let memory = self.memory.get_mut(direction);
        if std::mem::take(&mut lane.blind) {
            log::info!(
                "{} lane: the settings remember {name} as the default from before CrossFX; the \
                 lane's rules start over from it",
                direction.key()
            );
            memory.original_default.clone_from(&name);
            memory.most_recent_default = name;
            memory.most_recent_playback.clear();
            lane.needs_rules = lane.enabled;
            return;
        }
        if memory.original_default.is_empty() {
            memory.original_default.clone_from(&name);
        }
        if memory.most_recent_default.is_empty() {
            memory.most_recent_default = name;
        }
    }

    /// Record what a run of the rules chose for a lane (`devices::commit`), and whether the choice
    /// was blind ([`Lane::blind`]): made with nothing remembered and no device of the user's the
    /// default — a virtual device the default, or a cable Windows made it (module docs, "Whose
    /// default it is") — or after such a choice, with nothing learnt since.
    fn commit(&mut self, direction: DeviceDirection, selection: &Selection) {
        let knew = selection.write_previous_default || self.users_default_known(direction);
        let memory = self.memory.get_mut(direction);
        let empty = *memory == SelectionMemory::default();
        devices::commit(memory, selection);
        let lane = self.lanes.get_mut(direction);
        lane.blind = !knew && (lane.blind || empty);
    }

    /// Whether the default of `direction` is on a device of the user's.
    fn users_default_known(&self, direction: DeviceDirection) -> bool {
        let defaults = self.defaults.get(direction);
        defaults.main_role().is_some_and(|role| {
            defaults.get(role).is_some_and(|default| {
                !self.is_virtual(default) && !self.windows_default(direction, role, default)
            })
        })
    }

    /// Whether a run of the rules now would choose blindly ([`Lane::blind`]): nothing remembered,
    /// nor where a role Windows moved was before, and no device of the user's the default.
    fn is_blind(&self, direction: DeviceDirection) -> bool {
        *self.memory.get(direction) == SelectionMemory::default()
            && !self.users_default_known(direction)
            && self
                .rules_default(direction)
                .is_none_or(|id| !self.may_hold_default(direction, &id))
    }

    /// The likeliest device of the user's among `infos` ([`likely`]).
    fn likeliest(&self, direction: DeviceDirection, infos: &[DeviceInfo]) -> Option<String> {
        let here = |id: &&String| {
            infos
                .iter()
                .any(|info| info.direction == direction && info.name == **id)
        };
        self.likely.get(direction).iter().find(here).cloned()
    }

    /// Order the devices of each direction, the likeliest to be the user's first ([`likely`]):
    /// when one is listed that was not ordered yet, and while a lane's choice is blind.
    fn weigh_devices(&mut self) {
        for direction in DeviceDirection::ALL {
            let known = self.endpoints.iter().all(|endpoint| {
                endpoint.direction != direction || self.likely.get(direction).contains(&endpoint.id)
            });
            if known && !self.lanes.get(direction).blind && !self.is_blind(direction) {
                continue;
            }
            let communications = self.defaults.get(direction).get(Role::Communications);
            let original = direction == DeviceDirection::Output && self.original.is_some();
            let system = &mut self.system;
            let order = likely::order(&self.endpoints, direction, |endpoint| likely::Evidence {
                original: original
                    .then(|| {
                        let sessions = system.sessions(&endpoint.id);
                        sessions
                            .into_iter()
                            .filter(|&(pid, _)| {
                                system
                                    .process_name(pid)
                                    .is_some_and(|name| original::is_image(&name))
                            })
                            .map(|(_, active)| active)
                            .max()
                    })
                    .flatten(),
                communications: communications == Some(endpoint.id.as_str()),
                last_default: system.last_default(endpoint),
            });
            if *self.likely.get(direction) != order {
                *self.likely.get_mut(direction) = order;
                self.list_dirty = true;
            }
        }
    }

    /// Attach a lane to the device the user picked, enabling it if it was off (the Linux
    /// engine's `select_device`): the pick is recorded rather than forced onto the system's
    /// default, as `docs/spec/12-audio-io.md` open question 8 asks.
    fn select_device(&mut self, direction: DeviceDirection, node_name: String, now: Instant) {
        if direction == DeviceDirection::Output
            && (self.apo_waits_for(&node_name) || self.apo_ends_on(&node_name))
        {
            // The mode goes by the output that is heard: that one is, from here on.
            for role in [Role::Console, Role::Multimedia] {
                self.write_default(DeviceDirection::Output, &node_name, role);
            }
            let memory = self.memory.get_mut(DeviceDirection::Output);
            memory.user_selected.clone_from(&node_name);
            self.reprobe_apo_facts(now);
            self.resolve_mode();
        }
        if direction == DeviceDirection::Output && self.apo_effective() {
            // TECH-9: in APO mode a real registered eligible endpoint becomes the target and the
            // Windows Console/Multimedia default; a virtual or non-eligible device is ignored.
            if self.apo_registered.iter().any(|id| id == &node_name) {
                self.memory.get_mut(DeviceDirection::Output).user_selected = node_name.clone();
                self.preference.output.picked(&node_name);
                for role in [Role::Console, Role::Multimedia] {
                    let current = self.defaults.get(DeviceDirection::Output).get(role);
                    if current != Some(node_name.as_str()) {
                        self.write_default(DeviceDirection::Output, &node_name, role);
                    }
                }
                self.end_wait(DeviceDirection::Output);
                if !self.lanes.output.enabled {
                    log::info!("enabling the output lane");
                    self.lanes.output.enabled = true;
                }
                self.lanes.output.target = Some(node_name.clone());
                self.lanes.output.needs_rules = true;
                self.apply_rules(DeviceDirection::Output, now);
                self.publish_attachment(DeviceDirection::Output);
            } else {
                log::info!(
                    "APO mode: {node_name} is not a registered hardware output; the target stays"
                );
                let told = self.lanes.output.attached.clone();
                if !self.lanes.output.enabled {
                    // Picking a device switches the lane on, whichever device it then plays to.
                    log::info!("enabling the output lane");
                    self.lanes.output.enabled = true;
                    self.apply_rules(DeviceDirection::Output, now);
                }
                self.publish_attachment(DeviceDirection::Output);
                if self.lanes.output.attached == told {
                    // The app shows the pick until the lane answers for it, and nothing about the
                    // lane changed: told again where it stands.
                    self.notify(AudioToUi::Attached {
                        direction: DeviceDirection::Output,
                        node_name: told,
                    });
                }
            }
            return;
        }
        if direction == DeviceDirection::Input {
            // The pick is recorded and enables microphone processing; resolve the input path on
            // the newly selected microphone. When the capture path (or its set-up target) is in
            // force, the input lane stays off (no stream, no error) and the capture writer
            // engages; otherwise the ordinary cable lane rules below apply (also beside an output
            // APO, 1.2.1).
            self.memory
                .get_mut(DeviceDirection::Input)
                .user_selected
                .clone_from(&node_name);
            self.lanes.input.enabled = true;
            self.reprobe_capture_facts(now);
            if self.input_uses_capture_rules() {
                let preference = self.preference.get_mut(DeviceDirection::Input);
                preference.picked(&node_name);
                preference.fresh_pick = true;
                self.end_wait(DeviceDirection::Input);
                let lane = self.lanes.get_mut(DeviceDirection::Input);
                lane.blind = false;
                lane.attempts = 0;
                lane.next_attempt = now;
                lane.last_error = None;
                self.clear_latch(DeviceDirection::Input, "the user picked a microphone");
                self.apply_rules(DeviceDirection::Input, now);
                self.publish_attachment(DeviceDirection::Input);
                return;
            }
        }
        let repeated = {
            let lane = self.lanes.get(direction);
            let memory = self.memory.get(direction);
            lane.enabled
                && memory.most_recent_playback == node_name
                && lane.attachment() == Some(node_name.as_str())
        };
        let preference = self.preference.get_mut(direction);
        // Whatever went from under the lane before is not what the user wants now.
        preference.picked(&node_name);
        preference.fresh_pick |= !repeated;
        self.memory.get_mut(direction).user_selected = node_name;
        self.end_wait(direction);
        let lane = self.lanes.get_mut(direction);
        // The user's word: nothing the rules chose before it was blind any more.
        lane.blind = false;
        if !lane.enabled {
            log::info!("enabling the {} lane", direction.key());
            lane.enabled = true;
            lane.previous_names.clear();
            if direction == DeviceDirection::Output {
                // The microphone's cable may be the speakers' now.
                self.lanes.input.needs_rules = self.lanes.input.enabled;
            }
        }
        let lane = self.lanes.get_mut(direction);
        lane.attempts = 0;
        lane.next_attempt = now;
        lane.last_error = None;
        self.clear_latch(direction, "the user picked a device");
        self.apply_rules(direction, now);
        self.publish_attachment(direction);
    }

    /// Take a ranking of a lane's devices (the Linux engine's `set_device_priority`).
    fn set_device_priority(
        &mut self,
        direction: DeviceDirection,
        names: Vec<String>,
        new_devices_first: bool,
    ) {
        let memory = self.memory.get(direction);
        let picked =
            !memory.user_selected.is_empty() && memory.user_selected == memory.most_recent_playback;
        // FxSound's driver is never a device, ranked or not. A cable is one while no lane stands
        // on it, and the rules only ever see it then, and only once the user has chosen it
        // (`Self::device_infos`) — the app ranks every device it is shown, unasked: ranked, it
        // keeps its place for when it is.
        let names: Vec<String> = names
            .into_iter()
            .filter(|name| !self.is_driver(name))
            .collect();
        let preference = self.preference.get_mut(direction);
        let coming_into_force = preference.ranking.is_empty();
        if !rank_devices(preference, names, new_devices_first) {
            return;
        }
        if preference.ranking.is_empty() {
            log::info!("{} lane: following the system's default", direction.key());
            preference.start_over = false;
        } else if coming_into_force && !picked {
            preference.start_over = true;
        }
        self.clear_latch(direction, "the user ranked the devices");
        let lane = self.lanes.get_mut(direction);
        lane.needs_rules = lane.enabled;
    }

    /// Hand a lane's default back, stop it and switch it off. Always answered with an
    /// [`AudioToUi::Attached`] carrying `None`, as on Linux.
    fn detach_lane(&mut self, direction: DeviceDirection) {
        log::info!("detaching the {} lane", direction.key());
        if direction == DeviceDirection::Output {
            self.disengage_apo(self.last_now, "the output lane is detached");
            // Detaching ends the output lane at once: nobody in force, no streams, no watch. The
            // next tick sees the lane disabled and leaves this state as it is.
            self.silence_app_presets();
        }
        self.stop_lane(direction, Stop::HandBack);
        let asleep = self.asleep_since.is_some();
        let lane = self.lanes.get_mut(direction);
        lane.enabled = false;
        lane.needs_rules = false;
        lane.exclusive = None;
        lane.previous_names.clear();
        lane.attempts = 0;
        lane.last_error = None;
        lane.target = None;
        lane.held = false;
        lane.dormant = false;
        // A lane that is off stands on nothing: the microphone's cable is a device again.
        lane.virtual_device = None;
        lane.attached = None;
        lane.missing.clear();
        lane.wake = None;
        lane.waiting = false;
        lane.wake_mute_until = None;
        if !asleep {
            lane.system_mute = false;
        }
        let preference = self.preference.get_mut(direction);
        preference.fresh_pick = false;
        preference.away.clear();
        if direction == DeviceDirection::Output {
            // The speakers' cable may be the microphone's now.
            self.lanes.input.needs_rules = self.lanes.input.enabled;
            // A lane that is off stands aside for nobody: switched on again, it asks afresh rather
            // than stand aside for whatever runs under that name by then (§4.7, `coexist`).
            self.drop_step_aside("the output lane is off");
        }
        if direction == DeviceDirection::Input {
            self.abort_capture_measurement_and_hold(
                self.last_now,
                "the microphone lane is detached",
            );
            self.resolve_capture_path(self.last_now);
            self.disengage_capture(self.last_now, "the microphone lane is detached");
        }
        // What the lists show changed with what the lane stands on.
        self.list_dirty = true;
        self.notify(AudioToUi::Attached {
            direction,
            node_name: None,
        });
    }

    fn set_input_chain(&mut self, name: &str) {
        let spec = ChainSpec::by_name(name).unwrap_or_else(|| {
            log::warn!(
                "the voice preset names a chain this build does not know ({name:?}); running the \
                 voice chain"
            );
            ChainSpec::voice()
        });
        if spec == self.input_spec {
            return;
        }
        log::info!("voice chain: {name}");
        self.input_spec = spec;
        self.input_spec_pending = true;
        self.reconcile_input_chain();
    }

    /// Bring the voice chain up to the spec the preset named, wherever the input lane's DSP is:
    /// rebuilt in place while it is here, or built here and handed over to its stream, which
    /// swaps it in on its next block (`crate::lane_dsp::ChainHandover`).
    fn reconcile_input_chain(&mut self) {
        while self.handover.retired.try_recv().is_ok() {}
        if !self.input_spec_pending {
            return;
        }
        let spec = self.input_spec;
        let lane = &mut self.lanes.input;
        if let Some(dsp) = lane.dsp.as_mut().and_then(LaneDsp::as_input_mut) {
            dsp.set_spec(spec);
            self.input_spec_pending = false;
            return;
        }
        let Some(stream) = lane.stream.as_ref() else {
            return;
        };
        let format = stream.opened().format;
        let engine = Box::new(InputEngine::new_with_spec(
            format.rate as f32,
            MAX_QUANTUM_FRAMES,
            usize::from(format.channels),
            spec,
        ));
        match self.handover.replacement.try_send(engine) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => self.input_spec_pending = false,
            // The last one has not been taken yet: tried again on the next tick.
            Err(TrySendError::Full(_)) => {}
        }
    }

    /// Events for a lane whose DSP is here, not on a stream: applied here, so that its queue does
    /// not fill while the lane is off.
    fn apply_idle_events(&mut self) {
        // In APO mode the output lane has no stream; its events are drained by `sync_apo` into
        // the blob's counters, not silently applied to the idle chain.
        let apo_output = self.apo_effective();
        for (direction, lane) in self.lanes.iter_mut() {
            if apo_output && direction == DeviceDirection::Output {
                continue;
            }
            if let Some(dsp) = lane.dsp.as_mut() {
                dsp.drain_events();
            }
        }
    }

    // ---- sleep -------------------------------------------------------------------------------

    fn go_to_sleep(&mut self, now: Instant) {
        self.interrupt_measure(now);
        // A test sound's stream of silence would hold the device while the system tries to rest.
        self.forget_probe();
        if self.asleep_since.is_none() {
            log::info!("the system is going to sleep: both lanes fall silent until it wakes");
            self.asleep_since = Some(now);
            self.settle_spent_waits(now);
        }
        self.disengage_apo(now, "the system is going to sleep");
        self.abort_capture_measurement_and_hold(now, "the system is going to sleep");
        self.disengage_capture(now, "the system is going to sleep");
        for (_, lane) in self.lanes.iter_mut() {
            lane.system_mute = true;
            if let Some(stream) = lane.stream.as_ref() {
                stream.shared().set_system_mute(true);
            }
            // A wait this sleep cuts short is not spent.
            lane.wake = None;
            lane.wake_mute_until = None;
        }
    }

    /// The system woke: both chains forget the world from before the suspend, and each lane's
    /// streams are built again — Windows invalidates most of them across a suspend — with a wait
    /// for the device it was on ([`returns`]), silent until it is attached or [`WAKE_MUTE`] is up.
    fn wake_up(&mut self, now: Instant) {
        let Some(slept) = self.asleep_since.take() else {
            log::debug!("told the system woke, with no sleep before it");
            return;
        };
        log::info!("the system woke: both lanes look for their devices again");
        self.woke = Some(now);
        for direction in DeviceDirection::ALL {
            self.clear_latch(direction, "the system woke");
            let preference = self.preference.get_mut(direction);
            preference.slept(now.saturating_duration_since(slept));
            preference.try_refused();
            if self
                .lane_events
                .get(direction)
                .try_send(DspEvent::ResetAfterWake)
                .is_err()
            {
                log::warn!(
                    "could not clear the {} lane's filter history after the wake",
                    direction.key()
                );
            }
            if self.lanes.get(direction).enabled {
                self.stop_lane(direction, Stop::Keep);
                let lane = self.lanes.get_mut(direction);
                lane.wake = Some(returns::Wake::after(slept, now));
                lane.wake_mute_until = Some(now + WAKE_MUTE);
                lane.next_attempt = now;
                lane.needs_rules = true;
            } else {
                self.lanes.get_mut(direction).system_mute = false;
            }
        }
        self.devices_dirty = true;
        self.apply_idle_events();
    }

    /// Hear a lane again after the wake once it is attached, or [`WAKE_MUTE`] is up.
    fn settle_wake_mute(&mut self, direction: DeviceDirection, now: Instant) {
        let sleeping = self.asleep_since.is_some();
        let lane = self.lanes.get_mut(direction);
        let Some(until) = lane.wake_mute_until else {
            return;
        };
        let attached = lane.stream.is_some() && !lane.needs_rules;
        if sleeping || !(attached || now >= until) {
            return;
        }
        lane.wake_mute_until = None;
        lane.system_mute = false;
        if let Some(stream) = lane.stream.as_ref() {
            stream.shared().set_system_mute(false);
        }
        log::info!("{} lane: heard again after the wake", direction.key());
    }

    // ---- events ------------------------------------------------------------------------------

    pub(crate) fn event(&mut self, event: Event, now: Instant) {
        self.last_now = now;
        match event {
            Event::Devices => self.devices_dirty = true,
            Event::DefaultChanged {
                direction,
                role,
                id,
            } => self.default_changed(direction, role, id, now),
            Event::Volume(direction) => {
                if direction == DeviceDirection::Output && self.slider_jumped() {
                    self.check_original(now);
                }
                self.follow_volume(direction);
                self.virtual_levels_changed(now);
            }
            Event::RealVolume => self.real_levels_changed(now),
            Event::MicrophoneVolume => self.microphone_level_moved(),
            Event::Session(endpoint) => {
                if self.original.is_none() && self.is_driver(&endpoint) {
                    // Another process opened a session on FxSound's driver: an application
                    // playing into it, or the original FxSound's capture of it, which is how its
                    // start shows. Looked for now — but not again within `ORIGINAL_EVERY`, however
                    // many sessions are opened: a program that opens one for every sound it plays
                    // would otherwise have the process list, milliseconds of CPU, read for each.
                    // One opened sooner is looked for on that beat, and the look made for it there
                    // is the one the next session waits a beat from (`check_original`): a flood
                    // has the list read once a beat, whatever its pace.
                    match self.session_look {
                        Some(last) if now < last + ORIGINAL_EVERY => {
                            self.session_waits = true;
                            self.next_original_check =
                                self.next_original_check.min(last + ORIGINAL_EVERY);
                        }
                        _ => {
                            self.session_look = Some(now);
                            self.check_original(now);
                        }
                    }
                }
                if self
                    .lanes
                    .output
                    .virtual_device
                    .as_ref()
                    .is_some_and(|device| device.render == endpoint)
                {
                    // A session on the FxSound device the output lane captures: a probable other
                    // processor of it, perhaps (§4.7).
                    self.look_for_processors(now);
                }
                if self.recorders_watched.as_deref() == Some(endpoint.as_str()) {
                    // A recorder on the input lane's cable opened a session, or started or stopped
                    // recording: the microphone follows now.
                    self.ask_recorders(now);
                    self.follow_recorders(now);
                }
                // Another process opened a session on the levelled device CrossFX has raised.
                self.session_opened_on(&endpoint, now);
                // A session of the virtual device whose applications have rules: the chooser
                // hears of it at once, not only on the next 200 ms tick.
                if self.app_presets.watched_endpoint.as_deref() == Some(endpoint.as_str()) {
                    self.update_app_presets(now);
                }
            }
            Event::StreamEnded {
                direction,
                generation,
            } => {
                let ended = self
                    .lanes
                    .get(direction)
                    .stream
                    .as_ref()
                    .is_some_and(|stream| stream.plan().generation == generation);
                if ended {
                    self.stream_ended(direction, now);
                } else {
                    // An older stream's: perhaps a thread left behind, ending at last.
                    self.collect_left_behind(direction);
                }
            }
            Event::ExclusiveOverride {
                direction,
                generation,
                endpoint,
            } => self.exclusive_override(direction, generation, &endpoint, now),
            Event::Console => self.console_changed(now),
            Event::Locked(locked) => {
                self.locked = locked;
                if locked {
                    self.leave_capture_meters("the session is locked");
                }
            }
        }
    }

    /// A default changed: CrossFX's own write coming back, the original FxSound's, Windows' own
    /// fallback, Windows giving a cable just installed the default, or the user picking a device
    /// (module docs, "The default devices", "Whose default it is").
    ///
    /// Only CrossFX's echoes are told apart here, and the original's moves marked as heard while
    /// it runs. Everything else is decided once the endpoints have been read again
    /// ([`Self::decide_defaults`]): the notifications arrive in bursts, a device plugged in is a
    /// dozen state changes and then its default, and the list the engine last read may not have
    /// the device the default went to — the user's pick of it would be taken for a pick of
    /// something the lane cannot follow, and the role left with the user for as long as the claim
    /// stood. Nor can a fallback be told from a pick but by whether the endpoint the role was on is
    /// still there, nor Windows' own default for a cable but by when the cable arrived.
    fn default_changed(
        &mut self,
        direction: DeviceDirection,
        role: Role,
        id: Option<String>,
        now: Instant,
    ) {
        let before = self
            .reported
            .get_or_insert_with(|| self.defaults.clone())
            .get_mut(direction)
            .replace(role, id.clone());
        self.defaults.get_mut(direction).set(role, id.clone());
        self.list_dirty = true;
        if self.echoes.get_mut(direction).heard(role, id.as_deref()) {
            return;
        }
        if direction == DeviceDirection::Output
            && role.is_pick()
            && let Some(id) = id.as_deref()
        {
            // At once, whatever is decided on the move later: music is loud there until then.
            self.default_goes_to(id);
        }
        if direction == DeviceDirection::Output
            && self.original.is_none()
            && id.as_deref().is_some_and(|id| self.is_driver(id))
        {
            // FxSound's driver made the default by someone else: the original FxSound starting,
            // perhaps, and claiming it. Looked for now, before its claim — and its hand-back as it
            // quits — could be taken for the user's pick.
            self.check_original(now);
        }
        // The original FxSound moves the playback default as it starts and as it quits — its
        // claim and its hand-back — and neither is the user's pick. Windows moves defaults while it
        // runs as much as at any other time, though: a cable just installed is given every role,
        // and where Windows put one is decided on all the same (`decide_default`).
        let original = direction == DeviceDirection::Output && self.original.is_some();
        if !original && let Some(latch) = self.lanes.get_mut(direction).exclusive.as_mut() {
            // Not CrossFX's own (the echoes are out) nor the original's: a plan of the lane's it
            // changes is worth its one attempt (`Self::stays_latched`).
            latch.default_moved = true;
        }
        let in_apo = direction == DeviceDirection::Output
            && (self.apo_effective() || self.apo_disengage_pending.is_some());
        let pending = self.pending.get_mut(direction);
        // A role moved twice before the decision was moved from where it was before the first.
        let (before, original) = match pending.iter().position(|(pending, _)| *pending == role) {
            Some(at) => {
                let earlier = pending.remove(at).1;
                (earlier.before, earlier.original || original)
            }
            None => (before, original),
        };
        pending.push((
            role,
            PendingDefault {
                id,
                before,
                since: now,
                original,
                in_apo,
            },
        ));
        self.devices_dirty = true;
    }

    /// The roles of `direction` with a change of their default heard and not decided on yet.
    fn deciding(&self, direction: DeviceDirection) -> Vec<Role> {
        self.pending
            .get(direction)
            .iter()
            .map(|(role, _)| *role)
            .collect()
    }

    /// Decide on every change of a default heard since the endpoints were read last — called right
    /// after a read ([`Self::settle`]). One to an endpoint the list does not have yet waits for it
    /// ([`PICK_WAIT`]).
    fn decide_defaults(&mut self, now: Instant) {
        for direction in DeviceDirection::ALL {
            let heard = std::mem::take(self.pending.get_mut(direction));
            for (role, change) in heard {
                if let Some(waiting) = self.decide_default(direction, role, change, now) {
                    self.pending.get_mut(direction).push((role, waiting));
                }
            }
        }
    }

    /// Decide on one change of a default against the endpoints as just read: the change back when
    /// it is to wait for its endpoint to be listed.
    ///
    /// * The role has moved on since, or has no default: nothing to decide — a later report says
    ///   where it went.
    /// * The endpoint the role went to is not listed yet: it waits for it, [`PICK_WAIT`] at most.
    ///   One that could not be read by then is no pick of the user's, whatever it turns out to be:
    ///   were it a cable listed later, Windows put the role there ([`Placements`]), and where the
    ///   role was before is kept for putting it back.
    /// * The endpoint the role was on is gone: Windows' fallback (the device unplugged, disabled,
    ///   its driver reinstalled), not a pick. The saved device stays as it is, as for any device
    ///   the lane loses ([`AudioToUi::DesktopPick`] is never sent for it), and the lane's rules run
    ///   on the new default as on any change of the devices. A fallback onto an FxSound endpoint
    ///   that nothing plays — no lane claiming it, the original FxSound not running — is seen by
    ///   this run ([`Self::seen_left`]) and has the default given back at once
    ///   ([`Self::repair_defaults`]): nothing would be heard. So it is with the original installed
    ///   too, but for a role that fell off one FxSound endpoint onto another, or onto one that
    ///   arrived with the move: the original's own device under a new id, whose default is the
    ///   original's (K8). A fallback onto a cable is Windows' placement besides.
    /// * The role went to a cable that arrived with the change, or less than [`PICK_WAIT`] before
    ///   it — Windows giving a device just installed the first chance at the default (module docs,
    ///   "Whose default it is") — or to a side of a cable one of CrossFX's lanes stands on, never a
    ///   device of the user's whoever moved it there: Windows' placement, not a pick either.
    /// * The original FxSound runs, and the role is a playback role: the original's own claim or
    ///   hand-back, or Windows moving a default meanwhile. Where it went is decided on as above —
    ///   a cable just installed is Windows' placement still — but nothing is followed or yielded.
    /// * Otherwise it is the desktop's pick: a playback role the lane follows moves the lane and is
    ///   taken back ([`Self::follow_desktop_pick`]); any other role moved off the lane's endpoint is
    ///   the user's for as long as the claim stands ([`Claim::yield_role`]); and a role moved onto
    ///   a cable makes that cable the user's for it ([`Self::users_cables`]).
    ///
    /// Windows' placements in CrossFX's path are put back once the rules have run
    /// ([`Self::put_placements_back`]).
    fn decide_default(
        &mut self,
        direction: DeviceDirection,
        role: Role,
        change: PendingDefault,
        now: Instant,
    ) -> Option<PendingDefault> {
        if self.defaults.get(direction).get(role) != change.id.as_deref() {
            return None;
        }
        // A report of the default the role had already moves nothing, and leaves whose it is as it
        // was.
        if change.before == change.id {
            return None;
        }
        let Some(id) = change.id.clone() else {
            self.placed.get_mut(direction).set(role, None);
            self.users_chose(direction, role, None);
            return None;
        };
        // Windows moving a role off a cable it had put it on itself is one placement: what it was
        // before is where the role was before that, where the user had it — never that cable.
        let before = match self.placed.get(direction).get(role) {
            Some(earlier)
                if change.before.as_deref() == Some(earlier.endpoint.as_str())
                    && !self.users_cable(direction, role, &earlier.endpoint) =>
            {
                earlier.before.clone()
            }
            _ => change.before.clone(),
        };
        let listed = |id: &str| self.endpoints.iter().any(|endpoint| endpoint.id == id);
        if !listed(&id) {
            if now.saturating_duration_since(change.since) < PICK_WAIT {
                return Some(change);
            }
            log::info!(
                "{} lane: the {role:?} default went to {id}, which could not be read in time; no \
                 pick of the user's",
                direction.key()
            );
            // Windows' placement, not the user's word: the cable they had the role on, if any,
            // stays theirs, and is where the role goes back to.
            self.placed.get_mut(direction).set(
                role,
                Some(Placed {
                    endpoint: id,
                    before,
                }),
            );
            return None;
        }
        let fallback = !change.before.as_deref().is_some_and(listed);
        let arriving = self
            .arrived
            .get(&id)
            .copied()
            .flatten()
            .is_some_and(|arrived| change.since < arrived + PICK_WAIT);
        let cable = self.is_cable(&id);
        let ours = cable && self.stands_on(&id);
        // An FxSound endpoint just arrived that no lane stands on — the record's, or any in the
        // cable mode — given the role by Windows, the original FxSound neither installed nor
        // running: Windows' placement too, as for a cable (the driver design §4.5 rule 2).
        let fxsound = direction == DeviceDirection::Output
            && !cable
            && arriving
            && !change.original
            && self.fxsound_arrival(&id);
        let windows = (cable && (fallback || arriving || ours || change.original)) || fxsound;
        // Only the user's own move says what their cable for the role is. One of Windows' leaves
        // the record as it was: the cable they had the role on stays theirs while Windows has it
        // elsewhere, and is where it goes back to ([`Self::put_placements_back`]).
        if !windows {
            self.users_chose(direction, role, cable.then(|| id.clone()));
        }
        self.placed.get_mut(direction).set(
            role,
            windows.then(|| Placed {
                endpoint: id.clone(),
                before,
            }),
        );
        if windows {
            self.placements_due = true;
        }
        if change.original {
            log::info!(
                "{} lane: the {role:?} default went to {id} while the original FxSound runs; no \
                 pick of the user's",
                direction.key()
            );
            return None;
        }
        if fallback {
            log::info!(
                "{} lane: Windows moved the {role:?} default to {id}, the device it was on having \
                 gone; no pick of the user's",
                direction.key()
            );
            // Seen by this run: Windows' fallback, no program's pick (`Self::seen_left`) — whether
            // the original FxSound is installed or not, while it does not run (a change made while
            // it runs is decided above), as 1.0 gave it back (review R2). Except with the original
            // installed, a role that fell off one FxSound endpoint onto another, or onto one that
            // arrived with the move: the original's own device under a new id, its installer
            // creating it again (K8, §4.5's window), whose default is the original's.
            let from_fxsound = change
                .before
                .as_deref()
                .is_some_and(|before| self.fxsound_listed.contains(before));
            if direction == DeviceDirection::Output
                && self.is_driver(&id)
                && (!self.scan.install.original_installed || !(from_fxsound || arriving))
            {
                self.seen_left = Some(id.clone());
            }
            let current = self.defaults.get(direction).clone();
            if self.lanes.get(direction).claim.is_none()
                && self.left_behind(direction, &current).is_some()
            {
                self.repair_due = Some(now);
            }
            return None;
        }
        if windows {
            if fxsound {
                log::info!(
                    "{} lane: Windows gave the {role:?} default to {id}, an FxSound device just \
                     installed; no pick of the user's",
                    direction.key()
                );
            } else if ours {
                log::info!(
                    "{} lane: the {role:?} default went to {id}, a side of a cable CrossFX stands \
                     on; no pick of the user's",
                    direction.key()
                );
            } else {
                log::info!(
                    "{} lane: Windows gave the {role:?} default to {id}, a cable just installed; \
                     no pick of the user's",
                    direction.key()
                );
            }
            return None;
        }
        // The device the lane plays to already: a pick that changes nothing for the user, and only
        // undoes the claim — one move of a fight (§4.7, `coexist`).
        let replayed = direction == DeviceDirection::Output
            && self.lanes.get(direction).target.as_deref() == Some(id.as_str());
        let followed =
            role.is_pick() && self.follow_desktop_pick(direction, Some(&id), change.in_apo);
        if followed && replayed && self.lanes.get(direction).claim.is_some() {
            self.count_fight(now);
        }
        let lane = self.lanes.get_mut(direction);
        let claim = lane.claim.as_mut()?;
        if id == claim.endpoint {
            return None;
        }
        if followed {
            claim.take_back(role);
            lane.reclaim = true;
        } else {
            // Calls sent to a headset, or a device picked while a ranking decides the lane's: the
            // user's, for as long as this claim stands.
            log::info!(
                "{} lane: the {role:?} default is the user's now, and stays where they put it",
                direction.key()
            );
            claim.yield_role(role);
        }
        None
    }

    /// Put every default of `direction` that is Windows' (module docs, "Whose default it is") and
    /// lies in CrossFX's path back on a device the user hears — `ending`, the lane of that
    /// direction when one is ending: nothing it found is left behind, and nothing goes back to the
    /// claim it is giving up.
    ///
    /// CrossFX is in the path of a default of `direction` while the lane of that direction holds
    /// its claim — CrossFX keeps that direction's defaults right, as it keeps the ones it took —
    /// and whatever the claims, of a default on a cable one of its lanes stands on: what plays into
    /// the input lane's cable is recorded with the voice, and the recording side of the output
    /// lane's records the desktop's sound. A default on the endpoint a claim holds is the claim's,
    /// adopted, and given back with it; one of the user's is theirs; and one Windows put on a cable
    /// no lane uses, in a direction whose lane holds nothing, is left where Windows put it.
    ///
    /// A role the claim holds is taken back. Any other goes back where it was before Windows put it
    /// there, while that is the claim's own endpoint or a device a default may be given to
    /// ([`Self::may_hold_default`]) — never the cable a chain of Windows' moves started on — and
    /// otherwise where the defaults of `direction` are given back to ([`Self::give_back_device`]).
    /// One found on a cable at the start, with nothing to say where it was before, waits for the
    /// app's first word ([`Self::waiting_for_app`]): the settings may name that cable the user's.
    /// A lane ending waits for nothing: it is the last chance it has.
    fn put_placements_back(&mut self, direction: DeviceDirection, ending: Option<DeviceDirection>) {
        let current = self.system.defaults(direction);
        *self.defaults.get_mut(direction) = current.clone();
        let deciding = self.deciding(direction);
        self.placed
            .get_mut(direction)
            .keep_current(&current, |role| deciding.contains(&role));
        let waited = ending.is_some() || self.waiting_for_app.is_none();
        let ends = ending == Some(direction);
        for role in Role::ALL {
            let Some(on) = current.get(role).map(str::to_owned) else {
                continue;
            };
            if deciding.contains(&role) || !self.windows_default(direction, role, &on) {
                continue;
            }
            let claim = self.lanes.get(direction).claim.as_ref();
            let claim_endpoint = claim.map(|claim| claim.endpoint.clone());
            // A role Windows gave an FxSound endpoint as it arrived (§4.5 rule 2): communications
            // goes back whatever the claims, and console and multimedia unless the lane stands on
            // that endpoint, which adopts them — the sound is heard nowhere else.
            let fxsound = self.is_driver(&on);
            let adopted = claim_endpoint.as_deref() == Some(on.as_str());
            let skip = if fxsound {
                adopted && role != Role::Communications
            } else {
                adopted || (claim.is_none() && !self.stands_on(&on))
            };
            if skip {
                continue;
            }
            // Taken back by a claim that stands; a claim being given up gives it to the device its
            // other roles go back to.
            let claim_endpoint = claim_endpoint.filter(|_| !ends);
            let held = claim
                .filter(|claim| {
                    !ends
                        && Role::claimed_by(direction).contains(&role)
                        && !claim.has_yielded(role)
                        && self
                            .endpoints
                            .iter()
                            .any(|endpoint| endpoint.id == claim.endpoint)
                })
                .map(|claim| claim.endpoint.clone());
            let placed = self
                .placed
                .get(direction)
                .get(role)
                .filter(|placed| placed.endpoint == on)
                .cloned();
            if held.is_none() && placed.is_none() && !waited {
                continue;
            }
            let leaving = endpoints::device_of(&on, &self.endpoints);
            let before = placed.and_then(|placed| placed.before).filter(|before| {
                !leaving.contains(before)
                    && ((claim_endpoint.as_deref() == Some(before.as_str())
                        // A claim outlives its endpoint until its lane's rules run.
                        && self
                            .endpoints
                            .iter()
                            .any(|endpoint| endpoint.id == *before))
                        || self.may_hold_default(direction, before)
                        // The cable the user had the role on themselves, still listed: theirs
                        // for the role, though no lane plays to it.
                        || (self.is_cable(before) && self.users_cable(direction, role, before))
                        // While the original FxSound runs its driver is where it plays from.
                        || (direction == DeviceDirection::Output
                            && self.original.is_some()
                            && self.is_driver(before)))
            });
            // The record's endpoint: where the setup found the role before it (`DefaultsBefore`).
            let recorded = fxsound.then(|| self.recorded_before(role, &on)).flatten();
            let Some(target) = held
                .or(recorded)
                .or(before)
                .or_else(|| self.give_back_device(direction, &leaving))
            else {
                log::warn!(
                    "{} lane: the {role:?} default is on {on}, a cable nobody chose for it, and \
                     there is nowhere to move it to",
                    direction.key()
                );
                continue;
            };
            log::info!(
                "{} lane: the {role:?} default is on {on}, a cable nobody chose for it; it goes \
                 to {target}",
                direction.key()
            );
            self.write_default(direction, &target, role);
        }
    }

    /// The desktop picked `picked` as the default device of `direction`: whether the lane takes it
    /// as the user's own pick and follows it there — it is a real device, the lane is on and
    /// follows the system's default device, with no ranking (`docs/spec/12-audio-io.md` §21, 4a).
    /// In APO mode a ranking says nothing: the effect runs where the sound goes, there is no claim
    /// to leave a role with the user on, and a pick not taken here would be undone by
    /// [`Self::apo_pick_target`] on the next beat. So it is with a pick made in the mode (`in_apo`)
    /// that has ended it, being of an output without a working effect: the lane goes there.
    ///
    /// The power may be off, and the lane hold no claim: a pick made then is the device the lane
    /// plays to once it is on, as on Linux. Never the recording side of a cable, for the input
    /// lane: that records what plays into the cable's other side, and taken for the microphone it
    /// would send that on into the lane's own cable — a user who records from a cable makes it
    /// their default for their recorders, which is theirs, and left to them ([`Claim::yield_role`]).
    /// Nor is a move Windows made by itself ever asked about here ([`Self::decide_default`]).
    fn follow_desktop_pick(
        &mut self,
        direction: DeviceDirection,
        picked: Option<&str>,
        in_apo: bool,
    ) -> bool {
        let Some(picked) = picked else {
            return false;
        };
        if self.is_virtual(picked) || !self.is_listed(direction, picked) {
            return false;
        }
        if direction == DeviceDirection::Input && self.is_cable(picked) {
            return false;
        }
        let lane = self.lanes.get(direction);
        let apo = direction == DeviceDirection::Output && self.apo_effective();
        let ranked = !self.preference.get(direction).ranking.is_empty() && !apo && !in_apo;
        if !lane.enabled || ranked {
            return false;
        }
        // Without a failure the mode goes on past an output without the effect. Windows may have
        // gone there by itself, to a monitor that woke: kept, it would begin the next start.
        let in_apo_mode = if apo {
            self.is_set_up(picked) || self.apo_ends_on(picked)
        } else {
            in_apo
        };
        let memory = self.memory.get_mut(direction);
        if memory.user_selected != picked {
            log::info!(
                "{} lane: the system's default is now {picked}, which the lane follows",
                direction.key()
            );
            memory.user_selected = picked.to_owned();
            self.notify(AudioToUi::DesktopPick {
                direction,
                node_name: picked.to_owned(),
                in_apo_mode,
            });
        }
        let preference = self.preference.get_mut(direction);
        preference.picked(picked);
        preference.fresh_pick |= in_apo && !apo;
        self.end_wait(direction);
        let lane = self.lanes.get_mut(direction);
        lane.blind = false;
        lane.needs_rules = true;
        true
    }

    /// The output lane's virtual device changed its volume: the stream plays at it from its next
    /// block. One that cannot be read now changes nothing: the real device may be at 100 %
    /// ([`levelling`]), and unity there is loud.
    fn follow_volume(&mut self, direction: DeviceDirection) {
        let lane = self.lanes.get(direction);
        if let (Some(volume), Some(stream)) = (lane.volume.as_ref(), lane.stream.as_ref())
            && let Some(gain) = volume.gain()
        {
            let playing = stream.shared().gain();
            let gain = match direction {
                DeviceDirection::Output => self.gain_for(gain, playing),
                DeviceDirection::Input => Some(gain),
            };
            if let (Some(gain), Some(stream)) = (gain, self.lanes.get(direction).stream.as_ref()) {
                stream.shared().set_gain(gain);
            }
        }
    }

    /// A lane's stream ended without being asked: take its DSP back and decide what comes next.
    fn stream_ended(&mut self, direction: DeviceDirection, now: Instant) {
        let capture_only = self
            .lanes
            .get(direction)
            .stream
            .as_ref()
            .is_some_and(|stream| stream.plan().capture_only);
        if capture_only {
            let Some(stream) = self.lanes.get_mut(direction).stream.take() else {
                return;
            };
            let plan = stream.plan().clone();
            let ended = stream.collect();
            let outcome = ended.outcome.clone();
            self.take_back(direction, ended);
            self.lanes.get_mut(direction).volume = None;
            log::warn!(
                "capture APO: the calibration measurement microphone on {} ended ({outcome:?})",
                plan.capture
            );
            self.on_capture_measurement_ended();
            self.publish_capture_status(now, true);
            return;
        }
        if self.lanes.get(direction).stream.is_none() {
            return;
        }
        if direction == DeviceDirection::Output {
            // A stream that ended by itself — the real device gone, an exclusive back-off, a format
            // change, the service restarting — is a stop of the lane as 18.3 counts them (the
            // driver design §4.13 step 6): the FxSound endpoint's level now is CrossFX's own, the
            // user's volume keys' included, and the next start's mirror test is made against it.
            self.level_at_stop();
            let stream = self.lanes.output.stream.as_ref();
            let capture = stream.map(|stream| stream.plan().capture.clone());
            if capture.is_some_and(|capture| self.system.endpoint_level(&capture).is_none()) {
                // The virtual device is gone: Windows gives its default to a real one.
                self.leave_levelled(None);
            }
        }
        let Some(stream) = self.lanes.get_mut(direction).stream.take() else {
            return;
        };
        self.lanes.get_mut(direction).volume = None;
        self.forget_real_output(direction);
        let plan = stream.plan().clone();
        let ended = stream.collect();
        let outcome = ended.outcome.clone();
        self.take_back(direction, ended);
        match outcome {
            Outcome::Stopped => {}
            // The device went: read the endpoints again and let the rules choose, now.
            Outcome::DeviceGone => {
                self.devices_dirty = true;
                self.lanes.get_mut(direction).needs_rules = true;
            }
            Outcome::ServiceGone(reason) => {
                if !self.disconnected {
                    self.disconnected = true;
                    self.notify(AudioToUi::Disconnected { reason });
                }
                self.devices_dirty = true;
                self.lanes.get_mut(direction).retry_later(now);
            }
            Outcome::Failed(error) => {
                if let Some(held) = stream::exclusive_endpoint(&plan, &error) {
                    let (virtual_endpoint, target) = match direction {
                        DeviceDirection::Output => (plan.capture.clone(), plan.render.clone()),
                        DeviceDirection::Input => (plan.render.clone(), plan.capture.clone()),
                    };
                    let latch = Latch {
                        held: held.to_owned(),
                        virtual_endpoint,
                        target,
                        default_moved: false,
                    };
                    self.latch(direction, latch, error, now);
                } else {
                    self.report_error(direction, error);
                    self.lanes.get_mut(direction).retry_later(now);
                }
            }
        }
    }

    /// Put back what a stream handed back: the DSP, and what it counted — or, from a thread that
    /// did not end in time, the thread, to take them from once it has.
    fn take_back(&mut self, direction: DeviceDirection, ended: Ended) {
        let lane = self.lanes.get_mut(direction);
        lane.totals = lane.totals.plus(ended.totals);
        match (ended.dsp, ended.left_behind) {
            (Some(dsp), _) => {
                debug_assert_eq!(
                    dsp.direction(),
                    direction,
                    "a lane's DSP stays with its lane"
                );
                lane.dsp = Some(dsp);
            }
            (None, Some(thread)) => {
                log::warn!(
                    "the {} lane waits for its last stream's thread to give its DSP back",
                    direction.key()
                );
                lane.left_behind = Some(thread);
            }
            (None, None) => log::error!(
                "the {} lane's DSP did not come back from its stream; the lane cannot run again",
                direction.key()
            ),
        }
    }

    /// Take a lane's DSP back from a thread left behind ([`Lane::left_behind`]) once it has ended,
    /// and let the lane's rules run again.
    fn collect_left_behind(&mut self, direction: DeviceDirection) {
        let lane = self.lanes.get_mut(direction);
        if !lane.left_behind.as_ref().is_some_and(LeftBehind::has_ended) {
            return;
        }
        let Some(thread) = lane.left_behind.take() else {
            return;
        };
        log::info!(
            "the {} lane's last stream thread has ended; its DSP is back",
            direction.key()
        );
        lane.needs_rules = lane.enabled;
        let ended = thread.collect();
        self.take_back(direction, ended);
    }

    // ---- the loop's two beats ----------------------------------------------------------------

    /// After every wake: act on what changed.
    pub(crate) fn settle(&mut self, now: Instant) {
        self.last_now = now;
        if self.devices_dirty {
            self.devices_dirty = false;
            if self.refresh_endpoints(now) {
                // The sound mode first: what the output lane may stand on, and so what is
                // CrossFX's, follows from it. The APO facts are read on every device change too.
                self.reprobe_apo_facts(now);
                self.resolve_mode();
                self.reprobe_capture_facts(now);
                self.apo_next_probe = now + apo::APO_PROBE_PERIOD;
                self.watch_sessions();
                self.watch_recorders(true);
                let driver = self.endpoints.iter().any(|endpoint| {
                    endpoint.virtual_kind() == Some(endpoints::VirtualKind::FxSound)
                });
                if driver != self.driver_seen {
                    // FxSound's driver listed — at the start too — or gone: the original is looked
                    // for, or let go of, now, before any lane's rules run on it.
                    self.driver_seen = driver;
                    self.check_original(now);
                }
                // Against the endpoints as they are now, never as they were before a burst.
                self.decide_defaults(now);
                // The FxSound driver's defaults its setup left (§4.5 rule 1), before any lane
                // claims.
                self.first_defaults(now);
                // With the original FxSound looked for: where it plays is the best evidence.
                self.weigh_devices();
            }
            self.mark_enabled_lanes();
        }
        if self.straight_watch_stale() {
            // A levelled device raised, lowered or left: its sessions watched, or no longer.
            self.watch_sessions();
        }
        if now >= self.apo_next_probe {
            self.apo_next_probe = now + apo::APO_PROBE_PERIOD;
            if self.reprobe_apo_facts(now) && self.mode.is_some() {
                self.resolve_mode();
            }
            self.reprobe_capture_facts(now);
        }
        self.check_apo_disengage_ack(now);
        self.publish_devices();
        // The echo canceller's far device, against the endpoints as just read: a microphone
        // stream running with another is restarted by the input lane's rules below.
        self.follow_far_end(now);
        self.follow_pc_mix(now);
        for direction in DeviceDirection::ALL {
            let lane = self.lanes.get(direction);
            if lane.needs_rules && now >= lane.next_attempt {
                self.apply_rules(direction, now);
            }
        }
        // The input path depends on the cable the output lane has just taken or freed and on the
        // output's effective mode (1.2.1): resolve it after the output rules and move the input
        // lane once if its path changed (never the other way around).
        if self.endpoint_retry.is_none() && self.asleep_since.is_none() {
            self.resolve_capture_path(now);
            let input = &self.lanes.input;
            if input.needs_rules && input.enabled && now >= input.next_attempt {
                self.apply_rules(DeviceDirection::Input, now);
            }
        }
        // Windows' defaults on the cables, against the lanes as their rules have left them: a claim
        // made just now has looked at them already.
        if std::mem::take(&mut self.placements_due) && self.endpoint_retry.is_none() {
            for direction in DeviceDirection::ALL {
                self.put_placements_back(direction, None);
            }
        }
        // A lane that moved onto a cable, or off one, changed what the lists offer; the input lane
        // detached, or held by the power, has no recorders to watch for.
        self.publish_devices();
        self.watch_recorders(false);
        self.tell_echo(now);
        self.tell_pc_sound();
        self.publish_real_output();
        self.publish_effects();
        // The APO writer, heartbeat/meters poll and watchdog: after the rules, so a lane leaving
        // APO has stopped and handed its default back, and a lane entering APO is off first.
        self.sync_apo(now);
        self.sync_capture(now);
        self.follow_cable_names();
    }

    /// Watch the sessions of the playback endpoints of FxSound's driver: the original FxSound
    /// opens its capture of them as it starts, and that is how its start is seen at once. Made
    /// anew after every read of the endpoints: the audio service may have restarted under the
    /// watches of before.
    fn watch_sessions(&mut self) {
        let ids: Vec<String> = self
            .endpoints
            .iter()
            .filter(|endpoint| {
                endpoint.direction == DeviceDirection::Output
                    && endpoint.virtual_kind() == Some(endpoints::VirtualKind::FxSound)
            })
            .map(|endpoint| endpoint.id.clone())
            .collect();
        // And the levelled device CrossFX has raised: a call program that opens a session there
        // has it go down before it plays (`session_opened_on`).
        let raised = self.raised_levelled();
        let mut ids = ids;
        ids.extend(raised.clone().filter(|id| !ids.contains(id)));
        self.sessions_watched = self.system.watch_sessions(&ids);
        // Asked for, watched or refused: asked again only when it changes, or the endpoints do.
        self.straight_watched(raised);
    }

    /// Watch who records from the input lane's cable ([`System::watch_recorders`]; module docs,
    /// "The microphone"): made anew after every read of the endpoints (`renew`), as the sessions
    /// are, and otherwise only when the cable changed, or the lane left it.
    fn watch_recorders(&mut self, renew: bool) {
        if !renew && self.input_capture() == self.recorders_watched.as_deref() {
            return;
        }
        let capture = self.input_capture().map(str::to_owned);
        self.system.watch_recorders(capture.as_deref());
        self.recorders_watched = capture;
    }

    /// The recording side of the cable the input lane stands on, while it is on and the power is:
    /// what a recorder of CrossFX's microphone records from.
    fn input_capture(&self) -> Option<&str> {
        let lane = &self.lanes.input;
        lane.virtual_device
            .as_ref()
            .filter(|_| lane.enabled && !lane.held)
            .and_then(|device| device.capture.as_deref())
    }

    /// Ask who records from the input lane's cable (module docs, "The microphone"). An answer that
    /// cannot be had counts as a recorder — a microphone open for nothing costs less than one
    /// missing from a call — and, the first time, has the endpoints read again, and the watch made
    /// anew with them: the audio service may have gone with it, and nothing else would notice
    /// while no stream runs.
    fn ask_recorders(&mut self, now: Instant) {
        let Some(capture) = self.input_capture().map(str::to_owned) else {
            return;
        };
        let heard = self.system.recorders(&capture);
        let recording = heard.active.unwrap_or(true);
        if heard.active.is_none() {
            if self.recorders.known {
                log::info!(
                    "input lane: who records from its cable cannot be told; its microphone stays \
                     open, and the endpoints are read again"
                );
                self.devices_dirty = true;
            }
        } else if recording != self.recorders.recording {
            log::info!(
                "input lane: {} records from its cable",
                if recording { "something" } else { "nothing" }
            );
        }
        self.recorders.known = heard.active.is_some();
        self.recorders.heard = heard.heard;
        if heard.pids != self.recorders.pids {
            // Other recorders: where they play is asked again (`endpoints::far_end`, rule 2).
            self.recorders.pids = heard.pids;
            self.far.calls_due = true;
        }
        self.recorders.next_check = Some(now + RECORDERS_CHECK);
        let awake = self.recorders.awake;
        self.recorders.set(awake, recording, now);
    }

    /// Have the input lane's rules run when its microphone's being open no longer matches whether
    /// it is wanted: a recorder came, or the last went and its moment is up.
    fn follow_recorders(&mut self, now: Instant) {
        let wanted = self.recorders.wanted(now);
        let lane = &mut self.lanes.input;
        if lane.enabled && ((wanted && lane.dormant) || (!wanted && lane.stream.is_some())) {
            lane.needs_rules = true;
        }
    }

    /// The device list, when something it is made of changed and it reads otherwise than the GUI
    /// was last told, or a virtual cable came or went: the list leaves out the one CrossFX would
    /// play through, and the GUI looks for a cable when it is told the list.
    fn publish_devices(&mut self) {
        if !self.list_dirty {
            return;
        }
        self.list_dirty = false;
        let devices = self.devices();
        let is_cable = |endpoint: &&endpoints::Endpoint| {
            endpoint
                .virtual_kind()
                .is_some_and(endpoints::VirtualKind::is_cable)
        };
        let mut cables: Vec<String> = self
            .endpoints
            .iter()
            .filter(is_cable)
            .map(|endpoint| endpoint.id.clone())
            .collect();
        cables.sort_unstable();
        if self.last_devices.as_ref() != Some(&devices) || self.last_cables != cables {
            self.last_cables = cables;
            self.last_devices = Some(devices.clone());
            self.notify(AudioToUi::Devices(devices));
        }
        let facts = self.input_facts();
        if facts != self.last_input_facts {
            self.last_input_facts.clone_from(&facts);
            self.notify(AudioToUi::InputDeviceFacts(facts));
        }
    }

    /// The input endpoints' real facts for the measurement refusals: Bluetooth and built-in
    /// array from the endpoint's bus and jack subtype, RAW support from its property store
    /// (`Some(false)` when the property is absent, e.g. Windows 10).
    fn input_facts(&mut self) -> Vec<crossfx_core::messages::InputDeviceFacts> {
        let mut described = Vec::new();
        for endpoint in self
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.direction == DeviceDirection::Input)
        {
            described.push((
                endpoint.label().to_owned(),
                endpoint.id.clone(),
                endpoint.is_bluetooth(),
                endpoint.is_built_in_array(),
                endpoint.virtual_kind().is_some(),
            ));
        }
        let mut facts: Vec<(String, crossfx_core::messages::InputDeviceFacts)> = described
            .into_iter()
            .map(|(label, id, bluetooth, built_in, virtual_node)| {
                let raw_supported = self.system.endpoint_raw_support(&id);
                (
                    label,
                    crossfx_core::messages::InputDeviceFacts {
                        node_name: id,
                        bluetooth,
                        built_in,
                        raw_supported,
                        echo_cancel: false,
                        virtual_node,
                    },
                )
            })
            .collect();
        facts.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.node_name.cmp(&b.1.node_name))
        });
        facts.into_iter().map(|(_, facts)| facts).collect()
    }

    /// Every [`SUPERVISOR_PERIOD`]: everything that is looked at whether or not anything said so.
    pub(crate) fn tick(&mut self, now: Instant) {
        self.last_now = now;
        if now >= self.next_original_check {
            self.check_original(now);
        }
        if now >= self.next_console_look && !self.system.console_watched() {
            // No session change is heard (the watch's window or its registration failed, e.g.
            // before Terminal Services is ready): the console rule is read on the 2 s beat instead,
            // so that a fast user switch still has the background session's lanes stand aside.
            self.next_console_look = now + ORIGINAL_EVERY;
            self.console_changed(now);
        }
        if self.endpoint_retry.is_some_and(|(_, due)| now >= due) {
            self.devices_dirty = true;
        }
        // A default that went to an endpoint not listed yet: read again until it is, or its wait
        // is up (`decide_default`).
        if self.endpoint_retry.is_none() && self.pending.iter().any(|(_, heard)| !heard.is_empty())
        {
            self.devices_dirty = true;
        }
        if let Some(since) = self.asleep_since
            && now.saturating_duration_since(since) >= SLEEP_LIMIT
        {
            log::warn!(
                "the system said it was going to sleep {SLEEP_LIMIT:?} ago and never said it woke; \
                 both lanes carry on as if it had"
            );
            self.wake_up(now);
        }
        if self.repair_due.is_some_and(|due| now >= due) {
            self.repair_due = None;
            self.repair_defaults();
        }
        if self.waiting_for_app.is_some_and(|until| now >= until) {
            // The app has had its moment and said nothing: a default found on a cable at the start
            // is Windows', as nothing says otherwise.
            self.waiting_for_app = None;
            self.placements_due = true;
            self.seed_from_record();
        }
        if matches!(self.one_shot, first_defaults::OneShot::Waiting(_)) {
            // The start-time one-shot waits for the hand-over: asked again on every beat.
            self.first_defaults(now);
            if !matches!(self.one_shot, first_defaults::OneShot::Waiting(_)) {
                self.mark_enabled_lanes();
            }
        }
        let known = !self.known_processors.is_empty()
            || !self.suspects.is_empty()
            || !self.declined.is_empty()
            || matches!(self.lanes.output.aside, Some(coexist::Aside::Processor(_)));
        if known && now >= self.next_processor_look {
            // Whether a known processor has come, whether a probable one goes on, and whether the
            // program stood aside for still runs and processes (§4.7, `coexist`); a new one shows
            // by its session on the FxSound device (`Event::Session`).
            self.next_processor_look = now + ORIGINAL_EVERY;
            self.look_for_processors(now);
        }
        self.look_for_browsers(now);
        // Who records from the input lane's cable: asked on every tick where its changes are not
        // heard, and otherwise every `RECORDERS_CHECK` — and a microphone kept open for a recorder
        // that has stopped is let go of once its moment is up (module docs, "The microphone").
        if self.input_capture().is_some() {
            if !self.recorders.heard || self.recorders.next_check.is_none_or(|due| now >= due) {
                self.ask_recorders(now);
            }
            self.follow_recorders(now);
        }
        for direction in DeviceDirection::ALL {
            if self
                .lanes
                .get(direction)
                .stream
                .as_ref()
                .is_some_and(|stream| stream.has_ended())
            {
                self.stream_ended(direction, now);
            }
            self.collect_left_behind(direction);
            self.lanes.get_mut(direction).forgive_if_stable(now);
            self.close_wake(direction, now);
            if self.preference.get_mut(direction).rested(now) {
                // A device that came back and did not open is tried again.
                let lane = self.lanes.get_mut(direction);
                lane.needs_rules |= lane.enabled;
            }
            self.settle_wake_mute(direction, now);
        }
        self.reconcile_input_chain();
        self.apply_idle_events();
        self.listen_to_real_output(now);
        self.read_lane_gain_again();
        self.tend_levelling(now);
        self.tend_probe(now);
        self.tend_measure(now);
        self.tend_levelled(now);
        self.read_effects(now);
        self.update_app_presets(now);
        self.settle(now);
        for direction in DeviceDirection::ALL {
            self.publish_lane(direction, now);
        }
        self.tend_microphone();
        self.publish_echo_findings(now);
        self.warn_of_one_headset_on_both_lanes();
    }

    // ---- the device rules --------------------------------------------------------------------

    /// The system's default of `direction` as the device rules take it (`devices::choose_device`,
    /// rules 2 and 6): the main role's default — or, where that is Windows' on a cable (module
    /// docs, "Whose default it is"), where the role was before Windows put it there, the default
    /// the user had. A cable just installed takes the lane's own endpoint's place as the default
    /// on a machine whose lane stands on it, and the device the user listened to is what the
    /// rules are to find.
    fn rules_default(&self, direction: DeviceDirection) -> Option<String> {
        let defaults = self.defaults.get(direction);
        let role = defaults.main_role()?;
        let id = defaults.get(role)?;
        if !self.windows_default(direction, role, id) {
            return Some(id.to_owned());
        }
        self.placed
            .get(direction)
            .get(role)
            .filter(|placed| placed.endpoint == id)
            .and_then(|placed| placed.before.clone())
    }

    /// The default the device rules start from, among `devices`.
    fn users_default(&self, direction: DeviceDirection, devices: &[DeviceInfo]) -> Option<String> {
        if self.is_blind(direction) {
            // Nothing says which device is the user's: the likeliest ([`likely`]).
            self.likeliest(direction, devices)
        } else {
            self.rules_default(direction)
        }
    }

    /// Ask the device rules for a lane's device, and remember what they saw.
    fn choose(&mut self, direction: DeviceDirection, ours: &str, now: Instant) -> Choice {
        let devices = self.device_infos();
        let current = self.users_default(direction, &devices);
        let selection = devices::choose_device(
            &devices,
            direction,
            ours,
            current.as_deref(),
            &self.lanes.get(direction).previous_names,
            self.memory.get(direction),
            self.preference.get(direction),
        );
        // What was there at this run, as the next one tells a device just added (rule 5, a
        // ranking's newcomer): every device offered, a cable the rules leave alone among them. One
        // the user chooses later — makes it the system's default, say, which a ranking leaves with
        // them — has been there all along, and is no newcomer to take the lane.
        let offered = self.offered_infos(|_| true);
        let seen = devices::candidates(&offered, direction, ours);
        let lane = self.lanes.get_mut(direction);
        let preference = self.preference.get_mut(direction);
        devices::note_away(
            preference,
            self.memory.get(direction),
            &seen,
            &lane.previous_names,
            now,
        );
        // A cable that is still there has not gone: a lane stands on it, or the user no longer
        // chooses it.
        preference.away.retain(|away| {
            !self
                .endpoints
                .iter()
                .any(|endpoint| endpoint.id == away.name && endpoint.virtual_kind().is_some())
        });
        lane.previous_names = seen.iter().map(|device| device.name.clone()).collect();
        Choice {
            selection,
            fresh_pick: std::mem::take(&mut preference.fresh_pick),
            start_over: std::mem::take(&mut preference.start_over),
        }
    }

    /// Give back what a run of the rules spent, for a run that made no stream of its choice.
    fn give_back_the_choice(
        &mut self,
        direction: DeviceDirection,
        selection: &Selection,
        fresh_pick: bool,
        start_over: bool,
    ) {
        if fresh_pick && selection.target == self.memory.get(direction).user_selected {
            self.preference.get_mut(direction).fresh_pick = true;
        }
        self.preference.get_mut(direction).start_over |= start_over;
    }

    /// Choose a lane's virtual device and its real device, and make sure its stream runs between
    /// the two — or that it does not, and why.
    fn apply_rules(&mut self, direction: DeviceDirection, now: Instant) {
        let lane = self.lanes.get_mut(direction);
        lane.needs_rules = false;
        if !lane.enabled {
            return;
        }
        if direction == DeviceDirection::Output && self.apo_effective() {
            // APO mode has no virtual output lane: no stream, no error, the real endpoint as the
            // target for the far end (TECH-10). The APO writer engages in `sync_apo`.
            self.apply_apo_output_rules(now);
            return;
        }
        if direction == DeviceDirection::Input && self.input_uses_capture_rules() {
            // The capture microphone path (or its set-up target): no virtual input lane, no
            // stream and no error, whatever the output mode; the capture writer engages in
            // `sync_capture`. The cable path falls through to the lane rules below.
            self.apply_apo_input_rules(now);
            return;
        }
        if direction == DeviceDirection::Output && self.apo_disengage_pending.is_some() {
            // Leaving APO for a lane: do not start the virtual stream until the effect has
            // acknowledged the disengaged blob or the bounded wait is up (TECH-11).
            self.lanes.output.needs_rules = true;
            return;
        }
        // Asleep, or with no list of endpoints to choose
        // among — the audio service gone, and the engine reading them again with the backoff: a
        // list from before it went, or none, would have the lane report a device missing that
        // is not (the service's error is the one the GUI has had).
        // Or, the output lane, while the start-time one-shot waits for the hand-over (§4.5 rule 1):
        // what it puts back is decided before the lane claims anything.
        let one_shot_waits = direction == DeviceDirection::Output
            && matches!(self.one_shot, first_defaults::OneShot::Waiting(_));
        if self.asleep_since.is_some() || self.endpoint_retry.is_some() || one_shot_waits {
            self.lanes.get_mut(direction).needs_rules = true;
            return;
        }
        // The console rule decides first (the driver design §4.7, [`coexist`]): outside the console
        // session nothing is claimed or played, whatever the lane would stand on.
        if self.stand_aside_for_the_console(direction) {
            self.lanes.get_mut(direction).waiting = false;
            return;
        }
        // Then the waits for a device that went, at sleep or with its monitor ([`returns`]): asked
        // again on the next beat.
        let waits = self.waits_for_a_device(direction, now);
        let lane = self.lanes.get_mut(direction);
        lane.waiting = waits;
        if waits {
            lane.needs_rules = true;
            return;
        }

        let input_on = self
            .lanes
            .input
            .virtual_device
            .as_ref()
            .map(|device| device.render.as_str());
        let plan = endpoints::plan(
            &self.endpoints,
            self.output_kinds(),
            self.lanes.output.enabled,
            input_on,
            |id| self.in_users_use(id),
        );
        let Some(virtual_device) = plan.get(direction).cloned() else {
            self.stop_lane(direction, Stop::HandBack);
            let lane = self.lanes.get_mut(direction);
            lane.target = None;
            lane.held = false;
            lane.dormant = false;
            if lane.virtual_device.take().is_some() {
                // Its cable is a device again.
                self.list_dirty = true;
            }
            self.report_error(
                direction,
                match direction {
                    DeviceDirection::Output => AudioError::NoVirtualDevice,
                    // There is a cable, the user's: they need to know to free it, not to install one.
                    DeviceDirection::Input if plan.input_in_use => {
                        AudioError::VirtualInputDeviceInUse
                    }
                    DeviceDirection::Input => AudioError::NoVirtualInputDevice,
                },
            );
            return;
        };
        if direction == DeviceDirection::Output && self.input_stands_on(&virtual_device.render) {
            // The microphone's cable is the speakers' now — the speakers' lane switched on, or the
            // device it stood on gone. The input lane leaves it first: it hands its recording
            // default back, plays on into the cable while the recorders move, and stops — all
            // before this lane's loopback captures whatever plays into the cable, and claims it,
            // which would otherwise play the microphone out of the speakers until the input lane's
            // own rules ran.
            self.apply_rules(DeviceDirection::Input, now);
            if self.input_stands_on(&virtual_device.render) {
                // Its rules are waiting for something: it stops all the same, and they run later.
                self.stop_lane(DeviceDirection::Input, Stop::HandBack);
                self.lanes.input.needs_rules = self.lanes.input.enabled;
            }
        }
        // Another device is other endpoints: a name is not an identity. "FxSound Speakers" renamed
        // in the Sound control panel is the same endpoint under another friendly name, and the
        // claim on it — the roles the user yielded with it — stands.
        if self
            .lanes
            .get(direction)
            .virtual_device
            .as_ref()
            .is_some_and(|device| {
                device.render != virtual_device.render || device.capture != virtual_device.capture
            })
        {
            // Another virtual device: what the lane holds on the old one goes back first.
            log::info!(
                "{} lane: now on the virtual device {}",
                direction.key(),
                virtual_device.name
            );
            self.stop_lane(direction, Stop::HandBack);
            // A stand-aside for another program was for the device the lane leaves: the fight and
            // the processor were on it (§4.7, `coexist`). The new one is looked at afresh, and a
            // program stood aside for may be asked about again there.
            if direction == DeviceDirection::Output {
                self.drop_step_aside("the device it was for is gone");
            }
            let lane = self.lanes.get_mut(direction);
            lane.fights.clear();
            if let Some(aside) = lane.aside.take() {
                log::info!(
                    "{} lane: the stand-aside ({aside:?}) ends with the device it was for",
                    direction.key()
                );
            }
        } else if let Some(device) = self.lanes.get(direction).virtual_device.as_ref()
            && device.name != virtual_device.name
        {
            log::info!(
                "{} lane: the virtual device {} is called {} now",
                direction.key(),
                device.name,
                virtual_device.name
            );
        }
        let lane = self.lanes.get_mut(direction);
        if lane.virtual_device.as_ref() != Some(&virtual_device) {
            // What the lists offer changed with what the lane stands on.
            self.list_dirty = true;
        }
        lane.virtual_device = Some(virtual_device.clone());

        let ours = virtual_device
            .default_endpoint(direction)
            .unwrap_or(&virtual_device.render)
            .to_owned();
        let Choice {
            selection,
            fresh_pick,
            start_over,
        } = self.choose(direction, &ours, now);
        let selection = match selection {
            Ok(selection) => selection,
            Err(error) => {
                // No device to play to or record from: whatever the lane holds goes back. A
                // stand-aside for a program holds for as long as the program runs, a device or none
                // (the owner's answer of 2026-12-16); whether it has closed is looked at all the
                // same (`coexist`).
                self.stop_lane(direction, Stop::HandBack);
                let lane = self.lanes.get_mut(direction);
                lane.target = None;
                lane.held = false;
                lane.dormant = false;
                self.report_error(direction, error);
                return;
            }
        };

        let original = direction == DeviceDirection::Output && self.original.is_some();
        let lane = self.lanes.get_mut(direction);
        lane.target = Some(selection.target.clone());
        if direction == DeviceDirection::Output {
            // Design §2.1 rule 5: kept whenever the output lane targets a device, whether or not
            // the microphone runs, for a detach to leave the echo canceller its last device.
            self.far.last_output = Some(selection.target.clone());
        }
        let lane = self.lanes.get_mut(direction);
        if original || !lane.want_default {
            // On the device, playing nothing: the original FxSound has the virtual device, which
            // is left to it; or the power is off, and the sound goes straight to the device.
            self.stop_lane(
                direction,
                if original {
                    Stop::Abandon
                } else {
                    Stop::HandBack
                },
            );
            let lane = self.lanes.get_mut(direction);
            lane.held = true;
            lane.dormant = false;
            self.commit(direction, &selection);
            return;
        }
        // Another session is the console's, or another program processes the FxSound device: on
        // the device, playing nothing (the driver design §4.7, [`coexist`]).
        if self.stand_aside(direction, &selection) {
            return;
        }
        self.lanes.get_mut(direction).held = false;
        // The previous console session's lane lets go of the device first, for 2 s at most.
        if !self.hand_over(direction, &virtual_device.render, now) {
            self.give_back_the_choice(direction, &selection, fresh_pick, start_over);
            return;
        }
        if self.stays_latched(direction, &virtual_device.render, &selection.target) {
            // Another application holds one of the plan's endpoints exclusively: no attempt, and
            // nothing claimed, until something changes (`Latch`).
            self.give_back_the_choice(direction, &selection, fresh_pick, start_over);
            return;
        }
        if direction == DeviceDirection::Input {
            // Who records from this cable, asked now: whether the microphone opens is decided on
            // it, and an answer from another cable, or from before the change that runs these
            // rules, would be no answer (module docs, "The microphone").
            self.watch_recorders(false);
            self.ask_recorders(now);
        }
        if direction == DeviceDirection::Input && !self.recorders.wanted(now) {
            // Nobody records from the cable and the app does not hold the microphone awake: it
            // stays closed — its light off, a Bluetooth headset left in its music profile, the
            // chain idle — while the recording default stays on the cable, where a recorder that
            // starts finds it, and is heard (`Event::Session`). The lane is where it should be:
            // what it reported before, and the backoff it served, are over.
            self.stop_lane(direction, Stop::Keep);
            let lane = self.lanes.get_mut(direction);
            lane.dormant = true;
            lane.attempts = 0;
            lane.last_error = None;
            if lane.claim.is_none() || lane.reclaim {
                self.claim(direction);
            }
            self.commit(direction, &selection);
            self.disconnected = false;
            return;
        }
        self.lanes.get_mut(direction).dormant = false;

        if direction == DeviceDirection::Input {
            // The far device as things stand now: the recorders were asked just above.
            self.choose_far(now);
        }
        let plan = match direction {
            DeviceDirection::Output => StreamPlan {
                direction,
                capture: virtual_device.render.clone(),
                render: selection.target.clone(),
                generation: 0,
                echo: None,
                pc_mix: None,
                capture_only: false,
                raw_override: None,
            },
            DeviceDirection::Input => {
                let echo = self.held_echo_plan(&selection.target, &virtual_device.render, now);
                StreamPlan {
                    direction,
                    capture: selection.target.clone(),
                    render: virtual_device.render.clone(),
                    generation: 0,
                    echo,
                    pc_mix: self.pc_mix_plan(),
                    capture_only: false,
                    raw_override: None,
                }
            }
        };
        let running = self
            .lanes
            .get(direction)
            .stream
            .as_ref()
            .is_some_and(|stream| {
                stream.plan().capture == plan.capture
                    && stream.plan().render == plan.render
                    && stream.plan().echo == plan.echo
                    && stream.plan().pc_mix == plan.pc_mix
            });
        if running {
            // Where it should be. A pick the lane follows is taken back: the desktop picked the
            // device it plays to already. Nothing else is: a role the user moved and the lane
            // does not follow stays theirs (`default_changed`).
            let lane = self.lanes.get(direction);
            if lane.claim.is_none() || lane.reclaim {
                self.claim(direction);
            }
            return;
        }

        if direction == DeviceDirection::Output {
            self.cut_levelling_short();
            self.remember_lane_level();
            self.leave_levelled(Some(&plan.render));
        }
        // Another device: the old stream fades out, the default stays where it is.
        self.stop_lane(direction, Stop::Keep);
        let lane = self.lanes.get(direction);
        if lane.dsp.is_none() && lane.left_behind.is_some() {
            // The DSP is on a thread still stuck in WASAPI; the rules run again once it is back
            // (`collect_left_behind`). Meanwhile nothing plays through the virtual device: the
            // default goes back to a real device, as on a hand-back, and the user is told.
            if direction == DeviceDirection::Output {
                self.leave_levelled(None);
                self.sound_goes_straight();
            }
            self.release(direction);
            self.report_error(direction, AudioError::DeviceUnavailable);
            self.give_back_the_choice(direction, &selection, fresh_pick, start_over);
            return;
        }
        match self.start_stream(direction, plan, now) {
            Ok(()) => {
                // Claim before committing, as on Linux: the claim notes the default from before
                // CrossFX, which the commit only fills when it is still empty.
                self.claim(direction);
                self.commit(direction, &selection);
                self.disconnected = false;
            }
            Err(error) => {
                let held = match error {
                    AudioError::VirtualDeviceInExclusiveUse => Some(&virtual_device.render),
                    AudioError::DeviceInExclusiveUse => Some(&selection.target),
                    _ => None,
                };
                if let Some(held) = held {
                    let latch = Latch {
                        held: held.clone(),
                        virtual_endpoint: virtual_device.render.clone(),
                        target: selection.target.clone(),
                        default_moved: false,
                    };
                    self.latch(direction, latch, error, now);
                } else if !fresh_pick
                    && self.stays_after_refusal(direction, &selection, &error, now)
                {
                    self.give_back_the_choice(direction, &selection, fresh_pick, start_over);
                    self.apply_rules(direction, now);
                    return;
                } else {
                    if self.is_dying(direction, &selection.target, &error) {
                        // A monitor on its way out, or back: still listed, not to be opened.
                        self.devices_dirty = true;
                        self.lanes.get_mut(direction).waiting = true;
                    } else {
                        self.report_error(direction, error);
                    }
                    self.lanes.get_mut(direction).retry_later(now);
                }
                self.give_back_the_choice(direction, &selection, fresh_pick, start_over);
            }
        }
    }

    // ---- the exclusive-mode back-off (the driver design §4.6) ---------------------------------

    /// Latch `direction`'s lane on `latch`: another application holds one of its endpoints in
    /// exclusive mode. The lane stops, gives its default back to the real device — so that other
    /// programs keep their sound, unprocessed — reports `error` once and is not retried on a
    /// timer: it waits until something clears the latch ([`Latch`]).
    fn latch(&mut self, direction: DeviceDirection, latch: Latch, error: AudioError, now: Instant) {
        log::warn!(
            "{} lane: {} is held in exclusive mode by another application: the lane stops, gives \
             the default back and waits for a change",
            direction.key(),
            latch.held
        );
        self.stop_lane(direction, Stop::HandBack);
        // The notice names the device held and, for the output lane's virtual device (N1), the
        // real one the sound went back to (the driver design rev 2 §4.9).
        let device = self.known_name(&latch.held);
        let given_back_to = (direction == DeviceDirection::Output
            && matches!(error, AudioError::VirtualDeviceInExclusiveUse))
        .then(|| self.known_name(&latch.target))
        .flatten();
        let lane = self.lanes.get_mut(direction);
        lane.exclusive = Some(latch);
        // No backoff: the attempt a clear allows is made at once.
        lane.attempts = 0;
        lane.next_attempt = now;
        self.report_error_about(direction, error, Some((device, given_back_to, None)));
    }

    /// Clear `direction`'s latch, if it has one, for `why`: the lane's rules make one attempt.
    fn clear_latch(&mut self, direction: DeviceDirection, why: &str) {
        let lane = self.lanes.get_mut(direction);
        if let Some(latch) = lane.exclusive.take() {
            log::info!(
                "{} lane: {why}: one attempt on {}, held exclusively before",
                direction.key(),
                latch.held
            );
            lane.needs_rules = lane.enabled;
        }
        // The fight guard's stand-aside ends with the same word of the user's (§4.7, `coexist`).
        if lane.aside == Some(coexist::Aside::Fight) {
            log::info!(
                "{} lane: {why}: CrossFX takes the FxSound device again",
                direction.key()
            );
            lane.aside = None;
            lane.needs_rules = lane.enabled;
        }
    }

    /// Whether `direction`'s lane stays latched on the plan its rules give now — `virtual_endpoint`
    /// to `target` — or, when that plan differs from the one it was refused on, its one attempt
    /// may be made (the latch cleared).
    fn stays_latched(
        &mut self,
        direction: DeviceDirection,
        virtual_endpoint: &str,
        target: &str,
    ) -> bool {
        let Some(latch) = self.lanes.get_mut(direction).exclusive.as_mut() else {
            return false;
        };
        let holds_it = latch.held == virtual_endpoint || latch.held == target;
        let same = latch.virtual_endpoint == virtual_endpoint && latch.target == target;
        if same || (holds_it && !latch.default_moved) {
            // The plan it was refused on; or the rules moved the lane by themselves — a device
            // plugged in, say — onto a plan that still has the held endpoint: no attempt for that
            // (the driver design §4.6, item 4). The latch keeps the plan it was refused on, so
            // that the device the lane was going to play to, unplugged again, clears nothing.
            latch.default_moved = false;
            return true;
        }
        let why = if holds_it {
            "a default change moved the lane's plan"
        } else {
            "the lane's plan no longer has the held endpoint"
        };
        self.clear_latch(direction, why);
        false
    }

    /// Clear each latch whose held endpoint or real device changed between the endpoint list
    /// `before` and the one just read — removed, arriving again, or changing what its store says.
    /// Any other device event clears nothing: a Bluetooth headset connecting, a monitor going to
    /// sleep, a USB microphone plugged in.
    fn clear_latches_on_change(&mut self, before: &[Endpoint]) {
        for direction in DeviceDirection::ALL {
            let Some(latch) = self.lanes.get(direction).exclusive.as_ref() else {
                continue;
            };
            let changed = |id: &str| {
                before.iter().find(|endpoint| endpoint.id == id)
                    != self.endpoints.iter().find(|endpoint| endpoint.id == id)
            };
            if changed(&latch.held) || changed(&latch.target) {
                self.clear_latch(direction, "its held endpoint or its device changed");
            }
        }
    }

    /// One of `direction`'s own sessions — stream `generation`'s, on `endpoint` — was taken over by
    /// an exclusive-mode client while it ran: latched as a refused open is, unless the event is
    /// stale (an older stream's) or the lane is latched already.
    fn exclusive_override(
        &mut self,
        direction: DeviceDirection,
        generation: u64,
        endpoint: &str,
        now: Instant,
    ) {
        let lane = self.lanes.get(direction);
        if lane.exclusive.is_some() || lane.generation != generation {
            return;
        }
        let (Some(device), Some(target)) = (lane.virtual_device.as_ref(), lane.target.as_ref())
        else {
            return;
        };
        let virtual_endpoint = device.render.clone();
        let target = target.clone();
        let error = if endpoint == virtual_endpoint || device.capture.as_deref() == Some(endpoint) {
            AudioError::VirtualDeviceInExclusiveUse
        } else if endpoint == target {
            AudioError::DeviceInExclusiveUse
        } else {
            return;
        };
        let latch = Latch {
            held: endpoint.to_owned(),
            virtual_endpoint,
            target,
            default_moved: false,
        };
        self.latch(direction, latch, error, now);
    }

    /// The echo canceller the microphone's next stream runs, and where its far end comes from:
    /// `None` while echo cancellation is off or no far device is known — the far device as
    /// [`Self::choose_far`] last chose it ([`endpoints::far_end`]).
    fn echo_plan(&self) -> Option<EchoPlan> {
        if !self.echo_cancel {
            return None;
        }
        let far = self.far.choice.id()?.to_owned();
        let headphones = self
            .echo_listening
            .in_headphones(self.says_headphones(&far));
        Some(EchoPlan { far, headphones })
    }

    /// Whether Windows says that the playback endpoint `id` is headphones or a headset.
    fn says_headphones(&self, id: &str) -> bool {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.id == id)
            .is_some_and(|endpoint| {
                matches!(
                    endpoint.form_factor(),
                    crate::FormFactor::Headphones | crate::FormFactor::Headset
                )
            })
    }

    /// Whether the microphone effect's canceller is to count on headphones. Windows gives it its
    /// reference from one of the two default playback devices and does not say beforehand which:
    /// "Automatic" takes headphones only where both are.
    fn effect_in_headphones(&self) -> bool {
        let defaults = self.defaults.get(DeviceDirection::Output);
        let both = [Role::Console, Role::Communications]
            .into_iter()
            .all(|role| {
                defaults
                    .get(role)
                    .is_some_and(|id| self.says_headphones(id))
            });
        self.echo_listening.in_headphones(both)
    }

    /// The echo canceller the input lane's rules give a microphone stream on `capture` and
    /// `render`: the current choice ([`Self::echo_plan`]) for a stream that starts — none runs, or
    /// the one that runs is on other devices, and starts again anyway — and while echo
    /// cancellation is off; for the stream that runs there, the far device it runs with until
    /// another one has been chosen for [`echo::FAR_CHANGE_HOLD`] ([`echo::FarEnd::holds`]).
    fn held_echo_plan(&mut self, capture: &str, render: &str, now: Instant) -> Option<EchoPlan> {
        let wanted = self.echo_plan();
        let running = match self.lanes.input.stream.as_ref() {
            Some(stream)
                if self.echo_cancel
                    && stream.plan().capture == capture
                    && stream.plan().render == render =>
            {
                stream.plan().echo.clone()
            }
            _ => {
                self.far.change = None;
                return wanted;
            }
        };
        let far = |plan: &Option<EchoPlan>| plan.as_ref().map(|plan| plan.far.clone());
        let (from, to) = (far(&running), far(&wanted));
        if self.far.holds(from.as_deref(), to.as_deref(), now) {
            running
        } else {
            wanted
        }
    }

    /// Choose the echo canceller's far device ([`endpoints::far_end`]) from what is known now —
    /// asking where the cable's recorders play first, when that is due ([`echo::CALLS_CHECK`]).
    fn choose_far(&mut self, now: Instant) {
        if let Some(target) = self.lanes.output.target.as_ref()
            && self.far.last_output.as_ref() != Some(target)
        {
            self.far.last_output = Some(target.clone());
        }
        if self.far.calls_due || self.far.next_calls.is_some_and(|due| now >= due) {
            self.far.calls_due = false;
            self.far.next_calls = Some(now + echo::CALLS_CHECK);
            self.far.calls = self.call_devices();
        }
        let defaults = self.defaults.get(DeviceDirection::Output);
        let facts = endpoints::FarFacts {
            pick: self.far.pick.as_deref(),
            calls: &self.far.calls,
            output: self.lanes.output.target.as_deref(),
            communications: defaults.get(Role::Communications),
            console: defaults.get(Role::Console),
            last_output: self.far.last_output.as_deref(),
        };
        let mut choice = endpoints::far_end(&self.endpoints, &facts);
        let heard = matches!(
            choice,
            endpoints::FarChoice::Device {
                rule: endpoints::FarRule::Pick | endpoints::FarRule::CallApplication,
                ..
            } | endpoints::FarChoice::Nothing { ambiguous: true }
        );
        let running = self.lanes.input.stream.as_ref();
        if self.lanes.output.waiting
            && !heard
            && let Some(far) = running.and_then(|stream| stream.plan().echo.as_ref())
            && Some(&far.far) == self.lanes.output.target.as_ref()
        {
            // The speakers' lane waits, silent, for this very device ([`returns`]): the microphone
            // is not restarted for another one and back.
            choice = endpoints::FarChoice::Device {
                id: far.far.clone(),
                rule: endpoints::FarRule::OutputLane,
            };
        }
        if choice != self.far.choice {
            match &choice {
                endpoints::FarChoice::Device { id, rule } => log::info!(
                    "input lane: the echo canceller's far end is {} ({})",
                    self.label_of(id),
                    rule.key()
                ),
                endpoints::FarChoice::Nothing { ambiguous: true } => log::info!(
                    "input lane: the call application plays to several devices and nothing tells \
                     which one is heard: no far end for the echo canceller until one is picked \
                     under Echo reference"
                ),
                endpoints::FarChoice::Nothing { ambiguous: false } => {
                    log::info!("input lane: no device to take the echo canceller's far end from");
                }
            }
            self.far.choice = choice;
        }
    }

    /// The real playback endpoints a process that records from the input lane's cable plays to
    /// now: where the call application's sound is ([`endpoints::far_end`], rule 2). Asked only
    /// while something records.
    fn call_devices(&mut self) -> Vec<String> {
        if self.recorders.pids.is_empty() {
            return Vec::new();
        }
        let real: Vec<String> = self
            .endpoints
            .iter()
            .filter(|endpoint| {
                endpoint.direction == DeviceDirection::Output && endpoint.virtual_kind().is_none()
            })
            .map(|endpoint| endpoint.id.clone())
            .collect();
        let mut calls = Vec::new();
        for id in real {
            let playing = self.system.playing(&id);
            if playing.iter().any(|pid| self.recorders.pids.contains(pid)) {
                calls.push(id);
            }
        }
        calls
    }

    /// The name an endpoint is shown by, or its ID when it is not listed.
    fn label_of(&self, id: &str) -> String {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.id == id)
            .map_or_else(|| id.to_owned(), |endpoint| endpoint.label().to_owned())
    }

    /// The stream of the input lane that processes the microphone, if one runs: the one that the
    /// echo canceller and the PC's sound belong to. Not the calibration's measurement
    /// (`StreamPlan::capture_only`), which has neither whatever the settings say, and which a rule
    /// that compared the two would restart at every beat (`capture_mode` begins and ends it).
    fn microphones_own_stream(&self) -> Option<&dyn LaneStream> {
        self.lanes
            .input
            .stream
            .as_deref()
            .filter(|stream| !stream.plan().capture_only)
    }

    /// Echo cancellation was switched on or off: a microphone stream running with the other
    /// setting is restarted with this one (`super::stream::EchoPlan`: never switched inside
    /// the stream's loop). The cable's recorders record on through the gap.
    fn set_echo_cancel(&mut self, want: bool, now: Instant) {
        if self.echo_cancel == want {
            return;
        }
        self.echo_cancel = want;
        self.choose_far(now);
        let running = self
            .microphones_own_stream()
            .is_some_and(|stream| stream.plan().echo != self.echo_plan());
        if running {
            self.restart_microphone();
        }
    }

    /// The PC sound mixed into the microphone, when the setting is on: which playback endpoint
    /// the capture thread taps to find the programs that play there.
    fn pc_mix_plan(&self) -> Option<PcMixPlan> {
        if !self.pc_sound_in_mic {
            return None;
        }
        Some(PcMixPlan {
            tap: self.pc_tap_endpoint().unwrap_or_default(),
        })
    }

    /// The playback endpoint whose sound is "the PC's sound": what the output lane loops back
    /// while it runs (the virtual device programs play into), the real endpoint the APO effect
    /// runs on, the FxSound device while the original holds it, and otherwise the default
    /// playback device.
    fn pc_tap_endpoint(&self) -> Option<String> {
        if let Some(stream) = self.lanes.output.stream.as_ref() {
            return Some(stream.plan().capture.clone());
        }
        if self.apo_effective() {
            return self.lanes.output.target.clone();
        }
        if self.lanes.output.enabled
            && self.original.is_some()
            && let Some(device) = self.lanes.output.virtual_device.as_ref()
        {
            return Some(device.render.clone());
        }
        let defaults = self.defaults.get(DeviceDirection::Output);
        defaults
            .main_role()
            .and_then(|role| defaults.get(role).map(str::to_owned))
            .or_else(|| self.lanes.output.target.clone())
    }

    fn set_pc_sound_in_mic(&mut self, want: bool, now: Instant) {
        if self.pc_sound_in_mic != want {
            log::info!(
                "input lane: the PC's sound {} mixed into the microphone",
                if want { "is" } else { "is no longer" }
            );
        }
        self.pc_sound_in_mic = want;
        self.resolve_capture_path(now);
        if self.lanes.input.needs_rules && self.lanes.input.enabled {
            self.apply_rules(DeviceDirection::Input, now);
        }
        self.sync_capture(now);
        let wanted = self.pc_mix_plan();
        if self
            .microphones_own_stream()
            .is_some_and(|stream| stream.plan().pc_mix != wanted)
        {
            self.restart_microphone();
        }
        self.tell_pc_sound();
    }

    /// Restart the microphone's stream when the PC-sound tap changed under it (another output
    /// mode or device while the setting is on): its plan carries the tap.
    fn follow_pc_mix(&mut self, _now: Instant) {
        let wanted = self.pc_mix_plan();
        let running = match self.microphones_own_stream() {
            Some(stream) => stream.plan().pc_mix != wanted,
            None => false,
        };
        if running {
            log::info!(
                "input lane: the microphone's stream restarts for the PC sound tap {}",
                wanted.as_ref().map_or("off", |plan| plan.tap.as_str())
            );
            self.restart_microphone();
        }
    }

    /// Whether the PC's sound is being mixed into the processed microphone, with the short
    /// reason key when it is not.
    fn pc_sound_report(&self) -> (bool, String) {
        if !self.pc_sound_in_mic {
            return (false, String::new());
        }
        let Some(stream) = self.lanes.input.stream.as_ref() else {
            return (false, "microphone_off".to_owned());
        };
        if stream.plan().pc_mix.is_none() {
            return (false, "microphone_off".to_owned());
        }
        let state = stream.shared().pc_state();
        (state.running(), state.detail().to_owned())
    }

    /// Tell the GUI where the PC sound mixing stands, when that changed. Off from the start and
    /// never asked for, it says nothing at all: no message for a setting the engine has not seen
    /// (the app starts it with `pc_sound_in_mic` off by default).
    fn tell_pc_sound(&mut self) {
        if !self.pc_sound_in_mic && self.pc_sound_told.is_none() {
            return;
        }
        let report = self.pc_sound_report();
        if self.pc_sound_told.as_ref() != Some(&report) {
            self.pc_sound_told = Some(report.clone());
            self.notify(AudioToUi::PcSoundInMic {
                running: report.0,
                detail: report.1,
            });
        }
    }

    /// Stop the microphone's stream, the defaults kept, for the input lane's rules to start it
    /// again with the plan they make now: the far end's loopback opened and the canceller built
    /// before its loop (`super::stream`). The cable's recorders record on through the gap.
    fn restart_microphone(&mut self) {
        self.far.running_since = None;
        self.stop_lane(DeviceDirection::Input, Stop::Keep);
        self.lanes.input.needs_rules = self.lanes.input.enabled;
    }

    /// Follow the echo canceller's far device while the microphone's stream runs with it on
    /// ([`echo`]): restart the stream when the device chosen is another than the one it runs
    /// with and has been chosen for [`echo::FAR_CHANGE_HOLD`] — until then nothing restarts and
    /// nothing is probed, and a choice back to the running device ends the wait; and when its far
    /// device could not be had — held in exclusive mode, gone, failed — try it on the backoff by
    /// opening and closing a loopback of it here, restarting the stream only once that succeeds.
    /// A far device gone has the endpoints read again: it may have been unplugged, and another one
    /// is chosen.
    fn follow_far_end(&mut self, now: Instant) {
        let Some(stream) = self.microphones_own_stream() else {
            self.far.waiting_since = None;
            self.far.next_probe = None;
            self.far.running_since = None;
            self.far.change = None;
            return;
        };
        if !self.echo_cancel {
            return;
        }
        let state = stream.shared().echo_state();
        let running = stream.plan().echo.clone();
        self.choose_far(now);
        let wanted = self.echo_plan();
        let far = |plan: &Option<EchoPlan>| plan.as_ref().map(|plan| plan.far.clone());
        let (from, to) = (far(&running), far(&wanted));
        if self.far.holds(from.as_deref(), to.as_deref(), now) {
            // Another far device, chosen less than the hold ago (Q3-F10): the stream runs on as it
            // is, and the next settle looks again.
            return;
        }
        if running != wanted {
            log::info!(
                "input lane: the microphone's stream restarts with the echo canceller's far end \
                 {}",
                wanted
                    .as_ref()
                    .map_or_else(|| "none".to_owned(), |plan| self.label_of(&plan.far))
            );
            self.far.next_probe = None;
            self.restart_microphone();
            return;
        }
        let Some(plan) = running else {
            self.far.waiting_since = None;
            return;
        };
        if !echo::waits_for_far(state) {
            self.far.waiting_since = None;
            self.far.next_probe = None;
            if state == stream::EchoState::Running {
                // Forgiven only once it has held (`echo::FAR_STABLE`): a loopback that fails
                // again a moment after each restart is retried on the growing backoff.
                let since = *self.far.running_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= echo::FAR_STABLE {
                    self.far.attempts = 0;
                }
            } else {
                self.far.running_since = None;
            }
            return;
        }
        self.far.running_since = None;
        if self.far.waiting_since.is_none() {
            self.far.waiting_since = Some(now);
            if state == stream::EchoState::FarGone {
                // Unplugged, perhaps: the endpoints read again, and the far device chosen anew.
                self.devices_dirty = true;
            }
        }
        let due = *self
            .far
            .next_probe
            .get_or_insert_with(|| now + backoff(self.far.attempts));
        if now < due {
            return;
        }
        self.far.attempts = self.far.attempts.saturating_add(1);
        self.far.next_probe = Some(now + backoff(self.far.attempts));
        match self.system.probe_far_end(&plan.far) {
            Ok(()) => {
                log::info!(
                    "input lane: {} can be looped back again; the microphone's stream restarts \
                     with it",
                    self.label_of(&plan.far)
                );
                // A loopback that went under the stream: the next canceller on the same device
                // starts from the new streams' hint, not from what this one learnt (Q3-F3).
                self.far.forget_learnt |= echo::lost_its_loopback(state);
                self.restart_microphone();
            }
            Err(refused) => log::debug!(
                "input lane: {} still cannot be looped back ({refused:?})",
                self.label_of(&plan.far)
            ),
        }
    }

    /// Where echo cancellation stands, as the GUI is told it ([`echo::report`]).
    fn echo_report(&self, now: Instant) -> (bool, String) {
        let effect = self.capture_effect_at_work();
        let microphone = match self.lanes.input.stream.as_ref() {
            None if effect.is_some_and(|heartbeat| heartbeat.echo_cancel) => {
                echo::Microphone::Cancelling(stream::EchoState::Running)
            }
            None => echo::Microphone::Closed,
            Some(stream) if stream.plan().echo.is_none() => echo::Microphone::Plain,
            Some(stream) => echo::Microphone::Cancelling(stream.shared().echo_state()),
        };
        let overdue = self
            .far
            .waiting_since
            .is_some_and(|since| now.saturating_duration_since(since) >= echo::SPEAKERS_GRACE);
        echo::report(self.echo_cancel, microphone, &self.far.choice, overdue)
    }

    /// Tell the GUI where echo cancellation stands, when that changed.
    fn tell_echo(&mut self, now: Instant) {
        let report = self.echo_report(now);
        if let Some((running, detail)) = self.far.news(report) {
            self.notify(AudioToUi::EchoCancel { running, detail });
        }
    }

    /// What the running canceller and the lane's presence test found
    /// ([`AudioToUi::EchoCancelStats`]), at most every [`echo::STATS_EVERY`] while it runs.
    fn publish_echo_findings(&mut self, now: Instant) {
        let Some(stream) = self.lanes.input.stream.as_ref() else {
            self.far.stats_at = None;
            return;
        };
        let Some(plan) = stream.plan().echo.as_ref() else {
            return;
        };
        if stream.shared().echo_state() != stream::EchoState::Running
            || self
                .far
                .stats_at
                .is_some_and(|at| now.saturating_duration_since(at) < echo::STATS_EVERY)
        {
            return;
        }
        let Some(mut findings) = stream.shared().far.findings() else {
            return;
        };
        findings.far_end = self.label_of(&plan.far);
        if let endpoints::FarChoice::Device { id, rule } = &self.far.choice
            && *id == plan.far
        {
            rule.key().clone_into(&mut findings.far_end_from);
        }
        self.far.stats_at = Some(now);
        self.notify(AudioToUi::EchoCancelStats(findings));
    }

    /// Whether the input lane plays into, or holds the default of, the cable whose playback side
    /// is `render` — that playback endpoint, or another into the same recording side, as VB-CABLE's
    /// "CABLE In 16ch" is beside "CABLE Input" (`endpoints::plan`, the shared-twin guard).
    fn input_stands_on(&self, render: &str) -> bool {
        let twin = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.id == render)
            .and_then(|endpoint| endpoints::capture_twin(endpoint, &self.endpoints))
            .map(|twin| twin.id.as_str());
        let lane = &self.lanes.input;
        lane.virtual_device.as_ref().is_some_and(|device| {
            device.render == render || (twin.is_some() && device.capture.as_deref() == twin)
        }) && (lane.stream.is_some() || lane.claim.is_some())
    }

    /// Start a lane's stream on `plan`'s devices.
    fn start_stream(
        &mut self,
        direction: DeviceDirection,
        mut plan: StreamPlan,
        now: Instant,
    ) -> Result<(), AudioError> {
        let Some(mut dsp) = self.lanes.get_mut(direction).dsp.take() else {
            return Err(AudioError::WindowsAudioUnavailable(
                "the lane's DSP has not come back from its last stream".to_owned(),
            ));
        };
        // Here, where building it is allowed: the voice chain the preset named while the lane was
        // off.
        if let Some(input) = dsp.as_input_mut()
            && self.input_spec_pending
        {
            input.set_spec(self.input_spec);
            self.input_spec_pending = false;
        }
        // A new device starts from a clean chain: the last device's filter history, reverb tail
        // and leveller gain are not carried onto it (the Linux engine's `build_first`).
        dsp.reset();
        if direction == DeviceDirection::Input
            && std::mem::take(&mut self.far.forget_learnt)
            && let Some(input) = dsp.as_input_mut()
        {
            // The last canceller's loopback went under it: what it learnt of the delay is no
            // guide to the next one's, even on the same device (`echo`, Q3-F3). Dropped here,
            // where dropping is allowed.
            drop(input.install_echo(None));
        }
        self.generation += 1;
        plan.generation = self.generation;
        if direction == DeviceDirection::Output {
            // The real device's calibration, for the stream's first block (design §3.7). Windows
            // has no ports: a card's speakers and headphones are two endpoints, or one.
            self.calibration.set_place(Some((plan.render.as_str(), "")));
            // Before the volume is first read: the level the stream starts at is the one 18.3's
            // rule leaves.
            self.level_at_start(&plan);
            self.come_to(&plan);
        }
        let volume = match direction {
            DeviceDirection::Output => self.system.watch_volume(&plan.capture, direction),
            DeviceDirection::Input => None,
        };
        let gain = match direction {
            DeviceDirection::Output => {
                let read = volume.as_ref().and_then(|volume| volume.gain());
                self.first_gain(&plan, read)
            }
            DeviceDirection::Input => 1.0,
        };
        let system_mute = self.lanes.get(direction).system_mute;
        let (capture, real) = (plan.capture.clone(), plan.render.clone());
        let started = self.system.start_stream(plan, dsp, system_mute, gain);
        match started {
            Ok(stream) => {
                if self.is_driver(&capture) && !self.sessions_watched.contains(&capture) {
                    // Capturing the driver the original would capture, with nothing to show it
                    // starting: the process list is read on the short beat (`check_original`).
                    self.next_original_check = self.next_original_check.min(now + ORIGINAL_EVERY);
                }
                let opened = stream.opened();
                log::info!(
                    "{} lane: {} ch @ {} Hz, at {:.0} % of the virtual device's volume",
                    direction.key(),
                    opened.format.channels,
                    opened.format.rate,
                    gain * 100.0
                );
                let generation = self.generation;
                let lane = self.lanes.get_mut(direction);
                lane.stream = Some(stream);
                lane.generation = generation;
                lane.volume = volume;
                lane.last_cycles = 0;
                lane.last_format = Some((opened.format.rate, opened.format.channels));
                lane.built_at = Some(now);
                self.effects.devices_changed(now);
                if direction == DeviceDirection::Output {
                    self.watch_real_output(&real, now);
                }
                Ok(())
            }
            Err((ended, error)) => {
                if direction == DeviceDirection::Output {
                    // No stream ran: nothing of its level to keep when it stops.
                    self.level_lane = None;
                    self.leave_levelled(None);
                }
                self.take_back(direction, *ended);
                Err(error)
            }
        }
    }

    // ---- the FxSound endpoint's level (18.3) -------------------------------------------------

    /// 18.3's rule as the output lane starts rendering (the driver design §4.13, D29; [`level`]):
    /// in a driver mode, while the original FxSound does not run, an FxSound endpoint whose level
    /// is the original's mirror of the real device's — not the one CrossFX last left there, and
    /// within a step of the real device's — is set to 100 % once. The rule writes nothing else: not
    /// the real device's volume or mute, not the FxSound endpoint's mute; in the cable mode,
    /// nothing at all. The entry and the endpoint are kept for the stop's record
    /// ([`Self::level_at_stop`]); the endpoint is the one the plan captures, the classifier's for
    /// the entry now, never one kept by its ID.
    fn level_at_start(&mut self, plan: &StreamPlan) {
        self.level_lane = None;
        let Some(entry) = self.mode.as_ref().and_then(|mode| mode.effective) else {
            return;
        };
        if !level::applies_to(entry) || !self.is_driver(&plan.capture) {
            return;
        }
        self.level_lane = Some((entry, plan.capture.clone()));
        // Rule 1: never while the original runs (the lane stands aside then anyway).
        if self.original.is_some() {
            return;
        }
        let (Some(fxsound), Some(real)) = (
            self.system.endpoint_scalar(&plan.capture),
            self.system.endpoint_scalar(&plan.render),
        ) else {
            return;
        };
        let left = self.levels.get(entry).map(|left| left.scalar);
        if !level::mirrors(fxsound, real, left) {
            return;
        }
        // Re-checked just before the write, by the process list itself rather than the beat's
        // last look: the original may have started a moment ago and written its mirror since.
        if let Some(original) = self.system.original_fxsound() {
            log::info!(
                "output lane: the original FxSound runs ({original}); the FxSound device's level \
                 is left alone"
            );
            return;
        }
        let name = self.friendly_name(&plan.capture);
        if (fxsound - 1.0).abs() > f32::EPSILON {
            if let Err(error) = self.system.set_endpoint_scalar(&plan.capture, 1.0) {
                log::warn!("output lane: could not set {name} to 100 %: {error}");
                return;
            }
            log::info!(
                "output lane: {name} was at {:.0} %, the real device's level, as the original \
                 FxSound leaves it: set to 100 %, so that the sound plays at the real device's own \
                 level",
                fxsound * 100.0
            );
        }
        self.keep_level(entry, 1.0, name);
    }

    /// The output lane's stream stops: the FxSound endpoint's level then is CrossFX's own, kept for
    /// the next start's rule ([`Self::level_at_start`]) — the user's volume keys move that endpoint
    /// while it is the default. Except where the original may have written it (the driver design
    /// §4.13 step 6): a stop while it runs, the stand-aside for it included, or one where the
    /// process list shows it running just before the write. Then the last level CrossFX left stays
    /// kept, and the next hand-over from the original is set to 100 % again.
    fn level_at_stop(&mut self) {
        self.cut_levelling_short();
        self.remember_lane_level();
        let Some((entry, endpoint)) = self.level_lane.take() else {
            return;
        };
        if self.original.is_some() {
            return;
        }
        let Some(scalar) = self.system.endpoint_scalar(&endpoint) else {
            return;
        };
        if let Some(original) = self.system.original_fxsound() {
            log::info!(
                "output lane: the original FxSound runs ({original}); the FxSound device's level \
                 is not kept as CrossFX's"
            );
            return;
        }
        let name = self.friendly_name(&endpoint);
        self.keep_level(entry, scalar, name);
    }

    /// Keep `scalar` as the level CrossFX left on `entry`'s FxSound endpoint, named `name`.
    fn keep_level(&mut self, entry: audio_mode::Entry, scalar: f32, name: String) {
        let left = level::Left { scalar, name };
        if self.levels.get(entry) == Some(&left) {
            return;
        }
        self.levels.set(entry, left);
        self.write_levels();
    }

    /// An endpoint's friendly name, for the log; its ID when it is not listed.
    fn friendly_name(&self, id: &str) -> String {
        self.known_name(id).unwrap_or_else(|| id.to_owned())
    }

    /// An endpoint's friendly name, as the Sound control panel shows it, for a notice: `None` when
    /// it is not listed (gone meanwhile) or has no name, and the notice says it without one.
    pub(super) fn known_name(&self, id: &str) -> Option<String> {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.id == id)
            .map(|endpoint| endpoint.friendly_name.clone())
            .filter(|name| !name.trim().is_empty())
    }

    /// Stop a lane's stream, handing its default back first, keeping it, or leaving it to the
    /// original FxSound.
    fn stop_lane(&mut self, direction: DeviceDirection, how: Stop) -> bool {
        let playing = self.lanes.get(direction).stream.is_some();
        if direction == DeviceDirection::Output && (playing || !self.apo_effective()) {
            // A test sound asked for on this stream is not played on the next (design §4.4). One the
            // effect plays has no stream here, and goes with the effect's device (`apo_stages`).
            self.forget_probe();
        }
        if direction == DeviceDirection::Output && playing {
            self.level_at_stop();
        }
        if direction == DeviceDirection::Output && how != Stop::Keep {
            // First: what plays goes straight to the real device from here on.
            self.leave_levelled(None);
            self.sound_goes_straight();
        }
        let released = match how {
            Stop::Keep => true,
            Stop::HandBack => self.release(direction),
            Stop::Abandon => {
                if self.lanes.get_mut(direction).claim.take().is_some() {
                    log::info!(
                        "{} lane: the default is {} now",
                        direction.key(),
                        if self.original.is_some() {
                            "the original FxSound's"
                        } else {
                            "the other program's"
                        }
                    );
                    // Its to give back, not a killed run's of CrossFX.
                    self.keep_claimed(direction, None);
                }
                true
            }
        };
        self.forget_real_output(direction);
        let lane = self.lanes.get_mut(direction);
        lane.volume = None;
        if how != Stop::Keep {
            // The lane lets go of its device: another session's lane may take it over (§4.7).
            lane.hold = None;
            lane.hand_over_until = None;
        }
        let Some(stream) = lane.stream.take() else {
            return released;
        };
        let tail = if how == Stop::HandBack && playing {
            HAND_BACK_TAIL
        } else {
            Duration::ZERO
        };
        let ended = stream.stop(tail);
        self.take_back(direction, ended);
        released
    }

    // ---- the defaults ------------------------------------------------------------------------

    /// Make the lane's virtual endpoint the default of its direction for every role the lane takes
    /// ([`Role::claimed_by`]) that it is not yet the default of, remembering each first.
    fn claim(&mut self, direction: DeviceDirection) {
        let lane = self.lanes.get(direction);
        if !lane.want_default {
            return;
        }
        let Some(endpoint) = lane
            .virtual_device
            .as_ref()
            .and_then(|device| device.default_endpoint(direction))
            .map(str::to_owned)
        else {
            return;
        };
        let current = self.system.defaults(direction);
        *self.defaults.get_mut(direction) = current.clone();
        let deciding = self.deciding(direction);
        self.placed
            .get_mut(direction)
            .keep_current(&current, |role| deciding.contains(&role));
        // What a new claim finds on the endpoint is CrossFX's to adopt — on the FxSound driver,
        // which nothing plays while neither the original nor CrossFX runs, where the record says a
        // run left it, or where Windows put it by itself — and otherwise the user's own: a cable
        // they made their default (`Claim::finding_theirs`; module docs, "Whose default it is").
        let adopts = self.is_driver(&endpoint)
            || self.claimed.get(direction).as_deref() == Some(endpoint.as_str());
        let mut theirs = Defaults::default();
        for role in Role::ALL {
            if !adopts
                && current.get(role) == Some(endpoint.as_str())
                && !self.windows_default(direction, role, &endpoint)
            {
                theirs.set(role, Some(endpoint.clone()));
            }
        }
        let lane = self.lanes.get_mut(direction);
        lane.reclaim = false;
        let mut claim = lane
            .claim
            .take()
            .filter(|claim| claim.endpoint == endpoint)
            .unwrap_or_else(|| Claim::finding_theirs(endpoint.clone(), &theirs));
        let known = claim.before.main().map(str::to_owned);
        let roles = defaults::claim_roles(
            &current,
            &endpoint,
            Role::claimed_by(direction),
            &mut claim,
            |role, now| self.remembered_before(direction, role, now),
        );
        // Written down before the first write, so that a run killed at any point after it is
        // known to have left the default here (`record`) — and only for a claim that holds
        // something: one whose every role was the user's own already leaves nothing behind.
        if !roles.is_empty() || claim.holds(&current) {
            self.keep_claimed(direction, Some(&endpoint));
        }
        if let Some(role) = Role::ALL.into_iter().find(|&role| claim.is_theirs(role)) {
            log::info!(
                "{} lane: the {role:?} default was on {endpoint} already, the user's own; it is left \
                 there",
                direction.key()
            );
        }
        if let Some(role) = Role::ALL.into_iter().find(|&role| {
            current.get(role) == Some(endpoint.as_str())
                && self.windows_default(direction, role, &endpoint)
        }) {
            log::info!(
                "{} lane: Windows had put the {role:?} default on {endpoint} by itself; CrossFX \
                 holds it, and gives it back to a real device",
                direction.key()
            );
        }
        // Said out loud, so that it reaches the settings file: this memory is exactly what a kill
        // destroys — whether the claim wrote its roles, or adopted them where Windows had put them
        // and learnt where they were before that.
        let learnt = claim.before.main().map(str::to_owned);
        if (!roles.is_empty() || learnt != known)
            && let Some(before) = learnt.filter(|before| self.is_listed(direction, before))
        {
            let memory = self.memory.get_mut(direction);
            if memory.original_default.is_empty() {
                memory.original_default.clone_from(&before);
            }
            memory.most_recent_default.clone_from(&before);
            self.lanes.get_mut(direction).blind = false;
            self.settings_default.get_mut(direction).clone_from(&before);
            self.notify(AudioToUi::RememberedDefault {
                direction,
                node_name: before,
            });
        }
        if !roles.is_empty() {
            for role in roles {
                self.write_default(direction, &endpoint, role);
            }
            log::info!(
                "{} lane: CrossFX's virtual device is the default now",
                direction.key()
            );
        }
        self.lanes.get_mut(direction).claim = Some(claim);
        // CrossFX is in the path of this direction's defaults now, and stands on this cable.
        for each in DeviceDirection::ALL {
            self.put_placements_back(each, None);
        }
    }

    /// What a claim of the lane of `direction` remembers as `role`'s default from before CrossFX,
    /// that default being `now` (`defaults::claim_roles`): `now` itself, for a device of the
    /// user's; nothing, for one of CrossFX's own; and for one of Windows' on a cable, where the
    /// role was before Windows put it there, while that is a device a default may be given to — so
    /// that neither the settings ([`AudioToUi::RememberedDefault`]) nor the hand-back ever name a
    /// cable nobody chose (module docs, "Whose default it is").
    fn remembered_before(
        &self,
        direction: DeviceDirection,
        role: Role,
        now: &str,
    ) -> Option<String> {
        if self.windows_default(direction, role, now) {
            return self
                .placed
                .get(direction)
                .get(role)
                .filter(|placed| placed.endpoint == now)
                .and_then(|placed| placed.before.clone())
                .filter(|before| self.may_hold_default(direction, before));
        }
        (!self.is_virtual(now)).then(|| now.to_owned())
    }

    /// Give a lane's claim back (module docs, "The default devices"), and with it whatever default
    /// of Windows' lies in CrossFX's path ([`Self::put_placements_back`]): nothing the lane found
    /// on a cable is left there as it ends. A lane holding nothing writes nothing.
    fn release(&mut self, direction: DeviceDirection) -> bool {
        if self.lanes.get(direction).claim.is_none() {
            return true;
        }
        for each in DeviceDirection::ALL {
            self.put_placements_back(each, Some(direction));
        }
        let Some(claim) = self.lanes.get_mut(direction).claim.take() else {
            return true;
        };
        self.lanes.get_mut(direction).reclaim = false;
        self.give_back(direction, &claim)
    }

    /// Write every role `claim` still holds back to a real device ([`defaults::hand_back`]), and
    /// strike the claim from the record once none is left on its endpoint.
    ///
    /// Never back onto the claim's own device: a cable no lane stands on is a device like any
    /// other, but the one a default is being given back from — a killed run's, which no lane
    /// stands on any more — is the device it is leaving.
    fn give_back(&mut self, direction: DeviceDirection, claim: &Claim) -> bool {
        let current = self.system.defaults(direction);
        *self.defaults.get_mut(direction) = current.clone();
        let leaving = endpoints::device_of(&claim.endpoint, &self.endpoints);
        let elsewhere = |id: &str| !leaving.iter().any(|side| side == id);
        let device = self.give_back_device(direction, &leaving);
        let writes = defaults::hand_back(&current, claim, device.as_deref(), |id| {
            self.is_listed(direction, id) && elsewhere(id)
        });
        for (role, target) in writes {
            self.write_default(direction, &target, role);
        }
        if claim.holds(self.defaults.get(direction)) {
            // Kept in the record: the next start gives it back once there is somewhere to.
            log::warn!(
                "{} lane: nothing to give the default back to; it stays on the virtual device",
                direction.key()
            );
            false
        } else {
            log::info!("{} lane: the default is given back", direction.key());
            if self.claimed.get(direction).as_deref() == Some(claim.endpoint.as_str()) {
                self.keep_claimed(direction, None);
            }
            true
        }
    }

    /// The device a default of `direction` goes back to when it leaves the endpoints `leaving`
    /// (`devices::restore_default_candidate`): the one the rules remember first — the user's pick,
    /// the device the lane played to, a default from before CrossFX — and with nothing remembered
    /// here, the device the lane is on, or failing that the likeliest real device ([`likely`]). A default left on a
    /// virtual device swallows every sound, which is worse than any real device; and none of these
    /// is ever a cable the user has not chosen ([`Self::device_infos`]), Windows having made it the
    /// default or not.
    fn give_back_device(&self, direction: DeviceDirection, leaving: &[String]) -> Option<String> {
        let elsewhere = |id: &str| !leaving.iter().any(|side| side == id);
        if let Some(heard) = &self.lanes.get(direction).give_back_to
            && self.is_listed(direction, heard)
        {
            return Some(heard.clone());
        }
        let infos: Vec<DeviceInfo> = self
            .device_infos()
            .into_iter()
            .filter(|info| elsewhere(&info.name))
            .collect();
        devices::restore_default_candidate(self.memory.get(direction), &infos, direction).or_else(
            || {
                self.lanes
                    .get(direction)
                    .target
                    .clone()
                    .filter(|target| self.is_listed(direction, target) && elsewhere(target))
                    .or_else(|| self.likeliest(direction, &infos))
                    .or_else(|| {
                        infos
                            .iter()
                            .find(|device| device.direction == direction)
                            .map(|device| device.name.clone())
                    })
            },
        )
    }

    /// Record that the lane of `direction` holds its defaults on `endpoint`, or on nothing.
    fn keep_claimed(&mut self, direction: DeviceDirection, endpoint: Option<&str>) {
        if self.claimed.get(direction).as_deref() == endpoint {
            return;
        }
        *self.claimed.get_mut(direction) = endpoint.map(str::to_owned);
        self.system.keep_claimed(&self.claimed);
    }

    fn write_default(&mut self, direction: DeviceDirection, id: &str, role: Role) {
        match self.system.set_default(direction, id, role) {
            Ok(()) => {
                self.echoes.get_mut(direction).wrote(role, id);
                self.defaults
                    .get_mut(direction)
                    .set(role, Some(id.to_owned()));
                // CrossFX's own write, wherever Windows had put the role before.
                self.placed.get_mut(direction).set(role, None);
                // What Windows is about to report, known now: a change heard before its echo is
                // a change from here.
                if let Some(reported) = self.reported.as_mut() {
                    reported.get_mut(direction).set(role, Some(id.to_owned()));
                }
                self.list_dirty = true;
            }
            Err(error) => {
                log::warn!("could not make {id} the {role:?} default: {error}");
                self.report_connection_error(error);
            }
        }
    }

    /// The repair of a default a run that did not hand back left on a virtual device (module
    /// docs, "The default devices"): at the start, and once the original FxSound has quit.
    ///
    /// A lane that runs and wants the default has adopted such a default already, by claiming its
    /// endpoint ([`Self::claim`]), and gives it back when it stops. Every other one is given back
    /// now, wherever the lanes stand.
    fn repair_defaults(&mut self) {
        for direction in DeviceDirection::ALL {
            if self.lanes.get(direction).claim.is_some() {
                continue;
            }
            // The original FxSound's default is the original's.
            if direction == DeviceDirection::Output && self.original.is_some() {
                continue;
            }
            let current = self.system.defaults(direction);
            *self.defaults.get_mut(direction) = current.clone();
            let Some((endpoint, by_record)) = self.left_behind_by(direction, &current) else {
                // Nothing there of CrossFX's: a record that says otherwise is out of date.
                if self.claimed.get(direction).is_some() {
                    self.keep_claimed(direction, None);
                }
                continue;
            };
            log::info!(
                "{} lane: a run before this one left the default on {endpoint}; giving it back",
                direction.key()
            );
            let claim = Claim::new(endpoint.clone());
            self.give_back(direction, &claim);
            if self.claimed.get(direction).is_none() {
                continue;
            }
            if !by_record {
                // The endpoint is one this run saw left by no program (`Self::seen_left`), not
                // the record's: the record, whose own device holds no role or is gone and not
                // found again, is out of date — and never re-pointed to an endpoint it did not
                // name, which may be the original FxSound's own device (K8, review N1).
                self.keep_claimed(direction, None);
            } else if claim.holds(self.defaults.get(direction)) {
                // Nothing to give it back to yet: the record goes on naming the endpoint it stays
                // on, under the id it has now (the same device under a new id, §4.3), so that the
                // next start gives it back once there is somewhere to.
                self.keep_claimed(direction, Some(&endpoint));
            } else if self.claimed.get(direction).as_deref() != Some(endpoint.as_str()) {
                // Given back: the record named the same device under an id that is gone.
                self.keep_claimed(direction, None);
            }
        }
        // What this run saw left by no program is looked at once.
        self.seen_left = None;
    }

    /// The crash guard's repair (`guard`, the driver design §4.8): read the endpoints and the
    /// defaults, take the settings' remembered defaults (`remembered`, empty for none) as the app's
    /// first word would give them, and give back every default a run left on a virtual endpoint —
    /// [`Self::repair_defaults`], at once rather than after [`REPAIR_PATIENCE`]: no lane of this
    /// engine will stand behind one. Nothing while the original FxSound runs, nothing when the
    /// endpoints cannot be read; the [`RepairRun`] says which of the three it was.
    pub(crate) fn repair_once(
        &mut self,
        now: Instant,
        remembered: PerDirection<String>,
    ) -> RepairRun {
        self.original = self.system.original_fxsound();
        if let Some(original) = self.original.as_ref() {
            log::info!("the original FxSound runs ({original}): its defaults are its own");
            return RepairRun::OriginalRuns;
        }
        if !self.refresh_endpoints(now) {
            log::warn!("the endpoints cannot be read: no default can be given back");
            return RepairRun::EndpointsUnreadable;
        }
        let PerDirection { output, input } = remembered;
        self.control(UiToAudio::SeedRememberedDefaults { output, input }, now);
        self.repair_defaults();
        RepairRun::Went
    }

    /// The virtual endpoint a run that did not hand back left a default of `direction` on, as
    /// `current` stands: the one CrossFX's claimed-defaults record names ([`record`]) while it
    /// holds a role. A cable the record does not name had its default put there by the
    /// user, or by Windows, and never by CrossFX: it is left alone — and so, since other programs
    /// run on FxSound LLC's driver too (the SONVECT case, fxsound-app#668 and #701), is an FxSound
    /// endpoint the record does not name (the record's premise, the driver design §4.8 as rev 2
    /// §4.8: "repaired only when the record or the lane says it was CrossFX's"). 1.0 gave back any
    /// FxSound endpoint's default, as nothing but the original played that device then.
    ///
    /// One exception keeps "same device, new GUID" (§4.3, AGENTS.md §6): when the record names an
    /// FxSound endpoint that is gone, the endpoint of the devnode CrossFX owns by its provenance
    /// (the driver CrossFX's setup installed, found again by its parent, record and tag) is that
    /// device under its new id. Not while the original FxSound is installed: its device and its
    /// defaults are the original's (K8).
    ///
    /// And an FxSound endpoint this run saw a default left on by no program ([`Self::seen_left`]:
    /// Windows' fallback onto it after the device the role was on went, the original installed or
    /// not, unless it is the original's own device under a new id; or an original FxSound that is
    /// not installed quitting while it held it) is given back as 1.0 gave it back: nothing plays
    /// it then.
    fn left_behind(&self, direction: DeviceDirection, current: &Defaults) -> Option<String> {
        self.left_behind_by(direction, current)
            .map(|(endpoint, _)| endpoint)
    }

    /// [`Self::left_behind`], and whether the record named the endpoint: its own id, or the same
    /// device under the new id [`Self::record_endpoint`] found for a gone one (`true`) — rather
    /// than one this run saw left ([`Self::seen_left`], `false`). Only the former may stay in the
    /// record ([`Self::repair_defaults`], review N1).
    fn left_behind_by(
        &self,
        direction: DeviceDirection,
        current: &Defaults,
    ) -> Option<(String, bool)> {
        let seen = || {
            (direction == DeviceDirection::Output)
                .then(|| self.seen_left.clone())
                .flatten()
                .filter(|endpoint| current.any_is(endpoint) && self.is_driver(endpoint))
                .map(|endpoint| (endpoint, false))
        };
        let Some(recorded) = self.claimed.get(direction).clone() else {
            return seen();
        };
        if current.any_is(&recorded) {
            return Some((recorded, true));
        }
        let gone = !self
            .endpoints
            .iter()
            .any(|endpoint| endpoint.id.eq_ignore_ascii_case(&recorded));
        if direction != DeviceDirection::Output || !gone || self.scan.install.original_installed {
            return seen();
        }
        self.record_endpoint()
            .filter(|endpoint| current.any_is(endpoint))
            .inspect(|endpoint| {
                log::info!(
                    "output lane: {recorded}, which the record names, is gone; the FxSound driver \
                     CrossFX installed is there as {endpoint}"
                );
            })
            .map(|endpoint| (endpoint, true))
            .or_else(seen)
    }

    /// Shut down: the APO disengaged, every lane's default back, every stream stopped.
    pub(crate) fn shutdown(&mut self) {
        self.abort_capture_measurement_and_hold(self.last_now, "CrossFX is exiting");
        self.disengage_apo(self.last_now, "CrossFX is exiting");
        self.disengage_capture(self.last_now, "CrossFX is exiting");
        for direction in DeviceDirection::ALL {
            self.stop_lane(direction, Stop::HandBack);
        }
    }

    // ---- the reports -------------------------------------------------------------------------

    fn publish_attachment(&mut self, direction: DeviceDirection) {
        let now = if direction == DeviceDirection::Output
            && (self.apo_effective() || self.apo_session.engaged)
        {
            if self.apo_session.engaged {
                self.apo_session.active_endpoint.clone()
            } else if self.apo_effective() {
                self.lanes
                    .output
                    .target
                    .clone()
                    .or_else(|| self.apo_session.active_endpoint.clone())
            } else {
                None
            }
        } else if direction == DeviceDirection::Input
            && self.input_uses_capture_rules()
            && self.lanes.input.enabled
        {
            self.capture_probe.selected_id.clone()
        } else {
            self.lanes.get(direction).attachment().map(str::to_owned)
        };
        let lane = self.lanes.get_mut(direction);
        if lane.attached == now {
            return;
        }
        lane.attached.clone_from(&now);
        self.notify(AudioToUi::Attached {
            direction,
            node_name: now,
        });
    }

    /// A lane's [`AudioToUi::Attached`] and [`AudioToUi::Status`], each only when it changed — the
    /// attachment first, as on Linux. Where the ring stands — its offset, its fill, its target —
    /// moves on nearly every tick while the lane plays; a status that only that moved goes out
    /// at most every [`LIVE_STATUS_EVERY`], as 1.0's did with the seconds processed, rather than
    /// waking the GUI at every tick.
    fn publish_lane(&mut self, direction: DeviceDirection, now: Instant) {
        self.publish_attachment(direction);
        if direction == DeviceDirection::Output
            && let Some(place) = self.calibration.take_place_news()
        {
            self.notify(AudioToUi::CalibrationPlace(place));
        }
        if direction == DeviceDirection::Output
            && (self.apo_effective() || self.apo_session.engaged)
        {
            // APO mode: no stream of our own; the output status is synthesized from the effect's
            // heartbeat and its post-DSP meters (R4-D39/D42; TECH-10 status/meters).
            self.publish_apo_status(now, false);
            self.publish_apo_lane_status(now);
            return;
        }
        if direction == DeviceDirection::Input
            && let Some(status) = self.capture_lane_status()
        {
            self.publish_effect_status(direction, status, now);
            return;
        }
        if direction == DeviceDirection::Output
            && let Some(stream) = self.lanes.get(direction).stream.as_ref()
        {
            // The channels the calibration window lists (design §3.4), and the rate the headphone
            // profile is designed for on this thread rather than the stream's (design §3.2).
            let format = stream.opened().format;
            self.calibration.set_layout(&format.layout());
            self.calibration.set_rate(f64::from(format.rate));
        }
        let calibration = match direction {
            DeviceDirection::Output => self.calibration.playing(),
            DeviceDirection::Input => crossfx_core::calibration::Playing::default(),
        };
        let lane = self.lanes.get_mut(direction);
        let (cycles, live, ring, format) = match lane.stream.as_ref() {
            Some(stream) => {
                let shared = stream.shared();
                let format = stream.opened().format;
                (
                    shared.cycles.load(std::sync::atomic::Ordering::Relaxed),
                    Totals::of(shared),
                    RingNow::of(shared),
                    Some((format.rate, format.channels)),
                )
            }
            None => (
                lane.last_cycles,
                Totals::default(),
                RingNow::default(),
                None,
            ),
        };
        let processing = lane.stream.is_some() && cycles != lane.last_cycles;
        lane.last_cycles = cycles;
        let (rate, channels) = format
            .or(lane.last_format)
            .unwrap_or((crate::DEFAULT_SAMPLE_RATE, 2));
        let totals = lane.totals.plus(live);
        let status = AudioStatus {
            processing,
            sample_rate: rate,
            channels,
            processed_secs: totals.frames / u64::from(rate.max(1)),
            dropped_frames: totals.dropped,
            underrun_frames: totals.underruns,
            resyncs: totals.resyncs,
            format_mismatches: 0,
            device_starved: totals.starved,
            overflow_jumps: totals.jumps,
            drift_ppm: ring.ppm,
            ring_fill_frames: ring.fill,
            ring_target_frames: ring.target,
            // How the stream that runs opened its microphone (`raw`): said at once, since it
            // changes the change test below.
            capture_raw: lane.stream.as_ref().and_then(|stream| stream.opened().raw),
            calibration,
        };
        // A lane that lost its stream says so at once, its ring zeroed with it.
        let live_only = lane.stream.is_some()
            && AudioStatus {
                drift_ppm: lane.last_status.drift_ppm,
                ring_fill_frames: lane.last_status.ring_fill_frames,
                ring_target_frames: lane.last_status.ring_target_frames,
                ..status
            } == lane.last_status;
        let due = lane
            .last_status_at
            .is_none_or(|at| now.saturating_duration_since(at) >= LIVE_STATUS_EVERY);
        if status != lane.last_status && (!live_only || due) {
            lane.last_status = status;
            lane.last_status_at = Some(now);
            self.notify(AudioToUi::Status { direction, status });
        }
    }

    /// Warn, once per attachment, when both lanes are on one Bluetooth headset (the Linux engine's
    /// `warn_of_one_headset_on_both_lanes`, with Windows' hands-free profile for PipeWire's).
    fn warn_of_one_headset_on_both_lanes(&mut self) {
        let (Some(output), Some(input)) = (
            self.lanes.output.attachment().map(str::to_owned),
            self.lanes.input.attachment().map(str::to_owned),
        ) else {
            self.headset_warned = None;
            return;
        };
        if self
            .headset_warned
            .as_ref()
            .is_some_and(|(o, i)| *o == output && *i == input)
        {
            return;
        }
        let find = |id: &str| self.endpoints.iter().find(|endpoint| endpoint.id == id);
        let one = match (find(&output), find(&input)) {
            (Some(o), Some(i)) => endpoints::one_headset(o, i),
            _ => false,
        };
        self.headset_warned = None;
        if !one {
            return;
        }
        log::info!(
            "{output} and {input} are one Bluetooth headset: its music drops to call quality \
             while its microphone records"
        );
        self.notify(AudioToUi::Warning {
            direction: None,
            message: crossfx_core::i18n::tr(ONE_HEADSET_ON_BOTH_LANES),
        });
        self.headset_warned = Some((output, input));
    }
}

/// Put a ranking into `preference` (the Linux engine's `rank_devices`). Whether anything changed.
fn rank_devices(preference: &mut Preference, names: Vec<String>, new_devices_first: bool) -> bool {
    let ranking: Vec<String> = names.into_iter().filter(|name| !name.is_empty()).collect();
    if preference.ranking == ranking && preference.new_devices_first == new_devices_first {
        return false;
    }
    preference.forget_unranked(&ranking);
    preference.ranking = ranking;
    preference.new_devices_first = new_devices_first;
    true
}
