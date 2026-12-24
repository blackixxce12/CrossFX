//! What every view of the sound mode says (item 3.5; the selector design §7.2, §7.4, §7.9; the
//! driver design §4.1): the four entries' names, the reasons an entry cannot run, and the notices
//! N7, E3 and A9 the application raises. The Experimental pane's selector, the notices and the
//! tray read these, so that an entry and a reason read the same wherever they are shown.
//!
//! The English texts are the translation keys: [`Entry::label`] and [`Reason::label`] in
//! `crossfx-core`, and the constants here.

use crossfx_core::AudioMode;
use crossfx_core::audio_mode::{
    Edition, Entry, InputEntry, InputPath, InputReason, InputResolution, InputUnavailable,
    ModeFacts, Reason, Resolution, Unavailable,
};
use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::microphone_fit::{MicrophoneFit, MicrophoneObstacle, alternatives};

use crate::dialogs::device_effects::DEVICE_EFFECTS_TITLE;
use crate::dialogs::effect_setup::{OPTIONS, PORT_TICK};
use crate::state::{
    NoticeLink, RULE_BY_APP_HEADING, RULE_BY_APP_LONG, RULE_BY_APP_SHORT, VB_CABLE_EXPLAINED,
};

/// Notice N7 (the selector design §7.9): the explicit choice cannot run, so CrossFX runs another
/// entry. The third `%s` is the reason's label as a sentence of its own, last, never in quotation
/// marks, so its capital letter and any colon inside it read right in every language.
pub const N7: &str = "“%s” is unavailable, so CrossFX uses “%s”. %s.";

/// Notice E3's driver variant (the selector design §7.9): no mode at all, where the FxSound driver
/// CrossFX's setup installs can be offered. Elsewhere E3 is 1.0's text, "No virtual playback
/// device: install VB-CABLE", with VB-CABLE's link.
pub const E3_DRIVER: &str = "No playback device: add the FxSound driver";

/// Notice A9 (the selector design §7.9, D34): once, to a 1.0 user whose sound mode 1.1 changed.
pub const A9: &str = "CrossFX 1.1 now uses “%s” instead of “%s”. To go back, choose it in \
                      Settings > Experimental > Audio output.";

// ---- the driver's notices (the driver design §4.9: N1–N6, N8–N11) ----------------------------

/// N1: another application holds the output lane's virtual device in exclusive mode; the lane
/// stopped and gave the default back, and waits for "Try again" or a change (§4.6).
pub const N1: &str = "Another app is using the virtual device in exclusive mode, so CrossFX \
                      stopped and gave the sound back. Close that app or turn off its exclusive \
                      mode, then click Try again.";
/// N2: another application holds the output lane's real device in exclusive mode.
pub const N2: &str = "The playback device is in exclusive use by another app, so CrossFX is not \
                      processing it. Close that app, then click Try again.";
/// N3: another application holds the microphone, or the cable the microphone lane plays into, in
/// exclusive mode.
pub const N3: &str = "The microphone or its virtual cable is in exclusive use by another app, so \
                      CrossFX is not processing the microphone. Close that app, then click Try \
                      again.";
/// N1 with the devices' names (the driver design rev 2 §4.9; the owner's decision of 2026-12-06):
/// the virtual device held, then the real device the sound went back to, each as the Sound control
/// panel names it. [`N1`] where a name is not known.
pub const N1_NAMED: &str = "Another app is using “%s” in exclusive mode, so CrossFX stopped and \
                            gave the sound back to “%s”. Close that app or turn off its exclusive \
                            mode, then click Try again.";
/// N2 with the real device's name; [`N2`] where it is not known.
pub const N2_NAMED: &str = "“%s” is in exclusive use by another app, so CrossFX is not processing \
                            it. Close that app, then click Try again.";
/// N3 with the name of the device held (the microphone, or the cable the microphone lane plays
/// into); [`N3`] where it is not known.
pub const N3_NAMED: &str = "“%s” is in exclusive use by another app, so CrossFX is not processing \
                            the microphone. Close that app, then click Try again.";
/// N4: the FxSound driver the effective entry ran on is gone (once per loss; in 1.1.0 on every
/// loss, D31). It offers no APO and no administrator prompt.
pub const N4: &str = "The FxSound driver is not installed. Run CrossFX's setup program (or change \
                      the .msi installation) and choose the FxSound driver, or choose another \
                      audio mode.";
/// N4's variant where CrossFX's record had the driver, for the setup program's and the `.zip`'s
/// copies: the `.msi` edition has [`N4_GONE_MSI`], so this text no longer sends anyone to the
/// `.msi` installation (fix round 2 of wave 4, r3).
pub const N4_GONE: &str = "The FxSound driver CrossFX installed is gone, perhaps removed with the \
                           original FxSound. Run CrossFX's setup program and choose the FxSound \
                           driver, or choose another audio mode.";
/// N4's "is gone" in the `.msi` edition (fix round 1 of wave 4, pb5): a change of the `.msi`
/// installation that leaves the FxSound driver selected only checks what CrossFX's record has
/// (`install --owned-only`) and never brings back a device that is gone; clearing the driver in
/// one change and selecting it in the next does, as a new install of the `.msi` does.
pub const N4_GONE_MSI: &str = "The FxSound driver CrossFX installed is gone, perhaps removed with \
                               the original FxSound. To install it again, change CrossFX's \
                               installation twice: clear the FxSound driver, then select it \
                               again. Or choose another audio mode.";
/// N4's exit-30 variant (R11's loss: the driver CrossFX's setup installed with "restart pending"
/// and no working FxSound driver since that restart; answers fix round 3, V2-5). Never with N5.
pub const N4_AFTER_RESTART: &str = "The FxSound driver installed by CrossFX's setup did not start \
                                    after the restart. Run CrossFX's setup program again (or \
                                    change the .msi installation) and choose the FxSound driver, \
                                    or choose another audio mode.";
/// N4 where the local helper and package can install the driver here: the single-click button
/// replaces the advice to run setup or change the .msi installation.
pub const N4_INSTALL: &str = "The FxSound driver is not installed. Choose “Install driver” to \
                              install it, or choose another audio mode.";
/// N4's "is gone" where the local `Install driver` button is offered.
pub const N4_GONE_INSTALL: &str = "The FxSound driver CrossFX installed is gone, perhaps removed \
                                   with the original FxSound. Choose “Install driver” to install \
                                   it again, or choose another audio mode.";
/// N4's exit-30 variant where the local `Install driver` button is offered.
pub const N4_AFTER_RESTART_INSTALL: &str = "The FxSound driver installed by CrossFX's setup did \
                                            not start after the restart. Choose “Install \
                                            driver” to install it again, or choose another \
                                            audio mode.";
/// N5: the driver's device is disabled in Device Manager (problem code 22).
pub const N5_DISABLED_DEVICE: &str = "The FxSound driver's device is disabled in Device Manager.";
/// N5: the driver's endpoint is disabled in Sound settings.
pub const N5_DISABLED_ENDPOINT: &str = "The FxSound driver's device is disabled in Sound settings.";
/// N5: another problem code; `%s` is the code.
pub const N5_PROBLEM: &str = "The FxSound driver is installed but not working (code %s).";
/// N5: the devnode is there with no problem code and no playback device (K3's "no endpoint").
pub const N5_NO_ENDPOINT: &str = "The FxSound driver is installed but has no playback device.";
/// N5's variant for another program's driver (entry 4): CrossFX never changes it.
pub const N5_OTHER: &str = "The FxSound driver installed by another program is not working or is \
                            disabled. CrossFX does not change another program's device.";
/// N6: the engine's own sentence (`crossfx_audio::ORIGINAL_FXSOUND_RUNNING`, translated, as `%s`),
/// ended with each language's own full stop, then the hint about the original's own start with
/// Windows, which names the original (fix round 1 of wave 4, pb1: the two sentences ran together,
/// and the hint's pronoun read as CrossFX). CrossFX never touches the original's settings or its
/// start-up entry (O2).
pub const N6: &str = "%s. To keep the original FxSound from starting with Windows, turn that off \
                      in its own settings.";
/// N8: another program processes the FxSound device's sound (the fight guard: it set the default
/// back each time CrossFX took it), so the output lane stood aside.
pub const N8: &str = "Another program uses the FxSound driver's device and processes its sound, so \
                      CrossFX has stepped aside.";
/// N8 of a processor: the output lane stood aside for the program the user chose (N10's "Step
/// aside for `<name>`"), for as long as it runs; `%s` the program, then the FxSound device's name
/// (1.1.5, the owner's decision of 2026-12-16).
pub const N8_PROCESSOR: &str =
    "CrossFX has stepped aside for %s: while it runs, it processes the sound of “%s”.";
/// The stand-aside for a processor ended: the program has closed; `%s` the program.
pub const PROCESSOR_CLOSED: &str = "%s has closed: CrossFX processes the sound again.";
/// The stand-aside for a processor ended: the program runs, but played nothing to the real device
/// while others played to the FxSound device (rule 5); `%s` the program, then the FxSound
/// device's name.
pub const PROCESSOR_IDLE: &str =
    "%s is not processing the sound of “%s”: CrossFX processes it again.";
/// N9: CrossFX in another user's session holds the lane, or this session is not the console's.
pub const N9: &str = "CrossFX in another user's session is using the virtual device, so CrossFX \
                      has stepped aside here.";
/// N9 with the name of the device the other session's CrossFX uses; [`N9`] where it is not known.
pub const N9_NAMED: &str = "CrossFX in another user's session is using “%s”, so CrossFX has \
                            stepped aside here.";
/// N10: a probable other processor; `%s` the program, then the FxSound device's name.
pub const N10: &str = "%s may also be processing the sound of “%s”, so it may be heard twice. \
                       CrossFX can step aside for it while it runs.";
/// N10 as a desktop notification while the window is out of sight (the owner's answer of
/// 2026-12-16): once per program in a run; a click opens the window with the question. `%s` the
/// program.
pub const N10_TOAST: &str = "%s may also be processing the sound. Open CrossFX to choose.";
/// N11: the instance the crash guard started again after a crash (D30, item 18.4).
pub const N11: &str = "CrossFX was restarted after an unexpected stop.";

/// The status line's word for a lane stopped by the exclusive-mode latch (the selector design
/// §7.2's string; the driver design supplies the fact): the selector's status line and the tray's
/// tooltip.
pub const STOPPED_EXCLUSIVE: &str = "Stopped: the device is in exclusive use";
/// The status line's word for a lane that stands aside for another user's CrossFX (§7.2).
pub const STOPPED_OTHER_SESSION: &str = "Stopped: another user's CrossFX uses it";
/// The status line's word for the output lane that stands aside for a program the user chose; `%s`
/// the program.
pub const STOPPED_PROCESSOR: &str = "Stopped: %s processes the sound";
/// The status line's word while the effective entry's lane stands aside for the original FxSound
/// (§7.2).
pub const WAITING_FOR_THE_ORIGINAL: &str = "Waiting: the original FxSound is running";

/// What the driver's loss notice says (the driver design §4.2, §4.9): N4 in its variant, N5 for the
/// devnode's state, or N9 for a lane another session holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriverNotice {
    /// N4: the driver is not installed.
    NotInstalled,
    /// N4: the driver CrossFX's record had is gone.
    Gone,
    /// N4's exit-30 variant (R11).
    NotStartedAfterRestart,
    /// N5 for entry 3's devnode in this state (`DisabledDevice`, `DisabledEndpoint`,
    /// `ProblemCode`, `NoEndpoint`).
    Broken(Reason),
    /// N5 for another program's devnode.
    OtherBroken,
    /// N9.
    OtherSession,
}

impl DriverNotice {
    /// The notice's text, translated, for a copy installed as `edition`: "is gone" in the `.msi`
    /// edition says how the `.msi` brings the driver back (pb5), since a change that leaves the
    /// driver selected does not.
    #[must_use]
    pub fn text(self, edition: Edition) -> String {
        self.text_with(edition, false)
    }

    /// The notice's text with whether the local `Install driver` button is available here: the
    /// three N4 variants then point at that single click instead of running setup or changing the
    /// `.msi` installation.
    #[must_use]
    pub fn text_with(self, edition: Edition, local_install: bool) -> String {
        match self {
            Self::NotInstalled if local_install => tr(N4_INSTALL),
            Self::Gone if local_install => tr(N4_GONE_INSTALL),
            Self::NotStartedAfterRestart if local_install => tr(N4_AFTER_RESTART_INSTALL),
            Self::NotInstalled => tr(N4),
            Self::Gone if edition == Edition::Msi => tr(N4_GONE_MSI),
            Self::Gone => tr(N4_GONE),
            Self::NotStartedAfterRestart => tr(N4_AFTER_RESTART),
            Self::Broken(Reason::DisabledDevice) => tr(N5_DISABLED_DEVICE),
            Self::Broken(Reason::DisabledEndpoint) => tr(N5_DISABLED_ENDPOINT),
            Self::Broken(Reason::ProblemCode(code)) => tr_args(N5_PROBLEM, &[&code.to_string()]),
            Self::Broken(_) => tr(N5_NO_ENDPOINT),
            Self::OtherBroken => tr(N5_OTHER),
            Self::OtherSession => tr(N9),
        }
    }

    /// Whether this is one of N4's texts, which offer CrossFX's setup.
    #[must_use]
    pub const fn offers_the_setup(self) -> bool {
        matches!(
            self,
            Self::NotInstalled | Self::Gone | Self::NotStartedAfterRestart
        )
    }
}

/// N6 for the engine's warning `message`, already translated: a full stop it ends with is the
/// template's, never doubled.
#[must_use]
pub fn n6(message: &str) -> String {
    let message = message.trim_end().trim_end_matches(['.', '。', '।', '۔']);
    tr_args(N6, &[message])
}

/// N10 for the program `name` and the FxSound device `device`.
#[must_use]
pub fn n10(name: &str, device: &str) -> String {
    tr_args(N10, &[name, device])
}

/// N10's desktop notification for the program `name`.
#[must_use]
pub fn n10_toast(name: &str) -> String {
    tr_args(N10_TOAST, &[name])
}

/// `entry`'s name, translated.
#[must_use]
pub fn entry_label(entry: Entry) -> String {
    tr(entry.label())
}

/// `reason`'s label, translated, with its number where it has one ("Not working (code 52)").
#[must_use]
pub fn reason_label(reason: Reason) -> String {
    reason_label_for(reason, false)
}

/// [`reason_label`] with whether the local `Install driver` button is available: the two labels
/// that send the user to setup or to change the `.msi` installation then name the button instead.
#[must_use]
pub fn reason_label_for(reason: Reason, local_install: bool) -> String {
    if local_install && matches!(reason, Reason::NotInstalled | Reason::MsiFeatureOff) {
        return tr(NOT_INSTALLED_LOCAL);
    }
    let number = reason.number().map(|n| n.to_string()).unwrap_or_default();
    tr_args(reason.label(), &[number.as_str()])
}

/// Notice N7 for `unavailable`, with `effective` the entry CrossFX runs instead.
#[must_use]
pub fn n7(unavailable: Unavailable, effective: Entry) -> String {
    n7_with(unavailable, effective, false)
}

/// [`n7`] with whether the local `Install driver` button is available.
#[must_use]
pub fn n7_with(unavailable: Unavailable, effective: Entry, local_install: bool) -> String {
    let chosen = entry_label(unavailable.entry);
    let instead = entry_label(effective);
    let reason = reason_label_for(unavailable.reason, local_install);
    // The reason's label is a sentence of its own: no full stop of its own to double.
    let reason = reason.trim_end_matches('.');
    tr_args(N7, &[&chosen, &instead, reason])
}

/// Notice A9: CrossFX runs `now`, where 1.0 ran `before`.
#[must_use]
pub fn a9(now: Entry, before: Entry) -> String {
    tr_args(A9, &[&entry_label(now), &entry_label(before)])
}

/// Whether notice E3 takes its driver variant on `facts`: the FxSound driver CrossFX's setup
/// installs can be offered here — x64, the installed copy of the setup or `.msi` edition, an
/// installer that carried the driver (`FxvadBundled = 1`), the original FxSound not installed or
/// running (`original_running` is the reliable process check, 1.2.1), and no other program's
/// FxSound driver (the selector design §7.9). Smart App Control, which the design lists too, is no
/// fact 1.1.0 reads: it blocks an unsigned setup, which the E3 link only downloads.
#[must_use]
pub const fn e3_offers_the_driver(facts: &ModeFacts, original_running: bool) -> bool {
    let driver = &facts.crossfx_driver;
    !driver.arm64
        && driver.bundled
        && !driver.original_installed
        && !original_running
        && facts.other_driver.is_none()
        && matches!(driver.edition, Edition::Setup | Edition::Msi)
}

/// The link E3's driver variant offers in `edition`: CrossFX's setup program, or in the `.msi`
/// edition its releases, whose `.msi` is changed rather than run over (the driver design §4.1).
#[must_use]
pub const fn e3_driver_link(edition: Edition) -> NoticeLink {
    match edition {
        Edition::Msi => NoticeLink::CrossfxReleases,
        Edition::Setup | Edition::Zip => NoticeLink::CrossfxSetup,
    }
}

// ---- the selector pane (the selector design §7.0–§7.4; the driver design §4.1) ---------------

/// The heading over the four rows: «Режим звука».
/// The two sub-tabs of Experimental's audio selector (1.2.1).
pub const AUDIO_OUTPUT_HEADING: &str = "Audio output";
pub const AUDIO_INPUT_HEADING: &str = "Audio input";
/// The title of the Audio input entry's Details dialog.
pub const AUDIO_INPUT_DETAILS_TITLE: &str = "Audio input details";
/// The output panel's Microphone line (1.2.1): the microphone is chosen in the Audio input tab.
const OUTPUT_INPUT_CHOSEN: &str = "Chosen in Audio input";
const OUTPUT_INPUT_LONG: &str = "Choose the microphone path in Settings > Experimental > Audio \
                                 input: APO or Virtual cable.";
/// The Audio input details paragraphs and values.
const INPUT_DETAILS_APO: &str = "CrossFX's microphone effect in Windows' audio engine on the \
                                 selected eligible microphone, independent of the output mode. \
                                 Windows chooses the echo reference; with the output on a driver \
                                 or a cable it may be a virtual device. If calls hear echo, \
                                 choose Virtual cable as the audio input.";
const INPUT_DETAILS_CABLE: &str = "The ordinary microphone lane through a virtual cable with \
                                   echo cancellation, as in the other modes. A free virtual cable \
                                   is needed; when the output uses a cable, a second cable is \
                                   needed for the microphone.";
const INPUT_APO_NEEDS: &str = "Setup.exe or .msi, supported microphone";
const INPUT_CABLE_NEEDS: &str = "A free virtual cable, e.g. VB-CABLE";
const INPUT_ECHO_WINDOWS: &str = "Chosen by Windows";
const INPUT_ECHO_SETTINGS: &str = "As set in Microphone settings";
const INPUT_PC_SOUND_APO: &str = "Not available; needs a cable";
const INPUT_PC_SOUND_CABLE: &str = "Available";
const INPUT_VOICE_CLARITY_APO: &str = "Likely off while set up";
const INPUT_VOICE_CLARITY_CABLE: &str = "Unchanged";
const INPUT_DEFAULT_APO: &str = "Stays your microphone";
const INPUT_DEFAULT_CABLE: &str = "The cable while recording";
const CAPTION_PC_SOUND: &str = "PC sound";
const CAPTION_VOICE_CLARITY: &str = "Voice Clarity";
/// The rows' tooltip (unless help tips are hidden): the right-click that is the shortcut for
/// [`CHOOSE_AUTOMATICALLY`] (§7.2).
pub const RIGHT_CLICK_TIP: &str = "Right-click to choose automatically";
/// The small link on its own line under the status line, shown once the choice is an explicit one:
/// it gives the choice back to `auto`, which is no entry of its own (§7.2, O9).
pub const CHOOSE_AUTOMATICALLY: &str = "Choose automatically";
/// The status line for the effective entry, when the user chose it (§7.2).
pub const IN_USE: &str = "In use";
/// The status line for the effective entry, when `auto` chose it (§7.2).
pub const CHOSEN_AUTOMATICALLY: &str = "Chosen automatically";
/// The button on every entry that opens its Details dialog (§7.3).
pub const DETAILS: &str = "Details…";
/// The title of the Details dialog of entries 1 and 2 (§7.10); entries 3 and 4's is the driver
/// design's «Драйвер FxSound».
pub const DETAILS_TITLE: &str = "Audio mode details";

// The seven captions of the panel (§7.3); the microphone's is the Microphone tab's own word.
// "Preset by application" is W0, the feature's name on Windows (item 3.6, design S §6).
const CAPTION_NEEDS: &str = "Needs";
const CAPTION_WINDOWS_10: &str = "Windows 10";
const CAPTION_UNPROCESSED: &str = "Plays unprocessed";
const CAPTION_DEFAULT_DEVICE: &str = "Default device";
const CAPTION_ORIGINAL: &str = "The original FxSound";

// Entry 1 («APO») in 1.2.0 (rev 4 R4-D42): the seven lines, the Details dialog and the
// actions' wording.
const APO_NEEDS: &str = "CrossFX's setup.exe or .msi";
const APO_WINDOWS_10: &str = "No, Windows 11 only";
const APO_UNPROCESSED: &str = "Exclusive sound, some devices";
const APO_MICROPHONE_LONG_RAW_BROWSER: &str = "Apps that open the microphone in RAW mode, such as \
                                                browsers, get it unprocessed on microphones that \
                                                support RAW.";
const APO_MICROPHONE_LONG_RAW: &str = "Apps that open the microphone in RAW mode get it \
                                        unprocessed on microphones that support RAW.";
const APO_MICROPHONE_CALLS_ONLY: &str = "CrossFX's effect processes only apps that open the \
                                         microphone for calls.";
/// The Details dialog's calls paragraph for the EFX slot (the default): calls are processed too.
const APO_DETAILS_CALLS: &str = "Calls are processed too. For calls on speakers, turn on \
                                  CrossFX's microphone processing so its echo cancellation \
                                  removes the processed sound.";
const APO_DEFAULT_DEVICE: &str = "Stays your device";
const APO_ORIGINAL: &str = "CrossFX pauses while it runs";
/// Notice A10 (rev 4 R4-D42; §7.9): once per run when APO mode is effective and the
/// microphone processing is off. The caveat matches what the EFX actually does on an endpoint
/// with a separate communications mode (Windows' explicit communications stream is pass-through).
pub const APO_CALLS_NOTICE: &str = "In APO mode calls are processed too. For calls on speakers, \
                                     turn on CrossFX's microphone processing.";

/// Entry 1's Details dialog, first paragraph: what it is, what it needs, and its limits in this
/// version. Qualified to what the effect actually processes: applications that play in the
/// ordinary mode; explicit other stream modes pass through.
pub const APO_DETAILS: &str = "CrossFX's own effect in Windows' audio engine (APO): it runs on \
                               Windows 11 x64 with an installed copy of CrossFX and works for \
                               applications that play in the ordinary mode without a separate \
                               driver or a virtual cable. It needs CrossFX's setup.exe or .msi; \
                               Smart App Control may block it.";
const APO_DETAILS_SWITCHING: &str = "While it runs, Windows applies CrossFX to the chosen \
                                     playback device for applications that play in the ordinary \
                                     mode and the device stays your default. Calls on devices with \
                                     a separate communications mode, RAW streams, exclusive-mode \
                                     sound and protected content can play unprocessed. Switching \
                                     between processed and unprocessed sound dips briefly to \
                                     silence. When CrossFX exits the device plays unprocessed \
                                     again.";
const APO_DETAILS_SCOPE: &str = "It processes 16-192 kHz and 2-8 channels. RAW and unknown \
                                 playback modes, exclusive-mode sound, some devices and protected \
                                 content may play unprocessed. The effect is unsigned.";
const APO_DETAILS_MICROPHONE: &str = "The microphone is chosen separately in Settings > \
                                      Experimental > Audio input.";
/// What of CrossFX there is nothing for in this mode, and what does it instead.
const APO_DETAILS_WITHOUT: &str = "Not used in this mode: “Level” (Windows' slider sets the whole \
                                   volume) and the order of the output devices (Windows' default \
                                   device decides). Everything else works as in the other modes.";
const APO_REMEDY_NOT_SET_UP: &str = "Choose “Set up…” to register the effect. Windows asks for \
                                     administrator permission and may restart the audio service.";
const APO_REMEDY_NOT_LOADED: &str = "Choose “Restore” to register the effect again; restart \
                                     Windows if it still does not load.";
const APO_REMEDY_RESTART_PENDING: &str = "Restart Windows to finish setting up the effect, or \
                                          choose “Start now…” to restart the audio service now.";

// The buttons of entry 1 and their tooltips (rev 4 R4-D42).
/// «Настроить…» / "Set up…": register the effect (path E), after confirmation.
pub const APO_SET_UP: &str = "Set up…";
/// «Восстановить» / "Restore": register the effect again when Windows did not load it.
pub const APO_RESTORE: &str = "Restore";
/// «Запустить сейчас…» / "Start now…": restart the audio service now for a pending registration.
pub const APO_START_NOW: &str = "Start now…";
/// «Удалить APO…» / "Remove APO…": the secondary action in the pane and Details.
pub const APO_REMOVE: &str = "Remove APO…";
/// The hover tooltip of an APO action while the elevated helper runs.
pub const APO_BUSY_TIP: &str = "Waiting for the administrator prompt…";

// The confirmations and notices of the APO actions (rev 4 R4-D42).
/// Confirmation before `register --restart-audio`.
pub const APO_SETUP_QUESTION: &str = "Set up the APO now? Windows asks for administrator \
                                      permission; sound may stop briefly.";
/// Confirmation before `repair --restart-audio`.
pub const APO_REPAIR_QUESTION: &str = "Repair the APO now? Windows asks for administrator \
                                       permission; sound may stop briefly.";
/// Confirmation before `remove --restart-audio`.
pub const APO_REMOVE_QUESTION: &str = "Remove the APO now? Windows asks for administrator \
                                       permission; sound stops briefly and apps may need \
                                       restarting.";
/// Confirmation before `register --capture-only --restart-audio` (Audio input tab, 1.2.1).
pub const INPUT_APO_SETUP_QUESTION: &str = "Set up CrossFX's microphone effect now? Windows asks \
                                             for administrator permission; recording may stop \
                                             briefly.";
/// Confirmation before `repair --capture-only --restart-audio`.
pub const INPUT_APO_REPAIR_QUESTION: &str = "Restore CrossFX's microphone effect now? Windows asks \
                                              for administrator permission; recording may stop \
                                              briefly.";
/// Confirmation before `remove --capture-only --restart-audio`.
pub const INPUT_APO_REMOVE_QUESTION: &str = "Remove CrossFX's microphone effect now? Windows asks \
                                              for administrator permission; recording stops \
                                              briefly.";
/// Notice: the UAC prompt was cancelled.
pub const APO_CANCELLED_NOTICE: &str =
    "The administrator prompt was cancelled: nothing was changed.";
/// Notice: the helper failed with exit code `%s`.
pub const APO_FAILED_NOTICE: &str = "The APO could not be changed (code %s).";
/// Notice: the helper is not beside an installed CrossFX (the portable copy).
pub const APO_MISSING_NOTICE: &str =
    "The APO helper is missing: install CrossFX with its setup program or .msi.";
/// Notice: the helper did not finish within its time limit.
pub const APO_TIMEOUT_NOTICE: &str = "The APO helper did not finish in time.";
/// Notice: removal phase 2 waits for a Windows restart.
pub const APO_REMOVAL_PENDING_NOTICE: &str =
    "The APO will finish being removed after Windows restarts.";

// ---- the FxSound driver's actions in the selector and notices (1.2.0) -------------------------
// The driver is FxSound LLC's, installed by CrossFX's setup; the wording keeps "installed by
// CrossFX" ("the FxSound driver installed by CrossFX" / "that CrossFX's setup carries") and never
// says CrossFX made or owns it. Buttons, tooltips and confirmations, then the notices the actions
// and the offer show.

/// «Удалить драйвер» / "Remove driver": the secondary action on entry 3 while CrossFX's device is
/// there. Below its question and its tooltip.
pub const REMOVE_DRIVER_BUTTON: &str = "Remove driver";
/// What «Удалить драйвер» does, on hover.
pub const REMOVE_DRIVER_NOTE: &str = "Removes the FxSound driver installed by CrossFX. Drivers \
                                       from other programs are not touched.";
/// The question before removing the driver.
pub const DRIVER_REMOVE_QUESTION: &str = "Remove the FxSound driver installed by CrossFX?";
/// The question when the helper's dry run says another program has put a driver on CrossFX's
/// device (exit 4): default No, as the uninstallers ask. Another session (exit 15) is never asked
/// about, it is kept without a question ([`DRIVER_UNATTENDED_LEFT_NOTICE`]).
pub const DRIVER_REMOVE_SHARED_QUESTION: &str = "Another program has installed a driver on \
                                                   CrossFX's device. Remove the device anyway? \
                                                   Choose No to leave it in place.";
/// The question before installing the driver from the local helper and package.
pub const DRIVER_INSTALL_QUESTION: &str = "Install the FxSound driver that CrossFX's setup \
                                            carries? Windows asks for administrator permission.";
/// The offer after another program's FxSound driver (often the original's) is gone and no FxSound
/// driver is installed: a notice with [`crate::state::INSTALL_DRIVER_BUTTON`], never a startup
/// window. Neutral about which program's driver was there, since another program's driver triggers
/// it too.
pub const DRIVER_OFFER_NOTICE: &str = "No FxSound driver is installed now. CrossFX can install the \
                                        FxSound driver that its setup carries.";
/// The helper's `install` ended 0 or 2: the driver is installed.
pub const DRIVER_INSTALLED_NOTICE: &str = "The FxSound driver installed by CrossFX is installed.";
/// The helper's `remove` ended 0: the driver was removed.
pub const DRIVER_REMOVED_NOTICE: &str = "The FxSound driver installed by CrossFX was removed.";
/// The helper's `remove` ended 30: Windows asks for a restart.
pub const DRIVER_RESTART_REMOVE_NOTICE: &str =
    "Restart Windows to finish removing the FxSound driver.";
/// The helper's `remove` ended 2: nothing of CrossFX's was installed.
pub const DRIVER_NOTHING_TO_REMOVE_NOTICE: &str =
    "No FxSound driver installed by CrossFX was found. Nothing was removed.";
/// The helper's `remove` ended 3 or 9: the original FxSound is installed or a program named
/// FxSound.exe runs; nothing was changed.
pub const DRIVER_ORIGINAL_PROTECTED_NOTICE: &str = "The original FxSound is installed or running, \
                                                      so CrossFX left the FxSound driver \
                                                      untouched.";
/// The helper left a device another program has put a driver on (exit 4, or 5 and 6 for remove):
/// nothing was removed.
pub const DRIVER_SHARED_LEFT_NOTICE: &str = "Another program has installed a driver on CrossFX's \
                                              device, so the device was left in place. Nothing was \
                                              removed.";
/// The helper's `remove` or `remove --dry-run` found CrossFX running in another user's session
/// (exit 15, R2d): the device and everything else were left in place; the app never asks to remove
/// a device there.
pub const DRIVER_UNATTENDED_LEFT_NOTICE: &str = "CrossFX is running in another user's session, so \
                                                 the FxSound driver was left in place. Nothing was \
                                                 removed.";
/// The helper's `install` or `remove` found CrossFX's device disabled (exit 7): left disabled.
pub const DRIVER_DISABLED_NOTICE: &str = "The FxSound driver's device is disabled in Device \
                                          Manager, so CrossFX left it as it is.";
/// The helper refused to run (exit 10): not from CrossFX's folder, or not elevated.
pub const DRIVER_REFUSED_NOTICE: &str = "The driver helper was refused: it runs only from \
                                         CrossFX's folder, with administrator rights. Nothing was \
                                         changed.";
/// The helper is the wrong architecture (exit 11).
pub const DRIVER_WRONG_ARCH_NOTICE: &str = "The FxSound driver is not available on this \
                                            computer's architecture. Nothing was changed.";
/// The helper's package files are absent or differ (exit 12, install only).
pub const DRIVER_PACKAGE_DAMAGED_NOTICE: &str = "A file of the FxSound driver package is missing \
                                                 or damaged, so the driver was not installed.";
/// The helper reached its time limit (exit 13).
pub const DRIVER_TIME_LIMIT_NOTICE: &str = "The driver helper reached its time limit. Run the \
                                            same action again to finish or undo it.";
/// The helper failed and rolled back (exit 20) during an install.
pub const DRIVER_FAILED_INSTALL_NOTICE: &str = "The FxSound driver could not be installed: the \
                                                driver helper failed and left nothing changed.";
/// The helper failed and rolled back (exit 20) during a removal.
pub const DRIVER_FAILED_REMOVE_NOTICE: &str = "The FxSound driver could not be removed: the \
                                               driver helper failed and left the driver in place.";
/// The helper's rollback did not finish (exit 21).
pub const DRIVER_ROLLBACK_INCOMPLETE_NOTICE: &str = "Changing the FxSound driver failed, and \
                                                     undoing the change did not finish. Run the \
                                                     same action again to complete the undo.";
/// The engine did not confirm it handed the playback default back (or could not): the removal did
/// not start and the driver is untouched.
pub const DRIVER_NO_HANDBACK_NOTICE: &str = "CrossFX could not hand the playback default back, so \
                                             the FxSound driver was left in place. Nothing was \
                                             removed.";
/// The helper's `install` ended 5 or 6: another program's FxSound driver is present and working or
/// broken; CrossFX does not change another program's device.
pub const DRIVER_OTHER_PRESENT_NOTICE: &str = "An FxSound driver installed by another program is \
                                                present, so CrossFX left it untouched.";
/// The administrator prompt was cancelled: nothing was changed.
pub const DRIVER_CANCELLED_NOTICE: &str = "The FxSound driver was not changed: the administrator \
                                            prompt was cancelled.";
/// The helper ended with an unexpected failure `%s` (its exit code).
pub const DRIVER_FAILED_NOTICE: &str = "The FxSound driver could not be changed (code %s).";
/// The helper could not run or did not finish: no code to name.
pub const DRIVER_FAILED_GENERIC_NOTICE: &str = "The FxSound driver could not be changed.";
/// The helper did not exit within the window's time limit.
pub const DRIVER_TIMEOUT_NOTICE: &str = "The driver helper did not finish in time.";
/// The helper is not beside an installed CrossFX (the portable copy), or could not be started.
pub const DRIVER_HELPER_MISSING_NOTICE: &str = "The FxSound driver helper is missing. Run \
                                                  CrossFX's setup program to manage the FxSound \
                                                  driver.";

/// [`DRIVER_FAILED_NOTICE`] with the helper's exit code.
#[must_use]
pub fn driver_failed_notice(code: u32) -> String {
    tr_args(DRIVER_FAILED_NOTICE, &[&code.to_string()])
}

/// [`DRIVER_FAILED_NOTICE`] with a signed exit code as the process reported it: negative or
/// abnormal ends keep their signed value and hex form, never a substituted `1`.
#[must_use]
pub fn driver_failed_code_notice(code: i32) -> String {
    let text = if code < 0 {
        format!("{code} (0x{:08X})", code.cast_unsigned())
    } else {
        code.to_string()
    };
    tr_args(DRIVER_FAILED_NOTICE, &[&text])
}

/// [`APO_FAILED_NOTICE`] with the helper's exit code.
#[must_use]
pub fn apo_failed_notice(code: u32) -> String {
    tr_args(APO_FAILED_NOTICE, &[&code.to_string()])
}
/// [`APO_CANCELLED_NOTICE`], translated.
#[must_use]
pub fn apo_cancelled_notice() -> String {
    tr(APO_CANCELLED_NOTICE)
}
/// [`APO_MISSING_NOTICE`], translated.
#[must_use]
pub fn apo_missing_notice() -> String {
    tr(APO_MISSING_NOTICE)
}
/// [`APO_TIMEOUT_NOTICE`], translated.
#[must_use]
pub fn apo_timeout_notice() -> String {
    tr(APO_TIMEOUT_NOTICE)
}
/// [`APO_REMOVAL_PENDING_NOTICE`], translated.
#[must_use]
pub fn apo_removal_pending_notice() -> String {
    tr(APO_REMOVAL_PENDING_NOTICE)
}

// Entry 2, the virtual cable (§7.3): short values and long forms.
const CABLE_NEEDS: &str = "A virtual cable, e.g. VB-CABLE";
const CABLE_NEEDS_LONG: &str = "VB-CABLE or another virtual cable that you install";
const CABLE_UNPROCESSED: &str = "Calls, exclusive sound and more";
const CABLE_UNPROCESSED_LONG: &str = "Apps sent to their own device, calls on the communications \
                                      device, exclusive-mode sound";
const CABLE_DEFAULT_DEVICE: &str = "The cable, while processing";
const CABLE_DEFAULT_DEVICE_LONG: &str = "The cable while CrossFX processes, given back when it \
                                         stops";
const CABLE_ORIGINAL: &str = "CrossFX steps aside";
const CABLE_ORIGINAL_LONG: &str = "CrossFX steps aside while it runs";

// Entries 3 and 4, the two FxSound-driver lanes (the driver design §4.1): short values, at most 35
// characters in English and one line in every language, and long forms for the Details dialog.
// Windows 10, App presets and Plays unprocessed are the cable's strings: the lane modes treat the
// same streams alike. «FxSound» names FxSound LLC's driver and the original program; never CrossFX.
const DRIVER_NEEDS: &str = "FxSound LLC's driver, from setup";
const DRIVER_NEEDS_LONG: &str =
    "FxSound LLC's signed driver, unmodified, installed by CrossFX's setup.exe or .msi";
const DRIVER_OTHER_NEEDS: &str = "FxSound driver from another program";
const DRIVER_OTHER_NEEDS_LONG: &str =
    "An FxSound LLC driver installed by another program, such as the original FxSound";
const DRIVER_DEFAULT_DEVICE: &str = "FxSound device, while processing";
const DRIVER_DEFAULT_DEVICE_LONG: &str =
    "The FxSound device while CrossFX processes, given back when it stops";
const DRIVER_ORIGINAL: &str = "Not installed beside it";
const DRIVER_ORIGINAL_LONG: &str = "CrossFX's setup does not install the driver while the original \
                                    FxSound is installed, and never removes a driver while the \
                                    original FxSound is installed";
const DRIVER_OTHER_ORIGINAL: &str = "Same device; CrossFX steps aside";
const DRIVER_OTHER_ORIGINAL_LONG: &str =
    "Often the original FxSound's own device; CrossFX steps aside while it runs";

/// The title of the Details dialog of entries 3 and 4 (the driver design §4.1): the one thing the
/// two entries have in common, FxSound LLC's driver.
pub const DRIVER_DETAILS_TITLE: &str = "FxSound driver";
/// The dialog's first lines (§4.1, [owner OD1]; AGENTS.md §2.2): whose driver it is and that
/// CrossFX is not affiliated with FxSound LLC. Entry 3's is the driver CrossFX's setup installs,
/// unmodified; entry 4's is another program's, which CrossFX cannot vouch for.
const DRIVER_BY_FXSOUND: &str =
    "By FxSound LLC, unmodified. CrossFX is not affiliated with FxSound LLC.";
const DRIVER_BY_ANOTHER: &str =
    "Installed by another program. CrossFX is not affiliated with FxSound LLC.";
const CAPTION_SOURCE: &str = "Source";
/// The source paragraph (§12.3, §12.4): the two clauses the driver design requires wherever the
/// source is named — "as published by FxSound LLC" and that the shipped binary predates the tag.
/// The tag is the one CrossFX's source archive holds, as published.
const DRIVER_SOURCE: &str = "Source as published by FxSound LLC (fxsound-driver v14.1.0.0, commit \
                             2771cd28), at the address below. The shipped binary was built by \
                             FxSound LLC in 2021 and predates that tag.";
/// Where FxSound LLC publishes the driver's source: the address under the source paragraph.
pub const DRIVER_SOURCE_URL: &str = "https://github.com/fxsound2/fxsound-driver/tree/v14.1.0.0";
const CAPTION_LICENCES: &str = "Licences";
const DRIVER_LICENCES: &str = "The driver comes under two licences: the GNU Affero General Public \
                               License and the Microsoft Limited Public License.";
/// Said only where the installation carries the driver's licence texts (the setup or the `.msi`
/// that carried the driver, `FxvadBundled = 1`). Settings > Help > Third-party notices opens
/// CrossFX's own folder (the app's `platform::notices_dir`), which holds
/// `drivers\fxvad` beside CrossFX's own notices, not that folder itself (pc2).
const DRIVER_LICENCE_FILES: &str = "Both texts are in the drivers\\fxvad folder of CrossFX's \
                                    installation, and the driver package is in its x64 folder. \
                                    Settings > Help > Third-party notices opens CrossFX's folder, \
                                    which holds them.";

// The remedies (the driver design §4.1's table): what to do about the entry's reason, which the
// Details dialog says under the reason's label. The edition decides how the driver is got: the
// setup program, or the `.msi`, which the setup program does not run over.
const REMEDY_ORIGINAL_INSTALLED: &str = "CrossFX does not install the driver while the original \
                                         FxSound is installed. Use “%s”, which runs on the \
                                         original's device, or uninstall the original FxSound and \
                                         run CrossFX's setup again.";
const REMEDY_ARM64: &str = "CrossFX's setup does not install the FxSound driver on Windows for \
                            ARM64 in this version. Use a virtual cable.";
/// The `.msi` edition's (pb6): the setup program refuses to run over an `.msi` installation, so
/// the way to the driver is the `.msi`'s own change once the original is gone.
const REMEDY_ORIGINAL_INSTALLED_MSI: &str = "CrossFX does not install the driver while the \
                                             original FxSound is installed. Use “%s”, which runs \
                                             on the original's device, or uninstall the original \
                                             FxSound, then change CrossFX's installation \
                                             (Windows Settings > Apps > CrossFX > Modify) and \
                                             select the FxSound driver.";
const REMEDY_INSTALL_FAILED: &str = "CrossFX's setup could not install the driver. The setup log, \
                                     a “Setup Log” text file in your Temp folder, has the \
                                     details, and CrossFX's README explains the code.";
/// The `.msi` edition's (pb6, pc3): Windows Installer writes no log unless asked, so there is no
/// “Setup Log” to read, and a change that leaves the driver selected does not run the install
/// again; a new install with a log does.
const REMEDY_INSTALL_FAILED_MSI: &str = "CrossFX's .msi could not install the driver, and CrossFX's \
                                         README explains the code. Windows Installer keeps a log \
                                         only when asked: to try again with one, uninstall \
                                         CrossFX, then install the .msi from a command prompt \
                                         with msiexec /i <the .msi file> /l*v crossfx-install.log.";
const REMEDY_NOT_INSTALLED: &str = "CrossFX's setup was run without the driver. Run it again and \
                                    tick the option that installs the FxSound Audio Enhancer \
                                    driver.";
const REMEDY_MSI_FEATURE_OFF: &str = "Open Windows Settings > Apps, choose CrossFX, click Modify \
                                      and select the FxSound Audio Enhancer driver.";
const REMEDY_NO_DRIVER_IN_SETUP: &str = "The installer of this version of CrossFX carries no \
                                         FxSound driver; a later release may. Until then, use a \
                                         virtual cable.";
const REMEDY_ZIP_EDITION: &str = "The .zip carries no driver. Install CrossFX with its setup \
                                  program or .msi, and choose the FxSound driver.";
const REMEDY_REMOVED: &str = "Run CrossFX's setup program again and choose the FxSound driver to \
                              install it again.";
/// The `.msi` edition's (pb5): a change that leaves the FxSound driver selected only checks what
/// CrossFX's record has and never brings back a device that is gone; clearing the driver in one
/// change and selecting it in the next does, as a new install of the `.msi` does.
const REMEDY_REMOVED_MSI: &str = "To install the driver again, change CrossFX's installation \
                                  twice (Windows Settings > Apps > CrossFX > Modify): first clear \
                                  the FxSound driver, then select it again. Or uninstall CrossFX \
                                  and install the .msi again.";
pub const REMEDY_RESTART_PENDING: &str = "Restart Windows to finish installing the FxSound driver.";
const REMEDY_NO_ENDPOINT: &str = "Windows has not given the driver a playback device yet. Wait a \
                                  moment; if it stays so, restart Windows or look at the device \
                                  in Device Manager.";
const REMEDY_DISABLED_DEVICE: &str = "Open Device Manager, find the FxSound device under “Sound, \
                                      video and game controllers”, right-click it and choose \
                                      Enable device.";
const REMEDY_DISABLED_ENDPOINT: &str = "Open Sound settings > More sound settings, right-click an \
                                        empty place on the Playback tab, choose Show Disabled \
                                        Devices, then right-click the FxSound device and choose \
                                        Enable.";
const REMEDY_PROBLEM_CODE: &str = "Windows reports problem code %s for the FxSound device. Open \
                                   Device Manager, double-click the device and read its status \
                                   there.";
const REMEDY_OTHER_SESSION: &str = "CrossFX in another user's session is using the driver. It is \
                                    free again when that user signs out or switches away.";
const REMEDY_OTHER_DRIVER_PRESENT: &str = "Another program's FxSound driver is installed. CrossFX \
                                           does not install its own driver beside it. Use “%s” if it \
                                           works, or remove that program's driver.";
const REMEDY_NO_DRIVER: &str = "No FxSound driver from another program is installed. To get one, \
                                run CrossFX's setup program and choose the FxSound driver; it \
                                then appears as “%s”.";
const REMEDY_NO_DRIVER_MSI: &str = "No FxSound driver from another program is installed. To get \
                                    one, change the .msi installation (Windows Settings > Apps > \
                                    CrossFX > Modify) and select the FxSound driver; it then \
                                    appears as “%s”.";
/// Entry 4's `no_driver` where CrossFX's own driver is there — working, in use, broken or waiting
/// for its restart (pb10): entry 3 is where to look, not CrossFX's setup.
const REMEDY_NO_DRIVER_OWN_THERE: &str = "No FxSound driver from another program is installed. \
                                          The FxSound driver CrossFX installed is the entry “%s”.";
/// Entry 4's `no_driver` where CrossFX's setup cannot install one here: ARM64, an installer
/// without the driver, or the original FxSound installed (pc4).
const REMEDY_NO_DRIVER_NONE: &str = "No FxSound driver from another program is installed, and \
                                     CrossFX's setup cannot install one here. Use a virtual \
                                     cable.";
/// The reasons' labels where the local `Install driver` button is offered: the status line and
/// the Details dialog name the button instead of setup or the `.msi` installation.
const NOT_INSTALLED_LOCAL: &str = "Not installed: choose “Install driver”";
/// Remedies where the local `Install driver` button can install from CrossFX's own helper and
/// package: one click instead of running setup or changing the `.msi` installation.
const REMEDY_INSTALL_FAILED_INSTALL: &str = "Choose “Install driver” to try installing the FxSound \
                                             driver again. CrossFX's README explains the code.";
const REMEDY_NOT_INSTALLED_INSTALL: &str = "Choose “Install driver” to install the FxSound Audio \
                                            Enhancer driver CrossFX's setup carries.";
const REMEDY_MSI_FEATURE_OFF_INSTALL: &str = "Choose “Install driver” to install the FxSound \
                                              Audio Enhancer driver without changing the .msi \
                                              installation.";
const REMEDY_REMOVED_INSTALL: &str = "Choose “Install driver” to install the FxSound driver \
                                      again.";
const REMEDY_NO_DRIVER_INSTALL: &str = "No FxSound driver from another program is installed. \
                                        Choose “Install driver” to install the FxSound driver \
                                        CrossFX's setup carries; it then appears as “%s”.";

/// One of the panel's seven captioned lines, in the order the pane draws them (§7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Line {
    /// What must be installed.
    Needs,
    /// Whether it works on Windows 10.
    Windows10,
    /// Whether the application presets of item 3.6 reach it.
    AppPresets,
    /// What the mode plays without processing.
    Unprocessed,
    /// What becomes of the default playback device.
    DefaultDevice,
    /// What it means for the microphone.
    Microphone,
    /// What it does while the original FxSound runs.
    Original,
}

impl Line {
    /// The seven lines, top to bottom.
    pub const ALL: [Self; 7] = [
        Self::Needs,
        Self::Windows10,
        Self::AppPresets,
        Self::Unprocessed,
        Self::DefaultDevice,
        Self::Microphone,
        Self::Original,
    ];

    /// The line's caption, translated.
    #[must_use]
    pub fn caption(self) -> String {
        match self {
            Self::Needs => tr(CAPTION_NEEDS),
            Self::Windows10 => tr(CAPTION_WINDOWS_10),
            Self::AppPresets => tr(RULE_BY_APP_HEADING),
            Self::Unprocessed => tr(CAPTION_UNPROCESSED),
            Self::DefaultDevice => tr(CAPTION_DEFAULT_DEVICE),
            Self::Microphone => tr("Microphone"),
            Self::Original => tr(CAPTION_ORIGINAL),
        }
    }
}

/// `entry`'s short value of `line`, translated: one line of the panel, in every language (§7.1).
/// Every entry has all seven (the driver design §4.1 for entries 3 and 4). `cables` is how many
/// cables the microphone could go through ([`ModesPane::microphone_cables`]): its line says that
/// the one it needs is installed where it is.
#[must_use]
pub fn value(entry: Entry, line: Line, _cables: u8) -> String {
    match (entry, line) {
        (Entry::Apo, Line::Needs) => tr(APO_NEEDS),
        (Entry::Apo, Line::Windows10) => tr(APO_WINDOWS_10),
        (Entry::Apo, Line::Unprocessed) => tr(APO_UNPROCESSED),
        (_, Line::Microphone) => tr(OUTPUT_INPUT_CHOSEN),
        (Entry::Apo, Line::DefaultDevice) => tr(APO_DEFAULT_DEVICE),
        (Entry::Apo, Line::Original) => tr(APO_ORIGINAL),
        (Entry::Cable, Line::Needs) => tr(CABLE_NEEDS),
        (Entry::Cable, Line::DefaultDevice) => tr(CABLE_DEFAULT_DEVICE),
        (Entry::Cable, Line::Original) => tr(CABLE_ORIGINAL),
        (Entry::FxsoundCrossfx, Line::Needs) => tr(DRIVER_NEEDS),
        (Entry::FxsoundOther, Line::Needs) => tr(DRIVER_OTHER_NEEDS),
        (Entry::FxsoundCrossfx | Entry::FxsoundOther, Line::DefaultDevice) => {
            tr(DRIVER_DEFAULT_DEVICE)
        }
        (Entry::FxsoundCrossfx, Line::Original) => tr(DRIVER_ORIGINAL),
        (Entry::FxsoundOther, Line::Original) => tr(DRIVER_OTHER_ORIGINAL),
        // What the lane modes treat alike: the cable's. The application presets work in every mode,
        // the APO included since 1.3, one preset at a time (item 3.6, W7/W8).
        (_, Line::Windows10) => tr("Yes"),
        (_, Line::AppPresets) => tr(RULE_BY_APP_SHORT),
        (_, Line::Unprocessed) => tr(CABLE_UNPROCESSED),
    }
}

/// `entry`'s long form of `line` for the Details dialog, translated; `None` where the short value
/// says it all (entry 1 has its one paragraph instead, [`APO_DETAILS`]). Entries 3 and 4 have the
/// same five lines as the cable; what plays unprocessed is the cable's text, for the lane modes
/// treat the same streams alike.
#[must_use]
pub fn long_form(entry: Entry, line: Line, _cables: u8) -> Option<String> {
    match (entry, line) {
        (Entry::Cable, Line::Needs) => Some(tr(CABLE_NEEDS_LONG)),
        (Entry::Cable | Entry::FxsoundCrossfx | Entry::FxsoundOther, Line::AppPresets) => {
            Some(tr(RULE_BY_APP_LONG))
        }
        (Entry::Cable | Entry::FxsoundCrossfx | Entry::FxsoundOther, Line::Unprocessed) => {
            Some(tr(CABLE_UNPROCESSED_LONG))
        }
        (Entry::Cable, Line::DefaultDevice) => Some(tr(CABLE_DEFAULT_DEVICE_LONG)),
        (Entry::Cable | Entry::FxsoundCrossfx | Entry::FxsoundOther, Line::Microphone) => {
            Some(tr(OUTPUT_INPUT_LONG))
        }
        (Entry::Cable, Line::Original) => Some(tr(CABLE_ORIGINAL_LONG)),
        (Entry::FxsoundCrossfx, Line::Needs) => Some(tr(DRIVER_NEEDS_LONG)),
        (Entry::FxsoundOther, Line::Needs) => Some(tr(DRIVER_OTHER_NEEDS_LONG)),
        (Entry::FxsoundCrossfx | Entry::FxsoundOther, Line::DefaultDevice) => {
            Some(tr(DRIVER_DEFAULT_DEVICE_LONG))
        }
        (Entry::FxsoundCrossfx, Line::Original) => Some(tr(DRIVER_ORIGINAL_LONG)),
        (Entry::FxsoundOther, Line::Original) => Some(tr(DRIVER_OTHER_ORIGINAL_LONG)),
        _ => None,
    }
}

/// What CrossFX's own driver, entry 3, is on the facts: what entry 4's `no_driver` remedy points to
/// (fix round 1 of wave 4, pb10, pc4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OwnDriver {
    /// Its devnode is there — working, in use, broken — or its install waits for the restart, or
    /// CrossFX's record has it and it was removed (fix round 2 of wave 4, r1): entry 3 is where to
    /// look, and its dialog has the remedy of the edition (the `.msi`'s needs two changes of the
    /// installation, which entry 4's own advice, one change, would not say).
    There,
    /// CrossFX's setup cannot install it here: Windows on ARM64, an installer that carries no
    /// driver, or the original FxSound installed.
    Unreachable,
    /// It is not there, and CrossFX's setup (or `.msi`) can install it.
    Installable,
}

/// What to do about `reason` of entry 3 or 4, translated: the Details dialog's text under the
/// reason's label (the driver design §4.1's table). The setup edition and the `.zip` get CrossFX's
/// setup program, the `.msi` edition its own installation to change, which the setup program does
/// not run over (pb5, pb6). Entry 4's `no_driver` says what `own`, CrossFX's own driver, is: there
/// already, out of reach here, or to be installed (pb10, pc4). `None` for the reasons of entries 1
/// and 2, whose texts are their own.
#[must_use]
pub fn remedy(reason: Reason, edition: Edition, own: OwnDriver) -> Option<String> {
    remedy_for(reason, edition, own, false)
}

/// [`remedy`] with whether the local `Install driver` button is offered: the states the button
/// covers then name it instead of setup or changing the `.msi` installation.
#[must_use]
pub fn remedy_for(
    reason: Reason,
    edition: Edition,
    own: OwnDriver,
    local_install: bool,
) -> Option<String> {
    let msi = edition == Edition::Msi;
    let other_entry = || entry_label(Entry::FxsoundOther);
    let own_entry = || entry_label(Entry::FxsoundCrossfx);
    Some(match reason {
        Reason::OriginalInstalled if msi => {
            tr_args(REMEDY_ORIGINAL_INSTALLED_MSI, &[&other_entry()])
        }
        Reason::OriginalInstalled => tr_args(REMEDY_ORIGINAL_INSTALLED, &[&other_entry()]),
        Reason::Arm64 => tr(REMEDY_ARM64),
        Reason::InstallFailed(_) if local_install => tr(REMEDY_INSTALL_FAILED_INSTALL),
        Reason::InstallFailed(_) if msi => tr(REMEDY_INSTALL_FAILED_MSI),
        Reason::InstallFailed(_) => tr(REMEDY_INSTALL_FAILED),
        Reason::NotInstalled if local_install => tr(REMEDY_NOT_INSTALLED_INSTALL),
        Reason::NotInstalled => tr(REMEDY_NOT_INSTALLED),
        Reason::MsiFeatureOff if local_install => tr(REMEDY_MSI_FEATURE_OFF_INSTALL),
        Reason::MsiFeatureOff => tr(REMEDY_MSI_FEATURE_OFF),
        Reason::NoDriverInSetup => tr(REMEDY_NO_DRIVER_IN_SETUP),
        Reason::ZipEdition => tr(REMEDY_ZIP_EDITION),
        Reason::Removed if local_install => tr(REMEDY_REMOVED_INSTALL),
        Reason::Removed if msi => tr(REMEDY_REMOVED_MSI),
        Reason::Removed => tr(REMEDY_REMOVED),
        Reason::RestartPending => tr(REMEDY_RESTART_PENDING),
        Reason::NoEndpoint => tr(REMEDY_NO_ENDPOINT),
        Reason::DisabledDevice => tr(REMEDY_DISABLED_DEVICE),
        Reason::DisabledEndpoint => tr(REMEDY_DISABLED_ENDPOINT),
        Reason::ProblemCode(code) => tr_args(REMEDY_PROBLEM_CODE, &[&code.to_string()]),
        Reason::OtherSession => tr(REMEDY_OTHER_SESSION),
        Reason::OtherDriverPresent => tr_args(REMEDY_OTHER_DRIVER_PRESENT, &[&other_entry()]),
        Reason::NoDriver => match own {
            OwnDriver::There => tr_args(REMEDY_NO_DRIVER_OWN_THERE, &[&own_entry()]),
            OwnDriver::Unreachable => tr(REMEDY_NO_DRIVER_NONE),
            OwnDriver::Installable if local_install => {
                tr_args(REMEDY_NO_DRIVER_INSTALL, &[&own_entry()])
            }
            OwnDriver::Installable if msi => tr_args(REMEDY_NO_DRIVER_MSI, &[&own_entry()]),
            OwnDriver::Installable => tr_args(REMEDY_NO_DRIVER, &[&own_entry()]),
        },
        Reason::InDevelopment
        | Reason::NotInThisVersion
        | Reason::Windows10
        | Reason::SmartAppControl
        | Reason::NoEligibleDevice
        | Reason::EnhancementsDisabled
        | Reason::EffectPack
        | Reason::ApoNotSetUp
        | Reason::ApoNotLoaded
        | Reason::NoCable => return None,
    })
}

/// Entry 1's remedy under its reason in the Details dialog, where the reason has one.
#[must_use]
pub fn apo_remedy(reason: Reason) -> Option<String> {
    match reason {
        Reason::ApoNotSetUp => Some(tr(APO_REMEDY_NOT_SET_UP)),
        Reason::ApoNotLoaded => Some(tr(APO_REMEDY_NOT_LOADED)),
        Reason::RestartPending => Some(tr(APO_REMEDY_RESTART_PENDING)),
        _ => None,
    }
}

/// What stops the effective entry's lane, in the status line's words (§7.2): the same words the
/// tray's tooltip carries. The application works it out from the engine's facts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Halt {
    /// The lane is held in exclusive mode by another application (the driver design §4.6).
    ExclusiveUse,
    /// CrossFX in another user's session has the lane, or this session is not the console's
    /// (§4.7).
    OtherSession,
    /// The output lane stands aside for this program, at the user's word (N8 of a processor).
    Processor(String),
    /// The original FxSound runs, and the lane waits for it (§4.7).
    WaitingForTheOriginal,
}

impl Halt {
    /// The status line's words for it, translated.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::ExclusiveUse => tr(STOPPED_EXCLUSIVE),
            Self::OtherSession => tr(STOPPED_OTHER_SESSION),
            Self::Processor(name) => tr_args(STOPPED_PROCESSOR, &[name]),
            Self::WaitingForTheOriginal => tr(WAITING_FOR_THE_ORIGINAL),
        }
    }
}

/// What the Experimental pane's «Режим звука» selector knows of the sound mode (the application
/// fills it in from the engine's resolution while the window is open): which entry runs, why each
/// of the others cannot, and what stops the one that runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModesPane {
    /// The engine's last resolution; `None` before it first said (no engine, or the endpoints are
    /// not read yet).
    pub resolution: Option<Resolution>,
    /// What stops the effective entry's lane, if anything.
    pub halt: Option<Halt>,
    /// The original FxSound runs: "Restore" and "Start now…" are disabled with their tooltip.
    pub original_running: bool,
    /// The elevated APO helper runs: every APO action is disabled.
    pub apo_busy: bool,
    /// `EngineState` records a pending removal (phase 2 waits for a Windows restart).
    pub apo_pending_removal: bool,
    /// The latest live APO status from the engine ([`crossfx_core::apo::ApoStatusSnapshot`]).
    pub apo: Option<crossfx_core::apo::ApoStatusSnapshot>,
    /// The installed helper and bundled package are present and the facts allow installing the
    /// FxSound driver locally: x64, an installed `setup.exe` or `.msi` copy that carries it, no
    /// original FxSound or other FxSound driver, no CrossFX devnode, no restart pending. Entry 3
    /// then offers «Установить драйвер» / "Install driver" instead of the setup/releases link.
    pub driver_install_available: bool,
    /// The helper is present and entry 3's devnode is CrossFX's to remove: not while the original
    /// FxSound is installed or running, and not outside the console session or in another user's
    /// session. Entry 3 shows «Удалить драйвер» / "Remove driver".
    pub driver_remove_available: bool,
    /// The driver helper runs (a dry run, install or removal): the driver buttons are disabled.
    pub driver_busy: bool,
    /// The engine's last audio input resolution (Windows, 1.2.1): independent of the output.
    pub input: Option<crossfx_core::audio_mode::InputResolution>,
    /// The name of the microphone the input resolution is about, where it is known.
    pub microphone: Option<String>,
    /// Its id in the device list.
    pub microphone_id: Option<String>,
    /// The connected microphones and what stands in the effect's way on each
    /// ([`crossfx_core::apo::ApoMicrophoneSnapshot::microphones`]), in the device list's order.
    pub microphones: Vec<MicrophoneFit>,
    /// That microphone is not set up, and CrossFX's effect is on it in the port it was in before
    /// (the helper's word, [`crossfx_core::apo_offers::PreviousPort`]).
    pub former_port: bool,
    /// The effect is on that microphone and is given RAW streams too
    /// ([`crossfx_core::apo::ApoMicrophoneSnapshot::raw_processed`]).
    pub raw_processed: bool,
}

/// The primary action of entry 1 for its current reason (rev 4 R4-D42).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApoPrimary {
    /// «Настроить…» / "Set up…" while not set up.
    SetUp,
    /// «Восстановить» / "Restore" when Windows did not load the effect.
    Restore,
    /// «Запустить сейчас…» / "Start now…" while a registration waits for its restart.
    StartNow,
}

impl ApoPrimary {
    /// The button's label, translated.
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::SetUp => tr(APO_SET_UP),
            Self::Restore => tr(APO_RESTORE),
            Self::StartNow => tr(APO_START_NOW),
        }
    }
}

impl ModesPane {
    /// Why `entry` cannot run, or `None` while it can — and while nothing is known: entry 2 to 0
    /// are the resolver's to judge; entry 1 before the engine has spoken is "not set up yet" in
    /// a build that ships it and "not in this version" otherwise.
    #[must_use]
    pub fn reason(&self, entry: Entry) -> Option<Reason> {
        match &self.resolution {
            Some(resolution) => resolution.status(entry).reason,
            None if entry == Entry::Apo => {
                if crossfx_core::apo::APO_SHIPPED {
                    Some(Reason::ApoNotSetUp)
                } else {
                    Some(Reason::NotInThisVersion)
                }
            }
            None => None,
        }
    }

    /// Whether a click, Space or Enter on `entry`'s row chooses it. Entry 1 does when it can run
    /// or while it is not set up yet (the click starts the set-up confirmation, rev 4 R4-D42);
    /// entry 2 always does (§7.4: with no cable the choice is kept, and `no_cable` says why it
    /// cannot run); entries 3 and 4 when they can run (the driver design §4.1, "enabled when").
    #[must_use]
    pub fn selectable(&self, entry: Entry) -> bool {
        entry == Entry::Cable
            || self.reason(entry).is_none()
            || (entry == Entry::Apo
                && matches!(
                    self.reason(entry),
                    Some(Reason::ApoNotSetUp | Reason::RestartPending | Reason::ApoNotLoaded)
                ))
    }

    /// Entry 1's primary action for its reason, if it has one.
    #[must_use]
    pub fn primary_action(&self, entry: Entry) -> Option<ApoPrimary> {
        if entry != Entry::Apo {
            return None;
        }
        match self.reason(entry)? {
            Reason::ApoNotSetUp => Some(ApoPrimary::SetUp),
            Reason::ApoNotLoaded => Some(ApoPrimary::Restore),
            Reason::RestartPending => Some(ApoPrimary::StartNow),
            _ => None,
        }
    }

    /// Whether `action` is disabled now: while the helper runs; and "Restore" and "Start now…"
    /// while the original FxSound runs (rev 4 R4-D42).
    #[must_use]
    pub fn primary_disabled(&self, action: ApoPrimary) -> bool {
        self.apo_busy || (action != ApoPrimary::SetUp && self.original_running)
    }

    /// The hover tooltip of a disabled primary action.
    #[must_use]
    pub fn primary_tip(&self, action: ApoPrimary) -> Option<String> {
        if self.apo_busy {
            Some(tr(APO_BUSY_TIP))
        } else if action != ApoPrimary::SetUp && self.original_running {
            Some(tr(WAITING_FOR_THE_ORIGINAL))
        } else {
            None
        }
    }

    /// Whether entry 1's secondary «Удалить APO…» action is shown: any registration or residue
    /// exists (COM/DLL/`AudioEngine`, a listed CLSID even with enhancements off or an effect pack,
    /// or `EngineState\Registered`) or a removal is pending, independently of whether an endpoint
    /// is currently runnable (rev 4 R4-D42: always present in the pane and Details when anything
    /// is registered/pending).
    #[must_use]
    pub fn remove_available(&self, entry: Entry) -> bool {
        entry == Entry::Apo
            && (self.apo_pending_removal
                || self.resolution.as_ref().is_some_and(|resolution| {
                    resolution.facts.apo.registered || resolution.facts.apo.registration_present
                })
                || matches!(
                    self.reason(entry),
                    None | Some(Reason::ApoNotLoaded | Reason::RestartPending)
                ))
    }

    /// The label of entry 1's button to the effect's options on the output: while nothing but
    /// Windows' switched-off enhancements stands in its way, and while it can run.
    #[must_use]
    pub fn options_label(&self, entry: Entry) -> Option<String> {
        (entry == Entry::Apo
            && self.output_options()
            && matches!(
                self.reason(entry),
                None | Some(Reason::EnhancementsDisabled)
            ))
        .then(|| tr(OPTIONS))
    }

    /// Whether the effect's options on the output can be looked at: this computer and this copy
    /// can have the effect at all.
    #[must_use]
    pub fn output_options(&self) -> bool {
        self.resolution.as_ref().is_some_and(|resolution| {
            let apo = resolution.facts.apo;
            apo.shipped && apo.windows_11 && !apo.arm64 && apo.installed && !apo.smart_app_control
        })
    }

    /// The same of the microphone.
    #[must_use]
    pub fn input_options(&self) -> bool {
        self.input.as_ref().is_some_and(|input| {
            crossfx_core::audio_mode::input_capture_system_supported(&input.facts)
                && input.facts.selected != crossfx_core::audio_mode::SelectedMicrophone::None
        })
    }

    /// Whether the microphone's effect waits for a consent of the user's: Windows' enhancements
    /// are off there, or its maker has effects of its own. Effects that cannot be read stand under
    /// the same reason, and no consent helps there.
    #[must_use]
    pub fn input_needs_consent(&self) -> bool {
        self.input_options()
            && matches!(
                self.input_reason(InputEntry::Apo),
                Some(InputReason::VendorEffects | InputReason::EnhancementsOff)
            )
            && !self
                .microphone_verdict()
                .is_some_and(|verdict| verdict.unfit)
    }

    /// The label of the button to the effect's options on the microphone, where that is the
    /// button to show: it is the way to set the effect up, or the effect runs.
    #[must_use]
    pub fn input_options_label(&self) -> Option<String> {
        if self.input_needs_consent() {
            return Some(tr(APO_SET_UP));
        }
        if !self.input_options() {
            return None;
        }
        match self.input_reason(InputEntry::Apo) {
            Some(InputReason::NotSetUp) if self.former_port => Some(tr(PORT_TICK)),
            None if self.input.as_ref()?.path == InputPath::Apo => Some(tr(OPTIONS)),
            _ => None,
        }
    }

    /// Whether «Удалить APO…» is disabled now: while the helper runs.
    #[must_use]
    pub const fn remove_disabled(&self) -> bool {
        self.apo_busy
    }

    /// The entry whose radio is on: the one that runs (with `auto` the effective entry is shown
    /// as selected, §7.2); before the engine has said, the user's own pick where it can run.
    #[must_use]
    pub fn selected(&self, chosen: &AudioMode) -> Option<Entry> {
        match &self.resolution {
            Some(resolution) => resolution.effective,
            None => chosen
                .chosen()
                .entry()
                .filter(|&entry| self.selectable(entry)),
        }
    }

    /// The entry the panel and the buttons are for: the hovered or focused row's, else the
    /// selected one's, else the user's own pick, else the cable (the one entry that is always
    /// there to be fixed). A pick of «APO», which never runs in 1.1.0, falls back to the cable as
    /// `auto` does (fix round 1 of wave 4, pa3): with nothing running, the status line then says
    /// what is missing and the panel offers "Get VB-CABLE…" (E3's own case), where APO's «В
    /// разработке» would offer no way to processed sound.
    #[must_use]
    pub fn panel_entry(&self, chosen: &AudioMode, hovered: Option<Entry>) -> Entry {
        if let Some(entry) = hovered {
            return entry;
        }
        // A chosen APO that needs its primary action (set up, restore or restart) keeps its
        // panel and button at rest: the pointer cannot reach the buttons from the top row
        // without crossing the rows below it, which would otherwise hide the action.
        if chosen.chosen() == AudioMode::Apo && self.primary_action(Entry::Apo).is_some() {
            return Entry::Apo;
        }
        if let Some(entry) = self.selected(chosen) {
            return entry;
        }
        // Nothing runs and nothing of the user's own picked another entry: with a driver that
        // can be installed from CrossFX's folder (1.2.1), entry 3's panel and its "Install
        // driver" button are what the user needs, rather than the cable entry.
        if self.driver_install_available
            && matches!(chosen.chosen(), AudioMode::Auto | AudioMode::Apo)
        {
            return Entry::FxsoundCrossfx;
        }
        chosen
            .chosen()
            .entry()
            .filter(|&entry| entry != Entry::Apo)
            .unwrap_or(Entry::Cable)
    }

    /// What CrossFX's own driver, entry 3, is on the engine's facts (pb10, pc4): what entry 4's
    /// `no_driver` remedy points to. Before the engine has said, nothing is known to be there.
    #[must_use]
    pub fn own_driver(&self) -> OwnDriver {
        let Some(resolution) = &self.resolution else {
            return OwnDriver::Installable;
        };
        let facts = resolution.facts.crossfx_driver;
        match self.reason(Entry::FxsoundCrossfx) {
            None => OwnDriver::There,
            Some(
                Reason::Arm64
                | Reason::NoDriverInSetup
                | Reason::OriginalInstalled
                | Reason::OtherDriverPresent,
            ) => OwnDriver::Unreachable,
            Some(Reason::Removed) => OwnDriver::There,
            Some(_) if facts.devnode.is_some() || facts.restart_pending => OwnDriver::There,
            Some(_) => OwnDriver::Installable,
        }
    }

    /// The one status line under the rows (§7.2), translated, or `None` for no line. A hovered or
    /// focused entry that cannot run says why; so does the entry the panel falls back to while
    /// nothing runs; otherwise it is the state of the entry that does: stopped or waiting, "In use"
    /// when the user chose it, "Chosen automatically" when `auto` did.
    #[must_use]
    pub fn status_line(&self, chosen: &AudioMode, hovered: Option<Entry>) -> Option<String> {
        let selected = self.selected(chosen);
        let subject =
            hovered.or_else(|| selected.is_none().then(|| self.panel_entry(chosen, None)));
        if let Some(reason) = subject.and_then(|entry| self.reason(entry)) {
            if subject == Some(Entry::FxsoundCrossfx) && self.original_running {
                return Some(tr(WAITING_FOR_THE_ORIGINAL));
            }
            return Some(reason_label_for(reason, self.driver_install_available));
        }
        if let Some(halt) = &self.halt {
            return Some(halt.label());
        }
        selected?;
        Some(if chosen.chosen().is_auto() {
            tr(CHOSEN_AUTOMATICALLY)
        } else {
            tr(IN_USE)
        })
    }

    /// Whether the "Choose automatically" link is offered: the choice is an explicit one (a value
    /// this version does not know runs as `auto`, and is none).
    #[must_use]
    pub fn offers_auto(chosen: &AudioMode) -> bool {
        chosen.chosen().entry().is_some()
    }

    /// How many cables the microphone could go through, on the engine's facts; none before it has
    /// said.
    #[must_use]
    pub fn microphone_cables(&self) -> u8 {
        self.resolution
            .as_ref()
            .map_or(0, |resolution| resolution.facts.microphone_cables)
    }

    /// Whether a virtual cable would be of use to the output now: nothing runs, the cable itself is
    /// what runs, or the user chose it and something else runs in its place. The APO and the
    /// FxSound driver need none. `true` until the engine has resolved: nothing speaks against it.
    #[must_use]
    pub fn output_wants_cable(&self, chosen: &AudioMode) -> bool {
        self.resolution.as_ref().is_none_or(|resolution| {
            matches!(resolution.effective, None | Some(Entry::Cable))
                || chosen.chosen().entry() == Some(Entry::Cable)
        })
    }

    /// How this copy of CrossFX was installed, as the engine's facts have it ([`Edition::Zip`]
    /// until it has spoken): what decides how the driver is got (the driver design §4.1).
    #[must_use]
    pub fn edition(&self) -> Edition {
        self.resolution
            .as_ref()
            .map_or_else(Edition::default, |resolution| {
                resolution.facts.crossfx_driver.edition
            })
    }

    /// `entry`'s action button, if its current state has one (§7.3, "Buttons"; the driver design
    /// §4.1's "Buttons"): "Get VB-CABLE…" for the cable while none is installed. `cable_missing` is
    /// the application's own read of the cable, which stands in until the engine has resolved.
    /// Entry 3 has one where the remedy is CrossFX's own installer — the driver was not installed
    /// by it (`not_installed`), this version's installer carries none (`no_driver_in_setup`), this
    /// is the `.zip` (`zip_edition`), or it is gone (`removed`): "Download CrossFX setup…" in the
    /// setup edition and the `.zip`, "CrossFX releases…" in the `.msi` edition, which the setup
    /// program does not run over ([`e3_driver_link`]). No other reason of any entry has a button:
    /// the label says what to do, and the dialog says how.
    #[must_use]
    pub fn action(&self, entry: Entry, cable_missing: bool) -> Option<NoticeLink> {
        match entry {
            Entry::Cable => {
                let no_cable = match &self.resolution {
                    Some(_) => self.reason(Entry::Cable) == Some(Reason::NoCable),
                    None => cable_missing,
                };
                no_cable.then_some(NoticeLink::VbCable)
            }
            Entry::FxsoundCrossfx => {
                if self.original_running {
                    return None;
                }
                match self.reason(entry)? {
                    Reason::NotInstalled
                    | Reason::MsiFeatureOff
                    | Reason::Removed
                    | Reason::InstallFailed(_)
                        if self.driver_install_available =>
                    {
                        Some(NoticeLink::InstallDriver)
                    }
                    Reason::NotInstalled
                    | Reason::NoDriverInSetup
                    | Reason::ZipEdition
                    | Reason::Removed => Some(e3_driver_link(self.edition())),
                    _ => None,
                }
            }
            Entry::Apo | Entry::FxsoundOther => None,
        }
    }

    /// Whether entry 3 shows its secondary «Удалить драйвер» / "Remove driver" button now.
    #[must_use]
    pub fn remove_driver_available(&self, entry: Entry) -> bool {
        entry == Entry::FxsoundCrossfx && self.driver_remove_available
    }
}

/// An input entry's name, translated.
#[must_use]
pub fn input_entry_label(entry: InputEntry) -> String {
    tr(entry.label())
}

/// An input reason's label, translated.
#[must_use]
pub fn input_reason_label(reason: InputReason) -> String {
    tr(reason.label())
}

/// The selected microphone runs through the APO: `%s` is its name.
pub const MICROPHONE_APO_WORKS: &str = "APO works on “%s”.";
/// Nothing stands in the APO's way on the microphone `%s`.
pub const MICROPHONE_APO_POSSIBLE: &str = "APO can be used on “%s”.";
/// The user has to agree to something first.
pub const MICROPHONE_APO_CONSENT: &str = "APO needs your consent on “%s”.";
/// The APO has no place on the microphone `%s`.
pub const MICROPHONE_APO_IMPOSSIBLE: &str = "APO cannot be used on “%s”.";
/// Before the names of the microphones to choose instead.
pub const CHOOSE_ANOTHER_MICROPHONE: &str = "Choose another microphone:";
/// No other connected microphone would do.
pub const NO_OTHER_MICROPHONE: &str = "No other microphone suits APO: use a virtual cable.";
/// The mark of such a microphone in the lists.
pub const NO_APO_MARK: &str = "no APO";
const OBSTACLE_ENHANCEMENTS: &str =
    "Audio enhancements are off in Windows: they have to be turned on.";
const OBSTACLE_VENDOR: &str =
    "It has the maker's own effects: choose whether APO runs with them or instead of them.";
const OBSTACLE_PACK: &str = "An effect pack of Windows is in use on it.";
const OBSTACLE_FORMAT: &str = "Its format in Windows is outside 8–384 kHz, 1–8 channels.";
const OBSTACLE_VIRTUAL: &str = "It is a virtual device, and APO is for real ones.";
const OBSTACLE_BLUETOOTH: &str =
    "Windows joins this Bluetooth headset's microphone and sound into one device.";
const OBSTACLE_DRIVER: &str = "Its driver is not working.";
const OBSTACLE_NO_SETTINGS: &str = "Windows keeps no effect settings for it.";
const OBSTACLE_UNREADABLE: &str = "Its effect settings in Windows cannot be read.";
/// `%s` is Windows' own name of the bus.
const OBSTACLE_BUS: &str =
    "It is connected through “%s”, where APO has not been confirmed to work.";
const OBSTACLE_BUS_UNKNOWN: &str = "Windows does not say how it is connected.";

/// What stands in the APO's way, as a sentence of its own, translated.
#[must_use]
pub fn obstacle_text(obstacle: &MicrophoneObstacle) -> String {
    match obstacle {
        MicrophoneObstacle::EnhancementsOff => tr(OBSTACLE_ENHANCEMENTS),
        MicrophoneObstacle::VendorEffects => tr(OBSTACLE_VENDOR),
        MicrophoneObstacle::EffectPack => tr(OBSTACLE_PACK),
        MicrophoneObstacle::DeviceFormat => tr(OBSTACLE_FORMAT),
        MicrophoneObstacle::Virtual => tr(OBSTACLE_VIRTUAL),
        MicrophoneObstacle::CombinedBluetooth => tr(OBSTACLE_BLUETOOTH),
        MicrophoneObstacle::DriverNotWorking => tr(OBSTACLE_DRIVER),
        MicrophoneObstacle::NoEffectSettings => tr(OBSTACLE_NO_SETTINGS),
        MicrophoneObstacle::Unreadable => tr(OBSTACLE_UNREADABLE),
        MicrophoneObstacle::Bus(bus) if bus.is_empty() => tr(OBSTACLE_BUS_UNKNOWN),
        MicrophoneObstacle::Bus(bus) => tr_args(OBSTACLE_BUS, &[bus]),
    }
}

/// The one clear word on the selected microphone and the APO ([`ModesPane::microphone_verdict`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophoneVerdict {
    /// Whether it works, with the microphone's name, translated.
    pub text: String,
    /// What has to be agreed to, or why it cannot be; `None` where nothing stands in the way.
    pub why: Option<String>,
    /// It cannot be used there: another microphone is the way.
    pub unfit: bool,
}

impl MicrophoneVerdict {
    /// Both sentences in one line.
    #[must_use]
    pub fn line(&self) -> String {
        match &self.why {
            Some(why) => format!("{} {why}", self.text),
            None => self.text.clone(),
        }
    }
}

/// An input reason's label with the microphone it is about, where the reason alone would leave the
/// user to guess which device it means. The name last: a line too narrow cuts it, not the reason.
#[must_use]
pub fn input_reason_of(reason: InputReason, microphone: Option<&str>) -> String {
    let label = input_reason_label(reason);
    match microphone.filter(|name| !name.is_empty()) {
        Some(name) if reason == InputReason::Ineligible => format!("{label}: {name}"),
        _ => label,
    }
}

/// The input entry `apo` outside the Audio input tab, where "APO" alone could be the output's.
pub const APO_FOR_THE_MICROPHONE: &str = "APO for the microphone";
/// The input entry `cable` there, for the same reason.
pub const CABLE_FOR_THE_MICROPHONE: &str = "Virtual cable for the microphone";

/// An input entry's name in a text that stands outside the Audio input tab (a notice), translated.
#[must_use]
pub fn input_entry_name(entry: InputEntry) -> String {
    match entry {
        InputEntry::Apo => tr(APO_FOR_THE_MICROPHONE),
        InputEntry::Cable => tr(CABLE_FOR_THE_MICROPHONE),
    }
}

/// Notice N7 for an input choice that cannot run and the entry used instead.
#[must_use]
pub fn input_n7(unavailable: InputUnavailable, effective: InputEntry) -> String {
    let chosen = input_entry_name(unavailable.entry);
    let instead = input_entry_name(effective);
    let reason = input_reason_label(unavailable.reason);
    let reason = reason.trim_end_matches('.');
    tr_args(N7, &[&chosen, &instead, reason])
}

/// One of the Audio input tab's seven captioned lines (1.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputLine {
    /// What must be installed.
    Needs,
    /// Whether it works on Windows 10.
    Windows10,
    /// What the echo canceller uses as its reference.
    EchoReference,
    /// PC sound along with the microphone.
    PcSound,
    /// Voice Clarity on the selected microphone.
    VoiceClarity,
    /// What becomes of the default recording device.
    DefaultDevice,
    /// What it does while the original FxSound runs.
    Original,
}

impl InputLine {
    /// The seven lines, top to bottom.
    pub const ALL: [Self; 7] = [
        Self::Needs,
        Self::Windows10,
        Self::EchoReference,
        Self::PcSound,
        Self::VoiceClarity,
        Self::DefaultDevice,
        Self::Original,
    ];

    /// The line's caption, translated.
    #[must_use]
    pub fn caption(self) -> String {
        match self {
            Self::Needs => tr(CAPTION_NEEDS),
            Self::Windows10 => tr(CAPTION_WINDOWS_10),
            Self::EchoReference => tr("Echo reference"),
            Self::PcSound => tr(CAPTION_PC_SOUND),
            Self::VoiceClarity => tr(CAPTION_VOICE_CLARITY),
            Self::DefaultDevice => tr(CAPTION_DEFAULT_DEVICE),
            Self::Original => tr(CAPTION_ORIGINAL),
        }
    }
}

/// `entry`'s short value of `line` in the Audio input tab, translated.
#[must_use]
pub fn input_value(entry: InputEntry, line: InputLine) -> String {
    match (entry, line) {
        (InputEntry::Apo, InputLine::Needs) => tr(INPUT_APO_NEEDS),
        (InputEntry::Cable, InputLine::Needs) => tr(INPUT_CABLE_NEEDS),
        (InputEntry::Apo, InputLine::Windows10) => tr(APO_WINDOWS_10),
        (InputEntry::Cable, InputLine::Windows10) => tr("Yes"),
        (InputEntry::Apo, InputLine::EchoReference) => tr(INPUT_ECHO_WINDOWS),
        (InputEntry::Cable, InputLine::EchoReference) => tr(INPUT_ECHO_SETTINGS),
        (InputEntry::Apo, InputLine::PcSound) => tr(INPUT_PC_SOUND_APO),
        (InputEntry::Cable, InputLine::PcSound) => tr(INPUT_PC_SOUND_CABLE),
        (InputEntry::Apo, InputLine::VoiceClarity) => tr(INPUT_VOICE_CLARITY_APO),
        (InputEntry::Cable, InputLine::VoiceClarity) => tr(INPUT_VOICE_CLARITY_CABLE),
        (InputEntry::Apo, InputLine::DefaultDevice) => tr(INPUT_DEFAULT_APO),
        (InputEntry::Cable, InputLine::DefaultDevice) => tr(INPUT_DEFAULT_CABLE),
        (InputEntry::Apo, InputLine::Original) => tr(APO_ORIGINAL),
        (InputEntry::Cable, InputLine::Original) => tr(CABLE_ORIGINAL),
    }
}

impl ModesPane {
    /// The input resolution, if the engine has sent one.
    #[must_use]
    pub const fn input_resolution(&self) -> Option<&InputResolution> {
        self.input.as_ref()
    }

    /// The entry whose input radio is shown: the one in use, else the set-up target
    /// (`intended`), else the user's explicit pick (even while it cannot run or processing is
    /// off), else none (`auto`).
    #[must_use]
    pub fn input_selected(&self, chosen: &crossfx_core::AudioInputMode) -> Option<InputEntry> {
        let explicit = chosen.chosen().entry_input();
        let Some(resolution) = &self.input else {
            return explicit;
        };
        resolution.effective.or(resolution.intended).or(explicit)
    }

    /// Why `entry` cannot run: its entry reason, or the input path's setup/off state for APO.
    #[must_use]
    pub fn input_reason(&self, entry: InputEntry) -> Option<InputReason> {
        let Some(resolution) = &self.input else {
            return match entry {
                InputEntry::Apo => Some(InputReason::NotSetUp),
                InputEntry::Cable => Some(InputReason::NoCable),
            };
        };
        if let Some(reason) = resolution.status(entry).reason {
            return Some(reason);
        }
        match (entry, resolution.path) {
            (
                InputEntry::Apo,
                InputPath::None(
                    reason @ (InputReason::RestartPending
                    | InputReason::NotLoaded
                    | InputReason::InputOff),
                ),
            ) => Some(reason),
            _ => None,
        }
    }

    /// Whether a click chooses `entry` in the Audio input tab: the virtual cable always (the
    /// choice is kept with its reason), and APO when usable or while not set up yet (the click
    /// starts its set-up; when a registration waits for its restart or reload the row is still
    /// selectable, with its repair action shown). A genuinely unavailable APO row is greyed and
    /// only reports why; while microphone processing is off both rows are selectable to save a
    /// choice for later.
    #[must_use]
    pub fn input_selectable(&self, entry: InputEntry) -> bool {
        if entry == InputEntry::Cable {
            return true;
        }
        let Some(resolution) = &self.input else {
            return true;
        };
        resolution.path == InputPath::None(InputReason::InputOff)
            || matches!(
                resolution.status(entry).reason,
                None | Some(
                    InputReason::NotSetUp | InputReason::RestartPending | InputReason::NotLoaded
                )
            )
            || self.input_needs_consent()
    }

    /// The entry whose input panel and buttons show: hovered/focused, else selected/intended, else
    /// the path fallback (cable's panel when the cable is what is missing or in use, APO's when
    /// it is the target or the only entry with a reason to show).
    #[must_use]
    pub fn input_panel_entry(
        &self,
        chosen: &crossfx_core::AudioInputMode,
        hovered: Option<InputEntry>,
    ) -> InputEntry {
        if let Some(entry) = hovered.or_else(|| self.input_selected(chosen)) {
            return entry;
        }
        if let Some(resolution) = &self.input {
            match resolution.path {
                InputPath::Cable => return InputEntry::Cable,
                InputPath::Apo => return InputEntry::Apo,
                InputPath::None(
                    InputReason::NoCable | InputReason::NeedsSecondCable | InputReason::CableInUse,
                ) => return InputEntry::Cable,
                InputPath::None(
                    InputReason::NotSetUp | InputReason::RestartPending | InputReason::NotLoaded,
                ) => return InputEntry::Apo,
                InputPath::None(_) => {}
            }
        }
        if chosen.chosen() == crossfx_core::AudioInputMode::Cable
            || matches!(
                self.input_reason(InputEntry::Apo),
                Some(reason)
                    if !matches!(
                        reason,
                        InputReason::NotSetUp
                            | InputReason::RestartPending
                            | InputReason::NotLoaded
                            | InputReason::InputOff
                    )
            )
        {
            return InputEntry::Cable;
        }
        InputEntry::Apo
    }

    /// The input status line, translated.
    #[must_use]
    pub fn input_status_line(
        &self,
        chosen: &crossfx_core::AudioInputMode,
        hovered: Option<InputEntry>,
    ) -> Option<String> {
        if let Some(entry) = hovered
            && let Some(reason) = self.input_reason(entry)
        {
            return Some(input_reason_of(reason, self.microphone.as_deref()));
        }
        let resolution = self.input.as_ref()?;
        if resolution.path == InputPath::None(InputReason::InputOff) {
            return Some(input_reason_label(InputReason::InputOff));
        }
        if let Some(unavailable) = resolution.unavailable
            && resolution.path
                != match unavailable.entry {
                    InputEntry::Apo => InputPath::Apo,
                    InputEntry::Cable => InputPath::Cable,
                }
        {
            return Some(input_reason_of(
                unavailable.reason,
                self.microphone.as_deref(),
            ));
        }
        match resolution.path {
            InputPath::Apo | InputPath::Cable => Some(if chosen.chosen().is_auto() {
                tr(CHOSEN_AUTOMATICALLY)
            } else {
                tr(IN_USE)
            }),
            InputPath::None(reason) => Some(input_reason_of(reason, self.microphone.as_deref())),
        }
    }

    /// What there is to say of the selected microphone and the APO, whichever way it goes now.
    /// `None` where the question does not arise or something else answers it: the APO cannot run on
    /// this computer, microphone processing is off, the APO waits for its restart or was not
    /// loaded, the PC's sound goes with the microphone, no microphone is known.
    #[must_use]
    pub fn microphone_verdict(&self) -> Option<MicrophoneVerdict> {
        let input = self.input.as_ref()?;
        if !crossfx_core::audio_mode::input_capture_system_supported(&input.facts)
            || !input.facts.input_enabled
            || matches!(
                self.input_reason(InputEntry::Apo),
                Some(
                    InputReason::RestartPending
                        | InputReason::NotLoaded
                        | InputReason::PcSoundInMic
                        | InputReason::NoMicrophone
                )
            )
        {
            return None;
        }
        let id = self.microphone_id.as_deref()?;
        let fit = self.microphones.iter().find(|fit| fit.endpoint == id)?;
        let verdict = |text: &str, why: Option<String>, unfit: bool| {
            Some(MicrophoneVerdict {
                text: text.to_owned(),
                why,
                unfit,
            })
        };
        let name = [fit.name.as_str()];
        match &fit.obstacle {
            _ if input.path == InputPath::Apo => {
                verdict(&tr_args(MICROPHONE_APO_WORKS, &name), None, false)
            }
            None => verdict(&tr_args(MICROPHONE_APO_POSSIBLE, &name), None, false),
            Some(obstacle) if obstacle.needs_consent() => verdict(
                &tr_args(MICROPHONE_APO_CONSENT, &name),
                Some(obstacle_text(obstacle)),
                false,
            ),
            Some(obstacle) => verdict(
                &tr_args(MICROPHONE_APO_IMPOSSIBLE, &name),
                Some(obstacle_text(obstacle)),
                true,
            ),
        }
    }

    /// The microphones to choose instead of a selected one the APO cannot be used on.
    #[must_use]
    pub fn other_microphones(&self) -> Vec<&MicrophoneFit> {
        alternatives(&self.microphones, self.microphone_id.as_deref())
    }

    /// Why the microphone `id` is marked in the lists: the APO is what processes the microphone, or
    /// would, and cannot be used on this one. The whole sentence; `None`: no mark.
    #[must_use]
    pub fn microphone_mark(
        &self,
        id: &str,
        chosen: &crossfx_core::AudioInputMode,
    ) -> Option<String> {
        let input = self.input.as_ref()?;
        if !crossfx_core::audio_mode::input_capture_system_supported(&input.facts)
            || !input.facts.input_enabled
            || !(chosen.chosen() == crossfx_core::AudioInputMode::Apo || input.wants_the_apo())
        {
            return None;
        }
        let fit = self.microphones.iter().find(|fit| fit.endpoint == id)?;
        let obstacle = fit.obstacle.as_ref().filter(|_| fit.unfit())?;
        Some(format!(
            "{} {}",
            tr_args(MICROPHONE_APO_IMPOSSIBLE, &[&fit.name]),
            obstacle_text(obstacle)
        ))
    }

    /// The input entry's primary action: set up/restore/start the capture APO when it is the
    /// target and microphone processing is on.
    #[must_use]
    pub fn input_primary_action(&self) -> Option<ApoPrimary> {
        let resolution = self.input.as_ref()?;
        if resolution.path == InputPath::Apo {
            return None;
        }
        if matches!(resolution.path, InputPath::None(InputReason::InputOff)) {
            return None;
        }
        match resolution.path {
            // The options are the way then: they take the other port's choices over.
            InputPath::None(InputReason::NotSetUp) if self.former_port => None,
            InputPath::None(InputReason::NotSetUp) => Some(ApoPrimary::SetUp),
            InputPath::None(InputReason::RestartPending) => Some(ApoPrimary::StartNow),
            InputPath::None(InputReason::NotLoaded) => Some(ApoPrimary::Restore),
            _ => None,
        }
    }

    /// A link button for the shown input entry (VB-CABLE while no cable is installed).
    #[must_use]
    pub fn input_action(&self, entry: InputEntry, cable_missing: bool) -> Option<NoticeLink> {
        if entry != InputEntry::Cable {
            return None;
        }
        let no_cable = match &self.input {
            Some(resolution) => match resolution.path {
                InputPath::None(InputReason::NoCable) => true,
                _ => resolution.status(InputEntry::Cable).reason == Some(InputReason::NoCable),
            },
            None => cable_missing,
        };
        no_cable.then_some(NoticeLink::VbCable)
    }

    /// Whether the Audio input tab shows the capture-only Remove APO button: a capture
    /// registration (COM/list) or pending capture registration exists.
    #[must_use]
    pub fn input_remove_available(&self) -> bool {
        self.input
            .as_ref()
            .is_some_and(InputResolution::capture_registered)
    }
}

/// The Audio input entry's Details dialog.
#[must_use]
pub fn input_details(entry: InputEntry, pane: &ModesPane) -> ModeDetails {
    let plain = |text: String| DetailsBlock {
        caption: None,
        text,
        link: false,
    };
    let mut blocks = vec![plain(match entry {
        InputEntry::Apo => tr(INPUT_DETAILS_APO),
        InputEntry::Cable => tr(INPUT_DETAILS_CABLE),
    })];
    if entry == InputEntry::Apo {
        if pane.raw_processed {
            // Not unprocessed for certain then, nor processed: Windows decides, as the option says.
        } else if crossfx_core::apo::BROWSER_RAW.names_browsers() {
            blocks.push(plain(tr(APO_MICROPHONE_LONG_RAW_BROWSER)));
        } else {
            blocks.push(plain(tr(APO_MICROPHONE_LONG_RAW)));
        }
        if crossfx_core::apo::MIC_APO == crossfx_core::apo::MicApo::CommunicationsOnly {
            blocks.push(plain(tr(APO_MICROPHONE_CALLS_ONLY)));
        }
    }
    if let Some(reason) = pane.input_reason(entry) {
        let remedy = match reason {
            InputReason::NotSetUp => Some(tr(APO_REMEDY_NOT_SET_UP)),
            InputReason::RestartPending => Some(tr(APO_REMEDY_RESTART_PENDING)),
            InputReason::NotLoaded => Some(tr(APO_REMEDY_NOT_LOADED)),
            InputReason::NoCable | InputReason::NeedsSecondCable | InputReason::CableInUse => {
                Some(tr(CABLE_NEEDS_LONG))
            }
            InputReason::PcSoundInMic => Some(tr(INPUT_PC_SOUND_APO)),
            _ => None,
        };
        if let Some(text) = remedy {
            blocks.push(DetailsBlock {
                caption: Some(input_reason_label(reason)),
                text,
                link: false,
            });
        }
    }
    ModeDetails {
        title: tr(AUDIO_INPUT_DETAILS_TITLE),
        heading: Some(input_entry_label(entry)),
        blocks,
        remove_apo: entry == InputEntry::Apo && pane.input_remove_available(),
        options: entry == InputEntry::Apo && pane.input_options(),
        apo_busy: pane.remove_disabled(),
    }
}

/// One paragraph of a Details dialog, with the caption it answers where it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailsBlock {
    /// The caption over it: a panel line's, or a reason's label.
    pub caption: Option<String>,
    /// The text, wrapped in the dialog.
    pub text: String,
    /// The text is a web address, drawn as a link that opens it in the browser (fix round 1 of
    /// wave 4, pa7: the driver's source address, which the dialog's own paragraph points to).
    pub link: bool,
}

/// What a Details dialog shows (§7.0, §7.3): scrollable and wrapped, with room for every long
/// form. Entries 3 and 4's is the driver design's «Драйвер FxSound» (§4.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeDetails {
    /// The window's title, translated.
    pub title: String,
    /// A heading line under the title: the entry's name.
    pub heading: Option<String>,
    /// The paragraphs, top to bottom.
    pub blocks: Vec<DetailsBlock>,
    /// Entry 1's secondary «Удалить APO…» button while anything is registered or pending.
    pub remove_apo: bool,
    /// The button to the effect's options on the device in use.
    pub options: bool,
    /// Whether the elevated helper is running now: the Details «Удалить APO…» button is
    /// disabled with its busy tooltip (rev 4 R4-D42: every APO action is disabled while busy).
    pub apo_busy: bool,
}

/// In the Details dialogs of entries 2 to 4: there are two devices then, and spatial sound belongs
/// on one of them, which the dialog of [`crate::dialogs::device_effects`] names.
pub const SPATIAL_ONCE: &str = "Switch spatial sound on at one device only. Settings > Audio > \
                                Device effects… tells you which.";

/// [`SPATIAL_ONCE`] under the name of the dialog it points to.
fn spatial_once() -> DetailsBlock {
    DetailsBlock {
        caption: Some(tr(DEVICE_EFFECTS_TITLE)),
        text: tr(SPATIAL_ONCE),
        link: false,
    }
}

/// `entry`'s Details dialog on `pane`. Entry 1's is its one paragraph (§7.0); entry 2's is its
/// long forms, and while no cable is installed what VB-CABLE is and that CrossFX does not install
/// it (the reason's remedy); entries 3 and 4's is the driver design's dialog (built by `driver_details`).
#[must_use]
pub fn details(entry: Entry, pane: &ModesPane) -> ModeDetails {
    let title = tr(DETAILS_TITLE);
    let heading = Some(entry_label(entry));
    match entry {
        Entry::Apo => {
            let mut blocks = Vec::new();
            if let Some(reason) = pane.reason(Entry::Apo)
                && let Some(text) = apo_remedy(reason)
            {
                blocks.push(DetailsBlock {
                    caption: Some(reason_label(reason)),
                    text,
                    link: false,
                });
            }
            let plain = |text: String| DetailsBlock {
                caption: None,
                text,
                link: false,
            };
            blocks.push(plain(tr(APO_DETAILS)));
            blocks.push(plain(tr(APO_DETAILS_SWITCHING)));
            blocks.push(plain(tr(APO_DETAILS_SCOPE)));
            blocks.push(plain(tr(APO_DETAILS_WITHOUT)));
            blocks.push(plain(tr(APO_DETAILS_CALLS)));
            blocks.push(plain(tr(APO_DETAILS_MICROPHONE)));
            ModeDetails {
                title,
                heading,
                blocks,
                remove_apo: pane.remove_available(Entry::Apo),
                options: pane.output_options(),
                apo_busy: pane.remove_disabled(),
            }
        }
        Entry::Cable => {
            let mut blocks: Vec<DetailsBlock> = Line::ALL
                .into_iter()
                .filter_map(|line| {
                    Some(DetailsBlock {
                        caption: Some(line.caption()),
                        text: long_form(entry, line, pane.microphone_cables())?,
                        link: false,
                    })
                })
                .collect();
            blocks.push(spatial_once());
            if let Some(reason) = pane.reason(entry) {
                blocks.insert(
                    0,
                    DetailsBlock {
                        caption: Some(reason_label(reason)),
                        text: tr(VB_CABLE_EXPLAINED),
                        link: false,
                    },
                );
            }
            ModeDetails {
                title,
                heading,
                blocks,
                remove_apo: false,
                options: false,
                apo_busy: false,
            }
        }
        Entry::FxsoundCrossfx | Entry::FxsoundOther => driver_details(entry, pane),
    }
}

/// The dialog «Драйвер FxSound» of entry 3 or 4 (the driver design §4.1, §12.4), top to bottom:
/// whose driver it is and that CrossFX is not affiliated with FxSound LLC; the source as FxSound
/// LLC published it and that the shipped binary predates the tag, with the address; the two
/// licences, and where their texts are installed; the long forms of the panel's lines; and, while
/// the entry cannot run, its reason's label with what to do about it.
fn driver_details(entry: Entry, pane: &ModesPane) -> ModeDetails {
    let own = entry == Entry::FxsoundCrossfx;
    let plain = |text: String| DetailsBlock {
        caption: None,
        text,
        link: false,
    };
    let captioned = |caption: String, text: String| DetailsBlock {
        caption: Some(caption),
        text,
        link: false,
    };
    let mut blocks = vec![
        plain(if own {
            tr(DRIVER_BY_FXSOUND)
        } else {
            tr(DRIVER_BY_ANOTHER)
        }),
        captioned(tr(CAPTION_SOURCE), tr(DRIVER_SOURCE)),
        DetailsBlock {
            caption: None,
            text: DRIVER_SOURCE_URL.to_owned(),
            link: true,
        },
        captioned(tr(CAPTION_LICENCES), tr(DRIVER_LICENCES)),
    ];
    // The licence texts are installed where the installer carried the driver (`FxvadBundled = 1`);
    // the `.zip` carries none.
    let facts = pane
        .resolution
        .as_ref()
        .map(|resolution| resolution.facts.crossfx_driver);
    if facts.is_some_and(|facts| facts.bundled && facts.edition != Edition::Zip) {
        blocks.push(plain(tr(DRIVER_LICENCE_FILES)));
    }
    blocks.extend(Line::ALL.into_iter().filter_map(|line| {
        Some(captioned(
            line.caption(),
            long_form(entry, line, pane.microphone_cables())?,
        ))
    }));
    blocks.push(spatial_once());
    let local_install = pane.driver_install_available;
    if entry == Entry::FxsoundCrossfx && pane.original_running {
        // While the original FxSound runs, CrossFX neither installs nor removes its driver;
        // setup instructions would contradict the status line and the disabled action.
        blocks.push(plain(tr(WAITING_FOR_THE_ORIGINAL)));
    } else if let Some(reason) = pane.reason(entry)
        && let Some(remedy) = remedy_for(reason, pane.edition(), pane.own_driver(), local_install)
    {
        blocks.push(captioned(reason_label_for(reason, local_install), remedy));
    }
    ModeDetails {
        title: tr(DRIVER_DETAILS_TITLE),
        heading: Some(entry_label(entry)),
        blocks,
        remove_apo: false,
        options: false,
        apo_busy: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::audio_mode::{
        ApoFacts, CrossfxDriverFacts, Entry, InputFacts, Reason, SelectedMicrophone, Unavailable,
        resolve_input,
    };

    #[test]
    fn n7_quotes_both_entries_and_ends_with_the_reason_as_a_sentence() {
        let text = n7(
            Unavailable {
                entry: Entry::Apo,
                reason: Reason::InDevelopment,
            },
            Entry::Cable,
        );
        assert_eq!(
            text,
            "“APO” is unavailable, so CrossFX uses “Virtual cable”. In development."
        );
        let text = n7(
            Unavailable {
                entry: Entry::FxsoundCrossfx,
                reason: Reason::ProblemCode(52),
            },
            Entry::FxsoundOther,
        );
        assert_eq!(
            text,
            "“FxSound driver (installed by CrossFX)” is unavailable, so CrossFX uses “FxSound \
             driver (installed separately)”. Not working (code 52)."
        );
    }

    #[test]
    fn a_reason_with_a_number_shows_it_and_one_without_shows_none() {
        assert_eq!(
            reason_label(Reason::InstallFailed(13)),
            "Could not be installed (code 13)"
        );
        assert_eq!(reason_label(Reason::NoCable), "No virtual cable installed");
        for reason in Reason::ALL {
            let label = reason_label(reason);
            assert!(!label.contains("%s"), "{reason:?}: {label}");
            assert_eq!(label.contains("(code "), reason.number().is_some());
        }
    }

    #[test]
    fn a9_names_the_entry_now_and_the_one_before() {
        assert_eq!(
            a9(Entry::FxsoundCrossfx, Entry::Cable),
            "CrossFX 1.1 now uses “FxSound driver (installed by CrossFX)” instead of “Virtual \
             cable”. To go back, choose it in Settings > Experimental > Audio output."
        );
    }

    #[test]
    fn e3_offers_the_driver_only_where_crossfxs_setup_can_install_it() {
        let offerable = ModeFacts {
            crossfx_driver: CrossfxDriverFacts {
                edition: Edition::Setup,
                bundled: true,
                ..CrossfxDriverFacts::default()
            },
            ..ModeFacts::default()
        };
        assert!(e3_offers_the_driver(&offerable, false));
        let msi = ModeFacts {
            crossfx_driver: CrossfxDriverFacts {
                edition: Edition::Msi,
                ..offerable.crossfx_driver
            },
            ..offerable
        };
        assert!(e3_offers_the_driver(&msi, false));
        let not = |change: fn(&mut CrossfxDriverFacts)| {
            let mut facts = offerable;
            change(&mut facts.crossfx_driver);
            e3_offers_the_driver(&facts, false)
        };
        assert!(!not(|d| d.arm64 = true), "ARM64");
        assert!(!not(|d| d.edition = Edition::Zip), "the .zip");
        assert!(
            !not(|d| d.original_installed = true),
            "the original installed"
        );
        assert!(!not(|d| d.bundled = false), "FxvadBundled = 0");
        assert!(
            !e3_offers_the_driver(&offerable, true),
            "the original running"
        );
        let mut other = offerable;
        other.other_driver = Some(DriverState::Working);
        assert!(
            !e3_offers_the_driver(&other, false),
            "another program's FxSound driver"
        );
        assert!(!e3_offers_the_driver(&ModeFacts::default(), false));
        assert_eq!(e3_driver_link(Edition::Setup), NoticeLink::CrossfxSetup);
        assert_eq!(e3_driver_link(Edition::Zip), NoticeLink::CrossfxSetup);
        assert_eq!(e3_driver_link(Edition::Msi), NoticeLink::CrossfxReleases);
    }

    // ---- the selector pane's model (S2) ------------------------------------------------------

    use crossfx_core::audio_mode::{DriverState, resolve};

    /// A resolution on `facts` for the user's `chosen` mode.
    fn pane(chosen: &AudioMode, facts: &ModeFacts, halt: Option<Halt>) -> ModesPane {
        ModesPane {
            resolution: Some(resolve(chosen, facts)),
            halt,
            ..ModesPane::default()
        }
    }

    /// A PC with a cable and CrossFX's driver working, or either of them missing.
    fn pc(cable: bool, driver: bool) -> ModeFacts {
        ModeFacts {
            crossfx_driver: CrossfxDriverFacts {
                devnode: driver.then_some(DriverState::Working),
                edition: Edition::Setup,
                bundled: true,
                ..CrossfxDriverFacts::default()
            },
            cable,
            ..ModeFacts::default()
        }
    }

    #[test]
    fn what_can_be_chosen_follows_the_resolver_and_apo_never_can() {
        let auto = AudioMode::Auto;
        let driver = pane(&auto, &pc(true, true), None);
        for entry in [Entry::Cable, Entry::FxsoundCrossfx] {
            assert!(driver.selectable(entry), "{entry}");
        }
        for entry in [Entry::Apo, Entry::FxsoundOther] {
            assert!(!driver.selectable(entry), "{entry}");
        }
        // The cable can always be chosen: with none installed the choice is kept, and the status
        // line says why it cannot run.
        let nothing = pane(&auto, &pc(false, false), None);
        assert!(nothing.selectable(Entry::Cable));
        assert_eq!(nothing.reason(Entry::Cable), Some(Reason::NoCable));
        // Before the engine has said, entry 1 is "not set up yet" in a build that ships it (and
        // "not in this version" otherwise); the others are always open to the choice.
        let unknown = ModesPane::default();
        let apo_reason = if crossfx_core::apo::APO_SHIPPED {
            Reason::ApoNotSetUp
        } else {
            Reason::NotInThisVersion
        };
        assert_eq!(unknown.reason(Entry::Apo), Some(apo_reason));
        for entry in [Entry::Cable, Entry::FxsoundCrossfx, Entry::FxsoundOther] {
            assert_eq!(unknown.reason(entry), None, "{entry}");
            assert!(unknown.selectable(entry), "{entry}");
        }
        assert_eq!(
            unknown.selectable(Entry::Apo),
            apo_reason == Reason::ApoNotSetUp
        );
    }

    #[test]
    fn the_selected_entry_is_the_one_that_runs_and_the_panel_goes_to_what_is_looked_at() {
        let auto = AudioMode::Auto;
        let facts = pc(true, true);
        let driver = pane(&auto, &facts, None);
        assert_eq!(driver.selected(&auto), Some(Entry::FxsoundCrossfx));
        assert_eq!(driver.panel_entry(&auto, None), Entry::FxsoundCrossfx);
        assert_eq!(driver.panel_entry(&auto, Some(Entry::Apo)), Entry::Apo);
        // A choice that cannot run (APO, from the command line): the entry that runs is selected,
        // and the panel is for it.
        let apo = AudioMode::Apo;
        let fallback = pane(&apo, &facts, None);
        assert_eq!(fallback.selected(&apo), Some(Entry::FxsoundCrossfx));
        // Nothing runs: no radio is on; the panel is for the choice, or else for the cable — and
        // for the cable too where the choice is «APO», which never runs in 1.1.0 (pa3): its
        // `no_cable` and "Get VB-CABLE…" say how to get sound processed, as with `auto`.
        let none = pane(&apo, &pc(false, false), None);
        assert_eq!(none.selected(&apo), None);
        assert_eq!(none.panel_entry(&apo, None), Entry::Cable);
        assert_eq!(
            none.status_line(&apo, None).as_deref(),
            Some(reason_label(Reason::NoCable).as_str())
        );
        assert_eq!(
            none.action(none.panel_entry(&apo, None), true),
            Some(NoticeLink::VbCable)
        );
        // Looked at, «APO» still shows its own panel.
        assert_eq!(none.panel_entry(&apo, Some(Entry::Apo)), Entry::Apo);
        let cable_chosen = pane(&AudioMode::Cable, &pc(false, false), None);
        assert_eq!(
            cable_chosen.panel_entry(&AudioMode::Cable, None),
            Entry::Cable
        );
        let none_auto = pane(&auto, &pc(false, false), None);
        assert_eq!(none_auto.panel_entry(&auto, None), Entry::Cable);
        // Before the engine has said: the user's own pick where it can run.
        let unknown = ModesPane::default();
        assert_eq!(unknown.selected(&AudioMode::Cable), Some(Entry::Cable));
        assert_eq!(
            unknown.selected(&AudioMode::Apo),
            crossfx_core::apo::APO_SHIPPED.then_some(Entry::Apo)
        );
        assert_eq!(unknown.selected(&auto), None);
        // A value from a later version runs as `auto`.
        let later = AudioMode::Other("sixth".to_owned());
        assert_eq!(driver.selected(&later), Some(Entry::FxsoundCrossfx));
        assert!(!ModesPane::offers_auto(&later));
        assert!(!ModesPane::offers_auto(&auto));
        assert!(ModesPane::offers_auto(&AudioMode::Apo));
    }

    #[test]
    fn the_status_line_is_the_reason_of_what_is_looked_at_else_the_state_of_what_runs() {
        let auto = AudioMode::Auto;
        let cable = AudioMode::Cable;
        let facts = pc(true, false);
        let running = pane(&auto, &facts, None);
        assert_eq!(
            running.status_line(&auto, None).as_deref(),
            Some("Chosen automatically")
        );
        assert_eq!(
            pane(&cable, &facts, None)
                .status_line(&cable, None)
                .as_deref(),
            Some("In use")
        );
        // A hovered entry that cannot run says why; one that can leaves the state as it is.
        assert_eq!(
            running.status_line(&auto, Some(Entry::Apo)).as_deref(),
            Some("Not in this version")
        );
        assert_eq!(
            running
                .status_line(&auto, Some(Entry::FxsoundCrossfx))
                .as_deref(),
            Some("Not installed: tick it in CrossFX's setup")
        );
        assert_eq!(
            running.status_line(&auto, Some(Entry::Cable)).as_deref(),
            Some("Chosen automatically")
        );
        // What stops the lane comes before "In use".
        for (halt, text) in [
            (
                Halt::ExclusiveUse,
                "Stopped: the device is in exclusive use",
            ),
            (
                Halt::OtherSession,
                "Stopped: another user's CrossFX uses it",
            ),
            (
                Halt::Processor("Sonar.exe".to_owned()),
                "Stopped: Sonar.exe processes the sound",
            ),
            (
                Halt::WaitingForTheOriginal,
                "Waiting: the original FxSound is running",
            ),
        ] {
            assert_eq!(
                pane(&auto, &facts, Some(halt))
                    .status_line(&auto, None)
                    .as_deref(),
                Some(text)
            );
        }
        // Nothing runs: the reason of the entry the panel falls back to; nothing at all before
        // the engine has spoken.
        let none = pane(&auto, &pc(false, false), None);
        assert_eq!(
            none.status_line(&auto, None).as_deref(),
            Some("No virtual cable installed")
        );
        assert_eq!(ModesPane::default().status_line(&auto, None), None);
        // An explicit choice that cannot run: what runs instead is "In use", the choice's own
        // reason is one hover away.
        let apo = AudioMode::Apo;
        assert_eq!(
            pane(&apo, &facts, None).status_line(&apo, None).as_deref(),
            Some("In use")
        );
    }

    #[test]
    fn the_cable_has_get_vb_cable_while_none_is_installed_and_apo_and_entry_four_have_no_button() {
        let auto = AudioMode::Auto;
        let without = pane(&auto, &pc(false, false), None);
        assert_eq!(
            without.action(Entry::Cable, false),
            Some(NoticeLink::VbCable)
        );
        let with = pane(&auto, &pc(true, false), None);
        assert_eq!(with.action(Entry::Cable, true), None, "the resolution wins");
        // Before the resolution, the application's own read stands in.
        assert_eq!(
            ModesPane::default().action(Entry::Cable, true),
            Some(NoticeLink::VbCable)
        );
        assert_eq!(ModesPane::default().action(Entry::Cable, false), None);
        // The driver of entry 3 has its own buttons (below); nothing else has one.
        for entry in [Entry::Apo, Entry::FxsoundOther] {
            assert_eq!(without.action(entry, true), None, "{entry}");
        }
        assert_eq!(
            ModesPane::default().action(Entry::FxsoundCrossfx, true),
            None
        );
    }

    #[test]
    fn every_entry_has_all_seven_values_and_the_cable_and_the_drivers_five_long_forms() {
        for entry in Entry::ALL {
            for line in Line::ALL {
                let value = value(entry, line, 0);
                assert!(!value.is_empty() && !value.contains("%s"), "{value:?}");
            }
        }
        let long_forms = |entry| {
            Line::ALL
                .into_iter()
                .filter(|&line| long_form(entry, line, 0).is_some())
                .collect::<Vec<_>>()
        };
        let six = [
            Line::Needs,
            Line::AppPresets,
            Line::Unprocessed,
            Line::DefaultDevice,
            Line::Microphone,
            Line::Original,
        ];
        for entry in [Entry::Cable, Entry::FxsoundCrossfx, Entry::FxsoundOther] {
            assert_eq!(long_forms(entry), six, "{entry}");
        }
        assert!(long_forms(Entry::Apo).is_empty());
        // Entry 1's values in 1.2.0 (rev 4 R4-D42), word for word.
        let apo = |line| value(Entry::Apo, line, 0);
        assert_eq!(apo(Line::Needs), "CrossFX's setup.exe or .msi");
        assert_eq!(apo(Line::Windows10), "No, Windows 11 only");
        assert_eq!(apo(Line::AppPresets), "One at a time");
        assert_eq!(apo(Line::Unprocessed), "Exclusive sound, some devices");
        assert_eq!(apo(Line::DefaultDevice), "Stays your device");
        assert_eq!(apo(Line::Microphone), "Chosen in Audio input");
        assert_eq!(apo(Line::Original), "CrossFX pauses while it runs");
        // Entry 2's: the cable has presets for applications, one at a time (item 3.6, W7/W8).
        let cable = |line| value(Entry::Cable, line, 0);
        assert_eq!(cable(Line::Windows10), "Yes");
        assert_eq!(cable(Line::AppPresets), "One at a time");
        assert_eq!(cable(Line::Microphone), "Chosen in Audio input");
        assert_eq!(Line::Microphone.caption(), "Microphone");
    }

    #[test]
    fn the_output_microphone_line_points_to_audio_input_and_input_entries_have_their_lines() {
        for entry in Entry::ALL {
            assert_eq!(
                value(entry, Line::Microphone, 0),
                "Chosen in Audio input",
                "{entry}"
            );
        }
        for entry in [Entry::Cable, Entry::FxsoundCrossfx, Entry::FxsoundOther] {
            assert_eq!(
                long_form(entry, Line::Microphone, 0).as_deref(),
                Some(OUTPUT_INPUT_LONG),
                "{entry}"
            );
        }
        assert!(long_form(Entry::Apo, Line::Microphone, 0).is_none());
        assert_eq!(InputLine::ALL.len(), 7);
        for line in InputLine::ALL {
            assert!(!line.caption().is_empty());
            for entry in InputEntry::ALL {
                let text = input_value(entry, line);
                assert!(!text.is_empty() && !text.contains("%s"), "{text:?}");
            }
        }
        // The owner's rule: one name of the mode on both tabs.
        assert_eq!(input_entry_label(InputEntry::Apo), "APO");
        assert_eq!(
            input_entry_label(InputEntry::Apo),
            entry_label(Entry::Apo),
            "both tabs name the mode the same"
        );
        assert_eq!(input_entry_label(InputEntry::Cable), "Virtual cable");
        assert_eq!(
            input_value(InputEntry::Apo, InputLine::EchoReference),
            "Chosen by Windows"
        );
        assert_eq!(
            input_value(InputEntry::Cable, InputLine::EchoReference),
            "As set in Microphone settings"
        );
    }

    #[test]
    fn entries_three_and_four_have_the_driver_designs_values_word_for_word() {
        // The driver design §4.1's table: what each of the two says on its own, and what they share.
        let three = |line| value(Entry::FxsoundCrossfx, line, 0);
        let four = |line| value(Entry::FxsoundOther, line, 0);
        assert_eq!(three(Line::Needs), "FxSound LLC's driver, from setup");
        assert_eq!(four(Line::Needs), "FxSound driver from another program");
        assert_eq!(three(Line::Original), "Not installed beside it");
        assert_eq!(four(Line::Original), "Same device; CrossFX steps aside");
        for line in [Line::DefaultDevice, Line::Microphone] {
            assert_eq!(three(line), four(line), "{line:?}");
        }
        assert_eq!(
            three(Line::DefaultDevice),
            "FxSound device, while processing"
        );
        assert_eq!(three(Line::Microphone), "Chosen in Audio input");
        // What the lane modes treat alike is the cable's: Windows 10, no application presets in
        // this version (item 3.6 is 1.2.0's), the same streams played unprocessed.
        for entry in [Entry::FxsoundCrossfx, Entry::FxsoundOther] {
            assert_eq!(value(entry, Line::Windows10, 0), "Yes");
            assert_eq!(value(entry, Line::AppPresets, 0), "One at a time");
            assert_eq!(
                value(entry, Line::Unprocessed, 0),
                value(Entry::Cable, Line::Unprocessed, 0)
            );
            assert_eq!(
                long_form(entry, Line::Unprocessed, 0),
                long_form(Entry::Cable, Line::Unprocessed, 0)
            );
        }
        // At most 35 characters in English (§4.1), and never the two entries' own labels.
        for entry in [Entry::FxsoundCrossfx, Entry::FxsoundOther] {
            for line in Line::ALL {
                let text = value(entry, line, 0);
                assert!(text.chars().count() <= 35, "{entry} {line:?}: {text}");
            }
        }
        // The long forms, word for word.
        let long = |entry, line| long_form(entry, line, 0).unwrap();
        assert_eq!(
            long(Entry::FxsoundCrossfx, Line::Needs),
            "FxSound LLC's signed driver, unmodified, installed by CrossFX's setup.exe or .msi"
        );
        assert_eq!(
            long(Entry::FxsoundOther, Line::Needs),
            "An FxSound LLC driver installed by another program, such as the original FxSound"
        );
        assert_eq!(
            long(Entry::FxsoundCrossfx, Line::DefaultDevice),
            "The FxSound device while CrossFX processes, given back when it stops"
        );
        assert_eq!(
            long(Entry::FxsoundOther, Line::Microphone),
            OUTPUT_INPUT_LONG
        );
        assert!(
            long(Entry::FxsoundCrossfx, Line::Original)
                .contains("never removes a driver while the original FxSound is installed")
        );
        assert_eq!(
            long(Entry::FxsoundOther, Line::Original),
            "Often the original FxSound's own device; CrossFX steps aside while it runs"
        );
    }

    #[test]
    fn the_details_dialogs_of_entries_one_and_two_say_what_the_design_says() {
        let auto = AudioMode::Auto;
        // Entry 1: the 1.2.0 paragraphs (rev 4 R4-D42), with no in-development wording.
        let pane_ = pane(&auto, &pc(true, false), None);
        let apo = details(Entry::Apo, &pane_);
        assert_eq!(apo.title, "Audio mode details");
        assert_eq!(apo.heading.as_deref(), Some("APO"));
        // With the capture APO the dialog carries its microphone paragraph as the last block:
        // what the effect is, its switching, scope, what this mode has no use for, calls and
        // the microphone path.
        assert_eq!(apo.blocks.len(), 6);
        for block in &apo.blocks {
            assert_eq!(block.caption, None);
        }
        assert_eq!(apo.blocks[0].text, APO_DETAILS);
        assert!(apo.blocks[0].text.contains("Windows 11 x64"));
        assert!(!apo.blocks[0].text.contains("in development"));
        assert!(!apo.blocks[0].text.contains("CrossFX 1.2"));
        // 1.3: Preset by application works in APO mode too, so nothing here denies it.
        for block in &apo.blocks {
            assert!(!block.text.contains("presets are not"), "{}", block.text);
        }
        // A15: no absolute "every app"/"for all apps" claim; ordinary mode and the detailed
        // pass-through cases (separate communications mode, RAW/unknown modes, exclusive,
        // protected) are named.
        assert!(
            apo.blocks[0].text.contains("ordinary mode")
                && !apo.blocks[0].text.contains("every app")
                && !apo.blocks[0].text.contains("for all apps"),
            "{}",
            apo.blocks[0].text
        );
        assert_eq!(apo.blocks[1].text, APO_DETAILS_SWITCHING);
        assert!(
            apo.blocks[1].text.contains("separate communications mode")
                && apo.blocks[1].text.contains("RAW")
                && !apo.blocks[1].text.contains("for all apps")
                && !apo.blocks[1].text.contains("every app"),
            "{}",
            apo.blocks[1].text
        );
        assert_eq!(apo.blocks[2].text, APO_DETAILS_SCOPE);
        assert!(apo.blocks[2].text.contains("RAW") && apo.blocks[2].text.contains("unknown"));
        assert_eq!(apo.blocks[3].text, tr(APO_DETAILS_WITHOUT));
        assert_eq!(apo.blocks[4].text, tr(APO_DETAILS_CALLS));
        assert_eq!(apo.blocks[5].text, tr(APO_DETAILS_MICROPHONE));
        assert!(!apo.remove_apo, "nothing is registered yet");
        // Entry 2: the six long forms and where spatial sound goes, each under its caption.
        let cable = details(Entry::Cable, &pane_);
        let captions: Vec<_> = cable
            .blocks
            .iter()
            .map(|block| block.caption.clone().unwrap())
            .collect();
        assert_eq!(
            captions,
            [
                "Needs",
                "Preset by application",
                "Plays unprocessed",
                "Default device",
                "Microphone",
                "The original FxSound",
                "Device effects"
            ]
        );
        assert_eq!(cable.blocks[6].text, SPATIAL_ONCE);
        // With none installed, it opens with what VB-CABLE is and that CrossFX installs none.
        let without = pane(&auto, &pc(false, false), None);
        let cable = details(Entry::Cable, &without);
        assert_eq!(cable.blocks.len(), 8);
        assert_eq!(
            cable.blocks[0].caption.as_deref(),
            Some("No virtual cable installed")
        );
        assert_eq!(cable.blocks[0].text, VB_CABLE_EXPLAINED);
    }

    // ---- entries 3 and 4 (W6; the driver design §4.1) ----------------------------------------

    /// A pane for a PC whose entry 3 has `facts` of the given edition (a cable is there, no other
    /// program's driver), `auto`.
    fn driver_pane(edition: Edition, change: impl FnOnce(&mut CrossfxDriverFacts)) -> ModesPane {
        let mut facts = ModeFacts {
            crossfx_driver: CrossfxDriverFacts {
                edition,
                bundled: true,
                ..CrossfxDriverFacts::default()
            },
            cable: true,
            ..ModeFacts::default()
        };
        change(&mut facts.crossfx_driver);
        pane(&AudioMode::Auto, &facts, None)
    }

    #[test]
    fn the_driver_dialog_opens_with_whose_driver_it_is_then_the_source_the_licences_the_long_forms_and_the_remedy()
     {
        // Entry 3, not installed by this setup: its dialog, top to bottom.
        let missing = driver_pane(Edition::Setup, |_| {});
        let three = details(Entry::FxsoundCrossfx, &missing);
        assert_eq!(three.title, "FxSound driver");
        assert_eq!(
            three.heading.as_deref(),
            Some("FxSound driver (installed by CrossFX)")
        );
        let blocks: Vec<(Option<&str>, &str)> = three
            .blocks
            .iter()
            .map(|block| (block.caption.as_deref(), block.text.as_str()))
            .collect();
        // The source address is the one link of the dialog (pa7): it opens in the browser.
        let links: Vec<&str> = three
            .blocks
            .iter()
            .filter(|block| block.link)
            .map(|block| block.text.as_str())
            .collect();
        assert_eq!(links, [DRIVER_SOURCE_URL]);
        // The first line, uncaptioned: whose driver it is, and that CrossFX is not affiliated.
        assert_eq!(
            blocks[0],
            (
                None,
                "By FxSound LLC, unmodified. CrossFX is not affiliated with FxSound LLC."
            )
        );
        // The source: as published by FxSound LLC, that the shipped binary predates the tag, and
        // the address, on a line of its own.
        assert_eq!(blocks[1].0, Some("Source"));
        assert!(blocks[1].1.contains("as published by FxSound LLC"));
        assert!(blocks[1].1.contains("commit 2771cd28"));
        assert!(blocks[1].1.contains("predates that tag"));
        assert_eq!(
            blocks[2],
            (
                None,
                "https://github.com/fxsound2/fxsound-driver/tree/v14.1.0.0"
            )
        );
        // The two licences, and where their texts are (this setup carried the driver).
        assert_eq!(blocks[3].0, Some("Licences"));
        assert!(blocks[3].1.contains("GNU Affero General Public License"));
        assert!(blocks[3].1.contains("Microsoft Limited Public License"));
        assert_eq!(blocks[4].0, None);
        assert!(blocks[4].1.contains(r"drivers\fxvad"));
        assert!(blocks[4].1.contains("x64"));
        assert!(blocks[4].1.contains("Third-party notices"));
        // Help > Third-party notices opens CrossFX's own folder, which holds them (pc2).
        assert!(
            blocks[4]
                .1
                .ends_with("opens CrossFX's folder, which holds them."),
            "{}",
            blocks[4].1
        );
        // The six long forms under their captions, where spatial sound goes, then the reason's
        // label with its remedy.
        let captions: Vec<_> = blocks[5..]
            .iter()
            .map(|(caption, _)| caption.unwrap())
            .collect();
        assert_eq!(
            captions,
            [
                "Needs",
                "Preset by application",
                "Plays unprocessed",
                "Default device",
                "Microphone",
                "The original FxSound",
                "Device effects",
                "Not installed: tick it in CrossFX's setup"
            ]
        );
        assert_eq!(
            blocks.last().unwrap().1,
            "CrossFX's setup was run without the driver. Run it again and tick the option that \
             installs the FxSound Audio Enhancer driver."
        );
        // Entry 4's first line is another program's: CrossFX cannot vouch for it.
        let four = details(Entry::FxsoundOther, &missing);
        assert_eq!(four.title, "FxSound driver");
        assert_eq!(
            four.heading.as_deref(),
            Some("FxSound driver (installed separately)")
        );
        assert_eq!(
            four.blocks[0].text,
            "Installed by another program. CrossFX is not affiliated with FxSound LLC."
        );
        assert_eq!(four.blocks[0].caption, None);
        // Where the entry can run there is no reason and no remedy: the dialog ends on where
        // spatial sound goes.
        let runs = driver_pane(Edition::Setup, |facts| {
            facts.devnode = Some(DriverState::Working);
        });
        let working = details(Entry::FxsoundCrossfx, &runs);
        assert_eq!(
            working.blocks.last().unwrap().caption.as_deref(),
            Some("Device effects")
        );
        // The licence texts are where the installer carried the driver: not in the `.zip`, and not
        // for an installer that carried none.
        for (edition, bundled, files) in [
            (Edition::Setup, true, true),
            (Edition::Msi, true, true),
            (Edition::Setup, false, false),
            (Edition::Msi, false, false),
            (Edition::Zip, true, false),
        ] {
            let shown = driver_pane(edition, |facts| facts.bundled = bundled);
            let text: Vec<_> = details(Entry::FxsoundCrossfx, &shown)
                .blocks
                .into_iter()
                .map(|block| block.text)
                .collect();
            assert_eq!(
                text.iter().any(|text| text.contains(r"drivers\fxvad")),
                files,
                "{edition:?} bundled {bundled}"
            );
        }
        // Before the engine has spoken there is nothing to say of the installation.
        let unknown = details(Entry::FxsoundCrossfx, &ModesPane::default());
        assert!(
            unknown
                .blocks
                .iter()
                .all(|block| !block.text.contains(r"drivers\fxvad"))
        );
        assert_eq!(
            unknown.blocks.last().unwrap().caption.as_deref(),
            Some("Device effects")
        );
    }

    #[test]
    fn the_editions_decide_the_reason_the_remedy_and_the_download_button() {
        // T-U22: the edition values for both installers, and the button in every edition. The
        // setup edition and the `.zip` are sent to CrossFX's setup, the `.msi` to its releases.
        let setup_button = Some(NoticeLink::CrossfxSetup);
        let releases_button = Some(NoticeLink::CrossfxReleases);
        let action = |pane: &ModesPane| pane.action(Entry::FxsoundCrossfx, false);
        let reason = |pane: &ModesPane| pane.reason(Entry::FxsoundCrossfx);

        // The task was not chosen (setup) or the feature is off (`.msi`, which carried the driver).
        let setup = driver_pane(Edition::Setup, |_| {});
        assert_eq!(reason(&setup), Some(Reason::NotInstalled));
        assert_eq!(action(&setup), setup_button);
        let msi = driver_pane(Edition::Msi, |_| {});
        assert_eq!(reason(&msi), Some(Reason::MsiFeatureOff));
        assert_eq!(
            action(&msi),
            None,
            "the label and the remedy say where to add it"
        );
        // An installer that carried no driver, either one.
        let none_setup = driver_pane(Edition::Setup, |facts| facts.bundled = false);
        let none_msi = driver_pane(Edition::Msi, |facts| facts.bundled = false);
        assert_eq!(reason(&none_setup), Some(Reason::NoDriverInSetup));
        assert_eq!(reason(&none_msi), Some(Reason::NoDriverInSetup));
        assert_eq!(action(&none_setup), setup_button);
        assert_eq!(action(&none_msi), releases_button);
        // The `.zip`, which carries no driver whatever its flag says.
        let zip = driver_pane(Edition::Zip, |_| {});
        assert_eq!(reason(&zip), Some(Reason::ZipEdition));
        assert_eq!(action(&zip), setup_button);
        // CrossFX's record had the driver, and it is gone.
        let gone_setup = driver_pane(Edition::Setup, |facts| facts.recorded = true);
        let gone_msi = driver_pane(Edition::Msi, |facts| facts.recorded = true);
        assert_eq!(reason(&gone_setup), Some(Reason::Removed));
        assert_eq!(reason(&gone_msi), Some(Reason::Removed));
        assert_eq!(action(&gone_setup), setup_button);
        assert_eq!(action(&gone_msi), releases_button);
        assert_eq!(NoticeLink::CrossfxSetup.label(), "Download CrossFX setup…");
        assert_eq!(NoticeLink::CrossfxReleases.label(), "CrossFX releases…");
        assert_eq!(
            NoticeLink::CrossfxSetup.url(),
            NoticeLink::CrossfxReleases.url()
        );

        // Every other reason has no button: the label says what to do, and the dialog says how.
        let none = |name: &str, pane: &ModesPane| {
            assert_eq!(action(pane), None, "{name}");
        };
        none(
            "original installed",
            &driver_pane(Edition::Setup, |f| f.original_installed = true),
        );
        none("ARM64", &driver_pane(Edition::Setup, |f| f.arm64 = true));
        none(
            "install failed",
            &driver_pane(Edition::Setup, |f| f.install_failed = Some(13)),
        );
        none(
            "restart pending",
            &driver_pane(Edition::Setup, |f| f.restart_pending = true),
        );
        for (name, state) in [
            ("disabled device", DriverState::DisabledDevice),
            ("disabled endpoint", DriverState::DisabledEndpoint),
            ("problem code", DriverState::Problem(52)),
            ("held elsewhere", DriverState::HeldElsewhere),
            ("no endpoint", DriverState::NoEndpoint),
        ] {
            none(
                name,
                &driver_pane(Edition::Setup, |f| f.devnode = Some(state)),
            );
        }
        none(
            "working",
            &driver_pane(Edition::Setup, |f| f.devnode = Some(DriverState::Working)),
        );
        // The `.msi` edition's remedy is the `.msi`'s own: the setup program does not run over it.
        let setup_text = remedy(Reason::Removed, Edition::Setup, OwnDriver::Installable).unwrap();
        let msi_text = remedy(Reason::Removed, Edition::Msi, OwnDriver::Installable).unwrap();
        assert_ne!(setup_text, msi_text);
        assert!(
            msi_text.contains(".msi") && msi_text.contains("Modify"),
            "{msi_text}"
        );
        assert!(!setup_text.contains(".msi"), "{setup_text}");
        assert_eq!(
            remedy(Reason::Removed, Edition::Zip, OwnDriver::Installable),
            remedy(Reason::Removed, Edition::Setup, OwnDriver::Installable)
        );
        // The dialog carries the remedy of this edition.
        assert!(
            details(Entry::FxsoundCrossfx, &gone_msi)
                .blocks
                .last()
                .is_some_and(|block| block.text == msi_text)
        );
        assert!(
            details(Entry::FxsoundCrossfx, &gone_setup)
                .blocks
                .last()
                .is_some_and(|block| block.text == setup_text)
        );
    }

    #[test]
    fn every_reason_of_the_driver_entries_has_a_remedy_in_every_edition_and_the_others_have_none() {
        for (edition, own) in [Edition::Setup, Edition::Msi, Edition::Zip]
            .into_iter()
            .flat_map(|edition| {
                [
                    OwnDriver::There,
                    OwnDriver::Unreachable,
                    OwnDriver::Installable,
                ]
                .map(|own| (edition, own))
            })
        {
            for reason in Reason::ALL {
                let text = remedy(reason, edition, own);
                match reason {
                    Reason::InDevelopment
                    | Reason::NotInThisVersion
                    | Reason::Windows10
                    | Reason::SmartAppControl
                    | Reason::NoEligibleDevice
                    | Reason::EnhancementsDisabled
                    | Reason::EffectPack
                    | Reason::ApoNotSetUp
                    | Reason::ApoNotLoaded
                    | Reason::NoCable => assert_eq!(text, None, "{reason}"),
                    _ => {
                        let text = text.unwrap_or_else(|| panic!("{reason} {edition:?}"));
                        assert!(!text.is_empty() && !text.contains("%s"), "{reason}: {text}");
                    }
                }
            }
        }
        // The numbers and the entry names the remedies carry.
        assert!(
            remedy(
                Reason::ProblemCode(52),
                Edition::Setup,
                OwnDriver::Installable
            )
            .unwrap()
            .contains("problem code 52")
        );
        let original = remedy(
            Reason::OriginalInstalled,
            Edition::Setup,
            OwnDriver::Installable,
        )
        .unwrap();
        assert!(
            original.contains("“FxSound driver (installed separately)”"),
            "{original}"
        );
        let no_driver = remedy(Reason::NoDriver, Edition::Setup, OwnDriver::Installable).unwrap();
        assert!(
            no_driver.contains("“FxSound driver (installed by CrossFX)”"),
            "{no_driver}"
        );
        // The `.msi` edition changes the installation instead of running the setup.
        let no_driver_msi = remedy(Reason::NoDriver, Edition::Msi, OwnDriver::Installable).unwrap();
        assert!(no_driver_msi.contains("Modify") && !no_driver_msi.contains("setup program"));
        assert!(no_driver.contains("setup program") && !no_driver.contains("Modify"));
        // Where the dialog shows the reason of an unavailable entry 4, it is the same remedy.
        let four = ModeFacts {
            other_driver: Some(DriverState::Problem(39)),
            ..ModeFacts::default()
        };
        let shown = pane(&AudioMode::Auto, &four, None);
        let dialog = details(Entry::FxsoundOther, &shown);
        assert_eq!(
            dialog.blocks.last().unwrap().caption.as_deref(),
            Some("Not working (code 39)")
        );
        assert!(
            dialog
                .blocks
                .last()
                .unwrap()
                .text
                .contains("problem code 39")
        );
        let none = pane(&AudioMode::Auto, &ModeFacts::default(), None);
        assert_eq!(
            details(Entry::FxsoundOther, &none)
                .blocks
                .last()
                .unwrap()
                .caption
                .as_deref(),
            Some("No FxSound driver from another program")
        );
    }

    #[test]
    fn entry_fours_no_driver_remedy_follows_what_crossfxs_own_driver_is() {
        // pb10, pc4: entry 4's `no_driver` points to entry 3 where CrossFX's own driver is there,
        // says a cable where CrossFX's setup cannot install one here, and tells how to get one
        // only where it can.
        let remedy_four = |pane: &ModesPane| {
            details(Entry::FxsoundOther, pane)
                .blocks
                .last()
                .map(|block| block.text.clone())
                .unwrap_or_default()
        };
        let there = [
            driver_pane(Edition::Setup, |f| f.devnode = Some(DriverState::Working)),
            driver_pane(Edition::Msi, |f| f.devnode = Some(DriverState::Problem(52))),
            driver_pane(Edition::Setup, |f| f.restart_pending = true),
            // r1: a driver CrossFX's record has and that was removed — in the `.msi` edition a
            // single change of the installation would bring nothing back.
            driver_pane(Edition::Msi, |f| f.recorded = true),
            driver_pane(Edition::Setup, |f| f.recorded = true),
        ];
        for shown in &there {
            assert_eq!(shown.own_driver(), OwnDriver::There);
            let text = remedy_four(shown);
            assert!(
                text.contains("“FxSound driver (installed by CrossFX)”")
                    && !text.contains("setup program")
                    && !text.contains("Modify"),
                "{text}"
            );
        }
        let unreachable = [
            driver_pane(Edition::Setup, |f| f.arm64 = true),
            driver_pane(Edition::Setup, |f| f.bundled = false),
            driver_pane(Edition::Msi, |f| f.original_installed = true),
        ];
        for shown in &unreachable {
            assert_eq!(shown.own_driver(), OwnDriver::Unreachable);
            let text = remedy_four(shown);
            assert!(
                text.contains("cannot install one here") && text.contains("virtual cable"),
                "{text}"
            );
        }
        for (edition, words) in [
            (Edition::Setup, "setup program"),
            (Edition::Zip, "setup program"),
            (Edition::Msi, "Modify"),
        ] {
            let shown = driver_pane(edition, |_| {});
            assert_eq!(shown.own_driver(), OwnDriver::Installable, "{edition:?}");
            assert!(remedy_four(&shown).contains(words), "{edition:?}");
        }
        assert_eq!(ModesPane::default().own_driver(), OwnDriver::Installable);
    }

    #[test]
    fn the_msi_editions_remedies_never_send_to_the_setup_program_or_its_log() {
        // pb5, pb6, pc3: the setup program does not run over an `.msi` installation, the `.msi`
        // writes no “Setup Log”, and a change that leaves the driver selected does not bring a
        // removed device back.
        let msi = |reason| remedy(reason, Edition::Msi, OwnDriver::Installable).unwrap();
        let setup = |reason| remedy(reason, Edition::Setup, OwnDriver::Installable).unwrap();
        let original = msi(Reason::OriginalInstalled);
        assert!(
            original.contains("Modify")
                && original.contains("“FxSound driver (installed separately)”")
                && !original.contains("setup again"),
            "{original}"
        );
        assert!(setup(Reason::OriginalInstalled).contains("setup again"));
        let failed = msi(Reason::InstallFailed(21));
        assert!(
            failed.contains("msiexec") && failed.contains("/l*v") && !failed.contains("Setup Log"),
            "{failed}"
        );
        assert!(setup(Reason::InstallFailed(21)).contains("Setup Log"));
        let removed = msi(Reason::Removed);
        assert!(
            removed.contains("twice") && removed.contains("clear the FxSound driver"),
            "{removed}"
        );
        // N4's "is gone" says the same in the `.msi` edition, and the setup's words elsewhere.
        let gone_msi = DriverNotice::Gone.text(Edition::Msi);
        assert!(gone_msi.contains("twice"), "{gone_msi}");
        assert_eq!(
            DriverNotice::Gone.text(Edition::Zip),
            DriverNotice::Gone.text(Edition::Setup)
        );
        assert!(
            DriverNotice::Gone
                .text(Edition::Setup)
                .contains("Run CrossFX's setup program")
        );
        // r3: the setup program's and the `.zip`'s "is gone" no longer send anyone to the `.msi`
        // installation, which has its own text.
        for edition in [Edition::Setup, Edition::Zip] {
            let gone = DriverNotice::Gone.text(edition);
            assert!(!gone.contains(".msi"), "{edition:?}: {gone}");
        }
    }

    #[test]
    fn remove_apo_stays_available_for_registration_residue_under_disabled_pack_or_no_device() {
        let base = ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        };
        for (facts, expected) in [
            (
                ApoFacts {
                    enhancements_off: true,
                    ..base
                },
                Reason::EnhancementsDisabled,
            ),
            (
                ApoFacts {
                    effect_pack: true,
                    ..base
                },
                Reason::EffectPack,
            ),
            (
                ApoFacts {
                    eligible_endpoints: 0,
                    ..base
                },
                Reason::NoEligibleDevice,
            ),
            (
                ApoFacts {
                    registered: false,
                    ..base
                },
                Reason::ApoNotSetUp,
            ),
        ] {
            let mode_facts = ModeFacts {
                apo: facts,
                cable: true,
                ..ModeFacts::default()
            };
            let pane_ = pane(&AudioMode::Auto, &mode_facts, None);
            assert_eq!(pane_.reason(Entry::Apo), Some(expected));
            assert!(
                pane_.remove_available(Entry::Apo),
                "{expected}: Remove APO must stay available while a registration/residue exists"
            );
            assert!(details(Entry::Apo, &pane_).remove_apo);
        }
        // Mixed endpoints: one healthy disabled/pack listing (residue) and one runnable endpoint
        // without our CLSID: the reason is not_set_up, not usable, and Remove APO stays available.
        let mixed = ModeFacts {
            apo: ApoFacts {
                eligible_endpoints: 2,
                registered: false,
                registration_present: true,
                ..base
            },
            cable: true,
            ..ModeFacts::default()
        };
        let mixed_pane = pane(&AudioMode::Auto, &mixed, None);
        assert_eq!(mixed_pane.reason(Entry::Apo), Some(Reason::ApoNotSetUp));
        assert!(mixed_pane.remove_available(Entry::Apo));
        assert!(details(Entry::Apo, &mixed_pane).remove_apo);
        // With nothing registered/residue at all, the button stays hidden.
        let clean = ModeFacts {
            apo: ApoFacts {
                shipped: true,
                windows_11: true,
                installed: true,
                eligible_endpoints: 1,
                default_on: true,
                ..ApoFacts::default()
            },
            cable: true,
            ..ModeFacts::default()
        };
        let clean_pane = pane(&AudioMode::Auto, &clean, None);
        assert!(!clean_pane.remove_available(Entry::Apo));
        assert!(!details(Entry::Apo, &clean_pane).remove_apo);
    }

    #[test]
    fn apo_calls_notice_and_details_carry_the_efx_limits() {
        assert!(APO_CALLS_NOTICE.contains("CrossFX"));
        assert!(
            APO_CALLS_NOTICE.contains("calls are processed too")
                && APO_CALLS_NOTICE.contains("microphone processing"),
            "{APO_CALLS_NOTICE}"
        );
        // Busy helper: Details carries apo_busy so its Remove button is disabled.
        let base = ApoFacts {
            shipped: true,
            windows_11: true,
            installed: true,
            eligible_endpoints: 1,
            registered: true,
            registration_present: true,
            default_on: true,
            ..ApoFacts::default()
        };
        let mode_facts = ModeFacts {
            apo: base,
            ..ModeFacts::default()
        };
        let mut busy = pane(&AudioMode::Apo, &mode_facts, None);
        assert!(!details(Entry::Apo, &busy).apo_busy);
        busy.apo_busy = true;
        assert!(busy.remove_disabled());
        assert!(details(Entry::Apo, &busy).apo_busy);
    }

    #[test]
    fn entry_threes_install_button_replaces_the_link_only_where_locally_installable() {
        let facts = pc(false, false);
        let mut modes_pane = pane(&AudioMode::Auto, &facts, None);
        assert_eq!(
            modes_pane.action(Entry::FxsoundCrossfx, false),
            Some(NoticeLink::CrossfxSetup)
        );
        assert!(!modes_pane.remove_driver_available(Entry::FxsoundCrossfx));
        modes_pane.driver_install_available = true;
        assert_eq!(
            modes_pane.action(Entry::FxsoundCrossfx, false),
            Some(NoticeLink::InstallDriver)
        );
        assert_eq!(NoticeLink::InstallDriver.label(), "Install driver");
        assert_eq!(NoticeLink::InstallDriver.url(), None);
        assert!(NoticeLink::InstallDriver.note().is_some());
        // A working devnode has no install button; only Remove driver where the flags say so.
        let working = pane(&AudioMode::Auto, &pc(true, true), None);
        assert_eq!(working.action(Entry::FxsoundCrossfx, false), None);
        assert!(!working.remove_driver_available(Entry::FxsoundCrossfx));
        let mut removable = working;
        removable.driver_remove_available = true;
        assert!(removable.remove_driver_available(Entry::FxsoundCrossfx));
        assert!(!removable.remove_driver_available(Entry::Cable));
    }

    #[test]
    fn another_programs_driver_gives_entry_three_its_own_reason_and_no_setup_link() {
        let mut facts = pc(false, false);
        facts.other_driver = Some(DriverState::Working);
        let auto = AudioMode::Auto;
        let mut pane = pane(&auto, &facts, None);
        assert_eq!(
            pane.reason(Entry::FxsoundCrossfx),
            Some(Reason::OtherDriverPresent)
        );
        assert_eq!(pane.own_driver(), OwnDriver::Unreachable);
        assert_eq!(pane.action(Entry::FxsoundCrossfx, false), None);
        pane.driver_install_available = true;
        assert_eq!(
            pane.action(Entry::FxsoundCrossfx, false),
            None,
            "OtherDriverPresent has no setup link even with local install enabled"
        );
        assert_eq!(
            pane.status_line(&auto, Some(Entry::FxsoundCrossfx))
                .as_deref(),
            Some("Another program's FxSound driver is present")
        );
        assert_eq!(
            remedy_for(
                Reason::OtherDriverPresent,
                Edition::Setup,
                OwnDriver::Unreachable,
                false
            )
            .as_deref(),
            Some(
                "Another program's FxSound driver is installed. CrossFX does not install its own \
                 driver beside it. Use “FxSound driver (installed separately)” if it works, or \
                 remove that program's driver."
            )
        );
    }

    #[test]
    fn a_running_original_fxsound_hides_the_install_link_and_says_it_is_waiting() {
        let auto = AudioMode::Auto;
        let facts = pc(false, false);
        let mut pane = pane(&auto, &facts, None);
        pane.driver_install_available = true;
        assert_eq!(
            pane.action(Entry::FxsoundCrossfx, false),
            Some(NoticeLink::InstallDriver)
        );
        pane.original_running = true;
        assert_eq!(pane.action(Entry::FxsoundCrossfx, false), None);
        assert_eq!(
            pane.status_line(&auto, Some(Entry::FxsoundCrossfx))
                .as_deref(),
            Some("Waiting: the original FxSound is running")
        );
        // The default panel for a fresh install with the driver locally installable is entry 3,
        // so "Install driver" is visible without hovering the grey row.
        pane.original_running = false;
        assert_eq!(pane.panel_entry(&auto, None), Entry::FxsoundCrossfx);
        assert_eq!(pane.panel_entry(&AudioMode::Cable, None), Entry::Cable);
        assert_eq!(
            pane.panel_entry(&AudioMode::Auto, Some(Entry::Apo)),
            Entry::Apo
        );
    }

    #[test]
    fn driver_details_states_when_the_original_fxsound_blocks_install() {
        let auto = AudioMode::Auto;
        let facts = pc(false, false);
        let mut pane = pane(&auto, &facts, None);
        pane.driver_install_available = true;
        let reason = pane
            .reason(Entry::FxsoundCrossfx)
            .expect("entry 3 has a reason");
        let remedy = remedy_for(
            reason,
            pane.edition(),
            pane.own_driver(),
            pane.driver_install_available,
        )
        .expect("remedy");
        pane.original_running = true;
        let details = details(Entry::FxsoundCrossfx, &pane);
        assert!(
            details
                .blocks
                .iter()
                .any(|block| block.text == WAITING_FOR_THE_ORIGINAL),
            "Details says the original FxSound is running: {:?}",
            details.blocks
        );
        assert!(
            !details.blocks.iter().any(|block| block.text == remedy),
            "Details must not offer setup instructions while the original runs: {:?}",
            details.blocks
        );
    }

    #[test]
    fn local_install_texts_and_raw_helper_codes_replace_the_installer_instructions() {
        // The three N4 variants with the local button name it instead of setup or the .msi.
        assert_eq!(
            DriverNotice::NotInstalled.text_with(Edition::Setup, true),
            "The FxSound driver is not installed. Choose “Install driver” to install it, or choose another audio mode."
        );
        assert_eq!(
            DriverNotice::Gone.text_with(Edition::Msi, true),
            "The FxSound driver CrossFX installed is gone, perhaps removed with the original FxSound. Choose “Install driver” to install it again, or choose another audio mode."
        );
        assert_eq!(
            DriverNotice::NotStartedAfterRestart.text_with(Edition::Setup, true),
            "The FxSound driver installed by CrossFX's setup did not start after the restart. Choose “Install driver” to install it again, or choose another audio mode."
        );
        // Without the local button the installer instructions stay as they were.
        assert!(
            DriverNotice::Gone
                .text_with(Edition::Msi, false)
                .contains("change CrossFX's installation")
        );
        assert!(
            DriverNotice::NotInstalled
                .text_with(Edition::Setup, false)
                .contains("Run CrossFX's setup program")
        );

        // The status labels and remedies name the button only where it is offered.
        for reason in [Reason::NotInstalled, Reason::MsiFeatureOff] {
            assert_eq!(
                reason_label_for(reason, true),
                "Not installed: choose “Install driver”"
            );
            assert_ne!(reason_label_for(reason, true), reason_label(reason));
        }
        assert_eq!(
            reason_label_for(Reason::NotInstalled, false),
            reason_label(Reason::NotInstalled)
        );
        let unavailable = Unavailable {
            entry: Entry::FxsoundCrossfx,
            reason: Reason::NotInstalled,
        };
        assert!(
            n7_with(unavailable, Entry::Cable, true)
                .contains("Not installed: choose “Install driver”")
        );
        assert_ne!(
            n7_with(unavailable, Entry::Cable, true),
            n7(unavailable, Entry::Cable)
        );
        let local_remedies = [
            (
                Reason::InstallFailed(20),
                Edition::Setup,
                OwnDriver::Installable,
                "try installing the FxSound driver again",
            ),
            (
                Reason::NotInstalled,
                Edition::Setup,
                OwnDriver::Installable,
                "install the FxSound Audio Enhancer driver CrossFX's setup carries",
            ),
            (
                Reason::MsiFeatureOff,
                Edition::Msi,
                OwnDriver::Installable,
                "without changing the .msi installation",
            ),
            (
                Reason::Removed,
                Edition::Msi,
                OwnDriver::Installable,
                "install the FxSound driver again",
            ),
            (
                Reason::NoDriver,
                Edition::Setup,
                OwnDriver::Installable,
                "it then appears as",
            ),
        ];
        for (reason, edition, own, wanted) in local_remedies {
            let text = remedy_for(reason, edition, own, true).expect("a remedy");
            assert!(text.contains("Choose “Install driver”"), "{text}");
            assert!(text.contains(wanted), "{text}");
            assert_ne!(Some(text), remedy(reason, edition, own));
        }
        // Reasons the button cannot fix keep their own instructions.
        assert_eq!(
            remedy_for(
                Reason::ZipEdition,
                Edition::Zip,
                OwnDriver::Installable,
                true
            ),
            remedy(Reason::ZipEdition, Edition::Zip, OwnDriver::Installable)
        );
        assert_eq!(
            remedy_for(
                Reason::OriginalInstalled,
                Edition::Setup,
                OwnDriver::Unreachable,
                true
            ),
            remedy(
                Reason::OriginalInstalled,
                Edition::Setup,
                OwnDriver::Unreachable
            )
        );

        // Raw exit codes: non-negative decimal, negative signed with its 32-bit hex form.
        assert_eq!(driver_failed_code_notice(411), driver_failed_notice(411));
        assert_eq!(
            driver_failed_code_notice(-1),
            "The FxSound driver could not be changed (code -1 (0xFFFFFFFF))."
        );
        assert_eq!(
            driver_failed_code_notice(i32::MIN),
            "The FxSound driver could not be changed (code -2147483648 (0x80000000))."
        );
        assert_eq!(
            driver_failed_code_notice(0),
            "The FxSound driver could not be changed (code 0)."
        );
    }

    #[test]
    fn n6_ends_the_engines_sentence_and_names_the_original_in_its_hint() {
        // pb1, pc1: one text, the engine's sentence ended by the template's full stop.
        let warning = "The original FxSound is running and is using the virtual device: quit it \
                       so that CrossFX can process the sound";
        let text = n6(warning);
        assert_eq!(
            text,
            format!(
                "{warning}. To keep the original FxSound from starting with Windows, turn that \
                 off in its own settings."
            )
        );
        // A sentence that ends with a stop of its own is not stopped twice.
        assert_eq!(n6(&format!("{warning}.")), text);
    }

    // ---- 1.2.1: the Audio input tab's model ----------------------------------------------------

    fn input_facts_for(selected: SelectedMicrophone) -> InputFacts {
        InputFacts {
            windows_11: true,
            installed: true,
            mic_apo: crossfx_core::apo::MicApo::Default,
            input_enabled: true,
            selected,
            ..InputFacts::default()
        }
    }

    fn input_pane(mode: &crossfx_core::AudioInputMode, facts: InputFacts) -> ModesPane {
        ModesPane {
            input: Some(resolve_input(mode, &facts)),
            ..ModesPane::default()
        }
    }

    fn microphones() -> Vec<MicrophoneFit> {
        [
            ("here", None),
            ("asks", Some(MicrophoneObstacle::EnhancementsOff)),
            ("never", Some(MicrophoneObstacle::Bus("ACP".to_owned()))),
        ]
        .map(|(id, obstacle)| MicrophoneFit {
            endpoint: id.to_owned(),
            name: format!("The {id} one"),
            obstacle,
        })
        .to_vec()
    }

    #[test]
    fn the_selected_microphone_has_one_of_three_words_with_its_name() {
        let apo = crossfx_core::AudioInputMode::Apo;
        let on = |id: &str, facts: InputFacts| ModesPane {
            microphone_id: Some(id.to_owned()),
            microphones: microphones(),
            ..input_pane(&apo, facts)
        };
        let fits = |registered| input_facts_for(SelectedMicrophone::Eligible { registered });
        let refused = |reason| input_facts_for(SelectedMicrophone::Ineligible { reason });
        for (id, facts, line, unfit) in [
            ("here", fits(true), "APO works on “The here one”.", false),
            (
                "here",
                fits(false),
                "APO can be used on “The here one”.",
                false,
            ),
            (
                "asks",
                refused("enhancements_off"),
                "APO needs your consent on “The asks one”. Audio enhancements \
                 are off in Windows: they have to be turned on.",
                false,
            ),
            (
                "never",
                refused("ineligible"),
                "APO cannot be used on “The never one”. It is connected through “ACP”, where APO \
                 has not been confirmed to work.",
                true,
            ),
        ] {
            let verdict = on(id, facts).microphone_verdict().expect(line);
            assert_eq!((verdict.line().as_str(), verdict.unfit), (line, unfit));
        }
        // Another answer stands on the status line, or there is no question.
        let quiet = [
            InputFacts {
                windows_11: false,
                ..fits(false)
            },
            InputFacts {
                input_enabled: false,
                ..fits(false)
            },
            InputFacts {
                restart_pending: true,
                ..fits(true)
            },
            InputFacts {
                load_failed: true,
                ..fits(true)
            },
            InputFacts {
                pc_sound_in_mic: true,
                ..fits(true)
            },
        ];
        for facts in quiet {
            assert_eq!(on("here", facts).microphone_verdict(), None, "{facts:?}");
        }
        assert_eq!(on("unknown", fits(false)).microphone_verdict(), None);

        let names = |pane: &ModesPane| {
            let others = pane.other_microphones();
            others.iter().map(|it| it.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(
            names(&on("never", refused("ineligible"))),
            ["The here one", "The asks one"]
        );
        assert_eq!(names(&on("here", fits(true))), ["The asks one"]);
    }

    #[test]
    fn only_a_microphone_the_apo_is_due_on_and_impossible_on_is_marked() {
        use crossfx_core::AudioInputMode as Mode;
        let refused = input_facts_for(SelectedMicrophone::Ineligible {
            reason: "ineligible",
        });
        let output_apo = InputFacts {
            output_apo: true,
            ..refused
        };
        let with_cable = InputFacts {
            cable_installed: true,
            cable_free: true,
            ..output_apo
        };
        for (mode, facts, marked) in [
            (Mode::Apo, refused, true),
            (Mode::Apo, with_cable, true),
            (Mode::Auto, output_apo, true),
            // The cable is what would run, or runs: any microphone is good.
            (Mode::Auto, refused, false),
            (Mode::Auto, with_cable, false),
            (Mode::Cable, output_apo, false),
        ] {
            let pane = ModesPane {
                microphones: microphones(),
                ..input_pane(&mode, facts)
            };
            let mark = |id: &str| pane.microphone_mark(id, &mode);
            assert_eq!(mark("never").is_some(), marked, "{mode:?} {facts:?}");
            assert_eq!(mark("here"), None);
            assert_eq!(mark("asks"), None, "it can be had");
            assert_eq!(mark("unknown"), None);
        }
    }

    #[test]
    fn input_panel_status_radio_and_actions_follow_the_resolution() {
        let auto = crossfx_core::AudioInputMode::Auto;
        let cable = crossfx_core::AudioInputMode::Cable;
        let apo = crossfx_core::AudioInputMode::Apo;

        // auto, non-APO output, no cable: Cable's panel shows the honest reason and the button.
        let pane = input_pane(
            &auto,
            input_facts_for(SelectedMicrophone::Eligible { registered: true }),
        );
        assert_eq!(pane.input_selected(&auto), None);
        assert_eq!(pane.input_panel_entry(&auto, None), InputEntry::Cable);
        assert_eq!(
            pane.input_status_line(&auto, None).as_deref(),
            Some("No virtual cable installed")
        );
        assert_eq!(
            pane.input_action(InputEntry::Cable, false),
            Some(NoticeLink::VbCable)
        );
        assert_eq!(pane.input_primary_action(), None);
        assert!(!pane.input_remove_available());

        // auto with an APO output, eligible microphone not set up: APO's panel and Set up.
        let facts = InputFacts {
            output_apo: true,
            selected: SelectedMicrophone::Eligible { registered: false },
            ..input_facts_for(SelectedMicrophone::None)
        };
        let pane = input_pane(&auto, facts);
        let resolution = pane.input_resolution().unwrap();
        assert_eq!(resolution.path, InputPath::None(InputReason::NotSetUp));
        assert_eq!(resolution.intended, Some(InputEntry::Apo));
        assert_eq!(pane.input_selected(&auto), Some(InputEntry::Apo));
        assert_eq!(pane.input_panel_entry(&auto, None), InputEntry::Apo);
        assert_eq!(
            pane.input_status_line(&auto, None).as_deref(),
            Some("Not set up yet")
        );
        assert_eq!(pane.input_primary_action(), Some(ApoPrimary::SetUp));
        assert!(pane.input_selectable(InputEntry::Apo));

        // Explicit APO, registered, free cable installed: APO wins over the cable.
        let facts = InputFacts {
            cable_installed: true,
            cable_free: true,
            ..input_facts_for(SelectedMicrophone::Eligible { registered: true })
        };
        let pane = input_pane(&apo, facts);
        assert_eq!(pane.input_selected(&apo), Some(InputEntry::Apo));
        assert_eq!(
            pane.input_status_line(&apo, None).as_deref(),
            Some("In use")
        );
        assert_eq!(pane.input_action(InputEntry::Apo, false), None);

        // Explicit APO, input off: saved choice selected, status says processing is off, and a
        // click is allowed to save the choice without starting setup.
        let facts = InputFacts {
            input_enabled: false,
            output_apo: true,
            ..input_facts_for(SelectedMicrophone::Eligible { registered: false })
        };
        let pane = input_pane(&apo, facts);
        assert_eq!(pane.input_selected(&apo), Some(InputEntry::Apo));
        assert_eq!(
            pane.input_status_line(&apo, None).as_deref(),
            Some("Microphone processing is off")
        );
        assert_eq!(pane.input_primary_action(), None);
        assert!(pane.input_selectable(InputEntry::Apo));
        assert_eq!(pane.input_panel_entry(&auto, None), InputEntry::Apo);

        // Explicit APO genuinely unavailable (Windows 10) with a free cable: cable runs, reason
        // reported, APO row not selectable.
        let facts = InputFacts {
            windows_11: false,
            cable_installed: true,
            cable_free: true,
            ..input_facts_for(SelectedMicrophone::Eligible { registered: true })
        };
        let pane = input_pane(&apo, facts);
        assert_eq!(pane.input_selected(&apo), Some(InputEntry::Cable));
        assert_eq!(
            pane.input_status_line(&apo, None).as_deref(),
            Some("Windows 11 only")
        );
        assert!(!pane.input_selectable(InputEntry::Apo));
        assert_eq!(
            pane.input_reason(InputEntry::Apo),
            Some(InputReason::Windows10)
        );

        // Explicit cable, no cable: none path, honest reason, no APO fallback.
        let facts = input_facts_for(SelectedMicrophone::Eligible { registered: true });
        let pane = input_pane(&cable, facts);
        assert_eq!(
            pane.input_selected(&cable),
            Some(InputEntry::Cable),
            "the saved choice stays shown"
        );
        assert_eq!(
            pane.input_status_line(&cable, None).as_deref(),
            Some("No virtual cable installed")
        );
        assert_eq!(
            pane.input_action(InputEntry::Cable, false),
            Some(NoticeLink::VbCable)
        );
        assert_eq!(pane.input_primary_action(), None);

        // Restart pending / not loaded: Restore and Start now are the primary actions.
        for (facts, action, label) in [
            (
                InputFacts {
                    restart_pending: true,
                    selected: SelectedMicrophone::Eligible { registered: true },
                    ..input_facts_for(SelectedMicrophone::None)
                },
                ApoPrimary::StartNow,
                "Starts after Windows restarts",
            ),
            (
                InputFacts {
                    load_failed: true,
                    selected: SelectedMicrophone::Eligible { registered: false },
                    ..input_facts_for(SelectedMicrophone::None)
                },
                ApoPrimary::Restore,
                "Windows did not load CrossFX's effect",
            ),
        ] {
            let pane = input_pane(&apo, facts);
            assert_eq!(pane.input_primary_action(), Some(action));
            assert_eq!(pane.input_status_line(&apo, None).as_deref(), Some(label));
        }

        // Capture registration or pending shows the capture-only Remove APO action.
        let mut facts = input_facts_for(SelectedMicrophone::Eligible { registered: true });
        facts.capture_registered = true;
        let pane = input_pane(&auto, facts);
        assert!(pane.input_remove_available());
        facts.capture_registered = false;
        facts.capture_pending = true;
        let pane = input_pane(&auto, facts);
        assert!(pane.input_remove_available());
        facts.capture_pending = false;
        let pane = input_pane(&auto, facts);
        assert!(!pane.input_remove_available());
    }

    #[test]
    fn a_microphone_no_effect_can_be_on_is_named_with_the_reason() {
        let facts = InputFacts {
            output_apo: true,
            ..input_facts_for(SelectedMicrophone::Ineligible {
                reason: "ineligible",
            })
        };
        let chosen = crossfx_core::AudioInputMode::Apo;
        let mut pane = input_pane(&chosen, facts);
        let label = input_reason_label(InputReason::Ineligible);
        assert_eq!(pane.input_status_line(&chosen, None), Some(label.clone()));
        pane.microphone = Some("Line In (USB Audio)".to_owned());
        let named = format!("{label}: Line In (USB Audio)");
        for hovered in [None, Some(InputEntry::Apo)] {
            assert_eq!(
                pane.input_status_line(&chosen, hovered),
                Some(named.clone())
            );
        }
        // The other reasons say themselves what is wrong.
        let maker = InputReason::VendorEffects;
        assert_eq!(
            input_reason_of(maker, pane.microphone.as_deref()),
            input_reason_label(maker)
        );
    }

    #[test]
    fn input_n7_and_details_quote_the_input_entries_and_reasons() {
        let text = input_n7(
            InputUnavailable {
                entry: InputEntry::Apo,
                reason: InputReason::Windows10,
            },
            InputEntry::Cable,
        );
        assert!(text.contains("“APO for the microphone”"), "{text}");
        assert!(
            text.contains("“Virtual cable for the microphone”"),
            "{text}"
        );
        assert!(text.contains("Windows 11 only."), "{text}");
        assert!(!text.contains("only.."), "{text}");

        let facts = InputFacts {
            output_apo: true,
            selected: SelectedMicrophone::Eligible { registered: false },
            ..input_facts_for(SelectedMicrophone::None)
        };
        let pane = input_pane(&crossfx_core::AudioInputMode::Auto, facts);
        let apo = input_details(InputEntry::Apo, &pane);
        assert_eq!(apo.title, "Audio input details");
        assert_eq!(apo.heading.as_deref(), Some("APO"));
        assert!(
            apo.blocks[0].text.contains("Windows"),
            "{}",
            apo.blocks[0].text
        );
        assert!(
            apo.blocks
                .iter()
                .any(|block| block.caption.as_deref() == Some("Not set up yet"))
        );
        assert!(!apo.remove_apo);
        let cable = input_details(InputEntry::Cable, &pane);
        assert_eq!(cable.heading.as_deref(), Some("Virtual cable"));
        assert!(
            cable
                .blocks
                .iter()
                .any(|block| block.caption.as_deref() == Some("No virtual cable installed"))
        );
    }

    #[test]
    fn apo_input_details_call_raw_unprocessed_only_where_the_effect_is_not_given_it() {
        let facts = input_facts_for(SelectedMicrophone::Eligible { registered: true });
        let mut pane = input_pane(&crossfx_core::AudioInputMode::Auto, facts);
        let raw_words = |pane: &ModesPane| {
            input_details(InputEntry::Apo, pane)
                .blocks
                .iter()
                .filter(|block| block.text.contains("RAW"))
                .count()
        };
        assert_eq!(raw_words(&pane), 1);
        pane.raw_processed = true;
        assert_eq!(raw_words(&pane), 0);
    }

    #[test]
    fn input_cable_details_are_single_and_do_not_offer_remove_apo() {
        let facts = InputFacts {
            capture_registered: true,
            ..input_facts_for(SelectedMicrophone::Eligible { registered: true })
        };
        let pane = input_pane(&crossfx_core::AudioInputMode::Auto, facts);
        let cable = input_details(InputEntry::Cable, &pane);
        assert!(!cable.remove_apo, "cable Details has no Remove APO action");
        assert!(
            !cable.blocks.iter().any(|block| block.text == SPATIAL_ONCE),
            "spatial sound belongs to playback, not the microphone input: {:?}",
            cable.blocks
        );
        let long = tr(CABLE_NEEDS_LONG);
        assert_eq!(
            cable
                .blocks
                .iter()
                .filter(|block| block.text == long)
                .count(),
            1,
            "the cable explanation is shown once as the reason remedy: {:?}",
            cable.blocks
        );
        let apo = input_details(InputEntry::Apo, &pane);
        assert!(
            apo.remove_apo,
            "APO Details keeps Remove APO while the capture APO is registered"
        );
    }
}
