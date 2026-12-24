//! The controller's APO actions (rev 4 R4-D42): the elevated helper's commands, their bounded
//! run, their exit-code notices and the refresh that follows.
//!
//! The window asks its confirmation first ([`crate::app::App::start_apo_set_up`] and the like are
//! reached only after the user's Yes). The helper itself runs on a thread of its own through
//! `ShellExecuteExW` with the `runas` verb, because an administrator prompt is modal to the
//! caller and the window must stay responsive; the result comes back through a channel and is
//! acted on in [`App::poll_apo_helper`] (`crate::app::App::poll_audio`). Tests replace the runner
//! and the registry reader with seams of their own, so no test raises a prompt or writes HKCU.
//! Off Windows the helper itself does not exist; the controller seam is still compiled for the
//! cross-platform tests, so the Windows-only pieces are allowed to rest there.
#![cfg_attr(not(windows), allow(dead_code))]

use std::time::Duration;

use crossfx_core::messages::UiToAudio;
use crossfx_core::{AudioInputMode, AudioMode};
use crossfx_ui::modes;

use super::App;
use super::words::Words;

/// How long the window waits for the elevated helper's process before reporting a time-out.
/// The helper's own watchdog ends a run after 120 s; this leaves it its margin.
#[cfg_attr(not(windows), allow(dead_code))]
pub const APO_HELPER_TIMEOUT: Duration = Duration::from_secs(135);

/// Delay before `remove` starts the helper after the engine was told to disengage, so that the
/// audio thread has a moment to write its disengaged blob before the helper restarts the service.
pub const APO_REMOVE_DISENGAGE_WAIT: Duration = Duration::from_millis(250);

/// Delay before a set-up starts the helper where CrossFX had the microphone open for its own
/// meters: the audio thread has to let go of it (it waits for its stream for up to half a
/// second), or the helper takes it for somebody recording.
pub const APO_LET_GO_WAIT: Duration = Duration::from_millis(700);

/// The helper verb the window asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApoCommand {
    /// `register --record-id=<id> --restart-audio` (path E, explicit set-up).
    Register,
    /// `repair --restart-audio --record-id=<id>` (path E, restore / start now).
    Repair,
    /// `remove --restart-audio` («Удалить APO…»).
    Remove,
}

impl ApoCommand {
    /// The verb as the helper's command line spells it.
    #[must_use]
    pub const fn verb(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::Repair => "repair",
            Self::Remove => "remove",
        }
    }
}

/// One helper run: the verb, the run's journal id (for `register` and `repair`) and the user's
/// confirmation of the brief sound stop (`--restart-audio`, always given from the window after
/// its confirmation dialog).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApoHelperRequest {
    /// The verb.
    pub command: ApoCommand,
    /// The run's `--record-id` for `register` and `repair`; never for `remove`.
    pub record_id: Option<String>,
    /// `--restart-audio` (the user confirmed the sound stop).
    pub restart_audio: bool,
    /// `--capture-only` (1.2.1): register/repair/remove only the microphone capture APO.
    pub capture_only: bool,
    /// `--render-only` (1.2.1): remove only the render APO.
    pub render_only: bool,
    /// What the user agreed to beyond the registration, as `repair`'s switches
    /// ([`crossfx_core::apo_offers::Consent::switches`]): compiled-in words, never a device.
    pub setup: Vec<&'static str>,
}

impl ApoHelperRequest {
    /// A request for `command` with a fresh run id for the verbs that take one.
    #[must_use]
    pub fn new(command: ApoCommand) -> Self {
        Self {
            command,
            record_id: matches!(command, ApoCommand::Register | ApoCommand::Repair)
                .then(new_record_id),
            restart_audio: true,
            capture_only: false,
            render_only: false,
            setup: Vec::new(),
        }
    }

    /// The arguments after the helper's path, in deterministic order: no `--dll`, no path, no
    /// CLSID and no key (the helper's command line refuses them all).
    #[cfg_attr(not(windows), allow(dead_code))]
    #[must_use]
    pub fn arguments(&self) -> Vec<String> {
        let mut args = vec![self.command.verb().to_owned()];
        match (self.command, &self.record_id) {
            (ApoCommand::Register, Some(id)) => {
                args.push(format!("--record-id={id}"));
                if self.restart_audio {
                    args.push("--restart-audio".to_owned());
                }
                if self.capture_only {
                    args.push("--capture-only".to_owned());
                }
            }
            (ApoCommand::Repair, Some(id)) => {
                if self.restart_audio {
                    args.push("--restart-audio".to_owned());
                }
                if self.capture_only {
                    args.push("--capture-only".to_owned());
                }
                args.extend(self.setup.iter().map(|&switch| switch.to_owned()));
                args.push(format!("--record-id={id}"));
            }
            (ApoCommand::Remove, _) => {
                if self.restart_audio {
                    args.push("--restart-audio".to_owned());
                }
                if self.capture_only {
                    args.push("--capture-only".to_owned());
                }
                if self.render_only {
                    args.push("--render-only".to_owned());
                }
            }
            // A register/repair without an id never comes from `new`; keep the line valid anyway.
            (_, None) => {
                if self.restart_audio {
                    args.push("--restart-audio".to_owned());
                }
                if self.capture_only {
                    args.push("--capture-only".to_owned());
                }
            }
        }
        args
    }

    /// The arguments joined as `ShellExecuteExW`'s `lpParameters` takes them.
    #[cfg_attr(not(windows), allow(dead_code))]
    #[must_use]
    pub fn parameters(&self) -> String {
        self.arguments().join(" ")
    }
}

/// A fresh journal run id: a GUID-shaped ASCII hex string with hyphens (the helper accepts
/// optional braces, hex digits and hyphens only). Not a secret: it names one journal entry.
#[must_use]
pub fn new_record_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos() as u64);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    // Mixed with a xorshift so two calls in one tick still differ in every field.
    let mut seed = nanos ^ count.rotate_left(17) ^ pid.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let next = |seed: &mut u64| {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    };
    let a = next(&mut seed);
    let b = next(&mut seed);
    format!(
        "{:08X}-{:04X}-{:04X}-{:04X}-{:012X}",
        (a >> 32) as u32,
        (a >> 16) as u16,
        a as u16,
        (b >> 48) as u16,
        b & 0xFFFF_FFFF_FFFF
    )
}

/// How the helper ended, mapped from its exit code (rev 4 R4-D41: 0 changed, 2 nothing to do,
/// 3 pending removal deferred to after a Windows restart, 10 refused, 11 DLL, 12 journal,
/// 13 time limit, 20 failed) and from the shell's own errors.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApoHelperResult {
    /// Exit 0: changed.
    Changed,
    /// Exit 2: nothing to do (already registered, or nothing registered).
    Nothing,
    /// Exit 3: phase 1 of removal finished; the rest waits for a Windows restart. Not an error:
    /// the engine still refreshes and the UI says removal finishes after the restart.
    PendingRemoval,
    /// The UAC prompt was cancelled (the shell's `ERROR_CANCELLED`, 1223).
    Cancelled,
    /// Exit 10: refused (not elevated, wrong place, Windows 10/ARM64/SAC, bad arguments).
    Refused,
    /// Any other non-zero helper exit code (11, 12, 13, 20, or an unexpected one).
    Failed(u32),
    /// The helper is not beside an installed CrossFX (the portable copy), or could not be
    /// started for a reason other than a cancelled prompt.
    Missing,
    /// The helper did not exit within [`APO_HELPER_TIMEOUT`].
    Timeout,
}

impl ApoHelperResult {
    /// Whether the helper did what was asked (changed something, had nothing to do, or left
    /// removal pending for the next Windows restart).
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        matches!(self, Self::Changed | Self::Nothing | Self::PendingRemoval)
    }
}

/// Map a helper process exit code to its result.
#[cfg_attr(not(windows), allow(dead_code))]
#[must_use]
pub const fn result_from_exit_code(code: i32) -> ApoHelperResult {
    match code {
        0 => ApoHelperResult::Changed,
        2 => ApoHelperResult::Nothing,
        3 => ApoHelperResult::PendingRemoval,
        1223 => ApoHelperResult::Cancelled,
        10 => ApoHelperResult::Refused,
        other => ApoHelperResult::Failed(if other < 0 { 1 } else { other as u32 }),
    }
}

/// What a finished helper run asks the controller to do next, kept with the run while its
/// thread works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApoRun {
    /// The verb run.
    pub command: ApoCommand,
    /// Set the saved output choice to `apo` when the run succeeded (the set-up action and a click
    /// on entry 1 while not set up).
    pub select_on_success: bool,
    /// Set the saved input choice to `apo` when the run succeeded (1.2.1 Audio input tab).
    pub select_input_on_success: bool,
    /// For `remove`: whether the engine was told to disengage with a temporary mode, which is
    /// restored after the helper finishes.
    pub restore_engine_mode: bool,
    /// The run targets the microphone input side (1.2.1): input completion and `mic_apo_due`
    /// hold, and removal uses `--capture-only` rather than `--render-only`.
    pub input: bool,
    /// The microphone of an input set-up or repair, where the user agreed to choices on a certain
    /// one; `None`: the one selected.
    pub microphone: Option<String>,
}

/// The result of a thread's helper run, sent back to the controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApoRunResult {
    /// The run that finished.
    pub run: ApoRun,
    /// How the helper ended.
    pub result: ApoHelperResult,
}

/// How the controller spawns a helper run: the real thread spawner, or a test seam that returns
/// `None` to exercise spawn failure.
pub type ApoSpawn = fn(
    ApoRun,
    ApoHelperRequest,
    fn(ApoHelperRequest) -> ApoHelperResult,
    Option<Duration>,
) -> Option<crossbeam_channel::Receiver<ApoRunResult>>;

/// Spawn the helper run on its own thread: the default behind [`App::start_apo_run`], replaceable
/// by a test seam so spawn failure is testable without exhausting system threads. `None` when
/// the thread could not be spawned.
#[must_use]
pub fn spawn_apo_helper(
    run: ApoRun,
    request: ApoHelperRequest,
    runner: fn(ApoHelperRequest) -> ApoHelperResult,
    wait_before: Option<Duration>,
) -> Option<crossbeam_channel::Receiver<ApoRunResult>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("crossfx-apo-helper".to_owned())
        .spawn(move || {
            if let Some(wait) = wait_before {
                std::thread::sleep(wait);
            }
            let result = runner(request);
            let _ = tx.send(ApoRunResult { run, result });
        });
    spawned.ok().map(|_| rx)
}

impl App {
    /// Whether the elevated helper is running now (the pane disables the APO actions).
    #[must_use]
    pub const fn apo_busy(&self) -> bool {
        self.apo_busy
    }

    /// `--status --json`'s `apo.registered_by` and `apo.pending_removal`, read from the helper's
    /// `EngineState` on Windows (a test's seam elsewhere).
    pub(super) fn refresh_apo_record(&mut self) {
        self.apo_record = (self.read_apo_record)();
    }

    /// Start `request` on a background thread. The runner is the machine's own or a test's seam;
    /// one helper runs at a time. Returns whether the run actually started; on a thread spawn
    /// failure the engine is refreshed (and its saved mode restored when the run was a removal
    /// that had suspended it) so `apo_suspended` is never left behind.
    pub(super) fn start_apo_run(&mut self, run: ApoRun, request: ApoHelperRequest) -> bool {
        if self.apo_busy {
            log::info!("an APO helper run is already in progress; not starting another");
            return false;
        }
        self.apo_busy = true;
        if run.command == ApoCommand::Remove {
            self.microphone_run = None;
        }
        if run.input && matches!(run.command, ApoCommand::Register | ApoCommand::Repair) {
            self.apo_input_setup = true;
            self.microphone_run = None;
            self.begin_microphone_run(run.microphone.as_deref());
        }
        // A set-up or a repair registers the capture APO on the microphone in use now, and a
        // removal in the Audio input tab is that microphone's: the user's word on it, whoever
        // chose it. Not on one that cannot have the effect: nothing is decided about it here. Nor
        // from the output's options, which promise to change what is ticked there and nothing else:
        // the record would give the microphone that is set up away before the prompt is answered.
        if self.microphone_run.is_none()
            && !self.effect_setup.runs_for_output()
            && (run.input || run.command != ApoCommand::Remove)
            && self.audio_input.as_ref().is_some_and(|resolution| {
                matches!(
                    resolution.facts.selected,
                    crossfx_core::audio_mode::SelectedMicrophone::Eligible { .. }
                )
            })
        {
            self.users_microphone = self
                .apo_microphone
                .as_ref()
                .and_then(|snapshot| snapshot.endpoint.clone());
        }
        // Path E finds its due capture microphone in `HKCU\Software\CrossFX\Mode`: write it
        // synchronously before the helper starts (plan 2.2, and 1.2.1 input setup).
        self.note_mode_record();
        // CrossFX's own hold on the microphone, for its live meters, would be somebody recording
        // to the helper, which then leaves the audio service alone.
        let held = self.microphone_held;
        self.hold_microphone_as_needed();
        let wait_before = if run.command == ApoCommand::Remove {
            Some(APO_REMOVE_DISENGAGE_WAIT)
        } else {
            (held && !self.microphone_held).then_some(APO_LET_GO_WAIT)
        };
        // The helper takes the microphone from the record. Choices agreed to for one are never
        // carried out on another that a failed write left there.
        let recorded = run.microphone.is_none() || self.microphone_run_recorded();
        let spawned = recorded
            .then(|| (self.apo_spawn)(run.clone(), request, self.run_apo_helper, wait_before))
            .flatten();
        match spawned {
            Some(rx) => {
                self.apo_helper = Some(rx);
                self.apo_run = Some(run);
                true
            }
            None => {
                log::warn!(
                    "the APO helper was not started: {}",
                    if recorded {
                        "no thread for it"
                    } else {
                        "its microphone could not be recorded"
                    }
                );
                self.apo_helper = None;
                self.apo_busy = false;
                self.await_apo_completion(run.input, false);
                self.apo_input_setup = false;
                self.apo_run = None;
                if run.input {
                    self.end_microphone_run(None);
                }
                self.hold_microphone_as_needed();
                if recorded || !self.say_not_possible() {
                    self.raise_notice(Words::new(modes::apo_missing_notice));
                }
                self.send(UiToAudio::RefreshApo);
                if run.command == ApoCommand::Remove && run.restore_engine_mode {
                    self.send(UiToAudio::SetAudioMode(self.settings.audio_mode.clone()));
                }
                self.note_mode_record();
                false
            }
        }
    }

    /// Entry 1's «Настроить…» (or its row clicked while not set up) after the confirmation: the
    /// helper registers the APO with `--restart-audio`, and on success the saved choice becomes
    /// `apo` (rev 4 R4-D42).
    pub fn start_apo_set_up(&mut self) {
        self.start_apo_set_up_for(false);
    }

    /// Audio input tab's "Set up…" (1.2.1): only the capture APO is registered (helper
    /// `register --capture-only`); on success the saved input choice becomes `apo`.
    pub fn start_input_apo_set_up(&mut self) {
        self.start_apo_set_up_for(true);
    }

    fn start_apo_set_up_for(&mut self, input: bool) {
        let mut request = ApoHelperRequest::new(ApoCommand::Register);
        request.capture_only = input;
        let run = ApoRun {
            command: ApoCommand::Register,
            select_on_success: !input,
            select_input_on_success: input,
            restore_engine_mode: false,
            input,
            microphone: None,
        };
        let _ = self.start_apo_run(run, request);
    }

    /// Entry 1's «Восстановить» / «Запустить сейчас…» after the confirmation: the helper repairs
    /// the registration with `--restart-audio` (path E).
    pub fn start_apo_repair(&mut self) {
        self.start_apo_repair_for(false);
    }

    /// Audio input tab's "Restore"/"Start now…" (1.2.1): capture only.
    pub fn start_input_apo_repair(&mut self) {
        self.start_apo_repair_for(true);
    }

    fn start_apo_repair_for(&mut self, input: bool) {
        let mut request = ApoHelperRequest::new(ApoCommand::Repair);
        request.capture_only = input;
        let run = ApoRun {
            command: ApoCommand::Repair,
            select_on_success: false,
            select_input_on_success: false,
            restore_engine_mode: false,
            input,
            microphone: None,
        };
        let _ = self.start_apo_run(run, request);
    }

    /// Entry 1's «Удалить APO…» after the confirmation. While the helper runs every APO action
    /// is disabled, so a busy click returns before anything is sent. Only when the helper run
    /// actually started does the engine get `UiToAudio::DisengageApoOutput` (only the render
    /// side; the saved setting is not changed); the helper's `remove --render-only
    /// --restart-audio` follows after its disengage wait, and
    /// `RefreshApo` re-reads the facts after. The saved choice stays as it was.
    pub fn start_apo_remove(&mut self) {
        if self.apo_busy {
            log::info!("an APO helper run is already in progress; ignoring the remove action");
            return;
        }
        let saved = self.settings.audio_mode.chosen();
        let restore_engine_mode = !saved.is_auto();
        let mut request = ApoHelperRequest::new(ApoCommand::Remove);
        request.render_only = true;
        let run = ApoRun {
            command: ApoCommand::Remove,
            select_on_success: false,
            select_input_on_success: false,
            restore_engine_mode,
            input: false,
            microphone: None,
        };
        if self.start_apo_run(run, request) {
            self.send(UiToAudio::DisengageApoOutput);
        }
    }

    /// Audio input tab's "Remove APO…" (1.2.1): only the capture registration is removed.
    pub fn start_input_apo_remove(&mut self) {
        if self.apo_busy {
            log::info!("an APO helper run is already in progress; ignoring the remove action");
            return;
        }
        let mut request = ApoHelperRequest::new(ApoCommand::Remove);
        request.capture_only = true;
        let run = ApoRun {
            command: ApoCommand::Remove,
            select_on_success: false,
            select_input_on_success: false,
            restore_engine_mode: false,
            input: true,
            microphone: None,
        };
        if self.start_apo_run(run, request) {
            self.send(UiToAudio::DisengageApoInput);
        }
    }

    /// Whether the engine still has to see the end of a run that has just ended. The end of an
    /// earlier microphone's run is waited for on: an output's run is no word on that one, and
    /// without the wait nothing would ever take [`Self::microphone_run`] off the record.
    fn await_apo_completion(&mut self, input: bool, completing: bool) {
        if input || self.microphone_run.is_none() {
            self.apo_completion_pending = completing;
            self.apo_input_completion = completing && input;
        }
    }

    /// Take a finished helper run's result, when its thread has finished: notices, `RefreshApo`
    /// and the choice that follows (called from [`App::poll_audio_at`]). Returns whether a run
    /// finished this tick.
    pub(super) fn poll_apo_helper(&mut self) -> bool {
        let Some(rx) = &self.apo_helper else {
            return false;
        };
        let finished = match rx.try_recv() {
            Ok(result) => result,
            Err(crossbeam_channel::TryRecvError::Empty) => return false,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                // The thread died without sending: nothing changed. The engine is refreshed and
                // its saved mode restored if the lost run was a removal that suspended it, so
                // `apo_suspended` is never left behind.
                self.apo_helper = None;
                self.apo_busy = false;
                self.apo_input_setup = false;
                let run = self.apo_run.take();
                let input = run.as_ref().is_some_and(|run| run.input);
                self.await_apo_completion(input, false);
                if input {
                    self.end_microphone_run(None);
                }
                self.hold_microphone_as_needed();
                self.effect_run_ended(&ApoHelperResult::Failed(1));
                self.raise_notice(Words::new(|| modes::apo_failed_notice(1)));
                self.send(UiToAudio::RefreshApo);
                if run
                    .as_ref()
                    .is_some_and(|run| run.command == ApoCommand::Remove && run.restore_engine_mode)
                {
                    self.send(UiToAudio::SetAudioMode(self.settings.audio_mode.clone()));
                }
                self.note_mode_record();
                return true;
            }
        };
        self.apo_helper = None;
        self.apo_busy = false;
        let completing = finished.result.succeeded()
            && matches!(
                finished.run.command,
                ApoCommand::Register | ApoCommand::Repair
            );
        self.await_apo_completion(finished.run.input, completing);
        self.apo_input_setup = false;
        self.apo_run = None;
        // The engine may still have to see the end of an earlier microphone's run: how the output's
        // ended is no word on that one.
        if finished.run.input {
            self.end_microphone_run(Some(&finished.result));
        }
        self.hold_microphone_as_needed();
        self.refresh_apo_record();
        log::info!(
            "APO helper {} ended: {:?}",
            finished.run.command.verb(),
            finished.result
        );
        let said = self.effect_run_ended(&finished.result);
        match &finished.result {
            _ if said => {}
            ApoHelperResult::Cancelled => {
                self.raise_notice(Words::new(modes::apo_cancelled_notice));
            }
            ApoHelperResult::Missing => {
                self.raise_notice(Words::new(modes::apo_missing_notice));
            }
            ApoHelperResult::Timeout => {
                self.raise_notice(Words::new(modes::apo_timeout_notice));
            }
            ApoHelperResult::Refused => {
                self.raise_notice(Words::new(|| modes::apo_failed_notice(10)));
            }
            ApoHelperResult::Failed(code) => {
                let code = *code;
                self.raise_notice(Words::new(move || modes::apo_failed_notice(code)));
            }
            ApoHelperResult::Changed
            | ApoHelperResult::Nothing
            | ApoHelperResult::PendingRemoval => {}
        }
        // The engine re-probes the facts, clears its load verdict and resolves; the saved choice
        // goes back for `remove` when the temporary engine-only mode had replaced it.
        self.send(UiToAudio::RefreshApo);
        if finished.result.succeeded() {
            match finished.run.command {
                ApoCommand::Register if finished.run.select_on_success => {
                    self.set_audio_mode(AudioMode::Apo);
                }
                ApoCommand::Register | ApoCommand::Repair
                    if finished.run.select_input_on_success =>
                {
                    self.set_audio_input_mode(AudioInputMode::Apo);
                }
                ApoCommand::Remove => {
                    if finished.run.restore_engine_mode {
                        self.send(UiToAudio::SetAudioMode(self.settings.audio_mode.clone()));
                    }
                    if self.apo_record.pending_removal {
                        self.raise_notice(Words::new(modes::apo_removal_pending_notice));
                    }
                }
                _ => {}
            }
        } else if finished.run.command == ApoCommand::Remove && finished.run.restore_engine_mode {
            // A failed or cancelled removal leaves the effect where it was: put the saved mode
            // back for the engine too.
            self.send(UiToAudio::SetAudioMode(self.settings.audio_mode.clone()));
        }
        self.note_audio_mode();
        self.note_audio_input();
        self.note_apo();
        if !completing {
            // Every failed/cancelled/disconnected run recomputes the paper record now: a stale
            // due written before the UAC prompt must not leave the capture-removal task armed for
            // a microphone that was never registered. A successful register/repair keeps it
            // until `adopt_audio_mode` or the new capture snapshot resolves the new state.
            self.note_mode_record();
        }
        true
    }
}

/// What the controller reads from the helper's readable `EngineState` for the status object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApoRecordInfo {
    /// `RegisteredBy`: the run id that registered the APO, when present and not empty.
    pub registered_by: Option<String>,
    /// `PendingRemoval = 1`: phase 2 waits for a Windows restart.
    pub pending_removal: bool,
}

/// The default registry reader: none (no facts) off Windows.
#[must_use]
pub fn no_apo_record() -> ApoRecordInfo {
    ApoRecordInfo::default()
}

/// The registry reader a real run uses; a test's writer never reads the machine's `EngineState`.
#[must_use]
pub fn read_record_for(persist: bool) -> fn() -> ApoRecordInfo {
    #[cfg(windows)]
    {
        if persist {
            crate::win::apo_state::read_record
        } else {
            no_apo_record
        }
    }
    #[cfg(not(windows))]
    {
        let _ = persist;
        no_apo_record
    }
}

/// The helper runner a real run uses; a test's controller never starts an elevated process unless
/// it installs a seam of its own.
#[must_use]
pub fn run_helper_for(persist: bool) -> fn(ApoHelperRequest) -> ApoHelperResult {
    if persist { run_helper } else { fake_helper }
}

fn fake_helper(_request: ApoHelperRequest) -> ApoHelperResult {
    ApoHelperResult::Missing
}

/// The capture-removal task waker a real run uses; a no-op in tests (no process is spawned).
#[must_use]
pub fn wake_capture_for(persist: bool) -> fn() {
    #[cfg(windows)]
    {
        if persist {
            crate::win::apo_state::wake_capture_removal
        } else {
            no_wake
        }
    }
    #[cfg(not(windows))]
    {
        let _ = persist;
        no_wake
    }
}

fn no_wake() {}

/// The calibration wizard's capture-hold acknowledgement arrived: let the wizard decide and
/// carry out its commands (a failure releases the hold once; a confirmation lets it measure).
pub(super) fn capture_apo_hold_heard(
    app: &mut App,
    token: u64,
    outcome: crossfx_core::apo::CaptureApoHoldOutcome,
) {
    let Some(mut wizard) = app.calibration.take() else {
        return;
    };
    let commands = wizard.hold_outcome(token, outcome, std::time::Instant::now());
    app.calibration = Some(wizard);
    app.carry_out_calibration(commands);
}

/// Run the elevated helper as the user's administrator token and wait for it, bounded by
/// [`APO_HELPER_TIMEOUT`]. No test calls this: the app's test constructors replace it.
#[cfg(windows)]
pub fn run_helper(request: ApoHelperRequest) -> ApoHelperResult {
    crate::win::apo_state::run_helper(request)
}

/// Off Windows there is no helper; the action is never offered, and a test seam is used instead.
#[cfg(not(windows))]
pub fn run_helper(_request: ApoHelperRequest) -> ApoHelperResult {
    ApoHelperResult::Missing
}
