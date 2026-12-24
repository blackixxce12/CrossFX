//! The options of CrossFX's effect on one device, the controller's side: asking the helper what
//! stands in the effect's way there ([`crossfx_core::apo_offers`]), keeping what the user ticked
//! in the dialog ([`crossfx_ui::dialogs::effect_setup`]), and carrying it out.
//!
//! The helper is asked twice about everything. Before, its `plan --json`, which needs no
//! administrator and writes nothing, says what can be offered. After a run that ended well it is
//! asked again, and only what it then shows is called done: the exit code of a run whose
//! microphone was unplugged meanwhile is "nothing to do". After a failed one it is asked too: the
//! helper may have failed at the last step, with what was ticked already in Windows.
//!
//! The device is the one the dialog names, from the tick to the end of the run. A default that
//! Windows moves while the administrator prompt is up neither redirects the run
//! ([`MicrophoneRun`]) nor goes unmentioned.
#![cfg_attr(not(windows), allow(dead_code))]

use crossbeam_channel::{Receiver, TryRecvError};
use crossfx_core::DeviceDirection;
use crossfx_core::apo::{MIC_APO, canonical_endpoint_guid};
use crossfx_core::apo_offers::{
    Consent, DevicePlan, EffectPlan, PlanFailure, PlanReading, Side, same_endpoint,
};
use crossfx_core::apo_vendor::{KEEP_MAX, next_keep};
use crossfx_core::audio_mode::{InputEntry, InputReason};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_ui::dialogs::effect_setup::{
    EffectSetupView, NOT_AS_ASKED_NOTICE, NOT_POSSIBLE_NOTICE, OTHER_MICROPHONE_NOTICE,
    REFUSED_NOTICE, SetupNote,
};
use serde::Deserialize;

use super::App;
use super::apo::{ApoCommand, ApoHelperRequest, ApoHelperResult, ApoRun};
use super::words::Words;

/// Asks the helper for its plan: a process of its own, waited for.
pub type ReadPlan = fn() -> Result<EffectPlan, PlanFailure>;
/// Has a [`ReadPlan`] done elsewhere than on the window's thread; `None`: it could not be.
pub type SpawnRead = fn(ReadPlan) -> Option<Receiver<Result<EffectPlan, PlanFailure>>>;

/// The plan in the helper's JSON.
///
/// # Errors
/// [`PlanFailure::OldHelper`] for the plan of a helper up to 1.2.x, which refuses the switches of
/// the choices; [`PlanFailure::Unreadable`] for anything else that is no plan.
pub fn parse_plan(json: &str) -> Result<EffectPlan, PlanFailure> {
    #[derive(Deserialize)]
    struct Head {
        version: String,
        settings_record: Option<String>,
    }
    let head: Head = serde_json::from_str(json).map_err(|error| {
        log::warn!("the APO helper's plan is not one: {error}");
        PlanFailure::Unreadable
    })?;
    if head.settings_record.is_none() {
        log::info!("the APO helper is {}, without the choices", head.version);
        return Err(PlanFailure::OldHelper(head.version));
    }
    serde_json::from_str(json).map_err(|error| {
        log::warn!("the APO helper's plan cannot be read: {error}");
        PlanFailure::Unreadable
    })
}

/// [`SpawnRead`] on a thread.
pub fn spawn_read(read: ReadPlan) -> Option<Receiver<Result<EffectPlan, PlanFailure>>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::Builder::new()
        .name("crossfx-apo-plan".to_owned())
        .spawn(move || {
            let _ = tx.send(read());
        })
        .ok()
        .map(|_| rx)
}

fn no_plan() -> Result<EffectPlan, PlanFailure> {
    Err(PlanFailure::Missing)
}

/// The reader of a real run; a test's asks no process unless it installs its own.
#[must_use]
pub fn read_plan_for(persist: bool) -> ReadPlan {
    #[cfg(windows)]
    {
        if persist {
            crate::win::apo_state::read_plan
        } else {
            no_plan
        }
    }
    #[cfg(not(windows))]
    {
        let _ = persist;
        no_plan
    }
}

/// Writes `apo_output_due`, the output the next `--output-…` run is about. Returns success.
pub type WriteOutputDue = fn(&str) -> bool;

fn no_output_due(_endpoint: &str) -> bool {
    true
}

/// The writer of a real run; a test's writes no registry.
#[must_use]
pub fn write_output_due_for(persist: bool) -> WriteOutputDue {
    #[cfg(windows)]
    {
        if persist {
            crate::win::apo_state::write_output_due
        } else {
            no_output_due
        }
    }
    #[cfg(not(windows))]
    {
        let _ = persist;
        no_output_due
    }
}

/// The dialog that is up.
#[derive(Debug, Clone)]
struct Open {
    /// The endpoint it is about; `None`: there is no such device now.
    endpoint: Option<String>,
    view: EffectSetupView,
}

/// What was asked of the helper from the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    side: Side,
    endpoint: String,
    name: String,
    consent: Consent,
    /// What the helper's plan showed of the device when it was asked for.
    before: DevicePlan,
}

/// What the helper has run for, until the next plan says what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ran {
    asked: Asked,
    /// It ended with a failure. Whatever the plan shows then is not called done: the microphone
    /// that was due before is due again, and the removal task may take back what was set up.
    failed: bool,
}

/// The state behind the dialog.
#[derive(Debug)]
pub struct EffectSetups {
    pub(super) read: ReadPlan,
    pub(super) spawn: SpawnRead,
    pub(super) write_output_due: WriteOutputDue,
    reading: Option<Receiver<Result<EffectPlan, PlanFailure>>>,
    /// Something changed since `reading` began: its answer is thrown away for a new one.
    outdated: bool,
    open: Option<Open>,
    /// The helper runs for this.
    running: Option<Asked>,
    /// The helper has run for this, and the next plan says what came of it.
    unchecked: Option<Ran>,
    /// The microphone that is not set up and was looked up for a former port, and the answer.
    port_of: Option<(String, bool)>,
}

impl EffectSetups {
    /// The state of a real run (`persist`) or a test's.
    #[must_use]
    pub fn new(persist: bool) -> Self {
        Self {
            read: read_plan_for(persist),
            spawn: spawn_read,
            write_output_due: write_output_due_for(persist),
            reading: None,
            outdated: false,
            open: None,
            running: None,
            unchecked: None,
            port_of: None,
        }
    }

    /// The dialog to draw, while it is up.
    #[must_use]
    pub fn view(&self) -> Option<&EffectSetupView> {
        self.open.as_ref().map(|open| &open.view)
    }

    /// Whether the helper runs for what was asked in the options of the output.
    #[must_use]
    pub(super) fn runs_for_output(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|asked| asked.side == Side::Output)
    }

    /// Whether a plan is being read, for the window to wake for its end.
    #[must_use]
    pub const fn reading(&self) -> bool {
        self.reading.is_some()
    }
}

/// A set-up or repair of the microphone's effect from its start until the engine has seen the
/// end of it. As long as it lasts `mic_apo_due` names its microphone, whichever one Windows has
/// made the default meanwhile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MicrophoneRun {
    /// The endpoint, as the engine names it.
    pub(super) endpoint: String,
    /// Its GUID, as the record names it.
    pub(super) guid: String,
    due_before: String,
    keep_before: Vec<String>,
    users_before: Option<String>,
}

impl App {
    /// The dialog as the Settings pane draws it.
    #[must_use]
    pub fn effect_setup_view(&self) -> Option<&EffectSetupView> {
        self.effect_setup.view()
    }

    /// Whether the helper is being asked for its plan now.
    #[must_use]
    pub const fn effect_plan_reading(&self) -> bool {
        self.effect_setup.reading()
    }

    /// The device `side`'s effect is about now: the microphone the engine has selected, and the
    /// output the effect is on, or the lane plays to.
    fn effect_device(&self, side: Side) -> Option<(String, String)> {
        let (endpoint, direction) = match side {
            Side::Microphone => (
                self.apo_microphone.as_ref()?.endpoint.as_deref(),
                DeviceDirection::Input,
            ),
            Side::Output => (
                self.apo_status
                    .as_ref()
                    .and_then(|status| status.target.as_deref())
                    .or_else(|| self.attached(DeviceDirection::Output)),
                DeviceDirection::Output,
            ),
        };
        let endpoint = endpoint.filter(|id| canonical_endpoint_guid(id).is_some())?;
        Some((endpoint.to_owned(), self.endpoint_name(endpoint, direction)))
    }

    /// The device's name, or its id where the list does not have it.
    fn endpoint_name(&self, endpoint: &str, direction: DeviceDirection) -> String {
        self.state
            .devices
            .iter()
            .find(|device| device.direction == direction && device.name == endpoint)
            .map_or_else(|| endpoint.to_owned(), |device| device.description.clone())
    }

    /// Windows has this microphone connected now.
    fn microphone_connected(&self, guid: &str) -> bool {
        self.state.devices.iter().any(|device| {
            device.direction == DeviceDirection::Input && same_endpoint(&device.name, guid)
        })
    }

    /// Open the dialog for `side`'s device, with nothing ticked, and ask the helper about it.
    pub fn open_effect_setup(&mut self, side: Side) {
        self.effect_setup.open = Some(Open {
            endpoint: None,
            view: EffectSetupView {
                side,
                name: String::new(),
                reading: PlanReading::Unknown,
                ticked: Consent::default(),
                note: None,
            },
        });
        self.look_at_effect_device();
    }

    /// Close the dialog: what was ticked and not asked for is let go of. A run goes on.
    pub fn close_effect_setup(&mut self) {
        self.effect_setup.open = None;
    }

    /// The user ticked something. Only kept: nothing is carried out.
    pub fn tick_effect_setup(&mut self, consent: Consent) {
        if self.apo_busy {
            return;
        }
        if let Some(open) = self.effect_setup.open.as_mut() {
            open.view.ticked = consent;
            open.view.note = None;
        }
    }

    /// Ask the helper about the dialog's device again.
    pub fn reread_effect_setup(&mut self) {
        self.look_at_effect_device();
    }

    /// Point the open dialog at the device in use now, unticked, and read its plan.
    fn look_at_effect_device(&mut self) {
        let Some(side) = self.effect_setup.view().map(|view| view.side) else {
            return;
        };
        let device = self.effect_device(side);
        if let Some(open) = self.effect_setup.open.as_mut() {
            open.view.ticked = Consent::default();
            open.view.reading = if device.is_some() {
                PlanReading::Reading
            } else {
                PlanReading::Device(Box::new(None))
            };
            let (endpoint, name) = device.unzip();
            open.endpoint = endpoint;
            open.view.name = name.unwrap_or_default();
        }
        if self
            .effect_setup
            .open
            .as_ref()
            .is_some_and(|open| open.endpoint.is_some())
        {
            self.read_effect_plan();
        }
    }

    /// Have the helper's plan read. One read at a time: an answer from before this call is not
    /// used.
    fn read_effect_plan(&mut self) {
        if self.effect_setup.reading.is_some() {
            self.effect_setup.outdated = true;
            return;
        }
        self.effect_setup.outdated = false;
        self.effect_setup.reading = (self.effect_setup.spawn)(self.effect_setup.read);
        if self.effect_setup.reading.is_none() {
            log::warn!("the APO helper's plan could not be asked for on a thread");
            self.effect_plan_read(Err(PlanFailure::Unreadable));
        }
    }

    /// While Settings is up: whether a microphone that is not set up is one CrossFX knows from
    /// another port. Asked once for a microphone.
    pub fn look_for_former_port(&mut self) {
        let wanted = self
            .audio_input
            .as_ref()
            .is_some_and(|input| {
                input.status(InputEntry::Apo).reason == Some(InputReason::NotSetUp)
            })
            .then(|| self.effect_device(Side::Microphone))
            .flatten()
            .map(|(endpoint, _)| endpoint);
        let Some(endpoint) = wanted else {
            self.effect_setup.port_of = None;
            return;
        };
        if self.apo_busy
            || self
                .effect_setup
                .port_of
                .as_ref()
                .is_some_and(|(asked, _)| *asked == endpoint)
        {
            return;
        }
        self.effect_setup.port_of = Some((endpoint, false));
        self.read_effect_plan();
    }

    /// The selected microphone is not set up, and is set up in the port it was in before.
    #[must_use]
    pub(super) fn knows_former_port(&self) -> bool {
        self.effect_setup
            .port_of
            .as_ref()
            .is_some_and(|(endpoint, known)| {
                *known
                    && self
                        .apo_microphone
                        .as_ref()
                        .and_then(|snapshot| snapshot.endpoint.as_ref())
                        == Some(endpoint)
            })
    }

    /// The dialog's button: carry out what is ticked, on the device it was ticked for. The
    /// administrator prompt follows; without it nothing changes.
    pub fn apply_effect_setup(&mut self) {
        if self.apo_busy {
            log::info!("an APO helper run is already in progress; ignoring the choices");
            return;
        }
        let Some(open) = self.effect_setup.open.clone() else {
            return;
        };
        let side = open.view.side;
        // With the microphone's processing off none is due, so the helper would be asked about no
        // microphone at all. The options can be open all the same, from Details or from before.
        if side == Side::Microphone && !self.settings.input_enabled {
            self.note_in_effect_setup(tr("Microphone processing is off"));
            return;
        }
        // Consent is about one device: where another took its place since the last tick, the
        // dialog turns to that one, unticked.
        if self.effect_device(side).map(|(endpoint, _)| endpoint) != open.endpoint {
            self.follow_effect_device();
            return;
        }
        let (Some(endpoint), PlanReading::Device(plan)) = (&open.endpoint, &open.view.reading)
        else {
            return;
        };
        let Some(device) = plan.as_ref() else {
            return;
        };
        let consent = match device.request(&open.view.ticked, MIC_APO) {
            Ok(consent) => consent,
            Err(missing) => {
                log::info!("the choices cannot be asked for yet: {missing:?}");
                return;
            }
        };
        let asked = Asked {
            side,
            endpoint: endpoint.clone(),
            name: open.view.name.clone(),
            consent,
            before: device.clone(),
        };
        if side == Side::Output && !(self.effect_setup.write_output_due)(endpoint) {
            self.raise_notice(named(NOT_POSSIBLE_NOTICE, &asked.name));
            return;
        }
        let microphone = side == Side::Microphone;
        // An ordinary set-up is the one the Set up… button makes.
        let command = if microphone && consent.is_empty() {
            ApoCommand::Register
        } else {
            ApoCommand::Repair
        };
        let mut request = ApoHelperRequest::new(command);
        request.capture_only = microphone;
        request.restart_audio = consent.restarts_audio(device);
        request.setup = consent.switches(side);
        let run = ApoRun {
            command,
            select_on_success: false,
            // Set up from here it is chosen, as from the button; one that is set up already is
            // left with the choice there is.
            select_input_on_success: microphone && !device.listed,
            restore_engine_mode: false,
            input: microphone,
            microphone: microphone.then(|| endpoint.clone()),
        };
        self.effect_setup.running = Some(asked);
        if !self.start_apo_run(run, request) {
            self.effect_setup.running = None;
        }
    }

    /// Once a tick: take a finished plan, and keep the open dialog on the device in use.
    pub(super) fn poll_effect_setup(&mut self) {
        if let Some(rx) = &self.effect_setup.reading {
            let answer = match rx.try_recv() {
                Ok(answer) => Some(answer),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(PlanFailure::Unreadable)),
            };
            if let Some(answer) = answer {
                self.effect_setup.reading = None;
                if self.effect_setup.outdated {
                    self.read_effect_plan();
                } else {
                    self.effect_plan_read(answer);
                }
            }
        }
        self.follow_effect_device();
    }

    /// Turn the open dialog to another device when that is the one in use now. Not while the
    /// helper runs for the one it shows.
    fn follow_effect_device(&mut self) {
        if self.apo_busy || self.effect_setup.unchecked.is_some() {
            return;
        }
        let Some(open) = &self.effect_setup.open else {
            return;
        };
        let now = self.effect_device(open.view.side);
        if now.as_ref().map(|(endpoint, _)| endpoint) == open.endpoint.as_ref() {
            return;
        }
        let another = now.is_some() && open.endpoint.is_some();
        self.look_at_effect_device();
        if let Some(open) = self.effect_setup.open.as_mut() {
            open.view.note = (another && open.view.side == Side::Microphone)
                .then_some(SetupNote::OtherMicrophone);
        }
    }

    /// The helper's plan, or why there is none: into the dialog, to the question of the former
    /// port, and as the word on the last run.
    fn effect_plan_read(&mut self, answer: Result<EffectPlan, PlanFailure>) {
        if let Some((endpoint, known)) = self.effect_setup.port_of.as_mut() {
            *known = answer
                .as_ref()
                .ok()
                .and_then(|plan| plan.device(Side::Microphone, endpoint))
                .is_some_and(|device| device.offers.previous_port.is_some());
        }
        let (asked, failed) = self
            .effect_setup
            .unchecked
            .take()
            .map_or((None, false), |ran| (Some(ran.asked), ran.failed));
        // Without a plan nothing is claimed about a run that ended well, either way.
        let met = asked.as_ref().filter(|_| !failed).and_then(|asked| {
            let plan = answer.as_ref().ok()?;
            Some(
                plan.device(asked.side, &asked.endpoint)
                    .is_some_and(|device| asked.consent.met_by(device)),
            )
        });
        if let Some(open) = self.effect_setup.open.as_mut()
            && let Some(endpoint) = &open.endpoint
        {
            open.view.reading = match &answer {
                Ok(plan) => {
                    PlanReading::Device(Box::new(plan.device(open.view.side, endpoint).cloned()))
                }
                Err(failure) => PlanReading::Failed(failure.clone()),
            };
            if met == Some(true)
                && asked
                    .as_ref()
                    .is_some_and(|asked| asked.endpoint == *endpoint)
            {
                open.view.ticked = Consent::default();
                open.view.note = Some(SetupNote::Done);
            }
        }
        if let Some(asked) = asked.as_ref().filter(|_| failed) {
            // Only a plan that shows the device as it was can promise that nothing was changed.
            let untouched = answer
                .as_ref()
                .is_ok_and(|plan| plan.device(asked.side, &asked.endpoint) == Some(&asked.before));
            log::info!(
                "the APO choices for {}: failed, untouched: {untouched}",
                asked.endpoint
            );
            let words = if untouched {
                NOT_POSSIBLE_NOTICE
            } else {
                NOT_AS_ASKED_NOTICE
            };
            self.said_of_effect_setup(words, asked);
            return;
        }
        let (Some(asked), Some(met)) = (asked, met) else {
            return;
        };
        log::info!("the APO choices for {}: carried out: {met}", asked.endpoint);
        if !met {
            self.said_of_effect_setup(NOT_AS_ASKED_NOTICE, &asked);
        } else if asked.side == Side::Microphone
            && self
                .effect_device(Side::Microphone)
                .is_none_or(|(endpoint, _)| endpoint != asked.endpoint)
        {
            self.raise_notice(named(OTHER_MICROPHONE_NOTICE, &asked.name));
        }
    }

    /// Say that what the dialog asked for could not be begun. Returns whether it asked.
    pub(super) fn say_not_possible(&mut self) -> bool {
        let Some(asked) = self.effect_setup.running.take() else {
            return false;
        };
        self.said_of_effect_setup(NOT_POSSIBLE_NOTICE, &asked);
        true
    }

    /// Raise the notice `template` about the device of `asked`, and say it in the dialog too.
    fn said_of_effect_setup(&mut self, template: &'static str, asked: &Asked) {
        self.raise_notice(named(template, &asked.name));
        self.note_in_effect_setup(tr_args(template, &[&asked.name]));
    }

    fn note_in_effect_setup(&mut self, text: String) {
        if let Some(open) = self.effect_setup.open.as_mut() {
            open.view.note = Some(SetupNote::Said(text));
        }
    }

    /// The helper has ended. Returns whether the notice about its result is raised from here: a
    /// run with choices has words of its own for a refusal and, once the plan is read, a failure.
    pub(super) fn effect_run_ended(&mut self, result: &ApoHelperResult) -> bool {
        // Whatever the run did to a microphone, the former port is another question now.
        self.effect_setup.port_of = None;
        let asked = self.effect_setup.running.take();
        let mut said = false;
        if let Some(asked) = asked {
            if result.succeeded() {
                self.effect_setup.unchecked = Some(Ran {
                    asked,
                    failed: false,
                });
            } else if !asked.consent.is_empty() {
                match result {
                    ApoHelperResult::Refused => {
                        self.raise_notice(Words::new(|| tr(REFUSED_NOTICE)));
                        self.note_in_effect_setup(tr(REFUSED_NOTICE));
                        said = true;
                    }
                    ApoHelperResult::Failed(20) => {
                        self.effect_setup.unchecked = Some(Ran {
                            asked,
                            failed: true,
                        });
                        said = true;
                    }
                    _ => {}
                }
            }
        }
        if self.effect_setup.open.is_some() || self.effect_setup.unchecked.is_some() {
            self.read_effect_plan();
        }
        said
    }

    /// Fix the microphone of a set-up or a repair that is about to start, `named` by the dialog
    /// or else the one selected, and spare the one that was due before: until the helper has
    /// succeeded nothing of that is given up, whatever becomes of the prompt.
    pub(super) fn begin_microphone_run(&mut self, named: Option<&str>) {
        let selected = || {
            let eligible = self.audio_input.as_ref().is_some_and(|input| {
                matches!(
                    input.facts.selected,
                    crossfx_core::audio_mode::SelectedMicrophone::Eligible { .. }
                )
            });
            eligible
                .then(|| self.apo_microphone.as_ref()?.endpoint.clone())
                .flatten()
        };
        let Some(endpoint) = named.map(ToOwned::to_owned).or_else(selected) else {
            return;
        };
        let Some(guid) = canonical_endpoint_guid(&endpoint) else {
            return;
        };
        let run = MicrophoneRun {
            endpoint: endpoint.clone(),
            guid,
            due_before: self.mode_record.mic_apo_due().to_owned(),
            keep_before: self.mode_record.mic_apo_keep().to_vec(),
            users_before: self.users_microphone.replace(endpoint),
        };
        let mut keep: Vec<String> = std::iter::once(&run.due_before)
            .chain(&run.keep_before)
            .filter(|kept| !kept.is_empty() && !same_endpoint(kept, &run.guid))
            .cloned()
            .collect();
        keep.truncate(KEEP_MAX);
        self.mode_record.set_mic_apo_keep(keep);
        self.microphone_run = Some(run);
    }

    /// Whether the record that the helper reads names the microphone of the run: it would act on
    /// another one, or on none, if it could not be written.
    pub(super) fn microphone_run_recorded(&self) -> bool {
        self.microphone_run.as_ref().is_none_or(|run| {
            self.mode_record.written() && same_endpoint(self.mode_record.mic_apo_due(), &run.guid)
        })
    }

    /// The microphone's run ended. Failed, cancelled or never started (`None`), everything is as
    /// before it; otherwise the one that was due before is given up, unless it is only unplugged.
    ///
    /// "Nothing to do" is no success to give anything up for: the helper says it of a microphone
    /// that was unplugged under the prompt, too. The one from before stays spared then, which
    /// costs nothing where the other was indeed set up already.
    ///
    /// A helper that did not end in time may still finish: its microphone stays the recorded
    /// one, or the removal task would undo what it does, and the others stay spared.
    pub(super) fn end_microphone_run(&mut self, result: Option<&ApoHelperResult>) {
        if result == Some(&ApoHelperResult::Timeout) {
            self.microphone_run = None;
            return;
        }
        if !result.is_some_and(ApoHelperResult::succeeded) {
            if let Some(run) = self.microphone_run.take() {
                self.users_microphone = run.users_before;
                self.mode_record.set_mic_apo_keep(run.keep_before);
                self.mode_record.restore_mic_apo_due(&run.due_before);
            }
            return;
        }
        if result == Some(&ApoHelperResult::Nothing) {
            return;
        }
        let Some(run) = &self.microphone_run else {
            return;
        };
        let keep = next_keep(
            &run.keep_before,
            Some(&run.due_before),
            &run.guid,
            false,
            &|guid| self.microphone_connected(guid),
        );
        if self.mode_record.set_mic_apo_keep(keep) {
            (self.wake_capture_task)();
        }
    }

    /// The microphones to spare next to `due`, as it becomes the recorded one outside a run.
    pub(super) fn microphones_to_keep(&self, due: &str) -> Vec<String> {
        let users = self
            .users_microphone
            .as_deref()
            .is_some_and(|users| same_endpoint(users, due));
        next_keep(
            self.mode_record.mic_apo_keep(),
            Some(self.mode_record.mic_apo_due()),
            due,
            users,
            &|guid| self.microphone_connected(guid),
        )
    }
}

/// The notice `template` with a device's name, in the language in force when it is shown.
fn named(template: &'static str, name: &str) -> Words {
    let name = name.to_owned();
    Words::new(move || tr_args(template, &[&name]))
}
