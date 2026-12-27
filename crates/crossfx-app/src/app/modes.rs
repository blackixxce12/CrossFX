//! The sound mode in the controller (item 3.5; the selector design §7.0, §7.7–§7.9): the choice,
//! the engine's resolution of it, and what follows from that resolution — notices N7, E3 and A9,
//! and the `audio_mode` of `--status` and `--watch`.
//!
//! - **The choice** is [`crossfx_core::Settings::audio_mode`], set from the selector (S2) and by
//!   `--audio-mode` through [`App::set_audio_mode`], saved, and sent to the engine, which resolves
//!   it on the facts it reads ([`crossfx_core::audio_mode::resolve`]) and answers with
//!   `AudioToUi::AudioMode` whenever the resolution changes ([`App::adopt_audio_mode`]).
//! - **N7** is raised when an explicit choice cannot run and CrossFX runs another entry, once per
//!   change of that pair: not again for a resolution that only moved another entry's reason.
//! - **E3** is the notice of no mode at all, raised on the engine's "no virtual device" error:
//!   1.0's text with VB-CABLE's link, or, where the FxSound driver CrossFX's setup installs can be
//!   offered, the driver variant with CrossFX's releases ([`crossfx_ui::modes`]); where the APO
//!   could run again, what brings it back ([`apo_remedy`]).
//! - **N4, N5** (the driver design's, `super::driver`) follow from the same resolutions: the
//!   driver the effective entry ran on lost, or R11's install that did not start after its
//!   restart. Where one is raised, N7 for the same change is not.
//! - **A9** is decided at the first resolution of a run whose settings file came from 1.0 (the
//!   key `audio_mode_notice` absent, D34): shown once where 1.1 runs another family of mode than
//!   1.0 would have on the same facts without the driver CrossFX's setup installed, and recorded
//!   either way — except at a start that decides nothing ([`A9::Undecided`]), which writes no key.
//!   Shown means seen: at a hidden start it waits for the window, and `shown` is written only
//!   once it has been in sight (fix round 1 of wave 4, pb3); a run that never shows it writes
//!   nothing, and the next start decides again. A file that could not be read is never decided
//!   on (pa4: `Settings::load_from` hands out the defaults of a file 1.1 creates).
//!
//! Linux has no sound modes: the engine never resolves one, so none of this is ever raised there,
//! and `--audio-mode` only saves the choice.

use std::time::{Duration, Instant};

use crossfx_core::apo::MIC_ON_CABLE;
use crossfx_core::audio_mode::{
    A9, Entry, InputEntry, InputPath, InputReason, InputResolution, Reason, Resolution,
    SelectedMicrophone, Unavailable, UpgradeNotice, a9,
};
use crossfx_core::i18n::tr;
use crossfx_core::messages::UiToAudio;
use crossfx_core::microphone_fit::MicrophoneFit;
use crossfx_core::{AudioInputMode, AudioMode, PLATFORM};
use crossfx_ui::dialogs::settings::SettingsState;
use crossfx_ui::modes::{self, APO_CALLS_NOTICE, Halt, ModesPane};
use crossfx_ui::modes::{APO_REMEDY_NOT_LOADED, APO_REMEDY_NOT_SET_UP, APO_REMEDY_RESTART_PENDING};
use crossfx_ui::state::NoticeLink;

use super::App;
use super::driver::Aside;
use super::words::Words;
use crate::commands::{ApoStatus, AudioInputStatus, AudioModeStatus};

/// The note `--audio-mode` writes on stderr on a platform without sound modes.
pub const NO_AUDIO_MODES: &str = "sound modes exist on Windows only: the choice is saved and \
                                  changes nothing here";

/// The note `--audio-mode=apo` writes on stderr on Windows (rev 4 R4-D42; output/input split
/// 1.2.1): deterministic, no administrator prompt from the command line; the APO is set up in
/// Settings by its confirmation.
pub const APO_NEEDS_SETUP_NOTE: &str = "APO mode is saved. Set it up in Settings > Experimental \
                                         > Audio output, where CrossFX asks for confirmation and \
                                         administrator permission; it uses another mode until then.";

/// The note `--audio-input-mode=apo` writes on stderr on Windows (1.2.1): saved, set up in the
/// Audio input tab by its confirmation; no administrator prompt from the command line.
pub const INPUT_APO_NEEDS_SETUP_NOTE: &str = "Audio input APO is saved. Set it up in Settings > \
                                               Experimental > Audio input, where CrossFX asks for \
                                               confirmation and administrator permission; until \
                                               then the microphone is not processed by the APO.";

/// How long the window waits for the APO to come back before it says that nothing can play: longer
/// than the audio service takes to start again, and than the engine's first five tries to read the
/// devices of one that has not.
pub(super) const NO_MODE_WAIT: Duration = Duration::from_secs(8);

/// What N7 says for `resolution`: the explicit choice that cannot run and the entry CrossFX runs
/// instead, or `None` — for `auto`, for a choice that runs, and where nothing runs at all, which is
/// E3's to say.
fn n7_of(resolution: &Resolution) -> Option<(Unavailable, Entry)> {
    Some((resolution.unavailable?, resolution.effective?))
}

/// What brings the APO back where nothing runs for want of it, said instead of the advice to
/// install a cable: a restart it waits for, or, unless a cable or a driver is what was chosen, the
/// buttons in the settings. `None` where the APO cannot be the remedy, or was turned down.
fn apo_remedy(resolution: &Resolution) -> Option<Words> {
    let apo = &resolution.facts.apo;
    let wanted = matches!(resolution.chosen.chosen(), AudioMode::Auto | AudioMode::Apo);
    match apo.reason()? {
        Reason::RestartPending => Some(Words::new(|| tr(APO_REMEDY_RESTART_PENDING))),
        Reason::ApoNotLoaded if wanted => Some(Words::new(|| tr(APO_REMEDY_NOT_LOADED))),
        Reason::ApoNotSetUp if wanted && !apo.removed_by_user => {
            Some(Words::new(|| tr(APO_REMEDY_NOT_SET_UP)))
        }
        _ => None,
    }
}

impl App {
    /// The sound mode as the engine last resolved it; `None` before it first said, without an
    /// engine, and on Linux.
    #[must_use]
    pub const fn audio_mode(&self) -> Option<&Resolution> {
        self.audio_mode.as_ref()
    }

    /// Whether the output runs through the APO now — the mode in effect, not the one chosen: with
    /// `apo` chosen and unavailable the sound goes by another way, and that way's rules hold.
    #[must_use]
    pub fn output_runs_the_apo(&self) -> bool {
        self.audio_mode
            .as_ref()
            .is_some_and(|resolution| resolution.effective == Some(Entry::Apo))
    }

    /// The `audio_mode` of `--status` and `--watch`: `None` where [`App::audio_mode`] is.
    #[must_use]
    pub fn audio_mode_status(&self) -> Option<AudioModeStatus> {
        if !PLATFORM.audio_modes {
            return None;
        }
        self.audio_mode
            .as_ref()
            .map(|resolution| AudioModeStatus::of(resolution, self.waits_for_the_original()))
    }

    /// The audio input resolution as the engine last sent it (Windows, 1.2.1).
    #[must_use]
    pub const fn audio_input(&self) -> Option<&InputResolution> {
        self.audio_input.as_ref()
    }

    /// The `audio_input` object of `--status` and `--watch`.
    #[must_use]
    pub fn audio_input_status(&self) -> Option<AudioInputStatus> {
        if !PLATFORM.audio_modes {
            return None;
        }
        self.audio_input.as_ref().map(AudioInputStatus::of)
    }

    /// Queue the `audio_input` watch event when it changed.
    pub(super) fn note_audio_input(&mut self) {
        self.note(|published, app| published.audio_input(app.audio_input_status()));
    }

    /// Choose the microphone's audio input mode (Settings > Experimental > Audio input,
    /// `--audio-input-mode`, 1.2.1): saved and sent to the engine; independent of the output mode.
    pub fn set_audio_input_mode(&mut self, mode: AudioInputMode) {
        if self.settings.audio_input_mode != mode {
            self.settings.audio_input_mode = mode.clone();
            self.persist_settings();
        }
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::SetAudioInputMode(mode));
        }
        self.refresh_microphone_cable();
    }

    /// What `--audio-input-mode=<mode>` adds on stderr, without failing.
    #[must_use]
    pub fn audio_input_note(&self, mode: &AudioInputMode) -> Option<String> {
        if !PLATFORM.audio_modes {
            return Some(NO_AUDIO_MODES.to_owned());
        }
        (*mode == AudioInputMode::Apo).then(|| INPUT_APO_NEEDS_SETUP_NOTE.to_owned())
    }

    /// The name of the microphone the capture APO is for, as the engine last said, while listed.
    fn effects_microphone(&self) -> Option<String> {
        let id = self.apo_microphone.as_ref()?.endpoint.as_deref()?;
        self.state
            .devices
            .iter()
            .find(|device| {
                device.direction == crossfx_core::DeviceDirection::Input && device.name == id
            })
            .map(|device| device.description.clone())
    }

    /// The microphones of the device list with what the engine said of the APO on each, in the
    /// list's order and by its names: a cable's recording side is none of them.
    fn listed_microphones(&self) -> Vec<MicrophoneFit> {
        let Some(snapshot) = &self.apo_microphone else {
            return Vec::new();
        };
        self.state
            .devices
            .iter()
            .filter(|device| device.direction == crossfx_core::DeviceDirection::Input)
            .filter_map(|device| {
                let fit = snapshot
                    .microphones
                    .iter()
                    .find(|fit| fit.endpoint == device.name)?;
                Some(MicrophoneFit {
                    name: device.description.clone(),
                    ..fit.clone()
                })
            })
            .collect()
    }

    /// Bring the marks of the main window's microphone list up to date.
    pub(super) fn mark_microphones(&mut self) {
        // By the engine's word alone, not the device list's: the two arrive one after the other.
        let marked = self.apo_microphone.as_ref().map_or_else(Vec::new, |told| {
            let pane = ModesPane {
                input: self.audio_input.clone(),
                microphones: told.microphones.clone(),
                ..ModesPane::default()
            };
            let ids = told.microphones.iter().map(|fit| &fit.endpoint);
            ids.filter(|id| {
                pane.microphone_mark(id, &self.settings.audio_input_mode)
                    .is_some()
            })
            .cloned()
            .collect()
        });
        if self.state.microphones_without_apo != marked {
            self.state.microphones_without_apo = marked;
        }
    }

    /// Choose the microphone of device id `id`, from the Settings: the main window's pick.
    ///
    /// The Settings name other microphones where the APO cannot be used on the selected one, for
    /// the APO's sake. Where nothing but a cable that is not there would process the picked one,
    /// the APO is chosen with it: the pick alone would be refused.
    pub(super) fn pick_microphone(&mut self, id: &str) {
        let index = self.state.devices.iter().position(|device| {
            device.direction == crossfx_core::DeviceDirection::Input && device.name == id
        });
        match index {
            Some(index) => {
                if self.microphone_needs_cable_now()
                    && !self.capture_microphone_pickable()
                    && self.capture_apo_system_supported()
                    && self.apo_microphone.is_some()
                {
                    self.set_audio_input_mode(AudioInputMode::Apo);
                }
                self.select_device(index, crossfx_core::DeviceDirection::Input);
            }
            // Unplugged since the link was drawn.
            None => log::info!("the microphone picked in the settings is gone"),
        }
    }

    /// Take the engine's audio input resolution: keep it, raise the input N7 notice when an
    /// explicit choice newly cannot run and another path runs instead, refresh the microphone
    /// pane and the paper record (`mic_apo_due`), and publish `--watch`.
    pub(super) fn adopt_audio_input(&mut self, resolution: InputResolution) {
        let n7_before = self
            .audio_input
            .as_ref()
            .and_then(|r| r.unavailable.zip(r.effective));
        let n7_now = resolution.unavailable.zip(resolution.effective);
        // What the lane said before is about another path.
        self.microphone_on_cable &= resolution.path == InputPath::Cable;
        self.audio_input = Some(resolution);
        self.clear_apo_completion_when_resolved();
        if let Some((unavailable, effective)) = n7_now
            && Some((unavailable, effective)) != n7_before
        {
            self.raise_notice(Words::new(move || modes::input_n7(unavailable, effective)));
        }
        self.refresh_microphone_cable();
        self.note_mode_record();
        self.note_audio_input();
    }

    /// Whether the effective entry's lane stands aside for the original FxSound now: the selector's
    /// "Waiting: the original FxSound is running" and `audio_mode.waiting`. The detection is the
    /// output lane's own, which the speed modes read too: its warning that the original holds the
    /// device, until it processes again. Every entry of 1.1.0 is a lane, so any effective one waits.
    #[must_use]
    pub fn waits_for_the_original(&self) -> bool {
        self.original_fxsound_running()
            && self
                .audio_mode
                .as_ref()
                .is_some_and(|resolution| resolution.effective.is_some())
    }

    /// What stops the effective entry's lane, in the selector's status words (the selector design
    /// §7.2): the lane held in exclusive mode, CrossFX in another user's session, a program the
    /// user let process the sound, or the original FxSound running — in that order, as the tray's
    /// tooltip has them. `None` while nothing stands in the way.
    #[must_use]
    pub fn modes_halt(&self) -> Option<Halt> {
        if self.exclusive_hold().iter().any(Option::is_some) {
            Some(Halt::ExclusiveUse)
        } else if self.stands_aside() == Some(Aside::AnotherSession) {
            Some(Halt::OtherSession)
        } else if let Some(program) = self.stands_aside_for() {
            Some(Halt::Processor(program.to_owned()))
        } else if self.waits_for_the_original() {
            Some(Halt::WaitingForTheOriginal)
        } else {
            None
        }
    }

    /// The `apo` object of `--status --json`; `None` on Linux (no sound modes). `Some` on Windows
    /// even before the engine first resolves (and `{"shipped": false}` in a build without it).
    #[must_use]
    pub fn apo_status(&self) -> Option<ApoStatus> {
        PLATFORM.audio_modes.then(|| ApoStatus::of(self))
    }

    /// The compared key of the `apo` watch event; `None` on Linux.
    #[must_use]
    pub(crate) fn apo_watch_key(&self) -> Option<crate::commands::ApoWatchKey> {
        if !PLATFORM.audio_modes {
            return None;
        }
        let status = ApoStatus::of(self);
        Some(status.watch_key(self.apo_status.as_ref()))
    }

    /// The latest live APO snapshot, for the status object and the watch key.
    #[must_use]
    pub(crate) fn apo_snapshot(&self) -> Option<&crossfx_core::apo::ApoStatusSnapshot> {
        self.apo_status.as_ref()
    }

    /// The latest live capture APO ("CrossFX microphone") snapshot, for `apo.microphone`, the
    /// watch key, the selector and the microphone pane.
    #[must_use]
    pub(crate) fn apo_microphone_snapshot(
        &self,
    ) -> Option<&crossfx_core::apo::ApoMicrophoneSnapshot> {
        self.apo_microphone.as_ref()
    }

    /// `mic_apo_due` (plan 2.2): the bare braced GUID of the microphone the capture APO is due on
    /// (helper canonical); the empty string when it is due on none; or [`MIC_ON_CABLE`], the one
    /// word that has it taken off. `None` leaves the stored record as it is: nothing is known yet,
    /// or the effect is set up and out of use.
    ///
    /// Only another administrator prompt brings a registration back, and one that is not in use
    /// passes the voice on as it is. So nothing but a cable that the user chose and that does carry
    /// the microphone takes it off here: neither the processing switched off, nor an entry that
    /// cannot run, nor another microphone. The user's own "Remove APO…" and
    /// the uninstaller do not go through the record.
    #[must_use]
    pub fn mic_apo_due(&self) -> Option<String> {
        let due = self.due_microphone()?;
        let set_up = self
            .audio_input
            .as_ref()
            .is_some_and(InputResolution::capture_registered);
        if !due.is_empty() || !set_up {
            return Some(due);
        }
        self.cable_took_the_microphone()
            .then(|| MIC_ON_CABLE.to_owned())
    }

    /// Whether the microphone's sound runs through a virtual cable now, and the user chose it to. A
    /// cable that `auto` found, or that stands in for a chosen APO, can be gone in a moment, and
    /// then the effect is needed again.
    fn cable_took_the_microphone(&self) -> bool {
        self.microphone_on_cable
            && self.settings.audio_input_mode.chosen() == AudioInputMode::Cable
            && self.audio_input.as_ref().is_some_and(|resolution| {
                resolution.path == InputPath::Cable
                    && resolution.chosen.chosen() == AudioInputMode::Cable
            })
    }

    /// The engine's status of the microphone's lane, for [`Self::cable_took_the_microphone`].
    pub(super) fn note_microphone_lane(&mut self, processing: bool) {
        let on_cable = processing
            && self
                .audio_input
                .as_ref()
                .is_some_and(|resolution| resolution.path == InputPath::Cable);
        if self.microphone_on_cable != on_cable {
            self.microphone_on_cable = on_cable;
            self.note_mode_record();
        }
    }

    /// The microphone the capture APO is due on by the choices and facts alone, the empty string
    /// for none, `None` while that is not known: the engine has not reported any capture snapshot
    /// yet (startup ordering, before the first `ApoMicrophone`), the selected microphone is not
    /// connected, or Windows and not the user chose it.
    fn due_microphone(&self) -> Option<String> {
        // The registration is the installation's. A copy no installer made (the `.zip`) shares the
        // record with an installed CrossFX and can neither use the effect nor set it up again: it
        // says nothing, or trying it out would take the microphone's effect off that installation.
        // Its own processing does not meet the effect: with the installed copy closed that one
        // passes the sound on as it is. Until the engine has said which copy this is, nothing is
        // known either: a start hears of the output first.
        if self
            .audio_input
            .as_ref()
            .is_none_or(|resolution| !resolution.facts.installed)
        {
            return None;
        }
        if !crossfx_core::apo::MIC_APO.shipped() || !self.settings.input_enabled {
            return Some(String::new());
        }
        // The helper reads this record after the administrator prompt, and the engine sees what
        // it did later still: until then it is about the microphone the run was started for.
        if let Some(run) = &self.microphone_run {
            return Some(run.guid.clone());
        }
        let snapshot = self.apo_microphone.as_ref()?;
        // Until the engine has sent the input resolution the path is unknown: preserve the
        // stored due rather than clearing a registration on a startup race.
        let resolution = self.audio_input.as_ref()?;
        // At a start (and hand-over) the engine resolves the capture facts before the input
        // lane has received its device and is enabled, so it briefly reports input_off with
        // `facts.input_enabled == false` while the settings still say the lane is on. That is
        // not the user switching microphone processing off: keep the stored due unknown.
        if matches!(resolution.path, InputPath::None(InputReason::InputOff))
            && self
                .settings
                .lane_enabled(crossfx_core::DeviceDirection::Input)
            && !resolution.facts.input_enabled
        {
            return None;
        }
        let setting_up_input = self.apo_input_setup || self.apo_input_completion;
        let chosen_apo = self.settings.audio_input_mode.chosen() == AudioInputMode::Apo
            || resolution.chosen.chosen() == AudioInputMode::Apo;
        // The selected microphone is not connected right now (a USB microphone unplugged, or not
        // there yet at a start) and nothing else rules the capture APO out. That is not a
        // decision against it: its registration stays in the registry with the device's key, and
        // the next repair is still to find it.
        // An `apo` choice keeps it even while a free cable stands in; `auto` only where it would
        // use the APO once the devices are back.
        let either_cable = self.settings.audio_input_mode.chosen() == AudioInputMode::Cable
            || resolution.chosen.chosen() == AudioInputMode::Cable;
        // The same headset may be the only output too: `auto` then loses the APO output for want
        // of a device, not for another output, and that is no decision either.
        let output_away = !chosen_apo
            && !either_cable
            && !resolution.facts.output_apo
            && !resolution.facts.cable_free
            && self.output_apo_but_for_a_device();
        let apo_expected = !either_cable
            && (chosen_apo
                || output_away
                || (resolution.facts.output_apo && !resolution.facts.cable_free));
        let apo_reason = resolution.status(InputEntry::Apo).reason;
        if apo_reason == Some(InputReason::NoMicrophone) && apo_expected {
            return None;
        }
        let selected = snapshot.endpoint.as_deref().filter(|id| !id.is_empty());
        // Windows moves its default microphone by itself, and the lane follows it: that decides
        // nothing about the registration the user made on another one (V-B-2). Only the user's own
        // word on a microphone, a pick or a set-up, moves the record there, or clears it when that
        // microphone cannot have the effect.
        let users = selected.is_some() && self.users_microphone.as_deref() == selected;
        let unfit = matches!(
            resolution.facts.selected,
            SelectedMicrophone::Ineligible { reason }
                if apo_reason == Some(InputReason::from_endpoint_code(reason))
        );
        // The resolution comes before the snapshot: until the two agree, the reason may be another
        // microphone's than the one the snapshot names.
        let agree = snapshot.path == resolution.path.key()
            && resolution
                .path
                .reason()
                .is_none_or(|reason| snapshot.state == reason.code());
        if unfit && apo_expected && !(users && agree) {
            return None;
        }
        // The maker's effects and switched-off enhancements are for the user to decide about, and
        // where the effect is set up they may have decided already: the first word of the engine
        // after a run can still be from before it.
        if matches!(
            apo_reason,
            Some(InputReason::VendorEffects | InputReason::EnhancementsOff)
        ) && apo_expected
            && selected.is_some_and(|selected| {
                crossfx_core::apo_offers::same_endpoint(selected, self.mode_record.mic_apo_due())
            })
        {
            return None;
        }
        // While an APO helper runs or waits for its resolution, the engine can briefly lose
        // the audio service, microphone or eligibility; do not clear the stored due then:
        // the helper would not find the microphone it is to set up. An explicit cable still
        // clears it.
        let preserve_during_run = (self.apo_busy
            || self.apo_input_setup
            || self.apo_completion_pending
            || self.apo_input_completion)
            && self.settings.audio_input_mode.chosen() != AudioInputMode::Cable;
        let cleared = || {
            if preserve_during_run {
                None
            } else {
                Some(String::new())
            }
        };
        // While an input set-up runs (or waits for its resolution to confirm), the helper must
        // find the selected microphone GUID even if the path before the helper was a cable (for
        // example setting up the APO from Audio input while auto or explicit cable is running).
        if setting_up_input
            && matches!(
                resolution.facts.selected,
                SelectedMicrophone::Eligible { .. }
            )
        {
            return match selected.and_then(crossfx_core::apo::canonical_endpoint_guid) {
                Some(guid) => Some(guid),
                None => cleared(),
            };
        }
        let eligible_due = match resolution.path {
            InputPath::Apo => true,
            InputPath::None(
                InputReason::NotSetUp | InputReason::RestartPending | InputReason::NotLoaded,
            ) => {
                chosen_apo
                    || resolution.intended == Some(InputEntry::Apo)
                    || (resolution.chosen.chosen() == AudioInputMode::Auto
                        && resolution.facts.output_apo)
                    || setting_up_input
            }
            InputPath::None(InputReason::InputOff) | InputPath::Cable | InputPath::None(_) => false,
        };
        if !eligible_due {
            // With the output's device away the microphone itself, still here, may be fine.
            let microphone_ready = matches!(
                apo_reason,
                None | Some(
                    InputReason::NotSetUp | InputReason::RestartPending | InputReason::NotLoaded
                )
            );
            if output_away && microphone_ready {
                return None;
            }
            return cleared();
        }
        if resolution.chosen.chosen() == AudioInputMode::Cable && resolution.unavailable.is_some() {
            // Explicit cable: never the capture APO, even while no free cable exists.
            return cleared();
        }
        let Some(endpoint) = selected else {
            // The resolution has the microphone and the snapshot, which comes after it, does not
            // yet (it was just plugged in): which one it is follows at once.
            return None;
        };
        match crossfx_core::apo::canonical_endpoint_guid(endpoint) {
            Some(guid) => {
                // An empty or unreadable record names no microphone to keep.
                let recorded =
                    crossfx_core::apo::canonical_endpoint_guid(self.mode_record.mic_apo_due());
                (users || recorded.is_none_or(|recorded| recorded == guid)).then_some(guid)
            }
            None => cleared(),
        }
    }

    /// Whether the output is the APO, or would be if a device for it were connected:
    /// `NoEligibleDevice` is all that stands against it, so no other output is in its place by
    /// choice. The output's resolution comes before the input's: with the device back it is the
    /// APO while the input's facts still say otherwise.
    fn output_apo_but_for_a_device(&self) -> bool {
        self.audio_mode.as_ref().is_some_and(|resolution| {
            let mut facts = resolution.facts;
            if facts.apo.reason() == Some(Reason::NoEligibleDevice) {
                facts.apo.eligible_endpoints = 1;
                // With no device none can be listed: what is left of the set-up says it was made.
                facts.apo.registered = facts.apo.registration_present;
            }
            crossfx_core::audio_mode::resolve(&resolution.chosen, &facts).effective
                == Some(Entry::Apo)
        })
    }

    /// Whether this copy's host and install can use the capture APO at all (resolution facts:
    /// build ships it, Windows 11, native x64, installed copy, Smart App Control not enforcing).
    /// No "before resolution assume true" fallback: without facts nothing is promised.
    #[must_use]
    pub fn capture_apo_system_supported(&self) -> bool {
        if !crossfx_core::apo::MIC_APO.shipped() {
            return false;
        }
        if let Some(input) = &self.audio_input {
            return crossfx_core::audio_mode::input_capture_system_supported(&input.facts);
        }
        self.audio_mode.as_ref().is_some_and(|resolution| {
            let apo = resolution.facts.apo;
            apo.shipped && apo.windows_11 && !apo.arm64 && apo.installed && !apo.smart_app_control
        })
    }

    /// Whether the capture APO ("CrossFX microphone") can be selected on the current
    /// microphone: system support and a selected eligible microphone not blocked by
    /// "Your PC's sound along with the microphone". Independent of the output mode and of the
    /// currently resolved input path (1.2.1): the Audio input tab offers the APO choice even
    /// when `auto` now runs the cable or nothing.
    #[must_use]
    pub fn capture_apo_supported(&self) -> bool {
        if !self.capture_apo_system_supported() || self.apo_microphone.is_none() {
            return false;
        }
        self.audio_input.as_ref().is_some_and(|resolution| {
            matches!(
                resolution.facts.selected,
                SelectedMicrophone::Eligible { .. }
            ) && !resolution.facts.pc_sound_in_mic
        })
    }

    /// Whether a microphone may be picked without a virtual cable: the host supports the capture
    /// APO, the input can use or set up the capture APO, and the engine has reported the capture
    /// snapshot.
    #[must_use]
    pub fn capture_microphone_pickable(&self) -> bool {
        self.capture_apo_system_supported()
            && self.capture_microphone_mode()
            && self.apo_microphone.is_some()
    }

    /// Whether the microphone's input can use the capture APO (effective or as its set-up target):
    /// Settings > Microphone allows picking a microphone without a cable in that case.
    #[must_use]
    pub fn capture_microphone_mode(&self) -> bool {
        self.settings.audio_input_mode.chosen() == AudioInputMode::Apo
            || self
                .audio_input
                .as_ref()
                .is_some_and(InputResolution::wants_the_apo)
    }

    /// What the helper's `EngineState` record said for the status: `registered_by` and
    /// `pending_removal`.
    #[must_use]
    pub(crate) fn apo_record_info(&self) -> &super::apo::ApoRecordInfo {
        &self.apo_record
    }

    /// Queue the `apo` event when the compared status changed.
    pub(super) fn note_apo(&mut self) {
        self.note(|published, app| published.apo(app.apo_watch_key(), app.apo_status()));
    }

    /// A successful helper completion keeps `mic_apo_due` through the hand-over race. Clear
    /// that pending hold only once the new state actually confirms: a non-APO effective
    /// resolution ends it, while an APO-effective resolution must wait until the capture
    /// snapshot has moved off the stale pre-setup `lane_mode` (otherwise `mic_apo_due` would
    /// momentarily become empty, and the next repair would not find the microphone).
    pub(super) fn clear_apo_completion_when_resolved(&mut self) {
        if !self.apo_completion_pending {
            return;
        }
        if self.apo_input_completion {
            // Another microphone is selected now: the engine has nothing more to say about the
            // one that was set up.
            if let Some(run) = &self.microphone_run
                && self
                    .apo_microphone
                    .as_ref()
                    .and_then(|snapshot| snapshot.endpoint.as_deref())
                    .is_some_and(|endpoint| endpoint != run.endpoint)
            {
                self.apo_completion_pending = false;
                self.apo_input_completion = false;
                self.microphone_run = None;
                return;
            }
            // An input set-up succeeded: cleared once the input resolution confirms the new
            // state; an APO-effective path also waits until the capture snapshot leaves the
            // stale pre-setup `lane_mode` (so `mic_apo_due` never empties in the hand-over).
            let Some(resolution) = self.audio_input.as_ref() else {
                return;
            };
            // The engine can report one more resolution from before the helper finished (for
            // example a RefreshApo reply that still carries the old choice/facts). Do not let
            // that stale event drop the hold before the new choice's resolution arrives.
            if resolution.chosen.chosen() != self.settings.audio_input_mode.chosen() {
                return;
            }
            if matches!(resolution.path, InputPath::None(InputReason::InputOff))
                && self
                    .settings
                    .lane_enabled(crossfx_core::DeviceDirection::Input)
                && !resolution.facts.input_enabled
            {
                return;
            }
            let stale_lane_mode = self
                .apo_microphone
                .as_ref()
                .is_none_or(|snapshot| snapshot.path == "none" && snapshot.state == "lane_mode");
            let resolved = match resolution.path {
                InputPath::Apo => !stale_lane_mode,
                InputPath::None(InputReason::NotSetUp) => false,
                InputPath::None(InputReason::RestartPending | InputReason::NotLoaded)
                | InputPath::Cable
                | InputPath::None(_) => true,
            };
            if resolved {
                self.apo_completion_pending = false;
                self.apo_input_completion = false;
                self.microphone_run = None;
            }
            return;
        }
        let effective_apo = self
            .audio_mode
            .as_ref()
            .and_then(|resolution| resolution.effective)
            == Some(Entry::Apo);
        if !effective_apo {
            self.apo_completion_pending = false;
            return;
        }
        let stale_lane_mode = self
            .apo_microphone
            .as_ref()
            .is_none_or(|snapshot| snapshot.path == "none" && snapshot.state == "lane_mode");
        if !stale_lane_mode {
            self.apo_completion_pending = false;
        }
    }

    /// Keep the paper record `HKCU\Software\CrossFX\Mode` (Windows) up to date with the saved
    /// choice, the effective entry and `mic_apo_due`; best-effort, a test's writer keeps it in
    /// memory. [`MIC_ON_CABLE`] wakes the hidden capture-removal task best-effort.
    pub(super) fn note_mode_record(&mut self) {
        if !PLATFORM.audio_modes {
            return;
        }
        let mode = self.settings.audio_mode.key().to_owned();
        let due = self.mic_apo_due().or_else(|| {
            // The word stands only while it is true: a removal that has not come about by the time
            // the cable is gone is not to come later.
            let known = self.audio_input.as_ref();
            (self.mode_record.mic_apo_due() == MIC_ON_CABLE
                && known.is_some_and(|input| input.facts.installed)
                && !self.cable_took_the_microphone())
            .then(String::new)
        });
        let changed = if let Some(resolution) = &self.audio_mode {
            self.mode_record.update(
                &mode,
                resolution.effective,
                super::mode_record::now_filetime(),
                due.as_deref(),
            )
        } else {
            // Before the engine has resolved: mirror the saved choice only (never write
            // effective="" ahead of the first resolution).
            self.mode_record.mirror_choice(&mode, due.as_deref())
        };
        // The task has something to do on that word alone.
        if changed && due.as_deref() == Some(MIC_ON_CABLE) {
            (self.wake_capture_task)();
        }
    }

    /// What Settings ▸ Experimental's «Режим звука» draws: the engine's resolution and what stops
    /// the lane, the original FxSound's state and the APO's live facts.
    #[must_use]
    pub fn modes_pane(&self) -> ModesPane {
        let driver_install_available = self.local_driver_install_available();
        let resolution = self.audio_mode.clone();
        let driver_remove_available = resolution.as_ref().is_some_and(|resolution| {
            let cf = resolution.facts.crossfx_driver;
            self.driver_setup.availability.helper_present
                && cf.devnode.is_some()
                && !cf.original_installed
                && !self.driver_original_running()
                && !resolution.facts.outside_console
                && resolution.status(Entry::FxsoundCrossfx).reason != Some(Reason::OtherSession)
        });
        ModesPane {
            resolution,
            halt: self.modes_halt(),
            original_running: self.driver_original_running(),
            apo_busy: self.apo_busy,
            apo_pending_removal: self.apo_record.pending_removal,
            apo: self.apo_status.clone(),
            driver_install_available,
            driver_remove_available,
            driver_busy: self.driver_busy(),
            input: self.audio_input.clone(),
            microphone: self.effects_microphone(),
            microphone_id: self
                .apo_microphone
                .as_ref()
                .and_then(|snapshot| snapshot.endpoint.clone()),
            microphones: self.listed_microphones(),
            former_port: self.knows_former_port(),
            raw_processed: self
                .apo_microphone
                .as_ref()
                .is_some_and(|snapshot| snapshot.raw_processed),
        }
    }

    /// Bring the open Settings pane's copy of the effect's options up to date.
    pub(super) fn copy_effect_setup(&self, state: &mut SettingsState) {
        if state.effect_setup.as_ref() != self.effect_setup_view() {
            state.effect_setup = self.effect_setup_view().cloned();
        }
    }

    /// Bring the open Settings pane's copy of the sound mode up to date: the choice, which
    /// `--audio-mode` and D-Bus-less commands change under an open pane, and the resolution of it.
    pub(super) fn copy_audio_mode(&self, state: &mut SettingsState) {
        if state.settings.audio_mode != self.settings.audio_mode {
            state
                .settings
                .audio_mode
                .clone_from(&self.settings.audio_mode);
        }
        if state.settings.audio_input_mode != self.settings.audio_input_mode {
            state
                .settings
                .audio_input_mode
                .clone_from(&self.settings.audio_input_mode);
        }
        state.audio_input.clone_from(&self.audio_input);
        let pane = self.modes_pane();
        if state.modes != pane {
            state.modes = pane;
        }
    }

    /// Choose the sound mode (Settings > Experimental > Audio mode, `--audio-mode`): saved, and
    /// sent to the engine, which resolves it and answers with the resolution. The choice is kept
    /// whether or not its entry can run now (the selector design §7.5): it comes back when the
    /// entry does.
    pub fn set_audio_mode(&mut self, mode: AudioMode) {
        if self.settings.audio_mode != mode {
            self.settings.audio_mode = mode.clone();
            self.persist_settings();
        }
        if let Some(engine) = &self.engine {
            engine.send(UiToAudio::SetAudioMode(mode));
        }
        self.refresh_microphone_cable();
    }

    /// What `--audio-mode=<mode>` adds on stderr, without failing: on Linux that sound modes are
    /// Windows' only; on Windows for `apo` the deterministic note that the choice is saved and
    /// the APO is set up in Settings by its confirmation — no administrator prompt from the
    /// command line (rev 4 R4-D42). English, like every command-line text.
    #[must_use]
    pub fn audio_mode_note(&self, mode: &AudioMode) -> Option<String> {
        if !PLATFORM.audio_modes {
            return Some(NO_AUDIO_MODES.to_owned());
        }
        (*mode == AudioMode::Apo).then(|| APO_NEEDS_SETUP_NOTE.to_owned())
    }

    /// Take the engine's resolution of the sound mode: keep it, raise N7 when an explicit choice
    /// newly cannot run, decide A9 at the run's first resolution, and tell the stream.
    pub(super) fn adopt_audio_mode(&mut self, resolution: Resolution) {
        let first = self.audio_mode.is_none();
        let latch_before = self.settings.seen_external_fxsound;
        let n7_before = self.audio_mode.as_ref().and_then(n7_of);
        let n7_now = n7_of(&resolution);
        let before = self.audio_mode.replace(resolution.clone());
        if resolution.effective.is_some() {
            self.no_mode_due = None;
            for remedy in [
                Words::new(|| tr(APO_REMEDY_RESTART_PENDING)),
                Words::new(|| tr(APO_REMEDY_NOT_LOADED)),
                Words::new(|| tr(APO_REMEDY_NOT_SET_UP)),
            ] {
                self.take_down_the_notice(&remedy);
            }
        }
        self.note_driver_offer_state(&resolution, latch_before);
        self.clear_apo_completion_when_resolved();
        if first {
            self.decide_a9();
        }
        // The once-only offer after the original FxSound is gone says what to do instead of N7
        // and N4 for the same change: a notice with the "Install driver" button.
        let offer_due = PLATFORM.audio_modes && self.driver_offer_due();
        // The driver lost (N4, N5, N9; the driver design §4.2, §4.9): said instead of N7 where the
        // same change makes both, since it says what happened to the driver and what to do. An
        // explicit removal just said so with its own notice, and one whose helper still runs will:
        // the device goes well before the helper ends.
        let removing = self.driver_setup.removing();
        let quiet_loss = std::mem::take(&mut self.driver_setup.quiet_loss)
            || (removing
                && before.as_ref().and_then(|before| before.effective)
                    == Some(Entry::FxsoundCrossfx));
        let lost =
            !offer_due && !quiet_loss && PLATFORM.audio_modes && self.driver_loss(before.as_ref());
        if !offer_due
            && !lost
            && let Some((unavailable, effective)) = n7_now
            && n7_now != n7_before
            && !(removing && unavailable.entry == Entry::FxsoundCrossfx)
        {
            let local_install = self.local_driver_install_available();
            self.raise_notice(Words::new(move || {
                modes::n7_with(unavailable, effective, local_install)
            }));
        }
        if offer_due {
            let _ = self.maybe_offer_driver_install();
        }
        // The status's `registered_by`/`pending_removal` come from the helper's record; the
        // paper `Mode` record follows every resolution change (rev 4 R4-D42).
        self.refresh_apo_record();
        self.refresh_microphone_cable();
        self.note_mode_record();
        self.maybe_apo_calls_notice();
        self.note_audio_mode();
        self.note_apo();
    }

    /// Notice A10 (rev 4 R4-D42; §7.9): once per run, when APO mode is effective and the
    /// microphone processing is off, tell the user that calls are processed too. A window notice
    /// only — never a startup modal.
    pub(super) fn maybe_apo_calls_notice(&mut self) {
        if self.apo_calls_notified || !PLATFORM.audio_modes {
            return;
        }
        if self.output_runs_the_apo() && !self.settings.input_enabled {
            self.apo_calls_notified = true;
            self.raise_notice(Words::new(|| tr(APO_CALLS_NOTICE)));
        }
    }

    /// Notice A9 (D34), at the first resolution of a run while the settings file has no record of
    /// it (a 1.0 file): shown once, or recorded as not needed; nothing at a start that decides
    /// nothing.
    fn decide_a9(&mut self) {
        if !PLATFORM.audio_modes || self.settings.audio_mode_notice.is_some() {
            return;
        }
        let Some(resolution) = self.audio_mode.as_ref() else {
            return;
        };
        let record = match a9(resolution, &resolution.facts) {
            A9::Undecided => {
                log::info!(
                    "notice A9 waits: the FxSound driver's install waits for its restart, or this \
                     session is not the console's"
                );
                return;
            }
            A9::Checked => UpgradeNotice::Checked,
            A9::Show { now, before } => {
                log::info!("notice A9: 1.0 ran {before}, 1.1 runs {now}");
                // Recorded as shown once it has been in sight (pb3): at a hidden start the window
                // shows it the first time it comes up, and a run that never shows it records
                // nothing, so the next start decides again.
                self.raise_for_the_window(
                    Words::new(move || modes::a9(now, before)),
                    None,
                    Some(super::driver::OnShown::UpgradeShown),
                );
                return;
            }
        };
        self.settings.audio_mode_notice = Some(record);
        self.persist_settings();
    }

    /// Notice E3's driver variant for the engine's error `message`, where it applies: the error is
    /// "no virtual device to play through", and the FxSound driver CrossFX's setup installs can be
    /// offered on the facts the engine last read. `None` keeps 1.0's text and VB-CABLE's link.
    pub(super) fn e3_driver_link(&self, message: &str) -> Option<NoticeLink> {
        let resolution = self.audio_mode.as_ref()?;
        (message == crossfx_audio::AudioError::NoVirtualDevice.to_string()
            && modes::e3_offers_the_driver(&resolution.facts, self.driver_original_running()))
        .then(|| self.driver_install_link(resolution.facts.crossfx_driver.edition))
    }

    /// Whether the engine's error `message` waits [`NO_MODE_WAIT`] before the window says it: no
    /// device to play through, on a copy that can have the APO. The APO goes with the audio service
    /// and is back moments after it, as at the end of a set-up, and a cable is no remedy then.
    pub(super) fn hold_no_mode(&mut self, message: &str, now: Instant) -> bool {
        let hold = message == crossfx_audio::AudioError::NoVirtualDevice.to_string()
            && (self.apo_busy
                || self
                    .audio_mode
                    .as_ref()
                    .is_some_and(|mode| mode.facts.apo.installed));
        if hold {
            self.no_mode_due = Some(now + NO_MODE_WAIT);
        }
        hold
    }

    /// Begin the wait of [`Self::hold_no_mode`] again at `now`, where there is one.
    pub(super) fn wait_for_the_mode_anew(&mut self, now: Instant) {
        if self.no_mode_due.is_some() {
            self.no_mode_due = Some(now + NO_MODE_WAIT);
        }
    }

    /// Say at `now` what [`Self::hold_no_mode`] held, if it is still so. A set-up that runs has its
    /// own end to tell of, and nothing comes back while the system sleeps.
    pub(super) fn tend_no_mode(&mut self, now: Instant) {
        if self.no_mode_due.is_none_or(|due| now < due) {
            return;
        }
        if self.apo_busy || self.sleeping {
            self.wait_for_the_mode_anew(now);
            return;
        }
        self.no_mode_due = None;
        let mode = self.audio_mode.as_ref();
        if mode.is_some_and(|mode| mode.effective.is_some())
            || !self
                .settings
                .lane_enabled(crossfx_core::DeviceDirection::Output)
        {
            return;
        }
        if let Some(text) = mode.and_then(apo_remedy) {
            self.alert(&text, super::alerts::Cause::NoMode);
            self.raise_notice(text);
            return;
        }
        self.say_engine_error(&crossfx_audio::AudioError::NoVirtualDevice.to_string());
    }

    /// Tell the stream the sound mode, if it changed since it last did.
    pub(super) fn note_audio_mode(&mut self) {
        self.note(|published, app| published.audio_mode(app.audio_mode_status()));
    }
}

#[cfg(test)]
mod tests;
